//! `PrStatuses` entity: whether each worktree's branch has a pull request (`github::branch_pr`),
//! shared by a workspace's Task panels, sidebar and PR panels so they don't each ask GitHub.
//! Looked up only when asked (`refresh` / `ensure`), never on a timer. Also the PR badge they
//! draw.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Context, Div, ElementId, Stateful, div, prelude::*, rgb};

use crate::github::{self, PullRequest};
use crate::icon::{Icon, icon};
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

pub struct PrStatuses {
    // `gh` to run; a stand-in in tests.
    gh: PathBuf,
    // By worktree path; a missing one is `Unknown`.
    known: HashMap<PathBuf, PrStatus>,
    // Lookups running now, so asking again doesn't start another.
    looking: HashSet<PathBuf>,
    // Running lookups whose branch changed meanwhile: their result is dropped and they run
    // again.
    stale: HashSet<PathBuf>,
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
        (self.known.get(worktree).cloned()).unwrap_or(PrStatus::Unknown)
    }

    /// Sets what's known, e.g. from a PR panel that just looked it up (and tests).
    pub fn set(&mut self, worktree: PathBuf, status: PrStatus, cx: &mut Context<Self>) {
        if self.known.get(&worktree) != Some(&status) {
            self.known.insert(worktree, status);
            cx.notify();
        }
    }

    /// Looks up `worktree`'s PR again in the background, unless a lookup is running; what was
    /// known stays shown meanwhile.
    pub fn refresh(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if !self.looking.insert(worktree.to_path_buf()) {
            return;
        }
        let (gh, dir) = (self.gh.clone(), worktree.to_path_buf());
        let job = cx.background_spawn(async move { github::branch_pr(&gh, &dir) });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let found = job.await;
            let _ = this.update(cx, |this, cx| {
                this.looking.remove(&worktree);
                if this.stale.remove(&worktree) {
                    this.refresh(&worktree, cx);
                    return;
                }
                // Quietly unknown when it can't be told: a row isn't the place for gh's errors.
                let status = match found {
                    Ok(Some(pr)) => PrStatus::Pr(pr),
                    Ok(None) => PrStatus::NoPr,
                    Err(_) => PrStatus::Unknown,
                };
                this.set(worktree, status, cx);
            });
        })
        .detach();
    }

    /// Forgets `worktree`'s PR and looks it up again: its branch changed (e.g. a checkout in a
    /// terminal), so what's known is another branch's.
    pub fn branch_changed(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if self.known.remove(worktree).is_some() {
            cx.notify();
        }
        if self.looking.contains(worktree) {
            self.stale.insert(worktree.to_path_buf());
        } else {
            self.refresh(worktree, cx);
        }
    }

    /// `refresh` for a worktree never looked up yet.
    pub fn ensure(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if !self.known.contains_key(worktree) {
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

/// The badge of a task continuing PR `pr` (`Task::pr`): in its state's color once `statuses`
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

/// Worktree of `task`'s agent on its PR's branch, once started.
pub fn pr_worktree(task: &Task) -> Option<(&TaskPr, &Path)> {
    let pr = task.pr.as_ref()?;
    let agent =
        (task.agents.iter()).find(|agent| agent.repo == pr.local && agent.branch == pr.branch);
    Some((pr, agent?.worktree.as_path()))
}

/// The tooltip of a task's PR badge.
pub fn task_tooltip(pr: &TaskPr) -> String {
    format!(
        "Continues PR #{} of {} (branch {}) — open on GitHub",
        pr.number, pr.repo, pr.branch
    )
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
