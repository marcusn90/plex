//! Code review panel: every comment on a repo's diff with the lines it's on, editable.

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Rems, Subscription, Window, actions, div, prelude::*, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_view::line_colors;
use crate::git::LineKind;
use crate::icon::{Icon, icon, icon_button};
use crate::panel::SendText;
use crate::review::{Comment, Review};
use crate::text_input::{self, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

actions!(review_view, [SendReview]);

/// Emitted by clicking a comment's lines; the workspace shows them in the repo's diff.
pub struct ShowComment(pub usize);

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
const SMALL_FONT_SIZE: Rems = Rems(0.625);

// Text boxes grow with their text up to this many lines, then scroll.
const MAX_TEXT_LINES: usize = 4;

/// Text box being typed into.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Editing {
    Comment(usize),
    Summary,
}

pub struct ReviewView {
    review: Entity<Review>,
    // Shown by `input` and focused while editing; its edits are written back to the review.
    editing: Option<Editing>,
    input: Entity<TextInput>,
    // Comment sent on its own (vs the whole review); see `sent`.
    sending: Option<usize>,
    focus_handle: FocusHandle,
    _review_changed: Subscription,
    _input_changed: Subscription,
}

impl ReviewView {
    pub fn new(review: Entity<Review>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(true, "", cx).wrapped(MAX_TEXT_LINES));
        Self {
            _review_changed: cx.observe(&review, |_, _, cx| cx.notify()),
            _input_changed: cx.subscribe(&input, |this, input, _: &text_input::Changed, cx| {
                let text = input.read(cx).text().to_string();
                this.write(text, cx);
            }),
            review,
            editing: None,
            input,
            sending: None,
            focus_handle: cx.focus_handle(),
        }
    }

    pub fn review(&self) -> &Entity<Review> {
        &self.review
    }

    pub fn editing(&self) -> Option<Editing> {
        self.editing
    }

    fn start_editing(&mut self, target: Editing, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing != Some(target) {
            self.stop_editing(cx);
            let review = self.review.read(cx);
            let text = match target {
                Editing::Comment(id) => review.comment(id).map(|c| c.text.clone()),
                Editing::Summary => Some(review.summary.clone()),
            };
            let text = text.unwrap_or_default();
            self.input.update(cx, |input, cx| input.set_text(&text, cx));
        }
        self.editing = Some(target);
        self.input.focus_handle(cx).focus(window);
        cx.notify();
    }

    /// Leaves the box being typed into; a comment still empty then is dropped.
    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        if let Some(Editing::Comment(id)) = self.editing.take() {
            self.review.update(cx, |review, cx| {
                review.remove_if_empty(id);
                cx.notify();
            });
        }
    }

    /// Stores `text` as the text of the box being typed into.
    fn write(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(target) = self.editing else {
            return;
        };
        self.review.update(cx, |review, cx| {
            match target {
                Editing::Comment(id) => {
                    if let Some(comment) = review.comment_mut(id) {
                        comment.text = text;
                    }
                }
                Editing::Summary => review.summary = text,
            }
            cx.notify();
        });
    }

    /// Emits the whole review as one message; the workspace sends it to the agent's terminal
    /// and calls `sent` once it's there.
    fn send(&mut self, _: &SendReview, _window: &mut Window, cx: &mut Context<Self>) {
        let review = self.review.read(cx);
        if review.has_content() {
            self.sending = None;
            cx.emit(SendText {
                text: review.message(),
                new_line: false,
            });
        }
    }

    /// Emits one comment with its lines; it leaves the review once it's sent.
    fn send_comment(&mut self, id: usize, cx: &mut Context<Self>) {
        let Some(text) = self.review.read(cx).comment(id).map(|c| c.message()) else {
            return;
        };
        self.sending = Some(id);
        // Continues on a fresh line, like a comment sent from the diff.
        cx.emit(SendText {
            text,
            new_line: true,
        });
    }

    /// Called by the workspace once the send reached a terminal: drops what was sent.
    pub fn sent(&mut self, cx: &mut Context<Self>) {
        match self.sending.take() {
            Some(id) => self.delete(id, cx),
            None => self.clear(cx),
        }
    }

    /// Starts a fresh review after the previous one was sent.
    fn clear(&mut self, cx: &mut Context<Self>) {
        self.editing = None;
        self.review.update(cx, |review, cx| {
            review.clear();
            cx.notify();
        });
    }

    fn delete(&mut self, id: usize, cx: &mut Context<Self>) {
        if self.editing == Some(Editing::Comment(id)) {
            self.editing = None;
        }
        self.review.update(cx, |review, cx| {
            review.remove(id);
            cx.notify();
        });
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() && event.keystroke.key == "escape" {
            self.stop_editing(cx);
            self.focus_handle.focus(window);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn render_comment(
        &self,
        comment: &Comment,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let id = comment.id;
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .h(rems(1.5))
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(SMALL_FONT_SIZE)
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(comment.path.clone()),
            )
            .when(comment.outdated, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("review-outdated-{id}"))
                        .text_size(SMALL_FONT_SIZE)
                        .text_color(rgb(theme.warning))
                        .child("outdated"),
                )
            })
            .child(
                icon_button(
                    ("review-send-comment", id),
                    Icon::Send,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("review-send-comment-{id}"))
                .tooltip(Tooltip::text("Send this comment to agent"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.send_comment(id, cx))),
            )
            .child(
                icon_button(("review-delete", id), Icon::Trash, theme.text_muted, &theme)
                    .debug_selector(move || format!("review-delete-{id}"))
                    .tooltip(Tooltip::text("Delete comment"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(id, cx))),
            );

        let hunk = comment.hunk_header().map(|hunk| {
            div()
                .text_color(rgb(line_colors(LineKind::Hunk, &theme).0))
                .child(hunk.to_string())
        });
        let lines = comment.lines.iter().map(|line| {
            let (text, bg) = line_colors(line.kind, &theme);
            div()
                .px_2()
                .text_color(rgb(text))
                .when_some(bg, |this, bg| this.bg(rgb(bg)))
                // Tabs have no fixed width in gpui text; expand them so indentation lines up.
                .child(line.text.replace('\t', "    "))
        });
        let excerpt = div()
            .id(("review-lines", id))
            .debug_selector(move || format!("review-lines-{id}"))
            .py_1()
            .overflow_hidden()
            .whitespace_nowrap()
            // Outdated lines aren't in the diff anymore, so there's nothing to jump to.
            .when(!comment.outdated, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .tooltip(Tooltip::text("Show in diff"))
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(ShowComment(id))))
            })
            .children(hunk.map(|hunk| hunk.px_2()))
            .children(lines);

        let input = self
            .render_text_box(
                format!("review-comment-{id}"),
                Editing::Comment(id),
                &comment.text,
                "Write a comment…",
                window,
                cx,
            )
            .m_2();

        div()
            .debug_selector(move || format!("review-card-{id}"))
            .flex_none()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .overflow_hidden()
            .child(header)
            .child(excerpt)
            .child(input)
            .into_any_element()
    }
}

