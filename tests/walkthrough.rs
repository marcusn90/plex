//! The walkthrough of a task's changes: proposed by its lead, stepped through in its panel.

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{TempDir, click, git, script, wait_for_file, wait_until};
use gpui::{Entity, TestAppContext, VisualTestContext};
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::state::PanelKind;
use plex::task_diff_view::TaskDiffView;
use plex::task_mcp::Scope;
use plex::task_review_view::TaskReviewView;
use plex::task_view::{TaskView, WalkMeThrough};
use plex::walkthrough_view::{NextStep, PreviousStep, Subject, WalkthroughView};
use plex::workspace::ClosePanel;
use plex::{Workspace, Workspaces};

// Every line terminal panel `id` of `ws` holds, scrollback first, trimmed.
fn terminal_lines(ws: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> Vec<String> {
    use alacritty_terminal::grid::Dimensions;
    use alacritty_terminal::index::{Column, Line};
    cx.read(|cx| {
        let view = ws.read(cx).panel(id).unwrap().view.clone();
        let view = view
            .downcast::<plex::terminal_view::TerminalView>()
            .unwrap();
        let terminal = view.read(cx).terminal().clone();
        let term = terminal.read(cx).term.lock();
        let top = -(term.history_size() as i32);
        (top..term.screen_lines() as i32)
            .map(|line| {
                let row = &term.grid()[Line(line)];
                let text: String = (0..term.columns()).map(|col| row[Column(col)].c).collect();
                text.trim_end().to_string()
            })
            .collect()
    })
}

// Whether terminal panel `id` of `ws` shows `text`, also wrapped over lines.
fn shows(ws: &Entity<Workspace>, id: usize, text: &str, cx: &mut VisualTestContext) -> bool {
    terminal_lines(ws, id, cx).concat().contains(text)
}

// The stand-in's wait for `go` gives up on its own: a test that dies before making it doesn't
// leave the stand-in running.
#[test]
fn stand_in_wait_for_a_file_gives_up() {
    let tmp = TempDir::new();
    let waiting = script(&tmp.0, "waiting", &wait_for_file("go", 1));
    let start = Instant::now();
    let status = std::process::Command::new(&waiting)
        .current_dir(&tmp.0)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(1));
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
    // And goes on once the file is there.
    std::fs::write(tmp.0.join("go"), "").unwrap();
    let status = std::process::Command::new(&waiting)
        .current_dir(&tmp.0)
        .status()
        .unwrap();
    assert!(status.success());
}

// Waits for the Claude stand-in to start (it writes `started`), then removes the file.
fn claude_started(started: &Path, cx: &mut VisualTestContext) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(started).is_ok_and(|text| text.ends_with('\n')) {
        assert!(Instant::now() < deadline, "claude not started");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    std::fs::remove_file(started).unwrap();
}

fn task_view(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<TaskView> {
    cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let panel = panels.iter().rev().find(|p| p.kind == PanelType::Task);
        panel.unwrap().view.clone().downcast::<TaskView>().unwrap()
    })
}

