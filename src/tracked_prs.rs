//! Tracked PRs (docs/GITHUB.md, "Tracked PRs"): the PRs and stacks a workspace's user works on,
//! listed in the sidebar's PRs section. What's saved of them, and adding (grouping a PR into
//! the stack it's in instead of listing it twice), removing and finding them; the brief of an
//! agent asked to work on one; its folder and walkthrough. No gpui.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::github::{BranchStack, PrHit, PullRequest};
use crate::task_mcp::Walkthrough;

/// A tracked pull request.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TrackedPr {
    // `owner/name` on GitHub.
    pub repo: String,
    // The workspace repo's folder it's from.
    pub local: PathBuf,
    pub number: u64,
    pub url: String,
    // Its head branch, and the branch it merges into, as last known.
    pub branch: String,
    pub base: String,
}

impl TrackedPr {
    /// From a PR picked in the PR picker.
    pub fn from_hit(hit: &PrHit) -> Self {
        TrackedPr {
            repo: hit.repo.clone(),
            local: hit.local.clone(),
            number: hit.number,
            url: hit.url.clone(),
            branch: hit.head_ref_name.clone(),
            base: hit.base_ref_name.clone(),
        }
    }

    /// From `branch`'s PR of the repo in folder `local`, as looked up.
    pub fn from_pr(local: &Path, branch: &str, pr: &PullRequest) -> Self {
        TrackedPr {
            repo: repo_of_url(&pr.url).unwrap_or_default(),
            local: local.to_path_buf(),
            number: pr.number,
            url: pr.url.clone(),
            branch: branch.to_string(),
            base: pr.base_ref_name.clone(),
        }
    }

    fn same(&self, other: &TrackedPr) -> bool {
        self.local == other.local && self.number == other.number
    }

    // Stacked right on `other`: it merges into `other`'s branch, in the same repo.
    fn on(&self, other: &TrackedPr) -> bool {
        self.local == other.local && self.base == other.branch && !self.same(other)
    }
}

/// A sidebar row: one PR, or a stack of them bottom first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tracked {
    pub prs: Vec<TrackedPr>,
    // The worktree of the Claude asked to work on it ("Ask agent…"): its top branch's. The row
    // shows that Claude while one is open there.
    pub agent: Option<PathBuf>,
    // Its walkthrough ("Walk me through" in its panel) and the page shown last.
    pub walkthrough: Option<Walkthrough>,
    pub walkthrough_page: usize,
}

impl Tracked {
    pub fn is_stack(&self) -> bool {
        self.prs.len() > 1
    }

    /// The top PR (a single PR's own).
    pub fn top(&self) -> Option<&TrackedPr> {
        self.prs.last()
    }

    /// Whether it has `branch` of the repo in folder `local`.
    pub fn has(&self, local: &Path, branch: &str) -> bool {
        (self.prs.iter()).any(|pr| pr.local == local && pr.branch == branch)
    }

    /// Tells rows apart (which stack row is expanded): its repo and bottom PR's number.
    pub fn id(&self) -> String {
        (self.prs.first()).map_or(String::new(), |pr| {
            format!("{}#{}", pr.local.display(), pr.number)
        })
    }

    /// Name of its folder in the workspace's `prs/` (its walkthrough's, its agent's brief):
    /// its repo's folder name and bottom PR's number, safe as a file name.
    pub fn folder_name(&self) -> String {
        (self.prs.first()).map_or(String::new(), |pr| {
            let repo = crate::task::safe_name_for(&crate::paths::folder_name(&pr.local));
            format!("{repo}-pr-{}", pr.number)
        })
    }

    /// The branch PR `ix`'s changes are since: the part below's in a stack, else its base.
    pub fn base_of(&self, ix: usize) -> &str {
        match ix.checked_sub(1).and_then(|below| self.prs.get(below)) {
            Some(below) => &below.branch,
            None => self.prs.get(ix).map_or("", |pr| pr.base.as_str()),
        }
    }

    // Whether `pr` is in it, or stacked right on or under one of its PRs.
    fn joins(&self, pr: &TrackedPr) -> bool {
        (self.prs.iter()).any(|own| own.same(pr) || own.on(pr) || pr.on(own))
    }
}

