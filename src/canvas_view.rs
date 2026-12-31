//! Canvas mode's view: the workspace's canvas (`canvas.rs`) drawn as task, agent, panel, PR
//! and repo nodes over a dot grid, linked by curved edges; panning (Space or middle-button drag,
//! scroll), zooming, selecting several (⌘-click, a marquee dragged on the empty canvas, ⌘A),
//! dragging nodes (a stack's PR nodes as one, a selection together), their "⋮" menus (a
//! selection's: removing it all), the selection bar at the bottom, the canvas menu (`/`, a double- or right-click on
//! the empty canvas: actions, Tasks ▸, PRs ▸ and Repos ▸) and the task search (tasks and tracked PRs).
//! Reads the workspace as it draws and acts on it directly (the workspace never calls into it).
//!
//! Zoom: nodes' positions and sizes scale with it, and their contents are drawn with the rem
//! size scaled too (`Scaled`), so text and real panels shrink and grow with the node. A real
//! panel's content is drawn only from `PANEL_MIN_ZOOM` (or while it has focus); below, its node
//! shows its header over a placeholder. Focusing a panel zooms to exactly 100%. Each node also
//! has its own content size (`Node::scale`) multiplying that rem size, and resize handles.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::panic;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, BoxShadow, Context, DispatchPhase, Div,
    DragMoveEvent, Element, ElementId, EmptyView, Entity, EventEmitter, ExternalPaths, FocusHandle,
    Focusable, Font, FontWeight, GlobalElementId, InspectorElementId, IntoElement, KeyDownEvent,
    KeyUpEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PathBuilder,
    Pixels, Point, Render, ScrollHandle, ScrollWheelEvent, SharedString, Stateful, TextRun,
    WeakEntity, Window, actions, canvas, div, fill, font, linear_color_stop, linear_gradient,
    point, prelude::*, px, relative, rems, rgb, rgba, size,
};

use crate::FONT_FAMILY;
use crate::agent_hook::Status;
use crate::canvas::{
    self, AgentLevel, Arrange, Camera, Canvas, Fitted, Hint, Item, LeadLevel, Node, PrLevel, Rect,
    RepoLevel, Sides, TaskLevel,
};
use crate::canvas_flow;
use crate::chain_view::{self, ChainAgent, PrRow};
use crate::diff_counts::{self, DiffCounts};
use crate::github::PullRequest;
use crate::icon::{Icon, icon, icon_button};
use crate::markdown;
use crate::markdown_view;
use crate::palette::{self, CommandPalette, PaletteEvent};
use crate::panel::PanelType;
use crate::pr_actions::{self, RunFix, RunPrAction};
use crate::pr_edit::{Edited, PrEdit};
use crate::pr_status::{self, PrStatus, PrStatuses};
use crate::selectable_text::selectable;
use crate::stack::StackPart;
use crate::stack_updates::{self, StackUpdates};
use crate::task_list_view::Filter;
use crate::task_view::{
    AGENT_OPENS, AnswerClaude, FocusAgent, OpenInWorktree, OpenPr, StopWalkthrough, TaskAction,
    TaskState, generating_walkthrough, open_button, render_live, render_live_wrapped, render_pr,
    render_pr_action, render_pr_failure, render_stack,
};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_prs::Tracked;
use crate::walkthrough_view::Subject;
use crate::workspace::{
    AgentCard, AgentRow, LeadCard, PlanCard, PrCard, RepoCard, TaskCard, Workspace,
    click_menu_backdrop, menu_item, menu_panel,
};

mod action_rail;
mod attachments;
pub use action_rail::{RAIL_LINGER, RAIL_OPEN_DELAY};
mod attention;
mod claude;
pub use claude::{COLLAPSE as CLAUDE_COLLAPSE, ClaudeOverlays};
mod ports;

actions!(canvas, [AddTask]);

/// Below this zoom a panel's node shows a placeholder instead of the panel (unless it has
/// focus): too small to use.
pub const PANEL_MIN_ZOOM: f32 = 0.5;
// Rem size at 100%; the canvas has its own zoom, apart from the app's.
const BASE_REM: f32 = 16.;
pub const ZOOM_STEP: f32 = 1.2;
// Pixels a wheel "line" scrolls.
const WHEEL_LINE: f32 = 20.;
// Thickness of a node's resize handles on screen, whatever the zoom; corners are bigger.
const HANDLE: f32 = 8.;
const CORNER: f32 = 14.;
/// How far the selection's rectangle reaches past its nodes, in canvas units.
const SELECTION_PAD: f32 = 16.;
// How opaque the nodes and frames of the tasks not focused draw.
const DIM_OPACITY: f32 = 0.4;

/// Dragged by a node (or the empty canvas); where to is `CanvasView::drag`.
struct CanvasDrag;

/// What a drag started on, with where things were when it did.
enum Drag {
    Pan {
        start: Point<Pixels>,
        camera: Camera,
    },
    Nodes {
        start: Point<Pixels>,
        zoom: f32,
        from: Vec<(Item, f32, f32)>,
        // A whole flow, by its frame's label: its nodes keep their places in it.
        flow: bool,
    },
    // A marquee from `start` (window) on the empty canvas, adding to `base` (⌘, else empty).
    Select {
        start: Point<Pixels>,
        base: Vec<Item>,
    },
    // A node's side or corner, from its rect when the drag started.
    Resize {
        item: Item,
        sides: Sides,
        start: Point<Pixels>,
        zoom: f32,
        from: Rect,
    },
}

/// An open "⋮" menu: of node `item`'s, or of an agent (`item`) on its task's node (`on`), from
/// a button on its line at window point `at`; `above` it (its bottom there) from the selection
/// bar at the canvas' bottom.
#[derive(Clone, PartialEq)]
struct Menu {
    item: Item,
    on: Item,
    at: Option<Point<Pixels>>,
    above: bool,
}

impl Menu {
    fn node(item: Item) -> Self {
        Self {
            on: item.clone(),
            item,
            at: None,
            above: false,
        }
    }
}

/// A row of the canvas menu; Tasks, PRs and Repos open a submenu (in its place).
#[derive(Clone, Copy, Debug, PartialEq)]
enum Action {
    Agent,
    NewTask,
    Jira,
    FromPr,
    AddRepo,
    Tasks,
    Prs,
    Repos,
}

impl Action {
    // Top to bottom; a divider above Tasks.
    const ALL: [Action; 8] = [
        Action::Agent,
        Action::NewTask,
        Action::Jira,
        Action::FromPr,
        Action::AddRepo,
        Action::Tasks,
        Action::Prs,
        Action::Repos,
    ];

    /// Its row's selector, after `canvas-actions-`.
    fn id(self) -> &'static str {
        match self {
            Action::Agent => "agent",
            Action::NewTask => "new-task",
            Action::Jira => "jira",
            Action::FromPr => "from-pr",
            Action::AddRepo => "add-repo",
            Action::Tasks => "tasks",
            Action::Prs => "prs",
            Action::Repos => "repos",
        }
    }

    fn label(self) -> &'static str {
        match self {
            Action::Agent => "Workspace agent",
            Action::NewTask => "New task",
            Action::Jira => "Jira task…",
            Action::FromPr => "Continue from PR…",
            Action::AddRepo => "Add repo…",
            Action::Tasks => "Tasks",
            Action::Prs => "PRs",
            Action::Repos => "Repos",
        }
    }

    fn has_sub(self) -> bool {
        matches!(self, Action::Tasks | Action::Prs | Action::Repos)
    }
}

/// A row of the canvas menu's submenu: the Tasks panel ("Board"), a filter of the task
/// search, a tracked PR row (by its id), the PRs section heading's "Add from GitHub" and
/// "Remove merged", or a repo.
#[derive(Clone, Debug, PartialEq)]
enum SubRow {
    TasksBoard,
    Tasks(Filter),
    Tracked(String),
    AddFromGitHub,
    RemoveMerged,
    Repo(PathBuf),
}

/// The open canvas menu: where it is (canvas, screen), where what it adds goes (world; else
/// the middle of the view), its highlighted row and whether that row's submenu is open (shown
/// instead of the rows), with its highlighted row.
struct ActionMenu {
    at: (f32, f32),
    place: Option<(f32, f32)>,
    row: usize,
    sub: Option<usize>,
}

// Width of the canvas menu, in rems.
const ACTIONS_W: f32 = 14.;

/// The task search: its palette, and where the picked task lands (world).
struct Search {
    palette: Entity<CommandPalette>,
    // Its top left on the canvas (screen).
    at: (f32, f32),
    place: Option<(f32, f32)>,
    // Which tasks it lists.
    filter: Filter,
    _watch: gpui::Subscription,
}

pub struct CanvasView {
    workspace: WeakEntity<Workspace>,
    statuses: Entity<PrStatuses>,
    counts: Entity<DiffCounts>,
    focus_handle: FocusHandle,
    drag: Option<Drag>,
    // The marquee being dragged (window points: from, to), drawn until the mouse is up.
    marquee: Option<(Point<Pixels>, Point<Pixels>)>,
    // Panning with the middle button held, until it's up (gpui drags only take the left one).
    middle_pan: bool,
    // Space held on the canvas: a left drag pans instead of selecting / moving.
    space: bool,
    menu: Option<Menu>,
    // The selection's menu (2+ selected), opened on this node of it.
    group_menu: Option<Item>,
    actions: Option<ActionMenu>,
    search: Option<Search>,
    // Free answer boxes of the agents' questions, by their worktree.
    answer_inputs: HashMap<PathBuf, Entity<TextInput>>,
    // Tasks whose node shows all of its summary ("Show more"), by id; not saved.
    expanded: HashSet<String>,
    // PR and agent nodes showing all of their description / summary; not saved.
    expanded_bodies: HashSet<Item>,
    // Lead nodes' folded parts (task id, part) and plan cards showing all of their brief
    // (task id, card), and their bodies' scroll; not saved.
    lead_folded: HashSet<(String, &'static str)>,
    lead_briefs: HashSet<(String, usize)>,
    lead_scrolls: HashMap<String, ScrollHandle>,
    // PR nodes' edit forms, made once their full level shows.
    edits: HashMap<Item, Entity<PrEdit>>,
    // Stacked agents' worktrees whose stacked-on branch has commits they don't, checked in the
    // background for `moved_for` (each agent's worktree and that branch) as last drawn.
    moved: HashSet<PathBuf>,
    moved_for: Vec<(PathBuf, String)>,
    _moved_check: Option<gpui::Task<()>>,
    // The chain warning whose menu is open: its key (`chain_key` on a task edge, the stacked
    // agent's `node_key` on an agent edge, `node-<chain_key>` on a lone node).
    chain_menu: Option<String>,
    // The dependency edges as last drawn: (dependency's id, dependent's id); the agent ones
    // (stacked-on agent's worktree, stacked one's); the chain warnings' keys.
    drawn_chain: Vec<(String, String)>,
    drawn_agent_chain: Vec<(PathBuf, PathBuf)>,
    drawn_warnings: Vec<String>,
    // Each node's height as last drawn (world), measured as it's laid out: a card growing with
    // what it shows is taller than its size, and its edges attach to it as drawn.
    drawn_h: Rc<RefCell<HashMap<Item, f32>>>,
    // The tasks' ports as last drawn; the port hovered (task, index), what it would add and
    // move with its ghosts' names; a text port's open box.
    drawn_ports: Vec<ports::DrawnPorts>,
    // The edge pointers as last drawn: (task, label, side).
    drawn_pointers: Vec<(String, String, canvas_flow::Side)>,
    port_hover: Option<ports::PortKey>,
    port_preview: Option<(canvas::Preview, Vec<String>)>,
    port_input: Option<ports::PortInput>,
    // The node under the pointer: its × shows.
    node_hover: Option<Item>,
    // The trail node under the pointer: its × shows.
    trail_hover: Option<Item>,
    // The nodes' action rails, by node; the nodes whose rail drew last.
    rails: action_rail::Rails,
    drawn_rails: Vec<Item>,
    // Transcript images made gpui's, and the one previewed over the canvas.
    images: attachments::Images,
    preview: Option<attachments::Preview>,
    // Claude nodes' hover, bubbles and prompt boxes, by panel; their "Working · 14s" drawn
    // again each second. In memory.
    claude: HashMap<usize, claude::ClaudeUi>,
    claude_tick: Option<gpui::Task<()>>,
    // Where their parts were last drawn, for the pointer.
    claude_zones: Vec<claude::Zones>,
}

impl EventEmitter<AnswerClaude> for CanvasView {}
impl EventEmitter<FocusAgent> for CanvasView {}
impl EventEmitter<OpenInWorktree> for CanvasView {}
impl EventEmitter<OpenPr> for CanvasView {}
impl EventEmitter<RunPrAction> for CanvasView {}
impl EventEmitter<RunFix> for CanvasView {}
impl EventEmitter<StopWalkthrough> for CanvasView {}
impl EventEmitter<chain_view::AskAgent> for CanvasView {}

impl Focusable for CanvasView {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl CanvasView {
    /// `workspace`'s canvas, drawn again as it and its agents' PRs and changes change.
    pub fn new(
        workspace: &Entity<Workspace>,
        (statuses, counts, updates): (Entity<PrStatuses>, Entity<DiffCounts>, Entity<StackUpdates>),
        cx: &mut Context<Self>,
    ) -> Self {
        // Not read here: made while the workspace is being updated.
        cx.observe(workspace, |_, _, cx| cx.notify()).detach();
        cx.observe(&statuses, |_, _, cx| cx.notify()).detach();
        // A tracked stack's update as it runs, on its top PR node.
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        // Counted again as agents work, when a stacked-on branch may have moved too.
        cx.observe(&counts, |this: &mut Self, _, cx| {
            this.moved_for.clear();
            cx.notify()
        })
        .detach();
        Self {
            workspace: workspace.downgrade(),
            statuses,
            counts,
            focus_handle: cx.focus_handle(),
            drag: None,
            marquee: None,
            middle_pan: false,
            space: false,
            menu: None,
            group_menu: None,
            actions: None,
            search: None,
            answer_inputs: HashMap::new(),
            expanded: HashSet::new(),
            expanded_bodies: HashSet::new(),
            lead_folded: HashSet::new(),
            lead_briefs: HashSet::new(),
            lead_scrolls: HashMap::new(),
            edits: HashMap::new(),
            moved: HashSet::new(),
            moved_for: Vec::new(),
            _moved_check: None,
            chain_menu: None,
            drawn_chain: Vec::new(),
            drawn_agent_chain: Vec::new(),
            drawn_warnings: Vec::new(),
            drawn_h: Rc::default(),
            drawn_ports: Vec::new(),
            drawn_pointers: Vec::new(),
            port_hover: None,
            port_preview: None,
            port_input: None,
            node_hover: None,
            trail_hover: None,
            rails: HashMap::new(),
            drawn_rails: Vec::new(),
            images: attachments::Images::default(),
            preview: None,
            claude: HashMap::new(),
            claude_tick: None,
            claude_zones: Vec::new(),
        }
    }

    /// `node`'s rect as last drawn (`Node::drawn_rect`): what its edges attach to.
    pub fn drawn_rect(&self, node: &Node) -> Rect {
        node.drawn_rect(self.drawn_h.borrow().get(&node.item).copied())
    }

    /// The node whose "⋮" menu is open.
    pub fn menu_item(&self) -> Option<&Item> {
        self.menu.as_ref().map(|menu| &menu.item)
    }

    /// The selection's menu, open on this node.
    pub fn group_menu(&self) -> Option<&Item> {
        self.group_menu.as_ref()
    }

    /// The marquee being dragged (window points: from, to).
    pub fn marquee(&self) -> Option<(Point<Pixels>, Point<Pixels>)> {
        self.marquee
    }

    /// Whether the branch the agent in `worktree` is stacked on moved, as last checked.
    pub fn moved(&self, worktree: &Path) -> bool {
        self.moved.contains(worktree)
    }

    /// The dependency edges as last drawn: (dependency's id, dependent's id).
    pub fn drawn_chain(&self) -> &[(String, String)] {
        &self.drawn_chain
    }

    /// The dependency edges between agents' nodes as last drawn: (stacked-on agent's
    /// worktree, stacked agent's).
    pub fn drawn_agent_chain(&self) -> &[(PathBuf, PathBuf)] {
        &self.drawn_agent_chain
    }

    /// The chain warnings as last drawn, by key (as `chain_menu`).
    pub fn drawn_warnings(&self) -> &[String] {
        &self.drawn_warnings
    }

    /// The chain warning whose menu is open: `<dependency>-<task>` on a task edge,
    /// `agent-<worktree folder>` on an agent edge, `node-<dependency>-<task>` on a lone node.
    pub fn chain_menu(&self) -> Option<&str> {
        self.chain_menu.as_deref()
    }

    /// Checks in the background which of `stacked`'s agents' stacked-on branches moved, unless
    /// that's what was checked last; looks up the PRs of the chains they're stacked on.
    fn check_moved(&mut self, stacked: &[(String, ChainAgent)], cx: &mut Context<Self>) {
        let pairs: Vec<(PathBuf, String)> = (stacked.iter())
            .filter_map(|(_, agent)| {
                Some((
                    agent.agent.worktree.clone(),
                    agent.on.as_ref()?.branch.clone(),
                ))
            })
            .collect();
        if pairs == self.moved_for && (self._moved_check.is_some() || pairs.is_empty()) {
            return;
        }
        self.moved_for = pairs.clone();
        if pairs.is_empty() {
            self.moved.clear();
            return;
        }
        let branches: Vec<(PathBuf, String)> = (stacked.iter())
            .flat_map(|(_, agent)| &agent.chain)
            .map(|pr| (pr.worktree.clone(), pr.branch.clone()))
            .collect();
        self.statuses.update(cx, |statuses, cx| {
            for (worktree, _) in &pairs {
                statuses.ensure(worktree, cx);
            }
            for (dir, branch) in &branches {
                statuses.ensure_branch(dir, branch, cx);
            }
        });
        let job = cx.background_spawn(async move { chain_view::moved_bases(&pairs) });
        self._moved_check = Some(cx.spawn(async move |this, cx| {
            let moved = job.await;
            let _ = this.update(cx, |this, cx| {
                if this.moved != moved {
                    this.moved = moved;
                    cx.notify();
                }
            });
        }));
    }

