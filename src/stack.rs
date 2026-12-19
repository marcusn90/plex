//! Stacked PRs (docs/GITHUB.md, "Stacked PRs"): an agent's branch split into a logic part and a
//! docs/comments part stacked on it, built with git plumbing in a temporary index (the branch
//! and its worktree are never touched). Hunks, the patch of the chosen ones, Claude's sorting
//! prompt and answer, and the git calls. No gpui.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};

use crate::git;

// Context lines around each change: one, so a doc comment right above a changed line is a hunk
// of its own (git merges changes closer than twice this into one hunk).
const CONTEXT: &str = "--unified=1";
// The most of one hunk put in Claude's prompt; the rest is cut.
const MAX_PROMPT_HUNK_LINES: usize = 60;
// The most of all hunks put in the prompt; hunks past it stay on the logic side.
const MAX_PROMPT_BYTES: usize = 150_000;

/// Which part of the stack a hunk goes to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Logic,
    Docs,
}

impl Side {
    pub fn other(self) -> Side {
        match self {
            Side::Logic => Side::Docs,
            Side::Docs => Side::Logic,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Side::Logic => "Logic",
            Side::Docs => "Docs & comments",
        }
    }
}

/// A task agent's branch split into stacked PRs; saved with the agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stack {
    // The branch the bottom part's PR merges into (the repo's default branch).
    pub base: String,
    // Bottom first; each part's PR merges into the one below. Two for now (logic, docs), a
    // list so more layers can come later.
    pub parts: Vec<StackPart>,
    // The side each hunk was put on, by `Hunk::key`, so a re-split keeps it.
    pub sides: BTreeMap<String, Side>,
    // Its parts' PRs were linked into a stack on GitHub (`gh stack link`): GitHub then rebases
    // the top part itself once the bottom one merges, so Restack isn't offered.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
}

/// One branch of a stack.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StackPart {
    pub branch: String,
    // The hunks it adds over the part below.
    pub side: Side,
    // Its PR, once made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
}

impl Stack {
    /// A new stack of `branch` onto `base`: `<branch>-core` with the logic, `<branch>-docs` on it.
    pub fn new(base: &str, branch: &str) -> Self {
        let part = |suffix: &str, side| StackPart {
            branch: format!("{branch}-{suffix}"),
            side,
            ..StackPart::default()
        };
        Self {
            base: base.to_string(),
            parts: vec![part("core", Side::Logic), part("docs", Side::Docs)],
            sides: BTreeMap::new(),
            linked: false,
        }
    }

    /// The branch part `ix`'s PR merges into: the part below, the base for the bottom one.
    pub fn part_base(&self, ix: usize) -> &str {
        match ix.checked_sub(1).and_then(|below| self.parts.get(below)) {
            Some(below) => &below.branch,
            None => &self.base,
        }
    }
}

/// One hunk of a branch's diff, or a file change without hunks (binary, mode only).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hunk {
    pub path: String,
    // Its file's header lines (`diff --git` to `+++`), with their line ends.
    pub header: String,
    // `@@` line and body, with their line ends; empty for a file change without hunks.
    pub body: String,
    // File path + a hash of its content (not its line numbers), to find it again in a re-split.
    pub key: String,
}

impl Hunk {
    /// Its lines (header lines only without a body), as the diff view classifies them.
    pub fn lines(&self) -> Vec<git::DiffLine> {
        let text = if self.body.is_empty() {
            &self.header
        } else {
            &self.body
        };
        git::parse(text)
    }
}

