//! Tasks (docs/TASKS.md, part 2): a piece of work across a workspace's repos, led by a Claude in
//! the task's own folder. What's saved of one, its id rules, and copying files into its folder.
//! No gpui.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::stack::Stack;
use crate::task_mcp::{Plan, Walkthrough};

/// Longest task id; ids go into branch and folder names.
const MAX_ID_LEN: usize = 40;
/// Longest title, cut from the summary's first line.
const MAX_TITLE_LEN: usize = 80;
/// Largest file copied into a task's folder.
pub const MAX_FILE_SIZE: u64 = 50 * 1024 * 1024;

/// Where a task is, for its overview: from its saved state and what its lead's and agents'
/// hooks report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TaskState {
    // Suggested by an agent, waiting for the user to accept or discard it.
    Proposed,
    // Made, its lead not started yet.
    Todo,
    // To do, with a task it depends on not done yet.
    Blocked,
    // No agents yet: the lead works out what's needed.
    Planning,
    // The lead proposed a plan for the user to start.
    PlanReady,
    // The lead or an agent is working.
    Working,
    // The lead or an agent waits for permission.
    NeedsYou,
    // Agents started, none working: done with their turn, or closed.
    Waiting,
    Paused,
    Finished,
    // Put away by the user (`Task::archived`), from Finished, Proposed, To do or Blocked.
    Archived,
}

/// A task as saved with its workspace.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub summary: String,
    // As typed, one per line; Plex doesn't fetch them, Claude does.
    pub links: Vec<String>,
    // Names of the files copied into the task's folder.
    pub files: Vec<String>,
    // Claude session of its lead, last one it was in; resumed when the lead is opened again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<Uuid>,
    // The plan the lead proposed, until the user starts or discards it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<Plan>,
    // Agents started for it, in the order started.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub agents: Vec<TaskAgent>,
    // Finished: its agents' worktrees are removed; it's kept until deleted.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub done: bool,
    // Paused by the user: its agents were interrupted, until resumed.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paused: bool,
    #[serde(skip_serializing_if = "Stage::is_started")]
    pub stage: Stage,
    // What the lead says was done overall (its `write_summary`); empty before it says.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub work_summary: String,
    // The walkthrough of its changes its lead proposed last; asking again replaces it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub walkthrough: Option<Walkthrough>,
    // The walkthrough's page shown last: a step, or after the last one the changes no step
    // shows.
    #[serde(skip_serializing_if = "is_zero")]
    pub walkthrough_page: usize,
    // Started with Run: its lead's plans start their agents without the user's review.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
    // The GitHub pull requests it continues (docs/TASKS.md, "Continue from PR"). Saved as
    // `prs`; older files have one `pr`.
    #[serde(
        alias = "pr",
        deserialize_with = "one_or_many",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub prs: Vec<TaskPr>,
    // Ids of the tasks it builds on (docs/TASKS.md, "Dependencies and chains"): it's blocked
    // until they're done, and its agents start from their agents' branches.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
    // Its lead said the work is complete (`notify_user` kind "done"); cleared when work starts
    // again (a new plan, or a message to an agent).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub lead_done: bool,
    // Queued by "Run chain": runs (auto mode) once its dependencies are done.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chained: bool,
    // Archived by the user: out of the lists until unarchived. Apart from the stage and
    // `done`, so unarchiving brings back the state it had.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub archived: bool,
    // Why its plan's agents didn't start, shown on its panel until the next start or plan.
    #[serde(skip)]
    pub start_error: Option<String>,
}

/// A pull request a task continues: its branch is checked out in a worktree registered as one
/// of the task's agents when it starts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskPr {
    // `owner/name` on GitHub.
    pub repo: String,
    pub number: u64,
    pub url: String,
    // Its head branch; not `<task id>/<name>` as other agents' branches.
    pub branch: String,
    // The workspace repo's folder it's checked out from.
    pub local: PathBuf,
    // The head branch of the PR it's stacked on (its base), when that PR is one of the task's
    // too: the task continues a stack, ordered bottom first by these links (`pr_stacks`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub below: Option<String>,
}

// `prs` as saved, or an older file's single `pr` (or `null`).
fn one_or_many<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<TaskPr>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Prs {
        Many(Vec<TaskPr>),
        One(TaskPr),
    }
    Ok(match Option::<Prs>::deserialize(de)? {
        Some(Prs::Many(prs)) => prs,
        Some(Prs::One(pr)) => vec![pr],
        None => Vec::new(),
    })
}

/// What a PR task's lead is asked when its summary says nothing.
pub const PR_DEFAULT_SUMMARY: &str = "Address review comments and fix failing checks.";

/// How far a task got before its lead started (docs/TASKS.md, "Task list").
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    // Suggested by an agent; the user accepts (Todo) or discards it.
    Proposed,
    // Made; its lead hasn't started yet.
    Todo,
    // Its lead was started. Tasks saved before stages existed are this.
    #[default]
    Started,
}

fn is_zero(n: &usize) -> bool {
    *n == 0
}

impl Stage {
    fn is_started(&self) -> bool {
        *self == Stage::Started
    }
}

/// An agent started for a task: Claude in a worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskAgent {
    pub name: String,
    // The repo's folder (as added to the workspace).
    pub repo: PathBuf,
    // `<task id>/<name>`; a PR task's PR agent has its PR's branch.
    pub branch: String,
    pub worktree: PathBuf,
    // Claude session it was last in; resumed when it's opened again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<Uuid>,
    // What it says it changed in its worktree (its `write_summary`); empty before it says.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub work_summary: String,
    // The follow-up work the lead sent it last (`message_agent`); empty before any.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub last_message: String,
    // Its branch split into stacked PRs (docs/GITHUB.md, "Stacked PRs"), once split.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack: Option<Stack>,
    // The dependency's branch its worktree started from (docs/TASKS.md, "Stacked PRs across
    // tasks"); `None` from the main branch, as for agents made before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base: Option<AgentBase>,
    // Its PRs and those of the chain it's stacked on were linked as one stack on GitHub.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub chain_linked: bool,
}

/// Where a task agent's branch started: the branch of dependency `task`'s agent in its repo.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentBase {
    pub task: String,
    pub branch: String,
}

impl TaskAgent {
    /// The branches of its PRs, bottom first: its stack's built parts once split, else its
    /// branch.
    pub fn pr_branches(&self) -> Vec<String> {
        match &self.stack {
            Some(stack) => (stack.built().parts.into_iter())
                .map(|part| part.branch)
                .collect(),
            None => vec![self.branch.clone()],
        }
    }
}

/// The dependency's branch the agent of `tasks` working in `worktree` started from, if any.
pub fn agent_base<'a>(tasks: &'a [Task], worktree: &Path) -> Option<&'a AgentBase> {
    (tasks.iter())
        .flat_map(|task| &task.agents)
        .find(|agent| agent.worktree == worktree)?
        .base
        .as_ref()
}

/// The dependency's agent `agent`'s branch started from (`TaskAgent::base`): the agent of
/// that task in the same repo that has (or had) that branch.
pub fn base_agent<'a>(tasks: &'a [Task], agent: &TaskAgent) -> Option<&'a TaskAgent> {
    let base = agent.base.as_ref()?;
    let task = tasks.iter().find(|task| task.id == base.task)?;
    (task.agents.iter()).find(|dep| dep.repo == agent.repo && dep.branch == base.branch)
}

/// One PR of a chain of stacked PRs across dependent tasks: its task and agent, its stack
/// layer's name (empty for an unsplit branch), its branch, the worktree it's from and its PR's
/// number as saved with the stack (a layer's).
#[derive(Clone, Debug, PartialEq)]
pub struct ChainPr {
    pub task: String,
    pub agent: String,
    pub layer: String,
    pub branch: String,
    pub worktree: PathBuf,
    pub pr: Option<u64>,
}

/// The PRs of agent `agent` of task `task_id` and of the chain it's stacked on, bottom first:
/// the dependency's agent its branch started from (`TaskAgent::base`), that one's, and so on,
/// then its own. Stops at an agent not found, or one seen already (an odd saved file).
pub fn pr_chain(tasks: &[Task], task_id: &str, agent: &str) -> Vec<ChainPr> {
    let mut next = (tasks.iter().find(|task| task.id == task_id))
        .and_then(|task| task.agents.iter().find(|a| a.name == agent))
        .map(|a| (task_id.to_string(), a));
    let mut out: Vec<ChainPr> = Vec::new();
    let mut seen: Vec<(String, String)> = Vec::new();
    while let Some((task, agent)) = next.take() {
        if seen.contains(&(task.clone(), agent.name.clone())) {
            break;
        }
        seen.push((task.clone(), agent.name.clone()));
        let layers: Vec<(String, String, Option<u64>)> = match &agent.stack {
            Some(stack) => (stack.built().parts.into_iter())
                .map(|part| (part.name, part.branch, part.pr))
                .collect(),
            None => vec![(String::new(), agent.branch.clone(), None)],
        };
        // Built top down, reversed at the end.
        out.extend(layers.into_iter().rev().map(|(layer, branch, pr)| ChainPr {
            task: task.clone(),
            agent: agent.name.clone(),
            layer,
            branch,
            worktree: agent.worktree.clone(),
            pr,
        }));
        next = (agent.base.as_ref())
            .and_then(|base| Some((base.task.clone(), base_agent(tasks, agent)?)));
    }
    out.reverse();
    out
}

