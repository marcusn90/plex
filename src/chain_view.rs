//! Chain panel: a chain of dependent tasks (`task::linked_chain`) as one waterfall, drawn top
//! first as the split view draws a stack: a block per task (heading, state, a line per agent),
//! and between them what each agent's branch is stacked on and whether that moved or merged.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, Rems,
    SharedString, Window, anchored, deferred, div, prelude::*, relative, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_counts::{self, DiffCounts};
use crate::git;
use crate::github::PullRequest;
use crate::icon::{Icon, icon, icon_button};
use crate::panel::PanelType;
use crate::pr_actions::{self, Action, PrActions, RunFix, RunPrAction};
use crate::pr_status::{self, PrStatus, PrStatuses};
use crate::pr_view::{StackedOn, retarget_to};
use crate::stack_updates::{self, StackUpdates};
use crate::task::{self, ChainPr, TaskAgent};
use crate::task_list_view::ShowTask;
use crate::task_view::{
    AnswerClaude, FocusAgent, Live, OpenInWorktree, OpenPr, SplitPr, StartFinishChain, TaskAction,
    TaskState, answerable, render_live, render_pr, render_pr_failure, render_stack,
};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::{click_menu_backdrop, menu_item, menu_panel, repo_branch};

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// Panels an agent's "⋮" menu opens in its worktree, after its Claude.
const MENU_OPENS: [PanelType; 5] = [
    PanelType::Terminal,
    PanelType::Diff,
    PanelType::Review,
    PanelType::File,
    PanelType::PullRequest,
];

/// A task of the chain as its block shows it; set by the workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainBlock {
    pub id: String,
    pub title: String,
    pub state: TaskState,
    // Finished: its agents' worktrees are gone.
    pub done: bool,
    // The tasks of the chain it depends on.
    pub depends_on: Vec<String>,
    pub agents: Vec<ChainAgent>,
}

/// An agent of a chain's task: what the Task panel's agent row shows of it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainAgent {
    pub agent: TaskAgent,
    pub live: Live,
    // Its worktree's color, as the sidebar shows it.
    pub color: u32,
    // What its PRs are stacked on (a dependency agent's branch), with the chain of PRs below
    // and its own, bottom first (`Workspace::pr_chain_of`).
    pub on: Option<StackedOn>,
    pub chain: Vec<ChainPr>,
}

impl ChainAgent {
    /// The PR of the chain its (bottom) PR merges into: the dependency's top one.
    fn dep_pr(&self) -> Option<&ChainPr> {
        let on = self.on.as_ref()?;
        self.chain.iter().rev().find(|pr| pr.branch == on.branch)
    }
}

/// Emitted by the Task and Tasks panels' chain buttons: the workspace opens (or focuses) the
/// Chain panel of the chain task `0` is in.
pub struct OpenChain(pub String);

/// Emitted by an agent's "Ask agent to merge / rebase": the workspace sends `prompt` to the
/// task agent in `worktree` as follow-up work, as the PR panel's buttons do.
pub struct AskAgent {
    pub worktree: PathBuf,
    pub prompt: String,
}

/// The worktrees among `stacked` (an agent's worktree, the branch it's stacked on) whose
/// branch has commits their `HEAD` doesn't (`git::lacks_commits_of`). Blocking (git).
pub fn moved_bases(stacked: &[(PathBuf, String)]) -> HashSet<PathBuf> {
    (stacked.iter())
        .filter(|(worktree, branch)| git::lacks_commits_of(worktree, branch))
        .map(|(worktree, _)| worktree.clone())
        .collect()
}

/// The dependency's PR `dep` once merged.
pub fn merged(dep: &PrStatus) -> Option<&PullRequest> {
    match dep {
        PrStatus::Pr(pr) if pr.state == "MERGED" => Some(pr),
        _ => None,
    }
}

