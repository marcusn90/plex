use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, TestAppContext, VisualContext, VisualTestContext};
use plex::git::DiffMode;
use plex::panel::NewTaskFrom;
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::state::{PanelKind, WorkspaceState};
use plex::status::Level;
use plex::task_diff_view::TaskDiffView;
use plex::task_list_view::{Filter, TaskListView};
use plex::task_mcp::Scope;
use plex::task_review_view::TaskReviewView;
use plex::task_view::{TaskAction, TaskState, TaskView};
use plex::workspace::{MAX_TASK_PANELS, SidebarGroups};
use plex::{Workspace, Workspaces};

// Fresh empty dir per test (canonical, so it compares equal to resolved paths); removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-task-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path.canonicalize().unwrap())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

// Closes the active task agent's panel from its "⋮" menu, answering the confirm that it stops
// the agent.
fn close_agent_panel(ws: &Entity<Workspace>, cx: &mut VisualTestContext) {
    let id = cx
        .read(|cx| ws.read(cx).active_panel())
        .expect("no active panel");
    click(cx, format!("panel-menu-button-{id}").leak());
    click(cx, "panel-menu-close-agent");
    cx.simulate_prompt_answer("Close and stop agent");
    cx.run_until_parked();
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.run_until_parked();
}

// A stand-in for Claude Code in `dir`: records its folder, whether it was told to load added
// folders' CLAUDE.md files, and its args in `<dir>/started`, then waits.
fn claude_stand_in(dir: &Path) -> (String, PathBuf) {
    let started = dir.join("started");
    let program = dir.join("claude-stand-in");
    // Written aside, then moved: printf can write it in pieces, and `claude_started` takes it
    // once it ends with a newline.
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD\" \
        \"$@\" > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 30\n",
        started.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    (program.to_str().unwrap().to_string(), started)
}

// Lines the stand-in wrote once it started; the file is removed for the next start.
fn claude_started(started: &Path, cx: &mut VisualTestContext) -> Vec<String> {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !std::fs::read_to_string(started).is_ok_and(|text| text.ends_with('\n')) {
        assert!(Instant::now() < deadline, "claude not started");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
    let text = std::fs::read_to_string(started).unwrap();
    std::fs::remove_file(started).unwrap();
    text.lines().map(String::from).collect()
}

// The sidebar's tasks with the panels in their folders.
fn task_groups(groups: &SidebarGroups) -> Vec<(String, Vec<usize>)> {
    let tasks = groups.tasks.iter();
    tasks.map(|t| (t.id.clone(), t.panels.clone())).collect()
}

// The last opened task panel of `ws`, with its view.
fn last_task_panel(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (usize, Entity<TaskView>) {
    cx.read(|cx| {
        let panel = ws
            .read(cx)
            .panels()
            .iter()
            .rev()
            .find(|panel| panel.kind == PanelType::Task)
            .expect("no task panel");
        (panel.id, panel.view.clone().downcast::<TaskView>().unwrap())
    })
}

// A named workspace with repos `a` and `b`, the stand-in Claude and its own folder in `tmp`.
fn workspace_with_repos<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    PathBuf,
    PathBuf,
    PathBuf,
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
    let (a, b) = (tmp.0.join("a"), tmp.0.join("b"));
    std::fs::create_dir_all(&a).unwrap();
    std::fs::create_dir_all(&b).unwrap();
    let (program, started) = claude_stand_in(&tmp.0);
    let (repos, workspaces_dir) = ([a.clone(), b.clone()], tmp.0.join("workspaces"));
    ws.update(cx, |ws, cx| {
        ws.set_workspaces_dir(workspaces_dir);
        ws.set_claude_program(program);
        ws.set_agents_dir(tmp.0.join("agents"));
        ws.add_repos(repos.to_vec(), cx);
    });
    cx.run_until_parked();
    (ws, a, b, started, cx)
}

#[gpui::test]
fn new_task_makes_its_folder_and_starts_its_lead(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, b, started, cx) = workspace_with_repos(&tmp, cx);
    let spec = tmp.0.join("spec.md");
    std::fs::write(&spec, "the spec").unwrap();

    // New task's form, with the summary box focused.
    click(cx, "sidebar-new-task-1");
    let (form_panel, form) = last_task_panel(&ws, cx);
    assert!(cx.read(|cx| form.read(cx).task().is_none()));
    cx.simulate_input("Add dark mode");
    click(cx, "task-links");
    cx.simulate_input("https://jira/PROJ-1");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    // What dropping them does; the folder isn't a file, so it's left out with a warning.
    let files = [spec.clone(), tmp.0.join("a")];
    form.update(cx, |form, cx| form.add_files(files, cx));
    click(cx, "task-create");
    // Made to do: its lead starts only with Start.
    let state = cx.read(|cx| ws.read(cx).task_state("PROJ-1"));
    assert_eq!(state, Some(plex::task_view::TaskState::Todo));
    assert!(!started.exists());
    assert!(cx.read(|cx| form.read(cx).task().is_some()));
    click(cx, "task-start-lead");

    // The lead starts in the task's folder, with the repos added and their CLAUDE.md loaded,
    // told to start on the task described in the folder's CLAUDE.md.
    let lines = claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    assert!(
        dir.starts_with(tmp.0.join("workspaces")),
        "{}",
        dir.display()
    );
    assert_eq!(lines[0], dir.to_str().unwrap());
    assert_eq!(lines[1], "1");
    assert_eq!(lines[2], "--session-id");
    assert_eq!(lines[4], "Start on the task described in CLAUDE.md.");
    assert_eq!(
        lines[5..7],
        [
            format!("--add-dir={}", a.display()),
            format!("--add-dir={}", b.display())
        ]
    );
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(
        claude_md.starts_with("# Task PROJ-1: Add dark mode"),
        "{claude_md}"
    );
    assert!(claude_md.contains("- https://jira/PROJ-1\n"), "{claude_md}");
    assert!(claude_md.contains("- spec.md\n"), "{claude_md}");
    assert!(
        claude_md.contains(&format!("- b: {}\n", b.display())),
        "{claude_md}"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("spec.md")).unwrap(),
        "the spec"
    );
    let warnings = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Warning));
    assert_eq!(warnings, 1);

    // The form became the task's panel; the sidebar lists it and the lead under the task.
    let shown = cx.read(|cx| form.read(cx).task().cloned()).unwrap();
    assert_eq!(shown.links, ["https://jira/PROJ-1"]);
    assert_eq!(shown.files, ["spec.md"]);
    // The workspace's own also has the lead's session, to resume it.
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(
        task.lead.map(|lead| lead.to_string()).as_deref(),
        Some(lines[3].as_str())
    );
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let groups = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert_eq!(
        task_groups(&groups),
        [("PROJ-1".into(), vec![form_panel, lead])]
    );
    assert!(groups.loose.is_empty());
    assert!(cx.debug_bounds("sidebar-task-1-PROJ-1").is_some());
    // The task's own panel has no row: its heading stands for it, highlighted while it's shown.
    click(cx, "sidebar-task-1-PROJ-1");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(form_panel));
    assert!(cx.debug_bounds("sidebar-task-active-1-PROJ-1").is_some());
    let heading = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.heading(ws.panel(lead).unwrap())
    });
    assert_eq!(heading, "Lead · PROJ-1");

    // "Lead" focuses the lead that's open rather than starting another.
    let count = cx.read(|cx| ws.read(cx).panels().len());
    form.update(cx, |_, cx| {
        cx.emit(plex::task_view::OpenLead("PROJ-1".into()))
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| ws.read(cx).panels().len()), count);
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(lead));

    // Another task can't take the same id.
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Something else");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    let (_, second) = last_task_panel(&ws, cx);
    let error = cx.read(|cx| second.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("already"));
    assert_eq!(cx.read(|cx| ws.read(cx).tasks().len()), 1);

    // Saved with the workspace, the task's panel too (the form isn't); restored, it shows the
    // task again.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert_eq!(state.tasks, std::slice::from_ref(&task));
    let task_panels: Vec<_> = state
        .panels
        .iter()
        .filter(|panel| matches!(panel.kind, PanelKind::Task { .. }))
        .collect();
    assert_eq!(task_panels.len(), 1);
    // Without Claude panels: the restored workspace would start the real Claude.
    let panels = state
        .panels
        .iter()
        .filter(|panel| !matches!(panel.kind, PanelKind::Claude { .. }))
        .cloned()
        .collect();
    let state = WorkspaceState { panels, ..state };
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let workspaces_dir = tmp.0.join("workspaces");
    let restored = cx.new_window_entity(|window, cx| {
        let mut restored = Workspace::restore(&state, messages, window, cx);
        restored.set_workspaces_dir(workspaces_dir);
        restored
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| restored.read(cx).tasks().to_vec()), [task]);
    let (_, view) = last_task_panel(&restored, cx);
    let shown = cx.read(|cx| view.read(cx).task().map(|task| task.id.clone()));
    assert_eq!(shown.as_deref(), Some("PROJ-1"));
}

#[gpui::test]
fn text_selected_in_an_agents_output_becomes_new_tasks_summary(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, _, cx) = workspace_with_repos(&tmp, cx);
    ws.update_in(cx, |ws, window, cx| ws.new_terminal_in(a, window, cx));
    let terminal = cx.read(|cx| {
        let panel = ws
            .read(cx)
            .panels()
            .iter()
            .rev()
            .find(|p| p.kind == PanelType::Terminal);
        let view = panel.unwrap().view.clone();
        view.downcast::<plex::terminal_view::TerminalView>()
            .unwrap()
    });
    let text = "Fix the login form\n  when the password is empty";
    terminal.update(cx, |_, cx| cx.emit(NewTaskFrom(text.into())));
    cx.run_until_parked();

    let (_, form) = last_task_panel(&ws, cx);
    assert!(cx.read(|cx| form.read(cx).task().is_none()));
    assert_eq!(cx.read(|cx| form.read(cx).summary(cx).to_string()), text);
    // Started as it is, the task is titled by the selection's first line.
    click(cx, "task-create");
    let title = cx.read(|cx| ws.read(cx).tasks().first().map(|t| t.title.clone()));
    assert_eq!(title.as_deref(), Some("Fix the login form"));
}

#[gpui::test]
fn summary_is_a_text_area_that_wraps(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    let (_, form) = last_task_panel(&ws, cx);
    // The links box is one line tall; the empty summary several.
    let line = cx.debug_bounds("task-links").unwrap().size.height;
    let empty = cx.debug_bounds("task-summary").unwrap().size;
    assert!(empty.height > line * 4., "{empty:?}");

    // A long line wraps at the box's width and the box grows with it.
    let long = "word ".repeat(400);
    form.update(cx, |form, cx| form.set_summary(&long, cx));
    cx.run_until_parked();
    let filled = cx.debug_bounds("task-summary").unwrap().size;
    assert_eq!(filled.width, empty.width);
    assert!(filled.height > empty.height, "{filled:?}");
}

#[gpui::test]
fn proposed_tasks_panel_accepts_or_discards_it(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    let state = |id: &str, cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state(id));
    for id in ["P-1", "P-2"] {
        ws.update(cx, |ws, cx| ws.propose_task(id, "Fix logout", "", cx))
            .unwrap();
    }
    ws.update_in(cx, |ws, window, cx| ws.open_task("P-1", window, cx));
    cx.run_until_parked();
    assert_eq!(state("P-1", cx), Some(TaskState::Proposed));
    click(cx, "task-accept");
    assert_eq!(state("P-1", cx), Some(TaskState::Todo));
    assert!(cx.debug_bounds("task-start-lead").is_some());

    ws.update_in(cx, |ws, window, cx| ws.open_task("P-2", window, cx));
    cx.run_until_parked();
    click(cx, "task-discard");
    assert_eq!(state("P-2", cx), None);
}

#[gpui::test]
fn workspace_claude_proposes_tasks_for_the_tasks_panel(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Write docs");
    click(cx, "task-id");
    cx.simulate_input("T-1");
    click(cx, "task-create");

    click(cx, "sidebar-workspace-agent-1");
    let lines = claude_started(&started, cx);
    // It gets Plex's MCP server for the workspace's own folder, its task tools allowed.
    let own = cx.read(|cx| ws.read(cx).claude_dir()).unwrap();
    let own = own.parent().unwrap().to_path_buf();
    let config = lines
        .iter()
        .find_map(|line| line.strip_prefix("--mcp-config="))
        .expect("no MCP config");
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    let env = &config["mcpServers"]["plex"]["env"];
    assert_eq!(
        env,
        &serde_json::json!({"PLEX_WORKSPACE": own.to_str().unwrap()})
    );
    let allowed = "--allowedTools=mcp__plex__propose_task,mcp__plex__propose_tasks,\
        mcp__plex__update_task,mcp__plex__accept_tasks,mcp__plex__discard_tasks,\
        mcp__plex__start_tasks,mcp__plex__run_chain,mcp__plex__open_task";
    assert!(lines.contains(&allowed.to_string()), "{lines:?}");

    // What its MCP server does when it calls `propose_task`: the tasks show as proposed, in
    // order; a taken id gets another.
    let propose = |arguments: serde_json::Value| {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "propose_task", "arguments": arguments},
        });
        plex::task_mcp::respond(&call.to_string(), &Scope::Workspace(own.clone())).unwrap();
    };
    propose(serde_json::json!({"summary": "Fix login\nwhen empty", "id": "login"}));
    propose(serde_json::json!({"summary": "Write more docs", "id": "T-1"}));
    let proposed = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let tasks = ws.read(cx).tasks().iter();
            let proposed = tasks.filter(|task| task.stage == plex::task::Stage::Proposed);
            proposed.map(|task| task.title.clone()).collect::<Vec<_>>()
        })
    };
    wait_for(cx, "proposed tasks not added", |cx| proposed(cx).len() == 2);
    assert_eq!(proposed(cx), ["Fix login", "Write more docs"]);
    let ids: Vec<String> = cx.read(|cx| ws.read(cx).tasks().iter().map(|t| t.id.clone()).collect());
    assert_eq!(ids[..2], ["T-1", "login"]);
    assert_ne!(ids[2], "T-1");
    assert!(cx.debug_bounds("sidebar-tasks-proposed-1").is_some());
    assert!(!own.join("proposals").read_dir().unwrap().any(|_| true));
}

// Ids the Tasks panel `list` shows now.
fn listed(list: &Entity<TaskListView>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| list.read(cx).shown(cx))
}

#[gpui::test]
fn tasks_panel_filters_tasks_and_reviews_proposed_ones(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    for (id, summary) in [("P-1", "Fix login"), ("P-2", "Add dark mode")] {
        let proposed = ws.update(cx, |ws, cx| ws.propose_task(id, summary, "", cx));
        assert_eq!(proposed.as_deref(), Ok(id));
    }
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Write docs");
    click(cx, "task-id");
    cx.simulate_input("T-1");
    click(cx, "task-create");

    // Proposed and to-do tasks wait in the Tasks panel, not the sidebar, which counts the
    // proposed ones; it lists active tasks, and others only while a panel of theirs is open.
    let sidebar = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.read(|cx| {
            let groups = ws.read(cx).sidebar_groups();
            groups.tasks.into_iter().map(|group| group.id).collect()
        })
    };
    assert_eq!(sidebar(cx), ["T-1"]);
    // Hovering its row shows a close button in place of its state, closing its panels.
    let (t1_panel, _) = last_task_panel(&ws, cx);
    hover(cx, "sidebar-task-1-T-1");
    click(cx, "sidebar-task-close-1-T-1");
    assert!(cx.read(|cx| ws.read(cx).panel(t1_panel).is_none()));
    assert!(sidebar(cx).is_empty());
    assert!(cx.debug_bounds("sidebar-tasks-proposed-1").is_some());
    // Opened by the Tasks heading's button, which it then highlights instead of a row of its own.
    assert!(cx.debug_bounds("sidebar-tasks-active-1").is_none());
    click(cx, "sidebar-tasks-open-1");
    let (id, list) = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        assert_eq!(panel.kind, PanelType::Tasks);
        let view = panel.view.clone().downcast::<TaskListView>().unwrap();
        (panel.id, view)
    });
    assert!(cx.debug_bounds("sidebar-tasks-active-1").is_some());
    let row: &'static str = format!("sidebar-panel-1-{id}").leak();
    assert!(cx.debug_bounds(row).is_none());
    assert_eq!(listed(&list, cx), ["P-1", "P-2", "T-1"]);
    click(cx, "tasks-filter-proposed");
    assert_eq!(listed(&list, cx), ["P-1", "P-2"]);

    // Accepted, it's to do; discarded, it's gone.
    click(cx, "tasks-accept-P-1");
    assert_eq!(listed(&list, cx), ["P-2"]);
    click(cx, "tasks-discard-P-2");
    assert!(listed(&list, cx).is_empty());
    let ids: Vec<String> = cx.read(|cx| ws.read(cx).tasks().iter().map(|t| t.id.clone()).collect());
    assert_eq!(ids, ["P-1", "T-1"]);
    click(cx, "tasks-filter-todo");
    assert_eq!(listed(&list, cx), ["P-1", "T-1"]);

    // Start starts its lead: it's active then.
    click(cx, "tasks-start-P-1");
    let lines = claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("P-1")).unwrap();
    assert_eq!(lines[0], dir.to_str().unwrap());
    assert_eq!(listed(&list, cx), ["T-1"]);
    click(cx, "tasks-filter-active");
    assert_eq!(listed(&list, cx), ["P-1"]);
    assert_eq!(sidebar(cx), ["P-1"]);

    // A row shows its task's panel.
    click(cx, "tasks-row-P-1");
    let shown = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(ws.active_panel()?)?;
        let view = panel.view.clone().downcast::<TaskView>().ok()?;
        view.read(cx).task().map(|task| task.id.clone())
    });
    assert_eq!(shown.as_deref(), Some("P-1"));

    // An active task's row offers hide instead: its panels are hidden, the task stays listed.
    let (p1_panel, _) = last_task_panel(&ws, cx);
    hover(cx, "sidebar-task-1-P-1");
    click(cx, "sidebar-task-hide-1-P-1");
    assert!(cx.read(|cx| ws.read(cx).is_hidden(p1_panel)));
    assert_eq!(sidebar(cx), ["P-1"]);

    // Its panel is only hidden when closed too.
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(p1_panel, window, cx));
    cx.run_until_parked();
    click(cx, format!("panel-close-{p1_panel}").leak());
    assert!(cx.read(|cx| ws.read(cx).panel(p1_panel).is_some()));
    assert!(cx.read(|cx| ws.read(cx).is_hidden(p1_panel)));
    assert_eq!(sidebar(cx), ["P-1"]);

    // The Tasks panel is saved with the workspace.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(
        state
            .panels
            .iter()
            .any(|panel| panel.kind == PanelKind::Tasks)
    );
}

