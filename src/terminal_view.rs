use std::cell::Cell;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::path::PathBuf;
use std::rc::Rc;

use alacritty_terminal::event::WindowSize;
use alacritty_terminal::index::Side;
use alacritty_terminal::selection::SelectionType;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor};
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, Font, FontStyle, FontWeight, Hsla, KeyDownEvent, Keystroke, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, Rems, ScrollWheelEvent, Size,
    StyledText, Task, TextRun, UnderlineStyle, Window, actions, anchored, canvas, deferred, div,
    font, point, prelude::*, px, rems, rgb, size,
};

use crate::FONT_FAMILY;
use crate::icon::{Icon, icon_button};
use crate::link;
use crate::panel::{NewTaskFrom, NewTaskFromSelection};
use crate::terminal::Terminal;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

actions!(terminal, [Paste, Copy]);

/// A click on a file path in the output: show the file, at `lines` (1-based) if given.
pub struct OpenFile {
    pub path: PathBuf,
    pub lines: Option<RangeInclusive<u32>>,
}

/// A click on one of the workspace's task ids in the output: show that task.
pub struct OpenTask(pub String);

/// The workspace's task ids now, asked for as the output is drawn so they're never stale.
pub type TaskIds = Rc<dyn Fn(&App) -> Vec<String>>;

/// A path or task id under the pointer, underlined.
struct HoveredLink {
    row: usize,
    cols: Range<usize>,
    // As written in the output, to tell whether the text under it changed since.
    text: String,
    target: LinkTarget,
}

enum LinkTarget {
    // The file the path resolved to.
    File {
        path: PathBuf,
        lines: Option<RangeInclusive<u32>>,
    },
    Task(String),
}

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
const PADDING: Rems = Rems(0.5);

// Resolved paths kept before the cache starts over.
const MAX_RESOLVED: usize = 2000;

/// Renders a `Terminal` and forwards keyboard, paste and scroll input to it.
pub struct TerminalView {
    terminal: Entity<Terminal>,
    focus_handle: FocusHandle,
    // Sub-line scroll amount left over from trackpad deltas.
    scroll_remainder: Pixels,
    // Grid origin and cell size from the last layout, to map the pointer to a cell.
    grid: Rc<Cell<(Point<Pixels>, Size<Pixels>)>>,
    // A left-button drag that started in the grid is extending the selection.
    selecting: bool,
    // Where the pointer let go of a finished selection; its copy / new task buttons show there.
    actions_at: Option<Point<Pixels>>,
    // The left button went down on the underlined link; opens it on release without a drag.
    click_on_link: bool,
    link: Option<HoveredLink>,
    // Row and columns of the path being resolved (file lookup in the background), and the task.
    pending_link: Option<(usize, Range<usize>)>,
    link_check: Task<()>,
    // Paths shown on screen and the file each resolved to (`None`: not a file), relative to
    // `resolved_cwd`; looked up in the background so every path to a file can be styled.
    resolved: HashMap<String, Option<PathBuf>>,
    resolved_cwd: Option<PathBuf>,
    resolving: Option<Task<()>>,
    // Paths and task ids styled as links in the last render: row, columns, text as written.
    links: Vec<(usize, Range<usize>, String)>,
    task_ids: Option<TaskIds>,
}

impl TerminalView {
    pub fn new(terminal: Entity<Terminal>, cx: &mut Context<Self>) -> Self {
        cx.observe(&terminal, |_, _, cx| cx.notify()).detach();
        Self {
            terminal,
            focus_handle: cx.focus_handle(),
            scroll_remainder: px(0.),
            grid: Rc::new(Cell::new((Point::default(), size(px(8.), px(18.))))),
            selecting: false,
            actions_at: None,
            click_on_link: false,
            link: None,
            pending_link: None,
            link_check: Task::ready(()),
            resolved: HashMap::new(),
            resolved_cwd: None,
            resolving: None,
            links: Vec::new(),
            task_ids: None,
        }
    }

    /// Makes the workspace's task ids in the output links that open their task.
    pub fn set_task_ids(&mut self, task_ids: TaskIds) {
        self.task_ids = Some(task_ids);
    }

    fn task_ids(&self, cx: &App) -> Vec<String> {
        self.task_ids.as_ref().map_or(Vec::new(), |ids| ids(cx))
    }

    pub fn terminal(&self) -> &Entity<Terminal> {
        &self.terminal
    }

