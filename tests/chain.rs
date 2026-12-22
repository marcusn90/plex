//! Chain panel (docs/TASKS.md, "Stacked PRs across tasks"): a chain of dependent tasks as one
//! waterfall, against real git repos in temp dirs, a stand-in `gh` and a stand-in Claude.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::Workspace;
use plex::chain_view::ChainView;
use plex::diff_view::DiffView;
use plex::panel::PanelType;
use plex::pr_view::PrView;
use plex::state::{PanelKind, WorkspaceState};
use plex::status::Messages;
use plex::task::{AgentBase, Stage, Task, TaskAgent};
use plex::task_diff_view::TaskDiffView;

// A stand-in `gh` in its own folder: lists `pr-<head>.json` there as branch <head>'s PR.
fn fake_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let body = r#"d=$(dirname "$0")
head=""
for a in "$@"; do case "$a" in --head=*) head="${a#--head=}";; esac; done
case "$1 $2" in
  "pr list") if [ -f "$d/pr-$head.json" ]; then cat "$d/pr-$head.json"; else echo '[]'; fi ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#;
    let gh = common::script(&dir.0, "gh", body);
    (dir, gh)
}

/// Makes branch `head`'s PR #`number` in `state`, merging into `base`, as the stand-in lists it.
fn set_pr(gh_dir: &TempDir, head: &str, number: u64, state: &str, base: &str) {
    let json = format!(
        r#"[{{"number":{number},"url":"https://github.com/me/plex/pull/{number}","title":"PR {number}","body":"","state":"{state}","isDraft":false,"baseRefName":"{base}"}}]"#
    );
    std::fs::write(gh_dir.0.join(format!("pr-{head}.json")), json).unwrap();
}

/// A repo with a GitHub origin (never reached) and a worktree per task of the chain a ← b ← c,
/// each started from the one below with a commit of its own. Returns the repo and the
/// worktrees, a's first.
fn chain_repo(tmp: &TempDir) -> (PathBuf, Vec<PathBuf>) {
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
        worktrees.push(dir.canonicalize().unwrap());
        from = branch;
    }
    (repo, worktrees)
}

/// Tasks a ← b ← c, each with agent "dev" in its worktree, b's and c's started from the one
/// below's branch; and x, on its own.
fn chain_tasks(repo: &Path, worktrees: &[PathBuf]) -> Vec<Task> {
    let ids = ["a", "b", "c"];
    let mut tasks: Vec<Task> = (ids.iter().enumerate())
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
        .collect();
    tasks.push(Task {
        id: "x".into(),
        title: "Task X".into(),
        ..Task::default()
    });
    tasks
}

/// A workspace with `tasks` and repo `repo`, its folders and the stand-in Claude in `tmp`.
/// Returns it with the file the stand-in writes its args to when it starts.
fn open_workspace<'a>(
    cx: &'a mut TestAppContext,
    tmp: &TempDir,
    tasks: Vec<Task>,
    gh: &Path,
    repo: Option<&Path>,
) -> (Entity<Workspace>, PathBuf, &'a mut VisualTestContext) {
    let state = WorkspaceState {
        name: "w".into(),
        tasks,
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let started = tmp.0.join("started");
    let claude = common::script(
        &tmp.0,
        "claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30",
            started.display()
        ),
    );
    let (gh, tmp) = (gh.to_path_buf(), tmp.0.clone());
    let repos: Vec<PathBuf> = repo.iter().map(|repo| repo.to_path_buf()).collect();
    let (workspace, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut workspace = Workspace::from_state(&state, messages, cx);
        workspace.set_gh_program(gh, cx);
        workspace.set_workspaces_dir(tmp.join("workspaces"));
        workspace.set_agents_dir(tmp.join("agents"));
        workspace.set_claude_program(claude.to_string_lossy().into_owned());
        workspace.add_repos(repos, cx);
        workspace
    });
    cx.run_until_parked();
    (workspace, started, cx)
}

/// The workspace's Chain panels with their views.
fn chain_panels(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<(usize, Entity<ChainView>)> {
    cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::Chain)
            .map(|panel| {
                (
                    panel.id,
                    panel.view.clone().downcast::<ChainView>().unwrap(),
                )
            })
            .collect()
    })
}

