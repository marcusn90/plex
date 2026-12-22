//! Stacked PRs: `stack.rs` against real git repos in temp dirs, and the split panel with a
//! stand-in `claude`.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, git};
use plex::split_view::{Split, SplitView};
use plex::stack::{self, Stack};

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

/// Layers by file and content: docs for README.md and the doc comment, tests for tests.rs,
/// else logic.
fn sides_of(source: &stack::Source) -> Vec<String> {
    source
        .hunks
        .iter()
        .map(|hunk| {
            if hunk.path == "README.md" || hunk.body.contains("Adds one to") {
                "docs".to_string()
            } else if hunk.path == "tests.rs" {
                "tests".to_string()
            } else {
                "logic".to_string()
            }
        })
        .collect()
}

/// Pushes `stack`'s built parts to origin as Plex does (with their leases), saving what was
/// pushed.
fn push_all(worktree: &Path, stack: &mut Stack) {
    let parts: Vec<&stack::StackPart> = stack.parts.iter().filter(|p| !p.empty).collect();
    let leases = stack::leases(worktree, "origin", stack, &parts).unwrap();
    let pushed = stack::push(worktree, "origin", &parts, &leases).unwrap();
    stack.set_pushed(&pushed);
}

/// A stack of the two layers stacks had before layers: Logic and Docs & comments.
fn two_layers(base: &str, branch: &str) -> Stack {
    let mut stack = Stack::new(base, branch);
    stack.parts.remove(1);
    stack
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

    // The Tests layer had no hunks: skipped, no branch.
    assert!(git(&repo, &["branch", "--list", "feat-tests"]).is_empty());

    // The agent's branch and worktree are untouched.
    assert_eq!(git(&worktree, &["rev-parse", "HEAD"]), head);
    assert_eq!(git(&worktree, &["status", "--porcelain"]), status);
    assert_eq!(git(&worktree, &["branch", "--show-current"]), "feat\n");
}

