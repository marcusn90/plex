//! Claude Code hooks reporting an agent panel's status, current session and whether Claude quit:
//! `plex --hook` (run by Claude Code for each event) writes them to a small file the app
//! watches. No gpui.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// First argument that runs the binary as a hook instead of the app.
pub const HOOK_ARG: &str = "--hook";
/// First argument that runs the binary to tell whether a Claude session runs in the background
/// (see `run_background_session`).
pub const BACKGROUND_ARG: &str = "--background-session";
/// Environment variable naming the status file, set on the `claude` process; hooks inherit it.
pub const EVENTS_VAR: &str = "PLEX_EVENTS";

/// What an agent is doing, as far as its hooks tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Working,
    // Asking to run a tool, or asking the user a question (AskUserQuestion).
    NeedsPermission,
    // Finished its turn; waiting for the next prompt.
    Done,
}

impl Status {
    /// Tooltip for the status dot.
    pub fn label(self) -> &'static str {
        match self {
            Status::Working => "Working",
            Status::NeedsPermission => "Needs you: a permission or a question",
            Status::Done => "Done, waiting for you",
        }
    }
}

/// What an agent's hooks reported last: the contents of its status file.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    // `None` right after a session started or ended.
    pub status: Option<Status>,
    // Session Claude is in; differs from the one it was started with after `/clear`, `/resume`
    // or a fork.
    pub session: Option<Uuid>,
    // Claude quit (not just switched sessions); the panel is a plain shell now.
    #[serde(default)]
    pub ended: bool,
    // Done because Claude finished its turn (`Stop` / `StopFailure`), not because it went idle
    // after an interrupt (`idle_prompt`), which looks the same otherwise.
    #[serde(default)]
    pub stopped: bool,
    // What it's doing right now, from the tool it last started (`activity`); kept through the
    // turn, cleared when it ends.
    #[serde(default)]
    pub activity: Option<String>,
    // Its todo list's current item (Claude Code's `TodoWrite`), kept until the next prompt.
    #[serde(default)]
    pub todo: Option<Todo>,
    // What it asks the user (`AskUserQuestion`) while it waits for the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub questions: Vec<Question>,
    // Its session's transcript (JSONL), as Claude Code names it in the agent's own events;
    // kept from the report before through its subagents'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transcript: Option<PathBuf>,
}

/// The item of an agent's todo list it works on, with how far the list is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Todo {
    // E.g. "Adding the tests": the in-progress item's `activeForm`, else its `content`.
    pub text: String,
    pub done: usize,
    pub total: usize,
}

/// A question an agent asks the user with `AskUserQuestion`, as its terminal shows it: options
/// numbered from 1, then "Type something." for a free answer.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Question {
    pub question: String,
    #[serde(default)]
    pub header: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default)]
    pub description: String,
}

/// What a subagent of an agent is doing, as its hooks tell: the contents of its status file
/// (`subagent_file`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SubagentReport {
    pub status: Status,
    // E.g. "Explore", "general-purpose".
    #[serde(default)]
    pub agent_type: Option<String>,
    // What its parent asked it to do, from Claude Code's `meta.json` for it.
    #[serde(default)]
    pub description: Option<String>,
}

// The fields of a hook's input we use; Claude Code sends many more.
#[derive(Deserialize)]
struct HookInput {
    hook_event_name: String,
    // Not a UUID (or missing): the report just has no session.
    #[serde(default, deserialize_with = "uuid_or_none")]
    session_id: Option<Uuid>,
    #[serde(default)]
    notification_type: Option<String>,
    // PreToolUse's (and PostToolUse's).
    #[serde(default)]
    tool_name: Option<String>,
    #[serde(default)]
    tool_input: serde_json::Value,
    // Where Claude runs; file paths in the activity are shown relative to it.
    #[serde(default)]
    cwd: Option<PathBuf>,
    // SessionEnd's.
    #[serde(default)]
    reason: Option<String>,
    // Set on events from inside a subagent, and on SubagentStart / SubagentStop (fired in the
    // parent); missing for the agent's own (checked in Claude Code 2.1.308).
    #[serde(default)]
    agent_id: Option<String>,
    #[serde(default)]
    agent_type: Option<String>,
    // The agent's transcript; its subagents' files are in the folder of the same name.
    #[serde(default)]
    transcript_path: Option<PathBuf>,
}

fn uuid_or_none<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Uuid>, D::Error> {
    let text = Option::<String>::deserialize(de)?;
    Ok(text.and_then(|text| Uuid::parse_str(&text).ok()))
}

/// Claude Code's tool for asking the user a question (with choices) in its terminal.
const ASK_TOOL: &str = "AskUserQuestion";

/// Report after hook event `input` (JSON); `None` for events that change nothing.
#[cfg(test)]
fn report_after(input: &str) -> Option<Report> {
    report_for(&serde_json::from_str(input).ok()?)
}

/// The agent's report after hook event `input`; `None` for events that change nothing. A
/// subagent's events count too: while it works or waits for permission, so does the agent.
fn report_for(input: &HookInput) -> Option<Report> {
    let report = |status| Report {
        status,
        session: input.session_id,
        ended: false,
        stopped: false,
        activity: None,
        todo: None,
        questions: Vec::new(),
        transcript: (input.agent_id.is_none())
            .then(|| input.transcript_path.clone())
            .flatten(),
    };
    match input.hook_event_name.as_str() {
        // A tool ran, maybe after a permission prompt: working again.
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => {
            Some(report(Some(Status::Working)))
        }
        "PermissionRequest" => Some(report(Some(Status::NeedsPermission))),
        // Claude asks the user a question and waits for the answer. In most permission modes a
        // PermissionRequest follows too, but not when permissions are skipped. Any other tool
        // starting: working on it. A PermissionRequest for it comes after, so it still wins.
        "PreToolUse" => {
            let tool = input.tool_name.as_deref().unwrap_or_default();
            let status = match tool {
                ASK_TOOL => Status::NeedsPermission,
                _ => Status::Working,
            };
            let activity = activity(tool, &input.tool_input, input.cwd.as_deref());
            // A subagent's tools show as its own: "Explore: Reading src/x.rs".
            let activity = match input.agent_type.as_deref() {
                Some(kind) if input.agent_id.is_some() && !kind.is_empty() => {
                    activity.map(|activity| clean(&format!("{kind}: {activity}")))
                }
                _ => activity,
            };
            Some(Report {
                activity,
                questions: match tool {
                    ASK_TOOL => questions(&input.tool_input),
                    _ => Vec::new(),
                },
                ..report(Some(status))
            })
        }
        "Stop" | "StopFailure" => Some(Report {
            stopped: true,
            ..report(Some(Status::Done))
        }),
        "SessionStart" => Some(report(None)),
        // `/clear` and `/resume` end a session too, then start the next one: Claude goes on.
        "SessionEnd" => Some(Report {
            ended: !matches!(input.reason.as_deref(), Some("clear" | "resume")),
            ..report(None)
        }),
        "Notification" => match input.notification_type.as_deref() {
            Some("permission_prompt") => Some(report(Some(Status::NeedsPermission))),
            // An interrupt (esc) fires no Stop; this comes ~60s later and corrects "working".
            Some("idle_prompt") => Some(report(Some(Status::Done))),
            _ => None,
        },
        _ => None,
    }
}

