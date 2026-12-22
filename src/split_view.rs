//! Split panel (docs/GITHUB.md, "Stacked PRs"): a worktree branch's hunks sorted by Claude Code
//! into the stack's layers (a tab each), each hunk and file movable to any layer; the stack it
//! makes drawn above them, where layers are added, edited, moved, split, merged and removed;
//! then Split (or Re-split) builds the stack's branches.

use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, Context, CursorStyle, DragMoveEvent, Entity, EventEmitter, FocusHandle, Focusable,
    ListHorizontalSizingBehavior, Pixels, Rems, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, anchored, deferred, div, prelude::*, px, relative, rgb,
    uniform_list,
};

use crate::FONT_FAMILY;
use crate::diff_counts;
use crate::diff_view::line_colors;
use crate::git::{ChangeCounts, DiffLine, LineKind};
use crate::github;
use crate::icon::{Icon, icon, icon_button};
use crate::paths::folder_name;
use crate::stack::{self, Source, Stack, StackPart};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::{click_menu_backdrop, menu_item, menu_panel};

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.25);
const FILES_WIDTH: Pixels = px(200.);
const MIN_FILES_WIDTH: Pixels = px(120.);
const MAX_FILES_WIDTH: Pixels = px(480.);

/// Dragged to resize the file list.
struct FilesResize;

/// Emitted once Split built the stack's branches: the workspace saves `stack` with the agent
/// whose worktree is `dir` and opens its PR panel.
pub struct Split {
    pub dir: PathBuf,
    pub stack: Stack,
}

/// Emitted when loading, sorting or building failed, for the status bar; also shown in the
/// panel.
pub struct SplitFailed(pub String);

/// One row of the shown tab's hunk list: all rows are one line high, so it's a `uniform_list`.
#[derive(Clone, Debug, PartialEq)]
enum Row {
    // A file's first hunk in the tab's layer (its index in the source's hunks).
    File(usize),
    // A hunk's `@@` line (or a hunkless file's note), then its lines.
    Hunk(usize),
    Line(usize, usize),
}

/// A file of the shown tab, as its file list shows it.
#[derive(Clone, Debug, PartialEq)]
struct TabFile {
    path: String,
    // Lines added and removed by its hunks in the tab's layer.
    added: usize,
    removed: usize,
    // Its `Row::File` row.
    row: usize,
}

/// What the layer form under the stack diagram does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LayerForm {
    // A new layer at this index (0 = the bottom).
    Add(usize),
    // Rename layer `ix` / edit its instruction.
    Edit(usize),
    // Split layer `ix` into two (both names and instructions).
    Split(usize),
    // Remove layer `ix`, its hunks going to layer `to`.
    Remove { ix: usize, to: usize },
}

/// What a "Move to ▸" menu moves: a hunk, or a file's hunks in the shown layer.
#[derive(Clone, Debug, PartialEq)]
enum Moving {
    Hunk(usize),
    File(String),
}