/// The hunks of `git diff` output, in order, a file's hunks each with its header.
pub fn parse_hunks(diff: &str) -> Vec<Hunk> {
    // Per file: header, then its hunks.
    let mut files: Vec<(String, Vec<String>)> = Vec::new();
    for line in diff.split_inclusive('\n') {
        if line.starts_with("diff --git ") {
            files.push((line.to_string(), Vec::new()));
            continue;
        }
        let Some((header, hunks)) = files.last_mut() else {
            continue;
        };
        // Body lines start with ' ', '+', '-' or '\', so a hunk can't hold either line start.
        if line.starts_with("@@") {
            hunks.push(line.to_string());
        } else if let Some(hunk) = hunks.last_mut() {
            hunk.push_str(line);
        } else {
            header.push_str(line);
        }
    }
    let mut out = Vec::new();
    for (header, hunks) in files {
        let path = git::file_path(&git::parse(&header))
            .unwrap_or_else(|| header.lines().next().unwrap_or_default().to_string());
        if hunks.is_empty() {
            let key = key(&path, &header);
            out.push(Hunk {
                path,
                header,
                body: String::new(),
                key,
            });
            continue;
        }
        for body in hunks {
            // Without its `@@` line: line numbers move when hunks above change.
            let content = body.split_once('\n').map_or("", |(_, rest)| rest);
            out.push(Hunk {
                path: path.clone(),
                header: header.clone(),
                key: key(&path, content),
                body,
            });
        }
    }
    out
}