    /// Whether the copy / new task buttons for the selection are showing.
    pub fn selection_actions_shown(&self, cx: &App) -> bool {
        self.actions_at.is_some() && self.terminal.read(cx).term.lock().selection.is_some()
    }

    /// File of the path underlined under the pointer.
    pub fn hovered_link(&self) -> Option<&std::path::Path> {
        match &self.link.as_ref()?.target {
            LinkTarget::File { path, .. } => Some(path.as_path()),
            LinkTarget::Task(_) => None,
        }
    }

    /// Task id underlined under the pointer.
    pub fn hovered_task(&self) -> Option<&str> {
        match &self.link.as_ref()?.target {
            LinkTarget::Task(id) => Some(id.as_str()),
            LinkTarget::File { .. } => None,
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let mode = *self.terminal.read(cx).term.lock().mode();
        if let Some(bytes) = keystroke_to_bytes(&event.keystroke, mode) {
            self.actions_at = None;
            self.terminal
                .update(cx, |terminal, _| terminal.write(bytes));
            cx.stop_propagation();
        }
    }

    /// Visible cell (column, row) under `position`, and which half of the cell it's on.
    fn cell_at(&self, position: Point<Pixels>) -> (usize, usize, Side) {
        let (origin, cell) = self.grid.get();
        let position = position - origin;
        let x = (position.x / cell.width).max(0.);
        let row = (position.y / cell.height).max(0.) as usize;
        let side = if x.fract() < 0.5 {
            Side::Left
        } else {
            Side::Right
        };
        (x as usize, row, side)
    }

    /// Underlines the task id under `position`, or the path there once it resolved to a file,
    /// and opens it when `open` (a click on it). Clears the link otherwise.
    fn update_link(&mut self, position: Point<Pixels>, open: bool, cx: &mut Context<Self>) {
        let (col, row, _) = self.cell_at(position);
        let ids = self.task_ids(cx);
        let terminal = self.terminal.read(cx);
        let chars = terminal.row_chars(row);
        let task = (link::find_ids(&chars, &ids).into_iter()).find(|(cols, _)| cols.contains(&col));
        if let Some((cols, id)) = task {
            if open {
                cx.emit(OpenTask(id.clone()));
            }
            self.pending_link = None;
            self.link_check = Task::ready(());
            self.link = Some(HoveredLink {
                row,
                cols,
                text: id.clone(),
                target: LinkTarget::Task(id),
            });
            cx.notify();
            return;
        }
        let Some(found) = link::find_path(&chars, col) else {
            self.clear_link(cx);
            return;
        };
        // Already resolved, and the output there hasn't changed since.
        if let Some(link) = &self.link
            && link.row == row
            && link.cols == found.cols
            && link.text == found.path
            && let LinkTarget::File { path, lines } = &link.target
        {
            if open {
                cx.emit(OpenFile {
                    path: path.clone(),
                    lines: lines.clone(),
                });
            }
            return;
        }
        let candidate = (row, found.cols.clone());
        if !open && self.pending_link.as_ref() == Some(&candidate) {
            return;
        }
        // Relative paths are relative to where the shell (or the agent in it) is.
        let cwd = terminal.current_dir();
        self.link = None;
        self.pending_link = Some(candidate);
        cx.notify();
        let text = found.path.clone();
        let resolve = cx.background_spawn(async move { link::resolve(&text, cwd.as_deref()) });
        // Replacing the task cancels the lookup for the previous candidate.
        self.link_check = cx.spawn(async move |this, cx| {
            let path = resolve.await;
            let _ = this.update(cx, |this, cx| {
                this.pending_link = None;
                // Not a file: nothing to underline or open.
                let Some(path) = path else {
                    return;
                };
                if open {
                    cx.emit(OpenFile {
                        path: path.clone(),
                        lines: found.lines.clone(),
                    });
                }
                this.link = Some(HoveredLink {
                    row,
                    cols: found.cols,
                    text: found.path,
                    target: LinkTarget::File {
                        path,
                        lines: found.lines,
                    },
                });
                cx.notify();
            });
        });
    }

    /// Paths and task ids styled as links in the last render, as written.
    pub fn links(&self) -> Vec<&str> {
        self.links
            .iter()
            .map(|(_, _, path)| path.as_str())
            .collect()
    }

    /// Task ids on screen, and paths that resolved to a file; looks up new paths in the
    /// background.
    fn update_links(&mut self, cx: &mut Context<Self>) {
        let ids = self.task_ids(cx);
        let rows = self.terminal.read(cx).visible_rows();
        let mut links = Vec::new();
        let mut unknown = Vec::new();
        for (row, text) in rows.iter().enumerate() {
            for (cols, id) in link::find_ids(text, &ids) {
                links.push((row, cols, id));
            }
            for found in link::find_paths(text) {
                match self.resolved.get(&found.path) {
                    Some(Some(_)) => links.push((row, found.cols, found.path)),
                    Some(None) => {}
                    None => unknown.push(found.path),
                }
            }
        }
        self.links = links;
        if unknown.is_empty() || self.resolving.is_some() {
            return;
        }
        unknown.sort();
        unknown.dedup();
        // Relative paths mean something else after a `cd`.
        let cwd = self.terminal.read(cx).current_dir();
        if cwd != self.resolved_cwd || self.resolved.len() > MAX_RESOLVED {
            self.resolved.clear();
            self.resolved_cwd = cwd.clone();
        }
        let lookup = cx.background_spawn(async move {
            unknown
                .into_iter()
                .map(|path| {
                    let file = link::resolve(&path, cwd.as_deref());
                    (path, file)
                })
                .collect::<Vec<_>>()
        });
        self.resolving = Some(cx.spawn(async move |this, cx| {
            let found = lookup.await;
            let _ = this.update(cx, |this, cx| {
                this.resolving = None;
                this.resolved.extend(found);
                cx.notify();
            });
        }));
    }

    fn clear_link(&mut self, cx: &mut Context<Self>) {
        self.pending_link = None;
        self.link_check = Task::ready(());
        if self.link.take().is_some() {
            cx.notify();
        }
    }

    // Selection works even when the app tracks the mouse, since clicks aren't reported to
    // apps yet (only the wheel is). A click on a file path opens it on release, unless it was a
    // drag (selecting); ⌘-click opens it right away.
    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_handle.focus(window);
        self.actions_at = None;
        if event.modifiers.platform {
            self.update_link(event.position, true, cx);
            return;
        }
        let (col, row, _) = self.cell_at(event.position);
        self.click_on_link = event.click_count == 1
            && self
                .link
                .as_ref()
                .is_some_and(|link| link.row == row && link.cols.contains(&col));
        let ty = match event.click_count {
            2 => SelectionType::Semantic,
            3.. => SelectionType::Lines,
            _ => SelectionType::Simple,
        };
        let (col, row, side) = self.cell_at(event.position);
        self.terminal.update(cx, |terminal, _| {
            terminal.start_selection(ty, col, row, side)
        });
        self.selecting = true;
        cx.notify();
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.selecting || event.pressed_button != Some(MouseButton::Left) {
            self.update_link(event.position, false, cx);
            return;
        }
        let (col, row, side) = self.cell_at(event.position);
        self.terminal
            .update(cx, |terminal, _| terminal.update_selection(col, row, side));
        cx.notify();
    }

