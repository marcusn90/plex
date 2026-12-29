//! `plex --mcp`: the MCP server (stdio, JSON-RPC 2.0) Claude Code runs for a task's lead and
//! agents and for the workspace Claude. Its tools only exchange files with Plex: a lead's in the
//! task's folder (`$PLEX_TASK`), where `propose_plan` writes `plan.json` and `task_status` reads
//! the `status.json` Plex writes (agents' status and summaries), `notify_user` writes `notice.json`, `propose_walkthrough`
//! `walkthrough.json` and `propagate_stack` `propagate.json`; `write_summary` (lead and agents, `$PLEX_AGENT` naming an
//! agent) writes into `summaries/` and `report_progress` (lead and agents) into `progress/`; the
//! workspace Claude's in the workspace's folder
//! (`$PLEX_WORKSPACE`), where `propose_task` writes one file per task into `proposals/`,
//! checking the tasks it depends on against the `tasks.json` Plex writes, and its other tools
//! (proposing a chain, updating, accepting, discarding, starting, opening tasks) write a request
//! into `requests/` and wait for Plex's answer in `replies/`. No gpui.

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// First argument that runs the binary as the MCP server instead of the app.
pub const MCP_ARG: &str = "--mcp";
/// Environment variable naming the task's folder, set in a lead's MCP config.
pub const TASK_VAR: &str = "PLEX_TASK";
/// Environment variable naming a task's agent, set (with `TASK_VAR`) in its MCP config.
pub const AGENT_VAR: &str = "PLEX_AGENT";
/// Folder in the task's folder with the summaries the lead and agents wrote, until Plex reads
/// them.
pub const SUMMARIES_DIR: &str = "summaries";
/// Folder in the task's folder with the progress notes the lead and agents wrote last
/// (`report_progress`), one file each.
pub const PROGRESS_DIR: &str = "progress";
/// Environment variable naming the workspace's own folder, set in the workspace Claude's.
pub const WORKSPACE_VAR: &str = "PLEX_WORKSPACE";
/// Folder in the workspace's own folder with the tasks proposed, until Plex reads them.
pub const PROPOSALS_DIR: &str = "proposals";
/// Folder in the workspace's own folder with the workspace Claude's requests (`Request`), until
/// Plex takes them.
pub const REQUESTS_DIR: &str = "requests";
/// Folder in the workspace's own folder with Plex's replies to the requests, named as they are,
/// until the MCP server reads them.
pub const REPLIES_DIR: &str = "replies";
/// How long a workspace tool waits for Plex's reply.
pub const REPLY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);
/// The workspace's tasks (id, title, summary, stage, state) as Plex last saw them, in its own folder, so
/// `propose_task` can check the tasks a proposal depends on.
pub const TASKS_FILE: &str = "tasks.json";
/// The server's name in Claude Code: its tools are `mcp__plex__<tool>`.
pub const SERVER: &str = "plex";
/// The plan the lead proposed last, until Plex reads (and removes) it.
pub const PLAN_FILE: &str = "plan.json";
/// The task's agents as Plex last saw them.
pub const STATUS_FILE: &str = "status.json";
/// What the lead last told the user (`notify_user`), until Plex reads (and removes) it.
pub const NOTICE_FILE: &str = "notice.json";
/// The walkthrough the lead proposed last, until Plex reads (and removes) it.
pub const WALKTHROUGH_FILE: &str = "walkthrough.json";
/// Folder in the task's folder with the lead's messages to its agents (`message_agent`), one
/// file each, until Plex sends them.
pub const MESSAGES_DIR: &str = "messages";
/// The lead's ask to carry its PR stacks' lower changes up (`propagate_stack`), until Plex reads
/// (and removes) it.
pub const PROPAGATE_FILE: &str = "propagate.json";
/// Longest walkthrough step, in lines: the few lines that shape the flow, not whole hunks.
pub const MAX_STEP_LINES: u32 = 20;
/// How a walkthrough is laid out: for the tool's description, the prompt generating one and
/// the lead's `CLAUDE.md`.
pub const WALKTHROUGH_STYLE: &str = "Start with an overview of the flows the change makes or \
    alters, in prose with no code (a step without `file` and `lines`): e.g. \"a new endpoint \
    in service A parses params x and y, builds a request to service B; B handles it by …, \
    responds with fields …; A then does … and returns … to the client\". Then go through each \
    flow in the order the code runs (route → handler → request to the other service → its \
    handler → response mapping → reply), across repos, not in diff order; unchanged code a \
    flow passes through can be a step too. Each step shows only the few lines that shape the \
    flow (a signature, the key call or branch, where a request or response is built), at most \
    20, never a whole hunk, with a short explanation (a few sentences of Markdown). Skip \
    routine changes (one more field, plumbing, imports, renames, tests) unless they matter to \
    the flow: Plex lists the changes no step shows.";
/// Tools the lead may use without asking.
pub const LEAD_TOOLS: [&str; 9] = [
    "mcp__plex__propose_plan",
    "mcp__plex__withdraw_plan",
    "mcp__plex__message_agent",
    "mcp__plex__propose_walkthrough",
    "mcp__plex__task_status",
    "mcp__plex__write_summary",
    "mcp__plex__report_progress",
    "mcp__plex__notify_user",
    "mcp__plex__propagate_stack",
];
/// Tools a task's agent may use without asking.
pub const AGENT_TOOLS: [&str; 2] = ["mcp__plex__write_summary", "mcp__plex__report_progress"];
/// Tools the workspace Claude may use without asking.
pub const WORKSPACE_TOOLS: [&str; 8] = [
    "mcp__plex__propose_task",
    "mcp__plex__propose_tasks",
    "mcp__plex__update_task",
    "mcp__plex__accept_tasks",
    "mcp__plex__discard_tasks",
    "mcp__plex__start_tasks",
    "mcp__plex__run_chain",
    "mcp__plex__open_task",
];

/// Whom the server serves: a task's lead (the task's folder), one of its agents (the task's
/// folder, the agent's name) or the workspace Claude (the workspace's own folder).
#[derive(Clone, Debug, PartialEq)]
pub enum Scope {
    Task(PathBuf),
    Agent(PathBuf, String),
    Workspace(PathBuf),
}

/// Who wrote a summary: the task's lead, or the agent with that name.
#[derive(Clone, Debug, PartialEq)]
pub enum Author {
    Lead,
    Agent(String),
}

/// What the lead or an agent said it's doing (`report_progress`), and when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Progress {
    // One short line (`agent_hook::clean`).
    pub note: String,
    // Milliseconds since the Unix epoch.
    pub time: u64,
}

/// What the lead tells the user through Plex's notifications (`notify_user`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub kind: NoticeKind,
    // One short line (`agent_hook::clean`).
    pub message: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeKind {
    // Blocked on a decision only the user can make.
    NeedsYou,
    // The task's work is complete.
    Done,
}

/// Follow-up work the lead sends a started agent (`message_agent`); Plex sends it right away.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgentMessage {
    pub agent: String,
    pub message: String,
}

/// The lead's ask to update its stacks of PRs (`propagate_stack`): each branch merged into the
/// one above, bottom first; with `from_base`, the base into the bottom one first.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Propagate {
    pub from_base: bool,
}

/// A task the workspace Claude proposed, for the user to accept or discard.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Proposal {
    // Its first line is the task's title.
    pub summary: String,
    pub links: Vec<String>,
    // Empty: Plex makes one.
    pub id: String,
    // Ids of the tasks it builds on: the workspace's, or proposed before it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub depends_on: Vec<String>,
}

/// What the workspace Claude asks Plex to do with the workspace's tasks, answered with a
/// `Reply`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Request {
    // Added whole and in order; `depends_on` may name tasks earlier in the list.
    Propose { tasks: Vec<Proposal> },
    Update(TaskUpdate),
    Accept { ids: Vec<String> },
    Discard { ids: Vec<String> },
    // `run`: Run (auto mode) instead of Start.
    Start { ids: Vec<String>, run: bool },
    RunChain { id: String },
    // `chain`: its Chain panel (View chain) instead of its Task panel.
    Open { id: String, chain: bool },
}

/// `update_task`: what to change of task `id`; what's left out stays.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskUpdate {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub links: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depends_on: Option<Vec<String>>,
}

/// Plex's reply to a `Request`: what became of each task it named, in order.
pub type Reply = Vec<Outcome>;

/// What became of one task: its id (the final one for a proposed task), whether it was done
/// and what was done, or why not.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub id: String,
    pub ok: bool,
    pub note: String,
}

impl Outcome {
    pub fn done(id: &str, note: impl Into<String>) -> Self {
        let (id, note) = (id.to_string(), note.into());
        Outcome { id, ok: true, note }
    }

    pub fn refused(id: &str, note: impl Into<String>) -> Self {
        let (id, note) = (id.to_string(), note.into());
        Outcome {
            id,
            ok: false,
            note,
        }
    }
}

/// A plan as the lead proposes it: agents to start, each in its own worktree.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Plan {
    pub agents: Vec<PlanAgent>,
    // Anything the lead wants the user to know about the plan.
    pub note: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlanAgent {
    // A repo of the workspace, by folder name.
    pub repo: String,
    // Short name; the agent's branch is `<task id>/<name>`.
    pub name: String,
    // What the agent should do.
    pub prompt: String,
}

/// A guided tour of the task's changes the lead proposed (`propose_walkthrough`), steps in the
/// order a flow runs.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Walkthrough {
    pub title: String,
    pub steps: Vec<Step>,
}

