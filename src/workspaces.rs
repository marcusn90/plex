//! Root view of the main window: several workspaces, each with its own panels, and a rail on
//! the left to switch between them that expands into a sidebar listing their panels.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::App;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, CursorStyle, Div, DragMoveEvent, EmptyView,
    Entity, EventEmitter, FocusHandle, Focusable, FontWeight, MouseButton, PathPromptOptions,
    Pixels, Rems, SharedString, Stateful, Window, actions, anchored, bounce, deferred, div,
    ease_in_out, prelude::*, px, relative, rems, rgb, rgba,
};

use crate::FONT_FAMILY;
use crate::agent_hook;
use crate::config;
use crate::diff_counts::{self, DiffCounts};
use crate::git;
use crate::github;
use crate::icon::{Icon, icon, icon_button};
use crate::launch::{self, ConfigWorkspace};
use crate::layout::{MAIN_STACK_MIN_PANELS, column_presets};
use crate::notifications::{self, Notification, Notifications};
use crate::palette::{Command, CommandPalette, Item, PaletteEvent, number_hint};
use crate::panel::PanelType;
use crate::paths::{folder_name, home_relative};
use crate::pr_status::{self, PrStatus};
use crate::stack::StackPart;
use crate::stack_updates::{self, StackUpdates};
use crate::state::{self, AppState, JsonFile, Saved, WindowState, WorkspaceState};
use crate::status::{Level, Message, Messages};
use crate::task_list_view::Filter;
use crate::task_view::{AnswerClaude, FocusAgent, TaskState};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_prs::TrackedPr;
use crate::usage_view::UsageView;
use crate::workspace::{
    self, TITLE_HEIGHT, TaskGroup, Workspace, WorktreeGroup, agent_status_dot, click_menu_backdrop,
    menu_item, menu_panel, repo_branch, task_branch,
};

mod prs_section;

actions!(
    workspaces,
    [
        NewWorkspace,
        CloseWorkspace,
        ToggleSidebar,
        ZoomIn,
        ZoomOut,
        ResetZoom,
        ToggleCommandPalette,
        OpenConfig,
        ToggleNotifications
    ]
);

/// Switches to the workspace with this 1-based number (⌃1..⌃9).
#[derive(Clone, PartialEq, gpui::Action)]
#[action(namespace = workspaces, no_json)]
pub struct ActivateWorkspace(pub usize);

// gpui's default rem. Sizes in the UI are in rems, so zooming is scaling the rem.
const BASE_REM_SIZE: Pixels = px(16.);
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 2.;
const ZOOM_STEP: f32 = 0.1;
const RAIL_WIDTH: Rems = Rems(2.5);
const SIDEBAR_WIDTH: Pixels = px(220.);
pub const MIN_SIDEBAR_WIDTH: Pixels = px(140.);
pub const MAX_SIDEBAR_WIDTH: Pixels = px(480.);
const STATUS_BAR_HEIGHT: Rems = Rems(1.5);
// The sidebar lists repos, worktrees and panels as a tree: each level moves a row's icon
// column right by a step.
const TREE_PADDING: f32 = 0.5;
const TREE_STEP: f32 = 0.75;
// Icon column of tree rows, so names line up with or without an icon.
const TREE_ICON_SLOT: f32 = 0.875;
const TREE_ICON_SIZE: Rems = Rems(0.75);
// A new message briefly tints the status bar in its level's color, fading in and out.
const FLASH_DURATION: Duration = Duration::from_millis(900);
const FLASH_ALPHA: f32 = 80.;
// Status bar icons in the order shown.
const LEVELS: [Level; 3] = [Level::Error, Level::Warning, Level::Info];

/// Drag payload for resizing the sidebar by its right edge.
struct SidebarResize;

struct Entry {
    workspace: Entity<Workspace>,
    // What had focus when the user switched away; restored on switching back.
    focus: Option<FocusHandle>,
    // Whether the sidebar lists this workspace's panels.
    expanded: bool,
}

pub struct Workspaces {
    entries: Vec<Entry>,
    active: usize,
    // How a new workspace starts: Claude in the app, a plain shell in tests.
    new_workspace: NewWorkspaceFn,
    // Expanded sidebar (names and panels) instead of the narrow rail of numbers.
    sidebar_open: bool,
    sidebar_width: Pixels,
    // Compact view: a group's panels as one row of icons, its actions in a "⋮" menu.
    sidebar_compact: bool,
    // The sidebar's open "⋮" menu (compact view), by its button's selector.
    sidebar_menu: Option<String>,
    // The canvas mode burger's menu is open.
    canvas_menu: bool,
    // UI scale; 1 is the default size.
    zoom: f32,
    // Shown in the status bar; shared with every workspace, which tags its own.
    messages: Entity<Messages>,
    // Level whose messages the status bar popup lists.
    status_popup: Option<Level>,
    // Notifications about agents, shared with every workspace; listed under the title bar's
    // bell while `notifications_open`.
    notifications: Entity<Notifications>,
    notifications_open: bool,
    // What Plex itself uses, at the left of the status bar.
    usage: Entity<UsageView>,
    // Name box for a new workspace, shown at the end of the sidebar.
    new_workspace_name: Option<Entity<TextInput>>,
    // Open command palette (⌘P), and what had focus before it, given back on closing.
    palette: Option<Entity<CommandPalette>>,
    palette_return: Option<FocusHandle>,
    // File the app state is saved to between launches; `None` (tests) saves nothing.
    state_file: Option<JsonFile>,
    window_bounds: Option<WindowState>,
    // Launched with a config: the window shows only its workspace (no new ones).
    config_mode: bool,
    // Links to config workspaces that couldn't be opened this time (e.g. open in another
    // Plex), kept in the session for the next launch.
    unopened: Vec<WorkspaceState>,
    // Task hovered in the sidebar (workspace index, task id); its worktrees are highlighted.
    hovered_task: Option<(usize, String)>,
}

/// A panel listed in the sidebar: its number in the shown tab's layout order (`None` when not
/// in it), id, title, icon and its agent's status.
type PanelRow = (
    Option<usize>,
    usize,
    SharedString,
    Icon,
    Option<agent_hook::Status>,
);

/// A worktree group as the sidebar draws it (`render_sidebar_worktree`), with what its heading
/// shows.
struct SidebarWorktree {
    group: WorktreeGroup,
    members: Vec<PanelRow>,
    status: Option<WorktreeStatus>,
    // Only other worktrees than the repo's own get one.
    color: Option<u32>,
    // Its task is hovered.
    highlighted: bool,
    pr: Option<github::PullRequest>,
    // Its branch's changes, once counted, with the dependency task they're since (else the
    // main branch).
    counts: Option<(git::ChangeCounts, Option<String>)>,
    // Its stacked PRs' parts, with their branches' PR status.
    parts: Vec<(StackPart, PrStatus)>,
    // Whether the stack its branch is in is behind its base (the workspace's).
    stack_updates: Entity<StackUpdates>,
    // Whether its branch is behind origin's, and pulling it (the workspace's).
    diff_counts: Entity<DiffCounts>,
}

/// What an item of a sidebar "⋮" menu (compact view) does.
#[derive(Clone)]
enum SidebarAction {
    Open(PanelType, PathBuf),
    NewWorktree(PathBuf),
    RemoveRepo(PathBuf),
    RemoveWorktree(git::Worktree),
    Pull(PathBuf),
    // The overview of the tracked row with this id (`Tracked::id`).
    OpenTracked(String),
    // A tracked PR's panel (or its page on GitHub).
    OpenTrackedPr(TrackedPr),
    // "Update from main" of the tracked row with this stack update plan key.
    UpdateTracked(String),
    // Stops tracking row `0` of the PRs section.
    Untrack(usize),
    // Opens the "Ask agent…" box of the tracked row with this id (`Tracked::id`).
    AskTracked(String),
    // New task's form with the PRs of the tracked row with this id.
    TaskFromTracked(String),
    // The tracked row with this id as PR nodes on the canvas, in canvas mode.
    CanvasTracked(String),
}

impl SidebarAction {
    /// Its menu item's selector, after the menu's.
    fn id(&self) -> String {
        match self {
            SidebarAction::Open(kind, _) => format!("open-{}", kind.id()),
            SidebarAction::NewWorktree(_) => "new-worktree".to_string(),
            SidebarAction::Pull(_) => "pull".to_string(),
            SidebarAction::OpenTracked(_) => "open".to_string(),
            SidebarAction::OpenTrackedPr(_) => "open-pr".to_string(),
            SidebarAction::UpdateTracked(_) => "update".to_string(),
            SidebarAction::Untrack(_) => "untrack".to_string(),
            SidebarAction::AskTracked(_) => "ask".to_string(),
            SidebarAction::TaskFromTracked(_) => "task".to_string(),
            SidebarAction::CanvasTracked(_) => "canvas".to_string(),
            SidebarAction::RemoveRepo(_) | SidebarAction::RemoveWorktree(_) => "remove".to_string(),
        }
    }
}

/// "Open" menu items for each panel type that opens in a folder, in `dir`.
fn open_items(dir: &std::path::Path) -> Vec<(String, &'static str, SidebarAction)> {
    PanelType::OPENABLE
        .map(|kind| {
            let (name, shortcut, _) = kind.label();
            (
                format!("Open {name}"),
                shortcut,
                SidebarAction::Open(kind, dir.to_path_buf()),
            )
        })
        .to_vec()
}

/// Makes a workspace rooted at the given folder, reporting to the given messages.
type NewWorkspaceFn =
    fn(PathBuf, Entity<Messages>, &mut Window, &mut Context<Workspace>) -> Workspace;

impl Workspaces {
    /// Starts with one workspace in `root` made by `new_workspace`, which also makes the later
    /// ones.
    pub fn new(
        new_workspace: NewWorkspaceFn,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(new_workspace, window, cx);
        this.open_workspace(root, window, cx);
        this
    }

    /// Brings back the workspaces saved in `state`, with the config workspaces it links to
    /// from `linked` (as opened by `launch`); `new_workspace` makes later ones. Starts like
    /// `new` in `root` when none were saved.
    pub fn restore(
        new_workspace: NewWorkspaceFn,
        state: &AppState,
        mut linked: Vec<ConfigWorkspace>,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut this = Self::empty(new_workspace, window, cx);
        // Nothing saved yet keeps the defaults (sidebar open).
        if !state.workspaces.is_empty() {
            this.sidebar_open = state.sidebar_open;
            this.sidebar_width =
                px(state.sidebar_width).clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
            this.sidebar_compact = state.sidebar_compact;
            this.zoom = state.zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        }
        for saved in &state.workspaces {
            let messages = this.messages.clone();
            let workspace = match &saved.config {
                Some(path) => match linked.iter().position(|opened| opened.config.path == *path) {
                    Some(ix) => {
                        let opened = linked.remove(ix);
                        cx.new(|cx| Workspace::from_config(opened, messages, window, cx))
                    }
                    None => {
                        this.unopened.push(saved.clone());
                        continue;
                    }
                },
                None => cx.new(|cx| Workspace::restore(saved, messages, window, cx)),
            };
            this.push_workspace(workspace, saved.expanded, cx);
        }
        if this.entries.is_empty() {
            this.open_workspace(root, window, cx);
            return this;
        }
        this.active = state.active.min(this.entries.len() - 1);
        this.update_closable(cx);
        this.restore_focus(window, cx);
        this
    }

    fn empty(new_workspace: NewWorkspaceFn, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let messages = cx.new(|_| Messages::default());
        cx.observe(&messages, |_, _, cx| cx.notify()).detach();
        let notifications = cx.new(|_| Notifications::default());
        cx.observe(&notifications, |_, _, cx| cx.notify()).detach();
        let usage = cx.new(UsageView::new);
        // Any change to what's shown here (sidebar, workspaces) may need saving.
        cx.observe_self(|this, cx| this.schedule_save(cx)).detach();
        // From a tracked PR's agent's line in the sidebar (`render_live`).
        cx.subscribe_self(|this, event: &AnswerClaude, cx| {
            for entry in &this.entries {
                (entry.workspace).update(cx, |ws, cx| ws.answer_claude(&event.0, &event.1, cx));
            }
        })
        .detach();
        let this = cx.entity();
        cx.subscribe_in(&this, window, |this, _, event: &FocusAgent, window, cx| {
            this.focus_tracked_agent(&event.0, window, cx)
        })
        .detach();
        Self {
            entries: Vec::new(),
            active: 0,
            new_workspace,
            sidebar_open: true,
            sidebar_width: SIDEBAR_WIDTH,
            sidebar_compact: false,
            sidebar_menu: None,
            canvas_menu: false,
            zoom: 1.,
            messages,
            status_popup: None,
            notifications,
            notifications_open: false,
            usage,
            new_workspace_name: None,
            palette: None,
            palette_return: None,
            state_file: None,
            window_bounds: None,
            config_mode: false,
            unopened: Vec::new(),
            hovered_task: None,
        }
    }

    /// Shows only the workspace of the config the app was launched with: no new workspaces,
    /// configs opened or saved.
    pub fn set_config_mode(&mut self, cx: &mut Context<Self>) {
        self.config_mode = true;
        for entry in &self.entries {
            entry
                .workspace
                .update(cx, |workspace, cx| workspace.set_can_save_config(false, cx));
        }
        cx.notify();
    }

    /// Saves the app state to `path` from now on: shortly after changes, and on quit.
    pub fn save_to(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.state_file = Some(JsonFile::new(path, None));
        self.window_bounds = Some(WindowState::new(window.window_bounds()));
        cx.observe_window_bounds(window, |this, window, cx| {
            this.window_bounds = Some(WindowState::new(window.window_bounds()));
            this.schedule_save(cx);
        })
        .detach();
        Self::save_on_quit(cx);
    }

    /// Everything `restore` needs to bring this window back.
    pub fn snapshot(&self, cx: &App) -> AppState {
        let mut workspaces: Vec<_> = self
            .entries
            .iter()
            .map(|entry| {
                let workspace = entry.workspace.read(cx);
                // It saves itself in its config's data folder; the session keeps the link.
                if workspace.saves_itself()
                    && let Some(config) = workspace.config()
                {
                    return WorkspaceState {
                        name: workspace.name().to_string(),
                        expanded: entry.expanded,
                        config: Some(config.path.clone()),
                        ..WorkspaceState::default()
                    };
                }
                WorkspaceState {
                    expanded: entry.expanded,
                    ..workspace.snapshot(cx)
                }
            })
            .collect();
        workspaces.extend(self.unopened.iter().cloned());
        AppState {
            version: state::VERSION,
            window: self.window_bounds.clone(),
            sidebar_open: self.sidebar_open,
            sidebar_width: self.sidebar_width.into(),
            sidebar_compact: self.sidebar_compact,
            zoom: self.zoom,
            active: self.active,
            workspaces,
        }
    }

