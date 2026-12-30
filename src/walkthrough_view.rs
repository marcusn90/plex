//! Walkthrough panel: a task's (or tracked PR's) changes step by step, in the order its lead
//! (or Claude Code) laid them out (`propose_walkthrough`): each step's code (diff lines where it
//! changed) under its explanation, with comments and questions; after the last step, the
//! changes no step shows.

use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, MouseDownEvent,
    MouseMoveEvent, Rems, SharedString, Task, Window, actions, div, prelude::*, px, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_view::line_colors;
use crate::git::{self, DiffLine, LineKind};
use crate::icon::{Icon, icon, icon_button};
use crate::markdown::{self, Block};
use crate::markdown_view;
use crate::panel::SendText;

use crate::review::Review;
use crate::task_mcp::{self, Walkthrough};
use crate::task_view::{StopWalkthrough, WalkMeThrough, generating_walkthrough};
use crate::terminal_view::OpenFile;
use crate::text_input::{self, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

actions!(walkthrough, [PreviousStep, NextStep]);

/// Whose walkthrough it is: a task's (by id), or a tracked PR row's (`Tracked::id`). It decides
/// where it's saved and where questions go (the task's lead, the row's agent).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Subject {
    Task(String),
    Tracked(String),
}

/// A branch whose changes a walkthrough shows: a task agent's, or a tracked PR's.
#[derive(Clone, Debug, PartialEq)]
pub struct Branch {
    // What steps call it (`Step::agent`).
    pub name: String,
    pub worktree: PathBuf,
    // "repo · branch", and its worktree's color.
    pub place: String,
    pub color: u32,
    // The branch its changes are since, when not the main branch (a dependency's, a PR's base).
    pub base: Option<String>,
}

/// Emitted when another page shows: the workspace saves it with the task (or tracked PR).
pub struct PageChanged(pub usize);

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
// Unchanged lines shown around a step's range.
const CONTEXT_LINES: u32 = 3;

/// A line of a step's code: from the worktree's diff (`diff_ix`) where the file changed there,
/// else the file's own line as context.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub line: DiffLine,
    // New-side line number; none for removed lines.
    pub number: Option<u32>,
    pub diff_ix: Option<usize>,
    // In the step's lines, not the context around them.
    pub in_range: bool,
}

/// A changed part of a worktree no step shows: a hunk (from its first new-side line), or a
/// file changed without hunks (binary, mode).
#[derive(Clone, Debug, PartialEq)]
pub struct Uncovered {
    pub path: String,
    pub line: Option<u32>,
    // The hunk header, or what changed.
    pub text: String,
}

pub struct WalkthroughView {
    subject: Subject,
    walkthrough: Walkthrough,
    // The task's agents (a tracked PR's branches): name, worktree, its "repo · branch" and its
    // color.
    agents: Vec<(String, PathBuf, String, u32)>,
    // Each agent's worktree's review comments, shared with its diff and review panels.
    reviews: HashMap<PathBuf, Entity<Review>>,
    // The branch a worktree's diff is since when not the main branch (a dependency's a
    // dependent task agent started from, a PR's base), like its PR.
    bases: HashMap<PathBuf, String>,
    // A step, or (`steps.len()`) the changes no step shows.
    page: usize,
    // Loaded in the background: each worktree's branch diff, each step's file lines now.
    diffs: HashMap<PathBuf, Result<Vec<DiffLine>, String>>,
    files: Vec<Result<Vec<String>, String>>,
    loaded: bool,
    // Whether a new walkthrough is being generated, since when (its elapsed time ticks while
    // it is: `_tick`); set by the workspace.
    generating: bool,
    started: Option<Instant>,
    _tick: Option<Task<()>>,
    // How the last run ended without a walkthrough (failed, stopped); set by the workspace,
    // cleared as the next one starts.
    ended: Option<String>,
    // The page's code and explanation.
    rows: Vec<Row>,
    blocks: Vec<Block>,
    // Selected rows (anchor, head), to comment on.
    selection: Option<(usize, usize)>,
    list_open: bool,
    comment_input: Entity<TextInput>,
    ask_input: Entity<TextInput>,
    focus_handle: FocusHandle,
}

impl EventEmitter<PageChanged> for WalkthroughView {}
impl EventEmitter<SendText> for WalkthroughView {}
impl EventEmitter<OpenFile> for WalkthroughView {}
impl EventEmitter<WalkMeThrough> for WalkthroughView {}
impl EventEmitter<StopWalkthrough> for WalkthroughView {}

