use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use plex::jira::{Hit, Issue, Problem};
use plex::jira_search_view::{JiraSearch, JiraState, fake_acli};
use plex::panel::PanelType;
use plex::paths::working_dir;
use plex::task_list_view::TaskListView;
use plex::task_view::TaskView;
use plex::{Workspace, Workspaces};

// Fresh empty dir per test (canonical); removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-jira-ui-{}-{n}", std::process::id()));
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

// A named workspace (its own folder in `tmp`) with its Tasks panel open; acli faked.
fn tasks_panel<'a>(
    tmp: &TempDir,
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workspace>,
    Entity<TaskListView>,
    &'a mut VisualTestContext,
) {
    cx.update(|cx| {
        plex::init(cx);
        fake_acli(cx);
    });
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    click(cx, "new-workspace-button");
    cx.simulate_input("Jira");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let ws = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    let repo = tmp.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    ws.update(cx, |ws, cx| {
        ws.set_workspaces_dir(tmp.0.join("workspaces"));
        ws.set_agents_dir(tmp.0.join("agents"));
        ws.add_repos(vec![repo], cx);
    });
    cx.run_until_parked();
    click(cx, "sidebar-tasks-open-1");
    let list = cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(ws.active_panel().unwrap()).unwrap();
        assert_eq!(panel.kind, PanelType::Tasks);
        panel.view.clone().downcast::<TaskListView>().unwrap()
    });
    (ws, list, cx)
}

// The focused panel: New task's form.
fn form(ws: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<TaskView> {
    cx.read(|cx| {
        let ws = ws.read(cx);
        let panel = ws.panel(ws.active_panel().unwrap()).unwrap();
        assert_eq!(panel.kind, PanelType::Task);
        panel.view.clone().downcast::<TaskView>().unwrap()
    })
}

// The form's Jira search.
fn search(form: &Entity<TaskView>, cx: &mut VisualTestContext) -> Entity<JiraSearch> {
    cx.read(|cx| form.read(cx).jira().cloned())
        .expect("no Jira search")
}

fn state(jira: &Entity<JiraSearch>, cx: &mut VisualTestContext) -> JiraState {
    cx.read(|cx| jira.read(cx).state().clone())
}

fn hit(key: &str, summary: &str) -> Hit {
    Hit {
        key: key.into(),
        summary: summary.into(),
        status: "To Do".into(),
    }
}

fn acli() -> PathBuf {
    PathBuf::from("/opt/homebrew/bin/acli")
}

#[gpui::test]
fn jira_button_checks_acli_and_guides_its_setup(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_panel(&tmp, cx);
    // Opens New task's form with the search on top.
    click(cx, "tasks-jira");
    let form = form(&ws, cx);
    let jira = search(&form, cx);
    assert_eq!(state(&jira, cx), JiraState::Checking);
    assert!(cx.debug_bounds("jira-checking").is_some());
    assert_eq!(cx.read(|cx| jira.read(cx).checks()), 1);

    // Not installed: how to install it, each command copyable, and Check again.
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Err(Problem::NotInstalled), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("jira-setup-install").is_some());
    assert!(cx.debug_bounds("jira-install-docs").is_some());
    click(cx, "jira-copy-install");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("brew install acli"));
    click(cx, "jira-check-again");
    assert_eq!(state(&jira, cx), JiraState::Checking);
    assert_eq!(cx.read(|cx| jira.read(cx).checks()), 2);

    // Installed but signed out: how to sign in.
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Err(Problem::NotSignedIn), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("jira-setup-sign-in").is_some());
    click(cx, "jira-copy-web");
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("acli jira auth login --web"));

    // Anything else: acli's error.
    click(cx, "jira-check-again");
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Err(Problem::Failed("boom".into())), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("jira-check-failed").is_some());

    // Ready: the search box; later searches skip the check.
    click(cx, "jira-check-again");
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Ok(acli()), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(state(&jira, cx), JiraState::Search);
    assert!(cx.debug_bounds("jira-input").is_some());
    cx.simulate_keystrokes("escape");
    assert!(cx.read(|cx| form.read(cx).jira().is_none()));
    // The form's own Jira button reopens it.
    click(cx, "task-jira");
    let jira = search(&form, cx);
    assert_eq!(state(&jira, cx), JiraState::Search);
    assert_eq!(cx.read(|cx| jira.read(cx).checks()), 0);
}

