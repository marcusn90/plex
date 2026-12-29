//! The workspace Claude's task tools, through Plex's MCP server: proposing a chain, updating,
//! accepting, discarding, starting and showing tasks, answered by the workspace.

mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::TempDir;
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::panel::PanelType;
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{Stage, Task};
use plex::task_mcp::Scope;
use plex::task_view::TaskState;

// A workspace with `tasks` (no repos) and its Claude open (a stand-in that only waits), so it
// watches its own folder; with that folder.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    tasks: Vec<Task>,
) -> (Entity<Workspace>, PathBuf, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let claude = common::script(&tmp.0, "claude", "exec sleep 30");
    let tmp = tmp.0.clone();
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_workspaces_dir(tmp.join("workspaces"));
        workspace.set_agents_dir(tmp.join("agents"));
        workspace.set_claude_program(claude.to_string_lossy().into_owned());
        workspace
    });
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| ws.open_workspace_agent(window, cx));
    cx.run_until_parked();
    let own = cx.read(|cx| ws.read(cx).claude_dir()).unwrap();
    let own = own.parent().unwrap().to_path_buf();
    (ws, own, cx)
}

fn task(id: &str, stage: Stage, deps: &[&str]) -> Task {
    Task {
        id: id.into(),
        title: format!("Task {id}"),
        summary: format!("Do {id}"),
        stage,
        depends_on: deps.iter().map(|dep| dep.to_string()).collect(),
        ..Task::default()
    }
}

// Tool `name` called with `arguments` as the workspace Claude does: its MCP server waits for
// the workspace's reply while the app runs. Its text, and whether it's an error.
fn call(
    own: &Path,
    name: &str,
    arguments: serde_json::Value,
    cx: &mut VisualTestContext,
) -> (String, bool) {
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": name, "arguments": arguments},
    });
    let scope = Scope::Workspace(own.to_path_buf());
    let server = std::thread::spawn(move || plex::task_mcp::respond(&call.to_string(), &scope));
    while !server.is_finished() {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(20));
    }
    let response: serde_json::Value =
        serde_json::from_str(&server.join().unwrap().unwrap()).unwrap();
    let result = &response["result"];
    let text = result["content"][0]["text"].as_str().unwrap().to_string();
    (text, result["isError"] == true)
}

fn saved(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> Option<Task> {
    cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
}

fn state(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> Option<TaskState> {
    cx.read(|cx| ws.read(cx).task_state(id))
}

#[gpui::test]
fn a_chain_is_proposed_in_one_call_its_ids_remapped(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, own, cx) = open_workspace(cx, &tmp, vec![task("api", Stage::Todo, &[])]);
    let (text, error) = call(
        &own,
        "propose_tasks",
        serde_json::json!({"tasks": [
            {"summary": "Add the API\nendpoint", "id": "api"},
            {"summary": "Show the items", "id": "ui", "depends_on": ["api"]},
            {"summary": "Document it", "id": "docs", "depends_on": ["ui", "api"]},
        ]}),
        cx,
    );
    assert!(!error, "{text}");
    // "api" was taken: the new one got another id, and its dependents follow it.
    let new_api = cx.read(|cx| ws.read(cx).tasks()[1].id.clone());
    assert_ne!(new_api, "api");
    assert_eq!(
        text,
        format!(
            "- {new_api}: proposed as {new_api}: api was taken\n\
            - ui: proposed, depending on {new_api}\n\
            - docs: proposed, depending on ui, {new_api}"
        )
    );
    let ids: Vec<String> = cx.read(|cx| ws.read(cx).tasks().iter().map(|t| t.id.clone()).collect());
    assert_eq!(ids, ["api", new_api.as_str(), "ui", "docs"]);
    assert_eq!(saved(&ws, &new_api, cx).unwrap().title, "Add the API");
    assert_eq!(saved(&ws, "ui", cx).unwrap().depends_on, [new_api.as_str()]);
    assert_eq!(saved(&ws, "docs", cx).unwrap().stage, Stage::Proposed);
    // Requests and replies are taken once.
    assert!(!own.join("requests").read_dir().unwrap().any(|_| true));
    assert!(!own.join("replies").read_dir().unwrap().any(|_| true));

    // tasks.json lists their summary and stage, for the agent to see what it updates.
    common::wait_until(cx, "tasks.json not written", |_| {
        std::fs::read_to_string(own.join("tasks.json")).is_ok_and(|text| text.contains("docs"))
    });
    let listed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(own.join("tasks.json")).unwrap()).unwrap();
    assert_eq!(listed[2]["summary"], "Show the items");
    assert_eq!(listed[2]["stage"], "proposed");
    assert_eq!(listed[0]["stage"], "todo");
}