impl WalkthroughView {
    /// `subject`'s walkthrough, empty until `set_shown`.
    pub fn new(subject: Subject, cx: &mut Context<Self>) -> Self {
        let ask = match subject {
            Subject::Task(_) => "Ask the lead about this step",
            Subject::Tracked(_) => "Ask its agent about this step",
        };
        Self {
            subject,
            walkthrough: Walkthrough::default(),
            agents: Vec::new(),
            reviews: HashMap::new(),
            bases: HashMap::new(),
            page: 0,
            diffs: HashMap::new(),
            files: Vec::new(),
            loaded: false,
            generating: false,
            started: None,
            _tick: None,
            ended: None,
            rows: Vec::new(),
            blocks: Vec::new(),
            selection: None,
            list_open: false,
            comment_input: cx.new(|cx| TextInput::new(false, "Comment on these lines", cx)),
            ask_input: cx.new(|cx| TextInput::new(false, ask, cx)),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn subject(&self) -> &Subject {
        &self.subject
    }

    pub fn walkthrough(&self) -> &Walkthrough {
        &self.walkthrough
    }

    pub fn page(&self) -> usize {
        self.page
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn generating(&self) -> bool {
        self.generating
    }

    pub fn set_generating(&mut self, generating: bool, cx: &mut Context<Self>) {
        if generating && !self.generating {
            self.started = Some(Instant::now());
            self.ended = None;
            // Redrawn each second for its elapsed time, while it generates.
            self._tick = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    let going = this.update(cx, |this, cx| {
                        cx.notify();
                        this.generating
                    });
                    if !going.unwrap_or(false) {
                        return;
                    }
                }
            }));
        }
        if !generating {
            self._tick = None;
        }
        self.generating = generating;
        cx.notify();
    }

    /// How the last run ended without a walkthrough, if it did (failed, stopped).
    pub fn ended(&self) -> Option<&str> {
        self.ended.as_deref()
    }

    /// Shows how the last run ended without a walkthrough (`None` clears it).
    pub fn set_ended(&mut self, ended: Option<String>, cx: &mut Context<Self>) {
        self.ended = ended;
        cx.notify();
    }

    /// Shows `walkthrough` at `page`, its steps' code in `branches`' worktrees with their
    /// `reviews`; loads the code again in the background.
    pub fn set_shown(
        &mut self,
        walkthrough: Option<Walkthrough>,
        page: usize,
        branches: Vec<Branch>,
        reviews: HashMap<PathBuf, Entity<Review>>,
        cx: &mut Context<Self>,
    ) {
        self.walkthrough = walkthrough.unwrap_or_default();
        self.bases = (branches.iter())
            .filter_map(|branch| Some((branch.worktree.clone(), branch.base.clone()?)))
            .collect();
        self.agents = (branches.into_iter())
            .map(|branch| (branch.name, branch.worktree, branch.place, branch.color))
            .collect();
        self.reviews = reviews;
        self.page = page.min(self.walkthrough.steps.len());
        self.reload(cx);
    }

    /// Reads each worktree's branch diff and each step's file again, in the background.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.loaded = false;
        self.show_page(cx);
        let worktrees: Vec<(PathBuf, Option<String>)> = (self.agents.iter())
            .map(|(_, wt, _, _)| (wt.clone(), self.bases.get(wt).cloned()))
            .collect();
        let steps: Vec<Result<Option<(PathBuf, String)>, String>> = self
            .walkthrough
            .steps
            .iter()
            .map(|step| match &step.error {
                Some(err) => Err(err.clone()),
                // Nothing to read.
                None if step.is_overview() => Ok(None),
                None => Ok(Some((self.worktree(&step.agent)?, step.file.clone()))),
            })
            .collect();
        let loaded = cx.background_spawn(async move {
            let diffs: HashMap<_, _> = worktrees
                .into_iter()
                .map(|(wt, base)| {
                    let diff = git::branch_diff(&wt, base.as_deref()).map(|(_, lines)| lines);
                    (wt, diff)
                })
                .collect();
            let files: Vec<_> = steps
                .into_iter()
                .map(|step| {
                    let Some((worktree, file)) = step? else {
                        return Ok(Vec::new());
                    };
                    // Contained in the worktree: the file came from the lead.
                    git::file_lines(&worktree, &file)
                        .ok_or_else(|| format!("{file} can't be read in {}.", worktree.display()))
                })
                .collect();
            (diffs, files)
        });
        cx.spawn(async move |this, cx| {
            let (diffs, files) = loaded.await;
            let _ = this.update(cx, |this, cx| {
                this.diffs = diffs;
                this.files = files;
                this.loaded = true;
                this.show_page(cx);
            });
        })
        .detach();
    }

    // The worktree of the task's agent (the tracked PR's branch) `name`.
    fn worktree(&self, name: &str) -> Result<PathBuf, String> {
        self.agents
            .iter()
            .find(|(agent, _, _, _)| agent == name)
            .map(|(_, worktree, _, _)| worktree.clone())
            .ok_or_else(|| match self.subject {
                Subject::Task(_) => format!("This task has no agent {name}."),
                Subject::Tracked(_) => format!("{name} isn't checked out here."),
            })
    }

    /// Where the current step's code is: "repo · branch" and its worktree color, file and
    /// lines, agent; `None` for an overview (or a step that can't be shown).
    pub fn location(&self) -> Option<(String, Option<u32>, String, String)> {
        let step = self.walkthrough.steps.get(self.page)?;
        if step.error.is_some() || step.is_overview() {
            return None;
        }
        let agent = (self.agents.iter()).find(|(agent, _, _, _)| *agent == step.agent);
        let place = agent.map_or(String::new(), |(_, _, place, _)| place.clone());
        let at = format!("{}:{}-{}", step.file, step.lines[0], step.lines[1]);
        Some((
            place,
            agent.map(|a| a.3),
            at,
            format!("agent {}", step.agent),
        ))
    }

    /// Shows page `page` (clamped): a step, or after the last one the changes no step shows.
    pub fn set_page(&mut self, page: usize, cx: &mut Context<Self>) {
        let page = page.min(self.walkthrough.steps.len());
        if page != self.page {
            self.page = page;
            self.ask_input
                .update(cx, |input, cx| input.set_text("", cx));
            cx.emit(PageChanged(page));
        }
        self.list_open = false;
        self.show_page(cx);
    }

    fn previous(&mut self, _: &PreviousStep, _: &mut Window, cx: &mut Context<Self>) {
        self.set_page(self.page.saturating_sub(1), cx);
    }

    fn next(&mut self, _: &NextStep, _: &mut Window, cx: &mut Context<Self>) {
        self.set_page(self.page + 1, cx);
    }

    // Rebuilds the page's rows and explanation.
    fn show_page(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.rows = Vec::new();
        self.blocks = Vec::new();
        if let Some(step) = self.walkthrough.steps.get(self.page) {
            self.blocks = markdown::parse(&step.explanation);
            let file = self
                .files
                .get(self.page)
                .and_then(|file| file.as_ref().ok());
            let diff = self
                .worktree(&step.agent)
                .ok()
                .and_then(|wt| self.diffs.get(&wt));
            if let Some(file) = file {
                let diff = diff.and_then(|diff| diff.as_ref().ok());
                let [first, last] = step.lines;
                self.rows = step_rows(
                    diff.map_or(&[], Vec::as_slice),
                    &step.file,
                    file,
                    first..=last,
                );
            }
        }
        cx.notify();
    }

    /// Whether step `ix`'s lines differ from when the walkthrough was written.
    pub fn changed_since(&self, ix: usize) -> bool {
        let (Some(step), Some(Ok(file))) = (self.walkthrough.steps.get(ix), self.files.get(ix))
        else {
            return false;
        };
        let [first, last] = step.lines;
        // An overview has no lines (and no hash).
        if step.hash.is_none() || first == 0 {
            return false;
        }
        let now = file.get(first as usize - 1..last as usize);
        now.map(task_mcp::hash_lines) != step.hash
    }

    /// Per agent (name, worktree): the changes in its worktree no step shows; empty while not
    /// loaded.
    pub fn uncovered(&self) -> Vec<(String, PathBuf, Result<Vec<Uncovered>, String>)> {
        self.agents
            .iter()
            .filter_map(|(name, worktree, _, _)| {
                let diff = self.diffs.get(worktree)?;
                let steps: Vec<(&str, RangeInclusive<u32>)> = self
                    .walkthrough
                    .steps
                    .iter()
                    .filter(|step| step.error.is_none() && step.agent == *name)
                    .map(|step| (step.file.as_str(), step.lines[0]..=step.lines[1]))
                    .collect();
                let uncovered = diff.as_ref().map(|diff| uncovered(diff, &steps));
                Some((
                    name.clone(),
                    worktree.clone(),
                    uncovered.map_err(Clone::clone),
                ))
            })
            .collect()
    }

    fn select_row(&mut self, ix: usize, extend: bool, cx: &mut Context<Self>) {
        self.selection = match self.selection {
            Some((anchor, _)) if extend => Some((anchor, ix)),
            _ => Some((ix, ix)),
        };
        cx.notify();
    }

    fn drag_row(&mut self, ix: usize, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            return;
        }
        if let Some((anchor, head)) = self.selection
            && head != ix
        {
            self.selection = Some((anchor, ix));
            cx.notify();
        }
    }

    /// The selected rows, in order.
    pub fn selected(&self) -> Option<Range<usize>> {
        let (anchor, head) = self.selection?;
        Some(anchor.min(head)..anchor.max(head) + 1)
    }

    /// Selects rows `rows` (for tests and keyboard use alike).
    pub fn select(&mut self, rows: Range<usize>, cx: &mut Context<Self>) {
        self.selection = Some((rows.start, rows.end.saturating_sub(1).max(rows.start)));
        cx.notify();
    }

    // The diff lines the selection is, when they're consecutive lines of the diff: comments go
    // on diff lines only (an unchanged line outside the diff has no place in the Review).
    fn selected_diff_lines(&self) -> Option<Range<usize>> {
        let rows = &self.rows[self.selected()?];
        let first = rows.first()?.diff_ix?;
        let consecutive = rows
            .iter()
            .enumerate()
            .all(|(n, row)| row.diff_ix == Some(first + n));
        consecutive.then(|| first..first + rows.len())
    }

    /// Adds the comment typed in the box on the selected lines to the worktree's review, where
    /// the diff and review panels show it too.
    pub fn comment(&mut self, cx: &mut Context<Self>) {
        let text = self.comment_input.read(cx).text().trim().to_string();
        let Some(step) = self.walkthrough.steps.get(self.page) else {
            return;
        };
        let (Some(selected), Ok(worktree), false) = (
            self.selected_diff_lines(),
            self.worktree(&step.agent),
            text.is_empty(),
        ) else {
            return;
        };
        let (Some(review), Some(Ok(diff))) =
            (self.reviews.get(&worktree), self.diffs.get(&worktree))
        else {
            return;
        };
        let first = selected.start;
        let Some(file) = (0..=first)
            .rev()
            .find(|&ix| diff[ix].kind == LineKind::File)
        else {
            return;
        };
        // As the diff panel anchors its comments, so they're found there again.
        let hunk_ix = (file..=first)
            .rev()
            .find(|&ix| diff[ix].kind == LineKind::Hunk);
        let hunk = hunk_ix.map(|ix| diff[ix].text.clone());
        let offset = first - hunk_ix.unwrap_or(file);
        let lines = diff[selected].to_vec();
        let (header, path) = (diff[file].text.clone(), step.file.clone());
        review.update(cx, |review, cx| {
            let id = review.add(header, path, hunk, offset, lines);
            if let Some(comment) = review.comment_mut(id) {
                comment.text = text;
            }
            cx.notify();
        });
        self.comment_input
            .update(cx, |input, cx| input.set_text("", cx));
        self.selection = None;
        cx.notify();
    }

    /// Sends the lead (a tracked PR's agent) the question typed in the step's Ask box, with the
    /// step's code.
    pub fn ask(&mut self, cx: &mut Context<Self>) {
        let question = self.ask_input.read(cx).text().trim().to_string();
        let Some(step) = self.walkthrough.steps.get(self.page) else {
            return;
        };
        if question.is_empty() {
            return;
        }
        let [first, last] = step.lines;
        let mut text = if step.is_overview() {
            format!(
                "Walkthrough step {} ({}): {question}",
                self.page + 1,
                step.title
            )
        } else {
            format!(
                "Walkthrough step {} ({}, {}:{first}-{last}): {question}",
                self.page + 1,
                step.title,
                step.file
            )
        };
        if !step.is_overview()
            && let Some(Ok(file)) = self.files.get(self.page)
            && let Some(code) = file.get(first as usize - 1..last as usize)
        {
            let place = match self.subject {
                Subject::Task(_) => format!("agent {}'s worktree", step.agent),
                Subject::Tracked(_) => match self.worktree(&step.agent) {
                    Ok(worktree) => format!("worktree {}", worktree.display()),
                    Err(_) => format!("{}'s worktree", step.agent),
                },
            };
            text.push_str(&format!(
                "\n\nIn {place}, {}",
                crate::file_view::lines_message(&step.file, &(first..=last), code)
            ));
        }
        cx.emit(SendText {
            text,
            new_line: false,
        });
    }

    /// The question reached the lead (or agent): the box empties.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.ask_input
            .update(cx, |input, cx| input.set_text("", cx));
    }

    /// No walkthrough yet, one being generated: spinner, elapsed time and Stop, centered.
    fn render_generating(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let secs = self.started.map_or(0, |at| at.elapsed().as_secs());
        div()
            .debug_selector(|| "walkthrough-generating".into())
            .size_full()
            .p_4()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_1()
            .child(generating_walkthrough(
                &self.subject,
                "walkthrough",
                &theme,
                cx,
            ))
            .child(
                div()
                    .debug_selector(|| "walkthrough-generating-elapsed".into())
                    .text_color(rgb(theme.text_muted))
                    .child(elapsed_text(secs)),
            )
            .into_any_element()
    }

    /// No walkthrough, the last run having ended without one: how, and a way to try again.
    fn render_ended(&self, ended: String, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let subject = self.subject.clone();
        div()
            .debug_selector(|| "walkthrough-ended".into())
            .p_4()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(SharedString::from(ended)),
            )
            .child(
                div()
                    .id("walkthrough-retry")
                    .debug_selector(|| "walkthrough-retry".into())
                    .px_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(theme.button))
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .child("Walk me through")
                    .on_click(
                        cx.listener(move |_, _, _, cx| cx.emit(WalkMeThrough(subject.clone()))),
                    ),
            )
            .into_any_element()
    }

    fn render_header(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let steps = &self.walkthrough.steps;
        let position = match steps.get(self.page) {
            Some(step) => format!("Step {} of {} · {}", self.page + 1, steps.len(), step.title),
            None => "Not covered by this walkthrough".to_string(),
        };
        let location = self.location();
        let changed = self.changed_since(self.page);
        let subject = self.subject.clone();
        let regenerate = (!self.generating).then(|| {
            icon_button(
                "walkthrough-regenerate",
                Icon::Generate,
                theme.text_muted,
                &theme,
            )
            .debug_selector(|| "walkthrough-regenerate".into())
            .tooltip(Tooltip::text(
                "Re-generate: Claude Code writes the walkthrough again from the changes now, \
                replacing this one",
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(WalkMeThrough(subject.clone()))))
        });
        let buttons = div()
            .flex()
            .flex_wrap()
            .min_w_0()
            .items_center()
            .gap_1()
            .children(regenerate)
            .child(
                icon_button(
                    "walkthrough-steps-toggle",
                    Icon::List,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(|| "walkthrough-steps-toggle".into())
                .tooltip(Tooltip::text("All steps"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.list_open = !this.list_open;
                    cx.notify();
                })),
            )
            .child(
                icon_button(
                    "walkthrough-reload",
                    Icon::Refresh,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(|| "walkthrough-reload".into())
                .tooltip(Tooltip::text("Read the code again"))
                .on_click(cx.listener(|this, _, _, cx| this.reload(cx))),
            )
            .child(
                icon_button(
                    "walkthrough-prev",
                    Icon::ChevronLeft,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(|| "walkthrough-prev".into())
                .tooltip(Tooltip::text("Previous step (←)"))
                .on_click(
                    cx.listener(|this, _, _, cx| this.set_page(this.page.saturating_sub(1), cx)),
                ),
            )
            .child(
                icon_button(
                    "walkthrough-next",
                    Icon::ChevronRight,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(|| "walkthrough-next".into())
                .tooltip(Tooltip::text("Next step (→)"))
                .on_click(cx.listener(|this, _, _, cx| this.set_page(this.page + 1, cx))),
            );
        let list = self.list_open.then(|| {
            let items = steps.iter().enumerate().map(|(ix, step)| {
                let mark = if step.error.is_some() {
                    Some(icon(Icon::Error).text_color(rgb(theme.error)))
                } else if self.changed_since(ix) {
                    Some(icon(Icon::Warning).text_color(rgb(theme.warning)))
                } else {
                    None
                };
                list_item(
                    ix,
                    format!("{}. {}", ix + 1, step.title),
                    ix == self.page,
                    &theme,
                )
                .children(mark)
                .on_click(cx.listener(move |this, _, _, cx| this.set_page(ix, cx)))
            });
            let last = steps.len();
            let coverage = list_item(
                last,
                "Not covered by this walkthrough".into(),
                self.page == last,
                &theme,
            )
            .on_click(cx.listener(move |this, _, _, cx| this.set_page(last, cx)));
            div()
                .flex()
                .flex_col()
                .pt_1()
                .children(items)
                .child(coverage)
        });
        div()
            .flex_none()
            .flex()
            .flex_col()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .child(
                div()
                    .flex()
                    // In a narrow panel the buttons go under the title (and wrap), not past the
                    // edge.
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(icon(Icon::Route).text_color(rgb(theme.text_muted)))
                    .child(
                        div()
                            .debug_selector(|| "walkthrough-title".into())
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text_bright))
                            .child(self.walkthrough.title.clone()),
                    )
                    .child(buttons),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "walkthrough-position".into())
                            .min_w_0()
                            .truncate()
                            .child(position),
                    )
                    .when(changed, |row| {
                        row.child(
                            div()
                                .id("walkthrough-changed")
                                .debug_selector(|| "walkthrough-changed".into())
                                .flex_none()
                                .text_color(rgb(theme.warning))
                                .child("code changed since")
                                .tooltip(Tooltip::text(
                                    "These lines changed after the walkthrough was written",
                                )),
                        )
                    }),
            )
            .when_some(location, |this, (place, color, at, agent)| {
                let full = format!("{place} · {at} · {agent}");
                // The repo first, in its worktree's color: steps go across repos.
                this.child(
                    div()
                        .id("walkthrough-at")
                        .debug_selector(|| "walkthrough-at".into())
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .min_w_0()
                        .child(icon(Icon::GitRepo).text_color(rgb(theme.text_muted)))
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(color.unwrap_or(theme.text_bright)))
                                .child(place),
                        )
                        .child(div().min_w_0().truncate().child(at))
                        .child(
                            div()
                                .flex_none()
                                .text_color(rgb(theme.text_muted))
                                .child(agent),
                        )
                        .tooltip(Tooltip::text(full)),
                )
            })
            // With no steps the body says it, centered.
            .when(self.generating && !steps.is_empty(), |this| {
                this.child(div().py_0p5().child(generating_walkthrough(
                    &self.subject,
                    "walkthrough",
                    &theme,
                    cx,
                )))
            })
            // A re-generate that ended without one: the one shown stays.
            .when_some(
                self.ended.clone().filter(|_| !steps.is_empty()),
                |this, ended| {
                    this.child(
                        div()
                            .debug_selector(|| "walkthrough-ended".into())
                            .py_0p5()
                            .text_color(rgb(theme.text_muted))
                            .child(ended),
                    )
                },
            )
            .children(list)
            .into_any_element()
    }

    fn render_step(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let step = &self.walkthrough.steps[self.page];
        if let Some(err) = &step.error {
            return vec![message(
                format!("This step can't be shown: {err}"),
                theme.error,
            )];
        }
        let worktree = self.worktree(&step.agent).unwrap_or_default();
        let dir = worktree.join(&step.file);
        let dir = dir.parent().unwrap_or(&worktree).to_path_buf();
        let view = cx.entity().downgrade();
        let open_file: markdown_view::OpenFile = Rc::new(move |path, lines, _, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(OpenFile { path, lines }));
        });
        let explanation = div()
            .debug_selector(|| "walkthrough-explanation".into())
            .py_2()
            .children(self.blocks.iter().enumerate().map(|(ix, block)| {
                markdown_view::render_block(ix, block, &dir, &open_file, None, &theme)
            }));
        if step.is_overview() {
            return vec![explanation.into_any_element(), self.render_ask_box(cx)];
        }
        let code = match self.files.get(self.page) {
            _ if !self.loaded => message("Loading…", theme.text_muted),
            Some(Err(err)) => message(err.clone(), theme.error),
            _ => {
                let number_width = self
                    .rows
                    .iter()
                    .filter_map(|row| row.number)
                    .max()
                    .unwrap_or(0)
                    .to_string()
                    .len();
                let selected = self.selected();
                div()
                    .id("walkthrough-code")
                    .mx_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .overflow_x_scroll()
                    .children(self.rows.iter().enumerate().map(|(ix, row)| {
                        let selected = selected.as_ref().is_some_and(|rows| rows.contains(&ix));
                        self.render_row(ix, row, number_width, selected, cx)
                    }))
                    .into_any_element()
            }
        };
        let mut children = vec![explanation.into_any_element(), code];
        if self.selection.is_some() {
            children.push(self.render_comment_box(window, cx));
        }
        children.push(self.render_ask_box(cx));
        children
    }

    fn render_row(
        &self,
        ix: usize,
        row: &Row,
        number_width: usize,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (text, bg) = line_colors(row.line.kind, &theme);
        let text = if row.in_range { text } else { theme.text_muted };
        let number = row.number.map_or(String::new(), |n| n.to_string());
        div()
            .id(("walkthrough-row", ix))
            .debug_selector(move || format!("walkthrough-row-{ix}"))
            .flex()
            .h(LINE_HEIGHT)
            .pr_2()
            .whitespace_nowrap()
            .text_color(rgb(text))
            .when_some(bg, |row, bg| row.bg(rgb(bg)))
            .when(selected, |row| row.bg(rgb(theme.selection)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus_handle);
                    this.select_row(ix, event.modifiers.shift, cx)
                }),
            )
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                    this.drag_row(ix, event, cx)
                }),
            )
            // Marks the step's own lines, as the file preview highlights a linked range.
            .child(
                div()
                    .flex_none()
                    .w(px(3.))
                    .mr_1()
                    .when(row.in_range, |bar| bar.bg(rgb(theme.accent))),
            )
            .child(
                div()
                    .flex_none()
                    .mr_2()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{number:>number_width$}")),
            )
            // Tabs have no fixed width in gpui text; expand them so indentation lines up.
            .child(row.line.text.replace('\t', "    "))
            .into_any_element()
    }

    fn render_comment_box(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let body = if self.selected_diff_lines().is_none() {
            div().text_color(rgb(theme.text_muted)).child(
                "Comments go on lines of the diff (changed lines and the context around them).",
            )
        } else {
            let input = text_input::bind(div(), &self.comment_input, window, cx)
                .debug_selector(|| "walkthrough-comment-input".into())
                .flex_1()
                .min_w_0()
                .px_1()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.background))
                .on_action(cx.listener(|this, _: &text_input::Newline, _, cx| this.comment(cx)))
                .child(text_input::element(&self.comment_input));
            div().flex().items_center().gap_1().child(input).child(
                icon_button(
                    "walkthrough-comment",
                    Icon::Comment,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(|| "walkthrough-comment".into())
                .tooltip(Tooltip::text("Add the comment to the review (enter)"))
                .on_click(cx.listener(|this, _, _, cx| this.comment(cx))),
            )
        };
        div().px_2().pt_2().child(body).into_any_element()
    }

    fn render_ask_box(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let tooltip = match self.subject {
            Subject::Task(_) => "Ask the lead, with this step's code (enter)",
            Subject::Tracked(_) => {
                "Ask its agent, with this step's code (enter); one starts in its worktree if none \
                is open"
            }
        };
        div()
            .flex()
            .items_center()
            .gap_1()
            .px_2()
            .py_2()
            .child(
                div()
                    .debug_selector(|| "walkthrough-ask-input".into())
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .on_action(cx.listener(|this, _: &text_input::Newline, _, cx| this.ask(cx)))
                    .child(self.ask_input.clone()),
            )
            .child(
                icon_button("walkthrough-ask", Icon::Send, theme.text_muted, &theme)
                    .debug_selector(|| "walkthrough-ask".into())
                    .tooltip(Tooltip::text(tooltip))
                    .on_click(cx.listener(|this, _, _, cx| this.ask(cx))),
            )
            .into_any_element()
    }

    fn render_coverage(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        if !self.loaded {
            return vec![message("Loading…", theme.text_muted)];
        }
        let mut children = Vec::new();
        let mut n = 0usize;
        for (name, worktree, uncovered) in self.uncovered() {
            children.push(
                div()
                    .px_2()
                    .pt_2()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("Agent {name}"))
                    .into_any_element(),
            );
            match uncovered {
                Err(err) => children.push(message(err, theme.error)),
                Ok(list) if list.is_empty() => {
                    children.push(message("Every change is in a step.", theme.text_muted))
                }
                Ok(list) => {
                    for item in list {
                        let path = worktree.join(&item.path);
                        let lines = item.line.map(|line| line..=line);
                        let at = match item.line {
                            Some(line) => format!("{}:{line}", item.path),
                            None => item.path.clone(),
                        };
                        let ix = n;
                        n += 1;
                        children.push(
                            div()
                                .id(("walkthrough-uncovered", ix))
                                .debug_selector(move || format!("walkthrough-uncovered-{ix}"))
                                .flex()
                                .gap_2()
                                .px_2()
                                .cursor_pointer()
                                .hover(|row| row.bg(rgb(theme.hover)))
                                .tooltip(Tooltip::text(format!("Open {}", path.display())))
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(OpenFile {
                                        path: path.clone(),
                                        lines: lines.clone(),
                                    })
                                }))
                                .child(div().flex_none().child(at))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(theme.diff_hunk))
                                        .child(item.text),
                                )
                                .into_any_element(),
                        );
                    }
                }
            }
        }
        if children.is_empty() {
            let text = match self.subject {
                Subject::Task(_) => "No agents started for this task.",
                Subject::Tracked(_) => "None of its branches is checked out here.",
            };
            children.push(message(text, theme.text_muted));
        }
        children
    }
}

