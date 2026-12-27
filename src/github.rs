//! GitHub pull requests through the GitHub CLI (`gh`, docs/GITHUB.md): checking what's set up,
//! finding a branch's PR, searching open PRs (New task from a PR), creating and editing one, and writing its description with Claude
//! Code (`claude -p`). `gh` owns the login. No gpui.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::Deserialize;

/// The GitHub CLI's program name; found on PATH or where Homebrew puts it (`program`).
pub const GH: &str = "gh";

/// Shown to install the GitHub CLI.
pub const INSTALL_COMMAND: &str = "brew install gh";
pub const INSTALL_URL: &str = "https://cli.github.com";
/// Args after `gh` that log in, run in a terminal (it asks questions).
pub const LOGIN_ARGS: &str = "auth login";
/// Args after `gh` installing GitHub's stacked PRs extension (`gh stack`, needs gh 2.90.0+).
pub const STACK_INSTALL_ARGS: &str = "extension install github/gh-stack";

// Where Homebrew installs: an app opened from the Finder gets a PATH without these.
const FALLBACK_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];
// Where Claude Code's own installer puts `claude`, under the home folder.
const HOME_FALLBACK_DIRS: [&str; 2] = [".local/bin", ".claude/local"];

// The most of a branch's diff put in the prompt; the stat above it still lists every file.
const MAX_DIFF_BYTES: usize = 100_000;
// A bigger "template" isn't one.
const MAX_TEMPLATE_BYTES: u64 = 64 * 1024;

/// What a PR from the branch checked out in a folder still needs, first missing piece first;
/// or `Ready` with what creating one uses.
#[derive(Clone, Debug, PartialEq)]
pub enum Setup {
    // `gh` doesn't run.
    NotInstalled,
    // `gh auth status` failed; what it said.
    NotLoggedIn(String),
    // No remote points at github.com.
    NoGithubRemote,
    // Not a git repo, or GitHub couldn't be asked about the repo; why.
    Failed(String),
    // HEAD isn't a branch.
    Detached,
    // HEAD is the repo's default branch (named), which a PR merges into.
    OnDefaultBranch(String),
    // gh's stack extension (`gh stack`) isn't installed; only stacked PRs need it.
    NoStackExtension,
    Ready(Ready),
}

/// A branch a PR can be made from.
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    // `owner/name` on GitHub.
    pub repo: String,
    // The git remote pointing at it, pushed to.
    pub remote: String,
    pub default_branch: String,
    pub branch: String,
    // The branch has an upstream, and how many commits it is ahead of it.
    pub upstream: bool,
    pub ahead: usize,
}

impl Ready {
    /// Whether creating a PR pushes first.
    pub fn needs_push(&self) -> bool {
        !self.upstream || self.ahead > 0
    }
}

/// A pull request as `gh` reports it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub number: u64,
    pub url: String,
    pub title: String,
    #[serde(default)]
    pub body: String,
    // OPEN, CLOSED or MERGED.
    pub state: String,
    #[serde(default)]
    pub is_draft: bool,
    pub base_ref_name: String,
}

// Fields `gh pr list` returns, as `PullRequest` reads them.
const PR_FIELDS: &str = "number,url,title,body,state,isDraft,baseRefName";

/// Program to run (`gh`, `claude`): as given when it's a path (tests), else found on PATH or
/// in Homebrew's or Claude Code's install folders; as given when not found, so running it
/// reports that.
pub fn program(gh: &Path) -> PathBuf {
    if gh.components().count() > 1 {
        return gh.to_path_buf();
    }
    if crate::IN_TESTS {
        return crate::paths::missing_program(gh);
    }
    let name = gh.to_string_lossy();
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let mut dirs: Vec<PathBuf> = FALLBACK_DIRS.iter().map(PathBuf::from).collect();
    if let Some(home) = crate::paths::home_dir() {
        dirs.extend(HOME_FALLBACK_DIRS.iter().map(|dir| home.join(dir)));
    }
    crate::paths::find_on_path(&name, &path_var)
        .or_else(|| {
            let dirs = std::env::join_paths(dirs).ok()?;
            crate::paths::find_on_path(&name, &dirs)
        })
        .unwrap_or_else(|| gh.to_path_buf())
}

/// What's missing for a PR from the branch checked out in `dir`. Blocking (runs `gh` and git,
/// asks GitHub); run it in the background.
pub fn check(gh: &Path, dir: &Path) -> Setup {
    let gh = program(gh);
    if run_gh(&gh, dir, &["--version"], None).is_err() {
        return Setup::NotInstalled;
    }
    if let Err(err) = run_gh(&gh, dir, &["auth", "status"], None) {
        return Setup::NotLoggedIn(err);
    }
    let remotes = match git(dir, &["remote", "-v"]) {
        Ok(remotes) => remotes,
        Err(err) => return Setup::Failed(err),
    };
    let Some((remote, repo)) = github_remote(&remotes) else {
        return Setup::NoGithubRemote;
    };
    let view = run_gh(
        &gh,
        dir,
        &[
            "repo",
            "view",
            &repo,
            "--json",
            "nameWithOwner,defaultBranchRef",
        ],
        None,
    );
    let default_branch = match view.and_then(|json| parse_default_branch(&json)) {
        Ok(branch) => branch,
        Err(err) => return Setup::Failed(format!("Couldn't read {repo} on GitHub: {err}")),
    };
    let Ok(branch) = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"]) else {
        return Setup::Detached;
    };
    let branch = branch.trim().to_string();
    if branch == default_branch {
        return Setup::OnDefaultBranch(branch);
    }
    let upstream = git(dir, &["rev-parse", "--abbrev-ref", "@{upstream}"]).is_ok();
    let ahead = if upstream {
        git(dir, &["rev-list", "--count", "@{upstream}..HEAD"])
            .ok()
            .and_then(|count| count.trim().parse().ok())
            .unwrap_or(0)
    } else {
        0
    };
    Setup::Ready(Ready {
        repo,
        remote,
        default_branch,
        branch,
        upstream,
        ahead,
    })
}

/// The newest PR from `ready`'s branch, of any state (open, merged or closed), if any. Blocking.
pub fn pr_for_branch(gh: &Path, dir: &Path, ready: &Ready) -> Result<Option<PullRequest>, String> {
    let json = run_gh(
        &program(gh),
        dir,
        &pr_list_args(&ready.repo, &ready.branch),
        None,
    )?;
    parse_pr_list(&json)
}

/// The newest PR from the branch checked out in `dir`, without `check`'s setup steps (one local
/// git call, then `gh pr list`): `Ok(None)` when the branch has none, `Err` when it can't be
/// told (gh missing or logged out, no GitHub remote, detached HEAD, gh failing). Blocking.
pub fn branch_pr(gh: &Path, dir: &Path) -> Result<Option<PullRequest>, String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map_err(|_| "HEAD isn't a branch".to_string())?;
    named_branch_pr(gh, dir, branch.trim())
}

/// `branch_pr` for `branch` of the repo in `dir`, checked out or not (a stacked PR's part).
pub fn named_branch_pr(gh: &Path, dir: &Path, branch: &str) -> Result<Option<PullRequest>, String> {
    let (_, repo) = remote_in(dir)?;
    let json = run_gh(&program(gh), dir, &pr_list_args(&repo, branch), None)?;
    parse_pr_list(&json)
}

/// Args after `gh` listing the newest PR of any state from `branch` in `repo` (`owner/name`).
pub fn pr_list_args(repo: &str, branch: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={repo}"),
        format!("--head={branch}"),
        "--state=all".into(),
        "--limit=1".into(),
        format!("--json={PR_FIELDS}"),
    ]
}

