use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use gpui::{
    AppContext, ClipboardItem, Entity, Focusable, Modifiers, TestAppContext, VisualTestContext,
    point, px,
};
use plex::Workspace;
use plex::diff_view::{DiffView, Refresh};
use plex::review::Review;
use plex::review_view::{Editing, ReviewView};
use plex::status::Level;
use plex::terminal_view::TerminalView;
use plex::workspace::{ClosePanel, MAX_PANELS_PER_KIND, NewDiff, NewReview};

// Fresh empty dir per test; removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("plex-review-{}-{n}", std::process::id()));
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

// a.txt and b.txt committed, then both changed.
fn repo_with_changes() -> TempDir {
    let dir = TempDir::new();
    git(&dir.0, &["init", "-q"]);
    std::fs::write(dir.0.join("a.txt"), "one\ntwo\nthree\n").unwrap();
    std::fs::write(dir.0.join("b.txt"), "x\n").unwrap();
    git(&dir.0, &["add", "."]);
    git(&dir.0, &["commit", "-q", "-m", "init"]);
    std::fs::write(dir.0.join("a.txt"), "one\n2\nthree\n").unwrap();
    std::fs::write(dir.0.join("b.txt"), "y\n").unwrap();
    dir
}

fn open_diff<'a>(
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
    expand_all(&view, cx);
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

fn line_ix(view: &Entity<DiffView>, cx: &mut VisualTestContext, text: &str) -> usize {
    cx.read(|cx| {
        view.read(cx)
            .lines()
            .iter()
            .position(|line| line.text == text)
            .unwrap()
    })
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let selector: &'static str = selector.to_string().leak();
    let center = cx
        .debug_bounds(selector)
        .unwrap_or_else(|| panic!("{selector} not found"))
        .center();
    cx.simulate_click(center, Modifiers::none());
    cx.run_until_parked();
}

/// Selects lines `from..=to` (click, then shift-click) and clicks the comment button that shows.
fn comment_on(cx: &mut VisualTestContext, from: usize, to: usize) {
    click(cx, &format!("diff-line-{from}"));
    if to != from {
        let last: &'static str = format!("diff-line-{to}").leak();
        let center = cx.debug_bounds(last).unwrap().center();
        cx.simulate_click(center, Modifiers::shift());
        cx.run_until_parked();
    }
    click(cx, "diff-selection-comment");
}

fn comment_texts(review: &Entity<Review>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        review
            .read(cx)
            .comments()
            .iter()
            .map(|comment| comment.text.clone())
            .collect()
    })
}

fn review_of(view: &Entity<DiffView>, cx: &mut VisualTestContext) -> Entity<Review> {
    cx.read(|cx| view.read(cx).review().clone())
}

#[gpui::test]
fn comment_button_opens_inline_comment_to_type_into(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let removed = line_ix(&view, cx, "-two");

    comment_on(cx, removed, removed + 1);

    cx.simulate_input("fix");
    cx.simulate_keystrokes("enter");
    cx.write_to_clipboard(ClipboardItem::new_string("this\nnow".into()));
    cx.simulate_keystrokes("cmd-v");
    cx.run_until_parked();
    assert_eq!(comment_texts(&review, cx), ["fix\nthis\nnow"]);

    let comment = cx.read(|cx| review.read(cx).comments()[0].clone());
    assert_eq!(comment.path, "a.txt");
    assert!(comment.hunk.as_deref().is_some_and(|h| h.starts_with("@@")));
    let lines: Vec<_> = comment
        .lines
        .iter()
        .map(|line| line.text.as_str())
        .collect();
    assert_eq!(lines, ["-two", "+2"]);

    // Shown under the selection: a header row plus one row per line of text.
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments()), [comment.id]);
    let id = comment.id;
    let below: &'static str = format!("diff-comment-{id}-3").leak();
    let line = cx.debug_bounds("diff-line-1").unwrap();
    let last_line: &'static str = format!("diff-line-{}", removed + 1).leak();
    let last_line = cx.debug_bounds(last_line).unwrap();
    let row = cx.debug_bounds(below).unwrap();
    assert!(row.top() > last_line.top());
    assert_eq!(row.size.height, line.size.height);
}