/// A walkthrough step: a range of lines in an agent's worktree and what to notice in them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    pub title: String,
    // The task's agent whose worktree has the file; the lead may name the repo instead, which
    // is resolved to its agent.
    pub agent: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub repo: String,
    // Relative to the worktree.
    pub file: String,
    // First and last line, 1-based.
    pub lines: [u32; 2],
    // Markdown.
    pub explanation: String,
    // `hash_lines` of the lines when proposed, to tell when they changed since.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hash: Option<u64>,
    // Why the step can't be shown; the other steps still are.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Step {
    /// An overview: its explanation only, no code.
    pub fn is_overview(&self) -> bool {
        self.file.is_empty() && self.lines == [0, 0]
    }
}

/// MCP server mode: answers requests on stdin until it closes. Errors go to stderr only.
pub fn run() {
    let agent = std::env::var(AGENT_VAR).ok();
    let scope = match (std::env::var_os(TASK_VAR), std::env::var_os(WORKSPACE_VAR)) {
        (Some(dir), _) => match agent {
            Some(name) => Scope::Agent(dir.into(), name),
            None => Scope::Task(dir.into()),
        },
        (None, Some(dir)) => Scope::Workspace(dir.into()),
        (None, None) => {
            eprintln!("plex mcp: neither {TASK_VAR} nor {WORKSPACE_VAR} is set");
            return;
        }
    };
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(response) = respond(&line, &scope) {
            // Newline-delimited JSON, one message per line.
            if writeln!(stdout, "{response}")
                .and_then(|_| stdout.flush())
                .is_err()
            {
                break;
            }
        }
    }
}

/// The response to JSON-RPC message `line` in `scope`; `None` for notifications (no `id`),
/// which get none.
pub fn respond(line: &str, scope: &Scope) -> Option<String> {
    let message: Value = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(err) => {
            let error = json!({"code": -32700, "message": format!("Parse error: {err}")});
            return Some(json!({"jsonrpc": "2.0", "id": null, "error": error}).to_string());
        }
    };
    let id = message.get("id")?.clone();
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => Ok(json!({
            // The client's version, as only `tools` are used and they haven't changed.
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": SERVER, "version": env!("CARGO_PKG_VERSION")},
        })),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools(scope)})),
        "tools/call" => Ok(call(
            params["name"].as_str().unwrap_or_default(),
            &params["arguments"],
            scope,
        )),
        method => Err(json!({"code": -32601, "message": format!("Unknown method {method}")})),
    };
    let response = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    };
    Some(response.to_string())
}

/// How `write_summary` summaries are written: the user skims them, and asks for more if needed.
pub const SUMMARY_STYLE: &str = "a few short Markdown bullet points (at most about 5, one line \
    each), no headings or prose; details only when the user asks.";

/// `write_summary`, as the lead or a Dev agent (`lead`) sees it.
fn summary_tool(lead: bool) -> Value {
    let what = if lead {
        "the task as a whole: what was done across the Dev agents, what's left or needs the \
        user's attention"
    } else {
        "the changes in your worktree: what you changed, what's left or needs the user's \
        attention"
    };
    json!({
        "name": "write_summary",
        "description": format!(
            "Write a short summary of {what}. Plex shows it on the task's overview for the user \
            to skim: {SUMMARY_STYLE} Call it when you finish, and again when it changes: it \
            replaces the one before."
        ),
        "inputSchema": {
            "type": "object",
            "properties": {
                "summary": {
                    "type": "string",
                    "description": "A few short Markdown bullet points"
                }
            },
            "required": ["summary"]
        }
    })
}

/// `report_progress`, for the lead and Dev agents.
fn progress_tool() -> Value {
    json!({
        "name": "report_progress",
        "description": "Say in one short sentence what you're doing now, e.g. \"Adding the \
            endpoint's tests\". Plex shows it on the task's overview while you work, instead \
            of the tool you're running. Call it at milestones (starting a new part of the \
            work), not for every step.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "note": {
                    "type": "string",
                    "description": "One short sentence"
                }
            },
            "required": ["note"]
        }
    })
}

/// The task's fields a proposal has, for `propose_task` and each of `propose_tasks`' tasks.
fn proposal_properties() -> Value {
    json!({
        "summary": {
            "type": "string",
            "description": "What should be done: its first line is the task's title (short), \
                then details, with file paths and context the lead needs, as it doesn't see \
                this conversation"
        },
        "links": {
            "type": "array",
            "items": {"type": "string"},
            "description": "Tickets, docs, designs the task is about"
        },
        "id": {
            "type": "string",
            "description": "Short id (letters, digits, '.', '_', '-'), used in branch names; \
                Plex makes one when left out or taken"
        },
        "depends_on": {
            "type": "array",
            "items": {"type": "string"},
            "description": "Ids of tasks this one builds on (the workspace's tasks, listed in \
                ../tasks.json, or ones you proposed before): it waits until they're done, and \
                its agents start from their branches"
        }
    })
}

/// `{"ids": [...]}`, the tasks a tool acts on.
fn ids_schema(what: &str) -> Value {
    json!({
        "type": "object",
        "properties": {
            "ids": {"type": "array", "items": {"type": "string"}, "description": what}
        },
        "required": ["ids"]
    })
}

/// What a tool that waits for Plex's reply says it returns.
const REPLIES: &str = "Plex replies with what became of each task, or why it was refused.";

/// The workspace Claude's tools.
fn workspace_tools() -> Value {
    let mut chain_properties = proposal_properties();
    chain_properties["depends_on"]["description"] = json!(
        "Ids of tasks this one builds on: tasks earlier in this list, or the workspace's \
        (../tasks.json). It waits until they're done, and its agents start from their branches"
    );
    json!([
        {
            "name": "propose_task",
            "description": "Propose a task for the user to review in Plex's Tasks panel, where \
                they accept it (it's then to do) or discard it. A task is a piece of work across \
                the workspace's repos; once started, a lead Claude plans it and starts agents in \
                worktrees. Call once per task. Nothing starts until the user does. For work that \
                builds on other tasks, give their ids in `depends_on`; for a chain of new tasks, \
                propose_tasks proposes them at once.",
            "inputSchema": {
                "type": "object",
                "properties": proposal_properties(),
                "required": ["summary"]
            }
        },
        {
            "name": "propose_tasks",
            "description": format!(
                "Propose several tasks at once, e.g. big work split into a chain of smaller \
                tasks: each one's `depends_on` can name tasks earlier in the list, which it \
                then waits for. They're added in order, as proposed, for the user to review in \
                Plex's Tasks panel; nothing starts until the user does. A taken id gets another \
                (its dependents follow it): use the ids Plex replies with. {REPLIES}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "tasks": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": chain_properties,
                            "required": ["summary"]
                        }
                    }
                },
                "required": ["tasks"]
            }
        },
        {
            "name": "update_task",
            "description": format!(
                "Change a task the user asked you to change: its title, summary, links or the \
                tasks it depends on (the whole list); what's left out stays. Refused once the \
                task is started, as its lead and agents work from what it was. A task to do \
                given a dependency on a task that's started, or queued in a running chain, is \
                queued: it runs by itself (auto mode) once that task is done. A proposed one \
                isn't queued until it's accepted and its chain run (run_chain). {REPLIES}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The task's id"},
                    "title": {"type": "string", "description": "Short title"},
                    "summary": {"type": "string", "description": "What should be done, in full"},
                    "links": {"type": "array", "items": {"type": "string"}},
                    "depends_on": {
                        "type": "array",
                        "items": {"type": "string"},
                        "description": "Ids of the tasks it builds on, replacing the ones it has"
                    }
                },
                "required": ["id"]
            }
        },
        {
            "name": "accept_tasks",
            "description": format!(
                "Accept proposed tasks (they're then to do), only when the user said so in \
                this conversation. A task waiting on dependencies is accepted all the same \
                (it's then blocked); one accepted already is said to be. {REPLIES}"
            ),
            "inputSchema": ids_schema("Ids of proposed tasks")
        },
        {
            "name": "discard_tasks",
            "description": format!(
                "Discard (delete) proposed tasks, only when the user said so in this \
                conversation. {REPLIES}"
            ),
            "inputSchema": ids_schema("Ids of proposed tasks")
        },
        {
            "name": "start_tasks",
            "description": format!(
                "Start tasks to do (their lead Claude plans them), or with `run` run them in \
                auto mode (the lead's plan starts by itself), only when the user said so in \
                this conversation. A task waiting on dependencies not done yet is refused: \
                run_chain runs them first. {REPLIES}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "ids": {"type": "array", "items": {"type": "string"}},
                    "run": {"type": "boolean", "description": "Auto mode: Run instead of Start"}
                },
                "required": ["ids"]
            }
        },
        {
            "name": "run_chain",
            "description": format!(
                "Run a chain of tasks, only when the user said so in this conversation: give \
                its last task; every task it depends on (directly or not) that isn't done runs \
                in auto mode, each once its own dependencies are done, then the task itself. \
                While it runs, a task to do given a dependency on one of its started or queued \
                tasks (update_task) joins it: it's queued too and runs once that task is done; \
                a proposed one doesn't. {REPLIES}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string", "description": "The chain's last task"}
                },
                "required": ["id"]
            }
        },
        {
            "name": "open_task",
            "description": format!(
                "Show a task in Plex when the user asks to see it: its Task panel, or with \
                `chain` the whole chain it's in. {REPLIES}"
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "id": {"type": "string"},
                    "chain": {"type": "boolean", "description": "Show the chain it's in"}
                },
                "required": ["id"]
            }
        }
    ])
}

