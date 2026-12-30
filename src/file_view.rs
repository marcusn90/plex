//! Read-only file preview: a file's lines with numbers, scrolled to and highlighting a line or
//! range. Opened by clicking a path in a terminal, or by picking a file in its file finder.
//! Selected lines can be copied or sent to the agent. Markdown files can be toggled to a
//! rendered preview.

use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    ListAlignment, ListHorizontalSizingBehavior, ListState, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, Rems, ScrollStrategy, Task,
    UniformListScrollHandle, Window, actions, anchored, deferred, div, list, point, prelude::*, px,
    rems, rgb, uniform_list,
};

use crate::FONT_FAMILY;
use crate::file_finder::{FileFinder, FinderEvent};
use crate::icon::{Icon, icon_button};
use crate::markdown::{self, Block};
use crate::markdown_view;
use crate::panel::{NewTaskFrom, NewTaskFromSelection};
use crate::review;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

// Key-bindable actions (bound in `lib.rs`); the send / copy buttons call the same handlers.
actions!(file_view, [Copy, SendSelection]);

/// Selected lines to send to the agent; the workspace formats them (`lines_message`) with the
/// path relative to its folder and pastes them into a terminal.
pub struct SendLines {
    pub path: PathBuf,
    // 1-based, inclusive.
    pub lines: RangeInclusive<u32>,
    pub code: Vec<String>,
}

/// An "Open in Zed" button was clicked (top bar, or a line's); the workspace runs the editor.
pub struct OpenInEditor {
    pub path: PathBuf,
    pub line: Option<u32>,
}

/// A file was picked in the preview's file finder; the workspace shows it (`open_file`).
pub struct PickFile(pub PathBuf);

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

// Bigger files aren't shown, so one huge file can't stall the view.
const MAX_FILE_SIZE: u64 = 2 * 1024 * 1024;

pub struct FileView {
    path: PathBuf,
    // 1-based lines to highlight; scrolled to the first.
    target: Option<RangeInclusive<u32>>,
    lines: Vec<String>,
    // Line under the pointer (0-based), which shows its "Open in Zed" button.
    hovered: Option<usize>,
    // Index of the longest line, which sets the scrollable width.
    widest: usize,
    // Selected lines as (anchor, head) indices into `lines`; covers the lines between.
    selection: Option<(usize, usize)>,
    // A mouse drag that started on a line is extending the selection.
    selecting: bool,
    // The click in progress started on an already selected line: unless it turns into a drag,
    // mouse up clears the selection instead of offering the send button.
    deselect: bool,
    // Where the pointer let go of a finished selection; its send / copy buttons show there.
    actions_at: Option<Point<Pixels>>,
    error: Option<String>,
    loading: bool,
    scroll: UniformListScrollHandle,
    load: Task<()>,
    // File finder shown over the lines, while picking a file to show.
    finder: Option<Entity<FileFinder>>,
    // Folder the finder was last opened for; listed again while no file is shown.
    finder_dir: Option<PathBuf>,
    // A Markdown file is shown rendered instead of as lines; kept when opening another file.
    preview: bool,
    // The Markdown file's blocks (parsed with its lines), drawn by `markdown_list`.
    blocks: Rc<Vec<Block>>,
    markdown_list: ListState,
    focus_handle: FocusHandle,
}

impl FileView {
    pub fn new(path: PathBuf, target: Option<RangeInclusive<u32>>, cx: &mut Context<Self>) -> Self {
        let mut view = Self::empty(cx);
        view.open(path, target, cx);
        view
    }

