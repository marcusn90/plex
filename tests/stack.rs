//! Stacked PRs: `stack.rs` against real git repos in temp dirs, and the split panel with a
//! stand-in `claude`.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, git};
use plex::split_view::{Split, SplitView};
use plex::stack::{self, Side, Stack};

// The base file: a function under a doc comment, then another one.
const LIB: &str = "\
/// Adds one.
fn add(x: i32) -> i32 {
    x + 1
}

fn unused() {}

/// Subtracts one.
fn sub(x: i32) -> i32 {
    x - 1
}
";

// `feat`'s version: a doc comment reworded (docs) and a body changed (logic), far apart.
const LIB_FEAT: &str = "\
/// Adds one to `x`.
fn add(x: i32) -> i32 {
    x + 1
}

fn unused() {}

/// Subtracts one.
fn sub(x: i32) -> i32 {
    x - 2
}
";

/// A repo on `main` with `lib.rs` and `README.md`, and a worktree on branch `feat` (made from
/// it) whose commit changes both files; its identity is in the repo's config, as Plex's own git
/// calls (`commit-tree`) need one. Returns the repo and the worktree.
fn repo_with_feature(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "plex"]);
    git(&repo, &["config", "user.email", "plex@test"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.join("lib.rs"), LIB).unwrap();
    std::fs::write(repo.join("README.md"), "# Lib\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let worktree = tmp.0.join("feat");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            worktree.to_str().unwrap(),
        ],
    );
    std::fs::write(worktree.join("lib.rs"), LIB_FEAT).unwrap();
    std::fs::write(worktree.join("README.md"), "# Lib\n\nAdds and subtracts.\n").unwrap();
    git(&worktree, &["commit", "-q", "-am", "Feature"]);
    (repo, worktree.canonicalize().unwrap())
}

fn show(dir: &Path, object: &str) -> String {
    git(dir, &["show", object])
}

/// Sides by file and content: docs for README.md and the doc comment, else logic.
fn sides_of(source: &stack::Source) -> Vec<Side> {
    source
        .hunks
        .iter()
        .map(|hunk| {
            if hunk.path == "README.md" || hunk.body.contains("Adds one to") {
                Side::Docs
            } else {
                Side::Logic
            }
        })
        .collect()
}

#[test]
fn split_builds_core_with_the_logic_and_docs_with_the_branchs_tree() {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let head = git(&worktree, &["rev-parse", "HEAD"]);
    let status = git(&worktree, &["status", "--porcelain"]);

    let source = stack::load(&worktree, None).unwrap();
    assert_eq!(source.branch, "feat");
    assert_eq!(source.base, "main");
    assert_eq!(source.hunks.len(), 3);
    let stack = Stack::new(&source.base, &source.branch);
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();

    // Core: the merge-base plus only the logic hunk.
    let core_lib = show(&repo, "feat-core:lib.rs");
    assert_eq!(core_lib, LIB.replace("x - 1", "x - 2"));
    assert_eq!(show(&repo, "feat-core:README.md"), "# Lib\n");
    let main = git(&repo, &["rev-parse", "main"]);
    assert_eq!(git(&repo, &["rev-parse", "feat-core^"]), main);
    // Docs: exactly the branch's tree, on core.
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^"]),
        git(&repo, &["rev-parse", "feat-core"])
    );
    let docs_diff = git(&repo, &["diff", "--stat", "feat-core", "feat-docs"]);
    assert!(docs_diff.contains("README.md") && docs_diff.contains("lib.rs"));
    assert!(git(&repo, &["diff", "feat-core", "feat-docs"]).contains("+/// Adds one to `x`."));
    assert!(!git(&repo, &["diff", "feat-core", "feat-docs"]).contains("x - 2"));

    // The agent's branch and worktree are untouched.
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&worktree, &["status", "--porcelain"]), status);
    assert_eq!(git(&worktree, &["branch", "--show-current"]), "feat\n");
}