/// "Task A's branch moved" / "Task A's PR merged" for an agent stacked on task `task`'s
/// branch, in the warning color, its tooltip ending with `how` (where to act on it); `None`
/// when neither. Selected as `selector`. Shared by the Task and Chain panels and the canvas.
pub fn base_warning(
    selector: String,
    task: &str,
    moved: bool,
    merged: bool,
    how: &str,
    theme: &Theme,
) -> Option<gpui::Stateful<gpui::Div>> {
    let (text, tooltip) = match (merged, moved) {
        (true, _) => (
            format!("Task {task}'s PR merged"),
            format!("Its PR merged: retarget this one and ask the agent to rebase ({how})"),
        ),
        (false, true) => (
            format!("Task {task}'s branch moved"),
            format!("It has commits this branch doesn't: ask the agent to merge them ({how})"),
        ),
        (false, false) => return None,
    };
    Some(
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_color(rgb(theme.warning))
            .child(icon(Icon::Warning).text_color(rgb(theme.warning)))
            .child(text)
            .tooltip(Tooltip::text(tooltip)),
    )
}

/// The status of the dependency's PR `agent`'s are stacked on.
pub fn dep_status(agent: &ChainAgent, statuses: Option<&PrStatuses>) -> PrStatus {
    match (statuses, agent.dep_pr()) {
        (Some(statuses), Some(pr)) => pr_status::chain_status(statuses, pr),
        _ => PrStatus::Unknown,
    }
}

/// Where `agent`'s bottom PR should merge now that the PR it's stacked on merged
/// (`retarget_to`).
pub fn retarget(agent: &ChainAgent, statuses: Option<&PrStatuses>) -> Option<String> {
    let on = agent.on.as_ref()?;
    let statuses = statuses?;
    let PrStatus::Pr(dep) = dep_status(agent, Some(statuses)) else {
        return None;
    };
    let worktree = &agent.agent.worktree;
    let bottom = match (agent.agent.stack.as_ref()).and_then(|s| s.built().parts.first().cloned()) {
        Some(part) => statuses.get_branch(worktree, &part.branch),
        None => statuses.get(worktree),
    };
    let PrStatus::Pr(own) = bottom else {
        return None;
    };
    retarget_to(Some(&dep), Some(&own), &on.branch, on.linked)
}

/// Asking an agent to catch up with the branch it's stacked on: its menu row's name, label and
/// the agent's brief.
pub struct BaseAsk {
    pub name: &'static str,
    pub label: String,
    pub prompt: String,
}

/// What `agent` can be asked to do as the branch it's stacked on `moved` or its PR (`dep`)
/// merged: merge that branch, or rebase onto where the PR merged (not in a linked stack, which
/// GitHub rebases itself). Shared by the Chain panel and the canvas.
pub fn base_asks(agent: &ChainAgent, moved: bool, dep: &PrStatus) -> Vec<BaseAsk> {
    let Some(on) = &agent.on else {
        return Vec::new();
    };
    let mut asks = Vec::new();
    if moved {
        asks.push(BaseAsk {
            name: "merge",
            label: format!("Ask agent to merge task {}'s branch", on.task),
            prompt: task::merge_base_brief(&on.task, &on.branch),
        });
    }
    if let Some(dep) = merged(dep).filter(|_| !on.linked) {
        asks.push(BaseAsk {
            name: "rebase",
            label: format!("Ask agent to rebase onto {}", dep.base_ref_name),
            prompt: task::rebase_brief(&on.task, &on.branch, &dep.base_ref_name),
        });
    }
    asks
}

