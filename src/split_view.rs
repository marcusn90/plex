//! Split panel (docs/GITHUB.md, "Stacked PRs"): a worktree branch's hunks sorted by Claude Code
//! into logic and docs/comments, each hunk and file movable to the other side, then Split (or
//! Re-split) builds the stack's branches.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, EventEmitter, FocusHandle, Focusable, ListHorizontalSizingBehavior, Rems,
    SharedString, UniformListScrollHandle, Window, div, prelude::*, rgb, uniform_list,
};

use crate::FONT_FAMILY;
use crate::diff_view::line_colors;
use crate::git::DiffLine;
use crate::github;
use crate::icon::{Icon, icon};
use crate::paths::folder_name;
use crate::stack::{self, Side, Source, Stack};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.25);

/// Emitted once Split built the stack's branches: the workspace saves `stack` with the agent
/// whose worktree is `dir` and opens its PR panel.
pub struct Split {
    pub dir: PathBuf,
    pub stack: Stack,
}

/// Emitted when loading, sorting or building failed, for the status bar; also shown in the
/// panel.
pub struct SplitFailed(pub String);

/// One row of the hunk list: all rows are one line high, so it's a `uniform_list`.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    // A side's heading, with how many hunks it has.
    Side(Side, usize),
    // A file's first hunk on a side (its index in the source's hunks).
    File(Side, usize),
    // A hunk's `@@` line (or a hunkless file's note), then its lines.
    Hunk(usize),
    Line(usize, usize),
}

pub struct SplitView {
    // The worktree whose branch is split.
    dir: PathBuf,
    // Claude Code to run to sort the hunks; a stand-in in tests.
    claude: PathBuf,
    // The agent's stack from an earlier split: its base, branches, PRs and sides are kept.
    stack: Option<Stack>,
    source: Option<Source>,
    // Each hunk's lines, as the list draws them.
    lines: Vec<Vec<DiffLine>>,
    // Each hunk's side.
    sides: Vec<Side>,
    rows: Vec<Row>,
    loading: bool,
    // Claude Code is sorting the hunks; moving them waits.
    classifying: bool,
    building: bool,
    // The last Split built the branches.
    done: bool,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    focus_handle: FocusHandle,
}

impl EventEmitter<Split> for SplitView {}
impl EventEmitter<SplitFailed> for SplitView {}

