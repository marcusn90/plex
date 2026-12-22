use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AppContext, ClipboardItem, Entity, Focusable, Modifiers, MouseButton, Pixels, Point,
    ScrollDelta, ScrollWheelEvent, TestAppContext, VisualContext, VisualTestContext, point, px,
};
use plex::Workspace;
use plex::diff_view::{Copy, DiffView, OpenFolder, Refresh, SendSelection};
use plex::file_view::FileView;
use plex::git::{DiffMode, LineKind};
use plex::layout::Layout;
use plex::review::Review;
use plex::status::Level;
use plex::terminal_view::TerminalView;
use plex::text_input::Paste;
use plex::workspace::{ClosePanel, MAX_PANELS_PER_KIND, NewDiff, NewTerminal};

// Fresh empty dir per test; removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-diff-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Identity and signing passed inline so tests don't depend on the user's git config.
fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["-c", "user.name=plex", "-c", "user.email=plex@test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .output()
        .unwrap();
    assert!(status.status.success(), "git {args:?} failed: {status:?}");
}

fn repo_with_commit() -> TempDir {
    let dir = TempDir::new();
    git(&dir.0, &["init", "-q"]);
    std::fs::write(dir.0.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    git(&dir.0, &["add", "a.txt"]);
    git(&dir.0, &["commit", "-q", "-m", "init"]);
    dir
}

fn open_diff<'a>(
    cx: &'a mut TestAppContext,
    repo: &Path,
) -> (Entity<DiffView>, &'a mut VisualTestContext) {
    let (view, cx) = open_diff_collapsed(cx, repo);
    expand_all(&view, cx);
    (view, cx)
}

fn open_diff_collapsed<'a>(
    cx: &'a mut TestAppContext,
    repo: &Path,
) -> (Entity<DiffView>, &'a mut VisualTestContext) {
    cx.update(plex::init);
    let repo = repo.to_path_buf();
    let (view, cx) = cx.add_window_view(|_, cx| {
        let review = cx.new(|_| Review::new(repo));
        DiffView::new(review, cx)
    });
    cx.update(|window, cx| window.focus(&view.focus_handle(cx)));
    cx.run_until_parked();
    (view, cx)
}

// Diffs open with every file collapsed; most tests want to see the lines.
fn expand_all(view: &Entity<DiffView>, cx: &mut VisualTestContext) {
    let collapsed = cx.read(|cx| {
        let view = view.read(cx);
        !view.lines().is_empty() && view.all_collapsed()
    });
    if collapsed {
        let center = cx.debug_bounds("diff-toggle-all").unwrap().center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    }
}

fn texts(view: &Entity<DiffView>, cx: &mut VisualTestContext, kind: LineKind) -> Vec<String> {
    cx.read(|cx| {
        view.read(cx)
            .lines()
            .iter()
            .filter(|line| line.kind == kind)
            .map(|line| line.text.clone())
            .collect()
    })
}

#[gpui::test]
fn shows_modified_and_untracked_files(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(repo.0.join("new.txt"), "fresh\n").unwrap();

    let (view, cx) = open_diff(cx, &repo.0);
    assert!(cx.read(|cx| view.read(cx).error().is_none()));
    assert_eq!(texts(&view, cx, LineKind::Removed), ["-two"]);
    assert_eq!(texts(&view, cx, LineKind::Added), ["+2", "+fresh"]);
    assert_eq!(
        texts(&view, cx, LineKind::File),
        [
            "diff --git a/a.txt b/a.txt",
            "diff --git a/new.txt b/new.txt"
        ]
    );
    assert!(cx.debug_bounds("diff").is_some());
}

#[gpui::test]
fn staged_changes_are_included(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    git(&repo.0, &["add", "a.txt"]);

    let (view, cx) = open_diff(cx, &repo.0);
    assert_eq!(texts(&view, cx, LineKind::Added), ["+four"]);
}

#[gpui::test]
fn repo_without_commits(cx: &mut TestAppContext) {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q"]);
    std::fs::write(repo.0.join("staged.txt"), "s\n").unwrap();
    git(&repo.0, &["add", "staged.txt"]);
    std::fs::write(repo.0.join("loose.txt"), "l\n").unwrap();

    let (view, cx) = open_diff(cx, &repo.0);
    assert!(cx.read(|cx| view.read(cx).error().is_none()));
    assert_eq!(texts(&view, cx, LineKind::Added), ["+s", "+l"]);
}

#[gpui::test]
fn refresh_picks_up_new_changes(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    let (view, cx) = open_diff(cx, &repo.0);
    assert!(cx.read(|cx| view.read(cx).lines().is_empty()));

    std::fs::write(repo.0.join("a.txt"), "changed\n").unwrap();
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert_eq!(texts(&view, cx, LineKind::Added), ["+changed"]);
}

#[gpui::test]
fn not_a_repo_shows_error(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    // Stop git from finding a repo above the temp dir.
    std::fs::write(dir.0.join(".git"), "gitdir: missing").unwrap();

    let (view, cx) = open_diff(cx, &dir.0);
    let error = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert!(error.is_some_and(|error| !error.is_empty()));
}

#[gpui::test]
fn new_diff_action_opens_panel(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    let (split, title, is_diff) = cx.read(|cx| {
        let workspace = workspace.read(cx);
        let panel = workspace.panel(2).unwrap();
        (
            matches!(workspace.layout(), Some(Layout::Split { .. })),
            workspace.heading(panel),
            panel.view.clone().downcast::<DiffView>().is_ok(),
        )
    });
    assert!(split);
    // Tests run from the crate root, the app's working directory (not named `plex` in a
    // worktree checkout).
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).file_name().unwrap();
    assert_eq!(title, format!("Diff · {}", folder.to_string_lossy()));
    assert!(is_diff);
    assert!(cx.debug_bounds("diff").is_some());
}

#[gpui::test]
fn diff_panel_count_is_limited_separately(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    for _ in 0..MAX_PANELS_PER_KIND + 1 {
        cx.dispatch_action(NewDiff);
        cx.run_until_parked();
    }
    // The starting terminal plus the maximum number of diffs; the extra one was refused.
    assert_eq!(
        cx.read(|cx| workspace.read(cx).panels().len()),
        MAX_PANELS_PER_KIND + 1
    );
    assert_eq!(errors(&workspace, cx).len(), 1);

    // Terminals have their own limit, so one more still opens.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(
        cx.read(|cx| workspace.read(cx).panels().len()),
        MAX_PANELS_PER_KIND + 2
    );
}

#[gpui::test]
fn file_diff_collapses_and_expands(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(repo.0.join("new.txt"), "fresh\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);

    let visible = |cx: &mut VisualTestContext| -> Vec<String> {
        cx.read(|cx| {
            view.read(cx)
                .visible_lines()
                .filter(|line| matches!(line.kind, LineKind::Added | LineKind::Removed))
                .map(|line| line.text.clone())
                .collect()
        })
    };
    let click = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    };
    assert_eq!(visible(cx), ["-two", "+2", "+fresh"]);

    // a.txt's header is the first line.
    click(cx, "diff-file-0");
    assert_eq!(visible(cx), ["+fresh"]);

    // Collapsed state is kept across refreshes.
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert_eq!(visible(cx), ["+fresh"]);

    click(cx, "diff-file-0");
    assert_eq!(visible(cx), ["-two", "+2", "+fresh"]);
}

#[gpui::test]
fn files_start_collapsed_with_added_and_removed_counts(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    let (view, cx) = open_diff_collapsed(cx, &repo.0);
    assert!(cx.read(|cx| view.read(cx).all_collapsed()));
    assert!(visible_changes(&view, cx).is_empty());
    assert!(cx.debug_bounds("diff-file-counts-0").is_some());

    // An expanded file stays expanded across refreshes, while a newly changed file starts
    // collapsed.
    let center = cx.debug_bounds("diff-file-0").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
    std::fs::write(repo.0.join("new.txt"), "fresh\n").unwrap();
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert_eq!(visible_changes(&view, cx), ["-two", "+2"]);
    assert_eq!(texts(&view, cx, LineKind::Added), ["+2", "+fresh"]);
}

// Changed lines currently shown, in order.
fn visible_changes(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        view.read(cx)
            .visible_lines()
            .filter(|line| matches!(line.kind, LineKind::Added | LineKind::Removed))
            .map(|line| line.text.clone())
            .collect()
    })
}

fn repo_with_two_changed_files() -> TempDir {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(repo.0.join("new.txt"), "Fresh\n").unwrap();
    repo
}

#[gpui::test]
fn filter_by_line_content_and_path(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);

    cx.simulate_keystrokes("cmd-f");
    // Case-insensitive match on a changed line keeps only new.txt.
    cx.simulate_input("fresh");
    assert_eq!(cx.read(|cx| view.read(cx).query().to_string()), "fresh");
    assert_eq!(visible_changes(&view, cx), ["+Fresh"]);

    // Path match keeps the whole file.
    cx.simulate_keystrokes("backspace backspace backspace backspace backspace");
    cx.simulate_input("a.txt");
    assert_eq!(visible_changes(&view, cx), ["-two", "+2"]);

    // Headers match on the path they show, not the `diff --git a/.. b/..` text around it.
    for query in ["git", "a/new"] {
        cx.simulate_keystrokes("escape");
        cx.simulate_keystrokes("cmd-f");
        cx.simulate_input(query);
        assert!(visible_changes(&view, cx).is_empty(), "{query}");
    }
    assert!(cx.debug_bounds("diff").is_some());

    // Escape clears the filter and shows everything again.
    cx.simulate_keystrokes("escape");
    assert_eq!(cx.read(|cx| view.read(cx).query().to_string()), "");
    assert_eq!(visible_changes(&view, cx), ["-two", "+2", "+Fresh"]);
}

#[gpui::test]
fn filter_focuses_on_click_and_accepts_paste(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);

    let center = cx.debug_bounds("diff-filter").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.write_to_clipboard(ClipboardItem::new_string("new.txt\n".into()));
    cx.dispatch_action(Paste);
    cx.run_until_parked();

    assert_eq!(cx.read(|cx| view.read(cx).query().to_string()), "new.txt");
    assert_eq!(visible_changes(&view, cx), ["+Fresh"]);
}

