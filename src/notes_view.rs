//! Notes panel: the app's saved notes / prompt templates, each with an editable title and
//! body and buttons to send it to the agent, copy or delete it.

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent,
    MouseButton, Rems, SharedString, Subscription, Window, div, prelude::*, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::icon::{Icon, icon_button};
use crate::notes::{Note, Notes};
use crate::panel::SendText;
use crate::text_input::{self, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
// The body box grows with its text up to this many lines, then scrolls.
const MAX_BODY_LINES: usize = 8;

/// Text box being typed into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Editing {
    Title(usize),
    Body(usize),
}

pub struct NotesView {
    notes: Entity<Notes>,
    // Shown in place of the box being typed into; its edits are written to `notes`.
    editing: Option<Editing>,
    title_input: Entity<TextInput>,
    body_input: Entity<TextInput>,
    focus_handle: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl NotesView {
    pub fn new(notes: Entity<Notes>, cx: &mut Context<Self>) -> Self {
        let title_input = cx.new(|cx| TextInput::new(false, "Title", cx));
        let body_input = cx.new(|cx| TextInput::new(true, "", cx).wrapped(MAX_BODY_LINES));
        let subscriptions = vec![
            // Another Notes panel changed them.
            cx.observe(&notes, |_, _, cx| cx.notify()),
            cx.subscribe(&title_input, |this, input, _: &text_input::Changed, cx| {
                if let Some(Editing::Title(id)) = this.editing {
                    let text = input.read(cx).text().to_string();
                    this.notes
                        .update(cx, |notes, cx| notes.set_title(id, text, cx));
                }
            }),
            cx.subscribe(&body_input, |this, input, _: &text_input::Changed, cx| {
                if let Some(Editing::Body(id)) = this.editing {
                    let text = input.read(cx).text().to_string();
                    this.notes
                        .update(cx, |notes, cx| notes.set_body(id, text, cx));
                }
            }),
        ];
        Self {
            notes,
            editing: None,
            title_input,
            body_input,
            focus_handle: cx.focus_handle(),
            _subscriptions: subscriptions,
        }
    }

    pub fn notes(&self) -> &Entity<Notes> {
        &self.notes
    }

    pub fn editing(&self) -> Option<Editing> {
        self.editing
    }

    /// Adds an empty note at the top and starts typing its title.
    pub fn add_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.notes.update(cx, |notes, cx| notes.add(cx));
        self.start_editing(Editing::Title(id), window, cx);
    }

