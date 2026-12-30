//! What is saved between launches (window, workspaces, their panels, tabs with their layouts,
//! review comments and collapsed sidebar headings) and reading / writing it as JSON. No views; `Workspaces` and `Workspace` make and restore the snapshots.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui::{App, AppContext, Bounds, Context, Pixels, Task, WindowBounds};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::canvas::Canvas;
use crate::git::DiffMode;
use crate::layout::{Layout, PanelId};
use crate::review::Comment;
use crate::task;
use crate::tracked_prs;

/// Format of the saved file. Bump it on a change older versions can't read; files from a newer
/// version aren't restored or overwritten. Files without one (0) predate it and match 1.
// 2: file preview panels. 3: a workspace is a named group of repos (`name` and `repos` instead
// of `root`). 4: notes panels. 5: workspaces linked to a config file (`config`). 6: tasks and
// task panels; task diff and review panels. 7: tabs, each with its own layout (`tabs` instead of
// `layout`). 8: canvas mode and its canvas (`canvas_mode`, `canvas`). 9: PR nodes on the canvas
// (`canvas::Item::Pr`). 10: repo nodes on the canvas (`canvas::Item::Repo`). 11: nodes taken off
// the canvas remembered whole (`canvas::Canvas::remembered`: size, content size), not only placed.
// 12: the canvas' selection (`canvas::Canvas::selected`). 13: the tasks' flows on the canvas, each
// in its frame (`canvas::Canvas::flows`). 14: task leads' nodes (`canvas::Item::Lead`).
pub const VERSION: u32 = 14;