    fn copy(&mut self, _: &Copy, _window: &mut Window, cx: &mut Context<Self>) {
        // Without a selection ⌘C does nothing (ctrl-c is what interrupts the app).
        if let Some(text) = self.terminal.read(cx).selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn new_task_from_selection(
        &mut self,
        _: &NewTaskFromSelection,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text) = self.terminal.read(cx).selection_text() {
            self.actions_at = None;
            cx.emit(NewTaskFrom(text));
            cx.notify();
        }
    }

    /// Copy and new task buttons next to where the selection ended.
    fn render_selection_popup(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.selection_actions_shown(cx) {
            return None;
        }
        let theme = Theme::get(cx);
        // Right of the pointer, centered on the line, so it doesn't cover what was selected.
        let offset = point(rems(0.75), -LINE_HEIGHT / 2. - rems(0.1875));
        let position = self.actions_at? + offset.map(|r| r.to_pixels(window.rem_size()));
        Some(
            deferred(
                anchored().position(position).child(
                    div()
                        .debug_selector(|| "terminal-selection-actions".into())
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
                            icon_button("terminal-selection-task", Icon::Task, theme.text, &theme)
                                .debug_selector(|| "terminal-selection-task".into())
                                .tooltip(Tooltip::text("New task from selection (⌘⇧T)"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.new_task_from_selection(&NewTaskFromSelection, window, cx)
                                })),
                        )
                        .child(
                            icon_button("terminal-selection-copy", Icon::Copy, theme.text, &theme)
                                .debug_selector(|| "terminal-selection-copy".into())
                                .tooltip(Tooltip::text("Copy (⌘C)"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.copy(&Copy, window, cx);
                                    this.actions_at = None;
                                    cx.notify();
                                })),
                        ),
                ),
            )
            .into_any_element(),
        )
    }

    fn paste(&mut self, _: &Paste, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        self.terminal
            .update(cx, |terminal, _| terminal.paste(&text));
    }

    /// Pastes the paths of files dropped from Finder, shell-escaped, like other terminals do.
    /// Claude Code recognizes pasted image paths and attaches the images.
    pub fn drop_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        let text: String = paths
            .iter()
            .filter_map(|path| escape_path(path))
            .map(|path| path + " ")
            .collect();
        if !text.is_empty() {
            self.terminal
                .update(cx, |terminal, _| terminal.paste(&text));
        }
    }

    fn on_scroll(
        &mut self,
        event: &ScrollWheelEvent,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let line_height = self.grid.get().1.height;
        self.scroll_remainder += event.delta.pixel_delta(line_height).y;
        let lines = (self.scroll_remainder / line_height) as i32;
        if lines == 0 {
            return;
        }
        // Its row would point at other text now.
        self.clear_link(cx);
        self.actions_at = None;
        self.scroll_remainder -= line_height * lines as f32;

        let (col, row, _) = self.cell_at(event.position);
        let mode = *self.terminal.read(cx).term.lock().mode();
        self.terminal.update(cx, |terminal, _| {
            match scroll_to_bytes(lines, mode, col, row) {
                // Full-screen apps (Claude Code, vim, less) scroll their own content.
                Some(bytes) => terminal.write(bytes),
                None => terminal.scroll(lines),
            }
        });
        cx.notify();
    }
}

