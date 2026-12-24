//! Panel showing a repo's changes (uncommitted, its branch's or one commit's) as a red/green
//! unified diff, with a list of the latest commits to pick one from.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::unbounded;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable,
    HighlightStyle, KeyDownEvent, ListHorizontalSizingBehavior, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PathPromptOptions, Pixels, Point, Rems, ScrollStrategy,
    SharedString, StyledText, Subscription, Task, UniformListScrollHandle, Window, actions,
    anchored, deferred, div, point, prelude::*, px, rems, rgb, uniform_list,
};

use crate::FONT_FAMILY;
use crate::git::{self, DiffLine, DiffMode, LineKind};
use crate::icon::{Icon, icon, icon_button};
use crate::panel::SendText;
use crate::review::{self, Review};
use crate::task::AgentBase;
use crate::terminal_view::OpenFile;
use crate::text_input::{self, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

// Key-bindable actions (bound in `lib.rs`); the toolbar buttons call the same handlers.
actions!(diff_view, [Refresh, FocusFilter, Copy, SendSelection]);

/// Emitted by the "Code review" button; the workspace opens or focuses the repo's review panel.
pub struct OpenReview;

/// Emitted when the user picks another folder; the workspace shows that repo's diff instead.
pub struct OpenFolder(pub PathBuf);

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
// File names are bold, so a smaller size keeps them from dominating the code lines.
const HEADER_FONT_SIZE: Rems = Rems(0.625);
// The theme's line hover color is drawn this faint over the row, so it tints any line color.
pub const LINE_HOVER_OPACITY: f32 = 0.04;

const FILE_PREFIX: &str = "diff --git ";

/// A row of the list: a diff line, or one line of a comment shown under the lines it's on
/// (line 0 is the comment's header with its buttons, then one row per line of text). Comments
/// are rows of the same height so the list can stay a `uniform_list`.
#[derive(Clone, Copy, PartialEq)]
enum Row {
    Line(usize),
    Comment { id: usize, line: usize },
    // Buttons to show more of the unchanged lines hidden at `gaps[ix]`.
    Expander(usize),
}

/// How many commits the commit list shows.
pub const COMMIT_LIMIT: usize = 50;
// Rows the commit list shows before it scrolls.
const COMMIT_ROWS: usize = 12;

/// How many hidden lines an expander's up / down button shows; smaller gaps show whole.
pub const EXPAND_LINES: u32 = 20;

/// Which part of a gap of hidden lines to show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Expand {
    // Lines right above the hunk below the gap.
    Up,
    // Lines right below the hunk above the gap.
    Down,
    All,
}

/// Loads `git diff` for a repo in the background and renders it as a virtualized list.
pub struct DiffView {
    repo: PathBuf,
    mode: DiffMode,
    // Whether `repo` is a linked worktree, where the branch mode applies; set on load.
    linked: bool,
    // What the branch mode compares with (the main worktree's branch, or the dependency's);
    // set on load.
    base_branch: Option<git::BranchBase>,
    // The dependency's branch a task agent's worktree started from, which the branch mode
    // compares with instead; set by the workspace.
    dependency: Option<AgentBase>,
    // The commit shown in commit mode, for its header; set on load (None if it's gone).
    commit: Option<git::Commit>,
    // The commit list popover: whether it's open, the latest commits on HEAD, why they
    // couldn't be read, and the row picked with the arrow keys.
    commits_open: bool,
    commits: Vec<git::Commit>,
    commits_error: Option<String>,
    commit_ix: usize,
    commits_scroll: UniformListScrollHandle,
    commits_focus: FocusHandle,
    commits_loading: bool,
    commits_load: Task<()>,
    // Closes the commit list when focus leaves it; set on first open, as it needs a window.
    commits_blur: Option<Subscription>,
    // The diff as git gave it; `lines` is this plus the context lines the user revealed.
    raw: Vec<DiffLine>,
    // New-side lines (working tree, or the commit's) of the files in the diff that can show
    // more context, by path.
    contents: HashMap<String, Vec<String>>,
    // New-side line numbers revealed around hunks, by path. Only ever grows (there's no
    // collapsing back) and is kept across refreshes.
    revealed: HashMap<String, Vec<Range<u32>>>,
    // Unchanged lines still hidden, each shown as an expander row before line `at`, which
    // `expanders` maps to the gap.
    gaps: Vec<git::Gap>,
    expanders: HashMap<usize, usize>,
    // Hunk headers not shown, as no lines are hidden above them anymore.
    merged: HashSet<usize>,
    lines: Vec<DiffLine>,
    // Old/new file line number per line, and how many digits the widest one has.
    numbers: Vec<(Option<u32>, Option<u32>)>,
    number_width: usize,
    // Comment to scroll to once the first diff has loaded (asked for before it was there).
    reveal: Option<usize>,
    // Comments on this repo, shared with its code review panel.
    review: Entity<Review>,
    // (comment id, lines of text) shown under each line (the last one they cover), and the
    // lines comments cover. Recomputed when the diff or the comments change.
    comments_at: HashMap<usize, Vec<(usize, usize)>>,
    commented: HashSet<usize>,
    // Comment being typed into inline, in `comment_input`; its edits are written back to it.
    editing: Option<usize>,
    comment_input: Entity<TextInput>,
    // Text of the comment being typed while shift-click extends its selection; the comment is
    // made again for the new lines on mouse up.
    draft: String,
    // Comment sent to the agent; removed once the workspace confirms it reached a terminal.
    sending: Option<usize>,
    // Line under the pointer; slightly highlighted.
    hovered: Option<usize>,
    // `diff --git` header text of collapsed files; keyed by text so it survives refreshes.
    collapsed: HashSet<String>,
    // Repo-relative path per file header line index, for the copy button.
    paths: HashMap<usize, String>,
    // Added and removed line counts per file header line index, shown on collapsed headers.
    counts: HashMap<usize, (usize, usize)>,
    // Header whose path was just copied; shows a checkmark briefly.
    copied: Option<usize>,
    copied_reset: Task<()>,
    // Selected lines as (anchor, head) indices into `lines`; covers the visible lines between.
    selection: Option<(usize, usize)>,
    // A mouse drag that started on a line is extending the selection.
    selecting: bool,
    // The click in progress started on an already selected line: unless it turns into a drag,
    // mouse up clears the selection instead of offering its buttons.
    deselect: bool,
    // Where the pointer let go of a finished selection; its comment / send buttons show there.
    actions_at: Option<Point<Pixels>>,
    // LINE_HEIGHT at the zoom of the last render; every list row is this tall.
    row_height: Pixels,
    // Only files with a path or line containing this (ASCII case-insensitive) are shown.
    // Mirrors `filter_input`'s text.
    query: String,
    filter_input: Entity<TextInput>,
    // Rows that are shown: lines of matching files (minus bodies of collapsed ones) and the
    // comments under them.
    visible: Vec<Row>,
    // Row in `visible` with the longest text; the list measures it to size horizontal scroll.
    widest: usize,
    // Read while rendering rows, to keep file headers in place when scrolled sideways.
    scroll: UniformListScrollHandle,
    matching_files: usize,
    total_files: usize,
    error: Option<String>,
    loading: bool,
    // A diff loaded once: before that, an empty `raw` doesn't mean there are no changes, and
    // comments still need checking against the first diff (`update_lines`).
    loaded: bool,
    // How many comments the review had when `update_outdated` last ran.
    checked_comments: usize,
    // Replaced on every refresh, which cancels a load still in flight.
    load: Task<()>,
    // Owns the file watcher; dropping the view stops it.
    watch: Task<()>,
    focus_handle: FocusHandle,
    _review_changed: Subscription,
    _inputs_changed: [Subscription; 2],
    // Leaves the comment when focus moves elsewhere (e.g. another panel); set on first edit,
    // as it needs a window.
    comment_blur: Option<Subscription>,
}

