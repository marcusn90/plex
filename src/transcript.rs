//! A Claude Code session's transcript (its JSONL file) as turns: each prompt the user typed
//! with Claude's final answer, and the steps of the turn under way. No gpui.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::Engine;
use serde::Deserialize;

/// One prompt and what Claude answered it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Turn {
    pub prompt: String,
    // Its text after the last tool call; `None` while none came yet (the turn under way, or
    // one interrupted before it said anything).
    pub answer: Option<String>,
    // The tools it ran, as short lines, each done once its result came.
    pub steps: Vec<Step>,
    // Stopped by the user (Esc).
    pub interrupted: bool,
    // The images sent with its prompt (a pasted or dropped one), decoded; only the last
    // `IMAGE_TURNS` turns keep theirs.
    pub images: Vec<Image>,
}

/// An image a prompt was sent with: its MIME type (`image/png`) and bytes.
#[derive(Clone, Debug, PartialEq)]
pub struct Image {
    pub media_type: String,
    pub data: Arc<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub line: String,
    pub done: bool,
    // Claude Code's id for the call, to tick it off when its result comes.
    id: String,
}

// At most this many turns are kept: the node shows a few, its bubbles a few more.
const MAX_TURNS: usize = 50;
// At most this many steps are kept of a turn: the last ones.
const MAX_STEPS: usize = 40;
// Longest prompt / answer kept, in chars; a longer one is cut.
const MAX_TEXT: usize = 20_000;
// Only this many of the latest turns keep their images: they're shown with the latest prompt
// and its bubbles, and they're big.
const IMAGE_TURNS: usize = 10;

// The fields of a transcript line we use; Claude Code writes many more (and many other
// kinds of lines, skipped).
#[derive(Deserialize)]
struct Line {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default, rename = "isMeta")]
    meta: bool,
    // A subagent's lines (older Claude Code wrote them into the parent's file).
    #[serde(default, rename = "isSidechain")]
    sidechain: bool,
    // The summary Claude Code writes after compacting, as a user line.
    #[serde(default, rename = "isCompactSummary")]
    compact: bool,
    #[serde(default)]
    cwd: Option<PathBuf>,
    #[serde(default)]
    message: Option<Message>,
}

#[derive(Deserialize)]
struct Message {
    #[serde(default)]
    content: Content,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Content {
    Text(String),
    Blocks(Vec<serde_json::Value>),
}

impl Default for Content {
    fn default() -> Self {
        Content::Blocks(Vec::new())
    }
}

/// The turns of a transcript as read so far; fed its lines in order.
#[derive(Clone, Debug, Default)]
pub struct Turns {
    pub turns: Vec<Turn>,
    // Prompts read so far, the ones cut off past `MAX_TURNS` too: grows with each new one.
    pub prompts: usize,
    // The turn's text since its last tool call, and whether a tool was called after the last
    // text (then there's no answer yet).
    text: String,
    tool_last: bool,
}

impl Turns {
    /// Takes one line of the transcript; a broken one, or one that isn't a prompt or Claude's,
    /// is skipped.
    pub fn feed(&mut self, line: &str) {
        let Ok(line) = serde_json::from_str::<Line>(line) else {
            return;
        };
        if line.sidechain || line.meta {
            return;
        }
        let Some(message) = line.message else {
            return;
        };
        match line.kind.as_str() {
            "user" if !line.compact => self.user(message.content),
            "assistant" => self.assistant(message.content, line.cwd.as_deref()),
            _ => {}
        }
    }

