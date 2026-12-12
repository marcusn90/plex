use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{AppContext, Entity, Modifiers, TestAppContext, VisualTestContext};
use plex::notes::{self, Notes};
use plex::notes_view::{Editing, NotesView};
use plex::paths::working_dir;
use plex::state::PanelKind;
use plex::state::SAVE_DELAY;
use plex::terminal_view::TerminalView;
use plex::{Workspace, Workspaces};

// Fresh empty dir per test; removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-nt-{}-{n}", std::process::id()));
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

fn open_workspace(cx: &mut TestAppContext) -> (Entity<Workspace>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    (workspace, cx)
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    // debug_bounds wants a static name; leaking a few test strings is fine.
    let selector: &'static str = selector.to_string().leak();
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn notes_views(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<Entity<NotesView>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .filter_map(|panel| panel.view.clone().downcast::<NotesView>().ok())
            .collect()
    })
}

// (title, body) of every note, top first.
fn note_texts(view: &Entity<NotesView>, cx: &mut VisualTestContext) -> Vec<(String, String)> {
    cx.read(|cx| {
        let notes = view.read(cx).notes().read(cx);
        notes
            .notes()
            .iter()
            .map(|note| (note.title.clone(), note.body.clone()))
            .collect()
    })
}

fn first_id(view: &Entity<NotesView>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| view.read(cx).notes().read(cx).notes()[0].id)
}

// Adds a note with the "+" button and types its title and body, as the user would.
fn add_note(view: &Entity<NotesView>, title: &str, body: &str, cx: &mut VisualTestContext) {
    click(cx, "note-add");
    let id = first_id(view, cx);
    assert_eq!(
        cx.read(|cx| view.read(cx).editing()),
        Some(Editing::Title(id))
    );
    cx.simulate_input(title);
    click(cx, &format!("note-body-{id}"));
    cx.simulate_input(body);
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
}

#[gpui::test]
fn title_bar_button_opens_notes_once(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    click(cx, "notes-button");
    assert_eq!(notes_views(&workspace, cx).len(), 1);
    assert!(cx.debug_bounds("notes").is_some());
    let kind = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let id = workspace.active_panel().unwrap();
        workspace.panel_kind(workspace.panel(id).unwrap())
    });
    assert_eq!(kind, "Notes");

    // Clicking again focuses the open one instead of adding another.
    click(cx, "notes-button");
    assert_eq!(notes_views(&workspace, cx).len(), 1);

    // A hidden Notes panel is shown again rather than focused while out of the layout.
    let id = cx.read(|cx| workspace.read(cx).active_panel().unwrap());
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.hide_panel(id, window, cx)
    });
    assert!(cx.read(|cx| workspace.read(cx).is_hidden(id)));
    click(cx, "notes-button");
    assert!(cx.read(|cx| !workspace.read(cx).is_hidden(id)));
    assert_eq!(notes_views(&workspace, cx).len(), 1);
}

#[gpui::test]
fn palette_opens_notes(cx: &mut TestAppContext) {
    cx.update(plex::init);
    // Not the app's folder: its repo's worktrees (e.g. a task's `t-1/notes`) would match too,
    // as would a folder named after notes.
    let dir = TempDir::new();
    let root = dir.0.clone();
    let (workspaces, cx) =
        cx.add_window_view(|window, cx| Workspaces::new(Workspace::with_shell, root, window, cx));
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();

    cx.simulate_keystrokes("cmd-p");
    cx.simulate_input("notes");
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let workspace = cx.read(|cx| workspaces.read(cx).active_workspace().clone());
    assert_eq!(notes_views(&workspace, cx).len(), 1);
}

#[gpui::test]
fn add_edit_and_delete_notes(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    click(cx, "notes-button");
    let view = notes_views(&workspace, cx).pop().unwrap();

    add_note(&view, "Review", "Review the diff", cx);
    assert_eq!(cx.read(|cx| view.read(cx).editing()), None);
    assert_eq!(
        note_texts(&view, cx),
        [("Review".to_string(), "Review the diff".to_string())]
    );

    // Editing again continues where the text ends.
    let id = first_id(&view, cx);
    click(cx, &format!("note-title-{id}"));
    cx.simulate_input(" code");
    cx.simulate_keystrokes("escape");
    // New notes go on top.
    add_note(&view, "Tests", "Add tests", cx);
    assert_eq!(
        note_texts(&view, cx),
        [
            ("Tests".to_string(), "Add tests".to_string()),
            ("Review code".to_string(), "Review the diff".to_string()),
        ]
    );

    click(cx, &format!("note-delete-{id}"));
    assert_eq!(
        note_texts(&view, cx),
        [("Tests".to_string(), "Add tests".to_string())]
    );
}