impl DiffView {
    pub fn new(review: Entity<Review>, cx: &mut Context<Self>) -> Self {
        let review_changed = cx.observe(&review, |this, review, cx| {
            // Before the first load there's no diff to tell; every comment would look outdated.
            if this.loaded && review.read(cx).comments().len() != this.checked_comments {
                this.update_outdated(cx);
            }
            this.update_comments(cx);
            cx.notify();
        });
        let filter_input = cx.new(|cx| TextInput::new(false, "Filter files and lines (⌘F)", cx));
        let comment_input = cx.new(|cx| TextInput::new(true, "Write a comment…", cx));
        let inputs_changed = [
            cx.subscribe(&filter_input, |this, input, _: &text_input::Changed, cx| {
                this.query = input.read(cx).text().to_string();
                this.update_rows();
                cx.notify();
            }),
            cx.subscribe(
                &comment_input,
                |this, input, _: &text_input::Changed, cx| {
                    let Some(id) = this.editing else {
                        return;
                    };
                    let text = input.read(cx).text().to_string();
                    this.review.update(cx, |review, cx| {
                        if let Some(comment) = review.comment_mut(id) {
                            comment.text = text;
                            cx.notify();
                        }
                    });
                },
            ),
        ];
        let mut view = Self {
            repo: review.read(cx).repo.clone(),
            mode: DiffMode::Uncommitted,
            linked: false,
            base_branch: None,
            dependency: None,
            commit: None,
            commits_open: false,
            commits: Vec::new(),
            commits_error: None,
            commit_ix: 0,
            commits_scroll: UniformListScrollHandle::new(),
            commits_focus: cx.focus_handle(),
            commits_loading: false,
            commits_load: Task::ready(()),
            commits_blur: None,
            raw: Vec::new(),
            contents: HashMap::new(),
            revealed: HashMap::new(),
            gaps: Vec::new(),
            expanders: HashMap::new(),
            merged: HashSet::new(),
            lines: Vec::new(),
            numbers: Vec::new(),
            number_width: 1,
            reveal: None,
            review,
            comments_at: HashMap::new(),
            commented: HashSet::new(),
            editing: None,
            comment_input,
            draft: String::new(),
            sending: None,
            hovered: None,
            collapsed: HashSet::new(),
            paths: HashMap::new(),
            counts: HashMap::new(),
            copied: None,
            copied_reset: Task::ready(()),
            selection: None,
            selecting: false,
            deselect: false,
            actions_at: None,
            row_height: px(18.),
            query: String::new(),
            filter_input,
            visible: Vec::new(),
            widest: 0,
            scroll: UniformListScrollHandle::new(),
            matching_files: 0,
            total_files: 0,
            error: None,
            loading: false,
            loaded: false,
            checked_comments: 0,
            load: Task::ready(()),
            watch: Task::ready(()),
            focus_handle: cx.focus_handle(),
            _review_changed: review_changed,
            _inputs_changed: inputs_changed,
            comment_blur: None,
        };
        view.refresh(cx);
        view.watch = Self::watch(view.repo.clone(), cx);
        view
    }

