//! Canvas mode: the workspace as a canvas of task, agent and panel nodes, against a real git
//! repo with an agent's worktree in a temp dir.

mod common;

use std::path::PathBuf;
use std::time::Duration;

use common::{TempDir, click, git, node_menu, wait_until};
use gpui::{
    AppContext, Entity, KeyDownEvent, KeyUpEvent, Keystroke, Modifiers, MouseButton,
    MouseDownEvent, MouseUpEvent, Pixels, Point, TestAppContext, VisualTestContext, point, px,
};
use plex::canvas::{
    AgentLevel, COMPACT_GAP, Camera, Item, LeadLevel, PrLevel, RepoLevel, Sides, TaskLevel,
};
use plex::github::PullRequest;
use plex::panel::PanelType;
use plex::pr_status::PrStatus;
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{AgentBase, Stage, Task, TaskAgent, TaskState};
use plex::tracked_prs::{Tracked, TrackedPr};
use plex::workspace::ToggleCanvasMode;
use plex::{Workspace, Workspaces};
use plex::{canvas, canvas_flow, canvas_view};

/// A repo with one commit and an agent's worktree of it, on its own branch.
struct Repo {
    _tmp: TempDir,
    root: PathBuf,
    worktree: PathBuf,
}

fn repo() -> Repo {
    let tmp = TempDir::new();
    let root = tmp.0.join("repo");
    std::fs::create_dir_all(&root).unwrap();
    git(&root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("a.txt"), "one\n").unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "first"]);
    let worktree = tmp.0.join("wt-agent");
    let path = worktree.to_str().unwrap();
    git(&root, &["worktree", "add", "-q", "-b", "a/agent", path]);
    Repo {
        _tmp: tmp,
        root,
        worktree,
    }
}

fn tasks(repo: &Repo) -> Vec<Task> {
    vec![
        Task {
            id: "a".into(),
            title: "Task A".into(),
            stage: Stage::Started,
            agents: vec![TaskAgent {
                name: "agent".into(),
                repo: repo.root.clone(),
                branch: "a/agent".into(),
                worktree: repo.worktree.clone(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        },
        Task {
            id: "b".into(),
            title: "Task B".into(),
            stage: Stage::Todo,
            ..Task::default()
        },
    ]
}

/// A workspace of `state`'s tasks with `repo` added, in a window of its own.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    state: &WorkspaceState,
    repo: &Repo,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    if !cx.read(|cx| cx.has_global::<plex::theme::Theme>()) {
        cx.update(plex::init);
    }
    let (state, root, tmp) = (state.clone(), repo.root.clone(), tmp.0.clone());
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_workspaces_dir(tmp.join("workspaces"));
        workspace.set_agents_dir(tmp.join("agents"));
        workspace.set_claude_program("/bin/false".into());
        workspace.add_repos(vec![root], cx);
        workspace.restore_panels(&state, window, cx);
        workspace
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    (workspace, cx)
}

fn state(repo: &Repo) -> WorkspaceState {
    WorkspaceState {
        name: "w".into(),
        tasks: tasks(repo),
        ..WorkspaceState::default()
    }
}

/// `state`, task a not started yet: its node alone, without a flow, its agents shown as its
/// children (for what's about nodes, not flows).
fn to_do_state(repo: &Repo) -> WorkspaceState {
    let mut state = state(repo);
    state.tasks[0].stage = Stage::Todo;
    state
}

fn toggle(cx: &mut VisualTestContext) {
    cx.dispatch_action(ToggleCanvasMode);
    cx.run_until_parked();
}

fn items(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<Item> {
    cx.read(|cx| {
        (ws.read(cx).canvas().nodes.iter())
            .map(|node| node.item.clone())
            .collect()
    })
}

/// Task a (started) on the canvas with its flow: its node, its lead's and its agent's.
fn a_flow(repo: &Repo) -> Vec<Item> {
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    vec![task("a"), Item::Lead { task: "a".into() }, agent]
}

/// Asserts the canvas' nodes are `expected`'s, in any order.
fn assert_items(ws: &Entity<Workspace>, expected: &[Item], cx: &VisualTestContext) {
    let on = items(ws, cx);
    assert!(
        on.len() == expected.len() && expected.iter().all(|item| on.contains(item)),
        "{on:?}"
    );
}

fn position(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> (f32, f32) {
    cx.read(|cx| {
        let node = ws.read(cx).canvas().node(item).unwrap();
        (node.x, node.y)
    })
}

fn camera(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Camera {
    cx.read(|cx| ws.read(cx).canvas().camera)
}

fn task(id: &str) -> Item {
    Item::Task { id: id.into() }
}

fn center(cx: &mut VisualTestContext, selector: &'static str) -> Point<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center()
}

fn drag(cx: &mut VisualTestContext, from: Point<Pixels>, to: Point<Pixels>, modifiers: Modifiers) {
    cx.simulate_mouse_down(from, MouseButton::Left, modifiers);
    // First small move crosses gpui's drag threshold and starts the drag.
    let nudge = from + point(px(5.), px(5.));
    cx.simulate_mouse_move(nudge, MouseButton::Left, modifiers);
    cx.simulate_mouse_move(to, MouseButton::Left, modifiers);
    cx.simulate_mouse_up(to, MouseButton::Left, modifiers);
    cx.run_until_parked();
}

fn view(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<canvas_view::CanvasView> {
    cx.read(|cx| ws.read(cx).canvas_view_made().unwrap().clone())
}

fn actions_open(ws: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).actions_open())
}

fn actions_submenu(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<&'static str> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).actions_submenu())
}

fn search_matches(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Vec<String>> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).search_matches(cx))
}

fn right_click(cx: &mut VisualTestContext, at: Point<Pixels>) {
    cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
    cx.run_until_parked();
}

/// The world point at window point `at` on the canvas.
fn world_at(ws: &Entity<Workspace>, at: Point<Pixels>, cx: &VisualTestContext) -> (f32, f32) {
    let origin = cx.read(|cx| ws.read(cx).canvas_bounds().get().origin);
    let local = at - origin;
    camera(ws, cx).to_world((local.x.into(), local.y.into()))
}

/// Puts task `id` on the canvas at world point `at`, as the search does.
fn add_task(ws: &Entity<Workspace>, id: &str, at: (f32, f32), cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| ws.canvas_add_task(id, Some(at), cx));
    cx.run_until_parked();
}

#[gpui::test]
fn canvas_mode_toggles_and_starts_empty(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    assert!(!cx.read(|cx| ws.read(cx).canvas_mode()));

    click(cx, "canvas-mode-button");
    assert!(cx.read(|cx| ws.read(cx).canvas_mode()));
    assert!(cx.debug_bounds("canvas").is_some());
    assert!(cx.debug_bounds("canvas-empty").is_some());
    assert!(cx.debug_bounds("canvas-zoom-reset").is_some());

    toggle(cx);
    assert!(!cx.read(|cx| ws.read(cx).canvas_mode()));
}

#[gpui::test]
fn canvas_mode_hides_the_sidebar_and_its_burger_leaves_it(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(
            Workspace::with_shell,
            plex::paths::working_dir(),
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    ws.update_in(cx, |ws, window, cx| ws.toggle_canvas_mode(window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("canvas-burger").is_some());

    click(cx, "canvas-burger");
    assert!(cx.debug_bounds("canvas-burger-menu").is_some());
    click(cx, "canvas-menu-leave");
    assert!(!cx.read(|cx| ws.read(cx).canvas_mode()));
}

#[gpui::test]
fn quick_clicks_on_a_zoom_button_each_zoom_and_dont_reach_the_canvas(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);

    // Two clicks before a redraw: the second is a double-click, as quick clicks are.
    let at = center(cx, "canvas-zoom-in");
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    cx.run_until_parked();

    let step = plex::canvas_view::ZOOM_STEP;
    assert!((camera(&ws, cx).zoom - step * step).abs() < 1e-4);
    // The ground's double-click would have opened the canvas menu.
    assert!(!actions_open(&ws, cx));
    assert!(cx.debug_bounds("canvas-actions").is_none());
}

#[gpui::test]
fn cmd_plus_and_minus_zoom_the_canvas_in_canvas_mode(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(
            Workspace::with_shell,
            plex::paths::working_dir(),
            window,
            cx,
        )
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    ws.update_in(cx, |ws, window, cx| ws.toggle_canvas_mode(window, cx));
    cx.run_until_parked();

    let step = plex::canvas_view::ZOOM_STEP;
    cx.simulate_keystrokes("cmd-=");
    assert!((camera(&ws, cx).zoom - step).abs() < 1e-4);
    cx.simulate_keystrokes("cmd--");
    cx.simulate_keystrokes("cmd--");
    assert!((camera(&ws, cx).zoom - 1. / step).abs() < 1e-4);
    cx.simulate_keystrokes("cmd-0");
    assert_eq!(camera(&ws, cx).zoom, 1.);
    // The UI around the canvas keeps its size.
    assert_eq!(cx.read(|cx| workspaces.read(cx).zoom()), 1.);

    // Out of canvas mode they scale the UI again.
    ws.update_in(cx, |ws, window, cx| ws.toggle_canvas_mode(window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-=");
    assert!((cx.read(|cx| workspaces.read(cx).zoom()) - 1.1).abs() < 1e-4);
    assert_eq!(camera(&ws, cx).zoom, 1.);
}

#[gpui::test]
fn a_task_from_the_search_lands_where_double_clicked_and_isnt_added_twice(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);

    let at = point(px(400.), px(300.));
    let down = |click_count| MouseDownEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count,
        first_mouse: false,
    };
    let up = |click_count| MouseUpEvent {
        button: MouseButton::Left,
        position: at,
        modifiers: Modifiers::none(),
        click_count,
    };
    cx.simulate_event(down(1));
    cx.simulate_event(up(1));
    cx.simulate_event(down(2));
    cx.simulate_event(up(2));
    cx.run_until_parked();
    // The canvas menu, then Tasks ▸ All: the search, with every task.
    assert!(actions_open(&ws, cx));
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-all");
    assert!(cx.debug_bounds("palette").is_some());
    assert_eq!(
        search_matches(&ws, cx).map(|matches| matches.len()),
        Some(2)
    );
    cx.simulate_input("Task A");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    // Started: it comes with its flow.
    assert_items(&ws, &a_flow(&repo), cx);
    let origin = cx.read(|cx| ws.read(cx).canvas_bounds().get().origin);
    let local = at - origin;
    let world = camera(&ws, cx).to_world((local.x.into(), local.y.into()));
    assert_eq!(position(&ws, &task("a"), cx), world);
    assert!(cx.debug_bounds("canvas-task-a").is_some());

    // Picked again, it's focused where it is.
    cx.dispatch_action(plex::canvas_view::AddTask);
    cx.run_until_parked();
    cx.simulate_input("Task A");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_items(&ws, &a_flow(&repo), cx);
    assert_eq!(position(&ws, &task("a"), cx), world);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(task("a"))
    );
}

#[gpui::test]
fn showing_agents_puts_them_right_of_their_task(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // Started: its agents come with its flow; hidden, then shown.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-agents");

    node_menu(cx, "task-a");
    click(cx, "canvas-menu-agents");
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let lead = Item::Lead { task: "a".into() };
    assert_items(&ws, &[task("a"), lead.clone(), agent.clone()], cx);
    // In the task's flow, right of its lead: on the task's middle.
    let (x, y) = position(&ws, &agent, cx);
    assert!(x > position(&ws, &lead, cx).0 + 260. && y == 56. - 43. / 2.);
    assert!(cx.debug_bounds("canvas-agent-wt-agent").is_some());
    assert!(cx.debug_bounds("canvas-frame-a").is_some());

    // Hidden, it comes back in its flow, laid out with it again.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-agents");
    let shown = items(&ws, cx);
    assert!(shown.len() == 2 && shown.contains(&task("a")) && shown.contains(&lead));
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-agents");
    assert_eq!(position(&ws, &agent, cx), (x, y));
}

#[gpui::test]
fn running_a_task_lays_its_flow_out_in_its_frame_pushing_a_repo_node_out(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // A task to do whose agent is there already (as a PR task's checked out PRs).
    let mut state = state(&repo);
    state.tasks = vec![Task {
        id: "c".into(),
        title: "Task C".into(),
        stage: Stage::Todo,
        agents: tasks(&repo).remove(0).agents,
        ..Task::default()
    }];
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "c", (0., 0.), cx);
    // Where its agent's node goes.
    let repo_node = Item::Repo {
        path: repo.root.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_add_repo(&repo.root, Some((420., 0.)), cx)
    });
    cx.run_until_parked();
    assert_eq!(position(&ws, &repo_node, cx), (420., 0.));
    assert!(cx.read(|cx| ws.read(cx).canvas().flows.is_empty()));

    node_menu(cx, "task-c");
    click(cx, "canvas-menu-run");
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let lead = Item::Lead { task: "c".into() };
    let flow = cx
        .read(|cx| ws.read(cx).canvas().flow("c").cloned())
        .unwrap();
    assert_eq!(flow.items, [lead.clone(), agent.clone()]);
    // Laid out right of its task (its lead, then its agent), on its middle, in its frame;
    // its lead watching its agents shrunk to the trail.
    let agent_x = 410. + canvas::TRAIL_W + 110.;
    assert_eq!(position(&ws, &task("c"), cx), (0., 0.));
    assert_eq!(position(&ws, &lead, cx), (410., 56. - 43. / 2.));
    assert_eq!(position(&ws, &agent, cx), (agent_x, 56. - 43. / 2.));
    let frame = cx.read(|cx| ws.read(cx).canvas().frame("c")).unwrap();
    assert!(cx.debug_bounds("canvas-frame-c").is_some());
    // The repo node pushed right out of it (as far as the frame was wide while it pushed: it
    // shrinks as its lead goes to the trail).
    let pushed = (frame.x + frame.w + canvas::PUSH_GAP, 0.);
    let at = position(&ws, &repo_node, cx);
    assert!(at.0 >= pushed.0 && at.1 == 0., "{at:?} {pushed:?}");

    // Dragged back into the frame, it's pushed out again on drop.
    let from = center(cx, "canvas-node-repo-repo");
    let to = center(cx, "canvas-node-agent-wt-agent");
    drag(cx, from, to, Modifiers::none());
    assert_eq!(position(&ws, &repo_node, cx).0, pushed.0);
    assert_eq!(position(&ws, &agent, cx), (agent_x, 56. - 43. / 2.));
}

#[gpui::test]
fn starting_a_task_puts_its_lead_in_its_flow_showing_its_plan(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);

    node_menu(cx, "task-b");
    click(cx, "canvas-menu-start");
    // Its lead's node right after the task's, hanging from it.
    let lead = Item::Lead { task: "b".into() };
    let flow = (cx.read(|cx| ws.read(cx).canvas().flow("b").cloned())).unwrap();
    assert_eq!(flow.items, std::slice::from_ref(&lead));
    let parent = cx.read(|cx| ws.read(cx).canvas().node(&lead).unwrap().parent.clone());
    assert_eq!(parent, Some(task("b")));
    assert!(position(&ws, &lead, cx).0 > 300.);
    assert!(cx.debug_bounds("canvas-lead-b-status").is_some());

    // The lead proposes a plan: it waits for review, a card per agent once the node is big.
    let dir = cx.read(|cx| ws.read(cx).task_dir("b")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "repo", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "repo", "name": "web", "prompt": "Show it on the page"},
        ]}},
    });
    let scope = plex::task_mcp::Scope::Task(dir);
    plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    wait_until(cx, "the plan on the lead's node", |cx| {
        cx.read(|cx| ws.read(cx).canvas_lead("b"))
            .is_some_and(|card| card.plan.len() == 2)
    });
    let card = cx.read(|cx| ws.read(cx).canvas_lead("b")).unwrap();
    assert_eq!(card.status, canvas::LeadStatus::PlanReady);
    assert!(card.needs_you);
    assert_eq!(card.plan[0].name, "api");
    assert!(!card.plan[0].changed);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                let rect = canvas.node(&lead).unwrap().rect();
                canvas.resize(&lead, rect, Sides { x: 1, y: 1 }, (60., 400.));
            },
            cx,
        )
    });
    cx.run_until_parked();
    let size = (320., 443.);
    let level = cx.read(|cx| canvas_view::lead_level_at(ws.read(cx), "b", size));
    assert_eq!(level, Some(LeadLevel::Full));
    assert!(cx.debug_bounds("canvas-lead-b-plan-0").is_some());
    assert!(cx.debug_bounds("canvas-lead-b-plan-1").is_some());

    // The lead changes one agent after the user's note: that card is marked.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "repo", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "repo", "name": "web", "prompt": "Show it on the page, paged"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    wait_until(cx, "the changed plan", |cx| {
        cx.read(|cx| ws.read(cx).canvas_lead("b"))
            .is_some_and(|card| card.plan.iter().any(|agent| agent.changed))
    });
    let card = cx.read(|cx| ws.read(cx).canvas_lead("b")).unwrap();
    assert_eq!(
        card.plan.iter().map(|a| a.changed).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(cx.debug_bounds("canvas-lead-b-plan-1-changed").is_some());

    // The task node's "Lead" focuses its lead's node.
    ws.update(cx, |ws, cx| ws.canvas_select(None, cx));
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-lead");
    let selected = cx.read(|cx| ws.read(cx).canvas_selected().cloned());
    assert_eq!(selected, Some(lead.clone()));
}

#[gpui::test]
fn a_lead_nodes_body_scrolls_folds_and_expands_its_plan_cards(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-start");
    let lead = Item::Lead { task: "b".into() };

    // A plan with long briefs and a long note: more than the node shows.
    let long = "Add the endpoint, its tests and its docs, then wire it up. ".repeat(8);
    let dir = cx.read(|cx| ws.read(cx).task_dir("b")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {
            "agents": [
                {"repo": "repo", "name": "api", "prompt": long},
                {"repo": "repo", "name": "web", "prompt": long},
            ],
            "note": long,
        }},
    });
    let scope = plex::task_mcp::Scope::Task(dir);
    plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    wait_until(cx, "the plan on the lead's node", |cx| {
        cx.read(|cx| ws.read(cx).canvas_lead("b"))
            .is_some_and(|card| card.plan.len() == 2)
    });
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                let rect = canvas.node(&lead).unwrap().rect();
                canvas.resize(&lead, rect, Sides { x: 1, y: 1 }, (60., 160.));
            },
            cx,
        );
        ws.canvas_focus(&lead, cx);
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("canvas-lead-b-body").is_some());

    // Its brief clipped until the card is clicked.
    let brief = |cx: &mut VisualTestContext| cx.debug_bounds("canvas-lead-b-plan-0-brief").unwrap();
    let clipped = brief(cx).size.height;
    click(cx, "canvas-lead-b-plan-0-name");
    assert!(brief(cx).size.height > clipped * 2.);
    click(cx, "canvas-lead-b-plan-0-name");
    assert_eq!(brief(cx).size.height, clipped);

    // Its plan folded: the note comes up under its heading.
    let note = cx.debug_bounds("canvas-lead-b-note").unwrap().origin.y;
    click(cx, "canvas-lead-b-plan-toggle");
    assert!(cx.debug_bounds("canvas-lead-b-note").unwrap().origin.y < note);
    click(cx, "canvas-lead-b-plan-toggle");
    assert_eq!(
        cx.debug_bounds("canvas-lead-b-note").unwrap().origin.y,
        note
    );

    // The wheel over it scrolls its body, not the canvas.
    let before = camera(&ws, cx);
    let top = cx.debug_bounds("canvas-lead-b-plan").unwrap().origin.y;
    let position = cx.debug_bounds("canvas-lead-b-body").unwrap().center();
    cx.simulate_event(gpui::ScrollWheelEvent {
        position,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-60.))),
        modifiers: Modifiers::none(),
        ..Default::default()
    });
    cx.run_until_parked();
    assert_eq!(camera(&ws, cx), before);
    assert!(cx.debug_bounds("canvas-lead-b-plan").unwrap().origin.y < top);
}

#[gpui::test]
fn an_agents_panel_opens_on_the_canvas_next_to_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();

    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-diff");
    wait_until(cx, "the diff to open", |cx| {
        cx.read(|cx| (ws.read(cx).panels().iter()).any(|panel| panel.kind == PanelType::Diff))
    });
    let id = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .find(|panel| panel.kind == PanelType::Diff)
            .unwrap()
            .id
    });
    let panel = Item::Panel { id };
    let node = cx
        .read(|cx| ws.read(cx).canvas().node(&panel).cloned())
        .unwrap();
    assert_eq!(
        node.parent,
        Some(Item::Agent {
            worktree: repo.worktree.clone()
        })
    );
    // Only on the canvas, focused at 100%: its content is drawn.
    assert_eq!(cx.read(|cx| ws.read(cx).tab_of(id)), None);
    assert_eq!(camera(&ws, cx).zoom, 1.);
    let panel_selector: &'static str = Box::leak(format!("canvas-panel-{id}").into_boxed_str());
    assert!(cx.debug_bounds(panel_selector).is_some());

    // Its close button closes it (a diff isn't kept around, as with ⌘W).
    let close: &'static str = Box::leak(format!("canvas-node-close-panel-{id}").into_boxed_str());
    click(cx, close);
    assert!(cx.read(|cx| ws.read(cx).panel(id).is_none()));
    assert!(!items(&ws, cx).contains(&panel));
}

/// The one panel of `kind` open, and its node.
fn panel_node(ws: &Entity<Workspace>, kind: PanelType, cx: &mut VisualTestContext) -> Item {
    wait_until(cx, "the panel to open", |cx| {
        cx.read(|cx| (ws.read(cx).panels().iter()).any(|panel| panel.kind == kind))
    });
    let id = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .find(|panel| panel.kind == kind)
            .unwrap()
            .id
    });
    Item::Panel { id }
}

/// Asserts `child`'s node hangs from `parent`'s, right of it at its top.
fn assert_next_to(ws: &Entity<Workspace>, child: &Item, parent: &Item, cx: &VisualTestContext) {
    let (node, rect) = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        (
            canvas.node(child).cloned(),
            canvas.node(parent).unwrap().rect(),
        )
    });
    let node = node.expect("the panel's node");
    assert_eq!(node.parent.as_ref(), Some(parent));
    // `CHILD_GAP_X` right of it.
    assert_eq!((node.x, node.y), (rect.x + rect.w + 110., rect.y));
}

#[gpui::test]
fn a_panel_opened_from_a_nodes_menu_goes_right_next_to_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };

    // From the (started) task's menu: its Task panel, in its flow.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-open-panel");
    let overview = panel_node(&ws, PanelType::Task, cx);
    assert_in_flow(&ws, &overview, &task("a"), cx);

    // Taken off, the task moved far away, and opened again from its menu: next to it where
    // it is now, not where the panel was.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&overview), cx);
        ws.update_canvas(|canvas| canvas.move_to(&task("a"), -3000., 2000.), cx);
        // In view at the top left, for all of its menu.
        let camera = Camera {
            x: 3100.,
            y: -1900.,
            zoom: 1.,
        };
        ws.update_canvas(|canvas| canvas.camera = camera, cx);
    });
    cx.run_until_parked();
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-open-panel");
    assert_in_flow(&ws, &overview, &task("a"), cx);

    // From an agent's menu, its task's flow dragged away: in its flow, right of the agent.
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(
            |canvas| {
                let flow = canvas.with_flows(std::slice::from_ref(&agent));
                canvas.move_by(&flow, 2500., -1500.);
            },
            cx,
        );
        ws.canvas_focus(&agent, cx);
    });
    cx.run_until_parked();
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-diff");
    let diff = panel_node(&ws, PanelType::Diff, cx);
    assert_in_flow(&ws, &diff, &agent, cx);
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-review");
    let review = panel_node(&ws, PanelType::Review, cx);
    assert_in_flow(&ws, &review, &agent, cx);
}

/// Asserts `child`'s node hangs from `parent`'s and is in its flow: right of it, inside its
/// frame (past `parent`'s ports when it waits on the user).
fn assert_in_flow(ws: &Entity<Workspace>, child: &Item, parent: &Item, cx: &VisualTestContext) {
    let (node, rect, frame, flows) = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        let task = canvas.flow_of(parent).unwrap();
        (
            canvas.node(child).cloned().unwrap(),
            canvas.node(parent).unwrap().rect(),
            canvas.frame(task).unwrap(),
            (canvas.flow_of(child).map(str::to_string), task.to_string()),
        )
    });
    assert_eq!(node.parent.as_ref(), Some(parent));
    assert_eq!(flows.0.as_deref(), Some(flows.1.as_str()));
    let child = node.rect();
    assert!(child.x >= rect.x + rect.w + canvas::FLOW_GAP_X);
    assert!(child.x + child.w <= frame.x + frame.w && child.y >= frame.y);
    assert!(child.y + child.h <= frame.y + frame.h);
}

#[gpui::test]
fn a_started_tasks_node_menu_finishes_it_in_its_task_panel(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 600.), cx);
    add_task(&ws, "a", (0., 0.), cx);

    // Not for a task not started yet (checked first: gpui keeps a removed row's bounds).
    node_menu(cx, "task-b");
    assert!(cx.debug_bounds("canvas-menu-open-panel").is_some());
    assert!(cx.debug_bounds("canvas-menu-finish").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // A started one's: its Task panel in its flow, its finish confirm shown with the agent's
    // worktree.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-finish");
    let overview = panel_node(&ws, PanelType::Task, cx);
    assert_in_flow(&ws, &overview, &task("a"), cx);
    let view = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws
            .panels()
            .iter()
            .find(|p| p.kind == PanelType::Task)
            .unwrap();
        panel
            .view
            .clone()
            .downcast::<plex::task_view::TaskView>()
            .unwrap()
    });
    wait_until(cx, "the finish confirm's row", |cx| {
        cx.read(|cx| {
            view.read(cx)
                .finishing()
                .is_some_and(|rows| rows.len() == 1)
        })
    });
}

#[gpui::test]
fn a_blocked_tasks_node_runs_its_chain_and_stops_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // B waits on C, neither started.
    let mut state = state(&repo);
    state.tasks.push(Task {
        id: "c".into(),
        title: "Task C".into(),
        stage: Stage::Todo,
        ..Task::default()
    });
    state.tasks[1].depends_on = vec!["c".into()];
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "c", (0., 600.), cx);
    add_task(&ws, "b", (0., 0.), cx);
    let saved = |id: &str, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
            .unwrap()
    };
    let stage = |id: &str, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).canvas_task(id, cx).unwrap().stage)
    };

    // C, not blocked, offers no chain action (checked first: gpui keeps a removed row's
    // bounds).
    node_menu(cx, "task-c");
    assert!(cx.debug_bounds("canvas-menu-run").is_some());
    assert!(cx.debug_bounds("canvas-menu-run-chain").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    // B's Run chain: C runs, B waits on it, queued.
    node_menu(cx, "task-b");
    assert!(cx.debug_bounds("canvas-menu-stop-chain").is_none());
    click(cx, "canvas-menu-run-chain");
    assert_eq!(saved("c", cx).stage, Stage::Started);
    assert!(saved("c", cx).auto);
    assert!(saved("b", cx).chained);
    assert_eq!(saved("b", cx).stage, Stage::Todo);
    assert_eq!(stage("b", cx), "To do · queued: runs after c");

    // Then its Stop chain takes it off the queue.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-stop-chain");
    assert!(!saved("b", cx).chained);
    assert_eq!(stage("b", cx), "To do");
}

#[gpui::test]
fn a_task_queued_by_run_chain_gets_no_ports_until_its_chain_stops(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // B waits on C, neither started.
    let mut state = state(&repo);
    state.tasks.push(Task {
        id: "c".into(),
        title: "Task C".into(),
        stage: Stage::Todo,
        ..Task::default()
    });
    state.tasks[1].depends_on = vec!["c".into()];
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "c", (0., 600.), cx);
    add_task(&ws, "b", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let ports_of = |id: &str, cx: &VisualTestContext| {
        (drawn_ports(&ws, cx).into_iter()).find(|(task, _, _)| task == id)
    };
    assert!(ports_of("b", cx).is_some());

    // Run chain: B queued, no ports on it.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-run-chain");
    assert!(saved_task(&ws, "b", cx).unwrap().chained);
    assert_eq!(ports_of("b", cx), None);

    // B focused, Enter on the canvas doesn't start it.
    node_menu(cx, "task-b");
    cx.simulate_keystrokes("escape");
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(saved_task(&ws, "b", cx).unwrap().stage, Stage::Todo);

    // Off the queue, its ports are back.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-stop-chain");
    assert!(!saved_task(&ws, "b", cx).unwrap().chained);
    let (_, node, titles) = ports_of("b", cx).unwrap();
    assert_eq!(node, task("b"));
    assert_eq!(titles[0], "Start");
}

#[gpui::test]
fn a_task_added_to_a_running_chain_gets_no_ports(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // C is started; B, to do, waits on nothing yet.
    let mut state = state(&repo);
    state.tasks.push(Task {
        id: "c".into(),
        title: "Task C".into(),
        stage: Stage::Started,
        ..Task::default()
    });
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let ports_of = |id: &str, cx: &VisualTestContext| {
        (drawn_ports(&ws, cx).into_iter()).find(|(task, _, _)| task == id)
    };
    assert!(ports_of("b", cx).is_some());

    // Its menu's Add to chain… opens its Task panel's picker; B after C: queued, no ports.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-add-to-chain");
    click(cx, "task-chain-option-c");
    assert!(saved_task(&ws, "b", cx).unwrap().chained);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_task("b", cx).unwrap().stage),
        "To do · queued: runs after c"
    );
    assert_eq!(ports_of("b", cx), None);
}

/// Saved task `id`, if it's still there.
fn saved_task(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> Option<Task> {
    cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
}

#[gpui::test]
fn a_proposed_tasks_node_is_discarded_from_its_menu(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let proposed = ws.update(cx, |ws, cx| ws.propose_task("p", "Fix login", "", cx));
    assert_eq!(proposed.as_deref(), Ok("p"));
    add_task(&ws, "p", (0., 0.), cx);
    add_task(&ws, "b", (0., 600.), cx);

    // Accept and Discard, as its Task panel; no Delete task… besides.
    node_menu(cx, "task-p");
    assert!(cx.debug_bounds("canvas-menu-accept").is_some());
    assert!(cx.debug_bounds("canvas-menu-delete").is_none());
    click(cx, "canvas-menu-discard");
    assert!(saved_task(&ws, "p", cx).is_none());
    assert_eq!(items(&ws, cx), [task("b")]);
}

#[gpui::test]
fn a_started_tasks_node_pauses_and_resumes_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);

    node_menu(cx, "task-a");
    assert!(cx.debug_bounds("canvas-menu-resume").is_none());
    click(cx, "canvas-menu-pause");
    assert!(saved_task(&ws, "a", cx).unwrap().paused);
    assert_eq!(
        cx.read(|cx| ws.read(cx).task_state("a")),
        Some(TaskState::Paused)
    );

    node_menu(cx, "task-a");
    click(cx, "canvas-menu-resume");
    assert!(!saved_task(&ws, "a", cx).unwrap().paused);
}

