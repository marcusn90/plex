//! Review comments on diff lines, shared per repo by its diff and code review panels.

use std::ops::Range;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::git::{DiffLine, LineKind};
use crate::state::ReviewState;

// Saved between launches as is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: usize,
    // `diff --git` header of the file the selection starts in; with `hunk`, used to find the
    // lines again after the diff refreshes.
    pub file: String,
    // Repo-relative path shown above the excerpt.
    pub path: String,
    // Enclosing hunk header when the selection starts inside a hunk.
    pub hunk: Option<String>,
    // Lines from the hunk header (or the file header, without a hunk) to the selection; picks
    // the right spot when the same lines appear more than once.
    pub offset: usize,
    // Snapshot of the selected lines, so the comment keeps what the user saw.
    pub lines: Vec<DiffLine>,
    pub text: String,
    // The lines aren't in the current diff anymore (the code changed), so it isn't shown inline.
    pub outdated: bool,
}

impl Comment {
    /// Hunk header to show above the lines, unless the selection already starts with it.
    pub fn hunk_header(&self) -> Option<&str> {
        let hunk = self.hunk.as_deref()?;
        let starts_with_it = self.lines.first().is_some_and(|line| line.text == hunk);
        (!starts_with_it).then_some(hunk)
    }

    /// The comment for an agent: its path, its lines in a diff block, then the text.
    pub fn message(&self) -> String {
        let mut out = self.path.clone();
        if self.outdated {
            out.push_str(" (outdated: these lines have changed since)");
        }
        let code: Vec<&str> = self
            .hunk_header()
            .into_iter()
            .chain(self.lines.iter().map(|line| line.text.as_str()))
            .collect();
        out.push('\n');
        out.push_str(&fenced("diff", &code));
        out.push_str(self.text.trim());
        out
    }
}

/// All comments for one repo, plus an overall summary sent along with them.
pub struct Review {
    pub repo: PathBuf,
    pub summary: String,
    comments: Vec<Comment>,
    next_id: usize,
}

impl Review {
    pub fn new(repo: PathBuf) -> Self {
        Self {
            repo,
            summary: String::new(),
            comments: Vec::new(),
            next_id: 1,
        }
    }

    /// Review with the saved summary and comments, renumbered (ids come from an untrusted file).
    pub fn restore(state: ReviewState) -> Self {
        let mut review = Self::new(state.repo);
        review.summary = state.summary;
        for mut comment in state.comments {
            comment.id = review.next_id;
            review.next_id += 1;
            review.comments.push(comment);
        }
        review
    }

    /// The summary and comments, for `restore`; `None` when there's nothing to keep.
    pub fn snapshot(&self) -> Option<ReviewState> {
        if self.comments.is_empty() && self.summary.trim().is_empty() {
            return None;
        }
        Some(ReviewState {
            repo: self.repo.clone(),
            summary: self.summary.clone(),
            comments: self.comments.clone(),
        })
    }

    pub fn comments(&self) -> &[Comment] {
        &self.comments
    }

    pub fn comment(&self, id: usize) -> Option<&Comment> {
        self.comments.iter().find(|comment| comment.id == id)
    }

    pub fn comment_mut(&mut self, id: usize) -> Option<&mut Comment> {
        self.comments.iter_mut().find(|comment| comment.id == id)
    }

    /// Adds an empty comment on `lines` and returns its id.
    pub fn add(
        &mut self,
        file: String,
        path: String,
        hunk: Option<String>,
        offset: usize,
        lines: Vec<DiffLine>,
    ) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        self.comments.push(Comment {
            id,
            file,
            path,
            hunk,
            offset,
            lines,
            text: String::new(),
            outdated: false,
        });
        id
    }

    pub fn remove(&mut self, id: usize) {
        self.comments.retain(|comment| comment.id != id);
    }

    /// Removes the comment if its text is blank; a comment left empty isn't worth keeping.
    pub fn remove_if_empty(&mut self, id: usize) {
        self.comments
            .retain(|comment| comment.id != id || !comment.text.trim().is_empty());
    }

    /// Starts over after the review was sent.
    pub fn clear(&mut self) {
        self.comments.clear();
        self.summary.clear();
    }

    /// Whether there's anything to send: a summary or a written comment.
    pub fn has_content(&self) -> bool {
        !self.summary.trim().is_empty()
            || self
                .comments
                .iter()
                .any(|comment| !comment.text.trim().is_empty())
    }

    /// The review as one Markdown message for an agent: the summary, then each comment under
    /// its file path and lines. Blank comments (still being typed) are left out.
    pub fn message(&self) -> String {
        let mut out = String::from("# Code review");
        let summary = self.summary.trim();
        if !summary.is_empty() {
            out.push_str("\n\n");
            out.push_str(summary);
        }
        for comment in &self.comments {
            let text = comment.text.trim();
            if text.is_empty() {
                continue;
            }
            out.push_str("\n\n## ");
            out.push_str(&comment.message());
        }
        out
    }

    /// Updates `outdated` from the current diff; returns whether anything changed.
    pub fn update_outdated(&mut self, lines: &[DiffLine]) -> bool {
        let mut changed = false;
        for comment in &mut self.comments {
            let outdated = find(lines, comment).is_none();
            changed |= comment.outdated != outdated;
            comment.outdated = outdated;
        }
        changed
    }
}

