//! `PrStatuses` entity: whether each worktree's branch has a pull request (`github::branch_pr`),
//! and each stacked PR part's branch (`github::named_branch_pr`), shared by a workspace's Task
//! panels, sidebar and PR panels so they don't each ask GitHub; with an open PR, the stack it's
//! in (`github::branch_stack`). Looked up only when asked (`refresh` / `ensure`), never on a timer. Also the PR badge they
//! draw.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyView, App, Context, Div, ElementId, SharedString, Stateful, Window, div, prelude::*, rems,
    rgb,
};

use crate::FONT_FAMILY;

use crate::github::{self, BranchStack, PullRequest};
use crate::icon::{Icon, icon};
use crate::stack::{Stack, StackPart};
use crate::task::{ChainPr, Task, TaskPr};
use crate::theme::Theme;

/// What's known of a worktree branch's pull request.
#[derive(Clone, Debug, PartialEq)]
pub enum PrStatus {
    // Not looked up yet, being looked up, or it can't be told (no gh, no GitHub remote, …).
    Unknown,
    NoPr,
    Pr(PullRequest),
}

// A worktree's checked-out branch (no name), or a named branch of the repo in that folder (a
// stacked PR's part).
type Key = (PathBuf, Option<String>);

/// Emitted when what's known of the stack a branch's PR is in changed: the folder, the branch
/// (`None`: the one checked out there) and the stack (`None`: not in one).
pub struct StackFound {
    pub dir: PathBuf,
    pub branch: Option<String>,
    pub stack: Option<BranchStack>,
}

pub struct PrStatuses {
    // `gh` to run; a stand-in in tests.
    gh: PathBuf,
    // A missing one is `Unknown`.
    known: HashMap<Key, PrStatus>,
    // The stacks the branches' open PRs are in; a missing one is in none (or not known).
    stacks: HashMap<Key, BranchStack>,
    // Lookups running now, so asking again doesn't start another.
    looking: HashSet<Key>,
    // Running lookups whose branch changed meanwhile: their result is dropped and they run
    // again.
    stale: HashSet<Key>,
}

impl PrStatuses {
    pub fn new(gh: PathBuf) -> Self {
        Self {
            gh,
            known: HashMap::new(),
            stacks: HashMap::new(),
            looking: HashSet::new(),
            stale: HashSet::new(),
        }
    }

    pub fn set_gh(&mut self, gh: PathBuf) {
        self.gh = gh;
    }

    pub fn get(&self, worktree: &Path) -> PrStatus {
        self.get_key(&(worktree.to_path_buf(), None))
    }

    /// The PR of `branch` (a stacked PR's part) of the repo in folder `dir`.
    pub fn get_branch(&self, dir: &Path, branch: &str) -> PrStatus {
        self.get_key(&(dir.to_path_buf(), Some(branch.to_string())))
    }

    /// The stack `worktree`'s branch's open PR is in, once looked up.
    pub fn stack(&self, worktree: &Path) -> Option<&BranchStack> {
        self.stacks.get(&(worktree.to_path_buf(), None))
    }

    /// The stack the open PR of `branch` of the repo in `dir` is in, once looked up.
    pub fn branch_stack(&self, dir: &Path, branch: &str) -> Option<&BranchStack> {
        self.stacks
            .get(&(dir.to_path_buf(), Some(branch.to_string())))
    }

    fn get_key(&self, key: &Key) -> PrStatus {
        (self.known.get(key).cloned()).unwrap_or(PrStatus::Unknown)
    }

    /// Sets what's known, e.g. from a PR panel that just looked it up (and tests).
    pub fn set(&mut self, worktree: PathBuf, status: PrStatus, cx: &mut Context<Self>) {
        self.set_key((worktree, None), status, cx);
    }

    /// `set` for `branch` of the repo in `dir`.
    pub fn set_branch(
        &mut self,
        dir: PathBuf,
        branch: String,
        status: PrStatus,
        cx: &mut Context<Self>,
    ) {
        self.set_key((dir, Some(branch)), status, cx);
    }

    fn set_key(&mut self, key: Key, status: PrStatus, cx: &mut Context<Self>) {
        if self.known.get(&key) != Some(&status) {
            self.known.insert(key, status);
            cx.notify();
        }
    }

    /// Looks up `worktree`'s PR again in the background, unless a lookup is running; what was
    /// known stays shown meanwhile.
    pub fn refresh(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        self.refresh_key((worktree.to_path_buf(), None), cx);
    }