    /// Adds a status bar message not tied to a workspace.
    pub fn report(&self, level: Level, text: impl Into<String>, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.push(level, None, text, cx));
    }

    pub fn workspaces(&self) -> Vec<Entity<Workspace>> {
        self.entries.iter().map(|e| e.workspace.clone()).collect()
    }

    /// 0-based index of the shown workspace.
    pub fn active(&self) -> usize {
        self.active
    }

    pub fn active_workspace(&self) -> &Entity<Workspace> {
        &self.entries[self.active].workspace
    }

    pub fn sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    pub fn sidebar_width(&self) -> Pixels {
        self.sidebar_width
    }

    pub fn zoom(&self) -> f32 {
        self.zoom
    }

    /// Scales the whole UI (text, icons, spacing) by `zoom`, within MIN_ZOOM..=MAX_ZOOM.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        // Rounded so repeated steps land on exact tenths.
        self.zoom = ((zoom * 10.).round() / 10.).clamp(MIN_ZOOM, MAX_ZOOM);
        cx.notify();
    }

    /// ⌘= / ⌘−: zooms the shown workspace's canvas in canvas mode, else the whole UI.
    fn zoom_in_or_out(&mut self, zoom_in: bool, cx: &mut Context<Self>) {
        let workspace = self.active_workspace().clone();
        if workspace.read(cx).canvas_mode() {
            let factor = crate::canvas_view::ZOOM_STEP;
            let factor = if zoom_in { factor } else { 1. / factor };
            workspace.update(cx, |ws, cx| ws.canvas_zoom_by(factor, cx));
        } else if zoom_in {
            self.set_zoom(self.zoom + ZOOM_STEP, cx);
        } else {
            self.set_zoom(self.zoom - ZOOM_STEP, cx);
        }
    }

    /// ⌘0: the canvas to 100% in canvas mode, else the whole UI.
    fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        let workspace = self.active_workspace().clone();
        if workspace.read(cx).canvas_mode() {
            workspace.update(cx, |ws, cx| ws.canvas_zoom(1., cx));
        } else {
            self.set_zoom(1., cx);
        }
    }

    /// Whether the sidebar lists the panels of workspace `ix` (0-based).
    pub fn expanded(&self, ix: usize) -> bool {
        self.entries.get(ix).is_some_and(|entry| entry.expanded)
    }

    pub fn messages(&self) -> &Entity<Messages> {
        &self.messages
    }

    pub fn notifications(&self) -> &Entity<Notifications> {
        &self.notifications
    }

    pub fn usage_view(&self) -> &Entity<UsageView> {
        &self.usage
    }

    pub fn notifications_open(&self) -> bool {
        self.notifications_open
    }

    /// Opens the notifications dropdown (they're seen then), or closes it if open.
    fn toggle_notifications(&mut self, cx: &mut Context<Self>) {
        self.notifications_open = !self.notifications_open;
        if self.notifications_open {
            self.notifications
                .update(cx, |notifications, cx| notifications.mark_all_seen(cx));
        }
        cx.notify();
    }

    /// Closes the dropdown, switches to notification `id`'s workspace and opens what it's
    /// about; nothing when its workspace is closed.
    fn open_notification(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.notifications_open = false;
        cx.notify();
        let Some(notification) = self.notifications.read(cx).get(id).cloned() else {
            return;
        };
        let Some(ix) = self
            .entries
            .iter()
            .position(|entry| entry.workspace.entity_id() == notification.workspace.0)
        else {
            return;
        };
        self.activate(ix, window, cx);
        self.entries[ix].workspace.update(cx, |workspace, cx| {
            workspace.open_notification(
                notification.panel,
                notification.task.as_deref(),
                window,
                cx,
            )
        });
    }

    pub fn status_popup(&self) -> Option<Level> {
        self.status_popup
    }

    /// Opens the popup listing `level`'s messages (marking them seen), or closes it if open.
    fn toggle_status_popup(&mut self, level: Level, cx: &mut Context<Self>) {
        if self.status_popup == Some(level) {
            self.status_popup = None;
        } else {
            self.status_popup = Some(level);
            self.messages
                .update(cx, |messages, cx| messages.mark_seen(level, cx));
        }
        cx.notify();
    }

    fn dismiss_message(&mut self, id: usize, cx: &mut Context<Self>) {
        self.messages
            .update(cx, |messages, cx| messages.dismiss(id, cx));
        // Nothing left to list.
        if let Some(level) = self.status_popup
            && self.messages.read(cx).count(level) == 0
        {
            self.status_popup = None;
        }
        cx.notify();
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub fn sidebar_compact(&self) -> bool {
        self.sidebar_compact
    }

    fn toggle_compact(&mut self, cx: &mut Context<Self>) {
        self.sidebar_compact = !self.sidebar_compact;
        self.sidebar_menu = None;
        cx.notify();
    }

    /// Runs an item of workspace `ix`'s sidebar "⋮" menu, closing it.
    fn run_sidebar_action(
        &mut self,
        ix: usize,
        action: SidebarAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_menu = None;
        match action {
            SidebarAction::Open(kind, dir) => self.open_new_panel(ix, kind, dir, window, cx),
            SidebarAction::NewWorktree(root) => {
                self.activate(ix, window, cx);
                self.new_worktree(Some(root), window, cx);
            }
            SidebarAction::RemoveRepo(root) => self.remove_repo(ix, root, window, cx),
            SidebarAction::RemoveWorktree(worktree) => {
                self.remove_worktree(ix, worktree, window, cx)
            }
            SidebarAction::Pull(dir) => {
                let counts = self.entries[ix].workspace.read(cx).diff_counts().clone();
                counts.update(cx, |counts, cx| counts.pull(&dir, cx));
            }
            SidebarAction::OpenTracked(id) => self.open_tracked_view(ix, &id, window, cx),
            SidebarAction::OpenTrackedPr(pr) => self.open_tracked(ix, &pr, window, cx),
            SidebarAction::UpdateTracked(key) => {
                let updates = self.entries[ix].workspace.read(cx).stack_updates().clone();
                updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx));
            }
            SidebarAction::Untrack(r) => {
                let workspace = self.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.untrack(r, window, cx));
            }
            SidebarAction::AskTracked(id) => {
                self.activate(ix, window, cx);
                let workspace = self.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.start_ask(&id, window, cx));
            }
            SidebarAction::TaskFromTracked(id) => {
                self.activate(ix, window, cx);
                let workspace = self.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.task_from_tracked(&id, window, cx));
            }
            SidebarAction::CanvasTracked(id) => self.show_tracked_on_canvas(ix, &id, window, cx),
        }
        cx.notify();
    }

    fn toggle_expanded(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(entry) = self.entries.get_mut(ix) {
            entry.expanded = !entry.expanded;
            // Worktrees agents added since show up on expanding.
            if entry.expanded {
                entry
                    .workspace
                    .update(cx, |workspace, cx| workspace.refresh_worktrees(cx));
            }
            cx.notify();
        }
    }

    /// Switches to workspace `ix` and focuses its panel `id` (clicked in the sidebar).
    fn focus_panel(&mut self, ix: usize, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(ix, window, cx);
        if let Some(entry) = self.entries.get(ix) {
            entry
                .workspace
                .update(cx, |workspace, cx| workspace.focus_panel_id(id, window, cx));
        }
    }

    /// Switches to workspace `ix` and opens a `kind` panel in its worktree at `dir`, next to
    /// the workspace's focused panel (a sidebar "Open:" icon).
    fn open_new_panel(
        &mut self,
        ix: usize,
        kind: PanelType,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(ix, window, cx);
        self.entries[ix].workspace.update(cx, |workspace, cx| {
            workspace.open_new_panel(kind, dir, window, cx)
        });
    }

    fn save_focus(&mut self, window: &Window, cx: &gpui::App) {
        if let Some(entry) = self.entries.get_mut(self.active) {
            entry.focus = window.focused(cx);
        }
    }

    /// Shows the sidebar's name box for a new workspace, focused.
    fn start_new_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refused_in_config_mode(cx) {
            return;
        }
        self.sidebar_open = true;
        let input = cx.new(|cx| TextInput::new(false, "Workspace name", cx));
        input.focus_handle(cx).focus(window);
        self.new_workspace_name = Some(input);
        cx.notify();
    }

    /// Closes the name box, giving focus back to the shown workspace.
    fn cancel_new_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_workspace_name = None;
        self.restore_focus(window, cx);
        cx.notify();
    }

    /// Adds an empty workspace named as typed in the name box and switches to it.
    fn create_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = &self.new_workspace_name else {
            return;
        };
        let name = input.read(cx).text().trim().to_string();
        if name.is_empty() {
            return;
        }
        self.new_workspace_name = None;
        self.save_focus(window, cx);
        let messages = self.messages.clone();
        let workspace = cx.new(|cx| Workspace::named(name, messages, window, cx));
        self.push_workspace(workspace, true, cx);
        self.active = self.entries.len() - 1;
        self.update_closable(cx);
        cx.notify();
    }

    /// Adds a workspace of the folder `root`, named after it, and switches to it.
    pub fn open_workspace(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        // Before the new workspace focuses its first panel.
        self.save_focus(window, cx);
        let new_workspace = self.new_workspace;
        let messages = self.messages.clone();
        let workspace = cx.new(|cx| new_workspace(root, messages, window, cx));
        self.push_workspace(workspace, true, cx);
        self.active = self.entries.len() - 1;
        self.update_closable(cx);
        cx.notify();
    }

    /// Switches to a workspace with the folder `root`, or opens one of it if there's none.
    pub fn open_or_activate(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let existing = self.entries.iter().position(|entry| {
            let repos = entry.workspace.read(cx).repos();
            repos.iter().any(|repo| repo.root() == root)
        });
        match existing {
            Some(ix) => self.activate(ix, window, cx),
            None => self.open_workspace(root, window, cx),
        }
    }

    fn push_workspace(
        &mut self,
        workspace: Entity<Workspace>,
        expanded: bool,
        cx: &mut Context<Self>,
    ) {
        let can_save_config = !self.config_mode;
        let notifications = self.notifications.clone();
        workspace.update(cx, |workspace, cx| {
            workspace.set_can_save_config(can_save_config, cx);
            workspace.set_notifications(notifications, cx);
        });
        // Its panels and layout are saved too.
        cx.observe(&workspace, |this, _, cx| this.schedule_save(cx))
            .detach();
        self.entries.push(Entry {
            workspace,
            focus: None,
            expanded,
        });
    }

    /// Tells each workspace whether its "Close workspace" menu item applies.
    fn update_closable(&self, cx: &mut Context<Self>) {
        let closable = self.entries.len() > 1;
        for entry in &self.entries {
            entry
                .workspace
                .update(cx, |workspace, cx| workspace.set_closable(closable, cx));
        }
    }

    fn activate(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if ix >= self.entries.len() || ix == self.active {
            return;
        }
        self.save_focus(window, cx);
        self.active = ix;
        self.restore_focus(window, cx);
        self.entries[ix]
            .workspace
            .update(cx, |workspace, cx| workspace.refresh_worktrees(cx));
        cx.notify();
    }

    fn restore_focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = &self.entries[self.active];
        match &entry.focus {
            Some(focus) => window.focus(focus),
            None => entry.workspace.read(cx).focus(window),
        }
    }

    /// Asks for confirmation (system alert), then closes the shown workspace and its panels;
    /// the last one stays.
    fn confirm_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.entries.len() < 2 {
            return;
        }
        let workspace = self.active_workspace().clone();
        let name = workspace.read(cx).name().to_string();
        let detail = match workspace.read(cx).config() {
            Some(config) if workspace.read(cx).saves_itself() => format!(
                "Its terminals and anything running in them (like agents) will be stopped. The \
                 rest stays saved with its config; open {} again to get it back.",
                home_relative(&config.path)
            ),
            _ => "Its terminals and anything running in them (like agents) will be stopped, and \
                  its code review comments will be lost."
                .to_string(),
        };
        let title = format!("Close workspace \u{201c}{name}\u{201d}?");
        workspace::confirm(
            &title,
            &detail,
            "Close",
            window,
            cx,
            move |this, window, cx| this.close(&workspace, window, cx),
        );
    }

    /// Closes `workspace` and its panels; the last one stays.
    fn close(
        &mut self,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ix) = self.entries.iter().position(|e| &e.workspace == workspace) else {
            return;
        };
        if self.entries.len() < 2 {
            return;
        }
        let was_active = ix == self.active;
        // A config workspace saves its last changes before it goes (and with it, its lock).
        if let Some(save) = workspace.update(cx, |workspace, cx| workspace.save(cx)) {
            save.detach();
        }
        // Dropping the workspace drops its panels, which shuts down their shells.
        self.entries.remove(ix);
        if ix < self.active {
            self.active -= 1;
        }
        self.active = self.active.min(self.entries.len() - 1);
        self.update_closable(cx);
        if was_active {
            self.restore_focus(window, cx);
        }
        cx.notify();
    }

    /// Whether the window shows only a config's workspace, so it can't show others; says so.
    fn refused_in_config_mode(&self, cx: &mut Context<Self>) -> bool {
        if self.config_mode {
            let text = "This window shows only its config's workspace; run plex without a \
                        config for more workspaces";
            self.report(Level::Info, text, cx);
        }
        self.config_mode
    }

    /// Asks for a config file (system picker), then opens it (`open_config`).
    fn pick_config(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refused_in_config_mode(cx) {
            return;
        }
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Open config".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            // Cancelled, or the picker failed.
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| this.open_config(path, window, cx));
        })
        .detach();
    }

    /// Adds the workspace of the config at `path` and switches to it; the session links to it.
    /// Switches to it instead if it's open already.
    pub fn open_config(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.refused_in_config_mode(cx) {
            return;
        }
        let loaded = cx.background_spawn(async move { config::load(&path) });
        cx.spawn_in(window, async move |this, cx| {
            let (config, mut notes) = match loaded.await {
                Ok(loaded) => loaded,
                Err(err) => {
                    let _ = this.update(cx, |this, cx| this.report(Level::Error, err, cx));
                    return;
                }
            };
            // Checked before locking: this process holding the lock would refuse it too.
            let open = this.update(cx, |this, cx| {
                this.entries.iter().position(|entry| {
                    let workspace = entry.workspace.read(cx);
                    workspace
                        .config()
                        .is_some_and(|source| source.workspace_dir == config.workspace_dir)
                })
            });
            match open {
                Ok(Some(ix)) => {
                    let _ = this.update_in(cx, |this, window, cx| this.activate(ix, window, cx));
                    return;
                }
                Ok(None) => {}
                Err(_) => return,
            }
            let opened = cx
                .background_spawn(async move {
                    let opened = launch::open_loaded(config, &mut notes);
                    (opened, notes)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                let (opened, notes) = opened;
                for note in notes {
                    this.report(Level::Warning, note, cx);
                }
                match opened {
                    Ok(opened) => this.add_config_workspace(opened, window, cx),
                    Err(err) => this.report(Level::Error, err, cx),
                }
            });
        })
        .detach();
    }

    fn add_config_workspace(
        &mut self,
        opened: ConfigWorkspace,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.save_focus(window, cx);
        // Opened again: it isn't one left for the next launch anymore.
        let path = opened.config.path.clone();
        self.unopened
            .retain(|link| link.config.as_ref() != Some(&path));
        let messages = self.messages.clone();
        let workspace = cx.new(|cx| Workspace::from_config(opened, messages, window, cx));
        self.push_workspace(workspace, true, cx);
        self.active = self.entries.len() - 1;
        self.update_closable(cx);
        cx.notify();
    }

    /// Asks where to save the shown workspace as a config (system save dialog), then does
    /// (`save_as_config`).
    fn pick_config_path(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.refused_in_config_mode(cx) {
            return;
        }
        let workspace = self.active_workspace().clone();
        let (dir, name) = {
            let workspace = workspace.read(cx);
            if workspace.config().is_some() {
                return;
            }
            let dir = match workspace.repos().first() {
                Some(repo) => repo.root().to_path_buf(),
                None => crate::paths::home_dir().unwrap_or_else(crate::paths::working_dir),
            };
            (
                dir,
                format!("{}.plex.json", workspace.name().replace('/', "-")),
            )
        };
        let path = cx.prompt_for_new_path(&dir, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            // Cancelled, or the dialog failed.
            let Ok(Ok(Some(path))) = path.await else {
                return;
            };
            let _ = this.update_in(cx, |this, window, cx| {
                this.save_as_config(&workspace, path, window, cx)
            });
        })
        .detach();
    }

    /// Writes a config at `path` for `workspace` (its repos, and its shown panels as the
    /// starting ones), and makes it that config's workspace: saved in the config's data folder,
    /// with only a link in the session.
    pub fn save_as_config(
        &mut self,
        workspace: &Entity<Workspace>,
        path: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (name, repos, panels) = {
            let workspace = workspace.read(cx);
            if workspace.config().is_some() {
                return;
            }
            let state = workspace.snapshot(cx);
            // The shown tab's.
            let shown = state
                .tabs
                .get(state.active_tab)
                .and_then(|tab| tab.layout.as_ref())
                .map(|l| l.panel_ids())
                .unwrap_or_default();
            let panels: Vec<_> = shown
                .iter()
                .filter_map(|id| state.panels.iter().find(|panel| panel.id == *id))
                .map(|panel| panel.kind.clone())
                .collect();
            (state.name, state.repos, panels)
        };
        let workspace = workspace.downgrade();
        let saved = cx.background_spawn(async move {
            let mut notes = Vec::new();
            let opened = config::write_new(&path, &name, &repos, &panels)
                .and_then(|()| launch::open_config_workspace(&path, &mut notes));
            (opened, notes)
        });
        cx.spawn_in(window, async move |this, cx| {
            let (opened, notes) = saved.await;
            let _ = this.update(cx, |this, cx| {
                for note in notes {
                    this.report(Level::Warning, note, cx);
                }
                let opened = match opened {
                    Ok(opened) => opened,
                    Err(err) => return this.report(Level::Error, err, cx),
                };
                let text = format!("Saved as {}", opened.config.path.display());
                let _ = workspace.update(cx, |workspace, cx| workspace.link_config(opened, cx));
                this.report(Level::Info, text, cx);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn palette(&self) -> Option<&Entity<CommandPalette>> {
        self.palette.as_ref()
    }

    fn toggle_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        self.status_popup = None;
        self.palette_return = window.focused(cx);
        let items = self.palette_items(cx);
        let palette = cx.new(|cx| {
            CommandPalette::new(items, "Search panels, workspaces, actions…", window, cx)
        });
        cx.subscribe_in(
            &palette,
            window,
            |this, _, event: &PaletteEvent, window, cx| {
                this.close_palette(window, cx);
                if let PaletteEvent::Run(command) = event {
                    this.run_command(command.clone(), window, cx);
                }
            },
        )
        .detach();
        self.palette = Some(palette);
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.take().is_none() {
            return;
        }
        match self.palette_return.take() {
            Some(focus) => window.focus(&focus),
            None => self.active_workspace().read(cx).focus(window),
        }
        cx.notify();
    }

    /// Runs what was picked in the palette, after focus went back to where it was.
    fn run_command(&mut self, command: Command, window: &mut Window, cx: &mut Context<Self>) {
        match command {
            // Reaches the focused panel's workspace and this view, like the shortcut would.
            Command::Action(action) => window.dispatch_action(action, cx),
            Command::FocusPanel { workspace, panel } => {
                self.focus_panel(workspace, panel, window, cx)
            }
            Command::TerminalIn(dir) => self
                .active_workspace()
                .clone()
                .update(cx, |ws, cx| ws.new_terminal_in(dir, window, cx)),
            Command::RemoveWorktree(dir) => self.active_workspace().clone().update(cx, |ws, cx| {
                let worktree = ws.worktrees().find(|(_, w)| w.path == dir);
                if let Some(worktree) = worktree.map(|(_, w)| w.clone()) {
                    ws.start_removal(worktree, cx);
                }
            }),
            Command::OpenTask(id) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.show_task(&id, None, window, cx);
            }),
            Command::OpenTaskInTab(id) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.open_task_in_tab(&id, window, cx);
            }),
            Command::RunChain(id) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.run_chain(&id, window, cx);
            }),
            Command::OpenChain(id) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.open_chain(&id, window, cx);
            }),
            Command::OpenTrackedPr(pr) => self.open_tracked(self.active, &pr, window, cx),
            Command::OpenTracked(id) => self.open_tracked_view(self.active, &id, window, cx),
            Command::TrackPrs => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.open_pr_picker(window, cx);
            }),
            Command::AddToCanvas(id) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.canvas_add_task(&id, None, cx);
            }),
            Command::AddTrackedToCanvas(id) => {
                self.show_tracked_on_canvas(self.active, &id, window, cx)
            }
            Command::Task(id, action) => self.active_workspace().clone().update(cx, |ws, cx| {
                ws.do_task_action(&id, action, window, cx);
            }),
        }
    }

    /// Shows the sidebar's "New worktree" box for the shown workspace's repo at `repo` (else
    /// its focused panel's), opening the sidebar and the workspace's list for it.
    fn new_worktree(&mut self, repo: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = true;
        self.entries[self.active].expanded = true;
        self.active_workspace().clone().update(cx, |ws, cx| {
            if let Some(repo) = repo.or_else(|| ws.default_repo()) {
                ws.start_new_worktree(repo, window, cx)
            }
        });
        cx.notify();
    }

    /// Switches to workspace `ix` and asks to confirm taking its repo at `root` out of it.
    fn remove_repo(
        &mut self,
        ix: usize,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(ix, window, cx);
        self.entries[ix]
            .workspace
            .update(cx, |ws, cx| ws.confirm_remove_repo(root, window, cx));
    }

    /// Switches to workspace `ix` and asks for folders to add to it.
    fn add_repo(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate(ix, window, cx);
        self.entries[ix]
            .workspace
            .update(cx, |ws, cx| ws.pick_repos(window, cx));
    }

    /// Switches to workspace `ix` and asks to confirm removing its `worktree`.
    fn remove_worktree(
        &mut self,
        ix: usize,
        worktree: git::Worktree,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(ix, window, cx);
        self.entries[ix]
            .workspace
            .update(cx, |ws, cx| ws.start_removal(worktree, cx));
    }

    /// Everything the palette lists, in the order shown before anything is typed: panels
    /// (the shown workspace's first), workspaces, the shown workspace's worktrees, actions.
    fn palette_items(&self, cx: &App) -> Vec<Item> {
        let mut items = Vec::new();
        let order = std::iter::once(self.active)
            .chain((0..self.entries.len()).filter(|&ix| ix != self.active));
        for ix in order {
            let ws = self.entries[ix].workspace.read(cx);
            let name = ws.name().to_string();
            for id in ws.sidebar_order() {
                let Some(panel) = ws.panel(id) else {
                    continue;
                };
                let tab = ws.tab_of(id);
                // Its worktree, else its repo when there are several.
                let place = ws.worktree_label(&panel.dir).or_else(|| {
                    let repo = ws.repo_of(&panel.dir).filter(|_| ws.repos().len() > 1)?;
                    Some(folder_name(repo.root()))
                });
                let mut detail = match place {
                    Some(place) => format!("{name} · {place}"),
                    None => name.clone(),
                };
                match tab {
                    None => detail.push_str(" · hidden"),
                    Some(tab) if tab != ws.active_tab() => {
                        detail.push_str(&format!(" · {}", ws.tabs()[tab].name));
                    }
                    Some(_) => {}
                }
                items.push(Item {
                    label: panel.title.to_string(),
                    kind: ws.panel_kind(panel),
                    detail,
                    // ⌘<n> only reaches the shown workspace's panels in the shown tab.
                    shortcut: match ws.panel_number(id) {
                        Some(n) if ix == self.active => number_hint("⌘", n),
                        _ => String::new(),
                    },
                    keywords: if panel.kind == PanelType::Claude {
                        "agent terminal panel go switch focus"
                    } else {
                        "panel go switch focus"
                    },
                    actions: Vec::new(),
                    command: Command::FocusPanel {
                        workspace: ix,
                        panel: id,
                    },
                });
            }
        }
        for (ix, entry) in self.entries.iter().enumerate() {
            let ws = entry.workspace.read(cx);
            let paths: Vec<_> = ws
                .repos()
                .iter()
                .map(|repo| home_relative(repo.root()))
                .collect();
            items.push(Item {
                label: ws.name().to_string(),
                kind: "Workspace",
                detail: paths.join(", "),
                shortcut: number_hint("⌃", ix + 1),
                keywords: "project folder go switch",
                actions: Vec::new(),
                command: Command::Action(Box::new(ActivateWorkspace(ix + 1))),
            });
        }
        let active = self.active_workspace().read(cx);
        // Archived tasks are only in the Tasks panel's Archived list.
        for task in active.tasks().iter().filter(|task| !task.archived) {
            items.push(Item {
                label: format!("{} · {}", task.id, task.title),
                kind: "Task",
                detail: active.name().to_string(),
                shortcut: String::new(),
                keywords: "ticket issue work",
                actions: Vec::new(),
                command: Command::OpenTask(task.id.clone()),
            });
            items.push(Item {
                label: format!("Open in tab: {} · {}", task.id, task.title),
                kind: "Task",
                detail: "Its panels in a tab of their own".to_string(),
                shortcut: String::new(),
                keywords: "task tab move panels",
                actions: Vec::new(),
                command: Command::OpenTaskInTab(task.id.clone()),
            });
            let needed = (active.tasks().iter()).any(|other| other.depends_on.contains(&task.id));
            if !task.depends_on.is_empty() || needed {
                items.push(Item {
                    label: format!("Chain: {} · {}", task.id, task.title),
                    kind: "Task",
                    detail: "Its dependencies and dependents as one waterfall".to_string(),
                    shortcut: String::new(),
                    keywords: "task dependencies dependents chain stacked prs waterfall",
                    actions: Vec::new(),
                    command: Command::OpenChain(task.id.clone()),
                });
            }
            if active.task_state(&task.id) == Some(TaskState::Blocked) && !task.chained {
                items.push(Item {
                    label: format!("Run chain: {} · {}", task.id, task.title),
                    kind: "Task",
                    detail: "What it depends on first, then itself".to_string(),
                    shortcut: String::new(),
                    keywords: "task dependencies chain run auto",
                    actions: Vec::new(),
                    command: Command::RunChain(task.id.clone()),
                });
            }
        }
        for row in active.tracked_prs() {
            let Some(top) = row.top() else {
                continue;
            };
            let numbers: Vec<String> = row.prs.iter().map(|pr| format!("#{}", pr.number)).collect();
            items.push(Item {
                label: match row.is_stack() {
                    true => format!("Stack {}", numbers.join(", ")),
                    false => format!("PR #{}", top.number),
                },
                kind: "PR overview",
                detail: format!("{} · {}", folder_name(&top.local), top.branch),
                shortcut: String::new(),
                keywords: "pull request github tracked stack overview walkthrough",
                actions: Vec::new(),
                command: Command::OpenTracked(row.id()),
            });
            items.push(Item {
                label: match row.is_stack() {
                    true => format!("Stack {} on canvas", numbers.join(", ")),
                    false => format!("PR #{} on canvas", top.number),
                },
                kind: "Canvas",
                detail: format!("{} · {}", folder_name(&top.local), top.branch),
                shortcut: String::new(),
                keywords: "pull request github tracked stack canvas node show",
                actions: Vec::new(),
                command: Command::AddTrackedToCanvas(row.id()),
            });
            for pr in &row.prs {
                let mut detail = format!("{} · {}", folder_name(&pr.local), pr.branch);
                if row.is_stack() {
                    detail.push_str(&format!(" · stack of {}", row.prs.len()));
                }
                items.push(Item {
                    label: format!("PR #{}", pr.number),
                    kind: "Tracked PR",
                    detail,
                    shortcut: String::new(),
                    keywords: "pull request github tracked stack open panel",
                    actions: Vec::new(),
                    command: Command::OpenTrackedPr(pr.clone()),
                });
            }
        }
        if !active.repos().is_empty() {
            items.push(Item {
                label: "Track PRs from GitHub…".to_string(),
                kind: "Action",
                detail: "Add open PRs (a whole stack too) to the sidebar's PRs section".to_string(),
                shortcut: String::new(),
                keywords: "pull request github tracked stack add pick",
                actions: Vec::new(),
                command: Command::TrackPrs,
            });
        }
        for (repo, worktree) in active.worktrees() {
            let place = home_relative(&worktree.path);
            items.push(Item {
                label: repo_branch(repo.root(), &worktree.short_name()),
                kind: "Worktree",
                // An agent's task first: it says more than the folder, and is searchable.
                detail: match &worktree.subagent {
                    Some(task) => format!("{} · {place}", task.description),
                    None => format!("Open a terminal in {place}"),
                },
                shortcut: String::new(),
                keywords: "branch new terminal",
                actions: Vec::new(),
                command: Command::TerminalIn(repo.worktree_dir(worktree)),
            });
        }

        let action = |label: &str, shortcut: &str, keywords, action: Box<dyn gpui::Action>| Item {
            label: label.to_string(),
            kind: "Action",
            detail: String::new(),
            shortcut: shortcut.to_string(),
            keywords,
            actions: Vec::new(),
            command: Command::Action(action),
        };
        const NEW: &str = "create add open start";
        items.extend([
            action("New terminal", "⌘T", NEW, Box::new(workspace::NewTerminal)),
            action(
                "New Claude Code",
                "⇧⌘C",
                "create add open start agent terminal",
                Box::new(workspace::NewClaude),
            ),
            action("New diff", "⇧⌘G", NEW, Box::new(workspace::NewDiff)),
            action(
                "New code review",
                "⇧⌘R",
                NEW,
                Box::new(workspace::NewReview),
            ),
            action(
                "Open file…",
                "⌘O",
                "find search preview go to",
                Box::new(workspace::FindFile),
            ),
        ]);
        // Only with a git repo, where the sidebar can add one.
        if active.worktrees().next().is_some() {
            items.push(action(
                "Pull request",
                "",
                "github pr create open branch worktree description",
                Box::new(workspace::NewPullRequest),
            ));
            items.push(action(
                "New worktree",
                "",
                "create add branch",
                Box::new(workspace::NewWorktree),
            ));
        }
        items.push(action(
            "New task…",
            "",
            "create add ticket issue lead plan",
            Box::new(workspace::NewTask),
        ));
        items.push(action(
            "Import from Jira…",
            "",
            "task ticket issue new atlassian",
            Box::new(workspace::ImportFromJira),
        ));
        items.push(action(
            "Continue from PR…",
            "",
            "task pull request github review comments checks",
            Box::new(workspace::ContinueFromPr),
        ));
        items.push(action(
            "Add repo to workspace…",
            "",
            "folder project group",
            Box::new(workspace::AddRepo),
        ));
        for (repo, worktree) in active.worktrees() {
            if repo.removable(worktree) {
                items.push(Item {
                    label: format!(
                        "Remove worktree {}",
                        repo_branch(repo.root(), &worktree.short_name())
                    ),
                    kind: "Action",
                    detail: match &worktree.subagent {
                        Some(task) => {
                            format!("{} · {}", task.description, home_relative(&worktree.path))
                        }
                        None => home_relative(&worktree.path),
                    },
                    shortcut: String::new(),
                    keywords: "delete branch",
                    actions: Vec::new(),
                    command: Command::RemoveWorktree(worktree.path.clone()),
                });
            }
        }
        items.push(action(
            "New tab",
            "⌥⌘T",
            "add panels",
            Box::new(workspace::NewTab),
        ));
        if active.tabs().len() > 1 {
            items.push(action(
                "Next tab",
                "⇧⌘]",
                "switch tab right",
                Box::new(workspace::NextTab),
            ));
            items.push(action(
                "Previous tab",
                "⇧⌘[",
                "switch tab left",
                Box::new(workspace::PreviousTab),
            ));
        }
        if !self.config_mode {
            items.push(action("New workspace", "⇧⌘N", NEW, Box::new(NewWorkspace)));
            items.push(action(
                "Open config…",
                "",
                "workspace file plex.json load",
                Box::new(OpenConfig),
            ));
        }
        if active.config().is_some() {
            items.push(action(
                "Reload config",
                "",
                "workspace file plex.json refresh repos",
                Box::new(workspace::ReloadConfig),
            ));
        } else if !self.config_mode {
            items.push(action(
                "Save workspace as config…",
                "",
                "file plex.json export share",
                Box::new(workspace::SaveAsConfig),
            ));
        }
        if active.active_panel().is_some() {
            items.push(action(
                "Close panel",
                "⌘W",
                "remove delete kill",
                Box::new(workspace::ClosePanel),
            ));
            items.push(action(
                "Hide panel",
                "⇧⌘H",
                "minimize keep background",
                Box::new(workspace::HidePanel),
            ));
        }
        if self.entries.len() > 1 {
            items.push(action(
                "Close workspace",
                "⇧⌘W",
                "remove delete",
                Box::new(CloseWorkspace),
            ));
        }
        // Same presets as the layout menu in the title bar, which needs 2+ panels too.
        let count = active.shown_count();
        for (ix, (name, _)) in column_presets(count).into_iter().enumerate() {
            items.push(Item {
                label: name.to_string(),
                kind: "Layout",
                detail: format!("Arrange the {count} panels as columns"),
                shortcut: String::new(),
                keywords: "panel columns arrange width split",
                actions: Vec::new(),
                command: Command::Action(Box::new(workspace::ApplyLayout(ix))),
            });
        }
        if count >= MAIN_STACK_MIN_PANELS {
            items.push(Item {
                label: "Main + stack".to_string(),
                kind: "Layout",
                detail: "First panel on the left, the others stacked on the right".to_string(),
                shortcut: String::new(),
                keywords: "panel rows arrange main stack split",
                actions: Vec::new(),
                command: Command::Action(Box::new(workspace::MainStackLayout)),
            });
        }
        let sidebar = if self.sidebar_open {
            "Collapse sidebar"
        } else {
            "Expand sidebar"
        };
        items.extend([
            action(
                sidebar,
                "⌘B",
                "toggle show hide rail",
                Box::new(ToggleSidebar),
            ),
            action(
                "Zoom in",
                "⌘=",
                "bigger larger font size scale",
                Box::new(ZoomIn),
            ),
            action(
                "Zoom out",
                "⌘-",
                "smaller font size scale",
                Box::new(ZoomOut),
            ),
            action(
                "Reset zoom",
                "⌘0",
                "actual default font size scale",
                Box::new(ResetZoom),
            ),
            action(
                "Tasks",
                "",
                "task list proposed todo active paused finished accept",
                Box::new(workspace::OpenTasks),
            ),
            action(
                "Notes",
                "",
                "open prompts templates snippets saved",
                Box::new(workspace::OpenNotes),
            ),
            action(
                "Settings",
                "⌘,",
                "preferences colors theme appearance",
                Box::new(workspace::OpenSettings),
            ),
        ]);
        items
    }

    /// The palette near the top of the window, centered, over a backdrop that closes it.
    fn render_palette(
        &self,
        palette: &Entity<CommandPalette>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let width = window.rem_size() * crate::palette::WIDTH;
        let left = ((window.viewport_size().width - width) / 2.).max(px(0.));
        click_menu_backdrop(
            Some(
                div()
                    .absolute()
                    .top(rems(4.))
                    .left(left)
                    .child(palette.clone()),
            ),
            window,
            cx.listener(|this, _, window, cx| this.close_palette(window, cx)),
        )
    }

    /// The shown workspace's confirm for removing a worktree, near the top of the window,
    /// centered, over a backdrop that cancels it.
    fn render_removal_popup(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let workspace = self.active_workspace().clone();
        let popup = workspace.update(cx, |ws, cx| ws.render_removal_popup(cx))?;
        let width = window.rem_size() * 22.5;
        let left = ((window.viewport_size().width - width) / 2.).max(px(0.));
        Some(
            click_menu_backdrop(
                Some(div().absolute().top(rems(4.)).left(left).child(popup)),
                window,
                move |_, _, cx| workspace.update(cx, |ws, cx| ws.cancel_removal(cx)),
            )
            .into_any_element(),
        )
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Built before `tabs`, which borrows `cx` until it's consumed.
        let toggle = sidebar_toggle(false, cx);
        let tabs = self.entries.iter().enumerate().map(|(ix, entry)| {
            let number = ix + 1;
            let active = ix == self.active;
            let name = entry.workspace.read(cx).name().to_string();
            let tooltip = if number <= 9 {
                format!("{name} (⌃{number})")
            } else {
                name
            };
            div()
                .id(("workspace-tab", ix))
                .debug_selector(move || format!("workspace-tab-{ix}"))
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(rems(1.75))
                .rounded_md()
                .text_sm()
                .cursor_pointer()
                .when(active, |this| {
                    this.bg(rgb(theme.sidebar_active))
                        .text_color(rgb(theme.text_bright))
                })
                .when(!active, |this| {
                    this.text_color(rgb(theme.text_muted))
                        .hover(|style| style.bg(rgb(theme.border)))
                })
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                .child(number.to_string())
        });

        div()
            .flex()
            .flex_col()
            .flex_none()
            .items_center()
            .gap_1()
            .w(RAIL_WIDTH)
            .h_full()
            .pb_1()
            .child(toggle)
            .children(tabs)
            .when(!self.config_mode, |this| {
                this.child(new_workspace_button(cx))
                    .child(open_config_button(cx))
            })
    }

    /// Expanded rail: each workspace by name with its panels below, resizable.
    fn render_sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(TITLE_HEIGHT)
            .pr_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(sidebar_toggle(true, cx))
            .child(
                div()
                    .flex_1()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("WORKSPACES"),
            )
            .child(compact_toggle_button(self.sidebar_compact, cx))
            .when(!self.config_mode, |this| {
                this.child(open_config_button(cx))
                    .child(new_workspace_button(cx))
            });

        let mut items = Vec::new();
        for ix in 0..self.entries.len() {
            let mut rows = vec![self.render_sidebar_workspace(ix, cx)];
            if self.entries[ix].expanded {
                rows.extend(self.render_sidebar_panels(ix, cx));
            }
            // One block per workspace, so its panels read as part of it.
            items.push(
                div()
                    .debug_selector(move || format!("workspace-group-{ix}"))
                    .mb_1()
                    .rounded_md()
                    .when(ix == self.active, |this| this.bg(rgb(theme.sidebar_active)))
                    .children(rows)
                    .into_any_element(),
            );
        }
        items.extend(self.render_new_workspace_input(cx));

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(self.sidebar_width)
            .h_full()
            .child(header)
            .child(
                div()
                    .id("sidebar-items")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_1()
                    .text_sm()
                    .children(items),
            )
    }

    /// The sidebar's name box for a new workspace, while it's open.
    fn render_new_workspace_input(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let input = self.new_workspace_name.clone()?;
        Some(
            div()
                .id("new-workspace-input")
                .debug_selector(|| "new-workspace-input".into())
                .flex()
                .items_center()
                .h(rems(1.5))
                .mx_1()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.button))
                .child(div().flex_1().min_w_0().child(input))
                // The box's enter goes on to here (a single-line box doesn't use it).
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" => this.create_workspace(window, cx),
                        "escape" => this.cancel_new_workspace(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }

    /// A workspace's row: chevron to show/hide its panels, then its name; switches to it.
    fn render_sidebar_workspace(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let entry = &self.entries[ix];
        let active = ix == self.active;
        let number = ix + 1;
        let (chevron, chevron_tip) = if entry.expanded {
            (Icon::ChevronDown, "Hide panels")
        } else {
            (Icon::ChevronRight, "Show panels")
        };
        let text_color = if active {
            theme.text_bright
        } else {
            theme.text
        };
        let hint = if number <= 9 {
            format!("⌃{number}")
        } else {
            String::new()
        };
        let ws = entry.workspace.read(cx);
        let paths: Vec<_> = ws
            .repos()
            .iter()
            .map(|repo| repo.root().display().to_string())
            .collect();
        let tooltip = if paths.is_empty() {
            "No repos yet".to_string()
        } else {
            paths.join("\n")
        };

        div()
            .flex()
            .items_center()
            .gap_1()
            .pl_1()
            .rounded_sm()
            .child(
                icon_button(("workspace-expand", ix), chevron, text_color, &theme)
                    .debug_selector(move || format!("workspace-expand-{ix}"))
                    .tooltip(Tooltip::text(chevron_tip))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_expanded(ix, cx))),
            )
            .child(
                div()
                    .id(("workspace-tab", ix))
                    .debug_selector(move || format!("workspace-tab-{ix}"))
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .justify_between()
                    .gap_2()
                    .py_1()
                    .pr_2()
                    .cursor_pointer()
                    .text_color(rgb(text_color))
                    .on_click(cx.listener(move |this, _, window, cx| this.activate(ix, window, cx)))
                    // Truncated in a narrow sidebar; the full paths are on hover.
                    .child(
                        div()
                            .id(("workspace-name", ix))
                            .min_w_0()
                            .truncate()
                            .tooltip(Tooltip::text(tooltip))
                            .child(ws.name().to_string()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(hint),
                    ),
            )
            // The active one already sits on its group's grey block.
            .when(!active, |this| {
                this.hover(|style| style.bg(rgb(theme.border)))
            })
            .into_any_element()
    }

    /// Workspace `ix`'s panels in layout order (as numbered by ⌘<n>): first the workspace group
    /// (its agent, panels outside every repo, then the Tasks section over each task), then the
    /// Repos section: per repo (headed by its name) and in it per worktree, each worktree with
    /// an "Open:" row.
    fn render_sidebar_panels(&self, ix: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let workspace = self.entries[ix].workspace.clone();
        let ws = workspace.read(cx);
        let active_panel = ws.active_panel();
        let groups = ws.sidebar_groups();
        let has_agent = ws.claude_dir().is_some();
        let agent = ws.workspace_agent();
        // The Tasks panel is the Tasks heading's, not listed on its own.
        let tasks_panel = ws
            .panels()
            .iter()
            .find(|panel| panel.kind == PanelType::Tasks)
            .map(|panel| panel.id);
        let tasks_active =
            ix == self.active && tasks_panel.is_some_and(|id| active_panel == Some(id));
        let repo_count = groups.repos.len();
        let home = ws.root().to_path_buf();
        let compact = self.sidebar_compact;
        // (number in the shown tab's layout order, id, title, icon, status); hidden panels and
        // other tabs' have no number, as ⌘<n> counts only the shown tab.
        let member = |id: usize| {
            let panel = ws.panel(id)?;
            Some((
                ws.panel_number(id).map(|n| n - 1),
                id,
                panel.title.clone(),
                ws.panel_icon(panel),
                ws.agent_status(id),
            ))
        };
        // Each agent panel's subagents, listed under its row.
        let subagents: HashMap<usize, Vec<(String, agent_hook::SubagentReport)>> = ws
            .panels()
            .iter()
            .map(|panel| (panel.id, ws.subagents(panel.id).to_vec()))
            .filter(|(_, subagents)| !subagents.is_empty())
            .collect();
        let agent_row = agent.and_then(member);
        let loose: Vec<_> = groups
            .loose
            .iter()
            .filter(|id| Some(**id) != agent && Some(**id) != tasks_panel)
            .filter_map(|id| member(*id))
            .collect();
        let ws_proposed = ws
            .tasks()
            .iter()
            .filter(|task| task.stage == crate::task::Stage::Proposed && !task.archived)
            .count();
        // The worktrees of the task hovered in the sidebar, highlighted with it.
        let hovered_worktrees: Vec<PathBuf> = self
            .hovered_task
            .as_ref()
            .filter(|(hovered, _)| *hovered == ix)
            .and_then(|(_, id)| ws.tasks().iter().find(|task| task.id == *id))
            .map(|task| task.agents.iter().map(|a| a.worktree.clone()).collect())
            .unwrap_or_default();
        let worktree = |group: WorktreeGroup| {
            let members: Vec<_> = group.panels.iter().filter_map(|id| member(*id)).collect();
            // What works in it: a task's agent (its status, or paused), else the
            // Claude Code subagent that made it, while it runs (or just finished).
            let status = group.worktree.as_ref().and_then(|worktree| {
                match ws.task_agent_status(&worktree.path) {
                    Some((_, true)) => Some(WorktreeStatus::Paused),
                    Some((status, false)) => status.map(WorktreeStatus::Agent),
                    None => ws
                        .subagent_status(&worktree.path)
                        .map(WorktreeStatus::Agent),
                }
            });
            let color = group
                .worktree
                .as_ref()
                .filter(|_| !group.own)
                .map(|worktree| ws.color_of_worktree(&worktree.path, cx));
            let highlighted = group
                .worktree
                .as_ref()
                .is_some_and(|worktree| hovered_worktrees.contains(&worktree.path));
            // Its branch's PR, once looked up.
            let pr = group.worktree.as_ref().and_then(|worktree| {
                match ws.pr_statuses().read(cx).get(&worktree.path) {
                    PrStatus::Pr(pr) => Some(pr),
                    _ => None,
                }
            });
            let counts = (group.worktree.as_ref()).and_then(|worktree| {
                let counts = ws.diff_counts().read(cx);
                let vs_task = counts.vs_task(&worktree.path).map(str::to_string);
                Some((counts.get(&worktree.path)?, vs_task))
            });
            let parts: Vec<_> = group
                .worktree
                .as_ref()
                .and_then(|worktree| {
                    let statuses = ws.pr_statuses().read(cx);
                    // Stacked on a dependency's PRs: the whole chain.
                    let chain = ws.pr_chain_of(&worktree.path);
                    if !chain.is_empty() {
                        let parts = (chain.iter()).map(|pr| {
                            (
                                pr_status::chain_part(pr),
                                pr_status::chain_status(statuses, pr),
                            )
                        });
                        return Some(parts.collect());
                    }
                    // Else a stack found on GitHub its branch's PR is in (any worktree's).
                    let Some(stack) = ws.stack_of(&worktree.path) else {
                        return statuses.stack(&worktree.path).map(pr_status::found_parts);
                    };
                    let parts = (stack.built().parts.into_iter()).map(|part| {
                        let status = statuses.get_branch(&worktree.path, &part.branch);
                        (part, status)
                    });
                    Some(parts.collect())
                })
                .unwrap_or_default();
            SidebarWorktree {
                group,
                members,
                status,
                color,
                highlighted,
                pr,
                counts,
                parts,
                stack_updates: ws.stack_updates().clone(),
                diff_counts: ws.diff_counts().clone(),
            }
        };
        // ((id, tooltip, label, state, active, has dependencies), panels, collapse key, collapsed, worktrees); the
        // task's own panel is its heading's, highlighted while active, not listed on its own
        // (like the Tasks panel).
        let tasks: Vec<_> = groups
            .tasks
            .into_iter()
            .filter_map(|group| {
                let task = ws.tasks().iter().find(|task| task.id == group.id)?;
                Some((group, task))
            })
            .map(|(group, task)| {
                let TaskGroup {
                    id,
                    panels,
                    worktrees,
                    key,
                    collapsed,
                } = group;
                let label = format!("{id} · {}", task.title);
                let state = ws.task_state(&id).unwrap_or(TaskState::Planning);
                let mut tooltip = format!("{label}\n{}", state.label());
                let deps = task.depends_on.join(", ");
                if !deps.is_empty() {
                    tooltip.push_str(&format!("\nDepends on: {deps}"));
                }
                tooltip.push_str(&format!("\n\n{}", task.summary));
                // In a chain: it depends on tasks, or tasks depend on it.
                let linked = !task.depends_on.is_empty()
                    || (ws.tasks().iter()).any(|other| other.depends_on.contains(&id));
                let own = |id: usize| ws.panel(id).is_some_and(|p| p.kind == PanelType::Task);
                let active = ix == self.active
                    && panels
                        .iter()
                        .any(|id| own(*id) && active_panel == Some(*id));
                let members: Vec<_> = panels
                    .iter()
                    .filter(|id| !own(**id))
                    .filter_map(|id| member(*id))
                    .collect();
                let worktrees: Vec<_> = worktrees
                    .into_iter()
                    .map(|(root, group)| (root, worktree(group)))
                    .collect();
                (
                    (id, tooltip, label, state, active, linked),
                    members,
                    key,
                    collapsed,
                    worktrees,
                )
            })
            .collect();
        let repos: Vec<_> = groups
            .repos
            .into_iter()
            .map(|repo| {
                // The repo's own checkout: its heading shows its branch against origin.
                let head = (repo.worktrees.iter())
                    .find(|group| group.own)
                    .and_then(|group| Some(group.worktree.as_ref()?.path.clone()));
                let worktrees: Vec<_> = repo.worktrees.into_iter().map(&worktree).collect();
                (
                    repo.root,
                    repo.in_git,
                    repo.key,
                    repo.collapsed,
                    head,
                    worktrees,
                )
            })
            .collect();

        let mut rows = Vec::new();
        let workspace_group = repo_count > 0;
        if workspace_group {
            // The workspace agent, always listed: its panel, else a row starting it again.
            match agent_row {
                Some(row) => {
                    let subs = subagents.get(&row.1).cloned().unwrap_or_default();
                    rows.extend(self.render_sidebar_panel_rows(
                        ix,
                        row,
                        0,
                        None,
                        active_panel,
                        subs,
                        cx,
                    ));
                }
                None if has_agent => rows.push(self.render_sidebar_workspace_agent(ix, cx)),
                None => {}
            }
            // Other workspace-level panels, above the repos.
            let selector = format!("sidebar-panels-{ix}-loose");
            rows.extend(self.render_sidebar_members(
                ix,
                loose,
                0,
                None,
                active_panel,
                &subagents,
                selector,
                cx,
            ));
            // The Tasks section, a level like the repos, over each task with its panels (its
            // own, its lead), then a row to make one.
            rows.push(self.render_sidebar_tasks(ix, ws_proposed, tasks_active, cx));
            for (task, members, collapse_key, collapsed, worktrees) in tasks {
                let id = task.0.clone();
                let heading = self.render_sidebar_task(ix, task, collapse_key, collapsed, cx);
                // One block per task, apart from the next; a collapsed task shows only its
                // heading.
                let block = div()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("sidebar-task-block-{ix}-{id}")
                    })
                    .mt_1()
                    .child(heading);
                if collapsed {
                    rows.push(block.into_any_element());
                    continue;
                }
                let mut body = Vec::new();
                let selector = format!("sidebar-panels-{ix}-task-{id}");
                body.extend(self.render_sidebar_members(
                    ix,
                    members,
                    2,
                    None,
                    active_panel,
                    &subagents,
                    selector,
                    cx,
                ));
                // Its agents' worktrees, as under their repos, a level deeper.
                let key = format!("{ix}-task-{id}");
                for (root, worktree) in worktrees {
                    body.extend(self.render_sidebar_worktree(
                        ix,
                        &key,
                        worktree,
                        2,
                        Some((&root, &id)),
                        active_panel,
                        &subagents,
                        cx,
                    ));
                }
                // A line down from the task's icon along what's in it, so its worktrees read
                // as its own and not the next task's.
                let rule = div()
                    .debug_selector(move || format!("sidebar-task-rule-{ix}-{id}"))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // Centered under the icon, as a worktree's panel stripe.
                    .left(rems(tree_indent(1).0 + TREE_ICON_SLOT / 2. - 0.0625))
                    .w(px(2.))
                    .bg(rgb(theme.sidebar_group));
                let body = div().relative().child(rule).children(body);
                rows.push(block.child(body).into_any_element());
            }
            rows.push(self.render_sidebar_new_task(ix, cx));
            // The PRs section: the PRs and stacks tracked, between the tasks and the repos.
            rows.extend(self.render_sidebar_prs(ix, cx));
        } else {
            let selector = format!("sidebar-panels-{ix}-loose");
            rows.extend(self.render_sidebar_members(
                ix,
                loose,
                0,
                None,
                active_panel,
                &subagents,
                selector,
                cx,
            ));
            // Without repos, panels can still be opened (in the home folder); also in the
            // compact view, as there's no heading to hold a menu.
            let selector = format!("sidebar-open-{ix}-loose");
            let buttons = PanelType::OPENABLE
                .map(|kind| (kind, home.clone()))
                .to_vec();
            rows.push(self.render_sidebar_open_row(ix, buttons, selector, 0, cx));
        }
        // The Repos section, apart from what's above it.
        rows.push(
            div()
                .debug_selector(move || format!("sidebar-sections-divider-{ix}"))
                .mt_3()
                .mx_1()
                .h(px(1.))
                .bg(rgb(theme.border))
                .into_any_element(),
        );
        rows.push(self.render_sidebar_repos(ix, cx));
        for (r, (root, in_git, collapse_key, collapsed, head, worktrees)) in
            repos.into_iter().enumerate()
        {
            // Selectors of the first repo's rows name only the workspace (`sidebar-open-1`); the
            // others' add the repo's index (`sidebar-open-1r1`).
            let key = if r == 0 {
                ix.to_string()
            } else {
                format!("{ix}r{r}")
            };
            let spaced = r > 0;
            // Outside git the folder has no worktree heading: its menu opens panels.
            let plain_dir = worktrees
                .iter()
                .find(|worktree| worktree.group.worktree.is_none())
                .map(|worktree| worktree.group.dir.clone());
            rows.push(self.render_sidebar_repo(
                ix,
                r,
                root.clone(),
                in_git,
                spaced,
                plain_dir,
                head,
                (collapse_key, collapsed),
                cx,
            ));
            // A collapsed repo shows only its heading.
            if collapsed {
                continue;
            }
            for worktree in worktrees {
                rows.extend(self.render_sidebar_worktree(
                    ix,
                    &key,
                    worktree,
                    1,
                    None,
                    active_panel,
                    &subagents,
                    cx,
                ));
            }
            // Only in a git repo; the box replaces the row while it's open (in the compact
            // view, it's in the repo's menu).
            if in_git {
                let input = workspace.update(cx, |ws, cx| ws.render_new_worktree_input(&root, cx));
                if compact && input.is_none() {
                    continue;
                }
                rows.push(input.unwrap_or_else(|| {
                    let selector = format!("sidebar-new-worktree-{key}");
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .flex()
                        .items_center()
                        .gap_1()
                        .mt_1()
                        .py_0p5()
                        .pl(tree_indent(1))
                        .pr_2()
                        .rounded_sm()
                        .text_xs()
                        .cursor_pointer()
                        .text_color(rgb(theme.text_muted))
                        .hover(|style| style.bg(rgb(theme.sidebar_hover)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate(ix, window, cx);
                            this.new_worktree(Some(root.clone()), window, cx);
                        }))
                        .child(icon(Icon::Plus).text_color(rgb(theme.text_muted)))
                        .child("New worktree…")
                        .into_any_element()
                }));
            }
        }
        rows
    }

    /// Rows of workspace `ix`'s `worktree` group: its heading at tree `depth` (named
    /// `<repo> · <branch>` under a task, given as `(repo, task id)`), then unless collapsed its
    /// panels and "Open:" row. `key` tells its selectors apart from other groups'.
    #[allow(clippy::too_many_arguments)]
    fn render_sidebar_worktree(
        &self,
        ix: usize,
        key: &str,
        worktree: SidebarWorktree,
        depth: usize,
        under_task: Option<(&Path, &str)>,
        active_panel: Option<usize>,
        subagents: &HashMap<usize, Vec<(String, agent_hook::SubagentReport)>>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let compact = self.sidebar_compact;
        let SidebarWorktree {
            group,
            members,
            status: worktree_status,
            color,
            highlighted,
            pr,
            counts,
            parts,
            stack_updates,
            diff_counts,
        } = worktree;
        // Only the parts with a PR are in the stack's button; the branch's own PR is left out
        // when it's one of them.
        let parts: Vec<_> = (parts.into_iter())
            .filter(|(part, status)| pr_status::part_number(part, status).is_some())
            .collect();
        let pr = pr.filter(|pr| {
            !(parts.iter())
                .any(|(part, status)| pr_status::part_number(part, status) == Some(pr.number))
        });
        let WorktreeGroup {
            worktree,
            own,
            removable,
            dir,
            key: collapse_key,
            collapsed,
            ..
        } = group;
        // Under the worktree's heading, or right under the repo outside git.
        let level = if worktree.is_some() { depth + 1 } else { depth };
        let mut rows = Vec::new();
        let open_selector = match &worktree {
            Some(worktree) if !own => format!("sidebar-open-{key}-{}", worktree.name()),
            _ => format!("sidebar-open-{key}"),
        };
        if let Some(worktree) = &worktree {
            let selector = format!("sidebar-worktree-{key}-{}", worktree.name());
            let highlight_selector = format!("{selector}-highlighted");
            let branch = format!("sidebar-worktree-icon-{key}-{}", worktree.name());
            let task = worktree.subagent.as_ref().map(|task| {
                let selector = format!("sidebar-worktree-subagent-{key}-{}", worktree.name());
                // One cropped line under the name; the heading's tooltip has the whole
                // task.
                div()
                    .debug_selector(move || selector)
                    .pl(rems(tree_indent(depth).0 + TREE_ICON_SLOT + 0.25))
                    .pr_2()
                    .text_xs()
                    .italic()
                    .text_color(rgb(theme.text_muted))
                    .truncate()
                    .child(task.description.clone())
            });
            let heading = div()
                .flex()
                .items_center()
                .gap_1()
                .pt_1()
                .pl(tree_indent(depth))
                .pr_2()
                .text_xs()
                .text_color(rgb(theme.text_muted))
                // In its worktree's color (muted for the repo's own), above the stripe
                // its panels hang from.
                .child(
                    tree_icon_slot().child(
                        icon(Icon::GitBranch)
                            .debug_selector(move || branch.clone())
                            .size(TREE_ICON_SIZE)
                            .text_color(rgb(color.unwrap_or(theme.text_muted))),
                    ),
                )
                // A task's worktree names its repo, but not the task its branch is named
                // after (the full name is in the tooltip); under a repo, its heading does.
                .child(div().flex_1().min_w_0().truncate().child(match under_task {
                    Some((root, id)) => repo_branch(root, task_branch(&worktree.short_name(), id)),
                    None => worktree.short_name(),
                }))
                .children(counts.and_then(|(counts, vs_task)| {
                    let selector = format!("sidebar-worktree-diff-{key}-{}", worktree.name());
                    Some(
                        diff_counts::label(&counts, &theme)?
                            .id(SharedString::from(selector.clone()))
                            .debug_selector(move || selector.clone())
                            .tooltip(Tooltip::text(diff_counts::tooltip(
                                &counts,
                                vs_task.as_deref(),
                            ))),
                    )
                }))
                // Behind origin's: in the "⋮" menu when compact; the repo's own checkout's is
                // on the repo heading.
                .children(
                    (!compact && !own)
                        .then(|| {
                            let selector =
                                format!("sidebar-worktree-behind-origin-{key}-{}", worktree.name());
                            diff_counts::render_behind(
                                &diff_counts,
                                &worktree.path,
                                &selector,
                                &theme,
                                cx,
                            )
                        })
                        .flatten(),
                )
                .children(pr.map(|pr| {
                    let selector = format!("sidebar-worktree-pr-{key}-{}", worktree.name());
                    let dir = dir.clone();
                    pr_status::badge(SharedString::from(selector.clone()), &pr, &theme)
                        .debug_selector(move || selector.clone())
                        .tooltip(Tooltip::text(pr_status::tooltip(&pr)))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_new_panel(ix, PanelType::PullRequest, dir.clone(), window, cx)
                        }))
                }))
                .when(!parts.is_empty(), |this| {
                    let selector = format!("sidebar-worktree-stack-{key}-{}", worktree.name());
                    let dir = dir.clone();
                    this.child(
                        pr_status::stack_button(selector.clone(), parts.len(), &theme)
                            .hoverable_tooltip(pr_status::stack_popover(
                                format!("{selector}-part"),
                                parts,
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_new_panel(
                                    ix,
                                    PanelType::PullRequest,
                                    dir.clone(),
                                    window,
                                    cx,
                                )
                            })),
                    )
                })
                // Its stack is behind its base: merging it up the stack, after a confirm.
                .children(stack_updates::render_behind_icon(
                    &stack_updates,
                    &worktree.path,
                    format!("sidebar-worktree-behind-{key}-{}", worktree.name()),
                    &theme,
                    cx,
                ))
                .children(worktree_status.map(|status| {
                    let selector = format!("sidebar-worktree-status-{key}-{}", worktree.name());
                    match status {
                        WorktreeStatus::Agent(status) => {
                            agent_status_dot(SharedString::from(selector.clone()), status, &theme)
                                .debug_selector(move || selector.clone())
                                .into_any_element()
                        }
                        // As on the paused task's row.
                        WorktreeStatus::Paused => icon(Icon::Pause)
                            .debug_selector(move || format!("{selector}-paused"))
                            .size(TREE_ICON_SIZE)
                            .text_color(rgb(TaskState::Paused.color(&theme)))
                            .into_any_element(),
                    }
                }))
                .when(compact, |this| {
                    let selector = format!("sidebar-worktree-menu-{key}-{}", worktree.name());
                    let mut items = open_items(&dir);
                    let counts = diff_counts.read(cx);
                    if let Some((_, behind)) =
                        (counts.behind(&worktree.path)).filter(|_| !counts.pulling(&worktree.path))
                    {
                        items.push((
                            format!("Pull (↓{behind} from origin)"),
                            "",
                            SidebarAction::Pull(worktree.path.clone()),
                        ));
                    }
                    if removable {
                        items.push((
                            "Remove worktree".to_string(),
                            "",
                            SidebarAction::RemoveWorktree(worktree.clone()),
                        ));
                    }
                    this.child(self.render_sidebar_menu_button(
                        ix,
                        selector,
                        "Worktree actions: open a panel in it, pull it, remove it",
                        items,
                        cx,
                    ))
                })
                .children((removable && !compact).then(|| {
                    let selector = format!("sidebar-remove-worktree-{key}-{}", worktree.name());
                    let worktree = worktree.clone();
                    icon_button(
                        SharedString::from(selector.clone()),
                        Icon::Trash,
                        theme.text_muted,
                        &theme,
                    )
                    .debug_selector(move || selector.clone())
                    .tooltip(Tooltip::text("Remove worktree"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_worktree(ix, worktree.clone(), window, cx)
                    }))
                }))
                .child(self.render_collapse_button(
                    ix,
                    format!("sidebar-collapse-worktree-{key}-{}", worktree.name()),
                    collapse_key,
                    collapsed,
                    cx,
                ));
            rows.push(
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .when(!own, |this| this.mt_1())
                    .rounded_sm()
                    .when(highlighted, |this| {
                        this.bg(rgb(theme.sidebar_hover))
                            .debug_selector(move || highlight_selector.clone())
                    })
                    .tooltip(Tooltip::text(worktree.tooltip()))
                    .child(heading)
                    .children(task)
                    .into_any_element(),
            );
            // A collapsed worktree shows only its heading.
            if collapsed {
                return rows;
            }
        }
        let selector = open_selector.replacen("sidebar-open-", "sidebar-panels-", 1);
        rows.extend(self.render_sidebar_members(
            ix,
            members,
            level,
            color,
            active_panel,
            subagents,
            selector,
            cx,
        ));
        // In the compact view, opening is in the heading's menu.
        if !compact {
            let buttons = PanelType::OPENABLE.map(|kind| (kind, dir.clone())).to_vec();
            rows.push(self.render_sidebar_open_row(ix, buttons, open_selector, level, cx));
        }
        rows
    }

    /// Chevron collapsing (or expanding) workspace `ix`'s sidebar heading `key`, selected as
    /// `selector`.
    fn render_collapse_button(
        &self,
        ix: usize,
        selector: String,
        key: String,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let (which, tooltip) = if collapsed {
            (Icon::ChevronRight, "Expand")
        } else {
            (Icon::ChevronDown, "Collapse")
        };
        icon_button(
            SharedString::from(selector.clone()),
            which,
            theme.text_muted,
            &theme,
        )
        .debug_selector(move || selector.clone())
        .flex_none()
        .tooltip(Tooltip::text(tooltip))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            let workspace = this.entries[ix].workspace.clone();
            workspace.update(cx, |ws, cx| ws.toggle_collapsed(&key, cx));
        }))
    }

    /// Workspace `ix`'s panels `members` at tree `level`, with their worktree's `color`: a row
    /// each (with its agent's `subagents`), or in the compact view one row of icons selected as
    /// `selector` (none without panels).
    #[allow(clippy::too_many_arguments)]
    fn render_sidebar_members(
        &self,
        ix: usize,
        members: Vec<PanelRow>,
        level: usize,
        color: Option<u32>,
        active_panel: Option<usize>,
        subagents: &HashMap<usize, Vec<(String, agent_hook::SubagentReport)>>,
        selector: String,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        if self.sidebar_compact {
            if members.is_empty() {
                return Vec::new();
            }
            return vec![self.render_sidebar_panel_icons(
                ix,
                members,
                level,
                color,
                active_panel,
                selector,
                cx,
            )];
        }
        members
            .into_iter()
            .flat_map(|row| {
                let subs = subagents.get(&row.1).cloned().unwrap_or_default();
                self.render_sidebar_panel_rows(ix, row, level, color, active_panel, subs, cx)
            })
            .collect()
    }

    /// Workspace `ix`'s panels `members` as one row of icons at tree `level` (compact view):
    /// each like its `render_sidebar_panel` row, with its title and ⌘<n> on hover.
    #[allow(clippy::too_many_arguments)]
    fn render_sidebar_panel_icons(
        &self,
        ix: usize,
        members: Vec<PanelRow>,
        level: usize,
        color: Option<u32>,
        active_panel: Option<usize>,
        selector: String,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let workspace_active = ix == self.active;
        let icons: Vec<_> =
            members
                .into_iter()
                .map(|(n, id, title, which, status)| {
                    let active = workspace_active && active_panel == Some(id);
                    let icon_color = match (active_panel == Some(id), workspace_active) {
                        (false, _) => theme.text_muted,
                        (true, true) => theme.text_bright,
                        (true, false) => theme.text,
                    };
                    let (_, mut tooltip) = self.panel_tooltip(ix, id, n, &title, cx);
                    if let Some(number) = n.map(|n| n + 1).filter(|n| workspace_active && *n <= 9) {
                        tooltip = format!("{tooltip} (⌘{number})");
                    }
                    div()
                        .id(SharedString::from(format!("sidebar-panel-{ix}-{id}")))
                        .debug_selector(move || format!("sidebar-panel-{ix}-{id}"))
                        .relative()
                        .flex()
                        .flex_none()
                        .items_center()
                        .justify_center()
                        .p_0p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(active, |this| this.bg(rgb(theme.border)))
                        // Dimmed, so hidden panels and other tabs' read as off screen.
                        .when(n.is_none(), |this| this.opacity(0.6))
                        .hover(|style| style.bg(rgb(theme.sidebar_hover)))
                        .tooltip(Tooltip::text(tooltip))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.focus_panel(ix, id, window, cx)
                        }))
                        .child(
                            icon(which)
                                .debug_selector(move || format!("sidebar-panel-icon-{ix}-{id}"))
                                .text_color(rgb(icon_color)),
                        )
                        // What its agent is doing, on the icon's corner.
                        .children(status.map(|status| {
                            let dot = format!("sidebar-agent-status-{ix}-{id}");
                            agent_status_dot(SharedString::from(dot.clone()), status, &theme)
                                .debug_selector(move || dot.clone())
                                .absolute()
                                .top_0()
                                .right_0()
                                .size(rems(0.375))
                        }))
                })
                .collect();
        div()
            .debug_selector(move || selector.clone())
            .relative()
            .flex()
            // Wraps onto more lines in a narrow sidebar instead of overflowing.
            .flex_wrap()
            .items_center()
            .gap_0p5()
            .py_0p5()
            .pl(tree_indent(level))
            .pr_2()
            // Its worktree's stripe, as on panel rows.
            .children(color.map(|color| {
                let parent = tree_indent(level.saturating_sub(1));
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(rems(parent.0 + TREE_ICON_SLOT / 2. - 0.0625))
                    .w(px(2.))
                    .bg(rgb(color))
            }))
            .children(icons)
            .into_any_element()
    }

    /// Whether workspace `ix`'s panel `id` (number `n` in the shown tab, `title`) is hidden, and
    /// its tooltip saying where it is when off screen.
    fn panel_tooltip(
        &self,
        ix: usize,
        id: usize,
        n: Option<usize>,
        title: &str,
        cx: &App,
    ) -> (bool, String) {
        let ws = self.entries[ix].workspace.read(cx);
        let hidden = ws.is_hidden(id);
        // Off screen: hidden, or in a tab not shown (`n` numbers only the shown tab's).
        let other_tab = ws
            .tab_of(id)
            .filter(|_| n.is_none())
            .map(|tab| ws.tabs()[tab].name.clone());
        let tooltip = match &other_tab {
            _ if hidden => format!("{title} (hidden; click to show)"),
            Some(tab) => format!("{title} (in {tab}; click to show)"),
            None => title.to_string(),
        };
        (hidden, tooltip)
    }

    /// A sidebar heading's "⋮" (compact view; selected as `selector`), opening below it the menu
    /// of `items` (label, shortcut, what it does in workspace `ix`).
    fn render_sidebar_menu_button(
        &self,
        ix: usize,
        selector: String,
        tooltip: &'static str,
        items: Vec<(String, &'static str, SidebarAction)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let open = self.sidebar_menu.as_deref() == Some(selector.as_str());
        let key = selector.clone();
        let button = icon_button(
            SharedString::from(selector.clone()),
            Icon::MoreVertical,
            theme.text_muted,
            &theme,
        )
        .debug_selector({
            let selector = selector.clone();
            move || selector.clone()
        })
        .when(open, |this| this.bg(rgb(theme.border)))
        .tooltip(Tooltip::text(tooltip))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.sidebar_menu = Some(key.clone());
            cx.notify();
        }));
        // Drawn here, under its button; the backdrop that closes it is drawn by `render`.
        let menu = open.then(|| {
            let rows: Vec<_> = items
                .into_iter()
                .map(|(label, shortcut, action)| {
                    let id = format!("{selector}-{}", action.id());
                    menu_item(id, label, shortcut, true, &theme).on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.run_sidebar_action(ix, action.clone(), window, cx)
                        },
                    ))
                })
                .collect();
            div().absolute().top(relative(1.)).right_0().child(
                deferred(
                    anchored().child(
                        menu_panel("sidebar-menu", div().children(rows), &theme)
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

    /// Panel row (see `render_sidebar_panel`) followed by a row per subagent of its agent in
    /// `subagents`, one level deeper.
    #[allow(clippy::too_many_arguments)]
    fn render_sidebar_panel_rows(
        &self,
        ix: usize,
        row: PanelRow,
        level: usize,
        color: Option<u32>,
        active_panel: Option<usize>,
        subagents: Vec<(String, agent_hook::SubagentReport)>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let panel = row.1;
        let mut rows = vec![self.render_sidebar_panel(ix, row, level, color, active_panel, cx)];
        for (id, report) in subagents {
            rows.push(self.render_sidebar_subagent(ix, panel, id, report, level + 1, cx));
        }
        rows
    }

    /// Subagent `id` of the agent in panel `panel` of workspace `ix`, at tree `level`: what it
    /// was asked to do and its status dot; clicking focuses the agent, where it shows.
    fn render_sidebar_subagent(
        &self,
        ix: usize,
        panel: usize,
        id: String,
        report: agent_hook::SubagentReport,
        level: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let kind = report.agent_type.as_deref().unwrap_or("Subagent");
        let label = report
            .description
            .clone()
            .unwrap_or_else(|| kind.to_string());
        let selector = format!("sidebar-subagent-{ix}-{id}");
        let dot = format!("sidebar-subagent-status-{ix}-{id}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .py_0p5()
            .pl(tree_indent(level))
            .pr_2()
            .rounded_sm()
            .text_xs()
            .italic()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .tooltip(Tooltip::text(format!(
                "{label}\n{kind} subagent agent-{id}: {}",
                report.status.label()
            )))
            .on_click(
                cx.listener(move |this, _, window, cx| this.focus_panel(ix, panel, window, cx)),
            )
            .child(
                tree_icon_slot().child(
                    icon(Icon::Bot)
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(theme.text_muted)),
                ),
            )
            .child(div().flex_1().min_w_0().truncate().child(label))
            .child(
                agent_status_dot(SharedString::from(dot.clone()), report.status, &theme)
                    .debug_selector(move || dot.clone())
                    .mr_1(),
            )
            .into_any_element()
    }

    /// Panel `id` (number `n` in the shown tab's layout order, `None` when not in it; its kind's
    /// icon `which`) of
    /// workspace `ix` in the sidebar at tree `level`, with its worktree's `color` and its
    /// agent's `status`; clicking focuses it, showing a hidden one again.
    fn render_sidebar_panel(
        &self,
        ix: usize,
        (n, id, title, which, status): PanelRow,
        level: usize,
        color: Option<u32>,
        active_panel: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let workspace_active = ix == self.active;
        // White text and icon in the shown workspace; elsewhere only a lighter icon marks the
        // panel that gets focus on switching there.
        let active = workspace_active && active_panel == Some(id);
        let icon_color = match (active_panel == Some(id), workspace_active) {
            (false, _) => theme.text_muted,
            (true, true) => theme.text_bright,
            (true, false) => theme.text,
        };
        let number = n.map(|n| n + 1);
        let (hidden, tooltip) = self.panel_tooltip(ix, id, n, &title, cx);
        div()
            .id(SharedString::from(format!("sidebar-panel-{ix}-{id}")))
            .debug_selector(move || format!("sidebar-panel-{ix}-{id}"))
            .relative()
            .flex()
            .items_center()
            .py_0p5()
            .pl(tree_indent(level))
            .pr_2()
            .rounded_sm()
            .text_xs()
            .cursor_pointer()
            .text_color(rgb(if active {
                theme.text_bright
            } else {
                theme.text_muted
            }))
            // Dimmed, so hidden panels and other tabs' read as off screen.
            .when(n.is_none(), |this| this.opacity(0.6))
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .on_click(cx.listener(move |this, _, window, cx| this.focus_panel(ix, id, window, cx)))
            // Its worktree's color, like the stripe on the panel's header: a tree line down
            // from the worktree's branch icon.
            .children(color.map(|color| {
                let parent = tree_indent(level.saturating_sub(1));
                div()
                    .debug_selector(move || format!("sidebar-panel-stripe-{ix}-{id}"))
                    .absolute()
                    .top_0()
                    .bottom_0()
                    // Centered under the icon: half the slot less half the 2px (1/16 rem) line.
                    .left(rems(parent.0 + TREE_ICON_SLOT / 2. - 0.0625))
                    .w(px(2.))
                    .bg(rgb(color))
            }))
            .child(
                tree_icon_slot().mr_1().child(
                    icon(which)
                        .debug_selector(move || format!("sidebar-panel-icon-{ix}-{id}"))
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(icon_color)),
                ),
            )
            // Truncated in a narrow sidebar, so the full title is on hover.
            .child(
                div()
                    .id(SharedString::from(format!("sidebar-panel-title-{ix}-{id}")))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(Tooltip::text(tooltip))
                    .child(title),
            )
            .when(hidden, |this| {
                this.child(
                    icon(Icon::Hide)
                        .debug_selector(move || format!("sidebar-panel-hidden-{ix}-{id}"))
                        .flex_none()
                        .mr_1()
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(theme.text_muted)),
                )
            })
            // What its agent is doing; seen from any workspace.
            .children(status.map(|status| {
                agent_status_dot(
                    SharedString::from(format!("sidebar-agent-status-{ix}-{id}")),
                    status,
                    &theme,
                )
                .debug_selector(move || format!("sidebar-agent-status-{ix}-{id}"))
                .mr_1()
            }))
            // ⌘<n> only reaches the shown workspace's panels.
            .when_some(
                number.filter(|n| workspace_active && *n <= 9),
                |this, number| {
                    this.child(
                        div()
                            .debug_selector(move || format!("sidebar-panel-hint-{ix}-{id}"))
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(format!("⌘{number}")),
                    )
                },
            )
            .into_any_element()
    }

    /// Heading of workspace `ix`'s task `id` (`label`, with `tooltip` on hover) and where it is
    /// (`state`: a dot as on the overview, a pause or check icon when paused or finished);
    /// clicking shows the task's panel, which it stands for: white while that panel is `active`.
    fn render_sidebar_task(
        &self,
        ix: usize,
        (id, tooltip, label, state, active, linked): (
            String,
            String,
            String,
            TaskState,
            bool,
            bool,
        ),
        collapse_key: String,
        collapsed: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (text, icon_color) = if active {
            (theme.text_bright, theme.text_bright)
        } else {
            (theme.text, theme.text_muted)
        };
        let selector = format!("sidebar-task-{ix}-{id}");
        let active_selector = format!("sidebar-task-active-{ix}-{id}");
        let state_selector = format!("sidebar-task-state-{ix}-{id}");
        let open_in_tab = format!("sidebar-task-open-in-tab-{ix}-{id}");
        let group = SharedString::from(format!("sidebar-task-group-{ix}-{id}"));
        let tab_id = id.clone();
        let hover_id = id.clone();
        let close_id = id.clone();
        let chain_selector = format!("sidebar-task-chain-{ix}-{id}");
        let chain_id = id.clone();
        // An active task stays listed: its panels can only be hidden.
        let task_active = !matches!(
            state,
            TaskState::Proposed
                | TaskState::Todo
                | TaskState::Blocked
                | TaskState::Finished
                | TaskState::Archived
        );
        let (close_icon, close_tooltip, close_selector) = if task_active {
            (Icon::Hide, "Hide the task's panels", "sidebar-task-hide")
        } else {
            (Icon::Close, "Close the task's panels", "sidebar-task-close")
        };
        let close_selector = format!("{close_selector}-{ix}-{id}");
        let collapse_selector = format!("sidebar-collapse-task-{ix}-{id}");
        let indicator = match state {
            TaskState::Paused | TaskState::Finished => {
                let which = if state == TaskState::Paused {
                    Icon::Pause
                } else {
                    Icon::Check
                };
                icon(which)
                    .size(TREE_ICON_SIZE)
                    .text_color(rgb(state.color(&theme)))
                    .into_any_element()
            }
            _ => div()
                .size(rems(0.5))
                .rounded_full()
                .bg(rgb(state.color(&theme)))
                .into_any_element(),
        };
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .py_0p5()
            .pl(tree_indent(1))
            .pr_2()
            .rounded_sm()
            .text_xs()
            // A heading over its panels and worktrees, which are muted.
            .font_weight(FontWeight::SEMIBOLD)
            .cursor_pointer()
            .text_color(rgb(text))
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .tooltip(Tooltip::text(tooltip))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                let task = (ix, hover_id.clone());
                if *hovered {
                    this.hovered_task = Some(task);
                } else if this.hovered_task.as_ref() == Some(&task) {
                    this.hovered_task = None;
                }
                cx.notify();
            }))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate(ix, window, cx);
                let workspace = this.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.open_task(&id, window, cx));
            }))
            .group(group.clone())
            .child(
                tree_icon_slot().child(
                    icon(Icon::Task)
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(icon_color)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    // Only while active, so tests can tell (bounds are never cleared).
                    .when(active, |this| {
                        this.debug_selector(move || active_selector.clone())
                    })
                    .child(label),
            )
            // In a chain (the row's tooltip lists its dependencies): opens the Chain panel.
            .when(linked, |this| {
                this.child(
                    div()
                        .id(SharedString::from(chain_selector.clone()))
                        .debug_selector(move || chain_selector.clone())
                        .flex_none()
                        .rounded_sm()
                        .hover(|style| style.bg(rgb(theme.border)))
                        .tooltip(Tooltip::text(
                            "Chain: its dependencies and dependents as one waterfall",
                        ))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.activate(ix, window, cx);
                            let workspace = this.entries[ix].workspace.clone();
                            workspace.update(cx, |ws, cx| ws.open_chain(&chain_id, window, cx));
                        }))
                        .child(
                            icon(Icon::Link)
                                .size(TREE_ICON_SIZE)
                                .text_color(rgb(theme.text_muted)),
                        ),
                )
            })
            // Shown while the row is hovered.
            .child(
                icon_button(
                    SharedString::from(open_in_tab.clone()),
                    Icon::Tab,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || open_in_tab.clone())
                .flex_none()
                .opacity(0.)
                .group_hover(group.clone(), |style| style.opacity(1.))
                .tooltip(Tooltip::text(
                    "Open in tab: move the task's panels into a tab of their own",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.activate(ix, window, cx);
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| ws.open_task_in_tab(&tab_id, window, cx));
                })),
            )
            // Where it is, replaced by close (or hide) while the row is hovered: both there,
            // swapping opacity, as toggling `display` on hover trips gpui.
            .child(
                div()
                    .flex_none()
                    .relative()
                    .child(
                        icon_button(
                            SharedString::from(close_selector.clone()),
                            close_icon,
                            theme.text_muted,
                            &theme,
                        )
                        .debug_selector(move || close_selector.clone())
                        .opacity(0.)
                        .group_hover(group.clone(), |style| style.opacity(1.))
                        .tooltip(Tooltip::text(close_tooltip))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                let workspace = this.entries[ix].workspace.clone();
                                workspace.update(cx, |ws, cx| {
                                    if task_active {
                                        ws.hide_task_panels(&close_id, window, cx)
                                    } else {
                                        ws.close_task_panels(&close_id, window, cx)
                                    }
                                });
                            },
                        )),
                    )
                    .child(
                        div()
                            .debug_selector(move || state_selector.clone())
                            .absolute()
                            .inset_0()
                            .flex()
                            .items_center()
                            .justify_center()
                            .group_hover(group, |style| style.opacity(0.))
                            .child(indicator),
                    ),
            )
            .child(self.render_collapse_button(ix, collapse_selector, collapse_key, collapsed, cx))
            .into_any_element()
    }

    /// Tasks section heading of workspace `ix`, with the number of `proposed` tasks to review
    /// and a button opening the Tasks panel; white while that panel is `active`.
    fn render_sidebar_tasks(
        &self,
        ix: usize,
        proposed: usize,
        active: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let icon_color = if active {
            theme.text_bright
        } else {
            theme.text_muted
        };
        let open = format!("sidebar-tasks-open-{ix}");
        section_heading("Tasks", active, &theme)
            .debug_selector(move || format!("sidebar-tasks-{ix}"))
            // Only while active, so tests can tell (bounds are never cleared).
            .when(active, |this| {
                this.debug_selector(move || format!("sidebar-tasks-active-{ix}"))
            })
            .when(proposed > 0, |this| {
                this.child(
                    div()
                        .id(("sidebar-tasks-proposed", ix))
                        .debug_selector(move || format!("sidebar-tasks-proposed-{ix}"))
                        .flex_none()
                        .cursor_pointer()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(rgb(theme.accent))
                        .hover(|style| style.underline())
                        .tooltip(Tooltip::text("Show proposed tasks"))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.activate(ix, window, cx);
                            let workspace = this.entries[ix].workspace.clone();
                            workspace.update(cx, |ws, cx| {
                                ws.open_tasks_filtered(Filter::Proposed, window, cx);
                            });
                        }))
                        .child(format!("{proposed} proposed")),
                )
            })
            .child(
                icon_button(
                    SharedString::from(open.clone()),
                    Icon::Board,
                    icon_color,
                    &theme,
                )
                .debug_selector(move || open.clone())
                .tooltip(Tooltip::text(
                    "View all tasks: where each is; review proposed ones, start those to do",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate(ix, window, cx);
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| {
                        ws.open_tasks(window, cx);
                    });
                })),
            )
            .into_any_element()
    }

    /// Repos section heading of workspace `ix`, with a button adding a repo.
    fn render_sidebar_repos(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        section_heading("Repos", false, &theme)
            .debug_selector(move || format!("sidebar-repos-{ix}"))
            .child(
                icon_button(
                    ("sidebar-add-repo", ix),
                    Icon::Plus,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("sidebar-add-repo-{ix}"))
                .tooltip(Tooltip::text("Add repo…: a folder to work in, git or not"))
                .on_click(cx.listener(move |this, _, window, cx| this.add_repo(ix, window, cx))),
            )
            .into_any_element()
    }

    /// Row starting workspace `ix`'s agent again, while it doesn't run.
    fn render_sidebar_workspace_agent(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        div()
            .id(("sidebar-workspace-agent", ix))
            .debug_selector(move || format!("sidebar-workspace-agent-{ix}"))
            .flex()
            .items_center()
            .py_0p5()
            .pl(tree_indent(0))
            .pr_2()
            .rounded_sm()
            .text_xs()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            // Dimmed like a hidden panel: not on screen.
            .opacity(0.6)
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .tooltip(Tooltip::text(
                "Claude across the workspace's repos, proposing tasks (click to start)",
            ))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate(ix, window, cx);
                let workspace = this.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.open_workspace_agent(window, cx));
            }))
            .child(
                tree_icon_slot().mr_1().child(
                    icon(Icon::Bot)
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(theme.text_muted)),
                ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(workspace::WORKSPACE_AGENT),
            )
            .into_any_element()
    }

    /// Row opening New task's form in workspace `ix`, with buttons opening it with its Jira
    /// search ("Import from Jira") or its pull request picker ("Continue from PR").
    fn render_sidebar_new_task(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        div()
            .id(("sidebar-new-task", ix))
            .debug_selector(move || format!("sidebar-new-task-{ix}"))
            .flex()
            .items_center()
            .gap_1()
            .mt_1()
            .py_0p5()
            .pl(tree_indent(1))
            .pr_2()
            .rounded_sm()
            .text_xs()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.activate(ix, window, cx);
                let workspace = this.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| {
                    ws.new_task(window, cx);
                });
            }))
            .child(
                tree_icon_slot().child(
                    icon(Icon::Plus)
                        .size(TREE_ICON_SIZE)
                        .text_color(rgb(theme.text_muted)),
                ),
            )
            // On the label, not the row, so the buttons' own tooltips show over them.
            .child(
                div()
                    .id(("sidebar-new-task-label", ix))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(Tooltip::text(
                        "A piece of work across the repos, with a lead Claude working out what \
                        it needs",
                    ))
                    .child("New task…"),
            )
            .child(
                icon_button(
                    ("sidebar-import-from-jira", ix),
                    Icon::Ticket,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("sidebar-import-from-jira-{ix}"))
                .tooltip(Tooltip::text(
                    "Import from Jira: a task from a ticket, its title and description filling \
                    the form",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.activate(ix, window, cx);
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| {
                        ws.new_task_from_jira(window, cx);
                    });
                })),
            )
            .child(
                icon_button(
                    ("sidebar-continue-from-pr", ix),
                    Icon::GitPullRequest,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("sidebar-continue-from-pr-{ix}"))
                .tooltip(Tooltip::text(
                    "Continue from PR: a task continuing open pull requests; pick them, say \
                    what's left, then Start or Run",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.activate(ix, window, cx);
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| {
                        ws.continue_from_pr(window, cx);
                    });
                })),
            )
            .into_any_element()
    }

    /// Heading of workspace `ix`'s repo `r` (at `root`): its name, how the branch of its own
    /// checkout `head` stands against origin's, and a button taking it out of the workspace (a
    /// "⋮" menu in the compact view, also opening panels in `plain_dir`, a folder outside git);
    /// `spaced` when a group is listed above it.
    #[allow(clippy::too_many_arguments)]
    fn render_sidebar_repo(
        &self,
        ix: usize,
        r: usize,
        root: PathBuf,
        in_git: bool,
        spaced: bool,
        plain_dir: Option<PathBuf>,
        head: Option<PathBuf>,
        (collapse_key, collapsed): (String, bool),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let remove = format!("sidebar-remove-repo-{ix}-{r}");
        let head = head.and_then(|head| {
            let counts = self.entries[ix].workspace.read(cx).diff_counts().clone();
            let selector = format!("sidebar-repo-head-{ix}-{r}");
            diff_counts::render_head(&counts, &head, &selector, &theme, cx)
        });
        let menu = self.sidebar_compact.then(|| {
            let mut items = plain_dir.as_deref().map(open_items).unwrap_or_default();
            if in_git {
                items.push((
                    "New worktree…".to_string(),
                    "",
                    SidebarAction::NewWorktree(root.clone()),
                ));
            }
            items.push((
                "Remove from workspace".to_string(),
                "",
                SidebarAction::RemoveRepo(root.clone()),
            ));
            self.render_sidebar_menu_button(
                ix,
                format!("sidebar-repo-menu-{ix}-{r}"),
                "Repo actions",
                items,
                cx,
            )
        });
        // A git repo looks like one; any other folder like a folder.
        let which = if in_git { Icon::GitRepo } else { Icon::Folder };
        div()
            .id(SharedString::from(format!("sidebar-repo-{ix}-{r}")))
            .debug_selector(move || format!("sidebar-repo-{ix}-{r}"))
            .flex()
            .items_center()
            .gap_1()
            .when(spaced, |this| this.mt_1())
            .pt_1()
            .pl(rems(0.5))
            .pr_2()
            .text_xs()
            // A heading over its worktrees, which are muted.
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(rgb(theme.text))
            .tooltip(Tooltip::text(root.display().to_string()))
            .child(
                icon(which)
                    .debug_selector(move || {
                        format!(
                            "sidebar-repo-icon-{ix}-{r}-{}",
                            if in_git { "git" } else { "folder" }
                        )
                    })
                    .text_color(rgb(theme.text_muted)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(folder_name(&root)),
            )
            .children(head)
            .children(menu)
            .when(!self.sidebar_compact, |this| {
                this.child(
                    icon_button(
                        SharedString::from(remove.clone()),
                        Icon::Close,
                        theme.text_muted,
                        &theme,
                    )
                    .debug_selector(move || remove.clone())
                    .tooltip(Tooltip::text("Remove from workspace (keeps the folder)"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.remove_repo(ix, root.clone(), window, cx)
                    })),
                )
            })
            .child(self.render_collapse_button(
                ix,
                format!("sidebar-collapse-repo-{ix}-{r}"),
                collapse_key,
                collapsed,
                cx,
            ))
            .into_any_element()
    }

    /// A group's "Open:" row for workspace `ix` at tree `level`: an icon per `(kind, folder)` of
    /// `buttons`, opening that panel there. Its icons are selected as `<selector>-<kind id>`.
    fn render_sidebar_open_row(
        &self,
        ix: usize,
        buttons: Vec<(PanelType, PathBuf)>,
        selector: String,
        level: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let buttons: Vec<_> = buttons
            .into_iter()
            .map(|(kind, dir)| {
                let id = format!("{selector}-{}", kind.id());
                icon_button(
                    SharedString::from(id.clone()),
                    kind.label().2,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || id.clone())
                .tooltip(Tooltip::text(kind.tooltip()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.open_new_panel(ix, kind, dir.clone(), window, cx)
                }))
            })
            .collect();
        div()
            .debug_selector(move || selector.clone())
            .flex()
            // Wraps the icons onto a second line in a narrow sidebar instead of overflowing.
            .flex_wrap()
            .items_center()
            .gap_0p5()
            .py_0p5()
            .pl(tree_indent(level))
            .pr_2()
            .text_xs()
            .text_color(rgb(theme.text_muted))
            .child(div().flex_none().mr_0p5().child("Open:"))
            .children(buttons)
            .into_any_element()
    }
}

