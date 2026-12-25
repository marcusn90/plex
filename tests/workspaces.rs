use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualContext,
    VisualTestContext, point, px,
};
use plex::agent_hook::{self, Status};
use plex::diff_view::DiffView;
use plex::file_view::FileView;
use plex::icon::Icon;
use plex::layout::Layout;
use plex::paths::{PathArg, path_arg, working_dir};
use plex::review_view::ReviewView;
use plex::state::SAVE_DELAY;
use plex::state::{self, AppState, PanelKind, WorkspaceState};
use plex::status::Level;
use plex::task_view::TaskView;
use plex::terminal_view::TerminalView;
use plex::workspace::{ClosePanel, NewDiff, NewReview, NewTerminal, WidenPanel};
use plex::workspaces::{MAX_SIDEBAR_WIDTH, MAX_ZOOM, MIN_SIDEBAR_WIDTH};
use plex::{Workspace, Workspaces};
use uuid::Uuid;

// Fresh empty dir per test (canonical, so it compares equal to resolved paths); removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-ws-{}-{n}", std::process::id()));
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

fn open_workspaces(cx: &mut TestAppContext) -> (Entity<Workspaces>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    // Test windows start inactive, and gpui sends no focus events to an inactive window.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (workspaces, cx)
}

// What "+" does once a folder is picked (the test platform has no folder picker).
fn open_workspace(workspaces: &Entity<Workspaces>, root: &Path, cx: &mut VisualTestContext) {
    let root = root.to_path_buf();
    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.open_workspace(root, window, cx)
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

// For selectors built at runtime (e.g. with a panel id); leaking is fine in a test.
fn click_dynamic(cx: &mut VisualTestContext, selector: String) {
    click(cx, Box::leak(selector.into_boxed_str()));
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    // First small move crosses gpui's drag threshold and starts the drag.
    cx.simulate_mouse_move(
        from + point(px(5.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

// Panel ids of a workspace in layout order, as the sidebar lists them.
fn panel_ids(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<usize> {
    cx.read(|cx| workspace.read(cx).layout().unwrap().panel_ids())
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

fn active(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspaces.read(cx).active())
}

fn panel_count(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).panels().len())
}

fn workspace(
    workspaces: &Entity<Workspaces>,
    ix: usize,
    cx: &mut VisualTestContext,
) -> Entity<Workspace> {
    cx.read(|cx| workspaces.read(cx).workspaces()[ix].clone())
}

// Whether the first panel of workspace `ix` has focus.
fn first_panel_focused(
    workspaces: &Entity<Workspaces>,
    ix: usize,
    cx: &mut VisualTestContext,
) -> bool {
    let workspace = workspace(workspaces, ix, cx);
    cx.update(|window, cx| {
        workspace.read(cx).panels()[0]
            .focus_handle
            .contains_focused(window, cx)
    })
}

#[gpui::test]
fn starts_with_one_workspace(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);

    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
    assert!(cx.debug_bounds("workspace-tab-0").is_some());
    assert!(cx.debug_bounds("new-workspace-button").is_some());
    assert!(cx.debug_bounds("panel-1").is_some());
    assert!(first_panel_focused(&workspaces, 0, cx));

    // The title bar shows the workspace name and, without a config, that it's in the session.
    assert!(cx.debug_bounds("workspace-root").is_some());
    assert!(cx.debug_bounds("workspace-source").is_some());

    // The last workspace can't be closed: its menu item does nothing.
    click(cx, "workspace-menu-button");
    click(cx, "workspace-menu-close");
    assert!(!cx.has_pending_prompt());
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
}

#[gpui::test]
fn new_workspace_has_its_own_panels(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);

    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    assert_eq!(active(&workspaces, cx), 1);
    assert!(cx.debug_bounds("workspace-tab-1").is_some());
    assert!(first_panel_focused(&workspaces, 1, cx));

    // Panels open in the shown workspace only.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let first = workspace(&workspaces, 0, cx);
    let second = workspace(&workspaces, 1, cx);
    assert_eq!(panel_count(&first, cx), 1);
    assert_eq!(panel_count(&second, cx), 2);
}

#[gpui::test]
fn switches_workspaces_and_restores_focus(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    assert_eq!(active(&workspaces, cx), 1);

    // From inside a focused terminal.
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    assert_eq!(active(&workspaces, cx), 0);
    assert!(first_panel_focused(&workspaces, 0, cx));
    let shown = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    assert_eq!(shown, workspace(&workspaces, 0, cx));

    click(cx, "workspace-tab-1");
    assert_eq!(active(&workspaces, cx), 1);
    assert!(first_panel_focused(&workspaces, 1, cx));

    // No workspace 3: nothing changes.
    cx.simulate_keystrokes("ctrl-3");
    cx.run_until_parked();
    assert_eq!(active(&workspaces, cx), 1);
}

#[gpui::test]
fn closes_workspace_and_its_panels(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    let closed = workspace(&workspaces, 1, cx).downgrade();

    // From the "⋮" menu next to the workspace name.
    click(cx, "workspace-menu-button");
    let closed_menu_open = cx.read(|cx| closed.upgrade().unwrap().read(cx).workspace_menu_open());
    assert!(closed_menu_open);
    click(cx, "workspace-menu-close");

    // Asks first; cancelling keeps it.
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 2);
    assert_eq!(active(&workspaces, cx), 1);

    cx.simulate_keystrokes("cmd-shift-w");
    cx.run_until_parked();
    let (message, _) = cx.pending_prompt().expect("close asks first");
    assert!(message.contains("Close workspace"), "{message}");
    cx.simulate_prompt_answer("Close");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
    assert_eq!(active(&workspaces, cx), 0);
    assert!(first_panel_focused(&workspaces, 0, cx));
    // Nothing keeps the closed workspace (and so its terminals) alive.
    assert!(closed.upgrade().is_none());

    // The last one stays, without asking.
    cx.simulate_keystrokes("cmd-shift-w");
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
}

#[gpui::test]
fn terminals_start_in_workspace_root(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);

    let second = workspace(&workspaces, 1, cx);
    assert_eq!(cx.read(|cx| second.read(cx).root().to_path_buf()), dir.0);
    // The title bar names the root folder.
    assert!(cx.debug_bounds("workspace-root").is_some());

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    for panel in [1, 2] {
        let terminal = cx.read(|cx| {
            let panel = second.read(cx).panel(panel).unwrap();
            let view = panel.view.clone().downcast::<TerminalView>().unwrap();
            view.read(cx).terminal().clone()
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while cx.read(|cx| terminal.read(cx).current_dir()) != Some(dir.0.clone()) {
            assert!(
                Instant::now() < deadline,
                "terminal {panel} not in the root folder"
            );
            std::thread::sleep(Duration::from_millis(20));
            cx.run_until_parked();
        }
    }
}

#[gpui::test]
fn diff_and_review_default_to_root_repo(cx: &mut TestAppContext) {
    let repo = TempDir::new();
    git_init(&repo.0);
    std::fs::create_dir(repo.0.join("sub")).unwrap();
    let (workspaces, cx) = open_workspaces(cx);
    // A subfolder: diffs and code reviews resolve it to the repo root.
    open_workspace(&workspaces, &repo.0.join("sub"), cx);
    let second = workspace(&workspaces, 1, cx);

    // Without a terminal to follow, the diff uses the root folder.
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert_eq!(panel_count(&second, cx), 0);
    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    cx.dispatch_action(NewReview);
    cx.run_until_parked();

    let (diff_repo, review_repo) = cx.read(|cx| {
        let panels = second.read(cx).panels();
        let diff = panels[0].view.clone().downcast::<DiffView>().unwrap();
        let review = panels[1].view.clone().downcast::<ReviewView>().unwrap();
        (
            diff.read(cx).repo().clone(),
            review.read(cx).review().read(cx).repo.clone(),
        )
    });
    assert_eq!(diff_repo, repo.0);
    assert_eq!(review_repo, repo.0);
}

#[gpui::test]
fn workspace_menu_closes_on_outside_click(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let first = workspace(&workspaces, 0, cx);

    click(cx, "workspace-menu-button");
    assert!(cx.read(|cx| first.read(cx).workspace_menu_open()));
    click(cx, "panel-1");
    assert!(!cx.read(|cx| first.read(cx).workspace_menu_open()));
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
}

#[gpui::test]
fn sidebar_collapses_and_expands(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    assert!(cx.read(|cx| workspaces.read(cx).sidebar_open()));
    assert!(cx.debug_bounds("sidebar-panel-0-1").is_some());
    let collapse = cx.debug_bounds("sidebar-toggle").unwrap();

    click(cx, "sidebar-toggle");
    assert!(!cx.read(|cx| workspaces.read(cx).sidebar_open()));
    // The rail still switches workspaces and adds new ones.
    assert!(cx.debug_bounds("workspace-tab-0").is_some());
    assert!(cx.debug_bounds("new-workspace-button").is_some());
    // The expand button sits at the top of the rail, above the workspaces, where the collapse
    // button was (the header's bottom border may shift it by a fraction of a pixel).
    let expand = cx.debug_bounds("sidebar-toggle").unwrap();
    assert!(expand.bottom() <= cx.debug_bounds("workspace-tab-0").unwrap().top());
    assert_eq!(expand.left(), collapse.left());
    assert!((expand.top() - collapse.top()).abs() <= px(1.));

    // From inside a focused terminal.
    cx.simulate_keystrokes("cmd-b");
    cx.run_until_parked();
    assert!(cx.read(|cx| workspaces.read(cx).sidebar_open()));
}

#[gpui::test]
fn sidebar_resizes_by_its_edge(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let edge = cx.debug_bounds("sidebar-resize").unwrap().center();

    drag(cx, edge, point(px(300.), edge.y));
    let width = cx.read(|cx| workspaces.read(cx).sidebar_width());
    assert_eq!(width, px(300.));
    let edge = cx.debug_bounds("sidebar-resize").unwrap();
    assert_eq!(edge.origin.x, px(300.));

    // Clamped at both ends.
    drag(cx, edge.center(), point(px(10.), edge.center().y));
    assert_eq!(
        cx.read(|cx| workspaces.read(cx).sidebar_width()),
        MIN_SIDEBAR_WIDTH
    );
    let edge = cx.debug_bounds("sidebar-resize").unwrap().center();
    drag(cx, edge, point(px(900.), edge.y));
    assert_eq!(
        cx.read(|cx| workspaces.read(cx).sidebar_width()),
        MAX_SIDEBAR_WIDTH
    );
}

#[gpui::test]
fn zooms_the_whole_ui(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let zoom = |cx: &mut VisualTestContext| cx.read(|cx| workspaces.read(cx).zoom());
    let status_bar_height =
        |cx: &mut VisualTestContext| cx.debug_bounds("status-bar").unwrap().size.height;
    assert_eq!(status_bar_height(cx), px(24.));

    cx.simulate_keystrokes("cmd-= cmd-=");
    assert_eq!(zoom(cx), 1.2);
    assert_eq!(cx.update(|window, _| window.rem_size()), px(16. * 1.2));
    // Layout rounds to whole pixels.
    assert_eq!(status_bar_height(cx), px((24. * 1.2_f32).round()));

    cx.simulate_keystrokes("cmd-- cmd-- cmd--");
    assert_eq!(zoom(cx), 0.9);
    cx.simulate_keystrokes("cmd-0");
    assert_eq!(zoom(cx), 1.);
    assert_eq!(status_bar_height(cx), px(24.));

    // Clamped, and kept in the saved state.
    workspaces.update(cx, |workspaces, cx| workspaces.set_zoom(5., cx));
    assert_eq!(zoom(cx), MAX_ZOOM);
    let state = cx.read(|cx| workspaces.read(cx).snapshot(cx));
    assert_eq!(state.zoom, MAX_ZOOM);
}

// `plex <path>`: a saved workspace in that folder is switched to, any other folder is added.
#[gpui::test]
fn opens_folder_from_command_line(cx: &mut TestAppContext) {
    let first = TempDir::new();
    let second = TempDir::new();
    let state = {
        let (workspaces, cx) = open_workspaces(cx);
        open_workspace(&workspaces, &first.0, cx);
        open_workspace(&workspaces, &second.0, cx);
        cx.read(|cx| workspaces.read(cx).snapshot(cx))
    };
    assert_eq!(state.workspaces.len(), 3);
    assert_eq!(state.active, 2);

    let (restored, cx) = cx.add_window_view(|window, cx| {
        let mut workspaces = Workspaces::restore(
            Workspace::with_shell,
            &state,
            Vec::new(),
            first.0.clone(),
            window,
            cx,
        );
        workspaces.open_or_activate(first.0.clone(), window, cx);
        workspaces
    });
    cx.run_until_parked();
    let roots = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspaces = restored.read(cx);
            let roots: Vec<PathBuf> = workspaces
                .workspaces()
                .iter()
                .map(|ws| ws.read(cx).root().to_path_buf())
                .collect();
            (roots, workspaces.active())
        })
    };
    let (open, active) = roots(cx);
    assert_eq!(open.len(), 3);
    assert_eq!(open[active], first.0);

    let new = TempDir::new();
    restored.update_in(cx, |workspaces, window, cx| {
        workspaces.open_or_activate(new.0.clone(), window, cx)
    });
    cx.run_until_parked();
    let (open, active) = roots(cx);
    assert_eq!(open.len(), 4);
    assert_eq!(active, 3);
    assert_eq!(open[3], new.0);
}

