//! GitHub pull requests: `github.rs` against a real git repo and a stand-in `gh` (the real one
//! isn't needed, nor the network), and the pull request panel.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, script, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::github::{self, NewPr, Ready, Setup};
use plex::layout::Layout;
use plex::panel::PanelType;
use plex::pr_view::{PrView, Shown};
use plex::state::{PanelKind, PanelState, TabState, WorkspaceState};
use plex::status::Messages;
use plex::task::{Task, TaskAgent};

// What the stand-in prints for a PR.
const PR_JSON: &str = r#"[{"number":7,"url":"https://github.com/me/plex/pull/7","title":"My PR","body":"Old body","state":"OPEN","isDraft":false,"baseRefName":"main"}]"#;

// A stand-in `gh` in its own folder: logs its args to `log` and stdin to `body` there, says
// it's logged out while `logged-out` exists, and lists `pr.json` (written by `pr create`) as
// the branch's PR.
fn fake_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = format!(
        r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
case "$1 $2" in
  "--version "*) echo "gh version 2.63.0" ;;
  "auth status") if [ -f "$d/logged-out" ]; then echo "You are not logged into any GitHub hosts." >&2; exit 1; fi ;;
  "auth login") ;;
  "repo view") echo '{{"nameWithOwner":"me/plex","defaultBranchRef":{{"name":"main"}}}}' ;;
  "pr list") if [ -f "$d/pr.json" ]; then cat "$d/pr.json"; else echo '[]'; fi ;;
  "pr create") cat > "$d/body"; echo "Creating pull request"; echo "https://github.com/me/plex/pull/7"; echo '{PR_JSON}' > "$d/pr.json" ;;
  "pr edit") cat > "$d/body"; echo "https://github.com/me/plex/pull/7" ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#
    );
    let gh = script(&dir.0, "gh", &body);
    (dir, gh)
}

// A stand-in `claude` in its own folder: writes its args to `args` and stdin to `prompt` there,
// then prints a description, or fails while `fail` exists.
fn fake_claude() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = r###"d=$(dirname "$0")
printf '%s\n' "$@" > "$d/args"
cat > "$d/prompt"
if [ -f "$d/fail" ]; then echo "Not logged in · Please run /login" >&2; exit 1; fi
echo "## Summary"
echo
echo "Adds the feature.""###;
    let claude = script(&dir.0, "claude", body);
    (dir, claude)
}

fn log(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("log")).unwrap_or_default()
}

fn body(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("body")).unwrap_or_default()
}

