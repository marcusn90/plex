//! Making and linking a task agent's PRs: the setup steps, creating a PR, a stack's PRs,
//! linking a chain and retargeting, shared by the PR panel and the Task / Chain panels'
//! in-place actions (`PrActions`, run in the background).

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use gpui::{AppContext, Context, EventEmitter};

use crate::git;
use crate::github::{self, NewPr, PullRequest, Ready, Setup};
use crate::paths::shell_word;
use crate::pr_status::{PrStatus, PrStatuses};
use crate::pr_view::{StackedOn, retarget_to};
use crate::stack::{self, Stack, StackPart};
use crate::task::TaskAgent;

/// A missing setup step as the PR panel shows it: heading, what to do, and the command doing
/// it, if any.
pub struct SetupStep {
    pub heading: String,
    pub text: String,
    pub fix: Option<Fix>,
}

/// A command fixing a setup step, run in a terminal in the worktree.
#[derive(Clone, Debug, PartialEq)]
pub struct Fix {
    // The PR panel's button for it.
    pub id: &'static str,
    pub label: &'static str,
    pub command: String,
}

/// What a missing `setup` step asks of the user; `gh` names the commands.
pub fn setup_step(setup: &Setup, gh: &Path) -> SetupStep {
    let (heading, text): (String, String) = match setup {
        Setup::NotInstalled => (
            "Install the GitHub CLI".into(),
            "Plex creates and edits pull requests with the GitHub CLI (gh), which also keeps \
            your GitHub login. Install it, then log in."
                .into(),
        ),
        Setup::NotLoggedIn(said) => (
            "Log in to GitHub".into(),
            format!(
                "gh isn't logged in. Run gh auth login and follow its steps (pick GitHub.com, \
                then log in with a browser).\n\ngh said: {said}"
            ),
        ),
        Setup::NoGithubRemote => (
            "Add a GitHub remote".into(),
            "This repo has no remote on github.com. Add one with git remote add origin \
            git@github.com:<owner>/<repo>.git, or make the repo on GitHub with gh repo create."
                .into(),
        ),
        Setup::Failed(err) => ("Couldn't check the repo".into(), err.clone()),
        Setup::Detached => (
            "Check out a branch".into(),
            "HEAD is detached: a pull request is made from a branch.".into(),
        ),
        Setup::OnDefaultBranch(branch) => (
            format!("{branch} is the default branch"),
            format!(
                "Pull requests merge into {branch}. Open this panel for a worktree or branch \
                with your changes."
            ),
        ),
        Setup::NoStackExtension => (
            "Install gh's stack extension".into(),
            "Chained PRs become a stack on GitHub only once they're linked, which Plex does \
            with GitHub's gh stack extension (needs gh 2.90.0 or later). Install it, then \
            check again."
                .into(),
        ),
        Setup::Ready(_) => (String::new(), String::new()),
    };
    let fix = |id, label, command| Some(Fix { id, label, command });
    let fix = match setup {
        Setup::NotInstalled => fix(
            "pr-install",
            "Install gh",
            github::INSTALL_COMMAND.to_string(),
        ),
        Setup::NotLoggedIn(_) => fix("pr-login", "Log in", gh_command(gh, github::LOGIN_ARGS)),
        Setup::NoGithubRemote => fix(
            "pr-repo-create",
            "Create the repo on GitHub",
            gh_command(gh, "repo create"),
        ),
        Setup::NoStackExtension => fix(
            "pr-stack-install",
            "Install gh stack",
            gh_command(gh, github::STACK_INSTALL_ARGS),
        ),
        _ => None,
    };
    SetupStep { heading, text, fix }
}

/// `gh <args>` as a command line for a terminal.
pub fn gh_command(gh: &Path, args: &str) -> String {
    // A bare `gh` is found on the terminal's own PATH; a path (tests) is quoted.
    let gh = gh.to_string_lossy();
    let gh = shell_word(&gh).unwrap_or_else(|| github::GH.to_string());
    format!("{gh} {args}")
}

