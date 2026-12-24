use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use gpui::{
    Bounds, Entity, Modifiers, MouseButton, Pixels, Point, TestAppContext, VisualTestContext,
    point, px,
};
use plex::Workspace;
use plex::agent_hook::{self, Status};
use plex::layout::{Axis, Layout};
use plex::state::PanelKind;
use plex::status::Level;
use plex::terminal::Terminal;
use plex::terminal_view::TerminalView;
use plex::workspace::{ClosePanel, NewTerminal};
use plex::{github, jira};
use uuid::Uuid;

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, cx)
}

// Layout shape without split ids/ratios, e.g. "H(1,V(2,3))".
fn shape(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    fn walk(layout: &Layout) -> String {
        match layout {
            Layout::Panel(id) => id.to_string(),
            Layout::Split {
                axis,
                first,
                second,
                ..
            } => {
                let axis = if *axis == Axis::Horizontal { "H" } else { "V" };
                format!("{axis}({},{})", walk(first), walk(second))
            }
        }
    }
    cx.read(|cx| workspace.read(cx).layout().map(walk).unwrap_or_default())
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = bounds(cx, selector).center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>) {
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    // First small move crosses gpui's drag threshold and starts the drag.
    cx.simulate_mouse_move(
        from + point(px(5.), px(5.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn starts_with_one_terminal_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);

    assert_eq!(shape(&workspace, cx), "1");
    assert!(cx.debug_bounds("workspace-title").is_some());
    assert!(cx.debug_bounds("panel-1").is_some());
    assert!(cx.debug_bounds("terminal").is_some());
    let title = cx.read(|cx| workspace.read(cx).panel(1).unwrap().title.clone());
    assert_eq!(title, "Terminal 1");
}

#[gpui::test]
fn new_terminal_splits_focused_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "H(1,2)");
    assert!(bounds(cx, "panel-2").origin.x > bounds(cx, "panel-1").origin.x);

    // The new panel has focus, so the next one splits panel 2, not panel 1.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "H(1,H(2,4))");
}

#[gpui::test]
fn closing_panels(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();

    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panel(2).unwrap().view.clone();
        view.downcast::<TerminalView>()
            .unwrap()
            .read(cx)
            .terminal()
            .downgrade()
    });

    // cmd-w closes the focused (newest) panel.
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "1");
    // Closed panel must release its terminal, which shuts down the shell.
    assert!(
        terminal.upgrade().is_none(),
        "terminal leaked after closing panel"
    );

    let close = bounds(cx, "panel-close-1").center();
    cx.simulate_click(close, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "");
    // gpui never clears debug bounds of removed elements, so assert on the empty state instead.
    assert!(cx.debug_bounds("empty-workspace").is_some());
}

#[gpui::test]
fn dragging_header_to_edge_moves_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "H(1,2)");

    let header = bounds(cx, "panel-header-1").center();
    let target = bounds(cx, "panel-2");
    let bottom_edge = point(
        target.origin.x + target.size.width / 2.,
        target.origin.y + target.size.height - px(5.),
    );
    drag(cx, header, bottom_edge);

    assert_eq!(shape(&workspace, cx), "V(2,1)");
    assert!(bounds(cx, "panel-1").origin.y > bounds(cx, "panel-2").origin.y);
}

#[gpui::test]
fn dragging_header_to_center_swaps_panels(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();

    let header = bounds(cx, "panel-header-1").center();
    let center = bounds(cx, "panel-2").center();
    drag(cx, header, center);

    assert_eq!(shape(&workspace, cx), "H(2,1)");
}

#[gpui::test]
fn dragging_divider_resizes_split(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();

    let width_before = bounds(cx, "panel-1").size.width;
    let divider = bounds(cx, "divider-3").center();
    drag(cx, divider, point(divider.x - px(200.), divider.y));

    let width_after = bounds(cx, "panel-1").size.width;
    assert!(
        width_after < width_before - px(150.),
        "panel 1 should shrink: {width_before:?} -> {width_after:?}"
    );
    assert_eq!(shape(&workspace, cx), "H(1,2)");
}

#[gpui::test]
fn keyboard_shortcuts_open_and_close_panels(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);

    cx.simulate_keystrokes("cmd-t");
    assert_eq!(shape(&workspace, cx), "H(1,2)");

    cx.simulate_keystrokes("cmd-w");
    assert_eq!(shape(&workspace, cx), "1");
}

