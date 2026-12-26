//! Tasks panel: every task of a workspace with where it is, filtered by state; proposed tasks
//! are accepted or discarded here, to-do ones started, ones with nothing running archived;
//! several selected at once under some filters, for its bulk actions.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems, SharedString,
    WeakEntity, Window, div, prelude::*, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::chain_view::OpenChain;
use crate::icon::{Icon, icon, icon_button};
use crate::pr_status::{self, PrStatus};
use crate::task::{self, Task};
use crate::task_view::{TaskAction, TaskState};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// Emitted by a click on a task's row: the workspace shows its panel.
pub struct ShowTask(pub String);

/// Emitted by a row's action button: the workspace does it (`Workspace::do_task_action`).
pub struct DoTask(pub String, pub TaskAction);

/// Emitted by the bulk bar's buttons: the workspace does `1` on the selected tasks `0` it
/// applies to (`Workspace::do_tasks`).
pub struct DoTasks(pub Vec<String>, pub TaskAction);

/// Which tasks the list shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Filter {
    All,
    Proposed,
    Todo,
    // Its lead or agents started: planning, plan ready, working, needs you, waiting.
    Active,
    Paused,
    Finished,
    // Only archived tasks: no other filter, All included, shows them.
    Archived,
}

impl Filter {
    pub const ALL: [Filter; 7] = [
        Filter::All,
        Filter::Proposed,
        Filter::Todo,
        Filter::Active,
        Filter::Paused,
        Filter::Finished,
        Filter::Archived,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Filter::All => "All",
            Filter::Proposed => "Proposed",
            Filter::Todo => "To do",
            Filter::Active => "Active",
            Filter::Paused => "Paused",
            Filter::Finished => "Finished",
            Filter::Archived => "Archived",
        }
    }

    /// Short lowercase name for debug selectors.
    pub fn id(self) -> &'static str {
        match self {
            Filter::All => "all",
            Filter::Proposed => "proposed",
            Filter::Todo => "todo",
            Filter::Active => "active",
            Filter::Paused => "paused",
            Filter::Finished => "finished",
            Filter::Archived => "archived",
        }
    }

    /// What the bulk bar offers on the tasks selected under it; none (and no checkboxes)
    /// under All, Paused and Archived.
    pub fn bulk_actions(self) -> &'static [TaskAction] {
        match self {
            Filter::Proposed => &[TaskAction::Accept, TaskAction::Discard],
            Filter::Todo | Filter::Finished => &[TaskAction::Archive],
            Filter::Active => &[TaskAction::Finish],
            Filter::All | Filter::Paused | Filter::Archived => &[],
        }
    }

    pub fn matches(self, state: TaskState) -> bool {
        match self {
            Filter::All => state != TaskState::Archived,
            Filter::Proposed => state == TaskState::Proposed,
            // Blocked ones too: to do once their dependencies are done.
            Filter::Todo => matches!(state, TaskState::Todo | TaskState::Blocked),
            Filter::Paused => state == TaskState::Paused,
            Filter::Finished => state == TaskState::Finished,
            Filter::Archived => state == TaskState::Archived,
            Filter::Active => matches!(
                state,
                TaskState::Planning
                    | TaskState::PlanReady
                    | TaskState::Working
                    | TaskState::NeedsYou
                    | TaskState::Waiting
            ),
        }
    }
}

pub struct TaskListView {
    // Read when drawing; the list follows its tasks as it changes.
    workspace: WeakEntity<Workspace>,
    filter: Filter,
    // Ids of the tasks selected for a bulk action, in memory only; those the filter doesn't
    // show (anymore) don't count (`selected`).
    selected: Vec<String>,
    focus_handle: FocusHandle,
}

