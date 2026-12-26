//! Command palette (⌘P): one search box over everything that can be opened or done, i.e.
//! panels, workspaces, worktrees and actions. `Workspaces` builds the items and runs the pick.

use std::ops::Range;
use std::path::PathBuf;

use gpui::{
    Action, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Render, ScrollStrategy, SharedString, UniformListScrollHandle, Window, div, prelude::*, rems,
    rgb, uniform_list,
};

use crate::icon::{Icon, icon_button};
use crate::layout::PanelId;
use crate::task_view::TaskAction;
use crate::text_input::{self, Changed, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_prs::TrackedPr;

// In rems.
pub(crate) const WIDTH: f32 = 36.;
// In rems; two lines: label and subtitle.
const ROW_HEIGHT: f32 = 2.5;
const MAX_ROWS: usize = 10;

/// What picking an item does.
pub enum Command {
    /// Dispatched to what had focus before the palette opened, like its shortcut would be.
    Action(Box<dyn Action>),
    /// Switches to workspace `workspace` (0-based) and focuses its panel.
    FocusPanel { workspace: usize, panel: PanelId },
    /// Opens a terminal in this folder (a worktree) in the shown workspace.
    TerminalIn(PathBuf),
    /// Asks to confirm removing the shown workspace's worktree at this folder.
    RemoveWorktree(PathBuf),
    /// Focuses (or opens) the panel of the shown workspace's task with this id.
    OpenTask(String),
    /// Moves the panels of the shown workspace's task with this id into its tab.
    OpenTaskInTab(String),
    /// Runs the chain of the shown workspace's blocked task with this id.
    RunChain(String),
    /// Focuses (or opens) the Chain panel of the chain the shown workspace's task with this id
    /// is in.
    OpenChain(String),
    /// Opens the PR panel of the shown workspace's tracked PR (or its page on GitHub).
    OpenTrackedPr(TrackedPr),
    /// Opens the overview of the shown workspace's tracked PR or stack with this id
    /// (`Tracked::id`).
    OpenTracked(String),
    /// Shows the PR picker of the shown workspace, to track PRs from GitHub.
    TrackPrs,
    /// Puts the shown workspace's task with this id on its canvas (or focuses it there).
    AddToCanvas(String),
    /// Puts the shown workspace's tracked PR or stack with this id (`Tracked::id`) on its
    /// canvas as PR nodes (or focuses them there).
    AddTrackedToCanvas(String),
    /// Does this to the shown workspace's task with this id (a task row's button).
    Task(String, TaskAction),
}

impl Clone for Command {
    fn clone(&self) -> Self {
        match self {
            Command::Action(action) => Command::Action(action.boxed_clone()),
            Command::FocusPanel { workspace, panel } => Command::FocusPanel {
                workspace: *workspace,
                panel: *panel,
            },
            Command::TerminalIn(dir) => Command::TerminalIn(dir.clone()),
            Command::RemoveWorktree(dir) => Command::RemoveWorktree(dir.clone()),
            Command::OpenTask(id) => Command::OpenTask(id.clone()),
            Command::OpenTaskInTab(id) => Command::OpenTaskInTab(id.clone()),
            Command::RunChain(id) => Command::RunChain(id.clone()),
            Command::OpenChain(id) => Command::OpenChain(id.clone()),
            Command::OpenTrackedPr(pr) => Command::OpenTrackedPr(pr.clone()),
            Command::OpenTracked(id) => Command::OpenTracked(id.clone()),
            Command::TrackPrs => Command::TrackPrs,
            Command::AddToCanvas(id) => Command::AddToCanvas(id.clone()),
            Command::AddTrackedToCanvas(id) => Command::AddTrackedToCanvas(id.clone()),
            Command::Task(id, action) => Command::Task(id.clone(), *action),
        }
    }
}

/// One row: e.g. label "Terminal 2", kind "Terminal", detail "plex".
pub struct Item {
    pub label: String,
    // What it is ("Action", "Workspace", "Diff", ...); searchable, shown on the right.
    pub kind: &'static str,
    // Muted text after the label, e.g. the workspace a panel is in.
    pub detail: String,
    pub shortcut: String,
    // Other words it's found by but doesn't show, e.g. "create" for "New terminal".
    pub keywords: &'static str,
    // Icon buttons on its right (a task row's, in the canvas' task search): each runs its
    // command with the list left open.
    pub actions: Vec<RowAction>,
    pub command: Command,
}

/// An icon button on a row; `name` for its debug selector.
pub struct RowAction {
    pub name: &'static str,
    pub icon: Icon,
    pub tooltip: &'static str,
    pub command: Command,
}

impl RowAction {
    /// Task `id`'s `action` as a row's button.
    pub fn task(id: &str, action: TaskAction) -> RowAction {
        RowAction {
            name: action.name(),
            icon: action.icon(),
            tooltip: action.tooltip(),
            command: Command::Task(id.to_string(), action),
        }
    }
}

pub enum PaletteEvent {
    Run(Command),
    // A row's button: done with the palette left open.
    Act(Command),
    Dismiss,
    // Its back row, Esc or Backspace in an empty box, with a back row (`with_back`).
    Back,
}

pub struct CommandPalette {
    input: Entity<TextInput>,
    items: Vec<Item>,
    // Indices into `items` of those matching the query, best first.
    matches: Vec<usize>,
    // Index into `matches`.
    selected: usize,
    scroll: UniformListScrollHandle,
    // A row going back to where it was opened from (the canvas menu's submenu), its label.
    back: Option<SharedString>,
}

impl EventEmitter<PaletteEvent> for CommandPalette {}

impl CommandPalette {
    /// Lists `items` (all of them until something is typed) and focuses the search box.
    pub fn new(
        items: Vec<Item>,
        placeholder: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(false, placeholder, cx));
        input.focus_handle(cx).focus(window);
        cx.subscribe(&input, |this, _, _: &Changed, cx| this.update_matches(cx))
            .detach();
        Self {
            input,
            matches: (0..items.len()).collect(),
            items,
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            back: None,
        }
    }

    /// With a back row labelled `label` at its top: it, Esc and Backspace in an empty box emit
    /// `Back` instead of closing.
    pub fn with_back(mut self, label: impl Into<SharedString>) -> Self {
        self.back = Some(label.into());
        self
    }

    /// Whether it has a back row.
    pub fn has_back(&self) -> bool {
        self.back.is_some()
    }

    /// Labels of the matching items, best first.
    pub fn matches(&self) -> Vec<&str> {
        self.matches
            .iter()
            .map(|&ix| self.items[ix].label.as_str())
            .collect()
    }

    /// Label of the item ↩ would pick.
    pub fn selected(&self) -> Option<&str> {
        let ix = *self.matches.get(self.selected)?;
        Some(&self.items[ix].label)
    }

    /// Lists `items` in place of the ones it had, keeping the query and the selected row (as
    /// a row's button changed what the rows show).
    pub fn set_items(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        self.items = items;
        self.matches = filter(&self.items, self.input.read(cx).text());
        self.selected = self.selected.min(self.matches.len().saturating_sub(1));
        cx.notify();
    }

    fn update_matches(&mut self, cx: &mut Context<Self>) {
        self.matches = filter(&self.items, self.input.read(cx).text());
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Moves the selection by `delta` rows, wrapping around the ends.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.matches.len() as isize;
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        let strategy = if delta < 0 {
            ScrollStrategy::Top
        } else {
            ScrollStrategy::Bottom
        };
        self.scroll.scroll_to_item(self.selected, strategy);
        cx.notify();
    }

    fn run(&mut self, row: usize, cx: &mut Context<Self>) {
        if let Some(&ix) = self.matches.get(row) {
            cx.emit(PaletteEvent::Run(self.items[ix].command.clone()));
        }
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let theme = Theme::get(cx);
        let item = &self.items[self.matches[row]];
        let selected = row == self.selected;
        let muted = rgb(if selected {
            theme.text
        } else {
            theme.text_muted
        });
        div()
            .id(("palette-row", row))
            .debug_selector(move || format!("palette-row-{row}"))
            .flex()
            .items_center()
            .gap_3()
            .w_full()
            .h(rems(ROW_HEIGHT))
            .px_2()
            .rounded_sm()
            .cursor_pointer()
            .when(selected, |this| this.bg(rgb(theme.button)))
            .when(!selected, |this| {
                this.hover(|style| style.bg(rgb(theme.border)))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.run(row, cx)))
            // Label with its detail (workspace, path) as a small subtitle; both cut off when
            // long, so every row keeps the list's one row height.
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(item.label.clone()))
                    .when(!item.detail.is_empty(), |this| {
                        this.child(
                            div()
                                .truncate()
                                .text_size(rems(0.6875))
                                .line_height(rems(0.875))
                                .text_color(muted)
                                .child(item.detail.clone()),
                        )
                    }),
            )
            .children(item.actions.iter().map(|action| {
                let selector = format!("palette-row-{row}-{}", action.name);
                let command = action.command.clone();
                icon_button(
                    gpui::SharedString::from(selector.clone()),
                    action.icon,
                    theme.text,
                    &theme,
                )
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(action.tooltip))
                .on_click(cx.listener(move |_, _, _, cx| {
                    // Not the row's own click, which would pick it.
                    cx.stop_propagation();
                    cx.emit(PaletteEvent::Act(command.clone()));
                }))
            }))
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(muted)
                    .child(item.shortcut.clone()),
            )
            // Same width for every kind, so the column lines up.
            .child(
                div().flex_none().w(rems(6.5)).flex().justify_end().child(
                    div()
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(if selected { theme.text } else { theme.border }))
                        .text_size(rems(0.6875))
                        .text_color(muted)
                        .child(item.kind),
                ),
            )
            .into_any_element()
    }
}

