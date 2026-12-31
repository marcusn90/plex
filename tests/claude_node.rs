//! A Claude panel's node on the canvas: its states from its hooks and transcript, its earlier
//! turns as a deck and bubbles, its prompt box, and its size never changing on its own. A
//! stand-in Claude (`cat`) in its terminal, fake hook events and a fake transcript.
mod common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use common::{TempDir, click, node_menu, wait_until};
use gpui::{
    AppContext, Bounds, Entity, Modifiers, MouseButton, Pixels, TestAppContext, VisualTestContext,
    point, px,
};
use plex::Workspace;
use plex::agent_hook::Status;
use plex::canvas::{self, Camera, Item, Rect};
use plex::canvas_view::{CLAUDE_COLLAPSE, CanvasView, ClaudeOverlays};
use plex::layout::PanelId;
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{Stage, Task};
use plex::workspace::ToggleCanvasMode;

/// A Claude panel on the canvas: its id, its transcript, and what reports a hook event for it
/// (its name and the rest of its fields) as its hooks would, naming the transcript.
struct Claude {
    id: PanelId,
    transcript: PathBuf,
    events: PathBuf,
    session: uuid::Uuid,
}

impl Claude {
    fn hook(&self, event: &str) {
        let input = format!(
            r#"{{"session_id":"{}","transcript_path":"{}","hook_event_name":{event}}}"#,
            self.session,
            self.transcript.display()
        );
        plex::agent_hook::handle(&input, &self.events).unwrap();
    }

    fn item(&self) -> Item {
        Item::Panel { id: self.id }
    }

    fn key(&self) -> String {
        format!("panel-{}", self.id)
    }

    fn sel(&self, part: &str) -> &'static str {
        leak(format!("canvas-claude-{}-{part}", self.id))
    }
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

/// Appends transcript lines `lines` (JSON values) to `file`.
fn say(file: &Path, lines: &[serde_json::Value]) {
    use std::io::Write;
    let mut out = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .unwrap();
    for line in lines {
        writeln!(out, "{line}").unwrap();
    }
}

fn prompt(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "user", "message": {"role": "user", "content": text}})
}

fn answer(text: &str) -> serde_json::Value {
    serde_json::json!({"type": "assistant",
        "message": {"role": "assistant", "content": [{"type": "text", "text": text}]}})
}

fn read_file(id: &str) -> serde_json::Value {
    serde_json::json!({"type": "assistant", "cwd": "/repo", "message": {"role": "assistant",
        "content": [{"type": "tool_use", "id": id, "name": "Read",
            "input": {"file_path": "/repo/src/a.rs"}}]}})
}

/// A workspace in canvas mode with a to-do task "b" (for a neighbour node) and a Claude panel
/// running `cat` (its terminal echoes what it gets) on the canvas at world (100, 300), the
/// camera at 100%.
fn open(cx: &mut TestAppContext) -> (TempDir, Entity<Workspace>, &mut VisualTestContext, Claude) {
    open_running(cx, |_| "cat".into())
}

/// `open`, its stand-in Claude running the command `command` gives for the temp folder.
fn open_running(
    cx: &mut TestAppContext,
    command: impl FnOnce(&Path) -> String,
) -> (TempDir, Entity<Workspace>, &mut VisualTestContext, Claude) {
    let tmp = TempDir::new();
    let command = command(&tmp.0);
    if !cx.read(|cx| cx.has_global::<plex::theme::Theme>()) {
        cx.update(plex::init);
    }
    let mut tasks = vec![Task {
        id: "b".into(),
        title: "Task B".into(),
        stage: Stage::Todo,
        ..Task::default()
    }];
    // A started task with an agent in a worktree of its own (a plain folder will do).
    tasks.push(Task {
        id: "t-1".into(),
        title: "Dark mode".into(),
        stage: Stage::Started,
        agents: vec![plex::task::TaskAgent {
            name: "a-dev-agent-with-a-very-long-name-that-cannot-fit-in-the-header".into(),
            repo: tmp.0.join("repo"),
            branch: "t-1/ui".into(),
            worktree: tmp.0.join("wt-ui"),
            ..plex::task::TaskAgent::default()
        }],
        ..Task::default()
    });
    std::fs::create_dir_all(tmp.0.join("wt-ui")).unwrap();
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    let dir = tmp.0.clone();
    let (ws, cx) = cx.add_window_view(move |window, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_workspaces_dir(dir.join("workspaces"));
        workspace.set_agents_dir(dir.join("agents"));
        workspace.set_claude_projects(dir.join("projects"), cx);
        workspace.set_claude_program("/bin/false".into());
        workspace.restore_panels(&state, window, cx);
        workspace
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    cx.dispatch_action(ToggleCanvasMode);
    cx.run_until_parked();
    let session = uuid::Uuid::new_v4();
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let id = ws.update_in(cx, |ws, window, cx| {
        let id = ws
            .open_agent("Claude", &command, tmp.0.clone(), window, cx)
            .unwrap();
        ws.add_agent(id, session, window, cx);
        id
    });
    cx.run_until_parked();
    wait_until(cx, "the status folder", |_| {
        events.parent().unwrap().is_dir()
    });
    let claude = Claude {
        id,
        transcript: tmp.0.join("session.jsonl"),
        events,
        session,
    };
    let item = claude.item();
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.camera = Camera::default();
                canvas.move_to(&item, 100., 300.);
            },
            cx,
        )
    });
    cx.run_until_parked();
    (tmp, ws, cx, claude)
}

fn view(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<CanvasView> {
    cx.read(|cx| ws.read(cx).canvas_view_made().unwrap().clone())
}

fn rect(ws: &Entity<Workspace>, item: &Item, cx: &VisualTestContext) -> Rect {
    cx.read(|cx| ws.read(cx).canvas().node(item).unwrap().rect())
}

fn bounds(cx: &mut VisualTestContext, selector: &'static str) -> Bounds<Pixels> {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not drawn"))
}

fn fanned(
    ws: &Entity<Workspace>,
    claude: &Claude,
    cx: &VisualTestContext,
) -> (bool, Option<usize>) {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).claude_fanned(claude.id))
}

fn status(ws: &Entity<Workspace>, claude: &Claude, cx: &VisualTestContext) -> Option<Status> {
    cx.read(|cx| ws.read(cx).canvas_claude(claude.id).unwrap().live.status)
}