/// `path#<64-bit FNV-1a of path and content>`: stable across runs and Rust versions (it's saved).
fn key(path: &str, content: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes().chain([0]).chain(content.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{path}#{hash:016x}")
}

/// A patch of the hunks of `hunks` where `take` is true, for `git apply` onto the diff's old
/// side: each file's header once, then its hunks, their new-side starts moved for the hunks left
/// out above them.
pub fn patch(hunks: &[Hunk], take: &[bool]) -> String {
    let mut out = String::new();
    let mut ix = 0;
    while ix < hunks.len() {
        // `parse_hunks` keeps a file's hunks together, each with the same header.
        let end = (ix..hunks.len())
            .find(|&n| hunks[n].header != hunks[ix].header)
            .unwrap_or(hunks.len());
        let chosen: Vec<&Hunk> = (ix..end)
            .filter(|&n| take.get(n).copied().unwrap_or(false))
            .map(|n| &hunks[n])
            .collect();
        if !chosen.is_empty() {
            out.push_str(&hunks[ix].header);
            // New-side lines minus old-side lines of the hunks taken so far.
            let mut delta: i64 = 0;
            for hunk in chosen {
                let Some((first, rest)) = hunk.body.split_once('\n') else {
                    continue;
                };
                let Some((line, change)) = shift_header(first, delta) else {
                    // Not a hunk header git would write; pass it on unchanged.
                    out.push_str(&hunk.body);
                    continue;
                };
                out.push_str(&line);
                out.push('\n');
                out.push_str(rest);
                delta += change;
            }
        }
        ix = end;
    }
    out
}

/// `@@ -a,b +c,d @@…` with its new-side start set for `delta` more new lines than old ones
/// above it; and new minus old lines of the hunk.
fn shift_header(line: &str, delta: i64) -> Option<(String, i64)> {
    let rest = line.strip_prefix("@@ -")?;
    let (ranges, tail) = rest.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let count = |range: &str| -> Option<(i64, i64)> {
        Some(match range.split_once(',') {
            Some((start, count)) => (start.parse().ok()?, count.parse().ok()?),
            None => (range.parse().ok()?, 1),
        })
    };
    let (old_start, old_count) = count(old)?;
    let (_, new_count) = count(new)?;
    // An empty side's start names the line before it, so compare the lines before the hunk.
    let before = if old_count == 0 {
        old_start
    } else {
        old_start - 1
    };
    let new_before = before + delta;
    let new_start = if new_count == 0 {
        new_before
    } else {
        new_before + 1
    };
    let line = format!("@@ -{old} +{new_start},{new_count} @@{tail}");
    Some((line, new_count - old_count))
}

/// Indices of `hunks` with no side in `sides` (saved by an earlier split): the ones Claude
/// sorts.
pub fn unsorted(hunks: &[Hunk], sides: &BTreeMap<String, Side>) -> Vec<usize> {
    (0..hunks.len())
        .filter(|&ix| !sides.contains_key(&hunks[ix].key))
        .collect()
}

/// The prompt asking Claude Code to sort `hunks` into logic and docs/comments, each by its id
/// `h1`, `h2`, … (its place in `hunks`).
pub fn classify_prompt(hunks: &[&Hunk]) -> String {
    let mut prompt = String::from(
        "A branch's changes are split into two stacked pull requests so reviewers can focus on \
        the logic: one with the logic changes, and one on top of it with the changes that only \
        touch documentation or comments. Sort each hunk below into one of them.\n\n\
        \"docs\": the hunk only changes documentation (Markdown, text docs, changelogs) or \
        comments and doc comments in code, and leaves the program's behavior as it was.\n\
        \"logic\": anything else (code, tests, config, build files), including a hunk that \
        mixes code with comments. When unsure, say \"logic\".\n\n",
    );
    let mut bytes = 0;
    for (ix, hunk) in hunks.iter().enumerate() {
        let mut text = String::new();
        let lines: Vec<&str> = hunk.body.lines().collect();
        for line in lines.iter().take(MAX_PROMPT_HUNK_LINES) {
            text.push_str(line);
            text.push('\n');
        }
        if lines.len() > MAX_PROMPT_HUNK_LINES {
            text.push_str(&format!(
                "[… {} more lines]\n",
                lines.len() - MAX_PROMPT_HUNK_LINES
            ));
        }
        if hunk.body.is_empty() {
            text.push_str("(a file change without text hunks: binary, mode or empty file)\n");
        }
        bytes += text.len();
        if bytes > MAX_PROMPT_BYTES {
            prompt.push_str("[… more hunks not shown: they stay logic]\n\n");
            break;
        }
        prompt.push_str(&format!(
            "<hunk id=\"h{}\" file=\"{}\">\n{text}</hunk>\n\n",
            ix + 1,
            hunk.path
        ));
    }
    prompt.push_str(
        "Reply with only a JSON object mapping every hunk id to \"logic\" or \"docs\", e.g. \
        {\"h1\": \"logic\", \"h2\": \"docs\"}: no prose, no code fence.",
    );
    prompt
}

/// The sides of `count` hunks from Claude's answer to `classify_prompt`: the JSON object in it
/// (prose or a fence around it is fine); a hunk missing, unknown or malformed is logic.
pub fn parse_sides(answer: &str, count: usize) -> Vec<Side> {
    let mut sides = vec![Side::Logic; count];
    let (Some(start), Some(end)) = (answer.find('{'), answer.rfind('}')) else {
        return sides;
    };
    let Some(json) = answer.get(start..=end) else {
        return sides;
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(json) else {
        return sides;
    };
    for (id, value) in map {
        let ix = id
            .trim()
            .strip_prefix('h')
            .and_then(|n| n.parse::<usize>().ok());
        let Some(ix) = ix.and_then(|n| n.checked_sub(1)).filter(|&ix| ix < count) else {
            continue;
        };
        if value
            .as_str()
            .map(|side| side.trim().to_ascii_lowercase())
            .as_deref()
            == Some("docs")
        {
            sides[ix] = Side::Docs;
        }
    }
    sides
}

/// What a split starts from: the branch checked out in a worktree and its changes since the
/// base branch.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub branch: String,
    // The branch the bottom PR merges into.
    pub base: String,
    pub merge_base: String,
    // The branch's commit.
    pub head: String,
    pub hunks: Vec<Hunk>,
}

/// The branch checked out in `dir` and its committed changes since `base` (else the repo's
/// default branch: `origin/HEAD`, else the main worktree's branch), from `origin/<base>` when
/// there is one, as a PR shows them. Uncommitted changes are refused: the stack is built from
/// the branch's commits. Blocking (runs git).
pub fn load(dir: &Path, base: Option<&str>) -> Result<Source, String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"], &[], None)
        .map_err(|_| "HEAD isn't a branch: a stack is made from a branch.".to_string())?
        .trim()
        .to_string();
    let changed = git(
        dir,
        &["status", "--porcelain", "--untracked-files=no"],
        &[],
        None,
    )?;
    if !changed.trim().is_empty() {
        return Err(format!(
            "{branch} has uncommitted changes: commit them first (or ask its agent to). Stacked \
            PRs are built from the branch's commits."
        ));
    }
    let base = match base {
        Some(base) => base.to_string(),
        None => default_branch(dir)?,
    };
    if base == branch {
        return Err(format!(
            "{branch} is the base branch; split another branch."
        ));
    }
    let remote = format!("refs/remotes/origin/{base}");
    let base_ref = if git(
        dir,
        &["rev-parse", "--verify", "--quiet", &remote],
        &[],
        None,
    )
    .is_ok()
    {
        remote
    } else {
        format!("refs/heads/{base}")
    };
    let merge_base = git(dir, &["merge-base", &base_ref, "HEAD"], &[], None)
        .map_err(|err| format!("No common history with {base}: {err}"))?
        .trim()
        .to_string();
    let head = git(dir, &["rev-parse", "HEAD"], &[], None)?
        .trim()
        .to_string();
    let diff = git(
        dir,
        &[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            // Deleted + added instead of renamed, so each file applies on its own.
            "--no-renames",
            "--binary",
            CONTEXT,
            "--src-prefix=a/",
            "--dst-prefix=b/",
            &merge_base,
            &head,
        ],
        &[],
        None,
    )?;
    Ok(Source {
        branch,
        base,
        merge_base,
        head,
        hunks: parse_hunks(&diff),
    })
}

