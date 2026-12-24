//! Helpers shared by the UI / e2e tests (docs/REFACTORING.md X1: the other test files still
//! have their own copies).
#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Modifiers, VisualTestContext};

/// Fresh empty dir per test (canonical, so it compares equal to resolved paths); removed on drop.
pub struct TempDir(pub PathBuf);

impl TempDir {
    pub fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-test-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Runs git in `dir` with a test identity; its stdout. Panics on failure.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=plex", "-c", "user.email=plex@test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// Writes an executable shell script `name` in `dir` running `body`.
pub fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    path
}

/// Shell lines for a stand-in script: waits until `file` exists in its folder, or exits 1 after
/// about `seconds`. A test that dies before making the file takes its temp folder with it, so
/// without the limit its stand-in would wait forever.
pub fn wait_for_file(file: &str, seconds: u32) -> String {
    // 20 looks a second.
    let looks = seconds * 20;
    format!(
        "i=0\nwhile [ ! -f {file} ]; do i=$((i+1)); [ $i -le {looks} ] || exit 1; sleep 0.05; done"
    )
}

pub fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

/// Lets background work (real processes) run until `done`; fails after 10 s.
pub fn wait_until(
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        if done(cx) {
            return;
        }
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}
