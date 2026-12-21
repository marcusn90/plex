//! Stacked PRs across dependent tasks (docs/TASKS.md, "Stacked PRs across tasks"): a dependent
//! task's agent's PR panel against real git repos in temp dirs and a stand-in `gh`.

mod common;

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::pr_view::{AskAgent, PrView, Shown, StackedOn};
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{AgentBase, Task, TaskAgent};

// A stand-in `gh` in its own folder: logs its args to `log` there, lists `pr-<head>.json` as
// branch <head>'s PR, and `pr create` makes one (#12, #13, …) into that file; its stack
// extension is installed.
fn fake_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
head=""; base=""
for a in "$@"; do case "$a" in --head=*) head="${a#--head=}";; --base=*) base="${a#--base=}";; esac; done
case "$1 $2" in
  "--version "*) echo "gh version 2.63.0" ;;
  "auth status") ;;
  "repo view") echo '{"nameWithOwner":"me/plex","defaultBranchRef":{"name":"main"}}' ;;
  "pr list") if [ -f "$d/pr-$head.json" ]; then cat "$d/pr-$head.json"; else echo '[]'; fi ;;
  "pr create") cat > "$d/body"; n=$(( $(cat "$d/n" 2>/dev/null || echo 11) + 1 )); echo $n > "$d/n"
    echo "https://github.com/me/plex/pull/$n"
    echo "[{\"number\":$n,\"url\":\"https://github.com/me/plex/pull/$n\",\"title\":\"T\",\"body\":\"\",\"state\":\"OPEN\",\"isDraft\":false,\"baseRefName\":\"$base\"}]" > "$d/pr-$head.json" ;;
  "pr edit") ;;
  "extension list") printf 'gh stack\tgithub/gh-stack\tv0.3.1\n' ;;
  "stack link") echo "Linked" ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&dir.0, "gh", body);
    (dir, gh)
}

fn log(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("log")).unwrap_or_default()
}

/// Makes branch `head`'s PR #`number` in `state`, merging into `base`, as the stand-in lists it.
fn set_pr(gh_dir: &TempDir, head: &str, number: u64, state: &str, base: &str) {
    let json = format!(
        r#"[{{"number":{number},"url":"https://github.com/me/plex/pull/{number}","title":"PR {number}","body":"","state":"{state}","isDraft":false,"baseRefName":"{base}"}}]"#
    );
    std::fs::write(gh_dir.0.join(format!("pr-{head}.json")), json).unwrap();
}

/// A repo with an origin on github.com, served from a local bare repo by a stand-in ssh, `main`
/// pushed; task a's agent's worktree on `a-dev` (one commit, not pushed) and task b's on
/// `b-dev`, started from `a-dev` (one more commit). Returns (repo, a's worktree, b's).
fn chain_repo(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "plex"),
        ("user.email", "plex@test"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let bare = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    // ssh's last arg is the remote command (`git-upload-pack 'me/plex.git'`); run it on the
    // bare repo instead.
    let body = format!(
        r#"for a; do last="$a"; done
case "$last" in
  git-upload-pack*) exec git upload-pack '{bare}' ;;
  git-receive-pack*) exec git receive-pack '{bare}' ;;
esac
exit 1"#,
        bare = bare.display()
    );
    let ssh = common::script(&tmp.0, "ssh", &body);
    git(&repo, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(
        &repo,
        &["remote", "add", "origin", "git@github.com:me/plex.git"],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    let a = tmp.0.join("a");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "a-dev", a.to_str().unwrap()],
    );
    std::fs::write(a.join("b.txt"), "a's\n").unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-q", "-m", "Task a"]);
    let b = tmp.0.join("b");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "b-dev",
            b.to_str().unwrap(),
            "a-dev",
        ],
    );
    std::fs::write(b.join("c.txt"), "b's\n").unwrap();
    git(&b, &["add", "."]);
    git(&b, &["commit", "-q", "-m", "Task b"]);
    (repo, a.canonicalize().unwrap(), b.canonicalize().unwrap())
}

