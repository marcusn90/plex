//! Branches behind origin (docs/GITHUB.md, "Pulling a branch"): fast-forwarded when a PR's
//! branch is checked out again (`checkout_worktree`) or pulled (`pull_ff`), refused when
//! dirty or diverged, against real git repos in temp dirs (a bare "origin"); the "↓N" marker
//! and Pull button on a Task panel's agent row, and on canvas agent and repo nodes.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::canvas::{Camera, Item, Sides};
use plex::canvas_view;
use plex::git::{Pulled, behind_remote, checkout_worktree, pull_ff};
use plex::state::WorkspaceState;
use plex::status::{Level, Messages};
use plex::task::{Task, TaskAgent};

/// A bare origin with `x.txt` on main and branch `feat` a commit ahead, and a clone of it
/// with a local `feat` tracking origin's. Returns the origin and the clone.
fn origin_and_clone(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let origin = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", "origin.git"],
    );
    let seed = tmp.0.join("seed");
    git(&tmp.0, &["clone", "-q", origin.to_str().unwrap(), "seed"]);
    std::fs::write(seed.join("x.txt"), "x\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "init"]);
    git(&seed, &["push", "-q", "origin", "HEAD:main"]);
    git(&seed, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(seed.join("feat.txt"), "one\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "Feat"]);
    git(&seed, &["push", "-q", "origin", "feat"]);
    git(&tmp.0, &["clone", "-q", origin.to_str().unwrap(), "clone"]);
    let clone = tmp.0.join("clone");
    git(&clone, &["branch", "-q", "--track", "feat", "origin/feat"]);
    (origin, clone)
}

/// Pushes `count` more commits to origin's `feat` (from the seed clone).
fn move_feat(tmp: &TempDir, count: usize) {
    let seed = tmp.0.join("seed");
    for n in 0..count {
        std::fs::write(seed.join("feat.txt"), format!("moved {n}\n")).unwrap();
        git(&seed, &["commit", "-q", "-am", &format!("Moved {n}")]);
    }
    git(&seed, &["push", "-q", "origin", "feat"]);
}

fn rev(dir: &Path, rev: &str) -> String {
    git(dir, &["rev-parse", rev]).trim().to_string()
}

#[test]
fn checkout_worktree_fast_forwards_a_stale_local_pr_branch() {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    // The local copy is from before origin's moved on: Continue from PR checks it out.
    move_feat(&tmp, 2);
    let path = checkout_worktree(&clone, "feat").unwrap();
    assert_eq!(rev(&path, "HEAD"), rev(&origin, "feat"));
    assert_eq!(
        std::fs::read_to_string(path.join("feat.txt")).unwrap(),
        "moved 1\n"
    );

    // Checked out again in our worktree, behind and clean: pulled.
    move_feat(&tmp, 1);
    assert_eq!(checkout_worktree(&clone, "feat").unwrap(), path);
    assert_eq!(rev(&path, "HEAD"), rev(&origin, "feat"));
}

#[test]
fn checkout_worktree_leaves_a_diverged_branch_as_it_is() {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    move_feat(&tmp, 1);
    // A local commit origin lacks.
    git(&clone, &["checkout", "-q", "feat"]);
    std::fs::write(clone.join("local.txt"), "mine\n").unwrap();
    git(&clone, &["add", "."]);
    git(&clone, &["commit", "-q", "-m", "Local"]);
    let local = rev(&clone, "feat");
    git(&clone, &["checkout", "-q", "main"]);
    let path = checkout_worktree(&clone, "feat").unwrap();
    assert_eq!(rev(&path, "HEAD"), local);
    assert_ne!(rev(&path, "HEAD"), rev(&origin, "feat"));
}

#[test]
fn pull_ff_fast_forwards_a_clean_branch_and_refuses_dirty_or_diverged_ones() {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    let path = checkout_worktree(&clone, "feat").unwrap();
    assert_eq!(pull_ff(&path, "feat"), Ok(Pulled::UpToDate));
    assert_eq!(behind_remote(&path, "feat"), Some(0));

    // behind_remote reads the last fetch only.
    move_feat(&tmp, 2);
    assert_eq!(behind_remote(&path, "feat"), Some(0));
    git(&path, &["fetch", "-q", "origin"]);
    assert_eq!(behind_remote(&path, "feat"), Some(2));
    assert_eq!(behind_remote(&path, "nothing"), None);

    // Uncommitted changes: refused, nothing moved.
    std::fs::write(path.join("x.txt"), "changed\n").unwrap();
    let err = pull_ff(&path, "feat").unwrap_err();
    assert!(err.contains("uncommitted changes"), "{err}");
    assert_ne!(rev(&path, "HEAD"), rev(&origin, "feat"));
    git(&path, &["checkout", "-q", "--", "x.txt"]);

    assert_eq!(pull_ff(&path, "feat"), Ok(Pulled::FastForwarded(2)));
    assert_eq!(rev(&path, "HEAD"), rev(&origin, "feat"));
    assert_eq!(behind_remote(&path, "feat"), Some(0));

    // Both moved on: refused, saying what to do.
    move_feat(&tmp, 1);
    std::fs::write(path.join("local.txt"), "mine\n").unwrap();
    git(&path, &["add", "."]);
    git(&path, &["commit", "-q", "-m", "Local"]);
    let local = rev(&path, "HEAD");
    let err = pull_ff(&path, "feat").unwrap_err();
    assert!(
        err.contains("both have commits") && err.contains("merge origin/feat"),
        "{err}"
    );
    assert_eq!(rev(&path, "HEAD"), local);
}

/// Task `id` with an agent per (branch, worktree), named after its branch.
fn task(id: &str, repo: &Path, agents: &[(&str, &Path)], depends_on: &[&str]) -> Task {
    Task {
        id: id.into(),
        title: format!("Task {id}"),
        depends_on: depends_on.iter().map(|id| id.to_string()).collect(),
        agents: (agents.iter())
            .map(|(branch, worktree)| TaskAgent {
                name: branch.to_string(),
                repo: repo.to_path_buf(),
                branch: branch.to_string(),
                worktree: worktree.to_path_buf(),
                ..TaskAgent::default()
            })
            .collect(),
        ..Task::default()
    }
}

/// A workspace with `tasks` and `repo`, a stand-in gh and Claude in `tmp`.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    repo: &Path,
    tasks: Vec<Task>,
) -> (
    Entity<Workspace>,
    Entity<Messages>,
    &'a mut VisualTestContext,
) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let claude = common::script(&tmp.0, "claude", "exec sleep 30");
    let gh = common::script(&tmp.0, "gh", "echo '[]'");
    let messages = cx.new(|_| Messages::default());
    let (dir, repo) = (tmp.0.clone(), repo.to_path_buf());
    let (workspace, cx) = cx.add_window_view({
        let messages = messages.clone();
        |_, cx| {
            let mut workspace = Workspace::from_state(&state, messages, cx);
            workspace.set_gh_program(gh, cx);
            workspace.set_workspaces_dir(dir.join("workspaces"));
            workspace.set_agents_dir(dir.join("agents"));
            workspace.set_claude_program(claude.to_string_lossy().into_owned());
            workspace.add_repos(vec![repo], cx);
            workspace
        }
    });
    cx.run_until_parked();
    (workspace, messages, cx)
}