    /// A preview showing no file yet; `open_finder` lets the user pick one.
    pub fn empty(cx: &mut Context<Self>) -> Self {
        Self {
            path: PathBuf::new(),
            target: None,
            lines: Vec::new(),
            hovered: None,
            widest: 0,
            selection: None,
            selecting: false,
            deselect: false,
            actions_at: None,
            error: None,
            loading: false,
            scroll: UniformListScrollHandle::new(),
            load: Task::ready(()),
            finder: None,
            finder_dir: None,
            preview: false,
            blocks: Rc::default(),
            markdown_list: ListState::new(0, ListAlignment::Top, px(200.)),
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn target(&self) -> Option<RangeInclusive<u32>> {
        self.target.clone()
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn finder(&self) -> Option<&Entity<FileFinder>> {
        self.finder.as_ref()
    }

    /// Whether the shown file is Markdown, which can be toggled to a rendered preview.
    pub fn is_markdown(&self) -> bool {
        is_markdown(&self.path)
    }

    /// Whether the Markdown preview is showing (instead of the lines).
    pub fn previewing(&self) -> bool {
        self.preview && self.is_markdown()
    }

    pub fn markdown_blocks(&self) -> &[Block] {
        &self.blocks
    }

    /// Switches a Markdown file between its lines and the rendered preview.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = !self.preview;
        // The selection buttons belong to the lines.
        self.actions_at = None;
        cx.notify();
    }

    /// Shows the file finder over the lines, listing the files of the repo `dir` is in, and
    /// focuses its search box.
    pub fn open_finder(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.finder_dir = Some(dir.clone());
        let finder = cx.new(|cx| FileFinder::new(dir, window, cx));
        cx.subscribe_in(
            &finder,
            window,
            |this, _, event: &FinderEvent, window, cx| {
                if let FinderEvent::Open(path) = event {
                    cx.emit(PickFile(path.clone()));
                }
                this.finder = None;
                window.focus(&this.focus_handle);
                cx.notify();
            },
        )
        .detach();
        self.finder = Some(finder);
        cx.notify();
    }

    // Folder whose repo the header's finder button lists: the shown file's, else the last.
    fn finder_dir(&self) -> PathBuf {
        match self.path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir.to_path_buf(),
            _ => self
                .finder_dir
                .clone()
                .unwrap_or_else(crate::paths::working_dir),
        }
    }

    /// Shows `path` (read again, in the background) at `target` lines.
    pub fn open(
        &mut self,
        path: PathBuf,
        target: Option<RangeInclusive<u32>>,
        cx: &mut Context<Self>,
    ) {
        self.path = path.clone();
        self.target = target;
        self.hovered = None;
        // The selection was of the old file's lines.
        self.selection = None;
        self.selecting = false;
        self.actions_at = None;
        self.loading = true;
        cx.notify();
        let read = cx.background_spawn(async move {
            let lines = read_lines(&path)?;
            let blocks = if is_markdown(&path) {
                markdown::parse(&lines.join("\n"))
            } else {
                Vec::new()
            };
            Ok::<_, String>((lines, blocks))
        });
        // Replacing the task drops (cancels) a load still running for the previous file.
        self.load = cx.spawn(async move |this, cx| {
            let result = read.await;
            let _ = this.update(cx, |this, cx| {
                this.loading = false;
                match result {
                    Ok((lines, blocks)) => {
                        this.markdown_list.reset(blocks.len());
                        this.blocks = Rc::new(blocks);
                        this.widest = lines
                            .iter()
                            .enumerate()
                            .max_by_key(|(_, line)| line.chars().count())
                            .map_or(0, |(ix, _)| ix);
                        this.lines = lines;
                        this.error = None;
                    }
                    Err(err) => {
                        this.lines.clear();
                        this.blocks = Rc::default();
                        this.markdown_list.reset(0);
                        this.error = Some(err);
                    }
                }
                if let Some(target) = &this.target {
                    let row = (*target.start() as usize)
                        .saturating_sub(1)
                        .min(this.lines.len());
                    this.scroll.scroll_to_item(row, ScrollStrategy::Center);
                }
                cx.notify();
            });
        });
    }

    /// Starts a selection at line `ix`, or extends the current one to it (shift-click).
    fn select_line(
        &mut self,
        ix: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // For ⌘C / ⌘↩, and so the finder (if open) closes.
        window.focus(&self.focus_handle);
        self.actions_at = None;
        self.deselect = !extend && self.is_selected(ix);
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

    /// The selected lines, 1-based.
    pub fn selection(&self) -> Option<RangeInclusive<u32>> {
        let (a, b) = self.selection?;
        Some(a.min(b) as u32 + 1..=a.max(b) as u32 + 1)
    }

    // Text of the selected lines, as in the file.
    fn selected_code(&self) -> Option<Vec<String>> {
        let lines = self.selection()?;
        let range = *lines.start() as usize - 1..(*lines.end() as usize).min(self.lines.len());
        Some(self.lines.get(range)?.to_vec())
    }

    fn copy_selection(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        match self.selected_code() {
            Some(code) => cx.write_to_clipboard(ClipboardItem::new_string(code.join("\n"))),
            // No lines selected: ⌘C copies text selected in its Markdown mode
            // (`selectable_text`).
            None => cx.propagate(),
        }
    }

    fn send_selection(&mut self, _: &SendSelection, _window: &mut Window, cx: &mut Context<Self>) {
        if let (Some(lines), Some(code)) = (self.selection(), self.selected_code()) {
            cx.emit(SendLines {
                path: self.path.clone(),
                lines,
                code,
            });
        }
    }

    fn new_task_from_selection(
        &mut self,
        _: &NewTaskFromSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(lines), Some(code)) = (self.selection(), self.selected_code()) {
            self.actions_at = None;
            cx.emit(NewTaskFrom(task_summary(&self.path, &lines, &code)));
            cx.notify();
        }
    }

    /// Called by the workspace once the sent lines reached a terminal.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        self.selection = None;
        self.actions_at = None;
        cx.notify();
    }

