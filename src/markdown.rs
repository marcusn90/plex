//! Markdown parsed (pulldown-cmark) into a flat list of blocks with styled text, which the file
//! preview and the PR description's preview draw (`markdown_view.rs`); no gpui.

use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// A styled range of a `Text`, in bytes. Ranges may nest (bold inside a link).
#[derive(Clone, Debug, PartialEq)]
pub enum Style {
    Bold,
    Italic,
    Strike,
    Code,
    Link(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    pub text: String,
    pub spans: Vec<(Range<usize>, Style)>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Block {
    Heading {
        level: u8,
        text: Text,
    },
    Paragraph(Text),
    // `depth` 0 is a top-level item; `marker` is "•", "3." or "" for an item's later paragraphs.
    ListItem {
        depth: usize,
        marker: String,
        text: Text,
    },
    // Any text inside a block quote, flattened to its paragraphs.
    Quote(Text),
    Code(String),
    Rule,
    TableRow {
        header: bool,
        cells: Vec<Text>,
    },
}

/// The blocks of a Markdown document.
pub fn parse(source: &str) -> Vec<Block> {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut p = Builder::default();
    for event in Parser::new_ext(source, options) {
        p.event(event);
    }
    p.flush();
    p.blocks
}

#[derive(Default)]
struct Builder {
    blocks: Vec<Block>,
    // Text of the block being read.
    text: Text,
    // Start offsets and styles of the open inline tags.
    open: Vec<(usize, Style)>,
    // Next number of each open list (`None` for bullets).
    lists: Vec<Option<u64>>,
    // Marker of the item whose text hasn't been flushed yet.
    item: Option<String>,
    quote: usize,
    code: Option<String>,
    table_cells: Option<Vec<Text>>,
    table_header: bool,
}

impl Builder {
    fn event(&mut self, event: Event) {
        if let Some(code) = &mut self.code {
            match event {
                Event::Text(text) => code.push_str(&text),
                Event::End(TagEnd::CodeBlock) => {
                    let code = self.code.take().unwrap_or_default();
                    self.blocks
                        .push(Block::Code(code.trim_end_matches('\n').to_string()));
                }
                _ => {}
            }
            return;
        }
        match event {
            Event::Start(tag) => self.start(tag),
            Event::End(tag) => self.end(tag),
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                self.text.text.push_str(&text)
            }
            Event::Code(code) => {
                let start = self.text.text.len();
                self.text.text.push_str(&code);
                let end = self.text.text.len();
                self.text.spans.push((start..end, Style::Code));
            }
            Event::SoftBreak => self.text.text.push(' '),
            Event::HardBreak => self.text.text.push('\n'),
            Event::Rule => {
                self.flush();
                self.blocks.push(Block::Rule);
            }
            Event::TaskListMarker(done) => {
                self.text.text.push_str(if done { "[x] " } else { "[ ] " })
            }
            // Math, footnotes and the like aren't enabled; anything left shows as nothing.
            _ => {}
        }
    }

    fn start(&mut self, tag: Tag) {
        let at = self.text.text.len();
        match tag {
            // The language isn't used yet (no highlighting), only the code.
            Tag::CodeBlock(_) => {
                self.flush();
                self.code = Some(String::new());
            }
            Tag::List(start) => {
                // The parent item's text comes before its nested list.
                self.flush();
                self.lists.push(start);
            }
            Tag::Item => {
                self.flush();
                let marker = match self.lists.last_mut() {
                    Some(Some(number)) => {
                        let marker = format!("{number}.");
                        *number += 1;
                        marker
                    }
                    _ => "•".to_string(),
                };
                self.item = Some(marker);
            }
            Tag::BlockQuote(_) => {
                self.flush();
                self.quote += 1;
            }
            Tag::TableHead => {
                self.table_cells = Some(Vec::new());
                self.table_header = true;
            }
            Tag::TableRow => {
                self.table_cells = Some(Vec::new());
                self.table_header = false;
            }
            Tag::TableCell => self.text = Text::default(),
            Tag::Strong => self.open.push((at, Style::Bold)),
            Tag::Emphasis => self.open.push((at, Style::Italic)),
            Tag::Strikethrough => self.open.push((at, Style::Strike)),
            Tag::Link { dest_url, .. } => self.open.push((at, Style::Link(dest_url.to_string()))),
            // An image shows its alt text, linked to the image.
            Tag::Image { dest_url, .. } => self.open.push((at, Style::Link(dest_url.to_string()))),
            _ => {}
        }
    }

    fn end(&mut self, tag: TagEnd) {
        match tag {
            TagEnd::Heading(level) => {
                let text = std::mem::take(&mut self.text);
                self.blocks.push(Block::Heading {
                    level: level as u8,
                    text,
                });
            }
            TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock => self.flush(),
            TagEnd::List(_) => {
                self.flush();
                self.lists.pop();
            }
            TagEnd::BlockQuote(_) => {
                self.flush();
                self.quote = self.quote.saturating_sub(1);
            }
            TagEnd::TableCell => {
                let cell = std::mem::take(&mut self.text);
                if let Some(cells) = &mut self.table_cells {
                    cells.push(cell);
                }
            }
            TagEnd::TableHead | TagEnd::TableRow => {
                if let Some(cells) = self.table_cells.take() {
                    self.blocks.push(Block::TableRow {
                        header: self.table_header,
                        cells,
                    });
                }
            }
            TagEnd::Strong
            | TagEnd::Emphasis
            | TagEnd::Strikethrough
            | TagEnd::Link
            | TagEnd::Image => {
                if let Some((start, style)) = self.open.pop() {
                    let end = self.text.text.len();
                    if end > start {
                        self.text.spans.push((start..end, style));
                    }
                }
            }
            _ => {}
        }
    }

    // Ends the text block being read, if it has any text.
    fn flush(&mut self) {
        let text = std::mem::take(&mut self.text);
        let marker = self.item.take();
        if text.text.trim().is_empty() {
            // An item with no text of its own (e.g. just a nested list) keeps its marker.
            if let Some(marker) = marker {
                self.item = Some(marker);
            }
            return;
        }
        let block = if self.quote > 0 {
            Block::Quote(text)
        } else if !self.lists.is_empty() {
            Block::ListItem {
                depth: self.lists.len() - 1,
                marker: marker.unwrap_or_default(),
                text,
            }
        } else {
            Block::Paragraph(text)
        };
        self.blocks.push(block);
    }
}

/// Where a clicked link leads.
#[derive(Debug, PartialEq)]
pub enum LinkTarget {
    Web(String),
    File(PathBuf),
}

/// A link's target: web and mail links as they are, other links as an existing file relative
/// to `dir` (the Markdown file's folder). Anchors and other schemes lead nowhere.
pub fn link_target(url: &str, dir: &Path) -> Option<LinkTarget> {
    let lower = url.to_ascii_lowercase();
    if ["http://", "https://", "mailto:"]
        .iter()
        .any(|scheme| lower.starts_with(scheme))
    {
        return Some(LinkTarget::Web(url.to_string()));
    }
    // Any other scheme (`file:`, `javascript:`, …) isn't followed.
    if url.is_empty() || url.starts_with('#') || url.contains("://") || lower.contains(':') {
        return None;
    }
    let path = url.split('#').next()?;
    let path = dir.join(path).canonicalize().ok()?;
    path.is_file().then_some(LinkTarget::File(path))
}

/// What a clickable range of a `Text` leads to.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    // A Markdown link's URL (`link_target` says where it goes).
    Url(String),
    // A path found in the text (`link::find_paths`), not resolved yet.
    File {
        path: String,
        lines: Option<RangeInclusive<u32>>,
    },
    // One of the workspace's task ids.
    Task(String),
}

