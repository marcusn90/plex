//! Stacked PRs (docs/GITHUB.md, "Stacked PRs"): an agent's branch split into layers (logic,
//! tests, docs & comments by default, or the user's own), each a PR stacked on the one below,
//! built with git plumbing in a temporary index (the branch and its worktree are never
//! touched). Layers and their operations, hunks, the patch of the chosen ones, Claude's sorting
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
// The most of all hunks put in the prompt; hunks past it stay in the fallback layer.
const MAX_PROMPT_BYTES: usize = 150_000;

const LOGIC: &str = "Code, config and build files: anything that changes what the program does, \
    including a hunk that mixes code with comments.";
const TESTS: &str = "Test code and test fixtures, where they can be separated from the logic \
    they test.";
const DOCS: &str = "Only documentation (Markdown, text docs, changelogs) or comments and doc \
    comments in code, leaving the program's behavior as it was.";

/// The built-in layers by id: name, instruction and branch suffix. `logic` and `docs` were the
/// two sides of stacks saved before layers, so those load with these.
fn default_layer(id: &str) -> Option<(&'static str, &'static str, &'static str)> {
    match id {
        "logic" => Some(("Logic", LOGIC, "core")),
        "tests" => Some(("Tests", TESTS, "tests")),
        "docs" => Some(("Docs & comments", DOCS, "docs")),
        _ => None,
    }
}

/// A task agent's branch split into stacked PRs; saved with the agent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Stack {
    // The branch the bottom part's PR merges into (the repo's default branch).
    pub base: String,
    // Its layers, bottom first; each built one's PR merges into the built one below.
    pub parts: Vec<StackPart>,
    // The layer (`StackPart::id`) each hunk was put in, by `Hunk::key`, so a re-split keeps it.
    // Stacks saved before layers have "logic" / "docs" here: those layers' ids.
    pub sides: BTreeMap<String, String>,
    // Its parts' PRs were linked into a stack on GitHub (`gh stack link`): GitHub then rebases
    // the parts above itself once the bottom one merges, so Restack isn't offered.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub linked: bool,
}

/// One layer of a stack: what goes in it, and its branch and PR.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(from = "SavedPart")]
pub struct StackPart {
    // Stable across renames and moves; what `Stack::sides` names.
    pub id: String,
    pub name: String,
    // What belongs in it, for Claude sorting the hunks.
    pub instruction: String,
    // Set when the layer is made; kept on rename, so its PR stays.
    pub branch: String,
    // No hunks at the last Split: no branch was built for it (skipped), and it has no PR.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub empty: bool,
    // Its PR, once made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr: Option<u64>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub url: String,
    // The commit Plex last pushed for it: the lease of its next push, so a commit someone else
    // pushed to its PR is never overwritten. Empty before its first push (and in stacks saved
    // before Plex kept it).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub pushed: String,
}

/// A part as saved, also before layers: then `side` ("logic" / "docs") instead of an id, name and
/// instruction.
#[derive(Deserialize, Default)]
#[serde(default)]
struct SavedPart {
    #[serde(alias = "side")]
    id: String,
    name: String,
    instruction: String,
    branch: String,
    empty: bool,
    pr: Option<u64>,
    url: String,
    pushed: String,
}

impl From<SavedPart> for StackPart {
    fn from(saved: SavedPart) -> Self {
        let mut part = StackPart {
            id: saved.id,
            name: saved.name,
            instruction: saved.instruction,
            branch: saved.branch,
            empty: saved.empty,
            pr: saved.pr,
            url: saved.url,
            pushed: saved.pushed,
        };
        if part.name.is_empty()
            && let Some((name, instruction, _)) = default_layer(&part.id)
        {
            part.name = name.to_string();
            part.instruction = instruction.to_string();
        }
        part
    }
}

impl Stack {
    /// A new stack of `branch` onto `base` with the default layers, bottom first: Logic
    /// (`<branch>-core`), Tests (`<branch>-tests`), Docs & comments (`<branch>-docs`).
    pub fn new(base: &str, branch: &str) -> Self {
        let part = |id: &str| {
            let (name, instruction, suffix) = default_layer(id).unwrap_or_default();
            StackPart {
                id: id.to_string(),
                name: name.to_string(),
                instruction: instruction.to_string(),
                branch: format!("{branch}-{suffix}"),
                ..StackPart::default()
            }
        };
        Self {
            base: base.to_string(),
            parts: vec![part("logic"), part("tests"), part("docs")],
            sides: BTreeMap::new(),
            linked: false,
        }
    }

    /// The branch part `ix`'s PR merges into: the nearest built part below, else the base.
    pub fn part_base(&self, ix: usize) -> &str {
        let below = self.parts[..ix.min(self.parts.len())].iter().rev();
        match below.into_iter().find(|part| !part.empty) {
            Some(below) => &below.branch,
            None => &self.base,
        }
    }

    /// The stack as built: its empty (skipped) layers left out. What the PR view and the PR
    /// badges show.
    pub fn built(&self) -> Stack {
        Stack {
            parts: self
                .parts
                .iter()
                .filter(|part| !part.empty)
                .cloned()
                .collect(),
            ..self.clone()
        }
    }

    /// The parts a Re-split force-pushes: the built ones with a PR (new ones are pushed by
    /// Create stacked PRs).
    pub fn resplit_pushes(&self) -> Vec<&StackPart> {
        (self.parts.iter())
            .filter(|part| part.pr.is_some() && !part.empty)
            .collect()
    }

    /// Saves the commits just pushed (branch, commit) as their parts' `pushed`.
    pub fn set_pushed(&mut self, pushed: &[(String, String)]) {
        for (branch, commit) in pushed {
            if let Some(part) = self.parts.iter_mut().find(|part| &part.branch == branch) {
                part.pushed = commit.clone();
            }
        }
    }

    /// The index of layer `id`.
    pub fn layer(&self, id: &str) -> Option<usize> {
        self.parts.iter().position(|part| part.id == id)
    }

