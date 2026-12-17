//! Tasks from pull requests (docs/TASKS.md, "Task from a PR"): checking out a PR's existing
//! branch in a worktree, and picking a PR in New task's form with gh faked.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, script, wait_until};
use gpui::{Entity, TestAppContext, VisualTestContext};
use plex::github::{PrHit, Setup};
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::pr_search_view::{PrSearch, PrSearchState, fake_gh};
use plex::task_view::{FinishTask, TaskState, TaskView};
use plex::{Workspace, Workspaces};

// A repo `origin` with a commit on its default branch and one on branch `feat/login`, and
// `clone` of it (where `feat/login` is only a remote branch).
fn origin_and_clone(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let origin = tmp.0.join("origin");
    std::fs::create_dir_all(&origin).unwrap();
    git(&origin, &["init", "-q"]);
    std::fs::write(origin.join("x.txt"), "x\n").unwrap();
    git(&origin, &["add", "x.txt"]);
    git(&origin, &["commit", "-q", "-m", "init"]);
    git(&origin, &["checkout", "-q", "-b", "feat/login"]);
    std::fs::write(origin.join("login.txt"), "login\n").unwrap();
    git(&origin, &["add", "login.txt"]);
    git(&origin, &["commit", "-q", "-m", "Add login"]);
    git(&origin, &["checkout", "-q", "-"]);
    git(&tmp.0, &["clone", "-q", "origin", "a"]);
    (origin, tmp.0.join("a"))
}

fn branch_of(dir: &Path) -> String {
    git(dir, &["symbolic-ref", "--short", "HEAD"])
        .trim()
        .to_string()
}

#[test]
fn checkout_worktree_checks_out_an_existing_branch() {
    let tmp = TempDir::new();
    let (_, clone) = origin_and_clone(&tmp);
    let worktrees = clone.join(".claude/worktrees");

    // Only on origin: fetched, and the new local branch tracks it.
    let path = plex::git::checkout_worktree(&clone, "feat/login").unwrap();
    assert_eq!(path, worktrees.join("feat-login"));
    assert_eq!(branch_of(&path), "feat/login");
    assert!(path.join("login.txt").exists());
    let upstream = git(&path, &["rev-parse", "--abbrev-ref", "@{upstream}"]);
    assert_eq!(upstream.trim(), "origin/feat/login");
    // Already checked out in one of ours: that one again.
    assert_eq!(
        plex::git::checkout_worktree(&clone, "feat/login").unwrap(),
        path
    );

    // A local branch is checked out as it is.
    git(&clone, &["branch", "mine"]);
    let mine = plex::git::checkout_worktree(&clone, "mine").unwrap();
    assert_eq!(mine, worktrees.join("mine"));
    assert_eq!(branch_of(&mine), "mine");

    // Checked out in the main worktree, or a worktree elsewhere: git allows one, so it says so.
    let main = branch_of(&clone);
    let err = plex::git::checkout_worktree(&clone, &main).unwrap_err();
    assert!(err.contains("checked out in the main worktree"), "{err}");
    let elsewhere = tmp.0.join("elsewhere");
    git(&clone, &["branch", "other"]);
    git(
        &clone,
        &[
            "worktree",
            "add",
            "-q",
            elsewhere.to_str().unwrap(),
            "other",
        ],
    );
    let err = plex::git::checkout_worktree(&clone, "other").unwrap_err();
    assert!(
        err.contains("is checked out in") && err.contains("elsewhere"),
        "{err}"
    );

    // Not a branch anywhere, or not a name.
    let err = plex::git::checkout_worktree(&clone, "gone").unwrap_err();
    assert!(err.contains("Couldn't fetch gone"), "{err}");
    for bad in ["-x", "a..b", "a b"] {
        assert!(plex::git::checkout_worktree(&clone, bad).is_err(), "{bad}");
    }
}