// A repo whose origin is on github.com for fetching but pushes to a local bare repo, with
// `main` pushed and branch `feat` checked out, one commit ahead and not pushed. Returns the
// repo and the bare one.
fn repo_on_github() -> (TempDir, TempDir) {
    let bare = TempDir::new();
    git(&bare.0, &["init", "-q", "--bare", "-b", "main"]);
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.0.join("a.txt"), "one\n").unwrap();
    git(&repo.0, &["add", "a.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);
    git(
        &repo.0,
        &["remote", "add", "origin", "git@github.com:me/plex.git"],
    );
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            bare.0.to_str().unwrap(),
        ],
    );
    git(&repo.0, &["push", "-q", "origin", "main"]);
    git(&repo.0, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(repo.0.join("b.txt"), "two\n").unwrap();
    git(&repo.0, &["add", "b.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "Add feature"]);
    (repo, bare)
}

fn ready() -> Ready {
    Ready {
        repo: "me/plex".into(),
        remote: "origin".into(),
        default_branch: "main".into(),
        branch: "feat".into(),
        upstream: false,
        ahead: 0,
    }
}

#[test]
fn check_finds_the_first_missing_step() {
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();

    let missing = gh_dir.0.join("no-gh");
    assert_eq!(github::check(&missing, &repo.0), Setup::NotInstalled);

    std::fs::write(gh_dir.0.join("logged-out"), "").unwrap();
    assert_eq!(
        github::check(&gh, &repo.0),
        Setup::NotLoggedIn("You are not logged into any GitHub hosts.".into())
    );
    std::fs::remove_file(gh_dir.0.join("logged-out")).unwrap();

    assert_eq!(github::check(&gh, &repo.0), Setup::Ready(ready()));

    git(&repo.0, &["checkout", "-q", "main"]);
    assert_eq!(
        github::check(&gh, &repo.0),
        Setup::OnDefaultBranch("main".into())
    );
    git(&repo.0, &["checkout", "-q", "--detach"]);
    assert_eq!(github::check(&gh, &repo.0), Setup::Detached);

    let plain = TempDir::new();
    git(&plain.0, &["init", "-q"]);
    git(
        &plain.0,
        &["remote", "add", "origin", "git@gitlab.com:me/plex.git"],
    );
    assert_eq!(github::check(&gh, &plain.0), Setup::NoGithubRemote);

    let not_git = TempDir::new();
    assert!(matches!(github::check(&gh, &not_git.0), Setup::Failed(_)));
}

#[test]
fn create_pushes_the_branch_and_sends_the_body_on_stdin() {
    let (gh_dir, gh) = fake_gh();
    let (repo, bare) = repo_on_github();
    assert_eq!(github::default_title(&repo.0, &ready()), "Add feature");

    let pr = NewPr {
        base: "main".into(),
        title: "Add feature".into(),
        body: "Line one\n\n- `$(not run)` \"quoted\"".into(),
        draft: true,
    };
    let url = github::create_pr(&gh, &repo.0, &ready(), &pr).unwrap();
    assert_eq!(url, "https://github.com/me/plex/pull/7");
    // Pushed, with an upstream now.
    git(&bare.0, &["rev-parse", "--verify", "refs/heads/feat"]);
    let Setup::Ready(after) = github::check(&gh, &repo.0) else {
        panic!("not ready after creating");
    };
    assert!(after.upstream && !after.needs_push());
    assert!(log(&gh_dir).contains(
        "pr create --repo=me/plex --head=feat --base=main --title=Add feature --body-file=- --draft\n"
    ));
    assert_eq!(body(&gh_dir), pr.body);

    let found = github::pr_for_branch(&gh, &repo.0, &after)
        .unwrap()
        .unwrap();
    assert_eq!(found.number, 7);

    // More than one commit: the branch name.
    std::fs::write(repo.0.join("c.txt"), "three\n").unwrap();
    git(&repo.0, &["add", "c.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "More"]);
    assert_eq!(github::default_title(&repo.0, &after), "feat");
}

#[test]
fn edit_sets_title_and_body() {
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    github::edit_pr(&gh, &repo.0, "me/plex", 7, "New title", "New body").unwrap();
    assert!(log(&gh_dir).contains("pr edit 7 --repo=me/plex --title=New title --body-file=-\n"));
    assert_eq!(body(&gh_dir), "New body");
}

#[test]
fn create_reports_a_failed_push() {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    git(
        &repo.0,
        &[
            "remote",
            "set-url",
            "--push",
            "origin",
            "/nonexistent/plex.git",
        ],
    );
    let pr = NewPr {
        base: "main".into(),
        title: "T".into(),
        body: String::new(),
        draft: false,
    };
    let err = github::create_pr(&gh, &repo.0, &ready(), &pr).unwrap_err();
    assert!(err.starts_with("Pushing feat failed"), "{err}");
}

fn open_pr_view<'a>(
    cx: &'a mut TestAppContext,
    dir: &Path,
    gh: &Path,
) -> (Entity<PrView>, &'a mut VisualTestContext) {
    open_pr_view_with(cx, dir, gh, Path::new("claude"))
}

fn open_pr_view_with<'a>(
    cx: &'a mut TestAppContext,
    dir: &Path,
    gh: &Path,
    claude: &Path,
) -> (Entity<PrView>, &'a mut VisualTestContext) {
    cx.update(plex::init);
    let (dir, gh, claude) = (dir.to_path_buf(), gh.to_path_buf(), claude.to_path_buf());
    let (view, cx) = cx.add_window_view(|_, cx| PrView::new(dir, gh, claude, cx));
    cx.run_until_parked();
    (view, cx)
}

fn wait_for(
    view: &Entity<PrView>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&Shown) -> bool,
) {
    let view = view.clone();
    wait_until(cx, what, move |cx| {
        cx.read(|cx| done(view.read(cx).shown()))
    });
}

#[gpui::test]
fn create_form_creates_the_pr_then_shows_it(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    assert!(cx.debug_bounds("pr-push-note").is_some());
    assert_eq!(
        cx.read(|cx| view.read(cx).title(cx).to_string()),
        "Add feature"
    );

    view.update(cx, |view, cx| view.set_text("My PR", "What and why", cx));
    click(cx, "pr-draft");
    click(cx, "pr-create");
    wait_for(&view, cx, "the PR", |shown| matches!(shown, Shown::Pr(..)));

    assert!(log(&gh_dir).contains(
        "pr create --repo=me/plex --head=feat --base=main --title=My PR --body-file=- --draft\n"
    ));
    assert_eq!(body(&gh_dir), "What and why");
    assert!(cx.debug_bounds("pr-link").is_some());
    assert!(cx.debug_bounds("pr-update").is_some());
}

#[gpui::test]
fn existing_pr_updates_its_description(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the PR", |shown| matches!(shown, Shown::Pr(..)));
    assert_eq!(cx.read(|cx| view.read(cx).body(cx).to_string()), "Old body");

    view.update(cx, |view, cx| view.set_text("Better title", "New body", cx));
    click(cx, "pr-update");
    let dir = gh_dir.0.clone();
    wait_until(cx, "the edit", move |_| {
        std::fs::read_to_string(dir.join("log")).is_ok_and(|log| log.contains("pr edit"))
    });
    wait_for(&view, cx, "the reload", |shown| {
        matches!(shown, Shown::Pr(..))
    });
    assert!(log(&gh_dir).contains("pr edit 7 --repo=me/plex --title=Better title --body-file=-\n"));
    assert_eq!(body(&gh_dir), "New body");
    assert_eq!(
        cx.read(|cx| view.read(cx).error().map(str::to_string)),
        None
    );
}

#[gpui::test]
fn missing_login_is_explained_and_runs_in_a_terminal(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("logged-out"), "").unwrap();
    let (repo, _bare) = repo_on_github();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::named("w".into(), messages, window, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace.set_max_terminals(2);
        workspace
    });
    let dir = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_pr(dir, window, cx)
    });
    let view = cx.read(|cx| {
        let panel = workspace.read(cx).panels()[0].view.clone();
        panel.downcast::<PrView>().unwrap()
    });
    wait_for(&view, cx, "the login step", |shown| {
        matches!(shown, Shown::Missing(Setup::NotLoggedIn(_)))
    });
    assert!(cx.debug_bounds("pr-setup-heading").is_some());

    click(cx, "pr-login");
    let kinds: Vec<PanelType> = cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .map(|panel| panel.kind)
            .collect()
    });
    assert_eq!(kinds, [PanelType::PullRequest, PanelType::Terminal]);
    let title = cx.read(|cx| workspace.read(cx).panels()[1].title.to_string());
    assert_eq!(title, "Log in");

    // Logged in now: checking again shows the form.
    std::fs::remove_file(gh_dir.0.join("logged-out")).unwrap();
    view.update(cx, |view, cx| view.check(cx));
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
}

