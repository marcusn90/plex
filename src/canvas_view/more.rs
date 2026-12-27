//! The canvas' "More…" port: a last port on a node with everything its "⋮" menu offers
//! (`menu_items`), grouped, in a box under it with a search on top, opened by pointing at it.
//! Always on a node waiting on the user (its room counted in the flow's layout, under its
//! ports) and on the selected node; on others while the pointer's on them, overlaid.

use gpui::{
    AnyElement, App, Context, Entity, Focusable, KeyDownEvent, MouseButton, SharedString,
    Subscription, Window, div, prelude::*, px, rems, rgb,
};

use super::{BASE_REM, CanvasView, MenuAction, Scaled, menu_items, node_key};
use crate::canvas::{self, Camera, Item, Node};
use crate::icon::{Icon, icon_button};
use crate::task_view::TaskAction;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

/// What a node's action is about, as the More… box groups them.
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
        Task(_) | AskAgent | AskLead | Ask | AskBase(_) => Group::Now,
        Lead | TaskDiff | TaskReview | TaskWalkthrough(_) | TaskPanel | ViewChain | ChainPanel
        | Claude | Open(_) | PrNodes | TrackedPanel | PrPanel | GitHub | Walkthrough => Group::Open,
        Pull | PullAll | Update | Split | PrRun(_) | NewWorktree => Group::Git,
        ShowAgents(_) | SelectRelated | Focus | Remove | Close | MakeTask | Untrack => {
            Group::Manage
        }
        RemoveWorktree | RemoveRepo | RemoveRepoWorktree(_) => Group::Danger,
    }
}

/// The placeholder of the box a text action opens in the list; `None` for the others.
pub(super) fn text_box(action: MenuAction) -> Option<&'static str> {
    match action {
        MenuAction::AskAgent => Some("What should it do?"),
        MenuAction::AskLead => Some("A note for the lead"),
        _ => None,
    }
}