fn turns(
    ws: &Entity<Workspace>,
    claude: &Claude,
    cx: &VisualTestContext,
) -> Vec<plex::transcript::Turn> {
    cx.read(|cx| (*ws.read(cx).canvas_claude(claude.id).unwrap().turns).clone())
}

fn terminal_text(ws: &Entity<Workspace>, id: PanelId, cx: &VisualTestContext) -> String {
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

/// Three turns answered: the latest in the node, two earlier ones behind it.
fn three_turns(ws: &Entity<Workspace>, claude: &Claude, cx: &mut VisualTestContext) {
    say(
        &claude.transcript,
        &[
            prompt("First question"),
            answer("First answer. More."),
            prompt("Second question"),
            answer("Second answer, longer than the first one. More."),
            prompt("Third question"),
            answer("Third answer."),
        ],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the turns read", |cx| turns(ws, claude, cx).len() == 3);
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) {
    let at = bounds(cx, selector).center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
    settle(cx);
}

/// The pointer onto the strip of `claude`'s front deck card peeking over its node.
fn hover_deck(cx: &mut VisualTestContext, claude: &Claude) {
    let card = bounds(cx, claude.sel("deck-0"));
    let at = point(card.center().x, card.top() + px(3.));
    cx.simulate_mouse_move(at, None, Modifiers::none());
    settle(cx);
}

/// Lets the overlays' moves (real time) end, drawn again at their end.
fn settle(cx: &mut VisualTestContext) {
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(360));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
}

fn overlays(ws: &Entity<Workspace>, claude: &Claude, cx: &VisualTestContext) -> ClaudeOverlays {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).claude_overlays(claude.id))
}

fn away(cx: &mut VisualTestContext) {
    cx.simulate_mouse_move(point(px(1200.), px(900.)), None, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_claude_panel_shows_as_a_claude_node_at_its_own_size(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    assert!(cx.read(|cx| ws.read(cx).is_claude_node(claude.id)));
    let node = rect(&ws, &claude.item(), cx);
    assert_eq!((node.w, node.h), canvas::CLAUDE_DEFAULT);
    bounds(cx, claude.sel("status"));
    // Nothing asked yet.
    bounds(cx, claude.sel("body"));
    assert!(
        cx.debug_bounds(leak(format!("canvas-panel-header-{}", claude.id)))
            .is_none()
    );
}

#[gpui::test]
fn a_claude_node_shows_its_work_its_question_and_its_answer(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    // Working: its prompt and the steps of its turn.
    say(
        &claude.transcript,
        &[prompt("Fix the bug"), read_file("t1")],
    );
    claude.hook(r#""UserPromptSubmit""#);
    claude.hook(r#""PreToolUse","tool_name":"Read","tool_input":{"file_path":"/repo/src/a.rs"}"#);
    wait_until(cx, "working on its turn", |cx| {
        status(&ws, &claude, cx) == Some(Status::Working)
            && turns(&ws, &claude, cx)
                .first()
                .is_some_and(|t| t.steps.len() == 1)
    });
    let turn = &turns(&ws, &claude, cx)[0];
    assert_eq!(turn.prompt, "Fix the bug");
    assert_eq!(turn.answer, None);
    bounds(cx, claude.sel("prompt"));
    bounds(cx, claude.sel("work"));

    // Needs you: its question answered in place, typed into its terminal.
    claude.hook(
        r#""PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which fix?","header":"Fix","multiSelect":false,"options":[{"label":"Small",
        "description":"A line"},{"label":"Big","description":"A rewrite"}]}]}"#,
    );
    claude.hook(r#""PermissionRequest""#);
    wait_until(cx, "the question", |cx| {
        status(&ws, &claude, cx) == Some(Status::NeedsPermission)
    });
    bounds(cx, claude.sel("needs-you"));
    click(cx, claude.sel("option-1"));
    wait_until(cx, "the answer typed", |cx| {
        terminal_text(&ws, claude.id, cx).contains('2')
    });

    // Answered: its answer as Markdown in the node.
    say(
        &claude.transcript,
        &[
            serde_json::json!({"type": "user", "message": {"content":
                [{"type": "tool_result", "tool_use_id": "t1", "content": "ok"}]}}),
            answer("Fixed the bug in `a.rs`. Tests pass."),
        ],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the answer read", |cx| {
        status(&ws, &claude, cx) == Some(Status::Done)
            && turns(&ws, &claude, cx)[0].answer.is_some()
    });
    cx.run_until_parked();
    let node = bounds(cx, leak(format!("canvas-node-{}", claude.key())));
    let block = bounds(cx, "markdown-block-0");
    assert!(node.contains(&block.origin), "{block:?} in {node:?}");

    // Compact: its status and the first line of its answer.
    let item = claude.item();
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                let from = canvas.node(&item).unwrap().rect();
                let down = (0., canvas::CLAUDE_MIN.1 - from.h);
                canvas.resize(&item, from, canvas::Sides { x: 0, y: 1 }, down)
            },
            cx,
        )
    });
    cx.run_until_parked();
    let line = bounds(cx, claude.sel("line"));
    assert!(line.bottom() <= bounds(cx, leak(format!("canvas-node-{}", claude.key()))).bottom());
}