    /// Whether the send / copy buttons for the selection are showing.
    pub fn selection_actions_shown(&self) -> bool {
        self.actions_at.is_some()
    }

    /// Send and copy buttons next to where the selection ended.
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
                    .debug_selector(|| "file-selection-actions".into())
                    .occlude()
                    .flex()
                    .gap_0p5()
                    .p_0p5()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.header))
                    .shadow_md()
                    // Don't restart the selection before the click lands.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        icon_button("file-selection-send", Icon::Send, theme.text, &theme)
                            .debug_selector(|| "file-selection-send".into())
                            .tooltip(Tooltip::text("Send to agent (⌘↩)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.send_selection(&SendSelection, window, cx)
                            })),
                    )
                    .child(
                        icon_button("file-selection-task", Icon::Task, theme.text, &theme)
                            .debug_selector(|| "file-selection-task".into())
                            .tooltip(Tooltip::text("New task from lines (⇧⌘T)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.new_task_from_selection(&NewTaskFromSelection, window, cx)
                            })),
                    )
                    .child(
                        icon_button("file-selection-copy", Icon::Copy, theme.text, &theme)
                            .debug_selector(|| "file-selection-copy".into())
                            .tooltip(Tooltip::text("Copy lines (⌘C)"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.copy_selection(&Copy, window, cx);
                                this.actions_at = None;
                                cx.notify();
                            })),
                    ),
            ),
        ))
    }

    fn render_line(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let line = ix as u32 + 1;
        // A selection replaces the linked lines' highlight, so it's clear what would be sent.
        let highlighted = if self.selection.is_some() {
            self.is_selected(ix)
        } else {
            self.target
                .as_ref()
                .is_some_and(|target| target.contains(&line))
        };
        let width = self.lines.len().to_string().len();
        // Always takes its space, so text doesn't shift when the button shows.
        let open_slot = div()
            .flex()
            .flex_none()
            .items_center()
            .w(rems(1.125))
            .mr_1()
            .when(self.hovered == Some(ix), |slot| {
                slot.child(
                    icon_button(
                        ("open-line-in-zed", ix),
                        Icon::ExternalLink,
                        theme.text_muted,
                        &theme,
                    )
                    .debug_selector(move || format!("open-line-in-zed-{ix}"))
                    .tooltip(Tooltip::text(format!("Open in Zed at line {line}")))
                    // Clicking it doesn't select the line.
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.emit(OpenInEditor {
                            path: this.path.clone(),
                            line: Some(line),
                        })
                    })),
                )
            });
        div()
            .id(("file-line", ix))
            .debug_selector(move || format!("file-line-{ix}"))
            .flex()
            .items_center()
            .w_full()
            .h(LINE_HEIGHT)
            .px_2()
            .whitespace_nowrap()
            .when(highlighted, |row| row.bg(rgb(theme.selection)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    this.select_line(ix, event.modifiers.shift, window, cx)
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                this.drag_selection(ix, event, cx)
            }))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.hovered = Some(ix);
                } else if this.hovered == Some(ix) {
                    this.hovered = None;
                }
                cx.notify();
            }))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{:>width$}", ix + 1)),
            )
            .child(open_slot)
            // Tabs have no fixed width in gpui text; expand them so indentation lines up.
            .child(self.lines[ix].replace('\t', "    "))
            .into_any_element()
    }

    fn render_block(&self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let dir = self.path.parent().unwrap_or(Path::new(""));
        let view = cx.entity().downgrade();
        let open_file: markdown_view::OpenFile = Rc::new(move |path, _, _, cx| {
            let _ = view.update(cx, |_, cx| cx.emit(PickFile(path)));
        });
        markdown_view::render_block(ix, &self.blocks[ix], dir, &open_file, None, &Theme::get(cx))
    }
}

