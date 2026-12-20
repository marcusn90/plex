//! `DiffCounts` entity: each worktree's branch changes counted (`git::branch_counts`: files,
//! lines added and removed), shared by a workspace's Task panels and sidebar so they don't each
//! run git. Counted when asked (`refresh` / `ensure`), e.g. as an agent works; also the compact
//! `3 files +120 −45` they draw.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Context, Div, div, prelude::*, rgb};

use crate::git::{self, ChangeCounts};
use crate::theme::Theme;

#[derive(Default)]
pub struct DiffCounts {
    // A missing one isn't counted yet, or can't be (the main worktree, not a repo, …).
    known: HashMap<PathBuf, ChangeCounts>,
    // Counts running now, so asking again doesn't start another.
    counting: HashSet<PathBuf>,
    // Running counts asked for again meanwhile: they run once more when done, as the worktree
    // may have changed after git read it.
    again: HashSet<PathBuf>,
}

impl DiffCounts {
    pub fn get(&self, worktree: &Path) -> Option<ChangeCounts> {
        self.known.get(worktree).copied()
    }

    /// Counts `worktree`'s changes again in the background; what was known stays shown
    /// meanwhile.
    pub fn refresh(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let worktree = worktree.to_path_buf();
        if !self.counting.insert(worktree.clone()) {
            self.again.insert(worktree);
            return;
        }
        let job = cx.background_spawn({
            let worktree = worktree.clone();
            async move { git::branch_counts(&worktree) }
        });
        cx.spawn(async move |this, cx| {
            let counts = job.await;
            let _ = this.update(cx, |this, cx| {
                this.counting.remove(&worktree);
                let old = match counts {
                    Ok(counts) => this.known.insert(worktree.clone(), counts),
                    // Quietly not shown: a row isn't the place for git's errors.
                    Err(_) => this.known.remove(&worktree),
                };
                if old != this.known.get(&worktree).copied() {
                    cx.notify();
                }
                if this.again.remove(&worktree) {
                    this.refresh(&worktree, cx);
                }
            });
        })
        .detach();
    }

    /// `refresh` for a worktree never counted yet.
    pub fn ensure(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        if !self.known.contains_key(worktree) && !self.counting.contains(worktree) {
            self.refresh(worktree, cx);
        }
    }
}

/// `3 files changed, 120 lines added, 45 removed`.
pub fn tooltip(counts: &ChangeCounts) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    format!(
        "{} changed, {} added, {} removed since the branch left the main branch, committed or not",
        plural(counts.files, "file", "files"),
        plural(counts.added, "line", "lines"),
        counts.removed
    )
}

/// `3 files +120 −45`: the files count muted, the lines in the diff's colors; `None` without
/// changes. The caller adds an id, tooltip and click if it wants them.
pub fn label(counts: &ChangeCounts, theme: &Theme) -> Option<Div> {
    if counts.files == 0 {
        return None;
    }
    let files = if counts.files == 1 { "file" } else { "files" };
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_0p5()
            .rounded_sm()
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{} {files}", counts.files)),
            )
            .child(
                div()
                    .text_color(rgb(theme.diff_added_text))
                    .child(format!("+{}", counts.added)),
            )
            .child(
                div()
                    .text_color(rgb(theme.diff_removed_text))
                    .child(format!("−{}", counts.removed)),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tooltip_says_each_count() {
        let counts = ChangeCounts {
            files: 3,
            added: 120,
            removed: 45,
        };
        assert!(tooltip(&counts).starts_with("3 files changed, 120 lines added, 45 removed"));
        let one = ChangeCounts {
            files: 1,
            added: 1,
            removed: 0,
        };
        assert!(tooltip(&one).starts_with("1 file changed, 1 line added, 0 removed"));
        assert!(label(&ChangeCounts::default(), &Theme::default()).is_none());
    }
}