#[test]
fn split_refuses_uncommitted_changes_and_one_sided_splits() {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    let source = stack::load(&worktree, None).unwrap();
    let stack = Stack::new("main", "feat");
    let all_logic = vec![Side::Logic; source.hunks.len()];
    let err = stack::build(&worktree, &source, &all_logic, &stack).unwrap_err();
    assert!(err.contains("Nothing on the docs side"), "{err}");

    std::fs::write(worktree.join("lib.rs"), "changed\n").unwrap();
    let err = stack::load(&worktree, None).unwrap_err();
    assert!(err.contains("uncommitted changes"), "{err}");
}

#[test]
fn parts_push_with_lease_and_restack_after_a_squash_merge() {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let bare = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["fetch", "-q", "origin"]);

    let source = stack::load(&worktree, None).unwrap();
    let stack = Stack::new(&source.base, &source.branch);
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    stack::push(&worktree, "origin", &["feat-core", "feat-docs"]).unwrap();
    // A re-split rebuilds both (new commits) and force-pushes them over the old ones.
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    stack::push(&worktree, "origin", &["feat-core", "feat-docs"]).unwrap();
    assert_eq!(
        git(&bare, &["rev-parse", "feat-docs"]),
        git(&repo, &["rev-parse", "feat-docs"])
    );

    // The bottom PR is squash-merged on GitHub: main gets one new commit with core's tree.
    let squash = git(
        &bare,
        &[
            "commit-tree",
            "feat-core^{tree}",
            "-p",
            "main",
            "-m",
            "Squashed",
        ],
    );
    git(&bare, &["update-ref", "refs/heads/main", squash.trim()]);

    stack::restack(&worktree, &stack, "origin").unwrap();
    // The top part is main's tip plus only the docs changes now, pushed.
    assert_eq!(git(&bare, &["rev-parse", "feat-docs^"]), squash);
    let diff = git(&bare, &["diff", "--stat", "main", "feat-docs"]);
    assert!(
        diff.contains("README.md") && diff.contains("lib.rs"),
        "{diff}"
    );
    assert!(!git(&bare, &["diff", "main", "feat-docs"]).contains("x - 2"));
    assert_eq!(
        git(&bare, &["rev-parse", "feat-docs^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
}

// A stand-in `claude` in its own folder: writes its stdin to `prompt` there and prints
// `answer` (a classification), or fails while `fail` exists.
fn fake_claude(answer: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("answer"), answer).unwrap();
    let body = r#"d=$(dirname "$0")
cat > "$d/prompt"
if [ -f "$d/fail" ]; then echo "Not logged in" >&2; exit 1; fi
cat "$d/answer""#;
    let claude = common::script(&dir.0, "claude", body);
    (dir, claude)
}

/// The split panel for `worktree` (with `stack` from an earlier split), its `Split` events
/// collected, once Claude sorted the hunks.
fn open_split<'a>(
    cx: &'a mut gpui::TestAppContext,
    worktree: &Path,
    stack: Option<Stack>,
    claude: &Path,
) -> (
    gpui::Entity<SplitView>,
    std::rc::Rc<std::cell::RefCell<Vec<Stack>>>,
    &'a mut gpui::VisualTestContext,
) {
    cx.update(plex::init);
    let (dir, claude) = (worktree.to_path_buf(), claude.to_path_buf());
    let (view, cx) = cx.add_window_view(|_, cx| SplitView::new(dir, stack, claude, cx));
    let splits = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = splits.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &Split, _| {
            seen.borrow_mut().push(event.stack.clone())
        })
        .detach()
    });
    let ready = view.clone();
    common::wait_until(cx, "the sorted hunks", move |cx| {
        cx.read(|cx| {
            let view = ready.read(cx);
            view.source().is_some() && !view.is_loading() && !view.is_classifying()
        })
    });
    (view, splits, cx)
}

fn sides(view: &gpui::Entity<SplitView>, cx: &mut gpui::VisualTestContext) -> Vec<Side> {
    cx.read(|cx| view.read(cx).sides().to_vec())
}