    /// Refreshes whenever anything in the repo changes, including its git dir (commits,
    /// staging, checkouts), so the diff never goes stale. ⌘R still works if watching fails.
    fn watch(repo: PathBuf, cx: &mut Context<Self>) -> Task<()> {
        // Batch bursts of events (a commit or build touches many files) into one refresh,
        // but still refresh periodically during nonstop activity.
        const QUIET: Duration = Duration::from_millis(200);
        const MAX_WAIT: Duration = Duration::from_secs(2);

        let (events_tx, mut events_rx) = unbounded();
        cx.spawn(async move |this, cx| {
            // Finding the root runs git, and a recursive watch can walk the tree: keep both
            // off the UI thread.
            let watcher = cx
                .background_spawn(async move {
                    let root = git::repo_root(&repo)?;
                    let mut watcher =
                        notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                            if event.is_ok_and(|event| !event.kind.is_access()) {
                                let _ = events_tx.unbounded_send(());
                            }
                        })
                        .map_err(|err| err.to_string())?;
                    notify::Watcher::watch(&mut watcher, &root, notify::RecursiveMode::Recursive)
                        .map_err(|err| err.to_string())?;
                    // A linked worktree's git dir (index, HEAD) is in the main repo's `.git`,
                    // outside `root`; without it a commit there wouldn't refresh.
                    if let Ok(git_dir) = git::git_dir(&root)
                        && !git_dir.starts_with(&root)
                    {
                        notify::Watcher::watch(
                            &mut watcher,
                            &git_dir,
                            notify::RecursiveMode::Recursive,
                        )
                        .map_err(|err| err.to_string())?;
                    }
                    Ok::<_, String>(watcher)
                })
                .await;
            // Not a repo (the panel shows that error already) or watching unsupported.
            let Ok(_watcher) = watcher else {
                return;
            };

            while events_rx.next().await.is_some() {
                let started = Instant::now();
                loop {
                    cx.background_executor().timer(QUIET).await;
                    let mut more = false;
                    while events_rx.try_recv().is_ok() {
                        more = true;
                    }
                    if !more || started.elapsed() > MAX_WAIT {
                        break;
                    }
                }
                if this.update(cx, |this, cx| this.refresh(cx)).is_err() {
                    break;
                }
            }
        })
    }

    pub fn repo(&self) -> &PathBuf {
        &self.repo
    }

    /// Asks for a folder with the system picker, then switches to it (see `open_folder`).
    fn pick_folder(&mut self, cx: &mut Context<Self>) {
        let paths = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Show diff".into()),
        });
        cx.spawn(async move |this, cx| {
            // Cancelled, or the picker failed: keep showing the current repo.
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            if let Some(path) = paths.into_iter().next() {
                let _ = this.update(cx, |this, cx| this.open_folder(path, cx));
            }
        })
        .detach();
    }

    /// Switches to the repo containing `path`: its root, so picking a subfolder shares the
    /// repo's comments. A folder outside any repo is passed on as is and shows git's error.
    pub fn open_folder(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let root = cx.background_spawn(async move { git::repo_root(&path).unwrap_or(path) });
        cx.spawn(async move |this, cx| {
            let root = root.await;
            let _ = this.update(cx, |_, cx| cx.emit(OpenFolder(root)));
        })
        .detach();
    }

    pub fn lines(&self) -> &[DiffLine] {
        &self.lines
    }

    /// Lines currently shown, skipping filtered-out files and bodies of collapsed files.
    pub fn visible_lines(&self) -> impl Iterator<Item = &DiffLine> {
        self.visible_line_ixs().map(|ix| &self.lines[ix])
    }

    fn visible_line_ixs(&self) -> impl Iterator<Item = usize> {
        self.visible.iter().filter_map(|row| match row {
            Row::Line(ix) => Some(*ix),
            Row::Comment { .. } | Row::Expander(_) => None,
        })
    }

    pub fn review(&self) -> &Entity<Review> {
        &self.review
    }

    /// Ids of comments shown inline, in display order.
    pub fn visible_comments(&self) -> Vec<usize> {
        let mut ids: Vec<usize> = self
            .visible
            .iter()
            .filter_map(|row| match row {
                Row::Comment { id, line: 0 } => Some(*id),
                _ => None,
            })
            .collect();
        ids.dedup();
        ids
    }

    /// Old and new file line number of line `ix`.
    pub fn line_number(&self, ix: usize) -> (Option<u32>, Option<u32>) {
        self.numbers.get(ix).copied().unwrap_or_default()
    }

    /// Scrolls to the lines comment `id` is on and selects them, expanding their file and
    /// clearing a filter that hides them. Waits for the diff if it hasn't loaded yet.
    pub fn reveal_comment(&mut self, id: usize, cx: &mut Context<Self>) {
        if !self.shows_comments() {
            return;
        }
        if self.loading && self.lines.is_empty() {
            self.reveal = Some(id);
            return;
        }
        let review = self.review.read(cx);
        // Outdated comments have no lines in the diff to go to.
        let Some(range) = review
            .comment(id)
            .and_then(|c| review::find(&self.lines, c))
        else {
            return;
        };
        if let Some(file) = (0..=range.start)
            .rev()
            .find(|&ix| self.lines[ix].kind == LineKind::File)
        {
            self.collapsed.remove(&self.lines[file].text);
        }
        self.update_visible();
        let row = |this: &Self| {
            this.visible
                .iter()
                .position(|&r| r == Row::Line(range.start))
        };
        if row(self).is_none() {
            self.clear_filter(cx);
        }
        if let Some(row) = row(self) {
            self.scroll.scroll_to_item(row, ScrollStrategy::Center);
        }
        self.selection = Some((range.start, range.end - 1));
        cx.notify();
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn mode(&self) -> DiffMode {
        self.mode.clone()
    }

    /// Whether it shows one commit's changes.
    pub fn commit_mode(&self) -> bool {
        matches!(self.mode, DiffMode::Commit(_))
    }

    /// The commit shown in commit mode, once loaded.
    pub fn commit(&self) -> Option<&git::Commit> {
        self.commit.as_ref()
    }

    /// Compares the branch mode with `dependency`'s branch (a dependent task agent's worktree),
    /// else the main worktree's.
    pub fn set_dependency(&mut self, dependency: Option<AgentBase>, cx: &mut Context<Self>) {
        if self.dependency != dependency {
            self.dependency = dependency;
            if self.mode == DiffMode::Branch {
                self.refresh(cx);
            }
        }
    }

    /// The dependency task whose branch the branch mode compared with, once loaded; `None` for
    /// the main worktree's branch (also when the dependency's wasn't found).
    pub fn vs_task(&self) -> Option<&str> {
        let compared = self.base_branch.as_ref()?.dependency;
        compared.then_some(self.dependency.as_ref()?.task.as_str())
    }

    /// Switches between uncommitted, branch and a commit's changes, reloading.
    pub fn set_mode(&mut self, mode: DiffMode, cx: &mut Context<Self>) {
        if self.mode != mode {
            self.mode = mode;
            // Revealed line numbers belong to the other side's files.
            self.revealed.clear();
            self.commit = None;
            self.stop_editing(cx);
            // Comments show or hide with the mode, also when the new diff is the same.
            self.update_comments(cx);
            self.refresh(cx);
        }
    }

    /// Whether review comments show and can be added: not on a commit's diff, as they're
    /// tied to working-tree lines.
    fn shows_comments(&self) -> bool {
        !matches!(self.mode, DiffMode::Commit(_))
    }

    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.loading = true;
        if self.commits_open {
            self.load_commits(cx);
        }
        // The repo's top-level folder (see `open_folder`), so no need to look it up.
        let repo = self.repo.clone();
        let mode = self.mode.clone();
        let dependency = self.dependency.as_ref().map(|base| base.branch.clone());
        let diff = cx.background_spawn(async move {
            let linked = git::is_linked_worktree(&repo);
            let mut commit = None;
            let diff = match &mode {
                DiffMode::Uncommitted => git::diff(&repo).map(|lines| (None, lines)),
                DiffMode::Branch => git::branch_diff(&repo, dependency.as_deref())
                    .map(|(branch, lines)| (Some(branch), lines)),
                DiffMode::Commit(sha) => {
                    commit = git::commit(&repo, sha).ok();
                    git::commit_diff(&repo, sha).map(|lines| (None, lines))
                }
            };
            // Expanded context lines come from the new side: the files on disk, or the
            // commit's. Read now, while the diff is fresh.
            let contents = match &diff {
                Ok((_, lines)) => git::expandable_paths(lines)
                    .into_iter()
                    .filter_map(|path| {
                        let lines = match &mode {
                            DiffMode::Commit(sha) => git::file_lines_at(&repo, sha, &path),
                            _ => git::file_lines(&repo, &path),
                        };
                        Some((path, lines?))
                    })
                    .collect(),
                Err(_) => HashMap::new(),
            };
            (
                linked,
                commit,
                diff.map(|(branch, lines)| (branch, lines, contents)),
            )
        });
        self.load = cx.spawn(async move |this, cx| {
            let (linked, commit, result) = diff.await;
            // Fails only when the view was closed meanwhile; nothing to update then.
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.linked = linked;
                this.commit = commit;
                let result = result.map(|(branch, lines, contents)| {
                    // Kept from the branch mode, for the toggle's label in commit mode.
                    if branch.is_some() {
                        this.base_branch = branch;
                    }
                    (lines, contents)
                });
                match result {
                    // Watcher refreshes are frequent; keep the copied checkmark etc. when
                    // nothing changed. Files only change along with their diff.
                    Ok((lines, _)) if this.loaded && lines == this.raw && this.error.is_none() => {}
                    Ok((lines, contents)) => {
                        this.loaded = true;
                        // Files start collapsed: everything on first load, then files that
                        // weren't in the previous diff. Expanded ones stay expanded.
                        let old: HashSet<&String> = this.file_headers().collect();
                        let new: Vec<String> = lines
                            .iter()
                            .filter(|line| line.kind == LineKind::File && !old.contains(&line.text))
                            .map(|line| line.text.clone())
                            .collect();
                        this.collapsed.extend(new);
                        this.raw = lines;
                        // `revealed` is kept whole, even for files missing from this diff or
                        // not readable now: expanded lines stay expanded once they're back.
                        this.contents = contents;
                        this.error = None;
                        this.update_lines(cx);
                    }
                    Err(err) => this.error = Some(err),
                }
                if let Some(id) = this.reveal.take() {
                    this.reveal_comment(id, cx);
                }
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Rebuilds `lines` from the diff and the revealed context, and what's indexed by line.
    fn update_lines(&mut self, cx: &mut Context<Self>) {
        let expanded = git::with_context(&self.raw, &self.contents, &self.revealed);
        self.lines = expanded.lines;
        self.numbers = expanded.numbers;
        self.number_width = self
            .numbers
            .iter()
            .flat_map(|&(old, new)| old.max(new))
            .max()
            .map_or(1, |n| n.to_string().len());
        self.expanders = (expanded.gaps.iter().enumerate())
            .map(|(ix, gap)| (gap.at, ix))
            .collect();
        self.gaps = expanded.gaps;
        self.merged = expanded.merged.into_iter().collect();
        self.paths = file_paths(&self.lines);
        self.counts = file_counts(&self.lines);
        self.copied = None;
        // Indices into the old lines; they'd point at unrelated lines now.
        self.selection = None;
        self.actions_at = None;
        self.hovered = None;
        self.update_outdated(cx);
        self.update_comments(cx);
    }

    /// Marks the comments whose lines aren't in this diff as outdated. Done when the lines
    /// change or comments come or go, not on every comment edit: two diff panels of the repo
    /// may disagree (other mode or revealed lines) and would flip it back and forth forever.
    fn update_outdated(&mut self, cx: &mut Context<Self>) {
        // A commit's lines say nothing about the working tree's.
        if !self.shows_comments() {
            return;
        }
        self.checked_comments = self.review.read(cx).comments().len();
        let lines = &self.lines;
        self.review.update(cx, |review, cx| {
            if review.update_outdated(lines) {
                cx.notify();
            }
        });
    }

    /// Unchanged lines hidden between hunks (and above / below them), in display order.
    pub fn gaps(&self) -> &[git::Gap] {
        &self.gaps
    }

    /// Shows more of the hidden lines of gap `gap`.
    pub fn expand(&mut self, gap: usize, how: Expand, cx: &mut Context<Self>) {
        let Some(gap) = self.gaps.get(gap) else {
            return;
        };
        let lines = gap.lines.clone();
        let range = match how {
            Expand::Up => lines.end.saturating_sub(EXPAND_LINES).max(lines.start)..lines.end,
            Expand::Down => lines.start..(lines.start + EXPAND_LINES).min(lines.end),
            Expand::All => lines,
        };
        self.revealed
            .entry(gap.path.clone())
            .or_default()
            .push(range);
        self.update_lines(cx);
        cx.notify();
    }

    fn copy_path(&mut self, line_ix: usize, cx: &mut Context<Self>) {
        let Some(path) = self.paths.get(&line_ix) else {
            return;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
        self.copied = Some(line_ix);
        self.copied_reset = cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1500))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Shows the file of header `line_ix` in the file preview.
    fn open_file(&mut self, line_ix: usize, cx: &mut Context<Self>) {
        let Some(path) = self.paths.get(&line_ix) else {
            return;
        };
        // Paths come from git's output; only follow plain relative ones inside the repo.
        let path = Path::new(path);
        if !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
        {
            return;
        }
        cx.emit(OpenFile {
            path: self.repo.join(path),
            lines: None,
        });
    }

    /// Starts a selection at line `ix`, or extends the current one to it (shift-click).
    fn select_line(&mut self, ix: usize, extend: bool, cx: &mut Context<Self>) {
        match self.editing.take() {
            Some(id) if extend => self.review.update(cx, |review, cx| {
                self.draft = review
                    .comment(id)
                    .map(|comment| comment.text.clone())
                    .unwrap_or_default();
                review.remove(id);
                cx.notify();
            }),
            editing => {
                self.editing = editing;
                self.stop_editing(cx);
            }
        }
        self.actions_at = None;
        // Lines with a comment are left out: clicking them keeps selecting, as before.
        self.deselect = !extend && self.is_selected(ix) && !self.commented.contains(&ix);
        self.selection = match self.selection {
            Some((anchor, _)) if extend => Some((anchor, ix)),
            _ => Some((ix, ix)),
        };
        self.selecting = true;
        cx.notify();
    }

    fn drag_selection(&mut self, ix: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((_, head)) = &mut self.selection
            && *head != ix
        {
            *head = ix;
            cx.notify();
        }
    }

    fn is_selected(&self, ix: usize) -> bool {
        self.selection
            .is_some_and(|(a, b)| (a.min(b)..=a.max(b)).contains(&ix))
    }

    /// Indices of selected lines that are shown (filtered-out and collapsed lines are skipped).
    fn selected_lines(&self) -> Vec<usize> {
        self.visible_line_ixs()
            .filter(|&ix| self.is_selected(ix))
            .collect()
    }

    /// Selected lines as text for an agent: when the selection starts inside a file, it's
    /// prefixed with the file path and the enclosing hunk header so the excerpt is locatable.
    pub fn selected_text(&self) -> Option<String> {
        let selected = self.selected_lines();
        let first = *selected.first()?;
        let mut out = Vec::new();
        if self.lines[first].kind != LineKind::File {
            let file = (0..first)
                .rev()
                .find(|&ix| self.lines[ix].kind == LineKind::File);
            if let Some(file) = file {
                out.push(self.header_label(file));
            }
            if !matches!(self.lines[first].kind, LineKind::Hunk | LineKind::Meta) {
                let hunk = (file.unwrap_or(0)..first)
                    .rev()
                    .find(|&ix| self.lines[ix].kind == LineKind::Hunk);
                out.extend(hunk.map(|ix| self.lines[ix].text.as_str()));
            }
        }
        for ix in selected {
            let line = &self.lines[ix];
            out.push(if line.kind == LineKind::File {
                self.header_label(ix)
            } else {
                &line.text
            });
        }
        Some(out.join("\n"))
    }

    fn copy_selection(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = self.selected_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn send_selection(&mut self, _: &SendSelection, _window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.editing {
            self.send_comment(id, cx);
        } else if let Some(text) = self.selected_text() {
            cx.emit(SendText {
                text,
                new_line: true,
            });
        }
    }

    /// Sends a comment with its lines to the agent; it leaves the review once it's there (`sent`).
    fn send_comment(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(text) = self.review.read(cx).comment(id).map(|c| c.message()) else {
            return;
        };
        // Without a terminal the workspace shows an error and the comment stays.
        self.sending = Some(id);
        cx.emit(SendText {
            text,
            new_line: true,
        });
    }

    /// Called by the workspace once sent lines (or a comment) reached a terminal.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.actions_at = None;
        if let Some(id) = self.sending.take() {
            if self.editing == Some(id) {
                self.editing = None;
            }
            self.review.update(cx, |review, cx| {
                review.remove(id);
                cx.notify();
            });
        }
    }

    /// Adds a comment on the selected lines and starts typing into it.
    fn comment_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.shows_comments() {
            return;
        }
        let selected = self.selected_lines();
        let Some(&first) = selected.first() else {
            return;
        };
        let Some(file) = (0..=first)
            .rev()
            .find(|&ix| self.lines[ix].kind == LineKind::File)
        else {
            return;
        };
        let hunk_ix = (file..=first)
            .rev()
            .find(|&ix| self.lines[ix].kind == LineKind::Hunk);
        let hunk = hunk_ix.map(|ix| self.lines[ix].text.clone());
        let offset = first - hunk_ix.unwrap_or(file);
        let path = self.header_label(file).to_string();
        let file = self.lines[file].text.clone();
        let lines = selected.iter().map(|&ix| self.lines[ix].clone()).collect();
        self.stop_editing(cx);
        self.actions_at = None;
        let draft = std::mem::take(&mut self.draft);
        let id = self.review.update(cx, |review, cx| {
            let id = review.add(file, path, hunk, offset, lines);
            if let Some(comment) = review.comment_mut(id) {
                comment.text = draft;
            }
            cx.notify();
            id
        });
        // The selection stays so shift-click can extend it; the comment follows.
        self.start_editing(id, window, cx);
    }

    fn start_editing(&mut self, id: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing != Some(id) {
            self.stop_editing(cx);
            let text = self
                .review
                .read(cx)
                .comment(id)
                .map(|comment| comment.text.clone())
                .unwrap_or_default();
            self.comment_input
                .update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.editing = Some(id);
        let comment_focus = self.comment_input.focus_handle(cx);
        if self.comment_blur.is_none() {
            let blur = cx.on_blur(&comment_focus, window, |this, _, cx| {
                this.stop_editing(cx);
                cx.notify();
            });
            self.comment_blur = Some(blur);
        }
        comment_focus.focus(window);
        cx.notify();
    }

    /// Leaves the inline comment being typed into, dropping it if it's still empty.
    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.editing.take() {
            self.review.update(cx, |review, cx| {
                review.remove_if_empty(id);
                cx.notify();
            });
        }
    }

    fn delete_comment(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.editing == Some(id) {
            self.editing = None;
        }
        self.review.update(cx, |review, cx| {
            review.remove(id);
            cx.notify();
        });
    }

    fn on_comment_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.editing.is_some() && event.keystroke.key == "escape" {
            self.stop_editing(cx);
            self.selection = None;
            self.focus_handle.focus(window);
            cx.stop_propagation();
        }
    }

    /// Tracks the line under the pointer, which is highlighted.
    fn hover_line(&mut self, ix: usize, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.hovered = Some(ix);
        } else if self.hovered == Some(ix) {
            self.hovered = None;
        } else {
            return;
        }
        cx.notify();
    }

    fn toggle_file(&mut self, line_ix: usize, cx: &mut Context<Self>) {
        let header = &self.lines[line_ix].text;
        if !self.collapsed.remove(header) {
            self.collapsed.insert(header.clone());
        }
        self.update_rows();
        // Toggled from the pinned header, the file's own header is scrolled out of view above;
        // bring it back so the view doesn't land in the middle of some other file.
        if let Some(row) = self
            .visible
            .iter()
            .position(|&row| row == Row::Line(line_ix))
        {
            self.scroll.scroll_to_item(row, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Header to pin over the top of the list: the file the top row belongs to, and how far
    /// it's pushed up by the next file's header arriving beneath it. None when not scrolled.
    pub fn sticky_header(&self) -> Option<(usize, Pixels)> {
        let scroll_y = -self.scroll.0.borrow().base_handle.offset().y;
        if scroll_y <= px(0.) {
            return None;
        }
        let row_height = self.row_height;
        let top = ((scroll_y / row_height) as usize).min(self.visible.len().checked_sub(1)?);
        let is_header = |row: &usize| self.header_at(*row).is_some();
        let header = (0..=top).rev().find(is_header)?;
        let shift = (top + 1..self.visible.len())
            .find(is_header)
            .map_or(px(0.), |next| {
                (row_height * next as f32 - scroll_y - row_height).min(px(0.))
            });
        Some((self.header_at(header)?, shift))
    }

    /// Line index of the file header shown at `row`, if that row is one.
    fn header_at(&self, row: usize) -> Option<usize> {
        match self.visible[row] {
            Row::Line(ix) if self.lines[ix].kind == LineKind::File => Some(ix),
            _ => None,
        }
    }

    fn file_header(&self, ix: usize) -> FileHeader<'_> {
        FileHeader {
            label: self.header_label(ix),
            collapsed: self.collapsed.contains(&self.lines[ix].text),
            counts: self.counts.get(&ix).copied().unwrap_or_default(),
            has_path: self.paths.contains_key(&ix),
            copied: self.copied == Some(ix),
            selected: self.is_selected(ix),
        }
    }

    fn file_headers(&self) -> impl Iterator<Item = &String> {
        self.lines
            .iter()
            .filter(|line| line.kind == LineKind::File)
            .map(|line| &line.text)
    }

    pub fn all_collapsed(&self) -> bool {
        self.file_headers()
            .all(|header| self.collapsed.contains(header))
    }

    /// Collapses every file, or expands them all when they already are collapsed.
    fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.all_collapsed() {
            self.collapsed.clear();
        } else {
            self.collapsed = self.file_headers().cloned().collect();
        }
        self.update_rows();
        cx.notify();
    }

    /// `update_visible` for a change the user made (collapse, filter). The selection buttons
    /// are placed in the window, so they'd stay put while the lines move under them.
    fn update_rows(&mut self) {
        self.actions_at = None;
        self.update_visible();
    }

    fn update_visible(&mut self) {
        let query = self.query.to_ascii_lowercase();
        self.visible.clear();
        self.matching_files = 0;
        self.total_files = 0;
        let mut start = 0;
        while start < self.lines.len() {
            // A file spans from its header to the next header (or the end).
            let end = self.lines[start + 1..]
                .iter()
                .position(|line| line.kind == LineKind::File)
                .map_or(self.lines.len(), |offset| start + 1 + offset);
            let file = &self.lines[start..end];
            self.total_files += 1;
            let contains = |text: &str| text.to_ascii_lowercase().contains(&query);
            // File headers match on the path they show, so a query like "git" doesn't match
            // every file through the `diff --git` prefix.
            let matches = query.is_empty()
                || contains(self.header_label(start))
                || file[1..].iter().any(|line| contains(&line.text));
            if matches {
                self.matching_files += 1;
                if self.collapsed.contains(&file[0].text) {
                    self.visible.push(Row::Line(start));
                } else {
                    for ix in start..end {
                        // A gap before the file's header is the previous file's last one.
                        if ix != start
                            && let Some(&gap) = self.expanders.get(&ix)
                        {
                            self.visible.push(Row::Expander(gap));
                        }
                        if !self.merged.contains(&ix) {
                            self.visible.push(Row::Line(ix));
                        }
                        self.push_comment_rows(ix);
                    }
                    if let Some(&gap) = self.expanders.get(&end) {
                        self.visible.push(Row::Expander(gap));
                    }
                }
            }
            start = end;
        }
        // The font is monospace, so the most characters is the widest row.
        // Comment rows don't scroll sideways, so they don't count.
        self.widest = (0..self.visible.len())
            .max_by_key(|&row| match self.visible[row] {
                Row::Line(ix) => display_width(&self.lines[ix]),
                Row::Comment { .. } | Row::Expander(_) => 0,
            })
            .unwrap_or(0);
    }

    /// Adds rows for the comments shown under line `ix`.
    fn push_comment_rows(&mut self, ix: usize) {
        let Some(comments) = self.comments_at.get(&ix) else {
            return;
        };
        for &(id, text_lines) in comments {
            // Header row, then one per line of text.
            self.visible
                .extend((0..=text_lines).map(|line| Row::Comment { id, line }));
        }
    }

    /// Places comments under the lines they're on.
    fn update_comments(&mut self, cx: &mut Context<Self>) {
        self.comments_at.clear();
        self.commented.clear();
        let comments = if self.shows_comments() {
            self.review.read(cx).comments()
        } else {
            &[]
        };
        for comment in comments {
            if let Some(range) = review::find(&self.lines, comment) {
                self.commented.extend(range.clone());
                // An empty text still gets a row, for the placeholder.
                let text_lines = comment.text.split('\n').count();
                self.comments_at
                    .entry(range.end - 1)
                    .or_default()
                    .push((comment.id, text_lines));
            }
        }
        self.update_visible();
    }

    /// What a file header shows: its path, or the raw `diff --git` remainder when git quoted
    /// the path and it couldn't be parsed.
    fn header_label(&self, ix: usize) -> &str {
        match self.paths.get(&ix) {
            Some(path) => path,
            None => {
                let text = &self.lines[ix].text;
                text.strip_prefix(FILE_PREFIX).unwrap_or(text)
            }
        }
    }

    fn on_filter_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" {
            self.clear_filter(cx);
            self.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn clear_filter(&mut self, cx: &mut Context<Self>) {
        self.query.clear();
        self.filter_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.update_rows();
    }

    fn render_filter(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let input = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .child(
                div()
                    .debug_selector(|| "diff-filter-icon".into())
                    .mr_1p5()
                    .child(icon(Icon::Search).text_color(rgb(theme.text_muted))),
            )
            .child(div().flex_1().min_w_0().child(self.filter_input.clone()));

        div()
            .id("diff-filter")
            .debug_selector(|| "diff-filter".into())
            .on_key_down(cx.listener(Self::on_filter_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.stop_editing(cx);
                    this.filter_input.focus_handle(cx).focus(window);
                    // Otherwise the view's own handler would take focus back.
                    cx.stop_propagation();
                }),
            )
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .h(px(28.))
            .px_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .cursor_text()
            .child(input)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .children(self.render_selection_actions(cx))
                    .children(self.render_review_button(cx))
                    .when(!self.query.is_empty(), |this| {
                        this.child(div().text_color(rgb(theme.text_muted)).child(format!(
                            "{} of {} files",
                            self.matching_files, self.total_files
                        )))
                    })
                    .child(
                        icon_button("diff-commits", Icon::History, theme.text_muted, &theme)
                            .debug_selector(|| "diff-commits".into())
                            .tooltip(Tooltip::text("Commits"))
                            // Keeps the filter (and the list, when open) from taking focus.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, window, cx| {
                                if this.commits_open {
                                    this.close_commits(window, cx);
                                } else {
                                    this.open_commits(window, cx);
                                }
                            })),
                    )
                    .children(self.render_mode_toggle(cx))
                    .child(
                        icon_button("diff-open-folder", Icon::Folder, theme.text_muted, &theme)
                            .debug_selector(|| "diff-open-folder".into())
                            .tooltip(Tooltip::text("Show diff of another folder"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.pick_folder(cx))),
                    )
                    .when(self.total_files > 0, |this| {
                        let all_collapsed = self.all_collapsed();
                        this.child(
                            icon_button(
                                "diff-toggle-all",
                                if all_collapsed {
                                    Icon::ExpandAll
                                } else {
                                    Icon::CollapseAll
                                },
                                theme.text_muted,
                                &theme,
                            )
                            .debug_selector(|| "diff-toggle-all".into())
                            .tooltip(Tooltip::text(if all_collapsed {
                                "Expand all files"
                            } else {
                                "Collapse all files"
                            }))
                            // Keep the click from focusing the filter input around it.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx))),
                        )
                    }),
            )
    }
}