#[gpui::test]
fn filter_ignores_enter_and_tab(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);

    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("new");
    cx.simulate_keystrokes("enter tab");
    cx.simulate_input(".txt");
    assert_eq!(cx.read(|cx| view.read(cx).query().to_string()), "new.txt");
    assert_eq!(visible_changes(&view, cx), ["+Fresh"]);
}

#[gpui::test]
fn copy_button_copies_file_path(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);

    // a.txt's header is the first line; new.txt's is the next File line.
    let new_ix = cx.read(|cx| {
        let lines = view.read(cx).lines();
        (1..lines.len())
            .find(|&ix| lines[ix].kind == LineKind::File)
            .unwrap()
    });
    // debug_bounds wants a &'static str; leaking a short test string is fine.
    let click = |cx: &mut VisualTestContext, selector: String| {
        let center = cx
            .debug_bounds(Box::leak(selector.into_boxed_str()))
            .unwrap()
            .center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    };

    click(cx, "diff-copy-0".into());
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some("a.txt"));
    // The click copied only; the file stays expanded.
    assert_eq!(visible_changes(&view, cx), ["-two", "+2", "+Fresh"]);

    click(cx, format!("diff-copy-{new_ix}"));
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some("new.txt"));
}

#[gpui::test]
fn open_button_shows_file_in_preview(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let repo_path = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_diff(repo_path, window, cx)
    });
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap().view.clone();
        panel.downcast::<DiffView>().unwrap()
    });
    expand_all(&diff, cx);

    let center = cx.debug_bounds("diff-open-0").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();

    let path = cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.view.clone().downcast::<FileView>().ok())
            .map(|view| view.read(cx).path().to_path_buf())
    });
    assert_eq!(path, Some(repo.0.join("a.txt")));
    // The click opened only; the file stays expanded.
    assert_eq!(visible_changes(&diff, cx), ["-two", "+2", "+Fresh"]);
}

#[gpui::test]
fn file_header_spans_panel_width(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (_view, cx) = open_diff(cx, &repo.0);

    let panel = cx.debug_bounds("diff").unwrap();
    let header = cx.debug_bounds("diff-file-0").unwrap();
    let copy = cx.debug_bounds("diff-copy-0").unwrap();
    assert_eq!(header.size.width, panel.size.width);
    // Copy button sits at the right edge, not right after the file name.
    assert!(copy.right() > panel.right() - gpui::px(40.));
}

#[gpui::test]
fn file_header_label_is_vertically_centered(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (_view, cx) = open_diff(cx, &repo.0);

    let header = cx.debug_bounds("diff-file-0").unwrap();
    let label = cx.debug_bounds("diff-file-label-0").unwrap();
    assert!(label.size.height < header.size.height);
    assert!((label.center().y - header.center().y).abs() < gpui::px(0.5));
}

fn scroll_right(cx: &mut VisualTestContext, by: f32) {
    let position = cx.debug_bounds("diff").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(-by), px(0.))),
        modifiers: Modifiers::none(),
        ..Default::default()
    });
    cx.run_until_parked();
}

#[gpui::test]
fn long_lines_scroll_horizontally(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(
        repo.0.join("a.txt"),
        format!("one\n{}\nthree\n", "x".repeat(1000)),
    )
    .unwrap();
    let (_view, cx) = open_diff(cx, &repo.0);
    let panel = cx.debug_bounds("diff").unwrap();

    // Any non-header row; line 1 is the `index ...` line.
    let line_left = |cx: &mut VisualTestContext| cx.debug_bounds("diff-line-1").unwrap().left();

    scroll_right(cx, 300.);
    assert_eq!(line_left(cx), panel.left() - px(300.));
    // Rows widen by the offset, so backgrounds still reach the panel's right edge.
    assert_eq!(
        cx.debug_bounds("diff-line-1").unwrap().right(),
        panel.right()
    );
    // File headers stay in place, copy button included.
    let header = cx.debug_bounds("diff-file-0").unwrap();
    assert_eq!(
        (header.left(), header.right()),
        (panel.left(), panel.right())
    );
    assert!(cx.debug_bounds("diff-copy-0").unwrap().right() <= panel.right());

    // Scrolling stops once the end of the longest line (1000 chars) is in view.
    scroll_right(cx, 100_000.);
    let scrolled = panel.left() - line_left(cx);
    let content = scrolled + panel.size.width;
    assert!(content > px(5000.) && content < px(10_000.), "{content:?}");
    scroll_right(cx, 100.);
    assert_eq!(panel.left() - line_left(cx), scrolled);
    assert_eq!(cx.debug_bounds("diff-file-0").unwrap().left(), panel.left());
}

#[gpui::test]
fn short_lines_do_not_scroll_horizontally(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (_view, cx) = open_diff(cx, &repo.0);
    let panel = cx.debug_bounds("diff").unwrap();

    scroll_right(cx, 300.);
    assert_eq!(cx.debug_bounds("diff-file-0").unwrap().left(), panel.left());
}

#[gpui::test]
fn files_follow_each_other_without_gap(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);
    let second = cx.read(|cx| {
        let lines = view.read(cx).lines();
        (1..lines.len())
            .find(|&ix| lines[ix].kind == LineKind::File)
            .unwrap()
    });
    // debug_bounds wants a &'static str; leaking a short test string is fine.
    let bounds = |cx: &mut VisualTestContext, selector: String| {
        cx.debug_bounds(Box::leak(selector.into_boxed_str()))
            .unwrap()
    };
    let last_line_of_first = bounds(cx, format!("diff-line-{}", second - 1));
    let second_header = bounds(cx, format!("diff-file-{second}"));
    assert_eq!(second_header.top(), last_line_of_first.bottom());
    let filter = cx.debug_bounds("diff-filter").unwrap();
    assert_eq!(
        cx.debug_bounds("diff-file-0").unwrap().top(),
        filter.bottom()
    );
}

#[gpui::test]
fn filter_input_has_search_icon(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    let (_view, cx) = open_diff(cx, &repo.0);
    let filter = cx.debug_bounds("diff-filter").unwrap();
    let icon = cx.debug_bounds("diff-filter-icon").unwrap();
    assert!(filter.contains(&icon.center()));
    // Leading the input, before the placeholder text.
    assert!(icon.left() < filter.left() + px(20.));
}

#[gpui::test]
fn toggle_all_collapses_and_expands_every_file(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (view, cx) = open_diff(cx, &repo.0);
    let click_toggle = |cx: &mut VisualTestContext| {
        let center = cx.debug_bounds("diff-toggle-all").unwrap().center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    };

    click_toggle(cx);
    assert!(cx.read(|cx| view.read(cx).all_collapsed()));
    assert!(visible_changes(&view, cx).is_empty());
    // Headers stay visible.
    let headers = cx.read(|cx| {
        view.read(cx)
            .visible_lines()
            .filter(|line| line.kind == LineKind::File)
            .count()
    });
    assert_eq!(headers, 2);

    click_toggle(cx);
    assert_eq!(visible_changes(&view, cx), ["-two", "+2", "+Fresh"]);

    // With one file already collapsed, the button collapses the rest rather than expanding.
    let center = cx.debug_bounds("diff-file-0").unwrap().center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
    click_toggle(cx);
    assert!(cx.read(|cx| view.read(cx).all_collapsed()));
}

#[gpui::test]
fn diff_icon_buttons_have_tooltips(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (_view, cx) = open_diff(cx, &repo.0);
    // Tooltips appear after a hover delay, so hover then advance the clock past it.
    let hover = |cx: &mut VisualTestContext, selector: &'static str| {
        let center = cx.debug_bounds(selector).unwrap().center();
        cx.simulate_mouse_move(center, None, Modifiers::none());
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(2));
        cx.run_until_parked();
    };

    hover(cx, "diff-copy-0");
    assert!(cx.debug_bounds("tooltip-Copy path").is_some());

    hover(cx, "diff-toggle-all");
    assert!(cx.debug_bounds("tooltip-Collapse all files").is_some());
}

