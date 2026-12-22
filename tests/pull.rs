//! Branches behind origin (docs/GITHUB.md, "Pulling a branch"): fast-forwarded when a PR's
//! branch is checked out again (`checkout_worktree`) or pulled (`pull_ff`), refused when
//! dirty or diverged, against real git repos in temp dirs (a bare "origin").

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, git};
use plex::git::{Pulled, behind_remote, checkout_worktree, pull_ff};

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