#[gpui::test]
fn empty_comment_is_dropped_on_escape(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let added = line_ix(&view, cx, "+2");

    comment_on(cx, added, added);
    assert_eq!(comment_texts(&review, cx), [""]);
    cx.simulate_keystrokes("escape");
    assert!(comment_texts(&review, cx).is_empty());

    // A written one stays, and clicking a line leaves it.
    comment_on(cx, added, added);
    cx.simulate_input("keep");
    click(cx, "diff-line-1");
    cx.simulate_input("x");
    assert_eq!(comment_texts(&review, cx), ["keep"]);
}

#[gpui::test]
fn clicking_a_commented_line_again_keeps_it_selected(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let added = line_ix(&view, cx, "+2");

    comment_on(cx, added, added);
    cx.simulate_input("keep");
    let line = format!("diff-line-{added}");
    click(cx, &line);
    click(cx, &line);
    assert!(cx.read(|cx| view.read(cx).selected_text()).is_some());
}

#[gpui::test]
fn delete_button_removes_inline_comment(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let added = line_ix(&view, cx, "+2");

    comment_on(cx, added, added);
    cx.simulate_input("nope");
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    click(cx, &format!("diff-comment-delete-{id}"));
    assert!(comment_texts(&review, cx).is_empty());
    assert!(cx.read(|cx| view.read(cx).visible_comments().is_empty()));
}

#[gpui::test]
fn comment_shows_under_the_line_it_was_added_on_when_lines_repeat(cx: &mut TestAppContext) {
    let dir = TempDir::new();
    git(&dir.0, &["init", "-q"]);
    std::fs::write(dir.0.join("a.txt"), "x\n").unwrap();
    git(&dir.0, &["add", "."]);
    git(&dir.0, &["commit", "-q", "-m", "init"]);
    // Two identical added lines in one hunk.
    std::fs::write(dir.0.join("a.txt"), "}\nx\n}\n").unwrap();
    let (view, cx) = open_diff(cx, &dir.0);
    let review = review_of(&view, cx);
    let second = cx.read(|cx| {
        view.read(cx)
            .lines()
            .iter()
            .rposition(|line| line.text == "+}")
            .unwrap()
    });

    comment_on(cx, second, second);
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    let header: &'static str = format!("diff-comment-{id}-0").leak();
    let line: &'static str = format!("diff-line-{second}").leak();
    let header = cx.debug_bounds(header).unwrap();
    let line = cx.debug_bounds(line).unwrap();
    assert!(header.top() > line.top());
}

#[gpui::test]
fn comment_follows_its_lines_and_goes_outdated(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let added = line_ix(&view, cx, "+y");

    comment_on(cx, added, added);
    cx.simulate_input("why y?");
    cx.simulate_keystrokes("escape");
    let id = cx.read(|cx| review.read(cx).comments()[0].id);

    // A new file earlier in the diff shifts every line; the comment moves along.
    std::fs::write(repo.0.join("0.txt"), "first\n").unwrap();
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert_eq!(cx.read(|cx| view.read(cx).visible_comments()), [id]);
    assert!(!cx.read(|cx| review.read(cx).comments()[0].outdated));

    // The commented line itself changes: no longer shown inline, marked outdated.
    std::fs::write(repo.0.join("b.txt"), "z\n").unwrap();
    cx.dispatch_action(Refresh);
    cx.run_until_parked();
    assert!(cx.read(|cx| view.read(cx).visible_comments().is_empty()));
    assert!(cx.read(|cx| review.read(cx).comments()[0].outdated));
}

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
    // gpui only reports focus changes (blur) in an active window.
    cx.update(|window, _| window.activate_window());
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

fn review_panels(
    workspace: &Entity<Workspace>,
    cx: &mut VisualTestContext,
) -> Vec<Entity<ReviewView>> {
    cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .filter_map(|panel| panel.view.clone().downcast::<ReviewView>().ok())
            .collect()
    })
}

