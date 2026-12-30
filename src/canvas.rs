//! Canvas mode's data: nodes (a task, an agent, a panel, a PR) placed on an endless plane, linked
//! to the node they were opened from, and the camera looking at it. A stack's PR nodes hang from
//! the part below and move as one. Pure, no gpui; drawn by `canvas_view.rs`.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::layout::PanelId;

pub const MIN_ZOOM: f32 = 0.2;
pub const MAX_ZOOM: f32 = 2.5;
// A node's content size (`Node::scale`), apart from the camera's zoom, in steps of 10%.
pub const MIN_SCALE: f32 = 0.5;
pub const MAX_SCALE: f32 = 2.;
pub const SCALE_STEP: f32 = 0.1;
// A new child goes this far right of its parent, this far under the sibling above it.
const CHILD_GAP_X: f32 = 110.;
const CHILD_GAP_Y: f32 = 28.;
// Between a stack's PR nodes, each over the part below.
pub const STACK_GAP_Y: f32 = 36.;
// Between the blocks Compact selection packs, both ways.
pub const COMPACT_GAP: f32 = CHILD_GAP_Y;
// Between a chain's task nodes, each over the tasks depending on it: room for the warning on
// the edge between them.
pub const CHAIN_GAP_Y: f32 = 64.;
// Between a branched chain's columns, side by side.
pub const CHAIN_GAP_X: f32 = 64.;
// Dots of the background grid, in world units, and the closest they're drawn on screen.
const GRID: f32 = 24.;
const MIN_GRID_ON_SCREEN: f32 = 12.;
/// Grid steps in a major square of the grid (a cross at its corners).
const MAJOR_STEPS: f32 = 4.;
/// Major squares between two of the workspace's names in the grid: across, down.
const WATERMARK_SECTIONS: (u64, u64) = (10, 10);

/// A fixed pseudo-random number for row `row` of names in the grid (splitmix64's finalizer):
/// the same every frame, different from row to row.
fn row_hash(row: i64) -> u64 {
    let mut z = (row as u64).wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// What a node shows: one per thing on the canvas.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Task { id: String },
    // A task's lead: its Claude planning and watching its agents, by the task's id.
    Lead { task: String },
    // A task's agent, by its worktree.
    Agent { worktree: PathBuf },
    Panel { id: PanelId },
    // A pull request, by its repo's folder and its head branch (as tracked PRs find theirs).
    Pr { repo: PathBuf, branch: String },
    // One of the workspace's repos, by the folder it was added as.
    Repo { path: PathBuf },
}

impl Item {
    /// Its size in world units (pixels at 100%). Task and agent cards grow with what they show;
    /// edges and fitting go by these.
    pub fn size(&self) -> (f32, f32) {
        match self {
            Item::Task { .. } => (300., 112.),
            Item::Lead { .. } => (LEAD_DEFAULT_W, LEAD_COMPACT_H),
            Item::Agent { .. } => (AGENT_DEFAULT_W, AGENT_COMPACT_H),
            Item::Panel { .. } => (480., 360.),
            Item::Pr { .. } => (300., PR_DEFAULT_H),
            Item::Repo { .. } => (320., REPO_COMPACT_H),
        }
    }

    /// The smallest it can be resized to.
    pub fn min_size(&self) -> (f32, f32) {
        match self {
            Item::Task { .. } => (180., 80.),
            Item::Lead { .. } => (LEAD_MIN_W, LEAD_COMPACT_H),
            Item::Agent { .. } => (AGENT_MIN_W, AGENT_COMPACT_H),
            Item::Panel { .. } => (200., 120.),
            Item::Pr { .. } => (PR_MIN_W, 2. * PR_PAD_Y + PR_HEADER_H),
            Item::Repo { .. } => (REPO_MIN_W, REPO_COMPACT_H),
        }
    }
}

/// How much a task's node shows, by its size: each level adds to the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum TaskLevel {
    // Id, state, title, live line.
    Compact,
    // + a line per agent: its name, status and what it's doing.
    Status,
    // + a row per agent's worktree (repo · branch, changes, PR), its status moved onto it.
    Worktrees,
    // + each worktree's buttons opening its panels, and the task's actions.
    Buttons,
    // + the task's summary, under its title: a few lines, "Show more" for the rest.
    Description,
    // + a button opening the Task panel: past all it can show.
    Full,
}

impl TaskLevel {
    pub const ALL: [TaskLevel; 6] = [
        TaskLevel::Compact,
        TaskLevel::Status,
        TaskLevel::Worktrees,
        TaskLevel::Buttons,
        TaskLevel::Description,
        TaskLevel::Full,
    ];

    /// What it adds to the level before, for a node's hint.
    pub fn adds(self) -> &'static str {
        match self {
            TaskLevel::Compact => "",
            TaskLevel::Status => "agents",
            TaskLevel::Worktrees => "worktrees",
            TaskLevel::Buttons => "buttons",
            TaskLevel::Description => "summary",
            TaskLevel::Full => "Task panel button",
        }
    }
}

/// What of a task's content its node's levels need room for (`task_level`).
#[derive(Clone, Copy, Debug, Default)]
pub struct TaskFit<'a> {
    pub title: &'a str,
    // The live line under its title.
    pub live: Option<LiveFit<'a>>,
    // Each agent's live line, `None` while it's idle.
    pub agents: &'a [Option<LiveFit<'a>>],
    // Its summary, trimmed; empty for none.
    pub summary: &'a str,
    // The labels of its action buttons.
    pub actions: &'a [&'a str],
}

/// A live line on a task's node: what an agent is doing, or what it asks.
#[derive(Clone, Copy, Debug, Default)]
pub struct LiveFit<'a> {
    pub line: &'a str,
    // "Needs you" before it; on an agent's own line, its answers under it.
    pub needs_you: bool,
}

/// A task node's lines of summary before "Show more", and of a live line.
pub const SUMMARY_LINES: usize = 3;
pub const LIVE_LINES: usize = 2;

/// Whether task summary `summary` is longer than its clamp shows: "Show more" under it.
pub fn summary_is_long(summary: &str) -> bool {
    summary.lines().count() > SUMMARY_LINES || summary.len() > 140
}

// What a task's node draws (`canvas_view::render_task`), in world units at 100% content: the
// app's font is monospace, so a line's characters say how wide it is. The default 300×112
// node stays compact, whatever it holds; the richer levels also need `TASK_RICH_MIN_W`.
const TASK_COMPACT_H: f32 = 112.;
const TASK_RICH_MIN_W: f32 = 260.;
// Padding and border around its content, either side.
const TASK_PAD_X: f32 = 15.;
const TASK_PAD_Y: f32 = 13.;
// Between its blocks; the top of a block of agents' lines (padding and its border).
const TASK_GAP: f32 = 8.;
const TASK_RULE: f32 = 7.;
const TASK_HEADER_H: f32 = 25.5;
// The title's lines (two at most) and characters.
const TASK_TITLE_LINE: f32 = 24.3;
const TASK_TITLE_CHAR: f32 = 9.05;
// Its live line's lines and characters, and the agents' dots before it (alone without one;
// neither: no line, nor the gap above it).
const TASK_LIVE_LINE: f32 = 21.1;
const TASK_LIVE_CHAR: f32 = 7.84;
const TASK_DOT: f32 = 11.;
const TASK_DOTS_H: f32 = 12.;
// A line of small text, and its characters: an agent's status line, a worktree's row and its
// live line, a line of summary.
const TASK_LINE: f32 = 19.5;
const TASK_CHAR: f32 = 7.23;
const TASK_STATUS_GAP: f32 = 4.;
const TASK_ROW_GAP: f32 = 6.;
// A live line's spinner (or "Needs you" and its button) before its text.
const TASK_SPINNER_W: f32 = 20.;
const TASK_NEEDS_YOU_W: f32 = 108.;
// Under a worktree's row, its line of panel buttons.
const TASK_BUTTONS_H: f32 = 18.;
// An action button: its padding and height, and the gap between them.
const TASK_ACTION_PAD: f32 = 16.;
const TASK_ACTION_H: f32 = 23.5;
const TASK_ACTION_GAP: f32 = 4.;
const TASK_OPEN_PANEL_H: f32 = 29.5;

/// How many lines `chars` characters `char_w` wide take wrapped in `width`.
fn wrapped_lines(chars: usize, char_w: f32, width: f32) -> usize {
    ((chars as f32 * char_w / width.max(char_w)).ceil() as usize).max(1)
}

/// The height of a row of small buttons labelled `labels`, wrapped in `width` as a row of
/// buttons does: a button goes on the next line when it's full.
fn buttons_h(labels: &[&str], width: f32) -> f32 {
    let (mut lines, mut used) = (1., 0.);
    for label in labels {
        let button = label.chars().count() as f32 * TASK_CHAR + TASK_ACTION_PAD;
        if used > 0. && used + TASK_ACTION_GAP + button > width {
            (lines, used) = (lines + 1., button);
        } else {
            used += if used > 0. { TASK_ACTION_GAP } else { 0. } + button;
        }
    }
    lines * TASK_ACTION_H + (lines - 1.) * TASK_ACTION_GAP
}

/// The height of agent live line `live` in `width`, wrapped as small text; with its answers
/// under it when it needs you.
fn agent_live_h(live: &LiveFit, width: f32) -> f32 {
    let lead = if live.needs_you {
        TASK_NEEDS_YOU_W
    } else {
        TASK_SPINNER_W
    };
    let lines = wrapped_lines(live.line.chars().count(), TASK_CHAR, width - lead);
    let answers = if live.needs_you {
        TASK_STATUS_GAP + TASK_LINE
    } else {
        0.
    };
    lines.min(LIVE_LINES) as f32 * TASK_LINE + answers
}

/// The height a task node of `w` (world, at 100% content) needs to show each level of `fit`,
/// `TaskLevel::ALL`'s order.
fn task_level_heights(fit: &TaskFit, w: f32) -> [f32; 6] {
    let text_w = w - 2. * TASK_PAD_X;
    let title = wrapped_lines(fit.title.chars().count(), TASK_TITLE_CHAR, text_w).min(2);
    let n = fit.agents.len() as f32;
    let live = match fit.live {
        Some(live) => {
            let lead = if live.needs_you {
                TASK_NEEDS_YOU_W
            } else {
                TASK_SPINNER_W
            };
            let width = text_w - n * TASK_DOT - TASK_GAP - lead;
            let lines = wrapped_lines(live.line.chars().count(), TASK_LIVE_CHAR, width);
            lines.min(LIVE_LINES) as f32 * TASK_LIVE_LINE
        }
        None if fit.agents.is_empty() => -TASK_GAP,
        None => TASK_DOTS_H,
    };
    let compact = TASK_HEADER_H + TASK_GAP + title as f32 * TASK_TITLE_LINE + TASK_GAP + live;
    // A block of a line per agent, each `line` tall and then its own: none without agents.
    let block = |gap: f32, line: &dyn Fn(&Option<LiveFit>) -> f32| match fit.agents {
        [] => 0.,
        agents => {
            let lines: f32 = agents.iter().map(line).sum();
            TASK_GAP + TASK_RULE + lines + (n - 1.) * gap
        }
    };
    // An agent's status line: its name (a third at most), its live line, its "⋮".
    let status_w = text_w * 2. / 3. - 30.;
    let statuses = block(TASK_STATUS_GAP, &|live| match live {
        Some(live) => agent_live_h(live, status_w).max(TASK_LINE),
        None => TASK_LINE,
    });
    // A worktree's row, its live line indented under it.
    let row_w = text_w - 23.;
    let row = |live: &Option<LiveFit>| match live {
        Some(live) => TASK_LINE + 2. + agent_live_h(live, row_w),
        None => TASK_LINE,
    };
    let worktrees = block(TASK_ROW_GAP, &row);
    let with_buttons = block(TASK_ROW_GAP, &|live| row(live) + 2. + TASK_BUTTONS_H);
    let actions = match fit.actions {
        [] => 0.,
        labels => TASK_GAP + buttons_h(labels, text_w),
    };
    let summary = match fit.summary {
        "" => 0.,
        summary => {
            // Clamped as one paragraph, its line breaks run on.
            let chars = summary
                .split_whitespace()
                .map(|word| word.chars().count() + 1);
            let lines = wrapped_lines(chars.sum(), TASK_CHAR, text_w).min(SUMMARY_LINES);
            let toggle = if summary_is_long(summary) { 1 } else { 0 };
            TASK_GAP + (lines + toggle) as f32 * TASK_LINE
        }
    };
    [
        0.,
        statuses,
        worktrees,
        with_buttons + actions,
        summary + with_buttons + actions,
        summary + with_buttons + actions + TASK_GAP + TASK_OPEN_PANEL_H,
    ]
    .map(|more| compact + more + 2. * TASK_PAD_Y)
}

/// `task_level_heights` of `level` alone.
#[cfg(test)]
fn task_level_h(level: TaskLevel, fit: &TaskFit, w: f32) -> f32 {
    task_level_heights(fit, w)[level as usize]
}

/// A node's room left under what it shows (world units at 100% content) at which its hint
/// (`Hint`) shows there, and how far past what a level needs the next one starts showing:
/// its first line under the hint, the rest clipped until the node is taller.
pub const HINT_H: f32 = 24.;
pub const LEVEL_PEEK: f32 = HINT_H + 22.;

/// What a node shows past its current level as it's resized: its label, drawn at its bottom
/// in the room left (`canvas_view::render_hint`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hint {
    // Too narrow for anything but its first level.
    Wider,
    // Taller, for what the next level adds.
    Taller(&'static str),
}

/// What a node of some size shows (`fitting`): its level, its hint, and the node height that
/// shows all of the level (world units, at its content size).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fitted<L> {
    pub level: L,
    pub hint: Option<Hint>,
    pub full_h: f32,
}

/// The richest level a node of world size `w`×`h` shows at content size `scale`, as an index
/// into the heights `heights(width)` gives for each level (world units at 100% content, the
/// first level always shown), with its hint when there's room for one. A level shows once the
/// one before fits with `LEVEL_PEEK` to spare, so a node being resized never shows an empty
/// space; what doesn't fit yet is clipped. Divided by the scale: bigger content takes more
/// room. Narrower than `min_w`, or no taller than `compact_h` (its default size), it shows the
/// first level only. `adds(ix)` names what level `ix` adds, for the hint.
pub fn fitting(
    (w, h): (f32, f32),
    scale: f32,
    (min_w, compact_h): (f32, f32),
    heights: impl FnOnce(f32) -> Vec<f32>,
    adds: impl Fn(usize) -> &'static str,
) -> Fitted<usize> {
    let (w, h) = (w / scale, h / scale);
    let heights = heights(w);
    let narrow = w < min_w;
    let level = if narrow || h <= compact_h {
        0
    } else {
        let starts = level_starts(&heights);
        (1..starts.len())
            .rev()
            .find(|&ix| starts[ix] <= h)
            .unwrap_or(0)
    };
    let next = (level + 1..heights.len()).find(|&ix| heights[ix].is_finite());
    let hint = match next {
        _ if h - heights[level] < HINT_H => None,
        Some(_) if narrow => Some(Hint::Wider),
        Some(ix) => Some(Hint::Taller(adds(ix))),
        None => None,
    };
    let full_h = heights[level] * scale;
    Fitted {
        level,
        hint,
        full_h,
    }
}

/// The height each level of `heights` starts showing from (`fitting`): all it needs, or the
/// level before's with `LEVEL_PEEK` to spare when that's less. An infinite height is a level it
/// can't show at all.
fn level_starts(heights: &[f32]) -> Vec<f32> {
    (heights.iter().enumerate())
        .map(|(ix, &full)| match ix {
            0 => full,
            _ if full.is_finite() => full.min(heights[ix - 1] + LEVEL_PEEK),
            _ => full,
        })
        .collect()
}

/// `fitting`'s level alone.
pub fn fitting_level(
    size: (f32, f32),
    scale: f32,
    limits: (f32, f32),
    heights: impl FnOnce(f32) -> Vec<f32>,
) -> usize {
    fitting(size, scale, limits, heights, |_| "").level
}

/// What a task's node of world size `w`×`h` shows at content size `scale`: the richest level
/// whose content `fit` fits in it.
pub fn task_level(size: (f32, f32), scale: f32, fit: &TaskFit) -> TaskLevel {
    task_fit(size, scale, fit).level
}

/// `task_level`, with its hint.
pub fn task_fit(size: (f32, f32), scale: f32, fit: &TaskFit) -> Fitted<TaskLevel> {
    let limits = (TASK_RICH_MIN_W, TASK_COMPACT_H);
    let heights = |w| task_level_heights(fit, w).to_vec();
    let fitted = fitting(size, scale, limits, heights, |ix| TaskLevel::ALL[ix].adds());
    Fitted {
        level: TaskLevel::ALL[fitted.level],
        hint: fitted.hint,
        full_h: fitted.full_h,
    }
}

/// How much a PR's node shows, by its size: each level adds to the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum PrLevel {
    // Badge, repo, branch → base, state.
    Compact,
    // + its title, up to two lines: at its default size.
    Title,
    // + its changes and worktree, and its tracked row's agent's live line.
    Details,
    // + its action buttons (Update from main, Pull, Ask agent…, Walkthrough; Create PR).
    Actions,
    // + its description as Markdown: a few lines, "Show more" for the rest.
    Description,
    // Its title and description editable (Update, Generate) instead: an open PR's only.
    Full,
}

impl PrLevel {
    pub const ALL: [PrLevel; 6] = [
        PrLevel::Compact,
        PrLevel::Title,
        PrLevel::Details,
        PrLevel::Actions,
        PrLevel::Description,
        PrLevel::Full,
    ];

    /// What it adds to the level before, for a node's hint.
    pub fn adds(self) -> &'static str {
        match self {
            PrLevel::Compact => "",
            PrLevel::Title => "title",
            PrLevel::Details => "changes",
            PrLevel::Actions => "actions",
            PrLevel::Description => "description",
            PrLevel::Full => "edit form",
        }
    }
}

/// What of a PR's content its node's levels need room for (`pr_level`).
#[derive(Clone, Copy, Debug, Default)]
pub struct PrFit<'a> {
    pub title: &'a str,
    // A row of its changes and worktree.
    pub details: bool,
    // Its tracked row's agent's live line (its top node's), with what it asks as for an
    // agent's node (`AgentFit::questions`, `options`).
    pub live: Option<LiveFit<'a>>,
    pub questions: &'a [(&'a str, &'a str)],
    pub options: Option<&'a [&'a str]>,
    // The labels of its action buttons.
    pub actions: &'a [&'a str],
    // Its description, trimmed; empty for none.
    pub description: &'a str,
    // Its title and description can be edited: an open PR.
    pub editable: bool,
}

/// A PR node's lines of description before "Show more", and a line's height (world units at
/// 100% content).
pub const DESCRIPTION_LINES: usize = 4;
pub const DESCRIPTION_LINE: f32 = TASK_LINE;

// What a PR's node draws (`canvas_view::render_pr_node`), in world units at 100% content, as
// for the task node. Its default size shows its title, two lines of it.
const PR_DEFAULT_H: f32 = 92.;
const PR_MIN_W: f32 = 180.;
const PR_PAD_X: f32 = 13.;
const PR_PAD_Y: f32 = 11.;
const PR_GAP: f32 = 6.;
const PR_HEADER_H: f32 = 19.5;
// Its title's lines and characters (its live line's too).
const PR_LINE: f32 = 21.1;
const PR_CHAR: f32 = 7.84;
// Its description's padding either side (Markdown's), its toggle's line.
const PR_DESCRIPTION_PAD: f32 = 12.;
// The edit form: the title box, the description box's lines, the instructions box, the
// buttons and the gaps between them.
const PR_INPUT_H: f32 = 30.;
const PR_FORM_H: f32 = 3. * PR_INPUT_H + 4. * TASK_LINE + 3. * PR_GAP + TASK_ACTION_H + 4.;

/// How many lines PR description `description` takes as Markdown in `width` (roughly: each
/// block its wrapped lines, and one between blocks).
fn description_lines(description: &str, width: f32) -> usize {
    let blocks = description
        .split("\n\n")
        .filter(|block| !block.trim().is_empty());
    let lines = blocks.map(|block| {
        let lines = block.lines().filter(|line| !line.trim().is_empty());
        lines
            .map(|line| wrapped_lines(line.trim().chars().count(), TASK_CHAR, width))
            .sum::<usize>()
            + 1
    });
    lines.sum::<usize>().saturating_sub(1)
}

/// How many lines of PR description `description` a node of `w` (world, at 100% content) shows
/// before "Show more", and whether it's longer than that: "Show more" under it.
pub fn description_clamp(description: &str, w: f32) -> (usize, bool) {
    let lines = description_lines(description, w - 2. * (PR_PAD_X + PR_DESCRIPTION_PAD));
    (lines.min(DESCRIPTION_LINES), lines > DESCRIPTION_LINES)
}

/// The height a PR node of `w` (world, at 100% content) needs to show each level of `fit`,
/// `PrLevel::ALL`'s order; never less than the level below's.
fn pr_level_heights(fit: &PrFit, w: f32) -> [f32; 6] {
    let text_w = w - 2. * PR_PAD_X;
    let compact = 2. * PR_PAD_Y + PR_HEADER_H;
    let title_lines = wrapped_lines(fit.title.chars().count(), PR_CHAR, text_w).min(2);
    let title = PR_GAP + title_lines as f32 * PR_LINE;
    let live = live_h(fit.live, fit.questions, fit.options, text_w);
    let details = if fit.details { PR_GAP + TASK_LINE } else { 0. } + live;
    let actions = match fit.actions {
        [] => 0.,
        labels => PR_GAP + buttons_h(labels, text_w),
    };
    let description = match fit.description {
        "" => 0.,
        text => {
            let (lines, long) = description_clamp(text, w);
            let toggle = if long { TASK_LINE } else { 0. };
            PR_GAP + lines as f32 * TASK_LINE + toggle
        }
    };
    let full = if fit.editable {
        // The title's and description's boxes instead of them.
        compact + details + actions + PR_GAP + PR_FORM_H
    } else {
        f32::INFINITY
    };
    let mut heights = [
        compact,
        compact + title,
        compact + title + details,
        compact + title + details + actions,
        compact + title + details + actions + description,
        full,
    ];
    for ix in 1..heights.len() {
        heights[ix] = heights[ix].max(heights[ix - 1]);
        // At its default size, its title and no more.
        if ix > 1 {
            heights[ix] = heights[ix].max(PR_DEFAULT_H + 1.);
        }
    }
    heights
}

/// What a PR's node of world size `w`×`h` shows at content size `scale`: the richest level
/// whose content `fit` fits in it.
pub fn pr_level(size: (f32, f32), scale: f32, fit: &PrFit) -> PrLevel {
    pr_fit(size, scale, fit).level
}

/// `pr_level`, with its hint.
pub fn pr_fit(size: (f32, f32), scale: f32, fit: &PrFit) -> Fitted<PrLevel> {
    let heights = |w| pr_level_heights(fit, w).to_vec();
    let fitted = fitting(size, scale, (PR_MIN_W, 0.), heights, |ix| {
        PrLevel::ALL[ix].adds()
    });
    Fitted {
        level: PrLevel::ALL[fitted.level],
        hint: fitted.hint,
        full_h: fitted.full_h,
    }
}

/// How much a task agent's node shows, by its size: each level adds to the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum AgentLevel {
    // Its status dot, name and status: at its default size.
    Compact,
    // + what it's doing, or "Needs you" with ways to answer.
    Live,
    // + its worktree's row: repo · branch, changes, PR badge or stacked PRs.
    Worktree,
    // + buttons opening its panels, and the PR action it needs.
    Buttons,
    // + its todo list's current item and its latest work summary as Markdown.
    Full,
}

impl AgentLevel {
    pub const ALL: [AgentLevel; 5] = [
        AgentLevel::Compact,
        AgentLevel::Live,
        AgentLevel::Worktree,
        AgentLevel::Buttons,
        AgentLevel::Full,
    ];

    /// What it adds to the level before, for a node's hint.
    pub fn adds(self) -> &'static str {
        match self {
            AgentLevel::Compact => "",
            AgentLevel::Live => "what it's doing",
            AgentLevel::Worktree => "worktree",
            AgentLevel::Buttons => "buttons",
            AgentLevel::Full => "todo and summary",
        }
    }
}

/// What of an agent's content its node's levels need room for (`agent_level`).
#[derive(Clone, Copy, Debug, Default)]
pub struct AgentFit<'a> {
    // Its live line, `None` while it's idle.
    pub live: Option<LiveFit<'a>>,
    // While it needs you, the questions it asks (header, text); none for a permission, which
    // has Allow / Deny.
    pub questions: &'a [(&'a str, &'a str)],
    // The options of the one question answered in place, with the free answer box under them.
    pub options: Option<&'a [&'a str]>,
    // The label of the PR action it needs (Create PR, …), or of the one running.
    pub action: Option<&'a str>,
    // Its todo list's current item.
    pub todo: Option<&'a str>,
    // Its latest work summary, trimmed; empty for none.
    pub summary: &'a str,
}

// What an agent's node draws (`canvas_view::render_agent`), in world units at 100% content,
// as for the PR node (the same padding). Its default size shows its header only.
const AGENT_HEADER_H: f32 = 21.;
const AGENT_COMPACT_H: f32 = 2. * PR_PAD_Y + AGENT_HEADER_H;
const AGENT_DEFAULT_W: f32 = 240.;
const AGENT_MIN_W: f32 = 180.;
// An answer button (an option, Allow / Deny), and the free answer's box.
const AGENT_ANSWER_H: f32 = 21.;
const AGENT_INPUT_H: f32 = 30.;
// Between the lines of "Needs you".
const AGENT_LIVE_GAP: f32 = 4.;
// A row of answer buttons wrapped in `width`.
fn answers_h(labels: &[&str], width: f32) -> f32 {
    let (mut lines, mut used) = (1., 0.);
    for label in labels {
        let button = label.chars().count() as f32 * PR_CHAR + TASK_ACTION_PAD;
        if used > 0. && used + AGENT_LIVE_GAP + button > width {
            (lines, used) = (lines + 1., button);
        } else {
            used += if used > 0. { AGENT_LIVE_GAP } else { 0. } + button;
        }
    }
    lines * AGENT_ANSWER_H + (lines - 1.) * AGENT_LIVE_GAP
}

/// The height a live line takes on a PR or agent node with text `text_w` wide (`render_live`):
/// a line while it works; "Needs you", then `questions` and the answers to the one answered in
/// place (`options`, with the free answer box), or Allow / Deny for a permission.
fn live_h(
    live: Option<LiveFit>,
    questions: &[(&str, &str)],
    options: Option<&[&str]>,
    text_w: f32,
) -> f32 {
    match live {
        None => 0.,
        Some(live) if !live.needs_you => PR_GAP + PR_LINE,
        // "Needs you", then the questions and their answers, or Allow / Deny.
        Some(_) => {
            let asked: f32 = (questions.iter())
                .map(|(header, text)| {
                    let header = if header.is_empty() { 0. } else { TASK_LINE };
                    let lines = wrapped_lines(text.chars().count(), PR_CHAR, text_w);
                    AGENT_LIVE_GAP + header + lines as f32 * PR_LINE
                })
                .sum();
            let answers = match (questions, options) {
                ([], _) => AGENT_LIVE_GAP + AGENT_ANSWER_H,
                (_, Some(options)) => {
                    2. * AGENT_LIVE_GAP + answers_h(options, text_w) + AGENT_INPUT_H
                }
                (_, None) => 0.,
            };
            PR_GAP + PR_LINE + asked + answers
        }
    }
}

/// The height an agent node of `w` (world, at 100% content) needs to show each level of `fit`,
/// `AgentLevel::ALL`'s order; never less than the level below's.
fn agent_level_heights(fit: &AgentFit, w: f32) -> [f32; 5] {
    let text_w = w - 2. * PR_PAD_X;
    let compact = AGENT_COMPACT_H;
    let live = live_h(fit.live, fit.questions, fit.options, text_w);
    let worktree = PR_GAP + TASK_LINE;
    // A line of its own, under the buttons.
    let action = fit.action.map_or(0., |_| PR_GAP + TASK_LINE);
    let buttons = PR_GAP + TASK_BUTTONS_H + action;
    let todo = fit.todo.map_or(0., |_| PR_GAP + TASK_LINE);
    let summary = match fit.summary {
        "" => 0.,
        text => {
            let (lines, long) = description_clamp(text, w);
            let toggle = if long { TASK_LINE } else { 0. };
            PR_GAP + lines as f32 * TASK_LINE + toggle
        }
    };
    let mut heights = [
        compact,
        compact + live,
        compact + live + worktree,
        compact + live + worktree + buttons,
        compact + live + worktree + buttons + todo + summary,
    ];
    for ix in 1..heights.len() {
        // Past its default size, whatever it adds.
        heights[ix] = heights[ix].max(heights[ix - 1]).max(compact + 1.);
    }
    heights
}

/// What an agent's node of world size `w`×`h` shows at content size `scale`: the richest level
/// whose content `fit` fits in it.
pub fn agent_level(size: (f32, f32), scale: f32, fit: &AgentFit) -> AgentLevel {
    agent_fit(size, scale, fit).level
}

/// `agent_level`, with its hint.
pub fn agent_fit(size: (f32, f32), scale: f32, fit: &AgentFit) -> Fitted<AgentLevel> {
    let limits = (AGENT_MIN_W, AGENT_COMPACT_H);
    let heights = |w| agent_level_heights(fit, w).to_vec();
    let fitted = fitting(size, scale, limits, heights, |ix| {
        AgentLevel::ALL[ix].adds()
    });
    Fitted {
        level: AgentLevel::ALL[fitted.level],
        hint: fitted.hint,
        full_h: fitted.full_h,
    }
}

/// Where a task's lead is, as its node's status pill says it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeadStatus {
    // Its Claude is open and hasn't proposed a plan yet.
    Planning,
    // Its plan waits for the user's review: it needs you.
    PlanReady,
    // Its plan's agents started.
    Watching,
    // Its Claude isn't running (or is done) with no plan and no agents.
    NoPlan,
}