// A workspace with repo `a` (one commit) and task PROJ-1 whose lead (a stand-in Claude) started
// agent `api` in a worktree of `a`; the workspace, the agent's worktree, the task's folder and
// the lead's panel.
fn task_with_agent<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    PathBuf,
    PathBuf,
    usize,
    &'a mut VisualTestContext,
) {
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    click(cx, "new-workspace-button");
    cx.simulate_input("Todo");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    let a = tmp.0.join("a");
    std::fs::create_dir_all(&a).unwrap();
    git(&a, &["init", "-q", "-b", "main"]);
    let api: String = (1..=12).map(|n| format!("line {n}\n")).collect();
    std::fs::write(a.join("api.rs"), &api).unwrap();
    std::fs::write(a.join("db.rs"), "query\n").unwrap();
    git(&a, &["add", "."]);
    git(&a, &["commit", "-q", "-m", "init"]);
    let started = tmp.0.join("started");
    // As `claude -p` generating a walkthrough (in the task's folder): marks it started, fails
    // with `fail` there, else exits once `go` is there.
    let program = script(
        &tmp.0,
        "claude-stand-in",
        &format!(
            "if [ \"$1\" = -p ]; then\n\
             cat > /dev/null; touch generating\n\
             if [ -f fail ]; then echo boom >&2; exit 1; fi\n\
             {}\n\
             echo proposed; exit 0\n\
             fi\n\
             echo \"$PWD\" > '{}'\nexec sleep 30",
            wait_for_file("go", 60),
            started.display()
        ),
    );
    ws.update(cx, |ws, cx| {
        ws.set_workspaces_dir(tmp.0.join("workspaces"));
        ws.set_claude_program(program.to_str().unwrap().to_string());
        ws.set_agents_dir(tmp.0.join("agents"));
        ws.add_repos(vec![a.clone()], cx);
    });
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add the endpoint");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let view = task_view(&ws, cx);
    wait_until(cx, "plan shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    claude_started(&started, cx);
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    // Its status for the lead's tools, which check the steps against it.
    wait_until(cx, "status written", |_| {
        std::fs::read_to_string(dir.join("status.json")).is_ok_and(|s| s.contains("api"))
    });
    (ws, worktree, dir, lead, cx)
}

#[gpui::test]
fn walkthrough_steps_through_the_changes_with_comments_and_questions(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, worktree, dir, lead, cx) = task_with_agent(&tmp, cx);
    // Nothing changed yet: "Walk me through" is disabled, and says why.
    let task = task_view(&ws, cx);
    wait_until(cx, "changes checked", |cx| {
        cx.read(|cx| task.read(cx).has_changes()) == Some(false)
    });
    click(cx, "task-walk-me-through");
    assert!(!shows(&ws, lead, "propose_walkthrough", cx));
    let center = cx.debug_bounds("task-walk-me-through").unwrap().center();
    cx.simulate_mouse_move(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        None,
        gpui::Modifiers::none(),
    );
    cx.simulate_mouse_move(center, None, gpui::Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    let why = "tooltip-Nothing to walk through yet: the Dev agents haven't changed anything in \
        their worktrees";
    assert!(cx.debug_bounds(why).is_some());
    // So is the task diff's.
    task.update(cx, |_, cx| {
        cx.emit(plex::task_view::OpenTaskDiff("PROJ-1".into()))
    });
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let panel = panels
            .iter()
            .find(|p| p.kind == PanelType::TaskDiff)
            .unwrap();
        panel.view.clone().downcast::<TaskDiffView>().unwrap()
    });
    assert!(!cx.read(|cx| diff.read(cx).has_changes(cx)));
    // Opened over the task panel (`POPUP_AT_PANELS`), which it would cover.
    ws.update_in(cx, |ws, window, cx| {
        if let Some(id) = ws.popup() {
            ws.hide_panel(id, window, cx)
        }
    });

    // The agent's branch: line 5 changed (committed), db.rs changed too (not yet committed).
    let api: String = (1..=12)
        .map(|n| match n {
            5 => "handler()\n".to_string(),
            n => format!("line {n}\n"),
        })
        .collect();
    std::fs::write(worktree.join("api.rs"), api).unwrap();
    git(&worktree, &["commit", "-q", "-am", "handler"]);
    std::fs::write(worktree.join("db.rs"), "query()\n").unwrap();

    // The diff panel's file watcher refreshes after a short delay.
    wait_until(cx, "task diff has changes", |cx| {
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.read(|cx| diff.read(cx).has_changes(cx))
    });
    // Once there are changes (seen on hover), "Walk me through" asks the lead.
    cx.simulate_mouse_move(
        gpui::point(gpui::px(0.), gpui::px(0.)),
        None,
        gpui::Modifiers::none(),
    );
    let center = cx.debug_bounds("task-walk-me-through").unwrap().center();
    cx.simulate_mouse_move(center, None, gpui::Modifiers::none());
    wait_until(cx, "changes seen", |cx| {
        cx.read(|cx| task.read(cx).has_changes()) == Some(true)
    });
    click(cx, "task-walk-me-through");
    // Claude Code generates it in the background, not the lead.
    wait_until(cx, "generating", |_| dir.join("generating").exists());
    assert!(cx.read(|cx| {
        ws.read(cx)
            .walkthrough_generating(&Subject::Task("PROJ-1".into()))
    }));
    assert!(cx.read(|cx| task.read(cx).walkthrough_generating()));
    assert!(cx.debug_bounds("task-walkthrough-generating").is_some());
    assert!(cx.debug_bounds("task-walkthrough-stop").is_some());
    assert!(!shows(&ws, lead, "propose_walkthrough", cx));

    // The lead proposes one: two steps in api.rs, none in db.rs, one bad.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "propose_walkthrough", "arguments": {
            "title": "The endpoint",
            "steps": [
                {"title": "Handler", "agent": "api", "file": "api.rs", "lines": [5, 5],
                    "explanation": "The **handler** runs first."},
                {"title": "Setup", "agent": "api", "file": "api.rs", "lines": [1, 2],
                    "explanation": "Unchanged setup."},
                {"title": "Escape", "agent": "api", "file": "../../x", "lines": [1, 1],
                    "explanation": "x"},
            ],
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let find_view = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panels = ws.read(cx).panels();
            let panel = panels.iter().find(|p| p.kind == PanelType::Walkthrough)?;
            Some((
                panel.id,
                panel.view.clone().downcast::<WalkthroughView>().unwrap(),
            ))
        })
    };
    wait_until(cx, "walkthrough opened", |cx| find_view(cx).is_some());
    let (panel, view) = find_view(cx).unwrap();
    // Claude exits after proposing it: generating ends, and the task offers only the
    // walkthrough to open.
    std::fs::write(dir.join("go"), "").unwrap();
    wait_until(cx, "generated", |cx| {
        !cx.read(|cx| {
            ws.read(cx)
                .walkthrough_generating(&Subject::Task("PROJ-1".into()))
        })
    });
    assert!(!cx.read(|cx| task.read(cx).walkthrough_generating()));
    let errors = cx.read(|cx| {
        ws.read(cx)
            .messages()
            .read(cx)
            .count(plex::status::Level::Error)
    });
    assert_eq!(errors, 0);
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-open-walkthrough").is_some());
    wait_until(cx, "code loaded", |cx| cx.read(|cx| view.read(cx).loaded()));
    assert_eq!(cx.read(|cx| view.read(cx).walkthrough().steps.len()), 3);
    // Saved with the task.
    let saved = cx.read(|cx| ws.read(cx).tasks()[0].walkthrough.clone());
    assert_eq!(saved.unwrap().title, "The endpoint");

    // Step 1: the explanation and the changed line from the diff, among the file's lines.
    assert!(cx.debug_bounds("walkthrough-explanation").is_some());
    assert!(cx.debug_bounds("markdown-block-0").is_some());
    let rows = cx.read(|cx| view.read(cx).rows().to_vec());
    let texts: Vec<&str> = rows.iter().map(|row| row.line.text.as_str()).collect();
    assert!(
        texts.contains(&"+handler()") && texts.contains(&"-line 5"),
        "{texts:?}"
    );
    assert!(texts.contains(&" line 8"), "{texts:?}");
    // The header names the step's repo and branch, in its worktree's color.
    let (branch, color) = cx.read(|cx| {
        let ws = ws.read(cx);
        let agent = &ws.tasks()[0].agents[0];
        let color = ws.color_of_worktree(&agent.worktree, cx);
        (agent.branch.clone(), color)
    });
    let location = cx.read(|cx| view.read(cx).location());
    assert_eq!(
        location,
        Some((
            format!("a · {branch}"),
            Some(color),
            "api.rs:5-5".into(),
            "agent api".into()
        ))
    );
    assert!(cx.debug_bounds("walkthrough-at").is_some());
    assert!(!cx.read(|cx| view.read(cx).changed_since(0)));

    // Next / previous, by button and by key.
    click(cx, "walkthrough-next");
    assert_eq!(cx.read(|cx| view.read(cx).page()), 1);
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(panel, window, cx));
    cx.dispatch_action(PreviousStep);
    assert_eq!(cx.read(|cx| view.read(cx).page()), 0);
    cx.dispatch_action(NextStep);
    cx.dispatch_action(NextStep);
    // The bad step says why; the others still show.
    assert_eq!(cx.read(|cx| view.read(cx).page()), 2);
    assert!(cx.read(|cx| view.read(cx).rows().is_empty()));
    assert_eq!(cx.read(|cx| ws.read(cx).tasks()[0].walkthrough_page), 2);

    // After the last step: what no step shows, db.rs's change, openable.
    click(cx, "walkthrough-next");
    assert_eq!(cx.read(|cx| view.read(cx).page()), 3);
    let uncovered = cx.read(|cx| view.read(cx).uncovered());
    let paths: Vec<String> = uncovered[0]
        .2
        .as_ref()
        .unwrap()
        .iter()
        .map(|u| u.path.clone())
        .collect();
    assert_eq!(paths, ["db.rs"]);
    click(cx, "walkthrough-uncovered-0");
    let opened = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        panels.iter().any(|p| p.kind == PanelType::File)
    });
    assert!(opened);

    // Back on step 1: a comment on the changed lines goes into the worktree's review.
    let walkthrough_panel = panel;
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(walkthrough_panel, window, cx)
    });
    view.update(cx, |view, cx| view.set_page(0, cx));
    cx.run_until_parked();
    let changed = cx.read(|cx| {
        let rows = view.read(cx).rows();
        let first = rows
            .iter()
            .position(|row| row.line.text == "-line 5")
            .unwrap();
        first..first + 2
    });
    view.update(cx, |view, cx| view.select(changed, cx));
    cx.run_until_parked();
    click(cx, "walkthrough-comment-input");
    cx.simulate_input("Name it better");
    click(cx, "walkthrough-comment");
    task.update(cx, |_, cx| {
        cx.emit(plex::task_view::OpenTaskReview("PROJ-1".into()))
    });
    cx.run_until_parked();
    let review = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let panel = panels
            .iter()
            .find(|p| p.kind == PanelType::TaskReview)
            .unwrap();
        let view = panel.view.clone().downcast::<TaskReviewView>().unwrap();
        view.read(cx).sections()[0].review.read(cx).review().clone()
    });
    let comments = cx.read(|cx| review.read(cx).comments().to_vec());
    assert_eq!(comments.len(), 1);
    assert_eq!(comments[0].text, "Name it better");
    assert_eq!(comments[0].path, "api.rs");
    let lines: Vec<&str> = comments[0].lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(lines, ["-line 5", "+handler()"]);

    // Ask sends the lead the question with the step's code. The file and review panels go
    // first: they leave the walkthrough too narrow to click in.
    let done_with = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let done = panels
            .iter()
            .filter(|p| matches!(p.kind, PanelType::File | PanelType::TaskReview));
        done.map(|p| p.id).collect::<Vec<_>>()
    });
    for id in done_with {
        ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(id, window, cx));
        cx.dispatch_action(ClosePanel);
    }
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(walkthrough_panel, window, cx)
    });
    cx.run_until_parked();
    click(cx, "walkthrough-ask-input");
    cx.simulate_input("Why here?");
    click(cx, "walkthrough-ask");
    wait_until(cx, "question at the lead", |cx| {
        shows(
            &ws,
            lead,
            "Walkthrough step 1 (Handler, api.rs:5-5): Why here?",
            cx,
        )
    });

    // Code changed after it was written: marked.
    std::fs::write(
        worktree.join("api.rs"),
        (1..=12).map(|n| format!("new {n}\n")).collect::<String>(),
    )
    .unwrap();
    click(cx, "walkthrough-reload");
    wait_until(cx, "reloaded", |cx| cx.read(|cx| view.read(cx).loaded()));
    assert!(cx.read(|cx| view.read(cx).changed_since(0)));
    assert!(cx.debug_bounds("walkthrough-changed").is_some());

    // The panel is saved as the task's.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(state.panels.iter().any(|panel| {
        panel.kind
            == PanelKind::Walkthrough {
                task: "PROJ-1".into(),
            }
    }));
}

