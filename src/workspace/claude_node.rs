//! A Claude panel's node on the canvas (`canvas_view::claude`): what it shows, its turns read
//! from its session's transcript in the background, and the prompts sent from its box.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gpui::{AppContext, Context, Task};

use super::{PanelId, Workspace, agent_live, repo_branch};
use crate::agent_hook;
use crate::canvas::Item;
use crate::panel::PanelType;
use crate::task_view::Live;
use crate::terminal_view::TerminalView;
use crate::transcript::{self, Turn};

// How long after its Stop hook a turn's transcript is read again.
const SETTLE: Duration = Duration::from_millis(700);

// When after its Stop hook its terminal is looked at for Claude Code's suggested next prompt:
// it's made after the turn, by then or a few seconds later (or not at all).
const SUGGESTION_AT: [Duration; 3] = [
    Duration::from_millis(700),
    Duration::from_secs(2),
    Duration::from_secs(5),
];

// Claude Code's commands that run without a picker or dialog in its terminal, so a node's box
// can send them as typed; any other (`/model`, `/config`, `/resume`, a custom one…) stays
// there.
const BOX_COMMANDS: &[&str] = &[
    "clear",
    "compact",
    "context",
    "cost",
    "init",
    "review",
    "security-review",
    "pr-comments",
    "release-notes",
    "todos",
];

/// Whether `text`, a slash command, can be sent from a Claude node's box (`BOX_COMMANDS`);
/// false for one needing its terminal, and for text that isn't a command.
pub fn sendable_command(text: &str) -> bool {
    let Some(command) = text.trim_start().strip_prefix('/') else {
        return false;
    };
    let name = command.split_whitespace().next().unwrap_or_default();
    BOX_COMMANDS.contains(&name)
}

/// Whether `text` is a slash command a Claude node's box can't send, so it says so: not while
/// it's still being typed as one it can.
pub fn needs_terminal(text: &str) -> bool {
    let Some(command) = text.trim_start().strip_prefix('/') else {
        return false;
    };
    let typing = !command.contains(char::is_whitespace);
    let partial = typing && BOX_COMMANDS.iter().any(|name| name.starts_with(command));
    !sendable_command(text) && !partial
}

/// Who a Claude panel's Claude is, by its folder (`Workspace::claude_role`).
#[derive(Clone, Debug, PartialEq)]
pub enum ClaudeRole {
    // The workspace's own Claude.
    Workspace,
    // A task's lead, in its task's folder.
    Lead { task: String, title: String },
    // A task's agent, in its worktree: its name and "repo · branch".
    Dev { name: String, place: String },
    // Any other Claude: where it runs, "repo · branch" (or its folder).
    Other { place: String },
}

impl ClaudeRole {
    /// What its node's header names it: a label, a muted second part, and a tooltip.
    pub fn label(&self) -> (String, Option<String>, String) {
        match self {
            ClaudeRole::Workspace => (
                "Workspace agent".into(),
                None,
                "The workspace's own Claude".into(),
            ),
            ClaudeRole::Lead { task, title } => {
                (format!("Lead · {task}"), None, format!("{task} · {title}"))
            }
            ClaudeRole::Dev { name, place } => (
                format!("Dev · {name}"),
                Some(place.clone()),
                format!("Dev agent {name} · {place}"),
            ),
            ClaudeRole::Other { place } => (format!("Claude · {place}"), None, place.clone()),
        }
    }
}

/// What a Claude panel's node shows.
pub struct ClaudeCard {
    pub role: ClaudeRole,
    // Where it runs: what `AnswerClaude` answers it by.
    pub dir: PathBuf,
    pub live: Live,
    // Since when it's been working (or needing you) this turn.
    pub working_since: Option<SystemTime>,
    // Its session's turns as last read, the latest last; empty until read.
    pub turns: Rc<Vec<Turn>>,
    // Claude Code's suggested next prompt, read off its terminal once its last turn ended.
    pub suggestion: Option<String>,
    // Files dropped on its node (or its agent's) since its last prompt: going with the next.
    pub dropped: Vec<PathBuf>,
}

/// A Claude panel's transcript as read (`CanvasMode::claude_turns`).
#[derive(Default)]
pub(super) struct ClaudeTurns {
    // The hook report it was last read for: read on once that changes.
    read_for: Option<agent_hook::Report>,
    // `None` while it's being read in the background.
    reader: Option<transcript::Reader>,
    // Read on although its hooks reported nothing new: a moment after a Stop (`SETTLE`).
    stale: bool,
    turns: Rc<Vec<Turn>>,
    suggestion: Option<String>,
    // Files dropped on it, pasted into its terminal, while no prompt was read after them:
    // `prompts` (its transcript's count) was `dropped_at` then.
    dropped: Vec<PathBuf>,
    dropped_at: usize,
    prompts: usize,
    _read: Option<Task<()>>,
    // Looking for the suggestion after a Stop (`SUGGESTION_AT`).
    _suggest: Option<Task<()>>,
}