    /// `refresh` for `branch` of the repo in `dir`.
    pub fn refresh_branch(&mut self, dir: &Path, branch: &str, cx: &mut Context<Self>) {
        self.refresh_key((dir.to_path_buf(), Some(branch.to_string())), cx);
    }

    /// `refresh` for `branch` of the repo in `dir`, if never looked up yet.
    pub fn ensure_branch(&mut self, dir: &Path, branch: &str, cx: &mut Context<Self>) {
        let key = (dir.to_path_buf(), Some(branch.to_string()));
        if !self.known.contains_key(&key) {
            self.refresh_key(key, cx);
        }
    }

    fn refresh_key(&mut self, key: Key, cx: &mut Context<Self>) {
        if !self.looking.insert(key.clone()) {
            return;
        }
        let (gh, (dir, branch)) = (self.gh.clone(), key.clone());
        let job = cx.background_spawn(async move {
            let pr = match &branch {
                Some(branch) => github::named_branch_pr(&gh, &dir, branch),
                None => github::branch_pr(&gh, &dir),
            };
            // Only an open PR is in a stack worth showing (a merged one's is over).
            let stack = match &pr {
                Ok(Some(pr)) if pr.state == "OPEN" => match &branch {
                    Some(branch) => github::branch_stack(&gh, &dir, branch),
                    None => github::checked_out_stack(&gh, &dir),
                },
                Ok(_) => Ok(None),
                Err(err) => Err(err.clone()),
            };
            (pr, stack)
        });
        cx.spawn(async move |this, cx| {
            let (found, stack) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.looking.remove(&key);
                if this.stale.remove(&key) {
                    this.refresh_key(key, cx);
                    return;
                }
                // Quietly unknown when it can't be told: a row isn't the place for gh's errors.
                let status = match found {
                    Ok(Some(pr)) => PrStatus::Pr(pr),
                    Ok(None) => PrStatus::NoPr,
                    Err(_) => PrStatus::Unknown,
                };
                this.set_key(key.clone(), status, cx);
                // What was known stays when it can't be told now.
                if let Ok(stack) = stack {
                    this.set_stack(key, stack, cx);
                }
            });
        })
        .detach();
    }

    fn set_stack(&mut self, key: Key, stack: Option<BranchStack>, cx: &mut Context<Self>) {
        if self.stacks.get(&key) == stack.as_ref() {
            return;
        }
        match &stack {
            Some(stack) => self.stacks.insert(key.clone(), stack.clone()),
            None => self.stacks.remove(&key),
        };
        let (dir, branch) = key;
        cx.emit(StackFound { dir, branch, stack });
        cx.notify();
    }

    /// Looks up `branch`'s PR (`None`: the one checked out in `dir`) and its stack again, also
    /// when a lookup is running (that one's result is dropped): e.g. just linked as a stack.
    pub fn look_again(&mut self, dir: &Path, branch: Option<&str>, cx: &mut Context<Self>) {
        let key = (dir.to_path_buf(), branch.map(str::to_string));
        if self.looking.contains(&key) {
            self.stale.insert(key);
        } else {
            self.refresh_key(key, cx);
        }
    }

    /// Forgets `worktree`'s PR and looks it up again: its branch changed (e.g. a checkout in a
    /// terminal), so what's known is another branch's.
    pub fn branch_changed(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let key = (worktree.to_path_buf(), None);
        if self.known.remove(&key).is_some() {
            cx.notify();
        }
        self.set_stack(key.clone(), None, cx);
        if self.looking.contains(&key) {
            self.stale.insert(key);
        } else {
            self.refresh_key(key, cx);
        }
    }

    /// `refresh` for a worktree never looked up yet.
    pub fn ensure(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if !self.known.contains_key(&(worktree.to_path_buf(), None)) {
            self.refresh(worktree, cx);
        }
    }
}

impl gpui::EventEmitter<StackFound> for PrStatuses {}

/// A stack found on GitHub as stack parts with their PRs, bottom first, for `stack_popover`:
/// each named by its place in it.
pub fn found_parts(stack: &BranchStack) -> Vec<(StackPart, PrStatus)> {
    (stack.prs.iter().enumerate())
        .map(|(n, found)| {
            let part = StackPart {
                name: format!("Part {}", n + 1),
                branch: found.branch.clone(),
                pr: Some(found.pr.number),
                url: found.pr.url.clone(),
                ..StackPart::default()
            };
            (part, PrStatus::Pr(found.pr.clone()))
        })
        .collect()
}