impl EventEmitter<OpenFile> for TerminalView {}
impl EventEmitter<OpenTask> for TerminalView {}
impl EventEmitter<NewTaskFrom> for TerminalView {}

impl Focusable for TerminalView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let base_font = font(FONT_FAMILY);
        let font_id = window.text_system().resolve_font(&base_font);
        // In pixels at the current zoom, to measure the grid.
        let font_size = FONT_SIZE.to_pixels(window.rem_size());
        let line_height = LINE_HEIGHT.to_pixels(window.rem_size());
        let cell_width = window
            .text_system()
            .advance(font_id, font_size, 'm')
            .map(|size| size.width)
            .unwrap_or(font_size * 0.6);
        let focused = self.focus_handle.is_focused(window);

        self.update_links(cx);
        let popup = self.render_selection_popup(window, cx);
        let terminal = self.terminal.read(cx);
        let hovered = self.link.as_ref().map(|link| (link.row, link.cols.clone()));
        let rows = build_rows(terminal, &base_font, focused, &self.links, hovered, &theme);
        let exited = terminal.exited;

        let terminal = self.terminal.clone();
        let grid = self.grid.clone();
        let resize = canvas(
            move |bounds, _window, cx| {
                grid.set((bounds.origin, size(cell_width, line_height)));
                let cols = (bounds.size.width / cell_width).floor().max(1.) as u16;
                let lines = (bounds.size.height / line_height).floor().max(1.) as u16;
                terminal.update(cx, |terminal, _| {
                    terminal.resize(WindowSize {
                        num_lines: lines,
                        num_cols: cols,
                        cell_width: f32::from(cell_width) as u16,
                        cell_height: f32::from(line_height) as u16,
                    })
                });
            },
            |_, _, _, _| {},
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full();

        div()
            .id("terminal")
            .debug_selector(|| "terminal".into())
            .track_focus(&self.focus_handle)
            .when(self.link.is_some(), |this| this.cursor_pointer())
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                if !hovered {
                    this.clear_link(cx);
                }
            }))
            .key_context("Terminal")
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::new_task_from_selection))
            .on_key_down(cx.listener(Self::on_key_down))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_drop(cx.listener(|this, paths: &ExternalPaths, window, cx| {
                this.drop_paths(paths.paths(), cx);
                // Ready to type the question about the dropped file.
                this.focus_handle.focus(window);
            }))
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(rgb(theme.hover)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _, cx| {
                    let selected = this.terminal.read(cx).selection_text().is_some();
                    if std::mem::take(&mut this.selecting) && selected {
                        this.actions_at = Some(event.position);
                        cx.notify();
                    }
                    // Dragging selected text, which wins over the link.
                    let clicked = std::mem::take(&mut this.click_on_link) && !selected;
                    if clicked {
                        this.update_link(event.position, true, cx);
                    }
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.selecting = false;
                    this.click_on_link = false;
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .p(PADDING)
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(font_size)
            .line_height(line_height)
            .child(
                div()
                    .relative()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .children(rows.into_iter().map(|row| div().h(line_height).child(row)))
                    .child(resize),
            )
            .children(popup)
            .when(exited, |this| {
                this.child(
                    div()
                        .text_color(rgb(theme.ansi[8]))
                        .child("[process exited]"),
                )
            })
    }
}