pub struct SplitView {
    // The worktree whose branch is split.
    dir: PathBuf,
    // Claude Code to run to sort the hunks; a stand-in in tests.
    claude: PathBuf,
    // The layers being edited: the agent's stack from an earlier split (its base, branches,
    // PRs and sides are kept), else the default layers once the branch is read.
    stack: Option<Stack>,
    // The branch a new stack's bottom part merges into (a dependency's), else the default one.
    base: Option<String>,
    // The agent's stack was split before: Re-split.
    resplit: bool,
    // Its worktree's "repo · branch" and color, as its panel header shows them; set by the
    // workspace.
    place: Option<(String, u32)>,
    source: Option<Source>,
    // Each hunk's lines, as the list draws them.
    lines: Vec<Vec<DiffLine>>,
    // Each hunk's lines added and removed.
    hunk_counts: Vec<(usize, usize)>,
    // Each hunk's layer id.
    sides: Vec<String>,
    // The layer whose hunks are listed.
    tab: String,
    rows: Vec<Row>,
    // The shown tab's files, in list order.
    files: Vec<TabFile>,
    // Paths whose hunks are hidden; by path, so it survives reloads, moves and tabs.
    collapsed: HashSet<String>,
    files_width: Pixels,
    // The layer whose "⋮" menu is open.
    menu: Option<usize>,
    // The open "Move to ▸" menu.
    moving: Option<Moving>,
    form: Option<LayerForm>,
    // The form's name and instruction boxes; the second pair is the upper layer's in a split.
    name_input: Entity<TextInput>,
    instruction_input: Entity<TextInput>,
    name2_input: Entity<TextInput>,
    instruction2_input: Entity<TextInput>,
    // What the last layer change left to know (a PR left open on GitHub).
    notice: Option<String>,
    // Why a Re-split would overwrite commits someone else pushed to a part's PR, as found when
    // the branch was read; Split checks again.
    overwritten: Option<String>,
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
    /// The split of `dir`'s branch; `stack` is the agent's from an earlier split (a re-split),
    /// else a new one on `base` (a dependency's branch), else on the default branch. Loads the
    /// hunks right away, then has Claude Code sort the ones not sorted before.
    pub fn new(
        dir: PathBuf,
        stack: Option<Stack>,
        base: Option<String>,
        claude: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = |multiline: bool, placeholder: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let input = TextInput::new(multiline, placeholder, cx);
                if multiline { input.wrapped(4) } else { input }
            })
        };
        let mut view = Self {
            dir,
            claude,
            resplit: stack.is_some(),
            stack,
            base,
            place: None,
            source: None,
            lines: Vec::new(),
            hunk_counts: Vec::new(),
            sides: Vec::new(),
            tab: String::new(),
            rows: Vec::new(),
            files: Vec::new(),
            collapsed: HashSet::new(),
            files_width: FILES_WIDTH,
            menu: None,
            moving: None,
            form: None,
            name_input: input(false, "Layer name", cx),
            instruction_input: input(true, "What belongs in it, for Claude to sort by", cx),
            name2_input: input(false, "Upper layer's name", cx),
            instruction2_input: input(true, "What belongs in the upper layer", cx),
            notice: None,
            overwritten: None,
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

    pub fn set_place(&mut self, place: Option<(String, u32)>, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn source(&self) -> Option<&Source> {
        self.source.as_ref()
    }

    /// The layers being edited, once the branch was read.
    pub fn stack(&self) -> Option<&Stack> {
        self.stack.as_ref()
    }

    /// Each hunk's layer id.
    pub fn sides(&self) -> &[String] {
        &self.sides
    }

    /// Each hunk's layer name (tests).
    pub fn side_names(&self) -> Vec<String> {
        let Some(stack) = &self.stack else {
            return Vec::new();
        };
        (self.sides.iter())
            .map(|id| {
                stack
                    .layer(id)
                    .map_or(String::new(), |ix| stack.parts[ix].name.clone())
            })
            .collect()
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

    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref()
    }

    pub fn overwritten(&self) -> Option<&str> {
        self.overwritten.as_deref()
    }

    pub fn form(&self) -> Option<LayerForm> {
        self.form
    }

    /// The layer whose hunks are listed.
    pub fn tab(&self) -> &str {
        &self.tab
    }

    pub fn show_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        self.tab = id.to_string();
        self.update_rows();
        cx.notify();
    }

    /// The agent's stack changed elsewhere (e.g. a PR made for a part): its PRs and linked state
    /// are kept for the next split, over the layers edited here.
    pub fn set_stack(&mut self, stack: Option<Stack>) {
        let Some(saved) = stack else {
            return;
        };
        self.resplit = true;
        let Some(mine) = &mut self.stack else {
            self.stack = Some(saved);
            return;
        };
        for part in &mut mine.parts {
            if let Some(theirs) = saved.parts.iter().find(|theirs| theirs.id == part.id) {
                part.pr = theirs.pr;
                part.url = theirs.url.clone();
                part.pushed = theirs.pushed.clone();
            }
        }
        mine.linked = saved.linked;
    }

    /// Loads the branch's hunks again in the background, keeping the layers already chosen
    /// (saved ones, else the ones shown) and sorting new ones with Claude Code.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.loading || self.classifying || self.building {
            return;
        }
        self.loading = true;
        self.done = false;
        self.error = None;
        cx.notify();
        let (dir, saved, base) = (self.dir.clone(), self.stack.clone(), self.base.clone());
        let job = cx.background_spawn(async move {
            let base = (saved.as_ref().map(|stack| stack.base.as_str())).or(base.as_deref());
            let loaded = stack::load(&dir, base);
            let remote = stack::push_remote(&dir);
            let overwritten = (saved.zip(remote))
                .and_then(|(saved, remote)| stack::overwritten(&dir, &remote, &saved));
            (loaded, overwritten)
        });
        cx.spawn(async move |this, cx| {
            let (loaded, overwritten) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                this.overwritten = overwritten;
                match loaded {
                    Ok(source) => this.loaded(source, cx),
                    Err(err) => this.fail(err, cx),
                }
            });
        })
        .detach();
    }

    fn loaded(&mut self, source: Source, cx: &mut Context<Self>) {
        let stack = (self.stack).get_or_insert_with(|| Stack::new(&source.base, &source.branch));
        // What's on screen wins over what was saved: the user may have moved hunks since.
        let mut known = stack.sides.clone();
        if let Some(shown) = &self.source {
            for (hunk, side) in shown.hunks.iter().zip(&self.sides) {
                known.insert(hunk.key.clone(), side.clone());
            }
        }
        // A hunk in a layer that's gone is sorted again.
        known.retain(|_, id| stack.layer(id).is_some());
        let bottom = stack.parts.first().map(|part| part.id.clone());
        let bottom = bottom.unwrap_or_default();
        self.sides = (source.hunks.iter())
            .map(|hunk| known.get(&hunk.key).cloned().unwrap_or(bottom.clone()))
            .collect();
        if stack.layer(&self.tab).is_none() {
            self.tab = bottom;
        }
        let layers: Vec<String> = stack.parts.iter().map(|part| part.id.clone()).collect();
        self.lines = source.hunks.iter().map(|hunk| hunk.lines()).collect();
        self.hunk_counts = (self.lines.iter())
            .map(|lines| {
                let count = |kind| lines.iter().filter(|line| line.kind == kind).count();
                (count(LineKind::Added), count(LineKind::Removed))
            })
            .collect();
        let unsorted = stack::unsorted(&source.hunks, &known);
        self.source = Some(source);
        self.update_rows();
        cx.notify();
        if !unsorted.is_empty() {
            self.classify(unsorted, layers, cx);
        }
    }

    /// Has Claude Code sort the hunks at `unsorted` (indices in the source's hunks) into the
    /// layers `layers` (ids, bottom first; the first takes anything unsure).
    fn classify(&mut self, unsorted: Vec<usize>, layers: Vec<String>, cx: &mut Context<Self>) {
        let (Some(source), Some(stack)) = (&self.source, &self.stack) else {
            return;
        };
        let hunks: Vec<&stack::Hunk> = unsorted.iter().map(|&ix| &source.hunks[ix]).collect();
        let parts: Vec<&StackPart> = (layers.iter())
            .filter_map(|id| stack.layer(id).map(|ix| &stack.parts[ix]))
            .collect();
        let prompt = stack::classify_prompt(&parts, &hunks);
        let (count, layer_count) = (hunks.len(), parts.len());
        let fallback = parts
            .first()
            .map_or(String::new(), |part| part.name.clone());
        self.classifying = true;
        cx.notify();
        let (claude, dir) = (self.claude.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            let answer = github::ask_claude(&claude, &dir, &prompt)?;
            Ok::<_, String>(stack::parse_sides(&answer, count, layer_count))
        });
        cx.spawn(async move |this, cx| {
            let sorted = job.await;
            let _ = this.update(cx, |this, cx| {
                this.classifying = false;
                match sorted {
                    Ok(sides) => {
                        for (ix, layer) in unsorted.into_iter().zip(sides) {
                            if let (Some(slot), Some(id)) =
                                (this.sides.get_mut(ix), layers.get(layer))
                            {
                                *slot = id.clone();
                            }
                        }
                        this.update_rows();
                        cx.notify();
                    }
                    Err(err) => this.fail(
                        format!(
                            "Claude Code couldn't sort the hunks ({err}); they're in {fallback}: \
                            move them by hand."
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

    fn busy(&self) -> bool {
        self.loading || self.classifying || self.building
    }

    /// Something changed what Split builds.
    fn changed(&mut self, cx: &mut Context<Self>) {
        self.done = false;
        self.menu = None;
        self.moving = None;
        self.update_rows();
        cx.notify();
    }

    /// Moves hunk `ix` to layer `to`.
    pub fn move_hunk(&mut self, ix: usize, to: &str, cx: &mut Context<Self>) {
        if let Some(side) = self.sides.get_mut(ix) {
            *side = to.to_string();
            self.changed(cx);
        }
    }

    /// Moves all hunks of `path` in layer `from` to layer `to`.
    pub fn move_file(&mut self, path: &str, from: &str, to: &str, cx: &mut Context<Self>) {
        let Some(source) = &self.source else {
            return;
        };
        for (hunk, slot) in source.hunks.iter().zip(&mut self.sides) {
            if hunk.path == path && slot == from {
                *slot = to.to_string();
            }
        }
        self.changed(cx);
    }

    /// Opens the layer form `form`, its boxes filled from the layer it changes.
    pub fn open_form(&mut self, form: LayerForm, cx: &mut Context<Self>) {
        let Some(stack) = &self.stack else {
            return;
        };
        let (name, instruction, name2, instruction2) = match form {
            LayerForm::Add(_) => Default::default(),
            LayerForm::Edit(ix) | LayerForm::Split(ix) | LayerForm::Remove { ix, .. } => {
                let Some(part) = stack.parts.get(ix) else {
                    return;
                };
                let name2 = match form {
                    LayerForm::Split(_) => String::new(),
                    _ => part.name.clone(),
                };
                (
                    part.name.clone(),
                    part.instruction.clone(),
                    name2,
                    String::new(),
                )
            }
        };
        for (input, text) in [
            (&self.name_input, name),
            (&self.instruction_input, instruction),
            (&self.name2_input, name2),
            (&self.instruction2_input, instruction2),
        ] {
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.form = Some(form);
        self.menu = None;
        self.error = None;
        cx.notify();
    }

    /// Sets the form's boxes as if typed (tests): name and instruction, then the upper layer's.
    pub fn set_form_text(&mut self, texts: [&str; 4], cx: &mut Context<Self>) {
        let inputs = [
            &self.name_input,
            &self.instruction_input,
            &self.name2_input,
            &self.instruction2_input,
        ];
        for (input, text) in inputs.into_iter().zip(texts) {
            input.update(cx, |input, cx| input.set_text(text, cx));
        }
    }

    pub fn close_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    /// Removing layer `ix` sends its hunks to layer `to`.
    pub fn remove_to(&mut self, to: usize, cx: &mut Context<Self>) {
        if let Some(LayerForm::Remove { ix, .. }) = self.form {
            self.form = Some(LayerForm::Remove { ix, to });
            cx.notify();
        }
    }

    /// Does what the open form says.
    pub fn submit_form(&mut self, cx: &mut Context<Self>) {
        let (Some(form), Some(source)) = (self.form, &self.source) else {
            return;
        };
        if self.busy() {
            return;
        }
        let branch = source.branch.clone();
        let text = |input: &Entity<TextInput>| input.read(cx).text().to_string();
        let (name, instruction) = (text(&self.name_input), text(&self.instruction_input));
        let (name2, instruction2) = (text(&self.name2_input), text(&self.instruction2_input));
        let Some(stack) = &mut self.stack else {
            return;
        };
        let done = match form {
            LayerForm::Add(at) => stack
                .add_layer(at, &name, &instruction, &branch)
                .map(|id| self.tab = id),
            LayerForm::Edit(ix) => stack.edit_layer(ix, &name, &instruction),
            LayerForm::Split(ix) => {
                let lower = stack.parts.get(ix).map(|part| part.id.clone());
                let split =
                    stack.split_layer(ix, (&name, &instruction), (&name2, &instruction2), &branch);
                match (split, lower) {
                    (Ok(upper), Some(lower)) => {
                        self.form = None;
                        self.changed(cx);
                        // Only the split layer's hunks are sorted again, into the two.
                        let unsorted: Vec<usize> = (0..self.sides.len())
                            .filter(|&ix| self.sides[ix] == lower)
                            .collect();
                        if !unsorted.is_empty() {
                            self.classify(unsorted, vec![lower, upper], cx);
                        }
                        return;
                    }
                    (Err(err), _) => Err(err),
                    (Ok(_), None) => Ok(()),
                }
            }
            LayerForm::Remove { ix, to } => {
                let to_name = stack.parts.get(to).map(|part| part.name.clone());
                stack.remove_layer(ix, to, &mut self.sides).map(|removed| {
                    self.notice = left_open(&removed);
                    if self.tab == removed.id {
                        self.tab = (stack.parts.iter())
                            .find(|part| Some(&part.name) == to_name.as_ref())
                            .map_or(String::new(), |part| part.id.clone());
                    }
                })
            }
        };
        match done {
            Ok(()) => {
                self.form = None;
                self.changed(cx);
            }
            Err(err) => {
                self.error = Some(err);
                cx.notify();
            }
        }
    }

    /// Swaps layer `ix` with the one above (`up`) or below.
    pub fn move_layer(&mut self, ix: usize, up: bool, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        if let Some(stack) = &mut self.stack
            && stack.move_layer(ix, up)
        {
            self.changed(cx);
        }
    }

    /// Merges layer `ix + 1` into layer `ix`, keeping their hunks.
    pub fn merge_layers(&mut self, ix: usize, cx: &mut Context<Self>) {
        if self.busy() {
            return;
        }
        let Some(stack) = &mut self.stack else {
            return;
        };
        if let Some(removed) = stack.merge_layers(ix, &mut self.sides) {
            self.notice = left_open(&removed);
            if self.tab == removed.id {
                self.tab = stack.parts[ix].id.clone();
            }
            self.changed(cx);
        }
    }

    /// The stack this split makes: the layers shown (their branches and PRs) with the hunks'
    /// layers, and which ones have none (skipped).
    fn stack_to_build(&self) -> Option<Stack> {
        let (source, mut stack) = (self.source.as_ref()?, self.stack.clone()?);
        stack.sides = (source.hunks.iter().zip(&self.sides))
            .map(|(hunk, side)| (hunk.key.clone(), side.clone()))
            .collect();
        let layers = stack::layer_of(&stack, &self.sides);
        for (ix, part) in stack.parts.iter_mut().enumerate() {
            part.empty = !layers.contains(&ix);
        }
        Some(stack)
    }

    /// Builds the stack's branches from the layers shown; on a re-split, parts with a PR are
    /// force-pushed too. Then emits `Split`.
    pub fn split(&mut self, cx: &mut Context<Self>) {
        let (Some(source), Some(stack)) = (self.source.clone(), self.stack_to_build()) else {
            return;
        };
        if self.busy() {
            return;
        }
        self.building = true;
        self.error = None;
        cx.notify();
        let (dir, sides, mut built) = (self.dir.clone(), self.sides.clone(), stack);
        // The stack built (with what was pushed), then whether pushing failed.
        let job = cx.background_spawn(async move {
            let remote = stack::push_remote(&dir);
            let pushing: Vec<StackPart> = built.resplit_pushes().into_iter().cloned().collect();
            let pushing: Vec<&StackPart> = pushing.iter().collect();
            // Checked before building, so nothing is touched when a part's PR has commits
            // someone else pushed (and a part without a saved push compares its last build).
            let leases = match &remote {
                Some(remote) if !pushing.is_empty() => {
                    stack::leases(&dir, remote, &built, &pushing)?
                }
                _ => Vec::new(),
            };
            stack::build(&dir, &source, &sides, &built)?;
            if pushing.is_empty() {
                return Ok((built, None));
            }
            // Their PRs show the new commits only once pushed; new parts are pushed by Create.
            let Some(remote) = remote else {
                let err = "there's no GitHub remote to push to".to_string();
                return Ok((built, Some(err)));
            };
            match stack::push(&dir, &remote, &pushing, &leases) {
                Ok(pushed) => {
                    built.set_pushed(&pushed);
                    Ok((built, None))
                }
                Err(err) => Ok::<_, String>((built, Some(err))),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.building = false;
                match result {
                    Ok((stack, push_error)) => {
                        this.done = true;
                        this.resplit = true;
                        this.overwritten = None;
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

    /// The rows of the shown tab: per file its hunks in that layer with their lines (none for a
    /// collapsed file); and its files with their counts.
    fn update_rows(&mut self) {
        self.rows.clear();
        self.files.clear();
        let Some(source) = &self.source else {
            return;
        };
        for ix in (0..source.hunks.len()).filter(|&ix| self.sides[ix] == self.tab) {
            let path = &source.hunks[ix].path;
            // A file's hunks are next to each other in the diff.
            if self.files.last().is_none_or(|file| &file.path != path) {
                self.files.push(TabFile {
                    path: path.clone(),
                    added: 0,
                    removed: 0,
                    row: self.rows.len(),
                });
                self.rows.push(Row::File(ix));
            }
            if let Some(file) = self.files.last_mut() {
                file.added += self.hunk_counts[ix].0;
                file.removed += self.hunk_counts[ix].1;
            }
            if self.collapsed.contains(path) {
                continue;
            }
            self.rows.push(Row::Hunk(ix));
            // The `@@` line is the hunk's own row.
            let skip = usize::from(!source.hunks[ix].body.is_empty());
            for line in skip..self.lines[ix].len() {
                self.rows.push(Row::Line(ix, line));
            }
        }
    }

    /// How many files layer `id`'s hunks change, and the lines they add and remove.
    pub fn layer_counts(&self, id: &str) -> ChangeCounts {
        let mut counts = ChangeCounts::default();
        let Some(source) = &self.source else {
            return counts;
        };
        let mut last_path = None;
        for (ix, hunk) in source.hunks.iter().enumerate() {
            if self.sides[ix] != id {
                continue;
            }
            if last_path != Some(&hunk.path) {
                counts.files += 1;
                last_path = Some(&hunk.path);
            }
            counts.added += self.hunk_counts[ix].0;
            counts.removed += self.hunk_counts[ix].1;
        }
        counts
    }

    /// The shown tab's files, in list order (tests).
    pub fn tab_files(&self) -> Vec<String> {
        self.files.iter().map(|file| file.path.clone()).collect()
    }

    /// How many rows the hunk list has (tests).
    pub fn row_count(&self) -> usize {
        self.rows.len()
    }

    /// Whether `path`'s hunks are hidden (tests).
    pub fn is_collapsed(&self, path: &str) -> bool {
        self.collapsed.contains(path)
    }

    /// Hides `path`'s hunks in the list, or shows them again.
    pub fn toggle_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_string());
        }
        self.update_rows();
        cx.notify();
    }

    /// Whether every file of the shown tab is collapsed.
    pub fn all_collapsed(&self) -> bool {
        !self.files.is_empty()
            && (self.files.iter()).all(|file| self.collapsed.contains(&file.path))
    }

    /// Collapses the shown tab's files, or expands them when they all are.
    pub fn toggle_all(&mut self, cx: &mut Context<Self>) {
        if self.all_collapsed() {
            for file in &self.files {
                self.collapsed.remove(&file.path);
            }
        } else {
            let paths = self.files.iter().map(|file| file.path.clone());
            self.collapsed.extend(paths);
        }
        self.update_rows();
        cx.notify();
    }

    /// Scrolls the hunk list to `path`'s row.
    pub fn scroll_to_file(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(file) = self.files.iter().find(|file| file.path == path) {
            self.scroll.scroll_to_item(file.row, ScrollStrategy::Top);
            cx.notify();
        }
    }

    fn render_rows(&self, range: Range<usize>, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let busy = self.busy();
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
                    Row::File(ix) => {
                        let path = source.hunks[ix].path.clone();
                        let selector = format!("split-file-{}-{path}", self.tab);
                        let collapsed = self.collapsed.contains(&path);
                        let toggle_id = format!("split-file-toggle-{path}");
                        let toggle_selector = toggle_id.clone();
                        let toggled = path.clone();
                        let counts = self.files.iter().find(|file| file.path == path);
                        base.debug_selector(move || selector.clone())
                            .mt_1()
                            .bg(rgb(theme.diff_file_header))
                            .child(
                                icon_button(
                                    SharedString::from(toggle_id),
                                    if collapsed {
                                        Icon::ChevronRight
                                    } else {
                                        Icon::ChevronDown
                                    },
                                    theme.text,
                                    &theme,
                                )
                                .debug_selector(move || toggle_selector.clone())
                                .tooltip(Tooltip::text(if collapsed {
                                    "Show this file's hunks"
                                } else {
                                    "Hide this file's hunks"
                                }))
                                .on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.toggle_file(&toggled, cx)
                                    }),
                                ),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(path.clone()))
                            .children(counts.map(|file| added_removed(file, &theme)))
                            .child(self.render_move(
                                format!("split-file-move-{path}"),
                                Moving::File(path),
                                "Move all of this file's hunks in this layer to another one",
                                busy,
                                cx,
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
                            .child(self.render_move(
                                format!("split-hunk-move-{ix}"),
                                Moving::Hunk(ix),
                                "Move this hunk to another layer",
                                busy,
                                cx,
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

    /// The shown tab's files, left of its hunks: name, muted folder and +/− each, a click
    /// scrolling to it; collapse / expand all above them.
    fn render_files(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let all_collapsed = self.all_collapsed();
        let toggle_all = icon_button(
            "split-toggle-all",
            if all_collapsed {
                Icon::ExpandAll
            } else {
                Icon::CollapseAll
            },
            theme.text_muted,
            &theme,
        )
        .debug_selector(|| "split-toggle-all".into())
        .tooltip(Tooltip::text(if all_collapsed {
            "Expand all files"
        } else {
            "Collapse all files"
        }))
        .on_click(cx.listener(|this, _, _, cx| this.toggle_all(cx)));
        let files = self.files.iter().map(|file| {
            let (dir, name) = match file.path.rsplit_once('/') {
                Some((dir, name)) => (dir, name),
                None => ("", file.path.as_str()),
            };
            let id = format!("split-files-{}", file.path);
            let selector = id.clone();
            let path = file.path.clone();
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap_1()
                .px_2()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.diff_file_header_hover)))
                .tooltip(Tooltip::text(file.path.clone()))
                .on_click(cx.listener(move |this, _, _, cx| this.scroll_to_file(&path, cx)))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .gap_1()
                        .overflow_hidden()
                        .child(div().flex_none().child(name.to_string()))
                        .child(
                            div()
                                .min_w_0()
                                .truncate()
                                .text_color(rgb(theme.text_muted))
                                .child(dir.to_string()),
                        ),
                )
                .child(added_removed(file, &theme))
        });
        div()
            .debug_selector(|| "split-files".into())
            .flex()
            .flex_col()
            .flex_none()
            .w(self.files_width)
            .child(
                div()
                    .flex()
                    .items_center()
                    .px_2()
                    .py_0p5()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(
                        div()
                            .flex_1()
                            .text_color(rgb(theme.text_muted))
                            .child(format!("Files ({})", self.files.len())),
                    )
                    .child(toggle_all),
            )
            .child(
                div()
                    .id("split-files-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(files),
            )
            .into_any_element()
    }

    /// "Move to ▸" for `what` (a button `id`), opening a menu of the other layers; muted while
    /// `busy`.
    fn render_move(
        &self,
        id: String,
        what: Moving,
        tooltip: &'static str,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let open = self.moving.as_ref() == Some(&what);
        let selector = id.clone();
        // A small primary button, as Split's, so it's easy to spot on every row.
        let mut button = div()
            .id(SharedString::from(id.clone()))
            .debug_selector(move || selector.clone())
            .flex_none()
            .px_1p5()
            .rounded_sm()
            .border_1()
            .child("Move to ▸")
            .tooltip(Tooltip::text(tooltip));
        if busy {
            button = button
                .border_color(rgb(theme.border))
                .text_color(rgb(theme.text_muted));
        } else {
            let toggled = what.clone();
            button = button
                .border_color(rgb(theme.accent))
                .bg(rgb(if open {
                    theme.button_hover
                } else {
                    theme.button
                }))
                .text_color(rgb(theme.text_bright))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.button_hover)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.moving = (this.moving.as_ref() != Some(&toggled)).then(|| toggled.clone());
                    cx.notify();
                }));
        }
        let menu = (open && !busy).then(|| {
            let parts = self.stack.iter().flat_map(|stack| stack.parts.iter());
            let items = parts
                .enumerate()
                .filter(|(_, part)| part.id != self.tab)
                .map(|(ix, part)| {
                    let to = part.id.clone();
                    let what = what.clone();
                    menu_item(
                        format!("split-move-to-{ix}"),
                        format!("{}. {}", ix + 1, part.name),
                        "",
                        true,
                        &theme,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| match &what {
                        Moving::Hunk(ix) => this.move_hunk(*ix, &to, cx),
                        Moving::File(path) => {
                            let from = this.tab.clone();
                            this.move_file(path, &from, &to, cx)
                        }
                    }))
                });
            div().absolute().top(relative(1.)).right_0().child(
                deferred(
                    anchored().child(
                        menu_panel("split-move-menu", div().children(items), &theme)
                            .mt_1()
                            .occlude()
                            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation()
                            }),
                    ),
                )
                .with_priority(1),
            )
        });
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(menu)
            .into_any_element()
    }

    /// A tab per layer, bottom first, each with its files and lines added and removed.
    fn render_tabs(&self, stack: &Stack, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let tabs = stack.parts.iter().enumerate().map(|(ix, part)| {
            let counts = self.layer_counts(&part.id);
            let active = self.tab == part.id;
            let id = format!("split-tab-{}", part.id);
            let selector = id.clone();
            let counts_selector = format!("split-tab-counts-{}", part.id);
            let layer = part.id.clone();
            let counts = diff_counts::label(&counts, &theme)
                .map(|label| label.debug_selector(move || counts_selector.clone()))
                .unwrap_or_else(|| div().text_color(rgb(theme.text_muted)).child("empty"));
            div()
                .id(SharedString::from(id))
                .debug_selector(move || selector.clone())
                .flex()
                .items_center()
                .gap_1p5()
                .px_3()
                .py_1()
                .border_b_2()
                .border_color(rgb(if active {
                    theme.accent
                } else {
                    theme.background
                }))
                .text_color(rgb(if active {
                    theme.text_bright
                } else {
                    theme.text_muted
                }))
                .cursor_pointer()
                .hover(|style| style.text_color(rgb(theme.text)))
                .tooltip(Tooltip::text(format!(
                    "The hunks of layer {}, {}: {}",
                    ix + 1,
                    part.name,
                    instruction_text(part)
                )))
                .on_click(cx.listener(move |this, _, _, cx| this.show_tab(&layer, cx)))
                .child(part.name.clone())
                .child(counts)
        });
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .px_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .children(tabs)
            .into_any_element()
    }

    /// The stack being made, drawn top layer first down to the base branch: each layer with its
    /// place, branch, PR, files and lines (or "empty, skipped"), a "+" adding a layer above it and a
    /// "⋮" menu; the base row's "+" adds one at the bottom.
    fn render_diagram(&self, stack: &Stack, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let busy = self.busy();
        let built = self.stack_to_build();
        let built_parts = built
            .as_ref()
            .map(|stack| &stack.parts[..])
            .unwrap_or_default();
        let first_built = built_parts.iter().position(|part| !part.empty);
        let last_built = built_parts.iter().rposition(|part| !part.empty);
        let add = |at: usize, tooltip: &'static str, cx: &mut Context<Self>| {
            let id = format!("split-layer-add-{at}");
            let selector = id.clone();
            let button = icon_button(SharedString::from(id), Icon::Plus, theme.text_muted, &theme)
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(tooltip));
            if busy {
                return button;
            }
            button
                .on_click(cx.listener(move |this, _, _, cx| this.open_form(LayerForm::Add(at), cx)))
        };
        let chip = |text: String| {
            div()
                .flex_none()
                .px_1()
                .rounded_sm()
                .bg(rgb(theme.markdown_code_bg))
                .text_color(rgb(theme.text_bright))
                .child(text)
        };
        let mut rows = Vec::new();
        for (ix, part) in stack.parts.iter().enumerate().rev() {
            let counts = self.layer_counts(&part.id);
            let empty = counts.files == 0;
            let note = if empty {
                "empty, skipped: no branch or PR".to_string()
            } else {
                let order = if Some(ix) == first_built {
                    "merges first"
                } else if Some(ix) == last_built {
                    "on top"
                } else {
                    "then"
                };
                let into = built.as_ref().map_or("", |built| built.part_base(ix));
                format!("· {order}, into {into}")
            };
            let pr = part.pr.map(|pr| {
                div()
                    .flex_none()
                    .text_color(rgb(theme.pr_open))
                    .child(format!("#{pr}"))
            });
            rows.push(
                div()
                    .id(("split-stack-part", ix))
                    .debug_selector(move || format!("split-stack-part-{ix}"))
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .tooltip(Tooltip::text(format!(
                        "{}: {}",
                        part.name,
                        instruction_text(part)
                    )))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_bright))
                            .child(format!("{}. {}", ix + 1, part.name)),
                    )
                    .child(chip(part.branch.clone()))
                    .children(pr)
                    .children(diff_counts::label(&counts, &theme).map(|label| {
                        label.debug_selector(move || format!("split-stack-counts-{ix}"))
                    }))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(if empty {
                                theme.warning
                            } else {
                                theme.text_muted
                            }))
                            .child(note),
                    )
                    .child(add(ix + 1, "Add a layer above this one", cx))
                    .child(self.render_layer_menu(stack, ix, busy, cx))
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .debug_selector(|| "split-stack-base".into())
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(chip(stack.base.clone()))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(theme.text_muted))
                        .child("base branch"),
                )
                .child(add(0, "Add a layer at the bottom, on the base branch", cx))
                .into_any_element(),
        );
        div()
            .debug_selector(|| "split-stack-diagram".into())
            .flex()
            .flex_col()
            .gap_0p5()
            .children(rows)
            .into_any_element()
    }

    /// Layer `ix`'s "⋮": rename / edit instruction, split, merge with the one below / above,
    /// move up / down, remove.
    fn render_layer_menu(
        &self,
        stack: &Stack,
        ix: usize,
        busy: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let id = format!("split-layer-menu-{ix}");
        let selector = id.clone();
        let open = self.menu == Some(ix);
        let mut button = icon_button(
            SharedString::from(id),
            Icon::MoreVertical,
            theme.text_muted,
            &theme,
        )
        .debug_selector(move || selector.clone())
        .when(open, |this| this.bg(rgb(theme.border)))
        .tooltip(Tooltip::text(
            "Layer: rename, edit its instruction, split, merge, move or remove",
        ));
        if !busy {
            button = button.on_click(cx.listener(move |this, _, _, cx| {
                this.menu = (this.menu != Some(ix)).then_some(ix);
                cx.notify();
            }));
        }
        let menu =
            (open && !busy).then(|| {
                let top = stack.parts.len() - 1;
                let item = |name: &str, label: &'static str, enabled: bool| {
                    menu_item(
                        format!("split-layer-{name}-{ix}"),
                        label,
                        "",
                        enabled,
                        &theme,
                    )
                };
                let mut items = vec![
                    item("edit", "Rename / edit instruction…", true).on_click(
                        cx.listener(move |this, _, _, cx| this.open_form(LayerForm::Edit(ix), cx)),
                    ),
                    item("split", "Split in two…", true).on_click(
                        cx.listener(move |this, _, _, cx| this.open_form(LayerForm::Split(ix), cx)),
                    ),
                ];
                if ix < top {
                    items.push(
                        item("merge-above", "Merge with the one above", true)
                            .on_click(cx.listener(move |this, _, _, cx| this.merge_layers(ix, cx))),
                    );
                    items.push(item("up", "Move up", true).on_click(
                        cx.listener(move |this, _, _, cx| this.move_layer(ix, true, cx)),
                    ));
                }
                if ix > 0 {
                    items.push(
                        item("merge-below", "Merge with the one below", true).on_click(
                            cx.listener(move |this, _, _, cx| this.merge_layers(ix - 1, cx)),
                        ),
                    );
                    items.push(item("down", "Move down", true).on_click(
                        cx.listener(move |this, _, _, cx| this.move_layer(ix, false, cx)),
                    ));
                }
                if top > 0 {
                    // Its hunks go to the one below by default, the one above for the bottom one.
                    let to = if ix > 0 { ix - 1 } else { 1 };
                    items.push(
                        item("remove", "Remove…", true)
                            .text_color(rgb(theme.error))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.open_form(LayerForm::Remove { ix, to }, cx)
                            })),
                    );
                }
                div().absolute().top(relative(1.)).right_0().child(
                    deferred(
                        anchored().child(
                            menu_panel("split-layer-menu-items", div().children(items), &theme)
                                .mt_1()
                                .occlude()
                                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| {
                                    cx.stop_propagation()
                                }),
                        ),
                    )
                    .with_priority(1),
                )
            });
        div()
            .relative()
            .flex_none()
            .child(button)
            .children(menu)
            .into_any_element()
    }

    /// The open layer form: name and instruction boxes (two pairs for a split), or where a
    /// removed layer's hunks go; Save / Cancel.
    fn render_form(&self, form: LayerForm, stack: &Stack, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let name_of = |ix: usize| stack.parts.get(ix).map_or("", |part| part.name.as_str());
        let boxed = |selector: &'static str, input: &Entity<TextInput>| {
            div()
                .debug_selector(move || selector.into())
                .flex()
                .flex_col()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.background))
                .cursor_text()
                .child(input.clone())
        };
        let label = |text: String| div().text_color(rgb(theme.text_muted)).child(text);
        let (title, save) = match form {
            LayerForm::Add(at) => (
                match at.checked_sub(1) {
                    Some(below) => format!("New layer above {}", name_of(below)),
                    None => "New layer at the bottom".to_string(),
                },
                "Add layer",
            ),
            LayerForm::Edit(ix) => (format!("Edit layer {}", name_of(ix)), "Save"),
            LayerForm::Split(ix) => (
                format!(
                    "Split {} in two: Claude sorts its hunks into these",
                    name_of(ix)
                ),
                "Split layer",
            ),
            LayerForm::Remove { ix, .. } => (format!("Remove layer {}", name_of(ix)), "Remove"),
        };
        let mut body = div().flex().flex_col().gap_1();
        match form {
            LayerForm::Add(_) | LayerForm::Edit(_) => {
                body = body
                    .child(boxed("split-form-name", &self.name_input))
                    .child(boxed("split-form-instruction", &self.instruction_input));
            }
            LayerForm::Split(_) => {
                body = body
                    .child(label("Lower layer".to_string()))
                    .child(boxed("split-form-name", &self.name_input))
                    .child(boxed("split-form-instruction", &self.instruction_input))
                    .child(label("Upper layer, on it".to_string()))
                    .child(boxed("split-form-name2", &self.name2_input))
                    .child(boxed("split-form-instruction2", &self.instruction2_input));
            }
            LayerForm::Remove { ix, to } => {
                let choices = stack
                    .parts
                    .iter()
                    .enumerate()
                    .filter(|(n, _)| *n != ix)
                    .map(|(n, part)| {
                        let chosen = n == to;
                        div()
                            .id(("split-remove-to", n))
                            .debug_selector(move || format!("split-remove-to-{n}"))
                            .px_2()
                            .rounded_sm()
                            .cursor_pointer()
                            .bg(rgb(if chosen { theme.accent } else { theme.button }))
                            .text_color(rgb(if chosen {
                                theme.text_bright
                            } else {
                                theme.text
                            }))
                            .hover(|style| style.bg(rgb(theme.button_hover)))
                            .child(part.name.clone())
                            .on_click(cx.listener(move |this, _, _, cx| this.remove_to(n, cx)))
                    });
                body = body.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .child(label("Its hunks go to".to_string()))
                        .children(choices),
                );
                if let Some(pr) = stack.parts.get(ix).and_then(|part| part.pr) {
                    body = body.child(
                        div()
                            .debug_selector(|| "split-remove-pr".into())
                            .whitespace_normal()
                            .text_color(rgb(theme.warning))
                            .child(format!(
                                "Its PR #{pr} is left open on GitHub: close it there if it's \
                                not needed."
                            )),
                    );
                }
            }
        }
        let button = |id: &'static str, text: &'static str, primary: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .bg(rgb(if primary {
                    theme.button
                } else {
                    theme.background
                }))
                .hover(|style| style.bg(rgb(theme.button_hover)))
                .child(text)
        };
        div()
            .debug_selector(|| "split-form".into())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_sm()
            .bg(rgb(theme.header))
            .child(div().text_color(rgb(theme.text_bright)).child(title))
            .child(body)
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        button("split-form-save", save, true)
                            .on_click(cx.listener(|this, _, _, cx| this.submit_form(cx))),
                    )
                    .child(
                        button("split-form-cancel", "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.close_form(cx))),
                    ),
            )
            .into_any_element()
    }
}

