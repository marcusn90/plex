//! `StackUpdates` entity: which stacks of PR branches (the workspace's `stack_update::Plan`s) are
//! behind their base, checked in the background after a throttled `git fetch`, how a PR task's
//! stack's branches stand against the ones below (`stack_update::states`), and the "Update
//! from <base>" (merging it up the stack) / "Update the PRs above" runs with each branch's progress; shared by a
//! workspace's Chain, Task and PR panels and sidebar. Also what they draw of it (`render`,
//! `render_behind_icon`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, Entity, EventEmitter, SharedString, div, prelude::*, rgb};

use crate::git;
use crate::icon::{Icon, icon, icon_button};
use crate::stack::Stack;
use crate::stack_update::{self, BranchState, Outcome, Plan, Ready, Refusal};
use crate::task;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

// The least time between two fetches of a repo for the check: stacks are looked at often.
const FETCH_EVERY: Duration = Duration::from_secs(120);

/// Where a branch of a run is.
#[derive(Clone, Debug, PartialEq)]
pub enum Step {
    Pending,
    // Plex merges (and pushes) it now.
    Merging,
    // Its merge conflicted; its task agent was asked to merge it.
    Waiting,
    // Its merge conflicted and nobody was asked: the run stops there.
    Conflict,
    Done,
    Failed(String),
}

impl Step {
    /// A word for selectors.
    pub fn id(&self) -> &'static str {
        match self {
            Step::Pending => "pending",
            Step::Merging => "merging",
            Step::Waiting => "waiting",
            Step::Conflict => "conflict",
            Step::Done => "done",
            Step::Failed(_) => "failed",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Step::Pending => "to do",
            Step::Merging => "merging…",
            Step::Waiting => "waiting on its agent",
            Step::Conflict => "conflict",
            Step::Done => "done",
            Step::Failed(_) => "failed",
        }
    }

    fn color(&self, theme: &Theme) -> u32 {
        match self {
            Step::Pending => theme.text_muted,
            Step::Merging => theme.agent_working,
            Step::Waiting => theme.agent_permission,
            Step::Conflict => theme.warning,
            Step::Done => theme.agent_done,
            Step::Failed(_) => theme.error,
        }
    }
}

/// An "Update from <base>" run (merging it up the stack), or without the base an "Update the
/// PRs above" one.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub plan: Plan,
    // Merges the base into the bottom branch first.
    pub from_base: bool,
    // Once fetched and checked: the base and each branch's worktree.
    pub ready: Option<Ready>,
    pub steps: Vec<Step>,
    pub refusal: Option<Refusal>,
    // Checking, or a step's git running: its buttons wait.
    pub busy: bool,
}

impl Run {
    /// The step being worked on, or the one it stopped at.
    fn current(&self) -> Option<usize> {
        self.steps.iter().position(|step| *step != Step::Done)
    }

    pub fn finished(&self) -> bool {
        self.ready.is_some() && self.current().is_none()
    }

    /// What step `ix` merges in, short and as a ref; `None` before it's ready.
    fn merges_in(&self, ix: usize) -> Option<(String, String)> {
        Some(self.plan.merges_in(ix, &self.ready.as_ref()?.base))
    }

    /// "Update from <base>" or "Update the PRs above".
    pub fn title(&self) -> String {
        match (self.from_base, &self.ready) {
            (false, _) => PROPAGATE.to_string(),
            (true, Some(ready)) => stack_update::update_title(&ready.base),
            (true, None) => stack_update::update_title(self.plan.base.as_deref().unwrap_or("main")),
        }
    }
}

/// What carrying lower PRs' changes up a PR task's stack is called.
pub const PROPAGATE: &str = "Update the PRs above";

/// What the workspace does for a run.
pub enum StackUpdateEvent {
    // Ask the user to confirm the run of plan `key` (merging its base first: `from_base`).
    Confirm { key: String, from_base: bool },
    // Send the task agent in `worktree` follow-up work.
    AskAgent { worktree: PathBuf, prompt: String },
    // Open a terminal in the worktree, to resolve a conflict there.
    OpenTerminal(PathBuf),
    // The split stack of the task agent in `worktree` was rebuilt: save it.
    Rebuilt { worktree: PathBuf, stack: Stack },
    // Repos were fetched for the check: which branches are behind `origin`'s may have changed.
    Fetched,
}

#[derive(Default)]
pub struct StackUpdates {
    plans: Vec<Plan>,
    // The plans behind their base (by key), with the base.
    behind: HashMap<String, String>,
    // How each PR task plan's branches stand against the ones below (by key), bottom first.
    states: HashMap<String, Vec<BranchState>>,
    // When each repo was last fetched for the check.
    fetched: HashMap<PathBuf, Instant>,
    checking: bool,
    // Asked to check while a check ran: it runs again after.
    check_again: bool,
    // By plan key.
    runs: HashMap<String, Run>,
    // PR task plans (by key) to update once checked, when a branch is behind and every
    // worktree above the lowest one behind is clean (an auto task's agent finished a turn).
    auto: HashSet<String>,
}

impl EventEmitter<StackUpdateEvent> for StackUpdates {}