#[test]
fn search_setup_needs_gh_logged_in_and_a_github_repo() {
    let tmp = TempDir::new();
    let (_, clone) = origin_and_clone(&tmp);
    let gh = script(
        &tmp.0,
        "gh",
        &format!(
            "case \"$1 $2\" in\n  \"auth status\") [ -f '{}' ] && exit 1; exit 0 ;;\nesac\n\
            echo 'gh version 2.63.0'",
            tmp.0.join("logged-out").display()
        ),
    );
    let roots = [clone.clone()];
    assert_eq!(
        plex::github::search_setup(&tmp.0.join("no-gh"), &roots),
        Err(Setup::NotInstalled)
    );
    std::fs::write(tmp.0.join("logged-out"), "").unwrap();
    assert!(matches!(
        plex::github::search_setup(&gh, &roots),
        Err(Setup::NotLoggedIn(_))
    ));
    std::fs::remove_file(tmp.0.join("logged-out")).unwrap();
    // Its origin is a folder, not GitHub.
    assert_eq!(
        plex::github::search_setup(&gh, &roots),
        Err(Setup::NoGithubRemote)
    );
    git(&clone, &["remote", "add", "up", "git@github.com:me/a.git"]);
    assert_eq!(
        plex::github::search_setup(&gh, &roots),
        Ok(vec![(clone, "me/a".to_string())])
    );
}

// A stand-in for Claude Code: writes its folder and args to `<dir>/started`, then waits.
fn claude_stand_in(dir: &Path) -> (String, PathBuf) {
    let started = dir.join("started");
    let body = format!(
        "printf '%s\\n' \"$PWD\" \"$@\" > '{}'\nexec sleep 30",
        started.display()
    );
    let program = script(dir, "claude-stand-in", &body);
    (program.to_str().unwrap().to_string(), started)
}

// What the stand-in wrote once it started (removed for the next start).
fn claude_started(started: &Path, cx: &mut VisualTestContext) -> Vec<String> {
    wait_until(cx, "claude to start", |_| {
        std::fs::read_to_string(started).is_ok_and(|text| text.ends_with('\n'))
    });
    let text = std::fs::read_to_string(started).unwrap();
    std::fs::remove_file(started).unwrap();
    text.lines().map(String::from).collect()
}

// A workspace with repo `a` (a clone with PR branch `feat/login` on its origin), gh faked, the
// stand-in Claude, and its own folders in `tmp`.
fn workspace<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    PathBuf,
    PathBuf,
    &'a mut VisualTestContext,
) {
    let (_, a) = origin_and_clone(tmp);
    cx.update(|cx| {
        plex::init(cx);
        fake_gh(cx);
    });
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    click(cx, "new-workspace-button");
    cx.simulate_input("W");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    let (program, started) = claude_stand_in(&tmp.0);
    let projects = tmp.0.join("projects");
    std::fs::create_dir_all(&projects).unwrap();
    ws.update(cx, |ws, cx| {
        ws.set_workspaces_dir(tmp.0.join("workspaces"));
        ws.set_claude_program(program);
        ws.set_claude_projects(projects, cx);
        ws.set_agents_dir(tmp.0.join("agents"));
        // PR badges look their PRs up with it: none here.
        ws.set_gh_program(tmp.0.join("no-gh"), cx);
        ws.add_repos(vec![a.clone()], cx);
    });
    cx.run_until_parked();
    (ws, a, started, cx)
}

fn hit(a: &Path, number: u64, branch: &str, fork: bool) -> PrHit {
    PrHit {
        repo: "me/a".into(),
        local: a.to_path_buf(),
        number,
        url: format!("https://github.com/me/a/pull/{number}"),
        title: "Add login".into(),
        body: "Adds a login page.".into(),
        is_draft: false,
        base_ref_name: "main".into(),
        head_ref_name: branch.into(),
        is_cross_repository: fork,
        author: "ann".into(),
    }
}