// Whether hook event `name` goes on with the turn, so the activity from the last PreToolUse still
// holds; the others start or end one.
fn keeps_activity(name: &str) -> bool {
    matches!(
        name,
        "PostToolUse" | "PostToolUseFailure" | "PermissionRequest" | "Notification"
    )
}

// Whether hook event `name` leaves the question asked by the last PreToolUse unanswered: its
// permission prompt and notification come while it waits; anything else means it moved on.
fn keeps_questions(name: &str) -> bool {
    matches!(name, "PermissionRequest" | "Notification")
}

// Whether hook event `name` starts afresh, so the todo list of before no longer says what it
// works on: a new prompt, or another session.
fn clears_todo(name: &str) -> bool {
    matches!(name, "UserPromptSubmit" | "SessionStart" | "SessionEnd")
}

/// The item in progress of a `TodoWrite` call's `input` (`todos: [{content, status,
/// activeForm}]`) with the list's counts; `None` when none is in progress.
fn todo(input: &serde_json::Value) -> Option<Todo> {
    let todos = input["todos"].as_array()?;
    let done = todos
        .iter()
        .filter(|todo| todo["status"] == "completed")
        .count();
    let current = todos.iter().find(|todo| todo["status"] == "in_progress")?;
    let text = [&current["activeForm"], &current["content"]]
        .into_iter()
        .filter_map(|text| text.as_str())
        .map(clean)
        .find(|text| !text.is_empty())?;
    Some(Todo {
        text,
        done,
        total: todos.len(),
    })
}

// At most this many questions and options each are kept: Claude Code asks up to 4 with up to 4
// options; more would be odd input, and an option's number must stay one digit.
const MAX_QUESTIONS: usize = 4;
const MAX_OPTIONS: usize = 8;
/// Longest question text kept, in chars; it's shown wrapped.
const QUESTION_MAX: usize = 500;

/// The questions of an `AskUserQuestion` call's `input`, cleaned and limited: it's agent text.
fn questions(input: &serde_json::Value) -> Vec<Question> {
    let text = |value: &serde_json::Value, max| clean_to(value.as_str().unwrap_or_default(), max);
    let Some(questions) = input["questions"].as_array() else {
        return Vec::new();
    };
    questions
        .iter()
        .take(MAX_QUESTIONS)
        .filter_map(|question| {
            let options = question["options"]
                .as_array()
                .map_or(&[][..], Vec::as_slice);
            let options = options
                .iter()
                .take(MAX_OPTIONS)
                .map(|option| QuestionOption {
                    label: text(&option["label"], ACTIVITY_MAX),
                    description: text(&option["description"], ACTIVITY_MAX * 2),
                })
                .collect();
            let asked = text(&question["question"], QUESTION_MAX);
            (!asked.is_empty()).then(|| Question {
                question: asked,
                header: text(&question["header"], ACTIVITY_MAX),
                options,
                multi_select: question["multiSelect"].as_bool().unwrap_or(false),
            })
        })
        .collect()
}

/// The programs shell `command` runs, with their subcommand, e.g. "make fmt, cargo clippy" for
/// `cd /x; make fmt >/dev/null && cargo clippy -- -D warnings`: not the command itself, whose
/// paths and flags make a poor line. `cd`s and env assignments are left out, and a pipeline is
/// its first program; `None` when nothing's left.
fn programs(command: &str) -> Option<String> {
    let word = |word: &str, extra: &[char]| {
        word.chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c) || extra.contains(&c))
    };
    // A `\` line continuation goes on with the same program; quoted text (a commit message…)
    // is dropped, as its `;` or `|` don't split commands.
    let mut quote = None;
    let command: String = command
        .replace("\\\n", " ")
        .chars()
        .filter(|&c| match quote {
            Some(open) => {
                quote = (c != open).then_some(open);
                false
            }
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                false
            }
            None => true,
        })
        .collect();
    let mut found: Vec<String> = Vec::new();
    for part in command.split(['\n', ';']).flat_map(|part| part.split("&&")) {
        let pipeline = part.split("||").flat_map(|part| part.split('|').next());
        for segment in pipeline {
            let mut words = segment
                .split_whitespace()
                .skip_while(|word| word.contains('='));
            let Some(program) = words.next() else {
                continue;
            };
            let program = program.rsplit('/').next().unwrap_or(program);
            // A subshell, a `$(…)`, … aren't a program.
            if program == "cd" || program.starts_with('-') || !word(program, &['.', '+']) {
                continue;
            }
            let mut line = program.to_string();
            // A plain lowercase word after it is a subcommand (`cargo test`), not a flag or path.
            if let Some(sub) = words
                .next()
                .filter(|sub| sub.starts_with(|c: char| c.is_ascii_lowercase()) && word(sub, &[]))
            {
                line = format!("{line} {sub}");
            }
            if !found.contains(&line) {
                found.push(line);
            }
        }
    }
    (!found.is_empty()).then(|| found.join(", "))
}

/// Longest activity line, in chars; the task view truncates it further to fit.
const ACTIVITY_MAX: usize = 100;

/// `text` as one short line: control chars (newlines too) as spaces, runs of whitespace as one,
/// at most `ACTIVITY_MAX` chars (cut with "…"). For text from agents, which is untrusted.
pub fn clean(text: &str) -> String {
    clean_to(text, ACTIVITY_MAX)
}

