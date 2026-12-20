//! `PrStatuses` entity: whether each worktree's branch has a pull request (`github::branch_pr`),
//! and each stacked PR part's branch (`github::named_branch_pr`), shared by a workspace's Task
//! panels, sidebar and PR panels so they don't each ask GitHub.
//! Looked up only when asked (`refresh` / `ensure`), never on a timer. Also the PR badge they
//! draw.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Context, Div, ElementId, Stateful, div, prelude::*, rgb};

use crate::github::{self, PullRequest};
use crate::icon::{Icon, icon};
use crate::stack::{Stack, StackPart};
use crate::task::{Task, TaskPr};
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

pub struct PrStatuses {
    // `gh` to run; a stand-in in tests.
    gh: PathBuf,
    // A missing one is `Unknown`.
    known: HashMap<Key, PrStatus>,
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
            match branch {
                Some(branch) => github::named_branch_pr(&gh, &dir, &branch),
                None => github::branch_pr(&gh, &dir),
            }
        });
        cx.spawn(async move |this, cx| {
            let found = job.await;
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
                this.set_key(key, status, cx);
            });
        })
        .detach();
    }

    /// Forgets `worktree`'s PR and looks it up again: its branch changed (e.g. a checkout in a
    /// terminal), so what's known is another branch's.
    pub fn branch_changed(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let key = (worktree.to_path_buf(), None);
        if self.known.remove(&key).is_some() {
            cx.notify();
        }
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
