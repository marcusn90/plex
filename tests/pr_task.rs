//! Tasks continuing pull requests (docs/TASKS.md, "Continue from PR"): checking out a PR's
//! existing branch in a worktree, and picking PRs for New task's form with gh faked.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, script, wait_until};
use gpui::{Entity, TestAppContext, VisualTestContext};
use plex::github::{PrHit, Setup};
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::pr_search_view::{PrSearch, PrSearchState, fake_gh};
use plex::task_view::TaskView;
use plex::{Workspace, Workspaces};

// A repo `origin` with a commit on its default branch and one on each of branches `feat/login`
// and `feat/logout`, and `clone` of it (where those are only remote branches).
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
    git(&origin, &["checkout", "-q", "-b", "feat/logout"]);
    std::fs::write(origin.join("logout.txt"), "logout\n").unwrap();
    git(&origin, &["add", "logout.txt"]);
    git(&origin, &["commit", "-q", "-m", "Add logout"]);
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
    // Written aside, then moved: printf can write it in pieces.
    let body = format!(
        "printf '%s\\n' \"$PWD\" \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30",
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
        title: format!("Change {number}"),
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

// The picker of form `form`, gh checked fine, listing `hits`.
fn list_prs(
    form: &Entity<TaskView>,
    a: &Path,
    hits: Vec<PrHit>,
    cx: &mut VisualTestContext,
) -> Entity<PrSearch> {
    let search = cx
        .read(|cx| form.read(cx).pr_search().cloned())
        .expect("no PR picker");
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
    search
}

// Opens the Tasks panel's "Continue from PR", listing `hits`; the form and its picker.
fn search_prs(
    ws: &Entity<Workspace>,
    a: &Path,
    hits: Vec<PrHit>,
    cx: &mut VisualTestContext,
) -> (Entity<TaskView>, Entity<PrSearch>) {
    ws.update_in(cx, |ws, window, cx| ws.open_tasks(window, cx));
    cx.run_until_parked();
    click(cx, "tasks-continue-from-pr");
    let form = last_form(ws, cx);
    let search = list_prs(&form, a, hits, cx);
    (form, search)
}

fn tasks(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<plex::task::Task> {
    cx.read(|cx| ws.read(cx).tasks().to_vec())
}

#[gpui::test]
fn picked_prs_become_a_task_whose_lead_plans_their_work(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, started, cx) = workspace(&tmp, cx);

    // A fork's PR can't be picked; the others can, several, then Continue.
    let hits = vec![
        hit(&a, 9, "theirs", true),
        hit(&a, 7, "feat/login", false),
        hit(&a, 8, "feat/logout", false),
    ];
    let (form, search) = search_prs(&ws, &a, hits, cx);
    // Disabled, and picking it says why.
    click(cx, "prs-row-0");
    assert!(cx.read(|cx| search.read(cx).picked().is_empty()));
    search.update(cx, |search, cx| search.pick(0, cx));
    assert!(cx.read(|cx| search.read(cx).picked().is_empty()));
    let error = cx.read(|cx| search.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("forks aren't supported"));
    click(cx, "prs-row-1");
    // Enter picks the selected row (the first that can be), again unpicks it.
    click(cx, "prs-input");
    cx.simulate_keystrokes("enter");
    assert!(cx.read(|cx| search.read(cx).picked().is_empty()));
    click(cx, "prs-row-1");
    click(cx, "prs-row-2");
    let picked: Vec<u64> =
        cx.read(|cx| search.read(cx).picked().iter().map(|h| h.number).collect());
    assert_eq!(picked, [7, 8]);
    // The form's fields wait for the picker.
    assert!(cx.read(|cx| form.read(cx).prs().is_empty()));
    click(cx, "prs-continue");
    assert!(cx.read(|cx| form.read(cx).pr_search().is_none()));
    let rows = cx.read(|cx| form.read(cx).prs().to_vec());
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].pr.number, rows[0].title.as_str()), (7, "Change 7"));
    assert!(rows.iter().all(|row| row.taken_by.is_none()));
    assert!(cx.debug_bounds("task-form-pr-1").is_some());
    // The summary says what's left; empty, the lead gets a default.
    assert_eq!(cx.read(|cx| form.read(cx).summary(cx).to_string()), "");
    click(cx, "task-create");
    let made = tasks(&ws, cx)[0].clone();
    assert_eq!(made.id, "pr-7");
    assert_eq!(made.title, "Change 7 +1");
    assert_eq!(made.summary, plex::task::PR_DEFAULT_SUMMARY);
    assert_eq!(
        made.links,
        [
            "https://github.com/me/a/pull/7",
            "https://github.com/me/a/pull/8"
        ]
    );
    let prs: Vec<(u64, &str)> = (made.prs.iter())
        .map(|pr| (pr.number, pr.branch.as_str()))
        .collect();
    assert_eq!(prs, [(7, "feat/login"), (8, "feat/logout")]);
    assert!(made.prs.iter().all(|pr| pr.local == a));
    assert!(made.agents.is_empty());
    assert!(cx.debug_bounds("task-pr-0").is_some() && cx.debug_bounds("task-pr-1").is_some());

    // Start checks every PR's branch out in a worktree, each an agent's where no Claude
    // starts (numbered: same repo); then the lead starts, told about them.
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("pr-7")).unwrap();
    assert_eq!(lines[0], dir.to_str().unwrap());
    let agents = tasks(&ws, cx)[0].agents.clone();
    let login = a.join(".claude/worktrees/feat-login");
    let logout = a.join(".claude/worktrees/feat-logout");
    let got: Vec<(&str, &str, &PathBuf)> = (agents.iter())
        .map(|agent| (agent.name.as_str(), agent.branch.as_str(), &agent.worktree))
        .collect();
    assert_eq!(
        got,
        [
            ("a-7", "feat/login", &login),
            ("a-8", "feat/logout", &logout)
        ]
    );
    assert_eq!(branch_of(&login), "feat/login");
    assert_eq!(branch_of(&logout), "feat/logout");
    assert!(agents.iter().all(|agent| agent.session.is_none()));
    let claudes: Vec<PathBuf> = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let claudes = panels.iter().filter(|p| p.kind == PanelType::Claude);
        claudes.map(|p| p.dir.clone()).collect()
    });
    assert_eq!(claudes, std::slice::from_ref(&dir));
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("## Pull requests"), "{claude_md}");
    assert!(
        claude_md.contains(plex::task::PR_DEFAULT_SUMMARY),
        "{claude_md}"
    );
    assert!(
        claude_md.contains(&format!("Dev agent a-8, worktree {}", logout.display())),
        "{claude_md}"
    );
    let brief = std::fs::read_to_string(dir.join("agents/a-7.md")).unwrap();
    assert!(brief.contains("pull request #7"), "{brief}");
    // Their status lists them as waiting: a plan can still name them.
    let status = std::fs::read_to_string(dir.join("status.json")).unwrap();
    assert!(status.contains(r#""waiting":true"#), "{status}");
}

#[gpui::test]
fn a_picked_pr_another_task_works_on_is_warned_about_and_shares_its_worktree(
    cx: &mut TestAppContext,
) {
    let tmp = TempDir::new();
    let (ws, a, started, cx) = workspace(&tmp, cx);
    let (_, _) = search_prs(&ws, &a, vec![hit(&a, 7, "feat/login", false)], cx);
    click(cx, "prs-row-0");
    click(cx, "prs-continue");
    assert!(cx.debug_bounds("task-form-pr-warning-0").is_none());
    click(cx, "task-create");

    // Picked again: no redirect, a warning on its row; the user can go on.
    let hits = vec![
        hit(&a, 7, "feat/login", false),
        hit(&a, 8, "feat/logout", false),
    ];
    let (form, _) = search_prs(&ws, &a, hits, cx);
    click(cx, "prs-row-0");
    click(cx, "prs-row-1");
    click(cx, "prs-continue");
    let taken: Vec<Option<String>> = cx.read(|cx| {
        form.read(cx)
            .prs()
            .iter()
            .map(|pr| pr.taken_by.clone())
            .collect()
    });
    assert_eq!(taken, [Some("pr-7".to_string()), None]);
    assert!(cx.debug_bounds("task-form-pr-warning-0").is_some());
    // Taking one out.
    click(cx, "task-form-pr-remove-1");
    assert_eq!(cx.read(|cx| form.read(cx).prs().len()), 1);
    // The id `pr-7` is taken: `<repo>-pr-<number>`.
    form.update(cx, |form, cx| form.set_summary("Fix the checks", cx));
    click(cx, "task-create");
    let made = tasks(&ws, cx);
    assert_eq!(made.len(), 2);
    assert_eq!(made[1].id, "a-pr-7");
    assert_eq!(made[1].summary, "Fix the checks");

    // Both started: their agents share the branch's worktree.
    ws.update_in(cx, |ws, window, cx| ws.open_lead("pr-7", window, cx));
    claude_started(&started, cx);
    ws.update_in(cx, |ws, window, cx| ws.open_lead("a-pr-7", window, cx));
    claude_started(&started, cx);
    let worktree = a.join(".claude/worktrees/feat-login");
    let worktrees: Vec<PathBuf> = (tasks(&ws, cx).iter())
        .map(|task| task.agents[0].worktree.clone())
        .collect();
    assert_eq!(worktrees, [worktree.clone(), worktree]);
}

#[gpui::test]
fn sidebar_and_palette_open_the_pr_picker(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, cx) = workspace(&tmp, cx);
    click(cx, "sidebar-continue-from-pr-1");
    let form = last_form(&ws, cx);
    assert!(cx.read(|cx| form.read(cx).pr_search().is_some()));
    let forms = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panels = ws.read(cx).panels();
            panels.iter().filter(|p| p.kind == PanelType::Task).count()
        })
    };
    assert_eq!(forms(cx), 1);
    cx.dispatch_action(plex::workspace::ContinueFromPr);
    cx.run_until_parked();
    assert_eq!(forms(cx), 2);
    let form = last_form(&ws, cx);
    assert!(cx.read(|cx| form.read(cx).pr_search().is_some()));
}