// The last opened task panel's view.
fn last_form(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<TaskView> {
    cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let panel = panels.iter().rev().find(|p| p.kind == PanelType::Task);
        panel.unwrap().view.clone().downcast::<TaskView>().unwrap()
    })
}

// Opens New task from a PR (the Tasks panel's "From PR"), gh checked fine, and lists `hits`;
// the form and its search.
fn search_prs(
    ws: &Entity<Workspace>,
    a: &Path,
    hits: Vec<PrHit>,
    cx: &mut VisualTestContext,
) -> (Entity<TaskView>, Entity<PrSearch>) {
    ws.update_in(cx, |ws, window, cx| ws.open_tasks(window, cx));
    cx.run_until_parked();
    click(cx, "tasks-from-pr");
    let form = last_form(ws, cx);
    let search = cx
        .read(|cx| form.read(cx).pr_search().cloned())
        .expect("no PR search");
    assert_eq!(
        cx.read(|cx| search.read(cx).state().clone()),
        PrSearchState::Checking
    );
    let repos = vec![(a.to_path_buf(), "me/a".to_string())];
    search.update_in(cx, |search, window, cx| {
        search.check_done(Ok(repos), window, cx)
    });
    search.update_in(cx, |search, window, cx| {
        search.search_done("", Ok(hits), window, cx)
    });
    cx.run_until_parked();
    (form, search)
}

