//! Draws `markdown::` blocks: shared by the file preview's Markdown mode, the PR panel's
//! description preview and the Claude node's answers (paths and task ids found as links too).

use std::cell::RefCell;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontStyle, FontWeight, HighlightStyle, InteractiveText, Rems,
    StrikethroughStyle, StyledText, UnderlineStyle, Window, combine_highlights, div, prelude::*,
    px, rems, rgb,
};

use crate::link;
use crate::markdown::{self, Block, LinkTarget, Style, Target};
use crate::selectable_text::selectable;
use crate::theme::Theme;

const FONT_SIZE: Rems = Rems(0.8125);

/// Called with the file a clicked relative link (or found path) leads to, and the lines a
/// found path names; web links open in the browser.
pub type OpenFile = Rc<dyn Fn(PathBuf, Option<RangeInclusive<u32>>, &mut Window, &mut App)>;

/// Called with the task id clicked.
pub type OpenTask = Rc<dyn Fn(String, &mut Window, &mut App)>;

/// Plain paths and task ids in the text as links too (`markdown::link_ranges`): the task ids
/// `ids`, and the paths `files` knows to be files (against the same dir as relative links).
#[derive(Clone)]
pub struct Found {
    pub ids: Rc<Vec<String>>,
    pub files: Rc<RefCell<link::Files>>,
    pub open_task: OpenTask,
}

/// Block `ix`; its relative links resolve against `dir`. With `found`, its paths and task ids
/// are links too.
pub fn render_block(
    ix: usize,
    block: &Block,
    dir: &Path,
    open_file: &OpenFile,
    found: Option<&Found>,
    theme: &Theme,
) -> AnyElement {
    let text = |cell: usize, text: &markdown::Text| {
        let id = ElementId::NamedInteger(format!("markdown-text-{ix}").into(), cell as u64);
        // As wide as its block, its text's top left at its own: for tests to press on it.
        div()
            .debug_selector(move || format!("markdown-text-{ix}-{cell}"))
            .child(render_text(id, text, dir, open_file, found, theme))
    };
    let row = div()
        .debug_selector(move || format!("markdown-block-{ix}"))
        .w_full()
        .px_3();
    let row = match block {
        Block::Heading { level, text: t } => {
            let size = match level {
                1 => rems(1.375),
                2 => rems(1.1875),
                3 => rems(1.0),
                _ => FONT_SIZE,
            };
            row.pt_2()
                .pb_1()
                .text_size(size)
                .line_height(size * 1.4)
                .font_weight(FontWeight::BOLD)
                .text_color(rgb(theme.markdown_heading))
                // A rule under the top two levels, as GitHub draws them.
                .when(*level <= 2, |row| {
                    row.border_b_1().border_color(rgb(theme.border)).mb_1()
                })
                .child(text(0, t))
        }
        Block::Paragraph(t) => row.pb_2().child(text(0, t)),
        Block::ListItem {
            depth,
            marker,
            text: t,
        } => row
            .flex()
            .pb_0p5()
            .pl(rems(0.75) + rems(1.25) * *depth as f32)
            .child(
                div()
                    .flex_none()
                    .w(rems(1.5))
                    .text_color(rgb(theme.text_muted))
                    .child(marker.clone()),
            )
            .child(div().flex_1().min_w_0().child(text(0, t))),
        Block::Quote(t) => row.pb_2().child(
            div()
                .border_l_2()
                .border_color(rgb(theme.border))
                .pl_2()
                .text_color(rgb(theme.text_muted))
                .child(text(0, t)),
        ),
        Block::Code(code) => row.pb_2().child(
            div()
                .p_2()
                .rounded_md()
                .bg(rgb(theme.markdown_code_bg))
                // Tabs have no fixed width in gpui text; expand them so indentation lines up.
                .child(selectable(
                    ElementId::NamedInteger("markdown-code".into(), ix as u64),
                    code.replace('\t', "    "),
                )),
        ),
        Block::Rule => row
            .py_2()
            .child(div().h(px(1.)).w_full().bg(rgb(theme.border))),
        Block::TableRow { header, cells } => row.child(
            div()
                .flex()
                .border_b_1()
                .border_color(rgb(theme.border))
                .when(*header, |row| row.font_weight(FontWeight::BOLD))
                .children(cells.iter().enumerate().map(|(cell_ix, cell)| {
                    div()
                        .flex_1()
                        .min_w_0()
                        .px_1()
                        .py_0p5()
                        .child(text(cell_ix, cell))
                })),
        ),
    };
    row.into_any_element()
}