impl Focusable for CommandPalette {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for CommandPalette {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let count = self.matches.len();
        let list = if count == 0 {
            div()
                .debug_selector(|| "palette-empty".into())
                .px_2()
                .py_1()
                .text_color(rgb(theme.text_muted))
                .child("Nothing matches")
                .into_any_element()
        } else {
            uniform_list(
                "palette-rows",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|row| this.render_row(row, cx)).collect()
                }),
            )
            .track_scroll(self.scroll.clone())
            .w_full()
            .h(rems(ROW_HEIGHT * count.min(MAX_ROWS) as f32))
            .into_any_element()
        };

        div()
            .debug_selector(|| "palette".into())
            .w(rems(WIDTH))
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .shadow_lg()
            .text_sm()
            // Ahead of the box's own handling: up/down would move its cursor, not the selection.
            .capture_action(cx.listener(|this, _: &text_input::Up, _, cx| {
                cx.stop_propagation();
                this.move_selection(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &text_input::Down, _, cx| {
                cx.stop_propagation();
                this.move_selection(1, cx);
            }))
            // A single-line box passes enter on.
            .on_action(
                cx.listener(|this, _: &text_input::Newline, _, cx| this.run(this.selected, cx)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(match this.back {
                        Some(_) => PaletteEvent::Back,
                        None => PaletteEvent::Dismiss,
                    });
                }
            }))
            // Backspace with nothing left to delete goes back, as Esc does.
            .capture_action(cx.listener(|this, _: &text_input::Backspace, _, cx| {
                if this.back.is_some() && this.input.read(cx).text().is_empty() {
                    cx.stop_propagation();
                    cx.emit(PaletteEvent::Back);
                }
            }))
            // Clicks inside mustn't reach the backdrop, which closes the palette.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(self.back.clone().map(|label| {
                div()
                    .id("palette-back")
                    .debug_selector(|| "palette-back".into())
                    .px_3()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .text_color(rgb(theme.text_muted))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button)))
                    .child(format!("‹ {label}"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PaletteEvent::Back)))
            }))
            .child(
                div()
                    .debug_selector(|| "palette-input".into())
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(self.input.clone()),
            )
            .child(div().p_1().child(list))
    }
}