impl Task {
    /// A task from New task's form: `id` (generated when empty), `title` (the summary's first
    /// line when empty), `summary`, `links` one per line. Errors say what to fix; `taken` are
    /// the workspace's other task ids.
    pub fn new(
        id: &str,
        title: &str,
        summary: &str,
        links: &str,
        taken: &[&str],
    ) -> Result<Self, String> {
        let mut task = Self {
            stage: Stage::Todo,
            ..Self::default()
        };
        task.edit(title, summary, links)?;
        task.id = match id.trim() {
            "" => new_id(taken),
            id => {
                check_id(id)?;
                if taken.contains(&id) {
                    return Err(format!("There's already a task {id} in this workspace."));
                }
                id.to_string()
            }
        };
        Ok(task)
    }

    /// Sets the title (the summary's first line when empty), summary and links (one per line)
    /// as typed; unchanged when the summary is empty.
    pub fn edit(&mut self, title: &str, summary: &str, links: &str) -> Result<(), String> {
        let summary = summary.trim();
        if summary.is_empty() {
            return Err("Say what the task is about in the summary.".to_string());
        }
        self.title = match title.trim() {
            "" => title_of(summary),
            title => title_of(title),
        };
        self.summary = summary.to_string();
        self.links = links
            .lines()
            .map(str::trim)
            .filter(|link| !link.is_empty())
            .map(String::from)
            .collect();
        Ok(())
    }
}

impl Task {
    /// Whether dependents can go on: its lead said it's done, or it's finished.
    pub fn is_done(&self) -> bool {
        self.done || self.lead_done
    }

    /// Whether its node on the canvas gets a flow (frame, lead, agents): started, not
    /// finished or archived.
    pub fn wants_flow(&self) -> bool {
        self.stage.is_started() && !self.done && !self.archived
    }
}

/// The ids among `task`'s dependencies (in `tasks`) that aren't done; ids of deleted tasks
/// don't count.
pub fn waiting_on<'a>(task: &'a Task, tasks: &[Task]) -> Vec<&'a str> {
    let pending = |id: &&String| {
        tasks
            .iter()
            .any(|other| other.id == **id && !other.is_done())
    };
    task.depends_on
        .iter()
        .filter(pending)
        .map(String::as_str)
        .collect()
}

/// Whether `task` is to do with a dependency not done yet.
pub fn is_blocked(task: &Task, tasks: &[Task]) -> bool {
    task.stage == Stage::Todo && !task.done && !waiting_on(task, tasks).is_empty()
}

/// Whether `task` waits on a task (in `tasks`) of a running chain: one it depends on that's
/// started or queued (`chained`), not done and not archived.
pub fn waits_on_running(task: &Task, tasks: &[Task]) -> bool {
    let running = |dep: &String| {
        (tasks.iter()).any(|other| {
            other.id == *dep
                && !other.is_done()
                && !other.archived
                && (other.stage == Stage::Started || other.chained)
        })
    };
    task.depends_on.iter().any(running)
}

/// Whether `task` is queued (`chained`) once its dependencies are set: a to-do one waiting on
/// a running chain's task runs by itself once that's done (Add to chain…, or "Depends on"
/// edited). A proposed one isn't: it waits to be accepted.
pub fn joins_chain(task: &Task, tasks: &[Task]) -> bool {
    task.stage == Stage::Todo && !task.done && !task.archived && waits_on_running(task, tasks)
}

/// What Add to chain… on task `id` can pick to run after, among `tasks`: the unfinished,
/// unarchived ones it doesn't depend on yet and that wouldn't make a cycle; chains' last tasks
/// (in a chain, and no other unfinished task depends on them) first, then the rest.
pub fn chain_targets<'a>(id: &str, tasks: &'a [Task]) -> Vec<&'a Task> {
    let Some(task) = tasks.iter().find(|task| task.id == id) else {
        return Vec::new();
    };
    let no_cycle = |other: &Task| {
        let mut deps = task.depends_on.clone();
        deps.push(other.id.clone());
        check_depends_on(id, &deps, tasks).is_ok()
    };
    let (mut ends, rest): (Vec<&Task>, Vec<&Task>) = (tasks.iter())
        .filter(|other| other.id != id && !other.done && !other.archived)
        .filter(|other| !task.depends_on.contains(&other.id) && no_cycle(other))
        .partition(|other| {
            let depends_on_it = |t: &Task| t.depends_on.contains(&other.id);
            let in_chain = !other.depends_on.is_empty() || tasks.iter().any(depends_on_it);
            let waited_on = (tasks.iter())
                .filter(|t| t.id != id && !t.done && !t.archived)
                .any(depends_on_it);
            in_chain && !waited_on
        });
    ends.extend(rest);
    ends
}

/// What a queued task's state line adds, `waiting` being what it waits on (`waiting_on`):
/// "queued: runs after a, b".
pub fn queued_note(waiting: &[&str]) -> String {
    match waiting {
        [] => "queued".to_string(),
        ids => format!("queued: runs after {}", ids.join(", ")),
    }
}

/// Checks the dependencies `depends_on` for task `id` among `tasks`: each one a task there,
/// not `id` itself, and no cycle through them.
pub fn check_depends_on(id: &str, depends_on: &[String], tasks: &[Task]) -> Result<(), String> {
    for dep in depends_on {
        if dep == id {
            return Err(format!("Task {id} can't depend on itself."));
        }
        if !tasks.iter().any(|task| task.id == *dep) {
            return Err(format!("There's no task {dep} in this workspace."));
        }
    }
    // A cycle: `id` is among what its dependencies depend on, transitively.
    let deps_of = |of: &str| -> Vec<String> {
        match of == id {
            true => depends_on.to_vec(),
            false => (tasks.iter().find(|task| task.id == of))
                .map(|task| task.depends_on.clone())
                .unwrap_or_default(),
        }
    };
    let mut seen: Vec<String> = Vec::new();
    let mut todo = depends_on.to_vec();
    while let Some(next) = todo.pop() {
        if next == id {
            return Err(format!(
                "Task {id} can't depend on that: it would wait on itself through a chain."
            ));
        }
        if !seen.contains(&next) {
            todo.extend(deps_of(&next));
            seen.push(next);
        }
    }
    Ok(())
}

/// Task `id` and every task it depends on, directly or not, among `tasks`: dependencies first.
pub fn chain(id: &str, tasks: &[Task]) -> Vec<String> {
    fn visit(id: &str, tasks: &[Task], out: &mut Vec<String>) {
        if out.iter().any(|seen| seen == id) {
            return;
        }
        let Some(task) = tasks.iter().find(|task| task.id == id) else {
            return;
        };
        // Marked before its dependencies, so a cycle in an odd saved file ends.
        out.push(id.to_string());
        let at = out.len() - 1;
        for dep in &task.depends_on {
            visit(dep, tasks, out);
        }
        let me = out.remove(at);
        out.push(me);
    }
    let mut out = Vec::new();
    visit(id, tasks, &mut out);
    out
}

/// Whether a task in `state` can be archived: only with nothing running (Finished, Proposed,
/// To do, Blocked); not Paused, an active one, or one archived already.
pub fn can_archive(state: TaskState) -> bool {
    matches!(
        state,
        TaskState::Finished | TaskState::Proposed | TaskState::Todo | TaskState::Blocked
    )
}

/// Whether a task in `state` can be finished (Finish task…): one started and not finished,
/// paused or not.
pub fn can_finish(state: TaskState) -> bool {
    !can_archive(state) && state != TaskState::Archived
}

/// Whether the chain of tasks in `states` (`linked_chain`'s, as they are) can be finished at
/// once (Finish chain…): more than one task, at least one of which Finish task… would finish.
pub fn chain_finishes(states: &[TaskState]) -> bool {
    states.len() > 1 && states.iter().any(|state| can_finish(*state))
}

/// Ids of the tasks among `tasks` depending on task `id` (directly or not) that aren't done:
/// while there are some, `id` can't be archived (an archived To do task still isn't done, and
/// they'd wait on a task no list shows).
pub fn unfinished_dependents(id: &str, tasks: &[Task]) -> Vec<String> {
    let unfinished = |dep: &String| {
        (tasks.iter()).any(|task| task.id == *dep && !task.is_done() && !task.archived)
    };
    dependents(id, tasks)
        .into_iter()
        .filter(unfinished)
        .collect()
}

