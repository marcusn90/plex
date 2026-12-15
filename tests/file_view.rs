use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext, point, px};
use plex::Workspace;
use plex::file_view::{self, FileView, OpenInEditor, PickFile};
use plex::panel::PanelType;
use plex::task_view::TaskView;
use plex::terminal_view::TerminalView;

// A 20-line file in a fresh temp dir; the dir is removed when the test ends.
struct TempFile(PathBuf);

impl TempFile {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("plex-fv-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let text: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        std::fs::write(dir.join("main.rs"), text).unwrap();
        Self(dir.join("main.rs"))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

// "Open in Zed" requests: file and line.
type Opened = Rc<RefCell<Vec<(PathBuf, Option<u32>)>>>;

// Opens a preview of `path` at `target`; "Open in Zed" requests land in the returned list
// instead of running Zed (that's the workspace's job).
fn open_preview(
    path: PathBuf,
    target: Option<std::ops::RangeInclusive<u32>>,
    cx: &mut TestAppContext,
) -> (Entity<FileView>, Opened, &mut VisualTestContext) {
    cx.update(plex::init);
    let (view, cx) = cx.add_window_view(|_, cx| FileView::new(path, target, cx));
    let opened = Rc::new(RefCell::new(Vec::new()));
    let sink = opened.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &OpenInEditor, _| {
            sink.borrow_mut().push((event.path.clone(), event.line))
        })
        .detach()
    });
    cx.run_until_parked();
    (view, opened, cx)
}

fn hover(cx: &mut VisualTestContext, selector: &'static str) -> gpui::Point<gpui::Pixels> {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not rendered"))
        .center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    center
}

#[gpui::test]
fn open_in_zed_button_opens_first_target_line(cx: &mut TestAppContext) {
    let file = TempFile::new("top");
    let (view, opened, cx) = open_preview(file.0.clone(), Some(7..=9), cx);
    assert_eq!(cx.read(|cx| view.read(cx).lines().len()), 20);

    let button = hover(cx, "open-in-zed");
    assert!(cx.debug_bounds("tooltip-Open in Zed").is_some());
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*opened.borrow(), vec![(file.0.clone(), Some(7))]);
}

#[gpui::test]
fn hovered_line_has_its_own_open_in_zed_button(cx: &mut TestAppContext) {
    let file = TempFile::new("line");
    let (_view, opened, cx) = open_preview(file.0.clone(), None, cx);

    // Only the hovered line shows it.
    hover(cx, "file-line-2");
    assert!(cx.debug_bounds("open-line-in-zed-2").is_some());
    let button = hover(cx, "open-line-in-zed-2");
    assert!(cx.debug_bounds("tooltip-Open in Zed at line 3").is_some());
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*opened.borrow(), vec![(file.0.clone(), Some(3))]);
}

// A git repo in a fresh temp dir with a few tracked, untracked and ignored files.
struct TempRepo(PathBuf);

impl TempRepo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("plex-ff-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        for (file, text) in [
            ("src/main.rs", "fn main() {}\n"),
            ("src/lib.rs", "pub fn lib() {}\n"),
            ("notes.txt", "untracked\n"),
            ("debug.log", "ignored\n"),
            (".gitignore", "*.log\n"),
        ] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        // Untracked links: one to a file in the repo, one leading out of it.
        std::os::unix::fs::symlink("src/lib.rs", dir.join("link.rs")).unwrap();
        std::os::unix::fs::symlink("/etc/hosts", dir.join("out.txt")).unwrap();
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q"])
            .status()
            .unwrap();
        assert!(status.success());
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["add", "src", ".gitignore"])
            .status()
            .unwrap();
        assert!(status.success());
        // Git reports the resolved root (`/var` is a link to `/private/var` on macOS).
        Self(dir.canonicalize().unwrap())
    }
}

impl Drop for TempRepo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn finder_matches(view: &Entity<FileView>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let finder = view.read(cx).finder().expect("finder open").read(cx);
        finder
            .matches()
            .iter()
            .map(|path| path.to_string())
            .collect()
    })
}

fn finder_selected(view: &Entity<FileView>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| {
        let finder = view.read(cx).finder()?.read(cx);
        finder.selected().map(str::to_string)
    })
}