/// Adds branch `next` on origin on top of `feat`, and a local copy tracking it.
fn add_next(tmp: &TempDir, clone: &Path) {
    let seed = tmp.0.join("seed");
    git(&seed, &["checkout", "-q", "-b", "next"]);
    std::fs::write(seed.join("next.txt"), "next\n").unwrap();
    git(&seed, &["add", "."]);
    git(&seed, &["commit", "-q", "-m", "Next"]);
    git(&seed, &["push", "-q", "origin", "next"]);
    git(&seed, &["checkout", "-q", "feat"]);
    git(clone, &["fetch", "-q", "origin"]);
    git(clone, &["branch", "-q", "--track", "next", "origin/next"]);
}

/// Pushes a commit to origin's `next` (from the seed clone).
fn move_next(tmp: &TempDir) {
    let seed = tmp.0.join("seed");
    git(&seed, &["checkout", "-q", "next"]);
    let old = std::fs::read_to_string(seed.join("next.txt")).unwrap();
    std::fs::write(seed.join("next.txt"), format!("{old}moved\n")).unwrap();
    git(&seed, &["commit", "-q", "-am", "Next moved"]);
    git(&seed, &["push", "-q", "origin", "next"]);
    git(&seed, &["checkout", "-q", "feat"]);
}

/// Waits until `counts` knows each of `worktrees` is behind (`true`) or not.
fn wait_behind(ws: &Entity<Workspace>, worktrees: &[(&Path, bool)], cx: &mut VisualTestContext) {
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    wait_until(cx, &format!("behind: {worktrees:?}"), |cx| {
        cx.read(|cx| {
            let counts = counts.read(cx);
            (worktrees.iter()).all(|(worktree, behind)| {
                !counts.pulling(worktree) && counts.behind(worktree).is_some() == *behind
            })
        })
    });
}