impl LeadStatus {
    /// Where the lead is: a plan waiting for review first, then agents started, then its Claude
    /// running (`running`: open and not done).
    pub fn of(plan: bool, agents: bool, running: bool) -> LeadStatus {
        match () {
            _ if plan => LeadStatus::PlanReady,
            _ if agents => LeadStatus::Watching,
            _ if running => LeadStatus::Planning,
            _ => LeadStatus::NoPlan,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            LeadStatus::Planning => "Planning",
            LeadStatus::PlanReady => "Plan ready",
            LeadStatus::Watching => "Watching agents",
            LeadStatus::NoPlan => "No plan",
        }
    }
}

/// How much a task lead's node shows, by its size. Not level by level as other nodes: what a
/// lead says changes all the time (a question, its notes, a new plan), and a node choosing what
/// fits would show and hide parts as it does. Past its default size it shows all of it in a
/// body that scrolls, each part collapsible (`canvas_view::render_lead`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LeadLevel {
    // "Lead", its status dot and status pill: at its default size.
    Compact,
    // + what it's doing or asks, its last progress notes, a card per agent of its plan, the
    // plan's note and a button opening its Claude.
    Full,
}

/// How many of the lead's last progress notes its node lists, and lines of a plan card's brief
/// until it's expanded.
pub const LEAD_RECENT: usize = 3;
pub const LEAD_BRIEF_LINES: usize = 2;

// A lead's node at its default size shows its header only (`LeadLevel::Compact`).
const LEAD_COMPACT_H: f32 = AGENT_COMPACT_H;
const LEAD_DEFAULT_W: f32 = 260.;
const LEAD_MIN_W: f32 = 180.;

/// What a lead's node of world size `w`×`h` shows at content size `scale`: its header at its
/// default size or when too narrow, else all of it (scrolling); with its hint.
pub fn lead_fit((w, h): (f32, f32), scale: f32) -> Fitted<LeadLevel> {
    let (w, h) = (w / scale, h / scale);
    let level = match w < LEAD_MIN_W || h <= LEAD_COMPACT_H {
        true => LeadLevel::Compact,
        false => LeadLevel::Full,
    };
    let hint = (level == LeadLevel::Compact && h - LEAD_COMPACT_H >= HINT_H).then_some(Hint::Wider);
    Fitted {
        level,
        hint,
        // Its body scrolls: all of it shows at any height.
        full_h: h.max(LEAD_COMPACT_H) * scale,
    }
}

/// `lead_fit`'s level.
pub fn lead_level(size: (f32, f32), scale: f32) -> LeadLevel {
    lead_fit(size, scale).level
}

/// How much a Claude panel's node shows, by its size (`claude_fit`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum ClaudeLevel {
    // Its header (status) and the first line of its answer, or of what it's doing.
    Compact,
    // + its last prompt on a line, then its answer or live work, scrolling.
    Full,
}

/// A Claude panel's node on the canvas: its own default and smallest size, apart from other
/// panels' (`Canvas::set_claude`).
pub const CLAUDE_DEFAULT: (f32, f32) = (420., 240.);
pub const CLAUDE_MIN: (f32, f32) = (280., 120.);
// Its rows' heights (world units at 100% content), as `canvas_view::render_claude` draws them.
pub const CLAUDE_PAD_Y: f32 = 10.;
pub const CLAUDE_HEADER_H: f32 = 20.;
pub const CLAUDE_LINE_H: f32 = 18.;
pub const CLAUDE_GAP: f32 = 6.;
// Lines of its body worth showing past the prompt strip: fewer and the compact first line
// says as much.
const CLAUDE_BODY_LINES: f32 = 3.;

/// What a Claude node of world size `w`×`h` shows at content size `scale`: compact until it
/// has room for its prompt strip and a few lines of its body, which then scrolls; with its
/// hint.
pub fn claude_fit((_, h): (f32, f32), scale: f32) -> Fitted<ClaudeLevel> {
    let h = h / scale;
    let compact = 2. * CLAUDE_PAD_Y + CLAUDE_HEADER_H + CLAUDE_GAP + CLAUDE_LINE_H;
    let full = compact + CLAUDE_GAP + CLAUDE_BODY_LINES * CLAUDE_LINE_H;
    let level = match h < full {
        true => ClaudeLevel::Compact,
        false => ClaudeLevel::Full,
    };
    let hint = (level == ClaudeLevel::Compact && h - compact >= HINT_H)
        .then_some(Hint::Taller("its prompt and whole answer"));
    Fitted {
        level,
        hint,
        // Its body scrolls: it never grows.
        full_h: h * scale,
    }
}

// A Claude node's overlays (`claude_deck`, `claude_bubbles`, `claude_box`), outside its rect:
// never part of its size, the layout, edges or frames. World units.
// Cards at rest, and with the pointer on the node (the last one sliding out from behind).
const CLAUDE_DECK: usize = 2;
const CLAUDE_DECK_PEEKING: usize = 3;
const CLAUDE_DECK_PEEK: f32 = 11.;
const CLAUDE_DECK_INSET: f32 = 12.;
const CLAUDE_DECK_H: f32 = 80.;
// Bubbles shown fanned out before "Show N earlier"; and how tall all of them get before they
// scroll.
pub const CLAUDE_BUBBLES: usize = 4;
pub const CLAUDE_BUBBLES_MAX_H: f32 = 6. * (CLAUDE_BUBBLE_H + CLAUDE_BUBBLE_GAP);
// How much more each deck card peeks out while the pointer's on the node, per card.
const CLAUDE_DECK_HOVER_PEEK: f32 = 5.;
// The "Show N earlier" / "Show less" link over the bubbles.
pub const CLAUDE_LINK_H: f32 = 24.;
const CLAUDE_BUBBLE_LIFT: f32 = 12.;
pub const CLAUDE_BUBBLE_H: f32 = 32.;
const CLAUDE_BUBBLE_GAP: f32 = 8.;
pub const CLAUDE_BUBBLE_OPEN_H: f32 = 220.;
// A closed bubble's width: room for its `#n` and padding, then per char of its summary.
const CLAUDE_BUBBLE_BASE_W: f32 = 56.;
const CLAUDE_BUBBLE_CHAR_W: f32 = 6.7;
const CLAUDE_BOX_GAP: f32 = 10.;
pub const CLAUDE_BOX_H: f32 = 36.;

/// The cards of a Claude node at `rect` stacked behind it for its `earlier` turns, front first:
/// `CLAUDE_DECK` at rest, each peeking `CLAUDE_DECK_PEEK` higher and `CLAUDE_DECK_INSET`
/// narrower per side than the one in front; at `peek` 1 (the pointer on the node) each
/// `CLAUDE_DECK_HOVER_PEEK` more, and up to `CLAUDE_DECK_PEEKING` cards, the last sliding out
/// from behind the one in front of it as `peek` grows.
pub fn claude_deck(rect: Rect, earlier: usize, peek: f32) -> Vec<Rect> {
    let cards = match peek > 0. {
        true => CLAUDE_DECK_PEEKING,
        false => CLAUDE_DECK,
    };
    let step = CLAUDE_DECK_PEEK + CLAUDE_DECK_HOVER_PEEK * peek;
    (1..=earlier.min(cards))
        .map(|k| {
            // Past the deck at rest: out from behind the card before as it peeks.
            let rise = match k > CLAUDE_DECK {
                true => step * (k - 1) as f32 + step * peek,
                false => step * k as f32,
            };
            let k = k as f32;
            Rect {
                x: rect.x + CLAUDE_DECK_INSET * k,
                y: rect.y - rise,
                w: (rect.w - 2. * CLAUDE_DECK_INSET * k).max(0.),
                h: CLAUDE_DECK_H,
            }
        })
        .collect()
}

/// Where a Claude node at `rect`'s bubbles go, fanned out above it: one per earlier turn with
/// its summary `chars` long, newest first and nearest the node; `open`'s as wide as the node
/// and `CLAUDE_BUBBLE_OPEN_H` tall, those above it moved up.
pub fn claude_bubbles(rect: Rect, chars: &[usize], open: Option<usize>) -> Vec<Rect> {
    let mut bottom = rect.y - CLAUDE_BUBBLE_LIFT;
    chars
        .iter()
        .enumerate()
        .map(|(ix, &chars)| {
            let (w, h) = match open == Some(ix) {
                true => (rect.w, CLAUDE_BUBBLE_OPEN_H),
                false => {
                    let w = CLAUDE_BUBBLE_BASE_W + chars as f32 * CLAUDE_BUBBLE_CHAR_W;
                    (w.min(rect.w), CLAUDE_BUBBLE_H)
                }
            };
            let bubble = Rect {
                x: rect.x,
                y: bottom - h,
                w,
                h,
            };
            bottom = bubble.y - CLAUDE_BUBBLE_GAP;
            bubble
        })
        .collect()
}

/// Where bubble `ix` (0 the newest) of a Claude node at `rect` slides out from: its deck card's
/// strip peeking over the node (as pointed at, the deck's place as it fans out), or behind the
/// node's top past the deck.
pub fn claude_bubble_from(rect: Rect, ix: usize) -> Rect {
    match claude_deck(rect, CLAUDE_DECK_PEEKING, 1.).get(ix) {
        Some(card) => Rect {
            h: CLAUDE_DECK_PEEK,
            ..*card
        },
        None => {
            let inset = CLAUDE_DECK_INSET * (CLAUDE_DECK_PEEKING + 1) as f32;
            Rect {
                x: rect.x + inset,
                y: rect.y,
                w: (rect.w - 2. * inset).max(0.),
                h: CLAUDE_DECK_PEEK,
            }
        }
    }
}

/// How far bubble `ix` is out at the fan's linear progress `t` (0..1): each starting
/// `CLAUDE_STAGGER` of the way after the one before (the first `CLAUDE_BUBBLES`), eased.
pub fn claude_stagger(t: f32, ix: usize) -> f32 {
    let last = (CLAUDE_BUBBLES - 1) as f32;
    let delay = CLAUDE_STAGGER * ix.min(CLAUDE_BUBBLES - 1) as f32;
    ease_out(((t - delay) / (1. - last * CLAUDE_STAGGER)).clamp(0., 1.))
}

// Of the fan's whole move, how much later each bubble starts than the one before.
const CLAUDE_STAGGER: f32 = 0.12;

/// The prototype's ease-out, `cubic-bezier(.2, .8, .2, 1)`, at `t` (0..1).
pub fn ease_out(t: f32) -> f32 {
    // Its ends exactly: a deck at rest has no peeking card (`claude_deck`).
    if t <= 0. || t >= 1. {
        return t.clamp(0., 1.);
    }
    // A cubic Bézier from (0, 0) to (1, 1) with these control points, one coordinate.
    let bezier = |p1: f32, p2: f32, s: f32| {
        let u = 1. - s;
        3. * u * u * s * p1 + 3. * u * s * s * p2 + s * s * s
    };
    // The curve's `s` where x is `t` (x grows with s), by bisection, then its y.
    let (mut lo, mut hi) = (0., 1.);
    for _ in 0..24 {
        let mid = (lo + hi) / 2.;
        if bezier(0.2, 0.2, mid) < t {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    bezier(0.8, 1., (lo + hi) / 2.)
}

impl Rect {
    /// `self` moved `t` (0..1) of the way to `to`: its place and size.
    pub fn lerp(self, to: Rect, t: f32) -> Rect {
        let at = |a: f32, b: f32| a + (b - a) * t;
        Rect {
            x: at(self.x, to.x),
            y: at(self.y, to.y),
            w: at(self.w, to.w),
            h: at(self.h, to.h),
        }
    }
}

/// A value easing between 0 and 1 toward where it was last sent (`set`) over `duration`, the
/// way back too, from wherever it was: a Claude node's fan, deck peek and prompt box.
#[derive(Clone, Copy, Debug)]
pub struct Tween {
    on: bool,
    // Its linear progress when last sent, and when.
    from: f32,
    since: std::time::Instant,
    duration: std::time::Duration,
}

impl Tween {
    pub fn new(duration: std::time::Duration) -> Self {
        Self {
            on: false,
            from: 0.,
            since: std::time::Instant::now(),
            duration,
        }
    }

    /// Sends it toward 1 (`on`) or 0, from where it is at `now`.
    pub fn set(&mut self, on: bool, now: std::time::Instant) {
        if on != self.on {
            self.from = self.linear(now);
            self.since = now;
            self.on = on;
        }
    }

    pub fn on(&self) -> bool {
        self.on
    }

    /// Its linear progress at `now`.
    pub fn linear(&self, now: std::time::Instant) -> f32 {
        let moved = now.saturating_duration_since(self.since).as_secs_f32()
            / self.duration.as_secs_f32().max(f32::EPSILON);
        match self.on {
            true => (self.from + moved).min(1.),
            false => (self.from - moved).max(0.),
        }
    }

    /// Eased.
    pub fn value(&self, now: std::time::Instant) -> f32 {
        ease_out(self.linear(now))
    }

    /// Whether it's still on its way at `now`.
    pub fn moving(&self, now: std::time::Instant) -> bool {
        let at = self.linear(now);
        if self.on { at < 1. } else { at > 0. }
    }
}

/// A Claude node at `rect`'s prompt box: floating just under it, as wide.
pub fn claude_box(rect: Rect) -> Rect {
    Rect {
        x: rect.x,
        y: rect.y + rect.h + CLAUDE_BOX_GAP,
        w: rect.w,
        h: CLAUDE_BOX_H,
    }
}

/// How much a repo's node shows, by its size: each level adds to the one before.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum RepoLevel {
    // Its name and its own checkout against origin: at its default size.
    Compact,
    // + a row per worktree: branch, changes, PR badge.
    Worktrees,
    // + each worktree's buttons opening its panels.
    Buttons,
    // + the latest commits on its own checkout.
    Full,
}

impl RepoLevel {
    pub const ALL: [RepoLevel; 4] = [
        RepoLevel::Compact,
        RepoLevel::Worktrees,
        RepoLevel::Buttons,
        RepoLevel::Full,
    ];

    /// What it adds to the level before, for a node's hint.
    pub fn adds(self) -> &'static str {
        match self {
            RepoLevel::Compact => "",
            RepoLevel::Worktrees => "worktrees",
            RepoLevel::Buttons => "panel buttons",
            RepoLevel::Full => "latest commits",
        }
    }
}

/// What of a repo's content its node's levels need room for (`repo_level`).
#[derive(Clone, Copy, Debug, Default)]
pub struct RepoFit {
    pub worktrees: usize,
    // Its commit list's rows: `None` outside git (no list); a line ("Loading…", "No commits")
    // when none.
    pub commits: Option<usize>,
}

/// How many of a repo's latest commits its node lists.
pub const REPO_COMMITS: usize = 8;

// What a repo's node draws (`canvas_view::render_repo`), in world units at 100% content, as
// for the PR node (the same padding). Its default size shows its header only.
const REPO_HEADER_H: f32 = 21.;
const REPO_COMPACT_H: f32 = 2. * PR_PAD_Y + REPO_HEADER_H;
const REPO_MIN_W: f32 = 200.;
// Between a worktree's row and its buttons, and between commit rows.
const REPO_ROW_GAP: f32 = 2.;

/// The height a repo node needs to show each level of `fit`, `RepoLevel::ALL`'s order; never
/// less than the level below's.
fn repo_level_heights(fit: &RepoFit) -> [f32; 4] {
    let compact = REPO_COMPACT_H;
    let rows = fit.worktrees as f32;
    let worktrees = rows * (PR_GAP + TASK_LINE);
    let buttons = rows * (REPO_ROW_GAP + TASK_BUTTONS_H);
    let commits = fit.commits.map_or(0., |commits| {
        let rows = commits.max(1) as f32;
        PR_GAP + rows * TASK_LINE + (rows - 1.) * REPO_ROW_GAP
    });
    let mut heights = [
        compact,
        compact + worktrees,
        compact + worktrees + buttons,
        compact + worktrees + buttons + commits,
    ];
    for ix in 1..heights.len() {
        // Past its default size, whatever it adds.
        heights[ix] = heights[ix].max(heights[ix - 1]).max(compact + 1.);
    }
    heights
}

/// What a repo's node of world size `w`×`h` shows at content size `scale`: the richest level
/// whose content `fit` fits in it.
pub fn repo_level(size: (f32, f32), scale: f32, fit: &RepoFit) -> RepoLevel {
    repo_fit(size, scale, fit).level
}

/// `repo_level`, with its hint.
pub fn repo_fit(size: (f32, f32), scale: f32, fit: &RepoFit) -> Fitted<RepoLevel> {
    let limits = (REPO_MIN_W, REPO_COMPACT_H);
    let heights = |_| repo_level_heights(fit).to_vec();
    let fitted = fitting(size, scale, limits, heights, |ix| RepoLevel::ALL[ix].adds());
    Fitted {
        level: RepoLevel::ALL[fitted.level],
        hint: fitted.hint,
        full_h: fitted.full_h,
    }
}

/// A node at `x`, `y` (its top left, world units), opened from `parent`'s node; its size once
/// resized (else its item's), and its content's size apart from the zoom (1 = as the zoom).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Node {
    pub item: Item,
    pub x: f32,
    pub y: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Item>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<(f32, f32)>,
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub scale: f32,
    // Shrunk to the trail of its flow (`canvas_flow::trail`): its header only, `TRAIL_W` ×
    // `TRAIL_H`. Worked out again as it draws.
    #[serde(skip)]
    pub trail: bool,
    // A Claude panel's node (`Canvas::set_claude`): its kind's smallest size is its own.
    // Worked out again as it draws.
    #[serde(skip)]
    pub claude: bool,
}

// A trail node's size: a header row (kind icon, title, status dot, expand button).
pub const TRAIL_W: f32 = 210.;
pub const TRAIL_H: f32 = AGENT_COMPACT_H;

fn one() -> f32 {
    1.
}

fn is_one(scale: &f32) -> bool {
    *scale == 1.
}

impl Node {
    pub fn new(item: Item, x: f32, y: f32, parent: Option<Item>) -> Self {
        Self {
            item,
            x,
            y,
            parent,
            size: None,
            scale: 1.,
            trail: false,
            claude: false,
        }
    }

    pub fn rect(&self) -> Rect {
        let (w, h) = match self.trail {
            true => (TRAIL_W, TRAIL_H),
            false => self.size.unwrap_or_else(|| self.item.size()),
        };
        Rect {
            x: self.x,
            y: self.y,
            w,
            h,
        }
    }

    /// Its rect as drawn, `drawn_h` (world) tall once drawn: a card that grows with what it
    /// shows is taller than its size, never shorter. What its edges attach to.
    pub fn drawn_rect(&self, drawn_h: Option<f32>) -> Rect {
        let rect = self.rect();
        Rect {
            h: drawn_h.map_or(rect.h, |h| h.max(rect.h)),
            ..rect
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn contains(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x <= self.x + self.w && y >= self.y && y <= self.y + self.h
    }

    /// The rect with corners `a` and `b`, whichever way round: a marquee dragged from `a` to `b`.
    pub fn spanning(a: (f32, f32), b: (f32, f32)) -> Rect {
        Rect {
            x: a.0.min(b.0),
            y: a.1.min(b.1),
            w: (a.0 - b.0).abs(),
            h: (a.1 - b.1).abs(),
        }
    }

    /// Whether the two overlap (touching edges count).
    pub fn intersects(&self, other: &Rect) -> bool {
        self.x <= other.x + other.w
            && other.x <= self.x + self.w
            && self.y <= other.y + other.h
            && other.y <= self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
}

/// Whether the two overlap by more than touching edges: what a frame pushes.
fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

/// How far along an eased move is at `t` (0 to 1 of its time): fast first, settling at the end.
pub fn eased(t: f32) -> f32 {
    let t = t.clamp(0., 1.);
    1. - (1. - t).powi(3)
}

/// Chain `ids` as task items.
fn chain_items(ids: &[String]) -> Vec<Item> {
    (ids.iter())
        .map(|id| Item::Task { id: id.clone() })
        .collect()
}

/// Where each task of a chain goes in its grid, as (column, row), for `order` (its ids,
/// dependencies first, as `task::linked_chain` gives them) and `deps` (dependency id,
/// dependent id). Its row is its depth: one under the lowest of its dependencies, the roots
/// on row 0. Its column is its branch: a task's first dependent (in `order`) goes on in its
/// column; each further one starts a new column right of those used so far, as does each
/// root but the first. A task with several dependencies goes on in the first one's column
/// that hasn't gone on yet, else a new one. A plain chain is one column.
pub fn chain_grid(order: &[String], deps: &[(String, String)]) -> Vec<(usize, usize)> {
    let mut cells: Vec<(usize, usize)> = Vec::new();
    // Whether a task's column goes on under it already (its first dependent took it), so
    // that each column is one line of tasks and no two share a cell.
    let mut went_on = vec![false; order.len()];
    let mut columns = 0;
    for (ix, id) in order.iter().enumerate() {
        // Its dependencies in the chain, before it in `order` (placed), in that order.
        let mut on: Vec<usize> = (deps.iter())
            .filter(|(_, user)| user == id)
            .filter_map(|(dep, _)| order.iter().position(|other| other == dep))
            .filter(|&dep| dep < ix)
            .collect();
        on.sort_unstable();
        on.dedup();
        let row = (on.iter()).map(|&dep| cells[dep].1 + 1).max().unwrap_or(0);
        let column = match on.iter().find(|&&dep| !went_on[dep]) {
            Some(&dep) => {
                went_on[dep] = true;
                cells[dep].0
            }
            None => {
                columns += 1;
                columns - 1
            }
        };
        cells.push((column, row));
    }
    cells
}

/// Each grid cell's top left from the grid's, for nodes of `sizes`: columns `CHAIN_GAP_X`
/// apart, each as wide as its widest node; rows `CHAIN_GAP_Y` apart, each as tall as its
/// tallest node, so that a row's nodes line up.
fn grid_offsets(cells: &[(usize, usize)], sizes: &[(f32, f32)]) -> Vec<(f32, f32)> {
    let columns = cells.iter().map(|cell| cell.0 + 1).max().unwrap_or(0);
    let rows = cells.iter().map(|cell| cell.1 + 1).max().unwrap_or(0);
    let (mut widths, mut heights) = (vec![0f32; columns], vec![0f32; rows]);
    for (&(column, row), &(w, h)) in cells.iter().zip(sizes) {
        widths[column] = widths[column].max(w);
        heights[row] = heights[row].max(h);
    }
    let starts = |sizes: &[f32], gap: f32| -> Vec<f32> {
        (sizes.iter())
            .scan(0., |at, size| {
                let start = *at;
                *at += size + gap;
                Some(start)
            })
            .collect()
    };
    let (xs, ys) = (starts(&widths, CHAIN_GAP_X), starts(&heights, CHAIN_GAP_Y));
    (cells.iter())
        .map(|&(column, row)| (xs[column], ys[row]))
        .collect()
}

/// The placed chain task (an index into the grid's `cells`, `on` saying which are on the
/// canvas) to place task `ix` from: its dependency in its column, else the nearest in its
/// column, else a dependency, else a dependent, nearest rows first; with `any`, else any
/// placed one.
fn chain_neighbour(
    ix: usize,
    ids: &[String],
    deps: &[(String, String)],
    cells: &[(usize, usize)],
    on: &[bool],
    any: bool,
) -> Option<usize> {
    let linked =
        |dep: usize, user: usize| (deps.iter()).any(|(d, u)| *d == ids[dep] && *u == ids[user]);
    (0..cells.len())
        .filter(|&other| other != ix && on[other])
        .filter_map(|other| {
            let column = cells[other].0 == cells[ix].0;
            let rank = match () {
                _ if column && linked(other, ix) => 0,
                _ if column => 1,
                _ if linked(other, ix) => 2,
                _ if linked(ix, other) => 3,
                _ if any => 4,
                _ => return None,
            };
            Some(((rank, cells[other].1.abs_diff(cells[ix].1), other), other))
        })
        .min_by_key(|(key, _)| *key)
        .map(|(_, other)| other)
}

/// The smallest rect around `rects`; `None` for none.
pub fn bounds(rects: impl IntoIterator<Item = Rect>) -> Option<Rect> {
    rects.into_iter().reduce(|a, b| {
        let (x, y) = (a.x.min(b.x), a.y.min(b.y));
        let right = (a.x + a.w).max(b.x + b.w);
        let bottom = (a.y + a.h).max(b.y + b.h);
        Rect {
            x,
            y,
            w: right - x,
            h: bottom - y,
        }
    })
}

/// Top-left places for blocks of `sizes`, in order, in rows of about √n from `at`, `gap` apart
/// both ways (a row as tall as its tallest): Compact selection's packing.
pub fn pack(sizes: &[(f32, f32)], at: (f32, f32), gap: f32) -> Vec<(f32, f32)> {
    let per_row = (sizes.len() as f32).sqrt().ceil().max(1.) as usize;
    let mut places = Vec::new();
    let mut y = at.1;
    for row in sizes.chunks(per_row) {
        let mut x = at.0;
        for (w, _) in row {
            places.push((x, y));
            x += w + gap;
        }
        y += row.iter().map(|(_, h)| *h).fold(0., f32::max) + gap;
    }
    places
}

// One of Compact's blocks: a node with its group, top first, and where its top left was.
type Block = (Vec<Item>, (f32, f32));

/// Where the canvas is looked at from: a point on screen is `world * zoom + (x, y)`, relative to
/// the canvas' top left.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Camera {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            x: 0.,
            y: 0.,
            zoom: 1.,
        }
    }
}

impl Camera {
    pub fn to_screen(&self, (x, y): (f32, f32)) -> (f32, f32) {
        (x * self.zoom + self.x, y * self.zoom + self.y)
    }

    pub fn to_world(&self, (x, y): (f32, f32)) -> (f32, f32) {
        ((x - self.x) / self.zoom, (y - self.y) / self.zoom)
    }

    /// Zoomed to `zoom` (clamped) keeping the world point under `screen` where it is.
    pub fn zoomed_at(&self, screen: (f32, f32), zoom: f32) -> Camera {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (wx, wy) = self.to_world(screen);
        Camera {
            x: screen.0 - wx * zoom,
            y: screen.1 - wy * zoom,
            zoom,
        }
    }

    /// Looking at `rect`'s center in the middle of a `viewport` (width, height) at `zoom`.
    pub fn centered(rect: Rect, viewport: (f32, f32), zoom: f32) -> Camera {
        let zoom = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        let (cx, cy) = rect.center();
        Camera {
            x: viewport.0 / 2. - cx * zoom,
            y: viewport.1 / 2. - cy * zoom,
            zoom,
        }
    }

    /// Showing all of `rect` in `viewport` with `pad` around it, zoomed in no further than
    /// `max_zoom`.
    pub fn fit(rect: Rect, viewport: (f32, f32), pad: f32, max_zoom: f32) -> Camera {
        let room = |size: f32| (size - pad * 2.).max(1.);
        let zoom = (room(viewport.0) / rect.w.max(1.))
            .min(room(viewport.1) / rect.h.max(1.))
            .min(max_zoom);
        Camera::centered(rect, viewport, zoom)
    }

    /// Moved just enough for all of `rect` to be in `viewport` with `pad` around it, at the
    /// same zoom (itself when it's in view already); zoomed out to fit when it's too big.
    pub fn revealing(&self, rect: Rect, viewport: (f32, f32), pad: f32) -> Camera {
        let fits = |size: f32, room: f32| size * self.zoom <= room - pad * 2.;
        if !fits(rect.w, viewport.0) || !fits(rect.h, viewport.1) {
            return Camera::fit(rect, viewport, pad, self.zoom);
        }
        // How far the rect sticks out past the padded edge on one axis, on screen: what the
        // camera moves by (0 when it's in).
        let shift = |start: f32, size: f32, room: f32| {
            let (lo, hi) = (start, start + size * self.zoom);
            if lo < pad {
                pad - lo
            } else if hi > room - pad {
                room - pad - hi
            } else {
                0.
            }
        };
        let (sx, sy) = self.to_screen((rect.x, rect.y));
        Camera {
            x: self.x + shift(sx, rect.w, viewport.0),
            y: self.y + shift(sy, rect.h, viewport.1),
            zoom: self.zoom,
        }
    }

    /// Between `self` (at 0) and `to` (at 1), eased out: fast first, settling at the end.
    pub fn eased_to(&self, to: &Camera, t: f32) -> Camera {
        let e = eased(t);
        let mix = |a: f32, b: f32| a + (b - a) * e;
        Camera {
            x: mix(self.x, to.x),
            y: mix(self.y, to.y),
            zoom: mix(self.zoom, to.zoom),
        }
    }

    /// Where the workspace's name goes in the grid on a `size` screen (its top-left corners,
    /// on screen): every `WATERMARK_SECTIONS` major squares, each row shifted by its own
    /// whole number of them, with a name of size `text` cut by the left or top edge still in.
    pub fn watermark_spots(&self, (w, h): (f32, f32), text: (f32, f32)) -> Vec<(f32, f32)> {
        let section = self.grid_step() * MAJOR_STEPS;
        let (across, down) = WATERMARK_SECTIONS;
        let (period_x, period_y) = (section * across as f32, section * down as f32);
        let mut spots = Vec::new();
        let mut y = self.y.rem_euclid(period_y) - period_y;
        while y < h {
            // The row's shift goes by its place in the world, so it stays as the camera pans.
            let row = ((y - self.y) / period_y).round() as i64;
            let shift = section * (row_hash(row) % across) as f32;
            let mut x = (self.x + shift).rem_euclid(period_x) - period_x;
            while x < w {
                if x + text.0 > 0. && y + text.1 > 0. {
                    spots.push((x, y));
                }
                x += period_x;
            }
            y += period_y;
        }
        spots
    }

    /// Spacing of the background's dots on screen: the grid's, doubled while they'd be too
    /// dense.
    pub fn grid_step(&self) -> f32 {
        let mut step = GRID * self.zoom;
        while step < MIN_GRID_ON_SCREEN {
            step *= 2.;
        }
        step
    }
}

/// The canvas: its nodes, drawn in order (the last on top), the camera, and the nodes taken
/// off it as they were (place, size, content size), so they come back that way.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Canvas {
    pub camera: Camera,
    pub nodes: Vec<Node>,
    #[serde(
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "remembered_nodes"
    )]
    pub remembered: Vec<Node>,
    // The selected nodes, the last one clicked last; a stack's PR nodes count as one through
    // any of them (`groups_of`). Saved, so a restart keeps it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub selected: Vec<Item>,
    // The tasks' flows, each drawn in a frame that pushes other nodes out of its way
    // (`lay_out`); the oldest first, which pushes the others.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub flows: Vec<Flow>,
}