#[gpui::test]
fn a_tasks_node_opens_its_review_and_asks_for_a_walkthrough(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 600.), cx);
    // B has no agents: nothing to review or walk through.
    node_menu(cx, "task-b");
    assert!(cx.debug_bounds("canvas-menu-task-review").is_none());
    assert!(cx.debug_bounds("canvas-menu-walkthrough").is_none());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();

    node_menu(cx, "task-a");
    assert!(cx.debug_bounds("canvas-menu-walkthrough").is_some());
    click(cx, "canvas-menu-task-review");
    let kinds = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .map(|panel| panel.kind)
            .collect::<Vec<_>>()
    });
    assert!(kinds.contains(&PanelType::TaskReview));
}

#[gpui::test]
fn a_tasks_node_is_archived_edited_and_deleted_from_its_menu(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    state.tasks.push(Task {
        id: "c".into(),
        title: "Task C".into(),
        stage: Stage::Todo,
        ..Task::default()
    });
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "c", (0., 1200.), cx);
    add_task(&ws, "b", (0., 600.), cx);
    // A started task isn't archived (or edited) until it's finished.
    node_menu(cx, "task-a");
    assert!(cx.debug_bounds("canvas-menu-archive").is_none());
    assert!(cx.debug_bounds("canvas-menu-edit").is_none());
    node_menu(cx, "task-a");

    // B's Archive takes its node off.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-archive");
    assert!(saved_task(&ws, "b", cx).unwrap().archived);
    assert!(!items(&ws, cx).contains(&task("b")));

    // C's Edit opens its Task panel's edit form.
    node_menu(cx, "task-c");
    click(cx, "canvas-menu-edit");
    let editing = cx.read(|cx| {
        let ws = ws.read(cx);
        (ws.panels().iter())
            .filter_map(|panel| {
                panel
                    .view
                    .clone()
                    .downcast::<plex::task_view::TaskView>()
                    .ok()
            })
            .any(|view| {
                let view = view.read(cx);
                view.editing() && view.task().is_some_and(|task| task.id == "c")
            })
    });
    assert!(editing);

    // Its Delete task… asks first.
    node_menu(cx, "task-c");
    click(cx, "canvas-menu-delete");
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    assert!(saved_task(&ws, "c", cx).is_none());
    assert!(!items(&ws, cx).contains(&task("c")));
}

#[gpui::test]
fn the_task_searchs_row_buttons_act_with_the_list_left_open(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let proposed = ws.update(cx, |ws, cx| ws.propose_task("p", "Fix login", "", cx));
    assert_eq!(proposed.as_deref(), Ok("p"));
    cx.dispatch_action(plex::canvas_view::AddTask);
    cx.run_until_parked();
    cx.simulate_input("Fix login");
    assert_eq!(search_matches(&ws, cx), Some(vec!["Fix login".to_string()]));

    // Accept: a task to do, the row now offering Start / Run and Archive; nothing on the canvas.
    assert!(cx.debug_bounds("palette-row-0-discard").is_some());
    click(cx, "palette-row-0-accept");
    assert_eq!(saved_task(&ws, "p", cx).unwrap().stage, Stage::Todo);
    assert_eq!(search_matches(&ws, cx), Some(vec!["Fix login".to_string()]));
    assert!(cx.debug_bounds("palette-row-0-start").is_some());
    assert!(cx.debug_bounds("palette-row-0-archive").is_some());
    assert!(items(&ws, cx).is_empty());

    // Archive: put away, so out of All's rows, the list still open.
    click(cx, "palette-row-0-archive");
    assert!(saved_task(&ws, "p", cx).unwrap().archived);
    assert_eq!(search_matches(&ws, cx), Some(vec![]));

    // Pause on a started task's row, then Enter still puts its node on the canvas.
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    cx.dispatch_action(plex::canvas_view::AddTask);
    cx.run_until_parked();
    cx.simulate_input("Task A");
    click(cx, "palette-row-0-pause");
    assert!(saved_task(&ws, "a", cx).unwrap().paused);
    assert!(cx.debug_bounds("palette-row-0-resume").is_some());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_items(&ws, &a_flow(&repo), cx);
    assert_eq!(search_matches(&ws, cx), None);
}

#[gpui::test]
fn a_panel_shown_in_canvas_mode_leaves_its_tab_and_goes_back_after(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| ws.read(cx).tab_of(id)), Some(0));

    toggle(cx);
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(id, window, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| ws.read(cx).tab_of(id)), None);
    assert!(cx.read(|cx| ws.read(cx).on_canvas(id)));
    let focused = cx.read(|cx| ws.read(cx).panel(id).unwrap().focus_handle.clone());
    assert!(cx.update(|window, cx| focused.contains_focused(window, cx)));

    // Out of canvas mode, showing it puts it in a tab, off the canvas.
    toggle(cx);
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(id, window, cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).tab_of(id)).is_some());
    assert!(!cx.read(|cx| ws.read(cx).on_canvas(id)));
}

#[gpui::test]
fn dragging_moves_a_node_and_shift_brings_its_children(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // Clear of the task list docked at the top left.
    let clear = Camera {
        x: 400.,
        y: 300.,
        zoom: 1.,
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = clear, cx);
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let before = position(&ws, &agent, cx);
    // In its flow, the task node moves alone too.
    let from = center(cx, "canvas-node-task-a");
    drag(cx, from, from + point(px(20.), px(0.)), Modifiers::none());
    assert_eq!(position(&ws, &task("a"), cx), (20., 0.));
    assert_eq!(position(&ws, &agent, cx), before);
    // Out of a flow, its children come along only with ⇧.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.flows.clear();
                canvas.move_by(&[task("a")], -20., 0.);
            },
            cx,
        )
    });

    let from = center(cx, "canvas-node-task-a");
    drag(cx, from, from + point(px(100.), px(40.)), Modifiers::none());
    assert_eq!(position(&ws, &task("a"), cx), (100., 40.));
    assert_eq!(position(&ws, &agent, cx), before);

    let from = center(cx, "canvas-node-task-a");
    drag(cx, from, from + point(px(50.), px(0.)), Modifiers::shift());
    assert_eq!(position(&ws, &task("a"), cx), (150., 40.));
    assert_eq!(position(&ws, &agent, cx), (before.0 + 50., before.1));
}

#[gpui::test]
fn a_flows_nodes_and_task_node_drag_alone_its_frame_label_drags_the_flow(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // Clear of the task list docked at the top left.
    let clear = Camera {
        x: 400.,
        y: 300.,
        zoom: 1.,
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = clear, cx);
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let slot = position(&ws, &agent, cx);

    // Its agent dragged out of the frame: only it moves, it stays in its flow, and the next
    // layout leaves it there.
    let from = center(cx, "canvas-node-agent-wt-agent");
    drag(
        cx,
        from,
        from + point(px(300.), px(200.)),
        Modifiers::none(),
    );
    let moved = (slot.0 + 300., slot.1 + 200.);
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));
    assert_eq!(position(&ws, &agent, cx), moved);
    ws.update(cx, |ws, cx| ws.canvas_lay_out(&[], cx));
    assert_eq!(position(&ws, &agent, cx), moved);
    let (flow, frame) = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        (
            canvas.flow_of(&agent).map(str::to_string),
            canvas.frame("a").unwrap(),
        )
    });
    assert_eq!(flow.as_deref(), Some("a"));
    assert!(frame.y + frame.h > moved.1);

    // Its task node dragged inside the frame: only it moves, the agent stays, also after the
    // layout on the drop; the frame wraps them where they are.
    let from = center(cx, "canvas-node-task-a");
    drag(
        cx,
        from,
        from + point(px(-40.), px(300.)),
        Modifiers::none(),
    );
    assert_eq!(position(&ws, &task("a"), cx), (-40., 300.));
    assert_eq!(position(&ws, &agent, cx), moved);
    ws.update(cx, |ws, cx| ws.canvas_lay_out(&[task("a")], cx));
    assert_eq!(position(&ws, &task("a"), cx), (-40., 300.));
    assert_eq!(position(&ws, &agent, cx), moved);
    let frame = cx.read(|cx| ws.read(cx).canvas().frame("a").unwrap());
    assert_eq!(frame.x, -40. - plex::canvas::FRAME_PAD);
    assert!(frame.y < moved.1 && frame.y + frame.h > 300. + task("a").size().1);

    // Its frame's label drags the whole flow, the task and agent where they were put in it.
    let from = center(cx, "canvas-frame-label-a");
    drag(cx, from, from + point(px(100.), px(50.)), Modifiers::none());
    assert_eq!(position(&ws, &task("a"), cx), (60., 350.));
    assert_eq!(position(&ws, &agent, cx), (moved.0 + 100., moved.1 + 50.));

    // Reset layout, on the task's menu: back in its slot from the task node.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-reset-layout");
    assert_eq!(position(&ws, &task("a"), cx), (60., 350.));
    assert_eq!(position(&ws, &agent, cx), (slot.0 + 60., slot.1 + 350.));
    let placed = cx.read(|cx| ws.read(cx).canvas().placed_by_hand("a"));
    assert!(!placed);
}

#[gpui::test]
fn focus_centers_a_node_and_a_panel_at_100_percent(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (500., 300.), cx);
    ws.update(cx, |ws, cx| ws.canvas_zoom(0.4, cx));
    cx.run_until_parked();
    assert!((camera(&ws, cx).zoom - 0.4).abs() < 1e-6);

    node_menu(cx, "task-a");
    click(cx, "canvas-menu-focus");
    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    let (w, h): (f32, f32) = (size.width.into(), size.height.into());
    let camera = camera(&ws, cx);
    let (cx_, cy) = camera.to_screen((500. + 150., 300. + 56.));
    assert!((cx_ - w / 2.).abs() < 0.5 && (cy - h / 2.).abs() < 0.5);
    assert!(camera.zoom > 1.);

    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    let camera = self::camera(&ws, cx);
    assert_eq!(camera.zoom, 1.);
    let rect = cx.read(|cx| {
        ws.read(cx)
            .canvas()
            .node(&Item::Panel { id })
            .unwrap()
            .rect()
    });
    let (px_, py) = camera.to_screen((rect.x + rect.w / 2., rect.y + rect.h / 2.));
    assert!((px_ - w / 2.).abs() < 0.5 && (py - h / 2.).abs() < 0.5);
}

#[gpui::test]
fn double_clicking_a_node_or_a_panel_header_focuses_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (500., 300.), cx);
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    let double_click = |cx: &mut VisualTestContext, selector: String| {
        let at = (cx.debug_bounds(selector.leak()).unwrap()).center();
        for click_count in [1, 2] {
            cx.simulate_event(MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
                first_mouse: false,
            });
            cx.simulate_event(MouseUpEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::none(),
                click_count,
            });
        }
        cx.run_until_parked();
    };

    ws.update(cx, |ws, cx| ws.canvas_zoom(0.4, cx));
    cx.run_until_parked();
    double_click(cx, format!("canvas-panel-header-{id}"));
    assert_eq!(camera(&ws, cx).zoom, 1.);
    assert!(centered(&ws, &Item::Panel { id }, cx));

    ws.update(cx, |ws, cx| ws.canvas_zoom(0.4, cx));
    cx.run_until_parked();
    double_click(cx, "canvas-node-task-a".into());
    assert!(camera(&ws, cx).zoom > 1.);
    assert!(centered(&ws, &task("a"), cx));
}

#[gpui::test]
fn double_clicking_a_frame_label_fits_the_task_area_without_moving_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(
            |canvas| {
                canvas.camera = Camera {
                    x: 400.,
                    y: 300.,
                    zoom: 0.5,
                }
            },
            cx,
        );
    });
    cx.run_until_parked();
    let positions = |cx: &VisualTestContext| {
        cx.read(|cx| {
            (ws.read(cx).canvas().nodes.iter())
                .map(|node| (node.item.clone(), node.x, node.y))
                .collect::<Vec<_>>()
        })
    };
    let before = positions(cx);
    let frame = cx.read(|cx| ws.read(cx).canvas().frame("a").unwrap());

    let at = center(cx, "canvas-frame-label-a");
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    cx.run_until_parked();

    // The camera fits the frame: centered on it, all of it in view.
    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    let (w, h): (f32, f32) = (size.width.into(), size.height.into());
    let camera = camera(&ws, cx);
    let (fx, fy) = camera.to_screen((frame.x + frame.w / 2., frame.y + frame.h / 2.));
    assert!((fx - w / 2.).abs() < 0.5 && (fy - h / 2.).abs() < 0.5);
    let (left, top) = camera.to_screen((frame.x, frame.y));
    let (right, bottom) = camera.to_screen((frame.x + frame.w, frame.y + frame.h));
    assert!(left >= 0. && top >= 0. && right <= w && bottom <= h);
    assert!(camera.zoom > 0.5);
    // Nothing moved, no drag left going, its task selected.
    assert_eq!(positions(cx), before);
    cx.simulate_mouse_move(
        at + point(px(80.), px(80.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(positions(cx), before);
    let selected = cx.read(|cx| ws.read(cx).canvas().selected.clone());
    assert_eq!(selected, [task("a")]);
}

#[gpui::test]
fn a_panel_shown_before_the_canvas_is_drawn_is_centered_once_it_is(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // As at launch: in canvas mode, a panel shown before the canvas was first drawn.
    let id = ws.update_in(cx, |ws, window, cx| {
        ws.toggle_canvas_mode(window, cx);
        ws.open_notes(window, cx)
    });
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).canvas_focus_pending()));

    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    let (w, h): (f32, f32) = (size.width.into(), size.height.into());
    assert!(w > 0. && h > 0.);
    let camera = camera(&ws, cx);
    assert_eq!(camera.zoom, 1.);
    let rect = cx.read(|cx| {
        ws.read(cx)
            .canvas()
            .node(&Item::Panel { id })
            .unwrap()
            .rect()
    });
    let (px_, py) = camera.to_screen((rect.x + rect.w / 2., rect.y + rect.h / 2.));
    assert!((px_ - w / 2.).abs() < 0.5 && (py - h / 2.).abs() < 0.5);
}

#[gpui::test]
fn the_canvas_is_saved_and_comes_back_without_what_is_gone(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let saved = {
        let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
        toggle(cx);
        add_task(&ws, "a", (10., 20.), cx);
        add_task(&ws, "b", (10., 400.), cx);
        ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
        let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
        cx.run_until_parked();
        assert!(cx.read(|cx| ws.read(cx).on_canvas(id)));
        cx.read(|cx| ws.read(cx).snapshot(cx))
    };
    assert!(saved.canvas_mode);
    // Tasks a and b, a's lead and agent, the notes panel.
    assert_eq!(saved.canvas.nodes.len(), 5);
    let json = serde_json::to_string(&saved).unwrap();
    let mut loaded: WorkspaceState = serde_json::from_str(&json).unwrap();
    // Task B was deleted meanwhile.
    loaded.tasks.retain(|task| task.id != "b");

    let (ws, cx2) = open_workspace(cx, &tmp, &loaded, &repo);
    assert!(cx2.read(|cx| ws.read(cx).canvas_mode()));
    let restored = items(&ws, cx2);
    assert_eq!(restored.len(), 4);
    assert_eq!(restored[0], task("a"));
    assert!(restored.contains(&Item::Lead { task: "a".into() }));
    assert_eq!(position(&ws, &task("a"), cx2), (10., 20.));
    assert!(!restored.contains(&task("b")));
    let notes = cx2.read(|cx| {
        (ws.read(cx).panels().iter())
            .find(|panel| panel.kind == PanelType::Notes)
            .unwrap()
            .id
    });
    assert!(restored.contains(&Item::Panel { id: notes }));
    assert_eq!(cx2.read(|cx| ws.read(cx).tab_of(notes)), None);
}

#[gpui::test]
fn typing_reaches_a_terminal_on_the_canvas(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let dir = repo.worktree.clone();
    ws.update_in(cx, |ws, window, cx| ws.new_terminal_in(dir, window, cx));
    cx.run_until_parked();
    let (id, view) = cx.read(|cx| {
        let panel = (ws.read(cx).panels().iter())
            .find(|panel| panel.kind == PanelType::Terminal)
            .unwrap();
        let view = panel
            .view
            .clone()
            .downcast::<plex::terminal_view::TerminalView>();
        (panel.id, view.unwrap())
    });
    assert!(cx.read(|cx| ws.read(cx).on_canvas(id)));
    assert!(cx.debug_bounds("terminal").is_some());

    cx.simulate_input("echo canvas$((2+3))");
    cx.simulate_keystrokes("enter");
    let terminal = cx.read(|cx| view.read(cx).terminal().clone());
    wait_until(cx, "the shell to echo", |cx| {
        cx.read(|cx| terminal.read(cx).screen_text().contains("canvas5"))
    });
}

/// `item`'s node: its rect (x, y, w, h) and content size.
fn node(
    ws: &Entity<Workspace>,
    item: &Item,
    cx: &VisualTestContext,
) -> ((f32, f32, f32, f32), f32) {
    cx.read(|cx| {
        let node = ws.read(cx).canvas().node(item).unwrap();
        let rect = node.rect();
        ((rect.x, rect.y, rect.w, rect.h), node.scale)
    })
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

#[gpui::test]
fn dragging_a_nodes_sides_resizes_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    // A card's right side widens it, without moving it or panning.
    let from = center(cx, "canvas-resize-task-a-right");
    drag(cx, from, from + point(px(50.), px(0.)), Modifiers::none());
    assert_eq!(node(&ws, &task("a"), cx).0, (0., 0., 350., 112.));
    assert_eq!(camera(&ws, cx), Camera::default());
    // Its left side moves it, keeping its right side.
    let from = center(cx, "canvas-resize-task-a-left");
    drag(cx, from, from + point(px(40.), px(0.)), Modifiers::none());
    assert_eq!(node(&ws, &task("a"), cx).0, (40., 0., 310., 112.));

    // A panel's corner, over its content, at half the zoom: twice as far in the world.
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| ws.canvas_zoom(0.5, cx));
    cx.run_until_parked();
    let panel = Item::Panel { id };
    let ((x, y, w, h), _) = node(&ws, &panel, cx);
    let corner = leak(format!("canvas-resize-panel-{id}-bottom-right"));
    let from = center(cx, corner);
    drag(cx, from, from + point(px(30.), px(-20.)), Modifiers::none());
    assert_eq!(node(&ws, &panel, cx).0, (x, y, w + 60., h - 40.));
    // The drawn node follows.
    let drawn = cx
        .debug_bounds(leak(format!("canvas-node-panel-{id}")))
        .unwrap();
    assert_eq!(drawn.size.width, px((w + 60.) * 0.5));
    assert_eq!(drawn.size.height, px((h - 40.) * 0.5));
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(panel)
    );
}

#[gpui::test]
fn a_nodes_content_size_changes_apart_from_the_zoom(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    let panel = Item::Panel { id };
    let size = node(&ws, &panel, cx).0;

    // A panel's header: bigger, then back to 100% by its percentage.
    let reset = leak(format!("canvas-scale-header-reset-panel-{id}"));
    click(cx, leak(format!("canvas-scale-header-up-panel-{id}")));
    assert_eq!(node(&ws, &panel, cx), (size, 1.1));
    click(cx, reset);
    assert_eq!(node(&ws, &panel, cx).1, 1.);
    click(cx, leak(format!("canvas-scale-header-down-panel-{id}")));
    assert_eq!(node(&ws, &panel, cx).1, 0.9);
    // Its content is drawn while the camera zoom times its size is big enough.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.set_scale(&panel, 0.5), cx);
        ws.canvas_zoom(0.9, cx);
    });
    cx.run_until_parked();
    // (Not while it has focus: a click on the empty canvas takes it.)
    cx.simulate_click(point(px(5.), px(5.)), Modifiers::none());
    cx.run_until_parked();
    let placeholder = leak(format!("canvas-panel-placeholder-{id}"));
    assert!(cx.debug_bounds(placeholder).is_some());

    // A card's "⋮" menu, which stays open; then ⌥= / ⌥0 on the selected node.
    add_task(&ws, "a", (2000., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("a"), cx));
    cx.run_until_parked();
    node_menu(cx, "task-a");
    click(cx, "canvas-scale-menu-down-task-a");
    click(cx, "canvas-scale-menu-down-task-a");
    assert_eq!(node(&ws, &task("a"), cx).1, 0.8);
    click(cx, "canvas-scale-menu-reset-task-a");
    assert_eq!(node(&ws, &task("a"), cx).1, 1.);
    cx.simulate_keystrokes("escape");
    click(cx, "canvas-node-task-a");
    cx.simulate_keystrokes("alt-=");
    assert_eq!(node(&ws, &task("a"), cx).1, 1.1);
    cx.simulate_keystrokes("alt-0");
    assert_eq!(node(&ws, &task("a"), cx).1, 1.);
    // The node's own size never changed.
    assert_eq!(node(&ws, &task("a"), cx).0.2, 300.);
}

/// Sets `item`'s node to `h` tall (world), dragging its bottom side.
fn set_height(ws: &Entity<Workspace>, item: &Item, h: f32, cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                let from = canvas.node(item).unwrap().rect();
                canvas.resize(item, from, Sides { x: 0, y: 1 }, (0., h - from.h));
            },
            cx,
        )
    });
    cx.run_until_parked();
}

/// Whether the drawn `selector` ends inside task `id`'s node.
fn fits(cx: &mut VisualTestContext, id: &str, selector: &str) -> bool {
    let block = cx.debug_bounds(leak(selector.to_string())).unwrap();
    let node = cx
        .debug_bounds(leak(format!("canvas-node-task-{id}")))
        .unwrap();
    block.bottom() <= node.bottom()
}

/// Whether the drawn `selector` ends inside task `id`'s node with little room to spare under
/// it: the node's level shows as soon as its content fits.
fn fits_snugly(cx: &mut VisualTestContext, id: &str, selector: &str) -> bool {
    let block = cx.debug_bounds(leak(selector.to_string())).unwrap();
    let node = cx
        .debug_bounds(leak(format!("canvas-node-task-{id}")))
        .unwrap();
    // Its padding, and a pixel or two the estimate rounds up.
    let spare = f32::from(node.bottom() - block.bottom());
    if !(0. ..16.).contains(&spare) {
        eprintln!("{selector}: {spare} under it in {node:?}");
    }
    (0. ..16.).contains(&spare)
}

/// The level task `id`'s node shows, as drawn.
fn level_of(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> TaskLevel {
    let ((_, _, w, h), _) = node(ws, &task(id), cx);
    cx.read(|cx| canvas_view::task_level_at(ws.read(cx), id, (w, h), cx).unwrap())
}

/// The smallest height task `id`'s node shows `level` from, at its width.
fn reaches(ws: &Entity<Workspace>, id: &str, level: TaskLevel, cx: &VisualTestContext) -> f32 {
    let ((_, _, w, _), _) = node(ws, &task(id), cx);
    let starts = cx.read(|cx| {
        (113..2000)
            .map(|h| h as f32)
            .find(|h| canvas_view::task_level_at(ws.read(cx), id, (w, *h), cx) >= Some(level))
            .unwrap()
    });
    fills(ws, &task(id), starts, cx)
}

/// The height node `item` (at its width) shows all of the level it starts showing at `starts`
/// from: a level shows before all of it fits, clipped.
fn fills(ws: &Entity<Workspace>, item: &Item, starts: f32, cx: &VisualTestContext) -> f32 {
    let ((_, _, w, _), _) = node(ws, item, cx);
    let full = cx.read(|cx| canvas_view::full_h_at(ws.read(cx), item, (w, starts), cx));
    full.unwrap().ceil().max(starts)
}

#[gpui::test]
fn a_task_node_shows_more_as_it_is_resized(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // A typical task: two agents, and a summary longer than the node shows at first.
    let second = repo.root.parent().unwrap().join("wt-second");
    git(
        &repo.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "a/second",
            second.to_str().unwrap(),
        ],
    );
    let mut state = state(&repo);
    let task_a = &mut state.tasks[0];
    task_a.summary = "Make the canvas richer.\n".repeat(8);
    let mut agent = task_a.agents[0].clone();
    (agent.name, agent.branch, agent.worktree) = ("second".into(), "a/second".into(), second);
    task_a.agents.push(agent);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let level = |cx: &VisualTestContext| level_of(&ws, "a", cx);

    // At its usual size: the compact card.
    assert_eq!(level(cx), TaskLevel::Compact);
    assert!(cx.debug_bounds("canvas-task-a").is_some());
    assert!(cx.debug_bounds("canvas-task-a-agent-status").is_none());

    // Dragged taller: a status line per agent, as soon as they fit.
    let status = reaches(&ws, "a", TaskLevel::Status, cx);
    let from = center(cx, "canvas-resize-task-a-bottom");
    drag(
        cx,
        from,
        from + point(px(0.), px(status - 112.)),
        Modifiers::none(),
    );
    assert_eq!(level(cx), TaskLevel::Status);
    assert!(cx.debug_bounds("canvas-task-a-agent-status-1").is_some());
    assert!(fits_snugly(cx, "a", "canvas-task-a-agent-status"));
    assert!(cx.debug_bounds("canvas-task-a-worktrees").is_none());

    // Then each agent's worktree, its status moved onto it.
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Worktrees, cx),
        cx,
    );
    assert_eq!(level(cx), TaskLevel::Worktrees);
    assert!(cx.debug_bounds("canvas-task-a-worktree-1").is_some());
    assert!(cx.debug_bounds("canvas-task-a-pr-0").is_some());
    assert!(fits_snugly(cx, "a", "canvas-task-a-worktrees"));
    assert!(
        cx.debug_bounds("canvas-task-a-worktree-buttons-0")
            .is_none()
    );

    // Then the worktrees' buttons, and the task's actions; both work.
    let buttons = reaches(&ws, "a", TaskLevel::Buttons, cx);
    set_height(&ws, &task("a"), buttons, cx);
    assert_eq!(level(cx), TaskLevel::Buttons);
    assert!(
        cx.debug_bounds("canvas-task-a-worktree-buttons-1")
            .is_some()
    );
    assert!(fits_snugly(cx, "a", "canvas-task-a-actions"));
    // Drawn at its size, as edges measure it.
    let drawn = cx.debug_bounds("canvas-node-task-a").unwrap();
    assert_eq!(drawn.size.height, px(buttons));
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    // Started: its agents are in its flow; hidden, then shown again.
    assert!(items(&ws, cx).contains(&agent));
    click(cx, "canvas-task-a-action-agents");
    assert!(!items(&ws, cx).contains(&agent));
    click(cx, "canvas-task-a-action-agents");
    assert!(items(&ws, cx).contains(&agent));
    let panels = |cx: &VisualTestContext, kind| {
        cx.read(|cx| {
            (ws.read(cx).panels().iter())
                .filter(|panel| panel.kind == kind)
                .count()
        })
    };
    assert_eq!(panels(cx, PanelType::Diff), 0);
    click(cx, "canvas-task-a-worktree-0-open-diff");
    assert_eq!(panels(cx, PanelType::Diff), 1);
    // The diff opened on the canvas, focused: the task's node back on top.
    ws.update(cx, |ws, cx| ws.canvas_select(Some(task("a")), cx));
    // Focusing the diff moved the camera past the flow's lead and agents: back to the task.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("canvas-task-a-summary").is_none());

    // Then its summary, a few lines of it, all of it on "Show more".
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Description, cx),
        cx,
    );
    assert_eq!(level(cx), TaskLevel::Description);
    assert!(cx.debug_bounds("canvas-task-a-summary").is_some());
    assert!(fits_snugly(cx, "a", "canvas-task-a-actions"));
    let clamped = cx
        .debug_bounds("canvas-task-a-summary")
        .unwrap()
        .size
        .height;
    click(cx, "canvas-task-a-summary-toggle");
    let expanded = cx
        .debug_bounds("canvas-task-a-summary")
        .unwrap()
        .size
        .height;
    assert!(expanded > clamped);
    // The node grows to show it all.
    assert!(fits(cx, "a", "canvas-task-a-actions"));
    click(cx, "canvas-task-a-summary-toggle");
    assert_eq!(
        cx.debug_bounds("canvas-task-a-summary")
            .unwrap()
            .size
            .height,
        clamped
    );

    // Past all it shows: a way to the full Task panel.
    set_height(&ws, &task("a"), reaches(&ws, "a", TaskLevel::Full, cx), cx);
    assert_eq!(level(cx), TaskLevel::Full);
    assert!(fits_snugly(cx, "a", "canvas-task-a-open-panel"));
    click(cx, "canvas-task-a-open-panel");
    assert_eq!(panels(cx, PanelType::Task), 1);

    // Bigger content needs a bigger node: at 200% it's too narrow for more than the card.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.set_scale(&task("a"), 2.), cx)
    });
    cx.run_until_parked();
    assert_eq!(level(cx), TaskLevel::Compact);
}

#[gpui::test]
fn a_task_node_with_less_to_show_reaches_its_levels_sooner(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    // A: one agent, no summary; B: no agents.
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 1000.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    assert_eq!(level_of(&ws, "a", cx), TaskLevel::Compact);

    // Its worktree's buttons and its actions as soon as they fit: no big gap under them.
    let buttons = reaches(&ws, "a", TaskLevel::Buttons, cx);
    assert!(buttons < 250., "{buttons}");
    set_height(&ws, &task("a"), buttons, cx);
    // Without a summary, as much as Description shows.
    assert_eq!(level_of(&ws, "a", cx), TaskLevel::Description);
    assert!(
        cx.debug_bounds("canvas-task-a-worktree-buttons-0")
            .is_some()
    );
    assert!(fits_snugly(cx, "a", "canvas-task-a-actions"));
    // Nothing to describe: the Task panel's button next.
    set_height(&ws, &task("a"), reaches(&ws, "a", TaskLevel::Full, cx), cx);
    assert_eq!(level_of(&ws, "a", cx), TaskLevel::Full);
    assert!(fits_snugly(cx, "a", "canvas-task-a-open-panel"));
    // Taller than it needs: the room left at the bottom, its content as it was.
    let open = cx.debug_bounds("canvas-task-a-open-panel").unwrap();
    set_height(&ws, &task("a"), 600., cx);
    assert_eq!(cx.debug_bounds("canvas-task-a-open-panel").unwrap(), open);

    // No agents: its actions and the Task panel's button.
    set_height(&ws, &task("b"), reaches(&ws, "b", TaskLevel::Full, cx), cx);
    assert_eq!(level_of(&ws, "b", cx), TaskLevel::Full);
    assert!(fits_snugly(cx, "b", "canvas-task-b-open-panel"));
}