// The path argument is resolved against the working directory: a folder is a workspace, a
// file a workspace config; missing paths aren't opened.
#[test]
fn resolves_path_argument() {
    let dir = TempDir::new();
    std::fs::write(dir.0.join("x.plex.json"), "").unwrap();
    assert_eq!(
        path_arg(dir.0.to_str().unwrap()),
        Ok(PathArg::Folder(dir.0.clone()))
    );
    assert_eq!(
        path_arg("."),
        Ok(PathArg::Folder(
            std::env::current_dir().unwrap().canonicalize().unwrap()
        ))
    );
    let file = dir.0.join("x.plex.json");
    assert_eq!(
        path_arg(file.to_str().unwrap()),
        Ok(PathArg::File(file.canonicalize().unwrap()))
    );
    let missing = dir.0.join("missing");
    assert!(
        path_arg(missing.to_str().unwrap())
            .unwrap_err()
            .contains("Can't open")
    );
}

#[gpui::test]
fn restores_zoom(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    workspaces.update(cx, |workspaces, cx| workspaces.set_zoom(1.5, cx));
    let state = cx.read(|cx| workspaces.read(cx).snapshot(cx));

    let (restored, cx) = cx.add_window_view(|window, cx| {
        Workspaces::restore(
            Workspace::with_shell,
            &state,
            Vec::new(),
            working_dir(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| restored.read(cx).zoom()), 1.5);
    assert_eq!(cx.update(|window, _| window.rem_size()), px(16. * 1.5));
}

#[gpui::test]
fn sidebar_lists_panels_and_focuses_them(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let first = workspace(&workspaces, 0, cx);
    let second = workspace(&workspaces, 1, cx);
    let ids = panel_ids(&second, cx);
    assert_eq!(ids.len(), 2);

    // Both workspaces list their panels; the new terminal is the active one.
    assert!(cx.debug_bounds("sidebar-panel-0-1").is_some());
    for id in &ids {
        assert!(
            cx.debug_bounds(Box::leak(format!("sidebar-panel-1-{id}").into_boxed_str()))
                .is_some()
        );
    }
    assert_eq!(cx.read(|cx| second.read(cx).active_panel()), Some(ids[1]));

    click_dynamic(cx, format!("sidebar-panel-1-{}", ids[0]));
    assert!(panel_focused(&second, ids[0], cx));
    assert_eq!(cx.read(|cx| second.read(cx).active_panel()), Some(ids[0]));

    // A panel of another workspace switches to it.
    click(cx, "sidebar-panel-0-1");
    assert_eq!(active(&workspaces, cx), 0);
    assert!(panel_focused(&first, 1, cx));
    // The hidden workspace remembers its active panel.
    assert_eq!(cx.read(|cx| second.read(cx).active_panel()), Some(ids[0]));

    // Focus moved inside the workspace (clicking the panel) shows up in the sidebar too.
    click(cx, "workspace-tab-1");
    click_dynamic(cx, format!("panel-{}", ids[1]));
    assert!(panel_focused(&second, ids[1], cx), "click focuses");
    assert_eq!(cx.read(|cx| second.read(cx).active_panel()), Some(ids[1]));
}

#[gpui::test]
fn sidebar_workspace_expands_and_collapses(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    assert!(cx.read(|cx| workspaces.read(cx).expanded(0)));

    click(cx, "workspace-expand-0");
    assert!(!cx.read(|cx| workspaces.read(cx).expanded(0)));
    // Only toggles the list; doesn't switch or close anything.
    assert_eq!(active(&workspaces, cx), 0);

    click(cx, "workspace-expand-0");
    assert!(cx.read(|cx| workspaces.read(cx).expanded(0)));
    assert!(cx.debug_bounds("sidebar-open-0").is_some());
}

#[gpui::test]
fn sidebar_adds_panel_to_its_workspace(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    let first = workspace(&workspaces, 0, cx);
    assert_eq!(active(&workspaces, cx), 1);

    // An icon in the first workspace's "Open:" row switches to it and opens the panel there.
    click(cx, "sidebar-open-0-terminal");
    assert_eq!(active(&workspaces, cx), 0);
    assert_eq!(panel_count(&first, cx), 2);
    let ids = panel_ids(&first, cx);
    assert_eq!(cx.read(|cx| first.read(cx).active_panel()), Some(ids[1]));
}

#[gpui::test]
fn sidebar_open_icons_open_each_type(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let first = workspace(&workspaces, 0, cx);
    // A stand-in, so no real Claude starts.
    first.update(cx, |workspace, _| {
        workspace.set_claude_program("true".to_string())
    });
    let last_kind = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspace = first.read(cx);
            workspace.panel_kind(workspace.panels().last().unwrap())
        })
    };
    for (icon, kind) in [
        ("sidebar-open-0-terminal", "Terminal"),
        ("sidebar-open-0-claude", "Claude Code"),
        ("sidebar-open-0-diff", "Diff"),
        ("sidebar-open-0-review", "Code review"),
        ("sidebar-open-0-file", "File"),
    ] {
        click(cx, icon);
        assert_eq!(last_kind(cx), kind, "{icon}");
    }
    assert_eq!(panel_count(&first, cx), 6);
}

#[gpui::test]
fn sidebar_marks_active_workspace_and_remembered_panel(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    let second = workspace(&workspaces, 1, cx);
    let second_panel = panel_ids(&second, cx)[0];

    // Every panel row has its kind's icon (colored for each workspace's active panel, the
    // one focused on switching back), no dot.
    assert!(
        cx.debug_bounds(Box::leak(
            format!("sidebar-panel-icon-1-{second_panel}").into_boxed_str()
        ))
        .is_some()
    );
    assert!(cx.debug_bounds("sidebar-panel-icon-0-1").is_some());
    // Each workspace is its own block in the sidebar.
    assert!(cx.debug_bounds("workspace-group-0").is_some());
    assert!(cx.debug_bounds("workspace-group-1").is_some());

    // The active one becomes a newly opened panel, which gets its own icon too.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let new_panel = panel_ids(&second, cx)[1];
    assert_eq!(
        cx.read(|cx| second.read(cx).active_panel()),
        Some(new_panel)
    );
    assert!(
        cx.debug_bounds(Box::leak(
            format!("sidebar-panel-icon-1-{new_panel}").into_boxed_str()
        ))
        .is_some()
    );
    // Same icon as the "Open:" row's terminal button; a diff gets the diff one.
    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    let ids = panel_ids(&second, cx);
    let icons: Vec<_> = cx.read(|cx| {
        let ws = second.read(cx);
        ids.into_iter()
            .map(|id| ws.panel_icon(ws.panel(id).unwrap()))
            .collect()
    });
    assert_eq!(icons, [Icon::Terminal, Icon::Terminal, Icon::Diff]);
}

#[gpui::test]
fn sidebar_shows_panel_shortcuts_only_for_shown_workspace(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    // Collapsed while the second workspace gets a panel, so its row is first drawn while
    // that workspace is hidden (gpui keeps bounds of elements drawn earlier).
    click(cx, "sidebar-toggle");
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let second = workspace(&workspaces, 1, cx);
    let new_panel = panel_ids(&second, cx)[1];
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    click(cx, "sidebar-toggle");

    assert!(cx.debug_bounds("sidebar-panel-hint-0-1").is_some());
    let hidden = format!("sidebar-panel-{}-{new_panel}", 1);
    assert!(
        cx.debug_bounds(Box::leak(hidden.into_boxed_str()))
            .is_some()
    );
    let hint = format!("sidebar-panel-hint-1-{new_panel}");
    assert!(cx.debug_bounds(Box::leak(hint.into_boxed_str())).is_none());
}

#[gpui::test]
fn status_bar_lists_messages_by_workspace(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    let first = workspace(&workspaces, 0, cx);
    let second = workspace(&workspaces, 1, cx);
    let messages = cx.read(|cx| workspaces.read(cx).messages().clone());
    let errors = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let messages = messages.read(cx);
            let ids: Vec<_> = messages.of(Level::Error).map(|m| m.id).collect();
            (ids, messages.unseen(Level::Error))
        })
    };

    // One error from the hidden workspace, one from a refused panel in the shown one.
    first.update_in(cx, |workspace, _, cx| {
        workspace.report(Level::Error, "boom", cx)
    });
    // It has one terminal already.
    second.update(cx, |workspace, _| workspace.set_max_terminals(1));
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let (ids, unseen) = errors(cx);
    assert_eq!(ids.len(), 2);
    assert!(unseen);
    let tags: Vec<_> = cx.read(|cx| {
        messages
            .read(cx)
            .of(Level::Error)
            .map(|m| m.workspace.as_ref().unwrap().0)
            .collect()
    });
    assert_eq!(tags, [second.entity_id(), first.entity_id()]);

    // Opening the popup marks them seen; clicking a message's workspace switches to it.
    click(cx, "status-error");
    assert_eq!(
        cx.read(|cx| workspaces.read(cx).status_popup()),
        Some(Level::Error)
    );
    assert!(!errors(cx).1);
    click_dynamic(cx, format!("status-source-{}", ids[1]));
    assert_eq!(active(&workspaces, cx), 0);
    assert_eq!(cx.read(|cx| workspaces.read(cx).status_popup()), None);

    click(cx, "status-error");
    click_dynamic(cx, format!("status-dismiss-{}", ids[0]));
    assert_eq!(errors(cx).0, [ids[1]]);
    click(cx, "status-clear");
    assert!(errors(cx).0.is_empty());
    assert_eq!(cx.read(|cx| workspaces.read(cx).status_popup()), None);
}

