//! Tracked PRs (`tracked_prs`, docs/GITHUB.md "Tracked PRs"): tracking the PRs Plex makes and
//! those added from GitHub (the PR picker as a popup), grouping them into the stacks found for
//! them, untracking, where each is checked out, and their "Update from main" plan.

use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, AppContext, Context, Entity, MouseButton, Window, div, prelude::*};
use gpui::{relative, rems, rgb, rgba};

use super::Workspace;
use crate::github::PullRequest;
use crate::pr_search_view::{PrSearch, PrSearchEvent};
use crate::pr_status::{PrStatus, StackFound};
use crate::stack_update::{Plan, PlanBranch};
use crate::theme::Theme;
use crate::tracked_prs::{self, Tracked, TrackedPr};

impl Workspace {
    /// The PRs and stacks the sidebar's PRs section lists.
    pub fn tracked_prs(&self) -> &[Tracked] {
        &self.tracked_prs
    }

    /// Tracks `prs` (one, or a stack bottom first), grouped with the rows of their stack, then
    /// looks them up (their state, and the stack each is in on GitHub).
    pub fn track_prs(&mut self, prs: Vec<TrackedPr>, cx: &mut Context<Self>) {
        let mut stacks = Vec::new();
        {
            let statuses = self.pr_statuses.read(cx);
            for pr in &prs {
                if let Some(stack) = statuses.branch_stack(&pr.local, &pr.branch) {
                    stacks.push((pr.local.clone(), stack.clone()));
                }
            }
        }
        let mut changed = tracked_prs::add(&mut self.tracked_prs, prs);
        // A stack already found on GitHub for one of them groups it now; one found later, once
        // looked up (`tracked_stack_found`).
        for (local, stack) in &stacks {
            changed |= tracked_prs::group_stack(&mut self.tracked_prs, local, stack);
        }
        if changed {
            self.look_up_tracked(cx);
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// Stops listing row `ix`; nothing on GitHub or in git changes.
    pub fn untrack(&mut self, ix: usize, cx: &mut Context<Self>) {
        if tracked_prs::remove(&mut self.tracked_prs, ix).is_some() {
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// Stops listing the rows whose PRs are all merged or closed (as looked up).
    pub fn untrack_merged(&mut self, cx: &mut Context<Self>) {
        let before = self.tracked_prs.len();
        let rows = std::mem::take(&mut self.tracked_prs);
        self.tracked_prs = (rows.into_iter())
            .filter(|row| !self.tracked_closed(row, cx))
            .collect();
        if self.tracked_prs.len() != before {
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// Whether stack row `id` (`Tracked::id`) is expanded to its parts in the sidebar.
    pub fn tracked_expanded(&self, id: &str) -> bool {
        self.expanded_tracked.contains(id)
    }

    /// Expands stack row `id` to its parts, or collapses it again; not saved.
    pub fn toggle_tracked_expanded(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.expanded_tracked.remove(id) {
            self.expanded_tracked.insert(id.to_string());
        }
        cx.notify();
    }

    /// What's known of tracked `pr`, looked up by branch in its repo.
    pub fn tracked_status(&self, pr: &TrackedPr, cx: &App) -> PrStatus {
        match self.pr_statuses.read(cx).get_branch(&pr.local, &pr.branch) {
            // A newer PR on the branch than the one tracked isn't it.
            PrStatus::Pr(found) if found.number != pr.number => PrStatus::Unknown,
            status => status,
        }
    }

    /// Whether every PR of `row` is merged or closed, as looked up.
    pub fn tracked_closed(&self, row: &Tracked, cx: &App) -> bool {
        (row.prs.iter()).all(|pr| {
            matches!(self.tracked_status(pr, cx), PrStatus::Pr(found) if found.state != "OPEN")
        })
    }

    /// Where `pr`'s branch is checked out in its repo, if it is.
    pub fn tracked_worktree(&self, pr: &TrackedPr) -> Option<PathBuf> {
        let repo = self.repos.iter().find(|repo| repo.root() == pr.local)?;
        let worktree = (repo.worktrees().iter())
            .find(|worktree| worktree.branch.as_deref() == Some(pr.branch.as_str()))?;
        Some(worktree.path.clone())
    }

    /// The task whose PR (or agent's branch) `pr` is, not finished.
    pub fn tracked_task(&self, pr: &TrackedPr) -> Option<&str> {
        let task = self.tasks.iter().filter(|task| !task.done).find(|task| {
            (task.prs.iter()).any(|p| p.local == pr.local && p.number == pr.number)
                || (task.agents.iter()).any(|agent| {
                    agent.repo == pr.local
                        && (agent.branch == pr.branch || agent.pr_branches().contains(&pr.branch))
                })
        })?;
        Some(&task.id)
    }

    /// Opens `pr`'s PR panel where its branch is checked out, else its page on GitHub.
    pub fn open_tracked_pr(&mut self, pr: &TrackedPr, window: &mut Window, cx: &mut Context<Self>) {
        match self.tracked_worktree(pr) {
            Some(worktree) => {
                self.open_pr(worktree, window, cx);
            }
            None if !pr.url.is_empty() => cx.open_url(&pr.url),
            None => {}
        }
    }

    /// The "Update from main" plan of `row`: its open PRs' branches bottom first, onto the
    /// bottom one's base; `None` once all are merged or closed, or its repo isn't here.
    pub fn tracked_plan(&self, row: &Tracked, cx: &App) -> Option<Plan> {
        let open: Vec<(&TrackedPr, Option<PullRequest>)> = (row.prs.iter())
            .filter_map(|pr| match self.tracked_status(pr, cx) {
                PrStatus::Pr(found) if found.state != "OPEN" => None,
                PrStatus::Pr(found) => Some((pr, Some(found))),
                _ => Some((pr, None)),
            })
            .collect();
        let (bottom, found) = open.first()?;
        let repo = self.repos.iter().find(|repo| repo.root() == bottom.local)?;
        // What it merges into now (a merged PR below retargets it), else as tracked.
        let base = found.as_ref().map_or(&bottom.base, |pr| &pr.base_ref_name);
        let agents: Vec<_> = (self.tasks.iter().filter(|task| !task.done))
            .flat_map(|task| &task.agents)
            .collect();
        let branches = (open.iter())
            .map(|(pr, _)| {
                let worktree = self.tracked_worktree(pr);
                // A task agent works there: a conflict is its to resolve.
                let agent = (agents.iter()).any(|agent| {
                    agent.repo == pr.local
                        && agent.branch == pr.branch
                        && Some(&agent.worktree) == worktree.as_ref()
                });
                PlanBranch {
                    branch: pr.branch.clone(),
                    worktree,
                    agent,
                    split: None,
                    pr: Some(pr.number),
                }
            })
            .collect();
        Some(Plan {
            repo: repo.root().to_path_buf(),
            base: (!base.is_empty()).then(|| base.clone()),
            branches,
            task: None,
        })
    }

    /// Looks up the tracked PRs not looked up yet, in the background.
    pub(super) fn look_up_tracked(&mut self, cx: &mut Context<Self>) {
        let prs: Vec<(PathBuf, String)> = (self.tracked_prs.iter())
            .flat_map(|row| &row.prs)
            .filter(|pr| self.repos.iter().any(|repo| repo.root() == pr.local))
            .map(|pr| (pr.local.clone(), pr.branch.clone()))
            .collect();
        self.pr_statuses.update(cx, |statuses, cx| {
            for (local, branch) in &prs {
                statuses.ensure_branch(local, branch, cx);
            }
        });
    }

    /// Tracks the PRs of `branches` of the repo `dir` is in once looked up (just made by a PR
    /// panel or a Task / Chain panel's action): looked up again now.
    pub(super) fn track_branches(
        &mut self,
        dir: &Path,
        branches: &[String],
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.repo_of(dir).map(|repo| repo.root().to_path_buf()) else {
            return;
        };
        for branch in branches {
            self.tracking.insert((root.clone(), branch.clone()));
            self.pr_statuses.update(cx, |statuses, cx| {
                statuses.look_again(&root, Some(branch), cx)
            });
        }
    }

    /// Tracks the PRs `track_branches` waits on that were looked up; a branch without one is
    /// dropped.
    pub(super) fn track_looked_up(&mut self, cx: &mut Context<Self>) {
        if self.tracking.is_empty() {
            return;
        }
        let mut found = Vec::new();
        let mut waiting = std::collections::HashSet::new();
        {
            let statuses = self.pr_statuses.read(cx);
            for (root, branch) in self.tracking.drain() {
                match statuses.get_branch(&root, &branch) {
                    PrStatus::Pr(pr) => found.push(TrackedPr::from_pr(&root, &branch, &pr)),
                    PrStatus::NoPr => {}
                    PrStatus::Unknown => drop(waiting.insert((root, branch))),
                }
            }
        }
        self.tracking = waiting;
        // Each on its own: they join the rows of their stack by their bases.
        for pr in found {
            self.track_prs(vec![pr], cx);
        }
    }

    /// A stack found on GitHub groups the tracked rows of its PRs.
    pub(super) fn tracked_stack_found(&mut self, event: &StackFound, cx: &mut Context<Self>) {
        let Some(stack) = &event.stack else {
            return;
        };
        // Looked up from a worktree (its checked-out branch): its repo's.
        let local = match &event.branch {
            Some(_) => event.dir.clone(),
            None => match self.repo_of(&event.dir) {
                Some(repo) => repo.root().to_path_buf(),
                None => return,
            },
        };
        if tracked_prs::group_stack(&mut self.tracked_prs, &local, stack) {
            self.look_up_tracked(cx);
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// The PR picker the PRs section's "Add from GitHub" shows, if open.
    pub fn pr_picker(&self) -> Option<&Entity<PrSearch>> {
        self.pr_picker.as_ref()
    }

    /// Shows the PR picker over the panels: the PRs picked are tracked.
    pub fn open_pr_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gh = self.gh_program.clone();
        let roots: Vec<PathBuf> = (self.repos.iter())
            .map(|repo| repo.root().to_path_buf())
            .collect();
        let search = cx.new(|cx| {
            let mut search = PrSearch::new(gh, roots, window, cx);
            search.set_tracking(cx);
            search
        });
        cx.subscribe_in(
            &search,
            window,
            |this, _, event: &PrSearchEvent, window, cx| {
                if let PrSearchEvent::Continue(hits) = event {
                    // A stack's PRs join into one row by their bases.
                    for hit in hits {
                        this.track_prs(vec![TrackedPr::from_hit(hit)], cx);
                    }
                }
                this.close_pr_picker(window, cx);
            },
        )
        .detach();
        self.pr_picker = Some(search);
        cx.notify();
    }

    pub fn close_pr_picker(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pr_picker.take().is_some() {
            // Its focus is gone with it: the workspace's shortcuts still resolve.
            self.focus_handle.focus(window);
            cx.notify();
        }
    }

    /// The PR picker over a dimmed backdrop, near the top; a click on the backdrop closes it.
    pub(super) fn render_pr_picker(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let picker = self.pr_picker.clone()?;
        let theme = Theme::get(cx);
        Some(
            div()
                .id("pr-picker-backdrop")
                .debug_selector(|| "pr-picker-backdrop".into())
                .absolute()
                .inset_0()
                .flex()
                .justify_center()
                .pt(relative(0.1))
                .bg(rgba((theme.background << 8) | 0xaa))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_pr_picker(window, cx)),
                )
                .child(
                    div()
                        .w(rems(40.))
                        .max_w(relative(0.9))
                        .text_color(rgb(theme.text))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(picker),
                )
                .into_any_element(),
        )
    }
}