/// An open PR found by `search_prs`, in GitHub repo `repo` (`owner/name`) checked out in local
/// folder `local`.
#[derive(Clone, Debug, PartialEq)]
pub struct PrHit {
    pub repo: String,
    pub local: PathBuf,
    pub number: u64,
    pub url: String,
    pub title: String,
    pub body: String,
    pub is_draft: bool,
    pub base_ref_name: String,
    pub head_ref_name: String,
    // From a fork: its branch isn't in `repo`.
    pub is_cross_repository: bool,
    // The author's login.
    pub author: String,
}

// Fields `gh pr list` returns for a search, as `parse_pr_search` reads them.
const SEARCH_FIELDS: &str =
    "number,url,title,body,state,isDraft,baseRefName,headRefName,isCrossRepository,author";

/// The workspace folders `roots` that are on GitHub, with their `owner/name`, once `gh` is
/// installed and logged in; else what's missing (`NotInstalled`, `NotLoggedIn`, or
/// `NoGithubRemote` when none is). Blocking (runs `gh` and git).
pub fn search_setup(gh: &Path, roots: &[PathBuf]) -> Result<Vec<(PathBuf, String)>, Setup> {
    let gh = program(gh);
    let dir = roots.first().map_or(Path::new("/"), PathBuf::as_path);
    if run_gh(&gh, dir, &["--version"], None).is_err() {
        return Err(Setup::NotInstalled);
    }
    if let Err(err) = run_gh(&gh, dir, &["auth", "status"], None) {
        return Err(Setup::NotLoggedIn(err));
    }
    let repos: Vec<(PathBuf, String)> = roots
        .iter()
        .filter_map(|root| {
            let remotes = git(root, &["remote", "-v"]).ok()?;
            Some((root.clone(), github_remote(&remotes)?.1))
        })
        .collect();
    if repos.is_empty() {
        return Err(Setup::NoGithubRemote);
    }
    Ok(repos)
}

/// Open PRs of GitHub repo `repo`, checked out in `local`, matching `query` (GitHub's search
/// syntax: words, `#123` or a number match too). Blocking.
pub fn search_prs(gh: &Path, local: &Path, repo: &str, query: &str) -> Result<Vec<PrHit>, String> {
    let json = run_gh(&program(gh), local, &pr_search_args(repo, query), None)?;
    parse_pr_search(&json, repo, local)
}

/// Args after `gh` listing up to 20 open PRs of `repo` (`owner/name`) matching `query`.
pub fn pr_search_args(repo: &str, query: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={repo}"),
        "--state=open".into(),
        format!("--search={query}"),
        "--limit=20".into(),
        format!("--json={SEARCH_FIELDS}"),
    ]
}

/// All open PRs of GitHub repo `repo` (up to 200), checked out in `local`, for the picker to
/// find stacks among (`hit_stack`). Blocking.
pub fn open_pr_hits(gh: &Path, local: &Path, repo: &str) -> Result<Vec<PrHit>, String> {
    let json = run_gh(&program(gh), local, &open_hits_args(repo), None)?;
    parse_pr_search(&json, repo, local)
}

/// Args after `gh` listing up to 200 open PRs of `repo` (`owner/name`) with `SEARCH_FIELDS`.
pub fn open_hits_args(repo: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={repo}"),
        "--state=open".into(),
        "--limit=200".into(),
        format!("--json={SEARCH_FIELDS}"),
    ]
}

pub fn parse_pr_search(json: &str, repo: &str, local: &Path) -> Result<Vec<PrHit>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw {
        number: u64,
        url: String,
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default)]
        is_draft: bool,
        #[serde(default)]
        base_ref_name: String,
        head_ref_name: String,
        #[serde(default)]
        is_cross_repository: bool,
        author: Option<Author>,
    }
    #[derive(Deserialize)]
    struct Author {
        #[serde(default)]
        login: String,
    }
    let raw: Vec<Raw> = serde_json::from_str(json).map_err(|err| err.to_string())?;
    Ok(raw
        .into_iter()
        .map(|pr| PrHit {
            repo: repo.to_string(),
            local: local.to_path_buf(),
            number: pr.number,
            url: pr.url,
            title: pr.title,
            body: pr.body,
            is_draft: pr.is_draft,
            base_ref_name: pr.base_ref_name,
            head_ref_name: pr.head_ref_name,
            is_cross_repository: pr.is_cross_repository,
            author: pr.author.map(|author| author.login).unwrap_or_default(),
        })
        .collect())
}

/// What a PR is made with.
#[derive(Clone, Debug, PartialEq)]
pub struct NewPr {
    pub base: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

/// Pushes `ready`'s branch if it needs it, then creates the PR; returns its URL. Blocking.
pub fn create_pr(gh: &Path, dir: &Path, ready: &Ready, pr: &NewPr) -> Result<String, String> {
    if ready.needs_push() {
        push(dir, &ready.remote, &ready.branch)?;
    }
    let out = run_gh(&program(gh), dir, &create_args(ready, pr), Some(&pr.body))?;
    // gh prints the new PR's URL last.
    out.lines()
        .rev()
        .map(str::trim)
        .find(|line| line.starts_with("https://"))
        .map(str::to_string)
        .ok_or_else(|| format!("gh didn't print the new PR's URL: {}", out.trim()))
}

/// Args after `gh` creating a PR; the body goes to its stdin. `--flag=value`, so a value
/// starting with `-` can't be read as a flag.
pub fn create_args(ready: &Ready, pr: &NewPr) -> Vec<String> {
    let mut args = vec![
        "pr".into(),
        "create".into(),
        format!("--repo={}", ready.repo),
        format!("--head={}", ready.branch),
        format!("--base={}", pr.base),
        format!("--title={}", pr.title),
        "--body-file=-".into(),
    ];
    if pr.draft {
        args.push("--draft".into());
    }
    args
}

/// Sets PR `number`'s title and body. Blocking.
pub fn edit_pr(
    gh: &Path,
    dir: &Path,
    repo: &str,
    number: u64,
    title: &str,
    body: &str,
) -> Result<(), String> {
    run_gh(
        &program(gh),
        dir,
        &edit_args(repo, number, title),
        Some(body),
    )
    .map(|_| ())
}

/// Makes PR `number` merge into `base` (a restacked part, once the part below merged). Blocking.
pub fn set_base(gh: &Path, dir: &Path, repo: &str, number: u64, base: &str) -> Result<(), String> {
    let args = [
        "pr".to_string(),
        "edit".to_string(),
        number.to_string(),
        format!("--repo={repo}"),
        format!("--base={base}"),
    ];
    run_gh(&program(gh), dir, &args, None).map(|_| ())
}

/// Squash-merges PR `number` of `repo` (`owner/name`), once GitHub says it can be: refused in
/// plain words when it can't (`merge_refusal`). Blocking.
pub fn merge_pr(gh: &Path, dir: &Path, repo: &str, number: u64) -> Result<(), String> {
    let gh = program(gh);
    let view = run_gh(&gh, dir, &mergeable_args(repo, number), None)?;
    if let Some(refusal) = merge_refusal(number, &view) {
        return Err(refusal);
    }
    run_gh(&gh, dir, &merge_args(repo, number), None).map(|_| ())
}

/// Closes PR `number` of `repo` without merging it, or (`reopen`) opens it again. Blocking.
pub fn set_pr_open(
    gh: &Path,
    dir: &Path,
    repo: &str,
    number: u64,
    reopen: bool,
) -> Result<(), String> {
    let verb = if reopen { "reopen" } else { "close" };
    let args = ["pr", verb, &number.to_string(), &format!("--repo={repo}")];
    run_gh(&program(gh), dir, &args, None).map(|_| ())
}

/// Args after `gh` squash-merging PR `number` of `repo`. Its branch stays: the task's finish
/// removes it with its worktree.
pub fn merge_args(repo: &str, number: u64) -> Vec<String> {
    vec![
        "pr".into(),
        "merge".into(),
        number.to_string(),
        format!("--repo={repo}"),
        "--squash".into(),
    ]
}

/// Args after `gh` reading whether PR `number` of `repo` can be merged.
pub fn mergeable_args(repo: &str, number: u64) -> Vec<String> {
    vec![
        "pr".into(),
        "view".into(),
        number.to_string(),
        format!("--repo={repo}"),
        "--json=state,isDraft,mergeable,mergeStateStatus".into(),
    ]
}

/// Why PR `number` can't be merged now, from `gh pr view --json` (`mergeable_args`); `None`
/// when it can. GitHub's own merge refuses the rest (e.g. a check it requires failing).
pub fn merge_refusal(number: u64, json: &str) -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct View {
        state: String,
        #[serde(default)]
        is_draft: bool,
        #[serde(default)]
        mergeable: String,
        #[serde(default)]
        merge_state_status: String,
    }
    let Ok(view) = serde_json::from_str::<View>(json) else {
        return Some(format!("Couldn't tell whether #{number} can be merged."));
    };
    let why = match (view.state.as_str(), view.mergeable.as_str()) {
        ("MERGED", _) => "it's merged already",
        ("CLOSED", _) => "it's closed: reopen it first",
        _ if view.is_draft => "it's a draft: mark it ready for review first",
        (_, "CONFLICTING") => "it conflicts with its base: merge or rebase its branch first",
        (_, "UNKNOWN") => "GitHub is still working out whether it can be: try again in a moment",
        _ => match view.merge_state_status.as_str() {
            "BLOCKED" => "GitHub blocks it: a required review or check isn't done",
            "BEHIND" => "its branch is behind its base: update it first",
            "DIRTY" => "it conflicts with its base: merge or rebase its branch first",
            _ => return None,
        },
    };
    Some(format!("Can't merge #{number}: {why}."))
}