impl StackUpdates {
    /// The workspace's stacks as they are now; checked again when they changed.
    pub fn set_plans(&mut self, plans: Vec<Plan>, cx: &mut Context<Self>) {
        if self.plans == plans {
            return;
        }
        self.plans = plans;
        self.check(true, cx);
    }

    pub fn plans(&self) -> &[Plan] {
        &self.plans
    }

    /// Whether a check of which stacks are behind is running.
    pub fn checking(&self) -> bool {
        self.checking
    }

    /// Checks again which stacks are behind, fetching the repos not fetched lately; e.g. their
    /// PRs were just looked up.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.check(true, cx);
    }

    /// `refresh`, fetching every repo now (tests, and after a run).
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.fetched.clear();
        self.check(true, cx);
    }

    /// Checks again without fetching: a worktree's branches or files changed (its git dir, an
    /// agent's turn), so how a stack's branches stand against the ones below may have.
    pub fn refresh_local(&mut self, cx: &mut Context<Self>) {
        self.check(false, cx);
    }

    fn check(&mut self, fetching: bool, cx: &mut Context<Self>) {
        if self.checking {
            self.check_again = true;
            return;
        }
        if self.plans.is_empty() {
            if !self.behind.is_empty() || !self.states.is_empty() {
                self.behind.clear();
                self.states.clear();
                cx.notify();
            }
            return;
        }
        self.checking = true;
        let now = Instant::now();
        let mut fetch: Vec<PathBuf> = Vec::new();
        for plan in self.plans.iter().filter(|_| fetching) {
            let due = (self.fetched.get(&plan.repo)).is_none_or(|at| now - *at >= FETCH_EVERY);
            if due && !fetch.contains(&plan.repo) {
                fetch.push(plan.repo.clone());
            }
        }
        for repo in &fetch {
            self.fetched.insert(repo.clone(), now);
        }
        let plans = self.plans.clone();
        let fetched = !fetch.is_empty();
        let job = cx.background_spawn(async move {
            for repo in &fetch {
                // Offline or no access: what was fetched before is checked.
                let _ = git::fetch(repo, stack_update::REMOTE);
            }
            let behind = (plans.iter())
                .filter_map(|plan| Some((plan.key(), stack_update::behind(plan)?)))
                .collect::<HashMap<String, String>>();
            let states = (plans.iter())
                .filter(|plan| plan.task.is_some())
                .map(|plan| (plan.key(), stack_update::states(plan)))
                .collect::<HashMap<String, Vec<BranchState>>>();
            (behind, states)
        });
        cx.spawn(async move |this, cx| {
            let (behind, states) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                if this.behind != behind || this.states != states {
                    this.behind = behind;
                    this.states = states;
                    cx.notify();
                }
                if fetched {
                    cx.emit(StackUpdateEvent::Fetched);
                }
                if std::mem::take(&mut this.check_again) {
                    this.check(fetching, cx);
                } else {
                    // Only on a check that started after it was asked: the next one did.
                    this.run_auto(cx);
                }
            });
        })
        .detach();
    }

    /// The plan of the stack the branch checked out in `worktree` is in.
    pub fn plan_of(&self, worktree: &Path) -> Option<&Plan> {
        self.plans.iter().find(|plan| plan.shows_in(worktree))
    }

    /// The base plan `key` is behind, if it is.
    pub fn plan_behind(&self, key: &str) -> Option<&str> {
        self.behind.get(key).map(String::as_str)
    }

    /// The base the stack `worktree`'s branch is in is behind, if it is.
    pub fn behind(&self, worktree: &Path) -> Option<&str> {
        let plan = self.plan_of(worktree)?;
        self.behind.get(&plan.key()).map(String::as_str)
    }

    /// Updates the PRs above the branch in `worktree` once checked, if they lack its changes and
    /// their worktrees are clean: its auto task's agent finished a turn.
    pub fn propagate_when_behind(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(plan) = self.plan_of(worktree).filter(|plan| plan.task.is_some()) else {
            return;
        };
        self.auto.insert(plan.key());
        self.refresh_local(cx);
    }

    fn run_auto(&mut self, cx: &mut Context<Self>) {
        for key in std::mem::take(&mut self.auto) {
            let Some(states) = self.states.get(&key) else {
                continue;
            };
            let Some(lowest) = states.iter().position(|state| state.behind.is_some()) else {
                continue;
            };
            let running = self.runs.get(&key).is_some_and(|run| !run.finished());
            if !running && states[lowest..].iter().all(|state| !state.dirty) {
                self.start(&key, false, cx);
            }
        }
    }

    /// The PR task plan `worktree`'s branch is in, its branch's index and how each of the
    /// plan's branches stands against the ones below; `None` before they were checked.
    pub fn state_of(&self, worktree: &Path) -> Option<(&Plan, usize, &[BranchState])> {
        let plan = self.plan_of(worktree)?;
        let states = self.states.get(&plan.key())?;
        let ix = (plan.branches.iter())
            .position(|branch| branch.worktree.as_deref() == Some(worktree))?;
        Some((plan, ix, states))
    }

    /// The PR task plans with how each of their branches stands (once checked).
    pub fn task_plans(&self) -> impl Iterator<Item = (&Plan, Option<&[BranchState]>)> {
        (self.plans.iter())
            .filter(|plan| plan.task.is_some())
            .map(|plan| (plan, self.states.get(&plan.key()).map(Vec::as_slice)))
    }

    /// The run of the stack `worktree`'s branch is in.
    pub fn run_of(&self, worktree: &Path) -> Option<(&String, &Run)> {
        (self.runs.iter()).find(|(_, run)| {
            run.plan.shows_in(worktree)
                || (run.ready.as_ref())
                    .is_some_and(|ready| ready.worktrees.iter().any(|w| w == worktree))
        })
    }

    pub fn run(&self, key: &str) -> Option<&Run> {
        self.runs.get(key)
    }

    /// What the confirm says of plan `key` (merging its base first: `from_base`): its title
    /// and a line per step.
    pub fn describe(&self, key: &str, from_base: bool) -> Option<(String, Vec<String>)> {
        let plan = self.plans.iter().find(|plan| plan.key() == key)?;
        let base = self.base_name(plan);
        let title = match from_base {
            true => stack_update::update_title(&base),
            false => PROPAGATE.to_string(),
        };
        Some((title, plan.describe(&base, from_base)))
    }

    /// What `plan`'s base is called before a run looks it up: the one it's behind, its own, or
    /// "main".
    pub fn base_name(&self, plan: &Plan) -> String {
        (self.behind.get(&plan.key()).or(plan.base.as_ref()))
            .map_or_else(|| "main".to_string(), String::clone)
    }

    /// Asks the workspace to confirm the run of plan `key`.
    pub fn ask_confirm(&mut self, key: &str, from_base: bool, cx: &mut Context<Self>) {
        cx.emit(StackUpdateEvent::Confirm {
            key: key.to_string(),
            from_base,
        });
    }

    /// Runs plan `key` (again from its first branch not done: those merged are up to date):
    /// fetches and checks, then merges up the stack, merging the base first with `from_base`.
    pub fn start(&mut self, key: &str, from_base: bool, cx: &mut Context<Self>) {
        let plan = match self.plans.iter().find(|plan| plan.key() == key) {
            Some(plan) => plan.clone(),
            None => match self.runs.get(key) {
                Some(run) => run.plan.clone(),
                None => return,
            },
        };
        if self.runs.get(key).is_some_and(|run| run.busy) {
            return;
        }
        self.runs.insert(
            key.to_string(),
            Run {
                steps: vec![Step::Pending; plan.branches.len()],
                plan: plan.clone(),
                from_base,
                ready: None,
                refusal: None,
                busy: true,
            },
        );
        cx.notify();
        let job = cx.background_spawn(async move { stack_update::prepare(&plan) });
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let prepared = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(run) = this.runs.get_mut(&key) else {
                    return;
                };
                run.busy = false;
                match prepared {
                    Ok(ready) => {
                        run.ready = Some(ready);
                        this.advance(&key, cx);
                    }
                    Err(refusal) => run.refusal = Some(refusal),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Merges the run's next branch not done, in the background; once all are, checks again.
    fn advance(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(key) else {
            return;
        };
        let (Some(ix), Some(ready)) = (run.current(), run.ready.clone()) else {
            // All merged: the stack isn't behind any more.
            self.refresh_now(cx);
            cx.notify();
            return;
        };
        if run.steps[ix] != Step::Pending {
            return;
        }
        run.steps[ix] = Step::Merging;
        run.busy = true;
        cx.notify();
        let (plan, from_base) = (run.plan.clone(), run.from_base);
        let job = cx.background_spawn(async move {
            stack_update::merge_step(&plan, ix, &ready.base, from_base, &ready.worktrees[ix])
        });
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let outcome = job.await;
            let _ = this.update(cx, |this, cx| this.step_done(&key, ix, outcome, cx));
        })
        .detach();
    }

    fn step_done(
        &mut self,
        key: &str,
        ix: usize,
        outcome: Result<Outcome, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(run) = self.runs.get_mut(key) else {
            return;
        };
        run.busy = false;
        let Some(worktree) = (run.ready.as_ref()).map(|ready| ready.worktrees[ix].clone()) else {
            return;
        };
        match outcome {
            Ok(Outcome::Done(rebuilt)) => {
                run.steps[ix] = Step::Done;
                if let Some(stack) = rebuilt {
                    cx.emit(StackUpdateEvent::Rebuilt {
                        worktree: worktree.clone(),
                        stack,
                    });
                }
                self.advance(key, cx);
            }
            Ok(Outcome::Conflict) if run.plan.branches[ix].agent => {
                run.steps[ix] = Step::Waiting;
                let (from, _) = run.merges_in(ix).unwrap_or_default();
                let prompt = task::merge_up_brief(&from, &run.plan.branches[ix].branch);
                cx.emit(StackUpdateEvent::AskAgent { worktree, prompt });
            }
            Ok(Outcome::Conflict) => run.steps[ix] = Step::Conflict,
            Err(err) => run.steps[ix] = Step::Failed(err),
        }
        cx.notify();
    }

    /// Checks again whether the branch the run waits on has what it merges in (its agent or the
    /// user merged it), then publishes it and goes on; a run refused or failed starts again.
    pub fn check_again(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(key) else {
            return;
        };
        if run.busy {
            return;
        }
        let waiting = (run.current()).filter(|&ix| {
            matches!(run.steps[ix], Step::Waiting | Step::Conflict) && run.ready.is_some()
        });
        let Some(ix) = waiting else {
            let from_base = run.from_base;
            self.start(key, from_base, cx);
            return;
        };
        let Some((merged, from)) = run.merges_in(ix) else {
            return;
        };
        let worktree = run.ready.as_ref().map(|ready| ready.worktrees[ix].clone());
        let Some(worktree) = worktree else {
            return;
        };
        let branch = run.plan.branches[ix].clone();
        run.busy = true;
        cx.notify();
        let job = cx.background_spawn(async move {
            if !stack_update::has_merged(&worktree, &branch.branch, &from) {
                return None;
            }
            let split = branch.split.as_ref();
            let published = stack_update::publish(&worktree, &merged, &branch.branch, split, true);
            Some(published.map(Outcome::Done))
        });
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let merged = job.await;
            let _ = this.update(cx, |this, cx| match merged {
                Some(outcome) => this.step_done(&key, ix, outcome, cx),
                None => {
                    if let Some(run) = this.runs.get_mut(&key) {
                        run.busy = false;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The task agent in `worktree` finished a turn: a run waiting on it checks again.
    pub fn agent_done(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let keys: Vec<String> = (self.runs.iter())
            .filter(|(_, run)| {
                let Some(ix) = run.current() else {
                    return false;
                };
                run.steps[ix] == Step::Waiting
                    && (run.ready.as_ref()).is_some_and(|ready| ready.worktrees[ix] == worktree)
            })
            .map(|(key, _)| key.clone())
            .collect();
        for key in keys {
            self.check_again(&key, cx);
        }
    }

    /// Adds a worktree for `branch` of run `key`'s repo (refused for lacking one), then starts
    /// it again.
    pub fn add_worktree(&mut self, key: &str, branch: &str, cx: &mut Context<Self>) {
        let Some(run) = self.runs.get_mut(key) else {
            return;
        };
        if run.busy {
            return;
        }
        run.busy = true;
        cx.notify();
        let (repo, branch) = (run.plan.repo.clone(), branch.to_string());
        let job = cx.background_spawn(async move { git::checkout_worktree(&repo, &branch) });
        let key = key.to_string();
        cx.spawn(async move |this, cx| {
            let added = job.await;
            let _ = this.update(cx, |this, cx| {
                let Some(run) = this.runs.get_mut(&key) else {
                    return;
                };
                run.busy = false;
                let from_base = run.from_base;
                match added {
                    Ok(_) => this.start(&key, from_base, cx),
                    Err(err) => {
                        run.refusal =
                            Some(Refusal::Failed(format!("Couldn't add a worktree: {err}")))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Stops showing run `key` (a step waiting on an agent isn't checked any more).
    pub fn dismiss(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.runs.get(key).is_some_and(|run| !run.busy) {
            self.runs.remove(key);
            cx.notify();
        }
    }

    pub fn open_terminal(&mut self, worktree: PathBuf, cx: &mut Context<Self>) {
        cx.emit(StackUpdateEvent::OpenTerminal(worktree));
    }
}

/// A small button with an icon and a label, selected as `selector`.
fn button(
    selector: String,
    which: Icon,
    label: String,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector.clone())
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_1p5()
        .rounded_sm()
        .bg(rgb(theme.button))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.button_hover)))
        .text_color(rgb(theme.text))
        .child(icon(which).text_color(rgb(theme.text)))
        .child(label)
}

/// A stack's "Update from <base>" button's label and tooltip, saying "behind" once its plan is
/// (`behind`: the base it's behind), and whether it is: the PR panel's and PR nodes'.
pub fn update_label(base: &str, behind: Option<&str>) -> (bool, String, String) {
    match behind {
        Some(base) => (
            true,
            format!("{} (behind)", stack_update::update_title(base)),
            format!("Behind {base}: merge {base} up the stack, bottom first, and push each branch"),
        ),
        None => (
            false,
            format!("Update from {base}"),
            format!(
                "Update from {base}: merge {base} into it (up the stack, bottom first) and push"
            ),
        ),
    }
}

/// What a row showing the branch checked out in `worktree` shows of its stack's update:
/// "Behind <base>" (warning color) with "Update from <base>"; or, once that runs, the
/// branch's step (`all`: every branch's, bottom first) and what stops the run, with its buttons.
/// Selected under `selector`: `-behind`, `-update`, `-step-<n>-<step id>`, `-message`,
/// `-check-again`, `-add-worktree`, `-open-terminal`, `-dismiss`. Shared by the Chain, Task and
/// PR panels.
pub fn render(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    selector: &str,
    all: bool,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = updates.read(cx);
    let Some((key, run)) = read.run_of(worktree) else {
        let stack = render_stack_state(updates, worktree, selector, theme, cx);
        let behind = render_behind_base(updates, worktree, selector, theme, cx);
        if stack.is_none() && behind.is_none() {
            return None;
        }
        return Some(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(stack)
                .children(behind)
                .into_any_element(),
        );
    };
    let own = (run.plan.branches.iter())
        .position(|branch| branch.worktree.as_deref() == Some(worktree))
        .or_else(|| {
            let ready = run.ready.as_ref()?;
            ready.worktrees.iter().position(|w| w == worktree)
        });
    Some(render_run(
        updates,
        key.clone(),
        run,
        own,
        selector,
        all,
        theme,
    ))
}

/// `render` of plan `key`'s run, every branch's step: the sidebar's tracked PR rows. `None`
/// without a run.
pub fn render_plan(
    updates: &Entity<StackUpdates>,
    key: &str,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let run = updates.read(cx).run(key)?;
    Some(render_run(
        updates,
        key.to_string(),
        run,
        None,
        selector,
        true,
        theme,
    ))
}

/// What `render` shows of run `key` on a row showing its branch `own`.
fn render_run(
    updates: &Entity<StackUpdates>,
    key: String,
    run: &Run,
    own: Option<usize>,
    selector: &str,
    all: bool,
    theme: &Theme,
) -> AnyElement {
    let shown: Vec<usize> = match all {
        true => (0..run.steps.len()).collect(),
        false => own.into_iter().collect(),
    };
    let title = run.title();
    let steps = shown.into_iter().map(|ix| {
        let step = &run.steps[ix];
        let id = format!("{selector}-step-{ix}-{}", step.id());
        let branch = &run.plan.branches[ix].branch;
        let text = match all {
            true => branch.clone(),
            false => format!("{title}:"),
        };
        div()
            .debug_selector(move || id.clone())
            .flex()
            .items_center()
            .gap_1()
            .child(icon(Icon::GitMerge).text_color(rgb(theme.text_muted)))
            .child(div().min_w_0().truncate().child(text))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(step.color(theme)))
                    .child(step.label()),
            )
    });
    // The branch a refusal is about, when this row shows another one: it says where it stopped
    // instead (one refused branch isn't every branch failing).
    let refused = (run.refusal.as_ref().and_then(Refusal::branch))
        .and_then(|name| run.plan.branches.iter().position(|b| b.branch == name))
        .filter(|&ix| !all && own != Some(ix));
    // What stops the run, and what can be done.
    let (message, color) = match (&run.refusal, run.current()) {
        (Some(_), _) if refused.is_some() => (None, theme.text_muted),
        (Some(refusal), _) => (Some(refusal.to_string()), theme.error),
        (None, Some(ix)) => {
            let branch = &run.plan.branches[ix].branch;
            let from = run.merges_in(ix).map(|(from, _)| from).unwrap_or_default();
            match &run.steps[ix] {
                Step::Waiting => (
                    Some(format!(
                        "Merging {from} into {branch} conflicts: its agent was asked to merge it; \
                        the stack goes on once it has"
                    )),
                    theme.text_muted,
                ),
                Step::Conflict => (
                    Some(format!(
                        "Merging {from} into {branch} conflicts: merge it in its worktree \
                        (git merge {from}), push, then check again"
                    )),
                    theme.warning,
                ),
                Step::Failed(err) => (Some(format!("{branch}: {err}")), theme.error),
                _ => (None, theme.text_muted),
            }
        }
        (None, None) if run.finished() => (
            Some(format!("{title}: done, each branch pushed")),
            theme.agent_done,
        ),
        _ => (None, theme.text_muted),
    };
    let current = run.current();
    let stopped = current.map(|ix| run.steps[ix].clone());
    let terminal = match (&stopped, current, &run.ready) {
        (Some(Step::Conflict), Some(ix), Some(ready)) => Some(ready.worktrees[ix].clone()),
        _ => None,
    };
    let add_worktree = match &run.refusal {
        Some(Refusal::NoWorktree(branch)) if refused.is_none() => Some(branch.clone()),
        _ => None,
    };
    // A diverged branch: its agent merges origin's, else the user does in a terminal.
    let (ask_merge, terminal) = match &run.refusal {
        Some(Refusal::Diverged { branch, worktree }) if refused.is_none() => {
            let agent = (run.plan.branches.iter()).any(|b| b.branch == *branch && b.agent);
            match agent {
                true => (Some((branch.clone(), worktree.clone())), terminal),
                false => (None, Some(worktree.clone())),
            }
        }
        _ => (None, terminal),
    };
    let stopped_at = refused.map(|ix| {
        let selector = format!("{selector}-stopped-at");
        let label = run.plan.branches[ix].label();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .min_w_0()
            .text_color(rgb(theme.text_muted))
            .child(format!("{title}: stopped at {label}, see its row"))
    });
    let can_check = !run.busy
        && (run.refusal.is_some()
            || matches!(
                stopped,
                Some(Step::Waiting | Step::Conflict | Step::Failed(_))
            ));
    let busy = run.busy;
    let message = message.map(|message| {
        let selector = format!("{selector}-message");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .min_w_0()
            .text_color(rgb(color))
            .child(message)
    });
    let buttons = div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .children(ask_merge.map(|(branch, worktree)| {
            let updates = updates.clone();
            button(
                format!("{selector}-ask-merge"),
                Icon::GitMerge,
                format!("Ask agent to merge origin/{branch}"),
                theme,
            )
            .tooltip(Tooltip::text(format!(
                "Ask the agent working on {branch} to merge origin/{branch} into it and push; \
                then check again"
            )))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let (worktree, prompt) = (worktree.clone(), task::merge_origin_brief(&branch));
                updates.update(cx, |_, cx| {
                    cx.emit(StackUpdateEvent::AskAgent { worktree, prompt })
                })
            })
        }))
        .children(add_worktree.map(|branch| {
            let (updates, key) = (updates.clone(), key.clone());
            button(
                format!("{selector}-add-worktree"),
                Icon::GitBranch,
                "Add a worktree".into(),
                theme,
            )
            .tooltip(Tooltip::text(format!(
                "Check {branch} out in a new worktree, then try again"
            )))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                updates.update(cx, |updates, cx| updates.add_worktree(&key, &branch, cx))
            })
        }))
        .children(terminal.map(|worktree| {
            let updates = updates.clone();
            button(
                format!("{selector}-open-terminal"),
                Icon::Terminal,
                "Open terminal".into(),
                theme,
            )
            .tooltip(Tooltip::text("Open a terminal in its worktree to merge it"))
            .on_click(move |_, _, cx| {
                cx.stop_propagation();
                let worktree = worktree.clone();
                updates.update(cx, |updates, cx| updates.open_terminal(worktree, cx))
            })
        }))
        .when(can_check, |this| {
            let (updates, key) = (updates.clone(), key.clone());
            this.child(
                button(
                    format!("{selector}-check-again"),
                    Icon::Refresh,
                    "Check again".into(),
                    theme,
                )
                .tooltip(Tooltip::text(
                    "Check again, and go on up the stack once it can",
                ))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.check_again(&key, cx))
                }),
            )
        })
        .when(!busy, |this| {
            let (updates, key) = (updates.clone(), key.clone());
            let selector = format!("{selector}-dismiss");
            this.child(
                icon_button(
                    SharedString::from(selector.clone()),
                    Icon::Close,
                    theme.text_muted,
                    theme,
                )
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text("Dismiss"))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.dismiss(&key, cx))
                }),
            )
        });
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .when(all, |this| {
            this.child(div().text_color(rgb(theme.text_muted)).child(title.clone()))
        })
        .children(steps)
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .children(message)
                .children(stopped_at)
                .child(buttons),
        )
        .into_any_element()
}

