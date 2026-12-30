//! Task panel: New task's form (title, summary, links, files, id), then the task it made: its
//! summary, links and files (editable until started), a button to its lead, the plan the lead
//! proposed (editable, to start or discard), the agents started and what they say they did;
//! while the lead or an agent works, a line on what it's doing, or that it needs you.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, Entity, EventEmitter, ExternalPaths,
    FocusHandle, Focusable, MouseButton, PathPromptOptions, Rems, SharedString, Transformation,
    Window, anchored, deferred, div, linear_color_stop, linear_gradient, percentage, prelude::*,
    relative, rems, rgb, rgba,
};

use crate::FONT_FAMILY;
use crate::agent_hook::{Question, Status};
use crate::chain_view::{self, OpenChain};
use crate::diff_counts::{self, DiffCounts};
use crate::github::PrHit;
use crate::icon::{Icon, icon, icon_button};
use crate::jira::Issue;
use crate::jira_search_view::{JiraEvent, JiraSearch};
use crate::panel::PanelType;
use crate::paths::{folder_name, home_relative};
use crate::pr_actions::{self, PrActions, RunFix, RunPrAction};
use crate::pr_search_view::{PrSearch, PrSearchEvent};
use crate::pr_status::{self, PrStatus, PrStatuses};
use crate::selectable_text::selectable;
use crate::stack_updates::{self, StackUpdates};
pub use crate::task::TaskState;
use crate::task::{self, ChainPr, Stage, Task, TaskPr};
use crate::task_list_view::ShowTask;
use crate::task_mcp::{Plan, PlanAgent};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::walkthrough_view::Subject;
use crate::workspace::{click_menu_backdrop, menu_item, menu_panel, repo_branch};

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
const SMALL_FONT_SIZE: Rems = Rems(0.6875);
// A long text block shows this many lines until expanded.
const COLLAPSED_LINES: usize = 4;
// About how many characters fit a line of the panel, to guess how a text wraps.
const CHARS_PER_LINE: usize = 70;

/// Panels an agent's row of icons opens in its worktree. Its heading shows its PR's state and
/// the stacked PRs button (`SplitPr`).
pub const AGENT_OPENS: [PanelType; 6] = [
    PanelType::Terminal,
    PanelType::Claude,
    PanelType::Diff,
    PanelType::Review,
    PanelType::File,
    PanelType::PullRequest,
];

/// Tooltip of Run (a to-do task) and Create and run (New task).
pub const RUN_TOOLTIP: &str = "Run: the lead plans and starts agents itself, in the \
    background; the task shows when they need you";

/// What can be done with a task. Which apply where it is comes from `TaskAction::of`, shared
/// by the Task panel (its controls and "⋮" menu), the Tasks panel's rows and the canvas' task
/// nodes and quick list, so they offer the same.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskAction {
    Accept,
    Discard,
    Start,
    Run,
    // A blocked task's: run the tasks it depends on, then it; one queued so: off that queue.
    RunChain,
    StopChain,
    // A to-do one's: wait on a task picked (`AddToChain`), queued when that one runs.
    AddToChain,
    Pause,
    Resume,
    Edit,
    Finish,
    // Every task of the chain it's in finished at once, after a confirm (`FinishChainView`).
    FinishChain,
    Archive,
    Unarchive,
    Delete,
}

impl TaskAction {
    /// What task `task`, in state `state`, offers, in the order they show; `chain_finishes`:
    /// the chain it's in can be finished at once (`task::chain_finishes`).
    pub fn of(task: &Task, state: TaskState, chain_finishes: bool) -> Vec<TaskAction> {
        let mut actions = Self::own(task, state);
        if chain_finishes && state != TaskState::Archived {
            actions.push(TaskAction::FinishChain);
        }
        actions
    }

    // What task `task`, in state `state`, offers of itself.
    fn own(task: &Task, state: TaskState) -> Vec<TaskAction> {
        use TaskAction::*;
        let mut actions = Vec::new();
        match state {
            // Nothing goes on until it's back.
            TaskState::Archived => return vec![Unarchive, Delete],
            // Discard deletes it: no Delete task… besides.
            TaskState::Proposed => return vec![Accept, Discard, Edit, Archive],
            TaskState::Todo | TaskState::Blocked => {
                actions.extend([Start, Run]);
                // Waiting on its dependencies: run them first, or stop waiting.
                if task.chained {
                    actions.push(StopChain);
                } else {
                    if state == TaskState::Blocked {
                        actions.push(RunChain);
                    }
                    actions.push(AddToChain);
                }
                // Changed as wanted until it's started; then the lead and agents work from it.
                actions.push(Edit);
            }
            TaskState::Finished => {}
            // Started: Pause / Resume reach its agents (none yet, or gone once it's finished).
            _ if task::can_finish(state) && !task.done => {
                if !task.agents.is_empty() {
                    actions.push(if task.paused { Resume } else { Pause });
                }
                actions.push(Finish);
            }
            _ => {}
        }
        if task::can_archive(state) {
            actions.push(Archive);
        }
        if task.stage != Stage::Started || task.done {
            actions.push(Delete);
        }
        actions
    }

    /// Whether it's one of the rarely done ones a "⋮" menu holds (Task panel, canvas node),
    /// not a button of the Task panel's controls or the node.
    pub fn in_menu(self) -> bool {
        use TaskAction::*;
        matches!(
            self,
            AddToChain | Edit | Finish | FinishChain | Archive | Delete
        )
    }

    /// Whether a list row (Tasks panel, the canvas' quick list) has a button for it.
    pub fn on_row(self) -> bool {
        !self.in_menu() || self == TaskAction::Archive
    }

    /// Short lowercase name for debug selectors.
    pub fn name(self) -> &'static str {
        match self {
            TaskAction::Accept => "accept",
            TaskAction::Discard => "discard",
            TaskAction::Start => "start",
            TaskAction::Run => "run",
            TaskAction::RunChain => "run-chain",
            TaskAction::StopChain => "stop-chain",
            TaskAction::AddToChain => "add-to-chain",
            TaskAction::Pause => "pause",
            TaskAction::Resume => "resume",
            TaskAction::Edit => "edit",
            TaskAction::Finish => "finish",
            TaskAction::FinishChain => "finish-chain",
            TaskAction::Archive => "archive",
            TaskAction::Unarchive => "unarchive",
            TaskAction::Delete => "delete",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            TaskAction::Accept => "Accept",
            TaskAction::Discard => "Discard",
            TaskAction::Start => "Start",
            TaskAction::Run => "Run",
            TaskAction::RunChain => "Run chain",
            TaskAction::StopChain => "Stop chain",
            TaskAction::AddToChain => "Add to chain…",
            TaskAction::Pause => "Pause",
            TaskAction::Resume => "Resume",
            TaskAction::Edit => "Edit",
            TaskAction::Finish => "Finish task…",
            TaskAction::FinishChain => "Finish chain…",
            TaskAction::Archive => "Archive",
            TaskAction::Unarchive => "Unarchive",
            TaskAction::Delete => "Delete task…",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            TaskAction::Accept => Icon::Check,
            TaskAction::Discard => Icon::Close,
            TaskAction::Start | TaskAction::Resume => Icon::Play,
            TaskAction::Run => Icon::Run,
            TaskAction::RunChain => Icon::Chain,
            TaskAction::StopChain => Icon::Stop,
            TaskAction::AddToChain => Icon::Plus,
            TaskAction::Pause => Icon::Pause,
            TaskAction::Edit => Icon::Edit,
            TaskAction::Finish => Icon::Check,
            TaskAction::FinishChain => Icon::Link,
            TaskAction::Archive => Icon::Archive,
            TaskAction::Unarchive => Icon::ArchiveRestore,
            TaskAction::Delete => Icon::Trash,
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            TaskAction::Accept => "Accept: keep it as a task to do; Start then starts its lead",
            TaskAction::Discard => "Discard: delete the proposed task",
            TaskAction::Start => {
                "Start the task's lead: a Claude that works out which repos and changes it \
                needs, and proposes agents"
            }
            TaskAction::Run => RUN_TOOLTIP,
            TaskAction::RunChain => {
                "Run chain: run the tasks it depends on (auto mode), then each task of the \
                chain, itself last, once its dependencies' leads say they're done"
            }
            TaskAction::StopChain => {
                "Stop chain: don't run it (or the tasks waiting on it) when its dependencies \
                are done"
            }
            TaskAction::AddToChain => {
                "Add to chain: pick a task for it to run after; when that one is started or \
                queued, it runs by itself once that's done"
            }
            TaskAction::Pause => {
                "Pause: stop its working agents and lead (as Esc does in Claude Code); Resume \
                asks them to go on"
            }
            TaskAction::Resume => "Resume: ask its agents to go on where they stopped",
            TaskAction::Edit => "Edit its title, summary, links and dependencies",
            TaskAction::Finish => "Finish task: remove its agents' worktrees, after a confirm",
            TaskAction::FinishChain => {
                "Finish chain: finish every started task of the chain it's in, choosing which \
                worktrees to remove, after a confirm"
            }
            TaskAction::Archive => "Archive: put it away, out of All",
            TaskAction::Unarchive => "Unarchive: back to where it was",
            TaskAction::Delete => "Delete the task, after a confirm",
        }
    }
}

/// What New task's form holds when Start is clicked.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub links: String,
    pub files: Vec<PathBuf>,
    // "Create and run": the task is run (`RunTask`) once made.
    pub run: bool,
    // The pull requests picked: the task continues them.
    pub prs: Vec<TaskPr>,
    // Ids of the tasks it depends on, as picked.
    pub depends_on: Vec<String>,
}

/// A pull request New task's form continues: its title, and the other task already on its
/// branch (`Task <id> already works on this branch`), if any.
#[derive(Clone, Debug, PartialEq)]
pub struct FormPr {
    pub pr: TaskPr,
    pub title: String,
    pub taken_by: Option<String>,
}

/// Emitted by the form's Start; the workspace makes the task and calls `show_task` (or
/// `set_error`).
pub struct StartTask(pub Draft);

/// Emitted by the form's "PR" button: the workspace opens the PR picker (`open_pr_search`)
/// over its repos.
pub struct FindPr;

/// Emitted by Continue in the form's PR picker, with the PRs picked: the workspace adds them to
/// the form (`set_prs`).
pub struct PickedPrs(pub Vec<PrHit>);

/// Emitted by Save while editing a task not started yet; the workspace changes it and shows it
/// again (or `set_error`).
pub struct EditTask {
    pub task: String,
    pub title: String,
    pub summary: String,
    pub links: String,
    pub depends_on: Vec<String>,
}

/// Emitted by "Lead" (and a to-do task's "Start"); the workspace focuses the task's lead,
/// starting one if none is open.
pub struct OpenLead(pub String);

/// A long text block of a task's overview, collapsed until expanded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TextBlock {
    Summary,
    LeadSummary,
    // An agent's, by index.
    Agent(usize),
}

/// Whether `text` takes more than the collapsed lines, guessing wrapped lines by length.
pub fn is_long(text: &str) -> bool {
    let lines: usize = text
        .lines()
        .map(|line| line.chars().count().div_ceil(CHARS_PER_LINE).max(1))
        .sum();
    lines > COLLAPSED_LINES
}

/// Emitted by a to-do task's "Run": the workspace starts its lead in the background, in auto
/// mode (its plans start their agents without review).
pub struct RunTask(pub String);

/// Emitted by a proposed task's "Accept": the workspace makes it a to-do task.
pub struct AcceptTask(pub String);

/// Emitted by a proposed task's "Discard": the workspace deletes it.
pub struct DiscardTask(pub String);

/// Emitted by the plan's "Start agents" with the plan as edited; the workspace starts them and
/// shows the task again (or `set_error`).
pub struct StartAgents {
    pub task: String,
    pub agents: Vec<PlanAgent>,
}

/// Emitted by the plan's "Discard".
pub struct DiscardPlan(pub String);

/// Emitted by clicking a started agent: the workspace focuses its panel (its worktree's Claude).
pub struct FocusAgent(pub PathBuf);

/// How the user answers what a lead or agent asks, from under its row.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    // Its question's option at this index (from 0).
    Option(usize),
    // A free answer to its question, which has `options` options.
    Text { options: usize, text: String },
    // Its permission prompt: yes, or no.
    Allow,
    Deny,
}

/// Emitted by the answer buttons under a lead's or agent's row: the workspace types the answer
/// into the Claude in folder `.0`.
pub struct AnswerClaude(pub PathBuf, pub Answer);

/// Emitted by an agent's row of panel icons: the workspace opens a panel of that type in its
/// worktree (or focuses the one open there), as the sidebar's "Open:" row does.
pub struct OpenInWorktree(pub PathBuf, pub PanelType);

/// Emitted by a PR badge or button: the workspace shows the PR panel of `worktree`, or in canvas
/// mode the PR's node (`Workspace::show_pr`): `branch`'s, a stack part's, else the worktree's.
pub struct OpenPr {
    pub worktree: PathBuf,
    pub branch: Option<String>,
}

impl OpenPr {
    /// The PR of `worktree`'s own branch.
    pub fn of(worktree: PathBuf) -> Self {
        OpenPr {
            worktree,
            branch: None,
        }
    }
}

/// Emitted by an agent's "Split into stacked PRs" button: the workspace shows the split panel
/// of its worktree.
pub struct SplitPr(pub PathBuf);

/// Emitted by "Diff": the workspace shows the task's diff panel.
pub struct OpenTaskDiff(pub String);

/// Emitted by "Review": the workspace shows the task's review panel.
pub struct OpenTaskReview(pub String);

/// Emitted by "Walk me through" and "Re-generate": the workspace has Claude Code generate the
/// task's (or tracked PR's) walkthrough in the background.
pub struct WalkMeThrough(pub Subject);

/// Emitted by the Stop next to "Generating walkthrough…": the workspace stops generating it.
pub struct StopWalkthrough(pub Subject);

/// Emitted by "Walkthrough": the workspace shows the task's (or tracked PR's) walkthrough panel.
pub struct OpenWalkthrough(pub Subject);

/// Emitted by "Open in tab": the workspace moves the task's panels into its tab.
pub struct OpenInTab(pub String);

/// Emitted by "Finish task…": the workspace checks what removing the agents' worktrees would
/// lose and calls `show_finish`.
pub struct StartFinish(pub String);

/// Emitted by the finish confirm: the workspace removes the agents' worktrees (and their
/// branches if `delete_branches`) and marks the task done.
pub struct FinishTask {
    pub task: String,
    pub delete_branches: bool,
}

/// Emitted by "Finish chain…": the workspace shows the confirm for finishing the chain task
/// `0` is in (`FinishChainView`).
pub struct StartFinishChain(pub String);

/// Emitted by "Delete task…" on a finished task: the workspace asks, then deletes it.
pub struct DeleteTask(pub String);

/// Emitted by "Archive" (`task::can_archive`): the workspace archives the task.
pub struct ArchiveTask(pub String);

/// Emitted by "Unarchive" on an archived task: the workspace brings it back.
pub struct UnarchiveTask(pub String);

/// An agent's worktree in the finish confirm, with what removing it would lose.
#[derive(Clone, Debug, PartialEq)]
pub struct FinishRow {
    pub name: String,
    // Its "repo · branch".
    pub place: String,
    pub loss: Result<crate::git::WorktreeLoss, String>,
}

// An agent of the proposed plan, as being edited.
struct PlanRow {
    repo: String,
    name: Entity<TextInput>,
    prompt: Entity<TextInput>,
}