// The Tasks panel `ws` has open, with its id.
fn tasks_panel(
    ws: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> (usize, Entity<TaskListView>) {
    cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(ws.active_panel().unwrap()).unwrap();
        assert_eq!(panel.kind, PanelType::Tasks);
        (
            panel.id,
            panel.view.clone().downcast::<TaskListView>().unwrap(),
        )
    })
}

#[gpui::test]
fn sidebar_proposed_count_opens_proposed_tasks(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    let proposed = ws.update(cx, |ws, cx| ws.propose_task("P-1", "Fix login", "", cx));
    assert_eq!(proposed.as_deref(), Ok("P-1"));
    cx.run_until_parked();

    // Clicking "1 proposed" opens the Tasks panel on its Proposed filter.
    click(cx, "sidebar-tasks-proposed-1");
    let (id, list) = tasks_panel(&ws, cx);
    assert_eq!(cx.read(|cx| list.read(cx).filter()), Filter::Proposed);

    // With the panel open on another filter, it focuses that panel and switches the filter.
    click(cx, "tasks-filter-todo");
    assert_eq!(cx.read(|cx| list.read(cx).filter()), Filter::Todo);
    click(cx, "sidebar-tasks-open-1");
    assert_eq!(cx.read(|cx| list.read(cx).filter()), Filter::Todo);
    click(cx, "sidebar-tasks-proposed-1");
    assert_eq!(tasks_panel(&ws, cx).0, id);
    assert_eq!(cx.read(|cx| list.read(cx).filter()), Filter::Proposed);
    let count = cx.read(|cx| {
        let panels = ws.read(cx).panels().iter();
        panels
            .filter(|panel| panel.kind == PanelType::Tasks)
            .count()
    });
    assert_eq!(count, 1);
}

#[gpui::test]
fn tasks_panel_opens_new_tasks_form(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-tasks-open-1");
    click(cx, "tasks-new");
    let (id, view) = last_task_panel(&ws, cx);
    let active = cx.read(|cx| ws.read(cx).active_panel());
    assert_eq!(active, Some(id));
    assert!(cx.read(|cx| view.read(cx).task().is_none()));
}

// Task panels of `ws` with the task each shows (`None`: New task's form), in opening order.
fn task_panels(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<(usize, Option<String>)> {
    cx.read(|cx| {
        let panels = ws.read(cx).panels().iter();
        panels
            .filter(|panel| panel.kind == PanelType::Task)
            .map(|panel| {
                let view = panel.view.clone().downcast::<TaskView>().unwrap();
                (panel.id, view.read(cx).task().map(|task| task.id.clone()))
            })
            .collect()
    })
}

// `ws` with proposed tasks P-1..P-3 and its Tasks panel open (alone in its tab).
fn tasks_listed<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, usize, &'a mut VisualTestContext) {
    let (ws, _, _, _, cx) = workspace_with_repos(tmp, cx);
    for id in ["P-1", "P-2", "P-3"] {
        let proposed = ws.update(cx, |ws, cx| ws.propose_task(id, "Fix it", "", cx));
        assert_eq!(proposed.as_deref(), Ok(id));
    }
    cx.run_until_parked();
    click(cx, "sidebar-tasks-open-1");
    let (list, _) = tasks_panel(&ws, cx);
    (ws, list, cx)
}

#[gpui::test]
fn tasks_panel_reuses_the_task_panel_next_to_it(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, list, cx) = tasks_listed(&tmp, cx);

    // With no task panel next to the list, a row opens one.
    click(cx, "tasks-row-P-1");
    let panels = task_panels(&ws, cx);
    assert_eq!(panels.len(), 1);
    let panel = panels[0].0;
    let tab = cx.read(|cx| ws.read(cx).tab_of(list).unwrap());
    assert_eq!(cx.read(|cx| ws.read(cx).tab_panels(tab)), [list, panel]);

    // The next row switches that panel to its task, focused as a new one would be.
    click(cx, "tasks-row-P-2");
    assert_eq!(task_panels(&ws, cx), [(panel, Some("P-2".to_string()))]);
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(panel));
    assert_eq!(cx.read(|cx| ws.read(cx).tab_panels(tab)), [list, panel]);
    // Listed under its new task, and saved as it.
    let dir = cx.read(|cx| ws.read(cx).task_dir("P-2")).unwrap();
    assert_eq!(
        cx.read(|cx| ws.read(cx).panel(panel).unwrap().dir.clone()),
        dir
    );
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    let saved = state.panels.iter().find(|saved| saved.id == panel).unwrap();
    assert_eq!(saved.kind, PanelKind::Task { task: "P-2".into() });

    // A task open elsewhere is focused instead.
    let other = ws
        .update_in(cx, |ws, window, cx| ws.open_task("P-1", window, cx))
        .unwrap();
    cx.run_until_parked();
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(list, window, cx));
    click(cx, "tasks-row-P-1");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(other));
    assert_eq!(
        task_panels(&ws, cx),
        [(panel, Some("P-2".into())), (other, Some("P-1".into()))]
    );
}

#[gpui::test]
fn tasks_panel_keeps_new_tasks_form_and_a_task_being_edited(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_listed(&tmp, cx);

    // New task's form next to the list stays; the task opens in a panel of its own.
    click(cx, "tasks-new");
    let (form, _) = last_task_panel(&ws, cx);
    click(cx, "tasks-row-P-1");
    let panels = task_panels(&ws, cx);
    assert_eq!(panels.len(), 2);
    assert_eq!(panels[0], (form, None));
    let (edited, view) = last_task_panel(&ws, cx);
    assert_eq!(panels[1], (edited, Some("P-1".into())));

    // So does a task being edited.
    click(cx, format!("panel-close-{form}").leak());
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(edited, window, cx));
    view.update_in(cx, |view, window, cx| view.edit(window, cx));
    click(cx, "tasks-row-P-2");
    let panels = task_panels(&ws, cx);
    assert_eq!(panels.len(), 2);
    assert_eq!(panels[0], (edited, Some("P-1".into())));
    assert_eq!(panels[1].1.as_deref(), Some("P-2"));
}

#[gpui::test]
fn task_has_a_title_and_is_edited_until_started(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add a toggle\nin the settings");
    click(cx, "task-title-input");
    cx.simulate_input("Dark mode");
    click(cx, "task-id");
    cx.simulate_input("T-1");
    click(cx, "task-create");
    let (_, view) = last_task_panel(&ws, cx);
    let title = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).tasks()[0].title.clone());
    assert_eq!(title(cx), "Dark mode");

    // The "⋮" menu has what's done rarely; a click elsewhere closes it.
    click(cx, "task-menu");
    assert!(cx.read(|cx| view.read(cx).menu_open()));
    click(cx, "menu-backdrop");
    assert!(!cx.read(|cx| view.read(cx).menu_open()));

    // Edit shows the form filled in; Cancel changes nothing.
    click(cx, "task-menu");
    click(cx, "task-edit");
    assert!(!cx.read(|cx| view.read(cx).menu_open()));
    assert!(cx.read(|cx| view.read(cx).editing()));
    assert_eq!(
        cx.read(|cx| view.read(cx).summary(cx).to_string()),
        "Add a toggle\nin the settings"
    );
    click(cx, "task-edit-cancel");
    assert!(!cx.read(|cx| view.read(cx).editing()));

    // Save keeps what was typed; an empty summary is refused.
    click(cx, "task-menu");
    click(cx, "task-edit");
    view.update(cx, |view, cx| view.set_summary(" ", cx));
    click(cx, "task-create");
    assert!(cx.read(|cx| view.read(cx).error().unwrap().contains("summary")));
    assert!(cx.read(|cx| view.read(cx).editing()));
    view.update(cx, |view, cx| view.set_summary("Add a theme switch", cx));
    click(cx, "task-create");
    assert!(!cx.read(|cx| view.read(cx).editing()));
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(
        (task.title.as_str(), task.summary.as_str()),
        ("Dark mode", "Add a theme switch")
    );
    let shown = cx.read(|cx| view.read(cx).task().unwrap().summary.clone());
    assert_eq!(shown, "Add a theme switch");

    // Started, it can't be edited anymore.
    click(cx, "task-start-lead");
    let stage = cx.read(|cx| view.read(cx).task().unwrap().stage);
    assert_eq!(stage, plex::task::Stage::Started);
    view.update_in(cx, |view, window, cx| view.edit(window, cx));
    assert!(!cx.read(|cx| view.read(cx).editing()));
}

#[gpui::test]
fn task_needs_a_summary_and_a_usable_id(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    let (_, form) = last_task_panel(&ws, cx);
    click(cx, "task-create");
    let error = cx.read(|cx| form.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("summary"));
    assert!(cx.debug_bounds("task-error").is_some());

    click(cx, "task-summary");
    cx.simulate_input("Fix login");
    click(cx, "task-id");
    cx.simulate_input("has space");
    click(cx, "task-create");
    let error = cx.read(|cx| form.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("can't be used"));
    assert!(cx.read(|cx| ws.read(cx).tasks().is_empty()));
    assert!(cx.read(|cx| form.read(cx).task().is_none()));
}

// Runs git in `dir`, failing the test if it fails.
fn git(dir: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=plex", "-c", "user.email=plex@test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?} failed: {output:?}");
}

// Runs `cx` until `done` holds, for what file watchers bring in.
fn wait_for(
    cx: &mut VisualTestContext,
    what: &str,
    mut done: impl FnMut(&mut VisualTestContext) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(cx) {
        assert!(Instant::now() < deadline, "{what}");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }
}

#[gpui::test]
fn lead_shows_its_subagents_and_resumes_after_closing(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    // Repo `a` with a worktree where Claude Code puts a subagent's.
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    git(
        &a,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "worktree-agent-ab12",
            ".claude/worktrees/agent-ab12",
        ],
    );
    let worktree = a
        .join(".claude/worktrees/agent-ab12")
        .canonicalize()
        .unwrap();
    let projects = tmp.0.join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    ws.update(cx, |ws, cx| ws.set_claude_projects(projects.clone(), cx));
    cx.run_until_parked();

    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Fix login");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let task_lead = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).tasks()[0].lead);
    assert_eq!(task_lead(cx), Some(session));

    // The lead's hooks report a subagent working in that worktree: listed under the lead with
    // what it was asked to do (from Claude Code's meta file), its worktree gets its status.
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let transcript = projects.join("p").join(format!("{session}.jsonl"));
    let subagents = transcript.with_extension("").join("subagents");
    std::fs::create_dir_all(&subagents).unwrap();
    let meta = r#"{"agentType":"general-purpose","description":"Fix the login form"}"#;
    std::fs::write(subagents.join("agent-ab12.meta.json"), meta).unwrap();
    let hook = |event: &str, extra: &str| {
        let input = format!(
            r#"{{"session_id":"{session}","hook_event_name":"{event}",
            "transcript_path":"{}"{extra}}}"#,
            transcript.display()
        );
        plex::agent_hook::handle(&input, &events).unwrap();
    };
    let sub = r#","agent_id":"ab12","agent_type":"general-purpose""#;
    hook("SubagentStart", sub);
    let status = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).subagent_status(&worktree));
    wait_for(cx, "subagent not shown", |cx| status(cx).is_some());
    assert_eq!(status(cx), Some(plex::agent_hook::Status::Working));
    let shown = cx.read(|cx| ws.read(cx).subagents(lead).to_vec());
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].0, "ab12");
    assert_eq!(
        shown[0].1.description.as_deref(),
        Some("Fix the login form")
    );
    assert!(cx.debug_bounds("sidebar-subagent-1-ab12").is_some());
    assert!(cx.debug_bounds("sidebar-subagent-status-1-ab12").is_some());
    assert!(
        cx.debug_bounds("sidebar-worktree-status-1-worktree-agent-ab12")
            .is_some()
    );

    // Done, and gone with the lead's next prompt.
    hook("SubagentStop", sub);
    wait_for(cx, "subagent not done", |cx| {
        status(cx) == Some(plex::agent_hook::Status::Done)
    });
    hook("UserPromptSubmit", "");
    wait_for(cx, "finished subagent not cleared", |cx| {
        status(cx).is_none()
    });
    assert!(cx.read(|cx| ws.read(cx).subagents(lead).is_empty()));

    // After `/clear` the lead is in another session: that's the one to resume.
    let cleared = uuid::Uuid::new_v4();
    let input = format!(r#"{{"session_id":"{cleared}","hook_event_name":"SessionStart"}}"#);
    plex::agent_hook::handle(&input, &events).unwrap();
    wait_for(cx, "new session not followed", |cx| {
        task_lead(cx) == Some(cleared)
    });

    // Closed, "Lead" resumes that session in the task's folder, without the first message.
    let dir = cx
        .read(|cx| ws.read(cx).task_dir(&ws.read(cx).tasks()[0].id))
        .unwrap();
    std::fs::write(projects.join("p").join(format!("{cleared}.jsonl")), "{}\n").unwrap();
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(lead, window, cx));
    close_agent_panel(&ws, cx);
    let id = cx.read(|cx| ws.read(cx).tasks()[0].id.clone());
    ws.update_in(cx, |ws, window, cx| ws.open_lead(&id, window, cx));
    cx.run_until_parked();
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], dir.to_str().unwrap());
    assert_eq!(lines[2..4], ["--resume".to_string(), cleared.to_string()]);
    assert!(!lines.iter().any(|line| line.contains("Start on the task")));

    // Without a session Claude Code saved, it starts a new one, told to start on the task.
    std::fs::remove_file(projects.join("p").join(format!("{cleared}.jsonl"))).unwrap();
    let resumed = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(resumed, window, cx));
    close_agent_panel(&ws, cx);
    ws.update_in(cx, |ws, window, cx| ws.open_lead(&id, window, cx));
    cx.run_until_parked();
    let lines = claude_started(&started, cx);
    assert_eq!(lines[2], "--session-id");
    assert_eq!(lines[4], "Start on the task described in CLAUDE.md.");
    let fresh = uuid::Uuid::parse_str(&lines[3]).unwrap();
    assert_eq!(task_lead(cx), Some(fresh));
}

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