/// How long after a change a saved file is written, so a burst of changes writes it once.
pub const SAVE_DELAY: Duration = Duration::from_secs(1);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
// Missing fields take their defaults, so files from older versions still load.
#[serde(default)]
pub struct AppState {
    pub version: u32,
    pub window: Option<WindowState>,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    // Compact sidebar: panels as icons, actions in menus.
    pub sidebar_compact: bool,
    // UI scale; 1 is the default size.
    pub zoom: f32,
    // 0-based index of the shown workspace.
    pub active: usize,
    pub workspaces: Vec<WorkspaceState>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            version: 0,
            window: None,
            sidebar_open: false,
            sidebar_width: 0.,
            sidebar_compact: false,
            zoom: 1.,
            active: 0,
            workspaces: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum WindowMode {
    Windowed,
    Maximized,
    Fullscreen,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WindowState {
    pub mode: WindowMode,
    // The windowed size and position, also for maximized / fullscreen.
    pub bounds: Bounds<Pixels>,
}

impl WindowState {
    pub fn new(bounds: WindowBounds) -> Self {
        let (mode, bounds) = match bounds {
            WindowBounds::Windowed(bounds) => (WindowMode::Windowed, bounds),
            WindowBounds::Maximized(bounds) => (WindowMode::Maximized, bounds),
            WindowBounds::Fullscreen(bounds) => (WindowMode::Fullscreen, bounds),
        };
        Self { mode, bounds }
    }

    pub fn window_bounds(&self) -> WindowBounds {
        match self.mode {
            WindowMode::Windowed => WindowBounds::Windowed(self.bounds),
            WindowMode::Maximized => WindowBounds::Maximized(self.bounds),
            WindowMode::Fullscreen => WindowBounds::Fullscreen(self.bounds),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceState {
    // Given by the user; files from before version 3 get their folder's name on load.
    pub name: String,
    // Folders (usually repos) the workspace groups, in the order added; may be empty.
    pub repos: Vec<PathBuf>,
    // The single folder of files before version 3; moved into `repos` on load.
    #[serde(skip_serializing)]
    pub root: Option<PathBuf>,
    // Whether the sidebar lists its panels.
    pub expanded: bool,
    pub panels: Vec<PanelState>,
    // In order; panels in none of them are hidden. Empty restores as one empty tab.
    pub tabs: Vec<TabState>,
    // 0-based index of the shown tab.
    pub active_tab: usize,
    // The single layout of files before version 7; moved into `tabs` on load.
    #[serde(skip_serializing)]
    pub layout: Option<Layout>,
    pub active_panel: Option<PanelId>,
    // Numbers new terminals' titles, so they keep counting from where they were.
    pub terminal_count: usize,
    // Comments per repo; only reviews with something in them.
    pub reviews: Vec<ReviewState>,
    // Names its own folder in the app's data folder (`Workspace::claude_dir`); given on first
    // save to workspaces from before it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<Uuid>,
    // Its tasks, in the order made; their folders are in its own folder.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tasks: Vec<task::Task>,
    // Keys of the sidebar headings collapsed (`SidebarGroups`' `key`s: `task:<id>`,
    // `repo:<root>`, `worktree:<dir>`, `task:<id>/worktree:<dir>` under a task).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub collapsed: BTreeSet<String>,
    // The PRs and stacks the sidebar's PRs section lists, in the order tracked.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tracked_prs: Vec<tracked_prs::Tracked>,
    // In the session: a workspace opened from this config file, saved in the config's own data
    // folder; only `name` and `expanded` are saved here besides it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub config: Option<PathBuf>,
    // Shown as its canvas instead of its tabs (canvas mode).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub canvas_mode: bool,
    // Its canvas: the camera and the task, agent, panel and PR nodes on it.
    pub canvas: Canvas,
}

/// A workspace tab: its name and the split tree of the panels it shows.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TabState {
    pub name: String,
    pub layout: Option<Layout>,
    // Id of the task whose panels it holds ("Open in tab"); new panels of that task go here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

/// Name of the first tab, and of a workspace's layout from before tabs.
pub const FIRST_TAB: &str = "Tab 1";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ReviewState {
    pub repo: PathBuf,
    pub summary: String,
    pub comments: Vec<Comment>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PanelState {
    // As in the saved layout; restored panels get new ids.
    pub id: PanelId,
    // Kept open but out of the layout (the sidebar lists it to show it again); added later,
    // so missing in older files.
    #[serde(default)]
    pub hidden: bool,
    #[serde(flatten)]
    pub kind: PanelKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum PanelKind {
    Terminal {
        title: String,
        // Folder it started in (e.g. a worktree); `None` (older files) is the workspace root.
        #[serde(default)]
        dir: Option<PathBuf>,
    },
    // A fixed variant rather than a saved command, so the file can't make the app run anything.
    Claude {
        // Claude Code session the panel started; `None` in files from before sessions were saved.
        #[serde(default)]
        session: Option<Uuid>,
        // Whether Claude Code has the session saved, so it can be resumed; set on load.
        #[serde(skip)]
        resume: bool,
        // As for `Terminal`; Claude Code only finds a session to resume in its own folder.
        #[serde(default)]
        dir: Option<PathBuf>,
    },
    Diff {
        repo: PathBuf,
        // Added later, so missing in older files.
        #[serde(default)]
        mode: DiffMode,
    },
    Review {
        repo: PathBuf,
    },
    File {
        path: PathBuf,
        line: Option<u32>,
        // Last highlighted line when it's a range; added later, so it may be missing.
        #[serde(default)]
        last_line: Option<u32>,
    },
    // Shows the app-wide notes (`notes.json`), so nothing to save per panel.
    Notes,
    // Shows the workspace's task with this id (New task's form isn't saved). Not `id`: the
    // panel's own is flattened next to it.
    Task {
        task: String,
    },
    // The diff of the task with this id: its agents' worktrees.
    TaskDiff {
        task: String,
    },
    // The code review of the task with this id: its agents' worktrees' comments.
    TaskReview {
        task: String,
    },
    // The walkthrough of the task with this id (saved with the task).
    Walkthrough {
        task: String,
    },
    // The chain of dependent tasks the task with this id is in (`task::linked_chain`).
    Chain {
        task: String,
    },
    // The workspace's task list; the filter isn't saved.
    Tasks,
    // The GitHub pull request of the branch checked out in `dir` (a worktree).
    PullRequest {
        dir: PathBuf,
    },
    // The overview of the tracked PR or stack with this `Tracked::id` (the sidebar's PRs
    // section); not `id`, as for `Task`.
    TrackedPr {
        row: String,
    },
    // The walkthrough of the tracked PR or stack with this `Tracked::id` (saved with it).
    TrackedWalkthrough {
        row: String,
    },
}

/// `state.json` in the app's data folder; `None` without a home folder.
pub fn default_path() -> Option<PathBuf> {
    Some(crate::paths::app_data_dir()?.join("state.json"))
}

/// Reads the saved state, dropping what can't be restored (folders that are gone). Returns it
/// with a note for each thing dropped or failed; `None` when nothing was saved yet.
pub fn load(path: &Path) -> (Option<AppState>, Vec<String>) {
    let (state, mut notes) = read_versioned::<AppState>(path, VERSION, "the last session");
    let state = state.map(|mut state| {
        notes.extend(prune(&mut state, claude_projects_dir().as_deref()));
        state
    });
    (state, notes)
}

/// Reads JSON file `path`, holding `what` (for notes) in format `version` or older. `None` when
/// it's missing or can't be used, with a note for the latter. A broken or newer file is moved
/// aside, since the next save overwrites it.
pub fn read_versioned<T: DeserializeOwned>(
    path: &Path,
    version: u32,
    what: &str,
) -> (Option<T>, Vec<String>) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return (None, Vec::new()),
        Err(err) => return (None, vec![format!("Couldn't read {what}: {err}")]),
    };
    // Read on its own first: a newer format may not parse as this one.
    #[derive(Deserialize)]
    struct Version {
        #[serde(default)]
        version: u32,
    }
    let file = serde_json::from_str::<Version>(&text).and_then(|file| {
        if file.version > version {
            return Ok(Err(file.version));
        }
        serde_json::from_str::<T>(&text).map(Ok)
    });
    match file {
        Ok(Ok(file)) => (Some(file), Vec::new()),
        Ok(Err(newer)) => {
            let aside = move_aside(path, "newer");
            let note = format!(
                "Couldn't load {what}: saved by a newer Plex (format {newer}, this one reads \
                 {version}); the file was moved to {}",
                aside.display()
            );
            (None, vec![note])
        }
        Err(err) => {
            let aside = move_aside(path, "broken");
            let note = format!(
                "Couldn't read {what} ({err}); the file was moved to {}",
                aside.display()
            );
            (None, vec![note])
        }
    }
}

// Renames `<name>.json` to `<name>.json.<suffix>`, replacing an older one.
fn move_aside(path: &Path, suffix: &str) -> PathBuf {
    let aside = path.with_extension(format!("json.{suffix}"));
    let _ = std::fs::rename(path, &aside);
    aside
}

/// Writes `json` to `path` atomically (temp file + rename), so a crash mid-write leaves the
/// previous state intact.
pub fn save(path: &Path, json: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)
}

/// A JSON file an entity is saved to (see `Saved`).
pub struct JsonFile {
    path: PathBuf,
    // What was last written (or read), so unchanged contents aren't written again.
    last_saved: Option<String>,
    // A debounced save is scheduled.
    pending: bool,
}

impl JsonFile {
    /// `path`, whose contents are `last_saved` if known (as just read).
    pub fn new(path: PathBuf, last_saved: Option<String>) -> Self {
        Self {
            path,
            last_saved,
            pending: false,
        }
    }
}

/// Emitted by a saved entity without a status bar of its own when writing its file failed;
/// `main` shows it.
pub struct SaveFailed(pub String);

/// An entity saved to a `JsonFile`: in the background shortly after changes and on quit,
/// skipped when unchanged.
pub trait Saved: Sized + 'static {
    /// Its file; `None` (tests, no home folder) saves nothing.
    fn file(&mut self) -> Option<&mut JsonFile>;

    fn to_json(&self, cx: &App) -> serde_json::Result<String>;

    /// Reports a failed write; the file is written again on the next change.
    fn save_failed(&mut self, err: String, cx: &mut Context<Self>);

    /// Saves after `SAVE_DELAY`, once for any number of calls in between.
    fn schedule_save(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.file() else {
            return;
        };
        if file.pending {
            return;
        }
        file.pending = true;
        // Detached rather than kept in a field: clearing that field from inside the task would
        // drop, and so cancel, the task itself.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_DELAY).await;
            let save = this.update(cx, |this, cx| {
                if let Some(file) = this.file() {
                    file.pending = false;
                }
                this.save(cx)
            });
            if let Ok(Some(save)) = save {
                save.await;
            }
        })
        .detach();
    }

    /// Writes the file in the background if its contents changed since the last write. The
    /// task is the write itself: on quit gpui waits only for background tasks.
    fn save(&mut self, cx: &mut Context<Self>) -> Option<Task<()>> {
        self.file()?;
        let json = match self.to_json(cx) {
            Ok(json) => json,
            Err(err) => {
                self.save_failed(err.to_string(), cx);
                return None;
            }
        };
        let file = self.file()?;
        if file.last_saved.as_ref() == Some(&json) {
            return None;
        }
        file.last_saved = Some(json.clone());
        let path = file.path.clone();
        let (done, result) = futures::channel::oneshot::channel();
        let write = cx.background_spawn(async move {
            let _ = done.send(save(&path, &json));
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Err(err)) = result.await {
                let _ = this.update(cx, |this, cx| {
                    if let Some(file) = this.file() {
                        file.last_saved = None;
                    }
                    this.save_failed(err.to_string(), cx);
                });
            }
        })
        .detach();
        Some(write)
    }