/// Plain text (no Markdown) with its paths and task ids as links, as `render_block`'s.
pub fn render_line(
    id: impl Into<ElementId>,
    text: &str,
    dir: &Path,
    open_file: &OpenFile,
    found: &Found,
    theme: &Theme,
) -> AnyElement {
    let text = markdown::Text {
        text: text.to_string(),
        spans: Vec::new(),
    };
    render_text(id.into(), &text, dir, open_file, Some(found), theme)
}

/// As `render_line`, not selectable: for a line that's a button itself (a bubble's summary),
/// a press on its text reaching it. Its links still open.
pub fn render_label(
    id: impl Into<ElementId>,
    text: &str,
    dir: &Path,
    open_file: &OpenFile,
    found: &Found,
    theme: &Theme,
) -> AnyElement {
    let text = markdown::Text {
        text: text.to_string(),
        spans: Vec::new(),
    };
    render_styled(id.into(), &text, dir, open_file, Some(found), theme, false)
}

// A block's (or table cell's) text with its inline styles, selectable; links are clickable.
fn render_text(
    id: ElementId,
    text: &markdown::Text,
    dir: &Path,
    open_file: &OpenFile,
    found: Option<&Found>,
    theme: &Theme,
) -> AnyElement {
    render_styled(id, text, dir, open_file, found, theme, true)
}

fn render_styled(
    id: ElementId,
    text: &markdown::Text,
    dir: &Path,
    open_file: &OpenFile,
    found: Option<&Found>,
    theme: &Theme,
    selectable_text: bool,
) -> AnyElement {
    let link_style = HighlightStyle {
        color: Some(rgb(theme.markdown_link).into()),
        underline: Some(UnderlineStyle {
            thickness: px(1.),
            color: None,
            wavy: false,
        }),
        ..Default::default()
    };
    // Found paths count once known to be files; the others are looked up as the view sees fit.
    let links: Vec<_> = markdown::link_ranges(text, found.map(|found| &found.ids[..]))
        .into_iter()
        .filter_map(|(range, target)| match target {
            Target::File { path, lines } => {
                let file = found?.files.borrow_mut().get(&path)?;
                Some((range, Click::File(file, lines)))
            }
            Target::Url(url) => Some((range, Click::Url(url))),
            Target::Task(id) => Some((range, Click::Task(id))),
        })
        .collect();
    let styles = text.spans.iter().filter_map(|(range, style)| {
        let highlight = match style {
            Style::Bold => HighlightStyle {
                font_weight: Some(FontWeight::BOLD),
                ..Default::default()
            },
            Style::Italic => HighlightStyle {
                font_style: Some(FontStyle::Italic),
                ..Default::default()
            },
            Style::Strike => HighlightStyle {
                strikethrough: Some(StrikethroughStyle {
                    thickness: px(1.),
                    color: None,
                }),
                ..Default::default()
            },
            Style::Code => HighlightStyle {
                background_color: Some(rgb(theme.markdown_code_bg).into()),
                ..Default::default()
            },
            // Styled with the other links, below.
            Style::Link(_) => return None,
        };
        Some((range.clone(), highlight))
    });
    let link_styles = (links.iter()).map(|(range, _)| (range.clone(), link_style));
    // Nested styles (bold in a link) overlap; gpui wants them as separate runs.
    let highlights: Vec<_> = combine_highlights(styles.chain(link_styles), []).collect();
    let ranges: Vec<_> = links.iter().map(|(range, _)| range.clone()).collect();
    let dir = dir.to_path_buf();
    let open_file = open_file.clone();
    let open_task = found.map(|found| found.open_task.clone());
    let click = move |link_ix: usize, window: &mut Window, cx: &mut App| match &links[link_ix].1 {
        Click::Url(url) => match markdown::link_target(url, &dir) {
            Some(LinkTarget::Web(url)) => cx.open_url(&url),
            Some(LinkTarget::File(path)) => open_file(path, None, window, cx),
            None => {}
        },
        Click::File(path, lines) => open_file(path.clone(), lines.clone(), window, cx),
        Click::Task(id) => {
            if let Some(open_task) = &open_task {
                open_task(id.clone(), window, cx);
            }
        }
    };
    if !selectable_text {
        let styled = StyledText::new(text.text.clone()).with_highlights(highlights);
        return match ranges.is_empty() {
            true => styled.into_any_element(),
            false => InteractiveText::new(id, styled)
                .on_click(ranges, click)
                .into_any_element(),
        };
    }
    let styled = selectable(id, text.text.clone()).with_highlights(highlights);
    match ranges.is_empty() {
        true => styled.into_any_element(),
        false => styled.on_click(ranges, click).into_any_element(),
    }
}

// What a link in drawn text does.
enum Click {
    Url(String),
    File(PathBuf, Option<RangeInclusive<u32>>),
    Task(String),
}
