//! Canvas mode's next-step ports: on the node of a task's flow that waits on the user, the
//! steps it can take from there, the suggested one first (`ports`). Pure, no gpui: the
//! workspace gathers the `Facts`, `canvas_view.rs` draws and runs them.

use std::path::PathBuf;

use crate::agent_hook::Status;
use crate::canvas::Item;
use crate::pr_actions;
use crate::task::{Task, TaskState};
use crate::task_view::{Answer, TaskAction};

/// What a task's flow is at, as the ports go by it.
pub struct Facts<'a> {
    pub task: &'a Task,
    pub state: TaskState,
    // The chain it's in can be finished at once (`TaskAction::of`'s).
    pub chain_finishes: bool,
    // Its lead's Claude is done with its turn.
    pub lead_done: bool,
    // What its lead's Claude is doing, as its hooks last said (`None`: not open or not said).
    pub lead_status: Option<Status>,
    // The first Claude of it that needs the user: an agent's, else its lead's.
    pub asking: Option<Asking>,
    pub agents: Vec<AgentFacts>,
    // Review comments on its agents' worktrees not sent yet.
    pub comments: usize,
    // Its Task diff's node, when in its flow: it's being reviewed.
    pub diff: Option<Item>,
    // It has a walkthrough (else "Walk me through" generates one).
    pub walkthrough: bool,
    // "Keep worktrees" was picked after its PRs merged: nothing more to suggest.
    pub kept: bool,
}

/// A lead or agent asking the user something, or for a permission.
pub struct Asking {
    // Its node.
    pub item: Item,
    // Where its Claude runs.
    pub dir: PathBuf,
    pub name: String,
    // Its question's options (label, description) as the canvas answers them in place
    // (`task_view::answerable`); `None` for a permission, or a question it can't answer there.
    pub options: Option<Vec<(String, String)>>,
    // It asks for a permission, not a question.
    pub permission: bool,
    // Its Claude waits at a prompt before its session starts (`Live::startup`).
    pub startup: bool,
    // What it asks, in a line (its live line), when it said.
    pub line: Option<String>,
}

/// One of a task's agents.
pub struct AgentFacts {
    pub name: String,
    pub worktree: PathBuf,
    // Its repo's folder and branch: its PR node's, once made.
    pub repo: PathBuf,
    pub branch: String,
    // What its Claude is doing, as its hooks last said.
    pub status: Option<Status>,
    // Its PR, once it has one.
    pub pr: Option<PrFacts>,
    // The PR step it needs (`pr_actions::offered`): create it, its stack's, link them.
    pub pr_action: Option<pr_actions::Action>,
}

/// An agent's PR.
#[derive(Clone, Debug, PartialEq)]
pub struct PrFacts {
    pub repo: PathBuf,
    pub branch: String,
    pub number: u64,
    pub url: String,
    // OPEN, CLOSED or MERGED.
    pub state: String,
    pub base: String,
    // Its node is on the canvas.
    pub shown: bool,
    // The base its stack (or it alone) lacks commits of, and that update's plan key.
    pub behind: Option<(String, String)>,
}

/// What a port does once picked.
#[derive(Clone, Debug, PartialEq)]
pub enum PortAct {
    Task(TaskAction),
    RunPlan,
    // Text ports: sent to the lead's Claude.
    AskLead,
    EditPlan,
    DiscardPlan,
    PlanAgain,
    PlanAgainNote,
    // Typed into the Claude in this folder (`Workspace::answer_claude`).
    Answer(PathBuf, Answer),
    // A text port: a free answer to the question (with this many options) of that Claude.
    TypeAnswer(PathBuf, usize),
    OpenClaude(Item),
    ReviewChanges,
    WalkMeThrough,
    // Each agent's PR step, in its worktree.
    CreatePr(Vec<(PathBuf, pr_actions::Action)>),
    SendComments,
    // A text port: sent to the agent in this worktree (a re-run, a rework).
    AskAgent(PathBuf),
    // A PR, by the worktree it's checked out in.
    Merge(PathBuf, PrFacts),
    // Merge its base up its stack (`stack_updates`' plan key), after a confirm.
    UpdateFromBase(String),
    RequestReview(String),
    ClosePr(PathBuf, PrFacts),
    Reopen(PathBuf, PrFacts),
    KeepWorktrees,
}

/// Where a port sits in its column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortKind {
    // The step to take: first, in the accent color; Enter runs it.
    Suggested,
    Normal,
    // Off the suggested path: under a small "or", smaller.
    Alternative,
}

/// A node a port would add to the flow, drawn as a ghost while it's hovered.
#[derive(Clone, Debug, PartialEq)]
pub enum Ghost {
    Lead,
    Agent(String),
    TaskDiff,
    Pr(PathBuf, String),
}

