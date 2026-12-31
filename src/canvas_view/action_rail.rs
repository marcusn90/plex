//! A node's action rail: a line down its right edge, a dot on it per action, always there
//! (amber while the node waits on the user). Pointed at, its actions fan out of their dots as
//! bubbles, one after another as a Claude node's earlier turns do: a waiting node's next steps
//! (`canvas_ports`), then its "⋮" menu's rows, grouped; `canvas::RAIL_SHOWN` at a time, the rest
//! scrolling, a hint saying how many more there are. A click on the rail keeps them out. The
//! bubbles overlay the canvas: never in a node's size or the layout.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Context, DispatchPhase, Entity, Focusable, Hitbox, HitboxBehavior,
    KeyDownEvent, MouseButton, MouseMoveEvent, Pixels, Point, ScrollWheelEvent, SharedString,
    TextRun, Window, canvas as paint, div, font, point, prelude::*, px, rems, rgb, rgba, size,
};

use super::ports::{DrawnPorts, PortKey, set_name, slug};
use super::{BASE_REM, CanvasView, MenuAction, Scaled, menu_items, mix, node_key};
use crate::FONT_FAMILY;
use crate::canvas::{self, Camera, Item, Node, Rect, Tween};
use crate::canvas_ports::{PortAct, PortKind};
use crate::icon::{Icon, icon_button};
use crate::task_view::TaskAction;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

/// How long a node's bubbles stay out once the pointer left its rail and them: long enough to
/// move from the rail onto them.
pub const RAIL_LINGER: Duration = Duration::from_millis(250);
/// How long the pointer stays on a rail before its bubbles fan out: passing over it on the way
/// across the canvas doesn't open them.
pub const RAIL_OPEN_DELAY: Duration = Duration::from_millis(250);
// How long its dots take to come out of its first one (its node pointed at or selected).
const DOTS_TIME: Duration = Duration::from_millis(220);
// How long the bubbles take to fan out (and back).
const FAN_TIME: Duration = Duration::from_millis(320);
// A held port's opacity: there, but nothing runs from it yet.
const HELD_OPACITY: f32 = 0.45;
// The "↓ 3 more" hint's height (world), over or under the bubbles' window.
const HINT_H: f32 = 18.;

/// How many of the bubbles at `targets` start above `top` (scrolled out over the window).
fn entries_before(targets: &[Rect], top: f32) -> usize {
    targets
        .iter()
        .take_while(|target| target.y < top - 0.5)
        .count()
}

/// What a node's action is about, as its rail groups the rest of its menu.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Group {
    Now,
    Open,
    Git,
    Manage,
    Danger,
}

impl Group {
    const ALL: [Group; 5] = [
        Group::Now,
        Group::Open,
        Group::Git,
        Group::Manage,
        Group::Danger,
    ];

    pub(super) fn label(self) -> &'static str {
        match self {
            Group::Now => "Now",
            Group::Open => "Open",
            Group::Git => "Git",
            Group::Manage => "Manage",
            Group::Danger => "Danger",
        }
    }
}

/// The group of a node's menu row `action`.
pub(super) fn group(action: MenuAction) -> Group {
    use MenuAction::*;
    match action {
        Task(TaskAction::Edit | TaskAction::Archive | TaskAction::Unarchive) => Group::Manage,
        Task(TaskAction::Finish | TaskAction::FinishChain | TaskAction::Delete) => Group::Danger,
        Task(_) | AskAgent | AskLead | Ask | AskBase(_) | ClaudeCompact => Group::Now,
        ClaudeClear => Group::Danger,
        Lead | TaskDiff | TaskReview | TaskWalkthrough(_) | TaskPanel | ViewChain | ChainPanel
        | Claude | ClaudeRaw(_) | Open(_) | PrNodes | TrackedPanel | PrPanel | GitHub
        | Walkthrough => Group::Open,
        Pull | PullAll | Update | Split | PrRun(_) | NewWorktree => Group::Git,
        ShowAgents(_) | SelectRelated | ResetLayout | Focus | Remove | Close | MakeTask
        | Untrack | CopyText => Group::Manage,
        RemoveWorktree | RemoveRepo | RemoveRepoWorktree(_) => Group::Danger,
    }
}

/// The placeholder of the box a text action opens in place; `None` for the others.
pub(super) fn text_box(action: MenuAction) -> Option<&'static str> {
    match action {
        MenuAction::AskAgent => Some("What should it do?"),
        MenuAction::AskLead => Some("A note for the lead"),
        _ => None,
    }
}

