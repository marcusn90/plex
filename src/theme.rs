//! App colors: the `Theme` global every view reads when it renders, the list the settings panel
//! edits, and reading / writing the user's changes in `settings.json`. No views.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui::{App, AppContext, Context, Entity, EventEmitter, Global};
use serde::{Deserialize, Serialize};

use crate::state::{self, JsonFile, SaveFailed, Saved};

/// Every color in the UI, as `0xrrggbb` for gpui's `rgb(..)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Theme {
    pub text: u32,
    pub text_bright: u32,
    pub text_muted: u32,
    pub background: u32,
    pub header: u32,
    pub border: u32,
    pub hover: u32,
    pub selection: u32,
    pub text_selection: u32,
    pub accent: u32,
    pub accent_hover: u32,
    pub button: u32,
    pub button_hover: u32,
    pub danger: u32,
    pub danger_hover: u32,
    pub error: u32,
    pub warning: u32,
    pub tab_active: u32,
    pub sidebar_active: u32,
    pub sidebar_hover: u32,
    pub sidebar_group: u32,
    pub diff_added_text: u32,
    pub diff_added_bg: u32,
    pub diff_removed_text: u32,
    pub diff_removed_bg: u32,
    pub diff_hunk: u32,
    pub diff_file_header: u32,
    pub diff_file_header_hover: u32,
    pub diff_line_hover: u32,
    pub diff_match: u32,
    pub diff_comment: u32,
    pub agent_working: u32,
    pub agent_permission: u32,
    pub agent_done: u32,
    pub notification_dot: u32,
    pub pr_open: u32,
    pub pr_draft: u32,
    pub pr_merged: u32,
    pub pr_closed: u32,
    pub terminal_cursor: u32,
    pub markdown_heading: u32,
    pub markdown_link: u32,
    pub markdown_code_bg: u32,
    pub canvas_dot: u32,
    pub canvas_dependency: u32,
    pub canvas_marquee: u32,
    pub canvas_frame: u32,
    pub canvas_frame_focused: u32,
    pub canvas_frame_label: u32,
    pub canvas_frame_label_hover: u32,
    pub canvas_task: u32,
    pub canvas_lead: u32,
    pub canvas_agent: u32,
    pub canvas_pr: u32,
    pub canvas_repo: u32,
    pub canvas_panel: u32,
    pub canvas_claude: u32,
    pub canvas_claude_deck: u32,
    pub canvas_claude_bubble: u32,
    pub canvas_port: u32,
    pub canvas_port_ghost: u32,
    // Picked per worktree by `worktree_color`, so its panels are told apart at a glance.
    pub worktree: [u32; 6],
    // Black, red, green, yellow, blue, magenta, cyan, white, then the bright variants.
    pub ansi: [u32; 16],
}

impl Global for Theme {}

impl Default for Theme {
    fn default() -> Self {
        Self {
            text: 0xd4d4d4,
            text_bright: 0xffffff,
            text_muted: 0x8c8c8c,
            background: 0x1e1e1e,
            header: 0x252526,
            border: 0x333333,
            hover: 0x2a2d2e,
            selection: 0x264f78,
            text_selection: 0x264f78,
            accent: 0x3794ff,
            accent_hover: 0x75beff,
            button: 0x0e639c,
            button_hover: 0x1177bb,
            danger: 0x8b2a2a,
            danger_hover: 0xa83232,
            error: 0xf14c4c,
            warning: 0xcca700,
            tab_active: 0x37373c,
            sidebar_active: 0x37373c,
            sidebar_hover: 0x45454b,
            sidebar_group: 0x55555c,
            diff_added_text: 0x89d185,
            diff_added_bg: 0x23361f,
            diff_removed_text: 0xf48771,
            diff_removed_bg: 0x3d2222,
            diff_hunk: 0x4fc1ff,
            diff_file_header: 0x2d2d30,
            diff_file_header_hover: 0x3a3a3e,
            diff_line_hover: 0xffffff,
            diff_match: 0x8a6d00,
            diff_comment: 0x252b33,
            agent_working: 0x3b8eea,
            agent_permission: 0xe5a50a,
            agent_done: 0x23d18b,
            notification_dot: 0xf14c4c,
            // GitHub's own PR state colors.
            pr_open: 0x3fb950,
            pr_draft: 0x9198a1,
            pr_merged: 0xab7df8,
            pr_closed: 0xf85149,
            terminal_cursor: 0xaeafad,
            markdown_heading: 0x569cd6,
            markdown_link: 0x4daafc,
            markdown_code_bg: 0x2b2b2b,
            canvas_dot: 0x3a3d44,
            canvas_dependency: 0xb48ead,
            canvas_marquee: 0x3794ff,
            canvas_frame: 0x4a4f5a,
            canvas_frame_focused: 0x7d8594,
            canvas_frame_label: 0x8b919c,
            canvas_frame_label_hover: 0x2c313a,
            // Each node kind's own color on the canvas: its top strip, border and wash.
            canvas_task: 0xa78bfa,
            canvas_lead: 0x818cf8,
            canvas_agent: 0x22d3ee,
            canvas_pr: 0x4ade80,
            canvas_repo: 0xfb923c,
            canvas_panel: 0x94a3b8,
            canvas_claude: 0xd97757,
            canvas_claude_deck: 0x2a2c31,
            canvas_claude_bubble: 0x262a33,
            canvas_port: 0x2d2e33,
            canvas_port_ghost: 0x8a8a8a,
            // Away from the agent status blue / amber / green and the canvas node kinds' violet /
            // cyan / green / orange, so they don't read as a status or a kind (a test checks it):
            // fuchsia, pink, rose, yellow, lime, leaf.
            worktree: [0xe879f9, 0xf472b6, 0xfb7185, 0xd9e84a, 0xa3e635, 0x74e05a],
            ansi: [
                0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5,
                0x666666, 0xf14c4c, 0x23d18b, 0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xffffff,
            ],
        }
    }
}