#[test]
fn split_refuses_uncommitted_changes_and_empty_layers_with_a_pr() {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let source = stack::load(&worktree, None).unwrap();
    let mut stack = Stack::new("main", "feat");
    stack.parts[2].pr = Some(5);
    let all_logic = vec!["logic".to_string(); source.hunks.len()];
    let err = stack::build(&worktree, &source, &all_logic, &stack).unwrap_err();
    assert!(
        err.contains("Docs & comments has PR #5 but no hunks now"),
        "{err}"
    );
    // Without a PR, the empty layers are skipped: one part, the branch's own tree.
    stack.parts[2].pr = None;
    stack::build(&worktree, &source, &all_logic, &stack).unwrap();
    assert_eq!(
        git(&repo, &["rev-parse", "feat-core^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
    assert!(git(&repo, &["branch", "--list", "feat-docs"]).is_empty());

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
    let mut stack = two_layers(&source.base, &source.branch);
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    push_all(&worktree, &mut stack);
    // A re-split rebuilds both (new commits) and force-pushes them over the old ones.
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    push_all(&worktree, &mut stack);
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

    stack::restack(&worktree, &stack, "origin", 1).unwrap();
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
    let (view, cx) = cx.add_window_view(|_, cx| SplitView::new(dir, stack, None, claude, cx));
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

fn sides(view: &gpui::Entity<SplitView>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
    cx.read(|cx| view.read(cx).sides().to_vec())
}

#[gpui::test]
fn split_view_sorts_hunks_and_moves_them_between_layers(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    // Hunks in diff order: README.md, then lib.rs's doc comment and its `sub` body.
    let (claude_dir, claude) = fake_claude("```json\n{\"h1\": \"l3\", \"h2\": \"l1\"}\n```");
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    // h3 wasn't answered: the bottom layer, logic.
    assert_eq!(sides(&view, cx), ["docs", "logic", "logic"]);
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("<hunk id=\"h2\" file=\"lib.rs\">"),
        "{prompt}"
    );
    // The layers and their instructions went to Claude.
    assert!(prompt.contains("\"l2\" (Tests): Test code"), "{prompt}");
    // The stack it makes, its layers and the base, and a tab per layer with its counts.
    for selector in [
        "split-stack-diagram",
        "split-stack-base",
        "split-stack-part-0",
        "split-stack-part-1",
        "split-stack-part-2",
        "split-tab-logic",
        "split-tab-tests",
        "split-tab-docs",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert_eq!(cx.read(|cx| view.read(cx).tab().to_string()), "logic");
    // The logic tab lists only lib.rs's two logic hunks, not README's docs one.
    assert!(cx.debug_bounds("split-file-logic-lib.rs").is_some());
    assert!(cx.debug_bounds("split-hunk-1").is_some());
    assert!(cx.debug_bounds("split-file-docs-README.md").is_none());

    // One hunk over to docs from the logic tab (Move to ▸ 3. Docs & comments); then, on the
    // docs tab, all of lib.rs's hunks back to logic; then the first over again.
    common::click(cx, "split-hunk-move-1");
    assert!(cx.debug_bounds("split-move-menu").is_some());
    common::click(cx, "split-move-to-2");
    assert_eq!(sides(&view, cx), ["docs", "docs", "logic"]);
    common::click(cx, "split-tab-docs");
    assert_eq!(cx.read(|cx| view.read(cx).tab().to_string()), "docs");
    common::click(cx, "split-file-move-lib.rs");
    common::click(cx, "split-move-to-0");
    assert_eq!(sides(&view, cx), ["docs", "logic", "logic"]);
    common::click(cx, "split-tab-logic");
    common::click(cx, "split-hunk-move-1");
    common::click(cx, "split-move-to-2");
    assert_eq!(sides(&view, cx), ["docs", "docs", "logic"]);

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
    // The empty Tests layer was skipped, and saved as such.
    let empty: Vec<bool> = splits[0].parts.iter().map(|part| part.empty).collect();
    assert_eq!(empty, [false, true, false]);
    assert!(cx.debug_bounds("split-status").is_some());
}

#[gpui::test]
fn split_view_counts_each_layers_files_and_lines(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    let (_claude_dir, claude) = fake_claude("{\"h1\": \"l3\", \"h2\": \"l1\"}");
    let (view, _splits, cx) = open_split(cx, &worktree, None, &claude);
    let counts = |id: &str, cx: &mut gpui::VisualTestContext| {
        let counts = cx.read(|cx| view.read(cx).layer_counts(id));
        (counts.files, counts.added, counts.removed)
    };
    // Logic: lib.rs's two hunks, a line changed in each; Docs: README's two new lines.
    assert_eq!(counts("logic", cx), (1, 2, 2));
    assert_eq!(counts("tests", cx), (0, 0, 0));
    assert_eq!(counts("docs", cx), (1, 2, 0));
    // Tabs and the stack's layers show them; the empty Tests layer has none.
    for selector in [
        "split-tab-counts-logic",
        "split-tab-counts-docs",
        "split-stack-counts-0",
        "split-stack-counts-2",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    assert!(cx.debug_bounds("split-tab-counts-tests").is_none());
    assert!(cx.debug_bounds("split-stack-counts-1").is_none());
    // The file list shows the tab's files.
    assert_eq!(cx.read(|cx| view.read(cx).tab_files()), ["lib.rs"]);
    assert!(cx.debug_bounds("split-files-lib.rs").is_some());
    common::click(cx, "split-tab-docs");
    assert_eq!(cx.read(|cx| view.read(cx).tab_files()), ["README.md"]);
    assert!(cx.debug_bounds("split-files-README.md").is_some());
}

#[gpui::test]
fn split_view_collapses_files_one_or_all(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    let (_claude_dir, claude) = fake_claude("{}");
    let (view, _splits, cx) = open_split(cx, &worktree, None, &claude);
    // Everything in logic: README.md's hunk, then lib.rs's two.
    assert_eq!(
        cx.read(|cx| view.read(cx).tab_files()),
        ["README.md", "lib.rs"]
    );
    let rows = |cx: &mut gpui::VisualTestContext| cx.read(|cx| view.read(cx).row_count());
    let collapsed = |path: &str, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| view.read(cx).is_collapsed(path))
    };
    let all_rows = rows(cx);

    // One file collapsed keeps its header (and its Move to) but not its hunks.
    common::click(cx, "split-file-toggle-lib.rs");
    assert!(collapsed("lib.rs", cx));
    assert!(!collapsed("README.md", cx));
    assert!(rows(cx) < all_rows);
    assert!(cx.debug_bounds("split-file-move-lib.rs").is_some());
    // Kept when the hunks are read again.
    view.update(cx, |view, cx| view.load(cx));
    let loaded = view.clone();
    common::wait_until(cx, "the reload", move |cx| {
        cx.read(|cx| !loaded.read(cx).is_loading())
    });
    assert!(collapsed("lib.rs", cx));
    common::click(cx, "split-file-toggle-lib.rs");
    assert_eq!(rows(cx), all_rows);

    // All of them, down to their headers; then all back.
    common::click(cx, "split-toggle-all");
    assert!(collapsed("lib.rs", cx) && collapsed("README.md", cx));
    assert_eq!(rows(cx), 2);
    common::click(cx, "split-toggle-all");
    assert!(!collapsed("lib.rs", cx) && !collapsed("README.md", cx));
    assert_eq!(rows(cx), all_rows);
}

#[gpui::test]
fn split_view_file_list_scrolls_to_a_file(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.name", "plex"]);
    git(&repo, &["config", "user.email", "plex@test"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    // 20 files of 10 lines, each line changed on the branch: a hunk of 20 lines per file.
    let lines = |word: &str| (0..10).map(|n| format!("{word} {n}\n")).collect::<String>();
    for n in 0..20 {
        std::fs::write(repo.join(format!("f{n:02}.txt")), lines("old")).unwrap();
    }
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
    for n in 0..20 {
        std::fs::write(worktree.join(format!("f{n:02}.txt")), lines("new")).unwrap();
    }
    git(&worktree, &["commit", "-q", "-am", "Feature"]);
    let (_claude_dir, claude) = fake_claude("{}");
    let (view, _splits, cx) = open_split(cx, &worktree.canonicalize().unwrap(), None, &claude);
    assert_eq!(cx.read(|cx| view.read(cx).tab_files()).len(), 20);
    // f05.txt's header (row 110: 22 rows a file) is far below the hunk list's fold.
    assert!(cx.debug_bounds("split-file-logic-f05.txt").is_none());
    // Clicked in the file list, it's scrolled to the top of the hunk list.
    common::click(cx, "split-files-f05.txt");
    let top = cx.debug_bounds("split-files").unwrap().top();
    let row = cx.debug_bounds("split-file-logic-f05.txt").unwrap();
    assert_eq!(row.top(), top);
}

#[gpui::test]
fn split_view_shows_why_it_cant_sort_or_split(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    let (claude_dir, claude) = fake_claude("{}");
    std::fs::write(claude_dir.0.join("fail"), "").unwrap();
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    // Claude failed: all hunks stay in the bottom layer, logic.
    assert_eq!(sides(&view, cx), ["logic"; 3]);
    let error = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert!(error.unwrap().contains("they're in Logic"));
    // The other layers are empty: said on their tab, and skipped when building.
    common::click(cx, "split-tab-docs");
    assert!(cx.debug_bounds("split-tab-empty").is_some());
    common::click(cx, "split-build");
    let built = view.clone();
    common::wait_until(cx, "the build", move |cx| {
        cx.read(|cx| built.read(cx).is_done())
    });
    assert_eq!(splits.borrow().len(), 1);
    let status = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert_eq!(status, None);
    assert!(cx.debug_bounds("split-status").is_some());

    // A layer with a PR can't be left empty.
    let mut stack = splits.borrow()[0].clone();
    stack.parts[2].pr = Some(5);
    view.update(cx, |view, _| view.set_stack(Some(stack)));
    view.update(cx, |view, cx| view.split(cx));
    let built = view.clone();
    common::wait_until(cx, "the refused build", move |cx| {
        cx.read(|cx| !built.read(cx).is_building())
    });
    let error = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert!(error.unwrap().contains("has PR #5 but no hunks now"));
}

#[gpui::test]
fn re_split_keeps_earlier_sides_and_sorts_only_new_hunks(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let (claude_dir, claude) = fake_claude("{\"h1\": \"l3\", \"h2\": \"l3\", \"h3\": \"l1\"}");
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    assert_eq!(sides(&view, cx), ["docs", "docs", "logic"]);
    // The user overrides Claude: README goes with the logic.
    view.update(cx, |view, cx| view.move_hunk(0, "logic", cx));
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
    std::fs::write(claude_dir.0.join("answer"), "{\"h1\": \"l3\"}").unwrap();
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
    assert_eq!(sides(&view, cx), ["logic", "docs", "logic", "docs"]);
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
    let (claude_dir, claude) = fake_claude("{\"h1\": \"l3\", \"h2\": \"l3\"}");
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
    common::click(cx, "task-agent-split-0");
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
        // The built parts: the empty Tests layer stays in the saved stack, without a PR.
        agent_stack(&ws, cx).is_some_and(|s| {
            let built = s.built();
            built.parts[0].pr == Some(12) && built.parts[1].pr == Some(13)
        })
    });
    assert!(!agent_stack(&ws, cx).unwrap().linked);
    // What Create pushed is saved with the stack: the lease of the next push.
    let built = agent_stack(&ws, cx).unwrap().built();
    for (part, branch) in built.parts.iter().zip(["feat-core", "feat-docs"]) {
        assert_eq!(part.pushed, git(&bare, &["rev-parse", branch]).trim());
    }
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
    let mut stack = two_layers(&source.base, &source.branch);
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    push_all(&worktree, &mut stack);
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
    let mut stack = two_layers("main", "feat");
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
    // The stacked PRs button: on the agent's row next to its PR button, before the parts.
    let pr_button = vcx.debug_bounds("task-agent-pr-0").unwrap();
    let split_button = vcx.debug_bounds("task-agent-split-0").unwrap();
    let part = vcx.debug_bounds("task-agent-part-pr-0-0").unwrap();
    assert_eq!(pr_button.center().y, split_button.center().y);
    assert!(pr_button.right() <= split_button.left());
    assert!(split_button.right() <= part.left());
    common::click(vcx, "task-agent-split-0");
    assert_eq!(*split.borrow(), std::slice::from_ref(&worktree));
}

#[gpui::test]
fn sidebar_shows_the_stacked_prs_of_a_worktree(cx: &mut gpui::TestAppContext) {
    use plex::state::{AppState, WorkspaceState};
    use plex::task::{Task, TaskAgent};

    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let mut stack = two_layers("main", "feat");
    stack.parts[0].pr = Some(12);
    stack.parts[1].pr = Some(13);
    stack.parts[1].url = "https://github.com/me/plex/pull/13".into();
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
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        plex::workspaces::Workspaces::restore(
            plex::Workspace::with_shell,
            &state,
            Vec::new(),
            root,
            window,
            cx,
        )
    });
    // One stack button with the count instead of a badge per part.
    common::wait_until(cx, "the sidebar's stack button", |cx| {
        cx.debug_bounds("sidebar-worktree-stack-0-feat").is_some()
    });
    assert!(
        cx.debug_bounds("sidebar-worktree-stack-0-feat-count-2")
            .is_some()
    );
    assert!(
        cx.debug_bounds("sidebar-worktree-part-pr-0-feat-0")
            .is_none()
    );

    // Hovering it lists the parts; a number opens its PR on GitHub.
    let center = cx
        .debug_bounds("sidebar-worktree-stack-0-feat")
        .unwrap()
        .center();
    cx.simulate_mouse_move(center, None, gpui::Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("sidebar-worktree-stack-0-feat-part-0")
            .is_some()
    );
    assert!(
        cx.debug_bounds("sidebar-worktree-stack-0-feat-part-1")
            .is_some()
    );
    common::click(cx, "sidebar-worktree-stack-0-feat-part-1-pr");
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://github.com/me/plex/pull/13")
    );

    // The branch's own PR is left out when it's one of the stack's, shown when it isn't.
    let statuses = workspaces.read_with(cx, |workspaces, cx| {
        workspaces.active_workspace().read(cx).pr_statuses().clone()
    });
    let set_pr = |cx: &mut gpui::VisualTestContext, number: u64| {
        let pr: plex::github::PullRequest = serde_json::from_str(&format!(
            r#"{{"number":{number},"url":"u","title":"T","state":"OPEN","baseRefName":"main"}}"#
        ))
        .unwrap();
        statuses.update(cx, |statuses, cx| {
            statuses.set(worktree.clone(), plex::pr_status::PrStatus::Pr(pr), cx)
        });
        cx.run_until_parked();
    };
    set_pr(cx, 13);
    assert!(cx.debug_bounds("sidebar-worktree-pr-0-feat").is_none());
    set_pr(cx, 99);
    assert!(cx.debug_bounds("sidebar-worktree-pr-0-feat").is_some());
}

