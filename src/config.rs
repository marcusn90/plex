//! Workspace config files (`<name>.plex.json`, docs/WORKSPACE_CONFIG.md): one workspace the user
//! describes (id, repos, starting panels), saved by Plex in `<data_dir>/ws-<id>/`. No gpui.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::DiffMode;
use crate::layout::{Layout, MAIN_STACK_MIN_PANELS};
use crate::state::{FIRST_TAB, PanelKind, PanelState, TabState, WorkspaceState};

/// Format of config files; bump it on a change older versions can't read.
pub const VERSION: u32 = 1;

/// Longest allowed workspace id.
const MAX_ID_LEN: usize = 40;
/// Longest name part of a generated id, which adds `-` and 4 random characters.
const MAX_SLUG_LEN: usize = 30;
/// Data dir of a config that doesn't name one.
const DEFAULT_DATA_DIR: &str = ".plex";

// The file as written. Unknown fields are errors, so a typo isn't silently ignored.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ConfigFile {
    // Checked before the rest is parsed; here so it isn't an unknown field.
    version: u32,
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    repos: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    panels: Vec<PanelConfig>,
    #[serde(default)]
    layout: LayoutPreset,
}

// A starting panel; `repo` is one of `repos` as written, the first by default. Fixed kinds and
// no command fields, so a shared config can't make Plex run anything.
#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PanelConfig {
    Terminal {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    Claude {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    Diff {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        #[serde(default)]
        mode: DiffMode,
    },
    Review {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    Notes,
    File {
        #[serde(skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
        // Relative to the repo, and must stay inside it.
        path: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        line: Option<u32>,
    },
}

impl PanelConfig {
    // The repo it's in, as written; `None` for the first repo (or none, for notes).
    fn repo(&self) -> Option<&String> {
        match self {
            PanelConfig::Terminal { repo }
            | PanelConfig::Claude { repo }
            | PanelConfig::Diff { repo, .. }
            | PanelConfig::Review { repo }
            | PanelConfig::File { repo, .. } => repo.as_ref(),
            PanelConfig::Notes => None,
        }
    }
}

/// How the starting panels are arranged.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LayoutPreset {
    #[default]
    Columns,
    MainStack,
}

/// A loaded config, with its paths resolved and checked.
#[derive(Debug, PartialEq)]
pub struct Config {
    /// The config file, canonical.
    pub path: PathBuf,
    pub id: String,
    pub name: String,
    /// Canonical folders that exist; the others were dropped with a warning.
    pub repos: Vec<PathBuf>,
    /// `<data_dir>/ws-<id>`, where this workspace's state and agent status files go.
    pub workspace_dir: PathBuf,
    /// `data_dir` itself, created (with a `.gitignore`) on open.
    pub data_dir: PathBuf,
    pub panels: Vec<PanelKind>,
    pub layout: LayoutPreset,
}

/// Reads and checks the config at `path`. Returns it with a warning per repo or panel that
/// can't be used; an error when the file can't be used at all. Never changes the file.
pub fn load(path: &Path) -> Result<(Config, Vec<String>), String> {
    let path = path
        .canonicalize()
        .map_err(|err| format!("Can't open config {}: {err}", path.display()))?;
    let text = std::fs::read_to_string(&path)
        .map_err(|err| format!("Can't read config {}: {err}", path.display()))?;
    parse(&path, &text).map_err(|err| format!("Config {}: {err}", path.display()))
}

// `path` is canonical; relative paths in `text` are resolved against its folder.
fn parse(path: &Path, text: &str) -> Result<(Config, Vec<String>), String> {
    // Read on its own first: a newer format may not parse as this one.
    #[derive(Deserialize)]
    struct Version {
        version: Option<u32>,
    }
    let version = serde_json::from_str::<Version>(text)
        .map_err(|err| err.to_string())?
        .version
        .ok_or("missing \"version\"")?;
    if version > VERSION {
        return Err(format!(
            "made for a newer Plex (format {version}, this one reads {VERSION})"
        ));
    }
    let file: ConfigFile = serde_json::from_str(text).map_err(|err| err.to_string())?;
    check_id(&file.id)?;
    let dir = path.parent().ok_or("has no folder")?;
    let data_dir = check_data_dir(dir, file.data_dir.as_deref().unwrap_or(DEFAULT_DATA_DIR))?;

    let mut warnings = Vec::new();
    // As written -> resolved; `None` when it isn't a folder (its panels are skipped).
    let mut repos: Vec<(String, Option<PathBuf>)> = Vec::new();
    for written in &file.repos {
        let resolved = resolve(dir, written)
            .canonicalize()
            .ok()
            .filter(|path| path.is_dir());
        if resolved.is_none() {
            warnings.push(format!("Repo {written} isn't a folder; skipped"));
        }
        repos.push((written.clone(), resolved));
    }

    let mut panels = Vec::new();
    for panel in file.panels {
        let repo = |written: &Option<String>| -> Result<Option<PathBuf>, String> {
            let found = match written {
                Some(written) => repos.iter().find(|(repo, _)| repo == written),
                None => repos.first(),
            };
            match found {
                Some((_, resolved)) => Ok(resolved.clone()),
                None => Err(format!(
                    "panel repo \"{}\" isn't one of \"repos\"",
                    written.as_deref().unwrap_or_default()
                )),
            }
        };
        let kind = match &panel {
            PanelConfig::Terminal { repo: written } => {
                repo(written)?.map(|dir| PanelKind::Terminal {
                    title: String::new(),
                    dir: Some(dir),
                })
            }
            PanelConfig::Claude { repo: written } => repo(written)?.map(|dir| PanelKind::Claude {
                session: None,
                resume: false,
                dir: Some(dir),
            }),
            PanelConfig::Diff {
                repo: written,
                mode,
            } => repo(written)?.map(|repo| PanelKind::Diff {
                repo,
                mode: mode.clone(),
            }),
            PanelConfig::Review { repo: written } => {
                repo(written)?.map(|repo| PanelKind::Review { repo })
            }
            PanelConfig::Notes => Some(PanelKind::Notes),
            PanelConfig::File {
                repo: written,
                path,
                line,
            } => match repo(written)? {
                Some(repo) => match file_in(&repo, path) {
                    Some(path) => Some(PanelKind::File {
                        path,
                        line: *line,
                        last_line: None,
                    }),
                    None => {
                        warnings.push(format!("File {path} isn't a file in its repo; skipped"));
                        None
                    }
                },
                None => None,
            },
        };
        panels.extend(kind);
    }

    let name = file.name.unwrap_or_else(|| default_name(path));
    let config = Config {
        path: path.to_path_buf(),
        workspace_dir: data_dir.join(format!("ws-{}", file.id)),
        id: file.id,
        name,
        repos: repos
            .into_iter()
            .filter_map(|(_, resolved)| resolved)
            .collect(),
        data_dir,
        panels,
        layout: file.layout,
    };
    Ok((config, warnings))
}

/// The config file's name without `.plex.json` (or `.json`): the workspace name by default.
pub fn default_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let stem = name
        .strip_suffix(".plex.json")
        .or_else(|| name.strip_suffix(".json"))
        .unwrap_or(&name);
    stem.to_string()
}