impl Theme {
    /// The light preset: dark text on white. Buttons and diff backgrounds are pale, since text
    /// drawn on them is the (dark) `text` / `text_bright` color.
    pub fn light() -> Self {
        Self {
            text: 0x333333,
            text_bright: 0x000000,
            text_muted: 0x6e6e6e,
            background: 0xffffff,
            header: 0xf3f3f3,
            border: 0xd4d4d4,
            hover: 0xe8e8e8,
            selection: 0xadd6ff,
            text_selection: 0xadd6ff,
            accent: 0x005fb8,
            accent_hover: 0x0078d4,
            button: 0xc5dcf5,
            button_hover: 0xa9cbf0,
            danger: 0xf2c0c0,
            danger_hover: 0xe8a3a3,
            error: 0xd32f2f,
            warning: 0x9a6700,
            tab_active: 0xdcdcdc,
            sidebar_active: 0xdcdcdc,
            sidebar_hover: 0xcccccc,
            sidebar_group: 0xbbbbbb,
            diff_added_text: 0x1a7f37,
            diff_added_bg: 0xdafbe1,
            diff_removed_text: 0xcf222e,
            diff_removed_bg: 0xffebe9,
            diff_hunk: 0x0550ae,
            diff_file_header: 0xeaeaea,
            diff_file_header_hover: 0xdedede,
            diff_line_hover: 0x000000,
            diff_match: 0xffe58a,
            diff_comment: 0xeef3fa,
            agent_working: 0x0969da,
            agent_permission: 0xbf8700,
            agent_done: 0x1a7f37,
            notification_dot: 0xcf222e,
            pr_open: 0x1a7f37,
            pr_draft: 0x59636e,
            pr_merged: 0x8250df,
            pr_closed: 0xcf222e,
            terminal_cursor: 0x333333,
            markdown_heading: 0x0451a5,
            markdown_link: 0x006ab1,
            markdown_code_bg: 0xf2f2f2,
            canvas_dot: 0xd0d3d9,
            canvas_dependency: 0x8c5a99,
            canvas_marquee: 0x005fb8,
            canvas_frame: 0xc3c7ce,
            canvas_frame_focused: 0x8a909a,
            canvas_frame_label: 0x6b7280,
            canvas_frame_label_hover: 0xe5e7eb,
            canvas_task: 0x7c3aed,
            canvas_lead: 0x4f46e5,
            canvas_agent: 0x0891b2,
            canvas_pr: 0x16a34a,
            canvas_repo: 0xea580c,
            canvas_panel: 0x64748b,
            canvas_claude: 0xc2410c,
            canvas_claude_deck: 0xe5e7eb,
            canvas_claude_bubble: 0xeef2f8,
            canvas_port: 0xf3f4f6,
            canvas_port_ghost: 0x9ca3af,
            worktree: [0xa21caf, 0xbe185d, 0xe11d48, 0x7a8a00, 0x4d7c0f, 0x3a8a12],
            ansi: [
                0x000000, 0xcd3131, 0x107c10, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555,
                0x666666, 0xcd3131, 0x14ce14, 0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
            ],
        }
    }

    /// The current theme; the default one before `init` set it (e.g. in tests that skip it).
    pub fn get(cx: &App) -> Theme {
        cx.try_global::<Theme>().copied().unwrap_or_default()
    }

    /// The color of the worktree at `path`: one of `worktree`, picked by a hash of the path so
    /// a worktree keeps its color across launches.
    pub fn worktree_color(&self, path: &Path) -> u32 {
        self.worktree[worktree_slot(path, self.worktree.len())]
    }

    /// The color of the worktree at `path` among the worktrees at `all` shown with it: each
    /// takes its `worktree_color` unless one before it (in path order) did, then the next free
    /// one, so they all differ while the palette lasts.
    pub fn worktree_color_among(&self, path: &Path, all: &[PathBuf]) -> u32 {
        let mut sorted: Vec<&Path> = all.iter().map(PathBuf::as_path).collect();
        sorted.sort();
        sorted.dedup();
        let n = self.worktree.len();
        let mut taken = vec![false; n];
        for other in sorted {
            // Palette used up: a new round, repeating colors as little as possible.
            if taken.iter().all(|taken| *taken) {
                taken.fill(false);
            }
            let start = worktree_slot(other, n);
            let slot = (0..n)
                .map(|k| (start + k) % n)
                .find(|slot| !taken[*slot])
                .unwrap_or(start);
            if other == path {
                return self.worktree[slot];
            }
            taken[slot] = true;
        }
        self.worktree_color(path)
    }
}

