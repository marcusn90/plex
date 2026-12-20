use gpui::{
    AppContext, Bounds, Entity, Modifiers, MouseButton, MouseDownEvent, MouseUpEvent, Pixels,
    Point, TestAppContext, VisualTestContext, point, px,
};
use plex::Workspace;
use plex::icon::Icon;
use plex::layout::{Axis, Layout};
use plex::state::{FIRST_TAB, WorkspaceState};
use plex::status::Messages;
use plex::terminal_view::TerminalView;
use plex::workspace::{
    ApplyLayout, ClosePanel, HidePanel, NewReview, NewTab, NewTerminal, POPUP_AT_PANELS, tab_icons,
};

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    // Test windows start inactive, and gpui sends no focus events to an inactive window.
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

// Layout shape of tab `ix` without split ids/ratios, e.g. "H(1,V(2,3))".
fn tab_shape(workspace: &Entity<Workspace>, ix: usize, cx: &mut VisualTestContext) -> String {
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
    cx.read(|cx| {
        let tab = &workspace.read(cx).tabs()[ix];
        tab.layout.as_ref().map(walk).unwrap_or_default()
    })
}

fn names(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let tabs = workspace.read(cx).tabs();
        tabs.iter().map(|tab| tab.name.clone()).collect()
    })
}

fn active_tab(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).active_tab())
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

fn double_click(cx: &mut VisualTestContext, selector: &'static str) {
    let position = bounds(cx, selector).center();
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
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

fn is_focused(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> bool {
    let handle = cx.read(|cx| workspace.read(cx).panel(id).unwrap().focus_handle.clone());
    cx.update(|window, cx| handle.contains_focused(window, cx))
}

#[gpui::test]
fn the_layout_is_the_first_tab_and_new_tabs_start_empty(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    assert_eq!(names(&workspace, cx), ["Tab 1"]);
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
    assert!(cx.debug_bounds("tab-0").is_some());

    click(cx, "new-tab-button");
    assert_eq!(names(&workspace, cx), ["Tab 1", "Tab 2"]);
    assert_eq!(active_tab(&workspace, cx), 1);
    // Its panels aren't hidden, only in another tab: the new one is empty.
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        assert!(workspace.layout().is_none());
        assert_eq!(workspace.tab_of(1), Some(0));
        assert!(!workspace.is_hidden(1) && !workspace.is_shown(1));
        assert_eq!(workspace.tab_panels(0), [1]);
        assert_eq!(workspace.active_panel(), None);
    });
    assert!(cx.debug_bounds("empty-workspace").is_some());

    // ⌥⌘T too; names take the next unused number.
    cx.simulate_keystrokes("cmd-alt-t");
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), ["Tab 1", "Tab 2", "Tab 3"]);
    assert_eq!(active_tab(&workspace, cx), 2);

    // Clicking a tab switches to it and focuses its panel.
    click(cx, "tab-0");
    assert_eq!(active_tab(&workspace, cx), 0);
    assert!(is_focused(&workspace, 1, cx));
}

#[gpui::test]
fn next_and_previous_tab_wrap_around(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTab);
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    assert_eq!(active_tab(&workspace, cx), 2);

    cx.simulate_keystrokes("cmd-}");
    assert_eq!(active_tab(&workspace, cx), 0);
    cx.simulate_keystrokes("cmd-}");
    assert_eq!(active_tab(&workspace, cx), 1);
    cx.simulate_keystrokes("cmd-{ cmd-{");
    assert_eq!(active_tab(&workspace, cx), 2);
}