    fn start_editing(&mut self, target: Editing, window: &mut Window, cx: &mut Context<Self>) {
        let notes = self.notes.read(cx);
        let (input, text) = match target {
            Editing::Title(id) => (&self.title_input, notes.note(id).map(|n| n.title.clone())),
            Editing::Body(id) => (&self.body_input, notes.note(id).map(|n| n.body.clone())),
        };
        let input = input.clone();
        if self.editing != Some(target) {
            // Taken from the note each time, since another panel may have changed it.
            let text = text.unwrap_or_default();
            input.update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.editing = Some(target);
        input.focus_handle(cx).focus(window);
        cx.notify();
    }

    fn stop_editing(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = None;
        self.focus_handle.focus(window);
        cx.notify();
    }

    fn copy(&self, id: usize, cx: &mut Context<Self>) {
        if let Some(note) = self.notes.read(cx).note(id) {
            cx.write_to_clipboard(ClipboardItem::new_string(note.body.clone()));
        }
    }

    /// Emits the note's body; the workspace pastes it into the agent's terminal.
    fn send(&self, id: usize, cx: &mut Context<Self>) {
        let Some(note) = self.notes.read(cx).note(id) else {
            return;
        };
        if !note.body.is_empty() {
            cx.emit(SendText {
                text: note.body.clone(),
                new_line: false,
            });
        }
    }

    fn delete(&mut self, id: usize, cx: &mut Context<Self>) {
        if matches!(self.editing, Some(Editing::Title(n) | Editing::Body(n)) if n == id) {
            self.editing = None;
        }
        self.notes.update(cx, |notes, cx| notes.remove(id, cx));
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() && event.keystroke.key == "escape" {
            self.stop_editing(window, cx);
            cx.stop_propagation();
        }
    }

    fn render_note(&self, note: &Note, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let id = note.id;
        let button = |name: &'static str, which: Icon, tooltip: &'static str| {
            icon_button((name, id), which, theme.text_muted, &theme)
                .debug_selector(move || format!("{name}-{id}"))
                .tooltip(Tooltip::text(tooltip))
                // Keeps the panel's own handler from ending an edit first.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let header = div()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                self.render_text_box(Editing::Title(id), &note.title, "Untitled", window, cx)
                    .flex_1()
                    .min_w_0(),
            )
            .child(
                button("note-send", Icon::Send, "Send to agent")
                    .on_click(cx.listener(move |this, _, _, cx| this.send(id, cx))),
            )
            .child(
                button("note-copy", Icon::Copy, "Copy note")
                    .on_click(cx.listener(move |this, _, _, cx| this.copy(id, cx))),
            )
            .child(
                button("note-delete", Icon::Trash, "Delete note")
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx))),
            );
        div()
            .debug_selector(move || format!("note-{id}"))
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .overflow_hidden()
            .child(header)
            .child(
                self.render_text_box(Editing::Body(id), &note.body, "Write a note…", window, cx)
                    .m_1(),
            )
            .into_any_element()
    }

    /// The input while `target` is being typed into, else its text; a click starts typing.
    fn render_text_box(
        &self,
        target: Editing,
        text: &str,
        placeholder: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::get(cx);
        let (name, input, max_lines) = match target {
            Editing::Title(id) => (format!("note-title-{id}"), &self.title_input, 1),
            Editing::Body(id) => (format!("note-body-{id}"), &self.body_input, MAX_BODY_LINES),
        };
        let editing =
            self.editing == Some(target) && input.focus_handle(cx).contains_focused(window, cx);
        let content = if editing {
            div().flex().flex_col().child(input.clone())
        } else if text.is_empty() {
            div().text_color(rgb(theme.text_muted)).child(placeholder)
        } else if max_lines == 1 {
            div().truncate().child(text.to_string())
        } else {
            div()
                .max_h(LINE_HEIGHT * max_lines as f32)
                .overflow_hidden()
                .whitespace_normal()
                .child(text.replace('\t', "    "))
        };
        div()
            .id(SharedString::from(name.clone()))
            .debug_selector(move || name.clone())
            .flex()
            .flex_col()
            .px_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if editing { theme.accent } else { theme.header }))
            .when(matches!(target, Editing::Body(_)), |this| {
                this.min_h(LINE_HEIGHT * 2.)
            })
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.start_editing(target, window, cx);
                    // Otherwise the panel's own handler would stop editing again.
                    cx.stop_propagation();
                }),
            )
            .child(content)
    }
}

impl EventEmitter<SendText> for NotesView {}

impl Focusable for NotesView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for NotesView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Cloned so the cards can take `cx` while rendering; notes are small.
        let notes = self.notes.read(cx).notes().to_vec();
        let cards: Vec<AnyElement> = notes
            .iter()
            .map(|note| self.render_note(note, window, cx))
            .collect();
        let toolbar = div()
            .flex_none()
            .flex()
            .items_center()
            .justify_between()
            .px_2()
            .h(rems(1.75))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child("Saved prompts and notes, shared by every workspace"),
            )
            .child(
                icon_button("note-add", Icon::Plus, theme.text, &theme)
                    .debug_selector(|| "note-add".into())
                    .tooltip(Tooltip::text("New note"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(|this, _, window, cx| this.add_note(window, cx))),
            );
        let body = if cards.is_empty() {
            div()
                .p_2()
                .text_color(rgb(theme.text_muted))
                .child("No notes yet. Click + to save a prompt you use often.")
                .into_any_element()
        } else {
            div()
                .id("notes-list")
                .size_full()
                .overflow_y_scroll()
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .children(cards)
                .into_any_element()
        };

        div()
            .debug_selector(|| "notes".into())
            .track_focus(&self.focus_handle)
            .key_context("NotesView")
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| this.stop_editing(window, cx)),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(toolbar)
            .child(div().flex_1().min_h_0().child(body))
    }
}