#[gpui::test]
fn its_earlier_turns_are_a_deck_that_fans_out_into_bubbles_on_hover(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    cx.run_until_parked();
    let node_key = leak(format!("canvas-node-{}", claude.key()));
    let node = bounds(cx, node_key);
    // At rest: two cards peeking out above it, each narrower.
    let (front, back) = (
        bounds(cx, claude.sel("deck-0")),
        bounds(cx, claude.sel("deck-1")),
    );
    assert!(front.top() < node.top() && back.top() < front.top());
    assert!(back.size.width < front.size.width);
    assert_eq!(fanned(&ws, &claude, cx), (false, None));
    assert!(
        cx.debug_bounds(claude.sel("deck-2")).is_none(),
        "two at rest"
    );

    // On the node: the deck peeks out a little more and the prompt box shows, no bubbles.
    hover(cx, node_key);
    let on_node = overlays(&ws, &claude, cx);
    assert!(
        on_node.peek && on_node.prompt_box && !on_node.fanned,
        "{on_node:?}"
    );
    let peeking = bounds(cx, claude.sel("deck-0"));
    assert!(peeking.top() < front.top(), "{peeking:?} over {front:?}");
    let prompt_box = bounds(cx, claude.sel("box"));
    assert!(prompt_box.top() >= node.bottom());
    assert_eq!(prompt_box.size.width, node.size.width);

    // On the deck: a bubble per earlier turn above it, newest nearest.
    hover_deck(cx, &claude);
    assert_eq!(fanned(&ws, &claude, cx), (true, None));
    let (second, first) = (
        bounds(cx, claude.sel("bubble-2")),
        bounds(cx, claude.sel("bubble-1")),
    );
    assert!(second.bottom() <= node.top());
    assert!(first.bottom() <= second.top());

    // Over to a bubble, past the collapse delay: still out.
    hover(cx, claude.sel("bubble-1"));
    cx.executor().advance_clock(CLAUDE_COLLAPSE * 2);
    cx.run_until_parked();
    assert_eq!(fanned(&ws, &claude, cx), (true, None));

    // Back on the node: still out before the delay, back in after it, the prompt box staying.
    hover(cx, node_key);
    assert!(fanned(&ws, &claude, cx).0, "not before the delay");
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(fanned(&ws, &claude, cx), (false, None));
    assert!(overlays(&ws, &claude, cx).prompt_box);
    settle(cx);

    // Onto the deck again and up to a bubble: out again, staying.
    hover_deck(cx, &claude);
    hover(cx, claude.sel("bubble-1"));
    cx.executor().advance_clock(CLAUDE_COLLAPSE * 2);
    cx.run_until_parked();
    assert_eq!(fanned(&ws, &claude, cx), (true, None));

    // Off them all: back once the delay passed, the prompt box gone too.
    away(cx);
    assert!(fanned(&ws, &claude, cx).0, "not before the delay");
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(overlays(&ws, &claude, cx), ClaudeOverlays::default());
}

#[gpui::test]
fn many_earlier_turns_show_four_bubbles_and_a_link_to_the_others(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    let lines: Vec<serde_json::Value> = (1..=8)
        .flat_map(|n| {
            [
                prompt(&format!("Question {n}")),
                answer(&format!("Answer {n}.")),
            ]
        })
        .collect();
    say(&claude.transcript, &lines);
    claude.hook(r#""Stop""#);
    wait_until(cx, "the turns read", |cx| {
        turns(&ws, &claude, cx).len() == 8
    });
    cx.run_until_parked();
    // Two cards at rest; on the node a third slides out above them, never more.
    let second = bounds(cx, claude.sel("deck-1"));
    assert!(cx.debug_bounds(claude.sel("deck-2")).is_none());
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    assert!(bounds(cx, claude.sel("deck-2")).top() < second.top());
    assert!(cx.debug_bounds(claude.sel("deck-3")).is_none());

    // Fanned out: the 4 newest earlier turns (7, 6, 5, 4), then "Show 3 earlier".
    hover_deck(cx, &claude);
    for n in [7, 6, 5, 4] {
        bounds(cx, claude.sel(&format!("bubble-{n}")));
    }
    assert!(cx.debug_bounds(claude.sel("bubble-3")).is_none());
    let link = bounds(cx, claude.sel("more-bubbles"));
    assert!(link.bottom() <= bounds(cx, claude.sel("bubble-4")).top());

    // All of them, the stack scrolling: no taller than 6 bubbles, the newest showing.
    click(cx, claude.sel("more-bubbles"));
    settle(cx);
    assert!(overlays(&ws, &claude, cx).all);
    bounds(cx, claude.sel("bubble-1"));
    let stack = bounds(cx, claude.sel("bubbles"));
    let node = bounds(cx, leak(format!("canvas-node-{}", claude.key())));
    assert!(f32::from(stack.size.height) <= canvas::CLAUDE_BUBBLES_MAX_H + 0.5);
    assert!(stack.bottom() <= node.top() + px(0.5));
    let newest = bounds(cx, claude.sel("bubble-7"));
    assert!(newest.bottom() <= stack.bottom() + px(0.5) && newest.top() >= stack.top());

    // "Show less": 4 again.
    click(cx, claude.sel("fewer-bubbles"));
    assert!(!overlays(&ws, &claude, cx).all);

    // Collapsing resets it to 4.
    click(cx, claude.sel("more-bubbles"));
    assert!(overlays(&ws, &claude, cx).all);
    away(cx);
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert_eq!(overlays(&ws, &claude, cx), ClaudeOverlays::default());
}

#[gpui::test]
fn a_bubble_opens_on_click_and_closes_on_click_or_esc(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    let node_key = leak(format!("canvas-node-{}", claude.key()));
    hover_deck(cx, &claude);
    let first_before = bounds(cx, claude.sel("bubble-1"));

    // The newest earlier turn's: as wide as the node, its whole prompt and answer; the one
    // above it moved up.
    click(cx, claude.sel("bubble-2"));
    settle(cx);
    assert_eq!(fanned(&ws, &claude, cx), (true, Some(1)));
    let open = bounds(cx, claude.sel("bubble-2"));
    let node = bounds(cx, node_key);
    assert_eq!(open.size.width, node.size.width);
    assert_eq!(f32::from(open.size.height), canvas::CLAUDE_BUBBLE_OPEN_H);
    bounds(cx, claude.sel("bubble-2-body"));
    assert!(bounds(cx, claude.sel("bubble-1")).top() < first_before.top());
    // Whole, not scrolled under the node: the stack grows to show it.
    let stack = bounds(cx, claude.sel("bubbles"));
    assert!(open.top() >= stack.top() - px(0.5) && open.bottom() <= stack.bottom() + px(0.5));
    assert!(stack.bottom() <= node.top() + px(0.5));

    // It keeps them out with the pointer gone.
    cx.simulate_mouse_move(point(px(1200.), px(900.)), None, Modifiers::none());
    cx.executor().advance_clock(CLAUDE_COLLAPSE * 2);
    cx.run_until_parked();
    assert_eq!(fanned(&ws, &claude, cx), (true, Some(1)));

    // Clicked again (its head): closed.
    click(cx, claude.sel("bubble-2-head"));
    assert_eq!(fanned(&ws, &claude, cx).1, None);

    // Esc closes it too.
    click(cx, claude.sel("bubble-1"));
    assert_eq!(fanned(&ws, &claude, cx).1, Some(0));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert_eq!(fanned(&ws, &claude, cx).1, None);
}

#[gpui::test]
fn sending_reaches_its_terminal_and_nothing_resizes_or_moves(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    let task = Item::Task { id: "b".into() };
    let at = rect(&ws, &claude.item(), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_add_task("b", Some((at.x + at.w + 40., at.y)), cx)
    });
    cx.run_until_parked();
    let (node_before, task_before) = (rect(&ws, &claude.item(), cx), rect(&ws, &task, cx));
    let unchanged = |cx: &VisualTestContext, when: &str| {
        assert_eq!(rect(&ws, &claude.item(), cx), node_before, "{when}");
        assert_eq!(rect(&ws, &task, cx), task_before, "{when}");
    };

    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    click(cx, claude.sel("input"));
    cx.simulate_input("hello there");
    cx.simulate_keystrokes("enter");
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_until(cx, "the prompt typed in its terminal", |cx| {
        terminal_text(&ws, claude.id, cx).contains("hello there")
    });
    unchanged(cx, "after sending");

    // Working on it, then a new answer: the same size and place.
    say(&claude.transcript, &[prompt("hello there")]);
    claude.hook(r#""UserPromptSubmit""#);
    wait_until(cx, "working", |cx| {
        status(&ws, &claude, cx) == Some(Status::Working)
    });
    unchanged(cx, "while working");
    let long = "A long answer line. ".repeat(200);
    say(&claude.transcript, &[answer(&long)]);
    claude.hook(r#""Stop""#);
    wait_until(cx, "the new answer", |cx| {
        turns(&ws, &claude, cx)
            .last()
            .is_some_and(|t| t.answer.is_some())
    });
    cx.run_until_parked();
    unchanged(cx, "after a new answer");
}

fn prompt_in_box(
    ws: &Entity<Workspace>,
    claude: &Claude,
    cx: &VisualTestContext,
) -> Option<String> {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).claude_prompt(claude.id, cx))
}

