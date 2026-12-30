pub mod agent_hook;
pub mod canvas;
pub mod canvas_flow;
pub mod canvas_ports;
pub mod canvas_view;
pub mod chain_view;
pub mod claude_trust;
pub mod config;
pub mod diff_counts;
pub mod diff_view;
pub mod file_finder;
pub mod file_view;
pub mod finish_chain_view;
pub mod git;
pub mod github;
pub mod icon;
pub mod jira;
pub mod jira_search_view;
pub mod launch;
pub mod layout;
pub mod link;
pub mod markdown;
pub mod markdown_view;
pub mod notes;
pub mod notes_view;
pub mod notifications;
pub mod palette;
pub mod panel;
pub mod paths;
pub mod pr_actions;
pub mod pr_edit;
pub mod pr_search_view;
pub mod pr_status;
pub mod pr_view;
pub mod review;
pub mod review_view;
pub mod selectable_text;
pub mod settings_view;
pub mod split_view;
pub mod stack;
pub mod stack_update;
pub mod stack_updates;
pub mod state;
pub mod status;
pub mod subagent_task;
pub mod task;
pub mod task_diff_view;
pub mod task_list_view;
pub mod task_mcp;
pub mod task_review_view;
pub mod task_view;
pub mod terminal;
pub mod terminal_view;
pub mod text_input;
pub mod theme;
pub mod tooltip;
pub mod tracked_pr_view;
pub mod tracked_prs;
pub mod transcript;
pub mod usage;
pub mod usage_view;
pub mod walkthrough_job;
pub mod walkthrough_view;
pub mod workspace;
pub mod workspaces;

pub use workspace::Workspace;
pub use workspaces::Workspaces;

use gpui::{App, KeyBinding, actions};

/// A test build (unit tests, or tests/ through the `test-support` feature): the real external
/// CLIs (gh, claude, acli, zed, osascript, ioreg) are never run; tests script fakes by path.
pub const IN_TESTS: bool = cfg!(any(test, feature = "test-support"));

/// Monospace font used for the whole UI (chrome, tooltips, terminal, diff).
pub const FONT_FAMILY: &str = "Menlo";

actions!(plex, [Quit]);

/// Registers app-wide actions and key bindings.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    text_input::bind_keys(cx);
    selectable_text::init(cx);
    cx.bind_keys((1..=9).map(|n| {
        KeyBinding::new(
            &format!("cmd-{n}"),
            workspace::FocusPanel(n),
            Some("Workspace"),
        )
    }));
    cx.bind_keys((1..=9).map(|n| {
        KeyBinding::new(
            &format!("ctrl-{n}"),
            workspaces::ActivateWorkspace(n),
            Some("Workspaces"),
        )
    }));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-shift-n", workspaces::NewWorkspace, Some("Workspaces")),
        KeyBinding::new("cmd-b", workspaces::ToggleSidebar, Some("Workspaces")),
        KeyBinding::new(
            "cmd-p",
            workspaces::ToggleCommandPalette,
            Some("Workspaces"),
        ),
        KeyBinding::new(
            "cmd-shift-w",
            workspaces::CloseWorkspace,
            Some("Workspaces"),
        ),
        KeyBinding::new("cmd-=", workspaces::ZoomIn, Some("Workspaces")),
        KeyBinding::new("cmd-+", workspaces::ZoomIn, Some("Workspaces")),
        KeyBinding::new("cmd--", workspaces::ZoomOut, Some("Workspaces")),
        KeyBinding::new("cmd-0", workspaces::ResetZoom, Some("Workspaces")),
        KeyBinding::new("cmd-t", workspace::NewTerminal, Some("Workspace")),
        KeyBinding::new(
            "cmd-shift-k",
            workspace::ToggleCanvasMode,
            Some("Workspace"),
        ),
        KeyBinding::new("cmd-alt-t", workspace::NewTab, Some("Workspace")),
        // ⇧⌘] / ⇧⌘[: gpui reports shifted punctuation as the shifted character.
        KeyBinding::new("cmd-}", workspace::NextTab, Some("Workspace")),
        KeyBinding::new("cmd-{", workspace::PreviousTab, Some("Workspace")),
        KeyBinding::new("cmd-shift-c", workspace::NewClaude, Some("Workspace")),
        KeyBinding::new("cmd-shift-g", workspace::NewDiff, Some("Workspace")),
        KeyBinding::new("cmd-shift-r", workspace::NewReview, Some("Workspace")),
        KeyBinding::new("cmd-o", workspace::FindFile, Some("Workspace")),
        KeyBinding::new("cmd-,", workspace::OpenSettings, Some("Workspace")),
        KeyBinding::new("cmd-r", diff_view::Refresh, Some("DiffView")),
        KeyBinding::new("cmd-f", diff_view::FocusFilter, Some("DiffView")),
        KeyBinding::new("cmd-enter", review_view::SendReview, Some("ReviewView")),
        KeyBinding::new("cmd-c", diff_view::Copy, Some("DiffView")),
        KeyBinding::new("cmd-enter", diff_view::SendSelection, Some("DiffView")),
        KeyBinding::new("cmd-c", file_view::Copy, Some("FileView")),
        KeyBinding::new("cmd-enter", file_view::SendSelection, Some("FileView")),
        KeyBinding::new("left", walkthrough_view::PreviousStep, Some("Walkthrough")),
        KeyBinding::new("right", walkthrough_view::NextStep, Some("Walkthrough")),
        KeyBinding::new("cmd-w", workspace::ClosePanel, Some("Workspace")),
        KeyBinding::new("cmd-shift-h", workspace::HidePanel, Some("Workspace")),
        KeyBinding::new("cmd-alt-=", workspace::WidenPanel, Some("Workspace")),
        KeyBinding::new("cmd-alt--", workspace::NarrowPanel, Some("Workspace")),
        KeyBinding::new("cmd-v", terminal_view::Paste, Some("Terminal")),
        KeyBinding::new("cmd-c", terminal_view::Copy, Some("Terminal")),
        KeyBinding::new("cmd-shift-t", panel::NewTaskFromSelection, Some("Terminal")),
        KeyBinding::new("cmd-shift-t", panel::NewTaskFromSelection, Some("FileView")),
    ]);
}