/// Converts the visible screen into one styled text line per row; `links` and the `hovered`
/// link (row, columns) are drawn as links.
fn build_rows(
    terminal: &Terminal,
    base_font: &Font,
    focused: bool,
    links: &[(usize, Range<usize>, String)],
    hovered: Option<(usize, Range<usize>)>,
    theme: &Theme,
) -> Vec<StyledText> {
    let term = terminal.term.lock();
    let content = term.renderable_content();
    let colors = content.colors;
    let display_offset = content.display_offset as i32;
    let cursor = content.cursor;
    let selection = content.selection;
    let show_cursor = cursor.shape != CursorShape::Hidden && !terminal.exited;

    let mut rows: Vec<(String, Vec<TextRun>)> = Vec::new();
    for cell in content.display_iter {
        // Wide chars occupy two cells; the second one is a placeholder.
        if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let row = (cell.point.line.0 + display_offset) as usize;
        if rows.len() <= row {
            rows.resize_with(row + 1, Default::default);
        }

        let mut fg = to_hsla(cell.fg, colors, theme);
        let mut bg = to_hsla(cell.bg, colors, theme);
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if cell.flags.contains(Flags::DIM) {
            fg.a *= 0.66;
        }
        let col = cell.point.column.0;
        let is_hovered = hovered
            .as_ref()
            .is_some_and(|(link_row, cols)| *link_row == row && cols.contains(&col));
        let in_link = is_hovered
            || links
                .iter()
                .any(|(link_row, cols, _)| *link_row == row && cols.contains(&col));
        if in_link {
            fg = rgb(if is_hovered {
                theme.accent_hover
            } else {
                theme.accent
            })
            .into();
        }
        if selection.is_some_and(|selection| selection.contains(cell.point)) {
            bg = rgb(theme.selection).into();
        }
        if show_cursor && cell.point == cursor.point {
            if focused {
                fg = rgb(theme.background).into();
                bg = rgb(theme.terminal_cursor).into();
            } else {
                bg = rgb(theme.ansi[8]).into();
            }
        }
        // Default background is painted by the container; skip it per cell.
        let background = (bg != Hsla::from(rgb(theme.background))).then_some(bg);

        let mut run_font = base_font.clone();
        if cell.flags.contains(Flags::BOLD) {
            run_font.weight = FontWeight::BOLD;
        }
        if cell.flags.contains(Flags::ITALIC) {
            run_font.style = FontStyle::Italic;
        }
        let underline =
            (cell.flags.contains(Flags::UNDERLINE) || in_link).then(|| UnderlineStyle {
                thickness: px(1.),
                color: Some(fg),
                wavy: false,
            });

        let (text, runs) = &mut rows[row];
        let start = text.len();
        text.push(cell.c);
        if let Some(zero_width) = cell.zerowidth() {
            text.extend(zero_width);
        }
        let len = text.len() - start;

        // Merge with the previous run when the style is identical to keep layout cheap.
        match runs.last_mut() {
            Some(last)
                if last.font == run_font
                    && last.color == fg
                    && last.background_color == background
                    && last.underline == underline =>
            {
                last.len += len;
            }
            _ => runs.push(TextRun {
                len,
                font: run_font,
                color: fg,
                background_color: background,
                underline,
                strikethrough: None,
            }),
        }
    }

    rows.into_iter()
        .map(|(text, runs)| StyledText::new(text).with_runs(runs))
        .collect()
}