// Seconds as "42s", "3m 05s".
fn elapsed_text(secs: u64) -> String {
    match secs {
        0..60 => format!("{secs}s"),
        _ => format!("{}m {:02}s", secs / 60, secs % 60),
    }
}

fn list_item(ix: usize, text: String, current: bool, theme: &Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(("walkthrough-step-item", ix))
        .debug_selector(move || format!("walkthrough-step-item-{ix}"))
        .flex()
        .items_center()
        .gap_1()
        .px_1()
        .rounded_sm()
        .cursor_pointer()
        .when(current, |item| item.bg(rgb(theme.selection)))
        .hover(|item| item.bg(rgb(theme.hover)))
        .child(div().flex_1().min_w_0().truncate().child(text))
}

fn message(text: impl Into<gpui::SharedString>, color: u32) -> AnyElement {
    div()
        .p_2()
        .text_color(rgb(color))
        .child(text.into())
        .into_any_element()
}

impl Focusable for WalkthroughView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for WalkthroughView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let body = if self.walkthrough.steps.is_empty() && self.generating {
            vec![self.render_generating(cx)]
        } else if self.walkthrough.steps.is_empty()
            && let Some(ended) = &self.ended
        {
            vec![self.render_ended(ended.clone(), cx)]
        } else if self.walkthrough.steps.is_empty() {
            let text = match self.subject {
                Subject::Task(_) => {
                    "No walkthrough yet: \"Walk me through\" on the task generates one."
                }
                Subject::Tracked(_) => {
                    "No walkthrough yet: \"Walk me through\" on its PR panel generates one."
                }
            };
            vec![message(text, theme.text_muted)]
        } else if self.page < self.walkthrough.steps.len() {
            self.render_step(window, cx)
        } else {
            self.render_coverage(cx)
        };
        div()
            .debug_selector(|| "walkthrough".into())
            .key_context("Walkthrough")
            .track_focus(&self.focus_handle)
            .on_action(cx.listener(Self::previous))
            .on_action(cx.listener(Self::next))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(self.render_header(cx))
            .child(
                div()
                    .id("walkthrough-body")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(body),
            )
    }
}