#[gpui::test]
fn split_view_sorts_hunks_and_moves_them_between_sides(cx: &mut gpui::TestAppContext) {
    use Side::*;
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    // Hunks in diff order: README.md, then lib.rs's doc comment and its `sub` body.
    let (claude_dir, claude) = fake_claude("```json\n{\"h1\": \"docs\", \"h2\": \"logic\"}\n```");
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    // h3 wasn't answered: logic.
    assert_eq!(sides(&view, cx), [Docs, Logic, Logic]);
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("<hunk id=\"h2\" file=\"lib.rs\">"),
        "{prompt}"
    );
    // The stack it makes, from the base up, and a tab per side with its counts.
    for selector in [
        "split-stack-diagram",
        "split-stack-base",
        "split-stack-part-0",
        "split-stack-part-1",
        "split-tab-logic",
        "split-tab-docs",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert_eq!(cx.read(|cx| view.read(cx).tab()), Logic);
    // The logic tab lists only lib.rs's two logic hunks, not README's docs one.
    assert!(cx.debug_bounds("split-file-logic-lib.rs").is_some());
    assert!(cx.debug_bounds("split-hunk-1").is_some());
    assert!(cx.debug_bounds("split-file-docs-README.md").is_none());

    // One hunk over to docs from the logic tab; then, on the docs tab, all of lib.rs's hunks
    // back to logic; then the first over again from the logic tab.
    common::click(cx, "split-hunk-toggle-1");
    assert_eq!(sides(&view, cx), [Docs, Docs, Logic]);
    common::click(cx, "split-tab-docs");
    assert_eq!(cx.read(|cx| view.read(cx).tab()), Docs);
    common::click(cx, "split-file-toggle-docs-lib.rs");
    assert_eq!(sides(&view, cx), [Docs, Logic, Logic]);
    common::click(cx, "split-tab-logic");
    common::click(cx, "split-hunk-toggle-1");
    assert_eq!(sides(&view, cx), [Docs, Docs, Logic]);

    common::click(cx, "split-build");
    let done = view.clone();
    common::wait_until(cx, "the branches", move |cx| {
        cx.read(|cx| done.read(cx).is_done())
    });
    assert_eq!(
        cx.read(|cx| view.read(cx).error().map(str::to_string)),
        None
    );
    assert_eq!(
        show(&repo, "feat-core:lib.rs"),
        LIB.replace("x - 1", "x - 2")
    );
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
    let splits = splits.borrow();
    assert_eq!(splits.len(), 1);
    assert_eq!(splits[0].base, "main");
    assert_eq!(splits[0].sides.len(), 3);
    assert!(cx.debug_bounds("split-status").is_some());
}

#[gpui::test]
fn split_view_shows_why_it_cant_sort_or_split(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    let (claude_dir, claude) = fake_claude("{}");
    std::fs::write(claude_dir.0.join("fail"), "").unwrap();
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    // Claude failed: all hunks stay logic, so there's nothing for the docs PR.
    assert_eq!(sides(&view, cx), [Side::Logic; 3]);
    assert!(cx.debug_bounds("split-error").is_some());
    common::click(cx, "split-build");
    let built = view.clone();
    common::wait_until(cx, "the build", move |cx| {
        cx.read(|cx| !built.read(cx).is_building())
    });
    let error = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert!(error.unwrap().contains("Nothing on the docs side"));
    assert!(splits.borrow().is_empty());
}