/// Ids of the tasks among `tasks` that depend on task `id`, directly or not.
pub fn dependents(id: &str, tasks: &[Task]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut todo = vec![id.to_string()];
    while let Some(next) = todo.pop() {
        for task in tasks.iter().filter(|t| t.depends_on.contains(&next)) {
            if task.id != id && !out.contains(&task.id) {
                out.push(task.id.clone());
                todo.push(task.id.clone());
            }
        }
    }
    out
}

/// Every task linked to task `id` through dependencies either way, directly or not (its
/// connected part of the `depends_on` graph, the Chain panel's chain), itself included, among
/// `tasks`: a dependency before the tasks building on it, ties in `tasks` order. Empty when `id`
/// isn't there; a cycle (an odd saved file) ends the list in `tasks` order.
pub fn linked_chain(id: &str, tasks: &[Task]) -> Vec<String> {
    if !tasks.iter().any(|task| task.id == id) {
        return Vec::new();
    }
    let mut linked = vec![id.to_string()];
    let mut todo = vec![id.to_string()];
    while let Some(next) = todo.pop() {
        let Some(task) = tasks.iter().find(|task| task.id == next) else {
            continue;
        };
        let deps = task.depends_on.iter().cloned();
        let users = (tasks.iter())
            .filter(|other| other.depends_on.contains(&next))
            .map(|other| other.id.clone());
        for other in deps.chain(users).collect::<Vec<_>>() {
            if !linked.contains(&other) && tasks.iter().any(|task| task.id == other) {
                linked.push(other.clone());
                todo.push(other);
            }
        }
    }
    let mut left: Vec<&Task> = (tasks.iter())
        .filter(|task| linked.contains(&task.id))
        .collect();
    let mut out: Vec<String> = Vec::new();
    while !left.is_empty() {
        // The first one whose dependencies in the chain are all placed.
        let ready = left.iter().position(|task| {
            (task.depends_on.iter()).all(|dep| out.contains(dep) || !linked.contains(dep))
        });
        let Some(ix) = ready else {
            out.extend(left.iter().map(|task| task.id.clone()));
            break;
        };
        out.push(left.remove(ix).id.clone());
    }
    out
}

/// Checks a task id: see `check_name`.
pub fn check_id(id: &str) -> Result<(), String> {
    check_name("Task id", id)
}

/// Checks `name` (a task id or an agent's name, called `what`): 1 to 40 of `A-Z a-z 0-9 . _ -`,
/// not starting with `.` or `-`, not ending with `.` or `.lock`, no `..`. So it's one plain
/// folder or file name and a valid git branch name part (`git check-ref-format`), as agents'
/// branches are `<task id>/<name>`.
pub fn check_name(what: &str, id: &str) -> Result<(), String> {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let fine = !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id.chars().all(allowed)
        && !id.starts_with(['.', '-'])
        && !id.ends_with('.')
        && !id.ends_with(".lock")
        && !id.contains("..");
    if fine {
        Ok(())
    } else {
        Err(format!(
            "{what} \"{id}\" can't be used: up to {MAX_ID_LEN} letters, digits, '.', '_' or '-', \
            not starting with '.' or '-'"
        ))
    }
}

/// How Plex's agents write commit messages: the user doesn't want Claude in their history.
pub const COMMIT_STYLE: &str = "Commit messages are one short sentence, with no Co-Authored-By \
    or other attribution trailers.";

/// How the lead and Dev agents are told to use `report_progress`.
pub const PROGRESS_STYLE: &str = "While you work, call the `report_progress` tool with one short \
    sentence on the part of the work you're on now (e.g. \"Adding the endpoint's tests\"): when \
    you start and each time you move on to the next part (a few times per task), not for every \
    file or command. Plex shows it under your row on the task's overview, where it says more \
    than the tool you're running.";

/// How Dev agents check their work: the repo's full check is slow, and several agents (and the
/// lead) running it over and over keeps every core busy.
pub const CHECK_STYLE: &str = "While you work, run only the tests for the code you changed (with \
    a time cap) plus the linter. Run the repo's full check (its CLAUDE.md says which) once at the \
    end, on your final commit, and say in your `write_summary` summary that it passed and on \
    which commit (short hash).";

/// What agent `name` of `task` is told to do (its first message points it here): its part
/// (`prompt`), where it works (`repo` folder name, `branch`), the other agents (name, repo
/// name, branch), and the task with its resources in `folder`.
pub fn brief(
    task: &Task,
    name: &str,
    repo: &str,
    branch: &str,
    prompt: &str,
    others: &[(String, String, String)],
    folder: &Path,
) -> String {
    let mut text = format!(
        "# Task {}: {} (Dev agent {name})\n\n\
        Written by Plex. You're Dev agent \"{name}\" of this task, working in repo {repo} on branch \
        `{branch}`, in a worktree of your own.\n\n## Your part\n\n{}\n",
        task.id,
        task.title,
        prompt.trim()
    );
    text.push_str(&format!("\n{CHECK_STYLE}\n\n{COMMIT_STYLE}\n"));
    if task.auto {
        text.push_str(
            "\nThis task runs in auto mode: the user didn't review the plan before you started. \
            When you need the user's decision, ask with the AskUserQuestion tool (it shows in \
            your terminal, and Plex shows that the task needs the user) rather than guessing.\n",
        );
    }
    if !others.is_empty() {
        text.push_str("\n## Other Dev agents on the task\n\n");
        for (other, repo, branch) in others {
            text.push_str(&format!("- {other}: repo {repo}, branch `{branch}`\n"));
        }
    }
    text.push_str(
        "\nWhen you're done (and when that changes), call the `write_summary` tool with a short \
        summary of your changes: what you changed, what's left or needs the user's attention. \
        Plex shows it on the task's overview. Write it as ",
    );
    text.push_str(crate::task_mcp::SUMMARY_STYLE);
    text.push('\n');
    text.push_str(&format!("\n{PROGRESS_STYLE}\n"));
    text.push_str(&format!(
        "\n## The task\n\n{}\n\nIts links, files and notes are in {}.\n",
        task.summary,
        folder.display()
    ));
    if !task.links.is_empty() {
        text.push_str("\nLinks:\n\n");
        for link in &task.links {
            text.push_str(&format!("- {link}\n"));
        }
    }
    text
}

/// What a new agent's brief adds when its branch starts from dependency `dep`'s `branch`;
/// `note` names other dependencies in the same repo.
pub fn base_note(dep: &str, branch: &str, note: &str) -> String {
    let mut text = format!(
        "\n## Builds on task {dep}\n\nThis task depends on task {dep}: your branch starts from \
        its branch `{branch}`, not the main branch, so its changes are already in your worktree. \
        Your PR is stacked on task {dep}'s (Plex sets that up), so it shows only your own changes.\n"
    );
    if !note.is_empty() {
        text.push_str(&format!("\n{note}\n"));
    }
    text
}

/// The brief sent to a dependent task's agent when the branch its PR is stacked on (`branch`, of
/// task `dep`) got commits its own branch doesn't have.
pub fn merge_base_brief(dep: &str, branch: &str) -> String {
    format!(
        "Task {dep}'s branch `{branch}`, which your branch builds on and your PR is stacked on, \
        has new commits. Merge `{branch}` into your branch (`git merge {branch}`), resolve any \
        conflicts keeping both sides' intent, run the tests, and commit. Don't rebase: your PR's \
        history stays as it is.\n"
    )
}

/// The brief sent to the agent of `branch` when merging `from` into it (Merge <base> up the
/// stack) conflicted: Plex aborted it, and goes on up the stack once `branch` has `from`.
pub fn merge_up_brief(from: &str, branch: &str) -> String {
    format!(
        "Plex is merging `{from}` up the stack of PRs your branch `{branch}` is in, and merging it \
        into your branch conflicts (Plex aborted that merge). Merge it yourself: `git merge \
        {from}`, resolve the conflicts keeping both sides' intent, run the tests, commit, and \
        push (`git push`, never forced). Don't rebase: your PR's history stays as it is. Plex \
        goes on up the stack once your branch has `{from}`.\n"
    )
}

/// The brief sent to the agent whose branch `branch` and `origin/<branch>` both have commits
/// the other lacks (Plex fast-forwards one only behind).
pub fn merge_origin_brief(branch: &str) -> String {
    format!(
        "Your branch `{branch}` and `origin/{branch}` both have commits the other lacks, so Plex \
        can't fast-forward it. Fetch (`git fetch origin`) and merge `origin/{branch}` into it \
        (`git merge origin/{branch}`), resolve any conflicts keeping both sides' intent, run the \
        tests, commit, and push (`git push`, never forced). Don't rebase.\n"
    )
}

/// The brief sent to a dependent task's agent once task `dep`'s PR (of `branch`) merged into
/// `base`: squashed, its commits aren't in `base`, so the PR would show them again.
pub fn rebase_brief(dep: &str, branch: &str, base: &str) -> String {
    format!(
        "Task {dep}'s PR (branch `{branch}`), which yours was stacked on, is merged into \
        `{base}`. Fetch (`git fetch origin`) and move your branch's own commits onto \
        `origin/{base}`: `git rebase --onto origin/{base} {branch}`. Resolve any conflicts, run the \
        tests, and push with `git push --force-with-lease`.\n"
    )
}