#[gpui::test]
fn new_terminal_shortcut_works_after_closing_all_panels(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);

    cx.simulate_keystrokes("cmd-w");
    assert_eq!(shape(&workspace, cx), "");

    // With no panels there is no focused content; the shortcut must still reach the workspace.
    cx.simulate_keystrokes("cmd-t");
    assert_eq!(shape(&workspace, cx), "2");
}

#[gpui::test]
fn terminal_count_is_limited(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    // Lowered from `MAX_TERMINALS` so the test doesn't start that many shells.
    const MAX: usize = 3;
    workspace.update(cx, |workspace, _| workspace.set_max_terminals(MAX));
    let count = |cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).panels().len());

    for _ in 1..MAX {
        cx.dispatch_action(NewTerminal);
        cx.run_until_parked();
    }
    assert_eq!(count(cx), MAX);
    assert!(errors(&workspace, cx).is_empty());

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(count(cx), MAX);
    assert_eq!(errors(&workspace, cx).len(), 1);

    // Closing one frees a slot again, so no new error.
    cx.dispatch_action(ClosePanel);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(count(cx), MAX);
    assert_eq!(errors(&workspace, cx).len(), 1);
}

#[gpui::test]
fn claude_panels_count_toward_the_terminal_limit(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let dir = std::env::temp_dir().join(format!("plex-agents-{}", Uuid::new_v4()));
    const MAX: usize = 3;
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.set_agents_dir(dir.clone());
        workspace.set_max_terminals(MAX);
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Claude", "sleep 30", root, window, cx);
        workspace.add_agent(2, Uuid::new_v4(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(title_and_kind(&workspace, 2, cx).1, "Claude Code");
    let count = |cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).panels().len());

    for _ in 2..MAX {
        cx.dispatch_action(NewTerminal);
        cx.run_until_parked();
    }
    assert_eq!(count(cx), MAX);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(count(cx), MAX);
    assert_eq!(errors(&workspace, cx).len(), 1);
    let _ = std::fs::remove_dir_all(&dir);
}

#[gpui::test]
fn settings_button_opens_settings(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let kinds = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspace = workspace.read(cx);
            let panels = workspace.panels();
            panels
                .iter()
                .map(|panel| workspace.panel_kind(panel))
                .collect::<Vec<_>>()
        })
    };
    click(cx, "settings-button");
    assert_eq!(kinds(cx), ["Terminal", "Settings"]);
    // Again: no second settings panel.
    click(cx, "settings-button");
    assert_eq!(kinds(cx), ["Terminal", "Settings"]);
}

// Tooltips appear after a hover delay, so hover then advance the clock past it.
fn hover(cx: &mut VisualTestContext, selector: &'static str) {
    let center = bounds(cx, selector).center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
}

#[gpui::test]
fn icon_buttons_have_tooltips(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);

    hover(cx, "settings-button");
    assert!(cx.debug_bounds("tooltip-Settings (⌘,)").is_some());

    hover(cx, "panel-close-1");
    assert!(cx.debug_bounds("tooltip-Close panel (⌘W)").is_some());
}

fn is_focused(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> bool {
    let handle = cx.read(|cx| workspace.read(cx).panel(id).unwrap().focus_handle.clone());
    cx.update(|window, cx| handle.contains_focused(window, cx))
}

#[gpui::test]
fn cmd_number_focuses_panels_in_layout_order(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("cmd-t");
    assert_eq!(shape(&workspace, cx), "H(1,2)");

    cx.simulate_keystrokes("cmd-1");
    assert!(is_focused(&workspace, 1, cx));
    // New panel opens right of the focused one, so it sits between 1 and 2 on screen.
    cx.simulate_keystrokes("cmd-t");
    assert_eq!(shape(&workspace, cx), "H(H(1,4),2)");

    let number = |id, cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).panel_number(id));
    assert_eq!(
        [number(1, cx), number(4, cx), number(2, cx)],
        [Some(1), Some(2), Some(3)]
    );
    assert!(cx.debug_bounds("panel-hint-4").is_some());

    cx.simulate_keystrokes("cmd-3");
    assert!(is_focused(&workspace, 2, cx));
    cx.simulate_keystrokes("cmd-2");
    assert!(is_focused(&workspace, 4, cx));

    // A number without a panel does nothing.
    cx.simulate_keystrokes("cmd-9");
    assert!(is_focused(&workspace, 4, cx));
}

