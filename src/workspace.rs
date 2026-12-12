use std::collections::{HashMap, HashSet};
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::time::Duration;

use alacritty_terminal::tty::Shell;
use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    AnyElement, App, AppContext, Context, CursorStyle, Div, DragMoveEvent, ElementId, EmptyView,
    Entity, FocusHandle, Focusable, Global, MouseButton, MouseDownEvent, Pixels, Rems,
    SharedString, Stateful, Task, Window, actions, anchored, deferred, div, point, prelude::*, px,
    relative, rems, rgb, rgba,
};

use crate::FONT_FAMILY;
use crate::agent_hook;
use crate::diff_view::{DiffView, OpenFolder, OpenReview, SendText};
use crate::file_view::{self, FileView, OpenInEditor, PickFile, SendLines, ZedError};
use crate::git;
use crate::icon::{Icon, icon_button};
use crate::layout::{
    Axis, Edge, Layout, MAIN_STACK_MIN_PANELS, PanelId, RESIZE_STEP, column_presets, drop_edge,
};
use crate::notes::Notes;
use crate::notes_view::NotesView;
use crate::panel::{Panel, PanelType};
use crate::paths::{folder_name, home_dir, home_relative, shell_word, working_dir};
use crate::review::Review;
use crate::review_view::{ReviewView, ShowComment};
use crate::settings_view::SettingsView;
use crate::state::{PanelKind, PanelState, WorkspaceState};
use crate::status::{Level, Messages};
use crate::terminal::{Terminal, process_args, process_cwd};
use crate::terminal_view::{OpenFile, TerminalView};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspaces::CloseWorkspace;
use uuid::Uuid;

mod config_file;
mod repo;
mod worktree_menu;

pub use config_file::ConfigSource;
use config_file::OwnFile;
pub use repo::Repo;
use worktree_menu::Removal;