/// A row of an agent's menu about its PRs: splitting its branch, the PR action it needs (or
/// the one running), retargeting, asking it to catch up with its base.
pub enum PrRow {
    // "Split into stacked PRs" / "Stacked PRs: edit the layers": its split panel (`SplitPr`).
    Split(&'static str),
    Running(Action),
    // Run in place (`RunPrAction`), with its label.
    Run(Action, String),
    // Sent to the agent (`AskAgent`).
    Ask(BaseAsk),
}

/// What `agent`'s menu offers about its PRs, `running` the PR action running in its worktree
/// and `moved` whether the branch it's stacked on moved. Shared by the Chain panel and the
/// canvas' agent and PR nodes.
pub fn pr_rows(
    agent: &ChainAgent,
    moved: bool,
    statuses: Option<&PrStatuses>,
    running: Option<Action>,
) -> Vec<PrRow> {
    let mut rows = vec![PrRow::Split(match agent.agent.stack {
        Some(_) => "Stacked PRs: edit the layers",
        None => "Split into stacked PRs",
    })];
    let dep = dep_status(agent, statuses);
    match running {
        Some(running) => rows.push(PrRow::Running(running)),
        None => {
            let dep_linked = agent.on.as_ref().map(|on| (&dep, on.linked));
            let offered = statuses
                .and_then(|statuses| pr_actions::offered(&agent.agent, statuses, dep_linked));
            rows.extend(offered.map(|action| PrRow::Run(action, action.label().into())));
            rows.extend(
                retarget(agent, statuses)
                    .map(|base| PrRow::Run(Action::Retarget, format!("Retarget onto {base}"))),
            );
        }
    }
    rows.extend(base_asks(agent, moved, &dep).into_iter().map(PrRow::Ask));
    rows
}

pub struct ChainView {
    // The task it was opened for; the chain is the one this task is in. Another task of the
    // chain when this one is deleted.
    task: String,
    // Bottom first: a dependency before the tasks building on it.
    blocks: Vec<ChainBlock>,
    pr_statuses: Option<Entity<PrStatuses>>,
    // The PR actions running in place and their failures; the workspace's.
    pr_actions: Option<Entity<PrActions>>,
    // Which agents' stacks are behind their base, and merging it up them (the workspace's).
    stack_updates: Option<Entity<StackUpdates>>,
    diff_counts: Option<Entity<DiffCounts>>,
    // Agents' worktrees whose stacked-on branch has commits they don't; checked in the
    // background as the chain or the counts change.
    moved: HashSet<PathBuf>,
    _moved_check: Option<gpui::Task<()>>,
    // The agent (by worktree) whose "⋮" menu is open.
    menu: Option<PathBuf>,
    // The free answer box of each agent asking a question it can be answered in place.
    answer_inputs: HashMap<PathBuf, Entity<TextInput>>,
    focus_handle: FocusHandle,
}

impl ChainView {
    pub fn new(task: String, cx: &mut Context<Self>) -> Self {
        Self {
            task,
            blocks: Vec::new(),
            pr_statuses: None,
            pr_actions: None,
            stack_updates: None,
            diff_counts: None,
            moved: HashSet::new(),
            _moved_check: None,
            menu: None,
            answer_inputs: HashMap::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn task(&self) -> &str {
        &self.task
    }

    /// The ids of the chain's tasks shown, bottom first.
    pub fn tasks(&self) -> Vec<&str> {
        self.blocks.iter().map(|block| block.id.as_str()).collect()
    }

    /// Whether task `id` is in the chain shown.
    pub fn contains(&self, id: &str) -> bool {
        self.task == id || self.blocks.iter().any(|block| block.id == id)
    }

    pub fn blocks(&self) -> &[ChainBlock] {
        &self.blocks
    }

    /// Whether the branch the agent in `worktree` is stacked on moved, as last checked.
    pub fn moved(&self, worktree: &Path) -> bool {
        self.moved.contains(worktree)
    }

    pub fn menu_open(&self) -> Option<&Path> {
        self.menu.as_deref()
    }

    /// The agents' PR statuses to show (the workspace's).
    pub fn set_pr_statuses(&mut self, statuses: Entity<PrStatuses>, cx: &mut Context<Self>) {
        cx.observe(&statuses, |_, _, cx| cx.notify()).detach();
        self.pr_statuses = Some(statuses);
        self.look_up(cx);
    }

    /// The agents' PR actions running in place and their failures (the workspace's).
    pub fn set_pr_actions(&mut self, actions: Entity<PrActions>, cx: &mut Context<Self>) {
        cx.observe(&actions, |_, _, cx| cx.notify()).detach();
        self.pr_actions = Some(actions);
    }

    /// Whether the agents' stacks are behind their base, and merging it up them (the
    /// workspace's).
    pub fn set_stack_updates(&mut self, updates: Entity<StackUpdates>, cx: &mut Context<Self>) {
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        self.stack_updates = Some(updates);
    }

    /// The agents' change counts to show (the workspace's); counted again as agents work, when
    /// a stacked-on branch may have moved too.
    pub fn set_diff_counts(&mut self, counts: Entity<DiffCounts>, cx: &mut Context<Self>) {
        cx.observe(&counts, |this, _, cx| {
            this.check_moved(cx);
            cx.notify()
        })
        .detach();
        self.diff_counts = Some(counts);
        self.look_up(cx);
    }

    /// Shows the chain of task `task` (it may be another of the chain than before), bottom
    /// first.
    pub fn set_chain(&mut self, task: String, blocks: Vec<ChainBlock>, cx: &mut Context<Self>) {
        if self.task == task && self.blocks == blocks {
            return;
        }
        self.task = task;
        self.blocks = blocks;
        let asking: Vec<PathBuf> = (self.blocks.iter().flat_map(|block| &block.agents))
            .filter(|agent| answerable(&agent.live).is_some())
            .map(|agent| agent.agent.worktree.clone())
            .collect();
        self.answer_inputs.retain(|dir, _| asking.contains(dir));
        for dir in asking {
            self.answer_inputs
                .entry(dir)
                .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or type an answer…", cx)));
        }
        self.look_up(cx);
        self.check_moved(cx);
        cx.notify();
    }

    /// The unfinished tasks' agents (finished ones' worktrees are gone).
    fn live_agents(&self) -> impl Iterator<Item = &ChainAgent> {
        (self.blocks.iter())
            .filter(|block| !block.done)
            .flat_map(|block| &block.agents)
    }

    /// Counts the agents' changes and looks up their PRs (and the chain's they're stacked on)
    /// not known yet.
    fn look_up(&mut self, cx: &mut Context<Self>) {
        let worktrees: Vec<PathBuf> = (self.live_agents())
            .map(|agent| agent.agent.worktree.clone())
            .collect();
        let branches: Vec<(PathBuf, String)> = (self.live_agents())
            .flat_map(|agent| {
                let parts = agent
                    .agent
                    .stack
                    .iter()
                    .flat_map(|stack| stack.built().parts);
                let parts = parts.map(|part| (agent.agent.worktree.clone(), part.branch));
                let chain = (agent.chain.iter()).map(|pr| (pr.worktree.clone(), pr.branch.clone()));
                parts.chain(chain).collect::<Vec<_>>()
            })
            .collect();
        if let Some(counts) = &self.diff_counts {
            let bases: Vec<_> = (self.live_agents())
                .map(|agent| agent.agent.base.clone())
                .collect();
            counts.update(cx, |counts, cx| {
                for (worktree, base) in worktrees.iter().zip(&bases) {
                    counts.ensure(worktree, base.as_ref(), cx);
                }
            });
        }
        if let Some(statuses) = &self.pr_statuses {
            statuses.update(cx, |statuses, cx| {
                for worktree in &worktrees {
                    statuses.ensure(worktree, cx);
                }
                for (dir, branch) in &branches {
                    statuses.ensure_branch(dir, branch, cx);
                }
            });
        }
    }

    /// Checks in the background which stacked agents' base branches moved.
    fn check_moved(&mut self, cx: &mut Context<Self>) {
        let stacked: Vec<(PathBuf, String)> = (self.live_agents())
            .filter_map(|agent| {
                Some((
                    agent.agent.worktree.clone(),
                    agent.on.as_ref()?.branch.clone(),
                ))
            })
            .collect();
        if stacked.is_empty() {
            self.moved.clear();
            return;
        }
        let job = cx.background_spawn(async move { moved_bases(&stacked) });
        self._moved_check = Some(cx.spawn(async move |this, cx| {
            let moved = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.moved != moved {
                    this.moved = moved;
                    cx.notify();
                }
            });
        }));
    }