// The file watcher runs on a real OS thread, so poll in real time while advancing the fake
// clock past the refresh debounce.
fn wait_until(
    view: &Entity<DiffView>,
    cx: &mut VisualTestContext,
    what: &str,
    done: impl Fn(&DiffView) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        cx.executor()
            .advance_clock(std::time::Duration::from_millis(500));
        cx.run_until_parked();
        if cx.read(|cx| done(view.read(cx))) {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {what}"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

#[gpui::test]
fn diff_follows_file_edits_and_commits_without_manual_refresh(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    let (view, cx) = open_diff(cx, &repo.0);
    assert!(cx.read(|cx| view.read(cx).lines().is_empty()));

    std::fs::write(repo.0.join("a.txt"), "edited\n").unwrap();
    wait_until(&view, cx, "the edit to show up", |view| {
        view.lines().iter().any(|line| line.text == "+edited")
    });

    // Committing (e.g. from the in-app terminal) only touches .git/; the diff must clear.
    git(&repo.0, &["commit", "-q", "-am", "edit"]);
    wait_until(&view, cx, "the diff to clear after commit", |view| {
        view.lines().is_empty()
    });
}

// Two files with enough changed lines that the diff is taller than the window.
fn repo_with_two_long_files() -> TempDir {
    let repo = repo_with_commit();
    let long: String = (0..200).map(|n| format!("line {n}\n")).collect();
    std::fs::write(repo.0.join("a.txt"), &long).unwrap();
    std::fs::write(repo.0.join("b.txt"), &long).unwrap();
    repo
}

fn scroll_down(cx: &mut VisualTestContext, by: Pixels) {
    let position = cx.debug_bounds("diff").unwrap().center();
    cx.simulate_event(ScrollWheelEvent {
        position,
        delta: ScrollDelta::Pixels(point(px(0.), -by)),
        modifiers: Modifiers::none(),
        ..Default::default()
    });
    cx.run_until_parked();
}

fn second_file_row(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| {
        let lines = view.read(cx).lines();
        (1..lines.len())
            .find(|&ix| lines[ix].kind == LineKind::File)
            .unwrap()
    })
}

const ROW: Pixels = px(18.);

#[gpui::test]
fn file_header_stays_pinned_while_its_lines_scroll(cx: &mut TestAppContext) {
    let repo = repo_with_two_long_files();
    let (view, cx) = open_diff(cx, &repo.0);
    let sticky = |cx: &mut VisualTestContext| cx.read(|cx| view.read(cx).sticky_header());
    assert_eq!(sticky(cx), None);

    scroll_down(cx, ROW * 10.);
    assert_eq!(sticky(cx), Some((0, px(0.))));
    let filter = cx.debug_bounds("diff-filter").unwrap();
    let pinned = cx.debug_bounds("diff-sticky-file-0").unwrap();
    assert_eq!(pinned.top(), filter.bottom());
    assert_eq!(pinned.size.height, ROW);

    // The next file's header pushes the pinned one up as it arrives...
    let second = second_file_row(&view, cx);
    scroll_down(cx, ROW * (second as f32 - 11.) + px(5.));
    assert_eq!(sticky(cx), Some((0, px(-5.))));
    // ...and then takes its place.
    scroll_down(cx, ROW * 3.);
    assert_eq!(sticky(cx), Some((second, px(0.))));
    let pinned = cx.debug_bounds(Box::leak(
        format!("diff-sticky-file-{second}").into_boxed_str(),
    ));
    assert_eq!(pinned.unwrap().top(), filter.bottom());
}

#[gpui::test]
fn clicking_pinned_header_collapses_file_and_shows_its_header(cx: &mut TestAppContext) {
    let repo = repo_with_two_long_files();
    let (view, cx) = open_diff(cx, &repo.0);
    scroll_down(cx, ROW * 10.);

    let pinned = cx.debug_bounds("diff-sticky-file-0").unwrap().center();
    cx.simulate_click(pinned, Modifiers::none());
    cx.run_until_parked();

    let visible_files = cx.read(|cx| {
        view.read(cx)
            .visible_lines()
            .filter(|line| line.kind == LineKind::File)
            .count()
    });
    assert_eq!(visible_files, 2);
    // Back at the collapsed file's header instead of somewhere inside the next file.
    assert_eq!(cx.read(|cx| view.read(cx).sticky_header()), None);
    let filter = cx.debug_bounds("diff-filter").unwrap();
    assert_eq!(
        cx.debug_bounds("diff-file-0").unwrap().top(),
        filter.bottom()
    );
}

fn line_center(cx: &mut VisualTestContext, ix: usize) -> Point<Pixels> {
    let selector: &'static str = format!("diff-line-{ix}").leak();
    cx.debug_bounds(selector).unwrap().center()
}

fn click_line(cx: &mut VisualTestContext, ix: usize, modifiers: Modifiers) {
    let center = line_center(cx, ix);
    cx.simulate_click(center, modifiers);
    cx.run_until_parked();
}

fn selected_text(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| view.read(cx).selected_text())
}

// Index of the first line with this text.
fn line_ix(view: &Entity<DiffView>, cx: &mut VisualTestContext, text: &str) -> usize {
    cx.read(|cx| {
        view.read(cx)
            .lines()
            .iter()
            .position(|line| line.text == text)
            .unwrap()
    })
}

#[gpui::test]
fn click_and_shift_click_select_lines_to_copy(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    let removed = line_ix(&view, cx, "-two");
    let hunk = texts(&view, cx, LineKind::Hunk)[0].clone();

    click_line(cx, removed, Modifiers::none());
    click_line(cx, removed + 1, Modifiers::shift());
    cx.run_until_parked();

    // Prefixed with the path and hunk header, since the selection starts inside the file.
    let expected = format!("a.txt\n{hunk}\n-two\n+2");
    assert_eq!(selected_text(&view, cx).as_deref(), Some(expected.as_str()));
    assert!(cx.debug_bounds("diff-selection-count").is_some());

    cx.dispatch_action(Copy);
    let clipboard = cx.read_from_clipboard().and_then(|item| item.text());
    assert_eq!(clipboard.as_deref(), Some(expected.as_str()));

    let center = cx.debug_bounds("diff-copy-selection").unwrap().center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.executor().advance_clock(Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-Copy selected lines (⌘C)")
            .is_some()
    );

    // A plain click elsewhere starts over.
    click_line(cx, removed - 1, Modifiers::none());
    assert_eq!(
        selected_text(&view, cx),
        Some(format!("a.txt\n{hunk}\n one"))
    );
}

#[gpui::test]
fn clicking_a_selected_line_unselects_it(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    let removed = line_ix(&view, cx, "-two");

    click_line(cx, removed, Modifiers::none());
    assert!(selected_text(&view, cx).is_some());
    click_line(cx, removed, Modifiers::none());
    assert_eq!(selected_text(&view, cx), None);
    assert!(!cx.read(|cx| view.read(cx).selection_actions_shown()));

    // Inside a bigger selection too.
    click_line(cx, removed, Modifiers::none());
    click_line(cx, removed + 1, Modifiers::shift());
    click_line(cx, removed + 1, Modifiers::none());
    assert_eq!(selected_text(&view, cx), None);

    // A drag starting on a selected line selects as usual.
    click_line(cx, removed, Modifiers::none());
    let from = line_center(cx, removed);
    let to = line_center(cx, removed + 1);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let text = selected_text(&view, cx).unwrap();
    assert!(text.ends_with("-two\n+2"), "{text}");
}

#[gpui::test]
fn dragging_selects_lines_and_escape_clears(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    let first = line_ix(&view, cx, " one");
    let last = line_ix(&view, cx, " three");

    let from = line_center(cx, first);
    let to = line_center(cx, last);
    cx.simulate_mouse_down(from, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_move(to, MouseButton::Left, Modifiers::none());
    cx.simulate_mouse_up(to, MouseButton::Left, Modifiers::none());
    cx.run_until_parked();
    let text = selected_text(&view, cx).unwrap();
    assert!(text.ends_with(" one\n-two\n+2\n three"), "{text}");

    // Moving without the button held doesn't extend it further.
    cx.simulate_mouse_move(from, None, Modifiers::none());
    assert_eq!(selected_text(&view, cx), Some(text));

    cx.simulate_keystrokes("escape");
    assert_eq!(selected_text(&view, cx), None);
}

#[gpui::test]
fn sends_selection_to_last_focused_terminal(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\nplex-sent\nthree\n").unwrap();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let repo_path = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_diff(repo_path, window, cx)
    });
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap().view.clone();
        panel.downcast::<DiffView>().unwrap()
    });
    expand_all(&diff, cx);
    let added = line_ix(&diff, cx, "+plex-sent");

    click_line(cx, added, Modifiers::none());
    cx.dispatch_action(SendSelection);
    cx.run_until_parked();

    let (terminal, focused) = cx.update(|window, cx| {
        let panel = &workspace.read(cx).panels()[0];
        let view = panel.view.clone().downcast::<TerminalView>().unwrap();
        (
            view.read(cx).terminal().clone(),
            panel.focus_handle.is_focused(window),
        )
    });
    // Focus moves to the terminal so the user can type their question right away.
    assert!(focused);
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        if screen.contains("+plex-sent") {
            break;
        }
        assert!(Instant::now() < deadline, "selection not pasted:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn sending_without_a_terminal_shows_error(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.dispatch_action(ClosePanel);
    let repo_path = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_diff(repo_path, window, cx)
    });
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        let panel = workspace.read(cx).panels()[0].view.clone();
        panel.downcast::<DiffView>().unwrap()
    });
    expand_all(&diff, cx);

    let added = line_ix(&diff, cx, "+2");
    click_line(cx, added, Modifiers::none());
    cx.dispatch_action(SendSelection);
    cx.run_until_parked();
    assert_eq!(errors(&workspace, cx), ["Open a terminal to send to."]);
    // Kept, to send once a terminal is open.
    assert!(selected_text(&diff, cx).is_some());
}

#[gpui::test]
fn lines_show_old_and_new_line_numbers(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(
        repo.0.join("a.txt"),
        format!("one\nTWO\n{}\nthree\n", "x".repeat(1000)),
    )
    .unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    let number = |cx: &mut VisualTestContext, text| {
        let ix = line_ix(&view, cx, text);
        cx.read(|cx| view.read(cx).line_number(ix))
    };
    assert_eq!(number(cx, " one"), (Some(1), Some(1)));
    assert_eq!(number(cx, "-two"), (Some(2), None));
    assert_eq!(number(cx, "+TWO"), (None, Some(2)));
    assert_eq!(number(cx, " three"), (Some(3), Some(4)));
    assert_eq!(number(cx, "@@ -1,3 +1,4 @@"), (None, None));

    // The numbers sit left of the code and stay in view when scrolled sideways.
    let ix = line_ix(&view, cx, "+TWO");
    let gutter: &'static str = format!("diff-line-number-{ix}").leak();
    let line: &'static str = format!("diff-line-{ix}").leak();
    let panel = cx.debug_bounds("diff").unwrap();
    assert_eq!(cx.debug_bounds(gutter).unwrap().left(), panel.left());
    scroll_right(cx, 300.);
    assert_eq!(
        cx.debug_bounds(line).unwrap().left(),
        panel.left() - px(300.)
    );
    assert_eq!(cx.debug_bounds(gutter).unwrap().left(), panel.left());
}

#[gpui::test]
fn picking_a_folder_shows_its_repo_in_the_same_panel(cx: &mut TestAppContext) {
    let first = repo_with_commit();
    let second = repo_with_commit();
    std::fs::create_dir(second.0.join("sub")).unwrap();
    std::fs::write(second.0.join("sub/other.txt"), "other\n").unwrap();

    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let first_path = first.0.clone();
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_diff(first_path, window, cx)
        })
    });
    cx.run_until_parked();
    let diff_panel = |cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspace = workspace.read(cx);
            let panel = workspace.panel(2).unwrap();
            let view = panel.view.clone().downcast::<DiffView>().unwrap();
            (workspace.heading(panel), view)
        })
    };
    let (_, view) = diff_panel(cx);

    // A subfolder resolves to its repo's root.
    view.update(cx, |view, cx| view.open_folder(second.0.join("sub"), cx));
    cx.run_until_parked();

    let (title, view) = diff_panel(cx);
    let name = second.0.file_name().unwrap().to_string_lossy();
    assert_eq!(title, format!("Diff · {name}"));
    let root = second.0.canonicalize().unwrap();
    assert_eq!(cx.read(|cx| view.read(cx).repo().clone()), root);
    assert_eq!(
        texts(&view, cx, LineKind::File),
        ["diff --git a/sub/other.txt b/sub/other.txt"]
    );
    // Still one diff, in the same place in the layout.
    assert_eq!(cx.read(|cx| workspace.read(cx).panels().len()), 2);
    assert!(cx.update(|window, cx| {
        let panel = workspace.read(cx).panel(2).unwrap();
        panel.focus_handle.is_focused(window)
    }));
}