/// Indices of the items matching `query`, best first; all of them, in order, for an empty one.
/// Every word of the query has to appear (case-insensitively) in an item's label, kind, detail
/// or keywords. Ties keep the items' order.
pub fn filter(items: &[Item], query: &str) -> Vec<usize> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    let mut scored: Vec<(usize, u32)> = items
        .iter()
        .enumerate()
        .filter_map(|(ix, item)| Some((ix, score(item, &words)?)))
        .collect();
    // Stable, so equal scores stay in item order.
    scored.sort_by_key(|&(_, score)| std::cmp::Reverse(score));
    scored.into_iter().map(|(ix, _)| ix).collect()
}

// Per query word, the best place it was found: a word of the label starting with it, else
// inside the label, the kind, then the detail or keywords. `None` if some word isn't found.
fn score(item: &Item, words: &[String]) -> Option<u32> {
    let label = item.label.to_lowercase();
    let kind = item.kind.to_lowercase();
    let rest = format!("{} {}", item.detail, item.keywords).to_lowercase();
    words.iter().try_fold(0, |total, word| {
        let points = if label
            .split(|c: char| !c.is_alphanumeric())
            .any(|part| part.starts_with(word.as_str()))
        {
            4
        } else if label.contains(word.as_str()) {
            3
        } else if kind.contains(word.as_str()) {
            2
        } else if rest.contains(word.as_str()) {
            1
        } else {
            return None;
        };
        Some(total + points)
    })
}

