//! PR actions run in place (`pr_actions`): Create PR, Create stacked PRs, Link as stack and
//! Retarget from the Task panel's agent row and the Chain panel's agent menu, against real git
//! repos in temp dirs and a stand-in `gh`.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::panel::PanelType;
use plex::pr_status::PrStatus;
use plex::stack::{Stack, StackPart};
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::task::{AgentBase, Task, TaskAgent};

// A stand-in `gh` in its own folder: logs its args to `log` there, lists `pr-<head>.json` as
// branch <head>'s PR, and `pr create` makes one (#12, #13, …) into that file. A `no-auth` file
// there makes it logged out, `no-stack` leaves its stack extension out.
fn fake_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = r#"d=$(dirname "$0")
echo "$*" >> "$d/log"
head=""; base=""
for a in "$@"; do case "$a" in --head=*) head="${a#--head=}";; --base=*) base="${a#--base=}";; esac; done
case "$1 $2" in
  "--version "*) echo "gh version 2.63.0" ;;
  "auth status") if [ -f "$d/no-auth" ]; then echo "You are not logged into any GitHub hosts." >&2; exit 1; fi ;;
  "repo view") echo '{"nameWithOwner":"me/plex","defaultBranchRef":{"name":"main"}}' ;;
  "pr list") if [ -f "$d/pr-$head.json" ]; then cat "$d/pr-$head.json"; else echo '[]'; fi ;;
  "pr create") cat > "$d/body"; n=$(( $(cat "$d/n" 2>/dev/null || echo 11) + 1 )); echo $n > "$d/n"
    echo "https://github.com/me/plex/pull/$n"
    echo "[{\"number\":$n,\"url\":\"https://github.com/me/plex/pull/$n\",\"title\":\"T\",\"body\":\"\",\"state\":\"OPEN\",\"isDraft\":false,\"baseRefName\":\"$base\"}]" > "$d/pr-$head.json" ;;
  "pr edit") ;;
  "extension list") [ -f "$d/no-stack" ] || printf 'gh stack\tgithub/gh-stack\tv0.3.1\n' ;;
  "stack link") echo "Linked" ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&dir.0, "gh", body);
    (dir, gh)
}

fn log(gh_dir: &TempDir) -> String {
    std::fs::read_to_string(gh_dir.0.join("log")).unwrap_or_default()
}

/// Makes branch `head`'s PR #`number` in `state`, merging into `base`, as the stand-in lists it.
fn set_pr(gh_dir: &TempDir, head: &str, number: u64, state: &str, base: &str) {
    let json = format!(
        r#"[{{"number":{number},"url":"https://github.com/me/plex/pull/{number}","title":"PR {number}","body":"","state":"{state}","isDraft":false,"baseRefName":"{base}"}}]"#
    );
    std::fs::write(gh_dir.0.join(format!("pr-{head}.json")), json).unwrap();
}

/// A repo with an origin on github.com, served from a local bare repo by a stand-in ssh, `main`
/// pushed; task a's agent's worktree on `a-dev` (one commit, not pushed) and task b's on
/// `b-dev`, started from `a-dev` (one more commit). Returns (repo, a's worktree, b's, bare).
fn chain_repo(tmp: &TempDir) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "plex"),
        ("user.email", "plex@test"),
        ("commit.gpgsign", "false"),
    ] {
        git(&repo, &["config", key, value]);
    }
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let bare = tmp.0.join("origin.git");
    git(
        &tmp.0,
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    // ssh's last arg is the remote command (`git-upload-pack 'me/plex.git'`); run it on the
    // bare repo instead.
    let body = format!(
        r#"for a; do last="$a"; done
case "$last" in
  git-upload-pack*) exec git upload-pack '{bare}' ;;
  git-receive-pack*) exec git receive-pack '{bare}' ;;
esac
exit 1"#,
        bare = bare.display()
    );
    let ssh = common::script(&tmp.0, "ssh", &body);
    git(&repo, &["config", "core.sshCommand", ssh.to_str().unwrap()]);
    git(
        &repo,
        &["remote", "add", "origin", "git@github.com:me/plex.git"],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    let a = tmp.0.join("a");
    git(
        &repo,
        &["worktree", "add", "-q", "-b", "a-dev", a.to_str().unwrap()],
    );
    std::fs::write(a.join("b.txt"), "a's\n").unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-q", "-m", "Task a"]);
    let b = tmp.0.join("b");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "b-dev",
            b.to_str().unwrap(),
            "a-dev",
        ],
    );
    std::fs::write(b.join("c.txt"), "b's\n").unwrap();
    git(&b, &["add", "."]);
    git(&b, &["commit", "-q", "-m", "Task b"]);
    (
        repo,
        a.canonicalize().unwrap(),
        b.canonicalize().unwrap(),
        bare,
    )
}

