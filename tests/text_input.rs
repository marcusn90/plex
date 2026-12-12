use gpui::{
    AppContext, ClipboardItem, Context, Entity, EntityInputHandler, Focusable, IntoElement,
    Modifiers, Render, TestAppContext, VisualTestContext, Window, div, point, prelude::*, px,
};
use plex::text_input::TextInput;

struct Host {
    input: Entity<TextInput>,
}

impl Render for Host {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .font_family(plex::FONT_FAMILY)
            .text_size(px(13.))
            .line_height(px(18.))
            .child(
                div()
                    .debug_selector(|| "input".into())
                    .w(px(400.))
                    .child(self.input.clone()),
            )
    }
}

fn open(cx: &mut TestAppContext, multiline: bool) -> (Entity<TextInput>, &mut VisualTestContext) {
    cx.update(plex::init);
    let (host, cx) = cx.add_window_view(|_, cx| Host {
        input: cx.new(|cx| TextInput::new(multiline, "Type…", cx).wrapped(4)),
    });
    let input = cx.read(|cx| host.read(cx).input.clone());
    cx.update(|window, cx| window.focus(&input.focus_handle(cx)));
    cx.run_until_parked();
    (input, cx)
}

fn text(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> String {
    cx.read(|cx| input.read(cx).text().to_string())
}

fn cursor(input: &Entity<TextInput>, cx: &mut VisualTestContext) -> usize {
    cx.read(|cx| input.read(cx).cursor())
}

#[gpui::test]
fn moves_by_word_and_line_and_deletes(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);

    cx.simulate_input("hello world");
    cx.simulate_keystrokes("alt-left");
    assert_eq!(cursor(&input, cx), 6);
    cx.simulate_input("big ");
    assert_eq!(text(&input, cx), "hello big world");

    cx.simulate_keystrokes("alt-backspace");
    assert_eq!(text(&input, cx), "hello world");
    cx.simulate_keystrokes("cmd-backspace");
    assert_eq!(text(&input, cx), "world");

    cx.simulate_keystrokes("cmd-right left left delete backspace");
    assert_eq!(text(&input, cx), "wod");
    cx.simulate_keystrokes("home");
    cx.simulate_input("[");
    cx.simulate_keystrokes("end");
    cx.simulate_input("]");
    assert_eq!(text(&input, cx), "[wod]");
}

#[gpui::test]
fn selects_copies_cuts_and_pastes(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);

    cx.simulate_input("one two");
    cx.simulate_keystrokes("alt-shift-left cmd-x");
    assert_eq!(text(&input, cx), "one ");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("two")
    );

    // Typing replaces the selection; shift+arrows extend it from the cursor.
    cx.simulate_keystrokes("cmd-shift-left");
    cx.simulate_input("1");
    assert_eq!(text(&input, cx), "1");

    cx.write_to_clipboard(ClipboardItem::new_string("a\r\nb\tc".into()));
    cx.simulate_keystrokes("cmd-a cmd-v");
    assert_eq!(text(&input, cx), "a\nbc");
    cx.simulate_keystrokes("shift-left shift-left cmd-c");
    assert_eq!(
        cx.read_from_clipboard()
            .and_then(|item| item.text())
            .as_deref(),
        Some("bc")
    );
}

#[gpui::test]
fn up_and_down_move_between_lines(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);

    cx.simulate_input("abc");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("de");
    cx.simulate_keystrokes("up");
    cx.simulate_input("X");
    assert_eq!(text(&input, cx), "abXc\nde");

    cx.simulate_keystrokes("down");
    assert_eq!(cursor(&input, cx), "abXc\nde".len());
    // Past the first line, up goes to the start.
    cx.simulate_keystrokes("up up");
    assert_eq!(cursor(&input, cx), 0);
    cx.simulate_keystrokes("cmd-shift-down");
    assert_eq!(
        cx.read(|cx| input.read(cx).selected_range()),
        0.."abXc\nde".len()
    );
}

#[gpui::test]
fn click_places_cursor_and_shift_click_selects(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);
    cx.simulate_input("first line");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("second");

    let bounds = cx.debug_bounds("input").unwrap();
    // Left edge of the first line, then far right of the second (its end).
    cx.simulate_click(bounds.origin + point(px(1.), px(9.)), Modifiers::none());
    assert_eq!(cursor(&input, cx), 0);
    cx.simulate_click(bounds.origin + point(px(390.), px(27.)), Modifiers::shift());
    assert_eq!(
        cx.read(|cx| input.read(cx).selected_range()),
        0.."first line\nsecond".len()
    );

    // Double-click selects the word.
    let word = bounds.origin + point(px(2.), px(27.));
    cx.simulate_event(gpui::MouseDownEvent {
        position: word,
        button: gpui::MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
        first_mouse: false,
    });
    cx.simulate_event(gpui::MouseUpEvent {
        position: word,
        button: gpui::MouseButton::Left,
        modifiers: Modifiers::none(),
        click_count: 2,
    });
    assert_eq!(cx.read(|cx| input.read(cx).selected_range()), 11..17);
}

#[gpui::test]
fn capped_box_scrolls_to_keep_cursor_in_view(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);
    let line = px(18.);
    for n in 0..10 {
        if n > 0 {
            cx.simulate_keystrokes("enter");
        }
        cx.simulate_input(&format!("line {n}"));
    }
    assert_eq!(cx.debug_bounds("input").unwrap().size.height, line * 4.);
    // Ten lines, four shown: the last one is at the bottom.
    assert_eq!(cx.read(|cx| input.read(cx).scroll_top()), line * 6.);

    cx.simulate_keystrokes("cmd-up");
    assert_eq!(cx.read(|cx| input.read(cx).scroll_top()), px(0.));
}

#[gpui::test]
fn single_line_drops_newlines_and_tabs(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, false);
    cx.simulate_input("a");
    cx.simulate_keystrokes("enter tab");
    cx.write_to_clipboard(ClipboardItem::new_string("b\nc".into()));
    cx.simulate_keystrokes("cmd-v");
    assert_eq!(text(&input, cx), "abc");
}

#[gpui::test]
fn ime_composition_is_replaced_by_the_committed_text(cx: &mut TestAppContext) {
    let (input, cx) = open(cx, true);
    cx.simulate_input("caf");
    // A dead key (option-e) first shows a marked accent, then the composed character.
    input.update_in(cx, |input, window, cx| {
        input.replace_and_mark_text_in_range(None, "´", None, window, cx);
        assert_eq!(input.marked_text_range(window, cx), Some(3..4));
        input.replace_text_in_range(None, "é", window, cx);
        assert_eq!(input.marked_text_range(window, cx), None);
    });
    assert_eq!(text(&input, cx), "café");
    assert_eq!(cursor(&input, cx), "café".len());
}
