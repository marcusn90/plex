//! "Merge <base> up the stack" (docs/GITHUB.md, "Updating a stack from its base"): a stack whose
//! bottom branch is behind origin/main, merged up bottom first and pushed; and a PR task's stack's
//! lower changes carried up ("Update the PRs above", docs/TASKS.md), against real git repos in
//! temp dirs (a bare "origin"), a stand-in `gh` and a stand-in Claude.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::canvas::{Camera, Item, Sides};
use plex::github::PullRequest;
use plex::panel::PanelType;
use plex::pr_status::PrStatus;
use plex::stack::Stack;
use plex::stack_update::{self, BranchState, Outcome, Plan, PlanBranch, Refusal};
use plex::stack_updates::{StackUpdateEvent, StackUpdates, Step};
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{AgentBase, Task, TaskAgent, TaskPr};
use plex::task_mcp::Scope;

// A stand-in `gh` that knows no PRs.
fn fake_gh(dir: &TempDir) -> PathBuf {
    common::script(&dir.0, "gh", "echo '[]'")
}

/// A bare origin and a repo cloned from it with `shared.txt` on main, and a worktree per branch
/// of the stack a-dev ← b-dev ← c-dev, each started from the one below with a commit of its
/// own, all pushed. Returns the origin, the repo and the worktrees, a's first.
fn stack_repo(tmp: &TempDir) -> (PathBuf, PathBuf, Vec<PathBuf>) {
    let origin = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", "origin.git"],
    );
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    // Plex's own merge commits use the repo's identity.
    git(&repo, &["config", "user.name", "plex"]);
    git(&repo, &["config", "user.email", "plex@test"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    std::fs::write(repo.join("shared.txt"), "one\ntwo\nthree\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(
        &repo,
        &["remote", "add", "origin", origin.to_str().unwrap()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    let mut worktrees = Vec::new();
    let mut from = "main".to_string();
    for id in ["a", "b", "c"] {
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
        git(&dir, &["push", "-q", "origin", &branch]);
        worktrees.push(dir.canonicalize().unwrap());
        from = branch;
    }
    (origin, repo, worktrees)
}

/// Moves main on origin (from another clone): a commit changing `shared.txt`'s `line`.
fn move_main(tmp: &TempDir, origin: &Path, line: &str) {
    let other = tmp.0.join("other");
    if !other.exists() {
        git(&tmp.0, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    }
    git(&other, &["pull", "-q", "origin", "main"]);
    std::fs::write(other.join("shared.txt"), format!("one\n{line}\nthree\n")).unwrap();
    git(&other, &["commit", "-q", "-am", "Main moved"]);
    git(&other, &["push", "-q", "origin", "main"]);
}

/// Whether `origin`'s branch `branch` has origin's main.
fn origin_has_main(origin: &Path, branch: &str) -> bool {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(origin)
        .args(["merge-base", "--is-ancestor", "main", branch])
        .output()
        .unwrap();
    output.status.success()
}

/// Tasks a ← b ← c, each with agent "dev" in its worktree, b's and c's started from the one
/// below's branch.
fn chain_tasks(repo: &Path, worktrees: &[PathBuf]) -> Vec<Task> {
    let ids = ["a", "b", "c"];
    (ids.iter().enumerate())
        .map(|(ix, id)| {
            let below = ix.checked_sub(1).map(|below| ids[below]);
            Task {
                id: id.to_string(),
                title: format!("Task {}", id.to_uppercase()),
                depends_on: below.iter().map(|id| id.to_string()).collect(),
                agents: vec![TaskAgent {
                    name: "dev".into(),
                    repo: repo.to_path_buf(),
                    branch: format!("{id}-dev"),
                    worktree: worktrees[ix].clone(),
                    base: below.map(|below| AgentBase {
                        task: below.into(),
                        branch: format!("{below}-dev"),
                    }),
                    ..TaskAgent::default()
                }],
                ..Task::default()
            }
        })
        .collect()
}

/// A workspace with the chain's tasks and `repo`, its folders and a stand-in Claude in `tmp`.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    repo: &Path,
    worktrees: &[PathBuf],
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    open_with_tasks(cx, tmp, repo, chain_tasks(repo, worktrees))
}

/// A workspace with `tasks` and `repo`, its folders and a stand-in Claude in `tmp`.
fn open_with_tasks<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    repo: &Path,
    tasks: Vec<Task>,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let claude = common::script(&tmp.0, "claude", "exec sleep 30");
    let gh = fake_gh(tmp);
    let (tmp, repo) = (tmp.0.clone(), repo.to_path_buf());
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh, cx);
        workspace.set_workspaces_dir(tmp.join("workspaces"));
        workspace.set_agents_dir(tmp.join("agents"));
        workspace.set_claude_program(claude.to_string_lossy().into_owned());
        workspace.add_repos(vec![repo], cx);
        workspace
    });
    cx.run_until_parked();
    (workspace, cx)
}