fn wait_for_screen(
    workspace: &Entity<Workspace>,
    id: usize,
    needle: &str,
    cx: &mut VisualTestContext,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| {
            let view = workspace.read(cx).panel(id).unwrap().view.clone();
            let view = view.downcast::<TerminalView>().unwrap();
            view.read(cx).terminal().read(cx).screen_text()
        });
        if screen.lines().any(|line| line.trim() == needle) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{needle:?} not on screen:\n{screen}"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

// A stand-in command instead of `claude`, so tests don't depend on (or launch) the real agent.
#[gpui::test]
fn agent_terminal_runs_command_then_drops_to_shell(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Agent", "echo agent-$((1+1))", root, window, cx)
    });
    assert_eq!(shape(&workspace, cx), "H(1,2)");
    let title = cx.read(|cx| workspace.read(cx).panel(2).unwrap().title.clone());
    assert_eq!(title.as_ref(), "Agent");

    // Arithmetic is evaluated by the shell, so "agent-2" proves the command ran (not just echoed).
    wait_for_screen(&workspace, 2, "agent-2", cx);

    // After the command exits a shell takes over in the same panel.
    cx.simulate_input("echo shell-$((2+2))");
    cx.simulate_keystrokes("enter");
    wait_for_screen(&workspace, 2, "shell-4", cx);
}

#[gpui::test]
fn claude_button_has_tooltip(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    hover(cx, "new-claude-button");
    assert!(
        cx.debug_bounds("tooltip-New Claude Code terminal (⇧⌘C)")
            .is_some()
    );
}

// Share of the width given to the root split's first side.
fn root_ratio(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> f32 {
    cx.read(|cx| match workspace.read(cx).layout() {
        Some(Layout::Split { ratio, .. }) => *ratio,
        _ => panic!("root is not a split"),
    })
}

fn assert_close(a: f32, b: f32) {
    assert!((a - b).abs() < 1e-3, "{a} != {b}");
}

fn can_resize(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| {
        workspace
            .read(cx)
            .layout()
            .is_some_and(|layout| layout.can_resize_width(id))
    })
}

#[gpui::test]
fn header_buttons_widen_and_narrow_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    // A lone panel has nothing to give space to, so it gets no resize buttons.
    assert!(!can_resize(&workspace, 1, cx));
    assert!(cx.debug_bounds("panel-widen-1").is_none());

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let width_before = bounds(cx, "panel-1").size.width;

    click(cx, "panel-widen-1");
    assert_close(root_ratio(&workspace, cx), 0.6);
    let width_after = bounds(cx, "panel-1").size.width;
    assert!(
        width_after > width_before + px(50.),
        "panel 1 should widen: {width_before:?} -> {width_after:?}"
    );

    // The right panel's buttons move the same divider the other way.
    click(cx, "panel-widen-2");
    click(cx, "panel-widen-2");
    assert_close(root_ratio(&workspace, cx), 0.4);
    click(cx, "panel-narrow-2");
    assert_close(root_ratio(&workspace, cx), 0.5);
}

#[gpui::test]
fn shortcuts_resize_focused_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.simulate_keystrokes("cmd-t");
    cx.simulate_keystrokes("cmd-1");

    cx.simulate_keystrokes("cmd-alt-=");
    assert_close(root_ratio(&workspace, cx), 0.6);
    cx.simulate_keystrokes("cmd-alt-- cmd-alt--");
    assert_close(root_ratio(&workspace, cx), 0.4);

    // Panel 2 is focused now; widening it narrows panel 1.
    cx.simulate_keystrokes("cmd-2 cmd-alt-=");
    assert_close(root_ratio(&workspace, cx), 0.3);
}