#[gpui::test]
fn lead_proposes_a_plan_and_the_user_starts_its_agents(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    // `a` is a git repo; `b` isn't, so an agent there can't get a worktree.
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();

    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    // The lead gets Plex's MCP server for its task, its tools allowed.
    let config = lines
        .iter()
        .find_map(|line| line.strip_prefix("--mcp-config="))
        .expect("no MCP config");
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    assert_eq!(
        config["mcpServers"]["plex"]["args"],
        serde_json::json!(["--mcp"])
    );
    assert_eq!(
        config["mcpServers"]["plex"]["env"]["PLEX_TASK"],
        dir.to_str().unwrap()
    );
    let tools = "--allowedTools=mcp__plex__propose_plan,mcp__plex__withdraw_plan,\
        mcp__plex__message_agent,mcp__plex__propose_walkthrough,mcp__plex__task_status,\
        mcp__plex__write_summary,mcp__plex__report_progress,mcp__plex__notify_user,\
        mcp__plex__propagate_stack";
    assert!(lines.contains(&tools.to_string()), "{lines:?}");
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("`propose_plan`"), "{claude_md}");
    assert!(claude_md.contains("`write_summary`"), "{claude_md}");
    assert!(claude_md.contains("bullet points"), "{claude_md}");
    assert!(claude_md.contains("`notify_user`"), "{claude_md}");
    assert!(claude_md.contains("`propose_walkthrough`"), "{claude_md}");

    // What its MCP server does when the lead calls `propose_plan`: the plan shows in the panel.
    let propose = |agents: serde_json::Value| {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "propose_plan", "arguments": {"agents": agents, "note": "Two parts"}},
        });
        plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap()
    };
    // The lead's tool call with `arguments`; the server's answer.
    let lead_calls = |name: &str, arguments: serde_json::Value| {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": name, "arguments": arguments},
        });
        plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap()
    };
    propose(serde_json::json!([
        {"repo": "a", "name": "api", "prompt": "Add the endpoint\nwith tests"},
        {"repo": "b", "name": "ui", "prompt": "Add the toggle"},
        {"repo": "elsewhere", "name": "docs", "prompt": "Write it up"},
    ]));
    let (_, view) = last_task_panel(&ws, cx);
    let plan = |cx: &mut VisualTestContext| {
        cx.read(|cx| view.read(cx).task().and_then(|task| task.plan.clone()))
    };
    wait_for(cx, "plan not shown", |cx| plan(cx).is_some());
    assert_eq!(plan(cx).unwrap().note, "Two parts");
    assert!(cx.debug_bounds("task-plan").is_some());
    assert!(!dir.join("plan.json").exists());

    // A repo that isn't the workspace's: nothing starts, the panel says why.
    click(cx, "task-plan-start");
    let error = cx.read(|cx| view.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("elsewhere"));
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].agents.is_empty()));

    // Without it, `api` starts in a worktree of its own, told to read its brief; `ui` can't.
    click(cx, "task-plan-remove-2");
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let worktree = a
        .join(".claude/worktrees/PROJ-1-api")
        .canonicalize()
        .unwrap();
    assert_eq!(lines[0], worktree.to_str().unwrap());
    let brief = dir.join("agents/api.md");
    assert_eq!(
        lines[4],
        format!("Read {} and do the work it describes.", brief.display())
    );
    assert!(lines.contains(&format!("--add-dir={}", dir.display())));
    // It gets Plex's MCP server too, to write its summary as agent `api`.
    let config = lines
        .iter()
        .find_map(|line| line.strip_prefix("--mcp-config="))
        .expect("no MCP config for the agent");
    let config: serde_json::Value = serde_json::from_str(config).unwrap();
    assert_eq!(
        config["mcpServers"]["plex"]["env"],
        serde_json::json!({"PLEX_TASK": dir.to_str().unwrap(), "PLEX_AGENT": "api"})
    );
    let tools = "--allowedTools=mcp__plex__write_summary,mcp__plex__report_progress";
    assert!(lines.contains(&tools.to_string()), "{lines:?}");
    let brief = std::fs::read_to_string(&brief).unwrap();
    assert!(brief.contains("Add the endpoint\nwith tests"), "{brief}");
    assert!(brief.contains("`write_summary`"), "{brief}");
    assert!(brief.contains("bullet points"), "{brief}");
    assert!(
        brief.contains("- ui: repo b, branch `PROJ-1/ui`"),
        "{brief}"
    );
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(task.plan, None);
    assert_eq!(task.agents.len(), 1);
    assert_eq!(task.agents[0].name, "api");
    assert_eq!(task.agents[0].branch, "PROJ-1/api");
    assert_eq!(task.agents[0].worktree, worktree);
    // Its panel is titled "Dev", as the lead's is "Lead".
    let titles: Vec<String> = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels()
            .iter()
            .filter(|panel| panel.dir == worktree)
            .map(|panel| panel.title.to_string())
            .collect()
    });
    assert_eq!(titles, ["Dev"]);
    let errors = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Error));
    assert_eq!(errors, 1);

    // The lead is told (typed into its terminal), and `task_status` has the agent.
    wait_for(cx, "lead not told", |cx| {
        terminal_lines(&ws, lead, cx)
            .iter()
            .any(|line| line.contains("the user started these agents"))
    });
    wait_for(cx, "no status for the lead", |cx| {
        let _ = cx;
        dir.join("status.json").exists()
    });
    let status: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("status.json")).unwrap()).unwrap();
    assert_eq!(status["agents"][0]["name"], "api");
    assert_eq!(status["agents"][0]["status"], "started");

    // A name twice in one plan, or a started agent's name in another repo: nothing starts.
    propose(serde_json::json!([
        {"repo": "a", "name": "web", "prompt": "One"},
        {"repo": "a", "name": "web", "prompt": "Two"},
    ]));
    wait_for(cx, "plan not shown", |cx| plan(cx).is_some());
    click(cx, "task-plan-start");
    let error = cx.read(|cx| view.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("web is in the plan twice"));
    // The lead can't propose a started agent again (it's sent follow-ups instead), but the
    // plan's names can still be edited to one: written as such a plan.
    let refused = propose(serde_json::json!([{"repo": "b", "name": "api", "prompt": "Again"}]));
    assert!(refused.contains("message_agent"), "{refused}");
    let plan_json =
        serde_json::json!({"agents": [{"repo": "b", "name": "api", "prompt": "Again"}]});
    std::fs::write(dir.join("plan.json"), plan_json.to_string()).unwrap();
    wait_for(cx, "plan not replaced", |cx| {
        plan(cx).is_some_and(|plan| plan.agents.len() == 1)
    });
    click(cx, "task-plan-start");
    let error = cx.read(|cx| view.read(cx).error().map(String::from));
    assert!(
        error
            .unwrap()
            .contains("Agent api already works in repo a; pick another name for an agent in b.")
    );
    assert_eq!(cx.read(|cx| ws.read(cx).tasks()[0].agents.len()), 1);

    // A plan for a new agent waits for review; the lead withdraws it when told to drop it.
    propose(serde_json::json!([{"repo": "a", "name": "web", "prompt": "Add the page"}]));
    wait_for(cx, "web plan not shown", |cx| {
        plan(cx).is_some_and(|plan| plan.agents[0].name == "web")
    });
    lead_calls("withdraw_plan", serde_json::json!({}));
    wait_for(cx, "plan not withdrawn", |cx| plan(cx).is_none());

    // Follow-up work for `api` goes straight to it, no plan to review: typed into its open
    // Claude, in its same worktree and branch, and shown under it.
    propose(serde_json::json!([{"repo": "a", "name": "web", "prompt": "Add the page"}]));
    wait_for(cx, "web plan not shown", |cx| plan(cx).is_some());
    let api_panel = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels().iter().find(|p| p.dir == worktree).unwrap().id
    });
    let sent = lead_calls(
        "message_agent",
        serde_json::json!({"agent": "api", "message": "Rename the endpoint"}),
    );
    assert!(!sent.contains("isError"), "{sent}");
    let follow_up = dir.join("agents/api/follow-up-1.md");
    wait_for(cx, "follow-up not written", |_| follow_up.exists());
    let text = std::fs::read_to_string(&follow_up).unwrap();
    assert!(text.contains("follow-up changes"), "{text}");
    assert!(text.contains("Rename the endpoint"), "{text}");
    // Its first brief is kept.
    let first = std::fs::read_to_string(dir.join("agents/api.md")).unwrap();
    assert!(first.contains("Add the endpoint"), "{first}");
    wait_for(cx, "follow-up not sent", |cx| {
        // Joined: the long path wraps.
        terminal_lines(&ws, api_panel, cx)
            .iter()
            .map(|line| line.trim_end())
            .collect::<String>()
            .contains("agents/api/follow-up-1.md and do the work")
    });
    wait_for(cx, "lead not told of the follow-up", |cx| {
        // Joined: it wraps.
        terminal_lines(&ws, lead, cx)
            .concat()
            .contains("your message is sent")
    });
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    // The plan under review stays.
    assert!(task.plan.is_some());
    assert_eq!(task.agents[0].last_message, "Rename the endpoint");
    assert_eq!(task.agents[0].worktree, worktree);
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-message-0").is_some());
    // To an agent the task doesn't have: refused.
    let unknown = lead_calls(
        "message_agent",
        serde_json::json!({"agent": "nope", "message": "Hi"}),
    );
    assert!(unknown.contains("no started agent nope"), "{unknown}");

    // Starting the plan: `web` starts, next to `api`.
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let web = a
        .join(".claude/worktrees/PROJ-1-web")
        .canonicalize()
        .unwrap();
    assert_eq!(lines[0], web.to_str().unwrap());
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(task.plan, None);
    let names: Vec<_> = task
        .agents
        .iter()
        .map(|agent| agent.name.as_str())
        .collect();
    assert_eq!(names, ["api", "web"]);
    assert_eq!(task.agents[0].branch, "PROJ-1/api");
    // Its brief names the other agent.
    let brief = std::fs::read_to_string(dir.join("agents/web.md")).unwrap();
    assert!(
        brief.contains("- api: repo a, branch `PROJ-1/api`"),
        "{brief}"
    );

    // With its Claude closed, the next follow-up reopens it in its session, told to read it.
    let session = task.agents[0].session.unwrap();
    // What Claude Code keeps once something was said in it.
    let projects = tmp.0.join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    std::fs::write(projects.join("p").join(format!("{session}.jsonl")), "{}\n").unwrap();
    ws.update(cx, |ws, cx| ws.set_claude_projects(projects.clone(), cx));
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(api_panel, window, cx)
    });
    close_agent_panel(&ws, cx);
    lead_calls(
        "message_agent",
        serde_json::json!({"agent": "api", "message": "And the docs"}),
    );
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], worktree.to_str().unwrap());
    let follow_up = dir.join("agents/api/follow-up-2.md");
    assert!(follow_up.exists());
    assert_eq!(
        lines[4],
        format!("Read {} and do the work it describes.", follow_up.display())
    );
    assert_eq!(lines[2..4], ["--resume".to_string(), session.to_string()]);
    assert_eq!(cx.read(|cx| ws.read(cx).tasks()[0].agents.len()), 2);

    // Its branch shows in the overview, colored as its worktree in the sidebar.
    assert!(cx.debug_bounds("task-agent-branch-0").is_some());

    // Clicking the agent focuses its Claude.
    let agent = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels().iter().find(|p| p.dir == worktree).unwrap().id
    });
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(lead, window, cx));
    click(cx, "task-agent-0");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(agent));

    // The agent's and the lead's summaries (`write_summary`) show on the overview, and are
    // saved with the task.
    let write = |scope: Scope, summary: &str| {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": "write_summary", "arguments": {"summary": summary}},
        });
        plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    };
    write(
        Scope::Agent(dir.clone(), "api".into()),
        "Added the endpoint",
    );
    write(Scope::Task(dir.clone()), "Dark mode is in");
    let saved = |cx: &mut VisualTestContext| {
        let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
        (task.work_summary, task.agents[0].work_summary.clone())
    };
    wait_for(cx, "summaries not shown", |cx| {
        saved(cx) == ("Dark mode is in".into(), "Added the endpoint".into())
    });
    let shown = cx.read(|cx| view.read(cx).task().unwrap().work_summary.clone());
    assert_eq!(shown, "Dark mode is in");
    assert!(cx.debug_bounds("task-work-summary").is_some());
    assert!(cx.debug_bounds("task-agent-summary-0").is_some());
    // The lead reads the agent's summary with `task_status` (Plex took its file).
    let status = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "task_status", "arguments": {}},
    })
    .to_string();
    wait_for(cx, "summary not in task_status", |_| {
        let response = plex::task_mcp::respond(&status, &Scope::Task(dir.clone())).unwrap();
        response.contains("Added the endpoint")
    });
}

#[gpui::test]
fn task_view_shows_what_agents_are_doing(cx: &mut TestAppContext) {
    use plex::agent_hook::Status;
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lead_session = claude_started(&started, cx)[3].clone();
    let (_, view) = last_task_panel(&ws, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = |scope: Scope, tool: &str, arguments: serde_json::Value| {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": 1, "method": "tools/call",
            "params": {"name": tool, "arguments": arguments},
        });
        plex::task_mcp::respond(&call.to_string(), &scope).unwrap();
    };
    let agents = tmp.0.join("agents");
    let hook = |session: &str, event: &str, extra: String| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"{extra}}}"#);
        let session = uuid::Uuid::parse_str(session).unwrap();
        plex::agent_hook::handle(&input, &plex::agent_hook::events_file(&agents, session)).unwrap();
    };
    let tool = |name: &str, cwd: &Path, input: serde_json::Value| {
        format!(
            r#","tool_name":"{name}","cwd":"{}","tool_input":{input}"#,
            cwd.display()
        )
    };
    let live = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let (agents, lead) = view.read(cx).live();
            (agents.to_vec(), lead.clone())
        })
    };

    // The lead reads a file: its line says so.
    let read = tool(
        "Read",
        &dir,
        serde_json::json!({"file_path": dir.join("CLAUDE.md")}),
    );
    hook(&lead_session, "PreToolUse", read);
    wait_for(cx, "lead's line not shown", |cx| {
        live(cx).1.line.as_deref() == Some("Reading CLAUDE.md")
    });
    assert!(cx.debug_bounds("task-lead-activity").is_some());
    // A spinner before it shows it's still working.
    assert!(cx.debug_bounds("task-lead-spinner").is_some());

    call(
        Scope::Task(dir.clone()),
        "propose_plan",
        serde_json::json!({"agents": [{"repo": "a", "name": "api", "prompt": "Add it"}]}),
    );
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().unwrap().plan.is_some())
    });
    click(cx, "task-plan-start");
    let session = claude_started(&started, cx)[3].clone();
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());

    // The agent edits a file; its summary from an earlier turn waits until it's done.
    hook(&session, "UserPromptSubmit", String::new());
    let edit = tool(
        "Edit",
        &worktree,
        serde_json::json!({"file_path": worktree.join("src/x.rs")}),
    );
    hook(&session, "PreToolUse", edit.clone());
    // Its line first: a summary drawn even once keeps its debug bounds.
    wait_for(cx, "agent's line not shown", |cx| {
        live(cx).0[0].line.as_deref() == Some("Editing src/x.rs")
    });
    call(
        Scope::Agent(dir.clone(), "api".into()),
        "write_summary",
        serde_json::json!({"summary": "Added the endpoint"}),
    );
    wait_for(cx, "summary not taken", |cx| {
        let summary = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].work_summary.clone());
        live(cx).0[0].line.as_deref() == Some("Editing src/x.rs") && !summary.is_empty()
    });
    assert!(cx.debug_bounds("task-agent-activity-0").is_some());
    assert!(cx.debug_bounds("task-agent-spinner-0").is_some());
    assert!(cx.debug_bounds("task-agent-summary-0").is_none());
    assert_eq!(live(cx).0[0].detail, None);

    // Its todo list's current item says what it works on; the tool it runs is detail.
    let todos = serde_json::json!({"todos": [
        {"content": "Add the endpoint", "status": "completed", "activeForm": "Adding the endpoint"},
        {"content": "Add tests", "status": "in_progress", "activeForm": "Adding the tests"},
    ]});
    hook(&session, "PreToolUse", tool("TodoWrite", &worktree, todos));
    hook(&session, "PreToolUse", edit);
    wait_for(cx, "todo not shown", |cx| {
        let agent = &live(cx).0[0];
        agent.line.as_deref() == Some("Adding the tests (1/2 done)")
            && agent.detail.as_deref() == Some("Editing src/x.rs")
    });
    assert!(cx.debug_bounds("task-agent-detail-0").is_some());

    // A progress note it writes says more still.
    call(
        Scope::Agent(dir.clone(), "api".into()),
        "report_progress",
        serde_json::json!({"note": "Adding the endpoint's tests"}),
    );
    wait_for(cx, "note not shown", |cx| {
        live(cx).0[0].line.as_deref() == Some("Adding the endpoint's tests")
    });
    assert_eq!(live(cx).0[0].detail.as_deref(), Some("Editing src/x.rs"));

    // Waiting for a permission: "Needs you", with a button to its Claude.
    hook(&session, "PermissionRequest", String::new());
    wait_for(cx, "not needing you", |cx| {
        live(cx).0[0].status == Some(Status::NeedsPermission)
    });
    assert!(cx.debug_bounds("task-agent-needs-you-0").is_some());
    let agent = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels().iter().find(|p| p.dir == worktree).unwrap().id
    });
    let lead = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels()
            .iter()
            .find(|p| p.dir == dir && p.kind == PanelType::Claude)
            .unwrap()
            .id
    });
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(lead, window, cx));
    click(cx, "task-agent-open-0");
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(agent));

    // Done: its summary instead of a line.
    hook(&session, "Stop", String::new());
    wait_for(cx, "not done", |cx| {
        live(cx).0[0].status == Some(Status::Done)
    });
    assert_eq!(live(cx).0[0].line, None);
    assert!(cx.debug_bounds("task-agent-summary-0").is_some());
}

#[gpui::test]
fn task_view_answers_questions_and_permissions_in_place(cx: &mut TestAppContext) {
    use plex::agent_hook::Status;
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lead_session = claude_started(&started, cx)[3].clone();
    let (_, view) = last_task_panel(&ws, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add it"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().unwrap().plan.is_some())
    });
    click(cx, "task-plan-start");
    let session = claude_started(&started, cx)[3].clone();
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    let agents = tmp.0.join("agents");
    let hook = |session: &str, event: &str, extra: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"{extra}}}"#);
        let session = uuid::Uuid::parse_str(session).unwrap();
        plex::agent_hook::handle(&input, &plex::agent_hook::events_file(&agents, session)).unwrap();
    };
    let live = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let (agents, lead) = view.read(cx).live();
            (agents.to_vec(), lead.clone())
        })
    };
    let panel_in = |dir: &Path, cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let ws = ws.read(cx);
            let panels = ws.panels().iter();
            panels
                .filter(|p| p.dir == dir && p.kind == PanelType::Claude)
                .map(|p| p.id)
                .next()
                .unwrap()
        })
    };
    let (agent, lead) = (panel_in(&worktree, cx), panel_in(&dir, cx));

    // The agent asks a question: shown under its row with its options and a box for a free
    // answer, next to the button opening its Claude.
    let ask = r#","tool_name":"AskUserQuestion","tool_input":{"questions":[{"question":
        "Which color?","header":"Color","multiSelect":false,"options":[{"label":"Red",
        "description":"Warm"},{"label":"Blue","description":"Cool"}]}]}"#;
    hook(&session, "PreToolUse", ask);
    hook(&session, "PermissionRequest", "");
    wait_for(cx, "question not shown", |cx| {
        let agent = &live(cx).0[0];
        agent.status == Some(Status::NeedsPermission) && agent.questions.len() == 1
    });
    for selector in [
        "task-agent-needs-you-0",
        "task-agent-open-0",
        "task-agent-question-0-0",
        "task-agent-option-0-0",
        "task-agent-option-1-0",
        "task-agent-answer-input-0",
    ] {
        assert!(cx.debug_bounds(selector).is_some(), "{selector}");
    }
    // Not the Allow / Deny of a permission prompt.
    assert!(cx.debug_bounds("task-agent-allow-0").is_none());

    // An option is its number typed into its Claude; a free answer is the number of "Type
    // something." (after the options), the text, then Enter. The stand-in's terminal echoes
    // what it gets.
    click(cx, "task-agent-option-1-0");
    click(cx, "task-agent-answer-input-0");
    cx.simulate_input("Teal");
    cx.simulate_keystrokes("enter");
    cx.executor().advance_clock(Duration::from_millis(400));
    wait_for(cx, "answers not typed", |cx| {
        shows(&ws, agent, "23Teal", cx)
    });
    assert!(!shows(&ws, lead, "23Teal", cx));

    // Answered: working again, the question gone.
    hook(&session, "PostToolUse", "");
    wait_for(cx, "question still shown", |cx| {
        let agent = &live(cx).0[0];
        agent.status == Some(Status::Working) && agent.questions.is_empty()
    });

    // The lead asks for a permission: Allow types 1 (its "Yes"), Deny Esc.
    let bash = r#","tool_name":"Bash","tool_input":{"command":"rm -r build"}"#;
    hook(&lead_session, "PreToolUse", bash);
    hook(&lead_session, "PermissionRequest", "");
    wait_for(cx, "lead not needing you", |cx| {
        live(cx).1.status == Some(Status::NeedsPermission)
    });
    assert!(cx.debug_bounds("task-lead-activity").is_some());
    assert!(cx.debug_bounds("task-lead-option-0").is_none());
    click(cx, "task-lead-allow");
    click(cx, "task-lead-deny");
    wait_for(cx, "permission answers not typed", |cx| {
        shows(&ws, lead, "1^[", cx)
    });
    assert!(!shows(&ws, agent, "1^[", cx));
}