/// `clean` with at most `max` chars.
pub(crate) fn clean_to(text: &str, max: usize) -> String {
    let words = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty());
    let line = words.collect::<Vec<_>>().join(" ");
    if line.chars().nth(max).is_none() {
        return line;
    }
    // Room for the "…".
    let end = line.char_indices().nth(max - 1).map_or(0, |(end, _)| end);
    format!("{}…", &line[..end])
}

/// A short line on what tool `tool` called with `input` does, e.g. "Editing src/x.rs" (paths
/// relative to `cwd` when inside it); `None` without a tool name.
pub(crate) fn activity(
    tool: &str,
    input: &serde_json::Value,
    cwd: Option<&Path>,
) -> Option<String> {
    let field = |name: &str| {
        input[name]
            .as_str()
            .map(str::trim)
            .filter(|text| !text.is_empty())
    };
    let path = |name: &str| {
        let path = Path::new(field(name)?);
        let path = cwd
            .and_then(|cwd| path.strip_prefix(cwd).ok())
            .filter(|rel| !rel.as_os_str().is_empty())
            .unwrap_or(path);
        Some(path.display().to_string())
    };
    let with = |verb: &str, what: Option<String>| match what {
        Some(what) => format!("{verb} {what}"),
        None => verb.to_string(),
    };
    let line = match tool {
        "" => return None,
        "Edit" | "Write" | "MultiEdit" => with("Editing", path("file_path")),
        "NotebookEdit" => with("Editing", path("notebook_path")),
        "Read" => with("Reading", path("file_path")),
        // Claude Code's own description of the command, else the programs it runs.
        "Bash" => match field("description") {
            Some(description) => format!("Running: {description}"),
            None => with("Running", field("command").and_then(programs)),
        },
        "Grep" | "Glob" => with("Searching", field("pattern").map(String::from)),
        "Agent" | "Task" => with("Subagent:", field("description").map(String::from)),
        "WebFetch" => {
            let url = field("url").unwrap_or_default();
            let host = url.split_once("://").map_or(url, |(_, rest)| rest);
            let host = host.split(['/', '?', '#']).next().unwrap_or_default();
            with("Fetching", (!host.is_empty()).then(|| host.to_string()))
        }
        "WebSearch" => with("Searching the web:", field("query").map(String::from)),
        ASK_TOOL => {
            let question = input["questions"][0]["question"].as_str();
            with("Asking:", question.map(String::from))
        }
        "TodoWrite" => "Updating its todo list".to_string(),
        "mcp__plex__write_summary" => "Writing its summary".to_string(),
        "mcp__plex__report_progress" => "Reporting progress".to_string(),
        "mcp__plex__propose_plan" => "Proposing a plan".to_string(),
        "mcp__plex__task_status" => "Checking the agents".to_string(),
        "mcp__plex__propose_task" => "Proposing a task".to_string(),
        "mcp__plex__propose_tasks" => "Proposing tasks".to_string(),
        "mcp__plex__update_task" => "Updating a task".to_string(),
        "mcp__plex__accept_tasks" => "Accepting tasks".to_string(),
        "mcp__plex__discard_tasks" => "Discarding tasks".to_string(),
        "mcp__plex__start_tasks" => "Starting tasks".to_string(),
        "mcp__plex__run_chain" => "Running a chain of tasks".to_string(),
        "mcp__plex__open_task" => "Showing a task".to_string(),
        "mcp__plex__notify_user" => "Notifying the user".to_string(),
        other => other.to_string(),
    };
    Some(clean(&line))
}

/// Subagent `agent_id` of the agent and its status after hook event `input`; `None` for events
/// that aren't about a subagent or change nothing.
fn subagent_status(input: &HookInput) -> Option<(&str, Status)> {
    let id = input.agent_id.as_deref()?;
    let status = match input.hook_event_name.as_str() {
        "SubagentStart" | "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => {
            Status::Working
        }
        "PermissionRequest" => Status::NeedsPermission,
        "Notification" if input.notification_type.as_deref() == Some("permission_prompt") => {
            Status::NeedsPermission
        }
        "SubagentStop" => Status::Done,
        _ => return None,
    };
    Some((id, status))
}

/// Hook mode: reads the event from stdin and writes the report to `$PLEX_EVENTS`. Never fails
/// Claude Code's turn: errors only go to stderr, and nothing is printed to stdout, which
/// Claude Code would add to the conversation for some events.
pub fn run() {
    let mut input = String::new();
    let result = std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|err| err.to_string())
        .and_then(|_| {
            let file = std::env::var_os(EVENTS_VAR).ok_or(format!("{EVENTS_VAR} isn't set"))?;
            handle(&input, Path::new(&file)).map_err(|err| err.to_string())
        });
    if let Err(err) = result {
        eprintln!("plex hook: {err}");
    }
}

/// `plex --background-session <claude> <session>`: prints the short id of Claude session
/// `<session>` and exits 0 if it runs in the background (left running when its terminal
/// closed, e.g. when Plex quit), so the panel attaches to it instead of resuming it, which
/// Claude Code refuses then; exits 1 otherwise or on any error.
pub fn run_background_session() -> ! {
    let args: Vec<String> = std::env::args().skip(2).collect();
    let id = match args.as_slice() {
        [claude, session] => Uuid::parse_str(session)
            .ok()
            .and_then(|session| background_session(claude, session)),
        _ => None,
    };
    match id {
        Some(id) => {
            println!("{id}");
            std::process::exit(0)
        }
        None => std::process::exit(1),
    }
}

/// Short id of Claude session `session` if it runs in the background, from `<claude> agents
/// --json`. Runs Claude Code.
pub fn background_session(claude: &str, session: Uuid) -> Option<String> {
    let output = std::process::Command::new(claude)
        .args(["agents", "--json"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    background_id(&String::from_utf8_lossy(&output.stdout), session)
}

/// Short id of `session` in `claude agents --json` output `json`, if it's a background one.
/// Only plain ids, as the shell gets it back.
fn background_id(json: &str, session: Uuid) -> Option<String> {
    #[derive(Deserialize)]
    struct Running {
        id: Option<String>,
        #[serde(rename = "sessionId")]
        session: Option<String>,
        kind: Option<String>,
    }
    let running: Vec<Running> = serde_json::from_str(json).ok()?;
    let session = session.to_string();
    let found = running.into_iter().find(|running| {
        running.session.as_deref() == Some(session.as_str())
            && running.kind.as_deref() == Some("background")
    })?;
    found
        .id
        .filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()))
}