impl Workspace {
    /// Whether panel `id` runs Claude, so its canvas node is a Claude node.
    pub fn is_claude_panel(&self, id: PanelId) -> bool {
        (self.panel(id)).is_some_and(|panel| panel.kind == PanelType::Claude)
    }

    /// Whether panel `id`'s canvas node is a Claude node: a Claude panel not shown as its
    /// terminal ("Open in panel").
    pub fn is_claude_node(&self, id: PanelId) -> bool {
        self.is_claude_panel(id) && !self.canvas.claude_raw.contains(&id)
    }

    /// Shows Claude panel `id`'s node as its terminal (`raw`: the real panel, "Open in
    /// panel"), or as a Claude node again; focused either way.
    pub fn canvas_show_claude_raw(&mut self, id: PanelId, raw: bool, cx: &mut Context<Self>) {
        match raw {
            true => self.canvas.claude_raw.insert(id),
            false => self.canvas.claude_raw.remove(&id),
        };
        self.canvas_select(Some(Item::Panel { id }), cx);
        cx.notify();
    }

    /// Marks the Claude panels' nodes on the canvas as such (`Canvas::set_claude`), sizing new
    /// ones: after they're added, and as the canvas draws (a restored one).
    pub(super) fn canvas_mark_claude(&mut self) {
        let claude: Vec<Item> = (self.canvas.canvas.nodes.iter())
            .filter(|node| !node.claude)
            .filter(|node| matches!(node.item, Item::Panel { id } if self.is_claude_panel(id)))
            .map(|node| node.item.clone())
            .collect();
        for item in claude {
            self.canvas.canvas.set_claude(&item);
        }
        // Closed ones' turns aren't needed anymore.
        let open: Vec<PanelId> = self.panels.iter().map(|panel| panel.id).collect();
        (self.canvas.claude_turns).retain(|id, _| open.contains(id));
        (self.canvas.claude_raw).retain(|id| open.contains(id));
    }

    /// Who the Claude running in `dir` is: the workspace's, a task's lead or agent, or another
    /// in a repo or worktree.
    pub fn claude_role(&self, dir: &Path) -> ClaudeRole {
        if [self.own_dir(), self.claude_dir()].contains(&Some(dir.to_path_buf())) {
            return ClaudeRole::Workspace;
        }
        if let Some(task) = self.task_in(dir) {
            return ClaudeRole::Lead {
                task: task.id.clone(),
                title: task.title.clone(),
            };
        }
        let agent = (self.tasks.iter())
            .flat_map(|task| task.agents.iter().map(move |agent| (task, agent)))
            .find(|(_, agent)| dir.starts_with(&agent.worktree));
        if let Some((task, agent)) = agent {
            return ClaudeRole::Dev {
                name: agent.name.clone(),
                place: self.agent_place(&task.id, agent),
            };
        }
        // A repo's own checkout: its branch, as a worktree's label says it.
        let own = self.repo_of(dir).and_then(|repo| {
            let branch = repo.own_worktree()?.branch.clone()?;
            Some(repo_branch(repo.root(), &branch))
        });
        let place = (self.worktree_label(dir))
            .or(own)
            .unwrap_or_else(|| self.place(dir));
        ClaudeRole::Other { place }
    }

    /// What Claude panel `id`'s node shows; `None` when it isn't one.
    pub fn canvas_claude(&self, id: PanelId) -> Option<ClaudeCard> {
        let panel = self
            .panel(id)
            .filter(|panel| panel.kind == PanelType::Claude)?;
        let agent = self.agents.get(&id);
        Some(ClaudeCard {
            role: self.claude_role(&panel.dir),
            dir: panel.dir.clone(),
            live: agent.map_or_else(Live::default, |agent| agent_live(agent, None)),
            working_since: agent.and_then(|agent| agent.working_since),
            turns: (self.canvas.claude_turns.get(&id))
                .map_or_else(Rc::default, |turns| turns.turns.clone()),
            suggestion: (self.canvas.claude_turns.get(&id))
                .and_then(|turns| turns.suggestion.clone()),
            dropped: self.claude_dropped(id),
        })
    }

    /// The files dropped on Claude panel `id`'s node (or its agent's) since its last prompt.
    pub fn claude_dropped(&self, id: PanelId) -> Vec<PathBuf> {
        (self.canvas.claude_turns.get(&id)).map_or_else(Vec::new, |turns| turns.dropped.clone())
    }

    /// `canvas_load_turns` for the Claude of the agent working in `worktree`.
    pub fn canvas_load_agent_turns(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if let Some(id) = self.agent_claude_panel(worktree) {
            self.canvas_load_turns(id, cx);
        }
    }

