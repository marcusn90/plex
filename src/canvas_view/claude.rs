//! A Claude panel's node (`Workspace::canvas_claude`): its header, last prompt and latest
//! answer or live work; its earlier turns as a deck of cards behind it that fans out into
//! bubbles above it on hover; its prompt box floating under it. The deck, bubbles and box are
//! overlays outside its rect: never part of its size or the layout.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant, SystemTime};

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Entity, ExternalPaths, Focusable, Hitbox,
    HitboxBehavior, KeyDownEvent, MouseButton, MouseMoveEvent, Pixels, Point, ScrollHandle,
    ScrollWheelEvent, SharedString, Window, canvas as paint, div, point, prelude::*, px, rems, rgb,
    size,
};

use super::{BASE_REM, CanvasView, Scaled, mix};
use crate::agent_hook::Status;
use crate::canvas::{self, Camera, ClaudeLevel, Item, Node, Rect, Tween};
use crate::icon::{Icon, icon, icon_button, spinner};
use crate::link;
use crate::markdown::{self, Block};
use crate::markdown_view::{self, Found, OpenFile};
use crate::task_view::render_live;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::transcript::{self, Turn};
use crate::workspace::{ClaudeCard, Workspace, agent_status_dot, needs_terminal, sendable_command};

/// How long a Claude node's bubbles stay fanned out once the pointer left it, its bubbles and
/// its box: long enough to move from the node to the bubbles.
pub const COLLAPSE: Duration = Duration::from_millis(250);

// The parts of a Claude node the pointer can be on (`ClaudeUi::on`).
const ON_NODE: u8 = 1;
const ON_DECK: u8 = 2;
const ON_BUBBLES: u8 = 4;
const ON_BOX: u8 = 8;

// How long the fan, the deck's peek and the prompt box take to move (the prototype's).
const FAN_TIME: Duration = Duration::from_millis(320);
const PEEK_TIME: Duration = Duration::from_millis(200);
const BOX_TIME: Duration = Duration::from_millis(220);
// How far the prompt box slides down as it shows (world), and how many lines it grows to.
const BOX_SLIDE: f32 = 8.;
const BOX_LINES: usize = 6;
// A prompt's first line longer than this (chars) may not fit its node: it offers to open whole.
const PROMPT_CUT: usize = 40;
// An open prompt's tallest, in rems, before it scrolls.
const PROMPT_OPEN_H: f32 = 6.;

// How many of the turn's steps its live work lists, the latest last.
const STEPS_SHOWN: usize = 8;

// An answer's Markdown, parsed: (the turns it's in, its index, its blocks).
type Parsed = (Rc<Vec<Turn>>, usize, Rc<Vec<Block>>);

// A turn with its index in its session's turns.
type Numbered<'a> = (usize, &'a Turn);

/// A Claude node's state in the view, in memory only: what the pointer's on, whether its
/// bubbles are fanned out (all of them or the last `CLAUDE_BUBBLES`) and which one is open,
/// its moves under way, its prompt box and its scroll.
pub(super) struct ClaudeUi {
    // The parts the pointer's on, and whether it was on one within `COLLAPSE`.
    on: u8,
    near: bool,
    fanned: bool,
    all: bool,
    // The open bubble, by its turn's index.
    open: Option<usize>,
    // Leaves so far: only the latest one's delay hides its prompt box. And times the pointer
    // came onto its deck or bubbles: only the latest one's leave collapses them.
    leaves: usize,
    fan_visits: usize,
    fan: Tween,
    peek: Tween,
    prompt_box: Tween,
    // The bubbles' stack, scrolling once all of them are too tall.
    stack: ScrollHandle,
    // Its node's and deck's hitboxes as last drawn: the pointer's on them only when no node
    // (or anything else) drawn over them is in the way.
    hit: Rc<RefCell<Hits>>,
    // The prompt box as last drawn (window): it grows with its lines.
    box_drawn: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    input: Entity<TextInput>,
    body: ScrollHandle,
    bubble: ScrollHandle,
    // Files dropped on it (or its box), held in its box until sent with its text, removable
    // meanwhile: nothing's in its terminal before that.
    attached: Vec<PathBuf>,
    // The latest prompt shown whole (its chevron), by its turn's index: a new one starts cut.
    prompt_open: Option<usize>,
    prompt_scroll: ScrollHandle,
    // The answer shown and its Markdown, parsed once per answer: (turns, index, blocks).
    parsed: Vec<Parsed>,
    // Clear context asked: its confirm shows in the node.
    pub(super) confirm_clear: bool,
    // The suggestion the user typed over: not offered again.
    dismissed: Option<String>,
    // The paths in its text that are files, in its dir (looked up by `resolve_claude_files`).
    files: Rc<RefCell<link::Files>>,
    _changed: gpui::Subscription,
}

impl ClaudeUi {
    /// Its Markdown blocks of turn `ix`'s answer in `turns`, parsed the first time.
    fn blocks(&mut self, turns: &Rc<Vec<Turn>>, ix: usize) -> Rc<Vec<Block>> {
        let found = (self.parsed.iter())
            .find(|(of, at, _)| Rc::ptr_eq(of, turns) && *at == ix)
            .map(|(_, _, blocks)| blocks.clone());
        if let Some(blocks) = found {
            return blocks;
        }
        let answer = (turns.get(ix)).and_then(|turn| turn.answer.as_deref());
        let blocks = Rc::new(markdown::parse(answer.unwrap_or_default()));
        // The node's answer and an open bubble's.
        if self.parsed.len() >= 2 {
            self.parsed.remove(0);
        }
        self.parsed.push((turns.clone(), ix, blocks.clone()));
        blocks
    }
}

/// The turns a Claude node shows: the latest (in the node) and the earlier ones (the deck and
/// bubbles), newest first.
fn split_turns(turns: &[Turn]) -> (Option<Numbered<'_>>, Vec<Numbered<'_>>) {
    let latest = turns.len().checked_sub(1).map(|ix| (ix, &turns[ix]));
    let earlier = (turns.iter().enumerate().rev()).skip(1).collect();
    (latest, earlier)
}

/// A Claude node's hitboxes as last drawn (`claude_hitboxes`): its node, and its deck's strips
/// over it as far up as they peek.
#[derive(Default)]
struct Hits {
    node: Option<Hitbox>,
    deck: Option<Hitbox>,
}

/// Where a Claude node's parts are as last drawn, for the pointer (`claude_pointer`): its node
/// and its deck's strips by their hitboxes, its bubbles' area and its prompt box (window) while
/// shown, drawn over every node: the box as last drawn (it grows with its lines), else where it
/// goes.
#[derive(Clone)]
pub(super) struct Zones {
    id: usize,
    hit: Rc<RefCell<Hits>>,
    bubbles: Option<Bounds<Pixels>>,
    prompt_box: Option<Bounds<Pixels>>,
    box_drawn: Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
}

impl Zones {
    fn parts(&self, at: Point<Pixels>, window: &Window) -> u8 {
        let on = |zone: Option<Bounds<Pixels>>, part| match zone {
            Some(zone) if zone.contains(&at) => part,
            _ => 0,
        };
        let hit = |hitbox: &Option<Hitbox>, part| match hitbox {
            Some(hitbox) if hitbox.is_hovered(window) => part,
            _ => 0,
        };
        let hits = self.hit.borrow();
        hit(&hits.node, ON_NODE)
            | hit(&hits.deck, ON_DECK)
            | on(self.bubbles, ON_BUBBLES)
            | on(
                (self.prompt_box).map(|place| self.box_drawn.get().unwrap_or(place)),
                ON_BOX,
            )
    }
}