/// The title a stack part's PR starts with: the task's title saying which part it is (else the
/// part's branch).
pub fn part_title(prefill: Option<&(String, String)>, part: &StackPart) -> String {
    match prefill {
        Some((title, _)) => format!("{title} ({})", part.name.to_lowercase()),
        None => part.branch.clone(),
    }
}

/// The branch stack part `ix`'s PR merges into: the part below (whose PR is `below`), else the
/// base branch (also once the part below was merged).
pub fn merges_into(stack: &Stack, ix: usize, below: Option<&PullRequest>) -> String {
    if below.is_some_and(|pr| pr.state == "MERGED") {
        return stack.base.clone();
    }
    stack.part_base(ix).to_string()
}

/// Creates PR `pr` from `ready`'s branch (pushing it first if need be); one merging into the
/// branch it's stacked on (`on`) first checks that branch is on GitHub. Its URL. Blocking.
pub fn create_pr(
    gh: &Path,
    dir: &Path,
    ready: &Ready,
    pr: &NewPr,
    on: Option<&StackedOn>,
) -> Result<String, String> {
    if let Some(on) = on.filter(|on| on.branch == pr.base) {
        dep_pushed(dir, &ready.remote, on)?;
    }
    github::create_pr(gh, dir, ready, pr)
}

/// Pushes the stack's parts without a PR (`new`, with lease), creates their PRs (`parts`: per
/// part its branch, its PR's URL or the PR to make, bottom first) and links all of them as a
/// stack, on the chain it's stacked on (`on`, not linked yet) once all of that chain's PRs are
/// made. What was pushed (also when a later step failed), then whether the chain was linked
/// too. Blocking.
pub fn create_stack(
    gh: &Path,
    dir: &Path,
    ready: &Ready,
    stack: &Stack,
    parts: &[(String, Result<String, NewPr>)],
    new: &[StackPart],
    on: Option<&StackedOn>,
) -> (Vec<(String, String)>, Result<bool, String>) {
    let new: Vec<&StackPart> = new.iter().collect();
    let mut pushed = Vec::new();
    let bottom_new = parts.first().is_some_and(|(_, pr)| pr.is_err());
    if let Some(on) = on
        && bottom_new
        && stack.base == on.branch
        && let Err(err) = dep_pushed(dir, &ready.remote, on)
    {
        return (pushed, Err(err));
    }
    if !new.is_empty() {
        let pushing = stack::leases(dir, &ready.remote, stack, &new)
            .and_then(|leases| stack::push(dir, &ready.remote, &new, &leases));
        match pushing {
            Ok(commits) => pushed = commits,
            Err(err) => return (pushed, Err(err)),
        }
    }
    // The chain it's stacked on goes below its parts once all of its PRs are made.
    let below = on.and_then(|on| chain_urls(gh, dir, on).ok());
    let made = make_and_link(gh, dir, ready, below.as_deref(), parts);
    (pushed, made.map(|()| below.is_some()))
}

/// Links the PRs of the chain it's stacked on (`on`) and the agent's own (`own`, URLs bottom
/// first) as one stack on GitHub (`gh stack link`). Blocking.
pub fn link_chain(gh: &Path, dir: &Path, on: &StackedOn, own: Vec<String>) -> Result<(), String> {
    let mut urls = chain_urls(gh, dir, on)?;
    urls.extend(own);
    github::link_stack(gh, dir, &urls)
        .map_err(|err| format!("Linking the chain's PRs as a stack failed: {err}"))
}

/// Points PR `number` of `repo` at branch `to`. Blocking.
pub fn retarget(gh: &Path, dir: &Path, repo: &str, number: u64, to: &str) -> Result<(), String> {
    git::check_branch(dir, to)?;
    github::set_base(gh, dir, repo, number, to)
        .map_err(|err| format!("Retargeting the pull request failed: {err}"))
}