/// A row per stack of PR task `task_id`'s PRs (named by its bottom and top PR; the Task panel
/// shows the whole order above): "Update the PRs above" and "Update from <base>" (merging the
/// base into the bottom PR first), each asking to confirm. Selected as `<selector>-<n>`,
/// `-propagate`, `-from-base`.
pub fn render_stack_buttons(
    updates: &Entity<StackUpdates>,
    task_id: &str,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Vec<AnyElement> {
    let read = updates.read(cx);
    let plans = read
        .task_plans()
        .filter(|(plan, _)| plan.task.as_deref() == Some(task_id));
    plans
        .enumerate()
        .map(|(n, (plan, _))| {
            let ends: Vec<String> = [plan.branches.first(), plan.branches.last()]
                .into_iter()
                .flatten()
                .map(|branch| branch.label())
                .collect();
            let base = read.base_name(plan);
            let key = plan.key();
            let busy = read.run(&key).is_some_and(|run| run.busy);
            let row = format!("{selector}-{n}");
            let propagate = {
                let (updates, key) = (updates.clone(), key.clone());
                button(
                    format!("{row}-propagate"),
                    Icon::GitMerge,
                    PROPAGATE.into(),
                    theme,
                )
                .tooltip(Tooltip::text(
                    "Merge each PR's branch into the one above, bottom first, in their \
                    worktrees, and push them (no rebase, no force-push); a conflict goes to that \
                    PR's agent",
                ))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.ask_confirm(&key, false, cx))
                })
            };
            let from_base = {
                let updates = updates.clone();
                button(
                    format!("{row}-from-base"),
                    Icon::GitMerge,
                    format!("Update from {base}"),
                    theme,
                )
                .tooltip(Tooltip::text(format!(
                    "Merge origin/{base} into the bottom PR's branch, then each branch into the \
                    one above, and push them (no rebase, no force-push)"
                )))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx))
                })
            };
            div()
                .debug_selector(move || row.clone())
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(icon(Icon::Layers).text_color(rgb(theme.text_muted)))
                .child(
                    div()
                        .min_w_0()
                        .text_color(rgb(theme.text_muted))
                        .child(format!("Stack {}:", ends.join(" → "))),
                )
                .when(!busy, |this| this.child(propagate).child(from_base))
                .into_any_element()
        })
        .collect()
}