    /// The warning `key` about task `task`'s `agents` stacked on task `dep`'s, at `at` (on the
    /// canvas: an edge's middle, or over a node): their stacked-on branch moved or its PR
    /// merged, opening a menu with what to do, as the Chain panel's; a linked stack's merged
    /// PR as a note. `None` when there's nothing to say.
    fn render_chain_warning(
        &self,
        key: String,
        (dep, task): (&str, &str),
        at: (f32, f32),
        agents: &[&ChainAgent],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let statuses = self.statuses.read(cx);
        let found: Vec<(&ChainAgent, bool, PrStatus)> = (agents.iter())
            .map(|agent| {
                let moved = self.moved.contains(&agent.agent.worktree);
                (*agent, moved, chain_view::dep_status(agent, Some(statuses)))
            })
            .collect();
        let linked = |agent: &ChainAgent| agent.on.as_ref().is_some_and(|on| on.linked);
        let moved = found.iter().any(|(_, moved, _)| *moved);
        let merged = (found.iter())
            .any(|(agent, _, dep)| chain_view::merged(dep).is_some() && !linked(agent));
        // A linked stack's: GitHub retargets and rebases it itself.
        let rebased = (found.iter())
            .any(|(agent, _, dep)| chain_view::merged(dep).is_some() && linked(agent));
        let chip = match chain_view::base_warning(
            format!("canvas-chain-warning-{key}"),
            dep,
            moved,
            merged,
            "click for what to do",
            &theme,
        ) {
            Some(warning) => {
                let open = key.clone();
                warning
                    .px_1p5()
                    .py_0p5()
                    .border_1()
                    .border_color(rgb(theme.warning))
                    .bg(rgb(theme.header))
                    .text_xs()
                    .cursor_pointer()
                    // Not the canvas under it: no marquee, no deselecting.
                    .occlude()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.chain_menu = match this.chain_menu.as_ref() == Some(&open) {
                            true => None,
                            false => Some(open.clone()),
                        };
                        cx.notify();
                    }))
                    .into_any_element()
            }
            None if rebased => {
                let selector = format!("canvas-chain-note-{key}");
                div()
                    .debug_selector(move || selector)
                    .px_1p5()
                    .py_0p5()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.header))
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(format!(
                        "Task {dep}'s PR merged: GitHub retargets and rebases this stack itself"
                    ))
                    .into_any_element()
            }
            None => return None,
        };
        // Wide enough for the chip, centered on the edge's middle.
        const W: f32 = 360.;
        let menu = (self.chain_menu.as_ref() == Some(&key)).then(|| {
            let items = self.chain_menu_items(task, &found, cx);
            let origin = (self.workspace.upgrade())
                .map(|ws| ws.read(cx).canvas_bounds().get().origin)
                .unwrap_or_default();
            click_menu_backdrop(
                Some(
                    canvas_menu("canvas-chain-menu", div().children(items), &theme)
                        .absolute()
                        .left(origin.x + px(at.0 - 80.))
                        .top(origin.y + px(at.1 + 16.)),
                ),
                window,
                cx.listener(|this, _, _, cx| {
                    this.chain_menu = None;
                    cx.notify();
                }),
            )
        });
        Some(
            div()
                .absolute()
                .left(px(at.0 - W / 2.))
                .top(px(at.1 - 12.))
                .w(px(W))
                .flex()
                .justify_center()
                .child(chip)
                .children(menu)
                .into_any_element(),
        )
    }

    /// The chains' warnings: a stacked agent's on the edge from the agent it's stacked on, when
    /// both nodes are there; else on the edge between their tasks' nodes; else over the node
    /// there of the dependent task, the dependency or the agent. Closes the menu of one not
    /// drawn.
    fn render_chain_warnings(
        &mut self,
        stacked: &[(String, ChainAgent)],
        (dep_edges, agent_edges): (&[ChainEdge<String>], &[ChainEdge<PathBuf>]),
        shown: &[Node],
        camera: &Camera,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut drawn: Vec<(String, AnyElement)> = Vec::new();
        let on_agent_edge = |agent: &ChainAgent| {
            (agent_edges.iter()).any(|(_, worktree, _)| *worktree == agent.agent.worktree)
        };
        for (_, worktree, curve) in agent_edges {
            let Some((task, agent)) = (stacked.iter()).find(|(_, a)| a.agent.worktree == *worktree)
            else {
                continue;
            };
            let Some(on) = &agent.on else {
                continue;
            };
            let key = node_key(&Item::Agent {
                worktree: worktree.clone(),
            });
            let at = canvas::bezier_point(curve, 0.5);
            drawn.extend(
                self.render_chain_warning(key.clone(), (&on.task, task), at, &[agent], window, cx)
                    .map(|warning| (key, warning)),
            );
        }
        // The other agents, by the pair of tasks they're about, in order.
        let mut pairs: Vec<((&str, &str), Vec<&ChainAgent>)> = Vec::new();
        for (task, agent) in stacked {
            let Some(on) = agent.on.as_ref().filter(|_| !on_agent_edge(agent)) else {
                continue;
            };
            let pair = (on.task.as_str(), task.as_str());
            match pairs.iter_mut().find(|(p, _)| *p == pair) {
                Some((_, agents)) => agents.push(agent),
                None => pairs.push((pair, vec![agent])),
            }
        }
        let node = |item: Item| shown.iter().find(|node| node.item == item);
        for ((dep, task), agents) in pairs {
            let edge = (dep_edges.iter()).find(|(d, t, _)| d == dep && t == task);
            let (key, at) = match edge {
                Some((_, _, curve)) => (chain_key(dep, task), canvas::bezier_point(curve, 0.5)),
                None => {
                    let lone = node(Item::Task { id: task.into() })
                        .or_else(|| node(Item::Task { id: dep.into() }))
                        .or_else(|| {
                            (agents.iter()).find_map(|agent| {
                                node(Item::Agent {
                                    worktree: agent.agent.worktree.clone(),
                                })
                            })
                        });
                    let Some(lone) = lone else {
                        continue;
                    };
                    // Just over its top side, in its middle.
                    let rect = self.drawn_rect(lone);
                    let (x, y) = camera.to_screen((rect.x + rect.w / 2., rect.y));
                    (format!("node-{}", chain_key(dep, task)), (x, y - 14.))
                }
            };
            drawn.extend(
                self.render_chain_warning(key.clone(), (dep, task), at, &agents, window, cx)
                    .map(|warning| (key, warning)),
            );
        }
        self.drawn_warnings = drawn.iter().map(|(key, _)| key.clone()).collect();
        if (self.chain_menu.as_ref()).is_some_and(|key| !self.drawn_warnings.contains(key)) {
            self.chain_menu = None;
        }
        drawn.into_iter().map(|(_, warning)| warning).collect()
    }

    /// The rows of the menu of the warning on the edge to task `task`'s node: for each of `found` (an agent with whether its base moved and the status of
    /// the PR it's stacked on), what the Chain panel's agent menu offers about it; then that
    /// panel.
    fn chain_menu_items(
        &self,
        task: &str,
        found: &[(&ChainAgent, bool, PrStatus)],
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let close = |this: &mut Self, cx: &mut Context<Self>| {
            this.chain_menu = None;
            cx.notify();
        };
        let running = |worktree: &Path, cx: &App| {
            (self.workspace.upgrade()).is_some_and(|ws| {
                ws.read(cx)
                    .pr_actions()
                    .read(cx)
                    .running(worktree)
                    .is_some()
            })
        };
        let mut items = Vec::new();
        for (agent, moved, dep_status) in found {
            let name = &agent.agent.name;
            // Which agent, when there's more than one.
            let label = |label: String| match found.len() {
                1 => label,
                _ => format!("{name}: {label}"),
            };
            let row = |what: &str, text: String| {
                menu_item(
                    format!("canvas-chain-menu-{task}-{name}-{what}"),
                    text,
                    "",
                    true,
                    &theme,
                )
            };
            for ask in chain_view::base_asks(agent, *moved, dep_status) {
                let worktree = agent.agent.worktree.clone();
                items.push(
                    row(ask.name, label(ask.label))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this, cx);
                            cx.emit(chain_view::AskAgent {
                                worktree: worktree.clone(),
                                prompt: ask.prompt.clone(),
                            })
                        }))
                        .into_any_element(),
                );
            }
            let retarget = chain_view::retarget(agent, Some(self.statuses.read(cx)))
                .filter(|_| !running(&agent.agent.worktree, cx));
            if let Some(base) = retarget {
                let worktree = agent.agent.worktree.clone();
                items.push(
                    row("retarget", label(format!("Retarget onto {base}")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            close(this, cx);
                            cx.emit(RunPrAction(worktree.clone(), pr_actions::Action::Retarget))
                        }))
                        .into_any_element(),
                );
            }
        }
        let (on, id) = (
            Item::Task {
                id: task.to_string(),
            },
            task.to_string(),
        );
        items.push(
            menu_item(
                format!("canvas-chain-menu-{task}-panel"),
                "Chain panel",
                "",
                true,
                &theme,
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                close(this, cx);
                this.update_workspace(cx, |ws, cx| {
                    ws.canvas_open_from(on.clone(), |ws| {
                        ws.open_chain_panel(&id, window, cx);
                    })
                });
            }))
            .into_any_element(),
        );
        items
    }

    /// Whether the task search is open with a back row (opened from the canvas menu).
    pub fn search_has_back(&self, cx: &App) -> Option<bool> {
        let search = self.search.as_ref()?;
        Some(search.palette.read(cx).has_back())
    }

    /// PR node `item`'s edit form, once its full level showed.
    pub fn pr_edit_of(&self, item: &Item) -> Option<&Entity<PrEdit>> {
        self.edits.get(item)
    }

    /// Whether the canvas menu is open.
    pub fn actions_open(&self) -> bool {
        self.actions.is_some()
    }

    /// The canvas menu's open submenu, shown in place of its rows: its row's id ("tasks", …).
    pub fn actions_submenu(&self) -> Option<&'static str> {
        let menu = self.actions.as_ref()?;
        let action = Action::ALL[menu.row];
        (menu.sub.is_some() && action.has_sub()).then(|| action.id())
    }

    /// What the task search lists for what's typed, while it's open.
    pub fn search_matches(&self, cx: &App) -> Option<Vec<String>> {
        let search = self.search.as_ref()?;
        let matches = search.palette.read(cx).matches();
        Some(matches.into_iter().map(str::to_string).collect())
    }

    /// Changes the workspace (its canvas, or what's on it).
    fn update_workspace(
        &self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut Workspace, &mut Context<Workspace>),
    ) {
        if let Some(workspace) = self.workspace.upgrade() {
            workspace.update(cx, f);
        }
    }

    /// `position` (window) on the canvas, relative to its top left.
    fn local(&self, position: Point<Pixels>, cx: &App) -> (f32, f32) {
        let origin = (self.workspace.upgrade())
            .map(|ws| ws.read(cx).canvas_bounds().get().origin)
            .unwrap_or_default();
        let at = position - origin;
        (at.x.into(), at.y.into())
    }

    /// Opens the task search at `at` (canvas, screen) placing the picked task at world point
    /// `place` (else in the middle of the view): the tasks `filter` lets through, and with
    /// `Filter::All` the tracked PRs too. With `back` (opened from Tasks ▸), a row going back
    /// to that submenu.
    fn open_search(
        &mut self,
        at: (f32, f32),
        place: Option<(f32, f32)>,
        filter: Filter,
        back: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        self.menu = None;
        self.actions = None;
        let items = search_items(workspace.read(cx), filter);
        let placeholder = match filter {
            Filter::All => "Pull up a task or PR onto the canvas…",
            Filter::Proposed => "Pull up a proposed task onto the canvas…",
            Filter::Todo => "Pull up a task to do onto the canvas…",
            Filter::Active => "Pull up an active task onto the canvas…",
            Filter::Paused => "Pull up a paused task onto the canvas…",
            Filter::Finished => "Pull up a finished task onto the canvas…",
            Filter::Archived => "Pull up an archived task onto the canvas…",
        };
        let palette = cx.new(|cx| {
            let palette = CommandPalette::new(items, placeholder, window, cx);
            match back {
                true => palette.with_back(Action::Tasks.label()),
                false => palette,
            }
        });
        cx.subscribe_in(
            &palette,
            window,
            |this, _, event: &PaletteEvent, window, cx| {
                // A row's button: done, the list left open with its rows as they are now.
                if let PaletteEvent::Act(palette::Command::Task(id, action)) = event {
                    let (id, action) = (id.clone(), *action);
                    this.update_workspace(cx, |ws, cx| ws.do_task_action(&id, action, window, cx));
                    this.refresh_search(cx);
                    return;
                }
                let Some(search) = this.search.take() else {
                    return;
                };
                let place = search.place;
                window.focus(&this.focus_handle);
                match event {
                    // The canvas menu again, as it was: Tasks ▸ with this filter's row marked.
                    PaletteEvent::Back => {
                        this.open_actions(search.at, place, window, cx);
                        let subs = this.sub_rows(Action::Tasks, cx);
                        let sub = subs
                            .iter()
                            .position(|row| *row == SubRow::Tasks(search.filter));
                        let row = Action::ALL.iter().position(|a| *a == Action::Tasks);
                        if let Some(menu) = this.actions.as_mut() {
                            menu.row = row.unwrap_or(0);
                            menu.sub = Some(sub.unwrap_or(0));
                        }
                    }
                    PaletteEvent::Run(palette::Command::AddToCanvas(id)) => {
                        this.update_workspace(cx, |ws, cx| ws.canvas_add_task(id, place, cx));
                    }
                    PaletteEvent::Run(palette::Command::AddTrackedToCanvas(id)) => {
                        this.update_workspace(cx, |ws, cx| ws.canvas_add_tracked(id, place, cx));
                    }
                    _ => {}
                }
                cx.notify();
            },
        )
        .detach();
        // Its rows follow the tasks as they change (a lead starting, an agent pausing).
        let watch = cx.observe(&workspace, |this, _, cx| this.refresh_search(cx));
        self.search = Some(Search {
            palette,
            at,
            place,
            filter,
            _watch: watch,
        });
        cx.notify();
    }

    /// The task search's rows again, from the tasks as they are now.
    fn refresh_search(&mut self, cx: &mut Context<Self>) {
        let (Some(search), Some(workspace)) = (&self.search, self.workspace.upgrade()) else {
            return;
        };
        let items = search_items(workspace.read(cx), search.filter);
        search
            .palette
            .update(cx, |palette, cx| palette.set_items(items, cx));
    }

    /// The search in the middle of the canvas, near its top (the burger's "Add a task").
    fn open_search_centered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = palette::WIDTH * window.rem_size().to_f64() as f32;
        let at = self.centered_at(width, cx);
        self.open_search(at, None, Filter::All, false, window, cx);
    }

    /// Where something `width` wide goes in the middle of the canvas, near its top (canvas,
    /// screen).
    fn centered_at(&self, width: f32, cx: &App) -> (f32, f32) {
        let bounds = (self.workspace.upgrade())
            .map(|ws| ws.read(cx).canvas_bounds().get())
            .unwrap_or_default();
        let w: f32 = bounds.size.width.into();
        let h: f32 = bounds.size.height.into();
        (((w - width) / 2.).max(0.), h / 5.)
    }

    /// Opens the canvas menu at `at` (canvas, screen), what it adds going to world point
    /// `place` (else the middle of the view). The canvas keeps focus for its keys.
    fn open_actions(
        &mut self,
        at: (f32, f32),
        place: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.menu = None;
        self.search = None;
        self.actions = Some(ActionMenu {
            at,
            place,
            row: 0,
            sub: None,
        });
        window.focus(&self.focus_handle);
        cx.notify();
    }

    /// The canvas menu in the middle of the canvas, near its top (`/`).
    fn open_actions_centered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = ACTIONS_W * window.rem_size().to_f64() as f32;
        let at = self.centered_at(width, cx);
        self.open_actions(at, None, window, cx);
    }

    /// The canvas menu where the pointer is (window `position`), adding there.
    fn actions_at(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.local(position, cx);
        let Some(camera) = (self.workspace.upgrade()).map(|ws| ws.read(cx).canvas_camera()) else {
            return;
        };
        self.open_actions(at, Some(camera.to_world(at)), window, cx);
    }

    /// The rows of the canvas menu's submenu of `action`.
    fn sub_rows(&self, action: Action, cx: &App) -> Vec<SubRow> {
        match action {
            Action::Tasks => (std::iter::once(SubRow::TasksBoard))
                .chain(Filter::ALL.map(SubRow::Tasks))
                .collect(),
            Action::Prs => (self.workspace.upgrade())
                .map(|ws| {
                    let ws = ws.read(cx);
                    let mut rows: Vec<SubRow> = (ws.tracked_prs().iter())
                        .map(|row| SubRow::Tracked(row.id()))
                        .collect();
                    // After the rows, as the sidebar's PRs heading offers them.
                    rows.push(SubRow::AddFromGitHub);
                    if ws.tracked_any_closed(cx) {
                        rows.push(SubRow::RemoveMerged);
                    }
                    rows
                })
                .unwrap_or_default(),
            Action::Repos => (self.workspace.upgrade())
                .map(|ws| {
                    (ws.read(cx).repos().iter())
                        .map(|repo| SubRow::Repo(repo.root().to_path_buf()))
                        .collect()
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Does canvas menu row `action` (a submenu row opens its submenu), closing the menu.
    fn run_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.actions.as_mut() else {
            return;
        };
        if action.has_sub() {
            menu.row = Action::ALL.iter().position(|a| *a == action).unwrap_or(0);
            menu.sub = Some(0);
            cx.notify();
            return;
        }
        let place = menu.place;
        self.actions = None;
        // A panel it opens goes where the menu was opened.
        self.update_workspace(cx, |ws, cx| {
            ws.canvas_open_at(place, |ws| match action {
                Action::Agent => ws.open_workspace_agent(window, cx),
                Action::NewTask => {
                    ws.new_task(window, cx);
                }
                Action::Jira => {
                    ws.new_task_from_jira(window, cx);
                }
                Action::FromPr => {
                    ws.continue_from_pr(window, cx);
                }
                Action::AddRepo => ws.pick_repos(window, cx),
                Action::Tasks | Action::Prs | Action::Repos => {}
            })
        });
        cx.notify();
    }

    /// Does submenu row `row`: the task search of its filter, there; its tracked PRs' or repo's
    /// node, there (focused when already on the canvas).
    fn run_sub(&mut self, row: SubRow, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.actions.take() else {
            return;
        };
        match row {
            // An open Tasks panel is focused (its node), else a new one goes there.
            SubRow::TasksBoard => self.update_workspace(cx, |ws, cx| {
                ws.canvas_open_at(menu.place, |ws| {
                    ws.open_tasks(window, cx);
                })
            }),
            SubRow::Tasks(filter) => {
                self.open_search(menu.at, menu.place, filter, true, window, cx)
            }
            SubRow::Tracked(id) => {
                self.update_workspace(cx, |ws, cx| ws.canvas_add_tracked(&id, menu.place, cx))
            }
            // The picked PRs' nodes go where the menu was opened.
            SubRow::AddFromGitHub => self.update_workspace(cx, |ws, cx| {
                ws.canvas_open_at(menu.place, |ws| ws.open_pr_picker(window, cx))
            }),
            // Their nodes go off the canvas with them.
            SubRow::RemoveMerged => {
                self.update_workspace(cx, |ws, cx| ws.untrack_merged(window, cx))
            }
            SubRow::Repo(path) => {
                self.update_workspace(cx, |ws, cx| ws.canvas_add_repo(&path, menu.place, cx))
            }
        }
        cx.notify();
    }

    /// The canvas menu's keys: ↑ / ↓ move, → / Enter open a submenu, ← / Esc go back, Enter
    /// runs a row, Esc closes the menu.
    fn actions_key(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu) = self.actions.as_ref() else {
            return;
        };
        let action = Action::ALL[menu.row];
        let subs = self.sub_rows(action, cx);
        let (row, sub) = (menu.row, menu.sub);
        let step = |at: usize, len: usize, down: bool| match down {
            true => (at + 1) % len.max(1),
            false => (at + len.max(1) - 1) % len.max(1),
        };
        let Some(menu) = self.actions.as_mut() else {
            return;
        };
        match (key, sub) {
            ("up" | "down", Some(at)) => menu.sub = Some(step(at, subs.len(), key == "down")),
            ("up" | "down", None) => menu.row = step(row, Action::ALL.len(), key == "down"),
            ("right", None) if action.has_sub() => menu.sub = Some(0),
            ("left", Some(_)) | ("escape", Some(_)) => menu.sub = None,
            ("escape", None) => self.actions = None,
            ("enter", Some(at)) => {
                if let Some(sub) = subs.get(at).cloned() {
                    self.run_sub(sub, window, cx);
                }
            }
            ("enter", None) => self.run_action(action, window, cx),
            _ => return,
        }
        cx.notify();
    }

    /// Starts dragging `items` (moving them) or, without, the canvas (panning).
    fn start_drag(
        &mut self,
        items: Option<Vec<Item>>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let ws = workspace.read(cx);
        let camera = ws.canvas_camera();
        self.drag = Some(match items {
            None => Drag::Pan {
                start: position,
                camera,
            },
            Some(items) => Drag::Nodes {
                start: position,
                zoom: camera.zoom,
                from: (items.iter())
                    .filter_map(|item| ws.canvas().node(item))
                    .map(|node| (node.item.clone(), node.x, node.y))
                    .collect(),
                flow: false,
            },
        });
    }

    /// A press on task `task`'s frame label: starts a drag of its whole flow, selecting its
    /// task node; a double-click fits the frame in view instead.
    fn press_frame(&mut self, task: &str, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        self.menu = None;
        self.group_menu = None;
        // Not what the first click of a double-click started.
        self.drag = None;
        let item = Item::Task { id: task.into() };
        if event.click_count >= 2 {
            let task = task.to_string();
            self.update_workspace(cx, |ws, cx| ws.canvas_focus_frame(&task, cx));
            return;
        }
        let items = workspace
            .read(cx)
            .canvas()
            .with_flows(std::slice::from_ref(&item));
        self.start_drag(Some(items), event.position, cx);
        if let Some(Drag::Nodes { flow, .. }) = &mut self.drag {
            *flow = true;
        }
        self.update_workspace(cx, |ws, cx| ws.canvas_select(Some(item), cx));
    }

    /// Starts resizing `item`'s node by `sides`, selecting it (a panel keeps its focus).
    fn start_resize(
        &mut self,
        item: &Item,
        sides: Sides,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let ws = workspace.read(cx);
        let Some(node) = ws.canvas().node(item) else {
            return;
        };
        self.drag = Some(Drag::Resize {
            item: item.clone(),
            sides,
            start: position,
            zoom: ws.canvas_camera().zoom,
            from: node.rect(),
        });
        self.menu = None;
        let item = item.clone();
        self.update_workspace(cx, |ws, cx| ws.canvas_select(Some(item), cx));
    }

    /// Sets `item`'s content size (clamped by the canvas).
    fn set_scale(&self, item: &Item, scale: f32, cx: &mut Context<Self>) {
        let item = item.clone();
        self.update_workspace(cx, |ws, cx| {
            ws.update_canvas(|canvas| canvas.set_scale(&item, scale), cx)
        });
    }

    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        match &self.drag {
            Some(Drag::Pan { start, camera }) => {
                let delta = position - *start;
                let camera = Camera {
                    x: camera.x + f32::from(delta.x),
                    y: camera.y + f32::from(delta.y),
                    zoom: camera.zoom,
                };
                self.update_workspace(cx, |ws, cx| {
                    ws.update_canvas(|canvas| canvas.camera = camera, cx)
                });
            }
            Some(Drag::Nodes {
                start, zoom, from, ..
            }) => {
                let delta = position - *start;
                let (dx, dy) = (f32::from(delta.x) / zoom, f32::from(delta.y) / zoom);
                let from = from.clone();
                self.update_workspace(cx, |ws, cx| {
                    ws.update_canvas(
                        |canvas| {
                            for (item, x, y) in &from {
                                canvas.move_to(item, x + dx, y + dy);
                            }
                        },
                        cx,
                    )
                });
            }
            Some(Drag::Select { start, base }) => {
                let (start, base) = (*start, base.clone());
                self.marquee = Some((start, position));
                let Some(workspace) = self.workspace.upgrade() else {
                    return;
                };
                let camera = workspace.read(cx).canvas_camera();
                let from = camera.to_world(self.local(start, cx));
                let to = camera.to_world(self.local(position, cx));
                workspace.update(cx, |ws, cx| {
                    let mut items = base;
                    let hit = ws.canvas().nodes_in(Rect::spanning(from, to));
                    let taken = ws.canvas().groups_of(&items, false);
                    for item in hit {
                        // A stack once (`nodes_in` gives all its parts); not what isn't drawn.
                        let group = ws.canvas().group(&item);
                        if ws.canvas_item_exists(&item)
                            && !items.iter().any(|known| group.contains(known))
                            && !taken.contains(&item)
                        {
                            items.push(item);
                        }
                    }
                    if items != ws.canvas_selection() {
                        ws.canvas_set_selection(items, cx);
                    }
                });
                cx.notify();
            }
            Some(Drag::Resize {
                item,
                sides,
                start,
                zoom,
                from,
            }) => {
                let delta = position - *start;
                let delta = (f32::from(delta.x) / zoom, f32::from(delta.y) / zoom);
                let (item, sides, from) = (item.clone(), *sides, *from);
                self.update_workspace(cx, |ws, cx| {
                    ws.update_canvas(|canvas| canvas.resize(&item, from, sides, delta), cx)
                });
            }
            None => {}
        }
    }

    /// Mouse down on node `item`: selects it, and is where dragging it (with its descendants
    /// on ⇧) starts.
    fn press_node(
        &mut self,
        item: &Item,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        self.menu = None;
        self.group_menu = None;
        // Not what an earlier press left, should this one start no drag of its own.
        self.drag = None;
        // ⌘ adds it to the selection or takes it out; nothing moves.
        if event.modifiers.platform {
            let item = item.clone();
            self.update_workspace(cx, |ws, cx| ws.canvas_toggle_select(item, cx));
            return;
        }
        if self.space {
            self.start_drag(None, event.position, cx);
            return;
        }
        // A double-click focuses it, as the selection bar's Focus does; not one selecting a
        // word in a card's text box (which took the focus, as below).
        let on_card = matches!(item, Item::Panel { .. }) || self.focus_handle.is_focused(window);
        if event.click_count >= 2 && on_card {
            let item = item.clone();
            self.update_workspace(cx, |ws, cx| ws.canvas_focus(&item, cx));
            return;
        }
        // Pressed on a selection of several, the whole selection moves; else only its own.
        let ws = workspace.read(cx);
        let canvas = ws.canvas();
        let in_selection = ws.canvas_selection().len() > 1
            && (canvas.groups_of(ws.canvas_selection(), false)).contains(item);
        let selection = match in_selection {
            true => ws.canvas_selection().to_vec(),
            false => vec![item.clone()],
        };
        // A stack's PR nodes move as one; ⇧ brings what hangs from them along.
        let items = canvas.groups_of(&selection, event.modifiers.shift);
        // A flow's node moves alone, its task node too (where it's dropped stays, `dropped`):
        // the whole flow moves by its frame's label.
        // A card's text box took the focus the canvas got first (`render_node`): the press
        // selects text there, it doesn't move the card.
        if matches!(item, Item::Panel { .. }) || self.focus_handle.is_focused(window) {
            self.start_drag(Some(items), event.position, cx);
        }
        if !in_selection {
            let item = item.clone();
            self.update_workspace(cx, |ws, cx| ws.canvas_select(Some(item), cx));
        }
    }

    /// Whether `item` is in a selection of several: its menu is then the selection's.
    fn in_multi_selection(&self, item: &Item, cx: &App) -> bool {
        self.workspace.upgrade().is_some_and(|workspace| {
            let ws = workspace.read(cx);
            ws.canvas_selection().len() > 1
                && (ws.canvas().groups_of(ws.canvas_selection(), false)).contains(item)
        })
    }

    /// Opens `item`'s menu, or the selection's when it's in one of several.
    fn open_node_menu(&mut self, item: &Item, cx: &mut Context<Self>) {
        if self.in_multi_selection(item, cx) {
            self.menu = None;
            self.group_menu = Some(item.clone());
            return;
        }
        self.group_menu = None;
        self.menu = Some(Menu::node(item.clone()));
        let item = item.clone();
        self.update_workspace(cx, |ws, cx| ws.canvas_select(Some(item), cx));
    }

    /// The × at the top right of node `item`'s header: its menu's Remove from canvas / Hide /
    /// Close row, run as the menu runs it. Shown on a node pointed at or selected, or `always`.
    fn close_button(
        &self,
        item: &Item,
        always: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let workspace = self.workspace.upgrade()?;
        let ws = workspace.read(cx);
        let shown = always
            || self.node_hover.as_ref() == Some(item)
            || self.trail_hover.as_ref() == Some(item)
            || ws.canvas_selection().contains(item);
        if !shown {
            return None;
        }
        let (_, label, action) = close_row(ws, item);
        // ⌘W closes the focused panel the same way.
        let tooltip = match item {
            Item::Panel { .. } => format!("{label} (⌘W)"),
            _ => label,
        };
        let theme = Theme::get(cx);
        let selector = format!("canvas-node-close-{}", node_key(item));
        let item = item.clone();
        Some(
            icon_button(
                SharedString::from(selector.clone()),
                Icon::Close,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector)
            .tooltip(Tooltip::text(tooltip))
            // Not a press on the node: no drag, no selecting it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.menu = None;
                this.run(&item, action, window, cx);
                cx.notify();
            }))
            .into_any_element(),
        )
    }

    /// The bar docked at the canvas' bottom while nodes are selected: what's selected and what
    /// can be done with it (one node's menu rows, or the selection's), clearing it.
    fn render_selection_bar(
        &self,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Option<impl IntoElement> {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let selection = ws.canvas_selection().to_vec();
        if selection.is_empty() {
            return None;
        }
        let count = ws.canvas().groups_of(&selection, false).len();
        let button = |id: String, which: Icon, tooltip: String| {
            icon_button(
                SharedString::from(id.clone()),
                which,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || id)
            .flex_none()
            .tooltip(Tooltip::text(tooltip))
        };
        let mut buttons: Vec<AnyElement> = Vec::new();
        let label = if let [item] = selection.as_slice() {
            // A few of its menu's rows as buttons, all of them behind "⋮".
            let items = menu_items(ws, item, true, &self.moved, cx).unwrap_or_default();
            for (name, label, action) in items {
                let which = match name.as_str() {
                    "focus" => Icon::ZoomIn,
                    "hide" => Icon::Hide,
                    "remove" | "close" => Icon::Trash,
                    _ => continue,
                };
                let item = item.clone();
                buttons.push(
                    button(format!("canvas-bar-{name}"), which, label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.menu = None;
                            this.run(&item, action, window, cx);
                            cx.notify();
                        }))
                        .into_any_element(),
                );
            }
            let open = (self.menu.as_ref()).is_some_and(|menu| menu.above && menu.item == *item);
            let item = item.clone();
            buttons.push(
                button(
                    "canvas-bar-menu".into(),
                    Icon::MoreVertical,
                    "All actions".into(),
                )
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
                    this.group_menu = None;
                    this.menu = (!open).then(|| Menu {
                        at: Some(event.position() - point(px(8.), px(12.))),
                        above: true,
                        ..Menu::node(item.clone())
                    });
                    cx.notify();
                }))
                .into_any_element(),
            );
            node_label(ws, &selection[0], cx)
        } else {
            buttons.push(
                button(
                    "canvas-bar-fit".into(),
                    Icon::ZoomIn,
                    "Fit to selection".into(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_fit_selection(cx));
                }))
                .into_any_element(),
            );
            buttons.push(
                button(
                    "canvas-bar-compact".into(),
                    Icon::LayoutGrid,
                    "Compact selection: default sizes, packed together".into(),
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_compact_selection(cx));
                }))
                .into_any_element(),
            );
            for (name, label, which, action) in selection_actions(ws) {
                buttons.push(
                    button(format!("canvas-bar-{name}"), which, label.into())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_selection(action, cx);
                        }))
                        .into_any_element(),
                );
            }
            buttons.push(
                button(
                    "canvas-bar-remove".into(),
                    Icon::Trash,
                    format!("Remove {count} nodes from canvas"),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.group_menu = None;
                    this.update_workspace(cx, |ws, cx| ws.canvas_remove_selected(window, cx));
                    cx.notify();
                }))
                .into_any_element(),
            );
            (Icon::Layers, format!("{count} nodes selected"))
        };
        let (which, name) = label;
        buttons.push(
            button(
                "canvas-bar-clear".into(),
                Icon::Close,
                "Clear selection (Esc)".into(),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.menu = None;
                this.group_menu = None;
                this.update_workspace(cx, |ws, cx| ws.canvas_select(None, cx));
            }))
            .into_any_element(),
        );
        let bar = div()
            .id("canvas-selection-bar")
            .debug_selector(|| "canvas-selection-bar".into())
            .flex()
            .items_center()
            .gap_1()
            .max_w(rems(36.))
            .pl_2()
            .pr_1()
            .py_1()
            .border_1()
            .border_color(rgb(theme.accent))
            .bg(rgb(theme.header))
            .shadow(vec![hard_shadow(rgba((theme.accent << 8) | 0x66), 4.)])
            .text_sm()
            // Not a press on the canvas under it: no marquee, no clearing the selection.
            .occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(icon(which).flex_none().text_color(rgb(theme.text_muted)))
            .child(
                div()
                    .id("canvas-selection-bar-name")
                    .debug_selector(|| "canvas-selection-bar-name".into())
                    .min_w_0()
                    .mr_2()
                    .truncate()
                    .text_color(rgb(theme.text))
                    .tooltip(Tooltip::text(name.clone()))
                    .child(name),
            )
            .children(buttons);
        // Centered at the bottom, left of the zoom buttons' corner.
        Some(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(rems(0.75))
                .flex()
                .justify_center()
                .child(bar),
        )
    }

    /// The focused task's stage rail, at the top of the canvas (Create → … → Finish: done ones
    /// green, the current one highlighted, amber while it waits on the user), and its
    /// narration at the bottom left, over the selection bar while that shows.
    fn render_stage(&self, workspace: &Entity<Workspace>, cx: &mut Context<Self>) -> Vec<Div> {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let Some(stage) = ws.canvas_stage(cx) else {
            return Vec::new();
        };
        let current = stage.rail.current;
        let stages = (canvas_flow::STAGES.iter().enumerate()).map(|(ix, at)| {
            let done = current.is_none_or(|current| *at < current);
            let now = current == Some(*at);
            let color = match () {
                _ if now && stage.rail.needs_you => theme.agent_permission,
                _ if now => theme.text_bright,
                _ if done => theme.agent_done,
                _ => theme.text_muted,
            };
            let dot = match () {
                _ if now && stage.rail.needs_you => theme.agent_permission,
                _ if now => theme.accent,
                _ => color,
            };
            let label = at.label();
            div()
                .flex()
                .items_center()
                .gap_1()
                .when(ix > 0, |this| {
                    this.child(div().w(rems(0.75)).h(px(1.)).mr_1().bg(rgb(theme.border)))
                })
                .child(
                    div()
                        .debug_selector(move || format!("canvas-stage-{label}"))
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .px_2()
                        .py_0p5()
                        .when(now, |this| this.bg(rgb(theme.hover)))
                        .text_color(rgb(color))
                        .child(
                            div()
                                .size(rems(0.5))
                                .border_1()
                                .border_color(rgb(dot))
                                .when(done || now, |this| this.bg(rgb(dot))),
                        )
                        .child(label),
                )
        });
        let rail = div()
            .absolute()
            .left_0()
            .right_0()
            .top(rems(0.75))
            .flex()
            .justify_center()
            .child(
                div()
                    .debug_selector(|| "canvas-stage-rail".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .max_w(rems(48.))
                    .px_2()
                    .py_1()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .bg(rgb(theme.header))
                    .shadow(vec![hard_shadow(rgba(0x0000_0066), 3.)])
                    .text_sm()
                    .child(
                        div()
                            .id("canvas-stage-task")
                            .min_w_0()
                            .max_w(rems(14.))
                            .mr_2()
                            .truncate()
                            .text_color(rgb(theme.text_muted))
                            .tooltip(Tooltip::text(format!("{} · {}", stage.id, stage.title)))
                            .child(format!("{} · {}", stage.id, stage.title)),
                    )
                    .children(stages),
            );
        let tone = match stage.tone {
            canvas_flow::Tone::Working => theme.agent_working,
            canvas_flow::Tone::NeedsYou => theme.agent_permission,
            canvas_flow::Tone::Idle => theme.agent_done,
        };
        // Above the selection bar docked at the bottom while it shows.
        let bar = !ws.canvas_selection().is_empty();
        let narration = div()
            .debug_selector(|| "canvas-narration".into())
            .absolute()
            .left(rems(0.75))
            .bottom(rems(if bar { 3.5 } else { 0.75 }))
            .max_w(rems(32.))
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .py_1p5()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .shadow(vec![hard_shadow(rgba(0x0000_0066), 3.)])
            .text_sm()
            .text_color(rgb(theme.text))
            .child(div().flex_none().size(rems(0.5)).bg(rgb(tone)))
            .child(div().min_w_0().child(stage.narration));
        vec![rail, narration]
    }

    /// Does what selection row `action` says (the selection bar's or menu's).
    fn run_selection(&mut self, action: SelectionAction, cx: &mut Context<Self>) {
        match action {
            SelectionAction::Arrange(how) => {
                // As drawn: a card grown with its content lines up by its drawn edge.
                let drawn_h = self.drawn_h.borrow().clone();
                self.update_workspace(cx, |ws, cx| ws.canvas_arrange_selection(how, &drawn_h, cx));
            }
            SelectionAction::ShowAgents => {
                self.update_workspace(cx, |ws, cx| ws.canvas_show_selected_agents(cx));
            }
        }
    }

    /// The middle button down at `position`: pans until it's up.
    fn start_middle_pan(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.menu = None;
        self.group_menu = None;
        self.start_drag(None, position, cx);
        self.middle_pan = true;
        cx.notify();
    }

    /// The selection's menu (`count` nodes), next to node `on`: removing them all.
    fn render_group_menu(
        &self,
        on: &Item,
        count: usize,
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let workspace = self.workspace.upgrade()?;
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let rect = ws.canvas().node(on)?.rect();
        let origin = ws.canvas_bounds().get().origin;
        let (x, y) = camera.to_screen((rect.x + rect.w, rect.y));
        let label = format!("Remove {count} nodes from canvas");
        let row = menu_item("canvas-group-menu-remove", label, "", true, &theme).on_click(
            cx.listener(|this, _, window, cx| {
                this.group_menu = None;
                this.update_workspace(cx, |ws, cx| ws.canvas_remove_selected(window, cx));
                cx.notify();
            }),
        );
        let compact = menu_item(
            "canvas-group-menu-compact",
            "Compact selection",
            "",
            true,
            &theme,
        )
        .on_click(cx.listener(|this, _, _, cx| {
            this.group_menu = None;
            this.update_workspace(cx, |ws, cx| ws.canvas_compact_selection(cx));
            cx.notify();
        }));
        let actions = selection_actions(ws)
            .into_iter()
            .map(|(name, label, _, action)| {
                menu_item(format!("canvas-group-menu-{name}"), label, "", true, &theme).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.group_menu = None;
                        this.run_selection(action, cx);
                        cx.notify();
                    }),
                )
            });
        let at = origin + point(px(x + 34.), px(y));
        Some(
            canvas_menu(
                "canvas-group-menu",
                div().child(compact).children(actions).child(row),
                &theme,
            )
            .absolute()
            .left(at.x)
            .top(at.y),
        )
    }

    /// A drag of nodes or a node's side ended: the flows are laid out again, what landed in
    /// a frame pushed back out.
    fn dropped(&mut self, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let canvas = workspace.read(cx).canvas();
        let mut by_hand = true;
        // Where they were: a task node moved alone leaves the rest of its flow there.
        let before: Vec<(Item, f32, f32)>;
        let items: Vec<Item> = match &self.drag {
            // Not a click: nothing moved.
            Some(Drag::Nodes { from, flow, .. })
                if (from.iter()).any(|(item, x, y)| {
                    canvas
                        .node(item)
                        .is_some_and(|node| (node.x, node.y) != (*x, *y))
                }) =>
            {
                by_hand = !flow;
                before = from.clone();
                from.iter().map(|(item, ..)| item.clone()).collect()
            }
            Some(Drag::Resize { item, from, .. })
                if canvas.node(item).is_some_and(|node| node.rect() != *from) =>
            {
                before = vec![(item.clone(), from.x, from.y)];
                vec![item.clone()]
            }
            _ => return,
        };
        self.update_workspace(cx, |ws, cx| {
            // A flow's nodes stay where they were put, however it's laid out.
            if by_hand {
                ws.update_canvas(|canvas| canvas.place_by_hand(&items, &before), cx);
            }
            ws.canvas_lay_out(&items, cx)
        });
    }

    /// Each task flow's frame (`Canvas::frame`), behind the nodes: dashed, with the task's
    /// `id · title` at its top left; brighter for the focused task's flow, the others dimmed.
    fn render_frames(&self, data: &Canvas, camera: &Camera, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(workspace) = self.workspace.upgrade() else {
            return Vec::new();
        };
        let ws = workspace.read(cx);
        let theme = Theme::get(cx);
        let focused = ws.canvas_focused_task();
        let zoom = camera.zoom;
        (data.flows.iter())
            .filter_map(|flow| {
                let rect = data.frame(&flow.task)?;
                let card = ws.canvas_task(&flow.task, cx)?;
                let is_focused = focused.as_deref() == Some(flow.task.as_str());
                let color = match is_focused {
                    true => theme.canvas_frame_focused,
                    false => theme.canvas_frame,
                };
                // Another task's than the focused one: dimmed, as its nodes are.
                let dim = focused.is_some() && !is_focused;
                let (x, y) = camera.to_screen((rect.x, rect.y));
                let selector = format!("canvas-frame-{}", flow.task);
                let label_selector = format!("canvas-frame-label-{}", flow.task);
                let label = format!("{} · {}", card.id, card.title);
                let task = flow.task.clone();
                Some(
                    div()
                        .debug_selector(move || selector)
                        .absolute()
                        .left(px(x))
                        .top(px(y))
                        .w(px(rect.w * zoom))
                        .h(px(rect.h * zoom))
                        .rounded(px(12. * zoom))
                        .border_1()
                        .border_dashed()
                        .border_color(rgb(color))
                        .when(dim, |this| this.opacity(DIM_OPACITY))
                        .child(
                            // A handle dragging the whole flow; a double-click focuses it.
                            div()
                                .id(SharedString::from(label_selector.clone()))
                                .debug_selector(move || label_selector)
                                .absolute()
                                .left(px(6. * zoom))
                                .top(px(2. * zoom))
                                .max_w(px((rect.w - 12.) * zoom))
                                .px(px(4. * zoom))
                                .py(px(1. * zoom))
                                .rounded(px(4. * zoom))
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11. * zoom))
                                .text_color(rgb(theme.canvas_frame_label))
                                .cursor_grab()
                                .hover(|this| this.bg(rgb(theme.canvas_frame_label_hover)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                                        window.focus(&this.focus_handle);
                                        cx.stop_propagation();
                                        this.press_frame(&task, event, cx);
                                    }),
                                )
                                .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                                .tooltip(Tooltip::text(format!(
                                    "{label}\nDrag to move the task area, double-click to focus it"
                                )))
                                .child(label),
                        )
                        .into_any_element(),
                )
            })
            .collect()
    }

    /// Mouse up anywhere: a marquee or a middle-button pan ends.
    fn mouse_up(&mut self, cx: &mut Context<Self>) {
        if matches!(self.drag, Some(Drag::Nodes { .. } | Drag::Resize { .. })) {
            self.dropped(cx);
            self.drag = None;
            return;
        }
        if self.marquee.take().is_some() || self.middle_pan {
            self.middle_pan = false;
            self.drag = None;
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.upgrade() else {
            return;
        };
        let delta = event.delta.pixel_delta(px(WHEEL_LINE));
        let (dx, dy): (f32, f32) = (delta.x.into(), delta.y.into());
        let camera = workspace.read(cx).canvas_camera();
        let camera = if event.modifiers.platform || event.modifiers.control {
            let at = self.local(event.position, cx);
            camera.zoomed_at(at, camera.zoom * (dy * 0.01).exp())
        } else {
            Camera {
                x: camera.x + dx,
                y: camera.y + dy,
                zoom: camera.zoom,
            }
        };
        workspace.update(cx, |ws, cx| {
            ws.update_canvas(|canvas| canvas.camera = camera, cx)
        });
    }

    fn key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Only the canvas' own keys: not while typing in a panel or the search.
        if !self.focus_handle.is_focused(window) {
            return;
        }
        let key = event.keystroke.key.as_str();
        let modifiers = &event.keystroke.modifiers;
        // Esc closes a Claude node's open bubble first.
        if key == "escape" && self.claude_escape(cx) {
            cx.stop_propagation();
            return;
        }
        // ⌘A: every node. Only here, with the canvas itself focused: a text box keeps its own.
        if modifiers.platform && !modifiers.control && !modifiers.alt && key == "a" {
            self.menu = None;
            self.group_menu = None;
            self.update_workspace(cx, |ws, cx| ws.canvas_select_all(cx));
            cx.stop_propagation();
            return;
        }
        if modifiers.platform || modifiers.control {
            return;
        }
        if modifiers.alt {
            // ⌥= / ⌥- / ⌥0: the selected node's content size.
            let Some(workspace) = self.workspace.upgrade() else {
                return;
            };
            let ws = workspace.read(cx);
            let Some(node) = (ws.canvas_selected()).and_then(|item| ws.canvas().node(item)) else {
                return;
            };
            let (item, scale) = (node.item.clone(), node.scale);
            let to = match key {
                "=" | "+" => scale + canvas::SCALE_STEP,
                "-" => scale - canvas::SCALE_STEP,
                "0" => 1.,
                _ => return,
            };
            self.set_scale(&item, to, cx);
            cx.stop_propagation();
            return;
        }
        if self.actions.is_some() {
            self.actions_key(key, window, cx);
            cx.stop_propagation();
            return;
        }
        match key {
            // An image's preview closes first.
            "escape" if self.preview.is_some() => self.preview = None,
            "/" => self.open_actions_centered(window, cx),
            "f" => self.update_workspace(cx, |ws, cx| ws.canvas_fit(cx)),
            "0" => self.update_workspace(cx, |ws, cx| ws.canvas_zoom(1., cx)),
            "=" | "+" => self.update_workspace(cx, |ws, cx| ws.canvas_zoom_by(ZOOM_STEP, cx)),
            "-" => self.update_workspace(cx, |ws, cx| ws.canvas_zoom_by(1. / ZOOM_STEP, cx)),
            // An open menu closes first; then the selection clears.
            "escape" if self.menu.is_some() || self.group_menu.is_some() => {
                self.menu = None;
                self.group_menu = None;
            }
            "escape" if self.close_rails(window, cx) => {}
            // The whole menu of the rail pointed at, else of the focused task's waiting node.
            "tab" => self.tab_into_rail(cx),
            "escape" => self.update_workspace(cx, |ws, cx| ws.canvas_select(None, cx)),
            "space" => self.space = true,
            // The focused task's suggested next step.
            "enter" => self.run_suggested(window, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Task `card`'s node, showing as much as `level` says.
    fn render_task(
        &mut self,
        card: TaskCard,
        level: TaskLevel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let id = card.id.clone();
        let ring = ring(card.state, &theme);
        let dots = card.agents.iter().enumerate().map(|(ix, agent)| {
            let status = agent.live.status;
            let color = status.map_or(theme.text_muted, |status| status_color(status, &theme));
            div()
                .id(SharedString::from(format!(
                    "canvas-task-{id}-agent-dot-{ix}"
                )))
                .size(rems(0.4375))
                .bg(rgb(color))
                .tooltip(Tooltip::text(status.map_or("Not started", Status::label)))
        });
        let live = card
            .live
            .clone()
            .and_then(|(dir, live)| match live.status? {
                // Answered from the agent's node, or its Claude.
                Status::NeedsPermission => {
                    let selector = format!("canvas-task-{id}-needs-you");
                    Some(
                        div()
                            .debug_selector(move || selector)
                            .flex()
                            .gap_1p5()
                            .min_w_0()
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(rgb(theme.agent_permission))
                                    .child("Needs you"),
                            )
                            .children(live.line.map(|line| {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .line_clamp(canvas::LIVE_LINES)
                                    .text_color(rgb(theme.text_muted))
                                    .child(line)
                            }))
                            .into_any_element(),
                    )
                }
                _ => {
                    let prefix = format!("canvas-task-{id}");
                    render_live_wrapped(
                        &live,
                        dir.clone(),
                        move |name| format!("{prefix}-{name}"),
                        move |_: &mut Self, cx| cx.emit(FocusAgent(dir.clone())),
                        canvas::LIVE_LINES,
                        cx,
                    )
                }
            });
        // The richer levels, each with what the one before shows.
        let summary = (level >= TaskLevel::Description && !card.summary.trim().is_empty())
            .then(|| self.render_task_summary(&id, card.summary.trim(), cx));
        // Each agent's status on a line, until its worktree's row shows it.
        let statuses = (level == TaskLevel::Status && !card.agents.is_empty()).then(|| {
            let selector = format!("canvas-task-{id}-agent-status");
            let lines: Vec<AnyElement> = (card.agents.iter().enumerate())
                .map(|(ix, agent)| self.render_agent_status(&id, ix, agent, cx))
                .collect();
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .pt_1p5()
                .border_t_1()
                .border_color(rgb(theme.border))
                .children(lines)
        });
        let worktrees = (level >= TaskLevel::Worktrees && !card.agents.is_empty()).then(|| {
            let selector = format!("canvas-task-{id}-worktrees");
            let buttons = level >= TaskLevel::Buttons;
            let rows: Vec<AnyElement> = (card.agents.iter().enumerate())
                .map(|(ix, agent)| self.render_task_worktree(&id, ix, agent, buttons, cx))
                .collect();
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_col()
                .gap_1p5()
                .pt_1p5()
                .border_t_1()
                .border_color(rgb(theme.border))
                .children(rows)
        });
        let actions = (level >= TaskLevel::Buttons).then(|| {
            let item = Item::Task { id: id.clone() };
            let offered = (self.workspace.upgrade())
                .map(|ws| task_actions(ws.read(cx), &id, &card))
                .unwrap_or_default();
            let buttons: Vec<_> = (offered.into_iter())
                .map(|(name, label, action)| {
                    let selector = format!("canvas-task-{id}-action-{name}");
                    let item = item.clone();
                    div()
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector)
                        .px_2()
                        .py_0p5()
                        .text_xs()
                        .bg(rgb(theme.button))
                        .cursor_pointer()
                        .hover(|style| style.bg(rgb(theme.button_hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.run(&item, action, window, cx);
                            cx.notify();
                        }))
                })
                .collect();
            let selector = format!("canvas-task-{id}-actions");
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_wrap()
                .gap_1()
                .children(buttons)
        });
        let open_panel = (level >= TaskLevel::Full).then(|| {
            let selector = format!("canvas-task-{id}-open-panel");
            let item = Item::Task { id: id.clone() };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .gap_1p5()
                .py_1()
                .border_1()
                .border_dashed()
                .border_color(rgb(theme.border))
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(
                    "Everything about the task: its plan, summaries, changes",
                ))
                .child("Open the full Task panel")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(&item, MenuAction::TaskPanel, window, cx);
                }))
        });
        let close = self.close_button(&Item::Task { id: id.clone() }, false, cx);
        let selector = format!("canvas-task-{id}");
        div()
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .px(rems(0.875))
            .py(rems(0.75))
            .text_size(rems(0.8125))
            // Its blocks keep their height, cut at the bottom when it's too short for them.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .child(ring)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(card.id.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px_1p5()
                            .py_0p5()
                            .border_1()
                            .border_color(rgb(theme.border))
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(card.stage),
                    )
                    .children(close),
            )
            .child(
                div()
                    .debug_selector({
                        let selector = format!("canvas-task-{id}-title");
                        move || selector
                    })
                    .flex_none()
                    .min_w_0()
                    .text_size(rems(0.9375))
                    .line_clamp(2)
                    .text_color(rgb(theme.text_bright))
                    .child(card.title),
            )
            // Its agents' dots and the live line, when it has either.
            .when(!card.agents.is_empty() || live.is_some(), |this| {
                this.child(
                    div()
                        .flex()
                        .flex_none()
                        .items_start()
                        .gap_2()
                        .min_w_0()
                        // By the live line's first line.
                        .child(
                            div()
                                .flex()
                                .flex_none()
                                .gap_1()
                                .pt(rems(0.3))
                                .children(dots),
                        )
                        .children(live.map(|live| div().flex_1().min_w_0().child(live))),
                )
            })
            .children(summary)
            .children(statuses)
            .children(worktrees)
            .children(actions)
            .children(open_panel)
            .into_any_element()
    }

    /// Task `id`'s summary, clipped to a few lines with "Show more" when it's long.
    fn render_task_summary(&self, id: &str, summary: &str, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let expanded = self.expanded.contains(id);
        // Roughly more than the clamp shows at a node's usual width.
        let long = canvas::summary_is_long(summary);
        let selector = format!("canvas-task-{id}-summary");
        let toggle = long.then(|| {
            let selector = format!("canvas-task-{id}-summary-toggle");
            let id = id.to_string();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .text_color(rgb(theme.markdown_link))
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(if expanded { "Show less" } else { "Show more" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.expanded.remove(&id) {
                        this.expanded.insert(id.clone());
                    }
                    cx.notify();
                }))
        });
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .flex_col()
            .text_xs()
            .child(
                div()
                    .text_color(rgb(theme.text))
                    .when(!expanded, |this| this.line_clamp(canvas::SUMMARY_LINES))
                    // The clamp counts wrapped lines of one paragraph, not line breaks: its
                    // lines run on while it's clipped.
                    .child(selectable(
                        SharedString::from(format!("canvas-task-{id}-summary-text")),
                        match expanded {
                            true => summary.to_string(),
                            false => summary.split_whitespace().collect::<Vec<_>>().join(" "),
                        },
                    )),
            )
            .children(toggle)
            .into_any_element()
    }

    /// The "⋮" button on the `ix`th agent's line of task `id`'s node: the agent node's menu,
    /// its panels opening next to the task's node.
    fn agent_menu_button(
        &self,
        id: &str,
        ix: usize,
        worktree: &Path,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let selector = format!("canvas-task-{id}-agent-menu-{ix}");
        let menu = Menu {
            item: Item::Agent {
                worktree: worktree.to_path_buf(),
            },
            on: Item::Task { id: id.into() },
            at: None,
            above: false,
        };
        let open =
            (self.menu.as_ref()).is_some_and(|open| open.item == menu.item && open.on == menu.on);
        icon_button(
            SharedString::from(selector.clone()),
            Icon::MoreVertical,
            if open { theme.text } else { theme.text_muted },
            &theme,
        )
        .debug_selector(move || selector)
        .flex_none()
        .tooltip(Tooltip::text("Agent actions: its Claude, its panels"))
        .on_click(cx.listener(move |this, event: &gpui::ClickEvent, _, cx| {
            // Not also the line's click, which focuses its Claude.
            cx.stop_propagation();
            this.menu = Some(Menu {
                at: Some(event.position()),
                ..menu.clone()
            });
            cx.notify();
        }))
    }

    /// The `ix`th agent of task `id` on a line: its status dot, name and what it's doing (or
    /// that it needs you); a click focuses its Claude.
    fn render_agent_status(
        &self,
        id: &str,
        ix: usize,
        row: &AgentRow,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let status = row.live.status;
        let selector = format!("canvas-task-{id}-agent-status-{ix}");
        let dir = row.agent.worktree.clone();
        let prefix = selector.clone();
        let live = render_live_wrapped(
            &row.live,
            dir.clone(),
            move |name| format!("{prefix}-{name}"),
            move |_: &mut Self, cx| cx.emit(FocusAgent(dir.clone())),
            canvas::LIVE_LINES,
            cx,
        );
        let menu = self.agent_menu_button(id, ix, &row.agent.worktree, cx);
        div()
            .debug_selector(move || selector)
            .flex()
            .items_start()
            .gap_1p5()
            .min_w_0()
            .text_xs()
            .child(
                div()
                    .flex()
                    .flex_shrink_0()
                    .max_w_1_3()
                    .items_center()
                    .gap_1p5()
                    .child(status_dot(status, &theme).flex_none())
                    .child(div().min_w_0().truncate().child(row.agent.name.clone())),
            )
            .child(div().flex_1().min_w_0().children(live.or_else(|| {
                let idle = if status.is_none() { "Not running" } else { "" };
                Some(
                    div()
                        .text_color(rgb(theme.text_muted))
                        .child(idle)
                        .into_any_element(),
                )
            })))
            .child(menu)
            .into_any_element()
    }

    /// The `ix`th agent of task `id` as its worktree's row: status, repo · branch, changes,
    /// PR or stacked PRs, then what it's doing, and with `buttons` its panels' buttons.
    fn render_task_worktree(
        &self,
        id: &str,
        ix: usize,
        row: &AgentRow,
        buttons: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let agent = &row.agent;
        let counts = (self.counts.read(cx).get(&agent.worktree))
            .and_then(|counts| diff_counts::label(&counts, &theme));
        let selector = format!("canvas-task-{id}-worktree-{ix}");
        let prefix = format!("canvas-task-{id}");
        let key = ix.to_string();
        let pr = render_pr(
            &prefix,
            &key,
            &agent.worktree,
            Some(&self.statuses),
            &theme,
            cx,
        );
        let stack = render_stack(&prefix, &key, agent, Some(&self.statuses), &theme, cx);
        let live = {
            let prefix = format!("{selector}-live");
            let dir = agent.worktree.clone();
            render_live_wrapped(
                &row.live,
                agent.worktree.clone(),
                move |name| format!("{prefix}-{name}"),
                move |_: &mut Self, cx| cx.emit(FocusAgent(dir.clone())),
                canvas::LIVE_LINES,
                cx,
            )
        };
        let menu = self.agent_menu_button(id, ix, &agent.worktree, cx);
        let buttons = buttons.then(|| {
            let selector = format!("canvas-task-{id}-worktree-buttons-{ix}");
            let icons = open_buttons(
                &format!("canvas-task-{id}-worktree-{ix}"),
                &agent.worktree,
                cx,
            );
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_wrap()
                .items_center()
                .gap_0p5()
                .children(icons)
        });
        let dir = agent.worktree.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_col()
            .gap_0p5()
            .px_1()
            .text_xs()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text(format!(
                "{} · {} — focus its Claude",
                agent.name, row.place
            )))
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.stop_propagation();
                cx.emit(FocusAgent(dir.clone()))
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(status_dot(row.live.status, &theme).flex_none())
                    .child(
                        div()
                            .flex_shrink_0()
                            .max_w_1_3()
                            .truncate()
                            .child(format!("{} ·", agent.name)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(row.color.unwrap_or(theme.text)))
                            .child(row.place.clone()),
                    )
                    .children(counts)
                    .children(pr)
                    .children(stack)
                    .child(menu),
            )
            .children(live.map(|live| div().pl(rems(0.9)).min_w_0().child(live)))
            .children(buttons)
            .into_any_element()
    }

    /// The "Remove worktree…" button of `worktree` on node `on`, when the sidebar offers its
    /// removal (`Workspace::removable_at`): its confirm.
    fn remove_worktree_button(
        &self,
        on: &Item,
        worktree: &Path,
        selector: String,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let ws = self.workspace.upgrade()?;
        ws.read(cx).removable_at(worktree)?;
        let (item, action) = match on {
            Item::Repo { path } => {
                let card = ws.read(cx).canvas_repo(path)?;
                let ix = card.worktrees.iter().position(|w| w.path == worktree)?;
                (on.clone(), MenuAction::RemoveRepoWorktree(ix))
            }
            _ => (on.clone(), MenuAction::RemoveWorktree),
        };
        Some(
            icon_button(
                SharedString::from(selector.clone()),
                Icon::Trash,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector)
            .tooltip(Tooltip::text("Remove worktree…"))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.run(&item, action, window, cx);
            }))
            .into_any_element(),
        )
    }

    /// The stacked PRs button of the branch in `worktree` on node `from`, as its sidebar
    /// heading's (`Workspace::stack_parts`, the parts with a PR): its parts on hover, a click
    /// opening its PR's node next to `from`.
    fn stack_parts_button(
        &self,
        worktree: &Path,
        from: &Item,
        selector: String,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let ws = self.workspace.upgrade()?;
        let parts: Vec<_> = (ws.read(cx).stack_parts(worktree, cx).into_iter())
            .filter(|(part, status)| pr_status::part_number(part, status).is_some())
            .collect();
        if parts.is_empty() {
            return None;
        }
        let theme = Theme::get(cx);
        let (dir, from) = (worktree.to_path_buf(), from.clone());
        Some(
            pr_status::stack_button(selector.clone(), parts.len(), &theme)
                .hoverable_tooltip(pr_status::stack_popover(format!("{selector}-part"), parts))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let (dir, from) = (dir.clone(), from.clone());
                    this.update_workspace(cx, |ws, cx| {
                        if !ws.canvas_open_pr(&dir, None, Some(from.clone()), cx) {
                            ws.canvas_open_from(from, |ws| {
                                ws.open_pr(dir, window, cx);
                            });
                        }
                    });
                }))
                .into_any_element(),
        )
    }

    /// The PR badge of `worktree`'s branch on node `from`, once it has a PR: opening the PR's
    /// node next to `from`, else (no node for it) its PR panel.
    fn pr_badge(
        &self,
        worktree: &Path,
        from: &Item,
        selector: String,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let theme = Theme::get(cx);
        let PrStatus::Pr(pr) = self.statuses.read(cx).get(worktree) else {
            return None;
        };
        let (dir, from) = (worktree.to_path_buf(), from.clone());
        Some(
            pr_status::badge(SharedString::from(selector.clone()), &pr, &theme)
                .debug_selector(move || selector)
                .tooltip(Tooltip::text(pr_status::tooltip(&pr)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    let (dir, from) = (dir.clone(), from.clone());
                    this.update_workspace(cx, |ws, cx| {
                        if !ws.canvas_open_pr(&dir, None, Some(from.clone()), cx) {
                            ws.canvas_open_from(from, |ws| {
                                ws.open_pr(dir, window, cx);
                            });
                        }
                    });
                })),
        )
    }

    /// Agent `card`'s node (in `worktree`) at `level` (`w` wide, world at 100% content): its
    /// status dot, name and status, then as it's bigger what it's doing (or asks, answered in
    /// place), its worktree's row, buttons opening its panels with the PR action it needs, and
    /// its todo list's current item and latest work summary.
    /// Lead `card`'s node at `level`: "Lead", its status dot and pill; then, taller, a body
    /// that scrolls with what it's doing (or asks, answered in place), its last progress notes,
    /// a card per agent of its plan (a changed one marked, its brief expanding), the plan's note,
    /// each a section that folds, and a button opening its Claude.
    fn render_lead(
        &mut self,
        card: LeadCard,
        level: LeadLevel,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let item = Item::Lead {
            task: card.task.clone(),
        };
        let prefix = format!("canvas-{}", node_key(&item));
        let pill_color = match card.status {
            _ if card.needs_you => theme.agent_permission,
            canvas::LeadStatus::Planning => theme.agent_working,
            canvas::LeadStatus::Watching => theme.agent_done,
            _ => theme.text_muted,
        };
        let pill = {
            let selector = format!("{prefix}-status");
            div()
                .debug_selector(move || selector)
                .flex_none()
                .px_1p5()
                .border_1()
                .border_color(rgb(pill_color))
                .text_xs()
                .text_color(rgb(pill_color))
                .child(card.status.label())
        };
        let status = card.live.status;
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(status_dot(status, &theme))
            .child(
                div()
                    .id(SharedString::from(format!("{prefix}-name")))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.canvas_lead))
                    .tooltip(Tooltip::text(format!("Task {}'s lead", card.task)))
                    .child("Lead"),
            )
            .child(pill)
            .children(self.close_button(&item, false, cx));
        let selector = prefix.clone();
        let root = div()
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .px(rems(0.75))
            .py(rems(0.625))
            .text_size(rems(0.8125))
            .child(header);
        if level == LeadLevel::Compact {
            return root.into_any_element();
        }
        let task = card.task.clone();
        let live = {
            let input = (card.live.questions.first()).map(|_| {
                self.answer_inputs
                    .entry(card.dir.clone())
                    .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or answer…", cx)))
                    .clone()
            });
            let (live_prefix, task) = (prefix.clone(), card.task.clone());
            render_live(
                &card.live,
                card.dir.clone(),
                input,
                move |name| format!("{live_prefix}-{name}"),
                move |this: &mut Self, cx| {
                    let item = Item::Lead { task: task.clone() };
                    this.update_workspace(cx, |ws, cx| ws.canvas_focus(&item, cx));
                },
                cx,
            )
        };
        let live = live.map(|live| {
            let selector = format!("{prefix}-doing");
            let label = if card.live.status == Some(Status::NeedsPermission) {
                "Asks"
            } else {
                "Now"
            };
            let body = div()
                .debug_selector(move || selector)
                .flex_none()
                .child(live);
            self.lead_section(&task, "now", label.into(), body.into_any_element(), cx)
        });
        let recent = (!card.recent.is_empty()).then(|| {
            let selector = format!("{prefix}-recent");
            let body = div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_col()
                .gap_0p5()
                .min_w_0()
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .children((card.recent.iter().enumerate()).map(|(ix, line)| {
                    div().min_w_0().whitespace_normal().child(selectable(
                        SharedString::from(format!("{prefix}-recent-{ix}")),
                        format!("✓ {line}"),
                    ))
                }));
            let title = format!("Recent · {}", card.recent.len());
            self.lead_section(&task, "recent", title, body.into_any_element(), cx)
        });
        let plan = (!card.plan.is_empty()).then(|| {
            let cards: Vec<AnyElement> = (card.plan.iter().enumerate())
                .map(|(ix, agent)| self.render_plan_card(&task, ix, agent, cx))
                .collect();
            let selector = format!("{prefix}-plan");
            let body = div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .children(cards);
            let title = match card.plan.len() {
                1 => "Plan · 1 agent".to_string(),
                n => format!("Plan · {n} agents"),
            };
            self.lead_section(&task, "plan", title, body.into_any_element(), cx)
        });
        let note = (!card.note.is_empty()).then(|| {
            let selector = format!("{prefix}-note");
            let body = div()
                .debug_selector(move || selector)
                .flex_none()
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .whitespace_normal()
                .child(selectable(
                    SharedString::from(format!("{prefix}-note-text")),
                    card.note.clone(),
                ));
            self.lead_section(
                &task,
                "note",
                "Plan note".into(),
                body.into_any_element(),
                cx,
            )
        });
        let open_panel = {
            let selector = format!("{prefix}-open-panel");
            let item = item.clone();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .py_1()
                .border_1()
                .border_dashed()
                .border_color(rgb(theme.border))
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(
                    "The lead's Claude Code, reopened if it's closed",
                ))
                .child("Open the lead's Claude")
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run(&item, MenuAction::Claude, window, cx);
                }))
        };
        // Its body scrolls under the header; the wheel scrolls it rather than the canvas
        // while there's more of it to see (⌘ / ctrl still zoom).
        let scroll = (self.lead_scrolls.entry(card.task.clone()))
            .or_default()
            .clone();
        let selector = format!("{prefix}-body");
        let body = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .gap_1p5()
            .overflow_y_scroll()
            .track_scroll(&scroll)
            .on_scroll_wheel({
                let scroll = scroll.clone();
                cx.listener(move |_, event: &ScrollWheelEvent, _, cx| {
                    let zoom = event.modifiers.platform || event.modifiers.control;
                    if !zoom && scroll.max_offset().height > px(0.) {
                        cx.stop_propagation();
                    }
                })
            })
            .children(live)
            .children(recent)
            .children(plan)
            .children(note)
            .child(open_panel);
        root.child(body).into_any_element()
    }

    /// One part of a lead's node (`render_lead`): its title with a chevron folding it, then
    /// `body` unless folded.
    fn lead_section(
        &self,
        task: &str,
        part: &'static str,
        title: String,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let key = (task.to_string(), part);
        let folded = self.lead_folded.contains(&key);
        let selector = format!("canvas-lead-{task}-{part}-toggle");
        let toggle = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(rgb(theme.text_muted))
            .cursor_pointer()
            .hover(|style| style.text_color(rgb(theme.text)))
            .child(
                icon(if folded {
                    Icon::ChevronRight
                } else {
                    Icon::ChevronDown
                })
                .text_color(rgb(theme.text_muted)),
            )
            .child(title)
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.lead_folded.remove(&key) {
                    this.lead_folded.insert(key.clone());
                }
                cx.notify();
            }));
        div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(toggle)
            .when(!folded, |this| this.child(body))
            .into_any_element()
    }

    /// Plan agent `agent` (the `ix`th) on task `task`'s lead node: name · repo, "changed"
    /// when the lead changed it, its brief clipped to a few lines until a click expands it.
    fn render_plan_card(
        &self,
        task: &str,
        ix: usize,
        agent: &PlanCard,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let prefix = format!("canvas-lead-{task}");
        let key = (task.to_string(), ix);
        let open = self.lead_briefs.contains(&key);
        let brief_key = key.clone();
        let changed = agent.changed.then(|| {
            let selector = format!("{prefix}-plan-{ix}-changed");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex_none()
                .text_color(rgb(theme.agent_permission))
                .tooltip(Tooltip::text(
                    "The lead changed this agent since its plan before",
                ))
                .child("changed")
        });
        let selector = format!("{prefix}-plan-{ix}");
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .flex_col()
            .min_w_0()
            .px(rems(0.4375))
            .py(rems(0.4375))
            .border_1()
            .border_color(rgb(theme.border))
            .text_xs()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.hover)))
            .tooltip(Tooltip::text(if open {
                "Click to show less"
            } else {
                "Click to show all of its brief"
            }))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                if !this.lead_briefs.remove(&key) {
                    this.lead_briefs.insert(key.clone());
                }
                cx.notify();
            }))
            .child(
                div()
                    .debug_selector({
                        let selector = format!("{prefix}-plan-{ix}-name");
                        move || selector
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        icon(if open {
                            Icon::ChevronDown
                        } else {
                            Icon::ChevronRight
                        })
                        .text_color(rgb(theme.text_muted)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.canvas_agent))
                            .child(format!("{} · {}", agent.name, agent.repo)),
                    )
                    .children(changed),
            )
            .child({
                let selector = format!("{prefix}-plan-{ix}-brief");
                // Clipped by its height, not `line_clamp`: gpui's shaped text cache doesn't
                // tell a clamped text from the same one unclamped, so it'd stay clipped.
                let line = 1.;
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .whitespace_normal()
                    .line_height(rems(line))
                    .when(!open, |this| {
                        this.max_h(rems(canvas::LEAD_BRIEF_LINES as f32 * line))
                            .overflow_hidden()
                    })
                    // Selectable; a click without a drag folds it as the card's does.
                    .child({
                        let (view, key) = (cx.entity().downgrade(), brief_key);
                        selectable(
                            SharedString::from(format!("{prefix}-plan-{ix}-brief-text")),
                            agent.brief.clone(),
                        )
                        .on_click_all(move |_, cx| {
                            view.update(cx, |this, cx| {
                                if !this.lead_briefs.remove(&key) {
                                    this.lead_briefs.insert(key.clone());
                                }
                                cx.notify();
                            })
                            .ok();
                        })
                    })
            })
            .into_any_element()
    }

    fn render_agent(
        &mut self,
        worktree: &Path,
        card: AgentCard,
        (level, w): (AgentLevel, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let item = Item::Agent {
            worktree: worktree.to_path_buf(),
        };
        let close = self.close_button(&item, false, cx);
        let prefix = format!("canvas-{}", node_key(&item));
        let color = card.color.unwrap_or(theme.text);
        let status = card.live.status;
        let status_label = match status {
            Some(Status::Working) => "Working",
            Some(Status::NeedsPermission) => "Needs you",
            Some(Status::Done) => "Done",
            None => "Not running",
        };
        let live = (level >= AgentLevel::Live).then(|| {
            let input = (card.live.questions.first()).map(|_| {
                self.answer_inputs
                    .entry(worktree.to_path_buf())
                    .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or answer…", cx)))
                    .clone()
            });
            let (prefix, dir) = (prefix.clone(), worktree.to_path_buf());
            render_live(
                &card.live,
                worktree.to_path_buf(),
                input,
                move |name| format!("{prefix}-{name}"),
                move |_: &mut Self, cx| cx.emit(FocusAgent(dir.clone())),
                cx,
            )
        });
        let row = (level >= AgentLevel::Worktree).then(|| {
            let counts = (self.counts.read(cx).get(worktree))
                .and_then(|counts| diff_counts::label(&counts, &theme));
            // Badges open the PR's node, next to this one (`OpenPr`, `Workspace::show_pr`).
            let pr = render_pr(&prefix, "node", worktree, Some(&self.statuses), &theme, cx);
            let stack = render_stack(
                &prefix,
                "node",
                &card.agent,
                Some(&self.statuses),
                &theme,
                cx,
            );
            // As its worktree's sidebar heading: Pull when behind origin's, its removal.
            let behind = diff_counts::render_behind(
                &self.counts,
                worktree,
                &format!("{prefix}-behind"),
                &theme,
                cx,
            );
            let remove =
                self.remove_worktree_button(&item, worktree, format!("{prefix}-remove"), cx);
            let selector = format!("{prefix}-worktree");
            div()
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .items_center()
                .gap_1p5()
                .min_w_0()
                .text_xs()
                .child(
                    div()
                        .id(SharedString::from(format!("{prefix}-place")))
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(color))
                        .tooltip(Tooltip::text(card.place.clone()))
                        .child(card.place.clone()),
                )
                .children(counts)
                .children(behind)
                .children(pr)
                .children(stack)
                .children(remove)
        });
        let buttons = (level >= AgentLevel::Buttons).then(|| {
            let actions = self
                .workspace
                .upgrade()
                .map(|ws| ws.read(cx).pr_actions().clone());
            let action = actions.as_ref().and_then(|actions| {
                let statuses = Some(&self.statuses);
                render_pr_action(
                    &prefix,
                    "node",
                    &card.agent,
                    None,
                    statuses,
                    actions,
                    &theme,
                    cx,
                )
            });
            let failure = actions.as_ref().and_then(|actions| {
                render_pr_failure(&prefix, "node", worktree, actions, &theme, cx)
            });
            let selector = format!("{prefix}-buttons");
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1p5()
                .text_xs()
                .child(
                    div()
                        .debug_selector(move || selector)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_0p5()
                        .children(open_buttons(&prefix, worktree, cx)),
                )
                .children(action.map(|action| div().flex().child(action)))
                .children(failure)
        });
        let todo = (level >= AgentLevel::Full)
            .then_some(card.todo.clone())
            .flatten()
            .map(|todo| {
                let selector = format!("{prefix}-todo");
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .tooltip(Tooltip::text(format!("Its todo list: {todo}")))
                    .child(icon(Icon::Tasks).flex_none())
                    .child(div().min_w_0().truncate().child(selectable(
                        SharedString::from(format!("{prefix}-todo-text")),
                        todo,
                    )))
            });
        let summary = card.agent.work_summary.trim();
        let summary = (level >= AgentLevel::Full && !summary.is_empty())
            .then(|| self.render_description(&item, summary, worktree, w, cx));
        // Files dropped on it, at any size: its Claude's transcript read on so they go once a
        // prompt took them (its Claude's node may not be on the canvas).
        if !card.dropped.is_empty() {
            self.update_workspace(cx, |ws, cx| ws.canvas_load_agent_turns(worktree, cx));
        }
        let dropped = self.render_dropped(&prefix, &item, &card.dropped, cx);
        let selector = prefix.clone();
        div()
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .px(rems(0.75))
            .py(rems(0.625))
            .text_size(rems(0.8125))
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .child(status_dot(status, &theme))
                    .child(
                        div()
                            .id(SharedString::from(format!("{prefix}-name")))
                            .debug_selector({
                                let selector = format!("{prefix}-name");
                                move || selector
                            })
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(color))
                            .tooltip(Tooltip::text(format!(
                                "{} · {} (task {})",
                                card.agent.name, card.place, card.task
                            )))
                            .child(card.agent.name.clone()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(
                                status.map_or(theme.text_muted, |s| status_color(s, &theme))
                            ))
                            .child(status_label),
                    )
                    .children(close),
            )
            .children(live.flatten().map(|live| {
                let selector = format!("{prefix}-doing");
                div()
                    .debug_selector(move || selector)
                    .flex_none()
                    .child(live)
            }))
            .children(dropped)
            .children(row)
            .children(buttons)
            .children(todo)
            .children(summary)
            .into_any_element()
    }

    /// PR `card`'s node (`item`) at `level` (`w` wide, world at 100% content): its badge, repo ·
    /// branch → base and state, its tracked row's "Ask agent…" box (`ask`) while open, then as
    /// it's bigger its title, changes and where it's checked out with what its tracked row's
    /// agent is doing (or asks), its buttons (with its row's update and walkthrough as they
    /// run), its description, and an open PR's edit form.
    fn render_pr_node(
        &mut self,
        item: &Item,
        card: PrCard,
        (level, w): (PrLevel, f32),
        ask: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let close = self.close_button(item, false, cx);
        let key = node_key(item);
        let part = StackPart {
            pr: card.number,
            ..StackPart::default()
        };
        let badge = {
            let selector = format!("canvas-{key}-badge");
            let tooltip = match &card.status {
                PrStatus::Pr(pr) => pr_status::tooltip(pr),
                _ => format!(
                    "PR #{} (not looked up yet)",
                    card.number.unwrap_or_default()
                ),
            };
            // Its page: its overview is on its nodes, its panel in "⋮" ("Open in panel").
            let tooltip = match card.url.is_empty() {
                true => tooltip,
                false => format!("{tooltip}\nClick to open it on GitHub"),
            };
            let (item, url) = (item.clone(), card.url.clone());
            pr_status::part_badge(
                SharedString::from(selector.clone()),
                &part,
                card.status.clone(),
                &theme,
            )
            .map(|badge| {
                badge
                    .debug_selector(move || selector)
                    .tooltip(Tooltip::text(tooltip))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        match url.is_empty() {
                            true => this.run(&item, MenuAction::Focus, window, cx),
                            false => cx.open_url(&url),
                        }
                    }))
            })
        };
        let state = match &card.status {
            PrStatus::Pr(pr) => Some((
                pr_status::state_name(pr),
                pr_status::state_color(pr, &theme),
            )),
            _ => None,
        };
        let open_pr = match &card.status {
            PrStatus::Pr(pr) if pr.state == "OPEN" => Some(pr.clone()),
            _ => None,
        };
        let body = match &card.status {
            PrStatus::Pr(pr) => pr.body.trim().to_string(),
            _ => String::new(),
        };
        let title = match &card.status {
            PrStatus::Pr(pr) => pr.title.clone(),
            PrStatus::NoPr => "No PR yet".to_string(),
            PrStatus::Unknown => "Not looked up yet".to_string(),
        };
        let counts = (card.worktree.as_ref())
            .and_then(|worktree| self.counts.read(cx).get(worktree))
            .and_then(|counts| diff_counts::label(&counts, &theme));
        let place = card.worktree.as_ref().map(|worktree| {
            let name = crate::paths::folder_name(worktree);
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap_1()
                .text_color(rgb(theme.text_muted))
                .child(icon(Icon::GitBranch).flex_none())
                .child(div().min_w_0().truncate().child(name))
        });
        let live = card.live.clone().and_then(|(dir, live)| {
            let input = (live.questions.first()).map(|_| {
                self.answer_inputs
                    .entry(dir.clone())
                    .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or answer…", cx)))
                    .clone()
            });
            let prefix = format!("canvas-{key}");
            let open = dir.clone();
            render_live(
                &live,
                dir,
                input,
                move |name| format!("{prefix}-{name}"),
                move |_: &mut Self, cx| cx.emit(FocusAgent(open.clone())),
                cx,
            )
        });
        let arrow = match card.base.as_str() {
            "" => card.branch.clone(),
            base => format!("{} → {base}", card.branch),
        };
        // Which repo it's in: the branch alone doesn't say, with several repos.
        let repo = {
            let selector = format!("canvas-{key}-repo");
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex_none()
                .max_w(relative(0.5))
                .truncate()
                .text_xs()
                .text_color(rgb(theme.text))
                .tooltip(Tooltip::text(crate::paths::home_relative(&card.repo)))
                .child(crate::paths::folder_name(&card.repo))
        };
        let checking_out = (card.top && card.asking).then(|| {
            div()
                .debug_selector({
                    let selector = format!("canvas-{key}-agent-checking-out");
                    move || selector
                })
                .flex_none()
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .child("Checking out its branches for the agent…")
        });
        let actions = (level >= PrLevel::Actions)
            .then(|| self.render_pr_buttons(item, &card, cx))
            .flatten();
        let status = (level >= PrLevel::Actions)
            .then(|| self.render_pr_status(item, &card, cx))
            .flatten();
        let description = (level >= PrLevel::Description
            && level < PrLevel::Full
            && !body.is_empty())
        .then(|| {
            let dir = card.worktree.as_ref().unwrap_or(&card.repo);
            self.render_description(item, &body, dir, w, cx)
        });
        // An open PR's own form, made the first time it shows (`pr_edit`, as the PR panel's).
        let form = (level == PrLevel::Full)
            .then(|| open_pr.map(|pr| self.pr_edit(item, &card, &pr, cx)))
            .flatten();
        let selector = format!("canvas-{key}");
        div()
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .px(rems(0.75))
            .py(rems(0.625))
            .text_size(rems(0.8125))
            // Its blocks keep their height, cut at the bottom when it's too short for them.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .children(badge)
                    .child(repo)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(rgb(theme.text_muted))
                            .child(arrow),
                    )
                    .children(state.map(|(name, color)| {
                        div()
                            .flex_none()
                            .text_xs()
                            .text_color(rgb(color))
                            .child(name)
                    }))
                    .children(close),
            )
            .children(ask.map(|ask| div().flex_none().mx(rems(-0.25)).child(ask)))
            .when(level >= PrLevel::Title && form.is_none(), |this| {
                this.child(
                    div()
                        .debug_selector({
                            let selector = format!("canvas-{key}-title");
                            move || selector
                        })
                        .flex_none()
                        .min_w_0()
                        .line_clamp(2)
                        .text_color(rgb(theme.text_bright))
                        .child(selectable(
                            SharedString::from(format!("canvas-{key}-title-text")),
                            title,
                        )),
                )
            })
            .when(level >= PrLevel::Details, |this| {
                let selector = format!("canvas-{key}-details");
                this.when(counts.is_some() || place.is_some(), |this| {
                    this.child(
                        div()
                            .debug_selector(move || selector)
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap_2()
                            .min_w_0()
                            .text_xs()
                            .children(counts)
                            .children(place),
                    )
                })
                .children(live.map(|live| div().flex_none().child(live)))
                .children(checking_out)
            })
            .children(actions)
            .children(status)
            .children(description)
            .children(form.map(|form| div().flex_none().child(form)))
            .into_any_element()
    }

    /// PR node `item`'s (`card`'s) action buttons: its "⋮" menu's actions on it (`pr_buttons`)
    /// and, for a task agent's, the PR action it needs run in place (Create PR, …) as the Task
    /// panel runs it, with its failure under them.
    fn render_pr_buttons(
        &self,
        item: &Item,
        card: &PrCard,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let key = node_key(item);
        let workspace = self.workspace.upgrade()?;
        let ws = workspace.read(cx);
        let buttons: Vec<_> = (pr_buttons(ws, card, cx).into_iter())
            .map(|(name, label, action)| {
                let selector = format!("canvas-{key}-action-{name}");
                let item = item.clone();
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .px_2()
                    .py_0p5()
                    .text_xs()
                    .bg(rgb(theme.button))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run(&item, action, window, cx);
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();
        let agent = pr_agent(ws, card).cloned();
        let (statuses, actions) = (ws.pr_statuses().clone(), ws.pr_actions().clone());
        let prefix = format!("canvas-{key}");
        let (create, failure) = match &agent {
            Some(agent) => (
                render_pr_action(
                    &prefix,
                    "node",
                    agent,
                    None,
                    Some(&statuses),
                    &actions,
                    &theme,
                    cx,
                ),
                render_pr_failure(&prefix, "node", &agent.worktree, &actions, &theme, cx),
            ),
            None => (None, None),
        };
        if buttons.is_empty() && create.is_none() && failure.is_none() {
            return None;
        }
        let selector = format!("canvas-{key}-actions");
        let row = div()
            .flex()
            .flex_none()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .debug_selector(move || selector)
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .children(buttons)
                    .children(create),
            )
            .children(failure.map(|failure| div().text_xs().child(failure)))
            .into_any_element();
        Some(row)
    }

    /// Whether PR node `card` shows its tracked row's update run or walkthrough's state
    /// (`render_pr_status`): its top node, while there's one.
    fn pr_status_shown(&self, card: &PrCard, cx: &App) -> bool {
        let Some(workspace) = self.workspace.upgrade() else {
            return false;
        };
        let updates = workspace.read(cx).stack_updates().read(cx);
        let run = (card.plan.as_ref()).is_some_and(|(key, _)| updates.run(key).is_some());
        card.top
            && card.row.is_some()
            && (run || card.generating || card.walk_checking_out || card.refusal.is_some())
    }

    /// Under a tracked row's top node's buttons: its "Update from main" run, each branch's
    /// step (as its panel draws it), and its walkthrough being checked out for or generated
    /// (with Stop), or why it couldn't be.
    fn render_pr_status(
        &self,
        item: &Item,
        card: &PrCard,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.pr_status_shown(card, cx) {
            return None;
        }
        let theme = Theme::get(cx);
        let key = node_key(item);
        let updates = self.workspace.upgrade()?.read(cx).stack_updates().clone();
        let run = (card.plan.as_ref()).and_then(|(plan, _)| {
            stack_updates::render_plan(&updates, plan, &format!("canvas-{key}-run"), &theme, cx)
        });
        let preparing = card.walk_checking_out.then(|| {
            div()
                .debug_selector({
                    let selector = format!("canvas-{key}-walkthrough-checking-out");
                    move || selector
                })
                .flex()
                .items_center()
                .gap_1p5()
                .text_color(rgb(theme.text_muted))
                .child(crate::icon::spinner(theme.agent_working))
                .child("Checking out its branches for the walkthrough…")
        });
        let generating = (card.row.as_ref()).filter(|_| card.generating).map(|id| {
            let subject = Subject::Tracked(id.clone());
            generating_walkthrough(&subject, "canvas-tracked", &theme, cx)
        });
        let refusal = card.refusal.clone().map(|text| {
            div()
                .debug_selector({
                    let selector = format!("canvas-{key}-refusal");
                    move || selector
                })
                .text_color(rgb(theme.error))
                .child(text)
        });
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap_1()
                .text_xs()
                .children(run)
                .children(preparing)
                .children(generating)
                .children(refusal)
                .into_any_element(),
        )
    }

    /// Node `item`'s Markdown `body` (a PR's description, an agent's work summary; relative
    /// links from `dir`), clipped to a few lines with "Show more" when it's long in a node `w`
    /// wide (world, at 100% content).
    fn render_description(
        &self,
        item: &Item,
        body: &str,
        dir: &Path,
        w: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let key = node_key(item);
        let expanded = self.expanded_bodies.contains(item);
        let (lines, long) = canvas::description_clamp(body, w);
        let toggle = long.then(|| {
            let selector = format!("canvas-{key}-description-toggle");
            let item = item.clone();
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .px_3()
                .text_color(rgb(theme.markdown_link))
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(if expanded { "Show less" } else { "Show more" })
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.expanded_bodies.remove(&item) {
                        this.expanded_bodies.insert(item.clone());
                    }
                    cx.notify();
                }))
        });
        // Web links open; relative ones would need its worktree.
        let open_file: markdown_view::OpenFile = Rc::new(|_, _, _, _| {});
        let blocks = markdown::parse(body);
        let selector = format!("canvas-{key}-description");
        // Its Markdown blocks have their own padding: drawn as wide as the node's text.
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .flex_col()
            .mx(rems(-0.75))
            .text_xs()
            .child(
                div()
                    .when(!expanded, |this| {
                        let line = canvas::DESCRIPTION_LINE / BASE_REM;
                        this.h(rems(lines as f32 * line)).overflow_hidden()
                    })
                    .children(blocks.iter().enumerate().map(|(ix, block)| {
                        markdown_view::render_block(ix, block, dir, &open_file, None, &theme)
                    })),
            )
            .children(toggle)
            .into_any_element()
    }

    /// PR node `item`'s edit form for open PR `pr`, made the first time it's asked for.
    fn pr_edit(
        &mut self,
        item: &Item,
        card: &PrCard,
        pr: &PullRequest,
        cx: &mut Context<Self>,
    ) -> Entity<PrEdit> {
        if let Some(edit) = self.edits.get(item) {
            return edit.clone();
        }
        let Some(workspace) = self.workspace.upgrade() else {
            let place = (card.repo.clone(), card.branch.clone());
            let programs = (PathBuf::from("gh"), PathBuf::from("claude"));
            return cx.new(|cx| PrEdit::new(pr, place, programs, String::new(), cx));
        };
        let ws = workspace.read(cx);
        let programs = (
            ws.gh_program().to_path_buf(),
            PathBuf::from(ws.claude_program()),
        );
        let dir = card.worktree.clone().unwrap_or_else(|| card.repo.clone());
        let prefix = format!("canvas-{}-edit", node_key(item));
        let place = (dir, card.branch.clone());
        let edit = cx.new(|cx| PrEdit::new(pr, place, programs, prefix, cx));
        // Its title and description on the node (and elsewhere) as GitHub has them now.
        let (repo, branch, agent) = (card.repo.clone(), card.branch.clone(), card.agent.clone());
        let statuses = self.statuses.clone();
        cx.subscribe(&edit, move |_, _, _: &Edited, cx| {
            statuses.update(cx, |statuses, cx| {
                statuses.look_again(&repo, Some(&branch), cx);
                if let Some(agent) = &agent {
                    statuses.look_again(agent, None, cx);
                    statuses.look_again(agent, Some(&branch), cx);
                }
            })
        })
        .detach();
        self.edits.insert(item.clone(), edit.clone());
        edit
    }

    /// Repo `card`'s node (`item`) at `level`: its name with its own checkout's branch against
    /// origin's, then as it's bigger its worktrees (branch, changes, PR), each with its panels'
    /// buttons, and its checkout's latest commits; the "New worktree…" box (`input`) while it's
    /// open, at any level.
    fn render_repo(
        &mut self,
        item: &Item,
        card: RepoCard,
        level: RepoLevel,
        input: Option<AnyElement>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let close = self.close_button(item, false, cx);
        let key = node_key(item);
        let head = (card.head.as_ref()).and_then(|head| {
            let selector = format!("canvas-{key}-head");
            diff_counts::render_head(&self.counts, head, &selector, &theme, cx)
        });
        let worktrees: Vec<AnyElement> = (card.worktrees.iter().enumerate())
            .filter(|_| level >= RepoLevel::Worktrees)
            .map(|(ix, worktree)| {
                let prefix = format!("canvas-{key}-worktree-{ix}");
                let counts = (self.counts.read(cx).get(&worktree.path))
                    .and_then(|counts| diff_counts::label(&counts, &theme));
                let pr = self.pr_badge(&worktree.path, item, format!("{prefix}-pr"), cx);
                // As its sidebar heading: Pull when behind origin's (the repo's own checkout's
                // is on the node's name line), stacked PRs, its stack behind its base, removal.
                let behind = (!worktree.own)
                    .then(|| {
                        let selector = format!("{prefix}-behind");
                        diff_counts::render_behind(
                            &self.counts,
                            &worktree.path,
                            &selector,
                            &theme,
                            cx,
                        )
                    })
                    .flatten();
                let stack =
                    self.stack_parts_button(&worktree.path, item, format!("{prefix}-stack"), cx);
                let behind_base = (self.workspace.upgrade()).and_then(|ws| {
                    let updates = ws.read(cx).stack_updates().clone();
                    stack_updates::render_behind_icon(
                        &updates,
                        &worktree.path,
                        format!("{prefix}-behind-base"),
                        &theme,
                        cx,
                    )
                });
                let remove = self.remove_worktree_button(
                    item,
                    &worktree.path,
                    format!("{prefix}-remove"),
                    cx,
                );
                let row = div()
                    .id(SharedString::from(prefix.clone()))
                    .debug_selector({
                        let selector = prefix.clone();
                        move || selector
                    })
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .tooltip(Tooltip::text(format!(
                        "{} · {}",
                        worktree.name,
                        crate::paths::home_relative(&worktree.path)
                    )))
                    .child(icon(Icon::GitBranch).flex_none())
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .when(worktree.own, |this| this.text_color(rgb(theme.text)))
                            .child(worktree.name.clone()),
                    )
                    .children(counts)
                    .children(behind)
                    .children(pr)
                    .children(stack)
                    .children(behind_base)
                    .children(remove);
                let buttons = (level >= RepoLevel::Buttons).then(|| {
                    let buttons = PanelType::OPENABLE.map(|kind| {
                        let (dir, item) = (worktree.dir.clone(), item.clone());
                        let selector = format!("{prefix}-open-{}", kind.id());
                        icon_button(
                            SharedString::from(selector.clone()),
                            kind.label().2,
                            theme.text_muted,
                            &theme,
                        )
                        .debug_selector(move || selector)
                        .tooltip(Tooltip::text(kind.tooltip()))
                        .on_click(cx.listener(
                            move |this, _, window, cx| {
                                cx.stop_propagation();
                                let (dir, item) = (dir.clone(), item.clone());
                                // Next to this node, as its menu's panels go.
                                this.update_workspace(cx, |ws, cx| {
                                    ws.canvas_open_from(item, |ws| {
                                        ws.open_new_panel(kind, dir, window, cx)
                                    })
                                });
                            },
                        ))
                    });
                    let selector = format!("{prefix}-open");
                    div()
                        .debug_selector(move || selector)
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_0p5()
                        // Under its branch's name, past the icon.
                        .pl(rems(1.25))
                        .children(buttons)
                });
                div()
                    .flex()
                    .flex_none()
                    .flex_col()
                    .gap_0p5()
                    .child(row)
                    .children(buttons)
                    .into_any_element()
            })
            .collect();
        let commits = (level >= RepoLevel::Full)
            .then_some(card.head.clone())
            .flatten()
            .map(|head| self.render_commits(item, &head, card.commits.as_deref(), cx));
        let which = if card.in_git {
            Icon::GitRepo
        } else {
            Icon::Folder
        };
        let selector = format!("canvas-{key}");
        div()
            .debug_selector(move || selector)
            .size_full()
            .flex()
            .flex_col()
            .gap_1p5()
            .px(rems(0.75))
            .py(rems(0.625))
            .text_size(rems(0.8125))
            .child(
                div()
                    .id(SharedString::from(format!("canvas-{key}-name")))
                    .debug_selector({
                        let selector = format!("canvas-{key}-name");
                        move || selector
                    })
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .tooltip(Tooltip::text(crate::paths::home_relative(&card.root)))
                    .child(icon(which).flex_none().text_color(rgb(theme.text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(rgb(theme.text_bright))
                            .child(crate::paths::folder_name(&card.root)),
                    )
                    .children(head)
                    .children(close),
            )
            .children(worktrees)
            // Clicks in the box are its own: not a press on the node taking focus from it.
            .children(input.map(|input| {
                div()
                    .flex_none()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(input)
            }))
            .children(commits)
            .into_any_element()
    }

    /// Repo node `item`'s list of `head`'s latest commits (`None`: not read yet), each opening
    /// its diff next to the node.
    fn render_commits(
        &mut self,
        item: &Item,
        head: &Path,
        commits: Option<&[crate::git::Commit]>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let key = node_key(item);
        let empty = match commits {
            None => Some("Loading commits…"),
            Some([]) => Some("No commits yet"),
            Some(_) => None,
        };
        let rows = commits
            .unwrap_or_default()
            .iter()
            .enumerate()
            .map(|(ix, commit)| {
                let selector = format!("canvas-{key}-commit-{ix}");
                let (head, item, sha) = (head.to_path_buf(), item.clone(), commit.sha.clone());
                div()
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector)
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .min_w_0()
                    .px_1()
                    .cursor_pointer()
                    .hover(|this| this.bg(rgb(theme.hover)))
                    .tooltip(Tooltip::text(format!(
                        "{} {}\n{}, {} — show its changes",
                        commit.short_sha, commit.subject, commit.author, commit.date
                    )))
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(commit.short_sha.clone()),
                    )
                    // Selectable; a click without a drag shows its changes as the row's does.
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text))
                            .child({
                                let view = cx.entity().downgrade();
                                let (head, item, sha) = (head.clone(), item.clone(), sha.clone());
                                selectable(
                                    SharedString::from(format!("canvas-{key}-commit-{ix}-subject")),
                                    commit.subject.clone(),
                                )
                                .on_click_all(move |window, cx| {
                                    view.update(cx, |this, cx| {
                                        let (head, item) = (head.clone(), item.clone());
                                        this.update_workspace(cx, |ws, cx| {
                                            ws.canvas_open_commit(&head, &sha, item, window, cx)
                                        });
                                    })
                                    .ok();
                                })
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(commit.date.clone()),
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        let (head, item) = (head.clone(), item.clone());
                        this.update_workspace(cx, |ws, cx| {
                            ws.canvas_open_commit(&head, &sha, item, window, cx)
                        });
                    }))
            });
        let selector = format!("canvas-{key}-commits");
        div()
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .flex_col()
            .gap_0p5()
            .text_xs()
            .children(empty.map(|text| div().px_1().text_color(rgb(theme.text_muted)).child(text)))
            .children(rows)
            .into_any_element()
    }

    fn render_panel(
        &mut self,
        id: usize,
        (zoom, scale): (f32, f32),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let workspace = self.workspace.upgrade()?;
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let panel = ws.panel(id)?;
        let (view, focus_handle) = (panel.view.clone(), panel.focus_handle.clone());
        let is_claude = panel.kind == PanelType::Claude;
        let focused = focus_handle.contains_focused(window, cx);
        let (_, _, kind_icon) = panel.kind.label();
        let title = panel.title.clone();
        let place = ws.place(&panel.dir);
        let color = ws.worktree_color(&panel.dir, cx);
        let item = Item::Panel { id };
        let header = div()
            .id(("canvas-panel-header", id))
            .debug_selector(move || format!("canvas-panel-header-{id}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(rems(1.75))
            .px_2()
            .bg(rgb(theme.hover))
            .border_b_1()
            .border_color(rgb(theme.border))
            .text_sm()
            .cursor_grab()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let item = item.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        this.press_node(&item, event, window, cx)
                    }
                }),
            )
            .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            .child(icon(kind_icon).text_color(rgb(if focused {
                theme.text_bright
            } else {
                theme.text_muted
            })))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(if focused {
                        theme.text_bright
                    } else {
                        theme.text
                    }))
                    .child(title),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(color.unwrap_or(theme.text_muted)))
                    .child(place),
            )
            .child(self.scale_controls(&item, scale, false, cx))
            .when(is_claude, |this| {
                this.child(
                    icon_button(
                        ("canvas-panel-claude-node", id),
                        Icon::Review,
                        theme.text_muted,
                        &theme,
                    )
                    .debug_selector(move || format!("canvas-panel-claude-node-{id}"))
                    .tooltip(Tooltip::text("Show as Claude node"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.update_workspace(cx, |ws, cx| {
                            ws.canvas_show_claude_raw(id, false, cx)
                        });
                    })),
                )
            })
            // Always there: a panel's header isn't a compact node's.
            .children(self.close_button(&item, true, cx));
        // Its content at its own size, the header as the zoom: how big the text is drawn decides
        // whether it's usable.
        let content = if zoom * scale >= PANEL_MIN_ZOOM || focused {
            Scaled {
                rem: px(BASE_REM * zoom * scale),
                child: div().flex_1().min_h_0().child(view).into_any_element(),
            }
            .into_any_element()
        } else {
            div()
                .debug_selector(move || format!("canvas-panel-placeholder-{id}"))
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .text_color(rgb(theme.text_muted))
                .child("Focus or zoom in to use it")
                .into_any_element()
        };
        Some(
            div()
                .debug_selector(move || format!("canvas-panel-{id}"))
                .size_full()
                .flex()
                .flex_col()
                .bg(rgb(theme.background))
                .child(header)
                .child(content)
                .into_any_element(),
        )
    }

    /// Node `node`'s card, `None` when its task, agent or panel is gone.
    fn render_node(
        &mut self,
        node: &Node,
        camera: &Camera,
        selected: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let workspace = self.workspace.upgrade()?;
        // Another task's flow than the focused one: dimmed, but for its node waiting on the
        // user, amber instead (`canvas_flow::dimmed`).
        let (dim, waits_unfocused) = self.dim_of(&workspace, &node.item, cx);
        if node.trail {
            let trail = self.render_trail(&workspace, node, camera, selected, cx);
            return Some(
                div()
                    .when(dim, |this| this.opacity(DIM_OPACITY))
                    .child(trail)
                    .into_any_element(),
            );
        }
        let theme = Theme::get(cx);
        let rect = node.rect();
        // A node past its compact level keeps its size, what doesn't fit yet clipped (a level
        // shows before all of it fits: `canvas::fitting`), unless it shows something its
        // levels don't count, open: a whole summary or description, a box.
        let mut grows = true;
        let mut hint = None;
        // A lead whose plan waits for review, or a node of a task not focused waiting on the
        // user: its border in the permission color.
        let mut needs_you = waits_unfocused;
        let content = match &node.item {
            Item::Task { id } => {
                let ws = workspace.read(cx);
                let card = ws.canvas_task(id, cx)?;
                let fitted = task_node_level(ws, &card, (rect.w, rect.h), node.scale);
                let level = fitted.level;
                hint = fitted.hint;
                grows = level == TaskLevel::Compact || self.expanded.contains(id);
                self.render_task(card, level, cx)
            }
            Item::Lead { task } => {
                let card = workspace.read(cx).canvas_lead(task)?;
                let fitted = lead_node_level((rect.w, rect.h), node.scale);
                let level = fitted.level;
                hint = fitted.hint;
                needs_you |= card.needs_you;
                grows = level == LeadLevel::Compact;
                self.render_lead(card, level, cx)
            }
            Item::Agent { worktree } => {
                let ws = workspace.read(cx);
                let card = ws.canvas_agent(worktree, cx)?;
                let fitted = agent_node_level(ws, &card, (rect.w, rect.h), node.scale, cx);
                let level = fitted.level;
                hint = fitted.hint;
                grows = level == AgentLevel::Compact
                    || (level == AgentLevel::Full && self.expanded_bodies.contains(&node.item));
                self.render_agent(worktree, card, (level, rect.w / node.scale), cx)
            }
            Item::Panel { id } if workspace.read(cx).is_claude_node(*id) => {
                let card = workspace.read(cx).canvas_claude(*id)?;
                let fitted = canvas::claude_fit((rect.w, rect.h), node.scale);
                hint = fitted.hint;
                // Its body scrolls: sending, working or a new answer never resize it.
                grows = false;
                needs_you |= card.live.status == Some(Status::NeedsPermission);
                self.render_claude(*id, card, fitted.level, cx)
            }
            Item::Panel { id } => self.render_panel(*id, (camera.zoom, node.scale), window, cx)?,
            Item::Pr { repo, branch } => {
                let ws = workspace.read(cx);
                let card = ws.canvas_pr(repo, branch, cx)?;
                let fitted = pr_node_level(ws, &card, (rect.w, rect.h), node.scale, cx);
                let pr_level = fitted.level;
                hint = fitted.hint;
                let w = rect.w / node.scale;
                // Its tracked row's "Ask agent…" box, while open: the sidebar's, drawn on its
                // top node.
                let ask = (card.row.clone().filter(|_| card.top))
                    .and_then(|id| workspace.update(cx, |ws, cx| ws.render_ask_input(&id, cx)));
                let pr_grows = ask.is_some()
                    || (pr_level >= PrLevel::Actions && self.pr_status_shown(&card, cx));
                grows = pr_grows
                    || (self.expanded_bodies.contains(&node.item)
                        && pr_level == PrLevel::Description);
                self.render_pr_node(&node.item, card, (pr_level, w), ask, cx)
            }
            Item::Repo { path } => {
                let card = workspace.read(cx).canvas_repo(path)?;
                // Its commits, read (again) in the background as needed.
                if let Some(head) = &card.head {
                    workspace.update(cx, |ws, cx| ws.canvas_load_commits(head, cx));
                }
                // Its "New worktree…" box, while open for it: the sidebar's, drawn here.
                let input =
                    workspace.update(cx, |ws, cx| ws.render_new_worktree_input(&card.root, cx));
                let fitted = repo_node_level(&card, (rect.w, rect.h), node.scale);
                let level = fitted.level;
                hint = fitted.hint;
                grows = level == RepoLevel::Compact || input.is_some();
                self.render_repo(&node.item, card, level, input, cx)
            }
        };
        let (x, y) = camera.to_screen((rect.x, rect.y));
        let (w, h) = (rect.w * camera.zoom, rect.h * camera.zoom);
        let item = node.item.clone();
        let key = node_key(&item);
        // A Claude panel's node is a card (dragged anywhere on it, its menu, its More… port).
        let claude = match item {
            Item::Panel { id } => workspace.read(cx).is_claude_node(id),
            _ => false,
        };
        let is_panel = matches!(item, Item::Panel { .. }) && !claude;
        let kind = match claude {
            true => theme.canvas_claude,
            false => kind_color(&item, &theme),
        };
        // A compact card grows with what it shows (a question to answer); a PR node keeps its
        // size unless its whole description, its "Ask agent…" box or its row's update /
        // walkthrough as they run are shown.
        let fixed = is_panel || !grows;
        // Its hint where it grows to fit instead: there's no room left under it.
        let hint = hint
            .filter(|_| fixed)
            .map(|hint| render_hint(&key, hint, &theme));
        let card = div()
            .id(SharedString::from(format!("canvas-node-{key}")))
            .debug_selector({
                let key = key.clone();
                move || format!("canvas-node-{key}")
            })
            .w_full()
            .when(fixed, |this| this.h(px(h)))
            .when(!fixed, |this| this.min_h(px(h)))
            .overflow_hidden()
            // Square, in its kind's color: a strip along the top, a tinted border and a wash
            // fading down from the strip; a hard shadow, in its color once selected.
            .border_1()
            .border_t(px((3. * camera.zoom).max(2.)))
            .border_color(if needs_you {
                rgb(theme.agent_permission)
            } else if selected {
                rgb(kind)
            } else {
                rgba((kind << 8) | 0x55)
            })
            .when(selected, |this| {
                this.border_t(px((4. * camera.zoom).max(3.)))
            })
            .bg(linear_gradient(
                180.,
                linear_color_stop(rgb(mix(theme.header, kind, 0.16)), 0.),
                linear_color_stop(rgb(theme.header), 0.45),
            ))
            .shadow(vec![hard_shadow(
                // Selected: a touch longer, still dark, faintly in its kind's color.
                if selected {
                    rgba((mix(0x000000, kind, 0.22) << 8) | 0xb3)
                } else {
                    rgba(0x0000_0066)
                },
                if selected { 5. } else { 4. } * camera.zoom,
            )])
            .font_family(FONT_FAMILY)
            // Its × shows while the pointer's on it.
            .when(!is_panel, |this| {
                let item = item.clone();
                this.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.node_hover = Some(item.clone());
                    } else if this.node_hover.as_ref() == Some(&item) {
                        this.node_hover = None;
                    }
                    cx.notify();
                }))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let item = item.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_node_menu(&item, cx);
                        cx.notify();
                    }
                }),
            )
            // Panels take the wheel to scroll themselves; on cards it moves the canvas.
            .when(is_panel, |this| {
                this.occlude().capture_any_mouse_down(cx.listener({
                    let item = item.clone();
                    move |this, event: &MouseDownEvent, _, cx| {
                        this.menu = None;
                        // ⌘ toggles it and a selection of several stays, to drag it: the
                        // header's press does both.
                        if event.modifiers.platform || this.in_multi_selection(&item, cx) {
                            return;
                        }
                        let item = item.clone();
                        this.update_workspace(cx, |ws, cx| ws.canvas_select(Some(item), cx));
                    }
                }))
            })
            .when(!is_panel, |this| {
                this.block_mouse_except_scroll()
                    // Before its content's handlers: a text box on it (an answer, a PR's
                    // title) takes the focus after; elsewhere the canvas keeps it.
                    .capture_any_mouse_down(cx.listener(
                        |this, event: &MouseDownEvent, window, _| {
                            if event.button == MouseButton::Left {
                                window.focus(&this.focus_handle);
                            }
                        },
                    ))
                    .cursor_grab()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener({
                            let item = item.clone();
                            move |this, event: &MouseDownEvent, window, cx| {
                                this.press_node(&item, event, window, cx)
                            }
                        }),
                    )
                    .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            })
            // Files dropped on an agent's or a Claude's node, for its Claude as their paths (as
            // on the terminal itself: Claude Code attaches dropped images). A Claude node holds
            // them in its box, to send or remove; an agent's node (no box) pastes them into its
            // Claude's terminal.
            .when(claude || matches!(item, Item::Agent { .. }), |this| {
                let item = item.clone();
                this.drag_over::<ExternalPaths>(move |style, _, _, _| {
                    style.border_color(rgb(theme.accent))
                })
                .on_drop(cx.listener(
                    move |this, paths: &ExternalPaths, _, cx| {
                        cx.stop_propagation();
                        let paths = paths.paths().to_vec();
                        match item {
                            Item::Panel { id } => this.claude_attach(id, &paths, cx),
                            _ => this.update_workspace(cx, |ws, cx| {
                                ws.canvas_drop_paths(&item, &paths, cx);
                            }),
                        }
                    },
                ))
            })
            .relative()
            .child(Scaled {
                // A panel scales its own content (not its header).
                rem: px(BASE_REM * camera.zoom * if is_panel { 1. } else { node.scale }),
                child: content,
            })
            .children(hint.map(|hint| Scaled {
                rem: px(BASE_REM * camera.zoom * node.scale),
                child: hint,
            }));
        // Over the card's border, as its siblings: on top of a panel's content, which takes
        // the mouse itself. Corners last, over the sides.
        let handles = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ]
        .map(|(x, y)| self.resize_handle(&item, &key, Sides { x, y }, cx));
        // Its height as laid out, for its edges: drawn again next frame when it changed.
        let measure = {
            let (drawn_h, item, zoom) = (self.drawn_h.clone(), item.clone(), camera.zoom);
            canvas(
                move |bounds, window, _| {
                    let h = f32::from(bounds.size.height) / zoom;
                    let old = drawn_h.borrow_mut().insert(item, h);
                    if old.is_none_or(|old| (old - h).abs() > 0.5) {
                        window.request_animation_frame();
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size_full()
        };
        // A Claude node's earlier turns: a deck of cards behind it; over it, its hitboxes for
        // the pointer.
        let (deck, hitboxes) = match item {
            Item::Panel { id } if claude => (
                self.render_claude_deck(id, rect, camera.zoom, window, cx),
                Some(self.claude_hitboxes(id, rect, camera.zoom, cx)),
            ),
            _ => (Vec::new(), None),
        };
        // Its action rail down its right edge, as tall as it's drawn.
        let rail = self.render_rail(node, self.drawn_rect(node), camera.zoom, window, cx);
        let frame = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .children(deck)
            .child(card)
            .child(measure)
            .children(handles)
            .children(hitboxes)
            .children(rail);
        // A trail node opened again: its button shrinking it back, right of its rail.
        let opened = workspace.read(cx).canvas().trail_opened(&node.item);
        let collapse = opened.then(|| {
            let item = node.item.clone();
            icon_button(
                SharedString::from(format!("canvas-trail-close-{key}")),
                Icon::Collapse,
                theme.text_muted,
                &theme,
            )
            .debug_selector({
                let key = key.clone();
                move || format!("canvas-trail-close-{key}")
            })
            .absolute()
            .left(px(x + w + 22. * camera.zoom))
            .top(px(y + 48. * camera.zoom))
            .py_1()
            .border_1()
            .border_color(rgba((kind << 8) | 0x55))
            .bg(rgb(theme.header))
            .tooltip(Tooltip::text("Shrink back to the trail: it's done"))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let item = item.clone();
                this.update_workspace(cx, |ws, cx| ws.canvas_open_trail(&item, false, cx));
            }))
        });
        Some(
            div()
                .when(dim, |this| this.opacity(DIM_OPACITY))
                .child(frame)
                .children(collapse)
                .into_any_element(),
        )
    }

    /// Whether node `item` draws dimmed (another task's flow than the focused one), and
    /// whether it's a node of a task not focused waiting on the user, drawn bright and amber.
    fn dim_of(&self, workspace: &Entity<Workspace>, item: &Item, cx: &App) -> (bool, bool) {
        let ws = workspace.read(cx);
        // Held ports don't wait on the user yet.
        let waiting: Vec<Item> = (self.drawn_ports.iter().filter(|d| !d.held))
            .map(|d| d.ports.node.clone())
            .collect();
        let focused = ws.canvas_focused_task();
        let dim = canvas_flow::dimmed(ws.canvas(), item, focused.as_deref(), &waiting);
        let waits_unfocused =
            (self.drawn_ports.iter()).any(|d| d.ports.node == *item && !d.focused && !d.held);
        (dim, waits_unfocused)
    }

    /// A trail node: a node of a task's flow that's done, shrunk to its header (kind icon,
    /// title, a status dot) and dimmed; a click on it, or its expand button, opens it again.
    fn render_trail(
        &mut self,
        workspace: &Entity<Workspace>,
        node: &Node,
        camera: &Camera,
        selected: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let item = node.item.clone();
        let key = node_key(&item);
        let kind = kind_color(&item, &theme);
        let (which, name) = node_label(ws, &item, cx);
        let dot = match &item {
            Item::Pr { .. } => theme.pr_merged,
            Item::Lead { .. } | Item::Agent { .. } => (ws.canvas_trail_status(&item))
                .map_or(theme.text_muted, |status| status_color(status, &theme)),
            _ => theme.agent_done,
        };
        let rect = node.rect();
        // Drawn as tall as it is: its edges attach to it so.
        self.drawn_h.borrow_mut().insert(item.clone(), rect.h);
        let (x, y) = camera.to_screen((rect.x, rect.y));
        let open = |this: &mut Self, cx: &mut Context<Self>, item: &Item| {
            let item = item.clone();
            this.update_workspace(cx, |ws, cx| ws.canvas_open_trail(&item, true, cx));
        };
        let expand = icon_button(
            SharedString::from(format!("canvas-trail-open-{key}")),
            Icon::Expand,
            theme.text_muted,
            &theme,
        )
        .debug_selector({
            let key = key.clone();
            move || format!("canvas-trail-open-{key}")
        })
        .tooltip(Tooltip::text("Open it again"))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(cx.listener({
            let item = item.clone();
            move |this, _, _, cx| {
                cx.stop_propagation();
                open(this, cx, &item);
            }
        }));
        let content = div()
            .size_full()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .text_sm()
            .child(icon(which).text_color(rgb(kind)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.text))
                    .child(name),
            )
            .child(div().flex_none().size(rems(0.4375)).bg(rgb(dot)))
            .child(expand)
            .children(self.close_button(&item, selected, cx));
        div()
            .id(SharedString::from(format!("canvas-trail-{key}")))
            .debug_selector({
                let key = key.clone();
                move || format!("canvas-trail-{key}")
            })
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(rect.w * camera.zoom))
            .h(px(rect.h * camera.zoom))
            .overflow_hidden()
            .border_1()
            .border_color(if selected {
                rgb(kind)
            } else {
                rgba((kind << 8) | 0x55)
            })
            .bg(rgb(theme.header))
            .font_family(FONT_FAMILY)
            // Dimmed: the step under way stands out.
            .opacity(0.6)
            .hover(|style| style.opacity(1.))
            .on_hover(cx.listener({
                let item = item.clone();
                move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        this.trail_hover = Some(item.clone());
                    } else if this.trail_hover.as_ref() == Some(&item) {
                        this.trail_hover = None;
                    }
                    cx.notify();
                }
            }))
            .cursor_pointer()
            .block_mouse_except_scroll()
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, window, _| {
                if event.button == MouseButton::Left {
                    window.focus(&this.focus_handle);
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener({
                    let item = item.clone();
                    move |this, event: &MouseDownEvent, window, cx| {
                        this.press_node(&item, event, window, cx)
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener({
                    let item = item.clone();
                    move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.open_node_menu(&item, cx);
                        cx.notify();
                    }
                }),
            )
            .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
            // A click (no drag) opens it again in place.
            .on_click(cx.listener(move |this, _, _, cx| open(this, cx, &item)))
            .child(Scaled {
                rem: px(BASE_REM * camera.zoom * node.scale),
                child: content.into_any_element(),
            })
            .into_any_element()
    }

    /// The invisible handle resizing `item`'s node by `sides`, along its side or on its corner.
    fn resize_handle(
        &self,
        item: &Item,
        key: &str,
        sides: Sides,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let name = match (sides.x, sides.y) {
            (-1, 0) => "left",
            (1, 0) => "right",
            (0, -1) => "top",
            (0, 1) => "bottom",
            (-1, -1) => "top-left",
            (1, -1) => "top-right",
            (-1, _) => "bottom-left",
            _ => "bottom-right",
        };
        let selector = format!("canvas-resize-{key}-{name}");
        let thickness = if sides.x != 0 && sides.y != 0 {
            CORNER
        } else {
            HANDLE
        };
        let place = |this: Stateful<Div>, side: i8, start: bool| {
            let (at, size) = (px(-thickness / 2.), px(thickness));
            match (side, start) {
                (0, true) => this.left_0().right_0(),
                (0, false) => this.top_0().bottom_0(),
                (-1, true) => this.left(at).w(size),
                (-1, false) => this.top(at).h(size),
                (_, true) => this.right(at).w(size),
                (_, false) => this.bottom(at).h(size),
            }
        };
        let handle = div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .absolute()
            .occlude();
        let handle = place(place(handle, sides.x, true), sides.y, false);
        let handle = match (sides.x, sides.y) {
            (_, 0) => handle.cursor_ew_resize(),
            (0, _) => handle.cursor_ns_resize(),
            (x, y) if x == y => handle.cursor_nwse_resize(),
            _ => handle.cursor_nesw_resize(),
        };
        let item = item.clone();
        handle
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.start_resize(&item, sides, event.position, cx)
                }),
            )
            .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
    }

    /// − / the content size (click: 100%) / + of `item`'s node, on a panel's header and in
    /// its menu.
    fn scale_controls(&self, item: &Item, scale: f32, menu: bool, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let key = node_key(item);
        let place = if menu { "menu" } else { "header" };
        let button = |name: &str, which: Icon, tooltip: &'static str, to: f32| {
            let selector = format!("canvas-scale-{place}-{name}-{key}");
            let item = item.clone();
            icon_button(
                SharedString::from(selector.clone()),
                which,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector)
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.set_scale(&item, to, cx);
            }))
        };
        let smaller = button(
            "down",
            Icon::ZoomOut,
            "Smaller content (⌥−)",
            scale - canvas::SCALE_STEP,
        );
        let bigger = button(
            "up",
            Icon::ZoomIn,
            "Bigger content (⌥=)",
            scale + canvas::SCALE_STEP,
        );
        let reset = {
            let selector = format!("canvas-scale-{place}-reset-{key}");
            let item = item.clone();
            // Always shown, as wide as "200%": the − / + buttons never move as it changes.
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex()
                .flex_none()
                .justify_center()
                .w(rems(2.5))
                .text_xs()
                .text_color(rgb(theme.text_muted))
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.border)))
                .tooltip(Tooltip::text("Content size: reset to 100% (⌥0)"))
                .child(format!("{}%", (scale * 100.).round()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.set_scale(&item, 1., cx);
                }))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap_0p5()
            .child(smaller)
            .child(reset)
            .child(bigger)
    }

    /// The open "⋮" `menu`, next to its button.
    fn render_menu(
        &self,
        menu: &Menu,
        camera: &Camera,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let workspace = self.workspace.upgrade()?;
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let item = &menu.item;
        let node = ws.canvas().node(&menu.on)?;
        let origin = ws.canvas_bounds().get().origin;
        let (rect, scale) = (node.rect(), node.scale);
        let (x, y) = camera.to_screen((rect.x + rect.w, rect.y));
        // An agent's from its task's node: what its own node's menu does there, while it has one.
        let own = menu.on == *item;
        let items = menu_items(ws, item, own, &self.moved, cx)?;
        let scale_row = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_6()
            .mt_1()
            .pt_1()
            .px_2()
            .border_t_1()
            .border_color(rgb(theme.border))
            .child("Content size")
            .child(self.scale_controls(item, scale, true, cx));
        let rows = items.into_iter().map(|(name, label, action)| {
            let (item, on) = (item.clone(), menu.on.clone());
            menu_item(format!("canvas-menu-{name}"), label, "", true, &theme).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.menu = None;
                    this.run_from(on.clone(), &item, action, window, cx);
                    cx.notify();
                },
            ))
        });
        // The content size is its own node's.
        let rows = div().children(rows).when(own, |this| this.child(scale_row));
        let at = menu.at.unwrap_or(origin + point(px(x + 34.), px(y)));
        let panel = canvas_menu("canvas-menu", rows, &theme)
            .absolute()
            .left(at.x);
        Some(match menu.above {
            true => panel.bottom(window.viewport_size().height - at.y),
            false => panel.top(at.y),
        })
    }

    /// Does what menu row `action` of node `item` says.
    fn run(
        &mut self,
        item: &Item,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.run_from(item.clone(), item, action, window, cx);
    }

    /// Does what menu row `action` of `item` says, from a menu on node `on`.
    fn run_from(
        &mut self,
        on: Item,
        item: &Item,
        action: MenuAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A text action's box, on the rail of the node the menu was on.
        if action_rail::text_box(action).is_some() {
            self.open_rail_ask(on, item.clone(), action, window, cx);
            return;
        }
        // A Claude node's commands: Clear after its confirm in the node.
        match (item, action) {
            (Item::Panel { id }, MenuAction::ClaudeClear) => return self.ask_clear(*id, true, cx),
            (Item::Panel { id }, MenuAction::ClaudeCompact) => {
                return self.claude_command(*id, "/compact", cx);
            }
            _ => {}
        }
        let item = item.clone();
        let moved = self.moved.clone();
        // A panel it opens goes next to that node.
        self.update_workspace(cx, |ws, cx| {
            ws.canvas_open_from(on.clone(), |ws| match (&item, action) {
                (_, MenuAction::Focus) => ws.canvas_focus(&item, cx),
                (_, MenuAction::CopyText) => {
                    if let Some(text) = node_text(ws, &item, cx) {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                }
                (Item::Task { id }, MenuAction::ResetLayout) => ws.canvas_reset_layout(id, cx),
                (_, MenuAction::SelectRelated) => ws.canvas_select_related(&item, cx),
                (Item::Panel { id }, MenuAction::Close) => ws.canvas_close_panel(*id, window, cx),
                (Item::Panel { id }, MenuAction::ClaudeRaw(raw)) => {
                    ws.canvas_show_claude_raw(*id, raw, cx)
                }
                (_, MenuAction::Remove) => ws.canvas_remove(&item, window, cx),
                (Item::Task { id }, MenuAction::Task(action)) => {
                    ws.do_task_action(id, action, window, cx)
                }
                (Item::Task { id }, MenuAction::ShowAgents(show)) => {
                    ws.canvas_show_agents(id, show, cx)
                }
                // Its lead's node (nodes first); its Claude from that node's menu.
                (Item::Task { id }, MenuAction::Lead) => ws.canvas_show_lead(id, cx),
                (Item::Lead { task }, MenuAction::Claude) => ws.open_lead(task, window, cx),
                (Item::Task { id }, MenuAction::TaskDiff) => {
                    ws.open_task_diff(id, window, cx);
                }
                (Item::Task { id }, MenuAction::TaskReview) => {
                    ws.open_task_review(id, window, cx);
                }
                (Item::Task { id }, MenuAction::TaskWalkthrough(open)) => {
                    let subject = Subject::Task(id.clone());
                    match open {
                        true => {
                            ws.open_walkthrough(&subject, window, cx);
                        }
                        false => ws.generate_walkthrough(&subject, window, cx),
                    }
                }
                (Item::Task { id }, MenuAction::TaskPanel) => {
                    ws.open_task(id, window, cx);
                }
                (Item::Task { id }, MenuAction::ViewChain) => ws.canvas_view_chain(id, cx),
                (Item::Task { id }, MenuAction::ChainPanel) => {
                    ws.open_chain_panel(id, window, cx);
                }
                (Item::Agent { worktree }, MenuAction::Claude) => {
                    ws.canvas_open_claude(worktree, window, cx)
                }
                (Item::Agent { worktree }, MenuAction::Open(kind)) => {
                    ws.open_new_panel(kind, worktree.clone(), window, cx)
                }
                (Item::Agent { worktree }, MenuAction::PrNodes) => {
                    ws.canvas_show_agent_prs(worktree, Some(on.clone()), cx)
                }
                (Item::Agent { worktree }, action) if action.on_agent_prs() => {
                    run_agent_pr(ws, worktree, action, &moved, window, cx)
                }
                (Item::Agent { worktree }, MenuAction::Pull) => {
                    let counts = ws.diff_counts().clone();
                    counts.update(cx, |counts, cx| counts.pull(worktree, cx));
                }
                (Item::Agent { worktree }, MenuAction::RemoveWorktree) => {
                    if let Some(worktree) = ws.removable_at(worktree).cloned() {
                        ws.start_removal(worktree, cx);
                    }
                }
                (Item::Pr { repo, branch }, action) => {
                    let Some(card) = ws.canvas_pr(repo, branch, cx) else {
                        return;
                    };
                    match (action.on_agent_prs(), card.agent.clone()) {
                        (true, Some(worktree)) => {
                            run_agent_pr(ws, &worktree, action, &moved, window, cx)
                        }
                        _ => run_pr_action(ws, &item, card, action, window, cx),
                    }
                }
                (Item::Repo { path }, MenuAction::RemoveRepoWorktree(ix)) => {
                    let at = (ws.canvas_repo(path))
                        .and_then(|card| Some(card.worktrees.get(ix)?.path.clone()));
                    if let Some(worktree) = at.and_then(|at| ws.removable_at(&at).cloned()) {
                        ws.start_removal(worktree, cx);
                    }
                }
                (Item::Repo { path }, MenuAction::NewWorktree) => {
                    ws.start_new_worktree(path.clone(), window, cx)
                }
                (Item::Repo { path }, MenuAction::RemoveRepo) => {
                    ws.confirm_remove_repo(path.clone(), window, cx)
                }
                _ => {}
            })
        });
    }

    /// The canvas menu `menu` over a backdrop closing it: its rows, or once a row's submenu is
    /// open, that submenu in their place (under a row going back), so the pointer stays put.
    fn render_actions(
        &self,
        menu: &ActionMenu,
        workspace: &Entity<Workspace>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let rem = window.rem_size().to_f64() as f32;
        let bounds = workspace.read(cx).canvas_bounds().get();
        let (canvas_w, canvas_h): (f32, f32) =
            (bounds.size.width.into(), bounds.size.height.into());
        let menu_w = ACTIONS_W * rem;
        // Kept inside the canvas.
        let x = menu.at.0.min(canvas_w - menu_w - 4.).max(0.);
        let y = menu.at.1.min(canvas_h - 16. * rem).max(0.);
        let action = Action::ALL[menu.row];
        let content = match menu.sub {
            Some(highlighted) if action.has_sub() => self.render_sub(action, highlighted, cx),
            _ => {
                let rows = Action::ALL.into_iter().enumerate().map(|(ix, action)| {
                    let right = if action.has_sub() { "▸" } else { "" };
                    let row = action_row(
                        format!("canvas-actions-{}", action.id()),
                        action.label().into(),
                        right.into(),
                        menu.row == ix,
                        &theme,
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        let Some(menu) = this.actions.as_mut().filter(|_| *hovered) else {
                            return;
                        };
                        if menu.row != ix {
                            menu.row = ix;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.run_action(action, window, cx)
                    }));
                    div()
                        .when(action == Action::Tasks, |this| {
                            this.child(div().my_1().h(px(1.)).bg(rgb(theme.border)))
                        })
                        .child(row)
                });
                div().children(rows)
            }
        };
        let panel = canvas_menu("canvas-actions", content, &theme)
            .absolute()
            .left(bounds.origin.x + px(x))
            .top(bounds.origin.y + px(y))
            .w(px(menu_w));
        click_menu_backdrop(
            Some(panel),
            window,
            cx.listener(|this, _, _, cx| {
                this.actions = None;
                cx.notify();
            }),
        )
        .into_any_element()
    }

    /// The submenu of canvas menu row `action`, its `highlighted` row marked, under a row
    /// going back to the menu's rows.
    fn render_sub(&self, action: Action, highlighted: usize, cx: &mut Context<Self>) -> Div {
        let theme = Theme::get(cx);
        let (counts, on_canvas, tracked) = match self.workspace.upgrade() {
            Some(workspace) => {
                let ws = workspace.read(cx);
                let states: Vec<_> = (ws.tasks().iter())
                    .filter_map(|task| ws.task_state(&task.id))
                    .collect();
                let counts = Filter::ALL.map(|filter| {
                    states
                        .iter()
                        .filter(|state| filter.matches(**state))
                        .count()
                });
                (counts, ws.canvas().clone(), ws.tracked_prs().to_vec())
            }
            None => (
                [0; Filter::ALL.len()],
                canvas::Canvas::default(),
                Vec::new(),
            ),
        };
        let back = action_row(
            "canvas-actions-back".into(),
            format!("‹ {}", action.label()).into(),
            "".into(),
            false,
            &theme,
        )
        .text_color(rgb(theme.text_muted))
        .on_click(cx.listener(|this, _, _, cx| {
            cx.stop_propagation();
            if let Some(menu) = this.actions.as_mut() {
                menu.sub = None;
                cx.notify();
            }
        }));
        let subs = self.sub_rows(action, cx);
        let listed = (subs.iter()).any(|row| matches!(row, SubRow::Tracked(_) | SubRow::Repo(_)));
        let empty = (!listed && action != Action::Tasks).then(|| {
            div()
                .px_2()
                .py_1()
                .text_color(rgb(theme.text_muted))
                .child(match action {
                    Action::Prs => "No tracked PRs yet",
                    _ => "No repos yet",
                })
        });
        let rows = subs.into_iter().enumerate().map(|(ix, row)| {
            let on = |on: bool| if on { "on canvas" } else { "" }.to_string();
            let (id, label, right, tooltip) = match &row {
                SubRow::TasksBoard => (
                    "canvas-actions-tasks-board".into(),
                    "Board".into(),
                    String::new(),
                    Some("The Tasks panel: every task with its state and actions".to_string()),
                ),
                SubRow::Tasks(filter) => {
                    let count =
                        (Filter::ALL.iter().position(|f| f == filter)).map_or(0, |at| counts[at]);
                    let label = match filter {
                        Filter::All => "All tasks and PRs…".to_string(),
                        _ => format!("{}…", filter.label()),
                    };
                    (
                        format!("canvas-actions-tasks-{}", filter.id()),
                        label,
                        count.to_string(),
                        None,
                    )
                }
                SubRow::Tracked(id) => {
                    let row = tracked.iter().find(|row| row.id() == *id);
                    let top = row.and_then(|row| row.top());
                    (
                        format!("canvas-actions-pr-{ix}"),
                        row.map_or_else(String::new, tracked_label),
                        on(row.is_some_and(|row| tracked_on_canvas(row, &on_canvas))),
                        top.map(|top| {
                            format!("{} · {}", crate::paths::folder_name(&top.local), top.branch)
                        }),
                    )
                }
                SubRow::AddFromGitHub => (
                    "canvas-actions-prs-add".into(),
                    "Add from GitHub…".into(),
                    String::new(),
                    Some("Pick open PRs (a whole stack too) to track here".to_string()),
                ),
                SubRow::RemoveMerged => (
                    "canvas-actions-prs-remove-merged".into(),
                    "Remove merged".into(),
                    String::new(),
                    Some(
                        "Stop tracking the PRs and stacks that are all merged or closed \
                        (nothing on GitHub changes)"
                            .to_string(),
                    ),
                ),
                SubRow::Repo(path) => (
                    format!("canvas-actions-repo-{ix}"),
                    crate::paths::folder_name(path),
                    on(on_canvas.contains(&Item::Repo { path: path.clone() })),
                    Some(crate::paths::home_relative(path)),
                ),
            };
            action_row(id, label.into(), right.into(), ix == highlighted, &theme)
                .when_some(tooltip, |this, tooltip| {
                    this.tooltip(Tooltip::text(tooltip))
                })
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if let Some(menu) = this.actions.as_mut().filter(|_| *hovered) {
                        menu.sub = Some(ix);
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.run_sub(row.clone(), window, cx)
                }))
        });
        div()
            .debug_selector(|| "canvas-actions-sub".into())
            .child(back)
            .child(div().my_1().h(px(1.)).bg(rgb(theme.border)))
            .children(empty)
            .children(rows)
    }

    /// Zoom out / in buttons, the zoom (click: 100%) and Fit, at the bottom right.
    fn render_zoom(&self, zoom: f32, following: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let button = |id: &'static str, label: String, tooltip: &'static str| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_2()
                .py_0p5()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.header))
                .shadow(vec![hard_shadow(rgba(0x0000_0066), 2.)])
                .text_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(tooltip))
                .child(label)
        };
        // An icon instead of a label, as tall as the text buttons.
        let icon_tool = |id: &'static str, which: Icon, tooltip: &'static str| {
            button(id, String::new(), tooltip)
                .flex()
                .items_center()
                .child(icon(which).text_color(rgb(theme.text)))
        };
        div()
            .id("canvas-zoom")
            .absolute()
            .right(rems(0.75))
            .bottom(rems(0.75))
            .flex()
            .gap_1()
            // Quick clicks are double-clicks: they mustn't reach the ground or a node under it.
            .occlude()
            .child(
                button("canvas-zoom-out", "−".into(), "Zoom out (−, ⌘−)").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.update_workspace(cx, |ws, cx| ws.canvas_zoom_by(1. / ZOOM_STEP, cx))
                    },
                )),
            )
            .child(
                button(
                    "canvas-zoom-reset",
                    format!("{}%", (zoom * 100.).round()),
                    "Zoom to 100% (0, ⌘0)",
                )
                // As wide as "250%" (`MAX_ZOOM`): the buttons after it never move as it changes.
                .flex()
                .justify_center()
                .w(rems(3.5))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_zoom(1., cx))
                })),
            )
            .child(
                button("canvas-zoom-in", "+".into(), "Zoom in (+, ⌘=)").on_click(cx.listener(
                    |this, _, _, cx| {
                        this.update_workspace(cx, |ws, cx| ws.canvas_zoom_by(ZOOM_STEP, cx))
                    },
                )),
            )
            .child({
                // On: highlighted in the accent color.
                let on = following;
                icon_tool(
                    "canvas-follow",
                    Icon::Follow,
                    if on {
                        "Follow is on: the camera eases to the focused task's step as it \
                        changes. Click to turn it off"
                    } else {
                        "Follow is off. Click to have the camera ease to the focused task's \
                        step as it changes"
                    },
                )
                .when(on, |this| this.border_color(rgb(theme.accent)))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_toggle_follow(cx))
                }))
            })
            .child(
                icon_tool("canvas-fit", Icon::Scan, "Fit everything (F)").on_click(cx.listener(
                    |this, _, _, cx| this.update_workspace(cx, |ws, cx| ws.canvas_fit(cx)),
                )),
            )
            .child(
                icon_tool(
                    "canvas-compact-all",
                    Icon::LayoutGrid,
                    "Compact all: every node at its default size, packed together",
                )
                .on_click(cx.listener(|this, _, _, cx| {
                    this.update_workspace(cx, |ws, cx| ws.canvas_compact_all(cx))
                })),
            )
    }
}