impl TaskState {
    pub fn label(self) -> &'static str {
        match self {
            TaskState::Proposed => "Proposed",
            TaskState::Todo => "To do",
            TaskState::Blocked => "Blocked",
            TaskState::Planning => "Planning",
            TaskState::PlanReady => "Plan ready",
            TaskState::Working => "Working",
            TaskState::NeedsYou => "Needs you",
            TaskState::Waiting => "Waiting for you",
            TaskState::Paused => "Paused",
            TaskState::Finished => "Finished",
            TaskState::Archived => "Archived",
        }
    }

    /// Its dot's color: as the agents' status dots where it's one of theirs.
    pub fn color(self, theme: &Theme) -> u32 {
        match self {
            TaskState::Working | TaskState::Planning => theme.agent_working,
            TaskState::NeedsYou | TaskState::PlanReady => theme.agent_permission,
            TaskState::Waiting => theme.agent_done,
            // Stands out a little: nothing goes on until it's resumed.
            TaskState::Paused => theme.warning,
            TaskState::Finished | TaskState::Todo | TaskState::Blocked | TaskState::Archived => {
                theme.text_muted
            }
            // Waits for review.
            TaskState::Proposed => theme.accent,
        }
    }
}

/// What a task's lead or agent is doing, as its row shows it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    // `None` when its Claude isn't open or hasn't said.
    pub status: Option<Status>,
    // What it's doing right now while busy: what it works on (its progress note or todo item),
    // else its last tool; while it needs you, what it asks.
    pub line: Option<String>,
    // Its last tool, when `line` says what it works on: shown smaller after it.
    pub detail: Option<String>,
    // What it asks the user (`AskUserQuestion`), while it needs them.
    pub questions: Vec<Question>,
    // It needs you before its session started: no hook said anything since it was started
    // with a prompt (`STARTUP_WAIT`), e.g. Claude Code asks whether to allow imports. Only its
    // terminal can answer that.
    pub startup: bool,
}

/// Another task as a task's panel shows it: in its dependencies, or to pick one.
#[derive(Clone, Debug, PartialEq)]
pub struct TaskLink {
    pub id: String,
    pub title: String,
    pub state: TaskState,
}

/// The tasks a task's panel shows with it; set by the workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskLinks {
    // The ones it depends on, in order.
    pub depends_on: Vec<TaskLink>,
    // The ones depending on it.
    pub dependents: Vec<TaskLink>,
    // What its form's "Depends on" can add: unfinished tasks not waiting on it.
    pub pickable: Vec<TaskLink>,
    // Ids of the unfinished tasks depending on it (directly or not): it can't be archived.
    pub unfinished_dependents: Vec<String>,
    // The chain it's in can be finished at once (`task::chain_finishes`): Finish chain….
    pub chain_finishes: bool,
    // What Add to chain… can pick to run after, chains' last tasks first (`task::chain_targets`).
    pub chain_targets: Vec<TaskLink>,
    // Ids of the tasks it depends on that aren't done (`task::waiting_on`).
    pub waiting_on: Vec<String>,
}

/// Emitted by "Run chain" on a blocked task: the workspace runs what it depends on and queues
/// the rest, itself included.
pub struct RunChain(pub String);

/// Emitted by "Stop chain" on a queued task: the workspace unqueues it and its dependents.
pub struct StopChain(pub String);

/// Emitted by Add to chain…'s picker: task `task` is to run after task `after`
/// (`Workspace::add_to_chain`).
pub struct JoinChain {
    pub task: String,
    pub after: String,
}

/// Emitted by "Pause": the workspace interrupts the task's working agents and lead.
pub struct PauseTask(pub String);

/// Emitted by "Resume": the workspace asks the task's agents to go on.
pub struct ResumeTask(pub String);

pub struct TaskView {
    // `None` while it's New task's form.
    task: Option<Task>,
    // The task's folder, where its files are.
    folder: Option<PathBuf>,
    // The form is shown for the task, to change it (only before it's started).
    editing: bool,
    title_input: Entity<TextInput>,
    summary_input: Entity<TextInput>,
    links_input: Entity<TextInput>,
    id_input: Entity<TextInput>,
    // Files picked or dropped so far, copied into the task's folder on Start.
    files: Vec<PathBuf>,
    // Why Start didn't make the task.
    error: Option<String>,
    // Start was clicked; the workspace is copying the files (or starting the plan's agents).
    starting: bool,
    // The task's plan as shown, and its agents being edited; rebuilt when the lead proposes
    // another.
    shown_plan: Option<Plan>,
    plan_rows: Vec<PlanRow>,
    // The finish confirm is shown, with each agent's worktree; empty while it's being checked.
    finishing: Option<Vec<FinishRow>>,
    // Its "also delete the branches" box.
    delete_branches: bool,
    // Where the task is, and what each of its agents (by index) and its lead are doing; set by
    // the workspace as that changes.
    state: TaskState,
    agents_live: Vec<Live>,
    lead_live: Live,
    // The free answer box of each lead or agent (by its folder) asking a question it can be
    // answered in place (`answerable`).
    answer_inputs: HashMap<PathBuf, Entity<TextInput>>,
    // Each agent's worktree color, as the sidebar shows it; set by the workspace.
    agent_colors: Vec<u32>,
    // Per agent, the chain of PRs it's stacked on and its own, bottom first; empty for one not
    // stacked on a dependency's (`Workspace::pr_chain_of`).
    chains: Vec<Vec<ChainPr>>,
    // Agents' worktrees whose stacked-on branch has commits they don't; checked in the
    // background as the chains or the counts change.
    moved: HashSet<PathBuf>,
    _moved_check: Option<gpui::Task<()>>,
    // The form's Jira search, while open.
    jira: Option<Entity<JiraSearch>>,
    // The form's pull request picker, while open.
    pr_search: Option<Entity<PrSearch>>,
    // The pull requests the task made continues, until it's filled in otherwise.
    prs: Vec<FormPr>,
    // Whether each agent's branch has a PR; the workspace's, set by it.
    pr_statuses: Option<Entity<PrStatuses>>,
    // The PR actions running in place and their failures; the workspace's, set by it.
    pr_actions: Option<Entity<PrActions>>,
    // Which agents' stacks are behind their base, and merging it up them (the workspace's).
    stack_updates: Option<Entity<StackUpdates>>,
    diff_counts: Option<Entity<DiffCounts>>,
    // Whether any agent's branch changed anything (something to walk through); `None` while
    // checked. Checked again when the agents or what they're doing change.
    has_changes: Option<bool>,
    _changes_check: Option<gpui::Task<()>>,
    // Whether its walkthrough is being generated; set by the workspace.
    walkthrough_generating: bool,
    // Whether the header's "⋮" menu (edit, finish, delete) is open.
    menu_open: bool,
    // The long text blocks expanded, by task id; in memory only.
    expanded: HashSet<(String, TextBlock)>,
    // The other tasks it shows; the workspace's, set by it.
    links: TaskLinks,
    // The form's "Depends on" as picked, and whether its list to add one is open.
    picked_deps: Vec<String>,
    deps_menu_open: bool,
    // Add to chain…'s picker is shown.
    chain_picker_open: bool,
    focus_handle: FocusHandle,
}

impl TaskView {
    /// New task's form.
    pub fn form(cx: &mut Context<Self>) -> Self {
        Self {
            task: None,
            folder: None,
            editing: false,
            title_input: cx.new(|cx| {
                TextInput::new(false, "Short name; the summary's first line if empty", cx)
            }),
            summary_input: cx.new(|cx| {
                TextInput::new(true, "What should be done? Paste the ticket's text…", cx)
                    .wrapped(20)
                    .min_lines(6)
            }),
            links_input: cx.new(|cx| {
                TextInput::new(true, "Tickets, docs, designs: one link per line", cx).wrapped(4)
            }),
            id_input: cx.new(|cx| TextInput::new(false, "e.g. PROJ-123; generated if empty", cx)),
            files: Vec::new(),
            error: None,
            starting: false,
            shown_plan: None,
            plan_rows: Vec::new(),
            finishing: None,
            delete_branches: false,
            state: TaskState::Planning,
            agents_live: Vec::new(),
            lead_live: Live::default(),
            answer_inputs: HashMap::new(),
            agent_colors: Vec::new(),
            chains: Vec::new(),
            moved: HashSet::new(),
            _moved_check: None,
            jira: None,
            pr_search: None,
            prs: Vec::new(),
            pr_statuses: None,
            pr_actions: None,
            stack_updates: None,
            diff_counts: None,
            has_changes: None,
            _changes_check: None,
            walkthrough_generating: false,
            menu_open: false,
            expanded: HashSet::new(),
            links: TaskLinks::default(),
            picked_deps: Vec::new(),
            deps_menu_open: false,
            chain_picker_open: false,
            focus_handle: cx.focus_handle(),
        }
    }

    /// Task `task`, whose files are in `folder`.
    pub fn with_task(task: Task, folder: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = Self::form(cx);
        view.show_task(task, folder, cx);
        view
    }

    /// The task shown; `None` for the form.
    pub fn task(&self) -> Option<&Task> {
        self.task.as_ref()
    }

    /// Files added to the form so far.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Why the form or the plan's agents didn't go through: also why an auto task's plan didn't
    /// start, kept on the task.
    pub fn error(&self) -> Option<&str> {
        let task = self.task.as_ref();
        (self.error.as_deref()).or_else(|| task?.start_error.as_deref())
    }

    /// Focuses the summary box (what the form needs).
    pub fn focus_summary(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_none() || self.editing {
            self.summary_input.focus_handle(cx).focus(window);
        }
    }

