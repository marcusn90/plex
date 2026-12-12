//! What a launch opens: the saved session in `~/.plex`, or the one workspace a config file
//! describes; either locked for this process. No gpui.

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
}

/// The saved session in `~/.plex`, locked for this process; when another Plex has it, a fresh
/// window that isn't saved.
pub fn open_session(notes: &mut Vec<String>) -> Opened {
    let Some(dir) = crate::paths::app_data_dir() else {
        notes.push("No home folder; the session won't be saved".into());
        return Opened::default();
    };
    let lock = match config::lock_dir(&dir) {
        Ok(lock) => lock,
        Err(err) => {
            notes.push(format!("{err}; this window starts fresh and isn't saved"));
            return Opened::default();
        }
    };
    let state_file = dir.join("state.json");
    let (saved, load_notes) = state::load(&state_file);
    notes.extend(load_notes);
    let agents_dir = agent_hook::events_dir();
    // No agent runs yet, and restored ones' hooks write their files anew.
    if let Some(dir) = &agents_dir {
        agent_hook::remove_leftovers(dir);
    }
    Opened {
        saved,
        state_file: Some(state_file),
        agents_dir,
        config: None,
        lock: Some(lock),
    }
}

/// The workspace config `path` describes, restored from its `ws-<id>/state.json` (or its
/// starting panels) and locked for this process. When it can't be used, an empty workspace
/// named after the file that isn't saved.
pub fn open_config(path: &Path, notes: &mut Vec<String>) -> Opened {
    let unsaved = |notes: &mut Vec<String>, err: String| {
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
    };
    let (config, warnings) = match config::load(path) {
        Ok(loaded) => loaded,
        Err(err) => return unsaved(notes, err),
    };
    notes.extend(warnings);
    let lock = match config::open_data_dir(&config) {
        Ok(lock) => lock,
        Err(err) => return unsaved(notes, err),
    };
    let state_file = config.workspace_dir.join("state.json");
    let (saved, load_notes) = state::load(&state_file);
    notes.extend(load_notes);
    let agents_dir = config.workspace_dir.join("agents");
    // Only this process can hold the lock, so these are leftovers of an earlier run.
    agent_hook::remove_leftovers(&agents_dir);

    // The config decides the workspace's name and repos; the rest comes from the saved state.
    let mut saved = saved.unwrap_or_default();
    match saved.workspaces.first_mut() {
        Some(workspace) => {
            workspace.name = config.name.clone();
            workspace.repos = config.repos.clone();
        }
        None => saved.workspaces.push(config.initial_state()),
    }
    Opened {
        saved: Some(saved),
        state_file: Some(state_file),
        agents_dir: Some(agents_dir),
        config: Some(config),
        lock: Some(lock),
    }
}