/// The task search's rows: the tasks `filter` lets through, newest first, each with its
/// actions' buttons, and with `Filter::All` the tracked PRs too.
fn search_items(ws: &Workspace, filter: Filter) -> Vec<palette::Item> {
    let tasks = (ws.tasks().iter().rev())
        .filter(|task| (ws.task_state(&task.id)).is_some_and(|state| filter.matches(state)));
    let items = tasks.map(|task| {
        let item = Item::Task {
            id: task.id.clone(),
        };
        // As the Tasks panel's row: what `TaskAction::on_row` lets through.
        let state = ws.task_state(&task.id).unwrap_or(TaskState::Todo);
        // Finish chain… is a menu's, never a row's: not asked for.
        let actions = (TaskAction::of(task, state, false).into_iter())
            .filter(|action| action.on_row())
            .map(|action| palette::RowAction::task(&task.id, action))
            .collect();
        let on = if ws.canvas().contains(&item) {
            " · on canvas"
        } else {
            ""
        };
        palette::Item {
            label: task.title.clone(),
            kind: state.label(),
            detail: format!("{}{on}", task.id),
            shortcut: String::new(),
            keywords: "",
            actions,
            command: palette::Command::AddToCanvas(task.id.clone()),
        }
    });
    let tracked = if filter == Filter::All {
        ws.tracked_prs()
    } else {
        &[]
    };
    let rows = tracked.iter().filter_map(|row| {
        let top = row.top()?;
        let on = tracked_on_canvas(row, ws.canvas());
        Some(palette::Item {
            label: tracked_label(row),
            kind: "Tracked PR",
            detail: format!(
                "{} · {}{}",
                crate::paths::folder_name(&top.local),
                top.branch,
                if on { " · on canvas" } else { "" }
            ),
            shortcut: String::new(),
            keywords: "pull request github tracked stack",
            actions: Vec::new(),
            command: palette::Command::AddTrackedToCanvas(row.id()),
        })
    });
    items.chain(rows).collect()
}