impl TaskListView {
    pub fn new(workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        cx.observe(workspace, |_, _, cx| cx.notify()).detach();
        Self {
            workspace: workspace.downgrade(),
            filter: Filter::All,
            selected: Vec::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        self.selected.clear();
        cx.notify();
    }

    /// The selected tasks the list shows, in its order.
    pub fn selected(&self, cx: &gpui::App) -> Vec<String> {
        let shown = self.shown(cx).into_iter();
        shown.filter(|id| self.selected.contains(id)).collect()
    }

    pub fn toggle_select(&mut self, id: &str, cx: &mut Context<Self>) {
        match self.selected.iter().position(|selected| selected == id) {
            Some(ix) => _ = self.selected.remove(ix),
            None => self.selected.push(id.to_string()),
        }
        cx.notify();
    }

    /// Selects every task shown, or none once they all are.
    pub fn toggle_select_all(&mut self, cx: &mut Context<Self>) {
        let shown = self.shown(cx);
        self.selected = match self.selected(cx).len() == shown.len() {
            true => Vec::new(),
            false => shown,
        };
        cx.notify();
    }

    /// Emits bulk `action` on the selected tasks.
    pub fn do_selected(&mut self, action: TaskAction, cx: &mut Context<Self>) {
        let selected = self.selected(cx);
        if !selected.is_empty() {
            cx.emit(DoTasks(selected, action));
        }
    }

    /// The workspace's tasks with their state, in the order made.
    fn tasks(&self, cx: &gpui::App) -> Vec<(Task, TaskState)> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let workspace = workspace.read(cx);
        let tasks = workspace.tasks().iter().map(|task| {
            let state = workspace
                .task_state(&task.id)
                .unwrap_or(TaskState::Planning);
            (task.clone(), state)
        });
        tasks.collect()
    }

    /// Ids of the tasks the list shows now.
    pub fn shown(&self, cx: &gpui::App) -> Vec<String> {
        let tasks = self.tasks(cx).into_iter();
        let shown = tasks.filter(|(_, state)| self.filter.matches(*state));
        shown.map(|(task, _)| task.id).collect()
    }

    fn render_filters(&self, tasks: &[(Task, TaskState)], cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let chips = Filter::ALL.into_iter().map(|filter| {
            let count = tasks
                .iter()
                .filter(|(_, state)| filter.matches(*state))
                .count();
            let selector = format!("tasks-filter-{}", filter.id());
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .when(filter == self.filter, |this| {
                    this.bg(rgb(theme.border))
                        .text_color(rgb(theme.text_bright))
                })
                .when(filter != self.filter, |this| {
                    this.text_color(rgb(theme.text_muted))
                        .hover(|style| style.bg(rgb(theme.hover)))
                })
                .on_click(cx.listener(move |this, _, _, cx| this.set_filter(filter, cx)))
                .child(filter.label())
                .child(
                    div()
                        .text_color(rgb(theme.text_muted))
                        .child(count.to_string()),
                )
        });
        div()
            .debug_selector(|| "tasks-filters".into())
            .flex()
            .flex_wrap()
            .gap_1()
            .children(chips)
            .into_any_element()
    }

