//! Notifications: an agent or task needs you, or finished (a task: as its lead says). App-wide,
//! each tagged with the workspace it came from; in memory only. No rendering; `Workspaces`
//! draws the bell's dropdown.

use std::time::{Duration, SystemTime};

use gpui::{AppContext, Context, EntityId};

/// The most kept; the oldest is dropped for a new one beyond this.
pub const MAX_NOTIFICATIONS: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    NeedsYou,
    Finished,
}

#[derive(Clone, Debug)]
pub struct Notification {
    pub id: usize,
    pub kind: Kind,
    pub text: String,
    // Workspace entity and its name when sent.
    pub workspace: (EntityId, String),
    // What clicking it opens: the agent's panel when it's still open, else the task.
    pub panel: Option<usize>,
    pub task: Option<String>,
    pub time: SystemTime,
    // Listed in the open dropdown since it came; unseen ones put a dot on the bell.
    pub seen: bool,
}

#[derive(Default)]
pub struct Notifications {
    notifications: Vec<Notification>,
    next_id: usize,
    // Also shown as a system notification while the window isn't active; the app turns it on,
    // tests leave it off.
    banners: bool,
}

impl Notifications {
    pub fn set_banners(&mut self, on: bool) {
        self.banners = on;
    }

    /// Adds a notification, also as a system one when `banner` (the window isn't active). It
    /// replaces its task's earlier unseen one of the same kind: one entry per task and event.
    #[allow(clippy::too_many_arguments)]
    pub fn push(
        &mut self,
        kind: Kind,
        workspace: (EntityId, String),
        text: String,
        panel: Option<usize>,
        task: Option<String>,
        banner: bool,
        cx: &mut Context<Self>,
    ) {
        if banner && self.banners {
            show_banner(text.clone(), cx);
        }
        if task.is_some() {
            self.notifications.retain(|old| {
                old.seen || old.kind != kind || old.task != task || old.workspace.0 != workspace.0
            });
        }
        self.next_id += 1;
        self.notifications.push(Notification {
            id: self.next_id,
            kind,
            text,
            workspace,
            panel,
            task,
            time: SystemTime::now(),
            seen: false,
        });
        if self.notifications.len() > MAX_NOTIFICATIONS {
            self.notifications.remove(0);
        }
        cx.notify();
    }

    /// Newest first.
    pub fn all(&self) -> impl Iterator<Item = &Notification> {
        self.notifications.iter().rev()
    }

    pub fn get(&self, id: usize) -> Option<&Notification> {
        self.notifications.iter().find(|n| n.id == id)
    }

    pub fn len(&self) -> usize {
        self.notifications.len()
    }

    pub fn is_empty(&self) -> bool {
        self.notifications.is_empty()
    }

    pub fn unseen(&self) -> usize {
        self.notifications.iter().filter(|n| !n.seen).count()
    }

    pub fn any_unseen(&self) -> bool {
        self.notifications.iter().any(|n| !n.seen)
    }

    pub fn mark_all_seen(&mut self, cx: &mut Context<Self>) {
        for notification in &mut self.notifications {
            notification.seen = true;
        }
        cx.notify();
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.notifications.clear();
        cx.notify();
    }
}

/// A macOS banner with `text`, in the background; failures are ignored.
#[cfg(target_os = "macos")]
fn show_banner(text: String, cx: &mut Context<Notifications>) {
    if crate::IN_TESTS {
        return;
    }
    cx.background_spawn(async move {
        // The text goes in as an argument, never into the script.
        let _ = std::process::Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 1 of argv) with title (item 2 of argv)",
                "-e",
                "end run",
                &text,
                "Plex",
            ])
            .output();
    })
    .detach();
}

#[cfg(not(target_os = "macos"))]
fn show_banner(_text: String, _cx: &mut Context<Notifications>) {}

/// How long before `now` `time` was, e.g. "just now", "5m ago", "2h ago", "3d ago".
pub fn ago(time: SystemTime, now: SystemTime) -> String {
    let secs = now.duration_since(time).unwrap_or(Duration::ZERO).as_secs();
    match secs {
        0..60 => "just now".to_string(),
        60..3600 => format!("{}m ago", secs / 60),
        3600..86400 => format!("{}h ago", secs / 3600),
        _ => format!("{}d ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_rounds_down() {
        let now = SystemTime::now();
        let before = |secs| now - Duration::from_secs(secs);
        assert_eq!(ago(before(5), now), "just now");
        assert_eq!(ago(before(150), now), "2m ago");
        assert_eq!(ago(before(7200), now), "2h ago");
        assert_eq!(ago(before(3 * 86400), now), "3d ago");
        // A clock going back doesn't make it negative.
        assert_eq!(ago(now + Duration::from_secs(5), now), "just now");
    }
}