/// A tracked row's name in the canvas menu and the task search: its PR, or its stack's PRs.
fn tracked_label(row: &Tracked) -> String {
    match row.is_stack() {
        true => {
            let numbers: Vec<String> = row.prs.iter().map(|pr| format!("#{}", pr.number)).collect();
            format!("Stack {}", numbers.join(", "))
        }
        false => (row.top()).map_or_else(String::new, |top| format!("PR #{}", top.number)),
    }
}

/// Whether a tracked row's PRs are on `canvas` (by its bottom PR's node).
fn tracked_on_canvas(row: &Tracked, canvas: &canvas::Canvas) -> bool {
    row.prs.first().is_some_and(|bottom| {
        canvas.contains(&Item::Pr {
            repo: bottom.local.clone(),
            branch: bottom.branch.clone(),
        })
    })
}

/// A row of the canvas menu: `label`, and on the right `right` (a count, "▸") muted.
fn action_row(
    id: String,
    label: SharedString,
    right: SharedString,
    highlighted: bool,
    theme: &Theme,
) -> Stateful<Div> {
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .flex()
        .items_center()
        .justify_between()
        .gap_4()
        .px_2()
        .py_1()
        .cursor_pointer()
        .when(highlighted, |this| this.bg(rgb(theme.button)))
        .hover(|style| style.bg(rgb(theme.button)))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .child(
            div()
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .child(right),
        )
}

