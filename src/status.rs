//! Messages (errors, warnings, info) for the status bar, each tagged with the workspace it
//! came from. No rendering; `Workspaces` draws the bar and its popup.

use gpui::{Context, EntityId};

// Oldest messages are dropped beyond this, so a repeating error can't grow the list forever.
pub const MAX_MESSAGES: usize = 200;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    Error,
    Warning,
    Info,
}

#[derive(Clone, Debug)]
pub struct Message {
    pub id: usize,
    pub level: Level,
    pub text: String,
    // Workspace entity and its folder name when sent (shown once it's closed); `None` for
    // app-wide messages.
    pub workspace: Option<(EntityId, String)>,
    // How many times in a row it came, e.g. by pressing a refused shortcut again.
    pub count: usize,
    // Shown in the popup since it last came; unseen ones highlight their status bar icon.
    pub seen: bool,
}

#[derive(Default)]
pub struct Messages {
    messages: Vec<Message>,
    next_id: usize,
    // Number of pushes so far (repeats included) and the latest one's level; the status bar
    // flashes in that level's color whenever it changes.
    last_push: Option<(usize, Level)>,
}

impl Messages {
    pub fn push(
        &mut self,
        level: Level,
        workspace: Option<(EntityId, String)>,
        text: impl Into<String>,
        cx: &mut Context<Self>,
    ) {
        let text = text.into();
        let pushes = self.last_push.map_or(0, |(n, _)| n);
        self.last_push = Some((pushes + 1, level));
        // The same message again right after itself only bumps its count.
        if let Some(last) = self.messages.last_mut()
            && last.level == level
            && last.text == text
            && last.workspace == workspace
        {
            last.count += 1;
            last.seen = false;
            cx.notify();
            return;
        }
        self.next_id += 1;
        self.messages.push(Message {
            id: self.next_id,
            level,
            text,
            workspace,
            count: 1,
            seen: false,
        });
        if self.messages.len() > MAX_MESSAGES {
            self.messages.remove(0);
        }
        cx.notify();
    }

    pub fn last_push(&self) -> Option<(usize, Level)> {
        self.last_push
    }

    /// Messages of `level`, newest first.
    pub fn of(&self, level: Level) -> impl Iterator<Item = &Message> {
        self.messages.iter().rev().filter(move |m| m.level == level)
    }

    pub fn count(&self, level: Level) -> usize {
        self.of(level).count()
    }

    pub fn unseen(&self, level: Level) -> bool {
        self.of(level).any(|m| !m.seen)
    }

    /// The newest message of `level`.
    pub fn last(&self, level: Level) -> Option<&Message> {
        self.of(level).next()
    }

    pub fn mark_seen(&mut self, level: Level, cx: &mut Context<Self>) {
        for message in &mut self.messages {
            if message.level == level {
                message.seen = true;
            }
        }
        cx.notify();
    }

    pub fn dismiss(&mut self, id: usize, cx: &mut Context<Self>) {
        self.messages.retain(|m| m.id != id);
        cx.notify();
    }

    pub fn clear(&mut self, level: Level, cx: &mut Context<Self>) {
        self.messages.retain(|m| m.level != level);
        cx.notify();
    }
}