/// A brief for agent `name`, already started, to make more changes in its same worktree: as
/// `brief`, its part said to be follow-up work.
pub fn follow_up_brief(
    task: &Task,
    name: &str,
    repo: &str,
    branch: &str,
    prompt: &str,
    others: &[(String, String, String)],
    folder: &Path,
) -> String {
    let text = brief(task, name, repo, branch, prompt, others, folder);
    // The first "## Your part" is the heading `brief` wrote; the prompt comes after it.
    text.replacen(
        "## Your part\n\n",
        &format!(
            "## Your part: follow-up changes\n\nThese are follow-up changes to this task, made \
            in this same worktree on branch `{branch}`, on top of the work already there.\n\n"
        ),
        1,
    )
}

/// `name` (e.g. a repo's folder name) made into a valid agent name (`check_name`): characters
/// not allowed become `-`, cut to the longest allowed; `repo` when nothing usable is left.
pub fn safe_name_for(name: &str) -> String {
    let allowed = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    let mut name: String = name
        .chars()
        .map(|c| if allowed(c) { c } else { '-' })
        .collect();
    while name.contains("..") {
        name = name.replace("..", ".");
    }
    let mut name: String = name
        .trim_start_matches(['.', '-'])
        .chars()
        .take(MAX_ID_LEN)
        .collect();
    loop {
        let trimmed = name.trim_end_matches('.');
        let trimmed = trimmed.strip_suffix(".lock").unwrap_or(trimmed);
        if trimmed.len() == name.len() {
            break;
        }
        name = trimmed.to_string();
    }
    if check_name("Agent name", &name).is_ok() {
        name
    } else {
        "repo".to_string()
    }
}

/// The brief of a PR task's agent `name`, whose worktree has the PR's branch checked out: it
/// waits for its work (`follow_up_brief`) from the lead.
pub fn pr_brief(task: &Task, pr: &TaskPr, name: &str, repo: &str, folder: &Path) -> String {
    let part = format!(
        "This worktree has pull request #{} ({}) checked out, on branch `{}`: commit your \
        changes there, and pushing the branch updates the PR. Don't change anything yet: the \
        lead sends you the work to do on the PR (review comments to address, failing checks to \
        fix, what's left).",
        pr.number, pr.url, pr.branch
    );
    let part = match stack_part(task, pr) {
        Some(stack) => format!("{part}\n\n{stack}"),
        None => part,
    };
    brief(task, name, repo, &pr.branch, &part, &[], folder)
}

/// A stack's rules for its agents: a change made once, in the lowest PR it belongs in.
pub const STACK_ONCE: &str =
    "Never make the same change in two PRs: the PRs above get it by merges.";

/// A stack's rules for its agents: only committed work moves up.
pub const STACK_COMMIT: &str = "Commit your work: uncommitted changes don't reach the PRs above.";

/// A stack's rules for its agents: its history is only ever added to.
pub const STACK_MERGES_ONLY: &str = "Don't rebase or force-push this branch or any other of the \
    stack: merges only, normal pushes.";

// Where PR `pr` is in its stack among the task's PRs, and the stack's rules for its agent;
// `None` when it isn't in one.
fn stack_part(task: &Task, pr: &TaskPr) -> Option<String> {
    let stacks = pr_stacks(&task.prs);
    let stack = stacks.iter().find(|stack| stack.contains(&pr))?;
    let at = stack.iter().position(|p| *p == pr)?;
    let top = stack[stack.len() - 1];
    let mut text = format!(
        "### This PR is in a stack\n\nIt's #{}, {} of {} in a stack of PRs, bottom first:\n\n{}",
        pr.number,
        at + 1,
        stack.len(),
        stack_list(task, stack)
    );
    if at > 0 {
        let below = stack[at - 1];
        text.push_str(&format!(
            "\nIt's based on #{}'s branch `{}`, and its branch contains everything below it.",
            below.number, below.branch
        ));
    }
    text.push_str(
        "\n\nThe stack's rules:\n\n\
        - A change goes to the LOWEST PR it belongs in: if it belongs in a PR below this one \
        (e.g. a logic fix while this is the tests PR), don't make it here: tell the lead, whose \
        agent of that PR makes it. ",
    );
    text.push_str(STACK_ONCE);
    text.push_str(&format!(
        "\n- {STACK_COMMIT}\n\
        - After a PR below changes, Plex merges it up into the PRs above (the lead's \
        `propagate_stack`, or the user's \"Update the PRs above\"); a conflict there comes to you \
        to resolve and commit.\n\
        - {STACK_MERGES_ONLY}\n",
    ));
    if top == pr {
        text.push_str(
            "- This is the top PR: its worktree has the whole stack. Run the app and test the \
            whole feature here, and only once the PRs below have been merged up into it.\n",
        );
    } else {
        text.push_str(&format!(
            "- This worktree shows only this PR's layer and the ones below: never test the \
            whole feature here. That's done in the top PR's worktree (#{}, agent {}), once the \
            changes below are merged up.\n",
            top.number,
            stack_agent_name(task, top)
        ));
    }
    Some(text)
}

/// The name of the agent on PR `pr` of task `task`: the agent on its branch, else the one it
/// gets (`pr_agent_name`).
pub fn stack_agent_name(task: &Task, pr: &TaskPr) -> String {
    let agent = (task.agents.iter()).find(|a| a.repo == pr.local && a.branch == pr.branch);
    match agent {
        Some(agent) => agent.name.clone(),
        None => pr_agent_name(&task.prs, pr),
    }
}

/// A stack's PRs, bottom first, as a numbered Markdown list with each one's agent and branch.
pub fn stack_list(task: &Task, stack: &[&TaskPr]) -> String {
    let mut text = String::new();
    for (ix, pr) in stack.iter().enumerate() {
        let place = match ix {
            0 => " (bottom)".to_string(),
            ix if ix == stack.len() - 1 => " (top: has the whole stack)".to_string(),
            _ => String::new(),
        };
        text.push_str(&format!(
            "{}. #{}{place}: agent {}, branch `{}`\n",
            ix + 1,
            pr.number,
            stack_agent_name(task, pr),
            pr.branch
        ));
    }
    text
}

/// The name of the agent on pull request `pr` of `prs` (a task's): its repo's folder name, with
/// `-<number>` when another of `prs` is in the same repo.
pub fn pr_agent_name(prs: &[TaskPr], pr: &TaskPr) -> String {
    let name = safe_name_for(&crate::paths::folder_name(&pr.local));
    if prs.iter().filter(|other| other.local == pr.local).count() > 1 {
        safe_name_for(&format!("{name}-{}", pr.number))
    } else {
        name
    }
}

/// The stacks among `prs` (a task's), each bottom first: a PR whose `below` is the branch of
/// another in the same repo sits on it. Only stacks of two or more.
pub fn pr_stacks(prs: &[TaskPr]) -> Vec<Vec<&TaskPr>> {
    let below_of = |pr: &TaskPr| {
        let below = pr.below.as_deref()?;
        (prs.iter()).find(|other| other.local == pr.local && other.branch == below)
    };
    let mut stacks = Vec::new();
    for bottom in prs.iter().filter(|pr| below_of(pr).is_none()) {
        let mut stack = vec![bottom];
        while let Some(above) = prs.iter().find(|pr| {
            below_of(pr).is_some_and(|below| std::ptr::eq(below, stack[stack.len() - 1]))
                && !stack.iter().any(|seen| std::ptr::eq(*seen, *pr))
        }) {
            stack.push(above);
        }
        if stack.len() > 1 {
            stacks.push(stack);
        }
    }
    stacks
}

/// `prs` with each stack among them (`pr_stacks`) together, bottom first, where its first PR
/// was; the others as they were.
pub fn stacks_bottom_first(prs: &[TaskPr]) -> Vec<TaskPr> {
    let stacks = pr_stacks(prs);
    let mut ordered: Vec<TaskPr> = Vec::new();
    for pr in prs {
        let has = |list: &[TaskPr], pr: &TaskPr| list.iter().any(|p| p == pr);
        if has(&ordered, pr) {
            continue;
        }
        match stacks.iter().find(|stack| stack.contains(&pr)) {
            Some(stack) => ordered.extend(stack.iter().map(|p| (*p).clone())),
            None => ordered.push(pr.clone()),
        }
    }
    ordered
}

/// A stack's PRs (number, title), bottom first, as `#12 Logic → #13 Tests`; a PR without a
/// title as its number.
pub fn stack_order(prs: &[(u64, &str)]) -> String {
    let names: Vec<String> = (prs.iter())
        .map(|(number, title)| match title.trim() {
            "" => format!("#{number}"),
            title => format!("#{number} {title}"),
        })
        .collect();
    names.join(" → ")
}