// Opens a preview of the repo's `src/main.rs` and its finder via the header button; picked
// files land in the returned list (showing them is the workspace's job).
fn open_finder<'a>(
    repo: &TempRepo,
    cx: &'a mut TestAppContext,
) -> (
    Entity<FileView>,
    Rc<RefCell<Vec<PathBuf>>>,
    &'a mut VisualTestContext,
) {
    let (view, _, cx) = open_preview(repo.0.join("src/main.rs"), None, cx);
    let picked = Rc::new(RefCell::new(Vec::new()));
    let sink = picked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PickFile, _| {
            sink.borrow_mut().push(event.0.clone())
        })
        .detach()
    });
    let button = hover(cx, "find-file");
    assert!(cx.debug_bounds("tooltip-Find file (⌘O)").is_some());
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    (view, picked, cx)
}

#[gpui::test]
fn finder_lists_repo_files_and_filters_as_you_type(cx: &mut TestAppContext) {
    let repo = TempRepo::new("filter");
    let (view, _, cx) = open_finder(&repo, cx);

    // Tracked and untracked, not ignored, nor a link leading out of the repo.
    let mut all = finder_matches(&view, cx);
    all.sort();
    assert_eq!(
        all,
        [
            ".gitignore",
            "link.rs",
            "notes.txt",
            "src/lib.rs",
            "src/main.rs"
        ]
    );

    cx.simulate_input("main");
    assert_eq!(finder_matches(&view, cx), ["src/main.rs"]);
    cx.simulate_input("zzz");
    assert!(finder_matches(&view, cx).is_empty());
    assert!(cx.debug_bounds("finder-message").is_some());
}

#[gpui::test]
fn finder_arrows_pick_and_enter_opens(cx: &mut TestAppContext) {
    let repo = TempRepo::new("enter");
    let (view, picked, cx) = open_finder(&repo, cx);

    cx.simulate_input("src");
    assert_eq!(finder_matches(&view, cx).len(), 2);
    let first = finder_selected(&view, cx).unwrap();
    cx.simulate_keystrokes("down");
    let second = finder_selected(&view, cx).unwrap();
    assert_ne!(first, second);
    // Wraps around.
    cx.simulate_keystrokes("down");
    assert_eq!(finder_selected(&view, cx).unwrap(), first);
    cx.simulate_keystrokes("up enter");
    cx.run_until_parked();

    assert_eq!(*picked.borrow(), vec![repo.0.join(&second)]);
    assert!(cx.read(|cx| view.read(cx).finder().is_none()));
}

#[gpui::test]
fn finder_row_click_opens_and_escape_dismisses(cx: &mut TestAppContext) {
    let repo = TempRepo::new("click");
    let (view, picked, cx) = open_finder(&repo, cx);

    cx.simulate_input("notes");
    let row = cx.debug_bounds("finder-row-0").unwrap().center();
    cx.simulate_click(row, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*picked.borrow(), vec![repo.0.join("notes.txt")]);
    assert!(cx.read(|cx| view.read(cx).finder().is_none()));

    let button = cx.debug_bounds("find-file").unwrap().center();
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).finder().is_some()));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).finder().is_none()));
    assert_eq!(picked.borrow().len(), 1);
}

#[gpui::test]
fn finder_click_outside_dismisses(cx: &mut TestAppContext) {
    let repo = TempRepo::new("outside");
    let (view, picked, cx) = open_finder(&repo, cx);

    // Inside (the search box) keeps it open.
    let input = cx.debug_bounds("finder-input").unwrap().center();
    cx.simulate_click(input, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).finder().is_some()));

    // Below the finder, over the file's lines.
    let view_bounds = cx.debug_bounds("file-view").unwrap();
    let below = gpui::point(view_bounds.center().x, view_bounds.bottom() - gpui::px(10.));
    assert!(below.y > cx.debug_bounds("file-finder").unwrap().bottom());
    cx.simulate_click(below, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).finder().is_none()));
    assert!(picked.borrow().is_empty());
}