/// A selection row beyond Fit / Compact / Remove (`selection_actions`).
#[derive(Clone, Copy)]
enum SelectionAction {
    Arrange(Arrange),
    ShowAgents,
}

/// What a selection of several offers besides Fit / Compact / Remove, as its menu's rows and
/// its bar's buttons: (selector name, label, icon, action). Align needs 2 groups (a stack is
/// one), Distribute 3; Show agents a selected task with agents not on the canvas.
fn selection_actions(ws: &Workspace) -> Vec<(&'static str, &'static str, Icon, SelectionAction)> {
    let groups = ws.canvas().groups(ws.canvas_selection()).len();
    let arrange = [
        (
            "align-left",
            "Align left (a column)",
            Icon::AlignLeft,
            Arrange::Left,
        ),
        (
            "align-top",
            "Align top (a row)",
            Icon::AlignTop,
            Arrange::Top,
        ),
        (
            "align-center-x",
            "Align horizontal centers (a column)",
            Icon::AlignCenterX,
            Arrange::CenterX,
        ),
        (
            "align-center-y",
            "Align vertical centers (a row)",
            Icon::AlignCenterY,
            Arrange::CenterY,
        ),
        (
            "distribute-x",
            "Distribute horizontally (equal gaps, the outer two stay)",
            Icon::DistributeX,
            Arrange::DistributeX,
        ),
        (
            "distribute-y",
            "Distribute vertically (equal gaps, the outer two stay)",
            Icon::DistributeY,
            Arrange::DistributeY,
        ),
    ];
    let mut items: Vec<_> = (arrange.into_iter())
        .filter(|(.., how)| groups >= how.needs())
        .map(|(name, label, which, how)| (name, label, which, SelectionAction::Arrange(how)))
        .collect();
    if !ws.canvas_selected_tasks_to_show().is_empty() {
        let action = SelectionAction::ShowAgents;
        items.push(("show-agents", "Show agents", Icon::Bot, action));
    }
    items
}