    /// The Claude panel of the agent working in `worktree`.
    pub(super) fn agent_claude_panel(&self, worktree: &Path) -> Option<PanelId> {
        (self.panels.iter())
            .find(|panel| panel.kind == PanelType::Claude && panel.dir == worktree)
            .map(|panel| panel.id)
    }

    /// Reads on in Claude panel `id`'s transcript in the background, when its hooks reported
    /// something since it was last read: called as its node draws.
    pub fn canvas_load_turns(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let Some(agent) = self.agents.get(&id) else {
            return;
        };
        let report = agent.reported.clone();
        let path = report
            .as_ref()
            .and_then(|report| report.transcript.clone())
            .or_else(|| {
                // Hooks of a Claude Code (or Plex) that didn't name it: where Claude Code keeps
                // the session.
                let projects = self.claude_projects.as_deref()?;
                let dir = &self.panel(id)?.dir;
                Some(crate::state::session_file(projects, dir, agent.session?))
            });
        let Some(path) = path else {
            return;
        };
        let turns = self.canvas.claude_turns.entry(id).or_default();
        if turns.reader.is_none() && turns._read.is_some() {
            // Being read: what changed meanwhile is read once it's done.
            return;
        }
        if turns._read.is_some() && turns.read_for == report && !turns.stale {
            return;
        }
        // Another session (after `/clear`, `/resume`): its turns, not the old one's, even
        // before its file is written.
        let mut reader = match turns.reader.take() {
            Some(reader) if reader.path == path => reader,
            _ => {
                turns.turns = Rc::default();
                transcript::Reader::new(path)
            }
        };
        // Claude Code may write a turn's last lines just after its Stop hook: read again a
        // moment later then.
        let settle = (report.as_ref()).is_some_and(|report| report.stopped);
        if turns.read_for != report {
            // A turn ended: its suggestion looked for. A new one (or another session) drops
            // it; an idle notice after the turn keeps it.
            let session = |report: &Option<agent_hook::Report>| report.as_ref()?.session;
            let busy = (report.as_ref()).is_some_and(|report| {
                matches!(
                    report.status,
                    Some(agent_hook::Status::Working | agent_hook::Status::NeedsPermission)
                )
            });
            if settle || busy || session(&turns.read_for) != session(&report) {
                turns.suggestion = None;
                turns._suggest = settle.then(|| look_for_suggestion(id, cx));
            }
        }
        turns.read_for = report;
        turns.stale = false;
        let read = cx.background_spawn(async move {
            let changed = reader.read_on();
            (reader, changed)
        });
        turns._read = Some(cx.spawn(async move |this, cx| {
            let (reader, changed) = read.await;
            let _ = this.update(cx, |this, cx| {
                let Some(turns) = this.canvas.claude_turns.get_mut(&id) else {
                    return;
                };
                if changed {
                    turns.turns = Rc::new(reader.turns.turns.clone());
                }
                // A prompt after the drop went with them.
                turns.prompts = reader.turns.prompts;
                if turns.prompts > turns.dropped_at {
                    turns.dropped.clear();
                }
                turns.reader = Some(reader);
                // Drawn again: with the turns, and to read on if it reported more meanwhile.
                cx.notify();
            });
            if settle {
                cx.background_executor().timer(SETTLE).await;
                let _ = this.update(cx, |this, cx| {
                    if let Some(turns) = this.canvas.claude_turns.get_mut(&id) {
                        turns.stale = true;
                        cx.notify();
                    }
                });
            }
        }));
    }

    /// Types `text` into Claude panel `id`'s terminal and submits it, as `submit_to` does:
    /// while Claude works, Claude Code queues it. False when it isn't open.
    pub fn send_to_claude(&mut self, id: PanelId, text: &str, cx: &mut Context<Self>) -> bool {
        self.send_to_claude_with(id, &[], text, cx)
    }

    /// `send_to_claude` with files `paths` first, each pasted on its own as a drop on its
    /// terminal pastes them (Claude Code attaches an image only when its path is the whole
    /// paste), then `text`.
    pub fn send_to_claude_with(
        &mut self,
        id: PanelId,
        paths: &[PathBuf],
        text: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(view) = (self.panel(id)).and_then(|panel| {
            let view = panel.view.clone();
            view.downcast::<TerminalView>().ok()
        }) else {
            return false;
        };
        for path in paths {
            view.update(cx, |view, cx| {
                view.drop_paths(std::slice::from_ref(path), cx)
            });
        }
        let terminal = view.read(cx).terminal().clone();
        let text = text.to_string();
        // Claude Code reads a pasted image's file before it takes more: the text a moment
        // after the files, then Enter as its own keypress a moment later (see `send_text`).
        let settle = match paths.is_empty() {
            true => Duration::ZERO,
            false => Duration::from_millis(300),
        };
        if settle.is_zero() && !text.is_empty() {
            terminal.update(cx, |terminal, _| terminal.paste(&text));
        }
        cx.spawn(async move |_, cx| {
            if !settle.is_zero() {
                cx.background_executor().timer(settle).await;
                if !text.is_empty() {
                    let _ = terminal.update(cx, |terminal, _| terminal.paste(&text));
                }
            }
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = terminal.update(cx, |terminal, _| terminal.write(b"\r".to_vec()));
        })
        .detach();
        true
    }