fn to_hsla(color: Color, colors: &Colors, theme: &Theme) -> Hsla {
    let index = match color {
        Color::Spec(c) => return rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into(),
        Color::Named(name) => name as usize,
        Color::Indexed(index) => index as usize,
    };
    // Colors set by programs at runtime (OSC 4/10/11) override the defaults.
    if let Some(c) = colors[index] {
        return rgb(u32::from_be_bytes([0, c.r, c.g, c.b])).into();
    }
    rgb(default_color(index, theme)).into()
}

fn default_color(index: usize, theme: &Theme) -> u32 {
    match index {
        0..16 => theme.ansi[index],
        // 6x6x6 color cube.
        16..232 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (v * 40 + 55) as u32 };
            (level(i / 36) << 16) | (level((i / 6) % 6) << 8) | level(i % 6)
        }
        // Grayscale ramp.
        232..256 => {
            let v = ((index - 232) * 10 + 8) as u32;
            (v << 16) | (v << 8) | v
        }
        i if i == NamedColor::Background as usize => theme.background,
        i if i == NamedColor::Cursor as usize => theme.terminal_cursor,
        // Dim variants map onto the normal palette; DIM flag already lowers alpha.
        i if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&i) => {
            theme.ansi[i - NamedColor::DimBlack as usize]
        }
        _ => theme.text,
    }
}

/// A path as shell input; see `shell_word`.
fn escape_path(path: &std::path::Path) -> Option<String> {
    crate::paths::shell_word(path.to_str()?)
}

/// What a wheel scroll of `lines` (positive = up) at grid cell (`col`, `row`) sends to the app,
/// or `None` to scroll our own scrollback instead. Same rules as xterm/alacritty.
pub fn scroll_to_bytes(lines: i32, mode: TermMode, col: usize, row: usize) -> Option<Vec<u8>> {
    let count = lines.unsigned_abs() as usize;
    if mode.intersects(TermMode::MOUSE_MODE) {
        // The app tracks the mouse: report wheel buttons (64 = up, 65 = down), 1-based cells.
        let button = if lines > 0 { 64 } else { 65 };
        let report = if mode.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{button};{};{}M", col + 1, row + 1).into_bytes()
        } else {
            // Legacy encoding packs each value into one byte offset by 32; it can't express
            // cells past 223, so skip rather than send garbage.
            let encode = |value: usize| u8::try_from(32 + value).ok();
            let (Some(b), Some(x), Some(y)) = (encode(button), encode(col + 1), encode(row + 1))
            else {
                return Some(Vec::new());
            };
            vec![0x1b, b'[', b'M', b, x, y]
        };
        return Some(report.repeat(count));
    }
    if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
        // Alternate screen has no scrollback; apps expect the wheel as arrow keys.
        let app_cursor = mode.contains(TermMode::APP_CURSOR);
        let arrow = match (lines > 0, app_cursor) {
            (true, false) => "\x1b[A",
            (true, true) => "\x1bOA",
            (false, false) => "\x1b[B",
            (false, true) => "\x1bOB",
        };
        return Some(arrow.repeat(count).into_bytes());
    }
    None
}