/// `text`'s clickable ranges (bytes), in order and never overlapping: its Markdown links, and
/// with `ids` (`None`: links only) the task ids and paths found in the rest, inline code
/// included. A Markdown link wins over what's inside it, and a task id over a path.
pub fn link_ranges(text: &Text, ids: Option<&[String]>) -> Vec<(Range<usize>, Target)> {
    let mut found: Vec<(Range<usize>, Target)> = (text.spans.iter())
        .filter_map(|(range, style)| match style {
            Style::Link(url) => Some((range.clone(), Target::Url(url.clone()))),
            _ => None,
        })
        .collect();
    if let Some(ids) = ids {
        let chars: Vec<char> = text.text.chars().collect();
        // Byte offset of each char column, and of the end.
        let bytes: Vec<usize> = (text.text.char_indices().map(|(at, _)| at))
            .chain([text.text.len()])
            .collect();
        let to_bytes = |cols: &Range<usize>| bytes[cols.start]..bytes[cols.end];
        let ids_found = crate::link::find_ids(&chars, ids)
            .into_iter()
            .map(|(cols, id)| (to_bytes(&cols), Target::Task(id)));
        let paths = crate::link::find_paths(&chars).into_iter().map(|link| {
            let target = Target::File {
                path: link.path,
                lines: link.lines,
            };
            (to_bytes(&link.cols), target)
        });
        // Each taken unless it overlaps one taken before it: links, then ids, then paths.
        for (range, target) in ids_found.chain(paths).collect::<Vec<_>>() {
            let overlaps =
                (found.iter()).any(|(taken, _)| range.start < taken.end && taken.start < range.end);
            if !overlaps {
                found.push((range, target));
            }
        }
    }
    // Nested links (an image in a link) keep the outer one: longest first at a start.
    found.sort_by_key(|(range, _)| (range.start, std::cmp::Reverse(range.end)));
    found.dedup_by(|later, kept| later.0.start < kept.0.end);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Text {
        Text {
            text: text.into(),
            spans: Vec::new(),
        }
    }

    #[test]
    fn parses_headings_paragraphs_rules_and_code() {
        let blocks = parse("# Title\n\nSome\ntext.\n\n---\n\n```rust\nfn a() {}\n\n```\n## Sub");
        assert_eq!(
            blocks,
            vec![
                Block::Heading {
                    level: 1,
                    text: text("Title")
                },
                Block::Paragraph(text("Some text.")),
                Block::Rule,
                Block::Code("fn a() {}".into()),
                Block::Heading {
                    level: 2,
                    text: text("Sub")
                },
            ]
        );
    }

    #[test]
    fn inline_styles_are_ranges_of_the_text() {
        let blocks = parse("a **bold _both_** `code` ~~gone~~ [link](https://x.dev)");
        let Block::Paragraph(t) = &blocks[0] else {
            panic!("{blocks:?}")
        };
        assert_eq!(t.text, "a bold both code gone link");
        let styled: Vec<_> = t
            .spans
            .iter()
            .map(|(range, style)| (&t.text[range.clone()], style.clone()))
            .collect();
        assert_eq!(
            styled,
            vec![
                ("both", Style::Italic),
                ("bold both", Style::Bold),
                ("code", Style::Code),
                ("gone", Style::Strike),
                ("link", Style::Link("https://x.dev".into())),
            ]
        );
    }

    #[test]
    fn lists_have_depth_and_markers() {
        let blocks = parse("- one\n  - nested\n- [x] done\n\n3. three\n4. four\n");
        let items: Vec<_> = blocks
            .iter()
            .map(|block| match block {
                Block::ListItem {
                    depth,
                    marker,
                    text,
                } => (*depth, marker.as_str(), text.text.as_str()),
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(
            items,
            vec![
                (0, "•", "one"),
                (1, "•", "nested"),
                (0, "•", "[x] done"),
                (0, "3.", "three"),
                (0, "4.", "four"),
            ]
        );
    }

    #[test]
    fn loose_list_items_keep_later_paragraphs_unmarked() {
        let blocks = parse("1. first\n\n   more\n\n2. second\n");
        assert_eq!(
            blocks,
            vec![
                Block::ListItem {
                    depth: 0,
                    marker: "1.".into(),
                    text: text("first")
                },
                Block::ListItem {
                    depth: 0,
                    marker: "".into(),
                    text: text("more")
                },
                Block::ListItem {
                    depth: 0,
                    marker: "2.".into(),
                    text: text("second")
                },
            ]
        );
    }

    #[test]
    fn quotes_and_tables() {
        let blocks = parse("> quoted\n> line\n\n| a | b |\n|---|---|\n| 1 | **2** |\n");
        assert_eq!(blocks[0], Block::Quote(text("quoted line")));
        assert_eq!(
            blocks[1],
            Block::TableRow {
                header: true,
                cells: vec![text("a"), text("b")]
            }
        );
        let Block::TableRow { header, cells } = &blocks[2] else {
            panic!("{blocks:?}")
        };
        assert!(!header);
        assert_eq!(cells[1].text, "2");
        assert_eq!(cells[1].spans, vec![(0..1, Style::Bold)]);
    }

    #[test]
    fn links_lead_to_web_pages_or_existing_files() {
        let dir = std::env::temp_dir().join(format!("plex-md-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/a.md"), "").unwrap();
        let dir = dir.canonicalize().unwrap();
        assert_eq!(
            link_target("https://x.dev/a", &dir),
            Some(LinkTarget::Web("https://x.dev/a".into()))
        );
        assert_eq!(
            link_target("docs/a.md#part", &dir),
            Some(LinkTarget::File(dir.join("docs/a.md")))
        );
        assert_eq!(link_target("docs/missing.md", &dir), None);
        assert_eq!(link_target("docs", &dir), None);
        assert_eq!(link_target("#part", &dir), None);
        assert_eq!(link_target("javascript:alert(1)", &dir), None);
        assert_eq!(link_target("file:///etc/hosts", &dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn link_ranges_merge_links_ids_and_paths_without_overlaps() {
        let ids = vec!["t-1".to_string(), "a.rs".to_string()];
        let parsed =
            parse("See [src/x.rs:3](src/x.rs), `src/foo.rs:12-14`, t-1 and a.rs. é b/c.md");
        let Block::Paragraph(t) = &parsed[0] else {
            panic!("{parsed:?}");
        };
        let found: Vec<(&str, Target)> = link_ranges(t, Some(&ids))
            .into_iter()
            .map(|(range, target)| (&t.text[range], target))
            .collect();
        let file = |path: &str, lines| Target::File {
            path: path.into(),
            lines,
        };
        assert_eq!(
            found,
            vec![
                // The link wins over the path in its text.
                ("src/x.rs:3", Target::Url("src/x.rs".into())),
                // Inline code counts, with its line range.
                ("src/foo.rs:12-14", file("src/foo.rs", Some(12..=14))),
                ("t-1", Target::Task("t-1".into())),
                // A task id that looks like a file name is the task.
                ("a.rs", Target::Task("a.rs".into())),
                // Byte ranges after a multi-byte char.
                ("b/c.md", file("b/c.md", None)),
            ]
        );
        // Off: the Markdown links only, as before.
        assert_eq!(
            link_ranges(t, None),
            vec![(4..14, Target::Url("src/x.rs".into()))]
        );
    }
}
