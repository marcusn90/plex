//! A workspace opened from a config file (`config.rs`): its source in the title bar, saving
//! itself in the config's data folder when it's in the session window, writing its repos back
//! to the config, reloading the config.

use std::path::PathBuf;

use gpui::{App, AppContext, Context, Entity, Window};

use super::Workspace;
use crate::config::{self, Config, Lock};
use crate::launch::ConfigWorkspace;
use crate::state::{self, AppState, JsonFile, Saved};
use crate::status::{Level, Messages};

/// The config file a workspace was opened from, shown in its title bar.
pub struct ConfigSource {
    pub path: PathBuf,
    // `<data_dir>/ws-<id>`, where it's saved.
    pub workspace_dir: PathBuf,
}

/// A config workspace's `state.json`, which it writes itself while in the session window (the
/// session saves only a link to the config).
pub(super) struct OwnFile {
    file: JsonFile,
    // The rest of what's saved there (window, sidebar, zoom of a launch with the config), kept.
    frame: AppState,
    // Held while the workspace is open, so a second Plex can't open it too.
    _lock: Lock,
}

impl Workspace {
    /// The workspace of a config opened in the session window (at launch or with "Open
    /// config…"), restored from what's saved for it and saving itself there from now on.
    pub fn from_config(
        opened: ConfigWorkspace,
        messages: Entity<Messages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let state = opened.saved.workspaces.first().cloned().unwrap_or_default();
        let mut workspace = Self::empty(state.name.clone(), state.repos.clone(), messages, cx);
        // Before the panels: a Claude panel is told its status file when it starts.
        workspace.agents_dir = Some(opened.config.agents_dir());
        workspace.restore_panels(&state, window, cx);
        workspace.link_config(opened, cx);
        workspace
    }

    /// Makes this the workspace of `opened`'s config, saving itself in its data folder from now
    /// on. Agents already running keep reporting to the folder they started with.
    pub fn link_config(&mut self, opened: ConfigWorkspace, cx: &mut Context<Self>) {
        let file = JsonFile::new(opened.state_file(), None);
        self.config = Some(ConfigSource {
            path: opened.config.path,
            workspace_dir: opened.config.workspace_dir,
        });
        self.own_file = Some(OwnFile {
            file,
            frame: AppState {
                workspaces: Vec::new(),
                ..opened.saved
            },
            _lock: opened.lock,
        });
        cx.observe_self(|this, cx| this.schedule_save(cx)).detach();
        Self::save_on_quit(cx);
        // Saved right away, so a workspace just saved as a config has its state there.
        self.schedule_save(cx);
        cx.notify();
    }

    /// Marks this workspace as opened from a config file in config mode, where the window
    /// saves it.
    pub fn set_config(&mut self, config: ConfigSource, cx: &mut Context<Self>) {
        self.config = Some(config);
        cx.notify();
    }

    pub fn config(&self) -> Option<&ConfigSource> {
        self.config.as_ref()
    }

    /// Whether it saves itself in its config's data folder (a config workspace in the session
    /// window).
    pub fn saves_itself(&self) -> bool {
        self.own_file.is_some()
    }

    /// Re-reads its config file: a new name and added or removed repos apply (a removed repo's
    /// panels close); the starting panels don't, as the workspace has its own by now.
    pub fn reload_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = &self.config else {
            return;
        };
        let path = source.path.clone();
        let loaded = cx.background_spawn(async move { config::load(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let loaded = loaded.await;
            let _ = this.update_in(cx, |this, window, cx| this.apply_config(loaded, window, cx));
        })
        .detach();
    }

    /// Writes the workspace's repos into its config file (`config::write_repos`), after the
    /// user added or removed one; nothing for a session workspace.
    pub(super) fn write_config_repos(&mut self, cx: &mut Context<Self>) {
        let Some(source) = &self.config else {
            return;
        };
        let path = source.path.clone();
        let repos: Vec<PathBuf> = self
            .repos
            .iter()
            .map(|repo| repo.root().to_path_buf())
            .collect();
        let write = cx.background_spawn(async move { config::write_repos(&path, &repos) });
        cx.spawn(async move |this, cx| {
            if let Err(err) = write.await {
                let _ = this.update(cx, |this, cx| this.report(Level::Error, err, cx));
            }
        })
        .detach();
    }

    fn apply_config(
        &mut self,
        loaded: Result<(Config, Vec<String>), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (config, warnings) = match loaded {
            Ok(loaded) => loaded,
            Err(err) => {
                self.report(Level::Error, err, cx);
                return;
            }
        };
        for warning in warnings {
            self.report(Level::Warning, warning, cx);
        }
        // Another id or data_dir is another workspace's saved data, which needs its own lock.
        if self
            .config
            .as_ref()
            .is_some_and(|source| source.workspace_dir != config.workspace_dir)
        {
            let text = format!(
                "The config now saves in {}; close this workspace and open the config again \
                 to use it",
                config.workspace_dir.display()
            );
            self.report(Level::Warning, text, cx);
            return;
        }
        self.name = config.name;
        let current: Vec<PathBuf> = self
            .repos
            .iter()
            .map(|repo| repo.root().to_path_buf())
            .collect();
        for root in current.iter().filter(|root| !config.repos.contains(root)) {
            self.remove_repo(root, window, cx);
        }
        for root in config.repos.iter().filter(|root| !current.contains(root)) {
            self.add_repo(root.clone(), cx);
        }
        // In the config's order.
        self.repos.sort_by_key(|repo| {
            config
                .repos
                .iter()
                .position(|root| root == repo.root())
                .unwrap_or(usize::MAX)
        });
        let text = format!("Reloaded {}", config.path.display());
        self.report(Level::Info, text, cx);
        cx.notify();
    }
}

impl Saved for Workspace {
    fn file(&mut self) -> Option<&mut JsonFile> {
        Some(&mut self.own_file.as_mut()?.file)
    }

    fn to_json(&self, cx: &App) -> serde_json::Result<String> {
        let frame = self
            .own_file
            .as_ref()
            .map(|own| own.frame.clone())
            .unwrap_or_default();
        let state = AppState {
            version: state::VERSION,
            workspaces: vec![self.snapshot(cx)],
            ..frame
        };
        serde_json::to_string_pretty(&state)
    }

    fn save_failed(&mut self, err: String, cx: &mut Context<Self>) {
        let text = format!("Failed to save workspace {}: {err}", self.name);
        self.report(Level::Error, text, cx);
    }
}