/// Index among `n` palette colors a hash of `path` picks.
fn worktree_slot(path: &Path, n: usize) -> usize {
    // FNV-1a: std's hasher is seeded randomly per process, which would change the pick.
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in path.as_os_str().as_encoded_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    (hash % n as u64) as usize
}

/// One editable color: its key in `settings.json`, how the settings panel names and explains
/// it, and which field holds it.
pub struct Color {
    pub key: &'static str,
    pub section: &'static str,
    pub name: &'static str,
    // Where it shows, so a change can be found in the UI.
    pub used: &'static str,
    pub field: fn(&mut Theme) -> &mut u32,
}

impl Color {
    pub fn value(&self, theme: &Theme) -> u32 {
        let mut theme = *theme;
        *(self.field)(&mut theme)
    }
}

const GENERAL: &str = "General";
const SIDEBAR: &str = "Sidebar";
const DIFF: &str = "Diff";
const AGENT: &str = "Claude Code status";
const TERMINAL: &str = "Terminal";
const WORKTREE: &str = "Worktrees";
const MARKDOWN: &str = "Markdown preview";
const PR: &str = "Pull requests";

/// Every color, in the order the settings panel lists them.
pub const COLORS: &[Color] = &[
    Color {
        key: "text",
        section: GENERAL,
        name: "Text",
        used: "Main text in panels, menus and tooltips; title bar buttons; text and icons on hover",
        field: |t| &mut t.text,
    },
    Color {
        key: "text_bright",
        section: GENERAL,
        name: "Bright text",
        used: "Focused panel's title and buttons, active workspace and panel in the sidebar, a dragged panel's label",
        field: |t| &mut t.text_bright,
    },
    Color {
        key: "text_muted",
        section: GENERAL,
        name: "Muted text",
        used: "Other panels' titles, line numbers, hints, shortcuts, most icon buttons",
        field: |t| &mut t.text_muted,
    },
    Color {
        key: "background",
        section: GENERAL,
        name: "Background",
        used: "Window, terminals, diffs, file previews, code review, text boxes",
        field: |t| &mut t.background,
    },
    Color {
        key: "header",
        section: GENERAL,
        name: "Header",
        used: "Panel title bars, menus, command palette, status bar popup, review cards, the task panel's plan cards, tooltips, file preview send button",
        field: |t| &mut t.header,
    },
    Color {
        key: "border",
        section: GENERAL,
        name: "Border",
        used: "Borders and dividers; behind a hovered icon button",
        field: |t| &mut t.border,
    },
    Color {
        key: "hover",
        section: GENERAL,
        name: "Hover",
        used: "Hovered rows in the code review and settings; a terminal while a file is dragged over it; a hovered tab",
        field: |t| &mut t.hover,
    },
    Color {
        key: "selection",
        section: GENERAL,
        name: "Selection",
        used: "Selected text in terminals and text boxes, selected diff lines, linked and selected lines in a file preview",
        field: |t| &mut t.selection,
    },
    Color {
        key: "text_selection",
        section: GENERAL,
        name: "Text selection",
        used: "Selected text in canvas nodes (agent, task, lead, PR, repo and Claude nodes) and rendered Markdown",
        field: |t| &mut t.text_selection,
    },
    Color {
        key: "accent",
        section: GENERAL,
        name: "Accent",
        used: "Links in terminals, comment markers in the diff and code review, the review text box being typed in, info messages, the task panel's \"add files…\" and its drop zone while files are dragged over, a proposed task's dot and the sidebar's \"N proposed\"",
        field: |t| &mut t.accent,
    },
    Color {
        key: "accent_hover",
        section: GENERAL,
        name: "Accent hover",
        used: "Hovered link in a terminal",
        field: |t| &mut t.accent_hover,
    },
    Color {
        key: "button",
        section: GENERAL,
        name: "Button",
        used: "Buttons, hovered menu items, palette selection, \"New worktree\" box, where a dragged panel will land (also a tab it's dragged onto), the box renaming a tab",
        field: |t| &mut t.button,
    },
    Color {
        key: "button_hover",
        section: GENERAL,
        name: "Button hover",
        used: "Hovered button in the code review and the task panel",
        field: |t| &mut t.button_hover,
    },
    Color {
        key: "danger",
        section: GENERAL,
        name: "Danger button",
        used: "Confirm button when removing a worktree; a task's \"Finish task…\" button",
        field: |t| &mut t.danger,
    },
    Color {
        key: "danger_hover",
        section: GENERAL,
        name: "Danger button hover",
        used: "Hovered confirm button when removing a worktree",
        field: |t| &mut t.danger_hover,
    },
    Color {
        key: "error",
        section: GENERAL,
        name: "Error",
        used: "Errors in the status bar and in panels; an invalid color here",
        field: |t| &mut t.error,
    },
    Color {
        key: "warning",
        section: GENERAL,
        name: "Warning",
        used: "Warnings in the status bar; review comments whose lines changed; a paused task (its sidebar icon, its overview's dot); a stacked PR part changed on GitHub (split and PR panels)",
        field: |t| &mut t.warning,
    },
    Color {
        key: "tab_active",
        section: GENERAL,
        name: "Active tab",
        used: "Behind the shown tab in the workspace's tab strip",
        field: |t| &mut t.tab_active,
    },
    Color {
        key: "canvas_dot",
        section: GENERAL,
        name: "Canvas dots",
        used: "Dot grid behind canvas mode's nodes, and the workspace's name repeated in it",
        field: |t| &mut t.canvas_dot,
    },
    Color {
        key: "canvas_dependency",
        section: GENERAL,
        name: "Canvas dependency edges",
        used: "Dashed edges in canvas mode from a task's node to the nodes of the tasks depending on it",
        field: |t| &mut t.canvas_dependency,
    },
    Color {
        key: "canvas_marquee",
        section: GENERAL,
        name: "Canvas selection rectangle",
        used: "Rectangle drawn while dragging on the empty canvas to select nodes (its fill is a faint tint of it)",
        field: |t| &mut t.canvas_marquee,
    },
    Color {
        key: "canvas_frame",
        section: GENERAL,
        name: "Canvas task frames",
        used: "Dashed frame in canvas mode around a task's flow (its task, agents and PR nodes)",
        field: |t| &mut t.canvas_frame,
    },
    Color {
        key: "canvas_frame_focused",
        section: GENERAL,
        name: "Canvas focused task frame",
        used: "The frame of the task's flow whose node is selected in canvas mode",
        field: |t| &mut t.canvas_frame_focused,
    },
    Color {
        key: "canvas_frame_label",
        section: GENERAL,
        name: "Canvas task frame labels",
        used: "The task's id · title at the top left of its frame in canvas mode",
        field: |t| &mut t.canvas_frame_label,
    },
    Color {
        key: "canvas_frame_label_hover",
        section: GENERAL,
        name: "Canvas task frame label hover",
        used: "Behind a task frame's id · title while pointed at: a handle dragging the whole flow",
        field: |t| &mut t.canvas_frame_label_hover,
    },
    Color {
        key: "canvas_task",
        section: GENERAL,
        name: "Canvas task nodes",
        used: "A task node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_task,
    },
    Color {
        key: "canvas_lead",
        section: GENERAL,
        name: "Canvas lead nodes",
        used: "A task lead node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_lead,
    },
    Color {
        key: "canvas_agent",
        section: GENERAL,
        name: "Canvas agent nodes",
        used: "A agent node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_agent,
    },
    Color {
        key: "canvas_pr",
        section: GENERAL,
        name: "Canvas PR nodes",
        used: "A PR node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_pr,
    },
    Color {
        key: "canvas_repo",
        section: GENERAL,
        name: "Canvas repo nodes",
        used: "A repo node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_repo,
    },
    Color {
        key: "canvas_panel",
        section: GENERAL,
        name: "Canvas panel nodes",
        used: "A panel node's top strip, border, header wash and selection shadow in canvas mode; the edges from it",
        field: |t| &mut t.canvas_panel,
    },
    Color {
        key: "canvas_claude",
        section: GENERAL,
        name: "Canvas Claude nodes",
        used: "A Claude panel's node in canvas mode: its top strip, border, header wash and selection shadow, its bubbles' turn numbers and its prompt box's Send button",
        field: |t| &mut t.canvas_claude,
    },
    Color {
        key: "canvas_claude_deck",
        section: GENERAL,
        name: "Canvas Claude node deck",
        used: "The cards of a Claude node's earlier turns stacked behind it in canvas mode, each further one fading into the background",
        field: |t| &mut t.canvas_claude_deck,
    },
    Color {
        key: "canvas_claude_bubble",
        section: GENERAL,
        name: "Canvas Claude node open bubble",
        used: "An earlier turn's bubble opened above a Claude node in canvas mode (its whole prompt and answer), tinted apart from the node",
        field: |t| &mut t.canvas_claude_bubble,
    },
    Color {
        key: "canvas_port",
        section: GENERAL,
        name: "Canvas ports",
        used: "The next-step ports beside the canvas node that waits on you (the suggested one in the accent color, an answer amber, one losing work red)",
        field: |t| &mut t.canvas_port,
    },
    Color {
        key: "canvas_port_ghost",
        section: GENERAL,
        name: "Canvas port previews",
        used: "Dashed outlines of the nodes a hovered canvas port would add, of where nodes it pushes would go, and the dashed edge to them",
        field: |t| &mut t.canvas_port_ghost,
    },
    Color {
        key: "sidebar_active",
        section: SIDEBAR,
        name: "Active workspace",
        used: "Behind the shown workspace's rows in the sidebar and its number in the rail",
        field: |t| &mut t.sidebar_active,
    },
    Color {
        key: "sidebar_hover",
        section: SIDEBAR,
        name: "Hover",
        used: "Hovered panel row and \"New worktree…\" row in the sidebar",
        field: |t| &mut t.sidebar_hover,
    },
    Color {
        key: "sidebar_group",
        section: SIDEBAR,
        name: "Task group",
        used: "Line down from an expanded task's icon in the sidebar, along its panels and worktrees",
        field: |t| &mut t.sidebar_group,
    },
    Color {
        key: "diff_added_text",
        section: DIFF,
        name: "Added line text",
        used: "Text of added lines",
        field: |t| &mut t.diff_added_text,
    },
    Color {
        key: "diff_added_bg",
        section: DIFF,
        name: "Added line background",
        used: "Behind added lines",
        field: |t| &mut t.diff_added_bg,
    },
    Color {
        key: "diff_removed_text",
        section: DIFF,
        name: "Removed line text",
        used: "Text of removed lines",
        field: |t| &mut t.diff_removed_text,
    },
    Color {
        key: "diff_removed_bg",
        section: DIFF,
        name: "Removed line background",
        used: "Behind removed lines",
        field: |t| &mut t.diff_removed_bg,
    },
    Color {
        key: "diff_hunk",
        section: DIFF,
        name: "Hunk header",
        used: "The @@ line at the start of each hunk",
        field: |t| &mut t.diff_hunk,
    },
    Color {
        key: "diff_file_header",
        section: DIFF,
        name: "File header",
        used: "Behind each file's name row and the rows standing for hidden unchanged lines",
        field: |t| &mut t.diff_file_header,
    },
    Color {
        key: "diff_file_header_hover",
        section: DIFF,
        name: "File header hover",
        used: "Behind a file's name row under the mouse",
        field: |t| &mut t.diff_file_header_hover,
    },
    Color {
        key: "diff_line_hover",
        section: DIFF,
        name: "Line hover",
        used: "Faint tint over a diff line under the mouse (drawn at low opacity, so it works \
               over any line color)",
        field: |t| &mut t.diff_line_hover,
    },
    Color {
        key: "diff_match",
        section: DIFF,
        name: "Filter match",
        used: "Behind text matching the diff filter",
        field: |t| &mut t.diff_match,
    },
    Color {
        key: "diff_comment",
        section: DIFF,
        name: "Comment",
        used: "Behind review comments shown under diff lines",
        field: |t| &mut t.diff_comment,
    },
    Color {
        key: "markdown_heading",
        section: MARKDOWN,
        name: "Heading",
        used: "Headings in a file preview's Markdown mode",
        field: |t| &mut t.markdown_heading,
    },
    Color {
        key: "markdown_link",
        section: MARKDOWN,
        name: "Link",
        used: "Links in a file preview's Markdown mode",
        field: |t| &mut t.markdown_link,
    },
    Color {
        key: "markdown_code_bg",
        section: MARKDOWN,
        name: "Code background",
        used: "Behind code blocks and inline code in a file preview's Markdown mode, and \
               behind the setup command in the pull request panel",
        field: |t| &mut t.markdown_code_bg,
    },
    Color {
        key: "agent_working",
        section: AGENT,
        name: "Working",
        used: "Status dot while Claude is working",
        field: |t| &mut t.agent_working,
    },
    Color {
        key: "agent_permission",
        section: AGENT,
        name: "Needs permission",
        used: "Status dot while Claude waits for you to allow something; \"Needs you\" on \
            the task overview",
        field: |t| &mut t.agent_permission,
    },
    Color {
        key: "agent_done",
        section: AGENT,
        name: "Done",
        used: "Status dot when Claude finished and you haven't looked yet",
        field: |t| &mut t.agent_done,
    },
    Color {
        key: "notification_dot",
        section: AGENT,
        name: "New notification",
        used: "Dot on the title bar's bell while there are notifications you haven't seen",
        field: |t| &mut t.notification_dot,
    },
    Color {
        key: "pr_open",
        section: PR,
        name: "Open",
        used: "Pull request icon and number of a branch with an open PR: an agent's row on the task \
            overview, a worktree in the sidebar",
        field: |t| &mut t.pr_open,
    },
    Color {
        key: "pr_draft",
        section: PR,
        name: "Draft",
        used: "Pull request icon and number of a branch with a draft PR: an agent's row on the task \
            overview, a worktree in the sidebar",
        field: |t| &mut t.pr_draft,
    },
    Color {
        key: "pr_merged",
        section: PR,
        name: "Merged",
        used: "Pull request icon and number of a branch with a merged PR: an agent's row on the task \
            overview, a worktree in the sidebar",
        field: |t| &mut t.pr_merged,
    },
    Color {
        key: "pr_closed",
        section: PR,
        name: "Closed",
        used: "Pull request icon and number of a branch with a closed PR: an agent's row on the task \
            overview, a worktree in the sidebar",
        field: |t| &mut t.pr_closed,
    },
    Color {
        key: "terminal_cursor",
        section: TERMINAL,
        name: "Cursor",
        used: "Terminal cursor",
        field: |t| &mut t.terminal_cursor,
    },
    Color {
        key: "worktree_1",
        section: WORKTREE,
        name: "Worktree 1",
        used: "Each worktree but the workspace's own gets one of these, by its folder: stripe on its panels' headers and sidebar rows, dot by its sidebar heading and \"+\" menu row, its name in panel headers and a task overview's agent list",
        field: |t| &mut t.worktree[0],
    },
    Color {
        key: "worktree_2",
        section: WORKTREE,
        name: "Worktree 2",
        used: "Like Worktree 1, for other worktrees",
        field: |t| &mut t.worktree[1],
    },
    Color {
        key: "worktree_3",
        section: WORKTREE,
        name: "Worktree 3",
        used: "Like Worktree 1, for other worktrees",
        field: |t| &mut t.worktree[2],
    },
    Color {
        key: "worktree_4",
        section: WORKTREE,
        name: "Worktree 4",
        used: "Like Worktree 1, for other worktrees",
        field: |t| &mut t.worktree[3],
    },
    Color {
        key: "worktree_5",
        section: WORKTREE,
        name: "Worktree 5",
        used: "Like Worktree 1, for other worktrees",
        field: |t| &mut t.worktree[4],
    },
    Color {
        key: "worktree_6",
        section: WORKTREE,
        name: "Worktree 6",
        used: "Like Worktree 1, for other worktrees",
        field: |t| &mut t.worktree[5],
    },
    Color {
        key: "ansi_black",
        section: TERMINAL,
        name: "Black",
        used: "ANSI color 0 in terminal output",
        field: |t| &mut t.ansi[0],
    },
    Color {
        key: "ansi_red",
        section: TERMINAL,
        name: "Red",
        used: "ANSI color 1 in terminal output",
        field: |t| &mut t.ansi[1],
    },
    Color {
        key: "ansi_green",
        section: TERMINAL,
        name: "Green",
        used: "ANSI color 2 in terminal output",
        field: |t| &mut t.ansi[2],
    },
    Color {
        key: "ansi_yellow",
        section: TERMINAL,
        name: "Yellow",
        used: "ANSI color 3 in terminal output",
        field: |t| &mut t.ansi[3],
    },
    Color {
        key: "ansi_blue",
        section: TERMINAL,
        name: "Blue",
        used: "ANSI color 4 in terminal output",
        field: |t| &mut t.ansi[4],
    },
    Color {
        key: "ansi_magenta",
        section: TERMINAL,
        name: "Magenta",
        used: "ANSI color 5 in terminal output",
        field: |t| &mut t.ansi[5],
    },
    Color {
        key: "ansi_cyan",
        section: TERMINAL,
        name: "Cyan",
        used: "ANSI color 6 in terminal output",
        field: |t| &mut t.ansi[6],
    },
    Color {
        key: "ansi_white",
        section: TERMINAL,
        name: "White",
        used: "ANSI color 7 in terminal output",
        field: |t| &mut t.ansi[7],
    },
    Color {
        key: "ansi_bright_black",
        section: TERMINAL,
        name: "Bright black",
        used: "ANSI color 8 in terminal output (often grey)",
        field: |t| &mut t.ansi[8],
    },
    Color {
        key: "ansi_bright_red",
        section: TERMINAL,
        name: "Bright red",
        used: "ANSI color 9 in terminal output",
        field: |t| &mut t.ansi[9],
    },
    Color {
        key: "ansi_bright_green",
        section: TERMINAL,
        name: "Bright green",
        used: "ANSI color 10 in terminal output",
        field: |t| &mut t.ansi[10],
    },
    Color {
        key: "ansi_bright_yellow",
        section: TERMINAL,
        name: "Bright yellow",
        used: "ANSI color 11 in terminal output",
        field: |t| &mut t.ansi[11],
    },
    Color {
        key: "ansi_bright_blue",
        section: TERMINAL,
        name: "Bright blue",
        used: "ANSI color 12 in terminal output",
        field: |t| &mut t.ansi[12],
    },
    Color {
        key: "ansi_bright_magenta",
        section: TERMINAL,
        name: "Bright magenta",
        used: "ANSI color 13 in terminal output",
        field: |t| &mut t.ansi[13],
    },
    Color {
        key: "ansi_bright_cyan",
        section: TERMINAL,
        name: "Bright cyan",
        used: "ANSI color 14 in terminal output",
        field: |t| &mut t.ansi[14],
    },
    Color {
        key: "ansi_bright_white",
        section: TERMINAL,
        name: "Bright white",
        used: "ANSI color 15 in terminal output",
        field: |t| &mut t.ansi[15],
    },
];