// The id names the folder `ws-<id>`, so it must be one plain path component: no `/`, `.`,
// `..`, hidden or empty names. Lowercase only, since macOS file systems ignore case by default.
fn check_id(id: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_';
    let starts_well = id
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    if id.len() > MAX_ID_LEN || !starts_well || !id.chars().all(allowed) {
        return Err(format!(
            "\"id\" must be 1-{MAX_ID_LEN} characters from a-z, 0-9, - and _, starting with a \
             letter or digit (got \"{id}\")"
        ));
    }
    Ok(())
}

// Plex writes, renames and deletes files in the data dir, so a shared config must not be able
// to aim it anywhere else: a relative path of plain folder names below the config's folder,
// not into a git dir, with no symlinks on the way.
fn check_data_dir(config_dir: &Path, data_dir: &str) -> Result<PathBuf, String> {
    let bad = |why: &str| Err(format!("\"data_dir\" {data_dir:?} {why}"));
    let relative = Path::new(data_dir);
    if data_dir.starts_with('~') || relative.components().next().is_none() {
        return bad("must be a folder below the config's folder");
    }
    let mut path = config_dir.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return bad("must be a folder below the config's folder (no \"..\", \".\" or /)");
        };
        if name == ".git" {
            return bad("can't be in a .git folder");
        }
        path.push(name);
        if path
            .symlink_metadata()
            .is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return bad("can't go through a symlink");
        }
    }
    Ok(path)
}