/// Commits `tests.rs` (a test of the feature) on the worktree's branch.
fn add_tests_file(worktree: &Path) {
    std::fs::write(worktree.join("tests.rs"), "#[test]\nfn adds() {}\n").unwrap();
    git(worktree, &["add", "tests.rs"]);
    git(worktree, &["commit", "-q", "-m", "Tests"]);
}

#[test]
fn parts_count_their_layers_from_hunks_or_from_their_branches() {
    let tmp = TempDir::new();
    let (_repo, worktree) = repo_with_feature(&tmp);
    add_tests_file(&worktree);
    let source = stack::load(&worktree, None).unwrap();
    let mut stack = Stack::new(&source.base, &source.branch);
    let sides = sides_of(&source);
    stack::build(&worktree, &source, &sides, &stack).unwrap();
    stack.sides = (source.hunks.iter().zip(&sides))
        .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
        .collect();

    let from_hunks = stack::layer_counts(&source, &stack);
    let counts: Vec<(usize, usize, usize)> = (from_hunks.iter())
        .map(|c| (c.files, c.added, c.removed))
        .collect();
    assert_eq!(counts, [(1, 1, 1), (1, 2, 0), (2, 3, 1)]);
    assert_eq!(stack::part_counts(&worktree, &stack).unwrap(), from_hunks);
    // With uncommitted changes the branch can't be read as hunks: its parts' branches count.
    std::fs::write(worktree.join("README.md"), "changed\n").unwrap();
    assert_eq!(stack::counts(&worktree, &stack).unwrap(), from_hunks);
}