/// Task a with its agent on `a-dev`, task b depending on it with its agent started from there.
fn chain_tasks(repo: &Path, a: &Path, b: &Path) -> Vec<Task> {
    let agent = |branch: &str, worktree: &Path, base: Option<AgentBase>| TaskAgent {
        name: "dev".into(),
        repo: repo.to_path_buf(),
        branch: branch.into(),
        worktree: worktree.to_path_buf(),
        work_summary: "What it did.".into(),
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

/// A workspace with `tasks`, running `gh`.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tasks: Vec<Task>,
    gh: &Path,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let gh = gh.to_path_buf();
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh, cx);
        workspace
    });
    cx.run_until_parked();
    (workspace, cx)
}

fn open_task(ws: &Entity<Workspace>, id: &str, cx: &mut VisualTestContext) {
    ws.update_in(cx, |ws, window, cx| ws.open_task(id, window, cx));
    cx.run_until_parked();
}

fn open_chain(ws: &Entity<Workspace>, id: &str, cx: &mut VisualTestContext) {
    ws.update_in(cx, |ws, window, cx| ws.open_chain(id, window, cx));
    cx.run_until_parked();
}

fn wait_for(cx: &mut VisualTestContext, selector: &'static str) {
    wait_until(cx, selector, move |cx| cx.debug_bounds(selector).is_some());
}

fn agent(ws: &Entity<Workspace>, task: usize, cx: &VisualTestContext) -> TaskAgent {
    cx.read(|cx| ws.read(cx).tasks()[task].agents[0].clone())
}

#[gpui::test]
fn create_pr_from_the_task_panels_agent_row(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b, bare) = chain_repo(&tmp);
    let (ws, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh);
    open_task(&ws, "a", cx);
    wait_for(cx, "task-agent-create-pr-0");
    click(cx, "task-agent-create-pr-0");
    let found = a.clone();
    let statuses = cx.read(|cx| ws.read(cx).pr_statuses().clone());
    wait_until(cx, "the PR", move |cx| {
        cx.read(|cx| matches!(statuses.read(cx).get(&found), PrStatus::Pr(pr) if pr.number == 12))
    });
    // Pushed, made from the task's title and the agent's summary, merging into main.
    let log = log(&gh_dir);
    assert!(
        log.contains("pr create --repo=me/plex --head=a-dev --base=main --title=Task A"),
        "{log}"
    );
    assert_eq!(
        std::fs::read_to_string(gh_dir.0.join("body")).unwrap(),
        "What it did."
    );
    assert!(!git(&bare, &["branch", "--list", "a-dev"]).is_empty());
    // Made: Create PR isn't offered anymore, its badge shows.
    wait_for(cx, "task-agent-pr-web-0");
    let actions = cx.read(|cx| {
        let ws = ws.read(cx);
        let statuses = ws.pr_statuses().read(cx);
        plex::pr_actions::offered(&ws.tasks()[0].agents[0], statuses, None)
    });
    assert_eq!(actions, None);
}

#[gpui::test]
fn create_and_link_stacked_prs_from_the_task_panels_agent_row(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b, bare) = chain_repo(&tmp);
    // Task a's branch split in two parts, built locally only.
    git(&repo, &["branch", "a-core", "a-dev"]);
    git(&repo, &["branch", "a-docs", "a-dev"]);
    let part = |id: &str, name: &str, branch: &str| StackPart {
        id: id.into(),
        name: name.into(),
        branch: branch.into(),
        ..StackPart::default()
    };
    let mut tasks = chain_tasks(&repo, &a, &b);
    tasks[0].agents[0].stack = Some(Stack {
        base: "main".into(),
        parts: vec![
            part("logic", "Logic", "a-core"),
            part("docs", "Docs & comments", "a-docs"),
        ],
        ..Stack::default()
    });
    tasks.truncate(1);
    let (ws, cx) = open_workspace(cx, tasks, &gh);
    open_task(&ws, "a", cx);
    wait_for(cx, "task-agent-create-stack-0");
    click(cx, "task-agent-create-stack-0");
    wait_until(cx, "the linked stack", |cx| {
        agent(&ws, 0, cx).stack.is_some_and(|stack| {
            stack.linked && stack.parts[0].pr == Some(12) && stack.parts[1].pr == Some(13)
        })
    });
    let log = log(&gh_dir);
    let core = log.find("--head=a-core --base=main --title=Task A (logic)");
    let docs = log.find("--head=a-docs --base=a-core --title=Task A (docs & comments)");
    assert!(core.is_some() && docs.is_some() && core < docs, "{log}");
    assert!(
        log.contains(
            "stack link https://github.com/me/plex/pull/12 https://github.com/me/plex/pull/13\n"
        ),
        "{log}"
    );
    // What was pushed is saved as the parts' lease.
    let stack = agent(&ws, 0, cx).stack.unwrap();
    for part in &stack.parts {
        assert_eq!(part.pushed, git(&bare, &["rev-parse", &part.branch]).trim());
    }
    // Both parts' badges; nothing left to create or link.
    wait_for(cx, "task-agent-part-pr-0-1");
    assert!(cx.debug_bounds("task-agent-link-stack-0").is_none());
}