fn confirming_clear(ws: &Entity<Workspace>, claude: &Claude, cx: &VisualTestContext) -> bool {
    let view = view(ws, cx);
    cx.read(|cx| view.read(cx).claude_confirming_clear(claude.id))
}

/// Types `text` into `claude`'s box and presses Enter.
fn type_in_box(cx: &mut VisualTestContext, claude: &Claude, text: &str) {
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    click(cx, claude.sel("input"));
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
}

#[gpui::test]
fn a_command_without_a_picker_is_sent_from_the_box(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    type_in_box(cx, &claude, "/compact keep the notes");
    wait_until(cx, "the command typed in its terminal", |cx| {
        terminal_text(&ws, claude.id, cx).contains("/compact keep the notes")
    });
    assert_eq!(prompt_in_box(&ws, &claude, cx), Some(String::new()));
    assert!(cx.debug_bounds(claude.sel("slash")).is_none());
}

#[gpui::test]
fn an_interactive_command_isnt_sent_and_open_in_panel_shows_its_terminal(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    type_in_box(cx, &claude, "/model");
    assert!(!terminal_text(&ws, claude.id, cx).contains("/model"));
    bounds(cx, claude.sel("slash"));

    // Its "Open in panel": the real terminal panel, and back.
    click(cx, claude.sel("slash-open"));
    assert!(!cx.read(|cx| ws.read(cx).is_claude_node(claude.id)));
    bounds(cx, leak(format!("canvas-panel-header-{}", claude.id)));
    click(cx, leak(format!("canvas-panel-claude-node-{}", claude.id)));
    assert!(cx.read(|cx| ws.read(cx).is_claude_node(claude.id)));

    // As its menu's.
    node_menu(cx, &claude.key());
    click(cx, "canvas-menu-open-panel");
    assert!(!cx.read(|cx| ws.read(cx).is_claude_node(claude.id)));
    node_menu(cx, &claude.key());
    click(cx, "canvas-menu-claude-node");
    assert!(cx.read(|cx| ws.read(cx).is_claude_node(claude.id)));
}

/// Another stand-in Claude (`cat`) in `dir` on the canvas at world (`x`, 300).
fn another(ws: &Entity<Workspace>, dir: PathBuf, x: f32, cx: &mut VisualTestContext) -> PanelId {
    std::fs::create_dir_all(&dir).unwrap();
    let id = ws.update_in(cx, |ws, window, cx| {
        let id = ws.open_agent("Claude", "cat", dir, window, cx).unwrap();
        ws.add_agent(id, uuid::Uuid::new_v4(), window, cx);
        id
    });
    cx.run_until_parked();
    let item = Item::Panel { id };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.move_to(&item, x, 300.), cx)
    });
    cx.run_until_parked();
    id
}

#[gpui::test]
fn its_prompt_box_stays_while_the_pointer_is_on_it(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    assert!(overlays(&ws, &claude, cx).prompt_box);
    // Drawn where it is (it grows with its lines), the pointer still on the node.
    settle(cx);
    // Down onto the box, not focusing it: past the delay it stays.
    hover(cx, claude.sel("box"));
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert!(overlays(&ws, &claude, cx).prompt_box);
    // Off it: gone after the delay.
    away(cx);
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert!(!overlays(&ws, &claude, cx).prompt_box);
}

#[gpui::test]
fn a_node_over_it_keeps_the_pointer_off_it(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    // Another Claude node on top of its lower right part.
    let under = rect(&ws, &claude.item(), cx);
    let other = another(&ws, tmp.0.join("other"), 0., cx);
    let other_item = Item::Panel { id: other };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| canvas.move_to(&other_item, under.x + 200., under.y + 120.),
            cx,
        )
    });
    cx.run_until_parked();
    let node = bounds(cx, leak(format!("canvas-node-{}", claude.key())));
    let over = bounds(cx, leak(format!("canvas-node-panel-{other}")));
    assert!(
        over.top() < node.bottom() && over.left() < node.right(),
        "{over:?} {node:?}"
    );

    // On the node over it: only that one's prompt box shows.
    let at = point(
        (over.left() + node.right()) / 2.,
        (over.top() + node.bottom()) / 2.,
    );
    cx.simulate_mouse_move(at, None, Modifiers::none());
    settle(cx);
    assert_eq!(overlays(&ws, &claude, cx), ClaudeOverlays::default());
    let view = view(&ws, cx);
    assert!(cx.read(|cx| view.read(cx).claude_overlays(other).prompt_box));

    // On its own part: it peeks again.
    cx.simulate_mouse_move(
        node.origin + point(px(20.), px(40.)),
        None,
        Modifiers::none(),
    );
    settle(cx);
    let on = overlays(&ws, &claude, cx);
    assert!(on.peek && on.prompt_box, "{on:?}");
}