impl SplitView {
    /// The split of `dir`'s branch; `stack` is the agent's from an earlier split (a re-split).
    /// Loads the hunks right away, then has Claude Code sort the ones not sorted before.
    pub fn new(
        dir: PathBuf,
        stack: Option<Stack>,
        claude: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut view = Self {
            dir,
            claude,
            stack,
            source: None,
            lines: Vec::new(),
            sides: Vec::new(),
            rows: Vec::new(),
            loading: false,
            classifying: false,
            building: false,
            done: false,
            error: None,
            scroll: UniformListScrollHandle::new(),
            focus_handle: cx.focus_handle(),
        };
        view.load(cx);
        view
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    pub fn sides(&self) -> &[Side] {
        &self.sides
    }

    pub fn is_loading(&self) -> bool {
        self.loading
    }

    pub fn is_classifying(&self) -> bool {
        self.classifying
    }

    pub fn is_building(&self) -> bool {
        self.building
    }

    /// Whether the last Split built the branches.
    pub fn is_done(&self) -> bool {
        self.done
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The agent's stack changed elsewhere (e.g. a PR made for a part): kept for the next split.
    pub fn set_stack(&mut self, stack: Option<Stack>) {
        self.stack = stack;
    }

    /// Loads the branch's hunks again in the background, keeping the sides already chosen
    /// (saved ones, else the ones shown) and sorting new ones with Claude Code.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.classifying || self.building {
            return;
        }
        self.loading = true;
        self.done = false;
        self.error = None;
        cx.notify();
        let dir = self.dir.clone();
        let base = self.stack.as_ref().map(|stack| stack.base.clone());
        let job = cx.background_spawn(async move { stack::load(&dir, base.as_deref()) });
        cx.spawn(async move |this, cx| {
            let loaded = job.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match loaded {
                    Ok(source) => this.loaded(source, cx),
                    Err(err) => this.fail(err, cx),
                }
            });
        })
        .detach();
    }

    fn loaded(&mut self, source: Source, cx: &mut Context<Self>) {
        // What's on screen wins over what was saved: the user may have moved hunks since.
        let mut known: BTreeMap<String, Side> = self
            .stack
            .as_ref()
            .map(|s| s.sides.clone())
            .unwrap_or_default();
        if let Some(shown) = &self.source {
            for (hunk, side) in shown.hunks.iter().zip(&self.sides) {
                known.insert(hunk.key.clone(), *side);
            }
        }
        self.sides = (source.hunks.iter())
            .map(|hunk| known.get(&hunk.key).copied().unwrap_or_default())
            .collect();
        self.lines = source.hunks.iter().map(|hunk| hunk.lines()).collect();
        let unsorted = stack::unsorted(&source.hunks, &known);
        self.source = Some(source);
        self.update_rows();
        cx.notify();
        if !unsorted.is_empty() {
            self.classify(unsorted, cx);
        }
    }

    /// Has Claude Code sort the hunks at `unsorted` (indices in the source's hunks).
    fn classify(&mut self, unsorted: Vec<usize>, cx: &mut Context<Self>) {
        let Some(source) = &self.source else {
            return;
        };
        let hunks: Vec<&stack::Hunk> = unsorted.iter().map(|&ix| &source.hunks[ix]).collect();
        let prompt = stack::classify_prompt(&hunks);
        let count = hunks.len();
        self.classifying = true;
        cx.notify();
        let (claude, dir) = (self.claude.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            let answer = github::ask_claude(&claude, &dir, &prompt)?;
            Ok::<_, String>(stack::parse_sides(&answer, count))
        });
        cx.spawn(async move |this, cx| {
            let sorted = job.await;
            let _ = this.update(cx, |this, cx| {
                this.classifying = false;
                match sorted {
                    Ok(sides) => {
                        for (ix, side) in unsorted.into_iter().zip(sides) {
                            if let Some(slot) = this.sides.get_mut(ix) {
                                *slot = side;
                            }
                        }
                        this.update_rows();
                        cx.notify();
                    }
                    Err(err) => this.fail(
                        format!(
                            "Claude Code couldn't sort the hunks ({err}); they're on the logic \
                            side: move them by hand."
                        ),
                        cx,
                    ),
                }
            });
        })
        .detach();
    }

    fn fail(&mut self, err: String, cx: &mut Context<Self>) {
        self.error = Some(err.clone());
        cx.emit(SplitFailed(err));
        cx.notify();
    }

    /// Moves hunk `ix` to the other side.
    pub fn toggle_hunk(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(side) = self.sides.get_mut(ix) {
            *side = side.other();
            self.done = false;
            self.update_rows();
            cx.notify();
        }
    }

    /// Moves all hunks of `path` on `side` to the other side.
    pub fn toggle_file(&mut self, path: &str, side: Side, cx: &mut Context<Self>) {
        let Some(source) = &self.source else {
            return;
        };
        for (hunk, slot) in source.hunks.iter().zip(&mut self.sides) {
            if hunk.path == path && *slot == side {
                *slot = side.other();
            }
        }
        self.done = false;
        self.update_rows();
        cx.notify();
    }

    /// The stack this split makes: the saved one (its branches and PRs) with the sides shown.
    fn stack_to_build(&self, source: &Source) -> Stack {
        let mut stack =
            (self.stack.clone()).unwrap_or_else(|| Stack::new(&source.base, &source.branch));
        stack.sides = (source.hunks.iter().zip(&self.sides))
            .map(|(hunk, side)| (hunk.key.clone(), *side))
            .collect();
        stack
    }

    /// Builds the stack's branches from the sides shown; on a re-split, parts with a PR are
    /// force-pushed too. Then emits `Split`.
    pub fn split(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if self.loading || self.classifying || self.building {
            return;
        }
        let stack = self.stack_to_build(&source);
        self.building = true;
        self.error = None;
        cx.notify();
        let (dir, sides, built) = (self.dir.clone(), self.sides.clone(), stack.clone());
        // Built, then whether pushing failed.
        let job = cx.background_spawn(async move {
            stack::build(&dir, &source, &sides, &built)?;
            let pushed: Vec<&str> = (built.parts.iter())
                .filter(|part| part.pr.is_some())
                .map(|part| part.branch.as_str())
                .collect();
            if pushed.is_empty() {
                return Ok(None);
            }
            // Their PRs show the new commits only once pushed; new parts are pushed by Create.
            let pushing = match stack::push_remote(&dir) {
                Some(remote) => stack::push(&dir, &remote, &pushed),
                None => Err("there's no GitHub remote to push to".to_string()),
            };
            Ok::<_, String>(pushing.err())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.building = false;
                match result {
                    Ok(push_error) => {
                        this.done = true;
                        this.stack = Some(stack.clone());
                        cx.emit(Split {
                            dir: this.dir.clone(),
                            stack,
                        });
                        match push_error {
                            Some(err) => this.fail(format!("Built the branches, but: {err}"), cx),
                            None => cx.notify(),
                        }
                    }
                    Err(err) => this.fail(err, cx),
                }
            });
        })
        .detach();
    }

    /// The rows: each side's heading, then per file its hunks on that side with their lines.
    fn update_rows(&mut self) {
        self.rows.clear();
        let Some(source) = &self.source else {
            return;
        };
        for side in [Side::Logic, Side::Docs] {
            let on_side: Vec<usize> = (0..source.hunks.len())
                .filter(|&ix| self.sides[ix] == side)
                .collect();
            self.rows.push(Row::Side(side, on_side.len()));
            let mut last_path = None;
            for ix in on_side {
                let path = &source.hunks[ix].path;
                if last_path != Some(path) {
                    self.rows.push(Row::File(side, ix));
                    last_path = Some(path);
                }
                self.rows.push(Row::Hunk(ix));
                // The `@@` line is the hunk's own row.
                let skip = usize::from(!source.hunks[ix].body.is_empty());
                for line in skip..self.lines[ix].len() {
                    self.rows.push(Row::Line(ix, line));
                }
            }
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let busy = self.classifying || self.building;
        let Some(source) = &self.source else {
            return Vec::new();
        };
        range
            .filter_map(|n| self.rows.get(n).map(|row| (n, row)))
            .map(|(n, row)| {
                let base = div()
                    .id(("split-row", n))
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2();
                match *row {
                    Row::Side(side, count) => base
                        .debug_selector(move || format!("split-side-{}", side_id(side)))
                        .bg(rgb(theme.header))
                        .text_color(rgb(theme.text_bright))
                        .child(format!(
                            "{} · {count} hunk{}",
                            side.label(),
                            if count == 1 { "" } else { "s" }
                        ))
                        .children(self.part_of(side).map(|branch| {
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(theme.text_muted))
                                .child(format!("→ {branch}"))
                        }))
                        .into_any_element(),
                    Row::File(side, ix) => {
                        let path = source.hunks[ix].path.clone();
                        let selector = format!("split-file-{}-{path}", side_id(side));
                        base.debug_selector(move || selector.clone())
                            .mt_1()
                            .bg(rgb(theme.diff_file_header))
                            .child(icon(Icon::File).text_color(rgb(theme.text_muted)))
                            .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                            .child(move_button(
                                format!("split-file-toggle-{}-{path}", side_id(side)),
                                side,
                                "Move all of this file's hunks here",
                                busy,
                                &theme,
                                cx.listener(move |this, _, _, cx| {
                                    this.toggle_file(&path, side, cx)
                                }),
                            ))
                            .into_any_element()
                    }
                    Row::Hunk(ix) => {
                        let hunk = &source.hunks[ix];
                        let text = match self.lines[ix].first() {
                            Some(line) if !hunk.body.is_empty() => line.text.clone(),
                            _ => "(no text changes: binary, mode or empty file)".to_string(),
                        };
                        base.debug_selector(move || format!("split-hunk-{ix}"))
                            .text_color(rgb(theme.diff_hunk))
                            .child(div().flex_1().min_w_0().truncate().child(text))
                            .child(move_button(
                                format!("split-hunk-toggle-{ix}"),
                                self.sides[ix],
                                "Move this hunk here",
                                busy,
                                &theme,
                                cx.listener(move |this, _, _, cx| this.toggle_hunk(ix, cx)),
                            ))
                            .into_any_element()
                    }
                    Row::Line(ix, line) => {
                        let line = &self.lines[ix][line];
                        let (color, bg) = line_colors(line.kind, &theme);
                        base.text_color(rgb(color))
                            .when_some(bg, |this, bg| this.bg(rgb(bg)))
                            .whitespace_nowrap()
                            .child(line.text.clone())
                            .into_any_element()
                    }
                }
            })
            .collect()
    }

    /// The branch the hunks on `side` go to.
    fn part_of(&self, side: Side) -> Option<String> {
        let source = self.source.as_ref()?;
        let stack =
            (self.stack.clone()).unwrap_or_else(|| Stack::new(&source.base, &source.branch));
        let part = stack.parts.into_iter().find(|part| part.side == side)?;
        Some(part.branch)
    }
}

