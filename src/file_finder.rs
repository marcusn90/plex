//! File finder: a search box over a repo's files (`git ls-files`), fuzzy matched as you type;
//! ↑/↓ pick, ↩ opens, esc dismisses. Shown by the file preview.

use std::ops::Range;
use std::path::{Component, Path, PathBuf};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, MouseButton,
    Render, ScrollStrategy, Task, UniformListScrollHandle, Window, div, prelude::*, rems, rgb,
    uniform_list,
};

use crate::git;
use crate::text_input::{self, Changed, TextInput};
use crate::theme::Theme;

// In rems.
const ROW_HEIGHT: f32 = 1.5;
const MAX_ROWS: usize = 12;

pub enum FinderEvent {
    /// A file was picked: its absolute path, inside the repo.
    Open(PathBuf),
    Dismiss,
}

pub struct FileFinder {
    input: Entity<TextInput>,
    // Repo root the files are relative to; `None` until listed.
    root: Option<PathBuf>,
    files: Vec<String>,
    // Indices into `files` of those matching the query, best first.
    matches: Vec<usize>,
    // Index into `matches`.
    selected: usize,
    error: Option<String>,
    scroll: UniformListScrollHandle,
    _load: Task<()>,
}

impl EventEmitter<FinderEvent> for FileFinder {}

impl FileFinder {
    /// Lists the files of the repo `dir` is in (in the background) and focuses the search box.
    pub fn new(dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(false, "Search files…", cx));
        input.focus_handle(cx).focus(window);
        cx.subscribe(&input, |this, _, _: &Changed, cx| this.update_matches(cx))
            .detach();
        let list = cx.background_spawn(async move {
            let root = git::repo_root(&dir)?;
            let mut files = git::files(&root)?;
            // Git output is untrusted: drop anything that would lead outside the repo.
            files.retain(|file| {
                inside(&root, file).is_some_and(|path| resolves_inside(&root, &path))
            });
            Ok::<_, String>((root, files))
        });
        let load = cx.spawn(async move |this, cx| {
            let result = list.await;
            let _ = this.update(cx, |this, cx| {
                match result {
                    Ok((root, files)) => {
                        this.root = Some(root);
                        this.files = files;
                    }
                    Err(err) => this.error = Some(err),
                }
                this.update_matches(cx);
            });
        });
        Self {
            input,
            root: None,
            files: Vec::new(),
            matches: Vec::new(),
            selected: 0,
            error: None,
            scroll: UniformListScrollHandle::new(),
            _load: load,
        }
    }

    /// Paths (relative to the repo) of the matching files, best first.
    pub fn matches(&self) -> Vec<&str> {
        self.matches
            .iter()
            .map(|&ix| self.files[ix].as_str())
            .collect()
    }

    /// Path of the file ↩ would open.
    pub fn selected(&self) -> Option<&str> {
        let ix = *self.matches.get(self.selected)?;
        Some(&self.files[ix])
    }

    fn update_matches(&mut self, cx: &mut Context<Self>) {
        self.matches = filter(&self.files, self.input.read(cx).text());
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Moves the selection by `delta` rows, wrapping around the ends.
    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.matches.len() as isize;
        if count == 0 {
            return;
        }
        self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
        let strategy = if delta < 0 {
            ScrollStrategy::Top
        } else {
            ScrollStrategy::Bottom
        };
        self.scroll.scroll_to_item(self.selected, strategy);
        cx.notify();
    }

    fn open(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(root) = &self.root else { return };
        let Some(&ix) = self.matches.get(row) else {
            return;
        };
        if let Some(path) = inside(root, &self.files[ix]) {
            cx.emit(FinderEvent::Open(path));
        }
    }

    fn render_row(&self, row: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let path = &self.files[self.matches[row]];
        let (dir, name) = match path.rfind('/') {
            Some(slash) => (&path[..slash], &path[slash + 1..]),
            None => ("", path.as_str()),
        };
        let selected = row == self.selected;
        div()
            .id(("finder-row", row))
            .debug_selector(move || format!("finder-row-{row}"))
            .flex()
            .items_center()
            .gap_2()
            .w_full()
            .h(rems(ROW_HEIGHT))
            .px_2()
            .rounded_sm()
            .cursor_pointer()
            .whitespace_nowrap()
            .when(selected, |this| this.bg(rgb(theme.button)))
            .when(!selected, |this| {
                this.hover(|style| style.bg(rgb(theme.border)))
            })
            .on_click(cx.listener(move |this, _, _, cx| this.open(row, cx)))
            .child(div().flex_none().child(name.to_string()))
            // The folder after the name, cut off when long, so names line up and stay readable.
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(if selected {
                        theme.text
                    } else {
                        theme.text_muted
                    }))
                    .child(dir.to_string()),
            )
            .into_any_element()
    }
}