/// The files changed between two commits, one per line.
fn changed_files(dir: &Path, from: &str, to: &str) -> String {
    git(dir, &["diff", "--name-only", from, to])
}

#[test]
fn layers_build_cumulative_parts_and_restack_after_each_squash_merge() {
    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    add_tests_file(&worktree);
    let bare = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["push", "-q", "origin", "main"]);
    git(&repo, &["fetch", "-q", "origin"]);

    let source = stack::load(&worktree, None).unwrap();
    assert_eq!(source.hunks.len(), 4);
    // The defaults plus a layer of the user's own on top, for the README.
    let mut stack = Stack::new(&source.base, &source.branch);
    let readme = stack.add_layer(3, "Readme", "The README", "feat").unwrap();
    let mut sides = sides_of(&source);
    for (hunk, side) in source.hunks.iter().zip(&mut sides) {
        if hunk.path == "README.md" {
            *side = readme.clone();
        }
    }

    // Docs moved below tests: the parts follow the layers' order.
    assert!(stack.move_layer(2, false));
    stack::build(&worktree, &source, &sides, &stack).unwrap();
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^"]),
        git(&repo, &["rev-parse", "feat-core"])
    );
    assert_eq!(
        git(&repo, &["rev-parse", "feat-tests^"]),
        git(&repo, &["rev-parse", "feat-docs"])
    );
    assert!(stack.move_layer(1, true));

    stack::build(&worktree, &source, &sides, &stack).unwrap();
    // Each part is the merge-base plus the hunks of its layer and the ones below.
    assert_eq!(
        show(&repo, "feat-core:lib.rs"),
        LIB.replace("x - 1", "x - 2")
    );
    assert_eq!(
        git(&repo, &["rev-parse", "feat-core^"]),
        git(&repo, &["rev-parse", "main"])
    );
    assert_eq!(
        changed_files(&repo, "feat-core", "feat-tests"),
        "tests.rs\n"
    );
    assert_eq!(changed_files(&repo, "feat-tests", "feat-docs"), "lib.rs\n");
    assert_eq!(
        changed_files(&repo, "feat-docs", "feat-readme"),
        "README.md\n"
    );
    for (part, below) in [("feat-tests", "feat-core"), ("feat-docs", "feat-tests")] {
        assert_eq!(
            git(&repo, &["rev-parse", &format!("{part}^")]),
            git(&repo, &["rev-parse", below])
        );
    }
    // The top one is exactly the branch's tree.
    assert_eq!(
        git(&repo, &["rev-parse", "feat-readme^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );
    push_all(&worktree, &mut stack);

    // The bottom PR is squash-merged: the three above are rebuilt on main, each with only its
    // own changes.
    let squash_merge = |part: &str| {
        let tree = format!("{part}^{{tree}}");
        let commit = git(
            &bare,
            &["commit-tree", &tree, "-p", "main", "-m", "Squashed"],
        );
        git(&bare, &["update-ref", "refs/heads/main", commit.trim()]);
        commit
    };
    let squash = squash_merge("feat-core");
    // What was pushed is saved, the next push's lease.
    let pushed = stack::restack(&worktree, &stack, "origin", 1).unwrap();
    stack.set_pushed(&pushed);
    assert_eq!(git(&bare, &["rev-parse", "feat-tests^"]), squash);
    assert_eq!(changed_files(&bare, "main", "feat-tests"), "tests.rs\n");
    assert_eq!(
        git(&bare, &["rev-parse", "feat-docs^"]),
        git(&bare, &["rev-parse", "feat-tests"])
    );
    assert_eq!(changed_files(&bare, "feat-tests", "feat-docs"), "lib.rs\n");
    assert_eq!(
        git(&bare, &["rev-parse", "feat-readme^{tree}"]),
        git(&repo, &["rev-parse", "feat^{tree}"])
    );

    // Then the tests PR too: the two above move onto main again.
    let squash = squash_merge("feat-tests");
    stack::restack(&worktree, &stack, "origin", 2).unwrap();
    assert_eq!(git(&bare, &["rev-parse", "feat-docs^"]), squash);
    assert_eq!(changed_files(&bare, "main", "feat-docs"), "lib.rs\n");
    assert_eq!(
        changed_files(&bare, "feat-docs", "feat-readme"),
        "README.md\n"
    );
    assert!(stack::restack(&worktree, &stack, "origin", 0).is_err());
}

#[gpui::test]
fn split_view_adds_edits_moves_splits_merges_and_removes_layers(cx: &mut gpui::TestAppContext) {
    use plex::split_view::LayerForm;

    let tmp = TempDir::new();
    let (repo, worktree) = repo_with_feature(&tmp);
    let (claude_dir, claude) = fake_claude("{\"h1\": \"l3\", \"h2\": \"l3\", \"h3\": \"l1\"}");
    let (view, splits, cx) = open_split(cx, &worktree, None, &claude);
    assert_eq!(sides(&view, cx), ["docs", "docs", "logic"]);
    let ids = |view: &gpui::Entity<SplitView>, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| {
            let stack = view.read(cx).stack().unwrap();
            stack
                .parts
                .iter()
                .map(|part| part.id.clone())
                .collect::<Vec<_>>()
        })
    };
    let part = |view: &gpui::Entity<SplitView>, ix: usize, cx: &mut gpui::VisualTestContext| {
        cx.read(|cx| view.read(cx).stack().unwrap().parts[ix].clone())
    };

    // Add: the "+" on the top layer adds one above it, with a name and an instruction.
    common::click(cx, "split-layer-add-3");
    assert_eq!(cx.read(|cx| view.read(cx).form()), Some(LayerForm::Add(3)));
    assert!(cx.debug_bounds("split-form").is_some());
    view.update(cx, |view, cx| {
        view.set_form_text(["Readme", "The README only", "", ""], cx)
    });
    common::click(cx, "split-form-save");
    assert_eq!(cx.read(|cx| view.read(cx).form()), None);
    let readme = part(&view, 3, cx);
    assert_eq!(readme.name, "Readme");
    assert_eq!(readme.instruction, "The README only");
    assert_eq!(readme.branch, "feat-readme");
    // Its tab shows (empty for now).
    assert_eq!(cx.read(|cx| view.read(cx).tab().to_string()), readme.id);
    assert_eq!(readme.id, "l4");
    assert!(cx.debug_bounds("split-tab-l4").is_some());
    assert!(cx.debug_bounds("split-tab-empty").is_some());
    // README's hunk moved into it from the docs tab.
    common::click(cx, "split-tab-docs");
    common::click(cx, "split-hunk-move-0");
    common::click(cx, "split-move-to-3");
    assert_eq!(sides(&view, cx)[0], readme.id);

    // Rename / edit instruction from the layer's "⋮".
    common::click(cx, "split-layer-menu-1");
    common::click(cx, "split-layer-edit-1");
    assert_eq!(cx.read(|cx| view.read(cx).form()), Some(LayerForm::Edit(1)));
    view.update(cx, |view, cx| {
        view.set_form_text(["Tests", "Only test files", "", ""], cx)
    });
    common::click(cx, "split-form-save");
    assert_eq!(part(&view, 1, cx).instruction, "Only test files");

    // Move down: the README layer goes below docs.
    common::click(cx, "split-layer-menu-3");
    common::click(cx, "split-layer-down-3");
    assert_eq!(
        ids(&view, cx),
        ["logic", "tests", readme.id.as_str(), "docs"]
    );

    // Split logic in two: only its hunk goes to Claude, with the two new layers.
    std::fs::remove_file(claude_dir.0.join("prompt")).unwrap();
    std::fs::write(claude_dir.0.join("answer"), "{\"h1\": \"l2\"}").unwrap();
    common::click(cx, "split-layer-menu-0");
    common::click(cx, "split-layer-split-0");
    view.update(cx, |view, cx| {
        view.set_form_text(["Core", "Core code", "Helpers", "Helper functions"], cx)
    });
    common::click(cx, "split-form-save");
    let sorted = view.clone();
    common::wait_until(cx, "the split layer sorted", move |cx| {
        cx.read(|cx| !sorted.read(cx).is_classifying())
    });
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(prompt.contains("\"l1\" (Core): Core code\n"), "{prompt}");
    assert!(
        prompt.contains("\"l2\" (Helpers): Helper functions\n"),
        "{prompt}"
    );
    assert!(
        prompt.contains("<hunk id=\"h1\" file=\"lib.rs\">"),
        "{prompt}"
    );
    assert!(
        !prompt.contains("README") && !prompt.contains("id=\"h2\""),
        "{prompt}"
    );
    let helpers = part(&view, 1, cx);
    assert_eq!(helpers.name, "Helpers");
    assert_eq!(helpers.branch, "feat-helpers");
    assert_eq!(part(&view, 0, cx).name, "Core");
    assert_eq!(sides(&view, cx)[2], helpers.id);

    // Merge Core with the one above: one layer, its hunks kept.
    common::click(cx, "split-layer-menu-0");
    common::click(cx, "split-layer-merge-above-0");
    assert_eq!(
        ids(&view, cx),
        ["logic", "tests", readme.id.as_str(), "docs"]
    );
    assert_eq!(part(&view, 0, cx).name, "Core + Helpers");
    assert_eq!(sides(&view, cx)[2], "logic");

    // Remove the README layer, its hunks to the docs layer picked instead of the one below.
    common::click(cx, "split-layer-menu-2");
    common::click(cx, "split-layer-remove-2");
    assert_eq!(
        cx.read(|cx| view.read(cx).form()),
        Some(LayerForm::Remove { ix: 2, to: 1 })
    );
    common::click(cx, "split-remove-to-3");
    common::click(cx, "split-form-save");
    assert_eq!(ids(&view, cx), ["logic", "tests", "docs"]);
    assert_eq!(sides(&view, cx), ["docs", "docs", "logic"]);

    // A layer with a PR merged away: its PR is left open on GitHub, and the panel says so.
    let mut saved = cx.read(|cx| view.read(cx).stack().unwrap().clone());
    saved.parts[1].pr = Some(7);
    view.update(cx, |view, _| view.set_stack(Some(saved)));
    common::click(cx, "split-layer-menu-1");
    common::click(cx, "split-layer-merge-below-1");
    let notice = cx.read(|cx| view.read(cx).notice().map(str::to_string));
    assert!(notice.unwrap().contains("PR #7"));
    assert!(cx.debug_bounds("split-notice").is_some());
    assert_eq!(ids(&view, cx), ["logic", "docs"]);

    // The edited layers build.
    common::click(cx, "split-build");
    let done = view.clone();
    common::wait_until(cx, "the branches", move |cx| {
        cx.read(|cx| done.read(cx).is_done())
    });
    assert_eq!(splits.borrow().len(), 1);
    assert_eq!(
        git(&repo, &["rev-parse", "feat-docs^"]),
        git(&repo, &["rev-parse", "feat-core"])
    );
}