#[gpui::test]
fn status_popup_closes_on_outside_click(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let messages = cx.read(|cx| workspaces.read(cx).messages().clone());
    messages.update(cx, |messages, cx| {
        messages.push(Level::Info, None, "hello", cx)
    });
    cx.run_until_parked();
    click(cx, "status-info");
    assert_eq!(
        cx.read(|cx| workspaces.read(cx).status_popup()),
        Some(Level::Info)
    );
    cx.simulate_click(point(px(300.), px(200.)), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).status_popup()), None);
}

#[gpui::test]
fn status_bar_shows_plex_usage(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let view = cx.read(|cx| workspaces.read(cx).usage_view().clone());
    // The first sample is read at once: this test process's memory.
    let usage = cx.read(|cx| view.read(cx).usage().cloned()).unwrap();
    assert!(usage.memory > 0);
    let bar = cx.debug_bounds("status-bar").unwrap();
    let readout = cx.debug_bounds("status-usage").unwrap();
    // At the left end of the bar.
    assert!(readout.origin.x < bar.center().x);
    assert!(bar.contains(&readout.center()));
}

// A saved workspace's layout with panel kinds instead of ids, which change on restore.
fn shape(workspace: &WorkspaceState) -> String {
    fn layout(node: &Layout, workspace: &WorkspaceState) -> String {
        match node {
            Layout::Panel(id) => panel(Some(*id), workspace),
            Layout::Split {
                axis,
                ratio,
                first,
                second,
                ..
            } => format!(
                "{axis:?}({ratio:.2}, {}, {})",
                layout(first, workspace),
                layout(second, workspace)
            ),
        }
    }
    fn panel(id: Option<usize>, workspace: &WorkspaceState) -> String {
        let kind = workspace.panels.iter().find(|panel| Some(panel.id) == id);
        match kind.map(|panel| &panel.kind) {
            Some(PanelKind::Terminal { title, .. }) => title.clone(),
            Some(PanelKind::Claude { .. }) => "Claude".into(),
            Some(PanelKind::Diff { repo, .. }) => format!("Diff {}", repo.display()),
            Some(PanelKind::Review { repo }) => format!("Review {}", repo.display()),
            Some(PanelKind::File {
                path,
                line,
                last_line,
            }) => format!("File {}:{line:?}-{last_line:?}", path.display()),
            Some(PanelKind::Notes) => "Notes".into(),
            Some(PanelKind::Tasks) => "Tasks".into(),
            Some(PanelKind::Task { task }) => format!("Task {task}"),
            Some(PanelKind::TaskDiff { task }) => format!("Task diff {task}"),
            Some(PanelKind::Chain { task }) => format!("Chain {task}"),
            Some(PanelKind::TaskReview { task }) => format!("Task review {task}"),
            Some(PanelKind::Walkthrough { task }) => format!("Walkthrough {task}"),
            Some(PanelKind::PullRequest { dir }) => format!("PR {}", dir.display()),
            Some(PanelKind::TrackedPr { row }) => format!("Tracked PR {row}"),
            Some(PanelKind::TrackedWalkthrough { row }) => format!("Tracked walkthrough {row}"),
            None => "-".into(),
        }
    }
    format!(
        "{} expanded={} terminals={} active={} {}",
        workspace.repos[0].display(),
        workspace.expanded,
        workspace.terminal_count,
        panel(workspace.active_panel, workspace),
        workspace
            .layout
            .as_ref()
            .map_or("empty".into(), |node| layout(node, workspace)),
    )
}

fn shapes(state: &AppState) -> Vec<String> {
    state.workspaces.iter().map(shape).collect()
}

#[gpui::test]
fn restores_saved_workspaces(cx: &mut TestAppContext) {
    let repo = TempDir::new();
    git_init(&repo.0);
    let other = TempDir::new();

    let saved = {
        let (workspaces, cx) = open_workspaces(cx);
        open_workspace(&workspaces, &repo.0, cx);
        cx.dispatch_action(NewDiff);
        cx.run_until_parked();
        cx.dispatch_action(NewReview);
        cx.run_until_parked();
        cx.dispatch_action(WidenPanel);
        cx.run_until_parked();
        let second = workspace(&workspaces, 1, cx);
        add_comment(&second, "rename this", cx);
        std::fs::write(repo.0.join("notes.md"), "a\nb\n").unwrap();
        second.update_in(cx, |workspace, window, cx| {
            workspace.open_file(repo.0.join("notes.md"), Some(1..=2), window, cx)
        });
        cx.run_until_parked();
        // The terminal ends up shown and focused.
        let terminal = panel_ids(&second, cx)[0];
        second.update_in(cx, |workspace, window, cx| {
            workspace.focus_panel_id(terminal, window, cx)
        });
        open_workspace(&workspaces, &other.0, cx);
        click(cx, "workspace-expand-0");
        click(cx, "workspace-tab-1");
        cx.read(|cx| workspaces.read(cx).snapshot(cx))
    };
    assert_eq!(saved.workspaces.len(), 3);
    assert_eq!(saved.active, 1);
    assert!(!saved.workspaces[0].expanded);
    assert_eq!(saved.workspaces[1].panels.len(), 4);
    assert_eq!(saved.workspaces[1].reviews.len(), 1);
    // Reviews without comments aren't saved.
    assert!(saved.workspaces[0].reviews.is_empty());

    let (restored, cx) = cx.add_window_view(|window, cx| {
        Workspaces::restore(
            Workspace::with_shell,
            &saved,
            Vec::new(),
            working_dir(),
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    let state = cx.read(|cx| restored.read(cx).snapshot(cx));
    assert_eq!(shapes(&state), shapes(&saved));
    assert_eq!(state.active, 1);
    assert_eq!(state.sidebar_open, saved.sidebar_open);
    assert_eq!(state.sidebar_width, saved.sidebar_width);
    assert_eq!(state.workspaces[1].reviews, saved.workspaces[1].reviews);
    // The saved active panel has focus again.
    let second = workspace(&restored, 1, cx);
    let terminal = panel_ids(&second, cx)[0];
    assert!(panel_focused(&second, terminal, cx));
    let preview = cx.read(|cx| {
        second.read(cx).panels().iter().find_map(|panel| {
            let view = panel.view.clone().downcast::<FileView>().ok()?;
            Some((view.read(cx).target(), view.read(cx).lines().to_vec()))
        })
    });
    assert_eq!(
        preview,
        Some((Some(1..=2), vec!["a".to_string(), "b".to_string()]))
    );
    // The diff and code review panels share the restored comments.
    let (diff_review, panel_review) = cx.read(|cx| {
        let panels = second.read(cx).panels();
        let find = |panel: &plex::panel::Panel| {
            let view = panel.view.clone();
            view.clone()
                .downcast::<DiffView>()
                .map(|diff| diff.read(cx).review().clone())
                .or_else(|_| {
                    view.downcast::<ReviewView>()
                        .map(|r| r.read(cx).review().clone())
                })
                .ok()
        };
        let reviews: Vec<_> = panels.iter().filter_map(find).collect();
        (reviews[0].clone(), reviews[1].clone())
    });
    assert_eq!(diff_review, panel_review);
    let text = cx.read(|cx| panel_review.read(cx).comments()[0].text.clone());
    assert_eq!(text, "rename this");
}

// Adds a comment with `text` to the review of the workspace's code review panel.
fn add_comment(workspace: &Entity<Workspace>, text: &str, cx: &mut VisualTestContext) {
    let review = cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.view.clone().downcast::<ReviewView>().ok())
            .map(|view| view.read(cx).review().clone())
            .expect("a code review panel")
    });
    let text = text.to_string();
    review.update(cx, |review, cx| {
        let lines = vec![plex::git::DiffLine {
            kind: plex::git::LineKind::Added,
            text: "+x".into(),
        }];
        let id = review.add("diff --git a/x b/x".into(), "x".into(), None, 0, lines);
        review.comment_mut(id).unwrap().text = text;
        cx.notify();
    });
    cx.run_until_parked();
}

#[gpui::test]
fn restore_without_saved_workspaces_starts_fresh(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::restore(
            Workspace::with_shell,
            &AppState::default(),
            Vec::new(),
            working_dir(),
            window,
            cx,
        )
    });
    cx.run_until_parked();
    let state = cx.read(|cx| workspaces.read(cx).snapshot(cx));
    assert_eq!(state.workspaces.len(), 1);
    assert_eq!(state.workspaces[0].repos, [working_dir()]);
    assert_eq!(state.workspaces[0].panels.len(), 1);
}

#[gpui::test]
fn saves_state_shortly_after_changes(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = dir.0.join("state.json");
    let (workspaces, cx) = open_workspaces(cx);
    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.save_to(path.clone(), window, cx)
    });

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    // Debounced: nothing written yet.
    assert!(!path.exists());

    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let (saved, notes) = state::load(&path);
    assert!(notes.is_empty(), "{notes:?}");
    let saved = saved.expect("state was saved");
    assert_eq!(saved.workspaces[0].panels.len(), 2);
    assert_eq!(saved.version, state::VERSION);
    assert_eq!(saved, cx.read(|cx| workspaces.read(cx).snapshot(cx)));

    // Comments are saved too.
    cx.dispatch_action(NewReview);
    cx.run_until_parked();
    let first = workspace(&workspaces, 0, cx);
    add_comment(&first, "typo", cx);
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let saved = state::load(&path).0.unwrap();
    assert_eq!(saved.workspaces[0].reviews[0].comments[0].text, "typo");
}

// Center of visible cell (`col`, `row`) of the terminal in panel `id`.
fn cell_center(
    workspace: &Entity<Workspace>,
    id: usize,
    col: usize,
    row: usize,
    cx: &mut VisualTestContext,
) -> Point<Pixels> {
    let index = panel_ids(workspace, cx)
        .iter()
        .position(|p| *p == id)
        .unwrap();
    // Each terminal panel's view has the "terminal" selector; only one is shown here.
    assert_eq!(index, 0, "expects the terminal to be the only panel");
    let bounds = cx.debug_bounds("terminal").expect("terminal rendered");
    let cell_width = cx.update(|window, _| {
        let font_id = window
            .text_system()
            .resolve_font(&gpui::font(plex::FONT_FAMILY));
        window
            .text_system()
            .advance(font_id, px(13.), 'm')
            .unwrap()
            .width
    });
    // 8px padding around the grid, 18px rows.
    let origin = bounds.origin + point(px(8.), px(8.));
    origin
        + point(
            cell_width * (col as f32 + 0.5),
            px(18.) * (row as f32 + 0.5),
        )
}