/// `owner/name` of a PR's GitHub page `url` (`https://github.com/owner/name/pull/12`).
pub fn repo_of_url(url: &str) -> Option<String> {
    let path = url.split("://").nth(1)?.split_once('/')?.1;
    let mut parts = path.split('/');
    let (owner, name) = (parts.next()?, parts.next()?);
    (!owner.is_empty() && !name.is_empty()).then(|| format!("{owner}/{name}"))
}

/// Adds the PRs `new` (one, or a stack bottom first): each PR already tracked is updated, and
/// every row holding one of them or stacked on / under one of them is merged with them into
/// one row (where the first such row was), ordered bottom first. Whether anything changed.
pub fn add(rows: &mut Vec<Tracked>, new: Vec<TrackedPr>) -> bool {
    if new.is_empty() {
        return false;
    }
    let before = rows.clone();
    let mut group = Tracked {
        prs: new,
        ..Tracked::default()
    };
    let mut at = None;
    // Merging a row can bring in PRs another row joins: again until none does.
    while let Some(ix) = rows.iter().position(|row| {
        (row.prs.iter()).any(|pr| group.joins(pr)) || (group.prs.iter()).any(|pr| row.joins(pr))
    }) {
        let row = rows.remove(ix);
        at = Some(at.map_or(ix, |at: usize| at.min(ix)));
        group.agent = group.agent.or(row.agent);
        // Its steps still name their branches; "Re-generate" covers the PRs joined.
        if group.walkthrough.is_none() {
            group.walkthrough = row.walkthrough;
            group.walkthrough_page = row.walkthrough_page;
        }
        for pr in row.prs {
            // What's added is newer than what was saved.
            if !group.prs.iter().any(|own| own.same(&pr)) {
                group.prs.push(pr);
            }
        }
    }
    group.prs = bottom_first(group.prs);
    rows.insert(at.unwrap_or(rows.len()), group);
    *rows != before
}

/// Groups the rows holding PRs of `stack` (found on GitHub for the repo in folder `local`)
/// into one row with all of its PRs; nothing when none is tracked. Whether anything changed.
pub fn group_stack(rows: &mut Vec<Tracked>, local: &Path, stack: &BranchStack) -> bool {
    let tracked = |branch: &str| rows.iter().any(|row| row.has(local, branch));
    if !stack.prs.iter().any(|found| tracked(&found.branch)) {
        return false;
    }
    // Merged and closed PRs of the stack stay only if tracked already.
    let prs: Vec<TrackedPr> = (stack.prs.iter())
        .filter(|found| found.pr.state == "OPEN" || tracked(&found.branch))
        .map(|found| TrackedPr::from_pr(local, &found.branch, &found.pr))
        .collect();
    add(rows, prs)
}

/// What the Claude asked to work on `row` ("Ask agent…") reads first: its PRs with the worktree
/// each branch is checked out in (`worktrees`, as `row.prs`; it runs in the top one's), for a
/// stack how a change goes in and up, pushing, commits, then the user's `instruction`.
/// `diverged`: branches that couldn't be fast-forwarded to origin's.
pub fn ask_brief(
    row: &Tracked,
    worktrees: &[PathBuf],
    diverged: &[String],
    instruction: &str,
) -> String {
    let mut text = String::from("# Work on ");
    match row.prs.as_slice() {
        [pr] => {
            text.push_str(&format!(
                "PR #{} of {}\n\nWritten by Plex. You work on pull request #{} ({}), branch `{}`, \
                checked out in this worktree. Commit your changes here; pushing the branch \
                (`git push`, never forced) updates the PR.\n",
                pr.number, pr.repo, pr.number, pr.url, pr.branch
            ));
        }
        prs => {
            text.push_str(&format!(
                "a stack of {} PRs of {}\n\nWritten by Plex. You work on a stack of pull \
                requests, bottom first, each based on the one below; you run in the top one's \
                worktree, which has the whole stack:\n\n",
                prs.len(),
                (prs.first()).map_or("", |pr| pr.repo.as_str())
            ));
            for (ix, pr) in prs.iter().enumerate() {
                let place = match ix {
                    0 => " (bottom)",
                    ix if ix == prs.len() - 1 => " (top: has the whole stack)",
                    _ => "",
                };
                let worktree = worktrees.get(ix).map(|w| w.display().to_string());
                text.push_str(&format!(
                    "{}. #{}{place} ({}): branch `{}`, worktree {}\n",
                    ix + 1,
                    pr.number,
                    pr.url,
                    pr.branch,
                    worktree.unwrap_or_default()
                ));
            }
            text.push_str(&format!(
                "\nThe stack's rules:\n\n\
                - A change goes to the LOWEST PR it belongs in: make it in that branch's \
                worktree. {}\n\
                - {}\n\
                - Then merge it up, one branch at a time, bottom first: in each worktree above, \
                `git merge <the branch below>`, resolve any conflicts keeping both sides' \
                intent, run the tests, and commit.\n\
                - Push each branch you changed (`git push`, never forced): that updates its PR.\n\
                - {}\n\
                - Run the app and test the whole change in the top worktree, once it's merged \
                up.\n",
                crate::task::STACK_ONCE,
                crate::task::STACK_COMMIT,
                crate::task::STACK_MERGES_ONLY,
            ));
        }
    }
    for branch in diverged {
        text.push_str(&format!(
            "\nFirst: {}",
            crate::task::merge_origin_brief(branch)
        ));
    }
    text.push_str(&format!(
        "\n{}\n\n## What to do\n\n{}\n",
        crate::task::COMMIT_STYLE,
        instruction.trim()
    ));
    text
}