// The error messages of `ws`, newest first.
fn errors(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let messages = ws.read(cx).messages().read(cx);
        let errors = messages.of(plex::status::Level::Error);
        errors.map(|message| message.text.clone()).collect()
    })
}

fn generating(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| {
        ws.read(cx)
            .walkthrough_generating(&Subject::Task("PROJ-1".into()))
    })
}

#[gpui::test]
fn generating_a_walkthrough_stops_fails_and_regenerates(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _worktree, dir, _lead, cx) = task_with_agent(&tmp, cx);
    let task = task_view(&ws, cx);
    let walk_me_through = |task: &Entity<TaskView>, cx: &mut VisualTestContext| {
        task.update(cx, |_, cx| {
            cx.emit(WalkMeThrough(Subject::Task("PROJ-1".into())))
        });
        cx.run_until_parked();
    };

    let find_view = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panels = ws.read(cx).panels();
            let panel = panels.iter().find(|p| p.kind == PanelType::Walkthrough)?;
            panel.view.clone().downcast::<WalkthroughView>().ok()
        })
    };

    // Its panel opens right away, saying it's generating, with how long it has been; Stop
    // there ends it, with no error, and the panel says so.
    walk_me_through(&task, cx);
    let view = find_view(cx).expect("walkthrough panel opened");
    assert!(cx.read(|cx| view.read(cx).generating()));
    assert!(cx.debug_bounds("walkthrough-generating").is_some());
    assert!(cx.debug_bounds("walkthrough-generating-elapsed").is_some());
    wait_until(cx, "started", |_| dir.join("generating").exists());
    assert!(generating(&ws, cx));
    click(cx, "walkthrough-walkthrough-stop");
    assert!(!generating(&ws, cx));
    assert!(!cx.read(|cx| task.read(cx).walkthrough_generating()));
    assert!(!cx.read(|cx| view.read(cx).generating()));
    assert_eq!(
        cx.read(|cx| view.read(cx).ended().map(String::from)),
        Some("Stopped.".into())
    );
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(errors(&ws, cx).is_empty());
    assert!(cx.debug_bounds("walkthrough-retry").is_some());

    // Claude failing says why, in its panel too, which stops spinning.
    std::fs::write(dir.join("fail"), "").unwrap();
    walk_me_through(&task, cx);
    // (It may have failed already.)
    assert_ne!(
        cx.read(|cx| view.read(cx).ended().map(String::from)),
        Some("Stopped.".into())
    );
    wait_until(cx, "failed", |cx| !generating(&ws, cx));
    let said = errors(&ws, cx);
    assert!(said[0].contains("boom"), "{said:?}");
    assert!(!cx.read(|cx| view.read(cx).generating()));
    let ended = cx.read(|cx| view.read(cx).ended().map(String::from));
    assert!(
        ended.as_deref().is_some_and(|e| e.contains("boom")),
        "{ended:?}"
    );

    // Exiting without proposing one says so.
    std::fs::remove_file(dir.join("fail")).unwrap();
    std::fs::write(dir.join("go"), "").unwrap();
    walk_me_through(&task, cx);
    wait_until(cx, "ended", |cx| !generating(&ws, cx));
    let said = errors(&ws, cx);
    assert!(said[0].contains("proposed no walkthrough"), "{said:?}");
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].walkthrough.is_none()));

    // An overview step: its explanation, no code, no place in a repo.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 2, "method": "tools/call",
        "params": {"name": "propose_walkthrough", "arguments": {
            "title": "The endpoint",
            "steps": [
                {"title": "The flow", "explanation": "The API asks the DB."},
                {"title": "Handler", "repo": "a", "file": "api.rs", "lines": [5, 5],
                    "explanation": "Runs first."},
            ],
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_until(cx, "walkthrough shown", |cx| {
        cx.read(|cx| !view.read(cx).walkthrough().steps.is_empty())
    });
    // The same panel shows it.
    assert_eq!(find_view(cx), Some(view.clone()));
    wait_until(cx, "code loaded", |cx| cx.read(|cx| view.read(cx).loaded()));
    assert_eq!(cx.read(|cx| view.read(cx).page()), 0);
    assert!(cx.read(|cx| view.read(cx).rows().is_empty()));
    assert_eq!(cx.read(|cx| view.read(cx).location()), None);
    assert!(!cx.read(|cx| view.read(cx).changed_since(0)));
    assert!(cx.debug_bounds("walkthrough-explanation").is_some());
    view.update(cx, |view, cx| view.set_page(1, cx));
    assert!(!cx.read(|cx| view.read(cx).rows().is_empty()));

    // Re-generate in the panel generates it again; the panel shows it, with Stop.
    std::fs::remove_file(dir.join("go")).unwrap();
    std::fs::remove_file(dir.join("generating")).unwrap();
    click(cx, "walkthrough-regenerate");
    wait_until(cx, "regenerating", |_| dir.join("generating").exists());
    assert!(generating(&ws, cx));
    assert!(cx.read(|cx| view.read(cx).generating()));
    cx.run_until_parked();
    assert!(cx.debug_bounds("walkthrough-walkthrough-stop").is_some());
    click(cx, "walkthrough-walkthrough-stop");
    assert!(!cx.read(|cx| view.read(cx).generating()));
    // The walkthrough it had stays.
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].walkthrough.is_some()));
}