/// The repo's default branch: what `origin/HEAD` points at, else the main worktree's branch.
fn default_branch(dir: &Path) -> Result<String, String> {
    let origin = git(
        dir,
        &["symbolic-ref", "--short", "-q", "refs/remotes/origin/HEAD"],
        &[],
        None,
    );
    if let Ok(origin) = origin
        && let Some(branch) = origin.trim().strip_prefix("origin/")
    {
        return Ok(branch.to_string());
    }
    let main = git::worktrees(dir)?.into_iter().next();
    main.and_then(|main| main.branch)
        .ok_or_else(|| "Couldn't tell the default branch to stack onto.".to_string())
}

/// Builds `stack`'s two parts from `source` and the side of each of its hunks (`sides`):
/// the bottom one is the merge-base plus the logic hunks, the top one the branch's own tree on
/// it. Sets their branches; touches nothing else (no checkout, the real index untouched).
/// Blocking.
pub fn build(dir: &Path, source: &Source, sides: &[Side], stack: &Stack) -> Result<(), String> {
    let [bottom, top] = &stack.parts[..] else {
        return Err("A stack has two parts for now.".to_string());
    };
    let logic: Vec<bool> = sides.iter().map(|side| *side == Side::Logic).collect();
    if !logic.contains(&true) {
        return Err("Nothing on the logic side: its pull request would be empty.".to_string());
    }
    if !logic.contains(&false) {
        return Err("Nothing on the docs side: its pull request would be empty.".to_string());
    }
    for part in &stack.parts {
        check_branch(dir, &part.branch)?;
    }
    let index = TempIndex::new()?;
    let env = [("GIT_INDEX_FILE", index.file.as_os_str())];
    git(dir, &["read-tree", &source.merge_base], &env, None)?;
    git(
        dir,
        &["apply", "--cached", "--whitespace=nowarn", "-"],
        &env,
        Some(&patch(&source.hunks, &logic)),
    )
    .map_err(|err| format!("Applying the logic hunks failed: {err}"))?;
    let tree = git(dir, &["write-tree"], &env, None)?;
    let message = format!("Logic changes of {}", source.branch);
    let core = commit_tree(dir, tree.trim(), &source.merge_base, &message)?;
    let tree = format!("{}^{{tree}}", source.head);
    let message = format!("Docs and comments of {}", source.branch);
    let docs = commit_tree(dir, &tree, &core, &message)?;
    set_branch(dir, &bottom.branch, &core)?;
    set_branch(dir, &top.branch, &docs)
}