/// A task's flow: its task node and the nodes laid out with it (`flow_layout`), in the order
/// they joined, inside its frame.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Flow {
    pub task: String,
    pub items: Vec<Item>,
    // Its nodes waiting on the user, each with how many ports it shows (`canvas_ports`): their
    // ranks leave room for them and its frame takes them in. Worked out again as it draws.
    #[serde(skip)]
    pub ports: Vec<(Item, usize)>,
    // Its trail nodes the user opened again: shown whole while they'd be trail.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub opened: Vec<Item>,
    // Its nodes the user put by hand (dragged, resized, compacted, aligned), each with its
    // offset from the flow's origin: the layout keeps them there (`place_by_hand`). The
    // origin is the task node's top left, less the task node's own offset when it's here
    // (moved alone): so the task node moves without the rest, the frame wrapping them all.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub placed: Vec<(Item, (f32, f32))>,
}

impl Flow {
    /// How far its task node was moved alone from where its layout starts.
    pub fn task_offset(&self) -> (f32, f32) {
        (self.placed.iter())
            .find(|(item, _)| matches!(item, Item::Task { id } if *id == self.task))
            .map_or((0., 0.), |(_, offset)| *offset)
    }
}

// A flow's ranks, left to right: its nodes stacked `FLOW_GAP_Y` apart, `FLOW_GAP_X` (after a
// rank showing ports, `FLOW_PORTS_GAP_X`) between ranks.
pub const FLOW_GAP_Y: f32 = 44.;
pub const FLOW_GAP_X: f32 = 110.;
pub const FLOW_PORTS_GAP_X: f32 = PORTS_OFF_X + PORTS_W + 40.;
// A node's ports: a column `PORTS_OFF_X` right of its right edge, `PORTS_W` wide, under a
// label `PORTS_LABEL_H` high, each port up to `PORT_H` high, `PORT_GAP` apart.
pub const PORTS_OFF_X: f32 = 64.;
pub const PORTS_W: f32 = 240.;
pub const PORTS_LABEL_H: f32 = 20.;
pub const PORT_H: f32 = 44.;
pub const PORT_GAP: f32 = 8.;
// The "More…" port: a pill `MORE_W` × `MORE_H`, under a waiting node's ports `MORE_GAP` below
// the last (else at its node's top right); what it opens overlays.
pub const MORE_W: f32 = 96.;
pub const MORE_H: f32 = 26.;
pub const MORE_GAP: f32 = 14.;
// A frame's room around its nodes, and above them for its label.
pub const FRAME_PAD: f32 = 20.;
pub const FRAME_LABEL_H: f32 = 22.;
// How far right of what pushes it a pushed node ends up.
pub const PUSH_GAP: f32 = 32.;

/// One rank of a flow: its slots' sizes, top to bottom, and whether its nodes show ports (more
/// room after it).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rank {
    pub sizes: Vec<(f32, f32)>,
    pub ports: bool,
}

/// Where each slot of `ranks` goes (its top left): ranks left to right from `at`, the first
/// rank's top left; each rank a column centered on the first rank's middle.
pub fn flow_layout(at: (f32, f32), ranks: &[Rank]) -> Vec<Vec<(f32, f32)>> {
    let column_h = |rank: &Rank| {
        let gaps = rank.sizes.len().saturating_sub(1) as f32 * FLOW_GAP_Y;
        rank.sizes.iter().map(|(_, h)| h).sum::<f32>() + gaps
    };
    let middle = at.1 + ranks.first().map_or(0., column_h) / 2.;
    let mut x = at.0;
    (ranks.iter())
        .map(|rank| {
            let mut y = middle - column_h(rank) / 2.;
            let places = (rank.sizes.iter())
                .map(|(_, h)| {
                    let place = (x, y);
                    y += h + FLOW_GAP_Y;
                    place
                })
                .collect();
            let w = rank.sizes.iter().map(|(w, _)| *w).fold(0., f32::max);
            x += w + if rank.ports {
                FLOW_PORTS_GAP_X
            } else {
                FLOW_GAP_X
            };
            places
        })
        .collect()
}

/// Where the column of `count` ports of the node at `node` goes (world), as tall as they'd be
/// with the More… port under them.
pub fn ports_rect(node: Rect, count: usize) -> Rect {
    let h = PORTS_LABEL_H + count as f32 * (PORT_H + PORT_GAP) + MORE_GAP + MORE_H;
    Rect {
        x: node.x + node.w + PORTS_OFF_X,
        y: node.y,
        w: PORTS_W,
        h,
    }
}

/// Which rank of its flow a node goes in: the task, its lead, its agents, their PRs.
pub fn flow_rank(item: &Item) -> usize {
    match item {
        Item::Task { .. } => 0,
        Item::Lead { .. } => 1,
        Item::Agent { .. } => 2,
        _ => 3,
    }
}

/// The frame around a flow's nodes' `rect`.
pub fn frame_around(rect: Rect) -> Rect {
    Rect {
        x: rect.x - FRAME_PAD,
        y: rect.y - FRAME_PAD - FRAME_LABEL_H,
        w: rect.w + 2. * FRAME_PAD,
        h: rect.h + 2. * FRAME_PAD + FRAME_LABEL_H,
    }
}

/// What `Canvas::preview` says a flow's new nodes would do: where each ghost would go (its top
/// left), and where the nodes it would move would go.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Preview {
    pub ghosts: Vec<(f32, f32)>,
    pub moved: Vec<(Item, (f32, f32))>,
}

/// How the selection's Align / Distribute rows line its groups up (`Canvas::arrange`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arrange {
    // Align lines them up without overlap, `COMPACT_GAP` apart, from the selection's top left,
    // keeping their order (`line_up`).
    // Their left edges on the selection's left: a column, top to bottom.
    Left,
    // Their tops on the selection's top: a row, left to right.
    Top,
    // Their horizontal centers on one vertical line (the selection's middle): a column.
    CenterX,
    // Their vertical centers on one horizontal line: a row.
    CenterY,
    // Equal gaps between them, the outermost staying; with no room for that (the gaps would
    // be negative, as for a column distributed horizontally) a row / column `COMPACT_GAP`
    // apart from the first one instead, so nothing ends up overlapping.
    DistributeX,
    DistributeY,
}

impl Arrange {
    /// How many groups it needs to change anything.
    pub fn needs(self) -> usize {
        match self {
            Arrange::DistributeX | Arrange::DistributeY => 3,
            _ => 2,
        }
    }
}

/// Align's moves: `groups` sorted (by y then x for a column, x then y for a row) and laid one
/// after the other from the selection's start, `COMPACT_GAP` apart; `cross` gives each one's
/// move across the line (onto an edge or a center line).
fn line_up(
    groups: &mut [(Vec<Item>, Rect)],
    column: bool,
    cross: impl Fn(&Rect) -> f32,
) -> Vec<(f32, f32)> {
    // (along, across) the line.
    let key = |r: &Rect| if column { (r.y, r.x) } else { (r.x, r.y) };
    groups.sort_by(|(_, a), (_, b)| {
        let (a, b) = (key(a), key(b));
        a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1))
    });
    // The first one's start is the selection's (its top for a column, its left for a row).
    let Some(mut at) = groups.first().map(|(_, r)| key(r).0) else {
        return Vec::new();
    };
    (groups.iter())
        .map(|(_, r)| {
            let (start, length) = if column { (r.y, r.h) } else { (r.x, r.w) };
            let along = at - start;
            at += length + COMPACT_GAP;
            if column {
                (cross(r), along)
            } else {
                (along, cross(r))
            }
        })
        .collect()
}

/// A remembered node as saved: a node, or (before format 11) only its item and place.
#[derive(Deserialize)]
#[serde(untagged)]
enum Remembered {
    Node(Node),
    Place(Item, f32, f32),
}

/// `Canvas::remembered` from either format: an old place at its kind's size and 100%.
fn remembered_nodes<'de, D: serde::Deserializer<'de>>(de: D) -> Result<Vec<Node>, D::Error> {
    let saved: Vec<Remembered> = Deserialize::deserialize(de)?;
    Ok((saved.into_iter())
        .map(|entry| match entry {
            Remembered::Node(node) => node,
            Remembered::Place(item, x, y) => Node::new(item, x, y, None),
        })
        .collect())
}

impl Canvas {
    pub fn node(&self, item: &Item) -> Option<&Node> {
        self.nodes.iter().find(|node| node.item == *item)
    }

    pub fn contains(&self, item: &Item) -> bool {
        self.node(item).is_some()
    }

    /// `item`'s size: its node's, else as it was when taken off, else its kind's.
    fn size_of(&self, item: &Item) -> (f32, f32) {
        let rect = (self
            .node(item)
            .or_else(|| self.remembered.iter().find(|n| n.item == *item)))
        .map(Node::rect);
        rect.map_or_else(|| item.size(), |rect| (rect.w, rect.h))
    }

    /// `item`'s node at `x`, `y` hanging from `parent`, at the size and content size it had
    /// when taken off (else its kind's, 100%); what's remembered of it is used up.
    fn restored(&mut self, item: &Item, (x, y): (f32, f32), parent: Option<Item>) -> Node {
        let old = (self.remembered.iter().position(|node| node.item == *item))
            .map(|ix| self.remembered.remove(ix));
        Node {
            size: old.as_ref().and_then(|old| old.size),
            scale: old.map_or(1., |old| old.scale),
            ..Node::new(item.clone(), x, y, parent)
        }
    }

    /// Puts `item` on the canvas, opened from `parent` (when that's on it): at `at` (world:
    /// where the menu opening it was), else where it was when taken off, else right of its
    /// parent (`child_place`), else centered on `center`; at the size it had when taken off.
    /// Nothing when it's there already.
    pub fn add(
        &mut self,
        item: Item,
        parent: Option<Item>,
        at: Option<(f32, f32)>,
        center: (f32, f32),
    ) {
        if self.contains(&item) {
            return;
        }
        let parent = parent.filter(|parent| self.contains(parent));
        let remembered = (self.remembered.iter())
            .find(|node| node.item == item)
            .map(|node| (node.x, node.y));
        let place = match (at, remembered, &parent) {
            (Some(at), ..) | (None, Some(at), _) => at,
            (None, None, Some(parent)) => self.child_place(&item, parent),
            (None, None, None) => {
                let (w, h) = self.size_of(&item);
                (center.0 - w / 2., center.1 - h / 2.)
            }
        };
        let node = self.restored(&item, place, parent);
        self.nodes.push(node);
    }

    /// Puts `item` right next to `parent`'s node (opened from its menu): where it is now, not
    /// where `item` was when taken off (its size then kept). Nothing when `item` is there
    /// already or `parent` isn't.
    pub fn add_next_to(&mut self, item: Item, parent: Item) {
        if self.contains(&item) || !self.contains(&parent) {
            return;
        }
        let place = self.child_place(&item, &parent);
        let node = self.restored(&item, place, Some(parent));
        self.nodes.push(node);
    }

    /// Where `item`, a new child of `parent`, goes: right of it, from its top down under the
    /// children there; children dragged out of that column or further down don't count.
    fn child_place(&self, item: &Item, parent: &Item) -> (f32, f32) {
        let Some(rect) = self.node(parent).map(Node::rect) else {
            return (0., 0.);
        };
        let (w, h) = self.size_of(item);
        let x = rect.x + rect.w + CHILD_GAP_X;
        let column: Vec<Rect> = (self.children(parent).iter())
            .filter_map(|child| self.node(child))
            .map(Node::rect)
            .filter(|child| child.x < x + w && child.x + child.w > x)
            .collect();
        // Moves down past each child in the way until there's room; `y` only grows, past
        // each one, so this ends.
        let mut y = rect.y;
        while let Some(below) = (column.iter())
            .filter(|child| child.y < y + h + CHILD_GAP_Y && child.y + child.h + CHILD_GAP_Y > y)
            .map(|child| child.y + child.h + CHILD_GAP_Y)
            .reduce(f32::max)
        {
            y = below;
        }
        (x, y)
    }

    /// Nodes opened from `item`'s, in the order added.
    pub fn children(&self, item: &Item) -> Vec<Item> {
        (self.nodes.iter())
            .filter(|node| node.parent.as_ref() == Some(item))
            .map(|node| node.item.clone())
            .collect()
    }

    /// `item`'s children, theirs, and so on.
    pub fn descendants(&self, item: &Item) -> Vec<Item> {
        let mut found = Vec::new();
        let mut next = self.children(item);
        while let Some(child) = next.pop() {
            if found.contains(&child) {
                continue;
            }
            next.extend(self.children(&child));
            found.push(child);
        }
        found
    }

    /// Puts a stack's PR nodes `items` (bottom first) over its bottom part's node, which must be
    /// on the canvas already: a column, each part over the one below and hanging from it. A part
    /// there already stays where it is; one taken off comes back at its size then.
    pub fn stack_up(&mut self, items: &[Item]) {
        for pair in items.windows(2) {
            let (below, item) = (&pair[0], &pair[1]);
            if self.contains(item) {
                continue;
            }
            let Some(rect) = self.node(below).map(Node::rect) else {
                return;
            };
            // As the stack is now, not where the part was when taken off.
            let y = rect.y - self.size_of(item).1 - STACK_GAP_Y;
            let node = self.restored(item, (rect.x, y), Some(below.clone()));
            self.nodes.push(node);
        }
    }

    /// The nodes that move with `item`'s (itself first): a stack's PR nodes, each hanging from
    /// the part below; only itself otherwise.
    pub fn group(&self, item: &Item) -> Vec<Item> {
        let mut found = vec![item.clone()];
        if !matches!(item, Item::Pr { .. }) {
            return found;
        }
        let mut ix = 0;
        while let Some(at) = found.get(ix).cloned() {
            ix += 1;
            let node = self.node(&at);
            // The part below it, and those over it.
            let below = (node.and_then(|node| node.parent.clone()))
                .filter(|parent| matches!(parent, Item::Pr { .. }));
            let above =
                (self.children(&at).into_iter()).filter(|child| matches!(child, Item::Pr { .. }));
            for next in below.into_iter().chain(above) {
                if !found.contains(&next) {
                    found.push(next);
                }
            }
        }
        found
    }

    /// `item`'s group (`group`) with what was opened from each of them: what Remove and a ⇧-drag
    /// take along.
    pub fn family(&self, item: &Item) -> Vec<Item> {
        let mut found = Vec::new();
        for member in self.group(item) {
            for next in std::iter::once(member.clone()).chain(self.descendants(&member)) {
                if !found.contains(&next) {
                    found.push(next);
                }
            }
        }
        found
    }

    /// `items` with each one's group (with `family`, its family), each once: what a selection
    /// draws as selected and drags.
    pub fn groups_of(&self, items: &[Item], family: bool) -> Vec<Item> {
        let mut found: Vec<Item> = Vec::new();
        for item in items {
            let members = match family {
                true => self.family(item),
                false => self.group(item),
            };
            for member in members {
                if !found.contains(&member) {
                    found.push(member);
                }
            }
        }
        found
    }

    /// Chain `ids`' task nodes (dependencies first, `deps` as (dependency, dependent))
    /// compacted together (`compact`), then laid out again as their grid (`chain_grid`) from
    /// where the compacted ones' top left is.
    pub fn compact_chain(&mut self, ids: &[String], deps: &[(String, String)]) {
        let items = chain_items(ids);
        self.compact(&items, std::slice::from_ref(&items), &[]);
        // A task with a flow takes its frame's room (`chain_unit`), as big as its compacted
        // nodes laid out make it.
        if items.iter().any(|item| self.flow_of(item).is_some()) {
            self.lay_out(&[]);
        }
        let units: Vec<Option<Rect>> = (items.iter())
            .map(|item| self.chain_unit(item).map(|(rect, _)| rect))
            .collect();
        let Some(top) = bounds(units.iter().flatten().copied()) else {
            return;
        };
        let sizes: Vec<(f32, f32)> = (items.iter().zip(&units))
            .map(|(item, rect)| rect.map_or(item.size(), |r| (r.w, r.h)))
            .collect();
        let offsets = grid_offsets(&chain_grid(ids, deps), &sizes);
        for (item, (dx, dy)) in items.iter().zip(offsets) {
            self.move_unit(item, (top.x + dx, top.y + dy));
        }
    }

    /// Compact selection: `items`' nodes back to their kind's size (their content size kept),
    /// packed close together from where their top left was. Related ones go together (blocks
    /// that `related`'s lists link, directly or through a shared node), each group's nodes
    /// in columns by depth, parents left of their children (each depth packed by `pack`),
    /// left of its panels; the groups packed in reading order. A stack is one
    /// block, its parts a column again.
    ///
    /// With nodes of several task areas (flows), or of one and others, each area is
    /// compacted on its own and the areas stacked top to bottom in `order` (the task list's),
    /// framed whole; the other nodes in a row under them.
    pub fn compact(&mut self, items: &[Item], related: &[Vec<Item>], order: &[String]) {
        let before = self.spots();
        // Each block: its members top first, and where its top left was.
        let mut blocks: Vec<(Vec<Item>, (f32, f32))> = Vec::new();
        for item in self.groups_of(items, false) {
            if blocks.iter().any(|(members, _)| members.contains(&item)) {
                continue;
            }
            let mut members: Vec<&Node> = (self.group(&item).iter())
                .filter_map(|member| self.node(member))
                .collect();
            members.sort_by(|a, b| a.y.total_cmp(&b.y));
            let Some(rect) = bounds(members.iter().map(|node| node.rect())) else {
                continue;
            };
            let members = members.into_iter().map(|node| node.item.clone()).collect();
            blocks.push((members, (rect.x, rect.y)));
        }
        let Some(at) =
            (blocks.iter().map(|(_, at)| *at)).reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
        else {
            return;
        };
        // Each block's task area: the flow holding its first member.
        let area_of = |members: &[Item]| {
            (self.flows.iter())
                .find(|flow| self.flow_members(flow).contains(&members[0]))
                .map(|flow| flow.task.clone())
        };
        let mut areas: Vec<(String, Vec<Block>)> = Vec::new();
        let mut loose = Vec::new();
        for block in blocks {
            match area_of(&block.0) {
                Some(task) => match areas.iter_mut().find(|(known, _)| *known == task) {
                    Some((_, area)) => area.push(block),
                    None => areas.push((task, vec![block])),
                },
                None => loose.push(block),
            }
        }
        // One area alone is compacted as any nodes are: its frame isn't moved.
        if areas.is_empty() || (areas.len() == 1 && loose.is_empty()) {
            let blocks = areas.into_iter().flat_map(|(_, area)| area).chain(loose);
            let moved = self.pack_blocks(blocks.collect(), related, at);
            self.place_by_hand(&moved, &before);
            return;
        }
        // The task list's order, then any flow it doesn't list in the canvas' order.
        let rank = |task: &str| {
            (order.iter().position(|id| id == task)).unwrap_or(
                order.len() + self.flows.iter().position(|f| f.task == task).unwrap_or(0),
            )
        };
        areas.sort_by_key(|(task, _)| rank(task));
        let mut y = at.1;
        for (task, area) in areas {
            let moved = self.pack_blocks(area, related, (at.0, y));
            self.place_by_hand(&moved, &before);
            // Its nodes not compacted laid out again around those, then its frame put whole
            // at the next row.
            let Some(flow) = self.flow(&task).cloned() else {
                continue;
            };
            self.lay_out_flow(&flow);
            let Some(frame) = self.frame(&task) else {
                continue;
            };
            let members = self.flow_members(&flow);
            self.move_by(&members, at.0 - frame.x, y - frame.y);
            y += frame.h + COMPACT_GAP;
        }
        self.pack_blocks(loose, related, (at.0, y));
    }

    /// Compact's packing of `blocks` (each its members top first, and where its top left
    /// was) from `at`, related ones grouped (`compact`); the items it moved.
    fn pack_blocks(
        &mut self,
        mut blocks: Vec<Block>,
        related: &[Vec<Item>],
        at: (f32, f32),
    ) -> Vec<Item> {
        // Reading order: by top, then left.
        blocks.sort_by(|(_, a), (_, b)| a.1.total_cmp(&b.1).then(a.0.total_cmp(&b.0)));
        let size_of = |members: &[Item]| {
            let sizes = members.iter().map(Item::size);
            let w = sizes.clone().map(|(w, _)| w).fold(0., f32::max);
            let h: f32 = sizes.map(|(_, h)| h).sum();
            (w, h + STACK_GAP_Y * (members.len() - 1) as f32)
        };

        // Groups of related blocks: each block's members with the lists holding one of them;
        // blocks whose sets share a node join (keeping the first one's group, so groups and
        // the blocks in them stay in reading order).
        let keys: Vec<Vec<&Item>> = (blocks.iter())
            .map(|(members, _)| {
                let lists = related
                    .iter()
                    .filter(|list| list.iter().any(|item| members.contains(item)));
                members.iter().chain(lists.flatten()).collect()
            })
            .collect();
        let mut group_of: Vec<usize> = (0..blocks.len()).collect();
        for i in 0..blocks.len() {
            for j in i + 1..blocks.len() {
                let (gi, gj) = (group_of[i], group_of[j]);
                if gi != gj && keys[i].iter().any(|key| keys[j].contains(key)) {
                    let (keep, gone) = (gi.min(gj), gi.max(gj));
                    for group in group_of.iter_mut().filter(|group| **group == gone) {
                        *group = keep;
                    }
                }
            }
        }

        // Each group laid out on its own: its nodes by depth (how many of the group's blocks
        // they hang from, through any nodes), each depth packed right of the one before, so
        // parents are left of their children; its panels packed right of them.
        // `offsets`: each block's place in its group's layout.
        let mut groups: Vec<(Vec<usize>, (f32, f32))> = Vec::new();
        let mut offsets = vec![(0., 0.); blocks.len()];
        for group in (0..blocks.len()).filter(|ix| group_of[*ix] == *ix) {
            let in_group: Vec<usize> = (0..blocks.len())
                .filter(|ix| group_of[*ix] == group)
                .collect();
            let block_of =
                |item: &Item| (in_group.iter().copied()).find(|ix| blocks[*ix].0.contains(item));
            let depth = |ix: usize| {
                let mut above: Vec<usize> = Vec::new();
                let mut seen: Vec<Item> = blocks[ix].0.clone();
                // From the block's members up through their parents; `seen` ends a cycle.
                let mut next: Vec<Item> = (blocks[ix].0.iter())
                    .filter_map(|member| self.node(member)?.parent.clone())
                    .collect();
                while let Some(at) = next.pop() {
                    if seen.contains(&at) {
                        continue;
                    }
                    if let Some(found) = block_of(&at).filter(|found| !above.contains(found)) {
                        above.push(found);
                    }
                    next.extend(self.node(&at).and_then(|node| node.parent.clone()));
                    seen.push(at);
                }
                above.len()
            };
            let (panels, nodes): (Vec<usize>, Vec<usize>) = (in_group.iter().copied())
                .partition(|ix| matches!(blocks[*ix].0[0], Item::Panel { .. }));
            let depths: Vec<usize> = nodes.iter().map(|ix| depth(*ix)).collect();
            let deepest = depths.iter().copied().max().unwrap_or(0);
            let mut parts: Vec<Vec<usize>> = (0..=deepest)
                .map(|level| {
                    (nodes.iter().zip(&depths))
                        .filter(|(_, depth)| **depth == level)
                        .map(|(ix, _)| *ix)
                        .collect()
                })
                .collect();
            parts.push(panels.clone());
            let (mut x, mut h): (f32, f32) = (0., 0.);
            for part in &parts {
                let sizes: Vec<(f32, f32)> =
                    part.iter().map(|ix| size_of(&blocks[*ix].0)).collect();
                let places = pack(&sizes, (x, 0.), COMPACT_GAP);
                let Some(rect) = bounds(places.iter().zip(&sizes).map(|(at, size)| Rect {
                    x: at.0,
                    y: at.1,
                    w: size.0,
                    h: size.1,
                })) else {
                    continue;
                };
                for (ix, place) in part.iter().zip(places) {
                    offsets[*ix] = place;
                }
                x = rect.x + rect.w + COMPACT_GAP;
                h = h.max(rect.h);
            }
            groups.push((parts.concat(), (x - COMPACT_GAP, h)));
        }

        let sizes: Vec<(f32, f32)> = groups.iter().map(|(_, size)| *size).collect();
        for ((group, _), (gx, gy)) in groups.iter().zip(pack(&sizes, at, COMPACT_GAP)) {
            for ix in group {
                let (x, mut y) = (offsets[*ix].0 + gx, offsets[*ix].1 + gy);
                for member in &blocks[*ix].0 {
                    if let Some(node) = self.nodes.iter_mut().find(|node| node.item == *member) {
                        node.size = None;
                        node.x = x;
                        node.y = y;
                        y += member.size().1 + STACK_GAP_Y;
                    }
                }
            }
        }
        // A flow's nodes stay where they were compacted to (`place_by_hand`, by the caller).
        blocks
            .into_iter()
            .flat_map(|(members, _)| members)
            .collect()
    }

    /// The groups (`group`) of `items`, each with its bounds as drawn (`drawn_h`: each node's
    /// height as last drawn, `Node::drawn_rect`), in `items`' order.
    fn drawn_groups(&self, items: &[Item], drawn_h: &HashMap<Item, f32>) -> Vec<(Vec<Item>, Rect)> {
        (self.groups(items).into_iter())
            .filter_map(|members| {
                let rects = (members.iter())
                    .filter_map(|member| self.node(member))
                    .map(|node| node.drawn_rect(drawn_h.get(&node.item).copied()));
                Some((members.clone(), bounds(rects)?))
            })
            .collect()
    }

    /// `items`' groups (`group`), each once, in `items`' order.
    pub fn groups(&self, items: &[Item]) -> Vec<Vec<Item>> {
        let mut groups: Vec<Vec<Item>> = Vec::new();
        for item in items {
            if !groups.iter().any(|members| members.contains(item)) {
                groups.push(self.group(item));
            }
        }
        groups
    }

    /// Align / Distribute: lines up `items`' groups (a stack moves as one) as `how` says, by
    /// their rects as drawn (`drawn_h`). Nothing with fewer groups than it needs.
    pub fn arrange(&mut self, items: &[Item], how: Arrange, drawn_h: &HashMap<Item, f32>) {
        let mut groups = self.drawn_groups(items, drawn_h);
        if groups.len() < how.needs() {
            return;
        }
        let before = self.spots();
        let Some(all) = bounds(groups.iter().map(|(_, rect)| *rect)) else {
            return;
        };
        let (mid_x, mid_y) = all.center();
        // Each group's move.
        let moves: Vec<(f32, f32)> = match how {
            Arrange::Left => line_up(&mut groups, true, |r| all.x - r.x),
            Arrange::Top => line_up(&mut groups, false, |r| all.y - r.y),
            Arrange::CenterX => line_up(&mut groups, true, |r| mid_x - r.center().0),
            Arrange::CenterY => line_up(&mut groups, false, |r| mid_y - r.center().1),
            Arrange::DistributeX | Arrange::DistributeY => {
                let along_x = how == Arrange::DistributeX;
                // (start, length) along the axis.
                let span = |r: &Rect| if along_x { (r.x, r.w) } else { (r.y, r.h) };
                groups.sort_by(|(_, a), (_, b)| span(a).0.total_cmp(&span(b).0));
                let (first, last) = (span(&groups[0].1), span(&groups[groups.len() - 1].1));
                let lengths: f32 = groups.iter().map(|(_, r)| span(r).1).sum();
                let gap = (last.0 + last.1 - first.0 - lengths) / (groups.len() - 1) as f32;
                // Not enough room between the outermost: lay them out side by side instead
                // (the last moves too), rather than piling them onto each other.
                let fits = gap >= 0.;
                let gap = if fits { gap } else { COMPACT_GAP };
                let mut at = first.0;
                let last_ix = groups.len() - 1;
                (groups.iter().enumerate())
                    .map(|(ix, (_, r))| {
                        let (start, length) = span(r);
                        // The last stays exactly where it was, whatever rounding adds up to.
                        let delta = if fits && ix == last_ix {
                            0.
                        } else {
                            at - start
                        };
                        at += length + gap;
                        if along_x { (delta, 0.) } else { (0., delta) }
                    })
                    .collect()
            }
        };
        for ((members, _), (dx, dy)) in groups.iter().zip(moves) {
            self.move_by(members, dx, dy);
        }
        // A flow's nodes stay where they were lined up.
        let moved: Vec<Item> = groups
            .into_iter()
            .flat_map(|(members, _)| members)
            .collect();
        self.place_by_hand(&moved, &before);
    }

    /// `item` with what's related to it, as Select related selects: the nodes it hangs from up to
    /// the root (not their other children), what hangs from it, and `linked` (the same thing's
    /// parts the workspace knows of, as an agent's task) with what hangs from them; only nodes
    /// on the canvas, stacks whole.
    pub fn related(&self, item: &Item, linked: &[Item]) -> Vec<Item> {
        let mut ancestors = Vec::new();
        let mut at = self.node(item).and_then(|node| node.parent.clone());
        while let Some(parent) = at.filter(|parent| !ancestors.contains(parent)) {
            at = self.node(&parent).and_then(|node| node.parent.clone());
            ancestors.push(parent);
        }
        let own: Vec<Item> = std::iter::once(item.clone())
            .chain(linked.iter().cloned())
            .filter(|item| self.contains(item))
            .collect();
        let mut found = self.groups_of(&own, true);
        for item in self.groups_of(&ancestors, false) {
            if self.contains(&item) && !found.contains(&item) {
                found.push(item);
            }
        }
        found
    }

    /// The nodes overlapping `rect` (world) with their groups, top first: what a marquee
    /// selects.
    pub fn nodes_in(&self, rect: Rect) -> Vec<Item> {
        let hit: Vec<Item> = (self.nodes.iter().rev())
            .filter(|node| node.rect().intersects(&rect))
            .map(|node| node.item.clone())
            .collect();
        self.groups_of(&hit, false)
    }