impl Workspaces {
    /// Bottom bar; for now only an icon with a count per message level that has any.
    /// Canvas mode's burger at the top right, with the unseen notifications' dot, and its
    /// menu: what the title bar and sidebar offer that's needed there.
    fn render_canvas_burger(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let unseen = self.notifications.read(cx).any_unseen();
        let button = icon_button("canvas-burger", Icon::Menu, theme.text, &theme)
            .debug_selector(|| "canvas-burger".into())
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .tooltip(Tooltip::text("Menu"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.canvas_menu = !this.canvas_menu;
                cx.notify();
            }));
        let dot = unseen.then(|| {
            div()
                .debug_selector(|| "canvas-burger-dot".into())
                .absolute()
                .top(px(2.))
                .right(px(2.))
                .size(px(7.))
                .rounded_full()
                .bg(rgb(theme.notification_dot))
        });
        let menu = self.canvas_menu.then(|| {
            let item = |id: &'static str, label: &str, shortcut: &'static str| {
                menu_item(id, label.to_string(), shortcut, true, &theme)
            };
            let close = |this: &mut Self, cx: &mut Context<Self>| {
                this.canvas_menu = false;
                cx.notify();
            };
            let workspace = |this: &Self| this.active_workspace().clone();
            let rows = div()
                .child(
                    item("canvas-menu-leave", "Leave canvas mode", "⇧⌘K").on_click(cx.listener(
                        move |this, _, window, cx| {
                            close(this, cx);
                            workspace(this).update(cx, |ws, cx| ws.toggle_canvas_mode(window, cx));
                        },
                    )),
                )
                .child(
                    // No shortcut: `/` opens the canvas menu, whose Tasks ▸ All is this.
                    item("canvas-menu-add-task", "Add a task or PR to the canvas", "").on_click(
                        cx.listener(move |this, _, window, cx| {
                            close(this, cx);
                            window.dispatch_action(Box::new(crate::canvas_view::AddTask), cx);
                        }),
                    ),
                )
                .child(
                    item("canvas-menu-new-task", "New task", "").on_click(cx.listener(
                        move |this, _, window, cx| {
                            close(this, cx);
                            workspace(this).update(cx, |ws, cx| {
                                ws.new_task(window, cx);
                            });
                        },
                    )),
                )
                .child(
                    item(
                        "canvas-menu-notifications",
                        if unseen {
                            "Notifications (new)"
                        } else {
                            "Notifications"
                        },
                        "",
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        close(this, cx);
                        this.toggle_notifications(cx);
                    })),
                )
                .child(
                    item("canvas-menu-settings", "Settings", "⌘,").on_click(cx.listener(
                        move |this, _, window, cx| {
                            close(this, cx);
                            workspace(this).update(cx, |ws, cx| ws.open_settings(window, cx));
                        },
                    )),
                )
                .child(div().my_1().h(px(1.)).bg(rgb(theme.border)))
                .child(
                    div()
                        .px_2()
                        .py_1()
                        .text_xs()
                        .text_color(rgb(theme.text_muted))
                        .child("Switch workspace"),
                )
                .children(self.entries.iter().enumerate().map(|(ix, entry)| {
                    let name = entry.workspace.read(cx).name().to_string();
                    let label = if ix == self.active {
                        format!("{name} ✓")
                    } else {
                        name
                    };
                    menu_item(
                        format!("canvas-menu-workspace-{ix}"),
                        label,
                        "",
                        true,
                        &theme,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        close(this, cx);
                        this.activate(ix, window, cx);
                    }))
                }));
            click_menu_backdrop(
                Some(
                    menu_panel("canvas-burger-menu", rows, &theme)
                        .absolute()
                        .top(rems(2.75))
                        .right(rems(0.75)),
                ),
                window,
                cx.listener(|this, _, _, cx| {
                    this.canvas_menu = false;
                    cx.notify();
                }),
            )
        });
        div()
            .absolute()
            .top(rems(0.75))
            .right(rems(0.75))
            .child(div().relative().child(button).children(dot))
            .children(menu)
    }

    fn render_status_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let messages = self.messages.read(cx);
        let last_push = messages.last_push();
        let shown: Vec<_> = LEVELS
            .into_iter()
            .map(|level| (level, messages.count(level), messages.unseen(level)))
            .filter(|(_, count, _)| *count > 0)
            .collect();
        let buttons = shown.into_iter().map(|(level, count, unseen)| {
            let (which, color, name, noun) = level_style(level, &theme);
            let noun = if count == 1 { name } else { noun };
            div()
                .id(name)
                .debug_selector(move || format!("status-{name}"))
                .flex()
                .items_center()
                .gap_1()
                .px_1p5()
                .rounded_sm()
                .cursor_pointer()
                // Tinted until its messages are looked at, so a new one stands out.
                .when(unseen, |this| this.bg(rgba((color << 8) | 0x40)))
                .when(self.status_popup == Some(level), |this| {
                    this.bg(rgb(theme.border))
                })
                .hover(|style| style.bg(rgb(theme.border)))
                .tooltip(Tooltip::text(format!("{count} {noun}")))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_status_popup(level, cx)))
                .child(icon(which).text_color(rgb(color)))
                .child(count.to_string())
        });

        let bar = div()
            .debug_selector(|| "status-bar".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .h(STATUS_BAR_HEIGHT)
            .px_2()
            .border_t_1()
            .border_color(rgb(theme.border))
            .text_xs()
            .text_color(rgb(theme.text_muted))
            .child(self.usage.clone())
            .child(div().flex_1())
            .children(buttons);
        let Some((n, level)) = last_push else {
            return bar.into_any_element();
        };
        let (_, color, _, _) = level_style(level, &theme);
        // A new id per push restarts the animation; once done it stays at its transparent end.
        bar.with_animation(
            ("status-flash", n),
            Animation::new(FLASH_DURATION).with_easing(bounce(ease_in_out)),
            move |bar, delta| bar.bg(rgba((color << 8) | (delta * FLASH_ALPHA) as u32)),
        )
        .into_any_element()
    }

    /// The notifications, newest first, under the title bar's bell (top right).
    fn render_notifications(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let all: Vec<Notification> = self.notifications.read(cx).all().cloned().collect();
        let empty = all.is_empty();
        let now = std::time::SystemTime::now();
        let rows: Vec<_> = all
            .into_iter()
            .map(|notification| self.render_notification(notification, now, cx))
            .collect();

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("NOTIFICATIONS"),
            )
            .when(!empty, |this| {
                this.child(
                    div()
                        .id("notifications-clear")
                        .debug_selector(|| "notifications-clear".into())
                        .px_1()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme.text_muted))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.border)).text_color(rgb(theme.text)))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.notifications
                                .update(cx, |notifications, cx| notifications.clear(cx));
                        }))
                        .child("Clear"),
                )
            });
        let list = div()
            .id("notifications-list")
            .max_h(rems(24.0))
            .overflow_y_scroll()
            .p_1()
            .when(empty, |this| {
                this.child(
                    div()
                        .debug_selector(|| "notifications-empty".into())
                        .px_2()
                        .py_1()
                        .text_color(rgb(theme.text_muted))
                        .child("No notifications"),
                )
            })
            .children(rows);
        let popup = div()
            .debug_selector(|| "notifications-panel".into())
            .absolute()
            .right(rems(0.5))
            .top(TITLE_HEIGHT)
            .w(rems(25.))
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_sm()
            .child(header)
            .child(list);

        click_menu_backdrop(
            Some(popup),
            window,
            cx.listener(|this, _, _, cx| {
                this.notifications_open = false;
                cx.notify();
            }),
        )
    }

    /// One notification: a dot in its kind's color, its text, where it came from and when;
    /// click to open what it's about.
    fn render_notification(
        &self,
        notification: Notification,
        now: std::time::SystemTime,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let id = notification.id;
        let color = match notification.kind {
            notifications::Kind::NeedsYou => theme.agent_permission,
            notifications::Kind::Finished => theme.agent_done,
        };
        let current = self.active_workspace().entity_id() == notification.workspace.0;
        let mut detail = notifications::ago(notification.time, now);
        if !current {
            detail = format!("{} · {detail}", notification.workspace.1);
        }

        div()
            .id(("notification", id))
            .debug_selector(move || format!("notification-{id}"))
            .flex()
            .items_start()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.border)))
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_notification(id, window, cx)),
            )
            .child(
                div()
                    .flex_none()
                    .mt(rems(0.4))
                    .size(px(7.))
                    .rounded_full()
                    .bg(rgb(color)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(notification.text)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(detail),
                    ),
            )
            .into_any_element()
    }

    /// The open level's messages, newest first, above the status bar.
    fn render_status_popup(
        &self,
        level: Level,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = Theme::get(cx);
        let messages: Vec<Message> = self.messages.read(cx).of(level).cloned().collect();
        let rows: Vec<_> = messages
            .into_iter()
            .map(|message| self.render_message(message, cx))
            .collect();
        let (_, _, _, title) = level_style(level, &theme);

        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .px_3()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(title.to_uppercase()),
            )
            .child(
                div()
                    .id("status-clear")
                    .debug_selector(|| "status-clear".into())
                    .px_1()
                    .rounded_sm()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.border)).text_color(rgb(theme.text)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.messages
                            .update(cx, |messages, cx| messages.clear(level, cx));
                        this.status_popup = None;
                        cx.notify();
                    }))
                    .child("Clear all"),
            );
        let popup = div()
            .debug_selector(|| "status-popup".into())
            .absolute()
            .right(rems(0.5))
            .bottom(STATUS_BAR_HEIGHT + rems(0.25))
            .w(rems(27.5))
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_sm()
            .child(header)
            .child(
                div()
                    .id("status-messages")
                    .max_h(rems(20.0))
                    .overflow_y_scroll()
                    .p_1()
                    .children(rows),
            );

        click_menu_backdrop(
            Some(popup),
            window,
            cx.listener(|this, _, _, cx| {
                this.status_popup = None;
                cx.notify();
            }),
        )
    }

    /// One message: its text, the workspace it came from (click to switch there), dismiss.
    fn render_message(&self, message: Message, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = message.id;
        let (which, color, _, _) = level_style(message.level, &theme);
        let open = message.workspace.as_ref().and_then(|(entity, _)| {
            self.entries
                .iter()
                .position(|entry| entry.workspace.entity_id() == *entity)
        });
        let source = match (&message.workspace, open) {
            (Some((_, name)), Some(ix)) => format!("Workspace {} · {name}", ix + 1),
            (Some((_, name)), None) => format!("{name} (closed)"),
            (None, _) => "App".to_string(),
        };

        div()
            .debug_selector(move || format!("status-message-{id}"))
            .flex()
            .items_start()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .hover(|style| style.bg(rgb(theme.border)))
            .child(div().pt_0p5().child(icon(which).text_color(rgb(color))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(message.text)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(
                                div()
                                    .id(("status-source", id))
                                    .debug_selector(move || format!("status-source-{id}"))
                                    .when_some(open, |this, ix| {
                                        this.cursor_pointer()
                                            .hover(|style| style.text_color(rgb(theme.text)))
                                            .on_click(cx.listener(move |this, _, window, cx| {
                                                this.status_popup = None;
                                                this.activate(ix, window, cx);
                                                cx.notify();
                                            }))
                                    })
                                    .child(source),
                            )
                            .when(message.count > 1, |this| {
                                this.child(format!("×{}", message.count))
                            }),
                    ),
            )
            .child(
                icon_button(
                    ("status-dismiss", id),
                    Icon::Close,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("status-dismiss-{id}"))
                .tooltip(Tooltip::text("Dismiss"))
                .on_click(cx.listener(move |this, _, _, cx| this.dismiss_message(id, cx))),
            )
            .into_any_element()
    }
}