/// What a PR task stack's branch should say of the branches below it (`alerts`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Alerts {
    // "Behind #12: lower changes not propagated".
    pub behind: Option<String>,
    // A line per worktree with uncommitted changes that aren't in the top: its own (below the
    // top), or any below (the top's).
    pub dirty: Vec<(usize, String)>,
    // It's the top branch: the one to run the app from.
    pub top: bool,
}

impl Alerts {
    pub fn warns(&self) -> bool {
        self.behind.is_some() || !self.dirty.is_empty()
    }

    /// Its warnings, one line each.
    pub fn lines(&self) -> Vec<String> {
        let dirty = self.dirty.iter().map(|(_, line)| line.clone());
        self.behind.clone().into_iter().chain(dirty).collect()
    }
}

/// What branch `ix` of PR task plan `plan` should say, from how each branch stands (`states`).
pub fn alerts(plan: &Plan, ix: usize, states: &[BranchState]) -> Alerts {
    let top = ix + 1 == plan.branches.len();
    let behind = (states.get(ix).and_then(|state| state.behind)).map(|below| {
        let label = plan.branches[below].label();
        format!("Behind {label}: lower changes not propagated")
    });
    let dirty = (states.iter().enumerate())
        .filter(|(other, state)| state.dirty && if top { *other < ix } else { *other == ix })
        .map(|(other, _)| {
            let label = plan.branches[other].label();
            let line = format!(
                "{label} has uncommitted changes: they won't appear in the top until committed \
                and propagated"
            );
            (other, line)
        })
        .collect();
    Alerts { behind, dirty, top }
}