    /// Takes `item`, the nodes it moves with and their descendants off the canvas, remembering
    /// where they were, their size and content size.
    pub fn remove(&mut self, item: &Item) {
        // A lead's agents stay, hanging from its task's node again.
        if let Item::Lead { task } = item {
            let task = Item::Task { id: task.clone() };
            for node in &mut self.nodes {
                if node.parent.as_ref() == Some(item) && matches!(node.item, Item::Agent { .. }) {
                    node.parent = Some(task.clone());
                }
            }
        }
        let gone = self.family(item);
        for node in self.nodes.iter().filter(|node| gone.contains(&node.item)) {
            self.remembered.retain(|known| known.item != node.item);
            self.remembered.push(Node {
                parent: None,
                trail: false,
                ..node.clone()
            });
        }
        self.nodes.retain(|node| !gone.contains(&node.item));
        self.prune_flows();
    }

    /// Moves `items` by `dx`, `dy` (world).
    pub fn move_by(&mut self, items: &[Item], dx: f32, dy: f32) {
        for node in self
            .nodes
            .iter_mut()
            .filter(|node| items.contains(&node.item))
        {
            node.x += dx;
            node.y += dy;
        }
    }

    /// Moves `item` to `x`, `y` (world).
    pub fn move_to(&mut self, item: &Item, x: f32, y: f32) {
        if let Some(node) = self.nodes.iter_mut().find(|node| node.item == *item) {
            node.x = x;
            node.y = y;
        }
    }

    /// Resizes `item` from `from` (its rect when the resize started) by `sides` dragged `dx`,
    /// `dy` (world), no smaller than its kind's minimum; a left / top side moves its x / y.
    /// A stack's other PR nodes take the same size, a column again around it.
    pub fn resize(&mut self, item: &Item, from: Rect, sides: Sides, (dx, dy): (f32, f32)) {
        let Some(node) = self.nodes.iter_mut().find(|node| node.item == *item) else {
            return;
        };
        let (min_w, min_h) = match node.claude {
            true => CLAUDE_MIN,
            false => item.min_size(),
        };
        let (x, w) = axis(from.x, from.w, sides.x, dx, min_w);
        let (y, h) = axis(from.y, from.h, sides.y, dy, min_h);
        node.x = x;
        node.y = y;
        node.size = Some((w, h));

        // The stack top first (by where they are: a stack moves as one, so it's a column);
        // each part `h + STACK_GAP_Y` from the next, at the resized one's x.
        let mut stack: Vec<(Item, f32)> = (self.group(item).iter())
            .filter_map(|member| self.node(member).map(|node| (member.clone(), node.y)))
            .collect();
        if stack.len() < 2 {
            return;
        }
        stack.sort_by(|a, b| a.1.total_cmp(&b.1));
        let at = stack
            .iter()
            .position(|(member, _)| member == item)
            .unwrap_or(0);
        for (ix, (member, _)) in stack.iter().enumerate() {
            let Some(node) = self.nodes.iter_mut().find(|node| node.item == *member) else {
                continue;
            };
            node.x = x;
            node.y = y + (ix as f32 - at as f32) * (h + STACK_GAP_Y);
            node.size = Some((w, h));
        }
    }

    /// Marks panel node `item` as a Claude panel's: sized `CLAUDE_DEFAULT` unless it has a
    /// size already (then it's kept, and saved, as any resized node's), no smaller than
    /// `CLAUDE_MIN` when resized.
    pub fn set_claude(&mut self, item: &Item) {
        if let Some(node) = self.nodes.iter_mut().find(|node| node.item == *item) {
            node.claude = true;
            node.size.get_or_insert(CLAUDE_DEFAULT);
        }
    }

    /// Sets `item`'s content size (a stack's PR nodes' together) to `scale`, kept in
    /// `MIN_SCALE..=MAX_SCALE` on a 10% step.
    pub fn set_scale(&mut self, item: &Item, scale: f32) {
        let group = self.group(item);
        for node in (self.nodes.iter_mut()).filter(|node| group.contains(&node.item)) {
            // Rounded to 10%: by tenths, so 90% is exactly 0.9.
            node.scale = ((scale * 10.).round() / 10.).clamp(MIN_SCALE, MAX_SCALE);
        }
    }

    /// Draws `item` last, over the others.
    pub fn bring_to_front(&mut self, item: &Item) {
        if let Some(ix) = self.nodes.iter().position(|node| node.item == *item) {
            let node = self.nodes.remove(ix);
            self.nodes.push(node);
        }
    }

    /// Around `items`' nodes; `None` when none of them is on the canvas.
    pub fn bounds_of(&self, items: &[Item]) -> Option<Rect> {
        bounds(
            (self.nodes.iter())
                .filter(|node| items.contains(&node.item))
                .map(Node::rect),
        )
    }

    /// Around every node.
    pub fn bounds(&self) -> Option<Rect> {
        bounds(self.nodes.iter().map(Node::rect))
    }

    /// The node whose center is nearest world point `at`.
    pub fn nearest(&self, at: (f32, f32)) -> Option<&Node> {
        let distance = |node: &&Node| {
            let (x, y) = node.rect().center();
            (x - at.0).powi(2) + (y - at.1).powi(2)
        };
        self.nodes
            .iter()
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// The topmost node at world point `at`.
    pub fn node_at(&self, at: (f32, f32)) -> Option<&Node> {
        self.nodes
            .iter()
            .rev()
            .find(|node| node.rect().contains(at))
    }

    /// Each node with a parent on the canvas, with that parent.
    pub fn edges(&self) -> Vec<(&Node, &Node)> {
        (self.nodes.iter())
            .filter_map(|child| Some((self.node(child.parent.as_ref()?)?, child)))
            .collect()
    }

    /// The task nodes to link for `deps` (dependency id, dependent id): each pair whose two
    /// tasks are on the canvas, as (dependency's node, dependent's node).
    pub fn dependency_edges(&self, deps: &[(String, String)]) -> Vec<(&Node, &Node)> {
        let task = |id: &String| self.node(&Item::Task { id: id.clone() });
        (deps.iter())
            .filter_map(|(dep, user)| Some((task(dep)?, task(user)?)))
            .collect()
    }

    /// The agent nodes to link for `links` (stacked-on agent's worktree, stacked agent's): each
    /// pair whose two agents are on the canvas, as (stacked-on agent's node, stacked one's).
    pub fn agent_dependency_edges(&self, links: &[(PathBuf, PathBuf)]) -> Vec<(&Node, &Node)> {
        let agent = |worktree: &PathBuf| {
            self.node(&Item::Agent {
                worktree: worktree.clone(),
            })
        };
        (links.iter())
            .filter_map(|(dep, user)| Some((agent(dep)?, agent(user)?)))
            .collect()
    }

    /// Puts chain `ids`' task nodes (dependencies first, `deps` as (dependency, dependent)) on
    /// the canvas as their grid (`chain_grid`): a column per branch, side by side. Those there
    /// already stay where they are; the missing ones go where `place_chain` puts them.
    pub fn add_chain(&mut self, ids: &[String], deps: &[(String, String)], center: (f32, f32)) {
        let fresh: Vec<Item> = (chain_items(ids).into_iter())
            .filter(|item| !self.contains(item))
            .collect();
        for item in &fresh {
            let node = self.restored(item, (0., 0.), None);
            self.nodes.push(node);
        }
        self.place_chain(ids, deps, &fresh, center);
    }

    /// Moves chain `ids`' task nodes `moving` (on the canvas; a flow's whole) where the grid
    /// puts them from a placed neighbour (`chain_neighbour`), moved on past what's in its way;
    /// none placed: the grid centered on `center`. A task with a flow takes its frame's room.
    pub fn place_chain(
        &mut self,
        ids: &[String],
        deps: &[(String, String)],
        moving: &[Item],
        center: (f32, f32),
    ) {
        let items = chain_items(ids);
        let cells = chain_grid(ids, deps);
        let sizes: Vec<(f32, f32)> = (items.iter())
            .map(|item| {
                self.chain_unit(item)
                    .map_or(item.size(), |(r, _)| (r.w, r.h))
            })
            .collect();
        let offsets = grid_offsets(&cells, &sizes);
        let mut on: Vec<bool> = (items.iter())
            .map(|item| self.contains(item) && !moving.contains(item))
            .collect();
        if let Some(first) = (0..items.len()).find(|&ix| !on[ix] && self.contains(&items[ix]))
            && !on.contains(&true)
        {
            // The grid's size: its rightmost and lowest node's far sides.
            let (w, h) = (offsets.iter().zip(&sizes))
                .fold((0f32, 0f32), |(w, h), ((x, y), (nw, nh))| {
                    (w.max(x + nw), h.max(y + nh))
                });
            let at = (
                center.0 - w / 2. + offsets[first].0,
                center.1 - h / 2. + offsets[first].1,
            );
            self.move_unit(&items[first], at);
            on[first] = true;
        }
        // In passes, each one left placed from its nearest placed neighbour; a pass placing
        // none (no dependency linking the rest: odd `deps`) places the first one left from
        // any placed one. Each pass places one at least, so this ends.
        loop {
            let left: Vec<usize> = (0..items.len())
                .filter(|&ix| !on[ix] && self.contains(&items[ix]))
                .collect();
            let Some(&first) = left.first() else {
                return;
            };
            let mut placed = false;
            for &ix in &left {
                let Some(by) = chain_neighbour(ix, ids, deps, &cells, &on, false) else {
                    continue;
                };
                self.place_from(&items, ix, by, &cells, &offsets, sizes[ix], &on);
                on[ix] = true;
                placed = true;
            }
            if !placed {
                if let Some(by) = chain_neighbour(first, ids, deps, &cells, &on, true) {
                    self.place_from(&items, first, by, &cells, &offsets, sizes[first], &on);
                }
                on[first] = true;
            }
        }
    }

    /// What chain task node `item` takes on the canvas: from its node's top left to its
    /// flow's frame's far sides (its nodes moving with it) when it has one, else its node.
    /// From its node, so a column's task nodes line up, framed or not; the frame's padding
    /// above and left of it fits in the chain's gaps.
    fn chain_unit(&self, item: &Item) -> Option<(Rect, Vec<Item>)> {
        let node = self.node(item)?.rect();
        let flow = match item {
            Item::Task { id } => self.flow(id),
            _ => None,
        };
        let Some((flow, frame)) = flow.and_then(|flow| Some((flow, self.frame(&flow.task)?)))
        else {
            return Some((node, self.group(item)));
        };
        let rect = Rect {
            w: frame.x + frame.w - node.x,
            h: frame.y + frame.h - node.y,
            ..node
        };
        Some((rect, self.flow_members(flow)))
    }

    /// Moves `item`'s chain unit (`chain_unit`) so its top left is at `at`.
    fn move_unit(&mut self, item: &Item, at: (f32, f32)) {
        if let Some((rect, unit)) = self.chain_unit(item) {
            self.move_by(&unit, at.0 - rect.x, at.1 - rect.y);
        }
    }

    /// Moves chain node `items[ix]` where the grid has it from its placed neighbour
    /// `items[by]`, moved on down past what's in its way (`size`: its room), or up when the
    /// neighbour is under it; the chain's nodes not `placed` yet are in no one's way.
    #[allow(clippy::too_many_arguments)]
    fn place_from(
        &mut self,
        items: &[Item],
        ix: usize,
        by: usize,
        cells: &[(usize, usize)],
        offsets: &[(f32, f32)],
        (w, h): (f32, f32),
        placed: &[bool],
    ) {
        let Some((from, _)) = self.chain_unit(&items[by]) else {
            return;
        };
        let x = from.x + offsets[ix].0 - offsets[by].0;
        let mut y = from.y + offsets[ix].1 - offsets[by].1;
        let dir = if cells[ix].1 < cells[by].1 { -1. } else { 1. };
        let unplaced: Vec<Item> = (0..items.len())
            .filter(|&other| !placed[other])
            .filter_map(|other| self.chain_unit(&items[other]))
            .flat_map(|(_, unit)| unit)
            .collect();
        // What's in the way: a flow's frame, else a node.
        let rects: Vec<Rect> = (self.nodes.iter())
            .filter(|node| !unplaced.contains(&node.item))
            .map(|node| {
                let frame = self.flow_of(&node.item).and_then(|task| self.frame(task));
                frame.unwrap_or(node.rect())
            })
            .collect();
        // `y` only moves one way, past each one in the way, so this ends.
        while let Some(past) = (rects.iter())
            .filter(|r| r.x < x + w && r.x + r.w > x)
            .filter(|r| r.y < y + h + CHAIN_GAP_Y && r.y + r.h + CHAIN_GAP_Y > y)
            .map(|r| match dir > 0. {
                true => r.y + r.h + CHAIN_GAP_Y,
                false => r.y - h - CHAIN_GAP_Y,
            })
            .reduce(if dir > 0. { f32::max } else { f32::min })
        {
            y = past;
        }
        self.move_unit(&items[ix], (x, y));
    }

    /// Drops the nodes whose thing is gone (`keep` says no) and what's remembered of them; a
    /// node whose parent was dropped stays, without a parent. Only nodes on it stay selected.
    pub fn retain(&mut self, keep: impl Fn(&Item) -> bool) {
        self.nodes.retain(|node| keep(&node.item));
        self.remembered.retain(|node| keep(&node.item));
        let items: Vec<Item> = self.nodes.iter().map(|node| node.item.clone()).collect();
        self.selected.retain(|item| items.contains(item));
        self.prune_flows();
        for node in &mut self.nodes {
            if node
                .parent
                .as_ref()
                .is_some_and(|parent| !items.contains(parent))
            {
                node.parent = None;
            }
        }
    }

    /// Task `task`'s flow, when it has one.
    pub fn flow(&self, task: &str) -> Option<&Flow> {
        self.flows.iter().find(|flow| flow.task == task)
    }

    /// The task whose flow `item`'s node is in (its own task node included).
    pub fn flow_of(&self, item: &Item) -> Option<&str> {
        (self.flows.iter())
            .find(|flow| match item {
                Item::Task { id } => *id == flow.task,
                _ => flow.items.contains(item),
            })
            .map(|flow| flow.task.as_str())
    }

    /// A flow's nodes on the canvas: its task's first, then the others in the order they
    /// joined, each with its group (a stack's PR nodes).
    pub fn flow_members(&self, flow: &Flow) -> Vec<Item> {
        let task = Item::Task {
            id: flow.task.clone(),
        };
        let mut found: Vec<Item> = Vec::new();
        for item in std::iter::once(&task).chain(&flow.items) {
            if !self.contains(item) {
                continue;
            }
            for member in self.group(item) {
                if !found.contains(&member) {
                    found.push(member);
                }
            }
        }
        found
    }

    /// The frame drawn around task `task`'s flow (`frame_around` its nodes and the ports
    /// its waiting nodes show).
    pub fn frame(&self, task: &str) -> Option<Rect> {
        self.flow(task)
            .and_then(|flow| self.flow_rect(flow))
            .map(frame_around)
    }

    /// What `flow`'s frame goes around: its nodes, and its waiting nodes' ports.
    fn flow_rect(&self, flow: &Flow) -> Option<Rect> {
        let nodes = self.bounds_of(&self.flow_members(flow))?;
        let ports = (flow.ports.iter())
            .filter_map(|(item, count)| Some(ports_rect(self.node(item)?.rect(), *count)));
        bounds([nodes].into_iter().chain(ports))
    }

    /// Says which nodes of task `task`'s flow wait on the user, each with how many ports it
    /// shows; true when that changed (the flows are to be laid out again).
    pub fn set_ports(&mut self, task: &str, ports: Vec<(Item, usize)>) -> bool {
        let Some(flow) = self.flows.iter_mut().find(|flow| flow.task == task) else {
            return false;
        };
        let changed = flow.ports != ports;
        flow.ports = ports;
        changed
    }

    /// Shrinks the members of task `task`'s flow done and not waiting on the user
    /// (`canvas_flow::trail`: `done`) to its trail, but for those the user opened again (which
    /// it forgets once they're no longer done), its other nodes shown whole; true when that
    /// changed (the flows are to be laid out again).
    pub fn set_trail(&mut self, task: &str, done: &[Item]) -> bool {
        let Some(ix) = self.flows.iter().position(|flow| flow.task == task) else {
            return false;
        };
        self.flows[ix].opened.retain(|item| done.contains(item));
        let flow = &self.flows[ix];
        let members = self.flow_members(flow);
        let opened = flow.opened.clone();
        let mut changed = false;
        for node in self.nodes.iter_mut() {
            if !members.contains(&node.item) {
                continue;
            }
            let shrunk = done.contains(&node.item) && !opened.contains(&node.item);
            changed |= node.trail != shrunk;
            node.trail = shrunk;
        }
        changed
    }

    /// Whether `item`'s node is on its flow's trail but opened again by the user.
    pub fn trail_opened(&self, item: &Item) -> bool {
        (self.flows.iter()).any(|flow| flow.opened.contains(item))
    }

    /// Opens trail node `item` again in place (`open`), or shrinks it back to the trail; its
    /// flow keeps which.
    pub fn open_trail(&mut self, item: &Item, open: bool) {
        let Some(flow) = (self.flows.iter_mut()).find(|flow| flow.items.contains(item)) else {
            return;
        };
        flow.opened.retain(|opened| opened != item);
        if open {
            flow.opened.push(item.clone());
        }
    }

    /// `items` with every flow any of them is in, whole: what a drag of them moves.
    pub fn with_flows(&self, items: &[Item]) -> Vec<Item> {
        let mut found = items.to_vec();
        for item in items {
            let Some(flow) = self.flow_of(item).and_then(|task| self.flow(task)) else {
                continue;
            };
            for member in self.flow_members(flow) {
                if !found.contains(&member) {
                    found.push(member);
                }
            }
        }
        found
    }

    /// Keeps where `items` are now, those in a flow by their offset from its origin (where its
    /// layout starts, `flow_origin`): its layout leaves them there from then on (a drag, resize,
    /// Compact or Align ended on them). `before`: where nodes were before (any of them; at least
    /// a moved task node), so a task node moved alone leaves the rest of its flow where it is.
    pub fn place_by_hand(&mut self, items: &[Item], before: &[(Item, f32, f32)]) {
        for ix in 0..self.flows.len() {
            let task = Item::Task {
                id: self.flows[ix].task.clone(),
            };
            let Some(now) = self.node(&task).map(|node| (node.x, node.y)) else {
                continue;
            };
            // The origin as it was: from where the task node was, less its own offset.
            let was = (before.iter())
                .find(|(item, ..)| *item == task)
                .map_or(now, |(_, x, y)| (*x, *y));
            let (dx, dy) = self.flows[ix].task_offset();
            let origin = (was.0 - dx, was.1 - dy);
            let members = self.flow_members(&self.flows[ix]);
            for item in items {
                let Some(node) = self.node(item).filter(|_| members.contains(item)) else {
                    continue;
                };
                let offset = (node.x - origin.0, node.y - origin.1);
                let placed = &mut self.flows[ix].placed;
                placed.retain(|(known, _)| known != item);
                placed.push((item.clone(), offset));
            }
        }
    }

    /// Where `nodes` are: what `place_by_hand` is given as before a change.
    pub fn spots(&self) -> Vec<(Item, f32, f32)> {
        (self.nodes.iter())
            .map(|node| (node.item.clone(), node.x, node.y))
            .collect()
    }

    /// Where task `task`'s flow is laid out from: its task node's top left, less the offset it
    /// was moved by alone (`Flow::task_offset`).
    pub fn flow_origin(&self, task: &str) -> Option<(f32, f32)> {
        let flow = self.flow(task)?;
        let node = self.node(&Item::Task {
            id: task.to_string(),
        })?;
        let (dx, dy) = flow.task_offset();
        Some((node.x - dx, node.y - dy))
    }

    /// Whether task `task`'s flow has nodes put by hand (`place_by_hand`).
    pub fn placed_by_hand(&self, task: &str) -> bool {
        self.flow(task).is_some_and(|flow| !flow.placed.is_empty())
    }

    /// Reset layout: forgets where the user put task `task`'s flow's nodes; `lay_out` lays
    /// them all out again.
    pub fn reset_flow_layout(&mut self, task: &str) {
        if let Some(flow) = self.flows.iter_mut().find(|flow| flow.task == task) {
            flow.placed.clear();
        }
    }

    /// Starts task `task`'s flow, when its node is on the canvas and it has none yet.
    pub fn start_flow(&mut self, task: &str) {
        let item = Item::Task {
            id: task.to_string(),
        };
        if self.contains(&item) && self.flow(task).is_none() {
            self.flows.push(Flow {
                task: task.to_string(),
                items: Vec::new(),
                ports: Vec::new(),
                opened: Vec::new(),
                placed: Vec::new(),
            });
        }
    }

    /// Puts `item` in task `task`'s flow (which must have been started), its node hanging from
    /// `parent` (at its size when taken off), wherever it was: `lay_out` places it. A node
    /// there already keeps its parent, but for an agent's joining under its lead's node: it
    /// hangs from the lead from then on (shown before, it hung from the task).
    pub fn join_flow(&mut self, task: &str, item: Item, parent: Item) {
        let Some(ix) = self.flows.iter().position(|flow| flow.task == task) else {
            return;
        };
        match self.nodes.iter_mut().find(|node| node.item == item) {
            Some(node) if matches!(parent, Item::Lead { .. }) => node.parent = Some(parent),
            Some(_) => {}
            None => {
                let at = self.node(&parent).map_or((0., 0.), |node| (node.x, node.y));
                let node = self.restored(&item, at, Some(parent));
                self.nodes.push(node);
            }
        }
        if !self.flows[ix].items.contains(&item) {
            self.flows[ix].items.push(item);
        }
    }

    /// Drops from the flows what's no longer on the canvas, and the flows whose task node isn't.
    fn prune_flows(&mut self) {
        let on: Vec<Item> = self.nodes.iter().map(|node| node.item.clone()).collect();
        self.flows.retain_mut(|flow| {
            flow.items.retain(|item| on.contains(item));
            flow.placed.retain(|(item, _)| on.contains(item));
            on.contains(&Item::Task {
                id: flow.task.clone(),
            })
        });
    }

    /// Puts each panel node hanging from a flow's node (an agent's Claude opened from its
    /// node, …) in that flow, so it's laid out in its frame rather than pushed out of it.
    fn adopt_panels(&mut self) {
        // A panel opened from such a panel joins too: again until none does.
        loop {
            let mut joined = false;
            for node in self.nodes.clone() {
                let (Item::Panel { .. }, Some(parent)) = (&node.item, &node.parent) else {
                    continue;
                };
                if self.flow_of(&node.item).is_some() {
                    continue;
                }
                let Some(task) = self.flow_of(parent).map(str::to_string) else {
                    continue;
                };
                self.join_flow(&task, node.item.clone(), parent.clone());
                joined = true;
            }
            if !joined {
                return;
            }
        }
    }

    /// Lays out every flow from its origin (`flow_origin`, `flow_layout`), each slot a node with its group,
    /// then pushes what's in a frame's way right out of it (`push_out`). Flows with a node in
    /// `dropped` (just dragged) go last, so the others push them out.
    pub fn lay_out(&mut self, dropped: &[Item]) {
        self.prune_flows();
        self.adopt_panels();
        let (mut last, mut first): (Vec<Flow>, Vec<Flow>) = std::mem::take(&mut self.flows)
            .into_iter()
            .partition(|flow| {
                dropped.iter().any(|item| match item {
                    Item::Task { id } => *id == flow.task,
                    _ => flow.items.contains(item),
                })
            });
        first.append(&mut last);
        self.flows = first;
        for flow in self.flows.clone() {
            self.lay_out_flow(&flow);
        }
        self.push_out();
    }

    /// Which rank of its flow `item`'s node goes in: `flow_rank`, but a panel's is the one
    /// right of the node it hangs from, and never left of the PRs' (an agent's or the lead's
    /// panel doesn't crowd the agents' column; a PR's goes right of the PRs).
    fn rank_in_flow(&self, item: &Item) -> usize {
        if !matches!(item, Item::Panel { .. }) {
            return flow_rank(item);
        }
        let parent = self.node(item).and_then(|node| node.parent.as_ref());
        // A panel opened from a panel: right of that one. The depth cap only guards a cycle.
        let mut depth = 0;
        let mut parent = parent.cloned();
        let mut after = 0;
        while let Some(at) = parent.take() {
            if !matches!(at, Item::Panel { .. }) {
                after = flow_rank(&at);
                break;
            }
            depth += 1;
            if depth > 16 {
                break;
            }
            parent = self.node(&at).and_then(|node| node.parent.clone());
        }
        (after + 1).max(flow_rank(item)) + depth
    }

    /// Places `flow`'s slots by `flow_layout` from its origin (`flow_origin`).
    fn lay_out_flow(&mut self, flow: &Flow) {
        let task = Item::Task {
            id: flow.task.clone(),
        };
        let Some(at) = self.flow_origin(&flow.task) else {
            return;
        };
        // The nodes put by hand stay where they were put from the origin.
        for (item, (dx, dy)) in &flow.placed {
            self.move_to(item, at.0 + dx, at.1 + dy);
        }
        // The task node moved alone keeps its slot (the rest laid out as before), but isn't
        // moved there, nor in anyone's way.
        let placed: Vec<Item> = (flow.placed.iter())
            .map(|(item, _)| item.clone())
            .filter(|item| *item != task)
            .collect();
        let task_moved = flow.placed.len() > placed.len();
        // The ports column of the waiting node in `group`, if any.
        let ports_of = |canvas: &Canvas, group: &[Item]| {
            (flow.ports.iter())
                .filter(|(item, _)| group.contains(item))
                .find_map(|(item, count)| Some(ports_rect(canvas.node(item)?.rect(), *count)))
        };
        // Each slot once: a node with its group, in its rank; not one with a node put by hand.
        let mut slots: Vec<Vec<Vec<Item>>> = Vec::new();
        let mut taken: Vec<Item> = Vec::new();
        for item in std::iter::once(&task).chain(&flow.items) {
            if taken.contains(item) || !self.contains(item) {
                continue;
            }
            let group = self.group(item);
            taken.extend(group.iter().cloned());
            if group.iter().any(|member| placed.contains(member)) {
                continue;
            }
            let rank = self.rank_in_flow(item);
            if slots.len() <= rank {
                slots.resize(rank + 1, Vec::new());
            }
            slots[rank].push(group);
        }
        slots.retain(|rank| !rank.is_empty());
        let rects: Vec<Vec<Rect>> = (slots.iter())
            .map(|rank| {
                (rank.iter())
                    .filter_map(|group| self.bounds_of(group))
                    .collect()
            })
            .collect();
        // A waiting node's slot with another under it is as tall as its ports column at least,
        // so the next node in its rank (maybe waiting too) goes below its ports, not beside
        // them; the last one's keeps its height, a column of one laid out as before.
        let ranks: Vec<Rank> = (rects.iter().zip(&slots))
            .map(|(rank, groups)| {
                let ports: Vec<Option<Rect>> =
                    groups.iter().map(|group| ports_of(self, group)).collect();
                let last = rank.len().saturating_sub(1);
                Rank {
                    sizes: (rank.iter().zip(&ports).enumerate())
                        .map(|(ix, (rect, ports))| match ports {
                            Some(ports) if ix < last => (rect.w, rect.h.max(ports.h)),
                            _ => (rect.w, rect.h),
                        })
                        .collect(),
                    ports: ports.iter().any(Option::is_some),
                }
            })
            .collect();
        let places = flow_layout(at, &ranks);
        // A slot over a node put by hand (or its ports, or one moved down before it) goes
        // down past it.
        let mut taken: Vec<Rect> = placed
            .iter()
            .flat_map(|item| {
                let group = self.group(item);
                [self.bounds_of(&group), ports_of(self, &group)]
            })
            .flatten()
            .collect();
        for (((rank, rects), places), sizes) in slots.iter().zip(&rects).zip(&places).zip(&ranks) {
            let slots = rank.iter().zip(rects).zip(places.iter().copied());
            for (((group, rect), (x, mut y)), (_, h)) in slots.zip(sizes.sizes.iter().copied()) {
                // `y` only grows, past each rect in the way, so this ends.
                // Kept `FLOW_GAP_Y` clear of it, as the layout keeps a column's nodes.
                while let Some(past) = (taken.iter())
                    .filter(|r| {
                        let room = Rect {
                            x,
                            y: y - FLOW_GAP_Y,
                            w: rect.w,
                            h: h + 2. * FLOW_GAP_Y,
                        };
                        overlaps(r, &room)
                    })
                    .map(|r| r.y + r.h + FLOW_GAP_Y)
                    .reduce(f32::max)
                {
                    y = past;
                }
                if !(task_moved && group.contains(&task)) {
                    self.move_by(group, x - rect.x, y - rect.y);
                }
                taken.push(Rect { x, y, h, ..*rect });
            }
        }
    }

    /// Pushes what's in a frame's way right out of it, as a whole: a node with its group, or
    /// another flow with its frame; one pushed into the next pushes that on. Where they're
    /// pushed to stays.
    fn push_out(&mut self) {
        // The units that move as one: each flow's nodes, then every other node's group.
        // A flow's (by its index) with its waiting node's ports (`flow_rect`), framed.
        let mut units: Vec<(Vec<Item>, Option<usize>)> = (self.flows.iter().enumerate())
            .map(|(ix, flow)| (self.flow_members(flow), Some(ix)))
            .collect();
        let mut taken: Vec<Item> = units.iter().flat_map(|(unit, _)| unit.clone()).collect();
        let mut loose: Vec<Vec<Item>> = Vec::new();
        for node in &self.nodes {
            if taken.contains(&node.item) {
                continue;
            }
            let group = self.group(&node.item);
            taken.extend(group.iter().cloned());
            loose.push(group);
        }
        units.extend(loose.into_iter().map(|group| (group, None)));
        let rect_of = |canvas: &Canvas, (unit, flow): &(Vec<Item>, Option<usize>)| match flow {
            Some(ix) => canvas.flow_rect(&canvas.flows[*ix]).map(frame_around),
            None => canvas.bounds_of(unit),
        };
        // Frames push first, in order; then whatever they pushed, and so on. Every push moves
        // something right, past what pushed it; the cap only guards against a bug.
        let mut queue: std::collections::VecDeque<usize> = (0..units.len())
            .filter(|ix| units[*ix].1.is_some())
            .collect();
        let mut pushes = 0;
        while let Some(pusher) = queue.pop_front() {
            let Some(by) = rect_of(self, &units[pusher]) else {
                continue;
            };
            for (ix, unit) in units.iter().enumerate() {
                if ix == pusher || pushes > 10_000 {
                    continue;
                }
                let Some(rect) = rect_of(self, unit) else {
                    continue;
                };
                if overlaps(&by, &rect) {
                    let dx = by.x + by.w + PUSH_GAP - rect.x;
                    self.move_by(&unit.0, dx, 0.);
                    queue.push_back(ix);
                    pushes += 1;
                }
            }
        }
    }

    /// What adding `ghosts` (an item of the kind, and its size) to task `task`'s flow would do,
    /// without changing the canvas: where each would go and where the nodes it moves would.
    /// `ports`: its waiting nodes and how many ports each shows. The ghosts' items must not be on
    /// the canvas.
    pub fn preview(
        &self,
        task: &str,
        ports: Vec<(Item, usize)>,
        ghosts: &[(Item, (f32, f32))],
    ) -> Preview {
        let mut after = self.clone();
        // A task without a flow yet (to do): its first node would start it, its rank leaving
        // room for the ports as a synced flow's does.
        after.start_flow(task);
        after.set_ports(task, ports);
        let parent = Item::Task {
            id: task.to_string(),
        };
        for (item, size) in ghosts {
            after.join_flow(task, item.clone(), parent.clone());
            if let Some(node) = after.nodes.iter_mut().find(|node| node.item == *item) {
                node.size = Some(*size);
            }
        }
        after.lay_out(&[]);
        let ghost_places = (ghosts.iter())
            .filter_map(|(item, _)| after.node(item).map(|node| (node.x, node.y)))
            .collect();
        let moved = (self.nodes.iter())
            .filter_map(|node| {
                let new = after.node(&node.item)?;
                ((new.x, new.y) != (node.x, node.y)).then(|| (node.item.clone(), (new.x, new.y)))
            })
            .collect();
        Preview {
            ghosts: ghost_places,
            moved,
        }
    }

    /// Panels get new ids when restored: renames them by `ids` (old -> new), dropping those
    /// not restored.
    pub fn remap_panels(&mut self, ids: &HashMap<PanelId, PanelId>) {
        let remap = |item: &mut Item| match item {
            Item::Panel { id } => match ids.get(id) {
                Some(new) => {
                    *id = *new;
                    true
                }
                None => false,
            },
            _ => true,
        };
        self.nodes.retain_mut(|node| remap(&mut node.item));
        self.remembered.retain_mut(|node| remap(&mut node.item));
        self.selected.retain_mut(remap);
        // A flow keeps its panels and where they were put by hand.
        for flow in &mut self.flows {
            flow.items.retain_mut(remap);
            flow.placed.retain_mut(|(item, _)| remap(item));
        }
        let items: Vec<Item> = self.nodes.iter().map(|node| node.item.clone()).collect();
        for node in &mut self.nodes {
            if let Some(parent) = &mut node.parent
                && !remap(parent)
            {
                node.parent = None;
            }
            if node
                .parent
                .as_ref()
                .is_some_and(|parent| !items.contains(parent))
            {
                node.parent = None;
            }
        }
    }
}

/// Which sides of a node a resize drags: -1 its left / top, 1 its right / bottom, 0 neither.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sides {
    pub x: i8,
    pub y: i8,
}

