use gpui::{App, Application, Bounds, Entity, WindowOptions, prelude::*, px, size};
use plex::launch::{self, Opened};
use plex::notes::{self, Notes};
use plex::paths::{PathArg, path_arg, working_dir};
use plex::state::{AppState, SaveFailed};
use plex::status::Level;
use plex::theme::{self, SettingsFile, Theme};
use plex::workspace::{AgentsDir, ConfigSource};
use plex::{Workspace, Workspaces};

fn main() {
    // Run by Claude Code for an agent panel's hook events; reports and exits, no UI.
    if std::env::args().nth(1).as_deref() == Some(plex::agent_hook::HOOK_ARG) {
        plex::agent_hook::run();
        return;
    }
    // Run by a restored Claude panel's shell: is its session still running in the background?
    if std::env::args().nth(1).as_deref() == Some(plex::agent_hook::BACKGROUND_ARG) {
        plex::agent_hook::run_background_session();
    }
    // Run by an agent's shell before Claude starts in a folder of Plex's own.
    if std::env::args().nth(1).as_deref() == Some(plex::claude_trust::TRUST_ARG) {
        plex::claude_trust::run();
        return;
    }
    // Run by Claude Code as a task lead's MCP server; answers on stdin / stdout, no UI.
    if std::env::args().nth(1).as_deref() == Some(plex::task_mcp::MCP_ARG) {
        plex::task_mcp::run();
        return;
    }

    let mut notes = Vec::new();

    // `plex <folder>`: open that folder's workspace in the session (switching to it if it's
    // already saved). `plex <file>`: only the workspace that config file describes.
    let mut folder = None;
    let mut config_file = None;
    match std::env::args().nth(1).map(|arg| path_arg(&arg)) {
        Some(Ok(PathArg::Folder(path))) => folder = Some(path),
        Some(Ok(PathArg::File(path))) => config_file = Some(path),
        Some(Err(err)) => notes.push(err),
        None => {}
    }

    let config_mode = config_file.is_some();
    // Read before the app starts, so restoring doesn't wait on the UI thread.
    let opened = match &config_file {
        Some(path) => launch::open_config(path, &mut notes),
        None => launch::open_session(&mut notes),
    };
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
    let Opened {
        saved,
        state_file,
        agents_dir,
        config,
        lock,
        linked,
    } = opened;

    Application::new()
        .with_assets(plex::icon::Assets)
        .run(move |cx: &mut App| {
            // Released when the process exits; until then another Plex can't open this data.
            let _lock = lock;
            plex::init(cx);
            cx.set_global(AgentsDir(agents_dir));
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
                            linked,
                            folder.clone().unwrap_or_else(working_dir),
                            window,
                            cx,
                        );
                        workspaces
                            .notifications()
                            .update(cx, |notifications, _| notifications.set_banners(true));
                        if let Some(folder) = folder {
                            workspaces.open_or_activate(folder, window, cx);
                        }
                        if let Some(config) = config
                            && let Some(workspace) = workspaces.workspaces().first()
                        {
                            let source = ConfigSource {
                                path: config.path,
                                workspace_dir: config.workspace_dir,
                            };
                            workspace.update(cx, |workspace, cx| workspace.set_config(source, cx));
                        }
                        // Also with a broken config: its window never shows other workspaces.
                        if config_mode {
                            workspaces.set_config_mode(cx);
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