/// What PR `pr` is called in its row's walkthrough (the "agent" its steps name): its branch,
/// or `#<number>` when the branch isn't a valid agent name (e.g. `feat/x`).
pub fn walk_name(pr: &TrackedPr) -> String {
    match crate::task::check_name("agent", &pr.branch) {
        Ok(()) => pr.branch.clone(),
        Err(_) => format!("#{}", pr.number),
    }
}

/// The `status.json` Plex writes in `row`'s folder: its PRs as the agents its walkthrough's
/// steps are anchored to (`propose_walkthrough`), each checked out in `worktrees[ix]`.
pub fn status_json(row: &Tracked, worktrees: &[PathBuf]) -> String {
    let agents: Vec<_> = (row.prs.iter().zip(worktrees))
        .map(|(pr, worktree)| {
            serde_json::json!({
                "name": walk_name(pr),
                "repo": pr.local,
                "branch": pr.branch,
                "worktree": worktree,
                "pr": pr.number,
            })
        })
        .collect();
    serde_json::json!({"pr": row.id(), "agents": agents}).to_string()
}

/// Removes row `ix` (untracks it; nothing on GitHub changes).
pub fn remove(rows: &mut Vec<Tracked>, ix: usize) -> Option<Tracked> {
    (ix < rows.len()).then(|| rows.remove(ix))
}

/// The row holding `branch` of the repo in folder `local`, if tracked.
pub fn find(rows: &[Tracked], local: &Path, branch: &str) -> Option<usize> {
    rows.iter().position(|row| row.has(local, branch))
}