/// Creates the config's data dir (with a `.gitignore` of `*` when Plex creates it, so the
/// saved paths and sessions aren't committed by accident) and `ws-<id>/`, and locks the
/// workspace for this process. The lock is held until the returned file is dropped or the
/// process exits.
pub fn open_data_dir(config: &Config) -> Result<Lock, String> {
    let fail = |err: std::io::Error| {
        format!(
            "Can't use the data folder {}: {err}",
            config.workspace_dir.display()
        )
    };
    let created = !config.data_dir.exists();
    std::fs::create_dir_all(&config.workspace_dir).map_err(fail)?;
    // Checked again now that it exists: nothing may have swapped in a link outside.
    let config_dir = config.path.parent().unwrap_or(Path::new("/"));
    let canonical = config.workspace_dir.canonicalize().map_err(fail)?;
    if !canonical.starts_with(config_dir) {
        return Err(format!(
            "The data folder {} is outside the config's folder; not used",
            canonical.display()
        ));
    }
    if created {
        std::fs::write(config.data_dir.join(".gitignore"), "*\n").map_err(fail)?;
    }
    lock_dir(
        &config.workspace_dir,
        &format!("from {}", config.path.display()),
    )
}

/// Writes a new config at `path` for workspace `name` with folders `repos` (canonical) and
/// `panels` as its starting panels, with a generated id. The only time Plex writes a config;
/// afterwards it's the user's file. Repos are written relative to the config's folder when
/// they share a folder below the home folder, so the config still works when copied along.
pub fn write_new(
    path: &Path,
    name: &str,
    repos: &[PathBuf],
    panels: &[PanelKind],
) -> Result<(), String> {
    let fail = |err: String| format!("Can't save the config {}: {err}", path.display());
    let dir = path
        .parent()
        .ok_or_else(|| fail("no folder".into()))?
        .canonicalize()
        .map_err(|err| fail(err.to_string()))?;
    let written: Vec<String> = repos.iter().map(|repo| written_path(&dir, repo)).collect();
    // The repo (as written) that `path` is in; the deepest, as repos may be nested.
    let repo_of = |path: &Path| -> Option<(&PathBuf, String)> {
        repos
            .iter()
            .zip(&written)
            .filter(|(repo, _)| path.starts_with(repo))
            .max_by_key(|(repo, _)| repo.components().count())
            .map(|(repo, written)| (repo, written.clone()))
    };
    let panels = panels
        .iter()
        .filter_map(|kind| {
            Some(match kind {
                // Outside every repo (e.g. a worktree elsewhere): the first repo, the default.
                PanelKind::Terminal { dir, .. } => PanelConfig::Terminal {
                    repo: dir.as_deref().and_then(repo_of).map(|(_, written)| written),
                },
                PanelKind::Claude { dir, .. } => PanelConfig::Claude {
                    repo: dir.as_deref().and_then(repo_of).map(|(_, written)| written),
                },
                PanelKind::Diff { repo, mode } => PanelConfig::Diff {
                    repo: Some(repo_of(repo)?.1),
                    mode: mode.clone(),
                },
                PanelKind::Review { repo } => PanelConfig::Review {
                    repo: Some(repo_of(repo)?.1),
                },
                PanelKind::File { path, line, .. } => {
                    let (root, written) = repo_of(path)?;
                    PanelConfig::File {
                        repo: Some(written),
                        path: path.strip_prefix(root).ok()?.to_string_lossy().into_owned(),
                        line: *line,
                    }
                }
                PanelKind::Notes => PanelConfig::Notes,
                // Tasks are the workspace's own work, not part of a shareable setup.
                PanelKind::Task { .. }
                | PanelKind::TaskDiff { .. }
                | PanelKind::TaskReview { .. }
                | PanelKind::Walkthrough { .. }
                | PanelKind::Chain { .. }
                | PanelKind::Tasks => return None,
                // A branch's PR belongs to the work at hand, not to the setup either.
                PanelKind::PullRequest { .. }
                | PanelKind::TrackedPr { .. }
                | PanelKind::TrackedWalkthrough { .. } => return None,
            })
        })
        .collect();
    let file = ConfigFile {
        version: VERSION,
        id: new_id(name, &dir.join(DEFAULT_DATA_DIR)),
        name: Some(name.to_string()),
        repos: written,
        data_dir: None,
        panels,
        layout: LayoutPreset::Columns,
    };
    let json = serde_json::to_string_pretty(&file).map_err(|err| fail(err.to_string()))?;
    std::fs::write(path, json + "\n").map_err(|err| fail(err.to_string()))
}

