//! Reads changes (uncommitted, a branch's, a commit's) and history through the `git` CLI.

use std::collections::HashMap;
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::subagent_task::SubagentTask;

// Serialized as part of saved review comments.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LineKind {
    /// `diff --git a/... b/...` — start of a file.
    File,
    /// Other file header lines (`index`, `---`, `+++`, `new file mode`, binary notes).
    Meta,
    Hunk,
    Added,
    Removed,
    Context,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: LineKind,
    pub text: String,
}

// Bigger untracked files are listed but not shown (nor files read for more context), so one
// huge file can't stall the view.
const MAX_FILE_SIZE: u64 = 1024 * 1024;

/// Which changes a diff panel shows; saved with the panel.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiffMode {
    /// Changes vs HEAD.
    #[default]
    Uncommitted,
    /// Everything since a worktree's branch left the main worktree's branch (a dependent task
    /// agent's: its dependency's), committed or not.
    Branch,
    /// What one commit (its full sha) changed.
    Commit(String),
}

/// All changes vs HEAD in the repo at `root` (its top-level folder): staged, unstaged and
/// untracked files.
pub fn diff(root: &Path) -> Result<Vec<DiffLine>, String> {
    // A repo without commits has no HEAD; diff against the empty tree instead.
    let base = match git(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]) {
        Ok(_) => "HEAD".to_string(),
        Err(_) => empty_tree(root)?,
    };
    diff_since(root, &base)
}

/// What a branch diff compared with: a branch (`origin/<name>` for a remote one), and whether
/// it's the dependency's branch the worktree's branch started from, else the main worktree's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BranchBase {
    pub branch: String,
    pub dependency: bool,
}

/// Changes in the linked worktree at `root` since its branch left the branch checked out in
/// the main worktree (their merge-base), or `dependency`'s (see `branch_base`), like a PR
/// shows; and what it compared with.
pub fn branch_diff(
    root: &Path,
    dependency: Option<&str>,
) -> Result<(BranchBase, Vec<DiffLine>), String> {
    let (branch, base) = branch_base(root, dependency)?;
    Ok((branch, diff_since(root, &base)?))
}

/// How much a diff changes: files, lines added and removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChangeCounts {
    pub files: usize,
    pub added: usize,
    pub removed: usize,
}

/// `branch_diff`'s counts, as its diff panel counts them, without building the diff:
/// `--numstat` for tracked files, untracked files read as `branch_diff` shows them.
pub fn branch_counts(
    root: &Path,
    dependency: Option<&str>,
) -> Result<(BranchBase, ChangeCounts), String> {
    let (branch, base) = branch_base(root, dependency)?;
    let mut counts = ChangeCounts::default();
    let mut args = diff_args(&[&base]);
    args.push("--numstat");
    // One line per file (paths with newlines are quoted): `added<TAB>removed<TAB>path`, `-`
    // for a binary file's counts.
    for line in git(root, &args)?.lines().filter(|line| !line.is_empty()) {
        let mut fields = line.split('\t');
        let mut number = || fields.next().and_then(|n| n.parse::<usize>().ok());
        counts.added += number().unwrap_or(0);
        counts.removed += number().unwrap_or(0);
        counts.files += 1;
    }
    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split('\0').filter(|path| !path.is_empty()) {
        let lines = untracked_file(root, path);
        counts.added += lines.iter().filter(|l| l.kind == LineKind::Added).count();
        counts.files += 1;
    }
    Ok((branch, counts))
}

/// What `branch_diff` compares the linked worktree at `root` with, and its merge-base with
/// HEAD: `dependency`'s local branch, else `origin/<dependency>`, else (also without one, or
/// without common history with it) the branch checked out in the main worktree.
fn branch_base(root: &Path, dependency: Option<&str>) -> Result<(BranchBase, String), String> {
    let main = worktrees(root)?
        .into_iter()
        .next()
        .ok_or("No worktrees found")?;
    if root.canonicalize().ok().as_ref() == Some(&main.path) {
        return Err(
            "This is the main worktree; branch changes are shown for other worktrees.".to_string(),
        );
    }
    // A saved name starting with `-` isn't a branch, and could be read as an option.
    if let Some(name) = dependency.filter(|name| !name.is_empty() && !name.starts_with('-')) {
        for (full, branch) in [
            (format!("refs/heads/{name}"), name.to_string()),
            (
                format!("refs/remotes/origin/{name}"),
                format!("origin/{name}"),
            ),
        ] {
            if let Ok(base) = git(root, &["merge-base", &full, "HEAD"]) {
                let branch = BranchBase {
                    branch,
                    dependency: true,
                };
                return Ok((branch, base.trim().to_string()));
            }
        }
    }
    let branch = main
        .branch
        .ok_or("The main worktree has no branch checked out to compare with.")?;
    // Branch names from git never start with `-`, so it can't be read as an option.
    let base = git(root, &["merge-base", &branch, "HEAD"])
        .map_err(|err| format!("No common history with {branch}: {err}"))?;
    let branch = BranchBase {
        branch,
        dependency: false,
    };
    Ok((branch, base.trim().to_string()))
}

/// A commit as the commit list shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    pub sha: String,
    pub short_sha: String,
    pub subject: String,
    pub author: String,
    // Relative, as git words it ("2 hours ago").
    pub date: String,
}

// Fields separated by US (0x1f), the subject last so a stray separator in it stays in it;
// records end with RS (0x1e). Neither appears in shas, names or dates.
const LOG_FORMAT: &str = "--format=%H%x1f%h%x1f%an%x1f%ar%x1f%s%x1e";

/// The latest `limit` commits on HEAD in the repo at `root`, newest first; none without HEAD.
pub fn log(root: &Path, limit: usize) -> Result<Vec<Commit>, String> {
    if git(root, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_err() {
        // Still an error outside a repo.
        git(root, &["rev-parse", "--git-dir"])?;
        return Ok(Vec::new());
    }
    let limit = format!("-n{limit}");
    Ok(parse_log(&git(root, &["log", &limit, LOG_FORMAT, "HEAD"])?))
}

/// Commit `sha` (validated as in `commit_diff`), for the header of its diff.
pub fn commit(root: &Path, sha: &str) -> Result<Commit, String> {
    let sha = commit_sha(root, sha)?;
    parse_log(&git(root, &["log", "-n1", LOG_FORMAT, &sha])?)
        .pop()
        .ok_or_else(|| format!("Commit {sha} not found"))
}

/// Parses `git log` output in `LOG_FORMAT`.
pub fn parse_log(text: &str) -> Vec<Commit> {
    text.split('\x1e')
        // git ends each record with a newline too, which then starts the next one.
        .map(|record| record.trim_start_matches('\n'))
        .filter_map(|record| {
            let mut fields = record.splitn(5, '\x1f');
            Some(Commit {
                sha: fields.next()?.to_string(),
                short_sha: fields.next()?.to_string(),
                author: fields.next()?.to_string(),
                date: fields.next()?.to_string(),
                subject: fields.next()?.to_string(),
            })
        })
        .collect()
}

/// What commit `sha` changed vs its (first) parent; a root commit diffs against the empty
/// tree. `sha` is checked to be 4-40 hex digits, so it can't be read as an option.
pub fn commit_diff(root: &Path, sha: &str) -> Result<Vec<DiffLine>, String> {
    let sha = commit_sha(root, sha)?;
    let parent = format!("{sha}^");
    let base = match git(root, &["rev-parse", "--verify", "--quiet", &parent]) {
        Ok(parent) => parent.trim().to_string(),
        Err(_) => empty_tree(root)?,
    };
    Ok(parse(&git(root, &diff_args(&[&base, &sha]))?))
}

/// Full sha of the commit `sha` (abbreviated or not) names in the repo at `root`.
fn commit_sha(root: &Path, sha: &str) -> Result<String, String> {
    if !(4..=40).contains(&sha.len()) || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(format!("Not a commit id: {sha}"));
    }
    let spec = format!("{sha}^{{commit}}");
    git(root, &["rev-parse", "--verify", "--quiet", &spec])
        .map(|full| full.trim().to_string())
        .map_err(|_| format!("Commit {sha} not found in this repo"))
}

