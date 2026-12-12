use std::path::PathBuf;

use gpui::{App, Application, Bounds, Context, WindowOptions, prelude::*, px, size};
use plex::notes::{self, Notes, SaveFailed};
use plex::state::{self, AppState};
use plex::status::Level;
use plex::theme::{self, Theme};
use plex::workspace::{app_dir, folder_arg};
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
                            folder.clone().unwrap_or_else(app_dir),
                            window,
                            cx,
                        );
                        if let Some(folder) = folder {
                            workspaces.open_or_activate(folder, window, cx);
                        }
                        workspaces.messages().clone().update(cx, |messages, cx| {
                            for note in notes {
                                messages.push(Level::Warning, None, note, cx);
                            }
                        });
                        if let Some(path) = state_file {
                            workspaces.save_to(path, window, cx);
                        }
                        if let Some(path) = settings_file {
                            save_settings(path, saved_theme, cx);
                        }
                        cx.subscribe(&saved_notes, |this, _, event: &SaveFailed, cx| {
                            let text = event.0.clone();
                            this.messages().clone().update(cx, |messages, cx| {
                                messages.push(Level::Error, None, text, cx)
                            });
                        })
                        .detach();
                        workspaces
                    })
                },
            )
            .expect("failed to open main window");
            cx.activate(true);
        });
}

/// Writes the theme to `path` in the background whenever the settings panel changes it; a
/// failure goes to the status bar.
fn save_settings(path: PathBuf, saved: Theme, cx: &mut Context<Workspaces>) {
    // Only on real changes, so setting the theme at startup doesn't rewrite the file.
    let mut written = theme::to_json(&saved);
    cx.observe_global::<Theme>(move |_, cx| {
        let json = theme::to_json(&Theme::get(cx));
        if json == written {
            return;
        }
        written = json.clone();
        let path = path.clone();
        let save = cx.background_spawn(async move { state::save(&path, &json) });
        cx.spawn(async move |this, cx| {
            if let Err(err) = save.await {
                let text = format!("Couldn't save settings: {err}");
                let _ = this.update(cx, |this, cx| {
                    let messages = this.messages().clone();
                    messages.update(cx, |messages, cx| {
                        messages.push(Level::Error, None, text, cx)
                    });
                });
            }
        })
        .detach();
    })
    .detach();
}