/// `#rrggbb` or `rrggbb` (any case, surrounding spaces ignored) as `0xrrggbb`.
pub fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.trim();
    let hex = hex.strip_prefix('#').unwrap_or(hex);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

pub fn format_hex(color: u32) -> String {
    format!("#{color:06x}")
}

/// What `settings.json` holds. Only colors changed from the default are written, so later
/// changes to the defaults still reach the others.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    version: u32,
    colors: BTreeMap<String, String>,
}

/// Format of `settings.json`; bump it on a change older versions can't read. Files without one
/// (0) predate it and match 1.
pub const VERSION: u32 = 1;

/// `settings.json` in the app's data folder; `None` without a home folder.
pub fn default_path() -> Option<PathBuf> {
    Some(crate::paths::app_data_dir()?.join("settings.json"))
}

/// Reads the saved colors over the defaults, with a note for each one that can't be used.
pub fn load(path: &Path) -> (Theme, Vec<String>) {
    let (settings, mut notes) = state::read_versioned::<Settings>(path, VERSION, "settings");
    let (theme, color_notes) = from_settings(&settings.unwrap_or_default());
    notes.extend(color_notes);
    (theme, notes)
}

fn from_settings(settings: &Settings) -> (Theme, Vec<String>) {
    let mut theme = Theme::default();
    let mut notes = Vec::new();
    for (key, value) in &settings.colors {
        let Some(color) = COLORS.iter().find(|color| color.key == key) else {
            notes.push(format!("Unknown color \"{key}\" in settings, ignored"));
            continue;
        };
        match parse_hex(value) {
            Some(value) => *(color.field)(&mut theme) = value,
            None => notes.push(format!(
                "Color \"{key}\" in settings isn't #rrggbb (\"{value}\"), using the default"
            )),
        }
    }
    (theme, notes)
}