/// Updates `repos` in the config at `path` (canonical) to match the workspace's folders
/// `repos` (canonical), after they were added or removed in the app. Listed repos keep how
/// they're written, and ones that aren't folders now (not shown, so not removed by the user)
/// stay; new ones are added at the end, written as `write_new` does. Starting panels of a
/// removed repo are dropped. The other fields stay, the file's formatting doesn't.
pub fn write_repos(path: &Path, repos: &[PathBuf]) -> Result<(), String> {
    let fail = |err: String| format!("Can't update the config {}: {err}", path.display());
    let dir = path.parent().ok_or_else(|| fail("no folder".into()))?;
    let text = std::fs::read_to_string(path).map_err(|err| fail(err.to_string()))?;
    let mut file: ConfigFile = serde_json::from_str(&text).map_err(|err| fail(err.to_string()))?;
    if file.version > VERSION {
        return Err(fail("made for a newer Plex".into()));
    }
    let folder = |written: &str| {
        resolve(dir, written)
            .canonicalize()
            .ok()
            .filter(|path| path.is_dir())
    };
    let mut written: Vec<String> = file
        .repos
        .iter()
        .filter(|repo| folder(repo).is_none_or(|path| repos.contains(&path)))
        .cloned()
        .collect();
    for repo in repos {
        if !written.iter().any(|w| folder(w).as_ref() == Some(repo)) {
            written.push(written_path(dir, repo));
        }
    }
    file.panels
        .retain(|panel| panel.repo().is_none_or(|repo| written.contains(repo)));
    file.repos = written;
    let json = serde_json::to_string_pretty(&file).map_err(|err| fail(err.to_string()))?;
    crate::state::save(path, &(json + "\n")).map_err(|err| fail(err.to_string()))
}

// A readable id unlikely to collide with anyone else's: `name` as a slug plus 4 random
// characters, drawn again while `data_dir` already has a folder for it.
fn new_id(name: &str, data_dir: &Path) -> String {
    let mut slug = String::new();
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    slug.truncate(MAX_SLUG_LEN);
    let slug = match slug.trim_end_matches('-') {
        "" => "workspace",
        slug => slug,
    };
    loop {
        let random = uuid::Uuid::new_v4().simple().to_string();
        let id = format!("{slug}-{}", &random[..4]);
        if !data_dir.join(format!("ws-{id}")).exists() {
            return id;
        }
    }
}