#[gpui::test]
fn re_split_keeps_earlier_sides_and_sorts_only_new_hunks(cx: &mut gpui::TestAppContext) {
    use Side::*;
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let (claude_dir, claude) =
        fake_claude("{\"h1\": \"docs\", \"h2\": \"docs\", \"h3\": \"logic\"}");
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    assert_eq!(sides(&view, cx), [Docs, Docs, Logic]);
    // The user overrides Claude: README goes with the logic.
    view.update(cx, |view, cx| view.toggle_hunk(0, cx));
    view.update(cx, |view, cx| view.split(cx));
    let done = view.clone();
    common::wait_until(cx, "the split", move |cx| {
        cx.read(|cx| done.read(cx).is_done())
    });
    // Its PRs were linked as a stack on GitHub since: a re-split keeps them linked.
    let stack = Stack {
        linked: true,
        ..splits.borrow()[0].clone()
    };

    // The agent goes on: a new file.
    std::fs::write(worktree.join("new.rs"), "/// New.\nfn new() {}\n").unwrap();
    git(&worktree, &["add", "new.rs"]);
    git(&worktree, &["commit", "-q", "-m", "More"]);
    std::fs::write(claude_dir.0.join("answer"), "{\"h1\": \"docs\"}").unwrap();
    std::fs::remove_file(claude_dir.0.join("prompt")).unwrap();

    let (view, splits, cx) = open_split(cx, &worktree, Some(stack), &claude);
    // Only the new hunk went to Claude, as h1.
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("<hunk id=\"h1\" file=\"new.rs\">"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("README") && !prompt.contains("Adds one to"),
        "{prompt}"
    );
    // README, lib.rs's two hunks, new.rs: the earlier sides, the override too.
    assert_eq!(sides(&view, cx), [Logic, Docs, Logic, Docs]);
    assert!(cx.debug_bounds("split-build").is_some());
    view.update(cx, |view, cx| view.split(cx));
    let done = view.clone();
    common::wait_until(cx, "the re-split", move |cx| {
        cx.read(|cx| done.read(cx).is_done())
    });
    assert_eq!(splits.borrow().len(), 1);
    assert!(splits.borrow()[0].linked);
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
    assert_eq!(
        show(&repo, "feat-core:README.md"),
        "# Lib\n\nAdds and subtracts.\n"
    );
    assert!(
        git(&repo, &["ls-tree", "--name-only", "feat-core"])
            .lines()
            .all(|f| f != "new.rs")
    );
}

// A stand-in `gh` in its own folder: logs its args to `log` there, lists `pr-<head>.json` as
// branch <head>'s PR, and `pr create` makes one (#12, #13, …) into that file. Its stack
// extension is installed unless `no-stack` exists there; `stack link` fails as on a repo
// without stacks while `link-fail` exists.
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
  "extension list") [ -f "$d/no-stack" ] || printf 'gh stack\tgithub/gh-stack\tv0.3.1\n' ;;
  "stack link") if [ -f "$d/link-fail" ]; then echo "not enabled" >&2; exit 9; fi; echo "Linked" ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&dir.0, "gh", body);
    (dir, gh)
}

/// `repo_with_feature` with an origin on github.com, served from a local bare repo (returned
/// last) by a stand-in ssh, `main` pushed.
fn repo_on_github(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let (repo, worktree) = repo_with_feature(tmp);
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
    (repo, worktree, bare)
}

fn agent_stack(
    ws: &gpui::Entity<plex::Workspace>,
    cx: &mut gpui::VisualTestContext,
) -> Option<Stack> {
    cx.read(|cx| ws.read(cx).tasks()[0].agents[0].stack.clone())
}

fn panel_of<V: 'static>(
    ws: &gpui::Entity<plex::Workspace>,
    kind: plex::panel::PanelType,
    cx: &mut gpui::VisualTestContext,
) -> gpui::Entity<V> {
    cx.read(|cx| {
        let panel = ws
            .read(cx)
            .panels()
            .iter()
            .find(|p| p.kind == kind)
            .unwrap();
        panel.view.clone().downcast::<V>().unwrap()
    })
}

fn gh_log(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("log")).unwrap_or_default()
}

/// Waits until the PR panel `pr` shows something `done` accepts.
fn wait_for_pr(
    pr: &gpui::Entity<plex::pr_view::PrView>,
    what: &str,
    done: fn(&plex::pr_view::Shown) -> bool,
    cx: &mut gpui::VisualTestContext,
) {
    let pr = pr.clone();
    common::wait_until(cx, what, move |cx| cx.read(|cx| done(pr.read(cx).shown())));
}