    /// Writes unsaved changes when the app quits, before it exits.
    fn save_on_quit(cx: &mut Context<Self>) {
        cx.on_app_quit(|this, cx| {
            let save = this.save(cx);
            async move {
                if let Some(save) = save {
                    save.await;
                }
            }
        })
        .detach();
    }
}

// Drops repos, panels and reviews whose folder is gone (workspaces stay, if empty); the file is untrusted, so the
// others are canonicalized. Dropped panels' layout leaves are dropped on restore. Marks Claude
// panels whose session is in `claude_projects` to be resumed.
fn prune(state: &mut AppState, claude_projects: Option<&Path>) -> Vec<String> {
    let mut notes = Vec::new();
    for workspace in &mut state.workspaces {
        if let Some(root) = workspace.root.take()
            && workspace.repos.is_empty()
        {
            if workspace.name.is_empty()
                && let Some(name) = root.file_name()
            {
                workspace.name = name.to_string_lossy().into_owned();
            }
            workspace.repos.push(root);
        }
        if let Some(layout) = workspace.layout.take()
            && workspace.tabs.is_empty()
        {
            workspace.tabs.push(TabState {
                name: FIRST_TAB.to_string(),
                layout: Some(layout),
                task: None,
            });
        }
        workspace.repos.retain_mut(|repo| {
            let kept = canonical_dir(repo);
            if !kept {
                notes.push(format!("Folder {} is gone; not restored", repo.display()));
            }
            kept
        });
        workspace.panels.retain_mut(|panel| match &mut panel.kind {
            PanelKind::Diff { repo, .. }
            | PanelKind::Review { repo }
            | PanelKind::PullRequest { dir: repo } => {
                let kept = canonical_dir(repo);
                if !kept {
                    notes.push(format!(
                        "Folder {} is gone; its panel was not restored",
                        repo.display()
                    ));
                }
                kept
            }
            PanelKind::File { path, .. } => {
                let kept = path.canonicalize().is_ok_and(|canonical| {
                    *path = canonical;
                    path.is_file()
                });
                if !kept {
                    notes.push(format!(
                        "File {} is gone; its preview was not restored",
                        path.display()
                    ));
                }
                kept
            }
            PanelKind::Terminal { dir, .. } | PanelKind::Claude { dir, .. } => {
                // A removed worktree: the panel still opens, in the workspace's first folder.
                if let Some(folder) = dir
                    && !canonical_dir(folder)
                {
                    notes.push(format!(
                        "Folder {} is gone; its terminal starts in the workspace's first folder",
                        folder.display()
                    ));
                    *dir = None;
                }
                if let PanelKind::Claude {
                    session: Some(session),
                    resume,
                    ..
                } = &mut panel.kind
                {
                    *resume = claude_projects.is_some_and(|dir| session_exists(dir, *session));
                }
                true
            }
            PanelKind::Notes | PanelKind::Tasks => true,
            PanelKind::Task { task: id }
            | PanelKind::TaskDiff { task: id }
            | PanelKind::TaskReview { task: id }
            | PanelKind::Walkthrough { task: id }
            | PanelKind::Chain { task: id } => {
                let kept = workspace.tasks.iter().any(|task| task.id == *id);
                if !kept {
                    notes.push(format!("Task {id} is gone; its panel was not restored"));
                }
                kept
            }
            PanelKind::TrackedPr { row: id } | PanelKind::TrackedWalkthrough { row: id } => {
                let kept = workspace.tracked_prs.iter().any(|row| row.id() == *id);
                if !kept {
                    notes.push(format!("PR {id} isn't tracked; its panel was not restored"));
                }
                kept
            }
        });
        workspace.reviews.retain_mut(|review| {
            let kept = canonical_dir(&mut review.repo);
            if !kept {
                notes.push(format!(
                    "Folder {} is gone; its {} review comments were not restored",
                    review.repo.display(),
                    review.comments.len()
                ));
            }
            kept
        });
    }
    notes
}