/// Task a with its agent on `a-dev`, task b depending on it with its agent started from there.
fn chain_tasks(repo: &Path, a: &Path, b: &Path) -> Vec<Task> {
    let agent = |branch: &str, worktree: &Path, base: Option<AgentBase>| TaskAgent {
        name: "dev".into(),
        repo: repo.to_path_buf(),
        branch: branch.into(),
        worktree: worktree.to_path_buf(),
        base,
        ..TaskAgent::default()
    };
    vec![
        Task {
            id: "a".into(),
            title: "Task A".into(),
            agents: vec![agent("a-dev", a, None)],
            ..Task::default()
        },
        Task {
            id: "b".into(),
            title: "Task B".into(),
            depends_on: vec!["a".into()],
            agents: vec![agent(
                "b-dev",
                b,
                Some(AgentBase {
                    task: "a".into(),
                    branch: "a-dev".into(),
                }),
            )],
            ..Task::default()
        },
    ]
}

/// A workspace with `tasks`, its PR panel open on `dir`.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tasks: Vec<Task>,
    gh: &Path,
    dir: &Path,
) -> (Entity<Workspace>, Entity<PrView>, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let gh = gh.to_path_buf();
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh, cx);
        workspace
    });
    let dir = dir.to_path_buf();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_pr(dir, window, cx);
    });
    cx.run_until_parked();
    let view = cx.read(|cx| {
        (workspace.read(cx).panels().iter())
            .find_map(|panel| panel.view.clone().downcast::<PrView>().ok())
            .unwrap()
    });
    (workspace, view, cx)
}

/// A PR panel on `dir` on its own, stacked on task a's `a-dev`.
fn open_stacked<'a>(
    cx: &'a mut TestAppContext,
    dir: &Path,
    gh: &Path,
) -> (Entity<PrView>, &'a mut VisualTestContext) {
    cx.update(plex::init);
    let (dir, gh) = (dir.to_path_buf(), gh.to_path_buf());
    let (view, cx) = cx.add_window_view(|_, cx| PrView::new(dir, gh, PathBuf::from("claude"), cx));
    view.update(cx, |view, cx| {
        let on = StackedOn {
            task: "a".into(),
            branch: "a-dev".into(),
            below: vec!["a-dev".into()],
            linked: false,
        };
        view.set_stacked_on(Some(on), cx)
    });
    cx.run_until_parked();
    (view, cx)
}

fn wait_for(
    view: &Entity<PrView>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&PrView) -> bool,
) {
    let view = view.clone();
    wait_until(cx, what, move |cx| cx.read(|cx| done(view.read(cx))));
}

/// What the panel asks its agent (`AskAgent`), collected.
fn asked(view: &Entity<PrView>, cx: &mut VisualTestContext) -> Rc<RefCell<Vec<String>>> {
    let asked = Rc::new(RefCell::new(Vec::new()));
    let sink = asked.clone();
    cx.update(|_, cx| {
        cx.subscribe(view, move |_, event: &AskAgent, _| {
            sink.borrow_mut().push(event.0.clone())
        })
        .detach()
    });
    asked
}

#[gpui::test]
fn dependent_agents_pr_merges_into_the_dependencys_branch(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b) = chain_repo(&tmp);
    let (_workspace, view, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh, &b);
    wait_for(&view, cx, "the form", |view| {
        matches!(view.shown(), Shown::Create(_))
    });
    assert_eq!(cx.read(|cx| view.read(cx).base(cx).to_string()), "a-dev");
    assert!(cx.debug_bounds("pr-stacked-on").is_some());

    // a-dev isn't on GitHub yet: Create says so, and makes nothing.
    view.update(cx, |view, cx| view.set_text("B", "Builds on A", cx));
    click(cx, "pr-create");
    wait_for(&view, cx, "the error", |view| view.error().is_some());
    let error = cx.read(|cx| view.read(cx).error().unwrap().to_string());
    assert!(
        error.contains("Task a's branch a-dev isn't on GitHub yet")
            && error.contains("make task a's PR first"),
        "{error}"
    );
    assert!(!log(&gh_dir).contains("pr create"));

    git(&a, &["push", "-q", "origin", "a-dev"]);
    click(cx, "pr-create");
    wait_for(&view, cx, "the PR", |view| {
        matches!(view.shown(), Shown::Pr(..))
    });
    assert!(
        log(&gh_dir).contains("pr create --repo=me/plex --head=b-dev --base=a-dev"),
        "{}",
        log(&gh_dir)
    );
}

