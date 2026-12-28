//! "Merge <base> up the stack" (docs/GITHUB.md, "Updating a stack from its base"): a stack of
//! PR branches whose bottom one is behind `origin/<base>`, brought up to date by merging (never
//! rebasing, no force-push of a branch): `origin/<base>` into the bottom branch, then each
//! branch into the one above, each pushed. Without the base, "Update the PRs above": only each
//! branch into the one above (a PR task's stack, docs/TASKS.md). The plan, the checks before
//! it, how its branches stand against the ones below, and each step's git work. No gpui.

use std::fmt;
use std::path::{Path, PathBuf};

use crate::git::{self, Merged};
use crate::stack::{self, Stack};

/// The remote the base is fetched from and the branches pushed to.
pub const REMOTE: &str = "origin";

/// A stack to bring up to date: its branches bottom first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    // A folder of the repo: fetched there, its worktrees listed.
    pub repo: PathBuf,
    // What the bottom branch's PR merges into; `None`: the repo's default branch.
    pub base: Option<String>,
    pub branches: Vec<PlanBranch>,
    // The PR task continuing it (its id): lower changes are carried up ("Update the PRs
    // above"), and whether they were is shown (`states`).
    pub task: Option<String>,
}

/// A branch of a `Plan`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanBranch {
    pub branch: String,
    // Where the workspace knows it's checked out (what shows it); a run lists worktrees again.
    pub worktree: Option<PathBuf>,
    // A task agent works there: a conflict is its to resolve.
    pub agent: bool,
    // A task agent's branch split into stacked PRs: merged into, then its parts rebuilt.
    pub split: Option<Stack>,
    // Its PR's number, when known: what it's called in alerts.
    pub pr: Option<u64>,
}

impl PlanBranch {
    /// What alerts call it: `#12`, else its branch.
    pub fn label(&self) -> String {
        match self.pr {
            Some(number) => format!("#{number}"),
            None => self.branch.clone(),
        }
    }
}

impl Plan {
    /// Tells plans apart, also once their branches' details changed: the repo and branches.
    pub fn key(&self) -> String {
        let branches: Vec<&str> = (self.branches.iter())
            .map(|branch| branch.branch.as_str())
            .collect();
        format!("{}\n{}", self.repo.display(), branches.join("\n"))
    }

    /// Whether one of its branches is checked out in `worktree` (as the workspace knows it).
    pub fn shows_in(&self, worktree: &Path) -> bool {
        (self.branches.iter()).any(|branch| branch.worktree.as_deref() == Some(worktree))
    }

    /// What step `ix` merges into its branch, short and as a full ref: `origin/<base>` into the
    /// bottom one, else the branch below (a split one's own branch, which the one above started
    /// from).
    pub fn merges_in(&self, ix: usize, base: &str) -> (String, String) {
        match ix.checked_sub(1).and_then(|below| self.branches.get(below)) {
            Some(below) => (below.branch.clone(), format!("refs/heads/{}", below.branch)),
            None => (
                format!("{REMOTE}/{base}"),
                format!("refs/remotes/{REMOTE}/{base}"),
            ),
        }
    }

    /// What it will do, a line per step, bottom first: for the confirm. Without `from_base`,
    /// the bottom branch is only pushed.
    pub fn describe(&self, base: &str, from_base: bool) -> Vec<String> {
        (self.branches.iter().enumerate())
            .map(|(ix, branch)| {
                let (from, _) = self.merges_in(ix, base);
                let mut line = match ix == 0 && !from_base {
                    true => format!("Push {} if it has commits origin lacks", branch.branch),
                    false => format!("Merge {from} into {}", branch.branch),
                };
                if let Some(split) = &branch.split {
                    let names: Vec<String> = (split.built().parts.into_iter())
                        .map(|part| part.name)
                        .collect();
                    line.push_str(&format!(
                        ", then rebuild its stacked PRs ({}) and push them as Re-split does",
                        names.join(", ")
                    ));
                }
                line
            })
            .collect()
    }
}