impl DiffView {
    /// Whether the "Uncommitted | Branch" switch shows: in linked worktrees, and to leave the
    /// branch mode anywhere.
    pub fn mode_toggle_shown(&self) -> bool {
        self.linked || self.mode == DiffMode::Branch
    }

    /// "Uncommitted | Branch" switch.
    fn render_mode_toggle(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = Theme::get(cx);
        if !self.mode_toggle_shown() {
            return None;
        }
        let (branch_label, branch_tooltip) = match (&self.base_branch, &self.dependency) {
            (Some(base), Some(dependency)) if base.dependency => (
                format!("Branch vs task {}", dependency.task),
                format!(
                    "Everything since this branch left task {}'s branch ({}), committed or not, \
                     as its PR shows",
                    dependency.task, base.branch
                ),
            ),
            (base, _) => (
                match base {
                    Some(base) => format!("Branch vs {}", base.branch),
                    None => "Branch".to_string(),
                },
                "Everything since this branch left the main worktree's branch, committed or not"
                    .to_string(),
            ),
        };
        let option = |id: &'static str, label: String, mode: DiffMode, tooltip: String| {
            let selected = self.mode == mode;
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_1p5()
                .rounded_sm()
                .when(selected, |this| {
                    this.bg(rgb(theme.border)).text_color(rgb(theme.text))
                })
                .when(!selected, |this| {
                    this.text_color(rgb(theme.text_muted))
                        .cursor_pointer()
                        .hover(|style| style.text_color(rgb(theme.text)))
                })
                .tooltip(Tooltip::text(tooltip))
                // Keep the click from focusing the filter input around it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.set_mode(mode.clone(), cx)))
                .child(label)
        };
        Some(
            div()
                .flex()
                .items_center()
                .p_0p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme.border))
                .child(option(
                    "diff-mode-uncommitted",
                    "Uncommitted".to_string(),
                    DiffMode::Uncommitted,
                    "Changes not committed yet".to_string(),
                ))
                .child(option(
                    "diff-mode-branch",
                    branch_label,
                    DiffMode::Branch,
                    branch_tooltip,
                )),
        )
    }

    /// Whether the comment / send buttons for the selection are showing.
    pub fn selection_actions_shown(&self) -> bool {
        self.actions_at.is_some()
    }

    /// Comment and send buttons next to where the selection ended.
    fn render_selection_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let theme = Theme::get(cx);
        let position = self.actions_at?;
        // Right of the pointer, centered on the line, so it doesn't cover what was selected.
        let offset = point(rems(0.75), -LINE_HEIGHT / 2. - rems(0.1875));
        let position = position + offset.map(|r| r.to_pixels(window.rem_size()));
        Some(deferred(
            anchored().position(position).child(
                div()
                    .debug_selector(|| "diff-selection-actions".into())
                    .occlude()
                    .flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.diff_file_header))
                    .shadow_md()
                    // Don't restart the selection or move focus before the click lands.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .when(self.shows_comments(), |this| {
                        this.child(
                            icon_button(
                                "diff-selection-comment",
                                Icon::Comment,
                                theme.text,
                                &theme,
                            )
                            .debug_selector(|| "diff-selection-comment".into())
                            .tooltip(Tooltip::text("Comment"))
                            .on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.comment_selection(window, cx)
                                }),
                            ),
                        )
                    })
                    .child(
                        icon_button("diff-selection-send", Icon::Send, theme.text, &theme)
                            .debug_selector(|| "diff-selection-send".into())
                            .tooltip(Tooltip::text("Send to agent (⌘↩)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_selection(&SendSelection, window, cx)
                            })),
                    ),
            ),
        ))
    }

    /// Selected line count with a copy button; None without a selection.
    fn render_selection_actions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = Theme::get(cx);
        let count = self.selected_lines().len();
        if count == 0 {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .gap_1()
                // Keep clicks from focusing the filter input around the buttons.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .debug_selector(|| "diff-selection-count".into())
                        .text_color(rgb(theme.text_muted))
                        .child(if count == 1 {
                            "1 line".to_string()
                        } else {
                            format!("{count} lines")
                        }),
                )
                .child(
                    icon_button("diff-copy-selection", Icon::Copy, theme.text_muted, &theme)
                        .debug_selector(|| "diff-copy-selection".into())
                        .tooltip(Tooltip::text("Copy selected lines (⌘C)"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.copy_selection(&Copy, window, cx)
                        })),
                ),
        )
    }
}

