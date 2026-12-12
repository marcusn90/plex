//! What a launch opens: the saved session in `~/.plex` (with the config workspaces linked from
//! it), or the one workspace a config file describes; each locked for this process. No gpui.

use std::fs::File;
use std::path::{Path, PathBuf};

use crate::agent_hook;
use crate::config::{self, Config};
use crate::state::{self, AppState, WorkspaceState};

/// What a launch restores and saves to.
#[derive(Default)]
pub struct Opened {
    pub saved: Option<AppState>,
    // `None` saves nothing: another Plex has the data open, or there's nowhere to save.
    pub state_file: Option<PathBuf>,
    // Where agents' hooks write their status; `None` shows none.
    pub agents_dir: Option<PathBuf>,
    // The config the workspace came from, in config mode.
    pub config: Option<Config>,
    // Held while the app runs, so a second Plex can't open the same data.
    pub lock: Option<File>,
    // In the session: the config workspaces it links to (`WorkspaceState::config`), opened.
    pub linked: Vec<ConfigWorkspace>,
}

/// A config's workspace, opened: locked for this process, with what's saved for it.
pub struct ConfigWorkspace {
    pub config: Config,
    /// Its `state.json`, or the config's starting panels; one workspace, with the config's name
    /// and repos.
    pub saved: AppState,
    /// Held while the workspace is open.
    pub lock: File,
}

impl ConfigWorkspace {
    pub fn state_file(&self) -> PathBuf {
        self.config.workspace_dir.join("state.json")
    }
}

/// The saved session in `~/.plex` (see `open_session_in`).
pub fn open_session(notes: &mut Vec<String>) -> Opened {
    let Some(dir) = crate::paths::app_data_dir() else {
        notes.push("No home folder; the session won't be saved".into());
        return Opened::default();
    };
    open_session_in(&dir, notes)
}

/// The session saved in `dir`, locked for this process; when another Plex has it, a fresh
/// window that isn't saved. Config workspaces linked from it are opened too; a link whose
/// config is gone is dropped, one that can't be opened now stays for the next launch.
pub fn open_session_in(dir: &Path, notes: &mut Vec<String>) -> Opened {
    let lock = match config::lock_dir(dir, "the Plex session") {
        Ok(lock) => lock,
        Err(err) => {
            notes.push(format!("{err}; this window starts fresh and isn't saved"));
            return Opened::default();
        }
    };
    let state_file = dir.join("state.json");
    let (mut saved, load_notes) = state::load(&state_file);
    notes.extend(load_notes);
    let agents_dir = dir.join("agents");
    // No agent runs yet, and restored ones' hooks write their files anew.
    agent_hook::remove_leftovers(&agents_dir);
    let mut linked = Vec::new();
    if let Some(saved) = &mut saved {
        saved.workspaces.retain(|workspace| {
            let Some(path) = &workspace.config else {
                return true;
            };
            match open_config_workspace(path, notes) {
                Ok(opened) => {
                    linked.push(opened);
                    true
                }
                Err(_) if !path.exists() => {
                    let text = format!(
                        "Config {} is gone; its workspace was closed",
                        path.display()
                    );
                    notes.push(text);
                    false
                }
                Err(err) => {
                    notes.push(format!("{err}; its workspace isn't shown this time"));
                    true
                }
            }
        });
    }
    Opened {
        saved,
        state_file: Some(state_file),
        agents_dir: Some(agents_dir),
        config: None,
        lock: Some(lock),
        linked,
    }
}

/// The workspace config `path` describes, restored from its `ws-<id>/state.json` (or its
/// starting panels) and locked for this process. When it can't be used, an empty workspace
/// named after the file that isn't saved.
pub fn open_config(path: &Path, notes: &mut Vec<String>) -> Opened {
    match open_config_workspace(path, notes) {
        Ok(opened) => Opened {
            state_file: Some(opened.state_file()),
            agents_dir: Some(opened.config.agents_dir()),
            saved: Some(opened.saved),
            config: Some(opened.config),
            lock: Some(opened.lock),
            linked: Vec::new(),
        },
        Err(err) => {
            notes.push(format!("{err}; nothing is saved"));
            let workspace = WorkspaceState {
                name: config::default_name(path),
                expanded: true,
                ..WorkspaceState::default()
            };
            Opened {
                saved: Some(AppState {
                    workspaces: vec![workspace],
                    ..AppState::default()
                }),
                ..Opened::default()
            }
        }
    }
}

/// Reads the config at `path` and opens its workspace (see `open_loaded`); its warnings go to
/// `notes`.
pub fn open_config_workspace(
    path: &Path,
    notes: &mut Vec<String>,
) -> Result<ConfigWorkspace, String> {
    let (config, warnings) = config::load(path)?;
    notes.extend(warnings);
    open_loaded(config, notes)
}

/// Opens `config`'s data folder, locked for this process, and reads what's saved there;
/// problems reading it go to `notes`. Errors when another Plex has it or it can't be used.
pub fn open_loaded(config: Config, notes: &mut Vec<String>) -> Result<ConfigWorkspace, String> {
    let lock = config::open_data_dir(&config)?;
    let (saved, load_notes) = state::load(&config.workspace_dir.join("state.json"));
    notes.extend(load_notes);
    // Only this process can hold the lock, so these are leftovers of an earlier run.
    agent_hook::remove_leftovers(&config.agents_dir());

    // The config decides the workspace's name and repos; the rest comes from the saved state.
    let mut saved = saved.unwrap_or_default();
    saved.workspaces.truncate(1);
    match saved.workspaces.first_mut() {
        Some(workspace) => {
            workspace.name = config.name.clone();
            workspace.repos = config.repos.clone();
        }
        None => saved.workspaces.push(config.initial_state()),
    }
    Ok(ConfigWorkspace {
        config,
        saved,
        lock,
    })
}
