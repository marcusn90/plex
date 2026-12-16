//! Draws `markdown::` blocks: shared by the file preview's Markdown mode and the PR panel's
//! description preview.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, App, ElementId, FontStyle, FontWeight, HighlightStyle, InteractiveText, Rems,
    StrikethroughStyle, StyledText, UnderlineStyle, combine_highlights, div, prelude::*, px, rems,
    rgb,
};

use crate::markdown::{self, Block, LinkTarget, Style};
use crate::theme::Theme;

const FONT_SIZE: Rems = Rems(0.8125);

/// Called with the file a clicked relative link leads to; web links open in the browser.
pub type OpenFile = Rc<dyn Fn(PathBuf, &mut App)>;

/// Block `ix`; its relative links resolve against `dir`.
pub fn render_block(
    ix: usize,
    block: &Block,
    dir: &Path,
    open_file: &OpenFile,
    theme: &Theme,
) -> AnyElement {
    let text =
        |cell: usize, text: &markdown::Text| render_text(ix, cell, text, dir, open_file, theme);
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
                .child(code.replace('\t', "    ")),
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

// A block's (or table cell's) text with its inline styles; links are clickable.
fn render_text(
    block: usize,
    cell: usize,
    text: &markdown::Text,
    dir: &Path,
    open_file: &OpenFile,
    theme: &Theme,
) -> AnyElement {
    let styles = text.spans.iter().map(|(range, style)| {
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
            Style::Link(_) => HighlightStyle {
                color: Some(rgb(theme.markdown_link).into()),
                underline: Some(UnderlineStyle {
                    thickness: px(1.),
                    color: None,
                    wavy: false,
                }),
                ..Default::default()
            },
        };
        (range.clone(), highlight)
    });
    // Nested styles (bold in a link) overlap; gpui wants them as separate runs.
    let highlights: Vec<_> = combine_highlights(styles, []).collect();
    let styled = StyledText::new(text.text.clone()).with_highlights(highlights);
    let links: Vec<_> = text
        .spans
        .iter()
        .filter_map(|(range, style)| match style {
            Style::Link(url) => Some((range.clone(), url.clone())),
            _ => None,
        })
        .collect();
    if links.is_empty() {
        return styled.into_any_element();
    }
    let dir = dir.to_path_buf();
    let open_file = open_file.clone();
    let ranges = links.iter().map(|(range, _)| range.clone()).collect();
    let id = ElementId::NamedInteger(format!("markdown-text-{block}").into(), cell as u64);
    InteractiveText::new(id, styled)
        .on_click(ranges, move |link_ix, _, cx| {
            match markdown::link_target(&links[link_ix].1, &dir) {
                Some(LinkTarget::Web(url)) => cx.open_url(&url),
                Some(LinkTarget::File(path)) => open_file(path, cx),
                None => {}
            }
        })
        .into_any_element()
}