#[gpui::test]
fn not_installed_shows_how_to_install(cx: &mut TestAppContext) {
    let (gh_dir, _gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh_dir.0.join("no-gh"));
    wait_for(&view, cx, "the install step", |shown| {
        matches!(shown, Shown::Missing(Setup::NotInstalled))
    });
    assert!(cx.debug_bounds("pr-install").is_some());
    assert!(cx.debug_bounds("pr-install-link").is_some());
    click(cx, "pr-copy-command");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some(github::INSTALL_COMMAND));
}

#[gpui::test]
fn task_agents_pr_starts_from_the_task_and_is_restored(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![Task {
            id: "GH-1".into(),
            title: "GitHub PRs".into(),
            agents: vec![TaskAgent {
                name: "prs".into(),
                repo: repo.0.clone(),
                branch: "feat".into(),
                worktree: repo.0.clone(),
                work_summary: "Added PRs.".into(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        }],
        panels: vec![PanelState {
            id: 1,
            hidden: false,
            kind: PanelKind::PullRequest {
                dir: repo.0.clone(),
            },
        }],
        tabs: vec![TabState {
            name: "Tab 1".into(),
            layout: Some(Layout::Panel(1)),
            task: None,
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|window, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace.restore_panels(&state, window, cx);
        workspace
    });
    let view = cx.read(|cx| {
        let panel = workspace.read(cx).panels()[0].view.clone();
        panel.downcast::<PrView>().unwrap()
    });
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).title(cx).to_string()),
        "GitHub PRs"
    );
    assert_eq!(
        cx.read(|cx| view.read(cx).body(cx).to_string()),
        "Added PRs."
    );

    let saved = cx.read(|cx| workspace.read(cx).snapshot(cx));
    assert_eq!(
        saved
            .panels
            .iter()
            .map(|panel| &panel.kind)
            .collect::<Vec<_>>(),
        [&PanelKind::PullRequest {
            dir: repo.0.clone()
        }]
    );
}