fn tools(scope: &Scope) -> Value {
    if let Scope::Agent(..) = scope {
        return json!([summary_tool(false), progress_tool()]);
    }
    if let Scope::Workspace(_) = scope {
        return workspace_tools();
    }
    json!([
        {
            "name": "propose_plan",
            "description": "Propose new agents this task needs, for the user to review in Plex. \
                Each agent works in its own git worktree of one of the workspace's repos, on \
                branch <task id>/<name>. Nothing starts until the user approves (and maybe edits) \
                the plan; you're told in your terminal what was started. Proposing again \
                replaces a plan the user hasn't acted on yet; withdraw_plan takes it back. For \
                more work by an agent already started, use message_agent instead.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agents": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "repo": {
                                    "type": "string",
                                    "description": "The repo's folder name, as listed in CLAUDE.md"
                                },
                                "name": {
                                    "type": "string",
                                    "description": "Short name: letters, digits, '.', '_', '-'"
                                },
                                "prompt": {
                                    "type": "string",
                                    "description": "What this agent should do: complete \
                                        instructions, as it doesn't see this conversation"
                                }
                            },
                            "required": ["repo", "name", "prompt"]
                        }
                    },
                    "note": {
                        "type": "string",
                        "description": "Anything the user should know about the plan"
                    }
                },
                "required": ["agents"]
            }
        },
        {
            "name": "propose_walkthrough",
            "description": format!(
                "Propose a walkthrough of the task's changes, shown to the user in Plex step by \
                step: each step a short explanation over a few lines of a Dev agent's \
                worktree, or (an overview) over none. {WALKTHROUGH_STYLE} Proposing again \
                replaces the walkthrough."
            ),
            "inputSchema": {
                "type": "object",
                "properties": {
                    "title": {"type": "string", "description": "What the walkthrough shows"},
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "title": {
                                    "type": "string",
                                    "description": "Short, e.g. \"Query logic\""
                                },
                                "agent": {
                                    "type": "string",
                                    "description": "The Dev agent whose worktree has the file \
                                        (see task_status)"
                                },
                                "repo": {
                                    "type": "string",
                                    "description": "Instead of agent: the repo's folder name, \
                                        when one agent works in it"
                                },
                                "file": {
                                    "type": "string",
                                    "description": "Path relative to the worktree; left out \
                                        for an overview step"
                                },
                                "lines": {
                                    "type": "array",
                                    "items": {"type": "integer"},
                                    "description": format!(
                                        "[first, last] line, 1-based, at most \
                                        {MAX_STEP_LINES} lines"
                                    )
                                },
                                "explanation": {
                                    "type": "string",
                                    "description": "What to notice here, in a few sentences \
                                        of Markdown"
                                }
                            },
                            "required": ["title", "explanation"]
                        }
                    }
                },
                "required": ["title", "steps"]
            }
        },
        {
            "name": "withdraw_plan",
            "description": "Take back the plan you proposed last, e.g. when the user tells you \
                to drop it: Plex no longer shows it. Agents already started are left as they \
                are.",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "message_agent",
            "description": "Send a Dev agent already started (see task_status) follow-up work \
                or a question: Plex sends it right away, typed into its Claude (reopened if \
                closed), as a brief it reads, with no review by the user; the task's page shows \
                it. Say everything it needs: it doesn't see your conversation.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "agent": {"type": "string", "description": "The agent's name"},
                    "message": {
                        "type": "string",
                        "description": "What it should do, in full"
                    }
                },
                "required": ["agent", "message"]
            }
        },
        {
            "name": "task_status",
            "description": "The task's agents Plex started: repo, branch, worktree folder and \
                whether each is working, waiting for permission, done or not running, and its \
                latest summary (`summary`, from write_summary; empty until it writes one); a PR \
                stack's agent also its place in the stack (`stack`: position from the bottom, \
                behind the branch below, uncommitted changes, and the last update's step).",
            "inputSchema": {"type": "object", "properties": {}}
        },
        {
            "name": "propagate_stack",
            "description": "For a task continuing a stack of PRs: carry the lower PRs' changes \
                up (\"Update the PRs above\"). Plex merges each PR's branch into the one above, \
                bottom first, in their worktrees (a real git merge: files on disk update), and \
                pushes each (never forced), without asking the user. It refuses while a \
                worktree has uncommitted changes (saying which); a merge that conflicts is \
                aborted and handed to that PR's agent as follow-up work, nothing above it is \
                touched, and the update goes on once that agent merged it. Call it once lower \
                PRs' agents committed their work, before anyone tests from the top PR; see the \
                outcome in task_status.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "from_base": {
                        "type": "boolean",
                        "description": "Merge the stack's base (e.g. main) into the bottom PR \
                            first"
                    }
                }
            }
        },
        summary_tool(true),
        progress_tool(),
        {
            "name": "notify_user",
            "description": "Notify the user (Plex's bell, and a system banner while Plex isn't \
                in front) in one short line. Only when the task's work is complete (all Dev \
                agents done and summarized; kind \"done\") or when it's blocked on a decision \
                only the user can make (kind \"needs_you\"). Not after answering something the \
                user asked in your terminal, and not to repeat what a Dev agent's own permission \
                prompt or question already shows.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "kind": {"type": "string", "enum": ["needs_you", "done"]},
                    "message": {
                        "type": "string",
                        "description": "One short line saying what's done or what the user \
                            needs to decide"
                    }
                },
                "required": ["kind", "message"]
            }
        }
    ])
}

/// Result of tool `name` with `arguments`.
fn call(name: &str, arguments: &Value, scope: &Scope) -> Value {
    let text = match (scope, name) {
        (Scope::Task(dir), "propose_plan") => propose_plan(arguments, dir),
        (Scope::Task(dir), "propose_walkthrough") => propose_walkthrough(arguments, dir),
        (Scope::Task(dir), "task_status") => task_status(dir),
        (Scope::Task(dir), "notify_user") => notify_user(arguments, dir),
        (Scope::Task(dir), "withdraw_plan") => withdraw_plan(dir),
        (Scope::Task(dir), "message_agent") => message_agent(arguments, dir),
        (Scope::Task(dir), "propagate_stack") => propagate_stack(arguments, dir),
        (Scope::Task(dir), "write_summary") => write_summary(arguments, dir, &Author::Lead),
        (Scope::Agent(dir, name), "write_summary") => {
            write_summary(arguments, dir, &Author::Agent(name.clone()))
        }
        (Scope::Task(dir), "report_progress") => report_progress(arguments, dir, &Author::Lead),
        (Scope::Agent(dir, name), "report_progress") => {
            report_progress(arguments, dir, &Author::Agent(name.clone()))
        }
        (Scope::Workspace(dir), "propose_task") => propose_task(arguments, dir),
        (Scope::Workspace(dir), "propose_tasks") => propose_tasks(arguments, dir, REPLY_TIMEOUT),
        (Scope::Workspace(dir), _) => match workspace_request(name, arguments) {
            Some(request) => request.and_then(|request| ask(&request, dir, REPLY_TIMEOUT)),
            None => Err(format!("Unknown tool {name}")),
        },
        _ => Err(format!("Unknown tool {name}")),
    };
    match text {
        Ok(text) => json!({"content": [{"type": "text", "text": text}]}),
        Err(text) => json!({"content": [{"type": "text", "text": text}], "isError": true}),
    }
}

fn propose_plan(arguments: &Value, dir: &Path) -> Result<String, String> {
    let plan: Plan = serde_json::from_value(arguments.clone())
        .map_err(|err| format!("The plan doesn't have the expected shape: {err}"))?;
    if plan.agents.is_empty() {
        return Err("A plan needs at least one agent.".into());
    }
    // A plan is for new agents: follow-up work goes straight to a started one, unreviewed. A
    // PR task's PR agents, waiting for their first work, can be in one.
    let started = started_agents(dir);
    if let Some(agent) = plan
        .agents
        .iter()
        .find(|a| started.iter().any(|s| s.name == a.name && !s.waiting))
    {
        return Err(format!(
            "Agent {} is already started: send it the follow-up work with message_agent, and \
            propose only new agents here.",
            agent.name
        ));
    }
    write_plan(&plan, dir)?;
    Ok(format!(
        "The plan ({} agents) is shown to the user in Plex. Nothing has started yet: you'll be \
        told in your terminal which agents the user started.",
        plan.agents.len()
    ))
}

/// Withdrawing is handing Plex an empty plan: it drops the one it shows.
fn withdraw_plan(dir: &Path) -> Result<String, String> {
    write_plan(&Plan::default(), dir)?;
    Ok("The plan is withdrawn: Plex no longer shows it.".into())
}

fn write_plan(plan: &Plan, dir: &Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(&plan).map_err(|err| err.to_string())?;
    // Whole, then renamed, so Plex never reads half of it.
    let file = dir.join(PLAN_FILE);
    let tmp = dir.join(format!("{PLAN_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)
        .and_then(|_| std::fs::rename(&tmp, &file))
        .map_err(|err| format!("Couldn't hand the plan to Plex: {err}"))
}

// The task's agents as `status.json` (written by Plex) lists them; none without one.
fn started_agents(dir: &Path) -> Vec<StatusAgent> {
    let status = std::fs::read_to_string(dir.join(STATUS_FILE)).unwrap_or_default();
    serde_json::from_str::<Status>(&status)
        .unwrap_or_default()
        .agents
}

fn message_agent(arguments: &Value, dir: &Path) -> Result<String, String> {
    let message: AgentMessage = serde_json::from_value(arguments.clone())
        .map_err(|err| format!("The message doesn't have the expected shape: {err}"))?;
    if message.message.trim().is_empty() {
        return Err("The message is empty.".into());
    }
    if !started_agents(dir).iter().any(|a| a.name == message.agent) {
        return Err(format!(
            "This task has no started agent {}: see task_status, or propose_plan for a new one.",
            message.agent
        ));
    }
    let json = serde_json::to_string_pretty(&message).map_err(|err| err.to_string())?;
    let dir = dir.join(MESSAGES_DIR);
    // Named by time, so Plex sends them in the order written.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    let name = format!("{nanos:024}-{}", uuid::Uuid::new_v4().simple());
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&tmp, json))
        .and_then(|_| std::fs::rename(&tmp, dir.join(format!("{name}.json"))))
        .map_err(|err| format!("Couldn't hand the message to Plex: {err}"))?;
    Ok(format!(
        "Plex sends it to {} now; you're told in your terminal once it's on its way.",
        message.agent
    ))
}

