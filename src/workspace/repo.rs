//! One folder (usually a git repo) of a workspace and its worktrees, reloaded in the background
//! whenever git adds, removes or switches one.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{AppContext, Context, PathPromptOptions, Task, Window};

use super::{SUBAGENT_RETRIES, SUBAGENT_RETRY_DELAY, Workspace, confirm};
use crate::git;
use crate::layout::PanelId;
use crate::paths::{folder_name, home_relative};
use crate::status::Level;
use crate::subagent_task;

pub struct Repo {
    root: PathBuf,
    // Worktrees of the root's repo (empty outside a repo); listed by the sidebar.
    worktrees: Vec<git::Worktree>,
    // Watches the repo's git dir to reload `worktrees`; dropping it stops watching.
    _watch: Task<()>,
    // Looks up agent worktrees' tasks again (`load_worktrees`), and how often it has so far.
    subagent_retry: Option<Task<()>>,
    subagent_retries: u32,
}

impl Repo {
    /// The folder as added; panels in the repo's own worktree start here.
    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn worktrees(&self) -> &[git::Worktree] {
        &self.worktrees
    }

    /// Worktree `dir` is in; the innermost, as worktrees may be nested in the main one.
    pub fn worktree_of(&self, dir: &Path) -> Option<&git::Worktree> {
        self.worktrees
            .iter()
            .filter(|worktree| dir.starts_with(&worktree.path))
            .max_by_key(|worktree| worktree.path.components().count())
    }

    /// Worktree the root is in; `None` outside a repo.
    pub fn own_worktree(&self) -> Option<&git::Worktree> {
        self.worktree_of(&self.root)
    }

    /// Where new panels in `worktree` start; the root itself for its own worktree.
    pub fn worktree_dir(&self, worktree: &git::Worktree) -> PathBuf {
        if self.own_worktree() == Some(worktree) {
            self.root.clone()
        } else {
            worktree.path.clone()
        }
    }

    /// Whether `worktree` can be removed: not the main one (git can't), nor the root's.
    pub fn removable(&self, worktree: &git::Worktree) -> bool {
        self.worktrees.first() != Some(worktree) && self.own_worktree() != Some(worktree)
    }

    /// How deep the folder of the repo that `dir` is in sits, to pick the innermost of nested
    /// repos; `None` when it isn't in the repo.
    pub(super) fn depth_of(&self, dir: &Path) -> Option<usize> {
        let folder = match self.worktree_of(dir) {
            Some(worktree) => &worktree.path,
            None if dir.starts_with(&self.root) => &self.root,
            None => return None,
        };
        Some(folder.components().count())
    }
}