#[gpui::test]
fn review_button_opens_panel_sharing_comments(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);
    let added = line_ix(&diff, cx, "+2");

    assert!(cx.debug_bounds("diff-review-button").is_none());
    comment_on(cx, added, added);
    cx.simulate_input("inline");
    cx.simulate_keystrokes("escape");

    click(cx, "diff-review-button");
    let panels = review_panels(&workspace, cx);
    assert_eq!(panels.len(), 1);
    let panel = panels[0].clone();
    let (title, focused) = cx.update(|window, cx| {
        let workspace = workspace.read(cx);
        let panel = workspace.panels().last().unwrap();
        (
            workspace.heading(panel),
            panel.focus_handle.is_focused(window),
        )
    });
    assert!(title.starts_with("Code review · plex-"), "{title}");
    assert!(focused);
    assert!(cx.read(|cx| panel.read(cx).review() == &review));

    // Editing in the panel edits the same comment the diff shows.
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    click(cx, &format!("review-comment-{id}"));
    assert_eq!(
        cx.read(|cx| panel.read(cx).editing()),
        Some(Editing::Comment(id))
    );
    cx.simulate_keystrokes("backspace backspace enter");
    cx.simulate_input("ok");
    cx.write_to_clipboard(ClipboardItem::new_string("!".into()));
    cx.dispatch_action(plex::text_input::Paste);
    cx.run_until_parked();
    assert_eq!(comment_texts(&review, cx), ["inli\nok!"]);
    let row: &'static str = format!("diff-comment-{id}-2").leak();
    assert!(cx.debug_bounds(row).is_some());

    // Clicking the button again focuses the open panel instead of adding one.
    click(cx, &format!("diff-line-{added}"));
    click(cx, "diff-review-button");
    assert_eq!(review_panels(&workspace, cx).len(), 1);

    // Deleting in the panel removes it from the diff too.
    click(cx, &format!("review-delete-{id}"));
    assert!(comment_texts(&review, cx).is_empty());
    assert!(cx.read(|cx| diff.read(cx).visible_comments().is_empty()));
}

#[gpui::test]
fn review_panel_marks_outdated_comments(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (_workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let added = line_ix(&diff, cx, "+2");
    comment_on(cx, added, added);
    cx.simulate_input("hm");
    cx.simulate_keystrokes("escape");
    click(cx, "diff-review-button");
    let review = review_of(&diff, cx);
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    let outdated: &'static str = format!("review-outdated-{id}").leak();
    assert!(cx.debug_bounds(outdated).is_none());

    std::fs::write(repo.0.join("a.txt"), "one\n3\nthree\n").unwrap();
    diff.update(cx, |diff, cx| diff.refresh(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds(outdated).is_some());
}

#[gpui::test]
fn new_review_opens_one_panel_for_current_dir(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.run_until_parked();

    cx.dispatch_action(NewReview);
    cx.run_until_parked();
    assert_eq!(review_panels(&workspace, cx).len(), 1);
    assert!(cx.debug_bounds("review").is_some());
    let panel = review_panels(&workspace, cx)[0].clone();
    let repo = cx.read(|cx| panel.read(cx).review().read(cx).repo.clone());
    assert_eq!(repo, std::env::current_dir().unwrap());

    // Again: focuses that panel instead of opening another.
    cx.dispatch_action(NewReview);
    cx.run_until_parked();
    assert_eq!(review_panels(&workspace, cx).len(), 1);
}

#[gpui::test]
fn review_panel_count_is_limited(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    // One panel per repo, so different repos open separate panels.
    for n in 0..MAX_PANELS_PER_KIND + 1 {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.open_review(PathBuf::from(format!("/repo-{n}")), window, cx)
        });
    }
    cx.run_until_parked();
    assert_eq!(review_panels(&workspace, cx).len(), MAX_PANELS_PER_KIND);
    assert_eq!(errors(&workspace, cx).len(), 1);
}

fn terminal_screen(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| {
        let panel = workspace.read(cx).panels()[0].view.clone();
        let view = panel.downcast::<TerminalView>().unwrap();
        view.read(cx).terminal().read(cx).screen_text()
    })
}