/// `t-` and 4 random characters, not in `taken`.
fn new_id(taken: &[&str]) -> String {
    loop {
        let random = Uuid::new_v4().simple().to_string();
        let id = format!("t-{}", &random[..4]);
        if !taken.contains(&id.as_str()) {
            return id;
        }
    }
}

/// The summary's first line, cut to `MAX_TITLE_LEN` characters.
fn title_of(summary: &str) -> String {
    let line = summary.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= MAX_TITLE_LEN {
        return line.to_string();
    }
    let cut: String = line.chars().take(MAX_TITLE_LEN - 1).collect();
    format!("{}…", cut.trim_end())
}

/// Copies `files` into the folder `dir` (which exists). Returns the names they got there, and
/// why each one that wasn't copied wasn't. Only regular files up to `MAX_FILE_SIZE`: folders,
/// symlinks and devices are skipped. Names are kept, made safe (`safe_name`) and unique in `dir`.
/// Does IO.
pub fn copy_files(files: &[PathBuf], dir: &Path) -> (Vec<String>, Vec<String>) {
    let mut names = Vec::new();
    let mut problems = Vec::new();
    for file in files {
        // `symlink_metadata`, so a symlink is seen as one rather than followed.
        let meta = match std::fs::symlink_metadata(file) {
            Ok(meta) => meta,
            Err(err) => {
                problems.push(format!("Can't read {}: {err}", file.display()));
                continue;
            }
        };
        if !meta.is_file() {
            problems.push(format!("{} isn't a file; not added", file.display()));
            continue;
        }
        if meta.len() > MAX_FILE_SIZE {
            problems.push(format!(
                "{} is over {} MB; not added",
                file.display(),
                MAX_FILE_SIZE / 1024 / 1024
            ));
            continue;
        }
        let name = unique_name(&safe_name(file), dir);
        match std::fs::copy(file, dir.join(&name)) {
            Ok(_) => names.push(name),
            Err(err) => problems.push(format!("Can't copy {}: {err}", file.display())),
        }
    }
    (names, problems)
}

/// `path`'s file name as a plain file name: no control characters, not hidden (a leading `.`
/// would also hide it from Claude's file search), not empty.
fn safe_name(path: &Path) -> String {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name: String = name
        .chars()
        .map(|c| if c.is_control() { '_' } else { c })
        .collect();
    let name = name.trim_start_matches('.');
    if name.is_empty() {
        "file".to_string()
    } else {
        name.to_string()
    }
}