#[gpui::test]
fn its_header_names_which_claude_it_is(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    let role = |id: PanelId, cx: &VisualTestContext| {
        cx.read(|cx| ws.read(cx).canvas_claude(id).unwrap().role.label())
    };
    // One in some folder: Claude and where.
    assert!(
        role(claude.id, cx).0.starts_with("Claude · "),
        "{:?}",
        role(claude.id, cx)
    );
    let (workspace_dir, lead_dir) = cx.read(|cx| {
        let ws = ws.read(cx);
        (ws.claude_dir().unwrap(), ws.task_dir("t-1").unwrap())
    });
    let workspace = another(&ws, workspace_dir, 600., cx);
    let lead = another(&ws, lead_dir, 1100., cx);
    let dev = another(&ws, tmp.0.join("wt-ui"), 1600., cx);
    assert_eq!(role(workspace, cx).0, "Workspace agent");
    let (label, _, tooltip) = role(lead, cx);
    assert_eq!(
        (label.as_str(), tooltip.as_str()),
        ("Lead · t-1", "t-1 · Dark mode")
    );
    let (label, place, _) = role(dev, cx);
    assert!(label.starts_with("Dev · a-dev-agent"), "{label}");
    assert!(place.is_some_and(|place| place.contains("ui") && !place.contains("t-1/")));

    // Drawn in the header, a long one cut short on its line, its status still in the node.
    ws.update(cx, |ws, cx| {
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx)
    });
    cx.run_until_parked();
    for id in [workspace, lead, dev] {
        let role = bounds(cx, leak(format!("canvas-claude-{id}-role")));
        let status = bounds(cx, leak(format!("canvas-claude-{id}-status")));
        let node = bounds(cx, leak(format!("canvas-node-panel-{id}")));
        assert!(f32::from(role.size.height) < 24., "{id}: {role:?}");
        assert!(
            role.right() <= status.left() + px(0.5),
            "{id}: {role:?} {status:?}"
        );
        assert!(status.right() <= node.right(), "{id}: {status:?} {node:?}");
    }
}

#[gpui::test]
fn a_multi_line_prompt_is_sent_as_one_paste_and_its_box_grows_under_the_node(
    cx: &mut TestAppContext,
) {
    // A Claude-like app: asks for bracketed paste, then records every byte it gets.
    let (tmp, ws, cx, claude) = open_running(cx, |dir| {
        let body = "printf '\\033[?2004h'\nstty raw -echo\nexec cat > typed";
        common::script(dir, "fake-claude", body)
            .display()
            .to_string()
    });
    let typed = tmp.0.join("typed");
    let terminal = cx.read(|cx| {
        let view = ws.read(cx).panel(claude.id).unwrap().view.clone();
        let view = view
            .downcast::<plex::terminal_view::TerminalView>()
            .unwrap();
        view.read(cx).terminal().clone()
    });
    wait_until(cx, "bracketed paste asked for", |cx| {
        cx.read(|cx| {
            let mode = *terminal.read(cx).term.lock().mode();
            mode.contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE)
        }) && typed.exists()
    });
    let task = Item::Task { id: "b".into() };
    let at = rect(&ws, &claude.item(), cx);
    ws.update(cx, |ws, cx| {
        ws.canvas_add_task("b", Some((at.x + at.w + 40., at.y)), cx)
    });
    cx.run_until_parked();
    let (node_before, task_before) = (rect(&ws, &claude.item(), cx), rect(&ws, &task, cx));

    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    click(cx, claude.sel("input"));
    let one_line = bounds(cx, claude.sel("box"));
    cx.simulate_input("first line");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("second line");
    cx.run_until_parked();
    // A new line, nothing sent.
    let canvas = view(&ws, cx);
    let input = cx.read(|cx| canvas.read(cx).claude_prompt(claude.id, cx).unwrap());
    assert_eq!(input, "first line\nsecond line");
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert_eq!(std::fs::read_to_string(&typed).unwrap(), "");
    let two_lines = bounds(cx, claude.sel("box"));
    assert!(two_lines.size.height > one_line.size.height);
    assert_eq!(two_lines.top(), one_line.top(), "grows downward");
    let send = bounds(cx, claude.sel("send"));
    assert!(
        send.bottom() > two_lines.bottom() - px(14.),
        "Send at the bottom"
    );

    // Many lines: it stops growing at 6 and scrolls; the node and its neighbour stay put.
    for n in 3..=10 {
        cx.simulate_keystrokes("shift-enter");
        cx.simulate_input(&format!("line {n}"));
    }
    cx.run_until_parked();
    let many = bounds(cx, claude.sel("box"));
    assert!(many.size.height > two_lines.size.height);
    let line = f32::from(two_lines.size.height - one_line.size.height);
    assert!(
        f32::from(many.size.height) <= f32::from(one_line.size.height) + 5.5 * line,
        "{many:?}, a line {line}"
    );
    assert_eq!(rect(&ws, &claude.item(), cx), node_before);
    assert_eq!(rect(&ws, &task, cx), task_before);

    // Enter: one bracketed paste with its newlines, then Enter.
    cx.simulate_keystrokes("enter");
    cx.executor().advance_clock(Duration::from_millis(400));
    let lines: Vec<String> = std::iter::once("first line".to_string())
        .chain(std::iter::once("second line".to_string()))
        .chain((3..=10).map(|n| format!("line {n}")))
        .collect();
    let expected = format!("\x1b[200~{}\x1b[201~\r", lines.join("\n"));
    wait_until(cx, "the prompt typed", |_| {
        std::fs::read_to_string(&typed).is_ok_and(|got| got == expected)
    });
    assert_eq!(rect(&ws, &claude.item(), cx), node_before);
    assert_eq!(rect(&ws, &task, cx), task_before);
}

#[gpui::test]
fn long_text_wraps_in_the_prompt_box(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    click(cx, claude.sel("input"));
    let empty = bounds(cx, claude.sel("box"));
    cx.simulate_input(&"a long pasted line of words ".repeat(12));
    cx.run_until_parked();
    let wrapped = bounds(cx, claude.sel("box"));
    assert!(wrapped.size.height > empty.size.height, "{wrapped:?}");
    assert_eq!(wrapped.size.width, empty.size.width);
    let input = bounds(cx, claude.sel("input"));
    assert!(input.right() <= wrapped.right());
    let node = rect(&ws, &claude.item(), cx);
    assert_eq!((node.w, node.h), canvas::CLAUDE_DEFAULT);
}