impl DiffView {
    pub fn commits_open(&self) -> bool {
        self.commits_open
    }

    /// The commits the list shows, newest first.
    pub fn commits(&self) -> &[git::Commit] {
        &self.commits
    }

    /// Opens the list of the latest commits and focuses it for the arrow keys.
    pub fn open_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_editing(cx);
        self.commits_open = true;
        // Starts on the commit shown, if it's in the list.
        self.commit_ix = match &self.mode {
            DiffMode::Commit(sha) => self.commits.iter().position(|c| &c.sha == sha),
            _ => None,
        }
        .unwrap_or(0);
        self.load_commits(cx);
        if self.commits_blur.is_none() {
            let blur = cx.on_blur(&self.commits_focus, window, |this, _, cx| {
                this.commits_open = false;
                cx.notify();
            });
            self.commits_blur = Some(blur);
        }
        self.commits_focus.focus(window);
        cx.notify();
    }

    fn close_commits(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commits_open = false;
        self.focus_handle.focus(window);
        cx.notify();
    }

    fn load_commits(&mut self, cx: &mut Context<Self>) {
        let repo = self.repo.clone();
        self.commits_loading = true;
        let log = cx.background_spawn(async move { git::log(&repo, COMMIT_LIMIT) });
        self.commits_load = cx.spawn(async move |this, cx| {
            let log = log.await;
            let _ = this.update(cx, |this, cx| {
                this.commits_loading = false;
                match log {
                    Ok(commits) => {
                        this.commits = commits;
                        this.commits_error = None;
                    }
                    Err(err) => {
                        this.commits.clear();
                        this.commits_error = Some(err);
                    }
                }
                this.commit_ix = this.commit_ix.min(this.commits.len().saturating_sub(1));
                cx.notify();
            });
        });
    }

    /// Shows the diff of commit `ix` of the list, closing it.
    fn pick_commit(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(commit) = self.commits.get(ix).cloned() else {
            return;
        };
        self.close_commits(window, cx);
        self.set_mode(DiffMode::Commit(commit.sha.clone()), cx);
        // The header shows it right away; the load confirms it.
        self.commit = Some(commit);
    }

    fn on_commits_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event.keystroke.key.as_str() {
            "up" => self.commit_ix = self.commit_ix.saturating_sub(1),
            "down" => {
                self.commit_ix = (self.commit_ix + 1).min(self.commits.len().saturating_sub(1))
            }
            "enter" => self.pick_commit(self.commit_ix, window, cx),
            "escape" => self.close_commits(window, cx),
            _ => return,
        }
        self.commits_scroll
            .scroll_to_item(self.commit_ix, ScrollStrategy::Top);
        cx.stop_propagation();
        cx.notify();
    }

    /// The commit list popover, under the toolbar's right end.
    fn render_commits(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.commits_open {
            return None;
        }
        let theme = Theme::get(cx);
        let content = if !self.commits.is_empty() {
            let rows = self.commits.len().min(COMMIT_ROWS);
            uniform_list(
                "diff-commit-list",
                self.commits.len(),
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|ix| this.render_commit_row(ix, cx)).collect()
                }),
            )
            .track_scroll(self.commits_scroll.clone())
            .h(self.row_height * rows as f32)
            .into_any_element()
        } else if let Some(error) = &self.commits_error {
            message(error.clone(), theme.error)
        } else {
            message(
                if self.commits_loading {
                    "Loading…"
                } else {
                    "No commits yet"
                },
                theme.text_muted,
            )
        };
        Some(
            div()
                .id("diff-commits-popover")
                .debug_selector(|| "diff-commits-popover".into())
                .track_focus(&self.commits_focus)
                .on_key_down(cx.listener(Self::on_commits_key))
                // Keeps the view from taking focus, which would close the list.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                .occlude()
                .absolute()
                // Under the toolbar.
                .top(px(28.))
                .right_2()
                .w(rems(36.))
                .max_w_full()
                .py_0p5()
                .rounded_md()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.diff_file_header))
                .shadow_md()
                .child(content),
        )
    }

    fn render_commit_row(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let commit = &self.commits[ix];
        let tooltip = format!(
            "{} · {} · {}\n\n{}",
            commit.short_sha, commit.author, commit.date, commit.subject
        );
        div()
            .id(("diff-commit-row", ix))
            .debug_selector(move || format!("diff-commit-row-{ix}"))
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(LINE_HEIGHT)
            .px_2()
            .whitespace_nowrap()
            .cursor_pointer()
            .when(ix == self.commit_ix, |row| row.bg(rgb(theme.selection)))
            .when(ix != self.commit_ix, |row| {
                row.hover(|style| style.bg(rgb(theme.diff_file_header_hover)))
            })
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _, window, cx| this.pick_commit(ix, window, cx)))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.diff_hunk))
                    .child(commit.short_sha.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(commit.subject.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{} · {}", commit.author, commit.date)),
            )
            .into_any_element()
    }

    /// In commit mode, the commit's sha, subject, author and date, with a button back to the
    /// uncommitted changes.
    fn render_commit_header(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let DiffMode::Commit(sha) = &self.mode else {
            return None;
        };
        let theme = Theme::get(cx);
        let (short_sha, subject, details) = match &self.commit {
            Some(commit) => (
                commit.short_sha.clone(),
                commit.subject.clone(),
                format!("{} · {}", commit.author, commit.date),
            ),
            None => (sha.chars().take(7).collect(), String::new(), String::new()),
        };
        Some(
            div()
                .debug_selector(|| "diff-commit-header".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_2()
                .h(px(28.))
                .px_2()
                .border_b_1()
                .border_color(rgb(theme.border))
                .whitespace_nowrap()
                .child(icon(Icon::History).text_color(rgb(theme.text_muted)))
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(theme.diff_hunk))
                        .child(short_sha),
                )
                .child(
                    div()
                        .id("diff-commit-subject")
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .when(!subject.is_empty(), |this| {
                            this.tooltip(Tooltip::text(subject.clone()))
                        })
                        .child(subject),
                )
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(theme.text_muted))
                        .child(details),
                )
                .child(
                    icon_button("diff-commit-back", Icon::Close, theme.text_muted, &theme)
                        .debug_selector(|| "diff-commit-back".into())
                        .tooltip(Tooltip::text("Back to uncommitted changes"))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(
                            cx.listener(|this, _, _, cx| this.set_mode(DiffMode::Uncommitted, cx)),
                        ),
                ),
        )
    }
}