/// The lead's messages to its agents in the task folder `dir`, in the order written, removed
/// so they're sent once. Does IO.
pub fn take_messages(dir: &Path) -> Vec<Result<AgentMessage, String>> {
    let Ok(entries) = std::fs::read_dir(dir.join(MESSAGES_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let text = std::fs::read_to_string(&file).ok()?;
            let _ = std::fs::remove_file(&file);
            let message = serde_json::from_str(&text);
            Some(message.map_err(|err| format!("The lead's message can't be read: {err}")))
        })
        .collect()
}

// The lead's summary is `lead.md`, an agent's `agent-<name>.md`, so no agent name is the lead's.
// Progress notes likewise, as `.json`.
fn author_file(author: &Author, extension: &str) -> String {
    match author {
        Author::Lead => format!("lead.{extension}"),
        Author::Agent(name) => format!("agent-{name}.{extension}"),
    }
}

// Who wrote the file named `name` (`author_file`) with `extension`.
fn file_author(name: &str, extension: &str) -> Option<Author> {
    let stem = name.strip_suffix(extension)?.strip_suffix('.')?;
    match stem.strip_prefix("agent-") {
        Some(name) => Some(Author::Agent(name.to_string())),
        None if stem == "lead" => Some(Author::Lead),
        None => None,
    }
}

fn write_summary(arguments: &Value, dir: &Path, author: &Author) -> Result<String, String> {
    let summary = arguments["summary"].as_str().unwrap_or_default().trim();
    if summary.is_empty() {
        return Err("The summary is empty.".into());
    }
    if let Author::Agent(name) = author {
        crate::task::check_name("Agent name", name)?;
    }
    let dir = dir.join(SUMMARIES_DIR);
    let name = author_file(author, "md");
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&tmp, summary))
        .and_then(|_| std::fs::rename(&tmp, dir.join(name)))
        .map_err(|err| format!("Couldn't hand the summary to Plex: {err}"))?;
    Ok("The summary is on the task's overview in Plex.".into())
}

/// Summaries written in the task folder `dir` since the last look, removed so they're read once.
/// Does IO.
pub fn take_summaries(dir: &Path) -> Vec<(Author, String)> {
    let Ok(entries) = std::fs::read_dir(dir.join(SUMMARIES_DIR)) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| {
            let file = entry.ok()?.path();
            let author = file_author(file.file_name()?.to_str()?, "md")?;
            let text = std::fs::read_to_string(&file).ok()?;
            let _ = std::fs::remove_file(&file);
            Some((author, text))
        })
        .collect()
}

fn report_progress(arguments: &Value, dir: &Path, author: &Author) -> Result<String, String> {
    let note = crate::agent_hook::clean(arguments["note"].as_str().unwrap_or_default());
    if note.is_empty() {
        return Err("The note is empty.".into());
    }
    if let Author::Agent(name) = author {
        crate::task::check_name("Agent name", name)?;
    }
    let time = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_millis() as u64)
        .unwrap_or_default();
    let json = serde_json::to_string(&Progress { note, time }).map_err(|err| err.to_string())?;
    let dir = dir.join(PROGRESS_DIR);
    let name = author_file(author, "json");
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
    std::fs::create_dir_all(&dir)
        .and_then(|_| std::fs::write(&tmp, json))
        .and_then(|_| std::fs::rename(&tmp, dir.join(name)))
        .map_err(|err| format!("Couldn't hand the note to Plex: {err}"))?;
    Ok("Plex shows it on the task's overview while you work.".into())
}

/// The progress notes the lead and agents wrote last in the task folder `dir`. Does IO.
pub fn read_progress(dir: &Path) -> Vec<(Author, Progress)> {
    let Ok(entries) = std::fs::read_dir(dir.join(PROGRESS_DIR)) else {
        return Vec::new();
    };
    // In a steady order, so an unchanged folder reads as unchanged.
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let author = file_author(file.file_name()?.to_str()?, "json")?;
            let progress = serde_json::from_str(&std::fs::read_to_string(&file).ok()?).ok()?;
            Some((author, progress))
        })
        .collect()
}

fn propose_task(arguments: &Value, dir: &Path) -> Result<String, String> {
    let mut proposal: Proposal = serde_json::from_value(arguments.clone())
        .map_err(|err| format!("The task doesn't have the expected shape: {err}"))?;
    if proposal.summary.trim().is_empty() {
        return Err("Say what the task is about in the summary.".into());
    }
    let id = proposal.id.trim();
    if !id.is_empty() {
        crate::task::check_id(id)?;
    }
    // Ones Plex has, or proposed before and not read by Plex yet; others are dropped.
    let known = known_task_ids(dir);
    let (kept, unknown): (Vec<String>, Vec<String>) = proposal
        .depends_on
        .iter()
        .map(|dep| dep.trim().to_string())
        .filter(|dep| !dep.is_empty() && dep != id)
        .partition(|dep| known.contains(dep));
    proposal.depends_on = kept;
    let json = serde_json::to_string_pretty(&proposal).map_err(|err| err.to_string())?;
    hand_over(&dir.join(PROPOSALS_DIR), &json)
        .map_err(|err| format!("Couldn't hand the task to Plex: {err}"))?;
    let mut reply =
        "The task is in Plex's Tasks panel as proposed, for the user to accept or discard."
            .to_string();
    if !unknown.is_empty() {
        reply.push_str(&format!(
            " It doesn't depend on {}: there's no such task (see ../tasks.json).",
            unknown.join(", ")
        ));
    }
    Ok(reply)
}

/// Writes `json` into folder `dir` as a new file Plex reads in the order written; its name
/// (without `.json`). Does IO.
fn hand_over(dir: &Path, json: &str) -> std::io::Result<String> {
    // Named by time, so Plex takes them in the order written.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|time| time.as_nanos())
        .unwrap_or_default();
    let name = format!("{nanos:024}-{}", uuid::Uuid::new_v4().simple());
    write_whole(dir, &name, json)?;
    Ok(name)
}

/// Writes `json` as `dir/<name>.json`: whole, then renamed, so it's never read half written.
/// Does IO.
fn write_whole(dir: &Path, name: &str, json: &str) -> std::io::Result<()> {
    let tmp = dir.join(format!("{name}.tmp"));
    std::fs::create_dir_all(dir)
        .and_then(|_| std::fs::write(&tmp, json))
        .and_then(|_| std::fs::rename(&tmp, dir.join(format!("{name}.json"))))
}

/// `propose_tasks`: checks the tasks (each one's `depends_on` naming tasks earlier in the
/// list or known ones), then asks Plex to add them.
fn propose_tasks(
    arguments: &Value,
    dir: &Path,
    timeout: std::time::Duration,
) -> Result<String, String> {
    #[derive(Deserialize)]
    struct Args {
        tasks: Vec<Proposal>,
    }
    let Args { mut tasks } = serde_json::from_value(arguments.clone())
        .map_err(|err| format!("The tasks don't have the expected shape: {err}"))?;
    if tasks.is_empty() {
        return Err("Propose at least one task.".into());
    }
    let known = known_task_ids(dir);
    let mut earlier: Vec<String> = Vec::new();
    for (n, task) in tasks.iter_mut().enumerate() {
        let which = format!("Task {} of the list", n + 1);
        if task.summary.trim().is_empty() {
            return Err(format!("{which}: say what it's about in the summary."));
        }
        task.id = task.id.trim().to_string();
        if !task.id.is_empty() {
            crate::task::check_id(&task.id).map_err(|err| format!("{which}: {err}"))?;
            if earlier.contains(&task.id) {
                return Err(format!(
                    "{which}: id {} is used twice in the list.",
                    task.id
                ));
            }
        }
        task.depends_on = (task.depends_on.iter())
            .map(|dep| dep.trim().to_string())
            .filter(|dep| !dep.is_empty())
            .collect();
        // A chain is written dependencies first: a later task isn't there yet.
        for dep in &task.depends_on {
            if *dep == task.id {
                return Err(format!("{which} can't depend on itself."));
            }
            if !earlier.contains(dep) && !known.contains(dep) {
                return Err(format!(
                    "{which} depends on {dep}: there's no such task, earlier in the list or in \
                    ../tasks.json."
                ));
            }
        }
        if !task.id.is_empty() {
            earlier.push(task.id.clone());
        }
    }
    ask(&Request::Propose { tasks }, dir, timeout)
}

/// The request workspace tool `name` (not a proposal) makes of `arguments`, or what's wrong
/// with them; `None` for no such tool.
fn workspace_request(name: &str, arguments: &Value) -> Option<Result<Request, String>> {
    let id = || match arguments["id"].as_str().map(str::trim) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err("Give the task's id.".to_string()),
    };
    let ids = || {
        let ids: Vec<String> = (arguments["ids"].as_array().into_iter().flatten())
            .filter_map(|id| Some(id.as_str()?.trim().to_string()))
            .filter(|id| !id.is_empty())
            .collect();
        match ids.is_empty() {
            true => Err("Give the tasks' ids.".to_string()),
            false => Ok(ids),
        }
    };
    let flag = |key: &str| arguments[key].as_bool().unwrap_or(false);
    Some(match name {
        "update_task" => update_request(arguments),
        "accept_tasks" => ids().map(|ids| Request::Accept { ids }),
        "discard_tasks" => ids().map(|ids| Request::Discard { ids }),
        "start_tasks" => ids().map(|ids| Request::Start {
            ids,
            run: flag("run"),
        }),
        "run_chain" => id().map(|id| Request::RunChain { id }),
        "open_task" => id().map(|id| Request::Open {
            id,
            chain: flag("chain"),
        }),
        _ => return None,
    })
}