#[gpui::test]
fn layout_menu_applies_column_presets(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let menu_open =
        |cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).layout_menu_open());
    // Nothing to arrange with one panel.
    assert!(cx.debug_bounds("layout-button").is_none());

    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    hover(cx, "layout-button");
    assert!(menu_open(cx));
    // Equal, 60/40, 40/60, 75/25, ...
    click(cx, "layout-preset-3");
    assert!(!menu_open(cx));
    assert_eq!(shape(&workspace, cx), "H(1,2)");
    assert_close(root_ratio(&workspace, cx), 0.75);
    let (left, right) = (bounds(cx, "panel-1"), bounds(cx, "panel-2"));
    assert!(left.size.width > right.size.width * 2.5);

    // Stacked panels are put back into columns, in on-screen order.
    let header = bounds(cx, "panel-header-1").center();
    let target = bounds(cx, "panel-2");
    let bottom_edge = point(
        target.origin.x + target.size.width / 2.,
        target.origin.y + target.size.height - px(5.),
    );
    drag(cx, header, bottom_edge);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(shape(&workspace, cx), "V(H(2,6),1)");

    hover(cx, "layout-button");
    click(cx, "layout-preset-0");
    assert_eq!(shape(&workspace, cx), "H(2,H(6,1))");
    assert_close(root_ratio(&workspace, cx), 1. / 3.);
}

#[gpui::test]
fn layout_menu_applies_main_stack_preset(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    // Two panels: a main + stack would just be a column split, so it isn't offered.
    hover(cx, "layout-button");
    assert!(cx.read(|cx| workspace.read(cx).layout_menu_open()));
    assert!(cx.debug_bounds("layout-main-stack").is_none());
    // Leaving closes the menu, so the next hover opens it again.
    let away = bounds(cx, "panel-1").center();
    cx.simulate_mouse_move(away, None, Modifiers::none());
    cx.run_until_parked();

    cx.dispatch_action(NewTerminal);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    // The fourth pops up (`POPUP_AT_PANELS`); kept as a panel.
    click(cx, "popup-keep");
    // Panel ids share a counter with split ids, so read them instead of guessing.
    let ids = cx.read(|cx| workspace.read(cx).layout().unwrap().panel_ids());
    assert_eq!(ids.len(), 4);
    hover(cx, "layout-button");
    click(cx, "layout-main-stack");
    assert!(!cx.read(|cx| workspace.read(cx).layout_menu_open()));
    // The first panel in layout order is the main one; the rest keep their order.
    let expected = format!("H({},V({},V({},{})))", ids[0], ids[1], ids[2], ids[3]);
    assert_eq!(shape(&workspace, cx), expected);
    assert_close(root_ratio(&workspace, cx), 0.6);
    let panel = |cx: &mut VisualTestContext, id: usize| {
        let selector: &'static str = format!("panel-{id}").leak();
        bounds(cx, selector)
    };
    let (main, top, bottom) = (panel(cx, ids[0]), panel(cx, ids[1]), panel(cx, ids[3]));
    assert!(main.size.width > top.size.width);
    assert!(top.origin.x > main.origin.x);
    assert_eq!(top.origin.x, bottom.origin.x);
    assert!(bottom.origin.y > top.origin.y);
}

#[gpui::test]
fn layout_menu_opens_on_hover_and_closes_on_leave(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let menu_open =
        |cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).layout_menu_open());
    let move_to = |cx: &mut VisualTestContext, position: Point<Pixels>| {
        cx.simulate_mouse_move(position, None, Modifiers::none());
        cx.run_until_parked();
    };
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();

    let button = bounds(cx, "layout-button");
    move_to(cx, button.center());
    assert!(menu_open(cx));

    // Crossing the gap between the button and the menu keeps it open.
    let menu = bounds(cx, "layout-menu");
    let gap = point(button.center().x, (button.bottom() + menu.top()) / 2.);
    move_to(cx, gap);
    assert!(menu_open(cx));
    let target = bounds(cx, "layout-preset-1").center();
    move_to(cx, target);
    assert!(menu_open(cx));

    let target = bounds(cx, "panel-1").center();
    move_to(cx, target);
    assert!(!menu_open(cx));

    // Picking a preset closes it, and it reopens on the next hover.
    hover(cx, "layout-button");
    click(cx, "layout-preset-0");
    assert!(!menu_open(cx));
    let target = bounds(cx, "panel-1").center();
    move_to(cx, target);
    hover(cx, "layout-button");
    assert!(menu_open(cx));
}