/// `prs` ordered bottom first: a PR after the one it's stacked on; others in the order given.
fn bottom_first(mut prs: Vec<TrackedPr>) -> Vec<TrackedPr> {
    let mut ordered = Vec::new();
    while !prs.is_empty() {
        // The first not stacked on any left (a cycle of bases: just the first).
        let ix = (prs.iter())
            .position(|pr| !prs.iter().any(|other| pr.on(other)))
            .unwrap_or(0);
        ordered.push(prs.remove(ix));
    }
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::github::StackedPr;

    fn pr(number: u64, branch: &str, base: &str) -> TrackedPr {
        TrackedPr {
            repo: "me/plex".into(),
            local: PathBuf::from("/repo"),
            number,
            url: format!("https://github.com/me/plex/pull/{number}"),
            branch: branch.into(),
            base: base.into(),
        }
    }

    fn numbers(rows: &[Tracked]) -> Vec<Vec<u64>> {
        (rows.iter())
            .map(|row| row.prs.iter().map(|pr| pr.number).collect())
            .collect()
    }

    #[test]
    fn a_pr_on_its_own_is_a_row_once() {
        let mut rows = Vec::new();
        assert!(add(&mut rows, vec![pr(1, "a", "main")]));
        assert!(add(&mut rows, vec![pr(5, "x", "main")]));
        assert!(!add(&mut rows, vec![pr(1, "a", "main")]));
        assert_eq!(numbers(&rows), [vec![1], vec![5]]);
        // Updated with what's added.
        assert!(add(&mut rows, vec![pr(1, "a", "dev")]));
        assert_eq!(rows[0].prs[0].base, "dev");
    }

    #[test]
    fn prs_stacked_on_each_other_group_into_one_row_bottom_first() {
        let mut rows = Vec::new();
        add(&mut rows, vec![pr(5, "x", "main")]);
        // Added top first, one at a time: c on b on a.
        add(&mut rows, vec![pr(3, "c", "b")]);
        add(&mut rows, vec![pr(1, "a", "main")]);
        assert_eq!(numbers(&rows), [vec![5], vec![3], vec![1]]);
        // b joins both: one stack, where the first of them was.
        add(&mut rows, vec![pr(2, "b", "a")]);
        assert_eq!(numbers(&rows), [vec![5], vec![1, 2, 3]]);
        assert!(rows[1].is_stack() && !rows[0].is_stack());
        assert_eq!(rows[1].top().map(|pr| pr.number), Some(3));
        assert_eq!(find(&rows, Path::new("/repo"), "b"), Some(1));
        assert_eq!(find(&rows, Path::new("/other"), "b"), None);
    }

    #[test]
    fn same_branch_names_of_other_repos_stay_apart() {
        let mut rows = Vec::new();
        add(&mut rows, vec![pr(1, "a", "main")]);
        let mut other = pr(2, "b", "a");
        other.local = PathBuf::from("/other");
        add(&mut rows, vec![other]);
        assert_eq!(numbers(&rows), [vec![1], vec![2]]);
    }

    #[test]
    fn a_stack_found_on_github_groups_the_rows_of_its_prs() {
        let found = |number: u64, branch: &str, base: &str, state: &str| StackedPr {
            branch: branch.into(),
            pr: PullRequest {
                number,
                url: format!("https://github.com/me/plex/pull/{number}"),
                title: String::new(),
                body: String::new(),
                state: state.into(),
                is_draft: false,
                base_ref_name: base.into(),
            },
        };
        // Stacked on GitHub, though b's base no longer says so (a merged, b retargeted).
        let stack = BranchStack {
            linked: Some(true),
            prs: vec![
                found(1, "a", "main", "MERGED"),
                found(2, "b", "main", "OPEN"),
                found(3, "c", "b", "OPEN"),
            ],
        };
        let mut rows = vec![Tracked {
            prs: vec![pr(9, "z", "main")],
            ..Tracked::default()
        }];
        // None of it tracked: nothing.
        assert!(!group_stack(&mut rows, Path::new("/repo"), &stack));
        add(&mut rows, vec![pr(2, "b", "main")]);
        assert!(group_stack(&mut rows, Path::new("/repo"), &stack));
        // The merged one wasn't tracked: left out.
        assert_eq!(numbers(&rows), [vec![9], vec![2, 3]]);
        assert_eq!(rows[1].prs[0].repo, "me/plex");
        assert!(!group_stack(&mut rows, Path::new("/repo"), &stack));
    }

    #[test]
    fn a_rows_agent_stays_when_prs_join_it() {
        let mut rows = Vec::new();
        add(&mut rows, vec![pr(1, "a", "main")]);
        rows[0].agent = Some(PathBuf::from("/wt/a"));
        add(&mut rows, vec![pr(2, "b", "a")]);
        assert_eq!(numbers(&rows), [vec![1, 2]]);
        assert_eq!(rows[0].agent, Some(PathBuf::from("/wt/a")));
    }

    #[test]
    fn ask_brief_of_a_pr_says_which_and_how_to_push() {
        let row = Tracked {
            prs: vec![pr(7, "feat", "main")],
            ..Tracked::default()
        };
        let text = ask_brief(&row, &[PathBuf::from("/wt/feat")], &[], " Fix CI \n");
        for part in [
            "# Work on PR #7 of me/plex",
            "pull request #7 (https://github.com/me/plex/pull/7), branch `feat`",
            "(`git push`, never forced)",
            crate::task::COMMIT_STYLE,
        ] {
            assert!(text.contains(part), "{part}\n\n{text}");
        }
        assert!(text.ends_with("## What to do\n\nFix CI\n"), "{text}");
        assert!(!text.contains("stack"), "{text}");
    }

    #[test]
    fn ask_brief_of_a_stack_lists_it_bottom_first_with_the_rules() {
        let row = Tracked {
            prs: vec![pr(1, "a", "main"), pr(2, "b", "a"), pr(3, "c", "b")],
            ..Tracked::default()
        };
        let worktrees = ["/wt/a", "/wt/b", "/wt/c"].map(PathBuf::from);
        let text = ask_brief(&row, &worktrees, &["b".to_string()], "Rename X");
        for part in [
            "# Work on a stack of 3 PRs of me/plex",
            "1. #1 (bottom) (https://github.com/me/plex/pull/1): branch `a`, worktree /wt/a",
            "2. #2 (https://github.com/me/plex/pull/2): branch `b`, worktree /wt/b",
            "3. #3 (top: has the whole stack) (https://github.com/me/plex/pull/3): branch `c`, \
            worktree /wt/c",
            "A change goes to the LOWEST PR it belongs in",
            crate::task::STACK_ONCE,
            crate::task::STACK_MERGES_ONLY,
            "`git merge <the branch below>`",
            "never forced",
            // b couldn't be fast-forwarded: merged first.
            "First: Your branch `b` and `origin/b` both have commits",
            crate::task::COMMIT_STYLE,
            "## What to do\n\nRename X",
        ] {
            assert!(text.contains(part), "{part}\n\n{text}");
        }
    }

    #[test]
    fn removing_a_row_untracks_it() {
        let mut rows = Vec::new();
        add(&mut rows, vec![pr(1, "a", "main"), pr(2, "b", "a")]);
        add(&mut rows, vec![pr(5, "x", "main")]);
        assert_eq!(remove(&mut rows, 0).map(|row| row.prs.len()), Some(2));
        assert_eq!(remove(&mut rows, 3), None);
        assert_eq!(numbers(&rows), [vec![5]]);
    }

    #[test]
    fn a_rows_folder_and_status_name_its_prs_as_agents() {
        let mut feat = pr(3, "feat/x", "b");
        feat.local = PathBuf::from("/code/my repo");
        let row = Tracked {
            prs: vec![pr(1, "a", "main"), pr(2, "b", "a"), feat],
            ..Tracked::default()
        };
        assert_eq!(row.folder_name(), "repo-pr-1");
        assert_eq!(
            (row.base_of(0), row.base_of(1), row.base_of(2)),
            ("main", "a", "b")
        );
        let worktrees = ["/wt/a", "/wt/b", "/wt/x"].map(PathBuf::from);
        let status: serde_json::Value =
            serde_json::from_str(&status_json(&row, &worktrees)).unwrap();
        assert_eq!(status["pr"], "/repo#1");
        let agents = status["agents"].as_array().unwrap();
        let field = |key: &str| -> Vec<String> {
            (agents.iter())
                .map(|agent| agent[key].as_str().unwrap_or_default().to_string())
                .collect()
        };
        // A branch that isn't a valid agent name goes by its number.
        assert_eq!(field("name"), ["a", "b", "#3"]);
        assert_eq!(field("worktree"), ["/wt/a", "/wt/b", "/wt/x"]);
        assert_eq!(field("repo"), ["/repo", "/repo", "/code/my repo"]);
        assert_eq!(field("branch"), ["a", "b", "feat/x"]);
    }

    #[test]
    fn a_walkthrough_stays_when_prs_join_its_row() {
        let mut rows = Vec::new();
        add(&mut rows, vec![pr(2, "b", "a")]);
        rows[0].walkthrough = Some(Walkthrough::default());
        rows[0].walkthrough_page = 2;
        add(&mut rows, vec![pr(1, "a", "main")]);
        assert_eq!(numbers(&rows), [vec![1, 2]]);
        assert_eq!(rows[0].walkthrough, Some(Walkthrough::default()));
        assert_eq!(rows[0].walkthrough_page, 2);
    }

    #[test]
    fn repo_from_a_pr_page() {
        assert_eq!(
            repo_of_url("https://github.com/me/plex/pull/7").as_deref(),
            Some("me/plex")
        );
        assert_eq!(repo_of_url("not a url"), None);
    }
}