#[gpui::test]
fn tasks_are_updated_until_started(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("a", Stage::Todo, &[]),
        task("b", Stage::Proposed, &[]),
        task("s", Stage::Started, &[]),
    ];
    let (ws, own, cx) = open_workspace(cx, &tmp, tasks);
    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "b", "summary": "Do b better\nwith details", "depends_on": ["a"]}),
        cx,
    );
    assert_eq!(text, "- b: updated");
    let b = saved(&ws, "b", cx).unwrap();
    // The title stays unless given; links too.
    assert_eq!(b.title, "Task b");
    assert_eq!(b.summary, "Do b better\nwith details");
    assert_eq!(b.depends_on, ["a"]);

    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "s", "title": "New"}),
        cx,
    );
    assert_eq!(
        text,
        "- s: refused: The task was started; it can't be changed anymore."
    );
    assert_eq!(saved(&ws, "s", cx).unwrap().title, "Task s");
    // A cycle or an unknown dependency is refused, the task unchanged.
    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "a", "depends_on": ["b"]}),
        cx,
    );
    assert!(text.starts_with("- a: refused: "), "{text}");
    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "a", "depends_on": ["nope"]}),
        cx,
    );
    assert_eq!(text, "- a: refused: there's no task nope to depend on");
    assert!(saved(&ws, "a", cx).unwrap().depends_on.is_empty());
}

#[gpui::test]
fn proposed_tasks_are_accepted_or_discarded_as_the_tasks_panel_does(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("p1", Stage::Proposed, &[]),
        task("p2", Stage::Proposed, &[]),
        task("t", Stage::Todo, &[]),
    ];
    let (ws, own, cx) = open_workspace(cx, &tmp, tasks);
    let (text, _) = call(
        &own,
        "accept_tasks",
        serde_json::json!({"ids": ["p1", "t", "nope"]}),
        cx,
    );
    assert_eq!(
        text,
        "- p1: accepted: it's to do\n\
        - t: already accepted: it's to do\n\
        - nope: refused: there's no task nope"
    );
    assert_eq!(state(&ws, "p1", cx), Some(TaskState::Todo));

    let (text, _) = call(
        &own,
        "discard_tasks",
        serde_json::json!({"ids": ["p2", "p1"]}),
        cx,
    );
    assert_eq!(
        text,
        "- p2: discarded\n- p1: refused: it's to do: Discard isn't offered for it"
    );
    assert_eq!(state(&ws, "p2", cx), None);
    assert_eq!(state(&ws, "p1", cx), Some(TaskState::Todo));
}

#[gpui::test]
fn tasks_start_unless_blocked_and_a_chain_runs_dependencies_first(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("api", Stage::Todo, &[]),
        task("ui", Stage::Todo, &["api"]),
        task("docs", Stage::Todo, &["ui"]),
        task("solo", Stage::Todo, &[]),
        task("idea", Stage::Proposed, &[]),
    ];
    let (ws, own, cx) = open_workspace(cx, &tmp, tasks);

    // A blocked one isn't started anyway, as its Start button would ask: no popup.
    let (text, _) = call(
        &own,
        "start_tasks",
        serde_json::json!({"ids": ["ui", "idea"]}),
        cx,
    );
    assert_eq!(
        text,
        "- ui: refused: blocked by api, not done yet; use run_chain to run them first\n\
        - idea: refused: it's proposed: Start isn't offered for it"
    );
    assert_eq!(saved(&ws, "ui", cx).unwrap().stage, Stage::Todo);

    let (text, _) = call(
        &own,
        "start_tasks",
        serde_json::json!({"ids": ["solo"], "run": true}),
        cx,
    );
    assert_eq!(text, "- solo: running in auto mode");
    let solo = saved(&ws, "solo", cx).unwrap();
    assert!(solo.auto);
    assert_eq!(solo.stage, Stage::Started);

    // Run chain on the last: the first runs, the others are queued behind it.
    let (text, _) = call(&own, "run_chain", serde_json::json!({"id": "docs"}), cx);
    assert_eq!(
        text,
        "- docs: running its chain, each task once its dependencies are done: api → ui → docs"
    );
    let api = saved(&ws, "api", cx).unwrap();
    assert!(api.auto && api.stage == Stage::Started);
    assert!(saved(&ws, "ui", cx).unwrap().chained);
    assert!(saved(&ws, "docs", cx).unwrap().chained);
    let (text, _) = call(&own, "run_chain", serde_json::json!({"id": "docs"}), cx);
    assert_eq!(text, "- docs: already queued to run in its chain");
    let (text, _) = call(&own, "run_chain", serde_json::json!({"id": "idea"}), cx);
    assert_eq!(
        text,
        "- idea: refused: it's proposed: Run chain isn't offered for it"
    );
}