#[gpui::test]
fn closing_a_tab_hides_its_panels(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panel(1).unwrap().view.clone();
        view.downcast::<TerminalView>()
            .unwrap()
            .read(cx)
            .terminal()
            .downgrade()
    });
    cx.dispatch_action(NewTab);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let second = cx.read(|cx| workspace.read(cx).tab_panels(1));
    assert_eq!(second.len(), 1);

    // Closing a tab that isn't shown keeps the shown one.
    click(cx, "tab-close-0");
    assert_eq!(names(&workspace, cx), ["Tab 2"]);
    assert_eq!(active_tab(&workspace, cx), 0);
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        // Hidden, not closed: its terminal keeps running.
        assert!(workspace.is_hidden(1));
        assert!(workspace.panel(1).is_some());
    });
    assert!(terminal.upgrade().is_some());

    // Closing the last one leaves an empty tab; its panel is hidden too.
    click(cx, "tab-close-0");
    assert_eq!(names(&workspace, cx), ["Tab 1"]);
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        assert!(workspace.layout().is_none());
        assert!(workspace.is_hidden(second[0]));
        assert_eq!(workspace.panels().len(), 2);
    });

    // A hidden panel shown again goes into the active tab.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(1, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
}

#[gpui::test]
fn double_click_renames_a_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let renaming = |cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).renaming_tab());

    double_click(cx, "tab-name-0");
    assert_eq!(renaming(cx), Some(0));
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Review");
    cx.simulate_keystrokes("enter");
    assert_eq!(renaming(cx), None);
    assert_eq!(names(&workspace, cx), ["Review"]);

    // Escape keeps the old name.
    double_click(cx, "tab-name-0");
    cx.simulate_input(" more");
    cx.simulate_keystrokes("escape");
    assert_eq!(names(&workspace, cx), ["Review"]);

    // A blank name keeps it too.
    double_click(cx, "tab-name-0");
    cx.simulate_keystrokes("cmd-a backspace enter");
    assert_eq!(names(&workspace, cx), ["Review"]);

    // Leaving the box renames.
    double_click(cx, "tab-name-0");
    cx.simulate_input("!");
    click(cx, "panel-1");
    assert_eq!(renaming(cx), None);
    assert_eq!(names(&workspace, cx), ["Review!"]);
}

#[gpui::test]
fn the_pencil_button_renames_a_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    assert_eq!(active_tab(&workspace, cx), 1);

    // On a tab that isn't shown, it renames without switching to it.
    click(cx, "tab-rename-button-0");
    assert_eq!(cx.read(|cx| workspace.read(cx).renaming_tab()), Some(0));
    assert_eq!(active_tab(&workspace, cx), 1);
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Review");
    cx.simulate_keystrokes("enter");
    assert_eq!(cx.read(|cx| workspace.read(cx).renaming_tab()), None);
    assert_eq!(names(&workspace, cx), ["Review", "Tab 2"]);
}

#[gpui::test]
fn a_tabs_right_click_menu_renames_and_closes_it(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    let right_click = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = bounds(cx, selector).center();
        cx.simulate_mouse_down(center, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(center, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
    };

    right_click(cx, "tab-0");
    click(cx, "tab-menu-rename");
    assert_eq!(cx.read(|cx| workspace.read(cx).renaming_tab()), Some(0));
    cx.simulate_keystrokes("cmd-a");
    cx.simulate_input("Review");
    cx.simulate_keystrokes("enter");
    assert_eq!(names(&workspace, cx), ["Review", "Tab 2"]);

    right_click(cx, "tab-1");
    click(cx, "tab-menu-close");
    assert_eq!(names(&workspace, cx), ["Review"]);
    assert_eq!(active_tab(&workspace, cx), 0);
}

#[gpui::test]
fn panels_open_in_the_active_tab_and_showing_one_switches_to_its_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTab);
    cx.simulate_keystrokes("cmd-t");
    cx.run_until_parked();
    let new = cx.read(|cx| workspace.read(cx).tab_panels(1));
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
    assert_eq!(new.len(), 1);

    // Showing panel 1 (as the sidebar and palette do) switches to its tab.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(1, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(active_tab(&workspace, cx), 0);
    assert!(is_focused(&workspace, 1, cx));
    assert_eq!(tab_shape(&workspace, 1, cx), new[0].to_string());

    // Back on the other tab, the panel that had focus there gets it again.
    click(cx, "tab-1");
    assert!(is_focused(&workspace, new[0], cx));
}