/// Whether gh's stack extension is installed: `gh extension list` names it. Blocking.
pub fn has_stack_extension(gh: &Path, dir: &Path) -> bool {
    let list = run_gh(&program(gh), dir, &["extension", "list"], None);
    list.is_ok_and(|list| lists_stack_extension(&list))
}

/// Whether `gh extension list` output (`gh stack<TAB>github/gh-stack<TAB>v0.1.0` per line)
/// lists GitHub's stack extension.
pub fn lists_stack_extension(list: &str) -> bool {
    list.lines().any(|line| {
        line.split('\t')
            .any(|field| field.trim().eq_ignore_ascii_case("github/gh-stack"))
    })
}

/// Links the open PRs at `urls` (bottom first) into a stack on GitHub with `gh stack link`;
/// running it again on a linked stack changes nothing. Blocking.
pub fn link_stack(gh: &Path, dir: &Path, urls: &[String]) -> Result<(), String> {
    let output = Command::new(program(gh))
        .args(stack_link_args(urls))
        .current_dir(dir)
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("failed to run gh: {err}"))?;
    let err = String::from_utf8_lossy(&output.stderr);
    let out = String::from_utf8_lossy(&output.stdout);
    let said = if err.trim().is_empty() { out } else { err };
    stack_link_result(output.status.code(), said.trim())
}

/// Args after `gh` linking PRs into a stack: their URLs (unambiguous, and naming the repo,
/// where a bare number could be a stack's), bottom first.
pub fn stack_link_args(urls: &[String]) -> Vec<String> {
    let mut args = vec!["stack".to_string(), "link".to_string()];
    args.extend(urls.iter().cloned());
    args
}

/// What `gh stack link` exiting with `code` (and saying `said`) means; its exit codes are in
/// GitHub's "Stacked PRs CLI commands" docs.
pub fn stack_link_result(code: Option<i32>, said: &str) -> Result<(), String> {
    let why = match code {
        Some(0) => return Ok(()),
        Some(9) => "stacked PRs aren't enabled for this repository on GitHub",
        Some(4) => "GitHub's API failed",
        Some(5) => {
            "gh stack didn't take the arguments (is the extension up to date? \
            gh extension upgrade stack)"
        }
        _ => "gh stack link failed",
    };
    Err(if said.is_empty() {
        format!("{why}.")
    } else {
        format!("{why}: {said}")
    })
}

/// A PR of a stack found on GitHub (`branch_stack`), with its head branch.
#[derive(Clone, Debug, PartialEq)]
pub struct StackedPr {
    pub branch: String,
    pub pr: PullRequest,
}

/// The stack a branch's open PR is in (`branch_stack`): its PRs, bottom first.
#[derive(Clone, Debug, PartialEq)]
pub struct BranchStack {
    // Linked as a stack on GitHub (its stacks API); `None` when GitHub couldn't be asked
    // (stacked PRs not enabled for the repo, offline): the PRs are then inferred from bases.
    pub linked: Option<bool>,
    pub prs: Vec<StackedPr>,
}

impl BranchStack {
    /// Whether `branch`'s PR is in it.
    pub fn has(&self, branch: &str) -> bool {
        self.prs.iter().any(|pr| pr.branch == branch)
    }
}

// Fields `gh pr list` returns for the open PRs a stack is inferred from.
const OPEN_FIELDS: &str =
    "number,url,title,state,isDraft,baseRefName,headRefName,isCrossRepository";

/// The stack the open PR from the branch checked out in `dir` is in (`branch_stack`).
/// Blocking.
pub fn checked_out_stack(gh: &Path, dir: &Path) -> Result<Option<BranchStack>, String> {
    let branch = git(dir, &["symbolic-ref", "--short", "-q", "HEAD"])
        .map_err(|_| "HEAD isn't a branch".to_string())?;
    branch_stack(gh, dir, branch.trim())
}

/// The stack the open PR from `branch` of the repo in `dir` is in, bottom first: as linked on
/// GitHub (its stacks API, which `gh stack` uses too), else inferred from the open PRs' bases
/// (a PR merging into another's head branch is stacked on it). `None` when the branch has no
/// open PR or it isn't stacked. Blocking (two or more `gh` calls).
pub fn branch_stack(gh: &Path, dir: &Path, branch: &str) -> Result<Option<BranchStack>, String> {
    let remotes = git(dir, &["remote", "-v"])?;
    let (_, repo) = github_remote(&remotes).ok_or("no GitHub remote")?;
    let gh = program(gh);
    let open = parse_open_prs(&run_gh(&gh, dir, &open_prs_args(&repo), None)?)?;
    let Some(own) = own_pr(&open, branch) else {
        return Ok(None);
    };
    let stacks = run_gh(&gh, dir, &stacks_args(&repo, own.pr.number), None);
    let linked = match stacks.and_then(|json| parse_stack(&json)) {
        Ok(Some(numbers)) => {
            let prs = (numbers.into_iter())
                .map(
                    |(number, head)| match open.iter().find(|pr| pr.pr.number == number) {
                        Some(pr) => Ok(pr.clone()),
                        // Merged or closed: not among the open ones.
                        None => {
                            let json = run_gh(&gh, dir, &pr_view_args(&repo, number), None)?;
                            let pr = serde_json::from_str(&json).map_err(|err| err.to_string())?;
                            Ok(StackedPr { branch: head, pr })
                        }
                    },
                )
                .collect::<Result<Vec<_>, String>>()?;
            return Ok(Some(BranchStack {
                linked: Some(true),
                prs,
            }));
        }
        Ok(None) => Some(false),
        Err(_) => None,
    };
    Ok(inferred_stack(&open, branch).map(|prs| BranchStack { linked, prs }))
}

/// Args after `gh` listing `repo`'s open PRs (`owner/name`), newest first, for a stack.
pub fn open_prs_args(repo: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={repo}"),
        "--state=open".into(),
        "--limit=200".into(),
        format!("--json={OPEN_FIELDS}"),
    ]
}

/// Args after `gh` asking GitHub's stacks API for the stack PR `number` of `repo` is in.
pub fn stacks_args(repo: &str, number: u64) -> Vec<String> {
    vec![
        "api".into(),
        format!("repos/{repo}/stacks?pull_request={number}"),
    ]
}