    /// The form's summary as typed.
    pub fn summary<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.summary_input.read(cx).text()
    }

    /// Fills in the form's summary.
    pub fn set_summary(&mut self, summary: &str, cx: &mut Context<Self>) {
        self.summary_input
            .update(cx, |input, cx| input.set_text(summary, cx));
    }

    /// Fills in the whole form (e.g. from a Jira ticket); the user edits it and makes the task.
    pub fn fill(
        &mut self,
        id: &str,
        title: &str,
        summary: &str,
        links: &str,
        cx: &mut Context<Self>,
    ) {
        let fields = [
            (&self.id_input, id),
            (&self.title_input, title),
            (&self.summary_input, summary),
            (&self.links_input, links),
        ];
        for (input, text) in fields {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    /// The form's Jira search, while open.
    pub fn jira(&self) -> Option<&Entity<JiraSearch>> {
        self.jira.as_ref()
    }

    /// Shows a Jira search above the form; a picked ticket fills the form in.
    pub fn open_jira(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.pr_search = None;
        let jira = cx.new(|cx| JiraSearch::new(window, cx));
        cx.subscribe_in(&jira, window, |this, _, event: &JiraEvent, window, cx| {
            this.jira = None;
            if let JiraEvent::Picked(issue) = event {
                this.fill_from_jira(issue, cx);
            }
            this.focus_summary(window, cx);
            cx.notify();
        })
        .detach();
        self.jira = Some(jira);
        cx.notify();
    }

    /// Fills in the form from Jira ticket `issue`: its key as the id (if it makes one), its
    /// summary as the title, its description as the summary, its page as the link.
    pub fn fill_from_jira(&mut self, issue: &Issue, cx: &mut Context<Self>) {
        let key = if crate::task::check_id(&issue.key).is_ok() {
            issue.key.as_str()
        } else {
            ""
        };
        let summary = match issue.description.as_str() {
            "" => issue.summary.as_str(),
            description => description,
        };
        let link = issue.url.as_deref().unwrap_or_default();
        self.fill(key, &issue.summary, summary, link, cx);
        self.prs.clear();
    }

    /// The form's pull request picker, while open.
    pub fn pr_search(&self) -> Option<&Entity<PrSearch>> {
        self.pr_search.as_ref()
    }

    /// The pull requests the task made continues.
    pub fn prs(&self) -> &[FormPr] {
        &self.prs
    }

    /// Shows a picker over the open PRs of `roots` (with `gh`) instead of the form; the PRs
    /// picked are emitted (`PickedPrs`) for the workspace.
    pub fn open_pr_search(
        &mut self,
        gh: PathBuf,
        roots: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.jira = None;
        let search = cx.new(|cx| PrSearch::new(gh, roots, window, cx));
        cx.subscribe_in(
            &search,
            window,
            |this, _, event: &PrSearchEvent, window, cx| {
                this.pr_search = None;
                if let PrSearchEvent::Continue(hits) = event {
                    cx.emit(PickedPrs(hits.clone()));
                }
                this.focus_summary(window, cx);
                cx.notify();
            },
        )
        .detach();
        self.pr_search = Some(search);
        cx.notify();
    }

    /// The form continues pull requests `prs` (task id `id`): its title is the first one's
    /// (`+N` for the others), their pages are added to the links; the summary says what's left.
    pub fn set_prs(&mut self, prs: Vec<FormPr>, id: &str, cx: &mut Context<Self>) {
        let Some(first) = prs.first() else {
            return;
        };
        let title = match prs.len() {
            1 => first.title.clone(),
            n => format!("{} +{}", first.title, n - 1),
        };
        let mut links: Vec<String> = (self.links_input.read(cx).text().lines())
            .map(|line| line.trim().to_string())
            .filter(|line| !line.is_empty())
            .collect();
        for pr in &prs {
            if !links.contains(&pr.pr.url) {
                links.push(pr.pr.url.clone());
            }
        }
        let fields = [
            (&self.id_input, id.to_string()),
            (&self.title_input, title),
            (&self.links_input, links.join("\n")),
        ];
        for (input, text) in fields {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.prs = prs;
        cx.notify();
    }

    /// The form no longer continues its PR `ix`.
    fn remove_pr(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.prs.len() {
            self.prs.remove(ix);
            cx.notify();
        }
    }

    /// The agents' PR statuses to show (the workspace's); looks up the shown task's.
    pub fn set_pr_statuses(&mut self, statuses: Entity<PrStatuses>, cx: &mut Context<Self>) {
        cx.observe(&statuses, |_, _, cx| cx.notify()).detach();
        self.pr_statuses = Some(statuses);
        self.look_up_prs(true, cx);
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

    /// The agents' change counts to show (the workspace's); counts the shown task's.
    pub fn set_diff_counts(&mut self, counts: Entity<DiffCounts>, cx: &mut Context<Self>) {
        cx.observe(&counts, |this, _, cx| {
            // The agents committed: a stacked-on branch may have moved too.
            this.check_moved(cx);
            cx.notify()
        })
        .detach();
        self.diff_counts = Some(counts);
        self.count_changes(cx);
    }

    /// The branch agent `ix`'s PRs are stacked on: a dependency's (top) PR branch.
    fn stacked_on(&self, ix: usize) -> Option<&ChainPr> {
        let task = self.task.as_ref()?;
        let chain = self.chains.get(ix)?;
        chain.iter().rev().find(|pr| pr.task != task.id)
    }

    /// Checks in the background which agents' stacked-on branches moved (`chain_view::moved_bases`).
    fn check_moved(&mut self, cx: &mut Context<Self>) {
        let Some(task) = self.task.as_ref().filter(|task| !task.done) else {
            return;
        };
        let stacked: Vec<(PathBuf, String)> = (task.agents.iter().enumerate())
            .filter_map(|(ix, agent)| {
                Some((agent.worktree.clone(), self.stacked_on(ix)?.branch.clone()))
            })
            .collect();
        if stacked.is_empty() {
            self.moved.clear();
            return;
        }
        let job = cx.background_spawn(async move { chain_view::moved_bases(&stacked) });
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

    /// Counts the changes of the task's agents' worktrees not counted yet; the workspace counts
    /// them again as the agents work. Not for a finished task, whose worktrees are gone.
    fn count_changes(&mut self, cx: &mut Context<Self>) {
        let (Some(counts), Some(task)) = (&self.diff_counts, &self.task) else {
            return;
        };
        if task.done {
            return;
        }
        let agents: Vec<_> = (task.agents.iter())
            .map(|a| (a.worktree.clone(), a.base.clone()))
            .collect();
        counts.update(cx, |counts, cx| {
            for (worktree, base) in &agents {
                counts.ensure(worktree, base.as_ref(), cx);
            }
        });
    }

    /// Looks up the PRs of the task's agents' branches: all of them when `again`, else those not
    /// looked up yet. Not for a finished task, whose worktrees are gone.
    pub fn look_up_prs(&mut self, again: bool, cx: &mut Context<Self>) {
        let (Some(statuses), Some(task)) = (&self.pr_statuses, &self.task) else {
            return;
        };
        if task.done {
            return;
        }
        let worktrees: Vec<PathBuf> = task.agents.iter().map(|a| a.worktree.clone()).collect();
        // Stacked PRs' part branches, by the worktree they're split from.
        let parts: Vec<(PathBuf, String)> = (task.agents.iter())
            .flat_map(|agent| {
                let parts = agent.stack.iter().flat_map(|stack| stack.built().parts);
                parts.map(|part| (agent.worktree.clone(), part.branch))
            })
            .collect();
        statuses.update(cx, |statuses, cx| {
            for worktree in &worktrees {
                if again {
                    statuses.refresh(worktree, cx);
                } else {
                    statuses.ensure(worktree, cx);
                }
            }
            for (worktree, branch) in &parts {
                if again {
                    statuses.refresh_branch(worktree, branch, cx);
                } else {
                    statuses.ensure_branch(worktree, branch, cx);
                }
            }
        });
        // The dependencies' PRs the agents' are stacked on.
        let chain: Vec<(PathBuf, String)> = (self.chains.iter().flatten())
            .map(|pr| (pr.worktree.clone(), pr.branch.clone()))
            .collect();
        if let Some(statuses) = &self.pr_statuses {
            statuses.update(cx, |statuses, cx| {
                for (worktree, branch) in &chain {
                    if again {
                        statuses.refresh_branch(worktree, branch, cx);
                    } else {
                        statuses.ensure_branch(worktree, branch, cx);
                    }
                }
            });
        }
    }

    /// Shows `task` instead of the form (or again, changed); a newly proposed plan replaces the
    /// one being edited.
    pub fn show_task(&mut self, task: Task, folder: PathBuf, cx: &mut Context<Self>) {
        if task.plan != self.shown_plan {
            self.shown_plan = task.plan.clone();
            let agents = task.plan.iter().flat_map(|plan| &plan.agents);
            self.plan_rows = agents
                .map(|agent| PlanRow {
                    repo: agent.repo.clone(),
                    name: cx.new(|cx| {
                        let mut input = TextInput::new(false, "name", cx);
                        input.set_text(&agent.name, cx);
                        input
                    }),
                    prompt: cx.new(|cx| {
                        let mut input = TextInput::new(true, "What it should do", cx).wrapped(8);
                        input.set_text(&agent.prompt, cx);
                        input
                    }),
                })
                .collect();
            self.error = None;
        }
        // Started meanwhile (e.g. from the Tasks panel): too late to edit.
        if task.stage == Stage::Started {
            self.editing = false;
        }
        // Add to chain… is for a to-do one not queued yet, and for this task only.
        let other_task = self.task.as_ref().is_some_and(|shown| shown.id != task.id);
        if other_task || task.stage != Stage::Todo || task.chained {
            self.chain_picker_open = false;
        }
        // Another task's agents are looked up afresh; the same task's new agents once.
        let other = self.task.as_ref().is_none_or(|shown| shown.id != task.id);
        let agents_changed = other || self.task.as_ref().is_none_or(|t| t.agents != task.agents);
        self.task = Some(task);
        self.folder = Some(folder);
        self.starting = false;
        self.look_up_prs(other, cx);
        self.count_changes(cx);
        if agents_changed {
            self.check_changes(cx);
        }
        cx.notify();
    }

    /// Whether the shown task's text `block` is expanded.
    pub fn is_expanded(&self, block: TextBlock) -> bool {
        self.task
            .as_ref()
            .is_some_and(|task| self.expanded.contains(&(task.id.clone(), block)))
    }

    fn toggle_expanded(&mut self, block: TextBlock, cx: &mut Context<Self>) {
        let Some(task) = &self.task else { return };
        let key = (task.id.clone(), block);
        if !self.expanded.remove(&key) {
            self.expanded.insert(key);
        }
        cx.notify();
    }

    /// Whether the header's "⋮" menu is open.
    pub fn menu_open(&self) -> bool {
        self.menu_open
    }

    /// Whether its walkthrough is being generated.
    pub fn walkthrough_generating(&self) -> bool {
        self.walkthrough_generating
    }

    pub fn set_walkthrough_generating(&mut self, generating: bool, cx: &mut Context<Self>) {
        if self.walkthrough_generating != generating {
            self.walkthrough_generating = generating;
            cx.notify();
        }
    }

    /// Whether any agent's branch changed anything; `None` while being checked.
    pub fn has_changes(&self) -> Option<bool> {
        self.has_changes
    }

    /// Checks in the background whether any agent's branch has changes (`git::branch_diff`,
    /// since its dependency's branch if it started from one), so "Walk me through" is only
    /// offered with something to walk through.
    fn check_changes(&mut self, cx: &mut Context<Self>) {
        let agents: Vec<(PathBuf, Option<String>)> = self
            .task
            .iter()
            .flat_map(|task| &task.agents)
            .map(|agent| {
                let base = agent.base.as_ref().map(|base| base.branch.clone());
                (agent.worktree.clone(), base)
            })
            .collect();
        let changed = cx.background_spawn(async move {
            agents.iter().any(|(worktree, base)| {
                crate::git::branch_diff(worktree, base.as_deref())
                    .is_ok_and(|(_, lines)| !lines.is_empty())
            })
        });
        // Replacing it drops (cancels) a check still running.
        self._changes_check = Some(cx.spawn(async move |this, cx| {
            let changed = changed.await;
            let _ = this.update(cx, |this, cx| {
                if this.has_changes != Some(changed) {
                    this.has_changes = Some(changed);
                    cx.notify();
                }
            });
        }));
    }

    /// Whether the task is shown in the form, being changed.
    pub fn editing(&self) -> bool {
        self.editing
    }

    /// Whether the user is in the middle of something here (changing the task, starting it,
    /// confirming its finish), so the panel mustn't switch to another task.
    pub fn busy(&self) -> bool {
        self.editing || self.starting || self.finishing.is_some()
    }

    /// Shows the form filled in with the task, to change it; only before it's started.
    pub fn edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.task.clone() else {
            return;
        };
        if task.stage == Stage::Started {
            return;
        }
        self.title_input
            .update(cx, |input, cx| input.set_text(&task.title, cx));
        self.summary_input
            .update(cx, |input, cx| input.set_text(&task.summary, cx));
        self.links_input
            .update(cx, |input, cx| input.set_text(&task.links.join("\n"), cx));
        self.picked_deps = task.depends_on.clone();
        self.deps_menu_open = false;
        self.editing = true;
        self.error = None;
        self.focus_summary(window, cx);
        cx.notify();
    }

    /// Back to the task, after Save (the workspace shows it changed) or Cancel.
    pub fn stop_editing(&mut self, cx: &mut Context<Self>) {
        self.editing = false;
        self.error = None;
        cx.notify();
    }

    /// Agents of the proposed plan still in it, as edited.
    pub fn plan_agents(&self, cx: &gpui::App) -> Vec<PlanAgent> {
        self.plan_rows
            .iter()
            .map(|row| PlanAgent {
                repo: row.repo.clone(),
                name: row.name.read(cx).text().trim().to_string(),
                prompt: row.prompt.read(cx).text().to_string(),
            })
            .collect()
    }

    fn remove_plan_row(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.plan_rows.len() {
            self.plan_rows.remove(ix);
            cx.notify();
        }
    }

    /// Where the task is, as shown.
    pub fn state(&self) -> TaskState {
        self.state
    }

    /// Its state line's text: where it is; for a queued one, what it runs after.
    pub fn state_text(&self) -> String {
        match &self.task {
            // A queued one isn't stuck: it runs by itself once they're done.
            Some(task) if task.chained => {
                let waiting: Vec<&str> = self.links.waiting_on.iter().map(String::as_str).collect();
                format!("To do · {}", task::queued_note(&waiting))
            }
            _ => self.state.label().to_string(),
        }
    }

    /// Shows where the task is and what its agents and lead are doing.
    pub fn set_live(
        &mut self,
        state: TaskState,
        agents: Vec<Live>,
        lead: Live,
        cx: &mut Context<Self>,
    ) {
        if self.state != state || self.agents_live != agents || self.lead_live != lead {
            self.state = state;
            self.agents_live = agents;
            self.lead_live = lead;
            self.update_answer_inputs(cx);
            // The agents are doing something: their changes may have too.
            self.check_changes(cx);
            cx.notify();
        }
    }

    /// A free answer box for each lead or agent asking a question it can be answered in place,
    /// a new one per question asked.
    fn update_answer_inputs(&mut self, cx: &mut Context<Self>) {
        let worktrees = self.task.iter().flat_map(|task| &task.agents);
        let worktrees = worktrees.map(|agent| Some(agent.worktree.clone()));
        let asking: Vec<PathBuf> = worktrees
            .zip(&self.agents_live)
            .chain([(self.folder.clone(), &self.lead_live)])
            .filter_map(|(dir, live)| answerable(live).and(dir))
            .collect();
        self.answer_inputs.retain(|dir, _| asking.contains(dir));
        for dir in asking {
            self.answer_inputs
                .entry(dir)
                .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or type an answer…", cx)));
        }
    }

    /// What the agents (in order) and the lead are doing, as shown.
    pub fn live(&self) -> (&[Live], &Live) {
        (&self.agents_live, &self.lead_live)
    }

    /// Colors of the agents' worktrees, in agent order.
    pub fn set_agent_colors(&mut self, colors: Vec<u32>, cx: &mut Context<Self>) {
        if self.agent_colors != colors {
            self.agent_colors = colors;
            cx.notify();
        }
    }

    /// Per agent, the chain of PRs it's stacked on (with its own); looks their PRs up.
    pub fn set_chains(&mut self, chains: Vec<Vec<ChainPr>>, cx: &mut Context<Self>) {
        if self.chains != chains {
            self.chains = chains;
            self.look_up_prs(false, cx);
            self.check_moved(cx);
            cx.notify();
        }
    }

    /// The finish confirm's rows, while it's shown.
    pub fn finishing(&self) -> Option<&[FinishRow]> {
        self.finishing.as_deref()
    }

    /// Does `action` on task `id`: Edit and Finish task… here, the rest by the workspace.
    fn do_action(
        &mut self,
        id: &str,
        action: TaskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let id = id.to_string();
        match action {
            TaskAction::Edit => self.edit(window, cx),
            TaskAction::Finish => self.start_finish(cx),
            TaskAction::FinishChain => cx.emit(StartFinishChain(id)),
            TaskAction::Accept => cx.emit(AcceptTask(id)),
            TaskAction::Discard => cx.emit(DiscardTask(id)),
            TaskAction::Start => cx.emit(OpenLead(id)),
            TaskAction::Run => cx.emit(RunTask(id)),
            TaskAction::RunChain => cx.emit(RunChain(id)),
            TaskAction::StopChain => cx.emit(StopChain(id)),
            TaskAction::AddToChain => self.start_add_to_chain(cx),
            TaskAction::Pause => cx.emit(PauseTask(id)),
            TaskAction::Resume => cx.emit(ResumeTask(id)),
            TaskAction::Archive => cx.emit(ArchiveTask(id)),
            TaskAction::Unarchive => cx.emit(UnarchiveTask(id)),
            TaskAction::Delete => cx.emit(DeleteTask(id)),
        }
    }

    /// Shows the finish confirm, and asks the workspace what it would lose.
    pub fn start_finish(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.task else {
            return;
        };
        let event = StartFinish(task.id.clone());
        self.finishing = Some(Vec::new());
        cx.emit(event);
        cx.notify();
    }

    /// The finish confirm's rows, once checked.
    pub fn show_finish(&mut self, rows: Vec<FinishRow>, cx: &mut Context<Self>) {
        if self.finishing.is_some() {
            self.finishing = Some(rows);
            cx.notify();
        }
    }

    /// Ticks or unticks "Also delete the branches".
    pub fn toggle_delete_branches(&mut self, cx: &mut Context<Self>) {
        self.delete_branches = !self.delete_branches;
        cx.notify();
    }

    /// Confirms finishing: emits it for the workspace and hides the confirm.
    pub fn finish(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.task else {
            return;
        };
        let event = FinishTask {
            task: task.id.clone(),
            delete_branches: self.delete_branches,
        };
        self.finishing = None;
        cx.emit(event);
        cx.notify();
    }

    /// Emits the plan as edited, for the workspace to start its agents.
    pub fn start_agents(&mut self, cx: &mut Context<Self>) {
        let Some(task) = &self.task else {
            return;
        };
        if self.starting || self.plan_rows.is_empty() {
            return;
        }
        let event = StartAgents {
            task: task.id.clone(),
            agents: self.plan_agents(cx),
        };
        self.starting = true;
        self.error = None;
        cx.emit(event);
        cx.notify();
    }

    /// The other tasks it shows (its dependencies, its dependents, what the form can pick).
    pub fn set_links(&mut self, links: TaskLinks, cx: &mut Context<Self>) {
        if self.links != links {
            self.links = links;
            cx.notify();
        }
    }

    /// The other tasks it shows.
    pub fn links(&self) -> &TaskLinks {
        &self.links
    }

    /// Shows Add to chain…'s picker.
    pub fn start_add_to_chain(&mut self, cx: &mut Context<Self>) {
        self.chain_picker_open = true;
        self.menu_open = false;
        cx.notify();
    }

    /// Whether Add to chain…'s picker is shown.
    pub fn adding_to_chain(&self) -> bool {
        self.chain_picker_open
    }

    /// Picks task `after` in Add to chain…'s picker: the workspace makes it wait on it.
    pub fn pick_chain_target(&mut self, after: &str, cx: &mut Context<Self>) {
        let Some(task) = &self.task else {
            return;
        };
        self.chain_picker_open = false;
        cx.emit(JoinChain {
            task: task.id.clone(),
            after: after.to_string(),
        });
        cx.notify();
    }

    /// Add to chain…'s picker: the tasks it can run after (`TaskLinks::chain_targets`).
    fn render_chain_picker(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let rows: Vec<AnyElement> = (self.links.chain_targets.iter())
            .map(|link| {
                let selector = format!("task-chain-option-{}", link.id);
                let id = link.id.clone();
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_1p5()
                    .py_0p5()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .on_click(cx.listener(move |this, _, _, cx| this.pick_chain_target(&id, cx)))
                    .child(
                        div()
                            .flex_none()
                            .size(rems(0.5))
                            .rounded_full()
                            .bg(rgb(link.state.color(&theme))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{} · {}", link.id, link.title)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(link.state.label()),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty().then(|| {
            div()
                .px_1p5()
                .text_color(rgb(theme.text_muted))
                .child("No other unfinished task to run after")
        });
        let close = icon_button("task-chain-close", Icon::Close, theme.text_muted, &theme)
            .debug_selector(|| "task-chain-close".into())
            .tooltip(Tooltip::text("Close"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.chain_picker_open = false;
                cx.notify();
            }));
        div()
            .debug_selector(|| "task-chain-picker".into())
            .flex()
            .flex_col()
            .py_0p5()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.background))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px_1p5()
                    .child(label_text("Run after…", &theme))
                    .child(close),
            )
            .children(rows)
            .children(empty)
            .into_any_element()
    }

    /// The form's "Depends on" as picked.
    pub fn picked_deps(&self) -> &[String] {
        &self.picked_deps
    }

    /// Adds task `id` to the form's "Depends on" and closes its list.
    pub fn pick_dep(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.picked_deps.iter().any(|dep| dep == id) {
            self.picked_deps.push(id.to_string());
        }
        self.deps_menu_open = false;
        cx.notify();
    }

    fn unpick_dep(&mut self, id: &str, cx: &mut Context<Self>) {
        self.picked_deps.retain(|dep| dep != id);
        cx.notify();
    }

    /// Shows why the task couldn't be made, back in the form.
    pub fn set_error(&mut self, error: String, cx: &mut Context<Self>) {
        self.error = Some(error);
        self.starting = false;
        cx.notify();
    }

    /// Adds `paths` to the form's files, once each.
    pub fn add_files(&mut self, paths: impl IntoIterator<Item = PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            if !self.files.contains(&path) {
                self.files.push(path);
            }
        }
        cx.notify();
    }

    fn remove_file(&mut self, ix: usize, cx: &mut Context<Self>) {
        if ix < self.files.len() {
            self.files.remove(ix);
            cx.notify();
        }
    }

    /// Asks for files (system picker), then adds them.
    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Add to task".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.add_files(paths, cx));
        })
        .detach();
    }

    /// Emits what the form holds, for the workspace to make the task (or change it, while
    /// editing); `run` it once made ("Create and run").
    pub fn start(&mut self, run: bool, cx: &mut Context<Self>) {
        if self.editing {
            let Some(task) = &self.task else {
                return;
            };
            let event = EditTask {
                task: task.id.clone(),
                title: self.title_input.read(cx).text().to_string(),
                summary: self.summary_input.read(cx).text().to_string(),
                links: self.links_input.read(cx).text().to_string(),
                depends_on: self.picked_deps.clone(),
            };
            cx.emit(event);
            return;
        }
        if self.starting || self.task.is_some() {
            return;
        }
        let draft = Draft {
            id: self.id_input.read(cx).text().to_string(),
            title: self.title_input.read(cx).text().to_string(),
            summary: self.summary_input.read(cx).text().to_string(),
            links: self.links_input.read(cx).text().to_string(),
            files: self.files.clone(),
            run,
            prs: self.prs.iter().map(|pr| pr.pr.clone()).collect(),
            depends_on: self.picked_deps.clone(),
        };
        self.starting = true;
        self.error = None;
        cx.emit(StartTask(draft));
        cx.notify();
    }
}