fn task(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> plex::task::Task {
    cx.read(|cx| ws.read(cx).tasks()[0].clone())
}

#[gpui::test]
fn picked_pr_becomes_a_task_whose_lead_takes_over_and_is_continued(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, started, cx) = workspace(&tmp, cx);

    // A fork's PR can't be picked; another fills the form in, keeping the PR.
    let hits = vec![hit(&a, 9, "theirs", true), hit(&a, 7, "feat/login", false)];
    let (form, search) = search_prs(&ws, &a, hits, cx);
    // Disabled, and enter starts on the first one that isn't.
    click(cx, "prs-row-0");
    assert!(cx.read(|cx| form.read(cx).pr_search().is_some() && form.read(cx).pr().is_none()));
    search.update(cx, |search, cx| search.pick(0, cx));
    let error = cx.read(|cx| search.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("forks aren't supported"));
    click(cx, "prs-input");
    cx.simulate_keystrokes("enter");
    assert!(cx.read(|cx| form.read(cx).pr_search().is_none()));
    assert_eq!(
        cx.read(|cx| form.read(cx).summary(cx).to_string()),
        "Adds a login page."
    );
    assert!(cx.debug_bounds("task-form-pr").is_some());
    click(cx, "task-create");
    let made = task(&ws, cx);
    assert_eq!(made.id, "pr-7");
    assert_eq!(made.title, "Add login");
    assert_eq!(made.links, ["https://github.com/me/a/pull/7"]);
    let pr = made.pr.clone().expect("no PR");
    assert_eq!(
        (pr.number, pr.branch.as_str(), pr.local.as_path()),
        (7, "feat/login", a.as_path())
    );
    assert!(made.agents.is_empty());
    assert!(cx.debug_bounds("task-pr").is_some());

    // Start checks the PR's branch out in a worktree, as an agent's where no Claude starts;
    // then the lead starts, told about it.
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("pr-7")).unwrap();
    assert_eq!(lines[0], dir.to_str().unwrap());
    let agents = task(&ws, cx).agents;
    assert_eq!(agents.len(), 1);
    let worktree = a.join(".claude/worktrees/feat-login");
    assert_eq!(
        (
            agents[0].name.as_str(),
            agents[0].branch.as_str(),
            &agents[0].worktree,
            &agents[0].repo
        ),
        ("a", "feat/login", &worktree, &a)
    );
    assert_eq!(branch_of(&worktree), "feat/login");
    assert!(agents[0].session.is_none());
    let claudes: Vec<PathBuf> = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let claudes = panels.iter().filter(|p| p.kind == PanelType::Claude);
        claudes.map(|p| p.dir.clone()).collect()
    });
    assert_eq!(claudes, std::slice::from_ref(&dir));
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("## Pull request #7"), "{claude_md}");
    assert!(claude_md.contains(&format!("in Dev agent a's worktree {}", worktree.display())));
    let brief = std::fs::read_to_string(dir.join("agents/a.md")).unwrap();
    assert!(brief.contains("pull request #7"), "{brief}");

    // Picked again while it's active: the form goes, the task shows in its tab.
    let (_, _) = search_prs(&ws, &a, vec![hit(&a, 7, "feat/login", false)], cx);
    let forms = cx.read(|cx| {
        ws.read(cx)
            .panels()
            .iter()
            .filter(|p| p.kind == PanelType::Task)
            .count()
    });
    click(cx, "prs-row-0");
    let after = cx.read(|cx| {
        ws.read(cx)
            .panels()
            .iter()
            .filter(|p| p.kind == PanelType::Task)
            .count()
    });
    assert_eq!(after, forms - 1);
    let tab = cx.read(|cx| ws.read(cx).task_tab("pr-7"));
    assert!(tab.is_some());
    assert_eq!(cx.read(|cx| Some(ws.read(cx).active_tab())), tab);
    assert_eq!(cx.read(|cx| ws.read(cx).tasks().len()), 1);

    // Finished, its worktree goes; picked again, it's reopened: worktree back, lead told.
    let view = last_form(&ws, cx);
    view.update(cx, |_, cx| {
        cx.emit(FinishTask {
            task: "pr-7".into(),
            delete_branches: false,
        })
    });
    cx.run_until_parked();
    cx.simulate_prompt_answer("Keep tab");
    wait_until(cx, "worktree removed", |_| !worktree.exists());
    assert_eq!(
        cx.read(|cx| ws.read(cx).task_state("pr-7")),
        Some(TaskState::Finished)
    );
    let (_, _) = search_prs(&ws, &a, vec![hit(&a, 7, "feat/login", false)], cx);
    click(cx, "prs-row-0");
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], dir.to_str().unwrap());
    let told = lines.iter().any(|line| {
        line.contains("reopened this task to continue PR #7")
            && line.contains(&worktree.display().to_string())
    });
    assert!(told, "{lines:?}");
    let reopened = task(&ws, cx);
    assert!(!reopened.done && !reopened.paused);
    assert_eq!(reopened.agents.len(), 1);
    assert_eq!(branch_of(&worktree), "feat/login");
    assert_ne!(
        cx.read(|cx| ws.read(cx).task_state("pr-7")),
        Some(TaskState::Finished)
    );
}

#[gpui::test]
fn picked_pr_of_a_task_that_has_its_branch_shows_that_task(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, cx) = workspace(&tmp, cx);
    // A task to do already has the PR: picking it shows that one, not a new form.
    let (_, _) = search_prs(&ws, &a, vec![hit(&a, 7, "feat/login", false)], cx);
    click(cx, "prs-row-0");
    click(cx, "task-create");
    let (_, _) = search_prs(&ws, &a, vec![hit(&a, 7, "feat/login", false)], cx);
    click(cx, "prs-row-0");
    assert_eq!(cx.read(|cx| ws.read(cx).tasks().len()), 1);
    assert!(cx.read(|cx| ws.read(cx).task_tab("pr-7")).is_some());

    // Another PR with the id taken gets `<repo>-pr-<number>`.
    let mut other = hit(&a, 7, "other", false);
    other.repo = "me/b".into();
    let (form, _) = search_prs(&ws, &a, vec![other], cx);
    click(cx, "prs-row-0");
    click(cx, "task-create");
    assert!(cx.read(|cx| form.read(cx).task().is_some_and(|t| t.id == "a-pr-7")));
}