actions!(
    workspace,
    [
        NewTerminal,
        NewClaude,
        NewDiff,
        NewReview,
        FindFile,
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
        ReloadConfig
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
// Makes Claude Code load the `CLAUDE.md` files of `--add-dir` folders too (it doesn't by
// default), so the workspace Claude follows each repo's own instructions.
const ADD_DIR_CLAUDE_MD_VAR: &str = "CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD";
// How often a terminal checks which program it's running, to notice `claude` typed in it.
const FOREGROUND_POLL: Duration = Duration::from_millis(500);
// Lookups of an agent worktree's task after the first misses it (see `load_worktrees`).
const TASK_RETRIES: u32 = 5;
const TASK_RETRY_DELAY: Duration = Duration::from_secs(1);
// Per content kind. Each terminal re-renders its whole screen on output, so many at once
// can freeze the UI.
pub const MAX_PANELS_PER_KIND: usize = 4;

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
}

/// Drag payload for moving a panel by its header.
struct PanelDrag {
    panel_id: PanelId,
    title: SharedString,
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
}

/// Where agents' hooks write their status in this process, set by `main` (a config
/// workspace's `ws-<id>/agents`); `None` shows no statuses. Without it,
/// `agent_hook::events_dir()`.
pub struct AgentsDir(pub Option<PathBuf>);

impl Global for AgentsDir {}

/// What the sidebar lists for a workspace (`Workspace::sidebar_groups`).
pub struct SidebarGroups {
    /// Panels outside every repo (e.g. the workspace Claude), in sidebar order.
    pub loose: Vec<PanelId>,
    pub repos: Vec<RepoGroup>,
}

/// A repo in the sidebar: a group per worktree, its own first, then the others in
/// `git worktree list` order; outside git just the one.
pub struct RepoGroup {
    pub root: PathBuf,
    /// Whether it's in git (has worktrees), so it offers "New worktree…".
    pub in_git: bool,
    pub worktrees: Vec<WorktreeGroup>,
}

/// A worktree of a repo (or the repo outside git) and its panels, in sidebar order.
pub struct WorktreeGroup {
    /// `None` outside git.
    pub worktree: Option<git::Worktree>,
    /// The repo's own worktree (where its root is), which stays uncolored.
    pub own: bool,
    pub removable: bool,
    /// Where its "Open:" row opens panels.
    pub dir: PathBuf,
    pub panels: Vec<PanelId>,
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
    // `None` when every panel is closed.
    layout: Option<Layout>,
    // Shared counter for panel and split ids.
    next_id: usize,
    terminal_count: usize,
    // Terminal panels running Claude: the session each started (resumed after a relaunch)
    // and what its hooks report.
    agents: HashMap<PanelId, Agent>,
    // Where agents' hooks write their status (`agent_hook`); `None` without a home folder.
    agents_dir: Option<PathBuf>,
    // Program started as Claude Code; tests use a stand-in.
    claude_program: String,
    // Claude Code's sessions, where subagents' tasks for their worktrees are looked up.
    claude_projects: Option<PathBuf>,
    // Problems looking up those tasks already shown in the status bar.
    reported_task_problems: HashSet<String>,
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

    /// Workspace with what `state` saved besides its panels: name, repos, id, folder.
    fn from_state(
        state: &WorkspaceState,
        messages: Entity<Messages>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut workspace = Self::empty(state.name.clone(), state.repos.clone(), messages, cx);
        if let Some(id) = state.id {
            workspace.id = id;
        }
        workspace
    }

    /// Opens the panels saved in `state` (started fresh) in their saved layout, with its review
    /// comments.
    fn restore_panels(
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
        let mut ids = HashMap::new();
        let in_layout = state
            .layout
            .as_ref()
            .map(Layout::panel_ids)
            .unwrap_or_default();
        let hidden = state
            .panels
            .iter()
            .filter(|panel| panel.hidden && !in_layout.contains(&panel.id))
            .map(|panel| panel.id);
        let saved: Vec<_> = hidden.chain(in_layout.iter().copied()).collect();
        for old in saved {
            let Some(panel) = state.panels.iter().find(|panel| panel.id == old) else {
                continue;
            };
            if ids.contains_key(&old) {
                continue;
            }
            let count = self.panels.len();
            match &panel.kind {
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
                    match session {
                        Some(session) => self.open_claude(*session, *resume, dir, window, cx),
                        None => self.new_claude(dir, window, cx),
                    }
                }
                PanelKind::Diff { repo, mode } => {
                    if !self.at_limit(&[PanelType::Diff], "diff panels", cx) {
                        self.open_diff(repo.clone(), window, cx);
                        let diff = self
                            .panels
                            .last()
                            .and_then(|panel| panel.view.clone().downcast::<DiffView>().ok());
                        if let Some(diff) = diff {
                            diff.update(cx, |diff, cx| diff.set_mode(*mode, cx));
                        }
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
                PanelKind::Notes => self.open_notes(window, cx),
            }
            // Panels that failed to open have already reported why.
            if self.panels.len() > count
                && let Some(new) = self.panels.last()
            {
                ids.insert(old, new.id);
            }
        }
        let active = state.active_panel.and_then(|old| ids.get(&old).copied());
        let layout = state.layout.as_ref().and_then(|layout| {
            let mut split_id = || self.next_id();
            layout.remap(&mut ids, &mut split_id)
        });
        self.layout = layout;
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
                    // Not saved with the session.
                    PanelType::Settings => return None,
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
            layout: self.layout.clone(),
            active_panel: self.active_panel,
            terminal_count: self.terminal_count,
            reviews,
            id: Some(self.id),
            config: None,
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
        let mut workspace = Self {
            name,
            id: Uuid::new_v4(),
            workspaces_dir,
            config: None,
            own_file: None,
            repos: Vec::new(),
            home: home_dir().unwrap_or_else(working_dir),
            panels: Vec::new(),
            layout: None,
            next_id: 1,
            terminal_count: 0,
            agents: HashMap::new(),
            agents_dir,
            claude_program: CLAUDE_COMMAND.to_string(),
            claude_projects: crate::state::claude_projects_dir(),
            reported_task_problems: HashSet::new(),
            agent_watch: None,
            pulse: None,
            input_target: None,
            active_panel: None,
            reviews: HashMap::new(),
            new_worktree: None,
            removal: None,
            drop_target: None,
            messages,
            open_menu: None,
            layout_button_hovered: false,
            layout_menu_hovered: false,
            focus_handle: cx.focus_handle(),
            closable: false,
            can_save_config: false,
        };
        for root in roots {
            workspace.push_repo(root, cx);
        }
        workspace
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
        let dir = self.workspaces_dir.as_ref()?;
        Some(dir.join(self.id.to_string()).join("claude"))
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

    /// Short name of `other_worktree(dir)`.
    pub fn worktree_label(&self, dir: &Path) -> Option<String> {
        self.other_worktree(dir).map(git::Worktree::short_name)
    }

    /// Color of `other_worktree(dir)`; `None` for a repo's own worktree, which stays uncolored.
    pub fn worktree_color(&self, dir: &Path, cx: &App) -> Option<u32> {
        let worktree = self.other_worktree(dir)?;
        Some(Theme::get(cx).worktree_color(&worktree.path))
    }

    /// What a panel's header names after its title: its worktree, else its repo's folder (or
    /// its own outside the repos).
    pub fn place(&self, dir: &Path) -> String {
        if let Some(label) = self.worktree_label(dir) {
            label
        } else if let Some(repo) = self.repo_of(dir) {
            folder_name(repo.root())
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

    /// Panel header text, `<title> · <place>`, e.g. "Claude · agent-afca433b…".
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
            PanelType::Terminal => self.open_terminal(None, None, dir, window, cx),
            PanelType::Claude => self.new_claude(dir, window, cx),
            PanelType::Diff => self.add_diff(Some(dir), window, cx),
            PanelType::Review => self.add_review(Some(dir), window, cx),
            PanelType::File => self.find_file(dir, window, cx),
            PanelType::Settings => self.open_settings(window, cx),
            PanelType::Notes => self.open_notes(window, cx),
        }
    }

    /// Panel ids as the sidebar and palette list them: the layout's in its order (as numbered by
    /// ⌘<n>), then the hidden ones in the order opened.
    pub fn sidebar_order(&self) -> Vec<PanelId> {
        let mut ids = self
            .layout
            .as_ref()
            .map(Layout::panel_ids)
            .unwrap_or_default();
        let hidden = self.panels.iter().filter(|panel| self.is_hidden(panel.id));
        ids.extend(hidden.map(|panel| panel.id));
        ids
    }

    /// Which panels the sidebar lists under which repo and worktree.
    pub fn sidebar_groups(&self) -> SidebarGroups {
        let mut repos: Vec<RepoGroup> = self
            .repos
            .iter()
            .map(|repo| {
                let own = repo.own_worktree();
                let group = |worktree: Option<&git::Worktree>, dir: PathBuf| WorktreeGroup {
                    worktree: worktree.cloned(),
                    own: worktree == own,
                    removable: worktree.is_some_and(|worktree| repo.removable(worktree)),
                    dir,
                    panels: Vec::new(),
                };
                let mut worktrees = vec![group(own, repo.root().to_path_buf())];
                let others = repo.worktrees().iter().filter(|w| Some(*w) != own);
                worktrees.extend(others.map(|w| group(Some(w), repo.worktree_dir(w))));
                RepoGroup {
                    root: repo.root().to_path_buf(),
                    in_git: !repo.worktrees().is_empty(),
                    worktrees,
                }
            })
            .collect();
        let mut loose = Vec::new();
        for id in self.sidebar_order() {
            let Some(panel) = self.panel(id) else {
                continue;
            };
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
        SidebarGroups { loose, repos }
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
        let active = self
            .active_panel
            .filter(|id| !self.is_hidden(*id))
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

    pub fn layout(&self) -> Option<&Layout> {
        self.layout.as_ref()
    }

    pub fn panels(&self) -> &[Panel] {
        &self.panels
    }

    pub fn messages(&self) -> &Entity<Messages> {
        &self.messages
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

    /// Whether panel `id` is open but out of the layout (see `hide_panel`).
    pub fn is_hidden(&self, id: PanelId) -> bool {
        !self
            .layout
            .as_ref()
            .is_some_and(|layout| layout.contains(id))
    }

    /// The last added panel that is in the layout.
    fn last_shown(&self) -> Option<&Panel> {
        self.panels
            .iter()
            .rev()
            .find(|panel| !self.is_hidden(panel.id))
    }

    /// Takes panel `id` out of the layout but keeps it open (a terminal keeps running), until
    /// `focus_panel_id` shows it again. Focus moves to another shown panel.
    pub fn hide_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel(id).is_none() || self.is_hidden(id) {
            return;
        }
        self.layout = self.layout.take().and_then(|layout| layout.remove(id));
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
        cx.notify();
    }

    /// Puts hidden panel `id` back into the layout, right of the active panel (else the last
    /// shown one), or as the only panel.
    fn show_panel(&mut self, id: PanelId) {
        if !self.is_hidden(id) {
            return;
        }
        let target = self
            .active_panel
            .filter(|active| *active != id && !self.is_hidden(*active))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        self.layout = match (self.layout.take(), target) {
            (Some(mut layout), Some(target)) => {
                let split_id = self.next_id();
                layout.insert(target, id, Edge::Right, split_id);
                Some(layout)
            }
            _ => Some(Layout::Panel(id)),
        };
    }

    fn next_id(&mut self) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// 1-based position of the panel in layout order (left to right, top to bottom), so the
    /// ⌘<n> hints match what's on screen even after panels are moved.
    pub fn panel_number(&self, id: PanelId) -> Option<usize> {
        let ids = self.layout.as_ref()?.panel_ids();
        ids.iter().position(|panel| *panel == id).map(|ix| ix + 1)
    }

    fn focus_panel(&mut self, number: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self
            .layout
            .as_ref()
            .and_then(|layout| layout.panel_ids().get(number.wrapping_sub(1)).copied())
        else {
            return;
        };
        self.focus_panel_id(id, window, cx);
    }

    /// Focuses panel `id`, showing it again first if it's hidden.
    pub fn focus_panel_id(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel(id).is_some() {
            self.show_panel(id);
        }
        if let Some(panel) = self.panel(id) {
            window.focus(&panel.focus_handle);
            self.set_active_panel(id);
            cx.notify();
        }
    }

    fn set_active_panel(&mut self, id: PanelId) {
        self.active_panel = Some(id);
        // Its agent's "done" has been seen now.
        if let Some(agent) = self.agents.get_mut(&id)
            && agent.shown == Some(agent_hook::Status::Done)
        {
            agent.shown = None;
        }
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
    ) {
        let shell = agent_shell(command);
        self.open_terminal(Some(shell), Some(title.to_string()), dir, window, cx);
    }

    /// Opens Claude Code in a new session, in `dir`.
    fn new_claude(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_claude(Uuid::new_v4(), false, dir, window, cx);
    }

    /// Opens Claude Code in `session`: resumed, or started with that id (`resume` false).
    pub fn open_claude(
        &mut self,
        session: Uuid,
        resume: bool,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let flag = if resume { "--resume" } else { "--session-id" };
        let mut args = vec![flag.to_string(), session.to_string()];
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
            return;
        };
        let count = self.panels.len();
        self.open_agent("Claude", &command, dir, window, cx);
        if self.panels.len() > count
            && let Some(id) = self.panels.last().map(|panel| panel.id)
        {
            self.add_agent(id, session, window, cx);
        }
    }

    /// How to start Claude in `dir`. In `claude_dir` it's the workspace Claude: that folder is
    /// made with a `CLAUDE.md` listing the repos (rewritten at every start and resume, so it
    /// follows them), each repo is passed with `--add-dir`, and their own `CLAUDE.md` files are
    /// loaded too.
    fn claude_context(&self, dir: &Path, cx: &mut Context<Self>) -> ClaudeContext {
        if self.claude_dir().as_deref() != Some(dir) {
            return ClaudeContext {
                env: Vec::new(),
                args: Vec::new(),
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
        // A few hundred bytes, written right before Claude starts and reads it.
        let text = workspace_claude_md(&self.name, &repos);
        let written =
            std::fs::create_dir_all(dir).and_then(|_| std::fs::write(dir.join("CLAUDE.md"), text));
        if let Err(err) = written {
            let text = format!("Can't write the workspace Claude's CLAUDE.md: {err}");
            self.report(Level::Warning, text, cx);
        }
        let args = repos
            .iter()
            .map(|(root, _)| format!("--add-dir={}", root.display()))
            .collect();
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
            },
        );
        self.set_kind(id, PanelType::Claude);
        if self.agent_watch.is_none()
            && let Some(dir) = self.agents_dir.clone()
        {
            self.agent_watch = Some(self.watch_agents(dir, window, cx));
        }
    }

    /// Program started as Claude Code instead of `claude`; tests use a stand-in.
    pub fn set_claude_program(&mut self, program: String) {
        self.claude_program = program;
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
                let Ok(files) = this.update(cx, |this, _| {
                    let files = this
                        .agents
                        .iter()
                        .map(|(&id, agent)| (id, agent_hook::events_file(&dir, agent.launched)));
                    files.collect::<Vec<_>>()
                }) else {
                    break;
                };
                let statuses = cx
                    .background_spawn(async move {
                        let statuses = files
                            .into_iter()
                            .map(|(id, file)| (id, agent_hook::read(&file)));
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

    /// Applies the reports read from the agents' files. Only changes count, so a "done" cleared
    /// by focusing the panel doesn't come back on the next unrelated write.
    fn set_agent_statuses(
        &mut self,
        reports: Vec<(PanelId, Option<agent_hook::Report>)>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut quit = Vec::new();
        for (id, report) in reports {
            let in_view = window.is_window_active()
                && self
                    .panel(id)
                    .is_some_and(|panel| panel.focus_handle.contains_focused(window, cx));
            let Some(agent) = self.agents.get_mut(&id) else {
                continue;
            };
            if agent.reported == report {
                continue;
            }
            agent.reported = report.clone();
            changed = true;
            let report = report.unwrap_or_default();
            if report.ended {
                quit.push(id);
                continue;
            }
            // After `/clear`, `/resume` or a fork; saved with the next snapshot.
            if let Some(session) = report.session {
                agent.session = Some(session);
            }
            // Finished while you were looking at it: nothing to come back to.
            agent.shown = report
                .status
                .filter(|&status| !(status == agent_hook::Status::Done && in_view));
        }
        for id in quit {
            self.agent_quit(id, cx);
        }
        if changed {
            self.update_pulse(cx);
            cx.notify();
        }
    }

    /// Claude quit in panel `id`, leaving the shell `open_agent` runs after it: the panel is a
    /// plain terminal now, titled and saved like one.
    fn agent_quit(&mut self, id: PanelId, cx: &mut Context<Self>) {
        if !self.remove_agent(id, cx) {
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

    /// Stops treating panel `id` as an agent and deletes its status file; false if it wasn't one.
    fn remove_agent(&mut self, id: PanelId, cx: &mut Context<Self>) -> bool {
        let Some(agent) = self.agents.remove(&id) else {
            return false;
        };
        self.set_kind(id, PanelType::Terminal);
        if let Some(dir) = &self.agents_dir {
            let file = agent_hook::events_file(dir, agent.launched);
            cx.background_spawn(async move { std::fs::remove_file(file) })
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
        let Some((view, focus_handle)) =
            self.spawn_terminal(id, Some(agent_shell(&command)), dir.clone(), window, cx)
        else {
            return;
        };
        let focused = self.panels[index].focus_handle.contains_focused(window, cx);
        // Dropping the old view hangs up its shell and the Claude typed in it.
        let panel = &mut self.panels[index];
        panel.view = view.into();
        panel.focus_handle = focus_handle.clone();
        panel.title = "Claude".into();
        panel.dir = dir;
        self.track_active(id, &focus_handle, window, cx);
        if focused {
            window.focus(&focus_handle);
        }
        // Also makes it a Claude panel.
        self.insert_agent(id, launched, None, window, cx);
        cx.notify();
    }

    /// Whether the status dots are pulsing (a status is shown).
    pub fn pulsing(&self) -> bool {
        self.pulse.is_some()
    }

    /// Starts redrawing for the dots' pulse when a status is shown; it stops by itself once
    /// none is.
    fn update_pulse(&mut self, cx: &mut Context<Self>) {
        let shown = |this: &Self| this.agents.values().any(|agent| agent.shown.is_some());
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
    /// numbers it.
    fn open_terminal(
        &mut self,
        shell: Option<Shell>,
        title: Option<String>,
        dir: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Checked before spawning so no shell is started just to be dropped.
        if self.at_limit(&[PanelType::Terminal, PanelType::Claude], "terminals", cx) {
            return;
        }
        // The panel's id is taken now, as the terminal's listeners need it.
        let id = self.next_id();
        let Some((view, _)) = self.spawn_terminal(id, shell, dir.clone(), window, cx) else {
            return;
        };
        let title = title.unwrap_or_else(|| {
            self.terminal_count += 1;
            format!("Terminal {}", self.terminal_count)
        });
        let panel = Panel::new(id, PanelType::Terminal, title, dir, view, cx);
        self.add_panel_with_id(panel, window, cx);
        // The new panel is already focused, before the terminal's focus listener is active.
        self.input_target = Some(id);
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
        cx.subscribe_in(&view, window, |this, _, event: &OpenFile, window, cx| {
            this.open_file(event.path.clone(), event.lines.clone(), window, cx)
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
    ) {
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
            return;
        }
        let view = cx.new(|cx| FileView::new(path.clone(), lines, cx));
        self.add_file_view(title, path, view.clone(), window, cx);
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
    ) {
        cx.subscribe(&view, |this, _, event: &OpenInEditor, cx| {
            this.open_in_editor(event.path.clone(), event.line, cx)
        })
        .detach();
        // Through `open_file`, which also renames the panel after the file.
        cx.subscribe_in(&view, window, |this, _, event: &PickFile, window, cx| {
            this.open_file(event.0.clone(), None, window, cx)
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
                if this.send_text(&text, true, window, cx) {
                    view.update(cx, |view, cx| view.sent(cx));
                }
            },
        )
        .detach();
        self.add_panel(PanelType::File, title, dir, view, window, cx);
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
    pub fn open_notes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.focus_open::<NotesView>(PanelType::Notes, |_, _| true, window, cx);
        if open.is_some() {
            return;
        }
        let notes = Notes::global(cx);
        let view = cx.new(|cx| NotesView::new(notes, cx));
        cx.subscribe_in(&view, window, |this, _, event: &SendText, window, cx| {
            this.send_text(&event.0, false, window, cx);
        })
        .detach();
        let root = self.root().to_path_buf();
        self.add_panel(PanelType::Notes, "Notes".into(), root, view, window, cx);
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
    /// of the last focused terminal's (else the focused panel's worktree).
    fn add_diff(&mut self, dir: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let dir = dir
            .or_else(|| self.terminal_dir(cx))
            .unwrap_or_else(|| self.default_dir());
        // The repo root, so a terminal in a subfolder shares the repo's comments. Outside a
        // repo the diff shows git's error for `dir`.
        let root = cx.background_spawn(async move { git::repo_root(&dir).unwrap_or(dir) });
        cx.spawn_in(window, async move |this, cx| {
            let root = root.await;
            let _ = this.update_in(cx, |this, window, cx| {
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
    pub fn open_diff(&mut self, repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let view = self.diff_view(repo.clone(), window, cx);
        self.add_panel(PanelType::Diff, "Diff".into(), repo, view, window, cx);
    }

    fn diff_view(
        &mut self,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffView> {
        let review = self.review(repo.clone(), cx);
        let view = cx.new(|cx| DiffView::new(review, cx));
        cx.subscribe_in(&view, window, |this, view, event: &SendText, window, cx| {
            // Continue on a fresh line, to add to what was sent.
            if this.send_text(&event.0, true, window, cx) {
                view.update(cx, |view, cx| view.sent(cx));
            }
        })
        .detach();
        cx.subscribe_in(&view, window, move |this, _, _: &OpenReview, window, cx| {
            this.open_review(repo.clone(), window, cx)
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
            this.open_file(event.path.clone(), event.lines.clone(), window, cx)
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
        let view = self.diff_view(repo.clone(), window, cx);
        let Some(panel) = self
            .panels
            .iter_mut()
            .find(|panel| panel.view.entity_id() == old.entity_id())
        else {
            return;
        };
        // Replaces (and so drops) the old view, which stops its file watcher.
        *panel = Panel::new(panel.id, PanelType::Diff, "Diff", repo, view, cx);
        let (id, focus_handle) = (panel.id, panel.focus_handle.clone());
        // The new focus handle needs its own listener, or focusing the diff won't make it active.
        self.track_active(id, &focus_handle, window, cx);
        window.focus(&focus_handle);
        cx.notify();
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
    pub fn open_review(&mut self, repo: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let review = self.review(repo.clone(), cx);
        let matches = |view: &ReviewView, _: &App| view.review() == &review;
        if self
            .focus_open(PanelType::Review, matches, window, cx)
            .is_some()
        {
            return;
        }
        if self.at_limit(&[PanelType::Review], "code review panels", cx) {
            return;
        }
        let view = cx.new(|cx| ReviewView::new(review, cx));
        cx.subscribe_in(&view, window, |this, view, event: &SendText, window, cx| {
            // Kept when there's no terminal to send to, so nothing typed is lost. A single
            // comment continues on a fresh line, like one sent from the diff.
            let new_line = view.read(cx).sending_comment();
            if this.send_text(&event.0, new_line, window, cx) {
                view.update(cx, |view, cx| view.sent(cx));
            }
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, view, event: &ShowComment, window, cx| {
                let review = view.read(cx).review().clone();
                this.show_comment(review, event.0, window, cx);
            },
        )
        .detach();
        self.add_panel(
            PanelType::Review,
            "Code review".into(),
            repo,
            view,
            window,
            cx,
        );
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

    /// Pastes `text` into the terminal that last had focus (or the first one) and focuses it,
    /// so the user can keep typing around it; `new_line` moves the input to a fresh line after it.
    /// Returns false (and shows why) without a terminal.
    pub fn send_text(
        &mut self,
        text: &str,
        new_line: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((panel, view)) = self.send_target() else {
            self.report(Level::Error, "Open a terminal to send to.", cx);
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
            let ids = self.layout.as_ref()?.panel_ids();
            ids.into_iter().find_map(terminal)
        })
    }

    /// Shows an error and returns true when `MAX_PANELS_PER_KIND` panels of `kinds` (named
    /// `what`) are open.
    fn at_limit(&mut self, kinds: &[PanelType], what: &str, cx: &mut Context<Self>) -> bool {
        let open = self
            .panels
            .iter()
            .filter(|panel| kinds.contains(&panel.kind))
            .count();
        if open < MAX_PANELS_PER_KIND {
            return false;
        }
        let text = format!("At most {MAX_PANELS_PER_KIND} {what} can be open. Close one first.");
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

    /// `add_panel` for a panel with an id already taken from `next_id`.
    fn add_panel_with_id(&mut self, panel: Panel, window: &mut Window, cx: &mut Context<Self>) {
        let id = panel.id;

        // Pick the split target before focus moves to the new panel.
        let target = self
            .focused_panel(window, cx)
            .filter(|id| !self.is_hidden(*id))
            .or_else(|| self.last_shown().map(|panel| panel.id));
        window.focus(&panel.focus_handle);
        // Set here too: the listener below only starts after this focus change.
        self.active_panel = Some(id);
        self.track_active(id, &panel.focus_handle, window, cx);
        self.layout = match (self.layout.take(), target) {
            (Some(mut layout), Some(target)) => {
                let split_id = self.next_id();
                layout.insert(target, id, Edge::Right, split_id);
                Some(layout)
            }
            _ => Some(Layout::Panel(id)),
        };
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

    fn close_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        // Dropping the panel drops its view, which shuts down the terminal's shell.
        self.panels.retain(|panel| panel.id != id);
        self.remove_agent(id, cx);
        self.layout = self.layout.take().and_then(|layout| layout.remove(id));
        self.active_panel = None;
        if let Some(panel) = self.last_shown() {
            window.focus(&panel.focus_handle);
            self.active_panel = Some(panel.id);
        } else {
            window.focus(&self.focus_handle);
        }
        cx.notify();
    }

    /// Widens (`delta > 0`) or narrows the panel by `delta`, a share of the window width.
    fn resize_panel(&mut self, id: PanelId, delta: f32, cx: &mut Context<Self>) {
        if let Some(layout) = &mut self.layout {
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
        let Some(ids) = self.layout.as_ref().map(|layout| layout.panel_ids()) else {
            return;
        };
        if ids.len() != widths.len() {
            return;
        }
        self.layout = Layout::columns(&ids, widths, &mut || self.next_id());
        cx.notify();
    }

    // The first panel in layout order becomes the main one.
    fn apply_main_stack(&mut self, cx: &mut Context<Self>) {
        let Some(ids) = self.layout.as_ref().map(|layout| layout.panel_ids()) else {
            return;
        };
        if ids.len() < MAIN_STACK_MIN_PANELS {
            return;
        }
        self.layout = Layout::main_stack(&ids, &mut || self.next_id());
        cx.notify();
    }

    fn move_panel(&mut self, panel: PanelId, target: PanelId, edge: Edge) {
        let split_id = self.next_id();
        self.layout = self
            .layout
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
                            if let Some(layout) = &mut this.layout {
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
                            .child(self.render_layout(second, window, cx)),
                    )
                    .into_any_element()
            }
        }
    }

    fn render_panel(&self, panel: &Panel, window: &Window, cx: &mut Context<Self>) -> AnyElement {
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
            .layout
            .as_ref()
            .is_some_and(|layout| layout.can_resize_width(id));
        let worktree_color = self.worktree_color(&panel.dir, cx);

        let header = div()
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
            .cursor_grab()
            .on_click(move |_, window, _| window.focus(&focus_handle))
            .on_drag(
                PanelDrag {
                    panel_id: id,
                    title: panel.title.clone(),
                },
                |drag, _, _, cx| {
                    let title = drag.title.clone();
                    cx.new(|_| DragPreview { title })
                },
            )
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
                    .child(
                        icon_button(("panel-hide", id), Icon::Hide, icon_color, &theme)
                            .debug_selector(move || format!("panel-hide-{id}"))
                            .tooltip(Tooltip::text(
                                "Hide panel, keeping it open; show it from the sidebar (⇧⌘H)",
                            ))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                // The header's click would focus the hidden panel again.
                                cx.stop_propagation();
                                this.hide_panel(id, window, cx)
                            })),
                    )
                    .child(
                        icon_button(("panel-close", id), Icon::Close, icon_color, &theme)
                            .debug_selector(move || format!("panel-close-{id}"))
                            .tooltip(Tooltip::text("Close panel (⌘W)"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.close_panel(id, window, cx)
                            })),
                    ),
            );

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
            .on_click(
                cx.listener(|this, _, window, cx| this.new_claude(this.default_dir(), window, cx)),
            );
        let notes_button = icon_button("notes-button", Icon::Notes, theme.text, &theme)
            .debug_selector(|| "notes-button".into())
            .tooltip(Tooltip::text("Notes"))
            .on_click(cx.listener(|this, _, window, cx| this.open_notes(window, cx)));
        let panel_count = self.layout.as_ref().map_or(0, |l| l.panel_ids().len());

        div()
            .debug_selector(|| "workspace-title".into())
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(TITLE_HEIGHT)
            .px_3()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(self.render_workspace_title(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    // Presets only make sense with something to arrange.
                    .when(panel_count >= 2, |this| this.child(layout_button))
                    .child(claude_button)
                    .child(notes_button)
                    .child(settings_button),
            )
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
            .child(add_repo)
            .children(config_item)
            .child(settings)
            .child(close)
    }

    fn render_layout_menu(&self, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let count = self.layout.as_ref().map_or(0, |l| l.panel_ids().len());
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
            Menu::Workspace => self.render_click_menu(window, cx).into_any_element(),
            Menu::Layout => self.render_hover_menu(window, cx).into_any_element(),
        }
    }

    /// Backdrop under the "⋮" menu (see `click_menu_backdrop`) that closes it; the menu is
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
    let mut text = format!(
        "# Workspace \"{name}\"\n\n\
        Written by Plex at every start; edits here are lost. This folder is only for you: the \
        work is in the workspace's repos, a group of repos worked on together, added as working \
        directories:\n\n"
    );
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

/// A dot in the color of an agent's status, named by its tooltip; it pulses (see
/// `Workspace::update_pulse` for the redraws).
pub(crate) fn agent_status_dot(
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
        .tooltip(Tooltip::text(status.label()))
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
    label: &'static str,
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
        .child(label)
        .child(div().text_color(rgb(theme.text_muted)).child(shortcut))
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let body = match &self.layout {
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
                this.new_claude(this.default_dir(), window, cx)
            }))
            .on_action(cx.listener(|this, _: &NewDiff, window, cx| this.add_diff(None, window, cx)))
            .on_action(
                cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)),
            )
            .on_action(cx.listener(|this, _: &OpenNotes, window, cx| this.open_notes(window, cx)))
            .on_action(
                cx.listener(|this, _: &NewReview, window, cx| this.add_review(None, window, cx)),
            )
            .on_action(cx.listener(|this, _: &AddRepo, window, cx| this.pick_repos(window, cx)))
            .on_action(
                cx.listener(|this, _: &ReloadConfig, window, cx| this.reload_config(window, cx)),
            )
            .on_action(cx.listener(|this, _: &FindFile, window, cx| {
                this.find_file(this.default_dir(), window, cx)
            }))
            .on_action(cx.listener(|this, action: &FocusPanel, window, cx| {
                this.focus_panel(action.0, window, cx)
            }))
            .on_action(cx.listener(|this, action: &ApplyLayout, _, cx| {
                let count = this.layout.as_ref().map_or(0, |l| l.panel_ids().len());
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
                    this.close_panel(id, window, cx);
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
            .child(self.render_title_bar(cx))
            .child(div().flex_1().min_h_0().child(body))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| word.to_string()).collect()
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
            text.ends_with(
                "\n\n- server: /Users/me/work/server (branch `main`)\n\
                - shared: /Users/me/lib/shared\n"
            ),
            "{text}"
        );
        assert!(workspace_claude_md("x", &[]).ends_with(":\n\n(none yet)\n"));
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