impl Workspace {
    /// Asks for folders (system picker), then adds them as repos; from the canvas menu, their
    /// nodes go where it was opened.
    pub fn pick_repos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Read now: the menu's place is only set while its row runs, not once picked.
        let at = self.canvas_open_place();
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: true,
            prompt: Some("Add to workspace".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            // Cancelled, or the picker failed: nothing to add.
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            // Resolves symlinks and `..`, and drops a folder that no longer exists.
            let roots = cx
                .background_spawn(async move {
                    let roots = paths.into_iter().map(|path| {
                        path.canonicalize()
                            .map_err(|err| format!("Can't add {}: {err}", path.display()))
                    });
                    roots.collect::<Vec<_>>()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                let mut found = Vec::new();
                for root in roots {
                    match root {
                        Ok(root) => found.push(root),
                        Err(err) => this.report(Level::Error, err, cx),
                    }
                }
                this.add_repos_at(found, at, cx);
            });
        })
        .detach();
    }

    /// Adds the folders `roots` (canonical) as repos, as picked by the user; a config
    /// workspace's config lists them too.
    pub fn add_repos(&mut self, roots: Vec<PathBuf>, cx: &mut Context<Self>) {
        let count = self.repos.len();
        for root in roots {
            self.add_repo(root, cx);
        }
        if self.repos.len() > count {
            self.write_config_repos(cx);
        }
    }

    /// Adds the folder `root` as a repo, unless it's one already or a worktree of one. Folders
    /// inside a repo can be added (e.g. repos kept in a common folder).
    pub fn add_repo(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let existing = self.repos.iter().find(|repo| {
            repo.root == root || repo.worktrees.iter().any(|worktree| worktree.path == root)
        });
        if let Some(repo) = existing {
            let text = format!(
                "{} is already in this workspace, in {}",
                root.display(),
                folder_name(repo.root())
            );
            self.report(Level::Info, text, cx);
            return;
        }
        self.push_repo(root, cx);
        cx.notify();
    }

    /// Asks for confirmation (system alert), then removes the repo at `root` (see
    /// `remove_repo`).
    pub fn confirm_remove_repo(
        &mut self,
        root: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panels = self.panels_of_repo(&root).len();
        let mut detail = match panels {
            0 => "Its code review comments will be lost. The folder stays as it is.".to_string(),
            1 => "The panel open in it will be closed and its code review comments lost. The \
                  folder stays as it is."
                .to_string(),
            n => format!(
                "The {n} panels open in it will be closed and its code review comments lost. \
                 The folder stays as it is."
            ),
        };
        if let Some(config) = &self.config {
            detail.push_str(&format!(
                " It's also taken out of {}.",
                home_relative(&config.path)
            ));
        }
        let title = format!(
            "Remove \u{201c}{}\u{201d} from the workspace?",
            folder_name(&root)
        );
        confirm(
            &title,
            &detail,
            "Remove",
            window,
            cx,
            move |this, window, cx| {
                this.remove_repo(&root, window, cx);
                // Removed by the user: a config workspace's config no longer lists it.
                this.write_config_repos(cx);
            },
        );
    }

    /// Takes the repo at `root` out of the workspace, closing its panels and dropping its code
    /// review comments; its folder is left alone.
    pub fn remove_repo(&mut self, root: &Path, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ix) = self.repos.iter().position(|repo| repo.root == root) else {
            return;
        };
        for id in self.panels_of_repo(root) {
            self.close_panel(id, window, cx);
        }
        let in_repo = |dir: &Path| self.repo_of(dir).is_some_and(|repo| repo.root == root);
        let reviews: Vec<PathBuf> = self
            .reviews
            .keys()
            .filter(|repo| in_repo(repo))
            .cloned()
            .collect();
        for review in reviews {
            self.reviews.remove(&review);
        }
        if self
            .new_worktree
            .as_ref()
            .is_some_and(|(repo, _)| repo == root)
        {
            self.new_worktree = None;
        }
        // Dropping it stops its watcher.
        self.repos.remove(ix);
        cx.notify();
    }

    /// Panels in the repo at `root` (not in a repo nested in it).
    fn panels_of_repo(&self, root: &Path) -> Vec<PanelId> {
        self.panels
            .iter()
            .filter(|panel| {
                self.repo_of(&panel.dir)
                    .is_some_and(|repo| repo.root == root)
            })
            .map(|panel| panel.id)
            .collect()
    }

    /// Adds the folder `root` as a repo and starts loading and watching its worktrees.
    pub(super) fn push_repo(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let watch = self.watch_worktrees(root.clone(), cx);
        self.repos.push(Repo {
            root: root.clone(),
            worktrees: Vec::new(),
            _watch: watch,
            subagent_retry: None,
            subagent_retries: 0,
        });
        self.load_worktrees(root, cx);
    }

    /// Reloads the worktrees of the repo at `root` whenever git adds, removes or switches one
    /// (e.g. an agent's).
    fn watch_worktrees(&self, root: PathBuf, cx: &mut Context<Self>) -> Task<()> {
        let (events_tx, mut events_rx) = unbounded();
        cx.spawn(async move |this, cx| {
            let watcher = cx
                .background_spawn({
                    let root = root.clone();
                    async move {
                        // Outside a repo there's nothing to watch.
                        // Canonical, as events name real paths (e.g. /private/var for /var).
                        let dir = git::common_dir(&root).ok()?.canonicalize().ok()?;
                        let git_dir = dir.clone();
                        let mut watcher = notify::recommended_watcher(
                            move |event: notify::Result<notify::Event>| {
                                let Ok(event) = event else { return };
                                if !event.kind.is_access()
                                    && event
                                        .paths
                                        .iter()
                                        .any(|path| worktree_change(&git_dir, path))
                                {
                                    let _ = events_tx.unbounded_send(());
                                }
                            },
                        )
                        .ok()?;
                        // Recursive, as `worktrees/` may not exist yet; other paths are filtered
                        // out.
                        notify::Watcher::watch(
                            &mut watcher,
                            &dir,
                            notify::RecursiveMode::Recursive,
                        )
                        .ok()?;
                        Some(watcher)
                    }
                })
                .await;
            let Some(_watcher) = watcher else { return };
            while events_rx.next().await.is_some() {
                // `git worktree add` writes several files; reload once they're all there.
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                while events_rx.try_recv().is_ok() {}
                let root = root.clone();
                if this
                    .update(cx, |this, cx| this.load_worktrees(root, cx))
                    .is_err()
                {
                    break;
                }
            }
        })
    }

    /// Reloads the worktrees of the repo at `root` in the background.
    pub(super) fn load_worktrees(&self, root: PathBuf, cx: &mut Context<Self>) {
        let projects = self.claude_projects.clone();
        // Outside a repo there are none, and the sidebar just doesn't list any.
        let worktrees = cx.background_spawn({
            let root = root.clone();
            async move {
                let mut worktrees = git::worktrees(&root).unwrap_or_default();
                let mut problems = Vec::new();
                if let Some(projects) = projects {
                    for worktree in &mut worktrees {
                        let lookup = subagent_task::find(
                            &projects,
                            &worktree.path,
                            worktree.branch.as_deref(),
                        );
                        worktree.subagent = lookup.task;
                        problems.extend(lookup.problems);
                    }
                }
                (worktrees, problems)
            }
        });
        cx.spawn(async move |this, cx| {
            let (worktrees, problems) = worktrees.await;
            let _ = this.update(cx, |this, cx| {
                // Removed from the workspace meanwhile.
                let Some(repo) = this.repos.iter_mut().find(|repo| repo.root == root) else {
                    return;
                };
                // Claude Code writes a subagent's meta file just after its worktree, so the
                // reload the new worktree triggers often misses it: look again a few times
                // before reporting it missing.
                let missing = worktrees.iter().any(|worktree| {
                    worktree.subagent.is_none()
                        && worktree
                            .branch
                            .as_deref()
                            .is_some_and(|branch| branch.starts_with("worktree-agent-"))
                });
                // The sidebar shows each worktree's PR: looked up when first listed, and again
                // when its branch changed (else the old branch's PR stays shown).
                let switched: HashSet<PathBuf> = (worktrees.iter())
                    .filter(|new| {
                        (repo.worktrees.iter())
                            .any(|old| old.path == new.path && old.branch != new.branch)
                    })
                    .map(|worktree| worktree.path.clone())
                    .collect();
                repo.worktrees = worktrees;
                let paths: Vec<PathBuf> = repo.worktrees.iter().map(|w| w.path.clone()).collect();
                this.pr_statuses.update(cx, |statuses, cx| {
                    for path in &paths {
                        if switched.contains(path) {
                            statuses.branch_changed(path, cx);
                        } else {
                            statuses.ensure(path, cx);
                        }
                    }
                });
                // Its changes too, counted again on another branch.
                let bases: Vec<_> = (paths.iter())
                    .map(|path| crate::task::agent_base(&this.tasks, path).cloned())
                    .collect();
                // The repo's own checkout against origin (its heading shows it): fetched the
                // first time, then on `watch_heads`' schedule.
                let own = repo.own_worktree().map(|worktree| worktree.path.clone());
                this.diff_counts.update(cx, |counts, cx| {
                    for (path, base) in paths.iter().zip(&bases) {
                        if switched.contains(path) {
                            counts.refresh(path, base.as_ref(), cx);
                        } else {
                            counts.ensure(path, base.as_ref(), cx);
                        }
                    }
                    if let Some(own) = &own {
                        // Tests fetch with `refresh_heads`, when they mean to.
                        let fetch = counts.head(own).is_none() && !crate::IN_TESTS;
                        counts.refresh_head(own, fetch, cx);
                    }
                });
                // Its branches may have moved.
                this.stack_updates
                    .update(cx, |updates, cx| updates.refresh_local(cx));
                cx.notify();
                let retrying = missing && repo.subagent_retries < SUBAGENT_RETRIES;
                if retrying {
                    repo.subagent_retries += 1;
                    repo.subagent_retry = Some(cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SUBAGENT_RETRY_DELAY).await;
                        let _ = this.update(cx, |this, cx| this.load_worktrees(root, cx));
                    }));
                } else {
                    repo.subagent_retries = 0;
                }
                // The tracked PRs of this repo can be looked up now.
                this.look_up_tracked(cx);
                // A branch of a stack may be checked out in another worktree now.
                this.refresh_stack_plans(cx);
                if retrying {
                    return;
                }
                // Worktrees reload often (switching workspaces, opening menus): say each once.
                for (level, text) in problems {
                    if this.reported_subagent_problems.insert(text.clone()) {
                        this.report(level, text, cx);
                    }
                }
            });
        })
        .detach();
    }
}