#[gpui::test]
fn settings_and_tasks_open_in_tabs_of_their_own(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB, "Settings"]);
    assert_eq!(active_tab(&workspace, cx), 1);
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
    let tasks = workspace.update_in(cx, |workspace, window, cx| workspace.open_tasks(window, cx));
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB, "Settings", "Tasks"]);
    assert_eq!(tab_shape(&workspace, 2, cx), tasks.unwrap().to_string());

    // Opened again, it's shown in its tab, not in a new one.
    click(cx, "tab-0");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx)
    });
    cx.run_until_parked();
    assert_eq!(active_tab(&workspace, cx), 1);
    assert_eq!(names(&workspace, cx).len(), 3);

    // Shown again after its tab was closed, it gets a new one; an empty active tab is reused.
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    workspace.update_in(cx, |workspace, window, cx| {
        let tab = workspace.tab_of(tasks.unwrap()).unwrap();
        workspace.close_tab(tab, window, cx);
        workspace.switch_tab(2, window, cx);
        workspace.focus_panel_id(tasks.unwrap(), window, cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB, "Settings", "Tasks"]);
    assert_eq!(active_tab(&workspace, cx), 2);
}

#[gpui::test]
fn closing_or_hiding_a_tabs_last_panel_closes_the_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_settings(window, cx);
        workspace.open_tasks(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB, "Settings", "Tasks"]);

    // Closed, the Tasks panel takes its tab with it.
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB, "Settings"]);
    assert_eq!(active_tab(&workspace, cx), 1);

    // Hidden (⌘W), so does Settings.
    cx.dispatch_action(HidePanel);
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx), [FIRST_TAB]);
    assert_eq!(active_tab(&workspace, cx), 0);

    // The only tab's last panel leaves an empty tab, as closing the last tab does.
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert_eq!(names(&workspace, cx).len(), 1);
    assert_eq!(tab_shape(&workspace, 0, cx), "");
}

#[gpui::test]
fn moving_a_panel_to_another_tab_from_its_menu(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(tab_shape(&workspace, 0, cx), "H(1,2)");

    // To a new tab, which is shown.
    click(cx, "panel-menu-button-2");
    click(cx, "panel-menu-new-tab");
    assert_eq!(names(&workspace, cx), ["Tab 1", "Tab 2"]);
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
    assert_eq!(tab_shape(&workspace, 1, cx), "2");
    assert_eq!(active_tab(&workspace, cx), 1);
    assert!(is_focused(&workspace, 2, cx));

    // To an existing tab, right of its last panel; this tab stays shown.
    click(cx, "panel-menu-button-2");
    click(cx, "panel-menu-tab-0");
    assert_eq!(tab_shape(&workspace, 0, cx), "H(1,2)");
    assert_eq!(tab_shape(&workspace, 1, cx), "");
    assert_eq!(active_tab(&workspace, cx), 1);
}

#[gpui::test]
fn dragging_a_panel_onto_a_tab_moves_it_there(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    click(cx, "tab-0");
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(tab_shape(&workspace, 0, cx), "H(1,2)");

    let header = bounds(cx, "panel-header-2").center();
    let tab = bounds(cx, "tab-1").center();
    drag(cx, header, tab);
    assert_eq!(tab_shape(&workspace, 0, cx), "1");
    assert_eq!(tab_shape(&workspace, 1, cx), "2");
    assert_eq!(active_tab(&workspace, cx), 0);
}