    fn render_row(&self, task: &Task, state: TaskState, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = task.id.clone();
        let button = |name: &str, which: Icon, tooltip: &'static str| {
            let selector = format!("tasks-{name}-{id}");
            icon_button(
                SharedString::from(selector.clone()),
                which,
                theme.text,
                &theme,
            )
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(tooltip))
        };
        // Its row's actions (`TaskAction::on_row`), and Delete task… on an archived one.
        // Finish chain… is a menu's, never a row's: not asked for.
        let offered = TaskAction::of(task, state, false).into_iter();
        let actions: Vec<AnyElement> = (offered.filter(|action| {
            action.on_row() || (*action == TaskAction::Delete && state == TaskState::Archived)
        }))
        .filter_map(|action| {
            if action == TaskAction::Archive {
                return self.render_archive(task, cx);
            }
            let id = id.clone();
            Some(
                button(action.name(), action.icon(), action.tooltip())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(DoTask(id.clone(), action));
                    }))
                    .into_any_element(),
            )
        })
        .collect();
        // Only under a filter with bulk actions.
        let select = (!self.filter.bulk_actions().is_empty()).then(|| {
            let on = self.selected.contains(&id);
            let toggle = id.clone();
            checkbox(format!("task-select-{id}"), on, &theme)
                .tooltip(Tooltip::text(match on {
                    true => "Unselect",
                    false => "Select, for the actions over the list",
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Not also the row's click.
                    cx.stop_propagation();
                    this.toggle_select(&toggle, cx);
                }))
        });
        let selector = format!("tasks-row-{id}");
        let show = id.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .flex_col()
            .gap_0p5()
            .px_2()
            .py_1p5()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.hover)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowTask(show.clone()))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(select)
                    .child(
                        div()
                            .flex_none()
                            .size(rems(0.5))
                            .rounded_full()
                            .bg(rgb(state.color(&theme))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text_bright))
                            .child(format!("{} · {}", task.id, task.title)),
                    )
                    .children(self.render_prs(task, cx))
                    .children(self.render_deps_hint(task, cx))
                    .child(div().flex_none().text_color(rgb(theme.text_muted)).child(
                        match task.chained {
                            true => format!("{} · queued", state.label()),
                            false => state.label().to_string(),
                        },
                    ))
                    .children(actions),
            )
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .whitespace_normal()
                    .line_clamp(2)
                    // On one line: gpui's line_clamp overflows on text with newlines (a panic
                    // in debug builds, no clamp and a broken layout in release).
                    .child(
                        task.summary
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" "),
                    ),
            )
            .into_any_element()
    }
}