#[gpui::test]
fn an_agents_menu_on_its_tasks_node_opens_its_panels_next_to_the_task(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // Its agent at work, on a line long enough to wrap: room for the Status level.
    let claude = work(&ws, &tmp, &repo.worktree, "do a long and winding thing", cx);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // Its agents hidden from its flow.
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", false, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    // Its line's click focuses its Claude.
    let focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let ws = ws.read(cx);
            ws.panel(claude)
                .unwrap()
                .focus_handle
                .contains_focused(window, cx)
        })
    };

    // At the Status level, its line's "⋮": the agent node's menu, not its line's click.
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Status, cx),
        cx,
    );
    assert_eq!(level_of(&ws, "a", cx), TaskLevel::Status);
    assert!(!focused(cx));
    click(cx, "canvas-task-a-agent-menu-0");
    assert!(cx.debug_bounds("canvas-menu").is_some());
    assert!(cx.debug_bounds("canvas-menu-open-panel").is_some());
    assert!(!focused(cx));
    // Its agent isn't on the canvas: nothing to focus or hide.
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    assert!(!items(&ws, cx).contains(&agent));
    click(cx, "canvas-menu-diff");
    let diff = panel_node(&ws, PanelType::Diff, cx);
    assert_in_flow(&ws, &diff, &task("a"), cx);
    assert!(!items(&ws, cx).contains(&agent));

    // On its worktree's row too, from the Worktrees level up.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&diff), cx);
        ws.canvas_select(Some(task("a")), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Buttons, cx),
        cx,
    );
    click(cx, "canvas-task-a-agent-menu-0");
    click(cx, "canvas-menu-review");
    let review = panel_node(&ws, PanelType::Review, cx);
    assert_in_flow(&ws, &review, &task("a"), cx);

    // Its Claude from the menu: focused, as a click on its row does.
    click(cx, "canvas-task-a-agent-menu-0");
    click(cx, "canvas-menu-open-panel");
    assert!(focused(cx));
}

/// A stand-in Claude for the agent in `worktree`, reported working on `doing` as its hooks
/// would (`plex --hook`); its panel.
fn work(
    ws: &Entity<Workspace>,
    tmp: &TempDir,
    worktree: &std::path::Path,
    doing: &str,
    cx: &mut VisualTestContext,
) -> plex::layout::PanelId {
    let (id, hook) = claude(ws, tmp, worktree, "true", cx);
    hook(&format!(
        r#""PreToolUse","tool_name":"Bash",
        "tool_input":{{"command":"true","description":"{doing}"}}"#
    ));
    wait_until(cx, "the agent at work", |cx| {
        cx.read(|cx| ws.read(cx).agent_status(id)) == Some(plex::agent_hook::Status::Working)
    });
    id
}

/// A stand-in Claude running `command` for the agent in `worktree`: its panel, and what reports
/// a hook event for it as its hooks would (`plex --hook`), given the event's name and the rest
/// of its fields.
fn claude(
    ws: &Entity<Workspace>,
    tmp: &TempDir,
    worktree: &std::path::Path,
    command: &str,
    cx: &mut VisualTestContext,
) -> (plex::layout::PanelId, impl Fn(&str) + use<>) {
    let session = uuid::Uuid::new_v4();
    let file = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let id = ws.update_in(cx, |ws, window, cx| {
        let id = ws
            .open_agent("Claude", command, worktree.to_path_buf(), window, cx)
            .unwrap();
        ws.add_agent(id, session, window, cx);
        id
    });
    cx.run_until_parked();
    // The watcher makes the folder.
    wait_until(cx, "the status folder", |_| file.parent().unwrap().is_dir());
    let hook = move |event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":{event}}}"#);
        plex::agent_hook::handle(&input, &file).unwrap();
    };
    (id, hook)
}

#[gpui::test]
fn long_text_wraps_inside_a_task_node(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    let words = "a rather long piece of text ".repeat(12);
    state.tasks[0].title = words.clone();
    state.tasks[0].summary = words.clone();
    state.tasks[0].agents[0].name = "an-agent-with-a-very-long-name-indeed".into();
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    let doing = "chase down every last place the long status text can come from";
    work(&ws, &tmp, &repo.worktree, doing, cx);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let inside = |cx: &mut VisualTestContext, selector: &str| {
        let node = cx.debug_bounds("canvas-node-task-a").unwrap();
        let drawn = cx.debug_bounds(leak(selector.to_string())).unwrap();
        drawn.left() >= node.left() && drawn.right() <= node.right()
    };

    // The title on two lines inside the node, at each level.
    for level in [TaskLevel::Compact, TaskLevel::Worktrees, TaskLevel::Full] {
        if level > TaskLevel::Compact {
            set_height(&ws, &task("a"), reaches(&ws, "a", level, cx), cx);
        }
        assert_eq!(level_of(&ws, "a", cx), level);
        assert!(inside(cx, "canvas-task-a-title"), "{level:?}");
        let title = cx.debug_bounds("canvas-task-a-title").unwrap();
        assert!(f32::from(title.size.height) > 40., "{level:?}: {title:?}");
    }
    // The summary and the live lines wrapped in it too, the long name cut short on its row,
    // its "⋮" in it.
    for selector in [
        "canvas-task-a-summary",
        "canvas-task-a-activity",
        "canvas-task-a-worktree-0",
        "canvas-task-a-worktree-0-live-activity",
        "canvas-task-a-agent-menu-0",
    ] {
        assert!(inside(cx, selector), "{selector}");
    }
    let wrapped = cx
        .debug_bounds("canvas-task-a-worktree-0-live-activity")
        .unwrap();
    assert!(f32::from(wrapped.size.height) > 30., "{wrapped:?}");
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Status, cx),
        cx,
    );
    assert_eq!(level_of(&ws, "a", cx), TaskLevel::Status);
    for selector in [
        "canvas-task-a-agent-status-0",
        "canvas-task-a-agent-status-0-activity",
        "canvas-task-a-agent-menu-0",
    ] {
        assert!(inside(cx, selector), "{selector}");
    }
}

/// `branch`'s PR node in `repo`.
fn pr_item(repo: &Repo, branch: &str) -> Item {
    Item::Pr {
        repo: repo.root.clone(),
        branch: branch.into(),
    }
}

/// `state(repo)` tracking a stack of `branches` (bottom first, each on the one below, the
/// bottom on main), numbered from 11.
fn tracking(repo: &Repo, branches: &[&str]) -> WorkspaceState {
    let mut base = "main".to_string();
    let prs = (branches.iter().enumerate())
        .map(|(n, branch)| {
            let pr = TrackedPr {
                repo: "me/repo".into(),
                local: repo.root.clone(),
                number: 11 + n as u64,
                url: format!("https://github.com/me/repo/pull/{}", 11 + n),
                branch: branch.to_string(),
                base: base.clone(),
            };
            base = branch.to_string();
            pr
        })
        .collect();
    WorkspaceState {
        tracked_prs: vec![Tracked {
            prs,
            ..Tracked::default()
        }],
        ..state(repo)
    }
}

/// Puts the workspace's first tracked row on the canvas at world point `at`.
fn add_tracked(ws: &Entity<Workspace>, at: (f32, f32), cx: &mut VisualTestContext) {
    let id = cx.read(|cx| ws.read(cx).tracked_prs()[0].id());
    ws.update(cx, |ws, cx| {
        ws.canvas_add_tracked(&id, Some(at), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_tracked_stack_is_a_column_of_connected_pr_nodes_that_move_together(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["s1", "s2", "s3"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (40., 500.), cx);
    let [s1, s2, s3] = ["s1", "s2", "s3"].map(|branch| pr_item(&repo, branch));
    assert_eq!(items(&ws, cx), [s1.clone(), s2.clone(), s3.clone()]);
    // A column, bottom part lowest, each hanging from the one below: two edges.
    let ((x1, y1, ..), _) = node(&ws, &s1, cx);
    let ((x2, y2, ..), _) = node(&ws, &s2, cx);
    let ((x3, y3, ..), _) = node(&ws, &s3, cx);
    assert_eq!((x1, y1), (40., 500.));
    assert!(x1 == x2 && x2 == x3 && y1 > y2 && y2 > y3);
    let edges: Vec<(Item, Item)> = cx.read(|cx| {
        (ws.read(cx).canvas().edges().into_iter())
            .map(|(parent, child)| (parent.item.clone(), child.item.clone()))
            .collect()
    });
    assert_eq!(edges, [(s1.clone(), s2.clone()), (s2.clone(), s3.clone())]);
    // Each drawn with its branch → base.
    for (key, arrow) in [("s1", "s1 → main"), ("s2", "s2 → s1"), ("s3", "s3 → s2")] {
        assert!(
            cx.debug_bounds(leak(format!("canvas-pr-repo-{key}")))
                .is_some()
        );
        let card = cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, key, cx).unwrap());
        assert_eq!(format!("{} → {}", card.branch, card.base), arrow);
        assert!(card.row.is_some());
    }

    // Dragging the middle one moves all three, keeping their places in the column.
    let from = center(cx, "canvas-node-pr-repo-s2");
    drag(cx, from, from + point(px(100.), px(40.)), Modifiers::none());
    assert_eq!(position(&ws, &s1, cx), (x1 + 100., y1 + 40.));
    assert_eq!(position(&ws, &s2, cx), (x2 + 100., y2 + 40.));
    assert_eq!(position(&ws, &s3, cx), (x3 + 100., y3 + 40.));
    // The one pressed is selected (drawn with the rest of its stack).
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(s2.clone())
    );

    // Added again, it's focused, not doubled.
    add_tracked(&ws, (0., 0.), cx);
    assert_eq!(items(&ws, cx).len(), 3);

    // Removing one part takes the whole stack off.
    node_menu(cx, "pr-repo-s3");
    click(cx, "canvas-menu-remove");
    assert!(items(&ws, cx).is_empty());
}

#[gpui::test]
fn a_tracked_pr_nodes_open_in_panel_opens_its_tracked_pr_panel_next_to_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["s1", "s2", "s3"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (0., 400.), cx);
    let s2 = pr_item(&repo, "s2");
    // Its badge opens its page, not the panel: its overview is on its nodes.
    click(cx, "canvas-pr-repo-s2-badge");
    assert_eq!(panels_of(&ws, PanelType::TrackedPr, cx), 0);
    node_menu(cx, "pr-repo-s2");
    click(cx, "canvas-menu-open-panel");
    let overview = panel_node(&ws, PanelType::TrackedPr, cx);
    assert_next_to(&ws, &overview, &s2, cx);
    // Not part of the stack: dragging a part leaves it where it is.
    assert_eq!(cx.read(|cx| ws.read(cx).canvas().group(&s2).len()), 3);
    assert!(!cx.read(|cx| ws.read(cx).canvas().group(&s2).contains(&overview)));
}

#[gpui::test]
fn a_single_tracked_pr_is_one_node_dropped_once_untracked(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["feat"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    let feat = pr_item(&repo, "feat");
    // Its status as looked up: its title and state on the node.
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            let pr = PullRequest {
                number: 11,
                url: "https://github.com/me/repo/pull/11".into(),
                title: "Add the feature".into(),
                body: String::new(),
                state: "OPEN".into(),
                is_draft: false,
                base_ref_name: "main".into(),
            };
            statuses.set_branch(repo.root.clone(), "feat".into(), PrStatus::Pr(pr), cx);
        })
    });
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    assert_eq!(items(&ws, cx), std::slice::from_ref(&feat));
    assert!(cx.debug_bounds("canvas-pr-repo-feat-badge").is_some());
    // Which repo it's in, next to its badge.
    assert!(cx.debug_bounds("canvas-pr-repo-feat-repo").is_some());
    let card = cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, "feat", cx).unwrap());
    assert_eq!(card.number, Some(11));
    assert!(matches!(card.status, PrStatus::Pr(ref pr) if pr.title == "Add the feature"));
    // Its menu: the tracked row's actions.
    node_menu(cx, "pr-repo-feat");
    for name in ["open-panel", "github", "ask", "walkthrough", "remove"] {
        assert!(
            cx.debug_bounds(leak(format!("canvas-menu-{name}")))
                .is_some(),
            "{name}"
        );
    }
    // Untracked, it isn't drawn any more, nor restored.
    ws.update_in(cx, |ws, window, cx| ws.untrack(0, window, cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).canvas_item_exists(&feat)));
}

#[gpui::test]
fn an_agents_pr_opens_from_its_nodes_menu_hanging_from_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    // No PR yet: nothing to show.
    node_menu(cx, "agent-wt-agent");
    assert!(cx.debug_bounds("canvas-menu-diff").is_some());
    assert!(!cx.read(|cx| ws.read(cx).canvas_agent_has_pr(&repo.worktree, cx)));
    node_menu(cx, "agent-wt-agent");

    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            let pr = PullRequest {
                number: 7,
                url: "https://github.com/me/repo/pull/7".into(),
                title: "Agent's change".into(),
                body: String::new(),
                state: "OPEN".into(),
                is_draft: false,
                base_ref_name: "main".into(),
            };
            statuses.set(repo.worktree.clone(), PrStatus::Pr(pr), cx);
        })
    });
    cx.run_until_parked();
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-pr-nodes");
    let pr = pr_item(&repo, "a/agent");
    // In its agent's flow, hanging from it: the rank after it (task, lead, agent, PR), on the
    // task's middle; its lead and its agent, done, shrunk to the trail.
    let node = cx
        .read(|cx| ws.read(cx).canvas().node(&pr).cloned())
        .unwrap();
    assert_eq!(node.parent.as_ref(), Some(&agent));
    let x = 300. + 110. + canvas::TRAIL_W + 110. + canvas::TRAIL_W + 110.;
    assert_eq!((node.x, node.y), (x, 56. - 46.));
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas().flow_of(&pr).map(str::to_string)),
        Some("a".into())
    );
    assert!(cx.debug_bounds("canvas-pr-repo-a-agent").is_some());
    let card = cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, "a/agent", cx).unwrap());
    assert_eq!((card.number, card.base.as_str()), (Some(7), "main"));
    assert_eq!(card.agent.as_deref(), Some(repo.worktree.as_path()));
    // Hiding the agent takes its PR node along.
    ws.update_in(cx, |ws, window, cx| ws.canvas_remove(&agent, window, cx));
    assert!(!items(&ws, cx).contains(&pr));
}

/// Sets the PR of the agent in `worktree` as found on GitHub, in `state`.
fn set_pr(
    ws: &Entity<Workspace>,
    worktree: &std::path::Path,
    state: &str,
    cx: &mut VisualTestContext,
) {
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            let pr = PullRequest {
                number: 7,
                url: "https://github.com/me/repo/pull/7".into(),
                title: "Agent's change".into(),
                body: String::new(),
                state: state.into(),
                is_draft: false,
                base_ref_name: "main".into(),
            };
            statuses.set(worktree.to_path_buf(), PrStatus::Pr(pr), cx);
        })
    });
    cx.run_until_parked();
}

fn trail(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> bool {
    cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().trail)
}

#[gpui::test]
fn a_done_agent_shrinks_to_the_trail_and_a_click_opens_it_again(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    // Done, its work waiting for review on its own node: shown whole.
    assert!(!trail(&ws, &agent, cx));
    assert!(cx.debug_bounds("canvas-node-agent-wt-agent").is_some());

    // Its PR made and shown, the flow moved on: the agent shrinks to the trail, its PR node
    // closer.
    set_pr(&ws, &repo.worktree, "OPEN", cx);
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-pr-nodes");
    let pr = pr_item(&repo, "a/agent");
    assert!(trail(&ws, &agent, cx));
    let rect = cx.read(|cx| ws.read(cx).canvas().node(&agent).unwrap().rect());
    assert_eq!((rect.w, rect.h), (canvas::TRAIL_W, canvas::TRAIL_H));
    assert!(cx.debug_bounds("canvas-trail-agent-wt-agent").is_some());
    let shrunk_x = position(&ws, &pr, cx).0;
    assert_eq!(shrunk_x, rect.x + canvas::TRAIL_W + 110.);

    // A click opens it again in place; the flow reflows around it.
    click(cx, "canvas-trail-agent-wt-agent");
    assert!(!trail(&ws, &agent, cx));
    assert!(cx.read(|cx| ws.read(cx).canvas().trail_opened(&agent)));
    assert!(position(&ws, &pr, cx).0 > shrunk_x);
    // Its collapse button shrinks it back.
    click(cx, "canvas-trail-close-agent-wt-agent");
    assert!(trail(&ws, &agent, cx));
    assert_eq!(position(&ws, &pr, cx).0, shrunk_x);
    // So does its expand button open it.
    click(cx, "canvas-trail-open-agent-wt-agent");
    assert!(!trail(&ws, &agent, cx));
}

#[gpui::test]
fn the_camera_follows_the_focused_task_to_its_ready_plan(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    assert!(cx.read(|cx| ws.read(cx).canvas_following()));
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-start");
    let lead = Item::Lead { task: "b".into() };
    // The rail and the narration say where it is.
    assert!(cx.debug_bounds("canvas-stage-rail").is_some());
    assert!(cx.debug_bounds("canvas-narration").is_some());
    let stage = cx.read(|cx| ws.read(cx).canvas_stage(cx)).unwrap();
    assert_eq!(stage.rail.current, Some(plex::canvas_flow::Stage::Plan));
    assert!(!stage.rail.needs_you);

    // Panned away by hand: the camera stays there while the lead plans.
    let away = Camera {
        x: 5000.,
        y: 5000.,
        zoom: 1.,
    };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = away, cx)
    });
    cx.run_until_parked();
    assert_eq!(camera(&ws, cx), away);

    // The plan's ready: the camera goes to the lead's node, waiting on the user.
    let dir = cx.read(|cx| ws.read(cx).task_dir("b")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "repo", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "repo", "name": "web", "prompt": "Show it on the page"},
        ]}},
    });
    let scope = plex::task_mcp::Scope::Task(dir);
    plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    wait_until(cx, "the camera on the plan's lead", |cx| {
        camera(&ws, cx) != away && in_view(&ws, &lead, cx)
    });
    let stage = cx.read(|cx| ws.read(cx).canvas_stage(cx)).unwrap();
    assert!(stage.rail.needs_you);
    assert!(stage.narration.starts_with("The plan is ready: review it."));

    // Follow off: a pan stays; turned on again, the camera goes back to the lead.
    click(cx, "canvas-follow");
    assert!(!cx.read(|cx| ws.read(cx).canvas_following()));
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = away, cx)
    });
    cx.run_until_parked();
    assert_eq!(camera(&ws, cx), away);
    click(cx, "canvas-follow");
    assert!(in_view(&ws, &lead, cx));
}

#[gpui::test]
fn slash_a_double_click_and_a_right_click_open_the_canvas_menu(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);

    // `/`: the menu, not the search; Esc closes it.
    cx.simulate_keystrokes("/");
    assert!(actions_open(&ws, cx));
    assert!(cx.debug_bounds("canvas-actions-agent").is_some());
    assert_eq!(search_matches(&ws, cx), None);
    cx.simulate_keystrokes("escape");
    assert!(!actions_open(&ws, cx));

    // A right-click on the empty canvas; a click outside it closes it.
    right_click(cx, point(px(300.), px(250.)));
    assert!(actions_open(&ws, cx));
    assert_eq!(search_matches(&ws, cx), None);
    cx.simulate_click(point(px(700.), px(500.)), Modifiers::none());
    cx.run_until_parked();
    assert!(!actions_open(&ws, cx));

    // A double-click.
    let at = point(px(350.), px(300.));
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    cx.run_until_parked();
    assert!(actions_open(&ws, cx));
    assert_eq!(search_matches(&ws, cx), None);
    assert!(items(&ws, cx).is_empty());

    // The burger's "Add a task or PR" still opens the search right away.
    cx.simulate_keystrokes("escape");
    cx.dispatch_action(plex::canvas_view::AddTask);
    cx.run_until_parked();
    assert!(!actions_open(&ws, cx));
    assert_eq!(search_matches(&ws, cx).map(|m| m.len()), Some(2));
}

#[gpui::test]
fn the_canvas_menus_task_filters_list_only_their_tasks_and_place_where_opened(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);

    // Proposed: none of them. Tasks' submenu replaces the menu's rows; its back row and ←
    // bring them back, hovering a row with a submenu doesn't open it.
    cx.simulate_keystrokes("/");
    click(cx, "canvas-actions-tasks");
    assert!(cx.debug_bounds("canvas-actions-sub").is_some());
    assert_eq!(actions_submenu(&ws, cx), Some("tasks"));
    click(cx, "canvas-actions-back");
    assert_eq!(actions_submenu(&ws, cx), None);
    assert!(actions_open(&ws, cx));
    let repos = cx.debug_bounds("canvas-actions-repos").unwrap().center();
    cx.simulate_mouse_move(repos, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(actions_submenu(&ws, cx), None);
    click(cx, "canvas-actions-tasks");
    cx.simulate_keystrokes("left");
    assert_eq!(actions_submenu(&ws, cx), None);
    assert!(actions_open(&ws, cx));
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-proposed");
    assert_eq!(search_matches(&ws, cx), Some(vec![]));
    // Esc goes back to Tasks ▸, then to the menu's rows, then closes it.
    cx.simulate_keystrokes("escape escape escape");
    cx.run_until_parked();
    assert!(!actions_open(&ws, cx));

    // To do, by keys (↑ wraps to Repos, then PRs, Tasks; Enter opens it, ↓↓↓ past Board and
    // All to To do): task B only, still filtered by what's typed; picked, it lands where the
    // menu was opened.
    let at = point(px(320.), px(260.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    cx.simulate_keystrokes("up up up enter down down down enter");
    assert_eq!(search_matches(&ws, cx), Some(vec!["Task B".to_string()]));
    cx.simulate_input("Task");
    assert_eq!(search_matches(&ws, cx), Some(vec!["Task B".to_string()]));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(items(&ws, cx), [task("b")]);
    assert_eq!(position(&ws, &task("b"), cx), world);
}

fn search_has_back(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<bool> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).search_has_back(cx))
}

#[gpui::test]
fn the_task_search_goes_back_to_the_tasks_submenu_where_the_menu_was(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);

    let at = point(px(320.), px(260.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    let menu_at = cx.debug_bounds("canvas-actions").unwrap().origin;

    // Its back row: Tasks ▸ again, the menu where it was.
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-todo");
    assert_eq!(search_has_back(&ws, cx), Some(true));
    click(cx, "palette-back");
    assert_eq!(search_matches(&ws, cx), None);
    assert_eq!(actions_submenu(&ws, cx), Some("tasks"));
    assert_eq!(cx.debug_bounds("canvas-actions").unwrap().origin, menu_at);

    // Esc, and Backspace in an empty box, go back too; Esc in the submenu then its rows.
    click(cx, "canvas-actions-tasks-proposed");
    cx.simulate_keystrokes("escape");
    assert_eq!(actions_submenu(&ws, cx), Some("tasks"));
    click(cx, "canvas-actions-tasks-all");
    cx.simulate_input("x");
    cx.simulate_keystrokes("backspace");
    assert!(search_matches(&ws, cx).is_some());
    cx.simulate_keystrokes("backspace");
    assert_eq!(actions_submenu(&ws, cx), Some("tasks"));
    cx.simulate_keystrokes("escape");
    assert_eq!(actions_submenu(&ws, cx), None);
    assert!(actions_open(&ws, cx));

    // Picked after going back and forth: where the menu was opened.
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-all");
    cx.simulate_input("Task A");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_items(&ws, &a_flow(&repo), cx);
    assert_eq!(position(&ws, &task("a"), cx), world);

    // The burger's search has nothing to go back to: Esc closes it.
    cx.dispatch_action(plex::canvas_view::AddTask);
    cx.run_until_parked();
    assert_eq!(search_has_back(&ws, cx), Some(false));
    cx.simulate_keystrokes("escape");
    assert_eq!(search_matches(&ws, cx), None);
    assert!(!actions_open(&ws, cx));
}

#[gpui::test]
fn the_tasks_submenus_board_opens_the_tasks_panel_once(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let boards = |cx: &VisualTestContext| {
        cx.read(|cx| {
            (ws.read(cx).panels().iter())
                .filter(|panel| panel.kind == PanelType::Tasks)
                .count()
        })
    };

    // By keys: Tasks ▸ (↑↑↑ from Agent), Enter, Board first: on the canvas where opened.
    let at = point(px(300.), px(240.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    cx.simulate_keystrokes("up up up enter enter");
    cx.run_until_parked();
    assert!(!actions_open(&ws, cx));
    let board = panel_node(&ws, PanelType::Tasks, cx);
    assert_eq!(position(&ws, &board, cx), world);

    // Again, by a click, elsewhere: that one focused, not a second.
    add_task(&ws, "b", (900., 900.), cx);
    ws.update(cx, |ws, cx| ws.canvas_select(Some(task("b")), cx));
    right_click(cx, point(px(200.), px(400.)));
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-board");
    assert_eq!(boards(cx), 1);
    assert_eq!(position(&ws, &board, cx), world);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(board)
    );
}

#[gpui::test]
fn the_canvas_menus_rows_open_their_panels_where_it_was_opened(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let tasks = |cx: &VisualTestContext| {
        cx.read(|cx| {
            (ws.read(cx).panels().iter())
                .filter(|panel| panel.kind == PanelType::Task)
                .count()
        })
    };

    // New task: its form, where the menu was opened.
    let at = point(px(300.), px(240.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-new-task");
    assert!(!actions_open(&ws, cx));
    let form = panel_node(&ws, PanelType::Task, cx);
    assert_eq!(position(&ws, &form, cx), world);

    // Jira task and Continue from PR: New task's form again each time, on the canvas.
    for row in ["canvas-actions-jira", "canvas-actions-from-pr"] {
        let before = tasks(cx);
        right_click(cx, point(px(200.), px(200.)));
        click(cx, row);
        assert_eq!(tasks(cx), before + 1, "{row}");
    }
    let on_canvas = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::Task)
            .all(|panel| ws.read(cx).on_canvas(panel.id))
    });
    assert!(on_canvas);

    // Workspace agent: its Claude, on the canvas.
    right_click(cx, point(px(200.), px(200.)));
    click(cx, "canvas-actions-agent");
    let agent = panel_node(&ws, PanelType::Claude, cx);
    wait_until(cx, "the agent's node", |cx| items(&ws, cx).contains(&agent));

    // Add repo asks for folders with the system picker, which tests can't answer: only there.
    right_click(cx, point(px(200.), px(200.)));
    assert!(cx.debug_bounds("canvas-actions-add-repo").is_some());
}

#[gpui::test]
fn creating_a_task_from_the_canvas_puts_its_node_where_the_form_was(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    right_click(cx, point(px(300.), px(240.)));
    click(cx, "canvas-actions-new-task");
    let form = panel_node(&ws, PanelType::Task, cx);
    let at = position(&ws, &form, cx);
    cx.simulate_input("Add dark mode");
    // Create and run (its button can be past the node's bottom at this size).
    let view = cx.read(|cx| {
        let panel = ws
            .read(cx)
            .panels()
            .iter()
            .find(|panel| panel.kind == PanelType::Task);
        panel
            .unwrap()
            .view
            .clone()
            .downcast::<plex::task_view::TaskView>()
            .unwrap()
    });
    view.update(cx, |view, cx| view.start(true, cx));
    cx.run_until_parked();
    let id = cx.read(|cx| {
        let made = ws
            .read(cx)
            .tasks()
            .iter()
            .find(|task| !["a", "b"].contains(&task.id.as_str()));
        made.unwrap().id.clone()
    });

    // The form's panel closed, the task's node where it was, selected, its flow started.
    let node = task(&id);
    wait_until(cx, "the task's node", |cx| items(&ws, cx).contains(&node));
    let panel = match form {
        Item::Panel { id } => id,
        _ => unreachable!(),
    };
    assert!(cx.read(|cx| ws.read(cx).panel(panel).is_none()));
    assert!(!items(&ws, cx).contains(&form));
    assert_eq!(position(&ws, &node, cx), at);
    assert_eq!(selection(&ws, cx), [node]);
    assert!(cx.read(|cx| ws.read(cx).canvas().flow(&id).is_some()));
}

#[gpui::test]
fn the_canvas_menus_repos_add_a_compact_repo_node_once(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let root = cx.read(|cx| ws.read(cx).repos()[0].root().to_path_buf());
    let node = Item::Repo { path: root.clone() };

    let at = point(px(260.), px(220.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-repos");
    click(cx, "canvas-actions-repo-0");
    assert_eq!(items(&ws, cx), std::slice::from_ref(&node));
    assert_eq!(position(&ws, &node, cx), world);
    // Compact: its name, not its worktrees.
    assert!(cx.debug_bounds("canvas-repo-repo-name").is_some());
    assert_eq!(repo_level_of(&ws, &node, cx), RepoLevel::Compact);

    // Picked again: focused, not a second node.
    ws.update(cx, |ws, cx| ws.canvas_select(None, cx));
    cx.simulate_keystrokes("/");
    click(cx, "canvas-actions-repos");
    click(cx, "canvas-actions-repo-0");
    assert_eq!(items(&ws, cx), std::slice::from_ref(&node));
    assert_eq!(position(&ws, &node, cx), world);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(node.clone())
    );

    // Its menu's "New worktree…": the box, in the node, though it's compact; it grows to
    // fit it.
    ws.update(cx, |ws, cx| ws.canvas_focus(&node, cx));
    cx.run_until_parked();
    node_menu(cx, "repo-repo");
    assert!(cx.debug_bounds("canvas-menu-remove-repo").is_some());
    assert!(cx.debug_bounds("canvas-menu-open-panel").is_none());
    click(cx, "canvas-menu-new-worktree");
    assert!(cx.read(|cx| ws.read(cx).new_worktree_open()));
    assert_eq!(repo_level_of(&ws, &node, cx), RepoLevel::Compact);
    let input = cx.debug_bounds("new-worktree-input").unwrap();
    let card = cx.debug_bounds("canvas-node-repo-repo").unwrap();
    assert!(input.bottom() <= card.bottom());

    // Saved and restored with the canvas.
    let saved = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(saved.canvas.contains(&node));
}

#[gpui::test]
fn the_canvas_menus_prs_add_a_tracked_stack_where_opened_then_focus_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["s1", "s2"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    let [s1, s2] = ["s1", "s2"].map(|branch| pr_item(&repo, branch));

    let at = point(px(260.), px(420.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-prs");
    assert_eq!(actions_submenu(&ws, cx), Some("prs"));
    click(cx, "canvas-actions-pr-0");
    assert!(!actions_open(&ws, cx));
    assert_eq!(items(&ws, cx), [s1.clone(), s2.clone()]);
    assert_eq!(position(&ws, &s1, cx), world);

    // Picked again, by keys: focused, not added twice.
    ws.update(cx, |ws, cx| ws.canvas_select(None, cx));
    cx.simulate_keystrokes("/");
    cx.simulate_keystrokes("up up enter enter");
    assert!(!actions_open(&ws, cx));
    assert_eq!(items(&ws, cx), [s1.clone(), s2]);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(s1)
    );
}

/// `state(repo)` with task b depending on task a, for a Chain panel.
fn chained(repo: &Repo) -> WorkspaceState {
    let mut state = state(repo);
    state.tasks[1].depends_on = vec!["a".into()];
    state
}

/// The panels of `kind` open.
fn panels_of(ws: &Entity<Workspace>, kind: PanelType, cx: &VisualTestContext) -> usize {
    cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == kind)
            .count()
    })
}