#[gpui::test]
fn clear_asks_first_then_both_buttons_send_their_command(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    let confirming = |cx: &VisualTestContext| confirming_clear(&ws, &claude, cx);

    // Clear: its confirm, Cancel sends nothing; Clear sends `/clear`.
    click(cx, claude.sel("clear"));
    assert!(confirming(cx));
    bounds(cx, claude.sel("clear-confirm"));
    click(cx, claude.sel("clear-no"));
    assert!(!confirming(cx));
    click(cx, claude.sel("clear"));
    click(cx, claude.sel("clear-yes"));
    assert!(!confirming(cx));
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_until(cx, "/clear typed in its terminal", |cx| {
        terminal_text(&ws, claude.id, cx).contains("/clear")
    });

    click(cx, claude.sel("compact"));
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_until(cx, "/compact typed in its terminal", |cx| {
        terminal_text(&ws, claude.id, cx).contains("/compact")
    });

    // As its menu's rows: Clear context… asks first too.
    node_menu(cx, &claude.key());
    click(cx, "canvas-menu-clear-context");
    assert!(confirming(cx));
}

#[gpui::test]
fn clear_and_compact_are_off_while_claude_works(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    say(&claude.transcript, &[prompt("Go")]);
    claude.hook(r#""UserPromptSubmit""#);
    wait_until(cx, "working", |cx| {
        status(&ws, &claude, cx) == Some(Status::Working)
    });
    click(cx, claude.sel("clear"));
    click(cx, claude.sel("compact"));
    cx.executor().advance_clock(Duration::from_millis(400));
    cx.run_until_parked();
    assert!(!confirming_clear(&ws, &claude, cx));
    assert!(!terminal_text(&ws, claude.id, cx).contains("/compact"));
    node_menu(cx, &claude.key());
    assert!(cx.debug_bounds("canvas-menu-compact-context").is_none());
}

#[gpui::test]
fn after_clear_the_node_shows_the_new_sessions_turns(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    three_turns(&ws, &claude, cx);
    // `/clear`: Claude Code starts another session with its own transcript, not written yet.
    let next = tmp.0.join("next.jsonl");
    let start = |event: &str| {
        let input = format!(
            r#"{{"session_id":"{}","transcript_path":"{}","hook_event_name":{event}}}"#,
            uuid::Uuid::new_v4(),
            next.display()
        );
        plex::agent_hook::handle(&input, &claude.events).unwrap();
    };
    start(r#""SessionStart","source":"clear""#);
    wait_until(cx, "the old turns gone", |cx| {
        turns(&ws, &claude, cx).is_empty()
    });
    say(&next, &[prompt("Fresh start"), answer("Hi again.")]);
    start(r#""Stop""#);
    wait_until(cx, "the new session's turn", |cx| {
        let turns = turns(&ws, &claude, cx);
        turns.len() == 1 && turns[0].prompt == "Fresh start"
    });
}

#[gpui::test]
fn claude_codes_suggestion_shows_in_the_box_and_tab_fills_it_in(cx: &mut TestAppContext) {
    // A Claude-like app: its input row with a dim suggestion, the cursor on it.
    let (_tmp, ws, cx, claude) = open_running(cx, |dir| {
        let body = "printf '\\342\\235\\257 \\033[2mRun the tests\\033[22m'\nexec cat";
        common::script(dir, "fake-claude", body)
            .display()
            .to_string()
    });
    wait_until(cx, "the suggestion drawn", |cx| {
        terminal_text(&ws, claude.id, cx).contains("Run the tests")
    });
    let offered = |cx: &VisualTestContext| {
        let view = view(&ws, cx);
        cx.read(|cx| view.read(cx).claude_offered(claude.id, cx))
    };
    say(&claude.transcript, &[prompt("Fix it"), answer("Fixed.")]);
    claude.hook(r#""Stop""#);
    wait_until(cx, "the turn read", |cx| turns(&ws, &claude, cx).len() == 1);
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    // Looked for a moment after the Stop.
    wait_until(cx, "the suggestion offered", |cx| {
        cx.executor().advance_clock(Duration::from_millis(100));
        offered(cx).as_deref() == Some("Run the tests")
    });
    bounds(cx, claude.sel("suggestion"));

    click(cx, claude.sel("input"));
    cx.simulate_keystrokes("tab");
    assert_eq!(
        prompt_in_box(&ws, &claude, cx),
        Some("Run the tests".into())
    );
    assert_eq!(offered(cx), None);

    // A new turn drops it.
    claude.hook(r#""UserPromptSubmit""#);
    wait_until(cx, "the suggestion dropped", |cx| {
        cx.read(|cx| {
            ws.read(cx)
                .canvas_claude(claude.id)
                .unwrap()
                .suggestion
                .is_none()
        })
    });
}

/// Clicks `claude`'s answer's first block near its start, where its text (a link) begins.
fn click_answer_start(cx: &mut VisualTestContext) {
    let block = bounds(cx, "markdown-block-0");
    let at = point(block.left() + px(20.), block.center().y);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
}

#[gpui::test]
fn a_path_in_its_answer_opens_its_file_next_to_the_node(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    std::fs::create_dir_all(tmp.0.join("src")).unwrap();
    std::fs::write(tmp.0.join("src/a.rs"), "one\ntwo\nthree\n").unwrap();
    // A path in inline code, with its line, as agents write them.
    say(
        &claude.transcript,
        &[prompt("Where?"), answer("`src/a.rs:2` has it.")],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the answer read", |cx| {
        turns(&ws, &claude, cx)
            .first()
            .is_some_and(|t| t.answer.is_some())
    });
    // Looked up in the background, then a link.
    settle(cx);
    click_answer_start(cx);
    let file = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        (panels.iter())
            .find(|p| p.kind == plex::panel::PanelType::File)
            .map(|p| p.id)
    });
    let file = file.expect("a File panel opened");
    let node = cx.read(|cx| {
        let canvas = ws.read(cx).canvas();
        canvas.node(&Item::Panel { id: file }).cloned()
    });
    let node = node.expect("its node on the canvas");
    assert_eq!(node.parent, Some(claude.item()));
}

#[gpui::test]
fn a_task_id_in_its_answer_shows_the_tasks_node_next_to_it(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    say(
        &claude.transcript,
        &[prompt("Which task?"), answer("t-1 is the one.")],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the answer read", |cx| {
        turns(&ws, &claude, cx)
            .first()
            .is_some_and(|t| t.answer.is_some())
    });
    cx.run_until_parked();
    let task = Item::Task { id: "t-1".into() };
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&task)));
    click_answer_start(cx);
    let node = cx.read(|cx| ws.read(cx).canvas().node(&task).cloned());
    assert_eq!(node.expect("its node").parent, Some(claude.item()));
}