#[gpui::test]
fn stack_view_creates_links_and_retargets_n_parts(cx: &mut gpui::TestAppContext) {
    use plex::pr_view::{PrView, Shown};

    let tmp = TempDir::new();
    let (_repo, worktree, bare) = repo_on_github(&tmp);
    add_tests_file(&worktree);
    let (gh_dir, gh) = fake_gh();
    let source = stack::load(&worktree, None).unwrap();
    let mut stack = Stack::new(&source.base, &source.branch);
    let sides = sides_of(&source);
    stack::build(&worktree, &source, &sides, &stack).unwrap();
    // Saved with the stack, as a split does.
    stack.sides = (source.hunks.iter().zip(&sides))
        .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
        .collect();

    cx.update(plex::init);
    let claude = PathBuf::from("/no/claude");
    let (pr, cx) = cx.add_window_view(|_, cx| {
        let mut view = PrView::new(worktree.clone(), gh.clone(), claude, cx);
        view.set_prefill("Feature".into(), String::new(), cx);
        view.set_stack(true, Some(stack), cx);
        view
    });
    wait_for_pr(&pr, "the stack view", |s| matches!(s, Shown::Stack(_)), cx);
    for selector in ["pr-stack-part-0", "pr-stack-part-1", "pr-stack-part-2"] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }

    // Each part's row counts its layer's files and lines.
    let counted = pr.clone();
    common::wait_until(cx, "the parts' counts", move |cx| {
        cx.read(|cx| counted.read(cx).part_counts(2).is_some())
    });
    let counts: Vec<(usize, usize, usize)> = cx.read(|cx| {
        (0..3)
            .map(|ix| {
                let c = pr.read(cx).part_counts(ix).unwrap();
                (c.files, c.added, c.removed)
            })
            .collect()
    });
    assert_eq!(counts, [(1, 1, 1), (1, 2, 0), (2, 3, 1)]);
    cx.run_until_parked();
    for selector in [
        "pr-stack-counts-0",
        "pr-stack-counts-1",
        "pr-stack-counts-2",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    let titles: Vec<String> = cx.read(|cx| {
        (0..3)
            .map(|ix| pr.read(cx).part_title(ix, cx).to_string())
            .collect()
    });
    assert_eq!(
        titles,
        [
            "Feature (logic)",
            "Feature (tests)",
            "Feature (docs & comments)"
        ]
    );

    // Create makes the three PRs bottom first, each on the one below, then links all three.
    pr.update(cx, |pr, cx| pr.create_stack(cx));
    let made = pr.clone();
    common::wait_until(cx, "three PRs", move |cx| {
        cx.read(|cx| {
            let pr = made.read(cx);
            pr.part_pr(2).is_some() && matches!(pr.shown(), Shown::Stack(_))
        })
    });
    let log = gh_log(&gh_dir);
    let core = log.find("--head=feat-core --base=main");
    let tests = log.find("--head=feat-tests --base=feat-core");
    let docs = log.find("--head=feat-docs --base=feat-tests");
    assert!(core.is_some() && core < tests && tests < docs, "{log}");
    assert!(
        log.contains(
            "stack link https://github.com/me/plex/pull/12 https://github.com/me/plex/pull/13 \
            https://github.com/me/plex/pull/14"
        ),
        "{log}"
    );
    assert!(git(&bare, &["branch", "--list", "feat-tests"]).contains("feat-tests"));

    // Layers changed since: the docs PR merges into main on GitHub; Update retargets it.
    let json = std::fs::read_to_string(gh_dir.0.join("pr-feat-docs.json")).unwrap();
    let json = json.replace("\"baseRefName\":\"feat-tests\"", "\"baseRefName\":\"main\"");
    std::fs::write(gh_dir.0.join("pr-feat-docs.json"), json).unwrap();
    pr.update(cx, |pr, cx| pr.check(cx));
    let wrong = pr.clone();
    common::wait_until(cx, "the wrong base", move |cx| {
        cx.read(|cx| wrong.read(cx).wrong_base(2).is_some())
    });
    assert!(cx.debug_bounds("pr-stack-wrong-base-2").is_some());
    pr.update(cx, |pr, cx| pr.update_part(2, cx));
    common::wait_until(cx, "the new base", |_| {
        gh_log(&gh_dir).contains("pr edit 14 --repo=me/plex --base=feat-tests")
    });
}

