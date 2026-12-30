//! Editable text box (gpui 0.2 has none): cursor, selection, word/line motions, clipboard, IME.
//! Adapted from gpui's `examples/input.rs`, extended to multiple lines.

use std::ops::Range;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, CursorStyle, Element, ElementId,
    ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    GlobalElementId, Hitbox, HitboxBehavior, InteractiveElement, IntoElement, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent,
    SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
    actions, div, fill, point, prelude::*, px, relative, size,
};

actions!(
    text_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteToLineStart,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        LineStart,
        LineEnd,
        TextStart,
        TextEnd,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectToLineStart,
        SelectToLineEnd,
        SelectToTextStart,
        SelectToTextEnd,
        SelectAll,
        Newline,
        InsertNewline,
        Copy,
        Cut,
        Paste,
    ]
);

use crate::theme::Theme;

const CONTEXT: &str = "TextInput";

/// Key bindings for every text box (macOS conventions).
pub fn bind_keys(cx: &mut App) {
    let ctx = Some(CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("shift-backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("alt-backspace", DeleteWordLeft, ctx),
        KeyBinding::new("cmd-backspace", DeleteToLineStart, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("alt-left", WordLeft, ctx),
        KeyBinding::new("alt-right", WordRight, ctx),
        KeyBinding::new("cmd-left", LineStart, ctx),
        KeyBinding::new("cmd-right", LineEnd, ctx),
        KeyBinding::new("home", LineStart, ctx),
        KeyBinding::new("end", LineEnd, ctx),
        KeyBinding::new("cmd-up", TextStart, ctx),
        KeyBinding::new("cmd-down", TextEnd, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
        KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
        KeyBinding::new("cmd-shift-left", SelectToLineStart, ctx),
        KeyBinding::new("cmd-shift-right", SelectToLineEnd, ctx),
        KeyBinding::new("shift-home", SelectToLineStart, ctx),
        KeyBinding::new("shift-end", SelectToLineEnd, ctx),
        KeyBinding::new("cmd-shift-up", SelectToTextStart, ctx),
        KeyBinding::new("cmd-shift-down", SelectToTextEnd, ctx),
        KeyBinding::new("cmd-a", SelectAll, ctx),
        KeyBinding::new("enter", Newline, ctx),
        KeyBinding::new("shift-enter", InsertNewline, ctx),
        KeyBinding::new("cmd-c", Copy, ctx),
        KeyBinding::new("cmd-x", Cut, ctx),
        KeyBinding::new("cmd-v", Paste, ctx),
    ]);
}

/// Emitted whenever the text is edited (not on `set_text`).
pub struct Changed;

pub struct TextInput {
    focus_handle: FocusHandle,
    text: String,
    placeholder: SharedString,
    multiline: bool,
    // Wrap long lines to the box width (otherwise they're cut off at its edge).
    wrap: bool,
    // Grows with its text up to this many lines, then scrolls.
    max_lines: Option<usize>,
    // At least this many lines tall, even empty: a text area rather than a one-line box.
    min_lines: usize,
    // A multi-line box whose Enter goes on to its owner (to send it), Shift+Enter making the
    // new line (`enter_submits`).
    enter_submits: bool,
    // Byte offsets into `text`; the cursor is at `end`, or at `start` when reversed.
    selected_range: Range<usize>,
    selection_reversed: bool,
    // Text being composed by the IME (e.g. dead keys, CJK), underlined.
    marked_range: Option<Range<usize>>,
    // A mouse drag that started in the box is extending the selection.
    selecting: bool,
    scroll_top: Pixels,
    // The cursor moved; scroll it into view on the next paint.
    autoscroll: bool,
    // Last painted layout, for mapping between positions and offsets.
    layout: Option<Layout>,
}

impl EventEmitter<Changed> for TextInput {}

impl TextInput {
    pub fn new(multiline: bool, placeholder: impl Into<SharedString>, cx: &mut App) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.into(),
            multiline,
            wrap: false,
            max_lines: None,
            min_lines: 1,
            enter_submits: false,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            selecting: false,
            scroll_top: px(0.),
            autoscroll: false,
            layout: None,
        }
    }

    pub fn wrapped(mut self, max_lines: usize) -> Self {
        self.wrap = true;
        self.max_lines = Some(max_lines);
        self
    }

    /// Leaves Enter to the box's owner (e.g. to send it): only Shift+Enter makes a new line.
    pub fn enter_submits(mut self) -> Self {
        self.enter_submits = true;
        self
    }

    /// Keeps the box `lines` tall even with less text.
    pub fn min_lines(mut self, lines: usize) -> Self {
        self.min_lines = lines;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// What it says while empty.
    pub fn set_placeholder(
        &mut self,
        placeholder: impl Into<SharedString>,
        cx: &mut Context<Self>,
    ) {
        let placeholder = placeholder.into();
        if self.placeholder != placeholder {
            self.placeholder = placeholder;
            cx.notify();
        }
    }

    /// Replaces the text, with the cursor at its end.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.text = self.clean(text);
        self.selected_range = self.text.len()..self.text.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.autoscroll = true;
        cx.notify();
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected_range.clone()
    }

    /// How far the text is scrolled up in a box capped at `max_lines`.
    pub fn scroll_top(&self) -> Pixels {
        self.scroll_top
    }

    pub fn cursor(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    /// Drops control characters a box can't show, keeping newlines when multiline.
    fn clean(&self, text: &str) -> String {
        text.chars()
            .filter(|&ch| !ch.is_control() || (self.multiline && ch == '\n'))
            .collect()
    }

    fn move_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        self.autoscroll = true;
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset;
        } else {
            self.selected_range.end = offset;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        self.autoscroll = true;
        cx.notify();
    }

    /// Replaces the selection with `new_text` (cleaned), leaving the cursor after it.
    fn insert(&mut self, new_text: &str, cx: &mut Context<Self>) {
        let range = self
            .marked_range
            .take()
            .unwrap_or(self.selected_range.clone());
        self.replace(range, &self.clean(new_text), cx);
    }

    fn replace(&mut self, range: Range<usize>, new_text: &str, cx: &mut Context<Self>) {
        self.text.replace_range(range.clone(), new_text);
        let cursor = range.start + new_text.len();
        self.move_to(cursor, cx);
        cx.emit(Changed);
    }

    /// Deletes the selection, or the text between the cursor and `offset` without one.
    fn delete_to(&mut self, offset: usize, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(offset, cx);
        }
        self.insert("", cx);
    }

    /// Offset one visual line above (-1) or below (1) the cursor; the text's start/end past
    /// the first/last line.
    fn vertical(&self, direction: f32) -> usize {
        let cursor = self.cursor();
        let Some(layout) = &self.layout else {
            return if direction < 0. { 0 } else { self.text.len() };
        };
        let position = layout.position_for(cursor);
        let y = position.y + layout.line_height * (direction + 0.5);
        if y < px(0.) {
            0
        } else if y >= layout.height() {
            self.text.len()
        } else {
            layout.index_for(point(position.x, y))
        }
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(previous_char(&self.text, self.cursor()), cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(next_char(&self.text, self.cursor()), cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.delete_to(previous_word(&self.text, self.cursor()), cx);
    }

    fn delete_to_line_start(
        &mut self,
        _: &DeleteToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.delete_to(line_start(&self.text, self.cursor()), cx);
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(previous_char(&self.text, self.cursor()), cx);
        } else {
            self.move_to(self.selected_range.start, cx);
        }
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(next_char(&self.text, self.cursor()), cx);
        } else {
            self.move_to(self.selected_range.end, cx);
        }
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(-1.), cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.vertical(1.), cx);
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(previous_word(&self.text, self.cursor()), cx);
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(next_word(&self.text, self.cursor()), cx);
    }

    fn line_start_action(&mut self, _: &LineStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(line_start(&self.text, self.cursor()), cx);
    }

    fn line_end_action(&mut self, _: &LineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(line_end(&self.text, self.cursor()), cx);
    }

    fn text_start(&mut self, _: &TextStart, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
    }

    fn text_end(&mut self, _: &TextEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.text.len(), cx);
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(previous_char(&self.text, self.cursor()), cx);
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(next_char(&self.text, self.cursor()), cx);
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(-1.), cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.vertical(1.), cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(previous_word(&self.text, self.cursor()), cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(next_word(&self.text, self.cursor()), cx);
    }

    fn select_to_line_start(
        &mut self,
        _: &SelectToLineStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(line_start(&self.text, self.cursor()), cx);
    }

    fn select_to_line_end(&mut self, _: &SelectToLineEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(line_end(&self.text, self.cursor()), cx);
    }

    fn select_to_text_start(
        &mut self,
        _: &SelectToTextStart,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_to(0, cx);
    }

    fn select_to_text_end(&mut self, _: &SelectToTextEnd, _: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.text.len(), cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, cx);
        self.select_to(self.text.len(), cx);
    }

    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline && !self.enter_submits {
            self.insert("\n", cx);
        } else {
            // Leaves enter to the panel; the typed "\n" it also carries is dropped by `clean`.
            cx.propagate();
        }
    }

    /// Shift+Enter: a new line in a multi-line box, whatever Enter does there.
    fn insert_newline(&mut self, _: &InsertNewline, _: &mut Window, cx: &mut Context<Self>) {
        if self.multiline {
            self.insert("\n", cx);
        } else {
            cx.propagate();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            let selected = self.text[self.selected_range.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(selected));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            self.copy(&Copy, window, cx);
            self.insert("", cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(pasted) = cx.read_from_clipboard().and_then(|item| item.text()) {
            // Windows line endings would otherwise leave a stray "\r" (dropped as control).
            self.insert(&pasted.replace("\r\n", "\n"), cx);
        }
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(offset) = self.index_at(event.position) else {
            return;
        };
        self.focus_handle.focus(window);
        self.selecting = true;
        if event.modifiers.shift {
            self.select_to(offset, cx);
        } else if event.click_count == 2 {
            let word = word_at(&self.text, offset);
            self.move_to(word.start, cx);
            self.select_to(word.end, cx);
        } else {
            self.move_to(offset, cx);
        }
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if self.selecting
            && event.pressed_button == Some(MouseButton::Left)
            && let Some(offset) = self.index_at(event.position)
        {
            self.select_to(offset, cx);
        }
    }

    /// Text offset at a window position; None before the first paint.
    fn index_at(&self, position: Point<Pixels>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        // An empty box shows (and lays out) the placeholder instead.
        Some(if self.text.is_empty() {
            0
        } else {
            layout.index_for(position - layout.origin)
        })
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.text.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.text[..offset].chars().map(char::len_utf16).sum()
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range.start)..self.offset_from_utf16(range.end)
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn previous_char(text: &str, offset: usize) -> usize {
    text[..offset]
        .char_indices()
        .next_back()
        .map_or(0, |(ix, _)| ix)
}

fn next_char(text: &str, offset: usize) -> usize {
    text[offset..]
        .chars()
        .next()
        .map_or(offset, |ch| offset + ch.len_utf8())
}

/// Start of the word before `offset`, skipping whitespace and punctuation first.
fn previous_word(text: &str, offset: usize) -> usize {
    let mut chars = text[..offset].char_indices().rev().peekable();
    while chars.next_if(|(_, ch)| !is_word_char(*ch)).is_some() {}
    let mut start = chars.peek().map_or(0, |(ix, _)| *ix);
    while let Some((ix, _)) = chars.next_if(|(_, ch)| is_word_char(*ch)) {
        start = ix;
    }
    start
}

/// End of the word after `offset`, skipping whitespace and punctuation first.
fn next_word(text: &str, offset: usize) -> usize {
    let mut chars = text[offset..].char_indices().peekable();
    while chars.next_if(|(_, ch)| !is_word_char(*ch)).is_some() {}
    while chars.next_if(|(_, ch)| is_word_char(*ch)).is_some() {}
    chars.peek().map_or(text.len(), |(ix, _)| offset + ix)
}

fn word_at(text: &str, offset: usize) -> Range<usize> {
    let start = text[..offset]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| is_word_char(*ch))
        .last()
        .map_or(offset, |(ix, _)| ix);
    let end = text[offset..]
        .char_indices()
        .find(|(_, ch)| !is_word_char(*ch))
        .map_or(text.len(), |(ix, _)| offset + ix);
    start..end
}

fn line_start(text: &str, offset: usize) -> usize {
    text[..offset].rfind('\n').map_or(0, |ix| ix + 1)
}

fn line_end(text: &str, offset: usize) -> usize {
    text[offset..]
        .find('\n')
        .map_or(text.len(), |ix| offset + ix)
}

/// Adds the text box's focus, key context and actions to `element`. `TextInput` renders with
/// it; a parent can use it directly to show `element(..)` itself (e.g. split over list rows).
pub fn bind<E: InteractiveElement>(
    element: E,
    input: &Entity<TextInput>,
    window: &Window,
    cx: &App,
) -> E {
    bind_with_focus(element, input, &input.read(cx).focus_handle, window)
}

// Separate from `bind` since the input can't be read while it renders itself.
fn bind_with_focus<E: InteractiveElement>(
    element: E,
    input: &Entity<TextInput>,
    focus_handle: &FocusHandle,
    window: &Window,
) -> E {
    element
        .track_focus(focus_handle)
        .key_context(CONTEXT)
        .on_action(window.listener_for(input, TextInput::backspace))
        .on_action(window.listener_for(input, TextInput::delete))
        .on_action(window.listener_for(input, TextInput::delete_word_left))
        .on_action(window.listener_for(input, TextInput::delete_to_line_start))
        .on_action(window.listener_for(input, TextInput::left))
        .on_action(window.listener_for(input, TextInput::right))
        .on_action(window.listener_for(input, TextInput::up))
        .on_action(window.listener_for(input, TextInput::down))
        .on_action(window.listener_for(input, TextInput::word_left))
        .on_action(window.listener_for(input, TextInput::word_right))
        .on_action(window.listener_for(input, TextInput::line_start_action))
        .on_action(window.listener_for(input, TextInput::line_end_action))
        .on_action(window.listener_for(input, TextInput::text_start))
        .on_action(window.listener_for(input, TextInput::text_end))
        .on_action(window.listener_for(input, TextInput::select_left))
        .on_action(window.listener_for(input, TextInput::select_right))
        .on_action(window.listener_for(input, TextInput::select_up))
        .on_action(window.listener_for(input, TextInput::select_down))
        .on_action(window.listener_for(input, TextInput::select_word_left))
        .on_action(window.listener_for(input, TextInput::select_word_right))
        .on_action(window.listener_for(input, TextInput::select_to_line_start))
        .on_action(window.listener_for(input, TextInput::select_to_line_end))
        .on_action(window.listener_for(input, TextInput::select_to_text_start))
        .on_action(window.listener_for(input, TextInput::select_to_text_end))
        .on_action(window.listener_for(input, TextInput::select_all))
        .on_action(window.listener_for(input, TextInput::newline))
        .on_action(window.listener_for(input, TextInput::insert_newline))
        .on_action(window.listener_for(input, TextInput::copy))
        .on_action(window.listener_for(input, TextInput::cut))
        .on_action(window.listener_for(input, TextInput::paste))
}

/// The text with its cursor and selection; clicks and drags in it move them.
pub fn element(input: &Entity<TextInput>) -> TextElement {
    TextElement {
        input: input.clone(),
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TextInput {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A column stretches the text to this box's width. As a block, taffy could keep a
        // max-content layout of it, where the text measures 0 wide and nothing shows.
        bind_with_focus(div(), &cx.entity(), &self.focus_handle, window)
            .w_full()
            .flex()
            .flex_col()
            .child(element(&cx.entity()))
    }
}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(range) = range_utf16 {
            self.marked_range = None;
            self.selected_range = self.range_from_utf16(&range);
        }
        self.insert(new_text, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let new_text = self.clean(new_text);
        self.text.replace_range(range.clone(), &new_text);
        self.marked_range =
            (!new_text.is_empty()).then(|| range.start..range.start + new_text.len());
        // The new selection is relative to the inserted text.
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                let utf16_start = self.offset_to_utf16(range.start);
                let selected = self
                    .range_from_utf16(&(utf16_start + selected.start..utf16_start + selected.end));
                selected.start.min(self.text.len())..selected.end.min(self.text.len())
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;
        self.autoscroll = true;
        cx.emit(Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let start = layout.origin + layout.position_for(range.start);
        Some(Bounds::new(start, size(px(1.), layout.line_height)))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let index = self.index_at(point)?;
        Some(self.offset_to_utf16(index))
    }
}

/// Shaped text: one `WrappedLine` per line of text, stacked from `origin` (in the window,
/// already moved by the scroll).
struct Layout {
    lines: Vec<WrappedLine>,
    // Byte offset in the text where each line starts.
    starts: Vec<usize>,
    line_height: Pixels,
    origin: Point<Pixels>,
}

impl Layout {
    fn rows(line: &WrappedLine) -> usize {
        line.wrap_boundaries.len() + 1
    }

    fn height(&self) -> Pixels {
        self.line_height * self.lines.iter().map(Self::rows).sum::<usize>() as f32
    }

    /// Position of a text offset, relative to `origin`.
    fn position_for(&self, offset: usize) -> Point<Pixels> {
        let mut y = px(0.);
        for (line, &start) in self.lines.iter().zip(&self.starts) {
            if offset <= start + line.len() {
                let position = line
                    .position_for_index(offset - start, self.line_height)
                    .unwrap_or_default();
                return point(position.x, y + position.y);
            }
            y += self.line_height * Self::rows(line) as f32;
        }
        point(px(0.), y)
    }

    /// Text offset closest to a position relative to `origin`.
    fn index_for(&self, position: Point<Pixels>) -> usize {
        let mut y = px(0.);
        for (line, &start) in self.lines.iter().zip(&self.starts) {
            let height = self.line_height * Self::rows(line) as f32;
            if position.y < y + height {
                let local = point(position.x, (position.y - y).max(px(0.)));
                let index = match line.closest_index_for_position(local, self.line_height) {
                    Ok(ix) | Err(ix) => ix,
                };
                return start + index;
            }
            y += height;
        }
        self.starts
            .last()
            .zip(self.lines.last())
            .map_or(0, |(start, line)| start + line.len())
    }
}

pub struct TextElement {
    input: Entity<TextInput>,
}

pub struct PrepaintState {
    layout: Layout,
    cursor: Option<Bounds<Pixels>>,
    hitbox: Hitbox,
}

impl IntoElement for TextElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

/// Text shown (the placeholder when empty) and its runs: muted placeholder, selection
/// background, underlined IME composition.
fn styled_text(
    input: &TextInput,
    selection_bg: u32,
    window: &Window,
) -> (SharedString, Vec<TextRun>) {
    let style = window.text_style();
    let base = TextRun {
        len: 0,
        font: style.font(),
        color: style.color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    if input.text.is_empty() {
        let run = TextRun {
            len: input.placeholder.len(),
            color: style.color.opacity(0.5),
            ..base
        };
        return (input.placeholder.clone(), vec![run]);
    }
    let selection = &input.selected_range;
    let marked = input.marked_range.clone().unwrap_or(0..0);
    let mut cuts = vec![
        0,
        selection.start,
        selection.end,
        marked.start,
        marked.end,
        input.text.len(),
    ];
    cuts.sort();
    cuts.dedup();
    let runs = cuts
        .windows(2)
        .map(|cut| {
            let range = cut[0]..cut[1];
            let selected = selection.start <= range.start && range.end <= selection.end;
            let in_marked = marked.start <= range.start && range.end <= marked.end;
            TextRun {
                len: range.len(),
                background_color: selected.then(|| gpui::rgb(selection_bg).into()),
                underline: in_marked.then(|| UnderlineStyle {
                    color: Some(style.color),
                    thickness: px(1.),
                    wavy: false,
                }),
                ..base.clone()
            }
        })
        .collect();
    (input.text.clone().into(), runs)
}

fn shape(
    text: SharedString,
    runs: &[TextRun],
    wrap_width: Option<Pixels>,
    window: &Window,
) -> (Vec<WrappedLine>, Vec<usize>) {
    let font_size = window.text_style().font_size.to_pixels(window.rem_size());
    let lines: Vec<WrappedLine> = window
        .text_system()
        .shape_text(text, font_size, runs, wrap_width, None)
        .map(|lines| lines.into_vec())
        .unwrap_or_default();
    let starts = lines
        .iter()
        .scan(0, |start, line| {
            let this = *start;
            *start += line.len() + 1;
            Some(this)
        })
        .collect();
    (lines, starts)
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let selection_bg = Theme::get(cx).selection;
        let input = self.input.read(cx);
        let (text, runs) = styled_text(input, selection_bg, window);
        let wrap = input.wrap;
        let max_lines = input.max_lines.unwrap_or(usize::MAX);
        let min_lines = input.min_lines;
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        // Height follows the number of (wrapped) lines at the width it gets.
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, _| {
                let width = known.width.or(match available.width {
                    gpui::AvailableSpace::Definite(width) => Some(width),
                    _ => None,
                });
                let (lines, _) = shape(text.clone(), &runs, width.filter(|_| wrap), window);
                let rows: usize = lines.iter().map(Layout::rows).sum::<usize>().max(min_lines);
                size(
                    width.unwrap_or_default(),
                    line_height * rows.min(max_lines) as f32,
                )
            });
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> PrepaintState {
        let selection_bg = Theme::get(cx).selection;
        let input = self.input.read(cx);
        let (text, runs) = styled_text(input, selection_bg, window);
        let wrap_width = input.wrap.then_some(bounds.size.width);
        let (lines, starts) = shape(text, &runs, wrap_width, window);
        let line_height = window.line_height();
        let mut layout = Layout {
            lines,
            starts,
            line_height,
            origin: bounds.origin,
        };
        // Keep the cursor in view in a box that scrolls.
        let cursor_offset = if input.text.is_empty() {
            0
        } else {
            input.cursor()
        };
        let cursor_at = layout.position_for(cursor_offset);
        let max_scroll = (layout.height() - bounds.size.height).max(px(0.));
        let mut scroll_top = input.scroll_top.min(max_scroll);
        if input.autoscroll {
            if cursor_at.y < scroll_top {
                scroll_top = cursor_at.y;
            } else if cursor_at.y + line_height > scroll_top + bounds.size.height {
                scroll_top = cursor_at.y + line_height - bounds.size.height;
            }
        }
        layout.origin.y -= scroll_top;
        let cursor = input.selected_range.is_empty().then(|| {
            // A bit shorter than the line, like the old caret.
            Bounds::new(
                layout.origin + cursor_at + point(px(0.), px(2.)),
                size(px(1.), line_height - px(4.)),
            )
        });
        self.input.update(cx, |input, _| {
            input.scroll_top = scroll_top;
            input.autoscroll = false;
        });
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        PrepaintState {
            layout,
            cursor,
            hitbox,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint: &mut PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let input = self.input.clone();
        let focus_handle = input.read(cx).focus_handle.clone();
        let focused = focus_handle.is_focused(window);
        if focused {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, input.clone()),
                cx,
            );
        }
        window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);

        let hitbox = prepaint.hitbox.clone();
        window.on_mouse_event({
            let input = input.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase.bubble() && event.button == MouseButton::Left && hitbox.is_hovered(window)
                {
                    input.update(cx, |input, cx| input.on_mouse_down(event, window, cx));
                }
            }
        });
        window.on_mouse_event({
            let input = input.clone();
            move |event: &MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    input.update(cx, |input, cx| input.on_mouse_move(event, cx));
                }
            }
        });
        window.on_mouse_event({
            let input = input.clone();
            move |_: &MouseUpEvent, phase, _, cx| {
                if phase.bubble() {
                    input.update(cx, |input, _| input.selecting = false);
                }
            }
        });
        let hitbox = prepaint.hitbox.clone();
        window.on_mouse_event({
            let input = input.clone();
            move |event: &ScrollWheelEvent, phase, window, cx| {
                if phase.bubble() && hitbox.is_hovered(window) {
                    input.update(cx, |input, cx| {
                        let line_height = window.line_height();
                        let delta = event.delta.pixel_delta(line_height).y;
                        let before = input.scroll_top;
                        // Clamped to the text on the next prepaint.
                        input.scroll_top = (input.scroll_top - delta).max(px(0.));
                        if input.scroll_top != before {
                            cx.notify();
                        }
                    });
                }
            }
        });

        let layout = &prepaint.layout;
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            let mut origin = layout.origin;
            for line in &layout.lines {
                line.paint_background(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
                line.paint(
                    origin,
                    layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                )
                .ok();
                origin.y += layout.line_height * Layout::rows(line) as f32;
            }
            if focused && let Some(cursor) = prepaint.cursor {
                window.paint_quad(fill(cursor, window.text_style().color));
            }
        });

        let layout = std::mem::replace(
            &mut prepaint.layout,
            Layout {
                lines: Vec::new(),
                starts: Vec::new(),
                line_height: px(0.),
                origin: Point::default(),
            },
        );
        input.update(cx, |input, _| input.layout = Some(layout));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_boundaries() {
        let text = "let foo_bar = baz(1);";
        assert_eq!(next_word(text, 0), 3);
        assert_eq!(next_word(text, 3), 11);
        assert_eq!(next_word(text, 11), 17);
        assert_eq!(previous_word(text, text.len()), 18);
        assert_eq!(previous_word(text, 17), 14);
        assert_eq!(previous_word(text, 4), 0);
        assert_eq!(word_at(text, 5), 4..11);
    }

    #[test]
    fn line_bounds_and_chars() {
        let text = "ab\nçd\n";
        assert_eq!(line_start(text, 5), 3);
        assert_eq!(line_end(text, 3), 6);
        assert_eq!(line_end(text, 7), 7);
        assert_eq!(next_char(text, 3), 5);
        assert_eq!(previous_char(text, 5), 3);
    }
}