/// Creates the PRs `parts` names (each its branch, its PR's URL or the PR to make), bottom
/// first, then links all of them as a stack, on the PRs (URLs) of the chain it's stacked on,
/// `below`, when given. Blocking.
fn make_and_link(
    gh: &Path,
    dir: &Path,
    ready: &Ready,
    below: Option<&[String]>,
    parts: &[(String, Result<String, NewPr>)],
) -> Result<(), String> {
    let mut urls = below.unwrap_or_default().to_vec();
    for (branch, pr) in parts {
        let url = match pr {
            Ok(url) => url.clone(),
            Err(pr) => {
                // Just pushed: `create_pr` doesn't push again.
                let part = Ready {
                    branch: branch.clone(),
                    upstream: true,
                    ahead: 0,
                    ..ready.clone()
                };
                github::create_pr(gh, dir, &part, pr)
                    .map_err(|err| format!("Creating the pull request of {branch} failed: {err}"))?
            }
        };
        urls.push(url);
    }
    github::link_stack(gh, dir, &urls).map_err(|err| {
        format!(
            "The pull requests are made, but linking them as a stack failed ({err}). \
            Fix that, then Link as stack."
        )
    })
}

/// The URLs of the open PRs of the chain's branches below the agent's own (`on.below`), bottom
/// first; an error naming the first without one. Blocking.
fn chain_urls(gh: &Path, dir: &Path, on: &StackedOn) -> Result<Vec<String>, String> {
    (on.below.iter())
        .map(|branch| {
            git::check_branch(dir, branch)?;
            match github::named_branch_pr(gh, dir, branch)? {
                Some(pr) if pr.state == "OPEN" => Ok(pr.url),
                _ => Err(format!(
                    "{branch} has no open pull request: make the PRs of task {} first.",
                    on.task
                )),
            }
        })
        .collect()
}

/// Checks the branch the agent's PR is stacked on (task `on.task`'s) is on GitHub: a PR can't
/// merge into a branch that isn't. Blocking (network).
fn dep_pushed(dir: &Path, remote: &str, on: &StackedOn) -> Result<(), String> {
    match git::remote_has_branch(dir, remote, &on.branch) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "Task {task}'s branch {branch} isn't on GitHub yet, and this PR merges into it: make \
            task {task}'s PR first (or push {branch}), then Create.",
            task = on.task,
            branch = on.branch
        )),
        Err(err) => Err(format!("Couldn't check {} is on GitHub: {err}", on.branch)),
    }
}

/// What the Task and Chain panels can do with a task agent's PRs in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    // No PR (or a closed one), not split: make it, from the task's title and the agent's
    // summary.
    CreatePr,
    // Split, some parts without a PR: make them and link the stack.
    CreateStack,
    // The PRs are made: link them (and the chain it's stacked on) as one stack.
    LinkStack,
    // The PR it's stacked on merged: point the bottom one at that PR's base.
    Retarget,
}

impl Action {
    pub fn id(self) -> &'static str {
        match self {
            Action::CreatePr => "create-pr",
            Action::CreateStack => "create-stack",
            Action::LinkStack => "link-stack",
            Action::Retarget => "retarget",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Action::CreatePr => "Create PR",
            Action::CreateStack => "Create stacked PRs",
            Action::LinkStack => "Link as stack",
            Action::Retarget => "Retarget",
        }
    }

    /// What its button says while it runs.
    pub fn running(self) -> &'static str {
        match self {
            Action::CreatePr => "Creating PR…",
            Action::CreateStack => "Creating stacked PRs…",
            Action::LinkStack => "Linking…",
            Action::Retarget => "Retargeting…",
        }
    }

    pub fn tooltip(self) -> &'static str {
        match self {
            Action::CreatePr => {
                "Push the branch and make its PR, titled after the task with the agent's summary \
                (edit it in the PR panel)"
            }
            Action::CreateStack => {
                "Push the stack's parts, make their missing PRs bottom first and link them as a \
                stack on GitHub"
            }
            Action::LinkStack => {
                "Link the PRs as one stack on GitHub (gh stack link), below them the chain's \
                they're stacked on"
            }
            Action::Retarget => "Point the bottom PR at the base of the merged PR it was on",
        }
    }
}

