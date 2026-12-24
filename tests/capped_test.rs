//! scripts/capped-test, the runner `make test` runs each test binary with: a hang fails, naming
//! the tests still running, and stops what they started.

mod common;

use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

use common::{TempDir, script};

fn runner() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/capped-test")
}

#[test]
fn a_hanging_test_binary_is_stopped_naming_its_running_tests() {
    let tmp = TempDir::new();
    let child = tmp.0.join("child");
    // A test binary: lists two tests, ends one, then hangs with a child of its own.
    let binary = script(
        &tmp.0,
        "binary",
        &format!(
            "for a in \"$@\"; do [ \"$a\" = --list ] && {{ printf 'quick: test\\nstuck: test\\n'; exit 0; }}; done\n\
             echo 'test quick ... ok'\n\
             (sleep 2; touch '{}') &\n\
             sleep 30",
            child.display()
        ),
    );
    let start = Instant::now();
    let output = Command::new(runner())
        .arg(&binary)
        .env("TEST_CAP", "1")
        .output()
        .unwrap();
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    assert_eq!(output.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("test quick ... ok"), "{stdout}");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("still running:\n    stuck\n"), "{stderr}");
    assert!(!stderr.contains("quick"), "{stderr}");
    // Its child was stopped with it.
    std::thread::sleep(Duration::from_secs(3));
    assert!(!child.exists());
}

#[test]
fn a_test_binary_that_ends_keeps_its_exit_code() {
    let tmp = TempDir::new();
    let binary = script(&tmp.0, "binary", "echo \"args: $*\"\nexit 101");
    let output = Command::new(runner())
        .args([binary.to_str().unwrap(), "--test-threads=2"])
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(101));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert_eq!(stdout, "args: --test-threads=2\n");
}
