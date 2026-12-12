//! Settings panel: Dark / Light presets, then every theme color with a swatch, where it's used
//! and a hex box to change it.
//! Edits apply to the `Theme` global right away; `main` saves it to `settings.json`.

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, Rems, Window, div, prelude::*, rems, rgb,
};

use crate::FONT_FAMILY;
use crate::text_input::{Changed, TextInput};
use crate::theme::{self, COLORS, Theme};
use crate::workspaces::home_relative;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// One color's hex box; `invalid` while its text isn't a color, so the box shows it.
struct Row {
    input: Entity<TextInput>,
    invalid: bool,
}

pub struct SettingsView {
    focus_handle: FocusHandle,
    // One per entry of `COLORS`, in the same order.
    rows: Vec<Row>,
}

impl SettingsView {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let theme = Theme::get(cx);
        let rows = COLORS
            .iter()
            .enumerate()
            .map(|(ix, color)| {
                let input = cx.new(|cx| {
                    let mut input = TextInput::new(false, "#rrggbb", cx);
                    input.set_text(&theme::format_hex(color.value(&theme)), cx);
                    input
                });
                cx.subscribe(&input, move |this, _, _: &Changed, cx| this.edited(ix, cx))
                    .detach();
                Row {
                    input,
                    invalid: false,
                }
            })
            .collect();
        // Another settings panel (or a reset) changed the theme.
        cx.observe_global::<Theme>(|this, cx| this.sync(cx))
            .detach();
        Self {
            focus_handle: cx.focus_handle(),
            rows,
        }
    }

    /// The hex box of the color with this `COLORS` key.
    pub fn input(&self, key: &str) -> Option<&Entity<TextInput>> {
        let ix = COLORS.iter().position(|color| color.key == key)?;
        Some(&self.rows[ix].input)
    }

    pub fn is_invalid(&self, key: &str) -> bool {
        COLORS
            .iter()
            .position(|color| color.key == key)
            .is_some_and(|ix| self.rows[ix].invalid)
    }

    fn edited(&mut self, ix: usize, cx: &mut Context<Self>) {
        let value = theme::parse_hex(self.rows[ix].input.read(cx).text());
        self.rows[ix].invalid = value.is_none();
        if let Some(value) = value {
            set_color(ix, value, cx);
        }
        cx.notify();
    }

    fn reset(&mut self, ix: usize, cx: &mut Context<Self>) {
        let value = COLORS[ix].value(&Theme::default());
        self.show(ix, value, cx);
        set_color(ix, value, cx);
    }

    /// Replaces every color with `preset`'s (the dark default or the light one).
    fn apply(&mut self, preset: Theme, cx: &mut Context<Self>) {
        for (ix, color) in COLORS.iter().enumerate() {
            self.show(ix, color.value(&preset), cx);
        }
        cx.set_global(preset);
        cx.refresh_windows();
    }

    /// Puts `value` in row `ix`'s box, replacing whatever is typed there.
    fn show(&mut self, ix: usize, value: u32, cx: &mut Context<Self>) {
        let row = &mut self.rows[ix];
        row.invalid = false;
        let text = theme::format_hex(value);
        row.input.update(cx, |input, cx| input.set_text(&text, cx));
        cx.notify();
    }

    /// Shows the theme's colors in the boxes. Text that isn't a color yet is left alone, so a
    /// change elsewhere doesn't wipe what's being typed.
    fn sync(&mut self, cx: &mut Context<Self>) {
        let theme = Theme::get(cx);
        for (row, color) in self.rows.iter_mut().zip(COLORS) {
            let value = color.value(&theme);
            let shown = theme::parse_hex(row.input.read(cx).text());
            if shown.is_some_and(|shown| shown != value) {
                let text = theme::format_hex(value);
                row.input.update(cx, |input, cx| input.set_text(&text, cx));
            }
        }
        cx.notify();
    }

    fn render_row(&self, ix: usize, theme: &Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let color = &COLORS[ix];
        let key = color.key;
        let value = color.value(theme);
        let changed = value != color.value(&Theme::default());
        let row = &self.rows[ix];
        div()
            .id(("settings-color", ix))
            .debug_selector(move || format!("settings-color-{key}"))
            .flex()
            .items_center()
            .gap_3()
            .px_3()
            .py_1p5()
            .rounded_sm()
            .hover(|style| style.bg(rgb(theme.hover)))
            .child(
                div()
                    .debug_selector(move || format!("settings-swatch-{key}"))
                    .flex_none()
                    .size(rems(1.5))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(value)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(color.name)
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(color.used),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("settings-input-{key}"))
                    .flex_none()
                    .w(rems(6.))
                    .px_1p5()
                    .py_0p5()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if row.invalid {
                        theme.error
                    } else {
                        theme.border
                    }))
                    .bg(rgb(theme.background))
                    .child(row.input.clone()),
            )
            // Always takes its space, so the boxes line up whether or not it shows.
            .child(
                div()
                    .flex_none()
                    .w(rems(2.5))
                    .text_xs()
                    .when(changed, |this| {
                        this.child(
                            div()
                                .id(("settings-reset", ix))
                                .debug_selector(move || format!("settings-reset-{key}"))
                                .text_color(rgb(theme.text_muted))
                                .cursor_pointer()
                                .hover(|style| style.text_color(rgb(theme.text)))
                                .on_click(cx.listener(move |this, _, _, cx| this.reset(ix, cx)))
                                .child("Reset"),
                        )
                    }),
            )
    }
}

/// Sets color `ix` of the theme and redraws every window with it.
fn set_color(ix: usize, value: u32, cx: &mut App) {
    let mut theme = Theme::get(cx);
    *(COLORS[ix].field)(&mut theme) = value;
    if theme != Theme::get(cx) {
        cx.set_global(theme);
        cx.refresh_windows();
    }
}

impl Focusable for SettingsView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let any_changed = theme != Theme::default();
        let file = theme::default_path().map(|path| home_relative(&path));
        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .text_xs()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.button)))
                .child(label)
        };
        let header = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .px_3()
            .py_2()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .child("Colors")
                    .children(file.map(|file| {
                        div()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(format!("Changes apply right away and are saved to {file}"))
                    })),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child("Preset"),
                    )
                    .child(
                        button("settings-preset-dark", "Dark").on_click(
                            cx.listener(|this, _, _, cx| this.apply(Theme::default(), cx)),
                        ),
                    )
                    .child(
                        button("settings-preset-light", "Light")
                            .on_click(cx.listener(|this, _, _, cx| this.apply(Theme::light(), cx))),
                    )
                    // Back to the dark default, like "Dark"; kept as the familiar undo.
                    .when(any_changed, |this| {
                        this.child(button("settings-reset-all", "Reset all").ml_1p5().on_click(
                            cx.listener(|this, _, _, cx| this.apply(Theme::default(), cx)),
                        ))
                    }),
            );

        let mut list = div()
            .id("settings-colors")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py_1();
        let mut section = "";
        for (ix, color) in COLORS.iter().enumerate() {
            if color.section != section {
                section = color.section;
                list = list.child(
                    div()
                        .px_3()
                        .pt_3()
                        .pb_1()
                        .text_xs()
                        .text_color(rgb(theme.text_muted))
                        .child(section),
                );
            }
            list = list.child(self.render_row(ix, &theme, cx));
        }

        div()
            .debug_selector(|| "settings".into())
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
            .child(list)
    }
}