/// Lines of `path` (repo-relative, from git output) as of commit `sha`, for context around
/// its hunks in that commit's diff. None if it isn't there, or is big or binary.
pub fn file_lines_at(root: &Path, sha: &str, path: &str) -> Option<Vec<String>> {
    // Starts with the sha, so it can't be read as an option; git looks it up in the commit's
    // tree, never on disk.
    let object = format!("{sha}:{path}");
    let size: u64 = git(root, &["cat-file", "-s", &object])
        .ok()?
        .trim()
        .parse()
        .ok()?;
    if size > MAX_FILE_SIZE {
        return None;
    }
    let text = git(root, &["cat-file", "blob", &object]).ok()?;
    // Same heuristic as git: a NUL byte means binary.
    if text.contains('\0') {
        return None;
    }
    Some(text.lines().map(str::to_string).collect())
}

/// The empty tree's id, to diff against when there's no commit before.
fn empty_tree(root: &Path) -> Result<String, String> {
    Ok(git(root, &["hash-object", "-t", "tree", "--stdin"])?
        .trim()
        .to_string())
}

/// `git diff` args comparing `revs` (one: with the working tree).
fn diff_args<'a>(revs: &[&'a str]) -> Vec<&'a str> {
    let mut args = vec![
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        // Fixed prefixes, whatever diff.noprefix / diff.mnemonicPrefix say, so paths parse.
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    args.extend_from_slice(revs);
    args
}

/// Whether `dir` is in a worktree added with `git worktree add` (not the main one).
pub fn is_linked_worktree(dir: &Path) -> bool {
    let dirs = git(
        dir,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--git-dir",
            "--git-common-dir",
        ],
    );
    // A linked worktree has its own git dir (`.git/worktrees/<name>`) apart from the shared one.
    dirs.is_ok_and(|dirs| {
        let mut lines = dirs.lines();
        lines.next() != lines.next()
    })
}

/// The git dir of the worktree containing `dir`: `.git` for the main one,
/// `<main>/.git/worktrees/<name>` (outside the worktree) for a linked one.
pub fn git_dir(dir: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        git(dir, &["rev-parse", "--absolute-git-dir"])?.trim_end(),
    ))
}

/// The git dir shared by all worktrees of the repo containing `dir` (the main `.git`).
pub fn common_dir(dir: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        git(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?
        .trim_end(),
    ))
}