/// Why a stack can't be updated now, in plain words.
#[derive(Clone, Debug, PartialEq)]
pub enum Refusal {
    // The branch isn't checked out in any worktree: a worktree can be added for it.
    NoWorktree(String),
    // Its worktree has uncommitted changes.
    Changes { branch: String, worktree: PathBuf },
    // The local and remote branch both have commits the other lacks (one only behind is
    // fast-forwarded).
    Diverged { branch: String, worktree: PathBuf },
    Failed(String),
}

impl Refusal {
    /// The branch it's about, if one.
    pub fn branch(&self) -> Option<&str> {
        match self {
            Refusal::NoWorktree(branch)
            | Refusal::Changes { branch, .. }
            | Refusal::Diverged { branch, .. } => Some(branch),
            Refusal::Failed(_) => None,
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::NoWorktree(branch) => write!(
                f,
                "{branch} isn't checked out in any worktree: add a worktree for it, then try again."
            ),
            Refusal::Changes { branch, worktree } => write!(
                f,
                "{branch} has uncommitted changes in {}: commit or stash them first.",
                crate::paths::home_relative(worktree)
            ),
            Refusal::Diverged { branch, worktree } => write!(
                f,
                "{branch} and {REMOTE}/{branch} both have commits the other lacks: merge \
                {REMOTE}/{branch} into it in {} (ask its agent), push, then check again.",
                crate::paths::home_relative(worktree)
            ),
            Refusal::Failed(err) => write!(f, "{err}"),
        }
    }
}

/// What a run starts from: the base, and where each branch is checked out (in plan order).
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    pub base: String,
    pub worktrees: Vec<PathBuf>,
}

/// What merging a stack's base up it is called, everywhere: its buttons, ports and runs.
pub fn update_title(base: &str) -> String {
    format!("Update from {base}")
}

/// The base of `plan`: its own, else the repo's default branch. Blocking (runs git).
pub fn base_of(plan: &Plan) -> Result<String, String> {
    match &plan.base {
        Some(base) => Ok(base.clone()),
        None => stack::default_branch(&plan.repo),
    }
}

/// Whether `plan`'s bottom branch lacks commits of `origin/<base>` (fetched before): the base
/// when it does. Blocking (runs git).
pub fn behind(plan: &Plan) -> Option<String> {
    let bottom = plan.branches.first()?;
    let base = base_of(plan).ok()?;
    let (_, from) = plan.merges_in(0, &base);
    // The PR's branch is the one on origin: a tracked PR's isn't checked out here (no local
    // branch, never behind before), and a stale local one isn't what GitHub merges. A branch
    // not pushed yet is its local one.
    let remote = format!("refs/remotes/{REMOTE}/{}", bottom.branch);
    let local = format!("refs/heads/{}", bottom.branch);
    let bottom = match git::ref_exists(&plan.repo, &remote) {
        true => remote,
        false => local,
    };
    git::ref_lacks_commits_of(&plan.repo, &bottom, &from).then_some(base)
}

/// How a branch of a stack stands against the ones below it (`states`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchState {
    // The lowest branch below (its index) whose commits it lacks: lower changes not carried up.
    pub behind: Option<usize>,
    // Its worktree has uncommitted changes: they're in no branch above.
    pub dirty: bool,
}

/// Each branch's `BranchState`, bottom first: behind once the branch below isn't in it (local
/// branches, `git merge-base --is-ancestor`) or the one below is behind. Blocking (runs git).
pub fn states(plan: &Plan) -> Vec<BranchState> {
    let mut states: Vec<BranchState> = Vec::new();
    for (ix, branch) in plan.branches.iter().enumerate() {
        let behind = ix.checked_sub(1).and_then(|below| {
            let lacks = || {
                let into = format!("refs/heads/{}", branch.branch);
                let of = format!("refs/heads/{}", plan.branches[below].branch);
                git::ref_lacks_commits_of(&plan.repo, &into, &of)
            };
            states[below].behind.or_else(|| lacks().then_some(below))
        });
        let dirty = (branch.worktree.as_deref())
            .is_some_and(|worktree| git::has_changes(worktree).unwrap_or(false));
        states.push(BranchState { behind, dirty });
    }
    states
}