/// What a Claude node's overlays are set to (tests): fanned out (all of its bubbles), the
/// open bubble, its deck peeking, its prompt box shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ClaudeOverlays {
    pub fanned: bool,
    pub all: bool,
    pub open: Option<usize>,
    pub peek: bool,
    pub prompt_box: bool,
}

/// What a prompt box's text sends: control characters but newlines dropped, without blank
/// lines (or spaces) before or after it.
fn prompt_text(text: &str) -> String {
    let text: String = text
        .chars()
        .filter(|&c| !c.is_control() || c == '\n')
        .collect();
    text.trim().to_string()
}

/// What a Claude node's header says after "Claude": "Working · 14s", "Needs you",
/// "Answered · 2 earlier".
pub fn status_text(card: &ClaudeCard, now: SystemTime) -> String {
    match card.live.status {
        Some(Status::NeedsPermission) => "Needs you".into(),
        Some(Status::Working) => {
            let secs = (card.working_since)
                .and_then(|since| now.duration_since(since).ok())
                .map_or(0, |since| since.as_secs());
            match secs {
                0..60 => format!("Working · {secs}s"),
                _ => format!("Working · {}m {:02}s", secs / 60, secs % 60),
            }
        }
        _ if card.turns.is_empty() => "Ready".into(),
        // Its only turn: nothing behind it to count.
        _ if card.turns.len() == 1 => "Answered".into(),
        _ => format!("Answered · {} earlier", card.turns.len() - 1),
    }
}

impl CanvasView {
    /// Claude panel `id`'s state here, made the first time.
    fn claude_ui(&mut self, id: usize, cx: &mut Context<Self>) -> &mut ClaudeUi {
        self.claude.entry(id).or_insert_with(|| {
            // Multi-line, Enter sending it (Shift+Enter a new line); wrapped, up to
            // `BOX_LINES` before it scrolls.
            let input = cx.new(|cx| {
                TextInput::new(true, "Reply to Claude…", cx)
                    .wrapped(BOX_LINES)
                    .enter_submits()
            });
            // Drawn again as it's typed in: a `/` shows its note.
            let changed = cx.subscribe(&input, |_, _, _: &Changed, cx| cx.notify());
            ClaudeUi {
                on: 0,
                near: false,
                fanned: false,
                all: false,
                open: None,
                leaves: 0,
                fan_visits: 0,
                fan: Tween::new(FAN_TIME),
                peek: Tween::new(PEEK_TIME),
                prompt_box: Tween::new(BOX_TIME),
                stack: ScrollHandle::new(),
                hit: Rc::default(),
                box_drawn: Rc::default(),
                input,
                body: ScrollHandle::new(),
                bubble: ScrollHandle::new(),
                attached: Vec::new(),
                prompt_open: None,
                prompt_scroll: ScrollHandle::new(),
                parsed: Vec::new(),
                confirm_clear: false,
                dismissed: None,
                files: Rc::default(),
                _changed: changed,
            }
        })
    }

