use std::path::PathBuf;

use gpui::{AnyView, App, Entity, FocusHandle, Focusable, Render, SharedString, actions};

use crate::icon::Icon;
use crate::layout::PanelId;

/// Emitted by a view to send text to an agent's terminal (the workspace picks which); with
/// `new_line`, the agent's input moves to a fresh line after it, to add to what was sent.
pub struct SendText {
    pub text: String,
    pub new_line: bool,
}

// Handled by views with a selection (terminal, file preview), bound to ⇧⌘T in `lib.rs`.
actions!(panel, [NewTaskFromSelection]);

/// Emitted by a view for "New task" on its selection: the workspace opens New task's form with
/// this text as the summary.
pub struct NewTaskFrom(pub String);

/// What kind of content a panel shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelType {
    Terminal,
    // A terminal running Claude Code.
    Claude,
    Diff,
    Review,
    File,
    Settings,
    Notes,
    Task,
    TaskDiff,
    TaskReview,
    // The workspace's task list.
    Tasks,
    // A worktree's branch's GitHub pull request.
    PullRequest,
    // A task's walkthrough: its changes step by step.
    Walkthrough,
    // A task agent's branch split into stacked PRs (logic, docs/comments).
    Split,
    // A chain of dependent tasks as one waterfall.
    Chain,
    // A tracked PR or stack's overview (the sidebar's PRs section).
    TrackedPr,
    // "Finish chain…"'s confirm: a chain's tasks with their worktrees to remove.
    FinishChain,
}

impl PanelType {
    /// Types the sidebar's "Open:" row has an icon for.
    pub const OPENABLE: [PanelType; 6] = [
        PanelType::Terminal,
        PanelType::Claude,
        PanelType::Diff,
        PanelType::Review,
        PanelType::File,
        PanelType::PullRequest,
    ];

    /// Name as shown in the UI, shortcut (empty without one) and icon.
    pub fn label(self) -> (&'static str, &'static str, Icon) {
        match self {
            PanelType::Terminal => ("Terminal", "⌘T", Icon::Terminal),
            PanelType::Claude => ("Claude Code", "⇧⌘C", Icon::Bot),
            PanelType::Diff => ("Diff", "⇧⌘G", Icon::Diff),
            PanelType::Review => ("Code review", "⇧⌘R", Icon::Review),
            PanelType::File => ("File", "⌘O", Icon::File),
            PanelType::Settings => ("Settings", "⌘,", Icon::Settings),
            PanelType::Notes => ("Notes", "", Icon::Notes),
            PanelType::Task => ("Task", "", Icon::Task),
            PanelType::TaskDiff => ("Task diff", "", Icon::Diff),
            PanelType::TaskReview => ("Task review", "", Icon::Review),
            PanelType::Tasks => ("Tasks", "", Icon::Tasks),
            PanelType::PullRequest => ("Pull request", "", Icon::GitPullRequest),
            PanelType::Walkthrough => ("Walkthrough", "", Icon::Route),
            PanelType::Split => ("Stacked PRs", "", Icon::Layers),
            PanelType::Chain => ("Chain", "", Icon::Link),
            PanelType::TrackedPr => ("PR", "", Icon::GitPullRequest),
            PanelType::FinishChain => ("Finish chain", "", Icon::Check),
        }
    }

    /// Tooltip of a button opening one: its name, with its shortcut if it has one.
    pub fn tooltip(self) -> String {
        match self.label() {
            (name, "", _) => name.to_string(),
            (name, shortcut, _) => format!("{name} ({shortcut})"),
        }
    }

    /// Short lowercase name for debug selectors.
    pub fn id(self) -> &'static str {
        match self {
            PanelType::Terminal => "terminal",
            PanelType::Claude => "claude",
            PanelType::Diff => "diff",
            PanelType::Review => "review",
            PanelType::File => "file",
            PanelType::Settings => "settings",
            PanelType::Notes => "notes",
            PanelType::Task => "task",
            PanelType::TaskDiff => "task-diff",
            PanelType::TaskReview => "task-review",
            PanelType::Tasks => "tasks",
            PanelType::PullRequest => "pull-request",
            PanelType::Walkthrough => "walkthrough",
            PanelType::Split => "split",
            PanelType::Chain => "chain",
            PanelType::TrackedPr => "tracked-pr",
            PanelType::FinishChain => "finish-chain",
        }
    }
}

/// A movable area of the workspace showing any kind of content (terminal, diff, ...).
pub struct Panel {
    pub id: PanelId,
    pub kind: PanelType,
    pub title: SharedString,
    // Folder the content belongs to (a terminal's start folder, a diff's repo, a previewed
    // file); tells which worktree the panel is in.
    pub dir: PathBuf,
    // Type-erased so the workspace can lay out any view without knowing what it renders;
    // `kind` tells which view it is.
    pub view: AnyView,
    // Used to focus the content and to tell which panel is active.
    pub focus_handle: FocusHandle,
}

impl Panel {
    pub fn new<V: Render + Focusable>(
        id: PanelId,
        kind: PanelType,
        title: impl Into<SharedString>,
        dir: PathBuf,
        view: Entity<V>,
        cx: &App,
    ) -> Self {
        Self {
            id,
            kind,
            title: title.into(),
            dir,
            focus_handle: view.focus_handle(cx),
            view: view.into(),
        }
    }
}
