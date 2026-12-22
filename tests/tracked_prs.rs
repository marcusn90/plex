//! Tracked PRs (docs/GITHUB.md, "Tracked PRs"): the sidebar's PRs section, PRs added from
//! GitHub with the PR picker (gh faked) or tracked once Plex makes them (a stand-in `gh`), their
//! rows, untracking, "Update from main" on a real stack (a bare "origin" in a temp dir), and
//! asking an agent to work on a row (a stand-in Claude) or making a task of it.

mod common;

use std::path::{Path, PathBuf};

use common::{TempDir, click, git, script, wait_until};
use gpui::{AppContext, Entity, TestAppContext, VisualContext, VisualTestContext};
use plex::github::{PrHit, PullRequest};
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::pr_search_view::{PrSearch, fake_gh};
use plex::pr_status::PrStatus;
use plex::pr_view::{PrView, Shown};
use plex::state::{PanelKind, WorkspaceState};
use plex::status::Messages;
use plex::task_view::TaskView;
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

    // Stop tracking (its "⋮" menu) untracks the row only.
    click_at(cx, format!("{}-menu", row(0)));
    click_at(cx, format!("{}-menu-untrack", row(0)));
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

/// A stand-in Claude for `ws` writing its args to the returned file when it starts.
fn fake_claude(tmp: &TempDir, ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> PathBuf {
    let started = tmp.0.join("started");
    let claude = script(
        &tmp.0,
        "claude",
        &format!(
            "printf '%s\\n' \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30",
            started.display()
        ),
    );
    ws.update(cx, |ws, _| {
        ws.set_claude_program(claude.to_string_lossy().into_owned())
    });
    started
}

/// The folders of `ws`'s Claude panels.
fn claude_dirs(ws: &Entity<Workspace>, cx: &VisualTestContext) -> Vec<PathBuf> {
    cx.read(|cx| {
        (ws.read(cx).panels().iter())
            .filter(|panel| panel.kind == PanelType::Claude)
            .map(|panel| panel.dir.clone())
            .collect()
    })
}

/// Types `text` in tracked row `r`'s "Ask agent…" box (opened by its button) and sends it.
fn ask(ws: &Entity<Workspace>, ix: usize, r: usize, text: &str, cx: &mut VisualTestContext) {
    click_at(cx, format!("sidebar-pr-{ix}-{r}-ask"));
    assert!(cx.read(|cx| ws.read(cx).asking().is_some()));
    assert!(shown(cx, "tracked-ask-input".to_string()));
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    assert!(cx.read(|cx| ws.read(cx).asking().is_none()));
}

/// Removes the worktrees `stack_repo` made, so their branches are checked out nowhere.
fn remove_worktrees(repo: &Path, worktrees: &[PathBuf]) {
    for worktree in worktrees {
        git(repo, &["worktree", "remove", worktree.to_str().unwrap()]);
    }
}

#[gpui::test]
fn ask_agent_checks_out_a_stack_and_starts_claude_in_its_top_worktree(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, worktrees) = stack_repo(&tmp);
    remove_worktrees(&repo, &worktrees);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    let started = fake_claude(&tmp, &ws, cx);
    let prs = vec![
        TrackedPr::from_hit(&hit(&repo, 12, "a-dev", "main")),
        TrackedPr::from_hit(&hit(&repo, 13, "b-dev", "a-dev")),
    ];
    ws.update(cx, |ws, cx| ws.track_prs(prs, cx));

    // Esc closes the box without asking.
    click_at(cx, format!("sidebar-pr-{ix}-0-ask"));
    cx.simulate_keystrokes("escape");
    assert!(cx.read(|cx| ws.read(cx).asking().is_none()));

    ask(&ws, ix, 0, "Fix CI", cx);
    wait_until(cx, "the agent's Claude", |_| started.exists());
    // A worktree per part, under .claude/worktrees; Claude in the top one's.
    let made = |branch: &str| repo.join(".claude/worktrees").join(branch);
    assert!(made("a-dev").is_dir() && made("b-dev").is_dir());
    let top = made("b-dev").canonicalize().unwrap();
    assert_eq!(claude_dirs(&ws, cx), std::slice::from_ref(&top));
    // Pointed at its brief: the stack bottom first, each worktree, then the instruction.
    let args = std::fs::read_to_string(&started).unwrap();
    let file = (args.lines())
        .find_map(|line| line.strip_prefix("Read "))
        .and_then(|line| line.strip_suffix(" and do the work it describes."))
        .expect("pointed at its brief");
    let brief = std::fs::read_to_string(file).unwrap();
    for part in [
        "1. #12 (bottom) (https://github.com/me/a/pull/12): branch `a-dev`, worktree",
        made("a-dev").canonicalize().unwrap().to_str().unwrap(),
        top.to_str().unwrap(),
        "A change goes to the LOWEST PR it belongs in",
        "## What to do\n\nFix CI",
    ] {
        assert!(brief.contains(part), "{part}\n\n{brief}");
    }
    // Saved with the row.
    let saved = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert_eq!(saved.tracked_prs[0].agent, Some(top.clone()));
    assert!(shown(cx, format!("sidebar-pr-{ix}-0-agent")));

    // While it works, the row shows what it does.
    let session = (args.lines())
        .find_map(|line| uuid::Uuid::parse_str(line).ok())
        .expect("a session id");
    let input = format!(
        r#"{{"session_id":"{session}","hook_event_name":"PreToolUse","tool_name":"Edit","cwd":"{}","tool_input":{{"file_path":"{}"}}}}"#,
        top.display(),
        top.join("b.txt").display()
    );
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    plex::agent_hook::handle(&input, &events).unwrap();
    wait_until(cx, "the agent's line", |cx| {
        cx.debug_bounds(Box::leak(
            format!("sidebar-pr-{ix}-0-agent-activity").into_boxed_str(),
        ))
        .is_some()
    });

    // Asking again goes to the same agent: no other Claude starts.
    std::fs::remove_file(&started).unwrap();
    ask(&ws, ix, 0, "Also the docs", cx);
    cx.run_until_parked();
    assert!(!started.exists());
    assert_eq!(claude_dirs(&ws, cx), std::slice::from_ref(&top));
    let row = cx.read(|cx| ws.read(cx).tracked_prs()[0].clone());
    assert!(cx.read(|cx| !ws.read(cx).tracked_asking(&row.id())));

    // Restored with its Claude: still its agent; without it, the row has none.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored =
        cx.new_window_entity(|window, cx| Workspace::restore(&state, messages.clone(), window, cx));
    cx.run_until_parked();
    let agent = cx.read(|cx| {
        let ws = restored.read(cx);
        ws.tracked_agent(&ws.tracked_prs()[0])
    });
    assert_eq!(agent, Some(top));
    let mut closed = state.clone();
    closed
        .panels
        .retain(|panel| !matches!(panel.kind, PanelKind::Claude { .. }));
    let restored =
        cx.new_window_entity(|window, cx| Workspace::restore(&closed, messages, window, cx));
    cx.run_until_parked();
    let agent = cx.read(|cx| {
        let ws = restored.read(cx);
        ws.tracked_agent(&ws.tracked_prs()[0])
    });
    assert_eq!(agent, None);
}