fn side_id(side: Side) -> &'static str {
    match side {
        Side::Logic => "logic",
        Side::Docs => "docs",
    }
}

/// "→ Docs" / "→ Logic" moving a hunk or file on `side` to the other one; muted while `busy`.
fn move_button(
    id: String,
    side: Side,
    tooltip: &'static str,
    busy: bool,
    theme: &Theme,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> AnyElement {
    let to = side.other();
    let tooltip = tooltip.replace(
        "here",
        match to {
            Side::Logic => "to the logic PR",
            Side::Docs => "to the docs & comments PR",
        },
    );
    let button = div()
        .id(SharedString::from(id.clone()))
        .debug_selector(move || id.clone())
        .flex_none()
        .px_1()
        .rounded_sm()
        .text_color(rgb(theme.text_muted))
        .child(match to {
            Side::Logic => "→ Logic",
            Side::Docs => "→ Docs",
        })
        .tooltip(Tooltip::text(tooltip));
    if busy {
        return button.into_any_element();
    }
    button
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.border)).text_color(rgb(theme.text)))
        .on_click(on_click)
        .into_any_element()
}

impl Focusable for SplitView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SplitView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let where_ = match &self.source {
            Some(source) => format!(
                "{} · {} → {}",
                folder_name(&self.dir),
                source.branch,
                source.base
            ),
            None => folder_name(&self.dir),
        };
        let resplit = self.stack.is_some();
        let status = if self.loading {
            Some("Reading the branch's changes…".to_string())
        } else if self.classifying {
            Some("Claude Code is sorting the hunks into logic and docs/comments…".to_string())
        } else if self.building {
            Some("Building the branches…".to_string())
        } else if self.done {
            Some(match self.stack.as_ref().map(|stack| &stack.parts[..]) {
                Some([bottom, top]) => format!(
                    "Built {} and {}: make or update their PRs in the pull request panel.",
                    bottom.branch, top.branch
                ),
                _ => "Built the branches.".to_string(),
            })
        } else {
            None
        };
        let ready = self.source.is_some() && !self.loading && !self.classifying && !self.building;
        let (label, tooltip) = if resplit {
            (
                "Re-split",
                "Rebuild both branches from the branch as it is now, with these sides; parts \
                with a PR are force-pushed",
            )
        } else {
            (
                "Split",
                "Build the two branches: logic on the base branch, docs & comments on top. The \
                agent's branch and worktree stay as they are",
            )
        };
        let mut split = div()
            .id("split-build")
            .debug_selector(|| "split-build".into())
            .flex()
            .flex_none()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.button))
            .child(icon(Icon::Layers).text_color(rgb(theme.text)))
            .child(label)
            .tooltip(Tooltip::text(tooltip));
        if ready {
            split = split
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.button_hover)))
                .on_click(cx.listener(|this, _, _, cx| this.split(cx)));
        } else {
            split = split.text_color(rgb(theme.text_muted));
        }
        let reload =
            crate::icon::icon_button("split-reload", Icon::Refresh, theme.text_muted, &theme)
                .debug_selector(|| "split-reload".into())
                .tooltip(Tooltip::text("Read the branch's changes again"))
                .on_click(cx.listener(|this, _, _, cx| this.load(cx)));
        let header = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_2()
            .p_3()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .id("split-heading")
                    .flex()
                    .items_center()
                    .gap_2()
                    .tooltip(Tooltip::text(self.dir.display().to_string()))
                    .child(icon(Icon::Layers).text_color(rgb(theme.text_muted)))
                    .child(
                        div()
                            .text_color(rgb(theme.text_bright))
                            .child("Stacked PRs"),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text_muted))
                            .child(SharedString::from(where_)),
                    )
                    .child(reload),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_color(rgb(theme.text_muted))
                    .child(
                        "Logic changes go to a PR on the base branch, docs and comments to a PR \
                        stacked on it. Move what Claude sorted wrong, then build the branches.",
                    ),
            )
            .children(status.map(|status| {
                div()
                    .debug_selector(|| "split-status".into())
                    .whitespace_normal()
                    .child(status)
            }))
            .children(self.error.clone().map(|error| {
                div()
                    .debug_selector(|| "split-error".into())
                    .whitespace_normal()
                    .text_color(rgb(theme.error))
                    .child(error)
            }))
            .child(div().flex().child(split));
        div()
            .debug_selector(|| "split".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(header)
            .child(
                // Rows are built on demand, so only visible lines are rendered.
                uniform_list(
                    "split-rows",
                    self.rows.len(),
                    cx.processor(|this, range: Range<usize>, _window, cx| {
                        this.render_rows(range, cx)
                    }),
                )
                .flex_1()
                .track_scroll(self.scroll.clone())
                .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained),
            )
    }
}