impl Ghost {
    /// Its stand-in item (not on the canvas) for `Canvas::preview`, and its name.
    pub fn item(&self, task: &str) -> (Item, String) {
        match self {
            Ghost::Lead => (
                Item::Lead {
                    task: task.to_string(),
                },
                "Lead".into(),
            ),
            Ghost::Agent(name) => (
                Item::Agent {
                    worktree: PathBuf::from(format!("ghost:{task}/{name}")),
                },
                format!("Agent · {name}"),
            ),
            Ghost::TaskDiff => (Item::Panel { id: usize::MAX }, "Task diff".into()),
            Ghost::Pr(repo, branch) => (
                Item::Pr {
                    repo: repo.clone(),
                    branch: branch.clone(),
                },
                format!("PR · {branch}"),
            ),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Port {
    pub title: String,
    // What it does, in a line: "starts 2 agents in worktrees".
    pub what: Option<String>,
    pub kind: PortKind,
    // Picking it loses work (worktrees removed, the work not on main): red.
    pub loses_work: bool,
    // An answer to what a Claude asks: amber.
    pub question: bool,
    // A text port: its box's placeholder; its text goes with the act.
    pub input: Option<&'static str>,
    pub act: PortAct,
    pub ghosts: Vec<Ghost>,
}

impl Port {
    fn new(title: impl Into<String>, kind: PortKind, act: PortAct) -> Self {
        Port {
            title: title.into(),
            what: None,
            kind,
            loses_work: false,
            question: false,
            input: None,
            act,
            ghosts: Vec::new(),
        }
    }

    fn what(mut self, what: impl Into<String>) -> Self {
        self.what = Some(what.into());
        self
    }

    fn input(mut self, placeholder: &'static str) -> Self {
        self.input = Some(placeholder);
        self
    }

    fn ghosts(mut self, ghosts: Vec<Ghost>) -> Self {
        self.ghosts = ghosts;
        self
    }

    fn question(mut self) -> Self {
        self.question = true;
        self
    }

    fn loses_work(mut self) -> Self {
        self.loses_work = true;
        self
    }
}

/// The node waiting on the user, the label over its ports and the ports, suggested first and
/// alternatives last.
#[derive(Clone, Debug, PartialEq)]
pub struct Ports {
    pub node: Item,
    pub label: String,
    pub ports: Vec<Port>,
}

impl Ports {
    /// The one Enter runs.
    pub fn suggested(&self) -> Option<&Port> {
        (self.ports.iter()).find(|port| port.kind == PortKind::Suggested)
    }
}

/// What task `facts.task`'s flow waits on the user for: a set of ports per waiting node (an
/// open or closed PR, a done agent without a PR, the Task diff), empty while nothing does (its
/// lead or agents working, or it's finished: its flow folds back into its node). Exactly one
/// port across them is `Suggested` (`suggested`): the first set's by the order they come in
/// (a question, open PRs, all merged, closed PRs, the task-wide set, done agents); the other
/// sets' would-be suggested ones are `Normal`, drawn as any other port, so Enter and Follow
/// never have two to pick from.
pub fn ports(facts: &Facts) -> Vec<Ports> {
    let mut sets = sets(facts);
    let mut suggested = false;
    for set in &mut sets {
        for port in &mut set.ports {
            if port.kind == PortKind::Suggested {
                if suggested {
                    port.kind = PortKind::Normal;
                }
                suggested = true;
            }
        }
        set.ports = sorted(std::mem::take(&mut set.ports));
    }
    sets
}

/// The set holding the task's suggested port (`ports`' one), and that port.
pub fn suggested(sets: &[Ports]) -> Option<(&Ports, &Port)> {
    (sets.iter()).find_map(|set| Some((set, set.suggested()?)))
}

/// `ports`' sets, each with its own suggested port, in the order they'd keep it.
fn sets(facts: &Facts) -> Vec<Ports> {
    use PortKind::*;
    let task = facts.task;
    let task_item = Item::Task {
        id: task.id.clone(),
    };
    let lead = Item::Lead {
        task: task.id.clone(),
    };
    if facts.state == TaskState::Finished || facts.state == TaskState::Archived {
        return Vec::new();
    }
    if let Some(asking) = &facts.asking {
        return vec![asked(asking)];
    }
    let offered = TaskAction::of(task, facts.state, facts.chain_finishes);
    let offers = |action| offered.contains(&action);
    match facts.state {
        TaskState::Proposed => {
            let mut ports = vec![
                Port::new("Accept", Suggested, PortAct::Task(TaskAction::Accept))
                    .what("makes it a task to do"),
            ];
            if offers(TaskAction::Edit) {
                ports.push(Port::new("Edit", Normal, PortAct::Task(TaskAction::Edit)));
            }
            ports.push(Port::new(
                "Discard task",
                Alternative,
                PortAct::Task(TaskAction::Discard),
            ));
            return vec![Ports {
                node: task_item,
                label: "Proposed — what now?".into(),
                ports,
            }];
        }
        // Queued by Run chain: starting it would run it before its dependencies are done, so
        // no next step is suggested; its actions stay in its menu.
        TaskState::Todo | TaskState::Blocked if task.chained => return Vec::new(),
        TaskState::Todo | TaskState::Blocked => {
            let mut ports = Vec::new();
            for action in offered {
                let port = match action {
                    TaskAction::Start => Port::new("Start", Suggested, PortAct::Task(action))
                        .what("lead plans, you approve")
                        .ghosts(vec![Ghost::Lead]),
                    TaskAction::Run => Port::new("Run on auto", Normal, PortAct::Task(action))
                        .what("plan + build, no stops")
                        .ghosts(vec![Ghost::Lead]),
                    TaskAction::RunChain => Port::new("Run chain", Normal, PortAct::Task(action))
                        .what("runs the tasks it depends on first"),
                    TaskAction::StopChain => Port::new("Stop chain", Normal, PortAct::Task(action))
                        .what("stops waiting on its dependencies"),
                    TaskAction::Edit => Port::new("Edit", Normal, PortAct::Task(action)),
                    TaskAction::Delete => {
                        Port::new("Discard task", Alternative, PortAct::Task(action))
                    }
                    _ => continue,
                };
                ports.push(port);
            }
            return vec![Ports {
                node: task_item,
                label: "To do — what now?".into(),
                ports,
            }];
        }
        _ => {}
    }
    if let Some(plan) = task.plan.as_ref().filter(|_| !task.auto) {
        let n = plan.agents.len();
        let agents = if n == 1 { "agent" } else { "agents" };
        let ghosts = (plan.agents.iter())
            .map(|agent| Ghost::Agent(agent.name.clone()))
            .collect();
        return vec![Ports {
            node: lead,
            label: "Plan ready — what now?".into(),
            ports: vec![
                Port::new("Run plan", Suggested, PortAct::RunPlan)
                    .what(format!("starts {n} {agents} in worktrees"))
                    .ghosts(ghosts),
                Port::new("Ask lead to change…", Normal, PortAct::AskLead)
                    .input("What should change?"),
                Port::new("Edit plan", Normal, PortAct::EditPlan).what("in the Task panel"),
                Port::new("Discard plan", Alternative, PortAct::DiscardPlan),
            ],
        }];
    }
    // Its lead stopped without a plan (or it was discarded): plan again.
    let planning = facts.state == TaskState::Planning || facts.state == TaskState::Waiting;
    if planning && task.agents.is_empty() && facts.lead_done {
        return vec![Ports {
            node: lead,
            label: "No plan — what now?".into(),
            ports: vec![
                Port::new("Plan again", Suggested, PortAct::PlanAgain)
                    .what("same task, fresh plan"),
                Port::new("Plan again with a note…", Normal, PortAct::PlanAgainNote)
                    .input("What should the lead know?"),
            ],
        }];
    }
    if facts.state != TaskState::Waiting || facts.agents.is_empty() {
        return Vec::new();
    }
    agents_done(facts)
}

/// Its agents done (the task waits on the user): a set per open PR, the task's finish once
/// they're all merged, a set per closed PR, the task-wide set (on its Task diff's node, else
/// with the last done agent's) and a set per other done agent without a PR.
fn agents_done(facts: &Facts) -> Vec<Ports> {
    use PortKind::*;
    let prs: Vec<(&AgentFacts, &PrFacts)> = (facts.agents.iter())
        .filter_map(|agent| Some((agent, agent.pr.as_ref()?)))
        .collect();
    let node_of = |agent: &AgentFacts, pr: &PrFacts| match pr.shown {
        true => Item::Pr {
            repo: pr.repo.clone(),
            branch: pr.branch.clone(),
        },
        false => Item::Agent {
            worktree: agent.worktree.clone(),
        },
    };
    let mut sets = Vec::new();
    for (agent, pr) in prs.iter().filter(|(_, pr)| pr.state == "OPEN") {
        let base = if pr.base.is_empty() {
            "its base"
        } else {
            &pr.base
        };
        // Behind its base: update it first, merging is still there.
        let update = (pr.behind.as_ref()).map(|(behind, key)| {
            Port::new(
                crate::stack_update::update_title(behind),
                Suggested,
                PortAct::UpdateFromBase(key.clone()),
            )
            .what(format!("it's behind {behind}: merge it in, push"))
        });
        let merge_kind = if update.is_some() { Normal } else { Suggested };
        sets.push(Ports {
            node: node_of(agent, pr),
            label: match &pr.behind {
                Some((behind, _)) => format!("PR #{} behind {behind} — what now?", pr.number),
                None => format!("PR #{} open — what now?", pr.number),
            },
            ports: update
                .into_iter()
                .chain([
                    Port::new(
                        "Merge",
                        merge_kind,
                        PortAct::Merge(agent.worktree.clone(), (*pr).clone()),
                    )
                    .what(format!("squash into {base}")),
                    Port::new(
                        "Request review",
                        Normal,
                        PortAct::RequestReview(pr.url.clone()),
                    )
                    .what("pick reviewers on GitHub"),
                    Port::new(
                        "Close PR",
                        Alternative,
                        PortAct::ClosePr(agent.worktree.clone(), (*pr).clone()),
                    ),
                ])
                .collect(),
        });
    }
    let all_have_prs = prs.len() == facts.agents.len();
    if all_have_prs && prs.iter().all(|(_, pr)| pr.state == "MERGED") {
        if facts.kept {
            return Vec::new();
        }
        let Some((agent, pr)) = prs.last() else {
            return Vec::new();
        };
        return vec![Ports {
            node: node_of(agent, pr),
            label: "All merged — what now?".into(),
            ports: vec![
                Port::new("Finish task", Suggested, PortAct::Task(TaskAction::Finish))
                    .what("removes its worktrees: the work is on main"),
                Port::new("Keep worktrees", Alternative, PortAct::KeepWorktrees),
            ],
        }];
    }
    let closed: Vec<_> = prs.iter().filter(|(_, pr)| pr.state == "CLOSED").collect();
    for (ix, (agent, pr)) in closed.iter().enumerate() {
        let mut ports = vec![
            Port::new(
                "Reopen PR",
                Suggested,
                PortAct::Reopen(agent.worktree.clone(), (*pr).clone()),
            )
            .what("back to ready to merge"),
            Port::new(
                format!("Ask {} to rework…", agent.name),
                Normal,
                PortAct::AskAgent(agent.worktree.clone()),
            )
            .input("What should change?"),
        ];
        // Task-wide: once, on the first closed PR.
        if ix == 0 {
            ports.push(
                Port::new(
                    "Finish anyway",
                    Alternative,
                    PortAct::Task(TaskAction::Finish),
                )
                .what("removes its worktrees: the work isn't on main")
                .loses_work(),
            );
        }
        sets.push(Ports {
            node: node_of(agent, pr),
            label: format!("PR #{} closed — what now?", pr.number),
            ports,
        });
    }
    // Done without a PR yet: look at the changes, or make the PRs.
    let done: Vec<&AgentFacts> = (facts.agents.iter())
        .filter(|agent| agent.pr.is_none())
        .collect();
    let creates: Vec<(PathBuf, pr_actions::Action)> = (facts.agents.iter())
        .filter_map(|agent| Some((agent.worktree.clone(), agent.pr_action?)))
        .collect();
    let pr_ghost = |agent: &AgentFacts| Ghost::Pr(agent.repo.clone(), agent.branch.clone());
    // Each done agent's own: its PR alone (when the task-wide Create PR isn't the same one)
    // and a re-run.
    let own = |agent: &AgentFacts| {
        let mut ports = Vec::new();
        if let Some(action) = agent.pr_action.filter(|_| creates.len() > 1) {
            ports.push(
                Port::new(
                    "Create PR",
                    Suggested,
                    PortAct::CreatePr(vec![(agent.worktree.clone(), action)]),
                )
                .what("just this agent's: pushes, writes the description")
                .ghosts(vec![pr_ghost(agent)]),
            );
        }
        ports.push(
            Port::new(
                format!("Re-run {}…", agent.name),
                Alternative,
                PortAct::AskAgent(agent.worktree.clone()),
            )
            .input("What should it do again?"),
        );
        ports
    };
    // Task-wide: once, on the Task diff's node, else with the last done agent's own.
    let create = |kind| {
        let n = creates.len();
        let (title, what) = match n {
            1 => (
                "Create PR".to_string(),
                "pushes, writes the description".into(),
            ),
            n => (format!("Create {n} PRs"), format!("one per agent: {n}")),
        };
        let ghosts = (facts.agents.iter())
            .filter(|agent| agent.pr.is_none() && agent.pr_action.is_some())
            .map(pr_ghost)
            .collect();
        Port::new(title, kind, PortAct::CreatePr(creates.clone()))
            .what(what)
            .ghosts(ghosts)
    };
    let walk = Port::new(
        if facts.walkthrough {
            "Walkthrough"
        } else {
            "Walk me through"
        },
        Normal,
        PortAct::WalkMeThrough,
    )
    .what("a step-by-step tour of the changes");
    let mut agent_sets = Vec::new();
    match &facts.diff {
        // Reviewed: while some agent has no PR, or comments wait to be sent.
        Some(diff) if !done.is_empty() || facts.comments > 0 => {
            let n = facts.comments;
            let label = match n {
                0 => "Reviewed — what now?".to_string(),
                1 => "1 comment — what now?".to_string(),
                n => format!("{n} comments — what now?"),
            };
            let mut ports = Vec::new();
            if n > 0 {
                let title = match n {
                    1 => "Send 1 comment to its agent".to_string(),
                    n => format!("Send {n} comments to their agents"),
                };
                ports.push(
                    Port::new(title, Suggested, PortAct::SendComments)
                        .what("they fix, the diff updates"),
                );
            }
            if !creates.is_empty() {
                ports.push(create(if n > 0 { Normal } else { Suggested }));
            }
            ports.push(walk);
            sets.push(Ports {
                node: diff.clone(),
                label,
                ports,
            });
            for agent in &done {
                agent_sets.push(Ports {
                    node: Item::Agent {
                        worktree: agent.worktree.clone(),
                    },
                    label: format!("{} done — what now?", agent.name),
                    ports: own(agent),
                });
            }
        }
        Some(_) => {}
        None => {
            if let Some((last, others)) = done.split_last() {
                let mut ports = vec![
                    Port::new("Review changes", Suggested, PortAct::ReviewChanges)
                        .what("every agent's diff, comment inline")
                        .ghosts(vec![Ghost::TaskDiff]),
                ];
                if !creates.is_empty() {
                    ports.push(create(Normal).what("skips the review"));
                }
                ports.push(walk);
                ports.extend(own(last));
                sets.push(Ports {
                    node: Item::Agent {
                        worktree: last.worktree.clone(),
                    },
                    label: "Work done — what now?".into(),
                    ports,
                });
                for agent in others {
                    agent_sets.push(Ports {
                        node: Item::Agent {
                            worktree: agent.worktree.clone(),
                        },
                        label: format!("{} done — what now?", agent.name),
                        ports: own(agent),
                    });
                }
            }
        }
    }
    sets.extend(agent_sets);
    sets
}

/// The ports answering what `asking` asks: its question's options and a free answer, or Allow
/// / Deny for a permission.
fn asked(asking: &Asking) -> Ports {
    use PortKind::*;
    let dir = &asking.dir;
    let answer = |answer| PortAct::Answer(dir.clone(), answer);
    let (label, ports) = match (&asking.options, asking.permission) {
        (_, true) => (
            format!("{} needs permission", asking.name),
            vec![
                Port::new("Allow", Suggested, answer(Answer::Allow)).question(),
                Port::new("Deny", Normal, answer(Answer::Deny)).question(),
            ],
        ),
        (Some(options), false) => {
            let mut ports: Vec<Port> = (options.iter().enumerate())
                .map(|(ix, (label, description))| {
                    let kind = if ix == 0 { Suggested } else { Normal };
                    let port = Port::new(label.clone(), kind, answer(Answer::Option(ix)));
                    match description.is_empty() {
                        true => port.question(),
                        false => port.what(description.clone()).question(),
                    }
                })
                .collect();
            ports.push(
                Port::new(
                    "Type an answer…",
                    Normal,
                    PortAct::TypeAnswer(dir.clone(), options.len()),
                )
                .input("Your answer")
                .question(),
            );
            (format!("{} asks", asking.name), ports)
        }
        // Before its session starts (e.g. allowing a folder's imports): only its terminal can.
        (None, false) if asking.startup => (
            format!("{} waits to start", asking.name),
            vec![
                Port::new(
                    "Answer in its Claude",
                    Suggested,
                    PortAct::OpenClaude(asking.item.clone()),
                )
                .what("it asks something before it starts")
                .question(),
            ],
        ),
        // Several questions, or picking several: its own terminal answers them.
        (None, false) => (
            format!("{} asks", asking.name),
            vec![
                Port::new(
                    "Answer in its Claude",
                    Suggested,
                    PortAct::OpenClaude(asking.item.clone()),
                )
                .what("several questions, or picking several")
                .question(),
            ],
        ),
    };
    Ports {
        node: asking.item.clone(),
        label,
        ports,
    }
}

/// `ports` with the suggested one first and the alternatives last, keeping their order.
fn sorted(mut ports: Vec<Port>) -> Vec<Port> {
    ports.sort_by_key(|port| match port.kind {
        PortKind::Suggested => 0,
        PortKind::Normal => 1,
        PortKind::Alternative => 2,
    });
    ports
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::task::{Stage, TaskAgent};
    use crate::task_mcp::{Plan, PlanAgent};

    pub(crate) fn todo() -> Task {
        Task {
            id: "t".into(),
            title: "T".into(),
            stage: Stage::Todo,
            ..Task::default()
        }
    }

    pub(crate) fn started(agents: usize) -> Task {
        Task {
            stage: Stage::Started,
            agents: (0..agents)
                .map(|ix| TaskAgent {
                    name: format!("a{ix}"),
                    worktree: PathBuf::from(format!("/wt/a{ix}")),
                    ..TaskAgent::default()
                })
                .collect(),
            ..todo()
        }
    }

    pub(crate) fn facts(task: &Task, state: TaskState) -> Facts<'_> {
        Facts {
            task,
            state,
            chain_finishes: false,
            lead_done: false,
            lead_status: None,
            asking: None,
            agents: (task.agents.iter())
                .map(|agent| AgentFacts {
                    name: agent.name.clone(),
                    worktree: agent.worktree.clone(),
                    repo: "/repo".into(),
                    branch: format!("t/{}", agent.name),
                    status: None,
                    pr: None,
                    pr_action: Some(pr_actions::Action::CreatePr),
                })
                .collect(),
            comments: 0,
            diff: None,
            walkthrough: false,
            kept: false,
        }
    }

    /// The one set `ports` gives.
    fn one(facts: &Facts) -> Ports {
        let mut sets = ports(facts);
        assert_eq!(sets.len(), 1, "{sets:#?}");
        sets.remove(0)
    }

    fn titles(ports: &Ports) -> Vec<&str> {
        ports.ports.iter().map(|port| port.title.as_str()).collect()
    }

    pub(crate) fn pr(state: &str) -> PrFacts {
        PrFacts {
            repo: "/repo".into(),
            branch: "t/a0".into(),
            number: 7,
            url: "https://github.com/me/repo/pull/7".into(),
            state: state.into(),
            base: "main".into(),
            shown: true,
            behind: None,
        }
    }

    #[test]
    fn a_task_to_do_suggests_start_on_its_node() {
        let task = todo();
        let ports = one(&facts(&task, TaskState::Todo));
        assert_eq!(ports.node, Item::Task { id: "t".into() });
        assert_eq!(ports.label, "To do — what now?");
        assert_eq!(
            titles(&ports),
            ["Start", "Run on auto", "Edit", "Discard task"]
        );
        assert_eq!(
            ports.suggested().unwrap().act,
            PortAct::Task(TaskAction::Start)
        );
        assert_eq!(ports.ports[0].ghosts, [Ghost::Lead]);
        assert_eq!(ports.ports[3].kind, PortKind::Alternative);
        assert_eq!(ports.ports[3].act, PortAct::Task(TaskAction::Delete));
        // Blocked: what `TaskAction::of` offers, Run chain too.
        let ports = one(&facts(&task, TaskState::Blocked));
        assert!(titles(&ports).contains(&"Run chain"));
    }

    #[test]
    fn a_task_queued_by_run_chain_gets_no_ports() {
        let mut task = todo();
        task.depends_on = vec!["a".into()];
        task.chained = true;
        assert!(ports(&facts(&task, TaskState::Todo)).is_empty());
        assert!(ports(&facts(&task, TaskState::Blocked)).is_empty());
        // Not queued: its ports as before.
        task.chained = false;
        for state in [TaskState::Todo, TaskState::Blocked] {
            let sets = ports(&facts(&task, state));
            assert_eq!(
                suggested(&sets).unwrap().1.act,
                PortAct::Task(TaskAction::Start)
            );
        }
    }

    #[test]
    fn a_ready_plan_suggests_running_it_on_the_lead_node() {
        let mut task = started(0);
        task.plan = Some(Plan {
            agents: ["api", "web"]
                .map(|name| PlanAgent {
                    name: name.into(),
                    ..PlanAgent::default()
                })
                .to_vec(),
            note: String::new(),
        });
        let ports = one(&facts(&task, TaskState::PlanReady));
        assert_eq!(ports.node, Item::Lead { task: "t".into() });
        assert_eq!(ports.label, "Plan ready — what now?");
        assert_eq!(
            titles(&ports),
            [
                "Run plan",
                "Ask lead to change…",
                "Edit plan",
                "Discard plan"
            ]
        );
        let run = &ports.ports[0];
        assert_eq!(run.what.as_deref(), Some("starts 2 agents in worktrees"));
        assert_eq!(
            run.ghosts,
            [Ghost::Agent("api".into()), Ghost::Agent("web".into())]
        );
        assert_eq!(ports.ports[1].input, Some("What should change?"));
        assert_eq!(ports.ports[3].kind, PortKind::Alternative);
        // On auto, it starts by itself.
        task.auto = true;
        assert!(super::ports(&facts(&task, TaskState::PlanReady)).is_empty());
    }

    #[test]
    fn a_lead_done_without_a_plan_offers_planning_again() {
        let task = started(0);
        let mut f = facts(&task, TaskState::Planning);
        assert!(ports(&f).is_empty());
        f.lead_done = true;
        let ports = one(&f);
        assert_eq!(ports.node, Item::Lead { task: "t".into() });
        assert_eq!(titles(&ports), ["Plan again", "Plan again with a note…"]);
        assert!(ports.ports[1].input.is_some());
    }

    #[test]
    fn an_agents_question_is_answered_from_its_ports() {
        let task = started(1);
        let mut f = facts(&task, TaskState::NeedsYou);
        let agent = Item::Agent {
            worktree: "/wt/a0".into(),
        };
        f.asking = Some(Asking {
            item: agent.clone(),
            dir: "/wt/a0".into(),
            name: "a0".into(),
            options: Some(vec![
                ("Make it injectable".into(), "tests run instantly".into()),
                ("Keep real waits".into(), String::new()),
            ]),
            permission: false,
            startup: false,
            line: None,
        });
        let ports = one(&f);
        assert_eq!(ports.node, agent);
        assert_eq!(ports.label, "a0 asks");
        assert_eq!(
            titles(&ports),
            ["Make it injectable", "Keep real waits", "Type an answer…"]
        );
        assert!(ports.ports.iter().all(|port| port.question));
        assert_eq!(
            ports.ports[1].act,
            PortAct::Answer("/wt/a0".into(), Answer::Option(1))
        );
        assert_eq!(ports.ports[0].what.as_deref(), Some("tests run instantly"));
        assert_eq!(ports.ports[2].act, PortAct::TypeAnswer("/wt/a0".into(), 2));
        assert_eq!(ports.ports[2].input, Some("Your answer"));

        // A permission: Allow / Deny.
        let asking = f.asking.as_mut().unwrap();
        (asking.options, asking.permission) = (None, true);
        let ports = one(&f);
        assert_eq!(titles(&ports), ["Allow", "Deny"]);
        assert_eq!(
            ports.ports[0].act,
            PortAct::Answer("/wt/a0".into(), Answer::Allow)
        );

        // Waiting at a prompt before its session starts: only its Claude answers it.
        let asking = f.asking.as_mut().unwrap();
        (asking.permission, asking.startup) = (false, true);
        let ports = one(&f);
        assert_eq!(ports.label, "a0 waits to start");
        assert_eq!(titles(&ports), ["Answer in its Claude"]);
        assert_eq!(ports.ports[0].act, PortAct::OpenClaude(agent.clone()));
        assert_eq!(ports.ports[0].kind, PortKind::Suggested);
    }

    fn agent(name: &str) -> Item {
        Item::Agent {
            worktree: format!("/wt/{name}").into(),
        }
    }

    /// How many ports of all `sets` are suggested.
    fn suggested_count(sets: &[Ports]) -> usize {
        (sets.iter().flat_map(|set| &set.ports))
            .filter(|port| port.kind == PortKind::Suggested)
            .count()
    }

    #[test]
    fn agents_done_suggest_reviewing_their_changes() {
        let task = started(1);
        let ports = one(&facts(&task, TaskState::Waiting));
        assert_eq!(ports.node, agent("a0"));
        assert_eq!(ports.label, "Work done — what now?");
        assert_eq!(
            titles(&ports),
            [
                "Review changes",
                "Create PR",
                "Walk me through",
                "Re-run a0…"
            ]
        );
        assert_eq!(ports.ports[0].ghosts, [Ghost::TaskDiff]);
        assert_eq!(ports.ports[1].ghosts.len(), 1);
        assert_eq!(ports.ports[3].kind, PortKind::Alternative);
        assert_eq!(ports.ports[3].act, PortAct::AskAgent("/wt/a0".into()));
    }

    #[test]
    fn each_done_agent_gets_its_own_ports_one_suggested_across_them() {
        let task = started(2);
        let sets = ports(&facts(&task, TaskState::Waiting));
        assert_eq!(sets.len(), 2);
        // The task-wide ports with the last agent's own, suggested.
        let (last, first) = (&sets[0], &sets[1]);
        assert_eq!(last.node, agent("a1"));
        assert_eq!(last.label, "Work done — what now?");
        assert_eq!(
            titles(last),
            [
                "Review changes",
                "Create 2 PRs",
                "Walk me through",
                "Create PR",
                "Re-run a1…"
            ]
        );
        assert_eq!(last.ports[1].ghosts.len(), 2);
        assert_eq!(
            last.ports[3].act,
            PortAct::CreatePr(vec![("/wt/a1".into(), pr_actions::Action::CreatePr)])
        );
        assert_eq!(last.ports[3].ghosts.len(), 1);
        // The other's own: its PR alone, its re-run; nothing suggested there.
        assert_eq!(first.node, agent("a0"));
        assert_eq!(first.label, "a0 done — what now?");
        assert_eq!(titles(first), ["Create PR", "Re-run a0…"]);
        assert_eq!(first.ports[0].kind, PortKind::Normal);
        assert_eq!(suggested_count(&sets), 1);
        let (set, port) = suggested(&sets).unwrap();
        assert_eq!(
            (&set.node, &port.act),
            (&agent("a1"), &PortAct::ReviewChanges)
        );
    }

    #[test]
    fn a_review_suggests_sending_its_comments_else_creating_the_pr() {
        let task = started(1);
        let diff = Item::Panel { id: 3 };
        let mut f = facts(&task, TaskState::Waiting);
        f.diff = Some(diff.clone());
        let sets = ports(&f);
        assert_eq!(sets.len(), 2);
        let reviewed = &sets[0];
        assert_eq!(reviewed.node, diff);
        assert_eq!(reviewed.label, "Reviewed — what now?");
        assert_eq!(titles(reviewed), ["Create PR", "Walk me through"]);
        assert_eq!(reviewed.ports[0].kind, PortKind::Suggested);
        // Its agent keeps its re-run on its own node.
        assert_eq!(sets[1].node, agent("a0"));
        assert_eq!(titles(&sets[1]), ["Re-run a0…"]);
        f.comments = 2;
        let sets = ports(&f);
        let commented = &sets[0];
        assert_eq!(commented.label, "2 comments — what now?");
        assert_eq!(commented.ports[0].title, "Send 2 comments to their agents");
        assert_eq!(commented.suggested().unwrap().act, PortAct::SendComments);
        assert_eq!(commented.ports[1].kind, PortKind::Normal);
        assert_eq!(suggested_count(&sets), 1);
    }

    #[test]
    fn each_open_pr_gets_its_own_merge() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Waiting);
        for (ix, agent) in f.agents.iter_mut().enumerate() {
            agent.pr = Some(PrFacts {
                branch: format!("t/a{ix}"),
                number: 7 + ix as u64,
                ..pr("OPEN")
            });
            agent.pr_action = None;
        }
        let sets = ports(&f);
        assert_eq!(sets.len(), 2);
        for (ix, set) in sets.iter().enumerate() {
            let branch = format!("t/a{ix}");
            assert_eq!(
                set.node,
                Item::Pr {
                    repo: "/repo".into(),
                    branch: branch.clone()
                }
            );
            assert_eq!(set.label, format!("PR #{} open — what now?", 7 + ix));
            assert_eq!(titles(set), ["Merge", "Request review", "Close PR"]);
            let PortAct::Merge(worktree, pr) = &set.ports[0].act else {
                panic!("{:?}", set.ports[0].act);
            };
            assert_eq!(
                (worktree, &pr.branch),
                (&PathBuf::from(format!("/wt/a{ix}")), &branch)
            );
        }
        // The first one's Merge is the suggested one.
        assert_eq!(sets[0].ports[0].kind, PortKind::Suggested);
        assert_eq!(sets[1].ports[0].kind, PortKind::Normal);
        assert_eq!(suggested_count(&sets), 1);
    }