#[gpui::test]
fn a_pr_badge_in_canvas_mode_opens_its_node_not_its_panel(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chained(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    let pr = pr_item(&repo, "a/agent");

    // On the task node's worktree row: the PR node in its flow, from its agent's, "No PR yet".
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Worktrees, cx),
        cx,
    );
    click(cx, "canvas-task-a-pr-0");
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    assert_in_flow(&ws, &pr, &agent, cx);
    assert!(cx.debug_bounds("canvas-pr-repo-a-agent").is_some());
    let card = cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, "a/agent", cx).unwrap());
    assert!(!matches!(card.status, PrStatus::Pr(_)));

    // In a Task panel on the canvas, in the task's flow: in the flow again, from its agent's.
    let camera = Camera {
        x: 100.,
        y: 100.,
        zoom: 1.,
    };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&pr), cx);
        ws.update_canvas(|canvas| canvas.camera = camera, cx);
    });
    cx.run_until_parked();
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-open-panel");
    let overview = panel_node(&ws, PanelType::Task, cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&overview, cx));
    cx.run_until_parked();
    click(cx, "task-agent-pr-0");
    assert_in_flow(&ws, &pr, &agent, cx);

    // In a Chain panel, with the node there already: focused, not doubled.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_chain_panel("a", window, cx);
    });
    cx.run_until_parked();
    panel_node(&ws, PanelType::Chain, cx);
    ws.update(cx, |ws, cx| ws.canvas_select(None, cx));
    click(cx, "chain-agent-pr-a-agent");
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(pr.clone())
    );
    assert_eq!(items(&ws, cx).iter().filter(|item| **item == pr).count(), 1);
    assert_eq!(panels_of(&ws, PanelType::PullRequest, cx), 0);
}

#[gpui::test]
fn a_pr_badge_outside_canvas_mode_still_opens_its_panel(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    ws.update_in(cx, |ws, window, cx| {
        ws.open_task("a", window, cx);
    });
    cx.run_until_parked();
    click(cx, "task-agent-pr-0");
    panel_node(&ws, PanelType::PullRequest, cx);
    assert!(items(&ws, cx).is_empty());
}

#[gpui::test]
fn a_stack_parts_badge_opens_that_parts_node(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    let mut stack = plex::stack::Stack::new("main", "a/agent");
    stack.parts.truncate(2);
    stack.parts[0].pr = Some(12);
    stack.parts[1].pr = Some(13);
    let branches: Vec<String> = stack.parts.iter().map(|p| p.branch.clone()).collect();
    state.tasks[0].agents[0].stack = Some(stack);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    set_height(
        &ws,
        &task("a"),
        reaches(&ws, "a", TaskLevel::Worktrees, cx),
        cx,
    );
    click(cx, "canvas-task-a-part-pr-0-1");
    let (bottom, top) = (pr_item(&repo, &branches[0]), pr_item(&repo, &branches[1]));
    // Its stack as a column in the task's flow, from its agent's, the part clicked selected.
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    assert_in_flow(&ws, &bottom, &agent, cx);
    assert!(items(&ws, cx).contains(&top));
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(top)
    );
    assert_eq!(panels_of(&ws, PanelType::PullRequest, cx), 0);
}

#[gpui::test]
fn opening_a_task_in_canvas_mode_adds_its_node_next_to_the_opener(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chained(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);

    // A Chain panel's task block: task b's node next to the panel's.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_chain_panel("a", window, cx);
    });
    cx.run_until_parked();
    let chain = panel_node(&ws, PanelType::Chain, cx);
    click(cx, "chain-task-b");
    assert_next_to(&ws, &task("b"), &chain, cx);

    // Task b's panel's dependency row: task a, there already, focused.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-open-panel");
    panel_node(&ws, PanelType::Task, cx);
    ws.update(cx, |ws, cx| ws.canvas_select(None, cx));
    click(cx, "task-dep-a");
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(task("a"))
    );
    assert_eq!(panels_of(&ws, PanelType::Task, cx), 1);
}

#[gpui::test]
fn open_in_panel_on_pr_and_agent_nodes_opens_their_panel_next_to_them(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    let claude = work(&ws, &tmp, &repo.worktree, "something", cx);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };

    // The agent's: its Claude.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-open-panel");
    assert_in_flow(&ws, &Item::Panel { id: claude }, &agent, cx);

    // The PR's: its PR panel, the real one.
    ws.update(cx, |ws, cx| {
        ws.canvas_open_pr(&repo.worktree, None, Some(agent.clone()), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let pr = pr_item(&repo, "a/agent");
    node_menu(cx, "pr-repo-a-agent");
    click(cx, "canvas-menu-open-panel");
    let panel = panel_node(&ws, PanelType::PullRequest, cx);
    assert_in_flow(&ws, &panel, &pr, cx);
}

/// Sets the PR of the agent's worktree's branch (`a/agent`) to an open one: #7 titled `title`,
/// described as `body`.
fn set_agent_pr(
    ws: &Entity<Workspace>,
    repo: &Repo,
    title: &str,
    body: &str,
    cx: &mut VisualTestContext,
) {
    let pr = PullRequest {
        number: 7,
        url: "https://github.com/me/repo/pull/7".into(),
        title: title.into(),
        body: body.into(),
        state: "OPEN".into(),
        is_draft: false,
        base_ref_name: "main".into(),
    };
    set_agent_status(ws, repo, PrStatus::Pr(pr), cx);
}

fn set_agent_status(
    ws: &Entity<Workspace>,
    repo: &Repo,
    status: PrStatus,
    cx: &mut VisualTestContext,
) {
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            statuses.set(repo.worktree.clone(), status, cx);
        })
    });
    cx.run_until_parked();
}

/// Puts the agent's PR node on the canvas at the origin, at 100%.
fn add_agent_pr(ws: &Entity<Workspace>, repo: &Repo, cx: &mut VisualTestContext) -> Item {
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agent_prs(&repo.worktree, None, cx);
        let pr = pr_item(repo, "a/agent");
        ws.update_canvas(
            |canvas| {
                canvas.move_to(&pr, 0., 0.);
                canvas.camera = Camera::default();
            },
            cx,
        );
    });
    cx.run_until_parked();
    pr_item(repo, "a/agent")
}

/// The level PR node `item` shows, as drawn.
fn pr_level_of(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> PrLevel {
    let ((_, _, w, h), _) = node(ws, item, cx);
    cx.read(|cx| canvas_view::pr_level_at(ws.read(cx), item, (w, h), cx).unwrap())
}

/// The smallest height PR node `item` shows `level` from, at its width; infinite when never.
fn pr_reaches(ws: &Entity<Workspace>, item: &Item, level: PrLevel, cx: &VisualTestContext) -> f32 {
    let ((_, _, w, _), _) = node(ws, item, cx);
    let starts = cx.read(|cx| {
        (40..2000)
            .map(|h| h as f32)
            .find(|h| canvas_view::pr_level_at(ws.read(cx), item, (w, *h), cx) >= Some(level))
    });
    starts.map_or(f32::INFINITY, |starts| fills(ws, item, starts, cx))
}

/// Whether the drawn `selector` ends inside node `key` (a PR's, an agent's) with little room
/// to spare.
fn node_fits_snugly(cx: &mut VisualTestContext, key: &str, selector: &str) -> bool {
    let block = cx.debug_bounds(leak(selector.to_string())).unwrap();
    let node = cx.debug_bounds(leak(format!("canvas-node-{key}"))).unwrap();
    let spare = f32::from(node.bottom() - block.bottom());
    if !(0. ..16.).contains(&spare) {
        eprintln!("{selector}: {spare} under it in {node:?}");
    }
    (0. ..16.).contains(&spare)
}

#[gpui::test]
fn a_pr_node_shows_more_as_it_is_resized(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let body = "## Summary\n\nMakes the canvas richer: PR nodes show more as they grow.\n\n\
        - Levels by height\n- Shared with task nodes\n- Edit the title and description\n\n\
        More words here to make it long enough to clamp.";
    set_agent_pr(
        &ws,
        &repo,
        "Canvas PR node levels: compact by default, richer as resized",
        body,
        cx,
    );
    let pr = add_agent_pr(&ws, &repo, cx);
    let key = "pr-repo-a-agent";
    let shown = |cx: &mut VisualTestContext, name: &str| {
        cx.debug_bounds(leak(format!("canvas-{key}-{name}")))
            .is_some()
    };

    // At its default size: its badge, branch and title, no more.
    assert_eq!(pr_level_of(&ws, &pr, cx), PrLevel::Title);
    assert!(shown(cx, "badge") && shown(cx, "title"));
    assert!(!shown(cx, "details"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-title")));

    // Dragged taller: its changes and worktree.
    let details = pr_reaches(&ws, &pr, PrLevel::Details, cx);
    let ((_, _, _, h), _) = node(&ws, &pr, cx);
    let from = center(cx, "canvas-resize-pr-repo-a-agent-bottom");
    drag(
        cx,
        from,
        from + point(px(0.), px(details - h)),
        Modifiers::none(),
    );
    // No buttons to show here (its actions are tested with a tracked PR's): as tall as that.
    assert!(pr_level_of(&ws, &pr, cx) >= PrLevel::Details);
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-details")));
    assert!(!shown(cx, "actions") && !shown(cx, "description"));

    // Then its buttons (none offered here but its PR panel's actions), its description.
    set_height(&ws, &pr, pr_reaches(&ws, &pr, PrLevel::Description, cx), cx);
    assert_eq!(pr_level_of(&ws, &pr, cx), PrLevel::Description);
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-description")
    ));
    let clamped = cx
        .debug_bounds(leak(format!("canvas-{key}-description")))
        .unwrap()
        .size
        .height;
    click(cx, "canvas-pr-repo-a-agent-description-toggle");
    let expanded = cx
        .debug_bounds(leak(format!("canvas-{key}-description")))
        .unwrap()
        .size
        .height;
    assert!(expanded > clamped);
    click(cx, "canvas-pr-repo-a-agent-description-toggle");

    // Past all it shows: its title and description to edit.
    set_height(&ws, &pr, pr_reaches(&ws, &pr, PrLevel::Full, cx), cx);
    assert_eq!(pr_level_of(&ws, &pr, cx), PrLevel::Full);
    assert!(shown(cx, "edit-title") && shown(cx, "edit-body"));
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-edit-update")
    ));

    // Shrunk to its smallest: the compact card.
    set_height(&ws, &pr, 10., cx);
    assert_eq!(pr_level_of(&ws, &pr, cx), PrLevel::Compact);
    assert!(shown(cx, "badge"));
    // A PR without a description, or one not open, has less to show.
    set_agent_status(&ws, &repo, PrStatus::NoPr, cx);
    assert_eq!(pr_reaches(&ws, &pr, PrLevel::Full, cx), f32::INFINITY);
}

#[gpui::test]
fn a_pr_nodes_buttons_run_its_actions(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["feat"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    let feat = pr_item(&repo, "feat");
    set_height(&ws, &feat, pr_reaches(&ws, &feat, PrLevel::Actions, cx), cx);
    assert!(pr_level_of(&ws, &feat, cx) >= PrLevel::Actions);
    assert!(node_fits_snugly(
        cx,
        "pr-repo-feat",
        "canvas-pr-repo-feat-actions"
    ));
    // As its "⋮" menu: Ask agent… opens its box on the node, not its overview panel.
    assert!(
        cx.debug_bounds("canvas-pr-repo-feat-action-walkthrough")
            .is_some()
    );
    click(cx, "canvas-pr-repo-feat-action-ask");
    assert!(cx.read(|cx| ws.read(cx).asking().is_some()));
    assert!(cx.debug_bounds("tracked-ask-input").is_some());
    assert_eq!(panels_of(&ws, PanelType::TrackedPr, cx), 0);
    cx.simulate_keystrokes("escape");
    assert!(cx.read(|cx| ws.read(cx).asking().is_none()));

    // A task agent's branch without a PR: Create PR, run in place (failing here: no gh).
    set_agent_status(&ws, &repo, PrStatus::NoPr, cx);
    let pr = add_agent_pr(&ws, &repo, cx);
    set_height(&ws, &pr, pr_reaches(&ws, &pr, PrLevel::Actions, cx), cx);
    click(cx, "canvas-pr-repo-a-agent-create-pr-node");
    wait_until(cx, "Create PR to fail", |cx| {
        cx.read(|cx| {
            (ws.read(cx).pr_actions().read(cx))
                .failure(&repo.worktree)
                .is_some()
        })
    });
    assert!(
        cx.debug_bounds("canvas-pr-repo-a-agent-pr-failure-node")
            .is_some()
    );
}

#[gpui::test]
fn a_tracked_stacks_top_node_has_its_stack_wide_buttons(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["s1", "s2", "s3"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (0., 600.), cx);
    let [s1, s3] = ["s1", "s3"].map(|branch| pr_item(&repo, branch));
    let shown = |cx: &mut VisualTestContext, selector: &str| {
        cx.debug_bounds(leak(selector.to_string())).is_some()
    };

    // The top one, at its buttons level: the row's Update from main, Ask agent…, walkthrough.
    set_height(&ws, &s3, pr_reaches(&ws, &s3, PrLevel::Actions, cx), cx);
    assert!(pr_level_of(&ws, &s3, cx) >= PrLevel::Actions);
    for name in ["update", "ask", "walkthrough"] {
        assert!(
            shown(cx, &format!("canvas-pr-repo-s3-action-{name}")),
            "{name}"
        );
    }
    assert!(node_fits_snugly(
        cx,
        "pr-repo-s3",
        "canvas-pr-repo-s3-actions"
    ));
    let label = cx.read(|cx| {
        let card = ws.read(cx).canvas_pr(&repo.root, "s3", cx).unwrap();
        assert!(card.top);
        card.plan.map(|(_, base)| base)
    });
    assert_eq!(label.as_deref(), Some("main"));

    // A lower one, as big: none of them (no branch of its own to pull either).
    set_height(&ws, &s1, 400., cx);
    assert!(!cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, "s1", cx).unwrap().top));
    for name in ["update", "ask", "walkthrough"] {
        assert!(
            !shown(cx, &format!("canvas-pr-repo-s1-action-{name}")),
            "{name}"
        );
    }
    // Its menu has them all the same, and Open in panel.
    node_menu(cx, "pr-repo-s1");
    for name in ["open-panel", "update", "ask", "walkthrough"] {
        assert!(shown(cx, &format!("canvas-menu-{name}")), "{name}");
    }
    // Ask agent… there opens the box on the top node, which grows to show it.
    click(cx, "canvas-menu-ask");
    let id = cx.read(|cx| ws.read(cx).tracked_prs()[0].id());
    assert_eq!(
        cx.read(|cx| ws.read(cx).asking().map(str::to_string)),
        Some(id)
    );
    let input = cx.debug_bounds("tracked-ask-input").unwrap();
    let top = cx.debug_bounds("canvas-node-pr-repo-s3").unwrap();
    assert!(top.contains(&input.origin) && input.bottom() <= top.bottom());
}

/// A stand-in Claude writing its args to the returned file when it starts.
fn fake_claude(tmp: &TempDir, ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> PathBuf {
    let started = tmp.0.join("started");
    let claude = common::script(
        &tmp.0,
        "claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30",
            started.display()
        ),
    );
    ws.update(cx, |ws, _| {
        ws.set_claude_program(claude.to_string_lossy().into_owned())
    });
    started
}

#[gpui::test]
fn ask_agent_from_a_tracked_prs_node_starts_its_agent(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // A PR of the branch checked out in the agent's worktree, no task.
    let state = WorkspaceState {
        tasks: Vec::new(),
        ..tracking(&repo, &["a/agent"])
    };
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    let started = fake_claude(&tmp, &ws, cx);
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    let pr = pr_item(&repo, "a/agent");
    set_height(&ws, &pr, pr_reaches(&ws, &pr, PrLevel::Actions, cx), cx);
    click(cx, "canvas-pr-repo-a-agent-action-ask");
    assert!(cx.debug_bounds("tracked-ask-input").is_some());
    cx.simulate_input("Fix CI");
    cx.simulate_keystrokes("enter");
    assert!(cx.read(|cx| ws.read(cx).asking().is_none()));
    wait_until(cx, "the agent's Claude", |_| started.exists());
    // Its brief ends with what was asked; the agent is the row's, in its branch's worktree.
    let args = std::fs::read_to_string(&started).unwrap();
    let brief = (args.lines())
        .find_map(|line| line.strip_prefix("Read "))
        .and_then(|line| line.strip_suffix(" and do the work it describes."))
        .map(|file| std::fs::read_to_string(file).unwrap())
        .expect("pointed at its brief");
    assert!(brief.contains("Fix CI"), "{brief}");
    wait_until(cx, "the row's agent", |cx| {
        cx.read(|cx| ws.read(cx).tracked_prs()[0].agent.is_some())
    });
    let agent = cx.read(|cx| ws.read(cx).tracked_prs()[0].agent.clone().unwrap());
    assert_eq!(
        agent.canonicalize().unwrap(),
        repo.worktree.canonicalize().unwrap()
    );
}

#[gpui::test]
fn a_tracked_rows_agent_is_answered_on_its_top_node(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = WorkspaceState {
        tasks: Vec::new(),
        ..tracking(&repo, &["a/agent"])
    };
    state.tracked_prs[0].agent = Some(repo.worktree.clone());
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    // Its terminal echoes what it gets.
    let (id, hook) = claude(&ws, &tmp, &repo.worktree, "cat", cx);
    hook(
        r#""PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which color?","header":"Color","multiSelect":false,"options":[{"label":"Red",
        "description":"Warm"},{"label":"Blue","description":"Cool"}]}]}"#,
    );
    hook(r#""PermissionRequest""#);
    wait_until(cx, "the question", |cx| {
        cx.read(|cx| ws.read(cx).canvas_pr(&repo.root, "a/agent", cx))
            .and_then(|card| card.live)
            .is_some_and(|(_, live)| live.questions.len() == 1)
    });
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    let pr = pr_item(&repo, "a/agent");
    set_height(&ws, &pr, pr_reaches(&ws, &pr, PrLevel::Details, cx), cx);
    assert!(pr_level_of(&ws, &pr, cx) >= PrLevel::Details);
    // Its question and answers fit the node at that level.
    assert!(
        cx.debug_bounds("canvas-pr-repo-a-agent-answer-input")
            .is_some()
    );
    let input = cx
        .debug_bounds("canvas-pr-repo-a-agent-answer-input")
        .unwrap();
    let node = cx.debug_bounds("canvas-node-pr-repo-a-agent").unwrap();
    assert!(input.bottom() <= node.bottom());

    click(cx, "canvas-pr-repo-a-agent-option-1");
    click(cx, "canvas-pr-repo-a-agent-answer-input");
    cx.simulate_input("Teal");
    cx.simulate_keystrokes("enter");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    wait_until(cx, "the answers typed", |cx| {
        terminal_text(&ws, id, cx).contains("23Teal")
    });
}

/// A stand-in `gh` logging its args to `log` in its folder and its stdin to `body`, listing no
/// PRs.
fn fake_gh(dir: &TempDir) -> PathBuf {
    let body = r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
case "$1 $2" in
  "pr edit") cat > "$d/body"; echo "https://github.com/me/repo/pull/7" ;;
  "pr list") echo '[]' ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    common::script(&dir.0, "gh", body)
}

/// Shows the agent's open PR node at its full level: its edit form.
fn full_agent_pr(ws: &Entity<Workspace>, repo: &Repo, cx: &mut VisualTestContext) -> Item {
    set_agent_pr(ws, repo, "Old title", "Old body", cx);
    let pr = add_agent_pr(ws, repo, cx);
    set_height(ws, &pr, pr_reaches(ws, &pr, PrLevel::Full, cx), cx);
    assert_eq!(pr_level_of(ws, &pr, cx), PrLevel::Full);
    pr
}

#[gpui::test]
fn a_full_pr_nodes_update_edits_the_pr(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    let gh_dir = TempDir::new();
    let gh = fake_gh(&gh_dir);
    ws.update(cx, |ws, cx| ws.set_gh_program(gh, cx));
    toggle(cx);
    let pr = full_agent_pr(&ws, &repo, cx);
    let canvas = view(&ws, cx);
    let edit = cx.read(|cx| canvas.read(cx).pr_edit_of(&pr).unwrap().clone());
    // Filled with the PR's own.
    let typed = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let form = edit.read(cx).form();
            (
                form.title.read(cx).text().to_string(),
                form.body.read(cx).text().to_string(),
            )
        })
    };
    assert_eq!(typed(cx), ("Old title".into(), "Old body".into()));
    edit.update(cx, |edit, cx| {
        edit.form().set_text("New title", "New body", cx)
    });
    click(cx, "canvas-pr-repo-a-agent-edit-update");
    let log = gh_dir.0.join("log");
    wait_until(cx, "gh pr edit", |cx| {
        let done = cx.read(|cx| !edit.read(cx).is_busy());
        done && std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("pr edit")
    });
    let log = std::fs::read_to_string(&log).unwrap();
    assert!(
        log.contains("pr edit 7 --repo=me/repo --title=New title --body-file=-"),
        "{log}"
    );
    assert_eq!(
        std::fs::read_to_string(gh_dir.0.join("body")).unwrap(),
        "New body"
    );
    assert_eq!(
        cx.read(|cx| edit.read(cx).error().map(str::to_string)),
        None
    );
}

#[gpui::test]
fn a_full_pr_nodes_generate_fills_the_description(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // A stand-in `claude` writing its prompt next to it, then a description.
    let claude_dir = TempDir::new();
    let claude = common::script(
        &claude_dir.0,
        "claude",
        "cat > \"$(dirname \"$0\")/prompt\"\necho '## Summary'\necho\necho 'Adds the feature.'",
    );
    ws.update(cx, |ws, _| {
        ws.set_claude_program(claude.to_string_lossy().into())
    });
    toggle(cx);
    let pr = full_agent_pr(&ws, &repo, cx);
    let canvas = view(&ws, cx);
    let edit = cx.read(|cx| canvas.read(cx).pr_edit_of(&pr).unwrap().clone());
    edit.update(cx, |edit, cx| {
        let instructions = edit.form().instructions.clone();
        instructions.update(cx, |input, cx| input.set_text("Keep it short", cx));
    });
    click(cx, "canvas-pr-repo-a-agent-edit-generate");
    let body = |cx: &VisualTestContext| {
        cx.read(|cx| edit.read(cx).form().body.read(cx).text().to_string())
    };
    wait_until(cx, "the description", |cx| {
        !cx.read(|cx| edit.read(cx).is_busy())
    });
    assert_eq!(
        cx.read(|cx| edit.read(cx).error().map(str::to_string)),
        None
    );
    assert_eq!(body(cx), "## Summary\n\nAdds the feature.");
    let prompt = std::fs::read_to_string(claude_dir.0.join("prompt")).unwrap();
    assert!(
        prompt.contains("The pull request's title: Old title"),
        "{prompt}"
    );
    assert!(prompt.contains("Keep it short"), "{prompt}");
}

fn agent_item(repo: &Repo) -> Item {
    Item::Agent {
        worktree: repo.worktree.clone(),
    }
}

/// Puts task A's agent's node on the canvas at the origin, at 100%.
fn add_agent(ws: &Entity<Workspace>, repo: &Repo, cx: &mut VisualTestContext) -> Item {
    let agent = agent_item(repo);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(
            |canvas| {
                canvas.remove(&task("a"));
                canvas.move_to(&agent, 0., 0.);
                canvas.camera = Camera::default();
            },
            cx,
        );
    });
    cx.run_until_parked();
    agent
}

/// The level agent node `item` shows, as drawn.
fn agent_level_of(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> AgentLevel {
    let ((_, _, w, h), _) = node(ws, item, cx);
    let Item::Agent { worktree } = item else {
        unreachable!()
    };
    cx.read(|cx| canvas_view::agent_level_at(ws.read(cx), worktree, (w, h), cx).unwrap())
}

/// The smallest height agent node `item` shows `level` from, at its width.
fn agent_reaches(
    ws: &Entity<Workspace>,
    item: &Item,
    level: AgentLevel,
    cx: &VisualTestContext,
) -> f32 {
    let ((_, _, w, _), _) = node(ws, item, cx);
    let Item::Agent { worktree } = item else {
        unreachable!()
    };
    let starts = cx.read(|cx| {
        (20..2000)
            .map(|h| h as f32)
            .find(|h| {
                canvas_view::agent_level_at(ws.read(cx), worktree, (w, *h), cx) >= Some(level)
            })
            .unwrap()
    });
    fills(ws, item, starts, cx)
}

#[gpui::test]
fn an_agent_node_shows_more_as_it_is_resized(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    state.tasks[0].agents[0].work_summary =
        "- Added the agent node's levels\n- Tested them\n\nMore words to make it long. ".repeat(4);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    // At work on its todo list's second item; no PR yet: Create PR offered.
    let (_, hook) = claude(&ws, &tmp, &repo.worktree, "true", cx);
    hook(
        r#""PreToolUse","tool_name":"TodoWrite","tool_input":{"todos":[
        {"content":"Add levels","activeForm":"Adding levels","status":"completed"},
        {"content":"Add tests","activeForm":"Adding the tests","status":"in_progress"}]}"#,
    );
    let key = "agent-wt-agent";
    let shown = |cx: &mut VisualTestContext, name: &str| {
        cx.debug_bounds(leak(format!("canvas-{key}-{name}")))
            .is_some()
    };
    wait_until(cx, "the agent at work", |cx| {
        cx.read(|cx| ws.read(cx).canvas_agent(&repo.worktree, cx))
            .is_some_and(|card| card.todo.is_some())
    });
    set_agent_status(&ws, &repo, PrStatus::NoPr, cx);
    toggle(cx);
    let agent = add_agent(&ws, &repo, cx);

    // At its default size: its name and status, no more.
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Compact);
    assert!(shown(cx, "name"));
    assert!(!shown(cx, "doing") && !shown(cx, "worktree"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-name")));

    // Dragged taller: what it's doing.
    let live = agent_reaches(&ws, &agent, AgentLevel::Live, cx);
    let ((_, _, _, h), _) = node(&ws, &agent, cx);
    let from = center(cx, "canvas-resize-agent-wt-agent-bottom");
    drag(
        cx,
        from,
        from + point(px(0.), px(live - h)),
        Modifiers::none(),
    );
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Live);
    assert!(shown(cx, "activity"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-doing")));
    assert!(!shown(cx, "worktree"));

    // Then its worktree's row, with its PR button.
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Worktree, cx),
        cx,
    );
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Worktree);
    assert!(shown(cx, "pr-node"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-worktree")));
    assert!(!shown(cx, "buttons"));

    // Then its panels' buttons and Create PR; they work.
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Buttons, cx),
        cx,
    );
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Buttons);
    assert!(shown(cx, "create-pr-node"));
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-create-pr-node")
    ));
    assert_eq!(panels_of(&ws, PanelType::Diff, cx), 0);
    click(cx, "canvas-agent-wt-agent-open-diff");
    assert_eq!(panels_of(&ws, PanelType::Diff, cx), 1);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(Some(agent_item(&repo)), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    assert!(!shown(cx, "todo") && !shown(cx, "description"));

    // Then its todo list's item and its work summary, a few lines of it, all on "Show more".
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Full, cx),
        cx,
    );
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Full);
    assert!(shown(cx, "todo"));
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-description")
    ));
    let height = |cx: &mut VisualTestContext| {
        cx.debug_bounds(leak(format!("canvas-{key}-description")))
            .unwrap()
            .size
            .height
    };
    let clamped = height(cx);
    click(cx, "canvas-agent-wt-agent-description-toggle");
    assert!(height(cx) > clamped);

    // Shrunk to its smallest: the compact card.
    set_height(&ws, &agent, 10., cx);
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Compact);
}

#[gpui::test]
fn answering_a_question_on_an_agent_node_types_into_its_claude(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // Its terminal echoes what it gets.
    let (id, hook) = claude(&ws, &tmp, &repo.worktree, "cat", cx);
    hook(
        r#""PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which color?","header":"Color","multiSelect":false,"options":[{"label":"Red",
        "description":"Warm"},{"label":"Blue","description":"Cool"}]}]}"#,
    );
    hook(r#""PermissionRequest""#);
    wait_until(cx, "the question", |cx| {
        cx.read(|cx| ws.read(cx).canvas_agent(&repo.worktree, cx))
            .is_some_and(|card| card.live.questions.len() == 1)
    });
    toggle(cx);
    let agent = add_agent(&ws, &repo, cx);
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Live, cx),
        cx,
    );
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Live);
    assert!(node_fits_snugly(
        cx,
        "agent-wt-agent",
        "canvas-agent-wt-agent-doing"
    ));

    // An option is its number typed into its Claude; a free answer the number of "Type
    // something.", the text, then Enter.
    click(cx, "canvas-agent-wt-agent-option-1");
    click(cx, "canvas-agent-wt-agent-answer-input");
    cx.simulate_input("Teal");
    cx.simulate_keystrokes("enter");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    wait_until(cx, "the answers typed", |cx| {
        terminal_text(&ws, id, cx).contains("23Teal")
    });
}