#[gpui::test]
fn resize_buttons_have_tooltips(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();

    hover(cx, "panel-widen-1");
    assert!(cx.debug_bounds("tooltip-Wider (⌥⌘=)").is_some());
    hover(cx, "panel-narrow-1");
    assert!(cx.debug_bounds("tooltip-Narrower (⌥⌘-)").is_some());
}

// Polls the real PTY; the test executor doesn't drive its thread.
fn wait_for_text(cx: &mut VisualTestContext, terminal: &Entity<Terminal>, needle: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        if screen.contains(needle) {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{needle:?} not on screen:\n{screen}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn send_text_adds_new_line_as_separate_keypress(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panels()[0].view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    // `cat -v` echoes what it gets (ESC as `^[`) once bracketed paste is on.
    terminal.update(cx, |terminal, _| {
        terminal.write(b"printf '\\033[?2004h'; cat -v\r".to_vec())
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !cx.read(|cx| {
        terminal
            .read(cx)
            .term
            .lock()
            .mode()
            .contains(TermMode::BRACKETED_PASTE)
    }) {
        assert!(Instant::now() < deadline, "bracketed paste never enabled");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }

    workspace.update_in(cx, |workspace, window, cx| {
        workspace.send_text("plex-lines", true, None, window, cx)
    });
    wait_for_text(cx, &terminal, "plex-lines^[[201~");
    // Claude Code submits when ESC CR arrives right behind the paste, so it waits.
    std::thread::sleep(Duration::from_millis(100));
    let screen = cx.read(|cx| terminal.read(cx).screen_text());
    assert!(!screen.contains("plex-lines^[[201~^["), "{screen}");

    cx.executor().advance_clock(Duration::from_millis(200));
    wait_for_text(cx, &terminal, "plex-lines^[[201~^[");
}

// Errors in the status bar, newest first.
fn errors(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let messages = workspace.read(cx).messages().read(cx);
        messages.of(Level::Error).map(|m| m.text.clone()).collect()
    })
}

fn wait_for_status(
    workspace: &Entity<Workspace>,
    id: usize,
    status: Option<Status>,
    cx: &mut VisualTestContext,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read(|cx| workspace.read(cx).agent_status(id)) != status {
        assert!(Instant::now() < deadline, "status never became {status:?}");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

// The hooks are run by the real `claude` only; here the status file is written by the same
// code `plex --hook` runs, for a stand-in agent panel.
#[gpui::test]
fn agent_panel_shows_status_its_hooks_report(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let dir = std::env::temp_dir().join(format!("plex-agents-{}", Uuid::new_v4()));
    let session = Uuid::new_v4();
    let file = agent_hook::events_file(&dir, session);
    let report = |event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"}}"#);
        agent_hook::handle(&input, &file).unwrap();
    };
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.set_agents_dir(dir.clone());
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Claude", "true", root, window, cx);
        workspace.add_agent(2, session, window, cx);
    });
    // Focus elsewhere, so "done" isn't seen right away.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    // The watcher creates the folder.
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.is_dir() {
        assert!(Instant::now() < deadline, "status folder never created");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }

    assert!(!cx.read(|cx| workspace.read(cx).pulsing()));
    report("UserPromptSubmit");
    wait_for_status(&workspace, 2, Some(Status::Working), cx);
    assert!(cx.debug_bounds("panel-agent-status-2").is_some());
    assert!(cx.read(|cx| workspace.read(cx).pulsing()));
    report("PermissionRequest");
    wait_for_status(&workspace, 2, Some(Status::NeedsPermission), cx);
    report("Stop");
    wait_for_status(&workspace, 2, Some(Status::Done), cx);

    // Looking at it clears "done", and another write elsewhere doesn't bring it back.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(2, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspace.read(cx).agent_status(2)), None);
    std::fs::write(dir.join("other.json"), "{}").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspace.read(cx).agent_status(2)), None);

    // A new session start clears the status; closing the panel (its menu) deletes its file.
    report("UserPromptSubmit");
    wait_for_status(&workspace, 2, Some(Status::Working), cx);
    report("SessionStart");
    wait_for_status(&workspace, 2, None, cx);
    // No dot left: the pulse's redraws stop on their next tick.
    cx.executor().advance_clock(Duration::from_millis(100));
    cx.run_until_parked();
    assert!(!cx.read(|cx| workspace.read(cx).pulsing()));
    // ⌘W only hides an agent panel, keeping the agent and its file.
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert!(cx.read(|cx| workspace.read(cx).is_hidden(2)));
    assert!(file.exists());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(2, window, cx)
    });
    cx.run_until_parked();
    let center = cx.debug_bounds("panel-menu-button-2").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
    let center = cx.debug_bounds("panel-menu-close-agent").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
    let deadline = Instant::now() + Duration::from_secs(10);
    while file.exists() {
        assert!(Instant::now() < deadline, "status file not removed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

// Session the workspace would save for panel `id`, if it's a Claude panel.
fn saved_session(
    workspace: &Entity<Workspace>,
    id: usize,
    cx: &mut VisualTestContext,
) -> Option<Uuid> {
    cx.read(|cx| {
        let state = workspace.read(cx).snapshot(cx);
        let panel = state.panels.into_iter().find(|panel| panel.id == id)?;
        match panel.kind {
            PanelKind::Claude { session, .. } => session,
            _ => None,
        }
    })
}

#[gpui::test]
fn agent_panel_follows_session_and_turns_terminal_when_claude_quits(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let dir = std::env::temp_dir().join(format!("plex-agents-{}", Uuid::new_v4()));
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    let file = agent_hook::events_file(&dir, first);
    let report = |session: Uuid, fields: &str| {
        let input = format!(r#"{{"session_id":"{session}",{fields}}}"#);
        agent_hook::handle(&input, &file).unwrap();
    };
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.set_agents_dir(dir.clone());
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Claude", "true", root, window, cx);
        workspace.add_agent(2, first, window, cx);
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !dir.is_dir() {
        assert!(Instant::now() < deadline, "status folder never created");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert_eq!(saved_session(&workspace, 2, cx), Some(first));

    // `/clear`: the old session ends, a new one starts in the same panel and file.
    report(first, r#""hook_event_name":"SessionEnd","reason":"clear""#);
    report(
        second,
        r#""hook_event_name":"SessionStart","source":"clear""#,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while saved_session(&workspace, 2, cx) != Some(second) {
        assert!(Instant::now() < deadline, "new session not followed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let kind = cx.read(|cx| {
        workspace
            .read(cx)
            .panel_kind(workspace.read(cx).panel(2).unwrap())
    });
    assert_eq!(kind, "Claude Code");

    // Quitting Claude leaves the shell: a terminal, titled and saved like one.
    report(second, r#""hook_event_name":"UserPromptSubmit""#);
    wait_for_status(&workspace, 2, Some(Status::Working), cx);
    report(
        second,
        r#""hook_event_name":"SessionEnd","reason":"prompt_input_exit""#,
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while saved_session(&workspace, 2, cx).is_some() {
        assert!(Instant::now() < deadline, "quit not noticed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let (title, kind, status) = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let panel = workspace.panel(2).unwrap();
        (
            panel.title.clone(),
            workspace.panel_kind(panel),
            workspace.agent_status(2),
        )
    });
    assert_eq!(title.as_ref(), "Terminal 2");
    assert_eq!(kind, "Terminal");
    assert_eq!(status, None);
    let deadline = Instant::now() + Duration::from_secs(10);
    while file.exists() {
        assert!(Instant::now() < deadline, "status file not removed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

// Title and kind of panel `id`, as the UI names them.
fn title_and_kind(
    workspace: &Entity<Workspace>,
    id: usize,
    cx: &mut VisualTestContext,
) -> (String, &'static str) {
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        let panel = workspace.panel(id).unwrap();
        (panel.title.to_string(), workspace.panel_kind(panel))
    })
}

// The typed `claude` is `sleep` run by that name (Claude Code is recognized by its `argv[0]`);
// the one the app starts in its place is a script recording how it was started.
#[gpui::test]
fn typing_claude_in_a_terminal_restarts_it_with_hooks_in_the_same_folder(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let tmp = std::env::temp_dir().join(format!("plex-typed-{}", Uuid::new_v4()));
    let (bin, agents, folder) = (tmp.join("bin"), tmp.join("agents"), tmp.join("my folder"));
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&folder).unwrap();
    let tmp = tmp.canonicalize().unwrap();
    std::os::unix::fs::symlink("/bin/sleep", bin.join("claude")).unwrap();
    let started = tmp.join("started");
    let stand_in = bin.join("stand-in");
    // Written aside, then moved: printf can write it in pieces.
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$PLEX_EVENTS\" \"$@\" > '{0}.tmp'\n\
        mv '{0}.tmp' '{0}'\nexec sleep 30\n",
        started.display()
    );
    std::fs::write(&stand_in, script).unwrap();
    std::fs::set_permissions(
        &stand_in,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    workspace.update(cx, |workspace, _| {
        workspace.set_agents_dir(agents.clone());
        workspace.set_claude_program(stand_in.to_str().unwrap().to_string());
    });
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panels()[0].view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    assert_eq!(
        title_and_kind(&workspace, 1, cx),
        ("Terminal 1".into(), "Terminal")
    );

    let command = format!(
        "cd '{}' && '{}' 30\r",
        folder.display(),
        bin.join("claude").display()
    );
    terminal.update(cx, |terminal, _| terminal.write(command.into_bytes()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(&started).is_ok_and(|text| text.ends_with('\n')) {
        assert!(Instant::now() < deadline, "claude not restarted");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let lines: Vec<String> = std::fs::read_to_string(&started)
        .unwrap()
        .lines()
        .map(String::from)
        .collect();
    let folder = tmp.join("my folder");
    // Started in the shell's folder, with the typed args, the app's prompt and hooks.
    assert_eq!(lines[0], folder.to_str().unwrap());
    let events = PathBuf::from(&lines[1]);
    assert_eq!(events.parent(), Some(agents.as_path()));
    assert_eq!(lines[2..4], ["30", "--append-system-prompt"]);
    assert_eq!(lines[lines.len() - 2], "--settings");
    // The panel stays where it was, now with the new Claude; the typed one's terminal is gone.
    let (title, kind) = title_and_kind(&workspace, 1, cx);
    assert_eq!((title.as_str(), kind), ("Claude", "Claude Code"));
    assert_eq!(cx.read(|cx| workspace.read(cx).panels().len()), 1);
    let dir = cx.read(|cx| workspace.read(cx).panel(1).unwrap().dir.clone());
    assert_eq!(dir, folder);
    let old = terminal.downgrade();
    drop(terminal);
    cx.run_until_parked();
    assert!(old.upgrade().is_none());

    // Its hooks report the session, and its quit makes the panel a terminal again.
    let session = Uuid::new_v4();
    let report = |fields: &str| {
        let input = format!(r#"{{"session_id":"{session}",{fields}}}"#);
        agent_hook::handle(&input, &events).unwrap();
    };
    report(r#""hook_event_name":"SessionStart""#);
    let deadline = Instant::now() + Duration::from_secs(10);
    while saved_session(&workspace, 1, cx) != Some(session) {
        assert!(Instant::now() < deadline, "session not followed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    report(r#""hook_event_name":"SessionEnd","reason":"prompt_input_exit""#);
    let deadline = Instant::now() + Duration::from_secs(10);
    while title_and_kind(&workspace, 1, cx).1 != "Terminal" {
        assert!(Instant::now() < deadline, "quit not noticed");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    assert_eq!(title_and_kind(&workspace, 1, cx).0, "Terminal 2");
    std::fs::remove_dir_all(&tmp).unwrap();
}

// Every line the terminal holds, scrollback first, trimmed.
fn all_lines(terminal: &Entity<Terminal>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let term = terminal.read(cx).term.lock();
        let top = -(term.history_size() as i32);
        (top..term.screen_lines() as i32)
            .map(|line| {
                let row = &term.grid()[Line(line)];
                let text: String = (0..term.columns()).map(|col| row[Column(col)].c).collect();
                text.trim_end().to_string()
            })
            .collect()
    })
}

// Claude Code's fullscreen renderer (and other TUIs) redraw everything on SIGWINCH, clearing the
// screen and scrollback (ESC[2J ESC[3J) first; widening a panel by closing its neighbor must
// leave only the copy drawn at the new width.
#[gpui::test]
fn closing_a_neighbor_redraws_a_tui_at_the_new_width_without_a_stale_copy(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    // A script of its own, so it's the foreground job that gets SIGWINCH (in the interactive
    // agent shell a `sleep` would be). More lines than fit, so the first ones scroll into
    // scrollback.
    let script = std::env::temp_dir().join(format!("plex-redraw-{}.sh", Uuid::new_v4()));
    std::fs::write(
        &script,
        r#"redraw() {
  printf '\033[2J\033[3J\033[H'
  w=$(stty size | cut -d' ' -f2)
  i=0
  while [ $i -lt 80 ]; do printf 'row-%s-at-%s\r\n' $i $w; i=$((i+1)); done
  printf 'drawn-at-%s' $w
}
trap redraw WINCH
redraw
# Kept running for the test, but not forever if the test dies.
i=0
while [ $i -lt 1200 ]; do sleep 0.05; i=$((i+1)); done
"#,
    )
    .unwrap();
    let command = format!("sh '{}'", script.display());
    workspace.update_in(cx, |workspace, window, cx| {
        let root = workspace.root().to_path_buf();
        workspace.open_agent("Agent", &command, root, window, cx)
    });
    assert_eq!(shape(&workspace, cx), "H(1,2)");
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panel(2).unwrap().view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    let narrow = cx.read(|cx| terminal.read(cx).term.lock().columns());
    wait_for_text(cx, &terminal, &format!("drawn-at-{narrow}"));

    click(cx, "panel-close-1");
    assert_eq!(shape(&workspace, cx), "2");
    let wide = cx.read(|cx| terminal.read(cx).term.lock().columns());
    assert!(wide > narrow, "panel didn't widen: {narrow} -> {wide}");
    wait_for_text(cx, &terminal, &format!("drawn-at-{wide}"));

    let lines = all_lines(&terminal, cx);
    let stale = format!("-at-{narrow}");
    assert!(
        !lines.iter().any(|line| line.contains(&stale)),
        "copy drawn at {narrow} columns left over:\n{}",
        lines.join("\n")
    );
    assert!(lines.contains(&format!("row-79-at-{wide}")));
    std::fs::remove_file(script).unwrap();
}

// A restored Claude panel's shell asks the real binary whether its session still runs in the
// background, from `claude agents --json` (here a stand-in), to attach to it instead of resuming.
#[test]
fn plex_tells_whether_a_session_runs_in_the_background() {
    let tmp = std::env::temp_dir().join(format!("plex-bg-{}", Uuid::new_v4()));
    std::fs::create_dir_all(&tmp).unwrap();
    let session = Uuid::new_v4();
    let claude = tmp.join("claude");
    let listing =
        format!(r#"[{{"id": "ab12cd34", "sessionId": "{session}", "kind": "background"}}]"#);
    std::fs::write(
        &claude,
        format!("#!/bin/sh\n[ \"$1 $2\" = \"agents --json\" ] && echo '{listing}'\n"),
    )
    .unwrap();
    std::fs::set_permissions(&claude, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let ask = |session: Uuid| {
        std::process::Command::new(env!("CARGO_BIN_EXE_plex"))
            .args([
                agent_hook::BACKGROUND_ARG,
                claude.to_str().unwrap(),
                &session.to_string(),
            ])
            .output()
            .unwrap()
    };
    let running = ask(session);
    assert!(running.status.success());
    assert_eq!(String::from_utf8_lossy(&running.stdout), "ab12cd34\n");
    let other = ask(Uuid::new_v4());
    assert!(!other.status.success());
    assert!(other.stdout.is_empty());
    std::fs::remove_dir_all(&tmp).unwrap();
}

// Tests never run the real gh, claude or acli (slow, and gh asks GitHub): by default a
// workspace's programs are missing ones, failing at once.
#[gpui::test]
fn tests_run_no_real_external_programs(cx: &mut TestAppContext) {
    const { assert!(plex::IN_TESTS) };
    let (workspace, cx) = open_workspace(cx);
    let (claude, gh) = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let claude = PathBuf::from(workspace.claude_program());
        (claude, github::program(workspace.gh_program()))
    });
    assert!(claude.ends_with("claude"), "{claude:?}");
    for program in [claude, gh, github::program(Path::new("claude"))] {
        assert!(program.is_absolute() && !program.exists(), "{program:?}");
    }
    assert_eq!(jira::find_acli(), None);
}
