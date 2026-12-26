//! "Finish chain…" confirm, also the Tasks panel's bulk Finish: tasks (a chain's dependencies
//! first, or those selected) with their agents' worktrees, what removing each would lose and
//! whether to remove it; finishes the started ones at once (`Workspace::finish_tasks`), leaving
//! the others as they are.

use std::path::PathBuf;

use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, Focusable, Rems, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::git::WorktreeLoss;
use crate::icon::{Icon, icon};
use crate::task;
use crate::task_view::{TaskState, loss_text};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// A task as the confirm lists it; set by the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainTask {
    pub id: String,
    pub title: String,
    pub state: TaskState,
    pub worktrees: Vec<ChainWorktree>,
}

impl ChainTask {
    /// Finished by the confirm (`task::can_finish`); the others are left as they are.
    pub fn finishes(&self) -> bool {
        task::can_finish(self.state)
    }
}

/// An agent's worktree of a task the confirm finishes.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainWorktree {
    pub worktree: PathBuf,
    // The agent's name and "repo · branch".
    pub name: String,
    pub place: String,
    // What removing it would lose; `None` while checked.
    pub loss: Option<Result<WorktreeLoss, String>>,
    // "Also remove the worktree", ticked by default as Finish task… removes them all.
    pub remove: bool,
}

/// Emitted by "Finish N tasks": the workspace finishes `tasks`, removing the worktrees in
/// `remove` (and their branches if `delete_branches`), then closes the confirm. `chain`: the
/// task whose chain it was opened for (its queued run stops), `None` for a list of tasks.
pub struct ConfirmFinishChain {
    pub chain: Option<String>,
    pub tasks: Vec<String>,
    pub remove: Vec<PathBuf>,
    pub delete_branches: bool,
}

/// Emitted by Cancel: the workspace closes the confirm.
pub struct CancelFinishChain;

pub struct FinishChainView {
    // The task it was opened from, for "Finish chain…": the chain is the one it's in. `None`
    // for the Tasks panel's selected tasks.
    chain: Option<String>,
    tasks: Vec<ChainTask>,
    delete_branches: bool,
    focus_handle: FocusHandle,
}

impl FinishChainView {
    pub fn new(chain: Option<String>, tasks: Vec<ChainTask>, cx: &mut Context<Self>) -> Self {
        Self {
            chain,
            tasks,
            delete_branches: false,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn chain(&self) -> Option<&str> {
        self.chain.as_deref()
    }

    pub fn tasks(&self) -> &[ChainTask] {
        &self.tasks
    }

    /// What removing each worktree would lose, once checked.
    pub fn set_losses(
        &mut self,
        losses: Vec<(PathBuf, Result<WorktreeLoss, String>)>,
        cx: &mut Context<Self>,
    ) {
        for (path, loss) in losses {
            let rows = self.tasks.iter_mut().flat_map(|task| &mut task.worktrees);
            for row in rows.filter(|row| row.worktree == path) {
                row.loss = Some(loss.clone());
            }
        }
        cx.notify();
    }

    /// Ticks or unticks "Also remove the worktree" of `worktree`.
    pub fn toggle_remove(&mut self, worktree: &PathBuf, cx: &mut Context<Self>) {
        let rows = self.tasks.iter_mut().flat_map(|task| &mut task.worktrees);
        for row in rows.filter(|row| row.worktree == *worktree) {
            row.remove = !row.remove;
        }
        cx.notify();
    }

    pub fn toggle_delete_branches(&mut self, cx: &mut Context<Self>) {
        self.delete_branches = !self.delete_branches;
        cx.notify();
    }

    // Still checking what a worktree to remove would lose: not confirmed until known.
    fn checking(&self) -> bool {
        (self.tasks.iter().filter(|task| task.finishes()))
            .flat_map(|task| &task.worktrees)
            .any(|row| row.remove && row.loss.is_none())
    }

    /// Emits the confirm, for the workspace to finish them.
    pub fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.checking() {
            return;
        }
        let finishing = self.tasks.iter().filter(|task| task.finishes());
        let remove = (finishing.clone())
            .flat_map(|task| &task.worktrees)
            .filter(|row| row.remove)
            .map(|row| row.worktree.clone())
            .collect();
        cx.emit(ConfirmFinishChain {
            chain: self.chain.clone(),
            tasks: finishing.map(|task| task.id.clone()).collect(),
            remove,
            delete_branches: self.delete_branches,
        });
    }

    fn render_task(&self, chain_task: &ChainTask, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let finishes = chain_task.finishes();
        let id = chain_task.id.clone();
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(if finishes {
                        theme.text_bright
                    } else {
                        theme.text_muted
                    }))
                    .child(format!("{} · {}", chain_task.id, chain_task.title)),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child(match finishes {
                        true => chain_task.state.label().to_string(),
                        false => format!("{}: left as it is", chain_task.state.label()),
                    }),
            );
        let rows = (chain_task.worktrees.iter().enumerate())
            .filter(|_| finishes)
            .map(|(ix, row)| {
                let selector = format!("finish-chain-worktree-{id}-{ix}");
                let worktree = row.worktree.clone();
                let loss = match &row.loss {
                    Some(loss) => loss_text(loss),
                    None => "checking what removing it would lose…".to_string(),
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .pl_3()
                    .child(
                        div()
                            .whitespace_normal()
                            .child(format!("{} · {}: {loss}", row.name, row.place)),
                    )
                    .child(
                        tick(selector, row.remove, "Also remove the worktree", &theme).on_click(
                            cx.listener(move |this, _, _, cx| this.toggle_remove(&worktree, cx)),
                        ),
                    )
            });
        let selector = format!("finish-chain-task-{id}");
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(rgb(theme.header))
            .child(heading)
            .children(rows)
            .into_any_element()
    }
}

