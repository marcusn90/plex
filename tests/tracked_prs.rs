//! Tracked PRs (docs/GITHUB.md, "Tracked PRs"): the sidebar's PRs section, PRs added from
//! GitHub with the PR picker (gh faked) or tracked once Plex makes them (a stand-in `gh`), their
//! rows, untracking, and "Update from main" on a real stack (a bare "origin" in a temp dir).

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, script, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualTestContext};
use plex::github::{PrHit, PullRequest};
use plex::paths::working_dir;
use plex::pr_search_view::{PrSearch, fake_gh};
use plex::pr_status::PrStatus;
use plex::pr_view::{PrView, Shown};
use plex::state::WorkspaceState;
use plex::status::Messages;
use plex::tracked_prs::TrackedPr;
use plex::{Workspace, Workspaces};

/// `click` for a selector built at run time.
fn click_at(cx: &mut VisualTestContext, selector: String) {
    click(cx, Box::leak(selector.into_boxed_str()));
}

fn shown(cx: &mut VisualTestContext, selector: String) -> bool {
    cx.debug_bounds(Box::leak(selector.into_boxed_str()))
        .is_some()
}

/// A bare origin and a repo cloned from it with `shared.txt` on main, and a worktree per
/// branch of the stack a-dev ← b-dev, each with a commit of its own, all pushed. Returns the
/// origin, the repo and the worktrees, a's first.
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
        git(&dir, &["commit", "-q", "-m", &format!("Change {id}")]);
        git(&dir, &["push", "-q", "origin", &branch]);
        worktrees.push(dir.canonicalize().unwrap());
        from = branch;
    }
    (origin, repo.canonicalize().unwrap(), worktrees)
}

/// Moves main on origin (from another clone).
fn move_main(tmp: &TempDir, origin: &Path) {
    git(&tmp.0, &["clone", "-q", origin.to_str().unwrap(), "other"]);
    let other = tmp.0.join("other");
    std::fs::write(other.join("main.txt"), "main moved\n").unwrap();
    git(&other, &["add", "."]);
    git(&other, &["commit", "-q", "-m", "Main moved"]);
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

/// The window's workspaces, with a new workspace of `repo` made in the sidebar (its index),
/// a stand-in `gh` knowing no PRs and its folders in `tmp`; the picker's gh is faked.
fn workspaces<'a>(
    tmp: &TempDir,
    repo: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, usize, &'a mut VisualTestContext) {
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
    let (ws, ix) = cx.read(|cx| {
        let workspaces = workspaces.read(cx);
        (workspaces.active_workspace().clone(), workspaces.active())
    });
    let gh = script(&tmp.0, "gh", "echo '[]'");
    ws.update(cx, |ws, cx| {
        ws.set_workspaces_dir(tmp.0.join("workspaces"));
        ws.set_agents_dir(tmp.0.join("agents"));
        ws.set_gh_program(gh, cx);
        ws.add_repos(vec![repo.to_path_buf()], cx);
    });
    cx.run_until_parked();
    (ws, ix, cx)
}

fn hit(a: &Path, number: u64, branch: &str, base: &str) -> PrHit {
    PrHit {
        repo: "me/a".into(),
        local: a.to_path_buf(),
        number,
        url: format!("https://github.com/me/a/pull/{number}"),
        title: format!("Change {number}"),
        body: String::new(),
        is_draft: false,
        base_ref_name: base.into(),
        head_ref_name: branch.into(),
        is_cross_repository: false,
        author: "ann".into(),
    }
}