/// Tracked changes since `base` (a commit or tree) plus untracked files, run in `root`.
fn diff_since(root: &Path, base: &str) -> Result<Vec<DiffLine>, String> {
    let mut lines = parse(&git(root, &diff_args(&[base]))?);

    let untracked = git(root, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    for path in untracked.split('\0').filter(|path| !path.is_empty()) {
        lines.extend(untracked_file(root, path));
    }
    Ok(lines)
}

/// Top-level directory of the repo containing `dir`.
pub fn repo_root(dir: &Path) -> Result<PathBuf, String> {
    Ok(PathBuf::from(
        git(dir, &["rev-parse", "--show-toplevel"])?.trim_end(),
    ))
}

/// Files of the repo at `root` (tracked and untracked, minus ignored), relative to it, as git
/// prints them. Untrusted: check them before joining to `root`.
pub fn files(root: &Path) -> Result<Vec<String>, String> {
    // NUL-separated, so names with newlines or quotes come through unquoted.
    let text = git(
        root,
        &[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ],
    )?;
    Ok(text
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

/// A checkout of a repo: its main folder or one added with `git worktree add`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Worktree {
    pub path: PathBuf,
    // Short name (`feat-x`); `None` when HEAD is detached.
    pub branch: Option<String>,
    // Locked against removal; Claude Code locks its agents' worktrees while they run.
    pub locked: bool,
    // What the Claude Code subagent that made it was asked to do (its "subagent task"; not a
    // Plex task); filled in by the workspace.
    pub subagent: Option<SubagentTask>,
}

impl Worktree {
    /// The branch, else the folder name; how panels and menus refer to it.
    pub fn name(&self) -> String {
        match (&self.branch, self.path.file_name()) {
            (Some(branch), _) => branch.clone(),
            (None, Some(name)) => name.to_string_lossy().into_owned(),
            (None, None) => self.path.display().to_string(),
        }
    }

    /// `name`, with Claude Code's `worktree-agent-<long id>` branches cut to `agent-<8 chars>…`.
    /// Show `name` and the path in a tooltip wherever this is shown.
    pub fn short_name(&self) -> String {
        let id = self
            .branch
            .as_deref()
            .and_then(|branch| branch.strip_prefix("worktree-agent-"));
        match id {
            Some(id) if id.chars().count() > 8 => {
                format!("agent-{}…", id.chars().take(8).collect::<String>())
            }
            Some(id) => format!("agent-{id}"),
            None => self.name(),
        }
    }

    /// Full name, folder and agent task, for the tooltip of a (short) name.
    pub fn tooltip(&self) -> String {
        let mut text = format!("{}\n{}", self.name(), self.path.display());
        if let Some(task) = &self.subagent {
            text.push_str(&format!("\n\n{}", task.description));
            if let Some(prompt) = &task.prompt {
                text.push_str(&format!("\n\n{prompt}"));
            }
        }
        text
    }
}

/// Worktrees of the repo containing `dir`, the main one first, paths canonical.
pub fn worktrees(dir: &Path) -> Result<Vec<Worktree>, String> {
    let mut worktrees = parse_worktrees(&git(dir, &["worktree", "list", "--porcelain"])?);
    for worktree in &mut worktrees {
        // So they compare equal to canonical panel folders (e.g. /tmp vs /private/tmp).
        if let Ok(path) = worktree.path.canonicalize() {
            worktree.path = path;
        }
    }
    Ok(worktrees)
}

/// Adds a worktree on new branch `branch` (from the main worktree's HEAD) at
/// `<main worktree>/.claude/worktrees/<branch>`, where Claude Code puts its agents' worktrees
/// too; returns its folder.
pub fn add_worktree(dir: &Path, branch: &str) -> Result<PathBuf, String> {
    add_worktree_from(dir, branch, None)
}

/// `add_worktree`, the new branch starting at `start` (e.g. another branch) when given, else
/// at the main worktree's HEAD.
pub fn add_worktree_from(dir: &Path, branch: &str, start: Option<&str>) -> Result<PathBuf, String> {
    let (main, path) = new_worktree_path(dir, branch)?;
    let arg = path.to_str().ok_or("Repo path isn't valid UTF-8")?;
    let mut args = vec!["worktree", "add", "-b", branch, arg];
    if let Some(start) = start {
        // Not taken for an option, and a commit that exists, before anything is made.
        let commit = format!("{start}^{{commit}}");
        if start.starts_with('-')
            || git(&main, &["rev-parse", "--verify", "--quiet", &commit]).is_err()
        {
            return Err(format!("there's no branch {start} to start from"));
        }
        args.push(start);
    }
    git(&main, &args)?;
    path.canonicalize().map_err(|err| err.to_string())
}

/// Whether the repo at `dir` has local branch `branch`. Blocking.
pub fn has_branch(dir: &Path, branch: &str) -> bool {
    let local = format!("refs/heads/{branch}");
    git(dir, &["rev-parse", "--verify", "--quiet", &local]).is_ok()
}

/// A worktree with EXISTING branch `branch` checked out (e.g. a pull request's), at
/// `<main worktree>/.claude/worktrees/<branch>` as `add_worktree`'s; returns its folder. A
/// branch only on `origin` is fetched first and tracked; a local one is fetched too and
/// fast-forwarded when only behind `origin`'s (a diverged one is left as it is). A branch
/// already checked out in a worktree under `.claude/worktrees` is reused (pulled when clean);
/// in the main worktree or elsewhere, an error says so (git checks a branch out in one
/// worktree only). Blocking (fetches).
pub fn checkout_worktree(dir: &Path, branch: &str) -> Result<PathBuf, String> {
    let all = worktrees(dir)?;
    let main = all.first().ok_or("No worktrees found")?.path.clone();
    let ours = main.join(".claude").join("worktrees");
    if let Some((ix, worktree)) =
        (all.iter().enumerate()).find(|(_, worktree)| worktree.branch.as_deref() == Some(branch))
    {
        return match ix {
            0 => Err(format!(
                "branch {branch} is checked out in the main worktree ({}); switch it to another \
                branch first",
                main.display()
            )),
            _ if worktree.path.starts_with(&ours) => {
                // Refused when dirty or diverged, and a branch only here isn't on origin: left
                // as it is.
                let _ = pull_ff(&worktree.path, branch);
                Ok(worktree.path.clone())
            }
            _ => Err(format!(
                "branch {branch} is checked out in {}; remove that worktree or switch it to \
                another branch first",
                worktree.path.display()
            )),
        };
    }
    let (main, path) = new_worktree_path(dir, branch)?;
    let arg = path.to_str().ok_or("Repo path isn't valid UTF-8")?;
    let local = format!("refs/heads/{branch}");
    if git(&main, &["rev-parse", "--verify", "--quiet", &local]).is_ok() {
        // An old local copy (e.g. of stacked PRs made here) would be checked out stale. Not on
        // origin (a branch only here) or offline: checked out as it is.
        let remote = format!("refs/remotes/origin/{branch}");
        if fetch_branch(&main, branch).is_ok()
            && count_missing(&main, &local, &remote).unwrap_or(0) > 0
            && count_missing(&main, &remote, &local) == Some(0)
        {
            // Only behind, and checked out nowhere (see above): moving it is a fast-forward.
            git(&main, &["branch", "-f", branch, &remote])?;
        }
        git(&main, &["worktree", "add", arg, branch])?;
    } else {
        // Into its remote-tracking branch, which the new branch then tracks.
        fetch_branch(&main, branch)?;
        let remote = format!("origin/{branch}");
        git(
            &main,
            &["worktree", "add", "--track", "-b", branch, arg, &remote],
        )?;
    }
    path.canonicalize().map_err(|err| err.to_string())
}

/// Whether local branch `branch` of the repo at `dir` has commits its `HEAD` doesn't have (it
/// moved on since `HEAD` started from it, or last merged it); `false` without such a branch.
/// Blocking.
pub fn lacks_commits_of(dir: &Path, branch: &str) -> bool {
    check_branch(dir, branch).is_ok()
        && ref_lacks_commits_of(dir, "HEAD", &format!("refs/heads/{branch}"))
}

/// Whether ref `into` lacks commits of ref `of` (full names, e.g. `refs/heads/b`,
/// `refs/remotes/origin/main`); `false` when either isn't there. Blocking.
pub fn ref_lacks_commits_of(dir: &Path, into: &str, of: &str) -> bool {
    ref_exists(dir, into)
        && ref_exists(dir, of)
        && git(dir, &["merge-base", "--is-ancestor", of, into]).is_err()
}

/// Whether `name` names a commit in the repo at `dir`. Blocking (runs git).
pub fn ref_exists(dir: &Path, name: &str) -> bool {
    !name.starts_with('-')
        && git(
            dir,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                &format!("{name}^{{commit}}"),
            ],
        )
        .is_ok()
}

/// Fetches `remote`'s branches into its remote-tracking ones. Tests reach local remotes only
/// (no network: a repo's GitHub remote is never asked). Blocking (network).
pub fn fetch(dir: &Path, remote: &str) -> Result<(), String> {
    if remote.starts_with('-') {
        return Err(format!("Invalid remote name: {remote}"));
    }
    let mut args = Vec::new();
    if crate::IN_TESTS {
        args.extend([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
        ]);
    }
    args.extend(["fetch", "--quiet", "--", remote]);
    git(dir, &args)
        .map(|_| ())
        .map_err(|err| format!("Couldn't fetch {remote}: {err}"))
}

/// Fetches `origin`'s branch `branch` into `refs/remotes/origin/<branch>`. Blocking (network).
pub fn fetch_branch(dir: &Path, branch: &str) -> Result<(), String> {
    check_branch(dir, branch)?;
    let refspec = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
    let mut args = Vec::new();
    if crate::IN_TESTS {
        args.extend([
            "-c",
            "protocol.allow=never",
            "-c",
            "protocol.file.allow=always",
        ]);
    }
    args.extend(["fetch", "--quiet", "origin", &refspec]);
    git(dir, &args)
        .map(|_| ())
        .map_err(|err| format!("Couldn't fetch {branch} from origin: {err}"))
}

/// The branch checked out at `dir`; `None` on a detached `HEAD`. Blocking.
pub fn head_branch(dir: &Path) -> Option<String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]).ok()?;
    Some(branch.trim().to_string()).filter(|branch| !branch.is_empty())
}

/// Commits on `origin/<branch>` that local branch `branch` lacks, as of the last fetch (no
/// fetching); `None` when either isn't there. Blocking.
pub fn behind_remote(dir: &Path, branch: &str) -> Option<usize> {
    check_branch(dir, branch).ok()?;
    count_missing(
        dir,
        &format!("refs/heads/{branch}"),
        &format!("refs/remotes/origin/{branch}"),
    )
}

/// How the branch checked out in a worktree stands against `origin`'s (as last fetched).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BranchSync {
    // `None`: HEAD is detached.
    pub branch: Option<String>,
    // The repo's default branch (`origin/HEAD`, else origin's main or master), when known.
    pub default: Option<String>,
    // Commits it has that origin's lacks, and origin's it lacks; `None` when origin has no
    // such branch.
    pub ahead_behind: Option<(usize, usize)>,
    // Uncommitted changes to tracked files.
    pub dirty: bool,
}