    /// The pointer moved to `at` (window): which parts of each Claude node it's on. On its
    /// deck (or its bubbles sliding back) its bubbles fan out; they stay while it's on the deck or bubbles, and off them
    /// (back on the node too) they collapse after `COLLAPSE` unless one is open or its box is
    /// typed in. Its prompt box stays while it's on any of its parts.
    fn claude_pointer(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        const FAN: u8 = ON_DECK | ON_BUBBLES;
        for zones in self.claude_zones.clone() {
            let parts = zones.parts(at, window);
            let Some(ui) = self.claude.get_mut(&zones.id) else {
                continue;
            };
            let was = ui.on;
            ui.on = parts;
            if parts != 0 {
                ui.near = true;
                ui.leaves += 1;
            }
            if parts & FAN != 0 && was & FAN == 0 {
                ui.fan_visits += 1;
            }
            // On the bubbles too while they slide back: out again.
            if parts & FAN != 0 {
                ui.fanned = true;
            }
            if parts != was {
                cx.notify();
            }
            let left_all = parts == 0 && was != 0;
            let left_fan = parts & FAN == 0 && was & FAN != 0;
            if !left_all && !left_fan {
                continue;
            }
            let (id, leave, visit) = (zones.id, ui.leaves, ui.fan_visits);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(COLLAPSE).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let Some(ui) = this.claude.get_mut(&id) else {
                        return;
                    };
                    if left_all && ui.leaves == leave && ui.on == 0 {
                        ui.near = false;
                    }
                    let typing = ui.input.focus_handle(cx).is_focused(window);
                    let back = ui.fan_visits != visit || ui.on & FAN != 0;
                    if !back && ui.open.is_none() && !typing {
                        ui.fanned = false;
                        ui.all = false;
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// The window's pointer moves, heard over every node (which block the mouse for
    /// themselves): for `claude_pointer`.
    fn claude_pointer_tracker(&self, cx: &mut Context<Self>) -> AnyElement {
        let moved = cx.listener(|this, event: &MouseMoveEvent, window, cx| {
            this.claude_pointer(event.position, window, cx)
        });
        let moved = Rc::new(moved);
        paint(
            |_, _, _| {},
            move |_, _, window, _| {
                let moved = moved.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble {
                        moved(event, window, cx);
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// Whether panel `id`'s node draws as a Claude node.
    pub(super) fn is_claude_node(&self, id: usize, cx: &App) -> bool {
        (self.workspace.upgrade()).is_some_and(|ws| ws.read(cx).is_claude_node(id))
    }

    /// Whether Claude node `id`'s latest prompt shows whole (tests).
    pub fn claude_prompt_open(&self, id: usize) -> bool {
        (self.claude.get(&id)).is_some_and(|ui| ui.prompt_open.is_some())
    }

    /// Whether Claude node `id`'s bubbles are fanned out, and which one is open (tests).
    pub fn claude_fanned(&self, id: usize) -> (bool, Option<usize>) {
        self.claude
            .get(&id)
            .map_or((false, None), |ui| (ui.fanned, ui.open))
    }

    /// What's typed in Claude node `id`'s prompt box (tests).
    pub fn claude_prompt(&self, id: usize, cx: &App) -> Option<String> {
        let ui = self.claude.get(&id)?;
        Some(ui.input.read(cx).text().to_string())
    }

    /// What Claude node `id`'s overlays are set to, their moves aside (tests).
    pub fn claude_overlays(&self, id: usize) -> ClaudeOverlays {
        self.claude
            .get(&id)
            .map_or_else(Default::default, |ui| ClaudeOverlays {
                fanned: ui.fanned,
                all: ui.all,
                open: ui.open,
                peek: ui.peek.on(),
                prompt_box: ui.prompt_box.on(),
            })
    }

    /// Esc on the canvas: closes the open bubble; false when none is.
    pub(super) fn claude_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        for ui in self.claude.values_mut() {
            if ui.open.take().is_some() {
                closed = true;
                ui.fanned = ui.on != 0;
            }
        }
        if closed {
            cx.notify();
        }
        closed
    }

    /// Shows all of Claude node `id`'s earlier turns as bubbles, or only the last
    /// `CLAUDE_BUBBLES`; all, scrolled to the newest.
    fn show_all_bubbles(&mut self, id: usize, all: bool, cx: &mut Context<Self>) {
        let ui = self.claude_ui(id, cx);
        ui.all = all;
        // As far down as it goes: clamped to the stack's height once laid out.
        ui.stack.set_offset(point(px(0.), px(-1e6)));
        cx.notify();
    }

    /// Opens bubble `ix` (a turn's index) of Claude node `id`, or closes it when it's open.
    fn toggle_bubble(&mut self, id: usize, ix: usize, cx: &mut Context<Self>) {
        let ui = self.claude_ui(id, cx);
        ui.open = match ui.open == Some(ix) {
            true => None,
            false => Some(ix),
        };
        ui.bubble.set_offset(gpui::Point::default());
        cx.notify();
    }

    /// Sends what's in Claude node `id`'s box to its terminal, its lines as one prompt; a
    /// slash command only when it runs without its terminal (`sendable_command`).
    /// Its files go first, each pasted on its own as a drop on the terminal pastes them:
    /// Claude Code attaches an image only when its path is the whole paste.
    fn claude_send(&mut self, id: usize, cx: &mut Context<Self>) {
        let input = self.claude_ui(id, cx).input.clone();
        let text = prompt_text(input.read(cx).text());
        let attached = self.claude_ui(id, cx).attached.clone();
        if (text.is_empty() && attached.is_empty())
            || (text.starts_with('/') && !sendable_command(&text))
        {
            return;
        }
        let mut sent = false;
        self.update_workspace(cx, |ws, cx| {
            sent = ws.send_to_claude_with(id, &attached, &text, cx)
        });
        if sent {
            input.update(cx, |input, cx| input.set_text("", cx));
            self.claude_ui(id, cx).attached.clear();
            cx.notify();
        }
    }

    /// Files dropped on Claude node `id` or its box: held in its box until sent.
    pub fn claude_attach(&mut self, id: usize, paths: &[PathBuf], cx: &mut Context<Self>) {
        let ui = self.claude_ui(id, cx);
        for path in paths {
            if !ui.attached.contains(path) {
                ui.attached.push(path.clone());
            }
        }
        cx.notify();
    }

    /// Takes Claude node `id`'s box's file `ix` off it.
    pub fn claude_unattach(&mut self, id: usize, ix: usize, cx: &mut Context<Self>) {
        let ui = self.claude_ui(id, cx);
        if ix < ui.attached.len() {
            ui.attached.remove(ix);
        }
        cx.notify();
    }

    /// The files in Claude node `id`'s box (tests).
    pub fn claude_attached(&self, id: usize) -> Vec<PathBuf> {
        self.claude
            .get(&id)
            .map_or_else(Vec::new, |ui| ui.attached.clone())
    }

    /// Clear context on Claude node `id`: its confirm (it loses the conversation) shown, or
    /// hidden.
    pub(super) fn ask_clear(&mut self, id: usize, ask: bool, cx: &mut Context<Self>) {
        self.claude_ui(id, cx).confirm_clear = ask;
        cx.notify();
    }

    /// Sends slash command `command` (`/clear`, `/compact`) to Claude node `id`'s terminal.
    pub(super) fn claude_command(&mut self, id: usize, command: &str, cx: &mut Context<Self>) {
        self.claude_ui(id, cx).confirm_clear = false;
        self.update_workspace(cx, |ws, cx| {
            ws.send_to_claude(id, command, cx);
        });
        cx.notify();
    }

    /// Whether Claude node `id` asks to confirm Clear context (tests).
    pub fn claude_confirming_clear(&self, id: usize) -> bool {
        self.claude.get(&id).is_some_and(|ui| ui.confirm_clear)
    }

    /// The suggestion Claude node `id`'s box offers (tests).
    pub fn claude_offered(&self, id: usize, cx: &App) -> Option<String> {
        let ui = self.claude.get(&id)?;
        let card = self.workspace.upgrade()?.read(cx).canvas_claude(id)?;
        offered(&card, ui, cx)
    }

    /// Claude node `id`'s Clear and Compact context buttons; off while Claude works.
    fn render_context_buttons(
        &self,
        id: usize,
        working: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let mut row = div().flex().flex_none().items_center().gap_0p5();
        let buttons = [
            (
                "clear",
                Icon::ClearContext,
                "Clear context: a new conversation",
            ),
            (
                "compact",
                Icon::CompactContext,
                "Compact context: summarize the conversation",
            ),
        ];
        for (name, which, tip) in buttons {
            let selector = format!("canvas-claude-{id}-{name}");
            let button = icon_button(
                SharedString::from(selector.clone()),
                which,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
            // Off while it works rather than queued: a queued /clear would drop what it's at.
            let button = match working {
                true => button
                    .opacity(0.4)
                    .cursor_default()
                    .tooltip(Tooltip::text(format!("{tip} (not while Claude works)"))),
                false => button.tooltip(Tooltip::text(tip)).on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        match name {
                            "clear" => this.ask_clear(id, true, cx),
                            _ => this.claude_command(id, "/compact", cx),
                        }
                    },
                )),
            };
            row = row.child(button);
        }
        row.into_any_element()
    }

    /// Clear context's confirm in Claude node `id`: it loses the conversation.
    fn render_clear_confirm(&self, id: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let button = |name: &str, label: &'static str, bg: u32, fg: u32| {
            let selector = format!("canvas-claude-{id}-{name}");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(bg))
                .text_color(rgb(fg))
                .child(label)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let clear = button("clear-yes", "Clear", theme.danger, theme.text_bright)
            .hover(|style| style.bg(rgb(theme.danger_hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.claude_command(id, "/clear", cx);
            }));
        let cancel = button("clear-no", "Cancel", theme.header, theme.text)
            .border_1()
            .border_color(rgb(theme.border))
            .hover(|style| style.bg(rgb(theme.hover)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.ask_clear(id, false, cx);
            }));
        // On one line, so it fits a compact node too.
        div()
            .debug_selector(move || format!("canvas-claude-{id}-clear-confirm"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(rems(canvas::CLAUDE_LINE_H / BASE_REM))
            .text_color(rgb(theme.text))
            .child(
                div()
                    .flex_shrink()
                    .min_w_0()
                    .truncate()
                    .child("Clear the conversation?"),
            )
            .child(clear)
            .child(cancel)
            .into_any_element()
    }

    /// What a click on a link in Claude node `id`'s text opens, next to its node: a file
    /// (a relative link or a path found, against its dir) in a File panel, a task id's task.
    fn claude_links(&mut self, id: usize, cx: &mut Context<Self>) -> (OpenFile, Found) {
        let files = self.claude_ui(id, cx).files.clone();
        let ids = (self.workspace.upgrade())
            .map(|ws| {
                ws.read(cx)
                    .tasks()
                    .iter()
                    .map(|task| task.id.clone())
                    .collect()
            })
            .unwrap_or_default();
        let from = Item::Panel { id };
        let workspace = self.workspace.clone();
        let open_file: OpenFile = Rc::new({
            let (workspace, from) = (workspace.clone(), from.clone());
            move |path, lines, window, cx| {
                let _ = workspace.update(cx, |ws, cx| {
                    ws.canvas_open_from(from.clone(), |ws| {
                        ws.open_file(path, lines, window, cx);
                    });
                });
            }
        });
        let open_task = Rc::new(move |task: String, window: &mut Window, cx: &mut App| {
            let _ = workspace.update(cx, |ws, cx| {
                ws.show_task(&task, Some(from.clone()), window, cx);
            });
        });
        let found = Found {
            ids: Rc::new(ids),
            files,
            open_task,
        };
        (open_file, found)
    }

    /// Looks up, off the UI thread, the paths Claude node `id`'s text showed that aren't known
    /// yet, against its dir `dir`; drawn again once some are files.
    fn resolve_claude_files(&mut self, id: usize, dir: &Path, cx: &mut Context<Self>) {
        let files = self.claude_ui(id, cx).files.clone();
        let missing = files.borrow_mut().take_missing();
        if missing.is_empty() {
            return;
        }
        let dir = dir.to_path_buf();
        let resolve = cx.background_spawn(async move {
            (missing.into_iter())
                .map(|path| {
                    let file = link::resolve(&path, Some(&dir));
                    (path, file)
                })
                .collect::<Vec<(String, Option<PathBuf>)>>()
        });
        cx.spawn(async move |this, cx| {
            let resolved = resolve.await;
            let any = resolved.iter().any(|(_, file)| file.is_some());
            for (path, file) in resolved {
                files.borrow_mut().set(path, file);
            }
            if any {
                let _ = this.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
    }

    /// Claude node `id`'s content: header (status, "Claude", what it's at), then at its full
    /// level its last prompt on a line and its answer or live work, scrolling; compact, the
    /// first line of that. `w` is its width at its content size.
    pub(super) fn render_claude(
        &mut self,
        id: usize,
        card: ClaudeCard,
        level: ClaudeLevel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        // Its turns, read on as its hooks report.
        self.update_workspace(cx, |ws, cx| ws.canvas_load_turns(id, cx));
        let working = card.live.status == Some(Status::Working);
        if working {
            self.tick_claude(cx);
        }
        let prefix = format!("canvas-claude-{id}");
        // None without a status: an empty child would still take the row's gap.
        let status = match card.live.status {
            Some(Status::Working) => Some(spinner(theme.agent_working).into_any_element()),
            Some(status) => Some(
                agent_status_dot(SharedString::from(format!("{prefix}-dot")), status, &theme)
                    .into_any_element(),
            ),
            None => None,
        };
        // What it is at a glance: a Claude, by its kind's color.
        let bot_selector = format!("{prefix}-bot");
        let bot = icon(Icon::Bot)
            .debug_selector(move || bot_selector)
            .flex_none()
            .text_color(rgb(theme.canvas_claude));
        let status_selector = format!("{prefix}-status");
        // Which Claude it is: its role, its place muted after it; cut short before its status.
        let role_selector = format!("{prefix}-role");
        let (role, role_place, role_tip) = card.role.label();
        // Its name on the left, cut short; its status and buttons on the right, never cut. Two
        // groups, each with its own gaps: one row's `ml_auto` with shrunk items put its gaps
        // past its last item (a gap at the border, none between the status and its buttons).
        let name = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_2()
            .children(status)
            .child(bot)
            .child(
                div()
                    .id(SharedString::from(role_selector.clone()))
                    .debug_selector(move || role_selector)
                    .flex_shrink()
                    .min_w_0()
                    .truncate()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.text_bright))
                    .tooltip(Tooltip::text(role_tip))
                    .child(role),
            )
            // Where it works, muted, while there's room: cut first.
            .children(role_place.map(|place| {
                div()
                    .flex_shrink()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(place)
            }));
        let state = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .child(
                div()
                    .debug_selector(move || status_selector)
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(match card.live.status {
                        Some(Status::NeedsPermission) => theme.agent_permission,
                        _ => theme.text_muted,
                    }))
                    .child(status_text(&card, SystemTime::now())),
            )
            .child(self.render_context_buttons(id, working, cx))
            .children(self.close_button(&Item::Panel { id }, false, cx));
        let header_selector = format!("{prefix}-header");
        let header = div()
            .debug_selector(move || header_selector)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(rems(canvas::CLAUDE_HEADER_H / BASE_REM))
            .child(name)
            .child(state);
        let confirm =
            (self.claude_ui(id, cx).confirm_clear).then(|| self.render_clear_confirm(id, cx));
        let (latest, _) = split_turns(&card.turns);
        let root = div()
            .debug_selector({
                let prefix = prefix.clone();
                move || prefix
            })
            .size_full()
            .flex()
            .flex_col()
            .gap(rems(canvas::CLAUDE_GAP / BASE_REM))
            .px(rems(0.75))
            .py(rems(canvas::CLAUDE_PAD_Y / BASE_REM))
            .text_size(rems(0.8125))
            .child(header);
        // In progress: its answer isn't the turn's yet.
        let answer = latest
            .filter(|_| !working)
            .and_then(|(ix, turn)| Some((ix, turn.answer.as_deref()?)));
        let needs_you = card.live.status == Some(Status::NeedsPermission);
        if level == ClaudeLevel::Compact {
            let line = if working || needs_you {
                (card.live.line.clone())
                    .or_else(|| latest.and_then(|(_, turn)| Some(turn.steps.last()?.line.clone())))
                    .unwrap_or_else(|| "Working…".into())
            } else {
                answer.map_or_else(String::new, |(_, answer)| transcript::summary(answer))
            };
            let selector = format!("{prefix}-line");
            if let Some(confirm) = confirm {
                return root.child(confirm).into_any_element();
            }
            return root
                .child(
                    div()
                        .debug_selector(move || selector)
                        .h(rems(canvas::CLAUDE_LINE_H / BASE_REM))
                        .truncate()
                        .text_color(rgb(theme.text))
                        .child(line),
                )
                .into_any_element();
        }
        let links = self.claude_links(id, cx);
        let (open_file, found) = &links;
        let prompt_open =
            latest.is_some_and(|(ix, _)| self.claude_ui(id, cx).prompt_open == Some(ix));
        let prompt = latest.map(|(ix, turn)| {
            let selector = format!("{prefix}-prompt");
            let first = turn.prompt.lines().next().unwrap_or_default();
            // Cut to its first line; one that may not fit, or has more lines, opens whole.
            let more = turn.prompt.contains('\n') || first.chars().count() > PROMPT_CUT;
            let text = match prompt_open {
                true => format!("› {}", turn.prompt),
                false => format!("› {first}"),
            };
            let line = markdown_view::render_line(
                SharedString::from(format!("{prefix}-prompt-text")),
                &text,
                &card.dir,
                open_file,
                found,
                &theme,
            );
            let toggle = more.then(|| {
                let selector = format!("{prefix}-prompt-toggle");
                let (which, tip) = match prompt_open {
                    true => (Icon::ChevronUp, "Show its first line"),
                    false => (Icon::ChevronDown, "Show the whole prompt"),
                };
                icon_button(
                    SharedString::from(selector.clone()),
                    which,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || selector)
                .flex_none()
                .tooltip(Tooltip::text(tip))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let ui = this.claude_ui(id, cx);
                    ui.prompt_open = (!prompt_open).then_some(ix);
                    cx.notify();
                }))
            });
            let text = match prompt_open {
                // Whole, wrapped, scrolling past a few lines (the node keeps its size: the
                // body under it gets less room).
                true => {
                    let scroll = self.claude_ui(id, cx).prompt_scroll.clone();
                    div()
                        .id(SharedString::from(format!("{prefix}-prompt-whole")))
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .max_h(rems(PROMPT_OPEN_H))
                        .overflow_y_scroll()
                        .track_scroll(&scroll)
                        .on_scroll_wheel(cx.listener(move |_, event: &ScrollWheelEvent, _, cx| {
                            let zoom = event.modifiers.platform || event.modifiers.control;
                            if !zoom && scroll.max_offset().height > px(0.) {
                                cx.stop_propagation();
                            }
                        }))
                        .child(line)
                        .into_any_element()
                }
                false => div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(line)
                    .into_any_element(),
            };
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .items_start()
                .gap_1()
                .when(!prompt_open, |this| {
                    this.h(rems(canvas::CLAUDE_LINE_H / BASE_REM))
                })
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .child(text)
                .children(toggle)
        });
        // What it was sent with, and what's dropped on it for the next one.
        let images =
            latest.and_then(|(_, turn)| self.render_turn_images(&prefix, &turn.images, cx));
        let body: AnyElement = if needs_you {
            // Answered in place, as on the agent's node.
            let input = (card.live.questions.first()).map(|_| {
                self.answer_inputs
                    .entry(card.dir.clone())
                    .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or answer…", cx)))
                    .clone()
            });
            let live_prefix = prefix.clone();
            render_live(
                &card.live,
                card.dir.clone(),
                input,
                move |name| format!("{live_prefix}-{name}"),
                move |this: &mut Self, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_show_claude_raw(id, true, cx));
                },
                cx,
            )
            .unwrap_or_else(|| div().into_any_element())
        } else if working {
            let turn = latest.map(|(_, turn)| turn);
            self.render_claude_work(&prefix, &card, turn, &links, cx)
        } else if let Some((ix, _)) = answer {
            let blocks = self.claude_ui(id, cx).blocks(&card.turns, ix);
            render_answer(&blocks, &card.dir, &links, &theme)
        } else {
            let text = match latest {
                Some(_) => "No answer to this one.",
                None => "Nothing asked yet: type below to start.",
            };
            div()
                .text_color(rgb(theme.text_muted))
                .child(text)
                .into_any_element()
        };
        // It scrolls inside the node; the wheel scrolls it rather than the canvas while there's
        // more of it to see (⌘ / ctrl still zoom), as a lead's node.
        let scroll = self.claude_ui(id, cx).body.clone();
        let selector = format!("{prefix}-body");
        let body = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_scroll_wheel(cx.listener(move |_, event: &ScrollWheelEvent, _, cx| {
                let zoom = event.modifiers.platform || event.modifiers.control;
                if !zoom && scroll.max_offset().height > px(0.) {
                    cx.stop_propagation();
                }
            }))
            .child(body);
        self.resolve_claude_files(id, &card.dir, cx);
        root.children(confirm)
            .children(prompt)
            .children(images)
            .child(body)
            .into_any_element()
    }

    /// What Claude does this turn: what it works on, then its steps, done ones ticked off.
    fn render_claude_work(
        &self,
        prefix: &str,
        card: &ClaudeCard,
        turn: Option<&Turn>,
        (open_file, found): &(OpenFile, Found),
        cx: &App,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let steps = turn.map_or(&[][..], |turn| &turn.steps[..]);
        let steps = &steps[steps.len().saturating_sub(STEPS_SHOWN)..];
        let row = |ix: usize, mark: AnyElement, text: String, color: u32| {
            // Its paths and task ids open, as in an answer.
            let id = SharedString::from(format!("{prefix}-work-{ix}"));
            let text = markdown_view::render_line(id, &text, &card.dir, open_file, found, &theme);
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .child(mark)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(color))
                        .child(text),
                )
        };
        let check = || {
            icon(Icon::Check)
                .text_color(rgb(theme.agent_done))
                .into_any_element()
        };
        let steps_shown = steps.iter().enumerate().map(|(ix, step)| match step.done {
            true => row(ix + 1, check(), step.line.clone(), theme.text_muted),
            false => row(
                ix + 1,
                spinner(theme.agent_working).into_any_element(),
                step.line.clone(),
                theme.text,
            ),
        });
        // What it works on (its todo item, or the tool it runs before the transcript has it).
        let now = (card.live.line.clone())
            .filter(|line| {
                steps
                    .last()
                    .is_none_or(|step| step.done || step.line != *line)
            })
            .map(|line| {
                let mark = match steps.iter().any(|step| !step.done) {
                    true => icon(Icon::ChevronRight)
                        .text_color(rgb(theme.agent_working))
                        .into_any_element(),
                    false => spinner(theme.agent_working).into_any_element(),
                };
                row(0, mark, line, theme.text_bright)
            });
        let selector = format!("{prefix}-work");
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_1()
            .text_xs()
            .children(now)
            .children(steps_shown)
            .into_any_element()
    }

    /// Draws Claude nodes again each second while they work, for their "Working · 14s".
    fn tick_claude(&mut self, cx: &mut Context<Self>) {
        if self.claude_tick.is_some() {
            return;
        }
        self.claude_tick = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let _ = this.update(cx, |this, cx| {
                this.claude_tick = None;
                cx.notify();
            });
        }));
    }

    /// Claude node `id`'s deck behind its node at `rect` (world) at `zoom`, for its earlier
    /// turns, peeking a little more while the pointer's on the node; none once its bubbles
    /// start to fan out of it. Drawn before the node, so under it.
    pub(super) fn render_claude_deck(
        &mut self,
        id: usize,
        rect: Rect,
        zoom: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let now = Instant::now();
        let earlier = (self.workspace.upgrade())
            .and_then(|ws| ws.read(cx).canvas_claude(id))
            .map_or(0, |card| card.turns.len().saturating_sub(1));
        let ui = self.claude_ui(id, cx);
        ui.peek
            .set(ui.on & (ON_NODE | ON_DECK) != 0 && !ui.fanned, now);
        if ui.peek.moving(now) {
            window.request_animation_frame();
        }
        let (fan, peek) = (ui.fan.linear(now), ui.peek.value(now));
        if fan > 0. {
            return Vec::new();
        }
        let deck = canvas::claude_deck(rect, earlier, peek);
        // The furthest first: each one under the one in front of it.
        (deck.iter().enumerate().rev())
            .map(|(k, card)| {
                let fade = 0.18 * (k + 1) as f32;
                div()
                    .debug_selector(move || format!("canvas-claude-{id}-deck-{k}"))
                    .absolute()
                    .left(px((card.x - rect.x) * zoom))
                    .top(px((card.y - rect.y) * zoom))
                    .w(px(card.w * zoom))
                    .h(px(card.h * zoom))
                    .border_1()
                    .border_color(rgb(mix(theme.border, theme.background, fade)))
                    .bg(rgb(mix(theme.canvas_claude_deck, theme.background, fade)))
                    .into_any_element()
            })
            .collect()
    }

    /// Claude node `id`'s hitboxes for the pointer (`Zones`), drawn over its node at `rect`
    /// (world) at `zoom`, last in it: its node, and its deck's strips over it as far up as
    /// they peek when pointed at. They don't take the mouse; a node over them does.
    pub(super) fn claude_hitboxes(
        &mut self,
        id: usize,
        rect: Rect,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let earlier = (self.workspace.upgrade())
            .and_then(|ws| ws.read(cx).canvas_claude(id))
            .map_or(0, |card| card.turns.len().saturating_sub(1));
        let deck_h = (canvas::claude_deck(rect, earlier, 1.).last())
            .map_or(0., |top| (rect.y - top.y) * zoom);
        let hit = self.claude_ui(id, cx).hit.clone();
        paint(
            move |bounds, window, _| {
                let deck = (deck_h > 0.).then(|| {
                    let deck = Bounds {
                        origin: bounds.origin - point(px(0.), px(deck_h)),
                        size: size(bounds.size.width, px(deck_h)),
                    };
                    window.insert_hitbox(deck, HitboxBehavior::Normal)
                });
                let node = Some(window.insert_hitbox(bounds, HitboxBehavior::Normal));
                *hit.borrow_mut() = Hits { node, deck };
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .into_any_element()
    }

    /// The Claude nodes' bubbles (fanned out, and while they slide back) and prompt boxes (the
    /// pointer near, fanned out, or typed in; while they fade out), over every node; and the
    /// pointer's tracker.
    pub(super) fn render_claude_overlays(
        &mut self,
        workspace: &Entity<Workspace>,
        shown: &[Node],
        camera: &Camera,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
        let now = Instant::now();
        let origin = workspace.read(cx).canvas_bounds().get().origin;
        let zoom = camera.zoom;
        let screen = |rect: Rect| {
            let (x, y) = camera.to_screen((rect.x, rect.y));
            Bounds {
                origin: origin + point(px(x), px(y)),
                size: size(px(rect.w * zoom), px(rect.h * zoom)),
            }
        };
        // Its hitboxes are inserted again as its node draws (`claude_hitboxes`): none for one
        // not drawn this frame.
        for ui in self.claude.values() {
            *ui.hit.borrow_mut() = Hits::default();
        }
        let mut zones = Vec::new();
        for node in shown {
            let Item::Panel { id } = node.item else {
                continue;
            };
            if node.trail || !workspace.read(cx).is_claude_node(id) {
                continue;
            }
            let Some(card) = workspace.read(cx).canvas_claude(id) else {
                continue;
            };
            let rect = node.rect();
            let earlier = card.turns.len().saturating_sub(1);
            let ui = self.claude_ui(id, cx);
            let typing = ui.input.focus_handle(cx).is_focused(window);
            // Typed in, then left: collapsed once neither holds it.
            if ui.fanned && ui.on == 0 && !ui.near && ui.open.is_none() && !typing {
                ui.fanned = false;
                ui.all = false;
            }
            ui.fan.set(ui.fanned && earlier > 0, now);
            // Something in it (text, files) keeps it out: it'd be lost from sight otherwise.
            let holds = !ui.input.read(cx).text().is_empty()
                || !ui.attached.is_empty()
                || !card.dropped.is_empty();
            ui.prompt_box
                .set(ui.near || ui.fanned || typing || holds, now);
            if ui.fan.moving(now) || ui.prompt_box.moving(now) {
                window.request_animation_frame();
            }
            let (fan, prompt_box) = (ui.fan.linear(now), ui.prompt_box.value(now));
            let box_on = ui.prompt_box.on();
            let mut node_zones = Zones {
                id,
                hit: ui.hit.clone(),
                bubbles: None,
                prompt_box: box_on.then(|| screen(canvas::claude_box(rect))),
                box_drawn: ui.box_drawn.clone(),
            };
            if fan > 0.
                && let Some((element, area)) = self.render_bubbles(id, rect, &card, camera, fan, cx)
            {
                overlays.push(element);
                node_zones.bubbles = Some(screen(area));
            }
            if prompt_box > 0. {
                overlays.extend(self.render_prompt_box(id, rect, &card, camera, prompt_box, cx));
            } else {
                // Not drawn: measured again where it is next time.
                node_zones.box_drawn.set(None);
            }
            zones.push(node_zones);
        }
        self.claude_zones = zones;
        overlays.push(self.claude_pointer_tracker(cx));
        overlays
    }

    /// Claude node `id`'s bubbles at node rect `rect` (world), `fan` of the way out (linear):
    /// one per earlier turn (the last `CLAUDE_BUBBLES` unless all are shown, with a link over
    /// them showing the others / fewer), its number and summary, newest nearest the node, each
    /// sliding out of its deck card, its text fading in; the open one with its whole prompt
    /// and answer. With the area they take (world).
    fn render_bubbles(
        &mut self,
        id: usize,
        rect: Rect,
        card: &ClaudeCard,
        camera: &Camera,
        fan: f32,
        cx: &mut Context<Self>,
    ) -> Option<(AnyElement, Rect)> {
        let theme = Theme::get(cx);
        let (_, mut earlier) = split_turns(&card.turns);
        if earlier.is_empty() {
            return None;
        }
        let (open, all, stack) = {
            let ui = self.claude_ui(id, cx);
            (ui.open, ui.all, ui.stack.clone())
        };
        let links = self.claude_links(id, cx);
        let (open_file, found) = &links;
        let more = earlier.len().saturating_sub(canvas::CLAUDE_BUBBLES);
        if !all {
            earlier.truncate(canvas::CLAUDE_BUBBLES);
        }
        let summaries: Vec<String> = (earlier.iter())
            .map(|(_, turn)| match turn.answer.as_deref() {
                Some(answer) => transcript::summary(answer),
                None => transcript::summary(&turn.prompt),
            })
            .collect();
        let chars: Vec<usize> = summaries.iter().map(|s| s.chars().count()).collect();
        let open_at = open.and_then(|open| earlier.iter().position(|(ix, _)| *ix == open));
        let bubbles = canvas::claude_bubbles(rect, &chars, open_at);
        let top = bubbles.last().map_or(rect.y, |bubble| bubble.y);
        // The bubbles from the top one down to the node, so the pointer going from the node up
        // to a bubble stays on the node's parts; past `CLAUDE_BUBBLES_MAX_H` they scroll.
        let area = Rect {
            x: rect.x,
            y: top,
            w: rect.w,
            h: rect.y - top,
        };
        // An open one's room on top of the cap, so it shows whole.
        let open_room = match open_at {
            Some(_) => canvas::CLAUDE_BUBBLE_OPEN_H,
            None => 0.,
        };
        let visible = area.h.min(canvas::CLAUDE_BUBBLES_MAX_H + open_room);
        // Over them, never scrolled away: "Show N earlier", or "Show less" once all show.
        let link_h = if more > 0 { canvas::CLAUDE_LINK_H } else { 0. };
        let shown = Rect {
            y: rect.y - visible - link_h,
            h: visible + link_h,
            ..area
        };
        let zoom = camera.zoom;
        let (ax, ay) = camera.to_screen((shown.x, shown.y));
        let mut link_row = None;
        let mut children = Vec::new();
        if more > 0 {
            let (label, name) = match all {
                true => ("Show less".to_string(), "fewer-bubbles"),
                false => (format!("Show {more} earlier"), "more-bubbles"),
            };
            let selector = format!("canvas-claude-{id}-{name}");
            link_row = Some(
                div()
                    .flex_none()
                    .w_full()
                    .h(px(link_h * zoom))
                    .flex()
                    .items_center()
                    .opacity(canvas::ease_out(fan))
                    .child(Scaled {
                        rem: px(BASE_REM * zoom),
                        child: div()
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector)
                            .px(rems(0.75))
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .cursor_pointer()
                            .hover(|style| style.text_color(rgb(theme.text_bright)))
                            .child(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.show_all_bubbles(id, !all, cx);
                            }))
                            .into_any_element(),
                    })
                    .into_any_element(),
            );
        }
        for (k, (((ix, turn), summary), target)) in
            earlier.iter().zip(summaries).zip(&bubbles).enumerate()
        {
            let (ix, n) = (*ix, ix + 1);
            // Out of its deck card, newest first.
            let out = canvas::claude_stagger(fan, k);
            let bubble = canvas::claude_bubble_from(rect, k).lerp(*target, out);
            let is_open = open == Some(ix);
            let selector = format!("canvas-claude-{id}-bubble-{n}");
            let place = div()
                .absolute()
                .left(px((bubble.x - area.x) * zoom))
                .top(px((bubble.y - area.y) * zoom))
                .w(px(bubble.w * zoom))
                .h(px(bubble.h * zoom));
            let number = div()
                .flex_none()
                .text_color(rgb(theme.canvas_claude))
                .child(format!("#{n}"));
            let content: AnyElement = if is_open {
                let images = self.render_turn_images(&selector, &turn.images, cx);
                let blocks = self.claude_ui(id, cx).blocks(&card.turns, ix);
                let scroll = self.claude_ui(id, cx).bubble.clone();
                let head = div()
                    .id(SharedString::from(format!("{selector}-head")))
                    .debug_selector({
                        let selector = format!("{selector}-head");
                        move || selector
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .cursor_pointer()
                    .child(number)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text))
                            .child(markdown_view::render_label(
                                SharedString::from(format!("{selector}-head-text")),
                                &format!("› {}", turn.prompt.lines().next().unwrap_or("")),
                                &card.dir,
                                open_file,
                                found,
                                &theme,
                            )),
                    )
                    .child(icon(Icon::ChevronDown).text_color(rgb(theme.text_muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_bubble(id, ix, cx);
                    }));
                let answer = match turn.answer {
                    Some(_) => render_answer(&blocks, &card.dir, &links, &theme),
                    None => div()
                        .text_color(rgb(theme.text_muted))
                        .child("No answer to this one.")
                        .into_any_element(),
                };
                let body = div()
                    .id(SharedString::from(format!("{selector}-body")))
                    .debug_selector({
                        let selector = format!("{selector}-body");
                        move || selector
                    })
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .overflow_y_scroll()
                    .track_scroll(&scroll)
                    .on_scroll_wheel({
                        let scroll = scroll.clone();
                        cx.listener(move |_, event: &ScrollWheelEvent, _, cx| {
                            let zoom = event.modifiers.platform || event.modifiers.control;
                            if !zoom && scroll.max_offset().height > px(0.) {
                                cx.stop_propagation();
                            }
                        })
                    })
                    .child(
                        div()
                            .whitespace_normal()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(markdown_view::render_line(
                                SharedString::from(format!("{selector}-prompt")),
                                &turn.prompt,
                                &card.dir,
                                open_file,
                                found,
                                &theme,
                            )),
                    )
                    .children(images)
                    .child(div().mx(rems(-0.75)).child(answer));
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .px(rems(0.75))
                    .py(rems(0.5))
                    .child(head)
                    .child(body)
                    .into_any_element()
            } else {
                div()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px(rems(0.75))
                    .child(number)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text))
                            .child(markdown_view::render_label(
                                SharedString::from(format!("{selector}-summary")),
                                &summary,
                                &card.dir,
                                open_file,
                                found,
                                &theme,
                            )),
                    )
                    .into_any_element()
            };
            let bubble = div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .size_full()
                .rounded(px(if is_open { 12. } else { 16. } * zoom))
                .overflow_hidden()
                .border_1()
                .border_color(rgb(if is_open {
                    theme.canvas_claude
                } else {
                    theme.border
                }))
                // Open, its own tint: told apart from the node under it.
                .bg(rgb(if is_open {
                    theme.canvas_claude_bubble
                } else {
                    theme.header
                }))
                .text_size(rems(0.75))
                .when(!is_open, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.hover)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_bubble(id, ix, cx);
                        }))
                })
                .child(div().size_full().opacity(out).child(Scaled {
                    rem: px(BASE_REM * zoom),
                    child: content,
                }));
            children.push(place.child(bubble).into_any_element());
        }
        self.resolve_claude_files(id, &card.dir, cx);
        let stack_selector = format!("canvas-claude-{id}-bubbles");
        let scrolled = div()
            .id(SharedString::from(stack_selector.clone()))
            .debug_selector(move || stack_selector)
            .flex_none()
            .w_full()
            .h(px(visible * zoom))
            .overflow_y_scroll()
            .track_scroll(&stack)
            .on_scroll_wheel({
                let stack = stack.clone();
                cx.listener(move |_, event: &ScrollWheelEvent, _, cx| {
                    let zoom = event.modifiers.platform || event.modifiers.control;
                    if !zoom && stack.max_offset().height > px(0.) {
                        cx.stop_propagation();
                    }
                })
            })
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(area.h * zoom))
                    .flex_none()
                    .children(children),
            );
        let element = div()
            .absolute()
            .left(px(ax))
            .top(px(ay))
            .w(px(shown.w * zoom))
            .h(px(shown.h * zoom))
            .flex()
            .flex_col()
            .occlude()
            // Not a pan or a marquee of the canvas under it; the canvas keeps the focus, for
            // Esc.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    window.focus(&this.focus_handle);
                }),
            )
            .children(link_row)
            .child(scrolled)
            .into_any_element();
        Some((element, shown))
    }

    /// Claude node `id`'s prompt box under node rect `rect` (world), and under it a note when
    /// its text is a slash command.
    fn render_prompt_box(
        &mut self,
        id: usize,
        rect: Rect,
        card: &ClaudeCard,
        camera: &Camera,
        shown: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let zoom = camera.zoom;
        let input = self.claude_ui(id, cx).input.clone();
        // Typed over, Claude Code's suggestion isn't offered again.
        if !input.read(cx).text().is_empty() && card.suggestion.is_some() {
            self.claude_ui(id, cx).dismissed = card.suggestion.clone();
        }
        let suggestion = offered(card, self.claude_ui(id, cx), cx);
        let placeholder: SharedString = match (&suggestion, card.live.status) {
            (Some(suggestion), _) => suggestion.clone().into(),
            (None, Some(Status::Working)) => "Queue a message…".into(),
            (None, _) => "Reply to Claude…".into(),
        };
        input.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        let slash = needs_terminal(input.read(cx).text());
        let place = canvas::claude_box(rect);
        let (x, y) = camera.to_screen((place.x, place.y));
        // Fading in as it slides down into its place.
        let y = y - BOX_SLIDE * (1. - shown) * zoom;
        let drawn = self.claude_ui(id, cx).box_drawn.clone();
        let send = icon_button(
            SharedString::from(format!("canvas-claude-{id}-send")),
            Icon::ArrowUp,
            theme.background,
            &theme,
        )
        .debug_selector(move || format!("canvas-claude-{id}-send"))
        .flex_none()
        .size(rems(1.5))
        .justify_center()
        .rounded_full()
        .bg(rgb(theme.canvas_claude))
        .tooltip(Tooltip::text("Send (Enter)"))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.claude_send(id, cx);
        }));
        let field = div()
            .debug_selector(move || format!("canvas-claude-{id}-input"))
            .flex_1()
            .min_w_0()
            .cursor_text()
            .text_size(rems(0.8125))
            .child(input)
            // The box's Enter and Esc go on to here (a one-line box doesn't use them).
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    // Shift+Enter is the box's new line.
                    "enter" if event.keystroke.modifiers.shift => return,
                    "enter" => this.claude_send(id, cx),
                    // Claude Code's suggestion into the empty box, as in its terminal.
                    "tab" => {
                        let Some(suggestion) = this.claude_offered(id, cx) else {
                            return;
                        };
                        let input = this.claude_ui(id, cx).input.clone();
                        input.update(cx, |input, cx| input.set_text(&suggestion, cx));
                        cx.notify();
                    }
                    "escape" => {
                        if !this.claude_escape(cx) {
                            window.focus(&this.focus_handle);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }));
        // Where it's drawn, for the pointer: it grows down with its lines.
        // At its top left: an absolute child without them sits after the box's content.
        let measure = paint(move |bounds, _, _| drawn.set(Some(bounds)), |_, _, _, _| {})
            .absolute()
            .top_0()
            .left_0()
            .size_full();
        // Under its text: the files going with it; those dropped on its agent's node are in
        // its terminal already (no ×).
        let from = Item::Panel { id };
        let attached = self.claude_ui(id, cx).attached.clone();
        let files: Vec<AnyElement> = [
            self.render_files(
                &format!("canvas-claude-{id}-attached"),
                &from,
                &attached,
                Some(id),
                cx,
            ),
            self.render_files(
                &format!("canvas-claude-{id}-dropped"),
                &from,
                &card.dropped,
                None,
                cx,
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        let has_files = !files.is_empty();
        let files = has_files.then(|| {
            div()
                .debug_selector(move || format!("canvas-claude-{id}-files"))
                .flex()
                .flex_wrap()
                .gap_2()
                .px(rems(0.875))
                .pt(rems(0.5))
                .pb(rems(0.125))
                .children(files)
        });
        let prompt_box = div()
            .id(SharedString::from(format!("canvas-claude-{id}-box")))
            .debug_selector(move || format!("canvas-claude-{id}-box"))
            .relative()
            .w_full()
            .min_h(px(place.h * zoom))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Round as a pill on one line, its corners as round once it has more; less with
            // files over its text.
            .rounded(px(if has_files { 12. } else { place.h / 2. } * zoom))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            // Files dropped on it go into it, as on its node.
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(rgb(theme.accent)))
            .on_drop(cx.listener(move |this, paths: &ExternalPaths, _, cx| {
                cx.stop_propagation();
                this.claude_attach(id, paths.paths(), cx);
            }))
            .children(files.map(|files| Scaled {
                rem: px(BASE_REM * zoom),
                child: files.into_any_element(),
            }))
            .child(Scaled {
                rem: px(BASE_REM * zoom),
                child: div()
                    .w_full()
                    .flex()
                    // Send stays at the bottom right as it grows.
                    .items_end()
                    .gap_2()
                    .pl(rems(0.875))
                    .pr(rems(0.375))
                    .py(rems(0.375))
                    .child(field.py(rems(0.125)))
                    .children(suggestion.map(|_| {
                        div()
                            .debug_selector(move || format!("canvas-claude-{id}-suggestion"))
                            .flex_none()
                            .mb(rems(0.25))
                            .px_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(theme.border))
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child("Tab")
                    }))
                    .child(send)
                    .into_any_element(),
            })
            .child(measure);
        // The box, and under it a slash command's note: an overlay under the node, never part
        // of its size.
        let mut column = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(place.w * zoom))
            .opacity(shown)
            .flex()
            .flex_col()
            .gap(px(4. * zoom))
            .child(prompt_box);
        if slash {
            let open = div()
                .id(SharedString::from(format!("canvas-claude-{id}-slash-open")))
                .debug_selector(move || format!("canvas-claude-{id}-slash-open"))
                .flex_none()
                .px_1p5()
                .border_1()
                .border_color(rgb(theme.border))
                .text_color(rgb(theme.text))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .child("Open in panel")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.update_workspace(cx, |ws, cx| ws.canvas_show_claude_raw(id, true, cx));
                }));
            let note = div()
                .debug_selector(move || format!("canvas-claude-{id}-slash"))
                .w_full()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(Scaled {
                    rem: px(BASE_REM * zoom),
                    child: div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(rems(0.875))
                        .text_xs()
                        .text_color(rgb(theme.text_muted))
                        .child("Slash commands run in the terminal")
                        .child(open)
                        .into_any_element(),
                })
                .into_any_element();
            column = column.child(note);
        }
        vec![column.into_any_element()]
    }
}