    fn statuses<'a>(&self, cx: &'a gpui::App) -> Option<&'a PrStatuses> {
        self.pr_statuses.as_ref().map(|statuses| statuses.read(cx))
    }
}

impl EventEmitter<ShowTask> for ChainView {}
impl EventEmitter<FocusAgent> for ChainView {}
impl EventEmitter<OpenInWorktree> for ChainView {}
impl EventEmitter<OpenPr> for ChainView {}
impl EventEmitter<SplitPr> for ChainView {}
impl EventEmitter<StartFinishChain> for ChainView {}
impl EventEmitter<AnswerClaude> for ChainView {}
impl EventEmitter<AskAgent> for ChainView {}
impl EventEmitter<RunPrAction> for ChainView {}
impl EventEmitter<RunFix> for ChainView {}

impl Focusable for ChainView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl ChainView {
    /// A task's block: `id · title` and its state (opening its Task panel), then a line per
    /// agent.
    fn render_block(&self, block: &ChainBlock, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = block.id.clone();
        let selector = format!("chain-task-{}", block.id);
        let heading = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1p5()
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text(format!("Open task {}", block.id)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowTask(id.clone()))))
            .child(
                div()
                    .flex_none()
                    .size(rems(0.5))
                    .rounded_full()
                    .bg(rgb(block.state.color(&theme))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.text_bright))
                    .child(format!("{} · {}", block.id, block.title)),
            )
            .child({
                let selector = format!("chain-task-state-{}", block.id);
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child(block.state.label())
            });
        let agents = (block.agents.iter()).map(|agent| self.render_agent(block, agent, cx));
        div()
            .debug_selector({
                let id = block.id.clone();
                move || format!("chain-block-{id}")
            })
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .child(heading)
            .children(agents)
            .when(block.agents.is_empty(), |this| {
                this.child(
                    div()
                        .px_1()
                        .text_color(rgb(theme.text_muted))
                        .child("No agents yet"),
                )
            })
            .into_any_element()
    }

    /// An agent's line: repo · branch, its changes, PR badge(s), "⋮"; under it while it works,
    /// what it's doing or that it needs you.
    fn render_agent(
        &self,
        block: &ChainBlock,
        agent: &ChainAgent,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let key = format!("{}-{}", block.id, agent.agent.name);
        let worktree = agent.agent.worktree.clone();
        let counted = (!block.done)
            .then(|| {
                let counts = self.diff_counts.as_ref()?.read(cx);
                Some((
                    counts.get(&worktree)?,
                    counts.vs_task(&worktree).map(str::to_string),
                ))
            })
            .flatten();
        let counts = counted.and_then(|(counts, vs_task)| {
            let selector = format!("chain-agent-diff-{key}");
            let open = worktree.clone();
            let label = diff_counts::label(&counts, &theme)?
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.border)))
                .tooltip(Tooltip::text(format!(
                    "{} — open its diff",
                    diff_counts::tooltip(&counts, vs_task.as_deref())
                )))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(OpenInWorktree(open.clone(), PanelType::Diff))
                }));
            Some(label)
        });
        let prs = match (&agent.agent.stack, block.done) {
            (_, true) => Vec::new(),
            (Some(_), false) => render_stack(
                "chain-agent",
                &key,
                &agent.agent,
                self.pr_statuses.as_ref(),
                &theme,
                cx,
            ),
            (None, false) => render_pr(
                "chain-agent",
                &key,
                &worktree,
                self.pr_statuses.as_ref(),
                &theme,
                cx,
            ),
        };
        let focus = worktree.clone();
        let line = div()
            .id(SharedString::from(format!("chain-agent-{key}")))
            .debug_selector({
                let key = key.clone();
                move || format!("chain-agent-{key}")
            })
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(format!(
                "Agent {} in {} — focus its Claude",
                agent.agent.name,
                worktree.display()
            )))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(FocusAgent(focus.clone()))))
            .child(icon(Icon::Bot).text_color(rgb(theme.text_muted)))
            .child(
                div()
                    .debug_selector({
                        let key = key.clone();
                        move || format!("chain-agent-branch-{key}")
                    })
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(agent.color))
                    .child(repo_branch(&agent.agent.repo, &agent.agent.branch)),
            )
            .children(counts)
            .children(
                (!block.done)
                    .then(|| {
                        let counts = self.diff_counts.as_ref()?;
                        let selector = format!("chain-agent-behind-{key}");
                        diff_counts::render_behind(counts, &worktree, &selector, &theme, cx)
                    })
                    .flatten(),
            )
            .children(prs)
            .children((!block.done).then(|| self.render_menu(&key, agent, cx)));
        let open = worktree.clone();
        let live = render_live(
            &agent.live,
            worktree.clone(),
            self.answer_inputs.get(&worktree).cloned(),
            {
                let key = key.clone();
                move |what| format!("chain-agent-{what}-{key}")
            },
            move |_, cx| cx.emit(FocusAgent(open.clone())),
            cx,
        );
        let failure = (!block.done)
            .then(|| {
                let actions = self.pr_actions.as_ref()?;
                render_pr_failure("chain-agent", &key, &worktree, actions, &theme, cx)
            })
            .flatten();
        // Its stack is behind its base, or merging it up the stack: this branch's step.
        let update = (!block.done)
            .then(|| {
                stack_updates::render(
                    self.stack_updates.as_ref()?,
                    &worktree,
                    &format!("chain-update-{key}"),
                    false,
                    &theme,
                    cx,
                )
            })
            .flatten();
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(line)
            .children(update.map(|update| div().pl(LINE_HEIGHT).ml_1().child(update)))
            .children(failure.map(|failure| div().pl(LINE_HEIGHT).ml_1().child(failure)))
            .children(live.map(|live| div().pl(LINE_HEIGHT).ml_1().child(live)))
            .into_any_element()
    }

    /// An agent's "⋮" and, while open, its menu: its Claude and panels, then what its PRs'
    /// stacking needs.
    fn render_menu(&self, key: &str, agent: &ChainAgent, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let worktree = agent.agent.worktree.clone();
        let open = self.menu.as_ref() == Some(&worktree);
        let button_id = format!("chain-agent-menu-{key}");
        let button = icon_button(
            SharedString::from(button_id.clone()),
            Icon::MoreVertical,
            theme.text_muted,
            &theme,
        )
        .debug_selector(move || button_id.clone())
        .when(open, |this| this.bg(rgb(theme.border)))
        .tooltip(Tooltip::text(
            "More: its Claude, terminal, diff, review, files, PR and stacked PRs",
        ))
        .on_click(cx.listener({
            let worktree = worktree.clone();
            move |this, _, _, cx| {
                cx.stop_propagation();
                this.menu = match this.menu.as_ref() == Some(&worktree) {
                    true => None,
                    false => Some(worktree.clone()),
                };
                cx.notify();
            }
        }));
        let menu = open.then(|| {
            let items = self.menu_items(key, agent, cx);
            div().absolute().top(relative(1.)).right_0().child(
                deferred(
                    anchored().child(
                        menu_panel("chain-agent-menu-items", div().children(items), &theme)
                            .mt_1()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    ),
                )
                // Above the backdrop.
                .with_priority(1),
            )
        });
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(menu)
            .into_any_element()
    }

    fn menu_items(&self, key: &str, agent: &ChainAgent, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let worktree = agent.agent.worktree.clone();
        let item = |name: &str, label: String| {
            menu_item(
                format!("chain-agent-menu-{key}-{name}"),
                label,
                "",
                true,
                &theme,
            )
        };
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.menu = None;
            cx.notify();
        };
        let mut items: Vec<AnyElement> = Vec::new();
        let focus = worktree.clone();
        items.push(
            item("claude", "Claude Code".into())
                .on_click(cx.listener(move |this, _, _, cx| {
                    close(this, cx);
                    cx.emit(FocusAgent(focus.clone()))
                }))
                .into_any_element(),
        );
        for kind in MENU_OPENS {
            let dir = worktree.clone();
            items.push(
                item(kind.id(), kind.label().0.into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        match kind {
                            PanelType::PullRequest => cx.emit(OpenPr::of(dir.clone())),
                            _ => cx.emit(OpenInWorktree(dir.clone(), kind)),
                        }
                    }))
                    .into_any_element(),
            );
        }
        // Its branch is behind origin's: pulled (fast-forwarded) in place.
        let behind = (self.diff_counts.as_ref())
            .filter(|counts| !counts.read(cx).pulling(&worktree))
            .and_then(|counts| Some((counts.clone(), counts.read(cx).behind(&worktree)?.1)));
        if let Some((counts, behind)) = behind {
            let dir = worktree.clone();
            items.push(
                item("pull", format!("Pull (↓{behind} from origin)"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        counts.update(cx, |counts, cx| counts.pull(&dir, cx))
                    }))
                    .into_any_element(),
            );
        }
        // Splitting, what its PRs need run in place (while one runs, what it's doing), asking
        // it to catch up with its base.
        let running = (self.pr_actions.as_ref()).and_then(|a| a.read(cx).running(&worktree));
        let moved = self.moved.contains(&worktree);
        for row in pr_rows(agent, moved, self.statuses(cx), running) {
            let dir = worktree.clone();
            items.push(match row {
                PrRow::Split(label) => item("split", label.into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        cx.emit(SplitPr(dir.clone()))
                    }))
                    .into_any_element(),
                PrRow::Running(running) => menu_item(
                    format!("chain-agent-menu-{key}-running"),
                    running.running(),
                    "",
                    false,
                    &theme,
                )
                .into_any_element(),
                PrRow::Run(action, label) => item(action.id(), label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        cx.emit(RunPrAction(dir.clone(), action))
                    }))
                    .into_any_element(),
                PrRow::Ask(ask) => item(ask.name, ask.label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        cx.emit(AskAgent {
                            worktree: dir.clone(),
                            prompt: ask.prompt.clone(),
                        })
                    }))
                    .into_any_element(),
            });
        }
        items
    }

    /// Between a block and the one below: what each of its agents' branches is stacked on
    /// (the dependency's PR, or its branch without one) and whether that moved or merged; else
    /// the tasks it builds on.
    fn render_connector(&self, block: &ChainBlock, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let rows: Vec<AnyElement> = (block.agents.iter())
            .filter_map(|agent| {
                let on = agent.on.as_ref()?;
                let key = format!("{}-{}", block.id, agent.agent.name);
                let dep = dep_status(agent, self.statuses(cx));
                let badge = agent.dep_pr().and_then(|pr| {
                    let part = pr_status::chain_part(pr);
                    let selector = format!("chain-on-pr-{key}");
                    let tooltip = pr_status::part_tooltip(&part, &dep);
                    let url = match &dep {
                        PrStatus::Pr(pr) => pr.url.clone(),
                        _ => String::new(),
                    };
                    Some(
                        pr_status::part_badge(
                            SharedString::from(selector.clone()),
                            &part,
                            dep.clone(),
                            &theme,
                        )?
                        .debug_selector(move || selector.clone())
                        .tooltip(Tooltip::text(tooltip))
                        .when(!url.is_empty(), |badge| {
                            badge.on_click(move |_, _, cx| cx.open_url(&url))
                        }),
                    )
                });
                let warning = (!block.done)
                    .then(|| {
                        base_warning(
                            format!("chain-on-warning-{key}"),
                            &on.task,
                            self.moved.contains(&agent.agent.worktree),
                            // A linked stack's: GitHub retargets and rebases it (the note below).
                            merged(&dep).is_some() && !on.linked,
                            "PR panel",
                            &theme,
                        )
                    })
                    .flatten();
                let rebased = merged(&dep)
                    .filter(|_| on.linked && !block.done)
                    .map(|dep| {
                        let selector = format!("chain-on-merged-{key}");
                        div()
                            .debug_selector(move || selector)
                            .text_color(rgb(theme.text_muted))
                            .child(format!(
                                "· its PR merged: GitHub retargets and rebases this onto {} itself",
                                dep.base_ref_name
                            ))
                    });
                let selector = format!("chain-on-{key}");
                Some(
                    div()
                        .debug_selector(move || selector)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .flex_none()
                                .child(format!("{} on task {} ·", agent.agent.name, on.task)),
                        )
                        .child(div().min_w_0().truncate().child(on.branch.clone()))
                        .children(badge)
                        .when(on.linked, |this| {
                            this.child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(theme.text_muted))
                                    .child("· linked"),
                            )
                        })
                        .children(rebased)
                        .children(warning)
                        .into_any_element(),
                )
            })
            .collect();
        let builds_on = (rows.is_empty() && !block.depends_on.is_empty()).then(|| {
            div()
                .debug_selector({
                    let id = block.id.clone();
                    move || format!("chain-builds-on-{id}")
                })
                .child(format!("builds on {}", block.depends_on.join(", ")))
        });
        div()
            .flex()
            .gap_1p5()
            .pl_3()
            .text_color(rgb(theme.text_muted))
            .child(
                icon(Icon::Link)
                    .flex_none()
                    .mt(rems(0.125))
                    .text_color(rgb(theme.text_muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .children(rows)
                    .children(builds_on),
            )
            .into_any_element()
    }
}