impl TaskListView {
    /// Over the list, under a filter with bulk actions: select all, then while any is
    /// selected "N selected", the filter's actions, how many Archive would skip, and clear.
    fn render_bulk_bar(&self, shown: usize, cx: &mut Context<Self>) -> Option<AnyElement> {
        let actions = self.filter.bulk_actions();
        if actions.is_empty() || shown == 0 {
            return None;
        }
        let theme = Theme::get(cx);
        let selected = self.selected(cx);
        let all = checkbox("task-select-all".into(), selected.len() == shown, &theme)
            .tooltip(Tooltip::text(match selected.len() == shown {
                true => "Select none",
                false => "Select every task shown",
            }))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_select_all(cx)));
        let label = match selected.is_empty() {
            true => "Select all".to_string(),
            false => format!("{} selected", selected.len()),
        };
        let mut bar = div()
            .debug_selector(|| "tasks-bulk-bar".into())
            .mt_2()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.header))
            .child(all)
            .child(
                div()
                    .flex_1()
                    .text_color(rgb(theme.text_muted))
                    .child(label),
            );
        if selected.is_empty() {
            return Some(bar.into_any_element());
        }
        // The ones the workspace refuses to archive, as their row's Archive is muted.
        let workspace = self.workspace.upgrade()?;
        let refused: Vec<String> = (selected.iter())
            .filter(|id| !task::unfinished_dependents(id, workspace.read(cx).tasks()).is_empty())
            .cloned()
            .collect();
        if actions.contains(&TaskAction::Archive) && !refused.is_empty() {
            let tooltip = format!(
                "Not archived: unfinished tasks depend on them ({})",
                refused.join(", ")
            );
            bar = bar.child(
                div()
                    .id("bulk-skipped")
                    .debug_selector(|| "bulk-skipped".into())
                    .text_color(rgb(theme.text_muted))
                    .tooltip(Tooltip::text(tooltip))
                    .child(format!("{} skipped", refused.len())),
            );
        }
        for &action in actions {
            let selector = format!("bulk-{}", action.name());
            let label = match action {
                TaskAction::Finish => "Finish…",
                action => action.label(),
            };
            bar = bar.child(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme.button))
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .tooltip(Tooltip::text(bulk_tooltip(action)))
                    .on_click(cx.listener(move |this, _, _, cx| this.do_selected(action, cx)))
                    .child(icon(action.icon()).text_color(rgb(theme.text)))
                    .child(label),
            );
        }
        let clear = icon_button("bulk-clear", Icon::Close, theme.text_muted, &theme)
            .debug_selector(|| "bulk-clear".into())
            .tooltip(Tooltip::text("Clear the selection"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.selected.clear();
                cx.notify();
            }));
        Some(bar.child(clear).into_any_element())
    }

    /// Archive on a row (`TaskAction::of` offers it); muted, saying why, while unfinished
    /// tasks depend on it (the workspace refuses it then).
    fn render_archive(&self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let workspace = self.workspace.upgrade()?;
        let waiting = task::unfinished_dependents(&task.id, workspace.read(cx).tasks());
        let (color, tooltip) = match waiting.is_empty() {
            true => (theme.text, "Archive: put it away, out of All".to_string()),
            false => (
                theme.text_muted,
                format!("Can't archive: tasks depend on it ({})", waiting.join(", ")),
            ),
        };
        let selector = format!("tasks-archive-{}", task.id);
        let id = task.id.clone();
        Some(
            icon_button(
                SharedString::from(selector.clone()),
                Icon::Archive,
                color,
                &theme,
            )
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(DoTask(id.clone(), TaskAction::Archive));
            }))
            .into_any_element(),
        )
    }

    /// A link icon on a task in a chain (with dependencies or dependents), its tooltip listing
    /// its dependencies with their state; it opens the chain's Chain panel.
    fn render_deps_hint(&self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let workspace = self.workspace.upgrade()?;
        let workspace = workspace.read(cx);
        let needed = (workspace.tasks().iter()).any(|other| other.depends_on.contains(&task.id));
        if task.depends_on.is_empty() && !needed {
            return None;
        }
        let lines: Vec<String> = (task.depends_on.iter())
            .filter_map(|dep| {
                let other = workspace.tasks().iter().find(|t| t.id == *dep)?;
                let state = workspace.task_state(dep)?;
                Some(format!("{dep} · {} ({})", other.title, state.label()))
            })
            .collect();
        let tooltip = match lines.is_empty() {
            true => "Needed by other tasks: open the chain".to_string(),
            false => format!("Depends on:\n{}\nClick to open the chain", lines.join("\n")),
        };
        let selector = format!("tasks-deps-{}", task.id);
        let id = task.id.clone();
        Some(
            icon_button(
                SharedString::from(selector.clone()),
                Icon::Link,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |_, _, _, cx| {
                // Not also the row's click.
                cx.stop_propagation();
                cx.emit(OpenChain(id.clone()))
            }))
            .into_any_element(),
        )
    }

    /// The badges of the PRs task `task` continues, each opening it on GitHub.
    fn render_prs(&self, task: &Task, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let workspace = self.workspace.upgrade();
        let mut badges = Vec::new();
        for (ix, pr) in task.prs.iter().enumerate() {
            let status = match (&workspace, pr_status::pr_worktree(task, pr)) {
                (Some(ws), Some(worktree)) => ws.read(cx).pr_statuses().read(cx).get(worktree),
                _ => PrStatus::Unknown,
            };
            let selector = format!("tasks-pr-{}-{ix}", task.id);
            let url = pr.url.clone();
            let id = SharedString::from(selector.clone());
            let badge = pr_status::task_badge(id, pr, status, &theme)
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(pr_status::task_tooltip(pr)))
                .on_click(move |_, _, cx| {
                    // Not also the row's click.
                    cx.stop_propagation();
                    cx.open_url(&url)
                });
            badges.push(badge.into_any_element());
        }
        badges
    }
}

impl EventEmitter<ShowTask> for TaskListView {}
impl EventEmitter<DoTask> for TaskListView {}
impl EventEmitter<DoTasks> for TaskListView {}

/// A bulk action's tooltip: what it does to the selected tasks.
fn bulk_tooltip(action: TaskAction) -> &'static str {
    match action {
        TaskAction::Accept => "Accept the selected tasks: keep them as tasks to do",
        TaskAction::Discard => "Discard the selected tasks: delete them",
        TaskAction::Archive => "Archive the selected tasks: put them away, out of All",
        TaskAction::Finish => {
            "Finish the selected tasks: choose which worktrees to remove, after a confirm"
        }
        action => action.tooltip(),
    }
}