/// The colors of `theme` that differ from the default, as `settings.json` content.
pub fn to_json(theme: &Theme) -> String {
    let default = Theme::default();
    let colors = COLORS
        .iter()
        .filter(|color| color.value(theme) != color.value(&default))
        .map(|color| (color.key.to_string(), format_hex(color.value(theme))))
        .collect();
    let settings = Settings {
        version: VERSION,
        colors,
    };
    serde_json::to_string_pretty(&settings).expect("settings serialize")
}

/// Saves the theme to `settings.json` shortly after each change and on quit; a failed write is
/// emitted.
pub struct SettingsFile {
    file: JsonFile,
}

impl EventEmitter<SaveFailed> for SettingsFile {}

// Keeps the app's `SettingsFile` alive (and so saving) while the app runs.
struct GlobalSettingsFile {
    _settings: Entity<SettingsFile>,
}

impl Global for GlobalSettingsFile {}

impl SettingsFile {
    /// Saves the theme to `path` from now on, until the app quits.
    pub fn start(path: PathBuf, cx: &mut App) -> Entity<Self> {
        let settings = cx.new(|cx| {
            cx.observe_global::<Theme>(|this: &mut Self, cx| this.schedule_save(cx))
                .detach();
            Self::save_on_quit(cx);
            // Only real changes are written, so setting the theme at startup doesn't rewrite it.
            let loaded = to_json(&Theme::get(cx));
            Self {
                file: JsonFile::new(path, Some(loaded)),
            }
        });
        cx.set_global(GlobalSettingsFile {
            _settings: settings.clone(),
        });
        settings
    }
}