#[gpui::test]
fn split_task_agent_then_create_and_link_its_stacked_prs(cx: &mut gpui::TestAppContext) {
    use gpui::AppContext;
    use plex::panel::PanelType;
    use plex::pr_view::{PrView, Shown};
    use plex::state::WorkspaceState;
    use plex::task::{Task, TaskAgent};

    let tmp = TempDir::new();
    let (repo, worktree, bare) = repo_on_github(&tmp);
    let (gh_dir, gh) = fake_gh();
    std::fs::write(gh_dir.0.join("no-stack"), "").unwrap();
    let (claude_dir, claude) = fake_claude("{\"h1\": \"docs\", \"h2\": \"docs\"}");
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![Task {
            id: "T-1".into(),
            title: "Feature".into(),
            agents: vec![TaskAgent {
                name: "feat".into(),
                repo: repo.clone(),
                branch: "feat".into(),
                worktree: worktree.clone(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| plex::status::Messages::default());
        let mut ws = plex::Workspace::from_state(&state, messages, cx);
        ws.set_gh_program(gh.clone(), cx);
        ws.set_claude_program(claude.to_string_lossy().into_owned());
        ws
    });

    // From the task panel's agent row.
    ws.update_in(cx, |ws, window, cx| ws.open_task("T-1", window, cx));
    cx.run_until_parked();
    common::click(cx, "task-agent-0-open-split");
    let split = panel_of::<SplitView>(&ws, PanelType::Split, cx);
    let ready = split.clone();
    common::wait_until(cx, "the sorted hunks", move |cx| {
        cx.read(|cx| ready.read(cx).source().is_some() && !ready.read(cx).is_classifying())
    });
    common::click(cx, "split-build");
    common::wait_until(cx, "the saved stack", |cx| agent_stack(&ws, cx).is_some());
    let stack = agent_stack(&ws, cx).unwrap();
    assert_eq!(stack.sides.len(), 3);
    assert!(!stack.linked);
    // Built locally only: nothing is pushed before the PRs are made.
    assert!(git(&bare, &["branch", "--list", "feat-*"]).is_empty());

    // The split opened the PR panel on the stack: no PR for the whole branch.
    let pr = panel_of::<PrView>(&ws, PanelType::PullRequest, cx);
    wait_for_pr(&pr, "the stack view", |s| matches!(s, Shown::Stack(_)), cx);
    for selector in [
        "pr-stack",
        "pr-stack-base",
        "pr-stack-part-0",
        "pr-stack-part-1",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(cx.debug_bounds("pr-part-branch").is_none());
    assert!(cx.debug_bounds("pr-create").is_none());
    let titles = cx.read(|cx| {
        let pr = pr.read(cx);
        (
            pr.part_title(0, cx).to_string(),
            pr.part_title(1, cx).to_string(),
        )
    });
    assert_eq!(
        titles,
        ("Feature (logic)".into(), "Feature (docs & comments)".into())
    );

    // gh stack isn't installed: how to install it, and Create waits.
    assert!(!cx.read(|cx| pr.read(cx).has_stack_extension()));
    assert!(cx.debug_bounds("pr-stack-install").is_some());
    common::click(cx, "pr-stack-create");
    assert!(!gh_log(&gh_dir).contains("pr create"));
    std::fs::remove_file(gh_dir.0.join("no-stack")).unwrap();
    pr.update(cx, |pr, cx| pr.check(cx));
    let found = pr.clone();
    common::wait_until(cx, "the extension", move |cx| {
        cx.read(|cx| found.read(cx).has_stack_extension())
    });

    // Descriptions start collapsed; shown, raw then rendered as Markdown.
    assert!(!cx.read(|cx| pr.read(cx).part_expanded(1)));
    common::click(cx, "pr-stack-desc-toggle-1");
    assert!(cx.read(|cx| pr.read(cx).part_expanded(1)));
    assert!(cx.debug_bounds("pr-stack-body-1").is_some());
    pr.update(cx, |pr, cx| {
        pr.set_part_text(1, "Feature (docs & comments)", "# Docs\n", cx)
    });
    common::click(cx, "pr-stack-preview-toggle-1");
    assert!(cx.read(|cx| pr.read(cx).part_previewing(1)));
    assert!(cx.debug_bounds("pr-stack-preview-1").is_some());
    common::click(cx, "pr-stack-preview-toggle-1");
    assert!(!cx.read(|cx| pr.read(cx).part_previewing(1)));
    common::click(cx, "pr-stack-desc-toggle-1");
    assert!(!cx.read(|cx| pr.read(cx).part_expanded(1)));

    // Generate on the docs part describes its changes over the logic part only.
    std::fs::write(claude_dir.0.join("answer"), "Docs only.").unwrap();
    common::click(cx, "pr-stack-generate-1");
    let generated = pr.clone();
    common::wait_until(cx, "the description", move |cx| {
        cx.read(|cx| generated.read(cx).part_body(1, cx) == "Docs only.")
    });
    assert!(cx.read(|cx| pr.read(cx).part_expanded(1)));
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("Adds one to `x`") && !prompt.contains("x - 2"),
        "{prompt}"
    );

    // Create makes both PRs bottom first; linking fails (stacks not enabled).
    std::fs::write(gh_dir.0.join("link-fail"), "").unwrap();
    pr.update(cx, |pr, cx| pr.create_stack(cx));
    let made = pr.clone();
    common::wait_until(cx, "both PRs", move |cx| {
        cx.read(|cx| {
            let pr = made.read(cx);
            pr.part_pr(1).is_some() && pr.error().is_some() && matches!(pr.shown(), Shown::Stack(_))
        })
    });
    let log = gh_log(&gh_dir);
    let core = log.find("--head=feat-core --base=main --title=Feature (logic)");
    let docs = log.find("--head=feat-docs --base=feat-core --title=Feature (docs & comments)");
    assert!(core.is_some() && docs.is_some() && core < docs, "{log}");
    assert_eq!(
        std::fs::read_to_string(gh_dir.0.join("body")).unwrap(),
        "Docs only."
    );
    assert_eq!(
        git(&bare, &["rev-parse", "feat-core"]),
        git(&repo, &["rev-parse", "feat-core"])
    );
    let error = cx.read(|cx| pr.read(cx).error().unwrap().to_string());
    assert!(error.contains("stacked PRs aren't enabled"), "{error}");
    common::wait_until(cx, "the saved PRs", |cx| {
        agent_stack(&ws, cx).is_some_and(|s| s.parts[0].pr == Some(12) && s.parts[1].pr == Some(13))
    });
    assert!(!agent_stack(&ws, cx).unwrap().linked);
    assert!(cx.debug_bounds("pr-stack-link").is_some());

    // Link as stack again, now that it works: the PRs' URLs, bottom first, and no new PRs.
    std::fs::remove_file(gh_dir.0.join("link-fail")).unwrap();
    pr.update(cx, |pr, cx| pr.create_stack(cx));
    common::wait_until(cx, "the linked stack", |cx| {
        agent_stack(&ws, cx).is_some_and(|s| s.linked)
    });
    let log = gh_log(&gh_dir);
    assert!(
        log.contains(
            "stack link https://github.com/me/plex/pull/12 https://github.com/me/plex/pull/13"
        ),
        "{log}"
    );
    assert_eq!(log.matches("pr create").count(), 2, "{log}");
    wait_for_pr(
        &pr,
        "the reloaded stack",
        |s| matches!(s, Shown::Stack(_)),
        cx,
    );
    assert_eq!(cx.read(|cx| pr.read(cx).error().map(str::to_string)), None);

    // Both parts' badges on the agent's row.
    common::wait_until(cx, "the badges", |cx| {
        cx.debug_bounds("task-agent-part-pr-0-0").is_some()
            && cx.debug_bounds("task-agent-part-pr-0-1").is_some()
    });

    // The logic PR merges: GitHub rebases a linked stack itself, so there's no Restack.
    let merged = std::fs::read_to_string(gh_dir.0.join("pr-feat-core.json"))
        .unwrap()
        .replace("OPEN", "MERGED");
    std::fs::write(gh_dir.0.join("pr-feat-core.json"), merged).unwrap();
    pr.update(cx, |pr, cx| pr.check(cx));
    let offered = pr.clone();
    common::wait_until(cx, "the merged part", move |cx| {
        cx.read(|cx| offered.read(cx).below_merged())
    });
    assert!(cx.debug_bounds("pr-linked-note").is_some());
    pr.update(cx, |pr, cx| pr.restack(cx));
    cx.run_until_parked();
    assert!(!gh_log(&gh_dir).contains("--base=main\n"));
}

#[gpui::test]
fn restack_an_unlinked_stack_after_its_bottom_pr_was_squash_merged(cx: &mut gpui::TestAppContext) {
    use plex::pr_view::{PrView, Shown};

    let tmp = TempDir::new();
    let (repo, worktree, bare) = repo_on_github(&tmp);
    let (gh_dir, gh) = fake_gh();
    // Split and both parts pushed with their PRs (#12, #13), never linked.
    let source = stack::load(&worktree, None).unwrap();
    let mut stack = Stack::new(&source.base, &source.branch);
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    stack::push(&worktree, "origin", &["feat-core", "feat-docs"]).unwrap();
    for (ix, (branch, base)) in [("feat-core", "main"), ("feat-docs", "feat-core")]
        .into_iter()
        .enumerate()
    {
        let n = 12 + ix as u64;
        stack.parts[ix].pr = Some(n);
        let state = if ix == 0 { "MERGED" } else { "OPEN" };
        let json = format!(
            "[{{\"number\":{n},\"url\":\"https://github.com/me/plex/pull/{n}\",\"title\":\"T\",\
            \"body\":\"\",\"state\":\"{state}\",\"isDraft\":false,\"baseRefName\":\"{base}\"}}]"
        );
        std::fs::write(gh_dir.0.join(format!("pr-{branch}.json")), json).unwrap();
    }
    // The logic PR is squash-merged on GitHub.
    let squash = git(
        &bare,
        &[
            "commit-tree",
            "feat-core^{tree}",
            "-p",
            "main",
            "-m",
            "Squashed",
        ],
    );
    git(&bare, &["update-ref", "refs/heads/main", squash.trim()]);

    cx.update(plex::init);
    let claude = PathBuf::from("/no/claude");
    let (pr, cx) = cx.add_window_view(|_, cx| {
        let mut view = PrView::new(worktree.clone(), gh.clone(), claude, cx);
        view.set_stack(true, Some(stack), cx);
        view
    });
    let offered = pr.clone();
    common::wait_until(cx, "Restack", move |cx| {
        cx.read(|cx| offered.read(cx).below_merged())
    });
    assert!(cx.debug_bounds("pr-restack").is_some());
    common::click(cx, "pr-restack");
    common::wait_until(cx, "the push", |_| {
        git(&bare, &["rev-parse", "feat-docs^"]) == squash
    });
    wait_for_pr(
        &pr,
        "the restacked PR",
        |s| matches!(s, Shown::Stack(_)),
        cx,
    );
    assert_eq!(cx.read(|cx| pr.read(cx).error().map(str::to_string)), None);
    let log = gh_log(&gh_dir);
    assert!(
        log.contains("pr edit 13 --repo=me/plex --base=main"),
        "{log}"
    );
    assert!(!git(&bare, &["diff", "main", "feat-docs"]).contains("x - 2"));
    let _ = repo;
}

#[gpui::test]
fn stacked_prs_show_on_the_agents_row_and_in_the_sidebar(cx: &mut gpui::TestAppContext) {
    use plex::pr_status::{PrStatus, PrStatuses};
    use plex::task::{Task, TaskAgent};
    use plex::task_view::{SplitPr, TaskView};

    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let mut stack = Stack::new("main", "feat");
    stack.parts[0].pr = Some(12);
    stack.parts[1].pr = Some(13);
    let task = Task {
        id: "T-1".into(),
        title: "Feature".into(),
        agents: vec![TaskAgent {
            name: "feat".into(),
            repo: repo.clone(),
            branch: "feat".into(),
            worktree: worktree.clone(),
            stack: Some(stack),
            ..TaskAgent::default()
        }],
        ..Task::default()
    };
    // Saved and loaded with the task; an older file without it still loads.
    let json = serde_json::to_string(&task).unwrap();
    assert_eq!(serde_json::from_str::<Task>(&json).unwrap(), task);
    let old: Task = serde_json::from_str(r#"{"id":"T-1","agents":[{"name":"a"}]}"#).unwrap();
    assert_eq!(old.agents[0].stack, None);

    cx.update(plex::init);
    let statuses =
        cx.update(|cx| gpui::AppContext::new(cx, |_| PrStatuses::new(PathBuf::from("/no/gh"))));
    let shown = task.clone();
    let (view, vcx) =
        cx.add_window_view(|_, cx| TaskView::with_task(shown, PathBuf::from("/tasks/T-1"), cx));
    view.update(vcx, |view, cx| view.set_pr_statuses(statuses.clone(), cx));
    vcx.run_until_parked();
    // Not looked up (no gh): the saved numbers, muted.
    assert!(vcx.debug_bounds("task-agent-part-pr-0-0").is_some());
    assert!(vcx.debug_bounds("task-agent-part-pr-0-1").is_some());
    let pr: plex::github::PullRequest = serde_json::from_str(
        r#"{"number":12,"url":"u","title":"T","state":"MERGED","baseRefName":"main"}"#,
    )
    .unwrap();
    statuses.update(vcx, |statuses, cx| {
        statuses.set_branch(worktree.clone(), "feat-core".into(), PrStatus::Pr(pr), cx)
    });
    vcx.run_until_parked();
    assert!(vcx.debug_bounds("task-agent-part-pr-0-0").is_some());
    let split = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let seen = split.clone();
    vcx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &SplitPr, _| {
            seen.borrow_mut().push(event.0.clone())
        })
        .detach()
    });
    common::click(vcx, "task-agent-0-open-split");
    assert_eq!(*split.borrow(), std::slice::from_ref(&worktree));
}