// Row and column where `needle` starts on the terminal screen, polling until it's there.
fn find_on_screen(
    workspace: &Entity<Workspace>,
    id: usize,
    needle: &str,
    cx: &mut VisualTestContext,
) -> (usize, usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| {
            let view = workspace.read(cx).panel(id).unwrap().view.clone();
            let view = view.downcast::<TerminalView>().unwrap();
            view.read(cx).terminal().read(cx).screen_text()
        });
        // Lines that start with it: the output, not the command that printed it.
        let found = screen
            .lines()
            .enumerate()
            .find_map(|(row, line)| line.starts_with(needle).then_some((row, 0)));
        if let Some(found) = found {
            return found;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} not on screen:\n{screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn hovered_link(
    workspace: &Entity<Workspace>,
    id: usize,
    cx: &mut VisualTestContext,
) -> Option<PathBuf> {
    cx.read(|cx| {
        let view = workspace.read(cx).panel(id).unwrap().view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).hovered_link().map(Path::to_path_buf)
    })
}

fn file_preview(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Option<(PathBuf, Option<std::ops::RangeInclusive<u32>>)> {
    cx.read(|cx| {
        workspace.read(cx).panels().iter().find_map(|panel| {
            let view = panel.view.clone().downcast::<FileView>().ok()?;
            Some((view.read(cx).path().to_path_buf(), view.read(cx).target()))
        })
    })
}

// A task id an agent writes in a terminal is a link: a click opens that task's panel.
#[gpui::test]
fn click_on_task_id_in_terminal_opens_the_task(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (workspaces, cx) = open_workspaces(cx);
    open_workspace(&workspaces, &dir.0, cx);
    let workspace = workspace(&workspaces, 1, cx);
    let terminal = panel_ids(&workspace, cx)[0];
    workspace
        .update(cx, |ws, cx| {
            ws.propose_task("canvas-arrange", "Arrange", "", cx)
        })
        .unwrap();

    cx.simulate_input("printf 'do (canvas-arrange) first, canvas-arranged\\n'");
    cx.simulate_keystrokes("enter");
    let (row, _) = find_on_screen(&workspace, terminal, "do (canvas-arrange) first", cx);
    let hovered = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let view = workspace.read(cx).panel(terminal).unwrap().view.clone();
            let view = view.downcast::<TerminalView>().unwrap();
            view.read(cx).hovered_task().map(String::from)
        })
    };
    // A longer word that only starts with the id isn't it.
    let longer = cell_center(&workspace, terminal, 28, row, cx);
    cx.simulate_mouse_move(longer, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(hovered(cx), None);
    let link = cell_center(&workspace, terminal, 6, row, cx);
    cx.simulate_mouse_move(link, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(hovered(cx).as_deref(), Some("canvas-arrange"));

    cx.simulate_click(link, Modifiers::none());
    cx.run_until_parked();
    let shown = cx.read(|cx| {
        workspace.read(cx).panels().iter().find_map(|panel| {
            let view = panel.view.clone().downcast::<TaskView>().ok()?;
            view.read(cx).task().map(|task| task.id.clone())
        })
    });
    assert_eq!(shown.as_deref(), Some("canvas-arrange"));
}

#[gpui::test]
fn click_on_path_in_terminal_opens_file_preview(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    std::fs::create_dir(dir.0.join("src")).unwrap();
    std::fs::write(
        dir.0.join("src/main.rs"),
        "fn a() {}\nfn b() {}\nfn c() {}\n",
    )
    .unwrap();
    std::fs::write(dir.0.join("README.md"), "# hi\n").unwrap();
    let (workspaces, cx) = open_workspaces(cx);
    open_workspace(&workspaces, &dir.0, cx);
    let workspace = workspace(&workspaces, 1, cx);
    let terminal = panel_ids(&workspace, cx)[0];

    cx.simulate_input(
        "printf 'src/main.rs:3 x\\nREADME.md y\\nsrc/gone.rs:1\\nsrc/main.rs:2-3\\n'",
    );
    cx.simulate_keystrokes("enter");
    let (row, _) = find_on_screen(&workspace, terminal, "src/main.rs:3 x", cx);
    let link = cell_center(&workspace, terminal, 4, row, cx);
    let text = cell_center(&workspace, terminal, 15, row, cx);

    // Hovering underlines it once it's known to be a file.
    cx.simulate_mouse_move(link, None, Modifiers::none());
    cx.run_until_parked();
    let main = dir.0.join("src/main.rs");
    assert_eq!(hovered_link(&workspace, terminal, cx), Some(main.clone()));
    // Not over the path anymore.
    cx.simulate_mouse_move(text, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(hovered_link(&workspace, terminal, cx), None);

    // A missing file isn't a link.
    let gone = cell_center(&workspace, terminal, 3, row + 2, cx);
    cx.simulate_mouse_move(gone, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(hovered_link(&workspace, terminal, cx), None);

    // Dragging from the path selects text instead of opening it.
    cx.simulate_mouse_move(link, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_mouse_down(link, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(text, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(text, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(file_preview(&workspace, cx), None);

    // A click opens the file at the line, next to the terminal.
    cx.simulate_mouse_move(link, None, Modifiers::none());
    cx.run_until_parked();
    cx.simulate_click(link, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        file_preview(&workspace, cx),
        Some((main.clone(), Some(3..=3)))
    );
    assert_eq!(panel_count(&workspace, cx), 2);
    let title = cx.read(|cx| workspace.read(cx).panels()[1].title.clone());
    assert_eq!(title.as_ref(), "src/main.rs");
    // Nothing got selected by the click.
    let selection = cx.read(|cx| {
        let view = workspace.read(cx).panel(terminal).unwrap().view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().read(cx).selection_text()
    });
    assert_eq!(selection, None);

    // ⌘-click opens without hovering first; another path reuses the preview.
    let readme = cell_center(&workspace, terminal, 2, row + 1, cx);
    cx.simulate_click(readme, Modifiers::command());
    cx.run_until_parked();
    assert_eq!(
        file_preview(&workspace, cx),
        Some((dir.0.join("README.md"), None))
    );
    assert_eq!(panel_count(&workspace, cx), 2);

    // A line range highlights all of it.
    let range = cell_center(&workspace, terminal, 2, row + 3, cx);
    cx.simulate_click(range, Modifiers::command());
    cx.run_until_parked();
    assert_eq!(file_preview(&workspace, cx), Some((main, Some(2..=3))));
}

#[gpui::test]
fn sidebar_lists_worktrees_each_with_open_row(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let feature = plex::git::add_worktree(&dir.0, "feat-x").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    let main_branch = cx.read(|cx| ws.read(cx).repos()[0].own_worktree().unwrap().name());

    // Both worktrees are listed, also the one without panels, each with its own row.
    let top = |cx: &mut VisualTestContext, selector: String| {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} not rendered"))
            .top()
    };
    let main_heading = top(cx, format!("sidebar-worktree-1-{main_branch}"));
    let main_new = top(cx, "sidebar-open-1".into());
    let feature_heading = top(cx, "sidebar-worktree-1-feat-x".into());
    let feature_new = top(cx, "sidebar-open-1-feat-x".into());
    assert!(main_heading < main_new && main_new < feature_heading);
    assert!(feature_heading < feature_new);
    // Each heading starts with a branch icon, the repo's own too.
    let main_icon = top(cx, format!("sidebar-worktree-icon-1-{main_branch}"));
    let feature_icon = top(cx, "sidebar-worktree-icon-1-feat-x".into());
    assert!(main_icon >= main_heading && feature_icon >= feature_heading);

    // The worktree's row opens the panel there.
    click(cx, "sidebar-open-1-feat-x-terminal");
    let ids = panel_ids(&ws, cx);
    assert_eq!(ids.len(), 2);
    let panel_dir =
        |id, cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).panel(id).unwrap().dir.clone());
    assert_eq!(panel_dir(ids[1], cx), feature);
    // Listed under its worktree, above that worktree's "Open:" row.
    let row = top(cx, format!("sidebar-panel-1-{}", ids[1]));
    let feature_new = top(cx, "sidebar-open-1-feat-x".into());
    assert!(feature_heading < row && row < feature_new);

    // The workspace's own row opens panels in its root, even with another worktree focused.
    click(cx, "sidebar-open-1-terminal");
    let ids = panel_ids(&ws, cx);
    assert_eq!(ids.len(), 3);
    let root = cx.read(|cx| ws.read(cx).root().to_path_buf());
    assert_eq!(panel_dir(ids[2], cx), root);
}

#[gpui::test]
fn sidebar_open_icons_use_their_worktree(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let feature = plex::git::add_worktree(&dir.0, "feat-x").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    ws.update(cx, |workspace, _| {
        workspace.set_claude_program("true".to_string())
    });
    // Focused panel in the root, so a panel landing in the worktree comes from the icon.
    let root_panel = panel_ids(&ws, cx)[0];
    let last = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspace = ws.read(cx);
            let panel = workspace.panels().last().unwrap();
            (workspace.panel_kind(panel), panel.dir.clone())
        })
    };
    for (kind, name) in [
        ("terminal", "Terminal"),
        ("claude", "Claude Code"),
        ("diff", "Diff"),
        ("review", "Code review"),
        ("file", "File"),
    ] {
        ws.update_in(cx, |workspace, window, cx| {
            workspace.focus_panel_id(root_panel, window, cx)
        });
        click_dynamic(cx, format!("sidebar-open-1-feat-x-{kind}"));
        let (shown, panel_dir) = last(cx);
        assert_eq!(shown, name, "{kind}");
        assert_eq!(panel_dir.canonicalize().unwrap(), feature, "{kind}");
    }
    // Past `POPUP_AT_PANELS` they pop up rather than split the layout.
    assert_eq!(cx.read(|cx| ws.read(cx).panels().len()), 6);
}

#[gpui::test]
fn compact_sidebar_shows_panels_as_icons_and_actions_in_menus(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    click(cx, "sidebar-compact-toggle");
    assert!(cx.read(|cx| workspaces.read(cx).sidebar_compact()));
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let feature = plex::git::add_worktree(&dir.0, "feat-x").unwrap();
    // Opened after switching, so its full view's rows were never drawn.
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    let main = panel_ids(&ws, cx)[0];

    // The worktree's "⋮" opens a terminal in it; it shows as an icon in its row.
    click(cx, "sidebar-worktree-menu-1-feat-x");
    click(cx, "sidebar-worktree-menu-1-feat-x-open-terminal");
    let (opened, opened_dir) = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        (panel.id, panel.dir.clone())
    });
    assert_eq!(opened_dir.canonicalize().unwrap(), feature);
    assert!(cx.debug_bounds("sidebar-panels-1-feat-x").is_some());
    assert!(cx.debug_bounds("sidebar-open-1-feat-x").is_none());
    assert!(cx.debug_bounds("sidebar-new-worktree-1").is_none());
    assert!(
        cx.debug_bounds("sidebar-remove-worktree-1-feat-x")
            .is_none()
    );

    // Clicking a panel's icon focuses it.
    click_dynamic(cx, format!("sidebar-panel-1-{main}"));
    assert!(panel_focused(&ws, main, cx));
    click_dynamic(cx, format!("sidebar-panel-1-{opened}"));
    assert!(panel_focused(&ws, opened, cx));

    // A click outside closes a menu without doing anything.
    click(cx, "sidebar-repo-menu-1-0");
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::none());
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).new_worktree_open()));

    // The repo's menu starts a new worktree; the worktree's asks to remove it.
    click(cx, "sidebar-repo-menu-1-0");
    click(cx, "sidebar-repo-menu-1-0-new-worktree");
    assert!(cx.read(|cx| ws.read(cx).new_worktree_open()));
    click(cx, "sidebar-worktree-menu-1-feat-x");
    click(cx, "sidebar-worktree-menu-1-feat-x-remove");
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));

    // Saved with the session.
    assert!(cx.read(|cx| workspaces.read(cx).snapshot(cx).sidebar_compact));
}