/// A row of a node's "⋮" menu (and of its rail's bubbles, grouped: `action_rail::group`).
#[derive(Clone, Copy, Debug, PartialEq)]
enum MenuAction {
    SelectRelated,
    // Text actions: their box opens on its rail (`action_rail::text_box`), then they're sent:
    // to a task agent as follow-up work, to a task's lead's Claude.
    AskAgent,
    AskLead,
    // A task's, as its Task panel offers them (`TaskAction::of`).
    Task(TaskAction),
    ShowAgents(bool),
    Lead,
    TaskDiff,
    TaskReview,
    // Its walkthrough panel when true, else generating one.
    TaskWalkthrough(bool),
    TaskPanel,
    // A task in a chain: the chain's task nodes, linked; its Chain panel.
    ViewChain,
    ChainPanel,
    Claude,
    // A Claude panel's node shown as its terminal (true: "Open in panel") or as a Claude node.
    ClaudeRaw(bool),
    // A Claude node's `/clear` (after its confirm) and `/compact`.
    ClaudeClear,
    ClaudeCompact,
    Open(PanelType),
    Focus,
    // A task's flow: where its nodes were put by hand forgotten, laid out again.
    ResetLayout,
    Remove,
    Close,
    // A task agent's PR (or stack) as PR nodes next to it.
    PrNodes,
    // A PR node's: its tracked row's overview panel, its PR panel, its page, "Update from
    // main", pulling its branch or its whole stack, "Ask agent…", its walkthrough.
    TrackedPanel,
    PrPanel,
    GitHub,
    Update,
    Pull,
    PullAll,
    Ask,
    Walkthrough,
    // A tracked row's PR nodes': a task from its PRs, untracking it.
    MakeTask,
    Untrack,
    // A task agent's (its node's, its PR nodes'), as the Chain panel's agent menu
    // (`chain_view::pr_rows`): its split panel, a PR action run in place, asking it to merge /
    // rebase (`BaseAsk` by name).
    Split,
    PrRun(pr_actions::Action),
    AskBase(&'static str),
    // An agent node's worktree removed, after the sidebar's confirm.
    RemoveWorktree,
    // A repo node's: the "New worktree" box, taking the repo out of the workspace, removing
    // its worktree of that row (after the confirm).
    NewWorktree,
    RemoveRepo,
    RemoveRepoWorktree(usize),
    // Its main text onto the clipboard (`node_text`).
    CopyText,
}

impl MenuAction {
    /// One about a task agent's PRs, run on its worktree (`run_agent_pr`).
    fn on_agent_prs(self) -> bool {
        matches!(
            self,
            MenuAction::Split | MenuAction::PrRun(_) | MenuAction::AskBase(_)
        )
    }
}

/// What task `id`'s node can do, as its "⋮" menu's rows and, on a big enough node, its
/// buttons: (selector name, label, action).
fn task_actions(
    ws: &Workspace,
    id: &str,
    card: &TaskCard,
) -> Vec<(&'static str, &'static str, MenuAction)> {
    // Its Task panel's controls; the rare ones are its menu's (`menu_items`).
    let mut items: Vec<_> = (offered_task_actions(ws, id, card).into_iter())
        .filter(|action| !action.in_menu())
        .map(|action| (action.name(), action.label(), MenuAction::Task(action)))
        .collect();
    if !card.agents.is_empty() {
        let shown = ws.canvas_agents_shown(id);
        let label = if shown { "Hide agents" } else { "Show agents" };
        items.push(("agents", label, MenuAction::ShowAgents(!shown)));
    }
    if !matches!(
        card.state,
        TaskState::Proposed | TaskState::Todo | TaskState::Blocked
    ) {
        items.push(("lead", "Lead", MenuAction::Lead));
    }
    if !card.agents.is_empty() {
        items.push(("task-diff", "Task diff", MenuAction::TaskDiff));
        items.push(("task-review", "Task review", MenuAction::TaskReview));
        // As its Task panel's one walkthrough button: open it once there's one, else ask for
        // one; neither while it's made.
        let subject = Subject::Task(id.to_string());
        let has = (ws.tasks().iter()).any(|task| task.id == id && task.walkthrough.is_some());
        if has {
            items.push((
                "walkthrough",
                "Walkthrough",
                MenuAction::TaskWalkthrough(true),
            ));
        } else if !ws.walkthrough_generating(&subject) {
            let action = MenuAction::TaskWalkthrough(false);
            items.push(("walkthrough", "Walk me through", action));
        }
    }
    if in_chain(ws, id) {
        items.push(("view-chain", "View chain", MenuAction::ViewChain));
    }
    items.push(("open-panel", "Open in panel", MenuAction::TaskPanel));
    items
}

/// What task `id` (its node's `card`) can do: `TaskAction::of`.
fn offered_task_actions(ws: &Workspace, id: &str, card: &TaskCard) -> Vec<TaskAction> {
    (ws.tasks().iter().find(|task| task.id == id)).map_or(Vec::new(), |task| {
        TaskAction::of(task, card.state, ws.chain_finishes(id))
    })
}

/// Whether task `id` depends on another or another on it.
fn in_chain(ws: &Workspace, id: &str) -> bool {
    crate::task::linked_chain(id, ws.tasks()).len() > 1
}

/// Node `item`'s kind icon and name, as the selection bar shows it.
fn node_label(ws: &Workspace, item: &Item, cx: &App) -> (Icon, String) {
    match item {
        Item::Task { id } => {
            let title = (ws.tasks().iter().find(|task| task.id == *id))
                .map_or(String::new(), |task| format!(" · {}", task.title));
            (Icon::Task, format!("{id}{title}"))
        }
        Item::Lead { task } => (Icon::Bot, format!("Lead · {task}")),
        Item::Agent { worktree } => {
            let name = ws.canvas_agent(worktree, cx).map(|card| card.agent.name);
            (
                Icon::Bot,
                name.unwrap_or_else(|| crate::paths::folder_name(worktree)),
            )
        }
        Item::Panel { id } => match ws.panel(*id) {
            // A Claude panel by its role ("Lead · t-1"), not its title.
            Some(panel) if panel.kind == PanelType::Claude => {
                (panel.kind.label().2, ws.claude_role(&panel.dir).label().0)
            }
            Some(panel) => (panel.kind.label().2, panel.title.to_string()),
            None => (Icon::File, "Panel".into()),
        },
        Item::Pr { branch, .. } => (Icon::GitPullRequest, branch.clone()),
        Item::Repo { path } => (Icon::GitRepo, crate::paths::folder_name(path)),
    }
}

/// Node `item`'s menu row taking it off the canvas: "Remove from canvas", "Hide" (a lead,
/// an agent, a panel closing only hides) or "Close". Its × button runs it too.
fn close_row(ws: &Workspace, item: &Item) -> (String, String, MenuAction) {
    let (name, label, action) = match item {
        Item::Lead { .. } | Item::Agent { .. } => ("hide", "Hide", MenuAction::Remove),
        Item::Panel { id } if ws.close_hides(*id) => ("close", "Hide", MenuAction::Close),
        Item::Panel { .. } => ("close", "Close", MenuAction::Close),
        _ => ("remove", "Remove from canvas", MenuAction::Remove),
    };
    (name.into(), label.into(), action)
}

/// What node `item`'s "⋮" menu offers: (selector name, label, action); `own` when it's its own
/// node's menu (not an agent's from its task's node). The selection bar offers them too.
fn menu_items(
    ws: &Workspace,
    item: &Item,
    own: bool,
    moved: &HashSet<PathBuf>,
    cx: &App,
) -> Option<Vec<(String, String, MenuAction)>> {
    let mut items: Vec<(String, String, MenuAction)> = Vec::new();
    match item {
        Item::Task { id } => {
            let card = ws.canvas_task(id, cx)?;
            for (name, label, action) in task_actions(ws, id, &card) {
                items.push((name.into(), label.into(), action));
            }
            // As its Lead button: once the lead's started.
            if !matches!(
                card.state,
                TaskState::Proposed | TaskState::Todo | TaskState::Blocked
            ) {
                let label = "Ask lead…".into();
                items.push(("ask-lead".into(), label, MenuAction::AskLead));
            }
            // Its other panel: the real Chain panel.
            if in_chain(ws, id) {
                items.push((
                    "chain-panel".into(),
                    "Chain panel".into(),
                    MenuAction::ChainPanel,
                ));
            }
            // As the Task panel's "⋮": Edit, Finish task…, Archive, Delete task….
            for action in offered_task_actions(ws, id, &card) {
                if action.in_menu() {
                    let label = action.label().into();
                    items.push((action.name().into(), label, MenuAction::Task(action)));
                }
            }
            items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
            if ws.canvas().placed_by_hand(id) {
                let label = "Reset layout".into();
                items.push(("reset-layout".into(), label, MenuAction::ResetLayout));
            }
            items.push(close_row(ws, item));
        }
        Item::Lead { .. } => {
            let label = "Ask lead…".into();
            items.push(("ask-lead".into(), label, MenuAction::AskLead));
            // Its panel is its Claude (`Workspace::open_lead`).
            items.push((
                "open-panel".into(),
                "Open in panel".into(),
                MenuAction::Claude,
            ));
            items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
            items.push(close_row(ws, item));
        }
        Item::Agent { .. } => {
            let label = "Ask agent…".into();
            items.push(("ask-agent".into(), label, MenuAction::AskAgent));
            // Its panel is its Claude.
            items.push((
                "open-panel".into(),
                "Open in panel".into(),
                MenuAction::Claude,
            ));
            for kind in [
                PanelType::Diff,
                PanelType::PullRequest,
                PanelType::Review,
                PanelType::File,
            ] {
                let label = match kind {
                    PanelType::PullRequest => "PR",
                    PanelType::File => "Files",
                    _ => kind.label().0,
                };
                items.push((kind.id().into(), label.into(), MenuAction::Open(kind)));
            }
            if let Item::Agent { worktree } = item {
                if ws.canvas_agent_has_pr(worktree, cx) {
                    items.push((
                        "pr-nodes".into(),
                        "PR on canvas".into(),
                        MenuAction::PrNodes,
                    ));
                }
                items.extend(agent_pr_items(ws, worktree, moved, cx));
                // As its worktree's sidebar heading's "⋮".
                let counts = ws.diff_counts().read(cx);
                if let Some((_, behind)) =
                    (counts.behind(worktree)).filter(|_| !counts.pulling(worktree))
                {
                    let label = format!("Pull (↓{behind} from origin)");
                    items.push(("pull".into(), label, MenuAction::Pull));
                }
                if ws.removable_at(worktree).is_some() {
                    let label = "Remove worktree…".into();
                    items.push(("remove-worktree".into(), label, MenuAction::RemoveWorktree));
                }
            }
            if own || ws.canvas().contains(item) {
                items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
                items.push(close_row(ws, item));
            }
        }
        Item::Pr { repo, branch } => {
            let card = ws.canvas_pr(repo, branch, cx)?;
            for (name, label, action) in pr_actions(ws, &card, cx) {
                items.push((name.into(), label, action));
            }
            // A task agent's PR: what its Chain panel line's menu offers about its PRs.
            if let Some(worktree) = &card.agent {
                items.extend(agent_pr_items(ws, worktree, moved, cx));
            }
            items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
            items.push(close_row(ws, item));
        }
        Item::Panel { id } => {
            // A Claude panel's node: its real terminal panel, or back as the node.
            if ws.is_claude_panel(*id) {
                let raw = !ws.is_claude_node(*id);
                items.push(match raw {
                    false => (
                        "open-panel".into(),
                        "Open in panel".into(),
                        MenuAction::ClaudeRaw(true),
                    ),
                    true => (
                        "claude-node".into(),
                        "Show as Claude node".into(),
                        MenuAction::ClaudeRaw(false),
                    ),
                });
                // As its header's buttons: not while it works.
                let working = (ws.canvas_claude(*id))
                    .is_some_and(|card| card.live.status == Some(Status::Working));
                if !raw && !working {
                    items.push((
                        "clear-context".into(),
                        "Clear context…".into(),
                        MenuAction::ClaudeClear,
                    ));
                    items.push((
                        "compact-context".into(),
                        "Compact context".into(),
                        MenuAction::ClaudeCompact,
                    ));
                }
            }
            items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
            items.push(close_row(ws, item));
        }
        Item::Repo { path } => {
            let card = ws.canvas_repo(path)?;
            if card.in_git {
                let label = "New worktree…".into();
                items.push(("new-worktree".into(), label, MenuAction::NewWorktree));
            }
            // Its worktrees the sidebar offers to remove, each after its confirm.
            for (ix, worktree) in card.worktrees.iter().enumerate() {
                if worktree.removable {
                    items.push((
                        format!("remove-worktree-{ix}"),
                        format!("Remove worktree {}…", worktree.name),
                        MenuAction::RemoveRepoWorktree(ix),
                    ));
                }
            }
            let label = "Remove from workspace…".into();
            items.push(("remove-repo".into(), label, MenuAction::RemoveRepo));
            items.push(("focus".into(), "Focus".into(), MenuAction::Focus));
            items.push(close_row(ws, item));
        }
    }
    if node_text(ws, item, cx).is_some() {
        let label = "Copy text".into();
        items.push(("copy-text".into(), label, MenuAction::CopyText));
    }
    // Offered while there's something related to select with it.
    if ws.canvas().contains(item) && ws.canvas_related(item).len() > 1 {
        items.push((
            "related".into(),
            "Select related".into(),
            MenuAction::SelectRelated,
        ));
    }
    Some(items)
}

/// Node `item`'s main text, as its "Copy text" row copies it: an agent's work summary (else
/// what it's doing, else its todo item); a task's title and summary; a lead's live line,
/// progress notes and plan note; a PR's title and description; a repo's latest commits'
/// subjects; a Claude node's latest answer (else its prompt). `None` with none.
fn node_text(ws: &Workspace, item: &Item, cx: &App) -> Option<String> {
    let text = match item {
        Item::Agent { worktree } => {
            let card = ws.canvas_agent(worktree, cx)?;
            let summary = card.agent.work_summary.trim().to_string();
            [Some(summary), card.live.line, card.todo]
                .into_iter()
                .flatten()
                .find(|text| !text.trim().is_empty())?
        }
        Item::Task { id } => {
            let card = ws.canvas_task(id, cx)?;
            [card.title, card.summary.trim().to_string()]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n")
        }
        Item::Lead { task } => {
            let card = ws.canvas_lead(task)?;
            (card.live.line.into_iter())
                .chain(card.recent.iter().map(|line| format!("✓ {line}")))
                .chain(Some(card.note))
                .filter(|text| !text.trim().is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        Item::Pr { repo, branch } => match ws.canvas_pr(repo, branch, cx)?.status {
            PrStatus::Pr(pr) => [pr.title, pr.body.trim().to_string()]
                .into_iter()
                .filter(|text| !text.is_empty())
                .collect::<Vec<_>>()
                .join("\n\n"),
            _ => return None,
        },
        Item::Repo { path } => (ws.canvas_repo(path)?.commits?.iter())
            .map(|commit| commit.subject.clone())
            .collect::<Vec<_>>()
            .join("\n"),
        Item::Panel { id } => {
            let card = ws.canvas_claude(*id).filter(|_| ws.is_claude_node(*id))?;
            let turn = card.turns.last()?;
            (turn.answer.clone())
                .filter(|answer| !answer.trim().is_empty())
                .unwrap_or_else(|| turn.prompt.clone())
        }
    };
    let text = text.trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// What PR node `card`'s "⋮" menu offers: (selector name, label, action). A tracked row's
/// stack-wide actions are on each of its nodes' menus.
fn pr_actions(ws: &Workspace, card: &PrCard, cx: &App) -> Vec<(&'static str, String, MenuAction)> {
    let mut items = Vec::new();
    let open = matches!(&card.status, PrStatus::Pr(pr) if pr.state == "OPEN")
        || card.status == PrStatus::Unknown;
    // A PR node is a tracked row's or a task agent's (`canvas_item_exists`). "Open in panel" is
    // a tracked row's overview, else its PR panel: its agent's worktree, else where its branch
    // is checked out.
    let pr_panel = card.agent.is_some() || card.worktree.is_some();
    match &card.row {
        Some(_) => {
            items.push((
                "open-panel",
                "Open in panel".into(),
                MenuAction::TrackedPanel,
            ));
            if pr_panel {
                items.push(("pr-panel", "PR panel".into(), MenuAction::PrPanel));
            }
        }
        None if pr_panel => items.push(("open-panel", "Open in panel".into(), MenuAction::PrPanel)),
        None => {}
    }
    if !card.url.is_empty() {
        items.push(("github", "Open on GitHub".into(), MenuAction::GitHub));
    }
    if let Some((key, base)) = &card.plan {
        let updates = ws.stack_updates().read(cx);
        if !(updates.run(key)).is_some_and(|run| !run.finished()) {
            let (_, label, _) = stack_updates::update_label(base, updates.plan_behind(key));
            items.push(("update", label, MenuAction::Update));
        }
    }
    let counts = ws.diff_counts().read(cx);
    if let Some(worktree) = &card.worktree
        && let Some((_, behind)) = (counts.behind(worktree)).filter(|_| !counts.pulling(worktree))
    {
        let label = format!("Pull (↓{behind} from origin)");
        items.push(("pull", label, MenuAction::Pull));
    }
    // A stack's branches, bottom first, when any is behind its remote one.
    let stack = &card.stack_worktrees;
    if stack.iter().any(|w| counts.behind(w).is_some()) && !stack.iter().any(|w| counts.pulling(w))
    {
        items.push((
            "pull-all",
            "Pull all (bottom first)".into(),
            MenuAction::PullAll,
        ));
    }
    if card.row.is_some() {
        if open {
            items.push(("ask", "Ask agent…".into(), MenuAction::Ask));
        }
        // Not while it's made: its node says so, with Stop.
        if !card.generating && !card.walk_checking_out {
            let label = if card.walkthrough {
                "Walkthrough"
            } else {
                "Walk me through"
            };
            items.push(("walkthrough", label.into(), MenuAction::Walkthrough));
        }
        // As its sidebar row's "⋮".
        items.push(("task", "Make a task…".into(), MenuAction::MakeTask));
        items.push(("untrack", "Stop tracking".into(), MenuAction::Untrack));
    }
    items
}

/// What a task agent's menu offers about its PRs (`chain_view::pr_rows`), as the Chain panel
/// line's: its split panel, the PR action it needs (none while one runs), Retarget, asking it
/// to merge / rebase; `moved`: the agents whose stacked-on branch moved.
fn agent_pr_items(
    ws: &Workspace,
    worktree: &Path,
    moved: &HashSet<PathBuf>,
    cx: &App,
) -> Vec<(String, String, MenuAction)> {
    let Some(agent) = ws.canvas_chain_agent(worktree, cx) else {
        return Vec::new();
    };
    let running = ws.pr_actions().read(cx).running(worktree);
    let statuses = Some(ws.pr_statuses().read(cx));
    (chain_view::pr_rows(&agent, moved.contains(worktree), statuses, running).into_iter())
        .filter_map(|row| match row {
            PrRow::Split(label) => Some(("split".into(), label.into(), MenuAction::Split)),
            PrRow::Running(_) => None,
            PrRow::Run(action, label) => {
                Some((action.id().into(), label, MenuAction::PrRun(action)))
            }
            PrRow::Ask(ask) => Some((ask.name.into(), ask.label, MenuAction::AskBase(ask.name))),
        })
        .collect()
}

/// Does task agent `worktree`'s PR menu row `action` (`agent_pr_items`), as the Chain panel's
/// events do; `moved` as its rows were offered.
fn run_agent_pr(
    ws: &mut Workspace,
    worktree: &Path,
    action: MenuAction,
    moved: &HashSet<PathBuf>,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    match action {
        MenuAction::Split => {
            ws.open_split(worktree.to_path_buf(), window, cx);
        }
        MenuAction::PrRun(action) => ws.run_pr_action(worktree, action, cx),
        MenuAction::AskBase(name) => {
            let Some(agent) = ws.canvas_chain_agent(worktree, cx) else {
                return;
            };
            let dep = chain_view::dep_status(&agent, Some(ws.pr_statuses().read(cx)));
            let ask = (chain_view::base_asks(&agent, moved.contains(worktree), &dep).into_iter())
                .find(|ask| ask.name == name);
            if let Some(ask) = ask {
                ws.ask_agent(worktree, ask.prompt, window, cx);
            }
        }
        _ => {}
    }
}

/// Does PR node `item`'s (`card`'s) menu row `action`; what it opens goes next to it.
fn run_pr_action(
    ws: &mut Workspace,
    item: &Item,
    card: PrCard,
    action: MenuAction,
    window: &mut Window,
    cx: &mut Context<Workspace>,
) {
    let row = card.row.clone();
    match (action, row) {
        (MenuAction::TrackedPanel, Some(id)) => {
            ws.canvas_open_tracked(&id, item.clone(), window, cx)
        }
        // The panel itself, not `show_pr`'s node.
        (MenuAction::PrPanel, _) => {
            if let Some(dir) = card.agent.or(card.worktree) {
                ws.open_pr(dir, window, cx);
            }
        }
        (MenuAction::GitHub, _) if !card.url.is_empty() => cx.open_url(&card.url),
        (MenuAction::Update, _) => {
            if let Some((key, _)) = card.plan {
                let updates = ws.stack_updates().clone();
                updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx));
            }
        }
        (MenuAction::Pull, _) => {
            if let Some(worktree) = card.worktree {
                let counts = ws.diff_counts().clone();
                counts.update(cx, |counts, cx| counts.pull(&worktree, cx));
            }
        }
        (MenuAction::PullAll, _) => {
            let counts = ws.diff_counts().clone();
            counts.update(cx, |counts, cx| counts.pull_all(card.stack_worktrees, cx));
        }
        // The sidebar's box (`start_ask`), drawn on the row's top node at any size.
        (MenuAction::Ask, Some(id)) => ws.start_ask(&id, window, cx),
        // New task's form, in its Task panel next to the node.
        (MenuAction::MakeTask, Some(id)) => {
            ws.task_from_tracked(&id, window, cx);
        }
        // Its nodes go off the canvas with it.
        (MenuAction::Untrack, Some(id)) => ws.untrack_row(&id, window, cx),
        (MenuAction::Walkthrough, Some(id)) => {
            ws.canvas_tracked_walkthrough(&id, item.clone(), window, cx)
        }
        _ => {}
    }
}

/// A dependency edge as drawn: the dependency's and the dependent's task id (or agent
/// worktree), its curve on the screen.
type ChainEdge<K> = (K, K, Curve);

/// The name of the dependency edge from task `dep`'s node to task `task`'s in selectors.
fn chain_key(dep: &str, task: &str) -> String {
    format!("{dep}-{task}")
}

/// A node's name in selectors: `task-<id>`, `lead-<task id>`, `agent-<worktree folder>`, `panel-<id>`,
/// `pr-<repo folder>-<branch, / as ->`, `repo-<folder>`.
pub fn node_key(item: &Item) -> String {
    match item {
        Item::Task { id } => format!("task-{id}"),
        Item::Lead { task } => format!("lead-{task}"),
        Item::Agent { worktree } => format!("agent-{}", crate::paths::folder_name(worktree)),
        Item::Panel { id } => format!("panel-{id}"),
        Item::Pr { repo, branch } => format!(
            "pr-{}-{}",
            crate::paths::folder_name(repo),
            branch.replace('/', "-")
        ),
        Item::Repo { path } => format!("repo-{}", crate::paths::folder_name(path)),
    }
}

/// Node `key`'s hint at its bottom, in the room left under its content: what resizing it
/// shows next, so a node being resized shows it has more.
fn render_hint(key: &str, hint: Hint, theme: &Theme) -> AnyElement {
    let label = match hint {
        Hint::Wider => "Wider to show more".to_string(),
        Hint::Taller(adds) => format!("Taller for {adds}"),
    };
    let key = key.to_string();
    div()
        .debug_selector(move || format!("canvas-hint-{key}"))
        .absolute()
        .left_0()
        .right_0()
        .bottom_0()
        .h(rems(canvas::HINT_H / BASE_REM))
        .flex()
        .items_center()
        .justify_center()
        .gap_1()
        .border_t_1()
        .border_color(rgb(theme.border))
        .text_xs()
        .text_color(rgb(theme.text_muted))
        .child(
            icon(match hint {
                Hint::Wider => Icon::ChevronRight,
                Hint::Taller(_) => Icon::ChevronDown,
            })
            .size_3()
            .text_color(rgb(theme.text_muted)),
        )
        .child(label)
        .into_any_element()
}

/// How much task `card`'s node shows at world size `size` and content size `scale`, by what it
/// has to show.
fn task_node_level(
    ws: &Workspace,
    card: &TaskCard,
    size: (f32, f32),
    scale: f32,
) -> Fitted<TaskLevel> {
    let actions: Vec<&str> = (task_actions(ws, &card.id, card).into_iter())
        .map(|(_, label, _)| label)
        .collect();
    let agents: Vec<_> = card.agents.iter().map(|row| live_fit(&row.live)).collect();
    let fit = canvas::TaskFit {
        title: &card.title,
        live: card.live.as_ref().and_then(|(_, live)| live_fit(live)),
        agents: &agents,
        summary: card.summary.trim(),
        actions: &actions,
    };
    canvas::task_fit(size, scale, &fit)
}

/// The height node `item` needs to show all of the level it shows at world size `size`, at
/// its content size; `None` when it isn't on the canvas or has no levels (a panel).
pub fn full_h_at(ws: &Workspace, item: &Item, size: (f32, f32), cx: &App) -> Option<f32> {
    let scale = ws.canvas().node(item)?.scale;
    Some(match item {
        Item::Task { id } => task_node_level(ws, &ws.canvas_task(id, cx)?, size, scale).full_h,
        Item::Lead { task } => {
            ws.canvas_lead(task)?;
            lead_node_level(size, scale).full_h
        }
        Item::Agent { worktree } => {
            agent_node_level(ws, &ws.canvas_agent(worktree, cx)?, size, scale, cx).full_h
        }
        Item::Pr { repo, branch } => {
            pr_node_level(ws, &ws.canvas_pr(repo, branch, cx)?, size, scale, cx).full_h
        }
        Item::Repo { path } => repo_node_level(&ws.canvas_repo(path)?, size, scale).full_h,
        Item::Panel { .. } => return None,
    })
}

/// The level task `id`'s node would show at world size `size`, at its content size; `None`
/// when it isn't on the canvas.
pub fn task_level_at(ws: &Workspace, id: &str, size: (f32, f32), cx: &App) -> Option<TaskLevel> {
    let node = ws.canvas().node(&Item::Task { id: id.into() })?;
    let card = ws.canvas_task(id, cx)?;
    Some(task_node_level(ws, &card, size, node.scale).level)
}

/// The buttons a big enough PR node shows: its "⋮" menu's actions on it (not the ones opening
/// it elsewhere); a tracked row's stack-wide ones on its top node only, below it its own Pull.
fn pr_buttons(ws: &Workspace, card: &PrCard, cx: &App) -> Vec<(&'static str, String, MenuAction)> {
    let shown: &[&str] = match card.top {
        true => &[
            "update",
            "pull",
            "pull-all",
            "ask",
            "walkthrough",
            "task",
            "untrack",
        ],
        false => &["pull"],
    };
    (pr_actions(ws, card, cx).into_iter())
        .filter(|(name, ..)| shown.contains(name))
        .collect()
}

/// The task agent whose PR `card` is, not finished.
fn pr_agent<'a>(ws: &'a Workspace, card: &PrCard) -> Option<&'a crate::task::TaskAgent> {
    let worktree = card.agent.as_ref()?;
    (ws.tasks().iter().filter(|task| !task.done))
        .flat_map(|task| &task.agents)
        .find(|agent| &agent.worktree == worktree)
}