impl EventEmitter<StartTask> for TaskView {}
impl EventEmitter<FindPr> for TaskView {}
impl EventEmitter<PickedPrs> for TaskView {}
impl EventEmitter<EditTask> for TaskView {}
impl EventEmitter<OpenLead> for TaskView {}
impl EventEmitter<RunTask> for TaskView {}
impl EventEmitter<AcceptTask> for TaskView {}
impl EventEmitter<DiscardTask> for TaskView {}
impl EventEmitter<StartAgents> for TaskView {}
impl EventEmitter<DiscardPlan> for TaskView {}
impl EventEmitter<FocusAgent> for TaskView {}
impl EventEmitter<AnswerClaude> for TaskView {}
impl EventEmitter<OpenInWorktree> for TaskView {}
impl EventEmitter<OpenPr> for TaskView {}
impl EventEmitter<SplitPr> for TaskView {}
impl EventEmitter<OpenTaskDiff> for TaskView {}
impl EventEmitter<OpenTaskReview> for TaskView {}
impl EventEmitter<WalkMeThrough> for TaskView {}
impl EventEmitter<StopWalkthrough> for TaskView {}
impl EventEmitter<OpenWalkthrough> for TaskView {}
impl EventEmitter<OpenInTab> for TaskView {}
impl EventEmitter<StartFinish> for TaskView {}
impl EventEmitter<FinishTask> for TaskView {}
impl EventEmitter<StartFinishChain> for TaskView {}
impl EventEmitter<DeleteTask> for TaskView {}
impl EventEmitter<ArchiveTask> for TaskView {}
impl EventEmitter<UnarchiveTask> for TaskView {}
impl EventEmitter<PauseTask> for TaskView {}
impl EventEmitter<RunChain> for TaskView {}
impl EventEmitter<StopChain> for TaskView {}
impl EventEmitter<JoinChain> for TaskView {}
impl EventEmitter<ShowTask> for TaskView {}
impl EventEmitter<ResumeTask> for TaskView {}
impl EventEmitter<OpenChain> for TaskView {}
impl EventEmitter<RunPrAction> for TaskView {}
impl EventEmitter<RunFix> for TaskView {}

impl Focusable for TaskView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl TaskView {
    /// A labelled field around `input`.
    fn field(
        &self,
        name: &'static str,
        label: &'static str,
        input: &Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_text(label, &theme))
            .child(
                div()
                    .debug_selector(move || name.into())
                    // Columns down to the input, so it's stretched to the box width.
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.background))
                    .cursor_text()
                    .child(input.clone()),
            )
            .into_any_element()
    }

    fn render_form(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let files = self.files.iter().enumerate().map(|(ix, path)| {
            let remove = format!("task-file-remove-{ix}");
            div()
                .id(("task-file", ix))
                .flex()
                .items_center()
                .gap_1()
                .tooltip(Tooltip::text(path.display().to_string()))
                .child(icon(Icon::File).text_color(rgb(theme.text_muted)))
                .child(div().flex_1().min_w_0().truncate().child(folder_name(path)))
                .child(
                    icon_button(
                        SharedString::from(remove.clone()),
                        Icon::Close,
                        theme.text_muted,
                        &theme,
                    )
                    .debug_selector(move || remove.clone())
                    .tooltip(Tooltip::text("Remove from the task"))
                    .on_click(cx.listener(move |this, _, _, cx| this.remove_file(ix, cx))),
                )
        });
        let drop_zone = div()
            .id("task-files")
            .debug_selector(|| "task-files".into())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_dashed()
            .border_color(rgb(theme.border))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(rgb(theme.accent)))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| {
                this.add_files(paths.paths().to_vec(), cx)
            }))
            .children(files)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.text_muted))
                    .child("Drop files here, or")
                    .child(
                        div()
                            .id("task-add-files")
                            .debug_selector(|| "task-add-files".into())
                            .text_color(rgb(theme.accent))
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(
                                cx.listener(|this, _, window, cx| this.pick_files(window, cx)),
                            )
                            .child("add files…"),
                    ),
            );
        let label = match (self.editing, self.starting) {
            (true, _) => "Save",
            (false, true) => "Creating…",
            (false, false) => "Create",
        };
        let start = div()
            .id("task-create")
            .debug_selector(|| "task-create".into())
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .when(!self.starting, |this| {
                this.bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(|this, _, _, cx| this.start(false, cx)))
            })
            .when(self.starting, |this| {
                this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
            })
            .child(
                icon(if self.editing { Icon::Check } else { Icon::Bot })
                    .text_color(rgb(theme.text)),
            )
            .child(label)
            .tooltip(Tooltip::text(if self.editing {
                "Keep the changes"
            } else {
                "Make the task, to do: its Start then starts its lead, a Claude that works out \
                which repos and what changes it needs"
            }));
        // Not while editing: the task is made already.
        let run = (!self.editing).then(|| {
            div()
                .id("task-create-run")
                .debug_selector(|| "task-create-run".into())
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_sm()
                .when(!self.starting, |this| {
                    this.bg(rgb(theme.button))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.button_hover)))
                        .on_click(cx.listener(|this, _, _, cx| this.start(true, cx)))
                })
                .when(self.starting, |this| {
                    this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
                })
                .child(icon(Icon::Run).text_color(rgb(theme.text)))
                .child("Create and run")
                .tooltip(Tooltip::text(RUN_TOOLTIP))
        });
        let cancel = self.editing.then(|| {
            div()
                .id("task-edit-cancel")
                .debug_selector(|| "task-edit-cancel".into())
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.border)))
                .on_click(cx.listener(|this, _, _, cx| this.stop_editing(cx)))
                .child("Cancel")
        });
        let heading = match (&self.task, self.editing) {
            (Some(task), true) => format!("Edit task {}", task.id),
            _ => "New task".to_string(),
        };
        // Opens the pull request picker; not while editing a made task.
        let pr_button = (!self.editing && self.pr_search.is_none()).then(|| {
            div()
                .id("task-from-pr")
                .debug_selector(|| "task-from-pr".into())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(
                    "Continue open pull requests in this task: their branches are checked out \
                    for its lead's agents",
                ))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(FindPr)))
                .child(icon(Icon::GitPullRequest).text_color(rgb(theme.text_muted)))
                .child("PR")
        });
        // The PRs the task continues.
        let pr_rows: Vec<AnyElement> = if self.editing {
            Vec::new()
        } else {
            let prs: Vec<TaskPr> = self.prs.iter().map(|pr| pr.pr.clone()).collect();
            let stacks = task::pr_stacks(&prs);
            let stacks = (stacks.iter().enumerate()).map(|(ix, stack)| {
                let order: Vec<(u64, &str)> = (stack.iter())
                    .map(|pr| {
                        let row = self.prs.iter().find(|row| row.pr == **pr);
                        (pr.number, row.map_or("", |row| row.title.as_str()))
                    })
                    .collect();
                render_stack_order(format!("task-form-stack-{ix}"), &order, &theme)
            });
            let stacks: Vec<AnyElement> = stacks.collect();
            (self.prs.iter().enumerate())
                .map(|(ix, pr)| self.render_form_pr(ix, pr, cx))
                .chain(stacks)
                .collect()
        };
        let summary_label = if self.prs.is_empty() || self.editing {
            "Summary"
        } else {
            "What needs to be done?"
        };
        // Reopens the Jira search once closed; not while editing a made task.
        let jira_button = (!self.editing && self.jira.is_none()).then(|| {
            div()
                .id("task-jira")
                .debug_selector(|| "task-jira".into())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text("Fill in from a Jira ticket"))
                .on_click(cx.listener(|this, _, window, cx| this.open_jira(window, cx)))
                .child(icon(Icon::Ticket).text_color(rgb(theme.text_muted)))
                .child("Jira")
        });
        // While PRs are picked, only the picker: the form is for after.
        let fields = self.pr_search.is_none().then(|| {
            div()
                .flex()
                .flex_col()
                .gap_3()
                .children(pr_rows)
                .child(self.field("task-title-input", "Title", &self.title_input, cx))
                .child(self.field("task-summary", summary_label, &self.summary_input, cx))
                .child(self.field("task-links", "Links", &self.links_input, cx))
                .child(self.render_deps_field(cx))
                // A task's folder and id are made with it.
                .when(!self.editing, |this| {
                    this.child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(label_text("Files (copied into the task)", &theme))
                            .child(drop_zone),
                    )
                    .child(self.field("task-id", "Id", &self.id_input, cx))
                })
                .children(self.error.clone().map(|error| {
                    div()
                        .debug_selector(|| "task-error".into())
                        .text_color(rgb(theme.error))
                        .child(error)
                }))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .children(cancel)
                        .children(run)
                        .child(start),
                )
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(theme.text_bright))
                            .child(heading),
                    )
                    .children(pr_button)
                    .children(jira_button),
            )
            .children(self.jira.clone())
            .children(self.pr_search.clone())
            .children(fields)
            .into_any_element()
    }

    fn render_task(&self, task: &Task, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let button = |id: String, which: Icon, label: &'static str, tooltip: &'static str| {
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id)
                .flex()
                .items_center()
                .gap_1p5()
                .px_2()
                .py_1()
                .rounded_sm()
                .bg(rgb(theme.button))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.button_hover)))
                .child(icon(which).text_color(rgb(theme.text)))
                .child(label)
                .tooltip(Tooltip::text(tooltip))
        };
        // Its lead once started, then what it can do, but for the rare ones of its "⋮" menu.
        let lead = (task.stage == Stage::Started && !task.archived).then(|| {
            let id = task.id.clone();
            button(
                "task-lead".into(),
                Icon::Bot,
                "Lead",
                "Focus the task's lead Claude, starting one if none is open",
            )
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenLead(id.clone()))))
            .into_any_element()
        });
        let offered = TaskAction::of(task, self.state, self.links.chain_finishes).into_iter();
        let buttons = offered.filter(|action| !action.in_menu()).map(|action| {
            let selector = match action {
                TaskAction::Start => "task-start-lead".to_string(),
                TaskAction::Unarchive => "task-unarchive-button".to_string(),
                _ => format!("task-{}", action.name()),
            };
            let id = task.id.clone();
            button(selector, action.icon(), action.label(), action.tooltip())
                .on_click(
                    cx.listener(move |this, _, window, cx| this.do_action(&id, action, window, cx)),
                )
                .into_any_element()
        });
        let actions: Vec<AnyElement> = lead.into_iter().chain(buttons).collect();
        let tab_id = task.id.clone();
        let open_in_tab = icon_button("task-open-in-tab", Icon::Tab, theme.text_muted, &theme)
            .debug_selector(|| "task-open-in-tab".into())
            .tooltip(Tooltip::text(
                "Open in tab: move the task's panels (overview, lead, agents, diff, review) \
                into a tab of its own; its new panels open there",
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenInTab(tab_id.clone()))));
        let section = |label: &'static str, items: Vec<AnyElement>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(label_text(label, &theme))
                .children(items)
        };
        // Only for a task in a chain: it depends on tasks, or tasks depend on it.
        let in_chain = !self.links.depends_on.is_empty() || !self.links.dependents.is_empty();
        let chain_id = task.id.clone();
        let view_chain = in_chain.then(|| {
            icon_button("task-view-chain", Icon::Link, theme.text_muted, &theme)
                .debug_selector(|| "task-view-chain".into())
                .tooltip(Tooltip::text("View the whole tasks chain"))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenChain(chain_id.clone()))))
        });
        let links: Vec<AnyElement> = task
            .links
            .iter()
            .map(|link| div().truncate().child(link.clone()).into_any_element())
            .collect();
        let lead_id = task.id.clone();
        let lead_dir = self.folder.clone().unwrap_or_default();
        let lead_live = render_live(
            &self.lead_live,
            lead_dir.clone(),
            self.answer_inputs.get(&lead_dir).cloned(),
            |what| format!("task-lead-{what}"),
            move |_, cx| cx.emit(OpenLead(lead_id.clone())),
            cx,
        );
        // While the lead works: what it's doing, or that it needs you; else what it says was
        // done, once it said.
        let (lead_label, lead_body) = match lead_live {
            Some(live) => ("Lead", Some(live)),
            None if !task.work_summary.is_empty() => (
                "Lead's summary",
                Some(self.render_long_text(
                    TextBlock::LeadSummary,
                    "task-work-summary".into(),
                    "task-work-summary".into(),
                    task.work_summary.clone(),
                    cx,
                )),
            ),
            None => ("Lead", None),
        };
        let lead_open = (task.stage == Stage::Started).then(|| self.render_lead_open(task, cx));
        let folder = self.folder.clone().unwrap_or_default();
        let files: Vec<AnyElement> = task
            .files
            .iter()
            .enumerate()
            .map(|(ix, name)| {
                let path = folder.join(name);
                div()
                    .id(("task-file", ix))
                    .flex()
                    .items_center()
                    .gap_1()
                    .tooltip(Tooltip::text(path.display().to_string()))
                    .child(icon(Icon::File).text_color(rgb(theme.text_muted)))
                    .child(div().flex_1().min_w_0().truncate().child(name.clone()))
                    .into_any_element()
            })
            .collect();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_3()
            // Title, with the panel-wide buttons; under it where the task is; then what to do
            // with it now.
            .child(
                div()
                    .flex()
                    .items_start()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "task-title".into())
                            .flex_1()
                            .min_w_0()
                            .whitespace_normal()
                            .text_color(rgb(theme.text_bright))
                            .child(match task.done {
                                true => format!("{} · {} (done)", task.id, task.title),
                                false => format!("{} · {}", task.id, task.title),
                            }),
                    )
                    .children(self.render_task_prs(task, &theme, cx))
                    .children(view_chain)
                    .child(open_in_tab)
                    .child(self.render_menu(task, cx)),
            )
            .children(self.render_task_stacks(task, &theme, cx))
            .child(
                div()
                    .debug_selector(|| "task-state".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.text_muted))
                    .child(
                        div()
                            .flex_none()
                            .size(rems(0.5))
                            .rounded_full()
                            .bg(rgb(self.state.color(&theme))),
                    )
                    .child(self.state_text())
                    .when(!task.agents.is_empty(), |this| {
                        this.child(match task.agents.len() {
                            1 => "· 1 agent".to_string(),
                            n => format!("· {n} agents"),
                        })
                    }),
            )
            .when(self.chain_picker_open, |this| {
                this.child(self.render_chain_picker(cx))
            })
            .when(!actions.is_empty(), |this| {
                this.child(div().flex().flex_wrap().gap_2().children(actions))
            })
            .children(self.render_finish(task, cx))
            .when(task.done, |this| {
                this.child(
                    div()
                        .text_color(rgb(theme.text_muted))
                        .child("Finished: its agents' worktrees were removed."),
                )
            })
            .child(self.render_long_text(
                TextBlock::Summary,
                "task-summary-text".into(),
                "task-summary".into(),
                task.summary.clone(),
                cx,
            ))
            .when(!links.is_empty(), |this| {
                this.child(section("Links", links))
            })
            .when(!files.is_empty(), |this| {
                this.child(section("Files", files))
            })
            .when(!self.links.depends_on.is_empty(), |this| {
                let rows = self.render_task_links("task-dep", &self.links.depends_on, cx);
                this.child(section("Depends on", rows))
            })
            .when(!self.links.dependents.is_empty(), |this| {
                let rows = self.render_task_links("task-dependent", &self.links.dependents, cx);
                this.child(section("Needed by", rows))
            })
            // The lead's panels on its heading.
            .when(lead_open.is_some() || lead_body.is_some(), |this| {
                let heading = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(label_text(lead_label, &theme))
                    .children(lead_open);
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(heading)
                        .children(lead_body),
                )
            })
            .children(self.render_plan(task, cx))
            .when(!task.agents.is_empty(), |this| {
                let id = task.id.clone();
                let diff = div()
                    .id("task-open-diff")
                    .debug_selector(|| "task-open-diff".into())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTaskDiff(id.clone()))))
                    .child(icon(Icon::Diff).text_color(rgb(theme.text)))
                    .child("Diff")
                    .tooltip(Tooltip::text(
                        "Every agent's changes, a section per worktree",
                    ));
                let id = task.id.clone();
                let review = div()
                    .id("task-open-review")
                    .debug_selector(|| "task-open-review".into())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenTaskReview(id.clone()))))
                    .child(icon(Icon::Review).text_color(rgb(theme.text)))
                    .child("Review")
                    .tooltip(Tooltip::text(
                        "Every agent's review comments, a section per worktree, to send to the \
                        agents or the lead",
                    ));
                let id = task.id.clone();
                let ask_walkthrough = div()
                    .id("task-walk-me-through")
                    .debug_selector(|| "task-walk-me-through".into())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.button));
                // Disabled until an agent changed something: there'd be nothing to walk through.
                let ask_walkthrough = match self.has_changes {
                    Some(true) => ask_walkthrough
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.button_hover)))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(WalkMeThrough(Subject::Task(id.clone())))
                        }))
                        .child(icon(Icon::Route).text_color(rgb(theme.text)))
                        .child("Walk me through")
                        .tooltip(Tooltip::text(
                            "Have Claude Code write a step-by-step walkthrough of the changes: \
                            the flow first, then the code that shapes it, in the order it runs",
                        )),
                    has_changes => ask_walkthrough
                        .text_color(rgb(theme.text_muted))
                        // Changes made since the last check (e.g. by hand) count too.
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if *hovered {
                                this.check_changes(cx);
                            }
                        }))
                        .child(icon(Icon::Route).text_color(rgb(theme.text_muted)))
                        .child("Walk me through")
                        .tooltip(Tooltip::text(if has_changes.is_none() {
                            "Checking the Dev agents' changes…"
                        } else {
                            "Nothing to walk through yet: the Dev agents haven't changed \
                            anything in their worktrees"
                        })),
                };
                let id = task.id.clone();
                let open_walkthrough = div()
                    .id("task-open-walkthrough")
                    .debug_selector(|| "task-open-walkthrough".into())
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(OpenWalkthrough(Subject::Task(id.clone())))
                    }))
                    .child(icon(Icon::Route).text_color(rgb(theme.text)))
                    .child("Walkthrough")
                    .tooltip(Tooltip::text(
                        "The walkthrough of the changes; Re-generate is in its panel",
                    ));
                // One walkthrough button: open it once there's one, else ask for one.
                let walkthrough = if task.walkthrough.is_some() {
                    Some(open_walkthrough.into_any_element())
                } else if self.walkthrough_generating {
                    None
                } else {
                    Some(ask_walkthrough.into_any_element())
                };
                let generating = self.walkthrough_generating.then(|| {
                    generating_walkthrough(&Subject::Task(task.id.clone()), "task", &theme, cx)
                });
                // A finished task's worktrees are gone: nothing to diff or review.
                let refresh = (!task.done && self.pr_statuses.is_some()).then(|| {
                    icon_button("task-pr-refresh", Icon::Refresh, theme.text_muted, &theme)
                        .debug_selector(|| "task-pr-refresh".into())
                        .tooltip(Tooltip::text("Refresh pull request status"))
                        .on_click(cx.listener(|this, _, _, cx| this.look_up_prs(true, cx)))
                });
                let pull_all = (!task.done)
                    .then(|| self.render_pull_all(task, &theme, cx))
                    .flatten();
                let heading = div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(label_text("Dev agents", &theme))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .children(pull_all)
                            .children(refresh),
                    );
                let agents = div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading)
                    // A stack of the task's PRs: carrying lower changes up.
                    .children(
                        (!task.done)
                            .then(|| {
                                let updates = self.stack_updates.as_ref()?;
                                let rows = stack_updates::render_stack_buttons(
                                    updates,
                                    &task.id,
                                    "task-stack-update",
                                    &theme,
                                    cx,
                                );
                                Some(rows)
                            })
                            .flatten()
                            .into_iter()
                            .flatten(),
                    )
                    .children(self.render_agents(task, cx));
                // What the agents changed, to look at; gone with their worktrees once it's
                // finished.
                this.child(agents).when(!task.done, |this| {
                    this.child(section(
                        "Changes",
                        vec![
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(diff)
                                .child(review)
                                .children(walkthrough)
                                .into_any_element(),
                        ],
                    ))
                    .children(generating)
                })
            })
            .children(self.error().map(String::from).map(|error| {
                div()
                    .debug_selector(|| "task-error".into())
                    .text_color(rgb(theme.error))
                    .whitespace_normal()
                    .child(error)
            }))
            .child(
                div()
                    .id("task-folder")
                    .text_size(SMALL_FONT_SIZE)
                    .text_color(rgb(theme.text_muted))
                    .truncate()
                    .tooltip(Tooltip::text(folder.display().to_string()))
                    .child(format!("Folder: {}", home_relative(&folder))),
            )
            .into_any_element()
    }
}