/// One axis of a resize: the start and size of `at`, `size` with `side` dragged `delta`, no
/// smaller than `min`; dragging the start side keeps the end where it was.
fn axis(at: f32, size: f32, side: i8, delta: f32, min: f32) -> (f32, f32) {
    match side {
        1 => (at, (size + delta).max(min)),
        -1 => {
            let resized = (size - delta).max(min);
            (at + size - resized, resized)
        }
        _ => (at, size),
    }
}

/// The curve of an edge from `parent` to `child` (world): start, two control points, end. It
/// leaves the parent's right side and enters the child's left, or the other way round when the
/// child is left of the parent.
pub fn edge_curve(parent: Rect, child: Rect) -> [(f32, f32); 4] {
    // One right over or under the other (a stack's parts): from top to bottom side.
    let overlap = child.x < parent.x + parent.w && parent.x < child.x + child.w;
    if overlap && (child.y + child.h <= parent.y || parent.y + parent.h <= child.y) {
        let up = child.y < parent.y;
        let (x1, x2) = (parent.x + parent.w / 2., child.x + child.w / 2.);
        let (y1, y2) = match up {
            true => (parent.y, child.y + child.h),
            false => (parent.y + parent.h, child.y),
        };
        let dy = ((y2 - y1).abs() / 2.).max(20.) * if up { -1. } else { 1. };
        return [(x1, y1), (x1, y1 + dy), (x2, y2 - dy), (x2, y2)];
    }
    let port = |rect: Rect| rect.y + (rect.h / 2.).min(60.);
    let (mut x1, y1) = (parent.x + parent.w, port(parent));
    let (mut x2, y2) = (child.x, port(child));
    if child.x + child.w < parent.x {
        x1 = parent.x;
        x2 = child.x + child.w;
    }
    let dx = ((x2 - x1).abs() / 2.).max(50.) * if x2 >= x1 { 1. } else { -1. };
    [(x1, y1), (x1 + dx, y1), (x2 - dx, y2), (x2, y2)]
}