// Lines `range` of file `path` in `diff`, from its `diff --git` line to the next one's.
fn file_section(diff: &[DiffLine], path: &str) -> Option<Range<usize>> {
    let starts: Vec<usize> = (0..diff.len())
        .filter(|&ix| diff[ix].kind == LineKind::File)
        .collect();
    starts.iter().enumerate().find_map(|(n, &start)| {
        let end = starts.get(n + 1).copied().unwrap_or(diff.len());
        (git::file_path(&diff[start..end]).as_deref() == Some(path)).then_some(start..end)
    })
}

/// A step's rows: lines `lines` of `file` (its current lines, by path `path` in the worktree)
/// with a few around them, taken from `diff` (the worktree's) where it changed them, removed
/// lines where they were.
pub fn step_rows(
    diff: &[DiffLine],
    path: &str,
    file: &[String],
    lines: RangeInclusive<u32>,
) -> Vec<Row> {
    let len = file.len() as u32;
    let (first, last) = (*lines.start(), (*lines.end()).min(len));
    if first == 0 || first > last {
        return Vec::new();
    }
    // Added and context lines by new line number; removed ones by the new line they're before.
    let mut new_at: HashMap<u32, usize> = HashMap::new();
    let mut removed_at: HashMap<u32, Vec<usize>> = HashMap::new();
    if let Some(section) = file_section(diff, path) {
        let numbers = git::line_numbers(diff);
        let mut next = 0;
        for ix in section {
            match diff[ix].kind {
                LineKind::Hunk => {
                    next = git::hunk_ranges(&diff[ix].text).map_or(0, |(_, new)| new.start)
                }
                LineKind::Removed => removed_at.entry(next).or_default().push(ix),
                LineKind::Added | LineKind::Context => {
                    if let Some(n) = numbers[ix].1 {
                        new_at.insert(n, ix);
                        next = n + 1;
                    }
                }
                LineKind::File | LineKind::Meta => {}
            }
        }
    }
    let (lo, hi) = (
        first.saturating_sub(CONTEXT_LINES).max(1),
        (last + CONTEXT_LINES).min(len),
    );
    let in_range = |n: u32| first <= n && n <= last;
    let mut rows = Vec::new();
    let push_removed = |n: u32, rows: &mut Vec<Row>| {
        for &ix in removed_at.get(&n).into_iter().flatten() {
            rows.push(Row {
                line: diff[ix].clone(),
                number: None,
                diff_ix: Some(ix),
                in_range: in_range(n),
            });
        }
    };
    for n in lo..=hi {
        push_removed(n, &mut rows);
        let row = match new_at.get(&n) {
            Some(&ix) => Row {
                line: diff[ix].clone(),
                number: Some(n),
                diff_ix: Some(ix),
                in_range: in_range(n),
            },
            None => Row {
                line: DiffLine {
                    kind: LineKind::Context,
                    text: format!(" {}", file[n as usize - 1]),
                },
                number: Some(n),
                diff_ix: None,
                in_range: in_range(n),
            },
        };
        rows.push(row);
    }
    // Lines removed at the end of the file.
    if hi == len {
        push_removed(len + 1, &mut rows);
    }
    rows
}

