//! Generating a task's (or tracked PR's) walkthrough: Claude Code run non-interactively
//! (`claude -p`) in the task's (row's) folder with Plex's MCP server, reading the agents'
//! worktrees and calling `propose_walkthrough`. Stopped by dropping its `Job`. No gpui.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

use crate::task_mcp;

/// Tools it may use: reading the worktrees, git's read-only commands, and Plex's.
const ALLOWED_TOOLS: [&str; 11] = [
    "Read",
    "Grep",
    "Glob",
    "Bash(git diff:*)",
    "Bash(git log:*)",
    "Bash(git show:*)",
    "Bash(git merge-base:*)",
    "Bash(git status:*)",
    "Bash(git branch:*)",
    "mcp__plex__propose_walkthrough",
    "mcp__plex__task_status",
];

/// A running generation; dropping it stops Claude.
pub struct Job {
    child: Arc<Mutex<Child>>,
}

/// What `wait` reads until Claude exits.
pub struct Running {
    child: Arc<Mutex<Child>>,
    stdout: ChildStdout,
    stderr: ChildStderr,
}

impl Drop for Job {
    fn drop(&mut self) {
        // Already exited (and waited for) is fine: there's nothing left to stop.
        if let Ok(mut child) = self.child.lock() {
            let _ = child.kill();
        }
    }
}

/// `claude` args (after the program) generating the walkthrough of the task in `dir` with
/// this binary `exe` as its MCP server, its agents' `worktrees` readable.
pub fn args(exe: &Path, dir: &Path, worktrees: &[PathBuf]) -> Vec<String> {
    let scope = task_mcp::Scope::Task(dir.to_path_buf());
    let mut args = vec![
        "-p".to_string(),
        "--no-session-persistence".to_string(),
        "--output-format=text".to_string(),
        "--strict-mcp-config".to_string(),
        format!("--mcp-config={}", task_mcp::config(exe, &scope)),
        // Built-in tools: reading only; no edits, writes or web.
        "--tools=Read,Grep,Glob,Bash".to_string(),
        format!("--allowedTools={}", ALLOWED_TOOLS.join(",")),
    ];
    args.extend(
        worktrees
            .iter()
            .map(|worktree| format!("--add-dir={}", worktree.display())),
    );
    args
}

/// Starts `claude` in the task folder `dir` with `args` and `prompt` on stdin.
pub fn start(
    claude: &Path,
    dir: &Path,
    args: &[String],
    prompt: &str,
) -> Result<(Job, Running), String> {
    let mut child = Command::new(crate::github::program(claude))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|err| format!("Can't run Claude Code (claude): {err}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        // Dropped after writing, so Claude sees the end of its input. A few kilobytes: fits the
        // pipe without blocking.
        let _ = stdin.write_all(prompt.as_bytes());
    }
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        return Err("Can't read Claude Code's output.".into());
    };
    let child = Arc::new(Mutex::new(child));
    let job = Job {
        child: child.clone(),
    };
    Ok((
        job,
        Running {
            child,
            stdout,
            stderr,
        },
    ))
}

/// Waits for Claude to exit: what it printed last, else why it failed. Blocking.
pub fn wait(mut running: Running) -> Result<String, String> {
    let mut out = String::new();
    let mut err = String::new();
    // Its stderr stays small; stdout is read first, until Claude exits (or is stopped).
    let _ = running.stdout.read_to_string(&mut out);
    let _ = running.stderr.read_to_string(&mut err);
    let status = running
        .child
        .lock()
        .map_err(|_| "Claude Code's process can't be read.".to_string())?
        .wait()
        .map_err(|err| format!("Claude Code failed: {err}"))?;
    if status.success() {
        return Ok(out.trim().to_string());
    }
    let said = if err.trim().is_empty() { &out } else { &err };
    match said.trim() {
        "" => Err(format!("Claude Code failed ({status}).")),
        said => Err(said.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_read_only_with_plex_tools_and_the_worktrees() {
        let args = args(
            Path::new("/bin/plex"),
            Path::new("/t/PROJ-1"),
            &[PathBuf::from("/w/api")],
        );
        assert_eq!(args[0], "-p");
        assert!(args.contains(&"--tools=Read,Grep,Glob,Bash".to_string()));
        assert!(args.contains(&"--add-dir=/w/api".to_string()));
        let allowed = args
            .iter()
            .find_map(|arg| arg.strip_prefix("--allowedTools="))
            .unwrap();
        assert!(allowed.contains("mcp__plex__propose_walkthrough"));
        assert!(!allowed.contains("Edit") && !allowed.contains("Bash(*"));
        assert!(args.iter().any(|arg| arg.contains("PROJ-1")));
    }

    #[test]
    fn a_dropped_job_stops_claude() {
        let (job, running) = start(
            Path::new("/bin/sleep"),
            Path::new("/"),
            &["30".to_string()],
            "",
        )
        .unwrap();
        let waited = std::thread::spawn(move || wait(running));
        drop(job);
        assert!(waited.join().unwrap().is_err());
    }

    #[test]
    fn what_claude_said_when_it_failed() {
        let (_job, running) = start(
            Path::new("/bin/sh"),
            Path::new("/"),
            &["-c".into(), "echo boom >&2; exit 3".into()],
            "",
        )
        .unwrap();
        assert_eq!(wait(running).unwrap_err(), "boom");
    }
}