    /// Adds a layer at `at` (0 = the bottom) named `name`, its branch `<branch>-<slug>` unique in
    /// the stack; its id.
    pub fn add_layer(
        &mut self,
        at: usize,
        name: &str,
        instruction: &str,
        branch: &str,
    ) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A layer needs a name.".to_string());
        }
        let mut n = self.parts.len() + 1;
        while self.layer(&format!("l{n}")).is_some() {
            n += 1;
        }
        let id = format!("l{n}");
        let part = StackPart {
            id: id.clone(),
            name: name.to_string(),
            instruction: instruction.trim().to_string(),
            branch: self.new_branch(branch, name),
            ..StackPart::default()
        };
        self.parts.insert(at.min(self.parts.len()), part);
        Ok(id)
    }

    /// `<branch>-<slug of name>`, with a number added if another layer has it.
    fn new_branch(&self, branch: &str, name: &str) -> String {
        let slug = slug(name);
        let slug = if slug.is_empty() { "layer" } else { &slug };
        let taken = |candidate: &str| self.parts.iter().any(|part| part.branch == candidate);
        let mut candidate = format!("{branch}-{slug}");
        let mut n = 2;
        while taken(&candidate) {
            candidate = format!("{branch}-{slug}-{n}");
            n += 1;
        }
        candidate
    }

    /// Renames layer `ix` and sets its instruction; its branch stays (its PR may exist).
    pub fn edit_layer(&mut self, ix: usize, name: &str, instruction: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("A layer needs a name.".to_string());
        }
        let part = (self.parts.get_mut(ix)).ok_or("No such layer.")?;
        part.name = name.to_string();
        part.instruction = instruction.trim().to_string();
        Ok(())
    }

    /// Swaps layer `ix` with the one above (`up`) or below; false at the top / bottom.
    pub fn move_layer(&mut self, ix: usize, up: bool) -> bool {
        let other = if up { ix + 1 } else { ix.wrapping_sub(1) };
        if ix >= self.parts.len() || other >= self.parts.len() {
            return false;
        }
        self.parts.swap(ix, other);
        true
    }

    /// Splits layer `ix` into two: the lower keeps its id, branch and PR (and so its hunks until
    /// they're sorted again) with `lower`'s name and instruction, the upper is new with
    /// `upper`'s. The new layer's id.
    pub fn split_layer(
        &mut self,
        ix: usize,
        lower: (&str, &str),
        upper: (&str, &str),
        branch: &str,
    ) -> Result<String, String> {
        if upper.0.trim().is_empty() {
            return Err("A layer needs a name.".to_string());
        }
        self.edit_layer(ix, lower.0, lower.1)?;
        self.add_layer(ix + 1, upper.0, upper.1, branch)
    }

    /// Merges layer `ix + 1` into layer `ix`: the lower keeps its id, branch and PR, its name and
    /// instruction joined with the upper's; the upper's hunks in `sides` (each hunk's layer id)
    /// move to it. The upper layer, removed (its PR, if any, is left open on GitHub).
    pub fn merge_layers(&mut self, ix: usize, sides: &mut [String]) -> Option<StackPart> {
        if ix + 1 >= self.parts.len() {
            return None;
        }
        let upper = self.parts.remove(ix + 1);
        let lower = &mut self.parts[ix];
        lower.name = format!("{} + {}", lower.name, upper.name);
        lower.instruction = [lower.instruction.trim(), upper.instruction.trim()]
            .into_iter()
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        let to = lower.id.clone();
        reassign(sides, &upper.id, &to);
        Some(upper)
    }

    /// Removes layer `ix`, its hunks in `sides` going to layer `to` (an index before the
    /// removal). The removed layer (its PR, if any, is left open on GitHub). The last layer
    /// can't be removed.
    pub fn remove_layer(
        &mut self,
        ix: usize,
        to: usize,
        sides: &mut [String],
    ) -> Result<StackPart, String> {
        if self.parts.len() < 2 {
            return Err("A stack needs a layer.".to_string());
        }
        if ix == to || ix >= self.parts.len() || to >= self.parts.len() {
            return Err("Pick another layer for its hunks.".to_string());
        }
        let to = self.parts[to].id.clone();
        let removed = self.parts.remove(ix);
        reassign(sides, &removed.id, &to);
        Ok(removed)
    }
}

/// Puts the hunks in layer `from` into layer `to`.
fn reassign(sides: &mut [String], from: &str, to: &str) {
    for side in sides.iter_mut().filter(|side| *side == from) {
        *side = to.to_string();
    }
}

/// A layer name as a branch name's last part: lowercase ASCII letters and digits, a dash between
/// words.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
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

/// Indices of `hunks` with no layer in `sides` (saved by an earlier split): the ones Claude
/// sorts.
pub fn unsorted(hunks: &[Hunk], sides: &BTreeMap<String, String>) -> Vec<usize> {
    (0..hunks.len())
        .filter(|&ix| !sides.contains_key(&hunks[ix].key))
        .collect()
}

/// The prompt asking Claude Code to sort `hunks` into `layers` (bottom first, each by its id
/// `l1`, `l2`, … and with its instruction), each hunk by its id `h1`, `h2`, … (its place in
/// `hunks`); the bottom layer takes anything unsure.
pub fn classify_prompt(layers: &[&StackPart], hunks: &[&Hunk]) -> String {
    let mut prompt = String::from(
        "A branch's changes are split into stacked pull requests so reviewers can focus on one \
        kind of change at a time. Each layer below is a pull request stacked on the one before \
        it (the first is at the bottom). Sort each hunk below into one layer, by what each \
        layer says belongs in it.\n\n",
    );
    for (ix, layer) in layers.iter().enumerate() {
        let instruction = match layer.instruction.trim() {
            "" => "(no instruction: go by its name)",
            text => text,
        };
        prompt.push_str(&format!(
            "\"l{}\" ({}): {instruction}\n",
            ix + 1,
            layer.name
        ));
    }
    prompt.push_str("\nWhen a hunk fits no layer, or you're unsure, say \"l1\".\n\n");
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
            prompt.push_str("[… more hunks not shown: they stay in l1]\n\n");
            break;
        }
        prompt.push_str(&format!(
            "<hunk id=\"h{}\" file=\"{}\">\n{text}</hunk>\n\n",
            ix + 1,
            hunk.path
        ));
    }
    prompt.push_str(
        "Reply with only a JSON object mapping every hunk id to a layer id, e.g. \
        {\"h1\": \"l1\", \"h2\": \"l2\"}: no prose, no code fence.",
    );
    prompt
}