    fn user(&mut self, content: Content) {
        let blocks = match content {
            Content::Text(text) => vec![serde_json::json!({"type": "text", "text": text})],
            Content::Blocks(blocks) => blocks,
        };
        let mut prompt = Vec::new();
        let mut images = Vec::new();
        for block in &blocks {
            match block["type"].as_str() {
                Some("tool_result") => {
                    let id = block["tool_use_id"].as_str().unwrap_or_default();
                    if let Some(turn) = self.turns.last_mut()
                        && let Some(step) = turn.steps.iter_mut().find(|step| step.id == id)
                    {
                        step.done = true;
                    }
                }
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default().trim();
                    if text.starts_with("[Request interrupted") {
                        self.interrupt();
                    } else if !is_command(text) && !text.is_empty() {
                        prompt.push(text);
                    }
                }
                Some("image") => images.extend(image(&block["source"])),
                _ => {}
            }
        }
        if prompt.is_empty() && images.is_empty() {
            return;
        }
        self.end_turn();
        self.prompts += 1;
        self.turns.push(Turn {
            prompt: cut(&prompt.join("\n\n")),
            images,
            ..Turn::default()
        });
        if self.turns.len() > MAX_TURNS {
            self.turns.remove(0);
        }
        let older = self.turns.len().saturating_sub(IMAGE_TURNS);
        for turn in &mut self.turns[..older] {
            turn.images = Vec::new();
        }
    }

    fn assistant(&mut self, content: Content, cwd: Option<&Path>) {
        let Content::Blocks(blocks) = content else {
            return;
        };
        // Claude answering before any prompt (a resumed session's tail): nothing to put it in.
        let Some(turn) = self.turns.last_mut() else {
            return;
        };
        for block in &blocks {
            match block["type"].as_str() {
                Some("text") => {
                    let text = block["text"].as_str().unwrap_or_default();
                    if text.trim().is_empty() {
                        continue;
                    }
                    // After a tool call, a new text starts the answer afresh.
                    if self.tool_last {
                        self.text.clear();
                        self.tool_last = false;
                    }
                    if !self.text.is_empty() {
                        self.text.push_str("\n\n");
                    }
                    self.text.push_str(text.trim());
                }
                Some("tool_use") => {
                    self.tool_last = true;
                    let name = block["name"].as_str().unwrap_or_default();
                    let line = crate::agent_hook::activity(name, &block["input"], cwd);
                    if let Some(line) = line {
                        turn.steps.push(Step {
                            line,
                            done: false,
                            id: block["id"].as_str().unwrap_or_default().to_string(),
                        });
                        if turn.steps.len() > MAX_STEPS {
                            turn.steps.remove(0);
                        }
                    }
                }
                _ => {}
            }
        }
        turn.answer = (!self.tool_last && !self.text.is_empty()).then(|| cut(&self.text));
    }

    fn interrupt(&mut self) {
        if let Some(turn) = self.turns.last_mut() {
            turn.interrupted = true;
        }
    }

    // A new prompt: the turn before it is over.
    fn end_turn(&mut self) {
        self.text.clear();
        self.tool_last = false;
    }
}

// Claude Code's own lines about a slash command the user ran (`/clear`, its output), which
// are user lines but no prompt.
fn is_command(text: &str) -> bool {
    ["<command-", "<local-command-"]
        .iter()
        .any(|tag| text.starts_with(tag))
}

// An image block's `source`: base64 data and its type; a broken one is skipped.
fn image(source: &serde_json::Value) -> Option<Image> {
    if source["type"].as_str() != Some("base64") {
        return None;
    }
    let data = base64::engine::general_purpose::STANDARD
        .decode(source["data"].as_str()?)
        .ok()?;
    Some(Image {
        media_type: source["media_type"].as_str()?.to_string(),
        data: Arc::new(data),
    })
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(MAX_TEXT) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_string(),
    }
}

/// A transcript read up to some point, read on from there as it grows (`read_on`).
#[derive(Clone, Debug, Default)]
pub struct Reader {
    pub path: PathBuf,
    // Bytes read so far: up to the end of the last whole line.
    offset: u64,
    pub turns: Turns,
}

impl Reader {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            ..Self::default()
        }
    }

    /// Reads what was added to the file since the last read (all of it when it shrank, e.g.
    /// rewritten); false when nothing changed or it can't be read. Does IO.
    pub fn read_on(&mut self) -> bool {
        let Ok(mut file) = std::fs::File::open(&self.path) else {
            return false;
        };
        let Ok(len) = file.metadata().map(|meta| meta.len()) else {
            return false;
        };
        if len < self.offset {
            self.offset = 0;
            self.turns = Turns::default();
        }
        if len == self.offset || file.seek(SeekFrom::Start(self.offset)).is_err() {
            return false;
        }
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return false;
        }
        // A line still being written is read next time, whole.
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else {
            return false;
        };
        for line in bytes[..end].split(|&b| b == b'\n') {
            if let Ok(line) = std::str::from_utf8(line) {
                self.turns.feed(line);
            }
        }
        self.offset += end as u64 + 1;
        true
    }
}