/// Rows' labels by group, as `CanvasView::rail_list` says them.
pub type LabelGroups = Vec<(&'static str, Vec<String>)>;

/// A menu row: (selector name, label, action).
pub(super) type Row = (String, String, MenuAction);

/// `rows` grouped in `Group::ALL`'s order, each keeping theirs; a group with none left out.
pub(super) fn grouped(rows: &[Row]) -> Vec<(Group, Vec<Row>)> {
    (Group::ALL.into_iter())
        .map(|g| {
            let rows: Vec<Row> = (rows.iter())
                .filter(|(_, _, action)| group(*action) == g)
                .cloned()
                .collect();
            (g, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

/// One of a rail's bubbles (or the labels between them).
#[derive(Clone, Debug, PartialEq)]
enum Bit {
    // Its waiting set's label, "or" over the alternatives, a group's heading.
    Label(String),
    // Its waiting set's port, by its index there.
    Port(usize),
    Row(Group, Row),
    // A text action's open box: the node whose action it is, the action.
    Ask(Item, MenuAction),
}

/// The bubbles of a node with `rows` in its menu and its waiting `set` of ports, if any: first
/// the ports (label, "or" over the alternatives), then the rows, grouped; `ask` an open text
/// action's box (of its own row, or of `ask`'s node, first).
fn entries(
    rows: Vec<Row>,
    set: Option<&DrawnPorts>,
    ask: Option<(&Item, MenuAction)>,
    item: &Item,
) -> Vec<Bit> {
    let mut all = Vec::new();
    if let Some(d) = set {
        all.push(Bit::Label(match d.held {
            true => format!("{} · once done working", d.ports.label),
            false => d.ports.label.clone(),
        }));
        let mut or = false;
        for (ix, port) in d.ports.ports.iter().enumerate() {
            if port.kind == PortKind::Alternative && !or {
                or = true;
                all.push(Bit::Label("or".into()));
            }
            all.push(Bit::Port(ix));
        }
    }
    for (g, rows) in grouped(&rows) {
        all.push(Bit::Label(g.label().into()));
        all.extend(rows.into_iter().map(|row| Bit::Row(g, row)));
    }
    if let Some((on, action)) = ask {
        let own = (all.iter_mut())
            .find(|bit| matches!(bit, Bit::Row(_, (_, _, a)) if *a == action && on == item));
        match own {
            Some(bit) => *bit = Bit::Ask(on.clone(), action),
            // Another node's (an agent's from its task's node): first.
            None => {
                let at = usize::from(matches!(all.first(), Some(Bit::Label(_))));
                all.insert(at, Bit::Ask(on.clone(), action));
            }
        }
    }
    all
}

/// A node's rail in the view, in memory: whether its bubbles are out, whether the pointer's on
/// its rail or bubbles, their move and scroll, an open text action's box.
pub(super) struct RailUi {
    out: bool,
    on: bool,
    // Leaves so far: only the latest one's delay folds it back. Visits so far: only the
    // latest one's delay fans it out.
    leaves: usize,
    visits: usize,
    // Its dots out of its first one: one at rest, `canvas::rail_shown`'s while its node is
    // pointed at or selected.
    dots: Tween,
    // Kept out (a click on its rail, Tab): the pointer leaving doesn't fold it.
    pinned: bool,
    // Folded back by an action run from it: it opens again once the pointer left and came back.
    rested: bool,
    fan: Tween,
    // How far its bubbles are scrolled (world), and how far they can be, as last drawn.
    scroll: f32,
    max_scroll: f32,
    ask: Option<(Item, MenuAction, Entity<TextInput>)>,
    // Its rail's hitbox as last drawn (a node on top keeps the pointer off it), and its
    // bubbles' area (window) while out.
    hit: Rc<RefCell<Option<Hitbox>>>,
    area: Option<Bounds<Pixels>>,
}

impl RailUi {
    fn new() -> Self {
        RailUi {
            out: false,
            on: false,
            leaves: 0,
            visits: 0,
            dots: Tween::new(DOTS_TIME),
            pinned: false,
            rested: false,
            fan: Tween::new(FAN_TIME),
            scroll: 0.,
            max_scroll: 0.,
            ask: None,
            hit: Rc::default(),
            area: None,
        }
    }

    /// Whether the focus is in its text action's box.
    fn asking(&self, window: &Window, cx: &App) -> bool {
        (self.ask.as_ref()).is_some_and(|(_, _, input)| input.focus_handle(cx).is_focused(window))
    }
}

/// The rails' states by node.
pub(super) type Rails = HashMap<Item, RailUi>;

// What a bubble's width takes besides its text (world, at 16 px a rem): its padding and
// border; the gap between its parts; a chip's padding.
const BUBBLE_PAD: f32 = 2. * 12. + 2.;
const BUBBLE_GAP: f32 = 8.;
const CHIP_PAD: f32 = 2. * 5.6;
// Its text's sizes (world): a bubble's title, its "what" and a chip's, a label's.
const TITLE_SIZE: f32 = 13.;
const WHAT_SIZE: f32 = 11.5;
const SMALL_SIZE: f32 = 11.;

/// How wide `text` is at `size` (world) in the canvas' font.
fn text_w(text: &str, size: f32, window: &Window) -> f32 {
    let run = TextRun {
        len: text.len(),
        font: font(FONT_FAMILY),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = (window.text_system()).shape_line(text.to_string().into(), px(size), &[run], None);
    f32::from(line.width)
}

/// Bubble `bit`'s width (world) for its text as drawn, its padding and chips; at most
/// `canvas::RAIL_BUBBLE_MAX_W`, its text cut past it.
fn bubble_w(bit: &Bit, set: Option<&DrawnPorts>, focused: bool, window: &Window) -> f32 {
    // A pixel to spare, so a text measured just right never wraps or clips.
    let w = 1.
        + match bit {
            Bit::Label(text) => 4. + text_w(text, SMALL_SIZE, window),
            Bit::Port(ix) => (set.and_then(|d| d.ports.ports.get(*ix))).map_or(0., |port| {
                let what = (port.what.as_ref())
                    .map_or(0., |what| BUBBLE_GAP + text_w(what, WHAT_SIZE, window));
                let enter = match focused && port.kind == PortKind::Suggested {
                    true => BUBBLE_GAP + CHIP_PAD + text_w("↵", SMALL_SIZE, window),
                    false => 0.,
                };
                BUBBLE_PAD + text_w(&port.title, TITLE_SIZE, window) + what + enter
            }),
            Bit::Row(_, (_, label, _)) => BUBBLE_PAD + text_w(label, TITLE_SIZE, window),
            Bit::Ask(..) => canvas::RAIL_BOX_W,
        };
    w.min(canvas::RAIL_BUBBLE_MAX_W)
}

impl CanvasView {
    /// Whether node `node` has a rail: any but a plain panel's (it has its header's buttons) and
    /// a trail node.
    fn has_rail(&self, node: &Node, cx: &App) -> bool {
        match node.item {
            _ if node.trail => false,
            Item::Panel { id } => self.is_claude_node(id, cx),
            _ => true,
        }
    }

    /// Node `item`'s bubbles, in order.
    fn rail_entries(&self, ws: &Workspace, item: &Item, cx: &App) -> Vec<Bit> {
        let set = (self.drawn_ports.iter()).find(|d| d.ports.node == *item);
        let ui = self.rails.get(item);
        let ask = (ui.and_then(|ui| ui.ask.as_ref())).map(|(on, action, _)| (on, *action));
        entries(self.rail_rows(ws, item, cx), set, ask, item)
    }

    /// Node `item`'s "⋮" menu rows its rail offers: not a Claude node's Clear / Compact
    /// context, its header's buttons.
    fn rail_rows(&self, ws: &Workspace, item: &Item, cx: &App) -> Vec<Row> {
        let mut rows = menu_items(ws, item, true, &self.moved, cx).unwrap_or_default();
        rows.retain(|(_, _, action)| {
            !matches!(action, MenuAction::ClaudeClear | MenuAction::ClaudeCompact)
        });
        rows
    }

    /// Node `item`'s waiting set of ports as drawn.
    fn rail_set(&self, item: &Item) -> Option<&DrawnPorts> {
        (self.drawn_ports.iter()).find(|d| d.ports.node == *item)
    }

    /// The color of the dot of bubble `bit` of node `item`.
    fn dot_color(&self, item: &Item, bit: &Bit, theme: &Theme) -> u32 {
        match bit {
            Bit::Port(ix) => {
                let port = (self.rail_set(item)).and_then(|d| d.ports.ports.get(*ix));
                match port {
                    Some(port) if port.question => theme.agent_permission,
                    Some(port) if port.loses_work => theme.error,
                    Some(port) if port.kind == PortKind::Suggested => theme.accent,
                    Some(port) if port.kind == PortKind::Alternative => theme.border,
                    _ => theme.text_muted,
                }
            }
            Bit::Row(Group::Danger, _) => theme.error,
            Bit::Ask(..) => theme.accent,
            _ => theme.text_muted,
        }
    }

    /// Node `item`'s rail by its card at `rect` (world, as drawn) at `zoom`, placed in its
    /// frame: its line, its dots (one at rest; `canvas::rail_shown`'s, sliding out of it, while
    /// its node is pointed at or selected; hidden while its bubbles are out), its hitbox; a
    /// click keeps its bubbles out (or lets them fold again).
    pub(super) fn render_rail(
        &mut self,
        node: &Node,
        rect: Rect,
        zoom: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.has_rail(node, cx) {
            return None;
        }
        let workspace = self.workspace.upgrade()?;
        let item = node.item.clone();
        let entries = self.rail_entries(workspace.read(cx), &item, cx);
        if entries.is_empty() {
            return None;
        }
        let theme = Theme::get(cx);
        let key = node_key(&item);
        let firsts: Vec<&Bit> = (entries.iter())
            .filter(|bit| !matches!(bit, Bit::Label(_)))
            .collect();
        let set = self.rail_set(&item);
        let waiting = set.is_some_and(|d| !d.held);
        let selected = workspace.read(cx).canvas_selection().contains(&item);
        let hovered = self.node_hover.as_ref() == Some(&item);
        let ui = self.rails.entry(item.clone()).or_insert_with(RailUi::new);
        let now = Instant::now();
        let out = ui.fan.linear(now) > 0.;
        ui.dots.set(hovered || selected || ui.on || ui.out, now);
        if ui.dots.moving(now) {
            window.request_animation_frame();
        }
        let spread = ui.dots.value(now);
        let hit = ui.hit.clone();
        let line = canvas::rail_line(rect);
        let left = (line.x + 1. - canvas::RAIL_HIT_W / 2. - rect.x) * zoom;
        let line_color = match waiting {
            true => theme.agent_permission,
            false => theme.border,
        };
        // Those past the line's end sit on its last place: drawn once. At rest only the first;
        // the others slide down out of it, fading in.
        let mut places = canvas::rail_dot_places(rect, firsts.len());
        places.dedup_by(|(_, dot), (_, before)| dot.y == before.y);
        let first = places.first().map_or(0., |(_, dot)| dot.y);
        let dots = (places.into_iter().enumerate())
            .filter(|(k, _)| !out && (*k == 0 || spread > 0.))
            .filter_map(|(k, (ix, dot))| {
                let color = self.dot_color(&item, firsts.get(ix)?, &theme);
                let selector = format!("canvas-rail-{key}-dot-{k}");
                let y = first + (dot.y - first) * spread;
                Some(
                    div()
                        .debug_selector(move || selector)
                        .absolute()
                        .left(px((dot.x - rect.x) * zoom - left))
                        .top(px((y - rect.y) * zoom))
                        .size(px(dot.w * zoom))
                        .rounded_full()
                        .bg(rgb(color))
                        .opacity(if k == 0 { 1. } else { spread })
                        .into_any_element(),
                )
            })
            .collect::<Vec<_>>();
        let selector = format!("canvas-rail-{key}");
        let rail = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .absolute()
            .left(px(left))
            .top_0()
            .h(px(rect.h * zoom))
            .w(px(canvas::RAIL_HIT_W * zoom))
            .cursor_pointer()
            .child(
                div()
                    .absolute()
                    .left(px((canvas::RAIL_HIT_W / 2. - 1.) * zoom))
                    .top(px((line.y - rect.y) * zoom))
                    .w(px((line.w * zoom).max(1.)))
                    .h(px(line.h * zoom))
                    .rounded_full()
                    .bg(rgba((line_color << 8) | if waiting { 0xcc } else { 0xff })),
            )
            .children(dots)
            .child(
                paint(
                    move |bounds, window, _| {
                        *hit.borrow_mut() =
                            Some(window.insert_hitbox(bounds, HitboxBehavior::Normal));
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .size_full(),
            )
            // Not a press on its node or the canvas under it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let ui = this.rails.entry(item.clone()).or_insert_with(RailUi::new);
                ui.pinned = !(ui.pinned && ui.out);
                ui.out = true;
                ui.rested = false;
                cx.notify();
            }));
        Some(rail.into_any_element())
    }

    /// The pointer moved to `at` (window): on a rail (as its hitbox says) or its bubbles, they
    /// fan out; off them all, they fold back after `RAIL_LINGER`, unless its box is typed in or
    /// it's kept out.
    fn rail_pointer(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let mut left = Vec::new();
        let mut came = Vec::new();
        for (item, ui) in self.rails.iter_mut() {
            let on_rail = (ui.hit.borrow().as_ref()).is_some_and(|hit| hit.is_hovered(window));
            let on = on_rail || ui.area.is_some_and(|area| area.contains(&at));
            let was = ui.on;
            ui.on = on;
            if on {
                ui.leaves += 1;
                // Out once it stayed `RAIL_OPEN_DELAY`; its dots come out meanwhile.
                if !was {
                    ui.visits += 1;
                    came.push((item.clone(), ui.visits));
                    cx.notify();
                }
            } else if was {
                ui.rested = false;
                left.push((item.clone(), ui.leaves));
            }
        }
        for (item, visit) in came {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(RAIL_OPEN_DELAY).await;
                let _ = this.update(cx, |this, cx| {
                    let Some(ui) = this.rails.get_mut(&item) else {
                        return;
                    };
                    if ui.on && ui.visits == visit && !ui.rested && !ui.out {
                        ui.out = true;
                        ui.scroll = 0.;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        for (item, leave) in left {
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(RAIL_LINGER).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    let typing = this.rail_typing(&item, window, cx);
                    let Some(ui) = this.rails.get_mut(&item) else {
                        return;
                    };
                    if ui.leaves == leave && !ui.on && !ui.pinned && !typing {
                        ui.out = false;
                        ui.ask = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// Whether node `item`'s rail has a box typed in: its text action's, or a text port's.
    fn rail_typing(&self, item: &Item, window: &Window, cx: &App) -> bool {
        let asking = (self.rails.get(item)).is_some_and(|ui| ui.asking(window, cx));
        let port = (self.port_input.as_ref()).is_some_and(|open| {
            self.rail_set(item)
                .is_some_and(|d| d.task == open.task && d.set == open.set)
                && open.input.focus_handle(cx).is_focused(window)
        });
        asking || port
    }

    /// Folds every rail back (Esc, a click on the canvas); true when one was out.
    pub(super) fn close_rails(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut closed = false;
        for ui in self.rails.values_mut() {
            closed |= ui.out;
            ui.out = false;
            ui.pinned = false;
            ui.ask = None;
        }
        if closed {
            window.focus(&self.focus_handle);
            cx.notify();
        }
        closed
    }

    /// Folds node `item`'s rail back after one of its actions ran: it stays folded while the
    /// pointer's still on it.
    fn rest_rail(&mut self, item: &Item, cx: &mut Context<Self>) {
        if let Some(ui) = self.rails.get_mut(item) {
            ui.out = false;
            ui.pinned = false;
            ui.ask = None;
            ui.rested = ui.on;
        }
        cx.notify();
    }

    /// Fans out node `on`'s bubbles, kept out (`pinned`: till Esc or an action).
    fn open_rail(&mut self, on: &Item, pinned: bool, cx: &mut Context<Self>) {
        let ui = self.rails.entry(on.clone()).or_insert_with(RailUi::new);
        ui.out = true;
        ui.pinned |= pinned;
        ui.rested = false;
        cx.notify();
    }

    /// Tab: the bubbles of the rail pointed at, else of the focused task's waiting node with
    /// the suggested port (else its first), kept out.
    pub(super) fn tab_into_rail(&mut self, cx: &mut Context<Self>) {
        let pointed = (self.rails.iter())
            .find(|(_, ui)| ui.on)
            .map(|(item, _)| item.clone());
        let on = pointed.or_else(|| {
            let focused = || self.drawn_ports.iter().filter(|d| d.focused);
            (focused().find(|d| d.ports.suggested().is_some()))
                .or_else(|| focused().next())
                .map(|d| d.ports.node.clone())
        });
        if let Some(on) = on {
            self.open_rail(&on, true, cx);
        }
    }

    /// Text action `action` of node `item`'s menu (opened on node `on`): its box on `on`'s rail,
    /// out, focused.
    pub(super) fn open_rail_ask(
        &mut self,
        on: Item,
        item: Item,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(placeholder) = text_box(action) else {
            return;
        };
        self.menu = None;
        let input = cx.new(|cx| TextInput::new(false, placeholder, cx));
        window.focus(&input.focus_handle(cx));
        self.open_rail(&on, false, cx);
        if let Some(ui) = self.rails.get_mut(&on) {
            ui.ask = Some((item, action, input));
        }
    }

    /// Picks menu row `action` of node `item` from its rail: a text action opens its box, the
    /// others run as the "⋮" menu runs them.
    fn pick_rail_row(
        &mut self,
        item: &Item,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if text_box(action).is_some() {
            self.open_rail_ask(item.clone(), item.clone(), action, window, cx);
            return;
        }
        self.rest_rail(item, cx);
        self.run_from(item.clone(), item, action, window, cx);
    }

    /// Enter in node `on`'s text action's box: sends it, unless it's empty.
    fn send_rail_ask(&mut self, on: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let Some((item, action, input)) = (self.rails.get(on)).and_then(|ui| ui.ask.clone()) else {
            return;
        };
        let text = input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.rest_rail(on, cx);
        window.focus(&self.focus_handle);
        self.run_text(&item, action, text, window, cx);
    }

    /// Sends text action `action` of node `item` with `text`.
    fn run_text(
        &mut self,
        item: &Item,
        action: MenuAction,
        text: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.update_workspace(cx, |ws, cx| match (item, action) {
            (Item::Agent { worktree }, MenuAction::AskAgent) => {
                ws.ask_agent(worktree, text, window, cx)
            }
            (Item::Task { id } | Item::Lead { task: id }, MenuAction::AskLead) => {
                ws.canvas_ask_lead(id, &text, cx)
            }
            _ => {}
        });
    }

    /// The rails' bubbles that are out (and sliding back), over every node, each sliding out
    /// of its dot, its text fading in, in a window `canvas::RAIL_SHOWN` tall that scrolls the
    /// rest, with a hint over / under it of how many more; and the pointer's tracker.
    pub(super) fn render_rails(
        &mut self,
        workspace: &Entity<Workspace>,
        shown: &[Node],
        camera: &Camera,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let now = Instant::now();
        let origin = workspace.read(cx).canvas_bounds().get().origin;
        let zoom = camera.zoom;
        // What's on screen (world): the bubbles stay in it.
        let screen = workspace.read(cx).canvas_bounds().get().size;
        let (vx, vy) = camera.to_world((0., 0.));
        let view = Rect {
            x: vx,
            y: vy,
            w: f32::from(screen.width) / zoom,
            h: f32::from(screen.height) / zoom,
        };
        let mut overlays = Vec::new();
        self.drawn_rails.clear();
        // A node gone: its rail too.
        let on_canvas: Vec<Item> = shown.iter().map(|node| node.item.clone()).collect();
        self.rails.retain(|item, _| on_canvas.contains(item));
        for node in shown {
            if !self.has_rail(node, cx) {
                continue;
            }
            let item = node.item.clone();
            self.drawn_rails.push(item.clone());
            let Some(ui) = self.rails.get_mut(&item) else {
                continue;
            };
            ui.fan.set(ui.out, now);
            if ui.fan.moving(now) {
                window.request_animation_frame();
            }
            let fan = ui.fan.linear(now);
            if fan <= 0. {
                ui.area = None;
                continue;
            }
            let rect = self.drawn_rect(node);
            let entries = self.rail_entries(workspace.read(cx), &item, cx);
            let set = self.rail_set(&item);
            let focused = set.is_some_and(|d| d.focused && !d.held);
            let boxed = |bit: &Bit| match bit {
                Bit::Ask(..) => true,
                Bit::Port(ix) => self.port_open(set, *ix),
                _ => false,
            };
            let sizes: Vec<(f32, f32)> = (entries.iter())
                .map(|bit| match bit {
                    Bit::Label(_) => (bubble_w(bit, set, focused, window), canvas::RAIL_LABEL_H),
                    _ if boxed(bit) => (canvas::RAIL_BOX_W, canvas::RAIL_BOX_H),
                    _ => (bubble_w(bit, set, focused, window), canvas::RAIL_BUBBLE_H),
                })
                .collect();
            let targets = canvas::rail_bubbles(rect, &sizes, view);
            let Some(top) = targets.first().map(|target| target.y) else {
                continue;
            };
            let bottom = targets.last().map_or(top, |target| target.y + target.h);
            let window_h = (bottom - top).min(canvas::RAIL_WINDOW_H);
            // An open box scrolled into the window.
            let open_box = (entries.iter().zip(&targets)).find(|(bit, _)| boxed(bit));
            let open_box = open_box.map(|(_, target)| *target);
            let Some(ui) = self.rails.get_mut(&item) else {
                continue;
            };
            ui.max_scroll = (bottom - top - window_h).max(0.);
            if let Some(target) = open_box {
                let (from, to) = (target.y - top, target.y + target.h - top);
                ui.scroll = ui.scroll.min(from).max(to - window_h);
            }
            ui.scroll = ui.scroll.clamp(0., ui.max_scroll);
            let scroll = ui.scroll;
            let dots = canvas::rail_dots(rect, entries.len());
            let line = canvas::rail_line(rect);
            let right = (targets.iter()).map(|t| t.x + t.w).fold(line.x, f32::max);
            // The window: from the rail (the dots they grow out of) to the widest bubble.
            let win = Rect {
                x: line.x - canvas::RAIL_DOT,
                y: top,
                w: right - line.x + canvas::RAIL_DOT,
                h: window_h,
            };
            let mut bubbles = Vec::new();
            let mut dot = 0;
            let (mut above, mut below) = (0, 0);
            for (ord, (bit, to)) in entries.iter().zip(&targets).enumerate() {
                let label = matches!(bit, Bit::Label(_));
                let to = Rect {
                    y: to.y - scroll,
                    ..*to
                };
                if !label {
                    if to.y < win.y - 0.5 {
                        above += 1;
                    } else if to.y + to.h > win.y + win.h + 0.5 {
                        below += 1;
                    }
                }
                let from = match label {
                    true => to,
                    false => {
                        dot += 1;
                        dots.get(dot - 1).copied().unwrap_or(to)
                    }
                };
                // Those in the window one after another, the ones scrolled out of it with them.
                let shown_ord = ord.saturating_sub(entries_before(&targets, top + scroll));
                let t = canvas::stagger(fan, shown_ord, canvas::RAIL_STAGGERED);
                if t <= 0. {
                    continue;
                }
                let at = match label {
                    true => to,
                    false => from.lerp(to, t),
                };
                if let Some(element) = self.render_bubble(&item, bit, at, win, t, zoom, window, cx)
                {
                    bubbles.push(element);
                }
            }
            let key = node_key(&item);
            let (x, y) = camera.to_screen((win.x, win.y));
            let wheel_item = item.clone();
            let list_selector = format!("canvas-rail-{key}-list");
            overlays.push(
                div()
                    .id(SharedString::from(list_selector.clone()))
                    .debug_selector(move || list_selector)
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(win.w * zoom))
                    .h(px(win.h * zoom))
                    .overflow_hidden()
                    // The wheel scrolls its bubbles while there are more than show; else it
                    // pans the canvas.
                    .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                        let zooming = event.modifiers.platform || event.modifiers.control;
                        let Some(ui) = this.rails.get_mut(&wheel_item) else {
                            return;
                        };
                        if zooming || ui.max_scroll <= 0. {
                            return;
                        }
                        cx.stop_propagation();
                        let dy = f32::from(event.delta.pixel_delta(px(16.)).y) / zoom;
                        ui.scroll = (ui.scroll - dy).clamp(0., ui.max_scroll);
                        cx.notify();
                    }))
                    .children(bubbles)
                    .into_any_element(),
            );
            let theme = Theme::get(cx);
            let mut area = win;
            // How many more there are, over and under the window: scroll to see them.
            for (count, over) in [(above, true), (below, false)] {
                if count == 0 {
                    continue;
                }
                let hint = Rect {
                    y: match over {
                        true => win.y - HINT_H,
                        false => win.y + win.h,
                    },
                    h: HINT_H,
                    ..win
                };
                area = canvas::bounds([area, hint]).unwrap_or(area);
                let (hx, hy) = camera.to_screen((hint.x + canvas::RAIL_DOT, hint.y));
                let (text, name) = match over {
                    true => (format!("↑ {count} above · scroll"), "above"),
                    false => (format!("↓ {count} more · scroll"), "below"),
                };
                let selector = format!("canvas-rail-{key}-{name}");
                overlays.push(
                    div()
                        .debug_selector(move || selector)
                        .absolute()
                        .left(px(hx))
                        .top(px(hy))
                        .h(px(HINT_H * zoom))
                        .flex()
                        .items_center()
                        .opacity(canvas::ease_out(fan))
                        .child(Scaled {
                            rem: px(BASE_REM * zoom),
                            child: div()
                                .pl(rems(0.75))
                                .text_size(rems(0.6875))
                                .text_color(rgb(theme.text_muted))
                                .whitespace_nowrap()
                                .child(text)
                                .into_any_element(),
                        })
                        .into_any_element(),
                );
            }
            if let Some(ui) = self.rails.get_mut(&item) {
                let (x, y) = camera.to_screen((area.x, area.y));
                ui.area = Some(Bounds {
                    origin: origin + point(px(x), px(y)),
                    size: size(px(area.w * zoom), px(area.h * zoom)),
                });
            }
        }
        overlays.push(self.rail_pointer_tracker(cx));
        overlays
    }

    /// Whether port `ix` of `set` has its text box open.
    fn port_open(&self, set: Option<&DrawnPorts>, ix: usize) -> bool {
        let (Some(d), Some(open)) = (set, self.port_input.as_ref()) else {
            return false;
        };
        let title = d.ports.ports.get(ix).map(|port| &port.title);
        !d.held
            && open.task == d.task
            && open.set == d.set
            && open.port == ix
            && title == Some(&open.title)
    }

    /// Bubble `bit` of node `item`'s rail at `at` (world) in its window `win`, `t` of the way
    /// out (its text fading in).
    #[allow(clippy::too_many_arguments)]
    fn render_bubble(
        &mut self,
        item: &Item,
        bit: &Bit,
        at: Rect,
        win: Rect,
        t: f32,
        zoom: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let key = node_key(item);
        let (x, y) = ((at.x - win.x) * zoom, (at.y - win.y) * zoom);
        let shell = |selector: String| {
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .absolute()
                .left(px(x))
                .top(px(y))
                .w(px(at.w * zoom))
                .h(px(at.h * zoom))
                // Not a press on the canvas or a node under it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let scaled = |child: AnyElement| Scaled {
            rem: px(BASE_REM * zoom),
            child,
        };
        // A pill growing out of its dot, its text fading in as it gets there.
        let pill = |bg: u32, border: u32, text: u32| {
            div()
                .size_full()
                .flex()
                .items_center()
                .gap_2()
                .px(rems(0.75))
                .overflow_hidden()
                .rounded_full()
                .border_1()
                .border_color(rgb(border))
                .bg(rgb(bg))
                .text_color(rgb(text))
                .text_size(rems(0.8125))
                .whitespace_nowrap()
        };
        let chip = |text: String, color: u32| {
            div()
                .flex_none()
                .px(rems(0.35))
                .rounded(rems(0.25))
                .bg(rgba((color << 8) | 0x26))
                .text_size(rems(0.6875))
                .child(text)
        };
        let element = match bit {
            Bit::Label(text) => {
                let selector = match self.rail_set(item) {
                    Some(d) if text == &d.ports.label || text.starts_with(&d.ports.label) => {
                        format!("canvas-ports-{}-label", set_name(&d.task, d.set))
                    }
                    _ => format!("canvas-more-{key}-group-{}", text.to_lowercase()),
                };
                shell(selector)
                    .flex()
                    .items_end()
                    .opacity(t)
                    .child(scaled(
                        div()
                            .pl(rems(0.25))
                            .truncate()
                            .text_size(rems(0.6875))
                            .text_color(rgb(theme.text_muted))
                            .child(text.clone())
                            .into_any_element(),
                    ))
                    .into_any_element()
            }
            Bit::Port(ix) => {
                let d = self.rail_set(item)?;
                let port = d.ports.ports.get(*ix)?.clone();
                let (task, set, held, focused) = (d.task.clone(), d.set, d.held, d.focused);
                let selector =
                    format!("canvas-port-{}-{}", set_name(&task, set), slug(&port.title));
                let port_key: PortKey = (task.clone(), set, *ix);
                if self.port_open(Some(d), *ix) {
                    let input = self.port_input.as_ref()?.input.clone();
                    let content = self.render_port_input(&selector, port_key, input, cx);
                    return Some(
                        shell(format!("{selector}-box"))
                            .child(scaled(content))
                            .into_any_element(),
                    );
                }
                let busy = match &port.act {
                    PortAct::Merge(worktree, _)
                    | PortAct::ClosePr(worktree, _)
                    | PortAct::Reopen(worktree, _) => (self.workspace.upgrade())
                        .is_some_and(|ws| ws.read(cx).canvas_pr_busy(worktree)),
                    _ => false,
                };
                let (bg, border, text) = match port.kind {
                    PortKind::Suggested if port.question => (
                        mix(theme.canvas_port, theme.agent_permission, 0.3),
                        theme.agent_permission,
                        theme.text,
                    ),
                    PortKind::Suggested => (theme.button, theme.accent, theme.text),
                    _ if port.question => (
                        mix(theme.canvas_port, theme.agent_permission, 0.12),
                        mix(theme.border, theme.agent_permission, 0.6),
                        theme.text,
                    ),
                    _ if port.loses_work => (theme.canvas_port, theme.border, theme.error),
                    PortKind::Alternative => (theme.background, theme.border, theme.text_muted),
                    PortKind::Normal => (theme.canvas_port, theme.border, theme.text),
                };
                let what = match busy {
                    true => Some("on GitHub…".to_string()),
                    false => port.what.clone(),
                };
                let enter = (focused && !held && port.kind == PortKind::Suggested)
                    .then(|| chip("↵".into(), text));
                let working = busy || held;
                let content = pill(bg, border, text)
                    .when(!working, |this| {
                        this.cursor_pointer().hover(|style| {
                            style.border_color(rgb(if port.loses_work {
                                theme.danger_hover
                            } else {
                                theme.accent_hover
                            }))
                        })
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap_2()
                            .opacity(t)
                            .child(div().flex_none().child(port.title.clone()))
                            .children(what.map(|what| {
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(rems(0.71875))
                                    .text_color(rgba((text << 8) | 0xaa))
                                    .child(what)
                            })),
                    )
                    .children(enter.map(|enter| enter.opacity(t)))
                    .into_any_element();
                let (hover_key, click_key) = (port_key.clone(), port_key);
                let close = item.clone();
                shell(selector)
                    .child(scaled(content))
                    .when(held, |this| {
                        this.opacity(HELD_OPACITY)
                            .tooltip(Tooltip::text("Waits until the lead and agents are done"))
                    })
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.port_hover = Some(hover_key.clone());
                        } else if this.port_hover.as_ref() == Some(&hover_key) {
                            this.port_hover = None;
                        }
                        cx.notify();
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        if held {
                            return;
                        }
                        let text = (this.rail_set(&close))
                            .and_then(|d| d.ports.ports.get(click_key.2))
                            .is_some_and(|port| port.input.is_some());
                        if !text {
                            this.rest_rail(&close, cx);
                        }
                        this.pick_port(click_key.clone(), window, cx);
                    }))
                    .into_any_element()
            }
            Bit::Row(g, (name, label, action)) => {
                let danger = *g == Group::Danger;
                let (action, on) = (*action, item.clone());
                let content = pill(
                    theme.canvas_port,
                    theme.border,
                    if danger { theme.error } else { theme.text },
                )
                .cursor_pointer()
                .hover(|style| {
                    style.border_color(rgb(if danger {
                        theme.danger_hover
                    } else {
                        theme.accent_hover
                    }))
                })
                // As wide as its label (the bubble's measured to fit it): a test sees it fit.
                .child({
                    let selector = format!("canvas-more-{key}-{name}-text");
                    div()
                        .debug_selector(move || selector)
                        .flex_none()
                        .opacity(t)
                        .child(label.clone())
                })
                .into_any_element();
                shell(format!("canvas-more-{key}-{name}"))
                    .child(scaled(content))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.pick_rail_row(&on, action, window, cx);
                    }))
                    .into_any_element()
            }
            Bit::Ask(of, action) => {
                let name = (self.workspace.upgrade())
                    .and_then(|ws| menu_items(ws.read(cx), of, true, &self.moved, cx))
                    .and_then(|rows| rows.into_iter().find(|(_, _, a)| a == action))
                    .map_or_else(|| "ask".to_string(), |(name, ..)| name);
                let selector = format!("canvas-more-{key}-{name}");
                let input = (self.rails.get(item))
                    .and_then(|ui| ui.ask.as_ref())
                    .map(|(_, _, input)| input.clone())?;
                let content = self.render_rail_ask(item, &selector, input, window, cx);
                shell(selector).child(scaled(content)).into_any_element()
            }
        };
        Some(element)
    }

    /// A text action's box in place of its bubble, with Send: Enter sends, Esc folds the rail.
    fn render_rail_ask(
        &self,
        on: &Item,
        selector: &str,
        input: Entity<TextInput>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (field, send) = (format!("{selector}-input"), format!("{selector}-send"));
        let (send_on, key_on) = (on.clone(), on.clone());
        div()
            .size_full()
            .flex()
            .items_center()
            .gap_1()
            .px(rems(0.375))
            .rounded(rems(0.625))
            .border_1()
            .border_color(rgb(theme.accent))
            .bg(rgb(theme.background))
            .text_size(rems(0.8125))
            .child(
                div()
                    .debug_selector(move || field)
                    .flex_1()
                    .min_w_0()
                    .cursor_text()
                    .child(input),
            )
            .child(
                icon_button(
                    SharedString::from(send.clone()),
                    Icon::Send,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || send.clone())
                .tooltip(Tooltip::text("Send (Enter)"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.send_rail_ask(&send_on, window, cx);
                })),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.send_rail_ask(&key_on, window, cx),
                    "escape" => {
                        this.close_rails(window, cx);
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    /// The window's pointer moves, heard over every node (which block the mouse for
    /// themselves): for `rail_pointer`.
    fn rail_pointer_tracker(&self, cx: &mut Context<Self>) -> AnyElement {
        let moved = cx.listener(|this, event: &MouseMoveEvent, window, cx| {
            this.rail_pointer(event.position, window, cx)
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

    /// The nodes whose rail drew last.
    pub fn drawn_rails(&self) -> &[Item] {
        &self.drawn_rails
    }

    /// Whether node `item`'s rail's bubbles are out, and kept out.
    /// Whether node `item`'s rail shows its dots out of its first one (tests).
    pub fn rail_dots_out(&self, item: &Item) -> bool {
        (self.rails.get(item)).is_some_and(|ui| ui.dots.on())
    }

    pub fn rail_out(&self, item: &Item) -> (bool, bool) {
        (self.rails.get(item)).map_or((false, false), |ui| (ui.out, ui.pinned))
    }

    /// Whether a rail shows a text action's box.
    pub fn rail_asking(&self) -> bool {
        self.rails.values().any(|ui| ui.ask.is_some())
    }

    /// A rail that's out (a kept one first) and its menu's rows: (group, labels) per group.
    pub fn rail_list(&self, cx: &App) -> Option<(Item, LabelGroups)> {
        let (item, _) = (self.rails.iter())
            .filter(|(_, ui)| ui.out)
            .max_by_key(|(_, ui)| ui.pinned)?;
        let ws = self.workspace.upgrade()?;
        let rows = self.rail_rows(ws.read(cx), item, cx);
        let groups = (grouped(&rows).into_iter())
            .map(|(g, rows)| {
                (
                    g.label(),
                    rows.into_iter().map(|(_, label, _)| label).collect(),
                )
            })
            .collect();
        Some((item.clone(), groups))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panel::PanelType;

    fn row(name: &str, label: &str, action: MenuAction) -> Row {
        (name.into(), label.into(), action)
    }

    fn rows() -> Vec<Row> {
        vec![
            row("start", "Start", MenuAction::Task(TaskAction::Start)),
            row("open-panel", "Open in panel", MenuAction::TaskPanel),
            row("ask-agent", "Ask agent…", MenuAction::AskAgent),
            row("diff", "Diff", MenuAction::Open(PanelType::Diff)),
            row("pull", "Pull (↓2 from origin)", MenuAction::Pull),
            row("archive", "Archive", MenuAction::Task(TaskAction::Archive)),
            row(
                "delete",
                "Delete task…",
                MenuAction::Task(TaskAction::Delete),
            ),
            row("focus", "Focus", MenuAction::Focus),
            row(
                "remove-worktree",
                "Remove worktree…",
                MenuAction::RemoveWorktree,
            ),
        ]
    }

    fn names(groups: &[(Group, Vec<Row>)]) -> Vec<(Group, Vec<&str>)> {
        (groups.iter())
            .map(|(g, rows)| (*g, rows.iter().map(|(name, ..)| name.as_str()).collect()))
            .collect()
    }

    #[test]
    fn rows_group_in_order_keeping_theirs() {
        assert_eq!(
            names(&grouped(&rows())),
            [
                (Group::Now, vec!["start", "ask-agent"]),
                (Group::Open, vec!["open-panel", "diff"]),
                (Group::Git, vec!["pull"]),
                (Group::Manage, vec!["archive", "focus"]),
                (Group::Danger, vec!["delete", "remove-worktree"]),
            ]
        );
    }

    #[test]
    fn groups_without_rows_are_left_out() {
        let rows = vec![row("pull", "Pull", MenuAction::Pull)];
        assert_eq!(names(&grouped(&rows)), [(Group::Git, vec!["pull"])]);
        assert!(grouped(&[]).is_empty());
    }

    #[test]
    fn only_asks_open_a_text_box() {
        assert!(text_box(MenuAction::AskAgent).is_some());
        assert!(text_box(MenuAction::AskLead).is_some());
        assert!(text_box(MenuAction::Task(TaskAction::Pause)).is_none());
        // A tracked row's opens its own box on its node, as the sidebar's.
        assert!(text_box(MenuAction::Ask).is_none());
    }

    fn task() -> Item {
        Item::Task { id: "a".into() }
    }

    fn bits(entries: &[Bit]) -> Vec<String> {
        (entries.iter())
            .map(|bit| match bit {
                Bit::Label(text) => format!("label {text}"),
                Bit::Port(ix) => format!("port {ix}"),
                Bit::Row(_, (name, ..)) => name.clone(),
                Bit::Ask(_, action) => format!("ask {action:?}"),
            })
            .collect()
    }

    #[test]
    fn a_nodes_bubbles_are_all_its_rows_grouped() {
        let all = bits(&entries(rows(), None, None, &task()));
        assert_eq!(
            all,
            [
                "label Now",
                "start",
                "ask-agent",
                "label Open",
                "open-panel",
                "diff",
                "label Git",
                "pull",
                "label Manage",
                "archive",
                "focus",
                "label Danger",
                "delete",
                "remove-worktree",
            ]
        );
        assert!(entries(Vec::new(), None, None, &task()).is_empty());
    }

    #[test]
    fn an_open_text_actions_box_takes_its_rows_place_or_goes_first() {
        let item = task();
        let own = bits(&entries(
            rows(),
            None,
            Some((&item, MenuAction::AskAgent)),
            &item,
        ));
        assert_eq!(own[2], "ask AskAgent");
        assert!(!own.contains(&"ask-agent".to_string()));
        // An agent's, from its task's node: first under the heading, its row there left alone.
        let agent = Item::Agent {
            worktree: "/wt".into(),
        };
        let other = bits(&entries(
            rows(),
            None,
            Some((&agent, MenuAction::AskAgent)),
            &item,
        ));
        assert_eq!(other[1], "ask AskAgent");
        assert!(other.contains(&"ask-agent".to_string()));
    }
}
