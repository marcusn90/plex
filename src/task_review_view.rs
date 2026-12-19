//! Task review panel: a collapsible section per agent of a task, each the code review of the
//! agent's worktree (a `ReviewView`), with buttons sending every section's comments to its
//! agent, or all of them to the task's lead.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems, Subscription, Window,
    div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::icon::{Icon, icon};
use crate::review_view::ReviewView;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::repo_branch;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// Emitted by the header's buttons: send every section's comments to its agent, or (`to_lead`)
/// all of them in one message to the lead.
pub struct SendAll {
    pub to_lead: bool,
}

/// An agent's worktree in the task review.
pub struct Section {
    pub name: String,
    pub repo: PathBuf,
    pub branch: String,
    pub worktree: PathBuf,
    // Its worktree's color, as the sidebar shows it.
    pub color: u32,
    pub review: Entity<ReviewView>,
    // Shown under its heading; closed ones are just the heading.
    pub open: bool,
}

pub struct TaskReviewView {
    task: String,
    sections: Vec<Section>,
    focus_handle: FocusHandle,
    // Redraws the headings' counts when comments change.
    _reviews_changed: Vec<Subscription>,
}

impl TaskReviewView {
    /// Task `task`'s review, with no sections yet (see `set_sections`).
    pub fn new(task: String, cx: &mut Context<Self>) -> Self {
        Self {
            task,
            sections: Vec::new(),
            focus_handle: cx.focus_handle(),
            _reviews_changed: Vec::new(),
        }
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// Shows `sections`, keeping the view (and whether it's open) of a worktree already shown.
    /// The first one is open when nothing was shown before.
    pub fn set_sections(&mut self, mut sections: Vec<Section>, cx: &mut Context<Self>) {
        let first = self.sections.is_empty();
        for section in &mut sections {
            if let Some(old) = self
                .sections
                .iter()
                .find(|s| s.worktree == section.worktree)
            {
                section.review = old.review.clone();
                section.open = old.open;
            }
        }
        if first && let Some(section) = sections.first_mut() {
            section.open = true;
        }
        self._reviews_changed = sections
            .iter()
            .map(|section| {
                let review = section.review.read(cx).review().clone();
                cx.observe(&review, |_, _, cx| cx.notify())
            })
            .collect();
        self.sections = sections;
        cx.notify();
    }

    /// Opens or closes section `ix`.
    pub fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(section) = self.sections.get_mut(ix) {
            section.open = !section.open;
            cx.notify();
        }
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let any = self
            .sections
            .iter()
            .any(|section| section.review.read(cx).review().read(cx).has_content());
        let button = |id: &'static str, label: &'static str, tooltip: &'static str, to_lead| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_sm()
                .when(any, |this| {
                    this.bg(rgb(theme.button))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.button_hover)))
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SendAll { to_lead })))
                })
                .when(!any, |this| {
                    this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
                })
                .child(icon(Icon::Send).text_color(rgb(theme.text)))
                .child(label)
                .tooltip(Tooltip::text(tooltip))
        };
        // Wrapping and from the left: right-aligned, buttons wider than a narrow panel would
        // stick out of its left edge, over the panel next to it.
        div()
            .flex_none()
            .flex()
            .flex_wrap()
            .gap_2()
            .p_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(button(
                "task-review-send-agents",
                "Send to agents",
                "Paste each worktree's comments into its agent's input",
                false,
            ))
            .child(button(
                "task-review-send-lead",
                "Send to lead",
                "Paste every worktree's comments, as one message, into the lead's input",
                true,
            ))
            .into_any_element()
    }

    fn render_heading(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let section = &self.sections[ix];
        let comments = section.review.read(cx).review().read(cx).comments().len();
        let chevron = if section.open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        div()
            .id(("task-review-section", ix))
            .debug_selector(move || format!("task-review-section-{ix}"))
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
                "Agent {}: comments on its worktree's diff\n{}",
                section.name,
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
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(match comments {
                        1 => "1 comment".to_string(),
                        n => format!("{n} comments"),
                    }),
            )
            .into_any_element()
    }
}

impl EventEmitter<SendAll> for TaskReviewView {}

impl Focusable for TaskReviewView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TaskReviewView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let mut children = vec![self.render_header(cx)];
        for ix in 0..self.sections.len() {
            children.push(self.render_heading(ix, cx));
            let section = &self.sections[ix];
            if section.open {
                // Open sections share the height; each review scrolls on its own.
                children.push(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(section.review.clone())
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
            .debug_selector(|| "task-review".into())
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