#[gpui::test]
fn copy_puts_the_body_on_the_clipboard(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    click(cx, "notes-button");
    let view = notes_views(&workspace, cx).pop().unwrap();
    add_note(&view, "Prompt", "Explain this code", cx);

    let id = first_id(&view, cx);
    click(cx, &format!("note-copy-{id}"));
    let copied = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Explain this code"));
}

#[gpui::test]
fn send_pastes_the_body_into_the_terminal(cx: &mut TestAppContext) {
    let (workspace, cx) = open_workspace(cx);
    click(cx, "notes-button");
    let view = notes_views(&workspace, cx).pop().unwrap();
    add_note(&view, "Prompt", "plex-note-sent", cx);

    let id = first_id(&view, cx);
    click(cx, &format!("note-send-{id}"));
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panels()[0].view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        if screen.contains("plex-note-sent") {
            break;
        }
        assert!(Instant::now() < deadline, "note not sent:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn notes_and_their_panel_come_back_after_a_restart(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    let path = dir.0.join("notes.json");
    cx.update(plex::init);
    let global = cx.new(|cx| Notes::new(Vec::new(), Some(path.clone()), cx));
    cx.update(|cx| Notes::set_global(global, cx));
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    click(cx, "notes-button");
    let view = notes_views(&workspace, cx).pop().unwrap();
    add_note(&view, "Saved", "Kept between launches", cx);

    // Written once the debounce passes, off the UI thread.
    assert!(!path.exists());
    cx.executor().advance_clock(SAVE_DELAY);
    cx.run_until_parked();
    let (saved, problems) = notes::load(&path);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(
        saved
            .iter()
            .map(|note| (note.title.as_str(), note.body.as_str()))
            .collect::<Vec<_>>(),
        [("Saved", "Kept between launches")]
    );

    // The session keeps the panel; restored with notes read back from the file, it shows them.
    let state = cx.read(|cx| workspace.read(cx).snapshot(cx));
    assert!(state.panels.iter().any(|p| p.kind == PanelKind::Notes));
    let restored = cx.update(|window, cx| {
        let notes = cx.new(|cx| Notes::new(saved, Some(path.clone()), cx));
        Notes::set_global(notes, cx);
        let messages = cx.new(|_| plex::status::Messages::default());
        cx.new(|cx| Workspace::restore(&state, messages, window, cx))
    });
    let view = notes_views(&restored, cx)
        .pop()
        .expect("notes panel restored");
    assert_eq!(
        note_texts(&view, cx),
        [("Saved".to_string(), "Kept between launches".to_string())]
    );
}

#[gpui::test]
fn panels_in_two_workspaces_stay_in_sync(cx: &mut TestAppContext) {
    let other = TempDir::new();
    cx.update(plex::init);
    let (workspaces, cx) = cx.add_window_view(|window, cx| {
        Workspaces::new(Workspace::with_shell, working_dir(), window, cx)
    });
    cx.update(|window, _| window.activate_window());
    cx.run_until_parked();
    click(cx, "notes-button");
    let first = cx.read(|cx| workspaces.read(cx).workspaces()[0].clone());
    let first_view = notes_views(&first, cx).pop().unwrap();

    workspaces.update_in(cx, |workspaces, window, cx| {
        workspaces.open_workspace(other.0.clone(), window, cx)
    });
    cx.run_until_parked();
    click(cx, "notes-button");
    let second = cx.read(|cx| workspaces.read(cx).workspaces()[1].clone());
    let second_view = notes_views(&second, cx).pop().unwrap();
    add_note(&second_view, "Shared", "In both", cx);

    // The first workspace's panel shows the note added in the second, and its edits show there.
    let both = [("Shared".to_string(), "In both".to_string())];
    assert_eq!(note_texts(&first_view, cx), both);
    cx.simulate_keystrokes("ctrl-1");
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| workspaces.read(cx).active()), 0);
    let id = first_id(&first_view, cx);
    click(cx, &format!("note-body-{id}"));
    cx.simulate_keystrokes("cmd-a backspace");
    cx.simulate_input("Edited");
    cx.run_until_parked();
    assert_eq!(
        note_texts(&second_view, cx),
        [("Shared".to_string(), "Edited".to_string())]
    );
}