/// The point at `t` (0..1) along cubic bezier `curve`.
pub fn bezier_point(curve: &[(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1. - t;
    let [a, b, c, d] = curve;
    let mix = |a: f32, b: f32, c: f32, d: f32| {
        u * u * u * a + 3. * u * u * t * b + 3. * u * t * t * c + t * t * t * d
    };
    (mix(a.0, b.0, c.0, d.0), mix(a.1, b.1, c.1, d.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str) -> Item {
        Item::Task { id: id.into() }
    }

    fn agent(name: &str) -> Item {
        Item::Agent {
            worktree: PathBuf::from(format!("/wt/{name}")),
        }
    }

    fn pr(branch: &str) -> Item {
        Item::Pr {
            repo: PathBuf::from("/repo"),
            branch: branch.into(),
        }
    }

    /// A canvas with a stack of PR nodes a ← b ← c (bottom first) from agent "x"'s node, and
    /// a panel opened from b.
    fn stack_canvas() -> (Canvas, [Item; 3]) {
        let mut canvas = Canvas::default();
        canvas.add(agent("x"), None, Some((0., 500.)), (0., 0.));
        let parts = [pr("a"), pr("b"), pr("c")];
        canvas.add_next_to(parts[0].clone(), agent("x"));
        canvas.stack_up(&parts);
        canvas.add_next_to(Item::Panel { id: 1 }, parts[1].clone());
        (canvas, parts)
    }

    #[test]
    fn a_marquee_selects_the_nodes_it_touches_with_their_stacks() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        canvas.add(task("t"), None, Some((-2000., -2000.)), (0., 0.));
        let at = |item: &Item| canvas.node(item).unwrap().rect();
        // Dragged either way round, the same rect.
        let rect = Rect::spanning((10., 20.), (-5., 0.));
        assert_eq!(rect, Rect::spanning((-5., 0.), (10., 20.)));
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (-5., 0., 15., 20.));
        // Just over the bottom part: the whole stack, not the agent or the task far away.
        let bottom = at(&a);
        let rect = Rect::spanning(
            (bottom.x + 5., bottom.y + 5.),
            (bottom.x + 10., bottom.y + 10.),
        );
        let hit = canvas.nodes_in(rect);
        assert_eq!(hit.len(), 3, "{hit:?}");
        assert!([&a, &b, &c].iter().all(|item| hit.contains(item)));
        // Over the agent and the task too: everything it touches, each once.
        let task_rect = at(&task("t"));
        let rect = Rect::spanning(
            (task_rect.x + 1., task_rect.y + 1.),
            (bottom.x + 1., bottom.y + 1.),
        );
        let hit = canvas.nodes_in(rect);
        assert!(hit.contains(&task("t")) && hit.contains(&agent("x")) && hit.contains(&c));
        assert_eq!(hit.len(), 5, "{hit:?}");
        // Over nothing: nothing.
        assert!(
            canvas
                .nodes_in(Rect::spanning((-900., -900.), (-800., -800.)))
                .is_empty()
        );
        // Touching edges count; apart doesn't.
        let r = Rect {
            x: 0.,
            y: 0.,
            w: 10.,
            h: 10.,
        };
        assert!(r.intersects(&Rect {
            x: 10.,
            y: 10.,
            w: 5.,
            h: 5.
        }));
        assert!(!r.intersects(&Rect {
            x: 11.,
            y: 0.,
            w: 5.,
            h: 5.
        }));
    }

    #[test]
    fn packing_keeps_order_and_gaps_in_rows_of_about_the_square_root() {
        let sizes = [
            (100., 50.),
            (200., 80.),
            (50., 50.),
            (120., 30.),
            (90., 90.),
        ];
        let places = pack(&sizes, (10., 20.), 8.);
        // 5 blocks: rows of 3; the second row under the first's tallest.
        assert_eq!(
            places,
            [
                (10., 20.),
                (118., 20.),
                (326., 20.),
                (10., 108.),
                (138., 108.)
            ]
        );
        assert!(pack(&[], (0., 0.), 8.).is_empty());
        assert_eq!(pack(&[(5., 5.)], (3., 4.), 8.), [(3., 4.)]);
    }

    #[test]
    fn compacting_packs_the_selection_at_its_top_left_stacks_as_one() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        canvas.add(task("t"), None, Some((-500., -300.)), (0., 0.));
        canvas.add(task("u"), None, Some((2000., 900.)), (0., 0.));
        canvas.add(task("far"), None, Some((9000., 9000.)), (0., 0.));
        let full = Rect {
            x: 0.,
            y: 0.,
            w: 900.,
            h: 700.,
        };
        canvas.resize(
            &task("u"),
            canvas.node(&task("u")).unwrap().rect(),
            Sides { x: 1, y: 1 },
            (600., 588.),
        );
        canvas.resize(
            &b,
            canvas.node(&b).unwrap().rect(),
            Sides { x: 0, y: 1 },
            (0., 300.),
        );
        assert_eq!(canvas.node(&task("u")).unwrap().rect().w, full.w);
        canvas.set_scale(&task("t"), 1.5);
        let selected = [task("u"), b.clone(), task("t")];
        let top_left = canvas
            .bounds_of(&canvas.groups_of(&selected, false))
            .unwrap();
        canvas.compact(&selected, &[], &[]);

        let rect = |item: &Item| canvas.node(item).unwrap().rect();
        // Back to their kind's size; their content size kept.
        assert_eq!((rect(&task("u")).w, rect(&task("u")).h), task("u").size());
        assert_eq!((rect(&b).w, rect(&b).h), b.size());
        assert_eq!(canvas.node(&task("t")).unwrap().scale, 1.5);
        // Anchored where the selection's top left was; t is first (topmost).
        assert_eq!(
            (rect(&task("t")).x, rect(&task("t")).y),
            (top_left.x, top_left.y)
        );
        // The stack a column again, bottom lowest, its parts apart by the stack's gap.
        assert_eq!(rect(&a).x, rect(&c).x);
        assert_eq!(rect(&b).y, rect(&c).y + PR_DEFAULT_H + STACK_GAP_Y);
        assert_eq!(rect(&a).y, rect(&b).y + PR_DEFAULT_H + STACK_GAP_Y);
        // Reading order: t, then the stack (top above u's), then u; 3 blocks: a row of 2.
        assert_eq!(rect(&c).x, rect(&task("t")).x + 300. + COMPACT_GAP);
        assert_eq!(rect(&task("u")).x, top_left.x);
        // No two blocks overlap, and they're at least the gap apart.
        let blocks = [
            rect(&task("t")),
            bounds([rect(&a), rect(&b), rect(&c)]).unwrap(),
            rect(&task("u")),
        ];
        for (i, one) in blocks.iter().enumerate() {
            for other in &blocks[i + 1..] {
                let grown = Rect {
                    x: one.x - COMPACT_GAP + 0.5,
                    y: one.y - COMPACT_GAP + 0.5,
                    w: one.w + 2. * COMPACT_GAP - 1.,
                    h: one.h + 2. * COMPACT_GAP - 1.,
                };
                assert!(!grown.intersects(other), "{one:?} {other:?}");
            }
        }
        // Nothing else moved.
        assert_eq!((rect(&task("far")).x, rect(&task("far")).y), (9000., 9000.));
        assert_eq!(canvas.node(&agent("x")).unwrap().x, 0.);
    }

    #[test]
    fn a_compacted_chain_is_its_grid_at_their_kind_size() {
        let mut canvas = Canvas::default();
        // Moved around and resized: c above a, b off to the right and bigger.
        canvas.add(task("c"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("a"), None, Some((40., 500.)), (0., 0.));
        canvas.add(task("b"), None, Some((900., 200.)), (0., 0.));
        let from = canvas.node(&task("b")).unwrap().rect();
        canvas.resize(&task("b"), from, Sides { x: 1, y: 1 }, (300., 300.));
        let chain = ids(&["a", "b", "c"]);
        canvas.compact_chain(&chain, &pairs(&[("a", "b"), ("b", "c")]));

        let rect = |item: &Item| canvas.node(item).unwrap().rect();
        let (w, h) = task("a").size();
        assert_eq!((rect(&task("b")).w, rect(&task("b")).h), (w, h));
        // From where the compacted ones' top left was, in the chain's order.
        let (x, y) = (rect(&task("a")).x, rect(&task("a")).y);
        assert_eq!((x, y), (0., 0.));
        assert_eq!(
            (rect(&task("b")).x, rect(&task("b")).y),
            (x, y + h + CHAIN_GAP_Y)
        );
        let below = y + 2. * (h + CHAIN_GAP_Y);
        assert_eq!((rect(&task("c")).x, rect(&task("c")).y), (x, below));

        // Branched: a ← b, a ← c; c's column right of b's.
        let mut canvas = Canvas::default();
        canvas.add(task("c"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("b"), None, Some((800., 900.)), (0., 0.));
        canvas.add(task("a"), None, Some((300., 400.)), (0., 0.));
        canvas.compact_chain(&chain, &pairs(&[("a", "b"), ("a", "c")]));
        let rect = |item: &Item| canvas.node(item).unwrap().rect();
        assert_eq!((rect(&task("a")).x, rect(&task("a")).y), (0., 0.));
        assert_eq!(
            (rect(&task("b")).x, rect(&task("b")).y),
            (0., h + CHAIN_GAP_Y)
        );
        assert_eq!(
            (rect(&task("c")).x, rect(&task("c")).y),
            (w + CHAIN_GAP_X, h + CHAIN_GAP_Y)
        );
    }

    #[test]
    fn compacting_puts_related_nodes_together_their_panels_after() {
        let mut canvas = Canvas::default();
        let (p, q) = (Item::Panel { id: 1 }, Item::Panel { id: 2 });
        // Task t ← agent x ← panel p, far apart; panel q and task u on their own. Reading
        // order: t, p, q, u, x.
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("x"), Some(task("t")), Some((1000., 2000.)), (0., 0.));
        canvas.add(p.clone(), Some(agent("x")), Some((3000., 0.)), (0., 0.));
        canvas.add(q.clone(), None, Some((100., 10.)), (0., 0.));
        canvas.add(task("u"), None, Some((500., 300.)), (0., 0.));
        let selected = [task("t"), p.clone(), q.clone(), task("u"), agent("x")];
        let related: Vec<Vec<Item>> = (selected.iter())
            .map(|item| canvas.related(item, &[]))
            .collect();
        canvas.compact(&selected, &related, &[]);
        let at = |item: &Item| at_of(&canvas, item);
        // Groups in reading order: t's (its nodes t and x, then its panel p), q, then u under
        // them (3 groups: rows of 2, as tall as a panel).
        assert_eq!(at(&task("t")), (0., 0.));
        assert_eq!(at(&agent("x")), (300. + COMPACT_GAP, 0.));
        let p_x = 300. + AGENT_DEFAULT_W + 2. * COMPACT_GAP;
        assert_eq!(at(&p), (p_x, 0.));
        assert_eq!(at(&q), (p_x + 480. + COMPACT_GAP, 0.));
        assert_eq!(at(&task("u")), (0., 360. + COMPACT_GAP));

        // Agents of one task go together through it, though it isn't selected.
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("x"), Some(task("t")), Some((0., 500.)), (0., 0.));
        canvas.add(task("u"), None, Some((0., 600.)), (0., 0.));
        canvas.add(agent("y"), Some(task("t")), Some((0., 700.)), (0., 0.));
        let selected = [agent("x"), task("u"), agent("y")];
        let related: Vec<Vec<Item>> = (selected.iter())
            .map(|item| canvas.related(item, &[]))
            .collect();
        canvas.compact(&selected, &related, &[]);
        assert_eq!(at_of(&canvas, &agent("x")), (0., 500.));
        assert_eq!(
            at_of(&canvas, &agent("y")),
            (AGENT_DEFAULT_W + COMPACT_GAP, 500.)
        );
        // Two groups: one row.
        assert_eq!(
            at_of(&canvas, &task("u")),
            (2. * (AGENT_DEFAULT_W + COMPACT_GAP), 500.)
        );
    }

    #[test]
    fn compacting_keeps_parents_left_of_their_children() {
        // Task t ← agents x, y; x ← PR stack a ← b; panel p from x. Selected in an order
        // whose reading order would put children first.
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((5000., 5000.)), (0., 0.));
        canvas.add(agent("x"), Some(task("t")), Some((0., 100.)), (0., 0.));
        canvas.add(agent("y"), Some(task("t")), Some((0., 300.)), (0., 0.));
        canvas.add(pr("a"), Some(agent("x")), Some((-900., 0.)), (0., 0.));
        canvas.stack_up(&[pr("a"), pr("b")]);
        let p = Item::Panel { id: 1 };
        canvas.add(p.clone(), Some(agent("x")), Some((-2000., -900.)), (0., 0.));
        let selected = [pr("a"), agent("x"), agent("y"), task("t"), p.clone()];
        let related: Vec<Vec<Item>> = (selected.iter())
            .map(|item| canvas.related(item, &[]))
            .collect();
        canvas.compact(&selected, &related, &[]);
        let rect = |item: &Item| canvas.node(item).unwrap().rect();
        let right = |r: Rect| r.x + r.w;
        // Columns: t | x, y (siblings packed: a row) | the stack | the panel.
        assert!(right(rect(&task("t"))) < rect(&agent("x")).x);
        assert_eq!(rect(&agent("x")).y, rect(&agent("y")).y);
        assert!(right(rect(&agent("x"))) < rect(&agent("y")).x);
        assert!(right(rect(&agent("y"))) < rect(&pr("a")).x);
        assert_eq!(rect(&pr("a")).x, rect(&pr("b")).x);
        assert!(right(rect(&pr("a"))) < rect(&p).x);
        // The stack still a column, its top part over its bottom one.
        assert!(rect(&pr("b")).y < rect(&pr("a")).y);
    }

    fn arranged(canvas: &Canvas, items: &[Item]) -> Vec<(f32, f32)> {
        items.iter().map(|item| at_of(canvas, item)).collect()
    }

    /// Each group's bounds, as `arrange` measures them (no drawn heights).
    fn group_rects(canvas: &Canvas, groups: &[&[Item]]) -> Vec<Rect> {
        (groups.iter())
            .map(|group| canvas.bounds_of(group).unwrap())
            .collect()
    }

    #[test]
    fn aligning_lines_up_each_group_as_one_with_a_gap() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        canvas.add(task("t"), None, Some((-300., 900.)), (0., 0.));
        canvas.add(task("u"), None, Some((400., -800.)), (0., 0.));
        let (t, u) = (task("t"), task("u"));
        let stack = [a.clone(), b.clone(), c.clone()];
        let before = arranged(&canvas, &stack);
        let stack_rect = canvas.bounds_of(&stack).unwrap();
        let (only_t, only_u) = (std::slice::from_ref(&t), std::slice::from_ref(&u));
        let none = HashMap::new();

        // Through any part, the stack's three nodes move as one; a column by their tops: u,
        // the stack, t, from the selection's top left.
        let mut left = canvas.clone();
        left.arrange(&[b.clone(), t.clone(), u.clone()], Arrange::Left, &none);
        let [ru, rs, rt] = group_rects(&left, &[only_u, &stack, only_t])[..] else {
            unreachable!()
        };
        for r in [ru, rs, rt] {
            assert_eq!(r.x, -300.);
        }
        assert_eq!(ru.y, -800.);
        assert_eq!(rs.y, ru.y + ru.h + COMPACT_GAP);
        assert_eq!(rt.y, rs.y + rs.h + COMPACT_GAP);
        let (dx, dy) = (rs.x - stack_rect.x, rs.y - stack_rect.y);
        for (item, (x, y)) in stack.iter().zip(&before) {
            assert_eq!(at_of(&left, item), (x + dx, y + dy));
        }

        // A row by their lefts: t, the stack, u, from the selection's top left.
        assert!(-300. < stack_rect.x && stack_rect.x < 400.);
        let mut top = canvas.clone();
        top.arrange(&[t.clone(), u.clone(), c.clone()], Arrange::Top, &none);
        let rects = group_rects(&top, &[only_t, &stack, only_u]);
        assert_eq!(rects[0].x, -300.);
        for pair in rects.windows(2) {
            assert_eq!(pair[1].x, pair[0].x + pair[0].w + COMPACT_GAP);
        }
        for r in &rects {
            assert_eq!(r.y, -800.);
        }

        // A row of centers: t drawn taller than its size, its vertical center by that height.
        let mut row = canvas.clone();
        let drawn = HashMap::from([(t.clone(), 400.)]);
        row.arrange(&[t.clone(), u.clone()], Arrange::CenterY, &drawn);
        let t_node = row.node(&t).unwrap().rect();
        let u_rect = row.node(&u).unwrap().rect();
        assert_eq!(t_node.y + 200., u_rect.y + u_rect.h / 2.);
        assert_eq!(t_node.x, -300.);
        assert_eq!(u_rect.x, -300. + t_node.w + COMPACT_GAP);

        // A column of centers, u (higher) first.
        let mut column = canvas.clone();
        column.arrange(&[t.clone(), u.clone()], Arrange::CenterX, &none);
        let (rt, ru) = (
            column.node(&t).unwrap().rect(),
            column.node(&u).unwrap().rect(),
        );
        assert_eq!(rt.x + rt.w / 2., ru.x + ru.w / 2.);
        assert_eq!(ru.y, -800.);
        assert_eq!(rt.y, ru.y + ru.h + COMPACT_GAP);

        // One group (a stack through two of its parts) changes nothing.
        let mut one = canvas.clone();
        one.arrange(&[a.clone(), c.clone()], Arrange::Left, &none);
        assert_eq!(one, canvas);
    }

    #[test]
    fn aligning_a_row_left_makes_a_column_and_a_column_top_a_row() {
        let (w, h) = task("t").size();
        let none = HashMap::new();
        // Side by side, the right one a bit higher: it goes first.
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 10.)), (0., 0.));
        canvas.add(task("u"), None, Some((w + 50., 0.)), (0., 0.));
        canvas.arrange(&[task("t"), task("u")], Arrange::Left, &none);
        assert_eq!(at_of(&canvas, &task("u")), (0., 0.));
        assert_eq!(at_of(&canvas, &task("t")), (0., h + COMPACT_GAP));

        // One over the other, overlapping: a row, the top one first.
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("u"), None, Some((5., h / 2.)), (0., 0.));
        canvas.arrange(&[task("u"), task("t")], Arrange::Top, &none);
        assert_eq!(at_of(&canvas, &task("t")), (0., 0.));
        assert_eq!(at_of(&canvas, &task("u")), (w + COMPACT_GAP, 0.));

        // Same top: by left.
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((300., 0.)), (0., 0.));
        canvas.add(task("u"), None, Some((0., 0.)), (0., 0.));
        canvas.arrange(&[task("t"), task("u")], Arrange::CenterX, &none);
        assert_eq!(canvas.node(&task("u")).unwrap().y, 0.);
        assert_eq!(canvas.node(&task("t")).unwrap().y, h + COMPACT_GAP);
    }

    #[test]
    fn distributing_spaces_groups_evenly_keeping_the_outermost() {
        let mut canvas = Canvas::default();
        let (w, _) = task("t").size();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("u"), None, Some((w + 10., 50.)), (0., 0.));
        canvas.add(task("v"), None, Some((1000., 20.)), (0., 0.));
        canvas.add(task("x"), None, Some((2000., 0.)), (0., 0.));
        let items = [task("x"), task("u"), task("t"), task("v")];
        let none = HashMap::new();
        let mut across = canvas.clone();
        across.arrange(&items, Arrange::DistributeX, &none);
        let gap = (2000. + w - 4. * w) / 3.;
        let xs: Vec<f32> = ["t", "u", "v", "x"]
            .iter()
            .map(|id| across.node(&task(id)).unwrap().x)
            .collect();
        assert_eq!(xs, [0., w + gap, 2. * (w + gap), 2000.]);
        // y untouched.
        assert_eq!(across.node(&task("u")).unwrap().y, 50.);

        let mut down = Canvas::default();
        down.add(task("t"), None, Some((0., 0.)), (0., 0.));
        down.add(task("u"), None, Some((0., 100.)), (0., 0.));
        down.add(task("v"), None, Some((0., 1000.)), (0., 0.));
        down.arrange(
            &[task("t"), task("u"), task("v")],
            Arrange::DistributeY,
            &none,
        );
        let h = task("t").size().1;
        assert_eq!(down.node(&task("u")).unwrap().y, (1000. + h) / 2. - h / 2.);

        // A column distributed horizontally: no room between the outermost, so a row
        // `COMPACT_GAP` apart from the leftmost instead of nodes piled up.
        let mut column = Canvas::default();
        column.add(task("t"), None, Some((0., 0.)), (0., 0.));
        column.add(task("u"), None, Some((10., 300.)), (0., 0.));
        column.add(task("v"), None, Some((5., 600.)), (0., 0.));
        column.arrange(
            &[task("t"), task("u"), task("v")],
            Arrange::DistributeX,
            &none,
        );
        let xs: Vec<f32> = ["t", "v", "u"]
            .iter()
            .map(|id| column.node(&task(id)).unwrap().x)
            .collect();
        assert_eq!(xs, [0., w + COMPACT_GAP, 2. * (w + COMPACT_GAP)]);
        assert_eq!(column.node(&task("u")).unwrap().y, 300.);

        // Two groups: nothing to distribute.
        let mut two = canvas.clone();
        two.arrange(&[task("t"), task("x")], Arrange::DistributeX, &none);
        assert_eq!(two, canvas);
    }

    #[test]
    fn the_selection_keeps_only_nodes_still_there() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(Item::Panel { id: 1 }, None, Some((0., 0.)), (0., 0.));
        canvas.add(Item::Panel { id: 2 }, None, Some((0., 0.)), (0., 0.));
        canvas.selected = vec![
            task("t"),
            task("gone"),
            Item::Panel { id: 1 },
            Item::Panel { id: 2 },
        ];
        canvas.remap_panels(&HashMap::from([(1, 7)]));
        canvas.retain(|item| *item != task("t"));
        assert_eq!(canvas.selected, [Item::Panel { id: 7 }]);
    }

    fn at_of(canvas: &Canvas, item: &Item) -> (f32, f32) {
        let node = canvas.node(item).unwrap();
        (node.x, node.y)
    }

    #[test]
    fn related_nodes_are_ancestors_descendants_and_linked_ones_not_siblings() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        let panel = Item::Panel { id: 1 };
        // Task t ← agent x (← the stack ← panel from b); a sibling panel 2 from t; an agent y
        // and its panel 3 on their own; a task far away.
        canvas.add(task("t"), None, Some((-800., 500.)), (0., 0.));
        canvas
            .nodes
            .iter_mut()
            .find(|node| node.item == agent("x"))
            .unwrap()
            .parent = Some(task("t"));
        canvas.add_next_to(Item::Panel { id: 2 }, task("t"));
        canvas.add(agent("y"), None, Some((0., 3000.)), (0., 0.));
        canvas.add_next_to(Item::Panel { id: 3 }, agent("y"));
        canvas.add(task("far"), None, Some((9000., 0.)), (0., 0.));

        // From the panel on b: up to the root through the whole stack, not panel 2 (t's other
        // child) nor what else hangs from the agent… except the stack, which is one.
        let related = canvas.related(&panel, &[]);
        for item in [&panel, &a, &b, &c, &agent("x"), &task("t")] {
            assert!(related.contains(item), "{item:?} in {related:?}");
        }
        assert!(!related.contains(&Item::Panel { id: 2 }));
        assert!(!related.contains(&task("far")));
        // From the task: everything hanging from it.
        let related = canvas.related(&task("t"), &[]);
        assert_eq!(related.len(), 7, "{related:?}");
        // Linked ones (agent y, a node not on the canvas) come with what hangs from them.
        let gone = agent("gone");
        let related = canvas.related(&task("far"), &[agent("y"), gone.clone()]);
        assert_eq!(related, [task("far"), agent("y"), Item::Panel { id: 3 }]);
        // A panel: itself and what it hangs from.
        assert_eq!(
            canvas.related(&Item::Panel { id: 3 }, &[]),
            [Item::Panel { id: 3 }, agent("y")]
        );
    }

    #[test]
    fn a_selections_groups_come_once_each() {
        let (canvas, [a, b, c]) = stack_canvas();
        let panel = Item::Panel { id: 1 };
        // Two parts of one stack and the agent: the stack once, the agent.
        let groups = canvas.groups_of(&[b.clone(), c.clone(), agent("x")], false);
        assert_eq!(groups.len(), 4, "{groups:?}");
        assert!(
            [&a, &b, &c, &agent("x")]
                .iter()
                .all(|item| groups.contains(item))
        );
        assert!(!groups.contains(&panel));
        // With their families: the panel opened from b too, and everything hanging from the
        // agent.
        let families = canvas.groups_of(&[agent("x")], true);
        assert!(
            [&a, &b, &c, &panel]
                .iter()
                .all(|item| families.contains(item))
        );
        assert_eq!(canvas.groups_of(&[], true), Vec::<Item>::new());
    }

    #[test]
    fn a_stacks_parts_go_in_a_column_bottom_lowest() {
        let (canvas, [a, b, c]) = stack_canvas();
        let at = |item: &Item| canvas.node(item).unwrap().rect();
        assert_eq!((at(&a).x, at(&a).y), (AGENT_DEFAULT_W + CHILD_GAP_X, 500.));
        assert_eq!(at(&b).x, at(&a).x);
        assert_eq!(at(&b).y, 500. - PR_DEFAULT_H - STACK_GAP_Y);
        assert_eq!(at(&c).y, at(&b).y - PR_DEFAULT_H - STACK_GAP_Y);
        // Each hangs from the part below; the bottom from the agent.
        assert_eq!(canvas.node(&a).unwrap().parent, Some(agent("x")));
        assert_eq!(canvas.node(&b).unwrap().parent, Some(a.clone()));
        assert_eq!(canvas.node(&c).unwrap().parent, Some(b.clone()));
        // Edges between parts go from the top of the one below to the bottom of the one above.
        let curve = edge_curve(at(&a), at(&b));
        assert_eq!(curve[0], (at(&a).x + 150., 500.));
        assert_eq!(curve[3], (at(&b).x + 150., at(&b).y + PR_DEFAULT_H));
    }

    #[test]
    fn a_stacks_parts_move_together_and_nothing_else_does() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        // From any part, all of them, itself first; not the agent or the panel.
        for part in [&a, &b, &c] {
            let group = canvas.group(part);
            assert_eq!(group[0], *part);
            assert_eq!(group.len(), 3, "{group:?}");
            assert!([&a, &b, &c].iter().all(|item| group.contains(item)));
        }
        assert_eq!(canvas.group(&agent("x")), [agent("x")]);
        assert_eq!(
            canvas.group(&Item::Panel { id: 1 }),
            [Item::Panel { id: 1 }]
        );
        // Dragging the middle one moves all three, keeping their offsets.
        let before: Vec<(f32, f32)> = [&a, &b, &c]
            .map(|item| (canvas.node(item).unwrap().x, canvas.node(item).unwrap().y))
            .to_vec();
        let group = canvas.group(&b);
        canvas.move_by(&group, 40., -15.);
        for (item, (x, y)) in [&a, &b, &c].into_iter().zip(before) {
            let node = canvas.node(item).unwrap();
            assert_eq!((node.x, node.y), (x + 40., y - 15.));
        }
        let agent_node = canvas.node(&agent("x")).unwrap();
        assert_eq!((agent_node.x, agent_node.y), (0., 500.));
        // With what hangs from them: the panel too.
        let family = canvas.family(&c);
        assert_eq!(family.len(), 4);
        assert!(family.contains(&Item::Panel { id: 1 }));
    }

    #[test]
    fn removing_one_part_removes_the_whole_stack_and_it_comes_back_together() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        let place = |canvas: &Canvas, item: &Item| {
            let node = canvas.node(item).unwrap();
            (node.x, node.y)
        };
        let before = [&a, &b, &c].map(|item| place(&canvas, item));
        canvas.remove(&c);
        assert_eq!(canvas.nodes.len(), 1, "only the agent stays");
        // Back where it was: the bottom by its remembered place, the rest over it.
        canvas.add(a.clone(), Some(agent("x")), None, (0., 0.));
        canvas.stack_up(&[a.clone(), b.clone(), c.clone()]);
        assert_eq!([&a, &b, &c].map(|item| place(&canvas, item)), before);
    }

    #[test]
    fn a_canvas_with_a_stack_saves_and_restores() {
        let (canvas, [_, b, _]) = stack_canvas();
        let json = serde_json::to_string(&canvas).unwrap();
        assert!(
            json.contains(r#""kind":"pr","repo":"/repo","branch":"b""#),
            "{json}"
        );
        let restored = serde_json::from_str::<Canvas>(&json).unwrap();
        assert_eq!(restored, canvas);
        assert_eq!(restored.group(&b).len(), 3);
    }

    #[test]
    fn a_stale_part_splits_the_stack_where_it_was() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        canvas.retain(|item| *item != b);
        assert_eq!(canvas.group(&a), std::slice::from_ref(&a));
        assert_eq!(canvas.group(&c), std::slice::from_ref(&c));
    }

    #[test]
    fn screen_and_world_points_convert_both_ways() {
        let camera = Camera {
            x: 100.,
            y: -50.,
            zoom: 2.,
        };
        assert_eq!(camera.to_screen((10., 20.)), (120., -10.));
        assert_eq!(camera.to_world((120., -10.)), (10., 20.));
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let camera = Camera {
            x: 30.,
            y: 40.,
            zoom: 1.,
        };
        let cursor = (200., 150.);
        let world = camera.to_world(cursor);
        let zoomed = camera.zoomed_at(cursor, 2.);
        assert_eq!(zoomed.zoom, 2.);
        assert_eq!(zoomed.to_world(cursor), world);
        assert_eq!(camera.zoomed_at(cursor, 10.).zoom, MAX_ZOOM);
        assert_eq!(camera.zoomed_at(cursor, 0.01).zoom, MIN_ZOOM);
    }

    #[test]
    fn centering_puts_the_rect_in_the_middle() {
        let rect = Rect {
            x: 100.,
            y: 100.,
            w: 200.,
            h: 100.,
        };
        let camera = Camera::centered(rect, (800., 600.), 1.);
        assert_eq!(camera.to_screen((200., 150.)), (400., 300.));
    }

    #[test]
    fn fitting_shows_everything_without_zooming_in_too_far() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            w: 2000.,
            h: 500.,
        };
        let camera = Camera::fit(rect, (1000., 600.), 0., 1.);
        assert_eq!(camera.zoom, 0.5);
        assert_eq!(camera.to_screen((0., 0.)).0, 0.);
        assert_eq!(camera.to_screen((2000., 0.)).0, 1000.);
        let small = Rect {
            w: 10.,
            h: 10.,
            ..rect
        };
        assert_eq!(Camera::fit(small, (1000., 600.), 0., 1.).zoom, 1.);
    }

    #[test]
    fn camera_eases_out_to_its_target() {
        let from = Camera::default();
        let to = Camera {
            x: 100.,
            y: 0.,
            zoom: 2.,
        };
        assert_eq!(from.eased_to(&to, 0.), from);
        assert_eq!(from.eased_to(&to, 1.), to);
        // Past the halfway mark at half the time.
        assert!(from.eased_to(&to, 0.5).x > 50.);
    }

    #[test]
    fn grid_dots_never_get_too_dense() {
        let at = |zoom| {
            Camera {
                zoom,
                ..Camera::default()
            }
            .grid_step()
        };
        assert_eq!(at(1.), 24.);
        assert_eq!(at(0.25), 12.);
        assert_eq!(at(0.2), 9.6 * 2.);
    }

    #[test]
    fn workspace_name_repeats_every_10_major_squares_rows_shifted() {
        // A major square is 4 steps of 24 px at 100%: names 960 px apart each way.
        let camera = Camera::default();
        let spots = camera.watermark_spots((5000., 5000.), (50., 20.));
        let rows: Vec<f32> = spots.iter().map(|spot| spot.1).collect();
        assert!(rows.contains(&0.) && rows.contains(&960.) && rows.contains(&1920.));
        for &(x, y) in &spots {
            // On a major square's corner, 960 px from the next name in its row.
            assert_eq!(x.rem_euclid(96.), 0.);
            assert!(spots.contains(&(x + 960., y)) || x + 960. >= 5000.);
        }
        // Rows don't all start in the same column.
        let first = |y: f32| {
            (spots.iter())
                .find(|spot| spot.1 == y)
                .unwrap()
                .0
                .rem_euclid(960.)
        };
        let columns: std::collections::HashSet<i64> =
            (0..5).map(|ix| first(ix as f32 * 960.) as i64).collect();
        assert!(columns.len() > 1);
        // Panning moves the names with the grid, row shifts included.
        let moved = Camera {
            x: 100.,
            y: 30.,
            ..camera
        };
        let spots_moved = moved.watermark_spots((5000., 5000.), (50., 20.));
        for &(x, y) in &spots {
            assert!(spots_moved.contains(&(x + 100., y + 30.)) || x + 100. >= 5000.);
        }
        // A name cut by the left or top edge is still drawn; one entirely off it isn't.
        let spots = (Camera {
            x: -20.,
            y: -10.,
            ..camera
        })
        .watermark_spots((800., 800.), (50., 20.));
        assert!(spots.iter().all(|&(x, y)| x + 50. > 0. && y + 20. > 0.));
        assert!(spots.iter().any(|&(_, y)| y == -10.));
    }

    #[test]
    fn children_go_right_of_their_parent_under_their_siblings() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        canvas.add(agent("b"), Some(task("t")), None, (0., 0.));
        let a = canvas.node(&agent("a")).unwrap();
        let b = canvas.node(&agent("b")).unwrap();
        assert_eq!((a.x, a.y), (300. + CHILD_GAP_X, 0.));
        assert_eq!((b.x, b.y), (a.x, AGENT_COMPACT_H + CHILD_GAP_Y));
        assert_eq!(b.parent, Some(task("t")));
    }

    #[test]
    fn next_to_its_parent_beats_a_remembered_place() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        let panel = Item::Panel { id: 7 };
        canvas.add(panel.clone(), None, Some((3000., -2000.)), (0., 0.));
        canvas.remove(&panel);
        canvas.move_to(&task("t"), 100., 50.);
        canvas.add_next_to(panel.clone(), task("t"));
        let node = canvas.node(&panel).unwrap();
        assert_eq!((node.x, node.y), (100. + 300. + CHILD_GAP_X, 50.));
        assert_eq!(node.parent, Some(task("t")));
        // Taken off again, it comes back next to its parent, not at the old place.
        canvas.remove(&panel);
        canvas.move_to(&task("t"), 0., 0.);
        canvas.add_next_to(panel.clone(), task("t"));
        let node = canvas.node(&panel).unwrap();
        assert_eq!((node.x, node.y), (300. + CHILD_GAP_X, 0.));
    }

    #[test]
    fn a_place_given_beats_the_remembered_one_keeping_its_size() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((3000., -2000.)), (0., 0.));
        canvas.resize(
            &task("t"),
            canvas.node(&task("t")).unwrap().rect(),
            Sides { x: 1, y: 0 },
            (200., 0.),
        );
        canvas.set_scale(&task("t"), 1.5);
        canvas.remove(&task("t"));
        canvas.add(task("t"), None, Some((10., 20.)), (0., 0.));
        let node = canvas.node(&task("t")).unwrap();
        assert_eq!((node.x, node.y), (10., 20.));
        assert_eq!(node.rect().w, 500.);
        assert_eq!(node.scale, 1.5);
        // Without a place it comes back where it was.
        canvas.move_to(&task("t"), 70., 80.);
        canvas.remove(&task("t"));
        canvas.add(task("t"), None, None, (0., 0.));
        let node = canvas.node(&task("t")).unwrap();
        assert_eq!((node.x, node.y), (70., 80.));
    }

    #[test]
    fn the_nearest_node_is_the_one_whose_center_is_closest() {
        let mut canvas = Canvas::default();
        assert!(canvas.nearest((0., 0.)).is_none());
        canvas.add(task("a"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("b"), None, Some((1000., 0.)), (0., 0.));
        assert_eq!(canvas.nearest((900., 50.)).unwrap().item, task("b"));
        assert_eq!(canvas.nearest((-500., 900.)).unwrap().item, task("a"));
    }

    #[test]
    fn revealing_pans_just_enough_and_leaves_a_rect_in_view_alone() {
        let camera = Camera::default();
        let viewport = (1000., 600.);
        let inside = Rect {
            x: 100.,
            y: 100.,
            w: 200.,
            h: 100.,
        };
        assert_eq!(camera.revealing(inside, viewport, 20.), camera);
        // Past the right and bottom edges: moved left and up until it's in, padded.
        let out = Rect {
            x: 900.,
            y: 550.,
            w: 200.,
            h: 100.,
        };
        let moved = camera.revealing(out, viewport, 20.);
        assert_eq!(moved.zoom, 1.);
        assert_eq!(moved.to_screen((1100., 650.)), (980., 580.));
        // Past the left and top: its top left comes in.
        let out = Rect {
            x: -300.,
            y: -300.,
            w: 100.,
            h: 100.,
        };
        let moved = camera.revealing(out, viewport, 20.);
        assert_eq!(moved.to_screen((-300., -300.)), (20., 20.));
        // Too big at this zoom: zoomed out to fit, no further in than it was.
        let big = Rect {
            x: 0.,
            y: 0.,
            w: 4000.,
            h: 100.,
        };
        let fitted = camera.revealing(big, viewport, 20.);
        assert!(fitted.zoom < 1.);
        let (left, _) = fitted.to_screen((0., 0.));
        let (right, _) = fitted.to_screen((4000., 0.));
        assert!(left >= 0. && right <= 1000.);
    }

    #[test]
    fn next_to_a_parent_not_on_the_canvas_adds_nothing() {
        let mut canvas = Canvas::default();
        canvas.add_next_to(Item::Panel { id: 7 }, task("gone"));
        assert!(canvas.nodes.is_empty());
    }

    #[test]
    fn children_dragged_away_dont_push_a_new_one_far() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        canvas.add(agent("b"), Some(task("t")), None, (0., 0.));
        // One far down its column, one far to the right.
        canvas.move_to(&agent("a"), 300. + CHILD_GAP_X, 5000.);
        canvas.move_to(&agent("b"), 4000., 0.);
        canvas.add(agent("c"), Some(task("t")), None, (0., 0.));
        let c = canvas.node(&agent("c")).unwrap();
        assert_eq!((c.x, c.y), (300. + CHILD_GAP_X, 0.));
    }

    #[test]
    fn a_new_child_goes_into_the_first_gap_under_its_siblings() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        canvas.add(agent("b"), Some(task("t")), None, (0., 0.));
        // b moved a little down and right, still in the column and in the way.
        canvas.move_to(&agent("b"), 300. + CHILD_GAP_X + 40., 160.);
        canvas.add_next_to(Item::Panel { id: 1 }, task("t"));
        let panel = canvas.node(&Item::Panel { id: 1 }).unwrap();
        assert_eq!(
            (panel.x, panel.y),
            (300. + CHILD_GAP_X, 160. + AGENT_COMPACT_H + CHILD_GAP_Y)
        );
    }

    #[test]
    fn a_node_without_place_or_parent_is_centered() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), Some(task("gone")), None, (500., 400.));
        let node = canvas.node(&task("t")).unwrap();
        assert_eq!((node.x, node.y), (350., 344.));
        assert_eq!(node.parent, None);
    }

    #[test]
    fn adding_twice_keeps_one_node() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("t"), None, Some((50., 50.)), (0., 0.));
        assert_eq!(canvas.nodes.len(), 1);
        assert_eq!(canvas.node(&task("t")).unwrap().x, 0.);
    }

    #[test]
    fn removing_takes_descendants_along_and_they_come_back_in_place() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let panel = Item::Panel { id: 7 };
        canvas.add(panel.clone(), Some(agent("a")), None, (0., 0.));
        assert_eq!(canvas.descendants(&task("t")).len(), 2);
        canvas.move_to(&agent("a"), 900., 900.);
        canvas.remove(&agent("a"));
        assert_eq!(canvas.nodes.len(), 1);
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let back = canvas.node(&agent("a")).unwrap();
        assert_eq!((back.x, back.y), (900., 900.));
    }

    #[test]
    fn moving_a_group_moves_each_of_them() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let mut group = canvas.descendants(&task("t"));
        group.push(task("t"));
        canvas.move_by(&group, 10., -5.);
        assert_eq!(canvas.node(&task("t")).unwrap().y, -5.);
        assert_eq!(
            canvas.node(&agent("a")).unwrap().x,
            300. + CHILD_GAP_X + 10.
        );
    }

    #[test]
    fn bounds_cover_the_nodes() {
        let mut canvas = Canvas::default();
        assert_eq!(canvas.bounds(), None);
        canvas.add(task("t"), None, Some((-100., 0.)), (0., 0.));
        canvas.add(agent("a"), None, Some((500., 300.)), (0., 0.));
        let rect = canvas.bounds().unwrap();
        assert_eq!(
            rect,
            Rect {
                x: -100.,
                y: 0.,
                w: 600. + AGENT_DEFAULT_W,
                h: 300. + AGENT_COMPACT_H
            }
        );
        assert_eq!(canvas.node_at((510., 310.)).unwrap().item, agent("a"));
        assert!(canvas.node_at((400., 10.)).is_none());
    }

    #[test]
    fn stale_nodes_are_dropped_and_their_children_kept() {
        let mut canvas = Canvas::default();
        canvas.add(task("gone"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("gone")), None, (0., 0.));
        canvas.remembered.push(Node::new(task("old"), 1., 1., None));
        canvas.retain(|item| *item != task("gone") && *item != task("old"));
        assert_eq!(canvas.nodes.len(), 1);
        assert_eq!(canvas.nodes[0].parent, None);
        assert!(canvas.remembered.is_empty());
    }

    #[test]
    fn restored_panels_take_their_new_ids() {
        let mut canvas = Canvas::default();
        canvas.add(agent("a"), None, Some((0., 0.)), (0., 0.));
        canvas.add(Item::Panel { id: 3 }, Some(agent("a")), None, (0., 0.));
        canvas.add(
            Item::Panel { id: 4 },
            Some(Item::Panel { id: 3 }),
            None,
            (0., 0.),
        );
        canvas.add(Item::Panel { id: 5 }, None, Some((0., 0.)), (0., 0.));
        canvas.remap_panels(&HashMap::from([(3, 30), (4, 40)]));
        let items: Vec<_> = canvas.nodes.iter().map(|node| node.item.clone()).collect();
        assert_eq!(
            items,
            [agent("a"), Item::Panel { id: 30 }, Item::Panel { id: 40 }]
        );
        assert_eq!(canvas.nodes[2].parent, Some(Item::Panel { id: 30 }));
    }

    #[test]
    fn edges_link_parents_to_children_left_to_right() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let edges = canvas.edges();
        assert_eq!(edges.len(), 1);
        let curve = edge_curve(edges[0].0.rect(), edges[0].1.rect());
        assert_eq!(curve[0], (300., 56.));
        assert_eq!(curve[3], (300. + CHILD_GAP_X, AGENT_COMPACT_H / 2.));
        assert_eq!(bezier_point(&curve, 0.), curve[0]);
        assert_eq!(bezier_point(&curve, 1.), curve[3]);
        // A child dragged to the parent's left is linked from the parent's left side.
        canvas.move_to(&agent("a"), -600., 0.);
        let edges = canvas.edges();
        let curve = edge_curve(edges[0].0.rect(), edges[0].1.rect());
        assert_eq!(curve[0].0, 0.);
        assert_eq!(curve[3].0, -600. + AGENT_DEFAULT_W);
    }

    fn pairs(deps: &[(&str, &str)]) -> Vec<(String, String)> {
        (deps.iter())
            .map(|(dep, user)| (dep.to_string(), user.to_string()))
            .collect()
    }

    #[test]
    fn dependency_edges_link_tasks_both_on_the_canvas() {
        let mut canvas = Canvas::default();
        canvas.add(task("a"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("b"), None, Some((0., 300.)), (0., 0.));
        canvas.add(task("x"), None, Some((600., 0.)), (0., 0.));
        canvas.add(agent("dev"), Some(task("a")), None, (0., 0.));
        // c isn't on the canvas: no edge to it.
        let deps = pairs(&[("a", "b"), ("b", "c")]);
        let edges = canvas.dependency_edges(&deps);
        let ids: Vec<_> = (edges.iter())
            .map(|(dep, user)| (dep.item.clone(), user.item.clone()))
            .collect();
        assert_eq!(ids, [(task("a"), task("b"))]);
        // Dependency above dependent: from its bottom side to the other's top.
        let curve = edge_curve(edges[0].0.rect(), edges[0].1.rect());
        assert_eq!(curve[0], (150., 112.));
        assert_eq!(curve[3], (150., 300.));
        // Not a parent → child edge.
        assert_eq!(canvas.edges().len(), 1);
        assert!(canvas.dependency_edges(&[]).is_empty());
    }

    fn ids(ids: &[&str]) -> Vec<String> {
        ids.iter().map(|id| id.to_string()).collect()
    }

    #[test]
    fn a_chains_grid_is_a_column_per_branch_a_row_per_depth() {
        let grid = |order: &[&str], deps: &[(&str, &str)]| chain_grid(&ids(order), &pairs(deps));
        // A plain chain: one column.
        let plain = [("a", "b"), ("b", "c")];
        assert_eq!(grid(&["a", "b", "c"], &plain), [(0, 0), (0, 1), (0, 2)]);
        // A branch: b goes on in a's column, c starts one right of it.
        let branch = [("a", "b"), ("a", "c")];
        assert_eq!(grid(&["a", "b", "c"], &branch), [(0, 0), (0, 1), (1, 1)]);
        // A diamond: d (on b and c) goes on in b's column, under both.
        let diamond = [("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")];
        assert_eq!(
            grid(&["a", "b", "c", "d"], &diamond),
            [(0, 0), (0, 1), (1, 1), (0, 2)]
        );
        // d on c and b, c first: c's column taken by e, so d goes on in b's.
        let join = [("a", "b"), ("a", "c"), ("c", "e"), ("c", "d"), ("b", "d")];
        assert_eq!(
            grid(&["a", "b", "c", "e", "d"], &join),
            [(0, 0), (0, 1), (1, 1), (1, 2), (0, 2)]
        );
        // Several levels deep: a ← b ← c, b ← d, a ← e ← f, e ← g; each new branch right
        // of every column used so far.
        let deep = [
            ("a", "b"),
            ("b", "c"),
            ("b", "d"),
            ("a", "e"),
            ("e", "f"),
            ("e", "g"),
        ];
        assert_eq!(
            grid(&["a", "b", "c", "d", "e", "f", "g"], &deep),
            [(0, 0), (0, 1), (0, 2), (1, 2), (2, 1), (2, 2), (3, 2)]
        );
        // A row is the longest way down: d on a and c, c two under a; a's column went on
        // through b, so d goes on in c's (the same one).
        let long = [("a", "b"), ("b", "c"), ("a", "d"), ("c", "d")];
        assert_eq!(
            grid(&["a", "b", "c", "d"], &long),
            [(0, 0), (0, 1), (0, 2), (0, 3)]
        );
        // Two roots side by side; nothing for nothing.
        assert_eq!(grid(&["a", "b"], &[]), [(0, 0), (1, 0)]);
        assert!(grid(&[], &[]).is_empty());
    }

    #[test]
    fn agent_dependency_edges_link_stacked_agents_both_on_the_canvas() {
        let mut canvas = Canvas::default();
        canvas.add(task("a"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a-dev"), Some(task("a")), None, (0., 0.));
        canvas.add(agent("b-dev"), None, Some((0., 400.)), (0., 0.));
        let wt = |name: &str| PathBuf::from(format!("/wt/{name}"));
        // c-dev isn't on the canvas: no edge to it.
        let links = [(wt("a-dev"), wt("b-dev")), (wt("b-dev"), wt("c-dev"))];
        let ids: Vec<_> = (canvas.agent_dependency_edges(&links).into_iter())
            .map(|(dep, user)| (dep.item.clone(), user.item.clone()))
            .collect();
        assert_eq!(ids, [(agent("a-dev"), agent("b-dev"))]);
        assert!(canvas.agent_dependency_edges(&[]).is_empty());
        // Task nodes aren't agents'.
        assert!(canvas.dependency_edges(&pairs(&[("a", "b")])).is_empty());
    }

    #[test]
    fn a_chain_task_with_a_flow_takes_its_frames_room() {
        let (chain, deps) = (ids(&["a", "b", "c"]), pairs(&[("a", "b"), ("b", "c")]));
        // b there with its flow, its lead and agent right of it.
        let mut canvas = Canvas::default();
        canvas.add(task("b"), None, Some((0., 0.)), (0., 0.));
        canvas.start_flow("b");
        let lead = Item::Lead { task: "b".into() };
        canvas.join_flow("b", lead.clone(), task("b"));
        canvas.join_flow("b", agent("b-dev"), lead);
        canvas.lay_out(&[]);
        let frame = canvas.frame("b").unwrap();
        canvas.add_chain(&chain, &deps, (0., 0.));
        // c under b's frame, a over b, in b's column: nothing in a frame's way.
        let c = canvas.node(&task("c")).unwrap().rect();
        assert_eq!((c.x, c.y), (0., frame.y + frame.h + CHAIN_GAP_Y));
        let a = canvas.node(&task("a")).unwrap().rect();
        assert_eq!((a.x, a.y + 112. + CHAIN_GAP_Y), (0., frame.y));
        let before = canvas.clone();
        canvas.lay_out(&[]);
        assert_eq!(canvas.nodes, before.nodes);

        // a's flow started after it was put there: placed again, its frame's room over b.
        canvas.start_flow("a");
        canvas.join_flow("a", Item::Lead { task: "a".into() }, task("a"));
        canvas.lay_out(&[]);
        canvas.place_chain(&chain, &deps, &[task("a")], (0., 0.));
        canvas.lay_out(&[]);
        let a_frame = canvas.frame("a").unwrap();
        assert_eq!(canvas.node(&task("a")).unwrap().x, 0.);
        assert!(a_frame.y + a_frame.h < canvas.frame("b").unwrap().y);
        assert_eq!(
            canvas.node(&task("b")).unwrap().rect(),
            before.node(&task("b")).unwrap().rect()
        );

        // Compacted as its grid: the frames one under the other, the task nodes lined up.
        canvas.compact_chain(&chain, &deps);
        canvas.lay_out(&[]);
        let [a, b, c] = ["a", "b", "c"].map(|id| canvas.node(&task(id)).unwrap().rect());
        assert!(a.x == b.x && b.x == c.x);
        let b_frame = canvas.frame("b").unwrap();
        assert!(canvas.frame("a").unwrap().y + canvas.frame("a").unwrap().h < b_frame.y);
        assert!(b_frame.y + b_frame.h < c.y);
    }

    #[test]
    fn a_chain_goes_in_a_column_keeping_tasks_there() {
        // None there: centered, each under its dependency.
        let mut canvas = Canvas::default();
        let (chain, deps) = (ids(&["a", "b", "c"]), pairs(&[("a", "b"), ("b", "c")]));
        let items = [task("a"), task("b"), task("c")];
        canvas.add_chain(&chain, &deps, (0., 0.));
        let rects: Vec<Rect> = items
            .iter()
            .map(|t| canvas.node(t).unwrap().rect())
            .collect();
        assert_eq!(rects[0].x, -150.);
        assert_eq!(rects[1].y, rects[0].y + 112. + CHAIN_GAP_Y);
        assert_eq!(rects[2].y, rects[1].y + 112. + CHAIN_GAP_Y);
        assert!(rects.iter().all(|rect| rect.x == -150.));
        let column = bounds(rects.iter().copied()).unwrap();
        assert_eq!(column.y + column.h / 2., 0.);
        assert!(canvas.nodes.iter().all(|node| node.parent.is_none()));

        // b there already: it stays; a over it, c under it.
        let mut canvas = Canvas::default();
        canvas.add(task("b"), None, Some((500., 500.)), (0., 0.));
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(canvas.node(&task("b")).unwrap().rect().x, 500.);
        assert_eq!(
            (
                canvas.node(&task("a")).unwrap().x,
                canvas.node(&task("a")).unwrap().y
            ),
            (500., 500. - 112. - CHAIN_GAP_Y)
        );
        assert_eq!(
            canvas.node(&task("c")).unwrap().y,
            500. + 112. + CHAIN_GAP_Y
        );
        // Again: nothing moves, nothing added twice.
        let before = canvas.clone();
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(canvas, before);

        // A node in the way under b: c goes on past it; one over b: a goes on up past it.
        let mut canvas = Canvas::default();
        canvas.add(task("b"), None, Some((0., 0.)), (0., 0.));
        canvas.add(Item::Panel { id: 1 }, None, Some((0., 150.)), (0., 0.));
        canvas.add(task("x"), None, Some((0., -150.)), (0., 0.));
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(
            canvas.node(&task("c")).unwrap().y,
            150. + 360. + CHAIN_GAP_Y
        );
        assert_eq!(
            canvas.node(&task("a")).unwrap().y,
            -150. - 112. - CHAIN_GAP_Y
        );
        // Where a task was when taken off is forgotten: it's in the column now.
        let mut canvas = Canvas::default();
        canvas.add(task("a"), None, Some((900., 900.)), (0., 0.));
        canvas.remove(&task("a"));
        canvas.add(task("b"), None, Some((0., 0.)), (0., 0.));
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(canvas.node(&task("a")).unwrap().x, 0.);
        assert!(canvas.remembered.is_empty());
    }

    #[test]
    fn a_branched_chain_goes_in_columns_side_by_side() {
        let (w, h) = task("a").size();
        let (dx, dy) = (w + CHAIN_GAP_X, h + CHAIN_GAP_Y);
        let pos = |canvas: &Canvas, id: &str| {
            let node = canvas.node(&task(id)).unwrap();
            (node.x, node.y)
        };
        // A diamond, none there: a over b and c side by side, d under b; centered.
        let chain = ids(&["a", "b", "c", "d"]);
        let deps = pairs(&[("a", "b"), ("a", "c"), ("b", "d"), ("c", "d")]);
        let mut canvas = Canvas::default();
        canvas.add_chain(&chain, &deps, (0., 0.));
        let (x, y) = pos(&canvas, "a");
        assert_eq!(pos(&canvas, "b"), (x, y + dy));
        assert_eq!(pos(&canvas, "c"), (x + dx, y + dy));
        assert_eq!(pos(&canvas, "d"), (x, y + 2. * dy));
        let grid = canvas.bounds_of(&chain_items(&chain)).unwrap();
        assert_eq!((grid.x + grid.w / 2., grid.y + grid.h / 2.), (0., 0.));

        // c there already: it stays, the rest around it.
        let mut canvas = Canvas::default();
        canvas.add(task("c"), None, Some((1000., 1000.)), (0., 0.));
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(pos(&canvas, "c"), (1000., 1000.));
        assert_eq!(pos(&canvas, "a"), (1000. - dx, 1000. - dy));
        assert_eq!(pos(&canvas, "b"), (1000. - dx, 1000.));
        assert_eq!(pos(&canvas, "d"), (1000. - dx, 1000. + dy));

        // b there, a node in c's way: c goes on down past it, b and d stay in their column.
        let mut canvas = Canvas::default();
        canvas.add(task("b"), None, Some((0., 0.)), (0., 0.));
        canvas.add(task("x"), None, Some((dx, 0.)), (0., 0.));
        canvas.add_chain(&chain, &deps, (0., 0.));
        assert_eq!(pos(&canvas, "a"), (0., -dy));
        assert_eq!(pos(&canvas, "c"), (dx, dy));
        assert_eq!(pos(&canvas, "d"), (0., dy));
    }

    #[test]
    fn saved_canvas_round_trips_and_loads_from_nothing() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((1., 2.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let json = serde_json::to_string(&canvas).unwrap();
        assert_eq!(serde_json::from_str::<Canvas>(&json).unwrap(), canvas);
        assert_eq!(
            serde_json::from_str::<Canvas>("{}").unwrap(),
            Canvas::default()
        );
    }

    #[test]
    fn a_claude_panels_node_has_its_own_size_and_minimum() {
        let mut canvas = Canvas::default();
        let claude = Item::Panel { id: 1 };
        canvas.add(claude.clone(), None, Some((0., 0.)), (0., 0.));
        canvas.set_claude(&claude);
        let from = canvas.node(&claude).unwrap().rect();
        assert_eq!((from.w, from.h), CLAUDE_DEFAULT);
        canvas.resize(&claude, from, Sides { x: 1, y: 1 }, (-1000., -1000.));
        let rect = canvas.node(&claude).unwrap().rect();
        assert_eq!((rect.w, rect.h), CLAUDE_MIN);
        // Marked again as it draws: a size of its own is kept, and saved.
        canvas.set_claude(&claude);
        assert_eq!(canvas.node(&claude).unwrap().size, Some(CLAUDE_MIN));
        let json = serde_json::to_string(&canvas).unwrap();
        let restored: Canvas = serde_json::from_str(&json).unwrap();
        let rect = restored.node(&claude).unwrap().rect();
        assert_eq!((rect.w, rect.h), CLAUDE_MIN);
    }

    #[test]
    fn a_claude_node_is_compact_until_its_body_has_room() {
        assert_eq!(claude_fit(CLAUDE_DEFAULT, 1.).level, ClaudeLevel::Full);
        let min = claude_fit(CLAUDE_MIN, 1.);
        assert_eq!(min.level, ClaudeLevel::Compact);
        assert!(min.hint.is_some(), "room left for a hint");
        // At twice the content size its default size is as tall as 120.
        assert_eq!(claude_fit(CLAUDE_DEFAULT, 2.).level, ClaudeLevel::Compact);
        assert_eq!(claude_fit((420., 130.), 1.).level, ClaudeLevel::Full);
        // Its body scrolls: as tall as it is, whatever it shows.
        assert_eq!(claude_fit((420., 500.), 1.).full_h, 500.);
    }

    #[test]
    fn a_claude_nodes_deck_peeks_out_above_it_narrower_each_card() {
        let node = Rect {
            x: 100.,
            y: 200.,
            w: 420.,
            h: 240.,
        };
        let deck = claude_deck(node, 9, 0.);
        assert_eq!(deck.len(), 2, "two cards at rest");
        assert_eq!(
            deck[0],
            Rect {
                x: 112.,
                y: 189.,
                w: 396.,
                h: 80.
            }
        );
        assert_eq!((deck[1].x, deck[1].y, deck[1].w), (124., 178., 372.));
        assert!(claude_deck(node, 0, 0.).is_empty());
        assert_eq!(claude_deck(node, 1, 1.).len(), 1);
        // Pointed at: each card peeks 5 more, a third sliding out from behind the second.
        let peeking = claude_deck(node, 9, 1.);
        assert_eq!(peeking.len(), 3);
        assert_eq!(
            (peeking[0].y, peeking[1].y, peeking[2].y),
            (184., 168., 152.)
        );
        let halfway = claude_deck(node, 9, 0.5);
        assert_eq!(halfway[2].y, 200. - 13.5 * 2. - 13.5 * 0.5);
        // A bubble slides out of its card's strip as pointed at, past the deck from behind
        // the node's top.
        let from = claude_bubble_from(node, 0);
        assert_eq!((from.x, from.y, from.w, from.h), (112., 184., 396., 11.));
        assert_eq!(claude_bubble_from(node, 2).y, 152.);
        assert_eq!(claude_bubble_from(node, 6).y, 200.);
    }

    #[test]
    fn the_ease_out_curve_starts_fast_and_lands_on_its_ends() {
        assert!(ease_out(0.).abs() < 1e-4);
        assert!((ease_out(1.) - 1.).abs() < 1e-4);
        // Most of the way there by half the time, never past it.
        assert!(ease_out(0.5) > 0.85 && ease_out(0.5) <= 1.);
        assert!(ease_out(0.1) < ease_out(0.2));
        // Staggered: the newest first, all out at the end.
        assert!(claude_stagger(0.2, 0) > claude_stagger(0.2, 1));
        assert_eq!(claude_stagger(0.2, 3), claude_stagger(0.2, 7));
        assert!((claude_stagger(1., 2) - 1.).abs() < 1e-4);
        assert_eq!(claude_stagger(0., 0), ease_out(0.));
    }

    #[test]
    fn a_tween_eases_there_and_back_from_where_it_is() {
        let start = std::time::Instant::now();
        let ms = |ms| start + std::time::Duration::from_millis(ms);
        let mut tween = Tween::new(std::time::Duration::from_millis(200));
        assert_eq!(tween.value(start), ease_out(0.));
        assert!(!tween.moving(start));
        tween.set(true, start);
        assert!(tween.moving(ms(100)));
        assert!((tween.linear(ms(100)) - 0.5).abs() < 1e-3);
        assert!(!tween.moving(ms(200)));
        // Sent back halfway out: from there, not from 1.
        let mut back = Tween::new(std::time::Duration::from_millis(200));
        back.set(true, start);
        back.set(false, ms(100));
        assert!((back.linear(ms(150)) - 0.25).abs() < 1e-3);
        assert_eq!(back.linear(ms(400)), 0.);
        assert!(!back.on());
    }

    #[test]
    fn a_claude_nodes_bubbles_stack_up_from_it_and_an_open_one_pushes_the_rest_up() {
        let node = Rect {
            x: 0.,
            y: 500.,
            w: 420.,
            h: 240.,
        };
        let bubbles = claude_bubbles(node, &[10, 1000, 4], None);
        // Newest nearest: 12 above the node, 32 tall, 8 apart.
        assert_eq!((bubbles[0].y, bubbles[0].h), (456., 32.));
        assert_eq!(bubbles[1].y, 416.);
        assert_eq!(bubbles[0].w, 56. + 10. * 6.7);
        assert_eq!(bubbles[1].w, 420., "no wider than the node");
        let open = claude_bubbles(node, &[10, 1000, 4], Some(1));
        assert_eq!(open[0], bubbles[0]);
        assert_eq!((open[1].w, open[1].h), (420., CLAUDE_BUBBLE_OPEN_H));
        assert_eq!(open[1].y + open[1].h, 448.);
        assert_eq!(open[2].y, bubbles[2].y - (CLAUDE_BUBBLE_OPEN_H - 32.));
        let prompt = claude_box(node);
        assert_eq!((prompt.y, prompt.w), (750., 420.));
    }

    #[test]
    fn resizing_changes_the_rect_down_to_a_minimum() {
        let mut canvas = Canvas::default();
        let panel = Item::Panel { id: 1 };
        canvas.add(panel.clone(), None, Some((10., 20.)), (0., 0.));
        let from = canvas.node(&panel).unwrap().rect();
        assert_eq!((from.w, from.h), (480., 360.));
        let corner = Sides { x: 1, y: 1 };
        canvas.resize(&panel, from, corner, (100., -60.));
        let rect = canvas.node(&panel).unwrap().rect();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (10., 20., 580., 300.));
        canvas.resize(&panel, from, corner, (-1000., -1000.));
        let rect = canvas.node(&panel).unwrap().rect();
        assert_eq!((rect.w, rect.h), panel.min_size());
        // The left side moves x, keeping the right side where it was.
        canvas.resize(&panel, from, Sides { x: -1, y: 0 }, (80., 999.));
        let rect = canvas.node(&panel).unwrap().rect();
        assert_eq!((rect.x, rect.y, rect.w, rect.h), (90., 20., 400., 360.));
        canvas.resize(&panel, from, Sides { x: -1, y: 0 }, (1000., 0.));
        let rect = canvas.node(&panel).unwrap().rect();
        assert_eq!((rect.x + rect.w, rect.w), (from.x + from.w, 200.));
        // Edges and bounds go by the new size.
        assert_eq!(canvas.bounds(), Some(rect));
    }

    #[test]
    fn edges_attach_to_a_node_as_tall_as_it_is_drawn() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), None, Some((0., 400.)), (0., 0.));
        let (t, a) = (
            canvas.node(&task("t")).unwrap(),
            canvas.node(&agent("a")).unwrap(),
        );
        // Drawn 250 tall (a compact card showing more): the edge leaves its bottom as drawn.
        let drawn = t.drawn_rect(Some(250.));
        assert_eq!((drawn.y, drawn.h), (0., 250.));
        let curve = edge_curve(drawn, a.drawn_rect(None));
        assert_eq!(curve[0], (150., 250.));
        assert_ne!(edge_curve(t.rect(), a.rect())[0], curve[0]);
        // Never shorter than its size; not drawn yet: its size.
        assert_eq!(t.drawn_rect(Some(10.)), t.rect());
        assert_eq!(t.drawn_rect(None), t.rect());
    }

    #[test]
    fn a_node_taken_off_comes_back_at_its_size_and_content_size() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((10., 20.)), (0., 0.));
        let from = canvas.node(&task("t")).unwrap().rect();
        canvas.resize(&task("t"), from, Sides { x: 1, y: 1 }, (100., 200.));
        canvas.set_scale(&task("t"), 1.5);
        let before = canvas.node(&task("t")).unwrap().clone();
        canvas.remove(&task("t"));
        canvas.add(task("t"), None, None, (0., 0.));
        assert_eq!(canvas.node(&task("t")), Some(&before));
        assert!(canvas.remembered.is_empty());

        // Next to a node (its place there, its size and content size its own).
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        let from = canvas.node(&agent("a")).unwrap().rect();
        canvas.resize(&agent("a"), from, Sides { x: 1, y: 1 }, (60., 80.));
        canvas.set_scale(&agent("a"), 0.7);
        let sized = canvas.node(&agent("a")).unwrap().clone();
        canvas.remove(&agent("a"));
        canvas.move_to(&task("t"), 500., 500.);
        canvas.add_next_to(agent("a"), task("t"));
        let node = canvas.node(&agent("a")).unwrap();
        assert_eq!((node.size, node.scale), (sized.size, sized.scale));
        assert_eq!(node.x, 500. + before.rect().w + CHILD_GAP_X);

        // A stack's parts over the bottom one: as tall as they were when taken off.
        let (mut canvas, [a, b, c]) = stack_canvas();
        let from = canvas.node(&c).unwrap().rect();
        canvas.resize(&c, from, Sides { x: 0, y: 1 }, (0., 40.));
        canvas.set_scale(&c, 1.2);
        let sizes = [&a, &b, &c].map(|item| canvas.node(item).unwrap().rect());
        canvas.remove(&a);
        canvas.add_next_to(a.clone(), agent("x"));
        canvas.stack_up(&[a.clone(), b.clone(), c.clone()]);
        let now = [&a, &b, &c].map(|item| canvas.node(item).unwrap().rect());
        assert_eq!(now.map(|r| (r.w, r.h)), sizes.map(|r| (r.w, r.h)));
        assert_eq!(now[1].y, now[0].y - now[1].h - STACK_GAP_Y);
        assert_eq!(canvas.node(&c).unwrap().scale, 1.2);
    }

    #[test]
    fn remembered_nodes_save_and_old_places_load_at_their_kinds_size() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((1., 2.)), (0., 0.));
        canvas.set_scale(&task("t"), 0.8);
        canvas.remove(&task("t"));
        let json = serde_json::to_string(&canvas).unwrap();
        assert_eq!(serde_json::from_str::<Canvas>(&json).unwrap(), canvas);
        // Before format 11: [item, x, y].
        let old = r#"{"remembered":[[{"kind":"task","id":"t"},5,6]]}"#;
        let old = serde_json::from_str::<Canvas>(old).unwrap();
        assert_eq!(old.remembered, vec![Node::new(task("t"), 5., 6., None)]);
    }

    #[test]
    fn resizing_a_stack_part_resizes_the_stack_as_a_column() {
        let (mut canvas, [a, b, c]) = stack_canvas();
        let from = canvas.node(&b).unwrap().rect();
        canvas.resize(&b, from, Sides { x: 1, y: 1 }, (40., 30.));
        let rects = [&a, &b, &c].map(|item| canvas.node(item).unwrap().rect());
        for rect in rects {
            assert_eq!(
                (rect.x, rect.w, rect.h),
                (from.x, from.w + 40., from.h + 30.)
            );
        }
        // The resized one stays; the others a column around it, bottom lowest.
        assert_eq!(rects[1].y, from.y);
        assert_eq!(rects[0].y, rects[1].y + rects[1].h + STACK_GAP_Y);
        assert_eq!(rects[2].y, rects[1].y - rects[2].h - STACK_GAP_Y);
        // Content size too; not other nodes.
        canvas.set_scale(&c, 1.3);
        assert!(
            [&a, &b, &c]
                .iter()
                .all(|item| canvas.node(item).unwrap().scale == 1.3)
        );
        assert_eq!(canvas.node(&agent("x")).unwrap().scale, 1.);
    }

    #[test]
    fn content_scale_is_clamped_to_ten_percent_steps() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        let scale = |canvas: &Canvas| canvas.node(&task("t")).unwrap().scale;
        assert_eq!(scale(&canvas), 1.);
        canvas.set_scale(&task("t"), 1. - SCALE_STEP);
        assert_eq!(scale(&canvas), 0.9);
        canvas.set_scale(&task("t"), 1.234);
        assert_eq!(scale(&canvas), 1.2);
        canvas.set_scale(&task("t"), 0.1);
        assert_eq!(scale(&canvas), MIN_SCALE);
        canvas.set_scale(&task("t"), 9.);
        assert_eq!(scale(&canvas), MAX_SCALE);
        // The node's own size stays.
        assert_eq!(canvas.node(&task("t")).unwrap().rect().w, 300.);
    }

    #[test]
    fn a_repo_node_saves_restores_and_resizes_down_to_its_minimum() {
        let repo = Item::Repo {
            path: PathBuf::from("/code/plex"),
        };
        let mut canvas = Canvas::default();
        canvas.add(repo.clone(), None, Some((3., 4.)), (0., 0.));
        let json = serde_json::to_string(&canvas).unwrap();
        assert!(json.contains(r#""kind":"repo""#), "{json}");
        assert_eq!(serde_json::from_str::<Canvas>(&json).unwrap(), canvas);
        assert_eq!(canvas.node(&repo).unwrap().rect().w, repo.size().0);

        let from = canvas.node(&repo).unwrap().rect();
        canvas.resize(&repo, from, Sides { x: 1, y: 1 }, (-1000., -1000.));
        let rect = canvas.node(&repo).unwrap().rect();
        assert_eq!((rect.w, rect.h), repo.min_size());
    }

    #[test]
    fn size_and_scale_are_saved_and_old_nodes_load_without_them() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        let plain = serde_json::to_string(&canvas).unwrap();
        assert!(!plain.contains("size") && !plain.contains("scale"));
        let from = canvas.node(&task("t")).unwrap().rect();
        canvas.resize(&task("t"), from, Sides { x: 1, y: 0 }, (50., 0.));
        canvas.set_scale(&task("t"), 0.8);
        let json = serde_json::to_string(&canvas).unwrap();
        assert_eq!(serde_json::from_str::<Canvas>(&json).unwrap(), canvas);
        let old = r#"{"nodes":[{"item":{"kind":"task","id":"t"},"x":1,"y":2}]}"#;
        let node = serde_json::from_str::<Canvas>(old).unwrap().nodes.remove(0);
        assert_eq!(node, Node::new(task("t"), 1., 2., None));
    }

    const ACTIONS: [&str; 4] = ["Show agents", "Lead", "Task diff", "Open in panel"];
    const IDLE: [Option<LiveFit>; 2] = [None, None];

    /// A task as `canvas_view` passes it: `agents` idle agents, and a summary or not.
    fn fit(agents: usize, summary: &str) -> TaskFit<'_> {
        TaskFit {
            title: "Task A",
            agents: &IDLE[..agents],
            summary,
            actions: &ACTIONS,
            ..TaskFit::default()
        }
    }

    /// The smallest height (at width 300, 100%) at which `fit` shows `level`.
    fn reaches(fit: &TaskFit, level: TaskLevel) -> f32 {
        (100..2000)
            .map(|h| h as f32)
            .find(|h| task_level((300., *h), 1., fit) >= level)
            .unwrap()
    }

    #[test]
    fn fitting_level_is_the_richest_whose_height_fits() {
        let heights = |_: f32| vec![50., 100., 150.];
        let level = |size, scale| fitting_level(size, scale, (200., 80.), heights);
        assert_eq!(level((300., 120.), 1.), 1);
        assert_eq!(level((300., 150.), 1.), 2);
        // No taller than its compact height, or too narrow: the first level.
        assert_eq!(level((300., 80.), 1.), 0);
        assert_eq!(level((199., 500.), 1.), 0);
        // Content twice as big needs a node twice as big.
        assert_eq!(level((600., 240.), 2.), 1);
    }

    #[test]
    fn a_level_shows_before_it_all_fits_with_a_hint_before_that() {
        let heights = |_: f32| vec![50., 100., 150., f32::INFINITY];
        let adds = |ix: usize| ["", "one", "two", "three"][ix];
        let at = |size| fitting(size, 1., (200., 40.), heights, adds);
        // Level 1 all shown, no room under it for a hint.
        assert_eq!(at((300., 100.)).level, 1);
        assert_eq!(at((300., 100.)).hint, None);
        // Room under it: the hint names what's next.
        assert_eq!(at((300., 130.)).hint, Some(Hint::Taller("two")));
        // `LEVEL_PEEK` past level 1: level 2, clipped until 150 tall.
        let peeked = at((300., 100. + LEVEL_PEEK));
        assert_eq!((peeked.level, peeked.full_h), (2, 150.));
        assert_eq!(peeked.hint, None);
        // A level it can't show: no hint for it.
        assert_eq!(at((300., 500.)).level, 2);
        assert_eq!(at((300., 500.)).hint, None);
        // Too narrow: the first level, and a hint to make it wider.
        assert_eq!(at((100., 500.)).level, 0);
        assert_eq!(at((100., 500.)).hint, Some(Hint::Wider));
        // Bigger content: its room and full height scale with it.
        let scaled = fitting((600., 260.), 2., (200., 40.), heights, adds);
        assert_eq!((scaled.level, scaled.full_h), (1, 200.));
        assert_eq!(scaled.hint, Some(Hint::Taller("two")));
    }

    /// The smallest height a 300 wide PR node of `fit` shows `level` from (at 100%).
    fn pr_reaches(fit: &PrFit, level: PrLevel) -> f32 {
        (1..4000)
            .map(|h| h as f32)
            .find(|h| pr_level((300., *h), 1., fit) >= level)
            .unwrap_or(f32::INFINITY)
    }

    #[test]
    fn a_pr_node_shows_more_as_it_grows() {
        let actions = [
            "Update from main",
            "Pull (↓2 from origin)",
            "Ask agent…",
            "Walkthrough",
        ];
        let description = "## Summary\n\nMakes PR nodes richer.\n\n".repeat(4);
        let typical = PrFit {
            title: "Canvas PR node levels: compact by default, richer as resized",
            details: true,
            live: Some(LiveFit {
                line: "Running tests",
                needs_you: false,
            }),
            questions: &[],
            options: None,
            actions: &actions,
            description: &description,
            editable: true,
        };
        let pr = Item::Pr {
            repo: "/r".into(),
            branch: "b".into(),
        };
        // At its default size, its title (two lines of it) and no more.
        assert_eq!(pr_level(pr.size(), 1., &typical), PrLevel::Title);
        let short = PrFit {
            title: "Short",
            ..typical
        };
        assert_eq!(pr_level(pr.size(), 1., &short), PrLevel::Title);
        assert_eq!(pr_level(pr.min_size(), 1., &typical), PrLevel::Compact);
        // Each level from a height of its own, in order.
        let heights = PrLevel::ALL.map(|at| pr_reaches(&typical, at));
        for pair in heights[1..].windows(2) {
            assert!(pair[0] < pair[1], "{heights:?}");
        }
        for (at, h) in PrLevel::ALL.into_iter().zip(heights).skip(1) {
            assert_eq!(pr_level((300., h), 1., &typical), at);
        }
        // Less to show reaches them sooner; a PR not open can't be edited.
        let bare = PrFit {
            live: None,
            actions: &[],
            ..typical
        };
        assert!(pr_reaches(&bare, PrLevel::Full) < heights[5]);
        let closed = PrFit {
            editable: false,
            ..typical
        };
        assert_eq!(pr_reaches(&closed, PrLevel::Full), f32::INFINITY);
        assert_eq!(pr_reaches(&closed, PrLevel::Description), heights[4]);
        // A long description shows a few lines, "Show more" for the rest.
        assert_eq!(
            description_clamp(&description, 300.),
            (DESCRIPTION_LINES, true)
        );
        assert_eq!(description_clamp("One line.", 300.), (1, false));
        // Bigger content needs a bigger node.
        assert_eq!(pr_level((300., heights[5]), 2., &typical), PrLevel::Compact);
        // Its agent asking: its question and answers (with the free answer box) take room, as
        // on an agent's node.
        let asking = PrFit {
            live: Some(LiveFit {
                line: "Which way?",
                needs_you: true,
            }),
            questions: &[("Approach", "Which way should it go?")],
            options: Some(&["Left", "Right"]),
            ..typical
        };
        let permission = PrFit {
            questions: &[],
            options: None,
            ..asking
        };
        let details = |fit: &PrFit| pr_level_heights(fit, 300.)[PrLevel::Details as usize];
        assert!(details(&asking) > details(&permission));
        assert!(details(&permission) > details(&typical));
    }

    /// The smallest height a 240 wide agent node of `fit` shows `level` from (at 100%).
    fn agent_reaches(fit: &AgentFit, level: AgentLevel) -> f32 {
        (1..4000)
            .map(|h| h as f32)
            .find(|h| agent_level((240., *h), 1., fit) >= level)
            .unwrap()
    }

    #[test]
    fn an_agent_node_shows_more_as_it_grows() {
        let summary = "- Added the levels\n- Tested them\n".repeat(4);
        let typical = AgentFit {
            live: Some(LiveFit {
                line: "Adding the tests (2/5 done)",
                needs_you: false,
            }),
            action: Some("Create PR"),
            todo: Some("Adding the tests (2/5 done)"),
            summary: &summary,
            ..AgentFit::default()
        };
        let agent = Item::Agent {
            worktree: "/w".into(),
        };
        // At its default size, the compact card; it can't be smaller.
        assert_eq!(agent.size(), (240., AGENT_COMPACT_H));
        assert_eq!(agent.min_size().1, AGENT_COMPACT_H);
        assert_eq!(agent_level(agent.size(), 1., &typical), AgentLevel::Compact);
        // Each level from a height of its own, in order.
        let heights = AgentLevel::ALL.map(|at| agent_reaches(&typical, at));
        for pair in heights.windows(2) {
            assert!(pair[0] < pair[1], "{heights:?}");
        }
        for (at, h) in AgentLevel::ALL.into_iter().zip(heights).skip(1) {
            assert_eq!(agent_level((240., h), 1., &typical), at);
            let starts = level_starts(&agent_level_heights(&typical, 240.));
            assert_eq!(h, starts[at as usize].ceil());
        }
        // An idle agent with nothing to say reaches them sooner.
        let idle = AgentFit::default();
        assert!(agent_reaches(&idle, AgentLevel::Full) < heights[2]);
        // A question to answer needs room for it, its options and the free answer's box.
        let asking = AgentFit {
            live: Some(LiveFit {
                line: "",
                needs_you: true,
            }),
            questions: &[("Color", "Which color should the dot be?")],
            options: Some(&["Red", "Blue"]),
            ..typical
        };
        let permission = AgentFit {
            questions: &[],
            options: None,
            ..asking
        };
        let live = |fit| agent_level_heights(fit, 240.)[AgentLevel::Live as usize];
        assert!(live(&asking) > live(&permission));
        assert!(live(&permission) > live(&typical));
        // Too narrow, or bigger content: the compact card, however tall.
        assert_eq!(
            agent_level((AGENT_MIN_W - 1., 2000.), 1., &typical),
            AgentLevel::Compact
        );
        assert_eq!(
            agent_level((240., heights[4]), 2., &typical),
            AgentLevel::Compact
        );
    }

    #[test]
    fn a_lead_node_shows_its_header_then_all_of_it() {
        let lead = Item::Lead { task: "t".into() };
        // At its default size, the compact card; it can't be smaller.
        assert_eq!(lead.size(), (260., LEAD_COMPACT_H));
        assert_eq!(lead.min_size().1, LEAD_COMPACT_H);
        assert_eq!(lead_level(lead.size(), 1.), LeadLevel::Compact);
        // Any taller: all of it, whatever it says (its body scrolls).
        assert_eq!(lead_level((260., LEAD_COMPACT_H + 1.), 1.), LeadLevel::Full);
        assert_eq!(lead_level((260., 2000.), 1.), LeadLevel::Full);
        // Too narrow: the compact card however tall, its hint asking for room.
        let narrow = lead_fit((LEAD_MIN_W - 1., 2000.), 1.);
        assert_eq!(
            (narrow.level, narrow.hint),
            (LeadLevel::Compact, Some(Hint::Wider))
        );
        // Bigger content takes more room.
        assert_eq!(
            lead_level((520., LEAD_COMPACT_H * 1.5), 2.),
            LeadLevel::Compact
        );
        assert_eq!(lead_level((520., LEAD_COMPACT_H * 3.), 2.), LeadLevel::Full);
    }

    #[test]
    fn a_lead_says_where_it_is() {
        use LeadStatus::*;
        // A plan waiting for review beats agents started, which beat its Claude running.
        assert_eq!(LeadStatus::of(true, true, true), PlanReady);
        assert_eq!(LeadStatus::of(false, true, true), Watching);
        assert_eq!(LeadStatus::of(false, false, true), Planning);
        assert_eq!(LeadStatus::of(false, false, false), NoPlan);
    }

    #[test]
    fn a_flow_puts_its_lead_between_its_task_and_agents() {
        let mut canvas = Canvas::default();
        let (task, lead) = (
            Item::Task { id: "t".into() },
            Item::Lead { task: "t".into() },
        );
        let agent = Item::Agent {
            worktree: "/w".into(),
        };
        canvas.add(task.clone(), None, Some((0., 0.)), (0., 0.));
        // An agent shown before, hanging from the task.
        canvas.add(agent.clone(), Some(task.clone()), None, (0., 0.));
        canvas.start_flow("t");
        canvas.join_flow("t", lead.clone(), task.clone());
        canvas.join_flow("t", agent.clone(), lead.clone());
        canvas.lay_out(&[]);
        // Ranks left to right: task, lead, agent; the agent hangs from the lead now.
        let x = |item: &Item| canvas.node(item).unwrap().x;
        assert!(x(&task) < x(&lead) && x(&lead) < x(&agent));
        assert_eq!(canvas.node(&lead).unwrap().parent, Some(task.clone()));
        assert_eq!(canvas.node(&agent).unwrap().parent, Some(lead.clone()));
        let frame = canvas.frame("t").unwrap();
        assert!(frame.contains(canvas.node(&lead).unwrap().rect().center()));
        // Hiding the lead leaves its agents, from the task's node again.
        canvas.remove(&lead);
        assert!(!canvas.contains(&lead));
        assert_eq!(canvas.node(&agent).unwrap().parent, Some(task));
    }

    #[test]
    fn trail_nodes_shrink_open_again_and_the_flow_reflows() {
        let mut canvas = Canvas::default();
        let (task, lead) = (
            Item::Task { id: "t".into() },
            Item::Lead { task: "t".into() },
        );
        let agent = Item::Agent {
            worktree: "/w".into(),
        };
        canvas.add(task.clone(), None, Some((0., 0.)), (0., 0.));
        canvas.start_flow("t");
        canvas.join_flow("t", lead.clone(), task.clone());
        canvas.join_flow("t", agent.clone(), lead.clone());
        canvas.lay_out(&[]);
        let x = |canvas: &Canvas, item: &Item| canvas.node(item).unwrap().x;
        let whole = x(&canvas, &agent);
        // Done: the lead shrinks to its header; the agent's rank moves left.
        assert!(canvas.set_trail("t", std::slice::from_ref(&lead)));
        assert!(!canvas.set_trail("t", std::slice::from_ref(&lead)));
        let rect = canvas.node(&lead).unwrap().rect();
        assert_eq!((rect.w, rect.h), (TRAIL_W, TRAIL_H));
        canvas.lay_out(&[]);
        assert_eq!(x(&canvas, &agent), rect.x + TRAIL_W + FLOW_GAP_X);
        assert!(x(&canvas, &agent) < whole);
        // Opened again: whole, and remembered while it's done.
        canvas.open_trail(&lead, true);
        assert!(canvas.trail_opened(&lead));
        assert!(canvas.set_trail("t", std::slice::from_ref(&lead)));
        canvas.lay_out(&[]);
        assert!(!canvas.node(&lead).unwrap().trail);
        assert_eq!(x(&canvas, &agent), whole);
        // No longer done: forgotten, so it shrinks once it's done again.
        canvas.set_trail("t", &[]);
        assert!(!canvas.trail_opened(&lead));
        canvas.set_trail("t", std::slice::from_ref(&lead));
        assert!(canvas.node(&lead).unwrap().trail);
        // Shrunk back by the user.
        canvas.open_trail(&lead, true);
        canvas.open_trail(&lead, false);
        canvas.set_trail("t", std::slice::from_ref(&lead));
        assert!(canvas.node(&lead).unwrap().trail);
        // Taken off and put back: whole, at its own size.
        canvas.remove(&lead);
        canvas.join_flow("t", lead.clone(), task.clone());
        assert_eq!(canvas.node(&lead).unwrap().rect().w, LEAD_DEFAULT_W);
    }

    /// The smallest height a 320 wide repo node of `fit` shows `level` from (at 100%).
    fn repo_reaches(fit: &RepoFit, level: RepoLevel) -> f32 {
        (1..4000)
            .map(|h| h as f32)
            .find(|h| repo_level((320., *h), 1., fit) >= level)
            .unwrap()
    }

    #[test]
    fn a_repo_node_shows_more_as_it_grows() {
        let typical = RepoFit {
            worktrees: 3,
            commits: Some(REPO_COMMITS),
        };
        let repo = Item::Repo {
            path: "/code/plex".into(),
        };
        // At its default size, the compact card; it can't be smaller.
        assert_eq!(repo.size(), (320., REPO_COMPACT_H));
        assert_eq!(repo.min_size().1, REPO_COMPACT_H);
        assert_eq!(repo_level(repo.size(), 1., &typical), RepoLevel::Compact);
        // Each level from a height of its own, in order.
        let heights = RepoLevel::ALL.map(|at| repo_reaches(&typical, at));
        for pair in heights.windows(2) {
            assert!(pair[0] < pair[1], "{heights:?}");
        }
        for (at, h) in RepoLevel::ALL.into_iter().zip(heights).skip(1) {
            assert_eq!(repo_level((320., h), 1., &typical), at);
            assert_eq!(
                h,
                level_starts(&repo_level_heights(&typical))[at as usize].ceil()
            );
        }
        // Fewer worktrees and commits reach them sooner; commits not loaded yet take a line.
        let small = RepoFit {
            worktrees: 1,
            commits: Some(0),
        };
        assert!(repo_reaches(&small, RepoLevel::Full) < heights[2]);
        assert_eq!(
            repo_reaches(&small, RepoLevel::Full),
            repo_reaches(
                &RepoFit {
                    commits: Some(1),
                    ..small
                },
                RepoLevel::Full
            )
        );
        // A plain folder: no worktrees, no commits; anything past its default size is "full".
        let folder = RepoFit::default();
        assert_eq!(repo_reaches(&folder, RepoLevel::Full), REPO_COMPACT_H + 1.);
        // Too narrow, or bigger content: the compact card, however tall.
        assert_eq!(
            repo_level((REPO_MIN_W - 1., 2000.), 1., &typical),
            RepoLevel::Compact
        );
        assert_eq!(
            repo_level((320., heights[3]), 2., &typical),
            RepoLevel::Compact
        );
    }

    #[test]
    fn a_task_node_shows_more_as_it_grows() {
        let summary = "Make the canvas richer.\n".repeat(8);
        let working = LiveFit {
            line: "Running: a long command",
            needs_you: false,
        };
        let agents = [Some(working), None];
        let typical = TaskFit {
            live: Some(working),
            agents: &agents,
            ..fit(2, &summary)
        };
        let level = |w, h| task_level((w, h), 1., &typical);
        assert_eq!(level(300., 112.), TaskLevel::Compact);
        assert_eq!(task("t").size(), (300., 112.));
        // Each level from a height of its own, in order, each from what it needs.
        let heights = [
            TaskLevel::Status,
            TaskLevel::Worktrees,
            TaskLevel::Buttons,
            TaskLevel::Description,
            TaskLevel::Full,
        ]
        .map(|at| (at, reaches(&typical, at)));
        for pair in heights.windows(2) {
            assert!(pair[0].1 < pair[1].1, "{pair:?}");
        }
        for (at, h) in heights {
            assert_eq!(level(300., h), at);
            let starts = level_starts(&task_level_heights(&typical, 300.));
            assert_eq!(h, starts[at as usize].ceil());
        }
        // Too narrow for anything richer, however tall.
        assert_eq!(level(TASK_RICH_MIN_W - 1., 2000.), TaskLevel::Compact);
        assert_eq!(level(TASK_RICH_MIN_W, 2000.), TaskLevel::Full);
    }

    #[test]
    fn a_task_nodes_levels_follow_its_content() {
        let summary = "Make the canvas richer.\n".repeat(8);
        let (small, typical) = (fit(1, ""), fit(2, &summary));
        for level in [TaskLevel::Status, TaskLevel::Worktrees, TaskLevel::Buttons] {
            assert!(
                reaches(&small, level) < reaches(&typical, level),
                "{level:?}"
            );
        }
        // One agent, no summary: its buttons fit well under where a typical task's do.
        assert!(reaches(&small, TaskLevel::Buttons) <= 250.);
        // Idle agents' worktree rows are as tall as their status lines: those right away.
        assert_eq!(
            reaches(&small, TaskLevel::Worktrees),
            reaches(&small, TaskLevel::Status)
        );
        // Nothing to describe: the Task panel's button right after the buttons.
        assert!(reaches(&small, TaskLevel::Full) < reaches(&typical, TaskLevel::Description));
        // Still compact at its default size, however little it has.
        let bare = TaskFit {
            title: "T",
            ..TaskFit::default()
        };
        assert_eq!(task_level((300., 112.), 1., &bare), TaskLevel::Compact);
        assert!(task_level((300., 113.), 1., &bare) > TaskLevel::Compact);

        // A long title takes two lines, a live line one or two more.
        let long_title = "A".repeat(80);
        let titled = TaskFit {
            title: &long_title,
            ..small
        };
        let short = LiveFit {
            line: "Reading",
            needs_you: false,
        };
        let long = LiveFit {
            line: &long_title,
            needs_you: false,
        };
        let h = |fit: &TaskFit| task_level_h(TaskLevel::Compact, fit, 300.);
        assert!(h(&titled) > h(&small));
        let live = |live| TaskFit {
            live: Some(live),
            ..small
        };
        assert!(h(&live(short)) > h(&small));
        assert!(h(&live(long)) > h(&live(short)));
        // Wrapped to two lines at most.
        let longer = "A".repeat(400);
        let longer = LiveFit {
            line: &longer,
            ..long
        };
        assert_eq!(h(&live(longer)), h(&live(long)));

        // A busy agent's live line goes under its worktree's row, beside its status: the Status
        // level from shorter than the Worktrees one; needing you, its answers too.
        let busy = [Some(long)];
        let busy = TaskFit {
            agents: &busy,
            ..small
        };
        assert!(reaches(&busy, TaskLevel::Status) < reaches(&busy, TaskLevel::Worktrees));
        assert!(reaches(&busy, TaskLevel::Worktrees) > reaches(&small, TaskLevel::Worktrees));
        let asking = [Some(LiveFit {
            needs_you: true,
            ..long
        })];
        let asking = TaskFit {
            agents: &asking,
            ..small
        };
        assert!(reaches(&asking, TaskLevel::Worktrees) > reaches(&busy, TaskLevel::Worktrees));

        // Actions wrapping onto a second line on a narrow node.
        let wide = task_level_h(TaskLevel::Buttons, &small, 600.);
        assert!(task_level_h(TaskLevel::Buttons, &small, 300.) > wide);
        // A short summary takes its one line, a long one its clamp and "Show more".
        let short = task_level_h(TaskLevel::Description, &fit(1, "Short."), 300.);
        let long = task_level_h(TaskLevel::Description, &fit(1, &summary), 300.);
        let none = task_level_h(TaskLevel::Description, &small, 300.);
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        assert!(near(short - none, TASK_GAP + TASK_LINE));
        assert!(near(
            long - none,
            TASK_GAP + (SUMMARY_LINES + 1) as f32 * TASK_LINE
        ));
    }

    #[test]
    fn bigger_content_needs_a_bigger_task_node() {
        let typical = fit(2, "");
        let h = reaches(&typical, TaskLevel::Worktrees);
        assert_eq!(task_level((300., h), 1., &typical), TaskLevel::Worktrees);
        assert_eq!(task_level((300., h), 0.5, &typical), TaskLevel::Full);
        assert_eq!(
            task_level((600., h * 2.), 2., &typical),
            TaskLevel::Worktrees
        );
        assert_eq!(task_level((400., h * 2.), 2., &typical), TaskLevel::Compact);
    }

    /// Task "a" at the origin with agents "x" and "y" in its flow.
    fn flow_canvas() -> Canvas {
        let mut canvas = Canvas::default();
        canvas.add(task("a"), None, Some((0., 0.)), (0., 0.));
        canvas.start_flow("a");
        canvas.join_flow("a", agent("x"), task("a"));
        canvas.join_flow("a", agent("y"), task("a"));
        canvas.lay_out(&[]);
        canvas
    }

    fn place(canvas: &Canvas, item: &Item) -> (f32, f32) {
        let node = canvas.node(item).unwrap();
        (node.x, node.y)
    }

    #[test]
    fn a_flows_ranks_go_left_to_right_each_a_column_on_the_first_ones_middle() {
        let ranks = [
            Rank {
                sizes: vec![(300., 112.)],
                ports: false,
            },
            Rank {
                sizes: vec![(240., 40.), (200., 60.)],
                ports: true,
            },
            Rank {
                sizes: vec![(300., 92.)],
                ports: false,
            },
        ];
        let places = flow_layout((10., 20.), &ranks);
        assert_eq!(places[0], [(10., 20.)]);
        // The column 40 + 44 + 60 tall, on the task's middle (76).
        let top = 76. - 144. / 2.;
        let x = 10. + 300. + FLOW_GAP_X;
        assert_eq!(places[1], [(x, top), (x, top + 40. + FLOW_GAP_Y)]);
        // More room after a rank showing ports, from its widest node.
        assert_eq!(places[2], [(x + 240. + FLOW_PORTS_GAP_X, 76. - 46.)]);
        assert!(flow_layout((0., 0.), &[]).is_empty());
    }

    #[test]
    fn a_flows_nodes_are_laid_out_from_its_task_inside_its_frame() {
        let canvas = flow_canvas();
        let (w, h) = agent("x").size();
        let x = 300. + FLOW_GAP_X;
        let top = 56. - (2. * h + FLOW_GAP_Y) / 2.;
        assert_eq!(place(&canvas, &task("a")), (0., 0.));
        assert_eq!(place(&canvas, &agent("x")), (x, top));
        assert_eq!(place(&canvas, &agent("y")), (x, top + h + FLOW_GAP_Y));
        let frame = canvas.frame("a").unwrap();
        assert_eq!(frame.x, -FRAME_PAD);
        assert_eq!(frame.y, top - FRAME_PAD - FRAME_LABEL_H);
        assert_eq!(frame.x + frame.w, x + w + FRAME_PAD);
        assert_eq!(canvas.flow_of(&agent("y")), Some("a"));
        assert_eq!(canvas.flow_of(&task("a")), Some("a"));
        assert!(canvas.frame("b").is_none());
        // A drag of one of its nodes moves it whole.
        assert_eq!(
            canvas.with_flows(&[agent("x")]),
            [agent("x"), task("a"), agent("y")]
        );
    }

    #[test]
    fn a_frame_pushes_groups_out_of_its_way_and_they_push_the_next_on() {
        let mut canvas = flow_canvas();
        let frame = canvas.frame("a").unwrap();
        let right = frame.x + frame.w;
        // A repo node in the frame's way, a panel just right of where it'll go, a stack under
        // the frame and a node well out of the way.
        let repo = Item::Repo {
            path: PathBuf::from("/repo"),
        };
        canvas.add(repo.clone(), None, Some((350., -45.)), (0., 0.));
        canvas.add(
            Item::Panel { id: 1 },
            None,
            Some((right + 40., -100.)),
            (0., 0.),
        );
        canvas.nodes.last_mut().unwrap().size = Some((200., 80.));
        // Under the repo node, as pushed: they don't run into each other.
        canvas.add(pr("p1"), None, Some((100., 130.)), (0., 0.));
        canvas.stack_up(&[pr("p1"), pr("p2")]);
        canvas.add(Item::Panel { id: 2 }, None, Some((0., 2000.)), (0., 0.));
        let p2 = place(&canvas, &pr("p2"));
        canvas.lay_out(&[]);

        assert_eq!(place(&canvas, &repo), (right + PUSH_GAP, -45.));
        // Pushed on by the repo node: right of it.
        let repo_right = right + PUSH_GAP + repo.size().0;
        assert_eq!(
            place(&canvas, &Item::Panel { id: 1 }),
            (repo_right + PUSH_GAP, -100.)
        );
        // The stack as a whole.
        let dx = right + PUSH_GAP - 100.;
        assert_eq!(place(&canvas, &pr("p1")), (100. + dx, 130.));
        assert_eq!(place(&canvas, &pr("p2")), (p2.0 + dx, p2.1));
        assert_eq!(place(&canvas, &Item::Panel { id: 2 }), (0., 2000.));
        // The flow's own nodes stay.
        assert_eq!(place(&canvas, &task("a")), (0., 0.));
    }

    #[test]
    fn a_panel_opened_from_a_flows_node_joins_its_flow() {
        let mut canvas = flow_canvas();
        let claude = Item::Panel { id: 1 };
        let notes = Item::Panel { id: 2 };
        let loose = Item::Panel { id: 3 };
        canvas.add_next_to(claude.clone(), agent("x"));
        canvas.add_next_to(notes.clone(), claude.clone());
        canvas.add(loose.clone(), None, Some((350., 0.)), (0., 0.));
        canvas.lay_out(&[]);
        assert_eq!(canvas.flow_of(&claude), Some("a"));
        assert_eq!(canvas.flow_of(&notes), Some("a"));
        assert_eq!(canvas.flow_of(&loose), None);
        // Laid out right of the agents, inside the frame; the loose one pushed out of it.
        let frame = canvas.frame("a").unwrap();
        let agents_right = place(&canvas, &agent("x")).0 + agent("x").size().0;
        assert_eq!(place(&canvas, &claude).0, agents_right + FLOW_GAP_X);
        assert!(place(&canvas, &notes).0 > place(&canvas, &claude).0);
        assert!(place(&canvas, &notes).0 < frame.x + frame.w);
        assert_eq!(place(&canvas, &loose).0, frame.x + frame.w + PUSH_GAP);
        // A drag of the agent moves them along with the flow.
        assert!(canvas.with_flows(&[agent("x")]).contains(&notes));
    }

    #[test]
    fn a_frame_pushes_another_flow_whole() {
        let mut canvas = flow_canvas();
        canvas.add(task("b"), None, Some((200., 40.)), (0., 0.));
        canvas.start_flow("b");
        canvas.join_flow("b", agent("z"), task("b"));
        canvas.lay_out(&[]);
        let a = canvas.frame("a").unwrap();
        let b = canvas.frame("b").unwrap();
        assert_eq!(b.x, a.x + a.w + PUSH_GAP);
        // Its agent still laid out from its task.
        let (bx, by) = place(&canvas, &task("b"));
        assert_eq!(place(&canvas, &agent("z")).0, bx + 300. + FLOW_GAP_X);
        assert_eq!(by, 40.);
    }

    #[test]
    fn a_node_or_flow_dropped_in_a_frame_is_pushed_back_out() {
        let mut canvas = flow_canvas();
        let repo = Item::Repo {
            path: PathBuf::from("/repo"),
        };
        canvas.add(repo.clone(), None, Some((0., 900.)), (0., 0.));
        canvas.lay_out(&[]);
        assert_eq!(place(&canvas, &repo), (0., 900.));
        canvas.move_to(&repo, 50., 10.);
        canvas.lay_out(std::slice::from_ref(&repo));
        let a = canvas.frame("a").unwrap();
        assert_eq!(place(&canvas, &repo), (a.x + a.w + PUSH_GAP, 10.));

        // A flow dropped on another (oldest first) is the one pushed.
        canvas.add(task("b"), None, Some((0., 1500.)), (0., 0.));
        canvas.start_flow("b");
        canvas.lay_out(&[]);
        let members = canvas.with_flows(&[task("b")]);
        canvas.move_by(&members, 0., -1500.);
        // A frame dropped onto another goes last: the other pushes it out.
        canvas.lay_out(&[task("b")]);
        assert_eq!(place(&canvas, &task("a")), (0., 0.));
        assert!(canvas.frame("b").unwrap().x > a.x + a.w);
        assert_eq!(canvas.flows.last().unwrap().task, "b");
    }

    #[test]
    fn pushed_places_stay_when_the_frame_shrinks() {
        let mut canvas = flow_canvas();
        let repo = Item::Repo {
            path: PathBuf::from("/repo"),
        };
        canvas.add(repo.clone(), None, Some((350., 0.)), (0., 0.));
        canvas.lay_out(&[]);
        let pushed = place(&canvas, &repo);
        canvas.remove(&agent("x"));
        canvas.remove(&agent("y"));
        canvas.lay_out(&[]);
        assert_eq!(canvas.flow("a").unwrap().items, []);
        assert!(canvas.frame("a").unwrap().w < 400.);
        assert_eq!(place(&canvas, &repo), pushed);
        // Its task node gone, the flow is.
        canvas.remove(&task("a"));
        assert!(canvas.flows.is_empty());
    }

    #[test]
    fn a_preview_says_where_ghosts_would_go_without_changing_the_canvas() {
        let mut canvas = flow_canvas();
        let repo = Item::Repo {
            path: PathBuf::from("/repo"),
        };
        let a = canvas.frame("a").unwrap();
        canvas.add(
            repo.clone(),
            None,
            Some((a.x + a.w + PUSH_GAP, 0.)),
            (0., 0.),
        );
        canvas.lay_out(&[]);
        let before = canvas.clone();
        let ghost = (pr("ghost"), (300., 92.));
        let preview = canvas.preview("a", Vec::new(), std::slice::from_ref(&ghost));
        assert_eq!(canvas, before);
        // In its own rank, right of the agents, on the task's middle.
        let x = 300. + FLOW_GAP_X + agent("x").size().0 + FLOW_GAP_X;
        assert_eq!(preview.ghosts, [(x, 56. - 46.)]);
        // The repo node, now in the grown frame's way.
        let (moved, (rx, ry)) = &preview.moved[0];
        assert_eq!(moved, &repo);
        assert_eq!((*rx, *ry), (x + 300. + FRAME_PAD + PUSH_GAP, 0.));
        assert_eq!(preview.moved.len(), 1);
    }

    #[test]
    fn a_preview_for_a_task_without_a_flow_leaves_room_for_its_ports() {
        // Started before it had a flow: its node waits with 4 ports, nothing synced them.
        let mut canvas = Canvas::default();
        canvas.add(task("a"), None, Some((0., 0.)), (0., 0.));
        let ghost = (agent("g"), agent("g").size());
        let ports = vec![(task("a"), 4)];
        let preview = canvas.preview("a", ports, std::slice::from_ref(&ghost));
        let rect = canvas.node(&task("a")).unwrap().rect();
        let column = ports_rect(rect, 4);
        // Right of the ports, not under them.
        assert!(preview.ghosts[0].0 > column.x + column.w);
        assert!(canvas.flows.is_empty());
    }

    #[test]
    fn a_waiting_nodes_rank_leaves_room_for_its_ports_and_its_frame_takes_them_in() {
        let mut canvas = flow_canvas();
        canvas.join_flow("a", pr("p"), agent("x"));
        canvas.lay_out(&[]);
        let agents_right = place(&canvas, &agent("x")).0 + agent("x").size().0;
        assert_eq!(place(&canvas, &pr("p")).0, agents_right + FLOW_GAP_X);

        // Agent y waits on the user with 3 ports: more room after its rank, the frame around
        // them too.
        assert!(canvas.set_ports("a", vec![(agent("y"), 3)]));
        assert!(!canvas.set_ports("a", vec![(agent("y"), 3)]));
        canvas.lay_out(&[]);
        assert_eq!(place(&canvas, &pr("p")).0, agents_right + FLOW_PORTS_GAP_X);
        // The ports fit in that room.
        let y = canvas.node(&agent("y")).unwrap().rect();
        let ports = ports_rect(y, 3);
        assert_eq!(ports.x, y.x + y.w + PORTS_OFF_X);
        assert!(ports.x + ports.w < place(&canvas, &pr("p")).0);
        let frame = canvas.frame("a").unwrap();
        assert!(frame.y + frame.h >= ports.y + ports.h + FRAME_PAD);
        // Not saved: worked out again as it's drawn.
        let json = serde_json::to_string(&canvas).unwrap();
        let loaded: Canvas = serde_json::from_str(&json).unwrap();
        assert!(loaded.flow("a").unwrap().ports.is_empty());
        assert!(!canvas.set_ports("b", Vec::new()));
    }

    #[test]
    fn two_waiting_nodes_in_one_rank_each_get_room_for_their_ports() {
        let mut canvas = flow_canvas();
        canvas.join_flow("a", pr("p"), agent("x"));
        // Both agents wait, with tall columns of ports: 5 ports are taller than an agent node.
        let ports = vec![(agent("x"), 5), (agent("y"), 5)];
        assert!(canvas.set_ports("a", ports.clone()));
        canvas.lay_out(&[]);
        let column =
            |canvas: &Canvas, item: &Item| ports_rect(canvas.node(item).unwrap().rect(), 5);
        let (x, y) = (column(&canvas, &agent("x")), column(&canvas, &agent("y")));
        assert!(x.h > agent("x").size().1);
        // One under the other, each column clear of the other's and of the next node down.
        assert!(!overlaps(&x, &y), "{x:?} {y:?}");
        let y_node = canvas.node(&agent("y")).unwrap().rect();
        assert!(!overlaps(&x, &y_node));
        // The PR's rank right of both columns.
        let p = canvas.node(&pr("p")).unwrap().rect();
        assert!(!overlaps(&x, &p) && !overlaps(&y, &p));
        assert!(p.x > x.x + x.w && p.x > y.x + y.w);
        // The frame takes both columns in.
        let frame = canvas.frame("a").unwrap();
        for rect in [x, y] {
            assert!(frame.x <= rect.x && rect.x + rect.w <= frame.x + frame.w);
            assert!(frame.y <= rect.y && rect.y + rect.h <= frame.y + frame.h);
        }

        // A waiting node put by hand: its ports go with it, the frame around them still.
        canvas.move_to(&agent("y"), 1400., 900.);
        canvas.place_by_hand(&[agent("y")], &[]);
        canvas.lay_out(&[]);
        let y = column(&canvas, &agent("y"));
        assert_eq!(
            (y.x, y.y),
            (1400. + agent("y").size().0 + PORTS_OFF_X, 900.)
        );
        let frame = canvas.frame("a").unwrap();
        assert!(y.x + y.w <= frame.x + frame.w && y.y + y.h <= frame.y + frame.h);
    }

    #[test]
    fn flows_are_saved_and_a_canvas_without_them_loads() {
        let canvas = flow_canvas();
        let json = serde_json::to_string(&canvas).unwrap();
        let back: Canvas = serde_json::from_str(&json).unwrap();
        assert_eq!(back.flows, canvas.flows);
        let old: Canvas = serde_json::from_str(r#"{"nodes":[]}"#).unwrap();
        assert!(old.flows.is_empty());
        // Where its nodes were put by hand too; a flow saved before that loads without.
        let mut placed = flow_canvas();
        placed.move_to(&agent("x"), 900., 500.);
        placed.place_by_hand(&[agent("x")], &[]);
        let json = serde_json::to_string(&placed).unwrap();
        let back: Canvas = serde_json::from_str(&json).unwrap();
        assert_eq!(back.flow("a").unwrap().placed, [(agent("x"), (900., 500.))]);
        let old: Flow = serde_json::from_str(r#"{"task":"a","items":[]}"#).unwrap();
        assert!(old.placed.is_empty());
    }

    #[test]
    fn a_node_put_by_hand_stays_moves_with_its_flow_and_reset_lays_it_out_again() {
        let mut canvas = flow_canvas();
        let slot = place(&canvas, &agent("x"));
        canvas.move_to(&agent("x"), 900., 500.);
        canvas.place_by_hand(&[agent("x")], &[]);
        assert!(canvas.placed_by_hand("a"));
        canvas.lay_out(std::slice::from_ref(&agent("x")));
        assert_eq!(place(&canvas, &agent("x")), (900., 500.));
        assert_eq!(canvas.flow_of(&agent("x")), Some("a"));

        // The whole flow dragged (by its frame's label): it keeps its place in it.
        let flow = canvas.with_flows(&[task("a")]);
        canvas.move_by(&flow, 100., 50.);
        canvas.lay_out(&[task("a")]);
        assert_eq!(place(&canvas, &agent("x")), (1000., 550.));
        // Its task node dragged alone: only it moves, the rest of the flow stays, also once
        // laid out; the frame wraps them where they are.
        let others: Vec<(Item, (f32, f32))> = (canvas.flow_members(canvas.flow("a").unwrap()))
            .into_iter()
            .filter(|item| *item != task("a"))
            .map(|item| (item.clone(), place(&canvas, &item)))
            .collect();
        let before = canvas.spots();
        canvas.move_to(&task("a"), -600., 800.);
        canvas.place_by_hand(&[task("a")], &before);
        canvas.lay_out(&[task("a")]);
        assert_eq!(place(&canvas, &task("a")), (-600., 800.));
        for (item, at) in &others {
            assert_eq!(place(&canvas, item), *at);
        }
        let frame = canvas.frame("a").unwrap();
        assert_eq!(frame.x, -600. - FRAME_PAD);
        assert!(frame.y + frame.h >= 800. + task("a").size().1);
        // The whole flow dragged again: the task node keeps its place in it too.
        let flow = canvas.with_flows(&[task("a")]);
        canvas.move_by(&flow, 10., 20.);
        canvas.lay_out(&[task("a")]);
        assert_eq!(place(&canvas, &task("a")), (-590., 820.));
        assert_eq!(place(&canvas, &agent("x")), (1010., 570.));

        canvas.reset_flow_layout("a");
        assert!(!canvas.placed_by_hand("a"));
        canvas.lay_out(&[]);
        // Laid out again from the task node, where it is.
        assert_eq!(place(&canvas, &task("a")), (-590., 820.));
        assert_eq!(place(&canvas, &agent("x")), (slot.0 - 590., slot.1 + 820.));
    }

    #[test]
    fn a_node_dragged_out_of_its_frame_stays_in_its_flow_the_frame_growing() {
        let mut canvas = flow_canvas();
        let (w, h) = agent("x").size();
        canvas.move_to(&agent("x"), 2000., -400.);
        canvas.place_by_hand(&[agent("x")], &[]);
        canvas.lay_out(std::slice::from_ref(&agent("x")));
        // Not pushed out of its own frame: the frame takes it in.
        assert_eq!(place(&canvas, &agent("x")), (2000., -400.));
        assert_eq!(canvas.flow_of(&agent("x")), Some("a"));
        let frame = canvas.frame("a").unwrap();
        assert_eq!(frame.x + frame.w, 2000. + w + FRAME_PAD);
        assert_eq!(frame.y, -400. - FRAME_PAD - FRAME_LABEL_H);
        assert!(frame.y + frame.h >= -400. + h);
        // The task node put by hand where it is: its offset from the flow's origin, none.
        canvas.place_by_hand(&[task("a")], &[]);
        assert_eq!(canvas.flow("a").unwrap().task_offset(), (0., 0.));
        assert_eq!(canvas.flow("a").unwrap().placed.len(), 2);
        // Taken off, it's forgotten.
        canvas.remove(&agent("x"));
        assert_eq!(canvas.flow("a").unwrap().placed.len(), 1);
    }

    #[test]
    fn nodes_laid_out_go_past_one_put_by_hand_in_their_way() {
        let mut canvas = flow_canvas();
        let (_, h) = agent("x").size();
        // Agent x put where y goes: y goes under it.
        let y_slot = place(&canvas, &agent("y"));
        canvas.move_to(&agent("x"), y_slot.0, y_slot.1);
        canvas.place_by_hand(&[agent("x")], &[]);
        canvas.lay_out(&[]);
        assert_eq!(place(&canvas, &agent("x")), y_slot);
        assert_eq!(
            place(&canvas, &agent("y")),
            (y_slot.0, y_slot.1 + h + FLOW_GAP_Y)
        );
    }

    #[test]
    fn compacting_stacks_task_areas_in_the_task_lists_order_then_the_other_nodes() {
        let mut canvas = Canvas::default();
        for (id, at, agents) in [("a", (0., 0.), ["x", "y"]), ("b", (2000., 0.), ["v", "w"])] {
            canvas.add(task(id), None, Some(at), (0., 0.));
            canvas.start_flow(id);
            for name in agents {
                canvas.join_flow(id, agent(name), task(id));
            }
        }
        canvas.add(agent("loose"), None, Some((900., -300.)), (0., 0.));
        canvas.lay_out(&[]);
        let items: Vec<Item> = canvas.nodes.iter().map(|node| node.item.clone()).collect();
        let at = (items.iter())
            .map(|item| place(&canvas, item))
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
            .unwrap();
        canvas.compact(&items, &[], &["b".to_string(), "a".to_string()]);
        let (b, a) = (canvas.frame("b").unwrap(), canvas.frame("a").unwrap());
        // b first, as the task list has it, each area from the left, one under the other.
        assert_eq!((b.x, b.y), at);
        assert_eq!(a.x, at.0);
        assert_eq!(a.y, b.y + b.h + COMPACT_GAP);
        // The node of no area in a row of its own under them.
        assert_eq!(
            place(&canvas, &agent("loose")),
            (at.0, a.y + a.h + COMPACT_GAP)
        );
        // Laid out again, the areas stay compacted where they are.
        canvas.lay_out(&[]);
        assert_eq!(canvas.frame("a").unwrap(), a);
        assert_eq!(canvas.frame("b").unwrap(), b);
    }

    #[test]
    fn compacted_or_aligned_flow_nodes_stay_put() {
        let mut canvas = flow_canvas();
        canvas.move_to(&agent("y"), 1200., 900.);
        canvas.arrange(&[agent("x"), agent("y")], Arrange::Left, &HashMap::new());
        let aligned = (place(&canvas, &agent("x")), place(&canvas, &agent("y")));
        canvas.lay_out(&[]);
        assert_eq!(
            (place(&canvas, &agent("x")), place(&canvas, &agent("y"))),
            aligned
        );
        assert_eq!(aligned.0.0, aligned.1.0);
        assert_eq!(canvas.flow("a").unwrap().placed.len(), 2);
        let mut compacted = flow_canvas();
        compacted.move_to(&agent("y"), 1200., 900.);
        compacted.compact(&[agent("y")], &[], &[]);
        compacted.lay_out(&[]);
        assert_eq!(place(&compacted, &agent("y")), (1200., 900.));
    }
}