/// New task's summary for lines `lines` (1-based) of `path`: the text as in the file, so its
/// first line titles the task, then where it's from, which the lead can read.
pub fn task_summary(path: &Path, lines: &RangeInclusive<u32>, code: &[String]) -> String {
    let at = if lines.start() == lines.end() {
        lines.start().to_string()
    } else {
        format!("{}-{}", lines.start(), lines.end())
    };
    format!("{}\n\nFrom {}:{at}", code.join("\n"), path.display())
}

fn is_markdown(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
}

/// Lines of a file for an agent: `path:first-last`, then the code in a block tagged with the
/// file's extension.
pub fn lines_message(path: &str, lines: &RangeInclusive<u32>, code: &[String]) -> String {
    let (first, last) = (lines.start(), lines.end());
    let at = if first == last {
        format!("{path}:{first}")
    } else {
        format!("{path}:{first}-{last}")
    };
    // Only a plain extension: the file name is untrusted and ends up on the fence line.
    let info = Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .filter(|ext| ext.chars().all(|ch| ch.is_ascii_alphanumeric()))
        .unwrap_or("");
    let code: Vec<&str> = code.iter().map(String::as_str).collect();
    format!("{at}\n{}", review::fenced(info, &code))
}

/// Why Zed couldn't open a file.
#[derive(Debug, PartialEq)]
pub enum ZedError {
    // No `zed` command on PATH.
    NotFound,
    Failed(String),
}

/// Opens `path` at `line` with the `zed` command and waits for it to hand over to Zed.
/// Blocking; run it in the background.
pub fn open_in_zed(path: &Path, line: Option<u32>) -> Result<(), ZedError> {
    if crate::IN_TESTS {
        return Err(ZedError::NotFound);
    }
    let path_var = std::env::var_os("PATH").unwrap_or_default();
    let zed = crate::paths::find_on_path("zed", &path_var).ok_or(ZedError::NotFound)?;
    let mut target = path.as_os_str().to_owned();
    if let Some(line) = line {
        target.push(format!(":{line}"));
    }
    // Separate args, no shell: the path can't be read as anything but a path.
    let output = Command::new(zed)
        .arg(target)
        .output()
        .map_err(|err| ZedError::Failed(format!("Failed to run Zed: {err}")))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(ZedError::Failed(format!("Zed failed: {}", stderr.trim())))
    }
}

/// The file's lines; an error for big, binary or unreadable files.
fn read_lines(path: &Path) -> Result<Vec<String>, String> {
    let size = std::fs::metadata(path)
        .map_err(|err| err.to_string())?
        .len();
    if size > MAX_FILE_SIZE {
        return Err(format!("File too large to preview ({} KB)", size / 1024));
    }
    let bytes = std::fs::read(path).map_err(|err| err.to_string())?;
    if bytes.contains(&0) {
        return Err("Binary file".to_string());
    }
    Ok(String::from_utf8_lossy(&bytes)
        .lines()
        .map(str::to_string)
        .collect())
}

impl EventEmitter<OpenInEditor> for FileView {}
impl EventEmitter<PickFile> for FileView {}
impl EventEmitter<SendLines> for FileView {}
impl EventEmitter<NewTaskFrom> for FileView {}