/// `BranchSync` of the branch checked out in `worktree`. Blocking.
pub fn branch_sync(worktree: &Path) -> Result<BranchSync, String> {
    let dirty = has_changes(worktree)?;
    let branch = head_branch(worktree);
    let ahead_behind = branch
        .as_deref()
        .filter(|branch| check_branch(worktree, branch).is_ok())
        .and_then(|branch| {
            let local = format!("refs/heads/{branch}");
            let remote = format!("refs/remotes/origin/{branch}");
            Some((
                count_missing(worktree, &remote, &local)?,
                count_missing(worktree, &local, &remote)?,
            ))
        });
    let head = git(
        worktree,
        &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
    );
    // `origin/HEAD` is only set by a clone: else the usual names.
    let default = match head {
        Ok(head) => head.trim().strip_prefix("origin/").map(str::to_string),
        Err(_) => ["main", "master"]
            .into_iter()
            .find(|name| {
                let remote = format!("refs/remotes/origin/{name}");
                git(worktree, &["rev-parse", "--verify", "--quiet", &remote]).is_ok()
            })
            .map(str::to_string),
    };
    Ok(BranchSync {
        branch,
        default,
        ahead_behind,
        dirty,
    })
}

/// Commits of ref `of` that ref `into` lacks; `None` when either isn't there.
fn count_missing(dir: &Path, into: &str, of: &str) -> Option<usize> {
    let range = format!("{into}..{of}");
    let count = git(dir, &["rev-list", "--count", &range, "--"]).ok()?;
    count.trim().parse().ok()
}

/// What `pull_ff` / `fast_forward` did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Pulled {
    UpToDate,
    // Fast-forwarded by that many commits.
    FastForwarded(usize),
}

/// Fetches `origin`'s `branch`, then `fast_forward`s it in `worktree`. Blocking (network).
pub fn pull_ff(worktree: &Path, branch: &str) -> Result<Pulled, String> {
    fetch_branch(worktree, branch)?;
    fast_forward(worktree, branch)
}

/// Fast-forwards `branch`, checked out in `worktree`, to `origin/<branch>` as last fetched
/// (`git merge --ff-only`, never forced). Refused, in plain words, with uncommitted changes or
/// when both have commits the other lacks. Blocking.
pub fn fast_forward(worktree: &Path, branch: &str) -> Result<Pulled, String> {
    check_branch(worktree, branch)?;
    if head_branch(worktree).as_deref() != Some(branch) {
        return Err(format!(
            "{branch} isn't checked out in {}",
            crate::paths::home_relative(worktree)
        ));
    }
    let (local, remote) = (
        format!("refs/heads/{branch}"),
        format!("refs/remotes/origin/{branch}"),
    );
    let behind = count_missing(worktree, &local, &remote)
        .ok_or_else(|| format!("origin has no branch {branch}"))?;
    if behind == 0 {
        return Ok(Pulled::UpToDate);
    }
    if has_changes(worktree)? {
        return Err(format!(
            "{branch} has uncommitted changes in {}: commit or stash them, then pull again",
            crate::paths::home_relative(worktree)
        ));
    }
    if count_missing(worktree, &remote, &local).unwrap_or(0) > 0 {
        return Err(format!(
            "{branch} and origin/{branch} both have commits the other lacks: ask its agent to \
            merge origin/{branch} (or merge it in {})",
            crate::paths::home_relative(worktree)
        ));
    }
    git(worktree, &["merge", "--ff-only", "--quiet", &remote])
        .map_err(|err| format!("Couldn't fast-forward {branch}: {err}"))?;
    Ok(Pulled::FastForwarded(behind))
}

/// Moves local `branch`, checked out in no worktree, to `origin/<branch>` as last fetched when
/// it's only behind it (no checkout, never forced); whether it moved. Blocking.
pub fn fast_forward_ref(dir: &Path, branch: &str) -> Result<bool, String> {
    check_branch(dir, branch)?;
    let (local, remote) = (
        format!("refs/heads/{branch}"),
        format!("refs/remotes/origin/{branch}"),
    );
    if !ref_lacks_commits_of(dir, &local, &remote) || ref_lacks_commits_of(dir, &remote, &local) {
        return Ok(false);
    }
    let old = git(dir, &["rev-parse", "--verify", &local])?;
    // The old value guards against the branch moving meanwhile.
    git(
        dir,
        &[
            "update-ref",
            "-m",
            "fast-forward",
            &local,
            &remote,
            old.trim(),
        ],
    )?;
    Ok(true)
}

/// Whether the worktree at `dir` has uncommitted changes to tracked files. Blocking.
pub fn has_changes(dir: &Path) -> Result<bool, String> {
    let changed = git(dir, &["status", "--porcelain", "--untracked-files=no"])?;
    Ok(!changed.trim().is_empty())
}

/// What `merge` did.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Merged {
    // Nothing to merge: `HEAD` had it all.
    UpToDate,
    // Merged (or fast-forwarded) cleanly.
    Clean,
    // It conflicted, and was aborted: the worktree is as before.
    Conflict,
}

/// Merges ref `from` (a full name, e.g. `refs/remotes/origin/main`, so no tag of the same name
/// is taken instead) into the branch checked out at `dir`, a merge commit saying `message`; a
/// conflicting merge is aborted. Blocking.
pub fn merge(dir: &Path, from: &str, message: &str) -> Result<Merged, String> {
    if from.starts_with('-') {
        return Err(format!("Invalid ref: {from}"));
    }
    let before = git(dir, &["rev-parse", "HEAD"])?;
    if let Err(err) = git(dir, &["merge", "--no-edit", "-m", message, from]) {
        // A conflict leaves MERGE_HEAD; any other failure (e.g. untracked files in the way)
        // leaves nothing to abort.
        if git(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).is_ok() {
            git(dir, &["merge", "--abort"])
                .map_err(|abort| format!("Merging conflicted, and aborting it failed: {abort}"))?;
            return Ok(Merged::Conflict);
        }
        return Err(err);
    }
    let after = git(dir, &["rev-parse", "HEAD"])?;
    Ok(if before == after {
        Merged::UpToDate
    } else {
        Merged::Clean
    })
}

/// Pushes local branch `branch` to the same branch of `remote`; never forced. Blocking
/// (network).
pub fn push_branch(dir: &Path, remote: &str, branch: &str) -> Result<(), String> {
    check_branch(dir, branch)?;
    if remote.starts_with('-') {
        return Err(format!("Invalid remote name: {remote}"));
    }
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    git(dir, &["push", "--quiet", "--", remote, &refspec])
        .map(|_| ())
        .map_err(|err| format!("Pushing {branch} failed: {err}"))
}

/// Whether `remote` has branch `branch` (`git ls-remote`). Blocking (network).
pub fn remote_has_branch(dir: &Path, remote: &str, branch: &str) -> Result<bool, String> {
    check_branch(dir, branch)?;
    if remote.starts_with('-') {
        return Err(format!("Invalid remote name: {remote}"));
    }
    let local = format!("refs/heads/{branch}");
    let heads = git(dir, &["ls-remote", "--heads", remote, &local])?;
    Ok(!heads.trim().is_empty())
}

/// Checks `branch` can name a branch (and a folder under `.claude/worktrees`).
pub fn check_branch(dir: &Path, branch: &str) -> Result<(), String> {
    let invalid = || format!("Invalid branch name: {branch}");
    // A leading dash would be read as an option. check-ref-format also rejects `..` and
    // components starting with `.`, so the folder can't end up outside `.claude/worktrees`.
    if branch.starts_with('-') {
        return Err(invalid());
    }
    git(dir, &["check-ref-format", "--branch", branch]).map_err(|_| invalid())?;
    Ok(())
}

