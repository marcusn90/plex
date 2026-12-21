//! Stacks found on GitHub (docs/GITHUB.md, "Stacked PRs"): linked there (its stacks API) or
//! inferred from the open PRs' bases, against real git repos in temp dirs and a stand-in `gh`.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::pr_view::{PrView, Shown};
use plex::state::{AppState, WorkspaceState};
use plex::status::Messages;
use plex::task::{AgentBase, Task, TaskAgent};

// A stand-in `gh` in its own folder: logs its args to `log` there; lists `pr-<head>.json` as
// branch <head>'s PR and `open.json` as the repo's open PRs; `view-<n>.json` is PR n;
// `stacks.json` is what GitHub's stacks API says (without one, stacks aren't enabled).
fn fake_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
head=""
for a in "$@"; do case "$a" in --head=*) head="${a#--head=}";; esac; done
case "$1 $2" in
  "--version "*) echo "gh version 2.63.0" ;;
  "auth status") ;;
  "repo view") echo '{"nameWithOwner":"me/plex","defaultBranchRef":{"name":"main"}}' ;;
  "pr list") if [ -n "$head" ]; then f="$d/pr-$head.json"; else f="$d/open.json"; fi
    if [ -f "$f" ]; then cat "$f"; else echo '[]'; fi ;;
  "pr view") cat "$d/view-$3.json" ;;
  "api "*) if [ -f "$d/stacks.json" ]; then cat "$d/stacks.json"; else echo 'Not Found (HTTP 404)' >&2; exit 1; fi ;;
  "extension list") printf 'gh stack\tgithub/gh-stack\tv0.3.1\n' ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&dir.0, "gh", body);
    (dir, gh)
}

fn log(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("log")).unwrap_or_default()
}

/// PR #`number` from `head` into `base` in `state`, as `gh pr list --json` lists it.
fn pr_json(head: &str, number: u64, state: &str, base: &str) -> String {
    format!(
        r#"{{"number":{number},"url":"https://github.com/me/plex/pull/{number}","title":"PR {number}","body":"","state":"{state}","isDraft":false,"baseRefName":"{base}","headRefName":"{head}","isCrossRepository":false}}"#
    )
}

/// Branch `head`'s PR #`number`, as the stand-in lists it by branch and views it by number.
fn set_pr(gh_dir: &TempDir, head: &str, number: u64, state: &str, base: &str) {
    let json = pr_json(head, number, state, base);
    std::fs::write(
        gh_dir.0.join(format!("pr-{head}.json")),
        format!("[{json}]"),
    )
    .unwrap();
    std::fs::write(gh_dir.0.join(format!("view-{number}.json")), json).unwrap();
}

/// The repo's open PRs (head, number, base), as the stand-in lists them.
fn set_open(gh_dir: &TempDir, prs: &[(&str, u64, &str)]) {
    let prs: Vec<String> = (prs.iter())
        .map(|(head, number, base)| pr_json(head, *number, "OPEN", base))
        .collect();
    std::fs::write(gh_dir.0.join("open.json"), format!("[{}]", prs.join(","))).unwrap();
}

/// A repo with a GitHub origin (never reached) and worktrees `a` on `a-dev` and `b` on
/// `b-dev`, started from `a-dev`. Returns (repo, a, b).
fn chain_repo(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf) {
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(
        &repo,
        &["remote", "add", "origin", "git@github.com:me/plex.git"],
    );
    let mut worktrees = Vec::new();
    let mut from = "main".to_string();
    for id in ["a", "b"] {
        let dir = tmp.0.join(id);
        let branch = format!("{id}-dev");
        let path = dir.to_str().unwrap();
        git(
            &repo,
            &["worktree", "add", "-q", "-b", &branch, path, &from],
        );
        std::fs::write(dir.join(format!("{id}.txt")), format!("{id}'s\n")).unwrap();
        git(&dir, &["add", "."]);
        git(&dir, &["commit", "-q", "-m", &format!("Task {id}")]);
        worktrees.push(dir.canonicalize().unwrap());
        from = branch;
    }
    (repo, worktrees[0].clone(), worktrees[1].clone())
}