/// `code` as a markdown code block tagged `info`, ending with a newline.
pub fn fenced(info: &str, code: &[&str]) -> String {
    // Longer than any backtick run in the code, so the code can't close the block.
    let fence = "`".repeat(longest_backtick_run(code).max(2) + 1);
    format!("{fence}{info}\n{}\n{fence}\n", code.join("\n"))
}

fn longest_backtick_run(lines: &[&str]) -> usize {
    lines
        .iter()
        .flat_map(|line| line.split(|ch| ch != '`'))
        .map(str::len)
        .max()
        .unwrap_or(0)
}

/// Where the comment's lines are in `lines`: the match closest to where they were, counted
/// from its hunk header when that's still there, else from its file header.
pub fn find(lines: &[DiffLine], comment: &Comment) -> Option<Range<usize>> {
    let file = lines
        .iter()
        .position(|line| line.kind == LineKind::File && line.text == comment.file)?;
    // Stay inside the file, unless the selection itself spans into the next ones.
    let spans_files = comment.lines.iter().any(|line| line.kind == LineKind::File);
    let end = if spans_files {
        lines.len()
    } else {
        lines[file + 1..]
            .iter()
            .position(|line| line.kind == LineKind::File)
            .map_or(lines.len(), |offset| file + 1 + offset)
    };
    let hunk = comment.hunk.as_ref().and_then(|hunk| {
        (file..end).find(|&ix| lines[ix].kind == LineKind::Hunk && lines[ix].text == *hunk)
    });
    // Without its hunk the offset is only a hint, but still the best one there is.
    let expected = hunk.unwrap_or(file) + comment.offset;
    let n = comment.lines.len();
    (file..=end.checked_sub(n)?)
        .filter(|&ix| lines[ix..ix + n] == comment.lines[..])
        .min_by_key(|&ix| ix.abs_diff(expected))
        .map(|ix| ix..ix + n)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(kind: LineKind, text: &str) -> DiffLine {
        DiffLine {
            kind,
            text: text.to_string(),
        }
    }

    fn diff() -> Vec<DiffLine> {
        vec![
            line(LineKind::File, "diff --git a/a b/a"),
            line(LineKind::Hunk, "@@ -1,2 +1,2 @@"),
            line(LineKind::Added, "+}"),
            line(LineKind::Hunk, "@@ -9,2 +9,2 @@"),
            line(LineKind::Added, "+}"),
            line(LineKind::File, "diff --git a/b b/b"),
            line(LineKind::Added, "+x"),
        ]
    }

    fn comment(file: &str, hunk: Option<&str>, offset: usize, lines: Vec<DiffLine>) -> Comment {
        let mut review = Review::new(PathBuf::new());
        let id = review.add(
            file.to_string(),
            String::new(),
            hunk.map(str::to_string),
            offset,
            lines,
        );
        review.comments.into_iter().find(|c| c.id == id).unwrap()
    }

    #[test]
    fn finds_lines_in_their_hunk() {
        let lines = diff();
        let plus = vec![line(LineKind::Added, "+}")];
        let first = comment(
            "diff --git a/a b/a",
            Some("@@ -1,2 +1,2 @@"),
            1,
            plus.clone(),
        );
        let second = comment(
            "diff --git a/a b/a",
            Some("@@ -9,2 +9,2 @@"),
            1,
            plus.clone(),
        );
        assert_eq!(find(&lines, &first), Some(2..3));
        assert_eq!(find(&lines, &second), Some(4..5));
        // Hunk header changed (line numbers shift): falls back to the file.
        let moved = comment("diff --git a/a b/a", Some("@@ -5,2 +5,2 @@"), 1, plus);
        assert_eq!(find(&lines, &moved), Some(2..3));
    }

    #[test]
    fn repeated_lines_in_a_hunk_keep_their_spot() {
        let lines = vec![
            line(LineKind::File, "diff --git a/a b/a"),
            line(LineKind::Hunk, "@@ -1,3 +1,3 @@"),
            line(LineKind::Added, "+}"),
            line(LineKind::Context, " x"),
            line(LineKind::Added, "+}"),
        ];
        let plus = vec![line(LineKind::Added, "+}")];
        let hunk = Some("@@ -1,3 +1,3 @@");
        assert_eq!(
            find(&lines, &comment(&lines[0].text, hunk, 1, plus.clone())),
            Some(2..3)
        );
        assert_eq!(
            find(&lines, &comment(&lines[0].text, hunk, 3, plus.clone())),
            Some(4..5)
        );
        // A line added between them shifts it by one; still the closest match.
        let mut shifted = lines.clone();
        shifted.insert(3, line(LineKind::Added, "+new"));
        assert_eq!(
            find(&shifted, &comment(&lines[0].text, hunk, 3, plus)),
            Some(5..6)
        );
    }

    #[test]
    fn stays_inside_the_file() {
        let lines = diff();
        let x = comment(
            "diff --git a/a b/a",
            None,
            1,
            vec![line(LineKind::Added, "+x")],
        );
        assert_eq!(find(&lines, &x), None);
        let x = comment(
            "diff --git a/b b/b",
            None,
            1,
            vec![line(LineKind::Added, "+x")],
        );
        assert_eq!(find(&lines, &x), Some(6..7));
    }

    #[test]
    fn selection_across_files() {
        let lines = diff();
        let span = comment("diff --git a/a b/a", None, 4, lines[4..7].to_vec());
        assert_eq!(find(&lines, &span), Some(4..7));
    }

    #[test]
    fn outdated_follows_the_diff() {
        let mut review = Review::new(PathBuf::new());
        review.add(
            "diff --git a/b b/b".into(),
            "b".into(),
            None,
            1,
            vec![line(LineKind::Added, "+x")],
        );
        assert!(!review.update_outdated(&diff()));
        assert!(review.update_outdated(&diff()[..5]));
        assert!(review.comments()[0].outdated);
    }

    #[test]
    fn message_has_summary_and_each_comment_under_its_lines() {
        let mut review = Review::new(PathBuf::new());
        let first = review.add(
            "diff --git a/a b/a".into(),
            "a".into(),
            Some("@@ -1 +1 @@".into()),
            1,
            vec![line(LineKind::Removed, "-x"), line(LineKind::Added, "+y")],
        );
        let blank = review.add(String::new(), "b".into(), None, 0, Vec::new());
        // Starts with its hunk header, so it isn't repeated; code with ``` gets a longer fence.
        let second = review.add(
            "diff --git a/c b/c".into(),
            "c".into(),
            Some("@@ -5 +5 @@".into()),
            0,
            vec![
                line(LineKind::Hunk, "@@ -5 +5 @@"),
                line(LineKind::Added, "+```"),
            ],
        );
        review.comment_mut(first).unwrap().text = " why y? \n".into();
        review.comment_mut(blank).unwrap().text = " ".into();
        review.comment_mut(second).unwrap().text = "ok".into();
        review.comment_mut(second).unwrap().outdated = true;
        review.summary = "Mostly fine.\n".into();
        assert_eq!(
            review.message(),
            "# Code review\n\nMostly fine.\n\n\
             ## a\n```diff\n@@ -1 +1 @@\n-x\n+y\n```\nwhy y?\n\n\
             ## c (outdated: these lines have changed since)\n\
             ````diff\n@@ -5 +5 @@\n+```\n````\nok"
        );
        assert!(review.has_content());
        review.clear();
        assert!(!review.has_content());
        assert!(review.comments().is_empty());
    }

    #[test]
    fn remove_if_empty_keeps_written_comments() {
        let mut review = Review::new(PathBuf::new());
        let empty = review.add(String::new(), String::new(), None, 0, Vec::new());
        let written = review.add(String::new(), String::new(), None, 0, Vec::new());
        review.comment_mut(empty).unwrap().text = " \n".into();
        review.comment_mut(written).unwrap().text = "fix".into();
        review.remove_if_empty(empty);
        review.remove_if_empty(written);
        let ids: Vec<_> = review.comments().iter().map(|c| c.id).collect();
        assert_eq!(ids, [written]);
    }

    #[test]
    fn restore_renumbers_comments_and_keeps_counting() {
        let mut review = Review::new(PathBuf::from("/repo"));
        assert_eq!(review.snapshot(), None);
        let lines = vec![line(LineKind::Added, "+x")];
        for _ in 0..2 {
            review.add(String::new(), String::new(), None, 0, lines.clone());
        }
        review.summary = "looks good".into();
        let mut state = review.snapshot().unwrap();
        // Repeated ids, as a hand-edited file might have.
        for comment in &mut state.comments {
            comment.id = 7;
        }

        let mut restored = Review::restore(state);
        assert_eq!(restored.summary, "looks good");
        let ids: Vec<usize> = restored.comments().iter().map(|c| c.id).collect();
        assert_eq!(ids, vec![1, 2]);
        assert_eq!(
            restored.add(String::new(), String::new(), None, 0, lines),
            3
        );
    }
}