/// Rebuilds the top part of `stack` onto `<remote>/<base>` once the bottom part merged (a squash
/// merge leaves the bottom's commit out of the base's history, so the top PR would show the logic
/// changes again): the top's own changes over the bottom, merged onto the base's tip without a
/// checkout. Then force-pushes it. Blocking (fetches).
pub fn restack(dir: &Path, stack: &Stack, remote: &str) -> Result<(), String> {
    let [bottom, top] = &stack.parts[..] else {
        return Err("A stack has two parts for now.".to_string());
    };
    let base = &stack.base;
    check_branch(dir, base)?;
    let tracking = format!("refs/remotes/{remote}/{base}");
    let refspec = format!("+refs/heads/{base}:{tracking}");
    git(dir, &["fetch", "--", remote, &refspec], &[], None)
        .map_err(|err| format!("Couldn't fetch {base}: {err}"))?;
    let tip = git(dir, &["rev-parse", "--verify", &tracking], &[], None)?;
    let (bottom_ref, top_ref) = (
        format!("refs/heads/{}", bottom.branch),
        format!("refs/heads/{}", top.branch),
    );
    let merge_base = format!("--merge-base={bottom_ref}");
    let tree = git(
        dir,
        &[
            "merge-tree",
            "--write-tree",
            &merge_base,
            tip.trim(),
            &top_ref,
        ],
        &[],
        None,
    )
    .map_err(|err| {
        format!(
            "{} conflicts with {base} now; re-split or rebase it by hand: {err}",
            top.branch
        )
    })?;
    // The first line is the tree; conflict notes would follow (but conflicts exit non-zero).
    let tree = tree.lines().next().unwrap_or_default().to_string();
    let message = format!("Docs and comments, restacked onto {base}");
    let commit = commit_tree(dir, &tree, tip.trim(), &message)?;
    set_branch(dir, &top.branch, &commit)?;
    push(dir, remote, &[top.branch.as_str()])
}

/// The remote to push the parts to: the GitHub one (`origin` first), as PRs are made there.
pub fn push_remote(dir: &Path) -> Option<String> {
    let remotes = git(dir, &["remote", "-v"], &[], None).ok()?;
    Some(crate::github::github_remote(&remotes)?.0)
}

/// Pushes `branches` to `remote` with `--force-with-lease`: a part is rebuilt on each split, but
/// someone else's push to it is never overwritten. Blocking.
pub fn push(dir: &Path, remote: &str, branches: &[&str]) -> Result<(), String> {
    let refspecs: Vec<String> = branches
        .iter()
        .map(|branch| format!("refs/heads/{branch}:refs/heads/{branch}"))
        .collect();
    let mut args = vec!["push", "--force-with-lease", "--"];
    // `--` first, so neither can be read as an option.
    args.push(remote);
    args.extend(refspecs.iter().map(String::as_str));
    git(dir, &args, &[], None).map_err(|err| format!("Pushing failed: {err}"))?;
    Ok(())
}

/// The commit of `tree` on `parent` with `message`; its id.
fn commit_tree(dir: &Path, tree: &str, parent: &str, message: &str) -> Result<String, String> {
    let args = ["commit-tree", tree, "-p", parent, "-m", message];
    Ok(git(dir, &args, &[], None)?.trim().to_string())
}

fn set_branch(dir: &Path, branch: &str, commit: &str) -> Result<(), String> {
    let name = format!("refs/heads/{branch}");
    git(
        dir,
        &["update-ref", "-m", "plex: stacked PRs", &name, commit],
        &[],
        None,
    )?;
    Ok(())
}