/// `open`, `draft`, `merged` or `closed`.
pub fn state_name(pr: &PullRequest) -> &'static str {
    match (pr.state.as_str(), pr.is_draft) {
        ("OPEN", true) => "draft",
        ("OPEN", false) => "open",
        ("MERGED", _) => "merged",
        _ => "closed",
    }
}

/// The theme color of `pr`'s state.
pub fn state_color(pr: &PullRequest, theme: &Theme) -> u32 {
    match state_name(pr) {
        "draft" => theme.pr_draft,
        "open" => theme.pr_open,
        "merged" => theme.pr_merged,
        _ => theme.pr_closed,
    }
}

/// A badge's tooltip: `PR #123: <title> (open) — open panel`.
pub fn tooltip(pr: &PullRequest) -> String {
    format!(
        "PR #{}: {} ({}) — open panel",
        pr.number,
        pr.title,
        state_name(pr)
    )
}

/// `pr`'s icon in its state's color and `#123`, as a button (`id`); the caller adds the
/// tooltip and click.
pub fn badge(id: impl Into<ElementId>, pr: &PullRequest, theme: &Theme) -> Stateful<Div> {
    number_badge(id, pr.number, state_color(pr, theme), theme)
}

/// The badge of a task continuing PR `pr` (one of `Task::prs`): in its state's color once `statuses`
/// looked it up on its agent's `worktree`, else muted.
pub fn task_badge(
    id: impl Into<ElementId>,
    pr: &TaskPr,
    status: PrStatus,
    theme: &Theme,
) -> Stateful<Div> {
    let color = match status {
        PrStatus::Pr(found) if found.number == pr.number => state_color(&found, theme),
        _ => theme.text_muted,
    };
    number_badge(id, pr.number, color, theme)
}

/// Worktree of `task`'s agent on the branch of its PR `pr`, once started.
pub fn pr_worktree<'a>(task: &'a Task, pr: &TaskPr) -> Option<&'a Path> {
    let agent =
        (task.agents.iter()).find(|agent| agent.repo == pr.local && agent.branch == pr.branch);
    Some(agent?.worktree.as_path())
}

/// The tooltip of a task's PR badge.
pub fn task_tooltip(pr: &TaskPr) -> String {
    format!(
        "Continues PR #{} of {} (branch {}) — open on GitHub",
        pr.number, pr.repo, pr.branch
    )
}

/// The badge of a stacked PR's part once it has a PR: in its state's color once `status` (its
/// branch's, looked up) has it, else muted with the number saved with the stack. `None` before
/// its PR is made.
pub fn part_badge(
    id: impl Into<ElementId>,
    part: &StackPart,
    status: PrStatus,
    theme: &Theme,
) -> Option<Stateful<Div>> {
    match status {
        PrStatus::Pr(pr) => Some(badge(id, &pr, theme)),
        _ => Some(number_badge(id, part.pr?, theme.text_muted, theme)),
    }
}

/// The tooltip of a stacked PR part's badge: `Logic PR #12 (open, feat-core) — open panel`.
pub fn part_tooltip(part: &StackPart, status: &PrStatus) -> String {
    let state = match status {
        PrStatus::Pr(pr) => state_name(pr),
        _ => "not looked up",
    };
    let number = match status {
        PrStatus::Pr(pr) => pr.number,
        _ => part.pr.unwrap_or_default(),
    };
    format!(
        "{} PR #{number} ({state}, {}) — open panel",
        part.name, part.branch
    )
}

/// The number of a stacked PR part's PR, as `part_badge` shows it; `None` before it's made.
pub fn part_number(part: &StackPart, status: &PrStatus) -> Option<u64> {
    match status {
        PrStatus::Pr(pr) => Some(pr.number),
        _ => part.pr,
    }
}

/// A stack's PRs as one button: the layers icon and how many PRs (`count`), in the open PR
/// color, as a button (`selector` its id and debug selector, `{selector}-count-{count}` its
/// count's); the caller adds the popover (`stack_popover`) and click.
pub fn stack_button(selector: String, count: usize, theme: &Theme) -> Stateful<Div> {
    let count_selector = format!("{selector}-count-{count}");
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .px_0p5()
        .rounded_sm()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.border)))
        .text_color(rgb(theme.pr_open))
        .child(icon(Icon::Layers).text_color(rgb(theme.pr_open)))
        .child(
            div()
                .debug_selector(move || count_selector)
                .child(count.to_string()),
        )
}