/// What can be done in place with `agent`'s PRs, as its PR panel offers it; `dep` is the PR
/// status of the dependency's branch its PRs are stacked on, and whether that chain is linked.
pub fn offered(
    agent: &TaskAgent,
    statuses: &PrStatuses,
    dep: Option<(&PrStatus, bool)>,
) -> Option<Action> {
    let open = |status: &PrStatus| matches!(status, PrStatus::Pr(pr) if pr.state == "OPEN");
    // Linking the chain needs the dependency's PR open.
    let chain_unlinked = dep.is_some_and(|(status, linked)| !linked && open(status));
    let Some(stack) = &agent.stack else {
        return match statuses.get(&agent.worktree) {
            PrStatus::NoPr => Some(Action::CreatePr),
            PrStatus::Pr(pr) if pr.state == "CLOSED" => Some(Action::CreatePr),
            PrStatus::Pr(pr) if pr.state == "OPEN" && chain_unlinked => Some(Action::LinkStack),
            _ => None,
        };
    };
    let parts: Vec<PrStatus> = (stack.built().parts.iter())
        .map(|part| statuses.get_branch(&agent.worktree, &part.branch))
        .collect();
    // Not looked up yet; or a part merged, when Restack (PR panel) is what's next.
    let unsure = parts.iter().any(|status| match status {
        PrStatus::Unknown => true,
        PrStatus::Pr(pr) => pr.state == "MERGED",
        PrStatus::NoPr => false,
    });
    if parts.is_empty() || unsure {
        return None;
    }
    if !parts.iter().all(open) {
        Some(Action::CreateStack)
    } else if !stack.linked || chain_unlinked {
        Some(Action::LinkStack)
    } else {
        None
    }
}

/// An in-place action to run on a task agent's worktree, with what it needs to know.
#[derive(Clone, Debug)]
pub struct Job {
    pub worktree: PathBuf,
    pub action: Action,
    // `gh` to run; a stand-in in tests.
    pub gh: PathBuf,
    // The task's title and the agent's summary: a new PR's title and description.
    pub prefill: (String, String),
    // Its stack, once split (built parts only).
    pub stack: Option<Stack>,
    pub on: Option<StackedOn>,
}

/// What a job found and did, to save as the PR panel's events are (also after a later step
/// failed).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Done {
    // The branch's PR, looked up again.
    pub pr: Option<Option<PullRequest>>,
    // Each stack part's PR (branch, PR), looked up again.
    pub parts: Vec<(String, Option<PullRequest>)>,
    // The stack parts just pushed (branch, commit).
    pub pushed: Vec<(String, String)>,
    pub stack_linked: bool,
    pub chain_linked: bool,
    // The bottom PR now merges into this.
    pub retargeted: Option<String>,
}

/// Why a job failed, with the command fixing it when it's a setup step.
#[derive(Clone, Debug, PartialEq)]
pub struct Failure {
    pub text: String,
    pub fix: Option<Fix>,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Failure { text, fix: None }
    }
}

impl Failure {
    fn setup(setup: &Setup, gh: &Path) -> Self {
        let step = setup_step(setup, gh);
        Failure {
            text: format!("{}: {}", step.heading, step.text),
            fix: step.fix,
        }
    }
}

/// Runs `job`: the setup checks, then its action. Blocking (git, gh, network).
pub fn run(job: &Job) -> (Done, Result<(), Failure>) {
    let mut done = Done::default();
    let ready = match github::check(&job.gh, &job.worktree) {
        Setup::Ready(ready) => ready,
        missing => return (done, Err(Failure::setup(&missing, &job.gh))),
    };
    let result = match (job.action, &job.stack) {
        (Action::CreatePr, None) => create_own(job, &ready, &mut done),
        (Action::CreateStack, Some(stack)) => create_own_stack(job, &ready, stack, &mut done),
        (Action::LinkStack, Some(stack)) if !stack.linked => {
            create_own_stack(job, &ready, stack, &mut done)
        }
        (Action::LinkStack, _) => link_own(job, &ready, &mut done),
        (Action::Retarget, _) => retarget_own(job, &ready, &mut done),
        _ => Ok(()),
    };
    (done, result)
}