/// `name`, or `name-2`, `name-3`, ... (before the extension) when it's taken in `dir`; also
/// keeps clear of the `CLAUDE.md` Plex writes there.
fn unique_name(name: &str, dir: &Path) -> String {
    let taken = |name: &str| name == "CLAUDE.md" || dir.join(name).exists();
    if !taken(name) {
        return name.to_string();
    }
    let (stem, extension) = match name.rsplit_once('.') {
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| format!("{stem}-{n}{extension}"))
        .find(|name| !taken(name))
        .expect("some number is free")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stack::StackPart;

    #[test]
    fn made_tasks_are_todo_and_saved_ones_without_a_stage_started() {
        assert_eq!(
            Task::new("", "", "Fix", "", &[]).unwrap().stage,
            Stage::Todo
        );
        // Saved before stages existed: their lead had started.
        let old: Task = serde_json::from_str(r#"{"id": "A", "summary": "Fix"}"#).unwrap();
        assert_eq!(old.stage, Stage::Started);
        assert!(!serde_json::to_string(&old).unwrap().contains("stage"));
        let todo = Task {
            stage: Stage::Proposed,
            ..old
        };
        let json = serde_json::to_string(&todo).unwrap();
        assert!(json.contains(r#""stage":"proposed""#), "{json}");
    }

    #[test]
    fn only_started_unfinished_tasks_want_a_flow() {
        let started: Task = serde_json::from_str(r#"{"id": "A", "summary": "Fix"}"#).unwrap();
        assert!(started.wants_flow());
        let paused = Task {
            paused: true,
            ..started.clone()
        };
        assert!(paused.wants_flow());
        for task in [
            Task {
                stage: Stage::Todo,
                ..started.clone()
            },
            Task {
                stage: Stage::Proposed,
                ..started.clone()
            },
            Task {
                done: true,
                ..started.clone()
            },
            Task {
                archived: true,
                ..started.clone()
            },
        ] {
            assert!(!task.wants_flow(), "{task:?}");
        }
    }

    #[test]
    fn only_tasks_with_nothing_running_can_be_archived() {
        use TaskState::*;
        for state in [Finished, Proposed, Todo, Blocked] {
            assert!(can_archive(state), "{state:?}");
        }
        for state in [
            Paused, Planning, PlanReady, Working, NeedsYou, Waiting, Archived,
        ] {
            assert!(!can_archive(state), "{state:?}");
        }
    }

    #[test]
    fn archived_is_saved_only_when_set() {
        let task: Task = serde_json::from_str(r#"{"id": "A"}"#).unwrap();
        assert!(!task.archived);
        assert!(!serde_json::to_string(&task).unwrap().contains("archived"));
        let archived = Task {
            archived: true,
            ..task
        };
        let json = serde_json::to_string(&archived).unwrap();
        assert!(json.contains(r#""archived":true"#), "{json}");
        let back: Task = serde_json::from_str(&json).unwrap();
        assert!(back.archived);
    }

    #[test]
    fn unfinished_dependents_block_archiving() {
        let task = |id: &str, deps: &[&str]| Task {
            id: id.into(),
            depends_on: deps.iter().map(|d| d.to_string()).collect(),
            stage: Stage::Todo,
            ..Task::default()
        };
        let mut tasks = vec![task("A", &[]), task("B", &["A"]), task("C", &["B"])];
        assert_eq!(unfinished_dependents("A", &tasks), ["B", "C"]);
        // Done or archived ones don't wait anymore.
        tasks[1].done = true;
        tasks[2].archived = true;
        assert!(unfinished_dependents("A", &tasks).is_empty());
        assert!(unfinished_dependents("C", &tasks).is_empty());
    }

    #[test]
    fn new_task_from_the_form() {
        let task = Task::new(
            " PROJ-123 ",
            "",
            "\n  Add dark mode\nto the settings page\n",
            "https://jira/PROJ-123\n\n  https://figma/x  \n",
            &["PROJ-1"],
        )
        .unwrap();
        assert_eq!(task.id, "PROJ-123");
        assert_eq!(task.title, "Add dark mode");
        assert_eq!(task.summary, "Add dark mode\nto the settings page");
        assert_eq!(task.links, ["https://jira/PROJ-123", "https://figma/x"]);
        assert!(task.files.is_empty());

        // Generated ids follow the rules too.
        let task = Task::new("", "", "x", "", &[]).unwrap();
        assert!(
            task.id.starts_with("t-") && task.id.len() == 6,
            "{}",
            task.id
        );
        check_id(&task.id).unwrap();

        assert!(
            Task::new("", "", "  \n ", "", &[])
                .unwrap_err()
                .contains("summary")
        );
        assert!(
            Task::new("PROJ-1", "", "x", "", &["PROJ-1"])
                .unwrap_err()
                .contains("already")
        );
        assert!(Task::new("a b", "", "x", "", &[]).is_err());
    }

    #[test]
    fn title_is_typed_or_the_summary_first_line_and_edits_keep_the_rest() {
        let mut task = Task::new("A", "  Dark mode ", "Add it\nto settings", "", &[]).unwrap();
        assert_eq!(task.title, "Dark mode");
        task.lead = Some(Uuid::new_v4());
        task.edit("", "Light mode\neverywhere", "https://x\n")
            .unwrap();
        assert_eq!(task.title, "Light mode");
        assert_eq!(task.summary, "Light mode\neverywhere");
        assert_eq!(task.links, ["https://x"]);
        assert_eq!(task.id, "A");
        assert!(task.lead.is_some());
        // An empty summary is refused and changes nothing.
        assert!(task.edit("New", " ", "").is_err());
        assert_eq!(task.title, "Light mode");
    }

    #[test]
    fn brief_says_what_where_and_who_else() {
        let task = Task::new(
            "PROJ-1",
            "",
            "Add dark mode\nto settings",
            "https://jira/1",
            &[],
        )
        .unwrap();
        let others = [(
            "ui".to_string(),
            "todo-ui".to_string(),
            "PROJ-1/ui".to_string(),
        )];
        let text = brief(
            &task,
            "api",
            "todo-server",
            "PROJ-1/api",
            "  Add the endpoint\n",
            &others,
            Path::new("/t/PROJ-1"),
        );
        assert!(
            text.starts_with("# Task PROJ-1: Add dark mode (Dev agent api)\n"),
            "{text}"
        );
        assert!(
            text.contains("repo todo-server on branch `PROJ-1/api`"),
            "{text}"
        );
        assert!(
            text.contains("## Your part\n\nAdd the endpoint\n"),
            "{text}"
        );
        assert!(
            text.contains("- ui: repo todo-ui, branch `PROJ-1/ui`\n"),
            "{text}"
        );
        assert!(
            text.contains(
                "Add dark mode\nto settings\n\nIts links, files and notes are in /t/PROJ-1."
            ),
            "{text}"
        );
        assert!(text.ends_with("- https://jira/1\n"), "{text}");
        assert!(text.contains(COMMIT_STYLE), "{text}");
        assert!(text.contains(PROGRESS_STYLE), "{text}");
        assert!(text.contains(CHECK_STYLE), "{text}");
        let alone = brief(&task, "api", "r", "b", "p", &[], Path::new("/t"));
        assert!(!alone.contains("Other Dev agents"), "{alone}");
    }

    #[test]
    fn follow_up_brief_says_it_continues_in_the_same_worktree() {
        let task = Task::new("PROJ-1", "", "Add dark mode", "", &[]).unwrap();
        let text = follow_up_brief(
            &task,
            "api",
            "server",
            "PROJ-1/api",
            "Rename it\n## Your part\n",
            &[],
            Path::new("/t"),
        );
        assert!(
            text.contains(
                "## Your part: follow-up changes\n\nThese are follow-up changes to this task, \
                made in this same worktree on branch `PROJ-1/api`, on top of the work already \
                there."
            ),
            "{text}"
        );
        // Only Plex's heading changes, not one in the prompt.
        assert!(text.contains("Rename it\n## Your part\n"), "{text}");
        assert!(
            text.contains("Its links, files and notes are in /t."),
            "{text}"
        );
    }

    #[test]
    fn pr_tasks_keep_their_prs_and_older_ones_load() {
        let old: Task = serde_json::from_str(r#"{"id": "A", "summary": "Fix"}"#).unwrap();
        assert!(old.prs.is_empty());
        assert!(!serde_json::to_string(&old).unwrap().contains("pr"));
        let pr = TaskPr {
            repo: "me/plex".into(),
            number: 7,
            url: "https://github.com/me/plex/pull/7".into(),
            branch: "feat/login".into(),
            local: PathBuf::from("/r/plex"),
            below: None,
        };
        let task = Task {
            prs: vec![pr.clone()],
            ..old
        };
        let json = serde_json::to_string(&task).unwrap();
        assert!(json.contains(r#""prs":[{"#), "{json}");
        let back: Task = serde_json::from_str(&json).unwrap();
        assert_eq!(back.prs, std::slice::from_ref(&pr));

        // Saved before tasks had several: one `pr`, or `null`.
        let single = r#"{"id": "A", "pr": {"repo": "me/plex", "number": 7,
            "url": "https://github.com/me/plex/pull/7", "branch": "feat/login",
            "local": "/r/plex"}}"#;
        let back: Task = serde_json::from_str(single).unwrap();
        assert_eq!(back.prs, std::slice::from_ref(&pr));
        let null: Task = serde_json::from_str(r#"{"id": "A", "pr": null}"#).unwrap();
        assert!(null.prs.is_empty());

        let text = pr_brief(&task, &pr, "plex", "plex", Path::new("/t"));
        assert!(text.contains("repo plex on branch `feat/login`"), "{text}");
        assert!(
            text.contains("pull request #7 (https://github.com/me/plex/pull/7) checked out")
                && text.contains("pushing the branch updates the PR")
                && text.contains("the lead sends you the work to do"),
            "{text}"
        );
    }

    #[test]
    fn a_prs_below_is_saved_only_when_set_and_older_prs_load_without_it() {
        let old: TaskPr = serde_json::from_str(
            r#"{"repo": "me/plex", "number": 7, "branch": "b", "local": "/r/plex"}"#,
        )
        .unwrap();
        assert_eq!(old.below, None);
        assert!(!serde_json::to_string(&old).unwrap().contains("below"));
        let stacked = TaskPr {
            below: Some("a".into()),
            ..old
        };
        let json = serde_json::to_string(&stacked).unwrap();
        assert!(json.contains(r#""below":"a""#), "{json}");
        assert_eq!(serde_json::from_str::<TaskPr>(&json).unwrap(), stacked);
    }

    fn stacked(number: u64, local: &str, branch: &str, below: Option<&str>) -> TaskPr {
        TaskPr {
            repo: format!("me{local}"),
            number,
            url: format!("https://github.com/me/pull/{number}"),
            branch: branch.into(),
            local: PathBuf::from(local),
            below: below.map(String::from),
        }
    }

    fn numbers(stacks: Vec<Vec<&TaskPr>>) -> Vec<Vec<u64>> {
        (stacks.iter())
            .map(|stack| stack.iter().map(|pr| pr.number).collect())
            .collect()
    }

    #[test]
    fn pr_stacks_are_found_bottom_first_from_their_below_links() {
        let logic = stacked(12, "/r/ui", "logic", None);
        let tests = stacked(13, "/r/ui", "tests", Some("logic"));
        let docs = stacked(14, "/r/ui", "docs", Some("tests"));
        // A chain of 3, in any order of `prs`.
        for prs in [
            [logic.clone(), tests.clone(), docs.clone()],
            [docs.clone(), tests.clone(), logic.clone()],
            [tests.clone(), docs.clone(), logic.clone()],
        ] {
            assert_eq!(numbers(pr_stacks(&prs)), [vec![12, 13, 14]]);
            let ordered = stacks_bottom_first(&prs);
            let ordered: Vec<u64> = ordered.iter().map(|pr| pr.number).collect();
            assert_eq!(ordered, [12, 13, 14]);
        }
        // Two repos: a branch of the same name in another repo isn't below.
        let other = stacked(20, "/r/api", "logic", None);
        let other_top = stacked(21, "/r/api", "more", Some("logic"));
        let prs = [
            logic.clone(),
            other.clone(),
            tests.clone(),
            other_top.clone(),
        ];
        assert_eq!(numbers(pr_stacks(&prs)), [vec![12, 13], vec![20, 21]]);
        // A PR whose below isn't picked is on its own; so is one alone.
        let prs = [tests.clone(), docs.clone(), stacked(30, "/r/ui", "x", None)];
        assert_eq!(numbers(pr_stacks(&prs)), [vec![13, 14]]);
        let alone = [stacked(13, "/r/ui", "tests", Some("logic"))];
        assert!(pr_stacks(&alone).is_empty());
        assert_eq!(stacks_bottom_first(&alone), alone);
        // A cycle has no bottom: nothing.
        let cycle = [
            stacked(1, "/r/ui", "a", Some("b")),
            stacked(2, "/r/ui", "b", Some("a")),
        ];
        assert!(pr_stacks(&cycle).is_empty());
        // Others keep their place, a stack goes where its first PR was.
        let prs = [
            stacked(30, "/r/ui", "x", None),
            docs.clone(),
            logic.clone(),
            tests.clone(),
        ];
        let ordered = stacks_bottom_first(&prs);
        let ordered: Vec<u64> = ordered.iter().map(|pr| pr.number).collect();
        assert_eq!(ordered, [30, 12, 13, 14]);
    }

    #[test]
    fn a_stacks_order_reads_bottom_to_top() {
        assert_eq!(
            stack_order(&[(12, "Logic"), (13, " "), (14, "Docs")]),
            "#12 Logic → #13 → #14 Docs"
        );
    }

    #[test]
    fn a_stacked_pr_agents_brief_says_where_it_is_and_the_rules() {
        let prs = vec![
            stacked(12, "/r/ui", "logic", None),
            stacked(13, "/r/ui", "tests", Some("logic")),
            stacked(14, "/r/ui", "docs", Some("tests")),
        ];
        let task = Task {
            id: "pr-12".into(),
            prs: prs.clone(),
            ..Task::default()
        };
        let middle = pr_brief(&task, &prs[1], "ui-13", "ui", Path::new("/t"));
        for part in [
            "It's #13, 2 of 3 in a stack of PRs, bottom first",
            "1. #12 (bottom): agent ui-12, branch `logic`",
            "2. #13: agent ui-13, branch `tests`",
            "3. #14 (top: has the whole stack): agent ui-14, branch `docs`",
            "It's based on #12's branch `logic`, and its branch contains everything below it.",
            "A change goes to the LOWEST PR it belongs in",
            "Never make the same change in two PRs",
            "Commit your work: uncommitted changes don't reach the PRs above.",
            "Don't rebase or force-push",
            "never test the whole feature here. That's done in the top PR's worktree (#14, \
            agent ui-14)",
        ] {
            assert!(middle.contains(part), "{part}\n\n{middle}");
        }
        let top = pr_brief(&task, &prs[2], "ui-14", "ui", Path::new("/t"));
        assert!(top.contains("This is the top PR"), "{top}");
        assert!(top.contains("It's #14, 3 of 3"), "{top}");
        // Not stacked: as before, no stack part.
        let single = Task {
            prs: vec![prs[0].clone()],
            ..task
        };
        let alone = pr_brief(&single, &prs[0], "ui", "ui", Path::new("/t"));
        assert!(!alone.contains("stack"), "{alone}");
    }

    #[test]
    fn pr_agents_are_named_after_their_repo_numbered_when_it_has_several() {
        let pr = |number: u64, local: &str| TaskPr {
            number,
            local: PathBuf::from(local),
            ..TaskPr::default()
        };
        let prs = [pr(7, "/r/ui"), pr(9, "/r/api"), pr(12, "/r/ui")];
        assert_eq!(pr_agent_name(&prs, &prs[0]), "ui-7");
        assert_eq!(pr_agent_name(&prs, &prs[1]), "api");
        assert_eq!(pr_agent_name(&prs, &prs[2]), "ui-12");
    }

    #[test]
    fn folder_names_are_made_valid_agent_names() {
        assert_eq!(safe_name_for("plex"), "plex");
        assert_eq!(safe_name_for("my repo (old)"), "my-repo--old-");
        assert_eq!(safe_name_for(".dotfiles"), "dotfiles");
        assert_eq!(safe_name_for("-x..y."), "x.y");
        assert_eq!(safe_name_for("a.lock"), "a");
        assert_eq!(safe_name_for("ü"), "repo");
        assert_eq!(safe_name_for(""), "repo");
        let long = safe_name_for(&"a".repeat(50));
        assert_eq!(long.len(), MAX_ID_LEN);
        for name in [
            "my repo (old)",
            ".dotfiles",
            "-x..y.",
            "a.lock",
            "x.lock.",
            "ü",
        ] {
            check_name("Agent name", &safe_name_for(name)).unwrap();
        }
    }

    #[test]
    fn id_rules() {
        for id in ["PROJ-123", "t-k3f9", "fix_login.v2", "a"] {
            check_id(id).unwrap();
        }
        let long = "a".repeat(MAX_ID_LEN + 1);
        for id in [
            "", "-x", ".x", "x.", "x.lock", "a..b", "a/b", "a b", "ü", "a:b", &long,
        ] {
            assert!(check_id(id).is_err(), "{id:?}");
        }
    }

    #[test]
    fn title_is_the_first_line_cut_short() {
        assert_eq!(title_of("Fix login\nmore"), "Fix login");
        let long = "word ".repeat(30);
        let title = title_of(&long);
        assert_eq!(title.chars().count(), MAX_TITLE_LEN);
        assert!(title.ends_with("word…"), "{title}");
    }

    #[test]
    fn copies_regular_files_under_safe_unique_names() {
        let tmp = std::env::temp_dir().join(format!("plex-task-files-{}", Uuid::new_v4()));
        let (from, to) = (tmp.join("from"), tmp.join("to"));
        std::fs::create_dir_all(from.join("folder")).unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(from.join("spec.md"), "spec").unwrap();
        std::fs::write(from.join(".env"), "secret-looking").unwrap();
        std::fs::write(from.join("CLAUDE.md"), "theirs").unwrap();
        std::fs::write(to.join("spec.md"), "already there").unwrap();
        std::os::unix::fs::symlink(from.join("spec.md"), from.join("link.md")).unwrap();
        let files = [
            from.join("spec.md"),
            from.join(".env"),
            from.join("CLAUDE.md"),
            from.join("folder"),
            from.join("link.md"),
            from.join("gone.md"),
        ];
        let (names, problems) = copy_files(&files, &to);
        assert_eq!(names, ["spec-2.md", "env", "CLAUDE-2.md"]);
        assert_eq!(
            std::fs::read_to_string(to.join("spec-2.md")).unwrap(),
            "spec"
        );
        assert_eq!(
            std::fs::read_to_string(to.join("spec.md")).unwrap(),
            "already there"
        );
        assert!(!to.join("CLAUDE.md").exists());
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("folder") && problems[0].contains("isn't a file"));
        assert!(problems[1].contains("link.md") && problems[1].contains("isn't a file"));
        assert!(problems[2].contains("gone.md"));
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn unsafe_names_are_cleaned() {
        assert_eq!(safe_name(Path::new("/x/a\nb.txt")), "a_b.txt");
        assert_eq!(safe_name(Path::new("/x/...")), "file");
        assert_eq!(safe_name(Path::new("/")), "file");
    }

    fn todo(id: &str, deps: &[&str]) -> Task {
        Task {
            id: id.into(),
            stage: Stage::Todo,
            depends_on: deps.iter().map(|dep| dep.to_string()).collect(),
            ..Task::default()
        }
    }

    #[test]
    fn agents_base_is_saved_and_old_agents_load_without_one() {
        let old: TaskAgent = serde_json::from_str(r#"{"name": "dev", "branch": "t/dev"}"#).unwrap();
        assert_eq!((old.base.clone(), old.chain_linked), (None, false));
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("base") && !json.contains("chain_linked"),
            "{json}"
        );
        let agent = TaskAgent {
            base: Some(AgentBase {
                task: "api".into(),
                branch: "api/server".into(),
            }),
            chain_linked: true,
            ..old
        };
        let json = serde_json::to_string(&agent).unwrap();
        assert!(
            json.contains(r#""base":{"task":"api","branch":"api/server"}"#)
                && json.contains(r#""chain_linked":true"#),
            "{json}"
        );
        assert_eq!(serde_json::from_str::<TaskAgent>(&json).unwrap(), agent);
    }

    #[test]
    fn an_agents_base_agent_is_the_dependencys_with_its_branch_in_its_repo() {
        let agent = |name: &str, repo: &str, branch: &str, base: Option<(&str, &str)>| TaskAgent {
            name: name.into(),
            repo: PathBuf::from(repo),
            branch: branch.into(),
            base: base.map(|(task, branch)| AgentBase {
                task: task.into(),
                branch: branch.into(),
            }),
            ..TaskAgent::default()
        };
        let mut a = todo("a", &[]);
        a.agents = vec![
            agent("ui", "/r/ui", "a/dev", None),
            agent("dev", "/r/server", "a/dev", None),
        ];
        let tasks = [a];
        let b = agent("dev", "/r/server", "b/dev", Some(("a", "a/dev")));
        assert_eq!(base_agent(&tasks, &b).map(|a| &a.name[..]), Some("dev"));
        // Not stacked, a branch no agent of it has, a task not there: none.
        assert!(base_agent(&tasks, &agent("x", "/r/server", "x", None)).is_none());
        let other = agent("dev", "/r/server", "b/dev", Some(("a", "a/gone")));
        assert!(base_agent(&tasks, &other).is_none());
        let gone = agent("dev", "/r/server", "b/dev", Some(("gone", "a/dev")));
        assert!(base_agent(&tasks, &gone).is_none());
    }

    #[test]
    fn pr_chain_goes_down_the_bases_bottom_first() {
        let agent = |name: &str, repo: &str, branch: &str, base: Option<(&str, &str)>| TaskAgent {
            name: name.into(),
            repo: PathBuf::from(repo),
            branch: branch.into(),
            worktree: PathBuf::from(format!("/w/{branch}")),
            base: base.map(|(task, branch)| AgentBase {
                task: task.into(),
                branch: branch.into(),
            }),
            ..TaskAgent::default()
        };
        let mut a = todo("a", &[]);
        a.agents = vec![
            agent("ui", "/r/ui", "a/ui", None),
            agent("dev", "/r/server", "a/dev", None),
        ];
        // A split into two layers (the empty one skipped): its parts are in the chain.
        let mut stack = Stack::new("main", "a/dev");
        stack.parts.truncate(2);
        stack.parts[0].pr = Some(4);
        stack.parts[1].empty = true;
        stack.parts.push(StackPart {
            name: "Docs".into(),
            branch: "a/dev-docs".into(),
            ..StackPart::default()
        });
        a.agents[1].stack = Some(stack);
        let mut b = todo("b", &["a"]);
        b.agents = vec![agent("dev", "/r/server", "b/dev", Some(("a", "a/dev")))];
        let mut c = todo("c", &["b"]);
        c.agents = vec![agent("dev", "/r/server", "c/dev", Some(("b", "b/dev")))];
        let tasks = [a, b, c];
        let branches = |chain: Vec<ChainPr>| {
            (chain.into_iter())
                .map(|pr| format!("{} {} {}", pr.task, pr.layer, pr.branch))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            branches(pr_chain(&tasks, "c", "dev")),
            [
                "a Logic a/dev-core",
                "a Docs a/dev-docs",
                "b  b/dev",
                "c  c/dev"
            ]
        );
        let chain = pr_chain(&tasks, "b", "dev");
        assert_eq!(
            (chain[0].pr, &chain[0].worktree, chain.len()),
            (Some(4), &PathBuf::from("/w/a/dev"), 3)
        );
        assert_eq!(branches(pr_chain(&tasks, "a", "ui")), ["a  a/ui"]);
        assert!(pr_chain(&tasks, "x", "dev").is_empty());
        // A base naming a branch no dependency agent has (its task deleted): just its own.
        let mut lone = tasks[2].clone();
        lone.agents[0].base.as_mut().unwrap().task = "gone".into();
        assert_eq!(branches(pr_chain(&[lone], "c", "dev")), ["c  c/dev"]);
        // A loop in an odd saved file ends.
        let mut x = todo("x", &[]);
        x.agents = vec![agent("dev", "/r", "x/dev", Some(("x", "x/dev")))];
        assert_eq!(pr_chain(&[x], "x", "dev").len(), 1);
    }

    #[test]
    fn follow_up_briefs_name_the_branches() {
        let merge = merge_base_brief("api", "api/server");
        assert!(merge.contains("`git merge api/server`"), "{merge}");
        let rebase = rebase_brief("api", "api/server", "main");
        assert!(
            rebase.contains("`git rebase --onto origin/main api/server`"),
            "{rebase}"
        );
    }

    #[test]
    fn base_note_says_where_the_branch_starts() {
        let text = base_note("api", "api/server", "");
        assert!(
            text.contains("## Builds on task api")
                && text.contains("starts from its branch `api/server`, not the main branch"),
            "{text}"
        );
        assert!(base_note("api", "b", "Merge x.").ends_with("\nMerge x.\n"));
    }

    #[test]
    fn dependencies_must_exist_and_not_loop() {
        let tasks = [todo("a", &[]), todo("b", &["a"]), todo("c", &["b"])];
        let deps = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        check_depends_on("c", &deps(&["a", "b"]), &tasks).unwrap();
        check_depends_on("new", &deps(&["c"]), &tasks).unwrap();
        assert!(
            check_depends_on("a", &deps(&["a"]), &tasks)
                .unwrap_err()
                .contains("itself")
        );
        assert!(
            check_depends_on("a", &deps(&["zz"]), &tasks)
                .unwrap_err()
                .contains("no task zz")
        );
        // a ← b ← c: a can't wait on c, directly or through b.
        assert!(
            check_depends_on("a", &deps(&["c"]), &tasks)
                .unwrap_err()
                .contains("chain")
        );
        assert!(check_depends_on("a", &deps(&["b"]), &tasks).is_err());
        check_depends_on("a", &[], &tasks).unwrap();
    }

    #[test]
    fn blocked_while_a_dependency_is_not_done() {
        let mut tasks = vec![todo("a", &[]), todo("b", &["a", "gone"])];
        assert!(is_blocked(&tasks[1], &tasks));
        assert_eq!(waiting_on(&tasks[1], &tasks), ["a"]);
        // The lead said it's done, or it's finished: no longer waited on.
        tasks[0].lead_done = true;
        assert!(!is_blocked(&tasks[1], &tasks));
        tasks[0].lead_done = false;
        tasks[0].done = true;
        assert!(!is_blocked(&tasks[1], &tasks));
        // Only a task to do is blocked: a started one goes on.
        tasks[0].done = false;
        tasks[1].stage = Stage::Started;
        assert!(!is_blocked(&tasks[1], &tasks));
        assert!(!is_blocked(&tasks[0], &tasks));
    }

    #[test]
    fn a_proposed_task_with_dependencies_is_not_blocked() {
        let tasks = vec![
            todo("a", &[]),
            Task {
                stage: Stage::Proposed,
                ..todo("b", &["a"])
            },
        ];
        assert!(!is_blocked(&tasks[1], &tasks));
        assert_eq!(waiting_on(&tasks[1], &tasks), ["a"]);
    }

    #[test]
    fn a_todo_task_joins_the_chain_of_a_started_or_queued_dependency() {
        let started = Task {
            stage: Stage::Started,
            ..todo("s", &[])
        };
        let queued = Task {
            chained: true,
            ..todo("q", &[])
        };
        let mut tasks = vec![started, queued, todo("t", &[]), todo("b", &["s"])];
        assert!(joins_chain(&tasks[3], &tasks));
        tasks[3].depends_on = vec!["q".into()];
        assert!(joins_chain(&tasks[3], &tasks));
        // A to-do one not queued isn't running: nothing to join.
        tasks[3].depends_on = vec!["t".into()];
        assert!(!joins_chain(&tasks[3], &tasks));
        // Nor a started one whose lead said done.
        tasks[3].depends_on = vec!["s".into()];
        tasks[0].lead_done = true;
        assert!(!joins_chain(&tasks[3], &tasks));
        tasks[0].lead_done = false;
        // A proposed one waits on it, but isn't queued until accepted.
        tasks[3].stage = Stage::Proposed;
        assert!(waits_on_running(&tasks[3], &tasks));
        assert!(!joins_chain(&tasks[3], &tasks));
        tasks[3].stage = Stage::Todo;
        tasks[3].archived = true;
        assert!(!joins_chain(&tasks[3], &tasks));
    }

    #[test]
    fn chain_targets_list_chains_last_tasks_first_without_cycles() {
        let done = Task {
            done: true,
            ..todo("done", &[])
        };
        let archived = Task {
            archived: true,
            ..todo("old", &[])
        };
        let tasks = vec![
            todo("solo", &[]),
            todo("a", &[]),
            todo("b", &["a"]),
            todo("x", &["b"]),
            todo("me", &["solo"]),
            todo("after", &["me"]),
            done,
            archived,
            todo("c", &["done"]),
        ];
        let ids = |id: &str| -> Vec<String> {
            chain_targets(id, &tasks)
                .iter()
                .map(|task| task.id.clone())
                .collect()
        };
        // x and c end their chains (c's dependency is done but it's in a chain); then the
        // rest. Not itself, what it depends on already, done or archived ones, nor "after",
        // which waits on it.
        assert_eq!(ids("me"), ["x", "c", "a", "b"]);
        assert!(ids("nope").is_empty());
    }

    #[test]
    fn a_queued_note_names_what_it_runs_after() {
        assert_eq!(queued_note(&["a", "b"]), "queued: runs after a, b");
        assert_eq!(queued_note(&[]), "queued");
    }

    #[test]
    fn chains_list_dependencies_first_and_dependents() {
        let tasks = [
            todo("a", &[]),
            todo("b", &["a"]),
            todo("c", &["b", "a"]),
            todo("d", &["c"]),
            todo("x", &[]),
        ];
        assert_eq!(chain("c", &tasks), ["a", "b", "c"]);
        assert_eq!(chain("x", &tasks), ["x"]);
        assert_eq!(dependents("a", &tasks), ["b", "c", "d"]);
        assert!(dependents("d", &tasks).is_empty());
        // A cycle in an odd saved file ends.
        let looped = [todo("a", &["b"]), todo("b", &["a"])];
        assert_eq!(chain("a", &looped).len(), 2);
    }

    #[test]
    fn linked_chains_hold_the_whole_graph_dependencies_first() {
        // a ← b ← d, a ← c ← d (a diamond), and e on its own.
        let tasks = [
            todo("d", &["c", "b"]),
            todo("c", &["a"]),
            todo("e", &[]),
            todo("b", &["a"]),
            todo("a", &[]),
        ];
        // The same chain from any task of it: dependencies first, ties in `tasks` order.
        for id in ["a", "b", "c", "d"] {
            assert_eq!(linked_chain(id, &tasks), ["a", "c", "b", "d"], "from {id}");
        }
        assert_eq!(linked_chain("e", &tasks), ["e"]);
        assert!(linked_chain("gone", &tasks).is_empty());
        // Siblings through a shared dependency are in it too; a deleted dependency isn't.
        let tasks = [todo("a", &[]), todo("b", &["a", "gone"]), todo("c", &["a"])];
        assert_eq!(linked_chain("c", &tasks), ["a", "b", "c"]);
        // A cycle in an odd saved file ends.
        let looped = [todo("x", &["y"]), todo("y", &["x"]), todo("z", &["y"])];
        assert_eq!(linked_chain("z", &looped), ["x", "y", "z"]);
    }

    #[test]
    fn dependencies_are_saved_and_older_files_load() {
        let task = Task {
            lead_done: true,
            chained: true,
            ..todo("b", &["a"])
        };
        let json = serde_json::to_string(&task).unwrap();
        assert!(
            json.contains(r#""depends_on":["a"]"#)
                && json.contains(r#""lead_done":true"#)
                && json.contains(r#""chained":true"#),
            "{json}"
        );
        let back: Task = serde_json::from_str(&json).unwrap();
        assert_eq!(back, task);
        // Saved before dependencies: none, and nothing written for them.
        let old: Task = serde_json::from_str(r#"{"id": "A", "summary": "Fix"}"#).unwrap();
        assert!(old.depends_on.is_empty() && !old.lead_done && !old.chained);
        let json = serde_json::to_string(&old).unwrap();
        assert!(
            !json.contains("depends_on")
                && !json.contains("lead_done")
                && !json.contains("chained"),
            "{json}"
        );
    }
}