#[gpui::test]
fn the_sidebar_shows_a_worktree_behind_origin_and_its_menu_pulls_it(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    let remote = TempDir::new();
    repo_with_commit(&dir.0);
    let origin = remote.0.join("origin.git");
    run_git(&remote.0, &["init", "-q", "--bare", "origin.git"]);
    run_git(
        &dir.0,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    let feature = plex::git::add_worktree(&dir.0, "feat-x").unwrap();
    run_git(&feature, &["push", "-q", "origin", "feat-x"]);
    // Origin's feat-x moves on (pushed from another clone), and is fetched.
    let other = remote.0.join("other");
    run_git(
        &remote.0,
        &["clone", "-q", "-b", "feat-x", "origin.git", "other"],
    );
    std::fs::write(other.join("a.txt"), "two\n").unwrap();
    let identity = ["-c", "user.name=plex", "-c", "user.email=plex@test"];
    run_git(
        &other,
        &[&identity[..], &["commit", "-q", "-am", "Moved"]].concat(),
    );
    run_git(&other, &["push", "-q", "origin", "feat-x"]);
    run_git(&dir.0, &["fetch", "-q", "origin"]);
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    counts.update(cx, |counts, cx| counts.refresh(&feature, None, cx));
    let wait = |cx: &mut VisualTestContext, behind: bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            let read = |cx: &mut VisualTestContext| {
                cx.read(|cx| counts.read(cx).behind(&feature).is_some())
            };
            if read(cx) == behind {
                break;
            }
            assert!(Instant::now() < deadline, "timed out (behind: {behind})");
            std::thread::sleep(Duration::from_millis(20));
        }
    };
    wait(cx, true);
    assert!(
        cx.debug_bounds("sidebar-worktree-behind-origin-1-feat-x")
            .is_some()
    );

    // Compact: in the worktree's "⋮" menu.
    click(cx, "sidebar-compact-toggle");
    click(cx, "sidebar-worktree-menu-1-feat-x");
    click(cx, "sidebar-worktree-menu-1-feat-x-pull");
    wait(cx, false);
    assert_eq!(
        std::fs::read_to_string(feature.join("a.txt")).unwrap(),
        "two\n"
    );
}

#[gpui::test]
fn the_repo_heading_shows_its_checkout_against_origin_and_pulls_it(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    let remote = TempDir::new();
    repo_with_commit(&dir.0);
    run_git(&dir.0, &["branch", "-M", "main"]);
    let origin = remote.0.join("origin.git");
    run_git(&remote.0, &["init", "-q", "--bare", "origin.git"]);
    run_git(
        &dir.0,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    run_git(&dir.0, &["push", "-q", "origin", "main"]);
    let identity = ["-c", "user.name=plex", "-c", "user.email=plex@test"];
    let commit = |dir: &Path, file: &str, text: &str| {
        std::fs::write(dir.join(file), text).unwrap();
        run_git(dir, &["add", file]);
        run_git(
            dir,
            &[&identity[..], &["commit", "-q", "-m", text]].concat(),
        );
    };
    // Origin's main moves on from another clone.
    let other = remote.0.join("other");
    run_git(&remote.0, &["clone", "-q", "origin.git", "other"]);
    let move_origin = |text: &str| {
        commit(&other, "o.txt", text);
        run_git(&other, &["push", "-q", "origin", "HEAD:main"]);
    };
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    let head = dir.0.canonicalize().unwrap();
    // Looks again (fetching with `fetch`) until its status is `want`.
    let look =
        |cx: &mut VisualTestContext, fetch: bool, want: (&str, Option<(usize, usize)>, bool)| {
            ws.update(cx, |ws, cx| ws.refresh_heads(fetch, cx));
            wait_until(cx, "the repo's head", |cx| {
                cx.read(|cx| {
                    counts.read(cx).head(&head).is_some_and(|sync| {
                        sync.branch.as_deref() == Some(want.0)
                            && sync.ahead_behind == want.1
                            && sync.dirty == want.2
                    })
                })
            });
        };

    look(cx, true, ("main", Some((0, 0)), false));
    assert!(cx.debug_bounds("sidebar-repo-head-1-0-branch").is_some());
    let default = cx.read(|cx| counts.read(cx).head(&head).unwrap().default.clone());
    assert_eq!(default.as_deref(), Some("main"));

    // A local commit not pushed, then origin's new ones too: diverged.
    commit(&dir.0, "local.txt", "local");
    look(cx, false, ("main", Some((1, 0)), false));
    assert!(cx.debug_bounds("sidebar-repo-head-1-0-ahead").is_some());
    move_origin("remote");
    look(cx, true, ("main", Some((1, 1)), false));
    assert!(cx.debug_bounds("sidebar-repo-head-1-0-behind").is_some());
    // Only there: not also on the repo folder's own row (never drawn, so never in bounds),
    // once counted as behind as other worktrees are (e.g. when the repo's worktrees reload).
    counts.update(cx, |counts, cx| counts.refresh(&head, None, cx));
    wait_until(cx, "main counted behind", |cx| {
        cx.read(|cx| counts.read(cx).behind(&head).is_some())
    });
    assert!(
        cx.debug_bounds("sidebar-worktree-behind-origin-1-main")
            .is_none()
    );

    // Uncommitted changes.
    std::fs::write(dir.0.join("a.txt"), "changed\n").unwrap();
    look(cx, false, ("main", Some((1, 1)), true));
    assert!(cx.debug_bounds("sidebar-repo-head-1-0-dirty").is_some());

    // Another branch checked out in the repo's folder.
    run_git(&dir.0, &["checkout", "-q", "--", "a.txt"]);
    run_git(&dir.0, &["checkout", "-q", "-b", "side"]);
    // Not on origin yet: no ahead / behind.
    look(cx, false, ("side", None, false));
    run_git(&dir.0, &["push", "-q", "origin", "side"]);
    look(cx, true, ("side", Some((0, 0)), false));

    // Back on main, only behind: Pull fast-forwards it.
    run_git(&dir.0, &["checkout", "-q", "main"]);
    run_git(&dir.0, &["reset", "-q", "--hard", "origin/main"]);
    move_origin("remote again");
    look(cx, true, ("main", Some((0, 1)), false));
    click(cx, "sidebar-repo-head-1-0-pull");
    wait_until(cx, "main pulled", |cx| {
        cx.read(|cx| counts.read(cx).head(&head).unwrap().ahead_behind == Some((0, 0)))
    });
    assert_eq!(
        std::fs::read_to_string(dir.0.join("o.txt")).unwrap(),
        "remote again"
    );
}

/// Lets background work (real processes) run until `done`; fails after 10 s.
fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn run_git(dir: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
}

// The git dir watcher runs on a real OS thread: poll in real time, advancing the fake clock
// past its debounce.
fn wait_for_worktrees(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&[plex::git::Worktree]) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().advance_clock(Duration::from_millis(200));
        cx.run_until_parked();
        if cx.read(|cx| done(ws.read(cx).repos()[0].worktrees())) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[gpui::test]
fn sidebar_follows_worktrees_changed_outside(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    open_workspace(&workspaces, &dir.0, cx);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    assert_eq!(cx.read(|cx| ws.read(cx).repos()[0].worktrees().len()), 1);

    // Added by e.g. an agent, without switching workspaces or opening a menu.
    let feature = plex::git::add_worktree(&dir.0, "feat-x").unwrap();
    wait_for_worktrees(&ws, cx, "the added worktree", |worktrees| {
        worktrees.iter().any(|w| w.path == feature)
    });
    assert!(cx.debug_bounds("sidebar-worktree-1-feat-x").is_some());

    // A branch switched inside it shows up too.
    run_git(&feature, &["switch", "-q", "-c", "feat-y"]);
    wait_for_worktrees(&ws, cx, "the switched branch", |worktrees| {
        worktrees
            .iter()
            .any(|w| w.path == feature && w.branch.as_deref() == Some("feat-y"))
    });

    run_git(
        &dir.0,
        &["worktree", "remove", "--force", feature.to_str().unwrap()],
    );
    wait_for_worktrees(&ws, cx, "the removed worktree", |worktrees| {
        worktrees.len() == 1
    });
}

#[gpui::test]
fn sidebar_adds_worktree(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    open_workspace(&workspaces, &dir.0, cx);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    // Outside a repo there's no row to add one.
    let plain = TempDir::new();
    open_workspace(&workspaces, &plain.0, cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("sidebar-open-2").is_some());
    assert!(cx.debug_bounds("sidebar-new-worktree-2").is_none());

    click(cx, "sidebar-new-worktree-1");
    assert!(cx.read(|cx| ws.read(cx).new_worktree_open()));
    assert!(cx.debug_bounds("new-worktree-input").is_some());
    // A branch that's already checked out fails; the error goes to the status bar and the box
    // stays, to fix the name.
    let main_branch = cx.read(|cx| ws.read(cx).repos()[0].own_worktree().unwrap().name());
    cx.simulate_input(&main_branch);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let errors = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Error));
    assert_eq!(errors, 1);
    assert!(cx.read(|cx| ws.read(cx).new_worktree_open()));

    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("agent-two");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).new_worktree_open()));
    let created = dir.0.join(".claude/worktrees/agent-two");
    assert!(created.exists());
    // Listed with its own "Open:" row.
    assert!(cx.debug_bounds("sidebar-worktree-1-agent-two").is_some());
    click(cx, "sidebar-open-1-agent-two-terminal");
    let dir_of_last = cx.read(|cx| ws.read(cx).panels().last().unwrap().dir.clone());
    assert_eq!(dir_of_last, created);
}