/// Writes the agent's report after hook event `input` to `file`, and a subagent's to its own
/// file next to it (`subagent_file`), unless the event changes nothing. A new prompt to the
/// agent itself clears its finished subagents.
pub fn handle(input: &str, file: &Path) -> std::io::Result<()> {
    let Ok(input) = serde_json::from_str::<HookInput>(input) else {
        return Ok(());
    };
    if let Some(mut report) = report_for(&input) {
        let name = input.hook_event_name.as_str();
        let old = read(file);
        if keeps_activity(name) {
            report.activity = old.as_ref().and_then(|old| old.activity.clone());
        }
        if keeps_questions(name) {
            report.questions = old.as_ref().map_or(Vec::new(), |old| old.questions.clone());
        }
        if report.transcript.is_none() {
            report.transcript = old.as_ref().and_then(|old| old.transcript.clone());
        }
        // The agent's own list; a subagent's would say less about the agent's work.
        report.todo = match input.tool_name.as_deref() {
            Some("TodoWrite") if name == "PreToolUse" && input.agent_id.is_none() => {
                todo(&input.tool_input)
            }
            _ if clears_todo(name) => None,
            _ => old.and_then(|old| old.todo),
        };
        write(file, &serde_json::to_string(&report)?)?;
    }
    // Only subagents with a type (Explore, general-purpose, ...): Claude Code's own helpers
    // (e.g. naming the session) start as subagents with an empty one and no files of theirs.
    let agent_type = input.agent_type.clone().filter(|kind| !kind.is_empty());
    if let Some((id, status)) = subagent_status(&input)
        && let Some(sub_file) = subagent_file(file, id)
        && (sub_file.exists() || input.hook_event_name == "SubagentStart" && agent_type.is_some())
    {
        // Its type and description come with its first events; kept from the file after that.
        let old = read_subagent(&sub_file);
        let old = old.as_ref();
        let report = SubagentReport {
            status,
            agent_type: agent_type.or_else(|| old.and_then(|old| old.agent_type.clone())),
            description: old.and_then(|old| old.description.clone()).or_else(|| {
                let transcript = input.transcript_path.as_deref()?;
                meta_description(transcript, id)
            }),
        };
        write(&sub_file, &serde_json::to_string(&report)?)?;
    }
    if input.hook_event_name == "UserPromptSubmit"
        && input.agent_id.is_none()
        && let Some(dir) = file.parent()
    {
        let stem = file
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or_default();
        for (_, sub_file) in subagent_files(dir, stem) {
            if read_subagent(&sub_file).is_some_and(|sub| sub.status == Status::Done) {
                let _ = std::fs::remove_file(sub_file);
            }
        }
    }
    Ok(())
}

// Writes `json` to `file` whole, then renames it over the old one, so the app never reads half.
fn write(file: &Path, json: &str) -> std::io::Result<()> {
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, file)
}

/// Status file of subagent `id` of the agent whose status file is `file`:
/// `<launched>.agent-<id>.json` next to it. `None` for an id that isn't plain letters and digits,
/// as it becomes part of a file name.
pub fn subagent_file(file: &Path, id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    let stem = file.file_stem()?.to_str()?;
    Some(file.with_file_name(format!("{stem}.agent-{id}.json")))
}

/// The status files of subagents in `dir` of the agent started with `launched` (its status
/// file's stem), with their ids. Does IO.
pub fn subagent_files(dir: &Path, launched: &str) -> Vec<(String, PathBuf)> {
    let prefix = format!("{launched}.agent-");
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let id = name
                .strip_prefix(&prefix)?
                .strip_suffix(".json")?
                .to_string();
            Some((id, entry.path()))
        })
        .collect();
    files.sort();
    files
}

/// Subagent report in `file`; `None` when it's missing or unreadable.
pub fn read_subagent(file: &Path) -> Option<SubagentReport> {
    let text = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&text).ok()
}

// What the parent asked subagent `id` to do, from Claude Code's
// `<transcript without .jsonl>/subagents/agent-<id>.meta.json`; `None` until it's written.
fn meta_description(transcript: &Path, id: &str) -> Option<String> {
    let meta = transcript
        .with_extension("")
        .join("subagents")
        .join(format!("agent-{id}.meta.json"));
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(meta).ok()?).ok()?;
    let description = meta["description"].as_str()?.trim();
    (!description.is_empty()).then(|| description.to_string())
}

/// Report in `file`; `None` when it's missing or unreadable.
pub fn read(file: &Path) -> Option<Report> {
    let text = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&text).ok()
}

/// `agents` in the app's data folder.
pub fn events_dir() -> Option<PathBuf> {
    Some(crate::paths::app_data_dir()?.join("agents"))
}

/// Status file of the agent panel started with `session` (it keeps the name when Claude
/// switches sessions).
pub fn events_file(dir: &Path, session: Uuid) -> PathBuf {
    dir.join(format!("{session}.json"))
}