#[gpui::test]
fn its_close_button_on_hover_hides_the_node_and_keeps_the_agent(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    // Pointed at: its header's × shows; an agent's Claude is hidden, as ⌘W does, not stopped.
    hover(cx, claude.sel("role"));
    click(cx, leak(format!("canvas-node-close-{}", claude.key())));
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&claude.item())));
    assert!(cx.read(|cx| ws.read(cx).panel(claude.id).is_some()));
}

#[gpui::test]
fn its_answer_is_selected_by_a_drag_even_from_a_link_which_a_click_still_opens(
    cx: &mut TestAppContext,
) {
    let (_tmp, ws, cx, claude) = open(cx);
    say(
        &claude.transcript,
        &[prompt("Which task?"), answer("t-1 is the one.")],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the answer read", |cx| {
        turns(&ws, &claude, cx)
            .first()
            .is_some_and(|t| t.answer.is_some())
    });
    cx.run_until_parked();
    let task = Item::Task { id: "t-1".into() };

    // From its first character (the task id's link) to past its end: selected, not opened.
    let text = bounds(cx, "markdown-text-0-0");
    let from = text.origin + point(px(2.), px(4.));
    let to = text.bottom_right() + point(px(0.), px(8.));
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(
        from + point(px(4.), px(0.)),
        MouseButton::Left,
        Modifiers::none(),
    );
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).canvas().contains(&task)));
    cx.simulate_keystrokes("cmd-c");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("t-1 is the one.".into())
    );

    // A click on the link opens it, and drops the selection.
    click_answer_start(cx);
    assert!(cx.read(|cx| ws.read(cx).canvas().contains(&task)));
    assert_eq!(cx.read(plex::selectable_text::selected_text), None);
}

#[gpui::test]
fn copy_text_on_a_claude_node_copies_its_latest_answer(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    say(
        &claude.transcript,
        &[prompt("Which task?"), answer("t-1 is the one.")],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the answer read", |cx| {
        turns(&ws, &claude, cx)
            .first()
            .is_some_and(|t| t.answer.is_some())
    });
    cx.run_until_parked();
    node_menu(cx, &claude.key());
    click(cx, "canvas-menu-copy-text");
    assert_eq!(
        cx.read_from_clipboard().and_then(|item| item.text()),
        Some("t-1 is the one.".into())
    );
}

#[gpui::test]
fn its_rail_leaves_clear_and_compact_to_its_header(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    hover(cx, leak(format!("canvas-rail-{}", claude.key())));
    // Out once the pointer stayed on it.
    cx.executor()
        .advance_clock(plex::canvas_view::RAIL_OPEN_DELAY + Duration::from_millis(10));
    cx.run_until_parked();
    let view = view(&ws, cx);
    let (_, groups) = cx.read(|cx| view.read(cx).rail_list(cx)).unwrap();
    let labels: Vec<&String> = groups.iter().flat_map(|(_, labels)| labels).collect();
    assert!(!labels.is_empty());
    assert!(
        labels.iter().all(|label| !label.contains("context")),
        "{labels:?}"
    );
}

#[gpui::test]
fn files_dropped_on_a_claude_or_agent_node_go_into_its_claude(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    // gpui's `ExternalPaths` can't be made outside it: the node's drop handler's call.
    let dropped = tmp.0.join("shot.png");
    let sent = ws.update(cx, |ws, cx| {
        ws.canvas_drop_paths(&claude.item(), std::slice::from_ref(&dropped), cx)
    });
    assert!(sent);
    wait_until(cx, "the path in its terminal", |cx| {
        unwrapped(&ws, claude.id, cx).contains("shot.png")
    });
    // An agent's node: into the Claude in its worktree; none open, nothing.
    let worktree = tmp.0.join("wt-ui");
    let agent = Item::Agent {
        worktree: worktree.clone(),
    };
    assert!(!ws.update(cx, |ws, cx| ws.canvas_drop_paths(
        &agent,
        std::slice::from_ref(&dropped),
        cx
    )));
    let id = ws.update_in(cx, |ws, window, cx| {
        let id = ws
            .open_agent("Claude", "cat", worktree, window, cx)
            .unwrap();
        ws.add_agent(id, uuid::Uuid::new_v4(), window, cx);
        id
    });
    cx.run_until_parked();
    let notes = tmp.0.join("notes.md");
    assert!(ws.update(cx, |ws, cx| ws.canvas_drop_paths(&agent, &[notes], cx)));
    wait_until(cx, "the path in the agent's terminal", |cx| {
        unwrapped(&ws, id, cx).contains("notes.md")
    });
    assert!(!unwrapped(&ws, claude.id, cx).contains("notes.md"));
    // Each node shows what was dropped on it, going with the next prompt.
    let dropped_of = |ws: &Entity<Workspace>, cx: &VisualTestContext| {
        cx.read(|cx| ws.read(cx).canvas_claude(claude.id).unwrap().dropped)
    };
    assert_eq!(dropped_of(&ws, cx), vec![dropped.clone()]);
    let agent_dropped = cx.read(|cx| {
        ws.read(cx)
            .canvas_agent(&tmp.0.join("wt-ui"), cx)
            .unwrap()
            .dropped
    });
    assert_eq!(agent_dropped, vec![tmp.0.join("notes.md")]);
    // Pasted already (the workspace's drop, as an agent's node does): in its box, no ×; the
    // box out while it has them.
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(overlays(&ws, &claude, cx).prompt_box);
    bounds(cx, claude.sel("files"));
    bounds(cx, claude.sel("dropped-0"));
    // Once a prompt after them is read, they went with it.
    say(&claude.transcript, &[prompt("[Image #1] what's this?")]);
    claude.hook(r#""UserPromptSubmit""#);
    wait_until(cx, "the dropped files sent", |cx| {
        dropped_of(&ws, cx).is_empty()
    });
}

// A 1×1 PNG.
const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

#[gpui::test]
fn a_prompts_images_show_as_thumbnails_opening_a_preview(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    say(
        &claude.transcript,
        &[
            serde_json::json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": "[Image #1] did you get it?"},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": PNG}},
            ]}}),
            answer("Yes."),
        ],
    );
    claude.hook(r#""Stop""#);
    wait_until(cx, "the turn read", |cx| turns(&ws, &claude, cx).len() == 1);
    assert_eq!(turns(&ws, &claude, cx)[0].images.len(), 1);
    let view = view(&ws, cx);
    click(cx, claude.sel("image-0"));
    assert_eq!(
        cx.read(|cx| view.read(cx).previewing()),
        Some("Image #1".into())
    );
    bounds(cx, "canvas-preview");
    // A click on it closes it; so does Esc.
    cx.simulate_click(point(px(20.), px(20.)), Modifiers::none());
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).previewing()), None);
    click(cx, claude.sel("image-0"));
    assert!(cx.read(|cx| view.read(cx).previewing()).is_some());
    cx.simulate_keystrokes("escape");
    assert_eq!(cx.read(|cx| view.read(cx).previewing()), None);
}

