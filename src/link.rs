//! Finds file paths like `src/main.rs:12:5` or `src/main.rs:12-20`, and task ids, in terminal
//! text, to open them on click. No gpui.

use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::path::{Path, PathBuf};

/// A path found in a line of text, with the lines (and column) it points at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathLink {
    // Columns (chars) of the line the link covers, `:line:col` included.
    pub cols: Range<usize>,
    pub path: String,
    // 1-based; a single line unless written as a range (`:12-20`).
    pub lines: Option<RangeInclusive<u32>>,
    pub column: Option<u32>,
}

/// The path under column `col` of `text`, if the word there looks like one: it has a `/` or a
/// file extension, optionally followed by `:line`, `:line:col` or `:first-last`. URLs don't
/// count.
pub fn find_path(text: &[char], col: usize) -> Option<PathLink> {
    if col >= text.len() || is_separator(text[col]) {
        return None;
    }
    let start = text[..col]
        .iter()
        .rposition(|&ch| is_separator(ch))
        .map_or(0, |ix| ix + 1);
    let mut end = text[col..]
        .iter()
        .position(|&ch| is_separator(ch))
        .map_or(text.len(), |ix| col + ix);
    // Sentence punctuation after the path, e.g. "see src/main.rs:12."
    while end > start && matches!(text[end - 1], '.' | ',' | ':' | ';' | '!' | '?') {
        end -= 1;
    }
    if col >= end {
        return None;
    }
    let word: String = text[start..end].iter().collect();
    if word.contains("://") {
        return None;
    }

    let (path, lines, column) = match line_range(&word) {
        Some((path, lines)) => (path, Some(lines), None),
        None => {
            // Up to two trailing numbers: `path:line` or `path:line:col`.
            let mut path = word.as_str();
            let mut numbers = Vec::new();
            while numbers.len() < 2 {
                let Some((rest, number)) = path.rsplit_once(':') else {
                    break;
                };
                let Ok(number) = number.parse::<u32>() else {
                    break;
                };
                numbers.insert(0, number);
                path = rest;
            }
            let lines = numbers.first().map(|&line| line..=line);
            (path, lines, numbers.get(1).copied())
        }
    };
    if !looks_like_path(path) {
        return None;
    }
    Some(PathLink {
        cols: start..end,
        path: path.to_string(),
        lines,
        column,
    })
}

/// Every path in `text` (as `find_path` sees them), left to right.
pub fn find_paths(text: &[char]) -> Vec<PathLink> {
    let mut links = Vec::new();
    let mut col = 0;
    while col < text.len() {
        if is_separator(text[col]) {
            col += 1;
            continue;
        }
        let word_end = text[col..]
            .iter()
            .position(|&ch| is_separator(ch))
            .map_or(text.len(), |ix| col + ix);
        links.extend(find_path(text, col));
        col = word_end;
    }
    links
}

/// Every word of `text` that is one of `ids` (a task id), left to right: its columns and id.
/// A word is a run of the characters ids are made of (letters, digits, `.`, `_`, `-`), so
/// `canvas-arrange` in "(`canvas-arrange`)," counts, without the sentence's last dot.
pub fn find_ids(text: &[char], ids: &[String]) -> Vec<(Range<usize>, String)> {
    let id_char = |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-');
    let mut found = Vec::new();
    let mut col = 0;
    while col < text.len() {
        if !id_char(text[col]) {
            col += 1;
            continue;
        }
        let start = col;
        while col < text.len() && id_char(text[col]) {
            col += 1;
        }
        let mut end = col;
        while end > start && matches!(text[end - 1], '.' | '-') {
            end -= 1;
        }
        let word: String = text[start..end].iter().collect();
        if ids.contains(&word) {
            found.push((start..end, word));
        }
    }
    found
}

// `path:first-last`, split into the path and the lines (in order, whichever way written).
fn line_range(word: &str) -> Option<(&str, RangeInclusive<u32>)> {
    let (path, range) = word.rsplit_once(':')?;
    let (first, last) = range.split_once('-')?;
    let (first, last) = (first.parse::<u32>().ok()?, last.parse::<u32>().ok()?);
    Some((path, first.min(last)..=first.max(last)))
}

/// The file `path` refers to, relative to `cwd` (or `~`), if it exists. Does IO.
pub fn resolve(path: &str, cwd: Option<&Path>) -> Option<PathBuf> {
    let path = match path.strip_prefix("~/") {
        Some(rest) => crate::paths::home_dir()?.join(rest),
        None => PathBuf::from(path),
    };
    let path = if path.is_absolute() {
        path
    } else {
        cwd?.join(path)
    };
    let path = path.canonicalize().ok()?;
    path.is_file().then_some(path)
}

/// Which paths found in text are files, resolved (`resolve`) against one folder off the UI
/// thread: a path not looked up yet isn't one until then, noted for the view to look up.
#[derive(Default)]
pub struct Files {
    // `None`: not a file, or being looked up.
    known: HashMap<String, Option<PathBuf>>,
    missing: Vec<String>,
}

impl Files {
    /// The file `path` is, if known to be one; else noted to look up.
    pub fn get(&mut self, path: &str) -> Option<PathBuf> {
        match self.known.get(path) {
            Some(file) => file.clone(),
            None => {
                if !self.missing.iter().any(|missing| missing == path) {
                    self.missing.push(path.to_string());
                }
                None
            }
        }
    }

    /// The paths to look up, from now on looked up (not files until `set`).
    pub fn take_missing(&mut self) -> Vec<String> {
        let missing = std::mem::take(&mut self.missing);
        for path in &missing {
            self.known.insert(path.clone(), None);
        }
        missing
    }