/// The tracked rows' PR numbers.
fn tracked(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<Vec<u64>> {
    cx.read(|cx| {
        (ws.read(cx).tracked_prs().iter())
            .map(|row| row.prs.iter().map(|pr| pr.number).collect())
            .collect()
    })
}

/// The PR picker "Add from GitHub" opened, gh checked fine, listing `hits` with the repo's
/// open PRs `open`.
fn picker(
    ws: &Entity<Workspace>,
    ix: usize,
    repo: &Path,
    hits: Vec<PrHit>,
    open: Vec<PrHit>,
    cx: &mut VisualTestContext,
) -> Entity<PrSearch> {
    click_at(cx, format!("sidebar-prs-add-{ix}"));
    let search = cx
        .read(|cx| ws.read(cx).pr_picker().cloned())
        .expect("no PR picker");
    let repos = vec![(repo.to_path_buf(), "me/a".to_string())];
    search.update_in(cx, |search, window, cx| {
        search.check_done(Ok(repos), window, cx)
    });
    search.update_in(cx, |search, window, cx| {
        search.search_done("", Ok(hits), window, cx)
    });
    search.update(cx, |search, cx| search.open_done(open, cx));
    cx.run_until_parked();
    search
}

#[gpui::test]
fn prs_added_from_github_are_rows_a_stack_one_row(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, _) = stack_repo(&tmp);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    assert!(shown(cx, format!("sidebar-prs-{ix}")));
    assert!(shown(cx, format!("sidebar-prs-empty-{ix}")));

    // A single PR and a stack: picking its middle PR offers it whole.
    let a = hit(&repo, 12, "a-dev", "main");
    let b = hit(&repo, 13, "b-dev", "a-dev");
    let other = hit(&repo, 30, "other", "main");
    let open = vec![a.clone(), b.clone(), other.clone()];
    let search = picker(&ws, ix, &repo, vec![other, b], open, cx);
    click(cx, "prs-row-0");
    click(cx, "prs-row-1");
    click(cx, "prs-pick-stack");
    let picked: Vec<u64> =
        cx.read(|cx| search.read(cx).picked().iter().map(|h| h.number).collect());
    assert_eq!(picked, [30, 12, 13]);
    click(cx, "prs-continue");
    assert!(cx.read(|cx| ws.read(cx).pr_picker().is_none()));
    assert_eq!(tracked(&ws, cx), [vec![30], vec![12, 13]]);
    // Saved with the workspace.
    let saved = cx.read(|cx| ws.read(cx).snapshot(cx).tracked_prs);
    assert_eq!(saved.len(), 2);

    // Rows: repo · branch, a single PR's badge, a stack's button with its count, each with
    // Update from main.
    let row = |r: usize| format!("sidebar-pr-{ix}-{r}");
    assert!(shown(cx, format!("{}-label", row(0))));
    assert!(shown(cx, format!("{}-badge", row(0))));
    assert!(shown(cx, format!("{}-stack-count-2", row(1))));
    assert!(shown(cx, format!("{}-update", row(0))));
    assert!(shown(cx, format!("{}-update", row(1))));
    // A stack row expands to its parts, top first; each part opens its PR panel.
    assert!(!cx.read(|cx| {
        let id = ws.read(cx).tracked_prs()[1].id();
        ws.read(cx).tracked_expanded(&id)
    }));
    click_at(cx, format!("{}-label", row(1)));
    assert!(shown(cx, format!("{}-part-1-badge", row(1))));
    click_at(cx, format!("{}-part-1", row(1)));
    let pr_panel = cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .find(|panel| panel.kind == plex::panel::PanelType::PullRequest)
            .map(|panel| panel.dir.clone())
    });
    assert_eq!(pr_panel, Some(tmp.0.join("b").canonicalize().unwrap()));

    // Adding one of the stack again doesn't list it twice.
    ws.update(cx, |ws, cx| {
        ws.track_prs(
            vec![TrackedPr::from_hit(&hit(&repo, 13, "b-dev", "a-dev"))],
            cx,
        )
    });
    assert_eq!(tracked(&ws, cx), [vec![30], vec![12, 13]]);

    // × untracks the row only.
    click_at(cx, format!("{}-untrack", row(0)));
    assert_eq!(tracked(&ws, cx), [vec![12, 13]]);
    assert!(origin_branch_exists(&tmp, "a-dev"));
}

/// `pr` as looked up, in `state`.
fn looked_up(pr: &PrHit, state: &str) -> PrStatus {
    PrStatus::Pr(PullRequest {
        number: pr.number,
        url: pr.url.clone(),
        title: pr.title.clone(),
        body: String::new(),
        state: state.into(),
        is_draft: false,
        base_ref_name: pr.base_ref_name.clone(),
    })
}

#[gpui::test]
fn merged_rows_say_so_and_are_removed_only_when_asked(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, _) = stack_repo(&tmp);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    let (done, open) = (
        hit(&repo, 30, "other", "main"),
        hit(&repo, 31, "a-dev", "main"),
    );
    for pr in [&done, &open] {
        ws.update(cx, |ws, cx| ws.track_prs(vec![TrackedPr::from_hit(pr)], cx));
    }
    // Checked out in worktree "a": its row links to it.
    assert!(shown(cx, format!("sidebar-pr-{ix}-1-worktree")));
    assert!(!shown(cx, format!("sidebar-prs-remove-merged-{ix}")));
    // Their lookups (the stand-in knows none) done first, as GitHub then says.
    cx.run_until_parked();
    let statuses = cx.read(|cx| ws.read(cx).pr_statuses().clone());
    statuses.update(cx, |statuses, cx| {
        statuses.set_branch(repo.clone(), "other".into(), looked_up(&done, "MERGED"), cx);
        statuses.set_branch(repo.clone(), "a-dev".into(), looked_up(&open, "OPEN"), cx);
    });
    cx.run_until_parked();
    // Kept, saying it's merged; nothing to update.
    assert_eq!(tracked(&ws, cx), [vec![30], vec![31]]);
    assert!(shown(cx, format!("sidebar-pr-{ix}-0-merged")));
    let row = cx.read(|cx| ws.read(cx).tracked_prs()[0].clone());
    assert!(cx.read(|cx| ws.read(cx).tracked_plan(&row, cx).is_none()));
    click_at(cx, format!("sidebar-prs-remove-merged-{ix}"));
    assert_eq!(tracked(&ws, cx), [vec![31]]);
}

