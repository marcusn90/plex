//! A Claude panel's node (`Workspace::canvas_claude`): its header, last prompt and latest
//! answer or live work; its earlier turns as a deck of cards behind it that fans out into
//! bubbles above it on hover; its prompt box floating under it. The deck, bubbles and box are
//! overlays outside its rect: never part of its size or the layout.

use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gpui::{
    AnyElement, App, Context, Entity, Focusable, KeyDownEvent, MouseButton, ScrollHandle,
    ScrollWheelEvent, SharedString, Window, div, prelude::*, px, rems, rgb,
};

use super::{BASE_REM, CanvasView, Scaled, mix};
use crate::agent_hook::Status;
use crate::canvas::{self, Camera, ClaudeLevel, Item, Node, Rect};
use crate::icon::{Icon, icon, icon_button, spinner};
use crate::markdown::{self, Block};
use crate::markdown_view;
use crate::task_view::render_live;
use crate::text_input::{Changed, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::transcript::{self, Turn};
use crate::workspace::{ClaudeCard, Workspace, agent_status_dot};

/// How long a Claude node's bubbles stay fanned out once the pointer left it, its bubbles and
/// its box: long enough to move from the node to the bubbles.
pub const COLLAPSE: Duration = Duration::from_millis(250);

// The parts of a Claude node the pointer can be on (`ClaudeUi::hovered`).
const ON_NODE: u8 = 1;
const ON_BUBBLES: u8 = 2;
const ON_BOX: u8 = 4;

// How many of the turn's steps its live work lists, the latest last.
const STEPS_SHOWN: usize = 8;

// An answer's Markdown, parsed: (the turns it's in, its index, its blocks).
type Parsed = (Rc<Vec<Turn>>, usize, Rc<Vec<Block>>);

// A turn with its index in its session's turns.
type Numbered<'a> = (usize, &'a Turn);

/// A Claude node's state in the view, in memory only: what the pointer's on, whether its
/// bubbles are fanned out and which one is open, its prompt box and its scroll.
pub(super) struct ClaudeUi {
    hovered: u8,
    fanned: bool,
    // The open bubble, by its turn's index.
    open: Option<usize>,
    // Leaves so far: only the latest one's delay collapses it.
    leaves: usize,
    input: Entity<TextInput>,
    body: ScrollHandle,
    bubble: ScrollHandle,
    // The answer shown and its Markdown, parsed once per answer: (turns, index, blocks).
    parsed: Vec<Parsed>,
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
/// bubbles, newest first, `CLAUDE_BUBBLES` at most).
fn split_turns(turns: &[Turn]) -> (Option<Numbered<'_>>, Vec<Numbered<'_>>) {
    let latest = turns.len().checked_sub(1).map(|ix| (ix, &turns[ix]));
    let earlier = (turns.iter().enumerate().rev())
        .skip(1)
        .take(canvas::CLAUDE_BUBBLES)
        .collect();
    (latest, earlier)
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
        _ => format!("Answered · {} earlier", card.turns.len() - 1),
    }
}

impl CanvasView {
    /// Claude panel `id`'s state here, made the first time.
    fn claude_ui(&mut self, id: usize, cx: &mut Context<Self>) -> &mut ClaudeUi {
        self.claude.entry(id).or_insert_with(|| {
            let input = cx.new(|cx| TextInput::new(false, "Reply to Claude…", cx));
            // Drawn again as it's typed in: a `/` shows its note.
            let changed = cx.subscribe(&input, |_, _, _: &Changed, cx| cx.notify());
            ClaudeUi {
                hovered: 0,
                fanned: false,
                open: None,
                leaves: 0,
                input,
                body: ScrollHandle::new(),
                bubble: ScrollHandle::new(),
                parsed: Vec::new(),
                _changed: changed,
            }
        })
    }

