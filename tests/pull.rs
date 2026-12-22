//! Branches behind origin (docs/GITHUB.md, "Pulling a branch"): fast-forwarded when a PR's
//! branch is checked out again (`checkout_worktree`) or pulled (`pull_ff`), refused when
//! dirty or diverged, against real git repos in temp dirs (a bare "origin"); the "↓N" marker
//! and Pull button on a Task panel's agent row.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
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

/// A workspace with task "t" whose agent "dev" works on `feat` in `worktree`, a stand-in gh
/// and Claude in `tmp`.
fn open_task<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    repo: &Path,
    worktree: &Path,
) -> (
    Entity<Workspace>,
    Entity<Messages>,
    &'a mut VisualTestContext,
) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![Task {
            id: "t".into(),
            title: "Task T".into(),
            agents: vec![TaskAgent {
                name: "dev".into(),
                repo: repo.to_path_buf(),
                branch: "feat".into(),
                worktree: worktree.to_path_buf(),
                ..TaskAgent::default()
            }],
            ..Task::default()
        }],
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

#[gpui::test]
fn the_agent_row_shows_a_branch_behind_origin_and_pull_brings_it_up(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, clone) = origin_and_clone(&tmp);
    let worktree = checkout_worktree(&clone, "feat").unwrap();
    move_feat(&tmp, 3);
    // As StackUpdates' check would have: the marker reads the last fetch.
    git(&clone, &["fetch", "-q", "origin"]);
    let (ws, messages, cx) = open_task(cx, &tmp, &clone, &worktree);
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
    counts.update(cx, |counts, cx| counts.refresh(&worktree, cx));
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