/// Args after `gh` reading PR `number` of `repo`.
pub fn pr_view_args(repo: &str, number: u64) -> Vec<String> {
    vec![
        "pr".into(),
        "view".into(),
        number.to_string(),
        format!("--repo={repo}"),
        format!("--json={PR_FIELDS}"),
    ]
}

/// The PRs of `gh pr list --json OPEN_FIELDS`, without forks' (their branches aren't the
/// repo's, so nothing stacks on them).
pub fn parse_open_prs(json: &str) -> Result<Vec<StackedPr>, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Raw {
        #[serde(flatten)]
        pr: PullRequest,
        head_ref_name: String,
        #[serde(default)]
        is_cross_repository: bool,
    }
    let raw: Vec<Raw> = serde_json::from_str(json).map_err(|err| err.to_string())?;
    Ok((raw.into_iter())
        .filter(|raw| !raw.is_cross_repository)
        .map(|raw| StackedPr {
            branch: raw.head_ref_name,
            pr: raw.pr,
        })
        .collect())
}

/// The PRs (number, head branch), bottom first, of the first stack the stacks API's list
/// (`GET repos/{owner}/{repo}/stacks?pull_request=N`) returns; `None` for an empty list: the
/// PR isn't in a stack.
pub fn parse_stack(json: &str) -> Result<Option<Vec<(u64, String)>>, String> {
    #[derive(Deserialize)]
    struct Stack {
        pull_requests: Vec<Pr>,
    }
    #[derive(Deserialize)]
    struct Pr {
        number: u64,
        head: Head,
    }
    #[derive(Deserialize)]
    struct Head {
        #[serde(rename = "ref")]
        name: String,
    }
    let stacks: Vec<Stack> = serde_json::from_str(json).map_err(|err| err.to_string())?;
    Ok(stacks.into_iter().next().map(|stack| {
        (stack.pull_requests.into_iter())
            .map(|pr| (pr.number, pr.head.name))
            .collect()
    }))
}

/// `branch`'s newest open PR among `open`.
fn own_pr<'a>(open: &'a [StackedPr], branch: &str) -> Option<&'a StackedPr> {
    (open.iter())
        .filter(|pr| pr.branch == branch)
        .max_by_key(|pr| pr.pr.number)
}

/// The chain of open PRs `branch`'s is in, bottom first, from their bases: down through the
/// PRs whose head branch the one above merges into, up while exactly one PR merges into the
/// top one's (several make a tree, not a chain). `None` when it's on its own.
pub fn inferred_stack(open: &[StackedPr], branch: &str) -> Option<Vec<StackedPr>> {
    let mut chain = vec![own_pr(open, branch)?.clone()];
    while let Some(below) = own_pr(open, &chain[0].pr.base_ref_name) {
        // A cycle of bases.
        if chain.iter().any(|pr| pr.pr.number == below.pr.number) {
            break;
        }
        chain.insert(0, below.clone());
    }
    loop {
        let top = &chain[chain.len() - 1].branch;
        let above: Vec<&StackedPr> = (open.iter())
            .filter(|pr| pr.pr.base_ref_name == *top)
            .collect();
        let [above] = above[..] else {
            break;
        };
        if chain.iter().any(|pr| pr.pr.number == above.pr.number) {
            break;
        }
        chain.push(above.clone());
    }
    (chain.len() > 1).then_some(chain)
}

/// The stack `hit` is in among `open` (open PRs, `hit` may be one of them), bottom first, as
/// `inferred_stack` finds it from bases in `hit`'s repo; forks' PRs aren't in one. `None`
/// when it's on its own.
pub fn hit_stack(open: &[PrHit], hit: &PrHit) -> Option<Vec<PrHit>> {
    if hit.is_cross_repository {
        return None;
    }
    let mut same: Vec<&PrHit> = (open.iter())
        .filter(|pr| pr.repo == hit.repo && !pr.is_cross_repository)
        .collect();
    if !same.iter().any(|pr| pr.number == hit.number) {
        same.push(hit);
    }
    let stacked: Vec<StackedPr> = (same.iter())
        .map(|pr| StackedPr {
            branch: pr.head_ref_name.clone(),
            pr: PullRequest {
                number: pr.number,
                url: pr.url.clone(),
                title: pr.title.clone(),
                body: String::new(),
                state: "OPEN".into(),
                is_draft: pr.is_draft,
                base_ref_name: pr.base_ref_name.clone(),
            },
        })
        .collect();
    let chain = inferred_stack(&stacked, &hit.head_ref_name)?;
    // The hit's own PR (`inferred_stack` goes by branch: the newest PR from it).
    if !chain.iter().any(|pr| pr.pr.number == hit.number) {
        return None;
    }
    let prs = chain
        .iter()
        .map(|pr| same.iter().find(|hit| hit.number == pr.pr.number));
    prs.map(|pr| pr.map(|pr| (*pr).clone())).collect()
}

/// Args after `gh` setting a PR's title, and its body from stdin.
pub fn edit_args(repo: &str, number: u64, title: &str) -> Vec<String> {
    vec![
        "pr".into(),
        "edit".into(),
        number.to_string(),
        format!("--repo={repo}"),
        format!("--title={title}"),
        "--body-file=-".into(),
    ]
}

/// A title for a new PR from `ready`'s branch: the subject of its only commit since the default
/// branch, else the branch name. Blocking.
pub fn default_title(dir: &Path, ready: &Ready) -> String {
    let range = format!("{}/{}..HEAD", ready.remote, ready.default_branch);
    let subjects = git(dir, &["log", "--format=%s", &range]).unwrap_or_default();
    let subjects: Vec<&str> = subjects.lines().collect();
    match subjects[..] {
        [subject] => subject.to_string(),
        _ => ready.branch.clone(),
    }
}

/// The repo's pull request template in worktree `dir`, where GitHub looks for one (names in any
/// case, `.md` or `.txt`): `pull_request_template` in `.github/`, the root or `docs/`, else the
/// first file of a `pull_request_template/` folder there. `None` without one, or when it
/// resolves outside `dir` (a symlink). Blocking (reads files).
pub fn pr_template(dir: &Path) -> Option<String> {
    let root = dir.canonicalize().ok()?;
    let places = [root.join(".github"), root.clone(), root.join("docs")];
    let is_template = |path: &Path, name: &str| {
        let ext = path.extension().map(|ext| ext.to_ascii_lowercase());
        let stem = path.file_stem().map(|stem| stem.to_ascii_lowercase());
        stem.is_some_and(|stem| stem == name) && ext.is_some_and(|ext| ext == "md" || ext == "txt")
    };
    let files = places
        .iter()
        .filter_map(|place| {
            entries(place)
                .into_iter()
                .find(|path| path.is_file() && is_template(path, "pull_request_template"))
        })
        .collect::<Vec<_>>();
    let folders = places.iter().filter_map(|place| {
        let folder = entries(place).into_iter().find(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .is_some_and(|name| name.eq_ignore_ascii_case("pull_request_template"))
        })?;
        let ext_ok = |path: &PathBuf| {
            path.is_file()
                && path.extension().is_some_and(|ext| {
                    ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("txt")
                })
        };
        entries(&folder).into_iter().find(ext_ok)
    });
    files
        .into_iter()
        .chain(folders)
        .find_map(|path| read_inside(&root, &path))
}

/// `dir`'s entries, sorted by name; none if it can't be read.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read.flatten().map(|entry| entry.path()).collect();
    paths.sort();
    paths
}

