//! Claude Code hooks reporting an agent panel's status, current session and whether Claude quit:
//! `plex --hook` (run by Claude Code for each event) writes them to a small file the app
//! watches. No gpui.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// First argument that runs the binary as a hook instead of the app.
pub const HOOK_ARG: &str = "--hook";
/// Environment variable naming the status file, set on the `claude` process; hooks inherit it.
pub const EVENTS_VAR: &str = "PLEX_EVENTS";

/// What an agent is doing, as far as its hooks tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Working,
    // Asking to run a tool.
    NeedsPermission,
    // Finished its turn; waiting for the next prompt.
    Done,
}

impl Status {
    /// Tooltip for the status dot.
    pub fn label(self) -> &'static str {
        match self {
            Status::Working => "Working",
            Status::NeedsPermission => "Needs permission",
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
    // SessionEnd's.
    #[serde(default)]
    reason: Option<String>,
}

fn uuid_or_none<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Option<Uuid>, D::Error> {
    let text = Option::<String>::deserialize(de)?;
    Ok(text.and_then(|text| Uuid::parse_str(&text).ok()))
}

/// Report after hook event `input` (JSON); `None` for events that change nothing.
fn report_after(input: &str) -> Option<Report> {
    let input: HookInput = serde_json::from_str(input).ok()?;
    let report = |status| Report {
        status,
        session: input.session_id,
        ended: false,
    };
    match input.hook_event_name.as_str() {
        // A tool ran, maybe after a permission prompt: working again.
        "UserPromptSubmit" | "PostToolUse" | "PostToolUseFailure" => {
            Some(report(Some(Status::Working)))
        }
        "PermissionRequest" => Some(report(Some(Status::NeedsPermission))),
        "Stop" | "StopFailure" => Some(report(Some(Status::Done))),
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

/// Writes the report after hook event `input` to `file`, unless the event changes nothing.
pub fn handle(input: &str, file: &Path) -> std::io::Result<()> {
    let Some(report) = report_after(input) else {
        return Ok(());
    };
    let json = serde_json::to_string(&report)?;
    // Written whole, then renamed over the old file, so the app never reads half of it.
    let tmp = file.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, file)
}

/// Report in `file`; `None` when it's missing or unreadable.
pub fn read(file: &Path) -> Option<Report> {
    let text = std::fs::read_to_string(file).ok()?;
    serde_json::from_str(&text).ok()
}

/// `~/Library/Application Support/plex/agents`, next to the saved state.
pub fn events_dir() -> Option<PathBuf> {
    Some(crate::state::default_path()?.parent()?.join("agents"))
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

/// `claude --settings` JSON running `exe --hook` on the events that change the status.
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
    ];
    let hooks: serde_json::Map<_, _> = events
        .into_iter()
        .map(|event| (event.to_string(), hook.clone()))
        .collect();
    serde_json::json!({ "hooks": hooks }).to_string()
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
        // Events it doesn't use, and input that isn't a hook event, change nothing.
        assert_eq!(status(&event("PreToolUse")), None);
        assert_eq!(status("not json"), None);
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
        let stop = &json["hooks"]["Stop"][0]["hooks"][0];
        assert_eq!(stop["command"], "/Apps/My plex/plex");
        assert_eq!(stop["args"], serde_json::json!(["--hook"]));
        assert!(json["hooks"]["PermissionRequest"].is_array());
    }
}
