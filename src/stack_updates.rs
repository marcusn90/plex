//! `StackUpdates` entity: which stacks of PR branches (the workspace's `stack_update::Plan`s) are
//! behind their base, checked in the background after a throttled `git fetch`, and the "Merge
//! <base> up the stack" runs with each branch's progress; shared by a workspace's Chain, Task
//! and PR panels and sidebar. Also what they draw of it (`render`, `render_behind_icon`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use gpui::{AnyElement, App, Context, Entity, EventEmitter, SharedString, div, prelude::*, rgb};

use crate::git;
use crate::icon::{Icon, icon, icon_button};
use crate::stack::Stack;
use crate::stack_update::{self, Outcome, Plan, Ready, Refusal};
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

    fn label(&self) -> &'static str {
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

/// A "Merge <base> up the stack" run.
#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    pub plan: Plan,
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
}

/// What the workspace does for a run.
pub enum StackUpdateEvent {
    // Ask the user to confirm the run of plan `0` (its key).
    Confirm(String),
    // Send the task agent in `worktree` follow-up work.
    AskAgent { worktree: PathBuf, prompt: String },
    // Open a terminal in the worktree, to resolve a conflict there.
    OpenTerminal(PathBuf),
    // The split stack of the task agent in `worktree` was rebuilt: save it.
    Rebuilt { worktree: PathBuf, stack: Stack },
}

#[derive(Default)]
pub struct StackUpdates {
    plans: Vec<Plan>,
    // The plans behind their base (by key), with the base.
    behind: HashMap<String, String>,
    // When each repo was last fetched for the check.
    fetched: HashMap<PathBuf, Instant>,
    checking: bool,
    // Asked to check while a check ran: it runs again after.
    check_again: bool,
    // By plan key.
    runs: HashMap<String, Run>,
}

impl EventEmitter<StackUpdateEvent> for StackUpdates {}

impl StackUpdates {
    /// The workspace's stacks as they are now; checked again when they changed.
    pub fn set_plans(&mut self, plans: Vec<Plan>, cx: &mut Context<Self>) {
        if self.plans == plans {
            return;
        }
        self.plans = plans;
        self.check(cx);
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
        self.check(cx);
    }

    /// `refresh`, fetching every repo now (tests, and after a run).
    pub fn refresh_now(&mut self, cx: &mut Context<Self>) {
        self.fetched.clear();
        self.check(cx);
    }

    fn check(&mut self, cx: &mut Context<Self>) {
        if self.checking {
            self.check_again = true;
            return;
        }
        if self.plans.is_empty() {
            if !self.behind.is_empty() {
                self.behind.clear();
                cx.notify();
            }
            return;
        }
        self.checking = true;
        let now = Instant::now();
        let mut fetch: Vec<PathBuf> = Vec::new();
        for plan in &self.plans {
            let due = (self.fetched.get(&plan.repo)).is_none_or(|at| now - *at >= FETCH_EVERY);
            if due && !fetch.contains(&plan.repo) {
                fetch.push(plan.repo.clone());
            }
        }
        for repo in &fetch {
            self.fetched.insert(repo.clone(), now);
        }
        let plans = self.plans.clone();
        let job = cx.background_spawn(async move {
            for repo in &fetch {
                // Offline or no access: what was fetched before is checked.
                let _ = git::fetch(repo, stack_update::REMOTE);
            }
            (plans.iter())
                .filter_map(|plan| Some((plan.key(), stack_update::behind(plan)?)))
                .collect::<HashMap<String, String>>()
        });
        cx.spawn(async move |this, cx| {
            let behind = job.await;
            let _ = this.update(cx, |this, cx| {
                this.checking = false;
                if this.behind != behind {
                    this.behind = behind;
                    cx.notify();
                }
                if std::mem::take(&mut this.check_again) {
                    this.check(cx);
                }
            });
        })
        .detach();
    }

    /// The plan of the stack the branch checked out in `worktree` is in.
    pub fn plan_of(&self, worktree: &Path) -> Option<&Plan> {
        self.plans.iter().find(|plan| plan.shows_in(worktree))
    }

    /// The base the stack `worktree`'s branch is in is behind, if it is.
    pub fn behind(&self, worktree: &Path) -> Option<&str> {
        let plan = self.plan_of(worktree)?;
        self.behind.get(&plan.key()).map(String::as_str)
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

    /// What the confirm says of plan `key`: its base and a line per step.
    pub fn describe(&self, key: &str) -> Option<(String, Vec<String>)> {
        let plan = self.plans.iter().find(|plan| plan.key() == key)?;
        let base = self.behind.get(key)?.clone();
        Some((base.clone(), plan.describe(&base)))
    }

    /// Asks the workspace to confirm the run of plan `key`.
    pub fn ask_confirm(&mut self, key: &str, cx: &mut Context<Self>) {
        cx.emit(StackUpdateEvent::Confirm(key.to_string()));
    }

    /// Runs plan `key` (again from its first branch not done: those merged are up to date):
    /// fetches and checks, then merges up the stack.
    pub fn start(&mut self, key: &str, cx: &mut Context<Self>) {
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
        let plan = run.plan.clone();
        let job = cx.background_spawn(async move {
            stack_update::merge_step(&plan, ix, &ready.base, &ready.worktrees[ix])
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
            self.start(key, cx);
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
                match added {
                    Ok(_) => this.start(&key, cx),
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

/// What a row showing the branch checked out in `worktree` shows of its stack's update:
/// "Behind <base>" (warning color) with "Merge <base> up the stack"; or, once that runs, the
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
        let base = read.behind(worktree)?.to_string();
        let key = read.plan_of(worktree)?.key();
        let updates = updates.clone();
        let behind = format!("{selector}-behind");
        let tooltip = format!(
            "The stack's bottom branch lacks commits of origin/{base}: merge it into each branch \
            of the stack, bottom first, and push them (no rebase, no force-push)"
        );
        return Some(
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
                        format!("Merge {base} up the stack"),
                        theme,
                    )
                    .tooltip(Tooltip::text(tooltip))
                    .on_click(move |_, _, cx| {
                        // Not also the click of the row it's on.
                        cx.stop_propagation();
                        updates.update(cx, |updates, cx| updates.ask_confirm(&key, cx))
                    }),
                )
                .into_any_element(),
        );
    };
    let key = key.clone();
    let base = run.ready.as_ref().map(|ready| ready.base.clone());
    let own = (run.plan.branches.iter())
        .position(|branch| branch.worktree.as_deref() == Some(worktree))
        .or_else(|| {
            let ready = run.ready.as_ref()?;
            ready.worktrees.iter().position(|w| w == worktree)
        });
    let shown: Vec<usize> = match all {
        true => (0..run.steps.len()).collect(),
        false => own.into_iter().collect(),
    };
    let title = match &base {
        Some(base) => format!("Merge {base} up the stack"),
        None => "Merge up the stack".to_string(),
    };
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
    // What stops the run, and what can be done.
    let (message, color) = match (&run.refusal, run.current()) {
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
        Some(Refusal::NoWorktree(branch)) => Some(branch.clone()),
        _ => None,
    };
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
    Some(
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
                    .child(buttons),
            )
            .into_any_element(),
    )
}

/// The sidebar's sign that the stack `worktree`'s branch is in is behind its base: a warning
/// icon asking to merge it up the stack. Selected as `selector`.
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
            updates.update(cx, |updates, cx| updates.ask_confirm(&key, cx))
        })
        .into_any_element(),
    )
}