#[gpui::test]
fn a_task_or_its_chain_is_shown(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("api", Stage::Todo, &[]),
        task("ui", Stage::Todo, &["api"]),
    ];
    let (ws, own, cx) = open_workspace(cx, &tmp, tasks);
    let kinds = |cx: &VisualTestContext| -> Vec<PanelType> {
        cx.read(|cx| {
            ws.read(cx)
                .panels()
                .iter()
                .map(|panel| panel.kind)
                .collect()
        })
    };
    let (text, _) = call(&own, "open_task", serde_json::json!({"id": "ui"}), cx);
    assert_eq!(text, "- ui: shown");
    assert!(kinds(cx).contains(&PanelType::Task));
    let (text, _) = call(
        &own,
        "open_task",
        serde_json::json!({"id": "api", "chain": true}),
        cx,
    );
    assert_eq!(text, "- api: showing the chain it's in");
    assert!(kinds(cx).contains(&PanelType::Chain));
    let (text, _) = call(&own, "open_task", serde_json::json!({"id": "x"}), cx);
    assert_eq!(text, "- x: refused: there's no task x");
}

#[gpui::test]
fn a_proposed_chain_is_accepted_whatever_its_dependencies(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, own, cx) = open_workspace(cx, &tmp, vec![]);
    let (text, error) = call(
        &own,
        "propose_tasks",
        serde_json::json!({"tasks": [
            {"summary": "Add the API", "id": "api"},
            {"summary": "Show the items", "id": "ui", "depends_on": ["api"]},
        ]}),
        cx,
    );
    assert!(!error, "{text}");
    assert_eq!(state(&ws, "ui", cx), Some(TaskState::Proposed));
    let (text, _) = call(
        &own,
        "accept_tasks",
        serde_json::json!({"ids": ["ui", "api"]}),
        cx,
    );
    assert_eq!(
        text,
        "- ui: accepted: it's to do\n- api: accepted: it's to do"
    );
    assert_eq!(state(&ws, "ui", cx), Some(TaskState::Blocked));
    assert_eq!(state(&ws, "api", cx), Some(TaskState::Todo));
    // Asked again (tasks.json says it's blocked): it's accepted already, not refused.
    let (text, _) = call(&own, "accept_tasks", serde_json::json!({"ids": ["ui"]}), cx);
    assert_eq!(text, "- ui: already accepted: it's to do");
}

#[gpui::test]
fn a_todo_task_updated_to_depend_on_a_running_one_is_queued(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("api", Stage::Started, &[]),
        task("ui", Stage::Todo, &[]),
        task("idea", Stage::Proposed, &[]),
    ];
    let (ws, own, cx) = open_workspace(cx, &tmp, tasks);
    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "ui", "depends_on": ["api"]}),
        cx,
    );
    assert_eq!(
        text,
        "- ui: updated; queued: it runs by itself after api once that's done"
    );
    assert!(saved(&ws, "ui", cx).unwrap().chained);

    // A proposed one waits to be accepted: not queued, and the reply says so.
    let (text, _) = call(
        &own,
        "update_task",
        serde_json::json!({"id": "idea", "depends_on": ["api"]}),
        cx,
    );
    assert_eq!(
        text,
        "- idea: updated; not queued while proposed: once accepted, run_chain runs it after api"
    );
    let idea = saved(&ws, "idea", cx).unwrap();
    assert!(!idea.chained && idea.stage == Stage::Proposed);
    assert_eq!(state(&ws, "idea", cx), Some(TaskState::Proposed));
}