/// Claude Code's suggestion for node `card`'s empty box, unless typed over.
fn offered(card: &ClaudeCard, ui: &ClaudeUi, cx: &App) -> Option<String> {
    let suggestion = card.suggestion.clone()?;
    let empty = ui.input.read(cx).text().is_empty();
    (empty && ui.dismissed.as_ref() != Some(&suggestion)).then_some(suggestion)
}

/// An answer's Markdown blocks, its relative links and the paths in it against `dir`.
fn render_answer(
    blocks: &[Block],
    dir: &Path,
    (open_file, found): &(OpenFile, Found),
    theme: &Theme,
) -> AnyElement {
    // Its blocks have their own padding: drawn as wide as the node's text.
    div()
        .mx(rems(-0.75))
        .flex()
        .flex_col()
        .children((blocks.iter().enumerate()).map(|(ix, block)| {
            markdown_view::render_block(ix, block, dir, open_file, Some(found), theme)
        }))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_view::Live;
    use std::path::PathBuf;

    fn card(status: Option<Status>, turns: usize, since: u64) -> ClaudeCard {
        ClaudeCard {
            role: crate::workspace::ClaudeRole::Workspace,
            dir: PathBuf::from("/x"),
            live: Live {
                status,
                ..Live::default()
            },
            working_since: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(since)),
            turns: Rc::new(vec![Turn::default(); turns]),
            suggestion: None,
            dropped: Vec::new(),
        }
    }

    #[test]
    fn the_header_says_how_long_it_works_or_how_many_turns_before() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(100);
        let text = |status, turns, since| status_text(&card(status, turns, since), now);
        assert_eq!(text(Some(Status::Working), 1, 86), "Working · 14s");
        assert_eq!(text(Some(Status::Working), 1, 25), "Working · 1m 15s");
        assert_eq!(text(Some(Status::NeedsPermission), 1, 0), "Needs you");
        assert_eq!(text(Some(Status::Done), 3, 0), "Answered · 2 earlier");
        assert_eq!(text(None, 1, 0), "Answered");
        assert_eq!(text(None, 0, 0), "Ready");
    }

    #[test]
    fn a_prompt_keeps_its_lines_without_blank_ones_around_or_control_chars() {
        assert_eq!(
            prompt_text("\n\n  first\n\nsecond\n\n \n"),
            "first\n\nsecond"
        );
        assert_eq!(prompt_text("a\tb\x1b[0m\r\nc"), "ab[0m\nc");
        assert_eq!(prompt_text(" \n "), "");
    }

    #[test]
    fn the_earlier_turns_are_newest_first() {
        let turns: Vec<Turn> = (0..12)
            .map(|n| Turn {
                prompt: n.to_string(),
                ..Turn::default()
            })
            .collect();
        let (latest, earlier) = split_turns(&turns);
        assert_eq!(latest.map(|(ix, _)| ix), Some(11));
        let ixs: Vec<usize> = earlier.iter().map(|(ix, _)| *ix).collect();
        assert_eq!(ixs, [10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0]);
        assert_eq!(split_turns(&[]).1.len(), 0);
    }
}