fn open_chain(ws: &Entity<Workspace>, id: &str, cx: &mut VisualTestContext) -> Option<usize> {
    let opened = ws.update_in(cx, |ws, window, cx| ws.open_chain(id, window, cx));
    cx.run_until_parked();
    opened
}

fn shown(view: &Entity<ChainView>, cx: &VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        view.read(cx)
            .tasks()
            .iter()
            .map(|id| id.to_string())
            .collect()
    })
}

/// The dir of the first panel of `kind`.
fn panel_dir(ws: &Entity<Workspace>, kind: PanelType, cx: &VisualTestContext) -> Option<PathBuf> {
    cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let panel = panels.iter().find(|panel| panel.kind == kind)?;
        Some(panel.dir.clone())
    })
}

#[gpui::test]
fn the_same_chain_opens_from_any_task_of_it(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, worktrees) = chain_repo(&tmp);
    let (ws, _, cx) = open_workspace(cx, &tmp, chain_tasks(&repo, &worktrees), &gh, None);

    // From the top task: the whole chain, dependencies first, without the unrelated task.
    let panel = open_chain(&ws, "c", cx).unwrap();
    let panels = chain_panels(&ws, cx);
    assert_eq!(panels.len(), 1);
    let view = panels[0].1.clone();
    assert_eq!(shown(&view, cx), ["a", "b", "c"]);
    for id in ["a", "b", "c"] {
        assert!(
            cx.debug_bounds(format!("chain-block-{id}").leak())
                .is_some()
        );
    }
    // Drawn top first: c above b above a, each linked to what it's stacked on.
    let top = |id: &str, cx: &mut VisualTestContext| {
        cx.debug_bounds(format!("chain-block-{id}").leak())
            .unwrap()
            .top()
    };
    assert!(top("c", cx) < top("b", cx) && top("b", cx) < top("a", cx));
    assert!(cx.debug_bounds("chain-on-c-dev").is_some());
    assert!(cx.debug_bounds("chain-on-b-dev").is_some());
    // Its state as the Task panel shows it.
    let state = cx.read(|cx| ws.read(cx).task_state("b")).unwrap();
    assert_eq!(cx.read(|cx| view.read(cx).blocks()[1].state), state);

    // From the bottom and the middle task: the same panel, focused, no second one.
    for id in ["a", "b"] {
        assert_eq!(open_chain(&ws, id, cx), Some(panel));
        assert_eq!(chain_panels(&ws, cx).len(), 1);
        assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(panel));
    }
    // A task outside the chain gets its own (its chain is just itself).
    let x = open_chain(&ws, "x", cx).unwrap();
    assert_ne!(x, panel);
    assert_eq!(chain_panels(&ws, cx).len(), 2);

    // Not on the Task panel of a task in no chain.
    ws.update_in(cx, |ws, window, cx| ws.open_task("x", window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-view-chain").is_none());
    // From the Task panel's "View chain" in its title row: the same chain panel again.
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    cx.run_until_parked();
    click(cx, "task-view-chain");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(panel));
    assert_eq!(chain_panels(&ws, cx).len(), 2);
    // A block's heading opens its task.
    click(cx, "chain-task-a");
    let active = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panel(ws.active_panel()?).map(|panel| panel.kind)
    });
    assert_eq!(active, Some(PanelType::Task));

    // The Tasks panel's link icon, on a task only others depend on too: the same panel.
    ws.update_in(cx, |ws, window, cx| ws.open_tasks(window, cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("tasks-deps-x").is_none());
    click(cx, "tasks-deps-a");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(panel));
    assert_eq!(chain_panels(&ws, cx).len(), 2);

    // Saved with the session, by the task it was opened for.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    let saved: Vec<_> = (state.panels.iter())
        .filter_map(|panel| match &panel.kind {
            PanelKind::Chain { task } => Some(task.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(saved, ["c", "x"]);
    let json = serde_json::to_string(&state).unwrap();
    assert!(json.contains(r#""kind":"chain","task":"c""#), "{json}");

    // Its task deleted, it shows the chain of another task it showed.
    ws.update_in(cx, |ws, window, cx| ws.delete_task("c", window, cx));
    cx.run_until_parked();
    assert_eq!(shown(&view, cx), ["a", "b"]);
    assert_eq!(cx.read(|cx| view.read(cx).task().to_string()), "a");
    // All of them gone: empty.
    for id in ["a", "b"] {
        ws.update_in(cx, |ws, window, cx| ws.delete_task(id, window, cx));
    }
    cx.run_until_parked();
    assert!(shown(&view, cx).is_empty());
    assert!(cx.debug_bounds("chain-empty").is_some());
}

#[gpui::test]
fn blocks_show_agents_and_their_menu_opens_their_panels(cx: &mut TestAppContext) {
    let (gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, worktrees) = chain_repo(&tmp);
    set_pr(&gh_dir, "a-dev", 6, "OPEN", "main");
    set_pr(&gh_dir, "b-dev", 7, "OPEN", "a-dev");
    // Task a's agent commits more after b started from its branch.
    std::fs::write(worktrees[0].join("a.txt"), "a's, more\n").unwrap();
    git(&worktrees[0], &["commit", "-q", "-am", "More of task a"]);
    let tasks = chain_tasks(&repo, &worktrees);
    let (ws, started, cx) = open_workspace(cx, &tmp, tasks, &gh, Some(&repo));
    open_chain(&ws, "b", cx).unwrap();
    let view = chain_panels(&ws, cx)[0].1.clone();

    // Each agent's line: its changes counted, its PR's badge; what it's stacked on between the
    // blocks, with its PR and that its branch moved.
    wait_until(cx, "counts and PRs", |cx| {
        cx.debug_bounds("chain-agent-diff-b-dev").is_some()
            && cx.debug_bounds("chain-on-pr-b-dev").is_some()
    });
    wait_until(cx, "PR badge", |cx| {
        cx.debug_bounds("chain-agent-pr-web-b-dev").is_some()
    });
    wait_until(cx, "moved", |cx| {
        cx.read(|cx| view.read(cx).moved(&worktrees[1]))
    });
    assert!(cx.debug_bounds("chain-on-warning-b-dev").is_some());
    assert!(cx.debug_bounds("chain-on-warning-c-dev").is_none());
    // The Task panel's agent row says so too.
    ws.update_in(cx, |ws, window, cx| ws.open_task("b", window, cx));
    wait_until(cx, "agent row's warning", |cx| {
        cx.debug_bounds("task-agent-base-0").is_some()
    });
    open_chain(&ws, "b", cx);

    // Its "⋮" menu: its Claude comes back in its worktree; while it works, its line shows it.
    click(cx, "chain-agent-menu-b-dev");
    assert!(cx.debug_bounds("chain-agent-menu-b-dev-merge").is_some());
    click(cx, "chain-agent-menu-b-dev-claude");
    wait_until(cx, "the agent's Claude", |_| started.exists());
    assert_eq!(
        panel_dir(&ws, PanelType::Claude, cx),
        Some(worktrees[1].clone())
    );
    let args = std::fs::read_to_string(&started).unwrap();
    let session = (args.lines())
        .find_map(|line| uuid::Uuid::parse_str(line).ok())
        .expect("a session id");
    let input = format!(
        r#"{{"session_id":"{session}","hook_event_name":"PreToolUse","tool_name":"Edit","cwd":"{}","tool_input":{{"file_path":"{}"}}}}"#,
        worktrees[1].display(),
        worktrees[1].join("src/x.rs").display()
    );
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    plex::agent_hook::handle(&input, &events).unwrap();
    open_chain(&ws, "b", cx);
    wait_until(cx, "the agent's line", |cx| {
        cx.debug_bounds("chain-agent-activity-b-dev").is_some()
    });

    // The menu opens the agent's other panels in its worktree.
    open_chain(&ws, "b", cx);
    click(cx, "chain-agent-menu-b-dev");
    click(cx, "chain-agent-menu-b-dev-diff");
    assert!(cx.read(|cx| view.read(cx).menu_open().is_none()));
    assert_eq!(
        panel_dir(&ws, PanelType::Diff, cx),
        Some(worktrees[1].clone())
    );
    let diffs = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.view.clone().downcast::<DiffView>().is_ok())
            .count()
    });
    assert_eq!(diffs, 1);
    open_chain(&ws, "b", cx);
    click(cx, "chain-agent-menu-c-dev");
    click(cx, "chain-agent-menu-c-dev-pull-request");
    let pr = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .find_map(|panel| panel.view.clone().downcast::<PrView>().ok())
            .map(|view| view.read(cx).dir().to_path_buf())
    });
    assert_eq!(pr, Some(worktrees[2].clone()));
    open_chain(&ws, "b", cx);

    // "Ask agent to merge" sends it follow-up work, as the PR panel's button does.
    click(cx, "chain-agent-menu-b-dev");
    click(cx, "chain-agent-menu-b-dev-merge");
    let dir = cx.read(|cx| ws.read(cx).task_dir("b").unwrap());
    let follow_up = dir.join("agents/dev/follow-up-1.md");
    wait_until(cx, "the follow-up", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("`git merge a-dev`"), "{text}");
}