impl ReviewView {
    /// Multi-line text box showing `text`, with a caret while it's being typed into. `name` is
    /// its element id and debug selector.
    fn render_text_box(
        &self,
        name: String,
        target: Editing,
        text: &str,
        placeholder: &'static str,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let theme = Theme::get(cx);
        let editing = self.editing == Some(target)
            && self.input.focus_handle(cx).contains_focused(window, cx);
        let text_name = format!("{name}-text");
        let scroll = if editing {
            // Scrolls itself once past MAX_TEXT_LINES, following the cursor.
            div()
                .id(gpui::SharedString::from(format!("{name}-scroll")))
                .debug_selector(move || text_name.clone())
                .flex()
                .flex_col()
                .min_h(LINE_HEIGHT * 2.)
                .child(self.input.clone())
        } else {
            // One block of text so it wraps to the box width, like the input does.
            let content = if text.is_empty() {
                div().text_color(rgb(theme.text_muted)).child(placeholder)
            } else {
                div().child(text.replace('\t', "    "))
            };
            div()
                .id(gpui::SharedString::from(format!("{name}-scroll")))
                .max_h(LINE_HEIGHT * MAX_TEXT_LINES as f32)
                .overflow_y_scroll()
                .child(
                    content
                        .debug_selector(move || text_name.clone())
                        .w_full()
                        .min_h(LINE_HEIGHT * 2.)
                        .whitespace_normal(),
                )
        };
        div()
            .id(gpui::SharedString::from(name.clone()))
            .debug_selector(move || name.clone())
            // Columns down to the input, so it's stretched to the box width; see
            // `TextInput::render`.
            .flex()
            .flex_col()
            .p_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(if editing { theme.accent } else { theme.border }))
            .bg(rgb(theme.background))
            .cursor_text()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    this.start_editing(target, window, cx);
                    // Otherwise the panel's own handler would stop editing again.
                    cx.stop_propagation();
                }),
            )
            .child(scroll)
    }

    /// Summary box and the send button, pinned under the comments.
    fn render_footer(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let review = self.review.read(cx);
        let summary = review.summary.clone();
        let can_send = review.has_content();
        let send = div()
            .id("review-send")
            .debug_selector(|| "review-send".into())
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .rounded_sm()
            .when(can_send, |this| {
                this.bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(|this, _, window, cx| this.send(&SendReview, window, cx)))
            })
            .when(!can_send, |this| {
                this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
            })
            .child(icon(Icon::Send).text_color(rgb(if can_send {
                theme.text
            } else {
                theme.text_muted
            })))
            .child("Send to agent")
            .tooltip(Tooltip::text(
                "Send all comments and the summary to the terminal (⌘↩)",
            ))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .border_t_1()
            .border_color(rgb(theme.border))
            .child(self.render_text_box(
                "review-summary".to_string(),
                Editing::Summary,
                &summary,
                "Summary (optional)…",
                window,
                cx,
            ))
            .child(div().flex().justify_end().child(send))
    }
}

impl EventEmitter<SendText> for ReviewView {}
impl EventEmitter<ShowComment> for ReviewView {}

impl Focusable for ReviewView {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for ReviewView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        // Cloned so the cards can take `cx` while rendering; comments are small.
        let comments = self.review.read(cx).comments().to_vec();
        let cards: Vec<AnyElement> = comments
            .iter()
            .map(|comment| self.render_comment(comment, window, cx))
            .collect();
        let body = if cards.is_empty() {
            div()
                .p_2()
                .text_color(rgb(theme.text_muted))
                .child("No comments yet. Select lines in a diff and click the comment icon.")
                .into_any_element()
        } else {
            div()
                .id("review-comments")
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
            .debug_selector(|| "review".into())
            .track_focus(&self.focus_handle)
            .key_context("ReviewView")
            .on_key_down(cx.listener(Self::on_key))
            .on_action(cx.listener(Self::send))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.stop_editing(cx);
                    this.focus_handle.focus(window);
                }),
            )
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(div().flex_1().min_h_0().child(body))
            .child(self.render_footer(window, cx))
    }
}