#[gpui::test]
fn sends_summary_and_comments_to_terminal(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);
    let added = line_ix(&diff, cx, "+2");

    comment_on(cx, added, added);
    cx.simulate_input("plex-comment");
    cx.simulate_keystrokes("escape");
    click(cx, "diff-review-button");
    click(cx, "review-summary");
    cx.simulate_input("plex-summary");
    let message = cx.read(|cx| review.read(cx).message());
    assert!(message.contains("plex-summary") && message.contains("+2\n```\nplex-comment"));

    click(cx, "review-send");
    // Focus moves to the terminal, and the review starts over.
    let focused = cx.update(|window, cx| {
        workspace.read(cx).panels()[0]
            .focus_handle
            .is_focused(window)
    });
    assert!(focused);
    assert!(comment_texts(&review, cx).is_empty());
    assert!(cx.read(|cx| review.read(cx).summary.is_empty()));
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = terminal_screen(&workspace, cx);
        if screen.contains("plex-summary") && screen.contains("plex-comment") {
            break;
        }
        assert!(Instant::now() < deadline, "review not pasted:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn send_button_on_a_comment_sends_just_that_one(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);
    let added = line_ix(&diff, cx, "+2");
    let other = line_ix(&diff, cx, "+y");

    comment_on(cx, added, added);
    cx.simulate_input("plex-first");
    cx.simulate_keystrokes("escape");
    comment_on(cx, other, other);
    cx.simulate_input("plex-second");
    cx.simulate_keystrokes("escape");
    click(cx, "diff-review-button");
    click(cx, "review-summary");
    cx.simulate_input("summary");

    let first = cx.read(|cx| review.read(cx).comments()[0].id);
    click(cx, &format!("review-send-comment-{first}"));
    // The rest of the review stays to send later.
    assert_eq!(comment_texts(&review, cx), ["plex-second"]);
    assert_eq!(cx.read(|cx| review.read(cx).summary.clone()), "summary");
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.run_until_parked();
        let screen = terminal_screen(&workspace, cx);
        if screen.contains("plex-first") {
            assert!(!screen.contains("plex-second"), "{screen}");
            break;
        }
        assert!(Instant::now() < deadline, "comment not pasted:\n{screen}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[gpui::test]
fn send_needs_content_and_a_terminal(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    cx.dispatch_action(ClosePanel);
    let repo_path = repo.0.clone();
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_review(repo_path, window, cx)
    });
    cx.run_until_parked();
    let panel = review_panels(&workspace, cx)[0].clone();
    let review = cx.read(|cx| panel.read(cx).review().clone());

    // Nothing written: nothing to send, so no error either.
    click(cx, "review-send");
    assert!(errors(&workspace, cx).is_empty());

    // ⌘↩ sends from the summary box; without a terminal it's kept for later.
    click(cx, "review-summary");
    assert_eq!(
        cx.read(|cx| panel.read(cx).editing()),
        Some(Editing::Summary)
    );
    cx.simulate_input("later");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("ok");
    cx.simulate_keystrokes("cmd-enter");
    assert_eq!(errors(&workspace, cx), ["Open a terminal to send to."]);
    assert_eq!(cx.read(|cx| review.read(cx).summary.clone()), "later\nok");
}

#[gpui::test]
fn text_boxes_wrap_grow_and_scroll(cx: &mut TestAppContext) {
    cx.update(plex::init);
    let (workspace, cx) = cx.add_window_view(Workspace::new);
    workspace.update_in(cx, |workspace, window, cx| {
        workspace.open_review(PathBuf::from("/repo"), window, cx)
    });
    cx.run_until_parked();
    let line = px(18.);
    let height = |cx: &mut VisualTestContext, selector| cx.debug_bounds(selector).unwrap();

    click(cx, "review-summary");
    let empty = height(cx, "review-summary").size.height;

    // Grows a line at a time past its two-line minimum.
    cx.simulate_input("a");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("b");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("c");
    let three = height(cx, "review-summary").size.height;
    assert_eq!(three - empty, line);

    // A long line wraps inside the box instead of running past it.
    cx.simulate_keystrokes("enter");
    cx.write_to_clipboard(ClipboardItem::new_string("word ".repeat(400)));
    cx.simulate_keystrokes("cmd-v");
    let summary = height(cx, "review-summary");
    let text = height(cx, "review-summary-text");
    assert!(text.size.width <= summary.size.width);

    // Stops growing at four lines; the input scrolls itself (see tests/text_input.rs).
    assert_eq!(summary.size.height - empty, line * 2.);
    assert_eq!(text.size.height, line * 4.);

    // Shown without the input, the wrapped text is taller than the box and scrolls there.
    cx.simulate_keystrokes("escape");
    let text = height(cx, "review-summary-text");
    assert!(text.size.width <= summary.size.width);
    assert!(text.size.height > line * 4., "{text:?}");
}