#[gpui::test]
fn the_chain_follows_dependencies_added_and_removed(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let todo = |id: &str, deps: &[&str]| Task {
        id: id.into(),
        title: format!("Task {id}"),
        summary: format!("Do {id}"),
        stage: Stage::Todo,
        depends_on: deps.iter().map(|dep| dep.to_string()).collect(),
        ..Task::default()
    };
    let tasks = vec![todo("a", &[]), todo("b", &["a"]), todo("c", &["b"])];
    let (ws, _, cx) = open_workspace(cx, &tmp, tasks, &gh, None);
    open_chain(&ws, "a", cx);
    let view = chain_panels(&ws, cx)[0].1.clone();
    assert_eq!(shown(&view, cx), ["a", "b", "c"]);
    // No agents: the link between blocks names what each builds on.
    assert!(cx.debug_bounds("chain-builds-on-c").is_some());

    // c no longer depends on b (its edit form): out of a's chain.
    ws.update_in(cx, |ws, window, cx| ws.open_task("c", window, cx));
    cx.run_until_parked();
    click(cx, "task-menu");
    click(cx, "task-edit");
    click(cx, "task-dep-remove-b");
    click(cx, "task-create");
    assert!(cx.read(|cx| ws.read(cx).tasks()[2].depends_on.is_empty()));
    assert_eq!(shown(&view, cx), ["a", "b"]);
    // ... and back in once it does again.
    click(cx, "task-menu");
    click(cx, "task-edit");
    click(cx, "task-dep-add");
    click(cx, "task-dep-option-b");
    click(cx, "task-create");
    assert_eq!(shown(&view, cx), ["a", "b", "c"]);
}