#[gpui::test]
fn presets_and_cmd_number_act_on_the_active_tab(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let ratio = |cx: &mut VisualTestContext, ix: usize| {
        cx.read(|cx| match &workspace.read(cx).tabs()[ix].layout {
            Some(Layout::Split { ratio, .. }) => *ratio,
            _ => panic!("expected a split"),
        })
    };
    cx.dispatch_action(NewTab);
    cx.dispatch_action(NewTerminal);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    let second = cx.read(|cx| workspace.read(cx).tab_panels(1));
    assert_eq!(second.len(), 2);

    // 75 / 25 on the second tab only.
    cx.dispatch_action(ApplyLayout(3));
    cx.run_until_parked();
    assert!((ratio(cx, 1) - 0.75).abs() < 0.01);
    assert!((ratio(cx, 0) - 0.5).abs() < 0.01);

    // ⌘1 is the first panel of the shown tab.
    cx.simulate_keystrokes("cmd-1");
    assert!(is_focused(&workspace, second[0], cx));
    assert_eq!(active_tab(&workspace, cx), 1);
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        assert_eq!(workspace.panel_number(second[1]), Some(2));
        assert_eq!(workspace.panel_number(1), None);
    });
}

#[gpui::test]
fn tabs_are_saved_and_restored(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    click(cx, "panel-menu-button-2");
    click(cx, "panel-menu-new-tab");
    workspace.update(cx, |workspace, _| workspace.rename_tab(1, "Agents"));
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    click(cx, "tab-1");

    let state = cx.read(|cx| workspace.read(cx).snapshot(cx));
    let saved: Vec<_> = state.tabs.iter().map(|tab| tab.name.as_str()).collect();
    assert_eq!(saved, ["Tab 1", "Agents", "Tab 2"]);
    assert_eq!(state.active_tab, 1);
    // Through JSON, as written to state.json.
    let json = serde_json::to_string(&state).unwrap();
    let value: serde_json::Value = serde_json::from_str(&json).unwrap();
    // Only the tabs' layouts.
    assert!(value.get("layout").is_none());
    let state: WorkspaceState = serde_json::from_str(&json).unwrap();

    let restored = cx.update(|window, cx| {
        let messages = cx.new(|_| Messages::default());
        cx.new(|cx| Workspace::restore(&state, messages, window, cx))
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let restored = restored.read(cx);
        let tabs = restored.tabs();
        let names: Vec<_> = tabs.iter().map(|tab| tab.name.as_str()).collect();
        assert_eq!(names, ["Tab 1", "Agents", "Tab 2"]);
        assert_eq!(restored.active_tab(), 1);
        assert_eq!(restored.tab_panels(0).len(), 1);
        assert_eq!(restored.tab_panels(1).len(), 1);
        assert!(restored.tab_panels(2).is_empty());
        assert_eq!(restored.panels().len(), 2);
        // The shown tab's panel has focus, as before.
        assert_eq!(restored.active_panel(), Some(restored.tab_panels(1)[0]));
    });
}

#[gpui::test]
fn an_old_single_layout_restores_as_one_tab(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    let dir = std::env::temp_dir().join(format!("plex-tabs-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let path = dir.join("state.json");
    let json = format!(
        r#"{{"version": 6, "workspaces": [{{"name": "old", "repos": ["{dir}"],
            "panels": [{{"id": 1, "kind": "terminal", "title": "Terminal 1"}},
                       {{"id": 2, "kind": "terminal", "title": "Terminal 2"}}],
            "layout": {{"Split": {{"id": 3, "axis": "Horizontal", "ratio": 0.5,
                "first": {{"Panel": 1}}, "second": {{"Panel": 2}}}}}}}}]}}"#,
        dir = dir.display()
    );
    std::fs::write(&path, json).unwrap();
    let (state, notes) = plex::state::load(&path);
    assert!(notes.is_empty(), "{notes:?}");
    let state = state.unwrap().workspaces.remove(0);

    let restored = cx.update(|window, cx| {
        let messages = cx.new(|_| Messages::default());
        cx.new(|cx| Workspace::restore(&state, messages, window, cx))
    });
    cx.run_until_parked();
    cx.read(|cx| {
        let restored = restored.read(cx);
        assert_eq!(restored.tabs().len(), 1);
        assert_eq!(restored.tabs()[0].name, FIRST_TAB);
        assert_eq!(restored.tab_panels(0).len(), 2);
    });
    std::fs::remove_dir_all(&dir).unwrap();
}