/// What a row showing a PR task stack's branch (checked out in `worktree`) says of the ones
/// below: behind (lower changes not carried up) with "Update the PRs above", worktrees with
/// uncommitted changes; else the top's "Run the app from here" mark or a lower one's note. The
/// top's warnings are boxed: running the app there would miss them. Selected under `selector`:
/// `-stack-behind`, `-dirty-<n>`, `-propagate`, `-top-stale`, `-top`, `-lower`.
pub fn render_stack_state(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = updates.read(cx);
    let (plan, ix, states) = read.state_of(worktree)?;
    let alerts = alerts(plan, ix, states);
    let top_label = plan.branches.last().map(|branch| branch.label());
    if !alerts.warns() {
        let (id, which, color, text, tooltip) = match alerts.top {
            true => (
                format!("{selector}-top"),
                Icon::Play,
                theme.agent_done,
                "Run the app from here: has the whole stack".to_string(),
                "Every PR below is merged into this branch, and no worktree below has \
                uncommitted changes"
                    .to_string(),
            ),
            false => (
                format!("{selector}-lower"),
                Icon::Layers,
                theme.text_muted,
                "Shows only its PR and the ones below".to_string(),
                format!(
                    "Run the app from the top PR's worktree ({}): it has the whole stack",
                    top_label.unwrap_or_default()
                ),
            ),
        };
        return Some(
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .flex()
                .items_center()
                .gap_1()
                .text_color(rgb(color))
                .child(icon(which).text_color(rgb(color)))
                .child(div().min_w_0().truncate().child(text))
                .tooltip(Tooltip::text(tooltip))
                .into_any_element(),
        );
    }
    let key = plan.key();
    let behind = alerts.behind.clone().map(|line| {
        let id = format!("{selector}-stack-behind");
        warning_line(id, line, theme)
    });
    let dirty = (alerts.dirty.iter()).map(|(other, line)| {
        warning_line(format!("{selector}-dirty-{other}"), line.clone(), theme)
    });
    let propagate = alerts.behind.is_some().then(|| {
        let updates = updates.clone();
        button(
            format!("{selector}-propagate"),
            Icon::GitMerge,
            PROPAGATE.into(),
            theme,
        )
        .tooltip(Tooltip::text(
            "Merge each PR's branch into the one above, bottom first, in their worktrees, and \
            push them (no rebase, no force-push)",
        ))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            updates.update(cx, |updates, cx| updates.ask_confirm(&key, false, cx))
        })
    });
    let lines = div()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(behind)
        .children(dirty)
        .children(propagate.map(|button| div().flex().child(button)));
    Some(match alerts.top {
        // The top: where the app is run from, so it can't be missed.
        true => {
            let id = format!("{selector}-top-stale");
            div()
                .debug_selector(move || id.clone())
                .flex()
                .flex_col()
                .gap_0p5()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.warning))
                .child(
                    div()
                        .text_color(rgb(theme.warning))
                        .child("Don't run the app from here yet: it lacks changes below"),
                )
                .child(lines)
                .into_any_element()
        }
        false => lines.into_any_element(),
    })
}