#[gpui::test]
fn the_agent_row_shows_a_branch_behind_origin_and_pull_brings_it_up(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    let worktree = checkout_worktree(&clone, "feat").unwrap();
    move_feat(&tmp, 3);
    // As StackUpdates' check would have: the marker reads the last fetch.
    git(&clone, &["fetch", "-q", "origin"]);
    let tasks = vec![task("t", &clone, &[("feat", &worktree)], &[])];
    let (ws, messages, cx) = open_workspace(cx, &tmp, &clone, tasks);
    ws.update_in(cx, |ws, window, cx| ws.open_task("t", window, cx));
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    wait_until(cx, "the behind count", |cx| {
        cx.read(|cx| counts.read(cx).behind(&worktree) == Some(("feat", 3)))
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-behind-0").is_some());

    click(cx, "task-agent-behind-0-pull");
    wait_until(cx, "the pull", |cx| {
        cx.read(|cx| {
            let counts = counts.read(cx);
            !counts.pulling(&worktree) && counts.behind(&worktree).is_none()
        })
    });
    assert_eq!(rev(&worktree, "HEAD"), rev(&origin, "feat"));
    let said = cx.read(|cx| messages.read(cx).last(Level::Info).map(|m| m.text.clone()));
    assert_eq!(said.as_deref(), Some("feat pulled (3 new commits)"));

    // Refused (uncommitted changes): said in the status bar, nothing moved.
    move_feat(&tmp, 1);
    git(&clone, &["fetch", "-q", "origin"]);
    counts.update(cx, |counts, cx| counts.refresh(&worktree, None, cx));
    wait_until(cx, "behind again", |cx| {
        cx.read(|cx| counts.read(cx).behind(&worktree).is_some())
    });
    std::fs::write(worktree.join("x.txt"), "changed\n").unwrap();
    click(cx, "task-agent-behind-0-pull");
    wait_until(cx, "the refusal", |cx| {
        cx.read(|cx| messages.read(cx).last(Level::Error).is_some())
    });
    let err = cx.read(|cx| messages.read(cx).last(Level::Error).unwrap().text.clone());
    assert!(
        err.contains("Couldn't pull feat") && err.contains("uncommitted"),
        "{err}"
    );
    assert!(cx.read(|cx| counts.read(cx).behind(&worktree).is_some()));
}

#[gpui::test]
fn pull_all_pulls_bottom_first_and_stops_at_the_first_refused(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    add_next(&tmp, &clone);
    let feat = checkout_worktree(&clone, "feat").unwrap();
    let next = checkout_worktree(&clone, "next").unwrap();
    move_feat(&tmp, 1);
    move_next(&tmp);
    git(&clone, &["fetch", "-q", "origin"]);
    // Task b builds on task a: a chain, a's agent bottom.
    let tasks = vec![
        task("a", &clone, &[("feat", &feat)], &[]),
        task("b", &clone, &[("next", &next)], &["a"]),
    ];
    let (ws, messages, cx) = open_workspace(cx, &tmp, &clone, tasks);
    ws.update_in(cx, |ws, window, cx| ws.open_chain("b", window, cx));
    wait_behind(&ws, &[(&feat, true), (&next, true)], cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("chain-agent-behind-a-feat").is_some());
    assert!(cx.debug_bounds("chain-agent-behind-b-next").is_some());

    // feat has uncommitted changes: refused there, next left as it is.
    std::fs::write(feat.join("x.txt"), "changed\n").unwrap();
    let old_next = rev(&next, "HEAD");
    click(cx, "chain-pull-all");
    wait_until(cx, "the refusal", |cx| {
        cx.read(|cx| messages.read(cx).last(Level::Error).is_some())
    });
    let err = cx.read(|cx| messages.read(cx).last(Level::Error).unwrap().text.clone());
    assert!(err.starts_with("Pull all stopped at feat:"), "{err}");
    wait_behind(&ws, &[(&feat, true), (&next, true)], cx);
    assert_eq!(rev(&next, "HEAD"), old_next);

    // Clean: both pulled, the marker gone.
    git(&feat, &["checkout", "-q", "--", "x.txt"]);
    click(cx, "chain-pull-all");
    wait_behind(&ws, &[(&feat, false), (&next, false)], cx);
    assert_eq!(rev(&feat, "HEAD"), rev(&origin, "feat"));
    assert_eq!(rev(&next, "HEAD"), rev(&origin, "next"));
    let said = cx.read(|cx| messages.read(cx).last(Level::Info).map(|m| m.text.clone()));
    assert_eq!(
        said.as_deref(),
        Some("feat pulled (1 new commit); next pulled (1 new commit)")
    );
    cx.run_until_parked();
    assert!(cx.read(|cx| {
        let counts = ws.read(cx).diff_counts().read(cx);
        counts.behind(&feat).is_none() && counts.behind(&next).is_none()
    }));

    // One agent's "⋮" menu pulls it alone; the Task panel's Pull all both of a task's agents.
    move_next(&tmp);
    git(&clone, &["fetch", "-q", "origin"]);
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    counts.update(cx, |counts, cx| counts.refresh(&next, None, cx));
    wait_behind(&ws, &[(&next, true)], cx);
    cx.run_until_parked();
    click(cx, "chain-agent-menu-b-next");
    click(cx, "chain-agent-menu-b-next-pull");
    wait_behind(&ws, &[(&next, false)], cx);
    assert_eq!(rev(&next, "HEAD"), rev(&origin, "next"));
}

#[gpui::test]
fn the_task_panel_pulls_all_its_agents_and_the_pr_panel_shows_behind(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    add_next(&tmp, &clone);
    let feat = checkout_worktree(&clone, "feat").unwrap();
    let next = checkout_worktree(&clone, "next").unwrap();
    move_feat(&tmp, 2);
    move_next(&tmp);
    git(&clone, &["fetch", "-q", "origin"]);
    let tasks = vec![task("t", &clone, &[("feat", &feat), ("next", &next)], &[])];
    let (ws, _, cx) = open_workspace(cx, &tmp, &clone, tasks);
    ws.update_in(cx, |ws, window, cx| ws.open_pr(feat.clone(), window, cx));
    wait_behind(&ws, &[(&feat, true)], cx);
    cx.run_until_parked();
    assert!(cx.debug_bounds("pr-behind").is_some());

    ws.update_in(cx, |ws, window, cx| ws.open_task("t", window, cx));
    wait_behind(&ws, &[(&feat, true), (&next, true)], cx);
    cx.run_until_parked();
    click(cx, "task-pull-all");
    wait_behind(&ws, &[(&feat, false), (&next, false)], cx);
    assert_eq!(rev(&feat, "HEAD"), rev(&origin, "feat"));
    assert_eq!(rev(&next, "HEAD"), rev(&origin, "next"));
}

/// Makes `item`'s node 600 tall (world): every level of an agent's or a repo's shows.
fn make_tall(ws: &Entity<Workspace>, item: &Item, cx: &mut VisualTestContext) {
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                let from = canvas.node(item).unwrap().rect();
                canvas.resize(item, from, Sides { x: 0, y: 1 }, (0., 600. - from.h));
            },
            cx,
        )
    });
    cx.run_until_parked();
}