/// Deletes the status files left in `dir` by panels closed with their workspace or by a crash.
/// Call at startup, before any agent runs: restored agents' hooks write theirs anew.
pub fn remove_leftovers(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// `claude --settings` JSON running `exe --hook` on the events that change the status, and
/// before every tool (PreToolUse), for the activity line.
pub fn settings(exe: &Path) -> String {
    // Exec form (`args`): no shell between Claude Code and the hook. Not async, so a Stop can't
    // be overtaken by the PostToolUse before it.
    let hook = serde_json::json!([{
        "hooks": [{
            "type": "command",
            "command": exe,
            "args": [HOOK_ARG],
            "timeout": 5,
        }]
    }]);
    let events = [
        "SessionStart",
        "SessionEnd",
        "UserPromptSubmit",
        "PostToolUse",
        "PostToolUseFailure",
        "PermissionRequest",
        "Notification",
        "Stop",
        "StopFailure",
        "SubagentStart",
        "SubagentStop",
        // Every tool, so the task view shows what each agent is doing: one more run of the hook
        // per tool call, ~6ms each (release build on an M-series Mac, 100 runs; a bare
        // `/usr/bin/true` takes ~2ms), as `--hook` returns before the app starts.
        "PreToolUse",
    ];
    let hooks: serde_json::Map<_, _> = events
        .into_iter()
        .map(|event| (event.to_string(), hook.clone()))
        .collect();
    // No "Co-Authored-By: Claude" trailer on commits or PRs: the user doesn't want it in their
    // history. `includeCoAuthoredBy` is the older key, for Claude Code versions before
    // `attribution`.
    serde_json::json!({
        "hooks": hooks,
        "attribution": { "commit": "", "pr": "" },
        "includeCoAuthoredBy": false,
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SESSION: &str = "67e55044-10b1-426f-9247-bb680e5fe0c8";

    fn event(name: &str) -> String {
        format!(r#"{{"session_id":"{SESSION}","hook_event_name":"{name}","cwd":"/tmp"}}"#)
    }

    fn status(input: &str) -> Option<Option<Status>> {
        report_after(input).map(|report| report.status)
    }

    #[test]
    fn events_map_to_statuses() {
        assert_eq!(
            status(&event("UserPromptSubmit")),
            Some(Some(Status::Working))
        );
        assert_eq!(status(&event("PostToolUse")), Some(Some(Status::Working)));
        assert_eq!(
            status(&event("PermissionRequest")),
            Some(Some(Status::NeedsPermission))
        );
        assert_eq!(status(&event("Stop")), Some(Some(Status::Done)));
        assert_eq!(status(&event("SessionStart")), Some(None));
        // A tool starting: working on it.
        assert_eq!(status(&event("PreToolUse")), Some(Some(Status::Working)));
        // Events it doesn't use, and input that isn't a hook event, change nothing.
        assert_eq!(status(&event("SubagentStart")), None);
        assert_eq!(status("not json"), None);
    }

    #[test]
    fn asking_the_user_a_question_needs_them() {
        // As Claude Code 2.1.308 sends it (auto mode): PreToolUse, then PermissionRequest, then
        // a permission_prompt notification, all while the question waits.
        let ask = |name: &str| {
            format!(
                r#"{{"session_id":"{SESSION}","hook_event_name":"{name}",
                "tool_name":"AskUserQuestion","tool_input":{{"questions":[]}}}}"#
            )
        };
        assert_eq!(
            status(&ask("PreToolUse")),
            Some(Some(Status::NeedsPermission))
        );
        assert_eq!(
            status(&ask("PermissionRequest")),
            Some(Some(Status::NeedsPermission))
        );
        // Answered: working again.
        assert_eq!(status(&ask("PostToolUse")), Some(Some(Status::Working)));
        // Other tools starting: working.
        let read = r#"{"hook_event_name":"PreToolUse","tool_name":"Read"}"#;
        assert_eq!(status(read), Some(Some(Status::Working)));
    }

    #[test]
    fn notifications_map_by_type() {
        let notification = |kind: &str| {
            format!(r#"{{"hook_event_name":"Notification","notification_type":"{kind}"}}"#)
        };
        assert_eq!(
            status(&notification("permission_prompt")),
            Some(Some(Status::NeedsPermission))
        );
        assert_eq!(
            status(&notification("idle_prompt")),
            Some(Some(Status::Done))
        );
        assert_eq!(status(&notification("auth_success")), None);
    }

    #[test]
    fn only_stop_means_the_turn_finished() {
        let stopped = |input: &str| report_after(input).unwrap().stopped;
        assert!(stopped(&event("Stop")));
        assert!(stopped(&event("StopFailure")));
        // Idle after an interrupt (no Stop came), or ~60s after a Stop: done, but not stopped,
        // so it differs from the Stop's report without counting as another finish.
        let idle = r#"{"hook_event_name":"Notification","notification_type":"idle_prompt"}"#;
        assert_eq!(report_after(idle).unwrap().status, Some(Status::Done));
        assert!(!stopped(idle));
        for name in [
            "UserPromptSubmit",
            "PostToolUse",
            "PermissionRequest",
            "SessionStart",
        ] {
            assert!(!stopped(&event(name)), "{name}");
        }
        // Status files written before the field existed still read.
        let old: Report = serde_json::from_str(r#"{"status":"done","session":null}"#).unwrap();
        assert!(!old.stopped);
    }

    #[test]
    fn reports_carry_the_current_session() {
        let session = Uuid::parse_str(SESSION).unwrap();
        assert_eq!(report_after(&event("Stop")).unwrap().session, Some(session));
        // Anything but a UUID isn't taken as a session.
        let odd = r#"{"session_id":"../x","hook_event_name":"Stop"}"#;
        assert_eq!(report_after(odd).unwrap().session, None);
    }

    #[test]
    fn session_end_is_a_quit_unless_claude_switches_sessions() {
        let end = |reason: &str| {
            let input = format!(r#"{{"hook_event_name":"SessionEnd","reason":"{reason}"}}"#);
            report_after(&input).unwrap()
        };
        for reason in ["prompt_input_exit", "logout", "other"] {
            assert!(end(reason).ended, "{reason}");
        }
        for reason in ["clear", "resume"] {
            assert!(!end(reason).ended, "{reason}");
            assert_eq!(end(reason).status, None);
        }
    }

    #[test]
    fn handle_writes_status_file_and_skips_unused_events() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = events_file(&dir, Uuid::new_v4());
        let status = |file: &Path| read(file).and_then(|report| report.status);

        assert_eq!(read(&file), None);
        handle(&event("UserPromptSubmit"), &file).unwrap();
        assert_eq!(status(&file), Some(Status::Working));
        handle(&event("PreToolUse"), &file).unwrap();
        assert_eq!(status(&file), Some(Status::Working));
        handle(&event("Stop"), &file).unwrap();
        assert_eq!(status(&file), Some(Status::Done));
        handle(&event("SessionStart"), &file).unwrap();
        assert_eq!(status(&file), None);
        // No temp files left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_report_names_the_agents_transcript_not_a_subagents() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = events_file(&dir, Uuid::new_v4());
        let at = |path: &str, extra: &str| {
            format!(r#"{{"hook_event_name":"PostToolUse","transcript_path":"{path}"{extra}}}"#)
        };
        let transcript = |file: &Path| read(file).and_then(|report| report.transcript);
        handle(&at("/t/a.jsonl", ""), &file).unwrap();
        assert_eq!(transcript(&file), Some(PathBuf::from("/t/a.jsonl")));
        handle(
            &at("/t/sub.jsonl", r#","agent_id":"x1","agent_type":"Explore""#),
            &file,
        )
        .unwrap();
        assert_eq!(transcript(&file), Some(PathBuf::from("/t/a.jsonl")));
        handle(&event("Stop"), &file).unwrap();
        assert_eq!(transcript(&file), Some(PathBuf::from("/t/a.jsonl")));
        // After `/clear`: the new session's.
        handle(&at("/t/b.jsonl", ""), &file).unwrap();
        assert_eq!(transcript(&file), Some(PathBuf::from("/t/b.jsonl")));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn subagents_get_status_files_of_their_own() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        let transcript = dir.join("project").join(format!("{SESSION}.jsonl"));
        let subagents = transcript.with_extension("").join("subagents");
        std::fs::create_dir_all(&subagents).unwrap();
        let launched = Uuid::new_v4();
        let file = events_file(&dir, launched);
        let sub = |name: &str, id: &str, extra: &str| {
            format!(
                r#"{{"session_id":"{SESSION}","hook_event_name":"{name}","agent_id":"{id}",
                "transcript_path":"{}"{extra}}}"#,
                transcript.display()
            )
        };
        let read = |id: &str| read_subagent(&subagent_file(&file, id).unwrap());

        // Started (in the parent), before Claude Code wrote its meta: no description yet.
        handle(
            &sub("SubagentStart", "a1", r#","agent_type":"Explore""#),
            &file,
        )
        .unwrap();
        let started = read("a1").unwrap();
        assert_eq!(started.status, Status::Working);
        assert_eq!(started.agent_type.as_deref(), Some("Explore"));
        assert_eq!(started.description, None);
        // Starting it changes nothing for the agent itself.
        assert!(!file.exists());

        // Its own events: the description comes from the meta once it's there; the agent
        // waits for permission with it.
        let meta = r#"{"agentType":"Explore","description":"Find the login code"}"#;
        std::fs::write(subagents.join("agent-a1.meta.json"), meta).unwrap();
        handle(&sub("PermissionRequest", "a1", ""), &file).unwrap();
        let waiting = read("a1").unwrap();
        assert_eq!(waiting.status, Status::NeedsPermission);
        assert_eq!(waiting.agent_type.as_deref(), Some("Explore"));
        assert_eq!(waiting.description.as_deref(), Some("Find the login code"));
        assert_eq!(read_status(&file), Some(Status::NeedsPermission));

        handle(&sub("SubagentStop", "a1", ""), &file).unwrap();
        assert_eq!(read("a1").unwrap().status, Status::Done);
        handle(
            &sub("SubagentStart", "b2", r#","agent_type":"Explore""#),
            &file,
        )
        .unwrap();
        let ids: Vec<String> = subagent_files(&dir, &launched.to_string())
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        assert_eq!(ids, ["a1", "b2"]);

        // The next prompt to the agent itself clears the finished one, not the running one.
        handle(&event("UserPromptSubmit"), &file).unwrap();
        assert_eq!(read("a1"), None);
        assert_eq!(read("b2").unwrap().status, Status::Working);

        // Claude Code's own helpers (no type) aren't listed, nor events of a subagent never
        // seen starting.
        handle(&sub("SubagentStart", "c3", r#","agent_type":"""#), &file).unwrap();
        handle(&sub("SubagentStart", "d4", ""), &file).unwrap();
        handle(&sub("SubagentStop", "d4", r#","agent_type":"""#), &file).unwrap();
        handle(&sub("PostToolUse", "e5", ""), &file).unwrap();
        assert_eq!(read("c3"), None);
        assert_eq!(read("d4"), None);
        assert_eq!(read("e5"), None);

        // Ids that aren't plain become no file name.
        assert_eq!(subagent_file(&file, "../x"), None);
        assert_eq!(subagent_file(&file, ""), None);
        handle(&sub("SubagentStart", "../x", ""), &file).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn activity_of(tool: &str, input: serde_json::Value) -> Option<String> {
        activity(tool, &input, Some(Path::new("/repo")))
    }

    #[test]
    fn activity_says_what_the_tool_does() {
        use serde_json::json;
        let file = |path: &str| json!({ "file_path": path });
        assert_eq!(
            activity_of("Edit", file("/repo/src/x.rs")).as_deref(),
            Some("Editing src/x.rs")
        );
        assert_eq!(
            activity_of("Write", file("/repo/a.md")).as_deref(),
            Some("Editing a.md")
        );
        // Outside the folder Claude runs in: the whole path.
        assert_eq!(
            activity_of("Read", file("/elsewhere/y.rs")).as_deref(),
            Some("Reading /elsewhere/y.rs")
        );
        // A sibling folder sharing the name's start isn't inside.
        assert_eq!(
            activity_of("Read", file("/repo2/y.rs")).as_deref(),
            Some("Reading /repo2/y.rs")
        );
        let notebook = json!({ "notebook_path": "/repo/n.ipynb" });
        assert_eq!(
            activity_of("NotebookEdit", notebook).as_deref(),
            Some("Editing n.ipynb")
        );
        let bash = json!({ "command": "cargo test", "description": "Run the tests" });
        assert_eq!(
            activity_of("Bash", bash).as_deref(),
            Some("Running: Run the tests")
        );
        // Without one, the programs it runs: no paths, flags or redirections.
        let bash = json!({
            "command": "cd /repo/.claude/worktrees/t-1; make fmt >/dev/null 2>&1 && \
                FOO=1 cargo clippy --all-targets -- -D warnings | tail -5\ncargo test \\\n  --all"
        });
        assert_eq!(
            activity_of("Bash", bash).as_deref(),
            Some("Running make fmt, cargo clippy, cargo test")
        );
        let bash = json!({ "command": "git commit -m \"a; b | c\" || /usr/bin/true" });
        assert_eq!(
            activity_of("Bash", bash).as_deref(),
            Some("Running git commit, true")
        );
        let bash = json!({ "command": "cd /repo" });
        assert_eq!(activity_of("Bash", bash).as_deref(), Some("Running"));
        assert_eq!(
            activity_of("Grep", json!({ "pattern": "fn main" })).as_deref(),
            Some("Searching fn main")
        );
        assert_eq!(
            activity_of("Glob", json!({ "pattern": "**/*.rs" })).as_deref(),
            Some("Searching **/*.rs")
        );
        let agent = json!({ "description": "Find the login code", "subagent_type": "Explore" });
        assert_eq!(
            activity_of("Agent", agent).as_deref(),
            Some("Subagent: Find the login code")
        );
        let fetch = json!({ "url": "https://docs.rs/gpui/latest?x=1" });
        assert_eq!(
            activity_of("WebFetch", fetch).as_deref(),
            Some("Fetching docs.rs")
        );
        assert_eq!(
            activity_of("WebSearch", json!({ "query": "gpui list" })).as_deref(),
            Some("Searching the web: gpui list")
        );
        let ask = json!({ "questions": [{ "question": "Which one?", "options": [] }] });
        assert_eq!(
            activity_of("AskUserQuestion", ask).as_deref(),
            Some("Asking: Which one?")
        );
        assert_eq!(
            activity_of("mcp__plex__write_summary", json!({})).as_deref(),
            Some("Writing its summary")
        );
        assert_eq!(
            activity_of("TodoWrite", json!({})).as_deref(),
            Some("Updating its todo list")
        );
        assert_eq!(activity_of("Skill", json!({})).as_deref(), Some("Skill"));
        // Missing fields: just the verb; no tool: nothing.
        assert_eq!(activity_of("Edit", json!({})).as_deref(), Some("Editing"));
        assert_eq!(
            activity_of("Bash", json!({ "command": 3 })).as_deref(),
            Some("Running")
        );
        assert_eq!(activity_of("", json!({})), None);
    }

    #[test]
    fn activity_is_one_short_line() {
        assert_eq!(clean("  a\n\tb\u{1b}[31m  c\r"), "a b [31m c");
        let long = "é".repeat(150);
        let line = clean(&long);
        assert_eq!(line.chars().count(), ACTIVITY_MAX);
        assert!(line.ends_with('…'));
        assert_eq!(clean(&"x".repeat(ACTIVITY_MAX)), "x".repeat(ACTIVITY_MAX));
        // A path with a newline in it stays on one line.
        let edit = serde_json::json!({ "file_path": "/repo/a\nb.rs" });
        assert_eq!(activity_of("Edit", edit).as_deref(), Some("Editing a b.rs"));
    }

    #[test]
    fn activity_lasts_through_the_turn() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = events_file(&dir, Uuid::new_v4());
        let activity = |file: &Path| read(file).and_then(|report| report.activity);
        let pre = |tool: &str, input: &str, extra: &str| {
            format!(
                r#"{{"hook_event_name":"PreToolUse","cwd":"/repo","tool_name":"{tool}",
                "tool_input":{input}{extra}}}"#
            )
        };

        handle(&event("UserPromptSubmit"), &file).unwrap();
        assert_eq!(activity(&file), None);
        handle(&pre("Edit", r#"{"file_path":"/repo/src/x.rs"}"#, ""), &file).unwrap();
        assert_eq!(activity(&file).as_deref(), Some("Editing src/x.rs"));
        // The tool's permission prompt and its end keep it.
        handle(&event("PermissionRequest"), &file).unwrap();
        assert_eq!(read_status(&file), Some(Status::NeedsPermission));
        assert_eq!(activity(&file).as_deref(), Some("Editing src/x.rs"));
        handle(&event("PostToolUse"), &file).unwrap();
        assert_eq!(read_status(&file), Some(Status::Working));
        assert_eq!(activity(&file).as_deref(), Some("Editing src/x.rs"));
        // A subagent's tool shows with its type.
        let sub = r#","agent_id":"a1","agent_type":"Explore""#;
        handle(&pre("Read", r#"{"file_path":"/repo/y.rs"}"#, sub), &file).unwrap();
        assert_eq!(activity(&file).as_deref(), Some("Explore: Reading y.rs"));
        // The turn ends: no stale line.
        handle(&event("Stop"), &file).unwrap();
        assert_eq!(activity(&file), None);
        for name in ["UserPromptSubmit", "SessionStart", "SessionEnd"] {
            handle(&pre("Read", "{}", ""), &file).unwrap();
            assert!(activity(&file).is_some());
            handle(&event(name), &file).unwrap();
            assert_eq!(activity(&file), None, "{name}");
        }
        // Status files written before the field existed still read.
        let old: Report = serde_json::from_str(r#"{"status":"working","session":null}"#).unwrap();
        assert_eq!(old.activity, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn todo_list_says_what_it_works_on_until_the_next_prompt() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = events_file(&dir, Uuid::new_v4());
        let todo = |file: &Path| read(file).and_then(|report| report.todo);
        // As Claude Code 2.1.308's TodoWrite takes it.
        let todos = |extra: &str| {
            format!(
                r#"{{"hook_event_name":"PreToolUse","tool_name":"TodoWrite","tool_input":{{"todos":[
                {{"content":"Add the hook","status":"completed","activeForm":"Adding the hook"}},
                {{"content":"Add tests","status":"in_progress","activeForm":"Adding\nthe tests"}},
                {{"content":"Update docs","status":"pending","activeForm":"Updating docs"}}
                ]}}{extra}}}"#
            )
        };

        handle(&event("UserPromptSubmit"), &file).unwrap();
        handle(&todos(""), &file).unwrap();
        let expected = Todo {
            text: "Adding the tests".into(),
            done: 1,
            total: 3,
        };
        assert_eq!(todo(&file), Some(expected.clone()));
        // Kept through other tools, permission prompts and the end of the turn.
        let read_tool = r#"{"hook_event_name":"PreToolUse","tool_name":"Read","tool_input":{}}"#;
        for input in [
            read_tool.to_string(),
            event("PermissionRequest"),
            event("PostToolUse"),
            event("Stop"),
        ] {
            handle(&input, &file).unwrap();
            assert_eq!(todo(&file), Some(expected.clone()), "{input}");
        }
        // A subagent's list isn't the agent's.
        handle(&todos(r#","agent_id":"a1","agent_type":"Explore""#), &file).unwrap();
        assert_eq!(todo(&file), Some(expected.clone()));
        // A new prompt or session starts afresh.
        for name in ["UserPromptSubmit", "SessionStart", "SessionEnd"] {
            handle(&todos(""), &file).unwrap();
            handle(&event(name), &file).unwrap();
            assert_eq!(todo(&file), None, "{name}");
        }
        std::fs::remove_dir_all(&dir).unwrap();

        // No item in progress (all done, or not started): nothing to show. `content` when it
        // has no `activeForm`.
        let of = |todos: serde_json::Value| super::todo(&serde_json::json!({ "todos": todos }));
        let item = |status: &str| serde_json::json!({"content": "Fix it", "status": status});
        assert_eq!(
            of(serde_json::json!([item("completed"), item("pending")])),
            None
        );
        assert_eq!(
            of(serde_json::json!([item("in_progress")])),
            Some(Todo {
                text: "Fix it".into(),
                done: 0,
                total: 1
            })
        );
        assert_eq!(super::todo(&serde_json::json!({ "todos": 3 })), None);
    }

    #[test]
    fn questions_are_kept_while_they_wait_for_an_answer() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = events_file(&dir, Uuid::new_v4());
        let questions = |file: &Path| read(file).map_or(Vec::new(), |report| report.questions);
        // As Claude Code 2.1.308 sends AskUserQuestion's input.
        let ask = r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":
            {"questions":[{"question":"Pick a\ncolor?","header":"Color","multiSelect":false,
            "options":[{"label":"Red","description":"Warm"},{"label":"Blue"}]}]}}"#;

        handle(ask, &file).unwrap();
        let expected = vec![Question {
            question: "Pick a color?".into(),
            header: "Color".into(),
            options: vec![
                QuestionOption {
                    label: "Red".into(),
                    description: "Warm".into(),
                },
                QuestionOption {
                    label: "Blue".into(),
                    description: String::new(),
                },
            ],
            multi_select: false,
        }];
        assert_eq!(questions(&file), expected);
        assert_eq!(read_status(&file), Some(Status::NeedsPermission));
        // Its permission prompt and notification come while it waits.
        let notification =
            r#"{"hook_event_name":"Notification","notification_type":"permission_prompt"}"#;
        for input in [event("PermissionRequest"), notification.to_string()] {
            handle(&input, &file).unwrap();
            assert_eq!(questions(&file), expected, "{input}");
        }
        // Answered (or interrupted): gone.
        for name in [
            "PostToolUse",
            "PostToolUseFailure",
            "Stop",
            "UserPromptSubmit",
        ] {
            handle(ask, &file).unwrap();
            handle(&event(name), &file).unwrap();
            assert!(questions(&file).is_empty(), "{name}");
        }
        // Another tool's permission prompt has no question.
        handle(&event("PermissionRequest"), &file).unwrap();
        assert!(questions(&file).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn questions_are_cleaned_and_limited() {
        use serde_json::json;
        let option = json!({"label": "x\u{1b}[31m".repeat(50), "description": "d"});
        let question = json!({
            "question": "q ".repeat(400),
            "options": vec![option; 12],
            "multiSelect": true,
        });
        let input = json!({ "questions": vec![question; 6] });
        let asked = questions(&input);
        assert_eq!(asked.len(), MAX_QUESTIONS);
        assert_eq!(asked[0].options.len(), MAX_OPTIONS);
        assert_eq!(asked[0].question.chars().count(), QUESTION_MAX);
        assert!(asked[0].options[0].label.chars().count() <= ACTIVITY_MAX);
        assert!(!asked[0].options[0].label.contains('\u{1b}'));
        assert!(asked[0].multi_select);
        // Odd input: no questions, or ones without text left out.
        assert!(questions(&json!({ "questions": "?" })).is_empty());
        assert!(questions(&json!({ "questions": [{ "question": " " }] })).is_empty());
        // Status files without them still read.
        let old: Report = serde_json::from_str(r#"{"status":"working","session":null}"#).unwrap();
        assert!(old.questions.is_empty());
        assert_eq!(old.todo, None);
    }

    fn read_status(file: &Path) -> Option<Status> {
        read(file)?.status
    }

    #[test]
    fn background_sessions_are_found_by_session_id() {
        let session = Uuid::parse_str(SESSION).unwrap();
        let json = format!(
            r#"[
                {{"id": "zz11", "sessionId": "{}", "kind": "background"}},
                {{"id": "67e55044", "sessionId": "{SESSION}", "kind": "background",
                  "status": "busy"}}
            ]"#,
            Uuid::new_v4()
        );
        assert_eq!(background_id(&json, session).as_deref(), Some("67e55044"));
        // Running interactively elsewhere, not in the background.
        let interactive = format!(r#"[{{"sessionId": "{SESSION}", "kind": "interactive"}}]"#);
        assert_eq!(background_id(&interactive, session), None);
        // An id the shell can't take as is, and output that isn't the list.
        let odd = format!(r#"[{{"id": "a; rm", "sessionId": "{SESSION}", "kind": "background"}}]"#);
        assert_eq!(background_id(&odd, session), None);
        assert_eq!(background_id("error: not logged in", session), None);
    }

    #[test]
    fn remove_leftovers_empties_the_folder() {
        let dir = std::env::temp_dir().join(format!("plex-hook-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        handle(&event("Stop"), &events_file(&dir, Uuid::new_v4())).unwrap();
        std::fs::write(dir.join("x.tmp-123"), "").unwrap();

        remove_leftovers(&dir);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
        // A missing folder is fine.
        std::fs::remove_dir_all(&dir).unwrap();
        remove_leftovers(&dir);
    }

    #[test]
    fn settings_run_the_binary_without_a_shell() {
        let json: serde_json::Value =
            serde_json::from_str(&settings(Path::new("/Apps/My plex/plex"))).unwrap();
        assert!(json["hooks"]["SubagentStart"].is_array());
        assert!(json["hooks"]["SubagentStop"].is_array());
        let stop = &json["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(stop["command"], "/Apps/My plex/plex");
        assert_eq!(stop["args"], serde_json::json!(["--hook"]));
        assert!(json["hooks"]["PermissionRequest"].is_array());
        // PreToolUse for every tool, for the activity line.
        let pre = &json["hooks"]["PreToolUse"][0];
        assert!(pre.get("matcher").is_none());
        assert_eq!(pre["hooks"][0]["args"], serde_json::json!(["--hook"]));
        assert!(json["hooks"]["Stop"][0].get("matcher").is_none());
        // No Claude co-author trailer on commits or PRs.
        assert_eq!(
            json["attribution"],
            serde_json::json!({ "commit": "", "pr": "" })
        );
        assert_eq!(json["includeCoAuthoredBy"], false);
    }
}