/// Where Claude Code keeps sessions: `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`.
pub fn claude_projects_dir() -> Option<PathBuf> {
    let config = std::env::var_os("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .or_else(|| Some(crate::paths::home_dir()?.join(".claude")))?;
    Some(config.join("projects"))
}

/// Whether Claude Code saved session `id`: `<project folder>/<id>.jsonl`. Any project folder
/// counts, so this doesn't depend on how Claude Code names them. A session is only saved once
/// something was sent in it; resuming one that isn't fails. Does IO.
pub fn session_exists(projects: &Path, id: Uuid) -> bool {
    let Ok(dirs) = std::fs::read_dir(projects) else {
        return false;
    };
    let file = format!("{id}.jsonl");
    dirs.flatten().any(|dir| dir.path().join(&file).is_file())
}

/// Where Claude Code saves session `id` of a Claude run in folder `dir`.
pub fn session_file(projects: &Path, dir: &Path, id: Uuid) -> PathBuf {
    projects
        .join(project_folder(dir))
        .join(format!("{id}.jsonl"))
}

/// The Claude session last saved for folder `dir` (as `claude --continue` would pick): the
/// newest `<id>.jsonl` in its project folder. `None` without one. Does IO.
pub fn latest_session(projects: &Path, dir: &Path) -> Option<Uuid> {
    let entries = std::fs::read_dir(projects.join(project_folder(dir))).ok()?;
    entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension()? != "jsonl" {
                return None;
            }
            let id = Uuid::parse_str(path.file_stem()?.to_str()?).ok()?;
            Some((entry.metadata().ok()?.modified().ok()?, id))
        })
        .max()
        .map(|(_, id)| id)
}