impl ChainView {
    /// "Pull all" over the chain once an agent's branch is behind origin's: each pulled, the
    /// bottom task's first, stopping at the first that can't be.
    fn render_pull_all(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let counts = self.diff_counts.as_ref()?;
        let read = counts.read(cx);
        let worktrees: Vec<PathBuf> = (self.live_agents())
            .map(|agent| agent.agent.worktree.clone())
            .collect();
        let behind = worktrees
            .iter()
            .filter(|w| read.behind(w).is_some())
            .count();
        if behind == 0 || worktrees.iter().any(|w| read.pulling(w)) {
            return None;
        }
        let counts = counts.clone();
        let branches = if behind == 1 {
            "branch is"
        } else {
            "branches are"
        };
        Some(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap_1()
                .text_color(rgb(theme.warning))
                .child(format!("{behind} {branches} behind origin"))
                .child(
                    icon_button("chain-pull-all", Icon::Pull, theme.warning, theme)
                        .debug_selector(|| "chain-pull-all".into())
                        .tooltip(Tooltip::text(
                            "Pull all: fast-forward each agent's branch to origin's, the bottom \
                            task's first, stopping at the first that can't be",
                        ))
                        .on_click(move |_, _, cx| {
                            let worktrees = worktrees.clone();
                            counts.update(cx, |counts, cx| counts.pull_all(worktrees, cx))
                        }),
                )
                .into_any_element(),
        )
    }
}