#[gpui::test]
fn cmd_o_opens_a_file_panel_and_shows_the_picked_file(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    cx.simulate_keystrokes("cmd-o");
    cx.run_until_parked();
    let view = cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.view.clone().downcast::<FileView>().ok())
            .expect("file panel opened")
    });
    assert!(cx.debug_bounds("file-finder").is_some());

    // Tests run from the crate root, a git checkout.
    cx.simulate_input("cargo.toml");
    assert_eq!(finder_selected(&view, cx).as_deref(), Some("Cargo.toml"));
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();

    let (path, title, panels) = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let panel = workspace
            .panels()
            .iter()
            .find(|panel| panel.view.clone().downcast::<FileView>().is_ok())
            .unwrap();
        (
            view.read(cx).path().to_path_buf(),
            panel.title.to_string(),
            workspace.panels().len(),
        )
    });
    assert!(path.ends_with("Cargo.toml"));
    assert_eq!(title, "Cargo.toml");
    assert!(cx.read(|cx| view.read(cx).lines().len()) > 0);

    // Again: reuses the open preview.
    cx.simulate_keystrokes("cmd-o");
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).finder().is_some()));
    assert_eq!(cx.read(|cx| workspace.read(cx).panels().len()), panels);
}

fn line_center(cx: &mut VisualTestContext, ix: usize) -> gpui::Point<gpui::Pixels> {
    let selector: &'static str = format!("file-line-{ix}").leak();
    cx.debug_bounds(selector).unwrap().center()
}

fn click_line(cx: &mut VisualTestContext, ix: usize, modifiers: Modifiers) {
    let center = line_center(cx, ix);
    cx.simulate_click(center, modifiers);
    cx.run_until_parked();
}

fn selection(
    view: &Entity<FileView>,
    cx: &mut VisualTestContext,
) -> Option<std::ops::RangeInclusive<u32>> {
    cx.read(|cx| view.read(cx).selection())
}

fn actions_shown(view: &Entity<FileView>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| view.read(cx).selection_actions_shown())
}

#[gpui::test]
fn click_and_shift_click_select_lines_and_cmd_c_copies(cx: &mut TestAppContext) {
    let file = TempFile::new("select");
    let (view, _, cx) = open_preview(file.0.clone(), None, cx);
    assert_eq!(selection(&view, cx), None);
    assert!(!actions_shown(&view, cx));

    click_line(cx, 2, Modifiers::none());
    assert_eq!(selection(&view, cx), Some(3..=3));
    assert!(actions_shown(&view, cx));

    // Shift-click extends from the first click, also upwards.
    click_line(cx, 4, Modifiers::shift());
    assert_eq!(selection(&view, cx), Some(3..=5));
    click_line(cx, 0, Modifiers::shift());
    assert_eq!(selection(&view, cx), Some(1..=3));

    cx.simulate_keystrokes("cmd-c");
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some("line 1\nline 2\nline 3"));

    // A plain click elsewhere starts over; on the selected line it clears.
    click_line(cx, 9, Modifiers::none());
    assert_eq!(selection(&view, cx), Some(10..=10));
    click_line(cx, 9, Modifiers::none());
    assert_eq!(selection(&view, cx), None);
    assert!(!actions_shown(&view, cx));
}

#[gpui::test]
fn dragging_selects_lines_and_escape_clears(cx: &mut TestAppContext) {
    let file = TempFile::new("drag");
    let (view, _, cx) = open_preview(file.0.clone(), Some(2..=2), cx);

    let from = line_center(cx, 5);
    let to = line_center(cx, 8);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(selection(&view, cx), Some(6..=9));
    assert!(actions_shown(&view, cx));

    // Moving without the button held doesn't change it.
    cx.simulate_mouse_move(from, None, Modifiers::none());
    assert_eq!(selection(&view, cx), Some(6..=9));

    cx.simulate_keystrokes("escape");
    assert_eq!(selection(&view, cx), None);
    assert!(!actions_shown(&view, cx));
}

#[gpui::test]
fn clicking_open_in_zed_on_a_line_does_not_select_it(cx: &mut TestAppContext) {
    let file = TempFile::new("zed-click");
    let (view, opened, cx) = open_preview(file.0.clone(), None, cx);
    hover(cx, "file-line-2");
    let button = hover(cx, "open-line-in-zed-2");
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(opened.borrow().len(), 1);
    assert_eq!(selection(&view, cx), None);
}

#[gpui::test]
fn opening_another_file_clears_the_selection(cx: &mut TestAppContext) {
    let file = TempFile::new("reopen");
    let (view, _, cx) = open_preview(file.0.clone(), None, cx);
    click_line(cx, 3, Modifiers::none());
    assert!(selection(&view, cx).is_some());

    let path = file.0.clone();
    view.update(cx, |view, cx| view.open(path, Some(1..=1), cx));
    cx.run_until_parked();
    assert_eq!(selection(&view, cx), None);
    assert!(!actions_shown(&view, cx));
}