/// Fetches, then checks each branch can be merged into: checked out in a worktree without
/// uncommitted changes, fast-forwarded when only behind its remote branch, not diverged from
/// it. Blocking (network).
pub fn prepare(plan: &Plan) -> Result<Ready, Refusal> {
    git::fetch(&plan.repo, REMOTE).map_err(Refusal::Failed)?;
    let base = base_of(plan).map_err(Refusal::Failed)?;
    let listed = git::worktrees(&plan.repo).map_err(Refusal::Failed)?;
    catch_up_base(plan, &base, &listed);
    let mut worktrees = Vec::new();
    for branch in &plan.branches {
        let name = &branch.branch;
        let worktree = (listed.iter())
            .find(|worktree| worktree.branch.as_deref() == Some(name.as_str()))
            .ok_or_else(|| Refusal::NoWorktree(name.clone()))?;
        if git::has_changes(&worktree.path).map_err(Refusal::Failed)? {
            return Err(Refusal::Changes {
                branch: name.clone(),
                worktree: worktree.path.clone(),
            });
        }
        let local = format!("refs/heads/{name}");
        let remote = format!("refs/remotes/{REMOTE}/{name}");
        if git::ref_lacks_commits_of(&plan.repo, &local, &remote) {
            if git::ref_lacks_commits_of(&plan.repo, &remote, &local) {
                return Err(Refusal::Diverged {
                    branch: name.clone(),
                    worktree: worktree.path.clone(),
                });
            }
            // Only behind (e.g. pushed from elsewhere, or an old local copy of a PR's branch).
            git::fast_forward(&worktree.path, name).map_err(Refusal::Failed)?;
        }
        worktrees.push(worktree.path.clone());
    }
    Ok(Ready { base, worktrees })
}

/// Fast-forwards the local base branch to `origin/<base>`, so it isn't left behind the stack
/// merged from it: only when it's just behind, and checked out nowhere or in a worktree without
/// uncommitted changes. Anything else leaves it as it is; the run merges `origin/<base>`
/// either way. Blocking.
fn catch_up_base(plan: &Plan, base: &str, listed: &[git::Worktree]) {
    let checked_out = (listed.iter()).find(|worktree| worktree.branch.as_deref() == Some(base));
    let _ = match checked_out {
        Some(worktree) => match git::has_changes(&worktree.path) {
            Ok(false) => git::fast_forward(&worktree.path, base).map(|_| ()),
            _ => Ok(()),
        },
        None => git::fast_forward_ref(&plan.repo, base).map(|_| ()),
    };
}

/// Whether `branch` (checked out in `worktree`) has every commit of ref `from`: merged. Blocking.
pub fn has_merged(worktree: &Path, branch: &str, from: &str) -> bool {
    !git::ref_lacks_commits_of(worktree, &format!("refs/heads/{branch}"), from)
}

/// After merging `merged` (as git words it, e.g. `origin/main`) into `branch` (checked out in
/// `worktree`): pushes it when the remote has it (never forced; a branch only here stays here),
/// and rebuilds and pushes its parts once split (`changed`: it got new commits). The split stack
/// rebuilt, to save. Blocking (network).
pub fn publish(
    worktree: &Path,
    merged: &str,
    branch: &str,
    split: Option<&Stack>,
    changed: bool,
) -> Result<Option<Stack>, String> {
    let remote = format!("refs/remotes/{REMOTE}/{branch}");
    let local = format!("refs/heads/{branch}");
    let pushing = git::ref_lacks_commits_of(worktree, &remote, &local);
    if pushing {
        git::push_branch(worktree, REMOTE, branch)?;
    }
    match split {
        Some(stack) if changed => stack::rebuild(worktree, stack).map(Some).map_err(|err| {
            // What's done, then what isn't: the merge stays, its layers are as they were.
            let pushed = if pushing { " and pushed it" } else { "" };
            format!(
                "Merged {merged} into {branch}{pushed}, but didn't rebuild its stacked PRs: {err}"
            )
        }),
        _ => Ok(None),
    }
}

/// What merging step `ix` came to.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    // Merged (or nothing to merge) and published; the split stack rebuilt, to save.
    Done(Option<Stack>),
    // It conflicted and was aborted: someone resolves it.
    Conflict,
}