impl Focusable for FileFinder {
    fn focus_handle(&self, cx: &gpui::App) -> FocusHandle {
        self.input.focus_handle(cx)
    }
}

impl Render for FileFinder {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let count = self.matches.len();
        let message = |text: String, color: u32| {
            div()
                .debug_selector(|| "finder-message".into())
                .px_2()
                .py_1()
                .text_color(rgb(color))
                .child(text)
                .into_any_element()
        };
        let list = if let Some(error) = &self.error {
            message(error.clone(), theme.error)
        } else if self.root.is_none() {
            message("Listing files…".into(), theme.text_muted)
        } else if count == 0 {
            message("No matching files".into(), theme.text_muted)
        } else {
            // Rows are built on demand: repos can have many thousands of files.
            uniform_list(
                "finder-rows",
                count,
                cx.processor(|this, range: Range<usize>, _, cx| {
                    range.map(|row| this.render_row(row, cx)).collect()
                }),
            )
            .track_scroll(self.scroll.clone())
            .w_full()
            .h(rems(ROW_HEIGHT * count.min(MAX_ROWS) as f32))
            .into_any_element()
        };

        div()
            .debug_selector(|| "file-finder".into())
            .w_full()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .shadow_lg()
            // Ahead of the box's own handling: up/down would move its cursor, not the selection.
            .capture_action(cx.listener(|this, _: &text_input::Up, _, cx| {
                cx.stop_propagation();
                this.move_selection(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &text_input::Down, _, cx| {
                cx.stop_propagation();
                this.move_selection(1, cx);
            }))
            // A single-line box passes enter on.
            .on_action(
                cx.listener(|this, _: &text_input::Newline, _, cx| this.open(this.selected, cx)),
            )
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(FinderEvent::Dismiss);
                }
            }))
            // Clicks inside don't reach the preview below; a click anywhere else closes it
            // (focus may have left the search box, where escape is handled).
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(FinderEvent::Dismiss)))
            .child(
                div()
                    .debug_selector(|| "finder-input".into())
                    .px_2()
                    .py_1()
                    .border_b_1()
                    .border_color(rgb(theme.border))
                    .child(self.input.clone()),
            )
            .child(div().p_1().child(list))
    }
}

/// `root` joined with `file` (a path from git), or `None` if `file` could lead outside it:
/// absolute, or with `..` / `.` parts.
pub fn inside(root: &Path, file: &str) -> Option<PathBuf> {
    let path = Path::new(file);
    let plain = path
        .components()
        .all(|part| matches!(part, Component::Normal(_)));
    (plain && !file.is_empty()).then(|| root.join(path))
}

/// Whether `path` (already `inside` the root) isn't a symlink leading out of `root`. Git lists
/// a link itself, never files under a linked folder, so only the last component can be one.
fn resolves_inside(root: &Path, path: &Path) -> bool {
    let is_link = std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_symlink());
    if !is_link {
        return true;
    }
    match (path.canonicalize(), root.canonicalize()) {
        (Ok(target), Ok(root)) => target.starts_with(root),
        // A dangling link has nothing to show.
        _ => false,
    }
}

/// Indices of the paths matching `query` best first; all of them, in order, for an empty one.
/// A path matches when it contains the query's characters in order (case-insensitive, spaces
/// ignored). Ties go to the shorter path, then keep the paths' order.
pub fn filter(paths: &[String], query: &str) -> Vec<usize> {
    let query: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let mut scored: Vec<(usize, u32, usize)> = paths
        .iter()
        .enumerate()
        .filter_map(|(ix, path)| Some((ix, score(path, &query)?, path.len())))
        .collect();
    // Stable, so full ties stay in path order.
    scored.sort_by_key(|&(_, score, len)| (std::cmp::Reverse(score), len));
    scored.into_iter().map(|(ix, _, _)| ix).collect()
}