fn origin_branch_exists(tmp: &TempDir, branch: &str) -> bool {
    let refs = git(&tmp.0.join("origin.git"), &["branch", "--list", branch]);
    !refs.trim().is_empty()
}

#[gpui::test]
fn update_from_main_merges_main_up_a_tracked_stack(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (origin, repo, _) = stack_repo(&tmp);
    move_main(&tmp, &origin);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    let prs = vec![
        TrackedPr::from_hit(&hit(&repo, 12, "a-dev", "main")),
        TrackedPr::from_hit(&hit(&repo, 13, "b-dev", "a-dev")),
    ];
    ws.update(cx, |ws, cx| ws.track_prs(prs, cx));
    let updates = cx.read(|cx| ws.read(cx).stack_updates().clone());
    updates.update(cx, |updates, cx| updates.refresh_now(cx));
    let key = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.tracked_plan(&ws.tracked_prs()[0], cx).unwrap().key()
    });
    wait_until(cx, "behind main", |cx| {
        cx.read(|cx| updates.read(cx).plan_behind(&key).is_some())
    });

    // The row's button asks first, then merges main up the stack and pushes each branch.
    click_at(cx, format!("sidebar-pr-{ix}-0-update"));
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Merge and push");
    wait_until(cx, "the run", |cx| {
        cx.read(|cx| updates.read(cx).run(&key).is_some_and(|run| run.finished()))
    });
    assert!(origin_has_main(&origin, "a-dev"));
    assert!(origin_has_main(&origin, "b-dev"));
    // Its progress shows on the row.
    assert!(shown(cx, format!("sidebar-pr-{ix}-0-run-step-1-done")));
}

// A stand-in `gh` in its own folder: lists `pr.json` (written by `pr create`) as the branch's
// PR.
fn creating_gh() -> (TempDir, PathBuf) {
    let dir = TempDir::new();
    let pr = r#"[{"number":7,"url":"https://github.com/me/plex/pull/7","title":"My PR","body":"","state":"OPEN","isDraft":false,"baseRefName":"main"}]"#;
    let body = format!(
        r#"d=$(dirname "$0")
case "$1 $2" in
  "--version "*) echo "gh version 2.63.0" ;;
  "auth status") ;;
  "repo view") echo '{{"nameWithOwner":"me/plex","defaultBranchRef":{{"name":"main"}}}}' ;;
  "pr list") if [ -f "$d/pr.json" ]; then cat "$d/pr.json"; else echo '[]'; fi ;;
  "pr create") cat > /dev/null; echo "https://github.com/me/plex/pull/7"; echo '{pr}' > "$d/pr.json" ;;
  *) echo "unknown command" >&2; exit 1 ;;
esac"#
    );
    let gh = script(&dir.0, "gh", &body);
    (dir, gh)
}

#[gpui::test]
fn a_pr_made_in_its_panel_is_tracked(cx: &mut TestAppContext) {
    let (_gh_dir, gh) = creating_gh();
    // Fetches from github.com's name, pushes to a local bare repo; `feat` one commit ahead.
    let bare = TempDir::new();
    git(&bare.0, &["init", "-q", "--bare", "-b", "main"]);
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q", "-b", "main"]);
    std::fs::write(repo.0.join("a.txt"), "one\n").unwrap();
    git(&repo.0, &["add", "a.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);
    git(
        &repo.0,
        &["remote", "add", "origin", "git@github.com:me/plex.git"],
    );
    let push = bare.0.to_str().unwrap();
    git(&repo.0, &["remote", "set-url", "--push", "origin", push]);
    git(&repo.0, &["push", "-q", "origin", "main"]);
    git(&repo.0, &["checkout", "-q", "-b", "feat"]);
    std::fs::write(repo.0.join("b.txt"), "two\n").unwrap();
    git(&repo.0, &["add", "b.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "Add feature"]);

    cx.update(plex::init);
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = cx.new(|_| Messages::default());
        let mut ws = Workspace::from_state(&WorkspaceState::default(), messages, cx);
        ws.set_gh_program(gh.clone(), cx);
        ws.add_repos(vec![repo.0.clone()], cx);
        ws
    });
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| ws.open_pr(repo.0.clone(), window, cx));
    let view = cx.read(|cx| {
        let panel = ws.read(cx).panels()[0].view.clone();
        panel.downcast::<PrView>().unwrap()
    });
    wait_until(cx, "the form", |cx| {
        cx.read(|cx| matches!(view.read(cx).shown(), Shown::Create(_)))
    });
    assert!(tracked(&ws, cx).is_empty());
    view.update(cx, |view, cx| view.set_text("My PR", "What and why", cx));
    click(cx, "pr-create");
    wait_until(cx, "the PR tracked", |cx| tracked(&ws, cx) == [vec![7]]);
    let pr = cx.read(|cx| ws.read(cx).tracked_prs()[0].prs[0].clone());
    assert_eq!((pr.repo.as_str(), pr.branch.as_str()), ("me/plex", "feat"));
    assert_eq!(pr.local, repo.0);
}