#[gpui::test]
fn task_diff_has_a_section_per_agent(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();

    // Two agents in `a`, started from the lead's plan.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "a", "name": "ui", "prompt": "Add the toggle"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (_, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    wait_for(cx, "agents not started", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[0].agents.len() == 2)
    });
    let api = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    std::fs::write(api.join("api.txt"), "endpoint\n").unwrap();
    // An agent opened over the task panel (`POPUP_AT_PANELS`), which it would cover.
    ws.update_in(cx, |ws, window, cx| {
        if let Some(id) = ws.popup() {
            ws.hide_panel(id, window, cx)
        }
    });

    // "Diff" opens the task's diff: a section per agent, the first one open, each its
    // worktree's branch changes.
    click(cx, "task-open-diff");
    let (panel, diff) = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        (
            panel.id,
            panel.view.clone().downcast::<TaskDiffView>().unwrap(),
        )
    });
    let sections = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let sections = diff.read(cx).sections();
            let shown = sections.iter().map(|section| {
                let view = section.diff.read(cx);
                (
                    section.name.clone(),
                    section.open,
                    view.repo().clone(),
                    view.mode(),
                )
            });
            shown.collect::<Vec<_>>()
        })
    };
    let ui = cx.read(|cx| ws.read(cx).tasks()[0].agents[1].worktree.clone());
    assert_eq!(
        sections(cx),
        [
            ("api".to_string(), true, api.clone(), DiffMode::Branch),
            ("ui".to_string(), false, ui.clone(), DiffMode::Branch),
        ]
    );
    let first = cx.read(|cx| diff.read(cx).sections()[0].diff.clone());
    wait_for(cx, "api's change not shown", |cx| {
        cx.read(|cx| {
            first
                .read(cx)
                .lines()
                .iter()
                .any(|line| line.text.contains("api.txt"))
        })
    });
    // Each heading in its worktree's color, as the sidebar shows it.
    let colors = cx.read(|cx| {
        let sections = diff.read(cx).sections();
        (sections.iter())
            .map(|s| (s.color, ws.read(cx).color_of_worktree(&s.worktree, cx)))
            .collect::<Vec<_>>()
    });
    assert!(
        colors.iter().all(|(shown, worktree)| shown == worktree),
        "{colors:?}"
    );
    assert!(cx.debug_bounds("task-diff-section-1").is_some());
    click(cx, "task-diff-section-1");
    assert!(sections(cx)[1].1);
    // Listed with the task in the sidebar; opening it again focuses it.
    let groups = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert!(groups.tasks[0].panels.contains(&panel));
    let count = cx.read(|cx| ws.read(cx).panels().len());
    ws.update_in(cx, |ws, window, cx| ws.open_task_diff("PROJ-1", window, cx));
    assert_eq!(cx.read(|cx| ws.read(cx).panels().len()), count);

    // Saved, and restored with its sections.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(state.panels.iter().any(|panel| {
        panel.kind
            == PanelKind::TaskDiff {
                task: "PROJ-1".into(),
            }
    }));
    let panels = state
        .panels
        .iter()
        .filter(|panel| !matches!(panel.kind, PanelKind::Claude { .. }))
        .cloned()
        .collect();
    let state = WorkspaceState { panels, ..state };
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let workspaces_dir = tmp.0.join("workspaces");
    let restored = cx.new_window_entity(|window, cx| {
        let mut restored = Workspace::restore(&state, messages, window, cx);
        restored.set_workspaces_dir(workspaces_dir);
        restored
    });
    cx.run_until_parked();
    let restored_diff = cx.read(|cx| {
        let panels = restored.read(cx).panels();
        let panel = panels
            .iter()
            .find(|p| p.kind == PanelType::TaskDiff)
            .unwrap();
        panel.view.clone().downcast::<TaskDiffView>().unwrap()
    });
    assert_eq!(cx.read(|cx| restored_diff.read(cx).sections().len()), 2);
}

// Whether terminal panel `id` of `ws` shows `text` somewhere.
fn shows(ws: &Entity<Workspace>, id: usize, text: &str, cx: &mut VisualTestContext) -> bool {
    terminal_lines(ws, id, cx)
        .iter()
        .any(|line| line.contains(text))
}

#[gpui::test]
fn task_review_sends_each_worktree_to_its_agent_or_all_to_the_lead(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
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
            {"repo": "a", "name": "ui", "prompt": "Add the toggle"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (_, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    wait_for(cx, "agents not started", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[0].agents.len() == 2)
    });
    let agent_panel = |worktree: &Path, cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panels = ws.read(cx).panels();
            let panel = panels
                .iter()
                .find(|p| p.dir == worktree && p.kind == PanelType::Claude);
            panel.unwrap().id
        })
    };
    let worktrees = cx.read(|cx| {
        let agents = &ws.read(cx).tasks()[0].agents;
        agents
            .iter()
            .map(|a| a.worktree.clone())
            .collect::<Vec<_>>()
    });
    let (api, ui) = (
        agent_panel(&worktrees[0], cx),
        agent_panel(&worktrees[1], cx),
    );

    // Lines sent from a section of the task diff go to that worktree's agent; an agent opened
    // over the task panel (`POPUP_AT_PANELS`) would cover it.
    ws.update_in(cx, |ws, window, cx| {
        if let Some(id) = ws.popup() {
            ws.hide_panel(id, window, cx)
        }
    });
    click(cx, "task-open-diff");
    let diff = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        panel.view.clone().downcast::<TaskDiffView>().unwrap()
    });
    let ui_diff = cx.read(|cx| diff.read(cx).sections()[1].diff.clone());
    ui_diff.update(cx, |_, cx| {
        cx.emit(plex::panel::SendText {
            text: "plex-lines-for-ui".into(),
            new_line: false,
        })
    });
    wait_for(cx, "lines not at ui", |cx| {
        shows(&ws, ui, "plex-lines-for-ui", cx)
    });
    assert!(!shows(&ws, api, "plex-lines-for-ui", cx));
    assert!(!shows(&ws, lead, "plex-lines-for-ui", cx));
    // Closed again, to leave the review room.
    let diff_panel = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(diff_panel, window, cx)
    });
    cx.dispatch_action(plex::workspace::ClosePanel);

    // The task review: a section per agent; "Send to agents" sends each its own review.
    view.update(cx, |_, cx| {
        cx.emit(plex::task_view::OpenTaskReview("PROJ-1".into()))
    });
    cx.run_until_parked();
    let review = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        panel.view.clone().downcast::<TaskReviewView>().unwrap()
    });
    let reviews = cx.read(|cx| {
        let sections = review.read(cx).sections();
        sections
            .iter()
            .map(|section| section.review.read(cx).review().clone())
            .collect::<Vec<_>>()
    });
    assert_eq!(reviews.len(), 2);
    // Each heading in its worktree's color.
    let colors = cx.read(|cx| {
        let sections = review.read(cx).sections();
        (sections.iter())
            .map(|s| (s.color, ws.read(cx).color_of_worktree(&s.worktree, cx)))
            .collect::<Vec<_>>()
    });
    assert!(
        colors.iter().all(|(shown, worktree)| shown == worktree),
        "{colors:?}"
    );
    let summarize = |ix: usize, text: &str, cx: &mut VisualTestContext| {
        let text = text.to_string();
        reviews[ix].update(cx, |review, cx| {
            review.summary = text;
            cx.notify();
        });
    };
    summarize(0, "plex-review-for-api", cx);
    click(cx, "task-review-send-agents");
    wait_for(cx, "review not at api", |cx| {
        shows(&ws, api, "plex-review-for-api", cx)
    });
    assert!(!shows(&ws, ui, "plex-review-for-api", cx));
    // Sent comments leave the review, as from a worktree's own review.
    assert!(cx.read(|cx| reviews[0].read(cx).summary.is_empty()));

    // "Send to lead": every section's, in one message, to the lead.
    summarize(0, "plex-lead-api", cx);
    summarize(1, "plex-lead-ui", cx);
    click(cx, "task-review-send-lead");
    wait_for(cx, "review not at the lead", |cx| {
        shows(&ws, lead, "plex-lead-ui", cx) && shows(&ws, lead, "plex-lead-api", cx)
    });
    assert!(shows(&ws, lead, "Review of agent api's work", cx));
    assert!(!shows(&ws, api, "plex-lead-api", cx));
    assert!(cx.read(|cx| reviews[1].read(cx).summary.is_empty()));

    // Saved as the task's review panel.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(state.panels.iter().any(|panel| {
        panel.kind
            == PanelKind::TaskReview {
                task: "PROJ-1".into(),
            }
    }));
}

// Whether repo `dir` has branch `branch`.
fn has_branch(dir: &Path, branch: &str) -> bool {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["branch", "--list", branch])
        .output()
        .unwrap();
    !String::from_utf8_lossy(&output.stdout).trim().is_empty()
}

#[gpui::test]
fn finishing_a_task_removes_its_worktrees_and_deleting_it_its_folder(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "a", "name": "ui", "prompt": "Add the toggle"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (task_panel, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    wait_for(cx, "agents not started", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[0].agents.len() == 2)
    });
    let (api, ui) = cx.read(|cx| {
        let agents = &ws.read(cx).tasks()[0].agents;
        (agents[0].worktree.clone(), agents[1].worktree.clone())
    });
    // Its worktrees get different colors, and are highlighted while the task's sidebar row is
    // hovered.
    let color =
        |dir: &Path, cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).worktree_color(dir, cx));
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    wait_for(cx, "worktrees not listed", |cx| {
        cx.run_until_parked();
        color(&api, cx).is_some() && color(&ui, cx).is_some()
    });
    assert_ne!(color(&api, cx), color(&ui, cx));
    let row = cx.debug_bounds("sidebar-task-1-PROJ-1").unwrap().center();
    cx.simulate_mouse_move(row, None, Modifiers::none());
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("sidebar-worktree-1-PROJ-1/api-highlighted")
            .is_some()
    );
    assert!(
        cx.debug_bounds("sidebar-worktree-1-PROJ-1/ui-highlighted")
            .is_some()
    );

    // `api` has an uncommitted change, `ui` a commit only on its branch.
    std::fs::write(api.join("api.txt"), "endpoint\n").unwrap();
    std::fs::write(ui.join("ui.txt"), "toggle\n").unwrap();
    git(&ui, &["add", "ui.txt"]);
    git(&ui, &["commit", "-q", "-m", "toggle"]);
    view.update(cx, |_, cx| {
        cx.emit(plex::task_view::OpenTaskDiff("PROJ-1".into()))
    });
    cx.run_until_parked();

    // The confirm shows what each worktree would lose.
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-menu");
    click(cx, "task-finish");
    wait_for(cx, "losses not checked", |cx| {
        cx.read(|cx| {
            view.read(cx)
                .finishing()
                .is_some_and(|rows| !rows.is_empty())
        })
    });
    let rows = cx.read(|cx| view.read(cx).finishing().unwrap().to_vec());
    assert_eq!(rows[0].name, "api");
    assert_eq!(rows[0].loss.as_ref().unwrap().changes, 1);
    assert_eq!(rows[1].loss.as_ref().unwrap().unique_commits, 1);
    assert!(cx.debug_bounds("task-finish-row-1").is_some());

    // Finished with the branches: worktrees and branches gone, the task's other panels closed,
    // its own panel stays, showing it's done.
    click(cx, "task-finish-delete-branches");
    click(cx, "task-finish-confirm");
    wait_for(cx, "worktrees not removed", |cx| {
        let _ = cx;
        !api.exists() && !ui.exists()
    });
    wait_for(cx, "branches not deleted", |cx| {
        cx.run_until_parked();
        !has_branch(&a, "PROJ-1/api") && !has_branch(&a, "PROJ-1/ui")
    });
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert!(task.done);
    // Still listed under Tasks while its panel is open, closed for good (no longer active).
    let listed =
        |cx: &mut VisualTestContext| cx.read(|cx| task_groups(&ws.read(cx).sidebar_groups()));
    assert_eq!(listed(cx), [("PROJ-1".to_string(), vec![task_panel])]);
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, format!("panel-close-{task_panel}").leak());
    assert!(listed(cx).is_empty());
    assert!(cx.read(|cx| ws.read(cx).panel(task_panel).is_none()));
    // Opened again, for the delete below.
    ws.update_in(cx, |ws, window, cx| ws.open_task("PROJ-1", window, cx));
    cx.run_until_parked();
    let kinds: Vec<PanelType> = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        panels.iter().map(|panel| panel.kind).collect()
    });
    assert_eq!(kinds, [PanelType::Task]);
    assert!(cx.read(|cx| view.read(cx).task().unwrap().done));
    click(cx, "task-menu");
    assert!(cx.debug_bounds("task-delete").is_some());
    // Saved done.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert!(state.tasks[0].done);

    // Deleted after asking: gone with its panel and folder.
    click(cx, "task-delete");
    cx.simulate_prompt_answer("Delete");
    cx.run_until_parked();
    assert!(cx.read(|cx| ws.read(cx).tasks().is_empty()));
    assert!(cx.read(|cx| ws.read(cx).panels().is_empty()));
    wait_for(cx, "folder not deleted", |cx| {
        let _ = cx;
        !dir.exists()
    });
}

#[gpui::test]
fn finishing_keeps_branches_unless_asked(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Fix login");
    click(cx, "task-id");
    cx.simulate_input("PROJ-2");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-2")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Fix it"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (_, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    wait_for(cx, "agent not started", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[0].agents.len() == 1)
    });
    let api = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    view.update(cx, |view, cx| view.start_finish(cx));
    wait_for(cx, "losses not checked", |cx| {
        cx.read(|cx| {
            view.read(cx)
                .finishing()
                .is_some_and(|rows| !rows.is_empty())
        })
    });
    view.update(cx, |view, cx| view.finish(cx));
    wait_for(cx, "worktree not removed", |cx| {
        cx.run_until_parked();
        !api.exists()
    });
    assert!(has_branch(&a, "PROJ-2/api"));
}

#[gpui::test]
fn closed_agents_come_back_in_their_session(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    let projects = tmp.0.join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    ws.update(cx, |ws, cx| {
        ws.set_claude_projects(projects.clone(), cx);
        ws.refresh_worktrees(cx)
    });
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (task_panel, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let agent = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].clone());
    assert_eq!(agent.session, Some(session));
    // What Claude Code keeps once something was said in it.
    std::fs::write(projects.join("p").join(format!("{session}.jsonl")), "{}\n").unwrap();
    let close_agent = |cx: &mut VisualTestContext| {
        let panel = cx.read(|cx| {
            let panels = ws.read(cx).panels();
            panels
                .iter()
                .find(|p| p.dir == agent.worktree)
                .map(|p| p.id)
        });
        let panel = panel.expect("agent not open");
        ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(panel, window, cx));
        close_agent_panel(&ws, cx);
    };

    // Closed, then clicked in the overview: resumed in its worktree.
    close_agent(cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0");
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], agent.worktree.to_str().unwrap());
    assert_eq!(lines[2..4], ["--resume".to_string(), session.to_string()]);

    // With it open, "Open: Claude" in its worktree starts another one; closed, it resumes.
    let worktree = agent.worktree.clone();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_new_panel(PanelType::Claude, worktree.clone(), window, cx)
    });
    let lines = claude_started(&started, cx);
    assert_eq!(lines[2], "--session-id");
    assert_ne!(lines[3], session.to_string());
    for _ in 0..2 {
        close_agent(cx);
    }
    let worktree = agent.worktree.clone();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_new_panel(PanelType::Claude, worktree.clone(), window, cx)
    });
    cx.run_until_parked();
    let lines = claude_started(&started, cx);
    assert_eq!(lines[2..4], ["--resume".to_string(), session.to_string()]);

    // Its session gone from Claude Code: the last one saved for its worktree's folder instead
    // (as for agents from before sessions were kept).
    close_agent(cx);
    std::fs::remove_file(projects.join("p").join(format!("{session}.jsonl"))).unwrap();
    let folder: String = agent
        .worktree
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let other = uuid::Uuid::new_v4();
    std::fs::create_dir_all(projects.join(&folder)).unwrap();
    std::fs::write(
        projects.join(&folder).join(format!("{other}.jsonl")),
        "{}\n",
    )
    .unwrap();
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0");
    let lines = claude_started(&started, cx);
    assert_eq!(lines[2..4], ["--resume".to_string(), other.to_string()]);
    assert_eq!(
        cx.read(|cx| ws.read(cx).tasks()[0].agents[0].session),
        Some(other)
    );
}