/// `path`'s text, if it's a small file that resolves inside `root` (canonical).
fn read_inside(root: &Path, path: &Path) -> Option<String> {
    let path = path.canonicalize().ok()?;
    if !path.starts_with(root) || std::fs::metadata(&path).ok()?.len() > MAX_TEMPLATE_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

/// What a branch changes since it left `base`: its commits and its diff (stat, then the patch
/// cut at `MAX_DIFF_BYTES`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct BranchChanges {
    pub commits: String,
    pub diff: String,
}

/// The commits and diff of `head` (`HEAD`, or a stacked PR's part) in `dir` since its
/// merge-base with `base` on `remote` (else the local `base`), as the PR shows them. Blocking
/// (runs git).
pub fn branch_changes(
    dir: &Path,
    remote: &str,
    base: &str,
    head: &str,
) -> Result<BranchChanges, String> {
    let merge_base = git(dir, &["merge-base", &format!("{remote}/{base}"), head])
        .or_else(|_| git(dir, &["merge-base", base, head]))
        .map_err(|err| format!("Couldn't find where the branch left {base}: {err}"))?;
    let range = format!("{}..{head}", merge_base.trim());
    let commits = git(dir, &["log", "--no-color", "--format=- %s%n%b", &range])?;
    // No external diff tools or textconv filters: repo config is untrusted.
    let diff_args = ["diff", "--no-color", "--no-ext-diff", "--no-textconv"];
    let stat = git(dir, &[&diff_args[..], &["--stat", &range]].concat())?;
    let patch = git(dir, &[&diff_args[..], &[range.as_str()]].concat())?;
    Ok(BranchChanges {
        commits: commits.trim().to_string(),
        diff: format!("{}\n\n{}", stat.trim_end(), cut(&patch, MAX_DIFF_BYTES)),
    })
}

/// `text` cut to at most `max` bytes at a line end, saying how much was left out.
fn cut(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let end = text[..text.floor_char_boundary(max)]
        .rfind('\n')
        .map_or(0, |at| at + 1);
    format!(
        "{}[… diff cut here: {} more bytes not shown]\n",
        &text[..end],
        text.len() - end
    )
}

/// The prompt asking Claude Code for a short PR description: fill in `template` if the repo
/// has one, else a summary; from the PR's `title`, the branch's `changes` and the user's own
/// `instructions` (if any), which win over the default guidance.
pub fn describe_prompt(
    title: &str,
    template: Option<&str>,
    changes: &BranchChanges,
    instructions: &str,
) -> String {
    let mut prompt = String::from(
        "Write the description of a GitHub pull request, in GitHub-flavored Markdown.\n\n",
    );
    prompt.push_str(&format!("The pull request's title: {}\n\n", title.trim()));
    match template {
        Some(template) => prompt.push_str(&format!(
            "The repo's pull request template is below. Fill it in briefly for these changes: \
            keep its headings and structure, replace its placeholders and instructions \
            (including HTML comments) with the content, and tick only the checklist items the \
            changes satisfy. Keep each section short and don't pad; a section that doesn't \
            apply can say so in a few words.\n\n<template>\n{}\n</template>\n\n",
            template.trim()
        )),
        None => prompt.push_str(
            "The repo has no pull request template. Write what the changes do and why, then \
            anything a reviewer should know (risks, follow-ups), if there is something. Short \
            paragraphs or a bulleted list; no heading with the title.\n\n",
        ),
    }
    // Shared by both: real descriptions came out too long.
    prompt.push_str(
        "Keep it short: focus only on the main changes, skip trivial ones (formatting, renames, \
        small refactors) and don't restate the diff file by file. When the changes touch an API \
        (endpoints, request/response shapes, public interfaces), show concrete examples \
        (request/response JSON, calls) in fenced code blocks instead of describing them in \
        prose: examples are easier to understand than long text.\n\n",
    );
    prompt.push_str(&format!(
        "The branch's commits:\n<commits>\n{}\n</commits>\n\n",
        changes.commits
    ));
    prompt.push_str(&format!(
        "Its changes (git diff since the base branch):\n<diff>\n{}\n</diff>\n\n",
        changes.diff
    ));
    if !instructions.trim().is_empty() {
        prompt.push_str(&format!(
            "The user's own instructions for this description are below. Follow them; where \
            they conflict with the guidance above, they take precedence.\n\
            <instructions>\n{}\n</instructions>\n\n",
            instructions.trim()
        ));
    }
    prompt.push_str(
        "Reply with only the description's Markdown: no preamble, no notes about it, no code \
        fence around it.",
    );
    prompt
}

/// Args after `claude` printing one answer to the prompt on stdin, with no tools or MCP
/// servers: everything it needs is in the prompt, and it must not reach anything else.
pub const DESCRIBE_ARGS: [&str; 7] = [
    "-p",
    "--strict-mcp-config",
    "--no-session-persistence",
    "--output-format",
    "text",
    "--tools",
    "",
];

/// Runs Claude Code (`claude`) non-interactively in `dir` with `prompt`; the description it
/// printed. Blocking (waits for the model).
pub fn generate_description(claude: &Path, dir: &Path, prompt: &str) -> Result<String, String> {
    ask_claude(claude, dir, prompt)
}

/// Runs Claude Code (`claude`) non-interactively in `dir` with `prompt` and no tools; what it
/// printed. Blocking (waits for the model).
pub fn ask_claude(claude: &Path, dir: &Path, prompt: &str) -> Result<String, String> {
    let claude = program(claude);
    let mut command = Command::new(&claude);
    command.args(DESCRIBE_ARGS).current_dir(dir);
    let out = run(command, "Claude Code (claude)", Some(prompt))?;
    let answer = out.trim();
    if answer.is_empty() {
        return Err("Claude Code printed nothing.".to_string());
    }
    Ok(answer.to_string())
}

/// `github_remote` of the repo in `dir`. Blocking (git).
pub fn remote_in(dir: &Path) -> Result<(String, String), String> {
    let remotes = git(dir, &["remote", "-v"])?;
    github_remote(&remotes).ok_or_else(|| "no GitHub remote".to_string())
}

/// The remote to use and its `owner/name` from `git remote -v`: `origin` if it's on GitHub,
/// else the first that is.
pub fn github_remote(remotes: &str) -> Option<(String, String)> {
    let found: Vec<(String, String)> = remotes
        .lines()
        .filter(|line| line.ends_with("(fetch)"))
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let name = parts.next()?;
            let repo = github_repo(parts.next()?)?;
            Some((name.to_string(), repo))
        })
        .collect();
    let origin = found.iter().find(|(name, _)| name == "origin");
    origin.or(found.first()).cloned()
}

/// `owner/name` of a github.com remote URL (ssh, scp-like or https), else `None`.
pub fn github_repo(url: &str) -> Option<String> {
    let path = if let Some(rest) = url.split_once("://").map(|(_, rest)| rest) {
        // `[user@]host[:port]/owner/name`
        let (host, path) = rest.split_once('/')?;
        let host = host.rsplit('@').next()?;
        let host = host.split(':').next()?;
        (host == "github.com").then_some(path)?
    } else {
        // scp-like: `[user@]github.com:owner/name`
        let (host, path) = url.split_once(':')?;
        (host.rsplit('@').next()? == "github.com").then_some(path)?
    };
    let path = path.trim_end_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let valid = |part: &str| {
        !part.is_empty()
            && !part.starts_with('-')
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (valid(owner) && valid(name)).then(|| format!("{owner}/{name}"))
}

/// The default branch from `gh repo view --json nameWithOwner,defaultBranchRef`.
pub fn parse_default_branch(json: &str) -> Result<String, String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct View {
        default_branch_ref: Option<BranchRef>,
    }
    #[derive(Deserialize)]
    struct BranchRef {
        name: String,
    }
    let view: View = serde_json::from_str(json).map_err(|err| err.to_string())?;
    match view.default_branch_ref {
        Some(branch) if !branch.name.is_empty() => Ok(branch.name),
        // An empty repo has none yet.
        _ => Err("the repo has no default branch yet".to_string()),
    }
}