/// How much PR `card`'s node shows at world size `size` and content size `scale`, by what it
/// has to show.
fn pr_node_level(
    ws: &Workspace,
    card: &PrCard,
    size: (f32, f32),
    scale: f32,
    cx: &App,
) -> Fitted<PrLevel> {
    let (title, description, editable) = match &card.status {
        PrStatus::Pr(pr) => (pr.title.as_str(), pr.body.trim(), pr.state == "OPEN"),
        PrStatus::NoPr => ("No PR yet", "", false),
        PrStatus::Unknown => ("Not looked up yet", "", false),
    };
    let details = card.worktree.is_some();
    let mut actions: Vec<String> = (pr_buttons(ws, card, cx).into_iter())
        .map(|(_, label, _)| label)
        .collect();
    // Its in-place PR action's button: an icon before its label.
    if let Some(agent) = pr_agent(ws, card) {
        let label = pr_action_label(ws, agent, cx);
        actions.extend(label.map(|label| format!("   {label}")));
    }
    let actions: Vec<&str> = actions.iter().map(String::as_str).collect();
    let live = card.live.as_ref().map(|(_, live)| live);
    let (questions, options) = live.map(live_questions).unwrap_or_default();
    let fit = canvas::PrFit {
        title,
        details,
        live: live.and_then(live_fit),
        questions: &questions,
        options: options.as_deref(),
        actions: &actions,
        description,
        editable,
    };
    canvas::pr_fit(size, scale, &fit)
}

/// The level PR node `item` would show at world size `size`, at its content size; `None` when
/// it isn't on the canvas.
pub fn pr_level_at(ws: &Workspace, item: &Item, size: (f32, f32), cx: &App) -> Option<PrLevel> {
    let node = ws.canvas().node(item)?;
    let Item::Pr { repo, branch } = item else {
        return None;
    };
    let card = ws.canvas_pr(repo, branch, cx)?;
    Some(pr_node_level(ws, &card, size, node.scale, cx).level)
}

/// The label of the PR action the task agent in `worktree`'s node offers in place, or of the
/// one running.
fn pr_action_label(
    ws: &Workspace,
    agent: &crate::task::TaskAgent,
    cx: &App,
) -> Option<&'static str> {
    match ws.pr_actions().read(cx).running(&agent.worktree) {
        Some(running) => Some(running.running()),
        None => pr_actions::offered(agent, ws.pr_statuses().read(cx), None).map(|a| a.label()),
    }
}

/// How much agent `card`'s node shows at world size `size` and content size `scale`, by what it
/// has to show.
fn agent_node_level(
    ws: &Workspace,
    card: &AgentCard,
    size: (f32, f32),
    scale: f32,
    cx: &App,
) -> Fitted<AgentLevel> {
    let (questions, options) = live_questions(&card.live);
    let action = pr_action_label(ws, &card.agent, cx);
    let fit = canvas::AgentFit {
        live: live_fit(&card.live),
        questions: &questions,
        options: options.as_deref(),
        action,
        todo: card.todo.as_deref(),
        summary: card.agent.work_summary.trim(),
    };
    canvas::agent_fit(size, scale, &fit)
}

/// How much a lead's node shows at world size `size` and content size `scale`: not by
/// its content, which changes as the lead works (`canvas::lead_fit`).
fn lead_node_level(size: (f32, f32), scale: f32) -> Fitted<LeadLevel> {
    canvas::lead_fit(size, scale)
}

/// The level task `id`'s lead node would show at world size `size`, at its content size;
/// `None` when it isn't on the canvas.
pub fn lead_level_at(ws: &Workspace, id: &str, size: (f32, f32)) -> Option<LeadLevel> {
    let item = Item::Lead { task: id.into() };
    let node = ws.canvas().node(&item)?;
    ws.canvas_lead(id)?;
    Some(lead_node_level(size, node.scale).level)
}

/// What agent `live` asks, for its node's fit: its questions (header, text), and the options
/// of the one answered in place.
#[allow(clippy::type_complexity)]
fn live_questions(live: &crate::task_view::Live) -> (Vec<(&str, &str)>, Option<Vec<&str>>) {
    let questions = (live.questions.iter())
        .map(|question| (question.header.as_str(), question.question.as_str()))
        .collect();
    let options = crate::task_view::answerable(live).map(|question| {
        (question.options.iter())
            .map(|option| option.label.as_str())
            .collect()
    });
    (questions, options)
}

/// How much repo `card`'s node shows at world size `size` and content size `scale`.
fn repo_node_level(card: &RepoCard, size: (f32, f32), scale: f32) -> Fitted<RepoLevel> {
    let commits = (card.head.as_ref()).map(|_| card.commits.as_ref().map_or(0, Vec::len));
    let fit = canvas::RepoFit {
        worktrees: card.worktrees.len(),
        commits,
    };
    canvas::repo_fit(size, scale, &fit)
}

