//! `plex --mcp`: the MCP server (stdio, JSON-RPC 2.0) Claude Code runs for a task's lead. Its
//! tools only exchange files with Plex in the task's folder (`$PLEX_TASK`): `propose_plan`
//! writes `plan.json` for Plex to show, `task_status` reads the `status.json` Plex writes. No
//! gpui.

use std::io::{BufRead, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// First argument that runs the binary as the MCP server instead of the app.
pub const MCP_ARG: &str = "--mcp";
/// Environment variable naming the task's folder, set in the server's MCP config.
pub const TASK_VAR: &str = "PLEX_TASK";
/// The server's name in Claude Code: its tools are `mcp__plex__<tool>`.
pub const SERVER: &str = "plex";
/// The plan the lead proposed last, until Plex reads (and removes) it.
pub const PLAN_FILE: &str = "plan.json";
/// The task's agents as Plex last saw them.
pub const STATUS_FILE: &str = "status.json";
/// Tools the lead may use without asking.
pub const TOOLS: [&str; 2] = ["mcp__plex__propose_plan", "mcp__plex__task_status"];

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

/// MCP server mode: answers requests on stdin until it closes. Errors go to stderr only.
pub fn run() {
    let Some(dir) = std::env::var_os(TASK_VAR) else {
        eprintln!("plex mcp: {TASK_VAR} isn't set");
        return;
    };
    let dir = Path::new(&dir);
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else {
            break;
        };
        if let Some(response) = respond(&line, dir) {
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

/// The response to JSON-RPC message `line` for the task in `dir`; `None` for notifications
/// (no `id`), which get none.
pub fn respond(line: &str, dir: &Path) -> Option<String> {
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
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => Ok(call(
            params["name"].as_str().unwrap_or_default(),
            &params["arguments"],
            dir,
        )),
        method => Err(json!({"code": -32601, "message": format!("Unknown method {method}")})),
    };
    let response = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    };
    Some(response.to_string())
}

fn tools() -> Value {
    json!([
        {
            "name": "propose_plan",
            "description": "Propose the agents this task needs, for the user to review in Plex. \
                Each agent works in its own git worktree of one of the workspace's repos, on \
                branch <task id>/<name>. Nothing starts until the user approves (and maybe edits) \
                the plan; you're told in your terminal what was started. Proposing again \
                replaces a plan the user hasn't acted on yet.",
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
            "name": "task_status",
            "description": "The task's agents Plex started: repo, branch, worktree folder and \
                whether each is working, waiting for permission, done or not running.",
            "inputSchema": {"type": "object", "properties": {}}
        }
    ])
}

/// Result of tool `name` with `arguments`.
fn call(name: &str, arguments: &Value, dir: &Path) -> Value {
    let text = match name {
        "propose_plan" => propose_plan(arguments, dir),
        "task_status" => task_status(dir),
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
    let json = serde_json::to_string_pretty(&plan).map_err(|err| err.to_string())?;
    // Whole, then renamed, so Plex never reads half of it.
    let file = dir.join(PLAN_FILE);
    let tmp = dir.join(format!("{PLAN_FILE}.tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)
        .and_then(|_| std::fs::rename(&tmp, &file))
        .map_err(|err| format!("Couldn't hand the plan to Plex: {err}"))?;
    Ok(format!(
        "The plan ({} agents) is shown to the user in Plex. Nothing has started yet: you'll be \
        told in your terminal which agents the user started.",
        plan.agents.len()
    ))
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

/// The plan proposed in the task folder `dir`, removed so it's read once; `None` without one.
/// Does IO.
pub fn take_plan(dir: &Path) -> Option<Result<Plan, String>> {
    let file = dir.join(PLAN_FILE);
    let text = std::fs::read_to_string(&file).ok()?;
    let _ = std::fs::remove_file(&file);
    Some(serde_json::from_str(&text).map_err(|err| format!("The lead's plan can't be read: {err}")))
}

/// `claude --mcp-config` JSON running `exe --mcp` for the task in `dir`.
pub fn config(exe: &Path, dir: &Path) -> String {
    json!({
        "mcpServers": {
            SERVER: {
                "type": "stdio",
                "command": exe,
                "args": [MCP_ARG],
                "env": {TASK_VAR: dir},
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
        let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params});
        let response = respond(&line.to_string(), dir).unwrap();
        serde_json::from_str(&response).unwrap()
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
        assert_eq!(respond(&note.to_string(), &dir), None);
        let tools = request(&dir, "tools/list", json!({}));
        let names: Vec<&str> = tools["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["propose_plan", "task_status"]);
        assert_eq!(request(&dir, "nope", json!({}))["error"]["code"], -32601);
        let broken: Value = serde_json::from_str(&respond("{", &dir).unwrap()).unwrap();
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
    fn config_runs_the_binary_with_the_task_folder() {
        let config: Value =
            serde_json::from_str(&config(Path::new("/Apps/plex"), Path::new("/t/PROJ-1"))).unwrap();
        let server = &config["mcpServers"]["plex"];
        assert_eq!(server["command"], "/Apps/plex");
        assert_eq!(server["args"], json!(["--mcp"]));
        assert_eq!(server["env"]["PLEX_TASK"], "/t/PROJ-1");
    }
}