/// The first PR of `gh pr list --json ...`, if any.
pub fn parse_pr_list(json: &str) -> Result<Option<PullRequest>, String> {
    let prs: Vec<PullRequest> = serde_json::from_str(json).map_err(|err| err.to_string())?;
    Ok(prs.into_iter().next())
}

/// Pushes `branch` to `remote`, setting it as the upstream.
fn push(dir: &Path, remote: &str, branch: &str) -> Result<(), String> {
    // `--` and refspec form, so neither can be read as an option; no prompt, or a remote
    // asking for a password would hang it (there's no terminal to answer in).
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["push", "--set-upstream", "--", remote, &refspec])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .map_err(|err| format!("failed to run git: {err}"))?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Pushing {branch} failed: {}", err.trim()));
    }
    Ok(())
}

/// Runs `gh` with `args` in `dir`, `stdin` written to it; its stdout, else what it said.
fn run_gh<S: AsRef<std::ffi::OsStr>>(
    gh: &Path,
    dir: &Path,
    args: &[S],
    stdin: Option<&str>,
) -> Result<String, String> {
    let mut command = Command::new(gh);
    command
        .args(args)
        .current_dir(dir)
        // Never wait for an answer nobody can type, nor print color codes or update notes.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1");
    run(command, "gh", stdin)
}