// Claude Code's folder for `dir` in its projects folder: the path with every character but
// ASCII letters and digits made `-` (`/Users/me/.plex` is `-Users-me--plex`).
fn project_folder(dir: &Path) -> String {
    let path = dir.to_string_lossy();
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

// Replaces `path` with its canonical form; false when it isn't a folder (anymore).
fn canonical_dir(path: &mut PathBuf) -> bool {
    match path.canonicalize() {
        Ok(canonical) if canonical.is_dir() => {
            *path = canonical;
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Item;
    use crate::task::Task;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("plex-state-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    fn workspace(root: &Path, panels: Vec<PanelState>) -> WorkspaceState {
        WorkspaceState {
            name: "ws".into(),
            repos: vec![root.to_path_buf()],
            root: None,
            expanded: true,
            panels,
            tabs: vec![TabState {
                name: FIRST_TAB.into(),
                layout: Some(Layout::Panel(1)),
                task: None,
            }],
            active_tab: 0,
            layout: None,
            active_panel: Some(1),
            terminal_count: 1,
            reviews: Vec::new(),
            id: None,
            tasks: Vec::new(),
            collapsed: BTreeSet::new(),
            tracked_prs: Vec::new(),
            config: None,
            canvas_mode: false,
            canvas: Canvas::default(),
        }
    }

    #[test]
    fn save_then_load_round_trips() {
        let dir = temp_dir("round-trip");
        let path = dir.join("nested/state.json");
        let mut state = AppState {
            version: VERSION,
            window: Some(WindowState::new(WindowBounds::Maximized(Bounds::default()))),
            sidebar_open: true,
            sidebar_width: 250.,
            sidebar_compact: true,
            zoom: 1.5,
            active: 0,
            workspaces: vec![workspace(
                &dir,
                vec![
                    PanelState {
                        id: 1,
                        hidden: false,
                        kind: PanelKind::Claude {
                            session: Some(Uuid::new_v4()),
                            resume: false,
                            dir: Some(dir.clone()),
                        },
                    },
                    PanelState {
                        id: 2,
                        hidden: true,
                        kind: PanelKind::Diff {
                            repo: dir.clone(),
                            mode: DiffMode::Branch,
                        },
                    },
                ],
            )],
        };
        state.workspaces[0].id = Some(Uuid::new_v4());
        state.workspaces[0].tabs.push(TabState {
            name: "Review".into(),
            layout: None,
            task: Some("PROJ-1".into()),
        });
        state.workspaces[0].active_tab = 1;
        state.workspaces[0].tasks = vec![Task {
            id: "PROJ-1".into(),
            title: "Add dark mode".into(),
            summary: "Add dark mode\nto settings".into(),
            links: vec!["https://jira/PROJ-1".into()],
            files: vec!["spec.md".into()],
            lead: Some(Uuid::new_v4()),
            plan: Some(crate::task_mcp::Plan {
                agents: vec![crate::task_mcp::PlanAgent {
                    repo: "ui".into(),
                    name: "toggle".into(),
                    prompt: "Add the toggle".into(),
                }],
                note: String::new(),
            }),
            agents: vec![crate::task::TaskAgent {
                name: "api".into(),
                repo: dir.clone(),
                branch: "PROJ-1/api".into(),
                worktree: dir.join(".claude/worktrees/PROJ-1-api"),
                session: Some(Uuid::new_v4()),
                work_summary: "Added the endpoint".into(),
                last_message: "Rename it".into(),
                stack: Some(crate::stack::Stack::new("main", "PROJ-1/api")),
                base: Some(crate::task::AgentBase {
                    task: "PROJ-0".into(),
                    branch: "PROJ-0/api".into(),
                }),
                chain_linked: true,
            }],
            done: true,
            paused: false,
            stage: crate::task::Stage::Todo,
            work_summary: "Dark mode works".into(),
            walkthrough: Some(crate::task_mcp::Walkthrough {
                title: "The toggle".into(),
                steps: vec![crate::task_mcp::Step {
                    title: "Route".into(),
                    agent: "api".into(),
                    repo: String::new(),
                    file: "src/routes.rs".into(),
                    lines: [3, 9],
                    explanation: "**New** route".into(),
                    hash: Some(42),
                    error: None,
                }],
            }),
            walkthrough_page: 1,
            auto: true,
            prs: vec![crate::task::TaskPr {
                repo: "me/ui".into(),
                number: 7,
                url: "https://github.com/me/ui/pull/7".into(),
                branch: "feat/login".into(),
                local: dir.clone(),
                below: Some("main-ish".into()),
            }],
            depends_on: vec!["PROJ-0".into()],
            lead_done: true,
            chained: true,
            archived: true,
            start_error: None,
        }];
        state.workspaces[0].panels.push(PanelState {
            id: 3,
            hidden: true,
            kind: PanelKind::Task {
                task: "PROJ-1".into(),
            },
        });
        state.workspaces[0].panels.push(PanelState {
            id: 4,
            hidden: true,
            kind: PanelKind::Walkthrough {
                task: "PROJ-1".into(),
            },
        });
        state.workspaces[0].panels.push(PanelState {
            id: 5,
            hidden: false,
            kind: PanelKind::Chain {
                task: "PROJ-1".into(),
            },
        });
        // A workspace linked to a config file saves only the link.
        state.workspaces.push(WorkspaceState {
            name: "linked".into(),
            config: Some(dir.join("x.plex.json")),
            ..WorkspaceState::default()
        });
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (loaded, notes) = load(&path);
        assert_eq!(loaded, Some(state));
        assert!(notes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn newer_version_is_moved_aside() {
        let dir = temp_dir("newer");
        let path = dir.join("state.json");
        let newer = format!(
            r#"{{"version": {}, "workspaces": "a new format"}}"#,
            VERSION + 1
        );
        std::fs::write(&path, newer).unwrap();
        let (state, notes) = load(&path);
        assert_eq!(state, None);
        assert!(notes[0].contains("newer"), "{notes:?}");
        assert!(!path.exists());
        assert!(dir.join("state.json.newer").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn file_without_version_loads() {
        let dir = temp_dir("unversioned");
        let path = dir.join("state.json");
        std::fs::write(&path, r#"{"sidebar_open": true}"#).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty());
        assert_eq!(
            state.map(|state| (state.version, state.sidebar_open)),
            Some((0, true))
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn collapsed_headings_load_from_files_without_them() {
        let old: WorkspaceState = serde_json::from_str(r#"{"name": "w"}"#).unwrap();
        assert!(old.collapsed.is_empty());
        // Nothing collapsed isn't written; something is, and reads back.
        assert!(!serde_json::to_string(&old).unwrap().contains("collapsed"));
        let state = WorkspaceState {
            collapsed: ["task:T-1".to_string()].into(),
            ..old
        };
        let json = serde_json::to_string(&state).unwrap();
        let read: WorkspaceState = serde_json::from_str(&json).unwrap();
        assert_eq!(read.collapsed, state.collapsed);
    }

    #[test]
    fn tracked_prs_load_from_files_without_them() {
        let old: WorkspaceState = serde_json::from_str(r#"{"name": "w"}"#).unwrap();
        assert!(old.tracked_prs.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("tracked_prs"));
        let pr = tracked_prs::TrackedPr {
            repo: "me/plex".into(),
            number: 7,
            branch: "feat".into(),
            base: "main".into(),
            ..Default::default()
        };
        let state = WorkspaceState {
            tracked_prs: vec![tracked_prs::Tracked {
                prs: vec![pr],
                agent: Some(PathBuf::from("/wt")),
                walkthrough: Some(crate::task_mcp::Walkthrough {
                    title: "The flow".into(),
                    steps: Vec::new(),
                }),
                walkthrough_page: 1,
            }],
            ..old
        };
        let json = serde_json::to_string(&state).unwrap();
        let read: WorkspaceState = serde_json::from_str(&json).unwrap();
        assert_eq!(read.tracked_prs, state.tracked_prs);
        // A row saved before agents and walkthroughs were: none.
        let row: tracked_prs::Tracked = serde_json::from_str(r#"{"prs": []}"#).unwrap();
        assert_eq!(row.agent, None);
        assert_eq!((row.walkthrough, row.walkthrough_page), (None, 0));
        // Its panels too.
        let panel: PanelState =
            serde_json::from_str(r#"{"id": 3, "kind": "tracked_pr", "row": "/r#1"}"#).unwrap();
        assert_eq!(panel.kind, PanelKind::TrackedPr { row: "/r#1".into() });
    }

    #[test]
    fn claude_session_is_resumed_only_if_saved() {
        let dir = temp_dir("sessions");
        let projects = dir.join("projects");
        std::fs::create_dir_all(projects.join("-some-project")).unwrap();
        let (saved, unsent) = (Uuid::new_v4(), Uuid::new_v4());
        std::fs::write(projects.join(format!("-some-project/{saved}.jsonl")), "").unwrap();
        let claude = |id, session| PanelState {
            id,
            hidden: false,
            kind: PanelKind::Claude {
                session,
                resume: false,
                dir: None,
            },
        };
        let mut state = AppState {
            workspaces: vec![workspace(
                &dir,
                vec![
                    claude(1, Some(saved)),
                    claude(2, Some(unsent)),
                    claude(3, None),
                ],
            )],
            ..Default::default()
        };
        prune(&mut state, Some(&projects));
        let resumed: Vec<bool> = state.workspaces[0]
            .panels
            .iter()
            .map(|panel| matches!(panel.kind, PanelKind::Claude { resume: true, .. }))
            .collect();
        assert_eq!(resumed, vec![true, false, false]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tab_without_task_loads() {
        let tab: TabState = serde_json::from_str(r#"{"name": "Tab 1", "layout": null}"#).unwrap();
        assert_eq!(tab.task, None);
        // Not written when there's none, so files stay as before.
        assert!(!serde_json::to_string(&tab).unwrap().contains("task"));
    }

    #[test]
    fn claude_panel_without_session_loads() {
        let panel: PanelState = serde_json::from_str(r#"{"id": 1, "kind": "claude"}"#).unwrap();
        let kind = PanelKind::Claude {
            session: None,
            resume: false,
            dir: None,
        };
        assert_eq!(panel.kind, kind);
    }

    #[test]
    fn file_panel_without_last_line_loads() {
        let json = r#"{"id": 1, "kind": "file", "path": "/a.rs", "line": 3}"#;
        let panel: PanelState = serde_json::from_str(json).unwrap();
        let kind = PanelKind::File {
            path: PathBuf::from("/a.rs"),
            line: Some(3),
            last_line: None,
        };
        assert_eq!(panel.kind, kind);
    }

    #[test]
    fn diff_panel_without_mode_loads() {
        let json = r#"{"id": 1, "kind": "diff", "repo": "/repo"}"#;
        let panel: PanelState = serde_json::from_str(json).unwrap();
        let kind = PanelKind::Diff {
            repo: PathBuf::from("/repo"),
            mode: DiffMode::Uncommitted,
        };
        assert_eq!(panel.kind, kind);
    }

    #[test]
    fn notes_panel_loads() {
        let panel: PanelState = serde_json::from_str(r#"{"id": 1, "kind": "notes"}"#).unwrap();
        assert_eq!(panel.kind, PanelKind::Notes);
    }

    #[test]
    fn missing_file_is_no_state() {
        let dir = temp_dir("missing");
        assert_eq!(load(&dir.join("state.json")), (None, Vec::new()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn broken_file_is_moved_aside() {
        let dir = temp_dir("broken");
        let path = dir.join("state.json");
        std::fs::write(&path, "{ not json").unwrap();
        let (state, notes) = load(&path);
        assert_eq!(state, None);
        assert_eq!(notes.len(), 1);
        assert!(!path.exists());
        assert!(dir.join("state.json.broken").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gone_folders_are_dropped() {
        let dir = temp_dir("gone");
        let gone = dir.join("gone");
        let mut kept = workspace(
            &dir,
            vec![
                PanelState {
                    id: 1,
                    hidden: false,
                    kind: PanelKind::Review { repo: gone.clone() },
                },
                PanelState {
                    id: 2,
                    hidden: false,
                    kind: PanelKind::Diff {
                        repo: dir.join("..").join(dir.file_name().unwrap()),
                        mode: DiffMode::Uncommitted,
                    },
                },
            ],
        );
        kept.reviews = vec![
            ReviewState {
                repo: gone.clone(),
                ..Default::default()
            },
            ReviewState {
                repo: dir.clone(),
                ..Default::default()
            },
        ];
        let mut state = AppState {
            active: 1,
            workspaces: vec![workspace(&gone, Vec::new()), kept],
            ..Default::default()
        };
        let notes = prune(&mut state, None);
        assert_eq!(notes.len(), 3);
        // A workspace whose folders are all gone stays, empty.
        assert_eq!(state.workspaces.len(), 2);
        assert!(state.workspaces[0].repos.is_empty());
        let workspace = &state.workspaces[1];
        assert_eq!(workspace.repos, std::slice::from_ref(&dir));
        assert_eq!(workspace.panels.len(), 1);
        assert_eq!(
            workspace.panels[0].kind,
            PanelKind::Diff {
                repo: dir.clone(),
                mode: DiffMode::Uncommitted,
            }
        );
        assert_eq!(workspace.reviews.len(), 1);
        assert_eq!(workspace.reviews[0].repo, dir);
        assert_eq!(state.active, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn terminal_in_gone_folder_starts_in_root() {
        let dir = temp_dir("gone-worktree");
        let gone = dir.join("worktree");
        let terminal = |dir| PanelKind::Terminal {
            title: "Terminal 1".into(),
            dir,
        };
        let mut state = AppState {
            workspaces: vec![workspace(
                &dir,
                vec![
                    PanelState {
                        id: 1,
                        hidden: false,
                        kind: terminal(Some(gone)),
                    },
                    PanelState {
                        id: 2,
                        hidden: false,
                        kind: terminal(Some(dir.clone())),
                    },
                ],
            )],
            ..Default::default()
        };
        let notes = prune(&mut state, None);
        assert_eq!(notes.len(), 1);
        let kinds: Vec<_> = state.workspaces[0]
            .panels
            .iter()
            .map(|panel| panel.kind.clone())
            .collect();
        assert_eq!(kinds, [terminal(None), terminal(Some(dir.clone()))]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_canvas_from_before_pr_nodes_loads_and_pr_nodes_are_saved() {
        let dir = temp_dir("canvas-pr");
        let path = dir.join("state.json");
        let old = r#"{"version": 8, "workspaces": [{"canvas_mode": true,
            "canvas": {"nodes": [{"item": {"kind": "task", "id": "t"}, "x": 1, "y": 2}]}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let mut state = state.unwrap();
        let canvas = &mut state.workspaces[0].canvas;
        assert_eq!(canvas.nodes[0].item, Item::Task { id: "t".into() });
        let pr = Item::Pr {
            repo: PathBuf::from("/repo"),
            branch: "feat".into(),
        };
        canvas.add(pr.clone(), None, Some((5., 6.)), (0., 0.));
        // As the app saves it: in this version's format.
        state.version = VERSION;
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (saved, _) = load(&path);
        let saved = saved.unwrap();
        assert_eq!(saved.version, VERSION);
        assert!(saved.workspaces[0].canvas.contains(&pr));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_canvas_from_before_repo_nodes_loads_and_repo_nodes_are_saved() {
        let dir = temp_dir("canvas-repo");
        let path = dir.join("state.json");
        let old = r#"{"version": 9, "workspaces": [{"canvas_mode": true,
            "canvas": {"nodes": [{"item": {"kind": "pr", "repo": "/repo", "branch": "b"},
            "x": 1, "y": 2}]}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let mut state = state.unwrap();
        let canvas = &mut state.workspaces[0].canvas;
        assert_eq!(canvas.nodes.len(), 1);
        let repo = Item::Repo {
            path: PathBuf::from("/repo"),
        };
        canvas.add(repo.clone(), None, Some((5., 6.)), (0., 0.));
        state.version = VERSION;
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (saved, _) = load(&path);
        let saved = saved.unwrap();
        let node = saved.workspaces[0].canvas.node(&repo).unwrap();
        assert_eq!((node.x, node.y), (5., 6.));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remembered_places_from_before_load_and_remembered_sizes_are_saved() {
        let dir = temp_dir("canvas-remembered");
        let path = dir.join("state.json");
        let old = r#"{"version": 10, "workspaces": [{"canvas_mode": true,
            "canvas": {"remembered": [[{"kind": "task", "id": "t"}, 3, 4]]}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let mut state = state.unwrap();
        let canvas = &mut state.workspaces[0].canvas;
        let task = Item::Task { id: "t".into() };
        // Back at its old place, at its kind's size and 100%.
        canvas.add(task.clone(), None, None, (0., 0.));
        let node = canvas.node(&task).unwrap().clone();
        assert_eq!((node.x, node.y, node.size, node.scale), (3., 4., None, 1.));

        canvas.set_scale(&task, 1.5);
        canvas.remove(&task);
        state.version = VERSION;
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (saved, _) = load(&path);
        let mut saved = saved.unwrap();
        let canvas = &mut saved.workspaces[0].canvas;
        canvas.add(task.clone(), None, None, (0., 0.));
        assert_eq!(canvas.node(&task).unwrap().scale, 1.5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_canvas_from_before_its_selection_loads_and_its_selection_is_saved() {
        let dir = temp_dir("canvas-selected");
        let path = dir.join("state.json");
        let old = r#"{"version": 11, "workspaces": [{"canvas_mode": true,
            "canvas": {"nodes": [{"item": {"kind": "task", "id": "t"}, "x": 1, "y": 2}]}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let mut state = state.unwrap();
        assert!(state.workspaces[0].canvas.selected.is_empty());

        let task = Item::Task { id: "t".into() };
        state.workspaces[0].canvas.selected = vec![task.clone()];
        state.version = VERSION;
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (saved, _) = load(&path);
        assert_eq!(saved.unwrap().workspaces[0].canvas.selected, [task]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_canvas_from_before_lead_nodes_loads_and_lead_nodes_are_saved() {
        let dir = temp_dir("canvas-lead");
        let path = dir.join("state.json");
        let old = r#"{"version": 13, "workspaces": [{"canvas_mode": true,
            "canvas": {"nodes": [{"item": {"kind": "task", "id": "t"}, "x": 1, "y": 2}],
            "flows": [{"task": "t", "items": []}]}}]}"#;
        std::fs::write(&path, old).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let mut state = state.unwrap();

        let (task, lead) = (
            Item::Task { id: "t".into() },
            Item::Lead { task: "t".into() },
        );
        let canvas = &mut state.workspaces[0].canvas;
        canvas.join_flow("t", lead.clone(), task.clone());
        state.version = VERSION;
        save(&path, &serde_json::to_string(&state).unwrap()).unwrap();
        let (saved, _) = load(&path);
        let saved = saved.unwrap();
        let canvas = &saved.workspaces[0].canvas;
        assert_eq!(canvas.node(&lead).unwrap().parent, Some(task));
        assert_eq!(canvas.flow("t").unwrap().items, [lead]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn layout_from_before_tabs_loads_as_the_first_tab() {
        let dir = temp_dir("tabs");
        let path = dir.join("state.json");
        let json = r#"{"version": 6, "workspaces": [{"layout": {"Panel": 1}}, {}]}"#;
        std::fs::write(&path, json).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let workspaces = state.unwrap().workspaces;
        let first = &workspaces[0];
        assert_eq!(
            first.tabs,
            [TabState {
                name: "Tab 1".into(),
                layout: Some(Layout::Panel(1)),
                task: None,
            }]
        );
        assert_eq!((first.layout.as_ref(), first.active_tab), (None, 0));
        // Without a layout there's nothing to move; the workspace gets an empty tab.
        assert!(workspaces[1].tabs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspace_with_root_loads_as_one_repo() {
        let dir = temp_dir("root");
        let path = dir.join("state.json");
        let json = format!(
            r#"{{"version": 2, "workspaces": [{{"root": "{}"}}]}}"#,
            dir.display()
        );
        std::fs::write(&path, json).unwrap();
        let (state, notes) = load(&path);
        assert!(notes.is_empty(), "{notes:?}");
        let workspace = &state.unwrap().workspaces[0];
        assert_eq!(workspace.repos, std::slice::from_ref(&dir));
        assert_eq!(workspace.root, None);
        // Named after its folder, as it was shown before workspaces had names.
        assert_eq!(workspace.name, dir.file_name().unwrap().to_str().unwrap());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn latest_session_of_a_folder_is_its_newest_transcript() {
        let projects = temp_dir("latest-session");
        let dir = Path::new("/Users/me/.plex/tasks/t-1");
        let folder = projects.join("-Users-me--plex-tasks-t-1");
        std::fs::create_dir_all(folder.join("some-subfolder")).unwrap();
        assert_eq!(latest_session(&projects, dir), None);
        let (old, new) = (Uuid::new_v4(), Uuid::new_v4());
        std::fs::write(folder.join(format!("{old}.jsonl")), "").unwrap();
        // Modification times can be coarse; make the second clearly newer.
        std::thread::sleep(Duration::from_millis(1100));
        std::fs::write(folder.join(format!("{new}.jsonl")), "").unwrap();
        std::fs::write(folder.join("notes.jsonl"), "").unwrap();
        assert_eq!(latest_session(&projects, dir), Some(new));
        let _ = std::fs::remove_dir_all(&projects);
    }

    #[test]
    fn panels_of_unknown_tasks_are_dropped() {
        let dir = temp_dir("gone-task");
        let task_panel = |id: usize, task: &str| PanelState {
            id,
            hidden: false,
            kind: PanelKind::Task { task: task.into() },
        };
        let mut workspace = workspace(&dir, vec![task_panel(1, "a"), task_panel(2, "b")]);
        workspace.tasks = vec![Task {
            id: "a".into(),
            ..Task::default()
        }];
        let mut state = AppState {
            workspaces: vec![workspace],
            ..Default::default()
        };
        let notes = prune(&mut state, None);
        assert_eq!(notes, ["Task b is gone; its panel was not restored"]);
        assert_eq!(state.workspaces[0].panels, [task_panel(1, "a")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gone_repos_are_dropped_from_their_workspace() {
        let dir = temp_dir("gone-repo");
        let other = dir.join("other");
        std::fs::create_dir_all(&other).unwrap();
        let mut group = workspace(&dir, Vec::new());
        group.repos = vec![dir.join("gone"), other.clone(), dir.clone()];
        let mut state = AppState {
            active: 1,
            workspaces: vec![workspace(&dir.join("gone-too"), Vec::new()), group],
            ..Default::default()
        };
        let notes = prune(&mut state, None);
        assert_eq!(notes.len(), 2, "{notes:?}");
        assert_eq!(state.workspaces.len(), 2);
        assert!(state.workspaces[0].repos.is_empty());
        assert_eq!(state.workspaces[1].repos, [other, dir.clone()]);
        assert_eq!(state.active, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