/// `repo_on_github` split into two parts, both pushed by Plex with PRs #12 and #13; then
/// someone else pushes a review fix to the docs part from their own clone, and the local repo
/// fetches (which made git's plain lease pass). Returns the worktree, the bare remote, the stack
/// and the other clone's commit.
fn stack_changed_on_github(tmp: &TempDir) -> (PathBuf, PathBuf, Stack, String) {
    let (repo, worktree, bare) = repo_on_github(tmp);
    let source = stack::load(&worktree, None).unwrap();
    let mut stack = two_layers(&source.base, &source.branch);
    stack.sides = (source.hunks.iter().zip(sides_of(&source)))
        .map(|(hunk, side)| (hunk.key.clone(), side))
        .collect();
    stack::build(&worktree, &source, &sides_of(&source), &stack).unwrap();
    push_all(&worktree, &mut stack);
    stack.parts[0].pr = Some(12);
    stack.parts[1].pr = Some(13);

    let other = tmp.0.join("other");
    git(
        &tmp.0,
        &[
            "clone",
            "-q",
            bare.to_str().unwrap(),
            other.to_str().unwrap(),
        ],
    );
    git(&other, &["checkout", "-q", "feat-docs"]);
    std::fs::write(other.join("README.md"), "# Lib\n\nReviewed.\n").unwrap();
    git(
        &other,
        &[
            "-c",
            "user.name=them",
            "-c",
            "user.email=them@test",
            "commit",
            "-q",
            "-am",
            "Review fix",
        ],
    );
    git(&other, &["push", "-q", "origin", "feat-docs"]);
    let theirs = git(&other, &["rev-parse", "HEAD"]);
    git(&repo, &["fetch", "-q", "origin"]);
    (worktree, bare, stack, theirs)
}