impl DiffView {
    /// "Code review (N)" button, shown once the repo has comments.
    fn render_review_button(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let theme = Theme::get(cx);
        let count = self.review.read(cx).comments().len();
        (count > 0).then(|| {
            div()
                .id("diff-review-button")
                .debug_selector(|| "diff-review-button".into())
                .flex()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_muted))
                .hover(|style| style.bg(rgb(theme.border)).text_color(rgb(theme.text)))
                .child(icon(Icon::Review).text_color(rgb(theme.accent)))
                .child(format!("Code review ({count})"))
                .tooltip(Tooltip::text("Open code review (⇧⌘R)"))
                // Keep the click from focusing the filter input around it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenReview)))
        })
    }

    fn render_comment_row(
        &self,
        id: usize,
        line: usize,
        scroll_x: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let text = self
            .review
            .read(cx)
            .comment(id)
            .map(|comment| comment.text.clone())
            .unwrap_or_default();
        let editing =
            self.editing == Some(id) && self.comment_input.focus_handle(cx).is_focused(window);
        let text_lines: Vec<&str> = text.split('\n').collect();
        // Like file headers, the box is placed back by the horizontal scroll so it stays in view.
        let bar = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(scroll_x)
            .right_0()
            .pl_2()
            .pr_1()
            .ml_4()
            .bg(rgb(theme.diff_comment))
            .border_l_2()
            .border_color(rgb(theme.accent))
            .flex()
            .items_center()
            .overflow_hidden()
            .whitespace_nowrap();
        let bar = if line == 0 {
            bar.justify_between()
                .text_size(HEADER_FONT_SIZE)
                .text_color(rgb(theme.text_muted))
                .child("Comment")
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(
                            icon_button(
                                ("diff-comment-send", id),
                                Icon::Send,
                                theme.text_muted,
                                &theme,
                            )
                            .debug_selector(move || format!("diff-comment-send-{id}"))
                            .tooltip(Tooltip::text("Send to agent (⌘↩)"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| this.send_comment(id, cx))),
                        )
                        .child(
                            icon_button(
                                ("diff-comment-delete", id),
                                Icon::Trash,
                                theme.text_muted,
                                &theme,
                            )
                            .debug_selector(move || format!("diff-comment-delete-{id}"))
                            .tooltip(Tooltip::text("Delete comment"))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.delete_comment(id, cx)),
                            ),
                        ),
                )
        } else if editing {
            // Every row shows the whole input moved up to its own line and clipped to the row,
            // so the input works as one box (clicks, drags, cursor) while rows scroll by.
            bar.child(
                div()
                    .absolute()
                    .left_2()
                    .right_1()
                    .top(-LINE_HEIGHT * (line - 1) as f32)
                    .child(text_input::element(&self.comment_input)),
            )
        } else if text.is_empty() {
            bar.text_color(rgb(theme.text_muted))
                .child("Write a comment…")
        } else {
            bar.child(text_lines[line - 1].replace('\t', "    "))
        };
        div()
            .id(("diff-comment", id * 10_000 + line))
            .debug_selector(move || format!("diff-comment-{id}-{line}"))
            .relative()
            .w_full()
            .h(LINE_HEIGHT)
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.start_editing(id, window, cx);
                    // Otherwise the view's own handler would take focus back.
                    cx.stop_propagation();
                }),
            )
            .child(bar)
            .into_any_element()
    }
}