    /// The pointer came onto (`hovered`) or left `part` of Claude node `id`: on it fans its
    /// bubbles out; off all of its parts, they collapse after `COLLAPSE` unless one is open.
    fn claude_hover(
        &mut self,
        id: usize,
        part: u8,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ui = self.claude_ui(id, cx);
        if hovered {
            ui.hovered |= part;
            ui.fanned = true;
            ui.leaves += 1;
            cx.notify();
            return;
        }
        ui.hovered &= !part;
        if ui.hovered != 0 {
            return;
        }
        ui.leaves += 1;
        let leave = ui.leaves;
        cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(COLLAPSE).await;
            let _ = this.update(cx, |this, cx| {
                let Some(ui) = this.claude.get_mut(&id) else {
                    return;
                };
                if ui.leaves == leave && ui.hovered == 0 && ui.open.is_none() {
                    ui.fanned = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Node `item`'s hover, when it's a Claude node (`more::hover_node`).
    pub(super) fn hover_claude_node(
        &mut self,
        item: &Item,
        hovered: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Item::Panel { id } = item
            && self.is_claude_node(*id, cx)
        {
            self.claude_hover(*id, ON_NODE, hovered, window, cx);
        }
    }

    /// Whether panel `id`'s node draws as a Claude node.
    pub(super) fn is_claude_node(&self, id: usize, cx: &App) -> bool {
        (self.workspace.upgrade()).is_some_and(|ws| ws.read(cx).is_claude_node(id))
    }

    /// Whether Claude node `id`'s bubbles are fanned out, and which one is open (tests).
    pub fn claude_fanned(&self, id: usize) -> (bool, Option<usize>) {
        self.claude
            .get(&id)
            .map_or((false, None), |ui| (ui.fanned, ui.open))
    }

    /// Esc on the canvas: closes the open bubble; false when none is.
    pub(super) fn claude_escape(&mut self, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        for ui in self.claude.values_mut() {
            if ui.open.take().is_some() {
                closed = true;
                ui.fanned = ui.hovered != 0;
            }
        }
        if closed {
            cx.notify();
        }
        closed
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

    /// Sends what's in Claude node `id`'s box to its terminal; a slash command stays there.
    fn claude_send(&mut self, id: usize, cx: &mut Context<Self>) {
        let input = self.claude_ui(id, cx).input.clone();
        let text = input.read(cx).text().trim().to_string();
        if text.is_empty() || text.starts_with('/') {
            return;
        }
        let mut sent = false;
        self.update_workspace(cx, |ws, cx| sent = ws.send_to_claude(id, &text, cx));
        if sent {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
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
        let status = match card.live.status {
            Some(Status::Working) => spinner(theme.agent_working).into_any_element(),
            Some(status) => {
                agent_status_dot(SharedString::from(format!("{prefix}-dot")), status, &theme)
                    .into_any_element()
            }
            None => div().flex_none().size(rems(0.5)).into_any_element(),
        };
        let status_selector = format!("{prefix}-status");
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(rems(canvas::CLAUDE_HEADER_H / BASE_REM))
            .child(status)
            .child(
                div()
                    .flex_none()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(rgb(theme.text_bright))
                    .child("Claude"),
            )
            .child(
                div()
                    .debug_selector(move || status_selector)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(match card.live.status {
                        Some(Status::NeedsPermission) => theme.agent_permission,
                        _ => theme.text_muted,
                    }))
                    .child(status_text(&card, SystemTime::now())),
            );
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
        let prompt = latest.map(|(_, turn)| {
            let selector = format!("{prefix}-prompt");
            let line = turn.prompt.lines().next().unwrap_or_default().to_string();
            div()
                .debug_selector(move || selector)
                .flex_none()
                .h(rems(canvas::CLAUDE_LINE_H / BASE_REM))
                .truncate()
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .child(format!("› {line}"))
        });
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
            self.render_claude_work(&prefix, &card, latest.map(|(_, turn)| turn), cx)
        } else if let Some((ix, _)) = answer {
            let blocks = self.claude_ui(id, cx).blocks(&card.turns, ix);
            render_answer(&blocks, &card.dir, &theme)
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
        root.children(prompt).child(body).into_any_element()
    }

    /// What Claude does this turn: what it works on, then its steps, done ones ticked off.
    fn render_claude_work(
        &self,
        prefix: &str,
        card: &ClaudeCard,
        turn: Option<&Turn>,
        cx: &App,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let steps = turn.map_or(&[][..], |turn| &turn.steps[..]);
        let steps = &steps[steps.len().saturating_sub(STEPS_SHOWN)..];
        let row = |mark: AnyElement, text: String, color: u32| {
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
        let steps_shown = steps.iter().map(|step| match step.done {
            true => row(check(), step.line.clone(), theme.text_muted),
            false => row(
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
                row(mark, line, theme.text_bright)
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

    /// Claude node `id`'s deck behind it at screen `(x, y)`, `zoom`, for its earlier turns:
    /// none while they're fanned out as bubbles. Drawn before the node, so under it.
    pub(super) fn render_claude_deck(
        &mut self,
        id: usize,
        rect: Rect,
        zoom: f32,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let fanned = self.claude.get(&id).is_some_and(|ui| ui.fanned);
        let earlier = (self.workspace.upgrade())
            .and_then(|ws| ws.read(cx).canvas_claude(id))
            .map_or(0, |card| card.turns.len().saturating_sub(1));
        if fanned {
            return Vec::new();
        }
        let deck = canvas::claude_deck(rect, earlier);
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

    /// The Claude nodes' bubbles (while fanned out) and prompt boxes (fanned out, or while
    /// typing in one), over every node.
    pub(super) fn render_claude_overlays(
        &mut self,
        workspace: &Entity<Workspace>,
        shown: &[Node],
        camera: &Camera,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut overlays = Vec::new();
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
            let ui = self.claude_ui(id, cx);
            let typing = ui.input.focus_handle(cx).is_focused(window);
            let fanned = ui.fanned;
            if fanned {
                overlays.extend(self.render_bubbles(id, node.rect(), &card, camera, cx));
            }
            if fanned || typing {
                overlays.extend(self.render_prompt_box(id, node.rect(), &card, camera, cx));
            }
        }
        overlays
    }

    /// Claude node `id`'s bubbles at node rect `rect` (world): one per earlier turn, its number
    /// and summary, newest nearest the node; the open one with its whole prompt and answer.
    fn render_bubbles(
        &mut self,
        id: usize,
        rect: Rect,
        card: &ClaudeCard,
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let (_, earlier) = split_turns(&card.turns);
        if earlier.is_empty() {
            return None;
        }
        let open = self.claude.get(&id).and_then(|ui| ui.open);
        let summaries: Vec<String> = (earlier.iter())
            .map(|(_, turn)| match turn.answer.as_deref() {
                Some(answer) => transcript::summary(answer),
                None => transcript::summary(&turn.prompt),
            })
            .collect();
        let chars: Vec<usize> = summaries.iter().map(|s| s.chars().count()).collect();
        let open_at = open.and_then(|open| earlier.iter().position(|(ix, _)| *ix == open));
        let bubbles = canvas::claude_bubbles(rect, &chars, open_at);
        // One area from the topmost bubble down to the node, so the pointer going from the
        // node up to a bubble stays on the node's parts.
        let top = bubbles.last().map_or(rect.y, |bubble| bubble.y);
        let area = Rect {
            x: rect.x,
            y: top,
            w: rect.w,
            h: rect.y - top,
        };
        let zoom = camera.zoom;
        let (ax, ay) = camera.to_screen((area.x, area.y));
        let mut children = Vec::new();
        for (((ix, turn), summary), bubble) in earlier.iter().zip(summaries).zip(&bubbles) {
            let (ix, n) = (*ix, ix + 1);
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
                            .child(format!("› {}", turn.prompt.lines().next().unwrap_or(""))),
                    )
                    .child(icon(Icon::ChevronDown).text_color(rgb(theme.text_muted)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_bubble(id, ix, cx);
                    }));
                let answer = match turn.answer {
                    Some(_) => render_answer(&blocks, &card.dir, &theme),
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
                            .child(turn.prompt.clone()),
                    )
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
                            .child(summary),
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
                .bg(rgb(theme.header))
                .text_size(rems(0.75))
                .when(!is_open, |this| {
                    this.cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.hover)))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_bubble(id, ix, cx);
                        }))
                })
                .child(Scaled {
                    rem: px(BASE_REM * zoom),
                    child: content,
                });
            children.push(place.child(bubble).into_any_element());
        }
        Some(
            div()
                .id(SharedString::from(format!("canvas-claude-{id}-bubbles")))
                .debug_selector(move || format!("canvas-claude-{id}-bubbles"))
                .absolute()
                .left(px(ax))
                .top(px(ay))
                .w(px(area.w * zoom))
                .h(px(area.h * zoom))
                .occlude()
                .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                    this.claude_hover(id, ON_BUBBLES, *hovered, window, cx)
                }))
                // Not a pan or a marquee of the canvas under it; the canvas keeps the focus, for
                // Esc.
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        cx.stop_propagation();
                        window.focus(&this.focus_handle);
                    }),
                )
                .children(children)
                .into_any_element(),
        )
    }

    /// Claude node `id`'s prompt box under node rect `rect` (world), and under it a note when
    /// its text is a slash command.
    fn render_prompt_box(
        &mut self,
        id: usize,
        rect: Rect,
        card: &ClaudeCard,
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let zoom = camera.zoom;
        let input = self.claude_ui(id, cx).input.clone();
        let placeholder = match card.live.status {
            Some(Status::Working) => "Queue a message…",
            _ => "Reply to Claude…",
        };
        input.update(cx, |input, cx| input.set_placeholder(placeholder, cx));
        let slash = input.read(cx).text().trim_start().starts_with('/');
        let place = canvas::claude_box(rect);
        let (x, y) = camera.to_screen((place.x, place.y));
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
                    "enter" => this.claude_send(id, cx),
                    "escape" => {
                        if !this.claude_escape(cx) {
                            window.focus(&this.focus_handle);
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }));
        let prompt_box = div()
            .id(SharedString::from(format!("canvas-claude-{id}-box")))
            .debug_selector(move || format!("canvas-claude-{id}-box"))
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(place.w * zoom))
            .h(px(place.h * zoom))
            .occlude()
            .on_hover(cx.listener(move |this, hovered: &bool, window, cx| {
                this.claude_hover(id, ON_BOX, *hovered, window, cx)
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .rounded_full()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .child(Scaled {
                rem: px(BASE_REM * zoom),
                child: div()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .pl(rems(0.875))
                    .pr(rems(0.375))
                    .child(field)
                    .child(send)
                    .into_any_element(),
            })
            .into_any_element();
        let mut shown = vec![prompt_box];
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
                .absolute()
                .left(px(x))
                .top(px(y + (place.h + 4.) * zoom))
                .w(px(place.w * zoom))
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
            shown.push(note);
        }
        shown
    }
}

/// An answer's Markdown blocks, its relative links against `dir`.
fn render_answer(blocks: &[Block], dir: &Path, theme: &Theme) -> AnyElement {
    // Web links open; a relative one would need a panel to open in.
    let open_file: markdown_view::OpenFile = Rc::new(|_, _| {});
    // Its blocks have their own padding: drawn as wide as the node's text.
    div()
        .mx(rems(-0.75))
        .flex()
        .flex_col()
        .children(
            (blocks.iter().enumerate())
                .map(|(ix, block)| markdown_view::render_block(ix, block, dir, &open_file, theme)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_view::Live;
    use std::path::PathBuf;

    fn card(status: Option<Status>, turns: usize, since: u64) -> ClaudeCard {
        ClaudeCard {
            dir: PathBuf::from("/x"),
            live: Live {
                status,
                ..Live::default()
            },
            working_since: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(since)),
            turns: Rc::new(vec![Turn::default(); turns]),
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
        assert_eq!(text(None, 1, 0), "Answered · 0 earlier");
        assert_eq!(text(None, 0, 0), "Ready");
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
        assert_eq!(ixs, [10, 9, 8, 7, 6, 5, 4, 3]);
        assert_eq!(split_turns(&[]).1.len(), 0);
    }
}
