//! Archived tasks: archiving from the Tasks and Task panels, the Archived filter, what hides
//! them, and the refusal while unfinished tasks depend on one.

mod common;

use common::{TempDir, click, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::canvas::Item;
use plex::panel::PanelType;
use plex::state::WorkspaceState;
use plex::status::{Level, Messages};
use plex::task::{Stage, Task};
use plex::task_list_view::TaskListView;
use plex::task_view::{TaskState, TaskView};

// A workspace with `tasks` (no repos), its Claude a stand-in that only waits.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    tasks: Vec<Task>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let claude = common::script(&tmp.0, "claude", "exec sleep 30");
    let tmp = tmp.0.clone();
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_workspaces_dir(tmp.join("workspaces"));
        workspace.set_agents_dir(tmp.join("agents"));
        workspace.set_claude_program(claude.to_string_lossy().into_owned());
        workspace
    });
    cx.run_until_parked();
    (workspace, cx)
}

// A to-do task `id` depending on `deps`.
fn todo(id: &str, deps: &[&str]) -> Task {
    Task {
        id: id.into(),
        title: format!("Task {id}"),
        summary: format!("Do {id}"),
        stage: Stage::Todo,
        depends_on: deps.iter().map(|dep| dep.to_string()).collect(),
        ..Task::default()
    }
}

fn state(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> Option<TaskState> {
    cx.read(|cx| ws.read(cx).task_state(id))
}

fn listed(list: &Entity<TaskListView>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| list.read(cx).shown(cx))
}

fn open_tasks(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<TaskListView> {
    let id = ws
        .update_in(cx, |ws, window, cx| ws.open_tasks(window, cx))
        .unwrap();
    cx.run_until_parked();
    cx.read(|cx| {
        let panel = ws.read(cx).panel(id).unwrap();
        assert_eq!(panel.kind, PanelType::Tasks);
        panel.view.clone().downcast::<TaskListView>().unwrap()
    })
}

fn warnings(ws: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Warning))
}

#[gpui::test]
fn tasks_panel_archives_and_unarchives_tasks(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let finished = Task {
        done: true,
        stage: Stage::Started,
        ..todo("f", &[])
    };
    let proposed = Task {
        stage: Stage::Proposed,
        ..todo("p", &[])
    };
    let tasks = vec![todo("a", &[]), todo("b", &["a"]), finished, proposed];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    let list = open_tasks(&ws, cx);
    assert_eq!(listed(&list, cx), ["a", "b", "f", "p"]);

    // Archived, a finished task leaves All and shows under Archived only.
    click(cx, "tasks-archive-f");
    assert_eq!(state(&ws, "f", cx), Some(TaskState::Archived));
    assert_eq!(listed(&list, cx), ["a", "b", "p"]);
    click(cx, "tasks-filter-finished");
    assert!(listed(&list, cx).is_empty());
    click(cx, "tasks-filter-archived");
    assert_eq!(listed(&list, cx), ["f"]);
    // The workspace Claude sees it as archived.
    let tasks_dir = cx.read(|cx| ws.read(cx).task_dir("f")).unwrap();
    let own = tasks_dir.parent().unwrap().parent().unwrap();
    let file = own.join("tasks.json");
    let read = |_: &mut VisualTestContext| std::fs::read_to_string(&file).unwrap_or_default();
    wait_until(cx, "tasks.json", |cx| {
        read(cx).contains(r#""archived":true"#)
    });

    // Unarchive brings it back where it was.
    click(cx, "tasks-unarchive-f");
    assert_eq!(state(&ws, "f", cx), Some(TaskState::Finished));
    assert!(listed(&list, cx).is_empty());

    // Not while an unfinished task depends on it: refused, said in the status bar.
    click(cx, "tasks-filter-all");
    click(cx, "tasks-archive-a");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Todo));
    assert_eq!(warnings(&ws, cx), 1);

    // A blocked one is archived, then what it waited on can be; unarchived, it's blocked again.
    click(cx, "tasks-archive-b");
    click(cx, "tasks-archive-a");
    assert_eq!(listed(&list, cx), ["f", "p"]);
    click(cx, "tasks-filter-archived");
    assert_eq!(listed(&list, cx), ["a", "b"]);
    click(cx, "tasks-unarchive-b");
    assert_eq!(state(&ws, "b", cx), Some(TaskState::Blocked));

    // An archived proposed task has Delete, asking first.
    click(cx, "tasks-filter-all");
    click(cx, "tasks-archive-p");
    click(cx, "tasks-filter-archived");
    assert_eq!(listed(&list, cx), ["a", "p"]);
    click(cx, "tasks-delete-p");
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    assert_eq!(listed(&list, cx), ["a"]);
    assert!(cx.read(|cx| ws.read(cx).tasks().iter().all(|task| task.id != "p")));

    // Saved: archived ones load archived.
    let saved = cx.read(|cx| ws.read(cx).snapshot(cx));
    let archived: Vec<&str> = (saved.tasks.iter())
        .filter(|task| task.archived)
        .map(|task| task.id.as_str())
        .collect();
    assert_eq!(archived, ["a"]);
}

#[gpui::test]
fn task_panel_menu_archives_and_unarchives(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![todo("a", &[]), todo("b", &["a"])];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    ws.update_in(cx, |ws, window, cx| ws.open_task("a", window, cx));
    cx.run_until_parked();
    let view = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(ws.active_panel().unwrap()).unwrap();
        panel.view.clone().downcast::<TaskView>().unwrap()
    });

    // b waits on a: Archive is there but off.
    click(cx, "task-menu");
    click(cx, "task-archive");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Todo));
    assert!(cx.read(|cx| view.read(cx).menu_open()));
    click(cx, "menu-backdrop");

    // Once b is archived, a can be; the sidebar doesn't list it even with its panel open.
    ws.update_in(cx, |ws, window, cx| ws.archive_task("b", window, cx));
    cx.run_until_parked();
    click(cx, "task-menu");
    click(cx, "task-archive");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Archived));
    let sidebar = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert!(sidebar.tasks.iter().all(|group| group.id != "a"));
    assert!(cx.read(|cx| view.read(cx).task().is_some_and(|task| task.archived)));
    // Its controls offer Unarchive in place of Start / Run.
    assert!(cx.debug_bounds("task-unarchive-button").is_some());

    // Its menu then has Unarchive instead.
    click(cx, "task-menu");
    assert!(cx.debug_bounds("task-unarchive").is_some());
    click(cx, "task-unarchive");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Todo));
    let sidebar = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert!(sidebar.tasks.iter().any(|group| group.id == "a"));

    // The controls' Unarchive too.
    ws.update_in(cx, |ws, window, cx| ws.archive_task("a", window, cx));
    cx.run_until_parked();
    click(cx, "task-unarchive-button");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Todo));
}

#[gpui::test]
fn archiving_takes_the_task_off_the_canvas(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, cx) = open_workspace(cx, &tmp, vec![todo("a", &[])]);
    ws.update_in(cx, |ws, window, cx| {
        ws.toggle_canvas_mode(window, cx);
        ws.canvas_add_task("a", None, cx);
    });
    cx.run_until_parked();
    let node = Item::Task { id: "a".into() };
    assert!(cx.read(|cx| ws.read(cx).canvas().contains(&node)));
    ws.update_in(cx, |ws, window, cx| ws.archive_task("a", window, cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&node)));
    // Unarchived, it isn't put back: it's pulled up again as any task.
    ws.update(cx, |ws, cx| ws.unarchive_task("a", cx));
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&node)));
}
