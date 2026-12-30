//! A Claude panel's node on the canvas (`canvas_view::claude`): what it shows, its turns read
//! from its session's transcript in the background, and the prompts sent from its box.

use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gpui::{AppContext, Context, Task};

use super::{PanelId, Workspace, agent_live};
use crate::agent_hook;
use crate::canvas::Item;
use crate::panel::PanelType;
use crate::task_view::Live;
use crate::terminal_view::TerminalView;
use crate::transcript::{self, Turn};

// How long after its Stop hook a turn's transcript is read again.
const SETTLE: Duration = Duration::from_millis(700);

/// What a Claude panel's node shows.
pub struct ClaudeCard {
    // Where it runs: what `AnswerClaude` answers it by.
    pub dir: PathBuf,
    pub live: Live,
    // Since when it's been working (or needing you) this turn.
    pub working_since: Option<SystemTime>,
    // Its session's turns as last read, the latest last; empty until read.
    pub turns: Rc<Vec<Turn>>,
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
    _read: Option<Task<()>>,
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

    /// What Claude panel `id`'s node shows; `None` when it isn't one.
    pub fn canvas_claude(&self, id: PanelId) -> Option<ClaudeCard> {
        let panel = self
            .panel(id)
            .filter(|panel| panel.kind == PanelType::Claude)?;
        let agent = self.agents.get(&id);
        Some(ClaudeCard {
            dir: panel.dir.clone(),
            live: agent.map_or_else(Live::default, |agent| agent_live(agent, None)),
            working_since: agent.and_then(|agent| agent.working_since),
            turns: (self.canvas.claude_turns.get(&id))
                .map_or_else(Rc::default, |turns| turns.turns.clone()),
        })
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
        let mut reader = match turns.reader.take() {
            Some(reader) if reader.path == path => reader,
            _ => transcript::Reader::new(path),
        };
        // Claude Code may write a turn's last lines just after its Stop hook: read again a
        // moment later then.
        let settle = (report.as_ref()).is_some_and(|report| report.stopped);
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
        let Some(view) = (self.panel(id)).and_then(|panel| {
            let view = panel.view.clone();
            view.downcast::<TerminalView>().ok()
        }) else {
            return false;
        };
        let terminal = view.read(cx).terminal().clone();
        terminal.update(cx, |terminal, _| terminal.paste(text));
        // As its own keypress a moment later (see `send_text`).
        cx.spawn(async move |_, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = terminal.update(cx, |terminal, _| terminal.write(b"\r".to_vec()));
        })
        .detach();
        true
    }
}