/// Moves origin's `feat` on by commit `round` and waits until `worktree` is known to be
/// behind it.
fn fall_behind(
    (tmp, round): (&TempDir, usize),
    clone: &Path,
    worktree: &Path,
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) {
    let seed = tmp.0.join("seed");
    std::fs::write(seed.join("feat.txt"), format!("round {round}\n")).unwrap();
    git(&seed, &["commit", "-q", "-am", &format!("Round {round}")]);
    git(&seed, &["push", "-q", "origin", "feat"]);
    git(clone, &["fetch", "-q", "origin"]);
    let counts = cx.read(|cx| ws.read(cx).diff_counts().clone());
    counts.update(cx, |counts, cx| counts.refresh(worktree, None, cx));
    wait_behind(ws, &[(worktree, true)], cx);
}

#[gpui::test]
fn agent_and_repo_nodes_pull_a_branch_behind_origin(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    let worktree = checkout_worktree(&clone, "feat").unwrap();
    move_feat(&tmp, 3);
    git(&clone, &["fetch", "-q", "origin"]);
    let tasks = vec![task("t", &clone, &[("feat", &worktree)], &[])];
    let (ws, _, cx) = open_workspace(cx, &tmp, &clone, tasks);
    ws.update_in(cx, |ws, window, cx| ws.toggle_canvas_mode(window, cx));
    cx.run_until_parked();
    let agent = Item::Agent {
        worktree: worktree.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_show_agents("t", true, cx);
        ws.update_canvas(
            |canvas| {
                canvas.remove(&Item::Task { id: "t".into() });
                canvas.move_to(&agent, 0., 0.);
                canvas.camera = Camera::default();
            },
            cx,
        );
    });
    wait_behind(&ws, &[(&worktree, true)], cx);
    let key = canvas_view::node_key(&agent);

    // The agent node's menu, as its worktree's sidebar heading's.
    click(cx, leak(format!("canvas-node-menu-{key}")));
    click(cx, "canvas-menu-pull");
    wait_behind(&ws, &[(&worktree, false)], cx);
    assert_eq!(rev(&worktree, "HEAD"), rev(&origin, "feat"));

    // Its worktree row's Pull button.
    fall_behind((&tmp, 1), &clone, &worktree, &ws, cx);
    make_tall(&ws, &agent, cx);
    click(cx, leak(format!("canvas-{key}-behind-pull")));
    wait_behind(&ws, &[(&worktree, false)], cx);
    assert_eq!(rev(&worktree, "HEAD"), rev(&origin, "feat"));

    // The repo node's row of that worktree.
    fall_behind((&tmp, 2), &clone, &worktree, &ws, cx);
    let repo = Item::Repo {
        path: clone.clone(),
    };
    ws.update(cx, |ws, cx| {
        ws.canvas_add_repo(&clone, Some((0., 700.)), cx);
        ws.update_canvas(|canvas| canvas.camera = Camera::default(), cx);
    });
    make_tall(&ws, &repo, cx);
    let ix = cx.read(|cx| {
        let card = ws.read(cx).canvas_repo(&clone).unwrap();
        card.worktrees
            .iter()
            .position(|w| w.path == worktree)
            .unwrap()
    });
    let repo_key = canvas_view::node_key(&repo);
    click(
        cx,
        leak(format!("canvas-{repo_key}-worktree-{ix}-behind-pull")),
    );
    wait_behind(&ws, &[(&worktree, false)], cx);
    assert_eq!(rev(&worktree, "HEAD"), rev(&origin, "feat"));
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}