/// A checkbox row: `label` after a box, checked when `on`. Selected as `selector`.
fn tick(
    selector: String,
    on: bool,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(gpui::SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .gap_1()
        .cursor_pointer()
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(LINE_HEIGHT)
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .when(on, |this| {
                    this.child(icon(Icon::Check).text_color(rgb(theme.text)))
                }),
        )
        .child(label)
}

impl EventEmitter<ConfirmFinishChain> for FinishChainView {}
impl EventEmitter<CancelFinishChain> for FinishChainView {}

impl Focusable for FinishChainView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FinishChainView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let count = self.tasks.iter().filter(|task| task.finishes()).count();
        let checking = self.checking();
        let tasks: Vec<AnyElement> = (self.tasks.clone().iter())
            .map(|task| self.render_task(task, cx))
            .collect();
        let delete = tick(
            "finish-chain-delete-branches".into(),
            self.delete_branches,
            "Also delete the branches of the worktrees removed",
            &theme,
        )
        .on_click(cx.listener(|this, _, _, cx| this.toggle_delete_branches(cx)));
        let tasks_word = if count == 1 { "task" } else { "tasks" };
        let finish = div()
            .id("finish-chain-confirm")
            .debug_selector(|| "finish-chain-confirm".into())
            .px_2()
            .py_1()
            .rounded_sm()
            .when(!checking && count > 0, |this| {
                this.bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
            })
            .when(checking || count == 0, |this| {
                this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
            })
            .child(format!("Finish {count} {tasks_word}"));
        let cancel = div()
            .id("finish-chain-cancel")
            .debug_selector(|| "finish-chain-cancel".into())
            .px_2()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(match self.chain {
                Some(_) => "Keep the chain's tasks going",
                None => "Keep the tasks going",
            }))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(CancelFinishChain)))
            .child("Cancel");
        let what = match self.chain {
            Some(_) => "the chain's started tasks",
            None => "the selected tasks",
        };
        div()
            .debug_selector(|| "finish-chain".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div()
                    .id("finish-chain-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().whitespace_normal().child(format!(
                        "Finish {what}: their agents' panels and their lead, diff and review \
                        close, and the worktrees ticked are removed. The others are left as \
                        they are."
                    )))
                    .children(tasks)
                    .child(delete)
                    .child(div().flex().gap_2().child(cancel).child(finish)),
            )
    }
}