/// Task a with its agent on `a-dev`, task b depending on it with its agent started from there.
fn chain_tasks(repo: &Path, a: &Path, b: &Path) -> Vec<Task> {
    let agent = |branch: &str, worktree: &Path, base: Option<AgentBase>| TaskAgent {
        name: "dev".into(),
        repo: repo.to_path_buf(),
        branch: branch.into(),
        worktree: worktree.to_path_buf(),
        base,
        ..TaskAgent::default()
    };
    vec![
        Task {
            id: "a".into(),
            title: "Task A".into(),
            agents: vec![agent("a-dev", a, None)],
            ..Task::default()
        },
        Task {
            id: "b".into(),
            title: "Task B".into(),
            depends_on: vec!["a".into()],
            agents: vec![agent(
                "b-dev",
                b,
                Some(AgentBase {
                    task: "a".into(),
                    branch: "a-dev".into(),
                }),
            )],
            ..Task::default()
        },
    ]
}

fn pr_view(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<PrView> {
    cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .find_map(|panel| panel.view.clone().downcast::<PrView>().ok())
            .unwrap()
    })
}

#[gpui::test]
fn a_stack_linked_on_github_shows_as_linked(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    set_open(&gh_dir, &[("b-dev", 2, "a-dev"), ("a-dev", 1, "main")]);
    // Linked on GitHub's website, not by Plex.
    let stacks = r#"[{"number":3,"pull_requests":[
        {"number":1,"state":"open","merged_at":null,"head":{"ref":"a-dev"}},
        {"number":2,"state":"open","merged_at":null,"head":{"ref":"b-dev"}}]}]"#;
    std::fs::write(gh_dir.0.join("stacks.json"), stacks).unwrap();
    let state = WorkspaceState {
        name: "w".into(),
        tasks: chain_tasks(&repo, &a, &b),
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let gh_path = gh.clone();
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh_path, cx);
        workspace.set_workspaces_dir(tmp.0.join("workspaces"));
        workspace.add_repos(vec![repo.clone()], cx);
        workspace
    });

    // The worktrees' PRs are looked up as the sidebar lists them, with their stack: task b's
    // agent's chain is linked.
    wait_until(cx, "linked from GitHub", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[1].agents[0].chain_linked)
    });
    assert!(log(&gh_dir).contains("api repos/me/plex/stacks?pull_request=2\n"));
    // Nor in place: no Link as stack on task b's agent row.
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    wait_until(cx, "b's PR badge", |cx| {
        cx.debug_bounds("task-agent-pr-web-0").is_some()
    });
    assert!(cx.debug_bounds("task-agent-link-stack-0").is_none());
    ws.update_in(cx, |ws, window, cx| ws.open_pr(b.clone(), window, cx));
    let view = pr_view(&ws, cx);
    wait_until(cx, "the PRs", |cx| {
        cx.read(|cx| {
            let view = view.read(cx);
            matches!(view.shown(), Shown::Pr(..)) && view.dep_pr().is_some()
        })
    });
    // No Link as stack: it is one.
    assert!(cx.read(|cx| !view.read(cx).can_link_chain()));
    assert!(cx.debug_bounds("pr-chain-linked").is_some());
    assert!(cx.debug_bounds("pr-chain-link").is_none());
    assert!(!log(&gh_dir).contains("stack link"));

    // Task a's PR merges: GitHub keeps it in the stack, and rebases b's itself.
    set_pr(&gh_dir, "a-dev", 1, "MERGED", "main");
    set_open(&gh_dir, &[("b-dev", 2, "a-dev")]);
    let statuses = cx.read(|cx| ws.read(cx).pr_statuses().clone());
    statuses.update(cx, |statuses, cx| {
        statuses.refresh(&b, cx);
        // Task a's, looked up while open for the Task panel above.
        statuses.refresh(&a, cx);
        statuses.refresh_branch(&a, "a-dev", cx);
    });
    view.update(cx, |view, cx| view.check(cx));
    wait_until(cx, "the merged PR", |cx| {
        cx.read(|cx| {
            view.read(cx)
                .dep_pr()
                .is_some_and(|pr| pr.state == "MERGED")
        })
    });
    assert!(log(&gh_dir).contains("pr view 1 --repo=me/plex"));
    assert!(cx.read(|cx| ws.read(cx).tasks()[1].agents[0].chain_linked));
    assert!(cx.debug_bounds("pr-dep-merged").is_some());
    assert_eq!(cx.read(|cx| view.read(cx).retarget()), None);
    assert!(cx.debug_bounds("pr-retarget").is_none());
    assert!(cx.debug_bounds("pr-dep-rebase").is_none());

    // The Chain panel says so too, instead of the warning.
    ws.update_in(cx, |ws, window, cx| ws.open_chain("b", window, cx));
    wait_until(cx, "the chain's note", |cx| {
        cx.debug_bounds("chain-on-merged-b-dev").is_some()
    });
    assert!(cx.debug_bounds("chain-on-warning-b-dev").is_none());
    // Its menu has no Retarget, Link as stack or Ask agent to rebase.
    common::click(cx, "chain-agent-menu-b-dev");
    assert!(cx.debug_bounds("chain-agent-menu-b-dev-claude").is_some());
    for selector in [
        "chain-agent-menu-b-dev-retarget",
        "chain-agent-menu-b-dev-link-stack",
        "chain-agent-menu-b-dev-rebase",
    ] {
        assert!(cx.debug_bounds(selector).is_none(), "{selector}");
    }
}