impl Focusable for FileView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let message = |text: String, color: u32| {
            div()
                .p_2()
                .text_color(rgb(color))
                .child(text)
                .into_any_element()
        };
        let body = if let Some(error) = &self.error {
            message(error.clone(), theme.error)
        } else if self.path.as_os_str().is_empty() {
            message(
                "No file open. Press ⌘O to find one.".into(),
                theme.text_muted,
            )
        } else if self.lines.is_empty() {
            let text = if self.loading {
                "Loading…"
            } else {
                "Empty file"
            };
            message(text.to_string(), theme.text_muted)
        } else if self.previewing() {
            // Blocks have different heights, so a `list` (measured as it scrolls) draws them.
            div()
                .debug_selector(|| "markdown-preview".into())
                .size_full()
                .child(
                    list(
                        self.markdown_list.clone(),
                        cx.processor(|this, ix: usize, _window, cx| this.render_block(ix, cx)),
                    )
                    .size_full()
                    .py_2(),
                )
                .into_any_element()
        } else {
            // Rows are built on demand, so only visible lines are rendered.
            uniform_list(
                "file-lines",
                self.lines.len(),
                cx.processor(|this, range: Range<usize>, _window, cx| {
                    range.map(|ix| this.render_line(ix, cx)).collect()
                }),
            )
            .size_full()
            .track_scroll(self.scroll.clone())
            // Long lines scroll sideways instead of being cut off at the panel edge.
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .with_width_from_item(Some(self.widest))
            .into_any_element()
        };
        let top_bar = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_end()
            .h(rems(1.75))
            .px_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                icon_button("find-file", Icon::Search, theme.text_muted, &theme)
                    .debug_selector(|| "find-file".into())
                    .tooltip(Tooltip::text("Find file (⌘O)"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        let dir = this.finder_dir();
                        this.open_finder(dir, window, cx);
                    })),
            )
            .when(self.is_markdown(), |bar| {
                let (which, tip) = if self.preview {
                    (Icon::Code, "Show source")
                } else {
                    (Icon::Preview, "Preview Markdown")
                };
                bar.child(
                    icon_button("toggle-markdown", which, theme.text_muted, &theme)
                        .debug_selector(|| "toggle-markdown".into())
                        .tooltip(Tooltip::text(tip))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx))),
                )
            })
            .when(!self.path.as_os_str().is_empty(), |bar| {
                bar.child(
                    icon_button("open-in-zed", Icon::ExternalLink, theme.text_muted, &theme)
                        .debug_selector(|| "open-in-zed".into())
                        .tooltip(Tooltip::text("Open in Zed"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            cx.emit(OpenInEditor {
                                path: this.path.clone(),
                                line: this.target.as_ref().map(|target| *target.start()),
                            })
                        })),
                )
            });
        div()
            .debug_selector(|| "file-view".into())
            .track_focus(&self.focus_handle)
            .key_context("FileView")
            .on_action(cx.listener(Self::copy_selection))
            .on_action(cx.listener(Self::send_selection))
            .on_action(cx.listener(Self::new_task_from_selection))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" && this.selection.take().is_some() {
                    this.actions_at = None;
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    if !std::mem::take(&mut this.selecting) || this.selection.is_none() {
                        return;
                    }
                    if std::mem::take(&mut this.deselect)
                        && this.selection.is_some_and(|(anchor, head)| anchor == head)
                    {
                        this.selection = None;
                    } else {
                        // A finished click, drag or shift-click: offer send / copy there.
                        this.actions_at = Some(event.position);
                    }
                    cx.notify();
                }),
            )
            .children(self.render_selection_popup(window, cx))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(top_bar)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    // The buttons are placed in the window, so they'd float away from the lines.
                    .on_scroll_wheel(cx.listener(|this, _, _, cx| {
                        if this.actions_at.take().is_some() {
                            cx.notify();
                        }
                    }))
                    .child(body)
                    .when_some(self.finder.clone(), |this, finder| {
                        this.child(
                            div()
                                .absolute()
                                .top_0()
                                .left_0()
                                .right_0()
                                .p_2()
                                .child(finder),
                        )
                    }),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_summary_is_the_lines_then_where_they_are_from() {
        let path = Path::new("/r/docs/BACKLOG.md");
        let one = task_summary(path, &(5..=5), &["- Fix login".into()]);
        assert_eq!(one, "- Fix login\n\nFrom /r/docs/BACKLOG.md:5");
        let two = task_summary(path, &(5..=6), &["a".into(), "b".into()]);
        assert_eq!(two, "a\nb\n\nFrom /r/docs/BACKLOG.md:5-6");
    }

    #[test]
    fn reads_text_and_refuses_binary_files() {
        let dir = std::env::temp_dir().join(format!("plex-file-view-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), "one\r\ntwo\n").unwrap();
        std::fs::write(dir.join("b.bin"), [1, 0, 2]).unwrap();
        assert_eq!(
            read_lines(&dir.join("a.txt")),
            Ok(vec!["one".into(), "two".into()])
        );
        assert_eq!(read_lines(&dir.join("b.bin")), Err("Binary file".into()));
        assert!(read_lines(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