#[gpui::test]
fn sidebar_removes_worktree_after_confirm(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let feat = plex::git::add_worktree(&dir.0, "feat").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    click(cx, "sidebar-open-1-feat-terminal");
    let panels = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).panels().len());
    assert_eq!(panels(cx), 2);

    // The workspace's own (main) worktree can't be removed.
    let main_branch = cx.read(|cx| ws.read(cx).repos()[0].own_worktree().unwrap().name());
    let main_trash = format!("sidebar-remove-worktree-1-{main_branch}");
    assert!(
        cx.debug_bounds(Box::leak(main_trash.into_boxed_str()))
            .is_none()
    );

    // From another workspace: switches to it and asks.
    click(cx, "workspace-tab-0");
    click(cx, "sidebar-remove-worktree-1-feat");
    assert_eq!(active(&workspaces, cx), 1);
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));
    assert!(cx.debug_bounds("remove-worktree-confirm").is_some());

    // The commands to do it by hand, as the app would run them; hidden until asked for.
    assert!(!cx.read(|cx| ws.read(cx).removal_commands_shown()));
    click(cx, "remove-worktree-show-commands");
    assert!(cx.read(|cx| ws.read(cx).removal_commands_shown()));
    click(cx, "remove-worktree-copy-0");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    let expected = format!(
        "git -C {} worktree remove --force {}",
        dir.0.display(),
        feat.display()
    );
    assert_eq!(copied.as_deref(), Some(expected.as_str()));
    click(cx, "remove-worktree-copy-1");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    let expected = format!("git -C {} branch -D feat", dir.0.display());
    assert_eq!(copied.as_deref(), Some(expected.as_str()));

    // Cancel, or a click outside, keeps it.
    click(cx, "remove-worktree-cancel");
    assert!(!cx.read(|cx| ws.read(cx).removal_shown()));
    click(cx, "sidebar-remove-worktree-1-feat");
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::none());
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).removal_shown()));
    assert!(feat.exists());
    assert_eq!(panels(cx), 2);

    click(cx, "sidebar-remove-worktree-1-feat");
    // Not before it's known what would be lost.
    cx.run_until_parked();
    click(cx, "remove-worktree-remove-branch");
    assert!(!feat.exists());
    assert_eq!(cx.read(|cx| ws.read(cx).repos()[0].worktrees().len()), 1);
    // The terminal in it was closed.
    assert_eq!(panels(cx), 1);
}

// A repo with one commit (identity passed inline, so the user's git config doesn't matter).
fn repo_with_commit(dir: &Path) {
    git_init(dir);
    std::fs::write(dir.join("a.txt"), "one\n").unwrap();
    for args in [&["add", "a.txt"][..], &["commit", "-q", "-m", "init"]] {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=plex", "-c", "user.email=plex@test"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?} failed: {output:?}");
    }
}

fn hover_dynamic(cx: &mut VisualTestContext, selector: String) {
    let selector: &'static str = Box::leak(selector.into_boxed_str());
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
}

#[gpui::test]
fn settings_and_notes_are_listed_with_the_workspace_agent(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    // Both open in the repo's folder, yet are listed at the workspace level.
    let (settings, notes) = ws.update_in(cx, |ws, window, cx| {
        ws.open_settings(window, cx);
        let settings = ws.panels().last().unwrap().id;
        (settings, ws.open_notes(window, cx))
    });
    cx.run_until_parked();
    let groups = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert_eq!(groups.loose, [settings, notes]);
    let in_repo = groups.repos[0]
        .worktrees
        .iter()
        .flat_map(|group| &group.panels);
    assert!(in_repo.copied().all(|id| id != settings && id != notes));
}

#[gpui::test]
fn worktree_panel_header_names_its_repo_in_its_color(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let feat = plex::git::add_worktree(&dir.0, "feat").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    click_dynamic(cx, "sidebar-open-1-feat-terminal".into());
    let ids = panel_ids(&ws, cx);
    let (root_panel, feat_panel) = (ids[0], ids[1]);

    // "repo · branch" after the title, drawn in the worktree's color; the repo's own
    // worktree's panel keeps its folder name, uncolored.
    let repo = plex::paths::folder_name(&dir.0);
    let (heading, color, root_heading, root_color) = cx.read(|cx| {
        let ws = ws.read(cx);
        let (panel, root) = (ws.panel(feat_panel).unwrap(), ws.panel(root_panel).unwrap());
        (
            ws.heading(panel),
            ws.worktree_color(&panel.dir, cx),
            ws.heading(root),
            ws.worktree_color(&root.dir, cx),
        )
    });
    assert!(heading.ends_with(&format!(" · {repo} · feat")), "{heading}");
    assert_eq!(
        color,
        Some(cx.read(|cx| ws.read(cx).color_of_worktree(&feat, cx)))
    );
    assert!(
        root_heading.ends_with(&format!(" · {repo}")),
        "{root_heading}"
    );
    assert_eq!(root_color, None);
    for selector in [
        format!("panel-place-{feat_panel}"),
        format!("panel-worktree-stripe-{feat_panel}"),
    ] {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        assert!(
            cx.debug_bounds(selector).is_some(),
            "{selector} not rendered"
        );
    }
}

#[gpui::test]
fn sidebar_groups_panels_by_worktree(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let agent = plex::git::add_worktree(&dir.0, "worktree-agent-afca433bed299c078").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);

    // A terminal in the agent's worktree, from its "Open:" row.
    click_dynamic(
        cx,
        "sidebar-open-1-worktree-agent-afca433bed299c078-terminal".into(),
    );
    let ids = panel_ids(&ws, cx);
    let (root_panel, agent_panel) = (ids[0], ids[1]);

    let heading = "sidebar-worktree-1-worktree-agent-afca433bed299c078".to_string();
    let top = |cx: &mut VisualTestContext, selector: String| {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        cx.debug_bounds(selector).unwrap().top()
    };
    // The workspace's own panels first, then the worktree's name, then its panels.
    let root_row = top(cx, format!("sidebar-panel-1-{root_panel}"));
    let heading_top = top(cx, heading.clone());
    let agent_row = top(cx, format!("sidebar-panel-1-{agent_panel}"));
    assert!(root_row < heading_top && heading_top < agent_row);

    // The agent's worktree has a color, shown on its heading, sidebar row and panel header;
    // the workspace's own worktree has none.
    let color = |id, cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let dir = ws.read(cx).panel(id).unwrap().dir.clone();
            ws.read(cx).worktree_color(&dir, cx)
        })
    };
    let agent_color = color(agent_panel, cx).expect("agent worktree has a color");
    let theme = cx.read(plex::theme::Theme::get);
    assert_eq!(agent_color, theme.worktree_color(&agent));
    assert_eq!(color(root_panel, cx), None);
    for selector in [
        "sidebar-worktree-icon-1-worktree-agent-afca433bed299c078".to_string(),
        format!("sidebar-panel-stripe-1-{agent_panel}"),
        format!("panel-worktree-stripe-{agent_panel}"),
    ] {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        assert!(
            cx.debug_bounds(selector).is_some(),
            "{selector} not rendered"
        );
    }
    // The agent's long branch is shortened, with the full name and folder on hover; the
    // panel header shows the same short name after its repo's.
    let label = cx.read(|cx| {
        let dir = ws.read(cx).panel(agent_panel).unwrap().dir.clone();
        ws.read(cx).worktree_label(&dir)
    });
    let repo = plex::paths::folder_name(&dir.0);
    assert_eq!(label, Some(format!("{repo} · agent-afca433b…")));
    hover_dynamic(cx, heading);
    let tooltip = format!(
        "tooltip-worktree-agent-afca433bed299c078\n{}",
        agent.display()
    );
    assert!(
        cx.debug_bounds(Box::leak(tooltip.into_boxed_str()))
            .is_some(),
        "no full-name tooltip"
    );
}

#[gpui::test]
fn agent_worktree_shows_its_task(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    // Where and how Claude Code puts a subagent's worktree.
    let output = Command::new("git")
        .arg("-C")
        .arg(&dir.0)
        .args(["worktree", "add", "-q", "-b", "worktree-agent-ab12"])
        .arg(".claude/worktrees/agent-ab12")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git worktree add failed: {output:?}"
    );
    let agent = dir
        .0
        .join(".claude/worktrees/agent-ab12")
        .canonicalize()
        .unwrap();
    // Claude Code's files for that subagent, in a session of some project.
    let projects = TempDir::new();
    let subagents = projects.0.join("-repo/session/subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    let transcript = serde_json::json!({"message": {"content": "Give each worktree a color."}});
    std::fs::write(
        subagents.join("agent-ab12.jsonl"),
        format!("{transcript}\n"),
    )
    .unwrap();
    // First a meta file in a format Plex doesn't know.
    let meta_file = subagents.join("agent-ab12.meta.json");
    let meta = serde_json::json!({"worktreePath": agent, "summary": "Color per worktree"});
    std::fs::write(&meta_file, meta.to_string()).unwrap();

    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    ws.update(cx, |ws, cx| ws.set_claude_projects(projects.0.clone(), cx));
    // Looked up again a few times before it's reported.
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    // It's warned about in the status bar, once however often the worktrees reload.
    // Only this workspace's: the first one opens the current folder (this repo, maybe with
    // real Claude Code worktrees) and shares the status bar.
    let warnings = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let messages = ws.read(cx).messages().read(cx);
            messages
                .of(Level::Warning)
                .filter(|m| m.workspace.as_ref().map(|(id, _)| *id) == Some(ws.entity_id()))
                .map(|m| m.text.clone())
                .collect::<Vec<_>>()
        })
    };
    let shown = warnings(cx);
    assert_eq!(shown.len(), 1, "{shown:?}");
    assert!(shown[0].contains("description"), "{shown:?}");
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert_eq!(warnings(cx).len(), 1);

    let meta = serde_json::json!({"worktreePath": agent, "description": "Color per worktree"});
    std::fs::write(&meta_file, meta.to_string()).unwrap();
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();

    // The sidebar shows the task as a line under the short name, the prompt's start on hover.
    let task = cx.read(|cx| {
        let worktree = ws.read(cx).repos()[0]
            .worktrees()
            .iter()
            .find(|w| w.path == agent);
        worktree.and_then(|w| w.subagent.clone())
    });
    assert_eq!(task.unwrap().description, "Color per worktree");
    let subtitle = cx
        .debug_bounds("sidebar-worktree-subagent-1-worktree-agent-ab12")
        .expect("task not shown");
    let name_row = cx
        .debug_bounds("sidebar-worktree-icon-1-worktree-agent-ab12")
        .unwrap();
    assert!(
        subtitle.top() >= name_row.bottom(),
        "task not under the name"
    );
    assert!(
        subtitle.size.height < name_row.size.height * 4.,
        "task not on one line"
    );
    hover_dynamic(cx, "sidebar-worktree-1-worktree-agent-ab12".into());
    let tooltip = format!(
        "tooltip-worktree-agent-ab12\n{}\n\nColor per worktree\n\nGive each worktree a color.",
        agent.display()
    );
    assert!(
        cx.debug_bounds(Box::leak(tooltip.into_boxed_str()))
            .is_some(),
        "no tooltip with the task"
    );

    // The palette finds the worktree by its task.
    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("color per");
    let labels: Vec<String> = cx.read(|cx| {
        let palette = workspaces.read(cx).palette().unwrap().read(cx);
        palette.matches().into_iter().map(String::from).collect()
    });
    // Named with its repo.
    let repo = plex::paths::folder_name(&dir.0);
    assert!(
        labels.contains(&format!("{repo} · agent-ab12")),
        "{labels:?}"
    );
}