#[gpui::test]
fn a_plain_worktrees_inferred_stack_shows_in_the_sidebar_and_pr_panel(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, _a, b) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    set_open(&gh_dir, &[("b-dev", 2, "a-dev"), ("a-dev", 1, "main")]);
    cx.update(plex::init);
    let state = AppState {
        sidebar_open: true,
        sidebar_width: 300.,
        workspaces: vec![WorkspaceState {
            name: "w".into(),
            repos: vec![repo.clone()],
            expanded: true,
            ..WorkspaceState::default()
        }],
        ..AppState::default()
    };
    let root = tmp.0.clone();
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        plex::workspaces::Workspaces::restore(
            Workspace::with_shell,
            &state,
            Vec::new(),
            root,
            window,
            cx,
        )
    });
    let ws = workspaces.read_with(cx, |workspaces, _| workspaces.active_workspace().clone());
    ws.update(cx, |ws, cx| ws.set_gh_program(gh.clone(), cx));
    let statuses = cx.read(|cx| ws.read(cx).pr_statuses().clone());
    statuses.update(cx, |statuses, cx| statuses.refresh(&b, cx));

    // No stacks API here: the stack is inferred from the PRs' bases, not linked.
    wait_until(cx, "the sidebar's stack button", |cx| {
        cx.debug_bounds("sidebar-worktree-stack-0-b-dev-count-2")
            .is_some()
    });
    let stack = cx.read(|cx| statuses.read(cx).stack(&b).cloned()).unwrap();
    assert_eq!(stack.linked, None);
    let branches: Vec<&str> = stack.prs.iter().map(|pr| pr.branch.as_str()).collect();
    assert_eq!(branches, ["a-dev", "b-dev"]);
    // Its own PR is in the stack's button, not on its own.
    assert!(cx.debug_bounds("sidebar-worktree-pr-0-b-dev").is_none());

    // Its PR panel shows the stack too.
    ws.update_in(cx, |ws, window, cx| ws.open_pr(b.clone(), window, cx));
    wait_until(cx, "the PR panel's stack button", |cx| {
        cx.debug_bounds("pr-found-stack-count-2").is_some()
    });
}
