//! Text that can be selected with the mouse and copied (⌘C): a `StyledText` hit-tested through
//! its `TextLayout`, with clickable ranges (links). One selection at a time, app-wide.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, CursorStyle, DispatchPhase, Element, ElementId, Global,
    GlobalElementId, HighlightStyle, Hitbox, HitboxBehavior, InspectorElementId, IntoElement,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    SharedString, StyledText, TextLayout, Window, actions, fill, point, rgb,
};

use crate::theme::Theme;

actions!(selectable_text, [CopySelection]);

/// ⌘C copies the selection; lower than any view's own ⌘C (a text box, the terminal), which
/// win while focused.
pub fn init(cx: &mut App) {
    cx.set_global(Selection::default());
    cx.on_action(|_: &CopySelection, cx| match selected_text(cx) {
        Some(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
        None => cx.propagate(),
    });
    cx.bind_keys([KeyBinding::new("cmd-c", CopySelection, None)]);
}

/// The selected text, if any is.
pub fn selected_text(cx: &App) -> Option<String> {
    let selection = cx.try_global::<Selection>()?;
    selection.owner.as_ref()?;
    let range = selection.range();
    let text = selection.text.get(range)?;
    (!text.is_empty()).then(|| text.to_string())
}

/// Drops the selection.
pub fn clear(cx: &mut App) {
    if let Some(selection) = cx.try_global::<Selection>()
        && selection.owner.is_some()
    {
        cx.global_mut::<Selection>().owner = None;
    }
}

// Which text holds the selection (by its global element id: the same text drawn again next
// frame), its text then, and where it goes.
#[derive(Default)]
struct Selection {
    owner: Option<Vec<ElementId>>,
    text: SharedString,
    anchor: usize,
    head: usize,
    dragging: bool,
    // The link pressed: a press and release on it without a drag opens it.
    link: Option<usize>,
}

impl Global for Selection {}

impl Selection {
    fn range(&self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

type OnLink = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A text whose characters can be selected; a press on one starts a selection and doesn't
/// reach the elements under it (a canvas node's drag), a press beside them does.
pub struct SelectableText {
    id: ElementId,
    string: SharedString,
    text: StyledText,
    links: Rc<Vec<Range<usize>>>,
    on_link: Option<OnLink>,
}

/// `text`, selectable; `id` unique among its siblings.
pub fn selectable(id: impl Into<ElementId>, text: impl Into<SharedString>) -> SelectableText {
    let string = text.into();
    SelectableText {
        id: id.into(),
        text: StyledText::new(string.clone()),
        string,
        links: Rc::default(),
        on_link: None,
    }
}

impl SelectableText {
    /// Styles for ranges of the text, as `StyledText::with_highlights`.
    pub fn with_highlights(
        mut self,
        highlights: impl IntoIterator<Item = (Range<usize>, HighlightStyle)>,
    ) -> Self {
        self.text = self.text.with_highlights(highlights);
        self
    }

    /// All of it clickable as one: a click (no drag) calls `listener`, as a row's own click
    /// would, which a press on the text no longer reaches.
    pub fn on_click_all(self, listener: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        let len = self.string.len();
        self.on_click(std::iter::once(0..len).collect(), move |_, window, cx| {
            listener(window, cx)
        })
    }

    /// `ranges` clickable: a click on one (no drag) calls `listener` with its index.
    pub fn on_click(
        mut self,
        ranges: Vec<Range<usize>>,
        listener: impl Fn(usize, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.links = Rc::new(ranges);
        self.on_link = Some(Rc::new(listener));
        self
    }
}

// Whether the pointer was on a character (I-beam) or a link (pointing hand) last frame.
#[derive(Default)]
pub struct HoverState {
    over: Rc<Cell<Over>>,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Over {
    #[default]
    Nothing,
    Text,
    Link,
}

impl Element for SelectableText {
    type RequestLayoutState = ();
    type PrepaintState = Hitbox;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        self.text.request_layout(None, inspector_id, window, cx)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Hitbox {
        self.text
            .prepaint(None, inspector_id, bounds, state, window, cx);
        window.insert_hitbox(bounds, HitboxBehavior::Normal)
    }

    fn paint(
        &mut self,
        global_id: Option<&GlobalElementId>,
        inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        hitbox: &mut Hitbox,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(global_id) = global_id else {
            return;
        };
        let key: Vec<ElementId> = global_id.iter().cloned().collect();
        let layout = self.text.layout().clone();
        let owned = cx
            .try_global::<Selection>()
            .is_some_and(|selection| selection.owner.as_ref() == Some(&key));
        if owned {
            // The text may have changed since the press (a live line): keep the range in it.
            let selection = cx.global_mut::<Selection>();
            selection.text = self.string.clone();
            selection.anchor = floor_char(&self.string, selection.anchor);
            selection.head = floor_char(&self.string, selection.head);
            let range = selection.range();
            let color = rgb(Theme::get(cx).text_selection);
            for rect in selection_rects(&layout, bounds, range) {
                window.paint_quad(fill(rect, color));
            }
        }

        let over = window.with_element_state::<HoverState, _>(global_id, |state, _| {
            let state = state.unwrap_or_default();
            (state.over.clone(), state)
        });
        let links = self.links.clone();
        let over_at = {
            let layout = layout.clone();
            let links = links.clone();
            move |position: Point<Pixels>| match layout.index_for_position(position) {
                Ok(ix) if links.iter().any(|range| range.contains(&ix)) => Over::Link,
                Ok(_) => Over::Text,
                Err(_) => Over::Nothing,
            }
        };
        match over.get() {
            Over::Link => window.set_cursor_style(CursorStyle::PointingHand, hitbox),
            Over::Text => window.set_cursor_style(CursorStyle::IBeam, hitbox),
            Over::Nothing => {}
        }
        window.on_mouse_event({
            let hitbox = hitbox.clone();
            let over_at = over_at.clone();
            move |event: &MouseMoveEvent, phase, window, _| {
                if phase != DispatchPhase::Bubble {
                    return;
                }
                let now = match hitbox.is_hovered(window) {
                    true => over_at(event.position),
                    false => Over::Nothing,
                };
                if now != over.get() {
                    over.set(now);
                    window.refresh();
                }
            }
        });

        // A press on a character starts a selection there (a word on a double-click, all of
        // it on a triple one).
        window.on_mouse_event({
            let hitbox = hitbox.clone();
            let layout = layout.clone();
            let string = self.string.clone();
            let key = key.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Bubble
                    || event.button != MouseButton::Left
                    || !hitbox.is_hovered(window)
                {
                    return;
                }
                let Ok(ix) = layout.index_for_position(event.position) else {
                    return;
                };
                cx.stop_propagation();
                let ix = floor_char(&string, ix);
                let (anchor, head, dragging) = match event.click_count {
                    // From the press's own boundary: before or after the character, by its half.
                    0 | 1 => {
                        let at = boundary_at(&layout, &string, event.position);
                        (at, at, true)
                    }
                    2 => {
                        let word = word_at(&string, ix);
                        (word.start, word.end, false)
                    }
                    _ => (0, string.len(), false),
                };
                cx.set_global(Selection {
                    owner: Some(key.clone()),
                    text: string.clone(),
                    anchor,
                    head,
                    dragging,
                    link: links.iter().position(|range| range.contains(&ix)),
                });
                window.refresh();
            }
        });
        if !owned {
            self.text
                .paint(None, inspector_id, bounds, &mut (), &mut (), window, cx);
            return;
        }

        // A press anywhere but on this text's characters drops its selection (before the
        // press is handled: one on another text starts its own).
        window.on_mouse_event({
            let hitbox = hitbox.clone();
            let layout = layout.clone();
            move |event: &MouseDownEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let on_text =
                    hitbox.is_hovered(window) && layout.index_for_position(event.position).is_ok();
                if !on_text {
                    clear(cx);
                    window.refresh();
                }
            }
        });
        if cx.global::<Selection>().dragging {
            window.on_mouse_event({
                let layout = layout.clone();
                let string = self.string.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture || !event.dragging() {
                        return;
                    }
                    let head = boundary_at(&layout, &string, event.position);
                    let selection = cx.global_mut::<Selection>();
                    if selection.dragging && selection.head != head {
                        selection.head = head;
                        selection.link = None;
                        window.refresh();
                    }
                }
            });
            let on_link = self.on_link.clone();
            window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture {
                    return;
                }
                let selection = cx.global_mut::<Selection>();
                if !selection.dragging {
                    return;
                }
                selection.dragging = false;
                let link = selection.link.take();
                if selection.anchor == selection.head {
                    selection.owner = None;
                    if let (Some(link), Some(on_link)) = (link, &on_link) {
                        on_link(link, window, cx);
                    }
                }
                window.refresh();
            });
        }
        self.text
            .paint(None, inspector_id, bounds, &mut (), &mut (), window, cx);
    }
}

