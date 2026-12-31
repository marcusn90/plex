use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use alacritty_terminal::tty::Shell;
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    AnyElement, App, AppContext, Context, CursorStyle, Div, DragMoveEvent, ElementId, EmptyView,
    Entity, EventEmitter, FocusHandle, Focusable, Global, MouseButton, MouseDownEvent, Pixels,
    Rems, SharedString, Stateful, Task, Window, actions, anchored, deferred, div, point,
    prelude::*, px, relative, rems, rgb, rgba,
};

use crate::FONT_FAMILY;
use crate::agent_hook;
use crate::chain_view::{self, ChainAgent, ChainBlock, ChainView, OpenChain};
use crate::diff_counts::{DiffCounts, PullDone};
use crate::diff_view::{DiffView, OpenFolder, OpenReview};
use crate::file_view::{self, FileView, OpenInEditor, PickFile, SendLines, ZedError};
use crate::finish_chain_view::{
    CancelFinishChain, ChainTask, ChainWorktree, ConfirmFinishChain, FinishChainView,
};
use crate::git;
use crate::github::{self, PullRequest};
use crate::icon::{Icon, icon, icon_button};
use crate::layout::{
    Axis, Edge, Layout, MAIN_STACK_MIN_PANELS, PanelId, RESIZE_STEP, column_presets, drop_edge,
};
use crate::notes::Notes;
use crate::notes_view::NotesView;
use crate::notifications::{self, Notifications};
use crate::panel::{NewTaskFrom, Panel, PanelType, SendText};
use crate::paths::{folder_name, home_dir, home_relative, shell_word, working_dir};
use crate::pr_actions::{self, Action, PrActions, RunFix, RunPrAction};
use crate::pr_search_view::PrSearch;
use crate::pr_status::{self, PrStatus, PrStatuses, StackFound};
use crate::pr_view::{
    AskAgent, ChainLinked, Created, OpenSplit, PartPrFound, PrFailed, PrFound, PrView, Retargeted,
    RunInTerminal, StackLinked, StackPushed, StackedOn,
};
use crate::review::Review;
use crate::review_view::{ReviewView, ShowComment};
use crate::settings_view::SettingsView;
use crate::split_view::{Split, SplitFailed, SplitView};
use crate::stack::{Stack, StackPart};
use crate::stack_update::{Plan, PlanBranch};
use crate::stack_updates::{StackUpdateEvent, StackUpdates};
use crate::state::{FIRST_TAB, PanelKind, PanelState, TabState, WorkspaceState};
use crate::status::{Level, Messages};
use crate::task;
use crate::task_diff_view::{self, TaskDiffView};
use crate::task_list_view::{DoTask, DoTasks, Filter, ShowTask, TaskListView};
use crate::task_mcp::{self, PlanAgent};
use crate::task_review_view::{self, SendAll, TaskReviewView};
use crate::task_view::{
    AcceptTask, Answer, AnswerClaude, ArchiveTask, DeleteTask, DiscardPlan, DiscardTask, Draft,
    EditTask, FindPr, FinishRow, FinishTask, FocusAgent, FormPr, JoinChain, Live, OpenInTab,
    OpenInWorktree, OpenLead, OpenPr, OpenTaskDiff, OpenTaskReview, OpenWalkthrough, PauseTask,
    PickedPrs, ResumeTask, RunChain, RunTask, SplitPr, StartAgents, StartFinish, StartFinishChain,
    StartTask, StopChain, StopWalkthrough, TaskAction, TaskLink, TaskLinks, TaskState, TaskView,
    UnarchiveTask, WalkMeThrough,
};
use crate::terminal::{Terminal, process_args, process_cwd};
use crate::terminal_view::{OpenFile, OpenTask, TerminalView};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_pr_view::TrackedPrView;
use crate::tracked_prs;
use crate::walkthrough_job;
use crate::walkthrough_view::{self, PageChanged, Subject, WalkthroughView};
use crate::workspaces::{CloseWorkspace, ToggleNotifications};
use uuid::Uuid;

mod canvas_mode;
mod claude_node;
mod config_file;
mod ports;
mod repo;
mod requests;
mod tracked;
mod worktree_menu;

pub use canvas_mode::{
    AgentCard, AgentRow, LeadCard, PlanCard, PrCard, RepoCard, RepoWorktree, TaskCard,
};
pub use claude_node::{ClaudeCard, ClaudeRole, needs_terminal, sendable_command};
pub use config_file::ConfigSource;
use config_file::OwnFile;
pub use ports::{FlowStage, TaskRow, Waiting};
pub use repo::Repo;
use worktree_menu::Removal;

actions!(
    workspace,
    [
        NewTerminal,
        NewClaude,
        NewDiff,
        NewReview,
        NewPullRequest,
        FindFile,
        ToggleCanvasMode,
        NewWorktree,
        AddRepo,
        OpenSettings,
        OpenNotes,
        ClosePanel,
        HidePanel,
        WidenPanel,
        NarrowPanel,
        MainStackLayout,
        SaveAsConfig,
        ReloadConfig,
        NewTask,
        ImportFromJira,
        ContinueFromPr,
        OpenTasks,
        NewTab,
        NextTab,
        PreviousTab
    ]
);

/// Focuses the panel with this 1-based number (⌘1..⌘9), counted in layout order.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = workspace, no_json)]
pub struct FocusPanel(pub usize);

/// Arranges the panels as the n-th (0-based) of `column_presets`, as the layout menu lists them.
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = workspace, no_json)]
pub struct ApplyLayout(pub usize);

const DIVIDER_SIZE: Pixels = px(4.);
pub(crate) const TITLE_HEIGHT: Rems = Rems(2.25);
const CLAUDE_COMMAND: &str = "claude";
// Appended to Claude's system prompt: paths make file mentions clickable (see `link`), which a
// bare file name outside the working directory isn't.
const CLAUDE_PROMPT: &str = "Whenever you mention a file in your replies, write its path relative \
    to the current working directory, with a line number when relevant (e.g. src/app/main.rs:42), \
    never a bare file name: the terminal turns paths into links that open the file.";
// The workspace Claude's instead: it runs in a folder of its own (`Workspace::claude_dir`), and
// the repos are elsewhere.
const WORKSPACE_CLAUDE_PROMPT: &str = "Whenever you mention a file in your replies, write its \
    absolute path, with a line number when relevant (e.g. /path/to/repo/src/main.rs:42), never a \
    bare file name: the terminal turns paths into links that open the file.";
// First message of a task's lead; the task itself is in the `CLAUDE.md` of its folder, as a
// multi-line summary can't go through the shell as one word.
/// Title of the workspace Claude's panel, and its sidebar row.
pub const WORKSPACE_AGENT: &str = "Workspace Agent";

const LEAD_MESSAGE: &str = "Start on the task described in CLAUDE.md.";
// To a task's agent resumed while its task is active: its Claude was stopped mid-work, or not.
const AGENT_RESUMED: &str = "Plex: your session was interrupted (Plex restarted or your panel \
    was closed). If you were in the middle of your work, continue where you left off; if you \
    had finished, just say so briefly.";
// Makes Claude Code load the `CLAUDE.md` files of `--add-dir` folders too (it doesn't by
// default), so the workspace Claude follows each repo's own instructions.
const ADD_DIR_CLAUDE_MD_VAR: &str = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
// How often a terminal checks which program it's running, to notice `claude` typed in it.
const FOREGROUND_POLL: Duration = Duration::from_millis(500);
// Lookups of an agent worktree's task after the first misses it (see `load_worktrees`).
const SUBAGENT_RETRIES: u32 = 5;
const SUBAGENT_RETRY_DELAY: Duration = Duration::from_secs(1);
// How long a Claude started with a prompt may say nothing through its hooks before it counts
// as waiting for the user at startup: Claude Code asks some things (allowing a folder's
// imports, an MCP server, …) before any hook runs.
pub const STARTUP_WAIT: Duration = Duration::from_secs(10);
// How often each repo's own checkout is looked at against origin (its uncommitted changes
// aren't watched), and every how many looks origin is fetched first.
const HEADS_POLL: Duration = Duration::from_secs(30);
const HEADS_FETCH_EVERY: u32 = 4;
// How long news for a task's lead waits for more before it's sent: agents finishing together,
// or a Stop and the summary written right before it, make one note.
const LEAD_NOTE_DELAY: Duration = Duration::from_secs(2);
// Per content kind. Each terminal re-renders its whole screen on output, so many at once
// can freeze the UI.
pub const MAX_PANELS_PER_KIND: usize = 4;
// Terminals and Claude panels together; redraws are paced (≤60/s), so more of them stay usable.
pub const MAX_TERMINALS: usize = 20;
// How long a progress note (`report_progress`) stands for what its lead or agent is doing; after
// that its last tool does.
const NOTE_FRESH: Duration = Duration::from_secs(3 * 60);
// Task panels draw only text (no terminal, no repo watching), and a workspace often has many.
pub const MAX_TASK_PANELS: usize = 20;
// Once the active tab shows this many panels, a newly opened one pops up over them instead of
// splitting the layout further ("Keep as panel" splits it in anyway).
pub const POPUP_AT_PANELS: usize = 3;

/// A terminal panel running Claude Code.
struct Agent {
    // Names its status file: the session Claude was started in, or a new id for a Claude
    // typed in a shell (`claude_typed`).
    launched: Uuid,
    // Session Claude is in now, as its hooks report; saved, so a relaunch resumes it. `None`
    // until the hooks of a typed Claude report it (a relaunch then starts a new one).
    session: Option<Uuid>,
    // Last report its hooks wrote, to notice changes.
    reported: Option<agent_hook::Report>,
    // What the panel shows: the reported status, minus a "done" the user has seen.
    shown: Option<agent_hook::Status>,
    // Its Claude Code subagents by id, as their hooks report: running ones, and finished ones
    // until the agent's next prompt.
    subagents: Vec<(String, agent_hook::SubagentReport)>,
    // When it last started working after being idle, as Plex noticed: older progress notes are
    // from an earlier turn.
    working_since: Option<SystemTime>,
    // Started with a prompt, its hooks said nothing for `STARTUP_WAIT`: Claude Code asks
    // something before its session starts (`Live::startup`).
    startup_stuck: bool,
}

/// An agent `start_agents` made or sent follow-up work: its plan entry, repo root, branch, brief,
/// worktree, whether it's a follow-up, and the dependency's branch it started from.
type MadeAgent = (
    PlanAgent,
    PathBuf,
    String,
    PathBuf,
    PathBuf,
    bool,
    Option<task::AgentBase>,
);

/// Who sends follow-up work to a started agent (`start_agents`), for what its lead is told.
#[derive(Clone, Copy, PartialEq)]
enum Sender {
    // Its lead (`message_agent`).
    Lead,
    // The user, from a panel (e.g. a stacked PR's dependency moved).
    User,
}

/// News about a task's agents waiting to be told to its lead (`queue_lead_note`).
#[derive(Default)]
struct LeadNotes {
    // Agent names with what they did: finished their turn, wrote their summary.
    agents: Vec<(String, bool, bool)>,
    // A send is scheduled (`LEAD_NOTE_DELAY`); until then more news joins this note.
    scheduled: bool,
}

/// Drag payload for moving a panel by its header.
struct PanelDrag {
    panel_id: PanelId,
    title: SharedString,
}

/// A tab of a workspace: panels shown together, in their own split tree.
pub struct Tab {
    pub name: String,
    // `None` while it shows no panels.
    pub layout: Option<Layout>,
    // Its panel that last had focus, focused again when switching back to it.
    focused: Option<PanelId>,
    // Id of the task whose panels it holds (`open_task_in_tab`); that task's new panels go here.
    pub task: Option<String>,
}

impl Tab {
    fn new(name: String, layout: Option<Layout>) -> Self {
        Self {
            name,
            layout,
            focused: None,
            task: None,
        }
    }

    /// Its panels in layout order.
    pub fn panel_ids(&self) -> Vec<PanelId> {
        self.layout
            .as_ref()
            .map(Layout::panel_ids)
            .unwrap_or_default()
    }

    fn contains(&self, id: PanelId) -> bool {
        self.layout
            .as_ref()
            .is_some_and(|layout| layout.contains(id))
    }
}

/// A tab's name being edited in the tab strip.
struct TabRename {
    tab: usize,
    input: Entity<TextInput>,
    // Commits the name when the box loses focus; dropped with it.
    _blur: gpui::Subscription,
}

/// Drag payload for resizing a split by its divider.
struct DividerDrag {
    split_id: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Menu {
    // Column layout presets.
    Layout,
    // "⋮" next to the workspace name: workspace actions.
    Workspace,
    // "⋮" in a panel's header: moving it to another tab.
    Panel(PanelId),
    // Right-click on a tab: renaming or closing it.
    Tab(usize),
}

/// Where agents' hooks write their status in this process, set by `main` (a config
/// workspace's `ws-<id>/agents`); `None` shows no statuses. Without it,
/// `agent_hook::events_dir()`.
pub struct AgentsDir(pub Option<PathBuf>);

impl Global for AgentsDir {}

/// What the sidebar lists for a workspace (`Workspace::sidebar_groups`).
pub struct SidebarGroups {
    /// Panels outside every repo and task (e.g. the workspace Claude), in sidebar order.
    pub loose: Vec<PanelId>,
    /// Every active task and every other one with a panel open, in the order made.
    pub tasks: Vec<TaskGroup>,
    pub repos: Vec<RepoGroup>,
}

/// A task in the sidebar: the panels in its folder (its panel, its lead), then the worktrees
/// its agents work in, also listed under their repos.
pub struct TaskGroup {
    pub id: String,
    pub panels: Vec<PanelId>,
    /// Each with its repo's root, in the order the agents started.
    pub worktrees: Vec<(PathBuf, WorktreeGroup)>,
    /// Its heading's key in the collapsed ones (`Workspace::toggle_collapsed`).
    pub key: String,
    pub collapsed: bool,
}

/// A repo in the sidebar: a group per worktree, its own first, then the others in
/// `git worktree list` order; outside git just the one.
pub struct RepoGroup {
    pub root: PathBuf,
    /// Whether it's in git (has worktrees), so it offers "New worktree…".
    pub in_git: bool,
    pub worktrees: Vec<WorktreeGroup>,
    pub key: String,
    pub collapsed: bool,
}

/// A worktree of a repo (or the repo outside git) and its panels, in sidebar order.
#[derive(Clone)]
pub struct WorktreeGroup {
    /// `None` outside git.
    pub worktree: Option<git::Worktree>,
    /// The repo's own worktree (where its root is), which stays uncolored.
    pub own: bool,
    pub removable: bool,
    /// Where its "Open:" row opens panels.
    pub dir: PathBuf,
    pub panels: Vec<PanelId>,
    /// Its own under a task, so it collapses there apart from under its repo.
    pub key: String,
    pub collapsed: bool,
}

/// A group of repos worked on together: panels arranged in a split tree.
pub struct Workspace {
    // Given by the user when creating it.
    name: String,
    // Stable for its lifetime (saved); names its folder for the workspace Claude.
    id: Uuid,
    // `~/.plex/workspaces`, canonical, holding each workspace's own folder; `None` without a home
    // folder. Tests use a temp one.
    workspaces_dir: Option<PathBuf>,
    // Its tasks, in the order made.
    tasks: Vec<task::Task>,
    // Watches the tasks' folders for plans their leads propose; dropping it stops watching.
    proposal_watch: Option<Task<()>>,
    // Folders whose next Claude opens in the background (a task run in auto mode: its lead and
    // agents): its panel is hidden, not focused, until shown from the sidebar or the task.
    open_hidden: HashSet<PathBuf>,
    // Set while such a panel is being added (`add_panel_with_id`).
    opening_hidden: bool,
    // Its config file; `None` for a workspace of the saved session.
    config: Option<ConfigSource>,
    // Where a config workspace opened in the session window saves itself; in config mode the
    // window saves it.
    own_file: Option<OwnFile>,
    // Folders (usually repos) in the order added; may be empty. New panels start in the first
    // unless the focused panel is in another.
    repos: Vec<Repo>,
    // Where panels start without a repo to start in.
    home: PathBuf,
    panels: Vec<Panel>,
    // At least one; each panel is in at most one tab's layout, and hidden when in none.
    tabs: Vec<Tab>,
    active_tab: usize,
    // Tab whose name is being edited in the tab strip.
    tab_rename: Option<TabRename>,
    // Shared counter for panel and split ids.
    next_id: usize,
    terminal_count: usize,
    // Keys of the sidebar headings collapsed (`SidebarGroups`' `key`s).
    collapsed: BTreeSet<String>,
    // The PRs and stacks the sidebar's PRs section lists (`tracked_prs`).
    tracked_prs: Vec<tracked_prs::Tracked>,
    // The PR picker shown by the PRs section's "Add from GitHub", over the panels.
    pr_picker: Option<Entity<PrSearch>>,
    // Branches (repo root, branch) whose PRs, just made, are tracked once looked up.
    tracking: HashSet<(PathBuf, String)>,
    // Tracked stack rows (`Tracked::id`) the sidebar shows expanded to their parts.
    expanded_tracked: HashSet<String>,
    // The sidebar's "Ask agent…" box under a tracked row (`Tracked::id`), while open.
    asking: Option<(String, Entity<TextInput>)>,
    // Tracked rows (`Tracked::id`) whose branches are being checked out for an agent.
    asking_rows: HashSet<String>,
    // Free answer boxes of the tracked rows' agents asking the user, by their worktree.
    tracked_answers: HashMap<PathBuf, Entity<TextInput>>,
    // Terminal panels running Claude: the session each started (resumed after a relaunch)
    // and what its hooks report.
    agents: HashMap<PanelId, Agent>,
    // Where agents' hooks write their status (`agent_hook`); `None` without a home folder.
    agents_dir: Option<PathBuf>,
    // `MAX_TERMINALS`; tests lower it so they don't start that many shells.
    max_terminals: usize,
    // Program started as Claude Code; tests use a stand-in.
    claude_program: String,
    // GitHub CLI the pull request panels run; tests use a stand-in.
    gh_program: PathBuf,
    // Whether each worktree's branch has a PR; shared by Task panels, the sidebar and PR panels.
    pr_statuses: Entity<PrStatuses>,
    // The Task and Chain panels' PR actions running in place, and their failures.
    pr_actions: Entity<PrActions>,
    // Which stacks of PRs are behind their base, and their "Merge <base> up the stack" runs.
    stack_updates: Entity<StackUpdates>,
    // Its events need a window, which the workspace first has when drawn: subscribed then.
    stack_update_events: Option<gpui::Subscription>,
    diff_counts: Entity<DiffCounts>,
    // Claude Code's sessions, where subagents' tasks for their worktrees are looked up.
    claude_projects: Option<PathBuf>,
    // Problems looking up those tasks already shown in the status bar.
    reported_subagent_problems: HashSet<String>,
    // News for each task's lead (by task id), until the lead is idle to be told; in memory only.
    lead_notes: HashMap<String, LeadNotes>,
    // The progress notes in each task's folder (by task id), as last read.
    progress: HashMap<String, Vec<(task_mcp::Author, task_mcp::Progress)>>,
    // The `status.json` last written into each task's folder, so an unchanged one isn't again.
    status_written: HashMap<PathBuf, String>,
    // Numbers each batch of those writes; the background writes skip a file once a later batch
    // wrote it (`status_files`, by file): batches can finish out of order.
    status_batch: u64,
    status_files: std::sync::Arc<std::sync::Mutex<HashMap<PathBuf, u64>>>,
    // Watches `agents_dir` once there's an agent; dropping it stops watching.
    agent_watch: Option<Task<()>>,
    // Redraws for the status dots' pulse while any is shown.
    pulse: Option<Task<()>>,
    // Terminal that last had focus; diff selections are sent there (e.g. to an agent in it).
    input_target: Option<PanelId>,
    // Panel that last had focus; highlighted in the sidebar, also while the workspace is hidden.
    active_panel: Option<PanelId>,
    // Review comments per repo, shared by that repo's diff and code review panels.
    reviews: HashMap<PathBuf, Entity<Review>>,
    // Branch name box shown by the sidebar's "New worktree…" row, and the root of the repo
    // it adds to.
    new_worktree: Option<(PathBuf, Entity<TextInput>)>,
    // Worktree a popup asks to confirm removing.
    removal: Option<Removal>,
    // Panel and edge under the pointer during a panel drag; drives the drop overlay.
    drop_target: Option<(PanelId, Edge)>,
    // App-wide status bar messages; this workspace's are tagged with it.
    messages: Entity<Messages>,
    // App-wide notifications (the bell); this workspace's are tagged with it.
    notifications: Entity<Notifications>,
    open_menu: Option<Menu>,
    // The layout dropdown opens on hover and stays open while either is hovered.
    layout_button_hovered: bool,
    layout_menu_hovered: bool,
    // Holds focus when no panel can, so workspace shortcuts (cmd-t) still resolve.
    focus_handle: FocusHandle,
    // False for the only workspace, which can't be closed; set by `Workspaces`.
    closable: bool,
    // Whether its menu offers "Save as config…": in the session window, not yet a config.
    can_save_config: bool,
    // Walkthroughs being generated, by whose; in memory only.
    walkthrough_runs: HashMap<Subject, WalkthroughRun>,
    next_walkthrough_run: u64,
    // Tracked rows whose branches are being checked out for their walkthrough, and why the
    // last one couldn't be, by `Tracked::id`.
    walkthrough_checkouts: HashSet<String>,
    tracked_refusals: HashMap<String, String>,
    // PR tasks whose PRs' branches are being checked out (`check_out_prs`).
    checking_out: HashSet<String>,
    // Panel shown in the popup over the active tab (`POPUP_AT_PANELS`); in no tab's layout, so
    // it's saved as hidden. Not saved itself.
    popup: Option<PanelId>,
    // Canvas mode: whether it's on, its canvas and view (`canvas_mode.rs`).
    canvas: canvas_mode::CanvasMode,
}

/// What goes on once a PR task's PR branches are checked out (`check_out_prs`).
#[derive(Clone, Copy)]
enum AfterCheckout {
    // Start its lead (`open_lead`).
    Lead,
    // Run it (`run_task`).
    Run,
}

/// A walkthrough being generated (`claude -p`).
struct WalkthroughRun {
    // Tells a stopped run's end from the one that replaced it.
    number: u64,
    // Dropping it stops Claude.
    _job: walkthrough_job::Job,
    // Whether it proposed a walkthrough yet.
    proposed: bool,
}

impl Workspace {
    /// Workspace in the app's working directory with one shell terminal and its own messages.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let messages = cx.new(|_| Messages::default());
        Self::with_shell(working_dir(), messages, window, cx)
    }

    /// Workspace of the folder `root` with one shell terminal.
    pub fn with_shell(
        root: PathBuf,
        messages: Entity<Messages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut workspace = Self::empty(folder_name(&root), vec![root], messages, cx);
        workspace.add_terminal(window, cx);
        if workspace.panels.is_empty() {
            window.focus(&workspace.focus_handle);
        }
        workspace
    }

    /// Workspace of the folder `root` with Claude Code running in its terminal; what the app
    /// opens with.
    pub fn with_claude(
        root: PathBuf,
        messages: Entity<Messages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut workspace = Self::empty(folder_name(&root), vec![root], messages, cx);
        let root = workspace.root().to_path_buf();
        workspace.new_claude(root, window, cx);
        if workspace.panels.is_empty() {
            window.focus(&workspace.focus_handle);
        }
        workspace
    }

    /// Workspace called `name` without repos or panels, to add them to later.
    pub fn named(
        name: String,
        messages: Entity<Messages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let workspace = Self::empty(name, Vec::new(), messages, cx);
        window.focus(&workspace.focus_handle);
        workspace
    }

    /// Workspace as saved in `state`: its panels (started fresh) in their saved layout.
    pub fn restore(
        state: &WorkspaceState,
        messages: Entity<Messages>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut workspace = Self::from_state(state, messages, cx);
        workspace.restore_panels(state, window, cx);
        workspace
    }

    /// Workspace with what `state` saved besides its panels: name, repos, id, folder. Tests
    /// set it up (Claude program, folders) before `restore_panels`.
    pub fn from_state(
        state: &WorkspaceState,
        messages: Entity<Messages>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut workspace = Self::empty(state.name.clone(), state.repos.clone(), messages, cx);
        if let Some(id) = state.id {
            workspace.id = id;
        }
        workspace.tasks = state.tasks.clone();
        workspace.collapsed = state.collapsed.clone();
        workspace.tracked_prs = state.tracked_prs.clone();
        workspace
    }

    /// Opens the panels saved in `state` (started fresh) in their saved layout, with its review
    /// comments.
    pub fn restore_panels(
        &mut self,
        state: &WorkspaceState,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.terminal_count = state.terminal_count;
        // Before the panels, so diffs and code reviews of these repos show the comments.
        for saved in &state.reviews {
            let review = cx.new(|_| Review::restore(saved.clone()));
            self.add_review_entity(review, cx);
        }
        // Saved panel id -> restored one. Hidden panels first, then the rest in layout order, so
        // the last one opened (and focused) is where new panels went before; other panels
        // missing from the layout are skipped. Hidden ones stay out of the restored layout.
        // Other tabs' panels come before the active tab's, for the same reason.
        let mut ids = HashMap::new();
        let active_tab = state.active_tab.min(state.tabs.len().saturating_sub(1));
        let tab_ids = |ix: usize| {
            let layout = state.tabs.get(ix).and_then(|tab| tab.layout.as_ref());
            layout.map(Layout::panel_ids).unwrap_or_default()
        };
        let mut in_tabs: Vec<PanelId> = (0..state.tabs.len())
            .filter(|ix| *ix != active_tab)
            .flat_map(tab_ids)
            .collect();
        in_tabs.extend(tab_ids(active_tab));
        let hidden = state
            .panels
            .iter()
            .filter(|panel| panel.hidden && !in_tabs.contains(&panel.id))
            .map(|panel| panel.id);
        let saved: Vec<_> = hidden.chain(in_tabs.iter().copied()).collect();
        // Folders Claude comes back in, so a lead restored before its agents can be told which
        // of them are.
        let claude_dirs: Vec<PathBuf> = saved
            .iter()
            .filter_map(|old| state.panels.iter().find(|panel| panel.id == *old))
            .filter_map(|panel| match &panel.kind {
                PanelKind::Claude { dir, .. } => dir.clone(),
                _ => None,
            })
            .collect();
        for old in saved {
            let Some(panel) = state.panels.iter().find(|panel| panel.id == old) else {
                continue;
            };
            if ids.contains_key(&old) {
                continue;
            }
            let new = match &panel.kind {
                PanelKind::Terminal { title, dir } => {
                    let dir = dir.clone().unwrap_or_else(|| self.root().to_path_buf());
                    self.open_terminal(None, Some(title.clone()), dir, window, cx)
                }
                PanelKind::Claude {
                    session,
                    resume,
                    dir,
                } => {
                    // Claude Code keeps sessions per folder, so a resume must start there too.
                    let dir = dir.clone().unwrap_or_else(|| self.root().to_path_buf());
                    let (session, resume) = match session {
                        Some(session) => (*session, *resume),
                        None => (Uuid::new_v4(), false),
                    };
                    // Only the task's own lead or agent there, not another Claude opened in
                    // its folder.
                    let message = (self.task_session(&dir) == Some(Some(session)))
                        .then(|| {
                            let open = |worktree: &Path| claude_dirs.iter().any(|d| d == worktree);
                            self.comeback_message(&dir, resume, true, open)
                        })
                        .flatten();
                    self.open_claude(session, resume, message.as_deref(), dir, window, cx)
                }
                PanelKind::Diff { repo, mode } => {
                    if self.at_limit(&[PanelType::Diff], "diff panels", cx) {
                        None
                    } else {
                        let id = self.open_diff(repo.clone(), window, cx);
                        let diff = self.panel(id).map(|panel| panel.view.clone());
                        if let Some(diff) = diff.and_then(|view| view.downcast::<DiffView>().ok()) {
                            diff.update(cx, |diff, cx| diff.set_mode(mode.clone(), cx));
                        }
                        Some(id)
                    }
                }
                PanelKind::Review { repo } => self.open_review(repo.clone(), window, cx),
                PanelKind::File {
                    path,
                    line,
                    last_line,
                } => {
                    let lines = line.map(|line| line..=last_line.unwrap_or(line).max(line));
                    self.open_file(path.clone(), lines, window, cx)
                }
                PanelKind::Notes => Some(self.open_notes(window, cx)),
                PanelKind::Tasks => self.open_tasks(window, cx),
                PanelKind::Task { task } => self.open_task(task, window, cx),
                PanelKind::TaskDiff { task } => self.open_task_diff(task, window, cx),
                PanelKind::TaskReview { task } => self.open_task_review(task, window, cx),
                PanelKind::Walkthrough { task } => {
                    self.open_walkthrough(&Subject::Task(task.clone()), window, cx)
                }
                PanelKind::Chain { task } => self.open_chain_panel(task, window, cx),
                PanelKind::PullRequest { dir } => self.open_pr(dir.clone(), window, cx),
                PanelKind::TrackedPr { row } => self.open_tracked_view(row, window, cx),
                PanelKind::TrackedWalkthrough { row } => {
                    self.open_walkthrough(&Subject::Tracked(row.clone()), window, cx)
                }
            };
            // Panels that failed to open have already reported why; one that focused an open
            // panel instead (e.g. a second Notes) isn't restored twice.
            if let Some(new) = new
                && !ids.values().any(|id| *id == new)
            {
                ids.insert(old, new);
            }
        }
        let active = state.active_panel.and_then(|old| ids.get(&old).copied());
        // Opening the panels put them all in the one tab there was; now each goes to its own.
        let tabs: Vec<Tab> = state
            .tabs
            .iter()
            .map(|tab| {
                let layout = tab.layout.as_ref().and_then(|layout| {
                    let mut split_id = || self.next_id();
                    layout.remap(&mut ids, &mut split_id)
                });
                let mut restored = Tab::new(tab.name.clone(), layout);
                restored.task = tab.task.clone();
                restored
            })
            .collect();
        if !tabs.is_empty() {
            self.tabs = tabs;
            self.active_tab = active_tab;
        } else {
            self.tabs[0].layout = None;
        }
        self.restore_canvas(state, &ids, window, cx);
        match active {
            Some(id) => self.focus_panel_id(id, window, cx),
            None => self.focus(window),
        }
    }

    /// What `restore` needs to bring this workspace back; `expanded` is set by `Workspaces`.
    pub fn snapshot(&self, cx: &App) -> WorkspaceState {
        let panels = self
            .panels
            .iter()
            .filter_map(|panel| {
                let view = &panel.view;
                let kind = match panel.kind {
                    PanelType::Terminal => PanelKind::Terminal {
                        title: panel.title.to_string(),
                        dir: Some(panel.dir.clone()),
                    },
                    PanelType::Claude => PanelKind::Claude {
                        session: self.agents.get(&panel.id).and_then(|agent| agent.session),
                        resume: false,
                        dir: Some(panel.dir.clone()),
                    },
                    PanelType::Diff => {
                        let diff = view.clone().downcast::<DiffView>().ok()?;
                        let diff = diff.read(cx);
                        PanelKind::Diff {
                            repo: diff.repo().clone(),
                            mode: diff.mode(),
                        }
                    }
                    PanelType::Review => {
                        let review = view.clone().downcast::<ReviewView>().ok()?;
                        PanelKind::Review {
                            repo: review.read(cx).review().read(cx).repo.clone(),
                        }
                    }
                    PanelType::File => {
                        let file = view.clone().downcast::<FileView>().ok()?;
                        let file = file.read(cx);
                        // A preview with no file picked yet has nothing to restore.
                        if file.path().as_os_str().is_empty() {
                            return None;
                        }
                        let target = file.target();
                        PanelKind::File {
                            path: file.path().to_path_buf(),
                            line: target.as_ref().map(|lines| *lines.start()),
                            last_line: target.map(|lines| *lines.end()),
                        }
                    }
                    PanelType::Notes => PanelKind::Notes,
                    PanelType::Tasks => PanelKind::Tasks,
                    PanelType::Task => {
                        let view = view.clone().downcast::<TaskView>().ok()?;
                        // New task's form isn't saved.
                        let task = view.read(cx).task()?.id.clone();
                        PanelKind::Task { task }
                    }
                    PanelType::TaskDiff => {
                        let view = view.clone().downcast::<TaskDiffView>().ok()?;
                        PanelKind::TaskDiff {
                            task: view.read(cx).task().to_string(),
                        }
                    }
                    PanelType::TaskReview => {
                        let view = view.clone().downcast::<TaskReviewView>().ok()?;
                        PanelKind::TaskReview {
                            task: view.read(cx).task().to_string(),
                        }
                    }
                    PanelType::PullRequest => PanelKind::PullRequest {
                        dir: panel.dir.clone(),
                    },
                    PanelType::Walkthrough => {
                        let view = view.clone().downcast::<WalkthroughView>().ok()?;
                        match view.read(cx).subject().clone() {
                            Subject::Task(task) => PanelKind::Walkthrough { task },
                            Subject::Tracked(row) => PanelKind::TrackedWalkthrough { row },
                        }
                    }
                    PanelType::Chain => {
                        let view = view.clone().downcast::<ChainView>().ok()?;
                        PanelKind::Chain {
                            task: view.read(cx).task().to_string(),
                        }
                    }
                    PanelType::TrackedPr => {
                        let view = view.clone().downcast::<TrackedPrView>().ok()?;
                        PanelKind::TrackedPr {
                            row: view.read(cx).row().to_string(),
                        }
                    }
                    // Not saved with the session; a split is sorted again when reopened.
                    // A confirm is asked again rather than restored.
                    PanelType::Settings | PanelType::Split | PanelType::FinishChain => {
                        return None;
                    }
                };
                Some(PanelState {
                    id: panel.id,
                    hidden: self.is_hidden(panel.id),
                    kind,
                })
            })
            .collect();
        let mut reviews: Vec<_> = self
            .reviews
            .values()
            .filter_map(|review| review.read(cx).snapshot())
            .collect();
        // Map order varies; a stable order keeps unchanged state byte-equal, so it isn't rewritten.
        reviews.sort_by(|a, b| a.repo.cmp(&b.repo));
        let (canvas_mode, canvas) = self.canvas_snapshot();
        WorkspaceState {
            name: self.name.clone(),
            repos: self
                .repos
                .iter()
                .map(|repo| repo.root().to_path_buf())
                .collect(),
            root: None,
            expanded: true,
            panels,
            tabs: self
                .tabs
                .iter()
                .map(|tab| TabState {
                    name: tab.name.clone(),
                    layout: tab.layout.clone(),
                    task: tab.task.clone(),
                })
                .collect(),
            active_tab: self.active_tab,
            layout: None,
            active_panel: self.active_panel,
            terminal_count: self.terminal_count,
            reviews,
            id: Some(self.id),
            tasks: self.tasks.clone(),
            collapsed: self.collapsed.clone(),
            tracked_prs: self.tracked_prs.clone(),
            config: None,
            canvas_mode,
            canvas,
        }
    }

    /// Workspace `name` of the folders `roots`, without panels.
    fn empty(
        name: String,
        roots: Vec<PathBuf>,
        messages: Entity<Messages>,
        cx: &mut Context<Self>,
    ) -> Self {
        let agents_dir = match cx.try_global::<AgentsDir>() {
            Some(dir) => dir.0.clone(),
            None => agent_hook::events_dir(),
        };
        // Canonical, so it compares equal to the restored (canonicalized) folders of panels.
        let workspaces_dir = crate::paths::app_data_dir()
            .map(|dir| dir.canonicalize().unwrap_or(dir).join("workspaces"));
        // Its own until `Workspaces` shares the app's (`set_notifications`).
        let notifications = cx.new(|_| Notifications::default());
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        let pr_statuses = cx.new(|_| PrStatuses::new(PathBuf::from(crate::github::GH)));
        // Redraws the sidebar's PR badges; PRs just looked up may make or change a stack, and
        // whether it's behind its base is checked again (a throttled fetch).
        cx.observe(&pr_statuses, |this, _, cx| {
            this.track_looked_up(cx);
            this.refresh_stack_plans(cx);
            this.stack_updates
                .update(cx, |updates, cx| updates.refresh(cx));
            cx.notify()
        })
        .detach();
        let stack_updates = cx.new(|_| StackUpdates::default());
        // Redraws the sidebar's "behind" signs; a lead sees its stacks' in `task_status`.
        cx.observe(&stack_updates, |this, _, cx| {
            this.write_task_status(cx);
            cx.notify()
        })
        .detach();
        let pr_actions = cx.new(|_| PrActions::default());
        cx.subscribe(&pr_actions, |this, _, event: &pr_actions::Finished, cx| {
            this.pr_action_finished(event, cx)
        })
        .detach();
        cx.subscribe(&pr_statuses, |this, _, event: &StackFound, cx| {
            this.stack_found(event, cx)
        })
        .detach();
        let diff_counts = cx.new(|_| DiffCounts::default());
        // Redraws the sidebar's change counts.
        cx.observe(&diff_counts, |_, _, cx| cx.notify()).detach();
        cx.subscribe(&diff_counts, |this, _, event: &PullDone, cx| {
            match &event.0 {
                Ok(text) => this.report(Level::Info, text.clone(), cx),
                Err(err) => this.report(Level::Error, err.clone(), cx),
            }
            // Its branch moved: how a stack's branches stand may have too.
            this.stack_updates
                .update(cx, |updates, cx| updates.refresh_local(cx));
        })
        .detach();
        let mut workspace = Self {
            name,
            id: Uuid::new_v4(),
            workspaces_dir,
            tasks: Vec::new(),
            proposal_watch: None,
            open_hidden: HashSet::new(),
            opening_hidden: false,
            config: None,
            own_file: None,
            repos: Vec::new(),
            home: home_dir().unwrap_or_else(working_dir),
            panels: Vec::new(),
            tabs: vec![Tab::new(FIRST_TAB.to_string(), None)],
            active_tab: 0,
            tab_rename: None,
            next_id: 1,
            terminal_count: 0,
            collapsed: BTreeSet::new(),
            tracked_prs: Vec::new(),
            pr_picker: None,
            tracking: HashSet::new(),
            expanded_tracked: HashSet::new(),
            asking: None,
            asking_rows: HashSet::new(),
            tracked_answers: HashMap::new(),
            agents: HashMap::new(),
            agents_dir,
            max_terminals: MAX_TERMINALS,
            claude_program: default_claude_program(),
            gh_program: PathBuf::from(crate::github::GH),
            pr_statuses,
            pr_actions,
            stack_updates,
            stack_update_events: None,
            diff_counts,
            claude_projects: crate::state::claude_projects_dir(),
            reported_subagent_problems: HashSet::new(),
            lead_notes: HashMap::new(),
            progress: HashMap::new(),
            status_written: HashMap::new(),
            status_batch: 0,
            status_files: Default::default(),
            agent_watch: None,
            pulse: None,
            input_target: None,
            active_panel: None,
            reviews: HashMap::new(),
            new_worktree: None,
            removal: None,
            drop_target: None,
            messages,
            notifications,
            open_menu: None,
            layout_button_hovered: false,
            layout_menu_hovered: false,
            focus_handle: cx.focus_handle(),
            closable: false,
            can_save_config: false,
            walkthrough_runs: HashMap::new(),
            next_walkthrough_run: 0,
            walkthrough_checkouts: HashSet::new(),
            tracked_refusals: HashMap::new(),
            checking_out: HashSet::new(),
            popup: None,
            canvas: Default::default(),
        };
        for root in roots {
            workspace.push_repo(root, cx);
        }
        workspace.watch_heads(cx);
        workspace
    }

    /// Looks at each repo's own checkout against origin every `HEADS_POLL`, fetching every
    /// `HEADS_FETCH_EVERY` looks, so its branch's status on the sidebar's repo heading stays
    /// current. Real time; not in tests, which look with `refresh_heads`.
    fn watch_heads(&self, cx: &mut Context<Self>) {
        if crate::IN_TESTS {
            return;
        }
        cx.spawn(async move |this, cx| {
            let mut looks = 0u32;
            loop {
                smol::Timer::after(HEADS_POLL).await;
                looks += 1;
                let fetch = looks.is_multiple_of(HEADS_FETCH_EVERY);
                if this
                    .update(cx, |this, cx| this.refresh_heads(fetch, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    /// `DiffCounts::refresh_head` of each repo's own checkout, fetching first with `fetch`.
    pub fn refresh_heads(&mut self, fetch: bool, cx: &mut Context<Self>) {
        let heads: Vec<PathBuf> = (self.repos.iter())
            .filter_map(|repo| Some(repo.own_worktree()?.path.clone()))
            .collect();
        self.diff_counts.update(cx, |counts, cx| {
            for head in &heads {
                counts.refresh_head(head, fetch, cx);
            }
        });
    }

    /// The workspace's folders (usually repos), in the order added; may be empty.
    pub fn repos(&self) -> &[Repo] {
        &self.repos
    }

    /// Where panels start that belong to no repo: the first repo's folder, else the home folder.
    pub fn root(&self) -> &Path {
        self.repos.first().map_or(&self.home, |repo| repo.root())
    }

    /// Folder of the workspace Claude, `~/.plex/workspaces/<id>/claude`: made by Plex and holding
    /// only the `CLAUDE.md` it writes, so the repos (passed with `--add-dir`) are all Claude
    /// reaches. `None` without a home folder.
    pub fn claude_dir(&self) -> Option<PathBuf> {
        Some(self.own_dir()?.join("claude"))
    }

    /// `~/.plex/workspaces/<id>`: the workspace's own folder, for its Claude and tasks.
    fn own_dir(&self) -> Option<PathBuf> {
        Some(self.workspaces_dir.as_ref()?.join(self.id.to_string()))
    }

    /// Folder of task `id`, `~/.plex/workspaces/<workspace id>/tasks/<id>`: its files, and its
    /// lead runs there.
    pub fn task_dir(&self, id: &str) -> Option<PathBuf> {
        Some(self.own_dir()?.join("tasks").join(id))
    }

    /// The workspace's tasks, in the order made.
    pub fn tasks(&self) -> &[task::Task] {
        &self.tasks
    }

    /// The dependency's branch the task agent working in `worktree` started from, if any: what
    /// its branch changes are counted and shown since.
    pub fn agent_base(&self, worktree: &Path) -> Option<&task::AgentBase> {
        task::agent_base(&self.tasks, worktree)
    }

    /// Task whose folder is `dir`.
    fn task_in(&self, dir: &Path) -> Option<&task::Task> {
        self.tasks
            .iter()
            .find(|task| self.task_dir(&task.id).as_deref() == Some(dir))
    }

    /// Id of the task a panel in `dir` belongs to: its folder (its panel, lead, diff and
    /// review) or one of its agents' worktrees.
    fn task_owning(&self, dir: &Path) -> Option<&str> {
        let task = self.tasks.iter().find(|task| {
            self.task_dir(&task.id).as_deref() == Some(dir)
                || task
                    .agents
                    .iter()
                    .any(|agent| dir.starts_with(&agent.worktree))
        })?;
        Some(&task.id)
    }

    /// Panels of task `id` (see `task_owning`), in the order opened.
    pub fn task_panels(&self, id: &str) -> Vec<PanelId> {
        self.panels
            .iter()
            .filter(|panel| self.task_owning(&panel.dir) == Some(id))
            .map(|panel| panel.id)
            .collect()
    }

    /// The tab holding task `id`'s panels (`open_task_in_tab`).
    pub fn task_tab(&self, id: &str) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.task.as_deref() == Some(id))
    }

    /// Where a panel in `dir` opens (or shows again): its task's tab when it has one, else the
    /// active tab.
    fn tab_for(&self, dir: &Path) -> usize {
        self.task_owning(dir)
            .and_then(|task| self.task_tab(task))
            .unwrap_or(self.active_tab)
    }

    /// Name of the tab a panel of `kind` in `dir` gets to itself: the Tasks list, Settings and
    /// the workspace agent each open (or show again) in their own tab.
    fn own_tab_name(&self, kind: PanelType, dir: &Path) -> Option<&'static str> {
        match kind {
            PanelType::Tasks => Some("Tasks"),
            PanelType::Settings => Some("Settings"),
            // Its terminal; nothing else opens in its folder.
            _ if self.claude_dir().as_deref() == Some(dir) => Some(WORKSPACE_AGENT),
            _ => None,
        }
    }

    /// `tab_for`, except a panel with an `own_tab_name` gets a new tab (or the active one while
    /// it's empty, renamed).
    fn tab_to_open(&mut self, kind: PanelType, dir: &Path) -> usize {
        let Some(name) = self.own_tab_name(kind, dir) else {
            return self.tab_for(dir);
        };
        let active = &mut self.tabs[self.active_tab];
        if active.layout.is_none() && active.task.is_none() {
            active.name = name.to_string();
            return self.active_tab;
        }
        self.tabs.push(Tab::new(name.to_string(), None));
        self.tabs.len() - 1
    }

    /// Folder for workspaces' own folders instead of `~/.plex/workspaces`; tests use a temp one.
    pub fn set_workspaces_dir(&mut self, dir: PathBuf) {
        self.workspaces_dir = Some(dir);
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// Repo `dir` is in; the innermost, as repos (and their worktrees) may be nested.
    pub fn repo_of(&self, dir: &Path) -> Option<&Repo> {
        self.repos
            .iter()
            .filter_map(|repo| Some((repo, repo.depth_of(dir)?)))
            .max_by_key(|(_, depth)| *depth)
            .map(|(repo, _)| repo)
    }

    /// Worktree `dir` is in, and its repo.
    fn worktree_of(&self, dir: &Path) -> Option<(&Repo, &git::Worktree)> {
        let repo = self.repo_of(dir)?;
        Some((repo, repo.worktree_of(dir)?))
    }

    /// Worktree `dir` is in, unless it's its repo's own; panels there are labelled and grouped
    /// by it.
    pub fn other_worktree(&self, dir: &Path) -> Option<&git::Worktree> {
        let (repo, worktree) = self.worktree_of(dir)?;
        (repo.own_worktree() != Some(worktree)).then_some(worktree)
    }

    /// Repo that has `worktree`.
    fn repo_with(&self, worktree: &git::Worktree) -> Option<&Repo> {
        self.repos
            .iter()
            .find(|repo| repo.worktrees().contains(worktree))
    }

    /// Every repo's worktrees, each with its repo.
    pub fn worktrees(&self) -> impl Iterator<Item = (&Repo, &git::Worktree)> {
        self.repos.iter().flat_map(|repo| {
            repo.worktrees()
                .iter()
                .map(move |worktree| (repo, worktree))
        })
    }

    /// Whether `worktree` can be removed (see `Repo::removable`).
    pub fn removable(&self, worktree: &git::Worktree) -> bool {
        self.repo_with(worktree)
            .is_some_and(|repo| repo.removable(worktree))
    }

    /// The worktree at `path` when it can be removed (`removable`): what the sidebar's and the
    /// canvas' "Remove worktree" offer.
    pub fn removable_at(&self, path: &Path) -> Option<&git::Worktree> {
        (self.worktrees())
            .map(|(_, worktree)| worktree)
            .find(|worktree| worktree.path == path)
            .filter(|worktree| self.removable(worktree))
    }

    /// "repo · branch" of `other_worktree(dir)` (`repo_branch`); its color is `worktree_color`.
    pub fn worktree_label(&self, dir: &Path) -> Option<String> {
        let worktree = self.other_worktree(dir)?;
        let repo = self.repo_with(worktree)?;
        Some(repo_branch(repo.root(), &worktree.short_name()))
    }

    /// Color of `other_worktree(dir)`; `None` for a repo's own worktree, which stays uncolored.
    pub fn worktree_color(&self, dir: &Path, cx: &App) -> Option<u32> {
        let worktree = self.other_worktree(dir)?;
        Some(self.color_of_worktree(&worktree.path, cx))
    }

    /// `worktree_label(dir)` with its color, for views that draw it themselves.
    fn worktree_place(&self, dir: &Path, cx: &App) -> Option<(String, u32)> {
        self.worktree_label(dir).zip(self.worktree_color(dir, cx))
    }

    /// Color of the worktree at `path`, different from the workspace's other worktrees' while
    /// the palette lasts (`Theme::worktree_color_among`).
    pub fn color_of_worktree(&self, path: &Path, cx: &App) -> u32 {
        let others: Vec<PathBuf> = self
            .worktrees()
            .filter(|(repo, worktree)| repo.own_worktree() != Some(*worktree))
            .map(|(_, worktree)| worktree.path.clone())
            .collect();
        Theme::get(cx).worktree_color_among(path, &others)
    }

    /// What a panel's header names after its title: its worktree, else its repo's folder, its
    /// task, "workspace" for the workspace Claude (or its own folder outside all that).
    pub fn place(&self, dir: &Path) -> String {
        if let Some(label) = self.worktree_label(dir) {
            label
        } else if let Some(repo) = self.repo_of(dir) {
            folder_name(repo.root())
        } else if let Some(task) = self.task_in(dir) {
            task.id.clone()
        } else if [self.own_dir(), self.claude_dir()].contains(&Some(dir.to_path_buf())) {
            "workspace".to_string()
        } else {
            folder_name(dir)
        }
    }

    /// Full name of `place(dir)`, for its tooltip.
    fn place_tooltip(&self, dir: &Path) -> String {
        match (self.other_worktree(dir), self.repo_of(dir)) {
            (Some(worktree), _) => worktree.tooltip(),
            (None, Some(repo)) => repo.root().display().to_string(),
            (None, None) => dir.display().to_string(),
        }
    }

    /// Panel header text, `<title> · <place>`, e.g. "Claude · plex · agent-afca433b…".
    pub fn heading(&self, panel: &Panel) -> String {
        format!("{} · {}", panel.title, self.place(&panel.dir))
    }

    /// Folder for new panels: the focused panel's worktree (or repo), else the first repo's (also
    /// next to the workspace Claude: its folder is only for it).
    fn default_dir(&self) -> PathBuf {
        let dir = self
            .active_panel
            .and_then(|id| self.panel(id))
            .map(|panel| panel.dir.as_path());
        if let Some((repo, worktree)) = dir.and_then(|dir| self.worktree_of(dir)) {
            repo.worktree_dir(worktree)
        } else if let Some(repo) = dir.and_then(|dir| self.repo_of(dir)) {
            repo.root().to_path_buf()
        } else {
            self.root().to_path_buf()
        }
    }

    /// Root of the repo new worktrees go to: the focused panel's, else the first; `None` without
    /// repos.
    pub fn default_repo(&self) -> Option<PathBuf> {
        let dir = self.default_dir();
        let repo = self.repo_of(&dir).or(self.repos.first())?;
        Some(repo.root().to_path_buf())
    }

    /// Opens a `kind` panel in the worktree folder `dir` (a sidebar "Open:" icon).
    pub fn open_new_panel(
        &mut self,
        kind: PanelType,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match kind {
            PanelType::Terminal => {
                self.open_terminal(None, None, dir, window, cx);
            }
            PanelType::Claude => self.open_claude_in(dir, window, cx),
            PanelType::Diff => self.add_diff(Some(dir), true, window, cx),
            PanelType::Review => self.add_review(Some(dir), window, cx),
            PanelType::File => self.find_file(dir, window, cx),
            PanelType::Settings => self.open_settings(window, cx),
            PanelType::Notes => {
                self.open_notes(window, cx);
            }
            PanelType::Task => {
                self.new_task(window, cx);
            }
            PanelType::Tasks => {
                self.open_tasks(window, cx);
            }
            PanelType::PullRequest => {
                self.open_pr(dir, window, cx);
            }
            // Of a task, from its panel.
            PanelType::TaskDiff
            | PanelType::TaskReview
            | PanelType::Walkthrough
            | PanelType::Split
            | PanelType::Chain
            | PanelType::TrackedPr
            | PanelType::FinishChain => {}
        }
    }

    /// Panel ids as the sidebar and palette list them: the active tab's in layout order (as
    /// numbered by ⌘<n>), the other tabs' in theirs, then the hidden ones in the order opened.
    pub fn sidebar_order(&self) -> Vec<PanelId> {
        let mut ids = self.tabs[self.active_tab].panel_ids();
        for (ix, tab) in self.tabs.iter().enumerate() {
            if ix != self.active_tab {
                ids.extend(tab.panel_ids());
            }
        }
        let hidden = self.panels.iter().filter(|panel| self.is_hidden(panel.id));
        ids.extend(hidden.map(|panel| panel.id));
        ids
    }

    /// Whether the sidebar heading `key` (a group's `key`) is collapsed.
    pub fn is_collapsed(&self, key: &str) -> bool {
        self.collapsed.contains(key)
    }

    /// Collapses the sidebar heading `key` (a group's `key`), or expands it again; saved.
    pub fn toggle_collapsed(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(key) {
            self.collapsed.insert(key.to_string());
        }
        cx.notify();
    }

    /// Which panels the sidebar lists under which task, repo and worktree, with whether their
    /// headings are collapsed (their panels are still listed).
    pub fn sidebar_groups(&self) -> SidebarGroups {
        let mut repos: Vec<RepoGroup> = self
            .repos
            .iter()
            .map(|repo| {
                let own = repo.own_worktree();
                let group = |worktree: Option<&git::Worktree>, dir: PathBuf| {
                    let key = format!("worktree:{}", dir.display());
                    WorktreeGroup {
                        worktree: worktree.cloned(),
                        own: worktree == own,
                        removable: worktree.is_some_and(|worktree| repo.removable(worktree)),
                        panels: Vec::new(),
                        collapsed: self.is_collapsed(&key),
                        key,
                        dir,
                    }
                };
                let mut worktrees = vec![group(own, repo.root().to_path_buf())];
                let others = repo.worktrees().iter().filter(|w| Some(*w) != own);
                worktrees.extend(others.map(|w| group(Some(w), repo.worktree_dir(w))));
                let key = format!("repo:{}", repo.root().display());
                RepoGroup {
                    root: repo.root().to_path_buf(),
                    in_git: !repo.worktrees().is_empty(),
                    worktrees,
                    collapsed: self.is_collapsed(&key),
                    key,
                }
            })
            .collect();
        let mut loose = Vec::new();
        // Active tasks are always listed, the others only while a panel of theirs is open
        // (shown or hidden); the rest are in the Tasks panel. Archived ones never are.
        let mut tasks: Vec<TaskGroup> = self
            .tasks
            .iter()
            .filter(|task| !task.archived)
            .filter(|task| {
                self.task_active(&task.id)
                    || self
                        .panels
                        .iter()
                        .any(|panel| self.task_in(&panel.dir).is_some_and(|t| t.id == task.id))
            })
            .map(|task| {
                let key = format!("task:{}", task.id);
                TaskGroup {
                    id: task.id.clone(),
                    panels: Vec::new(),
                    worktrees: Vec::new(),
                    collapsed: self.is_collapsed(&key),
                    key,
                }
            })
            .collect();
        for id in self.sidebar_order() {
            let Some(panel) = self.panel(id) else {
                continue;
            };
            // Workspace-wide, listed with the workspace agent wherever they were opened.
            if matches!(panel.kind, PanelType::Settings | PanelType::Notes) {
                loose.push(id);
                continue;
            }
            if let Some(task) = self.task_in(&panel.dir) {
                match tasks.iter_mut().find(|group| group.id == task.id) {
                    Some(group) => group.panels.push(id),
                    None => loose.push(id),
                }
                continue;
            }
            let repo = self.repo_of(&panel.dir).and_then(|repo| {
                let root = repo.root();
                self.repos.iter().position(|r| r.root() == root)
            });
            let Some(r) = repo else {
                loose.push(id);
                continue;
            };
            let groups = &mut repos[r].worktrees;
            let group = match self.other_worktree(&panel.dir) {
                Some(worktree) => groups
                    .iter_mut()
                    .find(|group| group.worktree.as_ref() == Some(worktree)),
                None => groups.first_mut(),
            };
            if let Some(group) = group {
                group.panels.push(id);
            }
        }
        // Its agents' worktrees as listed under their repos (skipping removed ones), with a
        // key of their own there.
        for group in &mut tasks {
            let Some(task) = self.tasks.iter().find(|task| task.id == group.id) else {
                continue;
            };
            for agent in &task.agents {
                let found = repos.iter().find_map(|repo| {
                    let worktree = repo.worktrees.iter().find(|w| {
                        w.worktree
                            .as_ref()
                            .is_some_and(|w| w.path == agent.worktree)
                    })?;
                    Some((repo.root.clone(), worktree.clone()))
                });
                let Some((root, mut worktree)) = found else {
                    continue;
                };
                worktree.key = format!("{}/{}", group.key, worktree.key);
                worktree.collapsed = self.is_collapsed(&worktree.key);
                group.worktrees.push((root, worktree));
            }
        }
        SidebarGroups {
            loose,
            tasks,
            repos,
        }
    }

    /// Reloads the worktrees the sidebar lists.
    pub fn refresh_worktrees(&self, cx: &mut Context<Self>) {
        for repo in &self.repos {
            self.load_worktrees(repo.root().to_path_buf(), cx);
        }
    }

    /// Panels whose folder is inside `dir`.
    fn panels_in(&self, dir: &Path) -> Vec<PanelId> {
        self.panels
            .iter()
            .filter(|panel| panel.dir.starts_with(dir))
            .map(|panel| panel.id)
            .collect()
    }

    /// Focuses the panel that last had focus (else the last added one), or the workspace
    /// itself when it has none shown.
    pub fn focus(&self, window: &mut Window) {
        // In canvas mode: its panel on the canvas, else the canvas.
        if self.canvas_mode() {
            let active = self.active_panel.filter(|id| self.on_canvas(*id));
            match active.and_then(|id| self.panel(id)) {
                Some(panel) => window.focus(&panel.focus_handle),
                None => self.focus_canvas(window),
            }
            return;
        }
        let active = self
            .active_panel
            .filter(|id| self.is_shown(*id))
            .and_then(|id| self.panel(id));
        match active.or(self.last_shown()) {
            Some(panel) => window.focus(&panel.focus_handle),
            None => window.focus(&self.focus_handle),
        }
    }

    pub fn set_closable(&mut self, closable: bool, cx: &mut Context<Self>) {
        self.closable = closable;
        cx.notify();
    }

    /// Whether its menu offers "Save as config…" (set by `Workspaces`; not in config mode).
    pub fn set_can_save_config(&mut self, can: bool, cx: &mut Context<Self>) {
        self.can_save_config = can;
        cx.notify();
    }

    pub fn workspace_menu_open(&self) -> bool {
        self.open_menu == Some(Menu::Workspace)
    }

    /// Adds a status bar message tagged with this workspace.
    pub fn report(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        let source = Some((cx.entity_id(), self.name.clone()));
        self.messages
            .update(cx, |messages, cx| messages.push(level, source, text, cx));
    }

    /// The active tab's layout.
    pub fn layout(&self) -> Option<&Layout> {
        self.tabs[self.active_tab].layout.as_ref()
    }

    fn layout_mut(&mut self) -> &mut Option<Layout> {
        &mut self.tabs[self.active_tab].layout
    }

    /// Number of panels the active tab shows.
    pub fn shown_count(&self) -> usize {
        self.layout().map_or(0, |layout| layout.panel_ids().len())
    }

    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// 0-based index of the shown tab.
    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    /// The tab whose layout has panel `id`; `None` when it's hidden (or not open).
    pub fn tab_of(&self, id: PanelId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.contains(id))
    }

    /// Panels of tab `ix` in layout order; empty for a tab that doesn't exist.
    pub fn tab_panels(&self, ix: usize) -> Vec<PanelId> {
        self.tabs.get(ix).map(Tab::panel_ids).unwrap_or_default()
    }

    /// Whether panel `id` is on screen: in the active tab.
    pub fn is_shown(&self, id: PanelId) -> bool {
        self.tabs[self.active_tab].contains(id)
    }

    pub fn panels(&self) -> &[Panel] {
        &self.panels
    }

    pub fn messages(&self) -> &Entity<Messages> {
        &self.messages
    }

    pub fn notifications(&self) -> &Entity<Notifications> {
        &self.notifications
    }

    /// Shares the app's notifications (set by `Workspaces`); the bell's dot follows them.
    pub fn set_notifications(
        &mut self,
        notifications: Entity<Notifications>,
        cx: &mut Context<Self>,
    ) {
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        self.notifications = notifications;
        cx.notify();
    }

    pub fn layout_menu_open(&self) -> bool {
        self.open_menu == Some(Menu::Layout)
    }

    pub fn active_panel(&self) -> Option<PanelId> {
        self.active_panel
    }

    pub fn panel(&self, id: PanelId) -> Option<&Panel> {
        self.panels.iter().find(|panel| panel.id == id)
    }

    /// Whether panel `id` is open but in no tab's layout (see `hide_panel`); also while it's in
    /// the popup.
    pub fn is_hidden(&self, id: PanelId) -> bool {
        self.tab_of(id).is_none()
    }

    /// The panel shown in the popup over the active tab, if any.
    pub fn popup(&self) -> Option<PanelId> {
        // Only while it's still open and in no layout (dragged or gathered into a tab, it isn't).
        self.popup
            .filter(|id| self.panel(*id).is_some() && self.is_hidden(*id))
    }

    /// The last added panel that is in the active tab.
    fn last_shown(&self) -> Option<&Panel> {
        self.panels
            .iter()
            .rev()
            .find(|panel| self.is_shown(panel.id))
    }

    /// Takes panel `id` out of its tab's layout, leaving it in place in the others.
    fn take_out(&mut self, id: PanelId) {
        if let Some(tab) = self.tab_of(id) {
            let layout = &mut self.tabs[tab].layout;
            *layout = layout.take().and_then(|layout| layout.remove(id));
        }
    }

    /// Puts panel `id` into tab `tab`'s layout right of panel `target` (when there is one and
    /// the tab has a layout), else as the tab's only panel.
    fn insert_right_of(&mut self, tab: usize, target: Option<PanelId>, id: PanelId) {
        let layout = match (self.tabs[tab].layout.take(), target) {
            (Some(mut layout), Some(target)) => {
                let split_id = self.next_id();
                layout.insert(target, id, Edge::Right, split_id);
                layout
            }
            _ => Layout::Panel(id),
        };
        self.tabs[tab].layout = Some(layout);
    }

    /// Takes panel `id` out of the layout but keeps it open (a terminal keeps running), until
    /// `focus_panel_id` shows it again. Focus moves to another shown panel.
    pub fn hide_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.on_canvas(id) {
            self.hide_on_canvas(id, window, cx);
            return;
        }
        if self.popup() == Some(id) {
            self.popup = None;
        } else if self.panel(id).is_none() || self.is_hidden(id) {
            return;
        } else {
            let tab = self.tab_of(id);
            self.take_out(id);
            self.close_tab_if_empty(tab, window, cx);
        }
        self.focus_away(id, window, cx);
        cx.notify();
    }

    /// Closes tab `tab` once its last panel was hidden or closed, so no empty tab is left
    /// behind still named after it (e.g. "Tasks" or "Settings").
    fn close_tab_if_empty(
        &mut self,
        tab: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(ix) = tab
            && self.tabs.get(ix).is_some_and(|tab| tab.layout.is_none())
        {
            self.close_tab(ix, window, cx);
        }
    }

    /// Moves focus off panel `id`, just taken off screen, to another shown panel.
    fn focus_away(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        // Otherwise keys would keep going to a panel that isn't on screen.
        let had_focus = self
            .panel(id)
            .is_some_and(|panel| panel.focus_handle.contains_focused(window, cx));
        if had_focus || self.active_panel == Some(id) {
            self.active_panel = None;
            match self.last_shown().map(|panel| panel.id) {
                Some(other) => self.focus_panel_id(other, window, cx),
                None => window.focus(&self.focus_handle),
            }
        }
    }

    /// Shows panel `id`: switches to its tab, or puts it back when it's hidden: into its task's
    /// tab if it has one (shown), its own tab (`tab_to_open`), else the active tab, right of the
    /// active panel (else the last shown one), or as the only panel. Into a tab that already
    /// shows `POPUP_AT_PANELS`, it goes into the popup instead.
    fn show_panel(&mut self, id: PanelId, cx: &mut Context<Self>) {
        // In canvas mode it shows on the canvas; out of it, in a tab instead of there.
        if self.canvas_mode() {
            self.canvas_show_panel(id, cx);
            return;
        }
        self.take_off_canvas(id);
        if self.popup() == Some(id) {
            return;
        }
        if let Some(tab) = self.tab_of(id) {
            self.set_active_tab(tab);
            // The popup would cover the panel getting focus.
            self.popup = None;
            return;
        }
        if let Some(panel) = self.panel(id) {
            let (kind, dir) = (panel.kind, panel.dir.clone());
            let tab = self.tab_to_open(kind, &dir);
            self.set_active_tab(tab);
        }
        if self.shown_count() >= POPUP_AT_PANELS {
            // The one there before is hidden now.
            self.popup = Some(id);
            return;
        }
        let target = self
            .active_panel
            .filter(|active| *active != id && self.is_shown(*active))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        self.insert_right_of(self.active_tab, target, id);
    }

    fn next_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 1-based position of the panel in layout order (left to right, top to bottom), so the
    /// ⌘<n> hints match what's on screen even after panels are moved.
    pub fn panel_number(&self, id: PanelId) -> Option<usize> {
        let ids = self.layout()?.panel_ids();
        ids.iter().position(|panel| *panel == id).map(|ix| ix + 1)
    }

    fn focus_panel(&mut self, number: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .layout()
            .and_then(|layout| layout.panel_ids().get(number.wrapping_sub(1)).copied())
        else {
            return;
        };
        self.focus_panel_id(id, window, cx);
    }

    /// Focuses panel `id`, showing it again first if it's hidden.
    pub fn focus_panel_id(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel(id).is_some() {
            self.show_panel(id, cx);
        }
        if let Some(panel) = self.panel(id) {
            window.focus(&panel.focus_handle);
            self.set_active_panel(id);
            cx.notify();
        }
    }

    fn set_active_panel(&mut self, id: PanelId) {
        self.active_panel = Some(id);
        if let Some(tab) = self.tab_of(id) {
            self.tabs[tab].focused = Some(id);
        }
        // Its agent's "done" has been seen now.
        if let Some(agent) = self.agents.get_mut(&id)
            && agent.shown == Some(agent_hook::Status::Done)
        {
            agent.shown = None;
        }
    }

    /// Makes tab `ix` the shown one, leaving focus to the caller.
    fn set_active_tab(&mut self, ix: usize) {
        if ix >= self.tabs.len() || ix == self.active_tab {
            return;
        }
        self.active_tab = ix;
        self.drop_target = None;
        // It pops up over the tab that was shown; its panel is hidden now.
        self.popup = None;
        // They belong to the tab that was shown.
        if matches!(self.open_menu, Some(Menu::Layout | Menu::Panel(_))) {
            self.open_menu = None;
        }
    }

    /// Shows tab `ix` and focuses its panel that last had focus, else its last added one.
    pub fn switch_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        self.set_active_tab(ix);
        let tab = &self.tabs[ix];
        let target = tab
            .focused
            .filter(|id| tab.contains(*id))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        match target {
            Some(id) => self.focus_panel_id(id, window, cx),
            None => {
                // No panel of another tab stays highlighted in the sidebar.
                self.active_panel = None;
                window.focus(&self.focus_handle);
            }
        }
        cx.notify();
    }

    /// Shows the next tab (`forward`) or the previous one, wrapping around.
    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let count = self.tabs.len();
        let ix = if forward {
            (self.active_tab + 1) % count
        } else {
            (self.active_tab + count - 1) % count
        };
        self.switch_tab(ix, window, cx);
    }

    /// "Tab <n>" with the lowest number no tab is named with.
    fn next_tab_name(&self) -> String {
        (1..)
            .map(|n| format!("Tab {n}"))
            .find(|name| self.tabs.iter().all(|tab| tab.name != *name))
            .unwrap_or_default()
    }

    /// Adds an empty tab after the others and shows it; returns its index.
    pub fn new_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> usize {
        self.tabs.push(Tab::new(self.next_tab_name(), None));
        let ix = self.tabs.len() - 1;
        self.switch_tab(ix, window, cx);
        ix
    }

    /// Closes tab `ix`: its panels are hidden, not closed. Closing the last tab leaves an
    /// empty one.
    pub fn close_tab(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.tabs.len() {
            return;
        }
        // No confirm: hiding loses nothing. Terminals and agents keep running, and the sidebar
        // still lists them to show again.
        self.tab_rename = None;
        // Its index may now be another tab's.
        if matches!(self.open_menu, Some(Menu::Tab(_))) {
            self.open_menu = None;
        }
        self.tabs.remove(ix);
        if self.tabs.is_empty() {
            self.tabs.push(Tab::new(self.next_tab_name(), None));
        }
        let was_active = ix == self.active_tab;
        if ix < self.active_tab {
            self.active_tab -= 1;
        }
        self.active_tab = self.active_tab.min(self.tabs.len() - 1);
        if was_active {
            self.drop_target = None;
            self.open_menu = None;
            self.switch_tab(self.active_tab, window, cx);
        }
        cx.notify();
    }

    /// Names tab `ix` `name`, trimmed; a blank name keeps the old one.
    pub fn rename_tab(&mut self, ix: usize, name: &str) {
        let name = name.trim();
        if let Some(tab) = self.tabs.get_mut(ix)
            && !name.is_empty()
        {
            tab.name = name.to_string();
        }
    }

    /// Shows a box over tab `ix`'s name to edit it, focused; Enter or leaving it renames the
    /// tab, Escape doesn't.
    pub fn start_tab_rename(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.tabs.get(ix) else {
            return;
        };
        let name = tab.name.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new(false, "Tab name", cx);
            input.set_text(&name, cx);
            input
        });
        let focus_handle = input.focus_handle(cx);
        focus_handle.focus(window);
        let blur = cx.on_blur(&focus_handle, window, |this, _, cx| {
            this.finish_tab_rename(true, cx);
        });
        self.tab_rename = Some(TabRename {
            tab: ix,
            input,
            _blur: blur,
        });
        cx.notify();
    }

    /// Ends editing a tab's name, renaming it to what was typed if `commit`.
    fn finish_tab_rename(&mut self, commit: bool, cx: &mut Context<Self>) {
        let Some(rename) = self.tab_rename.take() else {
            return;
        };
        if commit {
            let name = rename.input.read(cx).text().to_string();
            self.rename_tab(rename.tab, &name);
        }
        cx.notify();
    }

    /// The tab whose name is being edited.
    pub fn renaming_tab(&self) -> Option<usize> {
        self.tab_rename.as_ref().map(|rename| rename.tab)
    }

    /// Moves every panel of task `id` (`task_panels`: its own, its lead's, its agents', its
    /// diff and review, hidden ones too) to the end of the task's tab, made and named after the
    /// task if it has none, and shows that tab. Opens the task's panel there if it isn't open.
    pub fn open_task_in_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let tab = match self.task_tab(id) {
            Some(tab) => tab,
            None => {
                let name = match task.title.is_empty() {
                    true => task.id.clone(),
                    false => task.title.clone(),
                };
                let mut tab = Tab::new(name, None);
                tab.task = Some(id.to_string());
                self.tabs.push(tab);
                self.tabs.len() - 1
            }
        };
        let panels = self.task_panels(id);
        let has_overview = panels.iter().any(|panel| {
            self.panel(*panel)
                .is_some_and(|p| p.kind == PanelType::Task)
        });
        for panel in panels {
            if self.tab_of(panel) != Some(tab) {
                self.take_out(panel);
                let target = self.tabs[tab].panel_ids().last().copied();
                self.insert_right_of(tab, target, panel);
            }
        }
        // Opens in the tab, being the task's (`tab_for`).
        if !has_overview {
            self.open_task(id, window, cx);
        }
        self.switch_tab(tab, window, cx);
    }

    /// Asks whether to close task `id`'s tab (if it has one) now that it's finished or deleted;
    /// a tab kept is no longer the task's.
    fn offer_close_task_tab(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.task_tab(id) else {
            return;
        };
        let title = format!("Close tab \"{}\"?", self.tabs[ix].name);
        let answer = window.prompt(
            gpui::PromptLevel::Info,
            &title,
            Some("It held the task's panels. Panels left in it are hidden, not closed."),
            &[
                gpui::PromptButton::ok("Close tab"),
                gpui::PromptButton::cancel("Keep tab"),
            ],
            cx,
        );
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let close = answer.await == Ok(0);
            let _ = this.update_in(cx, |this, window, cx| {
                // Looked up again: tabs may have changed while asking.
                let Some(ix) = this.task_tab(&id) else {
                    return;
                };
                if close {
                    this.close_tab(ix, window, cx);
                } else {
                    this.tabs[ix].task = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// Moves panel `id` out of its tab to the end of tab `to` (right of its last panel), or
    /// of a new tab when `None`. A new tab is shown with it; moving to an existing tab stays
    /// on this one.
    pub fn move_to_tab(
        &mut self,
        id: PanelId,
        to: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // From a tab's layout, or from the popup.
        let from = self.tab_of(id);
        if from.is_none() && self.popup() != Some(id) {
            return;
        }
        if (to.is_some() && to == from) || to.is_some_and(|to| to >= self.tabs.len()) {
            return;
        }
        self.take_out(id);
        let new = to.is_none();
        let to = to.unwrap_or_else(|| {
            self.tabs.push(Tab::new(self.next_tab_name(), None));
            self.tabs.len() - 1
        });
        let target = self.tabs[to].panel_ids().last().copied();
        self.insert_right_of(to, target, id);
        if new {
            self.switch_tab(to, window, cx);
        } else if from.is_none() && to == self.active_tab {
            // Out of the popup into the tab under it.
            self.focus_panel_id(id, window, cx);
        } else if from.is_none() || from == Some(self.active_tab) {
            self.focus_away(id, window, cx);
        }
        cx.notify();
    }

    /// "Keep as panel": puts the popup's panel into the active tab's layout, right of the
    /// tab's panel that last had focus (else its last added one), however many it shows.
    fn keep_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.popup() else {
            return;
        };
        self.popup = None;
        let tab = &self.tabs[self.active_tab];
        let target = tab
            .focused
            .filter(|focused| tab.contains(*focused))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        self.insert_right_of(self.active_tab, target, id);
        self.focus_panel_id(id, window, cx);
    }

    fn focused_panel(&self, window: &Window, cx: &gpui::App) -> Option<PanelId> {
        self.panels
            .iter()
            .find(|panel| panel.focus_handle.contains_focused(window, cx))
            .map(|panel| panel.id)
    }

    /// Opens a shell terminal to the right of the focused panel, in its worktree.
    fn add_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_terminal(None, None, self.default_dir(), window, cx);
    }

    /// Opens a shell terminal in `dir` to the right of the focused panel.
    pub fn new_terminal_in(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_terminal(None, None, dir, window, cx);
    }

    /// What kind of content `panel` shows, as named in the UI.
    pub fn panel_kind(&self, panel: &Panel) -> &'static str {
        panel.kind.label().0
    }

    /// Icon of `panel`'s kind: the one its "Open:" button shows.
    pub fn panel_icon(&self, panel: &Panel) -> Icon {
        panel.kind.label().2
    }

    /// Opens a terminal running `command` (e.g. an agent) right away, without first showing a
    /// shell prompt; a shell takes over when it exits.
    pub fn open_agent(
        &mut self,
        title: &str,
        command: &str,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let shell = agent_shell(command);
        self.open_terminal(Some(shell), Some(title.to_string()), dir, window, cx)
    }

    /// Opens Claude Code in a new session, in `dir`.
    fn new_claude(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        self.open_claude(Uuid::new_v4(), false, None, dir, window, cx)
    }

    /// Opens Claude Code in `session`: resumed, or started with that id (`resume` false), then
    /// sent `message` if given. Returns the panel; `None` (reported) when it didn't open.
    pub fn open_claude(
        &mut self,
        session: Uuid,
        resume: bool,
        message: Option<&str>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let flag = if resume { "--resume" } else { "--session-id" };
        let mut args = vec![flag.to_string(), session.to_string()];
        // Before the `--add-dir`s, which take every word up to the next option.
        args.extend(message.map(String::from));
        let context = self.claude_context(&dir, cx);
        args.extend(context.args);
        let hooks = self.hooks(session);
        let Some(command) = claude_command(
            &self.claude_program,
            &args,
            &context.env,
            context.prompt,
            hooks.as_ref(),
        ) else {
            let text = "The Claude command can't be passed to a shell".to_string();
            self.report(Level::Error, text, cx);
            return None;
        };
        // Its Claude may have kept running in the background when the terminal closed (e.g.
        // Plex quit); Claude Code refuses to resume it then.
        let command = match (resume, std::env::current_exe()) {
            (true, Ok(exe)) => {
                resume_or_attach(&exe, &self.claude_program, session, &command).unwrap_or(command)
            }
            _ => command,
        };
        // In the workspace's own folder (its Claude, the tasks' leads), Claude Code would first
        // ask to trust it; trusting the workspace folder covers every folder in it.
        let command = match (self.own_dir(), std::env::current_exe()) {
            (Some(own), Ok(exe)) if dir.starts_with(&own) => {
                trusting(&exe, &own, &command).unwrap_or(command)
            }
            _ => command,
        };
        let lead = self.task_in(&dir).is_some();
        let workspace_claude = self.claude_dir().as_deref() == Some(dir.as_path());
        let title = self.claude_title(&dir);
        self.opening_hidden = self.open_hidden.remove(&dir);
        let id = self.open_agent(title, &command, dir, window, cx);
        self.opening_hidden = false;
        let id = id?;
        self.add_agent(id, session, window, cx);
        if message.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(STARTUP_WAIT).await;
                let _ = this.update(cx, |this, cx| this.startup_waited(id, cx));
            })
            .detach();
        }
        if lead || workspace_claude {
            self.watch_proposals(window, cx);
        }
        Some(id)
    }

    /// `STARTUP_WAIT` after Claude `id` was started with a prompt: still no status from its
    /// hooks means it waits at a prompt of its own, so it needs you.
    fn startup_waited(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.get_mut(&id) else {
            return;
        };
        if agent
            .reported
            .as_ref()
            .and_then(|report| report.status)
            .is_some()
        {
            return;
        }
        agent.startup_stuck = true;
        agent.shown = Some(agent_hook::Status::NeedsPermission);
        self.notify_agent(id, true, cx);
        cx.notify();
    }

    /// Title of a Claude panel in `dir`: its role in a task or the workspace, else "Claude".
    // Listed under its task, where "Claude" wouldn't say which one it is.
    fn claude_title(&self, dir: &Path) -> &'static str {
        if self.claude_dir().as_deref() == Some(dir) {
            WORKSPACE_AGENT
        } else {
            self.task_role(dir).unwrap_or("Claude")
        }
    }

    /// "Lead" in a task's folder, "Dev" in one of its agents' worktrees; `None` elsewhere.
    fn task_role(&self, dir: &Path) -> Option<&'static str> {
        if self.task_in(dir).is_some() {
            Some("Lead")
        } else if self.tasks.iter().any(|task| {
            let mut agents = task.agents.iter();
            agents.any(|agent| agent.worktree == dir)
        }) {
            Some("Dev")
        } else {
            None
        }
    }

    /// How to start Claude in `dir`. In `claude_dir` it's the workspace Claude, in a task's
    /// folder that task's lead: the folder is made with a `CLAUDE.md` saying so and listing the
    /// repos (rewritten at every start and resume, so it follows them), each repo is passed with
    /// `--add-dir`, and their own `CLAUDE.md` files are loaded too.
    fn claude_context(&self, dir: &Path, cx: &mut Context<Self>) -> ClaudeContext {
        let task = self.task_in(dir);
        if task.is_none() && self.claude_dir().as_deref() != Some(dir) {
            // A task's agent also reaches the task's folder (its brief, the task's files), and
            // writes its summary there through Plex's MCP server.
            let agent = self.tasks.iter().find_map(|task| {
                let agent = task.agents.iter().find(|agent| agent.worktree == dir)?;
                Some((self.task_dir(&task.id)?, agent.name.clone()))
            });
            let mut args = Vec::new();
            if let Some((task_dir, name)) = agent {
                args.push(format!("--add-dir={}", task_dir.display()));
                if let Ok(exe) = std::env::current_exe() {
                    let scope = task_mcp::Scope::Agent(task_dir, name);
                    args.push(format!("--mcp-config={}", task_mcp::config(&exe, &scope)));
                    args.push(format!(
                        "--allowedTools={}",
                        task_mcp::AGENT_TOOLS.join(",")
                    ));
                }
            }
            return ClaudeContext {
                // Emptied, not left out: Plex itself may run with it set (started from a
                // workspace Claude's terminal), and the shell would pass it on.
                env: vec![(ADD_DIR_CLAUDE_MD_VAR, "")],
                args,
                prompt: CLAUDE_PROMPT,
            };
        }
        let repos: Vec<(PathBuf, Option<String>)> = self
            .repos
            .iter()
            .map(|repo| {
                let branch = repo.own_worktree().and_then(|w| w.branch.clone());
                (repo.root().to_path_buf(), branch)
            })
            .collect();
        // A few kilobytes at most, written right before Claude starts and reads it.
        let text = match task {
            Some(task) => {
                let deps: Vec<(task::Task, TaskState)> = (task.depends_on.iter())
                    .filter_map(|dep| self.tasks.iter().find(|t| t.id == *dep))
                    .map(|dep| (dep.clone(), self.task_state_of(dep)))
                    .collect();
                lead_claude_md(task, &deps, &self.name, &repos)
            }
            None => workspace_claude_md(&self.name, &repos),
        };
        let written =
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join("CLAUDE.md"), text));
        if let Err(err) = written {
            let text = format!("Can't write {}: {err}", dir.join("CLAUDE.md").display());
            self.report(Level::Warning, text, cx);
        }
        let mut args: Vec<String> = repos
            .iter()
            .map(|(root, _)| format!("--add-dir={}", root.display()))
            .collect();
        // A lead proposes its plan, the workspace Claude tasks, through Plex's MCP server, run
        // by this binary.
        let scope = match task {
            Some(_) => Some((
                task_mcp::Scope::Task(dir.to_path_buf()),
                &task_mcp::LEAD_TOOLS[..],
            )),
            None => self.own_dir().map(|own| {
                (
                    task_mcp::Scope::Workspace(own),
                    &task_mcp::WORKSPACE_TOOLS[..],
                )
            }),
        };
        if let (Some((scope, tools)), Ok(exe)) = (scope, std::env::current_exe()) {
            args.push(format!("--mcp-config={}", task_mcp::config(&exe, &scope)));
            args.push(format!("--allowedTools={}", tools.join(",")));
        }
        ClaudeContext {
            env: vec![(ADD_DIR_CLAUDE_MD_VAR, "1")],
            args,
            prompt: WORKSPACE_CLAUDE_PROMPT,
        }
    }

    /// This binary and the status file for hooks of a Claude `launched` with that id; `None`
    /// when either isn't known.
    fn hooks(&self, launched: Uuid) -> Option<(PathBuf, PathBuf)> {
        let exe = std::env::current_exe().ok()?;
        let file = agent_hook::events_file(self.agents_dir.as_deref()?, launched);
        Some((exe, file))
    }

    /// Marks terminal panel `id` as running Claude in `session`: saved so a relaunch resumes it,
    /// and its status shown from the file its hooks write.
    pub fn add_agent(
        &mut self,
        id: PanelId,
        session: Uuid,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.insert_agent(id, session, Some(session), window, cx);
    }

    fn insert_agent(
        &mut self,
        id: PanelId,
        launched: Uuid,
        session: Option<Uuid>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.agents.insert(
            id,
            Agent {
                launched,
                session,
                reported: None,
                shown: None,
                subagents: Vec::new(),
                working_since: None,
                startup_stuck: false,
            },
        );
        self.set_kind(id, PanelType::Claude);
        if self.agent_watch.is_none()
            && let Some(dir) = self.agents_dir.clone()
        {
            self.agent_watch = Some(self.watch_agents(dir, window, cx));
        }
    }

    /// Program started as Claude Code: `claude`, a missing one in tests, or a test's stand-in.
    pub fn claude_program(&self) -> &str {
        &self.claude_program
    }

    /// GitHub CLI run for PRs: `gh`, or a test's fake.
    pub fn gh_program(&self) -> &Path {
        &self.gh_program
    }

    /// Program started as Claude Code instead of `claude`; tests use a stand-in.
    pub fn set_claude_program(&mut self, program: String) {
        self.claude_program = program;
    }

    /// GitHub CLI run by pull request panels opened from now on (and PR lookups), instead of
    /// `gh`.
    pub fn set_gh_program(&mut self, program: PathBuf, cx: &mut Context<Self>) {
        self.pr_statuses
            .update(cx, |statuses, _| statuses.set_gh(program.clone()));
        self.gh_program = program;
    }

    /// Whether each worktree's branch has a PR, as the sidebar and Task panels show it.
    pub fn pr_statuses(&self) -> &Entity<PrStatuses> {
        &self.pr_statuses
    }

    /// The Task and Chain panels' PR actions running in place, and their failures.
    pub fn pr_actions(&self) -> &Entity<PrActions> {
        &self.pr_actions
    }

    pub fn stack_updates(&self) -> &Entity<StackUpdates> {
        &self.stack_updates
    }

    /// Each worktree's branch changes counted, as the sidebar and Task panels show them.
    pub fn diff_counts(&self) -> &Entity<DiffCounts> {
        &self.diff_counts
    }

    /// Claude Code's projects folder instead of `~/.claude/projects`; tests use a temp one.
    /// Reloads the worktrees with their tasks from there.
    pub fn set_claude_projects(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        self.claude_projects = Some(dir);
        self.refresh_worktrees(cx);
    }

    /// Folder for agents' status files; tests use a temp one. Call before adding agents.
    pub fn set_agents_dir(&mut self, dir: PathBuf) {
        self.agents_dir = Some(dir);
        self.agent_watch = None;
    }

    /// Caps open terminals (shells and Claude panels) below `MAX_TERMINALS`; for tests.
    pub fn set_max_terminals(&mut self, max: usize) {
        self.max_terminals = max;
    }

    /// The Claude Code subagents of the agent in panel `id` with what they're doing: running
    /// ones, and finished ones until the agent's next prompt.
    pub fn subagents(&self, id: PanelId) -> &[(String, agent_hook::SubagentReport)] {
        self.agents
            .get(&id)
            .map_or(&[], |agent| agent.subagents.as_slice())
    }

    /// What the subagent that made the worktree at `dir` (`.../agent-<id>`) is doing, while its
    /// agent is open here.
    pub fn subagent_status(&self, dir: &Path) -> Option<agent_hook::Status> {
        let name = dir.file_name()?.to_str()?;
        let id = name.strip_prefix("agent-")?;
        self.agents
            .values()
            .flat_map(|agent| &agent.subagents)
            .find(|(sub, _)| sub == id)
            .map(|(_, report)| report.status)
    }

    /// What the agent in panel `id` is doing, if its hooks said and it's worth showing.
    pub fn agent_status(&self, id: PanelId) -> Option<agent_hook::Status> {
        self.agents.get(&id)?.shown
    }

    /// Re-reads the agents' status files whenever something in `dir` changes.
    fn watch_agents(&self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = unbounded();
        cx.spawn_in(window, async move |this, cx| {
            let watcher = cx
                .background_spawn({
                    let dir = dir.clone();
                    async move {
                        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
                        let mut watcher = notify::recommended_watcher(
                            move |event: notify::Result<notify::Event>| {
                                if event.is_ok_and(|event| !event.kind.is_access()) {
                                    let _ = events_tx.unbounded_send(());
                                }
                            },
                        )
                        .map_err(|err| err.to_string())?;
                        notify::Watcher::watch(
                            &mut watcher,
                            &dir,
                            notify::RecursiveMode::NonRecursive,
                        )
                        .map_err(|err| err.to_string())?;
                        Ok::<_, String>(watcher)
                    }
                })
                .await;
            let _watcher = match watcher {
                Ok(watcher) => watcher,
                Err(err) => {
                    let text = format!("Agent statuses won't show: {err}");
                    let _ = this.update(cx, |this, cx| this.report(Level::Warning, text, cx));
                    return;
                }
            };
            // Not read before the first change: a relaunched agent's file still holds the status
            // from before, until its SessionStart hook clears it.
            while events_rx.next().await.is_some() {
                // A write is several events (temp file, rename); read once.
                while events_rx.try_recv().is_ok() {}
                let Ok(agents) = this.update(cx, |this, _| {
                    let agents = this.agents.iter().map(|(&id, agent)| (id, agent.launched));
                    agents.collect::<Vec<_>>()
                }) else {
                    break;
                };
                let dir = dir.clone();
                let statuses = cx
                    .background_spawn(async move {
                        let statuses = agents.into_iter().map(|(id, launched)| {
                            let report = agent_hook::read(&agent_hook::events_file(&dir, launched));
                            let files = agent_hook::subagent_files(&dir, &launched.to_string());
                            let subagents = files
                                .into_iter()
                                .filter_map(|(sub, file)| {
                                    Some((sub, agent_hook::read_subagent(&file)?))
                                })
                                .collect();
                            (id, report, subagents)
                        });
                        statuses.collect::<Vec<_>>()
                    })
                    .await;
                let updated = this.update_in(cx, |this, window, cx| {
                    this.set_agent_statuses(statuses, window, cx)
                });
                if updated.is_err() {
                    break;
                }
            }
        })
    }

    /// Applies the reports read from the agents' files, and their subagents'. Only changes
    /// count, so a "done" cleared by focusing the panel doesn't come back on the next unrelated
    /// write.
    #[allow(clippy::type_complexity)]
    fn set_agent_statuses(
        &mut self,
        reports: Vec<(
            PanelId,
            Option<agent_hook::Report>,
            Vec<(String, agent_hook::SubagentReport)>,
        )>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut quit = Vec::new();
        let mut sessions = Vec::new();
        let mut finished = Vec::new();
        // Agents that did something, whose worktrees' changes are counted again.
        let mut acted = Vec::new();
        // Agents that started needing you or finished their turn, and whether you're looking.
        let mut transitions = Vec::new();
        for (id, report, subagents) in reports {
            let in_view = window.is_window_active()
                && self
                    .panel(id)
                    .is_some_and(|panel| panel.focus_handle.contains_focused(window, cx));
            let Some(agent) = self.agents.get_mut(&id) else {
                continue;
            };
            if agent.subagents != subagents {
                agent.subagents = subagents;
                changed = true;
            }
            if agent.reported == report {
                continue;
            }
            let busy = |report: &Option<agent_hook::Report>| {
                report
                    .as_ref()
                    .and_then(|report| report.status)
                    .is_some_and(|status| status != agent_hook::Status::Done)
            };
            if !busy(&agent.reported) && busy(&report) {
                agent.working_since = Some(SystemTime::now());
            }
            let status = |report: &Option<agent_hook::Report>| {
                report.as_ref().and_then(|report| report.status)
            };
            let (before, now) = (status(&agent.reported), status(&report));
            if before != now
                && (now == Some(agent_hook::Status::NeedsPermission)
                    || (busy(&agent.reported) && now == Some(agent_hook::Status::Done)))
            {
                transitions.push((
                    id,
                    now == Some(agent_hook::Status::NeedsPermission),
                    in_view,
                ));
            }
            agent.reported = report.clone();
            changed = true;
            acted.push(id);
            let report = report.unwrap_or_default();
            if report.stopped {
                finished.push(id);
            }
            if report.ended {
                quit.push(id);
                continue;
            }
            // After `/clear`, `/resume` or a fork; saved with the next snapshot.
            if let Some(session) = report.session {
                agent.session = Some(session);
                sessions.push((id, session));
            }
            // Finished while you were looking at it: nothing to come back to.
            agent.shown = report
                .status
                .filter(|&status| !(status == agent_hook::Status::Done && in_view));
        }
        // After `/clear` and the like, a task's lead or agent is in another session to resume.
        for (id, session) in sessions {
            if let Some(dir) = self.panel(id).map(|panel| panel.dir.clone()) {
                self.remember_session(&dir, session, cx);
            }
        }
        for (id, needs_you, in_view) in transitions {
            if !in_view {
                self.notify_agent(id, needs_you, cx);
            }
        }
        for id in quit {
            self.agent_quit(id, window, cx);
        }
        let dirs: Vec<PathBuf> = (acted.iter())
            .filter_map(|&id| Some(self.panel(id)?.dir.clone()))
            .collect();
        let bases: Vec<_> = (dirs.iter())
            .map(|dir| self.agent_base(dir).cloned())
            .collect();
        self.diff_counts.update(cx, |counts, cx| {
            for (dir, base) in dirs.iter().zip(&bases) {
                counts.refresh(dir, base.as_ref(), cx);
            }
        });
        // Their files or branches changed: how a PR task's stack stands may have too.
        if !dirs.is_empty() || !finished.is_empty() {
            self.stack_updates
                .update(cx, |updates, cx| updates.refresh_local(cx));
        }
        for id in finished {
            let Some(dir) = self.panel(id).map(|panel| panel.dir.clone()) else {
                continue;
            };
            let task = self.tasks.iter().find_map(|task| {
                let agent = task.agents.iter().find(|agent| agent.worktree == dir)?;
                Some((
                    task.id.clone(),
                    agent.name.clone(),
                    task.auto && !task.paused,
                ))
            });
            if let Some((task_id, agent, auto)) = task {
                self.queue_lead_note(&task_id, &agent, true, cx);
                // Its new commits go up its PR stack on their own (docs/TASKS.md).
                if auto {
                    self.stack_updates
                        .update(cx, |updates, cx| updates.propagate_when_behind(&dir, cx));
                }
            }
            // A merge up its stack waiting on it goes on once its branch has the commits.
            self.stack_updates
                .update(cx, |updates, cx| updates.agent_done(&dir, cx));
        }
        if changed {
            // A lead that just went idle gets what waited for it.
            let waiting: Vec<String> = self
                .lead_notes
                .iter()
                .filter(|(_, notes)| !notes.scheduled)
                .map(|(id, _)| id.clone())
                .collect();
            for id in waiting {
                self.send_lead_notes(&id, cx);
            }
            self.update_pulse(cx);
            self.write_task_status(cx);
            let ids: Vec<String> = self.tasks.iter().map(|task| task.id.clone()).collect();
            for id in ids {
                self.refresh_task_views(&id, cx);
            }
            cx.notify();
        }
    }

    /// Claude quit in panel `id`, leaving the shell `open_agent` runs after it: the panel is a
    /// plain terminal now, titled and saved like one. The workspace agent's panel goes instead;
    /// its sidebar row starts it again.
    fn agent_quit(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.workspace_agent() == Some(id) {
            self.remove_panel(id, window, cx);
            return;
        }
        if !self.remove_agent(id, "its Claude quit", cx) {
            return;
        }
        self.terminal_count += 1;
        let title = format!("Terminal {}", self.terminal_count);
        if let Some(panel) = self.panels.iter_mut().find(|panel| panel.id == id) {
            panel.title = title.into();
        }
    }

    /// Sets panel `id`'s kind; a terminal is a Claude panel exactly while it's in `agents`.
    fn set_kind(&mut self, id: PanelId, kind: PanelType) {
        if let Some(panel) = self.panels.iter_mut().find(|panel| panel.id == id) {
            panel.kind = kind;
        }
    }

    /// Stops treating panel `id` as an agent, which stopped (`how`), and deletes its status
    /// file; false if it wasn't one.
    fn remove_agent(&mut self, id: PanelId, how: &str, cx: &mut Context<Self>) -> bool {
        let Some(agent) = self.agents.remove(&id) else {
            return false;
        };
        self.agent_stopped(id, agent.session, how, cx);
        self.set_kind(id, PanelType::Terminal);
        if let Some(dir) = self.agents_dir.clone() {
            let file = agent_hook::events_file(&dir, agent.launched);
            cx.background_spawn(async move {
                let subagents = agent_hook::subagent_files(&dir, &agent.launched.to_string());
                for (_, file) in subagents {
                    let _ = std::fs::remove_file(file);
                }
                std::fs::remove_file(file)
            })
            .detach();
        }
        true
    }

    /// Polls which program runs in front in terminal panel `id`, so a `claude` typed in its
    /// shell is noticed (`claude_typed`). Stops with the terminal.
    fn watch_foreground(
        &self,
        id: PanelId,
        terminal: &Entity<Terminal>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let terminal = terminal.downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let mut last = None;
            loop {
                // Real time, like the terminal's own redraw timer; tests don't drive it.
                smol::Timer::after(FOREGROUND_POLL).await;
                let Ok(pid) = terminal.read_with(cx, |terminal, _| terminal.foreground()) else {
                    break;
                };
                // Only changes count: a Claude started by the app is still in front for a
                // moment after its hooks reported the quit.
                if last == Some(pid) {
                    continue;
                }
                last = Some(pid);
                let (args, dir) = cx
                    .background_spawn(async move { (process_args(pid), process_cwd(pid)) })
                    .await;
                let typed = args.as_deref().and_then(typed_claude_args).zip(dir);
                let Some((args, dir)) = typed else {
                    continue;
                };
                let args = args.to_vec();
                let updated = this.update_in(cx, |this, window, cx| {
                    this.claude_typed(id, &args, dir, window, cx)
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// `claude` was typed with `args` in the shell of terminal panel `id`, in `dir`: the panel
    /// is swapped for Claude started the way the app starts it (with hooks), in the same
    /// folder. The new terminal's shell takes over when it quits, as after `open_agent`.
    fn claude_typed(
        &mut self,
        id: PanelId,
        args: &[String],
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Agents' own Claude; this one is already running with hooks.
        if self.agents.contains_key(&id) {
            return;
        }
        let launched = Uuid::new_v4();
        let context = self.claude_context(&dir, cx);
        let args = [args, context.args.as_slice()].concat();
        // Without hooks (or with args that can't be passed on) it stays as typed, in a terminal.
        let Some(command) = self.hooks(launched).and_then(|hooks| {
            let program = &self.claude_program;
            claude_command(program, &args, &context.env, context.prompt, Some(&hooks))
        }) else {
            return;
        };
        let Some(index) = self.panels.iter().position(|panel| panel.id == id) else {
            return;
        };
        let Some((view, _)) =
            self.spawn_terminal(id, Some(agent_shell(&command)), dir.clone(), window, cx)
        else {
            return;
        };
        let focused = self.panels[index].focus_handle.contains_focused(window, cx);
        // Dropping the old view hangs up its shell and the Claude typed in it.
        // E.g. a task's agent resumed by hand after its Claude quit.
        let title = self.claude_title(&dir);
        self.replace_view(id, PanelType::Claude, title, dir, view, focused, window, cx);
        self.insert_agent(id, launched, None, window, cx);
    }

    /// Whether the status dots are pulsing (a status is shown).
    pub fn pulsing(&self) -> bool {
        self.pulse.is_some()
    }

    /// Starts redrawing for the dots' pulse when a status is shown; it stops by itself once
    /// none is.
    fn update_pulse(&mut self, cx: &mut Context<Self>) {
        let shown = |this: &Self| {
            let shown = |agent: &Agent| agent.shown.is_some() || !agent.subagents.is_empty();
            this.agents.values().any(shown)
        };
        if self.pulse.is_some() || !shown(self) {
            return;
        }
        // Each redraw is the whole window (no view caching), so the pulse is stepped at a
        // modest rate instead of gpui's per-frame animation.
        self.pulse = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PULSE_FRAME).await;
                let go_on = this.update(cx, |this, cx| {
                    if shown(this) {
                        cx.notify();
                        true
                    } else {
                        this.pulse = None;
                        false
                    }
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// Spawns `shell` (the login shell when `None`) in `dir` in a new panel; `None` title
    /// numbers it. Returns the panel; `None` (reported) when it didn't open.
    fn open_terminal(
        &mut self,
        shell: Option<Shell>,
        title: Option<String>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        // Checked before spawning so no shell is started just to be dropped.
        if self.at_limit(&[PanelType::Terminal, PanelType::Claude], "terminals", cx) {
            return None;
        }
        // The panel's id is taken now, as the terminal's listeners need it.
        let id = self.next_id();
        let (view, _) = self.spawn_terminal(id, shell, dir.clone(), window, cx)?;
        let title = title.unwrap_or_else(|| {
            self.terminal_count += 1;
            format!("Terminal {}", self.terminal_count)
        });
        let panel = Panel::new(id, PanelType::Terminal, title, dir, view, cx);
        let hidden = self.opening_hidden;
        self.add_panel_with_id(panel, window, cx);
        // The new panel is already focused, before the terminal's focus listener is active.
        if !hidden {
            self.input_target = Some(id);
        }
        Some(id)
    }

    /// Spawns `shell` (the login shell when `None`) in `dir` as the view of terminal panel `id`,
    /// with the workspace listening to it; `None` (reported) if it can't start.
    fn spawn_terminal(
        &mut self,
        id: PanelId,
        shell: Option<Shell>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(Entity<TerminalView>, FocusHandle)> {
        let terminal = match Terminal::spawn(shell, dir, cx) {
            Ok(terminal) => terminal,
            Err(err) => {
                self.report(Level::Error, format!("Failed to start terminal: {err}"), cx);
                return None;
            }
        };
        let view = cx.new(|cx| TerminalView::new(terminal.clone(), cx));
        // Task ids in the output (an agent naming a task) open the task on click.
        let workspace = cx.entity().downgrade();
        view.update(cx, |view, _| {
            view.set_task_ids(std::rc::Rc::new(move |cx| {
                (workspace.upgrade())
                    .map(|ws| ws.read(cx).tasks.iter().map(|t| t.id.clone()).collect())
                    .unwrap_or_default()
            }))
        });
        cx.subscribe_in(&view, window, |this, _, event: &OpenFile, window, cx| {
            this.open_file(event.path.clone(), event.lines.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, view, event: &OpenTask, window, cx| {
            // In canvas mode its node, next to the node of the terminal the click was in.
            let from = this.canvas_opener(view.entity_id(), None);
            this.show_task(&event.0, from, window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &NewTaskFrom, window, cx| {
            this.new_task_from(&event.0, window, cx);
        })
        .detach();
        self.watch_foreground(id, &terminal, window, cx);
        let focus_handle = view.focus_handle(cx);
        cx.on_focus(&focus_handle, window, move |this, _, _| {
            this.input_target = Some(id)
        })
        .detach();
        Some((view, focus_handle))
    }

    /// Shows `path` at `lines` (1-based) in the file preview, reusing an open one; else opens
    /// one to the right of the focused panel.
    pub fn open_file(
        &mut self,
        path: PathBuf,
        lines: Option<RangeInclusive<u32>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        // Relative to its repo when inside one, so the title stays short.
        let repo = self.repo_of(&path).map(|repo| repo.root());
        let title = repo
            .and_then(|root| path.strip_prefix(root).ok())
            .unwrap_or(&path)
            .display()
            .to_string();
        if let Some((id, view)) =
            self.focus_open::<FileView>(PanelType::File, |_, _| true, window, cx)
        {
            if let Some(panel) = self.panels.iter_mut().find(|panel| panel.id == id) {
                panel.title = title.into();
                panel.dir = path.clone();
            }
            view.update(cx, |view, cx| view.open(path, lines, cx));
            return Some(id);
        }
        let view = cx.new(|cx| FileView::new(path.clone(), lines, cx));
        Some(self.add_file_view(title, path, view, window, cx))
    }

    /// Shows the file finder of the preview (opening an empty one to the right of the focused
    /// panel if none is open), listing the files of the repo `dir` is in.
    fn find_file(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.focus_open::<FileView>(PanelType::File, |_, _| true, window, cx);
        let view = match open {
            Some((_, view)) => view,
            None => {
                let view = cx.new(FileView::empty);
                self.add_file_view("File".into(), dir.clone(), view.clone(), window, cx);
                view
            }
        };
        // After the panel took focus, so the finder's search box keeps it.
        view.update(cx, |view, cx| view.open_finder(dir, window, cx));
    }

    fn add_file_view(
        &mut self,
        title: String,
        dir: PathBuf,
        view: Entity<FileView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelId {
        cx.subscribe(&view, |this, _, event: &OpenInEditor, cx| {
            this.open_in_editor(event.path.clone(), event.line, cx)
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &NewTaskFrom, window, cx| {
            this.new_task_from(&event.0, window, cx);
        })
        .detach();
        // Through `open_file`, which also renames the panel after the file.
        cx.subscribe_in(&view, window, |this, _, event: &PickFile, window, cx| {
            this.open_file(event.0.clone(), None, window, cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &SendLines, window, cx| {
                // Relative to the folder of the terminal it goes to when inside it, as an agent
                // there reads it relative to that; else absolute (e.g. another repo).
                let base = this.send_target().map(|(panel, _)| panel.dir.clone());
                let path = base
                    .and_then(|base| event.path.strip_prefix(base).ok())
                    .unwrap_or(&event.path);
                let text = file_view::lines_message(
                    &path.display().to_string(),
                    &event.lines,
                    &event.code,
                );
                // Continue on a fresh line, like lines sent from the diff.
                if this.send_text(&text, true, None, window, cx) {
                    view.update(cx, |view, cx| view.sent(cx));
                }
            },
        )
        .detach();
        self.add_panel(PanelType::File, title, dir, view, window, cx)
    }

    /// Focuses the settings panel, or opens one to the right of the focused panel. Not saved
    /// with the session, so it doesn't come back after a restart.
    pub fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.focus_open::<SettingsView>(PanelType::Settings, |_, _| true, window, cx);
        if open.is_some() {
            return;
        }
        let view = cx.new(SettingsView::new);
        self.add_panel(
            PanelType::Settings,
            "Settings".into(),
            self.root().to_path_buf(),
            view,
            window,
            cx,
        );
    }

    /// Focuses this workspace's Notes panel, or opens one to the right of the focused panel.
    /// Every Notes panel shows the same app-wide notes.
    pub fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) -> PanelId {
        let open = self.focus_open::<NotesView>(PanelType::Notes, |_, _| true, window, cx);
        if let Some((id, _)) = open {
            return id;
        }
        let notes = Notes::global(cx);
        let view = cx.new(|cx| NotesView::new(notes, cx));
        self.forward_sends(&view, None, |_, _| {}, window, cx);
        let root = self.root().to_path_buf();
        self.add_panel(PanelType::Notes, "Notes".into(), root, view, window, cx)
    }

    /// Focuses the workspace's Tasks panel, or opens one to the right of the focused panel.
    pub fn open_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<PanelId> {
        let open = self.focus_open::<TaskListView>(PanelType::Tasks, |_, _| true, window, cx);
        if let Some((id, _)) = open {
            return Some(id);
        }
        let workspace = cx.entity();
        let view = cx.new(|cx| TaskListView::new(&workspace, cx));
        cx.subscribe_in(
            &view,
            window,
            |this, list, event: &ShowTask, window, cx| match this.canvas_mode() {
                true => {
                    let from = this.canvas_opener(list.entity_id(), None);
                    this.show_task(&event.0, from, window, cx);
                }
                false => {
                    this.show_task_from_list(list, &event.0, window, cx);
                }
            },
        )
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &DoTask, window, cx| {
            this.do_task_action(&event.0, event.1, window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &DoTasks, window, cx| {
            this.do_tasks(&event.0, event.1, window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &OpenChain, window, cx| {
            this.open_chain(&event.0, window, cx);
        })
        .detach();
        // Listed with the workspace-level panels.
        let dir = self.own_dir().unwrap_or_else(|| self.root().to_path_buf());
        Some(self.add_panel(PanelType::Tasks, "Tasks".into(), dir, view, window, cx))
    }

    /// Opens (or focuses) the Tasks panel showing `filter`'s tasks.
    pub fn open_tasks_filtered(
        &mut self,
        filter: Filter,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let id = self.open_tasks(window, cx)?;
        let view = self
            .panel(id)?
            .view
            .clone()
            .downcast::<TaskListView>()
            .ok()?;
        view.update(cx, |view, cx| view.set_filter(filter, cx));
        Some(id)
    }

    /// Opens New task's form to the right of the focused panel.
    pub fn new_task(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<PanelId> {
        if self.at_limit(&[PanelType::Task], "task panels", cx) {
            return None;
        }
        let view = cx.new(TaskView::form);
        self.subscribe_task_view(&view, window, cx);
        let links = self.task_links(&task::Task::default());
        view.update(cx, |view, cx| view.set_links(links, cx));
        // The workspace's own folder: listed with the workspace-level panels until it's a task.
        let dir = self.own_dir().unwrap_or_else(|| self.root().to_path_buf());
        let id = self.add_panel(
            PanelType::Task,
            "New task".into(),
            dir,
            view.clone(),
            window,
            cx,
        );
        view.update(cx, |view, cx| view.focus_summary(window, cx));
        Some(id)
    }

    /// Opens New task's form with `summary` filled in (e.g. text selected in an agent's
    /// output), for the user to edit and start.
    pub fn new_task_from(
        &mut self,
        summary: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let id = self.new_task(window, cx)?;
        let view = self.panel(id)?.view.clone().downcast::<TaskView>().ok()?;
        view.update(cx, |view, cx| view.set_summary(summary, cx));
        Some(id)
    }

    /// Opens New task's form with its Jira search on top; a picked ticket fills the form.
    pub fn new_task_from_jira(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let id = self.new_task(window, cx)?;
        let view = self.panel(id)?.view.clone().downcast::<TaskView>().ok()?;
        view.update(cx, |view, cx| view.open_jira(window, cx));
        Some(id)
    }

    /// Opens New task's form with its pull request picker instead of the fields
    /// (`open_pr_search`): the PRs picked go into the form ("Continue from PR").
    pub fn continue_from_pr(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let id = self.new_task(window, cx)?;
        let view = self.panel(id)?.view.clone().downcast::<TaskView>().ok()?;
        self.open_pr_search(&view, window, cx);
        Some(id)
    }

    /// Shows the pull request picker over the workspace's repos in New task's form `view`.
    fn open_pr_search(&self, view: &Entity<TaskView>, window: &mut Window, cx: &mut App) {
        let roots = self.repos.iter().map(|repo| repo.root().to_path_buf());
        let (gh, roots) = (self.gh_program.clone(), roots.collect());
        view.update(cx, |view, cx| view.open_pr_search(gh, roots, window, cx));
    }

    /// Pull requests `hits` were picked in New task's form `view`: added to the ones it has,
    /// each with the unfinished task already on its branch (its `prs`, or an agent on it), if
    /// any, for the form to warn about; a stack among them linked (`TaskPr::below`) and ordered
    /// bottom first. Its id: `pr-<number>` of the first one (`<repo>-pr-<number>` when taken).
    fn pick_prs(&mut self, view: Entity<TaskView>, hits: &[github::PrHit], cx: &mut App) {
        let mut prs: Vec<task::TaskPr> =
            view.read(cx).prs().iter().map(|pr| pr.pr.clone()).collect();
        let mut titles: HashMap<(String, u64), String> = (view.read(cx).prs().iter())
            .map(|pr| ((pr.pr.repo.clone(), pr.pr.number), pr.title.clone()))
            .collect();
        for hit in hits {
            titles.insert((hit.repo.clone(), hit.number), hit.title.clone());
            if !prs
                .iter()
                .any(|pr| pr.repo == hit.repo && pr.number == hit.number)
            {
                prs.push(task::TaskPr {
                    repo: hit.repo.clone(),
                    number: hit.number,
                    url: hit.url.clone(),
                    branch: hit.head_ref_name.clone(),
                    local: hit.local.clone(),
                    below: None,
                });
            }
        }
        // A PR stacked on another picked: its base is the other's head, in the same repo.
        for hit in hits {
            let below = (prs.iter())
                .any(|pr| pr.local == hit.local && pr.branch == hit.base_ref_name)
                .then(|| hit.base_ref_name.clone());
            if let Some(pr) =
                (prs.iter_mut()).find(|pr| pr.repo == hit.repo && pr.number == hit.number)
            {
                pr.below = below;
            }
        }
        let prs = task::stacks_bottom_first(&prs);
        let Some(first) = prs.first() else {
            return;
        };
        let on_branch = |pr: &task::TaskPr| {
            let has = |task: &&task::Task| {
                !task.done
                    && ((task.prs.iter()).any(|p| p.repo == pr.repo && p.number == pr.number)
                        || (task.agents.iter())
                            .any(|agent| agent.repo == pr.local && agent.branch == pr.branch))
            };
            self.tasks.iter().find(has).map(|task| task.id.clone())
        };
        let taken = |id: &str| self.tasks.iter().any(|task| task.id == id);
        let short = format!("pr-{}", first.number);
        let long = format!(
            "{}-pr-{}",
            task::safe_name_for(&folder_name(&first.local)),
            first.number
        );
        let id = [short, long]
            .into_iter()
            .find(|id| task::check_id(id).is_ok() && !taken(id))
            .unwrap_or_default();
        let rows = prs
            .iter()
            .map(|pr| FormPr {
                title: titles
                    .remove(&(pr.repo.clone(), pr.number))
                    .unwrap_or_default(),
                taken_by: on_branch(pr),
                pr: pr.clone(),
            })
            .collect();
        view.update(cx, |view, cx| view.set_prs(rows, &id, cx));
    }

    /// For PR task `id`: checks out each of its PRs' branches that its agent doesn't have yet in
    /// a worktree (`git::checkout_worktree`), in the background, as its agent's: a new agent
    /// named after the repo (`task::pr_agent_name`; told by its brief to wait for the lead's
    /// work; no Claude starts in it), or the agent on that branch again. Then goes on with
    /// `then`. False when it has nothing to check out; true meanwhile.
    fn check_out_prs(
        &mut self,
        id: &str,
        then: AfterCheckout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (Some(task), Some(task_dir)) = (
            self.tasks.iter().find(|task| task.id == id),
            self.task_dir(id),
        ) else {
            return false;
        };
        // (PR, agent name, new agent's brief: path and text)
        let mut missing = Vec::new();
        for pr in &task.prs {
            let agent = (task.agents.iter()).find(|a| a.repo == pr.local && a.branch == pr.branch);
            if agent.is_some_and(|agent| agent.worktree.is_dir()) {
                continue;
            }
            let name = match agent {
                Some(agent) => agent.name.clone(),
                None => task::pr_agent_name(&task.prs, pr),
            };
            let brief = agent.is_none().then(|| {
                let text = task::pr_brief(task, pr, &name, &folder_name(&pr.local), &task_dir);
                (task_dir.join("agents").join(format!("{name}.md")), text)
            });
            missing.push((pr.clone(), name, brief));
        }
        if missing.is_empty() {
            return false;
        }
        if !self.checking_out.insert(id.to_string()) {
            return true;
        }
        let numbers: Vec<String> = missing
            .iter()
            .map(|(pr, ..)| format!("#{}", pr.number))
            .collect();
        self.report(
            Level::Info,
            format!("Checking out the branches of PR {}…", numbers.join(", ")),
            cx,
        );
        // All of them, each its own result: one failing doesn't undo the others.
        let job = cx.background_spawn(async move {
            (missing.into_iter())
                .map(|(pr, name, brief)| {
                    let made = (|| {
                        if let Some((path, text)) = brief {
                            let folder = path.parent().expect("in agents/");
                            std::fs::create_dir_all(folder).map_err(|err| err.to_string())?;
                            std::fs::write(&path, text).map_err(|err| err.to_string())?;
                        }
                        git::checkout_worktree(&pr.local, &pr.branch)
                    })();
                    (pr, name, made)
                })
                .collect::<Vec<_>>()
        });
        let id = id.to_string();
        cx.spawn_in(window, async move |this, cx| {
            let made = job.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checking_out.remove(&id);
                this.prs_checked_out(&id, made, then, window, cx);
            });
        })
        .detach();
        true
    }

    /// PR task `id`'s PR branches are checked out (or not: why) in worktrees, for their agents
    /// (added if new): goes on with `then` once all are.
    fn prs_checked_out(
        &mut self,
        id: &str,
        made: Vec<(task::TaskPr, String, Result<PathBuf, String>)>,
        then: AfterCheckout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        task.start_error = None;
        let mut errors = Vec::new();
        let mut repos = Vec::new();
        for (pr, name, made) in made {
            let worktree = match made {
                Ok(worktree) => worktree,
                Err(err) => {
                    errors.push(format!(
                        "PR #{}'s branch {} wasn't checked out: {err}",
                        pr.number, pr.branch
                    ));
                    continue;
                }
            };
            match task.agents.iter_mut().find(|agent| agent.name == name) {
                Some(agent) => agent.worktree = worktree,
                // No session: a Claude opened there starts a new one, told to read its brief.
                None => task.agents.push(task::TaskAgent {
                    name,
                    repo: pr.local.clone(),
                    branch: pr.branch.clone(),
                    worktree,
                    ..Default::default()
                }),
            }
            if !repos.contains(&pr.local) {
                repos.push(pr.local);
            }
        }
        for repo in repos {
            self.load_worktrees(repo, cx);
        }
        self.refresh_task_views(id, cx);
        self.refresh_task_panels(id, window, cx);
        self.write_task_status(cx);
        if !errors.is_empty() {
            return self.agents_failed(id, errors.join("\n"), cx);
        }
        match then {
            AfterCheckout::Lead => self.open_lead(id, window, cx),
            AfterCheckout::Run => self.run_task(id, window, cx),
        }
    }

    /// Focuses task `id`'s panel, or opens one to the right of the focused panel.
    pub fn open_task(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &TaskView, _: &App| view.task().is_some_and(|task| task.id == id);
        if let Some((panel, _)) = self.focus_open(PanelType::Task, matches, window, cx) {
            return Some(panel);
        }
        let task = self.tasks.iter().find(|task| task.id == id)?.clone();
        let dir = self.task_dir(id)?;
        if self.at_limit(&[PanelType::Task], "task panels", cx) {
            return None;
        }
        let view = cx.new(|cx| TaskView::with_task(task, dir.clone(), cx));
        self.subscribe_task_view(&view, window, cx);
        let panel = self.add_panel(PanelType::Task, "Overview".into(), dir, view, window, cx);
        // Where it is (working, paused, ...) from the start.
        self.refresh_task_views(id, cx);
        Some(panel)
    }

    /// "Finish task…" from outside the Task panel (a canvas task node's menu): opens task
    /// `id`'s panel with its finish confirm shown, as its own "⋮" menu does.
    pub fn start_finish_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.open_task(id, window, cx) else {
            return;
        };
        let Some(view) = self.panel(panel).map(|panel| panel.view.clone()) else {
            return;
        };
        if let Ok(view) = view.downcast::<TaskView>() {
            view.update(cx, |view, cx| {
                if view.finishing().is_none() {
                    view.start_finish(cx)
                }
            });
        }
    }

    /// "Edit" from outside the Task panel (a canvas task node's menu): opens task `id`'s panel
    /// with its edit form shown, as its own "⋮" menu does.
    pub fn start_edit_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.open_task(id, window, cx) else {
            return;
        };
        let Some(view) = self.panel(panel).map(|panel| panel.view.clone()) else {
            return;
        };
        if let Ok(view) = view.downcast::<TaskView>() {
            view.update(cx, |view, cx| view.edit(window, cx));
        }
    }

    /// `open_task` for a click in the Tasks list `list`: a Task panel right next to the list
    /// (`Layout::neighbours`) switches to task `id` instead of a new panel opening for each
    /// task clicked through. Not New task's form or a panel `busy` with its task, and not in a
    /// tab linked to a task or when `id` has its own tab: a task's tab keeps its own task, and
    /// `id`'s panel opens in its tab as `open_task` does.
    fn show_task_from_list(
        &mut self,
        list: &Entity<TaskListView>,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let shown = |panel: &Panel| {
            let view = panel.view.clone().downcast::<TaskView>().ok()?;
            view.read(cx).task().map(|task| task.id == id)
        };
        let open = self.panels.iter().any(|panel| shown(panel) == Some(true));
        let list = list.entity_id();
        let list_panel = self
            .panels
            .iter()
            .find(|panel| panel.view.entity_id() == list);
        let tab = list_panel.and_then(|panel| Some((panel.id, self.tab_of(panel.id)?)));
        let reuse = match tab {
            Some((list_panel, tab))
                if !open && self.tabs[tab].task.is_none() && self.task_tab(id).is_none() =>
            {
                let layout = self.tabs[tab].layout.as_ref()?;
                layout.neighbours(list_panel).into_iter().find(|neighbour| {
                    self.panel(*neighbour).is_some_and(|panel| {
                        let view = panel.view.clone().downcast::<TaskView>().ok();
                        let busy = view.is_some_and(|view| view.read(cx).busy());
                        shown(panel).is_some() && !busy
                    })
                })
            }
            _ => None,
        };
        let Some(panel) = reuse else {
            return self.open_task(id, window, cx);
        };
        let task = self.tasks.iter().find(|task| task.id == id)?.clone();
        let dir = self.task_dir(id)?;
        // A new view rather than switching the old one: no per-task state (expanded plan rows,
        // live lines, errors) carries over, and the old view's subscriptions go with it.
        let view = cx.new(|cx| TaskView::with_task(task, dir.clone(), cx));
        self.subscribe_task_view(&view, window, cx);
        // Focused, as a newly opened one would be.
        self.replace_view(
            panel,
            PanelType::Task,
            "Overview",
            dir,
            view,
            true,
            window,
            cx,
        );
        self.set_active_panel(panel);
        self.refresh_task_views(id, cx);
        Some(panel)
    }

    fn subscribe_task_view(
        &mut self,
        view: &Entity<TaskView>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let statuses = self.pr_statuses.clone();
        view.update(cx, |view, cx| view.set_pr_statuses(statuses, cx));
        let actions = self.pr_actions.clone();
        view.update(cx, |view, cx| view.set_pr_actions(actions, cx));
        let updates = self.stack_updates.clone();
        view.update(cx, |view, cx| view.set_stack_updates(updates, cx));
        let counts = self.diff_counts.clone();
        view.update(cx, |view, cx| view.set_diff_counts(counts, cx));
        cx.subscribe(view, |this, _, event: &RunPrAction, cx| {
            this.run_pr_action(&event.0, event.1, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &RunFix, window, cx| {
            let fix = &event.fix;
            this.open_agent(fix.label, &fix.command, event.worktree.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &StartTask, window, cx| {
            this.start_task(view.clone(), event.0.clone(), window, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, _: &FindPr, window, cx| {
            this.open_pr_search(view, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &PickedPrs, _, cx| {
            this.pick_prs(view.clone(), &event.0, cx);
            // Continued in a task: tracked too, a stack's PRs joining into one row by their bases.
            for hit in &event.0 {
                this.track_prs(vec![tracked_prs::TrackedPr::from_hit(hit)], cx);
            }
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &OpenLead, window, cx| {
            this.start_or_confirm(&event.0, false, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &RunTask, window, cx| {
            this.start_or_confirm(&event.0, true, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &RunChain, window, cx| {
            this.run_chain(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &StopChain, _, cx| {
            this.stop_chain(&event.0, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &JoinChain, _, cx| {
            this.add_to_chain(&event.task, &event.after, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &ShowTask, window, cx| {
            let from = this.canvas_opener(view.entity_id(), None);
            this.show_task(&event.0, from, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &OpenChain, window, cx| {
            this.open_chain(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &AcceptTask, _, cx| {
            this.accept_task(&event.0, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &DiscardTask, window, cx| {
            this.delete_task(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &EditTask, _, cx| {
            this.edit_task(view.clone(), event, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &StartAgents, window, cx| {
            let agents = event.agents.clone();
            let _ = this.start_agents(&event.task, agents, None, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &DiscardPlan, _, cx| {
            if let Some(task) = this.tasks.iter_mut().find(|task| task.id == event.0) {
                task.plan = None;
                task.start_error = None;
            }
            this.refresh_task_views(&event.0, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &FocusAgent, window, cx| {
            this.focus_agent(&event.0, window, cx)
        })
        .detach();
        cx.subscribe(view, |this, _, event: &AnswerClaude, cx| {
            this.answer_claude(&event.0, &event.1, cx)
        })
        .detach();
        cx.subscribe_in(
            view,
            window,
            |this, _, event: &OpenInWorktree, window, cx| {
                this.open_new_panel(event.1, event.0.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &OpenPr, window, cx| {
            this.show_pr(event, view.entity_id(), window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &SplitPr, window, cx| {
            this.open_split(event.0.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &OpenTaskDiff, window, cx| {
            this.open_task_diff(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(
            view,
            window,
            |this, _, event: &OpenTaskReview, window, cx| {
                this.open_task_review(&event.0, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(
            view,
            window,
            |this, _, event: &WalkMeThrough, window, cx| {
                this.generate_walkthrough(&event.0, window, cx);
            },
        )
        .detach();
        cx.subscribe(view, |this, _, event: &StopWalkthrough, cx| {
            this.stop_walkthrough(&event.0, cx);
        })
        .detach();
        cx.subscribe_in(
            view,
            window,
            |this, _, event: &OpenWalkthrough, window, cx| {
                this.open_walkthrough(&event.0, window, cx);
            },
        )
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &OpenInTab, window, cx| {
            this.open_task_in_tab(&event.0, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, event: &StartFinish, _, cx| {
            this.check_finish(view.clone(), &event.0, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &FinishTask, window, cx| {
            // All its agents' worktrees go.
            let remove: Vec<PathBuf> = (this.tasks.iter().filter(|task| task.id == event.task))
                .flat_map(|task| task.agents.iter().map(|agent| agent.worktree.clone()))
                .collect();
            let ids = [event.task.clone()];
            this.finish_tasks(&ids, &remove, event.delete_branches, window, cx)
        })
        .detach();
        cx.subscribe_in(
            view,
            window,
            |this, _, event: &StartFinishChain, window, cx| {
                this.start_finish_chain(&event.0, window, cx)
            },
        )
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &DeleteTask, window, cx| {
            this.confirm_delete_task(&event.0, window, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &ArchiveTask, window, cx| {
            this.archive_task(&event.0, window, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &UnarchiveTask, _, cx| {
            this.unarchive_task(&event.0, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &PauseTask, _, cx| {
            this.pause_task(&event.0, cx)
        })
        .detach();
        cx.subscribe_in(view, window, |this, _, event: &ResumeTask, _, cx| {
            this.resume_task(&event.0, cx)
        })
        .detach();
    }

    /// Checks (in the background) what removing task `id`'s agents' worktrees would lose, for
    /// the finish confirm in `view`.
    fn check_finish(&mut self, view: Entity<TaskView>, id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let agents = task.agents.clone();
        let rows = cx.background_spawn(async move {
            let rows = agents.into_iter().map(|agent| FinishRow {
                loss: match agent_worktree(&agent) {
                    Some(worktree) => git::worktree_loss(&worktree),
                    None => Err("its worktree is gone already".to_string()),
                },
                place: repo_branch(&agent.repo, &agent.branch),
                name: agent.name,
            });
            rows.collect::<Vec<_>>()
        });
        cx.spawn(async move |_, cx| {
            let rows = rows.await;
            let _ = view.update(cx, |view, cx| view.show_finish(rows, cx));
        })
        .detach();
    }

    /// Finishes tasks `ids` (one, or a chain's): closes their agents' panels and their lead,
    /// diff and review panels, marks them done, and removes the agents' worktrees in `remove`
    /// (and their branches if `delete_branches`) in the background. Their own panels stay, to
    /// delete them from.
    fn finish_tasks(
        &mut self,
        ids: &[String],
        remove: &[PathBuf],
        delete_branches: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let tasks: Vec<(task::Task, PathBuf)> = (ids.iter())
            .filter_map(|id| {
                let task = self.tasks.iter().find(|task| task.id == *id)?.clone();
                Some((task, self.task_dir(id)?))
            })
            .collect();
        // First, so what runs in them (Claude) stops before its folder goes.
        let mut closing: Vec<PanelId> = Vec::new();
        for (task, dir) in &tasks {
            closing.extend((task.agents.iter()).flat_map(|agent| self.panels_in(&agent.worktree)));
            closing.extend(
                (self.panels.iter())
                    .filter(|panel| panel.dir == *dir && panel.kind != PanelType::Task)
                    .map(|panel| panel.id),
            );
        }
        // All done first: their leads aren't told their agents stopped, and none of them is
        // run as the others get done.
        for (done, _) in &tasks {
            if let Some(task) = self.tasks.iter_mut().find(|task| task.id == done.id) {
                task.done = true;
                task.plan = None;
            }
            self.lead_notes.remove(&done.id);
        }
        for panel in closing {
            self.close_panel(panel, window, cx);
        }
        // Their dependents can go on.
        self.run_unblocked(window, cx);
        self.refresh_all_task_views(cx);
        for (task, _) in &tasks {
            self.offer_close_task_tab(&task.id, window, cx);
        }
        let agents: Vec<task::TaskAgent> = (tasks.into_iter())
            .flat_map(|(task, _)| task.agents)
            .filter(|agent| remove.contains(&agent.worktree))
            .collect();
        let removed = cx.background_spawn(async move {
            // Agents whose worktree is gone already are skipped.
            let results = agents.into_iter().filter_map(|agent| {
                let worktree = agent_worktree(&agent)?;
                let removed = git::remove_worktree(&agent.repo, &worktree, delete_branches);
                let removed = removed.map_err(|err| {
                    format!(
                        "Failed to remove worktree {}: {err}",
                        worktree.path.display()
                    )
                });
                Some((agent.repo, removed))
            });
            results.collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let removed = removed.await;
            let _ = this.update(cx, |this, cx| {
                for (root, result) in removed {
                    if let Err(err) = result {
                        this.report(Level::Error, err, cx);
                    }
                    this.load_worktrees(root, cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Whether the chain task `id` is in can be finished at once (`task::chain_finishes`):
    /// "Finish chain…" is offered.
    pub fn chain_finishes(&self, id: &str) -> bool {
        let states: Vec<TaskState> = (task::linked_chain(id, &self.tasks).iter())
            .filter_map(|id| self.task_state(id))
            .collect();
        task::chain_finishes(&states)
    }

    /// "Finish chain…" of task `id`: the confirm for finishing the chain it's in, its tasks
    /// dependencies first (`start_finish_tasks`). In canvas mode a node right of the chain's
    /// task nodes, laid out again as a column; else a panel next to its Chain panel.
    pub fn start_finish_chain(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.chain_finishes(id) {
            return;
        }
        let chain = task::linked_chain(id, &self.tasks);
        let view = self.finish_confirm(Some(id), &chain, window, cx);
        // A workspace-level panel, as the Chain panel.
        let dir = self.own_dir().unwrap_or_else(|| self.root().to_path_buf());
        let title = "Finish chain".to_string();
        if self.canvas_mode() {
            let Some(top) = self.canvas_lay_out_chain(id, cx) else {
                return;
            };
            self.canvas_open_from(top, |ws| {
                ws.add_panel(PanelType::FinishChain, title, dir, view, window, cx);
            });
            // Its node grows the top task's frame: the chain laid out again around it.
            self.canvas_lay_out_chain(id, cx);
        } else {
            self.open_chain_panel(id, window, cx);
            self.add_panel(PanelType::FinishChain, title, dir, view, window, cx);
        }
    }

    /// The Tasks panel's bulk Finish: the "Finish chain…" confirm over tasks `ids`, opened as
    /// a panel where a new one goes.
    pub fn start_finish_tasks(
        &mut self,
        ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ids.is_empty() {
            return;
        }
        let view = self.finish_confirm(None, ids, window, cx);
        let dir = self.own_dir().unwrap_or_else(|| self.root().to_path_buf());
        self.add_panel(
            PanelType::FinishChain,
            "Finish tasks".into(),
            dir,
            view,
            window,
            cx,
        );
    }

    /// The finish confirm's view (one at a time) listing tasks `ids` with their agents'
    /// worktrees (what removing each would lose checked in the background), its Confirm and
    /// Cancel handled; `chain`: the task whose chain it is, for "Finish chain…".
    fn finish_confirm(
        &mut self,
        chain: Option<&str>,
        ids: &[String],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FinishChainView> {
        let tasks: Vec<task::Task> = (ids.iter())
            .filter_map(|id| self.tasks.iter().find(|task| task.id == *id).cloned())
            .collect();
        let rows: Vec<ChainTask> = (tasks.iter())
            .map(|task| ChainTask {
                id: task.id.clone(),
                title: task.title.clone(),
                state: self.task_state_of(task),
                worktrees: (task.agents.iter())
                    .map(|agent| ChainWorktree {
                        worktree: agent.worktree.clone(),
                        name: agent.name.clone(),
                        place: repo_branch(&agent.repo, &agent.branch),
                        loss: None,
                        remove: true,
                    })
                    .collect(),
            })
            .collect();
        let agents: Vec<task::TaskAgent> = (tasks.iter().zip(&rows))
            .filter(|(_, row)| row.finishes())
            .flat_map(|(task, _)| task.agents.clone())
            .collect();
        // One confirm at a time.
        self.close_finish_chain(window, cx);
        let chain = chain.map(str::to_string);
        let view = cx.new(|cx| FinishChainView::new(chain, rows, cx));
        let check = cx.background_spawn(async move {
            (agents.into_iter())
                .map(|agent| {
                    let loss = match agent_worktree(&agent) {
                        Some(worktree) => git::worktree_loss(&worktree),
                        None => Err("its worktree is gone already".to_string()),
                    };
                    (agent.worktree, loss)
                })
                .collect::<Vec<_>>()
        });
        let shown = view.downgrade();
        cx.spawn(async move |_, cx| {
            let losses = check.await;
            let _ = shown.update(cx, |view, cx| view.set_losses(losses, cx));
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &ConfirmFinishChain, window, cx| this.finish_chain(event, window, cx),
        )
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, _: &CancelFinishChain, window, cx| this.close_finish_chain(window, cx),
        )
        .detach();
        view
    }

    /// The finish confirm's "Finish N tasks": finishes the tasks it lists that can still be,
    /// removing the worktrees ticked, then closes it. For "Finish chain…", a queued run of the
    /// chain stops first, so none of its tasks starts as the others are finished.
    fn finish_chain(
        &mut self,
        event: &ConfirmFinishChain,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A list of tasks leaves queued runs as they are, as Finish task… does.
        if let Some(first) = &event.chain {
            let chain = task::linked_chain(first, &self.tasks);
            for task in self
                .tasks
                .iter_mut()
                .filter(|task| chain.contains(&task.id))
            {
                task.chained = false;
            }
        }
        let ids: Vec<String> = (event.tasks.iter())
            .filter(|id| self.task_state(id).is_some_and(task::can_finish))
            .cloned()
            .collect();
        self.finish_tasks(&ids, &event.remove, event.delete_branches, window, cx);
        self.close_finish_chain(window, cx);
    }

    /// Closes the "Finish chain…" confirm, if open.
    fn close_finish_chain(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open: Vec<PanelId> = (self.panels.iter())
            .filter(|panel| panel.kind == PanelType::FinishChain)
            .map(|panel| panel.id)
            .collect();
        for id in open {
            self.remove_panel(id, window, cx);
        }
    }

    /// Asks, then deletes task `id` (see `delete_task`).
    fn confirm_delete_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let title = format!("Delete task {id}?");
        let detail = "Its folder is deleted, with the files added to it and the agents' briefs, \
            and its panels close. Its agents' branches stay.";
        let id = id.to_string();
        confirm(
            &title,
            detail,
            "Delete",
            window,
            cx,
            move |this, window, cx| this.delete_task(&id, window, cx),
        );
    }

    /// Adds a task an agent proposed (`id` generated when empty), for the user to accept or
    /// discard in the Tasks panel; its id, or what's wrong with it.
    pub fn propose_task(
        &mut self,
        id: &str,
        summary: &str,
        links: &str,
        cx: &mut Context<Self>,
    ) -> Result<String, String> {
        let taken: Vec<&str> = self.tasks.iter().map(|task| task.id.as_str()).collect();
        let mut task = task::Task::new(id, "", summary, links, &taken)?;
        task.stage = task::Stage::Proposed;
        let id = task.id.clone();
        self.tasks.push(task);
        self.write_task_status(cx);
        cx.notify();
        Ok(id)
    }

    /// Sets task `id`'s dependencies to the ones of `depends_on` that are tasks of the
    /// workspace; refused (unchanged) when that makes a cycle.
    fn set_depends_on(&mut self, id: &str, depends_on: &[String]) -> Result<(), String> {
        let known: Vec<String> = (depends_on.iter())
            .filter(|dep| self.tasks.iter().any(|task| task.id == **dep))
            .cloned()
            .collect();
        task::check_depends_on(id, &known, &self.tasks)?;
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.depends_on = known;
        }
        Ok(())
    }

    /// Adds a task the workspace Claude proposed (`propose_task`); one whose id is taken gets
    /// another.
    fn add_proposal(
        &mut self,
        proposal: Result<task_mcp::Proposal, String>,
        cx: &mut Context<Self>,
    ) {
        let added = proposal.and_then(|proposal| {
            let links = proposal.links.join("\n");
            let id = self
                .propose_task(&proposal.id, &proposal.summary, &links, cx)
                .or_else(|_| self.propose_task("", &proposal.summary, &links, cx))?;
            Ok((id, proposal.depends_on))
        });
        let err = match added {
            Ok((id, depends_on)) => match self.set_depends_on(&id, &depends_on) {
                Ok(()) => return,
                Err(err) => format!("Proposed task {id} was added without its dependencies: {err}"),
            },
            Err(err) => format!("A proposed task wasn't added: {err}"),
        };
        self.report(Level::Warning, err, cx);
    }

    /// Changes task `id`'s title, summary, links (one per line) and dependencies, unless it's
    /// started (its lead and agents work from what it was): the Task panel's Edit and the
    /// workspace Claude's `update_task`. Whether it was queued by it (`queue_if_joining`).
    fn change_task(
        &mut self,
        id: &str,
        title: &str,
        summary: &str,
        links: &str,
        depends_on: &[String],
    ) -> Result<bool, String> {
        let started = (self.tasks.iter())
            .find(|task| task.id == id)
            .is_none_or(|task| task.stage == task::Stage::Started);
        if started {
            return Err("The task was started; it can't be changed anymore.".to_string());
        }
        self.set_depends_on(id, depends_on)?;
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.edit(title, summary, links)?;
        }
        Ok(self.queue_if_joining(id))
    }

    /// Queues to-do task `id` (`chained`) when it waits on a running chain's task
    /// (`task::joins_chain`), so it runs by itself once that's done. Whether it was newly queued.
    fn queue_if_joining(&mut self, id: &str) -> bool {
        let joins = (self.tasks.iter())
            .find(|task| task.id == id)
            .is_some_and(|task| !task.chained && task::joins_chain(task, &self.tasks));
        if joins && let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.chained = true;
        }
        joins
    }

    /// Add to chain… from outside the Task panel (the canvas, the Tasks panel): opens task
    /// `id`'s panel with its picker shown.
    pub fn start_add_to_chain(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panel) = self.open_task(id, window, cx) else {
            return;
        };
        let Some(view) = self.panel(panel).map(|panel| panel.view.clone()) else {
            return;
        };
        if let Ok(view) = view.downcast::<TaskView>() {
            view.update(cx, |view, cx| view.start_add_to_chain(cx));
        }
    }

    /// Makes task `id` run after task `after` (Add to chain…'s pick): `after` added to what it
    /// depends on, and queued when `after` is started or queued (`queue_if_joining`); else
    /// it only waits on it, as said in the status bar.
    pub fn add_to_chain(&mut self, id: &str, after: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let mut depends_on = task.depends_on.clone();
        if !depends_on.iter().any(|dep| dep == after) {
            depends_on.push(after.to_string());
        }
        if let Err(err) = self.set_depends_on(id, &depends_on) {
            self.report(
                Level::Warning,
                format!("Task {id} isn't added to the chain: {err}"),
                cx,
            );
            return;
        }
        let waits =
            (self.tasks.iter()).any(|task| task.id == id && task::is_blocked(task, &self.tasks));
        if !self.queue_if_joining(id) && waits {
            let msg = format!(
                "Task {id} now waits on {after}, which isn't running: Run chain on {id} runs \
                them in order."
            );
            self.report(Level::Info, msg, cx);
        }
        self.refresh_all_task_views(cx);
        self.refresh_chain_views(cx);
        cx.notify();
    }

    /// Changes task `event.task` as edited in `view`, unless it's started (its lead and agents
    /// work from what it was); `view` shows it again, or why it wasn't changed.
    fn edit_task(&mut self, view: Entity<TaskView>, event: &EditTask, cx: &mut Context<Self>) {
        let edited = self.change_task(
            &event.task,
            &event.title,
            &event.summary,
            &event.links,
            &event.depends_on,
        );
        match edited {
            Ok(_) => {
                view.update(cx, |view, cx| view.stop_editing(cx));
                self.refresh_all_task_views(cx);
            }
            Err(err) => view.update(cx, |view, cx| view.set_error(err, cx)),
        }
    }

    /// Does `action` (`TaskAction::of`) on task `id`, as the Task panel's button or menu row
    /// for it does: the Tasks panel's rows and the canvas' task nodes and quick list.
    pub fn do_task_action(
        &mut self,
        id: &str,
        action: TaskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            TaskAction::Accept => self.accept_task(id, cx),
            TaskAction::Discard => self.delete_task(id, window, cx),
            TaskAction::Start => self.start_or_confirm(id, false, window, cx),
            TaskAction::Run => self.start_or_confirm(id, true, window, cx),
            TaskAction::RunChain => self.run_chain(id, window, cx),
            TaskAction::StopChain => self.stop_chain(id, cx),
            TaskAction::AddToChain => self.start_add_to_chain(id, window, cx),
            TaskAction::Pause => self.pause_task(id, cx),
            TaskAction::Resume => self.resume_task(id, cx),
            TaskAction::Edit => self.start_edit_task(id, window, cx),
            TaskAction::Finish => self.start_finish_task(id, window, cx),
            TaskAction::FinishChain => self.start_finish_chain(id, window, cx),
            TaskAction::Archive => self.archive_task(id, window, cx),
            TaskAction::Unarchive => self.unarchive_task(id, cx),
            TaskAction::Delete => self.confirm_delete_task(id, window, cx),
        }
    }

    /// The Tasks panel's bulk `action` on tasks `ids`: each one it applies to, as
    /// `do_task_action` does it; Finish as one confirm over them all (`start_finish_tasks`),
    /// Archive skipping those unfinished tasks depend on, said once in the status bar.
    pub fn do_tasks(
        &mut self,
        ids: &[String],
        action: TaskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let applies = |ws: &Self, id: &String| {
            let Some(task) = ws.tasks.iter().find(|task| task.id == *id) else {
                return false;
            };
            TaskAction::of(task, ws.task_state_of(task), false).contains(&action)
        };
        let ids: Vec<String> = ids.iter().filter(|id| applies(self, id)).cloned().collect();
        match action {
            TaskAction::Finish => self.start_finish_tasks(&ids, window, cx),
            TaskAction::Archive => {
                // Checked before any is archived: as each row's Archive says, whatever order
                // they're in.
                let (refused, archived): (Vec<String>, Vec<String>) = (ids.into_iter())
                    .partition(|id| !task::unfinished_dependents(id, &self.tasks).is_empty());
                for id in &archived {
                    self.archive_task(id, window, cx);
                }
                if !refused.is_empty() {
                    let msg = format!(
                        "{} not archived: unfinished tasks depend on them ({}).",
                        refused.len(),
                        refused.join(", ")
                    );
                    self.report(Level::Warning, msg, cx);
                }
            }
            action => {
                for id in &ids {
                    self.do_task_action(id, action, window, cx);
                }
            }
        }
    }

    /// Makes proposed task `id` a task to do.
    pub fn accept_task(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id)
            && task.stage == task::Stage::Proposed
        {
            task.stage = task::Stage::Todo;
            self.refresh_task_views(id, cx);
        }
    }

    /// Archives task `id` (`task::can_archive`): out of the lists and off the canvas, until
    /// unarchived. Refused, said in the status bar, while unfinished tasks depend on it.
    pub fn archive_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        if !task::can_archive(self.task_state_of(task)) {
            return;
        }
        let waiting = task::unfinished_dependents(id, &self.tasks);
        if !waiting.is_empty() {
            let msg = format!(
                "Task {id} isn't archived: tasks depend on it ({}).",
                waiting.join(", ")
            );
            self.report(Level::Warning, msg, cx);
            return;
        }
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.archived = true;
            // Not run by Run chain anymore.
            task.chained = false;
        }
        let item = crate::canvas::Item::Task { id: id.to_string() };
        if self.canvas().contains(&item) {
            self.canvas_remove(&item, window, cx);
        }
        // What depends on it, or it on, can be archived now or not anymore.
        self.refresh_all_task_views(cx);
    }

    /// Brings archived task `id` back, in the state it had.
    pub fn unarchive_task(&mut self, id: &str, cx: &mut Context<Self>) {
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id)
            && task.archived
        {
            task.archived = false;
            self.refresh_all_task_views(cx);
        }
    }

    /// Deletes task `id`: its panels close, its folder is deleted in the background.
    pub fn delete_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.task_dir(id) else {
            return;
        };
        for panel in self.panels_in(&dir) {
            self.remove_panel(panel, window, cx);
        }
        // Off the canvas, focus going on as on Remove.
        let item = crate::canvas::Item::Task { id: id.to_string() };
        if self.canvas().contains(&item) {
            self.canvas_remove(&item, window, cx);
        }
        self.tasks.retain(|task| task.id != id);
        for task in &mut self.tasks {
            task.depends_on.retain(|dep| dep != id);
        }
        self.lead_notes.remove(id);
        self.progress.remove(id);
        self.status_written.remove(&dir.join(task_mcp::STATUS_FILE));
        self.offer_close_task_tab(id, window, cx);
        cx.background_spawn(async move { std::fs::remove_dir_all(dir) })
            .detach();
        // Its dependents may not wait anymore.
        self.refresh_all_task_views(cx);
        // Its chain's panels, also when no task is left to refresh them.
        self.refresh_chain_views(cx);
        cx.notify();
    }

    /// Focuses task `id`'s review panel, or opens one to the right of the focused panel.
    pub fn open_task_review(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &TaskReviewView, _: &App| view.task() == id;
        if let Some((panel, _)) = self.focus_open(PanelType::TaskReview, matches, window, cx) {
            return Some(panel);
        }
        let dir = self.task_dir(id)?;
        if !self.tasks.iter().any(|task| task.id == id)
            || self.at_limit(&[PanelType::TaskReview], "task review panels", cx)
        {
            return None;
        }
        let view = cx.new(|cx| TaskReviewView::new(id.to_string(), cx));
        cx.subscribe_in(&view, window, |this, view, event: &SendAll, window, cx| {
            this.send_task_review(view, event.to_lead, window, cx)
        })
        .detach();
        // In the task's folder, so the sidebar lists it with the task.
        let panel = self.add_panel(
            PanelType::TaskReview,
            "Task review".into(),
            dir,
            view,
            window,
            cx,
        );
        self.refresh_task_panels(id, window, cx);
        Some(panel)
    }

    /// Sends the comments of every section of task review `view` that has some: each to its
    /// worktree's agent, or (`to_lead`) all in one message to the task's lead. Sent comments
    /// leave the review, as when sent from a worktree's own review.
    fn send_task_review(
        &mut self,
        view: &Entity<TaskReviewView>,
        to_lead: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = view.read(cx).task().to_string();
        // (agent, repo folder name, branch, worktree, view, message)
        let sections: Vec<_> = view
            .read(cx)
            .sections()
            .iter()
            .filter_map(|section| {
                let review = section.review.read(cx).review().read(cx);
                review.has_content().then(|| {
                    (
                        section.name.clone(),
                        folder_name(&section.repo),
                        section.branch.clone(),
                        section.worktree.clone(),
                        section.review.clone(),
                        review.message(),
                    )
                })
            })
            .collect();
        if to_lead {
            let Some(dir) = self.task_dir(&task) else {
                return;
            };
            let text = sections
                .iter()
                .map(|(name, repo, branch, worktree, _, message)| {
                    format!(
                        "Review of agent {name}'s work (repo {repo}, branch `{branch}`, \
                        worktree {}):\n\n{message}",
                        worktree.display()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n\n");
            if self.send_text(&text, false, Some(&dir), window, cx) {
                for (_, _, _, _, review, _) in sections {
                    review.update(cx, |review, cx| review.sent(cx));
                }
            }
            return;
        }
        for (_, _, _, worktree, review, message) in sections {
            if self.send_text(&message, false, Some(&worktree), window, cx) {
                review.update(cx, |review, cx| review.sent(cx));
            }
        }
    }

    /// Focuses the pull request panel of the branch in folder `dir` (a worktree), or opens one
    /// to the right of the focused panel. A task agent's starts with its task's title and the
    /// agent's summary.
    pub fn open_pr(
        &mut self,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &PrView, _: &App| view.dir() == dir;
        if let Some((panel, _)) = self.focus_open(PanelType::PullRequest, matches, window, cx) {
            return Some(panel);
        }
        if self.at_limit(&[PanelType::PullRequest], "pull request panels", cx) {
            return None;
        }
        let gh = self.gh_program.clone();
        let claude = PathBuf::from(&self.claude_program);
        let view = cx.new(|cx| PrView::new(dir.clone(), gh, claude, cx));
        let place = self.worktree_place(&dir, cx);
        view.update(cx, |view, cx| view.set_place(place, cx));
        let agent = self.tasks.iter().find_map(|task| {
            let agent = task.agents.iter().find(|agent| agent.worktree == dir)?;
            Some((task.title.clone(), agent.work_summary.clone()))
        });
        if let Some((title, body)) = agent {
            view.update(cx, |view, cx| view.set_prefill(title, body, cx));
        }
        if let Some(stack) = self.agent_stack(&dir) {
            view.update(cx, |view, cx| view.set_stack(true, stack, cx));
        }
        let on = self.stacked_on(&dir);
        view.update(cx, |view, cx| view.set_stacked_on(on, cx));
        let found = self.pr_statuses.read(cx).stack(&dir).cloned();
        view.update(cx, |view, cx| view.set_found_stack(found, cx));
        let updates = self.stack_updates.clone();
        view.update(cx, |view, cx| view.set_stack_updates(updates, cx));
        let (counts, base) = (self.diff_counts.clone(), self.agent_base(&dir).cloned());
        view.update(cx, |view, cx| view.set_diff_counts(counts, base, cx));
        cx.subscribe(&view, |this, view, _: &ChainLinked, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.chain_linked(&dir, cx);
            this.look_up_stack_again(&dir, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, view, event: &AskAgent, window, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.ask_agent(&dir, event.0.clone(), window, cx);
        })
        .detach();
        cx.subscribe(&view, |this, view, event: &Retargeted, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.retargeted(&dir, &event.0, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &OpenSplit, window, cx| {
            this.open_split(event.0.clone(), window, cx);
        })
        .detach();
        cx.subscribe(&view, |this, view, _: &StackLinked, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.stack_linked(&dir, cx);
        })
        .detach();
        cx.subscribe(&view, |this, view, event: &StackPushed, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.stack_pushed(&dir, &event.0, cx);
        })
        .detach();
        cx.subscribe(&view, |this, view, event: &PartPrFound, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.part_pr_found(&dir, &event.branch, event.pr.as_ref(), cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &RunInTerminal, window, cx| {
                let dir = view.read(cx).dir().to_path_buf();
                this.open_agent(&event.title, &event.command, dir, window, cx);
            },
        )
        .detach();
        cx.subscribe(&view, |this, _, event: &PrFailed, cx| {
            this.report(Level::Error, event.0.clone(), cx)
        })
        .detach();
        // The PRs it made are tracked (the sidebar's PRs section).
        cx.subscribe(&view, |this, view, event: &Created, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.track_branches(&dir, &event.0, cx);
        })
        .detach();
        // What the panel found (also after creating or updating one) is what the rows show.
        cx.subscribe(&view, |this, view, event: &PrFound, cx| {
            let dir = view.read(cx).dir().to_path_buf();
            this.pr_found(dir, event.0.as_ref(), cx);
        })
        .detach();
        let title = format!("PR · {}", folder_name(&dir));
        Some(self.add_panel(PanelType::PullRequest, title, dir, view, window, cx))
    }

    /// Keeps the PR (or none) of the branch checked out in `worktree`, as a PR panel found it.
    fn pr_found(&mut self, worktree: PathBuf, pr: Option<&PullRequest>, cx: &mut Context<Self>) {
        let status = match pr {
            Some(pr) => PrStatus::Pr(pr.clone()),
            None => PrStatus::NoPr,
        };
        self.pr_statuses
            .update(cx, |statuses, cx| statuses.set(worktree, status, cx));
    }

    /// Keeps the PR (or none) of the stack part on `branch` of the task agent in `worktree`, and
    /// saves it with the stack, so it's known before the next lookup.
    fn part_pr_found(
        &mut self,
        worktree: &Path,
        branch: &str,
        pr: Option<&PullRequest>,
        cx: &mut Context<Self>,
    ) {
        let status = match pr {
            Some(pr) => PrStatus::Pr(pr.clone()),
            None => PrStatus::NoPr,
        };
        self.pr_statuses.update(cx, |statuses, cx| {
            statuses.set_branch(worktree.to_path_buf(), branch.to_string(), status, cx)
        });
        let Some(Some(mut stack)) = self.agent_stack(worktree) else {
            return;
        };
        // By branch: the panel lists only the built parts.
        let Some(part) = stack.parts.iter_mut().find(|part| part.branch == branch) else {
            return;
        };
        let number = pr.map(|pr| pr.number);
        let url = pr.map_or(String::new(), |pr| pr.url.clone());
        if part.pr != number || part.url != url {
            part.pr = number;
            part.url = url;
            self.set_agent_stack(worktree, stack, cx);
        }
    }

    /// Saves that the stack of the task agent in `worktree` was linked on GitHub.
    fn stack_linked(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if let Some(Some(mut stack)) = self.agent_stack(worktree)
            && !stack.linked
        {
            stack.linked = true;
            self.set_agent_stack(worktree, stack, cx);
        }
        // Just linked: a stack lookup running meanwhile missed it.
        self.look_up_stack_again(worktree, cx);
    }

    /// Saves the stack parts just pushed (branch, commit) as their `pushed`, the lease of their
    /// next push.
    fn stack_pushed(
        &mut self,
        worktree: &Path,
        pushed: &[(String, String)],
        cx: &mut Context<Self>,
    ) {
        if let Some(Some(mut stack)) = self.agent_stack(worktree) {
            stack.set_pushed(pushed);
            self.set_agent_stack(worktree, stack, cx);
        }
    }

    /// Saves the branch the bottom PR of the task agent in `worktree` merges into now, as its
    /// stack's base.
    fn retargeted(&mut self, worktree: &Path, base: &str, cx: &mut Context<Self>) {
        if let Some(Some(mut stack)) = self.agent_stack(worktree) {
            stack.base = base.to_string();
            self.set_agent_stack(worktree, stack, cx);
        }
    }

    /// Runs `action` on the PRs of the task agent in `worktree` in the background (the Task and
    /// Chain panels' buttons), with what's known of it as its PR panel would be.
    pub fn run_pr_action(&mut self, worktree: &Path, action: Action, cx: &mut Context<Self>) {
        let Some((task, agent)) = self.tasks.iter().find_map(|task| {
            let agent = task.agents.iter().find(|a| a.worktree == worktree)?;
            Some((task, agent))
        }) else {
            return;
        };
        let job = pr_actions::Job {
            worktree: worktree.to_path_buf(),
            action,
            gh: self.gh_program.clone(),
            prefill: (task.title.clone(), agent.work_summary.clone()),
            stack: agent.stack.as_ref().map(Stack::built),
            on: self.stacked_on(worktree),
        };
        self.pr_actions
            .update(cx, |actions, cx| actions.start(job, cx));
    }

    /// Saves what an in-place PR action did as the PR panel's events are, and has an open PR
    /// panel on the worktree look its PRs up again.
    fn pr_action_finished(&mut self, event: &pr_actions::Finished, cx: &mut Context<Self>) {
        let (worktree, done) = (&event.worktree, &event.done);
        // The PRs it made or linked are tracked (the sidebar's PRs section).
        if event.action != Action::Retarget {
            let mut branches: Vec<String> = done.parts.iter().map(|(b, _)| b.clone()).collect();
            if done.pr.is_some() {
                let agent = (self.tasks.iter().flat_map(|task| &task.agents))
                    .find(|agent| agent.worktree == *worktree);
                branches.extend(agent.map(|agent| agent.branch.clone()));
            }
            self.track_branches(worktree, &branches, cx);
        }
        if !done.pushed.is_empty() {
            self.stack_pushed(worktree, &done.pushed, cx);
        }
        if let Some(pr) = &done.pr {
            self.pr_found(worktree.clone(), pr.as_ref(), cx);
        }
        for (branch, pr) in &done.parts {
            self.part_pr_found(worktree, branch, pr.as_ref(), cx);
        }
        if let Some(base) = &done.retargeted {
            self.retargeted(worktree, base, cx);
        }
        if done.stack_linked {
            self.stack_linked(worktree, cx);
        }
        if done.chain_linked {
            self.chain_linked(worktree, cx);
            self.look_up_stack_again(worktree, cx);
        }
        if let Some(error) = &event.error {
            self.report(Level::Error, error.clone(), cx);
        }
        let views: Vec<Entity<PrView>> = (self.panels.iter())
            .filter(|panel| &panel.dir == worktree)
            .filter_map(|panel| panel.view.clone().downcast::<PrView>().ok())
            .collect();
        for view in views {
            view.update(cx, |view, cx| view.check(cx));
        }
    }

    /// What the PRs of the task agent working in `worktree` are stacked on: the chain of its
    /// dependency's agent it started from (`TaskAgent::base`); `None` for any other.
    fn stacked_on(&self, worktree: &Path) -> Option<StackedOn> {
        let (task, agent) = self.tasks.iter().find_map(|task| {
            let agent = task
                .agents
                .iter()
                .find(|agent| agent.worktree == worktree)?;
            Some((task, agent))
        })?;
        let base = agent.base.as_ref()?;
        let chain = task::pr_chain(&self.tasks, &task.id, &agent.name);
        let own = agent.pr_branches().len();
        let mut below: Vec<String> = (chain.iter().take(chain.len().saturating_sub(own)))
            .map(|pr| pr.branch.clone())
            .collect();
        // The dependency's agent is gone (its task deleted): its branch is all that's known.
        if below.is_empty() {
            below.push(base.branch.clone());
        }
        Some(StackedOn {
            task: base.task.clone(),
            branch: below.last()?.clone(),
            below,
            linked: agent.chain_linked,
        })
    }

    /// The stacked PRs of the branch in `worktree`, with their status, as its stack button
    /// lists them (sidebar worktree heading, repo node): stacked on a dependency's PRs, the
    /// whole chain; else its split stack; else a stack found on GitHub its PR is in.
    pub fn stack_parts(&self, worktree: &Path, cx: &App) -> Vec<(StackPart, PrStatus)> {
        let statuses = self.pr_statuses.read(cx);
        let chain = self.pr_chain_of(worktree);
        if !chain.is_empty() {
            return (chain.iter())
                .map(|pr| {
                    (
                        pr_status::chain_part(pr),
                        pr_status::chain_status(statuses, pr),
                    )
                })
                .collect();
        }
        let Some(stack) = self.stack_of(worktree) else {
            return (statuses.stack(worktree).map(pr_status::found_parts)).unwrap_or_default();
        };
        (stack.built().parts.into_iter())
            .map(|part| {
                let status = statuses.get_branch(worktree, &part.branch);
                (part, status)
            })
            .collect()
    }

    /// The PRs of the chain the task agent in `worktree` is stacked on and its own, bottom first
    /// (`task::pr_chain`); empty for an agent not stacked on a dependency's.
    pub fn pr_chain_of(&self, worktree: &Path) -> Vec<task::ChainPr> {
        self.tasks
            .iter()
            .find_map(|task| {
                let agent = task
                    .agents
                    .iter()
                    .find(|agent| agent.worktree == worktree)?;
                agent.base.as_ref()?;
                Some(task::pr_chain(&self.tasks, &task.id, &agent.name))
            })
            .unwrap_or_default()
    }

    /// Shows each PR panel what its agent's PRs are stacked on, again: a stack in the chain
    /// changed, or it was linked.
    fn refresh_stacked_on(&mut self, cx: &mut Context<Self>) {
        let views: Vec<(Entity<PrView>, Option<StackedOn>)> = (self.panels.iter())
            .filter_map(|panel| panel.view.clone().downcast::<PrView>().ok())
            .map(|view| {
                let on = self.stacked_on(view.read(cx).dir());
                (view, on)
            })
            .collect();
        for (view, on) in views {
            view.update(cx, |view, cx| view.set_stacked_on(on, cx));
        }
    }

    /// Saves that the PRs of the task agent in `worktree` and of the chain it's stacked on were
    /// linked as one stack on GitHub.
    fn chain_linked(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let mut task_id = None;
        for task in &mut self.tasks {
            if let Some(agent) = task.agents.iter_mut().find(|a| a.worktree == worktree) {
                agent.chain_linked = true;
                task_id = Some(task.id.clone());
            }
        }
        if let Some(task_id) = task_id {
            self.refresh_stacked_on(cx);
            self.refresh_task_views(&task_id, cx);
        }
    }

    /// Shows a stack found on GitHub in its worktree's PR panels; takes what GitHub says of the
    /// stack a task agent's PR is in as its linked state (also
    /// linked on GitHub's website or with `gh stack` in a terminal, or unlinked there): its split
    /// stack's (`Stack::linked`), and the chain's it's stacked on (`TaskAgent::chain_linked`)
    /// when the dependency's PR is in the same stack.
    fn stack_found(&mut self, event: &StackFound, cx: &mut Context<Self>) {
        self.tracked_stack_found(event, cx);
        // The worktree's PR panels show it.
        if event.branch.is_none() {
            let views: Vec<Entity<PrView>> = (self.panels.iter())
                .filter(|panel| panel.dir == event.dir)
                .filter_map(|panel| panel.view.clone().downcast::<PrView>().ok())
                .collect();
            for view in views {
                let stack = event.stack.clone();
                view.update(cx, |view, cx| view.set_found_stack(stack, cx));
            }
        }
        let Some(stack) = &event.stack else {
            return;
        };
        let Some(linked) = stack.linked else {
            return;
        };
        let on = self.stacked_on(&event.dir);
        let Some(agent) = (self.tasks.iter_mut())
            .flat_map(|task| &mut task.agents)
            .find(|agent| agent.worktree == event.dir)
        else {
            return;
        };
        // Not the agent's PR: a branch of the repo looked up from its worktree (a dependency's).
        let branch = event.branch.as_ref().unwrap_or(&agent.branch);
        if !agent.pr_branches().contains(branch) {
            return;
        }
        let chain = on.is_some_and(|on| linked && stack.has(&on.branch));
        let chain_changed = agent.base.is_some() && agent.chain_linked != chain;
        if chain_changed {
            agent.chain_linked = chain;
        }
        let split = (agent.stack.clone()).filter(|split| split.linked != linked);
        if let Some(mut split) = split {
            split.linked = linked;
            self.set_agent_stack(&event.dir.clone(), split, cx);
        } else if chain_changed {
            let task_id = (self.tasks.iter())
                .find(|task| task.agents.iter().any(|agent| agent.worktree == event.dir))
                .map(|task| task.id.clone());
            self.refresh_stacked_on(cx);
            if let Some(task_id) = task_id {
                self.refresh_task_views(&task_id, cx);
            }
        }
    }

    /// Looks up again the stacks of the PRs of the task agent in `worktree` (its branch's, or its
    /// split stack's parts'): just linked by Plex, which a lookup running meanwhile missed.
    fn look_up_stack_again(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let Some(agent) = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| agent.worktree == worktree)
        else {
            return;
        };
        let parts: Vec<String> = match &agent.stack {
            Some(_) => agent.pr_branches(),
            None => Vec::new(),
        };
        self.pr_statuses.update(cx, |statuses, cx| {
            statuses.look_again(worktree, None, cx);
            for branch in &parts {
                statuses.look_again(worktree, Some(branch), cx);
            }
        });
    }

    /// The stacks of PR branches the workspace shows, to merge their base up
    /// (`stack_update::Plan`): each task chain from its top, bottom first, of tasks not finished
    /// (a split agent's own branch once: its parts are rebuilt), when it's more than one branch
    /// or a split; each PR task's stack (whose lower changes are also carried up); then the
    /// stacks found on GitHub that no task agent's branch is in.
    fn stack_plans(&self, cx: &App) -> Vec<Plan> {
        let statuses = self.pr_statuses.read(cx);
        let agent_of = |task_id: &str, name: &str| {
            let task = self
                .tasks
                .iter()
                .find(|task| task.id == task_id && !task.done)?;
            task.agents.iter().find(|agent| agent.name == name)
        };
        let mut plans: Vec<Plan> = Vec::new();
        for task in self.tasks.iter().filter(|task| !task.done) {
            for agent in &task.agents {
                let mut branches: Vec<PlanBranch> = Vec::new();
                for pr in task::pr_chain(&self.tasks, &task.id, &agent.name) {
                    let Some(agent) = agent_of(&pr.task, &pr.agent) else {
                        continue;
                    };
                    if branches
                        .last()
                        .is_some_and(|last| last.branch == agent.branch)
                    {
                        continue;
                    }
                    let split =
                        (agent.stack.clone()).filter(|split| !split.built().parts.is_empty());
                    branches.push(PlanBranch {
                        branch: agent.branch.clone(),
                        worktree: Some(agent.worktree.clone()),
                        agent: true,
                        split,
                        pr: None,
                    });
                }
                let Some(bottom) = branches.first() else {
                    continue;
                };
                // One branch: only once it has an open PR (as a tracked single PR's), to
                // update from its base; not for work no PR shows yet.
                let open_pr = (bottom.worktree.as_deref()).is_some_and(|worktree| {
                    matches!(statuses.get(worktree), PrStatus::Pr(pr) if pr.state == "OPEN")
                });
                if branches.len() < 2 && bottom.split.is_none() && !open_pr {
                    continue;
                }
                let base = match (
                    &bottom.split,
                    bottom.worktree.as_deref().map(|w| statuses.get(w)),
                ) {
                    (Some(split), _) => Some(split.base.clone()),
                    (None, Some(PrStatus::Pr(pr))) if pr.state == "OPEN" => {
                        Some(pr.base_ref_name.clone())
                    }
                    _ => None,
                };
                let repo = (self.tasks.iter().flat_map(|task| &task.agents))
                    .find(|agent| agent.branch == bottom.branch)
                    .map_or(agent.repo.clone(), |agent| agent.repo.clone());
                plans.push(Plan {
                    repo,
                    base,
                    branches,
                    task: None,
                });
            }
        }
        // A PR task's stacks (`task::pr_stacks`), each PR's branch its agent's.
        for task in self.tasks.iter().filter(|task| !task.done) {
            for stack in task::pr_stacks(&task.prs) {
                let branches: Vec<PlanBranch> = (stack.iter())
                    .map(|pr| {
                        let agent = (task.agents.iter())
                            .find(|agent| agent.repo == pr.local && agent.branch == pr.branch);
                        PlanBranch {
                            branch: pr.branch.clone(),
                            worktree: agent.map(|agent| agent.worktree.clone()),
                            agent: agent.is_some(),
                            split: None,
                            pr: Some(pr.number),
                        }
                    })
                    .collect();
                let base = (branches[0].worktree.as_deref())
                    .map(|worktree| statuses.get(worktree))
                    .and_then(|status| match status {
                        PrStatus::Pr(pr) if pr.state == "OPEN" => Some(pr.base_ref_name.clone()),
                        _ => None,
                    });
                plans.push(Plan {
                    repo: stack[0].local.clone(),
                    base,
                    branches,
                    task: Some(task.id.clone()),
                });
            }
        }
        // A dependency's chain is the bottom of its dependent's: only the longer one.
        let names = |plan: &Plan| -> Vec<String> {
            plan.branches
                .iter()
                .map(|branch| branch.branch.clone())
                .collect()
        };
        let all: Vec<Vec<String>> = plans.iter().map(names).collect();
        let mut seen = HashSet::new();
        plans.retain(|plan| {
            let mine = names(plan);
            let longer = all
                .iter()
                .any(|other| other.len() > mine.len() && other.starts_with(&mine));
            !longer && seen.insert(plan.key())
        });
        let agent_branches: HashSet<String> = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .flat_map(|agent| {
                agent
                    .pr_branches()
                    .into_iter()
                    .chain([agent.branch.clone()])
            })
            .collect();
        for repo in &self.repos {
            for worktree in repo.worktrees() {
                let Some(found) = statuses.stack(&worktree.path) else {
                    continue;
                };
                let open: Vec<_> = (found.prs.iter())
                    .filter(|pr| pr.pr.state == "OPEN")
                    .collect();
                if open.len() < 2 || open.iter().any(|pr| agent_branches.contains(&pr.branch)) {
                    continue;
                }
                let branches = (open.iter())
                    .map(|pr| PlanBranch {
                        branch: pr.branch.clone(),
                        worktree: (repo.worktrees().iter())
                            .find(|w| w.branch.as_deref() == Some(pr.branch.as_str()))
                            .map(|w| w.path.clone()),
                        agent: false,
                        split: None,
                        pr: Some(pr.pr.number),
                    })
                    .collect();
                let plan = Plan {
                    repo: repo.root().to_path_buf(),
                    base: Some(open[0].pr.base_ref_name.clone()),
                    branches,
                    task: None,
                };
                if seen.insert(plan.key()) {
                    plans.push(plan);
                }
            }
        }
        // The tracked PRs' (a single PR's too), unless the same stack is planned already.
        for row in &self.tracked_prs {
            if let Some(plan) = self.tracked_plan(row, cx)
                && seen.insert(plan.key())
            {
                plans.push(plan);
            }
        }
        plans
    }

    /// Shows the stack updates the stacks as they are now (`stack_plans`).
    fn refresh_stack_plans(&mut self, cx: &mut Context<Self>) {
        let plans = self.stack_plans(cx);
        self.stack_updates
            .update(cx, |updates, cx| updates.set_plans(plans, cx));
    }

    fn stack_update_event(
        &mut self,
        event: &StackUpdateEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            StackUpdateEvent::Confirm { key, from_base } => {
                self.confirm_stack_update(key, *from_base, window, cx)
            }
            StackUpdateEvent::AskAgent { worktree, prompt } => {
                self.ask_agent(worktree, prompt.clone(), window, cx)
            }
            StackUpdateEvent::OpenTerminal(dir) => {
                self.open_new_panel(PanelType::Terminal, dir.clone(), window, cx)
            }
            StackUpdateEvent::Rebuilt { worktree, stack } => {
                self.set_agent_stack(worktree, stack.clone(), cx)
            }
            // Which branches are behind origin's may have changed.
            StackUpdateEvent::Fetched => self
                .diff_counts
                .update(cx, |counts, cx| counts.refresh_all(cx)),
        }
    }

    /// Asks before merging the base (`from_base`) or each branch up stack `key`, saying what it
    /// will do; then runs it.
    fn confirm_stack_update(
        &mut self,
        key: &str,
        from_base: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((title, lines)) = self.stack_updates.read(cx).describe(key, from_base) else {
            return;
        };
        let steps: Vec<String> = lines.iter().map(|line| format!("• {line}")).collect();
        let detail = format!(
            "{}\n\nEach branch is pushed after its merge (never forced; a branch only here stays \
            here). A merge that conflicts is aborted and handed to the branch's task agent, else \
            the run stops there for you to merge it.",
            steps.join("\n")
        );
        let key = key.to_string();
        confirm(
            &format!("{title}?"),
            &detail,
            "Merge and push",
            window,
            cx,
            move |this, _, cx| {
                this.stack_updates
                    .update(cx, |updates, cx| updates.start(&key, from_base, cx))
            },
        );
    }

    /// Updates PR task `id`'s stacks (its lead's `propagate_stack`, no confirm: the lead asked):
    /// each branch merged into the one above, the base into the bottom first with `from_base`.
    pub fn propagate_stacks(&mut self, id: &str, from_base: bool, cx: &mut Context<Self>) {
        let keys: Vec<String> = (self.stack_updates.read(cx).plans().iter())
            .filter(|plan| plan.task.as_deref() == Some(id))
            .map(|plan| plan.key())
            .collect();
        if keys.is_empty() {
            let text = format!("Task {id}'s lead asked to update its stack, but it has none");
            self.report(Level::Warning, text, cx);
        }
        self.stack_updates.update(cx, |updates, cx| {
            for key in &keys {
                updates.start(key, from_base, cx);
            }
        });
    }

    /// Sends the task agent working in `worktree` follow-up work from the user (`prompt`), as
    /// the lead's `message_agent` does, in its own worktree.
    pub fn ask_agent(
        &mut self,
        worktree: &Path,
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((task_id, planned)) = self.tasks.iter().find_map(|task| {
            let agent = task
                .agents
                .iter()
                .find(|agent| agent.worktree == worktree)?;
            let planned = PlanAgent {
                repo: folder_name(&agent.repo),
                name: agent.name.clone(),
                prompt: prompt.clone(),
            };
            Some((task.id.clone(), planned))
        }) else {
            return;
        };
        if let Err(err) = self.start_agents(&task_id, vec![planned], Some(Sender::User), window, cx)
        {
            self.report(Level::Error, err, cx);
        }
    }

    /// `Some(stack)` (`None` before a split) of the task agent working in `worktree`; `None`
    /// when no task agent does: only task agents' branches are split into stacked PRs.
    fn agent_stack(&self, worktree: &Path) -> Option<Option<Stack>> {
        let agent = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| agent.worktree == worktree)?;
        Some(agent.stack.clone())
    }

    /// The stacked PRs of the task agent working in `worktree`, once split (for the sidebar).
    pub fn stack_of(&self, worktree: &Path) -> Option<Stack> {
        self.agent_stack(worktree).flatten()
    }

    /// Saves `stack` with the task agent working in `worktree` and shows it everywhere: the task
    /// panels, the worktree's PR and split panels; looks up its parts' PRs.
    fn set_agent_stack(&mut self, worktree: &Path, stack: Stack, cx: &mut Context<Self>) {
        let mut task_id = None;
        for task in &mut self.tasks {
            if let Some(agent) = task.agents.iter_mut().find(|a| a.worktree == worktree) {
                agent.stack = Some(stack.clone());
                task_id = Some(task.id.clone());
            }
        }
        let Some(task_id) = task_id else {
            return;
        };
        for panel in &self.panels {
            if panel.dir != worktree {
                continue;
            }
            if let Ok(view) = panel.view.clone().downcast::<PrView>() {
                let stack = Some(stack.clone());
                view.update(cx, |view, cx| view.set_stack(true, stack, cx));
            }
            if let Ok(view) = panel.view.clone().downcast::<SplitView>() {
                view.update(cx, |view, _| view.set_stack(Some(stack.clone())));
            }
        }
        self.pr_statuses.update(cx, |statuses, cx| {
            for part in &stack.built().parts {
                statuses.ensure_branch(worktree, &part.branch, cx);
            }
        });
        // Its dependents' PRs stack on its top part.
        self.refresh_stacked_on(cx);
        self.refresh_task_views(&task_id, cx);
        cx.notify();
    }

    /// Focuses the split panel of the task agent's branch in `worktree`, or opens one to the
    /// right of the focused panel (Claude Code sorts its hunks).
    pub fn open_split(
        &mut self,
        worktree: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let stack = self.agent_stack(&worktree)?;
        let matches = |view: &SplitView, _: &App| view.dir() == worktree;
        if let Some((panel, view)) = self.focus_open(PanelType::Split, matches, window, cx) {
            // Re-split: the branch may have changed since.
            view.update(cx, |view, cx| view.load(cx));
            return Some(panel);
        }
        let claude = PathBuf::from(&self.claude_program);
        // A dependent task's agent's bottom part merges into the dependency's PR branch.
        let base = self.stacked_on(&worktree).map(|on| on.branch);
        let view = cx.new(|cx| SplitView::new(worktree.clone(), stack, base, claude, cx));
        let place = self.worktree_place(&worktree, cx);
        view.update(cx, |view, cx| view.set_place(place, cx));
        cx.subscribe_in(&view, window, |this, _, event: &Split, window, cx| {
            this.set_agent_stack(&event.dir, event.stack.clone(), cx);
            this.open_pr(event.dir.clone(), window, cx);
        })
        .detach();
        cx.subscribe(&view, |this, _, event: &SplitFailed, cx| {
            this.report(Level::Error, event.0.clone(), cx)
        })
        .detach();
        let title = format!("Stack · {}", folder_name(&worktree));
        Some(self.add_panel(PanelType::Split, title, worktree, view, window, cx))
    }

    /// Focuses task `id`'s diff panel, or opens one to the right of the focused panel.
    pub fn open_task_diff(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &TaskDiffView, _: &App| view.task() == id;
        if let Some((panel, _)) = self.focus_open(PanelType::TaskDiff, matches, window, cx) {
            return Some(panel);
        }
        let dir = self.task_dir(id)?;
        if !self.tasks.iter().any(|task| task.id == id)
            || self.at_limit(&[PanelType::TaskDiff], "task diff panels", cx)
        {
            return None;
        }
        let view = cx.new(|cx| TaskDiffView::new(id.to_string(), cx));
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
        // In the task's folder, so the sidebar lists it with the task.
        let panel = self.add_panel(
            PanelType::TaskDiff,
            "Task diff".into(),
            dir,
            view,
            window,
            cx,
        );
        self.refresh_task_panels(id, window, cx);
        Some(panel)
    }

    /// Focuses `subject`'s walkthrough panel, or opens one to the right of the focused panel.
    pub fn open_walkthrough(
        &mut self,
        subject: &Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &WalkthroughView, _: &App| view.subject() == subject;
        if let Some((panel, _)) = self.focus_open(PanelType::Walkthrough, matches, window, cx) {
            return Some(panel);
        }
        let dir = self.walkthrough_dir(subject)?;
        if self.at_limit(&[PanelType::Walkthrough], "walkthrough panels", cx) {
            return None;
        }
        let view = cx.new(|cx| WalkthroughView::new(subject.clone(), cx));
        match subject {
            // Questions go to the task's lead.
            Subject::Task(_) => {
                self.forward_sends(&view, Some(dir.clone()), WalkthroughView::sent, window, cx)
            }
            // To the row's agent, started for them if none is open.
            Subject::Tracked(id) => {
                let id = id.clone();
                cx.subscribe_in(
                    &view,
                    window,
                    move |this, view, event: &SendText, window, cx| {
                        this.ask_tracked(&id, event.text.clone(), window, cx);
                        view.update(cx, WalkthroughView::sent);
                    },
                )
                .detach();
            }
        }
        cx.subscribe_in(&view, window, |this, _, event: &OpenFile, window, cx| {
            this.open_file(event.path.clone(), event.lines.clone(), window, cx);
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
        let shown = subject.clone();
        cx.subscribe(&view, move |this, _, event: &PageChanged, cx| {
            match &shown {
                Subject::Task(id) => {
                    if let Some(task) = this.tasks.iter_mut().find(|t| t.id == *id) {
                        task.walkthrough_page = event.0;
                    }
                }
                Subject::Tracked(id) => {
                    if let Some(row) = this.tracked_prs.iter_mut().find(|row| row.id() == *id) {
                        row.walkthrough_page = event.0;
                    }
                }
            }
            cx.notify();
        })
        .detach();
        // In the task's (the row's) folder, so the sidebar lists it with the task.
        let panel = self.add_panel(
            PanelType::Walkthrough,
            "Walkthrough".into(),
            dir,
            view,
            window,
            cx,
        );
        self.refresh_walkthroughs(subject, cx);
        Some(panel)
    }

    /// The folder `subject`'s walkthrough is generated in: its task's, its tracked row's; `None`
    /// when it's gone.
    fn walkthrough_dir(&self, subject: &Subject) -> Option<PathBuf> {
        match subject {
            Subject::Task(id) => {
                (self.tasks.iter()).find(|task| task.id == *id)?;
                self.task_dir(id)
            }
            Subject::Tracked(id) => {
                let row = self.tracked_prs.iter().find(|row| row.id() == *id)?;
                self.tracked_dir(row)
            }
        }
    }

    /// Shows `subject`'s walkthrough as it is now in its panels, with its branches' reviews.
    fn refresh_walkthroughs(&mut self, subject: &Subject, cx: &mut Context<Self>) {
        let views = self.walkthrough_views(subject, cx);
        if views.is_empty() {
            return;
        }
        let (walkthrough, page, branches) = match subject {
            Subject::Task(id) => {
                let Some(task) = self.tasks.iter().find(|task| task.id == *id) else {
                    return;
                };
                let branches: Vec<walkthrough_view::Branch> = (task.agents.iter())
                    .map(|agent| walkthrough_view::Branch {
                        name: agent.name.clone(),
                        worktree: agent.worktree.clone(),
                        place: repo_branch(&agent.repo, &agent.branch),
                        color: self.color_of_worktree(&agent.worktree, cx),
                        base: agent.base.as_ref().map(|base| base.branch.clone()),
                    })
                    .collect();
                (task.walkthrough.clone(), task.walkthrough_page, branches)
            }
            Subject::Tracked(id) => {
                let Some(row) = self.tracked_prs.iter().find(|row| row.id() == *id) else {
                    return;
                };
                (
                    row.walkthrough.clone(),
                    row.walkthrough_page,
                    self.tracked_walk_branches(row, cx),
                )
            }
        };
        let reviews: HashMap<PathBuf, Entity<Review>> = (branches.iter())
            .map(|branch| {
                let worktree = branch.worktree.clone();
                (worktree.clone(), self.review(worktree, cx))
            })
            .collect();
        let generating = self.walkthrough_busy(subject);
        for view in views {
            view.update(cx, |view, cx| {
                let (walkthrough, branches) = (walkthrough.clone(), branches.clone());
                view.set_shown(walkthrough, page, branches, reviews.clone(), cx);
                view.set_generating(generating, cx);
            });
        }
    }

    /// Keeps the walkthrough proposed for `subject` (by a task's lead, or generated), replacing
    /// the last one, and shows it from its first step.
    fn walkthrough_proposed(
        &mut self,
        subject: &Subject,
        walkthrough: task_mcp::Walkthrough,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match subject {
            Subject::Task(id) => {
                let Some(task) = self.tasks.iter_mut().find(|task| task.id == *id) else {
                    return;
                };
                task.walkthrough = Some(walkthrough);
                task.walkthrough_page = 0;
            }
            Subject::Tracked(id) => {
                let Some(row) = self.tracked_prs.iter_mut().find(|row| row.id() == *id) else {
                    return;
                };
                row.walkthrough = Some(walkthrough);
                row.walkthrough_page = 0;
            }
        }
        if let Some(run) = self.walkthrough_runs.get_mut(subject) {
            run.proposed = true;
        }
        self.show_walkthrough_state(subject, cx);
        // Its panel, opened as the run started, is shown it here (a new one as it opens): in
        // canvas mode the same node, where it is.
        self.refresh_walkthroughs(subject, cx);
        self.open_walkthrough(subject, window, cx);
    }

    /// Has Claude Code generate `subject`'s walkthrough in the background (`walkthrough_job`):
    /// it proposes it as a lead would, and it shows when proposed. Its panel opens right away,
    /// saying it's generating (`open_generating_walkthrough`). A run already going is
    /// stopped first. A tracked row's branches are checked out first (`generate_tracked_walkthrough`).
    pub fn generate_walkthrough(
        &mut self,
        subject: &Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_generating_walkthrough(subject, window, cx);
        let id = match subject {
            Subject::Task(id) => id,
            Subject::Tracked(id) => return self.generate_tracked_walkthrough(id, window, cx),
        };
        let (Some(task), Some(dir)) = (
            self.tasks.iter().find(|task| task.id == *id),
            self.task_dir(id),
        ) else {
            return;
        };
        let worktrees: Vec<PathBuf> = task.agents.iter().map(|a| a.worktree.clone()).collect();
        let branches: Vec<WalkBranch> = (task.agents.iter())
            .map(|agent| WalkBranch {
                name: agent.name.clone(),
                repo: agent.repo.clone(),
                branch: agent.branch.clone(),
                worktree: agent.worktree.clone(),
                // Its changes are since that branch, as its PR shows them.
                base: agent.base.as_ref().map(|base| {
                    format!(
                        "it started from task {}'s branch `{}`: its changes are since that one \
                        (`git merge-base {} HEAD`), not the main branch",
                        base.task, base.branch, base.branch
                    )
                }),
            })
            .collect();
        let prompt = walkthrough_prompt(subject, &branches);
        self.start_walkthrough(subject, dir, &worktrees, prompt, window, cx);
    }

    /// Runs `claude -p` with `prompt` in `dir` (`walkthrough_job`), `worktrees` readable, as
    /// `subject`'s walkthrough run, replacing one going.
    pub(super) fn start_walkthrough(
        &mut self,
        subject: &Subject,
        dir: PathBuf,
        worktrees: &[PathBuf],
        prompt: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let exe = match std::env::current_exe() {
            Ok(exe) => exe,
            Err(err) => {
                let text = format!("Can't generate the walkthrough: {err}");
                self.walkthrough_failed(subject, text.clone(), cx);
                return self.report(Level::Error, text, cx);
            }
        };
        let args = walkthrough_job::args(&exe, &dir, worktrees);
        self.walkthrough_runs.remove(subject);
        let claude = PathBuf::from(&self.claude_program);
        // Spawning only: Claude runs, and is waited for, in the background.
        let (job, running) = match walkthrough_job::start(&claude, &dir, &args, &prompt) {
            Ok(started) => started,
            Err(err) => {
                self.walkthrough_failed(subject, err.clone(), cx);
                self.report(Level::Error, err, cx);
                return self.show_walkthrough_state(subject, cx);
            }
        };
        self.next_walkthrough_run += 1;
        let number = self.next_walkthrough_run;
        self.walkthrough_runs.insert(
            subject.clone(),
            WalkthroughRun {
                number,
                _job: job,
                proposed: false,
            },
        );
        self.show_walkthrough_state(subject, cx);
        let subject = subject.clone();
        // Waited for on a thread of its own, not a background executor's: it takes minutes (and
        // in tests that executor runs on the test's thread, which it would block).
        let (sender, ended) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let result = walkthrough_job::wait(running);
            // Proposed right before Claude exited: not left for the next poll.
            let _ = sender.send((result, task_mcp::take_walkthrough(&dir)));
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(ended) = ended.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.walkthrough_ended(&subject, number, ended, window, cx)
            });
        })
        .detach();
    }

    /// Run `number` generating `subject`'s walkthrough ended with `result` and the walkthrough
    /// file it left, if any.
    fn walkthrough_ended(
        &mut self,
        subject: &Subject,
        number: u64,
        (result, left): (
            Result<String, String>,
            Option<Result<task_mcp::Walkthrough, String>>,
        ),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Stopped, or replaced by another run: its end says nothing.
        if self.walkthrough_runs.get(subject).map(|run| run.number) != Some(number) {
            return;
        }
        let mut proposed = self
            .walkthrough_runs
            .remove(subject)
            .is_some_and(|run| run.proposed);
        match left {
            Some(Ok(walkthrough)) => {
                proposed = true;
                self.walkthrough_proposed(subject, walkthrough, window, cx);
            }
            Some(Err(err)) => {
                self.walkthrough_failed(subject, err.clone(), cx);
                self.report(Level::Error, err, cx)
            }
            None => {}
        }
        let failed = match result {
            Err(err) => Some(format!("Generating the walkthrough failed: {err}")),
            Ok(said) if !proposed => Some(format!(
                "Claude Code proposed no walkthrough. It said: {said}"
            )),
            Ok(_) => None,
        };
        if let Some(text) = failed {
            // Its panel says so too, rather than spinning.
            self.walkthrough_failed(subject, text.clone(), cx);
            self.report(Level::Error, text, cx);
        }
        self.show_walkthrough_state(subject, cx);
    }

    /// Stops generating `subject`'s walkthrough.
    fn stop_walkthrough(&mut self, subject: &Subject, cx: &mut Context<Self>) {
        // A tracked row's branches being checked out for it: no run once they are.
        let checking_out = match subject {
            Subject::Tracked(id) => self.walkthrough_checkouts.remove(id),
            Subject::Task(_) => false,
        };
        // Dropping the run stops Claude.
        if self.walkthrough_runs.remove(subject).is_some() || checking_out {
            self.walkthrough_failed(subject, "Stopped.".into(), cx);
            self.show_walkthrough_state(subject, cx);
        }
    }

    /// Says in `subject`'s walkthrough panels how its run ended without a walkthrough.
    pub(super) fn walkthrough_failed(&self, subject: &Subject, text: String, cx: &mut App) {
        for view in self.walkthrough_views(subject, cx) {
            view.update(cx, |view, cx| view.set_ended(Some(text.clone()), cx));
        }
    }

    /// `subject`'s walkthrough panels.
    fn walkthrough_views(&self, subject: &Subject, cx: &App) -> Vec<Entity<WalkthroughView>> {
        (self.panels.iter())
            .filter_map(|panel| panel.view.clone().downcast::<WalkthroughView>().ok())
            .filter(|view| view.read(cx).subject() == subject)
            .collect()
    }

    /// Whether `subject`'s walkthrough panels show it generating: a run going, or a tracked
    /// row's branches checked out for one.
    fn walkthrough_busy(&self, subject: &Subject) -> bool {
        self.walkthrough_generating(subject)
            || matches!(subject, Subject::Tracked(id) if self.walkthrough_checkouts.contains(id))
    }

    /// Whether `subject`'s walkthrough is being generated.
    pub fn walkthrough_generating(&self, subject: &Subject) -> bool {
        self.walkthrough_runs.contains_key(subject)
    }

    /// Shows in `subject`'s panels whether it has a walkthrough and whether one is generated.
    pub(super) fn show_walkthrough_state(&mut self, subject: &Subject, cx: &mut Context<Self>) {
        let busy = self.walkthrough_busy(subject);
        for view in self.walkthrough_views(subject, cx) {
            view.update(cx, |view, cx| view.set_generating(busy, cx));
        }
        let generating = self.walkthrough_generating(subject);
        let Subject::Task(id) = subject else {
            // Its PR panel reads it from here.
            return cx.notify();
        };
        let has = self
            .tasks
            .iter()
            .any(|task| task.id == *id && task.walkthrough.is_some());
        for panel in &self.panels {
            if let Ok(view) = panel.view.clone().downcast::<TaskDiffView>()
                && view.read(cx).task() == id
            {
                view.update(cx, |view, cx| view.set_walkthrough(has, generating, cx));
            }
        }
        self.refresh_task_views(id, cx);
    }

    /// Gives task `id`'s diff and review panels a section per agent: in a diff, its worktree's
    /// changes in branch mode (what it did); in a review, its worktree's comments. What they
    /// send goes to that agent. Sections already shown keep their view.
    fn refresh_task_panels(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id).cloned() else {
            return;
        };
        let diffs: Vec<Entity<TaskDiffView>> = self
            .panels
            .iter()
            .filter_map(|panel| panel.view.clone().downcast::<TaskDiffView>().ok())
            .filter(|view| view.read(cx).task() == id)
            .collect();
        let reviews: Vec<Entity<TaskReviewView>> = self
            .panels
            .iter()
            .filter_map(|panel| panel.view.clone().downcast::<TaskReviewView>().ok())
            .filter(|view| view.read(cx).task() == id)
            .collect();
        for view in diffs {
            let mut sections = Vec::new();
            for agent in &task.agents {
                let shown = view
                    .read(cx)
                    .sections()
                    .iter()
                    .find(|section| section.worktree == agent.worktree)
                    .map(|section| section.diff.clone());
                // A view only for a worktree not shown yet; `set_sections` keeps the others'.
                let diff = match shown {
                    Some(diff) => diff,
                    None => {
                        let to = Some(agent.worktree.clone());
                        let diff = self.diff_view(agent.worktree.clone(), to, window, cx);
                        diff.update(cx, |diff, cx| diff.set_mode(git::DiffMode::Branch, cx));
                        diff
                    }
                };
                sections.push(task_diff_view::Section {
                    name: agent.name.clone(),
                    repo: agent.repo.clone(),
                    branch: agent.branch.clone(),
                    worktree: agent.worktree.clone(),
                    color: self.color_of_worktree(&agent.worktree, cx),
                    diff,
                    open: false,
                });
            }
            view.update(cx, |view, cx| view.set_sections(sections, cx));
        }
        self.show_walkthrough_state(&Subject::Task(id.to_string()), cx);
        for view in reviews {
            let mut sections = Vec::new();
            for agent in &task.agents {
                let shown = view
                    .read(cx)
                    .sections()
                    .iter()
                    .find(|section| section.worktree == agent.worktree)
                    .map(|section| section.review.clone());
                let review = match shown {
                    Some(review) => review,
                    None => {
                        let to = Some(agent.worktree.clone());
                        self.review_view(agent.worktree.clone(), to, window, cx)
                    }
                };
                sections.push(task_review_view::Section {
                    name: agent.name.clone(),
                    repo: agent.repo.clone(),
                    branch: agent.branch.clone(),
                    worktree: agent.worktree.clone(),
                    color: self.color_of_worktree(&agent.worktree, cx),
                    review,
                    open: false,
                });
            }
            view.update(cx, |view, cx| view.set_sections(sections, cx));
        }
    }

    /// Keeps the summaries task `id`'s lead and agents wrote (`write_summary`).
    fn set_summaries(
        &mut self,
        id: &str,
        summaries: Vec<(task_mcp::Author, String)>,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        let mut written = Vec::new();
        for (author, text) in summaries {
            match author {
                task_mcp::Author::Lead => task.work_summary = text,
                task_mcp::Author::Agent(name) => {
                    if let Some(agent) = task.agents.iter_mut().find(|agent| agent.name == name) {
                        agent.work_summary = text;
                        written.push(name);
                    }
                }
            }
        }
        for name in written {
            self.queue_lead_note(id, &name, false, cx);
        }
        // The lead reads agents' summaries with `task_status` (Plex took their files).
        self.write_task_status(cx);
        self.refresh_task_views(id, cx);
    }

    // Notifications (the bell, and a system one while the window isn't active):
    // - needs you: an agent panel asks for permission or a question (naming the task's lead or
    //   agent, and what it asks); a task's lead proposes a new plan to review
    //   (`plan_proposed`), or tells the user it's blocked (`notify_user`);
    // - finished: a task's lead says its work is complete (`notify_user`); an agent panel
    //   outside tasks finishes its turn. A task's own agents finishing their turns aren't news:
    //   its lead says when the task is done.
    // Never while you're looking at it: the panel focused, or for a task, a panel in its
    // folder (overview, lead).

    /// Notifies that the agent in panel `id` needs you (else: finished its turn).
    fn notify_agent(&mut self, id: PanelId, needs_you: bool, cx: &mut Context<Self>) {
        let Some(panel) = self.panel(id) else {
            return;
        };
        let member = self
            .tasks
            .iter()
            .filter(|task| !task.done)
            .find_map(|task| {
                if self.task_dir(&task.id).as_ref() == Some(&panel.dir) {
                    return Some((task, "lead".to_string()));
                }
                let agent = task
                    .agents
                    .iter()
                    .find(|agent| agent.worktree == panel.dir)?;
                let place = repo_branch(&agent.repo, &agent.branch);
                Some((task, format!("agent `{}` · {place}", agent.name)))
            });
        // In a worktree, named with it, e.g. "Claude · plex · fix-login": a title alone doesn't
        // say which.
        let heading = match self.worktree_label(&panel.dir) {
            Some(place) => format!("{} · {place}", panel.title),
            None => panel.title.to_string(),
        };
        // What it asks: the question, or the tool waiting for permission (its activity line).
        let asks = self
            .agents
            .get(&id)
            .and_then(|agent| agent.reported.as_ref()?.activity.clone())
            .map_or(String::new(), |activity| format!(": {activity}"));
        let (kind, text, task) = match (member, needs_you) {
            (Some((task, who)), true) => (
                notifications::Kind::NeedsYou,
                format!("{} {}: {who} needs you{asks}", task.id, task.title),
                Some(task.id.clone()),
            ),
            (Some(_), false) => return,
            (None, true) => (
                notifications::Kind::NeedsYou,
                format!("{heading} needs you{asks}"),
                None,
            ),
            (None, false) => (
                notifications::Kind::Finished,
                format!("{heading} finished"),
                None,
            ),
        };
        self.notify(kind, text, Some(id), task, cx);
    }

    /// Notifies about task `task_id` with `what` after its id and title, unless you're looking
    /// at it (a panel in its folder focused).
    fn notify_task(
        &mut self,
        task_id: &str,
        kind: notifications::Kind,
        what: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.tasks.iter().find(|task| task.id == task_id) else {
            return;
        };
        let text = format!("{} {}: {what}", task.id, task.title);
        let looking = cx.active_window().is_some()
            && self
                .active_panel
                .and_then(|id| self.panel(id))
                .is_some_and(|panel| self.task_dir(task_id).as_ref() == Some(&panel.dir));
        if !looking {
            self.notify(kind, text, None, Some(task_id.to_string()), cx);
        }
    }

    /// Task `task_id`'s lead proposed `plan`: notifies when it's new or changed and waits for
    /// the user's review. In auto mode it starts right away; the lead tells when the task is
    /// done or blocked (`notify_user`).
    fn plan_proposed(&mut self, task_id: &str, plan: &task_mcp::Plan, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == task_id) else {
            return;
        };
        if task.auto || task.done || task.plan.as_ref() == Some(plan) {
            return;
        }
        let about = if plan.note.trim().is_empty() {
            let names: Vec<&str> = plan
                .agents
                .iter()
                .map(|agent| agent.name.as_str())
                .collect();
            format!("agents {}", names.join(", "))
        } else {
            plan.note.clone()
        };
        let what = format!("plan ready to review: {}", agent_hook::clean(&about));
        self.notify_task(task_id, notifications::Kind::NeedsYou, &what, cx);
    }

    /// What task `task_id`'s lead told the user (`notify_user`). Done: its dependents can go
    /// on, and the queued ones that now can run.
    fn lead_notice(
        &mut self,
        task_id: &str,
        notice: task_mcp::Notice,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let kind = match notice.kind {
            task_mcp::NoticeKind::NeedsYou => notifications::Kind::NeedsYou,
            task_mcp::NoticeKind::Done => notifications::Kind::Finished,
        };
        // Written by the lead: one short line again, whatever is in the file.
        let message = agent_hook::clean(&notice.message);
        self.notify_task(task_id, kind, &message, cx);
        if notice.kind == task_mcp::NoticeKind::Done
            && let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id)
        {
            task.lead_done = true;
            self.run_unblocked(window, cx);
            self.refresh_all_task_views(cx);
        }
    }

    fn notify(
        &self,
        kind: notifications::Kind,
        text: String,
        panel: Option<PanelId>,
        task: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let source = (cx.entity_id(), self.name.clone());
        // Plex isn't in front: also a system notification.
        let banner = cx.active_window().is_none();
        self.notifications.update(cx, |notifications, cx| {
            notifications.push(kind, source, text, panel, task, banner, cx)
        });
    }

    /// Opens what notification's `panel` / `task` is about: the panel when it's still open,
    /// else the task; nothing when both are gone.
    pub fn open_notification(
        &mut self,
        panel: Option<PanelId>,
        task: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match panel.filter(|&id| self.panel(id).is_some()) {
            Some(id) => self.focus_panel_id(id, window, cx),
            None => {
                if let Some(task) = task {
                    self.show_task(task, None, window, cx);
                }
            }
        }
    }

    /// Shows task `id` as it is now in its panels.
    fn refresh_task_views(&mut self, id: &str, cx: &mut Context<Self>) {
        let (Some(task), Some(dir)) = (
            self.tasks.iter().find(|task| task.id == id).cloned(),
            self.task_dir(id),
        ) else {
            return;
        };
        let state = self.task_state_of(&task);
        let views = self
            .panels
            .iter()
            .filter(|panel| panel.kind == PanelType::Task)
            .filter_map(|panel| panel.view.clone().downcast::<TaskView>().ok());
        let (agents, lead) = self.task_live(&task, &dir);
        for view in views.collect::<Vec<_>>() {
            if view.read(cx).task().is_some_and(|shown| shown.id == id) {
                let (task, dir, agents, lead) =
                    (task.clone(), dir.clone(), agents.clone(), lead.clone());
                let colors = task
                    .agents
                    .iter()
                    .map(|agent| self.color_of_worktree(&agent.worktree, cx))
                    .collect();
                let generating = self.walkthrough_generating(&Subject::Task(id.to_string()));
                let links = self.task_links(&task);
                let chains = (task.agents.iter())
                    .map(|agent| self.pr_chain_of(&agent.worktree))
                    .collect();
                view.update(cx, |view, cx| {
                    view.set_links(links, cx);
                    view.set_chains(chains, cx);
                    view.show_task(task, dir, cx);
                    view.set_agent_colors(colors, cx);
                    view.set_live(state, agents, lead, cx);
                    view.set_walkthrough_generating(generating, cx);
                });
            }
        }
        // The chains it's in show it too.
        self.refresh_chain_views(cx);
        cx.notify();
    }

    /// What `task`'s agents (in order) and its lead (in its folder `dir`) are doing.
    fn task_live(&self, task: &task::Task, dir: &Path) -> (Vec<Live>, Live) {
        let lead = self.progress_note(&task.id, &task_mcp::Author::Lead);
        (self.agents_live(task), self.claude_live(dir, lead))
    }

    /// What `task`'s agents are doing, in order.
    fn agents_live(&self, task: &task::Task) -> Vec<Live> {
        (task.agents.iter())
            .map(|agent| {
                let author = task_mcp::Author::Agent(agent.name.clone());
                self.claude_live(&agent.worktree, self.progress_note(&task.id, &author))
            })
            .collect()
    }

    /// The last progress note of task `id`'s lead or agent `author`.
    fn progress_note(&self, id: &str, author: &task_mcp::Author) -> Option<&task_mcp::Progress> {
        let notes = self.progress.get(id).map_or(&[][..], Vec::as_slice);
        notes
            .iter()
            .find(|(by, _)| by == author)
            .map(|(_, note)| note)
    }

    /// "View chain" of task `id`: in canvas mode the chain's task nodes, linked
    /// (`canvas_view_chain`, no panel); else its Chain panel (`open_chain_panel`).
    pub fn open_chain(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        if self.canvas_mode() {
            self.canvas_view_chain(id, cx);
            return None;
        }
        self.open_chain_panel(id, window, cx)
    }

    /// Focuses the Chain panel showing the chain task `id` is in (opened from any task of it),
    /// or opens one to the right of the focused panel (on the canvas, in canvas mode).
    pub fn open_chain_panel(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let matches = |view: &ChainView, _: &App| view.contains(id);
        if let Some((panel, _)) = self.focus_open(PanelType::Chain, matches, window, cx) {
            return Some(panel);
        }
        if !self.tasks.iter().any(|task| task.id == id)
            || self.at_limit(&[PanelType::Chain], "chain panels", cx)
        {
            return None;
        }
        let view = cx.new(|cx| ChainView::new(id.to_string(), cx));
        let (statuses, counts) = (self.pr_statuses.clone(), self.diff_counts.clone());
        let actions = self.pr_actions.clone();
        let updates = self.stack_updates.clone();
        view.update(cx, |view, cx| {
            view.set_pr_statuses(statuses, cx);
            view.set_pr_actions(actions, cx);
            view.set_stack_updates(updates, cx);
            view.set_diff_counts(counts, cx);
        });
        cx.subscribe(&view, |this, _, event: &RunPrAction, cx| {
            this.run_pr_action(&event.0, event.1, cx)
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &RunFix, window, cx| {
            let fix = &event.fix;
            this.open_agent(fix.label, &fix.command, event.worktree.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, view, event: &ShowTask, window, cx| {
            let from = this.canvas_opener(view.entity_id(), None);
            this.show_task(&event.0, from, window, cx);
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &FocusAgent, window, cx| {
            this.focus_agent(&event.0, window, cx)
        })
        .detach();
        cx.subscribe(&view, |this, _, event: &AnswerClaude, cx| {
            this.answer_claude(&event.0, &event.1, cx)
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
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &StartFinishChain, window, cx| {
                this.start_finish_chain(&event.0, window, cx)
            },
        )
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &SplitPr, window, cx| {
            this.open_split(event.0.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &chain_view::AskAgent, window, cx| {
                this.ask_agent(&event.worktree, event.prompt.clone(), window, cx);
            },
        )
        .detach();
        // Listed with the workspace-level panels: it spans tasks, and outlives any one of them.
        let dir = self.own_dir().unwrap_or_else(|| self.root().to_path_buf());
        let panel = self.add_panel(PanelType::Chain, "Chain".into(), dir, view, window, cx);
        self.refresh_chain_views(cx);
        Some(panel)
    }

    /// Shows each Chain panel its chain as it is now: the one its task is in, or, that task
    /// deleted, the one another task it showed is in (none left: empty).
    fn refresh_chain_views(&mut self, cx: &mut Context<Self>) {
        // Tasks changed: their chains' stacks may have too.
        self.refresh_stack_plans(cx);
        let views: Vec<Entity<ChainView>> = (self.panels.iter())
            .filter(|panel| panel.kind == PanelType::Chain)
            .filter_map(|panel| panel.view.clone().downcast::<ChainView>().ok())
            .collect();
        for view in views {
            let shown = view.read(cx);
            let exists = |id: &str| self.tasks.iter().any(|task| task.id == id);
            let key = match exists(shown.task()) {
                true => Some(shown.task().to_string()),
                false => shown
                    .tasks()
                    .into_iter()
                    .find(|id| exists(id))
                    .map(String::from),
            };
            let key = key.unwrap_or_else(|| shown.task().to_string());
            let blocks = self.chain_blocks(&key, cx);
            view.update(cx, |view, cx| view.set_chain(key, blocks, cx));
        }
    }

    /// The blocks of the Chain panel of the chain task `id` is in, bottom first.
    fn chain_blocks(&self, id: &str, cx: &App) -> Vec<ChainBlock> {
        let ids = task::linked_chain(id, &self.tasks);
        (ids.iter())
            .filter_map(|id| {
                let task = self.tasks.iter().find(|task| task.id == *id)?;
                let agents = (task.agents.iter().zip(self.agents_live(task)))
                    .map(|(agent, live)| ChainAgent {
                        agent: agent.clone(),
                        live,
                        color: self.color_of_worktree(&agent.worktree, cx),
                        on: self.stacked_on(&agent.worktree),
                        chain: self.pr_chain_of(&agent.worktree),
                    })
                    .collect();
                Some(ChainBlock {
                    id: task.id.clone(),
                    title: task.title.clone(),
                    state: self.task_state_of(task),
                    done: task.done,
                    depends_on: (task.depends_on.iter())
                        .filter(|dep| ids.contains(dep))
                        .cloned()
                        .collect(),
                    agents,
                })
            })
            .collect()
    }

    /// What `task`'s panel shows of the other tasks: the ones it depends on, the ones depending
    /// on it, and the ones its form can pick (unfinished, not waiting on it).
    fn task_links(&self, task: &task::Task) -> TaskLinks {
        let link = |other: &task::Task| TaskLink {
            id: other.id.clone(),
            title: other.title.clone(),
            state: self.task_state_of(other),
        };
        let waiting = task::dependents(&task.id, &self.tasks);
        TaskLinks {
            depends_on: (task.depends_on.iter())
                .filter_map(|dep| self.tasks.iter().find(|other| other.id == *dep))
                .map(link)
                .collect(),
            dependents: (self.tasks.iter())
                .filter(|other| other.depends_on.contains(&task.id))
                .map(link)
                .collect(),
            pickable: (self.tasks.iter())
                .filter(|other| other.id != task.id && !other.done && !other.archived)
                .filter(|other| !waiting.contains(&other.id))
                .map(link)
                .collect(),
            unfinished_dependents: task::unfinished_dependents(&task.id, &self.tasks),
            chain_finishes: self.chain_finishes(&task.id),
            chain_targets: (task::chain_targets(&task.id, &self.tasks).into_iter())
                .map(link)
                .collect(),
            waiting_on: (task::waiting_on(task, &self.tasks).into_iter())
                .map(String::from)
                .collect(),
        }
    }

    /// Focuses the Claude of the task agent working in `worktree` (else any panel there), or
    /// reopens it.
    fn focus_agent(&mut self, worktree: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let in_worktree = |panel: &&Panel| panel.dir == worktree;
        let panel = self
            .panels
            .iter()
            .filter(in_worktree)
            .find(|panel| panel.kind == PanelType::Claude)
            .or_else(|| self.panels.iter().find(in_worktree))
            .map(|panel| panel.id);
        match panel {
            Some(id) => self.focus_panel_id(id, window, cx),
            // Closed since: it comes back in the session it was in.
            None => self.open_task_claude(worktree.to_path_buf(), window, cx),
        }
    }

    /// Starts watching the workspace's own folder for what its Claudes propose through
    /// `task_mcp`: plans of the tasks' leads, tasks of the workspace Claude; unless it already
    /// does.
    fn watch_proposals(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.proposal_watch.is_some() {
            return;
        }
        let Some(dir) = self.own_dir() else {
            return;
        };
        let (events_tx, mut events_rx) = unbounded();
        // A first look, for what was proposed while Plex wasn't watching.
        let _ = events_tx.unbounded_send(());
        self.proposal_watch = Some(cx.spawn_in(window, async move |this, cx| {
            let watched = dir.clone();
            let watcher = cx
                .background_spawn(async move {
                    let dir = watched;
                    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
                    let mut watcher =
                        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                            if event.is_ok_and(|event| !event.kind.is_access()) {
                                let _ = events_tx.unbounded_send(());
                            }
                        })
                        .map_err(|err| err.to_string())?;
                    notify::Watcher::watch(&mut watcher, &dir, notify::RecursiveMode::Recursive)
                        .map_err(|err| err.to_string())?;
                    Ok::<_, String>(watcher)
                })
                .await;
            let _watcher = match watcher {
                Ok(watcher) => watcher,
                Err(err) => {
                    let text = format!("Proposed plans and tasks won't show: {err}");
                    let _ = this.update(cx, |this, cx| this.report(Level::Warning, text, cx));
                    return;
                }
            };
            while events_rx.next().await.is_some() {
                // A write is several events (temp file, rename); read once.
                while events_rx.try_recv().is_ok() {}
                let Ok(dirs) = this.update(cx, |this, _| {
                    let dirs = this
                        .tasks
                        .iter()
                        .filter_map(|task| Some((task.id.clone(), this.task_dir(&task.id)?)));
                    dirs.collect::<Vec<_>>()
                }) else {
                    break;
                };
                let own = dir.clone();
                let (
                    (plans, notices, summaries, proposals, progress, walkthroughs, messages, asks),
                    requests,
                ) = cx
                    .background_spawn(async move {
                        let progress = dirs
                            .iter()
                            .map(|(id, dir)| (id.clone(), task_mcp::read_progress(dir)))
                            .collect::<Vec<_>>();
                        let plans = dirs
                            .iter()
                            .filter_map(|(id, dir)| Some((id.clone(), task_mcp::take_plan(dir)?)));
                        let notices = dirs.iter().filter_map(|(id, dir)| {
                            Some((id.clone(), task_mcp::take_notice(dir)?))
                        });
                        let walkthroughs = dirs.iter().filter_map(|(id, dir)| {
                            Some((id.clone(), task_mcp::take_walkthrough(dir)?))
                        });
                        let walkthroughs = walkthroughs.collect::<Vec<_>>();
                        let asks = dirs.iter().filter_map(|(id, dir)| {
                            Some((id.clone(), task_mcp::take_propagate(dir)?))
                        });
                        let asks = asks.collect::<Vec<_>>();
                        let messages = dirs
                            .iter()
                            .map(|(id, dir)| (id.clone(), task_mcp::take_messages(dir)))
                            .filter(|(_, messages)| !messages.is_empty())
                            .collect::<Vec<_>>();
                        let summaries = dirs
                            .iter()
                            .map(|(id, dir)| (id.clone(), task_mcp::take_summaries(dir)))
                            .filter(|(_, summaries)| !summaries.is_empty());
                        (
                            (
                                plans.collect::<Vec<_>>(),
                                notices.collect::<Vec<_>>(),
                                summaries.collect::<Vec<_>>(),
                                task_mcp::take_proposals(&own),
                                progress,
                                walkthroughs,
                                messages,
                                asks,
                            ),
                            // Only `requests/`: the replies written there wake this up again,
                            // finding nothing new.
                            task_mcp::take_requests(&own),
                        )
                    })
                    .await;
                let updated = this.update_in(cx, |this, window, cx| {
                    for proposal in proposals {
                        this.add_proposal(proposal, cx);
                    }
                    let replies: Vec<_> = (requests.into_iter())
                        .map(|(name, request)| (name, this.answer_request(request, window, cx)))
                        .collect();
                    if !replies.is_empty() {
                        let own = dir.clone();
                        cx.background_spawn(async move {
                            for (name, reply) in replies {
                                let _ = task_mcp::write_reply(&own, &name, &reply);
                            }
                        })
                        .detach();
                    }
                    for (id, summaries) in summaries {
                        this.set_summaries(&id, summaries, cx);
                    }
                    for (id, notes) in progress {
                        if this.progress.get(&id) != Some(&notes) {
                            this.canvas_lead_noted(&id, &notes);
                            this.progress.insert(id.clone(), notes);
                            this.refresh_task_views(&id, cx);
                        }
                    }
                    for (id, plan) in plans {
                        match plan {
                            // An empty plan: the lead withdrew the one it proposed.
                            Ok(plan) if plan.agents.is_empty() => {
                                if let Some(task) = this.tasks.iter_mut().find(|t| t.id == id) {
                                    task.plan = None;
                                    task.start_error = None;
                                }
                                this.refresh_task_views(&id, cx);
                            }
                            Ok(plan) => {
                                this.plan_proposed(&id, &plan, cx);
                                this.canvas_plan_proposed(&id, &plan);
                                let mut auto = false;
                                if let Some(task) = this.tasks.iter_mut().find(|t| t.id == id) {
                                    task.plan = Some(plan);
                                    task.start_error = None;
                                    // More work: not done until its lead says so again.
                                    task.lead_done = false;
                                    auto = task.auto && !task.done && !task.paused;
                                }
                                this.refresh_task_views(&id, cx);
                                if auto {
                                    this.auto_start(&id, window, cx);
                                }
                            }
                            Err(err) => this.report(Level::Warning, err, cx),
                        }
                    }
                    for (id, messages) in messages {
                        for message in messages {
                            match message {
                                Ok(message) => this.message_agent(&id, message, window, cx),
                                Err(err) => this.report(Level::Warning, err, cx),
                            }
                        }
                    }
                    for (id, ask) in asks {
                        match ask {
                            Ok(ask) => this.propagate_stacks(&id, ask.from_base, cx),
                            Err(err) => this.report(Level::Warning, err, cx),
                        }
                    }
                    for (id, notice) in notices {
                        match notice {
                            Ok(notice) => this.lead_notice(&id, notice, window, cx),
                            Err(err) => this.report(Level::Warning, err, cx),
                        }
                    }
                    for (id, walkthrough) in walkthroughs {
                        match walkthrough {
                            Ok(walkthrough) => {
                                let subject = Subject::Task(id);
                                this.walkthrough_proposed(&subject, walkthrough, window, cx)
                            }
                            Err(err) => this.report(Level::Warning, err, cx),
                        }
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        }));
    }

    /// Shows why task `task_id`'s agents didn't start on its panel (kept on the task), or in
    /// the status bar while it has no panel open.
    fn agents_failed(&mut self, task_id: &str, err: String, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) else {
            return;
        };
        task.start_error = Some(err.clone());
        let shown = self.panels.iter().any(|panel| {
            panel.kind == PanelType::Task
                && panel
                    .view
                    .clone()
                    .downcast::<TaskView>()
                    .is_ok_and(|view| view.read(cx).task().is_some_and(|t| t.id == task_id))
        });
        if !shown {
            self.report(Level::Error, err, cx);
        }
        self.refresh_task_views(task_id, cx);
    }

    /// Starts `agents` of task `task_id`'s plan (as edited in its panel, or as proposed for a
    /// task in auto mode): checks them, then (in the background) writes each one's brief into
    /// the task's folder and makes its worktree, then starts Claude in it, told to do what its
    /// brief says. An agent named as one the task already has gets follow-up work in its own
    /// worktree instead. Errors show on the task (`agents_failed`); a failed check is also
    /// returned. `message`: follow-ups sent by the lead (`message_agent`) or the user, not the
    /// plan's.
    fn start_agents(
        &mut self,
        task_id: &str,
        agents: Vec<PlanAgent>,
        message: Option<Sender>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<(), String> {
        let task_id = task_id.to_string();
        let fail = |this: &mut Self, err: String, cx: &mut Context<Self>| {
            this.agents_failed(&task_id, err.clone(), cx);
            Err(err)
        };
        let (Some(task), Some(task_dir)) = (
            self.tasks.iter().find(|task| task.id == task_id).cloned(),
            self.task_dir(&task_id),
        ) else {
            return Ok(());
        };
        // (agent, repo root, branch, worktree of the agent it continues)
        let mut planned = Vec::new();
        let mut names = Vec::new();
        for agent in &agents {
            if let Err(err) = task::check_name("Agent name", &agent.name) {
                return fail(self, err, cx);
            }
            if names.contains(&agent.name) {
                let err = format!("Agent {} is in the plan twice.", agent.name);
                return fail(self, err, cx);
            }
            names.push(agent.name.clone());
            if agent.prompt.trim().is_empty() {
                return fail(
                    self,
                    format!("Say what agent {} should do.", agent.name),
                    cx,
                );
            }
            let root =
                self.repos.iter().map(|repo| repo.root()).find(|root| {
                    folder_name(root) == agent.repo || *root == Path::new(&agent.repo)
                });
            let Some(root) = root else {
                let err = format!(
                    "Agent {}: {} isn't a repo of this workspace.",
                    agent.name, agent.repo
                );
                return fail(self, err, cx);
            };
            match task
                .agents
                .iter()
                .find(|started| started.name == agent.name)
            {
                Some(started) if started.repo != root => {
                    let err = format!(
                        "Agent {} already works in repo {}; pick another name for an agent in {}.",
                        agent.name,
                        folder_name(&started.repo),
                        folder_name(root)
                    );
                    return fail(self, err, cx);
                }
                Some(started) => planned.push((
                    agent.clone(),
                    started.repo.clone(),
                    started.branch.clone(),
                    Some(started.worktree.clone()),
                )),
                None => {
                    let branch = format!("{task_id}/{}", agent.name);
                    planned.push((agent.clone(), root.to_path_buf(), branch, None));
                }
            }
        }
        // Who works where, so each agent's brief names the others.
        let everyone: Vec<(String, String, String)> = task
            .agents
            .iter()
            .map(|agent| {
                (
                    agent.name.clone(),
                    folder_name(&agent.repo),
                    agent.branch.clone(),
                )
            })
            .chain(
                planned
                    .iter()
                    .filter(|(.., worktree)| worktree.is_none())
                    .map(|(agent, root, branch, _)| {
                        (agent.name.clone(), folder_name(root), branch.clone())
                    }),
            )
            .collect();
        let jobs: Vec<_> = planned
            .into_iter()
            .map(|(agent, root, branch, worktree)| {
                let others: Vec<_> = everyone
                    .iter()
                    .filter(|(name, _, _)| *name != agent.name)
                    .cloned()
                    .collect();
                let repo = folder_name(&root);
                let brief = match worktree {
                    Some(_) => task::follow_up_brief,
                    None => task::brief,
                };
                let text = brief(
                    &task,
                    &agent.name,
                    &repo,
                    &branch,
                    &agent.prompt,
                    &others,
                    &task_dir,
                );
                // A new agent in a repo a dependency's agent worked in starts from its branch.
                let base = match worktree {
                    Some(_) => None,
                    None => self.base_branch(&task, &root),
                };
                (agent, root, branch, worktree, text, base)
            })
            .collect();
        let agents_dir = task_dir.join("agents");
        let made =
            cx.background_spawn(async move {
                let made = jobs.into_iter().map(|(agent, root, branch, worktree, mut text, base)| {
                let name = agent.name.clone();
                let make = || -> Result<_, String> {
                    let follow_up = worktree.is_some();
                    let brief = match &worktree {
                        None => agents_dir.join(format!("{name}.md")),
                        Some(worktree) => {
                            // Finishing the task removes its worktrees.
                            if !worktree.is_dir() {
                                return Err(format!(
                                    "its worktree {} is gone; give it another name to start it \
                                    afresh",
                                    worktree.display()
                                ));
                            }
                            // Its first brief stays; follow-ups go next to it, numbered.
                            let dir = agents_dir.join(&name);
                            (1..)
                                .map(|n| dir.join(format!("follow-up-{n}.md")))
                                .find(|brief| !brief.exists())
                                .unwrap()
                        }
                    };
                    // A dependency's branch gone (e.g. deleted when it finished): from the main
                    // branch, as without one.
                    let base = base.filter(|(_, from, _)| git::has_branch(&root, from));
                    if let Some((dep, from, note)) = &base {
                        text.push_str(&task::base_note(dep, from, note));
                    }
                    if let Some(folder) = brief.parent() {
                        std::fs::create_dir_all(folder).map_err(|err| err.to_string())?;
                    }
                    std::fs::write(&brief, text).map_err(|err| err.to_string())?;
                    let start = base.as_ref().map(|(_, from, _)| from.as_str());
                    let worktree = match worktree {
                        Some(worktree) => worktree,
                        None => git::add_worktree_from(&root, &branch, start)?,
                    };
                    let base = base.map(|(task, branch, _)| task::AgentBase { task, branch });
                    Ok((agent, root, branch, brief, worktree, follow_up, base))
                };
                make().map_err(|err| format!("Agent {name} didn't start: {err}"))
            });
                made.collect::<Vec<_>>()
            });
        let proposed = task.plan.map(|plan| plan.agents).unwrap_or_default();
        cx.spawn_in(window, async move |this, cx| {
            let made = made.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.agents_made(&task_id, &agents, &proposed, message, made, window, cx)
            });
        })
        .detach();
        Ok(())
    }

    /// The branch a new agent of `task` in repo `root` starts from: the first agent's in that
    /// repo of the first of its dependencies (in `depends_on` order) that has one, with that
    /// dependency's id and, when others have agents there too, a note naming them.
    fn base_branch(&self, task: &task::Task, root: &Path) -> Option<(String, String, String)> {
        let in_repo = |dep: &String| {
            let dep = self.tasks.iter().find(|t| t.id == *dep)?;
            let agent = dep.agents.iter().find(|agent| agent.repo == root)?;
            Some((dep.id.clone(), agent.branch.clone()))
        };
        let mut found = task.depends_on.iter().filter_map(in_repo);
        let (dep, branch) = found.next()?;
        let others: Vec<String> = found
            .map(|(id, branch)| format!("{id} (`{branch}`)"))
            .collect();
        let note = match others.is_empty() {
            true => String::new(),
            false => format!(
                "Other dependencies worked in this repo too, not in your branch yet: {}; merge \
                what you need from them.",
                others.join(", ")
            ),
        };
        Some((dep, branch, note))
    }

    /// Sends task `task_id`'s started agent the lead's `message` (`message_agent`) as follow-up
    /// work, right away and unreviewed; kept on the agent to show what it was last asked.
    fn message_agent(
        &mut self,
        task_id: &str,
        message: task_mcp::AgentMessage,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) else {
            return;
        };
        // Paused or finished: it waits for nothing; the lead is told.
        let agent = task.agents.iter_mut().find(|a| a.name == message.agent);
        let (Some(agent), false) = (agent, task.done) else {
            let note = format!(
                "Plex: your message to {} wasn't sent: the task has no such agent running.",
                message.agent
            );
            return self.tell_lead(task_id, &note, cx);
        };
        agent.last_message = message.message.clone();
        let planned = PlanAgent {
            repo: folder_name(&agent.repo),
            name: message.agent,
            prompt: message.message,
        };
        // More work: not done until its lead says so again.
        task.lead_done = false;
        let _ = self.start_agents(task_id, vec![planned], Some(Sender::Lead), window, cx);
    }

    /// Starts the agents of the plan task `task_id`'s lead just proposed, for a task in auto
    /// mode. A plan that fails the checks stays for the user to review, and the lead is told
    /// what's wrong so it can propose again.
    fn auto_start(&mut self, task_id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(agents) = self
            .tasks
            .iter()
            .find(|task| task.id == task_id)
            .and_then(|task| Some(task.plan.as_ref()?.agents.clone()))
        else {
            return;
        };
        if let Err(err) = self.start_agents(task_id, agents, None, window, cx) {
            let note = format!(
                "Plex: your plan didn't start: {err}\nFix it and call propose_plan again; until \
                then it waits for the user's review."
            );
            self.tell_lead(task_id, &note, cx);
        }
    }

    /// The worktrees and briefs for task `task_id`'s `agents` (as started; `proposed` by the lead)
    /// are `made`: starts Claude in each (a follow-up goes to the agent's Claude, reopened if
    /// closed), then tells the lead which started.
    #[allow(clippy::too_many_arguments, clippy::type_complexity)]
    fn agents_made(
        &mut self,
        task_id: &str,
        agents: &[PlanAgent],
        proposed: &[PlanAgent],
        message: Option<Sender>,
        made: Vec<Result<MadeAgent, String>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut started = Vec::new();
        let mut failed = Vec::new();
        for result in made {
            let (agent, repo, branch, brief, worktree, follow_up, base) = match result {
                Ok(made) => made,
                Err(err) => {
                    self.report(Level::Error, err.clone(), cx);
                    failed.push(err);
                    continue;
                }
            };
            if follow_up {
                self.follow_up(task_id, &brief, worktree, window, cx);
                started.push(format!(
                    "- {} (repo {}, branch `{branch}`) continues with follow-up changes",
                    agent.name,
                    folder_name(&repo)
                ));
                continue;
            }
            let canvas = self.canvas_mode();
            let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) else {
                return;
            };
            // An auto task's agents start in the background, as its lead did; in canvas mode
            // too, as their nodes show them (their panels open from the node's menu).
            if task.auto || canvas {
                self.open_hidden.insert(worktree.clone());
            }
            // Before Claude starts there, so it's started as the task's agent.
            let session = Uuid::new_v4();
            task.agents.push(task::TaskAgent {
                name: agent.name.clone(),
                repo: repo.clone(),
                branch: branch.clone(),
                worktree: worktree.clone(),
                session: Some(session),
                base,
                ..Default::default()
            });
            self.open_claude(
                session,
                false,
                Some(&brief_message(&brief)),
                worktree,
                window,
                cx,
            );
            started.push(format!(
                "- {} (repo {}, branch `{branch}`)",
                agent.name,
                folder_name(&repo)
            ));
        }
        if let Some(sender) = message {
            // The plan the user may be reviewing stays.
            let note = match (sender, failed.is_empty()) {
                (Sender::Lead, true) => {
                    format!("Plex: your message is sent:\n{}", started.join("\n"))
                }
                (Sender::Lead, false) => {
                    format!("Plex: your message wasn't sent:\n{}", failed.join("\n"))
                }
                (Sender::User, true) => format!(
                    "Plex: the user sent this agent follow-up work:\n{}",
                    started.join("\n")
                ),
                (Sender::User, false) => format!(
                    "Plex: the user's follow-up work wasn't sent:\n{}",
                    failed.join("\n")
                ),
            };
            self.refresh_task_views(task_id, cx);
            self.tell_lead(task_id, &note, cx);
            return;
        }
        if started.is_empty() {
            self.agents_failed(task_id, failed.join("\n"), cx);
            return;
        }
        let mut auto = false;
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == task_id) {
            task.plan = None;
            task.start_error = None;
            auto = task.auto;
        }
        self.refresh_task_views(task_id, cx);
        self.canvas_flow_agents(task_id, cx);
        self.refresh_task_panels(task_id, window, cx);
        self.write_task_status(cx);
        let who = if auto {
            "Plex started these agents for the task automatically (auto mode)"
        } else {
            "the user started these agents for the task"
        };
        let mut note = format!("Plex: {who}:\n{}", started.join("\n"));
        if agents != proposed {
            note.push_str(
                "\nThe user changed the plan before starting it; agents/<name>.md in the task's \
                folder (agents/<name>/follow-up-<n>.md for a follow-up) is what each agent got.",
            );
        }
        if !failed.is_empty() {
            note.push_str(&format!("\nThese didn't start:\n{}", failed.join("\n")));
        }
        self.tell_lead(task_id, &note, cx);
    }

    /// Sends an agent of task `task_id` its follow-up `brief`: typed into its Claude in
    /// `worktree`, else that Claude reopened (in its session) and told to read it.
    fn follow_up(
        &mut self,
        task_id: &str,
        brief: &Path,
        worktree: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let message = brief_message(brief);
        if self.submit_to(&worktree, &message, cx) {
            return;
        }
        // An auto task's agents open in the background, as when they started; in canvas mode
        // their nodes show them.
        if self.canvas_mode()
            || self
                .tasks
                .iter()
                .any(|task| task.id == task_id && task.auto)
        {
            self.open_hidden.insert(worktree.clone());
        }
        self.reopen_task_claude(worktree, Some(message), window, cx);
    }

    /// Queues for task `task_id`'s lead that its agent `agent` finished its turn (`finished`) or
    /// wrote its summary, and sends it all after `LEAD_NOTE_DELAY`. Nothing for a finished or
    /// paused task (pausing interrupts agents; what they did is in `task_status`).
    fn queue_lead_note(
        &mut self,
        task_id: &str,
        agent: &str,
        finished: bool,
        cx: &mut Context<Self>,
    ) {
        if !self
            .tasks
            .iter()
            .any(|task| task.id == task_id && !task.done && !task.paused)
        {
            return;
        }
        let notes = self.lead_notes.entry(task_id.to_string()).or_default();
        // One line per agent, saying both when both happened.
        match notes.agents.iter_mut().find(|(name, ..)| name == agent) {
            Some((_, done, summary)) => {
                *done |= finished;
                *summary |= !finished;
            }
            None => notes.agents.push((agent.to_string(), finished, !finished)),
        }
        if notes.scheduled {
            return;
        }
        notes.scheduled = true;
        let task_id = task_id.to_string();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(LEAD_NOTE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if let Some(notes) = this.lead_notes.get_mut(&task_id) {
                    notes.scheduled = false;
                }
                this.send_lead_notes(&task_id, cx);
            });
        })
        .detach();
    }

    /// Tells task `task_id`'s lead what its agents did since it was last told, in one note, if
    /// the lead is open and idle (done); else it stays queued until `set_agent_statuses` sees
    /// the lead go idle. Not sent while the lead works, so it isn't interrupted (the note would
    /// queue up in Claude Code anyway), nor to a lead that hasn't reported yet.
    fn send_lead_notes(&mut self, task_id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == task_id) else {
            self.lead_notes.remove(task_id);
            return;
        };
        if task.done {
            self.lead_notes.remove(task_id);
            return;
        }
        let lead_idle = self
            .task_dir(task_id)
            .is_some_and(|dir| self.claude_status(&dir) == Some(agent_hook::Status::Done));
        if !lead_idle {
            return;
        }
        let Some(notes) = self.lead_notes.remove(task_id) else {
            return;
        };
        let lines: Vec<String> = notes
            .agents
            .iter()
            .map(|(name, finished, summary)| {
                let what = match (finished, summary) {
                    (true, true) => "finished its turn and wrote its summary",
                    (true, false) => "finished its turn",
                    _ => "wrote its summary",
                };
                match task.agents.iter().find(|agent| &agent.name == name) {
                    Some(agent) => format!(
                        "- {name} (repo {}, branch `{}`) {what}",
                        folder_name(&agent.repo),
                        agent.branch
                    ),
                    None => format!("- {name} {what}"),
                }
            })
            .collect();
        let note = format!(
            "Plex: Dev agents of this task finished:\n{}\nCheck their work (their summaries are in \
            task_status; don't re-run the repo's full check where an agent reported it passed on \
            its last commit); if they're done, update the task summary with write_summary (short \
            bullet points), else tell the user what's left.",
            lines.join("\n")
        );
        self.tell_lead(task_id, &note, cx);
    }

    /// Types `text` into task `task_id`'s lead's terminal and submits it, if the lead is open
    /// (else it finds out with `task_status`).
    fn tell_lead(&mut self, task_id: &str, text: &str, cx: &mut Context<Self>) {
        if let Some(dir) = self.task_dir(task_id) {
            self.submit_to(&dir, text, cx);
        }
    }

    /// Types `text` into the Claude open in folder `dir` and submits it; false when none is.
    fn submit_to(&mut self, dir: &Path, text: &str, cx: &mut Context<Self>) -> bool {
        let terminal = self
            .panels
            .iter()
            .filter(|panel| panel.kind == PanelType::Claude && panel.dir == dir)
            .find_map(|panel| panel.view.clone().downcast::<TerminalView>().ok())
            .map(|view| view.read(cx).terminal().clone());
        let Some(terminal) = terminal else {
            return false;
        };
        terminal.update(cx, |terminal, _| terminal.paste(text));
        // As its own keypress a moment later, as in `send_text`: right behind the paste, Claude
        // Code would take it as part of it.
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = terminal.update(cx, |terminal, _| terminal.write(b"\r".to_vec()));
        })
        .detach();
        true
    }

    /// What the Claude open in folder `dir` is doing, as its hooks last reported; `None` when
    /// none is open or it hasn't said.
    fn claude_status(&self, dir: &Path) -> Option<agent_hook::Status> {
        let id = self.claude_in(dir)?;
        let agent = self.agents.get(&id)?;
        let reported = agent.reported.as_ref().and_then(|report| report.status);
        reported.or(agent
            .startup_stuck
            .then_some(agent_hook::Status::NeedsPermission))
    }

    /// What the Claude open in `dir` is doing, with a line on it while busy: what it works on
    /// (its progress `note` when written since it started working and fresh (`NOTE_FRESH`), else
    /// its todo list's current item) with its last tool as detail, else just its last tool. While
    /// it waits for the user, the tool (e.g. the question it asks) and the questions it asks.
    fn claude_live(&self, dir: &Path, note: Option<&task_mcp::Progress>) -> Live {
        match self.claude_in(dir).and_then(|id| self.agents.get(&id)) {
            Some(agent) => agent_live(agent, note),
            None => Live::default(),
        }
    }

    /// Where `task` is (`TaskState`).
    fn task_state_of(&self, task: &task::Task) -> TaskState {
        use agent_hook::Status;
        let agents: Vec<_> = task
            .agents
            .iter()
            .map(|agent| self.claude_status(&agent.worktree))
            .collect();
        let lead = self
            .task_dir(&task.id)
            .and_then(|dir| self.claude_status(&dir));
        let all = || agents.iter().copied().chain([lead]).flatten();
        // An auto task's lead that ended its turn with no plan or agents asked something, or
        // couldn't tell what to do: either way it waits for the user.
        let lead_waits = task.auto
            && task.plan.is_none()
            && task.agents.is_empty()
            && lead == Some(Status::Done);
        if task.archived {
            TaskState::Archived
        } else if task.done {
            TaskState::Finished
        } else if task.paused {
            TaskState::Paused
        } else if task.stage == task::Stage::Proposed {
            TaskState::Proposed
        } else if task::is_blocked(task, &self.tasks) {
            TaskState::Blocked
        } else if task.stage == task::Stage::Todo {
            TaskState::Todo
        } else if lead_waits || all().any(|status| status == Status::NeedsPermission) {
            TaskState::NeedsYou
        } else if all().any(|status| status == Status::Working) {
            TaskState::Working
        } else if task.plan.is_some() {
            TaskState::PlanReady
        } else if !task.agents.is_empty() {
            TaskState::Waiting
        } else {
            TaskState::Planning
        }
    }

    /// For the worktree at `dir` of an agent of an unfinished task: what its Claude is doing (as
    /// its hooks last reported; `None` when it isn't open or hasn't said), and whether the task
    /// is paused. `None` for other worktrees.
    pub fn task_agent_status(&self, dir: &Path) -> Option<(Option<agent_hook::Status>, bool)> {
        let task = self
            .tasks
            .iter()
            .filter(|task| !task.done)
            .find(|task| task.agents.iter().any(|agent| agent.worktree == dir))?;
        Some((self.claude_status(dir), task.paused))
    }

    /// Closes the panels in task `id`'s folder (its panel, lead, diff, review), which takes a
    /// task that isn't active off the sidebar; an active one's are only hidden (`close_panel`).
    pub fn close_task_panels(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.task_dir(id) else {
            return;
        };
        for panel in self.panels_in(&dir) {
            self.close_panel(panel, window, cx);
        }
    }

    /// Hides the panels in task `id`'s folder; the task stays listed in the sidebar.
    pub fn hide_task_panels(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.task_dir(id) else {
            return;
        };
        for panel in self.panels_in(&dir) {
            self.hide_panel(panel, window, cx);
        }
    }

    /// Whether task `id` is started and not finished (paused counts).
    pub fn task_active(&self, id: &str) -> bool {
        matches!(
            self.task_state(id),
            Some(
                TaskState::Planning
                    | TaskState::PlanReady
                    | TaskState::Working
                    | TaskState::NeedsYou
                    | TaskState::Waiting
                    | TaskState::Paused
            )
        )
    }

    /// The warnings of the PR stack branches the panels of `tab` show (`stack_updates::alerts`),
    /// each once, prefixed with the branch.
    fn tab_stack_alerts(&self, tab: &Tab, cx: &App) -> Vec<String> {
        let updates = self.stack_updates.read(cx);
        let mut lines = Vec::new();
        let mut seen = HashSet::new();
        for id in tab.panel_ids() {
            let Some(panel) = self.panel(id) else {
                continue;
            };
            if !seen.insert(panel.dir.clone()) {
                continue;
            }
            let Some((plan, ix, states)) = updates.state_of(&panel.dir) else {
                continue;
            };
            let alerts = crate::stack_updates::alerts(plan, ix, states);
            let label = plan.branches[ix].label();
            lines.extend(
                alerts
                    .lines()
                    .into_iter()
                    .map(|line| format!("{label}: {line}")),
            );
        }
        lines
    }

    /// Where task `id` is (`TaskState`), as its overview shows it.
    pub fn task_state(&self, id: &str) -> Option<TaskState> {
        let task = self.tasks.iter().find(|task| task.id == id)?;
        Some(self.task_state_of(task))
    }

    /// Pauses task `id`: interrupts (Esc, as in Claude Code) its agents and lead that are
    /// working or asking for permission, and marks it paused. Idle ones are left alone: Esc
    /// there would clear what's typed.
    fn pause_task(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let dirs = task
            .agents
            .iter()
            .map(|agent| agent.worktree.clone())
            .chain(self.task_dir(id));
        let busy: Vec<_> = dirs
            .filter(|dir| {
                self.claude_status(dir)
                    .is_some_and(|status| status != agent_hook::Status::Done)
            })
            .filter_map(|dir| self.claude_in(&dir))
            .filter_map(|panel| {
                self.panel(panel)?
                    .view
                    .clone()
                    .downcast::<TerminalView>()
                    .ok()
            })
            .map(|view| view.read(cx).terminal().clone())
            .collect();
        for terminal in busy {
            terminal.update(cx, |terminal, _| terminal.write(b"\x1b".to_vec()));
        }
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
            task.paused = true;
        }
        self.refresh_task_views(id, cx);
    }

    /// Resumes paused task `id`: asks its open agents to go on, and unmarks it.
    fn resume_task(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        task.paused = false;
        let worktrees: Vec<_> = task
            .agents
            .iter()
            .map(|agent| agent.worktree.clone())
            .collect();
        let mut closed = Vec::new();
        for worktree in worktrees {
            if !self.submit_to(&worktree, "Continue where you left off.", cx) {
                closed.push(worktree);
            }
        }
        if !closed.is_empty() {
            let text = format!(
                "{} of its agents isn't open, so it wasn't asked to go on; open it from the task \
                overview",
                closed.len()
            );
            self.report(Level::Info, text, cx);
        }
        self.refresh_task_views(id, cx);
    }

    /// Where the PR agent in `worktree` is in a stack of PR task `id`'s PRs, for its lead's
    /// `task_status`: position from the bottom, what it lacks of the branches below, uncommitted
    /// changes, and the last update's step there (or why it was refused).
    fn stack_status(&self, id: &str, worktree: &Path, cx: &App) -> Option<serde_json::Value> {
        let updates = self.stack_updates.read(cx);
        let plan = (updates.plans().iter())
            .find(|plan| plan.task.as_deref() == Some(id) && plan.shows_in(worktree))?;
        let ix = (plan.branches.iter())
            .position(|branch| branch.worktree.as_deref() == Some(worktree))?;
        let labels: Vec<String> = plan.branches.iter().map(|branch| branch.label()).collect();
        let mut json = serde_json::json!({
            "position": ix + 1,
            "of": plan.branches.len(),
            "stack": labels.join(" → "),
            "top": ix + 1 == plan.branches.len(),
        });
        if let Some((_, _, states)) = updates.state_of(worktree) {
            let behind = states[ix].behind.map(|below| plan.branches[below].label());
            json["behind"] = serde_json::json!(behind);
            json["uncommitted"] = serde_json::json!(states[ix].dirty);
        }
        if let Some((_, run)) = updates.run_of(worktree) {
            json["update"] = serde_json::json!(run.title());
            json["update_step"] = serde_json::json!(run.steps.get(ix).map(|step| step.label()));
            if let Some(refusal) = &run.refusal {
                json["update_refused"] = serde_json::json!(refusal.to_string());
            }
        }
        Some(json)
    }

    /// Writes each task's `status.json` (`task_mcp::STATUS_FILE`) for its lead's `task_status`:
    /// its agents, where they work, what they're doing and their summaries, in the background.
    fn write_task_status(&mut self, cx: &mut Context<Self>) {
        let mut files = Vec::new();
        for task in self.tasks.iter().filter(|task| !task.agents.is_empty()) {
            let Some(dir) = self.task_dir(&task.id) else {
                continue;
            };
            let agents: Vec<_> = task
                .agents
                .iter()
                .map(|agent| {
                    let status = self
                        .panels
                        .iter()
                        .filter(|panel| panel.dir == agent.worktree)
                        .find_map(|panel| self.agents.get(&panel.id))
                        .map(|running| {
                            match running.reported.as_ref().and_then(|report| report.status) {
                                Some(agent_hook::Status::Working) => "working",
                                Some(agent_hook::Status::NeedsPermission) => {
                                    "needs the user: a permission or a question"
                                }
                                Some(agent_hook::Status::Done) => "done, waiting for input",
                                None => "started",
                            }
                        })
                        .unwrap_or("not running");
                    // A PR task's PR agent no Claude ran in yet: a plan can still name it.
                    let waiting = status == "not running" && agent.session.is_none();
                    let mut json = serde_json::json!({
                        "name": agent.name,
                        "repo": agent.repo,
                        "branch": agent.branch,
                        "worktree": agent.worktree,
                        "status": if waiting { "waiting for its first work" } else { status },
                        "waiting": waiting,
                        "summary": agent.work_summary,
                    });
                    if let Some(stack) = self.stack_status(&task.id, &agent.worktree, cx) {
                        json["stack"] = stack;
                    }
                    json
                })
                .collect();
            let json = serde_json::json!({"task": task.id, "agents": agents}).to_string();
            let file = dir.join(task_mcp::STATUS_FILE);
            // Agents' hooks report every tool call; most change nothing here.
            if self.status_written.get(&file) != Some(&json) {
                files.push((file, json));
            }
        }
        // The workspace's tasks, for its Claude's `propose_task` to check what one depends on,
        // and to see what it updates.
        if let Some(own) = self.own_dir() {
            let tasks: Vec<_> = (self.tasks.iter())
                .map(|task| {
                    serde_json::json!({
                        "id": task.id,
                        "title": task.title,
                        "summary": task.summary,
                        "stage": task.stage,
                        "state": self.task_state_of(task).label(),
                        "archived": task.archived,
                        "depends_on": task.depends_on,
                    })
                })
                .collect();
            let json = serde_json::Value::Array(tasks).to_string();
            let file = own.join(task_mcp::TASKS_FILE);
            if self.status_written.get(&file) != Some(&json) {
                files.push((file, json));
            }
        }
        for (file, json) in &files {
            self.status_written.insert(file.clone(), json.clone());
        }
        if files.is_empty() {
            return;
        }
        self.status_batch += 1;
        let (batch, written) = (self.status_batch, self.status_files.clone());
        cx.background_spawn(async move {
            // One batch at a time (they share the temp file), and a later one's never replaced.
            let Ok(mut written) = written.lock() else {
                return;
            };
            for (file, json) in files {
                if written.get(&file).is_some_and(|last| *last > batch) {
                    continue;
                }
                written.insert(file.clone(), batch);
                if let Some(dir) = file.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                // Whole, then renamed, so the MCP server never reads half of it.
                let tmp = file.with_extension("json.tmp");
                let _ = std::fs::write(&tmp, json).and_then(|_| std::fs::rename(&tmp, &file));
            }
        })
        .detach();
    }

    /// Makes a task from what New task's form `view` holds: its folder with the files copied in
    /// (in the background), then the form shows the task and its lead starts.
    fn start_task(
        &mut self,
        view: Entity<TaskView>,
        draft: Draft,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let taken: Vec<&str> = self.tasks.iter().map(|task| task.id.as_str()).collect();
        // A PR task's lead has something to go on without one.
        let summary = match draft.summary.trim() {
            "" if !draft.prs.is_empty() => task::PR_DEFAULT_SUMMARY,
            summary => summary,
        };
        let made = task::Task::new(&draft.id, &draft.title, summary, &draft.links, &taken);
        let made = made.and_then(|task| {
            task::check_depends_on(&task.id, &draft.depends_on, &self.tasks)?;
            Ok(task)
        });
        let task = match made {
            Ok(task) => task::Task {
                prs: draft.prs.clone(),
                depends_on: draft.depends_on.clone(),
                ..task
            },
            Err(err) => {
                view.update(cx, |view, cx| view.set_error(err, cx));
                return;
            }
        };
        let Some(dir) = self.task_dir(&task.id) else {
            let err = "There's no home folder to keep the task in.".to_string();
            view.update(cx, |view, cx| view.set_error(err, cx));
            return;
        };
        let id = task.id.clone();
        let run = draft.run;
        // Taken now, so another form can't make the same id while the files are copied.
        self.tasks.push(task);
        let (folder, files) = (dir.clone(), draft.files);
        let copied = cx.background_spawn(async move {
            std::fs::create_dir_all(&folder).map_err(|err| {
                format!("Can't make the task's folder {}: {err}", folder.display())
            })?;
            Ok(task::copy_files(&files, &folder))
        });
        cx.spawn_in(window, async move |this, cx| {
            let copied = copied.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if this.task_made(view, &id, dir, copied, window, cx) && run {
                    this.run_task(&id, window, cx);
                }
            });
        })
        .detach();
    }

    /// Task `id`'s folder `dir` is made with its files `copied` in (names, problems): New task's
    /// form `view` turns into the task's panel, to do until its Start starts the lead; in
    /// canvas mode the form closes and the task's node takes its place
    /// (`canvas_form_made`). False when the task wasn't made after all.
    fn task_made(
        &mut self,
        view: Entity<TaskView>,
        id: &str,
        dir: PathBuf,
        copied: Result<(Vec<String>, Vec<String>), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let (names, problems) = match copied {
            Ok(copied) => copied,
            Err(err) => {
                self.tasks.retain(|task| task.id != id);
                view.update(cx, |view, cx| view.set_error(err, cx));
                return false;
            }
        };
        for problem in problems {
            self.report(Level::Warning, problem, cx);
        }
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return false;
        };
        task.files = names;
        let task = task.clone();
        let panel = self
            .panels
            .iter_mut()
            .find(|panel| panel.view.entity_id() == view.entity_id());
        if let Some(panel) = panel {
            // Its header then reads "Overview · <task id>".
            panel.title = "Overview".into();
            panel.dir = dir.clone();
        }
        view.update(cx, |view, cx| view.show_task(task, dir, cx));
        self.refresh_task_views(id, cx);
        if self.canvas_mode() {
            self.canvas_form_made(view.entity_id(), id, window, cx);
        }
        true
    }

    /// Focuses task `id`'s lead, else reopens it (`open_task_claude`).
    /// A PR task's PR branches are checked out first (`check_out_prs`).
    pub fn open_lead(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.task_dir(id) else {
            return;
        };
        let started =
            (self.tasks.iter()).any(|task| task.id == id && task.stage == task::Stage::Started);
        if !started && self.check_out_prs(id, AfterCheckout::Lead, window, cx) {
            return;
        }
        // Starting its lead starts a task that was to do.
        if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id)
            && task.stage != task::Stage::Started
        {
            task.stage = task::Stage::Started;
            self.refresh_task_views(id, cx);
            self.canvas_start_flow(id, cx);
            // On the canvas its lead node shows it; its panel opens from the node's menu.
            if self.canvas_mode() && self.claude_in(&dir).is_none() {
                self.open_hidden.insert(dir.clone());
            }
        }
        match self.claude_in(&dir) {
            Some(lead) => self.focus_panel_id(lead, window, cx),
            None => self.open_task_claude(dir, window, cx),
        }
    }

    /// Runs to-do task `id` in auto mode: its lead starts in the background (its panel opens
    /// hidden, listed in the sidebar and on the task), and the plans it proposes start their
    /// agents right away, also in the background (`auto_start`). A PR task's PR branches are
    /// checked out first (`check_out_prs`).
    pub fn run_task(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(dir) = self.task_dir(id) else {
            return;
        };
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        if task.stage != task::Stage::Todo {
            return;
        }
        if self.check_out_prs(id, AfterCheckout::Run, window, cx) {
            return;
        }
        let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) else {
            return;
        };
        task.stage = task::Stage::Started;
        task.auto = true;
        self.refresh_task_views(id, cx);
        self.canvas_start_flow(id, cx);
        if self.claude_in(&dir).is_none() {
            self.open_hidden.insert(dir.clone());
            self.open_task_claude(dir, window, cx);
        }
    }

    /// Starts to-do task `id`'s lead (`open_lead`), or runs it (`run`: `run_task`); when it's
    /// blocked on a dependency not done yet, after the user confirms.
    pub fn start_or_confirm(
        &mut self,
        id: &str,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let waits = (self.tasks.iter())
            .find(|task| task.id == id && task::is_blocked(task, &self.tasks))
            .map(|task| task::waiting_on(task, &self.tasks).join(", "));
        let id = id.to_string();
        let go = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| match run {
            true => this.run_task(&id, window, cx),
            false => this.open_lead(&id, window, cx),
        };
        match waits {
            None => go(self, window, cx),
            Some(waits) => confirm(
                "Start anyway?",
                &format!(
                    "It depends on {waits}, not done yet. Its agents start from what their \
                    branches have now."
                ),
                "Start anyway",
                window,
                cx,
                go,
            ),
        }
    }

    /// Runs task `id`'s chain: every task it depends on (directly or not) and itself that isn't
    /// done or started yet is queued (`chained`), and the ones whose dependencies are done run
    /// now (`run_unblocked`); the others run as their dependencies get done.
    pub fn run_chain(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        for link in task::chain(id, &self.tasks) {
            let Some(task) = self.tasks.iter_mut().find(|task| task.id == link) else {
                continue;
            };
            // Started ones go on by themselves; archived ones are put away, as done ones.
            if task.is_done() || task.archived || task.stage == task::Stage::Started {
                continue;
            }
            // Proposed ones too: the user runs the chain they're in.
            task.stage = task::Stage::Todo;
            task.chained = true;
        }
        self.run_unblocked(window, cx);
        self.refresh_all_task_views(cx);
    }

    /// Takes task `id` and the tasks depending on it off the chain they're queued in.
    pub fn stop_chain(&mut self, id: &str, cx: &mut Context<Self>) {
        let mut ids = task::dependents(id, &self.tasks);
        ids.push(id.to_string());
        for task in self.tasks.iter_mut().filter(|task| ids.contains(&task.id)) {
            task.chained = false;
        }
        self.refresh_all_task_views(cx);
    }

    /// Runs (auto mode) the tasks queued by "Run chain" whose dependencies are all done now.
    fn run_unblocked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready: Vec<String> = (self.tasks.iter())
            .filter(|task| task.chained && task.stage == task::Stage::Todo && !task.done)
            .filter(|task| task::waiting_on(task, &self.tasks).is_empty())
            .map(|task| task.id.clone())
            .collect();
        for id in ready {
            if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
                task.chained = false;
            }
            self.run_task(&id, window, cx);
        }
    }

    /// `refresh_task_views` for every task: a dependency's state shows on its dependents.
    fn refresh_all_task_views(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<String> = self.tasks.iter().map(|task| task.id.clone()).collect();
        for id in ids {
            self.refresh_task_views(&id, cx);
        }
        self.write_task_status(cx);
    }

    /// The Claude panel open in folder `dir`, if any.
    fn claude_in(&self, dir: &Path) -> Option<PanelId> {
        self.panels
            .iter()
            .find(|panel| panel.kind == PanelType::Claude && panel.dir == dir)
            .map(|panel| panel.id)
    }

    /// Panel of the workspace agent (the workspace Claude), while it runs.
    pub fn workspace_agent(&self) -> Option<PanelId> {
        self.claude_in(&self.claude_dir()?)
    }

    /// Focuses the workspace agent, else starts it again in the session last saved in its
    /// folder (a new one without).
    pub fn open_workspace_agent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match (self.workspace_agent(), self.claude_dir()) {
            (Some(id), _) => self.focus_panel_id(id, window, cx),
            (None, Some(dir)) => self.open_task_claude(dir, window, cx),
            (None, None) => {}
        }
    }

    /// The Claude session a task's lead (in its folder `dir`) or agent (in its worktree `dir`)
    /// was last in; `None` outside tasks or before it had one.
    fn task_session(&self, dir: &Path) -> Option<Option<Uuid>> {
        if let Some(task) = self.task_in(dir) {
            return Some(task.lead);
        }
        let agents = self.tasks.iter().flat_map(|task| &task.agents);
        agents
            .into_iter()
            .find(|agent| agent.worktree == dir)
            .map(|agent| agent.session)
    }

    /// Opens Claude in `dir`. In a task's folder or an agent's worktree with no Claude open
    /// there, that's the lead or agent coming back (`open_task_claude`); else a new session.
    fn open_claude_in(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.task_session(&dir).is_some() && self.claude_in(&dir).is_none() {
            self.open_task_claude(dir, window, cx);
        } else {
            self.new_claude(dir, window, cx);
        }
    }

    /// Reopens the lead (in task folder `dir`) or agent (in worktree `dir`) of a task, or the
    /// workspace agent (in `claude_dir`, no session kept: the folder's last): resumes
    /// (or attaches to) the session it was last in if Claude Code saved it, else the last one
    /// saved in that folder (agents from before sessions were kept), checked in the background;
    /// else starts a new one. Sent its `comeback_message`; the lead is told an agent came back.
    fn open_task_claude(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.reopen_task_claude(dir, None, window, cx);
    }

    /// `open_task_claude`, sent `follow_up` instead when given (the lead then isn't told: it
    /// hears of the follow-up from `agents_made`).
    fn reopen_task_claude(
        &mut self,
        dir: PathBuf,
        follow_up: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let last = self.task_session(&dir).flatten();
        let projects = self.claude_projects.clone();
        let folder = dir.clone();
        let saved = cx.background_spawn(async move {
            let projects = projects?;
            last.filter(|&last| crate::state::session_exists(&projects, last))
                .or_else(|| crate::state::latest_session(&projects, &folder))
        });
        let followed_up = follow_up.is_some();
        cx.spawn_in(window, async move |this, cx| {
            let saved = saved.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (session, resume) = match saved {
                    Some(session) => (session, true),
                    None => (Uuid::new_v4(), false),
                };
                let open = |worktree: &Path| this.claude_in(worktree).is_some();
                let message = match follow_up {
                    Some(message) => Some(message),
                    None => this.comeback_message(&dir, resume, false, open),
                };
                if this
                    .open_claude(session, resume, message.as_deref(), dir.clone(), window, cx)
                    .is_none()
                {
                    return;
                }
                this.remember_session(&dir, session, cx);
                if let Some((task, name)) = this.active_task_agent(&dir).filter(|_| !followed_up) {
                    let what = if resume {
                        "resumed and asked to continue (or reattached, if it kept running in \
                        the background)"
                    } else {
                        "started in a new session, told to read its brief"
                    };
                    let text = format!("Plex: your agent {name} was reopened: {what}.");
                    this.tell_lead(&task, &text, cx);
                }
            });
        })
        .detach();
    }

    /// What a task's lead (in its folder `dir`) or agent (in its worktree `dir`) coming back in
    /// a new session (`resume` false) or a resumed one is told: a new one what it was told at
    /// its start; a resumed one, if its task is active, to go on (a lead also which of its
    /// agents are `open`, after a Plex restart or not). `None` for other Claudes.
    fn comeback_message(
        &self,
        dir: &Path,
        resume: bool,
        restarted: bool,
        open: impl Fn(&Path) -> bool,
    ) -> Option<String> {
        if let Some(task) = self.task_in(dir) {
            if !resume {
                return Some(LEAD_MESSAGE.to_string());
            }
            if !task_active(task) {
                return None;
            }
            let agents: Vec<_> = task
                .agents
                .iter()
                .map(|agent| (agent.name.as_str(), open(&agent.worktree)))
                .collect();
            return Some(lead_resumed_message(restarted, &agents));
        }
        let (task, agent) = self.tasks.iter().find_map(|task| {
            let agent = task.agents.iter().find(|agent| agent.worktree == dir)?;
            Some((task, agent))
        })?;
        if !resume {
            let brief = self
                .task_dir(&task.id)?
                .join("agents")
                .join(format!("{}.md", agent.name));
            return Some(brief_message(&brief));
        }
        task_active(task).then(|| AGENT_RESUMED.to_string())
    }

    /// Task id and agent name of the agent working in worktree `dir`, if its task is active.
    fn active_task_agent(&self, dir: &Path) -> Option<(String, String)> {
        self.tasks
            .iter()
            .filter(|task| task_active(task))
            .find_map(|task| {
                let agent = task.agents.iter().find(|agent| agent.worktree == dir)?;
                Some((task.id.clone(), agent.name.clone()))
            })
    }

    /// The agent in panel `id` (`session`) stopped (`how`): if it's a task's own agent and the
    /// task is active, its lead is told.
    fn agent_stopped(
        &mut self,
        id: PanelId,
        session: Option<Uuid>,
        how: &str,
        cx: &mut Context<Self>,
    ) {
        let Some(dir) = self.panel(id).map(|panel| panel.dir.clone()) else {
            return;
        };
        // Not another Claude the user opened in its worktree.
        if session.is_none() || self.task_session(&dir) != Some(session) {
            return;
        }
        let Some((task, name)) = self.active_task_agent(&dir) else {
            return;
        };
        let text = format!(
            "Plex: your agent {name} stopped ({how}) and isn't running; the user can reopen it \
            from the task overview."
        );
        self.tell_lead(&task, &text, cx);
        self.write_task_status(cx);
    }

    /// Records `session` as the one the task lead or agent in `dir` is in, to resume it once
    /// its panel was closed.
    fn remember_session(&mut self, dir: &Path, session: Uuid, cx: &mut Context<Self>) {
        let lead = self.task_in(dir).map(|task| task.id.clone());
        for task in &mut self.tasks {
            if lead.as_ref() == Some(&task.id) {
                task.lead = Some(session);
            }
            for agent in task.agents.iter_mut().filter(|agent| agent.worktree == dir) {
                agent.session = Some(session);
            }
        }
        cx.notify();
    }

    /// Opens `path` at `line` in Zed, in the background; a failure goes to the status bar.
    fn open_in_editor(&mut self, path: PathBuf, line: Option<u32>, cx: &mut Context<Self>) {
        let open = cx.background_spawn(async move { file_view::open_in_zed(&path, line) });
        cx.spawn(async move |this, cx| {
            let (level, text) = match open.await {
                Ok(()) => return,
                Err(ZedError::NotFound) => (
                    Level::Warning,
                    "The `zed` command isn't on PATH. In Zed, run \"cli: install\" from the \
                     command palette."
                        .to_string(),
                ),
                Err(ZedError::Failed(err)) => (Level::Error, err),
            };
            let _ = this.update(cx, |this, cx| this.report(level, text, cx));
        })
        .detach();
    }

    /// Opens a diff to the right of the focused panel, of the repo `dir` is in; without one,
    /// of the last focused terminal's (else the focused panel's worktree); with `reuse`, focuses
    /// that repo's open diff instead if there's one.
    fn add_diff(
        &mut self,
        dir: Option<PathBuf>,
        reuse: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dir = dir
            .or_else(|| self.terminal_dir(cx))
            .unwrap_or_else(|| self.default_dir());
        // The repo root, so a terminal in a subfolder shares the repo's comments. Outside a
        // repo the diff shows git's error for `dir`.
        let root = cx.background_spawn(async move { git::repo_root(&dir).unwrap_or(dir) });
        cx.spawn_in(window, async move |this, cx| {
            let root = root.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // From "Open" (the sidebar, a task's agent); ⇧⌘G's New diff always opens one.
                let matches = |view: &DiffView, _: &App| view.repo() == &root;
                if reuse
                    && this
                        .focus_open(PanelType::Diff, matches, window, cx)
                        .is_some()
                {
                    return;
                }
                // Checked here, after the wait, so quick repeated presses can't pass it.
                if !this.at_limit(&[PanelType::Diff], "diff panels", cx) {
                    this.open_diff(root, window, cx);
                }
            });
        })
        .detach();
    }

    /// Current directory of the last focused terminal, if it's still open.
    fn terminal_dir(&self, cx: &gpui::App) -> Option<PathBuf> {
        let view = self
            .panel(self.input_target?)?
            .view
            .clone()
            .downcast::<TerminalView>()
            .ok()?;
        view.read(cx).terminal().read(cx).current_dir()
    }

    /// Opens a diff of `repo` to the right of the focused panel.
    pub fn open_diff(
        &mut self,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelId {
        let view = self.diff_view(repo.clone(), None, window, cx);
        self.add_panel(PanelType::Diff, "Diff".into(), repo, view, window, cx)
    }

    /// The Diff panel of `repo` showing one of its commits, focused, else a new one (`None` at
    /// the panel limit): for `canvas_open_commit`.
    pub(super) fn open_commit_diff(
        &mut self,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Entity<DiffView>> {
        let matches = |view: &DiffView, _: &App| view.repo() == &repo && view.commit_mode();
        if let Some((_, view)) = self.focus_open(PanelType::Diff, matches, window, cx) {
            return Some(view);
        }
        if self.at_limit(&[PanelType::Diff], "diff panels", cx) {
            return None;
        }
        let view = self.diff_view(repo.clone(), None, window, cx);
        self.add_panel(
            PanelType::Diff,
            "Diff".into(),
            repo,
            view.clone(),
            window,
            cx,
        );
        Some(view)
    }

    /// A diff of `repo`, wired to the workspace; what it sends goes to the agent in `to` (else
    /// the last focused terminal).
    fn diff_view(
        &mut self,
        repo: PathBuf,
        to: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffView> {
        let review = self.review(repo.clone(), cx);
        let view = cx.new(|cx| DiffView::new(review, cx));
        // A dependent task agent's branch mode shows only its own changes, like its PR.
        let dependency = self.agent_base(&repo).cloned();
        view.update(cx, |view, cx| view.set_dependency(dependency, cx));
        self.forward_sends(&view, to, DiffView::sent, window, cx);
        cx.subscribe_in(&view, window, move |this, _, _: &OpenReview, window, cx| {
            this.open_review(repo.clone(), window, cx);
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &OpenFolder, window, cx| {
                this.retarget_diff(view, event.0.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &OpenFile, window, cx| {
            this.open_file(event.path.clone(), event.lines.clone(), window, cx);
        })
        .detach();
        view
    }

    /// Shows `repo` in the panel of diff `old`, keeping the panel's place in the layout.
    fn retarget_diff(
        &mut self,
        old: &Entity<DiffView>,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if old.read(cx).repo() == &repo {
            return;
        }
        let Some(id) = self
            .panels
            .iter()
            .find(|panel| panel.view.entity_id() == old.entity_id())
            .map(|panel| panel.id)
        else {
            return;
        };
        let view = self.diff_view(repo.clone(), None, window, cx);
        // Drops the old view, which stops its file watcher.
        self.replace_view(id, PanelType::Diff, "Diff", repo, view, true, window, cx);
    }

    /// Comments for `repo`, created on first use.
    fn review(&mut self, repo: PathBuf, cx: &mut Context<Self>) -> Entity<Review> {
        if let Some(review) = self.reviews.get(&repo) {
            return review.clone();
        }
        let review = cx.new(|_| Review::new(repo));
        self.add_review_entity(review.clone(), cx);
        review
    }

    fn add_review_entity(&mut self, review: Entity<Review>, cx: &mut Context<Self>) {
        // Comments are part of the workspace's saved state; `Workspaces` saves on notify.
        cx.observe(&review, |_, _, cx| cx.notify()).detach();
        let repo = review.read(cx).repo.clone();
        self.reviews.insert(repo, review);
    }

    /// Opens the code review panel of the repo `dir` is in (else the focused panel's worktree).
    fn add_review(&mut self, dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dir.unwrap_or_else(|| self.default_dir());
        // The repo root, so it shares comments with the repo's diffs (also resolved to it).
        let root = cx.background_spawn(async move { git::repo_root(&dir).unwrap_or(dir) });
        cx.spawn_in(window, async move |this, cx| {
            let root = root.await;
            let _ = this.update_in(cx, |this, window, cx| this.open_review(root, window, cx));
        })
        .detach();
    }

    /// Focuses the code review panel of `repo`, or opens one to the right of the focused panel.
    pub fn open_review(
        &mut self,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<PanelId> {
        let review = self.review(repo.clone(), cx);
        let matches = |view: &ReviewView, _: &App| view.review() == &review;
        if let Some((id, _)) = self.focus_open(PanelType::Review, matches, window, cx) {
            return Some(id);
        }
        if self.at_limit(&[PanelType::Review], "code review panels", cx) {
            return None;
        }
        let view = self.review_view(repo.clone(), None, window, cx);
        let id = self.add_panel(
            PanelType::Review,
            "Code review".into(),
            repo,
            view,
            window,
            cx,
        );
        Some(id)
    }

    /// A code review of `repo`, wired to the workspace; what it sends goes to the agent in `to`
    /// (else the last focused terminal).
    fn review_view(
        &mut self,
        repo: PathBuf,
        to: Option<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ReviewView> {
        let review = self.review(repo, cx);
        let view = cx.new(|cx| ReviewView::new(review, cx));
        // Kept when there's no terminal to send to, so nothing typed is lost.
        self.forward_sends(&view, to, ReviewView::sent, window, cx);
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &ShowComment, window, cx| {
                let review = view.read(cx).review().clone();
                this.show_comment(review, event.0, window, cx);
            },
        )
        .detach();
        view
    }

    /// Scrolls the repo's diff panel to comment `id` and focuses it, opening a diff if none is.
    fn show_comment(
        &mut self,
        review: Entity<Review>,
        id: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let matches = |view: &DiffView, _: &App| view.review() == &review;
        let mut open = self.focus_open(PanelType::Diff, matches, window, cx);
        if open.is_none() {
            if self.at_limit(&[PanelType::Diff], "diff panels", cx) {
                return;
            }
            let repo = review.read(cx).repo.clone();
            self.open_diff(repo, window, cx);
            open = self.focus_open(PanelType::Diff, matches, window, cx);
        }
        let Some((_, view)) = open else {
            return;
        };
        view.update(cx, |view, cx| view.reveal_comment(id, cx));
    }

    /// Sends what `view` emits (`SendText`) with `send_text` to the agent in `to`, then calls
    /// `sent` on it once it's there.
    fn forward_sends<V: EventEmitter<SendText> + 'static>(
        &mut self,
        view: &Entity<V>,
        to: Option<PathBuf>,
        sent: fn(&mut V, &mut Context<V>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe_in(
            view,
            window,
            move |this, view, event: &SendText, window, cx| {
                if this.send_text(&event.text, event.new_line, to.as_deref(), window, cx) {
                    view.update(cx, sent);
                }
            },
        )
        .detach();
    }

    /// Pastes `text` into the agent working in folder `to` (its Claude, else a terminal there),
    /// or without `to` into the terminal that last had focus (or the first one), and focuses it
    /// so the user can keep typing around it; `new_line` moves the input to a fresh line after
    /// it. Returns false (and shows why) without a terminal.
    pub fn send_text(
        &mut self,
        text: &str,
        new_line: bool,
        to: Option<&Path>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let target = match to {
            Some(dir) => self.terminal_in(dir),
            None => self.send_target(),
        };
        let Some((panel, view)) = target else {
            let text = match to {
                Some(dir) => format!("Open a terminal in {} to send to.", dir.display()),
                None => "Open a terminal to send to.".to_string(),
            };
            self.report(Level::Error, text, cx);
            return false;
        };
        let focus_handle = panel.focus_handle.clone();
        let terminal = view.read(cx).terminal().clone();
        terminal.update(cx, |terminal, _| terminal.paste(text));
        if new_line {
            // As its own keypress a moment later: arriving right behind the paste, Claude Code
            // took ESC and CR as separate keys and submitted.
            cx.spawn(async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(150))
                    .await;
                let _ = terminal.update(cx, |terminal, _| terminal.new_line());
            })
            .detach();
        }
        window.focus(&focus_handle);
        cx.notify();
        true
    }

    /// Types `answer` into the Claude open in folder `dir`, as its prompt takes it (checked with
    /// Claude Code 2.1.308): a question's option by its number; a free answer by the number of
    /// its "Type something." (right after the options), the text, then Enter; a permission's
    /// "Yes" by 1 (always its first choice), and "No" by Esc.
    pub fn answer_claude(&mut self, dir: &Path, answer: &Answer, cx: &mut Context<Self>) {
        let Some(panel) = self
            .claude_in(dir)
            .and_then(|id| self.panels.iter().find(|panel| panel.id == id))
        else {
            return;
        };
        let Ok(view) = panel.view.clone().downcast::<TerminalView>() else {
            return;
        };
        let terminal = view.read(cx).terminal().clone();
        let key = match answer {
            Answer::Option(ix) => (ix + 1).to_string(),
            Answer::Text { options, .. } => (options + 1).to_string(),
            Answer::Allow => "1".to_string(),
            Answer::Deny => "\x1b".to_string(),
        };
        terminal.update(cx, |terminal, _| terminal.write(key.into_bytes()));
        if let Answer::Text { text, .. } = answer {
            // Each a moment after the one before, as keys of their own: Claude Code takes input
            // arriving together as one (see `send_text`).
            let text = agent_hook::clean(text);
            cx.spawn(async move |_, cx| {
                let pause = Duration::from_millis(150);
                cx.background_executor().timer(pause).await;
                let _ = terminal.update(cx, |terminal, _| terminal.paste(&text));
                cx.background_executor().timer(pause).await;
                let _ = terminal.update(cx, |terminal, _| terminal.write(b"\r".to_vec()));
            })
            .detach();
        }
    }

    /// Terminal panel in folder `dir`: its Claude if one runs there, else a shell.
    fn terminal_in(&self, dir: &Path) -> Option<(&Panel, Entity<TerminalView>)> {
        let terminals = || {
            self.panels
                .iter()
                .filter(|panel| panel.dir == dir)
                .filter_map(|panel| {
                    let view = panel.view.clone().downcast::<TerminalView>().ok()?;
                    Some((panel, view))
                })
        };
        terminals()
            .find(|(panel, _)| panel.kind == PanelType::Claude)
            .or_else(|| terminals().next())
    }

    /// Terminal panel `send_text` pastes into: the one that last had focus, else the first.
    fn send_target(&self) -> Option<(&Panel, Entity<TerminalView>)> {
        let terminal = |id: PanelId| {
            let panel = self.panel(id)?;
            let view = panel.view.clone().downcast::<TerminalView>().ok()?;
            Some((panel, view))
        };
        // The last-focused terminal may have been closed or hidden since.
        let shown = self.input_target.filter(|id| !self.is_hidden(*id));
        shown.and_then(terminal).or_else(|| {
            let ids = self.layout()?.panel_ids();
            ids.into_iter().find_map(terminal)
        })
    }

    /// Shows an error and returns true when the limit for `kinds` (`max_terminals` or
    /// `MAX_TASK_PANELS`, `MAX_PANELS_PER_KIND`) of panels (named `what`) are open.
    fn at_limit(&mut self, kinds: &[PanelType], what: &str, cx: &mut Context<Self>) -> bool {
        let max = if kinds.contains(&PanelType::Terminal) {
            self.max_terminals
        } else if kinds == [PanelType::Task] {
            MAX_TASK_PANELS
        } else {
            MAX_PANELS_PER_KIND
        };
        let open = self
            .panels
            .iter()
            .filter(|panel| kinds.contains(&panel.kind))
            .count();
        if open < max {
            return false;
        }
        let text = format!("At most {max} {what} can be open. Close one first.");
        self.report(Level::Error, text, cx);
        true
    }

    /// Focuses the first open panel of `kind` whose view `V` `matches` (showing it if hidden)
    /// and returns it; `None` when there's none, for the caller to open one.
    fn focus_open<V: 'static>(
        &mut self,
        kind: PanelType,
        matches: impl Fn(&V, &App) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<(PanelId, Entity<V>)> {
        let (id, view) = self
            .panels
            .iter()
            .filter(|panel| panel.kind == kind)
            .find_map(|panel| {
                let view = panel.view.clone().downcast::<V>().ok()?;
                matches(view.read(cx), cx).then_some((panel.id, view))
            })?;
        // Through `focus_panel_id` so a hidden panel is shown again.
        self.focus_panel_id(id, window, cx);
        Some((id, view))
    }

    fn add_panel<V: Render + Focusable>(
        &mut self,
        kind: PanelType,
        title: String,
        dir: PathBuf,
        view: Entity<V>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> PanelId {
        let id = self.next_id();
        let panel = Panel::new(id, kind, title, dir, view, cx);
        self.add_panel_with_id(panel, window, cx);
        id
    }

    /// Puts `view` (of `kind`, titled `title`, in `dir`) in panel `id`, keeping its place in the
    /// layout and dropping the old view; focused if `focus`.
    #[allow(clippy::too_many_arguments)]
    fn replace_view<V: Render + Focusable>(
        &mut self,
        id: PanelId,
        kind: PanelType,
        title: &str,
        dir: PathBuf,
        view: Entity<V>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = self.panels.iter_mut().find(|panel| panel.id == id) else {
            return;
        };
        *panel = Panel::new(id, kind, title.to_string(), dir, view, cx);
        let focus_handle = panel.focus_handle.clone();
        // The new focus handle needs its own listener, or focusing it won't make it active.
        self.track_active(id, &focus_handle, window, cx);
        if focus {
            window.focus(&focus_handle);
        }
        cx.notify();
    }

    /// `add_panel` for a panel with an id already taken from `next_id`.
    fn add_panel_with_id(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        let id = panel.id;
        // Opened in the background (`open_hidden`): not focused, and hidden unless its task has
        // a tab, where it goes without switching to it.
        if self.opening_hidden {
            if let Some(tab) = self
                .task_owning(&panel.dir)
                .and_then(|task| self.task_tab(task))
            {
                let layout = self.tabs[tab].layout.as_ref();
                let target = layout.and_then(|layout| layout.panel_ids().last().copied());
                self.insert_right_of(tab, target, id);
            }
            self.track_active(id, &panel.focus_handle, window, cx);
            self.panels.push(panel);
            cx.notify();
            return;
        }
        // In canvas mode it opens on the canvas, by its agent's or task's node.
        if self.canvas_mode() {
            window.focus(&panel.focus_handle);
            self.active_panel = Some(id);
            self.track_active(id, &panel.focus_handle, window, cx);
            self.panels.push(panel);
            self.canvas_show_panel(id, cx);
            return;
        }
        // A task's panel opens in the task's tab when it has one, shown with it; some in their
        // own tab.
        let tab = self.tab_to_open(panel.kind, &panel.dir);
        self.set_active_tab(tab);
        // A tab already showing that many isn't split further; replaces any popup there was.
        let popup = self.shown_count() >= POPUP_AT_PANELS;
        // Pick the split target before focus moves to the new panel.
        let target = self
            .focused_panel(window, cx)
            .filter(|id| self.is_shown(*id))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        window.focus(&panel.focus_handle);
        // Set here too: the listener below only starts after this focus change.
        self.active_panel = Some(id);
        self.track_active(id, &panel.focus_handle, window, cx);
        if popup {
            self.popup = Some(id);
        } else {
            self.insert_right_of(self.active_tab, target, id);
        }
        self.panels.push(panel);
        cx.notify();
    }

    /// Keeps `active_panel` on panel `id` while `focus_handle` (its content) has focus.
    fn track_active(
        &self,
        id: PanelId,
        focus_handle: &FocusHandle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.on_focus_in(focus_handle, window, move |this, _, cx| {
            this.set_active_panel(id);
            cx.notify();
        })
        .detach();
    }

    /// The user closes panel `id` (⌘W, its header's X): `close_panel`, but a panel with a
    /// running Claude is only hidden, as closing it stops the agent (`close_agent` does that).
    fn ask_close_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.agents.contains_key(&id) {
            self.hide_panel(id, window, cx);
        } else {
            self.close_panel(id, window, cx);
        }
    }

    /// Whether closing panel `id` (⌘W, its node's ×) only hides it, as `ask_close_panel`
    /// does: an agent's, the workspace agent's and an active task's stay around.
    pub fn close_hides(&self, id: PanelId) -> bool {
        self.agents.contains_key(&id) || self.close_panel_hides(id)
    }

    // `close_panel`'s panels that are only hidden.
    fn close_panel_hides(&self, id: PanelId) -> bool {
        // An active task's panel stays too, as its sidebar row does.
        let active_task = self.panel(id).is_some_and(|panel| {
            panel.kind == PanelType::Task
                && self
                    .task_in(&panel.dir)
                    .is_some_and(|task| self.task_active(&task.id))
        });
        self.workspace_agent() == Some(id) || active_task
    }

    /// Closes agent panel `id`, stopping its Claude ("Close and stop agent" in its "⋮" menu);
    /// asks first for a task's lead or Dev agent. The workspace agent's sidebar row starts it
    /// again, as after its Claude quit.
    fn close_agent(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        match self.panel(id).and_then(|panel| self.task_role(&panel.dir)) {
            Some(role) => self.confirm_close_agent(id, role, window, cx),
            None => self.remove_panel(id, window, cx),
        }
    }

    /// Closes panel `id`; the workspace agent's and an active task's are only hidden, they stay
    /// around.
    fn close_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.close_panel_hides(id) {
            self.hide_panel(id, window, cx);
        } else {
            self.remove_panel(id, window, cx);
        }
    }

    /// Asks whether to close task agent `id` (a `role`), which stops it.
    fn confirm_close_agent(
        &mut self,
        id: PanelId,
        role: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Close and stop the {role} agent?");
        let detail = "It stops working on the task. Hiding its panel (⌘W) keeps it running.";
        // Cancel first: the safe answer is the default one.
        let answer = window.prompt(
            gpui::PromptLevel::Warning,
            &title,
            Some(detail),
            &[
                gpui::PromptButton::cancel("Cancel"),
                gpui::PromptButton::new("Close and stop agent"),
            ],
            cx,
        );
        cx.spawn_in(window, async move |this, cx| {
            if answer.await == Ok(1) {
                let _ = this.update_in(cx, |this, window, cx| this.remove_panel(id, window, cx));
            }
        })
        .detach();
    }

    fn remove_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        // While the panel is there, so its lead is told where it was.
        self.remove_agent(id, "its panel was closed", cx);
        // Dropping the panel drops its view, which shuts down the terminal's shell.
        let tab = self.tab_of(id);
        self.take_out(id);
        if self.popup == Some(id) {
            self.popup = None;
        }
        // Read while its node is there: the canvas refocuses after it.
        let place = self.canvas_panel_place(id);
        let on_canvas = self.take_off_canvas(id);
        self.panels.retain(|panel| panel.id != id);
        self.close_tab_if_empty(tab, window, cx);
        self.active_panel = None;
        if on_canvas {
            self.canvas_after_panel_left(id, place, window, cx);
        } else if let Some(panel) = self.last_shown() {
            window.focus(&panel.focus_handle);
            self.active_panel = Some(panel.id);
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    /// Widens (`delta > 0`) or narrows the panel by `delta`, a share of the window width.
    fn resize_panel(&mut self, id: PanelId, delta: f32, cx: &mut Context<Self>) {
        if let Some(layout) = self.layout_mut() {
            layout.resize_width(id, delta);
            cx.notify();
        }
    }

    /// Opens or closes the layout dropdown after its button or the menu was entered or left.
    fn update_layout_menu(&mut self, cx: &mut Context<Self>) {
        let hovered = self.layout_button_hovered || self.layout_menu_hovered;
        // Leaves the "⋮" menu alone; its backdrop keeps the layout button from being hovered.
        if hovered && self.open_menu.is_none() {
            self.open_menu = Some(Menu::Layout);
        } else if !hovered && self.open_menu == Some(Menu::Layout) {
            self.open_menu = None;
        }
        cx.notify();
    }

    /// Rearranges all panels as columns, keeping their on-screen order.
    fn apply_columns(&mut self, widths: &[f32], cx: &mut Context<Self>) {
        let Some(ids) = self.layout().map(Layout::panel_ids) else {
            return;
        };
        if ids.len() != widths.len() {
            return;
        }
        let layout = Layout::columns(&ids, widths, &mut || self.next_id());
        *self.layout_mut() = layout;
        cx.notify();
    }

    // The first panel in layout order becomes the main one.
    fn apply_main_stack(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.layout().map(Layout::panel_ids) else {
            return;
        };
        if ids.len() < MAIN_STACK_MIN_PANELS {
            return;
        }
        let layout = Layout::main_stack(&ids, &mut || self.next_id());
        *self.layout_mut() = layout;
        cx.notify();
    }

    fn move_panel(&mut self, panel: PanelId, target: PanelId, edge: Edge) {
        let split_id = self.next_id();
        let layout = self.layout_mut();
        *layout = layout
            .take()
            .map(|layout| layout.move_panel(panel, target, edge, split_id));
    }

    fn render_layout(
        &self,
        layout: &Layout,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        match layout {
            Layout::Panel(id) => match self.panel(*id) {
                Some(panel) => self.render_panel(panel, window, cx),
                None => div().into_any_element(),
            },
            Layout::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => {
                let split_id = *id;
                let axis = *axis;
                let horizontal = axis == Axis::Horizontal;

                let divider = div()
                    .id(("divider", split_id))
                    .debug_selector(move || format!("divider-{split_id}"))
                    .flex_none()
                    .bg(rgb(theme.border))
                    .hover(|style| style.bg(rgb(theme.button)))
                    .when(horizontal, |this| {
                        this.w(DIVIDER_SIZE)
                            .h_full()
                            .cursor(CursorStyle::ResizeLeftRight)
                    })
                    .when(!horizontal, |this| {
                        this.h(DIVIDER_SIZE)
                            .w_full()
                            .cursor(CursorStyle::ResizeUpDown)
                    })
                    // The drag itself has no preview; the split follows the pointer instead.
                    .on_drag(DividerDrag { split_id }, |_, _, _, cx| {
                        cx.new(|_| EmptyView)
                    });

                div()
                    .id(("split", split_id))
                    .size_full()
                    .flex()
                    .when(horizontal, |this| this.flex_row())
                    .when(!horizontal, |this| this.flex_col())
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DividerDrag>, _, cx| {
                            if event.drag(cx).split_id != split_id {
                                return;
                            }
                            let bounds = event.bounds;
                            let position = event.event.position;
                            let ratio = match axis {
                                Axis::Horizontal => {
                                    (position.x - bounds.origin.x) / bounds.size.width
                                }
                                Axis::Vertical => {
                                    (position.y - bounds.origin.y) / bounds.size.height
                                }
                            };
                            if let Some(layout) = this.layout_mut() {
                                layout.set_ratio(split_id, ratio);
                            }
                            cx.notify();
                        },
                    ))
                    .child(
                        div()
                            .flex_none()
                            .overflow_hidden()
                            .when(horizontal, |this| this.w(relative(*ratio)).h_full())
                            .when(!horizontal, |this| this.h(relative(*ratio)).w_full())
                            .child(self.render_layout(first, window, cx)),
                    )
                    .child(divider)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            // A definite cross size: else taffy measures the subtree before
                            // stretching it, laying out nested splits 2^depth times.
                            .when(horizontal, |this| this.h_full())
                            .when(!horizontal, |this| this.w_full())
                            .child(self.render_layout(second, window, cx)),
                    )
                    .into_any_element()
            }
        }
    }

    /// Panel `id`'s header: title · place · agent status, then its buttons; dragged to move the
    /// panel, except in the popup (`in_popup`), which has "Keep as panel" instead.
    fn render_panel_header(
        &self,
        panel: &Panel,
        in_popup: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let id = panel.id;
        let active = panel.focus_handle.contains_focused(window, cx);
        let focus_handle = panel.focus_handle.clone();
        let icon_color = if active {
            theme.text_bright
        } else {
            theme.text_muted
        };
        let resizable = self
            .layout()
            .is_some_and(|layout| layout.can_resize_width(id));
        let worktree_color = self.worktree_color(&panel.dir, cx);
        let agent = self.agents.contains_key(&id);

        div()
            .id(("panel-header", id))
            .debug_selector(move || format!("panel-header-{id}"))
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(rems(1.625))
            .px_2()
            .bg(rgb(theme.header))
            .border_b_1()
            .border_color(rgb(theme.border))
            .text_sm()
            .text_color(rgb(if active {
                theme.text_bright
            } else {
                theme.text_muted
            }))
            .on_click(move |_, window, _| window.focus(&focus_handle))
            // The popup covers the layout, so its panel goes in by "Keep as panel" instead.
            .when(!in_popup, |this| {
                this.cursor_grab().on_drag(
                    PanelDrag {
                        panel_id: id,
                        title: panel.title.clone(),
                    },
                    |drag, _, _, cx| {
                        let title = drag.title.clone();
                        cx.new(|_| DragPreview { title })
                    },
                )
            })
            // A stripe in its worktree's color tells panels of other worktrees apart.
            .children(worktree_color.map(|color| {
                div()
                    .debug_selector(move || format!("panel-worktree-stripe-{id}"))
                    .absolute()
                    .top_0()
                    .left_0()
                    .h_full()
                    .w(px(3.))
                    .bg(rgb(color))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_w_0()
                    .gap_2()
                    .child(
                        icon(panel.kind.label().2)
                            .debug_selector(move || format!("panel-header-icon-{id}"))
                            .text_color(rgb(icon_color)),
                    )
                    // Truncated when narrow, so the full title is on hover.
                    .child(
                        div()
                            .id(("panel-title", id))
                            .truncate()
                            .tooltip(Tooltip::text(panel.title.clone()))
                            .child(panel.title.clone()),
                    )
                    // The worktree (or folder) the panel works in, e.g. "Claude · plex".
                    .child(
                        div()
                            .id(("panel-place", id))
                            .debug_selector(move || format!("panel-place-{id}"))
                            .flex_none()
                            .when_some(worktree_color, |this, color| this.text_color(rgb(color)))
                            .tooltip(Tooltip::text(self.place_tooltip(&panel.dir)))
                            .child(format!("· {}", self.place(&panel.dir))),
                    )
                    .children(self.agent_status(id).map(|status| {
                        agent_status_dot(("panel-agent-status", id), status, &theme)
                            .debug_selector(move || format!("panel-agent-status-{id}"))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(resizable, |this| {
                        this.child(
                            icon_button(("panel-narrow", id), Icon::Shrink, icon_color, &theme)
                                .debug_selector(move || format!("panel-narrow-{id}"))
                                .tooltip(Tooltip::text("Narrower (⌥⌘-)"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resize_panel(id, -RESIZE_STEP, cx)
                                })),
                        )
                        .child(
                            icon_button(("panel-widen", id), Icon::Grow, icon_color, &theme)
                                .debug_selector(move || format!("panel-widen-{id}"))
                                .tooltip(Tooltip::text("Wider (⌥⌘=)"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.resize_panel(id, RESIZE_STEP, cx)
                                })),
                        )
                    })
                    // Only ⌘1..⌘9 are bound.
                    .children(
                        self.panel_number(id)
                            .filter(|number| *number <= 9)
                            .map(|number| {
                                div()
                                    .debug_selector(move || format!("panel-hint-{id}"))
                                    .text_xs()
                                    .text_color(rgb(theme.text_muted))
                                    .child(format!("⌘{number}"))
                            }),
                    )
                    .when(in_popup, |this| {
                        this.child(
                            div()
                                .id("popup-keep")
                                .debug_selector(|| "popup-keep".into())
                                .px_2()
                                .rounded_sm()
                                .text_xs()
                                .text_color(rgb(theme.text_bright))
                                .bg(rgb(theme.button))
                                .hover(|style| style.bg(rgb(theme.button_hover)))
                                .cursor_pointer()
                                .tooltip(Tooltip::text("Split it into the tab's layout"))
                                .child("Keep as panel")
                                .on_click(cx.listener(|this, _, window, cx| {
                                    cx.stop_propagation();
                                    this.keep_popup(window, cx)
                                })),
                        )
                    })
                    .child(self.render_panel_menu_button(id, icon_color, cx))
                    .child(
                        icon_button(("panel-hide", id), Icon::Hide, icon_color, &theme)
                            .debug_selector(move || format!("panel-hide-{id}"))
                            .tooltip(Tooltip::text(if agent {
                                "Hide panel, keeping the agent running; show it from the \
                                sidebar (⌘W)"
                            } else {
                                "Hide panel, keeping it open; show it from the sidebar (⇧⌘H)"
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // The header's click would focus the hidden panel again.
                                cx.stop_propagation();
                                this.hide_panel(id, window, cx)
                            })),
                    )
                    // Closing an agent's panel stops it, so that's only in the "⋮" menu.
                    .when(!agent, |this| {
                        this.child(
                            icon_button(("panel-close", id), Icon::Close, icon_color, &theme)
                                .debug_selector(move || format!("panel-close-{id}"))
                                .tooltip(Tooltip::text("Close panel (⌘W)"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    // The header's click would focus the closed panel, so
                                    // none would have focus.
                                    cx.stop_propagation();
                                    this.ask_close_panel(id, window, cx)
                                })),
                        )
                    }),
            )
    }

    fn render_panel(&self, panel: &Panel, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = panel.id;
        let header = self.render_panel_header(panel, false, window, cx);

        // Highlight the part of the target panel the dragged one would occupy.
        let overlay = self
            .drop_target
            .filter(|(target, _)| *target == id && cx.has_active_drag())
            .map(|(_, edge)| {
                let overlay = div()
                    .absolute()
                    .bg(rgba((theme.button << 8) | 0x55))
                    .border_2()
                    .border_color(rgb(theme.button));
                match edge {
                    Edge::Left => overlay.top_0().left_0().h_full().w_1_2(),
                    Edge::Right => overlay.top_0().right_0().h_full().w_1_2(),
                    Edge::Top => overlay.top_0().left_0().w_full().h_1_2(),
                    Edge::Bottom => overlay.bottom_0().left_0().w_full().h_1_2(),
                    Edge::Center => overlay.top_0().left_0().size_full(),
                }
            });

        div()
            .id(("panel", id))
            .debug_selector(move || format!("panel-{id}"))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .on_drag_move(
                cx.listener(move |this, event: &DragMoveEvent<PanelDrag>, _, cx| {
                    // Fires for every panel; only the one under the pointer becomes the target.
                    let bounds = event.bounds;
                    let position = event.event.position;
                    if !bounds.contains(&position) {
                        return;
                    }
                    let x = (position.x - bounds.origin.x) / bounds.size.width;
                    let y = (position.y - bounds.origin.y) / bounds.size.height;
                    let target = Some((id, drop_edge(x, y)));
                    if this.drop_target != target {
                        this.drop_target = target;
                        cx.notify();
                    }
                }),
            )
            .on_drop(cx.listener(move |this, drag: &PanelDrag, _, cx| {
                if let Some((target, edge)) = this.drop_target.take()
                    && target == id
                {
                    this.move_panel(drag.panel_id, target, edge);
                }
                cx.notify();
            }))
            .child(header)
            .child(div().flex_1().min_h_0().child(panel.view.clone()))
            .children(overlay)
            .into_any_element()
    }

    /// The popup over the active tab's panels: panel `panel` with its header, over a dimmed
    /// backdrop; Escape or a click on the backdrop hides the panel.
    fn render_popup(&self, panel: &Panel, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = panel.id;
        // Not `deferred`: gpui can't defer inside a deferred draw, and the panel's menus are.
        div()
            .id("panel-popup-backdrop")
            .debug_selector(|| "panel-popup-backdrop".into())
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba((theme.background << 8) | 0xaa))
            // Clicks and hovers don't reach the panels beneath.
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| this.hide_panel(id, window, cx)),
            )
            .child(
                div()
                    .id("panel-popup")
                    .debug_selector(|| "panel-popup".into())
                    .w(relative(0.85))
                    .h(relative(0.85))
                    .flex()
                    .flex_col()
                    .overflow_hidden()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.background))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Bubbles up from the panel unless it uses Escape itself (a terminal does).
                    .on_key_down(cx.listener(
                        move |this, event: &gpui::KeyDownEvent, window, cx| {
                            if event.keystroke.key == "escape" {
                                cx.stop_propagation();
                                this.hide_panel(id, window, cx);
                            }
                        },
                    ))
                    .child(self.render_panel_header(panel, true, window, cx))
                    .child(div().flex_1().min_h_0().child(panel.view.clone())),
            )
            .into_any_element()
    }
}

impl Workspace {
    fn render_title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let settings_button = icon_button("settings-button", Icon::Settings, theme.text, &theme)
            .debug_selector(|| "settings-button".into())
            .tooltip(Tooltip::text("Settings (⌘,)"))
            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)));
        // No tooltip: it would cover the menu that opens on hover, whose title says the same.
        let layout_button = icon_button("layout-button", Icon::Columns, theme.text, &theme)
            .debug_selector(|| "layout-button".into())
            .when(self.layout_menu_open(), |this| this.bg(rgb(theme.border)))
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.layout_button_hovered = *hovered;
                this.update_layout_menu(cx);
            }));
        let claude_button = icon_button("new-claude-button", Icon::Bot, theme.text, &theme)
            .debug_selector(|| "new-claude-button".into())
            .tooltip(Tooltip::text("New Claude Code terminal (⇧⌘C)"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_claude_in(this.default_dir(), window, cx);
            }));
        let canvas_button = icon_button("canvas-mode-button", Icon::Canvas, theme.text, &theme)
            .debug_selector(|| "canvas-mode-button".into())
            .tooltip(Tooltip::text("Canvas mode (⇧⌘K)"))
            .on_click(cx.listener(|this, _, window, cx| this.toggle_canvas_mode(window, cx)));
        let notes_button = icon_button("notes-button", Icon::Notes, theme.text, &theme)
            .debug_selector(|| "notes-button".into())
            .tooltip(Tooltip::text("Notes"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_notes(window, cx);
            }));
        let unseen = self.notifications.read(cx).any_unseen();
        // A dot on its corner while there are notifications not looked at.
        let bell = div()
            .relative()
            .child(
                icon_button("notifications-button", Icon::Bell, theme.text, &theme)
                    .debug_selector(|| "notifications-button".into())
                    .tooltip(Tooltip::text("Notifications"))
                    .on_click(|_, window, cx| {
                        window.dispatch_action(Box::new(ToggleNotifications), cx)
                    }),
            )
            .when(unseen, |this| {
                this.child(
                    div()
                        .debug_selector(|| "notifications-dot".into())
                        .absolute()
                        .top(px(1.))
                        .right(px(1.))
                        .size(px(7.))
                        .rounded_full()
                        .bg(rgb(theme.notification_dot)),
                )
            });
        let panel_count = self.shown_count();

        div()
            .debug_selector(|| "workspace-title".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_3()
            .h(TITLE_HEIGHT)
            .px_3()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(self.render_workspace_title(cx))
            .child(self.render_tab_strip(cx))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    // Presets only make sense with something to arrange.
                    .when(panel_count >= 2, |this| this.child(layout_button))
                    .child(canvas_button)
                    .child(claude_button)
                    .child(notes_button)
                    .child(settings_button)
                    .child(bell),
            )
    }

    /// The tabs (click switches, double-click or the pencil renames, right-click opens their
    /// menu, a panel dropped on one moves there, "x" closes), then "+" adding one; scrolls
    /// sideways when they don't fit.
    fn render_tab_strip(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let drop_color = theme.button;
        let tabs: Vec<_> = self
            .tabs
            .iter()
            .enumerate()
            .map(|(ix, tab)| {
                let active = ix == self.active_tab;
                let renaming = self.renaming_tab() == Some(ix);
                let group = SharedString::from(format!("tab-group-{ix}"));
                let name = match &self.tab_rename {
                    Some(rename) if rename.tab == ix => div()
                        .id("tab-rename")
                        .debug_selector(|| "tab-rename".into())
                        .w(rems(8.))
                        .px_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(rgb(theme.button))
                        .child(rename.input.clone())
                        // Clicks in the box move its cursor, not switch tabs.
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // The box's enter goes on to here (a single-line box doesn't use it).
                        .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                            match event.keystroke.key.as_str() {
                                "enter" => this.finish_tab_rename(true, cx),
                                "escape" => this.finish_tab_rename(false, cx),
                                _ => return,
                            }
                            this.focus(window);
                            cx.stop_propagation();
                        }))
                        .into_any_element(),
                    // Truncated when long, so the full name is on hover.
                    _ => div()
                        .id(("tab-name", ix))
                        .debug_selector(move || format!("tab-name-{ix}"))
                        .min_w_0()
                        .truncate()
                        .tooltip(Tooltip::text(format!(
                            "{} (double-click to rename)",
                            tab.name
                        )))
                        .child(tab.name.clone())
                        .into_any_element(),
                };
                // Shown while the tab is hovered; hidden while the name box is open.
                let rename = (!renaming).then(|| {
                    icon_button(("tab-rename", ix), Icon::Edit, theme.text_muted, &theme)
                        .debug_selector(move || format!("tab-rename-button-{ix}"))
                        .flex_none()
                        .opacity(0.)
                        .group_hover(group.clone(), |style| style.opacity(1.))
                        .tooltip(Tooltip::text("Rename tab (or double-click its name)"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.start_tab_rename(ix, window, cx);
                        }))
                });
                // Shown on the active tab, and on the others while hovered.
                let close = icon_button(("tab-close", ix), Icon::Close, theme.text_muted, &theme)
                    .debug_selector(move || format!("tab-close-{ix}"))
                    .flex_none()
                    .when(!active, |this| {
                        this.opacity(0.)
                            .group_hover(group.clone(), |style| style.opacity(1.))
                    })
                    .tooltip(Tooltip::text(
                        "Close tab; its panels are hidden and stay in the sidebar",
                    ))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.close_tab(ix, window, cx);
                    }));
                // What the agents in it are doing, as their panels' own dots say.
                let mut statuses: Vec<_> = tab
                    .panel_ids()
                    .into_iter()
                    .filter_map(|id| self.agent_status(id))
                    .collect();
                // A task's tab also needs you when its task does, e.g. an auto task's lead
                // waiting without a plan, which its own dot shows as done.
                if let Some(task) = &tab.task
                    && self.task_state(task) == Some(TaskState::NeedsYou)
                    && !statuses.contains(&agent_hook::Status::NeedsPermission)
                {
                    statuses.push(agent_hook::Status::NeedsPermission);
                }
                // The kinds of panels in it, as a small stack of their icons.
                let kinds: Vec<PanelType> = tab
                    .panel_ids()
                    .into_iter()
                    .filter_map(|id| self.panel(id).map(|panel| panel.kind))
                    .collect();
                let icons = tab_icons(&kinds);
                let icons = (!icons.is_empty()).then(|| {
                    let mut names = Vec::new();
                    for kind in &kinds {
                        if !names.contains(&kind.label().0) {
                            names.push(kind.label().0);
                        }
                    }
                    // Backdrops in the tab's own color, so overlapped edges read cleanly.
                    let backdrop = if active {
                        theme.tab_active
                    } else {
                        theme.background
                    };
                    let hover = theme.hover;
                    let last = icons.len() - 1;
                    // As the tab's name: gpui doesn't paint an svg without its own color.
                    let color = if active {
                        theme.text_bright
                    } else {
                        theme.text_muted
                    };
                    div()
                        .id(("tab-icons", ix))
                        .debug_selector(move || format!("tab-icons-{ix}"))
                        .flex()
                        .flex_none()
                        .items_center()
                        .tooltip(Tooltip::text(names.join(", ")))
                        .children(icons.into_iter().enumerate().map(|(n, kind_icon)| {
                            let kind_icon = div()
                                .flex()
                                .flex_none()
                                .p(px(1.))
                                .rounded_sm()
                                .bg(rgb(backdrop))
                                .when(!active, |this| {
                                    this.group_hover(group.clone(), |style| style.bg(rgb(hover)))
                                })
                                .child(icon(kind_icon).text_color(rgb(color)));
                            // Each but the last in a slot narrower than it, so the next one
                            // overlaps it by about a third and is drawn over it. (A negative
                            // margin instead makes the stack's width 0, under the name.)
                            div()
                                .flex()
                                .flex_none()
                                .when(n < last, |this| this.w(rems(0.625)))
                                .child(kind_icon)
                        }))
                });
                let dot = tab_status(&statuses).map(|status| {
                    status_dot(("tab-status", ix), status, &theme)
                        .debug_selector(move || format!("tab-status-{ix}"))
                        .tooltip(Tooltip::text(tab_status_text(&statuses)))
                });
                // A PR stack's branch shown in it lacks lower changes (`stack_updates::alerts`).
                let stale = self.tab_stack_alerts(tab, cx);
                let stale = (!stale.is_empty()).then(|| {
                    icon_button(
                        ("tab-stack-warning", ix),
                        Icon::Warning,
                        theme.warning,
                        &theme,
                    )
                    .debug_selector(move || format!("tab-stack-warning-{ix}"))
                    .flex_none()
                    .tooltip(Tooltip::text(stale.join("\n")))
                });
                // Drawn under the tab; the backdrop that closes it is drawn by `render_menu`.
                let menu = (self.open_menu == Some(Menu::Tab(ix))).then(|| {
                    div().absolute().top(relative(1.)).left_0().child(
                        deferred(
                            anchored().child(
                                menu_panel("tab-menu", self.render_tab_menu(ix, cx), &theme)
                                    .mt_1()
                                    .occlude()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    }),
                            ),
                        )
                        // Above the backdrop.
                        .with_priority(1),
                    )
                });
                div()
                    .id(("tab", ix))
                    .debug_selector(move || format!("tab-{ix}"))
                    .group(group)
                    .relative()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1()
                    .max_w(rems(12.))
                    .h(rems(1.5))
                    .pl_2()
                    .pr_0p5()
                    .rounded_sm()
                    .text_sm()
                    .cursor_pointer()
                    .text_color(rgb(if active {
                        theme.text_bright
                    } else {
                        theme.text_muted
                    }))
                    .when(active, |this| this.bg(rgb(theme.tab_active)))
                    .when(!active, |this| {
                        this.hover(|style| style.bg(rgb(theme.hover)))
                    })
                    .drag_over::<PanelDrag>(move |style, _, _, _| style.bg(rgb(drop_color)))
                    .on_drop(cx.listener(move |this, drag: &PanelDrag, window, cx| {
                        this.drop_target = None;
                        this.move_to_tab(drag.panel_id, Some(ix), window, cx);
                    }))
                    .on_click(
                        cx.listener(move |this, event: &gpui::ClickEvent, window, cx| {
                            if event.click_count() >= 2 {
                                this.start_tab_rename(ix, window, cx);
                            } else {
                                this.switch_tab(ix, window, cx);
                            }
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, _, _, cx| {
                            this.open_menu = Some(Menu::Tab(ix));
                            cx.notify();
                        }),
                    )
                    .children(stale)
                    .children(dot)
                    .children(icons)
                    .child(name)
                    .children(rename)
                    .child(close)
                    .children(menu)
            })
            .collect();
        let new_tab = icon_button("new-tab-button", Icon::Plus, theme.text_muted, &theme)
            .debug_selector(|| "new-tab-button".into())
            .flex_none()
            .tooltip(Tooltip::text("New tab (⌥⌘T)"))
            .on_click(cx.listener(|this, _, window, cx| {
                this.new_tab(window, cx);
            }));
        div()
            .id("tab-strip")
            .debug_selector(|| "tab-strip".into())
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap_1()
            .overflow_x_scroll()
            .children(tabs)
            .child(new_tab)
    }

    /// "⋮" in panel `id`'s header, opening its menu (moving it to another tab) below.
    fn render_panel_menu_button(
        &self,
        id: PanelId,
        color: u32,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::get(cx);
        let open = self.open_menu == Some(Menu::Panel(id));
        let button = icon_button(("panel-menu-button", id), Icon::MoreVertical, color, &theme)
            .debug_selector(move || format!("panel-menu-button-{id}"))
            .when(open, |this| this.bg(rgb(theme.border)))
            .tooltip(Tooltip::text(if self.agents.contains_key(&id) {
                "Panel actions: move to another tab, close and stop the agent"
            } else {
                "Panel actions: move to another tab"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.open_menu = Some(Menu::Panel(id));
                cx.notify();
            }));
        // Drawn here, under its button; the backdrop that closes it is drawn by `render_menu`.
        let menu = open.then(|| {
            div().absolute().top(relative(1.)).right_0().child(
                deferred(
                    anchored().child(
                        menu_panel("panel-menu", self.render_panel_menu(id, cx), &theme)
                            .mt_1()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    ),
                )
                // Above the backdrop.
                .with_priority(1),
            )
        });
        div().relative().child(button).children(menu)
    }

    /// Tab `ix`'s right-click menu.
    fn render_tab_menu(&self, ix: usize, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let rename = menu_item("tab-menu-rename", "Rename tab", "", true, &theme).on_click(
            cx.listener(move |this, _, window, cx| {
                this.open_menu = None;
                this.start_tab_rename(ix, window, cx);
            }),
        );
        let close = menu_item("tab-menu-close", "Close tab", "", true, &theme).on_click(
            cx.listener(move |this, _, window, cx| {
                this.open_menu = None;
                this.close_tab(ix, window, cx);
            }),
        );
        div().child(rename).child(close)
    }

    /// Panel `id`'s menu: the other tabs to move it to, or a new one; for an agent, closing it.
    fn render_panel_menu(&self, id: PanelId, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let from = self.tab_of(id);
        let others = self
            .tabs
            .iter()
            .enumerate()
            .filter(|(ix, _)| Some(*ix) != from)
            .map(|(ix, tab)| {
                menu_item(
                    format!("panel-menu-tab-{ix}"),
                    tab.name.clone(),
                    "",
                    true,
                    &theme,
                )
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_menu = None;
                    this.move_to_tab(id, Some(ix), window, cx);
                }))
            })
            .collect::<Vec<_>>();
        div()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("Move to tab"),
            )
            .children(others)
            .child(
                menu_item("panel-menu-new-tab", "New tab", "", true, &theme).on_click(cx.listener(
                    move |this, _, window, cx| {
                        this.open_menu = None;
                        this.move_to_tab(id, None, window, cx);
                    },
                )),
            )
            .when(self.agents.contains_key(&id), |this| {
                this.child(div().my_1().h(px(1.)).bg(rgb(theme.border)))
                    .child(
                        menu_item(
                            "panel-menu-close-agent",
                            "Close and stop agent",
                            "",
                            true,
                            &theme,
                        )
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.open_menu = None;
                                this.close_agent(id, window, cx);
                            },
                        )),
                    )
            })
    }

    /// Workspace name with its config file (or "Session") below, and the "⋮" workspace menu.
    fn render_workspace_title(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let menu_open = self.workspace_menu_open();
        let menu_button = icon_button(
            "workspace-menu-button",
            Icon::MoreVertical,
            theme.text_muted,
            &theme,
        )
        .debug_selector(|| "workspace-menu-button".into())
        .when(menu_open, |this| this.bg(rgb(theme.border)))
        .tooltip(Tooltip::text("Workspace actions"))
        .on_click(cx.listener(|this, _, _, cx| {
            this.open_menu = Some(Menu::Workspace);
            cx.notify();
        }));
        // Drawn here, under its button; the backdrop that closes it is drawn by `render_menu`.
        let menu = menu_open.then(|| {
            div().absolute().top(relative(1.)).left_0().child(
                deferred(
                    anchored().child(
                        menu_panel("workspace-menu", self.render_workspace_menu(cx), &theme)
                            .mt_1()
                            .occlude()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()),
                    ),
                )
                // Above the backdrop.
                .with_priority(1),
            )
        });

        // Where the workspace comes from: its config (shortened), or the saved session. The
        // full paths, and the repos', are on hover.
        let (source, mut details) = match &self.config {
            Some(config) => (
                home_relative(&config.path),
                vec![
                    format!("Config: {}", config.path.display()),
                    format!("Saved in: {}", config.workspace_dir.display()),
                ],
            ),
            None => (
                "Session".to_string(),
                vec!["Saved with the Plex session".to_string()],
            ),
        };
        if self.repos.is_empty() {
            details.push("No repos yet".to_string());
        }
        details.extend(
            self.repos
                .iter()
                .map(|repo| repo.root().display().to_string()),
        );
        let name = self.name.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .min_w_0()
            .child(
                div()
                    .id("workspace-title-text")
                    .flex()
                    .flex_col()
                    .min_w_0()
                    // Both lines may be truncated: the full names are on hover.
                    .tooltip(Tooltip::text(details.join("\n")))
                    .child(
                        div()
                            .debug_selector(|| "workspace-root".into())
                            .text_sm()
                            .line_height(rems(1.125))
                            .truncate()
                            .child(name),
                    )
                    .child(
                        div()
                            .debug_selector(|| "workspace-source".into())
                            .text_size(rems(0.625))
                            .line_height(rems(0.75))
                            .text_color(rgb(theme.text_muted))
                            .truncate()
                            .child(source),
                    ),
            )
            .child(div().relative().child(menu_button).children(menu))
    }

    fn render_workspace_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let closable = self.closable;
        let close = menu_item(
            "workspace-menu-close",
            "Close workspace",
            "⇧⌘W",
            closable,
            &theme,
        )
        .on_click(cx.listener(move |this, _, window, cx| {
            this.open_menu = None;
            cx.notify();
            // The only workspace stays; its item is greyed out.
            if closable {
                // Handled by `Workspaces`, which owns the list of workspaces.
                window.dispatch_action(Box::new(CloseWorkspace), cx);
            }
        }));
        let settings = menu_item("workspace-menu-settings", "Settings", "⌘,", true, &theme)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu = None;
                this.open_settings(window, cx);
            }));
        let add_repo = menu_item("workspace-menu-add-repo", "Add repo…", "", true, &theme)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu = None;
                this.pick_repos(window, cx);
            }));
        let new_task = menu_item("workspace-menu-new-task", "New task…", "", true, &theme)
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_menu = None;
                this.new_task(window, cx);
            }));
        // A config's edits made outside Plex are picked up by reloading it.
        let config_item = if self.config.is_some() {
            Some(
                menu_item(
                    "workspace-menu-reload-config",
                    "Reload config",
                    "",
                    true,
                    &theme,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_menu = None;
                    this.reload_config(window, cx);
                })),
            )
        } else if self.can_save_config {
            Some(
                menu_item(
                    "workspace-menu-save-config",
                    "Save as config…",
                    "",
                    true,
                    &theme,
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_menu = None;
                    cx.notify();
                    // Handled by `Workspaces`, which links the saved config in the session.
                    window.dispatch_action(Box::new(SaveAsConfig), cx);
                })),
            )
        } else {
            None
        };
        div()
            .child(new_task)
            .child(add_repo)
            .children(config_item)
            .child(settings)
            .child(close)
    }

    fn render_layout_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let count = self.shown_count();
        div()
            .child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("Panel layout"),
            )
            .children(
                column_presets(count)
                    .into_iter()
                    .enumerate()
                    .map(|(ix, (name, widths))| {
                        menu_item(format!("layout-preset-{ix}"), name, "", true, &theme).on_click(
                            cx.listener(move |this, _, _, cx| {
                                this.open_menu = None;
                                // The menu is gone, so no hover-end event will arrive for it.
                                this.layout_menu_hovered = false;
                                this.layout_button_hovered = false;
                                this.apply_columns(&widths, cx);
                            }),
                        )
                    }),
            )
            .when(count >= MAIN_STACK_MIN_PANELS, |menu| {
                menu.child(
                    menu_item("layout-main-stack", "Main + stack", "", true, &theme).on_click(
                        cx.listener(|this, _, _, cx| {
                            this.open_menu = None;
                            this.layout_menu_hovered = false;
                            this.layout_button_hovered = false;
                            this.apply_main_stack(cx);
                        }),
                    ),
                )
            })
    }

    fn render_menu(&self, menu: Menu, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match menu {
            Menu::Workspace | Menu::Panel(_) | Menu::Tab(_) => {
                self.render_click_menu(window, cx).into_any_element()
            }
            Menu::Layout => self.render_hover_menu(window, cx).into_any_element(),
        }
    }

    /// Backdrop under a "⋮" menu (see `click_menu_backdrop`) that closes it; the menu is
    /// drawn by its button, above this.
    fn render_click_menu(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        click_menu_backdrop(
            None,
            window,
            cx.listener(|this, _, _, cx| {
                this.open_menu = None;
                cx.notify();
            }),
        )
    }

    /// The layout dropdown, open while the pointer is on its button or on the menu.
    fn render_hover_menu(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let hover_area = div()
            .id("layout-menu-hover")
            .absolute()
            // Reaches up under the button with transparent padding, so moving the pointer from
            // the button down to the menu never leaves both and closes it.
            .top(rems(1.5))
            .pt(TITLE_HEIGHT - rems(1.5))
            .right(rems(0.5))
            .occlude()
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.layout_menu_hovered = *hovered;
                this.update_layout_menu(cx);
            }))
            .child(menu_panel(
                "layout-menu",
                self.render_layout_menu(cx),
                &theme,
            ));

        // A plain full-window box only for positioning; without a hitbox it doesn't block
        // hovers or clicks elsewhere.
        deferred(
            anchored().position(point(px(0.), px(0.))).child(
                div()
                    .w(window.viewport_size().width)
                    .h(window.viewport_size().height)
                    .child(hover_area),
            ),
        )
    }
}

/// The worktree task agent `agent` works in, as git lists it now (it's locked, which branch);
/// `None` when it's gone. Runs git.
fn agent_worktree(agent: &task::TaskAgent) -> Option<git::Worktree> {
    git::worktrees(&agent.repo)
        .ok()?
        .into_iter()
        .find(|worktree| worktree.path == agent.worktree)
}

/// Asks (system alert) `title` with `detail`, buttons `ok` and Cancel; runs `then` on the view
/// if the user picks `ok`.
pub(crate) fn confirm<V: 'static>(
    title: &str,
    detail: &str,
    ok: &str,
    window: &mut Window,
    cx: &mut Context<V>,
    then: impl FnOnce(&mut V, &mut Window, &mut Context<V>) + 'static,
) {
    let answer = window.prompt(
        gpui::PromptLevel::Warning,
        title,
        Some(detail),
        &[
            gpui::PromptButton::ok(ok.to_string()),
            gpui::PromptButton::cancel("Cancel"),
        ],
        cx,
    );
    cx.spawn_in(window, async move |this, cx| {
        // Cancelled, or the alert was dismissed.
        if answer.await != Ok(0) {
            return;
        }
        let _ = this.update_in(cx, then);
    })
    .detach();
}

/// Login shell running `command`, then itself once that exits.
fn agent_shell(command: &str) -> Shell {
    // A GUI app gets SHELL from launchd; /bin/sh only covers an unusual environment.
    let program = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".to_string());
    // Login + interactive so PATH matches the user's own terminal (tools like `claude` are
    // often added to PATH in .zshrc/.bashrc). `command` is built by the app, its parts quoted;
    // running it through the shell is the point.
    let script = format!("{command}; exec \"$SHELL\" -l");
    Shell::new(program, vec!["-l".into(), "-i".into(), "-c".into(), script])
}

/// How Claude is started in a folder, besides the session (`Workspace::claude_context`).
struct ClaudeContext {
    // Environment variables set on the `claude` process.
    env: Vec<(&'static str, &'static str)>,
    args: Vec<String>,
    // Appended to its system prompt.
    prompt: &'static str,
}

/// The `CLAUDE.md` Plex writes for the workspace Claude of workspace `name` with `repos`
/// (folder, current branch).
fn workspace_claude_md(name: &str, repos: &[(PathBuf, Option<String>)]) -> String {
    format!(
        "# Workspace \"{name}\"\n\n\
        Written by Plex at every start; edits here are lost. This folder is only for you: the \
        work is in the workspace's repos, a group of repos worked on together, added as working \
        directories:\n\n{}\n\
        ## Tasks\n\n\
        Work is done in tasks: each has a lead Claude that plans it and starts agents in git \
        worktrees. When the user asks what to do next, or to turn work into tasks, look at what \
        the repos say is left (backlogs, todos, docs) and call the `propose_task` tool once per \
        task: a summary whose first line is a short title, then the details and file paths the \
        lead needs, as it doesn't see this conversation. Proposed tasks show in Plex's Tasks \
        panel, where the user accepts or discards them; nothing starts until they do. When a \
        task builds on another (e.g. a chain: first the API, then the UI using it), give the \
        other's id in `depends_on`: it waits until that one is done and its agents start from \
        that task's branches. The workspace's tasks (id, title, summary, stage, state, \
        dependencies) are in `../tasks.json`, which Plex keeps up to date.\n\n\
        ### Big work: a chain of tasks\n\n\
        When the user asks for something big, split it into smaller tasks, each building on the \
        one before, and propose them as a chain with `propose_tasks` (each one's `depends_on` \
        naming tasks earlier in the list). Plex replies with each task's final id (a taken id \
        gets another): use those. Then, one step at a time, asking the user (a question in \
        your terminal) and waiting for their answer:\n\n\
        1. Ask whether they want to review the tasks first, accept them all, or discard them. \
        To review, they look at the tasks in Plex (task ids in your terminal are links) and \
        ask you for changes: make them with `update_task` on the same tasks, not by proposing \
        new ones. Then ask again. `accept_tasks` / `discard_tasks` once they say which.\n\
        2. Once they're accepted, ask whether to start the whole chain now. If yes, \
        `run_chain` with its last task: the tasks it depends on run first, each once its own \
        dependencies are done. If not, name the tasks by id and say which is the last one (its \
        Task panel has View chain).\n\n\
        Never accept, discard or start tasks (`accept_tasks`, `discard_tasks`, `start_tasks`, \
        `run_chain`) unless the user said so in this conversation. When they ask to see a task \
        or its chain, `open_task` shows it in Plex. Plex says what it did with each task, or \
        why it refused (e.g. a started task can't be changed): tell the user.\n\n\
        {}\n",
        repo_list(repos),
        task::COMMIT_STYLE
    )
}

/// Whether `task`'s lead and agents are meant to be working: started, not paused or finished.
fn task_active(task: &task::Task) -> bool {
    task.stage == task::Stage::Started && !task.paused && !task.done
}

/// First message of a task's agent, pointing at its `brief` (a multi-line prompt can't go
/// through the shell).
fn brief_message(brief: &Path) -> String {
    format!("Read {} and do the work it describes.", brief.display())
}

/// What a task's lead resumed while its task is active is told, after a Plex restart
/// (`restarted`) or its panel reopened: its `agents` by name, with whether each is open. One
/// line, to go through the shell.
/// What `agent` is doing, as `Workspace::claude_live` tells it.
fn agent_live(agent: &Agent, note: Option<&task_mcp::Progress>) -> Live {
    use agent_hook::Status;
    let reported = agent.reported.as_ref().and_then(|report| report.status);
    if reported.is_none() && agent.startup_stuck {
        return Live {
            status: Some(Status::NeedsPermission),
            line: Some("Asks something before it starts".to_string()),
            startup: true,
            ..Live::default()
        };
    }
    let Some(report) = agent.reported.as_ref() else {
        return Live::default();
    };
    let note = note.filter(|note| {
        let written = SystemTime::UNIX_EPOCH + Duration::from_millis(note.time);
        let fresh = SystemTime::now()
            .duration_since(written)
            .is_ok_and(|age| age < NOTE_FRESH);
        fresh && agent.working_since.is_some_and(|since| written >= since)
    });
    let todo = report.todo.as_ref().map(todo_line);
    match report.status {
        Some(Status::Working) => {
            let working_on = note.map(|note| note.note.clone()).or(todo);
            let activity = report.activity.clone();
            Live {
                status: report.status,
                detail: working_on.as_ref().and(activity.clone()),
                line: working_on.or(activity),
                questions: Vec::new(),
                startup: false,
            }
        }
        Some(Status::NeedsPermission) => Live {
            status: report.status,
            line: report.activity.clone(),
            detail: None,
            questions: report.questions.clone(),
            startup: false,
        },
        _ => Live {
            status: report.status,
            ..Live::default()
        },
    }
}

fn lead_resumed_message(restarted: bool, agents: &[(&str, bool)]) -> String {
    let why = if restarted {
        "Plex restarted"
    } else {
        "your panel was closed and reopened"
    };
    let mut text = format!("Plex: your session was interrupted ({why}).");
    let names = |open: bool| {
        let names: Vec<&str> = agents
            .iter()
            .filter(|(_, o)| *o == open)
            .map(|(name, _)| *name)
            .collect();
        names.join(", ")
    };
    let (open, closed) = (names(true), names(false));
    if !open.is_empty() {
        let which = if restarted {
            "Agents back with Plex (each resumed and asked to continue, or still running if it \
            kept running in the background)"
        } else {
            "Agents open"
        };
        text.push_str(&format!(" {which}: {open}."));
    }
    if !closed.is_empty() {
        text.push_str(&format!(
            " Agents not running (the user can reopen them from the task overview): {closed}."
        ));
    }
    if !agents.is_empty() {
        text.push_str(" Call task_status for what they're doing.");
    }
    text.push_str(
        " If you were in the middle of your work, continue where you left off; if you had \
        finished, just say so briefly.",
    );
    text
}

/// The `CLAUDE.md` Plex writes in `task`'s folder for its lead, in workspace `name` with `repos`.
// How a lead's plan starts, as its `CLAUDE.md` says: the user reviews it, or (auto mode) it
// starts right away.
const LEAD_REVIEW: &str =
    "The user reviews and starts them in Plex; you're told in your terminal which started.";
const LEAD_AUTO: &str = "This task runs in auto mode: the plan you propose starts right away, \
    without the user's review, so propose it as soon as it's clear which repos and agents are \
    needed; a later plan (e.g. one more agent) starts right away too. When the task is unclear, \
    ask the user (with the AskUserQuestion tool, or in your terminal) instead of guessing. \
    You're told in your terminal which agents started.";

// When the lead notifies the user: Plex doesn't, for a lead or Dev agent going idle.
const LEAD_NOTIFY: &str = "Call `notify_user` (one short line saying what it's about) only when \
    the task's work is complete (all Dev agents done and summarized, your summary written; kind \
    \"done\") or when it's blocked on a decision only the user can make (kind \"needs_you\"). \
    Never after just answering something the user asked in your terminal, and never to repeat \
    what a Dev agent's own permission prompt or question already shows the user.";

// When the lead runs the repo's full check: Dev agents run it once on their final commit.
const LEAD_CHECK: &str = "Dev agents run the repo's full check once, on their final commit, and \
    say so in their summary. Don't run it again for an agent whose summary reports it passed on \
    its last commit; run it once when you combine agents' work (e.g. several agents in one repo, \
    or merging), or when an agent didn't report it.";

/// A branch whose changes a walkthrough covers, as its prompt lists it: a task agent's, or a
/// tracked PR's.
pub(crate) struct WalkBranch {
    // What its steps call it (`agent`).
    pub name: String,
    pub repo: PathBuf,
    pub branch: String,
    pub worktree: PathBuf,
    // Where its changes start when that isn't the main branch, and what it is, as said.
    pub base: Option<String>,
}

/// What Claude Code generating `subject`'s walkthrough of `branches` is asked ("Walk me
/// through").
fn walkthrough_prompt(subject: &Subject, branches: &[WalkBranch]) -> String {
    let (what, read, heading) = match subject {
        Subject::Task(_) => (
            "this task's changes",
            "each Dev agent's changes (in its worktree, everything since its branch left the main \
            branch: `git diff $(git merge-base <main branch> HEAD)`, committed or not)",
            "The Dev agents",
        ),
        Subject::Tracked(_) => (
            "the changes of this pull request (or stack of pull requests, each based on the one \
            below)",
            "each PR's changes (in its worktree, everything since its base: `git diff \
            $(git merge-base <base> HEAD)`, committed or not)",
            "Its PRs, bottom first, each named as `propose_walkthrough`'s `agent`",
        ),
    };
    let mut text = format!(
        "Write a walkthrough of {what} for the user, who reviews them. Read {read} and the code \
        around them that you need to follow the flow, then call `propose_walkthrough` once. {}\n\n\
        Don't change anything. When it's proposed, reply with one short line.\n\n{heading}:\n",
        task_mcp::WALKTHROUGH_STYLE
    );
    for branch in branches {
        text.push_str(&format!(
            "- agent {}: repo {}, branch `{}`, worktree {}{}\n",
            branch.name,
            folder_name(&branch.repo),
            branch.branch,
            branch.worktree.display(),
            match &branch.base {
                Some(base) => format!("; {base}"),
                None => String::new(),
            }
        ));
    }
    text
}

fn lead_claude_md(
    task: &task::Task,
    deps: &[(task::Task, TaskState)],
    name: &str,
    repos: &[(PathBuf, Option<String>)],
) -> String {
    let mut text = format!(
        "# Task {}: {}\n\n\
        Written by Plex at every start; edits here are lost. You're the Lead agent of this task \
        in the workspace \"{name}\": read what it asks and its resources, look at the repos, \
        and work out which repos it involves and what each needs. Don't change code yourself: \
        Dev agents do, each in a git worktree of its own.\n\n\
        When you know what's needed, call the `propose_plan` tool: the Dev agents to start, \
        each with its repo (folder name, as listed below), a short name, and a prompt with \
        complete instructions (they don't see this conversation; they do get the task and this \
        folder). To have a Dev agent already started make more changes or answer something \
        (e.g. the user asks for updates), call `message_agent`: Plex sends it right away, as \
        follow-up work in its own worktree; `propose_plan` is for new agents only. When the \
        user tells you to drop a plan you proposed, call `withdraw_plan`. {} `task_status` tells what they're doing. Each Dev agent writes a summary of \
        its changes, which you read with `task_status` (not files on disk); once they're done (and when that changes), call `write_summary` with a \
        short summary of the task as a whole, shown on the task's overview, as {} If the user \
        asks for more detail, give it in your terminal or update the summary. When the user asks \
        for a walkthrough of the changes, call `propose_walkthrough` (Plex usually generates \
        one itself): the flow first, then the few lines that shape it, in the order the code \
        runs.\n\n{}\n\n{}\n\n{}\n\n{}\n\n\
        ## Summary\n\n{}\n",
        task.id,
        task.title,
        if task.auto { LEAD_AUTO } else { LEAD_REVIEW },
        task_mcp::SUMMARY_STYLE,
        LEAD_CHECK,
        LEAD_NOTIFY,
        task::PROGRESS_STYLE,
        task::COMMIT_STYLE,
        task.summary
    );
    if !task.prs.is_empty() {
        text.push_str(&lead_prs_section(task));
    }
    if !task.links.is_empty() {
        text.push_str("\n## Links\n\n");
        for link in &task.links {
            text.push_str(&format!("- {link}\n"));
        }
    }
    if !task.files.is_empty() {
        text.push_str("\n## Files\n\nIn this folder:\n\n");
        for file in &task.files {
            text.push_str(&format!("- {file}\n"));
        }
    }
    text.push_str("\n## Repos\n\nAdded as working directories:\n\n");
    text.push_str(&repo_list(repos));
    if !deps.is_empty() {
        text.push_str(&lead_deps_section(deps));
    }
    if !task.agents.is_empty() {
        text.push_str("\n## Dev agents started\n\n");
        for agent in &task.agents {
            text.push_str(&format!(
                "- {}: repo {}, branch `{}`, worktree {}\n",
                agent.name,
                folder_name(&agent.repo),
                agent.branch,
                agent.worktree.display()
            ));
        }
    }
    text
}

/// What a task's lead is told about the tasks it depends on, `deps` with their state: it builds
/// on their work, and its agents in their repos start from their branches.
fn lead_deps_section(deps: &[(task::Task, TaskState)]) -> String {
    let mut text = String::from(
        "\n## Builds on\n\nThis task builds on these tasks (its dependencies): their work is \
        the base of this one. A Dev agent you start in a repo where a dependency's agent worked \
        starts from that agent's branch (the first such dependency listed), not the main \
        branch, so its changes are already there; in other repos agents start from the main \
        branch. Such an agent's PR merges into that dependency's branch (its PR), not the main \
        branch, and Plex links the chain's PRs as one stack on GitHub, the dependency's at the \
        bottom.\n",
    );
    for (dep, state) in deps {
        text.push_str(&format!(
            "\n### {}: {} ({})\n\n",
            dep.id,
            dep.title,
            state.label()
        ));
        if !dep.work_summary.is_empty() {
            text.push_str(&format!("{}\n\n", dep.work_summary.trim()));
        }
        for agent in &dep.agents {
            text.push_str(&format!(
                "- agent {}: repo {}, branch `{}`, worktree {}\n",
                agent.name,
                folder_name(&agent.repo),
                agent.branch,
                agent.worktree.display()
            ));
        }
        if dep.agents.is_empty() {
            text.push_str("- no agents yet\n");
        }
    }
    text
}

/// What the lead of `task`, which continues pull requests, is told about them: their branches
/// are its existing agents'; it gets their state, then plans as usual, the PRs' work going to
/// their agents.
fn lead_prs_section(task: &task::Task) -> String {
    let mut text = String::from(
        "\n## Pull requests\n\nThis task continues these pull requests. Each one's branch is \
        already checked out in the worktree of an existing Dev agent of this task, which waits \
        for its work (no Claude runs there until you send it some):\n\n",
    );
    for pr in &task.prs {
        let agent = (task.agents.iter()).find(|a| a.repo == pr.local && a.branch == pr.branch);
        let place = match agent {
            Some(agent) => format!(
                "Dev agent {}, worktree {}",
                agent.name,
                agent.worktree.display()
            ),
            None => format!("checked out from {}", pr.local.display()),
        };
        text.push_str(&format!(
            "- #{} ({}) of {}: repo {}, branch `{}`, {place}\n",
            pr.number,
            pr.url,
            pr.repo,
            folder_name(&pr.local),
            pr.branch
        ));
    }
    text.push_str(
        "\nThe summary above says what still needs to be done. First get each PR's state as \
        context: `gh pr view <number> --repo <repo> --comments`, `gh pr checks <number> --repo \
        <repo>` and its diff against its base branch (in its worktree). Then plan as usual: \
        work on a PR goes to its existing agent, by naming that agent in `propose_plan` (unlike \
        agents already started, these can be in a plan: its prompt becomes a follow-up brief in \
        the PR's worktree), or with `message_agent` once it has started. Pushing its branch updates the PR. New agents only for other repos or \
        branches.\n",
    );
    for stack in task::pr_stacks(&task.prs) {
        text.push_str(&lead_stack_section(task, &stack));
    }
    text
}

/// The lead's rules for a stack of PRs `stack` (bottom first) its task continues.
fn lead_stack_section(task: &task::Task, stack: &[&task::TaskPr]) -> String {
    let top = stack[stack.len() - 1];
    let top_place = match crate::pr_status::pr_worktree(task, top) {
        Some(worktree) => format!("worktree {}", worktree.display()),
        None => format!("branch `{}`", top.branch),
    };
    format!(
        "\n### Stack in {repo}\n\nThese PRs are a stack, bottom first: each one's branch is \
        based on the one below and contains everything below it.\n\n{list}\nIts rules:\n\n\
        - A change goes to the LOWEST PR it belongs in, to that PR's agent: a logic fix to the \
        bottom PR's, a test change to the tests PR's, and so on by what each PR is about. Never \
        have the same change made in two PRs: the PRs above get it by merges.\n\
        - Agents commit their work: uncommitted changes don't reach the PRs above.\n\
        - After lower PRs change, the PRs above must be updated: once the lower agents have \
        finished and committed, call the `propagate_stack` tool (or the user clicks \"Update \
        the PRs above\"), which merges each PR's branch below into it, bottom first, and \
        pushes; with `from_base: true` it first merges the stack's base (e.g. main) into the \
        bottom PR.\n\
        - Never test the whole feature before that's done, and test only from the top PR's \
        worktree (#{top}, agent {top_agent}, {top_place}): the lower ones show only their layer \
        and the ones below.\n\
        - Don't rebase or force-push the stack's branches: merges only, normal pushes.\n",
        repo = folder_name(&top.local),
        list = task::stack_list(task, stack),
        top = top.number,
        top_agent = task::stack_agent_name(task, top),
    )
}

/// `repos` (folder, current branch) as a Markdown list.
fn repo_list(repos: &[(PathBuf, Option<String>)]) -> String {
    let mut text = String::new();
    for (root, branch) in repos {
        text.push_str(&format!("- {}: {}", folder_name(root), root.display()));
        if let Some(branch) = branch {
            text.push_str(&format!(" (branch `{branch}`)"));
        }
        text.push('\n');
    }
    if repos.is_empty() {
        text.push_str("(none yet)\n");
    }
    text
}

/// Shell command starting Claude (`program`) with `args` (e.g. the session to start or resume),
/// variables `env` and `prompt` appended to its system prompt; with `hooks` (this binary, status
/// file), its hooks report the agent's status (see `agent_hook`). `None` if a word has control
/// characters, which can't go through the shell.
fn claude_command(
    program: &str,
    args: &[String],
    env: &[(&str, &str)],
    prompt: &str,
    hooks: Option<&(PathBuf, PathBuf)>,
) -> Option<String> {
    // `NAME=value` before the program sets it for that one command. Names are the app's own.
    let mut words = Vec::new();
    for (name, value) in env {
        words.push(format!("{name}={}", shell_word(value)?));
    }
    words.push(shell_word(program)?);
    for arg in args {
        // `shell_word` leaves nothing of an empty arg.
        words.push(if arg.is_empty() {
            "''".to_string()
        } else {
            shell_word(arg)?
        });
    }
    words.push("--append-system-prompt".to_string());
    words.push(shell_word(prompt)?);
    let command = words.join(" ");
    // Paths that can't be typed as shell input (control characters) start Claude without hooks.
    let hooked = hooks.and_then(|(exe, file)| {
        let file = shell_word(file.to_str()?)?;
        let settings = shell_word(&agent_hook::settings(exe))?;
        Some(format!(
            "{}={file} {command} --settings {settings}",
            agent_hook::EVENTS_VAR
        ))
    });
    Some(hooked.unwrap_or(command))
}

/// Shell command resuming Claude session `session` with `resume` (a `claude_command`), unless
/// it still runs in the background, as this binary `exe` tells (`agent_hook::BACKGROUND_ARG`):
/// then it attaches to it with `<program> attach`. `None` if a word can't go through the shell.
fn resume_or_attach(exe: &Path, program: &str, session: Uuid, resume: &str) -> Option<String> {
    let exe = shell_word(exe.to_str()?)?;
    let program = shell_word(program)?;
    // The id comes from `exe`, which only prints plain ids.
    Some(format!(
        "if plex_bg=$({exe} {} {program} {session}); then {program} attach \"$plex_bg\"; \
        else {resume}; fi",
        agent_hook::BACKGROUND_ARG
    ))
}

/// Shell command running `command` (starting Claude) after this binary `exe` trusted `folder`
/// for Claude Code (`claude_trust`), in the same shell, so it finds Claude Code's config as
/// Claude does. `None` if a word can't go through the shell.
fn trusting(exe: &Path, folder: &Path, command: &str) -> Option<String> {
    let exe = shell_word(exe.to_str()?)?;
    let folder = shell_word(folder.to_str()?)?;
    Some(format!(
        "{exe} {} {folder}; {command}",
        crate::claude_trust::TRUST_ARG
    ))
}

/// What an agent's shell runs for Claude Code; in tests, a missing program (tests that need one
/// set a stand-in).
fn default_claude_program() -> String {
    if crate::IN_TESTS {
        let missing = crate::paths::missing_program(Path::new(CLAUDE_COMMAND));
        return missing.to_string_lossy().into_owned();
    }
    CLAUDE_COMMAND.to_string()
}

/// Args of a `claude` typed in a shell, from its `argv`, if it starts an interactive session
/// the app can take over; `None` for other programs, and for print mode, help, version or a
/// subcommand, which just print something.
fn typed_claude_args(argv: &[String]) -> Option<&[String]> {
    let (program, args) = argv.split_first()?;
    // `argv[0]`, not the executable: that's `node` or a version number for some installs.
    if program.rsplit('/').next() != Some(CLAUDE_COMMAND) {
        return None;
    }
    const PRINTING: [&str; 6] = ["-p", "--print", "-v", "--version", "-h", "--help"];
    const SUBCOMMANDS: [&str; 9] = [
        "mcp",
        "config",
        "plugin",
        "update",
        "doctor",
        "install",
        "setup-token",
        "migrate-installer",
        "auth",
    ];
    let printing = args.iter().any(|arg| PRINTING.contains(&arg.as_str()));
    let subcommand = args
        .first()
        .is_some_and(|arg| SUBCOMMANDS.contains(&arg.as_str()));
    (!printing && !subcommand).then_some(args)
}

// Time between redraws of the pulsing status dots: ~15 a second.
const PULSE_FRAME: Duration = Duration::from_millis(66);

/// Opacity of a status dot `elapsed` into its pulse: a slow breath while working or done, a
/// quicker one when the agent needs you.
fn pulse_opacity(status: agent_hook::Status, elapsed: Duration) -> f32 {
    let period = match status {
        agent_hook::Status::NeedsPermission => 0.9,
        agent_hook::Status::Working | agent_hook::Status::Done => 2.4,
    };
    let phase = (elapsed.as_secs_f32() / period).fract();
    // 1 at the start of each period, down to 0.4 halfway.
    let wave = 0.5 + 0.5 * (phase * std::f32::consts::TAU).cos();
    0.4 + 0.6 * wave
}

/// The one status a tab's dot shows for the agent `statuses` of its panels: any needing
/// permission, else any working, else done; `None` (no dot) without any.
pub fn tab_status(statuses: &[agent_hook::Status]) -> Option<agent_hook::Status> {
    use agent_hook::Status;
    [Status::NeedsPermission, Status::Working, Status::Done]
        .into_iter()
        .find(|status| statuses.contains(status))
}

/// Icons a tab's title shows for the `kinds` of its panels (in their order): one per icon, so
/// kinds sharing one count once, at most 3.
pub fn tab_icons(kinds: &[PanelType]) -> Vec<Icon> {
    let mut icons = Vec::new();
    for kind in kinds {
        let icon = kind.label().2;
        if !icons.contains(&icon) {
            icons.push(icon);
        }
    }
    icons.truncate(3);
    icons
}

/// How an agent's or worktree's branch is shown everywhere: after its repo's folder name, as
/// a branch alone doesn't say which of the workspace's repos it's in.
pub fn repo_branch(repo: &Path, branch: &str) -> String {
    format!("{} · {branch}", folder_name(repo))
}

/// `branch` as listed under task `task_id`: without the `<task id>/` prefix its heading already
/// says (a branch that is only the prefix stays whole).
pub fn task_branch<'a>(branch: &'a str, task_id: &str) -> &'a str {
    match branch
        .strip_prefix(task_id)
        .and_then(|rest| rest.strip_prefix('/'))
    {
        Some(rest) if !rest.is_empty() => rest,
        _ => branch,
    }
}

/// Tooltip of a tab's dot: how many of its agents are in each status, e.g. "2 working, 1 needing
/// you".
pub fn tab_status_text(statuses: &[agent_hook::Status]) -> String {
    use agent_hook::Status;
    [
        (Status::Working, "working"),
        (Status::NeedsPermission, "needing you"),
        (Status::Done, "done"),
    ]
    .into_iter()
    .filter_map(|(status, label)| {
        let count = statuses.iter().filter(|s| **s == status).count();
        (count > 0).then(|| format!("{count} {label}"))
    })
    .collect::<Vec<_>>()
    .join(", ")
}

/// A dot in the color of an agent's status, named by its tooltip; it pulses (see
/// `Workspace::update_pulse` for the redraws).
pub(crate) fn agent_status_dot(
    id: impl Into<ElementId>,
    status: agent_hook::Status,
    theme: &Theme,
) -> Stateful<Div> {
    status_dot(id, status, theme).tooltip(Tooltip::text(status.label()))
}

/// `agent_status_dot` without its tooltip, for one that says more (a tab's).
fn status_dot(
    id: impl Into<ElementId>,
    status: agent_hook::Status,
    theme: &Theme,
) -> Stateful<Div> {
    // One clock for all dots, so the header's and the sidebar's pulse together.
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let elapsed = START.get_or_init(std::time::Instant::now).elapsed();
    let color = match status {
        agent_hook::Status::Working => theme.agent_working,
        agent_hook::Status::NeedsPermission => theme.agent_permission,
        agent_hook::Status::Done => theme.agent_done,
    };
    div()
        .id(id)
        .flex_none()
        .size(rems(0.5))
        .rounded_full()
        .bg(rgb(color))
        .opacity(pulse_opacity(status, elapsed))
}

/// Window-sized backdrop under a click-opened dropdown, so any click outside the menu
/// (including on its button again) just calls `close`. Holds `menu` when given.
pub(crate) fn click_menu_backdrop(
    menu: Option<Div>,
    window: &Window,
    close: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    // Keep clicks on the menu from reaching the backdrop, which would close it first.
    let menu =
        menu.map(|menu| menu.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()));

    deferred(
        anchored().position(point(px(0.), px(0.))).child(
            div()
                .debug_selector(|| "menu-backdrop".into())
                // Without this, clicks and hovers would also reach the elements beneath.
                .occlude()
                .w(window.viewport_size().width)
                .h(window.viewport_size().height)
                .on_mouse_down(MouseButton::Left, close)
                .children(menu),
        ),
    )
}

/// The box around a dropdown's items.
pub(crate) fn menu_panel(selector: &'static str, items: Div, theme: &Theme) -> Div {
    div()
        .debug_selector(move || selector.into())
        .p_1()
        .min_w(rems(10.0))
        .rounded_md()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.header))
        .text_sm()
        .child(items)
}

/// A dropdown row: label on the left, shortcut hint (may be empty) on the right; greyed out
/// without hover when not `enabled`.
pub(crate) fn menu_item(
    id: impl Into<SharedString>,
    label: impl Into<SharedString>,
    shortcut: &'static str,
    enabled: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let id: SharedString = id.into();
    let selector = id.clone();
    div()
        .id(ElementId::Name(id))
        .debug_selector(move || selector.to_string())
        .flex()
        .justify_between()
        .gap_6()
        .px_2()
        .py_1()
        .rounded_sm()
        .when(enabled, |this| {
            this.cursor_pointer()
                .hover(|style| style.bg(rgb(theme.button)))
        })
        .when(!enabled, |this| this.text_color(rgb(theme.text_muted)))
        .child(label.into())
        .child(div().text_color(rgb(theme.text_muted)).child(shortcut))
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.stack_update_events.is_none() {
            let updates = self.stack_updates.clone();
            self.stack_update_events = Some(cx.subscribe_in(
                &updates,
                window,
                |this, _, event: &StackUpdateEvent, window, cx| {
                    this.stack_update_event(event, window, cx)
                },
            ));
        }
        let theme = Theme::get(cx);
        let canvas = self.canvas_mode().then(|| self.canvas_view(window, cx));
        let body = match self.layout() {
            Some(layout) => self.render_layout(layout, window, cx),
            None => div()
                .debug_selector(|| "empty-workspace".into())
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(theme.text_muted))
                .child(if self.repos.is_empty() {
                    "No repos yet. Add one from the sidebar or the ⋮ menu; ⌘T opens a terminal."
                } else {
                    "No panels open. Press ⌘T for a terminal, ⇧⌘G for a diff."
                })
                .into_any_element(),
        };

        div()
            .track_focus(&self.focus_handle)
            .key_context("Workspace")
            .on_action(
                cx.listener(|this, _: &NewTerminal, window, cx| this.add_terminal(window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewClaude, window, cx| {
                this.open_claude_in(this.default_dir(), window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &NewDiff, window, cx| this.add_diff(None, false, window, cx)),
            )
            .on_action(cx.listener(|this, _: &NewPullRequest, window, cx| {
                this.open_pr(this.default_dir(), window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenNotes, window, cx| {
                this.open_notes(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleCanvasMode, window, cx| {
                this.toggle_canvas_mode(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &NewReview, window, cx| this.add_review(None, window, cx)),
            )
            .on_action(cx.listener(|this, _: &AddRepo, window, cx| this.pick_repos(window, cx)))
            .on_action(cx.listener(|this, _: &NewTask, window, cx| {
                this.new_task(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ImportFromJira, window, cx| {
                this.new_task_from_jira(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ContinueFromPr, window, cx| {
                this.continue_from_pr(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ReloadConfig, window, cx| this.reload_config(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenTasks, window, cx| {
                this.open_tasks(window, cx);
            }))
            .on_action(cx.listener(|this, _: &FindFile, window, cx| {
                this.find_file(this.default_dir(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewTab, window, cx| {
                this.new_tab(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &NextTab, window, cx| this.cycle_tab(true, window, cx)),
            )
            .on_action(
                cx.listener(|this, _: &PreviousTab, window, cx| this.cycle_tab(false, window, cx)),
            )
            .on_action(cx.listener(|this, action: &FocusPanel, window, cx| {
                this.focus_panel(action.0, window, cx)
            }))
            .on_action(cx.listener(|this, action: &ApplyLayout, _, cx| {
                let count = this.shown_count();
                if let Some((_, widths)) = column_presets(count).get(action.0) {
                    this.apply_columns(widths, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &MainStackLayout, _, cx| this.apply_main_stack(cx)))
            .on_action(cx.listener(|this, _: &WidenPanel, window, cx| {
                if let Some(id) = this.focused_panel(window, cx) {
                    this.resize_panel(id, RESIZE_STEP, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &NarrowPanel, window, cx| {
                if let Some(id) = this.focused_panel(window, cx) {
                    this.resize_panel(id, -RESIZE_STEP, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &ClosePanel, window, cx| {
                if let Some(id) = this.focused_panel(window, cx) {
                    this.ask_close_panel(id, window, cx);
                }
            }))
            .on_action(cx.listener(|this, _: &HidePanel, window, cx| {
                if let Some(id) = this.focused_panel(window, cx) {
                    this.hide_panel(id, window, cx);
                }
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .font_family(FONT_FAMILY)
            .text_color(rgb(theme.text))
            // In canvas mode the canvas fills it: no title bar, tabs or popup.
            .when(canvas.is_none(), |this| {
                this.child(self.render_title_bar(cx))
            })
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .child(match canvas {
                        Some(canvas) => canvas.into_any_element(),
                        None => body,
                    })
                    .children(
                        (self.popup().filter(|_| !self.canvas_mode()))
                            .and_then(|id| self.panel(id))
                            .map(|panel| self.render_popup(panel, window, cx)),
                    )
                    .children(self.render_pr_picker(cx)),
            )
            .children(
                self.open_menu
                    .map(|menu| self.render_menu(menu, window, cx)),
            )
    }
}

/// Floating label shown under the pointer while dragging a panel.
struct DragPreview {
    title: SharedString,
}

impl Render for DragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        div()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.button))
            .font_family(FONT_FAMILY)
            .text_color(rgb(theme.text_bright))
            .text_sm()
            .child(self.title.clone())
    }
}

/// An agent's todo list's current item, with how far the list is: "Adding tests (2/5 done)".
fn todo_line(todo: &agent_hook::Todo) -> String {
    format!("{} ({}/{} done)", todo.text, todo.done, todo.total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
    }

    #[test]
    fn a_tasks_walkthrough_prompt_lists_its_dev_agents() {
        let branches = [
            WalkBranch {
                name: "api".into(),
                repo: PathBuf::from("/code/ui"),
                branch: "PROJ-1/api".into(),
                worktree: PathBuf::from("/wt/api"),
                base: None,
            },
            WalkBranch {
                name: "db".into(),
                repo: PathBuf::from("/code/db"),
                branch: "PROJ-1/db".into(),
                worktree: PathBuf::from("/wt/db"),
                base: Some("it started from task A's branch `A/x`".into()),
            },
        ];
        let text = walkthrough_prompt(&Subject::Task("PROJ-1".into()), &branches);
        assert!(
            text.starts_with(
                "Write a walkthrough of this task's changes for the user, who reviews them. Read \
                each Dev agent's changes (in its worktree, everything since its branch left the \
                main branch: `git diff $(git merge-base <main branch> HEAD)`, committed or not) \
                and the code around them"
            ),
            "{text}"
        );
        assert!(
            text.ends_with(
                "The Dev agents:\n\
                - agent api: repo ui, branch `PROJ-1/api`, worktree /wt/api\n\
                - agent db: repo db, branch `PROJ-1/db`, worktree /wt/db; it started from task \
                A's branch `A/x`\n"
            ),
            "{text}"
        );
    }

    #[test]
    fn task_branch_drops_the_task_id_prefix() {
        assert_eq!(
            task_branch("continue-stack/picker", "continue-stack"),
            "picker"
        );
        assert_eq!(task_branch("PROJ-1/api/fix", "PROJ-1"), "api/fix");
        // Another task's branch, a longer id, or only the prefix: left whole.
        assert_eq!(
            task_branch("other/picker", "continue-stack"),
            "other/picker"
        );
        assert_eq!(task_branch("PROJ-12/api", "PROJ-1"), "PROJ-12/api");
        assert_eq!(task_branch("PROJ-1/", "PROJ-1"), "PROJ-1/");
        assert_eq!(task_branch("PROJ-1", "PROJ-1"), "PROJ-1");
    }

    #[test]
    fn repo_branch_names_the_repo_folder_first() {
        assert_eq!(
            repo_branch(Path::new("/home/me/plex"), "fix-login"),
            "plex · fix-login"
        );
        assert_eq!(
            repo_branch(Path::new("/srv/api/"), "PROJ-1/api"),
            "api · PROJ-1/api"
        );
    }

    #[test]
    fn typed_claude_is_taken_over_only_for_an_interactive_session() {
        let typed = |argv: &[&str]| typed_claude_args(&strings(argv)).map(|args| args.to_vec());
        assert_eq!(typed(&["claude"]), Some(vec![]));
        assert_eq!(
            typed(&["/opt/homebrew/bin/claude", "-c"]),
            Some(strings(&["-c"]))
        );
        assert_eq!(
            typed(&["claude", "fix the -p flag"]),
            Some(strings(&["fix the -p flag"]))
        );
        assert_eq!(typed(&["claude", "-p", "hi"]), None);
        assert_eq!(typed(&["claude", "--version"]), None);
        assert_eq!(typed(&["claude", "mcp", "list"]), None);
        assert_eq!(typed(&["-zsh"]), None);
        assert_eq!(typed(&["claude-other"]), None);
        assert_eq!(typed(&[]), None);
    }

    #[test]
    fn claude_command_refuses_control_characters() {
        assert_eq!(
            claude_command("claude", &strings(&["a\nb"]), &[], CLAUDE_PROMPT, None),
            None
        );
        assert_eq!(claude_command("claude", &[], &[], "a\nb", None), None);
        assert_eq!(
            claude_command("claude", &[], &[("X", "a\nb")], "", None),
            None
        );
    }

    #[test]
    fn resumed_lead_is_told_which_agents_run() {
        let text = lead_resumed_message(true, &[("api", true), ("ui", false), ("db", true)]);
        assert!(text.starts_with("Plex: your session was interrupted (Plex restarted)."));
        assert!(text.contains("still running if it kept running in the background): api, db."));
        assert!(text.contains("from the task overview): ui."), "{text}");
        assert!(text.contains("task_status"));
        // One shell word.
        assert!(!text.chars().any(char::is_control));
        assert!(claude_command("claude", &[text], &[], CLAUDE_PROMPT, None).is_some());

        let text = lead_resumed_message(false, &[("api", true)]);
        assert!(text.contains("(your panel was closed and reopened). Agents open: api."));
        assert!(!text.contains("not running"), "{text}");
        let alone = lead_resumed_message(true, &[]);
        assert!(
            !alone.contains("Agents") && !alone.contains("task_status"),
            "{alone}"
        );
        assert!(alone.ends_with("just say so briefly."));
    }

    #[test]
    fn tab_icons_one_per_icon_in_order_at_most_three() {
        use PanelType::*;
        assert_eq!(tab_icons(&[]), Vec::<Icon>::new());
        assert_eq!(
            tab_icons(&[Claude, Terminal, Claude]),
            [Icon::Bot, Icon::Terminal]
        );
        // Diff and Task diff share an icon.
        assert_eq!(tab_icons(&[TaskDiff, Diff, Task]), [Icon::Diff, Icon::Task]);
        assert_eq!(
            tab_icons(&[Terminal, Diff, Claude, Review, File]),
            [Icon::Terminal, Icon::Diff, Icon::Bot]
        );
    }

    #[test]
    fn tab_status_needs_you_first_then_working_then_done() {
        use agent_hook::Status::{Done, NeedsPermission, Working};
        assert_eq!(tab_status(&[]), None);
        assert_eq!(tab_status(&[Done, Done]), Some(Done));
        assert_eq!(tab_status(&[Done, Working, Done]), Some(Working));
        assert_eq!(
            tab_status(&[Working, NeedsPermission, Done]),
            Some(NeedsPermission)
        );
        assert_eq!(tab_status_text(&[]), "");
        assert_eq!(
            tab_status_text(&[NeedsPermission, Working, Working]),
            "2 working, 1 needing you"
        );
        assert_eq!(tab_status_text(&[Done]), "1 done");
    }

    #[test]
    fn status_dots_pulse_faster_when_the_agent_needs_you() {
        use agent_hook::Status;
        let at = |status, secs: f32| pulse_opacity(status, Duration::from_secs_f32(secs));
        // Full at the start of a period, dimmest halfway, back at the end.
        assert_eq!(at(Status::Working, 0.), 1.);
        assert!((at(Status::Working, 1.2) - 0.4).abs() < 1e-3);
        assert!((at(Status::Working, 2.4) - 1.).abs() < 1e-3);
        assert!((at(Status::NeedsPermission, 0.45) - 0.4).abs() < 1e-3);
        assert_eq!(at(Status::Done, 1.2), at(Status::Working, 1.2));
    }

    #[test]
    fn lead_claude_md_lists_what_the_task_builds_on() {
        let dep = task::Task {
            id: "api".into(),
            title: "Add the endpoint".into(),
            work_summary: "- Added GET /items".into(),
            agents: vec![task::TaskAgent {
                name: "server".into(),
                repo: PathBuf::from("/r/server"),
                branch: "api/server".into(),
                worktree: PathBuf::from("/r/server/.claude/worktrees/api-server"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let task = task::Task {
            id: "ui".into(),
            title: "Show items".into(),
            depends_on: vec!["api".into()],
            ..Default::default()
        };
        let text = lead_claude_md(&task, &[(dep, TaskState::Waiting)], "W", &[]);
        assert!(
            text.contains("## Builds on\n")
                && text.contains("starts from that agent's branch")
                && text.contains("PR merges into that dependency's branch")
                && text.contains(
                    "### api: Add the endpoint (Waiting for you)\n\n- Added GET /items\n"
                )
                && text.contains(
                    "- agent server: repo server, branch `api/server`, worktree \
                    /r/server/.claude/worktrees/api-server\n"
                ),
            "{text}"
        );
        assert!(!lead_claude_md(&task, &[], "W", &[]).contains("Builds on"));
    }

    #[test]
    fn workspace_claude_md_lists_the_repos() {
        let repos = [
            (
                PathBuf::from("/Users/me/work/server"),
                Some("main".to_string()),
            ),
            (PathBuf::from("/Users/me/lib/shared"), None),
        ];
        let text = workspace_claude_md("Todo", &repos);
        assert!(text.starts_with("# Workspace \"Todo\"\n\n"), "{text}");
        assert!(
            text.contains(
                ":\n\n- server: /Users/me/work/server (branch `main`)\n\
                - shared: /Users/me/lib/shared\n\n## Tasks\n"
            ),
            "{text}"
        );
        // It knows how to turn work into tasks, and chains of them.
        assert!(text.contains("`propose_task`"), "{text}");
        // Big work as a chain, walked through review, accept and start with the user.
        for tool in [
            "`propose_tasks`",
            "`update_task`",
            "`accept_tasks`",
            "`discard_tasks`",
            "`start_tasks`",
            "`run_chain`",
            "`open_task`",
        ] {
            assert!(text.contains(tool), "{tool}: {text}");
        }
        assert!(
            text.contains("Never accept, discard or start tasks")
                && text.contains("unless the user said so in this conversation"),
            "{text}"
        );
        assert!(text.contains("which is the last one"), "{text}");
        assert!(
            text.contains("`depends_on`") && text.contains("../tasks.json"),
            "{text}"
        );
        assert!(text.contains(task::COMMIT_STYLE), "{text}");
        assert!(workspace_claude_md("x", &[]).contains(":\n\n(none yet)\n"));
    }

    #[test]
    fn lead_claude_md_has_the_task_and_the_repos() {
        let task = task::Task {
            id: "PROJ-1".into(),
            title: "Add dark mode".into(),
            summary: "Add dark mode\nto settings".into(),
            links: vec!["https://jira/PROJ-1".into()],
            files: vec!["spec.md".into()],
            lead: None,
            plan: None,
            agents: vec![task::TaskAgent {
                name: "api".into(),
                repo: PathBuf::from("/Users/me/work/ui"),
                branch: "PROJ-1/api".into(),
                worktree: PathBuf::from("/Users/me/work/ui/.claude/worktrees/PROJ-1-api"),
                session: None,
                work_summary: String::new(),
                last_message: String::new(),
                stack: None,
                base: None,
                chain_linked: false,
            }],
            done: false,
            paused: false,
            stage: task::Stage::Started,
            work_summary: String::new(),
            walkthrough: None,
            walkthrough_page: 0,
            auto: false,
            prs: Vec::new(),
            depends_on: Vec::new(),
            lead_done: false,
            chained: false,
            archived: false,
            start_error: None,
        };
        let repos = [(PathBuf::from("/Users/me/work/ui"), Some("main".to_string()))];
        let text = lead_claude_md(&task, &[], "Todo", &repos);
        assert!(
            text.starts_with("# Task PROJ-1: Add dark mode\n\n"),
            "{text}"
        );
        assert!(text.contains("workspace \"Todo\""), "{text}");
        // Plex doesn't notify for it going idle: it says when the task is done or blocked.
        assert!(text.contains(LEAD_NOTIFY), "{text}");
        // It doesn't re-run the full check for agents that reported it green.
        assert!(text.contains(LEAD_CHECK), "{text}");
        assert!(
            text.contains(
                "## Summary\n\nAdd dark mode\nto settings\n\n## Links\n\n\
                - https://jira/PROJ-1\n\n## Files\n\nIn this folder:\n\n- spec.md\n\n\
                ## Repos\n\nAdded as working directories:\n\n\
                - ui: /Users/me/work/ui (branch `main`)\n\n## Dev agents started\n\n\
                - api: repo ui, branch `PROJ-1/api`, worktree \
                /Users/me/work/ui/.claude/worktrees/PROJ-1-api\n"
            ),
            "{text}"
        );
        assert!(text.contains("call the `propose_plan` tool"), "{text}");
        assert!(
            text.contains("call `message_agent`") && text.contains("`withdraw_plan`"),
            "{text}"
        );
        assert!(text.contains(task::COMMIT_STYLE), "{text}");
        assert!(text.contains(task::PROGRESS_STYLE), "{text}");
        // Without links or files, no empty sections.
        let bare = task::Task {
            links: Vec::new(),
            files: Vec::new(),
            agents: Vec::new(),
            ..task
        };
        let text = lead_claude_md(&bare, &[], "Todo", &[]);
        assert!(
            !text.contains("## Links") && !text.contains("## Files"),
            "{text}"
        );
        assert!(text.ends_with("(none yet)\n"), "{text}");
        assert!(
            text.contains(LEAD_REVIEW) && !text.contains("auto mode"),
            "{text}"
        );
        // In auto mode its plan starts right away, and it asks rather than guesses.
        let auto = task::Task { auto: true, ..bare };
        let text = lead_claude_md(&auto, &[], "Todo", &[]);
        assert!(
            text.contains(LEAD_AUTO) && !text.contains(LEAD_REVIEW),
            "{text}"
        );
    }

    #[test]
    fn pr_tasks_lead_plans_the_prs_work_for_their_agents() {
        let pr = |number: u64, branch: &str| task::TaskPr {
            repo: "me/ui".into(),
            number,
            url: format!("https://github.com/me/ui/pull/{number}"),
            branch: branch.into(),
            local: PathBuf::from("/w/ui"),
            below: None,
        };
        let task = task::Task {
            id: "pr-7".into(),
            title: "Login +1".into(),
            summary: "Fix the review comments".into(),
            prs: vec![pr(7, "feat/login"), pr(9, "feat/logout")],
            agents: vec![task::TaskAgent {
                name: "ui-7".into(),
                repo: PathBuf::from("/w/ui"),
                branch: "feat/login".into(),
                worktree: PathBuf::from("/w/ui/.claude/worktrees/feat-login"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = lead_claude_md(&task, &[], "W", &[]);
        assert!(
            text.contains(
                "## Pull requests\n\nThis task continues these pull requests. Each one's branch \
                is already checked out in the worktree of an existing Dev agent of this task"
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "- #7 (https://github.com/me/ui/pull/7) of me/ui: repo ui, branch `feat/login`, \
                Dev agent ui-7, worktree /w/ui/.claude/worktrees/feat-login\n"
            ) && text.contains("- #9 (https://github.com/me/ui/pull/9) of me/ui"),
            "{text}"
        );
        assert!(
            text.contains("`gh pr view <number> --repo <repo> --comments`")
                && text.contains("`gh pr checks <number> --repo <repo>`")
                && text.contains("Then plan as usual")
                && text.contains("by naming that agent in `propose_plan`")
                && !text.contains("wait for the user"),
            "{text}"
        );
        // In auto mode, as any task's.
        let auto = task::Task { auto: true, ..task };
        let text = lead_claude_md(&auto, &[], "W", &[]);
        assert!(
            text.contains(LEAD_AUTO) && !text.contains("In auto mode too"),
            "{text}"
        );
        // Other tasks have no such section.
        let plain = task::Task {
            prs: Vec::new(),
            ..auto
        };
        assert!(!lead_claude_md(&plain, &[], "W", &[]).contains("Pull requests"));
    }

    #[test]
    fn a_stacked_pr_tasks_lead_gets_the_stacks_order_and_rules() {
        let pr = |number: u64, branch: &str, below: Option<&str>| task::TaskPr {
            repo: "me/ui".into(),
            number,
            url: format!("https://github.com/me/ui/pull/{number}"),
            branch: branch.into(),
            local: PathBuf::from("/w/ui"),
            below: below.map(String::from),
        };
        let task = task::Task {
            id: "pr-12".into(),
            prs: vec![
                pr(12, "logic", None),
                pr(13, "tests", Some("logic")),
                pr(14, "docs", Some("tests")),
            ],
            agents: vec![task::TaskAgent {
                name: "ui-14".into(),
                repo: PathBuf::from("/w/ui"),
                branch: "docs".into(),
                worktree: PathBuf::from("/w/ui/.claude/worktrees/docs"),
                ..Default::default()
            }],
            ..Default::default()
        };
        let text = lead_claude_md(&task, &[], "W", &[]);
        for part in [
            "### Stack in ui\n\nThese PRs are a stack, bottom first: each one's branch is based \
            on the one below and contains everything below it.",
            "1. #12 (bottom): agent ui-12, branch `logic`\n2. #13: agent ui-13, branch \
            `tests`\n3. #14 (top: has the whole stack): agent ui-14, branch `docs`\n",
            "A change goes to the LOWEST PR it belongs in",
            "a logic fix to the bottom PR's, a test change to the tests PR's",
            "Never have the same change made in two PRs",
            "uncommitted changes don't reach the PRs above",
            "call the `propagate_stack` tool",
            "Never test the whole feature before that's done, and test only from the top PR's \
            worktree (#14, agent ui-14, worktree /w/ui/.claude/worktrees/docs)",
            "Don't rebase or force-push",
        ] {
            assert!(text.contains(part), "{part}\n\n{text}");
        }
        // Not a stack: no such part.
        let apart = task::Task {
            prs: vec![pr(12, "logic", None), pr(15, "other", None)],
            ..task
        };
        assert!(!lead_claude_md(&apart, &[], "W", &[]).contains("### Stack"));
    }

    #[test]
    fn claude_in_plex_folders_starts_after_trusting_them() {
        let command = trusting(
            Path::new("/Apps/My plex/plex"),
            Path::new("/Users/me/.plex/workspaces/a b"),
            "claude --session-id x",
        )
        .unwrap();
        assert_eq!(
            command,
            "/Apps/My\\ plex/plex --trust-folder /Users/me/.plex/workspaces/a\\ b; \
            claude --session-id x"
        );
        assert_eq!(
            trusting(Path::new("/plex"), Path::new("/a\nb"), "claude"),
            None
        );
    }

    #[test]
    fn resume_attaches_to_a_session_running_in_the_background() {
        let tmp = std::env::temp_dir().join(format!("plex-attach-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let script = |name: &str, body: &str| {
            let path = tmp.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755))
                .unwrap();
            path
        };
        // Claude prints how it was started.
        let claude = script("my claude", r#"echo "claude $*""#);
        let session = Uuid::parse_str("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let run = |exe: &Path| {
            let resume = format!(
                "{} --resume {session}",
                shell_word(claude.to_str().unwrap()).unwrap()
            );
            let command =
                resume_or_attach(exe, claude.to_str().unwrap(), session, &resume).unwrap();
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", &command])
                .output()
                .unwrap();
            String::from_utf8(output.stdout).unwrap()
        };
        // Running in the background: attached by its short id.
        let running = script(
            "running",
            r#"[ "$1" = "--background-session" ] && echo 67e55044"#,
        );
        assert_eq!(run(&running), "claude attach 67e55044\n");
        // Not running: resumed.
        let stopped = script("stopped", "exit 1");
        assert_eq!(run(&stopped), format!("claude --resume {session}\n"));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn claude_command_passes_prompt_and_hooks_through_the_shell_intact() {
        let session = Uuid::parse_str("67e55044-10b1-426f-9247-bb680e5fe0c8").unwrap();
        let exe = PathBuf::from("/Apps/My plex/plex");
        let file = PathBuf::from("/Users/me/Library/Application Support/plex/agents/x.json");
        let args = strings(&["--session-id", &session.to_string(), "it's \"quoted\"", ""]);
        let command = claude_command(
            CLAUDE_COMMAND,
            &args,
            &[("PLEX_TEST", "a b")],
            CLAUDE_PROMPT,
            Some(&(exe.clone(), file.clone())),
        )
        .unwrap();
        // Run by a real shell with `claude` swapped for printing the variables and each argument.
        let print = r#"sh -c 'printf "%s\n" "$PLEX_EVENTS" "$PLEX_TEST" "$@"' sh"#;
        let script = command.replacen(CLAUDE_COMMAND, print, 1);
        let output = std::process::Command::new("/bin/sh")
            .args(["-c", &script])
            .output()
            .unwrap();
        let output = String::from_utf8(output.stdout).unwrap();
        let lines: Vec<&str> = output.lines().collect();
        assert_eq!(
            lines,
            [
                file.to_str().unwrap(),
                "a b",
                "--session-id",
                "67e55044-10b1-426f-9247-bb680e5fe0c8",
                "it's \"quoted\"",
                "",
                "--append-system-prompt",
                CLAUDE_PROMPT,
                "--settings",
                agent_hook::settings(&exe).as_str(),
            ]
        );
    }
}
