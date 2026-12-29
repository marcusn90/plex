//! Tracked PRs (`tracked_prs`, docs/GITHUB.md "Tracked PRs"): tracking the PRs Plex makes and
//! those added from GitHub (the PR picker as a popup), grouping them into the stacks found for
//! them, untracking, where each is checked out, their "Update from main" plan, asking an agent
//! to work on one ("Ask agent…"), making a task of one, its panel (`TrackedPrView`) and its
//! walkthrough (generated in its folder, `prs/<row>`).

use std::path::{Path, PathBuf};

use gpui::{AnyElement, App, AppContext, Context, Entity, MouseButton, Window, div, prelude::*};
use gpui::{Focusable, relative, rems, rgb, rgba};
use uuid::Uuid;

use super::{PanelId, WalkBranch, Workspace, brief_message, repo_branch, walkthrough_prompt};
use crate::git;
use crate::github::{PrHit, PullRequest};
use crate::panel::PanelType;
use crate::pr_search_view::{PrSearch, PrSearchEvent};
use crate::pr_status::{PrStatus, StackFound};
use crate::stack_update::{Plan, PlanBranch};
use crate::status::Level;
use crate::task_mcp;
use crate::task_view::{
    AnswerClaude, FocusAgent, Live, OpenInWorktree, OpenPr, OpenWalkthrough, StopWalkthrough,
    TaskView, WalkMeThrough,
};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tracked_pr_view::{AskTracked, TrackedPrView};
use crate::tracked_prs::{self, Tracked, TrackedPr};
use crate::walkthrough_view::{self, Subject, WalkthroughView};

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

    /// Stops listing row `ix`, closing its panels; nothing on GitHub or in git changes.
    pub fn untrack(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = tracked_prs::remove(&mut self.tracked_prs, ix) {
            self.close_tracked_panels(&row.id(), window, cx);
            self.drop_untracked_nodes(&row, window, cx);
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// Stops listing the rows whose PRs are all merged or closed (as looked up).
    pub fn untrack_merged(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rows = std::mem::take(&mut self.tracked_prs);
        let (closed, open): (Vec<Tracked>, Vec<Tracked>) = rows
            .into_iter()
            .partition(|row| self.tracked_closed(row, cx));
        self.tracked_prs = open;
        for row in &closed {
            self.close_tracked_panels(&row.id(), window, cx);
            self.drop_untracked_nodes(row, window, cx);
        }
        if !closed.is_empty() {
            self.refresh_stack_plans(cx);
            cx.notify();
        }
    }

    /// Stops listing tracked row `id` (the sidebar's and its PR nodes' "Stop tracking").
    pub fn untrack_row(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(ix) = self.tracked_prs.iter().position(|row| row.id() == id) {
            self.untrack(ix, window, cx);
        }
    }

    /// Whether any tracked row's PRs are all merged or closed: "Remove merged" is offered.
    pub fn tracked_any_closed(&self, cx: &App) -> bool {
        (self.tracked_prs.iter()).any(|row| self.tracked_closed(row, cx))
    }

    // Takes untracked `row`'s PR nodes off the canvas, but not one still a task agent's PR.
    fn drop_untracked_nodes(&mut self, row: &Tracked, window: &mut Window, cx: &mut Context<Self>) {
        for pr in &row.prs {
            let item = crate::canvas::Item::Pr {
                repo: pr.local.clone(),
                branch: pr.branch.clone(),
            };
            if self.canvas().contains(&item) && !self.canvas_item_exists(&item) {
                self.canvas_remove(&item, window, cx);
            }
        }
    }

    // Closes tracked row `id`'s panel and walkthrough, stopping one being generated.
    fn close_tracked_panels(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let subject = Subject::Tracked(id.to_string());
        self.walkthrough_runs.remove(&subject);
        self.walkthrough_checkouts.remove(id);
        self.tracked_refusals.remove(id);
        let panels: Vec<PanelId> = (self.panels.iter())
            .filter(|panel| {
                let view = panel.view.clone();
                match panel.kind {
                    PanelType::TrackedPr => view
                        .downcast::<TrackedPrView>()
                        .is_ok_and(|view| view.read(cx).row() == id),
                    PanelType::Walkthrough => view
                        .downcast::<WalkthroughView>()
                        .is_ok_and(|view| *view.read(cx).subject() == subject),
                    _ => false,
                }
            })
            .map(|panel| panel.id)
            .collect();
        for panel in panels {
            self.remove_panel(panel, window, cx);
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

    /// The folder of tracked `row`, `~/.plex/workspaces/<workspace id>/prs/<row>`: its
    /// walkthrough is generated there (`status.json` naming its PRs); its panels are in it.
    pub fn tracked_dir(&self, row: &Tracked) -> Option<PathBuf> {
        Some(self.own_dir()?.join("prs").join(row.folder_name()))
    }

    /// Focuses tracked row `id`'s panel, or opens one to the right of the focused panel.
    pub fn open_tracked_view(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &TrackedPrView, _: &App| view.row() == id;
        if let Some((panel, _)) = self.focus_open(PanelType::TrackedPr, matches, window, cx) {
            return Some(panel);
        }
        let row = self.tracked_prs.iter().find(|row| row.id() == id)?.clone();
        if self.at_limit(&[PanelType::TrackedPr], "PR panels", cx) {
            return None;
        }
        let workspace = cx.entity();
        let entities = (
            self.pr_statuses.clone(),
            self.diff_counts.clone(),
            self.stack_updates.clone(),
        );
        let view = cx.new(|cx| TrackedPrView::new(&workspace, entities, id.to_string(), cx));
        cx.subscribe_in(&view, window, |this, _, event: &AskTracked, window, cx| {
            this.ask_tracked(&event.row, event.text.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &OpenInWorktree, window, cx| {
                this.open_new_panel(event.1, event.0.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(&view, window, |this, view, event: &OpenPr, window, cx| {
            this.show_pr(event, view.entity_id(), window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &FocusAgent, window, cx| {
            this.focus_tracked_agent(&event.0, window, cx)
        })
        .detach();
        cx.subscribe(&view, |this, _, event: &AnswerClaude, cx| {
            this.answer_claude(&event.0, &event.1, cx)
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &WalkMeThrough, window, cx| {
                this.generate_walkthrough(&event.0, window, cx);
            },
        )
        .detach();
        cx.subscribe(&view, |this, _, event: &StopWalkthrough, cx| {
            this.stop_walkthrough(&event.0, cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &OpenWalkthrough, window, cx| {
                this.open_walkthrough(&event.0, window, cx);
            },
        )
        .detach();
        let title = match row.top() {
            Some(top) if row.is_stack() => format!("Stack · {}", top.branch),
            Some(top) => format!("PR #{}", top.number),
            None => "PR".to_string(),
        };
        let dir = (self.tracked_dir(&row)).unwrap_or_else(|| self.root().to_path_buf());
        Some(self.add_panel(PanelType::TrackedPr, title, dir, view, window, cx))
    }

    /// Tracked `row`'s branches as its walkthrough panel shows them: each PR checked out here,
    /// named as its steps name it, its changes since the part below (the bottom's since its
    /// base).
    pub(super) fn tracked_walk_branches(
        &self,
        row: &Tracked,
        cx: &App,
    ) -> Vec<walkthrough_view::Branch> {
        (row.prs.iter().enumerate())
            .filter_map(|(ix, pr)| {
                let worktree = self.tracked_worktree(pr)?;
                Some(walkthrough_view::Branch {
                    name: tracked_prs::walk_name(pr),
                    place: repo_branch(&pr.local, &pr.branch),
                    color: self.color_of_worktree(&worktree, cx),
                    worktree,
                    base: Some(row.base_of(ix).to_string()),
                })
            })
            .collect()
    }

    /// Whether tracked row `id`'s branches are being checked out for its walkthrough.
    pub fn tracked_walkthrough_checking_out(&self, id: &str) -> bool {
        self.walkthrough_checkouts.contains(id)
    }

    /// Why tracked row `id`'s walkthrough couldn't be generated last, in plain words.
    pub fn tracked_refusal(&self, id: &str) -> Option<&str> {
        self.tracked_refusals.get(id).map(String::as_str)
    }

    /// Generates tracked row `id`'s walkthrough: each branch gets a worktree first, as for its
    /// agent (`check_out_branches`), in the background, and its folder a `status.json` naming
    /// its PRs; then Claude Code writes it there (`start_walkthrough`). A run going is stopped.
    pub(super) fn generate_tracked_walkthrough(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.tracked_prs.iter().find(|row| row.id() == id).cloned() else {
            return;
        };
        let Some(dir) = self.tracked_dir(&row) else {
            let text = "This workspace has no folder of its own for the walkthrough";
            return self.report(Level::Error, text, cx);
        };
        let subject = Subject::Tracked(id.to_string());
        // Being checked out for one already: that one goes on.
        if !self.walkthrough_checkouts.insert(id.to_string()) {
            return;
        }
        // A run going is replaced.
        self.walkthrough_runs.remove(&subject);
        self.tracked_refusals.remove(id);
        // Its panel says it's generating from now on.
        self.show_walkthrough_state(&subject, cx);
        let branches = self.row_branches(&row);
        // Their titles and descriptions as looked up, when they are.
        let found: Vec<Option<PullRequest>> = (row.prs.iter())
            .map(|pr| match self.tracked_status(pr, cx) {
                PrStatus::Pr(found) => Some(found),
                _ => None,
            })
            .collect();
        let local = (row.prs.first()).map_or(PathBuf::new(), |pr| pr.local.clone());
        let folder = dir.clone();
        let status_row = row.clone();
        let job = cx.background_spawn(async move {
            let (worktrees, diverged) = check_out_branches(branches)?;
            std::fs::create_dir_all(&folder)
                .and_then(|_| {
                    let status = tracked_prs::status_json(&status_row, &worktrees);
                    std::fs::write(folder.join(task_mcp::STATUS_FILE), status)
                })
                .map_err(|err| format!("Couldn't write the PR's folder: {err}"))?;
            Ok::<_, String>((worktrees, diverged))
        });
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Stopped meanwhile (`stop_walkthrough`): not started.
                let stopped = !this.walkthrough_checkouts.remove(&id);
                if let Some(root) = this.repo_of(&local).map(|repo| repo.root().to_path_buf()) {
                    this.load_worktrees(root, cx);
                }
                cx.notify();
                // Untracked meanwhile: nothing to generate.
                if !this.tracked_prs.iter().any(|row| row.id() == id) {
                    return this.show_walkthrough_state(&subject, cx);
                }
                if stopped {
                    return;
                }
                let (worktrees, diverged) = match done {
                    Ok(done) => done,
                    Err(err) => {
                        this.walkthrough_failed(&subject, err.clone(), cx);
                        this.tracked_refusals.insert(id, err);
                        return this.show_walkthrough_state(&subject, cx);
                    }
                };
                for branch in &diverged {
                    let text = format!(
                        "Branch {branch} and origin's have commits the other lacks (or it has \
                        uncommitted changes): it's walked through as it is here"
                    );
                    this.report(Level::Warning, text, cx);
                }
                let branches = walk_branches(&row, &worktrees, &found);
                let prompt = walkthrough_prompt(&subject, &branches);
                this.start_walkthrough(&subject, dir, &worktrees, prompt, window, cx);
            });
        })
        .detach();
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
        // From the canvas menu: the picked rows' nodes go where it was opened.
        let at = self.canvas_open_place();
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
            move |this, _, event: &PrSearchEvent, window, cx| {
                if let PrSearchEvent::Continue(hits) = event {
                    // A stack's PRs join into one row by their bases.
                    for hit in hits {
                        this.track_prs(vec![TrackedPr::from_hit(hit)], cx);
                    }
                    if let Some(at) = at.filter(|_| this.canvas_mode()) {
                        this.canvas_add_picked(hits, at, cx);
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

    /// The tracked row (`Tracked::id`) whose "Ask agent…" box is open.
    pub fn asking(&self) -> Option<&str> {
        self.asking.as_ref().map(|(id, _)| id.as_str())
    }

    /// Opens the "Ask agent…" box under tracked row `id`, focused.
    pub fn start_ask(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| TextInput::new(false, "What should the agent do?", cx));
        input.focus_handle(cx).focus(window);
        self.asking = Some((id.to_string(), input));
        cx.notify();
    }

    /// The "Ask agent…" box of tracked row `id`, while it's open: Enter sends, Esc cancels.
    pub fn render_ask_input(&self, id: &str, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let input = match &self.asking {
            Some((asking, input)) if asking == id => input.clone(),
            _ => return None,
        };
        Some(
            div()
                .id("tracked-ask-input")
                .debug_selector(|| "tracked-ask-input".into())
                .flex()
                .items_center()
                .h(rems(1.5))
                .mx_1()
                .my_0p5()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.button))
                .text_xs()
                .child(div().flex_1().min_w_0().child(input))
                // The box's enter goes on to here (a single-line box doesn't use it).
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" => this.send_ask(window, cx),
                        "escape" => {
                            this.asking = None;
                            cx.notify();
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }

    /// Sends what's typed in the "Ask agent…" box to its row's agent (`ask_tracked`).
    fn send_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((id, input)) = &self.asking else {
            return;
        };
        let text = input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        let id = id.clone();
        self.asking = None;
        cx.notify();
        self.ask_tracked(&id, text, window, cx);
    }

    /// Asks an agent to do `instruction` on tracked row `id`: the agent still open sends it
    /// on; else each branch gets a worktree (the one it's checked out in, else a new one,
    /// fetched and fast-forwarded), in the background, then a Claude starts in the top one's
    /// with a brief (`tracked_prs::ask_brief`) ending in the instruction, saved with the row.
    pub fn ask_tracked(
        &mut self,
        id: &str,
        instruction: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.tracked_prs.iter().find(|row| row.id() == id).cloned() else {
            return;
        };
        if let Some(dir) = self.tracked_agent(&row) {
            self.submit_to(&dir, &instruction, cx);
            return;
        }
        let Some(own) = self.own_dir() else {
            let text = "This workspace has no folder of its own for the agent's brief";
            self.report(Level::Error, text, cx);
            return;
        };
        if !self.asking_rows.insert(id.to_string()) {
            return;
        }
        let numbers: Vec<String> = row.prs.iter().map(|pr| format!("#{}", pr.number)).collect();
        self.report(
            Level::Info,
            format!("Checking out the branches of PR {}…", numbers.join(", ")),
            cx,
        );
        let branches = self.row_branches(&row);
        let local = row
            .prs
            .first()
            .map(|pr| pr.local.clone())
            .unwrap_or_default();
        let file = (own.join("asks")).join(format!("{}.md", row.folder_name()));
        let job = cx.background_spawn(async move {
            let (worktrees, diverged) = check_out_branches(branches)?;
            let brief = tracked_prs::ask_brief(&row, &worktrees, &diverged, &instruction);
            let folder = file.parent().expect("in asks/");
            std::fs::create_dir_all(folder).map_err(|err| err.to_string())?;
            std::fs::write(&file, brief).map_err(|err| err.to_string())?;
            Ok::<_, String>((worktrees, diverged, file))
        });
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let done = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.asking_rows.remove(&id);
                this.tracked_checked_out(&id, &local, done, window, cx);
            });
        })
        .detach();
    }

    /// Tracked row `id`'s branches are checked out (or not: why), its brief written: its Claude
    /// starts in the top worktree (or the one open there is sent it).
    fn tracked_checked_out(
        &mut self,
        id: &str,
        local: &Path,
        done: Result<(Vec<PathBuf>, Vec<String>, PathBuf), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(root) = self.repo_of(local).map(|repo| repo.root().to_path_buf()) {
            self.load_worktrees(root, cx);
        }
        let (worktrees, diverged, brief) = match done {
            Ok(done) => done,
            Err(err) => {
                self.report(Level::Error, err, cx);
                return;
            }
        };
        for branch in &diverged {
            let text = format!(
                "Branch {branch} and origin's have commits the other lacks (or it has \
                uncommitted changes), so it wasn't updated: the agent is told to merge it first"
            );
            self.report(Level::Warning, text, cx);
        }
        let Some(top) = worktrees.last().cloned() else {
            return;
        };
        let message = brief_message(&brief);
        // A Claude already open there (not this row's) is asked instead of starting another.
        if self.claude_in(&top).is_some() {
            self.submit_to(&top, &message, cx);
        } else if self
            .open_claude(
                Uuid::new_v4(),
                false,
                Some(&message),
                top.clone(),
                window,
                cx,
            )
            .is_none()
        {
            return;
        }
        if let Some(row) = self.tracked_prs.iter_mut().find(|row| row.id() == id) {
            row.agent = Some(top);
        }
        cx.notify();
    }

    /// Each of `row`'s PRs' repo, branch and the worktree it's checked out in, if it is: what
    /// `check_out_branches` takes.
    pub(super) fn row_branches(&self, row: &Tracked) -> Vec<(PathBuf, String, Option<PathBuf>)> {
        (row.prs.iter())
            .map(|pr| {
                (
                    pr.local.clone(),
                    pr.branch.clone(),
                    self.tracked_worktree(pr),
                )
            })
            .collect()
    }

    /// Whether tracked row `id`'s branches are being checked out for its agent.
    pub fn tracked_asking(&self, id: &str) -> bool {
        self.asking_rows.contains(id)
    }

    /// The worktree of `row`'s agent while its Claude is open; `None` once it's closed.
    pub fn tracked_agent(&self, row: &Tracked) -> Option<PathBuf> {
        let dir = row.agent.as_ref()?;
        self.claude_in(dir).is_some().then(|| dir.clone())
    }

    /// What `row`'s agent is doing, as task agents' rows show it, with its worktree.
    pub fn tracked_live(&self, row: &Tracked) -> Option<(PathBuf, Live)> {
        let dir = self.tracked_agent(row)?;
        let live = self.claude_live(&dir, None);
        Some((dir, live))
    }

    /// The free answer box of the agent in `dir`, for a question it asks.
    pub fn tracked_answer_input(
        &mut self,
        dir: &Path,
        cx: &mut Context<Self>,
    ) -> Entity<TextInput> {
        (self.tracked_answers.entry(dir.to_path_buf()))
            .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or type an answer…", cx)))
            .clone()
    }

    /// Focuses the Claude open in `dir` (a tracked row's agent).
    pub fn focus_tracked_agent(&mut self, dir: &Path, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.claude_in(dir) {
            self.focus_panel_id(id, window, cx);
        }
    }

    /// Opens New task's form with tracked row `id`'s PRs picked, as Continue from PR does.
    pub fn task_from_tracked(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let row = self
            .tracked_prs
            .iter()
            .find(|row| row.id() == id)
            .cloned()?;
        let hits: Vec<PrHit> = (row.prs.iter())
            .map(|pr| PrHit {
                repo: pr.repo.clone(),
                local: pr.local.clone(),
                number: pr.number,
                url: pr.url.clone(),
                title: match self.tracked_status(pr, cx) {
                    PrStatus::Pr(found) => found.title,
                    _ => String::new(),
                },
                body: String::new(),
                is_draft: false,
                base_ref_name: pr.base.clone(),
                head_ref_name: pr.branch.clone(),
                is_cross_repository: false,
                author: String::new(),
            })
            .collect();
        let panel = self.new_task(window, cx)?;
        let view = self
            .panel(panel)?
            .view
            .clone()
            .downcast::<TaskView>()
            .ok()?;
        self.pick_prs(view, &hits, cx);
        Some(panel)
    }
}

/// Gives each of `branches` (repo, branch, where it's checked out) a worktree: the one it's in,
/// fast-forwarded to origin's when it can be, else a new one (`git::checkout_worktree`). Returns
/// them in order, with the branches still behind origin's (diverged, or uncommitted changes);
/// why not, in plain words. Blocking.
pub(super) fn check_out_branches(
    branches: Vec<(PathBuf, String, Option<PathBuf>)>,
) -> Result<(Vec<PathBuf>, Vec<String>), String> {
    let mut worktrees = Vec::new();
    let mut diverged = Vec::new();
    for (local, branch, checked_out) in branches {
        let worktree = match checked_out {
            Some(worktree) => {
                // Refused when dirty or diverged: left as it is (and said by the caller).
                let _ = git::pull_ff(&worktree, &branch);
                worktree
            }
            None => git::checkout_worktree(&local, &branch)
                .map_err(|err| format!("Couldn't check out {branch}: {err}"))?,
        };
        // Still behind origin's: it diverged (or has uncommitted changes).
        if git::behind_remote(&worktree, &branch).is_some_and(|behind| behind > 0) {
            diverged.push(branch);
        }
        worktrees.push(worktree);
    }
    Ok((worktrees, diverged))
}

/// `row`'s PRs as its walkthrough's prompt lists them, checked out in `worktrees`: each named
/// as its steps name it, with its title and description when looked up (`found`), its changes
/// since the part below (the bottom's since its base).
fn walk_branches(
    row: &Tracked,
    worktrees: &[PathBuf],
    found: &[Option<PullRequest>],
) -> Vec<WalkBranch> {
    (row.prs.iter().zip(worktrees).enumerate())
        .map(|(ix, (pr, worktree))| {
            let base = row.base_of(ix);
            let mut about = format!("PR #{}", pr.number);
            if let Some(Some(found)) = found.get(ix) {
                if !found.title.is_empty() {
                    about.push_str(&format!(" \"{}\"", found.title));
                }
                // On one line, and short: the code says the rest.
                let body = found.body.split_whitespace().collect::<Vec<_>>().join(" ");
                if !body.is_empty() {
                    let short: String = body.chars().take(400).collect();
                    let more = if short.len() < body.len() { "…" } else { "" };
                    about.push_str(&format!(" (its description: {short}{more})"));
                }
            }
            WalkBranch {
                name: tracked_prs::walk_name(pr),
                repo: pr.local.clone(),
                branch: pr.branch.clone(),
                worktree: worktree.clone(),
                base: Some(format!(
                    "{about} merges into `{base}`: its changes are since that branch \
                    (`git merge-base {base} HEAD`, or `origin/{base}` if there's no local \
                    `{base}`)"
                )),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(number: u64, branch: &str, base: &str) -> TrackedPr {
        TrackedPr {
            repo: "me/plex".into(),
            local: PathBuf::from("/code/plex"),
            number,
            url: format!("https://github.com/me/plex/pull/{number}"),
            branch: branch.into(),
            base: base.into(),
        }
    }

    #[test]
    fn a_stacks_walkthrough_prompt_lists_its_prs_since_the_part_below() {
        let row = Tracked {
            prs: vec![pr(12, "a-dev", "main"), pr(13, "feat/b", "a-dev")],
            ..Tracked::default()
        };
        let worktrees = ["/wt/a", "/wt/b"].map(PathBuf::from);
        let found = PullRequest {
            number: 12,
            url: String::new(),
            title: "Add the API".into(),
            body: "Adds it.\n\nAnd tests.".into(),
            state: "OPEN".into(),
            is_draft: false,
            base_ref_name: "main".into(),
        };
        let branches = walk_branches(&row, &worktrees, &[Some(found), None]);
        let text = walkthrough_prompt(&Subject::Tracked(row.id()), &branches);
        for part in [
            "Write a walkthrough of the changes of this pull request (or stack",
            "everything since its base",
            "Its PRs, bottom first",
            "- agent a-dev: repo plex, branch `a-dev`, worktree /wt/a; PR #12 \"Add the API\" \
            (its description: Adds it. And tests.) merges into `main`: its changes are since \
            that branch (`git merge-base main HEAD`",
            // Not a valid agent name: by its number; since the part below.
            "- agent #13: repo plex, branch `feat/b`, worktree /wt/b; PR #13 merges into \
            `a-dev`",
            task_mcp::WALKTHROUGH_STYLE,
        ] {
            assert!(text.contains(part), "{part}\n\n{text}");
        }
        assert!(!text.contains("Dev agent"), "{text}");
    }
}