#[gpui::test]
fn overview_shows_where_the_task_is_and_pauses_it(cx: &mut TestAppContext) {
    use plex::task_view::TaskState;
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    claude_started(&started, cx);
    let (_, view) = last_task_panel(&ws, cx);
    let state = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).state());
    assert_eq!(state(cx), TaskState::Planning);
    assert!(cx.debug_bounds("task-state").is_some());

    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_for(cx, "plan not ready", |cx| state(cx) == TaskState::PlanReady);
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    assert_eq!(state(cx), TaskState::Waiting);

    // The agent's hooks drive it: working, then asking for permission.
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let hook = |event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"}}"#);
        plex::agent_hook::handle(&input, &events).unwrap();
    };
    hook("PostToolUse");
    wait_for(cx, "not working", |cx| state(cx) == TaskState::Working);
    // Its worktree's heading in the sidebar shows it too.
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    let worktree_status =
        |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_agent_status(&worktree));
    assert_eq!(
        worktree_status(cx),
        Some((Some(plex::agent_hook::Status::Working), false))
    );
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    wait_for(cx, "worktree has no status", |cx| {
        cx.debug_bounds("sidebar-worktree-status-1-PROJ-1/api")
            .is_some()
    });
    assert!(cx.debug_bounds("task-agent-status-0").is_some());
    hook("PermissionRequest");
    wait_for(cx, "not needing you", |cx| state(cx) == TaskState::NeedsYou);
    hook("PostToolUse");
    wait_for(cx, "not working again", |cx| {
        state(cx) == TaskState::Working
    });

    // Pause interrupts the working agent (Esc) and shows it paused.
    let agent = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    click(cx, "task-pause");
    assert_eq!(state(cx), TaskState::Paused);
    // The sidebar's task row shows it too.
    let sidebar = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state("PROJ-1"));
    assert_eq!(sidebar(cx), Some(TaskState::Paused));
    assert!(cx.debug_bounds("sidebar-task-state-1-PROJ-1").is_some());
    assert_eq!(worktree_status(cx).map(|(_, paused)| paused), Some(true));
    assert!(
        cx.debug_bounds("sidebar-worktree-status-1-PROJ-1/api-paused")
            .is_some()
    );
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].paused));
    wait_for(cx, "no Esc at the agent", |cx| shows(&ws, agent, "^[", cx));

    // Resume asks it to go on.
    click(cx, "task-resume");
    assert!(!cx.read(|cx| ws.read(cx).tasks()[0].paused));
    assert_eq!(sidebar(cx), Some(TaskState::Working));
    assert_eq!(state(cx), TaskState::Working);
    wait_for(cx, "not asked to go on", |cx| {
        shows(&ws, agent, "Continue where you left off.", cx)
    });
}

// The bell's texts, newest first.
fn notification_texts(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let notifications = ws.read(cx).notifications().read(cx);
        notifications.all().map(|n| n.text.clone()).collect()
    })
}

// Writes hook event `input` (JSON without the session) for Claude session `session`, as
// `plex --hook` does.
fn hook_event(tmp: &TempDir, session: uuid::Uuid, input: &str) {
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let input = format!(r#"{{"session_id":"{session}",{input}}}"#);
    plex::agent_hook::handle(&input, &events).unwrap();
}

#[gpui::test]
fn a_lead_silent_at_startup_needs_you(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead = uuid::Uuid::parse_str(&lines[3]).unwrap();
    cx.dispatch_action(plex::workspace::NewTerminal);
    cx.run_until_parked();
    let state = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state("PROJ-1"));
    let card = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).canvas_lead("PROJ-1"));
    assert!(!card(cx).unwrap().needs_you);

    // Its hooks say nothing: Claude Code asks something before its session starts (e.g.
    // whether to allow imports), so the lead needs you, answered in its Claude.
    cx.executor().advance_clock(plex::workspace::STARTUP_WAIT);
    cx.run_until_parked();
    assert_eq!(state(cx), Some(TaskState::NeedsYou));
    let lead_card = card(cx).unwrap();
    assert!(lead_card.needs_you && lead_card.live.startup);
    assert_eq!(
        lead_card.live.line.as_deref(),
        Some("Asks something before it starts")
    );
    assert_eq!(
        notification_texts(&ws, cx),
        ["PROJ-1 Add dark mode: lead needs you"]
    );

    // Answered: it starts working, not stuck anymore.
    hook_event(&tmp, lead, r#""hook_event_name":"UserPromptSubmit""#);
    wait_for(cx, "lead not working", |cx| {
        state(cx) == Some(TaskState::Working)
    });
    assert!(!card(cx).unwrap().live.startup);
}

#[gpui::test]
fn plan_is_notified_when_proposed_not_after_chatting_with_the_lead(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    // Looking at neither the lead nor the task.
    cx.dispatch_action(plex::workspace::NewTerminal);
    cx.run_until_parked();
    let state = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state("PROJ-1"));

    // A plan: one notification saying what it is.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {
            "agents": [{"repo": "a", "name": "api", "prompt": "Add the endpoint"}],
            "note": "Only the API changes",
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_for(cx, "plan not notified", |cx| {
        !notification_texts(&ws, cx).is_empty()
    });
    assert_eq!(
        notification_texts(&ws, cx),
        ["PROJ-1 Add dark mode: plan ready to review: Only the API changes"]
    );

    // Chatting with the lead while the plan waits: back to "Plan ready", but nothing new.
    hook_event(&tmp, lead, r#""hook_event_name":"UserPromptSubmit""#);
    wait_for(cx, "lead not working", |cx| {
        state(cx) == Some(TaskState::Working)
    });
    hook_event(&tmp, lead, r#""hook_event_name":"Stop""#);
    wait_for(cx, "plan not ready again", |cx| {
        state(cx) == Some(TaskState::PlanReady)
    });
    // The same plan proposed again isn't news either.
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_for(cx, "plan not taken", |_| {
        !dir.join(plex::task_mcp::PLAN_FILE).exists()
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(notification_texts(&ws, cx).len(), 1);

    // A changed one is; still unseen, it replaces the first. Without a note: its agents.
    propose(
        &dir,
        serde_json::json!([
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "b", "name": "docs", "prompt": "Document it"},
        ]),
    );
    wait_for(cx, "changed plan not notified", |cx| {
        notification_texts(&ws, cx)[0].ends_with("agents api, docs")
    });
    assert_eq!(
        notification_texts(&ws, cx),
        ["PROJ-1 Add dark mode: plan ready to review: agents api, docs"]
    );
}

#[gpui::test]
fn dev_finishing_is_not_notified_but_what_the_lead_says_is(cx: &mut TestAppContext) {
    use plex::agent_hook::Status;
    use plex::notifications::Kind;
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    propose(
        &dir,
        serde_json::json!([{"repo": "a", "name": "api", "prompt": "Add the endpoint"}]),
    );
    wait_for(cx, "plan not ready", |cx| {
        cx.read(|cx| ws.read(cx).task_state("PROJ-1")) == Some(TaskState::PlanReady)
    });
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let agent = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    // Looking at neither the agent nor the task.
    cx.dispatch_action(plex::workspace::NewTerminal);
    cx.run_until_parked();
    let before = notification_texts(&ws, cx).len();

    // The agent asks for permission: the entry says for what.
    hook_event(
        &tmp,
        agent,
        r#""hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"cargo test"}"#,
    );
    hook_event(&tmp, agent, r#""hook_event_name":"PermissionRequest""#);
    wait_for(cx, "agent not notified", |cx| {
        notification_texts(&ws, cx).len() == before + 1
    });
    assert_eq!(
        notification_texts(&ws, cx)[0],
        "PROJ-1 Add dark mode: agent `api` · a · PROJ-1/api needs you: Running cargo test"
    );

    // It finishes, which wakes the lead, which goes idle: neither is news.
    hook_event(&tmp, agent, r#""hook_event_name":"PostToolUse""#);
    hook_event(&tmp, agent, r#""hook_event_name":"Stop""#);
    wait_for(cx, "agent not done", |cx| {
        cx.read(|cx| ws.read(cx).task_agent_status(&worktree))
            .and_then(|(status, _)| status)
            == Some(Status::Done)
    });
    hook_event(&tmp, lead, r#""hook_event_name":"UserPromptSubmit""#);
    wait_for(cx, "lead not working", |cx| {
        cx.read(|cx| ws.read(cx).task_state("PROJ-1")) == Some(TaskState::Working)
    });
    hook_event(&tmp, lead, r#""hook_event_name":"Stop""#);
    wait_for(cx, "not waiting", |cx| {
        cx.read(|cx| ws.read(cx).task_state("PROJ-1")) == Some(TaskState::Waiting)
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(notification_texts(&ws, cx).len(), before + 1);

    // The lead says the task is done: that's the one entry, in its words.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "notify_user", "arguments": {
            "kind": "done", "message": "Dark mode is in; PR #3 is open",
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    wait_for(cx, "lead's notice not shown", |cx| {
        notification_texts(&ws, cx).len() == before + 2
    });
    let newest = cx.read(|cx| ws.read(cx).notifications().read(cx).all().next().cloned());
    let newest = newest.unwrap();
    assert_eq!(
        newest.text,
        "PROJ-1 Add dark mode: Dark mode is in; PR #3 is open"
    );
    assert_eq!(newest.kind, Kind::Finished);
    assert_eq!(newest.task.as_deref(), Some("PROJ-1"));
    assert!(!dir.join(plex::task_mcp::NOTICE_FILE).exists());
}

#[gpui::test]
fn lead_is_told_once_its_idle_when_agents_finish(cx: &mut TestAppContext) {
    use plex::agent_hook::Status;
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead_session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (_, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not ready", |cx| {
        cx.read(|cx| view.read(cx).state()) == TaskState::PlanReady
    });
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let agent_session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());

    let agents = tmp.0.join("agents");
    let hook = |session: uuid::Uuid, event: &str| {
        let input = format!(r#"{{"session_id":"{session}","hook_event_name":"{event}"}}"#);
        let events = plex::agent_hook::events_file(&agents, session);
        plex::agent_hook::handle(&input, &events).unwrap();
    };
    let agent_status = |cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).task_agent_status(&worktree))
            .and_then(|(status, _)| status)
    };
    let notes = |cx: &mut VisualTestContext| {
        terminal_lines(&ws, lead, cx)
            .iter()
            .filter(|line| line.contains("Plex: Dev agents of this task finished"))
            .count()
    };

    // The lead is working: the agent's Stop and its summary wait for it.
    hook(lead_session, "PostToolUse");
    wait_for(cx, "lead not working", |cx| {
        cx.read(|cx| view.read(cx).state()) == TaskState::Working
    });
    hook(agent_session, "PostToolUse");
    hook(agent_session, "Stop");
    wait_for(cx, "agent not done", |cx| {
        agent_status(cx) == Some(Status::Done)
    });
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "write_summary", "arguments": {"summary": "Added the endpoint"}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Agent(dir.clone(), "api".into())).unwrap();
    wait_for(cx, "summary not read", |cx| {
        cx.read(|cx| ws.read(cx).tasks()[0].agents[0].work_summary.clone()) == "Added the endpoint"
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(notes(cx), 0);

    // Once the lead is idle, it gets one note with one line for both.
    hook(lead_session, "Stop");
    wait_for(cx, "lead not told", |cx| notes(cx) == 1);
    assert!(shows(
        &ws,
        lead,
        "- api (repo a, branch `PROJ-1/api`) finished",
        cx
    ));
    assert!(shows(&ws, lead, "wrote its summary", cx));
    assert!(shows(&ws, lead, "their summaries are in task_status", cx));

    // An interrupted agent going idle (no Stop) isn't a finish, nor is the idle_prompt that
    // follows a Stop.
    hook(agent_session, "UserPromptSubmit");
    wait_for(cx, "agent not working", |cx| {
        agent_status(cx) == Some(Status::Working)
    });
    let idle = format!(
        r#"{{"session_id":"{agent_session}","hook_event_name":"Notification","notification_type":"idle_prompt"}}"#
    );
    let events = plex::agent_hook::events_file(&agents, agent_session);
    plex::agent_hook::handle(&idle, &events).unwrap();
    wait_for(cx, "agent not idle", |cx| {
        agent_status(cx) == Some(Status::Done)
    });
    cx.executor().advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    assert_eq!(notes(cx), 1);

    // A real finish while the lead is idle is told after the short wait.
    hook(agent_session, "UserPromptSubmit");
    hook(agent_session, "Stop");
    wait_for(cx, "agent not stopped", |cx| {
        cx.executor().advance_clock(Duration::from_secs(3));
        notes(cx) == 2
    });
}

// A workspace with task PROJ-1 started: its lead, and agent `api` in a worktree of repo `a`,
// both with a session Claude Code saved (in `<tmp>/projects`). Returns the workspace, the
// stand-in's `started` file, the task's folder and the lead's and agent's panels.
fn task_with_agent<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    PathBuf,
    PathBuf,
    usize,
    usize,
    &'a mut VisualTestContext,
) {
    let (ws, a, _, started, cx) = workspace_with_repos(tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    let projects = tmp.0.join("projects");
    std::fs::create_dir_all(projects.join("p")).unwrap();
    ws.update(cx, |ws, cx| {
        ws.set_claude_projects(projects.clone(), cx);
        ws.refresh_worktrees(cx)
    });
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    click(cx, "task-start-lead");
    let lines = claude_started(&started, cx);
    let lead_session = lines[3].clone();
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": [
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
        ]}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.clone())).unwrap();
    let (_, view) = last_task_panel(&ws, cx);
    wait_for(cx, "plan not shown", |cx| {
        cx.read(|cx| view.read(cx).task().is_some_and(|task| task.plan.is_some()))
    });
    click(cx, "task-plan-start");
    let lines = claude_started(&started, cx);
    let agent = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    // What Claude Code keeps once something was said in them.
    for session in [&lead_session, &lines[3]] {
        std::fs::write(projects.join("p").join(format!("{session}.jsonl")), "{}\n").unwrap();
    }
    (ws, started, dir, lead, agent, cx)
}

// `ws`'s state restored into a new workspace with the stand-in Claude (writing to `<tmp>/<n>`
// per start, as the lead and agent start at once) and `tmp`'s folders; the args each Claude
// started with, by folder.
fn restore_claudes(
    ws: &Entity<Workspace>,
    tmp: &TempDir,
    state: WorkspaceState,
    cx: &mut VisualTestContext,
) -> Vec<Vec<String>> {
    let starts = tmp.0.join("starts");
    std::fs::create_dir_all(&starts).unwrap();
    let program = tmp.0.join("claude-each");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$PWD\" \"$@\" > \"{0}/$$.tmp\" && mv \"{0}/$$.tmp\" \"{0}/$$\"\n\
        exec sleep 30\n",
        starts.display()
    );
    std::fs::write(&program, script).unwrap();
    std::fs::set_permissions(
        &program,
        std::os::unix::fs::PermissionsExt::from_mode(0o755),
    )
    .unwrap();
    let claudes = state
        .panels
        .iter()
        .filter(|panel| matches!(panel.kind, PanelKind::Claude { .. }))
        .count();
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    // Kept until they started: dropped, it would end their shells.
    let _restored = cx.new_window_entity(|window, cx| {
        let mut restored = Workspace::from_state(&state, messages, cx);
        restored.set_workspaces_dir(tmp.0.join("workspaces"));
        restored.set_claude_program(program.to_str().unwrap().to_string());
        restored.set_agents_dir(tmp.0.join("agents-restored"));
        restored.restore_panels(&state, window, cx);
        restored
    });
    let finished = |starts: &Path| {
        std::fs::read_dir(starts)
            .unwrap()
            .flatten()
            .filter(|entry| entry.path().extension().is_none())
            .count()
    };
    wait_for(cx, "claudes not started", |_| finished(&starts) == claudes);
    let mut lines: Vec<Vec<String>> = std::fs::read_dir(&starts)
        .unwrap()
        .flatten()
        .map(|entry| {
            let text = std::fs::read_to_string(entry.path()).unwrap();
            text.lines().map(String::from).collect()
        })
        .collect();
    lines.sort();
    lines
}

// The Claude panels of `state` resumed, as loading it marks those Claude Code saved.
fn resumed(mut state: WorkspaceState) -> WorkspaceState {
    for panel in &mut state.panels {
        if let PanelKind::Claude { resume, .. } = &mut panel.kind {
            *resume = true;
        }
    }
    state
}

#[gpui::test]
fn restored_lead_and_agents_of_an_active_task_are_told_to_go_on(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, dir, _, _, cx) = task_with_agent(&tmp, cx);
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    let state = resumed(cx.read(|cx| ws.read(cx).snapshot(cx)));
    let started = restore_claudes(&ws, &tmp, state, cx);
    let start_in = |folder: &Path| {
        started
            .iter()
            .find(|lines| lines[0] == folder.to_str().unwrap())
            .unwrap_or_else(|| panic!("nothing started in {}", folder.display()))
    };
    // Each resumed, its message right after the session (the shell attaches to one still
    // running in the background without it).
    let agent = start_in(&worktree);
    assert_eq!(agent[1], "--resume");
    assert!(
        agent[3].starts_with("Plex: your session was interrupted"),
        "{agent:?}"
    );
    assert!(agent[3].contains("continue where you left off"));
    let lead = start_in(&dir);
    assert_eq!(lead[1], "--resume");
    assert!(lead[3].contains("(Plex restarted)"), "{lead:?}");
    assert!(lead[3].contains("in the background): api."), "{lead:?}");
}

#[gpui::test]
fn restored_claudes_of_a_paused_task_are_left_alone(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, _, cx) = task_with_agent(&tmp, cx);
    click(cx, "task-pause");
    let state = resumed(cx.read(|cx| ws.read(cx).snapshot(cx)));
    assert!(state.tasks[0].paused);
    let started = restore_claudes(&ws, &tmp, state, cx);
    assert_eq!(started.len(), 2);
    for lines in started {
        assert_eq!(lines[1], "--resume");
        assert!(lines[3].starts_with("--add-dir"), "{lines:?}");
    }
}

#[gpui::test]
fn lead_is_told_when_its_agent_stops_and_comes_back(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, started, dir, lead, agent, cx) = task_with_agent(&tmp, cx);
    let (task_panel, _) = last_task_panel(&ws, cx);
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());

    // Its panel closed: the lead hears it isn't running.
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(agent, window, cx));
    close_agent_panel(&ws, cx);
    wait_for(cx, "lead not told the agent stopped", |cx| {
        shows(&ws, lead, "agent api stopped", cx)
    });

    // Reopened with no session Claude Code saved: started anew on its brief, and the lead
    // hears it.
    for entry in std::fs::read_dir(tmp.0.join("projects/p")).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0");
    let lines = claude_started(&started, cx);
    assert_eq!(lines[0], worktree.to_str().unwrap());
    assert_eq!(lines[2], "--session-id");
    let brief = dir.join("agents").join("api.md");
    assert_eq!(
        lines[4],
        format!("Read {} and do the work it describes.", brief.display())
    );
    wait_for(cx, "lead not told the agent came back", |cx| {
        shows(&ws, lead, "agent api was reopened", cx)
    });

    // Paused, closing it again isn't news to the lead.
    let reopened = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-pause");
    let told = |cx: &mut VisualTestContext| {
        terminal_lines(&ws, lead, cx)
            .iter()
            .filter(|line| line.contains("agent api stopped"))
            .count()
    };
    let before = told(cx);
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(reopened, window, cx));
    close_agent_panel(&ws, cx);
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    assert_eq!(told(cx), before);
}