/// Whether a change at `path` in the repo's `git_dir` can change its worktree list or their
/// branches: `worktrees/<name>` added or removed, a `HEAD` switched. Not index or object writes.
fn worktree_change(git_dir: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(git_dir) else {
        return false;
    };
    let parts: Vec<_> = rel.iter().collect();
    match parts.as_slice() {
        [name] => *name == "HEAD" || *name == "worktrees",
        [worktrees, _] => *worktrees == "worktrees",
        [worktrees, _, head] => *worktrees == "worktrees" && *head == "HEAD",
        // A branch moved (a commit, a merge): how a PR task's stack stands changed.
        [refs, heads, ..] => *refs == "refs" && *heads == "heads",
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worktree_changes_skip_index_and_object_writes() {
        let git_dir = Path::new("/repo/.git");
        let change = |rel: &str| worktree_change(git_dir, &git_dir.join(rel));
        assert!(change("HEAD"));
        assert!(change("worktrees"));
        assert!(change("worktrees/agent-ab12"));
        assert!(change("worktrees/agent-ab12/HEAD"));
        assert!(!change("index"));
        assert!(!change("objects/ab/cdef"));
        assert!(!change("worktrees/agent-ab12/index"));
        assert!(!change("worktrees/agent-ab12/logs/HEAD"));
        assert!(change("refs/heads/feat/login"));
        assert!(!change("refs/remotes/origin/main"));
        assert!(!worktree_change(git_dir, Path::new("/elsewhere/HEAD")));
    }
}