#[gpui::test]
fn ask_agent_on_a_pr_checks_out_its_branch(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, worktrees) = stack_repo(&tmp);
    remove_worktrees(&repo, &worktrees[..1]);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    let started = fake_claude(&tmp, &ws, cx);
    let pr = TrackedPr::from_hit(&hit(&repo, 12, "a-dev", "main"));
    ws.update(cx, |ws, cx| ws.track_prs(vec![pr], cx));
    ask(&ws, ix, 0, "Address the review comments", cx);
    wait_until(cx, "the agent's Claude", |_| started.exists());
    let worktree = repo.join(".claude/worktrees/a-dev").canonicalize().unwrap();
    assert_eq!(claude_dirs(&ws, cx), std::slice::from_ref(&worktree));
    assert_eq!(
        git(&worktree, &["branch", "--show-current"]).trim(),
        "a-dev"
    );
    let saved = cx.read(|cx| ws.read(cx).tracked_prs()[0].agent.clone());
    assert_eq!(saved, Some(worktree));
}

#[gpui::test]
fn make_a_task_opens_new_tasks_form_with_the_rows_prs(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, repo, _) = stack_repo(&tmp);
    let (ws, ix, cx) = workspaces(&tmp, &repo, cx);
    let prs = vec![
        TrackedPr::from_hit(&hit(&repo, 12, "a-dev", "main")),
        TrackedPr::from_hit(&hit(&repo, 13, "b-dev", "a-dev")),
    ];
    ws.update(cx, |ws, cx| ws.track_prs(prs, cx));
    click_at(cx, format!("sidebar-pr-{ix}-0-menu"));
    click_at(cx, format!("sidebar-pr-{ix}-0-menu-task"));
    let view = cx
        .read(|cx| {
            (ws.read(cx).panels().iter())
                .find(|panel| panel.kind == PanelType::Task)
                .and_then(|panel| panel.view.clone().downcast::<TaskView>().ok())
        })
        .expect("New task's form");
    let picked: Vec<(u64, Option<String>)> = cx.read(|cx| {
        (view.read(cx).prs().iter())
            .map(|row| (row.pr.number, row.pr.below.clone()))
            .collect()
    });
    // The stack, bottom first, as Continue from PR picks it.
    assert_eq!(picked, [(12, None), (13, Some("a-dev".to_string()))]);
}