#[gpui::test]
fn task_panel_opens_an_agents_pr(cx: &mut TestAppContext) {
    use plex::task_view::{OpenPr, TaskView};
    let task = Task {
        id: "GH-1".into(),
        title: "GitHub PRs".into(),
        agents: vec![TaskAgent {
            name: "prs".into(),
            branch: "GH-1/prs".into(),
            worktree: PathBuf::from("/w/prs"),
            ..TaskAgent::default()
        }],
        ..Task::default()
    };
    cx.update(plex::init);
    let (view, cx) =
        cx.add_window_view(|_, cx| TaskView::with_task(task, PathBuf::from("/tasks/GH-1"), cx));
    let opened = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &OpenPr, _| {
            seen.borrow_mut().push(event.worktree.clone())
        })
        .detach()
    });
    cx.run_until_parked();
    click(cx, "task-agent-pr-0");
    assert_eq!(*opened.borrow(), [PathBuf::from("/w/prs")]);
}

#[gpui::test]
fn failed_lookup_shows_the_error_to_retry(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("pr.json"), "not json").unwrap();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(
        &view,
        cx,
        "the error",
        |shown| matches!(shown, Shown::Missing(Setup::Failed(err)) if err.starts_with("Couldn't look up")),
    );
    assert!(cx.debug_bounds("pr-check-again").is_some());
}

#[test]
fn branch_changes_are_the_commits_and_diff_since_the_base() {
    let (repo, _bare) = repo_on_github();
    // Uncommitted work isn't in the PR.
    std::fs::write(repo.0.join("a.txt"), "changed\n").unwrap();
    let changes = github::branch_changes(&repo.0, "origin", "main", "HEAD").unwrap();
    assert_eq!(changes.commits, "- Add feature");
    assert!(changes.diff.contains("b.txt | 1 +"), "{}", changes.diff);
    assert!(changes.diff.contains("+two"), "{}", changes.diff);
    assert!(!changes.diff.contains("+changed"), "{}", changes.diff);
    // Without the remote's branch, the local one.
    let changes = github::branch_changes(&repo.0, "nowhere", "main", "HEAD").unwrap();
    assert_eq!(changes.commits, "- Add feature");
    assert!(github::branch_changes(&repo.0, "origin", "no-such-branch", "HEAD").is_err());
}