/// Maps a key press to the bytes a terminal sends for it, or `None` to let the app handle it.
pub fn keystroke_to_bytes(keystroke: &Keystroke, mode: TermMode) -> Option<Vec<u8>> {
    let modifiers = &keystroke.modifiers;
    let key = keystroke.key.as_str();
    // macOS line editing, as iTerm2's "Natural Text Editing" preset sends it: readline keys
    // that shells and Claude Code understand. (Alt+arrow used to send ESC + the arrow, i.e.
    // ESC ESC [D, which Claude Code read as Esc Esc and cleared the input.)
    let word_modifier = modifiers.alt || modifiers.control;
    let editing = match key {
        "left" if modifiers.platform => Some("\x01"),
        "right" if modifiers.platform => Some("\x05"),
        "backspace" if modifiers.platform => Some("\x15"),
        "left" if word_modifier => Some("\x1bb"),
        "right" if word_modifier => Some("\x1bf"),
        "backspace" if modifiers.alt => Some("\x17"),
        "delete" if modifiers.alt => Some("\x1bd"),
        _ => None,
    };
    if let Some(seq) = editing {
        return Some(seq.as_bytes().to_vec());
    }
    // Other cmd shortcuts belong to the app (copy/paste/quit), not the shell.
    if modifiers.platform {
        return None;
    }

    // Other modified cursor keys (e.g. shift-up, alt-down) in xterm's form, CSI 1;<mod><key>,
    // so the modifier isn't lost or turned into a stray ESC.
    let cursor_key = match key {
        "up" => Some('A'),
        "down" => Some('B'),
        "right" => Some('C'),
        "left" => Some('D'),
        "home" => Some('H'),
        "end" => Some('F'),
        _ => None,
    };
    if let Some(code) = cursor_key
        && (modifiers.shift || modifiers.alt || modifiers.control)
    {
        let param = 1
            + u8::from(modifiers.shift)
            + 2 * u8::from(modifiers.alt)
            + 4 * u8::from(modifiers.control);
        return Some(format!("\x1b[1;{param}{code}").into_bytes());
    }

    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let special = match key {
        // ESC+CR (meta-enter): Claude Code inserts a newline instead of submitting; it's what
        // its `/terminal-setup` makes other terminals send. Shells treat it like alt-enter.
        "enter" if modifiers.shift => Some("\x1b\r"),
        "enter" => Some("\r"),
        "backspace" => Some("\x7f"),
        "tab" if modifiers.shift => Some("\x1b[Z"),
        "tab" => Some("\t"),
        "escape" => Some("\x1b"),
        "up" => Some(if app_cursor { "\x1bOA" } else { "\x1b[A" }),
        "down" => Some(if app_cursor { "\x1bOB" } else { "\x1b[B" }),
        "right" => Some(if app_cursor { "\x1bOC" } else { "\x1b[C" }),
        "left" => Some(if app_cursor { "\x1bOD" } else { "\x1b[D" }),
        "home" => Some(if app_cursor { "\x1bOH" } else { "\x1b[H" }),
        "end" => Some(if app_cursor { "\x1bOF" } else { "\x1b[F" }),
        "pageup" => Some("\x1b[5~"),
        "pagedown" => Some("\x1b[6~"),
        "delete" => Some("\x1b[3~"),
        "insert" => Some("\x1b[2~"),
        _ => None,
    };

    let mut bytes = if let Some(seq) = special {
        seq.as_bytes().to_vec()
    } else if modifiers.control {
        // Ctrl+letter maps to ASCII control codes 1..26 (ctrl-c = 0x03, etc).
        let code = match keystroke.key.as_str() {
            "space" | "@" => 0x00,
            "[" => 0x1b,
            "\\" => 0x1c,
            "]" => 0x1d,
            key if key.len() == 1 && key.as_bytes()[0].is_ascii_lowercase() => {
                key.as_bytes()[0] & 0x1f
            }
            _ => return None,
        };
        vec![code]
    } else if let Some(text) = &keystroke.key_char {
        text.as_bytes().to_vec()
    } else if keystroke.key == "space" {
        vec![b' ']
    } else if keystroke.key.chars().count() == 1 {
        keystroke.key.as_bytes().to_vec()
    } else {
        return None;
    };

    // Alt as Meta: prefix with ESC (e.g. alt-b = word back in shells).
    if modifiers.alt && keystroke.key_char.is_none() {
        bytes.insert(0, 0x1b);
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wheel_scrolls_scrollback_on_normal_screen() {
        assert_eq!(scroll_to_bytes(3, TermMode::default(), 0, 0), None);
    }

    #[test]
    fn wheel_sends_arrows_on_alternate_screen() {
        let alt = TermMode::default() | TermMode::ALT_SCREEN;
        assert_eq!(scroll_to_bytes(2, alt, 0, 0).unwrap(), b"\x1b[A\x1b[A");
        assert_eq!(scroll_to_bytes(-1, alt, 0, 0).unwrap(), b"\x1b[B");
        let app_cursor = alt | TermMode::APP_CURSOR;
        assert_eq!(scroll_to_bytes(1, app_cursor, 0, 0).unwrap(), b"\x1bOA");
        // Apps can turn alternate scroll off (DECRST 1007).
        let no_alt_scroll = alt - TermMode::ALTERNATE_SCROLL;
        assert_eq!(scroll_to_bytes(1, no_alt_scroll, 0, 0), None);
    }

    #[test]
    fn wheel_reports_mouse_buttons_when_tracking() {
        let sgr = TermMode::MOUSE_REPORT_CLICK | TermMode::SGR_MOUSE;
        assert_eq!(scroll_to_bytes(1, sgr, 4, 9).unwrap(), b"\x1b[<64;5;10M");
        assert_eq!(
            scroll_to_bytes(-2, sgr, 0, 0).unwrap(),
            b"\x1b[<65;1;1M\x1b[<65;1;1M"
        );
        let legacy = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            scroll_to_bytes(1, legacy, 4, 9).unwrap(),
            [0x1b, b'[', b'M', 32 + 64, 32 + 5, 32 + 10]
        );
        // Beyond the legacy encoding's range nothing is sent.
        assert!(scroll_to_bytes(1, legacy, 300, 0).unwrap().is_empty());
    }

    fn bytes(key: &str, mode: TermMode) -> Option<Vec<u8>> {
        keystroke_to_bytes(&Keystroke::parse(key).unwrap(), mode)
    }

    #[test]
    fn maps_keys_to_terminal_bytes() {
        let normal = TermMode::empty();
        assert_eq!(bytes("a", normal), Some(b"a".to_vec()));
        assert_eq!(bytes("enter", normal), Some(b"\r".to_vec()));
        assert_eq!(bytes("backspace", normal), Some(b"\x7f".to_vec()));
        assert_eq!(bytes("ctrl-c", normal), Some(vec![0x03]));
        assert_eq!(bytes("up", normal), Some(b"\x1b[A".to_vec()));
        assert_eq!(bytes("up", TermMode::APP_CURSOR), Some(b"\x1bOA".to_vec()));
        assert_eq!(bytes("alt-b", normal), Some(b"\x1bb".to_vec()));
        assert_eq!(bytes("shift-tab", normal), Some(b"\x1b[Z".to_vec()));
        assert_eq!(bytes("shift-enter", normal), Some(b"\x1b\r".to_vec()));
        assert_eq!(bytes("cmd-v", normal), None);
    }

    #[test]
    fn maps_macos_line_editing_keys() {
        let normal = TermMode::empty();
        assert_eq!(bytes("cmd-left", normal), Some(vec![0x01]));
        assert_eq!(bytes("cmd-right", normal), Some(vec![0x05]));
        assert_eq!(bytes("cmd-backspace", normal), Some(vec![0x15]));
        assert_eq!(bytes("alt-left", normal), Some(b"\x1bb".to_vec()));
        assert_eq!(bytes("alt-right", normal), Some(b"\x1bf".to_vec()));
        assert_eq!(bytes("ctrl-left", normal), Some(b"\x1bb".to_vec()));
        assert_eq!(bytes("ctrl-right", normal), Some(b"\x1bf".to_vec()));
        assert_eq!(bytes("alt-backspace", normal), Some(vec![0x17]));
        assert_eq!(bytes("alt-delete", normal), Some(b"\x1bd".to_vec()));
        // Other modified cursor keys keep their modifier instead of gaining a stray ESC.
        assert_eq!(bytes("shift-up", normal), Some(b"\x1b[1;2A".to_vec()));
        assert_eq!(bytes("alt-down", normal), Some(b"\x1b[1;3B".to_vec()));
        assert_eq!(
            bytes("ctrl-shift-home", normal),
            Some(b"\x1b[1;6H".to_vec())
        );
        assert_eq!(bytes("cmd-up", normal), None);
    }

    #[test]
    fn escapes_dropped_paths_for_the_shell() {
        let escape = |path: &str| escape_path(std::path::Path::new(path));
        assert_eq!(escape("/tmp/shot.png").unwrap(), "/tmp/shot.png");
        assert_eq!(
            escape("/tmp/Screen Shot (1).png").unwrap(),
            "/tmp/Screen\\ Shot\\ \\(1\\).png"
        );
        assert_eq!(escape("/tmp/a'b$c").unwrap(), "/tmp/a\\'b\\$c");
        // Non-ASCII (e.g. the narrow space macOS puts in screenshot names) isn't special to shells.
        assert_eq!(
            escape("/tmp/10.00\u{202f}AM.png").unwrap(),
            "/tmp/10.00\u{202f}AM.png"
        );
        assert_eq!(escape("/tmp/a\nb"), None);
    }

    #[test]
    fn computes_256_color_palette() {
        let mut theme = Theme::default();
        theme.ansi[1] = 0x123456;
        let color = |index| default_color(index, &theme);
        assert_eq!(color(1), 0x123456);
        assert_eq!(color(16), 0x000000);
        assert_eq!(color(231), 0xffffff);
        assert_eq!(color(232), 0x080808);
        assert_eq!(color(NamedColor::Foreground as usize), theme.text);
        assert_eq!(color(NamedColor::Background as usize), theme.background);
    }
}