/// Rows' labels by group, as `CanvasView::more_list` says them.
pub type LabelGroups = Vec<(&'static str, Vec<String>)>;

/// A menu row: (selector name, label, action).
pub(super) type Row = (String, String, MenuAction);

/// `rows` whose label has `query` in it (any case), grouped in `Group::ALL`'s order, each
/// keeping theirs; a group with none left out.
pub(super) fn grouped(rows: &[Row], query: &str) -> Vec<(Group, Vec<Row>)> {
    let query = query.trim().to_lowercase();
    (Group::ALL.into_iter())
        .map(|g| {
            let rows: Vec<Row> = (rows.iter())
                .filter(|(_, label, action)| {
                    group(*action) == g && label.to_lowercase().contains(&query)
                })
                .cloned()
                .collect();
            (g, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect()
}

/// An open More… box: drawn under node `on`'s More… port, listing node `item`'s actions (an
/// agent's from its task's node's line too), its search, a text action's open box.
pub(super) struct MoreBox {
    pub on: Item,
    pub item: Item,
    search: Entity<TextInput>,
    ask: Option<(MenuAction, Entity<TextInput>)>,
    // Its rows as last drawn, grouped: what Enter picks from.
    shown: Vec<(Group, Vec<Row>)>,
    _watch: Subscription,
}

impl MoreBox {
    /// Whether the focus is in its search or its text action's box.
    fn focused(&self, window: &Window, cx: &App) -> bool {
        self.search.focus_handle(cx).is_focused(window)
            || (self.ask.as_ref())
                .is_some_and(|(_, input)| input.focus_handle(cx).is_focused(window))
    }
}

impl CanvasView {
    /// Opens node `on`'s More… box (listing `item`'s actions), unless it's open already.
    fn open_more(&mut self, on: Item, item: Item, cx: &mut Context<Self>) {
        if (self.more.as_ref()).is_some_and(|more| more.on == on && more.item == item) {
            return;
        }
        let search = cx.new(|cx| TextInput::new(false, "Search actions", cx));
        // Filtered as it's typed in.
        let watch = cx.observe(&search, |_, _, cx| cx.notify());
        self.more = Some(MoreBox {
            on,
            item,
            search,
            ask: None,
            shown: Vec::new(),
            _watch: watch,
        });
        cx.notify();
    }

    /// Opens node `on`'s More… box and focuses its search.
    fn focus_more(&mut self, on: Item, window: &mut Window, cx: &mut Context<Self>) {
        self.open_more(on.clone(), on, cx);
        if let Some(more) = &self.more {
            window.focus(&more.search.focus_handle(cx));
        }
    }

    /// Tab: into the More… list of the port pointed at, else of the focused task's waiting
    /// node.
    pub(super) fn tab_into_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let on = (self.more_hover.clone()).or_else(|| {
            (self.drawn_ports.iter().find(|d| d.focused)).map(|d| d.ports.node.clone())
        });
        if let Some(on) = on {
            self.focus_more(on, window, cx);
        }
    }

    /// Text action `action` of node `item`'s menu (opened on node `on`): its box in the More…
    /// list of `on`, focused.
    pub(super) fn open_more_ask(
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
        self.open_more(on, item, cx);
        let input = cx.new(|cx| TextInput::new(false, placeholder, cx));
        window.focus(&input.focus_handle(cx));
        if let Some(more) = &mut self.more {
            more.ask = Some((action, input));
        }
        cx.notify();
    }

    fn close_more(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.more = None;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    /// Picks the open box's row `name`: a text action opens its box, the others run as the
    /// "⋮" menu runs them.
    fn pick_more(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(more) = &self.more else {
            return;
        };
        let Some(action) = (more.shown.iter())
            .flat_map(|(_, rows)| rows)
            .find(|(row, ..)| row == name)
            .map(|(_, _, action)| *action)
        else {
            return;
        };
        let (on, item) = (more.on.clone(), more.item.clone());
        if text_box(action).is_some() {
            self.open_more_ask(on, item, action, window, cx);
            return;
        }
        self.close_more(window, cx);
        self.run_from(on, &item, action, window, cx);
    }

    /// Enter: sends the text action's box when it's open, else picks the first row shown.
    fn more_enter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(more) = &self.more else {
            return;
        };
        if let Some((action, input)) = &more.ask {
            let text = input.read(cx).text().trim().to_string();
            if text.is_empty() {
                return;
            }
            let (item, action) = (more.item.clone(), *action);
            self.close_more(window, cx);
            self.run_text(&item, action, text, window, cx);
            return;
        }
        let first = (more.shown.first()).and_then(|(_, rows)| rows.first());
        if let Some((name, ..)) = first.cloned() {
            self.pick_more(&name, window, cx);
        }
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

    /// The More… ports of the `shown` nodes that have one now, each with its box when open:
    /// (under the nodes, as the waiting nodes' ports, over them: the others' and an open box);
    /// a box neither pointed at nor focused closes.
    pub(super) fn render_more(
        &mut self,
        workspace: &Entity<Workspace>,
        shown: &[Node],
        camera: &Camera,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Vec<AnyElement>, Vec<AnyElement>) {
        if let Some(more) = &self.more
            && self.more_hover.as_ref() != Some(&more.on)
            && !more.focused(window, cx)
        {
            self.more = None;
        }
        let selected = workspace.read(cx).canvas_selected().cloned();
        let none_focused = workspace.read(cx).canvas_focused_task().is_none();
        let (mut under, mut over) = (Vec::new(), Vec::new());
        self.drawn_more.clear();
        for node in shown {
            let item = &node.item;
            if matches!(item, Item::Panel { .. }) {
                continue;
            }
            let waiting = (self.drawn_ports.iter()).find(|d| d.ports.node == *item);
            let open = self.more.as_ref().is_some_and(|more| more.on == *item);
            // On a waiting node, the focused task's only (any, none focused): the others show
            // their decisions.
            let visible = waiting.is_some_and(|d| d.focused || none_focused)
                || selected.as_ref() == Some(item)
                || self.node_hover.as_ref() == Some(item)
                || self.more_hover.as_ref() == Some(item)
                || open;
            if !visible {
                continue;
            }
            let waits = waiting.is_some();
            let rect = self.drawn_rect(node);
            // Under its ports, else right of its top.
            let top = match waiting {
                Some(d) => {
                    let rows = super::ports::port_rows(&d.ports);
                    let bottom = rows.last().map_or(canvas::PORTS_LABEL_H, |(y, h)| y + h);
                    d.node.y + bottom + canvas::MORE_GAP
                }
                None => rect.y,
            };
            let Some(count) = (menu_items(workspace.read(cx), item, true, &self.moved, cx))
                .map(|items| items.len())
            else {
                continue;
            };
            self.drawn_more.push(item.clone());
            let element = self.render_more_port(item, count, (rect.x + rect.w, top), camera, cx);
            match waits && !open {
                true => under.push(element),
                false => over.push(element),
            }
        }
        (under, over)
    }

    /// Node `item`'s More… port showing `count` actions, its box under it while open; from
    /// `at` (world): its node's right edge, a bridge over the gap keeping it pointed at.
    fn render_more_port(
        &mut self,
        item: &Item,
        count: usize,
        at: (f32, f32),
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let zoom = camera.zoom;
        let key = node_key(item);
        let (x, y) = camera.to_screen(at);
        let open = self.more.as_ref().is_some_and(|more| more.on == *item);
        let selector = format!("canvas-more-{key}");
        let port = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .h(px(canvas::MORE_H * zoom))
            .w(px(canvas::PORTS_W * zoom))
            .child(Scaled {
                rem: px(BASE_REM * zoom),
                child: div()
                    .size_full()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px(rems(0.75))
                    .rounded(rems(0.625))
                    .border_1()
                    .border_color(rgb(if open { theme.accent } else { theme.border }))
                    .when(!open, |this| this.border_dashed())
                    .bg(rgb(theme.background))
                    .text_size(rems(0.78))
                    .text_color(rgb(if open { theme.text } else { theme.text_muted }))
                    .cursor_pointer()
                    .child(div().flex_1().child("More…"))
                    .child(
                        div()
                            .px(rems(0.45))
                            .rounded_full()
                            .bg(rgb(theme.button))
                            .text_size(rems(0.71875))
                            .child(count.to_string()),
                    )
                    .into_any_element(),
            })
            .tooltip(Tooltip::text("Every action of this node (Tab)"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener({
                let item = item.clone();
                move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.focus_more(item.clone(), window, cx);
                }
            }));
        let more_box = open.then(|| self.render_more_box(&key, zoom, cx));
        let hover_item = item.clone();
        div()
            .id(SharedString::from(format!("canvas-more-hover-{key}")))
            .absolute()
            .left(px(x))
            .top(px(y))
            .pl(px(canvas::PORTS_OFF_X * zoom))
            .flex()
            .flex_col()
            // Pointing at the port opens its box; it stays open while the pointer is on the
            // port, the box or the gap before them, or the focus is in it.
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.more_hover = Some(hover_item.clone());
                    this.open_more(hover_item.clone(), hover_item.clone(), cx);
                } else if this.more_hover.as_ref() == Some(&hover_item) {
                    this.more_hover = None;
                }
                cx.notify();
            }))
            .child(port)
            .children(more_box)
            .into_any_element()
    }

    /// The open More… box under node `key`'s port: its search, then its node's actions,
    /// grouped, those matching the search.
    fn render_more_box(&mut self, key: &str, zoom: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let Some(more) = &self.more else {
            return div().into_any_element();
        };
        let (on, item, search) = (more.on.clone(), more.item.clone(), more.search.clone());
        let ask = more.ask.clone();
        let rows = (self.workspace.upgrade())
            .and_then(|ws| menu_items(ws.read(cx), &item, item == on, &self.moved, cx))
            .unwrap_or_default();
        let shown = grouped(&rows, search.read(cx).text());
        let prefix = format!("canvas-more-{key}");
        let mut list = div().flex().flex_col();
        for (g, rows) in &shown {
            let heading = format!("{prefix}-group-{}", g.label().to_lowercase());
            list = list.child(
                div()
                    .debug_selector(move || heading)
                    .px(rems(0.4))
                    .mt(rems(0.4))
                    .mb(rems(0.1))
                    .text_size(rems(0.6875))
                    .text_color(rgb(theme.text_muted))
                    .child(g.label()),
            );
            for (name, label, action) in rows {
                let selector = format!("{prefix}-{name}");
                let open_ask = (ask.as_ref()).filter(|(asked, _)| asked == action);
                if let Some((_, input)) = open_ask {
                    list = list.child(self.render_more_ask(&selector, input.clone(), cx));
                    continue;
                }
                let danger = *g == Group::Danger;
                let name = name.clone();
                list = list.child(
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector)
                        .px(rems(0.5))
                        .py(rems(0.3))
                        .rounded(rems(0.4))
                        .truncate()
                        .text_color(rgb(if danger { theme.error } else { theme.text }))
                        .cursor_pointer()
                        .hover(|style| {
                            style.bg(rgb(if danger { theme.danger } else { theme.hover }))
                        })
                        .child(label.clone())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.pick_more(&name, window, cx);
                        })),
                );
            }
        }
        if shown.is_empty() {
            list = list.child(
                div()
                    .px(rems(0.5))
                    .py(rems(0.3))
                    .text_color(rgb(theme.text_muted))
                    .child("No action matches"),
            );
        }
        if let Some(more) = &mut self.more {
            more.shown = shown;
        }
        let search_selector = format!("canvas-more-search-{key}");
        let content = div()
            .flex()
            .flex_col()
            .p(rems(0.5))
            .rounded(rems(0.75))
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_size(rems(0.8125))
            .child(
                div()
                    .debug_selector(move || search_selector)
                    .px(rems(0.5))
                    .py(rems(0.3))
                    .rounded(rems(0.5))
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.background))
                    .cursor_text()
                    .child(search),
            )
            .child(list)
            .into_any_element();
        div()
            .id(SharedString::from(format!("canvas-more-box-{key}")))
            .debug_selector({
                let selector = format!("canvas-more-box-{key}");
                move || selector
            })
            .w(px(canvas::PORTS_W * zoom))
            // The gap under the port is the box's own: the pointer crosses it still on it.
            .pt(px(6. * zoom))
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.more_enter(window, cx),
                    "escape" => this.close_more(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(Scaled {
                rem: px(BASE_REM * zoom),
                child: content,
            })
            .into_any_element()
    }

    /// A text action's box in place of its row, with Send: Enter sends, Esc closes.
    fn render_more_ask(
        &self,
        selector: &str,
        input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (field, send) = (format!("{selector}-input"), format!("{selector}-send"));
        div()
            .flex()
            .items_center()
            .gap_1()
            .my(rems(0.1))
            .px(rems(0.375))
            .py(rems(0.2))
            .rounded(rems(0.5))
            .border_1()
            .border_color(rgb(theme.accent))
            .bg(rgb(theme.background))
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
                .on_click(cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.more_enter(window, cx);
                })),
            )
            .into_any_element()
    }

    /// The nodes whose More… port drew last.
    pub fn drawn_more(&self) -> &[Item] {
        &self.drawn_more
    }

    /// Whether the open More… box shows a text action's box.
    pub fn more_asking(&self) -> bool {
        self.more.as_ref().is_some_and(|more| more.ask.is_some())
    }

    /// The open More… box's node and its rows as last drawn: (group, labels) per group.
    pub fn more_list(&self) -> Option<(Item, LabelGroups)> {
        let more = self.more.as_ref()?;
        let groups = (more.shown.iter())
            .map(|(g, rows)| {
                let labels = rows.iter().map(|(_, label, _)| label.clone()).collect();
                (g.label(), labels)
            })
            .collect();
        Some((more.on.clone(), groups))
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
            names(&grouped(&rows(), "")),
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
    fn the_search_keeps_labels_with_it_in_any_case_and_drops_empty_groups() {
        assert_eq!(
            names(&grouped(&rows(), "  ARCH ")),
            [(Group::Manage, vec!["archive"])]
        );
        assert_eq!(
            names(&grouped(&rows(), "re")),
            [(Group::Danger, vec!["remove-worktree"])]
        );
        assert!(grouped(&rows(), "zzz").is_empty());
    }

    #[test]
    fn only_asks_open_a_text_box() {
        assert!(text_box(MenuAction::AskAgent).is_some());
        assert!(text_box(MenuAction::AskLead).is_some());
        assert!(text_box(MenuAction::Task(TaskAction::Pause)).is_none());
        // A tracked row's opens its own box on its node, as the sidebar's.
        assert!(text_box(MenuAction::Ask).is_none());
    }
}