/// What the terminal of panel `id` shows.
fn terminal_text(
    ws: &Entity<Workspace>,
    id: plex::layout::PanelId,
    cx: &VisualTestContext,
) -> String {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};
    cx.read(|cx| {
        let view = ws.read(cx).panel(id).unwrap().view.clone();
        let view = view
            .downcast::<plex::terminal_view::TerminalView>()
            .unwrap();
        let terminal = view.read(cx).terminal().clone();
        let term = terminal.read(cx).term.lock();
        let lines = (0..term.screen_lines() as i32).map(|line| {
            let row = &term.grid()[Line(line)];
            (0..term.columns())
                .map(|col| row[Column(col)].c)
                .collect::<String>()
        });
        lines.collect::<Vec<_>>().join("\n")
    })
}

#[gpui::test]
fn an_agent_nodes_pr_badge_opens_the_pr_node_next_to_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    set_agent_pr(&ws, &repo, "The agent's PR", "", cx);
    toggle(cx);
    let agent = add_agent(&ws, &repo, cx);
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Worktree, cx),
        cx,
    );

    click(cx, "canvas-agent-wt-agent-pr-node");
    let pr = pr_item(&repo, "a/agent");
    assert_next_to(&ws, &pr, &agent, cx);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(pr.clone())
    );
    assert_eq!(panels_of(&ws, PanelType::PullRequest, cx), 0);

    // Clicked again, the node there is focused, not doubled.
    ws.update(cx, |ws, cx| {
        ws.canvas_select(None, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    click(cx, "canvas-agent-wt-agent-pr-node");
    assert_eq!(items(&ws, cx).iter().filter(|item| **item == pr).count(), 1);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(pr)
    );
}

/// Puts `repo`'s node on the canvas at the origin, at 100%.
fn add_repo(ws: &Entity<Workspace>, repo: &Repo, cx: &mut VisualTestContext) -> Item {
    let root = cx.read(|cx| ws.read(cx).repos()[0].root().to_path_buf());
    assert_eq!(root, repo.root);
    let item = Item::Repo { path: root.clone() };
    ws.update(cx, |ws, cx| {
        ws.canvas_add_repo(&root, Some((0., 0.)), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    item
}

/// The level repo node `item` shows, as drawn.
fn repo_level_of(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> RepoLevel {
    let ((_, _, w, h), _) = node(ws, item, cx);
    let Item::Repo { path } = item else {
        unreachable!()
    };
    cx.read(|cx| canvas_view::repo_level_at(ws.read(cx), path, (w, h)).unwrap())
}

/// The smallest height repo node `item` shows `level` from, at its width.
fn repo_reaches(
    ws: &Entity<Workspace>,
    item: &Item,
    level: RepoLevel,
    cx: &VisualTestContext,
) -> f32 {
    let ((_, _, w, _), _) = node(ws, item, cx);
    let Item::Repo { path } = item else {
        unreachable!()
    };
    let starts = cx.read(|cx| {
        (20..2000)
            .map(|h| h as f32)
            .find(|h| canvas_view::repo_level_at(ws.read(cx), path, (w, *h)) >= Some(level))
            .unwrap()
    });
    fills(ws, item, starts, cx)
}

#[gpui::test]
fn a_resized_node_shows_a_hint_then_the_next_section_before_it_all_fits(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    for subject in ["second", "third", "fourth"] {
        std::fs::write(repo.root.join(format!("{subject}.txt")), "x\n").unwrap();
        git(&repo.root, &["add", "."]);
        git(&repo.root, &["commit", "-qm", subject]);
    }
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let repo_node = add_repo(&ws, &repo, cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    wait_until(cx, "its commits read", |cx| {
        cx.read(|cx| ws.read(cx).canvas_repo(&repo.root))
            .is_some_and(|card| card.commits.is_some())
    });
    let Item::Repo { path } = &repo_node else {
        unreachable!()
    };
    let ((_, _, w, _), _) = node(&ws, &repo_node, cx);

    // Its buttons all shown, with room under them: a hint naming its commits, no empty space.
    let buttons = repo_reaches(&ws, &repo_node, RepoLevel::Buttons, cx);
    set_height(&ws, &repo_node, buttons + 30., cx);
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Buttons);
    let hint = cx.debug_bounds("canvas-hint-repo-repo").expect("the hint");
    let card = cx.debug_bounds("canvas-node-repo-repo").unwrap();
    assert!(hint.bottom() <= card.bottom() && hint.bottom() > card.bottom() - px(2.));

    // Taller: its commits from their first line, clipped to the node, which keeps its size.
    let starts = cx.read(|cx| {
        (buttons as usize..2000)
            .map(|h| h as f32)
            .find(|h| {
                canvas_view::repo_level_at(ws.read(cx), path, (w, *h)) == Some(RepoLevel::Full)
            })
            .unwrap()
    });
    assert!(starts <= buttons + plex::canvas::LEVEL_PEEK);
    set_height(&ws, &repo_node, starts, cx);
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Full);
    assert!(cx.debug_bounds("canvas-repo-repo-commits").is_some());
    let full = cx.read(|cx| canvas_view::full_h_at(ws.read(cx), &repo_node, (w, starts), cx));
    assert!(full.unwrap() > starts);
    let card = cx.debug_bounds("canvas-node-repo-repo").unwrap();
    assert_eq!(card.size.height, px(starts));
}

#[gpui::test]
fn a_repo_node_shows_more_as_it_is_resized(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    for (file, subject) in [("b.txt", "second"), ("c.txt", "third")] {
        std::fs::write(repo.root.join(file), format!("{subject}\n")).unwrap();
        git(&repo.root, &["add", "."]);
        git(&repo.root, &["commit", "-qm", subject]);
    }
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let repo_node = add_repo(&ws, &repo, cx);
    let key = "repo-repo";
    let shown = |cx: &mut VisualTestContext, name: &str| {
        cx.debug_bounds(leak(format!("canvas-{key}-{name}")))
            .is_some()
    };
    wait_until(cx, "its commits read", |cx| {
        cx.read(|cx| ws.read(cx).canvas_repo(&repo.root))
            .is_some_and(|card| card.commits.is_some())
    });

    // At its default size: its name, no more.
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Compact);
    assert!(shown(cx, "name"));
    assert!(!shown(cx, "worktree-0") && !shown(cx, "commits"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-name")));

    // Dragged taller: its worktrees, its own checkout first, then the agent's.
    let at = repo_reaches(&ws, &repo_node, RepoLevel::Worktrees, cx);
    let ((_, _, _, h), _) = node(&ws, &repo_node, cx);
    let from = center(cx, "canvas-resize-repo-repo-bottom");
    drag(
        cx,
        from,
        from + point(px(0.), px(at - h)),
        Modifiers::none(),
    );
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Worktrees);
    assert!(shown(cx, "worktree-0") && shown(cx, "worktree-1"));
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-worktree-1")
    ));
    assert!(!shown(cx, "worktree-0-open"));

    // Then each worktree's panel buttons: a panel in it, next to the node.
    set_height(
        &ws,
        &repo_node,
        repo_reaches(&ws, &repo_node, RepoLevel::Buttons, cx),
        cx,
    );
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Buttons);
    assert!(shown(cx, "worktree-0-open") && shown(cx, "worktree-1-open"));
    assert!(node_fits_snugly(
        cx,
        key,
        &format!("canvas-{key}-worktree-1-open")
    ));
    assert!(!shown(cx, "commits"));
    click(cx, "canvas-repo-repo-worktree-1-open-diff");
    let diff = panel_node(&ws, PanelType::Diff, cx);
    assert_next_to(&ws, &diff, &repo_node, cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(Some(repo_node.clone()), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();

    // Then its checkout's latest commits, newest first.
    set_height(
        &ws,
        &repo_node,
        repo_reaches(&ws, &repo_node, RepoLevel::Full, cx),
        cx,
    );
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Full);
    assert!(shown(cx, "commit-0") && shown(cx, "commit-2"));
    assert!(!shown(cx, "commit-3"));
    assert!(node_fits_snugly(cx, key, &format!("canvas-{key}-commits")));
    let commits = cx
        .read(|cx| ws.read(cx).canvas_repo(&repo.root))
        .unwrap()
        .commits
        .unwrap();
    let subjects: Vec<&str> = commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["third", "second", "first"]);

    // A click shows that commit's diff in a Diff panel, next to the node.
    click(cx, "canvas-repo-repo-commit-1");
    let shows = |cx: &VisualTestContext| {
        cx.read(|cx| {
            let ws = ws.read(cx);
            let views = (ws.panels().iter()).filter(|panel| panel.kind == PanelType::Diff);
            let views = views.filter_map(|panel| {
                let view = panel
                    .view
                    .clone()
                    .downcast::<plex::diff_view::DiffView>()
                    .ok()?;
                Some((panel.id, view.read(cx).commit().map(|c| c.subject.clone())))
            });
            views
                .filter_map(|(id, subject)| Some((id, subject?)))
                .collect::<Vec<_>>()
        })
    };
    wait_until(cx, "the commit's diff", |cx| !shows(cx).is_empty());
    let [(id, subject)] = shows(cx).try_into().unwrap();
    assert_eq!(subject, "second");
    assert_eq!(panels_of(&ws, PanelType::Diff, cx), 2);
    // Right of it, under the first panel opened from it.
    let (panel, rect) = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        let panel = canvas.node(&Item::Panel { id }).cloned().unwrap();
        (panel, canvas.node(&repo_node).unwrap().rect())
    });
    assert_eq!(panel.parent.as_ref(), Some(&repo_node));
    assert_eq!(panel.x, rect.x + rect.w + 110.);

    // Another commit shows in that panel, not a new one.
    ws.update(cx, |ws, cx| {
        ws.canvas_select(Some(repo_node.clone()), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    click(cx, "canvas-repo-repo-commit-2");
    wait_until(cx, "the other commit's diff", |cx| {
        shows(cx)
            .first()
            .is_some_and(|(_, subject)| subject == "first")
    });
    assert_eq!(panels_of(&ws, PanelType::Diff, cx), 2);

    // Shrunk to its smallest: the compact card.
    set_height(&ws, &repo_node, 10., cx);
    assert_eq!(repo_level_of(&ws, &repo_node, cx), RepoLevel::Compact);
}

#[gpui::test]
fn a_repo_nodes_worktree_pr_badge_opens_the_pr_node_next_to_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    set_agent_pr(&ws, &repo, "The agent's PR", "", cx);
    toggle(cx);
    let node = add_repo(&ws, &repo, cx);
    set_height(
        &ws,
        &node,
        repo_reaches(&ws, &node, RepoLevel::Worktrees, cx),
        cx,
    );

    // The agent's worktree's badge.
    click(cx, "canvas-repo-repo-worktree-1-pr");
    let pr = pr_item(&repo, "a/agent");
    assert_next_to(&ws, &pr, &node, cx);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(pr)
    );
    assert_eq!(panels_of(&ws, PanelType::PullRequest, cx), 0);
}

/// A repo with task a's agent's worktree (branch `a-dev`, a commit of its own) and task b's
/// started from it (`b-dev`). Returns it, a's worktree as its `worktree`, and b's.
fn chain_repo() -> (Repo, PathBuf) {
    let repo = repo();
    let tmp = repo._tmp.0.clone();
    let mut worktrees = Vec::new();
    let mut from = "main".to_string();
    for id in ["a", "b"] {
        let dir = tmp.join(format!("wt-{id}"));
        let branch = format!("{id}-dev");
        let path = dir.to_str().unwrap();
        git(
            &repo.root,
            &["worktree", "add", "-q", "-b", &branch, path, &from],
        );
        std::fs::write(dir.join(format!("{id}.txt")), format!("{id}'s\n")).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-qm", &format!("Task {id}")]);
        worktrees.push(dir);
        from = branch;
    }
    let b = worktrees.pop().unwrap();
    let a = worktrees.pop().unwrap();
    (
        Repo {
            worktree: a,
            ..repo
        },
        b,
    )
}

/// Tasks a ← b ← c (b's agent stacked on a's branch, c without agents), and x on its own.
fn chain_state(repo: &Repo, b: &std::path::Path) -> WorkspaceState {
    let agent = |id: &str, worktree: PathBuf| TaskAgent {
        name: "dev".into(),
        repo: repo.root.clone(),
        branch: format!("{id}-dev"),
        worktree,
        ..TaskAgent::default()
    };
    let mut b_agent = agent("b", b.to_path_buf());
    b_agent.base = Some(AgentBase {
        task: "a".into(),
        branch: "a-dev".into(),
    });
    let task = |id: &str, deps: &[&str], agents: Vec<TaskAgent>| Task {
        id: id.into(),
        title: format!("Task {}", id.to_uppercase()),
        stage: Stage::Started,
        depends_on: deps.iter().map(|dep| dep.to_string()).collect(),
        agents,
        ..Task::default()
    };
    WorkspaceState {
        name: "w".into(),
        tasks: vec![
            task("a", &[], vec![agent("a", repo.worktree.clone())]),
            task("b", &["a"], vec![b_agent]),
            task("c", &["b"], Vec::new()),
            task("x", &[], Vec::new()),
        ],
        ..WorkspaceState::default()
    }
}

/// `state` with none of its tasks started: their nodes alone, without flows (for the edges
/// and warnings between task nodes).
fn not_started(mut state: WorkspaceState) -> WorkspaceState {
    for task in &mut state.tasks {
        task.stage = Stage::Todo;
    }
    state
}

fn drawn_chain(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<(String, String)> {
    let view = view(ws, cx);
    // Drawn as it is now.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.read(|cx| view.read(cx).drawn_chain().to_vec())
}

fn chain_panels(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<usize> {
    cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::Chain)
            .map(|panel| panel.id)
            .collect()
    })
}

#[gpui::test]
fn dependent_task_nodes_are_linked_by_dashed_edges(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let (ws, cx) = open_workspace(cx, &tmp, &not_started(chain_state(&repo, &b)), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "x", (600., 0.), cx);
    // Only a there: no edge to b.
    assert!(drawn_chain(&ws, cx).is_empty());

    add_task(&ws, "b", (0., 400.), cx);
    add_task(&ws, "c", (0., 800.), cx);
    let pair = |dep: &str, id: &str| (dep.to_string(), id.to_string());
    assert_eq!(drawn_chain(&ws, cx), [pair("a", "b"), pair("b", "c")]);
    // Not parent → child links.
    assert!(cx.read(|cx| ws.read(cx).canvas().edges().is_empty()));

    // b taken off: neither edge.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&task("b")), cx)
    });
    assert!(drawn_chain(&ws, cx).is_empty());
}

#[gpui::test]
fn view_chain_in_canvas_mode_puts_the_chain_on_the_canvas(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chain_state(&repo, &b), &repo);
    toggle(cx);
    add_task(&ws, "b", (500., 500.), cx);

    let opened = ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();
    assert_eq!(opened, None);
    assert!(chain_panels(&ws, cx).is_empty());
    let on = items(&ws, cx);
    for id in ["a", "b", "c"] {
        assert!(on.contains(&task(id)), "{id} on the canvas");
    }
    assert!(!on.contains(&task("x")));
    // b stays; a over it, c under it, in its column.
    assert_eq!(position(&ws, &task("b"), cx), (500., 500.));
    let (a, c) = (position(&ws, &task("a"), cx), position(&ws, &task("c"), cx));
    assert!(a.1 < 500. && 500. < c.1);
    assert_eq!((a.0, c.0), (500., 500.));
    let pair = |dep: &str, id: &str| (dep.to_string(), id.to_string());
    assert_eq!(drawn_chain(&ws, cx), [pair("a", "b"), pair("b", "c")]);
    // All of it in view.
    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    let camera = camera(&ws, cx);
    let (top, bottom) = (
        camera.to_screen(a),
        camera.to_screen((c.0 + 300., c.1 + 112.)),
    );
    assert!(top.0 >= 0. && top.1 >= 0.);
    assert!(bottom.0 <= f32::from(size.width) && bottom.1 <= f32::from(size.height));

    // From a task node's menu, c taken off: back under b.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&task("c")), cx)
    });
    cx.run_until_parked();
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-view-chain");
    assert_eq!(position(&ws, &task("c"), cx), c);
    assert!(chain_panels(&ws, cx).is_empty());

    // From the Task panel's "View chain": no Chain panel either.
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    cx.run_until_parked();
    click(cx, "task-view-chain");
    assert!(chain_panels(&ws, cx).is_empty());
}

#[gpui::test]
fn view_chain_puts_a_branched_chain_in_columns_side_by_side(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    // d on a too: a branch next to b's.
    let mut state = chain_state(&repo, &b);
    state.tasks.push(Task {
        id: "d".into(),
        title: "Task D".into(),
        stage: Stage::Started,
        depends_on: vec!["a".into()],
        ..Task::default()
    });
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();

    let [a, b, c, d] = ["a", "b", "c", "d"].map(|id| position(&ws, &task(id), cx));
    // b and c under a in its column; d right of b, on its row.
    assert_eq!((b.0, c.0), (a.0, a.0));
    assert!(a.1 < b.1 && b.1 < c.1);
    assert_eq!(d.1, b.1);
    assert!(d.0 > b.0 + 300.);
    assert!(!items(&ws, cx).contains(&task("x")));
}

#[gpui::test]
fn a_task_nodes_menu_opens_its_chain_panel(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let saved = {
        let (ws, cx) = open_workspace(cx, &tmp, &chain_state(&repo, &b), &repo);
        toggle(cx);
        add_task(&ws, "b", (0., 0.), cx);
        node_menu(cx, "task-b");
        click(cx, "canvas-menu-chain-panel");
        let panel = panel_node(&ws, PanelType::Chain, cx);
        assert_in_flow(&ws, &panel, &task("b"), cx);
        assert!(cx.debug_bounds("chain-block-a").is_some());
        cx.read(|cx| ws.read(cx).snapshot(cx))
    };
    // Saved, and back on the canvas in canvas mode, not made a column of task nodes.
    let (ws, cx) = open_workspace(cx, &tmp, &saved, &repo);
    let panels = chain_panels(&ws, cx);
    assert_eq!(panels.len(), 1);
    assert!(cx.read(|cx| ws.read(cx).on_canvas(panels[0])));
    assert!(!items(&ws, cx).contains(&task("a")));
}

#[gpui::test]
fn a_moved_or_merged_base_shows_on_the_chains_edge_with_what_to_do(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    // Task a's agent commits more after b started from its branch.
    std::fs::write(repo.worktree.join("a.txt"), "a's, more\n").unwrap();
    git(&repo.worktree, &["commit", "-qam", "More of task a"]);
    let (ws, cx) = open_workspace(cx, &tmp, &not_started(chain_state(&repo, &b)), &repo);
    toggle(cx);
    ws.update_in(cx, |ws, window, cx| ws.open_chain("b", window, cx));
    cx.run_until_parked();

    let view = view(&ws, cx);
    wait_until(cx, "the moved base", |cx| {
        cx.read(|cx| view.read(cx).moved(&b))
    });
    wait_until(cx, "its warning", |cx| {
        cx.debug_bounds("canvas-chain-warning-a-b").is_some()
    });
    // Its menu: ask the agent to merge, or the Chain panel.
    click(cx, "canvas-chain-warning-a-b");
    assert_eq!(
        cx.read(|cx| view.read(cx).chain_menu().map(String::from)),
        Some("a-b".into())
    );
    assert!(cx.debug_bounds("canvas-chain-menu-b-dev-merge").is_some());
    assert!(cx.debug_bounds("canvas-chain-menu-b-panel").is_some());
    click(cx, "canvas-chain-warning-a-b");
    assert_eq!(
        cx.read(|cx| view.read(cx).chain_menu().map(String::from)),
        None
    );

    // a's PR merged into main, b's still on a-dev: rebase and retarget too.
    let pr = |number: u64, state: &str, base: &str| PullRequest {
        number,
        url: format!("https://github.com/me/repo/pull/{number}"),
        title: format!("PR {number}"),
        body: String::new(),
        state: state.into(),
        is_draft: false,
        base_ref_name: base.into(),
    };
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            statuses.set(
                repo.worktree.clone(),
                PrStatus::Pr(pr(6, "MERGED", "main")),
                cx,
            );
            statuses.set(b.clone(), PrStatus::Pr(pr(7, "OPEN", "a-dev")), cx);
        })
    });
    cx.run_until_parked();
    click(cx, "canvas-chain-warning-a-b");
    assert!(cx.debug_bounds("canvas-chain-menu-b-dev-rebase").is_some());
    assert!(
        cx.debug_bounds("canvas-chain-menu-b-dev-retarget")
            .is_some()
    );

    // "Ask agent to merge" sends it follow-up work, as the Chain panel's.
    click(cx, "canvas-chain-menu-b-dev-merge");
    let dir = cx.read(|cx| ws.read(cx).task_dir("b").unwrap());
    let follow_up = dir.join("agents/dev/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");
}

/// Task a's agent's branch moved after b's started from it, and canvas mode on; the tasks
/// `started` or not (their nodes alone).
fn moved_chain(
    cx: &mut TestAppContext,
    started: bool,
) -> (
    TempDir,
    Repo,
    PathBuf,
    Entity<Workspace>,
    &mut VisualTestContext,
) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    std::fs::write(repo.worktree.join("a.txt"), "a's, more\n").unwrap();
    git(&repo.worktree, &["commit", "-qam", "More of task a"]);
    let mut state = chain_state(&repo, &b);
    if !started {
        state = not_started(state);
    }
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    (tmp, repo, b, ws, cx)
}

/// The chain warnings drawn once `b`'s moved base is known, by key.
fn drawn_warnings(
    ws: &Entity<Workspace>,
    b: &std::path::Path,
    cx: &mut VisualTestContext,
) -> Vec<String> {
    let view = view(ws, cx);
    wait_until(cx, "the moved base", |cx| {
        cx.read(|cx| view.read(cx).moved(b))
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.read(|cx| view.read(cx).drawn_warnings().to_vec())
}

fn chain_menu(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Option<String> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).chain_menu().map(String::from))
}

#[gpui::test]
fn stacked_agents_nodes_are_linked_with_their_moved_base_on_the_edge(cx: &mut TestAppContext) {
    let (_tmp, repo, b, ws, cx) = moved_chain(cx, true);
    let (a_agent, b_agent) = (
        Item::Agent {
            worktree: repo.worktree.clone(),
        },
        Item::Agent {
            worktree: b.clone(),
        },
    );
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.add(a_agent.clone(), None, Some((0., 0.)), (0., 0.));
                canvas.add(b_agent.clone(), None, Some((0., 400.)), (0., 0.));
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert_eq!(drawn_warnings(&ws, &b, cx), ["agent-wt-b"]);
    let view = view(&ws, cx);
    assert_eq!(
        cx.read(|cx| view.read(cx).drawn_agent_chain().to_vec()),
        [(repo.worktree.clone(), b.clone())]
    );
    assert!(drawn_chain(&ws, cx).is_empty());

    // Its menu: about that agent, and the Chain panel.
    click(cx, "canvas-chain-warning-agent-wt-b");
    assert_eq!(chain_menu(&ws, cx), Some("agent-wt-b".into()));
    assert!(cx.debug_bounds("canvas-chain-menu-b-dev-merge").is_some());
    assert!(cx.debug_bounds("canvas-chain-menu-b-panel").is_some());

    // The tasks' nodes there too: on the agents' edge only, not again on the tasks'.
    add_task(&ws, "a", (600., 0.), cx);
    add_task(&ws, "b", (600., 400.), cx);
    assert_eq!(drawn_warnings(&ws, &b, cx), ["agent-wt-b"]);
    assert_eq!(chain_menu(&ws, cx), Some("agent-wt-b".into()));

    // a's agent's node taken off: back on the tasks' edge, the menu closed with its chip.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&a_agent), cx)
    });
    cx.run_until_parked();
    assert_eq!(drawn_warnings(&ws, &b, cx), ["a-b"]);
    assert!(cx.read(|cx| view.read(cx).drawn_agent_chain().is_empty()));
    assert_eq!(chain_menu(&ws, cx), None);
}

#[gpui::test]
fn a_chains_warning_shows_on_a_lone_task_node(cx: &mut TestAppContext) {
    let (_tmp, _repo, b, ws, cx) = moved_chain(cx, false);
    // Only the dependent's node: over it.
    add_task(&ws, "b", (0., 400.), cx);
    assert_eq!(drawn_warnings(&ws, &b, cx), ["node-a-b"]);
    click(cx, "canvas-chain-warning-node-a-b");
    assert_eq!(chain_menu(&ws, cx), Some("node-a-b".into()));
    assert!(cx.debug_bounds("canvas-chain-menu-b-dev-merge").is_some());

    // Both there: on their edge only, the lone node's menu closed.
    add_task(&ws, "a", (0., 0.), cx);
    assert_eq!(drawn_warnings(&ws, &b, cx), ["a-b"]);
    assert_eq!(chain_menu(&ws, cx), None);

    // Only the dependency's node: over it.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.remove(&task("b")), cx)
    });
    cx.run_until_parked();
    assert_eq!(drawn_warnings(&ws, &b, cx), ["node-a-b"]);
}

/// Clicks the middle of `selector` with `modifiers` held.
fn click_node(cx: &mut VisualTestContext, selector: &'static str, modifiers: Modifiers) {
    let at = center(cx, selector);
    cx.simulate_click(at, modifiers);
    cx.run_until_parked();
}

fn selection(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<Item> {
    cx.read(|cx| ws.read(cx).canvas_selection().to_vec())
}

/// The window point of world point `at`.
fn screen_at(ws: &Entity<Workspace>, at: (f32, f32), cx: &VisualTestContext) -> Point<Pixels> {
    let origin = cx.read(|cx| ws.read(cx).canvas_bounds().get().origin);
    let (x, y) = camera(ws, cx).to_screen(at);
    origin + point(px(x), px(y))
}

#[gpui::test]
fn cmd_click_adds_and_takes_out_nodes_and_a_selection_drags_as_one(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (600., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    // A click selects only it; ⌘ adds the other, without moving anything.
    click_node(cx, "canvas-node-task-a", Modifiers::none());
    assert_eq!(selection(&ws, cx), [task("a")]);
    click_node(cx, "canvas-node-task-b", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("a"), task("b")]);
    assert_eq!(position(&ws, &task("b"), cx), (600., 0.));

    // Dragging either moves both, and they stay selected.
    let from = center(cx, "canvas-node-task-a");
    drag(cx, from, from + point(px(100.), px(40.)), Modifiers::none());
    assert_eq!(position(&ws, &task("a"), cx), (100., 40.));
    assert_eq!(position(&ws, &task("b"), cx), (700., 40.));
    assert_eq!(selection(&ws, cx), [task("a"), task("b")]);

    // ⌘ again takes it out; a click on one of them alone selects only it.
    click_node(cx, "canvas-node-task-a", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("b")]);
    click_node(cx, "canvas-node-task-a", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("b"), task("a")]);
    click_node(cx, "canvas-node-task-b", Modifiers::none());
    // (Still both: pressing a node of a selection keeps it, to drag it.)
    assert_eq!(selection(&ws, cx), [task("b"), task("a")]);
    // A click on the empty canvas clears it.
    cx.simulate_click(point(px(20.), px(600.)), Modifiers::none());
    assert!(selection(&ws, cx).is_empty());
}

#[gpui::test]
fn a_drag_on_the_empty_canvas_selects_what_its_marquee_touches(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = WorkspaceState {
        tasks: to_do_state(&repo).tasks,
        ..tracking(&repo, &["s1", "s2", "s3"])
    };
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 900.), cx);
    add_tracked(&ws, (600., 400.), cx);
    let [s1, s2, s3] = ["s1", "s2", "s3"].map(|branch| pr_item(&repo, branch));
    ws.update(cx, |ws, cx| {
        let camera = Camera {
            x: 100.,
            y: 100.,
            zoom: 0.5,
        };
        ws.update_canvas(|canvas| canvas.camera = camera, cx)
    });
    cx.run_until_parked();
    let view = view(&ws, cx);
    let before = camera(&ws, cx);

    // From empty canvas over task a to the bottom PR's corner: a, and the whole stack.
    let from = screen_at(&ws, (-100., -100.), cx);
    let to = screen_at(&ws, (610., 410.), cx);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(5.), px(5.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    // Drawn while dragged.
    assert!(cx.read(|cx| view.read(cx).marquee()).is_some());
    assert!(cx.debug_bounds("canvas-marquee").is_some());
    let selected = selection(&ws, cx);
    assert!(selected.contains(&task("a")), "{selected:?}");
    assert!(!selected.contains(&task("b")));
    // The stack counts once, drawn as a whole.
    assert_eq!(selected.len(), 2, "{selected:?}");
    let drawn = cx.read(|cx| ws.read(cx).canvas().groups_of(&selected, false));
    assert!([&s1, &s2, &s3].iter().all(|part| drawn.contains(part)));
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).marquee()).is_none());
    // It didn't pan.
    assert_eq!(camera(&ws, cx), before);

    // With ⌘ it adds to the selection.
    let from = screen_at(&ws, (-100., 850.), cx);
    drag(
        cx,
        from,
        screen_at(&ws, (20., 950.), cx),
        Modifiers::command(),
    );
    let selected = selection(&ws, cx);
    assert_eq!(selected.len(), 3, "{selected:?}");
    assert!(selected.contains(&task("a")) && selected.contains(&task("b")));
    // Without, it starts over: over nothing, nothing.
    let from = screen_at(&ws, (-100., 600.), cx);
    drag(
        cx,
        from,
        screen_at(&ws, (-50., 650.), cx),
        Modifiers::none(),
    );
    assert!(selection(&ws, cx).is_empty());
}

#[gpui::test]
fn a_selections_menu_removes_all_of_it_and_esc_clears_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = WorkspaceState {
        tasks: to_do_state(&repo).tasks,
        ..tracking(&repo, &["s1", "s2"])
    };
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 600.), cx);
    add_tracked(&ws, (600., 400.), cx);
    let s2 = pr_item(&repo, "s2");
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let view = view(&ws, cx);

    // One selected: its own menu.
    let at = center(cx, "canvas-node-task-a");
    right_click(cx, at);
    assert!(cx.debug_bounds("canvas-menu-remove").is_some());
    assert!(cx.read(|cx| view.read(cx).group_menu().cloned()).is_none());
    cx.simulate_keystrokes("escape");

    // Task a and the stack (through its top part): the selection's menu, on either.
    click_node(cx, "canvas-node-pr-repo-s2", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("a"), s2.clone()]);
    let at = center(cx, "canvas-node-task-a");
    right_click(cx, at);
    assert_eq!(
        cx.read(|cx| view.read(cx).group_menu().cloned()),
        Some(task("a"))
    );
    // Esc closes the menu first, keeping the selection; then clears it.
    cx.simulate_keystrokes("escape");
    assert!(cx.read(|cx| view.read(cx).group_menu().cloned()).is_none());
    assert_eq!(selection(&ws, cx).len(), 2);
    cx.simulate_keystrokes("escape");
    assert!(selection(&ws, cx).is_empty());

    // Selected again, its "⋮" opens the selection's menu too, removing all of them.
    click_node(cx, "canvas-node-task-a", Modifiers::command());
    click_node(cx, "canvas-node-pr-repo-s1", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("a"), pr_item(&repo, "s1")]);
    node_menu(cx, "pr-repo-s1");
    assert!(cx.read(|cx| view.read(cx).group_menu().cloned()).is_some());
    click(cx, "canvas-group-menu-remove");
    assert_eq!(items(&ws, cx), [task("b")]);
    // The node left is focused in their place.
    assert_eq!(selection(&ws, cx), [task("b")]);
}