impl Saved for Workspaces {
    fn file(&mut self) -> Option<&mut JsonFile> {
        self.state_file.as_mut()
    }

    fn to_json(&self, cx: &App) -> serde_json::Result<String> {
        serde_json::to_string_pretty(&self.snapshot(cx))
    }

    fn save_failed(&mut self, err: String, cx: &mut Context<Self>) {
        self.report(
            Level::Error,
            format!("Failed to save the session: {err}"),
            cx,
        );
    }
}

/// What a worktree's heading shows of what works in it.
#[derive(Clone, Copy)]
enum WorktreeStatus {
    // Its task agent's or Claude Code subagent's status.
    Agent(agent_hook::Status),
    // It's a task agent's, and the task is paused.
    Paused,
}

/// A sidebar section's heading row (Tasks, PRs, Repos): its small label, muted (white when
/// `active`), then whatever buttons are added.
fn section_heading(label: &str, active: bool, theme: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .mt_2()
        .mb_0p5()
        .pl(tree_indent(0))
        .pr_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(if active {
            theme.text_bright
        } else {
            theme.text_muted
        }))
        .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
}

/// Left padding of a sidebar tree row at `level` (0: repos and panels outside them).
fn tree_indent(level: usize) -> Rems {
    rems(TREE_PADDING + TREE_STEP * level as f32)
}