impl TaskView {
    /// Rows of other tasks `links` (id · title, state), each opening its task; `name`-<id> for
    /// tests.
    fn render_task_links(
        &self,
        name: &'static str,
        links: &[TaskLink],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let rows = links.iter().map(|link| {
            let selector = format!("{name}-{}", link.id);
            let id = link.id.clone();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap_1p5()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(format!("Open task {}", link.id)))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowTask(id.clone()))))
                .child(
                    div()
                        .flex_none()
                        .size(rems(0.5))
                        .rounded_full()
                        .bg(rgb(link.state.color(&theme))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(format!("{} · {}", link.id, link.title)),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(theme.text_muted))
                        .child(link.state.label()),
                )
                .into_any_element()
        });
        rows.collect()
    }

    /// The form's "Depends on": the tasks picked as chips (remove), and "Add" with a list of
    /// the others to pick.
    fn render_deps_field(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let title_of = |id: &str| {
            let mut all = self.links.pickable.iter().chain(&self.links.depends_on);
            all.find(|link| link.id == id)
                .map(|link| format!("{id} · {}", link.title))
                .unwrap_or_else(|| id.to_string())
        };
        let chips: Vec<AnyElement> = (self.picked_deps.iter())
            .map(|id| {
                let remove = format!("task-dep-remove-{id}");
                let unpick = id.clone();
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .pl_1p5()
                    .rounded_sm()
                    .bg(rgb(theme.border))
                    .child(icon(Icon::Link).text_color(rgb(theme.text_muted)))
                    .child(div().max_w(rems(14.)).truncate().child(title_of(id)))
                    .child(
                        icon_button(
                            SharedString::from(remove.clone()),
                            Icon::Close,
                            theme.text_muted,
                            &theme,
                        )
                        .debug_selector(move || remove.clone())
                        .tooltip(Tooltip::text("Remove: don't wait on this task"))
                        .on_click(cx.listener(move |this, _, _, cx| this.unpick_dep(&unpick, cx))),
                    )
                    .into_any_element()
            })
            .collect();
        let options: Vec<TaskLink> = (self.links.pickable.iter())
            .filter(|link| !self.picked_deps.contains(&link.id))
            .cloned()
            .collect();
        let add = (!options.is_empty()).then(|| {
            div()
                .id("task-dep-add")
                .debug_selector(|| "task-dep-add".into())
                .flex()
                .items_center()
                .gap_1()
                .px_1p5()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(
                    "Add a task this one builds on: it waits until that one is done, and its \
                    agents start from that task's branches",
                ))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.deps_menu_open = !this.deps_menu_open;
                    cx.notify();
                }))
                .child(icon(Icon::Plus).text_color(rgb(theme.text_muted)))
                .child("Add")
        });
        let menu = (self.deps_menu_open && !options.is_empty()).then(|| {
            let rows: Vec<AnyElement> = (options.iter())
                .map(|link| {
                    let selector = format!("task-dep-option-{}", link.id);
                    let id = link.id.clone();
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_1p5()
                        .py_0p5()
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.hover)))
                        .on_click(cx.listener(move |this, _, _, cx| this.pick_dep(&id, cx)))
                        .child(
                            div()
                                .flex_none()
                                .size(rems(0.5))
                                .rounded_full()
                                .bg(rgb(link.state.color(&theme))),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .child(format!("{} · {}", link.id, link.title)),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.text_muted))
                                .child(link.state.label()),
                        )
                        .into_any_element()
                })
                .collect();
            div()
                .flex()
                .flex_col()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.background))
                .children(rows)
        });
        let empty = (self.picked_deps.is_empty() && add.is_none()).then(|| {
            div()
                .text_color(rgb(theme.text_muted))
                .child("No other tasks to wait on")
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(label_text("Depends on", &theme))
            .child(
                div()
                    .debug_selector(|| "task-deps".into())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .children(chips)
                    .children(add)
                    .children(empty),
            )
            .children(menu)
            .into_any_element()
    }

    /// Finishing's confirm (each agent's worktree with what removing it loses, "also delete the
    /// branches", Finish / Cancel), once "Finish task…" was picked.
    fn render_finish(&self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let muted_button = |id: &'static str, label: &'static str, tooltip: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.border)))
                .child(label)
                .tooltip(Tooltip::text(tooltip))
        };
        let rows = self.finishing.as_ref()?;
        let checking = rows.is_empty() && !task.agents.is_empty();
        let lines = rows.iter().enumerate().map(|(ix, row)| {
            div()
                .debug_selector(move || format!("task-finish-row-{ix}"))
                .whitespace_normal()
                .child(format!(
                    "{} · {}: {}",
                    row.name,
                    row.place,
                    loss_text(&row.loss)
                ))
        });
        let tick = div()
            .id("task-finish-delete-branches")
            .debug_selector(|| "task-finish-delete-branches".into())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.toggle_delete_branches(cx)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(LINE_HEIGHT)
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .when(self.delete_branches, |this| {
                        this.child(icon(Icon::Check).text_color(rgb(theme.text)))
                    }),
            )
            .child("Also delete their branches");
        let finish = div()
            .id("task-finish-confirm")
            .debug_selector(|| "task-finish-confirm".into())
            .px_2()
            .py_1()
            .rounded_sm()
            .when(!checking, |this| {
                this.bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(|this, _, _, cx| this.finish(cx)))
            })
            .when(checking, |this| {
                this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
            })
            .child("Finish task");
        let cancel = muted_button("task-finish-cancel", "Cancel", "Keep the task going").on_click(
            cx.listener(|this, _, _, cx| {
                this.finishing = None;
                cx.notify();
            }),
        );
        let confirm = div()
            .debug_selector(|| "task-finishing".into())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .bg(rgb(theme.header))
            .child(label_text("Finish the task", &theme))
            .child(div().whitespace_normal().child(if task.agents.is_empty() {
                "It has no agents: nothing to remove.".to_string()
            } else if checking {
                "Checking what removing its agents' worktrees would lose…".to_string()
            } else {
                "Its agents' worktrees are removed and their panels closed, as are the lead's \
                and the task diff and review:"
                    .to_string()
            }))
            .children(lines)
            .when(!task.agents.is_empty(), |this| this.child(tick))
            .child(div().flex().gap_2().child(cancel).child(finish));
        Some(confirm.into_any_element())
    }

    /// The header's "⋮": what's done rarely (`TaskAction::in_menu`): Edit, Finish task…,
    /// Archive / Unarchive, Delete task….
    fn render_menu(&self, task: &Task, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let offered = TaskAction::of(task, self.state, self.links.chain_finishes).into_iter();
        // Unarchive is its controls' too.
        let in_menu = |action: &TaskAction| action.in_menu() || *action == TaskAction::Unarchive;
        let items: Vec<_> = (offered.filter(in_menu))
            // Its confirm is already shown.
            .filter(|action| *action != TaskAction::Finish || self.finishing.is_none())
            .map(|action| {
                let waiting = &self.links.unfinished_dependents;
                // Archive is refused while unfinished tasks depend on it: shown off, saying which.
                let (label, enabled) = match action {
                    TaskAction::Archive if !waiting.is_empty() => (
                        format!("Archive (tasks depend on it: {})", waiting.join(", ")),
                        false,
                    ),
                    _ => (action.label().to_string(), true),
                };
                let selector = format!("task-{}", action.name());
                let item = menu_item(SharedString::from(selector), label, "", enabled, &theme)
                    .when(action == TaskAction::Delete, |item| {
                        item.text_color(rgb(theme.error))
                    });
                let id = task.id.clone();
                match enabled {
                    true => item.on_click(cx.listener(move |this, _, window, cx| {
                        this.menu_open = false;
                        cx.notify();
                        this.do_action(&id, action, window, cx)
                    })),
                    false => item,
                }
            })
            .collect();
        let button = icon_button("task-menu", Icon::MoreVertical, theme.text_muted, &theme)
            .debug_selector(|| "task-menu".into())
            .when(self.menu_open, |this| this.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(
                "More: edit, finish, archive or delete the task",
            ))
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu_open = !this.menu_open;
                cx.notify();
            }));
        // Under its button, right-aligned; the backdrop that closes it is drawn by `render`.
        let menu = (self.menu_open && !items.is_empty()).then(|| {
            div().absolute().top(relative(1.)).right_0().child(
                deferred(
                    anchored().child(
                        menu_panel("task-menu-items", div().children(items), &theme)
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

    /// The plan the lead proposed: its note, a card per agent (repo, editable name and prompt,
    /// remove), "Start agents" and "Discard". `None` without a plan.
    fn render_plan(&self, task: &Task, cx: &mut Context<Self>) -> Option<AnyElement> {
        let plan = task.plan.as_ref()?;
        let theme = Theme::get(cx);
        let cards = self.plan_rows.iter().enumerate().map(|(ix, row)| {
            let remove = format!("task-plan-remove-{ix}");
            // Named as an agent the task has: it gets this as follow-up work in its worktree.
            let name = row.name.read(cx).text().trim().to_string();
            let continues = task.agents.iter().any(|agent| agent.name == name);
            let boxed = |name: String, input: &Entity<TextInput>| {
                div()
                    .debug_selector(move || name.clone())
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.background))
                    .cursor_text()
                    .child(input.clone())
            };
            div()
                .debug_selector(move || format!("task-plan-agent-{ix}"))
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_sm()
                .bg(rgb(theme.header))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(icon(Icon::Folder).text_color(rgb(theme.text_muted)))
                        .child(div().flex_none().child(row.repo.clone()))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(boxed(format!("task-plan-name-{ix}"), &row.name)),
                        )
                        .when(continues, |row| {
                            row.child(
                                div()
                                    .debug_selector(move || format!("task-plan-continues-{ix}"))
                                    .id(SharedString::from(format!("task-plan-continues-{ix}")))
                                    .flex_none()
                                    .text_color(rgb(theme.text_muted))
                                    .child("continues")
                                    .tooltip(Tooltip::text(
                                        "This agent is already started: it gets this as \
                                        follow-up work in its worktree",
                                    )),
                            )
                        })
                        .child(
                            icon_button(
                                SharedString::from(remove.clone()),
                                Icon::Close,
                                theme.text_muted,
                                &theme,
                            )
                            .debug_selector(move || remove.clone())
                            .tooltip(Tooltip::text("Leave this agent out"))
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.remove_plan_row(ix, cx)),
                            ),
                        ),
                )
                .child(boxed(format!("task-plan-prompt-{ix}"), &row.prompt))
        });
        let can_start = !self.starting && !self.plan_rows.is_empty();
        let label = if self.starting {
            "Starting…"
        } else {
            "Start Dev agents"
        };
        let start = div()
            .id("task-plan-start")
            .debug_selector(|| "task-plan-start".into())
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .when(can_start, |this| {
                this.bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(|this, _, _, cx| this.start_agents(cx)))
            })
            .when(!can_start, |this| {
                this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
            })
            .child(icon(Icon::Bot).text_color(rgb(theme.text)))
            .child(label)
            .tooltip(Tooltip::text(
                "Make a worktree per agent (branch <task id>/<name>) and start Claude in it",
            ));
        let id = task.id.clone();
        let discard = div()
            .id("task-plan-discard")
            .debug_selector(|| "task-plan-discard".into())
            .px_2()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.border)))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(DiscardPlan(id.clone()))))
            .child("Discard")
            .tooltip(Tooltip::text("Drop the plan; ask the lead for another"));
        Some(
            div()
                .debug_selector(|| "task-plan".into())
                .flex()
                .flex_col()
                .gap_2()
                .child(label_text("Plan proposed by the lead", &theme))
                .when(!plan.note.trim().is_empty(), |this| {
                    this.child(div().whitespace_normal().child(plan.note.clone()))
                })
                .children(cards)
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_2()
                        .child(discard)
                        .child(start),
                )
                .into_any_element(),
        )
    }

    /// `text` (debug selector `selector`); a long one is clipped to a few lines with a fade and
    /// an Expand button (`{toggle}-expand`), or shown whole with Collapse (`{toggle}-collapse`).
    fn render_long_text(
        &self,
        block: TextBlock,
        selector: String,
        toggle: String,
        text: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let long = is_long(&text);
        let text = div()
            .debug_selector(move || selector.clone())
            .whitespace_normal()
            .child(text);
        if !long {
            return text.into_any_element();
        }
        if self.is_expanded(block) {
            let collapse = format!("{toggle}-collapse");
            let button = icon_button(
                SharedString::from(collapse.clone()),
                Icon::ChevronUp,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || collapse.clone())
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_expanded(block, cx)))
            .tooltip(Tooltip::text("Collapse"));
            return div()
                .flex()
                .flex_col()
                .child(text)
                .child(div().flex().justify_center().child(button))
                .into_any_element();
        }
        let expand = format!("{toggle}-expand");
        let button = icon_button(
            SharedString::from(expand.clone()),
            Icon::ChevronDown,
            theme.text_muted,
            &theme,
        )
        .bg(rgb(theme.background))
        .debug_selector(move || expand.clone())
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_expanded(block, cx)))
        .tooltip(Tooltip::text("Expand"));
        // Fades the last lines out into the panel's background, under the button.
        let fade = linear_gradient(
            180.,
            linear_color_stop(rgba(theme.background << 8), 0.),
            linear_color_stop(rgb(theme.background), 1.),
        );
        div()
            .relative()
            .max_h(rems(LINE_HEIGHT.0 * COLLAPSED_LINES as f32))
            .overflow_hidden()
            .child(text)
            .child(
                div()
                    .absolute()
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .h(rems(LINE_HEIGHT.0 * 2.))
                    .flex()
                    .items_end()
                    .justify_center()
                    .bg(fade)
                    .child(button),
            )
            .into_any_element()
    }

    /// The task's started agents: name, repo and branch (clicking focuses its Claude), and under
    /// it the summary of its changes once it wrote one.
    fn render_agents(&self, task: &Task, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        task.agents
            .iter()
            .enumerate()
            .map(|(ix, agent)| {
                let worktree = agent.worktree.clone();
                let live = self.agents_live.get(ix).cloned().unwrap_or_default();
                let open = agent.worktree.clone();
                // While it works, what it's doing or that it needs you; else what it says it did.
                let below = render_live(
                    &live,
                    agent.worktree.clone(),
                    self.answer_inputs.get(&agent.worktree).cloned(),
                    move |what| format!("task-agent-{what}-{ix}"),
                    move |_, cx| cx.emit(FocusAgent(open.clone())),
                    cx,
                )
                .or_else(|| {
                    (!agent.work_summary.is_empty()).then(|| {
                        div()
                            .text_color(rgb(theme.text_muted))
                            .child(self.render_long_text(
                                TextBlock::Agent(ix),
                                format!("task-agent-summary-{ix}"),
                                format!("task-agent-summary-{ix}"),
                                agent.work_summary.clone(),
                                cx,
                            ))
                            .into_any_element()
                    })
                })
                .map(|below| div().pl(LINE_HEIGHT).ml_1().child(below));
                let row = div()
                    .id(("task-agent", ix))
                    .debug_selector(move || format!("task-agent-{ix}"))
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.border)))
                    .tooltip(Tooltip::text(agent.worktree.display().to_string()))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(FocusAgent(worktree.clone()))))
                    .child(icon(Icon::Bot).text_color(rgb(theme.text_muted)))
                    .child(div().flex_none().child(format!("{} ·", agent.name)))
                    // "repo · branch" in its worktree's color, as the sidebar shows the worktree.
                    .child(
                        div()
                            .debug_selector(move || format!("task-agent-branch-{ix}"))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(self
                                .agent_colors
                                .get(ix)
                                .copied()
                                .unwrap_or_else(|| theme.worktree_color(&agent.worktree))))
                            .child(repo_branch(&agent.repo, &agent.branch)),
                    )
                    .children(
                        (!task.done)
                            .then(|| self.render_counts(ix, task, agent, &theme, cx))
                            .flatten(),
                    )
                    .children(
                        (!task.done)
                            .then(|| {
                                let counts = self.diff_counts.as_ref()?;
                                let selector = format!("task-agent-behind-{ix}");
                                diff_counts::render_behind(
                                    counts,
                                    &agent.worktree,
                                    &selector,
                                    &theme,
                                    cx,
                                )
                            })
                            .flatten(),
                    )
                    .children(live.status.map(|status| {
                        let dot = format!("task-agent-status-{ix}");
                        crate::workspace::agent_status_dot(
                            SharedString::from(dot.clone()),
                            status,
                            &theme,
                        )
                        .debug_selector(move || dot.clone())
                        .mr_1()
                    }))
                    .children(render_pr(
                        "task-agent",
                        &ix.to_string(),
                        &agent.worktree,
                        self.pr_statuses.as_ref(),
                        &theme,
                        cx,
                    ))
                    // Gone with its worktree once the task is finished.
                    .children((!task.done).then(|| self.render_split(ix, agent, &theme, cx)))
                    .children(render_stack(
                        "task-agent",
                        &ix.to_string(),
                        agent,
                        self.pr_statuses.as_ref(),
                        &theme,
                        cx,
                    ))
                    .children(self.render_chain(ix, agent, &theme, cx));
                // What the lead sent it last (`message_agent`), on one line; all of it on hover.
                let asked = (!agent.last_message.is_empty()).then(|| {
                    let first = agent.last_message.lines().next().unwrap_or_default();
                    div()
                        .id(("task-agent-message", ix))
                        .debug_selector(move || format!("task-agent-message-{ix}"))
                        .flex()
                        .items_center()
                        .gap_1()
                        .pl(LINE_HEIGHT)
                        .ml_1()
                        .text_color(rgb(theme.text_muted))
                        .child(icon(Icon::Send).text_color(rgb(theme.text_muted)))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .child(format!("Lead asked: {first}")),
                        )
                        .tooltip(Tooltip::text(format!(
                            "The lead sent it this as follow-up work:\n{}",
                            agent.last_message
                        )))
                });
                // Gone with its worktree once the task is finished.
                let open_row = (!task.done).then(|| {
                    let buttons = AGENT_OPENS.map(|kind| {
                        let worktree = agent.worktree.clone();
                        let selector = format!("task-agent-{ix}-open-{}", kind.id());
                        match kind {
                            // Its own Claude, not a second one.
                            PanelType::Claude => open_button(
                                selector,
                                kind,
                                "Focus the agent's Claude Code, reopening it if it's closed".into(),
                                move |cx| cx.emit(FocusAgent(worktree.clone())),
                                &theme,
                                cx,
                            ),
                            _ => open_button(
                                selector,
                                kind,
                                kind.tooltip(),
                                move |cx| cx.emit(OpenInWorktree(worktree.clone(), kind)),
                                &theme,
                                cx,
                            ),
                        }
                    });
                    let action = self.pr_actions.as_ref().and_then(|actions| {
                        let dep = self.stacked_on(ix).map(|dep| {
                            let status = (self.pr_statuses.as_ref())
                                .map(|statuses| pr_status::chain_status(statuses.read(cx), dep))
                                .unwrap_or(PrStatus::Unknown);
                            (status, agent.chain_linked)
                        });
                        render_pr_action(
                            "task-agent",
                            &ix.to_string(),
                            agent,
                            dep.as_ref().map(|(status, linked)| (status, *linked)),
                            self.pr_statuses.as_ref(),
                            actions,
                            &theme,
                            cx,
                        )
                    });
                    div()
                        .debug_selector(move || format!("task-agent-{ix}-open"))
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_0p5()
                        .pl(LINE_HEIGHT)
                        .ml_1()
                        .children(buttons)
                        .children(action.map(|action| div().ml_1().child(action)))
                });
                let failure = (!task.done)
                    .then(|| {
                        render_pr_failure(
                            "task-agent",
                            &ix.to_string(),
                            &agent.worktree,
                            self.pr_actions.as_ref()?,
                            &theme,
                            cx,
                        )
                    })
                    .flatten()
                    .map(|failure| div().pl(LINE_HEIGHT).ml_1().child(failure));
                // The dependency's branch it's stacked on moved, or its PR merged: the PR panel
                // has what to do about it.
                let base = (!task.done)
                    .then(|| {
                        let dep = self.stacked_on(ix)?;
                        let merged = (self.pr_statuses.as_ref())
                            .map(|statuses| pr_status::chain_status(statuses.read(cx), dep))
                            .is_some_and(|status| chain_view::merged(&status).is_some());
                        let worktree = agent.worktree.clone();
                        let warning = chain_view::base_warning(
                            format!("task-agent-base-{ix}"),
                            &dep.task,
                            self.moved.contains(&agent.worktree),
                            // A linked stack's GitHub retargets and rebases itself.
                            merged && !agent.chain_linked,
                            "PR panel",
                            &theme,
                        )?;
                        Some(warning.pl(LINE_HEIGHT).ml_1().cursor_pointer().on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(OpenPr::of(worktree.clone()))),
                        ))
                    })
                    .flatten();
                // Its stack is behind its base, or merging it up the stack.
                let update = (!task.done)
                    .then(|| {
                        stack_updates::render(
                            self.stack_updates.as_ref()?,
                            &agent.worktree,
                            &format!("task-agent-update-{ix}"),
                            false,
                            &theme,
                            cx,
                        )
                    })
                    .flatten()
                    .map(|update| div().pl(LINE_HEIGHT).ml_1().child(update));
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(row)
                    .children(base)
                    .children(update)
                    .children(failure)
                    .children(open_row)
                    .children(asked)
                    .children(below)
                    .into_any_element()
            })
            .collect()
    }
}