/// The main worktree of the repo containing `dir`, and the folder (not there yet) for a new
/// worktree of `branch`: `<main>/.claude/worktrees/<branch, '/' as '-'>`.
fn new_worktree_path(dir: &Path, branch: &str) -> Result<(PathBuf, PathBuf), String> {
    check_branch(dir, branch)?;
    let main = main_worktree(dir)?;
    let path = main
        .join(".claude")
        .join("worktrees")
        .join(branch.replace('/', "-"));
    if path.exists() {
        return Err(format!("{} already exists", path.display()));
    }
    Ok((main, path))
}

/// What removing a worktree would lose, shown in the confirm.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WorktreeLoss {
    // Changed and untracked files (`git status` entries).
    pub changes: usize,
    // Commits on its HEAD not on any other branch or remote: gone if the branch is deleted.
    pub unique_commits: usize,
}

/// Uncommitted changes and branch-only commits in `worktree`.
pub fn worktree_loss(worktree: &Worktree) -> Result<WorktreeLoss, String> {
    let dir = &worktree.path;
    let changes = git(dir, &["status", "--porcelain"])?.lines().count();
    // A repo without commits has nothing to lose here.
    if git(dir, &["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]).is_err() {
        return Ok(WorktreeLoss {
            changes,
            unique_commits: 0,
        });
    }
    let mut args = vec!["rev-list", "--count", "HEAD", "--not"];
    // The worktree's own branch would otherwise count as "another branch" keeping them. With
    // --branches the pattern is the bare name; branch names can't hold glob characters.
    let exclude = worktree
        .branch
        .as_ref()
        .map(|branch| format!("--exclude={branch}"));
    args.extend(exclude.as_deref());
    args.extend(["--branches", "--remotes"]);
    let unique_commits = git(dir, &args)?
        .trim()
        .parse()
        .map_err(|_| "bad rev-list output")?;
    Ok(WorktreeLoss {
        changes,
        unique_commits,
    })
}

/// Removes `worktree` (discarding its changes) and, with `delete_branch`, its branch; run
/// from the main worktree of the repo containing `dir`.
pub fn remove_worktree(dir: &Path, worktree: &Worktree, delete_branch: bool) -> Result<(), String> {
    let main = main_worktree(dir)?;
    let args = remove_worktree_args(worktree).ok_or("Worktree path isn't valid UTF-8")?;
    git(&main, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if delete_branch && let Some(branch) = &worktree.branch {
        let args = delete_branch_args(branch);
        git(&main, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    }
    Ok(())
}

/// Folder of the main worktree of the repo containing `dir`.
pub fn main_worktree(dir: &Path) -> Result<PathBuf, String> {
    Ok(worktrees(dir)?
        .into_iter()
        .next()
        .ok_or("No worktrees found")?
        .path)
}

/// Args (after `git`) that remove `worktree`, run from the main worktree; the app shows them
/// for the user to run too. `None` for a path that isn't UTF-8.
pub fn remove_worktree_args(worktree: &Worktree) -> Option<Vec<String>> {
    // The user confirmed losing changes; a second --force also removes a locked one.
    let mut args = vec!["worktree", "remove", "--force"];
    if worktree.locked {
        args.push("--force");
    }
    args.push(worktree.path.to_str()?);
    Some(args.into_iter().map(String::from).collect())
}

/// Args (after `git`) that delete `branch`, with its commits: -D, as the user confirmed.
pub fn delete_branch_args(branch: &str) -> Vec<String> {
    ["branch", "-D", branch].map(String::from).to_vec()
}

/// Parses `git worktree list --porcelain`: blank-line separated records of `key value` lines.
/// Bare repos have no files to show and are skipped.
pub fn parse_worktrees(text: &str) -> Vec<Worktree> {
    text.split("\n\n")
        .filter_map(|record| {
            let mut path = None;
            let mut branch = None;
            let mut locked = false;
            for line in record.lines() {
                if let Some(rest) = line.strip_prefix("worktree ") {
                    path = Some(PathBuf::from(rest));
                } else if let Some(rest) = line.strip_prefix("branch ") {
                    branch = Some(rest.strip_prefix("refs/heads/").unwrap_or(rest).to_string());
                } else if line == "bare" {
                    return None;
                } else if line == "locked" || line.starts_with("locked ") {
                    locked = true;
                }
            }
            Some(Worktree {
                path: path?,
                branch,
                locked,
                subagent: None,
            })
        })
        .collect()
}

/// Classifies each line of `git diff` output.
pub fn parse(diff: &str) -> Vec<DiffLine> {
    // Header lines like `--- a/x` / `+++ b/x` must not be taken for removed/added lines.
    let mut in_header = false;
    diff.lines()
        .map(|line| {
            let kind = if line.starts_with("diff --git ") {
                in_header = true;
                LineKind::File
            } else if line.starts_with("@@") {
                in_header = false;
                LineKind::Hunk
            } else if in_header {
                LineKind::Meta
            } else if line.starts_with('+') {
                LineKind::Added
            } else if line.starts_with('-') {
                LineKind::Removed
            } else {
                LineKind::Context
            };
            DiffLine {
                kind,
                text: line.to_string(),
            }
        })
        .collect()
}

/// Old and new file line number of each line, counted from the hunk headers. Lines outside
/// hunks (headers, meta, `\ No newline` notes) get none.
pub fn line_numbers(lines: &[DiffLine]) -> Vec<(Option<u32>, Option<u32>)> {
    // Next old/new line number; None outside a hunk.
    let mut next: Option<(u32, u32)> = None;
    lines
        .iter()
        .map(|line| {
            let Some((old, new)) = &mut next else {
                if line.kind == LineKind::Hunk {
                    next = hunk_starts(&line.text);
                }
                return (None, None);
            };
            match line.kind {
                LineKind::Hunk => {
                    next = hunk_starts(&line.text);
                    (None, None)
                }
                LineKind::File | LineKind::Meta => {
                    next = None;
                    (None, None)
                }
                LineKind::Removed => {
                    *old += 1;
                    (Some(*old - 1), None)
                }
                LineKind::Added => {
                    *new += 1;
                    (None, Some(*new - 1))
                }
                // `\ No newline at end of file` is parsed as context but isn't a file line.
                LineKind::Context if line.text.starts_with('\\') => (None, None),
                LineKind::Context => {
                    *old += 1;
                    *new += 1;
                    (Some(*old - 1), Some(*new - 1))
                }
            }
        })
        .collect()
}

/// Start lines from a `@@ -old[,n] +new[,n] @@` header. An empty side's start is off by one
/// (see `hunk_ranges`), but it gets no lines to number.
fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    hunk_ranges(header).map(|(old, new)| (old.start, new.start))
}

/// Old and new line ranges (1-based, end exclusive) from a `@@ -old[,n] +new[,n] @@` header.
/// An empty side (`,0`) names the line before, so its empty range sits after that line.
pub fn hunk_ranges(header: &str) -> Option<(Range<u32>, Range<u32>)> {
    let range = |text: &str| -> Option<Range<u32>> {
        let (start, count): (u32, u32) = match text.split_once(',') {
            Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
            None => (text.parse().ok()?, 1),
        };
        Some(if count == 0 {
            start + 1..start + 1
        } else {
            start..start + count
        })
    };
    let mut ranges = header.strip_prefix("@@ -")?.split(' ');
    let old = range(ranges.next()?)?;
    let new = range(ranges.next()?.strip_prefix('+')?)?;
    Some((old, new))
}

/// Unchanged lines of a file above, between or below its hunks that aren't shown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gap {
    pub path: String,
    // New-side line numbers, 1-based, end exclusive; never empty.
    pub lines: Range<u32>,
    // Index in `WithContext::lines` the gap sits before (where its expander row goes).
    pub at: usize,
    // Starts at the file's first line / ends at its last: nothing to continue on that side.
    pub top: bool,
    pub bottom: bool,
}

/// Diff lines with extra context lines spliced in; see `with_context`.
#[derive(Debug, Default)]
pub struct WithContext {
    pub lines: Vec<DiffLine>,
    // Old and new line number of each of `lines`, as `line_numbers` gives them.
    pub numbers: Vec<(Option<u32>, Option<u32>)>,
    pub gaps: Vec<Gap>,
    // Hunk headers (indices in `lines`) with nothing hidden above them anymore, so the hunk
    // reads as one with what's above.
    pub merged: Vec<usize>,
}

/// `lines` plus, per file, its `revealed` new-side lines between its hunks as context lines,
/// taken from `files` (working-tree contents by path). Every revealed line shows; each run of
/// lines left hidden is a gap.
pub fn with_context(
    lines: &[DiffLine],
    files: &HashMap<String, Vec<String>>,
    revealed: &HashMap<String, Vec<Range<u32>>>,
) -> WithContext {
    let numbers = line_numbers(lines);
    let mut out = WithContext::default();
    let mut start = 0;
    while start < lines.len() {
        let end = lines[start + 1..]
            .iter()
            .position(|line| line.kind == LineKind::File)
            .map_or(lines.len(), |offset| start + 1 + offset);
        let file = &lines[start..end];
        // Only when the hunks agree with the file read: it may have changed since, or a git
        // filter may show something other than what's on disk.
        let content = file_path(file).and_then(|path| {
            let content = files.get(&path)?;
            hunks_match(file, &numbers[start..end], content).then_some((path, content))
        });
        let Some((path, content)) = content else {
            out.lines.extend_from_slice(file);
            out.numbers.extend_from_slice(&numbers[start..end]);
            start = end;
            continue;
        };
        let shown = revealed.get(&path).map_or(&[][..], Vec::as_slice);
        // New-side line after the previous hunk, and old minus new line number past it.
        let mut next = 1;
        let mut delta = 0;
        let mut first = true;
        for ix in start..end {
            if lines[ix].kind == LineKind::Hunk
                && let Some((old, new)) = hunk_ranges(&lines[ix].text)
            {
                let gap = Gap {
                    path: path.clone(),
                    lines: next..new.start.max(next),
                    at: 0,
                    top: first,
                    bottom: false,
                };
                let gap_delta = i64::from(old.start) - i64::from(new.start);
                if out.push_gap(gap, gap_delta, content, shown) {
                    out.merged.push(out.lines.len());
                }
                next = new.end;
                delta = i64::from(old.end) - i64::from(new.end);
                first = false;
            }
            out.lines.push(lines[ix].clone());
            out.numbers.push(numbers[ix]);
        }
        if !first {
            let last = content.len() as u32 + 1;
            let gap = Gap {
                path,
                lines: next..last.max(next),
                at: 0,
                top: false,
                bottom: true,
            };
            out.push_gap(gap, delta, content, shown);
        }
        start = end;
    }
    out
}

impl WithContext {
    /// Adds the shown lines of `gap` (old line = new + `delta`); each run of lines still
    /// hidden is kept in `gaps`. Returns whether the gap had lines and all are shown now.
    fn push_gap(&mut self, gap: Gap, delta: i64, content: &[String], shown: &[Range<u32>]) -> bool {
        let lines = gap.lines.clone();
        if lines.is_empty() {
            return false;
        }
        let is_shown = |n: u32| shown.iter().any(|range| range.contains(&n));
        let mut all_shown = true;
        let mut start = lines.start;
        while start < lines.end {
            let end = (start..lines.end)
                .find(|&n| is_shown(n) != is_shown(start))
                .unwrap_or(lines.end);
            if is_shown(start) {
                for n in start..end {
                    let text = content.get(n as usize - 1).map_or("", String::as_str);
                    self.lines.push(DiffLine {
                        kind: LineKind::Context,
                        text: format!(" {text}"),
                    });
                    self.numbers
                        .push((u32::try_from(i64::from(n) + delta).ok(), Some(n)));
                }
            } else {
                all_shown = false;
                // Only the run touching the file's start / end has nothing on that side.
                self.gaps.push(Gap {
                    path: gap.path.clone(),
                    lines: start..end,
                    at: self.lines.len(),
                    top: gap.top && start == lines.start,
                    bottom: gap.bottom && end == lines.end,
                });
            }
            start = end;
        }
        all_shown
    }
}

/// Whether every new-side line of `file`'s hunks reads the same in `content`.
fn hunks_match(
    file: &[DiffLine],
    numbers: &[(Option<u32>, Option<u32>)],
    content: &[String],
) -> bool {
    file.iter().zip(numbers).all(|(line, &(_, new))| match new {
        Some(n) => content.get(n as usize - 1).map(String::as_str) == line.text.get(1..),
        None => true,
    })
}

/// Repo-relative paths of the files in `lines` that may have more lines to show around their
/// hunks: changed files that still exist, not added or deleted ones.
pub fn expandable_paths(lines: &[DiffLine]) -> Vec<String> {
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&ix| lines[ix].kind == LineKind::File)
        .collect();
    starts
        .iter()
        .enumerate()
        .filter_map(|(n, &start)| {
            let file = &lines[start..starts.get(n + 1).copied().unwrap_or(lines.len())];
            let whole = file.iter().any(|line| {
                line.kind == LineKind::Meta
                    && (line.text.starts_with("new file")
                        || line.text.starts_with("deleted file")
                        || line.text == "+++ /dev/null")
            });
            let has_hunks = file.iter().any(|line| line.kind == LineKind::Hunk);
            (has_hunks && !whole).then(|| file_path(file)).flatten()
        })
        .collect()
}