// Tab `ix` of `ws`: its panels, sorted.
fn tab_panels(ws: &Entity<Workspace>, ix: usize, cx: &mut VisualTestContext) -> Vec<usize> {
    let mut panels = cx.read(|cx| ws.read(cx).tab_panels(ix));
    panels.sort();
    panels
}

#[gpui::test]
fn open_in_tab_gathers_the_tasks_panels_and_its_new_ones_join_them(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, started, _, lead, agent, cx) = task_with_agent(&tmp, cx);
    let (overview, view) = last_task_panel(&ws, cx);
    // A panel that isn't the task's, and the task's diff, hidden.
    let other = ws.update_in(cx, |ws, window, cx| {
        let root = ws.root().to_path_buf();
        ws.new_terminal_in(root, window, cx);
        ws.panels().last().unwrap().id
    });
    // It pops up over the task's panels (`POPUP_AT_PANELS`); kept in the tab's layout.
    cx.run_until_parked();
    click(cx, "popup-keep");
    let diff = ws
        .update_in(cx, |ws, window, cx| ws.open_task_diff("PROJ-1", window, cx))
        .unwrap();
    ws.update_in(cx, |ws, window, cx| {
        ws.hide_panel(diff, window, cx);
        ws.focus_panel_id(overview, window, cx);
    });
    cx.run_until_parked();

    // Its panels, the hidden one too, move to a new tab named after it, shown; the other stays.
    click(cx, "task-open-in-tab");
    let tabs = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let tabs = ws.read(cx).tabs();
            let tabs = tabs.iter().map(|tab| (tab.name.clone(), tab.task.clone()));
            tabs.collect::<Vec<_>>()
        })
    };
    assert_eq!(
        tabs(cx),
        [
            ("Tab 1".to_string(), None),
            ("Add dark mode".to_string(), Some("PROJ-1".to_string()))
        ]
    );
    assert_eq!(cx.read(|cx| ws.read(cx).active_tab()), 1);
    let mut expected = vec![overview, lead, agent, diff];
    expected.sort();
    assert_eq!(tab_panels(&ws, 1, cx), expected);
    assert_eq!(tab_panels(&ws, 0, cx), [other]);

    // Again, from the first tab (as the sidebar or palette do): the same tab is shown.
    ws.update_in(cx, |ws, window, cx| {
        ws.switch_tab(0, window, cx);
        ws.open_task_in_tab("PROJ-1", window, cx);
    });
    assert_eq!(tabs(cx).len(), 2);
    assert_eq!(cx.read(|cx| ws.read(cx).active_tab()), 1);
    assert_eq!(tab_panels(&ws, 1, cx), expected);

    // Its review, opened from the first tab, opens over the task's tab, shown: it already shows
    // `POPUP_AT_PANELS`, so in the popup.
    ws.update_in(cx, |ws, window, cx| ws.switch_tab(0, window, cx));
    let review = ws
        .update_in(cx, |ws, window, cx| {
            ws.open_task_review("PROJ-1", window, cx)
        })
        .unwrap();
    assert_eq!(cx.read(|cx| ws.read(cx).popup()), Some(review));
    assert_eq!(cx.read(|cx| ws.read(cx).active_tab()), 1);

    // So does an agent started later.
    ws.update_in(cx, |ws, window, cx| ws.switch_tab(0, window, cx));
    view.update(cx, |_, cx| {
        cx.emit(plex::task_view::StartAgents {
            task: "PROJ-1".into(),
            agents: vec![plex::task_mcp::PlanAgent {
                repo: "a".into(),
                name: "ui".into(),
                prompt: "Add the toggle".into(),
            }],
        })
    });
    let lines = claude_started(&started, cx);
    let ui = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws
            .panels()
            .iter()
            .find(|p| p.dir.to_str() == Some(&lines[0]));
        panel.unwrap().id
    });
    assert_eq!(cx.read(|cx| ws.read(cx).popup()), Some(ui));
    assert_eq!(cx.read(|cx| ws.read(cx).active_tab()), 1);
    assert_eq!(tab_panels(&ws, 0, cx), [other]);
    // Kept in the task's tab.
    click(cx, "popup-keep");
    assert_eq!(cx.read(|cx| ws.read(cx).tab_of(ui)), Some(1));

    // The tab's dot shows what its agents do: `api` working.
    assert!(cx.debug_bounds("tab-status-1").is_none());
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(overview, window, cx));
    let session = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].session.unwrap());
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let input = format!(r#"{{"session_id":"{session}","hook_event_name":"UserPromptSubmit"}}"#);
    plex::agent_hook::handle(&input, &events).unwrap();
    wait_for(cx, "agent not working", |cx| {
        cx.read(|cx| ws.read(cx).agent_status(agent)) == Some(plex::agent_hook::Status::Working)
    });
    assert!(cx.debug_bounds("tab-status-1").is_some());
    assert!(cx.debug_bounds("tab-status-0").is_none());
    assert!(cx.read(|cx| ws.read(cx).pulsing()));

    // Saved with the tab, and restored.
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    assert_eq!(state.tabs[1].task.as_deref(), Some("PROJ-1"));
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored = cx.new_window_entity(|window, cx| {
        let mut restored = Workspace::from_state(&state, messages, cx);
        restored.set_workspaces_dir(tmp.0.join("workspaces"));
        restored.set_claude_program("true".into());
        restored.set_agents_dir(tmp.0.join("agents-restored"));
        restored.restore_panels(&state, window, cx);
        restored
    });
    cx.run_until_parked();
    let link = cx.read(|cx| restored.read(cx).tabs()[1].task.clone());
    assert_eq!(link.as_deref(), Some("PROJ-1"));
    assert_eq!(cx.read(|cx| restored.read(cx).task_tab("PROJ-1")), Some(1));

    // Deleting the task offers to close its tab; kept, it's no longer the task's.
    ws.update_in(cx, |ws, window, cx| ws.delete_task("PROJ-1", window, cx));
    cx.run_until_parked();
    cx.simulate_prompt_answer("Keep tab");
    cx.run_until_parked();
    assert_eq!(
        tabs(cx),
        [
            ("Tab 1".to_string(), None),
            ("Add dark mode".to_string(), None)
        ]
    );
}

#[gpui::test]
fn finishing_a_task_can_close_its_tab(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, _, cx) = task_with_agent(&tmp, cx);
    let (_, view) = last_task_panel(&ws, cx);
    // From its sidebar row.
    click(cx, "sidebar-task-open-in-tab-1-PROJ-1");
    assert_eq!(cx.read(|cx| ws.read(cx).task_tab("PROJ-1")), Some(1));
    view.update(cx, |_, cx| {
        cx.emit(plex::task_view::FinishTask {
            task: "PROJ-1".into(),
            delete_branches: false,
        })
    });
    cx.run_until_parked();
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Close tab");
    cx.run_until_parked();
    let names: Vec<String> = cx.read(|cx| {
        let tabs = ws.read(cx).tabs();
        tabs.iter().map(|tab| tab.name.clone()).collect()
    });
    assert_eq!(names, ["Tab 1"]);
    // Its panel stays open, hidden with the tab.
    let (overview, _) = last_task_panel(&ws, cx);
    assert!(cx.read(|cx| ws.read(cx).is_hidden(overview)));
}

// Workspace with a git repo `a` (and plain folder `b`), and to-do task PROJ-1 made in New task's
// form, shown in its panel.
fn todo_task<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    PathBuf,
    PathBuf,
    Entity<TaskView>,
    &'a mut VisualTestContext,
) {
    let (ws, a, _, started, cx) = workspace_with_repos(tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Add dark mode");
    click(cx, "task-id");
    cx.simulate_input("PROJ-1");
    click(cx, "task-create");
    let (_, view) = last_task_panel(&ws, cx);
    (ws, a, started, view, cx)
}

// The lead's MCP server's `propose_plan` with `agents`, as the lead of task folder `dir` calls it.
fn propose(dir: &Path, agents: serde_json::Value) {
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "propose_plan", "arguments": {"agents": agents}},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(dir.to_path_buf())).unwrap();
}

#[gpui::test]
fn run_starts_the_lead_and_its_plans_agents_in_the_background(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, started, view, cx) = todo_task(&tmp, cx);
    let (overview, _) = last_task_panel(&ws, cx);
    let active = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).active_panel());
    assert_eq!(active(cx), Some(overview));

    // Run: the task is started in auto mode and its lead starts, told so in its CLAUDE.md.
    click(cx, "task-run");
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert!(task.auto);
    assert_eq!(task.stage, plex::task::Stage::Started);
    claude_started(&started, cx);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(claude_md.contains("auto mode"), "{claude_md}");
    assert!(claude_md.contains("AskUserQuestion"), "{claude_md}");
    // In the background: its panel is open but hidden, and the overview keeps focus.
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    assert_eq!(
        cx.read(|cx| ws.read(cx).panel(lead).unwrap().kind),
        PanelType::Claude
    );
    assert!(cx.read(|cx| ws.read(cx).is_hidden(lead)));
    assert_eq!(active(cx), Some(overview));
    // It's listed under the task in the sidebar, from where it's shown.
    let groups = cx.read(|cx| ws.read(cx).sidebar_groups());
    assert_eq!(
        task_groups(&groups),
        [("PROJ-1".into(), vec![overview, lead])]
    );

    // A plan it proposes starts its agents without a click, in the background too.
    propose(
        &dir,
        serde_json::json!([{"repo": "a", "name": "api", "prompt": "Add the endpoint"}]),
    );
    let lines = claude_started(&started, cx);
    let worktree = a
        .join(".claude/worktrees/PROJ-1-api")
        .canonicalize()
        .unwrap();
    assert_eq!(lines[0], worktree.to_str().unwrap());
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(task.plan, None);
    assert_eq!(task.agents.len(), 1);
    let agent = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    assert!(cx.read(|cx| ws.read(cx).is_hidden(agent)));
    assert_eq!(active(cx), Some(overview));
    assert!(cx.read(|cx| view.read(cx).error().is_none()));
    // Its brief says to ask the user when it needs a decision.
    let brief = std::fs::read_to_string(dir.join("agents/api.md")).unwrap();
    assert!(brief.contains("AskUserQuestion"), "{brief}");
    // The lead hears they were started automatically.
    wait_for(cx, "lead not told", |cx| {
        terminal_lines(&ws, lead, cx)
            .iter()
            .any(|line| line.contains("automatically"))
    });

    // Clicking the agent on the overview shows it.
    click(cx, "task-agent-0");
    assert!(!cx.read(|cx| ws.read(cx).is_hidden(agent)));
    assert_eq!(active(cx), Some(agent));
}

#[gpui::test]
fn invalid_auto_plan_waits_for_review_and_the_lead_is_told(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, started, view, cx) = todo_task(&tmp, cx);
    click(cx, "task-run");
    claude_started(&started, cx);
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    let dir = cx.read(|cx| ws.read(cx).task_dir("PROJ-1")).unwrap();

    propose(
        &dir,
        serde_json::json!([
            {"repo": "a", "name": "api", "prompt": "Add the endpoint"},
            {"repo": "elsewhere", "name": "docs", "prompt": "Write it up"},
        ]),
    );
    let plan = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).tasks()[0].plan.clone());
    wait_for(cx, "plan not taken", |cx| plan(cx).is_some());
    // Nothing started; the plan stays for the user, the overview says why.
    assert_eq!(plan(cx).unwrap().agents.len(), 2);
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].agents.is_empty()));
    let state = cx.read(|cx| ws.read(cx).task_state("PROJ-1"));
    assert_eq!(state, Some(TaskState::PlanReady));
    let error = cx.read(|cx| view.read(cx).error().map(String::from));
    assert!(error.unwrap().contains("elsewhere"));
    assert!(cx.debug_bounds("task-error").is_some());
    assert!(cx.debug_bounds("task-plan").is_some());
    // The lead is told what's wrong, to propose again.
    wait_for(cx, "lead not told", |cx| {
        terminal_lines(&ws, lead, cx)
            .iter()
            .any(|line| line.contains("your plan didn't start"))
    });
    assert!(!started.exists());
}

#[gpui::test]
fn auto_task_needs_you_when_its_lead_asks_or_waits_without_a_plan(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    // "Create and run" makes the task and runs it.
    click(cx, "sidebar-new-task-1");
    cx.simulate_input("Make it faster");
    click(cx, "task-id");
    cx.simulate_input("T-1");
    click(cx, "task-create-run");
    let lines = claude_started(&started, cx);
    assert!(cx.read(|cx| ws.read(cx).tasks()[0].auto));
    let session = uuid::Uuid::parse_str(&lines[3]).unwrap();
    let state = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state("T-1"));

    // The lead's hooks: working, asking the user a question, answered, then done without a plan.
    let events = plex::agent_hook::events_file(&tmp.0.join("agents"), session);
    let hook = |event: &str, tool: &str| {
        let input = format!(
            r#"{{"session_id":"{session}","hook_event_name":"{event}","tool_name":"{tool}"}}"#
        );
        plex::agent_hook::handle(&input, &events).unwrap();
    };
    hook("UserPromptSubmit", "");
    wait_for(cx, "not working", |cx| {
        state(cx) == Some(TaskState::Working)
    });
    hook("PreToolUse", "AskUserQuestion");
    wait_for(cx, "not needing you", |cx| {
        state(cx) == Some(TaskState::NeedsYou)
    });
    hook("PostToolUse", "AskUserQuestion");
    wait_for(cx, "not working again", |cx| {
        state(cx) == Some(TaskState::Working)
    });
    hook("Stop", "");
    wait_for(cx, "not waiting for you", |cx| {
        state(cx) == Some(TaskState::NeedsYou)
    });
    // The overview, the sidebar's task row and the Tasks panel (under Active) say so.
    let (_, view) = last_task_panel(&ws, cx);
    assert_eq!(cx.read(|cx| view.read(cx).state()), TaskState::NeedsYou);
    assert!(cx.debug_bounds("sidebar-task-state-1-T-1").is_some());
    click(cx, "sidebar-tasks-open-1");
    let list = cx.read(|cx| {
        let panel = ws.read(cx).panels().last().unwrap();
        panel.view.clone().downcast::<TaskListView>().unwrap()
    });
    click(cx, "tasks-filter-active");
    assert_eq!(listed(&list, cx), ["T-1"]);
}

#[gpui::test]
fn tasks_panel_runs_a_todo_task(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, started, _, cx) = todo_task(&tmp, cx);
    click(cx, "sidebar-tasks-open-1");
    click(cx, "tasks-run-PROJ-1");
    claude_started(&started, cx);
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert!(task.auto);
    assert_eq!(task.stage, plex::task::Stage::Started);
    // A task that isn't to do anymore isn't run again.
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    ws.update_in(cx, |ws, window, cx| ws.run_task("PROJ-1", window, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| ws.read(cx).panels().last().unwrap().id), lead);
}

#[gpui::test]
fn run_task_with_a_tab_starts_its_lead_there_unfocused(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, started, _, cx) = todo_task(&tmp, cx);
    let (overview, _) = last_task_panel(&ws, cx);
    click(cx, "task-open-in-tab");
    let tab = cx.read(|cx| ws.read(cx).task_tab("PROJ-1")).unwrap();
    click(cx, "task-run");
    claude_started(&started, cx);
    let lead = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    assert_eq!(cx.read(|cx| ws.read(cx).tab_of(lead)), Some(tab));
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(overview));
}

#[gpui::test]
fn many_task_panels_can_be_open(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (ws, cx) = cx.add_window_view(Workspace::new);
    // Each opens next to the last, nesting splits 20 deep: layout must stay fast at that depth.
    for _ in 0..MAX_TASK_PANELS + 1 {
        ws.update_in(cx, |ws, window, cx| ws.new_task(window, cx));
    }
    cx.run_until_parked();
    let open = cx.read(|cx| {
        let ws = ws.read(cx);
        ws.panels()
            .iter()
            .filter(|p| p.kind == PanelType::Task)
            .count()
    });
    assert_eq!(open, MAX_TASK_PANELS);
    let errors = cx.read(|cx| ws.read(cx).messages().read(cx).count(Level::Error));
    assert_eq!(errors, 1);
}