fn updates(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Entity<StackUpdates> {
    cx.read(|cx| ws.read(cx).stack_updates().clone())
}

/// Waits until `updates` is done checking which stacks are behind, then says what `worktree`'s
/// is behind.
fn behind(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    cx: &mut VisualTestContext,
) -> Option<String> {
    wait_until(cx, "the check", |cx| {
        cx.read(|cx| !updates.read(cx).checking())
    });
    cx.read(|cx| updates.read(cx).behind(worktree).map(String::from))
}

/// The steps of the run of the stack `worktree`'s branch is in.
fn steps(updates: &Entity<StackUpdates>, worktree: &Path, cx: &VisualTestContext) -> Vec<Step> {
    cx.read(|cx| {
        (updates.read(cx).run_of(worktree)).map_or(Vec::new(), |(_, run)| run.steps.clone())
    })
}

fn wait_for_steps(
    updates: &Entity<StackUpdates>,
    worktree: &Path,
    want: &[Step],
    cx: &mut VisualTestContext,
) {
    wait_until(cx, &format!("steps {want:?}"), |cx| {
        let busy =
            cx.read(|cx| (updates.read(cx).run_of(worktree)).is_some_and(|(_, run)| run.busy));
        !busy && steps(updates, worktree, cx) == want
    });
}

#[gpui::test]
fn a_stack_behind_main_is_merged_up_and_pushed(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let (ws, cx) = open_workspace(cx, &tmp, &repo, &worktrees);
    let updates = updates(&ws, cx);

    // One plan: the chain from its top, bottom first, each a task agent's.
    let plans = cx.read(|cx| updates.read(cx).plans().to_vec());
    assert_eq!(plans.len(), 1);
    let branches: Vec<&str> = (plans[0].branches.iter())
        .map(|branch| branch.branch.as_str())
        .collect();
    assert_eq!(branches, ["a-dev", "b-dev", "c-dev"]);
    assert!(plans[0].branches.iter().all(|branch| branch.agent));
    // Not behind: nothing shown.
    assert_eq!(behind(&updates, &worktrees[0], cx), None);
    ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("chain-update-a-dev-behind").is_none());

    // Main moved on origin: behind once fetched, on every branch's line.
    move_main(&tmp, &origin, "two, on main");
    updates.update(cx, |updates, cx| updates.refresh_now(cx));
    assert_eq!(behind(&updates, &worktrees[2], cx).as_deref(), Some("main"));
    cx.run_until_parked();
    assert!(cx.debug_bounds("chain-update-a-dev-behind").is_some());
    assert!(cx.debug_bounds("chain-update-c-dev-update").is_some());
    // On the Task panel's agent row too.
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-update-0-behind").is_some());
    ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();
    let old_a = git(&origin, &["rev-parse", "a-dev"]);

    // Confirmed first; cancelled, nothing runs.
    click(cx, "chain-update-b-dev-update");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(steps(&updates, &worktrees[0], cx).is_empty());
    click(cx, "chain-update-b-dev-update");
    cx.simulate_prompt_answer("Merge and push");
    wait_for_steps(
        &updates,
        &worktrees[0],
        &[Step::Done, Step::Done, Step::Done],
        cx,
    );

    // Each branch has main, merged (the old tip kept: no force push), and pushed.
    for (ix, branch) in ["a-dev", "b-dev", "c-dev"].iter().enumerate() {
        assert!(
            origin_has_main(&origin, branch),
            "{branch} lacks main on origin"
        );
        let local = git(&worktrees[ix], &["rev-parse", "HEAD"]);
        assert_eq!(local, git(&origin, &["rev-parse", branch]));
    }
    let ancestor = std::process::Command::new("git")
        .arg("-C")
        .arg(&origin)
        .args(["merge-base", "--is-ancestor", old_a.trim(), "a-dev"])
        .status()
        .unwrap();
    assert!(ancestor.success());
    let message = git(&worktrees[1], &["log", "-1", "--format=%s"]);
    assert_eq!(message.trim(), "Merge branch 'a-dev' into b-dev");
    let message = git(&worktrees[0], &["log", "-1", "--format=%s"]);
    assert_eq!(
        message.trim(),
        "Merge remote-tracking branch 'origin/main' into a-dev"
    );
    // Shown as done, and not behind any more.
    cx.run_until_parked();
    assert!(cx.debug_bounds("chain-update-c-dev-step-2-done").is_some());
    assert_eq!(behind(&updates, &worktrees[0], cx), None);
    click(cx, "chain-update-c-dev-dismiss");
    assert!(steps(&updates, &worktrees[0], cx).is_empty());
}

#[gpui::test]
fn a_conflict_goes_to_the_branchs_agent_and_the_stack_goes_on_once_merged(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    // b changed the line main changes too.
    let b = &worktrees[1];
    std::fs::write(b.join("shared.txt"), "one\ntwo, on b\nthree\n").unwrap();
    git(b, &["commit", "-q", "-am", "b's line"]);
    git(b, &["push", "-q", "origin", "b-dev"]);
    git(&worktrees[2], &["merge", "-q", "--no-edit", "b-dev"]);
    git(&worktrees[2], &["push", "-q", "origin", "c-dev"]);
    move_main(&tmp, &origin, "two, on main");
    let (ws, cx) = open_workspace(cx, &tmp, &repo, &worktrees);
    let updates = updates(&ws, cx);
    assert_eq!(behind(&updates, b, cx).as_deref(), Some("main"));

    // The PR panel lists every branch's step.
    ws.update_in(cx, |ws, window, cx| ws.open_pr(b.clone(), window, cx));
    cx.run_until_parked();
    click(cx, "pr-update-update");
    cx.simulate_prompt_answer("Merge and push");
    wait_for_steps(&updates, b, &[Step::Done, Step::Waiting, Step::Pending], cx);
    // The merge was aborted: b is as it was.
    assert!(git(b, &["status", "--porcelain"]).trim().is_empty());
    assert!(origin_has_main(&origin, "a-dev"));
    assert!(!origin_has_main(&origin, "b-dev"));
    cx.run_until_parked();
    assert!(cx.debug_bounds("pr-update-step-1-waiting").is_some());
    assert!(cx.debug_bounds("pr-update-step-2-pending").is_some());
    // b's agent got follow-up work: merge, resolve, test, push.
    let dir = cx.read(|cx| ws.read(cx).task_dir("b").unwrap());
    let follow_up = dir.join("agents/dev/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");
    assert!(text.contains("run the tests"), "{text}");

    // Not merged yet: checking again waits on.
    updates.update(cx, |updates, cx| updates.agent_done(b, cx));
    wait_for_steps(&updates, b, &[Step::Done, Step::Waiting, Step::Pending], cx);
    // The agent merges it (without pushing): the stack goes on, b pushed by Plex.
    let merged = std::process::Command::new("git")
        .arg("-C")
        .arg(b)
        .args(["merge", "-q", "--no-edit", "a-dev"])
        .status()
        .unwrap();
    assert!(!merged.success());
    std::fs::write(b.join("shared.txt"), "one\ntwo, on main and b\nthree\n").unwrap();
    git(b, &["commit", "-q", "-am", "Merge a-dev"]);
    updates.update(cx, |updates, cx| updates.agent_done(b, cx));
    wait_for_steps(&updates, b, &[Step::Done, Step::Done, Step::Done], cx);
    for branch in ["a-dev", "b-dev", "c-dev"] {
        assert!(
            origin_has_main(&origin, branch),
            "{branch} lacks main on origin"
        );
    }
}