/// A layer's instruction, or what Claude goes by without one.
fn instruction_text(part: &StackPart) -> &str {
    match part.instruction.trim() {
        "" => "no instruction, sorted by its name",
        text => text,
    }
}

/// What to say about the PR of a layer merged into another or removed: left open on GitHub.
fn left_open(removed: &StackPart) -> Option<String> {
    let pr = removed.pr?;
    Some(format!(
        "{}'s PR #{pr} ({}) is left open on GitHub: close it there if it's not needed.",
        removed.name, removed.branch
    ))
}

/// A file's `+120 −45`, in the diff's colors.
fn added_removed(file: &TabFile, theme: &Theme) -> gpui::Div {
    div()
        .flex()
        .flex_none()
        .gap_1()
        .child(
            div()
                .text_color(rgb(theme.diff_added_text))
                .child(format!("+{}", file.added)),
        )
        .child(
            div()
                .text_color(rgb(theme.diff_removed_text))
                .child(format!("−{}", file.removed)),
        )
}

impl Focusable for SplitView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SplitView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let (place, color) = match &self.place {
            Some((place, color)) => (place.clone(), *color),
            None => (folder_name(&self.dir), theme.text_muted),
        };
        let where_ = match &self.source {
            Some(source) => format!("{place} → {}", source.base),
            None => place,
        };
        let stack = self.stack.clone().filter(|_| self.source.is_some());
        let status = if self.loading {
            Some("Reading the branch's changes…".to_string())
        } else if self.classifying {
            Some("Claude Code is sorting the hunks into the layers…".to_string())
        } else if self.building {
            Some("Building the branches…".to_string())
        } else if self.done {
            let parts = self.stack.iter().flat_map(|stack| &stack.parts);
            let (built, skipped): (Vec<&StackPart>, Vec<&StackPart>) =
                parts.partition(|part| !part.empty);
            let built: Vec<&str> = built.iter().map(|part| part.branch.as_str()).collect();
            let mut text = format!(
                "Built {}: make or update their PRs in the pull request panel.",
                built.join(", ")
            );
            if !skipped.is_empty() {
                let names: Vec<&str> = skipped.iter().map(|part| part.name.as_str()).collect();
                text.push_str(&format!(" Skipped (empty): {}.", names.join(", ")));
            }
            Some(text)
        } else {
            None
        };
        let ready = self.source.is_some() && !self.busy();
        let (label, tooltip) = if self.resplit {
            (
                "Re-split",
                "Rebuild the layers' branches from the branch as it is now, with these layers; \
                parts with a PR are force-pushed",
            )
        } else {
            (
                "Split",
                "Build a branch per layer, each on the one below, the bottom one on the base \
                branch; empty layers are skipped. The agent's branch and worktree stay as they \
                are",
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
        let reload = icon_button("split-reload", Icon::Refresh, theme.text_muted, &theme)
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
                            .text_color(rgb(color))
                            .child(SharedString::from(where_)),
                    )
                    .child(reload),
            )
            .child(
                div()
                    .whitespace_normal()
                    .text_color(rgb(theme.text_muted))
                    .child(
                        "Each layer is a PR stacked on the one below it. Claude sorts the hunks \
                        by each layer's instruction; add, edit, split, merge, move or remove \
                        layers in the stack below (+ and ⋮), move what Claude sorted wrong, \
                        then build the branches.",
                    ),
            )
            .children(stack.as_ref().map(|stack| self.render_diagram(stack, cx)))
            .children(
                (self.form.zip(stack.as_ref()))
                    .map(|(form, stack)| self.render_form(form, stack, cx)),
            )
            .children(self.notice.clone().map(|notice| {
                div()
                    .debug_selector(|| "split-notice".into())
                    .whitespace_normal()
                    .text_color(rgb(theme.warning))
                    .child(notice)
            }))
            .children(self.overwritten.clone().map(|text| {
                div()
                    .debug_selector(|| "split-overwritten".into())
                    .whitespace_normal()
                    .text_color(rgb(theme.warning))
                    .child(text)
            }))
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
        let tab_name = (stack.as_ref())
            .and_then(|stack| {
                stack
                    .layer(&self.tab)
                    .map(|ix| stack.parts[ix].name.clone())
            })
            .unwrap_or_default();
        let backdrop = (self.menu.is_some() || self.moving.is_some()).then(|| {
            click_menu_backdrop(
                None,
                window,
                cx.listener(|this, _, _, cx| {
                    this.menu = None;
                    this.moving = None;
                    cx.notify();
                }),
            )
        });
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
            .children(stack.as_ref().map(|stack| self.render_tabs(stack, cx)))
            .when(self.source.is_some() && self.rows.is_empty(), |this| {
                this.child(
                    div()
                        .debug_selector(|| "split-tab-empty".into())
                        .p_3()
                        .text_color(rgb(theme.text_muted))
                        .child(format!(
                            "No hunks in {tab_name}: it's skipped when building (no branch or \
                            PR for it)."
                        )),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .when(!self.files.is_empty(), |this| {
                        this.child(self.render_files(cx)).child(
                            // The file list's right edge; dragging it resizes the list.
                            div()
                                .id("split-files-resize")
                                .flex_none()
                                .w(px(4.))
                                .h_full()
                                .border_l_1()
                                .border_color(rgb(theme.border))
                                .cursor(CursorStyle::ResizeLeftRight)
                                .hover(|style| style.bg(rgb(theme.button)))
                                .on_drag(FilesResize, |_, _, _, cx| cx.new(|_| gpui::EmptyView)),
                        )
                    })
                    .on_drag_move(
                        cx.listener(|this, event: &DragMoveEvent<FilesResize>, _, cx| {
                            let width = event.event.position.x - event.bounds.origin.x;
                            this.files_width = width.clamp(MIN_FILES_WIDTH, MAX_FILES_WIDTH);
                            cx.notify();
                        }),
                    )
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
                        .with_horizontal_sizing_behavior(
                            ListHorizontalSizingBehavior::Unconstrained,
                        ),
                    ),
            )
            .children(backdrop)
    }
}