#[gpui::test]
fn sidebar_shows_the_stacked_prs_of_a_worktree(cx: &mut gpui::TestAppContext) {
    use plex::state::{AppState, WorkspaceState};
    use plex::task::{Task, TaskAgent};

    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let mut stack = Stack::new("main", "feat");
    stack.parts[0].pr = Some(12);
    stack.parts[1].pr = Some(13);
    let task = Task {
        id: "T-1".into(),
        title: "Feature".into(),
        agents: vec![TaskAgent {
            name: "feat".into(),
            repo: repo.clone(),
            branch: "feat".into(),
            worktree,
            stack: Some(stack),
            ..TaskAgent::default()
        }],
        ..Task::default()
    };
    cx.update(plex::init);
    let state = AppState {
        sidebar_open: true,
        sidebar_width: 300.,
        workspaces: vec![WorkspaceState {
            name: "w".into(),
            repos: vec![repo.clone()],
            expanded: true,
            tasks: vec![task],
            ..WorkspaceState::default()
        }],
        ..AppState::default()
    };
    let root = tmp.0.clone();
    let (_workspaces, cx) = cx.add_window_view(|window, cx| {
        plex::workspaces::Workspaces::restore(
            plex::Workspace::with_shell,
            &state,
            Vec::new(),
            root,
            window,
            cx,
        )
    });
    common::wait_until(cx, "the sidebar's badges", |cx| {
        cx.debug_bounds("sidebar-worktree-part-pr-0-feat-0")
            .is_some()
            && cx
                .debug_bounds("sidebar-worktree-part-pr-0-feat-1")
                .is_some()
    });
}