#[gpui::test]
fn a_long_prompt_opens_whole_and_a_new_one_starts_cut(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    let long = "Please look at the canvas node and tell me why the long question is cut \
        and how we could make it fit\nwith a second line too";
    say(&claude.transcript, &[prompt(long), answer("Done.")]);
    claude.hook(r#""Stop""#);
    wait_until(cx, "the turn read", |cx| turns(&ws, &claude, cx).len() == 1);
    let view = view(&ws, cx);
    let cut = bounds(cx, claude.sel("prompt"));
    click(cx, claude.sel("prompt-toggle"));
    assert!(cx.read(|cx| view.read(cx).claude_prompt_open(claude.id)));
    let whole = bounds(cx, claude.sel("prompt"));
    assert!(whole.size.height > cut.size.height, "{cut:?} {whole:?}");
    // The node keeps its size.
    assert_eq!(rect(&ws, &claude.item(), cx).h, canvas::CLAUDE_DEFAULT.1);
    click(cx, claude.sel("prompt-toggle"));
    assert!(!cx.read(|cx| view.read(cx).claude_prompt_open(claude.id)));
    assert_eq!(
        bounds(cx, claude.sel("prompt")).size.height,
        cut.size.height
    );
    // Open, then a new prompt: it starts cut.
    click(cx, claude.sel("prompt-toggle"));
    say(&claude.transcript, &[prompt(long)]);
    claude.hook(r#""UserPromptSubmit""#);
    wait_until(cx, "working", |cx| {
        status(&ws, &claude, cx) == Some(Status::Working)
    });
    wait_until(cx, "the next turn read", |cx| {
        turns(&ws, &claude, cx).len() == 2
    });
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert_eq!(
        bounds(cx, claude.sel("prompt")).size.height,
        cut.size.height
    );
}

/// `terminal_text` with its lines joined: a long path wraps.
fn unwrapped(ws: &Entity<Workspace>, id: PanelId, cx: &VisualTestContext) -> String {
    terminal_text(ws, id, cx).replace('\n', "")
}

#[gpui::test]
fn its_header_keeps_its_status_buttons_and_close_together_at_the_right(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    let item = claude.item();
    ws.update(cx, |ws, cx| ws.canvas_select(Some(item), cx));
    cx.run_until_parked();
    let header = bounds(cx, claude.sel("header"));
    // Its robot icon before its name, at the header's start without a status.
    let bot = bounds(cx, claude.sel("bot"));
    assert!(bot.right() <= bounds(cx, claude.sel("role")).left());
    assert_eq!(status(&ws, &claude, cx), None);
    assert!(
        (bot.left() - header.left()).abs() < px(1.),
        "{bot:?} {header:?}"
    );
    let status = bounds(cx, claude.sel("status"));
    let clear = bounds(cx, claude.sel("clear"));
    let close = bounds(cx, leak(format!("canvas-node-close-{}", claude.key())));
    // The close button at the header's end, the inner padding from the border; a gap between
    // the status and its buttons.
    assert!(
        (close.right() - header.right()).abs() < px(1.),
        "{close:?} {header:?}"
    );
    assert!(
        clear.left() - status.right() >= px(4.),
        "{status:?} {clear:?}"
    );
}

#[gpui::test]
fn files_dropped_on_a_claude_node_wait_in_its_box_until_sent(cx: &mut TestAppContext) {
    let (tmp, ws, cx, claude) = open(cx);
    let view = view(&ws, cx);
    let (shot, notes) = (tmp.0.join("shot.png"), tmp.0.join("notes.md"));
    // The node's (or its box's) drop handler's call.
    view.update(cx, |view, cx| {
        view.claude_attach(claude.id, &[shot.clone(), notes.clone()], cx)
    });
    cx.run_until_parked();
    // Its box shows them, the pointer nowhere near; nothing's in its terminal yet.
    away(cx);
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert!(overlays(&ws, &claude, cx).prompt_box);
    settle(cx);
    bounds(cx, claude.sel("attached-0"));
    bounds(cx, claude.sel("attached-1"));
    assert!(!unwrapped(&ws, claude.id, cx).contains("shot.png"));
    // Removed: off the box.
    click(cx, claude.sel("attached-0-remove"));
    assert_eq!(
        cx.read(|cx| view.read(cx).claude_attached(claude.id)),
        vec![notes.clone()]
    );
    // Sent with its text: the path first, then the text; the box empty again.
    type_in_box(cx, &claude, "read this");
    wait_until(cx, "sent", |cx| {
        let text = unwrapped(&ws, claude.id, cx);
        text.contains("notes.md read this")
    });
    assert!(!unwrapped(&ws, claude.id, cx).contains("shot.png"));
    assert!(
        cx.read(|cx| view.read(cx).claude_attached(claude.id))
            .is_empty()
    );
}

#[gpui::test]
fn its_prompt_box_stays_while_it_has_text(cx: &mut TestAppContext) {
    let (_tmp, ws, cx, claude) = open(cx);
    hover(cx, leak(format!("canvas-node-{}", claude.key())));
    click(cx, claude.sel("input"));
    cx.simulate_input("half a thought");
    // Focus elsewhere, the pointer away: it stays with its text.
    let view = view(&ws, cx);
    cx.update(|window, cx| window.focus(&gpui::Focusable::focus_handle(view.read(cx), cx)));
    away(cx);
    cx.executor()
        .advance_clock(CLAUDE_COLLAPSE + Duration::from_millis(50));
    cx.run_until_parked();
    assert!(overlays(&ws, &claude, cx).prompt_box);
}