/// Lines of the working-tree file at `path` (repo-relative, from git output) in `root`, for
/// context around its hunks. None if it would leave the repo, isn't a regular file, or is big
/// or binary.
pub fn file_lines(root: &Path, path: &str) -> Option<Vec<String>> {
    let relative = Path::new(path);
    if !relative
        .components()
        .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let full = root.join(relative);
    // symlink_metadata so a symlink is never followed (it could point outside the repo).
    let meta = std::fs::symlink_metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_SIZE {
        return None;
    }
    // A symlinked folder on the way could still lead outside.
    if !full
        .canonicalize()
        .ok()?
        .starts_with(root.canonicalize().ok()?)
    {
        return None;
    }
    let bytes = std::fs::read(&full).ok()?;
    // Same heuristic as git: a NUL byte means binary.
    if bytes.contains(&0) {
        return None;
    }
    Some(
        String::from_utf8_lossy(&bytes)
            .lines()
            .map(str::to_string)
            .collect(),
    )
}

/// Repo-relative path of the file whose diff is `file` (starting at its `diff --git` line).
pub fn file_path(file: &[DiffLine]) -> Option<String> {
    // Header lines name the new path unambiguously, even for renames and paths with spaces.
    for line in file
        .iter()
        .skip(1)
        .take_while(|line| line.kind == LineKind::Meta)
    {
        if let Some(path) = line.text.strip_prefix("rename to ") {
            return Some(path.to_string());
        }
        if let Some(path) = line.text.strip_prefix("+++ b/") {
            return Some(path.to_string());
        }
        // Deleted files have `+++ /dev/null`; the old path is all there is.
        if let Some(path) = line.text.strip_prefix("--- a/")
            && file.iter().any(|line| line.text == "+++ /dev/null")
        {
            return Some(path.to_string());
        }
    }
    // Otherwise (mode-only/binary changes, untracked files) the header is `a/<path> b/<path>`
    // with the same path twice, so it splits in the middle.
    let rest = file.first()?.text.strip_prefix("diff --git a/")?;
    let len = rest.len().checked_sub(3)? / 2;
    let (old, new) = (rest.get(..len)?, rest.get(len..)?);
    (new.strip_prefix(" b/") == Some(old)).then(|| old.to_string())
}