/// A sidebar tree row's icon column.
fn tree_icon_slot() -> Div {
    div()
        .flex()
        .flex_none()
        .justify_center()
        .items_center()
        .w(rems(TREE_ICON_SLOT))
}

/// Icon, color, and singular / plural name of a message level.
fn level_style(level: Level, theme: &Theme) -> (Icon, u32, &'static str, &'static str) {
    match level {
        Level::Error => (Icon::Error, theme.error, "error", "errors"),
        Level::Warning => (Icon::Warning, theme.warning, "warning", "warnings"),
        Level::Info => (Icon::Info, theme.accent, "info", "info"),
    }
}

/// Collapse / expand button, in a box at the same spot in the sidebar header and the rail so
/// it stays under the pointer when toggled.
fn sidebar_toggle(open: bool, cx: &mut Context<Workspaces>) -> Div {
    let theme = Theme::get(cx);
    let (icon, tooltip) = if open {
        (Icon::SidebarClose, "Collapse sidebar (⌘B)")
    } else {
        (Icon::SidebarOpen, "Expand sidebar (⌘B)")
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(RAIL_WIDTH)
        .h(TITLE_HEIGHT)
        .child(
            icon_button("sidebar-toggle", icon, theme.text_muted, &theme)
                .debug_selector(|| "sidebar-toggle".into())
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx))),
        )
}