#[gpui::test]
fn space_and_middle_button_drags_pan_the_canvas(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    // The canvas takes the keys once clicked.
    let ground = point(px(20.), px(600.));
    cx.simulate_click(ground, Modifiers::none());

    // Space held: a drag on the empty canvas, or on a node, pans.
    cx.simulate_event(KeyDownEvent {
        keystroke: Keystroke::parse("space").unwrap(),
        is_held: false,
    });
    drag(
        cx,
        ground,
        ground + point(px(30.), px(-20.)),
        Modifiers::none(),
    );
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: 30.,
            y: -20.,
            zoom: 1.
        }
    );
    let from = center(cx, "canvas-node-task-a");
    drag(cx, from, from + point(px(10.), px(10.)), Modifiers::none());
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: 40.,
            y: -10.,
            zoom: 1.
        }
    );
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));
    assert!(selection(&ws, cx).is_empty());
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("space").unwrap(),
    });

    // The middle button pans, moved over a node too.
    let node = center(cx, "canvas-node-task-a");
    cx.simulate_mouse_down(ground, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_move(node, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(node, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    let delta = node - ground;
    let (dx, dy): (f32, f32) = (delta.x.into(), delta.y.into());
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: 40. + dx,
            y: -10. + dy,
            zoom: 1.
        }
    );
    // Moving after it's up doesn't.
    cx.simulate_mouse_move(ground, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: 40. + dx,
            y: -10. + dy,
            zoom: 1.
        }
    );
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));

    // Pressed over what takes the mouse for itself: the selection bar, a panel's node.
    ws.update(cx, |ws, cx| ws.canvas_select(Some(task("a")), cx));
    cx.run_until_parked();
    let from = center(cx, "canvas-selection-bar");
    let before = camera(&ws, cx);
    let to = from + point(px(15.), px(-10.));
    cx.simulate_mouse_down(from, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: before.x + 15.,
            y: before.y - 10.,
            zoom: before.zoom
        }
    );
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        let agent = Item::Agent {
            worktree: repo.worktree.clone(),
        };
        ws.canvas_focus(&agent, cx);
    });
    cx.run_until_parked();
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-diff");
    let diff = panel_node(&ws, PanelType::Diff, cx);
    let Item::Panel { id } = diff else {
        unreachable!()
    };
    let selector: &'static str = Box::leak(format!("canvas-panel-{id}").into_boxed_str());
    let from = center(cx, selector);
    let before = camera(&ws, cx);
    let to = from + point(px(-40.), px(25.));
    cx.simulate_mouse_down(from, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Middle, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Middle, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(
        camera(&ws, cx),
        Camera {
            x: before.x - 40.,
            y: before.y + 25.,
            zoom: before.zoom
        }
    );
}

#[gpui::test]
fn cmd_a_selects_every_node_but_not_while_typing(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = WorkspaceState {
        tasks: to_do_state(&repo).tasks,
        ..tracking(&repo, &["s1", "s2"])
    };
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 600.), cx);
    add_tracked(&ws, (600., 400.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let view = view(&ws, cx);

    // With the canvas focused: every node, the stack's parts too.
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("cmd-a");
    let mut selected = selection(&ws, cx);
    let mut all = items(&ws, cx);
    selected.sort_by_key(|item| format!("{item:?}"));
    all.sort_by_key(|item| format!("{item:?}"));
    assert_eq!(selected, all);
    assert_eq!(all.len(), 4);
    // The selection's menu, as for any selection.
    let at = center(cx, "canvas-node-task-b");
    right_click(cx, at);
    assert_eq!(
        cx.read(|cx| view.read(cx).group_menu().cloned()),
        Some(task("b"))
    );
    cx.simulate_keystrokes("escape escape");
    assert!(selection(&ws, cx).is_empty());

    // Typing in a panel's text box, ⌘A is the box's: the selection stays its panel alone.
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    ws.update(cx, |ws, cx| ws.canvas_focus(&Item::Panel { id }, cx));
    cx.run_until_parked();
    click(cx, "note-add");
    cx.simulate_input("hello");
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&ws, cx), [Item::Panel { id }]);
}

#[gpui::test]
fn the_selection_bar_acts_on_one_node_as_its_menu_does_and_on_several(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (600., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let view = view(&ws, cx);
    // Shown only while something is selected (gpui keeps removed elements' bounds, so its
    // hiding shows as the selection emptied).

    // One node: its name, a few of its menu's rows, the rest behind "⋮".
    click_node(cx, "canvas-node-task-a", Modifiers::none());
    assert!(cx.debug_bounds("canvas-selection-bar").is_some());
    assert!(cx.debug_bounds("canvas-bar-focus").is_some());
    click(cx, "canvas-bar-menu");
    let menu_open = cx.read(|cx| view.read(cx).menu_item().cloned());
    assert_eq!(menu_open, Some(task("a")));
    assert!(cx.debug_bounds("canvas-menu-remove").is_some());
    cx.simulate_keystrokes("escape");
    // Its Focus does what the node menu's does: centered, still selected.
    click(cx, "canvas-bar-focus");
    let by_bar = camera(&ws, cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-focus");
    assert_eq!(camera(&ws, cx), by_bar);
    assert_eq!(selection(&ws, cx), [task("a")]);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    // Several: fit to them, remove them all; a click on the bar keeps the selection.
    click_node(cx, "canvas-node-task-b", Modifiers::command());
    assert_eq!(selection(&ws, cx), [task("a"), task("b")]);
    let bar = cx.debug_bounds("canvas-selection-bar").unwrap();
    cx.simulate_click(bar.origin + point(px(4.), px(4.)), Modifiers::none());
    assert_eq!(selection(&ws, cx).len(), 2);
    click(cx, "canvas-bar-fit");
    assert_ne!(camera(&ws, cx), Camera::default());
    // Clearing hides it (nothing selected), then selected again.
    click(cx, "canvas-bar-clear");
    assert!(selection(&ws, cx).is_empty());
    click_node(cx, "canvas-node-task-a", Modifiers::command());
    click_node(cx, "canvas-node-task-b", Modifiers::command());
    click(cx, "canvas-bar-remove");
    assert!(items(&ws, cx).is_empty());
    assert!(selection(&ws, cx).is_empty());
}

#[gpui::test]
fn the_selection_bars_remove_takes_one_node_off_as_its_menu_does(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (600., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    click_node(cx, "canvas-node-task-b", Modifiers::none());
    click(cx, "canvas-bar-remove");
    assert_eq!(items(&ws, cx), [task("a")]);
    // The node left is focused in its place.
    assert_eq!(selection(&ws, cx), [task("a")]);
}

/// Whether `rects` are pairwise apart (not overlapping).
fn apart(rects: &[plex::canvas::Rect]) -> bool {
    rects.iter().enumerate().all(|(i, one)| {
        rects[i + 1..].iter().all(|other| {
            one.x + one.w <= other.x
                || other.x + other.w <= one.x
                || one.y + one.h <= other.y
                || other.y + other.h <= one.y
        })
    })
}

#[gpui::test]
fn compact_selection_packs_nodes_at_their_default_size_from_the_bar_and_the_menu(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (1500., 900.), cx);
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    let panel = Item::Panel { id };
    let items = [task("a"), task("b"), panel.clone()];
    // Spread out and resized.
    let spread = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        ws.update(cx, |ws, cx| {
            ws.update_canvas(
                |canvas| {
                    canvas.move_to(&task("a"), 0., 0.);
                    canvas.move_to(&task("b"), 1500., 900.);
                    canvas.move_to(&panel, 700., 1400.);
                    for item in &items {
                        let rect = canvas.node(item).unwrap().rect();
                        canvas.resize(item, rect, Sides { x: 1, y: 1 }, (150., 120.));
                    }
                    canvas.camera = Camera {
                        x: 20.,
                        y: 20.,
                        zoom: 0.4,
                    };
                },
                cx,
            )
        });
        cx.run_until_parked();
    };
    let check = |ws: &Entity<Workspace>, cx: &mut VisualTestContext| {
        let rects: Vec<plex::canvas::Rect> = cx.read(|cx| {
            (items.iter())
                .map(|item| ws.read(cx).canvas().node(item).unwrap().rect())
                .collect()
        });
        for (item, rect) in items.iter().zip(&rects) {
            assert_eq!((rect.w, rect.h), item.size(), "{item:?}");
        }
        assert!(apart(&rects), "{rects:?}");
        // Packed from the selection's top left (task a's), close together: 2 + 1 in rows.
        assert_eq!((rects[0].x, rects[0].y), (0., 0.));
        let all = plex::canvas::bounds(rects.iter().copied()).unwrap();
        assert!(
            all.w < 300. + 480. + 100. && all.h < 112. + 360. + 100.,
            "{all:?}"
        );
        // Then framed, as Fit to selection does: fitting again doesn't move the camera.
        let framed = camera(ws, cx);
        assert_ne!(framed.zoom, 0.4);
        ws.update(cx, |ws, cx| ws.canvas_fit_selection(cx));
        assert_eq!(camera(ws, cx), framed);
        let (w, h) = cx.read(|cx| {
            let size = ws.read(cx).canvas_bounds().get().size;
            (f32::from(size.width), f32::from(size.height))
        });
        let middle = framed.to_screen((all.x + all.w / 2., all.y + all.h / 2.));
        assert!(
            (middle.0 - w / 2.).abs() < 1. && (middle.1 - h / 2.).abs() < 1.,
            "{middle:?}"
        );
    };

    // From the bar.
    spread(&ws, cx);
    ws.update(cx, |ws, cx| ws.canvas_set_selection(items.to_vec(), cx));
    cx.run_until_parked();
    click(cx, "canvas-bar-compact");
    check(&ws, cx);
    // Still selected, to move on together.
    assert_eq!(selection(&ws, cx).len(), 3);

    // From the selection's menu, on a node of it.
    spread(&ws, cx);
    let at = center(cx, "canvas-node-task-a");
    right_click(cx, at);
    click(cx, "canvas-group-menu-compact");
    check(&ws, cx);
}

#[gpui::test]
fn compact_all_packs_every_node_without_a_selection(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (1500., 900.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(None, cx);
        ws.update_canvas(
            |canvas| {
                let rect = canvas.node(&task("b")).unwrap().rect();
                canvas.resize(&task("b"), rect, Sides { x: 1, y: 1 }, (150., 120.));
                canvas.camera = Camera {
                    x: 20.,
                    y: 20.,
                    zoom: 0.4,
                };
            },
            cx,
        )
    });
    cx.run_until_parked();

    click(cx, "canvas-compact-all");
    let rects: Vec<plex::canvas::Rect> = cx.read(|cx| {
        [task("a"), task("b")]
            .iter()
            .map(|item| ws.read(cx).canvas().node(item).unwrap().rect())
            .collect()
    });
    // Both back at their default size, nothing selected: task a's area (its flow's frame) at
    // the top left, b (no flow) in a row under it.
    assert_eq!((rects[1].w, rects[1].h), task("b").size());
    let a = cx.read(|cx| ws.read(cx).canvas().frame("a").unwrap());
    assert_eq!((a.x, a.y), (0., 0.));
    assert_eq!((rects[1].x, rects[1].y), (0., a.y + a.h + COMPACT_GAP));
    assert!(apart(&rects), "{rects:?}");
    assert!(selection(&ws, cx).is_empty());
    // Then everything framed: fitting again doesn't move the camera.
    let framed = camera(&ws, cx);
    assert_ne!(framed.zoom, 0.4);
    ws.update(cx, |ws, cx| ws.canvas_fit(cx));
    assert_eq!(camera(&ws, cx), framed);
}

#[gpui::test]
fn several_selected_nodes_get_a_rectangle_around_them(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (600., 400.), cx);
    // One selected: no rectangle (never drawn, so no bounds at all).
    ws.update(cx, |ws, cx| ws.canvas_set_selection(vec![task("a")], cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("canvas-selection-area").is_none());

    ws.update(cx, |ws, cx| {
        ws.canvas_set_selection(vec![task("a"), task("b")], cx)
    });
    cx.run_until_parked();
    let area = cx.debug_bounds("canvas-selection-area").unwrap();
    for key in ["canvas-node-task-a", "canvas-node-task-b"] {
        let node = cx.debug_bounds(key).unwrap();
        assert!(
            area.origin.x < node.origin.x
                && area.origin.y < node.origin.y
                && area.bottom_right().x > node.bottom_right().x
                && area.bottom_right().y > node.bottom_right().y,
            "{key}: {node:?} in {area:?}"
        );
    }
}

#[gpui::test]
fn select_related_selects_a_nodes_task_and_panels_not_the_rest(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 1200.), cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    // A panel opened from the agent's node hangs from it.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-diff");
    let panel = panel_node(&ws, PanelType::Diff, cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(None, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    // From the agent's menu: its lead (it hangs from) and task, itself and its panel; not
    // task b.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-related");
    let selected = selection(&ws, cx);
    assert_eq!(selected.len(), 4, "{selected:?}");
    let lead = Item::Lead { task: "a".into() };
    for item in [&task("a"), &lead, &agent, &panel] {
        assert!(selected.contains(item), "{item:?} in {selected:?}");
    }
    assert!(!selected.contains(&task("b")));
    // Task b alone has nothing related: not offered.
    let offered = cx.read(|cx| ws.read(cx).canvas_related(&task("b")));
    assert_eq!(offered, [task("b")]);
}

#[gpui::test]
fn compact_selection_puts_a_tasks_agent_and_panel_together(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 1200.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-diff");
    let panel = panel_node(&ws, PanelType::Diff, cx);
    // Reading order a, the panel, b, the agent.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.move_to(&task("b"), 0., 300.);
                canvas.move_to(&agent, 2000., 3000.);
                canvas.move_to(&panel, 5000., 50.);
            },
            cx,
        );
        ws.canvas_set_selection(vec![task("a"), panel.clone(), task("b"), agent.clone()], cx);
    });
    cx.run_until_parked();
    click(cx, "canvas-bar-compact");

    let rect = |item: &Item| cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().rect());
    let (a, ag, p, b) = (
        rect(&task("a")),
        rect(&agent),
        rect(&panel),
        rect(&task("b")),
    );
    // Task a's area first: a, its agent, then its panel in a row; task b (no flow) in a row
    // under it.
    let fa = cx.read(|cx| ws.read(cx).canvas().frame("a").unwrap());
    assert_eq!((fa.x, fa.y), (0., 0.));
    assert_eq!((ag.x, ag.y), (a.x + a.w + COMPACT_GAP, a.y));
    assert_eq!((p.x, p.y), (ag.x + ag.w + COMPACT_GAP, a.y));
    assert_eq!((b.x, b.y), (0., fa.y + fa.h + COMPACT_GAP));
}

#[gpui::test]
fn align_and_distribute_line_the_selection_up_from_its_bar_and_menu(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // On (about) the same row: Align left makes them a column, a gap between.
    add_task(&ws, "b", (600., 40.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
        ws.canvas_set_selection(vec![task("b"), task("a")], cx);
    });
    cx.run_until_parked();
    // Two: Align, not Distribute (never drawn, so no bounds at all).
    assert!(cx.debug_bounds("canvas-bar-distribute-x").is_none());
    // At zoom 1, a's height as drawn (at least its size).
    let a_rect = cx.read(|cx| ws.read(cx).canvas().node(&task("a")).unwrap().rect());
    let drawn = cx.debug_bounds("canvas-node-task-a").unwrap().size.height;
    let a_h = a_rect.h.max(f32::from(drawn));
    click(cx, "canvas-bar-align-left");
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));
    assert_eq!(position(&ws, &task("b"), cx), (0., a_h + COMPACT_GAP));
    // A column: Align top makes it a row, a first.
    click(cx, "canvas-bar-align-top");
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));
    assert_eq!(position(&ws, &task("b"), cx), (a_rect.w + COMPACT_GAP, 0.));

    // Three, from the selection's menu: equal gaps across, the outermost staying.
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(
            |canvas| {
                // Out of its flow, where its layout would place it.
                canvas.flows.clear();
                canvas.move_to(&task("a"), 0., 0.);
                canvas.move_to(&task("b"), 400., 0.);
                canvas.move_to(&agent, 2000., 0.);
            },
            cx,
        );
        ws.canvas_set_selection(vec![task("a"), task("b"), agent.clone()], cx);
    });
    cx.run_until_parked();
    let at = center(cx, "canvas-node-task-a");
    right_click(cx, at);
    click(cx, "canvas-group-menu-distribute-x");
    let rect = |item: &Item| cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().rect());
    let (a, b, ag) = (rect(&task("a")), rect(&task("b")), rect(&agent));
    assert_eq!((a.x, ag.x), (0., 2000.));
    assert!(
        ((b.x - (a.x + a.w)) - (ag.x - (b.x + b.w))).abs() < 0.01,
        "{a:?} {b:?} {ag:?}"
    );
}

#[gpui::test]
fn show_agents_from_the_selection_adds_its_tasks_agents(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 400.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
        ws.canvas_set_selection(vec![task("a"), task("b")], cx);
    });
    cx.run_until_parked();
    click(cx, "canvas-bar-show-agents");
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    // As task a's own Show agents: hanging from its lead's node, in its flow.
    let parent = cx.read(|cx| {
        ws.read(cx)
            .canvas()
            .node(&agent)
            .map(|node| node.parent.clone())
    });
    assert_eq!(parent, Some(Some(Item::Lead { task: "a".into() })));
    // All shown: not offered any more.
    assert!(cx.read(|cx| ws.read(cx).canvas_selected_tasks_to_show().is_empty()));
}

#[gpui::test]
fn the_selection_is_saved_and_comes_back_without_what_is_gone(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let saved = {
        let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
        toggle(cx);
        add_task(&ws, "a", (0., 0.), cx);
        add_task(&ws, "b", (0., 400.), cx);
        ws.update(cx, |ws, cx| {
            ws.canvas_set_selection(vec![task("b"), task("a")], cx)
        });
        cx.read(|cx| ws.read(cx).snapshot(cx))
    };
    let json = serde_json::to_string(&saved).unwrap();
    let mut loaded: WorkspaceState = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.canvas.selected, [task("b"), task("a")]);
    // Task B was deleted meanwhile.
    loaded.tasks.retain(|task| task.id != "b");
    let (ws, cx2) = open_workspace(cx, &tmp, &loaded, &repo);
    assert_eq!(selection(&ws, cx2), [task("a")]);
}

#[gpui::test]
fn edges_attach_to_a_node_as_tall_as_it_is_drawn(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    // A compact card at twice its content size grows to show it: drawn taller than its size.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.set_scale(&task("b"), 2.);
                canvas.camera = Camera::default();
            },
            cx,
        )
    });
    cx.run_until_parked();
    let drawn = cx.debug_bounds("canvas-node-task-b").unwrap();
    let ((_, _, _, h), _) = node(&ws, &task("b"), cx);
    assert!(f32::from(drawn.size.height) > h + 10., "{drawn:?} vs {h}");
    // Its edges go by the card as drawn.
    let view = view(&ws, cx);
    let rect = cx.read(|cx| {
        let node = ws.read(cx).canvas().node(&task("b")).unwrap().clone();
        view.read(cx).drawn_rect(&node)
    });
    assert!(
        (rect.h - f32::from(drawn.size.height)).abs() < 1.,
        "{rect:?} vs {drawn:?}"
    );
}

#[gpui::test]
fn add_repo_from_the_canvas_menu_puts_the_nodes_where_it_was_opened(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let (one, two) = (self::repo(), self::repo());
    let at = world_at(&ws, point(px(320.), px(260.)), cx);
    // The picker can't be answered in tests: the row's place, as it reads it, then the folders
    // it would give.
    ws.update(cx, |ws, cx| {
        let mut place = None;
        ws.canvas_open_at(Some(at), |ws| place = ws.canvas_open_place());
        ws.add_repos_at(vec![one.root.clone(), two.root.clone()], place, cx);
    });
    cx.run_until_parked();
    let (first, second) = (
        Item::Repo {
            path: one.root.clone(),
        },
        Item::Repo {
            path: two.root.clone(),
        },
    );
    assert_eq!(position(&ws, &first, cx), at);
    // The next one under it.
    let ((_, _, _, h), _) = node(&ws, &first, cx);
    assert_eq!(position(&ws, &second, cx), (at.0, at.1 + h + COMPACT_GAP));
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas_selected().cloned()),
        Some(second)
    );

    // Added from elsewhere (no menu): no node.
    let three = self::repo();
    ws.update(cx, |ws, cx| {
        ws.add_repos_at(vec![three.root.clone()], None, cx)
    });
    cx.run_until_parked();
    assert!(!items(&ws, cx).contains(&Item::Repo { path: three.root }));
}

/// The canvas' size in the window.
fn viewport(ws: &Entity<Workspace>, cx: &VisualTestContext) -> (f32, f32) {
    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    (size.width.into(), size.height.into())
}

/// Whether all of `item`'s node is on screen.
fn in_view(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> bool {
    let rect = cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().rect());
    let camera = camera(ws, cx);
    let (w, h) = viewport(ws, cx);
    let (left, top) = camera.to_screen((rect.x, rect.y));
    let (right, bottom) = camera.to_screen((rect.x + rect.w, rect.y + rect.h));
    left >= 0. && top >= 0. && right <= w && bottom <= h
}

/// Whether `item`'s node is in the middle of the view.
fn centered(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> bool {
    let rect = cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().rect());
    let (w, h) = viewport(ws, cx);
    let (x, y) = camera(ws, cx).to_screen((rect.x + rect.w / 2., rect.y + rect.h / 2.));
    (x - w / 2.).abs() < 0.5 && (y - h / 2.).abs() < 0.5
}

fn selected(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<Item> {
    cx.read(|cx| ws.read(cx).canvas_selected().cloned())
}

/// Looks far away from every node.
fn look_away(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.camera = Camera {
                    x: -20000.,
                    y: -20000.,
                    zoom: 1.,
                }
            },
            cx,
        )
    });
    cx.run_until_parked();
}

#[gpui::test]
fn closing_the_focused_panel_node_focuses_the_node_focused_before(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("a"), cx));
    // A panel opened far from it, then closed with its own header's button.
    look_away(&ws, cx);
    let id = ws.update_in(cx, |ws, window, cx| ws.open_notes(window, cx));
    cx.run_until_parked();
    assert_eq!(selected(&ws, cx), Some(Item::Panel { id }));
    assert!(!in_view(&ws, &task("a"), cx));
    click(cx, leak(format!("canvas-node-close-panel-{id}")));

    assert!(!items(&ws, cx).contains(&Item::Panel { id }));
    assert_eq!(selected(&ws, cx), Some(task("a")));
    assert!(in_view(&ws, &task("a"), cx));
}

#[gpui::test]
fn removing_the_selected_node_focuses_the_one_before_and_another_moves_nothing(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (6000., 4000.), cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("a"), cx));
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("b"), cx));
    cx.run_until_parked();
    assert!(!in_view(&ws, &task("a"), cx));

    // Removed from its menu, which selects it: task a comes back into view, selected.
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-remove");
    assert_eq!(items(&ws, cx), [task("a")]);
    assert_eq!(selected(&ws, cx), Some(task("a")));
    assert!(centered(&ws, &task("a"), cx));

    // A node not selected goes: the camera stays, the selection too.
    add_task(&ws, "b", (6000., 4000.), cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("a"), cx));
    look_away(&ws, cx);
    let before = camera(&ws, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.canvas_remove(&task("b"), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(camera(&ws, cx), before);
    assert_eq!(selected(&ws, cx), Some(task("a")));

    // With no node of the history left, the nearest one is focused: the repo's, put there
    // without ever being selected (as a restored canvas' nodes are).
    let node = Item::Repo {
        path: repo.root.clone(),
    };
    ws.update_in(cx, |ws, window, cx| {
        ws.canvas_remove(&task("b"), window, cx);
        let add = |canvas: &mut plex::canvas::Canvas| {
            canvas.add(node.clone(), None, Some((900., 0.)), (0., 0.))
        };
        ws.update_canvas(add, cx);
        ws.canvas_select(Some(task("a")), cx);
        ws.canvas_remove_selected(window, cx);
    });
    cx.run_until_parked();
    assert_eq!(items(&ws, cx), std::slice::from_ref(&node));
    assert_eq!(selected(&ws, cx), Some(node.clone()));
    assert!(in_view(&ws, &node, cx));
}

/// Zoomed in all the way, the window point past the canvas' middle where a node put there
/// sticks out of view (with room for the menu).
fn near_corner(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Point<Pixels> {
    ws.update(cx, |ws, cx| ws.canvas_zoom(plex::canvas::MAX_ZOOM, cx));
    cx.run_until_parked();
    let bounds = cx.read(|cx| ws.read(cx).canvas_bounds().get());
    bounds.origin + point(bounds.size.width * 0.6, bounds.size.height * 0.5)
}

#[gpui::test]
fn a_removed_task_opened_from_the_canvas_menu_lands_where_it_was_opened_in_view(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (9000., 9000.), cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.canvas_remove(&task("a"), window, cx)
    });
    cx.run_until_parked();

    let at = near_corner(&ws, cx);
    let world = world_at(&ws, at, cx);
    let before = camera(&ws, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-all");
    cx.simulate_input("Task A");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    assert_eq!(items(&ws, cx), [task("a")]);
    assert_eq!(position(&ws, &task("a"), cx), world);
    assert_eq!(selected(&ws, cx), Some(task("a")));
    // It stuck out: the camera moved to show it.
    assert_ne!(camera(&ws, cx), before);
    assert!(in_view(&ws, &task("a"), cx));
}

#[gpui::test]
fn a_removed_repo_and_tracked_pr_open_from_the_canvas_menu_where_it_was_opened_in_view(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["s1", "s2"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    let node = Item::Repo {
        path: repo.root.clone(),
    };
    let s1 = pr_item(&repo, "s1");
    ws.update(cx, |ws, cx| {
        ws.canvas_add_repo(&repo.root, Some((9000., 9000.)), cx);
        let id = ws.tracked_prs()[0].id();
        ws.canvas_add_tracked(&id, Some((-9000., 9000.)), cx);
    });
    ws.update_in(cx, |ws, window, cx| {
        ws.canvas_remove(&node, window, cx);
        ws.canvas_remove(&s1, window, cx);
    });
    cx.run_until_parked();
    assert!(items(&ws, cx).is_empty());

    let at = near_corner(&ws, cx);
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-repos");
    click(cx, "canvas-actions-repo-0");
    assert_eq!(position(&ws, &node, cx), world);
    assert_eq!(selected(&ws, cx), Some(node.clone()));
    assert!(in_view(&ws, &node, cx));

    // Away from the repo's node, so the menu opens on the empty canvas.
    look_away(&ws, cx);
    let at = near_corner(&ws, cx);
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-prs");
    click(cx, "canvas-actions-pr-0");
    assert_eq!(position(&ws, &s1, cx), world);
    assert_eq!(selected(&ws, cx), Some(s1.clone()));
    assert!(in_view(&ws, &s1, cx));
    assert!(in_view(&ws, &pr_item(&repo, "s2"), cx));
}

#[gpui::test]
fn opening_a_node_already_on_the_canvas_from_its_menu_focuses_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    let node = Item::Repo {
        path: repo.root.clone(),
    };
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_add_repo(&repo.root, Some((900., 0.)), cx)
    });
    look_away(&ws, cx);

    right_click(cx, point(px(200.), px(200.)));
    click(cx, "canvas-actions-tasks");
    click(cx, "canvas-actions-tasks-all");
    cx.simulate_input("Task A");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(items(&ws, cx).len(), 2);
    assert_eq!(position(&ws, &task("a"), cx), (0., 0.));
    assert_eq!(selected(&ws, cx), Some(task("a")));
    assert!(in_view(&ws, &task("a"), cx));

    look_away(&ws, cx);
    right_click(cx, point(px(200.), px(200.)));
    click(cx, "canvas-actions-repos");
    click(cx, "canvas-actions-repo-0");
    assert_eq!(items(&ws, cx).len(), 2);
    assert_eq!(position(&ws, &node, cx), (900., 0.));
    assert_eq!(selected(&ws, cx), Some(node.clone()));
    assert!(in_view(&ws, &node, cx));
}