fn create_own(job: &Job, ready: &Ready, done: &mut Done) -> Result<(), Failure> {
    let (gh, dir) = (&job.gh, &job.worktree);
    let title = match job.prefill.0.trim() {
        "" => github::default_title(dir, ready),
        title => title.to_string(),
    };
    let pr = NewPr {
        base: (job.on.as_ref())
            .map_or_else(|| ready.default_branch.clone(), |on| on.branch.clone()),
        title,
        body: job.prefill.1.clone(),
        draft: false,
    };
    create_pr(gh, dir, ready, &pr, job.on.as_ref())
        .map_err(|err| format!("Creating the pull request failed: {err}"))?;
    done.pr = Some(github::pr_for_branch(gh, dir, ready)?);
    Ok(())
}

/// Each of the stack's parts' PRs, bottom first. Blocking.
fn part_prs(
    gh: &Path,
    dir: &Path,
    ready: &Ready,
    stack: &Stack,
) -> Result<Vec<Option<PullRequest>>, String> {
    (stack.parts.iter())
        .map(|part| {
            let part = Ready {
                branch: part.branch.clone(),
                ..ready.clone()
            };
            github::pr_for_branch(gh, dir, &part)
        })
        .collect::<Result<Vec<_>, _>>()
        .map_err(|err| format!("Couldn't look up the pull requests: {err}"))
}

fn create_own_stack(
    job: &Job,
    ready: &Ready,
    stack: &Stack,
    done: &mut Done,
) -> Result<(), Failure> {
    let (gh, dir) = (&job.gh, &job.worktree);
    if !github::has_stack_extension(gh, dir) {
        return Err(Failure::setup(&Setup::NoStackExtension, gh));
    }
    let prs = part_prs(gh, dir, ready, stack)?;
    let mut parts = Vec::new();
    let mut new = Vec::new();
    for (ix, part) in stack.parts.iter().enumerate() {
        // A closed PR is history: a new one is made.
        let entry = match prs[ix].as_ref().filter(|pr| pr.state != "CLOSED") {
            Some(pr) => Ok(pr.url.clone()),
            None => {
                new.push(part.clone());
                let below = ix.checked_sub(1).and_then(|below| prs[below].as_ref());
                Err(NewPr {
                    base: merges_into(stack, ix, below),
                    title: part_title(Some(&job.prefill), part),
                    body: job.prefill.1.clone(),
                    draft: false,
                })
            }
        };
        parts.push((part.branch.clone(), entry));
    }
    let on = job.on.as_ref().filter(|on| !on.linked);
    let (pushed, made) = create_stack(gh, dir, ready, stack, &parts, &new, on);
    done.pushed = pushed;
    // Shows the PRs made, also when a later step failed.
    if let Ok(prs) = part_prs(gh, dir, ready, stack) {
        done.parts = (stack.parts.iter().map(|part| part.branch.clone()))
            .zip(prs)
            .collect();
    }
    done.chain_linked = made?;
    done.stack_linked = true;
    Ok(())
}

/// Links the chain the agent's PRs are stacked on and its own (all made) as one stack.
fn link_own(job: &Job, ready: &Ready, done: &mut Done) -> Result<(), Failure> {
    let (gh, dir) = (&job.gh, &job.worktree);
    let Some(on) = job.on.as_ref().filter(|on| !on.linked) else {
        return Ok(());
    };
    if !github::has_stack_extension(gh, dir) {
        return Err(Failure::setup(&Setup::NoStackExtension, gh));
    }
    let own = match &job.stack {
        Some(stack) => part_prs(gh, dir, ready, stack)?,
        None => vec![github::pr_for_branch(gh, dir, ready)?],
    };
    let own = (own.into_iter())
        .map(|pr| match pr {
            Some(pr) if pr.state == "OPEN" => Ok(pr.url),
            _ => Err("Not every one of its PRs is open: make them first.".to_string()),
        })
        .collect::<Result<Vec<_>, _>>()?;
    link_chain(gh, dir, on, own)?;
    done.chain_linked = true;
    // Its own parts are in the stack too.
    done.stack_linked = job.stack.is_some();
    Ok(())
}

