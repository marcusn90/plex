//! `DiffCounts` entity: each worktree's branch changes counted (`git::branch_counts`: files,
//! lines added and removed; a dependent task agent's since its dependency's branch) and how
//! far it's behind `origin`'s branch (as last fetched), shared by a workspace's Task, Chain and
//! PR panels and sidebar so they don't each run git. Counted when asked (`refresh` / `ensure`),
//! e.g. as an agent works or once fetched; pulling (fast-forwarding) a branch or a stack's
//! bottom first; also the compact `3 files +120 −45` and the "↓3" + Pull button they draw.
//! Also each repo's own checkout against origin (`heads`: ahead, behind, uncommitted), fetched
//! now and then, drawn on the sidebar's repo heading.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, Context, Div, Entity, EventEmitter, SharedString, div, prelude::*, rgb,
};

use crate::git::{self, BranchSync, ChangeCounts, Pulled};
use crate::icon::{Icon, icon_button, spinner};
use crate::task::AgentBase;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

/// A pull finished: what it did, or why it stopped (for the status bar).
pub struct PullDone(pub Result<String, String>);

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
    // Worktrees whose branch lacks commits of `origin`'s (last fetched): the branch and how
    // many.
    behind: HashMap<PathBuf, (String, usize)>,
    // Being pulled, alone or in a "Pull all".
    pulling: HashSet<PathBuf>,
    // Repos' own checkouts (where their folder is): how their branch stands against origin's.
    heads: HashMap<PathBuf, BranchSync>,
    // Their looks running now (a fetch can take a while): not started again meanwhile.
    heads_looking: HashSet<PathBuf>,
}

impl EventEmitter<PullDone> for DiffCounts {}

impl DiffCounts {
    pub fn get(&self, worktree: &Path) -> Option<ChangeCounts> {
        self.known.get(worktree).copied()
    }

    /// The dependency task whose branch `worktree`'s counts are since; `None` for the main
    /// branch.
    pub fn vs_task(&self, worktree: &Path) -> Option<&str> {
        self.vs_task.get(worktree).map(String::as_str)
    }

    /// The branch checked out in `worktree` and the commits `origin`'s has that it lacks, when
    /// it's behind.
    pub fn behind(&self, worktree: &Path) -> Option<(&str, usize)> {
        let (branch, count) = self.behind.get(worktree)?;
        Some((branch.as_str(), *count))
    }

    pub fn pulling(&self, worktree: &Path) -> bool {
        self.pulling.contains(worktree)
    }

    /// How the branch checked out in repo checkout `worktree` stands against origin's, once
    /// looked at (`refresh_head`).
    pub fn head(&self, worktree: &Path) -> Option<&BranchSync> {
        self.heads.get(worktree)
    }

    /// Looks again at repo checkout `worktree`'s branch against origin's in the background,
    /// after a `git fetch` with `fetch`; then, fetched, recounts the rest too (which branches
    /// are behind may have changed).
    pub fn refresh_head(&mut self, worktree: &Path, fetch: bool, cx: &mut Context<Self>) {
        let worktree = worktree.to_path_buf();
        if !self.heads_looking.insert(worktree.clone()) {
            return;
        }
        let job = cx.background_spawn({
            let worktree = worktree.clone();
            async move {
                if fetch {
                    // Offline or no access: what was fetched before is shown.
                    let _ = git::fetch(&worktree, "origin");
                }
                git::branch_sync(&worktree)
            }
        });
        cx.spawn(async move |this, cx| {
            let sync = job.await;
            let _ = this.update(cx, |this, cx| {
                this.heads_looking.remove(&worktree);
                let old = match sync {
                    Ok(sync) => this.heads.insert(worktree.clone(), sync),
                    // Quietly not shown, as the counts.
                    Err(_) => this.heads.remove(&worktree),
                };
                if old.as_ref() != this.heads.get(&worktree) {
                    cx.notify();
                }
                if fetch {
                    this.recount_all(cx);
                }
            });
        })
        .detach();
    }

    /// `refresh` every worktree counted so far, and every repo checkout's `refresh_head`: e.g.
    /// `origin` was just fetched.
    pub fn refresh_all(&mut self, cx: &mut Context<Self>) {
        let heads: Vec<PathBuf> = self.heads.keys().cloned().collect();
        for worktree in heads {
            self.refresh_head(&worktree, false, cx);
        }
        self.recount_all(cx);
    }

    /// `refresh` every worktree counted so far.
    fn recount_all(&mut self, cx: &mut Context<Self>) {
        let worktrees: HashSet<PathBuf> = (self.known.keys().chain(self.behind.keys()))
            .cloned()
            .collect();
        for worktree in worktrees {
            let base = self.bases.get(&worktree).cloned();
            self.refresh(&worktree, base.as_ref(), cx);
        }
    }