/// A warning-colored line, selected as `id`.
fn warning_line(id: String, line: String, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .flex()
        .items_center()
        .gap_1()
        .text_color(rgb(theme.warning))
        .child(icon(Icon::Warning).text_color(rgb(theme.warning)))
        .child(div().min_w_0().child(line))
}

/// "Behind <base>" (warning color) with "Update from <base>", when the stack the branch
/// checked out in `worktree` is in is behind its base. Selected as `render` says.
fn render_behind_base(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = updates.read(cx);
    let base = read.behind(worktree)?.to_string();
    let key = read.plan_of(worktree)?.key();
    let updates = updates.clone();
    let behind = format!("{selector}-behind");
    let tooltip = format!(
        "The stack's bottom branch lacks commits of origin/{base}: merge it into each branch \
        of the stack, bottom first, and push them (no rebase, no force-push)"
    );
    Some(
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id(SharedString::from(behind.clone()))
                    .debug_selector(move || behind.clone())
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.warning))
                    .child(icon(Icon::Warning).text_color(rgb(theme.warning)))
                    .child(format!("Behind {base}"))
                    .tooltip(Tooltip::text(tooltip.clone())),
            )
            .child(
                button(
                    format!("{selector}-update"),
                    Icon::GitMerge,
                    stack_update::update_title(&base),
                    theme,
                )
                .tooltip(Tooltip::text(tooltip))
                .on_click(move |_, _, cx| {
                    // Not also the click of the row it's on.
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx))
                }),
            )
            .into_any_element(),
    )
}