#[test]
fn lines_message_has_path_line_numbers_and_code_block() {
    let code = vec!["fn a() {}".to_string(), "// ``` x".to_string()];
    assert_eq!(
        file_view::lines_message("src/a.rs", &(3..=4), &code),
        "src/a.rs:3-4\n````rs\nfn a() {}\n// ``` x\n````\n"
    );
    // One line; an odd extension isn't put on the fence line.
    let code = vec!["x".to_string()];
    assert_eq!(
        file_view::lines_message("notes.t xt", &(7..=7), &code),
        "notes.t xt:7\n```\nx\n```\n"
    );
}

// A workspace (its first panel a terminal) previewing the crate's `Cargo.toml`.
fn workspace_with_preview(
    cx: &mut TestAppContext,
) -> (Entity<Workspace>, Entity<FileView>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let path = cx.read(|cx| workspace.read(cx).root().join("Cargo.toml"));
    assert!(path.is_file(), "tests run from the crate root");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_file(path, None, window, cx)
    });
    cx.run_until_parked();
    let view = cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap().view.clone();
        panel.downcast::<FileView>().unwrap()
    });
    (workspace, view, cx)
}

fn wait_for_terminal(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, needle: &str) {
    wait_for_terminal_at(workspace, 0, cx, needle);
}

// Waits for `needle` on the screen of the workspace's `ix`-th panel, a terminal.
fn wait_for_terminal_at(
    workspace: &Entity<Workspace>,
    ix: usize,
    cx: &mut VisualTestContext,
    needle: &str,
) {
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panels()[ix].view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        // Rows are padded to the terminal's width, so joined they also find text the terminal
        // wrapped onto the next row (a long path, e.g. from a deeply nested worktree).
        if screen.contains(needle) || screen.replace('\n', "").contains(needle) {
            return;
        }
        assert!(Instant::now() < deadline, "{needle:?} not sent:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn cmd_enter_sends_selected_lines_to_the_terminal(cx: &mut TestAppContext) {
    let (workspace, view, cx) = workspace_with_preview(cx);
    click_line(cx, 0, Modifiers::none());
    click_line(cx, 1, Modifiers::shift());
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();

    // Focus moves to the terminal so the user can type their question right away.
    let focused = cx.update(|window, cx| {
        workspace.read(cx).panels()[0]
            .focus_handle
            .is_focused(window)
    });
    assert!(focused);
    // The path is relative to the workspace.
    wait_for_terminal(&workspace, cx, "Cargo.toml:1-2");
    wait_for_terminal(&workspace, cx, "name = \"plex\"");
    // Done with these lines once they're sent.
    assert_eq!(selection(&view, cx), None);
}

// The path goes relative to the folder of the terminal it's sent to, where an agent reads it;
// a file outside that folder (e.g. in another repo of the workspace) goes with its full path.
#[gpui::test]
fn sent_path_is_relative_to_the_terminal_folder(cx: &mut TestAppContext) {
    let (workspace, _view, cx) = workspace_with_preview(cx);
    let root = cx.read(|cx| workspace.read(cx).root().to_path_buf());
    let src = root.join("src");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.new_terminal_in(src, window, cx)
    });
    cx.run_until_parked();
    let terminal = cx.read(|cx| workspace.read(cx).panels().len() - 1);
    let cargo = root.join("Cargo.toml");
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_file(cargo.clone(), None, window, cx)
    });
    cx.run_until_parked();
    click_line(cx, 0, Modifiers::none());
    cx.simulate_keystrokes("cmd-enter");
    cx.run_until_parked();
    wait_for_terminal_at(&workspace, terminal, cx, &format!("{}:1", cargo.display()));
}

#[gpui::test]
fn send_button_by_the_pointer_sends_the_lines(cx: &mut TestAppContext) {
    let (workspace, view, cx) = workspace_with_preview(cx);
    let line = cx.debug_bounds("file-line-0").unwrap();
    let release = point(line.left() + px(60.), line.center().y);
    cx.simulate_click(release, Modifiers::none());
    cx.run_until_parked();
    let actions = cx.debug_bounds("file-selection-actions").unwrap();
    assert!(actions.left() > release.x && actions.left() < release.x + px(30.));
    assert!((actions.center().y - release.y).abs() < px(10.));

    let send = hover(cx, "file-selection-send");
    assert!(cx.debug_bounds("tooltip-Send to agent (⌘↩)").is_some());
    cx.simulate_click(send, Modifiers::none());
    cx.run_until_parked();
    wait_for_terminal(&workspace, cx, "Cargo.toml:1");
    wait_for_terminal(&workspace, cx, "[package]");
    assert_eq!(selection(&view, cx), None);
    assert!(!actions_shown(&view, cx));
}