impl TaskView {
    /// A lead's or agent's icon button opening (or focusing) a panel of `kind`, selected as
    /// `selector`; `open` emits what opens it.
    /// The lead's row of icons: its Claude, and the task's diff, review and walkthrough while
    /// its agents' worktrees are there.
    fn render_lead_open(&self, task: &Task, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = task.id.clone();
        let mut buttons = vec![open_button(
            "task-lead-open-claude".into(),
            PanelType::Claude,
            "Focus the task's lead Claude, starting one if none is open".into(),
            move |cx| cx.emit(OpenLead(id.clone())),
            &theme,
            cx,
        )];
        if !task.done && !task.agents.is_empty() {
            let id = task.id.clone();
            buttons.push(open_button(
                "task-lead-open-task-diff".into(),
                PanelType::TaskDiff,
                "Task diff: every agent's changes".into(),
                move |cx| cx.emit(OpenTaskDiff(id.clone())),
                &theme,
                cx,
            ));
            let id = task.id.clone();
            buttons.push(open_button(
                "task-lead-open-task-review".into(),
                PanelType::TaskReview,
                "Task review: every agent's review comments".into(),
                move |cx| cx.emit(OpenTaskReview(id.clone())),
                &theme,
                cx,
            ));
            if task.walkthrough.is_some() {
                let id = task.id.clone();
                buttons.push(open_button(
                    "task-lead-open-walkthrough".into(),
                    PanelType::Walkthrough,
                    PanelType::Walkthrough.tooltip(),
                    move |cx| cx.emit(OpenWalkthrough(Subject::Task(id.clone()))),
                    &theme,
                    cx,
                ));
            }
        }
        div()
            .debug_selector(|| "task-lead-open".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_0p5()
            .children(buttons)
            .into_any_element()
    }

    /// The badges of the PRs the task continues, each opening it on GitHub; colored by its
    /// state once looked up.
    fn render_task_prs(
        &self,
        task: &Task,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut badges = Vec::new();
        for (ix, pr) in task.prs.iter().enumerate() {
            let status = match (&self.pr_statuses, pr_status::pr_worktree(task, pr)) {
                (Some(statuses), Some(worktree)) => statuses.read(cx).get(worktree),
                _ => PrStatus::Unknown,
            };
            let url = pr.url.clone();
            let badge = pr_status::task_badge(("task-pr", ix), pr, status, theme)
                .debug_selector(move || format!("task-pr-{ix}"))
                .tooltip(Tooltip::text(pr_status::task_tooltip(pr)))
                .on_click(move |_, _, cx| cx.open_url(&url));
            badges.push(badge.into_any_element());
        }
        badges
    }

    /// The order of each stack of PRs the task continues, with their titles once looked up.
    fn render_task_stacks(&self, task: &Task, theme: &Theme, cx: &gpui::App) -> Vec<AnyElement> {
        let title = |pr: &TaskPr| {
            let status = match (&self.pr_statuses, pr_status::pr_worktree(task, pr)) {
                (Some(statuses), Some(worktree)) => statuses.read(cx).get(worktree),
                _ => PrStatus::Unknown,
            };
            match status {
                PrStatus::Pr(found) if found.number == pr.number => found.title,
                _ => String::new(),
            }
        };
        let stacks = task::pr_stacks(&task.prs);
        (stacks.iter().enumerate())
            .map(|(ix, stack)| {
                let titles: Vec<(u64, String)> =
                    stack.iter().map(|pr| (pr.number, title(pr))).collect();
                let order: Vec<(u64, &str)> = (titles.iter())
                    .map(|(number, title)| (*number, title.as_str()))
                    .collect();
                render_stack_order(format!("task-stack-{ix}"), &order, theme)
            })
            .collect()
    }

    /// New task's row of PR `ix`, which the task continues: number, repo, title and branch, a
    /// link to it, a button taking it out; a warning when another task is on its branch.
    fn render_form_pr(&self, ix: usize, pr: &FormPr, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let url = pr.pr.url.clone();
        let warning = pr.taken_by.as_ref().map(|task| {
            div()
                .debug_selector(move || format!("task-form-pr-warning-{ix}"))
                .flex()
                .items_center()
                .gap_1()
                .whitespace_normal()
                .text_color(rgb(theme.warning))
                .child(
                    icon(Icon::Warning)
                        .flex_none()
                        .text_color(rgb(theme.warning)),
                )
                .child(format!(
                    "Task {task} already works on this branch: several agents may end up \
                    working in the same worktree. Don't use task {task}'s Re-split anymore: its \
                    PRs are continued here, and re-splitting would rebuild them."
                ))
        });
        div()
            .debug_selector(move || format!("task-form-pr-{ix}"))
            .flex()
            .flex_col()
            .gap_0p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .whitespace_nowrap()
                    .child(
                        div()
                            .id(("task-form-pr-link", ix))
                            .debug_selector(move || format!("task-form-pr-link-{ix}"))
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(rgb(theme.pr_open))
                            .hover(|style| style.bg(rgb(theme.border)))
                            .tooltip(Tooltip::text(format!(
                                "Open PR #{} on GitHub",
                                pr.pr.number
                            )))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                            .child(icon(Icon::GitPullRequest).text_color(rgb(theme.pr_open)))
                            .child(format!("#{}", pr.pr.number)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(folder_name(&pr.pr.local)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text_bright))
                            .child(pr.title.clone()),
                    )
                    .child(
                        div()
                            .id(("task-form-pr-branch", ix))
                            .flex_none()
                            .max_w(rems(10.))
                            .truncate()
                            .font_family(FONT_FAMILY)
                            .text_color(rgb(theme.text_muted))
                            .tooltip(Tooltip::text(format!(
                                "{} · branch {}",
                                pr.pr.repo, pr.pr.branch
                            )))
                            .child(pr.pr.branch.clone()),
                    )
                    .child(
                        icon_button(
                            ("task-form-pr-remove", ix),
                            Icon::Close,
                            theme.text_muted,
                            &theme,
                        )
                        .debug_selector(move || format!("task-form-pr-remove-{ix}"))
                        .tooltip(Tooltip::text("Don't continue this PR"))
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_pr(ix, cx))),
                    ),
            )
            .children(warning)
            .into_any_element()
    }

    /// "Pull all" on the agents' heading once one of several agents' branches is behind
    /// `origin`'s: each pulled in order (a PR task's stack bottom first), stopping at the first
    /// refused.
    fn render_pull_all(&self, task: &Task, theme: &Theme, cx: &App) -> Option<AnyElement> {
        let counts = self.diff_counts.as_ref()?;
        let read = counts.read(cx);
        let worktrees: Vec<PathBuf> = task.agents.iter().map(|a| a.worktree.clone()).collect();
        let behind = worktrees.iter().any(|w| read.behind(w).is_some());
        if worktrees.len() < 2 || !behind || worktrees.iter().any(|w| read.pulling(w)) {
            return None;
        }
        let counts = counts.clone();
        Some(
            icon_button("task-pull-all", Icon::Pull, theme.warning, theme)
                .debug_selector(|| "task-pull-all".into())
                .tooltip(Tooltip::text(
                    "Pull all: fast-forward each agent's branch to origin's, in order (a stack \
                    bottom first), stopping at the first that can't be",
                ))
                .on_click(move |_, _, cx| {
                    let worktrees = worktrees.clone();
                    counts.update(cx, |counts, cx| counts.pull_all(worktrees, cx))
                })
                .into_any_element(),
        )
    }

    /// Agent `ix`'s PR button (opening the PR panel for `worktree`): with a PR, its number in
    /// its state's color and a button opening it on GitHub; else the muted icon.
    /// The agent's worktree's change counts (`3 files +120 −45`), opening the task diff; none
    /// before they're counted or without changes.
    fn render_counts(
        &self,
        ix: usize,
        task: &Task,
        agent: &crate::task::TaskAgent,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let diff_counts = self.diff_counts.as_ref()?.read(cx);
        let counts = diff_counts.get(&agent.worktree)?;
        let vs_task = diff_counts.vs_task(&agent.worktree).map(str::to_string);
        let selector = format!("task-agent-diff-{ix}");
        let id = task.id.clone();
        let label = diff_counts::label(&counts, theme)?
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(format!(
                "{} — open the task diff",
                diff_counts::tooltip(&counts, vs_task.as_deref())
            )))
            .on_click(cx.listener(move |_, _, _, cx| {
                // Not also the row's click (focusing the agent).
                cx.stop_propagation();
                cx.emit(OpenTaskDiff(id.clone()))
            }));
        Some(label.into_any_element())
    }

    /// Agent `ix`'s stacked PRs button, next to its PR button and highlighted, as that one is,
    /// once it made PRs; opens the split panel.
    fn render_split(
        &self,
        ix: usize,
        agent: &crate::task::TaskAgent,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = format!("task-agent-split-{ix}");
        let tooltip = if agent.stack.is_some() {
            "Stacked PRs: edit the layers and re-split the branch"
        } else {
            "Split into stacked PRs, a layer each: logic, tests, docs & comments, or your own"
        };
        let worktree = agent.worktree.clone();
        icon_button(
            SharedString::from(id.clone()),
            PanelType::Split.label().2,
            pr_status::stack_color(agent.stack.as_ref(), theme),
            theme,
        )
        .debug_selector(move || id.clone())
        .tooltip(Tooltip::text(tooltip))
        .on_click(cx.listener(move |_, _, _, cx| {
            // Not also the row's click (focusing the agent).
            cx.stop_propagation();
            cx.emit(SplitPr(worktree.clone()))
        }))
        .into_any_element()
    }

    /// Agent `ix`'s stacked PRs button for the chain of dependencies' PRs its own are stacked on:
    /// how many of them have a PR, the chain bottom first on hover; opens its PR panel.
    fn render_chain(
        &self,
        ix: usize,
        agent: &crate::task::TaskAgent,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let chain = self.chains.get(ix).filter(|chain| !chain.is_empty())?;
        let statuses = self.pr_statuses.as_ref()?.read(cx);
        let parts: Vec<_> = (chain.iter())
            .map(|pr| {
                (
                    pr_status::chain_part(pr),
                    pr_status::chain_status(statuses, pr),
                )
            })
            .collect();
        let made = (parts.iter())
            .filter(|(part, status)| pr_status::part_number(part, status).is_some())
            .count();
        let selector = format!("task-agent-chain-{ix}");
        let worktree = agent.worktree.clone();
        Some(
            pr_status::stack_button(selector.clone(), made, theme)
                .hoverable_tooltip(pr_status::stack_popover(format!("{selector}-part"), parts))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(OpenPr::of(worktree.clone()))
                }))
                .into_any_element(),
        )
    }
}