impl Saved for SettingsFile {
    fn file(&mut self) -> Option<&mut JsonFile> {
        Some(&mut self.file)
    }

    fn to_json(&self, cx: &App) -> serde_json::Result<String> {
        Ok(to_json(&Theme::get(cx)))
    }

    fn save_failed(&mut self, err: String, cx: &mut Context<Self>) {
        cx.emit(SaveFailed(format!("Couldn't save settings: {err}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A color's hue, in degrees.
    fn hue(color: u32) -> f32 {
        let [r, g, b] = [16, 8, 0].map(|shift| (color >> shift & 0xff) as f32 / 255.);
        let (max, min) = (r.max(g).max(b), r.min(g).min(b));
        let d = max - min;
        if d == 0. {
            return 0.;
        }
        let h = if max == r {
            ((g - b) / d).rem_euclid(6.)
        } else if max == g {
            (b - r) / d + 2.
        } else {
            (r - g) / d + 4.
        };
        h * 60.
    }

    #[test]
    fn worktree_colors_keep_away_from_node_kinds_and_statuses() {
        for theme in [Theme::default(), Theme::light()] {
            // The canvas panel's slate is near grey: it has no hue to clash with.
            let taken = [
                theme.canvas_task,
                theme.canvas_lead,
                theme.canvas_agent,
                theme.canvas_pr,
                theme.canvas_repo,
                theme.agent_working,
                theme.agent_permission,
                theme.agent_done,
            ];
            for worktree in theme.worktree {
                for other in taken {
                    let d = (hue(worktree) - hue(other)).abs();
                    let d = d.min(360. - d);
                    assert!(d >= 18., "{worktree:06x} is {d}° from {other:06x}");
                }
            }
        }
    }

    #[test]
    fn keys_are_unique_and_cover_every_field() {
        let mut keys: Vec<_> = COLORS.iter().map(|color| color.key).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), COLORS.len());
        // Setting every listed color reaches every field. The literal has no `..`, so a new
        // field fails to compile here until it's added (and then, to `COLORS`).
        let mut theme = Theme::default();
        for color in COLORS {
            *(color.field)(&mut theme) = 1;
        }
        let all = Theme {
            text: 1,
            text_bright: 1,
            text_muted: 1,
            background: 1,
            header: 1,
            border: 1,
            hover: 1,
            selection: 1,
            text_selection: 1,
            accent: 1,
            accent_hover: 1,
            button: 1,
            button_hover: 1,
            danger: 1,
            danger_hover: 1,
            error: 1,
            warning: 1,
            tab_active: 1,
            sidebar_active: 1,
            sidebar_hover: 1,
            sidebar_group: 1,
            diff_added_text: 1,
            diff_added_bg: 1,
            diff_removed_text: 1,
            diff_removed_bg: 1,
            diff_hunk: 1,
            diff_file_header: 1,
            diff_file_header_hover: 1,
            diff_line_hover: 1,
            diff_match: 1,
            diff_comment: 1,
            agent_working: 1,
            agent_permission: 1,
            agent_done: 1,
            notification_dot: 1,
            pr_open: 1,
            pr_draft: 1,
            pr_merged: 1,
            pr_closed: 1,
            terminal_cursor: 1,
            markdown_heading: 1,
            markdown_link: 1,
            markdown_code_bg: 1,
            canvas_dot: 1,
            canvas_dependency: 1,
            canvas_marquee: 1,
            canvas_frame: 1,
            canvas_frame_focused: 1,
            canvas_frame_label: 1,
            canvas_frame_label_hover: 1,
            canvas_task: 1,
            canvas_lead: 1,
            canvas_agent: 1,
            canvas_pr: 1,
            canvas_repo: 1,
            canvas_panel: 1,
            canvas_claude: 1,
            canvas_claude_deck: 1,
            canvas_claude_bubble: 1,
            canvas_port: 1,
            canvas_port_ghost: 1,
            worktree: [1; 6],
            ansi: [1; 16],
        };
        assert_eq!(theme, all);
    }

    #[test]
    fn hover_colors_stand_out() {
        // A hovered diff file header must look different from a resting one in both presets.
        for theme in [Theme::default(), Theme::light()] {
            assert_ne!(theme.diff_file_header_hover, theme.diff_file_header);
            // The line hover tint is the color farthest from the background (it was white in
            // both, so invisible on the light background).
            let lightness = |c: u32| (c >> 16 & 0xff) + (c >> 8 & 0xff) + (c & 0xff);
            let far = if lightness(theme.background) > 0x17f {
                0x000000
            } else {
                0xffffff
            };
            assert_eq!(theme.diff_line_hover, far);
        }
    }

    #[test]
    fn light_preset_differs_from_dark_and_reads_back() {
        let light = Theme::light();
        let dark = Theme::default();
        // Every field is set (the literal has no `..`), and only a few terminal colors that
        // read on both backgrounds are shared with the dark palette.
        let same: Vec<_> = COLORS
            .iter()
            .filter(|color| color.value(&light) == color.value(&dark))
            .map(|color| color.key)
            .collect();
        assert_eq!(same, ["ansi_black", "ansi_red", "ansi_bright_black"]);
        assert!(light.background > 0xe00000 && light.text < 0x404040);
        // Saved as every changed color, it loads back as the same theme.
        let settings: Settings = serde_json::from_str(&to_json(&light)).unwrap();
        let (read, notes) = from_settings(&settings);
        assert_eq!(read, light);
        assert!(notes.is_empty());
    }

    #[test]
    fn worktree_color_is_stable_per_path() {
        let theme = Theme::default();
        let path = Path::new("/repo/.claude/worktrees/agent-a");
        // A fixed pick, not one that changes per launch (no random seed).
        let color = theme.worktree_color(path);
        assert_eq!(color, theme.worktree_color(&PathBuf::from(path)));
        assert_eq!(color, theme.worktree[2]);
        // Paths spread over more than one palette color.
        let picks: std::collections::BTreeSet<_> = ["a", "b", "c", "d", "e", "f"]
            .iter()
            .map(|name| theme.worktree_color(&Path::new("/repo").join(name)))
            .collect();
        assert!(picks.len() > 1, "{picks:?}");
        assert!(picks.iter().all(|color| theme.worktree.contains(color)));
    }

    #[test]
    fn worktrees_shown_together_get_different_colors() {
        let theme = Theme::default();
        let n = theme.worktree.len();
        // Paths whose hashed picks collide.
        let first = PathBuf::from("/repo/a0");
        let colliding: Vec<PathBuf> = (1..200)
            .map(|i| PathBuf::from(format!("/repo/a{i}")))
            .filter(|path| theme.worktree_color(path) == theme.worktree_color(&first))
            .take(n - 1)
            .collect();
        let mut all = vec![first.clone()];
        all.extend(colliding);
        assert_eq!(all.len(), n);
        let colors: std::collections::BTreeSet<_> = all
            .iter()
            .map(|path| theme.worktree_color_among(path, &all))
            .collect();
        assert_eq!(colors.len(), n);
        // The first in path order keeps its own pick; alone, any keeps it.
        assert_eq!(
            theme.worktree_color_among(&first, &all),
            theme.worktree_color(&first)
        );
        assert_eq!(
            theme.worktree_color_among(&all[1], &all[1..2]),
            theme.worktree_color(&all[1])
        );
        // Past the palette, colors repeat, still all from it.
        let mut more = all.clone();
        more.push(PathBuf::from("/repo/z"));
        let color = theme.worktree_color_among(Path::new("/repo/z"), &more);
        assert!(theme.worktree.contains(&color));
    }

    #[test]
    fn parses_hex_colors() {
        assert_eq!(parse_hex("#1e1e1e"), Some(0x1e1e1e));
        assert_eq!(parse_hex(" FFaa00 "), Some(0xffaa00));
        assert_eq!(parse_hex("#fff"), None);
        assert_eq!(parse_hex("#gggggg"), None);
        assert_eq!(parse_hex("+12345"), None);
        assert_eq!(format_hex(0x00ff00), "#00ff00");
    }

    #[test]
    fn saves_only_changed_colors_and_reads_them_back() {
        let mut theme = Theme {
            background: 0xffffff,
            ..Theme::default()
        };
        theme.ansi[1] = 0xff0000;
        let json = to_json(&theme);
        assert!(json.contains("\"background\": \"#ffffff\""), "{json}");
        assert!(json.contains("\"ansi_red\": \"#ff0000\""), "{json}");
        assert!(!json.contains("\"text\""), "{json}");

        let settings: Settings = serde_json::from_str(&json).unwrap();
        let (read, notes) = from_settings(&settings);
        assert_eq!(read, theme);
        assert!(notes.is_empty());
    }

    #[test]
    fn bad_entries_keep_defaults_with_a_note() {
        let settings: Settings = serde_json::from_str(
            r##"{"colors": {"text": "red", "nope": "#000000", "border": "#000000"}}"##,
        )
        .unwrap();
        let (theme, notes) = from_settings(&settings);
        assert_eq!(theme.text, Theme::default().text);
        assert_eq!(theme.border, 0x000000);
        assert_eq!(notes.len(), 2);
    }
}