#[gpui::test]
fn tab_buttons_have_tooltips(cx: &mut TestAppContext) {
    let (_workspace, cx) = open_workspace(cx);
    let hover = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = bounds(cx, selector).center();
        cx.simulate_mouse_move(center, None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
    };
    hover(cx, "new-tab-button");
    assert!(cx.debug_bounds("tooltip-New tab (⌥⌘T)").is_some());
    hover(cx, "panel-menu-button-1");
    assert!(
        cx.debug_bounds("tooltip-Panel actions: move to another tab")
            .is_some()
    );
}

fn popup(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<usize> {
    cx.read(|cx| workspace.read(cx).popup())
}

fn shown(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).shown_count())
}

fn last_panel(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| workspace.read(cx).panels().last().unwrap().id)
}

fn new_terminal(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> usize {
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    last_panel(workspace, cx)
}

#[gpui::test]
fn new_panels_pop_up_once_a_tab_shows_three(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    // Fewer than `POPUP_AT_PANELS`: new panels split in as before.
    let second = new_terminal(&workspace, cx);
    let third = new_terminal(&workspace, cx);
    assert_eq!(shown(&workspace, cx), POPUP_AT_PANELS);
    assert_eq!(popup(&workspace, cx), None);
    assert!(cx.read(|cx| workspace.read(cx).is_shown(third)));

    // The fourth pops up over them, focused, in no tab's layout.
    let fourth = new_terminal(&workspace, cx);
    assert_eq!(popup(&workspace, cx), Some(fourth));
    assert_eq!(shown(&workspace, cx), 3);
    assert!(cx.read(|cx| workspace.read(cx).is_hidden(fourth)));
    assert!(is_focused(&workspace, fourth, cx));
    assert!(cx.debug_bounds("panel-popup").is_some());

    // "Keep as panel" splits it in: four shown.
    click(cx, "popup-keep");
    assert_eq!(popup(&workspace, cx), None);
    assert_eq!(shown(&workspace, cx), 4);
    assert!(cx.read(|cx| workspace.read(cx).is_shown(fourth)));
    assert!(is_focused(&workspace, fourth, cx));

    // The fifth pops up again; a sixth replaces it, and the fifth is hidden, still open.
    let fifth = new_terminal(&workspace, cx);
    assert_eq!(popup(&workspace, cx), Some(fifth));
    let sixth = new_terminal(&workspace, cx);
    assert_eq!(popup(&workspace, cx), Some(sixth));
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        assert!(workspace.panel(fifth).is_some() && workspace.is_hidden(fifth));
    });
    assert_eq!(shown(&workspace, cx), 4);

    // Showing the popup's panel keeps it there; showing a hidden one pops it up instead.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(sixth, window, cx)
    });
    assert_eq!(popup(&workspace, cx), Some(sixth));
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(fifth, window, cx)
    });
    assert_eq!(popup(&workspace, cx), Some(fifth));
    assert!(is_focused(&workspace, fifth, cx));

    // Opening a panel already in the layout just focuses it; the popup's panel is hidden.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(second, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), None);
    assert!(is_focused(&workspace, second, cx));
    assert_eq!(shown(&workspace, cx), 4);
    assert!(cx.read(|cx| workspace.read(cx).is_hidden(fifth)));
}

#[gpui::test]
fn escape_or_a_click_outside_hides_the_popups_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    new_terminal(&workspace, cx);
    new_terminal(&workspace, cx);
    // Notes don't use Escape themselves (a terminal does: it's the shell's).
    let notes = workspace.update_in(cx, |workspace, window, cx| workspace.open_notes(window, cx));
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), Some(notes));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), None);
    // Hidden, not closed: still listed in the sidebar to show again.
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        assert!(workspace.panel(notes).is_some() && workspace.is_hidden(notes));
    });
    assert_eq!(shown(&workspace, cx), 3);

    // Shown again, it pops up; a click on the backdrop hides it.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(notes, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), Some(notes));
    let corner = bounds(cx, "panel-popup-backdrop").origin + point(px(5.), px(5.));
    cx.simulate_click(corner, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), None);
    assert!(cx.read(|cx| workspace.read(cx).panel(notes).is_some()));
    // The layout's panels weren't clicked through to.
    assert_eq!(shown(&workspace, cx), 3);
}