#[gpui::test]
fn it_refuses_a_dirty_worktree_a_diverged_branch_and_a_branch_without_worktree(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    move_main(&tmp, &origin, "two, on main");
    let (ws, cx) = open_workspace(cx, &tmp, &repo, &worktrees);
    let updates = updates(&ws, cx);
    assert_eq!(behind(&updates, &worktrees[0], cx).as_deref(), Some("main"));
    let key = cx.read(|cx| updates.read(cx).plans()[0].key());
    let refusal = |cx: &VisualTestContext| {
        cx.read(|cx| {
            updates
                .read(cx)
                .run(&key)
                .and_then(|run| run.refusal.clone())
        })
    };
    let start = |cx: &mut VisualTestContext| {
        updates.update(cx, |updates, cx| updates.start(&key, true, cx));
        wait_until(cx, "the checks", |cx| {
            cx.read(|cx| updates.read(cx).run(&key).is_some_and(|run| !run.busy))
        });
    };

    // b has uncommitted changes.
    std::fs::write(worktrees[1].join("b.txt"), "changed\n").unwrap();
    start(cx);
    let Some(Refusal::Changes { branch, .. }) = refusal(cx) else {
        panic!("{:?}", refusal(cx));
    };
    assert_eq!(branch, "b-dev");
    assert!(
        refusal(cx)
            .unwrap()
            .to_string()
            .contains("uncommitted changes")
    );
    // Nothing merged.
    assert!(!origin_has_main(&origin, "a-dev"));
    git(&worktrees[1], &["checkout", "-q", "--", "b.txt"]);

    // origin's c-dev has a commit c-dev lacks, and c-dev one origin's lacks: diverged.
    let other = tmp.0.join("other");
    git(&other, &["fetch", "-q", "origin"]);
    git(&other, &["checkout", "-q", "-b", "c-dev", "origin/c-dev"]);
    std::fs::write(other.join("c.txt"), "pushed elsewhere\n").unwrap();
    git(&other, &["commit", "-q", "-am", "Elsewhere"]);
    git(&other, &["push", "-q", "origin", "c-dev"]);
    std::fs::write(worktrees[2].join("local.txt"), "local\n").unwrap();
    git(&worktrees[2], &["add", "."]);
    git(&worktrees[2], &["commit", "-q", "-m", "Local"]);
    start(cx);
    assert_eq!(
        refusal(cx),
        Some(Refusal::Diverged {
            branch: "c-dev".into(),
            worktree: worktrees[2].clone(),
        })
    );
    let text = refusal(cx).unwrap().to_string();
    assert!(
        text.contains("c-dev and origin/c-dev both have commits") && text.contains("merge"),
        "{text}"
    );
    // Shown on c-dev's line with what to do; the others only say where it stopped.
    ws.update_in(cx, |ws, window, cx| ws.open_chain("c", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("chain-update-c-dev-ask-merge").is_some());
    assert!(cx.debug_bounds("chain-update-c-dev-message").is_some());
    let a_line = cx.debug_bounds("chain-update-a-dev-stopped-at");
    assert!(a_line.is_some());
    assert!(cx.debug_bounds("chain-update-a-dev-ask-merge").is_none());
    git(
        &worktrees[2],
        &["pull", "-q", "--no-rebase", "origin", "c-dev"],
    );

    // c-dev isn't checked out anywhere: a worktree is offered, then it runs.
    git(
        &repo,
        &["worktree", "remove", worktrees[2].to_str().unwrap()],
    );
    start(cx);
    assert_eq!(refusal(cx), Some(Refusal::NoWorktree("c-dev".into())));
    ws.update_in(cx, |ws, window, cx| {
        ws.open_pr(worktrees[0].clone(), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("pr-update-message").is_some());
    click(cx, "pr-update-add-worktree");
    wait_for_steps(
        &updates,
        &worktrees[0],
        &[Step::Done, Step::Done, Step::Done],
        cx,
    );
    assert!(repo.join(".claude/worktrees/c-dev").is_dir());
    assert!(origin_has_main(&origin, "c-dev"));
}

#[test]
fn a_branch_only_behind_origin_is_fast_forwarded_and_main_merged_up() {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    move_main(&tmp, &origin, "two, on main");
    // b-dev moved on origin (e.g. pushed from another machine): the local one is only behind.
    let other = tmp.0.join("other");
    git(&other, &["fetch", "-q", "origin"]);
    git(&other, &["checkout", "-q", "-b", "b-dev", "origin/b-dev"]);
    std::fs::write(other.join("b.txt"), "pushed elsewhere\n").unwrap();
    git(&other, &["commit", "-q", "-am", "Elsewhere"]);
    git(&other, &["push", "-q", "origin", "b-dev"]);
    let elsewhere = git(&other, &["rev-parse", "HEAD"]);
    let plan = Plan {
        repo: repo.clone(),
        base: Some("main".into()),
        branches: (["a-dev", "b-dev", "c-dev"].iter().zip(&worktrees))
            .map(|(branch, worktree)| PlanBranch {
                branch: branch.to_string(),
                worktree: Some(worktree.clone()),
                ..PlanBranch::default()
            })
            .collect(),
        ..Plan::default()
    };
    let ready = stack_update::prepare(&plan).unwrap();
    assert_eq!(git(&worktrees[1], &["rev-parse", "HEAD"]), elsewhere);
    for (ix, worktree) in ready.worktrees.iter().enumerate() {
        let outcome = stack_update::merge_step(&plan, ix, "main", true, worktree);
        assert_eq!(outcome, Ok(Outcome::Done(None)));
    }
    for branch in ["a-dev", "b-dev", "c-dev"] {
        assert!(origin_has_main(&origin, branch), "{branch} lacks main");
    }
    // Origin's commit kept: nothing forced.
    let kept = std::process::Command::new("git")
        .arg("-C")
        .arg(&origin)
        .args(["merge-base", "--is-ancestor", elsewhere.trim(), "c-dev"])
        .status()
        .unwrap();
    assert!(kept.success());
}

/// The plan of the a-dev ← b-dev ← c-dev stack in `worktrees`, on main.
fn abc_plan(repo: &Path, worktrees: &[PathBuf]) -> Plan {
    Plan {
        repo: repo.to_path_buf(),
        base: Some("main".into()),
        branches: (["a-dev", "b-dev", "c-dev"].iter().zip(worktrees))
            .map(|(branch, worktree)| PlanBranch {
                branch: branch.to_string(),
                worktree: Some(worktree.clone()),
                ..PlanBranch::default()
            })
            .collect(),
        ..Plan::default()
    }
}

#[test]
fn local_main_is_fast_forwarded_when_clean_and_left_when_dirty_or_ahead() {
    // Checked out and clean: fast-forwarded, as a pull would.
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    move_main(&tmp, &origin, "two, on main");
    stack_update::prepare(&abc_plan(&repo, &worktrees)).unwrap();
    assert_eq!(rev(&repo, "main"), rev(&repo, "origin/main"));

    // Checked out with uncommitted changes: left as it was, the run goes on.
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    move_main(&tmp, &origin, "two, on main");
    std::fs::write(repo.join("shared.txt"), "mine\n").unwrap();
    let before = rev(&repo, "main");
    stack_update::prepare(&abc_plan(&repo, &worktrees)).unwrap();
    assert_eq!(rev(&repo, "main"), before);

    // Checked out nowhere: the branch moved without a checkout.
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    git(&repo, &["checkout", "-q", "--detach"]);
    move_main(&tmp, &origin, "two, on main");
    stack_update::prepare(&abc_plan(&repo, &worktrees)).unwrap();
    assert_eq!(rev(&repo, "main"), rev(&repo, "origin/main"));

    // With a commit of its own (not on origin): left as it was.
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    std::fs::write(repo.join("local.txt"), "local\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "Local only"]);
    move_main(&tmp, &origin, "two, on main");
    let before = rev(&repo, "main");
    stack_update::prepare(&abc_plan(&repo, &worktrees)).unwrap();
    assert_eq!(rev(&repo, "main"), before);
}

#[gpui::test]
fn a_conflict_without_an_agent_stops_with_a_terminal_to_merge_it(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let a = &worktrees[0];
    std::fs::write(a.join("shared.txt"), "one\ntwo, on a\nthree\n").unwrap();
    git(a, &["commit", "-q", "-am", "a's line"]);
    move_main(&tmp, &origin, "two, on main");
    let plan = Plan {
        repo: repo.clone(),
        base: Some("main".into()),
        branches: (["a-dev", "b-dev"].iter().zip(&worktrees))
            .map(|(branch, worktree)| PlanBranch {
                branch: branch.to_string(),
                worktree: Some(worktree.clone()),
                ..PlanBranch::default()
            })
            .collect(),
        ..Plan::default()
    };
    let key = plan.key();
    let updates = cx.new(|_| StackUpdates::default());
    let terminals = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    cx.update(|cx| {
        let terminals = terminals.clone();
        cx.subscribe(&updates, move |_, event: &StackUpdateEvent, _| {
            if let StackUpdateEvent::OpenTerminal(dir) = event {
                terminals.borrow_mut().push(dir.clone());
            }
        })
        .detach();
    });
    updates.update(cx, |updates, cx| updates.set_plans(vec![plan], cx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let wait = |cx: &mut TestAppContext, done: &dyn Fn(&mut TestAppContext) -> bool| loop {
        cx.run_until_parked();
        if done(cx) {
            break;
        }
        assert!(std::time::Instant::now() < deadline, "timed out");
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    wait(cx, &|cx| cx.read(|cx| updates.read(cx).behind(a).is_some()));
    updates.update(cx, |updates, cx| updates.start(&key, true, cx));
    wait(cx, &|cx| {
        cx.read(|cx| {
            (updates.read(cx).run(&key))
                .is_some_and(|run| !run.busy && run.steps == [Step::Conflict, Step::Pending])
        })
    });
    assert!(git(a, &["status", "--porcelain"]).trim().is_empty());
    updates.update(cx, |updates, cx| updates.open_terminal(a.clone(), cx));
    assert_eq!(*terminals.borrow(), std::slice::from_ref(a));
}

#[test]
fn a_split_branch_is_merged_into_and_its_parts_rebuilt() {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let a = &worktrees[0];
    // a's branch split into two layers: its code, then its docs.
    std::fs::write(a.join("README.md"), "a's docs\n").unwrap();
    git(a, &["add", "."]);
    git(a, &["commit", "-q", "-m", "Docs"]);
    let mut split = Stack::new("main", "a-dev");
    split.parts.remove(1);
    let source = plex::stack::load(a, Some("main")).unwrap();
    let sides: Vec<String> = (source.hunks.iter())
        .map(|hunk| match hunk.path.as_str() {
            "README.md" => "docs".to_string(),
            _ => "logic".to_string(),
        })
        .collect();
    split.sides = (source.hunks.iter().zip(&sides))
        .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
        .collect();
    plex::stack::build(a, &source, &sides, &split).unwrap();
    move_main(&tmp, &origin, "two, on main");
    git(&repo, &["fetch", "-q", "origin"]);

    let plan = Plan {
        repo: repo.clone(),
        base: Some("main".into()),
        branches: vec![PlanBranch {
            branch: "a-dev".into(),
            worktree: Some(a.clone()),
            agent: true,
            split: Some(split),
            pr: None,
        }],
        task: None,
    };
    assert_eq!(stack_update::behind(&plan).as_deref(), Some("main"));
    let Outcome::Done(Some(rebuilt)) = stack_update::merge_step(&plan, 0, "main", true, a).unwrap()
    else {
        panic!("not rebuilt");
    };
    // The top part is the branch's own tree again, now with main's line; the bottom one has
    // main's line and a's code without its docs.
    let tree = |rev: &str| git(a, &["rev-parse", &format!("{rev}^{{tree}}")]);
    assert_eq!(tree("a-dev-docs"), tree("a-dev"));
    let shared = git(a, &["show", "a-dev-core:shared.txt"]);
    assert!(shared.contains("two, on main"), "{shared}");
    assert!(git(a, &["ls-tree", "--name-only", "a-dev-core"]).contains("a.txt"));
    assert!(!git(a, &["ls-tree", "--name-only", "a-dev-core"]).contains("README.md"));
    assert_eq!(rebuilt.sides.len(), 2);
    assert_eq!(stack_update::behind(&plan), None);
}

/// PR task "pr" continuing the stack a-dev (#12) ← b-dev (#13) ← c-dev (#14), each PR's branch
/// its agent's worktree (logic, tests, docs).
fn pr_task(repo: &Path, worktrees: &[PathBuf]) -> Task {
    let ids = ["a", "b", "c"];
    let names = ["logic", "tests", "docs"];
    let prs = (ids.iter().enumerate())
        .map(|(ix, id)| TaskPr {
            repo: "me/repo".into(),
            number: 12 + ix as u64,
            branch: format!("{id}-dev"),
            local: repo.to_path_buf(),
            below: ix.checked_sub(1).map(|below| format!("{}-dev", ids[below])),
            ..TaskPr::default()
        })
        .collect();
    let agents = (ids.iter().zip(names).enumerate())
        .map(|(ix, (id, name))| TaskAgent {
            name: name.into(),
            repo: repo.to_path_buf(),
            branch: format!("{id}-dev"),
            worktree: worktrees[ix].clone(),
            ..TaskAgent::default()
        })
        .collect();
    Task {
        id: "pr".into(),
        title: "Continue the stack".into(),
        prs,
        agents,
        ..Task::default()
    }
}

/// Checks again without fetching, then says how each branch of the one plan stands.
fn local_states(updates: &Entity<StackUpdates>, cx: &mut VisualTestContext) -> Vec<BranchState> {
    updates.update(cx, |updates, cx| updates.refresh_local(cx));
    wait_until(cx, "the check", |cx| {
        cx.read(|cx| !updates.read(cx).checking())
    });
    cx.read(|cx| {
        let read = updates.read(cx);
        let (_, states) = read.task_plans().next().unwrap();
        states.unwrap().to_vec()
    })
}

fn behind_of(states: &[BranchState]) -> Vec<Option<usize>> {
    states.iter().map(|state| state.behind).collect()
}

fn rev(dir: &Path, rev: &str) -> String {
    git(dir, &["rev-parse", rev]).trim().to_string()
}

fn is_ancestor(dir: &Path, old: &str, new: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["merge-base", "--is-ancestor", old, new])
        .status()
        .unwrap()
        .success()
}

#[gpui::test]
fn a_pr_tasks_stack_is_propagated_up_and_pushed_never_forced(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let (ws, cx) = open_with_tasks(cx, &tmp, &repo, vec![pr_task(&repo, &worktrees)]);
    let updates = updates(&ws, cx);

    // One plan: the PRs bottom first, each its agent's; nothing behind.
    let plans = cx.read(|cx| updates.read(cx).plans().to_vec());
    assert_eq!(plans.len(), 1);
    assert_eq!(plans[0].task.as_deref(), Some("pr"));
    let branches: Vec<_> = (plans[0].branches.iter())
        .map(|branch| (branch.branch.as_str(), branch.pr, branch.agent))
        .collect();
    assert_eq!(
        branches,
        [
            ("a-dev", Some(12), true),
            ("b-dev", Some(13), true),
            ("c-dev", Some(14), true)
        ]
    );
    assert_eq!(local_states(&updates, cx), vec![BranchState::default(); 3]);

    // A commit in the bottom PR: the two above lack it.
    let a = &worktrees[0];
    std::fs::write(a.join("fix.txt"), "the fix\n").unwrap();
    git(a, &["add", "."]);
    git(a, &["commit", "-q", "-m", "Fix"]);
    assert_eq!(
        behind_of(&local_states(&updates, cx)),
        [None, Some(0), Some(0)]
    );
    // A tab showing the top's worktree warns.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_new_panel(PanelType::Diff, worktrees[2].clone(), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("tab-stack-warning-0").is_some());
    // The Task panel: on the rows above, most loudly the top's.
    ws.update_in(cx, |ws, window, cx| ws.open_task("pr", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-update-0-lower").is_some());
    assert!(
        cx.debug_bounds("task-agent-update-1-stack-behind")
            .is_some()
    );
    assert!(cx.debug_bounds("task-agent-update-2-top-stale").is_some());
    assert!(cx.debug_bounds("task-agent-update-2-propagate").is_some());

    // Uncommitted changes in the bottom one: on its row and the top's; updating refuses,
    // naming that worktree, and merges nothing.
    std::fs::write(a.join("fix.txt"), "more\n").unwrap();
    assert!(local_states(&updates, cx)[0].dirty);
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-update-0-dirty-0").is_some());
    assert!(cx.debug_bounds("task-agent-update-2-dirty-0").is_some());
    let key = plans[0].key();
    let run_done = |cx: &mut VisualTestContext| {
        wait_until(cx, "the run", |cx| {
            cx.read(|cx| updates.read(cx).run(&key).is_some_and(|run| !run.busy))
        });
    };
    click(cx, "task-stack-update-0-propagate");
    cx.simulate_prompt_answer("Merge and push");
    run_done(cx);
    let refusal = cx.read(|cx| updates.read(cx).run(&key).unwrap().refusal.clone());
    let Some(Refusal::Changes { branch, worktree }) = refusal else {
        panic!("{refusal:?}");
    };
    assert_eq!((branch.as_str(), &worktree), ("a-dev", a));
    assert!(!worktrees[1].join("fix.txt").exists());
    git(a, &["checkout", "-q", "--", "fix.txt"]);

    // Updated: each branch merged into the one above and pushed, fast-forward.
    let old: Vec<String> = (["b-dev", "c-dev"].iter())
        .map(|branch| rev(&origin, branch))
        .collect();
    click(cx, "task-stack-update-0-propagate");
    cx.simulate_prompt_answer("Merge and push");
    wait_for_steps(&updates, a, &[Step::Done, Step::Done, Step::Done], cx);
    assert_eq!(
        std::fs::read_to_string(worktrees[2].join("fix.txt")).unwrap(),
        "the fix\n"
    );
    for (ix, branch) in ["a-dev", "b-dev", "c-dev"].iter().enumerate() {
        assert_eq!(
            rev(&worktrees[ix], "HEAD"),
            rev(&origin, branch),
            "{branch}"
        );
    }
    assert!(is_ancestor(&origin, &old[0], "b-dev"));
    assert!(is_ancestor(&origin, &old[1], "c-dev"));
    let message = git(&worktrees[2], &["log", "-1", "--format=%s"]);
    assert_eq!(message.trim(), "Merge branch 'b-dev' into c-dev");
    assert_eq!(local_states(&updates, cx), vec![BranchState::default(); 3]);
}

#[gpui::test]
fn the_leads_update_stops_at_a_conflict_and_leaves_the_top_untouched(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let (a, b, c) = (&worktrees[0], &worktrees[1], &worktrees[2]);
    // b and a change the same line.
    std::fs::write(b.join("shared.txt"), "one\ntwo, on b\nthree\n").unwrap();
    git(b, &["commit", "-q", "-am", "b's line"]);
    git(b, &["push", "-q", "origin", "b-dev"]);
    git(c, &["merge", "-q", "--no-edit", "b-dev"]);
    git(c, &["push", "-q", "origin", "c-dev"]);
    std::fs::write(a.join("shared.txt"), "one\ntwo, on a\nthree\n").unwrap();
    git(a, &["commit", "-q", "-am", "a's line"]);
    let (ws, cx) = open_with_tasks(cx, &tmp, &repo, vec![pr_task(&repo, &worktrees)]);
    let updates = updates(&ws, cx);
    assert_eq!(
        behind_of(&local_states(&updates, cx)),
        [None, Some(0), Some(0)]
    );
    let (b_tip, c_tip) = (rev(b, "HEAD"), rev(c, "HEAD"));

    // The lead (its MCP tool) asks; Plex runs it without a confirm.
    ws.update_in(cx, |ws, window, cx| ws.open_lead("pr", window, cx));
    let dir = cx.read(|cx| ws.read(cx).task_dir("pr").unwrap());
    let status = || std::fs::read_to_string(dir.join("status.json")).unwrap_or_default();
    wait_until(cx, "the stack in status.json", |_| {
        status().contains(r##""behind":"#12""##)
    });
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propagate_stack", "arguments": {}},
    });
    let answer = plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    assert!(!answer.contains("isError"), "{answer}");
    wait_for_steps(&updates, a, &[Step::Done, Step::Waiting, Step::Pending], cx);
    assert!(!cx.has_pending_prompt());

    // b's merge was aborted, c untouched, locally and on origin.
    assert!(git(b, &["status", "--porcelain"]).trim().is_empty());
    assert_eq!(rev(b, "HEAD"), b_tip);
    assert_eq!(rev(c, "HEAD"), c_tip);
    assert_eq!(rev(&origin, "c-dev"), c_tip);
    // b's agent was asked to merge it; the lead sees where it waits.
    let follow_up = dir.join("agents/tests/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");
    wait_until(cx, "the step in status.json", |_| {
        status().contains("waiting on its agent")
    });
}

#[gpui::test]
fn an_auto_tasks_lower_commits_go_up_once_the_worktrees_above_are_clean(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, worktrees) = stack_repo(&tmp);
    let (ws, cx) = open_with_tasks(cx, &tmp, &repo, vec![pr_task(&repo, &worktrees)]);
    let updates = updates(&ws, cx);
    let a = &worktrees[0];
    std::fs::write(a.join("fix.txt"), "the fix\n").unwrap();
    git(a, &["add", "."]);
    git(a, &["commit", "-q", "-m", "Fix"]);
    let key = cx.read(|cx| updates.read(cx).plans()[0].key());
    let checked = |cx: &mut VisualTestContext| {
        wait_until(cx, "the check", |cx| {
            cx.read(|cx| !updates.read(cx).checking())
        });
    };

    // The top has uncommitted changes: left alone.
    std::fs::write(worktrees[2].join("c.txt"), "editing\n").unwrap();
    updates.update(cx, |updates, cx| updates.propagate_when_behind(a, cx));
    checked(cx);
    assert!(cx.read(|cx| updates.read(cx).run(&key).is_none()));

    // Clean: it goes up on its own.
    git(&worktrees[2], &["checkout", "-q", "--", "c.txt"]);
    updates.update(cx, |updates, cx| updates.propagate_when_behind(a, cx));
    wait_for_steps(&updates, a, &[Step::Done, Step::Done, Step::Done], cx);
    assert!(worktrees[2].join("fix.txt").exists());
}

/// What someone did to a split stack's bottom layer on GitHub before "Merge main up the stack".
enum OnGitHub {
    // GitHub's "Rebase" on its PR: its commit replayed onto main.
    Rebased,
    // GitHub's "Update branch": main merged into it.
    Updated,
    // A commit of their own.
    Committed,
}

/// a's branch of `stack_repo` split into Logic (#1) and Docs & comments (#2), their PRs pushed
/// to an origin on github.com (served from the bare `origin` by a stand-in ssh, so `rebuild`
/// pushes to it); then main moved and the bottom layer changed on GitHub (`done`). What
/// "Merge main up the stack" merges a into first, its plan.
fn split_stack_changed_on_github(tmp: &TempDir, done: OnGitHub) -> (PathBuf, PathBuf, Plan) {
    let (origin, repo, worktrees) = stack_repo(tmp);
    let a = worktrees[0].clone();
    // ssh's last arg is the remote command; run it on the bare origin instead.
    let body = format!(
        r#"for a; do last="$a"; done
case "$last" in
  git-upload-pack*) exec git upload-pack '{0}' ;;
  git-receive-pack*) exec git receive-pack '{0}' ;;
esac
exit 1"#,
        origin.display()
    );
    let ssh = common::script(&tmp.0, "ssh", &body);
    git(&repo, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(
        &repo,
        &["remote", "set-url", "origin", "git@github.com:me/plex.git"],
    );
    std::fs::write(a.join("README.md"), "a's docs\n").unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-q", "-m", "Docs"]);
    git(&a, &["push", "-q", "origin", "a-dev"]);
    let mut split = Stack::new("main", "a-dev");
    split.parts.remove(1);
    let source = plex::stack::load(&a, Some("main")).unwrap();
    let sides: Vec<String> = (source.hunks.iter())
        .map(|hunk| match hunk.path.as_str() {
            "README.md" => "docs".to_string(),
            _ => "logic".to_string(),
        })
        .collect();
    split.sides = (source.hunks.iter().zip(&sides))
        .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
        .collect();
    plex::stack::build(&a, &source, &sides, &split).unwrap();
    split.parts[0].pr = Some(1);
    split.parts[1].pr = Some(2);
    let parts: Vec<&plex::stack::StackPart> = split.parts.iter().collect();
    let leases = plex::stack::leases(&a, "origin", &split, &parts).unwrap();
    let pushed = plex::stack::push(&a, "origin", &parts, &leases).unwrap();
    split.set_pushed(&pushed);

    move_main(tmp, &origin, "two, on main");
    let other = tmp.0.join("other");
    git(&other, &["fetch", "-q", "origin"]);
    git(
        &other,
        &["checkout", "-q", "-B", "a-dev-core", "origin/a-dev-core"],
    );
    match done {
        OnGitHub::Rebased => git(&other, &["rebase", "-q", "origin/main"]),
        OnGitHub::Updated => git(&other, &["merge", "-q", "--no-edit", "origin/main"]),
        OnGitHub::Committed => {
            std::fs::write(other.join("a.txt"), "a's, reviewed\n").unwrap();
            git(&other, &["commit", "-q", "-am", "Review fix"])
        }
    };
    git(&other, &["push", "-q", "-f", "origin", "a-dev-core"]);
    git(&repo, &["fetch", "-q", "origin"]);
    let plan = Plan {
        repo,
        base: Some("main".into()),
        branches: vec![PlanBranch {
            branch: "a-dev".into(),
            worktree: Some(a),
            agent: true,
            split: Some(split),
            pr: None,
        }],
        task: None,
    };
    (origin, worktrees[0].clone(), plan)
}

#[test]
fn a_layer_github_rebased_or_updated_from_main_is_rebuilt_and_pushed_over() {
    for done in [OnGitHub::Rebased, OnGitHub::Updated] {
        let tmp = TempDir::new();
        let (origin, a, plan) = split_stack_changed_on_github(&tmp, done);
        let Outcome::Done(Some(rebuilt)) =
            stack_update::merge_step(&plan, 0, "main", true, &a).unwrap()
        else {
            panic!("not rebuilt");
        };
        assert!(origin_has_main(&origin, "a-dev"));
        // Both layers rebuilt from a-dev with main in it, pushed over GitHub's commits.
        for part in &rebuilt.parts {
            let head = git(&origin, &["rev-parse", &part.branch]);
            assert_eq!(head.trim(), part.pushed);
            assert_eq!(git(&a, &["rev-parse", &part.branch]), head);
            assert!(origin_has_main(&origin, &part.branch));
        }
        let tree = |rev: &str| git(&origin, &["rev-parse", &format!("{rev}^{{tree}}")]);
        assert_eq!(tree("a-dev-docs"), tree("a-dev"));
    }
}

#[test]
fn a_layer_someone_committed_to_is_left_as_it_was_after_the_merge() {
    let tmp = TempDir::new();
    let (origin, a, plan) = split_stack_changed_on_github(&tmp, OnGitHub::Committed);
    let theirs = git(&origin, &["rev-parse", "a-dev-core"]);
    let local = git(&a, &["rev-parse", "a-dev-core"]);
    let err = stack_update::merge_step(&plan, 0, "main", true, &a).unwrap_err();
    assert_eq!(
        err,
        "Merged origin/main into a-dev and pushed it, but didn't rebuild its stacked PRs: Logic \
        (#1) has commits on GitHub that Plex didn't push: someone changed this PR. Rebuilding the \
        layers would overwrite them, so every layer was left as it was."
    );
    // The merge is pushed; the layers aren't touched, here or on GitHub.
    assert!(origin_has_main(&origin, "a-dev"));
    assert_eq!(git(&origin, &["rev-parse", "a-dev-core"]), theirs);
    assert_eq!(git(&a, &["rev-parse", "a-dev-core"]), local);
}

#[gpui::test]
fn a_repo_nodes_worktree_row_shows_its_stack_and_that_it_is_behind_main(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    let (ws, cx) = open_workspace(cx, &tmp, &repo, &worktrees);
    let updates = updates(&ws, cx);
    move_main(&tmp, &origin, "two, on main");
    updates.update(cx, |updates, cx| updates.refresh_now(cx));
    assert_eq!(behind(&updates, &worktrees[1], cx).as_deref(), Some("main"));
    // Each branch's PR, as looked up.
    ws.update(cx, |ws, cx| {
        ws.pr_statuses().clone().update(cx, |statuses, cx| {
            for (n, (worktree, base)) in (worktrees.iter())
                .zip(["main", "a-dev", "b-dev"])
                .enumerate()
            {
                let pr = PullRequest {
                    number: 10 + n as u64,
                    url: format!("https://github.com/me/repo/pull/{}", 10 + n),
                    title: format!("PR {n}"),
                    body: String::new(),
                    state: "OPEN".into(),
                    is_draft: false,
                    base_ref_name: base.into(),
                };
                statuses.set(worktree.clone(), PrStatus::Pr(pr), cx);
            }
        })
    });
    ws.update_in(cx, |ws, window, cx| {
        ws.toggle_canvas_mode(window, cx);
        ws.canvas_add_repo(&repo, Some((0., 0.)), cx);
    });
    let node = Item::Repo { path: repo.clone() };
    ws.update(cx, |ws, cx| {
        ws.update_canvas(
            |canvas| {
                canvas.camera = Camera::default();
                let from = canvas.node(&node).unwrap().rect();
                canvas.resize(&node, from, Sides { x: 0, y: 1 }, (0., 700. - from.h));
            },
            cx,
        )
    });
    cx.run_until_parked();
    let ix = cx.read(|cx| {
        let card = ws.read(cx).canvas_repo(&repo).unwrap();
        (card.worktrees.iter())
            .position(|w| w.path == worktrees[1])
            .unwrap()
    });

    // b's row, as its sidebar heading: the stacked PRs below and its own.
    let stack = leak(format!("canvas-repo-repo-worktree-{ix}-stack"));
    assert!(cx.debug_bounds(stack).is_some());
    // Its stack is behind main: the warning, a click asking to merge main up it.
    let selector = leak(format!("canvas-repo-repo-worktree-{ix}-behind-base"));
    assert!(cx.debug_bounds(selector).is_some());
    click(cx, selector);
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(steps(&updates, &worktrees[0], cx).is_empty());
    // The stack button opens b's PR's node, not its panel.
    click(cx, stack);
    let pr = Item::Pr {
        repo: repo.clone(),
        branch: "b-dev".into(),
    };
    assert!(cx.read(|cx| ws.read(cx).canvas().contains(&pr)));
    let prs = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::PullRequest)
            .count()
    });
    assert_eq!(prs, 0);
}

fn leak(selector: String) -> &'static str {
    Box::leak(selector.into_boxed_str())
}

/// A PR's branch is the one on origin: one not checked out here (a tracked PR's) is behind
/// once origin's main moves; a stale local one isn't behind once origin's branch has main.
#[test]
fn behind_looks_at_the_branch_on_origin() {
    let tmp = TempDir::new();
    let (origin, repo, worktrees) = stack_repo(&tmp);
    // "solo": a PR's branch on origin only.
    git(&repo, &["push", "-q", "origin", "a-dev:solo"]);
    move_main(&tmp, &origin, "two, on main");
    git(&repo, &["fetch", "-q", "origin"]);
    let plan = |branch: &str, worktree: Option<PathBuf>| Plan {
        repo: repo.clone(),
        base: Some("main".into()),
        branches: vec![PlanBranch {
            branch: branch.into(),
            worktree,
            agent: false,
            split: None,
            pr: Some(12),
        }],
        task: None,
    };
    assert_eq!(
        stack_update::behind(&plan("solo", None)).as_deref(),
        Some("main")
    );

    // Someone merged main into a-dev on GitHub: the local a-dev lacks it, origin's doesn't.
    let other = tmp.0.join("other");
    git(&other, &["fetch", "-q", "origin"]);
    git(&other, &["checkout", "-q", "-b", "a-dev", "origin/a-dev"]);
    git(&other, &["merge", "-q", "--no-edit", "origin/main"]);
    git(&other, &["push", "-q", "origin", "a-dev"]);
    git(&repo, &["fetch", "-q", "origin"]);
    let a = plan("a-dev", Some(worktrees[0].clone()));
    let local = "refs/heads/a-dev";
    assert!(plex::git::ref_lacks_commits_of(
        &repo,
        local,
        "refs/remotes/origin/main"
    ));
    assert_eq!(stack_update::behind(&a), None);
}