#[gpui::test]
fn inline_comment_edits_at_the_cursor_across_its_rows(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let removed = line_ix(&view, cx, "-two");

    comment_on(cx, removed, removed);
    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("de");
    // Up moves into the first row (the input is drawn split over the rows).
    cx.simulate_keystrokes("up");
    cx.simulate_input("X");
    assert_eq!(comment_texts(&review, cx), ["abXc\nde"]);

    // A click on the second row puts the cursor there.
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    let row: &'static str = format!("diff-comment-{id}-2").leak();
    let bounds = cx.debug_bounds(row).unwrap();
    cx.simulate_click(
        point(bounds.right() - px(4.), bounds.center().y),
        Modifiers::none(),
    );
    cx.simulate_keystrokes("alt-backspace");
    assert_eq!(comment_texts(&review, cx), ["abXc\n"]);
}

#[gpui::test]
fn shift_click_moves_the_comment_to_the_extended_selection(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (view, cx) = open_diff(cx, &repo.0);
    let review = review_of(&view, cx);
    let removed = line_ix(&view, cx, "-two");

    comment_on(cx, removed, removed);
    cx.simulate_input("why");
    let last: &'static str = format!("diff-line-{}", removed + 1).leak();
    let center = cx.debug_bounds(last).unwrap().center();
    cx.simulate_click(center, Modifiers::shift());
    cx.run_until_parked();
    cx.simulate_input("?");

    // One comment, on both lines, with what was typed kept.
    assert_eq!(comment_texts(&review, cx), ["why?"]);
    let comment = cx.read(|cx| review.read(cx).comments()[0].clone());
    let lines: Vec<_> = comment.lines.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(lines, ["-two", "+2"]);
}

fn diff_focused(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> bool {
    cx.update(|window, cx| {
        workspace.read(cx).panels().iter().any(|panel| {
            panel.view.clone().downcast::<DiffView>().is_ok()
                && panel.focus_handle.is_focused(window)
        })
    })
}

#[gpui::test]
fn clicking_comment_lines_in_review_panel_shows_them_in_diff(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    // Untracked, so it comes last and its end is far below the fold.
    let long: String = (0..200).map(|n| format!("line {n}\n")).collect();
    std::fs::write(repo.0.join("c.txt"), long).unwrap();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);

    // A comment on a line that isn't rendered yet, added the way the diff adds them.
    let target = line_ix(&diff, cx, "+line 150");
    let id = cx.update(|_, cx| {
        let lines = diff.read(cx).lines();
        let file = (0..target)
            .rev()
            .find(|&ix| lines[ix].kind == plex::git::LineKind::File)
            .unwrap();
        let hunk = file + 2;
        let (file_text, hunk_text, line) = (
            lines[file].text.clone(),
            lines[hunk].text.clone(),
            lines[target].clone(),
        );
        review.update(cx, |review, cx| {
            let id = review.add(
                file_text,
                "c.txt".into(),
                Some(hunk_text),
                target - hunk,
                vec![line],
            );
            review.comment_mut(id).unwrap().text = "why 150?".into();
            cx.notify();
            id
        })
    });
    let line: &'static str = format!("diff-line-{target}").leak();
    assert!(cx.debug_bounds(line).is_none());

    click(cx, "diff-review-button");
    // Collapsed and filtered out: showing the comment undoes both.
    click(cx, "diff-toggle-all");
    click(cx, "diff-filter");
    cx.simulate_input("b.txt");
    click(cx, &format!("review-lines-{id}"));
    assert_eq!(cx.read(|cx| diff.read(cx).query().to_string()), "");
    assert!(diff_focused(&workspace, cx));
    let panel = cx.debug_bounds("diff").unwrap();
    let bounds = cx.debug_bounds(line).unwrap();
    assert!(panel.top() <= bounds.top() && bounds.bottom() <= panel.bottom());
    let selected = cx.read(|cx| diff.read(cx).selected_text()).unwrap();
    assert!(selected.ends_with("+line 150"), "{selected}");
}

#[gpui::test]
fn showing_a_comment_opens_a_diff_when_none_is_open(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let added = line_ix(&diff, cx, "+2");
    comment_on(cx, added, added);
    cx.simulate_input("inline");
    let review = review_of(&diff, cx);
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    click(cx, "diff-review-button");

    // Close the diff panel.
    cx.update(|window, cx| window.focus(&diff.focus_handle(cx)));
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    assert!(!cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .any(|panel| panel.view.clone().downcast::<DiffView>().is_ok())
    }));

    // The new diff loads in the background; the lines are selected once it's there.
    click(cx, &format!("review-lines-{id}"));
    cx.run_until_parked();
    let diff = cx.read(|cx| {
        workspace
            .read(cx)
            .panels()
            .iter()
            .find_map(|panel| panel.view.clone().downcast::<DiffView>().ok())
            .unwrap()
    });
    assert!(diff_focused(&workspace, cx));
    let selected = cx.read(|cx| diff.read(cx).selected_text()).unwrap();
    assert!(selected.ends_with("+2"), "{selected}");
}