#[gpui::test]
fn link_as_stack_from_the_chain_panels_menu(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b, _) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    let (ws, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh);
    open_chain(&ws, "b", cx);
    wait_for(cx, "chain-agent-pr-b-dev");
    click(cx, "chain-agent-menu-b-dev");
    wait_for(cx, "chain-agent-menu-b-dev-link-stack");
    click(cx, "chain-agent-menu-b-dev-link-stack");
    wait_until(cx, "the link", |cx| agent(&ws, 1, cx).chain_linked);
    assert!(
        log(&gh_dir).contains(
            "stack link https://github.com/me/plex/pull/1 https://github.com/me/plex/pull/2\n"
        ),
        "{}",
        log(&gh_dir)
    );
    // In place: no PR panel opened.
    assert!(cx.read(|cx| {
        (ws.read(cx).panels().iter()).all(|panel| panel.kind != PanelType::PullRequest)
    }));
    // Linked: not offered again.
    click(cx, "chain-agent-menu-b-dev");
    assert_eq!(
        cx.read(|cx| {
            let ws = ws.read(cx);
            let statuses = ws.pr_statuses().read(cx);
            let dep = PrStatus::Unknown;
            plex::pr_actions::offered(&ws.tasks()[1].agents[0], statuses, Some((&dep, true)))
        }),
        None
    );
}

#[gpui::test]
fn retarget_from_the_chain_panels_menu(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b, _) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 1, "MERGED", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    let (ws, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh);
    open_chain(&ws, "b", cx);
    wait_for(cx, "chain-agent-pr-b-dev");
    click(cx, "chain-agent-menu-b-dev");
    wait_for(cx, "chain-agent-menu-b-dev-retarget");
    click(cx, "chain-agent-menu-b-dev-retarget");
    wait_until(cx, "the retarget", |_| {
        log(&gh_dir).contains("pr edit 2 --repo=me/plex --base=main")
    });
    let actions = cx.read(|cx| ws.read(cx).pr_actions().clone());
    let (running, done) = (actions.clone(), b.clone());
    wait_until(cx, "it's done", move |cx| {
        cx.read(|cx| running.read(cx).running(&done).is_none())
    });
    assert!(cx.read(|cx| actions.read(cx).failure(&b).is_none()));
    // In place: no PR panel opened.
    assert!(cx.read(|cx| {
        (ws.read(cx).panels().iter()).all(|panel| panel.kind != PanelType::PullRequest)
    }));
}

#[gpui::test]
fn setup_errors_show_where_the_action_was_clicked(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, a, b, _) = chain_repo(&tmp);
    let (ws, cx) = open_workspace(cx, chain_tasks(&repo, &a, &b), &gh);
    let actions = cx.read(|cx| ws.read(cx).pr_actions().clone());

    // gh isn't logged in: the Task panel's row says so, with how to log in; nothing is made.
    std::fs::write(gh_dir.0.join("no-auth"), "").unwrap();
    open_task(&ws, "a", cx);
    wait_for(cx, "task-agent-create-pr-0");
    click(cx, "task-agent-create-pr-0");
    wait_for(cx, "task-agent-pr-failure-0");
    let failure = cx.read(|cx| actions.read(cx).failure(&a).cloned()).unwrap();
    assert!(failure.text.starts_with("Log in to GitHub"), "{failure:?}");
    assert_eq!(failure.fix.map(|fix| fix.label), Some("Log in"));
    assert!(cx.debug_bounds("task-agent-pr-fix-0").is_some());
    assert!(!log(&gh_dir).contains("pr create"));
    click(cx, "task-agent-pr-dismiss-0");
    assert!(cx.read(|cx| actions.read(cx).failure(&a).is_none()));

    // gh's stack extension is missing: the Chain panel's agent says so, with its install step,
    // which runs in a terminal in the agent's worktree.
    std::fs::remove_file(gh_dir.0.join("no-auth")).unwrap();
    std::fs::write(gh_dir.0.join("no-stack"), "").unwrap();
    set_pr(&gh_dir, "a-dev", 1, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 2, "OPEN", "a-dev");
    open_chain(&ws, "b", cx);
    wait_for(cx, "chain-agent-pr-b-dev");
    click(cx, "chain-agent-menu-b-dev");
    wait_for(cx, "chain-agent-menu-b-dev-link-stack");
    click(cx, "chain-agent-menu-b-dev-link-stack");
    wait_for(cx, "chain-agent-pr-failure-b-dev");
    let failure = cx.read(|cx| actions.read(cx).failure(&b).cloned()).unwrap();
    assert!(
        failure.text.starts_with("Install gh's stack extension"),
        "{failure:?}"
    );
    let fix = failure.fix.unwrap();
    assert!(
        fix.command.ends_with("extension install github/gh-stack"),
        "{fix:?}"
    );
    assert!(!log(&gh_dir).contains("stack link"));
    assert!(!agent(&ws, 1, cx).chain_linked);
    click(cx, "chain-agent-pr-fix-b-dev");
    assert!(cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .any(|panel| panel.kind == PanelType::Terminal && panel.dir == b)
    }));
}