#[gpui::test]
fn generate_fills_the_description_from_the_template(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (claude_dir, claude) = fake_claude();
    let (repo, _bare) = repo_on_github();
    std::fs::create_dir_all(repo.0.join(".github")).unwrap();
    std::fs::write(
        repo.0.join(".github/pull_request_template.md"),
        "## Why\n\n- [ ] Tested\n",
    )
    .unwrap();
    let (view, cx) = open_pr_view_with(cx, &repo.0, &gh, &claude);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    assert_eq!(cx.read(|cx| view.read(cx).has_template()), Some(true));
    view.update(cx, |view, cx| view.set_text("My PR", "Old text", cx));

    click(cx, "pr-generate");
    let generated = view.clone();
    wait_until(cx, "the description", move |cx| {
        cx.read(|cx| !generated.read(cx).is_generating())
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).body(cx).to_string()),
        "## Summary\n\nAdds the feature."
    );
    assert_eq!(
        cx.read(|cx| view.read(cx).error().map(str::to_string)),
        None
    );
    let args = std::fs::read_to_string(claude_dir.0.join("args")).unwrap();
    assert_eq!(args, format!("{}\n", github::DESCRIBE_ARGS.join("\n")));
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("The pull request's title: My PR"),
        "{prompt}"
    );
    assert!(prompt.contains("<template>\n## Why\n\n- [ ] Tested\n</template>"));
    assert!(prompt.contains("- Add feature"));
    assert!(prompt.contains("+two"));
}

#[gpui::test]
fn generate_sends_the_typed_instructions(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (claude_dir, claude) = fake_claude();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view_with(cx, &repo.0, &gh, &claude);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    cx.update(|window, _| window.activate_window());
    click(cx, "pr-instructions");
    cx.simulate_input("Mention ABC-1");

    let generate = |cx: &mut VisualTestContext| {
        click(cx, "pr-generate");
        let generated = view.clone();
        wait_until(cx, "the description", move |cx| {
            cx.read(|cx| !generated.read(cx).is_generating())
        });
        std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap()
    };
    let prompt = generate(cx);
    assert!(
        prompt.contains("<instructions>\nMention ABC-1\n</instructions>"),
        "{prompt}"
    );
    assert!(prompt.contains("they take precedence"));

    // Kept for generating again.
    std::fs::remove_file(claude_dir.0.join("prompt")).unwrap();
    let prompt = generate(cx);
    assert!(prompt.contains("Mention ABC-1"), "{prompt}");

    // A cleared box adds nothing.
    view.update(cx, |view, cx| view.set_instructions("  ", cx));
    let prompt = generate(cx);
    assert!(!prompt.contains("<instructions>"), "{prompt}");
}

#[gpui::test]
fn generate_shows_why_it_failed(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (claude_dir, claude) = fake_claude();
    std::fs::write(claude_dir.0.join("fail"), "").unwrap();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view_with(cx, &repo.0, &gh, &claude);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    view.update(cx, |view, cx| view.set_text("My PR", "Kept", cx));
    click(cx, "pr-generate");
    let failed = view.clone();
    wait_until(cx, "the error", move |cx| {
        cx.read(|cx| failed.read(cx).error().is_some())
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).error().map(str::to_string)),
        Some("Generating the description failed: Not logged in · Please run /login".into())
    );
    assert_eq!(cx.read(|cx| view.read(cx).body(cx).to_string()), "Kept");
    assert!(!cx.read(|cx| view.read(cx).is_generating()));

    // No claude at all.
    let missing = claude_dir.0.join("no-claude");
    view.update(cx, |view, _| view.set_claude(missing));
    view.update(cx, |view, cx| view.generate(cx));
    let failed = view.clone();
    wait_until(cx, "the error", move |cx| {
        cx.read(|cx| {
            failed
                .read(cx)
                .error()
                .is_some_and(|err| err.contains("failed to run Claude Code"))
        })
    });
}

#[gpui::test]
fn hint_shows_only_without_a_template(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    assert_eq!(cx.read(|cx| view.read(cx).has_template()), Some(false));
    assert!(cx.debug_bounds("pr-template-hint").is_some());
    assert!(cx.debug_bounds("pr-generate").is_some());

    // Looked up again with the setup.
    std::fs::write(repo.0.join("PULL_REQUEST_TEMPLATE.md"), "## What\n").unwrap();
    view.update(cx, |view, cx| view.check(cx));
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    assert_eq!(cx.read(|cx| view.read(cx).has_template()), Some(true));
}