    /// What `path` was found to be.
    pub fn set(&mut self, path: String, file: Option<PathBuf>) {
        self.known.insert(path, file);
    }
}

// Ends a word: spaces and the quotes / brackets paths usually sit in, e.g. `Read(src/main.rs)`.
fn is_separator(ch: char) -> bool {
    ch.is_whitespace()
        || matches!(
            ch,
            '"' | '\'' | '`' | '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | ',' | ';' | '|'
        )
}

// A `/` (but not only slashes), or a short extension with a letter after a name.
fn looks_like_path(path: &str) -> bool {
    if path.chars().all(|ch| ch == '/' || ch == '.') {
        return false;
    }
    if path.contains('/') {
        return true;
    }
    match path.rsplit_once('.') {
        Some((name, ext)) => {
            !name.is_empty()
                && (1..=10).contains(&ext.len())
                && ext.chars().all(|ch| ch.is_ascii_alphanumeric())
                // Not a number like `1.5`.
                && ext.chars().any(|ch| ch.is_ascii_alphabetic())
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_task_ids_as_whole_words() {
        let ids = vec!["canvas-arrange".to_string(), "t-d093".to_string()];
        let text: Vec<char> =
            "Arrange (canvas-arrange): after t-d093. Not canvas-arranged or xt-d093"
                .chars()
                .collect();
        assert_eq!(
            find_ids(&text, &ids),
            vec![
                (9..23, "canvas-arrange".to_string()),
                (32..38, "t-d093".to_string()),
            ]
        );
        assert!(find_ids(&text, &[]).is_empty());
    }

    fn find(text: &str, col: usize) -> Option<PathLink> {
        let chars: Vec<char> = text.chars().collect();
        find_path(&chars, col)
    }

    #[test]
    fn finds_path_with_line_and_column() {
        let text = "error at src/main.rs:12:5 here";
        let found = Some(PathLink {
            cols: 9..25,
            path: "src/main.rs".into(),
            lines: Some(12..=12),
            column: Some(5),
        });
        // Anywhere on the link, `:12:5` included.
        assert_eq!(find(text, 9), found);
        assert_eq!(find(text, 15), found);
        assert_eq!(find(text, 24), found);
        assert_eq!(find(text, 8), None);
        assert_eq!(find(text, 26), None);
    }

    #[test]
    fn finds_path_inside_brackets_and_quotes() {
        assert_eq!(find("Read(src/lib.rs)", 6).unwrap().path, "src/lib.rs");
        assert_eq!(find("see `Cargo.toml`.", 6).unwrap().path, "Cargo.toml");
        let link = find("in src/a.rs:3.", 4).unwrap();
        assert_eq!((link.path.as_str(), link.lines), ("src/a.rs", Some(3..=3)));
    }

    #[test]
    fn finds_path_with_line_range() {
        let text = "see web/src/nav-drawer.tsx:75-83 now";
        let link = find(text, 6).unwrap();
        assert_eq!(link.path, "web/src/nav-drawer.tsx");
        assert_eq!(link.lines, Some(75..=83));
        assert_eq!(link.column, None);
        assert_eq!(link.cols, 4..32);
        // Backwards, still in order; a range that isn't one leaves just the path.
        assert_eq!(find("a.rs:9-3", 0).unwrap().lines, Some(3..=9));
        let link = find("a.rs:3-x", 0);
        assert_eq!(link, None);
    }

    #[test]
    fn ignores_words_that_are_not_paths() {
        assert_eq!(find("hello world", 2), None);
        assert_eq!(find("visit https://example.com/a.rs", 10), None);
        assert_eq!(find("ratio 1.5 now", 7), None);
        assert_eq!(find("a / b", 2), None);
        assert_eq!(find("...", 1), None);
        // A trailing dot is punctuation, not part of the path.
        assert_eq!(find("done.", 4), None);
    }

    #[test]
    fn finds_every_path_in_a_line() {
        let chars: Vec<char> = "e.g. src/a.rs:42, (b/c.rs) and done. Cargo.toml"
            .chars()
            .collect();
        let found: Vec<(String, std::ops::Range<usize>)> = find_paths(&chars)
            .into_iter()
            .map(|link| (link.path, link.cols))
            .collect();
        // `e.g` looks like a file name; only resolving it tells it apart.
        assert_eq!(
            found,
            [
                ("e.g".to_string(), 0..3),
                ("src/a.rs".to_string(), 5..16),
                ("b/c.rs".to_string(), 19..25),
                ("Cargo.toml".to_string(), 37..47),
            ]
        );
    }

    #[test]
    fn resolves_relative_to_cwd_and_needs_a_file() {
        let dir = std::env::temp_dir().join(format!("plex-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}").unwrap();
        let file = dir.join("src/main.rs").canonicalize().unwrap();

        assert_eq!(resolve("src/main.rs", Some(&dir)), Some(file.clone()));
        assert_eq!(resolve(file.to_str().unwrap(), None), Some(file));
        assert_eq!(resolve("src", Some(&dir)), None);
        assert_eq!(resolve("src/missing.rs", Some(&dir)), None);
        assert_eq!(resolve("src/main.rs", None), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn files_note_unknown_paths_once_until_set() {
        let mut files = Files::default();
        assert_eq!(files.get("a.rs"), None);
        assert_eq!(files.get("a.rs"), None);
        assert_eq!(files.take_missing(), vec!["a.rs".to_string()]);
        // Being looked up: not noted again.
        assert_eq!(files.get("a.rs"), None);
        assert!(files.take_missing().is_empty());
        files.set("a.rs".into(), Some(PathBuf::from("/x/a.rs")));
        assert_eq!(files.get("a.rs"), Some(PathBuf::from("/x/a.rs")));
    }
}