/// The popover of `stack_button` (`.hoverable_tooltip(..)`, so the mouse can move into it):
/// a row per part with a PR (`parts`, bottom first), drawn top first as the split view draws
/// the stack. Row `n` (bottom first) is `{selector}-{n}`; its number opens the PR on GitHub.
pub fn stack_popover(
    selector: String,
    parts: Vec<(StackPart, PrStatus)>,
) -> impl Fn(&mut Window, &mut App) -> AnyView {
    move |_, cx| {
        let (selector, parts) = (selector.clone(), parts.clone());
        cx.new(|_| StackPopover { selector, parts }).into()
    }
}

struct StackPopover {
    selector: String,
    parts: Vec<(StackPart, PrStatus)>,
}

impl Render for StackPopover {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let selector = self.selector.clone();
        let rows = (self.parts.iter().enumerate().rev()).filter_map(|(n, (part, status))| {
            let id = format!("{}-{n}", self.selector);
            let url = match status {
                PrStatus::Pr(pr) => pr.url.clone(),
                _ => part.url.clone(),
            };
            let badge = part_badge(
                SharedString::from(format!("{id}-pr")),
                part,
                status.clone(),
                &theme,
            )?
            .when(!url.is_empty(), |badge| {
                badge.on_click(move |_, _, cx| cx.open_url(&url))
            })
            .debug_selector({
                let id = id.clone();
                move || format!("{id}-pr")
            });
            let title = match status {
                PrStatus::Pr(pr) => Some(pr.title.clone()),
                _ => None,
            };
            Some(
                div()
                    .debug_selector(move || id)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(badge)
                    .children(title.map(|title| div().min_w_0().truncate().child(title)))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(format!("{} · {}", part.name, part.branch)),
                    ),
            )
        });
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_1()
            .max_w(rems(32.))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_sm()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("Stacked PRs, top first — click the stack to open the PR panel"),
            )
            .children(rows)
    }
}

/// A PR of a chain of stacked PRs across tasks as a stack part, for `stack_popover`: named by its
/// task (and layer).
pub fn chain_part(pr: &ChainPr) -> StackPart {
    let name = match pr.layer.as_str() {
        "" => format!("Task {}", pr.task),
        layer => format!("Task {} · {layer}", pr.task),
    };
    StackPart {
        name,
        branch: pr.branch.clone(),
        pr: pr.pr,
        ..StackPart::default()
    }
}

/// What's known of a chain PR's branch: looked up by name, else (an unsplit agent's branch) its
/// worktree's.
pub fn chain_status(statuses: &PrStatuses, pr: &ChainPr) -> PrStatus {
    match statuses.get_branch(&pr.worktree, &pr.branch) {
        PrStatus::Unknown if pr.layer.is_empty() => statuses.get(&pr.worktree),
        status => status,
    }
}

/// The color of an agent's stacked PRs button: highlighted once a part of its `stack` has a PR,
/// as its PR button is once its branch has one; else muted.
pub fn stack_color(stack: Option<&Stack>, theme: &Theme) -> u32 {
    match stack {
        Some(stack) if stack.parts.iter().any(|part| part.pr.is_some()) => theme.pr_open,
        _ => theme.text_muted,
    }
}

/// A PR icon and `#number` in `color`, as a button (`id`).
fn number_badge(id: impl Into<ElementId>, number: u64, color: u32, theme: &Theme) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .px_0p5()
        .rounded_sm()
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.border)))
        .text_color(rgb(color))
        .child(icon(Icon::GitPullRequest).text_color(rgb(color)))
        .child(format!("#{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stack_color_highlights_once_a_part_has_a_pr() {
        let theme = Theme::default();
        assert_eq!(stack_color(None, &theme), theme.text_muted);
        let mut stack = Stack {
            parts: vec![StackPart::default(), StackPart::default()],
            ..Stack::default()
        };
        // Split, but no PRs made yet.
        assert_eq!(stack_color(Some(&stack), &theme), theme.text_muted);
        stack.parts[1].pr = Some(13);
        assert_eq!(stack_color(Some(&stack), &theme), theme.pr_open);
    }
}