/// Shortcut hint for a numbered row, e.g. "⌘1"; empty past 9, which has none.
pub fn number_hint(modifier: &str, number: usize) -> String {
    if number <= 9 {
        format!("{modifier}{number}")
    } else {
        String::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(label: &str, kind: &'static str, keywords: &'static str) -> Item {
        Item {
            label: label.to_string(),
            kind,
            detail: String::new(),
            shortcut: String::new(),
            keywords,
            actions: Vec::new(),
            command: Command::TerminalIn(PathBuf::new()),
        }
    }

    fn labels(items: &[Item], query: &str) -> Vec<String> {
        filter(items, query)
            .into_iter()
            .map(|ix| items[ix].label.clone())
            .collect()
    }

    #[test]
    fn empty_query_keeps_everything_in_order() {
        let items = [item("b", "Action", ""), item("a", "Action", "")];
        assert_eq!(labels(&items, "  "), ["b", "a"]);
    }

    #[test]
    fn finds_by_label_kind_and_keywords() {
        let items = [
            item("Terminal 1", "Terminal", ""),
            item("Diff", "Diff", ""),
            item("New workspace", "Action", "create add"),
            item("New terminal", "Action", "create add"),
            item("plex", "Workspace", ""),
        ];
        assert_eq!(labels(&items, "new"), ["New workspace", "New terminal"]);
        assert_eq!(labels(&items, "Create"), ["New workspace", "New terminal"]);
        assert_eq!(labels(&items, "workspace"), ["New workspace", "plex"]);
        // Every word has to match.
        assert_eq!(labels(&items, "new term"), ["New terminal"]);
        assert!(labels(&items, "zzz").is_empty());
    }

    #[test]
    fn label_matches_rank_above_kind_and_keyword_matches() {
        let items = [
            item("Open sidebar", "Action", "terminal"),
            item("Claude", "Terminal", ""),
            item("Server terminal", "Terminal", ""),
            item("Terminal 2", "Terminal", ""),
        ];
        assert_eq!(
            labels(&items, "terminal"),
            ["Server terminal", "Terminal 2", "Claude", "Open sidebar"]
        );
    }
}