/// Under a lead's or agent's row while it's busy (`live`): "Needs you" with a button that
/// `open`s its Claude, what it asks and ways to answer it (sent to its Claude in `dir`, typed
/// in `input`); or the line on what it's doing; `None` otherwise. Selectors are
/// `id("activity")` and so on. Shared by the Task and Chain panels.
pub fn render_live<V: EventEmitter<AnswerClaude>>(
    live: &Live,
    dir: PathBuf,
    input: Option<Entity<TextInput>>,
    id: impl Fn(&str) -> String,
    open: impl Fn(&mut V, &mut Context<V>) + 'static,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    live_element(live, dir, input, id, open, None, cx)
}

/// As `render_live`, its lines wrapped to its width, up to `lines` each, instead of cut to
/// one, and the tool it runs only in its tooltip: for the canvas' task nodes, which mustn't
/// grow wider than the node.
pub fn render_live_wrapped<V: EventEmitter<AnswerClaude>>(
    live: &Live,
    dir: PathBuf,
    id: impl Fn(&str) -> String,
    open: impl Fn(&mut V, &mut Context<V>) + 'static,
    lines: usize,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    live_element(live, dir, None, id, open, Some(lines), cx)
}

fn live_element<V: EventEmitter<AnswerClaude>>(
    live: &Live,
    dir: PathBuf,
    input: Option<Entity<TextInput>>,
    id: impl Fn(&str) -> String,
    open: impl Fn(&mut V, &mut Context<V>) + 'static,
    wrap: Option<usize>,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let theme = Theme::get(cx);
    // One line cut short, or wrapped up to `wrap` lines.
    let text = move |line: gpui::Div| match wrap {
        Some(lines) => line.whitespace_normal().line_clamp(lines),
        None => line.truncate(),
    };
    match live.status? {
        Status::NeedsPermission => {
            let (label, button) = (id("needs-you"), id("open"));
            let heading = div()
                .flex()
                .when(wrap.is_none(), |this| this.items_center())
                .gap_1p5()
                .child(
                    div()
                        .debug_selector(move || label)
                        .flex_none()
                        .text_color(rgb(theme.agent_permission))
                        .child("Needs you"),
                )
                .child(
                    icon_button(
                        SharedString::from(button.clone()),
                        Icon::Terminal,
                        theme.agent_permission,
                        &theme,
                    )
                    .debug_selector(move || button.clone())
                    .flex_none()
                    .tooltip(Tooltip::text(
                        "Open its Claude, to answer its question or permission",
                    ))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not also the row's click.
                        cx.stop_propagation();
                        open(this, cx)
                    })),
                )
                // The question itself shows below instead.
                .when(live.questions.is_empty(), |this| {
                    this.children(live.line.clone().map(|line| {
                        let selector = id("activity");
                        text(div())
                            .debug_selector(move || selector)
                            .flex_1()
                            .min_w_0()
                            .text_color(rgb(theme.text_muted))
                            .child(selectable(SharedString::from(id("activity-text")), line))
                    }))
                });
            let answers = if live.startup {
                div().into_any_element()
            } else if live.questions.is_empty() {
                render_permission(dir, &id, &theme, cx)
            } else {
                render_questions(live, dir, input, &id, &theme, cx)
            };
            Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(heading)
                    .child(answers)
                    .into_any_element(),
            )
        }
        Status::Working => {
            let line = live.line.clone()?;
            let (spinner, selector, detail) = (id("spinner"), id("activity"), id("detail"));
            let tooltip = match &live.detail {
                Some(detail) => format!("{line}\nNow: {detail}"),
                None => line.clone(),
            };
            let spinner = icon(Icon::Loader)
                .debug_selector(move || spinner)
                .text_color(rgb(theme.agent_working))
                // Turns while it works, so a quiet line still shows it's busy.
                .with_animation(
                    "spinner",
                    Animation::new(Duration::from_secs(1)).repeat(),
                    |svg, delta| svg.with_transformation(Transformation::rotate(percentage(delta))),
                );
            // What it works on stands out; the tool it runs for it is detail.
            let line = text(div())
                .debug_selector(move || selector)
                .min_w_0()
                .text_color(rgb(if live.detail.is_some() {
                    theme.text
                } else {
                    theme.text_muted
                }))
                .child(selectable(SharedString::from(id("activity-text")), line));
            let detail = live.detail.clone().map(|text| {
                div()
                    .debug_selector(move || detail)
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("· {text}"))
            });
            let row = div()
                .id(SharedString::from(id("live")))
                .flex()
                .gap_1p5()
                .tooltip(Tooltip::text(tooltip))
                .child(spinner);
            Some(
                match wrap {
                    None => row.items_center().child(line).children(detail),
                    // The spinner by its first line.
                    Some(_) => row.items_start().child(line.flex_1()),
                }
                .into_any_element(),
            )
        }
        Status::Done => None,
    }
}

/// The questions of `live`, wrapped; for one with a single choice (`answerable`) a button
/// per option and a box for a free answer, sent to the Claude in `dir`.
fn render_questions<V: EventEmitter<AnswerClaude>>(
    live: &Live,
    dir: PathBuf,
    input: Option<Entity<TextInput>>,
    id: &impl Fn(&str) -> String,
    theme: &Theme,
    cx: &mut Context<V>,
) -> AnyElement {
    let questions = live.questions.iter().enumerate().map(|(ix, question)| {
        let selector = id(&format!("question-{ix}"));
        div()
            .debug_selector(move || selector)
            .whitespace_normal()
            .when(!question.header.is_empty(), |this| {
                this.child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.text_muted))
                        .child(question.header.clone()),
                )
            })
            .child(question.question.clone())
    });
    let answers = answerable(live).zip(input).map(|(question, input)| {
        let options = question.options.len();
        let buttons = question.options.iter().enumerate().map(|(ix, option)| {
            let dir = dir.clone();
            let tooltip = if option.description.is_empty() {
                format!("Answer \"{}\"", option.label)
            } else {
                option.description.clone()
            };
            answer_button(
                id(&format!("option-{ix}")),
                option.label.clone(),
                tooltip,
                theme,
                cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(AnswerClaude(dir.clone(), Answer::Option(ix)))
                }),
            )
        });
        let send = {
            let (dir, input) = (dir.clone(), input.clone());
            move |cx: &mut Context<V>| {
                let text = input.read(cx).text().trim().to_string();
                if !text.is_empty() {
                    cx.emit(AnswerClaude(dir.clone(), Answer::Text { options, text }));
                }
            }
        };
        let send_click = send.clone();
        let (field, send_id) = (id("answer-input"), id("answer-send"));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().flex_wrap().gap_1().children(buttons))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(move || field)
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .p_1()
                            .rounded_sm()
                            .border_1()
                            .border_color(rgb(theme.border))
                            .bg(rgb(theme.background))
                            .cursor_text()
                            .child(input)
                            // The box's enter goes on to here (a single-line box doesn't
                            // use it).
                            .on_key_down(cx.listener(
                                move |_, event: &gpui::KeyDownEvent, _, cx| {
                                    if event.keystroke.key == "enter" {
                                        send(cx);
                                        cx.stop_propagation();
                                    }
                                },
                            )),
                    )
                    .child(
                        icon_button(
                            SharedString::from(send_id.clone()),
                            Icon::Send,
                            theme.text_muted,
                            theme,
                        )
                        .debug_selector(move || send_id.clone())
                        .tooltip(Tooltip::text("Send this answer (Enter)"))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            send_click(cx)
                        })),
                    ),
            )
    });
    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(questions)
        .children(answers)
        .into_any_element()
}

/// Allow / Deny for a permission prompt, sent to the Claude in `dir`.
fn render_permission<V: EventEmitter<AnswerClaude>>(
    dir: PathBuf,
    id: &impl Fn(&str) -> String,
    theme: &Theme,
    cx: &mut Context<V>,
) -> AnyElement {
    let button = |name: &str, label: &'static str, tip: &str, answer: Answer| {
        let dir = dir.clone();
        answer_button(
            id(name),
            label.into(),
            tip.into(),
            theme,
            cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(AnswerClaude(dir.clone(), answer.clone()))
            }),
        )
    };
    div()
        .flex()
        .gap_1()
        .child(button(
            "allow",
            "Allow",
            "Allow it once (its prompt's first choice, \"Yes\")",
            Answer::Allow,
        ))
        .child(button(
            "deny",
            "Deny",
            "Deny it and stop its turn (Esc), to tell it what to do instead",
            Answer::Deny,
        ))
        .into_any_element()
}