/// Longest summary, in chars.
pub const SUMMARY_MAX: usize = 120;

/// A one-line summary of `answer`: its `TL;DR:` line when it starts with one, else its first
/// sentence, without Markdown, at most `SUMMARY_MAX` chars.
pub fn summary(answer: &str) -> String {
    let mut in_code = false;
    // Its prose lines, Markdown stripped; code blocks, tables and rules left out.
    let lines: Vec<String> = (answer.lines())
        .filter(|line| {
            let fence = line.trim_start().starts_with("```");
            if fence {
                in_code = !in_code;
            }
            !fence && !in_code
        })
        .map(plain)
        .filter(|line| !line.is_empty() && !line.starts_with('|') && !is_rule(line))
        .collect();
    let Some(first) = lines.first() else {
        return String::new();
    };
    let tldr = ["TL;DR:", "TL;DR", "TLDR:"]
        .iter()
        .find_map(|tag| first.strip_prefix(tag))
        .map(str::trim);
    let sentence = match tldr {
        Some(rest) if !rest.is_empty() => rest.to_string(),
        // A `TL;DR:` alone on its line: the line after it.
        Some(_) => lines.get(1).cloned().unwrap_or_default(),
        None => first_sentence(first).to_string(),
    };
    crate::agent_hook::clean_to(&sentence.replace('`', ""), SUMMARY_MAX)
}

fn is_rule(line: &str) -> bool {
    line.len() >= 3 && line.chars().all(|c| matches!(c, '-' | '*' | '_' | ' '))
}

// Words ending in a period that don't end a sentence.
const ABBREVIATIONS: &[&str] = &[
    "e.g.", "i.e.", "etc.", "vs.", "cf.", "approx.", "Mr.", "Mrs.", "Dr.", "St.", "No.",
];

/// `line` up to the end of its first sentence: a `.`, `!` or `?` followed by a space, not in
/// inline code nor ending an abbreviation or an initial; all of it without one.
fn first_sentence(line: &str) -> &str {
    let mut in_code = false;
    let chars: Vec<(usize, char)> = line.char_indices().collect();
    for (ix, &(at, c)) in chars.iter().enumerate() {
        if c == '`' {
            in_code = !in_code;
            continue;
        }
        if in_code || !matches!(c, '.' | '!' | '?' | ':') {
            continue;
        }
        let next = chars.get(ix + 1).map(|&(_, c)| c);
        if next.is_some_and(|c| !c.is_whitespace()) {
            continue;
        }
        let end = at + c.len_utf8();
        // A colon ends it only at the line's end ("Here's what changed:").
        if c == ':' && next.is_some() {
            continue;
        }
        if c == '.' {
            let word = line[..end].rsplit(char::is_whitespace).next().unwrap_or("");
            let word = word.trim_start_matches(['(', '"', '\'']);
            let initial = word.len() == 2 && word.starts_with(char::is_uppercase);
            if ABBREVIATIONS
                .iter()
                .any(|abbr| abbr.eq_ignore_ascii_case(word))
                || initial
            {
                continue;
            }
        }
        return line[..end].trim_end_matches(':');
    }
    line
}