fn new_workspace_button(cx: &mut Context<Workspaces>) -> impl IntoElement {
    let theme = Theme::get(cx);
    icon_button("new-workspace-button", Icon::Plus, theme.text_muted, &theme)
        .debug_selector(|| "new-workspace-button".into())
        .tooltip(Tooltip::text("New workspace (⇧⌘N)"))
        .on_click(cx.listener(|this, _, window, cx| this.start_new_workspace(window, cx)))
}

fn compact_toggle_button(compact: bool, cx: &mut Context<Workspaces>) -> impl IntoElement {
    let theme = Theme::get(cx);
    let (which, tooltip) = if compact {
        (Icon::ExpandAll, "Full view: a row per panel")
    } else {
        (
            Icon::CollapseAll,
            "Compact view: panels as icons, actions in menus",
        )
    };
    icon_button("sidebar-compact-toggle", which, theme.text_muted, &theme)
        .debug_selector(|| "sidebar-compact-toggle".into())
        .tooltip(Tooltip::text(tooltip))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_compact(cx)))
}

fn open_config_button(cx: &mut Context<Workspaces>) -> impl IntoElement {
    let theme = Theme::get(cx);
    icon_button("open-config-button", Icon::Config, theme.text_muted, &theme)
        .debug_selector(|| "open-config-button".into())
        .tooltip(Tooltip::text("Open config…"))
        .on_click(cx.listener(|this, _, window, cx| this.pick_config(window, cx)))
}