// Selected lines (e.g. a backlog item) start New task's form, saying where they're from.
#[gpui::test]
fn new_task_button_by_the_pointer_fills_new_tasks_summary(cx: &mut TestAppContext) {
    let (workspace, view, cx) = workspace_with_preview(cx);
    let path = cx.read(|cx| workspace.read(cx).root().join("Cargo.toml"));
    click_line(cx, 0, Modifiers::none());
    click_line(cx, 1, Modifiers::shift());
    let button = hover(cx, "file-selection-task");
    assert!(
        cx.debug_bounds("tooltip-New task from lines (⇧⌘T)")
            .is_some()
    );
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();

    let summary = cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap();
        assert_eq!(panel.kind, PanelType::Task);
        let form = panel.view.clone().downcast::<TaskView>().unwrap();
        form.read(cx).summary(cx).to_string()
    });
    let lines = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = lines.lines().take(2).collect();
    let from = format!("From {}:1-2", path.display());
    assert_eq!(summary, format!("{}\n\n{from}", lines.join("\n")));
    // The lines stay selected; the buttons are done.
    assert_eq!(selection(&view, cx), Some(1..=2));
    assert!(!actions_shown(&view, cx));
}

#[gpui::test]
fn copy_button_by_the_pointer_copies_the_lines(cx: &mut TestAppContext) {
    let file = TempFile::new("copy-button");
    let (view, _, cx) = open_preview(file.0.clone(), None, cx);
    click_line(cx, 4, Modifiers::none());
    let copy = hover(cx, "file-selection-copy");
    assert!(cx.debug_bounds("tooltip-Copy lines (⌘C)").is_some());
    cx.simulate_click(copy, Modifiers::none());
    cx.run_until_parked();
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some("line 5"));
    // The lines stay selected, e.g. to send them too.
    assert_eq!(selection(&view, cx), Some(5..=5));
    assert!(!actions_shown(&view, cx));
}

#[gpui::test]
fn markdown_file_toggles_to_a_rendered_preview(cx: &mut TestAppContext) {
    let file = TempFile::new("md");
    let dir = file.0.parent().unwrap().to_path_buf();
    std::fs::write(
        dir.join("README.md"),
        "# Title\n\n[main](main.rs)\n\n- one\n- two\n",
    )
    .unwrap();
    let (view, _, cx) = open_preview(dir.join("README.md"), None, cx);
    let picked = Rc::new(RefCell::new(Vec::new()));
    let sink = picked.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &PickFile, _| {
            sink.borrow_mut().push(event.0.clone())
        })
        .detach()
    });

    // Lines first; the button switches to the preview.
    assert!(cx.read(|cx| view.read(cx).is_markdown() && !view.read(cx).previewing()));
    let button = hover(cx, "toggle-markdown");
    assert!(cx.debug_bounds("tooltip-Preview Markdown").is_some());
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).previewing()));
    assert_eq!(cx.read(|cx| view.read(cx).markdown_blocks().len()), 4);
    assert!(cx.debug_bounds("markdown-preview").is_some());

    // A relative link opens that file in the preview.
    let link = cx.debug_bounds("markdown-block-1").unwrap();
    let at = point(link.left() + px(20.), link.center().y);
    cx.simulate_click(at, Modifiers::none());
    cx.run_until_parked();
    assert_eq!(*picked.borrow(), vec![file.0.canonicalize().unwrap()]);

    // And back to the lines.
    let button = hover(cx, "toggle-markdown");
    assert!(cx.debug_bounds("tooltip-Show source").is_some());
    cx.simulate_click(button, Modifiers::none());
    cx.run_until_parked();
    assert!(cx.read(|cx| !view.read(cx).previewing()));
}

#[gpui::test]
fn other_files_have_no_markdown_preview(cx: &mut TestAppContext) {
    let file = TempFile::new("not-md");
    let (view, _, cx) = open_preview(file.0.clone(), None, cx);
    assert!(cx.read(|cx| !view.read(cx).is_markdown()));
    assert!(cx.debug_bounds("toggle-markdown").is_none());
}