/// Step `ix` of `plan`: merges what it merges in (`Plan::merges_in`) into its branch checked
/// out in `worktree`, then publishes it; the bottom one without `from_base` is only published.
/// Blocking (network).
pub fn merge_step(
    plan: &Plan,
    ix: usize,
    base: &str,
    from_base: bool,
    worktree: &Path,
) -> Result<Outcome, String> {
    let branch = &plan.branches[ix];
    if ix == 0 && !from_base {
        // Its commits go up the stack: its own PR gets them too. Nothing merged, so nothing
        // rebuilt (`changed` false), and what was merged is never said.
        let split = publish(worktree, "", &branch.branch, branch.split.as_ref(), false)?;
        return Ok(Outcome::Done(split));
    }
    let (short, from) = plan.merges_in(ix, base);
    // As git words it for a branch name.
    let what = match ix {
        0 => "remote-tracking branch",
        _ => "branch",
    };
    let message = format!("Merge {what} '{short}' into {}", branch.branch);
    match git::merge(worktree, &from, &message)? {
        Merged::Conflict => Ok(Outcome::Conflict),
        merged => {
            let changed = merged == Merged::Clean;
            let split = publish(
                worktree,
                &short,
                &branch.branch,
                branch.split.as_ref(),
                changed,
            )?;
            Ok(Outcome::Done(split))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(branches: &[&str]) -> Plan {
        Plan {
            repo: PathBuf::from("/r"),
            base: Some("main".into()),
            branches: (branches.iter())
                .map(|branch| PlanBranch {
                    branch: branch.to_string(),
                    worktree: Some(PathBuf::from(format!("/w/{branch}"))),
                    ..PlanBranch::default()
                })
                .collect(),
            ..Plan::default()
        }
    }

    #[test]
    fn steps_merge_the_base_then_each_branch_below() {
        let plan = plan(&["a", "b", "c"]);
        assert_eq!(
            plan.merges_in(0, "main"),
            ("origin/main".into(), "refs/remotes/origin/main".into())
        );
        assert_eq!(
            plan.merges_in(2, "main"),
            ("b".into(), "refs/heads/b".into())
        );
        assert_eq!(
            plan.describe("main", true),
            [
                "Merge origin/main into a",
                "Merge a into b",
                "Merge b into c"
            ]
        );
        // Updating the PRs above: the bottom one only pushed.
        assert_eq!(
            plan.describe("main", false)[0],
            "Push a if it has commits origin lacks"
        );
        assert!(plan.shows_in(Path::new("/w/b")));
        assert!(!plan.shows_in(Path::new("/w/d")));
    }

    #[test]
    fn a_split_branch_is_merged_into_then_its_parts_rebuilt() {
        let mut plan = plan(&["a", "b"]);
        let mut split = Stack::new("main", "a");
        split.parts[1].empty = true;
        plan.branches[0].split = Some(split);
        let lines = plan.describe("dev", true);
        assert_eq!(
            lines[0],
            "Merge origin/dev into a, then rebuild its stacked PRs (Logic, Docs & comments) and \
            push them as Re-split does"
        );
        // The branch above merges the split one's own branch, which it started from.
        assert_eq!(lines[1], "Merge a into b");
    }

    #[test]
    fn refusals_say_what_to_do() {
        let text = Refusal::Diverged {
            branch: "b".into(),
            worktree: PathBuf::from("/w/b"),
        }
        .to_string();
        assert!(
            text.contains("b and origin/b both have commits the other lacks: merge origin/b"),
            "{text}"
        );
        let text = Refusal::NoWorktree("c".into()).to_string();
        assert!(text.contains("add a worktree"), "{text}");
    }

    #[test]
    fn branches_are_called_by_their_pr() {
        let mut plan = plan(&["a"]);
        assert_eq!(plan.branches[0].label(), "a");
        plan.branches[0].pr = Some(12);
        assert_eq!(plan.branches[0].label(), "#12");
    }

    #[test]
    fn keys_tell_stacks_apart_by_branches() {
        let mut other = plan(&["a", "b"]);
        assert_ne!(plan(&["a", "b", "c"]).key(), other.key());
        other.branches[0].agent = true;
        assert_eq!(plan(&["a", "b"]).key(), other.key());
    }
}