/// The level the node of the repo added as `path` would show at world size `size`, at its
/// content size; `None` when it isn't on the canvas.
pub fn repo_level_at(ws: &Workspace, path: &Path, size: (f32, f32)) -> Option<RepoLevel> {
    let item = Item::Repo {
        path: path.to_path_buf(),
    };
    let node = ws.canvas().node(&item)?;
    let card = ws.canvas_repo(path)?;
    Some(repo_node_level(&card, size, node.scale).level)
}

/// The level agent node `worktree` would show at world size `size`, at its content size; `None`
/// when it isn't on the canvas.
pub fn agent_level_at(
    ws: &Workspace,
    worktree: &Path,
    size: (f32, f32),
    cx: &App,
) -> Option<AgentLevel> {
    let item = Item::Agent {
        worktree: worktree.to_path_buf(),
    };
    let node = ws.canvas().node(&item)?;
    let card = ws.canvas_agent(worktree, cx)?;
    Some(agent_node_level(ws, &card, size, node.scale, cx).level)
}

/// The buttons opening the panels of the agent in `worktree`, its own Claude focused rather
/// than a second one; selected as `{prefix}-open-<kind>`.
fn open_buttons(prefix: &str, worktree: &Path, cx: &mut Context<CanvasView>) -> Vec<AnyElement> {
    let theme = Theme::get(cx);
    AGENT_OPENS
        .map(|kind| {
            let worktree = worktree.to_path_buf();
            let selector = format!("{prefix}-open-{}", kind.id());
            match kind {
                PanelType::Claude => open_button(
                    selector,
                    kind,
                    "Focus the agent's Claude Code, reopening it if it's closed".into(),
                    move |cx| cx.emit(FocusAgent(worktree.clone())),
                    &theme,
                    cx,
                ),
                _ => open_button(
                    selector,
                    kind,
                    kind.tooltip(),
                    move |cx| cx.emit(OpenInWorktree(worktree.clone(), kind)),
                    &theme,
                    cx,
                ),
            }
        })
        .into()
}

/// The line `live` draws on a task's node, as `render_live` does: working on something, or
/// needing you.
fn live_fit(live: &crate::task_view::Live) -> Option<canvas::LiveFit<'_>> {
    let line = live.line.as_deref();
    match live.status? {
        Status::NeedsPermission => Some(canvas::LiveFit {
            line: line.unwrap_or(""),
            needs_you: true,
        }),
        Status::Working => Some(canvas::LiveFit {
            line: line?,
            needs_you: false,
        }),
        Status::Done => None,
    }
}

/// An agent's status dot, muted while its Claude isn't running.
fn status_dot(status: Option<Status>, theme: &Theme) -> Div {
    let color = status.map_or(theme.text_muted, |status| status_color(status, theme));
    div().flex_none().size(rems(0.4375)).bg(rgb(color))
}

fn status_color(status: Status, theme: &Theme) -> u32 {
    match status {
        Status::Working => theme.agent_working,
        Status::NeedsPermission => theme.agent_permission,
        Status::Done => theme.agent_done,
    }
}

/// The workspace's dropdown, squared with a hard shadow as the canvas' nodes are.
fn canvas_menu(selector: &'static str, items: Div, theme: &Theme) -> Div {
    menu_panel(selector, items, theme)
        .rounded_none()
        .shadow(vec![hard_shadow(rgba(0x0000_0080), 4.)])
}

/// A node's kind color: its strip, border, wash and the edges from it.
fn kind_color(item: &Item, theme: &Theme) -> u32 {
    match item {
        Item::Task { .. } => theme.canvas_task,
        Item::Lead { .. } => theme.canvas_lead,
        Item::Agent { .. } => theme.canvas_agent,
        Item::Pr { .. } => theme.canvas_pr,
        Item::Repo { .. } => theme.canvas_repo,
        Item::Panel { .. } => theme.canvas_panel,
    }
}

/// `a` moved `t` (0..1) of the way to `b`, channel by channel: a theme color tinted by another.
fn mix(a: u32, b: u32, t: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = ((a >> shift & 0xff) as f32, (b >> shift & 0xff) as f32);
        ((a + (b - a) * t).round() as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// An unblurred shadow `offset` down and right: the canvas' square, printed look.
fn hard_shadow(color: gpui::Rgba, offset: f32) -> BoxShadow {
    BoxShadow {
        color: color.into(),
        offset: point(px(offset), px(offset)),
        blur_radius: px(0.),
        spread_radius: px(0.),
    }
}

/// A task node's status ring: turning while working, in the permission color when it needs
/// you, filled when done, dashed-muted otherwise.
fn ring(state: TaskState, theme: &Theme) -> AnyElement {
    let base = div().flex_none().size(rems(0.875)).border_2();
    match state {
        TaskState::Working | TaskState::Planning => base
            .border_color(rgb(theme.agent_working))
            .child(
                icon(Icon::Loader)
                    .size(rems(0.625))
                    .text_color(rgb(theme.agent_working))
                    .with_animation(
                        "canvas-ring",
                        Animation::new(Duration::from_secs(1)).repeat(),
                        |svg, delta| {
                            svg.with_transformation(gpui::Transformation::rotate(gpui::percentage(
                                delta,
                            )))
                        },
                    ),
            )
            .into_any_element(),
        TaskState::NeedsYou | TaskState::PlanReady => base
            .border_color(rgb(theme.agent_permission))
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(rems(0.3)).bg(rgb(theme.agent_permission)))
            .into_any_element(),
        TaskState::Waiting | TaskState::Finished => base
            .border_color(rgb(theme.agent_done))
            .bg(rgb(theme.agent_done))
            .into_any_element(),
        _ => base
            .border_dashed()
            .border_color(rgb(theme.text_muted))
            .into_any_element(),
    }
}

/// An edge's bezier curve: start, two control points, end.
type Curve = [(f32, f32); 4];

/// An edge as drawn: its curve on screen (canvas-relative), color, whether either end is
/// selected, and its moving dots' color while its agent works or needs you.
#[derive(Clone)]
struct Edge {
    curve: [(f32, f32); 4],
    color: u32,
    highlighted: bool,
    flow: Option<u32>,
    // A dependency between tasks, not a parent → child link.
    dashed: bool,
}

/// Paints the dot grid and the edges inside `bounds`; `phase` (0..1) moves the flowing dots.
fn paint_background(
    bounds: Bounds<Pixels>,
    camera: Camera,
    edges: &[Edge],
    phase: f32,
    (dot, ground): (u32, u32),
    window: &mut Window,
) {
    let origin = bounds.origin;
    let at = |(x, y): (f32, f32)| origin + point(px(x), px(y));
    let (w, h): (f32, f32) = (bounds.size.width.into(), bounds.size.height.into());
    let step = camera.grid_step();
    let dot_size = size(px(1.5), px(1.5));
    let mut y = camera.y.rem_euclid(step);
    while y < h {
        let mut x = camera.x.rem_euclid(step);
        while x < w {
            // Every 4th dot each way a small cross: a major grid, as on squared paper.
            let index = |v: f32, cam: f32| ((v - cam) / step).round() as i64;
            if index(x, camera.x) % 4 == 0 && index(y, camera.y) % 4 == 0 {
                let center = at((x + 0.75, y + 0.75));
                for arm in [size(px(7.), px(1.)), size(px(1.), px(7.))] {
                    window.paint_quad(fill(Bounds::centered_at(center, arm), rgb(dot)));
                }
            } else {
                window.paint_quad(fill(Bounds::new(at((x, y)), dot_size), rgb(dot)));
            }
            x += step;
        }
        y += step;
    }
    for edge in edges {
        let [a, b, c, d] = edge.curve;
        let mut path = PathBuilder::stroke(px(if edge.highlighted { 2. } else { 1.5 }));
        if edge.dashed {
            path = path.dash_array(&[px(6.), px(4.)]);
        }
        path.move_to(at(a));
        path.cubic_bezier_to(at(d), at(b), at(c));
        let alpha = if edge.highlighted { 0xff } else { 0x80 };
        if let Ok(path) = path.build() {
            window.paint_path(path, rgba((edge.color << 8) | alpha));
        }
        if let Some(flow) = edge.flow {
            let length = ((d.0 - a.0).powi(2) + (d.1 - a.1).powi(2)).sqrt();
            let count = (length / 18.).max(2.) as usize;
            for ix in 0..count {
                let t = (ix as f32 + phase) / count as f32;
                let center = at(canvas::bezier_point(&edge.curve, t));
                let quad = fill(Bounds::centered_at(center, size(px(3.), px(3.))), rgb(flow));
                window.paint_quad(quad);
            }
        }
        for end in [a, d] {
            let port = Bounds::centered_at(at(end), size(px(8.), px(8.)));
            let quad = fill(port, rgb(edge.color))
                .border_widths(px(1.5))
                .border_color(rgb(ground));
            window.paint_quad(quad);
        }
    }
}

/// The workspace's name in capitals at major squares' corners spread through the grid, in
/// the dots' color at a quarter opacity, moving with it (`Camera::watermark_spots`).
fn paint_watermark(
    bounds: Bounds<Pixels>,
    camera: Camera,
    name: &SharedString,
    color: u32,
    window: &mut Window,
    cx: &mut App,
) {
    if name.is_empty() {
        return;
    }
    let name: SharedString = name.to_uppercase().into();
    let run = TextRun {
        len: name.len(),
        font: Font {
            weight: FontWeight::BOLD,
            ..font(FONT_FAMILY)
        },
        // A quarter opaque, so it stays behind the grid's dots of the same color.
        color: rgba((color << 8) | 0x40).into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let font_size = px(32.);
    let line = (window.text_system()).shape_line(name.clone(), font_size, &[run], None);
    let size = (bounds.size.width.into(), bounds.size.height.into());
    let line_height = font_size * 1.25;
    // Just inside the major square, right / below its corner's cross.
    let (dx, dy) = (8., 6.);
    let text = (f32::from(line.width) + dx, f32::from(line_height) + dy);
    for (x, y) in camera.watermark_spots(size, text) {
        let origin = bounds.origin + point(px(x + dx), px(y + dy));
        let _ = line.paint(origin, line_height, window, cx);
    }
}

impl Render for CanvasView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let root = div()
            .id("canvas")
            .debug_selector(|| "canvas".into())
            .track_focus(&self.focus_handle)
            .key_context("Canvas")
            .relative()
            .size_full()
            .overflow_hidden()
            .bg(rgb(theme.background));
        let Some(workspace) = self.workspace.upgrade() else {
            return root;
        };
        let ws = workspace.read(cx);
        let camera = ws.canvas_camera();
        if ws.canvas_moving() || ws.canvas_sliding() {
            window.request_animation_frame();
        }
        // With the nodes the flows' layout moved on their way.
        let data = ws.canvas_slid();
        // A stack's PR nodes are selected as one.
        let selected: Vec<Item> = data.groups_of(ws.canvas_selection(), false);
        let bounds_cell = ws.canvas_bounds();
        // A node focused before the canvas had a size is focused once it's drawn.
        let drawn = ws.canvas_focus_pending().then(|| workspace.downgrade());
        // Drop what no longer exists (a finished task's agents, a closed panel) from the drawing.
        let shown: Vec<&Node> = (data.nodes.iter())
            .filter(|node| ws.canvas_item_exists(&node.item))
            .collect();
        (self.drawn_h.borrow_mut()).retain(|item, _| shown.iter().any(|n| n.item == *item));
        let mut edges: Vec<Edge> = (data.edges().into_iter())
            .filter(|(parent, child)| shown.contains(parent) && shown.contains(child))
            .map(|(parent, child)| {
                let curve = canvas::edge_curve(self.drawn_rect(parent), self.drawn_rect(child))
                    .map(|point| camera.to_screen(point));
                // An agent's color, and its panels'; other links in their parent's kind color.
                let agent = [&child.item, &parent.item]
                    .into_iter()
                    .find_map(|item| match item {
                        Item::Agent { worktree } => ws.canvas_agent(worktree, cx),
                        _ => None,
                    });
                // A stack's parts' links in the open PR color.
                let stack = matches!(
                    (&parent.item, &child.item),
                    (Item::Pr { .. }, Item::Pr { .. })
                );
                let color = (agent.as_ref())
                    .and_then(|agent| agent.color)
                    .unwrap_or(if stack {
                        theme.pr_open
                    } else {
                        kind_color(&parent.item, &theme)
                    });
                // Into a lead that needs you: dashed, in the permission color.
                let lead_waits = match &child.item {
                    Item::Lead { task } => ws.canvas_lead(task).is_some_and(|lead| lead.needs_you),
                    _ => false,
                };
                let color = if lead_waits {
                    theme.agent_permission
                } else {
                    color
                };
                let flow = match (&child.item, agent.and_then(|agent| agent.live.status)) {
                    (Item::Agent { .. }, Some(Status::Working)) => Some(color),
                    (Item::Agent { .. }, Some(Status::NeedsPermission)) => {
                        Some(theme.agent_permission)
                    }
                    _ => None,
                };
                let highlighted = [&parent.item, &child.item]
                    .into_iter()
                    .any(|item| selected.contains(item));
                Edge {
                    curve,
                    color,
                    highlighted,
                    flow,
                    dashed: lead_waits,
                }
            })
            .collect();
        // Each task's node linked to those of the tasks depending on it, dashed: the chain.
        let deps = ws.canvas_dependencies();
        let dep_edges: Vec<(String, String, Curve)> = (data.dependency_edges(&deps))
            .into_iter()
            .filter(|(dep, user)| shown.contains(dep) && shown.contains(user))
            .filter_map(|(dep, user)| {
                let (Item::Task { id: dep_id }, Item::Task { id }) = (&dep.item, &user.item) else {
                    return None;
                };
                let curve = canvas::edge_curve(self.drawn_rect(dep), self.drawn_rect(user))
                    .map(|point| camera.to_screen(point));
                Some((dep_id.clone(), id.clone(), curve))
            })
            .collect();
        edges.extend(dep_edges.iter().map(|(dep, id, curve)| {
            Edge {
                curve: *curve,
                color: theme.canvas_dependency,
                highlighted: [dep, id]
                    .into_iter()
                    .any(|id| selected.contains(&Item::Task { id: id.clone() })),
                flow: None,
                dashed: true,
            }
        }));
        // Each stacked agent's node linked to that of the agent it's stacked on, as the tasks'.
        let agent_deps = ws.canvas_agent_dependencies();
        let agent_edges: Vec<(PathBuf, PathBuf, Curve)> = (data
            .agent_dependency_edges(&agent_deps))
        .into_iter()
        .filter(|(dep, user)| shown.contains(dep) && shown.contains(user))
        .filter_map(|(dep, user)| {
            let (Item::Agent { worktree: on }, Item::Agent { worktree }) = (&dep.item, &user.item)
            else {
                return None;
            };
            let curve = canvas::edge_curve(self.drawn_rect(dep), self.drawn_rect(user))
                .map(|point| camera.to_screen(point));
            Some((on.clone(), worktree.clone(), curve))
        })
        .collect();
        edges.extend(agent_edges.iter().map(|(dep, worktree, curve)| Edge {
            curve: *curve,
            color: theme.canvas_dependency,
            highlighted: [dep, worktree].into_iter().any(|worktree| {
                selected.contains(&Item::Agent {
                    worktree: worktree.clone(),
                })
            }),
            flow: None,
            dashed: true,
        }));
        // The ports of the nodes waiting on the user, and the hovered one's ghosts' edges with
        // the others.
        self.lay_out_ports(ws, &data, &camera, &mut edges, cx);
        let stacked = ws.canvas_stacked(cx);
        let empty = shown.is_empty();
        let shown: Vec<Node> = shown.into_iter().cloned().collect();
        let colors = (theme.canvas_dot, theme.background);
        let name: SharedString = ws.name().to_string().into();
        let flowing = edges.iter().any(|edge| edge.flow.is_some());
        let background_with = move |phase: f32| {
            let (edges, bounds_cell) = (edges.clone(), bounds_cell.clone());
            let (drawn, name) = (drawn.clone(), name.clone());
            canvas(
                move |bounds, window, cx| {
                    bounds_cell.set(bounds);
                    if let Some(workspace) = drawn {
                        window.defer(cx, move |_, cx| {
                            let _ = workspace.update(cx, |ws, cx| ws.canvas_drawn(cx));
                        });
                    }
                },
                move |bounds, _, window, cx| {
                    // The name first, under the grid's dots and the edges.
                    paint_watermark(bounds, camera, &name, colors.0, window, cx);
                    paint_background(bounds, camera, &edges, phase, colors, window);
                },
            )
            .absolute()
            .size_full()
        };
        let background = div().absolute().size_full();
        let background = if flowing {
            background
                .with_animation(
                    "canvas-flow",
                    Animation::new(Duration::from_millis(1100)).repeat(),
                    move |this, phase| this.child(background_with(phase)),
                )
                .into_any_element()
        } else {
            background.child(background_with(0.)).into_any_element()
        };
        self.drawn_chain = (dep_edges.iter())
            .map(|(dep, id, _)| (dep.clone(), id.clone()))
            .collect();
        self.drawn_agent_chain = (agent_edges.iter())
            .map(|(dep, worktree, _)| (dep.clone(), worktree.clone()))
            .collect();
        self.check_moved(&stacked, cx);
        let warnings = self.render_chain_warnings(
            &stacked,
            (&dep_edges, &agent_edges),
            &shown,
            &camera,
            window,
            cx,
        );
        // Several selected: a faint rectangle around them all, behind them, so the selection
        // reads as one area whatever its nodes' colors.
        let selection_area = (selected.len() > 1)
            .then(|| {
                let members: Vec<Item> = (selected.iter())
                    .flat_map(|item| data.group(item))
                    .filter(|item| shown.iter().any(|node| node.item == *item))
                    .collect();
                data.bounds_of(&members)
            })
            .flatten()
            .map(|rect| {
                let pad = SELECTION_PAD * camera.zoom;
                let (x, y) = camera.to_screen((rect.x, rect.y));
                div()
                    .debug_selector(|| "canvas-selection-area".into())
                    .absolute()
                    .left(px(x - pad))
                    .top(px(y - pad))
                    .w(px(rect.w * camera.zoom + 2. * pad))
                    .h(px(rect.h * camera.zoom + 2. * pad))
                    .border_1()
                    .border_dashed()
                    .border_color(rgba((theme.canvas_marquee << 8) | 0x55))
                    .bg(rgba((theme.canvas_marquee << 8) | 0x0a))
            });
        let frames = self.render_frames(&data, &camera, cx);
        let nodes: Vec<AnyElement> = (shown.iter())
            .filter_map(|node| {
                let selected = selected.contains(&node.item);
                self.render_node(node, &camera, selected, window, cx)
            })
            .collect();
        let ghosts = self.render_port_ghosts(&workspace, &camera, cx);
        let following = workspace.read(cx).canvas_following();
        let stage = self.render_stage(&workspace, cx);
        let task_list = self.render_task_list(&workspace, cx);
        let pointers = self.render_pointers(&workspace, cx);
        let rails = self.render_rails(&workspace, &shown, &camera, window, cx);
        let claude_overlays = self.render_claude_overlays(&workspace, &shown, &camera, window, cx);
        {
            let workspace = workspace.downgrade();
            let drawn_h = self.drawn_h.clone();
            window.defer(cx, move |_, cx| {
                let _ = workspace.update(cx, |ws, cx| {
                    ws.canvas_sync_ports(cx);
                    ws.canvas_follow(&drawn_h.borrow(), cx);
                });
            });
        }
        let menu = (self.menu.clone())
            .and_then(|menu| self.render_menu(&menu, &camera, window, cx))
            .map(|menu| {
                click_menu_backdrop(
                    // Itself, sized: clicks on it mustn't reach the backdrop.
                    Some(menu),
                    window,
                    cx.listener(|this, _, _, cx| {
                        this.menu = None;
                        cx.notify();
                    }),
                )
            });
        let group_menu = (self.group_menu.clone())
            .and_then(|on| self.render_group_menu(&on, selected.len(), &camera, cx))
            .map(|menu| {
                click_menu_backdrop(
                    Some(menu),
                    window,
                    cx.listener(|this, _, _, cx| {
                        this.group_menu = None;
                        cx.notify();
                    }),
                )
            });
        let marquee = self.marquee.map(|(from, to)| {
            let origin = bounds_cell_origin(&workspace, cx);
            let (from, to) = (from - origin, to - origin);
            div()
                .debug_selector(|| "canvas-marquee".into())
                .absolute()
                .left(from.x.min(to.x))
                .top(from.y.min(to.y))
                .w((from.x - to.x).abs())
                .h((from.y - to.y).abs())
                .border_1()
                .border_color(rgb(theme.canvas_marquee))
                .bg(rgba((theme.canvas_marquee << 8) | 0x1f))
        });
        // While a marquee, a middle-button pan or a drag of nodes lasts, the mouse anywhere in
        // the window: gpui's element listeners only hear it over their own element (a drop on
        // a node doesn't reach the canvas').
        let dragging = matches!(self.drag, Some(Drag::Nodes { .. } | Drag::Resize { .. }));
        let tracking = (self.marquee.is_some() || self.middle_pan || dragging).then(|| {
            let moved = cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if this.middle_pan && event.pressed_button == Some(MouseButton::Middle) {
                    this.drag_to(event.position, cx);
                }
            });
            let up = cx.listener(|this, _: &MouseUpEvent, _, cx| this.mouse_up(cx));
            let (moved, up) = (Rc::new(moved), Rc::new(up));
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = moved.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            moved(event, window, cx);
                        }
                    });
                    let up = up.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble {
                            up(event, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_0()
        });
        // The middle button pans from anywhere on the canvas: heard by the window before any
        // element, as a panel's node (which takes the mouse for itself) or a node's buttons
        // would keep it from the canvas' own listeners.
        let middle_press = {
            let pressed = cx.listener(|this, event: &MouseDownEvent, window, cx| {
                window.focus(&this.focus_handle);
                this.start_middle_pan(event.position, cx);
            });
            let pressed = Rc::new(pressed);
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let pressed = pressed.clone();
                    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture
                            && event.button == MouseButton::Middle
                            && bounds.contains(&event.position)
                        {
                            cx.stop_propagation();
                            pressed(event, window, cx);
                        }
                    });
                },
            )
            .absolute()
            .size_full()
        };
        let actions =
            (self.actions.as_ref()).map(|menu| self.render_actions(menu, &workspace, window, cx));
        let search = self.search.as_ref().map(|search| {
            let origin = bounds_cell_origin(&workspace, cx);
            click_menu_backdrop(
                Some(
                    div()
                        .absolute()
                        .left(origin.x + px(search.at.0))
                        .top(origin.y + px(search.at.1))
                        .child(search.palette.clone()),
                ),
                window,
                cx.listener(|this, _, window, cx| {
                    this.search = None;
                    window.focus(&this.focus_handle);
                    cx.notify();
                }),
            )
        });
        root.on_action(
            cx.listener(|this, _: &AddTask, window, cx| this.open_search_centered(window, cx)),
        )
        .on_key_down(
            cx.listener(|this, event: &KeyDownEvent, window, cx| this.key_down(event, window, cx)),
        )
        .on_key_up(cx.listener(|this, event: &KeyUpEvent, _, _| {
            if event.keystroke.key == "space" {
                this.space = false;
            }
        }))
        .on_scroll_wheel(
            cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.scroll(event, cx)),
        )
        .on_drag_move(
            cx.listener(|this, event: &DragMoveEvent<CanvasDrag>, _, cx| {
                this.drag_to(event.event.position, cx)
            }),
        )
        .child(
            // The empty canvas: a drag selects what its marquee touches (⌘ adds to the
            // selection; with Space held, or the middle button, it pans), a click clears the
            // selection, a double- or right-click opens the canvas menu.
            div()
                .id("canvas-ground")
                .debug_selector(|| "canvas-ground".into())
                .absolute()
                .size_full()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        window.focus(&this.focus_handle);
                        // Not the canvas taking focus back from what this opens.
                        window.prevent_default();
                        this.menu = None;
                        this.group_menu = None;
                        this.close_rails(window, cx);
                        if event.click_count >= 2 {
                            this.actions_at(event.position, window, cx);
                            return;
                        }
                        if this.space {
                            this.start_drag(None, event.position, cx);
                            return;
                        }
                        let add = event.modifiers.platform;
                        let base = match (add, this.workspace.upgrade()) {
                            (true, Some(ws)) => ws.read(cx).canvas_selection().to_vec(),
                            _ => Vec::new(),
                        };
                        this.drag = Some(Drag::Select {
                            start: event.position,
                            base,
                        });
                        if !add {
                            this.update_workspace(cx, |ws, cx| ws.canvas_select(None, cx));
                        }
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(|this, event: &MouseDownEvent, window, cx| {
                        window.prevent_default();
                        this.actions_at(event.position, window, cx)
                    }),
                )
                .on_drag(CanvasDrag, |_, _, _, cx| cx.new(|_| EmptyView))
                .child(background),
        )
        .children(frames)
        .children(selection_area)
        .children(warnings)
        .when(empty, |this| {
            this.child(
                div()
                    .debug_selector(|| "canvas-empty".into())
                    .absolute()
                    .size_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(rgb(theme.text_muted))
                    .child(
                        "Double-click, right-click or press / for the canvas menu: tasks, PRs, \
                        repos and more",
                    ),
            )
        })
        // Under the nodes: a flow's frame keeps them clear; a node over a task's out of a
        // flow stays reachable.
        .children(ghosts)
        .children(nodes)
        // Over the nodes: a hovered node's More… port overlays what's right of it; a Claude
        // node's bubbles and prompt box what's above and under it.
        .children(rails)
        .children(claude_overlays)
        .children(marquee)
        .children(tracking)
        .child(middle_press)
        .child(self.render_zoom(camera.zoom, following, cx))
        .children(stage)
        .children(task_list)
        .children(pointers)
        .children(self.render_selection_bar(&workspace, cx))
        .children(menu)
        .children(group_menu)
        .children(actions)
        .children(search)
        .children(self.render_preview(cx))
    }
}

fn bounds_cell_origin(workspace: &Entity<Workspace>, cx: &App) -> Point<Pixels> {
    workspace.read(cx).canvas_bounds().get().origin
}

/// Draws `child` with rems of `rem`: a node's contents at the canvas' zoom.
struct Scaled {
    rem: Pixels,
    child: AnyElement,
}

impl IntoElement for Scaled {
    type Element = Self;

    fn into_element(self) -> Self {
        self
    }
}

impl Element for Scaled {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let id = window.with_rem_size(Some(self.rem), |window| {
            self.child.request_layout(window, cx)
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem), |window| {
            self.child.prepaint(window, cx);
        });
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_rem_size(Some(self.rem), |window| self.child.paint(window, cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mix_tints_channel_by_channel() {
        assert_eq!(mix(0x000000, 0xffffff, 0.), 0x000000);
        assert_eq!(mix(0x000000, 0xffffff, 1.), 0xffffff);
        assert_eq!(mix(0x102030, 0x304050, 0.5), 0x203040);
    }

    #[test]
    fn each_node_kind_has_its_own_color() {
        let theme = Theme::default();
        let items = [
            Item::Task { id: "a".into() },
            Item::Agent {
                worktree: "/w".into(),
            },
            Item::Pr {
                repo: "/r".into(),
                branch: "b".into(),
            },
            Item::Repo { path: "/r".into() },
        ];
        let mut colors: Vec<u32> = items.iter().map(|i| kind_color(i, &theme)).collect();
        colors.sort();
        colors.dedup();
        assert_eq!(colors.len(), items.len());
    }
}
