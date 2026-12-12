//! Text tooltip for icon buttons.

use crate::FONT_FAMILY;
use crate::theme::Theme;
use gpui::{AnyView, App, AppContext, Context, SharedString, Window, div, prelude::*, rgb};

pub struct Tooltip {
    text: SharedString,
}

impl Tooltip {
    /// Builder for an element's `.tooltip(...)`, e.g. `.tooltip(Tooltip::text("Close panel"))`.
    pub fn text(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
        let text = text.into();
        move |_, cx| {
            let text = text.clone();
            cx.new(|_| Tooltip { text }).into()
        }
    }
}

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let text = self.text.clone();
        div()
            .debug_selector(move || format!("tooltip-{text}"))
            .px_2()
            .py_1()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_sm()
            .child(self.text.clone())
    }
}