/// Checks `branch` can name a branch (and can't be read as an option).
fn check_branch(dir: &Path, branch: &str) -> Result<(), String> {
    if branch.starts_with('-')
        || git(dir, &["check-ref-format", "--branch", branch], &[], None).is_err()
    {
        return Err(format!("Invalid branch name: {branch}"));
    }
    Ok(())
}

/// A temporary git index file in a folder of its own, removed on drop.
struct TempIndex {
    dir: PathBuf,
    file: PathBuf,
}

impl TempIndex {
    fn new() -> Result<Self, String> {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("plex-stack-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
        let file = dir.join("index");
        Ok(Self { dir, file })
    }
}

impl Drop for TempIndex {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Runs git in `dir` with `env` set and `stdin` written to it; its stdout, else what it said.
fn git(
    dir: &Path,
    args: &[&str],
    env: &[(&str, &std::ffi::OsStr)],
    stdin: Option<&str>,
) -> Result<String, String> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        // Repo config is untrusted: an fsmonitor hook would run an arbitrary command.
        .args(["-c", "core.fsmonitor=false", "-c", "core.quotepath=false"])
        .args(args)
        .envs(env.iter().copied())
        // No terminal to answer a push's password prompt in: fail instead of hanging.
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // Dropped after writing, so git sees the end of its input.
        pipe.write_all(text.as_bytes())
            .map_err(|err| format!("failed to write to git: {err}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIFF: &str = "\
diff --git a/a.rs b/a.rs
index 1111111..2222222 100644
--- a/a.rs
+++ b/a.rs
@@ -1,3 +1,3 @@
-// old doc
+// new doc
 fn a() {}
@@ -10,2 +10,4 @@ fn b() {
 let x = 1;
+let y = 2;
+let z = 3;
@@ -20,3 +22,2 @@
 keep
-gone
 keep
diff --git a/img.png b/img.png
index 3333333..4444444 100644
GIT binary patch
literal 1
Icmb=d000310RR91

";

    #[test]
    fn hunks_split_per_file_and_hunk() {
        let hunks = parse_hunks(DIFF);
        let paths: Vec<&str> = hunks.iter().map(|hunk| hunk.path.as_str()).collect();
        assert_eq!(paths, ["a.rs", "a.rs", "a.rs", "img.png"]);
        assert!(hunks[0].header.starts_with("diff --git a/a.rs b/a.rs\n"));
        assert!(hunks[0].header.ends_with("+++ b/a.rs\n"));
        assert_eq!(
            hunks[0].body,
            "@@ -1,3 +1,3 @@\n-// old doc\n+// new doc\n fn a() {}\n"
        );
        assert!(hunks[3].body.is_empty());
        assert!(hunks[3].header.contains("GIT binary patch\n"));
        assert!(hunks[0].key.starts_with("a.rs#"));
    }

    #[test]
    fn keys_follow_content_not_line_numbers() {
        let moved = DIFF.replace("@@ -10,2 +10,4 @@", "@@ -40,2 +44,4 @@");
        let (a, b) = (parse_hunks(DIFF), parse_hunks(&moved));
        assert_eq!(a[1].key, b[1].key);
        assert_ne!(a[0].key, a[1].key);
        let renamed = DIFF.replace("a.rs", "c.rs");
        assert_ne!(parse_hunks(&renamed)[1].key, a[1].key);
    }

    #[test]
    fn patch_takes_chosen_hunks_and_moves_their_new_starts() {
        let hunks = parse_hunks(DIFF);
        // Without the first hunk (no line count change) and second (+2): the third starts at
        // its old line again.
        let patch = patch(&hunks, &[false, false, true, false]);
        assert_eq!(
            patch,
            "diff --git a/a.rs b/a.rs\nindex 1111111..2222222 100644\n--- a/a.rs\n+++ b/a.rs\n\
            @@ -20,3 +20,2 @@\n keep\n-gone\n keep\n"
        );
        let patch = super::patch(&hunks, &[false, true, true, false]);
        assert!(patch.contains("@@ -10,2 +10,4 @@ fn b() {\n"));
        assert!(patch.contains("@@ -20,3 +22,2 @@\n"));
        assert_eq!(super::patch(&hunks, &[false; 4]), "");
        let binary = super::patch(&hunks, &[false, false, false, true]);
        assert!(binary.starts_with("diff --git a/img.png b/img.png\n"));
        assert!(binary.ends_with("Icmb=d000310RR91\n\n"));
    }

    #[test]
    fn shifted_headers_handle_empty_sides() {
        // An insertion after line 5 (old side empty), 3 lines added above it.
        assert_eq!(
            shift_header("@@ -5,0 +9,2 @@", 3),
            Some(("@@ -5,0 +9,2 @@".into(), 2))
        );
        // A deletion of lines 5-6 (new side empty) with nothing above.
        assert_eq!(
            shift_header("@@ -5,2 +4,0 @@ fn x", 0),
            Some(("@@ -5,2 +4,0 @@ fn x".into(), -2))
        );
        assert_eq!(
            shift_header("@@ -7 +7 @@", -2),
            Some(("@@ -7 +5,1 @@".into(), 0))
        );
        assert_eq!(shift_header("not a header", 0), None);
    }

    #[test]
    fn claudes_answer_is_read_defensively() {
        use Side::*;
        let answer = "Sure:\n```json\n{\"h1\": \"docs\", \"h2\": \"logic\", \"h3\": \"DOCS\", \
            \"h9\": \"docs\", \"x\": \"docs\", \"h4\": 3}\n```";
        assert_eq!(parse_sides(answer, 5), [Docs, Logic, Docs, Logic, Logic]);
        assert_eq!(parse_sides("no json here", 2), [Logic, Logic]);
        assert_eq!(parse_sides("{\"h1\": \"docs\"", 1), [Logic]);
        assert_eq!(parse_sides("{\"h0\": \"docs\"}", 1), [Logic]);
    }

    #[test]
    fn prompt_lists_hunks_by_id() {
        let hunks = parse_hunks(DIFF);
        let refs: Vec<&Hunk> = hunks.iter().collect();
        let prompt = classify_prompt(&refs);
        assert!(prompt.contains("<hunk id=\"h1\" file=\"a.rs\">\n@@ -1,3 +1,3 @@\n-// old doc\n"));
        assert!(prompt.contains("<hunk id=\"h4\" file=\"img.png\">\n(a file change"));
        assert!(prompt.ends_with("no prose, no code fence."));
    }

    #[test]
    fn unsorted_hunks_are_the_unsaved_ones() {
        let hunks = parse_hunks(DIFF);
        let sides = BTreeMap::from([(hunks[1].key.clone(), Side::Docs)]);
        assert_eq!(unsorted(&hunks, &sides), [0, 2, 3]);
    }

    #[test]
    fn a_stack_names_its_parts_after_the_branch() {
        let stack = Stack::new("main", "T-1/api");
        let branches: Vec<&str> = stack.parts.iter().map(|p| p.branch.as_str()).collect();
        assert_eq!(branches, ["T-1/api-core", "T-1/api-docs"]);
        assert_eq!(stack.part_base(0), "main");
        assert_eq!(stack.part_base(1), "T-1/api-core");
        let json = serde_json::to_string(&stack).unwrap();
        assert_eq!(serde_json::from_str::<Stack>(&json).unwrap(), stack);
        assert_eq!(
            serde_json::from_str::<Stack>("{}").unwrap(),
            Stack::default()
        );
        // Saved before stacks were linked: not linked.
        assert!(!json.contains("linked"));
        let linked = Stack {
            linked: true,
            ..stack
        };
        let json = serde_json::to_string(&linked).unwrap();
        assert_eq!(serde_json::from_str::<Stack>(&json).unwrap(), linked);
    }
}