// A PR of `a` from `branch` onto `base`, titled `title`.
fn stacked_hit(a: &Path, number: u64, branch: &str, base: &str, title: &str) -> PrHit {
    PrHit {
        base_ref_name: base.into(),
        title: title.into(),
        ..hit(a, number, branch, false)
    }
}

#[gpui::test]
fn a_stack_is_picked_whole_in_order_and_its_agents_get_its_rules(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, started, cx) = workspace(&tmp, cx);
    // A third branch on origin, on top of feat/logout: main ← login ← logout ← docs.
    let origin = tmp.0.join("origin");
    git(&origin, &["checkout", "-q", "feat/logout"]);
    git(&origin, &["checkout", "-q", "-b", "feat/docs"]);
    std::fs::write(origin.join("docs.txt"), "docs\n").unwrap();
    git(&origin, &["add", "docs.txt"]);
    git(&origin, &["commit", "-q", "-m", "Add docs"]);
    git(&origin, &["checkout", "-q", "-"]);
    git(&a, &["fetch", "-q"]);

    // The search finds the middle PR and another; the repo's open PRs have the whole stack.
    let logic = stacked_hit(&a, 12, "feat/login", "main", "Logic");
    let tests = stacked_hit(&a, 13, "feat/logout", "feat/login", "Tests");
    let docs = stacked_hit(&a, 14, "feat/docs", "feat/logout", "Docs");
    let other = stacked_hit(&a, 30, "other", "main", "Other");
    let (form, search) = search_prs(&ws, &a, vec![tests.clone(), other.clone()], cx);
    search.update(cx, |search, cx| {
        search.open_done(vec![docs, other, logic, tests], cx)
    });
    cx.run_until_parked();
    let stack = |row: usize, cx: &mut VisualTestContext| -> Vec<u64> {
        cx.read(|cx| {
            let stack = search.read(cx).stack(row).map(<[PrHit]>::to_vec);
            stack
                .unwrap_or_default()
                .iter()
                .map(|pr| pr.number)
                .collect()
        })
    };
    assert_eq!(stack(0, cx), [12, 13, 14]);
    assert!(stack(1, cx).is_empty());
    assert!(cx.debug_bounds("prs-stack-0").is_some());
    let picked = |cx: &mut VisualTestContext| -> Vec<u64> {
        cx.read(|cx| search.read(cx).picked().iter().map(|h| h.number).collect())
    };

    // Picking it offers the whole stack, bottom first; or only that PR.
    click(cx, "prs-row-0");
    assert!(cx.read(|cx| search.read(cx).offer().is_some()));
    assert!(picked(cx).is_empty());
    assert!(cx.debug_bounds("prs-offer-order").is_some());
    click(cx, "prs-pick-alone");
    assert_eq!(picked(cx), [13]);
    click(cx, "prs-row-0");
    assert!(picked(cx).is_empty());
    // Escape closes the offer, not the picker.
    click(cx, "prs-row-0");
    click(cx, "prs-input");
    cx.simulate_keystrokes("escape");
    assert!(cx.read(|cx| search.read(cx).offer().is_none()));
    assert!(cx.read(|cx| form.read(cx).pr_search().is_some()));
    // Enter takes the default: the whole stack.
    click(cx, "prs-row-0");
    click(cx, "prs-input");
    cx.simulate_keystrokes("enter");
    assert_eq!(picked(cx), [12, 13, 14]);
    click(cx, "prs-continue");

    // The form has them bottom first, linked, and shows the stack's order.
    let rows: Vec<(u64, Option<String>)> = cx.read(|cx| {
        (form.read(cx).prs().iter())
            .map(|row| (row.pr.number, row.pr.below.clone()))
            .collect()
    });
    assert_eq!(
        rows,
        [
            (12, None),
            (13, Some("feat/login".to_string())),
            (14, Some("feat/logout".to_string()))
        ]
    );
    assert!(cx.debug_bounds("task-form-stack-0").is_some());
    click(cx, "task-create");
    let made = tasks(&ws, cx)[0].clone();
    assert_eq!(made.id, "pr-12");
    let stacks = plex::task::pr_stacks(&made.prs);
    let order: Vec<Vec<u64>> = (stacks.iter())
        .map(|stack| stack.iter().map(|pr| pr.number).collect())
        .collect();
    assert_eq!(order, [vec![12, 13, 14]]);
    assert!(cx.debug_bounds("task-stack-0").is_some());

    // Started: each agent's brief says where it is in the stack and its rules; the lead's too.
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    // The stack is one to update ("Update the PRs above"), each PR's branch its agent's.
    let plans = cx.read(|cx| ws.read(cx).stack_updates().read(cx).plans().to_vec());
    let plan = (plans.iter())
        .find(|plan| plan.task.as_deref() == Some("pr-12"))
        .expect("no plan for the stack");
    let branches: Vec<(&str, Option<u64>, bool)> = (plan.branches.iter())
        .map(|branch| (branch.branch.as_str(), branch.pr, branch.agent))
        .collect();
    assert_eq!(
        branches,
        [
            ("feat/login", Some(12), true),
            ("feat/logout", Some(13), true),
            ("feat/docs", Some(14), true)
        ]
    );
    let dir = cx.read(|cx| ws.read(cx).task_dir("pr-12")).unwrap();
    let brief = std::fs::read_to_string(dir.join("agents/a-13.md")).unwrap();
    for part in [
        "It's #13, 2 of 3 in a stack of PRs",
        "It's based on #12's branch `feat/login`",
        "A change goes to the LOWEST PR it belongs in",
        "That's done in the top PR's worktree (#14, agent a-14)",
    ] {
        assert!(brief.contains(part), "{part}\n\n{brief}");
    }
    let top = std::fs::read_to_string(dir.join("agents/a-14.md")).unwrap();
    assert!(top.contains("This is the top PR"), "{top}");
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    let docs_worktree = a.join(".claude/worktrees/feat-docs");
    assert!(
        claude_md.contains("### Stack in a")
            && claude_md.contains(&format!(
                "test only from the top PR's worktree (#14, agent a-14, worktree {})",
                docs_worktree.display()
            )),
        "{claude_md}"
    );
}