/// Closes panel node `panel` and puts the camera back at the origin, at 100%.
fn close_node_panel(ws: &Entity<Workspace>, panel: &Item, cx: &mut VisualTestContext) {
    let Item::Panel { id } = panel else {
        unreachable!()
    };
    ws.update_in(cx, |ws, window, cx| {
        ws.canvas_close_panel(*id, window, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_tracked_prs_node_makes_a_task_and_stops_tracking(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["feat"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    let feat = pr_item(&repo, "feat");

    // From its menu, as the sidebar row's: New task's form, next to the node.
    node_menu(cx, "pr-repo-feat");
    click(cx, "canvas-menu-task");
    let form = panel_node(&ws, PanelType::Task, cx);
    assert_next_to(&ws, &form, &feat, cx);
    close_node_panel(&ws, &form, cx);

    // Its buttons at its actions level: the same, and Stop tracking taking its node off.
    set_height(&ws, &feat, pr_reaches(&ws, &feat, PrLevel::Actions, cx), cx);
    assert!(node_fits_snugly(
        cx,
        "pr-repo-feat",
        "canvas-pr-repo-feat-actions"
    ));
    click(cx, "canvas-pr-repo-feat-action-task");
    let form = panel_node(&ws, PanelType::Task, cx);
    assert_next_to(&ws, &form, &feat, cx);
    close_node_panel(&ws, &form, cx);
    click(cx, "canvas-pr-repo-feat-action-untrack");
    assert!(cx.read(|cx| ws.read(cx).tracked_prs().is_empty()));
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&feat)));

    // Tracked again, its menu's Stop tracking.
    let prs = state.tracked_prs[0].prs.clone();
    ws.update(cx, |ws, cx| ws.track_prs(prs, cx));
    add_tracked(&ws, (0., 0.), cx);
    node_menu(cx, "pr-repo-feat");
    click(cx, "canvas-menu-untrack");
    assert!(cx.read(|cx| ws.read(cx).tracked_prs().is_empty()));
    assert!(items(&ws, cx).is_empty());
}

#[gpui::test]
fn the_canvas_menus_prs_add_from_github_and_remove_merged(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let state = tracking(&repo, &["feat"]);
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_tracked(&ws, (0., 0.), cx);
    let feat = pr_item(&repo, "feat");

    // As the sidebar's PRs heading: Add from GitHub, and Remove merged only once one is.
    let at = point(px(300.), px(500.));
    let world = world_at(&ws, at, cx);
    right_click(cx, at);
    click(cx, "canvas-actions-prs");
    assert!(cx.debug_bounds("canvas-actions-prs-add").is_some());
    assert!(
        cx.debug_bounds("canvas-actions-prs-remove-merged")
            .is_none()
    );
    // Its PR picker; the PRs picked are tracked, their node where the menu was.
    click(cx, "canvas-actions-prs-add");
    assert!(!actions_open(&ws, cx));
    let picker = cx.read(|cx| ws.read(cx).pr_picker().cloned()).unwrap();
    let hit = plex::github::PrHit {
        repo: "me/repo".into(),
        local: repo.root.clone(),
        number: 20,
        url: "https://github.com/me/repo/pull/20".into(),
        title: "Other".into(),
        body: String::new(),
        is_draft: false,
        base_ref_name: "main".into(),
        head_ref_name: "other".into(),
        is_cross_repository: false,
        author: "ann".into(),
    };
    picker.update(cx, |_, cx| {
        cx.emit(plex::pr_search_view::PrSearchEvent::Continue(vec![hit]))
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).pr_picker().is_none()));
    assert_eq!(cx.read(|cx| ws.read(cx).tracked_prs().len()), 2);
    let other = pr_item(&repo, "other");
    assert_eq!(position(&ws, &other, cx), world);

    // feat merged: Remove merged stops tracking it and takes its node off.
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            let pr = PullRequest {
                number: 11,
                url: "https://github.com/me/repo/pull/11".into(),
                title: "Feat".into(),
                body: String::new(),
                state: "MERGED".into(),
                is_draft: false,
                base_ref_name: "main".into(),
            };
            statuses.set_branch(repo.root.clone(), "feat".into(), PrStatus::Pr(pr), cx);
        })
    });
    cx.run_until_parked();
    // On the empty canvas, not on the node put there.
    right_click(cx, point(px(700.), px(150.)));
    click(cx, "canvas-actions-prs");
    click(cx, "canvas-actions-prs-remove-merged");
    assert_eq!(cx.read(|cx| ws.read(cx).tracked_prs().len()), 1);
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&feat)));
    assert!(cx.read(|cx| ws.read(cx).canvas().contains(&other)));
}

#[gpui::test]
fn an_agent_nodes_menu_splits_creates_its_pr_and_removes_its_worktree(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    set_agent_status(&ws, &repo, PrStatus::NoPr, cx);
    toggle(cx);
    let agent = add_agent(&ws, &repo, cx);

    // As its Chain panel line's menu: Split, its split panel next to it.
    node_menu(cx, "agent-wt-agent");
    for name in ["split", "create-pr", "remove-worktree"] {
        assert!(
            cx.debug_bounds(leak(format!("canvas-menu-{name}")))
                .is_some(),
            "{name}"
        );
    }
    click(cx, "canvas-menu-split");
    let split = panel_node(&ws, PanelType::Split, cx);
    assert_next_to(&ws, &split, &agent, cx);
    close_node_panel(&ws, &split, cx);

    // Create PR, run in place (failing here: no gh); not offered again while it runs.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-create-pr");
    wait_until(cx, "Create PR to fail", |cx| {
        cx.read(|cx| {
            (ws.read(cx).pr_actions().read(cx))
                .failure(&repo.worktree)
                .is_some()
        })
    });

    // Its PR's node offers them too.
    let pr = add_agent_pr(&ws, &repo, cx);
    node_menu(cx, "pr-repo-a-agent");
    for name in ["split", "create-pr"] {
        assert!(
            cx.debug_bounds(leak(format!("canvas-menu-{name}")))
                .is_some(),
            "{name}"
        );
    }
    cx.simulate_keystrokes("escape");
    ws.update_in(cx, |ws, window, cx| ws.canvas_remove(&pr, window, cx));
    let agent = add_agent(&ws, &repo, cx);

    // Remove worktree…: the sidebar's confirm.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-remove-worktree");
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));
    ws.update(cx, |ws, cx| ws.cancel_removal(cx));
    // Its worktree row's button, the same; once removed, its node goes.
    set_height(
        &ws,
        &agent,
        agent_reaches(&ws, &agent, AgentLevel::Worktree, cx),
        cx,
    );
    click(cx, "canvas-agent-wt-agent-remove");
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));
    ws.update_in(cx, |ws, window, cx| ws.remove_worktree(false, window, cx));
    wait_until(cx, "the removal", |cx| {
        !repo.worktree.exists() && !cx.read(|cx| ws.read(cx).canvas().contains(&agent))
    });
}

#[gpui::test]
fn a_stacked_agents_node_asks_it_to_merge_its_moved_base_and_retargets(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    std::fs::write(repo.worktree.join("a.txt"), "a's, more\n").unwrap();
    git(&repo.worktree, &["commit", "-qam", "More of task a"]);
    let (ws, cx) = open_workspace(cx, &tmp, &chain_state(&repo, &b), &repo);
    toggle(cx);
    // b's agent's node alone, without its task's.
    let agent = Item::Agent {
        worktree: b.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("b", true, cx);
        ws.update_canvas(
            |canvas| {
                canvas.remove(&task("b"));
                canvas.move_to(&agent, 0., 0.);
                canvas.camera = Camera::default();
            },
            cx,
        );
    });
    cx.run_until_parked();
    let view = view(&ws, cx);
    wait_until(cx, "the moved base", |cx| {
        cx.read(|cx| view.read(cx).moved(&b))
    });

    // a's PR merged into main, b's still on a-dev: rebase and retarget offered too.
    let pr = |number: u64, state: &str, base: &str| PullRequest {
        number,
        url: format!("https://github.com/me/repo/pull/{number}"),
        title: format!("PR {number}"),
        body: String::new(),
        state: state.into(),
        is_draft: false,
        base_ref_name: base.into(),
    };
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            statuses.set(
                repo.worktree.clone(),
                PrStatus::Pr(pr(6, "MERGED", "main")),
                cx,
            );
            statuses.set(b.clone(), PrStatus::Pr(pr(7, "OPEN", "a-dev")), cx);
        })
    });
    cx.run_until_parked();
    node_menu(cx, "agent-wt-b");
    for name in ["merge", "rebase", "retarget"] {
        assert!(
            cx.debug_bounds(leak(format!("canvas-menu-{name}")))
                .is_some(),
            "{name}"
        );
    }
    // "Ask agent to merge" sends it follow-up work, as the Chain panel's.
    click(cx, "canvas-menu-merge");
    let dir = cx.read(|cx| ws.read(cx).task_dir("b").unwrap());
    let follow_up = dir.join("agents/dev/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");

    // Retarget runs in place (failing here: no gh).
    node_menu(cx, "agent-wt-b");
    click(cx, "canvas-menu-retarget");
    wait_until(cx, "Retarget to fail", |cx| {
        cx.read(|cx| (ws.read(cx).pr_actions().read(cx)).failure(&b).is_some())
    });
}

#[gpui::test]
fn a_repo_nodes_worktree_rows_remove_a_worktree_after_the_confirm(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    let node = add_repo(&ws, &repo, cx);
    // Its own checkout isn't removable, the agent's worktree is: a menu row for it.
    let worktrees = cx.read(|cx| ws.read(cx).canvas_repo(&repo.root).unwrap().worktrees);
    let ix = worktrees
        .iter()
        .position(|w| w.path == repo.worktree)
        .unwrap();
    let own = worktrees.iter().position(|w| w.own).unwrap();
    node_menu(cx, "repo-repo");
    assert!(
        cx.debug_bounds(leak(format!("canvas-menu-remove-worktree-{own}")))
            .is_none()
    );
    click(cx, leak(format!("canvas-menu-remove-worktree-{ix}")));
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));
    ws.update(cx, |ws, cx| ws.cancel_removal(cx));

    // Its row's button at its worktrees level, the same confirm.
    set_height(
        &ws,
        &node,
        repo_reaches(&ws, &node, RepoLevel::Worktrees, cx),
        cx,
    );
    assert!(
        cx.debug_bounds(leak(format!("canvas-repo-repo-worktree-{own}-remove")))
            .is_none()
    );
    click(cx, leak(format!("canvas-repo-repo-worktree-{ix}-remove")));
    assert!(cx.read(|cx| ws.read(cx).removal_shown()));
    ws.update_in(cx, |ws, window, cx| ws.remove_worktree(false, window, cx));
    wait_until(cx, "the removal", |cx| {
        !repo.worktree.exists()
            && cx.read(|cx| ws.read(cx).canvas_repo(&repo.root).unwrap().worktrees.len()) == 1
    });
}

/// The "Finish chain…" confirm's view, once open.
fn finish_chain_view(
    ws: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Option<Entity<plex::finish_chain_view::FinishChainView>> {
    cx.read(|cx| {
        let panel = (ws.read(cx).panels().iter()).find(|p| p.kind == PanelType::FinishChain)?;
        panel.view.clone().downcast().ok()
    })
}

/// Waits until the confirm knows what removing each worktree would lose.
fn wait_for_losses(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    wait_until(cx, "the losses", |cx| {
        let view = finish_chain_view(ws, cx).unwrap();
        cx.read(|cx| {
            (view.read(cx).tasks().iter())
                .filter(|task| task.finishes())
                .flat_map(|task| &task.worktrees)
                .all(|row| row.loss.is_some())
        })
    });
}

fn done(ws: &Entity<Workspace>, id: &str, cx: &VisualTestContext) -> bool {
    saved_task(ws, id, cx).unwrap().done
}

/// `chain_state` with c to do (blocked on b): not started, so left as it is.
fn chain_to_finish(repo: &Repo, b: &std::path::Path) -> WorkspaceState {
    let mut state = chain_state(repo, b);
    state.tasks[2].stage = Stage::Todo;
    state
}

#[gpui::test]
fn finish_chain_from_a_task_panel_removes_only_the_ticked_worktrees(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chain_to_finish(&repo, &b), &repo);
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    cx.run_until_parked();
    click(cx, "task-menu");
    click(cx, "task-finish-chain");
    // Next to the chain's panel, opened with it; its tasks dependencies first, c left.
    assert_eq!(chain_panels(&ws, cx).len(), 1);
    let view = finish_chain_view(&ws, cx).unwrap();
    let listed = cx.read(|cx| {
        (view.read(cx).tasks().iter())
            .map(|task| (task.id.clone(), task.finishes()))
            .collect::<Vec<_>>()
    });
    let row = |id: &str, finishes| (id.to_string(), finishes);
    assert_eq!(listed, [row("a", true), row("b", true), row("c", false)]);
    wait_for_losses(&ws, cx);

    // a's worktree kept, b's removed (ticked by default).
    click(cx, "finish-chain-worktree-a-0");
    click(cx, "finish-chain-confirm");
    wait_until(cx, "b's worktree removed", |_| !b.exists());
    assert!(repo.worktree.exists());
    assert!(done(&ws, "a", cx) && done(&ws, "b", cx));
    assert!(!done(&ws, "c", cx));
    assert!(finish_chain_view(&ws, cx).is_none());
}

#[gpui::test]
fn the_chain_panel_opens_finish_chain_and_cancel_closes_it(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chain_to_finish(&repo, &b), &repo);
    ws.update_in(cx, |ws, window, cx| ws.open_chain_panel("c", window, cx));
    cx.run_until_parked();
    click(cx, "chain-finish-chain");
    assert!(finish_chain_view(&ws, cx).is_some());
    wait_for_losses(&ws, cx);
    click(cx, "finish-chain-cancel");
    assert!(finish_chain_view(&ws, cx).is_none());
    assert!(!done(&ws, "a", cx) && !done(&ws, "b", cx));
    assert!(b.exists() && repo.worktree.exists());
}

#[gpui::test]
fn finish_chain_on_the_canvas_lays_the_chain_out_with_its_confirm_beside(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    let (ws, cx) = open_workspace(cx, &tmp, &chain_to_finish(&repo, &b), &repo);
    toggle(cx);
    // The chain's nodes moved around, b bigger, c not there.
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (800., 300.), cx);
    set_height(&ws, &task("b"), 400., cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    node_menu(cx, "task-b");
    click(cx, "canvas-menu-finish-chain");
    // A column again, in the chain's order, at their kind's size.
    let [(xa, ya, _, ha), (xb, yb, _, hb), (xc, yc, ..)] =
        ["a", "b", "c"].map(|id| node(&ws, &task(id), cx).0);
    assert_eq!(hb, ha);
    assert!(
        xa == xb && xb == xc && ya < yb && yb < yc,
        "{:?}",
        [(xa, ya), (xb, yb), (xc, yc)]
    );
    // Its confirm, a node right of the column's top, in its flow.
    let confirm = panel_node(&ws, PanelType::FinishChain, cx);
    assert_in_flow(&ws, &confirm, &task("a"), cx);
    assert!(chain_panels(&ws, cx).is_empty());
    wait_for_losses(&ws, cx);

    // Taller, to show all of it without scrolling.
    set_height(&ws, &confirm, 600., cx);
    click(cx, "finish-chain-confirm");
    wait_until(cx, "the worktrees removed", |_| {
        !b.exists() && !repo.worktree.exists()
    });
    assert!(done(&ws, "a", cx) && done(&ws, "b", cx) && !done(&ws, "c", cx));
    // Their nodes stay, as a finished task's does; the confirm's goes.
    let on = items(&ws, cx);
    assert!(on.contains(&task("a")) && on.contains(&task("b")));
    assert!(!on.contains(&confirm));
}

/// The ports the canvas drew last: per task, its waiting node and its ports' titles.
fn drawn_ports(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<(String, Item, Vec<String>)> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).drawn_ports())
}

/// Lets the rails' moves (real time) end, drawn again at their end.
fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(360));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

/// The pointer away, then onto node `key`'s rail: its first bubbles fan out.
fn hover_rail(cx: &mut VisualTestContext, key: &str) {
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    cx.run_until_parked();
    let selector: &'static str = format!("canvas-rail-{key}").leak();
    let at = center(cx, selector);
    cx.simulate_mouse_move(at, None, Modifiers::none());
    // Out once the pointer stayed on it.
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_OPEN_DELAY + Duration::from_millis(10));
    settle(cx);
}

/// Node `key`'s rail pointed at and clicked: its whole menu fans out.
fn open_rail(cx: &mut VisualTestContext, key: &str) {
    hover_rail(cx, key);
    let selector: &'static str = format!("canvas-rail-{key}").leak();
    click(cx, selector);
    settle(cx);
}

/// How far node `item`'s rail is out: 0 its rail, 1 its bubbles, 2 its bubbles kept out.
fn rail_level(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> u8 {
    let view = view(ws, cx);
    match cx.read(|cx| view.read(cx).rail_out(item)) {
        (false, _) => 0,
        (true, false) => 1,
        (true, true) => 2,
    }
}

/// The wheel over node `key`'s bubbles, scrolling them until `bubble` is at the top of their
/// window.
fn scroll_rail_to(cx: &mut VisualTestContext, key: &str, bubble: &str) {
    let list = center(cx, format!("canvas-rail-{key}-list").leak());
    let top = cx
        .debug_bounds(format!("canvas-rail-{key}-list").leak())
        .unwrap()
        .top();
    let at = cx.debug_bounds(bubble.to_string().leak()).unwrap().top();
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: list,
        delta: gpui::ScrollDelta::Pixels(point(px(0.), top - at)),
        modifiers: Modifiers::none(),
        ..Default::default()
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_ready_plans_ports_suggest_running_it_and_running_it_starts_its_agents(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();

    // To do: its ports on its node, Start suggested; Enter on the canvas runs it.
    let titles = |titles: &[&str]| titles.iter().map(|t| t.to_string()).collect::<Vec<_>>();
    assert_eq!(
        drawn_ports(&ws, cx),
        [(
            "b".to_string(),
            task("b"),
            titles(&["Start", "Run on auto", "Edit", "Discard task"])
        )]
    );
    // On its rail, a dot each; its bubbles out once the rail's pointed at.
    assert!(cx.debug_bounds("canvas-rail-task-b-dot-0").is_some());
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);
    hover_rail(cx, "task-b");
    assert_eq!(rail_level(&ws, &task("b"), cx), 1);
    let (node, start) = (
        cx.debug_bounds("canvas-node-task-b").unwrap(),
        cx.debug_bounds("canvas-port-b-start").unwrap(),
    );
    assert!(start.left() > node.right() && start.top() >= node.top() - px(1.));
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let stage = |cx: &VisualTestContext| {
        cx.read(|cx| {
            (ws.read(cx).tasks().iter())
                .find(|t| t.id == "b")
                .unwrap()
                .stage
        })
    };
    assert_eq!(stage(cx), Stage::Started);

    // The lead proposes a plan: Run plan on the lead's node.
    let dir = cx.read(|cx| ws.read(cx).task_dir("b")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "repo", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "repo", "name": "web", "prompt": "Show it on the page"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &plex::task_mcp::Scope::Task(dir)).unwrap();
    let lead = Item::Lead { task: "b".into() };
    wait_until(cx, "the plan's ports", |cx| {
        drawn_ports(&ws, cx)
            .first()
            .is_some_and(|(_, node, titles)| *node == lead && titles[0] == "Run plan")
    });
    hover_rail(cx, "lead-b");
    assert!(cx.debug_bounds("canvas-ports-b-label").is_some());
    assert!(
        cx.debug_bounds("canvas-port-b-ask-lead-to-change")
            .is_some()
    );

    // Hovered, its ghosts: an agent each, right of the lead, where the flow would put them.
    let at = center(cx, "canvas-port-b-run-plan");
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.run_until_parked();
    let view = view(&ws, cx);
    let (preview, names) = cx.read(|cx| view.read(cx).port_preview().cloned()).unwrap();
    assert_eq!(names, ["Agent · api", "Agent · web"]);
    let lead_rect = cx.read(|cx| ws.read(cx).canvas().node(&lead).unwrap().rect());
    assert_eq!(preview.ghosts.len(), 2);
    assert!(
        (preview.ghosts.iter()).all(|(x, _)| *x >= lead_rect.x + lead_rect.w + canvas::FLOW_GAP_X)
    );
    assert!(cx.debug_bounds("canvas-port-ghost-1").is_some());
    // Nothing moved for real.
    assert!(cx.read(|cx| {
        ws.read(cx)
            .tasks()
            .iter()
            .find(|t| t.id == "b")
            .unwrap()
            .agents
            .is_empty()
    }));

    click(cx, "canvas-port-b-run-plan");
    wait_until(cx, "its agents started", |cx| {
        cx.read(|cx| {
            let task = ws
                .read(cx)
                .tasks()
                .iter()
                .find(|t| t.id == "b")
                .unwrap()
                .clone();
            task.agents.len() == 2 && task.plan.is_none()
        })
    });
    // Shown as their nodes in the flow, as the lead is, not as panels on the canvas (those
    // open from the node's menu).
    let agents: Vec<Item> = cx.read(|cx| {
        (ws.read(cx).tasks().iter())
            .find(|t| t.id == "b")
            .unwrap()
            .agents
            .iter()
            .map(|agent| Item::Agent {
                worktree: agent.worktree.clone(),
            })
            .collect()
    });
    let on = items(&ws, cx);
    assert!(agents.iter().all(|agent| on.contains(agent)));
    assert!(!on.iter().any(|item| matches!(item, Item::Panel { .. })));
}

#[gpui::test]
fn each_done_agent_gets_its_own_ports_and_enter_runs_the_one_suggested(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // A second agent, in a worktree of its own.
    let web = repo.root.parent().unwrap().join("wt-web");
    git(
        &repo.root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "a/web",
            web.to_str().unwrap(),
        ],
    );
    let mut state = state(&repo);
    state.tasks[0].agents.push(TaskAgent {
        name: "web".into(),
        repo: repo.root.clone(),
        branch: "a/web".into(),
        worktree: web.clone(),
        ..TaskAgent::default()
    });
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let web_agent = Item::Agent {
        worktree: web.clone(),
    };

    // Both done: each agent's node has its ports, the task-wide ones with the last agent's.
    let ports = drawn_ports(&ws, cx);
    let sets: Vec<_> = ports.iter().filter(|(task, ..)| task == "a").collect();
    assert_eq!(sets.len(), 2, "{sets:?}");
    assert_eq!(sets[0].1, web_agent);
    // (No PR step offered here: gh isn't set up, so no Create PR.)
    assert_eq!(
        sets[0].2,
        ["Review changes", "Walk me through", "Re-run web…"]
    );
    assert_eq!(sets[1].1, agent);
    assert_eq!(sets[1].2, ["Re-run agent…"]);
    // Each agent's on its own rail, each fanning out its own.
    hover_rail(cx, "agent-wt-web");
    assert!(cx.debug_bounds("canvas-port-a-review-changes").is_some());
    assert_eq!(rail_level(&ws, &agent, cx), 0);
    hover_rail(cx, "agent-wt-agent");
    assert!(cx.debug_bounds("canvas-port-a.1-re-run-agent").is_some());
    // One suggested port across them.
    let suggested = cx.read(|cx| {
        let tasks = ws.read(cx).canvas_ports("a", cx);
        (tasks.iter().flat_map(|set| &set.ports))
            .filter(|port| port.kind == plex::canvas_ports::PortKind::Suggested)
            .count()
    });
    assert_eq!(suggested, 1);

    // Enter runs it: Review changes opens the Task diff in the flow.
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let diff = panel_node(&ws, PanelType::TaskDiff, cx);
    assert_eq!(
        cx.read(|cx| ws.read(cx).canvas().flow_of(&diff).map(str::to_string)),
        Some("a".into())
    );
    // Now the review's ports on it, the agents' own still on theirs.
    wait_until(cx, "the review's ports", |cx| {
        drawn_ports(&ws, cx)
            .iter()
            .any(|(task, node, _)| task == "a" && *node == diff)
    });
    let nodes: Vec<Item> = (drawn_ports(&ws, cx).into_iter())
        .filter(|(task, ..)| task == "a")
        .map(|(_, node, _)| node)
        .collect();
    assert_eq!(nodes, [diff, agent, web_agent]);
}

#[gpui::test]
fn done_agents_ports_stay_inactive_while_the_lead_works(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    let dir = cx.read(|cx| ws.read(cx).task_dir("a")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let held = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).canvas_drawn_ports("a", cx).1);

    // Its agent done: its ports.
    let before = drawn_ports(&ws, cx);
    assert!(before.iter().any(|(task, ..)| task == "a"), "{before:?}");
    assert!(!held(cx));

    // The lead takes a message: they stay where they were, inactive.
    let (_, hook) = claude(&ws, &tmp, &dir, "true", cx);
    hook(r#""UserPromptSubmit","prompt":"and the tests?""#);
    wait_until(cx, "the lead at work", |cx| held(cx));
    cx.run_until_parked();
    assert_eq!(drawn_ports(&ws, cx), before);
    hover_rail(cx, "agent-wt-agent");
    let rect = cx.debug_bounds("canvas-port-a-review-changes").unwrap();
    // Neither a click nor Enter runs them.
    cx.simulate_click(rect.center(), Modifiers::none());
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let diffs = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::TaskDiff)
            .count()
    });
    assert_eq!(diffs, 0);

    // Done: the task's ports again, active.
    hook(r#""Stop""#);
    wait_until(cx, "the lead done", |cx| !held(cx));
    cx.run_until_parked();
    assert_eq!(drawn_ports(&ws, cx), before);
    hover_rail(cx, "agent-wt-agent");
    click(cx, "canvas-port-a-review-changes");
    panel_node(&ws, PanelType::TaskDiff, cx);
}

#[gpui::test]
fn an_agents_question_is_answered_from_its_ports(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // Its terminal echoes what it gets.
    let (id, hook) = claude(&ws, &tmp, &repo.worktree, "cat", cx);
    hook(
        r#""PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which color?","header":"Color","multiSelect":false,"options":[{"label":"Red",
        "description":"Warm"},{"label":"Blue","description":"Cool"}]}]}"#,
    );
    hook(r#""PermissionRequest""#);
    wait_until(cx, "the question", |cx| {
        cx.read(|cx| ws.read(cx).canvas_agent(&repo.worktree, cx))
            .is_some_and(|card| card.live.questions.len() == 1)
    });
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let ports = drawn_ports(&ws, cx);
    let (_, node, titles) = ports.iter().find(|(task, ..)| task == "a").unwrap();
    assert_eq!(*node, agent);
    assert_eq!(*titles, ["Red", "Blue", "Type an answer…"]);

    // An option is its number typed into its Claude; a free answer, typed in the port's own
    // box, the number of "Type something.", the text, then Enter.
    hover_rail(cx, "agent-wt-agent");
    click(cx, "canvas-port-a-blue");
    // Run, its bubbles fold back, out again once pointed at anew.
    settle(cx);
    assert_eq!(rail_level(&ws, &agent, cx), 0);
    hover_rail(cx, "agent-wt-agent");
    click(cx, "canvas-port-a-type-an-answer");
    assert!(
        cx.debug_bounds("canvas-port-a-type-an-answer-input")
            .is_some()
    );
    cx.simulate_input("Teal");
    cx.simulate_keystrokes("enter");
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(400));
    wait_until(cx, "the answers typed", |cx| {
        terminal_text(&ws, id, cx).contains("23Teal")
    });
}

#[gpui::test]
fn an_open_prs_merge_port_squash_merges_it_with_gh(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    let gh_dir = TempDir::new();
    let body = r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
case "$1 $2" in
  "pr view") echo '{"state":"OPEN","isDraft":false,"mergeable":"MERGEABLE","mergeStateStatus":"CLEAN"}' ;;
  "pr merge") echo "merged" ;;
  "pr list") echo '[]' ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&gh_dir.0, "gh", body);
    ws.update(cx, |ws, cx| ws.set_gh_program(gh, cx));
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    set_agent_pr(&ws, &repo, "Title", "Body", cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agent_prs(&repo.worktree, None, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let ports = drawn_ports(&ws, cx);
    let (_, node, titles) = ports.iter().find(|(task, ..)| task == "a").unwrap();
    assert_eq!(*node, pr_item(&repo, "a/agent"));
    assert_eq!(*titles, ["Merge", "Request review", "Close PR"]);

    hover_rail(cx, "pr-repo-a-agent");
    click(cx, "canvas-port-a-merge");
    let log = gh_dir.0.join("log");
    wait_until(cx, "gh pr merge", |_| {
        std::fs::read_to_string(&log)
            .unwrap_or_default()
            .contains("pr merge 7 --repo=me/repo --squash")
    });
    let said = std::fs::read_to_string(&log).unwrap();
    // Whether it can be merged, asked first.
    let view_at = said.find("pr view 7").unwrap();
    assert!(view_at < said.find("pr merge 7").unwrap());
    wait_until(cx, "not busy", |cx| {
        cx.read(|cx| !ws.read(cx).canvas_pr_busy(&repo.worktree))
    });
}

#[gpui::test]
fn a_finished_tasks_flow_folds_back_into_its_node(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    state.tasks[0].done = true;
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    let lead = Item::Lead { task: "a".into() };
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.start_flow("a");
                canvas.join_flow("a", lead.clone(), task("a"));
                canvas.join_flow("a", agent.clone(), lead.clone());
            },
            cx,
        )
    });
    cx.run_until_parked();
    // Only its node is left, with nothing to suggest.
    assert_eq!(items(&ws, cx), [task("a")]);
    assert!(drawn_ports(&ws, cx).iter().all(|(task, ..)| task != "a"));
}

/// The nodes whose rail the canvas drew last.
fn drawn_rails(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<Item> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).drawn_rails().to_vec())
}

/// The rail out the furthest and the rest of its menu: (group, labels) per group.
type RailList = Option<(Item, Vec<(&'static str, Vec<String>)>)>;

fn rail_list(ws: &Entity<Workspace>, cx: &VisualTestContext) -> RailList {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).rail_list(cx))
}

/// Lets a rail's linger delay pass.
fn past_linger(cx: &mut VisualTestContext) {
    cx.executor()
        .advance_clock(canvas_view::RAIL_LINGER + Duration::from_millis(50));
    cx.run_until_parked();
}

