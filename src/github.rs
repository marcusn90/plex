//! GitHub pull requests through the GitHub CLI (`gh`, docs/GITHUB.md): checking what's set up,
//! finding a branch's PR, creating and editing one. `gh` owns the login. No gpui.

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

// Where Homebrew installs: an app opened from the Finder gets a PATH without these.
const FALLBACK_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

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

/// `gh` to run: `gh` as given when it's a path (tests), else found on PATH or in Homebrew's
/// folders; as given when not found, so running it reports that.
pub fn program(gh: &Path) -> PathBuf {
    if gh.components().count() > 1 {
        return gh.to_path_buf();
    }
    let name = gh.to_string_lossy();
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    crate::paths::find_on_path(&name, &path_var)
        .or_else(|| {
            let dirs = std::env::join_paths(FALLBACK_DIRS).ok()?;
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

/// The open PR from `ready`'s branch, if any. Blocking.
pub fn pr_for_branch(gh: &Path, dir: &Path, ready: &Ready) -> Result<Option<PullRequest>, String> {
    let json = run_gh(&program(gh), dir, &pr_list_args(ready), None)?;
    parse_pr_list(&json)
}

/// Args after `gh` listing `ready`'s branch's open PR.
pub fn pr_list_args(ready: &Ready) -> Vec<String> {
    vec![
        "pr".into(),
        "list".into(),
        format!("--repo={}", ready.repo),
        format!("--head={}", ready.branch),
        "--state=open".into(),
        "--limit=1".into(),
        format!("--json={PR_FIELDS}"),
    ]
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
    let mut child = Command::new(gh)
        .args(args)
        .current_dir(dir)
        // Never wait for an answer nobody can type, nor print color codes or update notes.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .env("NO_COLOR", "1")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("failed to run gh: {err}"))?;
    if let (Some(text), Some(mut pipe)) = (stdin, child.stdin.take()) {
        // Dropped after writing, so gh sees the end of the body.
        pipe.write_all(text.as_bytes())
            .map_err(|err| format!("failed to write to gh: {err}"))?;
    }
    let output = child
        .wait_with_output()
        .map_err(|err| format!("failed to run gh: {err}"))?;
    if !output.status.success() {
        // `gh auth status` says why on stdout in some versions, stderr in others.
        let err = String::from_utf8_lossy(&output.stderr);
        let out = String::from_utf8_lossy(&output.stdout);
        let text = if err.trim().is_empty() { out } else { err };
        return Err(text.trim().to_string());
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
            pr_list_args(&ready()),
            [
                "pr",
                "list",
                "--repo=me/plex",
                "--head=GH-1/prs",
                "--state=open",
                "--limit=1",
                "--json=number,url,title,body,state,isDraft,baseRefName",
            ]
        );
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

    #[test]
    fn program_keeps_paths_and_falls_back_to_the_name() {
        assert_eq!(program(Path::new("/x/my gh")), PathBuf::from("/x/my gh"));
        let missing = Path::new("plex-no-such-program");
        assert_eq!(program(missing), missing.to_path_buf());
    }
}
