use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Entity, Focusable, Modifiers, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::settings_view::SettingsView;
use plex::state::SAVE_DELAY;
use plex::theme::{self, SettingsFile, Theme};
use plex::workspace::OpenSettings;

// Fresh empty dir per test; removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("settings-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, cx)
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn settings_views(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<Entity<SettingsView>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .filter_map(|panel| panel.view.clone().downcast::<SettingsView>().ok())
            .collect()
    })
}

fn open_settings(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Entity<SettingsView> {
    cx.dispatch_action(OpenSettings);
    cx.run_until_parked();
    settings_views(workspace, cx)
        .pop()
        .expect("settings panel open")
}

// Replaces the text in `key`'s hex box with `text`, as typed.
fn type_color(view: &Entity<SettingsView>, key: &str, text: &str, cx: &mut VisualTestContext) {
    let input = cx.read(|cx| view.read(cx).input(key).unwrap().clone());
    cx.update(|window, cx| window.focus(&input.focus_handle(cx)));
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input(text);
    cx.run_until_parked();
}

fn input_text(view: &Entity<SettingsView>, key: &str, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| {
        view.read(cx)
            .input(key)
            .unwrap()
            .read(cx)
            .text()
            .to_string()
    })
}

#[gpui::test]
fn opens_once_with_every_color(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let view = open_settings(&workspace, cx);

    assert!(cx.debug_bounds("settings").is_some());
    // Rows are drawn for the first and last colors, each with its current value.
    assert!(cx.debug_bounds("settings-color-text").is_some());
    assert!(cx.debug_bounds("settings-swatch-text").is_some());
    let last = theme::COLORS.last().unwrap().key;
    assert!(view.read_with(cx, |view, _| view.input(last).is_some()));
    assert_eq!(input_text(&view, "background", cx), "#1e1e1e");

    // Opening again focuses the same panel instead of adding one.
    cx.dispatch_action(OpenSettings);
    cx.run_until_parked();
    assert_eq!(settings_views(&workspace, cx).len(), 1);
    let kind = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let id = workspace.active_panel().unwrap();
        workspace.panel_kind(workspace.panel(id).unwrap())
    });
    assert_eq!(kind, "Settings");
}

#[gpui::test]
fn opens_from_the_workspace_menu(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    click(cx, "workspace-menu-button");
    click(cx, "workspace-menu-settings");
    assert_eq!(settings_views(&workspace, cx).len(), 1);
}

#[gpui::test]
fn typing_a_color_changes_the_theme(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let view = open_settings(&workspace, cx);

    type_color(&view, "background", "#FFAA00", cx);
    assert_eq!(cx.read(Theme::get).background, 0xffaa00);
    assert!(!view.read_with(cx, |view, _| view.is_invalid("background")));
    assert!(cx.debug_bounds("settings-reset-background").is_some());

    // Not a color (yet): marked, and the theme keeps the last good value.
    type_color(&view, "background", "#12", cx);
    assert!(view.read_with(cx, |view, _| view.is_invalid("background")));
    assert_eq!(cx.read(Theme::get).background, 0xffaa00);

    // Reset brings back the default, replacing the half-typed text too.
    click(cx, "settings-reset-background");
    assert_eq!(cx.read(Theme::get).background, Theme::default().background);
    assert_eq!(input_text(&view, "background", cx), "#1e1e1e");
    assert!(!view.read_with(cx, |view, _| view.is_invalid("background")));
}

#[gpui::test]
fn reset_all_restores_every_default(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let view = open_settings(&workspace, cx);
    type_color(&view, "text", "#000000", cx);
    type_color(&view, "ansi_red", "#00ff00", cx);
    assert_eq!(cx.read(Theme::get).ansi[1], 0x00ff00);

    click(cx, "settings-reset-all");
    assert_eq!(cx.read(Theme::get), Theme::default());
    assert_eq!(input_text(&view, "text", cx), "#d4d4d4");
    assert_eq!(input_text(&view, "ansi_red", cx), "#cd3131");
}