/// The changes in `diff` (a worktree's) that no step shows: hunks whose new lines no step
/// (file path, lines) overlaps (a deletion counts as shown by a step next to it), and files
/// changed without hunks that no step is in.
pub fn uncovered(diff: &[DiffLine], steps: &[(&str, RangeInclusive<u32>)]) -> Vec<Uncovered> {
    let starts: Vec<usize> = (0..diff.len())
        .filter(|&ix| diff[ix].kind == LineKind::File)
        .collect();
    let mut out = Vec::new();
    for (n, &start) in starts.iter().enumerate() {
        let end = starts.get(n + 1).copied().unwrap_or(diff.len());
        let lines = &diff[start..end];
        let Some(path) = git::file_path(lines) else {
            continue;
        };
        let on_file = || steps.iter().filter(|(file, _)| *file == path);
        let hunks: Vec<&DiffLine> = lines.iter().filter(|l| l.kind == LineKind::Hunk).collect();
        if hunks.is_empty() {
            if on_file().next().is_none() {
                let what = lines.iter().skip(1).map(|l| l.text.as_str()).next();
                out.push(Uncovered {
                    path: path.clone(),
                    line: None,
                    text: what.unwrap_or("changed").to_string(),
                });
            }
            continue;
        }
        for hunk in hunks {
            let Some((_, new)) = git::hunk_ranges(&hunk.text) else {
                continue;
            };
            let shown = on_file().any(|(_, lines)| {
                if new.is_empty() {
                    *lines.start() <= new.start && new.start - 1 <= *lines.end()
                } else {
                    *lines.start() < new.end && new.start <= *lines.end()
                }
            });
            if !shown {
                out.push(Uncovered {
                    path: path.clone(),
                    line: Some(new.start.max(1)),
                    text: hunk.text.clone(),
                });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff() -> Vec<DiffLine> {
        git::parse(
            "diff --git a/api.rs b/api.rs\n--- a/api.rs\n+++ b/api.rs\n\
             @@ -1,3 +1,3 @@\n a\n-b\n+B\n c\n\
             @@ -10,2 +10,3 @@\n j\n+k2\n k\n\
             @@ -20,2 +21,0 @@\n-t\n-u\n\
             diff --git a/logo.png b/logo.png\nBinary files a/logo.png and b/logo.png differ\n",
        )
    }

    #[test]
    fn changes_no_step_shows_are_uncovered() {
        let diff = diff();
        let all = uncovered(&diff, &[]);
        let at: Vec<(&str, Option<u32>)> = all.iter().map(|u| (u.path.as_str(), u.line)).collect();
        assert_eq!(
            at,
            [
                ("api.rs", Some(1)),
                ("api.rs", Some(10)),
                ("api.rs", Some(22)),
                ("logo.png", None)
            ]
        );
        assert_eq!(all[1].text, "@@ -10,2 +10,3 @@");
        // A step overlapping a hunk shows it; one next to a deletion shows that.
        let steps = [("api.rs", 2..=2), ("api.rs", 21..=21), ("logo.png", 1..=1)];
        let left = uncovered(&diff, &steps);
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].line, Some(10));
        // Another file's step doesn't count.
        assert_eq!(uncovered(&diff, &[("other.rs", 1..=30)]).len(), 4);
    }

    #[test]
    fn step_rows_take_changed_lines_from_the_diff_and_the_rest_from_the_file() {
        let diff = diff();
        let file: Vec<String> = ["a", "B", "c", "d", "e", "f", "g"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let rows = step_rows(&diff, "api.rs", &file, 2..=2);
        let shown: Vec<(&str, Option<u32>, Option<usize>, bool)> = rows
            .iter()
            .map(|r| (r.line.text.as_str(), r.number, r.diff_ix, r.in_range))
            .collect();
        assert_eq!(
            shown,
            [
                (" a", Some(1), Some(4), false),
                ("-b", None, Some(5), true),
                ("+B", Some(2), Some(6), true),
                (" c", Some(3), Some(7), false),
                // Past the hunk: the file's own lines.
                (" d", Some(4), None, false),
                (" e", Some(5), None, false),
            ]
        );
        // Not in the diff: all the file's lines.
        let plain = step_rows(&diff, "other.rs", &file, 6..=7);
        assert!(plain.iter().all(|row| row.diff_ix.is_none()));
        assert_eq!(plain.len(), 5);
        // A range past the file's end is cut to it; one wholly past it is empty.
        assert!(step_rows(&diff, "api.rs", &file, 9..=12).is_empty());
    }
}