/// The button running what can be done in place with `agent`'s PRs (`pr_actions::offered`):
/// Create PR, Create stacked PRs or Link as stack; while it runs, what it's doing. `dep` is the
/// status of the dependency's PR its own are stacked on, and whether that chain is linked.
/// Selected as `<prefix>-<action>-<key>`. Shared by the Task and Chain panels.
#[allow(clippy::too_many_arguments)]
pub fn render_pr_action<V: EventEmitter<RunPrAction>>(
    prefix: &str,
    key: &str,
    agent: &crate::task::TaskAgent,
    dep: Option<(&PrStatus, bool)>,
    statuses: Option<&Entity<PrStatuses>>,
    actions: &Entity<PrActions>,
    theme: &Theme,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    if let Some(running) = actions.read(cx).running(&agent.worktree) {
        let selector = format!("{prefix}-{}-running-{key}", running.id());
        return Some(
            div()
                .debug_selector(move || selector.clone())
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(running.running())
                .into_any_element(),
        );
    }
    let action = pr_actions::offered(agent, statuses?.read(cx), dep)?;
    let selector = format!("{prefix}-{}-{key}", action.id());
    let worktree = agent.worktree.clone();
    Some(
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
            .child(icon(Icon::GitPullRequest).text_color(rgb(theme.text)))
            .child(action.label())
            .tooltip(Tooltip::text(action.tooltip()))
            .on_click(cx.listener(move |_, _, _, cx| {
                // Not also the click of the row it's on.
                cx.stop_propagation();
                cx.emit(RunPrAction(worktree.clone(), action))
            }))
            .into_any_element(),
    )
}

/// Why the last PR action on `worktree` failed, in the error color (all of it on hover), with
/// the command fixing a missing setup step and a dismiss button. Selected as
/// `<prefix>-pr-failure-<key>`. Shared by the Task and Chain panels.
pub fn render_pr_failure<V: EventEmitter<RunFix>>(
    prefix: &str,
    key: &str,
    worktree: &std::path::Path,
    actions: &Entity<PrActions>,
    theme: &Theme,
    cx: &mut Context<V>,
) -> Option<AnyElement> {
    let failure = actions.read(cx).failure(worktree)?.clone();
    let selector = format!("{prefix}-pr-failure-{key}");
    let first = failure.text.lines().next().unwrap_or_default().to_string();
    let fix = failure.fix.clone().map(|fix| {
        let selector = format!("{prefix}-pr-fix-{key}");
        let worktree = worktree.to_path_buf();
        let tooltip = format!("Run {} in a terminal here", fix.command);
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
            .child(icon(Icon::Terminal).text_color(rgb(theme.text)))
            .child(fix.label)
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(RunFix {
                    worktree: worktree.clone(),
                    fix: fix.clone(),
                })
            }))
    });
    let dismiss = {
        let selector = format!("{prefix}-pr-dismiss-{key}");
        let (worktree, actions) = (worktree.to_path_buf(), actions.clone());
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
            actions.update(cx, |actions, cx| actions.dismiss(&worktree, cx))
        })
    };
    Some(
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .child(icon(Icon::Warning).text_color(rgb(theme.error)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.error))
                    .child(first),
            )
            .tooltip(Tooltip::text(failure.text))
            .children(fix)
            .child(dismiss)
            .into_any_element(),
    )
}

/// An agent's PR badge with a button opening it on GitHub, or a PR button without one; both
/// open its PR panel. Selected as `{prefix}-pr-{key}` and `{prefix}-pr-web-{key}`. Shared by
/// the Task and Chain panels.
pub fn render_pr<V: EventEmitter<OpenPr>>(
    prefix: &str,
    key: &str,
    worktree: &std::path::Path,
    statuses: Option<&Entity<PrStatuses>>,
    theme: &Theme,
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let status = match statuses {
        Some(statuses) => statuses.read(cx).get(worktree),
        None => PrStatus::Unknown,
    };
    let id = format!("{prefix}-pr-{key}");
    let open_panel = {
        let worktree = worktree.to_path_buf();
        cx.listener(move |_, _, _, cx| {
            // Not also the row's click (focusing the agent).
            cx.stop_propagation();
            cx.emit(OpenPr::of(worktree.clone()))
        })
    };
    let PrStatus::Pr(pr) = status else {
        let tooltip = match status {
            PrStatus::NoPr => "No pull request yet — create one",
            _ => "Pull request: create it, or edit its description",
        };
        let button = icon_button(
            SharedString::from(id.clone()),
            Icon::GitPullRequest,
            theme.text_muted,
            theme,
        )
        .debug_selector(move || id.clone())
        .tooltip(Tooltip::text(tooltip))
        .on_click(open_panel);
        return vec![button.into_any_element()];
    };
    let badge = pr_status::badge(SharedString::from(id.clone()), &pr, theme)
        .debug_selector(move || id.clone())
        .tooltip(Tooltip::text(pr_status::tooltip(&pr)))
        .on_click(open_panel);
    let web = format!("{prefix}-pr-web-{key}");
    let url = pr.url.clone();
    let open_web = icon_button(
        SharedString::from(web.clone()),
        Icon::ExternalLink,
        theme.text_muted,
        theme,
    )
    .debug_selector(move || web.clone())
    .tooltip(Tooltip::text(format!("Open PR #{} on GitHub", pr.number)))
    .on_click(move |_, _, cx| {
        cx.stop_propagation();
        cx.open_url(&url)
    });
    vec![badge.into_any_element(), open_web.into_any_element()]
}

/// An agent's stacked PR parts' badges, opening its PR panel (where each part is); selected as
/// `{prefix}-part-pr-{key}-{n}`. Shared by the Task and Chain panels.
pub fn render_stack<V: EventEmitter<OpenPr>>(
    prefix: &str,
    key: &str,
    agent: &crate::task::TaskAgent,
    statuses: Option<&Entity<PrStatuses>>,
    theme: &Theme,
    cx: &mut Context<V>,
) -> Vec<AnyElement> {
    let mut out = Vec::new();
    for (n, part) in agent
        .stack
        .iter()
        .flat_map(|stack| stack.built().parts)
        .enumerate()
    {
        let status = match statuses {
            Some(statuses) => statuses.read(cx).get_branch(&agent.worktree, &part.branch),
            None => PrStatus::Unknown,
        };
        let id = format!("{prefix}-part-pr-{key}-{n}");
        let tooltip = pr_status::part_tooltip(&part, &status);
        let Some(badge) =
            pr_status::part_badge(SharedString::from(id.clone()), &part, status, theme)
        else {
            continue;
        };
        let worktree = agent.worktree.clone();
        // That part's PR (its node in canvas mode).
        let branch = part.branch.clone();
        out.push(
            badge
                .debug_selector(move || id.clone())
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.stop_propagation();
                    cx.emit(OpenPr {
                        worktree: worktree.clone(),
                        branch: Some(branch.clone()),
                    })
                }))
                .into_any_element(),
        );
    }
    out
}

/// The question of `live` that can be answered in place: one question, with options, picking
/// one. Others (several questions, several choices) are answered in its Claude.
pub fn answerable(live: &Live) -> Option<&Question> {
    match live.questions.as_slice() {
        [question] if !question.multi_select && !question.options.is_empty() => Some(question),
        _ => None,
    }
}

/// A small text button answering a lead or agent, selected as `selector`.
fn answer_button(
    selector: String,
    label: String,
    tooltip: String,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .px_2()
        .rounded_sm()
        .cursor_pointer()
        .bg(rgb(theme.button))
        .hover(|style| style.bg(rgb(theme.button_hover)))
        .tooltip(Tooltip::text(tooltip))
        .on_click(on_click)
        .child(label)
}

/// "Generating walkthrough…" with a spinner and a Stop button emitting
/// `StopWalkthrough(subject)`; its debug selectors start with `prefix` (e.g.
/// `task-walkthrough-stop`).
pub fn generating_walkthrough<V: EventEmitter<StopWalkthrough>>(
    subject: &Subject,
    prefix: &'static str,
    theme: &Theme,
    cx: &mut Context<V>,
) -> AnyElement {
    let subject = subject.clone();
    div()
        .debug_selector(move || format!("{prefix}-walkthrough-generating"))
        .flex()
        // Stop stays reachable in a narrow panel.
        .flex_wrap()
        .items_center()
        .gap_1p5()
        .text_color(rgb(theme.text_muted))
        .child(crate::icon::spinner(theme.agent_working))
        .child("Generating walkthrough…")
        .child(
            icon_button(
                SharedString::from(format!("{prefix}-walkthrough-stop")),
                Icon::Stop,
                theme.text_muted,
                theme,
            )
            .debug_selector(move || format!("{prefix}-walkthrough-stop"))
            .tooltip(Tooltip::text("Stop generating the walkthrough"))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(StopWalkthrough(subject.clone())))),
        )
        .into_any_element()
}

/// An icon button opening a panel of `kind` (`open`), selected as `selector`: a row of them
/// opens an agent's (or a tracked PR's) worktree's panels.
pub fn open_button<V: 'static>(
    selector: String,
    kind: PanelType,
    tooltip: String,
    open: impl Fn(&mut Context<V>) + 'static,
    theme: &Theme,
    cx: &mut Context<V>,
) -> AnyElement {
    icon_button(
        SharedString::from(selector.clone()),
        kind.label().2,
        theme.text_muted,
        theme,
    )
    .debug_selector(move || selector.clone())
    .tooltip(Tooltip::text(tooltip))
    .on_click(cx.listener(move |_, _, _, cx| {
        // Not also the click of the row it's on (an agent's focuses it).
        cx.stop_propagation();
        open(cx)
    }))
    .into_any_element()
}

/// What removing a worktree loses, for the finish confirms.
pub fn loss_text(loss: &Result<crate::git::WorktreeLoss, String>) -> String {
    let loss = match loss {
        Ok(loss) => loss,
        Err(err) => return err.clone(),
    };
    let mut parts = Vec::new();
    match loss.changes {
        0 => {}
        1 => parts.push("1 uncommitted change".to_string()),
        n => parts.push(format!("{n} uncommitted changes")),
    }
    match loss.unique_commits {
        0 => {}
        1 => parts.push("1 commit on no other branch, if the branch is deleted".to_string()),
        n => parts.push(format!(
            "{n} commits on no other branch, if the branch is deleted"
        )),
    }
    if parts.is_empty() {
        "nothing would be lost".to_string()
    } else {
        format!("loses {}", parts.join(", "))
    }
}

/// A field's or section's name.
fn label_text(label: &'static str, theme: &Theme) -> gpui::Div {
    div()
        .text_size(SMALL_FONT_SIZE)
        .text_color(rgb(theme.text_muted))
        .child(label)
}

impl Render for TaskView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let body = match self.task.clone() {
            Some(task) if !self.editing => self.render_task(&task, cx),
            _ => self.render_form(cx),
        };
        let backdrop = self.menu_open.then(|| {
            click_menu_backdrop(
                None,
                window,
                cx.listener(|this, _, _, cx| {
                    this.menu_open = false;
                    cx.notify();
                }),
            )
        });
        div()
            .debug_selector(|| "task".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div()
                    .id("task-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .child(body),
            )
            .children(backdrop)
    }
}

/// A stack of PRs (number, title), bottom → top: `#12 Logic → #13 Tests → #14 Docs`.
fn render_stack_order(selector: String, order: &[(u64, &str)], theme: &Theme) -> AnyElement {
    div()
        .debug_selector(move || selector)
        .flex()
        .items_start()
        .gap_1()
        .text_xs()
        .child(icon(Icon::Layers).flex_none().text_color(rgb(theme.accent)))
        .child(
            div()
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child("Stack, bottom → top:"),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_color(rgb(theme.text_bright))
                .child(task::stack_order(order)),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use TaskAction::*;

    fn task(stage: Stage) -> Task {
        Task {
            stage,
            ..Task::default()
        }
    }

    #[test]
    fn task_actions_follow_where_the_task_is() {
        let proposed = task(Stage::Proposed);
        let of = |task: &Task, state| TaskAction::of(task, state, false);
        assert_eq!(
            of(&proposed, TaskState::Proposed),
            [Accept, Discard, Edit, Archive]
        );
        let todo = task(Stage::Todo);
        assert_eq!(
            of(&todo, TaskState::Todo),
            [Start, Run, AddToChain, Edit, Archive, Delete]
        );
        assert_eq!(
            of(&todo, TaskState::Blocked),
            [
                Start,
                Run,
                TaskAction::RunChain,
                AddToChain,
                Edit,
                Archive,
                Delete
            ]
        );
        // Proposed, whatever it depends on: accepted or discarded, not added to a chain.
        let waiting = Task {
            depends_on: vec!["a".into()],
            ..proposed.clone()
        };
        assert_eq!(
            of(&waiting, TaskState::Proposed),
            [Accept, Discard, Edit, Archive]
        );
        let chained = Task {
            chained: true,
            ..todo.clone()
        };
        assert_eq!(
            of(&chained, TaskState::Blocked),
            [Start, Run, TaskAction::StopChain, Edit, Archive, Delete]
        );
        // Started: Pause / Resume once it has agents; finished, only put away or deleted.
        let mut started = task(Stage::Started);
        assert_eq!(of(&started, TaskState::Planning), [Finish]);
        started.agents.push(crate::task::TaskAgent::default());
        assert_eq!(of(&started, TaskState::Working), [Pause, Finish]);
        started.paused = true;
        assert_eq!(of(&started, TaskState::Paused), [Resume, Finish]);
        started.paused = false;
        started.done = true;
        assert_eq!(of(&started, TaskState::Finished), [Archive, Delete]);
        assert_eq!(of(&started, TaskState::Archived), [Unarchive, Delete]);
        // Not on a started, finished or archived one either.
        for state in [
            TaskState::Planning,
            TaskState::Finished,
            TaskState::Archived,
        ] {
            assert!(!of(&started, state).contains(&AddToChain));
        }
        let archived = Task {
            archived: true,
            ..todo.clone()
        };
        assert!(!of(&archived, TaskState::Archived).contains(&AddToChain));
        assert!(AddToChain.in_menu() && !AddToChain.on_row());
        // In a chain one of whose tasks can be finished: Finish chain… too, but not archived.
        let chain = |task: &Task, state| TaskAction::of(task, state, true);
        assert_eq!(
            chain(&started, TaskState::Finished),
            [Archive, Delete, FinishChain]
        );
        assert_eq!(chain(&started, TaskState::Archived), [Unarchive, Delete]);
        assert!(FinishChain.in_menu() && !FinishChain.on_row());
    }

    #[test]
    fn a_chain_finishes_with_a_started_task_in_it() {
        use crate::task::chain_finishes;
        use TaskState::*;
        assert!(chain_finishes(&[Finished, Working]));
        assert!(chain_finishes(&[Paused, Blocked]));
        // Nothing started, all finished, or no chain: nothing to finish at once.
        assert!(!chain_finishes(&[Todo, Blocked]));
        assert!(!chain_finishes(&[Finished, Finished, Archived]));
        assert!(!chain_finishes(&[Working]));
    }

    #[test]
    fn menus_hold_the_rare_ones_and_rows_add_archive() {
        let rows: Vec<_> = [Accept, Pause, Edit, Finish, Archive, Unarchive, Delete]
            .into_iter()
            .filter(|action| action.on_row())
            .collect();
        assert_eq!(rows, [Accept, Pause, Archive, Unarchive]);
        assert!(Delete.in_menu() && !Unarchive.in_menu());
    }
}