/// Points the agent's bottom PR at the base of the PR it was stacked on, once that merged.
fn retarget_own(job: &Job, ready: &Ready, done: &mut Done) -> Result<(), Failure> {
    let (gh, dir) = (&job.gh, &job.worktree);
    let Some(on) = &job.on else {
        return Ok(());
    };
    // Saved state: checked before it names anything to git or gh.
    git::check_branch(dir, &on.branch)?;
    let dep = github::named_branch_pr(gh, dir, &on.branch)?;
    let bottom = match job.stack.as_ref().and_then(|stack| stack.parts.first()) {
        Some(part) => part.branch.clone(),
        None => ready.branch.clone(),
    };
    let own = github::named_branch_pr(gh, dir, &bottom)?;
    let (Some(to), Some(number)) = (
        retarget_to(dep.as_ref(), own.as_ref(), &on.branch, on.linked),
        own.as_ref().map(|pr| pr.number),
    ) else {
        return Err(format!("{bottom}'s PR has nothing to retarget.").into());
    };
    retarget(gh, dir, &ready.repo, number, &to)?;
    done.retargeted = Some(to);
    let own = github::named_branch_pr(gh, dir, &bottom)?;
    match job.stack {
        Some(_) => done.parts.push((bottom, own)),
        None => done.pr = Some(own),
    }
    Ok(())
}

/// Emitted by the Task and Chain panels to run `1` on the task agent in worktree `0`: the
/// workspace starts it (`PrActions::start`) with what it knows of the agent.
pub struct RunPrAction(pub PathBuf, pub Action);

/// Emitted by a failure's fix button: the workspace runs `fix` in a terminal in `worktree`.
pub struct RunFix {
    pub worktree: PathBuf,
    pub fix: Fix,
}

/// Emitted once a job ended: the workspace saves what it did, and reports `error`.
pub struct Finished {
    pub worktree: PathBuf,
    pub action: Action,
    pub done: Done,
    pub error: Option<String>,
}

/// The in-place actions running and failed, by agent worktree; shared by a workspace's Task
/// and Chain panels.
#[derive(Default)]
pub struct PrActions {
    running: HashMap<PathBuf, Action>,
    failed: HashMap<PathBuf, Failure>,
}

impl EventEmitter<Finished> for PrActions {}

impl PrActions {
    pub fn running(&self, worktree: &Path) -> Option<Action> {
        self.running.get(worktree).copied()
    }

    pub fn failure(&self, worktree: &Path) -> Option<&Failure> {
        self.failed.get(worktree)
    }

    /// Runs `job` in the background; `Finished` when it ends.
    pub fn start(&mut self, job: Job, cx: &mut Context<Self>) {
        if self.running.contains_key(&job.worktree) {
            return;
        }
        let (worktree, action) = (job.worktree.clone(), job.action);
        self.running.insert(worktree.clone(), action);
        self.failed.remove(&worktree);
        cx.notify();
        let work = cx.background_spawn(async move { run(&job) });
        cx.spawn(async move |this, cx| {
            let (done, result) = work.await;
            let _ = this.update(cx, |this, cx| {
                this.running.remove(&worktree);
                let error = result.err().map(|failure| {
                    let text = failure.text.clone();
                    this.failed.insert(worktree.clone(), failure);
                    text
                });
                cx.emit(Finished {
                    worktree,
                    action,
                    done,
                    error,
                });
                cx.notify();
            });
        })
        .detach();
    }

    /// Hides `worktree`'s failure.
    pub fn dismiss(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if self.failed.remove(worktree).is_some() {
            cx.notify();
        }
    }
}