#[gpui::test]
fn focusing_a_retargeted_diff_makes_it_the_active_panel(cx: &mut TestAppContext) {
    let first = repo_with_commit();
    let second = repo_with_commit();

    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    // Test windows start inactive, and gpui sends no focus events to an inactive window.
    cx.update(|window, _| window.activate_window());
    let first_path = first.0.clone();
    cx.update(|window, cx| {
        workspace.update(cx, |workspace, cx| {
            workspace.open_diff(first_path, window, cx)
        })
    });
    cx.run_until_parked();
    let view = cx.read(|cx| {
        let panel = workspace.read(cx).panel(2).unwrap();
        panel.view.clone().downcast::<DiffView>().unwrap()
    });
    view.update(cx, |view, cx| view.open_folder(second.0.clone(), cx));
    cx.run_until_parked();

    // Clicking a header only moves focus; the workspace learns of it through its listener.
    let focus = |id: usize, cx: &mut VisualTestContext| {
        let header: &'static str = format!("panel-header-{id}").leak();
        let center = cx.debug_bounds(header).unwrap().center();
        cx.simulate_click(center, Modifiers::none());
        cx.run_until_parked();
    };
    focus(1, cx);
    assert_eq!(cx.read(|cx| workspace.read(cx).active_panel()), Some(1));
    focus(2, cx);
    assert_eq!(cx.read(|cx| workspace.read(cx).active_panel()), Some(2));
}

#[gpui::test]
fn picking_a_non_repo_folder_is_passed_on_unresolved(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    let plain = TempDir::new();
    let (view, cx) = open_diff(cx, &repo.0);

    let events = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let received = events.clone();
    cx.update(|_, cx| {
        cx.subscribe(&view, move |_, event: &OpenFolder, _| {
            received.borrow_mut().push(event.0.clone())
        })
        .detach()
    });
    view.update(cx, |view, cx| view.open_folder(plain.0.clone(), cx));
    cx.run_until_parked();
    // Passed on unresolved, so the new diff shows git's "not a repository" error for it.
    assert_eq!(*events.borrow(), std::slice::from_ref(&plain.0));
}

#[gpui::test]
fn new_diff_opens_repo_of_last_focused_terminal(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::create_dir(repo.0.join("sub")).unwrap();
    let sub = repo.0.join("sub").canonicalize().unwrap();

    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();
    let terminal = cx.read(|cx| {
        let panel = workspace.read(cx).panel(1).unwrap();
        let view = panel.view.clone().downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    // Quoted for the shell; temp paths have no quotes in them.
    let cd = format!("cd '{}'\r", sub.display());
    terminal.update(cx, |terminal, _| terminal.write(cd.into_bytes()));
    let deadline = Instant::now() + Duration::from_secs(10);
    while cx.read(|cx| terminal.read(cx).current_dir()) != Some(sub.clone()) {
        assert!(Instant::now() < deadline, "cd was not picked up");
        std::thread::sleep(Duration::from_millis(20));
        cx.run_until_parked();
    }

    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    let repo_shown = cx.read(|cx| {
        let panel = workspace.read(cx).panel(2).unwrap();
        let view = panel.view.clone().downcast::<DiffView>().unwrap();
        view.read(cx).repo().clone()
    });
    // The terminal's subfolder resolves to the repo root.
    assert_eq!(repo_shown, repo.0.canonicalize().unwrap());
}

/// A workspace (its first panel a terminal) with a diff of `repo` opened next to it.
fn workspace_with_diff<'a>(
    cx: &'a mut TestAppContext,
    repo: &Path,
) -> (
    Entity<Workspace>,
    Entity<DiffView>,
    &'a mut VisualTestContext,
) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    let repo = repo.to_path_buf();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_diff(repo, window, cx)
    });
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap().view.clone();
        panel.downcast::<DiffView>().unwrap()
    });
    expand_all(&diff, cx);
    (workspace, diff, cx)
}

