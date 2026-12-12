//! What Claude Code asked the subagent owning a worktree to do, read from the files it keeps per
//! subagent. The format isn't documented: what's missing or unexpected is reported, not fatal.

use std::io::{BufRead, BufReader, ErrorKind, Read};
use std::path::Path;

use crate::status::Level;

/// A subagent's task, as its parent agent described it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SubagentTask {
    // Short label the parent agent gave the task, e.g. "Extract config into settings module".
    pub description: String,
    // Start of the prompt the subagent got, cut to `PROMPT_CHARS`; for tooltips.
    pub prompt: Option<String>,
}

/// A worktree's task, if found, and what went wrong finding it, for the status bar.
#[derive(Debug, Default, PartialEq)]
pub struct Lookup {
    pub task: Option<SubagentTask>,
    pub problems: Vec<(Level, String)>,
}

const PROMPT_CHARS: usize = 300;
// The prompt is the transcript's first line; one longer than this (pasted images?) is skipped.
const FIRST_LINE_BYTES: u64 = 256 * 1024;

/// Task of the subagent whose worktree is `worktree` (`.../agent-<id>`, canonical, on `branch`),
/// from `<projects>/<project>/<session>/subagents/agent-<id>.meta.json`.
pub fn find(projects: &Path, worktree: &Path, branch: Option<&str>) -> Lookup {
    let mut lookup = Lookup::default();
    let Some(id) = worktree
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.strip_prefix("agent-"))
    else {
        return lookup;
    };
    // It becomes part of a file name.
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return lookup;
    }
    let file = format!("agent-{id}");
    let mut warn = |text: String| lookup.problems.push((Level::Warning, text));
    // Any project and session folder counts, so this doesn't depend on how Claude Code names
    // them (the parent may have run in a subfolder of the repo).
    let projects_list = match std::fs::read_dir(projects) {
        Ok(list) => list.flatten().collect(),
        Err(err) if err.kind() == ErrorKind::NotFound => Vec::new(),
        Err(err) => {
            warn(format!("Couldn't read {}: {err}", projects.display()));
            Vec::new()
        }
    };
    for project in projects_list {
        let Ok(sessions) = std::fs::read_dir(project.path()) else {
            continue;
        };
        // Sessions' transcripts sit next to their folders.
        let folders = sessions
            .flatten()
            .filter(|s| s.file_type().is_ok_and(|t| t.is_dir()));
        for session in folders {
            let dir = session.path().join("subagents");
            let meta_path = dir.join(format!("{file}.meta.json"));
            let meta = match std::fs::read_to_string(&meta_path) {
                Ok(meta) => meta,
                Err(err) if err.kind() == ErrorKind::NotFound => continue,
                Err(err) => {
                    warn(format!("Couldn't read {}: {err}", meta_path.display()));
                    continue;
                }
            };
            match description(&meta, worktree) {
                Ok(None) => continue,
                Ok(Some(description)) => {
                    let prompt = match prompt(&dir.join(format!("{file}.jsonl"))) {
                        Ok(prompt) => prompt,
                        Err(err) => {
                            warn(format!("No prompt for worktree {file}: {err}"));
                            None
                        }
                    };
                    lookup.task = Some(SubagentTask {
                        description,
                        prompt,
                    });
                    return lookup;
                }
                Err(err) => warn(format!("{}: {err}", meta_path.display())),
            }
        }
    }
    // Only worktrees Claude Code made are expected to have a task; a branch named by hand
    // `agent-x` isn't one.
    if lookup.problems.is_empty() && branch == Some(&format!("worktree-{file}")) {
        lookup.problems.push((
            Level::Info,
            format!(
                "No Claude Code subagent task found for worktree {file}: no subagents/{file}.meta.json in {}",
                projects.display()
            ),
        ));
    }
    lookup
}