#[gpui::test]
fn a_rail_fans_out_all_its_actions_when_pointed_at_six_at_a_time_scrolling(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    // Side by side, each one's bubbles clear of the other and on screen.
    add_task(&ws, "b", (900., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(None, cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    cx.run_until_parked();

    // B waits on the user (to do): its rail is there, its bubbles in.
    assert!(drawn_rails(&ws, cx).contains(&task("b")));
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);
    assert_eq!(rail_list(&ws, cx), None);
    // Pointed at: its next steps, then every row of its "⋮" menu, grouped, no More….
    hover_rail(cx, "task-b");
    assert_eq!(rail_level(&ws, &task("b"), cx), 1);
    let labels = |labels: &[&str]| labels.iter().map(|l| l.to_string()).collect::<Vec<_>>();
    assert_eq!(
        rail_list(&ws, cx),
        Some((
            task("b"),
            vec![
                ("Now", labels(&["Start", "Run", "Add to chain…"])),
                ("Open", labels(&["Open in panel"])),
                (
                    "Manage",
                    labels(&[
                        "Edit",
                        "Archive",
                        "Focus",
                        "Remove from canvas",
                        "Copy text"
                    ])
                ),
                ("Danger", labels(&["Delete task…"])),
            ]
        ))
    );
    assert!(cx.debug_bounds("canvas-more-task-b").is_none());
    // Six at a time in their window, the next steps first; a hint says there are more.
    let list = cx.debug_bounds("canvas-rail-task-b-list").unwrap();
    assert!((f32::from(list.size.height) - canvas::RAIL_WINDOW_H).abs() < 1.);
    let start = cx.debug_bounds("canvas-port-b-start").unwrap();
    assert!(start.top() >= list.top() && start.bottom() <= list.bottom());
    let below = cx.debug_bounds("canvas-rail-task-b-below").unwrap();
    assert!(below.top() >= list.bottom() - px(0.5));
    let archive = cx.debug_bounds("canvas-more-task-b-archive").unwrap();
    assert!(archive.top() >= list.bottom());
    assert!(cx.debug_bounds("canvas-more-task-b-group-danger").is_some());
    // The wheel scrolls them: Archive in the window, a hint over it for those above.
    scroll_rail_to(cx, "task-b", "canvas-more-task-b-archive");
    let archive = cx.debug_bounds("canvas-more-task-b-archive").unwrap();
    assert!(archive.top() >= list.top() - px(0.5) && archive.bottom() <= list.bottom() + px(0.5));
    assert!(cx.debug_bounds("canvas-rail-task-b-above").is_some());
    // Each as wide as its text: none cut off.
    for name in ["archive", "remove", "copy-text", "delete"] {
        let bubble: &'static str = format!("canvas-more-task-b-{name}").leak();
        let text: &'static str = format!("canvas-more-task-b-{name}-text").leak();
        let (bubble, text) = (
            cx.debug_bounds(bubble).unwrap(),
            cx.debug_bounds(text).unwrap(),
        );
        assert!(
            text.right() <= bubble.right() - px(12.),
            "{name}: {text:?} in {bubble:?}"
        );
    }
    // A row clicked runs, as the menu's, and folds it.
    click(cx, "canvas-more-task-b-archive");
    assert!(saved_task(&ws, "b", cx).unwrap().archived);
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);

    // A's: out while the pointer's on it, folding back once it left for the linger delay.
    hover_rail(cx, "task-a");
    assert_eq!(rail_level(&ws, &task("a"), cx), 1);
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("a"), cx), 1);
    past_linger(cx);
    assert_eq!(rail_level(&ws, &task("a"), cx), 0);
    // Reached from the rail within the delay, its bubbles stay out.
    hover_rail(cx, "task-a");
    let at = center(cx, "canvas-port-a-start");
    cx.simulate_mouse_move(at, None, Modifiers::none());
    past_linger(cx);
    assert_eq!(rail_level(&ws, &task("a"), cx), 1);
    // A click on the rail keeps them out with the pointer gone; Esc folds them.
    open_rail(cx, "task-a");
    assert_eq!(rail_level(&ws, &task("a"), cx), 2);
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    past_linger(cx);
    assert_eq!(rail_level(&ws, &task("a"), cx), 2);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("a"), cx), 0);
    open_rail(cx, "task-a");
    click(cx, "canvas-port-a-edit");
    assert_eq!(panels_of(&ws, PanelType::Task, cx), 1);
    assert_eq!(rail_level(&ws, &task("a"), cx), 0);
}

#[gpui::test]
fn a_node_not_waiting_has_its_rail_too(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.canvas_select(None, cx);
        let clear = Camera {
            x: 400.,
            y: 300.,
            zoom: 1.,
        };
        ws.update_canvas(|canvas| canvas.camera = clear, cx)
    });
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    cx.run_until_parked();

    // Task a's node, not waiting: its rail always there, down its right edge, with its dots;
    // no "⋮" button besides.
    assert!(drawn_rails(&ws, cx).contains(&task("a")));
    let (rail, node) = (
        cx.debug_bounds("canvas-rail-task-a").unwrap(),
        cx.debug_bounds("canvas-node-task-a").unwrap(),
    );
    assert!(rail.left() >= node.right() - px(1.) && rail.left() < node.right() + px(20.));
    assert!(rail.top() >= node.top() - px(1.) && rail.bottom() <= node.bottom() + px(1.));
    assert!(cx.debug_bounds("canvas-rail-task-a-dot-0").is_some());
    assert!(cx.debug_bounds("canvas-node-menu-task-a").is_none());
    // Pointed at, its menu's rows, grouped.
    hover_rail(cx, "task-a");
    assert_eq!(rail_level(&ws, &task("a"), cx), 1);
    let (on, groups) = rail_list(&ws, cx).unwrap();
    assert_eq!(on, task("a"));
    assert!(!groups.is_empty());
    assert!(cx.debug_bounds("canvas-rail-task-a-list").is_some());
}

#[gpui::test]
fn an_agents_ask_opens_its_box_on_its_rail_from_there_and_its_menu(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("a", true, cx);
        ws.canvas_select(None, cx);
        // Clear of the task list docked at the top left.
        let clear = Camera {
            x: 400.,
            y: 300.,
            zoom: 1.,
        };
        ws.update_canvas(|canvas| canvas.camera = clear, cx)
    });
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };

    // Its work done, the agent waits on the user: its rail's menu, Ask agent… first.
    assert_eq!(drawn_ports(&ws, cx)[0].1, agent);
    assert!(drawn_rails(&ws, cx).contains(&agent));
    open_rail(cx, "agent-wt-agent");
    scroll_rail_to(cx, "agent-wt-agent", "canvas-more-agent-wt-agent-ask-agent");
    let (on, groups) = rail_list(&ws, cx).unwrap();
    assert_eq!(on, agent);
    assert_eq!(groups[0].0, "Now");
    assert_eq!(groups[0].1[0], "Ask agent…");
    let open = groups.iter().find(|(g, _)| *g == "Open").unwrap();
    assert!(open.1.contains(&"Open in panel".to_string()));

    // Its box opens in place of its bubble, focused, staying out while it's typed in; Esc
    // folds it all back.
    click(cx, "canvas-more-agent-wt-agent-ask-agent");
    assert!(view_asking(&ws, cx));
    assert!(
        cx.debug_bounds("canvas-more-agent-wt-agent-ask-agent-input")
            .is_some()
    );
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    past_linger(cx);
    assert!(view_asking(&ws, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(rail_list(&ws, cx), None);
    assert!(!view_asking(&ws, cx));

    // The "⋮" menu lists it too, opening the same box.
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-ask-agent");
    assert!(view_asking(&ws, cx));
    assert_eq!(rail_list(&ws, cx).unwrap().0, agent);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(rail_list(&ws, cx), None);

    // Tab: the bubbles of the focused task's waiting node, kept out: the pointer away doesn't
    // fold them, Esc does.
    cx.simulate_keystrokes("tab");
    cx.run_until_parked();
    assert_eq!(rail_list(&ws, cx).unwrap().0, agent);
    cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
    past_linger(cx);
    assert!(rail_list(&ws, cx).is_some());
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(rail_list(&ws, cx), None);
}

fn view_asking(ws: &Entity<Workspace>, cx: &VisualTestContext) -> bool {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).rail_asking())
}

/// Two flows: task a's (its agent's Claude running `cat`, not asking yet) at the top, task b's
/// (started, its lead planning) far below it, b focused with the camera on it. The agent's
/// panel, and what reports a hook event for it.
fn two_flows<'a>(
    tmp: &TempDir,
    repo: &Repo,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    &'a mut VisualTestContext,
    plex::layout::PanelId,
    impl Fn(&str) + use<>,
) {
    let (ws, cx) = open_workspace(cx, tmp, &state(repo), repo);
    let (id, hook) = claude(&ws, tmp, &repo.worktree, "cat", cx);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    add_task(&ws, "b", (0., 3000.), cx);
    let b = position(&ws, &task("b"), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.camera = Camera {
                    x: 100. - b.0,
                    y: 100. - b.1,
                    zoom: 1.,
                }
            },
            cx,
        )
    });
    cx.run_until_parked();
    node_menu(cx, "task-b");
    click(cx, "canvas-menu-start");
    // B's row: the camera to its lead, planning.
    click(cx, "canvas-task-row-b");
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("b"));
    (ws, cx, id, hook)
}

fn focused_task(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Option<String> {
    cx.read(|cx| ws.read(cx).canvas_focused_task())
}

fn task_rows(
    ws: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Vec<(String, canvas_flow::Attention)> {
    cx.read(|cx| {
        (ws.read(cx).canvas_task_rows(cx).into_iter())
            .map(|row| (row.id, row.attention))
            .collect()
    })
}

fn drawn_pointers(
    ws: &Entity<Workspace>,
    cx: &VisualTestContext,
) -> Vec<(String, String, canvas_flow::Side)> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).drawn_pointers().to_vec())
}

/// Has the agent's Claude ask which color, as its hooks would.
fn ask_color(
    ws: &Entity<Workspace>,
    repo: &Repo,
    hook: &impl Fn(&str),
    cx: &mut VisualTestContext,
) {
    hook(
        r#""PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which color?","header":"Color","multiSelect":false,"options":[{"label":"Red",
        "description":"Warm"},{"label":"Blue","description":"Cool"}]}]}"#,
    );
    hook(r#""PermissionRequest""#);
    wait_until(cx, "the question", |cx| {
        cx.read(|cx| ws.read(cx).canvas_agent(&repo.worktree, cx))
            .is_some_and(|card| card.live.questions.len() == 1)
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_background_tasks_question_shows_first_and_points_from_the_edge_without_moving_the_view(
    cx: &mut TestAppContext,
) {
    use canvas_flow::Attention;
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx, _, hook) = two_flows(&tmp, &repo, cx);
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    assert!(cx.debug_bounds("canvas-task-list").is_some());
    assert!(!in_view(&ws, &agent, cx));
    let before = camera(&ws, cx);
    // Its agent's done, its work waiting for review: already a pill, "waits".
    let pointers = drawn_pointers(&ws, cx);
    assert_eq!(pointers[0].1, "a · Agent agent waits ↑");
    assert_eq!(task_rows(&ws, cx)[0], ("a".to_string(), Attention::Waiting));

    // A's agent asks: a's row comes first with the asking dot, and its pill on the top edge
    // says it asks; the view and the focused task stay.
    ask_color(&ws, &repo, &hook, cx);
    let rows = task_rows(&ws, cx);
    assert_eq!(rows[0], ("a".to_string(), Attention::Asking));
    assert_eq!(rows[1].0, "b");
    assert_eq!(
        drawn_pointers(&ws, cx),
        [(
            "a".to_string(),
            "a · Agent agent asks ↑".to_string(),
            canvas_flow::Side::Top
        )]
    );
    assert!(cx.debug_bounds("canvas-pointer-a").is_some());
    assert_eq!(camera(&ws, cx), before);
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("b"));

    // The pill: task a focused, the camera on its agent, asking.
    click(cx, "canvas-pointer-a");
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("a"));
    assert_eq!(selected(&ws, cx), Some(agent.clone()));
    assert!(in_view(&ws, &agent, cx));
    assert!(drawn_pointers(&ws, cx).is_empty());
}

#[gpui::test]
fn the_task_lists_rows_focus_their_task_and_take_the_camera_there(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx, _, hook) = two_flows(&tmp, &repo, cx);
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let lead = Item::Lead { task: "b".into() };
    assert!(in_view(&ws, &lead, cx));
    ask_color(&ws, &repo, &hook, cx);
    click(cx, "canvas-task-row-a");
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("a"));
    assert!(in_view(&ws, &agent, cx));
    assert!(!in_view(&ws, &lead, cx));
    // And back.
    click(cx, "canvas-task-row-b");
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("b"));
    assert!(in_view(&ws, &lead, cx));
}

#[gpui::test]
fn a_background_tasks_question_is_answered_from_its_port_focusing_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx, id, hook) = two_flows(&tmp, &repo, cx);
    ask_color(&ws, &repo, &hook, cx);
    // A's agent in view, b still focused: its decisions show, bright.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    let at = camera(&ws, cx);
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("b"));
    hover_rail(cx, "agent-wt-agent");
    assert!(cx.debug_bounds("canvas-port-a-blue").is_some());

    // Answered in place: typed into its Claude, task a focused, the camera where it was.
    click(cx, "canvas-port-a-blue");
    assert_eq!(focused_task(&ws, cx).as_deref(), Some("a"));
    assert_eq!(camera(&ws, cx), at);
    wait_until(cx, "the answer typed", |cx| {
        terminal_text(&ws, id, cx).contains('2')
    });
}

#[gpui::test]
fn a_started_tasks_flow_comes_back_previews_its_ports_ghosts_and_gets_one_picked(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    cx.simulate_click(point(px(20.), px(900.)), Modifiers::none());
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    // As a task started before flows were: its node alone, no flow, until it's drawn again.
    let lead = Item::Lead { task: "b".into() };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.remove(&lead);
                canvas.flows.clear();
            },
            cx,
        )
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).canvas().flow("b").is_some()));
    assert!(items(&ws, cx).contains(&lead));

    let dir = cx.read(|cx| ws.read(cx).task_dir("b")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "repo", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &plex::task_mcp::Scope::Task(dir)).unwrap();
    wait_until(cx, "the plan's ports", |cx| {
        drawn_ports(&ws, cx)
            .first()
            .is_some_and(|(_, _, titles)| titles[0] == "Run plan")
    });
    let waiting = drawn_ports(&ws, cx)[0].1.clone();

    hover_rail(cx, "lead-b");
    let at = center(cx, "canvas-port-b-run-plan");
    cx.simulate_mouse_move(at, None, Modifiers::none());
    cx.run_until_parked();
    let view = view(&ws, cx);
    let (preview, _) = cx.read(|cx| view.read(cx).port_preview().cloned()).unwrap();
    let rect = cx.read(|cx| ws.read(cx).canvas().node(&waiting).unwrap().rect());
    assert_eq!(preview.ghosts.len(), 1);
    assert!(preview.ghosts[0].0 > rect.x + rect.w);

    // Picked: its agent joins its flow.
    click(cx, "canvas-port-b-run-plan");
    wait_until(cx, "its agent started", |cx| {
        cx.read(|cx| {
            (ws.read(cx).tasks().iter())
                .find(|t| t.id == "b")
                .is_some_and(|task| task.agents.len() == 1)
        })
    });
    let flow = cx
        .read(|cx| ws.read(cx).canvas().flow("b").cloned())
        .unwrap();
    assert!(
        flow.items
            .iter()
            .any(|item| matches!(item, Item::Agent { .. }))
    );
}

/// The ids of the canvas' task list's rows (the tasks with a flow).
fn row_ids(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<String> {
    let mut ids: Vec<String> = task_rows(ws, cx).into_iter().map(|(id, _)| id).collect();
    ids.sort();
    ids
}

#[gpui::test]
fn a_task_started_off_the_canvas_gets_its_flow_once_its_node_is_put_there(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // Started (Start) while canvas mode is off: no node, so no flow.
    ws.update_in(cx, |ws, window, cx| ws.open_lead("b", window, cx));
    cx.run_until_parked();
    assert_eq!(saved_task(&ws, "b", cx).unwrap().stage, Stage::Started);
    toggle(cx);
    assert!(cx.read(|cx| ws.read(cx).canvas().flows.is_empty()));

    // Its node opened (a link, the task search…): its flow, its lead's node, its row.
    ws.update_in(cx, |ws, window, cx| ws.show_task("b", None, window, cx));
    cx.run_until_parked();
    let lead = Item::Lead { task: "b".into() };
    assert!(cx.read(|cx| ws.read(cx).canvas().flow("b").is_some()));
    assert!(items(&ws, cx).contains(&lead));
    assert!(cx.debug_bounds("canvas-frame-b").is_some());
    assert_eq!(row_ids(&ws, cx), ["b"]);

    // Put there by hand (the canvas menu's task search): a too, with its agent.
    add_task(&ws, "a", (0., -1000.), cx);
    assert!(
        a_flow(&repo)
            .iter()
            .all(|item| items(&ws, cx).contains(item))
    );
    assert_eq!(row_ids(&ws, cx), ["a", "b"]);
}

#[gpui::test]
fn view_chain_gives_its_started_tasks_flows_and_keeps_them_a_column(cx: &mut TestAppContext) {
    let (tmp, (repo, b)) = (TempDir::new(), chain_repo());
    // a ← b ← c started (run from the workspace Claude, say), none on the canvas.
    let (ws, cx) = open_workspace(cx, &tmp, &chain_state(&repo, &b), &repo);
    toggle(cx);
    ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();

    assert_eq!(row_ids(&ws, cx), ["a", "b", "c"]);
    let on = items(&ws, cx);
    for id in ["a", "b", "c"] {
        assert!(on.contains(&Item::Lead { task: id.into() }), "{id}'s lead");
    }
    assert!(on.contains(&Item::Agent {
        worktree: b.clone()
    }));
    // Still a column, top first, the frames clear of each other.
    let [a, b_at, c] = ["a", "b", "c"].map(|id| position(&ws, &task(id), cx));
    assert!(a.0 == b_at.0 && b_at.0 == c.0 && a.1 < b_at.1 && b_at.1 < c.1);
    let frames = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        ["a", "b", "c"].map(|id| canvas.frame(id).unwrap())
    });
    for pair in frames.windows(2) {
        assert!(pair[0].y + pair[0].h < pair[1].y, "{pair:?}");
    }
    let pair = |dep: &str, id: &str| (dep.to_string(), id.to_string());
    assert_eq!(drawn_chain(&ws, cx), [pair("a", "b"), pair("b", "c")]);
    // All of them in view, frames and all.
    let size = cx.read(|cx| ws.read(cx).canvas_bounds().get().size);
    let camera = camera(&ws, cx);
    for frame in frames {
        let (top, bottom) = (
            camera.to_screen((frame.x, frame.y)),
            camera.to_screen((frame.x + frame.w, frame.y + frame.h)),
        );
        assert!(top.0 >= 0. && top.1 >= 0.);
        assert!(bottom.0 <= f32::from(size.width) && bottom.1 <= f32::from(size.height));
    }
}

#[gpui::test]
fn a_restored_canvas_gives_a_started_tasks_node_its_flow(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    // Saved before its flow was: only a's node.
    let mut state = state(&repo);
    state.canvas_mode = true;
    (state.canvas).add(task("a"), None, Some((0., 0.)), (0., 0.));
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    assert!(cx.read(|cx| ws.read(cx).canvas().flow("a").is_some()));
    assert_items(&ws, &a_flow(&repo), cx);
    assert_eq!(row_ids(&ws, cx), ["a"]);
}

#[gpui::test]
fn a_task_not_started_finished_or_archived_gets_no_flow_when_shown(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = state(&repo);
    // a finished, b to do, c archived (started before).
    state.tasks[0].done = true;
    state.tasks.push(Task {
        id: "c".into(),
        title: "Task C".into(),
        archived: true,
        ..Task::default()
    });
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (0., 600.), cx);
    add_task(&ws, "c", (0., 1200.), cx);
    ws.update_in(cx, |ws, window, cx| ws.show_task("b", None, window, cx));
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).canvas().flows.is_empty()));
    assert_items(&ws, &[task("a"), task("b"), task("c")], cx);
    assert!(row_ids(&ws, cx).is_empty());
}

#[gpui::test]
fn walk_me_through_puts_its_generating_panel_in_the_flow_and_fills_it_there(
    cx: &mut TestAppContext,
) {
    use plex::task_mcp::Scope;
    use plex::walkthrough_view::{Subject, WalkthroughView};
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    // As `claude -p` generating it: marks it started, exits once `go` is there.
    let claude = common::script(
        &tmp.0,
        "claude-stand-in",
        &format!(
            "cat > /dev/null; touch generating\n{}\necho proposed",
            common::wait_for_file("go", 30)
        ),
    );
    ws.update(cx, |ws, _| {
        ws.set_claude_program(claude.to_str().unwrap().into())
    });
    let dir = cx.read(|cx| ws.read(cx).task_dir("a")).unwrap();
    std::fs::create_dir_all(&dir).unwrap();
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);

    // Right away, before anything is proposed: its panel's node, in the task's flow, saying
    // it's generating.
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-walkthrough");
    let walkthrough = panel_node(&ws, PanelType::Walkthrough, cx);
    assert_in_flow(&ws, &walkthrough, &task("a"), cx);
    let Item::Panel { id } = walkthrough.clone() else {
        unreachable!()
    };
    let view = cx.read(|cx| {
        let panel = ws.read(cx).panel(id).unwrap();
        panel.view.clone().downcast::<WalkthroughView>().unwrap()
    });
    assert!(cx.read(|cx| view.read(cx).generating()));
    assert!(cx.debug_bounds("walkthrough-generating").is_some());
    wait_until(cx, "claude started", |_| dir.join("generating").exists());
    let at = position(&ws, &walkthrough, cx);

    // Proposed: the same node shows it, where it was.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_walkthrough", "arguments": {
            "title": "Task A",
            "steps": [{"title": "The flow", "explanation": "What it does."}],
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    // (No lead watches the folder here: it's taken as Claude exits.)
    std::fs::write(dir.join("go"), "").unwrap();
    let subject = Subject::Task("a".into());
    wait_until(cx, "generated", |cx| {
        !cx.read(|cx| ws.read(cx).walkthrough_generating(&subject))
    });
    assert!(cx.read(|cx| !view.read(cx).walkthrough().steps.is_empty()));
    let walkthroughs = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::Walkthrough)
            .count()
    });
    assert_eq!(walkthroughs, 1);
    assert_eq!(position(&ws, &walkthrough, cx), at);
    assert!(!cx.read(|cx| view.read(cx).generating()));
    assert!(cx.read(|cx| view.read(cx).ended().is_none()));
}

/// Focuses node `item`, selecting it, which shows its ×, and clicks it.
fn click_close(ws: &Entity<Workspace>, item: &Item, cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| ws.canvas_focus(item, cx));
    cx.run_until_parked();
    let key = canvas_view::node_key(item);
    click(cx, leak(format!("canvas-node-close-{key}")));
}

#[gpui::test]
fn a_nodes_close_button_hides_a_lead_or_agent_and_removes_a_task_pr_or_repo(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &tracking(&repo, &["feat"]), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    add_tracked(&ws, (0., 2000.), cx);
    let repo_node = add_repo(&ws, &repo, cx);
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    let lead = Item::Lead { task: "a".into() };
    let pr = pr_item(&repo, "feat");
    for item in [&agent, &lead, &pr, &repo_node, &task("a")] {
        assert!(items(&ws, cx).contains(item), "{item:?} on the canvas");
        click_close(&ws, item, cx);
        assert!(!items(&ws, cx).contains(item), "{item:?} taken off");
    }
    // Only taken off the canvas: the task and its PR are still there.
    assert!(saved_task(&ws, "a", cx).is_some());
    assert_eq!(cx.read(|cx| ws.read(cx).tracked_prs().len()), 1);
}

#[gpui::test]
fn a_trail_nodes_close_button_hides_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    ws.update(cx, |ws, cx| ws.canvas_show_agents("a", true, cx));
    cx.run_until_parked();
    set_pr(&ws, &repo.worktree, "OPEN", cx);
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-pr-nodes");
    let agent = Item::Agent {
        worktree: repo.worktree.clone(),
    };
    assert!(trail(&ws, &agent, cx));

    click_close(&ws, &agent, cx);
    assert!(!items(&ws, cx).contains(&agent));
}

#[gpui::test]
fn a_hovered_nodes_close_button_leaves_the_selection_and_the_other_nodes_alone(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (400., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(Some(task("a")), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    cx.run_until_parked();
    let (before, at) = (camera(&ws, cx), position(&ws, &task("a"), cx));

    // Pointed at, not selected: its × shows; a press on it isn't one on the node.
    let on = center(cx, "canvas-node-task-b");
    cx.simulate_mouse_move(on, None, Modifiers::none());
    cx.run_until_parked();
    click(cx, "canvas-node-close-task-b");
    assert_eq!(items(&ws, cx), [task("a")]);
    assert_eq!(selection(&ws, cx), [task("a")]);
    assert_eq!(position(&ws, &task("a"), cx), at);
    assert_eq!(camera(&ws, cx), before);
}

#[gpui::test]
fn closing_the_selected_node_with_its_button_focuses_the_one_before(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &to_do_state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    add_task(&ws, "b", (6000., 4000.), cx);
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("a"), cx));
    ws.update(cx, |ws, cx| ws.canvas_focus(&task("b"), cx));
    cx.run_until_parked();
    assert!(!in_view(&ws, &task("a"), cx));

    // As its menu's "Remove from canvas": task a comes back into view, selected.
    click(cx, "canvas-node-close-task-b");
    assert_eq!(items(&ws, cx), [task("a")]);
    assert_eq!(selected(&ws, cx), Some(task("a")));
    assert!(centered(&ws, &task("a"), cx));
}

/// An agent node at its full level, its work summary `summary`.
fn full_agent_with_summary<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    repo: &Repo,
    summary: &str,
) -> (Entity<Workspace>, Item, &'a mut VisualTestContext) {
    let mut state = state(repo);
    state.tasks[0].agents[0].work_summary = summary.into();
    let (ws, cx) = open_workspace(cx, tmp, &state, repo);
    toggle(cx);
    let agent = add_agent(&ws, repo, cx);
    let full = agent_reaches(&ws, &agent, AgentLevel::Full, cx);
    set_height(&ws, &agent, full, cx);
    assert_eq!(agent_level_of(&ws, &agent, cx), AgentLevel::Full);
    (ws, agent, cx)
}

#[gpui::test]
fn dragging_over_an_agent_nodes_summary_selects_it_and_cmd_c_copies_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, agent, cx) = full_agent_with_summary(cx, &tmp, &repo, "Fixed the parser bug");
    let text = cx.debug_bounds("markdown-text-0-0").unwrap();
    let before = position(&ws, &agent, cx);
    // From its first character to past its end.
    let from = text.origin + point(px(2.), px(4.));
    drag(
        cx,
        from,
        text.bottom_right() + point(px(0.), px(8.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    // The node stayed where it was: the press selected, it didn't drag.
    assert_eq!(position(&ws, &agent, cx), before);
    assert_eq!(
        cx.read(plex::selectable_text::selected_text).as_deref(),
        Some("Fixed the parser bug")
    );
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("Fixed the parser bug".into())
    );

    // A click elsewhere on the canvas drops the selection.
    let name = center(cx, "canvas-agent-wt-agent-name");
    cx.simulate_click(name + point(px(0.), px(-200.)), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.read(plex::selectable_text::selected_text), None);
}

#[gpui::test]
fn double_clicking_an_agent_nodes_summary_selects_a_word(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (_ws, _agent, cx) = full_agent_with_summary(cx, &tmp, &repo, "Fixed the parser bug");
    let at = cx.debug_bounds("markdown-text-0-0").unwrap().origin + point(px(2.), px(4.));
    for click_count in [1, 2] {
        cx.simulate_event(MouseDownEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
            first_mouse: false,
        });
        cx.simulate_event(MouseUpEvent {
            position: at,
            button: MouseButton::Left,
            modifiers: Modifiers::none(),
            click_count,
        });
    }
    cx.run_until_parked();
    assert_eq!(
        cx.read(plex::selectable_text::selected_text).as_deref(),
        Some("Fixed")
    );
}

#[gpui::test]
fn dragging_an_agent_nodes_header_still_moves_it(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, agent, cx) = full_agent_with_summary(cx, &tmp, &repo, "Fixed the parser bug");
    let (x, y) = position(&ws, &agent, cx);
    let from = center(cx, "canvas-agent-wt-agent-name");
    drag(cx, from, from + point(px(60.), px(40.)), Modifiers::none());
    cx.run_until_parked();
    let (nx, ny) = position(&ws, &agent, cx);
    assert!(
        nx > x + 30. && ny > y + 20.,
        "moved to {nx}, {ny} from {x}, {y}"
    );
    assert_eq!(cx.read(plex::selectable_text::selected_text), None);
}

#[gpui::test]
fn copy_text_on_a_task_node_copies_its_title_and_summary(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let mut state = to_do_state(&repo);
    state.tasks[0].summary = "Make it faster".into();
    let (ws, cx) = open_workspace(cx, &tmp, &state, &repo);
    toggle(cx);
    add_task(&ws, "a", (0., 0.), cx);
    node_menu(cx, "task-a");
    click(cx, "canvas-menu-copy-text");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("Task A\n\nMake it faster".into())
    );
}

#[gpui::test]
fn copy_text_on_an_agent_node_copies_its_work_summary(cx: &mut TestAppContext) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (_ws, _agent, cx) = full_agent_with_summary(cx, &tmp, &repo, "Fixed the parser bug");
    node_menu(cx, "agent-wt-agent");
    click(cx, "canvas-menu-copy-text");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("Fixed the parser bug".into())
    );
}

#[gpui::test]
fn a_rail_shows_one_dot_at_rest_its_ends_once_pointed_at_and_opens_after_a_moment(
    cx: &mut TestAppContext,
) {
    let (tmp, repo) = (TempDir::new(), repo());
    let (ws, cx) = open_workspace(cx, &tmp, &state(&repo), &repo);
    toggle(cx);
    add_task(&ws, "b", (0., 0.), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_select(None, cx);
        let clear = Camera {
            x: 400.,
            y: 300.,
            zoom: 1.,
        };
        ws.update_canvas(|canvas| canvas.camera = clear, cx)
    });
    let away = |cx: &mut VisualTestContext| {
        cx.simulate_mouse_move(point(px(5.), px(5.)), None, Modifiers::none());
        cx.run_until_parked();
    };
    away(cx);
    let view = view(&ws, cx);
    let dots_out = |cx: &VisualTestContext| cx.read(|cx| view.read(cx).rail_dots_out(&task("b")));
    // At rest: one dot.
    assert!(!dots_out(cx));
    assert!(cx.debug_bounds("canvas-rail-task-b-dot-0").is_some());
    // The node pointed at: its dots come out, the first 3 and the last 2 of its many, a gap
    // before those.
    let node = center(cx, "canvas-node-task-b");
    cx.simulate_mouse_move(node, None, Modifiers::none());
    settle(cx);
    assert!(dots_out(cx));
    let y = |cx: &mut VisualTestContext, k: usize| {
        cx.debug_bounds(format!("canvas-rail-task-b-dot-{k}").leak())
            .unwrap()
            .top()
    };
    let (d1, d2, d3) = (
        y(cx, 1) - y(cx, 0),
        y(cx, 3) - y(cx, 2),
        y(cx, 4) - y(cx, 3),
    );
    assert_eq!(d1, px(12.));
    assert_eq!(d2, px(18.));
    assert_eq!(d3, px(12.));
    // Passing over the rail on the way: its bubbles stay in.
    let rail = center(cx, "canvas-rail-task-b");
    cx.simulate_mouse_move(rail, None, Modifiers::none());
    cx.run_until_parked();
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_OPEN_DELAY / 2);
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);
    away(cx);
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_OPEN_DELAY);
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);
    // Staying on it: out after the delay.
    cx.simulate_mouse_move(rail, None, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("b"), cx), 0);
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_OPEN_DELAY + Duration::from_millis(10));
    cx.run_until_parked();
    assert_eq!(rail_level(&ws, &task("b"), cx), 1);
    // Away from it all: back to one dot.
    away(cx);
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_LINGER + Duration::from_millis(10));
    settle(cx);
    assert!(!dots_out(cx));
}
