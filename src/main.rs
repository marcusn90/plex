use gpui::{App, Application, Bounds, Entity, WindowOptions, prelude::*, px, size};
use plex::notes::{self, Notes};
use plex::paths::{folder_arg, working_dir};
use plex::state::{self, AppState, SaveFailed};
use plex::status::Level;
use plex::theme::{self, SettingsFile, Theme};
use plex::{Workspace, Workspaces};

fn main() {
    // Run by Claude Code for an agent panel's hook events; reports and exits, no UI.
    if std::env::args().nth(1).as_deref() == Some(plex::agent_hook::HOOK_ARG) {
        plex::agent_hook::run();
        return;
    }

    // `plex <path>`: open that folder's workspace (switching to it if it's already saved).
    let (folder, mut notes) = match std::env::args().nth(1) {
        Some(arg) => match folder_arg(&arg) {
            Ok(path) => (Some(path), Vec::new()),
            Err(err) => (None, vec![err]),
        },
        None => (None, Vec::new()),
    };

    notes.extend(plex::paths::move_old_app_data());

    // Read before the app starts, so restoring doesn't wait on the UI thread.
    let state_file = state::default_path();
    let (saved, load_notes) = match &state_file {
        Some(path) => state::load(path),
        None => (
            None,
            vec!["No home folder; the session won't be saved".into()],
        ),
    };
    notes.extend(load_notes);
    let settings_file = theme::default_path();
    let (saved_theme, theme_notes) = match &settings_file {
        Some(path) => theme::load(path),
        None => (Theme::default(), Vec::new()),
    };
    notes.extend(theme_notes);
    let notes_file = notes::default_path();
    let (saved_notes, notes_problems) = match &notes_file {
        Some(path) => notes::load(path),
        None => (Vec::new(), Vec::new()),
    };
    notes.extend(notes_problems);

    // No agent runs yet, and restored ones' hooks write their files anew.
    if let Some(dir) = plex::agent_hook::events_dir() {
        plex::agent_hook::remove_leftovers(&dir);
    }

    Application::new()
        .with_assets(plex::icon::Assets)
        .run(move |cx: &mut App| {
            plex::init(cx);
            cx.set_global(saved_theme);
            let saved_notes = cx.new(|cx| Notes::new(saved_notes, notes_file, cx));
            Notes::set_global(saved_notes.clone(), cx);
            let settings = settings_file.map(|path| SettingsFile::start(path, cx));

            // A window saved on a display that's no longer connected opens centered instead.
            let window_bounds = saved
                .as_ref()
                .and_then(|state| state.window.as_ref())
                .filter(|window| {
                    cx.displays()
                        .iter()
                        .any(|display| display.bounds().intersects(&window.bounds))
                })
                .map(|window| window.window_bounds())
                .unwrap_or_else(|| {
                    let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
                    gpui::WindowBounds::Windowed(bounds)
                });
            cx.open_window(
                WindowOptions {
                    window_bounds: Some(window_bounds),
                    ..Default::default()
                },
                |window, cx| {
                    cx.new(|cx| {
                        let saved = saved.unwrap_or_else(AppState::default);
                        let mut workspaces = Workspaces::restore(
                            Workspace::with_claude,
                            &saved,
                            folder.clone().unwrap_or_else(working_dir),
                            window,
                            cx,
                        );
                        if let Some(folder) = folder {
                            workspaces.open_or_activate(folder, window, cx);
                        }
                        for note in notes {
                            workspaces.report(Level::Warning, note, cx);
                        }
                        if let Some(path) = state_file {
                            workspaces.save_to(path, window, cx);
                        }
                        cx.subscribe(&saved_notes, show_save_failed).detach();
                        if let Some(settings) = &settings {
                            cx.subscribe(settings, show_save_failed).detach();
                        }
                        workspaces
                    })
                },
            )
            .expect("failed to open main window");
            cx.activate(true);
        });
}

/// Shows a failed write of the notes or settings in the status bar.
fn show_save_failed<E>(
    this: &mut Workspaces,
    _: Entity<E>,
    event: &SaveFailed,
    cx: &mut gpui::Context<Workspaces>,
) {
    this.report(Level::Error, event.0.clone(), cx);
}