// Bonus for matching within the file name rather than across folders.
const NAME_BONUS: u32 = 10;

// How well `path` matches `query` (lowercase), `None` if it doesn't. The better of matching
// within the file name (with a bonus) and anywhere in the path.
fn score(path: &str, query: &[char]) -> Option<u32> {
    let chars: Vec<char> = path.to_lowercase().chars().collect();
    let name_start = chars.iter().rposition(|&c| c == '/').map_or(0, |ix| ix + 1);
    let in_name = match_from(&chars, name_start, query).map(|score| score + NAME_BONUS);
    let anywhere = match_from(&chars, 0, query);
    in_name.max(anywhere)
}

// Matches `query` in `chars[start..]`, each character at its first place after the previous
// one; points for every character, more when it continues a run or starts a word.
fn match_from(chars: &[char], start: usize, query: &[char]) -> Option<u32> {
    let mut score = 0;
    let mut pos = start;
    let mut prev: Option<usize> = None;
    for &wanted in query {
        let ix = pos + chars.get(pos..)?.iter().position(|&c| c == wanted)?;
        score += 1;
        if prev.is_some_and(|prev| prev + 1 == ix) {
            score += 5;
        }
        if ix == 0 || matches!(chars[ix - 1], '/' | '_' | '-' | '.' | ' ') {
            score += 3;
        }
        prev = Some(ix);
        pos = ix + 1;
    }
    Some(score)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(paths: &[&str], query: &str) -> Vec<String> {
        let paths: Vec<String> = paths.iter().map(|path| path.to_string()).collect();
        filter(&paths, query)
            .into_iter()
            .map(|ix| paths[ix].clone())
            .collect()
    }

    #[test]
    fn empty_query_keeps_everything_in_order() {
        assert_eq!(found(&["b.rs", "a.rs"], " "), ["b.rs", "a.rs"]);
    }

    #[test]
    fn matches_characters_in_order_ignoring_case_and_spaces() {
        let paths = ["src/main.rs", "src/Lib.rs", "README.md"];
        assert_eq!(found(&paths, "srm"), ["src/main.rs"]);
        assert_eq!(found(&paths, "LIB"), ["src/Lib.rs"]);
        assert_eq!(found(&paths, "s lib"), ["src/Lib.rs"]);
        // Out of order isn't a match.
        assert!(found(&paths, "nm").is_empty());
        assert!(found(&paths, "zzz").is_empty());
    }

    #[test]
    fn file_name_matches_rank_above_folder_matches() {
        let paths = ["main/other.rs", "src/main.rs"];
        assert_eq!(found(&paths, "main"), ["src/main.rs", "main/other.rs"]);
    }

    #[test]
    fn word_starts_and_runs_rank_above_scattered_letters() {
        let paths = ["src/foo/v.rs", "src/file_view.rs"];
        assert_eq!(found(&paths, "fv"), ["src/file_view.rs", "src/foo/v.rs"]);
        let paths = ["src/vxixexw.rs", "src/view.rs"];
        assert_eq!(found(&paths, "view"), ["src/view.rs", "src/vxixexw.rs"]);
    }

    #[test]
    fn shorter_paths_win_ties() {
        let paths = ["deep/folder/a.rs", "x/a.rs", "a.rs"];
        assert_eq!(
            found(&paths, "a.rs"),
            ["a.rs", "x/a.rs", "deep/folder/a.rs"]
        );
    }

    #[test]
    fn inside_keeps_paths_in_the_root() {
        let root = Path::new("/repo");
        assert_eq!(
            inside(root, "src/main.rs"),
            Some(PathBuf::from("/repo/src/main.rs"))
        );
        assert_eq!(inside(root, "../etc/passwd"), None);
        assert_eq!(inside(root, "src/../../x"), None);
        assert_eq!(inside(root, "/etc/passwd"), None);
        assert_eq!(inside(root, "./a"), None);
        assert_eq!(inside(root, ""), None);
    }
}