#[gpui::test]
fn generate_is_offered_for_an_open_pr(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    let (claude_dir, claude) = fake_claude();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view_with(cx, &repo.0, &gh, &claude);
    wait_for(&view, cx, "the PR", |shown| matches!(shown, Shown::Pr(..)));
    click(cx, "pr-generate");
    let generated = view.clone();
    wait_until(cx, "the description", move |cx| {
        cx.read(|cx| !generated.read(cx).is_generating())
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).body(cx).to_string()),
        "## Summary\n\nAdds the feature."
    );
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("The pull request's title: My PR"),
        "{prompt}"
    );
    assert!(prompt.contains("The repo has no pull request template"));
}

#[gpui::test]
fn task_agents_pr_button_opens_the_worktrees_pr_panel(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![Task {
            id: "GH-1".into(),
            title: "GitHub PRs".into(),
            agents: vec![TaskAgent {
                name: "prs".into(),
                repo: repo.0.clone(),
                branch: "feat".into(),
                worktree: repo.0.clone(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_task("GH-1", window, cx)
    });
    cx.run_until_parked();
    click(cx, "task-agent-pr-0");
    let prs = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            workspace
                .read(cx)
                .panels()
                .iter()
                .filter_map(|panel| panel.view.clone().downcast::<PrView>().ok())
                .map(|view| view.read(cx).dir().to_path_buf())
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(prs(cx), std::slice::from_ref(&repo.0));

    // The sidebar's PR button for the worktree focuses the same panel.
    let dir = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_new_panel(PanelType::PullRequest, dir, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(prs(cx), std::slice::from_ref(&repo.0));
}

#[gpui::test]
fn create_form_previews_the_description(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    view.update(cx, |view, cx| {
        view.set_text("My PR", "## Why\n\n- **one**\n- two", cx)
    });
    assert!(cx.debug_bounds("pr-body-preview").is_none());

    click(cx, "pr-body-preview-toggle");
    assert!(cx.read(|cx| view.read(cx).previewing()));
    assert!(cx.debug_bounds("pr-body-preview").is_some());
    // The heading and both list items.
    assert!(cx.debug_bounds("markdown-block-2").is_some());

    click(cx, "pr-body-preview-toggle");
    assert!(!cx.read(|cx| view.read(cx).previewing()));
    // The text box is back, with the text unchanged.
    assert_eq!(
        cx.read(|cx| view.read(cx).body(cx).to_string()),
        "## Why\n\n- **one**\n- two"
    );
}

#[gpui::test]
fn existing_pr_previews_its_description(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the PR", |shown| matches!(shown, Shown::Pr(..)));
    click(cx, "pr-body-preview-toggle");
    assert!(cx.read(|cx| view.read(cx).previewing()));
    assert!(cx.debug_bounds("pr-body-preview").is_some());
    assert!(cx.debug_bounds("markdown-block-0").is_some());
    // Updating still sends the text.
    click(cx, "pr-update");
    let dir = gh_dir.0.clone();
    wait_until(cx, "the edit", move |_| {
        std::fs::read_to_string(dir.join("log")).is_ok_and(|log| log.contains("pr edit"))
    });
    wait_for(&view, cx, "the reload", |shown| {
        matches!(shown, Shown::Pr(..))
    });
    assert_eq!(body(&gh_dir), "Old body");
}

#[gpui::test]
fn preview_shows_what_generate_wrote(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (_claude_dir, claude) = fake_claude();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view_with(cx, &repo.0, &gh, &claude);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    view.update(cx, |view, cx| view.set_text("My PR", "", cx));
    click(cx, "pr-body-preview-toggle");
    assert!(cx.debug_bounds("pr-body-preview-empty").is_some());
    assert!(cx.debug_bounds("markdown-block-0").is_none());

    view.update(cx, |view, cx| view.set_text("My PR", "Typed", cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("markdown-block-0").is_some());
    assert!(cx.debug_bounds("markdown-block-1").is_none());

    // "## Summary\n\nAdds the feature.": a second block, drawn while still previewing.
    click(cx, "pr-generate");
    let generated = view.clone();
    wait_until(cx, "the description", move |cx| {
        cx.read(|cx| !generated.read(cx).is_generating())
    });
    assert!(cx.read(|cx| view.read(cx).previewing()));
    assert!(cx.debug_bounds("markdown-block-1").is_some());
}

// `PR_JSON` as a merged PR.
fn merged_pr_json() -> String {
    PR_JSON.replace(r#""state":"OPEN""#, r#""state":"MERGED""#)
}

#[test]
fn branch_pr_finds_the_newest_pr_of_any_state() {
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    assert_eq!(github::branch_pr(&gh, &repo.0), Ok(None));
    assert!(log(&gh_dir).contains(
        "pr list --repo=me/plex --head=feat --state=all --limit=1 --json=number,url,title,body,state,isDraft,baseRefName\n"
    ));
    // Not `check`'s setup steps: no `auth status` or `repo view`.
    assert!(!log(&gh_dir).contains("auth status"));

    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    let pr = github::branch_pr(&gh, &repo.0).unwrap().unwrap();
    assert_eq!((pr.number, pr.state.as_str()), (7, "OPEN"));
    std::fs::write(gh_dir.0.join("pr.json"), merged_pr_json()).unwrap();
    let pr = github::branch_pr(&gh, &repo.0).unwrap().unwrap();
    assert_eq!(pr.state, "MERGED");

    // Can't be told: gh failing or missing, detached HEAD, no GitHub remote.
    std::fs::write(gh_dir.0.join("pr.json"), "not json").unwrap();
    assert!(github::branch_pr(&gh, &repo.0).is_err());
    assert!(github::branch_pr(&gh_dir.0.join("no-gh"), &repo.0).is_err());
    git(&repo.0, &["checkout", "-q", "--detach"]);
    assert!(github::branch_pr(&gh, &repo.0).is_err());
    let plain = TempDir::new();
    git(&plain.0, &["init", "-q"]);
    assert!(github::branch_pr(&gh, &plain.0).is_err());
}

#[gpui::test]
fn merged_pr_shows_above_the_create_form(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("pr.json"), merged_pr_json()).unwrap();
    let (repo, _bare) = repo_on_github();
    let (view, cx) = open_pr_view(cx, &repo.0, &gh);
    wait_for(&view, cx, "the form", |shown| {
        matches!(shown, Shown::Create(_))
    });
    let closed = cx.read(|cx| view.read(cx).closed().map(|pr| pr.number));
    assert_eq!(closed, Some(7));
    assert!(cx.debug_bounds("pr-closed").is_some());
    assert!(cx.debug_bounds("pr-create").is_some());
    click(cx, "pr-closed-link");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/plex/pull/7")
    );
}

#[gpui::test]
fn task_agent_row_shows_its_pr(cx: &mut TestAppContext) {
    use plex::pr_status::{PrStatus, PrStatuses};
    use plex::task_view::TaskView;
    let task = Task {
        id: "GH-1".into(),
        title: "GitHub PRs".into(),
        agents: vec![TaskAgent {
            name: "prs".into(),
            branch: "GH-1/prs".into(),
            worktree: PathBuf::from("/w/prs"),
            ..TaskAgent::default()
        }],
        ..Task::default()
    };
    cx.update(plex::init);
    let statuses = cx.new(|_| PrStatuses::new(PathBuf::from("/no/gh")));
    let (view, cx) =
        cx.add_window_view(|_, cx| TaskView::with_task(task, PathBuf::from("/tasks/GH-1"), cx));
    view.update(cx, |view, cx| view.set_pr_statuses(statuses.clone(), cx));
    cx.run_until_parked();
    // The lookup can't tell (no such folder): the plain button.
    let status =
        |cx: &mut VisualTestContext| cx.read(|cx| statuses.read(cx).get(Path::new("/w/prs")));
    assert_eq!(status(cx), PrStatus::Unknown);
    assert!(cx.debug_bounds("task-agent-pr-0").is_some());
    assert!(cx.debug_bounds("task-pr-refresh").is_some());

    statuses.update(cx, |statuses, cx| {
        statuses.set(PathBuf::from("/w/prs"), PrStatus::NoPr, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-pr-web-0").is_none());

    let pr: Vec<github::PullRequest> = serde_json::from_str(PR_JSON).unwrap();
    statuses.update(cx, |statuses, cx| {
        statuses.set(PathBuf::from("/w/prs"), PrStatus::Pr(pr[0].clone()), cx)
    });
    cx.run_until_parked();
    let badge = cx.debug_bounds("task-agent-pr-0").unwrap();
    // `#7` next to the icon: wider than the icon alone.
    assert!(badge.size.width > badge.size.height * 1.5, "{badge:?}");
    click(cx, "task-agent-pr-web-0");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/plex/pull/7")
    );
}

#[gpui::test]
fn task_panel_looks_up_and_refreshes_the_agents_prs(cx: &mut TestAppContext) {
    use plex::pr_status::PrStatus;
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![Task {
            id: "GH-1".into(),
            title: "GitHub PRs".into(),
            agents: vec![TaskAgent {
                name: "prs".into(),
                repo: repo.0.clone(),
                branch: "feat".into(),
                worktree: repo.0.clone(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace
    });
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_task("GH-1", window, cx)
    });
    let dir = repo.0.clone();
    let status = move |cx: &VisualTestContext| {
        cx.read(|cx| workspace.read(cx).pr_statuses().read(cx).get(&dir))
    };
    wait_until(cx, "no PR", |cx| status(cx) == PrStatus::NoPr);

    // Made meanwhile (e.g. on GitHub): the refresh button finds it.
    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    click(cx, "task-pr-refresh");
    wait_until(cx, "the PR", |cx| matches!(status(cx), PrStatus::Pr(_)));
    assert!(cx.debug_bounds("task-agent-pr-web-0").is_some());

    // Merged: the PR panel finds it and the row shows it merged.
    std::fs::write(gh_dir.0.join("pr.json"), merged_pr_json()).unwrap();
    click(cx, "task-agent-pr-0");
    wait_until(
        cx,
        "merged",
        |cx| matches!(status(cx), PrStatus::Pr(pr) if pr.state == "MERGED"),
    );
}

#[gpui::test]
fn sidebar_pr_is_looked_up_again_when_the_branch_changes(cx: &mut TestAppContext) {
    use plex::pr_status::PrStatus;
    let (gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    std::fs::write(gh_dir.0.join("pr.json"), PR_JSON).unwrap();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&WorkspaceState::default(), messages, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace.add_repos(vec![repo.0.clone()], cx);
        workspace
    });
    let dir = repo.0.canonicalize().unwrap();
    let status = move |cx: &VisualTestContext| {
        cx.read(|cx| workspace.read(cx).pr_statuses().read(cx).get(&dir))
    };
    wait_until(cx, "the PR", |cx| matches!(status(cx), PrStatus::Pr(_)));

    // Checked out in a terminal: the new branch has none, so the old one's PR goes. The git
    // dir watcher runs on a real OS thread: poll, advancing the fake clock past its debounce.
    std::fs::remove_file(gh_dir.0.join("pr.json")).unwrap();
    git(&repo.0, &["checkout", "-q", "-b", "other"]);
    wait_until(cx, "no PR", |cx| {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(200));
        status(cx) == PrStatus::NoPr
    });
}

#[gpui::test]
fn worktree_pr_panel_names_its_repo_in_its_color(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let (repo, _bare) = repo_on_github();
    let feat = plex::git::add_worktree(&repo.0, "wt-feat").unwrap();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&WorkspaceState::default(), messages, cx);
        workspace.set_gh_program(gh.clone(), cx);
        workspace.add_repos(vec![repo.0.clone()], cx);
        workspace
    });
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_pr(feat.clone(), window, cx)
    });
    let view = cx.read(|cx| {
        let panel = workspace.read(cx).panels()[0].view.clone();
        panel.downcast::<PrView>().unwrap()
    });
    let repo_name = plex::paths::folder_name(&repo.0);
    let color = cx.read(|cx| workspace.read(cx).color_of_worktree(&feat, cx));
    assert_eq!(
        cx.read(|cx| view.read(cx).place().cloned()),
        Some((format!("{repo_name} · wt-feat"), color))
    );
}