#[gpui::test]
fn closing_a_task_agent_hides_it_and_stops_it_only_from_its_menu(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, lead, agent, cx) = task_with_agent(&tmp, cx);
    // Their headers say which of the task's agents they are.
    let heading = |id: usize, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).heading(ws.read(cx).panel(id).unwrap()))
    };
    assert_eq!(heading(lead, cx), "Lead · PROJ-1");
    assert!(
        heading(agent, cx).starts_with("Dev · "),
        "{}",
        heading(agent, cx)
    );
    let is_agent = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let ws = ws.read(cx);
            ws.panel(agent).map(|panel| panel.kind) == Some(PanelType::Claude)
        })
    };
    let listed = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let groups = ws.read(cx).sidebar_groups();
            let worktrees = groups.repos.iter().flat_map(|repo| &repo.worktrees);
            let mut panels = worktrees.flat_map(|worktree| &worktree.panels);
            panels.any(|id| *id == agent)
        })
    };

    // ⌘W hides it without asking: off screen, still running and listed.
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(agent, window, cx));
    cx.run_until_parked();
    // Its header has no close button, only Hide.
    assert!(
        cx.debug_bounds(format!("panel-hide-{agent}").leak())
            .is_some()
    );
    assert!(
        cx.debug_bounds(format!("panel-close-{agent}").leak())
            .is_none()
    );
    cx.dispatch_action(plex::workspace::ClosePanel);
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert!(is_agent(cx));
    assert!(cx.read(|cx| ws.read(cx).is_hidden(agent)));
    assert!(listed(cx));

    // "Close and stop agent" in its "⋮" menu asks; cancelled, nothing changes.
    ws.update_in(cx, |ws, window, cx| ws.focus_panel_id(agent, window, cx));
    cx.run_until_parked();
    assert!(!cx.read(|cx| ws.read(cx).is_hidden(agent)));
    click(cx, format!("panel-menu-button-{agent}").leak());
    click(cx, "panel-menu-close-agent");
    let (message, detail) = cx.pending_prompt().expect("close asks first");
    assert!(message.contains("Dev"), "{message}");
    assert!(detail.contains("Hiding"), "{detail}");
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert!(is_agent(cx));
    assert!(cx.read(|cx| ws.read(cx).panel(agent).is_some()));

    // Confirmed: the panel and its agent are gone.
    close_agent_panel(&ws, cx);
    assert!(cx.read(|cx| ws.read(cx).panel(agent).is_none()));
    assert!(!listed(cx));

    // A plain terminal closes without asking.
    cx.dispatch_action(plex::workspace::NewTerminal);
    cx.run_until_parked();
    let terminal = cx.read(|cx| ws.read(cx).panels().last().unwrap().id);
    cx.dispatch_action(plex::workspace::ClosePanel);
    cx.run_until_parked();
    assert!(!cx.has_pending_prompt());
    assert!(cx.read(|cx| ws.read(cx).panel(terminal).is_none()));
}

#[gpui::test]
fn tasks_panel_rows_fit_its_width_with_long_summaries(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    let line = "Implement the config setup with a very long line of words ".repeat(8);
    let summary = format!("Long title\n{line}\n{line}\n{line}\n{line}");
    let proposed = ws.update(cx, |ws, cx| ws.propose_task("P-1", &summary, "", cx));
    assert_eq!(proposed.as_deref(), Ok("P-1"));
    click(cx, "sidebar-tasks-open-1");
    let list = cx.debug_bounds("tasks").unwrap();
    let chip = cx.debug_bounds("tasks-filter-all").unwrap();
    let row = cx.debug_bounds("tasks-row-P-1").unwrap();
    assert!(chip.size.height < gpui::px(40.), "{chip:?}");
    // The chips share a line rather than wrapping one per line.
    let next = cx.debug_bounds("tasks-filter-proposed").unwrap();
    assert_eq!(next.top(), chip.top(), "{next:?} after {chip:?}");
    assert!(row.right() <= list.right(), "{row:?} in {list:?}");
}

#[gpui::test]
fn long_task_texts_start_collapsed_and_expand(cx: &mut TestAppContext) {
    use plex::task::{Task, TaskAgent};
    use plex::task_view::{TextBlock, is_long};
    let long = "A long summary line that goes on and on about what needs to be done. ".repeat(6);
    let task = Task {
        id: "T-1".into(),
        title: "Long".into(),
        summary: long.clone(),
        work_summary: "- Done".into(),
        agents: vec![TaskAgent {
            name: "api".into(),
            worktree: PathBuf::from("/w/api"),
            work_summary: format!("{long}\n- one\n- two"),
            ..TaskAgent::default()
        }],
        ..Task::default()
    };
    assert!(is_long(&task.summary));
    assert!(!is_long(&task.work_summary));
    // Lines count too, not only their length.
    assert!(is_long("1\n2\n3\n4\n5"));
    assert!(!is_long("1\n2\n3\n4"));
    cx.update(plex::init);
    let (view, cx) =
        cx.add_window_view(|_, cx| TaskView::with_task(task, PathBuf::from("/tasks/T-1"), cx));
    cx.run_until_parked();
    let expanded =
        |cx: &mut VisualTestContext, block| cx.read(|cx| view.read(cx).is_expanded(block));

    // A long summary starts collapsed; Expand shows it all, Collapse clips it again.
    assert!(!expanded(cx, TextBlock::Summary));
    click(cx, "task-summary-expand");
    assert!(expanded(cx, TextBlock::Summary));
    click(cx, "task-summary-collapse");
    assert!(!expanded(cx, TextBlock::Summary));

    // Each block on its own: the agent's expands without the summary.
    click(cx, "task-agent-summary-0-expand");
    assert!(expanded(cx, TextBlock::Agent(0)));
    assert!(!expanded(cx, TextBlock::Summary));
}

// `task_with_agent`, once repo `a` lists the agent's worktree.
fn task_with_listed_agent<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, usize, usize, &'a mut VisualTestContext) {
    let (ws, _, _, lead, agent, cx) = task_with_agent(tmp, cx);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    wait_for(cx, "agent's worktree not listed", |cx| {
        cx.run_until_parked();
        cx.read(|cx| ws.read(cx).sidebar_groups().repos[0].worktrees.len() == 2)
    });
    (ws, lead, agent, cx)
}

#[gpui::test]
fn task_lists_its_agents_worktrees_also_listed_under_their_repos(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, lead, agent, cx) = task_with_listed_agent(&tmp, cx);
    let worktree = cx.read(|cx| ws.read(cx).tasks()[0].agents[0].worktree.clone());
    let groups = cx.read(|cx| ws.read(cx).sidebar_groups());
    // Under the task: its own panels, then its agent's worktree in repo `a` with its panel.
    let task = &groups.tasks[0];
    assert!(task.panels.contains(&lead));
    assert!(!task.panels.contains(&agent));
    let [(root, under_task)] = &task.worktrees[..] else {
        panic!("not one worktree under the task");
    };
    assert_eq!(root, &tmp.0.join("a"));
    assert_eq!(under_task.dir, worktree);
    assert_eq!(under_task.panels, [agent]);
    // Under its repo too, with the same panel; its heading collapses apart from the task's.
    let under_repo = groups.repos[0]
        .worktrees
        .iter()
        .find(|group| group.dir == worktree)
        .expect("not under its repo");
    assert_eq!(under_repo.panels, [agent]);
    assert_ne!(under_repo.key, under_task.key);
    // Both drawn: `a · <branch>` in the worktree's color under the task.
    let name = under_task.worktree.as_ref().unwrap().name();
    for selector in [
        format!("sidebar-worktree-1-task-PROJ-1-{name}"),
        format!("sidebar-worktree-icon-1-task-PROJ-1-{name}"),
        format!("sidebar-open-1-task-PROJ-1-{name}-terminal"),
        format!("sidebar-worktree-1-{name}"),
    ] {
        let selector: &'static str = Box::leak(selector.into_boxed_str());
        assert!(
            cx.debug_bounds(selector).is_some(),
            "{selector} not rendered"
        );
    }
}

#[gpui::test]
fn sidebar_sections_group_each_task_and_the_repos(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (_, _, _, cx) = task_with_listed_agent(&tmp, cx);
    let bounds = |cx: &mut VisualTestContext, selector: &'static str| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} not rendered"))
    };
    // Top to bottom: the Tasks heading, the task's block, the New task row, a divider, then the
    // Repos heading over the repos.
    let order = [
        "sidebar-tasks-1",
        "sidebar-task-block-1-PROJ-1",
        "sidebar-new-task-1",
        "sidebar-sections-divider-1",
        "sidebar-repos-1",
        "sidebar-repo-1-0",
    ];
    for pair in order.windows(2) {
        assert!(
            bounds(cx, pair[0]).bottom() <= bounds(cx, pair[1]).top(),
            "{pair:?}"
        );
    }
    // The task's block holds its heading and its agent's worktree, with a line along them.
    let block = bounds(cx, "sidebar-task-block-1-PROJ-1");
    // gpui snaps a block's bounds to half pixels on its own (its heading is 23 or 23.5px tall
    // depending on how far down it is, which here depends on the worktrees workspace 0 lists of
    // the repo the tests run in), so what's in it may end half a pixel past them.
    let snap = gpui::px(0.5);
    for selector in ["sidebar-task-1-PROJ-1", "sidebar-task-rule-1-PROJ-1"] {
        let inner = bounds(cx, selector);
        assert!(
            block.top() <= inner.top() && inner.bottom() <= block.bottom() + snap,
            "{selector}: {inner:?} not in {block:?}"
        );
    }
    // Add repo is a button on the Repos heading; Import from Jira and Continue from PR are
    // buttons on the New task row.
    for (button, row) in [
        ("sidebar-add-repo-1", "sidebar-repos-1"),
        ("sidebar-import-from-jira-1", "sidebar-new-task-1"),
        ("sidebar-continue-from-pr-1", "sidebar-new-task-1"),
    ] {
        let (button, row) = (bounds(cx, button), bounds(cx, row));
        assert!(row.top() <= button.top() && button.bottom() <= row.bottom());
        assert!(button.right() <= row.right());
    }
    // Collapsed, the task's block is only its heading.
    let expanded = block.size.height;
    click(cx, "sidebar-collapse-task-1-PROJ-1");
    let collapsed = bounds(cx, "sidebar-task-block-1-PROJ-1").size.height;
    assert!(collapsed < expanded);
    assert_eq!(collapsed, bounds(cx, "sidebar-task-1-PROJ-1").size.height);
}

// The top of the sidebar row selected as `selector`.
fn top(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Pixels {
    cx.debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .top()
}

#[gpui::test]
fn collapsing_a_task_or_repo_hides_its_rows(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, cx) = task_with_listed_agent(&tmp, cx);
    let collapsed = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let groups = ws.read(cx).sidebar_groups();
            (groups.tasks[0].collapsed, groups.repos[0].collapsed)
        })
    };
    assert_eq!(collapsed(cx), (false, false));

    // Collapsed, the task's rows (its lead, its worktree) go: the rows after it move up.
    let below_task = "sidebar-new-task-1";
    let expanded_top = top(cx, below_task);
    let active = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).active_panel());
    let shown = active(cx);
    click(cx, "sidebar-collapse-task-1-PROJ-1");
    assert_eq!(collapsed(cx), (true, false));
    // Clicking the chevron doesn't open the task.
    assert_eq!(active(cx), shown);
    assert!(cx.read(|cx| ws.read(cx).is_collapsed("task:PROJ-1")));
    assert!(top(cx, below_task) < expanded_top);
    // Clicked again, it expands.
    click(cx, "sidebar-collapse-task-1-PROJ-1");
    assert_eq!(collapsed(cx), (false, false));
    assert_eq!(top(cx, below_task), expanded_top);

    // Collapsed, repo `a`'s worktrees and their panels go: repo `b` moves up.
    let below_repo = "sidebar-repo-1-1";
    let expanded_top = top(cx, below_repo);
    click(cx, "sidebar-collapse-repo-1-0");
    assert_eq!(collapsed(cx), (false, true));
    assert!(top(cx, below_repo) < expanded_top);
    click(cx, "sidebar-collapse-repo-1-0");
    assert_eq!(top(cx, below_repo), expanded_top);

    // A worktree collapses under the task apart from under its repo.
    let name = cx.read(|cx| {
        let groups = ws.read(cx).sidebar_groups();
        groups.tasks[0].worktrees[0]
            .1
            .worktree
            .as_ref()
            .unwrap()
            .name()
    });
    let chevron = format!("sidebar-collapse-worktree-1-task-PROJ-1-{name}");
    click(cx, Box::leak(chevron.into_boxed_str()));
    let (under_task, under_repo) = cx.read(|cx| {
        let groups = ws.read(cx).sidebar_groups();
        let under_repo = groups.repos[0].worktrees.iter().any(|w| w.collapsed);
        (groups.tasks[0].worktrees[0].1.collapsed, under_repo)
    });
    assert!(under_task && !under_repo);
}

#[gpui::test]
fn collapsed_headings_are_saved(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, _, cx) = task_with_agent(&tmp, cx);
    click(cx, "sidebar-collapse-task-1-PROJ-1");
    click(cx, "sidebar-collapse-repo-1-1");
    let state = cx.read(|cx| ws.read(cx).snapshot(cx));
    let b = format!("repo:{}", tmp.0.join("b").display());
    assert_eq!(
        state.collapsed.iter().collect::<Vec<_>>(),
        [b.as_str(), "task:PROJ-1"]
    );
    // Through JSON and back into a workspace.
    let json = serde_json::to_string(&state).unwrap();
    let state: WorkspaceState = serde_json::from_str(&json).unwrap();
    let messages = cx.read(|cx| ws.read(cx).messages().clone());
    let restored = cx.new_window_entity(|_, cx| Workspace::from_state(&state, messages, cx));
    cx.read(|cx| {
        let restored = restored.read(cx);
        assert!(restored.is_collapsed("task:PROJ-1"));
        assert!(restored.is_collapsed(&b));
        assert!(!restored.is_collapsed(&format!("repo:{}", tmp.0.join("a").display())));
    });
}

// A started task whose one agent works in a git repo of its own, open in its Task panel.
fn task_with_agent_in<'a>(
    repo: &Path,
    cx: &'a mut TestAppContext,
) -> (Entity<Workspace>, &'a mut VisualTestContext) {
    git(repo, &["init", "-q"]);
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![plex::task::Task {
            id: "OPEN-1".into(),
            title: "Open row".into(),
            stage: plex::task::Stage::Started,
            agents: vec![plex::task::TaskAgent {
                name: "open".into(),
                repo: repo.to_path_buf(),
                branch: "feat".into(),
                worktree: repo.to_path_buf(),
                ..plex::task::TaskAgent::default()
            }],
            ..plex::task::Task::default()
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = gpui::AppContext::new(cx, |_| plex::status::Messages::default());
        let mut ws = Workspace::from_state(&state, messages, cx);
        // No real gh for the PR panel's checks, nor Claude for the split panel's sorting.
        ws.set_gh_program(PathBuf::from("/no/gh"), cx);
        ws.set_claude_program("/no/claude".into());
        ws
    });
    ws.update_in(cx, |ws, window, cx| ws.open_task("OPEN-1", window, cx));
    cx.run_until_parked();
    (ws, cx)
}

#[gpui::test]
fn agent_row_shows_its_worktrees_change_counts(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    std::fs::write(repo.join("a.txt"), "one\ntwo\n").unwrap();
    git(&repo, &["add", "a.txt"]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    let worktree = plex::git::add_worktree(&repo, "feat").unwrap();
    // Committed and uncommitted changes, and an untracked file.
    std::fs::write(worktree.join("a.txt"), "one\n2\n").unwrap();
    git(&worktree, &["commit", "-q", "-am", "two"]);
    std::fs::write(worktree.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(worktree.join("new.txt"), "n1\nn2\n").unwrap();
    let state = WorkspaceState {
        name: "w".into(),
        tasks: vec![plex::task::Task {
            id: "DIFF-1".into(),
            title: "Counts".into(),
            stage: plex::task::Stage::Started,
            agents: vec![plex::task::TaskAgent {
                name: "feat".into(),
                repo: repo.clone(),
                branch: "feat".into(),
                worktree: worktree.clone(),
                ..plex::task::TaskAgent::default()
            }],
            ..plex::task::Task::default()
        }],
        ..WorkspaceState::default()
    };
    cx.update(plex::init);
    let (ws, cx) = cx.add_window_view(|_, cx| {
        let messages = gpui::AppContext::new(cx, |_| plex::status::Messages::default());
        let mut ws = Workspace::from_state(&state, messages, cx);
        ws.set_gh_program(PathBuf::from("/no/gh"), cx);
        ws
    });
    ws.update_in(cx, |ws, window, cx| ws.open_task("DIFF-1", window, cx));
    let counts = |cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).diff_counts().read(cx).get(&worktree))
    };
    wait_for(cx, "changes not counted", |cx| counts(cx).is_some());
    assert_eq!(
        counts(cx),
        Some(plex::git::ChangeCounts {
            files: 2,
            added: 2 + 2,
            removed: 1,
        })
    );
    cx.run_until_parked();
    assert!(cx.debug_bounds("task-agent-diff-0").is_some());

    // Counted again when asked (as the agent works).
    std::fs::write(worktree.join("other.txt"), "o\n").unwrap();
    ws.update(cx, |ws, cx| {
        ws.diff_counts()
            .update(cx, |counts, cx| counts.refresh(&worktree, None, cx))
    });
    wait_for(cx, "changes not counted again", |cx| {
        counts(cx).is_some_and(|counts| counts.files == 3)
    });

    // Clicking them opens the task diff.
    click(cx, "task-agent-diff-0");
    assert_eq!(panel_dirs(&ws, PanelType::TaskDiff, cx).len(), 1);
}

// Dirs of `ws`'s panels of `kind`.
fn panel_dirs(ws: &Entity<Workspace>, kind: PanelType, cx: &mut VisualTestContext) -> Vec<PathBuf> {
    cx.read(|cx| {
        let panels = ws.read(cx).panels();
        let of_kind = panels.iter().filter(|panel| panel.kind == kind);
        of_kind.map(|panel| panel.dir.clone()).collect()
    })
}