#[test]
fn pushes_never_overwrite_a_commit_someone_else_pushed_to_a_part() {
    let tmp = TempDir::new();
    let (worktree, bare, stack, theirs) = stack_changed_on_github(&tmp);
    let changed = "Docs & comments (#13) has commits on GitHub that Plex didn't push: someone \
        changed this PR. Re-splitting or restacking would overwrite them.";

    // Re-split checks the parts with a PR before building: refused.
    let err = stack::leases(&worktree, "origin", &stack, &stack.resplit_pushes()).unwrap_err();
    assert!(err.starts_with(changed), "{err}");
    assert_eq!(
        stack::overwritten(&worktree, "origin", &stack).as_deref(),
        Some(err.as_str())
    );
    // So is Restack, before it sets any branch.
    let local = git(&worktree, &["rev-parse", "feat-docs"]);
    let err = stack::restack(&worktree, &stack, "origin", 1).unwrap_err();
    assert!(err.starts_with(changed), "{err}");
    assert_eq!(git(&worktree, &["rev-parse", "feat-docs"]), local);

    // A stack saved before Plex kept what it pushed: a part whose remote head is its local
    // branch is adopted, one changed on GitHub is refused.
    let mut old = stack.clone();
    for part in &mut old.parts {
        part.pushed.clear();
    }
    let leases = stack::leases(
        &worktree,
        "origin",
        &old,
        &old.parts[..1].iter().collect::<Vec<_>>(),
    );
    let core = git(&worktree, &["rev-parse", "feat-core"])
        .trim()
        .to_string();
    assert_eq!(leases.unwrap(), [Some(core)]);
    let err = stack::leases(&worktree, "origin", &old, &old.resplit_pushes()).unwrap_err();
    assert!(err.contains("Docs & comments (#13) on GitHub isn't what Plex built here"));

    // Even a push past the check: git's lease on the saved commit refuses it, in plain words.
    let source = stack::load(&worktree, None).unwrap();
    let mut sides = sides_of(&source);
    sides.reverse();
    stack::build(&worktree, &source, &sides, &stack).unwrap();
    let parts = stack.resplit_pushes();
    let leases: Vec<Option<String>> = parts.iter().map(|p| Some(p.pushed.clone())).collect();
    let err = stack::push(&worktree, "origin", &parts, &leases).unwrap_err();
    assert!(err.starts_with(changed), "{err}");
    assert!(!err.contains("stale info"), "{err}");

    // Their commit is still there.
    assert_eq!(git(&bare, &["rev-parse", "feat-docs"]), theirs);
}

