//! The Tasks panel's bulk actions: selecting several (or all) tasks under a filter and
//! accepting, discarding, archiving or finishing them at once.

mod common;

use common::{TempDir, click};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::finish_chain_view::FinishChainView;
use plex::panel::PanelType;
use plex::state::WorkspaceState;
use plex::status::{Level, Messages};
use plex::task::{Stage, Task, TaskAgent};
use plex::task_list_view::TaskListView;
use plex::task_view::TaskState;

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

fn finished(id: &str) -> Task {
    Task {
        done: true,
        ..task(id, Stage::Started, &[])
    }
}

fn state(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> Option<TaskState> {
    cx.read(|cx| ws.read(cx).task_state(id))
}

fn listed(list: &Entity<TaskListView>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| list.read(cx).shown(cx))
}

fn selected(list: &Entity<TaskListView>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| list.read(cx).selected(cx))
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

fn finish_view(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Entity<FinishChainView>> {
    cx.read(|cx| {
        let panel = (ws.read(cx).panels().iter()).find(|p| p.kind == PanelType::FinishChain)?;
        panel.view.clone().downcast().ok()
    })
}

fn warnings(ws: &Entity<Workspace>, cx: &VisualTestContext) -> usize {
    cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Warning))
}

#[gpui::test]
fn proposed_tasks_are_accepted_and_discarded_at_once(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![
        task("p1", Stage::Proposed, &[]),
        task("p2", Stage::Proposed, &[]),
        task("p3", Stage::Proposed, &[]),
        task("t", Stage::Todo, &[]),
    ];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    let list = open_tasks(&ws, cx);
    // No checkboxes or bar under All.
    assert!(cx.debug_bounds("task-select-all").is_none());
    assert!(cx.debug_bounds("task-select-p1").is_none());

    click(cx, "tasks-filter-proposed");
    // Select all picks what the filter shows; again, none.
    click(cx, "task-select-all");
    assert_eq!(selected(&list, cx), ["p1", "p2", "p3"]);
    click(cx, "task-select-all");
    assert!(selected(&list, cx).is_empty());

    // Two picked, accepted: they're to do, out of Proposed and of the selection.
    click(cx, "task-select-p1");
    click(cx, "task-select-p3");
    assert_eq!(selected(&list, cx), ["p1", "p3"]);
    click(cx, "bulk-accept");
    assert_eq!(state(&ws, "p1", cx), Some(TaskState::Todo));
    assert_eq!(state(&ws, "p3", cx), Some(TaskState::Todo));
    assert_eq!(state(&ws, "p2", cx), Some(TaskState::Proposed));
    assert_eq!(listed(&list, cx), ["p2"]);
    assert!(selected(&list, cx).is_empty());

    // Discard deletes them.
    click(cx, "task-select-all");
    click(cx, "bulk-discard");
    assert!(cx.read(|cx| ws.read(cx).tasks().iter().all(|task| task.id != "p2")));
    assert!(listed(&list, cx).is_empty());
}

#[gpui::test]
fn the_selection_clears_when_the_filter_changes(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let tasks = vec![task("a", Stage::Todo, &[]), task("b", Stage::Todo, &[])];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    let list = open_tasks(&ws, cx);
    click(cx, "tasks-filter-todo");
    click(cx, "task-select-a");
    assert_eq!(selected(&list, cx), ["a"]);
    // The clear button.
    click(cx, "bulk-clear");
    assert!(selected(&list, cx).is_empty());

    click(cx, "task-select-b");
    click(cx, "tasks-filter-finished");
    click(cx, "tasks-filter-todo");
    assert!(selected(&list, cx).is_empty());
}

#[gpui::test]
fn archive_skips_tasks_unfinished_ones_depend_on(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    // b waits on a; c on nothing; d, finished, has c depending on it.
    let tasks = vec![
        task("a", Stage::Todo, &[]),
        task("b", Stage::Todo, &["a"]),
        task("c", Stage::Todo, &["d"]),
        finished("d"),
        finished("e"),
    ];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    let list = open_tasks(&ws, cx);

    // To do: Blocked ones too. a is skipped (b depends on it), said in the bar and status bar.
    click(cx, "tasks-filter-todo");
    assert_eq!(listed(&list, cx), ["a", "b", "c"]);
    click(cx, "task-select-a");
    click(cx, "task-select-b");
    assert!(cx.debug_bounds("bulk-skipped").is_some());
    click(cx, "bulk-archive");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Todo));
    assert_eq!(state(&ws, "b", cx), Some(TaskState::Archived));
    assert_eq!(warnings(&ws, cx), 1);
    // a stays selected; nothing depends on it now.
    assert_eq!(selected(&list, cx), ["a"]);
    click(cx, "bulk-archive");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Archived));

    // Finished: d skipped (c, to do, depends on it), e archived.
    click(cx, "tasks-filter-finished");
    click(cx, "task-select-all");
    assert_eq!(selected(&list, cx), ["d", "e"]);
    click(cx, "bulk-archive");
    assert_eq!(state(&ws, "d", cx), Some(TaskState::Finished));
    assert_eq!(state(&ws, "e", cx), Some(TaskState::Archived));
    assert_eq!(warnings(&ws, cx), 2);
}

#[gpui::test]
fn active_tasks_finish_at_once_through_the_confirm(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    // b has an agent whose worktree is gone; c is paused: not under Active.
    let gone = tmp.0.join("gone");
    let agent = TaskAgent {
        name: "dev".into(),
        repo: tmp.0.join("repo"),
        branch: "b-dev".into(),
        worktree: gone.clone(),
        ..TaskAgent::default()
    };
    let b = Task {
        agents: vec![agent],
        ..task("b", Stage::Started, &[])
    };
    let c = Task {
        paused: true,
        ..task("c", Stage::Started, &[])
    };
    let tasks = vec![task("a", Stage::Started, &[]), b, c];
    let (ws, cx) = open_workspace(cx, &tmp, tasks);
    let list = open_tasks(&ws, cx);
    click(cx, "tasks-filter-active");
    assert_eq!(listed(&list, cx), ["a", "b"]);
    click(cx, "task-select-all");
    click(cx, "bulk-finish");

    // The confirm lists every selected task, b with its worktree.
    let view = finish_view(&ws, cx).expect("the confirm");
    let rows = cx.read(|cx| {
        (view.read(cx).tasks().iter())
            .map(|task| (task.id.clone(), task.finishes(), task.worktrees.len()))
            .collect::<Vec<_>>()
    });
    assert_eq!(rows, [("a".into(), true, 0), ("b".into(), true, 1)]);
    assert!(cx.read(|cx| view.read(cx).chain().is_none()));
    common::wait_until(cx, "the losses", |cx| {
        cx.read(|cx| {
            (view.read(cx).tasks().iter()).all(|t| t.worktrees.iter().all(|w| w.loss.is_some()))
        })
    });
    cx.run_until_parked();
    click(cx, "finish-chain-confirm");
    assert_eq!(state(&ws, "a", cx), Some(TaskState::Finished));
    assert_eq!(state(&ws, "b", cx), Some(TaskState::Finished));
    assert_eq!(state(&ws, "c", cx), Some(TaskState::Paused));
    assert!(finish_view(&ws, cx).is_none());
    assert!(listed(&list, cx).is_empty());
}