    #[test]
    fn a_closed_and_an_open_pr_each_get_theirs_and_a_done_agent_its_own() {
        let task = started(3);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].pr = Some(pr("CLOSED"));
        f.agents[1].pr = Some(PrFacts {
            branch: "t/a1".into(),
            number: 8,
            ..pr("OPEN")
        });
        let sets = ports(&f);
        let labels: Vec<&str> = sets.iter().map(|set| set.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "PR #8 open — what now?",
                "PR #7 closed — what now?",
                "Work done — what now?"
            ]
        );
        // The open PR keeps the suggestion, as before.
        assert_eq!(suggested(&sets).unwrap().1.title, "Merge");
        assert_eq!(suggested_count(&sets), 1);
        assert_eq!(
            titles(&sets[1]),
            ["Reopen PR", "Ask a0 to rework…", "Finish anyway"]
        );
        assert_eq!(sets[2].node, agent("a2"));
    }

    #[test]
    fn an_open_pr_suggests_merging_then_finishing() {
        let task = started(1);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].pr = Some(pr("OPEN"));
        f.agents[0].pr_action = None;
        let open = one(&f);
        assert_eq!(
            open.node,
            Item::Pr {
                repo: "/repo".into(),
                branch: "t/a0".into()
            }
        );
        assert_eq!(open.label, "PR #7 open — what now?");
        assert_eq!(titles(&open), ["Merge", "Request review", "Close PR"]);
        assert_eq!(open.ports[0].what.as_deref(), Some("squash into main"));
        assert_eq!(
            open.ports[0].act,
            PortAct::Merge("/wt/a0".into(), pr("OPEN"))
        );
        // Behind main: updating it is suggested first, Merge still there.
        f.agents[0].pr.as_mut().unwrap().behind = Some(("main".into(), "key".into()));
        let behind = one(&f);
        assert_eq!(behind.label, "PR #7 behind main — what now?");
        assert_eq!(
            titles(&behind),
            ["Update from main", "Merge", "Request review", "Close PR"]
        );
        assert_eq!(behind.ports[0].kind, PortKind::Suggested);
        assert_eq!(behind.ports[0].act, PortAct::UpdateFromBase("key".into()));
        assert_eq!(behind.ports[1].kind, PortKind::Normal);
        f.agents[0].pr.as_mut().unwrap().behind = None;
        // Its node not shown: on its agent's.
        f.agents[0].pr.as_mut().unwrap().shown = false;
        assert_eq!(
            one(&f).node,
            Item::Agent {
                worktree: "/wt/a0".into()
            }
        );

        f.agents[0].pr = Some(pr("MERGED"));
        let merged = one(&f);
        assert_eq!(merged.label, "All merged — what now?");
        assert_eq!(titles(&merged), ["Finish task", "Keep worktrees"]);
        assert_eq!(merged.ports[0].act, PortAct::Task(TaskAction::Finish));
        assert!(!merged.ports[0].loses_work);
        f.kept = true;
        assert!(ports(&f).is_empty());
    }

    #[test]
    fn a_closed_pr_offers_reopening_or_finishing_anyway_losing_the_work() {
        let task = started(1);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].pr = Some(pr("CLOSED"));
        let closed = one(&f);
        assert_eq!(closed.label, "PR #7 closed — what now?");
        assert_eq!(
            titles(&closed),
            ["Reopen PR", "Ask a0 to rework…", "Finish anyway"]
        );
        let anyway = &closed.ports[2];
        assert!(anyway.loses_work && anyway.kind == PortKind::Alternative);
        assert!(closed.ports[1].input.is_some());
    }

    #[test]
    fn nothing_waits_while_it_works_or_once_finished() {
        let task = started(1);
        for state in [TaskState::Working, TaskState::Paused, TaskState::Finished] {
            assert!(ports(&facts(&task, state)).is_empty(), "{state:?}");
        }
        let task = todo();
        let mut f = facts(&task, TaskState::Finished);
        f.lead_done = true;
        assert!(ports(&f).is_empty());
    }
}