/// The sidebar's sign that the stack `worktree`'s branch is in is behind its base: a warning
/// icon asking to merge it up the stack; or a PR task stack's branch's warnings (`alerts`,
/// asking to update the PRs above when behind) or the top one's "Run the app from here" mark.
/// Selected as `selector` (the mark as `<selector>-top`).
pub fn render_behind_icon(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    selector: String,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = updates.read(cx);
    if read.run_of(worktree).is_some() {
        return None;
    }
    if let Some((plan, ix, states)) = read.state_of(worktree) {
        let alerts = alerts(plan, ix, states);
        let key = plan.key();
        let updates = updates.clone();
        if alerts.warns() {
            let mut text = alerts.lines().join("\n");
            if alerts.behind.is_some() {
                text.push_str(&format!("\nClick to {}", PROPAGATE.to_lowercase()));
            }
            let behind = alerts.behind.is_some();
            return Some(
                icon_button(
                    SharedString::from(selector.clone()),
                    Icon::Warning,
                    theme.warning,
                    theme,
                )
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(text))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    if behind {
                        updates.update(cx, |updates, cx| updates.ask_confirm(&key, false, cx))
                    }
                })
                .into_any_element(),
            );
        }
        // Behind its base is the warning to show then.
        if alerts.top && read.behind(worktree).is_none() {
            let selector = format!("{selector}-top");
            return Some(
                icon_button(
                    SharedString::from(selector.clone()),
                    Icon::Play,
                    theme.agent_done,
                    theme,
                )
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text("Run the app from here: has the whole stack"))
                .into_any_element(),
            );
        }
    }
    let base = read.behind(worktree)?.to_string();
    let key = read.plan_of(worktree)?.key();
    let updates = updates.clone();
    Some(
        icon_button(
            SharedString::from(selector.clone()),
            Icon::Warning,
            theme.warning,
            theme,
        )
        .debug_selector(move || selector.clone())
        .tooltip(Tooltip::text(format!(
            "Behind {base}: merge {base} up the stack, bottom first, and push each branch"
        )))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx))
        })
        .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack_update::PlanBranch;

    fn plan() -> Plan {
        Plan {
            branches: (12..15)
                .map(|number| PlanBranch {
                    branch: format!("b{number}"),
                    pr: Some(number),
                    ..PlanBranch::default()
                })
                .collect(),
            task: Some("t".into()),
            ..Plan::default()
        }
    }

    #[test]
    fn the_update_button_says_behind_once_its_plan_is() {
        let (behind, label, _) = update_label("main", None);
        assert_eq!((behind, label.as_str()), (false, "Update from main"));
        let (behind, label, tip) = update_label("main", Some("develop"));
        assert_eq!(
            (behind, label.as_str()),
            (true, "Update from develop (behind)")
        );
        assert!(tip.starts_with("Behind develop: merge develop up the stack"));
    }

    #[test]
    fn the_top_warns_of_anything_below_and_others_of_their_own() {
        let plan = plan();
        let clean = vec![BranchState::default(); 3];
        let top = alerts(&plan, 2, &clean);
        assert!(top.top && !top.warns());
        assert!(!alerts(&plan, 0, &clean).warns());

        // #12 got a commit and has uncommitted changes; #13 and #14 lack it.
        let states = vec![
            BranchState {
                behind: None,
                dirty: true,
            },
            BranchState {
                behind: Some(0),
                dirty: false,
            },
            BranchState {
                behind: Some(0),
                dirty: true,
            },
        ];
        let top = alerts(&plan, 2, &states);
        assert_eq!(
            top.lines(),
            [
                "Behind #12: lower changes not propagated",
                "#12 has uncommitted changes: they won't appear in the top until committed and \
                propagated"
            ]
        );
        // The bottom's own uncommitted changes; the middle's lack of them.
        assert_eq!(alerts(&plan, 0, &states).dirty.len(), 1);
        assert_eq!(alerts(&plan, 0, &states).behind, None);
        let middle = alerts(&plan, 1, &states);
        assert!(middle.dirty.is_empty() && !middle.top);
        assert_eq!(
            middle.behind.as_deref(),
            Some("Behind #12: lower changes not propagated")
        );
    }
}
