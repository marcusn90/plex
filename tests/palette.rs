use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext, point, px};
use plex::layout::Layout;
use plex::paths::{folder_name, working_dir};
use plex::{Workspace, Workspaces};

// Fresh empty dir per test (canonical, so it compares equal to resolved paths); removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("pal-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git_init(dir: &Path) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["init", "-q"])
        .output()
        .unwrap();
    assert!(output.status.success(), "git init failed: {output:?}");
}

fn open_workspaces(
    root: PathBuf,
    cx: &mut TestAppContext,
) -> (Entity<Workspaces>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspaces, cx) =
        cx.add_window_view(|window, cx| Workspaces::new(Workspace::with_shell, root, window, cx));
    // Test windows start inactive, and gpui sends no focus events to an inactive window.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (workspaces, cx)
}

fn is_open(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| workspaces.read(cx).palette().is_some())
}

fn matches(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let palette = workspaces.read(cx).palette().unwrap().read(cx);
        palette.matches().into_iter().map(String::from).collect()
    })
}

fn selected(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| {
        let palette = workspaces.read(cx).palette().unwrap().read(cx);
        palette.selected().map(String::from)
    })
}

fn workspace(
    workspaces: &Entity<Workspaces>,
    ix: usize,
    cx: &mut VisualTestContext,
) -> Entity<Workspace> {
    cx.read(|cx| workspaces.read(cx).workspaces()[ix].clone())
}

fn panel_focused(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        workspace
            .read(cx)
            .panel(id)
            .unwrap()
            .focus_handle
            .contains_focused(window, cx)
    })
}

fn search(query: &str, cx: &mut VisualTestContext) {
    cx.simulate_input(query);
    cx.run_until_parked();
}

#[gpui::test]
fn opens_with_cmd_p_and_closes_with_escape(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);
    let first = workspace(&workspaces, 0, cx);

    cx.simulate_keystrokes("cmd-p");
    cx.run_until_parked();
    assert!(is_open(&workspaces, cx));
    assert!(cx.debug_bounds("palette").is_some());
    // Lists everything before anything is typed, the open panel first.
    assert_eq!(matches(&workspaces, cx)[0], "Terminal 1");
    assert!(matches(&workspaces, cx).contains(&"New terminal".to_string()));

    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!is_open(&workspaces, cx));
    // Focus goes back to the terminal it was taken from.
    assert!(panel_focused(&first, 1, cx));

    // ⌘P again toggles it closed too.
    cx.simulate_keystrokes("cmd-p");
    cx.run_until_parked();
    assert!(is_open(&workspaces, cx));
    cx.simulate_keystrokes("cmd-p");
    cx.run_until_parked();
    assert!(!is_open(&workspaces, cx));
}

#[gpui::test]
fn finds_actions_by_verb_and_synonym(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);
    cx.simulate_keystrokes("cmd-p");
    search("new", cx);
    let found = matches(&workspaces, cx);
    assert_eq!(found[0], "New terminal");
    for action in ["New Claude Code", "New diff", "New workspace"] {
        assert!(found.contains(&action.to_string()), "{action} in {found:?}");
    }
    // Typed over, as a new query.
    cx.simulate_keystrokes("cmd-a");
    search("Create", cx);
    let found = matches(&workspaces, cx);
    assert!(found.contains(&"New terminal".to_string()), "{found:?}");
    assert!(found.contains(&"New workspace".to_string()), "{found:?}");
    assert!(!found.contains(&"Terminal 1".to_string()), "{found:?}");

    cx.simulate_keystrokes("cmd-a");
    search("qqqq", cx);
    assert!(matches(&workspaces, cx).is_empty());
    assert!(cx.debug_bounds("palette-empty").is_some());
}

#[gpui::test]
fn enter_runs_the_selected_action(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);
    let first = workspace(&workspaces, 0, cx);

    cx.simulate_keystrokes("cmd-p");
    search("new term", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("New terminal"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    assert!(!is_open(&workspaces, cx));
    assert_eq!(cx.read(|cx| first.read(cx).panels().len()), 2);
    // The new terminal has focus, not the one the palette returned focus to.
    let new_id = cx.read(|cx| first.read(cx).panels()[1].id);
    assert!(panel_focused(&first, new_id, cx));
}

#[gpui::test]
fn arrows_move_the_selection_and_panels_focus_across_workspaces(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);
    let dir = TempDir::new();
    let root = dir.0.clone();
    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.open_workspace(root, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).active()), 1);

    cx.simulate_keystrokes("cmd-p");
    search("terminal", cx);
    let first_match = selected(&workspaces, cx);
    assert!(matches(&workspaces, cx).len() >= 2);
    // Wraps around at both ends.
    cx.simulate_keystrokes("up");
    assert_eq!(
        selected(&workspaces, cx),
        matches(&workspaces, cx).last().cloned()
    );
    cx.simulate_keystrokes("down");
    assert_eq!(selected(&workspaces, cx), first_match);

    // The other workspace's terminal, found by its kind and its workspace's name.
    cx.simulate_keystrokes("cmd-a");
    search(&format!("terminal {}", folder_name(&working_dir())), cx);
    assert_eq!(matches(&workspaces, cx), ["Terminal 1"]);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).active()), 0);
    let first = workspace(&workspaces, 0, cx);
    assert!(panel_focused(&first, 1, cx));
}