/// `line` without its Markdown: heading / list / quote marks, emphasis and links' targets.
/// Inline code ticks stay, for `first_sentence` to skip what's in them.
fn plain(line: &str) -> String {
    let mut line = line.trim();
    loop {
        let before = line;
        line = line.trim_start_matches('#').trim_start();
        line = line.trim_start_matches('>').trim_start();
        for mark in ["- ", "* ", "+ ", "- [ ] ", "- [x] "] {
            line = line.strip_prefix(mark).unwrap_or(line);
        }
        // "1. " / "2) "
        let digits = line.chars().take_while(char::is_ascii_digit).count();
        if digits > 0
            && line[digits..].starts_with(['.', ')'])
            && line[digits + 1..].starts_with(' ')
        {
            line = line[digits + 1..].trim_start();
        }
        if line == before {
            break;
        }
    }
    // Links: `[text](url)` → `text`.
    let mut out = String::new();
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let after = &rest[open + 1..];
        match after.find("](").and_then(|mid| {
            let close = after[mid + 2..].find(')')?;
            Some((mid, mid + 2 + close))
        }) {
            Some((mid, close)) => {
                out.push_str(&rest[..open]);
                out.push_str(&after[..mid]);
                rest = &after[close + 1..];
            }
            None => {
                out.push_str(&rest[..=open]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out.replace("**", "").replace("__", "").replace('*', "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(lines: &[serde_json::Value]) -> Vec<Turn> {
        let mut turns = Turns::default();
        for line in lines {
            turns.feed(&line.to_string());
        }
        turns.turns
    }

    fn prompt(text: &str) -> serde_json::Value {
        serde_json::json!({"type": "user", "message": {"role": "user", "content": text}})
    }

    fn said(blocks: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"type": "assistant", "cwd": "/repo",
            "message": {"role": "assistant", "content": blocks}})
    }

    fn text(text: &str) -> serde_json::Value {
        said(serde_json::json!([{"type": "text", "text": text}]))
    }

    fn tool(id: &str, path: &str) -> serde_json::Value {
        said(
            serde_json::json!([{"type": "tool_use", "id": id, "name": "Read",
            "input": {"file_path": path}}]),
        )
    }

    fn result(id: &str) -> serde_json::Value {
        serde_json::json!({"type": "user", "message": {"role": "user",
            "content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
    }

    #[test]
    fn a_turn_is_its_prompt_and_the_text_after_its_last_tool_call() {
        let turns = turns(&[
            prompt("Fix the bug"),
            text("Let me look."),
            tool("t1", "/repo/src/a.rs"),
            result("t1"),
            text("Found it."),
            tool("t2", "/repo/src/b.rs"),
            result("t2"),
            text("Fixed the bug."),
            text("Tests pass."),
        ]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].prompt, "Fix the bug");
        assert_eq!(
            turns[0].answer.as_deref(),
            Some("Fixed the bug.\n\nTests pass.")
        );
        let steps: Vec<_> = turns[0]
            .steps
            .iter()
            .map(|s| (&s.line[..], s.done))
            .collect();
        assert_eq!(
            steps,
            [("Reading src/a.rs", true), ("Reading src/b.rs", true)]
        );
    }

    #[test]
    fn the_turn_under_way_has_no_answer_and_its_open_step_not_done() {
        let turns = turns(&[
            prompt("One"),
            text("Done one."),
            prompt("Two"),
            text("Looking."),
            tool("t1", "/repo/x.rs"),
        ]);
        assert_eq!(turns.len(), 2);
        assert_eq!(turns[0].answer.as_deref(), Some("Done one."));
        assert_eq!(turns[1].answer, None);
        assert!(!turns[1].steps[0].done);
    }

    #[test]
    fn tool_results_meta_commands_and_sidechains_are_no_prompts() {
        let turns = turns(&[
            serde_json::json!({"type": "user", "isMeta": true,
                "message": {"content": "<local-command-caveat>x</local-command-caveat>"}}),
            prompt("<command-name>/clear</command-name>"),
            prompt("<local-command-stdout></local-command-stdout>"),
            serde_json::json!({"type": "user", "isSidechain": true, "message": {"content": "sub"}}),
            serde_json::json!({"type": "user", "isCompactSummary": true,
                "message": {"content": "This session is being continued"}}),
            serde_json::json!({"type": "system", "message": {"content": "x"}}),
            prompt("Real one"),
            result("t9"),
            text("Answer."),
        ]);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].prompt, "Real one");
        assert_eq!(turns[0].answer.as_deref(), Some("Answer."));
    }

    #[test]
    fn a_compaction_adds_no_turn_and_keeps_the_ones_before() {
        // The lines Claude Code 2.1 writes for `/compact`, in its order.
        let turns = turns(&[
            prompt("Before"),
            text("Answer before."),
            serde_json::json!({"type": "system", "subtype": "compact_boundary",
                "content": "Conversation compacted"}),
            serde_json::json!({"type": "user", "isCompactSummary": true,
                "isVisibleInTranscriptOnly": true, "message": {"role": "user", "content":
                "This session is being continued from a previous conversation. Summary: …"}}),
            serde_json::json!({"type": "user", "isMeta": true, "message": {"role": "user",
                "content": "<local-command-caveat>The command below was run directly in \
                Claude Code</local-command-caveat>"}}),
            prompt(
                "<command-name>/compact</command-name>\n            \
                <command-message>compact</command-message>\n            \
                <command-args></command-args>",
            ),
            prompt(
                "<local-command-stdout>\u{1b}[2mCompacted (ctrl+o to see full summary)\
                \u{1b}[22m</local-command-stdout>",
            ),
            prompt("After"),
            text("Answer after."),
        ]);
        let prompts: Vec<_> = turns.iter().map(|t| &t.prompt[..]).collect();
        assert_eq!(prompts, ["Before", "After"]);
        assert_eq!(turns[0].answer.as_deref(), Some("Answer before."));
        assert_eq!(turns[1].answer.as_deref(), Some("Answer after."));
    }

    #[test]
    fn an_interrupted_turn_is_marked_and_keeps_what_it_said() {
        let turns = turns(&[
            prompt("Go"),
            text("Starting."),
            tool("t1", "/repo/x.rs"),
            serde_json::json!({"type": "user", "message": {"content":
                [{"type": "text", "text": "[Request interrupted by user for tool use]"}]}}),
            prompt("Stop that"),
            text("Ok."),
        ]);
        assert_eq!(turns.len(), 2);
        assert!(turns[0].interrupted);
        assert_eq!(turns[0].answer, None);
        assert_eq!(turns[1].answer.as_deref(), Some("Ok."));
    }

    #[test]
    fn multi_part_content_joins_its_texts() {
        let turns = turns(&[
            serde_json::json!({"type": "user", "message": {"content": [
                {"type": "text", "text": "[Image #1] look"},
                {"type": "image", "source": {}},
                {"type": "text", "text": "and this"},
            ]}}),
            said(serde_json::json!([
                {"type": "thinking", "thinking": "hm"},
                {"type": "text", "text": "Part one."},
                {"type": "text", "text": "Part two."},
            ])),
        ]);
        assert_eq!(turns[0].prompt, "[Image #1] look\n\nand this");
        assert_eq!(turns[0].answer.as_deref(), Some("Part one.\n\nPart two."));
    }

    #[test]
    fn a_prompt_keeps_its_images_and_only_the_latest_turns_keep_theirs() {
        let with_image = |text: &str| {
            serde_json::json!({"type": "user", "message": {"role": "user", "content": [
                {"type": "text", "text": text},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": "aGk="}},
                {"type": "image", "source": {"type": "base64", "media_type": "image/png",
                    "data": "not base64!"}},
            ]}})
        };
        let one = turns(&[with_image("[Image #1] see this")]);
        assert_eq!(one[0].prompt, "[Image #1] see this");
        // The broken one skipped.
        assert_eq!(
            one[0].images,
            vec![Image {
                media_type: "image/png".into(),
                data: Arc::new(b"hi".to_vec()),
            }]
        );
        let lines: Vec<_> = (0..IMAGE_TURNS + 2)
            .map(|n| with_image(&format!("prompt {n}")))
            .collect();
        let mut read = Turns::default();
        for line in &lines {
            read.feed(&line.to_string());
        }
        assert_eq!(read.prompts, IMAGE_TURNS + 2);
        let kept: Vec<bool> = read.turns.iter().map(|t| !t.images.is_empty()).collect();
        assert_eq!(kept.iter().filter(|kept| **kept).count(), IMAGE_TURNS);
        assert!(!kept[0] && !kept[1] && kept[2]);
    }

    #[test]
    fn a_broken_line_is_skipped() {
        let mut parsed = Turns::default();
        parsed.feed(&prompt("Hi").to_string());
        parsed.feed("{\"type\": \"assistant\", \"mess");
        parsed.feed("not json");
        parsed.feed(&text("Hello.").to_string());
        assert_eq!(parsed.turns.len(), 1);
        assert_eq!(parsed.turns[0].answer.as_deref(), Some("Hello."));
    }

    #[test]
    fn the_reader_reads_on_from_where_it_was_and_waits_for_whole_lines() {
        let dir = std::env::temp_dir().join(format!("plex-transcript-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("t.jsonl");
        let line = |value: serde_json::Value| format!("{value}\n");
        std::fs::write(&path, line(prompt("One")) + &line(text("A."))).unwrap();
        let mut reader = Reader::new(path.clone());
        assert!(reader.read_on());
        assert!(!reader.read_on(), "unchanged");
        assert_eq!(reader.turns.turns.len(), 1);
        // Half a line: not read until it's whole.
        let next = line(prompt("Two"));
        let (half, rest) = next.split_at(10);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        std::io::Write::write_all(&mut file, half.as_bytes()).unwrap();
        reader.read_on();
        assert_eq!(reader.turns.turns.len(), 1);
        std::io::Write::write_all(&mut file, rest.as_bytes()).unwrap();
        assert!(reader.read_on());
        assert_eq!(reader.turns.turns[1].prompt, "Two");
        // Rewritten shorter: read again from the start.
        std::fs::write(&path, line(prompt("New"))).unwrap();
        assert!(reader.read_on());
        let prompts: Vec<_> = reader.turns.turns.iter().map(|t| &t.prompt[..]).collect();
        assert_eq!(prompts, ["New"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn summary_is_the_first_sentence() {
        assert_eq!(summary("Fixed it. Then more."), "Fixed it.");
        assert_eq!(summary("Done! Next."), "Done!");
        assert_eq!(summary("Why? Because."), "Why?");
        assert_eq!(summary("No period at all"), "No period at all");
    }

    #[test]
    fn summary_skips_abbreviations_decimals_and_code() {
        assert_eq!(
            summary("Use a helper, e.g. the one in x. Then go."),
            "Use a helper, e.g. the one in x."
        );
        assert_eq!(
            summary("It's 3.5 times faster. Yes."),
            "It's 3.5 times faster."
        );
        assert_eq!(summary("Call `a. b()` first. Then."), "Call a. b() first.");
        assert_eq!(summary("Read src/x.rs now. Ok."), "Read src/x.rs now.");
        assert_eq!(
            summary("Ask J. Smith about it. Ok."),
            "Ask J. Smith about it."
        );
    }

    #[test]
    fn summary_ends_at_the_line_and_skips_code_blocks() {
        assert_eq!(summary("Fixed the bug\n. Next"), "Fixed the bug");
        assert_eq!(summary("\n\n## Summary\n\nMore. Text."), "Summary");
        assert_eq!(
            summary("```rust\nlet x = 1. y;\n```\nIt sets x. More."),
            "It sets x."
        );
        assert_eq!(summary("Here's what changed:\n- a"), "Here's what changed");
        assert_eq!(summary(""), "");
        assert_eq!(summary("```\ncode\n```"), "");
    }

    #[test]
    fn summary_strips_markdown() {
        assert_eq!(
            summary("- **Bold** and [a link](http://x) here. More."),
            "Bold and a link here."
        );
        assert_eq!(summary("1. First step. Second."), "First step.");
        assert_eq!(summary("> quoted *word*. x"), "quoted word.");
    }

    #[test]
    fn summary_prefers_a_tldr_line() {
        assert_eq!(
            summary("TL;DR: Renamed the module, tests pass.\n\nLong. Text."),
            "Renamed the module, tests pass."
        );
        assert_eq!(summary("**TL;DR:** Short one\nRest"), "Short one");
        assert_eq!(
            summary("TL;DR:\nOn the next line. Yes"),
            "On the next line. Yes"
        );
    }

    #[test]
    fn summary_is_capped() {
        let long = "word ".repeat(100);
        let summary = summary(&long);
        assert_eq!(summary.chars().count(), SUMMARY_MAX);
        assert!(summary.ends_with('…'));
    }
}
