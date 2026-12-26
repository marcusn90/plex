//! Tasks panel: every task of a workspace with where it is, filtered by state; proposed tasks
//! are accepted or discarded here, to-do ones started, ones with nothing running archived.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems, SharedString,
    WeakEntity, Window, div, prelude::*, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::chain_view::OpenChain;
use crate::icon::{Icon, icon, icon_button};
use crate::pr_status::{self, PrStatus};
use crate::task::{self, Task};
use crate::task_view::{
    AcceptTask, ArchiveTask, ChainAction, DeleteTask, DiscardTask, OpenLead, RUN_CHAIN_TOOLTIP,
    RUN_TOOLTIP, RunChain, RunTask, StopChain, TaskState, UnarchiveTask,
};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// Emitted by a click on a task's row: the workspace shows its panel.
pub struct ShowTask(pub String);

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
    focus_handle: FocusHandle,
}

impl TaskListView {
    pub fn new(workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Self {
        cx.observe(workspace, |_, _, cx| cx.notify()).detach();
        Self {
            workspace: workspace.downgrade(),
            filter: Filter::All,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn filter(&self) -> Filter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: Filter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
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
        let actions: Vec<AnyElement> = match state {
            TaskState::Proposed => {
                let (accept, discard) = (id.clone(), id.clone());
                vec![
                    button("accept", Icon::Check, "Accept: keep it as a task to do")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(AcceptTask(accept.clone()));
                        }))
                        .into_any_element(),
                    button("discard", Icon::Close, "Discard: delete the proposed task")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DiscardTask(discard.clone()));
                        }))
                        .into_any_element(),
                ]
            }
            TaskState::Todo | TaskState::Blocked => {
                let (start, run, chain) = (id.clone(), id.clone(), id.clone());
                let chain = match ChainAction::of(task.chained, state) {
                    Some(ChainAction::Stop) => Some(
                        button(
                            "stop-chain",
                            Icon::Stop,
                            "Stop chain: don't run it when its dependencies are done",
                        )
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(StopChain(chain.clone()));
                        }))
                        .into_any_element(),
                    ),
                    Some(ChainAction::Run) => Some(
                        button("run-chain", Icon::Chain, RUN_CHAIN_TOOLTIP)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                cx.stop_propagation();
                                cx.emit(RunChain(chain.clone()));
                            }))
                            .into_any_element(),
                    ),
                    None => None,
                };
                let mut actions = vec![
                    button("start", Icon::Play, "Start: start the task's lead")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(OpenLead(start.clone()));
                        }))
                        .into_any_element(),
                    button("run", Icon::Run, RUN_TOOLTIP)
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(RunTask(run.clone()));
                        }))
                        .into_any_element(),
                ];
                actions.extend(chain);
                actions
            }
            TaskState::Archived => {
                let (unarchive, delete) = (id.clone(), id.clone());
                vec![
                    button(
                        "unarchive",
                        Icon::ArchiveRestore,
                        "Unarchive: back to where it was",
                    )
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(UnarchiveTask(unarchive.clone()));
                    }))
                    .into_any_element(),
                    button("delete", Icon::Close, "Delete the task…")
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(DeleteTask(delete.clone()));
                        }))
                        .into_any_element(),
                ]
            }
            _ => Vec::new(),
        };
        let actions = actions
            .into_iter()
            .chain(self.render_archive(task, state, cx));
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
    /// Archive on a row `task::can_archive` lets through; muted, saying why, while unfinished
    /// tasks depend on it (the workspace refuses it then).
    fn render_archive(
        &self,
        task: &Task,
        state: TaskState,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !task::can_archive(state) {
            return None;
        }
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
                cx.emit(ArchiveTask(id.clone()));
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
impl EventEmitter<OpenLead> for TaskListView {}
impl EventEmitter<RunTask> for TaskListView {}
impl EventEmitter<AcceptTask> for TaskListView {}
impl EventEmitter<DiscardTask> for TaskListView {}
impl EventEmitter<RunChain> for TaskListView {}
impl EventEmitter<StopChain> for TaskListView {}
impl EventEmitter<OpenChain> for TaskListView {}
impl EventEmitter<ArchiveTask> for TaskListView {}
impl EventEmitter<UnarchiveTask> for TaskListView {}
impl EventEmitter<DeleteTask> for TaskListView {}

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