#[gpui::test]
fn a_dependent_agent_changes_are_since_its_dependency_branch(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = fake_gh();
    let tmp = TempDir::new();
    let (repo, worktrees) = chain_repo(&tmp);
    let (ws, _, cx) = open_workspace(cx, &tmp, chain_tasks(&repo, &worktrees), &gh, None);
    open_chain(&ws, "b", cx).unwrap();

    // The Chain panel counts each agent's own commit: b's since a's branch, a's since main.
    let counted = |worktree: &Path, cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let counts = ws.read(cx).diff_counts().read(cx);
            let files = counts.get(worktree)?.files;
            Some((files, counts.vs_task(worktree).map(str::to_string)))
        })
    };
    wait_until(cx, "changes not counted", |cx| {
        counted(&worktrees[1], cx).is_some() && counted(&worktrees[0], cx).is_some()
    });
    assert_eq!(counted(&worktrees[1], cx), Some((1, Some("a".to_string()))));
    assert_eq!(counted(&worktrees[0], cx), Some((1, None)));

    // b's task diff shows only b's change, its heading saying what it's compared with.
    ws.update_in(cx, |ws, window, cx| ws.open_task_diff("b", window, cx))
        .unwrap();
    let diff = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        let view = panel.view.clone().downcast::<TaskDiffView>().unwrap();
        view.read(cx).sections()[0].diff.clone()
    });
    wait_until(cx, "b's diff not loaded", |cx| {
        cx.read(|cx| diff.read(cx).vs_task().is_some())
    });
    let texts: Vec<String> = cx.read(|cx| {
        (diff.read(cx).lines().iter())
            .map(|line| line.text.clone())
            .collect()
    });
    assert!(texts.contains(&"+b's".to_string()), "{texts:?}");
    assert!(!texts.contains(&"+a's".to_string()), "{texts:?}");
    assert_eq!(
        cx.read(|cx| diff.read(cx).vs_task().map(str::to_string)),
        Some("a".into())
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-diff-section-vs-0").is_some());
}