#[gpui::test]
fn the_popups_header_hides_closes_and_moves_its_panel(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    new_terminal(&workspace, cx);
    new_terminal(&workspace, cx);
    let fourth = new_terminal(&workspace, cx);
    let selector = |name: &str, id: usize| -> &'static str {
        Box::leak(format!("{name}-{id}").into_boxed_str())
    };

    // Hide keeps it open.
    click(cx, selector("panel-hide", fourth));
    assert_eq!(popup(&workspace, cx), None);
    assert!(cx.read(|cx| workspace.read(cx).panel(fourth).is_some()));

    // Close closes it.
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.focus_panel_id(fourth, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(popup(&workspace, cx), Some(fourth));
    click(cx, selector("panel-close", fourth));
    assert_eq!(popup(&workspace, cx), None);
    assert!(cx.read(|cx| workspace.read(cx).panel(fourth).is_none()));
    // Focus goes back to the layout, so shortcuts still work.
    assert!(cx.read(|cx| workspace.read(cx).active_panel()).is_some());

    // Its "⋮" menu moves it to a new tab.
    let fifth = new_terminal(&workspace, cx);
    assert_eq!(popup(&workspace, cx), Some(fifth));
    click(cx, selector("panel-menu-button", fifth));
    click(cx, "panel-menu-new-tab");
    assert_eq!(popup(&workspace, cx), None);
    assert_eq!(active_tab(&workspace, cx), 1);
    assert_eq!(tab_shape(&workspace, 1, cx), fifth.to_string());

    // Switching tabs hides the popup's panel.
    click(cx, "tab-0");
    let sixth = new_terminal(&workspace, cx);
    assert_eq!(popup(&workspace, cx), Some(sixth));
    click(cx, "tab-1");
    assert_eq!(popup(&workspace, cx), None);
    assert!(cx.read(|cx| workspace.read(cx).is_hidden(sixth)));
}

#[gpui::test]
fn panel_headers_and_tabs_show_their_panels_icons(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    cx.dispatch_action(NewTerminal);
    cx.dispatch_action(NewReview);
    cx.run_until_parked();
    let icons = |cx: &mut VisualTestContext, ix: usize| {
        cx.read(|cx| {
            let workspace = workspace.read(cx);
            let kinds: Vec<_> = (workspace.tab_panels(ix).into_iter())
                .map(|id| workspace.panel(id).unwrap().kind)
                .collect();
            tab_icons(&kinds)
        })
    };
    // Two terminals count once.
    assert_eq!(icons(cx, 0), [Icon::Terminal, Icon::Review]);
    let icons_bounds = cx.debug_bounds("tab-icons-0").unwrap();
    let name_bounds = cx.debug_bounds("tab-name-0").unwrap();
    // Beside the name, not drawn over it, two icons overlapping a little (16px each).
    assert!(icons_bounds.right() <= name_bounds.left());
    assert!(icons_bounds.size.width > px(16.) && icons_bounds.size.width < px(32.));
    assert_eq!(cx.read(|cx| workspace.read(cx).tab_panels(0)), [1, 2, 4]);
    for selector in [
        "panel-header-icon-1",
        "panel-header-icon-2",
        "panel-header-icon-4",
    ] {
        assert!(cx.debug_bounds(selector).is_some());
    }

    // An empty tab shows none.
    cx.dispatch_action(NewTab);
    cx.run_until_parked();
    assert!(icons(cx, 1).is_empty());
}
