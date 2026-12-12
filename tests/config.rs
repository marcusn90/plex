//! Opening a workspace config (`plex x.plex.json`): the one workspace it describes, saved in its
//! own `ws-<id>/` folder and locked against a second Plex.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Entity, TestAppContext, VisualTestContext};
use plex::launch::{self, Opened};
use plex::panel::PanelType;
use plex::paths::{home_relative, working_dir};
use plex::state::{self, SAVE_DELAY};
use plex::workspace::{ConfigSource, NewTerminal};
use plex::{Workspace, Workspaces};

// Fresh empty dir per test (canonical, so it compares equal to resolved paths); removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-config-{}-{n}", std::process::id()));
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

// Two repos and a config for them in `setups/`, with a terminal in each repo.
fn demo(dir: &Path) -> PathBuf {
    for repo in ["demo/server", "demo/ui"] {
        std::fs::create_dir_all(dir.join(repo)).unwrap();
    }
    std::fs::create_dir_all(dir.join("setups")).unwrap();
    let path = dir.join("setups/todo.plex.json");
    std::fs::write(
        &path,
        r#"{
            "version": 1,
            "id": "todo-k3f9",
            "name": "Todo demo",
            "repos": ["../demo/server", "../demo/ui"],
            "panels": [
                { "kind": "terminal" },
                { "kind": "terminal", "repo": "../demo/ui" }
            ]
        }"#,
    )
    .unwrap();
    path
}

// What `main` does with a launch: restore its state, mark the config workspace, save.
fn open_window<'a>(
    opened: &Opened,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspaces>, &'a mut VisualTestContext) {
    cx.update(plex::init);
    let saved = opened.saved.clone().unwrap_or_default();
    let config = opened.config.as_ref().map(|config| ConfigSource {
        path: config.path.clone(),
        workspace_dir: config.workspace_dir.clone(),
    });
    let state_file = opened.state_file.clone();
    let (workspaces, cx) = cx.add_window_view(move |window, cx| {
        let mut workspaces =
            Workspaces::restore(Workspace::with_shell, &saved, working_dir(), window, cx);
        if let Some(source) = config {
            let workspace = workspaces.workspaces()[0].clone();
            workspace.update(cx, |workspace, cx| workspace.set_config(source, cx));
        }
        if let Some(path) = state_file {
            workspaces.save_to(path, window, cx);
        }
        workspaces
    });
    cx.run_until_parked();
    (workspaces, cx)
}

fn first(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> Entity<Workspace> {
    cx.read(|cx| workspaces.read(cx).workspaces()[0].clone())
}

#[gpui::test]
fn config_opens_its_workspace_and_saves_it_in_its_own_folder(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let mut notes = Vec::new();
    let opened = launch::open_config(&path, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let ws_dir = dir.0.join("setups/.plex/ws-todo-k3f9");
    assert_eq!(opened.state_file, Some(ws_dir.join("state.json")));
    assert_eq!(opened.agents_dir, Some(ws_dir.join("agents")));
    assert!(dir.0.join("setups/.plex/.gitignore").exists());

    // Nothing saved yet: the config's starting panels, one terminal per repo.
    let (workspaces, cx) = open_window(&opened, cx);
    assert_eq!(cx.read(|cx| workspaces.read(cx).workspaces().len()), 1);
    let workspace = first(&workspaces, cx);
    let (name, repos, dirs) = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let repos: Vec<_> = workspace
            .repos()
            .iter()
            .map(|repo| repo.root().to_path_buf())
            .collect();
        let dirs: Vec<_> = workspace
            .panels()
            .iter()
            .map(|panel| (panel.kind, panel.dir.clone()))
            .collect();
        (workspace.name().to_string(), repos, dirs)
    });
    assert_eq!(name, "Todo demo");
    let (server, ui) = (dir.0.join("demo/server"), dir.0.join("demo/ui"));
    assert_eq!(repos, [server.clone(), ui.clone()]);
    assert_eq!(
        dirs,
        [(PanelType::Terminal, server), (PanelType::Terminal, ui)]
    );

    // The title bar names the config instead of the folders.
    assert!(cx.debug_bounds("workspace-source").is_some());
    let source = cx.read(|cx| {
        workspace
            .read(cx)
            .config()
            .map(|config| config.path.clone())
    });
    assert_eq!(
        source.as_deref(),
        Some(path.canonicalize().unwrap().as_path())
    );
    assert!(home_relative(&path).ends_with("setups/todo.plex.json"));

    // Changes go to the workspace's own state file.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let (saved, problems) = state::load(&ws_dir.join("state.json"));
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(saved.unwrap().workspaces[0].panels.len(), 3);

    // Opened again, the saved state wins over the config's panels; the config still names it.
    drop(opened);
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.replace("Todo demo", "Todo")).unwrap();
    let reopened = launch::open_config(&path, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let workspace = &reopened.saved.as_ref().unwrap().workspaces[0];
    assert_eq!(workspace.name, "Todo");
    assert_eq!(workspace.panels.len(), 3);
}

#[test]
fn a_config_open_in_another_plex_isnt_opened_or_saved() {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let mut notes = Vec::new();
    let first = launch::open_config(&path, &mut notes);
    assert!(first.lock.is_some());

    let second = launch::open_config(&path, &mut notes);
    assert!(notes[0].contains("another Plex"), "{notes:?}");
    assert_eq!(second.state_file, None);
    assert_eq!(second.agents_dir, None);
    // An empty workspace named after the file, so the window says what it was for.
    let workspace = &second.saved.as_ref().unwrap().workspaces[0];
    assert_eq!(workspace.name, "todo");
    assert!(workspace.panels.is_empty());
}

#[test]
fn a_broken_config_opens_nothing_and_isnt_touched() {
    let dir = TempDir::new();
    let path = dir.0.join("broken.plex.json");
    std::fs::write(&path, r#"{ "version": 1, "id": "../x", "repos": [] }"#).unwrap();
    let mut notes = Vec::new();
    let opened = launch::open_config(&path, &mut notes);
    assert!(notes[0].contains("\"id\""), "{notes:?}");
    assert_eq!(opened.state_file, None);
    assert_eq!(opened.saved.unwrap().workspaces[0].name, "broken");
    // No data folder made, and the config is left as it was.
    assert!(!dir.0.join(".plex").exists());
    assert_eq!(
        std::fs::read_to_string(&path).unwrap(),
        r#"{ "version": 1, "id": "../x", "repos": [] }"#
    );
}

#[test]
fn configs_sharing_a_folder_keep_separate_data_and_keep_it_when_renamed() {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let other = dir.0.join("setups/other.plex.json");
    std::fs::write(&other, r#"{ "version": 1, "id": "other", "repos": [] }"#).unwrap();
    let mut notes = Vec::new();
    let a = launch::open_config(&path, &mut notes);
    let b = launch::open_config(&other, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    assert_ne!(a.state_file, b.state_file);
    drop((a, b));

    // The id, not the file name, picks the folder.
    let renamed = dir.0.join("setups/renamed.plex.json");
    std::fs::rename(&path, &renamed).unwrap();
    let opened = launch::open_config(&renamed, &mut notes);
    assert_eq!(
        opened.state_file,
        Some(dir.0.join("setups/.plex/ws-todo-k3f9/state.json"))
    );
}

#[gpui::test]
fn session_workspace_title_says_session(cx: &mut TestAppContext) {
    let (workspaces, cx) = open_window(&Opened::default(), cx);
    let workspace = first(&workspaces, cx);
    assert!(cx.debug_bounds("workspace-source").is_some());
    assert!(cx.read(|cx| workspace.read(cx).config().is_none()));
}