#[gpui::test]
fn clicking_a_row_runs_it_and_outside_closes(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);

    cx.simulate_keystrokes("cmd-p");
    cx.run_until_parked();
    // Outside the palette: just closes.
    cx.simulate_click(point(px(5.), px(500.)), Modifiers::none());
    cx.run_until_parked();
    assert!(!is_open(&workspaces, cx));

    cx.simulate_keystrokes("cmd-p");
    search("zoom in", cx);
    let center = cx.debug_bounds("palette-row-0").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
    assert!(!is_open(&workspaces, cx));
    assert!(cx.read(|cx| workspaces.read(cx).zoom()) > 1.);
}

#[gpui::test]
fn new_worktree_opens_the_branch_box(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    git_init(&dir.0);
    let (workspaces, cx) = open_workspaces(dir.0.clone(), cx);
    let first = workspace(&workspaces, 0, cx);

    cx.simulate_keystrokes("cmd-p");
    search("new worktree", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("New worktree"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    // The box shows in the sidebar, opened for it.
    assert!(cx.read(|cx| workspaces.read(cx).sidebar_open()));
    assert!(cx.read(|cx| first.read(cx).new_worktree_open()));
    assert!(cx.debug_bounds("new-worktree-input").is_some());
}

#[gpui::test]
fn lists_adding_a_repo(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(working_dir(), cx);
    cx.simulate_keystrokes("cmd-p");
    search("add repo", cx);
    assert_eq!(
        selected(&workspaces, cx).as_deref(),
        Some("Add repo to workspace…")
    );
}

#[gpui::test]
fn remove_worktree_asks_to_confirm(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    git_init(&dir.0);
    let commit = Command::new("git")
        .arg("-C")
        .arg(&dir.0)
        .args(["-c", "user.name=plex", "-c", "user.email=plex@test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(["commit", "-q", "--allow-empty", "-m", "init"])
        .output()
        .unwrap();
    assert!(commit.status.success(), "{commit:?}");
    let feat = plex::git::add_worktree(&dir.0, "feat").unwrap();
    let (workspaces, cx) = open_workspaces(dir.0.clone(), cx);
    let first = workspace(&workspaces, 0, cx);
    cx.run_until_parked();

    cx.simulate_keystrokes("cmd-p");
    search("remove worktree", cx);
    // Only the other worktree; the workspace's own can't be removed.
    // Named with its repo.
    let repo = plex::paths::folder_name(&dir.0);
    assert_eq!(
        matches(&workspaces, cx),
        [format!("Remove worktree {repo} · feat")]
    );
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.read(|cx| first.read(cx).removal_shown()));
    assert!(cx.debug_bounds("remove-worktree-confirm").is_some());
    assert!(feat.exists());
}

#[gpui::test]
fn no_worktree_actions_outside_a_repo(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (workspaces, cx) = open_workspaces(dir.0.clone(), cx);
    cx.simulate_keystrokes("cmd-p");
    search("worktree", cx);
    assert!(matches(&workspaces, cx).is_empty());
}

#[gpui::test]
fn layout_presets_arrange_panels(cx: &mut TestAppContext) {
    // Not the app's folder: worktrees of the repo it's in would match "layout" by their task.
    let dir = TempDir::new();
    let (workspaces, cx) = open_workspaces(dir.0.clone(), cx);
    let first = workspace(&workspaces, 0, cx);

    // One panel: nothing to arrange, like the title bar's layout button.
    cx.simulate_keystrokes("cmd-p");
    search("layout", cx);
    assert!(matches(&workspaces, cx).is_empty());
    cx.simulate_keystrokes("escape");

    cx.simulate_keystrokes("cmd-t");
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-p");
    search("layout", cx);
    assert_eq!(
        matches(&workspaces, cx),
        ["Equal width", "60 / 40", "40 / 60", "75 / 25", "25 / 75"]
    );
    cx.simulate_keystrokes("cmd-a");
    search("layout 75", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("75 / 25"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let ratio = cx.read(|cx| match first.read(cx).layout() {
        Some(Layout::Split { ratio, .. }) => *ratio,
        _ => panic!("expected a split"),
    });
    assert!((ratio - 0.75).abs() < 0.01, "{ratio}");

    // Three panels add the main + stack preset.
    cx.simulate_keystrokes("cmd-t");
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-p");
    search("main stack", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("Main + stack"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.read(|cx| match first.read(cx).layout() {
        Some(Layout::Split { ratio, second, .. }) => {
            assert!((ratio - 0.6).abs() < 0.01, "{ratio}");
            assert!(matches!(
                **second,
                Layout::Split {
                    axis: plex::layout::Axis::Vertical,
                    ..
                }
            ));
        }
        _ => panic!("expected a split"),
    });
}

#[gpui::test]
fn picking_a_hidden_panel_shows_it(cx: &mut TestAppContext) {
    // An empty folder, so no worktree or branch name outranks the "Hide panel" action.
    let dir = TempDir::new();
    let (workspaces, cx) = open_workspaces(dir.0.clone(), cx);
    cx.simulate_keystrokes("cmd-t");
    cx.run_until_parked();
    let first = workspace(&workspaces, 0, cx);
    first.update_in(cx, |ws, window, cx| ws.hide_panel(1, window, cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| first.read(cx).is_hidden(1)));

    cx.simulate_keystrokes("cmd-p");
    search("Terminal 1", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("Terminal 1"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!cx.read(|cx| first.read(cx).is_hidden(1)));
    assert!(panel_focused(&first, 1, cx));

    // "Hide panel" hides the focused one again.
    cx.simulate_keystrokes("cmd-p");
    search("hide panel", cx);
    assert_eq!(selected(&workspaces, cx).as_deref(), Some("Hide panel"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(cx.read(|cx| first.read(cx).is_hidden(1)));
}