#[gpui::test]
fn re_split_warns_and_refuses_when_a_part_was_changed_on_github(cx: &mut gpui::TestAppContext) {
    let tmp = TempDir::new();
    let (worktree, bare, stack, theirs) = stack_changed_on_github(&tmp);
    let (_claude_dir, claude) = fake_claude("{}");
    let (view, splits, cx) = open_split(cx, &worktree, Some(stack), &claude);
    let warning = cx.read(|cx| view.read(cx).overwritten().map(str::to_string));
    assert!(
        warning
            .unwrap()
            .starts_with("Docs & comments (#13) has commits on GitHub that Plex didn't push")
    );
    assert!(cx.debug_bounds("split-overwritten").is_some());

    let local = git(&worktree, &["rev-parse", "feat-core"]);
    common::click(cx, "split-build");
    let built = view.clone();
    common::wait_until(cx, "the refused split", move |cx| {
        cx.read(|cx| !built.read(cx).is_building() && built.read(cx).error().is_some())
    });
    let error = cx
        .read(|cx| view.read(cx).error().map(str::to_string))
        .unwrap();
    assert!(error.contains("someone changed this PR"), "{error}");
    // Nothing built or pushed.
    assert!(splits.borrow().is_empty());
    assert_eq!(git(&worktree, &["rev-parse", "feat-core"]), local);
    assert_eq!(git(&bare, &["rev-parse", "feat-docs"]), theirs);
}

#[gpui::test]
fn stack_view_warns_when_a_part_was_changed_on_github(cx: &mut gpui::TestAppContext) {
    use plex::pr_view::{PrView, Shown};

    let tmp = TempDir::new();
    let (worktree, _bare, stack, _theirs) = stack_changed_on_github(&tmp);
    let (gh_dir, gh) = fake_gh();
    for (n, branch, base) in [(12, "feat-core", "main"), (13, "feat-docs", "feat-core")] {
        let json = format!(
            "[{{\"number\":{n},\"url\":\"https://github.com/me/plex/pull/{n}\",\"title\":\"T\",\
            \"body\":\"\",\"state\":\"OPEN\",\"isDraft\":false,\"baseRefName\":\"{base}\"}}]"
        );
        std::fs::write(gh_dir.0.join(format!("pr-{branch}.json")), json).unwrap();
    }
    cx.update(plex::init);
    let claude = PathBuf::from("/no/claude");
    let (pr, cx) = cx.add_window_view(|_, cx| {
        let mut view = PrView::new(worktree.clone(), gh.clone(), claude, cx);
        view.set_stack(true, Some(stack), cx);
        view
    });
    let warned = pr.clone();
    common::wait_until(cx, "the warning", move |cx| {
        cx.read(|cx| {
            matches!(warned.read(cx).shown(), Shown::Stack(_))
                && warned.read(cx).overwritten().is_some()
        })
    });
    let warning = cx.read(|cx| pr.read(cx).overwritten().unwrap().to_string());
    assert!(warning.contains("Continue from PR"), "{warning}");
    assert!(cx.debug_bounds("pr-stack-overwritten").is_some());
}