#[gpui::test]
fn subagent_task_written_after_its_worktree_shows_up(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    repo_with_commit(&dir.0);
    let projects = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    ws.update(cx, |ws, cx| ws.set_claude_projects(projects.0.clone(), cx));
    cx.run_until_parked();

    // Claude Code adds the worktree first and writes the subagent's meta file just after, so
    // the reload the worktree triggers finds no task yet.
    run_git(
        &dir.0,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "worktree-agent-cd34",
            ".claude/worktrees/agent-cd34",
        ],
    );
    let agent = dir
        .0
        .join(".claude/worktrees/agent-cd34")
        .canonicalize()
        .unwrap();
    wait_for_worktrees(&ws, cx, "the agent worktree", |worktrees| {
        worktrees.iter().any(|w| w.path == agent)
    });
    let task = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let worktree = ws.read(cx).repos()[0]
                .worktrees()
                .iter()
                .find(|w| w.path == agent);
            worktree.and_then(|w| w.subagent.clone())
        })
    };
    assert!(task(cx).is_none());

    let subagents = projects.0.join("-repo/session/subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    let meta = serde_json::json!({"worktreePath": agent, "description": "Late task"});
    std::fs::write(subagents.join("agent-cd34.meta.json"), meta.to_string()).unwrap();
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert_eq!(task(cx).unwrap().description, "Late task");
    // It was there in time: no "no task found" in the status bar.
    let infos = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Info));
    assert_eq!(infos, 0);
}

#[gpui::test]
fn sidebar_shows_agent_status_of_hidden_workspace(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let agents = TempDir::new();
    let first = workspace(&workspaces, 0, cx);
    let session = Uuid::new_v4();
    first.update_in(cx, |workspace, window, cx| {
        workspace.set_agents_dir(agents.0.clone());
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Claude", "true", root, window, cx);
        workspace.add_agent(2, session, window, cx);
    });
    cx.run_until_parked();
    // Another workspace is shown; the agent works on in the first.
    let other = TempDir::new();
    open_workspace(&workspaces, &other.0, cx);

    let input = format!(r#"{{"session_id":"{session}","hook_event_name":"PermissionRequest"}}"#);
    agent_hook::handle(&input, &agent_hook::events_file(&agents.0, session)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read(|cx| first.read(cx).agent_status(2)) != Some(Status::NeedsPermission) {
        assert!(Instant::now() < deadline, "status never arrived");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert!(cx.debug_bounds("sidebar-agent-status-0-2").is_some());
}

// What "Add repo…" does once folders are picked (the test platform has no folder picker).
fn add_repo(ws: &Entity<Workspace>, root: &Path, cx: &mut VisualTestContext) {
    let root = root.to_path_buf();
    ws.update(cx, |ws, cx| ws.add_repo(root, cx));
    cx.run_until_parked();
}

fn repo_roots(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
    cx.read(|cx| {
        let repos = ws.read(cx).repos();
        repos.iter().map(|repo| repo.root().to_path_buf()).collect()
    })
}

// What "+" and typing a name does: an empty workspace, shown.
fn new_named_workspace(
    workspaces: &Entity<Workspaces>,
    name: &str,
    cx: &mut VisualTestContext,
) -> Entity<Workspace> {
    click(cx, "new-workspace-button");
    cx.simulate_input(name);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    cx.read(|cx| workspaces.read(cx).active_workspace().clone())
}

#[gpui::test]
fn new_workspace_is_named_and_starts_empty(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    // Asks for a name, not a folder; escape and an empty name add nothing.
    click(cx, "new-workspace-button");
    assert!(cx.debug_bounds("new-workspace-input").is_some());
    cx.simulate_keystrokes("enter escape");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);

    let ws = new_named_workspace(&workspaces, "Payments", cx);
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 2);
    assert_eq!(active(&workspaces, cx), 1);
    assert_eq!(cx.read(|cx| ws.read(cx).name().to_string()), "Payments");
    assert!(repo_roots(&ws, cx).is_empty());
    assert_eq!(panel_count(&ws, cx), 0);
    // A terminal can still be opened, in the home folder.
    click(cx, "sidebar-open-1-loose-terminal");
    let dir = cx.read(|cx| ws.read(cx).panels()[0].dir.clone());
    assert_eq!(dir, PathBuf::from(std::env::var_os("HOME").unwrap()));

    // Saved and restored with its name and without repos.
    let state = cx.read(|cx| workspaces.read(cx).snapshot(cx));
    assert_eq!(state.workspaces[1].name, "Payments");
    assert!(state.workspaces[1].repos.is_empty());
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored = cx.new_window_entity(|window, cx| {
        Workspace::restore(&state.workspaces[1], messages, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| restored.read(cx).name().to_string()),
        "Payments"
    );
}

#[gpui::test]
fn workspace_groups_several_repos(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    // Repos kept in a common folder, which is itself added first.
    let projects = TempDir::new();
    let api = projects.0.join("api");
    let web = projects.0.join("web");
    for repo in [&api, &web] {
        std::fs::create_dir_all(repo).unwrap();
        repo_with_commit(repo);
    }
    let feature = plex::git::add_worktree(&api, "feat-x").unwrap();
    let ws = new_named_workspace(&workspaces, "Checkout", cx);
    add_repo(&ws, &projects.0, cx);
    add_repo(&ws, &api, cx);
    add_repo(&ws, &web, cx);
    assert_eq!(
        repo_roots(&ws, cx),
        [projects.0.clone(), api.clone(), web.clone()]
    );
    // A git repo's heading has the git folder icon; the plain folder a folder.
    assert!(cx.debug_bounds("sidebar-repo-icon-1-0-folder").is_some());
    assert!(cx.debug_bounds("sidebar-repo-icon-1-1-git").is_some());
    assert!(cx.debug_bounds("sidebar-repo-icon-1-2-git").is_some());
    // Each repo is headed by its name, with its worktrees, "Open:" and "New worktree…" rows.
    for selector in [
        "sidebar-repo-1-0",
        "sidebar-repo-1-1",
        "sidebar-repo-1-2",
        "sidebar-open-1",
        "sidebar-worktree-1r1-feat-x",
        "sidebar-open-1r1",
        "sidebar-new-worktree-1r1",
        "sidebar-open-1r2",
        "sidebar-add-repo-1",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    let top = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector).unwrap().top()
    };
    assert!(top(cx, "sidebar-repo-1-1") < top(cx, "sidebar-open-1r1-feat-x"));
    assert!(top(cx, "sidebar-open-1r1-feat-x") < top(cx, "sidebar-repo-1-2"));

    // A folder already in the workspace isn't added twice, also as a worktree of a repo.
    add_repo(&ws, &web, cx);
    add_repo(&ws, &feature, cx);
    assert_eq!(repo_roots(&ws, cx).len(), 3);
    let infos = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Info));
    assert_eq!(infos, 2);

    // A repo's row opens panels there, listed under it and named after it (the innermost
    // repo, not the folder around it).
    click(cx, "sidebar-open-1r2-terminal");
    let id = *panel_ids(&ws, cx).last().unwrap();
    let place = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(id).unwrap();
        assert_eq!(panel.dir, web);
        ws.place(&panel.dir)
    });
    assert_eq!(place, "web");
    let row = cx
        .debug_bounds(Box::leak(format!("sidebar-panel-1-{id}").into_boxed_str()))
        .unwrap()
        .top();
    assert!(top(cx, "sidebar-repo-1-2") < row && row < top(cx, "sidebar-open-1r2"));
    // New panels follow the focused one into its repo.
    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    let dir = cx.read(|cx| ws.read(cx).panels().last().unwrap().dir.clone());
    assert_eq!(dir, web);

    // Saved and restored with its repos.
    let state = cx.read(|cx| workspaces.read(cx).snapshot(cx));
    assert_eq!(state.workspaces[1].repos.len(), 3);
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored = cx.new_window_entity(|window, cx| {
        Workspace::restore(&state.workspaces[1], messages, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(repo_roots(&restored, cx), repo_roots(&ws, cx));
    assert_eq!(panel_count(&restored, cx), 2);
}

#[gpui::test]
fn removes_repo_from_workspace_after_confirm(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let api = TempDir::new();
    repo_with_commit(&api.0);
    let web = TempDir::new();
    let ws = new_named_workspace(&workspaces, "Both", cx);
    add_repo(&ws, &api.0, cx);
    add_repo(&ws, &web.0, cx);
    click(cx, "sidebar-open-1-terminal");
    click(cx, "sidebar-open-1r1-terminal");
    assert_eq!(panel_count(&ws, cx), 2);

    // Asks first; cancelling keeps it.
    click(cx, "sidebar-remove-repo-1-1");
    let (message, _) = cx.pending_prompt().expect("removing asks first");
    assert!(message.contains("from the workspace"), "{message}");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(repo_roots(&ws, cx).len(), 2);

    click(cx, "sidebar-remove-repo-1-1");
    cx.simulate_prompt_answer("Remove");
    cx.run_until_parked();
    assert_eq!(repo_roots(&ws, cx), std::slice::from_ref(&api.0));
    // Its panel was closed, the other repo's stays; the folder itself is left alone.
    assert_eq!(panel_count(&ws, cx), 1);
    let dir = cx.read(|cx| ws.read(cx).panels()[0].dir.clone());
    assert_eq!(dir, api.0);
    assert!(web.0.exists());

    // The last one can go too, leaving the workspace empty.
    click(cx, "sidebar-remove-repo-1-0");
    cx.simulate_prompt_answer("Remove");
    cx.run_until_parked();
    assert!(repo_roots(&ws, cx).is_empty());
    assert_eq!(panel_count(&ws, cx), 0);
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 2);
}

fn is_hidden(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| workspace.read(cx).is_hidden(id))
}

#[gpui::test]
fn hides_panel_and_shows_it_from_sidebar(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    open_workspace(&workspaces, &dir.0, cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let ws = workspace(&workspaces, 1, cx);
    let ids = panel_ids(&ws, cx);
    assert_eq!(ids.len(), 2);
    let terminal = cx.read(|cx| ws.read(cx).panel(ids[1]).unwrap().view.entity_id());

    // Out of the layout, but still open (same view, so its shell keeps running).
    click_dynamic(cx, format!("panel-hide-{}", ids[1]));
    assert_eq!(panel_ids(&ws, cx), [ids[0]]);
    assert_eq!(panel_count(&ws, cx), 2);
    assert!(is_hidden(&ws, ids[1], cx));
    assert_eq!(
        cx.read(|cx| ws.read(cx).panel(ids[1]).unwrap().view.entity_id()),
        terminal
    );
    // Focus moves to the panel still shown.
    assert!(panel_focused(&ws, ids[0], cx));
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(ids[0]));
    // The sidebar still lists it, marked hidden.
    let hidden_mark = format!("sidebar-panel-hidden-1-{}", ids[1]);
    assert!(
        cx.debug_bounds(Box::leak(hidden_mark.into_boxed_str()))
            .is_some()
    );

    // Clicking it in the sidebar shows and focuses it again.
    click_dynamic(cx, format!("sidebar-panel-1-{}", ids[1]));
    assert_eq!(panel_ids(&ws, cx), ids);
    assert!(!is_hidden(&ws, ids[1], cx));
    assert!(panel_focused(&ws, ids[1], cx));

    // ⇧⌘H hides the focused panel; hiding the last shown one leaves an empty layout, and a new
    // panel still opens.
    cx.simulate_keystrokes("cmd-shift-h");
    cx.run_until_parked();
    assert!(is_hidden(&ws, ids[1], cx));
    cx.simulate_keystrokes("cmd-shift-h");
    cx.run_until_parked();
    assert!(is_hidden(&ws, ids[0], cx));
    assert!(cx.read(|cx| ws.read(cx).layout().is_none()));
    assert_eq!(panel_count(&ws, cx), 2);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(panel_ids(&ws, cx).len(), 1);
    assert_eq!(panel_count(&ws, cx), 3);
}