impl IntoElement for SelectableText {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

// The character boundary nearest `position`: before a character pressed on its left half,
// after it on its right half; the start or end of the text above or below it.
fn boundary_at(layout: &TextLayout, text: &str, position: Point<Pixels>) -> usize {
    let ix = match layout.index_for_position(position) {
        Ok(ix) => ix,
        Err(ix) => return floor_char(text, ix),
    };
    let ix = floor_char(text, ix);
    let next = next_char(text, ix);
    match (
        layout.position_for_index(ix),
        layout.position_for_index(next),
    ) {
        (Some(start), Some(end)) if start.y == end.y && position.x > (start.x + end.x) / 2. => next,
        _ => ix,
    }
}

// The rects `range` covers in the drawn text, a row each: the first from its start, the last
// to its end, the ones between the whole width.
fn selection_rects(
    layout: &TextLayout,
    bounds: Bounds<Pixels>,
    range: Range<usize>,
) -> Vec<Bounds<Pixels>> {
    if range.is_empty() {
        return Vec::new();
    }
    let (Some(start), Some(end)) = (
        layout.position_for_index(range.start),
        layout.position_for_index(range.end),
    ) else {
        return Vec::new();
    };
    let line_height = layout.line_height();
    let rows = ((end.y - start.y) / line_height).round().max(0.) as usize;
    (0..=rows)
        .map(|row| {
            let top = start.y + line_height * row as f32;
            let left = if row == 0 { start.x } else { bounds.left() };
            let right = if row == rows { end.x } else { bounds.right() };
            Bounds::from_corners(point(left, top), point(right, top + line_height))
        })
        .filter(|rect| rect.size.width > Pixels::ZERO)
        .collect()
}

fn floor_char(text: &str, mut ix: usize) -> usize {
    ix = ix.min(text.len());
    while !text.is_char_boundary(ix) {
        ix -= 1;
    }
    ix
}

fn next_char(text: &str, ix: usize) -> usize {
    text[ix..].chars().next().map_or(ix, |c| ix + c.len_utf8())
}

/// The word around byte `ix` (letters, digits, `_`), else the one character there.
pub fn word_at(text: &str, ix: usize) -> Range<usize> {
    let ix = floor_char(text, ix);
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    if !text[ix..].chars().next().is_some_and(is_word) {
        return ix..next_char(text, ix);
    }
    let start = text[..ix]
        .char_indices()
        .rev()
        .take_while(|(_, c)| is_word(*c))
        .last()
        .map_or(ix, |(i, _)| i);
    let end = text[ix..]
        .char_indices()
        .find(|(_, c)| !is_word(*c))
        .map_or(text.len(), |(i, _)| ix + i);
    start..end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn word_at_finds_the_word_or_the_character() {
        let text = "fix the parser_v2, now";
        assert_eq!(&text[word_at(text, 0)], "fix");
        assert_eq!(&text[word_at(text, 9)], "parser_v2");
        assert_eq!(&text[word_at(text, 3)], " ");
        assert_eq!(&text[word_at(text, 17)], ",");
        assert_eq!(&text[word_at(text, 21)], "now");
        assert_eq!(word_at(text, 99), text.len()..text.len());
    }

    #[test]
    fn word_at_handles_multibyte_text() {
        let text = "café über";
        assert_eq!(&text[word_at(text, 4)], "café");
        assert_eq!(&text[word_at(text, 8)], "über");
    }
}