/// The layer (an index in `classify_prompt`'s layers, of `layers`) of `count` hunks from
/// Claude's answer: the JSON object in it (prose or a fence around it is fine); a hunk missing,
/// unknown or malformed is in the bottom one (0).
pub fn parse_sides(answer: &str, count: usize, layers: usize) -> Vec<usize> {
    let mut sides = vec![0; count];
    let (Some(start), Some(end)) = (answer.find('{'), answer.rfind('}')) else {
        return sides;
    };
    let Some(json) = answer.get(start..=end) else {
        return sides;
    };
    let Ok(serde_json::Value::Object(map)) = serde_json::from_str(json) else {
        return sides;
    };
    // `<prefix><n>`, counted from 1, as an index under `limit`.
    let index = |text: &str, prefix: char, limit: usize| {
        let text = text.trim().to_ascii_lowercase();
        let n = text.strip_prefix(prefix)?.parse::<usize>().ok()?;
        n.checked_sub(1).filter(|&ix| ix < limit)
    };
    for (id, value) in map {
        let Some(ix) = index(&id, 'h', count) else {
            continue;
        };
        if let Some(layer) = value.as_str().and_then(|layer| index(layer, 'l', layers)) {
            sides[ix] = layer;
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
pub fn default_branch(dir: &Path) -> Result<String, String> {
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

/// Each layer's hunks: `sides` (a layer id per hunk of the source) as layer indices, a hunk in
/// no layer of `stack` in the bottom one.
pub fn layer_of(stack: &Stack, sides: &[String]) -> Vec<usize> {
    sides
        .iter()
        .map(|id| stack.layer(id).unwrap_or(0))
        .collect()
}

/// What goes into each layer of `stack`: files, lines added and removed of `source`'s hunks, each
/// in its saved layer (`Stack::sides`; a hunk in none in the bottom one, as a split puts it).
pub fn layer_counts(source: &Source, stack: &Stack) -> Vec<git::ChangeCounts> {
    let sides: Vec<String> = (source.hunks.iter())
        .map(|hunk| stack.sides.get(&hunk.key).cloned().unwrap_or_default())
        .collect();
    let mut counts = vec![git::ChangeCounts::default(); stack.parts.len()];
    let mut files: Vec<Vec<&str>> = vec![Vec::new(); stack.parts.len()];
    for (hunk, layer) in source.hunks.iter().zip(layer_of(stack, &sides)) {
        let Some(count) = counts.get_mut(layer) else {
            continue;
        };
        if !files[layer].contains(&hunk.path.as_str()) {
            files[layer].push(&hunk.path);
            count.files += 1;
        }
        // Past its `@@` line, a body line starts with ' ', '+', '-' or '\'.
        for line in hunk.body.lines().skip(1) {
            if line.starts_with('+') {
                count.added += 1;
            } else if line.starts_with('-') {
                count.removed += 1;
            }
        }
    }
    counts
}

/// Each built part's own changes (over the part below, else the base) as git counts them: for
/// when the branch can't be read as hunks (uncommitted changes). Blocking.
pub fn part_counts(dir: &Path, stack: &Stack) -> Result<Vec<git::ChangeCounts>, String> {
    let mut out = Vec::new();
    for (ix, part) in stack.parts.iter().enumerate() {
        let range = format!("{}...{}", stack.part_base(ix), part.branch);
        let numstat = git(
            dir,
            &["diff", "--no-ext-diff", "--numstat", &range],
            &[],
            None,
        )?;
        let mut counts = git::ChangeCounts::default();
        // `added<TAB>removed<TAB>path` per file, `-` for a binary file's counts.
        for line in numstat.lines().filter(|line| !line.is_empty()) {
            let mut fields = line.split('\t');
            let mut number = || fields.next().and_then(|n| n.parse::<usize>().ok());
            counts.added += number().unwrap_or(0);
            counts.removed += number().unwrap_or(0);
            counts.files += 1;
        }
        out.push(counts);
    }
    Ok(out)
}

/// What goes into each of `stack`'s layers: from the branch's hunks (`layer_counts`), else from
/// the built parts' branches (`part_counts`). Blocking (runs git).
pub fn counts(dir: &Path, stack: &Stack) -> Result<Vec<git::ChangeCounts>, String> {
    match load(dir, Some(&stack.base)) {
        Ok(source) => Ok(layer_counts(&source, stack)),
        Err(_) => part_counts(dir, stack),
    }
}

/// Builds `stack`'s parts from `source` and the layer of each of its hunks (`sides`, layer
/// ids): part k is the merge-base plus the hunks of layers 0..=k (the top one exactly the
/// branch's own tree), each on the one below. A layer without hunks is skipped (no branch),
/// unless it has a PR. Sets their branches; touches nothing else (no checkout, the real index
/// untouched). Blocking.
pub fn build(dir: &Path, source: &Source, sides: &[String], stack: &Stack) -> Result<(), String> {
    let layers = layer_of(stack, sides);
    let built: Vec<usize> = (0..stack.parts.len())
        .filter(|ix| layers.contains(ix))
        .collect();
    for (ix, part) in stack.parts.iter().enumerate() {
        if !built.contains(&ix)
            && let Some(pr) = part.pr
        {
            return Err(format!(
                "{} has PR #{pr} but no hunks now: move some to it, or remove the layer (its PR \
                stays open on GitHub).",
                part.name
            ));
        }
    }
    let Some(&top) = built.last() else {
        return Err("No changes to split.".to_string());
    };
    for &ix in &built {
        check_branch(dir, &stack.parts[ix].branch)?;
    }
    let mut parent = source.merge_base.clone();
    let mut commits = Vec::new();
    for &ix in &built {
        let part = &stack.parts[ix];
        let tree = if ix == top {
            format!("{}^{{tree}}", source.head)
        } else {
            let take: Vec<bool> = layers.iter().map(|&layer| layer <= ix).collect();
            // A fresh index per part: the merge-base plus every hunk up to this layer.
            let index = TempIndex::new()?;
            let env = [("GIT_INDEX_FILE", index.file.as_os_str())];
            git(dir, &["read-tree", &source.merge_base], &env, None)?;
            git(
                dir,
                &["apply", "--cached", "--whitespace=nowarn", "-"],
                &env,
                Some(&patch(&source.hunks, &take)),
            )
            .map_err(|err| apply_error(&part.name, &err))?;
            git(dir, &["write-tree"], &env, None)?.trim().to_string()
        };
        let message = format!("{} of {}", part.name, source.branch);
        parent = commit_tree(dir, &tree, &parent, &message)?;
        commits.push((ix, parent.clone()));
    }
    for (ix, commit) in commits {
        set_branch(dir, &stack.parts[ix].branch, &commit)?;
    }
    Ok(())
}

/// Builds `stack` again from its branch checked out in `dir` as it is now (e.g. after merging
/// its base in), each hunk in its saved layer (a new one in the bottom layer, as a split puts
/// it), and pushes the parts with a PR with their leases, as a Re-split does. The stack built,
/// with what was pushed; a part's PR with commits someone else pushed refuses it (but one GitHub
/// only updated from its base). Blocking (runs git, asks the remote).
pub fn rebuild(dir: &Path, stack: &Stack) -> Result<Stack, String> {
    let source = load(dir, Some(&stack.base))?;
    let bottom = stack.parts.first().map(|part| part.id.clone());
    let bottom = bottom.unwrap_or_default();
    let sides: Vec<String> = (source.hunks.iter())
        .map(|hunk| match stack.sides.get(&hunk.key) {
            Some(id) if stack.layer(id).is_some() => id.clone(),
            _ => bottom.clone(),
        })
        .collect();
    let mut built = stack.clone();
    built.sides = (source.hunks.iter().zip(&sides))
        .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
        .collect();
    let layers = layer_of(&built, &sides);
    for (ix, part) in built.parts.iter_mut().enumerate() {
        part.empty = !layers.contains(&ix);
    }
    let pushing: Vec<StackPart> = built.resplit_pushes().into_iter().cloned().collect();
    let pushing: Vec<&StackPart> = pushing.iter().collect();
    let remote = push_remote(dir);
    // Checked before building, so nothing is touched when a part's PR has commits someone else
    // pushed. Called in "Merge <base> up the stack" only, where Continue from PR isn't the way.
    let leases = match &remote {
        Some(remote) if !pushing.is_empty() => {
            check_leases(dir, remote, stack, &pushing).map_err(|err| match err {
                LeaseError::Changed(what) => format!(
                    "{what} Rebuilding the layers would overwrite them, so every layer was left \
                    as it was."
                ),
                LeaseError::Failed(err) => err,
            })?
        }
        _ => Vec::new(),
    };
    build(dir, &source, &sides, &built)?;
    if let Some(remote) = remote.filter(|_| !pushing.is_empty()) {
        let pushed = push(dir, &remote, &pushing, &leases)?;
        built.set_pushed(&pushed);
    }
    Ok(built)
}

/// Why layer `name`'s hunks didn't apply, naming the file git names.
fn apply_error(name: &str, err: &str) -> String {
    let file = err
        .lines()
        .find_map(|line| line.split_once("patch failed: ").map(|(_, rest)| rest))
        .map(|rest| rest.rsplit_once(':').map_or(rest, |(file, _)| file));
    let place = match file {
        Some(file) => format!(" in {file}"),
        None => String::new(),
    };
    format!(
        "Applying the {name} layer failed{place}: a hunk there may depend on one in a layer \
        above it (move them together): {err}"
    )
}

/// Rebuilds the parts of `stack` (as built) above the bottom `merged` ones onto
/// `<remote>/<base>` once those merged (a squash merge leaves a merged part's commit out of the
/// base's history, so the PRs above would show its changes again): each part's own changes over
/// the part below, merged onto the restacked one below without a checkout. Then force-pushes
/// them, unless one has commits Plex didn't push; each one's branch and the commit pushed.
/// Blocking (fetches).
pub fn restack(
    dir: &Path,
    stack: &Stack,
    remote: &str,
    merged: usize,
) -> Result<Vec<(String, String)>, String> {
    if merged == 0 || merged >= stack.parts.len() {
        return Err("Nothing to restack: no part below an open one was merged.".to_string());
    }
    let base = &stack.base;
    check_branch(dir, base)?;
    let tracking = format!("refs/remotes/{remote}/{base}");
    let refspec = format!("+refs/heads/{base}:{tracking}");
    git(dir, &["fetch", "--", remote, &refspec], &[], None)
        .map_err(|err| format!("Couldn't fetch {base}: {err}"))?;
    let tip = git(dir, &["rev-parse", "--verify", &tracking], &[], None)?;
    // Checked before any branch is set: a part without a saved push is compared with its own.
    let pushing: Vec<&StackPart> = stack.parts[merged..].iter().collect();
    let leases = leases(dir, remote, stack, &pushing)?;
    // The parts' commits before restacking: each one's changes are over the old one below.
    let mut old = Vec::new();
    for part in &stack.parts[merged - 1..] {
        let name = format!("refs/heads/{}^{{commit}}", part.branch);
        let commit = git(dir, &["rev-parse", "--verify", &name], &[], None)
            .map_err(|err| format!("{} isn't there: {err}", part.branch))?;
        old.push(commit.trim().to_string());
    }
    let mut onto = tip.trim().to_string();
    let mut restacked = Vec::new();
    for (n, part) in stack.parts[merged..].iter().enumerate() {
        let merge_base = format!("--merge-base={}", old[n]);
        let tree = git(
            dir,
            &[
                "merge-tree",
                "--write-tree",
                &merge_base,
                &onto,
                &old[n + 1],
            ],
            &[],
            None,
        )
        .map_err(|err| {
            format!(
                "{} conflicts with {base} now; re-split or rebase it by hand: {err}",
                part.branch
            )
        })?;
        // The first line is the tree; conflict notes would follow (but conflicts exit non-zero).
        let tree = tree.lines().next().unwrap_or_default().to_string();
        let message = format!("{}, restacked onto {base}", part.name);
        onto = commit_tree(dir, &tree, &onto, &message)?;
        restacked.push((part.branch.as_str(), onto.clone()));
    }
    // Set only once all of them merged cleanly.
    for (branch, commit) in &restacked {
        set_branch(dir, branch, commit)?;
    }
    push(dir, remote, &pushing, &leases)
}

/// The remote to push the parts to: the GitHub one (`origin` first), as PRs are made there.
pub fn push_remote(dir: &Path) -> Option<String> {
    let remotes = git(dir, &["remote", "-v"], &[], None).ok()?;
    Some(crate::github::github_remote(&remotes)?.0)
}

/// What each of `parts` (of `stack`, as on GitHub) must be on `remote` for its push to
/// overwrite nobody's commits: `None` for a part never pushed and without a PR (git's lease
/// against the remote-tracking ref), else the commit (empty: the branch must not be there).
/// Fails, in plain words, when a part with a PR has commits there Plex didn't push. Called
/// before building: a part without a saved `pushed` is checked against its local branch, what
/// was built last. Blocking (asks the remote, fetches the parts when one moved).
pub fn leases(
    dir: &Path,
    remote: &str,
    stack: &Stack,
    parts: &[&StackPart],
) -> Result<Vec<Option<String>>, String> {
    check_leases(dir, remote, stack, parts).map_err(|err| match err {
        LeaseError::Changed(what) => format!("{what} {KEEP_THEM}"),
        LeaseError::Failed(err) => err,
    })
}

// What a refusal to overwrite a part's commits says to do (but in `rebuild`).
const KEEP_THEM: &str = "Re-splitting or restacking would overwrite them. To keep them, continue \
    the stack from its PRs (Continue from PR) instead.";

/// Why `check_leases` refused.
enum LeaseError {
    // A part's PR has commits Plex didn't push: what happened, in plain words.
    Changed(String),
    Failed(String),
}

/// `leases`, its refusal kept apart from other failures.
fn check_leases(
    dir: &Path,
    remote: &str,
    stack: &Stack,
    parts: &[&StackPart],
) -> Result<Vec<Option<String>>, LeaseError> {
    let with_pr: Vec<&str> = (parts.iter())
        .filter(|part| part.pr.is_some())
        .map(|part| part.branch.as_str())
        .collect();
    let mut heads = if with_pr.is_empty() {
        Vec::new()
    } else {
        remote_heads(dir, remote, &with_pr).map_err(LeaseError::Failed)?
    }
    .into_iter();
    let mut fetched = false;
    let mut leases = Vec::new();
    for part in parts {
        let Some(pr) = part.pr else {
            leases.push((!part.pushed.is_empty()).then(|| part.pushed.clone()));
            continue;
        };
        let head = heads.next().unwrap_or_default();
        // Not there (merged and deleted): nothing to overwrite.
        if head.is_empty() || head == part.pushed {
            leases.push(Some(head));
            continue;
        }
        if !part.pushed.is_empty() {
            if !fetched {
                fetch_parts(dir, remote, stack).map_err(LeaseError::Failed)?;
                fetched = true;
            }
            // GitHub's "Rebase" / "Update branch" on its PR: a rebuild has all of that.
            if only_updated_from_below(dir, remote, stack, part, &head) {
                leases.push(Some(head));
                continue;
            }
            return Err(LeaseError::Changed(changed(&part.name, Some(pr))));
        }
        // Saved before Plex kept what it pushed: safe only when it's what was built here.
        let name = format!("refs/heads/{}^{{commit}}", part.branch);
        let local = git(dir, &["rev-parse", "--verify", "--quiet", &name], &[], None);
        if local.unwrap_or_default().trim() != head {
            return Err(LeaseError::Changed(format!(
                "{} (#{pr}) on GitHub isn't what Plex built here, and Plex has no record of what \
                it pushed (the stack was split before it kept that): someone may have pushed \
                commits to this PR.",
                part.name
            )));
        }
        leases.push(Some(head));
    }
    Ok(leases)
}

/// Fetches `stack`'s base and its parts' branches that are on `remote` into its
/// remote-tracking refs (local branches untouched). Blocking.
fn fetch_parts(dir: &Path, remote: &str, stack: &Stack) -> Result<(), String> {
    let mut branches = vec![stack.base.as_str()];
    branches.extend(stack.parts.iter().map(|part| part.branch.as_str()));
    let heads = remote_heads(dir, remote, &branches)?;
    let refspecs: Vec<String> = (branches.iter().zip(&heads))
        .filter(|(_, head)| !head.is_empty())
        .map(|(branch, _)| format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}"))
        .collect();
    // `--` first, so neither can be read as an option.
    let mut args = vec!["fetch", "-q", "--", remote];
    args.extend(refspecs.iter().map(String::as_str));
    git(dir, &args, &[], None)
        .map(|_| ())
        .map_err(|err| format!("Couldn't fetch the parts' branches from {remote}: {err}"))
}

/// Whether `head`, `part`'s commit on `remote` (fetched), holds nothing but what Plex pushed
/// last and what's below it (`<remote>/<base>` for the bottom part, else the part below on
/// `remote`): that merged in has `head`'s tree. Covers GitHub rebasing the part's one commit
/// and its merge commit, also onto a base that moved since (the merge-base of the two).
fn only_updated_from_below(
    dir: &Path,
    remote: &str,
    stack: &Stack,
    part: &StackPart,
    head: &str,
) -> bool {
    let Some(ix) = stack.parts.iter().position(|p| p.branch == part.branch) else {
        return false;
    };
    let tracking = |branch: &str| {
        let name = format!("refs/remotes/{remote}/{branch}^{{commit}}");
        let commit = git(dir, &["rev-parse", "--verify", "--quiet", &name], &[], None);
        commit.ok().map(|commit| commit.trim().to_string())
    };
    // A part below that's gone (merged and deleted) left the base below.
    let Some(below) = tracking(stack.part_base(ix)).or_else(|| tracking(&stack.base)) else {
        return false;
    };
    let head_tree = format!("{head}^{{tree}}");
    let Ok(head_tree) = git(
        dir,
        &["rev-parse", "--verify", "--quiet", &head_tree],
        &[],
        None,
    ) else {
        return false;
    };
    let mut onto = vec![below.clone()];
    if let Ok(merge_base) = git(dir, &["merge-base", head, &below], &[], None) {
        onto.push(merge_base.trim().to_string());
    }
    onto.iter().any(|onto| {
        let merged = git(
            dir,
            &["merge-tree", "--write-tree", &part.pushed, onto],
            &[],
            None,
        );
        // The first line is the tree (a conflict exits non-zero).
        merged.is_ok_and(|merged| merged.lines().next() == Some(head_tree.trim()))
    })
}

/// `leases`' refusal for the parts of `stack` a Re-split pushes (built ones with a PR), if any:
/// commits someone else pushed to them. Blocking (asks the remote).
pub fn overwritten(dir: &Path, remote: &str, stack: &Stack) -> Option<String> {
    let parts = stack.resplit_pushes();
    if parts.is_empty() {
        return None;
    }
    leases(dir, remote, stack, &parts).err()
}

/// Why pushing layer `name` (with PR `pr`) would overwrite commits someone else pushed to it.
pub fn overwrite_error(name: &str, pr: Option<u64>) -> String {
    format!("{} {KEEP_THEM}", changed(name, pr))
}

/// That layer `name` (with PR `pr`) has commits someone else pushed, in plain words.
fn changed(name: &str, pr: Option<u64>) -> String {
    let (name, what) = match pr {
        Some(pr) => (format!("{name} (#{pr})"), "this PR"),
        None => (name.to_string(), "its branch"),
    };
    format!("{name} has commits on GitHub that Plex didn't push: someone changed {what}.")
}

/// The `remote` head commit of each of `branches` (empty when it has none). Blocking.
fn remote_heads(dir: &Path, remote: &str, branches: &[&str]) -> Result<Vec<String>, String> {
    let refs: Vec<String> = (branches.iter())
        .map(|branch| format!("refs/heads/{branch}"))
        .collect();
    // `--` first, so neither can be read as an option.
    let mut args = vec!["ls-remote", "--", remote];
    args.extend(refs.iter().map(String::as_str));
    let listed = git(dir, &args, &[], None)
        .map_err(|err| format!("Couldn't look up the parts' branches on {remote}: {err}"))?;
    // `<commit>\t<ref>` lines; the patterns match ref name tails, so the full name is compared.
    let heads: BTreeMap<&str, &str> = (listed.lines())
        .filter_map(|line| line.split_once('\t'))
        .map(|(commit, name)| (name.trim(), commit.trim()))
        .collect();
    Ok((refs.iter())
        .map(|name| {
            heads
                .get(name.as_str())
                .map_or(String::new(), |c| c.to_string())
        })
        .collect())
}

/// `git push` args for `parts` with their `leases` (see `leases`): each part's own
/// `--force-with-lease=refs/heads/<branch>[:<commit>]`, so git never falls back to the
/// remote-tracking ref (any fetch would update that) for a part Plex pushed before.
pub fn push_args(remote: &str, parts: &[&StackPart], leases: &[Option<String>]) -> Vec<String> {
    let mut args = vec!["push".to_string()];
    for (part, lease) in parts.iter().zip(leases) {
        args.push(match lease {
            Some(commit) => format!("--force-with-lease=refs/heads/{}:{commit}", part.branch),
            None => format!("--force-with-lease=refs/heads/{}", part.branch),
        });
    }
    // `--` first, so neither can be read as an option.
    args.extend(["--".to_string(), remote.to_string()]);
    for part in parts {
        args.push(format!("refs/heads/{0}:refs/heads/{0}", part.branch));
    }
    args
}

/// Pushes `parts` to `remote` with their `leases` (see `leases`): a part is rebuilt on each
/// split, but a commit someone else pushed to it is never overwritten. Each part's branch and
/// the commit pushed, to save as its `pushed`. Blocking.
pub fn push(
    dir: &Path,
    remote: &str,
    parts: &[&StackPart],
    leases: &[Option<String>],
) -> Result<Vec<(String, String)>, String> {
    let mut pushed = Vec::new();
    for part in parts {
        let name = format!("refs/heads/{}^{{commit}}", part.branch);
        let commit = git(dir, &["rev-parse", "--verify", &name], &[], None)
            .map_err(|err| format!("{} isn't there: {err}", part.branch))?;
        pushed.push((part.branch.clone(), commit.trim().to_string()));
    }
    let args = push_args(remote, parts, leases);
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    git(dir, &args, &[], None).map_err(|err| {
        lease_refused(&err, parts).unwrap_or_else(|| format!("Pushing failed: {err}"))
    })?;
    Ok(pushed)
}

/// `overwrite_error` for the first of `parts` git's push error `err` says the lease refused
/// (` ! [rejected]  <branch> -> <branch> (stale info)`), if any.
fn lease_refused(err: &str, parts: &[&StackPart]) -> Option<String> {
    err.lines()
        .filter(|line| line.contains("(stale info)"))
        .find_map(|line| {
            let (_, dst) = line.split_once("-> ")?;
            let branch = dst.split_once(" (")?.0.trim();
            let part = parts.iter().find(|part| part.branch == branch)?;
            Some(overwrite_error(&part.name, part.pr))
        })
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
    fn layer_counts_count_each_layers_files_and_lines() {
        let hunks = parse_hunks(DIFF);
        let mut stack = Stack::new("main", "feat");
        // The doc hunk in docs, the others in logic or unsorted (the bottom layer); none in tests.
        stack.sides.insert(hunks[0].key.clone(), "docs".into());
        stack.sides.insert(hunks[1].key.clone(), "logic".into());
        stack.sides.insert(hunks[3].key.clone(), "gone".into());
        let source = Source {
            branch: "feat".into(),
            base: "main".into(),
            merge_base: String::new(),
            head: String::new(),
            hunks,
        };
        let counts = |files, added, removed| git::ChangeCounts {
            files,
            added,
            removed,
        };
        assert_eq!(
            layer_counts(&source, &stack),
            [counts(2, 2, 1), counts(0, 0, 0), counts(1, 1, 1)]
        );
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
        let answer = "Sure:\n```json\n{\"h1\": \"l3\", \"h2\": \"l1\", \"h3\": \" L2 \", \
            \"h9\": \"l2\", \"x\": \"l2\", \"h4\": 3, \"h5\": \"l4\"}\n```";
        assert_eq!(parse_sides(answer, 5, 3), [2, 0, 1, 0, 0]);
        assert_eq!(parse_sides("no json here", 2, 3), [0, 0]);
        assert_eq!(parse_sides("{\"h1\": \"l2\"", 1, 3), [0]);
        assert_eq!(parse_sides("{\"h0\": \"l2\"}", 1, 3), [0]);
        assert_eq!(parse_sides("{\"h1\": \"l0\"}", 1, 3), [0]);
    }

    #[test]
    fn prompt_lists_layers_and_hunks_by_id() {
        let hunks = parse_hunks(DIFF);
        let refs: Vec<&Hunk> = hunks.iter().collect();
        let mut stack = Stack::new("main", "feat");
        stack
            .add_layer(1, "Renames", "Pure renames, no behavior change", "feat")
            .unwrap();
        stack.parts[2].instruction.clear();
        let layers: Vec<&StackPart> = stack.parts.iter().collect();
        let prompt = classify_prompt(&layers, &refs);
        assert!(prompt.contains("\"l1\" (Logic): Code, config"));
        assert!(prompt.contains("\"l2\" (Renames): Pure renames, no behavior change\n"));
        assert!(prompt.contains("\"l3\" (Tests): (no instruction: go by its name)\n"));
        assert!(prompt.contains("\"l4\" (Docs & comments): Only documentation"));
        assert!(prompt.contains("or you're unsure, say \"l1\""));
        assert!(prompt.contains("<hunk id=\"h1\" file=\"a.rs\">\n@@ -1,3 +1,3 @@\n-// old doc\n"));
        assert!(prompt.contains("<hunk id=\"h4\" file=\"img.png\">\n(a file change"));
        assert!(prompt.ends_with("no prose, no code fence."));
    }

    #[test]
    fn unsorted_hunks_are_the_unsaved_ones() {
        let hunks = parse_hunks(DIFF);
        let sides = BTreeMap::from([(hunks[1].key.clone(), "docs".to_string())]);
        assert_eq!(unsorted(&hunks, &sides), [0, 2, 3]);
    }

    #[test]
    fn a_stack_names_its_parts_after_the_branch() {
        let stack = Stack::new("main", "T-1/api");
        let branches: Vec<&str> = stack.parts.iter().map(|p| p.branch.as_str()).collect();
        assert_eq!(branches, ["T-1/api-core", "T-1/api-tests", "T-1/api-docs"]);
        let names: Vec<&str> = stack.parts.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Logic", "Tests", "Docs & comments"]);
        assert_eq!(stack.part_base(0), "main");
        assert_eq!(stack.part_base(2), "T-1/api-tests");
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

    #[test]
    fn stacks_saved_before_layers_load_as_two_default_layers() {
        let old = r#"{"base": "main", "parts": [
            {"branch": "feat-core", "side": "logic", "pr": 12, "url": "u12"},
            {"branch": "feat-docs", "side": "docs"}],
            "sides": {"a.rs#1": "logic", "a.rs#2": "docs"}}"#;
        let stack: Stack = serde_json::from_str(old).unwrap();
        let ids: Vec<&str> = stack.parts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["logic", "docs"]);
        assert_eq!(stack.parts[0].name, "Logic");
        assert_eq!(stack.parts[0].instruction, LOGIC);
        assert_eq!(stack.parts[1].name, "Docs & comments");
        assert_eq!(stack.parts[1].instruction, DOCS);
        assert_eq!(stack.parts[0].branch, "feat-core");
        assert_eq!(stack.parts[0].pr, Some(12));
        assert_eq!(stack.layer(&stack.sides["a.rs#2"]), Some(1));
        // Saved again, it has ids and no sides.
        let json = serde_json::to_string(&stack).unwrap();
        assert!(!json.contains("\"side\""));
        assert_eq!(serde_json::from_str::<Stack>(&json).unwrap(), stack);
    }

    #[test]
    fn layers_are_added_edited_moved_split_merged_and_removed() {
        let mut stack = Stack::new("main", "feat");
        stack.parts.remove(1);
        let id = stack
            .add_layer(1, " Config / build ", "Build files", "feat")
            .unwrap();
        assert_eq!(stack.parts[1].branch, "feat-config-build");
        assert_eq!(stack.parts[1].name, "Config / build");
        // Same name: another branch.
        let again = stack.add_layer(3, "Config build", "", "feat").unwrap();
        assert_ne!(again, id);
        assert_eq!(stack.parts[3].branch, "feat-config-build-2");
        assert!(stack.add_layer(0, "  ", "", "feat").is_err());
        assert_eq!(slug("Docs & comments!"), "docs-comments");

        stack.edit_layer(1, "Build", "Only build files").unwrap();
        assert_eq!(stack.parts[1].branch, "feat-config-build");
        assert_eq!(stack.parts[1].instruction, "Only build files");

        assert!(stack.move_layer(1, true));
        let ids: Vec<&str> = stack.parts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["logic", "docs", id.as_str(), again.as_str()]);
        assert!(!stack.move_layer(3, true));
        assert!(!stack.move_layer(0, false));

        // Hunks: two logic, one docs, one in `id`.
        let mut sides: Vec<String> = ["logic", "docs", "logic", id.as_str()]
            .map(String::from)
            .to_vec();
        let upper = stack
            .split_layer(0, ("Core", "The core"), ("Helpers", "Helpers"), "feat")
            .unwrap();
        assert_eq!(stack.parts[0].id, "logic");
        assert_eq!(stack.parts[0].name, "Core");
        assert_eq!(stack.parts[1].id, upper);
        assert_eq!(stack.parts[1].branch, "feat-helpers");

        let removed = stack.merge_layers(2, &mut sides).unwrap();
        assert_eq!(removed.id, id);
        assert_eq!(stack.parts[2].id, "docs");
        assert_eq!(stack.parts[2].name, "Docs & comments + Build");
        assert_eq!(sides, ["logic", "docs", "logic", "docs"]);
        assert!(
            stack
                .merge_layers(stack.parts.len() - 1, &mut sides)
                .is_none()
        );

        let removed = stack.remove_layer(2, 0, &mut sides).unwrap();
        assert_eq!(removed.id, "docs");
        assert_eq!(sides, ["logic"; 4]);
        assert!(stack.remove_layer(0, 0, &mut sides).is_err());
    }

    #[test]
    fn merged_layers_join_names_and_instructions() {
        let mut stack = Stack::new("main", "feat");
        let mut sides = vec!["tests".to_string(), "docs".to_string()];
        let removed = stack.merge_layers(1, &mut sides).unwrap();
        assert_eq!(removed.branch, "feat-docs");
        assert_eq!(stack.parts[1].name, "Tests + Docs & comments");
        assert_eq!(stack.parts[1].instruction, format!("{TESTS}\n{DOCS}"));
        assert_eq!(sides, ["tests", "tests"]);
    }

    #[test]
    fn empty_layers_are_left_out_of_the_built_stack() {
        let mut stack = Stack::new("main", "feat");
        stack.parts[1].empty = true;
        assert_eq!(stack.part_base(2), "feat-core");
        let built = stack.built();
        let ids: Vec<&str> = built.parts.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["logic", "docs"]);
        assert_eq!(built.part_base(1), "feat-core");
    }

    #[test]
    fn apply_errors_name_the_layer_and_file() {
        let err = "error: patch failed: src/a.rs:12\nerror: src/a.rs: patch does not apply";
        let said = apply_error("Tests", err);
        assert!(said.starts_with("Applying the Tests layer failed in src/a.rs: "));
        assert!(apply_error("Logic", "boom").starts_with("Applying the Logic layer failed: "));
    }

    #[test]
    fn push_args_lease_each_part_on_what_plex_pushed() {
        let mut stack = Stack::new("main", "feat");
        stack.parts[0].pushed = "abc123".to_string();
        stack.parts[1].pr = Some(7);
        let parts: Vec<&StackPart> = stack.parts.iter().collect();
        let leases = [Some("abc123".to_string()), Some(String::new()), None];
        assert_eq!(
            push_args("origin", &parts, &leases),
            [
                "push",
                "--force-with-lease=refs/heads/feat-core:abc123",
                // Not on the remote: it must not be there.
                "--force-with-lease=refs/heads/feat-tests:",
                // Never pushed, no PR: git's lease on the remote-tracking ref.
                "--force-with-lease=refs/heads/feat-docs",
                "--",
                "origin",
                "refs/heads/feat-core:refs/heads/feat-core",
                "refs/heads/feat-tests:refs/heads/feat-tests",
                "refs/heads/feat-docs:refs/heads/feat-docs",
            ]
        );
    }

    #[test]
    fn a_refused_lease_says_who_changed_what_in_plain_words() {
        let mut stack = Stack::new("main", "feat");
        stack.parts[1].pr = Some(7);
        let parts: Vec<&StackPart> = stack.parts.iter().collect();
        let err = "To github.com:me/plex.git\n \
            ! [rejected]        feat-tests -> feat-tests (stale info)\n\
            error: failed to push some refs to 'github.com:me/plex.git'";
        let said = lease_refused(err, &parts).unwrap();
        assert!(
            said.starts_with(
                "Tests (#7) has commits on GitHub that Plex didn't push: someone \
                changed this PR. Re-splitting"
            ),
            "{said}"
        );
        assert!(!said.contains("stale info"));
        assert_eq!(lease_refused("fatal: no remote", &parts), None);
    }

    #[test]
    fn the_pushed_commit_is_saved_and_older_parts_load_without_it() {
        let mut stack = Stack::new("main", "feat");
        stack.set_pushed(&[("feat-docs".to_string(), "abc".to_string())]);
        assert_eq!(stack.parts[2].pushed, "abc");
        let json = serde_json::to_string(&stack).unwrap();
        assert_eq!(json.matches("pushed").count(), 1);
        let loaded: Stack = serde_json::from_str(&json).unwrap();
        assert_eq!(loaded, stack);
        let old: StackPart = serde_json::from_str(r#"{"side": "logic", "branch": "b"}"#).unwrap();
        assert_eq!(old.pushed, "");
    }

    /// Runs git in `dir` as someone with an identity (asserting it worked); its output trimmed.
    fn run(dir: &Path, args: &[&str]) -> String {
        let id = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ];
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(id)
            .args(args)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "git {args:?}: {said}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Commits `file` with `text` in `dir`.
    fn commit(dir: &Path, file: &str, text: &str) {
        std::fs::write(dir.join(file), text).unwrap();
        run(dir, &["add", "."]);
        run(dir, &["commit", "-q", "-m", file]);
    }

    /// A bare origin, a repo cloned from it (`here`, where Plex works) with the stack main ←
    /// feat-core (#1) ← feat-tests (#2) pushed (each one commit, as Plex builds them), and
    /// another clone (`github`, standing in for GitHub's buttons). Its temp folder, the two
    /// clones and the stack.
    fn pushed_stack(name: &str) -> (PathBuf, PathBuf, PathBuf, Stack) {
        let root = std::env::temp_dir().join(format!("plex-lease-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        run(&root, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
        run(&root, &["init", "-q", "-b", "main", "here"]);
        let here = root.join("here");
        run(&here, &["remote", "add", "origin", "../origin.git"]);
        commit(&here, "shared.txt", "one\ntwo\nthree\n");
        run(&here, &["push", "-q", "origin", "main"]);
        let mut stack = Stack::new("main", "feat");
        stack.parts.remove(2);
        for (n, part) in stack.parts.iter_mut().enumerate() {
            run(&here, &["checkout", "-q", "-b", &part.branch]);
            commit(&here, &format!("{}.txt", part.id), "its own\n");
            run(&here, &["push", "-q", "origin", &part.branch]);
            part.pr = Some(n as u64 + 1);
            part.pushed = run(&here, &["rev-parse", "HEAD"]);
        }
        run(&root, &["clone", "-q", "origin.git", "github"]);
        (root.clone(), here, root.join("github"), stack)
    }

    /// Moves main on origin from `github`.
    fn move_main(github: &Path, line: &str) {
        run(github, &["checkout", "-q", "main"]);
        run(github, &["pull", "-q", "origin", "main"]);
        commit(github, "shared.txt", &format!("one\n{line}\nthree\n"));
        run(github, &["push", "-q", "origin", "main"]);
    }

    /// GitHub's "Rebase" on `branch`'s PR: its commit replayed onto `onto` (on origin), pushed.
    fn rebase(github: &Path, branch: &str, onto: &str) {
        run(github, &["fetch", "-q", "origin"]);
        run(
            github,
            &["checkout", "-q", "-B", branch, &format!("origin/{branch}")],
        );
        run(github, &["rebase", "-q", &format!("origin/{onto}")]);
        run(github, &["push", "-q", "-f", "origin", branch]);
    }

    fn remote_head(github: &Path, branch: &str) -> Option<String> {
        let line = run(
            github,
            &["ls-remote", "origin", &format!("refs/heads/{branch}")],
        );
        line.split('\t').next().map(str::to_string)
    }

    fn leases_of(here: &Path, stack: &Stack) -> Result<Vec<Option<String>>, String> {
        leases(here, "origin", stack, &stack.resplit_pushes())
    }

    #[test]
    fn a_bottom_part_github_rebased_onto_a_newer_base_is_leased_at_its_new_head() {
        let (root, here, github, stack) = pushed_stack("rebased");
        move_main(&github, "two, on main");
        rebase(&github, "feat-core", "main");
        let core = remote_head(&github, "feat-core");
        assert_ne!(core.as_deref(), Some(stack.parts[0].pushed.as_str()));
        let tests = Some(stack.parts[1].pushed.clone());
        assert_eq!(leases_of(&here, &stack).unwrap(), [core, tests]);
        // Fetched into the remote-tracking refs only.
        assert_eq!(
            run(&here, &["rev-parse", "feat-core"]),
            stack.parts[0].pushed
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_bottom_part_updated_from_its_base_by_a_merge_commit_is_leased_at_it() {
        let (root, here, github, stack) = pushed_stack("merged");
        move_main(&github, "two, on main");
        run(
            &github,
            &["checkout", "-q", "-B", "feat-core", "origin/feat-core"],
        );
        run(&github, &["merge", "-q", "--no-edit", "origin/main"]);
        run(&github, &["push", "-q", "origin", "feat-core"]);
        let leased = leases_of(&here, &stack).unwrap();
        assert_eq!(leased[0], remote_head(&github, "feat-core"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_higher_part_rebased_onto_the_part_below_is_leased_at_its_new_head() {
        let (root, here, github, stack) = pushed_stack("higher");
        move_main(&github, "two, on main");
        rebase(&github, "feat-core", "main");
        rebase(&github, "feat-tests", "feat-core");
        let heads = vec![
            remote_head(&github, "feat-core"),
            remote_head(&github, "feat-tests"),
        ];
        assert_eq!(leases_of(&here, &stack).unwrap(), heads);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_part_rebased_before_its_base_moved_again_is_leased_through_the_merge_base() {
        let (root, here, github, stack) = pushed_stack("moved");
        move_main(&github, "two, on main");
        rebase(&github, "feat-core", "main");
        move_main(&github, "two, on main again");
        let leased = leases_of(&here, &stack).unwrap();
        assert_eq!(leased[0], remote_head(&github, "feat-core"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_commit_someone_pushed_to_a_part_is_still_refused() {
        let (root, here, github, stack) = pushed_stack("extra");
        move_main(&github, "two, on main");
        rebase(&github, "feat-core", "main");
        commit(&github, "core.txt", "their fix\n");
        run(&github, &["push", "-q", "origin", "feat-core"]);
        let err = leases_of(&here, &stack).unwrap_err();
        assert!(
            err.starts_with("Logic (#1) has commits on GitHub that Plex didn't push"),
            "{err}"
        );
        assert!(err.contains("Continue from PR"), "{err}");
        let _ = std::fs::remove_dir_all(root);
    }
}