/// A checkbox, checked when `on`. Selected as `selector`.
fn checkbox(selector: String, on: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .size(LINE_HEIGHT)
        .rounded_sm()
        .border_1()
        .border_color(rgb(theme.border))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.hover)))
        .when(on, |this| {
            this.child(icon(Icon::Check).text_color(rgb(theme.text)))
        })
}
impl EventEmitter<OpenChain> for TaskListView {}

impl Focusable for TaskListView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TaskListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let new_task = div()
            .id("tasks-new")
            .debug_selector(|| "tasks-new".into())
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text("New task"))
            .on_click(cx.listener(|this, _, window, cx| {
                let _ = this.workspace.update(cx, |ws, cx| ws.new_task(window, cx));
            }))
            .child(icon(Icon::Plus).text_color(rgb(theme.text_muted)))
            .child("New task");
        let jira = div()
            .id("tasks-jira")
            .debug_selector(|| "tasks-jira".into())
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text("New task from a Jira ticket"))
            .on_click(cx.listener(|this, _, window, cx| {
                let _ = this
                    .workspace
                    .update(cx, |ws, cx| ws.new_task_from_jira(window, cx));
            }))
            .child(icon(Icon::Ticket).text_color(rgb(theme.text_muted)))
            .child("Jira");
        let from_pr = div()
            .id("tasks-continue-from-pr")
            .debug_selector(|| "tasks-continue-from-pr".into())
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text(
                "New task continuing open pull requests: pick them, say what's left, then \
                Start or Run",
            ))
            .on_click(cx.listener(|this, _, window, cx| {
                let _ = this
                    .workspace
                    .update(cx, |ws, cx| ws.continue_from_pr(window, cx));
            }))
            .child(icon(Icon::GitPullRequest).text_color(rgb(theme.text_muted)))
            .child("Continue from PR");
        let tasks = self.tasks(cx);
        // Tasks that left the filter (their state changed, deleted) leave the selection.
        let filter = self.filter;
        let shown: Vec<&String> = (tasks.iter())
            .filter(|(_, state)| filter.matches(*state))
            .map(|(task, _)| &task.id)
            .collect();
        self.selected.retain(|id| shown.contains(&id));
        let bulk_bar = self.render_bulk_bar(shown.len(), cx);
        let filters = self.render_filters(&tasks, cx);
        let rows: Vec<AnyElement> = tasks
            .iter()
            .filter(|(_, state)| self.filter.matches(*state))
            .map(|(task, state)| self.render_row(task, *state, cx))
            .collect();
        let empty = rows.is_empty().then(|| {
            let text = match self.filter {
                Filter::All => "No tasks yet: + New task above, or select text and ⇧⌘T".to_string(),
                filter => format!("No tasks {}", filter.label().to_lowercase()),
            };
            div()
                .debug_selector(|| "tasks-empty".into())
                .text_color(rgb(theme.text_muted))
                .child(text)
        });
        div()
            .debug_selector(|| "tasks".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div()
                    .id("tasks-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_3()
                    // A block, not a flex column: as a column's flex item, taffy sizes the
                    // wrapping filter chips at min-content width (a chip per line) and keeps
                    // that height, leaving a gap under them once they fit on one line.
                    .child(
                        div()
                            .mb_2()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1p5()
                                    .text_color(rgb(theme.text_bright))
                                    .child(icon(Icon::Tasks).text_color(rgb(theme.text_muted)))
                                    .child("Tasks"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .child(from_pr)
                                    .child(jira)
                                    .child(new_task),
                            ),
                    )
                    .child(filters)
                    .children(bulk_bar)
                    .child(
                        div()
                            .mt_2()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(rows)
                            .children(empty),
                    ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archived_tasks_are_only_in_the_archived_filter() {
        for filter in Filter::ALL {
            let wanted = filter == Filter::Archived;
            assert_eq!(filter.matches(TaskState::Archived), wanted, "{filter:?}");
        }
        assert!(Filter::All.matches(TaskState::Finished));
        assert!(!Filter::Archived.matches(TaskState::Finished));
        assert!(!Filter::Archived.matches(TaskState::Todo));
        assert_eq!(Filter::ALL.last(), Some(&Filter::Archived));
    }
}