#[gpui::test]
fn presets_replace_every_color(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let view = open_settings(&workspace, cx);
    type_color(&view, "border", "#123456", cx);

    click(cx, "settings-preset-light");
    let light = Theme::light();
    assert_eq!(cx.read(Theme::get), light);
    assert_eq!(input_text(&view, "background", cx), "#ffffff");
    assert_eq!(
        input_text(&view, "border", cx),
        theme::format_hex(light.border)
    );

    // What `main` writes on the change loads back as the light theme.
    let dir = TempDir::new();
    let path = dir.0.join("settings.json");
    plex::state::save(&path, &theme::to_json(&cx.read(Theme::get))).unwrap();
    let (loaded, notes) = theme::load(&path);
    assert_eq!(loaded, light);
    assert!(notes.is_empty(), "{notes:?}");

    click(cx, "settings-preset-dark");
    assert_eq!(cx.read(Theme::get), Theme::default());
    assert_eq!(input_text(&view, "background", cx), "#1e1e1e");
}

#[gpui::test]
fn changes_elsewhere_show_in_the_boxes(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    let view = open_settings(&workspace, cx);
    cx.update(|_, cx| {
        let mut theme = Theme::get(cx);
        theme.border = 0x101010;
        cx.set_global(theme);
    });
    cx.run_until_parked();
    assert_eq!(input_text(&view, "border", cx), "#101010");
}

#[test]
fn saved_colors_load_back() {
    let dir = TempDir::new();
    let path = dir.0.join("settings.json");
    let theme = Theme {
        diff_added_bg: 0x003300,
        terminal_cursor: 0xff00ff,
        ..Theme::default()
    };
    plex::state::save(&path, &theme::to_json(&theme)).unwrap();

    let (loaded, notes) = theme::load(&path);
    assert_eq!(loaded, theme);
    assert!(notes.is_empty(), "{notes:?}");

    // A missing file is the defaults, without a note; a broken one, with one.
    let (loaded, notes) = theme::load(&dir.0.join("missing.json"));
    assert_eq!(loaded, Theme::default());
    assert!(notes.is_empty());
    std::fs::write(&path, "{ not json").unwrap();
    let (loaded, notes) = theme::load(&path);
    assert_eq!(loaded, Theme::default());
    assert_eq!(notes.len(), 1);
    // Kept aside, so the next save doesn't overwrite what was in it.
    assert!(!path.exists());
    let broken = dir.0.join("settings.json.broken");
    assert_eq!(std::fs::read_to_string(broken).unwrap(), "{ not json");
}

#[gpui::test]
fn theme_changes_are_saved_shortly_after(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = dir.0.join("settings.json");
    cx.update(|cx| {
        plex::init(cx);
        SettingsFile::start(path.clone(), cx);
    });
    cx.run_until_parked();
    // The theme set at startup isn't written.
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    assert!(!path.exists());

    for color in [0x101010, 0x202020] {
        cx.update(|cx| {
            let mut theme = Theme::get(cx);
            theme.border = color;
            cx.set_global(theme);
        });
    }
    cx.run_until_parked();
    // Debounced: nothing written yet, then the last change.
    assert!(!path.exists());
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let (loaded, notes) = theme::load(&path);
    assert!(notes.is_empty(), "{notes:?}");
    assert_eq!(loaded.border, 0x202020);
}

#[test]
fn settings_from_a_newer_plex_are_moved_aside() {
    let dir = TempDir::new();
    let path = dir.0.join("settings.json");
    let newer = format!(r#"{{"version": {}, "colors": 7}}"#, theme::VERSION + 1);
    std::fs::write(&path, &newer).unwrap();
    let (loaded, notes) = theme::load(&path);
    assert_eq!(loaded, Theme::default());
    assert!(notes[0].contains("newer"), "{notes:?}");
    let aside = dir.0.join("settings.json.newer");
    assert_eq!(std::fs::read_to_string(aside).unwrap(), newer);
}