/// Runs `command` (`name` in errors), `stdin` written to it; its stdout, else what it said.
fn run(mut command: Command, name: &str, stdin: Option<&str>) -> Result<String, String> {
    let mut child = command
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to run {name}: {err}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // Dropped after writing, so the program sees the end of its input.
        pipe.write_all(text.as_bytes())
            .map_err(|err| format!("failed to write to {name}: {err}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("failed to run {name}: {err}"))?;
    if !output.status.success() {
        // `gh auth status` says why on stdout in some versions, stderr in others.
        let err = String::from_utf8_lossy(&output.stderr);
        let out = String::from_utf8_lossy(&output.stdout);
        let text = if err.trim().is_empty() { out } else { err };
        let text = text.trim();
        if text.is_empty() {
            return Err(format!("{name} failed ({})", output.status));
        }
        return Err(text.to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn git(dir: &Path, args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        // Repo config is untrusted: an fsmonitor hook would run an arbitrary command.
        .args(["-c", "core.fsmonitor=false", "--no-optional-locks"])
        .args(args)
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

    fn ready() -> Ready {
        Ready {
            repo: "me/plex".into(),
            remote: "origin".into(),
            default_branch: "main".into(),
            branch: "GH-1/prs".into(),
            upstream: true,
            ahead: 0,
        }
    }

    #[test]
    fn merge_squashes_a_pr_as_separate_args() {
        assert_eq!(
            merge_args("me/plex", 7),
            ["pr", "merge", "7", "--repo=me/plex", "--squash"]
        );
        assert_eq!(
            mergeable_args("me/plex", 7),
            [
                "pr",
                "view",
                "7",
                "--repo=me/plex",
                "--json=state,isDraft,mergeable,mergeStateStatus"
            ]
        );
    }

    #[test]
    fn merge_is_refused_in_plain_words_when_github_says_it_cant_be() {
        let view = |state: &str, draft: bool, mergeable: &str, status: &str| {
            format!(
                r#"{{"state":"{state}","isDraft":{draft},"mergeable":"{mergeable}","mergeStateStatus":"{status}"}}"#
            )
        };
        assert_eq!(
            merge_refusal(7, &view("OPEN", false, "MERGEABLE", "CLEAN")),
            None
        );
        // A failing check GitHub doesn't require: its merge allows it.
        assert_eq!(
            merge_refusal(7, &view("OPEN", false, "MERGEABLE", "UNSTABLE")),
            None
        );
        let refused = |json: String| merge_refusal(7, &json).unwrap();
        assert_eq!(
            refused(view("OPEN", false, "CONFLICTING", "DIRTY")),
            "Can't merge #7: it conflicts with its base: merge or rebase its branch first."
        );
        assert!(refused(view("OPEN", true, "MERGEABLE", "DRAFT")).contains("a draft"));
        assert!(refused(view("OPEN", false, "MERGEABLE", "BLOCKED")).contains("required"));
        assert!(refused(view("OPEN", false, "MERGEABLE", "BEHIND")).contains("behind"));
        assert!(refused(view("OPEN", false, "UNKNOWN", "UNKNOWN")).contains("try again"));
        assert!(refused(view("MERGED", false, "UNKNOWN", "")).contains("merged already"));
        assert!(refused(view("CLOSED", false, "MERGEABLE", "")).contains("reopen"));
        assert!(refused("not json".into()).contains("Couldn't tell"));
    }

    #[test]
    fn reads_github_repos_from_remote_urls() {
        for url in [
            "git@github.com:me/plex.git",
            "github.com:me/plex",
            "ssh://git@github.com/me/plex.git",
            "ssh://git@github.com:22/me/plex",
            "https://github.com/me/plex",
            "https://github.com/me/plex.git",
            "https://token@github.com/me/plex/",
            "git://github.com/me/plex.git",
        ] {
            assert_eq!(github_repo(url).as_deref(), Some("me/plex"), "{url}");
        }
        for url in [
            "git@gitlab.com:me/plex.git",
            "https://github.com.evil.com/me/plex",
            "https://evil.com/github.com/me/plex",
            "/srv/git/plex.git",
            "https://github.com/me",
            "https://github.com/me/plex/extra",
            "git@github.com:-me/plex.git",
        ] {
            assert_eq!(github_repo(url), None, "{url}");
        }
    }

    #[test]
    fn picks_origin_else_the_first_github_remote() {
        let remotes = "\
fork\tgit@github.com:me/plex.git (fetch)
fork\tgit@github.com:me/plex.git (push)
origin\thttps://github.com/team/plex.git (fetch)
origin\thttps://github.com/team/plex.git (push)
";
        assert_eq!(
            github_remote(remotes),
            Some(("origin".into(), "team/plex".into()))
        );
        let remotes = "\
origin\tgit@gitlab.com:team/plex.git (fetch)
up\tgit@github.com:team/plex.git (fetch)
";
        assert_eq!(
            github_remote(remotes),
            Some(("up".into(), "team/plex".into()))
        );
        assert_eq!(github_remote("origin\t/srv/plex.git (fetch)\n"), None);
        assert_eq!(github_remote(""), None);
    }

    #[test]
    fn parses_default_branch_and_prs() {
        let json = r#"{"nameWithOwner":"me/plex","defaultBranchRef":{"name":"main"}}"#;
        assert_eq!(parse_default_branch(json), Ok("main".into()));
        let empty = r#"{"nameWithOwner":"me/plex","defaultBranchRef":{"name":""}}"#;
        assert!(parse_default_branch(empty).is_err());
        assert!(parse_default_branch("not json").is_err());

        assert_eq!(parse_pr_list("[]"), Ok(None));
        let json = r#"[{"number":7,"url":"https://github.com/me/plex/pull/7","title":"T",
            "body":"B","state":"OPEN","isDraft":true,"baseRefName":"main"}]"#;
        assert_eq!(
            parse_pr_list(json),
            Ok(Some(PullRequest {
                number: 7,
                url: "https://github.com/me/plex/pull/7".into(),
                title: "T".into(),
                body: "B".into(),
                state: "OPEN".into(),
                is_draft: true,
                base_ref_name: "main".into(),
            }))
        );
    }

    #[test]
    fn builds_args_with_values_attached() {
        let pr = NewPr {
            base: "main".into(),
            title: "--delete everything".into(),
            body: "body".into(),
            draft: true,
        };
        assert_eq!(
            create_args(&ready(), &pr),
            [
                "pr",
                "create",
                "--repo=me/plex",
                "--head=GH-1/prs",
                "--base=main",
                "--title=--delete everything",
                "--body-file=-",
                "--draft",
            ]
        );
        assert_eq!(
            edit_args("me/plex", 7, "New"),
            [
                "pr",
                "edit",
                "7",
                "--repo=me/plex",
                "--title=New",
                "--body-file=-"
            ]
        );
        assert_eq!(
            pr_list_args("me/plex", "GH-1/prs"),
            [
                "pr",
                "list",
                "--repo=me/plex",
                "--head=GH-1/prs",
                "--state=all",
                "--limit=1",
                "--json=number,url,title,body,state,isDraft,baseRefName",
            ]
        );
    }

    #[test]
    fn searches_open_prs_and_reads_their_branch_and_author() {
        assert_eq!(
            pr_search_args("me/plex", "--fix login"),
            [
                "pr",
                "list",
                "--repo=me/plex",
                "--state=open",
                "--search=--fix login",
                "--limit=20",
                "--json=number,url,title,body,state,isDraft,baseRefName,headRefName,\
                isCrossRepository,author",
            ]
        );
        let json = r#"[{"number":7,"url":"https://github.com/me/plex/pull/7","title":"T",
            "body":"B","state":"OPEN","isDraft":false,"baseRefName":"main",
            "headRefName":"feat/login","isCrossRepository":true,
            "author":{"login":"ann","name":"Ann"}},
            {"number":8,"url":"u","title":"U","headRefName":"x","author":null}]"#;
        let hits = parse_pr_search(json, "me/plex", Path::new("/r/plex")).unwrap();
        assert_eq!(
            hits[0],
            PrHit {
                repo: "me/plex".into(),
                local: PathBuf::from("/r/plex"),
                number: 7,
                url: "https://github.com/me/plex/pull/7".into(),
                title: "T".into(),
                body: "B".into(),
                is_draft: false,
                base_ref_name: "main".into(),
                head_ref_name: "feat/login".into(),
                is_cross_repository: true,
                author: "ann".into(),
            }
        );
        assert_eq!((hits[1].author.as_str(), hits[1].body.as_str()), ("", ""));
        assert_eq!(
            parse_pr_search("[]", "me/plex", Path::new("/r")),
            Ok(vec![])
        );
        assert!(parse_pr_search("{}", "me/plex", Path::new("/r")).is_err());
    }

    #[test]
    fn links_a_stack_by_its_prs_urls_bottom_first() {
        let urls = [
            "https://github.com/me/plex/pull/12".to_string(),
            "https://github.com/me/plex/pull/13".to_string(),
        ];
        assert_eq!(
            stack_link_args(&urls),
            [
                "stack",
                "link",
                "https://github.com/me/plex/pull/12",
                "https://github.com/me/plex/pull/13"
            ]
        );
        assert_eq!(stack_link_result(Some(0), "Linked"), Ok(()));
        let not_enabled = stack_link_result(Some(9), "nope").unwrap_err();
        assert!(
            not_enabled.starts_with("stacked PRs aren't enabled"),
            "{not_enabled}"
        );
        assert!(not_enabled.ends_with(": nope"));
        assert_eq!(
            stack_link_result(Some(1), ""),
            Err("gh stack link failed.".to_string())
        );
        // Killed by a signal: no code.
        assert!(stack_link_result(None, "").is_err());
    }

    #[test]
    fn finds_the_stack_extension_in_the_extension_list() {
        let list = "gh dash\tdlvhdr/gh-dash\tv4.0.0\ngh stack\tgithub/gh-stack\tv0.3.1\n";
        assert!(lists_stack_extension(list));
        assert!(!lists_stack_extension("gh dash\tdlvhdr/gh-dash\tv4.0.0\n"));
        assert!(!lists_stack_extension(""));
        // Someone else's extension of that name isn't GitHub's.
        assert!(!lists_stack_extension("gh stack\tother/gh-stack\tv1\n"));
    }

    #[test]
    fn pushes_without_upstream_or_when_ahead() {
        assert!(!ready().needs_push());
        let none = Ready {
            upstream: false,
            ..ready()
        };
        assert!(none.needs_push());
        let ahead = Ready {
            ahead: 2,
            ..ready()
        };
        assert!(ahead.needs_push());
    }

    // A fresh temp folder, removed on drop.
    struct Temp(PathBuf);

    impl Temp {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("plex-github-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }

        fn write(&self, path: &str, text: &str) {
            let path = self.0.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn finds_the_pr_template_where_github_looks() {
        for path in [
            ".github/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE.md",
            "pull_request_template.md",
            "Pull_Request_Template.txt",
            "docs/pull_request_template.md",
            ".github/PULL_REQUEST_TEMPLATE/feature.md",
            "pull_request_template/feature.txt",
            "docs/pull_request_template/feature.md",
        ] {
            let repo = Temp::new("template-each");
            repo.write("README.md", "readme");
            repo.write(path, "## What");
            assert_eq!(pr_template(&repo.0).as_deref(), Some("## What"), "{path}");
        }

        let repo = Temp::new("template-none");
        assert_eq!(pr_template(&repo.0), None);
        repo.write("docs/pull_request_template.rst", "no");
        repo.write(".github/ISSUE_TEMPLATE/bug.md", "no");
        repo.write(".github/PULL_REQUEST_TEMPLATE/notes.json", "no");
        assert_eq!(pr_template(&repo.0), None);
    }

    #[test]
    fn prefers_github_then_root_then_docs_then_folders() {
        let repo = Temp::new("template-order");
        repo.write(".github/pull_request_template/b.md", "folder b");
        repo.write(".github/pull_request_template/a.md", "folder a");
        assert_eq!(pr_template(&repo.0).as_deref(), Some("folder a"));
        repo.write("docs/pull_request_template.md", "docs");
        assert_eq!(pr_template(&repo.0).as_deref(), Some("docs"));
        repo.write("pull_request_template.md", "root");
        assert_eq!(pr_template(&repo.0).as_deref(), Some("root"));
        repo.write(".github/pull_request_template.md", "github");
        assert_eq!(pr_template(&repo.0).as_deref(), Some("github"));
    }

    #[test]
    fn ignores_a_template_linked_from_outside() {
        let outside = Temp::new("template-outside");
        outside.write("secret.md", "secret");
        let repo = Temp::new("template-link");
        std::fs::create_dir_all(repo.0.join(".github")).unwrap();
        std::os::unix::fs::symlink(
            outside.0.join("secret.md"),
            repo.0.join(".github/pull_request_template.md"),
        )
        .unwrap();
        assert_eq!(pr_template(&repo.0), None);
        // A link inside the repo is fine.
        repo.write("docs/template.md", "inside");
        std::os::unix::fs::symlink(
            repo.0.join("docs/template.md"),
            repo.0.join("pull_request_template.md"),
        )
        .unwrap();
        assert_eq!(pr_template(&repo.0).as_deref(), Some("inside"));
    }

    #[test]
    fn prompt_fills_the_template_or_asks_for_a_summary() {
        let changes = BranchChanges {
            commits: "- Add feature".into(),
            diff: "+two".into(),
        };
        let with = describe_prompt(" My PR ", Some("## Why\n<!-- say why -->\n"), &changes, "");
        assert!(with.contains("The pull request's title: My PR\n"));
        assert!(with.contains("Fill it in briefly"));
        assert!(with.contains("Keep each section short and don't pad"));
        assert!(with.contains("<template>\n## Why\n<!-- say why -->\n</template>"));
        assert!(with.contains("<commits>\n- Add feature\n</commits>"));
        assert!(with.contains("<diff>\n+two\n</diff>"));
        assert!(with.ends_with("no code fence around it."));
        assert!(!with.contains("no pull request template"));

        let without = describe_prompt("My PR", None, &changes, "");
        assert!(without.contains("The repo has no pull request template"));
        assert!(without.contains("what the changes do and why"));
        assert!(!without.contains("<template>"));
        assert!(without.contains("<diff>\n+two\n</diff>"));

        // Both ask for a short description with examples for API changes.
        for prompt in [&with, &without] {
            assert!(prompt.contains("Keep it short: focus only on the main changes"));
            assert!(prompt.contains("don't restate the diff file by file"));
            assert!(prompt.contains("show concrete examples"));
            assert!(prompt.contains("fenced code blocks"));
        }
    }

    #[test]
    fn prompt_adds_the_users_instructions() {
        let changes = BranchChanges {
            commits: "- Add feature".into(),
            diff: "+two".into(),
        };
        let prompt = describe_prompt("My PR", None, &changes, "  Mention the ticket ABC-1\n");
        assert!(prompt.contains("<instructions>\nMention the ticket ABC-1\n</instructions>"));
        assert!(prompt.contains("they take precedence"));
        assert!(prompt.ends_with("no code fence around it."));

        for blank in ["", "  \n\t "] {
            let prompt = describe_prompt("My PR", None, &changes, blank);
            assert!(!prompt.contains("<instructions>"));
            assert!(!prompt.contains("take precedence"));
        }
    }

    #[test]
    fn cuts_a_long_diff_at_a_line_end() {
        assert_eq!(cut("a\nb\n", 10), "a\nb\n");
        assert_eq!(
            cut("one\ntwo\nthree\n", 9),
            "one\ntwo\n[… diff cut here: 6 more bytes not shown]\n"
        );
        // Never inside a char.
        let cut_text = cut("ééé\nx\n", 3);
        assert!(cut_text.starts_with("[… diff cut here"), "{cut_text}");
    }

    #[test]
    fn program_keeps_paths_and_never_finds_the_real_one_in_tests() {
        assert_eq!(program(Path::new("/x/my gh")), PathBuf::from("/x/my gh"));
        let gh = program(Path::new(GH));
        assert!(gh.is_absolute() && !gh.exists(), "{gh:?}");
    }

    // An open PR from `head` merging into `base`, as `gh pr list --json OPEN_FIELDS` lists it.
    fn open_pr(number: u64, head: &str, base: &str) -> String {
        format!(
            r#"{{"number":{number},"url":"https://github.com/me/plex/pull/{number}","title":"PR {number}","state":"OPEN","isDraft":false,"baseRefName":"{base}","headRefName":"{head}","isCrossRepository":false}}"#
        )
    }

    fn numbers(prs: &[StackedPr]) -> Vec<u64> {
        prs.iter().map(|pr| pr.pr.number).collect()
    }

    #[test]
    fn reads_open_prs_without_forks() {
        let fork = r#"{"number":9,"url":"u","title":"t","state":"OPEN","isDraft":false,"baseRefName":"main","headRefName":"main","isCrossRepository":true}"#;
        let json = format!("[{},{fork}]", open_pr(1, "a", "main"));
        let prs = parse_open_prs(&json).unwrap();
        assert_eq!(prs.len(), 1);
        assert_eq!((prs[0].branch.as_str(), prs[0].pr.number), ("a", 1));
        assert_eq!(prs[0].pr.base_ref_name, "main");
        assert!(parse_open_prs("nope").is_err());
    }

    #[test]
    fn infers_a_stack_from_the_open_prs_bases() {
        // main ← a (#1) ← b (#2) ← c (#3); d (#4) on main alone; e (#5) and f (#6) both on x
        // (#7): a tree.
        let json = format!(
            "[{}]",
            [
                open_pr(3, "c", "b"),
                open_pr(1, "a", "main"),
                open_pr(2, "b", "a"),
                open_pr(4, "d", "main"),
                open_pr(5, "e", "x"),
                open_pr(6, "f", "x"),
                open_pr(7, "x", "main"),
            ]
            .join(",")
        );
        let open = parse_open_prs(&json).unwrap();
        // From any of its branches: the whole chain, bottom first.
        for branch in ["a", "b", "c"] {
            assert_eq!(numbers(&inferred_stack(&open, branch).unwrap()), [1, 2, 3]);
        }
        assert_eq!(inferred_stack(&open, "d"), None);
        assert_eq!(inferred_stack(&open, "no-pr"), None);
        // Down from a branch of the tree, but not up from where it forks.
        assert_eq!(numbers(&inferred_stack(&open, "e").unwrap()), [7, 5]);
        assert_eq!(inferred_stack(&open, "x"), None);
        // Bases in a cycle end it.
        let cycle = format!("[{},{}]", open_pr(1, "a", "b"), open_pr(2, "b", "a"));
        let open = parse_open_prs(&cycle).unwrap();
        assert_eq!(numbers(&inferred_stack(&open, "a").unwrap()), [2, 1]);
    }

    fn hit(repo: &str, number: u64, head: &str, base: &str) -> PrHit {
        PrHit {
            repo: repo.into(),
            local: PathBuf::from(format!("/w/{repo}")),
            number,
            url: format!("https://github.com/{repo}/pull/{number}"),
            title: format!("PR {number}"),
            body: String::new(),
            is_draft: false,
            base_ref_name: base.into(),
            head_ref_name: head.into(),
            is_cross_repository: false,
            author: "ann".into(),
        }
    }

    #[test]
    fn finds_a_hits_stack_among_the_repos_open_prs() {
        let hit_numbers = |prs: Option<Vec<PrHit>>| -> Vec<u64> {
            prs.unwrap_or_default().iter().map(|pr| pr.number).collect()
        };
        // In me/a: main ← a (#12) ← b (#13) ← c (#14), d (#15) alone; in me/b a branch named
        // like a's head doesn't stack across repos.
        let open = vec![
            hit("me/a", 14, "c", "b"),
            hit("me/a", 12, "a", "main"),
            hit("me/a", 15, "d", "main"),
            hit("me/a", 13, "b", "a"),
            hit("me/b", 20, "e", "a"),
        ];
        for ix in [0, 1, 3] {
            assert_eq!(hit_numbers(hit_stack(&open, &open[ix])), [12, 13, 14]);
        }
        assert_eq!(hit_stack(&open, &open[2]), None);
        assert_eq!(hit_stack(&open, &open[4]), None);
        // A search hit not among the open ones listed yet still finds the PR it's on.
        let only_bottom = vec![hit("me/a", 12, "a", "main")];
        let top = hit("me/a", 14, "c", "a");
        assert_eq!(hit_numbers(hit_stack(&only_bottom, &top)), [12, 14]);
        // Forks' PRs are never in one.
        let mut fork = hit("me/a", 16, "f", "c");
        fork.is_cross_repository = true;
        assert_eq!(hit_stack(&open, &fork), None);
        let mut with_fork = open.clone();
        with_fork.push(fork);
        assert_eq!(hit_numbers(hit_stack(&with_fork, &open[0])), [12, 13, 14]);
    }

    #[test]
    fn reads_a_linked_stack_from_the_stacks_api() {
        let json = r#"[{"id":5,"number":2,"url":"https://github.com/me/plex/stack/2","base":{"ref":"main"},"open":true,
            "pull_requests":[
                {"number":11,"state":"closed","draft":false,"merged_at":"2026-12-01T10:00:00Z","head":{"ref":"a","sha":"1"}},
                {"number":12,"state":"open","draft":false,"merged_at":null,"head":{"ref":"b","sha":"2"}}]}]"#;
        assert_eq!(
            parse_stack(json),
            Ok(Some(vec![(11, "a".to_string()), (12, "b".to_string())]))
        );
        // Not in a stack.
        assert_eq!(parse_stack("[]"), Ok(None));
        assert!(parse_stack(r#"{"message":"Not Found"}"#).is_err());
        assert_eq!(
            stacks_args("me/plex", 12),
            ["api", "repos/me/plex/stacks?pull_request=12"]
        );
        assert_eq!(open_prs_args("me/plex")[2], "--repo=me/plex");
    }
}