    /// Files dropped on node `item` (an agent's, a Claude panel's): their paths pasted into
    /// its Claude's terminal, as a drop on the terminal does. False when there's none open.
    pub fn canvas_drop_paths(
        &mut self,
        item: &Item,
        paths: &[PathBuf],
        cx: &mut Context<Self>,
    ) -> bool {
        let id = match item {
            Item::Panel { id } => Some(*id),
            Item::Agent { worktree } => self.agent_claude_panel(worktree),
            _ => None,
        };
        let Some((id, view)) = id.and_then(|id| {
            let panel = self
                .panel(id)
                .filter(|panel| panel.kind == PanelType::Claude)?;
            Some((id, panel.view.clone().downcast::<TerminalView>().ok()?))
        }) else {
            return false;
        };
        // Shown on its node until a prompt after them is read: they went with it.
        let turns = self.canvas.claude_turns.entry(id).or_default();
        if turns.dropped.is_empty() {
            turns.dropped_at = turns.prompts;
        }
        for path in paths {
            if !turns.dropped.contains(path) {
                turns.dropped.push(path.clone());
            }
        }
        cx.notify();
        view.update(cx, |view, cx| view.drop_paths(paths, cx));
        true
    }
}

/// Looks at Claude panel `id`'s terminal for Claude Code's suggested next prompt a few times
/// after its turn ended (`SUGGESTION_AT`), until it's there.
fn look_for_suggestion(id: PanelId, cx: &mut Context<Workspace>) -> Task<()> {
    cx.spawn(async move |this, cx| {
        let mut waited = Duration::ZERO;
        for at in SUGGESTION_AT {
            cx.background_executor().timer(at - waited).await;
            waited = at;
            let found = this.update(cx, |this, cx| {
                let view = (this.panel(id))
                    .and_then(|panel| panel.view.clone().downcast::<TerminalView>().ok());
                let terminal = view.map(|view| view.read(cx).terminal().clone());
                let suggestion = terminal.and_then(|t| t.read(cx).prompt_suggestion());
                let Some(turns) = this.canvas.claude_turns.get_mut(&id) else {
                    return true;
                };
                let found = suggestion.is_some();
                if found {
                    turns.suggestion = suggestion;
                    cx.notify();
                }
                found
            });
            if found.unwrap_or(true) {
                return;
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_without_a_picker_are_sent_from_the_box() {
        for text in [
            "/clear",
            "/compact",
            "/compact keep the API notes",
            " /cost",
            "/review 12",
        ] {
            assert!(sendable_command(text), "{text}");
        }
        for text in [
            "/model",
            "/config",
            "/resume",
            "/permissions",
            "/agents",
            "/mcp",
            "/my-own",
        ] {
            assert!(!sendable_command(text), "{text}");
        }
        assert!(!sendable_command("clear"));
        assert!(!sendable_command("/"));
    }

    #[test]
    fn the_box_says_a_command_needs_its_terminal_once_it_cant_be_one_it_sends() {
        assert!(needs_terminal("/model"));
        assert!(needs_terminal("/co x"));
        assert!(!needs_terminal("/co"));
        assert!(!needs_terminal("/compact now"));
        assert!(!needs_terminal("hello"));
    }

    #[test]
    fn each_role_names_its_claude() {
        let label = |role: ClaudeRole| role.label();
        assert_eq!(label(ClaudeRole::Workspace).0, "Workspace agent");
        let lead = label(ClaudeRole::Lead {
            task: "t-1".into(),
            title: "Dark mode".into(),
        });
        assert_eq!(
            (lead.0.as_str(), lead.2.as_str()),
            ("Lead · t-1", "t-1 · Dark mode")
        );
        let dev = label(ClaudeRole::Dev {
            name: "ui".into(),
            place: "plex · ui".into(),
        });
        assert_eq!(
            (dev.0.as_str(), dev.1.as_deref()),
            ("Dev · ui", Some("plex · ui"))
        );
        let other = label(ClaudeRole::Other {
            place: "plex · main".into(),
        });
        assert_eq!((other.0.as_str(), other.1), ("Claude · plex · main", None));
    }
}