impl ChainView {
    /// The header's "Finish chain…" (`TaskAction::FinishChain`), while one of its tasks can be
    /// finished (`task::chain_finishes`).
    fn render_finish_chain(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let states: Vec<TaskState> = self.blocks.iter().map(|block| block.state).collect();
        if !task::chain_finishes(&states) {
            return None;
        }
        let action = TaskAction::FinishChain;
        Some(
            div()
                .flex()
                .justify_end()
                .child(
                    div()
                        .id("chain-finish-chain")
                        .debug_selector(|| "chain-finish-chain".into())
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .rounded_sm()
                        .cursor_pointer()
                        .text_color(rgb(theme.text_muted))
                        .hover(|style| style.bg(rgb(theme.border)))
                        .tooltip(Tooltip::text(action.tooltip()))
                        .child(icon(action.icon()).text_color(rgb(theme.text_muted)))
                        .child(action.label())
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(StartFinishChain(this.task.clone()))
                        })),
                )
                .into_any_element(),
        )
    }
}

impl Render for ChainView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Top first: each task above the ones it builds on, as the split view draws a stack.
        let mut body: Vec<AnyElement> = Vec::new();
        for block in self.blocks.clone().iter().rev() {
            body.push(self.render_block(block, cx));
            if !block.depends_on.is_empty() {
                body.push(self.render_connector(block, cx));
            }
        }
        let pull_all = self.render_pull_all(&theme, cx);
        let finish = self.render_finish_chain(&theme, cx);
        let empty = self.blocks.is_empty().then(|| {
            div()
                .debug_selector(|| "chain-empty".into())
                .text_color(rgb(theme.text_muted))
                .child("This chain's tasks are gone.")
        });
        let backdrop = self.menu.is_some().then(|| {
            click_menu_backdrop(
                None,
                window,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    cx.notify();
                }),
            )
        });
        div()
            .debug_selector(|| "chain".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div()
                    .id("chain-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(finish)
                    .children(pull_all)
                    .children(body)
                    .children(empty),
            )
            .children(backdrop)
    }
}