// `path` as a config in `dir` writes it: relative when they share a folder below the home
// folder (or any folder but `/` outside it), else `~/...`, else absolute.
fn written_path(dir: &Path, path: &Path) -> String {
    let home = crate::paths::home_dir();
    let shared: PathBuf = dir
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .map(|(a, _)| a)
        .collect();
    let close = match &home {
        Some(home) if shared.starts_with(home) => shared != *home,
        _ => shared.components().count() > 1,
    };
    if close {
        let up = dir.components().count() - shared.components().count();
        let mut relative: PathBuf = std::iter::repeat_n("..", up).collect();
        relative.push(path.strip_prefix(&shared).unwrap_or(path));
        return match relative.to_string_lossy().as_ref() {
            "" => ".".to_string(),
            relative => relative.to_string(),
        };
    }
    if let Some(home) = &home
        && let Ok(rest) = path.strip_prefix(home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

/// A held lock (`lock_dir`); released when dropped.
#[derive(Debug)]
pub struct Lock(File);

impl Drop for Lock {
    // Unlocked explicitly rather than by closing the file: a child process being started at
    // that moment (a terminal) shares the file until it runs its program, and the lock would
    // last until then.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Locks `dir/lock` for this process, so a second Plex can't open the same saved data (its
/// Claude panels would resume the same sessions). Held until the file is dropped or the
/// process exits, also on a crash. `owner` (e.g. the config path) is written in the file, so
/// a refused open can say who has it.
pub fn lock_dir(dir: &Path, owner: &str) -> Result<Lock, String> {
    std::fs::create_dir_all(dir).map_err(|err| format!("Can't create {}: {err}", dir.display()))?;
    let path = dir.join("lock");
    // Not truncated on open: while another process holds it, its owner text must stay.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|err| format!("Can't open {}: {err}", path.display()))?;
    match file.try_lock() {
        Ok(()) => {
            // Only a hint for the message above; the lock works without it.
            let _ = file.set_len(0);
            let _ = file.write_all(owner.as_bytes());
            Ok(Lock(file))
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let owner = std::fs::read_to_string(&path).unwrap_or_default();
            let owner = match owner.trim() {
                "" => String::new(),
                owner => format!(" ({owner})"),
            };
            Err(format!(
                "{} is open in another Plex{owner}; close it there first",
                dir.display()
            ))
        }
        Err(std::fs::TryLockError::Error(err)) => {
            Err(format!("Can't lock {}: {err}", path.display()))
        }
    }
}

impl Config {
    /// Where the hooks of this workspace's agents write their status.
    pub fn agents_dir(&self) -> PathBuf {
        self.workspace_dir.join("agents")
    }

    /// The workspace to open when nothing is saved for it yet: the starting panels in the
    /// config's layout, or Claude in the first repo without any.
    pub fn initial_state(&self) -> WorkspaceState {
        let mut kinds = self.panels.clone();
        if kinds.is_empty()
            && let Some(repo) = self.repos.first()
        {
            kinds.push(PanelKind::Claude {
                session: None,
                resume: false,
                dir: Some(repo.clone()),
            });
        }
        let mut terminal_count = 0;
        let panels: Vec<_> = kinds
            .into_iter()
            .enumerate()
            .map(|(ix, mut kind)| {
                if let PanelKind::Terminal { title, .. } = &mut kind {
                    terminal_count += 1;
                    *title = format!("Terminal {terminal_count}");
                }
                PanelState {
                    id: ix + 1,
                    hidden: false,
                    kind,
                }
            })
            .collect();
        let ids: Vec<_> = panels.iter().map(|panel| panel.id).collect();
        let mut next_id = ids.len();
        let mut split_id = || {
            next_id += 1;
            next_id
        };
        let layout = match self.layout {
            LayoutPreset::MainStack if ids.len() >= MAIN_STACK_MIN_PANELS => {
                Layout::main_stack(&ids, &mut split_id)
            }
            _ => Layout::columns(&ids, &vec![1.; ids.len()], &mut split_id),
        };
        WorkspaceState {
            name: self.name.clone(),
            repos: self.repos.clone(),
            expanded: true,
            active_panel: ids.first().copied(),
            panels,
            tabs: vec![TabState {
                name: FIRST_TAB.to_string(),
                layout,
                task: None,
            }],
            terminal_count,
            ..WorkspaceState::default()
        }
    }
}

// `written` as a path: `~/` is the home folder, relative ones are in `dir`.
fn resolve(dir: &Path, written: &str) -> PathBuf {
    if let Some(rest) = written.strip_prefix("~/")
        && let Some(home) = crate::paths::home_dir()
    {
        return home.join(rest);
    }
    dir.join(written)
}

// The file `path` (relative to `repo`) if it exists and is inside `repo`, canonical.
fn file_in(repo: &Path, path: &str) -> Option<PathBuf> {
    let file = repo.join(path).canonicalize().ok()?;
    (file.starts_with(repo) && file.is_file()).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fresh canonical temp dir per test; removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("plex-config-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir.canonicalize().unwrap())
        }

        fn write(&self, name: &str, text: &str) -> PathBuf {
            let path = self.0.join(name);
            std::fs::write(&path, text).unwrap();
            path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn reads_the_example_config() {
        let dir = TempDir::new("example");
        std::fs::create_dir_all(dir.0.join("demo/server")).unwrap();
        std::fs::create_dir_all(dir.0.join("demo/ui/src")).unwrap();
        std::fs::write(dir.0.join("demo/ui/src/App.jsx"), "x").unwrap();
        std::fs::create_dir_all(dir.0.join("setups")).unwrap();
        let path = dir.write(
            "setups/todo.plex.json",
            r#"{
                "version": 1,
                "id": "todo-demo-k3f9",
                "name": "Todo demo",
                "repos": ["../demo/server", "../demo/ui"],
                "panels": [
                    { "kind": "claude" },
                    { "kind": "diff", "repo": "../demo/server", "mode": "branch" },
                    { "kind": "terminal", "repo": "../demo/ui" },
                    { "kind": "file", "repo": "../demo/ui", "path": "src/App.jsx", "line": 3 }
                ],
                "layout": "main_stack"
            }"#,
        );
        let (config, warnings) = load(&path).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        let (server, ui) = (dir.0.join("demo/server"), dir.0.join("demo/ui"));
        assert_eq!(config.id, "todo-demo-k3f9");
        assert_eq!(config.name, "Todo demo");
        assert_eq!(config.repos, [server.clone(), ui.clone()]);
        assert_eq!(config.data_dir, dir.0.join("setups/.plex"));
        assert_eq!(
            config.workspace_dir,
            dir.0.join("setups/.plex/ws-todo-demo-k3f9")
        );
        assert_eq!(config.layout, LayoutPreset::MainStack);
        assert_eq!(
            config.panels,
            [
                PanelKind::Claude {
                    session: None,
                    resume: false,
                    dir: Some(server.clone())
                },
                PanelKind::Diff {
                    repo: server,
                    mode: DiffMode::Branch
                },
                PanelKind::Terminal {
                    title: String::new(),
                    dir: Some(ui.clone())
                },
                PanelKind::File {
                    path: ui.join("src/App.jsx"),
                    line: Some(3),
                    last_line: None
                },
            ]
        );

        let state = config.initial_state();
        assert_eq!(state.name, "Todo demo");
        assert_eq!(state.panels.len(), 4);
        assert_eq!(state.terminal_count, 1);
        assert!(
            matches!(&state.panels[2].kind, PanelKind::Terminal { title, .. } if title == "Terminal 1")
        );
        let mut split_id = 4;
        let main_stack = Layout::main_stack(&[1, 2, 3, 4], &mut || {
            split_id += 1;
            split_id
        });
        assert_eq!(state.tabs.len(), 1);
        assert_eq!(state.tabs[0].name, "Tab 1");
        assert_eq!(state.tabs[0].layout, main_stack);
    }

    #[test]
    fn minimal_config_takes_the_defaults() {
        let dir = TempDir::new("minimal");
        let path = dir.write(
            "scratch.plex.json",
            r#"{ "version": 1, "id": "scratch-a1b2", "repos": ["."] }"#,
        );
        let (config, warnings) = load(&path).unwrap();
        assert!(warnings.is_empty());
        assert_eq!(config.name, "scratch");
        assert_eq!(config.repos, std::slice::from_ref(&dir.0));
        assert_eq!(config.data_dir, dir.0.join(".plex"));
        // Nothing saved yet and no panels given: Claude in the first repo.
        let state = config.initial_state();
        assert_eq!(state.tabs[0].layout, Some(Layout::Panel(1)));
        assert!(matches!(
            &state.panels[0].kind,
            PanelKind::Claude { dir: Some(dir), .. } if *dir == config.repos[0]
        ));
    }

    #[test]
    fn missing_repos_are_skipped_with_their_panels() {
        let dir = TempDir::new("missing-repo");
        let path = dir.write(
            "x.plex.json",
            r#"{ "version": 1, "id": "x", "repos": ["gone", "."],
                 "panels": [{ "kind": "terminal", "repo": "gone" }, { "kind": "review", "repo": "." }] }"#,
        );
        let (config, warnings) = load(&path).unwrap();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("gone"));
        assert_eq!(config.repos, std::slice::from_ref(&dir.0));
        assert_eq!(
            config.panels,
            [PanelKind::Review {
                repo: dir.0.clone()
            }]
        );
    }

    #[test]
    fn bad_configs_are_errors() {
        let dir = TempDir::new("bad");
        let error = |text: &str| {
            let path = dir.write("bad.plex.json", text);
            load(&path).unwrap_err()
        };
        assert!(error("{ nope").contains("bad.plex.json"));
        assert!(error(r#"{ "id": "x", "repos": [] }"#).contains("version"));
        assert!(error(r#"{ "version": 2, "id": "x", "repos": [] }"#).contains("newer"));
        assert!(error(r#"{ "version": 1, "repos": [] }"#).contains("id"));
        // A typo is an error, not ignored.
        assert!(error(r#"{ "version": 1, "id": "x", "repo": ["."] }"#).contains("repo"));
        assert!(
            error(
                r#"{ "version": 1, "id": "x", "repos": ["."], "panels": [{ "kind": "shell" }] }"#
            )
            .contains("shell")
        );
        assert!(
            error(r#"{ "version": 1, "id": "x", "repos": ["."], "panels": [{ "kind": "diff", "repo": "other" }] }"#)
                .contains("other")
        );
        assert!(error("{}").contains("version"));
    }

    #[test]
    fn id_rules() {
        for good in ["todo-demo-k3f9", "a", "0_x", &"a".repeat(40)] {
            assert_eq!(check_id(good), Ok(()), "{good}");
        }
        for bad in [
            "",
            "..",
            ".x",
            "-x",
            "_x",
            "a/b",
            "A",
            "a b",
            "é",
            &"a".repeat(41),
        ] {
            assert!(check_id(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn data_dir_rules() {
        let dir = TempDir::new("data-dir");
        assert_eq!(check_data_dir(&dir.0, ".plex"), Ok(dir.0.join(".plex")));
        assert_eq!(check_data_dir(&dir.0, "a/b"), Ok(dir.0.join("a/b")));
        for bad in [
            "", ".", "..", "../x", "a/../b", "/tmp/x", "~/x", ".git", "a/.git/b",
        ] {
            assert!(check_data_dir(&dir.0, bad).is_err(), "{bad}");
        }
        std::os::unix::fs::symlink(std::env::temp_dir(), dir.0.join("link")).unwrap();
        assert!(check_data_dir(&dir.0, "link/x").is_err());
    }

    #[test]
    fn file_panels_stay_inside_their_repo() {
        let dir = TempDir::new("file-panel");
        std::fs::create_dir_all(dir.0.join("repo")).unwrap();
        dir.write("secret.txt", "x");
        let path = dir.write(
            "x.plex.json",
            r#"{ "version": 1, "id": "x", "repos": ["repo"],
                 "panels": [{ "kind": "file", "path": "../secret.txt" }] }"#,
        );
        let (config, warnings) = load(&path).unwrap();
        assert!(config.panels.is_empty());
        assert_eq!(warnings.len(), 1);
    }

    #[test]
    fn data_dir_is_created_with_a_gitignore_and_locked() {
        let dir = TempDir::new("open");
        let path = dir.write("x.plex.json", r#"{ "version": 1, "id": "x", "repos": [] }"#);
        let (config, _) = load(&path).unwrap();
        let lock = open_data_dir(&config).unwrap();
        assert!(dir.0.join(".plex/ws-x").is_dir());
        assert_eq!(
            std::fs::read_to_string(dir.0.join(".plex/.gitignore")).unwrap(),
            "*\n"
        );
        // A second open of the same workspace is refused while the first holds it, naming the
        // config that has it.
        let refused = open_data_dir(&config).unwrap_err();
        assert!(refused.contains("another Plex"), "{refused}");
        assert!(refused.contains("x.plex.json"), "{refused}");
        drop(lock);
        assert!(open_data_dir(&config).is_ok());

        // An existing data dir is the user's: no .gitignore added.
        let other = TempDir::new("open-existing");
        std::fs::create_dir_all(other.0.join("data")).unwrap();
        let path = other.write(
            "y.plex.json",
            r#"{ "version": 1, "id": "y", "repos": [], "data_dir": "data" }"#,
        );
        let (config, _) = load(&path).unwrap();
        let _lock = open_data_dir(&config).unwrap();
        assert!(other.0.join("data/ws-y").is_dir());
        assert!(!other.0.join("data/.gitignore").exists());
    }

    #[test]
    fn written_configs_load_back() {
        let dir = TempDir::new("write");
        let (server, ui) = (dir.0.join("demo/server"), dir.0.join("demo/ui"));
        std::fs::create_dir_all(server.join("src")).unwrap();
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(server.join("src/main.rs"), "x").unwrap();
        let elsewhere = TempDir::new("write-elsewhere");
        std::fs::create_dir_all(dir.0.join("setups")).unwrap();
        let path = dir.0.join("setups/My app!.plex.json");
        let panels = [
            PanelKind::Claude {
                session: None,
                resume: false,
                dir: Some(ui.clone()),
            },
            // In a worktree outside the repos: the first repo.
            PanelKind::Terminal {
                title: "Terminal 1".into(),
                dir: Some(elsewhere.0.clone()),
            },
            PanelKind::Diff {
                repo: server.clone(),
                mode: DiffMode::Branch,
            },
            PanelKind::File {
                path: server.join("src/main.rs"),
                line: Some(2),
                last_line: None,
            },
            // Not in a repo, so it can't be written.
            PanelKind::Review {
                repo: elsewhere.0.clone(),
            },
            PanelKind::Notes,
        ];
        write_new(&path, "My app!", &[server.clone(), ui.clone()], &panels).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(r#""../demo/server""#), "{text}");

        let (config, warnings) = load(&path).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        assert!(config.id.starts_with("my-app-"), "{}", config.id);
        assert_eq!(config.name, "My app!");
        assert_eq!(config.repos, [server.clone(), ui.clone()]);
        assert_eq!(config.data_dir, dir.0.join("setups/.plex"));
        assert_eq!(
            config.panels,
            [
                PanelKind::Claude {
                    session: None,
                    resume: false,
                    dir: Some(ui)
                },
                PanelKind::Terminal {
                    title: String::new(),
                    dir: Some(server.clone())
                },
                PanelKind::Diff {
                    repo: server.clone(),
                    mode: DiffMode::Branch
                },
                PanelKind::File {
                    path: server.join("src/main.rs"),
                    line: Some(2),
                    last_line: None
                },
                PanelKind::Notes,
            ]
        );
    }

    #[test]
    fn generated_ids_follow_the_rules_and_skip_taken_folders() {
        let dir = TempDir::new("ids");
        for (name, slug) in [
            ("Todo demo", "todo-demo"),
            ("  --Ünï cödé--  ", "n-c-d"),
            ("???", "workspace"),
            (&"long name ".repeat(10), "long-name-long-name-long-name"),
        ] {
            let id = new_id(name, &dir.0);
            assert_eq!(check_id(&id), Ok(()), "{id}");
            assert_eq!(id[..id.len() - 5], *slug, "{id}");
        }
        // An id whose folder exists isn't handed out.
        let id = new_id("x", &dir.0);
        std::fs::create_dir_all(dir.0.join(format!("ws-{id}"))).unwrap();
        assert_ne!(new_id("x", &dir.0), id);
    }

    #[test]
    fn repo_paths_in_a_written_config() {
        let home = crate::paths::home_dir().unwrap();
        let dir = home.join("setups");
        assert_eq!(written_path(&dir, &dir), ".");
        assert_eq!(written_path(&dir, &dir.join("a/b")), "a/b");
        // Sharing only the home folder: from there, so it works for anyone's home.
        assert_eq!(written_path(&dir, &home.join("code/x")), "~/code/x");
        assert_eq!(written_path(&dir, Path::new("/opt/x")), "/opt/x");
        let nested = home.join("code/setups");
        assert_eq!(written_path(&nested, &home.join("code/x")), "../x");
        assert_eq!(
            written_path(Path::new("/opt/a/b"), Path::new("/opt/x")),
            "../../x"
        );
    }

    #[test]
    fn repos_changed_in_the_app_are_written_back() {
        let dir = TempDir::new("write-repos");
        for repo in ["a", "b", "c"] {
            std::fs::create_dir_all(dir.0.join(repo)).unwrap();
        }
        let path = dir.write(
            "x.plex.json",
            r#"{ "version": 1, "id": "x", "name": "X", "data_dir": "data",
                 "repos": ["./a", "gone", "b"],
                 "panels": [{ "kind": "terminal", "repo": "b" }, { "kind": "notes" }] }"#,
        );
        // "b" removed and "c" added in the app; "gone" isn't shown, so it wasn't removed.
        write_repos(&path, &[dir.0.join("a"), dir.0.join("c")]).unwrap();
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(json["repos"], serde_json::json!(["./a", "gone", "c"]));
        assert_eq!(json["panels"], serde_json::json!([{ "kind": "notes" }]));
        assert_eq!(
            (json["name"].as_str(), json["data_dir"].as_str()),
            (Some("X"), Some("data"))
        );
        assert!(load(&path).is_ok());

        // A config this version can't read is left alone.
        let newer = r#"{ "version": 2, "id": "x", "repos": [] }"#;
        std::fs::write(&path, newer).unwrap();
        assert!(write_repos(&path, &[]).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), newer);
    }

    #[test]
    fn a_dropped_lock_is_free_even_while_its_file_is_shared() {
        let dir = TempDir::new("lock-shared");
        let lock = lock_dir(&dir.0, "first").unwrap();
        // As a terminal being started holds it until its program runs.
        let copy = lock.0.try_clone().unwrap();
        drop(lock);
        assert!(lock_dir(&dir.0, "second").is_ok());
        drop(copy);
    }
}