#[gpui::test]
fn jira_search_lists_the_latest_querys_tickets(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_panel(&tmp, cx);
    click(cx, "tasks-jira");
    let form = form(&ws, cx);
    let jira = search(&form, cx);
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Ok(acli()), window, cx)
    });
    cx.run_until_parked();
    // Nothing for an empty box.
    assert_eq!(cx.read(|cx| jira.read(cx).query().to_string()), "");

    cx.simulate_input("log");
    assert_eq!(cx.read(|cx| jira.read(cx).query().to_string()), "log");
    assert!(cx.debug_bounds("jira-searching").is_some());
    cx.simulate_input("in");
    // A superseded query's results are dropped.
    jira.update_in(cx, |jira, window, cx| {
        jira.search_done("log", Ok(vec![hit("OLD-1", "Stale")]), window, cx)
    });
    assert!(cx.read(|cx| jira.read(cx).hits().is_empty()));
    jira.update_in(cx, |jira, window, cx| {
        let hits = vec![hit("PROJ-1", "Fix login"), hit("PROJ-2", "Login page")];
        jira.search_done("login", Ok(hits), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| jira.read(cx).hits().len()), 2);
    assert!(cx.debug_bounds("jira-row-1").is_some());

    // ↓ ↩ picks the second.
    cx.simulate_keystrokes("down enter");
    assert_eq!(
        cx.read(|cx| jira.read(cx).fetching().map(String::from)),
        Some("PROJ-2".into())
    );

    // A failed read shows in the search.
    jira.update_in(cx, |jira, window, cx| {
        jira.issue_done(Err(Problem::Failed("unexpected error".into())), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| jira.read(cx).error().map(String::from)),
        Some("unexpected error".into())
    );
    assert!(cx.debug_bounds("jira-error").is_some());

    // Signed out meanwhile: back to the sign-in steps, and the next search checks again.
    cx.simulate_input("s");
    jira.update_in(cx, |jira, window, cx| {
        jira.search_done("logins", Err(Problem::NotSignedIn), window, cx)
    });
    cx.run_until_parked();
    assert_eq!(state(&jira, cx), JiraState::Setup(Problem::NotSignedIn));
    assert!(cx.debug_bounds("jira-setup-sign-in").is_some());
    click(cx, "jira-close");
    click(cx, "task-jira");
    assert_eq!(state(&search(&form, cx), cx), JiraState::Checking);
}

#[gpui::test]
fn picked_ticket_fills_new_tasks_form(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_panel(&tmp, cx);
    click(cx, "tasks-jira");
    let form = form(&ws, cx);
    let jira = search(&form, cx);
    jira.update_in(cx, |jira, window, cx| {
        jira.check_done(Ok(acli()), window, cx)
    });
    cx.simulate_input("PROJ-7");
    jira.update_in(cx, |jira, window, cx| {
        jira.search_done("PROJ-7", Ok(vec![hit("PROJ-7", "Fix login")]), window, cx)
    });
    cx.run_until_parked();
    click(cx, "jira-row-0");
    assert_eq!(
        cx.read(|cx| jira.read(cx).fetching().map(String::from)),
        Some("PROJ-7".into())
    );
    let issue = Issue {
        key: "PROJ-7".into(),
        summary: "Fix login".into(),
        description: "It **breaks** on Safari.".into(),
        url: Some("https://acme.atlassian.net/browse/PROJ-7".into()),
    };
    jira.update_in(cx, |jira, window, cx| {
        jira.issue_done(Ok(issue), window, cx)
    });
    cx.run_until_parked();
    assert!(cx.read(|cx| form.read(cx).jira().is_none()));

    // The form, filled in: making the task keeps it all.
    click(cx, "task-create");
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(task.id, "PROJ-7");
    assert_eq!(task.title, "Fix login");
    assert_eq!(task.summary, "It **breaks** on Safari.");
    assert_eq!(task.links, ["https://acme.atlassian.net/browse/PROJ-7"]);
}

#[gpui::test]
fn ticket_without_description_keeps_its_title_as_summary(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_panel(&tmp, cx);
    let issue = Issue {
        key: "PROJ-8".into(),
        summary: "Bump deps".into(),
        description: String::new(),
        url: None,
    };
    click(cx, "tasks-new");
    form(&ws, cx).update(cx, |form, cx| form.fill_from_jira(&issue, cx));
    cx.run_until_parked();
    click(cx, "task-create");
    let task = cx.read(|cx| ws.read(cx).tasks()[0].clone());
    assert_eq!(
        (task.id.as_str(), task.summary.as_str()),
        ("PROJ-8", "Bump deps")
    );
    assert!(task.links.is_empty());
}

#[gpui::test]
fn sidebar_and_palette_open_the_jira_search(cx: &mut TestAppContext) {
    let tmp = TempDir::new();
    let (ws, _, cx) = tasks_panel(&tmp, cx);
    let forms = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let panels = ws.read(cx).panels();
            panels.iter().filter(|p| p.kind == PanelType::Task).count()
        })
    };
    click(cx, "sidebar-import-from-jira-1");
    search(&form(&ws, cx), cx);
    assert_eq!(forms(cx), 1);
    cx.dispatch_action(plex::workspace::ImportFromJira);
    cx.run_until_parked();
    assert_eq!(forms(cx), 2);
    search(&form(&ws, cx), cx);
}
