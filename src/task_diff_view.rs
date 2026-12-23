//! Task diff panel: a collapsible section per agent of a task, each the agent's worktree's diff
//! (a `DiffView` in branch mode) under a heading with its repo, branch, what it's compared with
//! when that's a dependency task's branch, and +/- counts.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems, Subscription, Window,
    div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_view::DiffView;
use crate::git::LineKind;
use crate::icon::{Icon, icon};
use crate::task_view::{OpenWalkthrough, StopWalkthrough, WalkMeThrough, generating_walkthrough};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::walkthrough_view::Subject;
use crate::workspace::repo_branch;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// An agent's worktree in the task diff.
pub struct Section {
    pub name: String,
    pub repo: PathBuf,
    pub branch: String,
    pub worktree: PathBuf,
    // Its worktree's color, as the sidebar shows it.
    pub color: u32,
    pub diff: Entity<DiffView>,
    // Shown under its heading; closed ones are just the heading.
    pub open: bool,
}

pub struct TaskDiffView {
    task: String,
    sections: Vec<Section>,
    // Whether the task has a walkthrough, and whether one is being generated; set by the
    // workspace.
    has_walkthrough: bool,
    walkthrough_generating: bool,
    focus_handle: FocusHandle,
    // Redraws the headings' counts when a section's diff loads.
    _diffs_changed: Vec<Subscription>,
}

impl TaskDiffView {
    /// Task `task`'s diff, with no sections yet (see `set_sections`).
    pub fn new(task: String, cx: &mut Context<Self>) -> Self {
        Self {
            task,
            sections: Vec::new(),
            has_walkthrough: false,
            walkthrough_generating: false,
            focus_handle: cx.focus_handle(),
            _diffs_changed: Vec::new(),
        }
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Shows `sections`, keeping the diff (and whether it's open) of a worktree already shown.
    /// The first one is open when nothing was shown before.
    pub fn set_sections(&mut self, mut sections: Vec<Section>, cx: &mut Context<Self>) {
        let first = self.sections.is_empty();
        for section in &mut sections {
            if let Some(old) = self
                .sections
                .iter()
                .find(|s| s.worktree == section.worktree)
            {
                section.diff = old.diff.clone();
                section.open = old.open;
            }
        }
        if first && let Some(section) = sections.first_mut() {
            section.open = true;
        }
        self._diffs_changed = sections
            .iter()
            .map(|section| cx.observe(&section.diff, |_, _, cx| cx.notify()))
            .collect();
        self.sections = sections;
        cx.notify();
    }

    /// Shows whether the task has a walkthrough and whether one is being generated.
    pub fn set_walkthrough(&mut self, has: bool, generating: bool, cx: &mut Context<Self>) {
        self.has_walkthrough = has;
        self.walkthrough_generating = generating;
        cx.notify();
    }

    /// Whether any section's diff has changes (as loaded so far).
    pub fn has_changes(&self, cx: &gpui::App) -> bool {
        self.sections
            .iter()
            .any(|section| !section.diff.read(cx).lines().is_empty())
    }

    /// Opens or closes section `ix`.
    pub fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(section) = self.sections.get_mut(ix) {
            section.open = !section.open;
            cx.notify();
        }
    }

    // The bar over the sections: the walkthrough to open, else "Walk me through", and while one
    // is generated, that with Stop.
    fn render_walkthrough_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let task = self.task.clone();
        let button = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .rounded_sm()
            .child(icon(Icon::Route).text_color(rgb(theme.text_muted)));
        let button = if self.has_walkthrough {
            Some(
                button
                    .id("task-diff-open-walkthrough")
                    .debug_selector(|| "task-diff-open-walkthrough".into())
                    .child("Walkthrough")
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .tooltip(Tooltip::text(
                        "The walkthrough of these changes; Re-generate is in its panel",
                    ))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenWalkthrough(Subject::Task(task.clone())))
                    })),
            )
        } else if self.walkthrough_generating {
            None
        } else {
            let button = button
                .id("task-diff-walk-me-through")
                .debug_selector(|| "task-diff-walk-me-through".into())
                .child("Walk me through");
            // Disabled while no section's diff has anything: nothing to walk through.
            Some(if self.has_changes(cx) {
                button
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .tooltip(Tooltip::text(
                        "Have Claude Code write a step-by-step walkthrough of these changes: \
                        the flow first, then the code that shapes it, in the order it runs",
                    ))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(WalkMeThrough(Subject::Task(task.clone())))
                    }))
            } else {
                button
                    .text_color(rgb(theme.text_muted))
                    .tooltip(Tooltip::text(
                        "Nothing to walk through yet: the Dev agents haven't changed anything in \
                        their worktrees",
                    ))
            })
        };
        let generating = self.walkthrough_generating.then(|| {
            generating_walkthrough(&Subject::Task(self.task.clone()), "task-diff", &theme, cx)
        });
        div()
            .flex_none()
            .flex()
            .items_center()
            .gap_3()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .children(button)
            .children(generating)
            .into_any_element()
    }

    fn render_heading(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let section = &self.sections[ix];
        let diff = section.diff.read(cx);
        let vs_task = diff.vs_task().map(str::to_string);
        let lines = diff.lines();
        let added = lines.iter().filter(|l| l.kind == LineKind::Added).count();
        let removed = lines.iter().filter(|l| l.kind == LineKind::Removed).count();
        let chevron = if section.open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        div()
            .id(("task-diff-section", ix))
            .debug_selector(move || format!("task-diff-section-{ix}"))
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(format!(
                "Agent {}: everything its branch changed since it left {}, committed or not\n{}",
                section.name,
                match &vs_task {
                    Some(task) => format!("task {task}'s branch"),
                    None => "the main branch".to_string(),
                },
                section.worktree.display()
            )))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, cx)))
            .child(icon(chevron).text_color(rgb(theme.text_muted)))
            .child(icon(Icon::GitBranch).text_color(rgb(section.color)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(section.color))
                    .child(repo_branch(&section.repo, &section.branch)),
            )
            .children(vs_task.map(|task| {
                div()
                    .debug_selector(move || format!("task-diff-section-vs-{ix}"))
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("vs task {task}"))
            }))
            .child(
                div()
                    .text_color(rgb(theme.diff_added_text))
                    .child(format!("+{added}")),
            )
            .child(
                div()
                    .text_color(rgb(theme.diff_removed_text))
                    .child(format!("−{removed}")),
            )
            .into_any_element()
    }
}

impl EventEmitter<WalkMeThrough> for TaskDiffView {}
impl EventEmitter<OpenWalkthrough> for TaskDiffView {}
impl EventEmitter<StopWalkthrough> for TaskDiffView {}

impl Focusable for TaskDiffView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TaskDiffView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let mut children = Vec::new();
        if !self.sections.is_empty() {
            children.push(self.render_walkthrough_bar(cx));
        }
        for ix in 0..self.sections.len() {
            children.push(self.render_heading(ix, cx));
            let section = &self.sections[ix];
            if section.open {
                // Open sections share the height; each diff scrolls on its own.
                children.push(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(section.diff.clone())
                        .into_any_element(),
                );
            }
        }
        if self.sections.is_empty() {
            children.push(
                div()
                    .p_2()
                    .text_color(rgb(theme.text_muted))
                    .child("No agents started for this task yet.")
                    .into_any_element(),
            );
        }
        div()
            .debug_selector(|| "task-diff".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .children(children)
    }
}