#[gpui::test]
fn link_as_stack_links_the_chains_prs_bottom_first(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    let (workspace, view, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh, &b);
    wait_for(&view, cx, "the PRs", |view| {
        matches!(view.shown(), Shown::Pr(..)) && view.dep_pr().is_some()
    });
    assert!(cx.debug_bounds("pr-dep-pr").is_some());
    click(cx, "pr-chain-link");
    wait_until(cx, "the link", |cx| {
        cx.read(|cx| workspace.read(cx).tasks()[1].agents[0].chain_linked)
    });
    assert!(
        log(&gh_dir).contains(
            "stack link https://github.com/me/plex/pull/1 https://github.com/me/plex/pull/2\n"
        ),
        "{}",
        log(&gh_dir)
    );
    wait_for(&view, cx, "linked", |view| {
        view.stacked_on().is_some_and(|on| on.linked) && !view.can_link_chain()
    });
    assert!(cx.debug_bounds("pr-chain-linked").is_some());

    // Task b's panel shows its agent's PR stacked on task a's: the chain's two PRs.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_task("b", window, cx)
    });
    wait_until(cx, "the chain's PRs", |cx| {
        cx.debug_bounds("task-agent-chain-0-count-2").is_some()
    });
}

#[gpui::test]
fn retargets_once_the_dependencys_pr_merged(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (_repo, _a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "MERGED", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    let (view, cx) = open_stacked(cx, &b, &gh);
    let asked = asked(&view, cx);
    wait_for(&view, cx, "the retarget", |view| {
        view.retarget().as_deref() == Some("main")
    });
    assert!(cx.debug_bounds("pr-dep-merged").is_some());
    // Merged: nothing to link any more.
    assert!(cx.debug_bounds("pr-chain-link").is_none());

    click(cx, "pr-retarget");
    wait_until(cx, "the edit", |_| {
        log(&gh_dir).contains("pr edit 2 --repo=me/plex --base=main\n")
    });

    click(cx, "pr-dep-rebase");
    let asked = asked.borrow();
    assert!(
        asked.len() == 1 && asked[0].contains("`git rebase --onto origin/main a-dev`"),
        "{asked:?}"
    );
}

#[gpui::test]
fn dependencys_branch_moving_asks_the_agent_to_merge_it(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (_repo, a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    assert!(!plex::git::lacks_commits_of(&b, "a-dev"));
    let (view, cx) = open_stacked(cx, &b, &gh);
    let asked = asked(&view, cx);
    wait_for(&view, cx, "the dependency's PR", |view| {
        view.dep_pr().is_some()
    });
    assert!(!cx.read(|cx| view.read(cx).dep_moved()));
    assert!(cx.debug_bounds("pr-dep-moved").is_none());

    // Task a's agent commits more after b started.
    std::fs::write(a.join("b.txt"), "a's, more\n").unwrap();
    git(&a, &["commit", "-q", "-am", "More of task a"]);
    assert!(plex::git::lacks_commits_of(&b, "a-dev"));
    view.update(cx, |view, cx| view.check(cx));
    wait_for(&view, cx, "moved", |view| view.dep_moved());
    assert!(cx.debug_bounds("pr-dep-moved").is_some());
    click(cx, "pr-dep-merge");
    assert!(
        asked.borrow().len() == 1 && asked.borrow()[0].contains("`git merge a-dev`"),
        "{:?}",
        asked.borrow()
    );

    // Merged into b: not moved any more.
    git(&b, &["merge", "-q", "--no-edit", "a-dev"]);
    assert!(!plex::git::lacks_commits_of(&b, "a-dev"));
    // No such branch: nothing moved.
    assert!(!plex::git::lacks_commits_of(&b, "gone"));
}

#[gpui::test]
fn ask_agent_to_merge_sends_it_follow_up_work(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    std::fs::write(a.join("b.txt"), "a's, more\n").unwrap();
    git(&a, &["commit", "-q", "-am", "More of task a"]);
    let (workspace, view, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh, &b);
    let claude = common::script(&tmp.0, "claude", "exec sleep 30");
    workspace.update(cx, |workspace, cx| {
        workspace.set_workspaces_dir(tmp.0.join("workspaces"));
        workspace.set_agents_dir(tmp.0.join("agents"));
        workspace.set_claude_program(claude.to_string_lossy().into_owned());
        workspace.add_repos(vec![repo.clone()], cx);
    });
    wait_for(&view, cx, "moved", |view| view.dep_moved());
    click(cx, "pr-dep-merge");
    let dir = cx.read(|cx| workspace.read(cx).task_dir("b").unwrap());
    let follow_up = dir.join("agents/dev/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");
}
