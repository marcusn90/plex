//! `DiffCounts` entity: each worktree's branch changes counted (`git::branch_counts`: files,
//! lines added and removed; a dependent task agent's since its dependency's branch), shared by a workspace's Task panels and sidebar so they don't each
//! run git. Counted when asked (`refresh` / `ensure`), e.g. as an agent works; also the compact
//! `3 files +120 −45` they draw.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{Context, Div, div, prelude::*, rgb};

use crate::git::{self, ChangeCounts};
use crate::task::AgentBase;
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
    // The dependency's branch a task agent's worktree started from, as last asked with.
    bases: HashMap<PathBuf, AgentBase>,
    // The dependency task whose branch a worktree's known counts were compared with; none for
    // the main branch (also when its branch wasn't found).
    vs_task: HashMap<PathBuf, String>,
}

impl DiffCounts {
    pub fn get(&self, worktree: &Path) -> Option<ChangeCounts> {
        self.known.get(worktree).copied()
    }

    /// The dependency task whose branch `worktree`'s counts are since; `None` for the main
    /// branch.
    pub fn vs_task(&self, worktree: &Path) -> Option<&str> {
        self.vs_task.get(worktree).map(String::as_str)
    }

    /// Counts `worktree`'s changes again in the background, since `base`'s branch for a task
    /// agent that started from a dependency's; what was known stays shown meanwhile.
    pub fn refresh(&mut self, worktree: &Path, base: Option<&AgentBase>, cx: &mut Context<Self>) {
        let worktree = worktree.to_path_buf();
        match base {
            Some(base) => self.bases.insert(worktree.clone(), base.clone()),
            None => self.bases.remove(&worktree),
        };
        if !self.counting.insert(worktree.clone()) {
            self.again.insert(worktree);
            return;
        }
        let base = self.bases.get(&worktree).cloned();
        let job = cx.background_spawn({
            let worktree = worktree.clone();
            let branch = base.as_ref().map(|base| base.branch.clone());
            async move { git::branch_counts(&worktree, branch.as_deref()) }
        });
        cx.spawn(async move |this, cx| {
            let counts = job.await;
            let _ = this.update(cx, |this, cx| {
                this.counting.remove(&worktree);
                let old_vs = this.vs_task.remove(&worktree);
                let old = match counts {
                    Ok((compared, counts)) => {
                        if let Some(base) = base.filter(|_| compared.dependency) {
                            this.vs_task.insert(worktree.clone(), base.task);
                        }
                        this.known.insert(worktree.clone(), counts)
                    }
                    // Quietly not shown: a row isn't the place for git's errors.
                    Err(_) => this.known.remove(&worktree),
                };
                if old != this.known.get(&worktree).copied()
                    || old_vs != this.vs_task.get(&worktree).cloned()
                {
                    cx.notify();
                }
                if this.again.remove(&worktree) {
                    let base = this.bases.get(&worktree).cloned();
                    this.refresh(&worktree, base.as_ref(), cx);
                }
            });
        })
        .detach();
    }

    /// `refresh` for a worktree never counted yet, or last counted with another base.
    pub fn ensure(&mut self, worktree: &Path, base: Option<&AgentBase>, cx: &mut Context<Self>) {
        let counted = self.known.contains_key(worktree) || self.counting.contains(worktree);
        if !counted || self.bases.get(worktree) != base {
            self.refresh(worktree, base, cx);
        }
    }
}

/// `3 files changed, 120 lines added, 45 removed`, since the main branch or task `vs_task`'s.
pub fn tooltip(counts: &ChangeCounts, vs_task: Option<&str>) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    let since = match vs_task {
        Some(task) => format!("task {task}'s branch"),
        None => "the main branch".to_string(),
    };
    format!(
        "{} changed, {} added, {} removed since the branch left {since}, committed or not",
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
        assert!(tooltip(&counts, None).starts_with("3 files changed, 120 lines added, 45 removed"));
        assert!(tooltip(&counts, None).contains("since the branch left the main branch"));
        assert!(tooltip(&counts, Some("api")).contains("since the branch left task api's branch"));
        let one = ChangeCounts {
            files: 1,
            added: 1,
            removed: 0,
        };
        assert!(tooltip(&one, None).starts_with("1 file changed, 1 line added, 0 removed"));
        assert!(label(&ChangeCounts::default(), &Theme::default()).is_none());
    }
}