#[gpui::test]
fn restores_hidden_panels(cx: &mut TestAppContext) {
    let saved = {
        let (workspaces, cx) = open_workspaces(cx);
        cx.dispatch_action(NewTerminal);
        cx.run_until_parked();
        let ws = workspace(&workspaces, 0, cx);
        let ids = panel_ids(&ws, cx);
        ws.update_in(cx, |ws, window, cx| ws.hide_panel(ids[0], window, cx));
        cx.run_until_parked();
        cx.read(|cx| workspaces.read(cx).snapshot(cx))
    };
    let panels = &saved.workspaces[0].panels;
    assert_eq!(
        panels.iter().map(|panel| panel.hidden).collect::<Vec<_>>(),
        [true, false]
    );
    // Through the file format too.
    let saved: AppState = serde_json::from_str(&serde_json::to_string(&saved).unwrap()).unwrap();

    let (restored, cx) = cx.add_window_view(|window, cx| {
        Workspaces::restore(
            Workspace::with_shell,
            &saved,
            Vec::new(),
            working_dir(),
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let ws = workspace(&restored, 0, cx);
    assert_eq!(panel_count(&ws, cx), 2);
    let shown = panel_ids(&ws, cx);
    assert_eq!(shown.len(), 1);
    let hidden = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panels().iter().find(|panel| ws.is_hidden(panel.id));
        panel.map(|panel| panel.title.to_string())
    });
    assert_eq!(hidden.as_deref(), Some("Terminal 1"));
    assert!(panel_focused(&ws, shown[0], cx));
    let state = cx.read(|cx| restored.read(cx).snapshot(cx));
    let hidden_flags: Vec<_> = state.workspaces[0]
        .panels
        .iter()
        .map(|panel| panel.hidden)
        .collect();
    assert_eq!(hidden_flags, [true, false]);
    assert_eq!(shapes(&state), shapes(&saved));
}

#[gpui::test]
fn reusing_a_hidden_panel_shows_it(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let dir = TempDir::new();
    std::fs::write(dir.0.join("a.txt"), "a\n").unwrap();
    std::fs::write(dir.0.join("b.txt"), "b\n").unwrap();
    open_workspace(&workspaces, &dir.0, cx);
    let ws = workspace(&workspaces, 1, cx);
    let last = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let hide = |id, cx: &mut VisualTestContext| {
        ws.update_in(cx, |ws, window, cx| ws.hide_panel(id, window, cx));
        assert!(is_hidden(&ws, id, cx));
    };

    // Settings: opening it again shows the hidden one instead of focusing it off screen.
    ws.update_in(cx, |ws, window, cx| ws.open_settings(window, cx));
    let settings = last(cx);
    hide(settings, cx);
    ws.update_in(cx, |ws, window, cx| ws.open_settings(window, cx));
    assert!(!is_hidden(&ws, settings, cx));
    assert!(panel_focused(&ws, settings, cx));

    // File preview: opening another file reuses (and shows) the hidden preview.
    let a = dir.0.join("a.txt");
    ws.update_in(cx, |ws, window, cx| ws.open_file(a, None, window, cx));
    let preview = last(cx);
    hide(preview, cx);
    let b = dir.0.join("b.txt");
    ws.update_in(cx, |ws, window, cx| ws.open_file(b, None, window, cx));
    assert!(!is_hidden(&ws, preview, cx));
    assert!(panel_focused(&ws, preview, cx));

    // File finder (⌘O) also goes through the preview.
    hide(preview, cx);
    cx.dispatch_action(plex::workspace::FindFile);
    cx.run_until_parked();
    assert!(!is_hidden(&ws, preview, cx));
    assert_eq!(last(cx), preview);
}

// A stand-in for Claude Code in `dir`: records its folder, whether it was told to load added
// folders' CLAUDE.md files, its args and last its status file in `<dir>/started`, then waits. Returns the program to
// start and that file.
fn claude_stand_in(dir: &Path) -> (String, PathBuf) {
    let started = dir.join("started");
    let program = dir.join("claude-stand-in");
    // Written aside, then moved: printf can write it in pieces.
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD\" \
        \"$@\" \"$PLEX_EVENTS\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30\n",
        started.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    (program.to_str().unwrap().to_string(), started)
}

// Lines the stand-in wrote once it started (see `claude_stand_in`); the file is removed, so the
// next start can be waited for too.
fn claude_started(started: &Path, cx: &mut VisualTestContext) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(started).is_ok_and(|text| text.ends_with('\n')) {
        assert!(Instant::now() < deadline, "claude not started");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let text = std::fs::read_to_string(started).unwrap();
    std::fs::remove_file(started).unwrap();
    text.lines().map(String::from).collect()
}

#[gpui::test]
fn workspace_claude_runs_in_its_own_folder_with_the_repos_added(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let tmp = TempDir::new();
    let (a, b) = (tmp.0.join("todo/a"), tmp.0.join("lib/b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (program, started) = claude_stand_in(&tmp.0);
    let ws = new_named_workspace(&workspaces, "Todo", cx);
    ws.update(cx, |ws, _| {
        ws.set_workspaces_dir(tmp.0.join("workspaces"));
        ws.set_claude_program(program);
        ws.set_agents_dir(tmp.0.join("agents"));
    });
    add_repo(&ws, &a, cx);
    add_repo(&ws, &b, cx);
    let claude_dir = cx.read(|cx| ws.read(cx).claude_dir()).unwrap();
    assert!(claude_dir.starts_with(tmp.0.join("workspaces")));
    // Always listed by the sidebar's workspace group, above the repos.

    click(cx, "sidebar-workspace-agent-1");
    let lines = claude_started(&started, cx);
    let first = lines.clone();
    // In a folder of its own, made for it, with every repo added and their CLAUDE.md loaded.
    assert_eq!(lines[0], claude_dir.to_str().unwrap());
    assert_eq!(lines[1], "1");
    let add_dirs: Vec<&String> = lines
        .iter()
        .filter(|l| l.starts_with("--add-dir"))
        .collect();
    assert_eq!(
        add_dirs,
        [
            &format!("--add-dir={}", a.display()),
            &format!("--add-dir={}", b.display())
        ]
    );
    let prompt = lines
        .iter()
        .position(|l| l == "--append-system-prompt")
        .unwrap();
    assert!(lines[prompt + 1].contains("absolute path"), "{lines:?}");
    let claude_md = std::fs::read_to_string(claude_dir.join("CLAUDE.md")).unwrap();
    assert!(claude_md.starts_with("# Workspace \"Todo\""), "{claude_md}");
    assert!(
        claude_md.contains(&format!("- a: {}\n", a.display())),
        "{claude_md}"
    );
    assert!(
        claude_md.contains(&format!("- b: {}\n", b.display())),
        "{claude_md}"
    );
    // Listed in the workspace group; new panels next to it open in the first repo, not there.
    let id = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    assert_eq!(cx.read(|cx| ws.read(cx).sidebar_groups().loose), [id]);
    // In a tab of its own.
    let tab = cx.read(|cx| ws.read(cx).tab_of(id)).unwrap();
    let tab_name = cx.read(|cx| ws.read(cx).tabs()[tab].name.clone());
    assert_eq!(tab_name, "Workspace Agent");
    cx.dispatch_action(NewTerminal);
    let dir = cx.read(|cx| ws.read(cx).panels().last().unwrap().dir.clone());
    assert_eq!(dir, a);

    // Claude in a repo isn't the workspace Claude: none of that.
    let a_dir = a.clone();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_new_panel(plex::panel::PanelType::Claude, a_dir, window, cx)
    });
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], a.to_str().unwrap());
    assert_eq!(lines[1], "");
    assert!(!lines.iter().any(|l| l.starts_with("--add-dir")));

    // Saved with its id and the workspace Claude in its folder; restored, it's the same folder.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(state.id.is_some());
    let saved_there = state.panels.iter().any(|panel| {
        matches!(&panel.kind, PanelKind::Claude { dir: Some(dir), .. } if *dir == claude_dir)
    });
    assert!(saved_there, "{:?}", state.panels);
    // Without its panels: the restored workspace would start the real Claude.
    let state = WorkspaceState {
        panels: Vec::new(),
        layout: None,
        ..state
    };
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored = cx.new_window_entity(|window, cx| {
        let mut restored = Workspace::restore(&state, messages, window, cx);
        restored.set_workspaces_dir(tmp.0.join("workspaces"));
        restored
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| restored.read(cx).claude_dir()),
        Some(claude_dir.clone())
    );

    // Titled as the workspace agent; ⌘W only hides it.
    let agent = cx.read(|cx| ws.read(cx).workspace_agent()).unwrap();
    let title = cx.read(|cx| ws.read(cx).panel(agent).unwrap().title.clone());
    assert_eq!(title.as_ref(), "Workspace Agent");
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(agent, window, cx));
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert!(is_hidden(&ws, agent, cx));
    assert_eq!(cx.read(|cx| ws.read(cx).workspace_agent()), Some(agent));

    // When its Claude quits, its panel goes (no shell left); the sidebar row starts it again.
    let events = PathBuf::from(first.last().unwrap());
    let input = format!(
        r#"{{"session_id":"{}","hook_event_name":"SessionEnd","reason":"prompt_input_exit"}}"#,
        Uuid::new_v4()
    );
    agent_hook::handle(&input, &events).unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read(|cx| ws.read(cx).panel(agent).is_some()) {
        assert!(Instant::now() < deadline, "quit not noticed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert_eq!(cx.read(|cx| ws.read(cx).workspace_agent()), None);
    click(cx, "sidebar-workspace-agent-1");
    assert_eq!(
        claude_started(&started, cx)[0],
        claude_dir.to_str().unwrap()
    );
    let agent = cx.read(|cx| ws.read(cx).workspace_agent()).unwrap();

    // "Close and stop agent" in its "⋮" menu stops it without asking; its row starts it again.
    click(cx, format!("panel-menu-button-{agent}").leak());
    click(cx, "panel-menu-close-agent");
    assert!(!cx.has_pending_prompt());
    assert!(cx.read(|cx| ws.read(cx).panel(agent).is_none()));
    assert_eq!(cx.read(|cx| ws.read(cx).workspace_agent()), None);
}

#[gpui::test]
fn sidebar_row_of_a_panel_in_another_tab_switches_to_it(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_workspaces(cx);
    let first = workspace(&workspaces, 0, cx);
    cx.dispatch_action(plex::workspace::NewTab);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| first.read(cx).active_tab()), 1);
    // Listed, but not hidden: it's in the other tab.
    assert!(cx.debug_bounds("sidebar-panel-0-1").is_some());
    assert!(!cx.read(|cx| first.read(cx).is_hidden(1)));

    click(cx, "sidebar-panel-0-1");
    assert_eq!(cx.read(|cx| first.read(cx).active_tab()), 0);
    assert!(panel_focused(&first, 1, cx));
}