#[gpui::test]
fn focusing_another_panel_drops_empty_comment_and_keeps_written_one(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (_workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);
    let added = line_ix(&diff, cx, "+2");

    comment_on(cx, added, added);
    assert_eq!(comment_texts(&review, cx), [""]);
    // ⌘1 focuses the terminal panel.
    cx.simulate_keystrokes("cmd-1");
    cx.run_until_parked();
    assert!(comment_texts(&review, cx).is_empty());

    comment_on(cx, added, added);
    cx.simulate_input("keep");
    cx.simulate_keystrokes("cmd-1");
    cx.run_until_parked();
    assert_eq!(comment_texts(&review, cx), ["keep"]);
}

// Errors in the status bar, newest first.
fn errors(workspace: &Entity<Workspace>, cx: &mut VisualTestContext) -> Vec<String> {
    cx.read(|cx| {
        let messages = workspace.read(cx).messages().read(cx);
        messages.of(Level::Error).map(|m| m.text.clone()).collect()
    })
}

#[gpui::test]
fn text_box_input_fills_the_box_as_panels_change(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    cx.update(plex::init);
    let root = repo.0.clone();
    let (_workspaces, cx) = cx.add_window_view(|window, cx| {
        plex::Workspaces::new(Workspace::with_shell, root, window, cx)
    });
    // Layouts where the input used to end up 0 wide, hiding text and cursor: an empty review
    // next to a terminal, or left of a diff.
    cx.simulate_resize(gpui::size(px(1100.), px(700.)));
    cx.dispatch_action(NewReview);
    cx.run_until_parked();
    let check = |cx: &mut VisualTestContext| {
        click(cx, "review-summary");
        cx.simulate_input("x");
        let summary = cx.debug_bounds("review-summary").unwrap();
        let text = cx.debug_bounds("review-summary-text").unwrap();
        assert!(
            text.size.width > summary.size.width - px(20.),
            "{text:?} in {summary:?}"
        );
    };
    check(cx);
    cx.dispatch_action(ClosePanel);
    cx.run_until_parked();
    check(cx);
    cx.dispatch_action(NewDiff);
    cx.run_until_parked();
    check(cx);
}

#[gpui::test]
fn reusing_hidden_review_and_diff_panels_shows_them(cx: &mut TestAppContext) {
    let repo = repo_with_changes();
    let (workspace, diff, cx) = workspace_with_diff(cx, &repo.0);
    let review = review_of(&diff, cx);
    let added = line_ix(&diff, cx, "+2");
    comment_on(cx, added, added);
    cx.simulate_input("why?");
    cx.simulate_keystrokes("escape");
    let id = cx.read(|cx| review.read(cx).comments()[0].id);
    let hidden =
        |panel, cx: &mut VisualTestContext| cx.read(|cx| workspace.read(cx).is_hidden(panel));
    let hide = |panel, cx: &mut VisualTestContext| {
        workspace.update_in(cx, |workspace, window, cx| {
            workspace.hide_panel(panel, window, cx)
        });
    };
    let diff_id = cx.read(|cx| {
        let panels = workspace.read(cx).panels();
        let panel = panels
            .iter()
            .find(|panel| panel.view.entity_id() == diff.entity_id());
        panel.unwrap().id
    });

    // The review button shows the hidden review panel again.
    click(cx, "diff-review-button");
    let review_id = cx.read(|cx| workspace.read(cx).panels().last().unwrap().id);
    hide(review_id, cx);
    assert!(hidden(review_id, cx));
    click(cx, &format!("diff-line-{added}"));
    click(cx, "diff-review-button");
    assert!(!hidden(review_id, cx));
    assert_eq!(review_panels(&workspace, cx).len(), 1);

    // Showing a comment in the diff shows the hidden diff again.
    hide(diff_id, cx);
    assert!(hidden(diff_id, cx));
    click(cx, &format!("review-lines-{id}"));
    assert!(!hidden(diff_id, cx));
    assert!(diff_focused(&workspace, cx));
}