fn update_request(arguments: &Value) -> Result<Request, String> {
    let mut update: TaskUpdate = serde_json::from_value(arguments.clone())
        .map_err(|err| format!("The update doesn't have the expected shape: {err}"))?;
    update.id = update.id.trim().to_string();
    if update.id.is_empty() {
        return Err("Give the task's id.".into());
    }
    if update.summary.as_ref().is_some_and(|s| s.trim().is_empty()) {
        return Err("A task's summary can't be empty.".into());
    }
    if update.title.is_none()
        && update.summary.is_none()
        && update.links.is_none()
        && update.depends_on.is_none()
    {
        return Err("Say what to change: title, summary, links or depends_on.".into());
    }
    Ok(Request::Update(update))
}

/// Hands `request` to Plex in the workspace's own folder `dir` and waits up to `timeout` for
/// its reply, as text for the tool's result. Does IO.
fn ask(request: &Request, dir: &Path, timeout: std::time::Duration) -> Result<String, String> {
    let json = serde_json::to_string_pretty(request).map_err(|err| err.to_string())?;
    let name = hand_over(&dir.join(REQUESTS_DIR), &json)
        .map_err(|err| format!("Couldn't hand the request to Plex: {err}"))?;
    let reply = dir.join(REPLIES_DIR).join(format!("{name}.json"));
    let deadline = std::time::Instant::now() + timeout;
    loop {
        // Written whole, then renamed: there in full or not at all.
        if let Ok(text) = std::fs::read_to_string(&reply) {
            let _ = std::fs::remove_file(&reply);
            let reply: Reply = serde_json::from_str(&text)
                .map_err(|err| format!("Plex's reply can't be read: {err}"))?;
            return Ok(reply_text(&reply));
        }
        if std::time::Instant::now() >= deadline {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    // Taken back, so it isn't done later by surprise; unless Plex already took it.
    let secs = timeout.as_secs_f32();
    match std::fs::remove_file(dir.join(REQUESTS_DIR).join(format!("{name}.json"))) {
        Ok(()) => Err(format!(
            "Plex didn't answer within {secs} s, so nothing was done: is Plex running with \
            this workspace open?"
        )),
        Err(_) => Err(format!(
            "Plex took the request but didn't answer within {secs} s; see ../tasks.json for \
            what was done."
        )),
    }
}

/// Plex's `reply` as the tool says it: a line per task.
fn reply_text(reply: &Reply) -> String {
    let lines = reply.iter().map(|outcome| {
        let what = if outcome.ok { "" } else { "refused: " };
        match outcome.id.as_str() {
            "" => format!("- {what}{}", outcome.note),
            id => format!("- {id}: {what}{}", outcome.note),
        }
    });
    lines.collect::<Vec<_>>().join("\n")
}

/// The workspace Claude's requests in the workspace's own folder `dir`, oldest first, each
/// with its name to reply under (`write_reply`); removed so they're taken once. Does IO.
pub fn take_requests(dir: &Path) -> Vec<(String, Result<Request, String>)> {
    let Ok(entries) = std::fs::read_dir(dir.join(REQUESTS_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let name = file.file_stem()?.to_str()?.to_string();
            let text = std::fs::read_to_string(&file).ok()?;
            // Removed before replying: a request that's gone was taken (`ask`).
            std::fs::remove_file(&file).ok()?;
            let request = serde_json::from_str(&text)
                .map_err(|err| format!("The request can't be read: {err}"));
            Some((name, request))
        })
        .collect()
}

/// Writes Plex's `reply` to request `name` in the workspace's own folder `dir`. Does IO.
pub fn write_reply(dir: &Path, name: &str, reply: &Reply) -> std::io::Result<()> {
    let json = serde_json::to_string_pretty(reply).map_err(std::io::Error::other)?;
    write_whole(&dir.join(REPLIES_DIR), name, &json)
}

/// Ids of the workspace's tasks Plex listed in its own folder `dir` (`TASKS_FILE`), and of the
/// tasks proposed there not read by Plex yet. Does IO.
fn known_task_ids(dir: &Path) -> Vec<String> {
    #[derive(Deserialize)]
    struct Listed {
        id: String,
    }
    let listed: Vec<Listed> = std::fs::read_to_string(dir.join(TASKS_FILE))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let mut ids: Vec<String> = listed.into_iter().map(|task| task.id).collect();
    if let Ok(entries) = std::fs::read_dir(dir.join(PROPOSALS_DIR)) {
        for entry in entries.flatten() {
            let text = std::fs::read_to_string(entry.path()).unwrap_or_default();
            if let Ok(proposal) = serde_json::from_str::<Proposal>(&text)
                && !proposal.id.is_empty()
            {
                ids.push(proposal.id);
            }
        }
    }
    ids
}

/// Tasks proposed in the workspace's own folder `dir`, in the order proposed, removed so
/// they're read once. Does IO.
pub fn take_proposals(dir: &Path) -> Vec<Result<Proposal, String>> {
    let Ok(entries) = std::fs::read_dir(dir.join(PROPOSALS_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "json"))
        .collect();
    files.sort();
    files
        .into_iter()
        .filter_map(|file| {
            let text = std::fs::read_to_string(&file).ok()?;
            let _ = std::fs::remove_file(&file);
            let proposal = serde_json::from_str(&text);
            Some(proposal.map_err(|err| format!("A proposed task can't be read: {err}")))
        })
        .collect()
}

fn task_status(dir: &Path) -> Result<String, String> {
    match std::fs::read_to_string(dir.join(STATUS_FILE)) {
        Ok(status) => Ok(status),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            Ok("No agents have been started for this task yet.".into())
        }
        Err(err) => Err(format!("Couldn't read the task's status: {err}")),
    }
}

fn notify_user(arguments: &Value, dir: &Path) -> Result<String, String> {
    let kind = match arguments["kind"].as_str() {
        Some("needs_you") => NoticeKind::NeedsYou,
        Some("done") => NoticeKind::Done,
        _ => return Err("The kind is \"needs_you\" or \"done\".".into()),
    };
    let message = crate::agent_hook::clean(arguments["message"].as_str().unwrap_or_default());
    if message.is_empty() {
        return Err("The message is empty.".into());
    }
    let json = serde_json::to_string(&Notice { kind, message }).map_err(|err| err.to_string())?;
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{NOTICE_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)
        .and_then(|_| std::fs::rename(&tmp, dir.join(NOTICE_FILE)))
        .map_err(|err| format!("Couldn't hand the notification to Plex: {err}"))?;
    Ok("The user is notified.".into())
}

/// What the lead told the user in the task folder `dir`, removed so it's read once; `None`
/// without one. Does IO.
pub fn take_notice(dir: &Path) -> Option<Result<Notice, String>> {
    let file = dir.join(NOTICE_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(
        serde_json::from_str(&text)
            .map_err(|err| format!("The lead's notification can't be read: {err}")),
    )
}

/// The plan proposed in the task folder `dir`, removed so it's read once; `None` without one.
/// Does IO.
pub fn take_plan(dir: &Path) -> Option<Result<Plan, String>> {
    let file = dir.join(PLAN_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(serde_json::from_str(&text).map_err(|err| format!("The lead's plan can't be read: {err}")))
}

// An agent of the task as `status.json` lists it.
#[derive(Deserialize)]
struct StatusAgent {
    name: String,
    repo: PathBuf,
    worktree: PathBuf,
    // No Claude ran in it yet: a PR task's PR agent.
    #[serde(default)]
    waiting: bool,
    // Its place in a stack of the task's PRs.
    #[serde(default)]
    stack: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Status {
    agents: Vec<StatusAgent>,
}

fn propose_walkthrough(arguments: &Value, dir: &Path) -> Result<String, String> {
    let title = arguments["title"].as_str().unwrap_or_default().trim();
    let Some(steps) = arguments["steps"]
        .as_array()
        .filter(|steps| !steps.is_empty())
    else {
        return Err("A walkthrough needs at least one step.".into());
    };
    let status = std::fs::read_to_string(dir.join(STATUS_FILE)).unwrap_or_default();
    let agents = serde_json::from_str::<Status>(&status)
        .unwrap_or_default()
        .agents;
    let steps: Vec<Step> = steps
        .iter()
        .map(|value| {
            // A step that doesn't parse is still shown, with why.
            let mut step = serde_json::from_value::<Step>(value.clone()).unwrap_or_else(|err| {
                let title = value["title"].as_str().unwrap_or_default().to_string();
                Step {
                    title,
                    error: Some(format!("The step doesn't have the expected shape: {err}")),
                    ..Step::default()
                }
            });
            if step.is_overview() {
                step.agent.clear();
                step.repo.clear();
            } else if step.error.is_none() {
                anchor(&mut step, &agents);
            }
            step
        })
        .collect();
    let walkthrough = Walkthrough {
        title: match title {
            "" => "Walkthrough".to_string(),
            title => title.to_string(),
        },
        steps,
    };
    let json = serde_json::to_string_pretty(&walkthrough).map_err(|err| err.to_string())?;
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{WALKTHROUGH_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)
        .and_then(|_| std::fs::rename(&tmp, dir.join(WALKTHROUGH_FILE)))
        .map_err(|err| format!("Couldn't hand the walkthrough to Plex: {err}"))?;
    let errors: Vec<String> = walkthrough
        .steps
        .iter()
        .enumerate()
        .filter_map(|(ix, step)| Some(format!("- step {}: {}", ix + 1, step.error.as_ref()?)))
        .collect();
    let shown = format!(
        "The walkthrough ({} steps) is shown to the user in Plex.",
        walkthrough.steps.len()
    );
    if errors.is_empty() {
        return Ok(shown);
    }
    Ok(format!(
        "{shown} These steps can't be shown; fix them and propose the walkthrough again:\n{}",
        errors.join("\n")
    ))
}

/// Checks `step`'s anchor against the task's `agents`: resolves its agent (`repo` names the one
/// agent working in that repo), makes `file` relative to the agent's worktree (rejecting one
/// outside it), checks the lines are in the file and keeps their hash; else sets `error`. Does
/// IO.
fn anchor(step: &mut Step, agents: &[StatusAgent]) {
    match anchored(step, agents) {
        Ok((agent, file, hash)) => {
            step.agent = agent;
            step.repo.clear();
            step.file = file;
            step.hash = Some(hash);
            step.error = None;
        }
        Err(err) => {
            step.hash = None;
            step.error = Some(err);
        }
    }
}

// The step's agent, its file relative to the agent's worktree, and the lines' hash.
fn anchored(step: &Step, agents: &[StatusAgent]) -> Result<(String, String, u64), String> {
    let agent = if !step.agent.is_empty() {
        agents
            .iter()
            .find(|agent| agent.name == step.agent)
            .ok_or_else(|| format!("This task has no agent {}.", step.agent))?
    } else if !step.repo.is_empty() {
        let mut found = agents
            .iter()
            .filter(|agent| crate::paths::folder_name(&agent.repo) == step.repo);
        match (found.next(), found.next()) {
            (Some(agent), None) => agent,
            (None, _) => {
                return Err(format!(
                    "No agent of this task works in repo {}.",
                    step.repo
                ));
            }
            (Some(_), Some(_)) => {
                return Err(format!(
                    "Several agents work in repo {}: name the agent.",
                    step.repo
                ));
            }
        }
    } else {
        return Err("Name the agent whose worktree has the file.".into());
    };
    let worktree = agent
        .worktree
        .canonicalize()
        .map_err(|err| format!("Agent {}'s worktree can't be read: {err}", agent.name))?;
    let outside = || {
        format!(
            "{} isn't a file in agent {}'s worktree.",
            step.file, agent.name
        )
    };
    // An absolute path is fine as long as it's inside the worktree.
    let full = worktree
        .join(&step.file)
        .canonicalize()
        .map_err(|_| outside())?;
    let file = full
        .strip_prefix(&worktree)
        .ok()
        .and_then(Path::to_str)
        .filter(|file| !file.is_empty())
        .ok_or_else(outside)?
        .to_string();
    let lines = crate::git::file_lines(&worktree, &file)
        .ok_or_else(|| format!("{file} can't be shown: not a text file, or too large."))?;
    let [first, last] = step.lines;
    if first == 0 || first > last || last as usize > lines.len() {
        return Err(format!(
            "Lines {first}-{last} aren't in {file}, which has {} lines.",
            lines.len()
        ));
    }
    if last - first + 1 > MAX_STEP_LINES {
        return Err(format!(
            "Lines {first}-{last} are too many for one step: at most {MAX_STEP_LINES}."
        ));
    }
    let hash = hash_lines(&lines[first as usize - 1..last as usize]);
    Ok((agent.name.clone(), file, hash))
}

/// A hash of `lines` that stays the same across runs and builds (FNV-1a), so a saved one can be
/// compared with the lines now.
pub fn hash_lines(lines: &[String]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in lines.iter().flat_map(|line| line.bytes().chain(*b"\n")) {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn propagate_stack(arguments: &Value, dir: &Path) -> Result<String, String> {
    let ask = Propagate {
        from_base: arguments["from_base"].as_bool().unwrap_or(false),
    };
    if !started_agents(dir)
        .iter()
        .any(|agent| agent.stack.is_some())
    {
        return Err("This task continues no stack of PRs: there's nothing to propagate.".into());
    }
    let json = serde_json::to_string(&ask).map_err(|err| err.to_string())?;
    // Whole, then renamed, so Plex never reads half of it.
    let tmp = dir.join(format!("{PROPAGATE_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)
        .and_then(|_| std::fs::rename(&tmp, dir.join(PROPAGATE_FILE)))
        .map_err(|err| format!("Couldn't hand it to Plex: {err}"))?;
    Ok("Plex updates the stack now; task_status shows each PR agent's step.".into())
}

/// The lead's ask to update its stacks in the task folder `dir`, removed so it's read once;
/// `None` without one. Does IO.
pub fn take_propagate(dir: &Path) -> Option<Result<Propagate, String>> {
    let file = dir.join(PROPAGATE_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(
        serde_json::from_str(&text)
            .map_err(|err| format!("The lead's ask to update its stack can't be read: {err}")),
    )
}

/// The walkthrough proposed in the task folder `dir`, removed so it's read once; `None` without
/// one. Does IO.
pub fn take_walkthrough(dir: &Path) -> Option<Result<Walkthrough, String>> {
    let file = dir.join(WALKTHROUGH_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(
        serde_json::from_str(&text)
            .map_err(|err| format!("The lead's walkthrough can't be read: {err}")),
    )
}

/// `claude --mcp-config` JSON running `exe --mcp` in `scope`.
pub fn config(exe: &Path, scope: &Scope) -> String {
    let env = match scope {
        Scope::Task(dir) => json!({TASK_VAR: dir}),
        Scope::Agent(dir, name) => json!({TASK_VAR: dir, AGENT_VAR: name}),
        Scope::Workspace(dir) => json!({WORKSPACE_VAR: dir}),
    };
    json!({
        "mcpServers": {
            SERVER: {
                "type": "stdio",
                "command": exe,
                "args": [MCP_ARG],
                "env": env,
            }
        }
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("plex-mcp-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn request(dir: &Path, method: &str, params: Value) -> Value {
        request_in(&Scope::Task(dir.to_path_buf()), method, params)
    }

    fn request_in(scope: &Scope, method: &str, params: Value) -> Value {
        let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        let response = respond(&line.to_string(), scope).unwrap();
        serde_json::from_str(&response).unwrap()
    }

    fn tool_names(scope: &Scope) -> Vec<String> {
        let tools = request_in(scope, "tools/list", json!({}));
        let tools = tools["result"]["tools"].as_array().unwrap().iter();
        tools
            .map(|tool| tool["name"].as_str().unwrap().to_string())
            .collect()
    }

    #[test]
    fn workspace_claude_proposes_tasks_in_order() {
        let dir = temp_dir();
        let scope = Scope::Workspace(dir.clone());
        assert_eq!(
            tool_names(&scope),
            WORKSPACE_TOOLS.map(|tool| tool.strip_prefix("mcp__plex__").unwrap())
        );
        let call = |arguments: Value| {
            let params = json!({"name": "propose_task", "arguments": arguments});
            request_in(&scope, "tools/call", params)["result"].clone()
        };
        let first = call(json!({"summary": "Fix login\nwhen empty", "links": ["https://x"]}));
        assert_eq!(first["isError"], Value::Null);
        assert_eq!(
            call(json!({"summary": "Add dark mode", "id": "dark"}))["isError"],
            Value::Null
        );
        // What Plex can't use is the agent's to fix, not written.
        assert_eq!(call(json!({"summary": "  "}))["isError"], true);
        assert_eq!(
            call(json!({"summary": "x", "id": "has space"}))["isError"],
            true
        );
        // A lead's tools aren't the workspace Claude's.
        let plan = json!({"name": "propose_plan", "arguments": {"agents": []}});
        assert_eq!(
            request_in(&scope, "tools/call", plan)["result"]["isError"],
            true
        );

        let proposals: Vec<Proposal> = take_proposals(&dir)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert_eq!(
            proposals,
            [
                Proposal {
                    summary: "Fix login\nwhen empty".into(),
                    links: vec!["https://x".into()],
                    id: String::new(),
                    ..Proposal::default()
                },
                Proposal {
                    summary: "Add dark mode".into(),
                    links: Vec::new(),
                    id: "dark".into(),
                    ..Proposal::default()
                },
            ]
        );
        assert!(take_proposals(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn proposed_tasks_depend_on_known_tasks_only() {
        let dir = temp_dir();
        let scope = Scope::Workspace(dir.clone());
        let call = |arguments: Value| {
            let params = json!({"name": "propose_task", "arguments": arguments});
            request_in(&scope, "tools/call", params)["result"].clone()
        };
        let text = |result: &Value| result["content"][0]["text"].as_str().unwrap().to_string();
        std::fs::write(
            dir.join(TASKS_FILE),
            r#"[{"id": "old", "title": "Old", "state": "To do"}]"#,
        )
        .unwrap();
        // A chain: the second depends on the first, proposed before it, and a workspace task.
        let first = call(json!({"summary": "API", "id": "api"}));
        assert!(!text(&first).contains("doesn't depend"), "{}", text(&first));
        let second =
            call(json!({"summary": "UI", "id": "ui", "depends_on": ["api", "old", "nope", "ui"]}));
        assert_eq!(second["isError"], Value::Null);
        assert!(
            text(&second).contains("It doesn't depend on nope: there's no such task"),
            "{}",
            text(&second)
        );
        let proposals: Vec<Proposal> = take_proposals(&dir)
            .into_iter()
            .map(Result::unwrap)
            .collect();
        assert!(proposals[0].depends_on.is_empty());
        assert_eq!(proposals[1].depends_on, ["api", "old"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn proposed_chains_are_checked_before_asking_plex() {
        let dir = temp_dir();
        std::fs::write(dir.join(TASKS_FILE), r#"[{"id": "old", "title": "Old"}]"#).unwrap();
        let short = std::time::Duration::from_millis(100);
        let propose = |tasks: Value| propose_tasks(&json!({ "tasks": tasks }), &dir, short);
        let refused = |tasks: Value, why: &str| {
            let err = propose(tasks).unwrap_err();
            assert!(err.contains(why), "{err}");
        };
        refused(json!([]), "at least one task");
        refused(json!([{"summary": " "}]), "Task 1 of the list: say what");
        refused(json!([{"summary": "x", "id": "has space"}]), "Task 1");
        refused(
            json!([{"summary": "a", "id": "a"}, {"summary": "b", "id": "a"}]),
            "Task 2 of the list: id a is used twice",
        );
        refused(
            json!([{"summary": "a", "id": "a", "depends_on": ["a"]}]),
            "can't depend on itself",
        );
        // A dependency later in the list isn't there yet: a chain is written in order.
        refused(
            json!([{"summary": "a", "id": "a", "depends_on": ["b"]}, {"summary": "b", "id": "b"}]),
            "Task 1 of the list depends on b: there's no such task",
        );
        assert!(!dir.join(REQUESTS_DIR).exists());

        // A chain on a workspace task; Plex isn't there to answer: taken back, nothing done.
        let chain = json!([
            {"summary": "API", "id": "api", "depends_on": ["old"]},
            {"summary": "UI", "id": "ui", "depends_on": [" api ", ""]},
        ]);
        let err = propose(chain).unwrap_err();
        assert!(
            err.contains("Plex didn't answer within 0.1 s, so nothing was done"),
            "{err}"
        );
        assert!(take_requests(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn workspace_tools_wait_for_plexs_reply() {
        let dir = temp_dir();
        // Plex, taking the request and replying with the ids it gave.
        let plex = {
            let dir = dir.clone();
            std::thread::spawn(move || {
                loop {
                    let mut requests = take_requests(&dir);
                    if let Some((name, request)) = requests.pop() {
                        let reply = vec![
                            Outcome::done("api-2", "proposed as api-2: api was taken"),
                            Outcome::refused("ui", "no reason"),
                        ];
                        write_reply(&dir, &name, &reply).unwrap();
                        return request.unwrap();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            })
        };
        let tasks = json!([
            {"summary": "API", "id": "api"},
            {"summary": "UI", "id": "ui", "depends_on": ["api"]},
        ]);
        let wait = std::time::Duration::from_secs(5);
        let text = propose_tasks(&json!({ "tasks": tasks }), &dir, wait).unwrap();
        assert_eq!(
            text,
            "- api-2: proposed as api-2: api was taken\n- ui: refused: no reason"
        );
        let Request::Propose { tasks } = plex.join().unwrap() else {
            panic!("not a proposal");
        };
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[1].depends_on, ["api"]);
        // Read once, then gone.
        assert!(!dir.join(REPLIES_DIR).read_dir().unwrap().any(|_| true));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn workspace_requests_need_their_ids() {
        let request = |name: &str, arguments: Value| workspace_request(name, &arguments);
        assert_eq!(
            request("accept_tasks", json!({"ids": [" a ", "", "b"]})),
            Some(Ok(Request::Accept {
                ids: vec!["a".into(), "b".into()]
            }))
        );
        assert!(
            request("discard_tasks", json!({"ids": []}))
                .unwrap()
                .is_err()
        );
        assert_eq!(
            request("start_tasks", json!({"ids": ["a"], "run": true})),
            Some(Ok(Request::Start {
                ids: vec!["a".into()],
                run: true
            }))
        );
        assert_eq!(
            request("run_chain", json!({"id": "c"})),
            Some(Ok(Request::RunChain { id: "c".into() }))
        );
        assert!(request("run_chain", json!({})).unwrap().is_err());
        assert_eq!(
            request("open_task", json!({"id": "c", "chain": true})),
            Some(Ok(Request::Open {
                id: "c".into(),
                chain: true
            }))
        );
        assert_eq!(
            request("update_task", json!({"id": "a", "depends_on": []})),
            Some(Ok(Request::Update(TaskUpdate {
                id: "a".into(),
                depends_on: Some(Vec::new()),
                ..TaskUpdate::default()
            })))
        );
        let nothing = request("update_task", json!({"id": "a"})).unwrap();
        assert!(nothing.unwrap_err().contains("Say what to change"));
        let empty = request("update_task", json!({"id": "a", "summary": " "})).unwrap();
        assert!(empty.is_err());
        assert_eq!(request("propose_plan", json!({})), None);
        // Through the server: a bad request isn't handed to Plex.
        let dir = temp_dir();
        let scope = Scope::Workspace(dir.clone());
        let call = json!({"name": "accept_tasks", "arguments": {"ids": []}});
        assert_eq!(
            request_in(&scope, "tools/call", call)["result"]["isError"],
            true
        );
        assert!(!dir.join(REQUESTS_DIR).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn initializes_and_lists_its_tools() {
        let dir = temp_dir();
        let init = request(&dir, "initialize", json!({"protocolVersion": "2025-03-26"}));
        assert_eq!(init["id"], 7);
        assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
        assert_eq!(init["result"]["serverInfo"]["name"], "plex");
        assert!(init["result"]["capabilities"]["tools"].is_object());
        // Notifications get no answer.
        let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
        let scope = Scope::Task(dir.clone());
        assert_eq!(respond(&note.to_string(), &scope), None);
        assert_eq!(
            tool_names(&scope),
            [
                "propose_plan",
                "propose_walkthrough",
                "withdraw_plan",
                "message_agent",
                "task_status",
                "propagate_stack",
                "write_summary",
                "report_progress",
                "notify_user"
            ]
        );
        assert_eq!(request(&dir, "nope", json!({}))["error"]["code"], -32601);
        let broken: Value = serde_json::from_str(&respond("{", &scope).unwrap()).unwrap();
        assert_eq!(broken["error"]["code"], -32700);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn proposed_plan_is_handed_over_once() {
        let dir = temp_dir();
        let call = |arguments: Value| {
            request(
                &dir,
                "tools/call",
                json!({"name": "propose_plan", "arguments": arguments}),
            )["result"]
                .clone()
        };
        let agents = json!([{"repo": "server", "name": "api", "prompt": "Add the endpoint"}]);
        let result = call(json!({"agents": agents, "note": "Small"}));
        assert_eq!(result["isError"], Value::Null);
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("1 agents")
        );
        let plan = take_plan(&dir).unwrap().unwrap();
        assert_eq!(plan.note, "Small");
        assert_eq!(
            plan.agents,
            [PlanAgent {
                repo: "server".into(),
                name: "api".into(),
                prompt: "Add the endpoint".into(),
            }]
        );
        assert_eq!(take_plan(&dir), None);

        // A plan Plex can't use is the lead's error to fix, not written.
        assert_eq!(call(json!({"agents": []}))["isError"], true);
        assert_eq!(call(json!({"agents": "two"}))["isError"], true);
        assert_eq!(take_plan(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn plans_name_only_new_agents_or_waiting_pr_agents() {
        let dir = temp_dir();
        let status = json!({"agents": [
            {"name": "api", "repo": "/r/server", "worktree": "/w/api"},
            {"name": "ui", "repo": "/r/ui", "worktree": "/w/ui", "waiting": true},
        ]});
        std::fs::write(dir.join(STATUS_FILE), status.to_string()).unwrap();
        let plan = |name: &str| {
            let agents = json!([{"repo": "server", "name": name, "prompt": "More"}]);
            let params = json!({"name": "propose_plan", "arguments": {"agents": agents}});
            request(&dir, "tools/call", params)["result"].clone()
        };
        let started = plan("api");
        assert_eq!(started["isError"], true);
        let text = started["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("Agent api is already started"), "{text}");
        assert_eq!(plan("ui")["isError"], Value::Null);
        assert_eq!(plan("new")["isError"], Value::Null);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn propagating_needs_a_stack_and_is_handed_over_once() {
        let dir = temp_dir();
        let call = |arguments: Value| {
            let params = json!({"name": "propagate_stack", "arguments": arguments});
            request(&dir, "tools/call", params)["result"].clone()
        };
        let status = json!({"agents": [{"name": "ui", "repo": "/r/ui", "worktree": "/w/ui"}]});
        std::fs::write(dir.join(STATUS_FILE), status.to_string()).unwrap();
        let none = call(json!({}));
        assert_eq!(none["isError"], true);
        let text = none["content"][0]["text"].as_str().unwrap();
        assert!(text.contains("continues no stack of PRs"), "{text}");
        assert_eq!(take_propagate(&dir), None);

        let status = json!({"agents": [{"name": "ui-12", "repo": "/r/ui", "worktree": "/w/a",
            "stack": {"position": 1, "of": 2}}]});
        std::fs::write(dir.join(STATUS_FILE), status.to_string()).unwrap();
        assert_eq!(call(json!({}))["isError"], Value::Null);
        assert_eq!(
            take_propagate(&dir).unwrap().unwrap(),
            Propagate { from_base: false }
        );
        assert_eq!(take_propagate(&dir), None);
        call(json!({"from_base": true}));
        assert!(take_propagate(&dir).unwrap().unwrap().from_base);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn walkthrough_steps_are_checked_and_bad_ones_kept_with_why() {
        let dir = temp_dir();
        let (repo, worktree) = (dir.join("server"), dir.join("wt"));
        std::fs::create_dir_all(worktree.join("src")).unwrap();
        std::fs::write(
            worktree.join("src/api.rs"),
            "fn a() {}\nfn b() {}\nfn c() {}\n",
        )
        .unwrap();
        std::fs::write(dir.join("secret.txt"), "outside\n").unwrap();
        std::os::unix::fs::symlink(dir.join("secret.txt"), worktree.join("link.txt")).unwrap();
        let status = json!({"agents": [{"name": "api", "repo": repo, "worktree": worktree}]});
        std::fs::write(dir.join(STATUS_FILE), status.to_string()).unwrap();
        let step = |file: &str, lines: Value| {
            json!({"title": "S", "agent": "api", "file": file, "lines": lines,
                "explanation": "Why"})
        };
        let steps = json!([
            step("src/api.rs", json!([2, 3])),
            step("../secret.txt", json!([1, 1])),
            step("link.txt", json!([1, 1])),
            step(&format!("{}/src/api.rs", worktree.display()), json!([1, 1])),
            step("src/api.rs", json!([3, 4])),
            step("src/api.rs", json!([2, 1])),
            {"title": "By repo", "repo": "server", "file": "src/api.rs", "lines": [1, 1],
                "explanation": ""},
            {"title": "Other repo", "repo": "web", "file": "x", "lines": [1, 1]},
            {"title": "Odd", "lines": "all"},
        ]);
        let params = json!({"name": "propose_walkthrough",
            "arguments": {"title": "The endpoint", "steps": steps}});
        let result = request(&dir, "tools/call", params)["result"].clone();
        assert_eq!(result["isError"], Value::Null);
        let text = result["content"][0]["text"].as_str().unwrap();
        assert!(
            text.contains("9 steps") && text.contains("- step 2:"),
            "{text}"
        );

        let walkthrough = take_walkthrough(&dir).unwrap().unwrap();
        assert_eq!(walkthrough.title, "The endpoint");
        let errors: Vec<bool> = walkthrough
            .steps
            .iter()
            .map(|s| s.error.is_some())
            .collect();
        assert_eq!(
            errors,
            [false, true, true, false, true, true, false, true, true]
        );
        let first = &walkthrough.steps[0];
        assert_eq!(
            (first.agent.as_str(), first.file.as_str()),
            ("api", "src/api.rs")
        );
        let lines = ["fn b() {}".to_string(), "fn c() {}".to_string()];
        assert_eq!(first.hash, Some(hash_lines(&lines)));
        // Outside the worktree, also through a symlink: rejected, the other steps kept.
        assert!(
            walkthrough.steps[1]
                .error
                .as_ref()
                .unwrap()
                .contains("isn't a file")
        );
        assert!(walkthrough.steps[2].hash.is_none());
        // An absolute path inside it is made relative.
        assert_eq!(walkthrough.steps[3].file, "src/api.rs");
        assert!(
            walkthrough.steps[4]
                .error
                .as_ref()
                .unwrap()
                .contains("has 3 lines")
        );
        // A repo names its one agent.
        assert_eq!(walkthrough.steps[6].agent, "api");
        assert_eq!(walkthrough.steps[8].title, "Odd");
        assert_eq!(take_walkthrough(&dir), None);

        // Nothing to show is the lead's error; only the lead has the tool.
        let empty = json!({"name": "propose_walkthrough", "arguments": {"steps": []}});
        assert_eq!(
            request(&dir, "tools/call", empty)["result"]["isError"],
            true
        );
        let agent = Scope::Agent(dir.clone(), "api".into());
        assert!(!tool_names(&agent).contains(&"propose_walkthrough".to_string()));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn overview_steps_have_no_code_and_long_steps_are_refused() {
        let dir = temp_dir();
        let worktree = dir.join("wt");
        std::fs::create_dir_all(&worktree).unwrap();
        let text: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        std::fs::write(worktree.join("api.rs"), text).unwrap();
        let status = json!({"agents": [{"name": "api", "repo": dir.join("server"),
            "worktree": worktree}]});
        std::fs::write(dir.join(STATUS_FILE), status.to_string()).unwrap();
        let steps = json!([
            {"title": "The flow", "agent": "api", "explanation": "A calls B."},
            {"title": "Short", "agent": "api", "file": "api.rs", "lines": [1, MAX_STEP_LINES],
                "explanation": ""},
            {"title": "Long", "agent": "api", "file": "api.rs",
                "lines": [1, MAX_STEP_LINES + 1], "explanation": ""},
        ]);
        let params = json!({"name": "propose_walkthrough",
            "arguments": {"title": "T", "steps": steps}});
        request(&dir, "tools/call", params);
        let steps = take_walkthrough(&dir).unwrap().unwrap().steps;
        assert!(steps[0].is_overview());
        assert_eq!((steps[0].error.as_ref(), steps[0].hash), (None, None));
        assert!(steps[1].error.is_none() && !steps[1].is_overview());
        assert!(steps[2].error.as_ref().unwrap().contains("too many"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lead_notifies_the_user_once() {
        let dir = temp_dir();
        let notify = |scope: &Scope, arguments: Value| {
            let params = json!({"name": "notify_user", "arguments": arguments});
            request_in(scope, "tools/call", params)["result"].clone()
        };
        let lead = Scope::Task(dir.clone());
        let done = json!({"kind": "done", "message": "All done:\nPR #12 is open"});
        assert_eq!(notify(&lead, done)["isError"], Value::Null);
        assert_eq!(
            take_notice(&dir),
            Some(Ok(Notice {
                kind: NoticeKind::Done,
                message: "All done: PR #12 is open".into(),
            }))
        );
        assert_eq!(take_notice(&dir), None);

        // What Plex can't show is the lead's to fix, not written.
        let bad = |arguments: Value| notify(&lead, arguments)["isError"].clone();
        assert_eq!(bad(json!({"kind": "maybe", "message": "x"})), true);
        assert_eq!(bad(json!({"message": "x"})), true);
        assert_eq!(bad(json!({"kind": "needs_you", "message": " \n "})), true);
        assert_eq!(take_notice(&dir), None);
        let ask = json!({"kind": "needs_you", "message": "Which API version?"});
        assert_eq!(notify(&lead, ask)["isError"], Value::Null);
        assert_eq!(
            take_notice(&dir).unwrap().unwrap().kind,
            NoticeKind::NeedsYou
        );

        // Only the lead has it.
        let agent = Scope::Agent(dir.clone(), "api".into());
        let workspace = Scope::Workspace(dir.clone());
        for scope in [&agent, &workspace] {
            assert!(!tool_names(scope).contains(&"notify_user".to_string()));
            let ok = json!({"kind": "done", "message": "x"});
            assert_eq!(notify(scope, ok)["isError"], true);
        }
        assert_eq!(take_notice(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn task_status_reads_what_plex_wrote() {
        let dir = temp_dir();
        let call = || {
            let result = request(
                &dir,
                "tools/call",
                json!({"name": "task_status", "arguments": {}}),
            );
            result["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        assert!(call().contains("No agents"));
        std::fs::write(dir.join(STATUS_FILE), r#"{"agents":[]}"#).unwrap();
        assert_eq!(call(), r#"{"agents":[]}"#);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lead_and_agents_write_summaries_read_once() {
        let dir = temp_dir();
        let write = |scope: &Scope, summary: &str| {
            let params = json!({"name": "write_summary", "arguments": {"summary": summary}});
            request_in(scope, "tools/call", params)["result"].clone()
        };
        let lead = Scope::Task(dir.clone());
        let agent = Scope::Agent(dir.clone(), "api".into());
        // An agent only gets these tools.
        assert_eq!(tool_names(&agent), ["write_summary", "report_progress"]);
        assert_eq!(write(&lead, "Old")["isError"], Value::Null);
        assert_eq!(write(&lead, " All done\n")["isError"], Value::Null);
        assert_eq!(write(&agent, "Added the endpoint")["isError"], Value::Null);
        assert_eq!(write(&agent, "  ")["isError"], true);
        let bad = Scope::Agent(dir.clone(), "../x".into());
        assert_eq!(write(&bad, "x")["isError"], true);

        let mut summaries = take_summaries(&dir);
        summaries.sort_by_key(|(author, _)| author == &Author::Lead);
        assert_eq!(
            summaries,
            [
                (Author::Agent("api".into()), "Added the endpoint".into()),
                (Author::Lead, "All done".into()),
            ]
        );
        assert!(take_summaries(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn lead_and_agents_report_progress() {
        let dir = temp_dir();
        let report = |scope: &Scope, note: &str| {
            let params = json!({"name": "report_progress", "arguments": {"note": note}});
            request_in(scope, "tools/call", params)["result"].clone()
        };
        let lead = Scope::Task(dir.clone());
        let agent = Scope::Agent(dir.clone(), "api".into());
        assert_eq!(report(&lead, "Planning")["isError"], Value::Null);
        assert_eq!(
            report(&lead, "Checking\nthe agents")["isError"],
            Value::Null
        );
        assert_eq!(report(&agent, "Adding tests")["isError"], Value::Null);
        assert_eq!(report(&agent, " \n ")["isError"], true);
        let bad = Scope::Agent(dir.clone(), "../x".into());
        assert_eq!(report(&bad, "x")["isError"], true);
        // A workspace Claude has no task to report on.
        let workspace = Scope::Workspace(dir.clone());
        assert_eq!(report(&workspace, "x")["isError"], true);

        // The last of each, one line; read as often as wanted.
        let notes = read_progress(&dir);
        let notes: Vec<_> = notes
            .iter()
            .map(|(author, progress)| (author.clone(), progress.note.as_str()))
            .collect();
        assert_eq!(
            notes,
            [
                (Author::Agent("api".into()), "Adding tests"),
                (Author::Lead, "Checking the agents"),
            ]
        );
        assert_eq!(read_progress(&dir).len(), 2);
        assert!(read_progress(&dir)[0].1.time > 0);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn config_runs_the_binary_with_the_task_or_workspace_folder() {
        let exe = Path::new("/Apps/plex");
        let task = config(exe, &Scope::Task("/t/PROJ-1".into()));
        let config: Value = serde_json::from_str(&task).unwrap();
        let server = &config["mcpServers"]["plex"];
        assert_eq!(server["command"], "/Apps/plex");
        assert_eq!(server["args"], json!(["--mcp"]));
        assert_eq!(server["env"], json!({"PLEX_TASK": "/t/PROJ-1"}));
        let workspace = super::config(exe, &Scope::Workspace("/w/1".into()));
        let config: Value = serde_json::from_str(&workspace).unwrap();
        assert_eq!(
            config["mcpServers"]["plex"]["env"],
            json!({"PLEX_WORKSPACE": "/w/1"})
        );
        let agent = super::config(exe, &Scope::Agent("/t/PROJ-1".into(), "api".into()));
        let config: Value = serde_json::from_str(&agent).unwrap();
        assert_eq!(
            config["mcpServers"]["plex"]["env"],
            json!({"PLEX_TASK": "/t/PROJ-1", "PLEX_AGENT": "api"})
        );
    }
}