// The meta file's description, `None` if it's about another worktree: an id in another repo,
// or reused after a worktree was removed, shouldn't label this one.
fn description(meta: &str, worktree: &Path) -> Result<Option<String>, String> {
    // What's missing likely means Claude Code changed the format.
    let meta: serde_json::Value =
        serde_json::from_str(meta).map_err(|err| format!("not valid JSON ({err})"))?;
    let path = meta["worktreePath"]
        .as_str()
        .ok_or("no \"worktreePath\" (format changed?)")?;
    let path = Path::new(path);
    if path != worktree && path.canonicalize().ok().as_deref() != Some(worktree) {
        return Ok(None);
    }
    match meta["description"].as_str().map(str::trim) {
        Some(description) if !description.is_empty() => Ok(Some(description.to_string())),
        _ => Err("no \"description\" (format changed?)".into()),
    }
}

// Start of the prompt: the first transcript line's message content, a string or text blocks.
// `None` when there's nothing to show yet.
fn prompt(transcript: &Path) -> Result<Option<String>, String> {
    let file = match std::fs::File::open(transcript) {
        Ok(file) => file,
        // The subagent may not have started writing it.
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("couldn't read {}: {err}", transcript.display())),
    };
    let mut line = String::new();
    BufReader::new(file.take(FIRST_LINE_BYTES))
        .read_line(&mut line)
        .map_err(|err| format!("couldn't read {}: {err}", transcript.display()))?;
    // Not a whole line: still being written, or too long to bother.
    if !line.ends_with('\n') {
        return Ok(None);
    }
    let unexpected = || format!("unexpected first line in {}", transcript.display());
    let entry: serde_json::Value = serde_json::from_str(&line).map_err(|_| unexpected())?;
    // A fork starts with a reference to its parent's context, then that whole conversation:
    // its own prompt isn't near the start.
    if entry["type"] == "fork-context-ref" {
        return Ok(None);
    }
    let content = &entry["message"]["content"];
    let text = match content.as_str() {
        Some(text) => text.to_string(),
        None => content
            .as_array()
            .ok_or_else(unexpected)?
            .iter()
            .filter_map(|block| block["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
    };
    let text = text.trim();
    if text.is_empty() {
        return Ok(None);
    }
    Ok(Some(if text.chars().count() > PROMPT_CHARS {
        format!("{}…", text.chars().take(PROMPT_CHARS).collect::<String>())
    } else {
        text.to_string()
    }))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;

    const WORKTREE: &str = "/repo/.claude/worktrees/agent-a1";
    const BRANCH: Option<&str> = Some("worktree-agent-a1");

    // A projects folder with subagent `agent-a1`'s meta file and transcript.
    fn projects_with(meta: &str, transcript: &str) -> PathBuf {
        let projects = std::env::temp_dir().join(format!("plex-task-{}", Uuid::new_v4()));
        let dir = projects.join("-repo").join("session").join("subagents");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("agent-a1.meta.json"), meta).unwrap();
        std::fs::write(dir.join("agent-a1.jsonl"), transcript).unwrap();
        // A session folder without subagents, and a session's transcript, are skipped.
        std::fs::create_dir_all(projects.join("-repo").join("other")).unwrap();
        std::fs::write(projects.join("-repo").join("session.jsonl"), "").unwrap();
        projects
    }

    fn meta(worktree: &str) -> String {
        serde_json::json!({
            "agentType": "general-purpose",
            "worktreePath": worktree,
            "description": "Color per worktree",
        })
        .to_string()
    }

    fn transcript(content: serde_json::Value) -> String {
        format!(
            "{}\n{{\"type\":\"assistant\"}}\n",
            serde_json::json!({"message": {"content": content}})
        )
    }

    fn warnings(lookup: &Lookup) -> usize {
        lookup
            .problems
            .iter()
            .filter(|(level, _)| *level == Level::Warning)
            .count()
    }

    #[test]
    fn finds_description_and_prompt_start() {
        let projects = projects_with(
            &meta(WORKTREE),
            &transcript("Task: color each worktree.".into()),
        );
        assert_eq!(
            find(&projects, Path::new(WORKTREE), BRANCH),
            Lookup {
                task: Some(SubagentTask {
                    description: "Color per worktree".into(),
                    prompt: Some("Task: color each worktree.".into()),
                }),
                problems: Vec::new(),
            }
        );
        std::fs::remove_dir_all(projects).unwrap();
    }

    #[test]
    fn long_prompt_in_text_blocks_is_cut() {
        let long = "x".repeat(PROMPT_CHARS + 10);
        let content = serde_json::json!([{"type": "text", "text": long}]);
        let projects = projects_with(&meta(WORKTREE), &transcript(content));
        let task = find(&projects, Path::new(WORKTREE), BRANCH).task.unwrap();
        assert_eq!(
            task.prompt.unwrap(),
            format!("{}…", "x".repeat(PROMPT_CHARS))
        );
        std::fs::remove_dir_all(projects).unwrap();
    }

    #[test]
    fn fork_has_description_without_prompt() {
        let fork = format!(
            "{}\n{}",
            serde_json::json!({"type": "fork-context-ref", "agentId": "a1"}),
            transcript("Parent's first message".into())
        );
        let projects = projects_with(&meta(WORKTREE), &fork);
        let lookup = find(&projects, Path::new(WORKTREE), BRANCH);
        assert_eq!(lookup.problems, Vec::new());
        let task = lookup.task.unwrap();
        assert_eq!(task.description, "Color per worktree");
        assert_eq!(task.prompt, None);
        std::fs::remove_dir_all(projects).unwrap();
    }

    #[test]
    fn other_worktrees_have_no_task() {
        let projects = projects_with(&meta(WORKTREE), &transcript("Task".into()));
        // Same id, another repo: Claude Code's branch, so its missing task is noted.
        let elsewhere = Path::new("/other/.claude/worktrees/agent-a1");
        let lookup = find(&projects, elsewhere, BRANCH);
        assert_eq!(lookup.task, None);
        assert!(
            matches!(lookup.problems[..], [(Level::Info, _)]),
            "{lookup:?}"
        );
        // A branch made by hand isn't expected to have one.
        assert_eq!(
            find(&projects, elsewhere, Some("agent-a1")),
            Lookup::default()
        );
        // Not a subagent's worktree, or an id that isn't a plain name.
        let feat = Path::new("/repo/.claude/worktrees/feat");
        assert_eq!(find(&projects, feat, BRANCH), Lookup::default());
        assert_eq!(
            find(&projects, Path::new("/repo/agent-.."), BRANCH),
            Lookup::default()
        );
        std::fs::remove_dir_all(projects).unwrap();
    }

    #[test]
    fn unexpected_files_are_warned_about() {
        let worktree = Path::new(WORKTREE);
        // A broken transcript only loses the prompt.
        let projects = projects_with(&meta(WORKTREE), "not json\n");
        let lookup = find(&projects, worktree, BRANCH);
        assert_eq!(lookup.task.as_ref().unwrap().prompt, None);
        assert_eq!(warnings(&lookup), 1);
        // One still being written isn't broken.
        let projects_partial = projects_with(&meta(WORKTREE), "{\"message\":");
        assert_eq!(
            find(&projects_partial, worktree, BRANCH).problems,
            Vec::new()
        );
        // A meta file that isn't JSON, or lacks the fields, gives no task.
        let not_json = projects_with("{", "");
        let no_description = projects_with(&format!(r#"{{"worktreePath":"{WORKTREE}"}}"#), "");
        let no_path = projects_with(r#"{"description":"x"}"#, "");
        for projects in [&not_json, &no_description, &no_path] {
            let lookup = find(projects, worktree, BRANCH);
            assert_eq!(lookup.task, None);
            assert_eq!(warnings(&lookup), 1, "{lookup:?}");
            assert_eq!(
                lookup.problems.len(),
                1,
                "no extra 'not found' note: {lookup:?}"
            );
        }
        for dir in [
            projects,
            projects_partial,
            not_json,
            no_description,
            no_path,
        ] {
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