impl DiffView {
    /// Row standing for hidden unchanged lines, with buttons to show more of them: up / down
    /// by `EXPAND_LINES`, or all at once when there are no more than that.
    fn render_expander(
        &self,
        gap_ix: usize,
        scroll_x: Pixels,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let gap = &self.gaps[gap_ix];
        let hidden = gap.lines.len() as u32;
        let button = |how: Expand, which: Icon, name: &'static str, tooltip: String| {
            icon_button(
                SharedString::from(format!("diff-expand-{name}-{gap_ix}")),
                which,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || format!("diff-expand-{name}-{gap_ix}"))
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _, _, cx| this.expand(gap_ix, how, cx)))
        };
        let mut buttons = Vec::new();
        if hidden <= EXPAND_LINES {
            let lines = if hidden == 1 { "line" } else { "lines" };
            buttons.push(button(
                Expand::All,
                Icon::UnfoldVertical,
                "all",
                format!("Show {hidden} hidden {lines}"),
            ));
        } else {
            // Above the first hunk nothing continues downward, below the last nothing upward.
            if !gap.top {
                buttons.push(button(
                    Expand::Down,
                    Icon::ChevronDown,
                    "down",
                    format!("Show {EXPAND_LINES} more lines below"),
                ));
            }
            if !gap.bottom {
                buttons.push(button(
                    Expand::Up,
                    Icon::ChevronUp,
                    "up",
                    format!("Show {EXPAND_LINES} more lines above"),
                ));
            }
        }
        let label = if hidden == 1 {
            "1 unchanged line".to_string()
        } else {
            format!("{hidden} unchanged lines")
        };
        // Like file headers, placed back by the horizontal scroll so it stays in view.
        let bar = div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(scroll_x)
            .right_0()
            .px_2()
            .bg(rgb(theme.diff_file_header))
            .flex()
            .items_center()
            .gap_1()
            .text_size(HEADER_FONT_SIZE)
            .text_color(rgb(theme.text_muted))
            .children(buttons)
            .child(div().ml_1().child(label));
        div()
            .id(("diff-expander", gap_ix))
            .debug_selector(move || format!("diff-expander-{gap_ix}"))
            .relative()
            .w_full()
            .h(LINE_HEIGHT)
            .child(bar)
            .into_any_element()
    }
}

impl EventEmitter<SendText> for DiffView {}
impl EventEmitter<OpenReview> for DiffView {}
impl EventEmitter<OpenFolder> for DiffView {}
impl EventEmitter<OpenFile> for DiffView {}

impl Focusable for DiffView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for DiffView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        self.row_height = LINE_HEIGHT.to_pixels(window.rem_size());
        let body = if let Some(error) = &self.error {
            message(error.clone(), theme.error)
        } else if self.lines.is_empty() {
            message(
                if self.loading {
                    "Loading…"
                } else {
                    "No changes"
                },
                theme.text_muted,
            )
        } else if self.visible.is_empty() {
            message("No files match the filter", theme.text_muted)
        } else {
            // Rows are built from the entity on demand, so only visible lines are rendered.
            uniform_list(
                "diff-lines",
                self.visible.len(),
                cx.processor(|this, range: Range<usize>, window, cx| {
                    let query = this.query.to_ascii_lowercase();
                    let scroll_x = -this.scroll.0.borrow().base_handle.offset().x;
                    range
                        .map(|row| {
                            let ix = match this.visible[row] {
                                Row::Line(ix) => ix,
                                Row::Comment { id, line } => {
                                    return this.render_comment_row(id, line, scroll_x, window, cx);
                                }
                                Row::Expander(gap) => {
                                    return this.render_expander(gap, scroll_x, cx);
                                }
                            };
                            let line = &this.lines[ix];
                            if line.kind == LineKind::File {
                                let header = this.file_header(ix);
                                render_header(header, ix, scroll_x, false, &query, cx)
                            } else {
                                let state = LineState {
                                    number: this.numbers.get(ix).copied().unwrap_or_default(),
                                    number_width: this.number_width,
                                    selected: this.is_selected(ix),
                                    commented: this.commented.contains(&ix),
                                    hovered: this.hovered == Some(ix),
                                };
                                render_line(line, ix, state, scroll_x, &query, cx)
                            }
                        })
                        .collect()
                }),
            )
            .size_full()
            .track_scroll(self.scroll.clone())
            // Long lines scroll sideways instead of being cut off at the panel edge.
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(Some(self.widest))
            .into_any_element()
        };
        // Drawn over the list rather than in it, so it stays while the file's lines scroll by.
        let sticky = (!self.visible.is_empty() && self.error.is_none())
            .then(|| self.sticky_header())
            .flatten()
            .map(|(ix, shift)| {
                let query = self.query.to_ascii_lowercase();
                div()
                    .absolute()
                    .top(shift)
                    .left_0()
                    .right_0()
                    .child(render_header(
                        self.file_header(ix),
                        ix,
                        px(0.),
                        true,
                        &query,
                        cx,
                    ))
            });

        div()
            .debug_selector(|| "diff".into())
            .track_focus(&self.focus_handle)
            .key_context("DiffView")
            .on_action(cx.listener(|this, _: &Refresh, _, cx| this.refresh(cx)))
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::send_selection))
            // The filter handles its own escape (and stops it) before it gets here.
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selection.take().is_some() {
                    this.actions_at = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, window, cx| {
                    if !std::mem::take(&mut this.selecting) || this.selection.is_none() {
                        return;
                    }
                    if std::mem::take(&mut this.deselect)
                        && this.selection.is_some_and(|(anchor, head)| anchor == head)
                    {
                        this.selection = None;
                        cx.notify();
                        return;
                    }
                    if this.draft.is_empty() {
                        // A finished click, drag or shift-click: offer comment / send there.
                        this.actions_at = Some(event.position);
                        cx.notify();
                    } else {
                        // Shift-click while typing a comment moves it to the new lines.
                        this.comment_selection(window, cx);
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &FocusFilter, window, cx| {
                this.stop_editing(cx);
                this.filter_input.focus_handle(cx).focus(window);
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.stop_editing(cx);
                    this.focus_handle.focus(window);
                }),
            )
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .children(self.render_selection_popup(window, cx))
            .child(self.render_filter(cx))
            .children(self.render_commit_header(cx))
            .child(
                // Holds the inline comment's focus and keys; always rendered, unlike the
                // comment's rows, which scroll in and out of the list.
                text_input::bind(div(), &self.comment_input, window, cx)
                    .on_key_down(cx.listener(Self::on_comment_key))
                    // The buttons are placed in the window, so they'd float away from the lines.
                    .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                        if this.actions_at.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .relative()
                    // Clips the pinned header as the next one pushes it up.
                    .overflow_hidden()
                    .flex_1()
                    .min_h_0()
                    .child(body)
                    .children(sticky),
            )
            // Outside the comment input's key context, whose bindings would take the arrow keys.
            .children(self.render_commits(cx))
    }
}

/// Row width in characters, as rendered (tabs expanded). File headers don't scroll, so 0.
fn display_width(line: &DiffLine) -> usize {
    match line.kind {
        LineKind::File => 0,
        _ => line
            .text
            .chars()
            .map(|ch| if ch == '\t' { 4 } else { 1 })
            .sum(),
    }
}

/// Byte ranges of `query` (already lowercase) in `text`, ASCII case-insensitive.
fn match_ranges(text: &str, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    // ASCII lowercasing keeps byte offsets identical to `text`.
    text.to_ascii_lowercase()
        .match_indices(query)
        .map(|(start, _)| start..start + query.len())
        .collect()
}

/// File header row state.
struct FileHeader<'a> {
    label: &'a str,
    collapsed: bool,
    // Added and removed lines in the file.
    counts: (usize, usize),
    has_path: bool,
    copied: bool,
    selected: bool,
}

/// Paths keyed by the index of each file's `diff --git` line.
fn file_paths(lines: &[DiffLine]) -> HashMap<usize, String> {
    let starts: Vec<usize> = (0..lines.len())
        .filter(|&ix| lines[ix].kind == LineKind::File)
        .collect();
    starts
        .iter()
        .enumerate()
        .filter_map(|(n, &start)| {
            let end = starts.get(n + 1).copied().unwrap_or(lines.len());
            git::file_path(&lines[start..end]).map(|path| (start, path))
        })
        .collect()
}