impl EventEmitter<AnswerClaude> for Workspaces {}
impl EventEmitter<FocusAgent> for Workspaces {}

impl Render for Workspaces {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Set before the panels render, so they all measure in this frame's rem.
        window.set_rem_size(BASE_REM_SIZE * self.zoom);
        // The shown workspace's canvas fills the window: no sidebar, a burger menu instead.
        let canvas_mode = self.active_workspace().read(cx).canvas_mode();
        let side = if self.sidebar_open {
            self.render_sidebar(cx).into_any_element()
        } else {
            self.render_rail(cx).into_any_element()
        };
        // The sidebar's right edge; dragging it resizes the sidebar. Just a border when collapsed.
        let edge = div()
            .id("sidebar-resize")
            .debug_selector(|| "sidebar-resize".into())
            .flex_none()
            .w(px(1.))
            .h_full()
            .bg(rgb(theme.border))
            .when(self.sidebar_open, |this| {
                this.w(px(4.))
                    .cursor(CursorStyle::ResizeLeftRight)
                    .hover(|style| style.bg(rgb(theme.button)))
                    // No preview; the sidebar follows the pointer instead.
                    .on_drag(SidebarResize, |_, _, _, cx| cx.new(|_| EmptyView))
            });

        div()
            .id("workspaces")
            .key_context("Workspaces")
            .on_action(cx.listener(|this, _: &NewWorkspace, window, cx| {
                this.start_new_workspace(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &CloseWorkspace, window, cx| this.confirm_close(window, cx)),
            )
            .on_action(cx.listener(|this, action: &ActivateWorkspace, window, cx| {
                this.activate(action.0.wrapping_sub(1), window, cx)
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|this, _: &workspace::NewWorktree, window, cx| {
                this.new_worktree(None, window, cx)
            }))
            .on_action(cx.listener(|this, _: &ZoomIn, _, cx| this.zoom_in_or_out(true, cx)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, cx| this.zoom_in_or_out(false, cx)))
            .on_action(cx.listener(|this, _: &ResetZoom, _, cx| this.reset_zoom(cx)))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(cx.listener(|this, _: &OpenConfig, window, cx| this.pick_config(window, cx)))
            .on_action(
                cx.listener(|this, _: &ToggleNotifications, _, cx| this.toggle_notifications(cx)),
            )
            // Before the focused panel, which may take Escape itself.
            .capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                if this.notifications_open && event.keystroke.key == "escape" {
                    this.notifications_open = false;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(
                cx.listener(|this, _: &workspace::SaveAsConfig, window, cx| {
                    this.pick_config_path(window, cx)
                }),
            )
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<SidebarResize>, _, cx| {
                    let width = event.event.position.x - event.bounds.origin.x;
                    this.sidebar_width = width.clamp(MIN_SIDEBAR_WIDTH, MAX_SIDEBAR_WIDTH);
                    cx.notify();
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .font_family(FONT_FAMILY)
            .text_color(rgb(theme.text))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!canvas_mode, |this| this.child(side).child(edge))
                    // Only the shown workspace renders; the others keep running (terminals,
                    // watchers).
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.active_workspace().clone()),
                    ),
            )
            .when(canvas_mode, |this| {
                this.child(self.render_canvas_burger(window, cx))
            })
            .child(self.render_status_bar(cx))
            .children(
                self.status_popup
                    .map(|level| self.render_status_popup(level, window, cx)),
            )
            .children(
                self.notifications_open
                    .then(|| self.render_notifications(window, cx)),
            )
            .children(
                self.palette
                    .as_ref()
                    .map(|palette| self.render_palette(palette, window, cx)),
            )
            .children(self.render_removal_popup(window, cx))
            .children(self.sidebar_menu.is_some().then(|| {
                click_menu_backdrop(
                    None,
                    window,
                    cx.listener(|this, _, _, cx| {
                        this.sidebar_menu = None;
                        cx.notify();
                    }),
                )
            }))
    }
}
