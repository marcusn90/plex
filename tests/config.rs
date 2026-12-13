//! Opening a workspace config (`plex x.plex.json`): the one workspace it describes, saved in its
//! own `ws-<id>/` folder and locked against a second Plex.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use plex::launch::{self, Opened};
use plex::layout::Layout;
use plex::panel::PanelType;
use plex::paths::{home_relative, working_dir};
use plex::state::{self, AppState, SAVE_DELAY, WorkspaceState};
use plex::workspace::{ConfigSource, NewTerminal};
use plex::workspaces::{ActivateWorkspace, NewWorkspace};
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

// What `main` does with a launch: restore its state (with the configs it links to), mark the
// config workspace, save.
fn open_window<'a>(
    opened: &mut Opened,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspaces>, &'a mut VisualTestContext) {
    cx.update(plex::init);
    let saved = opened.saved.clone().unwrap_or_default();
    let linked = std::mem::take(&mut opened.linked);
    let config = opened.config.as_ref().map(|config| ConfigSource {
        path: config.path.clone(),
        workspace_dir: config.workspace_dir.clone(),
    });
    let state_file = opened.state_file.clone();
    let (workspaces, cx) = cx.add_window_view(move |window, cx| {
        let mut workspaces = Workspaces::restore(
            Workspace::with_shell,
            &saved,
            linked,
            working_dir(),
            window,
            cx,
        );
        if let Some(source) = config {
            let workspace = workspaces.workspaces()[0].clone();
            workspace.update(cx, |workspace, cx| workspace.set_config(source, cx));
            workspaces.set_config_mode(cx);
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
    nth(workspaces, 0, cx)
}

fn nth(
    workspaces: &Entity<Workspaces>,
    ix: usize,
    cx: &mut VisualTestContext,
) -> Entity<Workspace> {
    cx.read(|cx| workspaces.read(cx).workspaces()[ix].clone())
}

fn count_and_active(workspaces: &Entity<Workspaces>, cx: &mut VisualTestContext) -> (usize, usize) {
    cx.read(|cx| {
        let workspaces = workspaces.read(cx);
        (workspaces.workspaces().len(), workspaces.active())
    })
}

fn repos(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<PathBuf> {
    cx.read(|cx| {
        let workspace = workspace.read(cx);
        workspace
            .repos()
            .iter()
            .map(|repo| repo.root().to_path_buf())
            .collect()
    })
}

// What "Open config…" does once a file is picked (the test platform has no file picker).
fn open_config(workspaces: &Entity<Workspaces>, path: &Path, cx: &mut VisualTestContext) {
    let path = path.to_path_buf();
    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.open_config(path, window, cx)
    });
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn wait_for_save(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
}

#[gpui::test]
fn config_opens_its_workspace_and_saves_it_in_its_own_folder(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let mut notes = Vec::new();
    let mut opened = launch::open_config(&path, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let ws_dir = dir.0.join("setups/.plex/ws-todo-k3f9");
    assert_eq!(opened.state_file, Some(ws_dir.join("state.json")));
    assert_eq!(opened.agents_dir, Some(ws_dir.join("agents")));
    assert!(dir.0.join("setups/.plex/.gitignore").exists());

    // Nothing saved yet: the config's starting panels, one terminal per repo.
    let (workspaces, cx) = open_window(&mut opened, cx);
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
fn a_config_starts_with_one_tab_and_its_state_from_before_tabs_loads_as_one() {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let mut notes = Vec::new();
    let opened = launch::open_config(&path, &mut notes);
    let workspace = &opened.saved.as_ref().unwrap().workspaces[0];
    let names: Vec<_> = workspace.tabs.iter().map(|tab| tab.name.as_str()).collect();
    assert_eq!(names, ["Tab 1"]);
    assert!(workspace.tabs[0].layout.is_some());
    drop(opened);

    // Saved by a Plex from before tabs: one layout.
    let ws_dir = dir.0.join("setups/.plex/ws-todo-k3f9");
    let old = r#"{"version": 6, "workspaces": [{"name": "Todo",
        "panels": [{"id": 4, "kind": "notes"}], "layout": {"Panel": 4}}]}"#;
    std::fs::write(ws_dir.join("state.json"), old).unwrap();
    let opened = launch::open_config(&path, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let workspace = &opened.saved.as_ref().unwrap().workspaces[0];
    assert_eq!(workspace.tabs.len(), 1);
    assert_eq!(workspace.tabs[0].name, "Tab 1");
    assert_eq!(workspace.tabs[0].layout, Some(Layout::Panel(4)));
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
    let (workspaces, cx) = open_window(&mut Opened::default(), cx);
    let workspace = first(&workspaces, cx);
    assert!(cx.debug_bounds("workspace-source").is_some());
    assert!(cx.read(|cx| workspace.read(cx).config().is_none()));
}

#[gpui::test]
fn a_config_opened_in_the_session_is_linked_and_saves_itself(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = demo(&dir.0).canonicalize().unwrap();
    let session = dir.0.join("session");
    let ws_dir = dir.0.join("setups/.plex/ws-todo-k3f9");
    let mut notes = Vec::new();
    let mut opened = launch::open_session_in(&session, &mut notes);
    assert!(notes.is_empty(), "{notes:?}");
    let (workspaces, cx) = open_window(&mut opened, cx);

    open_config(&workspaces, &path, cx);
    assert_eq!(count_and_active(&workspaces, cx), (2, 1));
    let linked = nth(&workspaces, 1, cx);
    let (name, panels, saves_itself) = cx.read(|cx| {
        let workspace = linked.read(cx);
        (
            workspace.name().to_string(),
            workspace.panels().len(),
            workspace.saves_itself(),
        )
    });
    assert_eq!(
        (name.as_str(), panels, saves_itself),
        ("Todo demo", 2, true)
    );
    // Held only by the window, so closing it below lets it go.
    drop(linked);

    // Opening it again switches to it.
    cx.dispatch_action(ActivateWorkspace(1));
    open_config(&workspaces, &path, cx);
    assert_eq!(count_and_active(&workspaces, cx), (2, 1));

    // The session keeps only the link; the workspace is saved with its config.
    cx.dispatch_action(NewTerminal);
    wait_for_save(cx);
    let (saved, problems) = state::load(&session.join("state.json"));
    assert!(problems.is_empty(), "{problems:?}");
    let link = &saved.unwrap().workspaces[1];
    assert_eq!(link.config.as_deref(), Some(path.as_path()));
    assert!(link.panels.is_empty() && link.repos.is_empty());
    let (own, _) = state::load(&ws_dir.join("state.json"));
    assert_eq!(own.unwrap().workspaces[0].panels.len(), 3);

    // While it's open here, another Plex can't open it; its session keeps the link for later.
    drop(opened.lock.take());
    let mut notes = Vec::new();
    let next = launch::open_session_in(&session, &mut notes);
    assert!(notes[0].contains("another Plex"), "{notes:?}");
    assert!(next.linked.is_empty());
    assert_eq!(next.saved.as_ref().unwrap().workspaces.len(), 2);
    drop(next);

    // Closing it saves it and lets it go.
    cx.simulate_keystrokes("cmd-shift-w");
    let (_, detail) = cx.pending_prompt().expect("close asks first");
    assert!(detail.contains("stays saved"), "{detail}");
    cx.simulate_prompt_answer("Close");
    wait_for_save(cx);
    assert_eq!(count_and_active(&workspaces, cx), (1, 0));
    let (saved, _) = state::load(&session.join("state.json"));
    assert_eq!(saved.unwrap().workspaces.len(), 1);
    let mut notes = Vec::new();
    let reopened = launch::open_config_workspace(&path, &mut notes);
    assert!(reopened.is_ok(), "{:?}", reopened.err());
}

#[test]
fn the_session_opens_the_configs_it_links_to() {
    let dir = TempDir::new();
    let path = demo(&dir.0).canonicalize().unwrap();
    let session = dir.0.join("session");
    let link = |path: PathBuf| WorkspaceState {
        name: "x".into(),
        config: Some(path),
        ..WorkspaceState::default()
    };
    let state = AppState {
        version: state::VERSION,
        workspaces: vec![link(path.clone()), link(dir.0.join("gone.plex.json"))],
        ..AppState::default()
    };
    std::fs::create_dir_all(&session).unwrap();
    std::fs::write(
        session.join("state.json"),
        serde_json::to_string(&state).unwrap(),
    )
    .unwrap();

    let mut notes = Vec::new();
    let opened = launch::open_session_in(&session, &mut notes);
    // A link to a config that's gone is dropped.
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains("gone"), "{notes:?}");
    assert_eq!(opened.saved.as_ref().unwrap().workspaces.len(), 1);
    assert_eq!(opened.linked.len(), 1);
    let workspace = &opened.linked[0].saved.workspaces[0];
    assert_eq!(workspace.name, "Todo demo");
    assert_eq!(workspace.panels.len(), 2);
}

#[gpui::test]
fn a_link_not_opened_stays_in_the_session(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let link = WorkspaceState {
        name: "elsewhere".into(),
        config: Some(dir.0.join("x.plex.json")),
        ..WorkspaceState::default()
    };
    let mut opened = Opened {
        saved: Some(AppState {
            workspaces: vec![link.clone()],
            ..AppState::default()
        }),
        ..Opened::default()
    };
    // Nothing else to show: a workspace in the working folder, as on a first launch.
    let (workspaces, cx) = open_window(&mut opened, cx);
    assert_eq!(count_and_active(&workspaces, cx), (1, 0));
    let snapshot = cx.read(|cx| workspaces.read(cx).snapshot(cx));
    assert_eq!(snapshot.workspaces.len(), 2);
    assert_eq!(snapshot.workspaces[1], link);
}

#[gpui::test]
fn save_as_config_then_change_its_repos(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let (server, ui) = (dir.0.join("demo/server"), dir.0.join("demo/ui"));
    for repo in [&server, &ui] {
        std::fs::create_dir_all(repo).unwrap();
    }
    let session = dir.0.join("session");
    let mut notes = Vec::new();
    let mut opened = launch::open_session_in(&session, &mut notes);
    let (workspaces, cx) = open_window(&mut opened, cx);
    let root = server.clone();
    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.open_workspace(root, window, cx)
    });
    cx.run_until_parked();
    let workspace = nth(&workspaces, 1, cx);

    click(cx, "workspace-menu-button");
    click(cx, "workspace-menu-save-config");
    let path = dir.0.join("mine.plex.json");
    let chosen = path.clone();
    cx.simulate_new_path_selection(|_| Some(chosen));
    wait_for_save(cx);

    // A config of its repo and shown panels, which it's now the workspace of.
    let text = std::fs::read_to_string(&path).unwrap();
    let json: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["name"], "server");
    assert_eq!(json["repos"], serde_json::json!(["demo/server"]));
    assert_eq!(
        json["panels"],
        serde_json::json!([{ "kind": "terminal", "repo": "demo/server" }])
    );
    let id = json["id"].as_str().unwrap();
    assert!(
        id.starts_with("server-") && id.len() == "server-".len() + 4,
        "{id}"
    );
    let config_path = cx.read(|cx| workspace.read(cx).config().map(|c| c.path.clone()));
    assert_eq!(config_path, Some(path.clone()));
    assert!(cx.read(|cx| workspace.read(cx).saves_itself()));
    let (own, _) = state::load(&dir.0.join(format!(".plex/ws-{id}/state.json")));
    assert_eq!(own.unwrap().workspaces[0].panels.len(), 1);
    let (saved, _) = state::load(&session.join("state.json"));
    assert_eq!(
        saved.unwrap().workspaces[1].config.as_deref(),
        Some(path.as_path())
    );

    let config_repos = || {
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        (json["repos"].clone(), json.get("panels").cloned())
    };

    // A repo added in the app is added to the config.
    let added = ui.clone();
    workspace.update(cx, |workspace, cx| workspace.add_repos(vec![added], cx));
    cx.run_until_parked();
    assert_eq!(
        config_repos().0,
        serde_json::json!(["demo/server", "demo/ui"])
    );

    // One removed is taken out, with its starting panels; its open panels close.
    let removed = server.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.confirm_remove_repo(removed, window, cx)
    });
    let (_, detail) = cx.pending_prompt().expect("removing asks first");
    assert!(detail.contains("mine.plex.json"), "{detail}");
    cx.simulate_prompt_answer("Remove");
    cx.run_until_parked();
    assert_eq!(config_repos(), (serde_json::json!(["demo/ui"]), None));
    assert_eq!(repos(&workspace, cx), std::slice::from_ref(&ui));
    assert!(cx.read(|cx| workspace.read(cx).panels().is_empty()));

    // Edits made outside Plex come in with "Reload config".
    let text = std::fs::read_to_string(&path).unwrap();
    let edited = text
        .replace(r#""name": "server""#, r#""name": "Both""#)
        .replace(r#""demo/ui""#, r#""demo/ui", "demo/server""#);
    std::fs::write(&path, edited).unwrap();
    click(cx, "workspace-menu-button");
    click(cx, "workspace-menu-reload-config");
    cx.run_until_parked();
    let name = cx.read(|cx| workspace.read(cx).name().to_string());
    assert_eq!(name, "Both");
    assert_eq!(repos(&workspace, cx), [ui, server]);
}

#[gpui::test]
fn a_config_window_shows_only_its_workspace(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = demo(&dir.0);
    let other = dir.0.join("other.plex.json");
    std::fs::write(&other, r#"{ "version": 1, "id": "other", "repos": [] }"#).unwrap();
    let mut notes = Vec::new();
    let mut opened = launch::open_config(&path, &mut notes);
    let (workspaces, cx) = open_window(&mut opened, cx);
    cx.dispatch_action(NewWorkspace);
    open_config(&workspaces, &other, cx);
    assert_eq!(count_and_active(&workspaces, cx), (1, 0));
    assert!(!dir.0.join(".plex").exists());
}