fn wait_for_terminal(workspace: &Entity<Workspace>, cx: &mut VisualTestContext, needle: &str) {
    let terminal = cx.read(|cx| {
        let view = workspace.read(cx).panels()[0].view.clone();
        let view = view.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().clone()
    });
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = cx.read(|cx| terminal.read(cx).screen_text());
        if screen.contains(needle) {
            return;
        }
        assert!(Instant::now() < deadline, "{needle:?} not sent:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn click_selector(cx: &mut VisualTestContext, selector: &'static str) {
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not found"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

fn actions_shown(diff: &Entity<DiffView>, cx: &mut VisualTestContext) -> bool {
    cx.read(|cx| diff.read(cx).selection_actions_shown())
}

#[gpui::test]
fn selection_shows_send_button_next_to_pointer(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\nplex-sent\nthree\n").unwrap();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let removed = line_ix(&diff, cx, "-two");
    let added = line_ix(&diff, cx, "+plex-sent");
    assert!(!actions_shown(&diff, cx));

    click_line(cx, removed, Modifiers::none());
    // Released left of the line's center, so "next to the pointer" isn't the line's end.
    let line = cx
        .debug_bounds(format!("diff-line-{added}").leak())
        .unwrap();
    let release = point(line.left() + px(60.), line.center().y);
    cx.simulate_click(release, Modifiers::shift());
    cx.run_until_parked();
    assert!(actions_shown(&diff, cx));
    let actions = cx.debug_bounds("diff-selection-actions").unwrap();
    assert!(actions.left() > release.x && actions.left() < release.x + px(30.));
    assert!((actions.center().y - release.y).abs() < px(10.));

    click_selector(cx, "diff-selection-send");
    wait_for_terminal(&workspace, cx, "+plex-sent");
    wait_for_terminal(&workspace, cx, "-two");
    // Done with these lines once they're sent.
    assert!(!actions_shown(&diff, cx));
    assert_eq!(selected_text(&diff, cx), None);
}

#[gpui::test]
fn selection_buttons_hide_on_escape_and_scroll(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    let (_workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let added = line_ix(&diff, cx, "+2");

    click_line(cx, added, Modifiers::none());
    assert!(actions_shown(&diff, cx));
    cx.simulate_keystrokes("escape");
    assert!(!actions_shown(&diff, cx));

    click_line(cx, added, Modifiers::none());
    let center = line_center(cx, added);
    cx.simulate_event(ScrollWheelEvent {
        position: center,
        delta: ScrollDelta::Pixels(point(px(0.), px(-20.))),
        ..Default::default()
    });
    assert!(!actions_shown(&diff, cx));
}

#[gpui::test]
fn selection_buttons_hide_when_files_collapse_or_filter(cx: &mut TestAppContext) {
    let repo = repo_with_two_changed_files();
    let (_workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let added = line_ix(&diff, cx, "+2");
    let second_file = cx.read(|cx| {
        let lines = diff.read(cx).lines();
        (1..lines.len())
            .find(|&ix| lines[ix].kind == LineKind::File)
            .unwrap()
    });

    // Placed in the window, the buttons would stay put while the lines move under them.
    click_line(cx, added, Modifiers::none());
    assert!(actions_shown(&diff, cx));
    click_selector(cx, format!("diff-file-{second_file}").leak());
    assert!(!actions_shown(&diff, cx));

    click_line(cx, added, Modifiers::none());
    click_selector(cx, "diff-toggle-all");
    assert!(!actions_shown(&diff, cx));
    click_selector(cx, "diff-toggle-all");

    click_line(cx, added, Modifiers::none());
    assert!(actions_shown(&diff, cx));
    cx.simulate_keystrokes("cmd-f");
    cx.simulate_input("2");
    assert!(!actions_shown(&diff, cx));
}

#[gpui::test]
fn comment_button_opens_comment_whose_send_button_sends_and_dismisses_it(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\nplex-sent\nthree\n").unwrap();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = cx.read(|cx| diff.read(cx).review().clone());
    let removed = line_ix(&diff, cx, "-two");
    let added = line_ix(&diff, cx, "+plex-sent");

    click_line(cx, removed, Modifiers::none());
    click_line(cx, added, Modifiers::shift());
    assert!(cx.read(|cx| review.read(cx).comments().is_empty()));
    click_selector(cx, "diff-selection-comment");
    assert!(!actions_shown(&diff, cx));
    cx.simulate_input("plex-question");
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    click_selector(cx, format!("diff-comment-send-{id}").leak());

    wait_for_terminal(&workspace, cx, "plex-question");
    wait_for_terminal(&workspace, cx, "+plex-sent");
    assert!(cx.read(|cx| review.read(cx).comments().is_empty()));
    assert_eq!(selected_text(&diff, cx), None);
}

// Errors in the status bar, newest first.
fn errors(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let messages = workspace.read(cx).messages().read(cx);
        messages.of(Level::Error).map(|m| m.text.clone()).collect()
    })
}

/// A repo with a second worktree on branch `feat`, and a workspace rooted at the main one.
fn workspace_with_worktree(
    cx: &mut TestAppContext,
) -> (TempDir, PathBuf, Entity<Workspace>, &mut VisualTestContext) {
    let repo = repo_with_commit();
    let main = repo.0.join("main");
    std::fs::create_dir(&main).unwrap();
    git(&main, &["init", "-q"]);
    std::fs::write(main.join("a.txt"), "one\n").unwrap();
    git(&main, &["add", "a.txt"]);
    git(&main, &["commit", "-q", "-m", "init"]);
    let feat = repo.0.join("feat");
    git(
        &main,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat",
            feat.to_str().unwrap(),
        ],
    );
    let (main, feat) = (main.canonicalize().unwrap(), feat.canonicalize().unwrap());

    cx.update(plex::init);
    let root = main.clone();
    let (workspace, cx) = cx.add_window_view(move |window, cx| {
        let messages = cx.new(|_| plex::status::Messages::default());
        Workspace::with_shell(root, messages, window, cx)
    });
    cx.run_until_parked();
    (repo, feat, workspace, cx)
}

fn panel_dir(workspace: &Entity<Workspace>, id: usize, cx: &mut VisualTestContext) -> PathBuf {
    cx.read(|cx| workspace.read(cx).panel(id).unwrap().dir.clone())
}

// Panel and split ids share a counter, so later panels are found by order instead.
fn last_panel_dir(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> PathBuf {
    cx.read(|cx| workspace.read(cx).panels().last().unwrap().dir.clone())
}

#[gpui::test]
fn panels_in_a_worktree_are_labelled_and_new_ones_follow(cx: &mut TestAppContext) {
    let (_repo, feat, workspace, cx) = workspace_with_worktree(cx);
    let names: Vec<_> = cx.read(|cx| {
        let worktrees = workspace.read(cx).repos()[0].worktrees();
        worktrees.iter().map(|worktree| worktree.name()).collect()
    });
    assert_eq!(names, ["main", "feat"]);

    workspace.update_in(cx, |ws, window, cx| ws.open_diff(feat.clone(), window, cx));
    cx.run_until_parked();
    let repo_shown = cx.read(|cx| {
        let panel = workspace.read(cx).panel(2).unwrap();
        let view = panel.view.clone().downcast::<DiffView>().unwrap();
        view.read(cx).repo().clone()
    });
    assert_eq!(repo_shown, feat);
    // Labelled with its repo and branch; the root's own worktree isn't.
    let label = |id, cx: &mut VisualTestContext| {
        let dir = panel_dir(&workspace, id, cx);
        cx.read(|cx| workspace.read(cx).worktree_label(&dir))
    };
    assert_eq!(label(2, cx).as_deref(), Some("main · feat"));
    assert_eq!(label(1, cx), None);
    assert!(cx.debug_bounds("panel-place-2").is_some());
    // Every header reads `<kind> · <worktree>`; the root's own worktree by its folder name.
    let heading = |id, cx: &mut VisualTestContext| {
        cx.read(|cx| {
            let workspace = workspace.read(cx);
            workspace.heading(workspace.panel(id).unwrap())
        })
    };
    assert_eq!(heading(2, cx), "Diff · main · feat");
    assert_eq!(heading(1, cx), "Terminal 1 · main");

    // With the diff focused, a new terminal starts in its worktree.
    cx.dispatch_action(NewTerminal);
    cx.run_until_parked();
    assert_eq!(last_panel_dir(&workspace, cx), feat);
}

#[gpui::test]
fn terminal_worktree_is_saved_and_restored(cx: &mut TestAppContext) {
    let (_repo, feat, workspace, cx) = workspace_with_worktree(cx);
    workspace.update_in(cx, |ws, window, cx| {
        ws.new_terminal_in(feat.clone(), window, cx)
    });
    cx.run_until_parked();

    let state = cx.read(|cx| workspace.read(cx).snapshot(cx));
    let messages = cx.read(|cx| workspace.read(cx).messages().clone());
    let restored =
        cx.new_window_entity(|window, cx| Workspace::restore(&state, messages, window, cx));
    cx.run_until_parked();
    let dirs: Vec<_> = cx.read(|cx| {
        let panels = restored.read(cx).panels();
        panels.iter().map(|panel| panel.dir.clone()).collect()
    });
    assert_eq!(dirs, [state.repos[0].clone(), feat]);
}

#[test]
fn add_worktree_creates_branch_under_claude_worktrees() {
    let repo = repo_with_commit();
    let path = plex::git::add_worktree(&repo.0, "feat/login").unwrap();
    let main = repo.0.canonicalize().unwrap();
    assert_eq!(path, main.join(".claude/worktrees/feat-login"));
    let worktrees = plex::git::worktrees(&path).unwrap();
    assert_eq!(worktrees.len(), 2);
    assert_eq!(worktrees[1].branch.as_deref(), Some("feat/login"));

    // Names git rejects, or that look like options, create nothing.
    for bad in ["-x", "a..b", "a b", ".hidden"] {
        assert!(plex::git::add_worktree(&repo.0, bad).is_err(), "{bad}");
    }
    assert!(plex::git::add_worktree(&repo.0, "feat/login").is_err());
}

#[test]
fn add_worktree_from_starts_the_branch_at_another_branch() {
    let repo = repo_with_commit();
    let dep = plex::git::add_worktree(&repo.0, "t-1/api").unwrap();
    std::fs::write(dep.join("dep.txt"), "from the dependency\n").unwrap();
    let run = |dir: &Path, args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    run(&dep, &["add", "dep.txt"]);
    run(
        &dep,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-qm",
            "dep",
        ],
    );

    let path = plex::git::add_worktree_from(&repo.0, "t-2/api", Some("t-1/api")).unwrap();
    assert!(path.join("dep.txt").is_file());
    assert_eq!(
        run(&path, &["rev-parse", "HEAD"]),
        run(&dep, &["rev-parse", "HEAD"])
    );
    // Without one, from the main worktree's HEAD, as `add_worktree`.
    let plain = plex::git::add_worktree_from(&repo.0, "t-3/api", None).unwrap();
    assert!(!plain.join("dep.txt").exists());
    // A start that isn't a branch, or looks like an option, makes nothing.
    for bad in ["nope", "--detach"] {
        let err = plex::git::add_worktree_from(&repo.0, "t-4/api", Some(bad)).unwrap_err();
        assert!(err.contains("no branch"), "{err}");
    }
    assert_eq!(plex::git::worktrees(&repo.0).unwrap().len(), 4);
}

#[test]
fn worktree_loss_counts_changes_and_unpushed_commits() {
    let repo = repo_with_commit();
    let path = plex::git::add_worktree(&repo.0, "feat").unwrap();
    // The worktree added last (the main one is first).
    let added = || plex::git::worktrees(&repo.0).unwrap().pop().unwrap();
    let loss = || plex::git::worktree_loss(&added()).unwrap();
    assert_eq!(loss(), plex::git::WorktreeLoss::default());

    std::fs::write(path.join("a.txt"), "changed\n").unwrap();
    std::fs::write(path.join("new.txt"), "new\n").unwrap();
    git(&path, &["commit", "-q", "-am", "on feat"]);
    std::fs::write(path.join("a.txt"), "changed again\n").unwrap();
    let expected = plex::git::WorktreeLoss {
        // a.txt and the untracked new.txt.
        changes: 2,
        unique_commits: 1,
    };
    assert_eq!(loss(), expected);

    let has_branch = |name: &str| {
        let output = Command::new("git")
            .arg("-C")
            .arg(&repo.0)
            .args(["branch", "--list", name])
            .output()
            .unwrap();
        !output.stdout.is_empty()
    };
    // Keeping the branch, then deleting it with another one.
    plex::git::remove_worktree(&repo.0, &added(), false).unwrap();
    assert!(!path.exists());
    assert_eq!(plex::git::worktrees(&repo.0).unwrap().len(), 1);
    assert!(has_branch("feat"));
    let path = plex::git::add_worktree(&repo.0, "other").unwrap();
    git(&path, &["commit", "-q", "--allow-empty", "-m", "on other"]);
    plex::git::remove_worktree(&repo.0, &added(), true).unwrap();
    assert!(!path.exists());
    assert!(!has_branch("other"));
}

#[test]
fn branch_diff_shows_worktree_changes_since_merge_base() {
    let repo = repo_with_commit();
    let path = plex::git::add_worktree(&repo.0, "feat").unwrap();
    std::fs::write(path.join("a.txt"), "one\ntwo\nthree\ncommitted\n").unwrap();
    git(&path, &["commit", "-q", "-am", "on feat"]);
    std::fs::write(path.join("new.txt"), "untracked\n").unwrap();
    // A later commit on the main branch isn't part of the worktree's changes.
    std::fs::write(repo.0.join("b.txt"), "on main\n").unwrap();
    git(&repo.0, &["add", "b.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "on main"]);

    let (branch, lines) = plex::git::branch_diff(&path, None).unwrap();
    let main_branch = plex::git::worktrees(&repo.0).unwrap()[0].branch.clone();
    assert_eq!(Some(branch.branch), main_branch);
    assert!(!branch.dependency);
    let texts: Vec<_> = lines.iter().map(|line| line.text.as_str()).collect();
    assert!(texts.contains(&"+committed"), "{texts:?}");
    assert!(texts.contains(&"+untracked"), "{texts:?}");
    assert!(
        !texts.iter().any(|text| text.contains("on main")),
        "{texts:?}"
    );
    // Nothing is uncommitted but the new file.
    let uncommitted = plex::git::diff(&path).unwrap();
    assert!(!uncommitted.iter().any(|line| line.text == "+committed"));

    assert!(plex::git::is_linked_worktree(&path));
    assert!(!plex::git::is_linked_worktree(&repo.0));
    assert!(plex::git::branch_diff(&repo.0, None).is_err());
}

#[test]
fn branch_counts_match_the_branch_diff() {
    let repo = repo_with_commit();
    let path = plex::git::add_worktree(&repo.0, "feat").unwrap();
    assert_eq!(
        plex::git::branch_counts(&path, None).unwrap().1,
        plex::git::ChangeCounts::default()
    );
    // Committed: a.txt's last line replaced by two.
    let before = std::fs::read_to_string(path.join("a.txt")).unwrap();
    let mut lines: Vec<&str> = before.lines().collect();
    lines.pop();
    let after = format!("{}\nfirst\nsecond\n", lines.join("\n"));
    std::fs::write(path.join("a.txt"), after).unwrap();
    git(&path, &["commit", "-q", "-am", "on feat"]);
    // Uncommitted: a new tracked file, staged; untracked: a text and a binary file.
    std::fs::write(path.join("staged.txt"), "s1\ns2\n").unwrap();
    git(&path, &["add", "staged.txt"]);
    std::fs::write(path.join("new.txt"), "u1\nu2\nu3\n").unwrap();
    std::fs::write(path.join("blob.bin"), [0u8, 1, 2]).unwrap();
    // Not part of the worktree's changes.
    std::fs::write(repo.0.join("b.txt"), "on main\n").unwrap();
    git(&repo.0, &["add", "b.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "on main"]);

    let (_, counts) = plex::git::branch_counts(&path, None).unwrap();
    assert_eq!(
        counts,
        plex::git::ChangeCounts {
            files: 4,
            added: 2 + 2 + 3,
            removed: 1,
        }
    );
    // The same as the diff panel counts.
    let (_, diff) = plex::git::branch_diff(&path, None).unwrap();
    let count = |kind| diff.iter().filter(|line| line.kind == kind).count();
    assert_eq!(counts.added, count(LineKind::Added));
    assert_eq!(counts.removed, count(LineKind::Removed));
    assert_eq!(counts.files, count(LineKind::File));
    // The main worktree has no branch changes.
    assert!(plex::git::branch_counts(&repo.0, None).is_err());
}

#[test]
fn a_dependent_branch_is_compared_with_its_dependency_branch() {
    let repo = repo_with_commit();
    // Task A's branch with a commit, B's branch started from it with its own.
    let a = plex::git::add_worktree(&repo.0, "a/dev").unwrap();
    std::fs::write(a.join("a.txt"), "one\ntwo\nthree\nfrom a\n").unwrap();
    git(&a, &["commit", "-q", "-am", "on a"]);
    let b = plex::git::add_worktree_from(&repo.0, "b/dev", Some("a/dev")).unwrap();
    std::fs::write(b.join("b.txt"), "from b\n").unwrap();
    git(&b, &["add", "b.txt"]);
    git(&b, &["commit", "-q", "-m", "on b"]);
    let texts = |dependency| {
        let (base, lines) = plex::git::branch_diff(&b, dependency).unwrap();
        let texts: Vec<String> = lines.into_iter().map(|line| line.text).collect();
        (base, texts)
    };
    let counts = |dependency| plex::git::branch_counts(&b, dependency).unwrap();
    let only_b = plex::git::ChangeCounts {
        files: 1,
        added: 1,
        removed: 0,
    };
    let both = plex::git::ChangeCounts {
        files: 2,
        added: 2,
        removed: 0,
    };
    let main_branch = plex::git::worktrees(&repo.0).unwrap()[0]
        .branch
        .clone()
        .unwrap();

    // Against A's branch: only B's commit, as B's PR shows.
    let (base, lines) = texts(Some("a/dev"));
    assert_eq!(base.branch, "a/dev");
    assert!(base.dependency);
    assert!(lines.contains(&"+from b".to_string()), "{lines:?}");
    assert!(!lines.contains(&"+from a".to_string()), "{lines:?}");
    assert_eq!(counts(Some("a/dev")).1, only_b);

    // Without a base: both, against the main branch.
    let (base, lines) = texts(None);
    assert_eq!(base.branch, main_branch);
    assert!(!base.dependency);
    assert!(lines.contains(&"+from a".to_string()), "{lines:?}");
    assert_eq!(counts(None).1, both);

    // A's local branch gone but on origin: that.
    let a_head = Command::new("git")
        .arg("-C")
        .arg(&a)
        .args(["rev-parse", "HEAD"])
        .output()
        .unwrap();
    let a_head = String::from_utf8(a_head.stdout).unwrap();
    git(
        &repo.0,
        &["worktree", "remove", "--force", a.to_str().unwrap()],
    );
    git(&repo.0, &["branch", "-D", "a/dev"]);
    git(
        &repo.0,
        &["update-ref", "refs/remotes/origin/a/dev", a_head.trim()],
    );
    let (base, lines) = texts(Some("a/dev"));
    assert_eq!(base.branch, "origin/a/dev");
    assert!(base.dependency);
    assert!(!lines.contains(&"+from a".to_string()), "{lines:?}");
    assert_eq!(counts(Some("a/dev")), (base, only_b));

    // Neither: the main branch, no error.
    git(&repo.0, &["update-ref", "-d", "refs/remotes/origin/a/dev"]);
    let (base, lines) = texts(Some("a/dev"));
    assert_eq!(base.branch, main_branch);
    assert!(!base.dependency);
    assert!(lines.contains(&"+from a".to_string()), "{lines:?}");
    assert_eq!(counts(Some("a/dev")).1, both);
    // Nor is a name that could be read as an option tried.
    assert!(!texts(Some("--all")).0.dependency);
}

/// A diff panel in the "feat" worktree.
fn feat_diff(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Entity<DiffView> {
    let root = cx.read(|cx| workspace.read(cx).root().parent().unwrap().join("feat"));
    let feat = root.canonicalize().unwrap();
    workspace.update_in(cx, |ws, window, cx| ws.open_diff(feat, window, cx));
    cx.run_until_parked();
    cx.read(|cx| {
        let panel = workspace.read(cx).panels().last().unwrap();
        panel.view.clone().downcast::<DiffView>().unwrap()
    })
}

#[gpui::test]
fn worktree_diff_switches_to_branch_changes(cx: &mut TestAppContext) {
    let (_repo, feat, workspace, cx) = workspace_with_worktree(cx);
    let diff = feat_diff(&workspace, cx);
    // Only offered in linked worktrees.
    assert!(cx.read(|cx| diff.read(cx).mode_toggle_shown()));
    std::fs::write(feat.join("a.txt"), "on feat\n").unwrap();
    wait_until(&diff, cx, "the edit to show up", |view| {
        view.lines().iter().any(|line| line.text == "+on feat")
    });

    // A commit in a linked worktree only touches the main repo's .git; the diff must clear.
    git(&feat, &["commit", "-q", "-am", "on feat"]);
    wait_until(&diff, cx, "the diff to clear after commit", |view| {
        view.lines().is_empty()
    });

    click_selector(cx, "diff-mode-branch");
    assert_eq!(cx.read(|cx| diff.read(cx).mode()), DiffMode::Branch);
    wait_until(&diff, cx, "the committed change to show", |view| {
        view.lines().iter().any(|line| line.text == "+on feat")
    });

    // The mode is saved with the panel.
    let state = cx.read(|cx| workspace.read(cx).snapshot(cx));
    let messages = cx.read(|cx| workspace.read(cx).messages().clone());
    let restored =
        cx.new_window_entity(|window, cx| Workspace::restore(&state, messages, window, cx));
    cx.run_until_parked();
    let mode = cx.read(|cx| {
        let panel = restored.read(cx).panels().last().unwrap();
        let view = panel.view.clone().downcast::<DiffView>().unwrap();
        view.read(cx).mode()
    });
    assert_eq!(mode, DiffMode::Branch);

    click_selector(cx, "diff-mode-uncommitted");
    wait_until(&diff, cx, "the uncommitted diff again", |view| {
        view.lines().is_empty()
    });
}

#[gpui::test]
fn main_worktree_diff_has_no_mode_toggle(cx: &mut TestAppContext) {
    let repo = repo_with_commit();
    let (view, cx) = open_diff(cx, &repo.0);
    assert!(!cx.read(|cx| view.read(cx).mode_toggle_shown()));
}

// l1..l60 committed; in the working tree l10 became x, y, z (two more lines) and l50 changed.
// Hunks (3 lines of context): new 7..16 and 49..56, so 6 lines hidden above, 33 between
// (new 16..49 = old 14..47) and 7 below (the file has 62 lines).
fn repo_with_two_hunks() -> TempDir {
    let dir = TempDir::new();
    git(&dir.0, &["init", "-q"]);
    let old: Vec<String> = (1..=60).map(|n| format!("l{n}")).collect();
    std::fs::write(dir.0.join("f.txt"), old.join("\n") + "\n").unwrap();
    git(&dir.0, &["add", "f.txt"]);
    git(&dir.0, &["commit", "-q", "-m", "init"]);
    let mut new = old.clone();
    new[49] = "changed".to_string();
    new.splice(9..10, ["x", "y", "z"].map(String::from));
    std::fs::write(dir.0.join("f.txt"), new.join("\n") + "\n").unwrap();
    dir
}

fn gaps(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Vec<std::ops::Range<u32>> {
    cx.read(|cx| {
        view.read(cx)
            .gaps()
            .iter()
            .map(|gap| gap.lines.clone())
            .collect()
    })
}

// Old and new line number of the first line with this text.
fn numbers_of(
    view: &Entity<DiffView>,
    cx: &mut VisualTestContext,
    text: &str,
) -> (Option<u32>, Option<u32>) {
    let ix = line_ix(view, cx, text);
    cx.read(|cx| view.read(cx).line_number(ix))
}

fn visible_texts(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        view.read(cx)
            .visible_lines()
            .map(|line| line.text.clone())
            .collect()
    })
}

#[gpui::test]
fn expanders_sit_between_hunks_and_at_file_ends(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    assert_eq!(gaps(&view, cx), [1..7, 16..49, 56..63]);
    // Small gaps show whole; the big one goes up or down.
    assert!(cx.debug_bounds("diff-expander-0").is_some());
    assert!(cx.debug_bounds("diff-expand-all-0").is_some());
    assert!(cx.debug_bounds("diff-expand-up-0").is_none());
    assert!(cx.debug_bounds("diff-expand-down-1").is_some());
    assert!(cx.debug_bounds("diff-expand-up-1").is_some());
    assert!(cx.debug_bounds("diff-expand-all-1").is_none());
    assert!(cx.debug_bounds("diff-expand-all-2").is_some());

    let center = cx.debug_bounds("diff-expand-down-1").unwrap().center();
    cx.simulate_mouse_move(center, None, Modifiers::none());
    cx.executor()
        .advance_clock(std::time::Duration::from_secs(2));
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tooltip-Show 20 more lines below")
            .is_some()
    );
}

#[gpui::test]
fn expand_down_continues_the_hunk_above(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    click_selector(cx, "diff-expand-down-1");
    assert_eq!(gaps(&view, cx), [1..7, 36..49, 56..63]);
    // New-side lines 16..36 are old lines 14..34: the first hunk added two lines.
    assert_eq!(numbers_of(&view, cx, " l14"), (Some(14), Some(16)));
    assert_eq!(numbers_of(&view, cx, " l33"), (Some(33), Some(35)));
    let texts = visible_texts(&view, cx);
    let at = |text: &str| texts.iter().position(|t| t.starts_with(text)).unwrap();
    assert_eq!(at(" l14"), at(" l13") + 1);
    assert!(at(" l33") < at("@@ -47,7 +49,7 @@"));
    assert!(!texts.iter().any(|t| t == " l34"));
}

#[gpui::test]
fn expand_up_reveals_lines_above_the_hunk_below(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    click_selector(cx, "diff-expand-up-1");
    assert_eq!(gaps(&view, cx), [1..7, 16..29, 56..63]);
    assert_eq!(numbers_of(&view, cx, " l27"), (Some(27), Some(29)));
    assert_eq!(numbers_of(&view, cx, " l46"), (Some(46), Some(48)));
    let texts = visible_texts(&view, cx);
    let at = |text: &str| texts.iter().position(|t| t.starts_with(text)).unwrap();
    // Right above the second hunk's header, which still shows: lines are hidden above it.
    assert_eq!(at("@@ -47,7 +49,7 @@"), at(" l46") + 1);
    assert!(!texts.iter().any(|t| t == " l26"));
}

#[gpui::test]
fn expand_all_merges_hunks_and_reaches_file_ends(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    // Bottom first, while it's in view, then the top.
    click_selector(cx, "diff-expand-all-2");
    assert_eq!(gaps(&view, cx), [1..7, 16..49]);
    click_selector(cx, "diff-expand-all-0");
    assert_eq!(gaps(&view, cx).first(), Some(&(16..49)));
    // After one step the rest of the gap is small enough to show whole.
    click_selector(cx, "diff-expand-down-0");
    click_selector(cx, "diff-expand-all-0");
    assert!(gaps(&view, cx).is_empty());
    let texts = visible_texts(&view, cx);
    assert!(!texts.iter().any(|t| t.starts_with("@@ -47,7 +49,7 @@")));
    let at = |text: &str| texts.iter().position(|t| t.starts_with(text)).unwrap();
    assert_eq!(at(" l47"), at(" l46") + 1);

    // The whole file from its first line to its last.
    let texts = visible_texts(&view, cx);
    assert!(!texts.iter().any(|t| t.starts_with("@@")));
    assert_eq!(texts.last().map(String::as_str), Some(" l60"));
    assert_eq!(numbers_of(&view, cx, " l1"), (Some(1), Some(1)));
    assert_eq!(numbers_of(&view, cx, " l60"), (Some(60), Some(62)));
    // 62 new lines plus the removed l10 and l50, after the file header and its 3 meta lines.
    assert_eq!(texts.len(), 4 + 64);
}

#[gpui::test]
fn big_gaps_at_file_ends_expand_only_toward_the_hunk(cx: &mut TestAppContext) {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q"]);
    let old: Vec<String> = (1..=100).map(|n| format!("l{n}")).collect();
    std::fs::write(repo.0.join("f.txt"), old.join("\n") + "\n").unwrap();
    git(&repo.0, &["add", "f.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);
    let mut new = old.clone();
    new[49] = "changed".to_string();
    std::fs::write(repo.0.join("f.txt"), new.join("\n") + "\n").unwrap();

    let (view, cx) = open_diff(cx, &repo.0);
    assert_eq!(gaps(&view, cx), [1..47, 54..101]);
    // Nothing above line 1 to continue downward from, nothing below the end upward.
    assert!(cx.debug_bounds("diff-expand-up-0").is_some());
    assert!(cx.debug_bounds("diff-expand-down-0").is_none());
    assert!(cx.debug_bounds("diff-expand-down-1").is_some());
    assert!(cx.debug_bounds("diff-expand-up-1").is_none());

    click_selector(cx, "diff-expand-up-0");
    assert_eq!(gaps(&view, cx), [1..27, 54..101]);
    assert_eq!(numbers_of(&view, cx, " l27"), (Some(27), Some(27)));
    click_selector(cx, "diff-expand-up-0");
    click_selector(cx, "diff-expand-all-0");
    assert_eq!(gaps(&view, cx).first(), Some(&(54..101)));
    assert_eq!(numbers_of(&view, cx, " l1"), (Some(1), Some(1)));
    let texts = visible_texts(&view, cx);
    assert_eq!(texts.iter().position(|t| t == " l1"), Some(4));
}

#[gpui::test]
fn expanded_lines_survive_refresh_and_take_comments(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = cx.read(|cx| view.read(cx).review().clone());
    click_selector(cx, "diff-expand-down-1");
    let l14 = line_ix(&view, cx, " l14");
    click_line(cx, l14, Modifiers::none());
    click_selector(cx, "diff-selection-comment");
    cx.simulate_input("why l14?");
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);

    // Another change elsewhere refreshes the diff; the revealed lines and the comment stay.
    std::fs::write(repo.0.join("other.txt"), "new\n").unwrap();
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert_eq!(texts(&view, cx, LineKind::File).len(), 2);
    assert_eq!(numbers_of(&view, cx, " l14"), (Some(14), Some(16)));
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);
    assert!(cx.read(|cx| !review.read(cx).comments()[0].outdated));
}

#[gpui::test]
fn two_panels_disagreeing_on_a_comment_settle(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = cx.read(|cx| view.read(cx).review().clone());
    // A second panel of the repo without the revealed lines can't find the comment's lines.
    let other = cx.update(|_, cx| cx.new(|cx| DiffView::new(review.clone(), cx)));
    cx.run_until_parked();
    click_selector(cx, "diff-expand-down-1");
    let l14 = line_ix(&view, cx, " l14");
    click_line(cx, l14, Modifiers::none());
    click_selector(cx, "diff-selection-comment");
    cx.simulate_input("why?");
    // Would never return if the panels kept flipping the comment's outdated flag.
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);
    assert!(cx.read(|cx| other.read(cx).visible_comments().is_empty()));
}

// Writes f.txt as repo_with_two_hunks does, with `top` extra lines at the start and `l27`
// (an unchanged line) replaced by `l27`'s new text.
fn write_two_hunks(repo: &Path, top: usize, l27: &str) {
    let mut new: Vec<String> = (1..=60).map(|n| format!("l{n}")).collect();
    new[49] = "changed".to_string();
    new[26] = l27.to_string();
    new.splice(9..10, ["x", "y", "z"].map(String::from));
    new.splice(0..0, (0..top).map(|n| format!("top{n}")));
    std::fs::write(repo.join("f.txt"), new.join("\n") + "\n").unwrap();
}

fn refresh(cx: &mut VisualTestContext) {
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
}

#[gpui::test]
fn expanded_lines_stay_shown_when_the_hunks_move(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    click_selector(cx, "diff-expand-up-1");
    assert_eq!(gaps(&view, cx), [1..7, 16..29, 56..63]);

    // Ten lines added at the top: the revealed new lines 29..49 are now in the middle of the
    // gap between the hunks, yet stay shown (by line number, so they're l17..l36 now).
    write_two_hunks(&repo.0, 10, "l27");
    refresh(cx);
    let texts = visible_texts(&view, cx);
    let shown: Vec<_> = (29..49)
        .map(|n| {
            let text = format!(" l{}", n - 12);
            assert!(texts.contains(&text), "{text} hidden");
            numbers_of(&view, cx, &text)
        })
        .collect();
    assert_eq!(shown[0], (Some(17), Some(29)));
    assert!(gaps(&view, cx).contains(&(26..29)));
    assert!(gaps(&view, cx).contains(&(49..59)));
}

#[gpui::test]
fn expanded_lines_come_back_with_their_file(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    click_selector(cx, "diff-expand-down-1");
    // The file's changes undone for a moment: it leaves the diff, then comes back.
    git(&repo.0, &["stash", "-q"]);
    refresh(cx);
    assert!(cx.read(|cx| view.read(cx).lines().is_empty()));
    git(&repo.0, &["stash", "pop", "-q"]);
    refresh(cx);
    expand_all(&view, cx);
    assert_eq!(gaps(&view, cx), [1..7, 36..49, 56..63]);
    assert_eq!(numbers_of(&view, cx, " l14"), (Some(14), Some(16)));
}

#[gpui::test]
fn comment_on_expanded_line_goes_outdated_only_when_the_line_changes(cx: &mut TestAppContext) {
    let repo = repo_with_two_hunks();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = cx.read(|cx| view.read(cx).review().clone());
    click_selector(cx, "diff-expand-up-1");
    let l27 = line_ix(&view, cx, " l27");
    click_line(cx, l27, Modifiers::none());
    click_selector(cx, "diff-selection-comment");
    cx.simulate_input("why l27?");
    let outdated =
        |cx: &mut VisualTestContext| cx.read(|cx| review.read(cx).comments()[0].outdated);

    // Changes elsewhere keep the line shown, with its comment.
    std::fs::write(repo.0.join("other.txt"), "new\n").unwrap();
    refresh(cx);
    assert!(!outdated(cx));
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);

    // The commented line itself changed: now part of a hunk, the comment is outdated.
    write_two_hunks(&repo.0, 0, "l27 edited");
    refresh(cx);
    assert!(outdated(cx));
    assert!(cx.read(|cx| view.read(cx).visible_comments().is_empty()));
}

// Three commits: the root adds a.txt (one, two, three); "second" changes two and adds b.txt;
// "third" removes b.txt.
fn repo_with_history() -> TempDir {
    let repo = repo_with_commit();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(repo.0.join("b.txt"), "bee\n").unwrap();
    git(&repo.0, &["add", "."]);
    git(&repo.0, &["commit", "-q", "-m", "second: \"odd\" | chars"]);
    git(&repo.0, &["rm", "-q", "b.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "third"]);
    repo
}

fn changes(lines: &[plex::git::DiffLine]) -> Vec<&str> {
    lines
        .iter()
        .filter(|line| matches!(line.kind, LineKind::Added | LineKind::Removed))
        .map(|line| line.text.as_str())
        .collect()
}

#[test]
fn log_and_commit_diffs_of_a_real_repo() {
    let repo = repo_with_history();
    let commits = plex::git::log(&repo.0, 50).unwrap();
    let subjects: Vec<_> = commits.iter().map(|c| c.subject.as_str()).collect();
    assert_eq!(subjects, ["third", "second: \"odd\" | chars", "init"]);
    assert_eq!(commits[0].author, "plex");
    assert_eq!(commits[0].sha.len(), 40);
    assert!(commits[0].sha.starts_with(&commits[0].short_sha));
    assert!(!commits[0].date.is_empty());
    assert_eq!(plex::git::log(&repo.0, 2).unwrap().len(), 2);

    // The root commit diffs against the empty tree.
    let root = plex::git::commit_diff(&repo.0, &commits[2].sha).unwrap();
    assert_eq!(changes(&root), ["+one", "+two", "+three"]);
    let second = plex::git::commit_diff(&repo.0, &commits[1].short_sha).unwrap();
    assert_eq!(changes(&second), ["-two", "+2", "+bee"]);
    let third = plex::git::commit_diff(&repo.0, &commits[0].sha).unwrap();
    assert_eq!(changes(&third), ["-bee"]);
    // Files at a commit, for context lines.
    assert_eq!(
        plex::git::file_lines_at(&repo.0, &commits[2].sha, "a.txt").unwrap(),
        ["one", "two", "three"]
    );
    assert_eq!(
        plex::git::file_lines_at(&repo.0, &commits[0].sha, "b.txt"),
        None
    );

    assert!(plex::git::commit_diff(&repo.0, "HEAD").is_err());
    assert!(plex::git::commit_diff(&repo.0, "deadbeefdeadbeef").is_err());

    // A repo without commits has no history yet.
    let empty = TempDir::new();
    git(&empty.0, &["init", "-q"]);
    assert_eq!(plex::git::log(&empty.0, 50).unwrap(), []);
}

fn open_commits(view: &Entity<DiffView>, cx: &mut VisualTestContext) {
    click_selector(cx, "diff-commits");
    assert!(cx.read(|cx| view.read(cx).commits_open()));
}

fn shown_commit(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Option<String> {
    cx.read(|cx| view.read(cx).commit().map(|c| c.subject.clone()))
}

#[gpui::test]
fn picking_a_commit_shows_its_diff_and_header(cx: &mut TestAppContext) {
    let repo = repo_with_history();
    std::fs::write(repo.0.join("a.txt"), "uncommitted\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);

    open_commits(&view, cx);
    let commits = cx.read(|cx| view.read(cx).commits().to_vec());
    assert_eq!(commits.len(), 3);
    assert!(cx.debug_bounds("diff-commit-row-2").is_some());

    click_selector(cx, "diff-commit-row-1");
    assert!(!cx.read(|cx| view.read(cx).commits_open()));
    assert_eq!(
        cx.read(|cx| view.read(cx).mode()),
        DiffMode::Commit(commits[1].sha.clone())
    );
    assert_eq!(
        shown_commit(&view, cx).as_deref(),
        Some(commits[1].subject.as_str())
    );
    assert!(cx.debug_bounds("diff-commit-header").is_some());
    expand_all(&view, cx);
    assert_eq!(texts(&view, cx, LineKind::Removed), ["-two"]);
    assert_eq!(texts(&view, cx, LineKind::Added), ["+2", "+bee"]);
    let files = cx.read(|cx| {
        view.read(cx)
            .visible_lines()
            .filter(|l| l.kind == LineKind::File)
            .count()
    });
    assert_eq!(files, 2);

    click_selector(cx, "diff-commit-back");
    assert_eq!(cx.read(|cx| view.read(cx).mode()), DiffMode::Uncommitted);
    expand_all(&view, cx);
    assert_eq!(texts(&view, cx, LineKind::Added), ["+uncommitted"]);
}

#[gpui::test]
fn commit_list_follows_the_keyboard(cx: &mut TestAppContext) {
    let repo = repo_with_history();
    let (view, cx) = open_diff(cx, &repo.0);
    open_commits(&view, cx);
    cx.simulate_keystrokes("escape");
    assert!(!cx.read(|cx| view.read(cx).commits_open()));

    open_commits(&view, cx);
    // Past the last row it stays there.
    cx.simulate_keystrokes("down down down up enter");
    assert_eq!(
        shown_commit(&view, cx).as_deref(),
        Some("second: \"odd\" | chars")
    );
    assert!(!cx.read(|cx| view.read(cx).commits_open()));

    // Reopened, it starts on the commit shown.
    open_commits(&view, cx);
    cx.simulate_keystrokes("up enter");
    assert_eq!(shown_commit(&view, cx).as_deref(), Some("third"));
}

#[gpui::test]
fn commit_list_closes_on_click_outside(cx: &mut TestAppContext) {
    let repo = repo_with_history();
    std::fs::write(repo.0.join("a.txt"), "uncommitted\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    // gpui only reports focus changes (blur) in an active window.
    cx.update(|window, _| window.activate_window());
    open_commits(&view, cx);
    // The button toggles it.
    click_selector(cx, "diff-commits");
    assert!(!cx.read(|cx| view.read(cx).commits_open()));
    open_commits(&view, cx);
    click_selector(cx, "diff-filter");
    assert!(!cx.read(|cx| view.read(cx).commits_open()));
}

#[gpui::test]
fn missing_commit_shows_an_error(cx: &mut TestAppContext) {
    let repo = repo_with_history();
    let (view, cx) = open_diff(cx, &repo.0);
    view.update(cx, |view, cx| {
        view.set_mode(DiffMode::Commit("deadbeefdeadbeef".to_string()), cx)
    });
    cx.run_until_parked();
    let error = cx.read(|cx| view.read(cx).error().map(str::to_string));
    assert!(error.is_some_and(|error| error.contains("not found")));
    // Still a way back.
    assert!(cx.debug_bounds("diff-commit-header").is_some());
    click_selector(cx, "diff-commit-back");
    assert!(cx.read(|cx| view.read(cx).error().is_none()));
}

#[gpui::test]
fn commit_context_lines_come_from_the_commit(cx: &mut TestAppContext) {
    let repo = TempDir::new();
    git(&repo.0, &["init", "-q"]);
    let lines: Vec<String> = (1..=30).map(|n| format!("l{n}")).collect();
    std::fs::write(repo.0.join("f.txt"), lines.join("\n") + "\n").unwrap();
    git(&repo.0, &["add", "f.txt"]);
    git(&repo.0, &["commit", "-q", "-m", "init"]);
    let mut changed = lines.clone();
    changed[14] = "x15".to_string();
    std::fs::write(repo.0.join("f.txt"), changed.join("\n") + "\n").unwrap();
    git(&repo.0, &["commit", "-q", "-am", "change"]);
    // The working tree differs from the commit above its hunk.
    changed[0] = "working tree".to_string();
    std::fs::write(repo.0.join("f.txt"), changed.join("\n") + "\n").unwrap();

    let (view, cx) = open_diff(cx, &repo.0);
    open_commits(&view, cx);
    click_selector(cx, "diff-commit-row-0");
    expand_all(&view, cx);
    let gaps = cx.read(|cx| view.read(cx).gaps().len());
    assert_eq!(gaps, 2);
    view.update(cx, |view, cx| {
        view.expand(0, plex::diff_view::Expand::All, cx)
    });
    let context = texts(&view, cx, LineKind::Context);
    assert_eq!(context[0], " l1");
}

#[gpui::test]
fn commit_diffs_leave_review_comments_alone(cx: &mut TestAppContext) {
    let repo = repo_with_history();
    std::fs::write(repo.0.join("a.txt"), "one\n2\nthree\nmore\n").unwrap();
    let (view, cx) = open_diff(cx, &repo.0);
    let added = line_ix(&view, cx, "+more");
    click_line(cx, added, Modifiers::none());
    click_selector(cx, "diff-selection-comment");
    cx.simulate_input("keep me");
    let review = cx.read(|cx| view.read(cx).review().clone());
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);

    open_commits(&view, cx);
    click_selector(cx, "diff-commit-row-1");
    expand_all(&view, cx);
    // Hidden, not outdated nor dropped.
    assert!(cx.read(|cx| view.read(cx).visible_comments().is_empty()));
    let comments = cx.read(|cx| review.read(cx).comments().to_vec());
    assert_eq!(comments.len(), 1);
    assert!(!comments[0].outdated);
    assert_eq!(comments[0].text, "keep me");
    // Lines can still be selected and sent, not commented on.
    let removed = line_ix(&view, cx, "-two");
    click_line(cx, removed, Modifiers::none());
    assert!(actions_shown(&view, cx));
    assert!(selected_text(&view, cx).is_some_and(|text| text.contains("-two")));
    view.update(cx, |view, cx| view.set_mode(DiffMode::Uncommitted, cx));
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments().len()), 1);
}

#[gpui::test]
fn commit_mode_is_saved_with_the_panel(cx: &mut TestAppContext) {
    let (_repo, feat, workspace, cx) = workspace_with_worktree(cx);
    let diff = feat_diff(&workspace, cx);
    std::fs::write(feat.join("a.txt"), "on feat\n").unwrap();
    git(&feat, &["commit", "-q", "-am", "on feat"]);
    wait_until(&diff, cx, "the diff to clear after commit", |view| {
        view.lines().is_empty()
    });
    click_selector(cx, "diff-commits");
    click_selector(cx, "diff-commit-row-0");
    let sha = cx.read(|cx| diff.read(cx).commit().unwrap().sha.clone());

    let state = cx.read(|cx| workspace.read(cx).snapshot(cx));
    let messages = cx.read(|cx| workspace.read(cx).messages().clone());
    let restored =
        cx.new_window_entity(|window, cx| Workspace::restore(&state, messages, window, cx));
    cx.run_until_parked();
    let view = cx.read(|cx| {
        let panel = restored.read(cx).panels().last().unwrap();
        panel.view.clone().downcast::<DiffView>().unwrap()
    });
    assert_eq!(cx.read(|cx| view.read(cx).mode()), DiffMode::Commit(sha));
    assert_eq!(shown_commit(&view, cx).as_deref(), Some("on feat"));
}