    /// Fast-forwards the branch checked out in `worktree` to `origin`'s, in the background.
    pub fn pull(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        self.pull_all(vec![worktree.to_path_buf()], cx);
    }

    /// Pulls each worktree's branch in order (a stack's bottom first), stopping at the first
    /// refused, in the background; what happened goes out as `PullDone`.
    pub fn pull_all(&mut self, worktrees: Vec<PathBuf>, cx: &mut Context<Self>) {
        if worktrees.is_empty() || worktrees.iter().any(|w| self.pulling.contains(w)) {
            return;
        }
        self.pulling.extend(worktrees.iter().cloned());
        cx.notify();
        let job = cx.background_spawn({
            let worktrees = worktrees.clone();
            async move { pull_each(&worktrees) }
        });
        cx.spawn(async move |this, cx| {
            let done = job.await;
            let _ = this.update(cx, |this, cx| {
                for worktree in &worktrees {
                    this.pulling.remove(worktree);
                    this.recount(worktree, cx);
                }
                cx.emit(PullDone(done));
                cx.notify();
            });
        })
        .detach();
    }

    /// `refresh` with the base `worktree` was last counted with.
    fn recount(&mut self, worktree: &Path, cx: &mut Context<Self>) {
        let base = self.bases.get(worktree).cloned();
        self.refresh(worktree, base.as_ref(), cx);
        if self.heads.contains_key(worktree) {
            self.refresh_head(worktree, false, cx);
        }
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
            async move {
                let counts = git::branch_counts(&worktree, branch.as_deref());
                (counts, behind_origin(&worktree))
            }
        });
        cx.spawn(async move |this, cx| {
            let (counts, behind) = job.await;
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
                let old_behind = match behind {
                    Some(behind) => this.behind.insert(worktree.clone(), behind),
                    None => this.behind.remove(&worktree),
                };
                if old != this.known.get(&worktree).copied()
                    || old_vs != this.vs_task.get(&worktree).cloned()
                    || old_behind.as_ref() != this.behind.get(&worktree)
                {
                    cx.notify();
                }
                if this.again.remove(&worktree) {
                    this.recount(&worktree, cx);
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

/// The branch checked out in `worktree` and how many commits of `origin`'s it lacks, when
/// any (as last fetched). Blocking.
fn behind_origin(worktree: &Path) -> Option<(String, usize)> {
    let branch = git::head_branch(worktree)?;
    let count = git::behind_remote(worktree, &branch).filter(|count| *count > 0)?;
    Some((branch, count))
}

/// `pull_all`'s work: each worktree's branch pulled in order until one is refused. Blocking
/// (network).
fn pull_each(worktrees: &[PathBuf]) -> Result<String, String> {
    let mut done = Vec::new();
    for worktree in worktrees {
        let pulled = git::head_branch(worktree)
            .ok_or_else(|| {
                let dir = crate::paths::home_relative(worktree);
                (dir.clone(), format!("{dir} has no branch checked out"))
            })
            .and_then(|branch| {
                git::pull_ff(worktree, &branch)
                    .map(|pulled| (branch.clone(), pulled))
                    .map_err(|err| (branch, err))
            });
        match pulled {
            Ok((branch, Pulled::UpToDate)) => done.push(format!("{branch} is up to date")),
            Ok((branch, Pulled::FastForwarded(count))) => {
                let commits = if count == 1 { "commit" } else { "commits" };
                done.push(format!("{branch} pulled ({count} new {commits})"));
            }
            Err((branch, err)) if worktrees.len() == 1 => {
                return Err(format!("Couldn't pull {branch}: {err}"));
            }
            Err((branch, err)) => {
                let before = match done.is_empty() {
                    true => String::new(),
                    false => format!(" (below it: {})", done.join("; ")),
                };
                return Err(format!("Pull all stopped at {branch}: {err}{before}"));
            }
        }
    }
    Ok(done.join("; "))
}

/// "↓3" (warning color) with a Pull button when the branch checked out in `worktree` is behind
/// `origin`'s; a spinner while it's pulled. Selected as `selector` and `<selector>-pull`.
pub fn render_behind(
    counts: &Entity<DiffCounts>,
    worktree: &Path,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = counts.read(cx);
    let pulling = read.pulling(worktree);
    let (branch, count) = read.behind(worktree)?;
    let marker = selector.to_string();
    let pull = format!("{selector}-pull");
    let commits = if count == 1 { "commit" } else { "commits" };
    let tip = format!("origin/{branch} has {count} {commits} {branch} lacks (as last fetched)");
    let button = (!pulling).then(|| {
        let (counts, worktree) = (counts.clone(), worktree.to_path_buf());
        icon_button(
            SharedString::from(pull.clone()),
            Icon::Pull,
            theme.warning,
            theme,
        )
        .debug_selector(move || pull.clone())
        .tooltip(Tooltip::text(format!(
            "Pull: fast-forward {branch} to origin/{branch} (refused with uncommitted changes \
            or when both have new commits)"
        )))
        .on_click(move |_, _, cx| {
            // Not also the click of the row it's on.
            cx.stop_propagation();
            counts.update(cx, |counts, cx| counts.pull(&worktree, cx))
        })
    });
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            .child(
                div()
                    .id(SharedString::from(marker.clone()))
                    .debug_selector(move || marker.clone())
                    .text_color(rgb(theme.warning))
                    .child(format!("↓{count}"))
                    .tooltip(Tooltip::text(tip)),
            )
            .children(button)
            .when(pulling, |this| this.child(spinner(theme.text_muted)))
            .into_any_element(),
    )
}

/// The sidebar repo heading's look at its checkout `worktree`: the branch (warning color when
/// it isn't the default one), "↑2" commits origin lacks, "↓3" origin's it lacks with a Pull
/// button when that's all, and "●" for uncommitted changes. Selected as `<selector>-branch`,
/// `-ahead`, `-behind`, `-pull`, `-dirty`.
pub fn render_head(
    counts: &Entity<DiffCounts>,
    worktree: &Path,
    selector: &str,
    theme: &Theme,
    cx: &App,
) -> Option<AnyElement> {
    let read = counts.read(cx);
    let sync = read.head(worktree)?.clone();
    let pulling = read.pulling(worktree);
    let mark = |name: &str, text: String, color: u32, tip: String| {
        let id = format!("{selector}-{name}");
        div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || id.clone())
            .flex_none()
            .text_color(rgb(color))
            .child(text)
            .tooltip(Tooltip::text(tip))
    };
    let commits = |n: usize| format!("{n} {}", if n == 1 { "commit" } else { "commits" });
    let (name, color, mut tip) = match (&sync.branch, &sync.default) {
        (None, _) => (
            "detached".to_string(),
            theme.warning,
            "HEAD is detached: no branch checked out".to_string(),
        ),
        (Some(branch), Some(default)) if branch != default => (
            branch.clone(),
            theme.warning,
            format!("{branch} is checked out in the repo's folder, not {default}"),
        ),
        (Some(branch), _) => (
            branch.clone(),
            theme.text_muted,
            format!("{branch} is checked out in the repo's folder"),
        ),
    };
    let branch = sync.branch.clone().unwrap_or_default();
    let (ahead, behind) = sync.ahead_behind.unwrap_or_default();
    match sync.ahead_behind {
        None if sync.branch.is_some() => tip.push_str(&format!("; origin has no {branch}")),
        Some((0, 0)) => tip.push_str(&format!(
            "; up to date with origin/{branch} (as last fetched)"
        )),
        _ => {}
    }
    let diverged = ahead > 0 && behind > 0;
    let both = match diverged {
        true => format!("; diverged: merge or rebase onto origin/{branch}, then push"),
        false => String::new(),
    };
    let pull = (behind > 0 && ahead == 0 && !pulling).then(|| {
        let id = format!("{selector}-pull");
        let (counts, worktree) = (counts.clone(), worktree.to_path_buf());
        icon_button(
            SharedString::from(id.clone()),
            Icon::Pull,
            theme.warning,
            theme,
        )
        .debug_selector(move || id.clone())
        .tooltip(Tooltip::text(format!(
            "Pull: fast-forward {branch} to origin/{branch} (refused with uncommitted changes)"
        )))
        .on_click(move |_, _, cx| {
            cx.stop_propagation();
            counts.update(cx, |counts, cx| counts.pull(&worktree, cx))
        })
    });
    Some(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .font_weight(gpui::FontWeight::NORMAL)
            .child(mark("branch", name, color, tip))
            .when(ahead > 0, |this| {
                this.child(mark(
                    "ahead",
                    format!("↑{ahead}"),
                    theme.warning,
                    format!(
                        "{branch} has {} origin/{branch} lacks (not pushed){both}",
                        commits(ahead)
                    ),
                ))
            })
            .when(behind > 0, |this| {
                this.child(mark(
                    "behind",
                    format!("↓{behind}"),
                    theme.warning,
                    format!(
                        "origin/{branch} has {} {branch} lacks (as last fetched){both}",
                        commits(behind)
                    ),
                ))
            })
            .children(pull)
            .when(pulling, |this| this.child(spinner(theme.text_muted)))
            .when(sync.dirty, |this| {
                this.child(mark(
                    "dirty",
                    "●".to_string(),
                    theme.warning,
                    "Uncommitted changes in the repo's folder".to_string(),
                ))
            })
            .into_any_element(),
    )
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