/// Added and removed line counts keyed by the index of each file's `diff --git` line.
fn file_counts(lines: &[DiffLine]) -> HashMap<usize, (usize, usize)> {
    let mut counts = HashMap::new();
    // The diff starts with a file header, so every changed line belongs to one.
    let mut file = 0;
    for (ix, line) in lines.iter().enumerate() {
        match line.kind {
            LineKind::File => file = ix,
            LineKind::Added => counts.entry(file).or_insert((0, 0)).0 += 1,
            LineKind::Removed => counts.entry(file).or_insert((0, 0)).1 += 1,
            _ => {}
        }
    }
    counts
}

/// `text` with background highlights on matches of `query` (already lowercase).
fn highlighted(text: String, query: &str, theme: &Theme) -> StyledText {
    let highlight = HighlightStyle {
        background_color: Some(rgb(theme.diff_match).into()),
        ..Default::default()
    };
    let highlights: Vec<_> = match_ranges(&text, query)
        .into_iter()
        .map(|range| (range, highlight))
        .collect();
    StyledText::new(text).with_highlights(highlights)
}

fn render_header(
    header: FileHeader,
    ix: usize,
    scroll_x: Pixels,
    sticky: bool,
    query: &str,
    cx: &mut Context<DiffView>,
) -> AnyElement {
    let theme = Theme::get(cx);
    // The pinned copy gets its own names so tests can tell it from the in-list header.
    let name = if sticky { "diff-sticky" } else { "diff" };
    // The list widens rows by the horizontal scroll offset and shifts them left by it; the bar
    // is placed back by that offset so it stays put. Absolute, so it doesn't add to the
    // measured content width either.
    let bar = div()
        .id(("diff-file", ix))
        .debug_selector(move || format!("{name}-file-{ix}"))
        .absolute()
        .top_0()
        .bottom_0()
        .left(scroll_x)
        .right_0()
        .px_2()
        .bg(rgb(if header.selected && !sticky {
            theme.selection
        } else {
            theme.diff_file_header
        }))
        // Clicking it folds the file; a selected header keeps its selection color.
        .when(!header.selected || sticky, |this| {
            this.hover(|style| style.bg(rgb(theme.diff_file_header_hover)))
        })
        .font_weight(gpui::FontWeight::BOLD)
        .cursor_pointer()
        .on_click(cx.listener(move |this, _, _, cx| this.toggle_file(ix, cx)))
        .flex()
        .items_center()
        .justify_between()
        .gap_1()
        .child(
            icon(if header.collapsed {
                Icon::ChevronRight
            } else {
                Icon::ChevronDown
            })
            .text_color(rgb(theme.text)),
        )
        .child(
            div()
                .debug_selector(move || format!("{name}-file-label-{ix}"))
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(HEADER_FONT_SIZE)
                // Own line height so the text box hugs the glyphs and the bar's `items_center`
                // centers it, rather than sitting in the inherited code-line height.
                .line_height(HEADER_FONT_SIZE * 1.3)
                .child(highlighted(header.label.to_string(), query, &theme)),
        )
        // Collapsed files show how big their change is; open ones show the lines themselves.
        .when(header.collapsed && header.counts != (0, 0), |this| {
            let (added, removed) = header.counts;
            this.child(
                div()
                    .debug_selector(move || format!("{name}-file-counts-{ix}"))
                    .flex()
                    .gap_1()
                    .text_size(HEADER_FONT_SIZE)
                    .line_height(HEADER_FONT_SIZE * 1.3)
                    .child(
                        div()
                            .text_color(rgb(theme.diff_added_text))
                            .child(format!("+{added}")),
                    )
                    .child(
                        div()
                            .text_color(rgb(theme.diff_removed_text))
                            .child(format!("-{removed}")),
                    ),
            )
        })
        .when(header.has_path, |this| {
            this.child(
                icon_button(("diff-open", ix), Icon::File, theme.text_muted, &theme)
                    .debug_selector(move || format!("{name}-open-{ix}"))
                    .tooltip(Tooltip::text("Open file preview"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Opening must not also toggle the file.
                        cx.stop_propagation();
                        this.open_file(ix, cx);
                    })),
            )
            .child(
                icon_button(
                    ("diff-copy", ix),
                    if header.copied {
                        Icon::Check
                    } else {
                        Icon::Copy
                    },
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("{name}-copy-{ix}"))
                .tooltip(Tooltip::text(if header.copied {
                    "Copied"
                } else {
                    "Copy path"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    // Copying must not also toggle the file.
                    cx.stop_propagation();
                    this.copy_path(ix, cx);
                })),
            )
        });
    div()
        .relative()
        .w_full()
        .h(LINE_HEIGHT)
        // Dragging a selection across files takes in the headers too.
        .when(!sticky, |this| {
            this.on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.drag_selection(ix, event, cx)
            }))
        })
        .child(bar)
        .into_any_element()
}

/// Text color and background for a diff line of this kind; shared with the review panel.
pub fn line_colors(kind: LineKind, theme: &Theme) -> (u32, Option<u32>) {
    match kind {
        LineKind::File | LineKind::Context => (theme.text, None),
        LineKind::Meta => (theme.text_muted, None),
        LineKind::Hunk => (theme.diff_hunk, None),
        LineKind::Added => (theme.diff_added_text, Some(theme.diff_added_bg)),
        LineKind::Removed => (theme.diff_removed_text, Some(theme.diff_removed_bg)),
    }
}

struct LineState {
    number: (Option<u32>, Option<u32>),
    number_width: usize,
    selected: bool,
    commented: bool,
    hovered: bool,
}

fn render_line(
    line: &DiffLine,
    ix: usize,
    state: LineState,
    scroll_x: Pixels,
    query: &str,
    cx: &mut Context<DiffView>,
) -> AnyElement {
    let theme = Theme::get(cx);
    let (text_color, bg) = line_colors(line.kind, &theme);
    let row_bg = if state.selected {
        theme.selection
    } else {
        bg.unwrap_or(theme.background)
    };
    let width = state.number_width;
    let number = |n: Option<u32>| n.map_or(String::new(), |n| n.to_string());
    let numbers = format!(
        "{:>width$} {:>width$}",
        number(state.number.0),
        number(state.number.1)
    );
    let gutter = || {
        div()
            .flex_none()
            .text_color(rgb(theme.text_muted))
            .child(numbers.clone())
    };
    // Full width so added/removed backgrounds span the panel, not just the text. When scrolled
    // sideways the list widens rows by the offset, so they still reach the edge.
    let row = div()
        .id(("diff-line", ix))
        .debug_selector(move || format!("diff-line-{ix}"))
        .relative()
        .flex()
        .w_full()
        .h(LINE_HEIGHT)
        .px_2()
        .whitespace_nowrap()
        .text_color(rgb(text_color))
        .when_some(bg, |row, bg| row.bg(rgb(bg)))
        .when(state.selected, |row| row.bg(rgb(theme.selection)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.select_line(ix, event.modifiers.shift, cx)
            }),
        )
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.hover_line(ix, *hovered, cx)))
        .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
            this.drag_selection(ix, event, cx)
        }))
        .child(gutter().mr_2())
        // Tabs have no fixed width in gpui text; expand them so indentation lines up.
        .child(highlighted(line.text.replace('\t', "    "), query, &theme))
        // The in-flow gutter makes room for the numbers; this opaque copy over it stays in view
        // when scrolled sideways while the code slides under it.
        .child(
            gutter()
                .debug_selector(move || format!("diff-line-number-{ix}"))
                .absolute()
                .top_0()
                .left(scroll_x)
                .pl_2()
                // Padding, not margin, so code doesn't show between the numbers and the text.
                .pr_2()
                .bg(rgb(row_bg)),
        );
    // Marks lines that have a comment; absolute so the text doesn't shift.
    let row = row.when(state.commented, |row| {
        row.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left(scroll_x)
                .w(px(2.))
                .bg(rgb(theme.accent)),
        )
    });
    // Over the row (incl. the opaque gutter), so it tints any line color.
    row.when(state.hovered, |row| {
        row.child(
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .right_0()
                .bg(rgb(theme.diff_line_hover))
                .opacity(LINE_HOVER_OPACITY),
        )
    })
    .into_any_element()
}

fn message(text: impl Into<gpui::SharedString>, color: u32) -> AnyElement {
    div()
        .p_2()
        .text_color(rgb(color))
        .child(text.into())
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn match_ranges_ignore_ascii_case() {
        assert_eq!(match_ranges("Foo foo FOO", "foo"), [0..3, 4..7, 8..11]);
        assert_eq!(match_ranges("héllo Hello", "hello"), vec![7..12]);
        assert!(match_ranges("anything", "").is_empty());
    }

    #[test]
    fn file_counts_per_header() {
        let lines = git::parse(
            "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1,2 +1,2 @@\n-x\n+y\n+z\n\
             diff --git a/b b/b\n--- a/b\n+++ b/b\n@@ -1 +0,0 @@\n-gone\n",
        );
        assert_eq!(
            file_counts(&lines),
            HashMap::from([(0, (2, 1)), (7, (0, 1))])
        );
    }
}