/// Shows an untracked file as all-added, in the same shape as `git diff` output.
fn untracked_file(root: &Path, path: &str) -> Vec<DiffLine> {
    let line = |kind, text: String| DiffLine { kind, text };
    let mut lines = vec![
        line(LineKind::File, format!("diff --git a/{path} b/{path}")),
        line(LineKind::Meta, "new file (untracked)".to_string()),
    ];
    let full = root.join(path);
    // symlink_metadata so a symlink is never followed (it could point outside the repo).
    let note = match std::fs::symlink_metadata(&full) {
        Err(err) => Some(format!("unreadable: {err}")),
        Ok(meta) if !meta.is_file() => Some("not a regular file".to_string()),
        Ok(meta) if meta.len() > MAX_FILE_SIZE => Some("file too large to show".to_string()),
        Ok(_) => None,
    };
    if let Some(note) = note {
        lines.push(line(LineKind::Meta, note));
        return lines;
    }
    let bytes = match std::fs::read(&full) {
        Ok(bytes) => bytes,
        Err(err) => {
            lines.push(line(LineKind::Meta, format!("unreadable: {err}")));
            return lines;
        }
    };
    // Same heuristic as git: a NUL byte means binary.
    if bytes.contains(&0) {
        lines.push(line(LineKind::Meta, "binary file".to_string()));
        return lines;
    }
    let text = String::from_utf8_lossy(&bytes);
    let count = text.lines().count();
    if count > 0 {
        lines.push(line(LineKind::Hunk, format!("@@ -0,0 +1,{count} @@")));
        lines.extend(text.lines().map(|l| line(LineKind::Added, format!("+{l}"))));
    }
    lines
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        // Repo config is untrusted: an fsmonitor hook would run an arbitrary command.
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        // Read-only: never refresh .git/index as a side effect. That would race the user's own
        // git commands and wake the diff panel's file watcher, refreshing in a loop.
        .arg("--no-optional-locks")
        .args(args)
        // No terminal to answer a fetch's password prompt in: fail instead of hanging.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_classifies_lines() {
        let diff = "\
diff --git a/f.txt b/f.txt
index 1111111..2222222 100644
--- a/f.txt
+++ b/f.txt
@@ -1,2 +1,2 @@
 same
-old
+new
\\ No newline at end of file";
        let kinds: Vec<_> = parse(diff).into_iter().map(|line| line.kind).collect();
        use LineKind::*;
        assert_eq!(
            kinds,
            [
                File, Meta, Meta, Meta, Hunk, Context, Removed, Added, Context
            ]
        );
    }

    #[test]
    fn parse_log_reads_records() {
        let text = "1111\x1f11\x1fAnn Lee\x1f2 hours ago\x1ffix: a \"quoted\" | odd\x1fsubject\x1e\n\
            2222\x1f22\x1fBo\x1f3 days ago\x1f\x1e\n";
        let commits = parse_log(text);
        assert_eq!(commits.len(), 2);
        assert_eq!(commits[0].sha, "1111");
        assert_eq!(commits[0].short_sha, "11");
        assert_eq!(commits[0].author, "Ann Lee");
        assert_eq!(commits[0].date, "2 hours ago");
        // A separator in the subject stays in it.
        assert_eq!(commits[0].subject, "fix: a \"quoted\" | odd\x1fsubject");
        assert_eq!(commits[1].subject, "");
        assert!(parse_log("").is_empty());
    }

    #[test]
    fn diff_mode_saves_a_commit_and_reads_older_modes() {
        let commit = DiffMode::Commit("abc123".to_string());
        let json = serde_json::to_string(&commit).unwrap();
        assert_eq!(json, r#"{"commit":"abc123"}"#);
        assert_eq!(serde_json::from_str::<DiffMode>(&json).unwrap(), commit);
        // As saved before commit mode existed.
        assert_eq!(
            serde_json::from_str::<DiffMode>(r#""uncommitted""#).unwrap(),
            DiffMode::Uncommitted
        );
        assert_eq!(
            serde_json::from_str::<DiffMode>(r#""branch""#).unwrap(),
            DiffMode::Branch
        );
    }

    #[test]
    fn commit_ids_must_be_hex() {
        let root = Path::new("/nonexistent");
        for sha in ["", "abc", "--output=x", "HEAD", "abcd^", &"a".repeat(41)] {
            let err = commit_diff(root, sha).unwrap_err();
            assert!(err.starts_with("Not a commit id"), "{sha}: {err}");
        }
    }

    #[test]
    fn line_numbers_follow_hunk_headers() {
        let diff = "\
diff --git a/f.txt b/f.txt
--- a/f.txt
+++ b/f.txt
@@ -3,3 +3,3 @@ fn main
 same
-old
+new
+more
@@ -10 +11 @@
-x
\\ No newline at end of file";
        let numbers = line_numbers(&parse(diff));
        assert_eq!(
            numbers,
            [
                (None, None),
                (None, None),
                (None, None),
                (None, None),
                (Some(3), Some(3)),
                (Some(4), None),
                (None, Some(4)),
                (None, Some(5)),
                (None, None),
                (Some(10), None),
                (None, None),
            ]
        );
    }

    fn path_of(diff: &str) -> Option<String> {
        file_path(&parse(diff))
    }

    #[test]
    fn file_path_from_headers() {
        let modified = "diff --git a/my dir/f.txt b/my dir/f.txt\nindex 1..2 100644\n\
            --- a/my dir/f.txt\n+++ b/my dir/f.txt\n@@ -1 +1 @@\n-x\n+y";
        assert_eq!(path_of(modified).as_deref(), Some("my dir/f.txt"));

        let renamed = "diff --git a/old.txt b/new.txt\nsimilarity index 100%\n\
            rename from old.txt\nrename to new.txt";
        assert_eq!(path_of(renamed).as_deref(), Some("new.txt"));

        let deleted = "diff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n\
            --- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x";
        assert_eq!(path_of(deleted).as_deref(), Some("gone.txt"));

        let binary = "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ";
        assert_eq!(path_of(binary).as_deref(), Some("i.png"));
    }

    #[test]
    fn short_name_cuts_claude_agent_ids() {
        let worktree = |branch: &str| Worktree {
            path: PathBuf::from("/repo/.claude/worktrees/x"),
            branch: Some(branch.to_string()),
            locked: false,
            subagent: None,
        };
        assert_eq!(
            worktree("worktree-agent-afca433bed299c078").short_name(),
            "agent-afca433b…"
        );
        assert_eq!(worktree("worktree-agent-ab12").short_name(), "agent-ab12");
        assert_eq!(worktree("fixes-001").short_name(), "fixes-001");
    }

    #[test]
    fn parse_worktrees_reads_records() {
        let text = "worktree /repo/main\nHEAD 1111\nbranch refs/heads/main\n\n\
            worktree /repo/feat\nHEAD 2222\nbranch refs/heads/feat/login\nlocked\n\n\
            worktree /repo/detached\nHEAD 3333\ndetached\n\n\
            worktree /repo/bare.git\nbare\n";
        let worktrees = parse_worktrees(text);
        let names: Vec<_> = worktrees.iter().map(Worktree::name).collect();
        assert_eq!(names, ["main", "feat/login", "detached"]);
        assert_eq!(worktrees[1].path, PathBuf::from("/repo/feat"));
        assert_eq!(worktrees[2].branch, None);
        assert_eq!(
            worktrees.iter().map(|w| w.locked).collect::<Vec<_>>(),
            [false, true, false]
        );
    }

    #[test]
    fn parse_binary_change_is_header_only() {
        let diff = "diff --git a/i.png b/i.png\nBinary files a/i.png and b/i.png differ";
        let kinds: Vec<_> = parse(diff).into_iter().map(|line| line.kind).collect();
        assert_eq!(kinds, [LineKind::File, LineKind::Meta]);
    }

    #[test]
    fn hunk_ranges_place_empty_sides_after_the_named_line() {
        assert_eq!(hunk_ranges("@@ -3,2 +3,4 @@ fn"), Some((3..5, 3..7)));
        assert_eq!(hunk_ranges("@@ -7 +7 @@"), Some((7..8, 7..8)));
        assert_eq!(hunk_ranges("@@ -5,0 +6,2 @@"), Some((6..6, 6..8)));
        assert_eq!(hunk_ranges("@@ -0,0 +1 @@"), Some((1..1, 1..2)));
    }

    // l1..l10, with l4 changed to x (one hunk without context lines).
    fn small_diff() -> (Vec<DiffLine>, HashMap<String, Vec<String>>) {
        let lines = parse("diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -4 +4,2 @@\n-l4\n+x\n+y");
        let mut content: Vec<String> = (1..=10).map(|n| format!("l{n}")).collect();
        content.splice(3..4, ["x".to_string(), "y".to_string()]);
        (lines, HashMap::from([("f".to_string(), content)]))
    }

    #[test]
    fn with_context_reports_gaps_around_hunks() {
        let (lines, files) = small_diff();
        let out = with_context(&lines, &files, &HashMap::new());
        assert_eq!(out.lines, lines);
        let gaps: Vec<_> = out
            .gaps
            .iter()
            .map(|gap| (gap.lines.clone(), gap.at, gap.top, gap.bottom))
            .collect();
        // Top gap before the hunk header, bottom one after the last line.
        assert_eq!(gaps, [(1..4, 3, true, false), (6..12, 7, false, true)]);
        assert!(out.merged.is_empty());
    }

    #[test]
    fn with_context_splices_revealed_lines_with_numbers() {
        let (lines, files) = small_diff();
        let revealed = HashMap::from([("f".to_string(), vec![3..4, 6..8, 11..12])]);
        let out = with_context(&lines, &files, &revealed);
        let shown: Vec<_> = out
            .lines
            .iter()
            .zip(&out.numbers)
            .filter(|(line, _)| line.kind == LineKind::Context)
            .map(|(line, &numbers)| (line.text.as_str(), numbers))
            .collect();
        // New line n is old line n - 1 below the hunk, which added a line.
        assert_eq!(
            shown,
            [
                (" l3", (Some(3), Some(3))),
                (" l5", (Some(5), Some(6))),
                (" l6", (Some(6), Some(7))),
                (" l10", (Some(10), Some(11))),
            ]
        );
        let gaps: Vec<_> = out.gaps.iter().map(|gap| gap.lines.clone()).collect();
        assert_eq!(gaps, [1..3, 8..11]);
    }

    #[test]
    fn with_context_shows_revealed_lines_in_the_middle_of_a_gap() {
        // E.g. revealed before the hunks moved: still shown, with hidden runs on both sides.
        let (lines, files) = small_diff();
        let revealed = HashMap::from([("f".to_string(), vec![8..9, 8..9])]);
        let out = with_context(&lines, &files, &revealed);
        assert_eq!(out.lines.last().unwrap().text, " l7");
        assert_eq!(*out.numbers.last().unwrap(), (Some(7), Some(8)));
        let gaps: Vec<_> = out
            .gaps
            .iter()
            .map(|gap| (gap.lines.clone(), gap.at, gap.top, gap.bottom))
            .collect();
        assert_eq!(
            gaps,
            [
                (1..4, 3, true, false),
                (6..8, 7, false, false),
                (9..12, 8, false, true)
            ]
        );
    }

    #[test]
    fn with_context_merges_a_fully_revealed_gap() {
        let (lines, files) = small_diff();
        let revealed = HashMap::from([("f".to_string(), vec![1..2, 2..4])]);
        let out = with_context(&lines, &files, &revealed);
        // l1..l3, then the hunk header, now with nothing hidden above it.
        assert_eq!(out.merged, [6]);
        assert_eq!(out.lines[6].kind, LineKind::Hunk);
        assert_eq!(out.gaps.len(), 1);
    }

    #[test]
    fn with_context_skips_files_that_disagree_with_the_hunks() {
        let (lines, mut files) = small_diff();
        files.get_mut("f").unwrap()[3] = "changed since".to_string();
        let out = with_context(&lines, &files, &HashMap::new());
        assert!(out.gaps.is_empty());
        assert_eq!(out.lines, lines);
    }

    #[test]
    fn expandable_paths_leave_out_added_and_deleted_files() {
        let lines = parse(
            "diff --git a/m b/m\n--- a/m\n+++ b/m\n@@ -1 +1 @@\n-a\n+b\n\
             diff --git a/n b/n\nnew file mode 100644\n--- /dev/null\n+++ b/n\n@@ -0,0 +1 @@\n+x\n\
             diff --git a/d b/d\ndeleted file mode 100644\n--- a/d\n+++ /dev/null\n@@ -1 +0,0 @@\n-x",
        );
        assert_eq!(expandable_paths(&lines), ["m"]);
    }

    #[test]
    fn file_lines_stay_inside_the_repo() {
        let root = std::env::temp_dir().join(format!("plex-git-lines-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("sub")).unwrap();
        std::fs::write(root.join("sub/f.txt"), "a\nb\n").unwrap();
        assert_eq!(
            file_lines(&root, "sub/f.txt"),
            Some(vec!["a".to_string(), "b".to_string()])
        );
        assert_eq!(file_lines(&root, "../f.txt"), None);
        assert_eq!(file_lines(&root, "/etc/hosts"), None);
        std::os::unix::fs::symlink(root.join("sub/f.txt"), root.join("link")).unwrap();
        assert_eq!(file_lines(&root, "link"), None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