#[gpui::test]
fn agents_open_row_opens_panels_in_its_worktree(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, cx) = task_with_agent_in(&tmp.0, cx);

    click(cx, "task-agent-0-open-diff");
    assert_eq!(
        panel_dirs(&ws, PanelType::Diff, cx),
        std::slice::from_ref(&tmp.0)
    );
    // Again: the open one is focused, as from the sidebar's "Open:" row.
    let diff = cx.read(|cx| ws.read(cx).active_panel());
    let (task_panel, _) = last_task_panel(&ws, cx);
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0-open-diff");
    assert_eq!(
        panel_dirs(&ws, PanelType::Diff, cx),
        std::slice::from_ref(&tmp.0)
    );
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), diff);
    let dir = tmp.0.clone();
    ws.update_in(cx, |ws, window, cx| {
        ws.open_new_panel(PanelType::Diff, dir, window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        panel_dirs(&ws, PanelType::Diff, cx),
        std::slice::from_ref(&tmp.0)
    );

    // Terminals aren't reused: each click is a new shell there.
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0-open-terminal");
    assert_eq!(
        panel_dirs(&ws, PanelType::Terminal, cx),
        std::slice::from_ref(&tmp.0)
    );
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-0-open-terminal");
    assert_eq!(panel_dirs(&ws, PanelType::Terminal, cx).len(), 2);

    // Its PR panel, focused again rather than opened twice.
    for _ in 0..2 {
        ws.update_in(cx, |ws, window, cx| {
            ws.focus_panel_id(task_panel, window, cx)
        });
        click(cx, "task-agent-0-open-pull-request");
        assert_eq!(
            panel_dirs(&ws, PanelType::PullRequest, cx),
            std::slice::from_ref(&tmp.0)
        );
        let active = cx.read(|cx| ws.read(cx).active_panel()).unwrap();
        let kind = cx.read(|cx| ws.read(cx).panel(active).map(|panel| panel.kind));
        assert_eq!(kind, Some(PanelType::PullRequest));
    }

    // Split: its branch's split panel.
    ws.update_in(cx, |ws, window, cx| {
        ws.focus_panel_id(task_panel, window, cx)
    });
    click(cx, "task-agent-split-0");
    assert_eq!(
        panel_dirs(&ws, PanelType::Split, cx),
        std::slice::from_ref(&tmp.0)
    );

    // The icons don't also focus the agent: no Claude was started for it.
    assert!(panel_dirs(&ws, PanelType::Claude, cx).is_empty());
}

#[gpui::test]
fn leads_open_row_opens_the_task_diff(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, cx) = task_with_agent_in(&tmp.0, cx);
    // No walkthrough yet: no button for it.
    assert!(cx.debug_bounds("task-lead-open-walkthrough").is_none());
    click(cx, "task-lead-open-task-diff");
    let task_diffs = cx.read(|cx| {
        let panels = ws.read(cx).panels();
        panels
            .iter()
            .filter(|panel| panel.kind == PanelType::TaskDiff)
            .count()
    });
    assert_eq!(task_diffs, 1);
}

// The filter chips take only the lines they wrap to: no gap under them before the first row.
#[gpui::test]
fn tasks_panel_rows_follow_the_filters(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    // Long enough to wrap: a wrapping summary showed the gap.
    let summary = "Fix flaky test hangs\n\nmake check sometimes stalls partway through the \
        tests, most recently in tests/task.rs (4 of 36 tests done, no progress after that), \
        alongside running Plex and Claude sessions; the walkthrough tests' stand-in script \
        loops forever once its test is gone, which may be related.";
    let proposed = ws.update(cx, |ws, cx| ws.propose_task("P-1", summary, "", cx));
    assert_eq!(proposed.as_deref(), Ok("P-1"));
    click(cx, "sidebar-tasks-open-1");
    for width in [1400., 600., 1400.] {
        cx.simulate_resize(gpui::size(gpui::px(width), gpui::px(900.)));
        cx.run_until_parked();
        let filters = cx.debug_bounds("tasks-filters").unwrap();
        let row = cx.debug_bounds("tasks-row-P-1").unwrap();
        let gap = row.top() - filters.bottom();
        assert!(
            gap < gpui::px(16.),
            "{gap:?} under the filters at width {width}"
        );
    }
}

// Makes task `id` from New task's form with `summary`, depending on `deps` picked in its
// "Depends on"; returns its panel's view.
fn task_from_form(
    ws: &Entity<Workspace>,
    id: &'static str,
    summary: &str,
    deps: &[&'static str],
    cx: &mut VisualTestContext,
) -> Entity<TaskView> {
    click(cx, "sidebar-new-task-1");
    cx.simulate_input(summary);
    for dep in deps {
        click(cx, "task-dep-add");
        click(cx, format!("task-dep-option-{dep}").leak());
    }
    click(cx, "task-id");
    cx.simulate_input(id);
    click(cx, "task-create");
    let (_, view) = last_task_panel(ws, cx);
    view
}

#[gpui::test]
fn dependencies_are_picked_in_the_form_and_shown_both_ways(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    for (id, summary) in [("api", "Add the API"), ("db", "Add the table")] {
        ws.update(cx, |ws, cx| ws.propose_task(id, summary, "", cx))
            .unwrap();
        ws.update(cx, |ws, cx| ws.accept_task(id, cx));
    }

    // Picked, removed and picked again: only what's picked when it's made counts.
    click(cx, "sidebar-new-task-1");
    let (_, form) = last_task_panel(&ws, cx);
    cx.simulate_input("Show the items");
    click(cx, "task-dep-add");
    click(cx, "task-dep-option-api");
    click(cx, "task-dep-add");
    click(cx, "task-dep-option-db");
    let picked = |cx: &mut VisualTestContext| cx.read(|cx| form.read(cx).picked_deps().to_vec());
    assert_eq!(picked(cx), ["api", "db"]);
    click(cx, "task-dep-remove-db");
    assert_eq!(picked(cx), ["api"]);
    click(cx, "task-id");
    cx.simulate_input("ui");
    click(cx, "task-create");
    let task = cx.read(|cx| ws.read(cx).tasks().last().cloned()).unwrap();
    assert_eq!(task.depends_on, ["api"]);

    // Blocked until it's done; its panel lists what it waits on, which opens that task.
    let state = |id: &str, cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state(id));
    assert_eq!(state("ui", cx), Some(TaskState::Blocked));
    let links = cx.read(|cx| form.read(cx).links().clone());
    assert_eq!(links.depends_on.len(), 1);
    assert_eq!(links.depends_on[0].state, TaskState::Todo);
    assert!(cx.debug_bounds("task-run-chain").is_some());
    click(cx, "task-dep-api");
    let (_, api) = last_task_panel(&ws, cx);
    let shown = cx.read(|cx| api.read(cx).task().map(|task| task.id.clone()));
    assert_eq!(shown.as_deref(), Some("api"));
    // ... whose panel lists the task waiting on it.
    let dependents = cx.read(|cx| api.read(cx).links().dependents.clone());
    assert_eq!(dependents.len(), 1);
    assert_eq!(dependents[0].id, "ui");
    assert!(cx.debug_bounds("task-dependent-ui").is_some());

    // The Tasks panel lists it with the to-do ones, with its link hint.
    ws.update_in(cx, |ws, window, cx| {
        ws.open_tasks_filtered(Filter::Todo, window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("tasks-deps-ui").is_some());
    assert!(cx.debug_bounds("tasks-run-chain-ui").is_some());

    // A dependency can't loop back: api can't wait on ui, which waits on it.
    let pickable = cx.read(|cx| api.read(cx).links().pickable.clone());
    assert!(pickable.iter().all(|link| link.id != "ui"));

    // Deleting a task takes it off the tasks depending on it.
    ws.update_in(cx, |ws, window, cx| ws.delete_task("api", window, cx));
    cx.run_until_parked();
    let task = cx.read(|cx| ws.read(cx).tasks().last().cloned()).unwrap();
    assert!(task.depends_on.is_empty());
    assert_eq!(state("ui", cx), Some(TaskState::Todo));
}

#[gpui::test]
fn chain_panel_opens_from_the_sidebar_and_the_palette(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, _, cx) = workspace_with_repos(&tmp, cx);
    ws.update(cx, |ws, cx| ws.propose_task("api", "Add the API", "", cx))
        .unwrap();
    ws.update(cx, |ws, cx| ws.accept_task("api", cx));
    task_from_form(&ws, "ui", "Show the items", &["api"], cx);
    let chains = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            (ws.read(cx).panels().iter())
                .filter(|panel| panel.kind == PanelType::Chain)
                .map(|panel| panel.id)
                .collect::<Vec<_>>()
        })
    };

    // The sidebar's link icon on the task's heading.
    click(cx, "sidebar-task-chain-1-ui");
    let open = chains(cx);
    assert_eq!(open.len(), 1);
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(open[0]));
    let view = cx.read(|cx| {
        let panel = ws.read(cx).panel(open[0]).unwrap();
        panel
            .view
            .clone()
            .downcast::<plex::chain_view::ChainView>()
            .unwrap()
    });
    let shown = cx.read(|cx| view.read(cx).tasks().join(" "));
    assert_eq!(shown, "api ui");

    // The palette's "Chain: …" from the task it depends on: the same panel.
    ws.update_in(cx, |ws, window, cx| ws.open_task("ui", window, cx));
    cx.run_until_parked();
    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("Chain: api");
    cx.run_until_parked();
    click(cx, "palette-row-0");
    assert_eq!(chains(cx), open);
    assert_eq!(cx.read(|cx| ws.read(cx).active_panel()), Some(open[0]));
}

#[gpui::test]
fn blocked_task_asks_before_it_starts(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    ws.update(cx, |ws, cx| ws.propose_task("api", "Add the API", "", cx))
        .unwrap();
    ws.update(cx, |ws, cx| ws.accept_task("api", cx));
    task_from_form(&ws, "ui", "Show the items", &["api"], cx);
    let state = |cx: &mut VisualTestContext| cx.read(|cx| ws.read(cx).task_state("ui"));
    assert_eq!(state(cx), Some(TaskState::Blocked));

    // Start asks; cancelled, nothing starts.
    click(cx, "task-start-lead");
    assert!(cx.has_pending_prompt());
    cx.simulate_prompt_answer("Cancel");
    cx.run_until_parked();
    assert_eq!(state(cx), Some(TaskState::Blocked));
    assert!(!started.exists());

    // "Start anyway" starts its lead, told what it builds on.
    click(cx, "task-start-lead");
    cx.simulate_prompt_answer("Start anyway");
    cx.run_until_parked();
    claude_started(&started, cx);
    assert_eq!(
        cx.read(|cx| ws.read(cx).tasks().last().unwrap().stage),
        plex::task::Stage::Started
    );
    let dir = cx.read(|cx| ws.read(cx).task_dir("ui")).unwrap();
    let claude_md = std::fs::read_to_string(dir.join("CLAUDE.md")).unwrap();
    assert!(
        claude_md.contains("## Builds on") && claude_md.contains("### api: Add the API (To do)"),
        "{claude_md}"
    );
}

#[gpui::test]
fn chain_runs_the_next_task_once_its_dependencys_lead_says_done(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    task_from_form(&ws, "api", "Add the API", &[], cx);
    task_from_form(&ws, "ui", "Show the items", &["api"], cx);
    let task = |id: &str, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
            .unwrap()
    };

    // Run chain on the last: what it depends on runs, it waits, queued.
    click(cx, "task-run-chain");
    claude_started(&started, cx);
    assert!(task("api", cx).auto);
    assert_eq!(task("api", cx).stage, plex::task::Stage::Started);
    assert!(task("ui", cx).chained);
    assert_eq!(task("ui", cx).stage, plex::task::Stage::Todo);
    assert!(cx.debug_bounds("task-stop-chain").is_some());

    // Its lead's agent works in repo a and commits there.
    let api_dir = cx.read(|cx| ws.read(cx).task_dir("api")).unwrap();
    propose(
        &api_dir,
        serde_json::json!([{"repo": "a", "name": "server", "prompt": "Add the endpoint"}]),
    );
    claude_started(&started, cx);
    let worktree = task("api", cx).agents[0].worktree.clone();
    std::fs::write(worktree.join("api.txt"), "endpoint\n").unwrap();
    git(&worktree, &["add", "api.txt"]);
    git(&worktree, &["commit", "-q", "-m", "api"]);

    // Its lead says it's done: the next of the chain runs, in auto mode.
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "notify_user", "arguments": {
            "kind": "done", "message": "The API is in",
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(api_dir.clone())).unwrap();
    wait_for(cx, "next task not run", |cx| {
        task("ui", cx).stage == plex::task::Stage::Started
    });
    claude_started(&started, cx);
    assert!(task("api", cx).lead_done);
    let ui = task("ui", cx);
    assert!(ui.auto && !ui.chained);

    // Its agent in repo a starts from the dependency's branch, and its brief says so.
    let ui_dir = cx.read(|cx| ws.read(cx).task_dir("ui")).unwrap();
    propose(
        &ui_dir,
        serde_json::json!([{"repo": "a", "name": "web", "prompt": "Show them"}]),
    );
    claude_started(&started, cx);
    let worktree = task("ui", cx).agents[0].worktree.clone();
    assert!(worktree.join("api.txt").is_file());
    let brief = std::fs::read_to_string(ui_dir.join("agents/web.md")).unwrap();
    assert!(
        brief.contains("starts from its branch `api/server`"),
        "{brief}"
    );
    // Saved with the agent, so its PR is stacked on the dependency's.
    assert_eq!(
        task("ui", cx).agents[0].base,
        Some(plex::task::AgentBase {
            task: "api".into(),
            branch: "api/server".into(),
        })
    );

    // A new plan for the dependency: it's not done anymore until its lead says so again.
    propose(
        &api_dir,
        serde_json::json!([{"repo": "a", "name": "docs", "prompt": "Document it"}]),
    );
    wait_for(cx, "still done", |cx| !task("api", cx).lead_done);
}

#[gpui::test]
fn a_task_added_to_a_running_chain_runs_after_it(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, a, _, started, cx) = workspace_with_repos(&tmp, cx);
    git(&a, &["init", "-q"]);
    std::fs::write(a.join("x.txt"), "x\n").unwrap();
    git(&a, &["add", "x.txt"]);
    git(&a, &["commit", "-q", "-m", "init"]);
    ws.update(cx, |ws, cx| ws.refresh_worktrees(cx));
    cx.run_until_parked();
    task_from_form(&ws, "api", "Add the API", &[], cx);
    let ui = task_from_form(&ws, "ui", "Show the items", &[], cx);
    let task = |id: &str, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
            .unwrap()
    };

    // api runs; ui is to do on its own.
    ws.update_in(cx, |ws, window, cx| {
        ws.do_task_action("api", TaskAction::Run, window, cx)
    });
    claude_started(&started, cx);
    assert_eq!(task("api", cx).stage, plex::task::Stage::Started);

    // ui's "⋮" Add to chain…: the picker lists api; picked, ui waits on it, queued.
    ws.update_in(cx, |ws, window, cx| ws.show_task("ui", None, window, cx));
    cx.run_until_parked();
    click(cx, "task-menu");
    click(cx, "task-add-to-chain");
    assert!(cx.read(|cx| ui.read(cx).adding_to_chain()));
    click(cx, "task-chain-option-api");
    assert!(!cx.read(|cx| ui.read(cx).adding_to_chain()));
    assert_eq!(task("ui", cx).depends_on, ["api"]);
    assert!(task("ui", cx).chained);
    assert_eq!(
        cx.read(|cx| ui.read(cx).state_text()),
        "To do · queued: runs after api"
    );
    // Queued, it's not offered again.
    let offered = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let ws = ws.read(cx);
            let ui = ws.tasks().iter().find(|t| t.id == "ui").unwrap();
            TaskAction::of(ui, ws.task_state("ui").unwrap(), false)
        })
    };
    assert!(!offered(cx).contains(&TaskAction::AddToChain));
    assert!(offered(cx).contains(&TaskAction::StopChain));

    // api's agent commits in repo a, then its lead says it's done: ui runs, in auto mode.
    let api_dir = cx.read(|cx| ws.read(cx).task_dir("api")).unwrap();
    propose(
        &api_dir,
        serde_json::json!([{"repo": "a", "name": "server", "prompt": "Add the endpoint"}]),
    );
    claude_started(&started, cx);
    let worktree = task("api", cx).agents[0].worktree.clone();
    std::fs::write(worktree.join("api.txt"), "endpoint\n").unwrap();
    git(&worktree, &["add", "api.txt"]);
    git(&worktree, &["commit", "-q", "-m", "api"]);
    let call = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "notify_user", "arguments": {
            "kind": "done", "message": "The API is in",
        }},
    });
    plex::task_mcp::respond(&call.to_string(), &Scope::Task(api_dir.clone())).unwrap();
    wait_for(cx, "ui not run", |cx| {
        task("ui", cx).stage == plex::task::Stage::Started
    });
    claude_started(&started, cx);
    let ui_task = task("ui", cx);
    assert!(ui_task.auto && !ui_task.chained);

    // Its agent starts from api's branch, as any dependent's.
    let ui_dir = cx.read(|cx| ws.read(cx).task_dir("ui")).unwrap();
    propose(
        &ui_dir,
        serde_json::json!([{"repo": "a", "name": "web", "prompt": "Show them"}]),
    );
    claude_started(&started, cx);
    let worktree = task("ui", cx).agents[0].worktree.clone();
    assert!(worktree.join("api.txt").is_file());
}

#[gpui::test]
fn editing_depends_on_onto_a_running_task_queues_a_todo_one(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, _, started, cx) = workspace_with_repos(&tmp, cx);
    task_from_form(&ws, "api", "Add the API", &[], cx);
    task_from_form(&ws, "solo", "Something else", &[], cx);
    let ui = task_from_form(&ws, "ui", "Show the items", &[], cx);
    let task = |id: &str, cx: &mut VisualTestContext| {
        cx.read(|cx| ws.read(cx).tasks().iter().find(|t| t.id == id).cloned())
            .unwrap()
    };
    ws.update_in(cx, |ws, window, cx| {
        ws.do_task_action("api", TaskAction::Run, window, cx)
    });
    claude_started(&started, cx);

    // Waiting on a task to do that isn't queued: just blocked.
    ws.update_in(cx, |ws, window, cx| ws.show_task("ui", None, window, cx));
    cx.run_until_parked();
    click(cx, "task-menu");
    click(cx, "task-edit");
    click(cx, "task-dep-add");
    click(cx, "task-dep-option-solo");
    click(cx, "task-create");
    assert!(!cx.read(|cx| ui.read(cx).editing()));
    assert!(!task("ui", cx).chained);
    assert_eq!(
        cx.read(|cx| ws.read(cx).task_state("ui")),
        Some(TaskState::Blocked)
    );

    // Edited to wait on the running api too: queued behind both.
    click(cx, "task-menu");
    click(cx, "task-edit");
    click(cx, "task-dep-add");
    click(cx, "task-dep-option-api");
    click(cx, "task-create");
    assert!(task("ui", cx).chained);
    assert_eq!(
        cx.read(|cx| ui.read(cx).state_text()),
        "To do · queued: runs after solo, api"
    );
}
