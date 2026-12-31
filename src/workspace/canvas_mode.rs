//! Canvas mode (`canvas.rs`, drawn by `canvas_view.rs`): the workspace shown as an endless
//! canvas of task, agent, panel, PR and repo nodes instead of its tabs (a stack as a column of PR
//! nodes, from a tracked row or a task agent's split branch). A panel is on the canvas or in a
//! tab, never both; opening one in canvas mode puts it on the canvas, next to the node whose menu
//! opened it, else where the canvas menu was opened, else by its agent or task.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    App, AppContext, Bounds, Context, Entity, EntityId, FocusHandle, Focusable, Pixels, Task,
    Window,
};

use super::{PanelId, Workspace};
use crate::agent_hook::Status;
use crate::canvas::{self, Arrange, Camera, Canvas, Item, Rect};
use crate::canvas_view::CanvasView;
use crate::chain_view::{self, ChainAgent};
use crate::git::{self, BranchSync, DiffMode};
use crate::pr_actions::{RunFix, RunPrAction};
use crate::pr_status::PrStatus;
use crate::state::WorkspaceState;
use crate::task::{self, Stage};
use crate::task_mcp;
use crate::task_view::{
    AnswerClaude, FocusAgent, Live, OpenInWorktree, OpenPr, StopWalkthrough, TaskState,
};
use crate::walkthrough_view::Subject;

/// How long the camera takes to move to a node it focuses.
pub const CAMERA_ANIMATION: Duration = Duration::from_millis(380);
// Room left around what Focus / Fit shows, and how far in they zoom at most (a panel's Focus
// zooms to exactly 100%, where it's drawn as everywhere else).
const FIT_PAD: f32 = 60.;
const FIT_MAX_ZOOM: f32 = 1.;
const GROUP_MAX_ZOOM: f32 = 1.1;
// How many nodes the focus history keeps (`CanvasMode::history`).
const HISTORY: usize = 20;

/// A workspace's canvas mode: whether it's on, the canvas, and the camera's move under way.
#[derive(Default)]
pub struct CanvasMode {
    on: bool,
    pub(super) canvas: Canvas,
    // The camera moves from this one (since then) to `canvas.camera`.
    from: Option<(Camera, Instant)>,
    // The node whose menu is opening a panel (`canvas_open_from`): it goes next to that one.
    open_from: Option<Item>,
    // Where the canvas menu opening a panel was opened (world, `canvas_open_at`): it goes there.
    open_at: Option<(f32, f32)>,
    // The canvas' bounds in the window as last drawn, set by the view.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    // A node focused before the canvas was first drawn (a panel shown at launch): its size
    // isn't known yet, so the camera goes to it once it is (`canvas_drawn`).
    focus_pending: Option<Item>,
    view: Option<Entity<CanvasView>>,
    // The view's, kept here: the workspace never reads the view, which calls into it.
    focus_handle: Option<FocusHandle>,
    // Repo nodes' latest commits, by their own checkout (`canvas_load_commits`).
    commits: HashMap<PathBuf, RepoCommits>,
    // The nodes selected or focused last, the latest last, each once: the one before comes
    // back into view when the active one goes away (`canvas_refocus`).
    pub(super) history: Vec<Item>,
    // Nodes the flows' layout moved, sliding from where they were drawn then (`canvas_slid`).
    slides: HashMap<Item, ((f32, f32), Instant)>,
    // Per task, its lead's last progress notes, the latest last (`LEAD_RECENT` at most), and
    // the plans it proposed last and before that: its node's recent lines and plan cards after
    // the plan started, and which cards changed. In memory only.
    lead_recent: HashMap<String, Vec<String>>,
    lead_plans: HashMap<String, (task_mcp::Plan, Option<task_mcp::Plan>)>,
    // Tasks whose merged PRs' "Keep worktrees" port was picked: no ports for them after that;
    // and the worktrees whose PR a port is merging, closing or reopening. In memory only.
    pub(super) kept: std::collections::HashSet<String>,
    pub(super) pr_busy: std::collections::HashSet<PathBuf>,
    // Follow (`canvas_follow`): whether it's turned off (the zoom bar's toggle; on by
    // default), and the step of the focused task the camera went to last, or noted. In
    // memory.
    pub(super) follow_off: bool,
    pub(super) followed: Option<FollowStep>,
    // Each task's ports from when its agents were last done (`TaskState::Waiting`), drawn
    // inactive while its lead or an agent works (`Workspace::canvas_drawn_ports`). In memory.
    pub(super) held_ports: HashMap<String, Vec<crate::canvas_ports::Ports>>,
    // Claude panels' turns, read from their transcripts for their nodes. In memory.
    pub(super) claude_turns: HashMap<PanelId, super::claude_node::ClaudeTurns>,
    // Claude panels drawn as their terminal on the canvas ("Open in panel"), not as a Claude
    // node. In memory.
    pub(super) claude_raw: std::collections::HashSet<PanelId>,
}

/// A repo's own checkout's latest commits as its node lists them, and how its branch stood
/// against origin's when they were read: they're read again once that changes.
struct RepoCommits {
    at: Option<BranchSync>,
    // `None` until first read.
    list: Option<Vec<git::Commit>>,
    _load: Task<()>,
}

/// A step of a task's flow, as Follow tells them apart: its active nodes
/// (`canvas_flow::active`), and whether it waits on the user there (its ports).
#[derive(Clone, Debug, PartialEq)]
pub struct FollowStep {
    pub task: String,
    pub active: Vec<Item>,
    pub waiting: bool,
}

/// What a task's node shows.
pub struct TaskCard {
    pub id: String,
    pub title: String,
    pub stage: String,
    pub state: TaskState,
    // Queued by Run chain: it runs once its dependencies are done.
    pub chained: bool,
    // What it's about (its description), for a node big enough to show it.
    pub summary: String,
    pub agents: Vec<AgentRow>,
    // The one live line: an agent that needs you, else one working, else its lead; with the
    // folder of the Claude it's about.
    pub live: Option<(PathBuf, Live)>,
}

/// What a task lead's node shows.
pub struct LeadCard {
    pub task: String,
    // The task's folder, where its lead's Claude runs.
    pub dir: PathBuf,
    pub status: canvas::LeadStatus,
    pub live: Live,
    // Its plan waits for the user's review, or its Claude asks something.
    pub needs_you: bool,
    // Its last progress notes, the latest last.
    pub recent: Vec<String>,
    // The plan waiting for review, else the one its agents were started from (while known).
    pub plan: Vec<PlanCard>,
    pub note: String,
}

/// An agent of a lead's plan, as its node's card shows it.
pub struct PlanCard {
    pub name: String,
    pub repo: String,
    pub brief: String,
    // Not as in the plan the lead proposed before this one (new, or its brief changed): the
    // lead changed it after the user's note.
    pub changed: bool,
}

/// One of a task's agents as its node lists it.
pub struct AgentRow {
    // Its name, worktree and stacked PRs.
    pub agent: task::TaskAgent,
    // "repo · branch".
    pub place: String,
    pub color: Option<u32>,
    pub live: Live,
}

/// What a repo's node shows: what the sidebar lists under the repo's heading.
pub struct RepoCard {
    pub root: PathBuf,
    // A git repo (else a plain folder: no worktrees, no branch).
    pub in_git: bool,
    // Its own checkout, whose branch its heading shows against origin's.
    pub head: Option<PathBuf>,
    pub worktrees: Vec<RepoWorktree>,
    // Its own checkout's latest commits, newest first; `None` until read.
    pub commits: Option<Vec<git::Commit>>,
}

/// One of a repo's worktrees as its node lists it.
pub struct RepoWorktree {
    pub path: PathBuf,
    // Where its panels open: the repo's folder for its own checkout.
    pub dir: PathBuf,
    // Its branch (shortened for an agent's), else its folder's name.
    pub name: String,
    // The repo's own checkout.
    pub own: bool,
    // Offered "Remove worktree…", as in the sidebar (`Repo::removable`).
    pub removable: bool,
}

/// What an agent's node shows.
pub struct AgentCard {
    pub task: String,
    // Its name, worktree, stacked PRs and latest work summary.
    pub agent: task::TaskAgent,
    // "repo · branch".
    pub place: String,
    pub color: Option<u32>,
    pub live: Live,
    // Its todo list's current item, with how far the list is: "Adding tests (2/5 done)".
    pub todo: Option<String>,
    // Files dropped on its node (or its Claude's) since its last prompt.
    pub dropped: Vec<PathBuf>,
}

/// What a PR's node shows, and what its menu can do.
pub struct PrCard {
    pub repo: PathBuf,
    pub branch: String,
    // What it merges into, as last known; empty when not known.
    pub base: String,
    // As looked up.
    pub status: PrStatus,
    // Its number before it's looked up: as tracked, or as its stack part saved it.
    pub number: Option<u64>,
    pub url: String,
    // Where its branch is checked out.
    pub worktree: Option<PathBuf>,
    // The tracked row it's in (`Tracked::id`).
    pub row: Option<String>,
    // The tracked row's walkthrough is there.
    pub walkthrough: bool,
    // The key of its "Update from main" plan (`Plan::key`), with the branch it merges in.
    pub plan: Option<(String, String)>,
    // The task agent whose PR it is (its worktree).
    pub agent: Option<PathBuf>,
    // What the tracked row's agent is doing, with its worktree: on its top node only.
    pub live: Option<(PathBuf, Live)>,
    // Its tracked row's top PR (a single PR's own), where the row's stack-wide buttons, agent
    // and "Ask agent…" box are; true for a PR not tracked.
    pub top: bool,
    // A tracked stack's worktrees, bottom first (the branches checked out): Pull all's.
    pub stack_worktrees: Vec<PathBuf>,
    // Its tracked row's branches being checked out for its agent; for its walkthrough, or
    // that being generated; why it couldn't be, last.
    pub asking: bool,
    pub walk_checking_out: bool,
    pub generating: bool,
    pub refusal: Option<String>,
}

impl Workspace {
    pub fn canvas_mode(&self) -> bool {
        self.canvas.on
    }

    /// Turns canvas mode on (the canvas gets focus) or off (the active tab's panel does).
    pub fn toggle_canvas_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.canvas.on = !self.canvas.on;
        if self.canvas.on {
            self.canvas_view(window, cx);
            self.canvas_ensure_flows(cx);
            self.focus_canvas(window);
        } else {
            self.canvas.from = None;
            match self.active_panel.filter(|id| self.is_shown(*id)) {
                Some(id) => self.focus_panel_id(id, window, cx),
                None => self.focus(window),
            }
        }
        cx.notify();
    }

    /// The view drawing the canvas, made the first time it's needed.
    pub(super) fn canvas_view(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<CanvasView> {
        if let Some(view) = &self.canvas.view {
            return view.clone();
        }
        let workspace = cx.entity();
        let entities = (
            self.pr_statuses.clone(),
            self.diff_counts.clone(),
            self.stack_updates.clone(),
        );
        let view = cx.new(|cx| CanvasView::new(&workspace, entities, cx));
        cx.subscribe(&view, |this, _, event: &AnswerClaude, cx| {
            this.answer_claude(&event.0, &event.1, cx)
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &FocusAgent, window, cx| {
            this.focus_agent(&event.0, window, cx)
        })
        .detach();
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &OpenInWorktree, window, cx| {
                this.open_new_panel(event.1, event.0.clone(), window, cx)
            },
        )
        .detach();
        cx.subscribe_in(&view, window, |this, view, event: &OpenPr, window, cx| {
            this.show_pr(event, view.entity_id(), window, cx);
        })
        .detach();
        // A tracked PR's top node's "Generating walkthrough…" Stop.
        cx.subscribe(&view, |this, _, event: &StopWalkthrough, cx| {
            this.stop_walkthrough(&event.0, cx);
        })
        .detach();
        // A PR node's Create PR (…), run in place as the Task panel's.
        cx.subscribe(&view, |this, _, event: &RunPrAction, cx| {
            this.run_pr_action(&event.0, event.1, cx)
        })
        .detach();
        cx.subscribe_in(&view, window, |this, _, event: &RunFix, window, cx| {
            let fix = &event.fix;
            this.open_agent(fix.label, &fix.command, event.worktree.clone(), window, cx);
        })
        .detach();
        // A chain warning's "Ask agent to merge / rebase", as the Chain panel's.
        cx.subscribe_in(
            &view,
            window,
            |this, _, event: &chain_view::AskAgent, window, cx| {
                this.ask_agent(&event.worktree, event.prompt.clone(), window, cx);
            },
        )
        .detach();
        self.canvas.focus_handle = Some(view.focus_handle(cx));
        self.canvas.view = Some(view.clone());
        view
    }

    /// The view drawing the canvas, once made.
    pub fn canvas_view_made(&self) -> Option<&Entity<CanvasView>> {
        self.canvas.view.as_ref()
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas.canvas
    }

    /// Changes the canvas (moving nodes, panning, zooming), stopping the camera's move.
    pub fn update_canvas(&mut self, f: impl FnOnce(&mut Canvas), cx: &mut Context<Self>) {
        self.canvas.from = None;
        // A drag moves nodes where it puts them, not on from where they slid.
        self.canvas.slides.clear();
        f(&mut self.canvas.canvas);
        cx.notify();
    }

    /// The selected node clicked last: what ⌥= / ⌥− / ⌥0 size.
    pub fn canvas_selected(&self) -> Option<&Item> {
        self.canvas.canvas.selected.last()
    }

    /// All the selected nodes, each stack once (through any of its parts).
    pub fn canvas_selection(&self) -> &[Item] {
        &self.canvas.canvas.selected
    }

    /// Selects only `item` (nothing with `None`).
    pub fn canvas_select(&mut self, item: Option<Item>, cx: &mut Context<Self>) {
        self.canvas_set_selection(item.into_iter().collect(), cx);
    }

    /// Selects `items`, brought over the others.
    pub fn canvas_set_selection(&mut self, items: Vec<Item>, cx: &mut Context<Self>) {
        // A stack's PR nodes come over the others together.
        for member in self.canvas.canvas.groups_of(&items, false) {
            self.canvas.canvas.bring_to_front(&member);
        }
        if let Some(last) = items.last() {
            self.canvas_note_focus(last.clone());
        }
        self.canvas.canvas.selected = items;
        cx.notify();
    }

    /// Puts `item` last in the focus history: the node looked at, its task's flow focused.
    pub(super) fn canvas_note_focus(&mut self, item: Item) {
        let history = &mut self.canvas.history;
        history.retain(|other| *other != item);
        history.push(item);
        if history.len() > HISTORY {
            history.remove(0);
        }
    }

    /// Where the nodes `items` take off the canvas (with what hangs from them) were, when
    /// one of them is selected (or the active panel, nothing selected): the canvas then
    /// refocuses after them
    /// (`canvas_refocus`). `None` when they weren't the active ones.
    fn canvas_active_place(&self, items: &[Item]) -> Option<(f32, f32)> {
        let canvas = &self.canvas.canvas;
        let gone: Vec<Item> = items.iter().flat_map(|item| canvas.family(item)).collect();
        // The active panel counts while nothing is selected: another node selected since is
        // the one looked at.
        let active = (self.active_panel)
            .filter(|_| canvas.selected.is_empty())
            .map(|id| Item::Panel { id });
        let was_active =
            (canvas.selected.iter().chain(active.as_ref())).any(|item| gone.contains(item));
        let rect = canvas.bounds_of(&gone).filter(|_| was_active)?;
        Some(rect.center())
    }

    /// After the active node left the canvas from `place` (`canvas_active_place`): focuses
    /// the node focused before it that's still there (a panel gets the keys too), else the
    /// one nearest where it was. Otherwise (or with nothing left) only the canvas takes focus.
    fn canvas_refocus(
        &mut self,
        place: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(place) = place else {
            self.focus_canvas(window);
            return;
        };
        let canvas = &self.canvas.canvas;
        self.canvas.history.retain(|item| canvas.contains(item));
        let next = (self.canvas.history.last().cloned())
            .or_else(|| canvas.nearest(place).map(|node| node.item.clone()));
        match next {
            Some(Item::Panel { id }) if self.panel(id).is_some() => {
                self.focus_panel_id(id, window, cx)
            }
            Some(item) => {
                self.canvas_focus(&item, cx);
                self.focus_canvas(window);
            }
            None => self.focus_canvas(window),
        }
        cx.notify();
    }

    /// ⌘A: selects every node drawn on the canvas.
    pub fn canvas_select_all(&mut self, cx: &mut Context<Self>) {
        let items = (self.canvas.canvas.nodes.iter())
            .map(|node| node.item.clone())
            .filter(|item| self.canvas_item_exists(item))
            .collect();
        self.canvas_set_selection(items, cx);
    }

    /// What's related to `item`'s node (`Canvas::related`), with the same thing's parts it
    /// doesn't hang from: a task's agents, an agent's task, panels in its worktree and its PRs,
    /// a PR's agent, a repo's worktrees' agents and panels.
    pub fn canvas_related(&self, item: &Item) -> Vec<Item> {
        let agents =
            (self.tasks.iter()).flat_map(|task| task.agents.iter().map(move |a| (task, a)));
        // Agents whose parts are linked, and folders whose panels are.
        let mut linked = Vec::new();
        let (mut worktrees, mut dirs): (Vec<&task::TaskAgent>, Vec<PathBuf>) = (vec![], vec![]);
        match item {
            Item::Task { id } => {
                worktrees = agents
                    .filter(|(task, _)| task.id == *id)
                    .map(|(_, a)| a)
                    .collect();
            }
            // Its task, and its agents.
            Item::Lead { task: id } => {
                linked.push(Item::Task { id: id.clone() });
                worktrees = agents
                    .filter(|(task, _)| task.id == *id)
                    .map(|(_, a)| a)
                    .collect();
            }
            Item::Agent { worktree } => {
                for (task, agent) in agents.filter(|(_, a)| a.worktree == *worktree) {
                    linked.push(Item::Task {
                        id: task.id.clone(),
                    });
                    worktrees.push(agent);
                }
            }
            Item::Pr { repo, branch } => {
                worktrees = (agents.map(|(_, a)| a))
                    .filter(|a| a.repo == *repo && a.pr_branches().contains(branch))
                    .collect();
            }
            Item::Repo { path } => {
                let card = self.canvas_repo(path);
                dirs = (card.iter().flat_map(|card| &card.worktrees))
                    .map(|wt| wt.dir.clone())
                    .collect();
                worktrees = (agents.map(|(_, a)| a))
                    .filter(|a| dirs.contains(&a.worktree))
                    .collect();
            }
            Item::Panel { .. } => {}
        }
        for agent in worktrees {
            linked.push(Item::Agent {
                worktree: agent.worktree.clone(),
            });
            dirs.push(agent.worktree.clone());
            linked.extend(agent.pr_branches().into_iter().map(|branch| Item::Pr {
                repo: agent.repo.clone(),
                branch,
            }));
        }
        linked.extend(
            (self.panels.iter())
                .filter(|panel| dirs.contains(&panel.dir))
                .map(|panel| Item::Panel { id: panel.id }),
        );
        let canvas = &self.canvas.canvas;
        (canvas.related(item, &linked).into_iter())
            .filter(|item| self.canvas_item_exists(item))
            .collect()
    }

    /// Select related: `item` and what's related to it (`canvas_related`) instead of the
    /// selection.
    pub fn canvas_select_related(&mut self, item: &Item, cx: &mut Context<Self>) {
        let items = self.canvas_related(item);
        self.canvas_set_selection(items, cx);
    }

    /// ⌘-click: adds `item` to the selection, or takes it (its whole stack) out.
    pub fn canvas_toggle_select(&mut self, item: Item, cx: &mut Context<Self>) {
        let group = self.canvas.canvas.group(&item);
        let mut items = self.canvas.canvas.selected.clone();
        if items.iter().any(|selected| group.contains(selected)) {
            items.retain(|selected| !group.contains(selected));
        } else {
            items.push(item);
        }
        self.canvas_set_selection(items, cx);
    }

    /// Takes the selected nodes off the canvas, as each one's Remove / Hide does (a panel
    /// stays open, hidden), and clears the selection: the group menu's Remove.
    pub fn canvas_remove_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.canvas_active_place(&self.canvas.canvas.selected.clone());
        for item in std::mem::take(&mut self.canvas.canvas.selected) {
            match item {
                Item::Panel { id } => {
                    self.take_off_canvas(id);
                    if self.active_panel == Some(id) {
                        self.active_panel = None;
                    }
                }
                item => self.canvas.canvas.remove(&item),
            }
        }
        self.canvas_refocus(place, window, cx);
        cx.notify();
    }

    /// Where the view keeps the canvas' bounds in the window, for focusing and fitting.
    pub fn canvas_bounds(&self) -> Rc<Cell<Bounds<Pixels>>> {
        self.canvas.bounds.clone()
    }

    pub(super) fn canvas_viewport(&self) -> (f32, f32) {
        let size = self.canvas.bounds.get().size;
        (size.width.into(), size.height.into())
    }

    /// The camera as drawn now: on its way to `canvas().camera` while it moves.
    pub fn canvas_camera(&self) -> Camera {
        let to = self.canvas.canvas.camera;
        match self.canvas.from {
            Some((from, start)) => {
                let t = start.elapsed().as_secs_f32() / CAMERA_ANIMATION.as_secs_f32();
                from.eased_to(&to, t)
            }
            None => to,
        }
    }

    /// Whether Follow is on.
    pub fn canvas_following(&self) -> bool {
        !self.canvas.follow_off
    }

    /// The zoom bar's Follow toggle: turned on, the camera goes to the focused task's step
    /// right away.
    pub fn canvas_toggle_follow(&mut self, cx: &mut Context<Self>) {
        self.canvas.follow_off = !self.canvas.follow_off;
        if !self.canvas.follow_off {
            // Its task stays noted, so the next `canvas_follow` moves the camera.
            if let Some(step) = self.canvas.followed.as_mut() {
                step.active.clear();
            }
        }
        cx.notify();
    }

    pub fn canvas_moving(&self) -> bool {
        self.canvas
            .from
            .is_some_and(|(_, start)| start.elapsed() < CAMERA_ANIMATION)
    }

    /// Moves the camera to `to`, animated.
    pub(super) fn move_camera(&mut self, to: Camera, cx: &mut Context<Self>) {
        let from = self.canvas_camera();
        // Tests see where it ends up right away: the move goes by real time.
        if !crate::IN_TESTS {
            self.canvas.from = Some((from, Instant::now()));
        }
        self.canvas.canvas.camera = to;
        cx.notify();
    }

    /// Centers `item`'s node and zooms in on it, selected: a panel at 100% (where its content
    /// is drawn as everywhere else), a task or agent fitted with what was opened from it.
    pub fn canvas_focus(&mut self, item: &Item, cx: &mut Context<Self>) {
        if !self.canvas.canvas.contains(item) {
            return;
        }
        self.canvas_select(Some(item.clone()), cx);
        // Centered in a 0×0 view, the node would end up at the view's top left.
        let (w, h) = self.canvas_viewport();
        if w <= 0. || h <= 0. {
            self.canvas.focus_pending = Some(item.clone());
            return;
        }
        if let Some(to) = self.focus_camera(item) {
            self.move_camera(to, cx);
        }
    }

    /// Fits task `task`'s area (its flow's frame) in view, its task node selected: a
    /// double-click on the frame's label.
    pub fn canvas_focus_frame(&mut self, task: &str, cx: &mut Context<Self>) {
        let Some(frame) = self.canvas.canvas.frame(task) else {
            return;
        };
        self.canvas_select(Some(Item::Task { id: task.into() }), cx);
        let to = Camera::fit(frame, self.canvas_viewport(), FIT_PAD, GROUP_MAX_ZOOM);
        self.move_camera(to, cx);
    }

    /// The camera looking at `item`'s node as `canvas_focus` does.
    fn focus_camera(&self, item: &Item) -> Option<Camera> {
        let canvas = &self.canvas.canvas;
        let node = canvas.node(item)?;
        let viewport = self.canvas_viewport();
        Some(match item {
            Item::Panel { .. } => Camera::centered(node.rect(), viewport, 1.),
            _ => {
                let group = canvas.family(item);
                let rect = canvas.bounds_of(&group).unwrap_or(node.rect());
                Camera::fit(rect, viewport, FIT_PAD, GROUP_MAX_ZOOM)
            }
        })
    }

    /// Whether a node waits for the canvas' first drawing to be focused.
    pub fn canvas_focus_pending(&self) -> bool {
        self.canvas.focus_pending.is_some()
    }

    /// The canvas was drawn with its size: the camera jumps to the node focused before then.
    pub fn canvas_drawn(&mut self, cx: &mut Context<Self>) {
        let (w, h) = self.canvas_viewport();
        if w <= 0. || h <= 0. {
            return;
        }
        let Some(item) = self.canvas.focus_pending.take() else {
            return;
        };
        // No animation: nothing was looked at before.
        if let Some(to) = self.focus_camera(&item) {
            self.canvas.from = None;
            self.canvas.canvas.camera = to;
            cx.notify();
        }
    }

    /// Fits every node in view (F).
    pub fn canvas_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(rect) = self.canvas.canvas.bounds() {
            let to = Camera::fit(rect, self.canvas_viewport(), FIT_PAD, FIT_MAX_ZOOM);
            self.move_camera(to, cx);
        }
    }

    /// Compact selection: the selected nodes at their kind's size, packed close together
    /// from where the selection's top left was, related ones together, task areas stacked in
    /// the task list's order (`Canvas::compact`), then framed.
    pub fn canvas_compact_selection(&mut self, cx: &mut Context<Self>) {
        let items = self.canvas.canvas.selected.clone();
        let related: Vec<Vec<Item>> = items.iter().map(|item| self.canvas_related(item)).collect();
        let order = self.canvas_task_order(cx);
        self.update_canvas(|canvas| canvas.compact(&items, &related, &order), cx);
        self.canvas_fit_selection(cx);
    }

    /// Compact all (the zoom bar's button): every node compacted as Compact selection does,
    /// without selecting them, then everything framed.
    pub fn canvas_compact_all(&mut self, cx: &mut Context<Self>) {
        let items: Vec<Item> = (self.canvas.canvas.nodes.iter())
            .map(|node| node.item.clone())
            .collect();
        let related: Vec<Vec<Item>> = items.iter().map(|item| self.canvas_related(item)).collect();
        let order = self.canvas_task_order(cx);
        self.update_canvas(|canvas| canvas.compact(&items, &related, &order), cx);
        self.canvas_fit(cx);
    }

    /// The tasks with a flow in the task list's order (`canvas_task_rows`): the order Compact
    /// stacks their areas in.
    fn canvas_task_order(&self, cx: &App) -> Vec<String> {
        (self.canvas_task_rows(cx).into_iter())
            .map(|row| row.id)
            .collect()
    }

    /// Frames the selected nodes (the selection bar's Fit to selection).
    pub fn canvas_fit_selection(&mut self, cx: &mut Context<Self>) {
        let items = self
            .canvas
            .canvas
            .groups_of(&self.canvas.canvas.selected, false);
        if let Some(rect) = self.canvas.canvas.bounds_of(&items) {
            let to = Camera::fit(rect, self.canvas_viewport(), FIT_PAD, FIT_MAX_ZOOM);
            self.move_camera(to, cx);
        }
    }

    /// Align / Distribute the selection's groups (`Canvas::arrange`), by their heights as
    /// drawn (`drawn_h`, the view's).
    pub fn canvas_arrange_selection(
        &mut self,
        how: Arrange,
        drawn_h: &HashMap<Item, f32>,
        cx: &mut Context<Self>,
    ) {
        let items = self.canvas.canvas.selected.clone();
        self.update_canvas(|canvas| canvas.arrange(&items, how, drawn_h), cx);
    }

    /// The selected task nodes whose agents aren't all on the canvas: what the selection's
    /// Show agents shows.
    pub fn canvas_selected_tasks_to_show(&self) -> Vec<String> {
        let canvas = &self.canvas.canvas;
        (canvas.groups_of(&canvas.selected, false).iter())
            .filter_map(|item| match item {
                Item::Task { id } => Some(id),
                _ => None,
            })
            .filter(|id| {
                (self.tasks.iter().find(|task| task.id == **id)).is_some_and(|task| {
                    (task.agents.iter()).any(|agent| {
                        !canvas.contains(&Item::Agent {
                            worktree: agent.worktree.clone(),
                        })
                    })
                })
            })
            .cloned()
            .collect()
    }

    /// The selection's Show agents: each selected task node's agents next to it, as its own
    /// node's Show agents does.
    pub fn canvas_show_selected_agents(&mut self, cx: &mut Context<Self>) {
        for id in self.canvas_selected_tasks_to_show() {
            self.canvas_show_agents(&id, true, cx);
        }
    }

    /// Zooms to `zoom` around the canvas' center (the zoom buttons, 0).
    pub fn canvas_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let (w, h) = self.canvas_viewport();
        let camera = self.canvas_camera().zoomed_at((w / 2., h / 2.), zoom);
        self.update_canvas(|canvas| canvas.camera = camera, cx);
    }

    /// Zooms by `factor` from the zoom drawn now (the zoom buttons, + / −, ⌘= / ⌘−): read here,
    /// not when the buttons were drawn, so quick clicks each zoom further.
    pub fn canvas_zoom_by(&mut self, factor: f32, cx: &mut Context<Self>) {
        let zoom = self.canvas_camera().zoom * factor;
        self.canvas_zoom(zoom, cx);
    }

    /// Puts task `id` on the canvas at `at` (world; else in the middle of the view), selected
    /// and in view, or, when it's there already, focuses it.
    pub fn canvas_add_task(&mut self, id: &str, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let item = Item::Task { id: id.to_string() };
        if !self.canvas.canvas.contains(&item) {
            let center = self.canvas_center();
            self.canvas.canvas.add(item.clone(), None, at, center);
            self.canvas_lay_out(std::slice::from_ref(&item), cx);
            self.canvas_ensure_flows(cx);
            if at.is_some() {
                self.canvas_reveal(&item, cx);
                return;
            }
        }
        self.canvas_focus(&item, cx);
    }

    /// New task's form (view `view`) made task `id` in canvas mode: its panel closes and the
    /// task's node takes the form's node's place (else goes in the middle of the view),
    /// selected, so the task goes on from its node; its panel opens from the node's menu.
    pub(super) fn canvas_form_made(
        &mut self,
        view: EntityId,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(panel) = (self.panels.iter())
            .find(|panel| panel.view.entity_id() == view)
            .map(|panel| panel.id)
        else {
            return;
        };
        let at = (self.canvas.canvas.node(&Item::Panel { id: panel })).map(|node| (node.x, node.y));
        self.remove_panel(panel, window, cx);
        self.canvas_add_task(id, at, cx);
    }

    /// Selects `item`'s node, just put where the canvas menu was, and moves the camera just
    /// enough to show all of it (with its stack) when it isn't in view.
    fn canvas_reveal(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.canvas_select(Some(item.clone()), cx);
        let viewport = self.canvas_viewport();
        if viewport.0 <= 0. || viewport.1 <= 0. {
            return;
        }
        let canvas = &self.canvas.canvas;
        let Some(rect) = canvas.bounds_of(&canvas.group(item)) else {
            return;
        };
        let to = self.canvas_camera().revealing(rect, viewport, FIT_PAD);
        if to != self.canvas.canvas.camera {
            self.move_camera(to, cx);
        }
    }

    /// Puts tracked row `id`'s PRs on the canvas, a stack's as a column (bottom part lowest), at
    /// `at` (world: the bottom part's top left; else in the middle of the view), selected and
    /// in view, or, when it's there already, focuses it.
    pub fn canvas_add_tracked(&mut self, id: &str, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let Some(row) = self.tracked_prs.iter().find(|row| row.id() == id) else {
            return;
        };
        let items: Vec<Item> = (row.prs.iter())
            .map(|pr| Item::Pr {
                repo: pr.local.clone(),
                branch: pr.branch.clone(),
            })
            .collect();
        let Some(bottom) = items.first().cloned() else {
            return;
        };
        let fresh = !self.canvas.canvas.contains(&bottom);
        if fresh {
            // The whole column centered in the view.
            let (mid_x, mid_y) = self.canvas_center();
            let (w, h) = bottom.size();
            let n = items.len() as f32;
            let column = n * h + (n - 1.) * canvas::STACK_GAP_Y;
            let place = at.unwrap_or((mid_x - w / 2., mid_y + column / 2. - h));
            (self.canvas.canvas).add(bottom.clone(), None, Some(place), (mid_x, mid_y));
        }
        self.canvas.canvas.stack_up(&items);
        self.canvas_lay_out(std::slice::from_ref(&bottom), cx);
        if fresh && at.is_some() {
            self.canvas_reveal(&bottom, cx);
            return;
        }
        self.canvas_focus(&bottom, cx);
    }

    /// "View chain" in canvas mode: the tasks of the chain task `id` is in as task nodes in
    /// their grid, dependencies on top and a column per branch (`Canvas::add_chain`; those
    /// there already stay where they are), fitted in view.
    pub fn canvas_view_chain(&mut self, id: &str, cx: &mut Context<Self>) {
        let ids = task::linked_chain(id, &self.tasks);
        if ids.is_empty() {
            return;
        }
        let center = self.canvas_center();
        let deps = self.canvas_dependencies();
        let items: Vec<Item> = (ids.iter())
            .map(|id| Item::Task { id: id.clone() })
            .collect();
        let fresh: Vec<Item> = (items.iter())
            .filter(|item| !self.canvas.canvas.contains(item))
            .cloned()
            .collect();
        self.canvas.canvas.add_chain(&ids, &deps, center);
        // Its started tasks get their flows (with their ports, `canvas_sync_ports`); the ones
        // just put there then go in the grid again by their frames, so the chain stays a
        // chain and the fit takes the frames in.
        self.canvas_sync_ports(cx);
        self.canvas.canvas.place_chain(&ids, &deps, &fresh, center);
        self.canvas_lay_out(&fresh, cx);
        let canvas = &self.canvas.canvas;
        let frames: Vec<Rect> = ids.iter().filter_map(|id| canvas.frame(id)).collect();
        if let Some(rect) = canvas::bounds(canvas.bounds_of(&items).into_iter().chain(frames)) {
            let to = Camera::fit(rect, self.canvas_viewport(), FIT_PAD, FIT_MAX_ZOOM);
            self.move_camera(to, cx);
        }
        cx.notify();
    }

    /// "Finish chain…" in canvas mode: the chain task `id` is in as its task nodes
    /// (`canvas_view_chain`), compacted and laid out again as its grid
    /// (`Canvas::compact_chain`); its top node, for its confirm to go next to.
    pub fn canvas_lay_out_chain(&mut self, id: &str, cx: &mut Context<Self>) -> Option<Item> {
        self.canvas_view_chain(id, cx);
        let ids = task::linked_chain(id, &self.tasks);
        let deps = self.canvas_dependencies();
        self.update_canvas(|canvas| canvas.compact_chain(&ids, &deps), cx);
        self.canvas_lay_out(&[], cx);
        (ids.into_iter().next()).map(|id| Item::Task { id })
    }

    /// Puts the tracked rows of PRs `hits` (picked by the canvas menu's "Add from GitHub") on
    /// the canvas from world point `at` down, one under the other.
    pub fn canvas_add_picked(
        &mut self,
        hits: &[crate::github::PrHit],
        (x, mut y): (f32, f32),
        cx: &mut Context<Self>,
    ) {
        let mut ids: Vec<String> = Vec::new();
        for hit in hits {
            let row = crate::tracked_prs::find(&self.tracked_prs, &hit.local, &hit.head_ref_name);
            let id = row.map(|ix| self.tracked_prs[ix].id());
            if let Some(id) = id.filter(|id| !ids.contains(id)) {
                ids.push(id);
            }
        }
        for id in ids {
            self.canvas_add_tracked(&id, Some((x, y)), cx);
            // Its bottom node is where it was put, the parts above it.
            let bottom = (self.tracked_prs.iter().find(|row| row.id() == id))
                .and_then(|row| row.prs.first())
                .map(|pr| Item::Pr {
                    repo: pr.local.clone(),
                    branch: pr.branch.clone(),
                });
            let h = (bottom.and_then(|item| self.canvas.canvas.node(&item)))
                .map_or(0., |node| node.rect().h);
            y += h + canvas::COMPACT_GAP;
        }
    }

    /// The agent in `worktree` as the Chain panel's line shows it: what its PRs are stacked on
    /// and the chain of PRs below; for its node's and its PRs' nodes' PR menu rows
    /// (`chain_view::pr_rows`).
    pub fn canvas_chain_agent(&self, worktree: &Path, cx: &App) -> Option<ChainAgent> {
        let (task, agent) = (self.tasks.iter().filter(|task| !task.done)).find_map(|task| {
            let agent = task
                .agents
                .iter()
                .find(|agent| agent.worktree == worktree)?;
            Some((task, agent))
        })?;
        let ix = task.agents.iter().position(|a| a.worktree == worktree)?;
        let live = self.agents_live(task).into_iter().nth(ix)?;
        Some(ChainAgent {
            agent: agent.clone(),
            live,
            color: self.color_of_worktree(worktree, cx),
            on: self.stacked_on(worktree),
            chain: self.pr_chain_of(worktree),
        })
    }

    /// Every dependency between the workspace's tasks: (dependency's id, dependent's id), for
    /// the edges between their nodes.
    pub fn canvas_dependencies(&self) -> Vec<(String, String)> {
        (self.tasks.iter())
            .flat_map(|task| (task.depends_on.iter()).map(|dep| (dep.clone(), task.id.clone())))
            .collect()
    }

    /// Every unfinished task's agent stacked on a dependency agent's branch: (that agent's
    /// worktree, its own), for the edges between their nodes.
    pub fn canvas_agent_dependencies(&self) -> Vec<(PathBuf, PathBuf)> {
        (self.tasks.iter())
            .filter(|task| !task.done)
            .flat_map(|task| &task.agents)
            .filter_map(|agent| {
                let dep = task::base_agent(&self.tasks, agent)?;
                Some((dep.worktree.clone(), agent.worktree.clone()))
            })
            .collect()
    }

    /// The agents of the unfinished tasks on the canvas (their node, a dependency's, an
    /// agent's or its PR's) whose branch is stacked on a dependency's, with their task's id:
    /// what the warnings on the dependency edges or nodes and their menus' rows are about.
    pub fn canvas_stacked(&self, cx: &App) -> Vec<(String, ChainAgent)> {
        let canvas = &self.canvas.canvas;
        let task_on = |id: &String| canvas.contains(&Item::Task { id: id.clone() });
        (self.tasks.iter())
            .filter(|task| !task.done)
            .filter(|task| {
                // A dependency's node alone there shows its warning too.
                task_on(&task.id)
                    || task.depends_on.iter().any(task_on)
                    || task.agents.iter().any(|agent| {
                        canvas.contains(&Item::Agent {
                            worktree: agent.worktree.clone(),
                        }) || (agent.pr_branches().into_iter()).any(|branch| {
                            canvas.contains(&Item::Pr {
                                repo: agent.repo.clone(),
                                branch,
                            })
                        })
                    })
            })
            .flat_map(|task| {
                (task.agents.iter().zip(self.agents_live(task))).filter_map(|(agent, live)| {
                    let on = self.stacked_on(&agent.worktree)?;
                    let agent = ChainAgent {
                        agent: agent.clone(),
                        live,
                        color: self.color_of_worktree(&agent.worktree, cx),
                        on: Some(on),
                        chain: self.pr_chain_of(&agent.worktree),
                    };
                    Some((task.id.clone(), agent))
                })
            })
            .collect()
    }

    /// Opens task `id`: in canvas mode its node, next to node `from` when that's on the canvas
    /// (else in the middle of the view), or focused when it's there; else its Task panel.
    pub fn show_task(
        &mut self,
        id: &str,
        from: Option<Item>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.canvas.on {
            self.open_task(id, window, cx);
            return;
        }
        let item = Item::Task { id: id.to_string() };
        if let Some(from) = from.filter(|from| self.canvas.canvas.contains(from)) {
            self.canvas.canvas.add_next_to(item.clone(), from);
            self.canvas_lay_out(&[item], cx);
            self.canvas_ensure_flows(cx);
        }
        self.canvas_add_task(id, None, cx);
    }

    /// Opens what a PR badge or button in view `view` asks for (`OpenPr`): in canvas mode the
    /// PR's node, next to the node the click came from; else (or with no node for it) its
    /// worktree's PR panel.
    pub(super) fn show_pr(
        &mut self,
        event: &OpenPr,
        view: EntityId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.canvas.on {
            let from = self.canvas_opener(view, Some(&event.worktree));
            let branch = event.branch.as_deref();
            if self.canvas_open_pr(&event.worktree, branch, from, cx) {
                return;
            }
        }
        self.open_pr(event.worktree.clone(), window, cx);
    }

    /// The node a click in view `view` came from: the node of the panel showing it, else (the
    /// canvas' own nodes) `dir`'s agent, task or repo node.
    pub(super) fn canvas_opener(&self, view: EntityId, dir: Option<&Path>) -> Option<Item> {
        let panel = (self.panels.iter())
            .find(|panel| panel.view.entity_id() == view)
            .map(|panel| Item::Panel { id: panel.id })
            .filter(|item| self.canvas.canvas.contains(item));
        panel.or_else(|| self.canvas_parent(dir?))
    }

    /// Puts the node of `branch`'s PR (else `worktree`'s branch's) on the canvas next to node
    /// `from`, with the rest of its stack, and focuses it: a task agent's (with "No PR yet"
    /// until it has one), else a tracked row's. `false` when it has no node.
    pub fn canvas_open_pr(
        &mut self,
        worktree: &Path,
        branch: Option<&str>,
        from: Option<Item>,
        cx: &mut Context<Self>,
    ) -> bool {
        let agent = (self.tasks.iter().filter(|task| !task.done))
            .flat_map(|task| &task.agents)
            .find(|agent| agent.worktree == worktree)
            .map(|agent| (agent.repo.clone(), agent.pr_branches()));
        if let Some((repo, branches)) = agent {
            let branch = branch.map(str::to_string).or(branches.first().cloned());
            if let Some(branch) = branch.filter(|branch| branches.contains(branch)) {
                let item = Item::Pr { repo, branch };
                if !self.canvas.canvas.contains(&item) {
                    self.canvas_show_agent_prs(worktree, from, cx);
                }
                self.canvas_focus(&item, cx);
                return true;
            }
        }
        let Some(repo) = self.repo_of(worktree) else {
            return false;
        };
        let branch = branch.map(str::to_string).or_else(|| {
            (repo.worktrees().iter())
                .find(|known| known.path == worktree)
                .and_then(|known| known.branch.clone())
        });
        let (repo, Some(branch)) = (repo.root().to_path_buf(), branch) else {
            return false;
        };
        let Some(row) = self.tracked_prs.iter().find(|row| row.has(&repo, &branch)) else {
            return false;
        };
        let (id, bottom) = (
            row.id(),
            row.prs.first().map(|pr| Item::Pr {
                repo: pr.local.clone(),
                branch: pr.branch.clone(),
            }),
        );
        if let (Some(from), Some(bottom)) = (from, bottom) {
            // Its column starts next to `from`; `canvas_add_tracked` stacks the rest on it.
            self.canvas.canvas.add_next_to(bottom, from);
        }
        // `canvas_add_tracked` lays them out.
        self.canvas_add_tracked(&id, None, cx);
        self.canvas_focus(&Item::Pr { repo, branch }, cx);
        true
    }

    /// Puts the PRs of the task agent in `worktree` on the canvas hanging from node `from` (its
    /// node, or its task's; else in the middle of the view): its PR, or its split stack's parts
    /// as a column; focused.
    pub fn canvas_show_agent_prs(
        &mut self,
        worktree: &Path,
        from: Option<Item>,
        cx: &mut Context<Self>,
    ) {
        let Some(agent) = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| agent.worktree == worktree)
        else {
            return;
        };
        let branches = agent.pr_branches();
        let items: Vec<Item> = (branches.iter())
            .map(|branch| Item::Pr {
                repo: agent.repo.clone(),
                branch: branch.clone(),
            })
            .collect();
        let Some(bottom) = items.first().cloned() else {
            return;
        };
        let item = Item::Agent {
            worktree: worktree.to_path_buf(),
        };
        let flow = (self.canvas.canvas.flow_of(&item))
            .filter(|_| self.canvas.canvas.contains(&item))
            .map(str::to_string);
        match (flow, from.filter(|from| self.canvas.canvas.contains(from))) {
            // In its agent's flow, right of it: laid out with it.
            (Some(task), _) => {
                self.canvas.canvas.join_flow(&task, bottom.clone(), item);
                self.canvas.canvas.stack_up(&items);
                for part in &items {
                    self.canvas
                        .canvas
                        .join_flow(&task, part.clone(), bottom.clone());
                }
            }
            (None, Some(from)) => {
                self.canvas.canvas.add_next_to(bottom.clone(), from);
            }
            (None, None) => {
                let center = self.canvas_center();
                self.canvas.canvas.add(bottom.clone(), None, None, center);
            }
        }
        self.canvas.canvas.stack_up(&items);
        self.canvas_lay_out(std::slice::from_ref(&bottom), cx);
        // Its parts' PRs looked up, as its Task panel's badges are.
        self.pr_statuses.update(cx, |statuses, cx| {
            statuses.ensure(worktree, cx);
            for branch in &branches {
                statuses.ensure_branch(worktree, branch, cx);
            }
        });
        self.canvas_focus(&bottom, cx);
    }

    /// Whether the task agent in `worktree` has a PR to show as a node: its own, or a part of
    /// its split stack's.
    pub fn canvas_agent_has_pr(&self, worktree: &Path, cx: &App) -> bool {
        let Some(agent) = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| agent.worktree == worktree)
        else {
            return false;
        };
        let statuses = self.pr_statuses.read(cx);
        match &agent.stack {
            Some(stack) => (stack.built().parts.iter()).any(|part| {
                part.pr.is_some()
                    || matches!(statuses.get_branch(worktree, &part.branch), PrStatus::Pr(_))
            }),
            None => matches!(statuses.get(worktree), PrStatus::Pr(_)),
        }
    }

    /// The task agent (not finished) whose PR (or a stack part's) `branch` of the repo in `repo`
    /// is.
    fn pr_agent(&self, repo: &Path, branch: &str) -> Option<&task::TaskAgent> {
        (self.tasks.iter().filter(|task| !task.done))
            .flat_map(|task| &task.agents)
            .find(|agent| agent.repo == repo && agent.pr_branches().iter().any(|b| b == branch))
    }

    /// What the node of `branch`'s PR, of the repo in `repo`, shows: from its tracked row, else
    /// its task agent's branch or stack.
    pub fn canvas_pr(&self, repo: &Path, branch: &str, cx: &App) -> Option<PrCard> {
        let row = (self.tracked_prs.iter()).find(|row| row.has(repo, branch));
        let tracked = row.and_then(|row| {
            let ix = (row.prs.iter()).position(|pr| pr.local == repo && pr.branch == branch)?;
            Some((row, ix, &row.prs[ix]))
        });
        let agent = self.pr_agent(repo, branch);
        if tracked.is_none() && agent.is_none() {
            return None;
        }
        let statuses = self.pr_statuses.read(cx);
        // A split agent's parts by their branch in its worktree, an unsplit one's own by the
        // worktree.
        let parts = agent
            .and_then(|agent| agent.stack.as_ref())
            .map(|stack| stack.built());
        let part_ix = (parts.as_ref())
            .and_then(|stack| stack.parts.iter().position(|part| part.branch == branch));
        let part = part_ix.and_then(|ix| Some(&parts.as_ref()?.parts[ix]));
        let candidates = [
            tracked.map(|(_, _, pr)| self.tracked_status(pr, cx)),
            agent.map(|agent| match &agent.stack {
                Some(_) => statuses.get_branch(&agent.worktree, branch),
                None => statuses.get(&agent.worktree),
            }),
        ];
        let status = (candidates.iter().flatten())
            .find(|status| matches!(status, PrStatus::Pr(_)))
            .or_else(|| candidates.iter().flatten().find(|s| **s == PrStatus::NoPr))
            .cloned()
            .unwrap_or(PrStatus::Unknown);
        let found = match &status {
            PrStatus::Pr(pr) => Some(pr),
            _ => None,
        };
        let base = match (found, tracked, &parts, part_ix) {
            (Some(pr), ..) => pr.base_ref_name.clone(),
            (None, Some((row, ix, _)), ..) => row.base_of(ix).to_string(),
            (None, None, Some(stack), Some(ix)) => match ix.checked_sub(1) {
                Some(below) => stack.parts[below].branch.clone(),
                None => stack.base.clone(),
            },
            _ => String::new(),
        };
        let number = (found.map(|pr| pr.number))
            .or(tracked.map(|(_, _, pr)| pr.number))
            .or(part.and_then(|part| part.pr));
        let url = (found.map(|pr| pr.url.clone()))
            .or(tracked.map(|(_, _, pr)| pr.url.clone()))
            .or(part.map(|part| part.url.clone()))
            .unwrap_or_default();
        let worktree = (self.repos.iter())
            .find(|known| known.root() == repo)
            .and_then(|known| {
                (known.worktrees().iter())
                    .find(|worktree| worktree.branch.as_deref() == Some(branch))
                    .map(|worktree| worktree.path.clone())
            });
        let plan = match (row, agent) {
            (Some(row), _) => self.tracked_plan(row, cx),
            (None, Some(agent)) => (self.stack_updates.read(cx).plan_of(&agent.worktree)).cloned(),
            _ => None,
        };
        let plan = plan.map(|plan| {
            let base = self.stack_updates.read(cx).base_name(&plan);
            (plan.key(), base)
        });
        let id = row.map(|row| row.id());
        let top = match tracked {
            Some((row, ix, _)) => ix + 1 == row.prs.len(),
            None => true,
        };
        Some(PrCard {
            repo: repo.to_path_buf(),
            branch: branch.to_string(),
            base,
            status,
            number,
            url,
            worktree,
            walkthrough: row.is_some_and(|row| row.walkthrough.is_some()),
            plan,
            agent: agent.map(|agent| agent.worktree.clone()),
            live: row.filter(|_| top).and_then(|row| self.tracked_live(row)),
            top,
            stack_worktrees: match row {
                Some(row) if row.is_stack() => (row.prs.iter())
                    .filter_map(|pr| self.tracked_worktree(pr))
                    .collect(),
                _ => Vec::new(),
            },
            asking: id.as_deref().is_some_and(|id| self.tracked_asking(id)),
            walk_checking_out: (id.as_deref())
                .is_some_and(|id| self.tracked_walkthrough_checking_out(id)),
            generating: (id.clone())
                .is_some_and(|id| self.walkthrough_generating(&Subject::Tracked(id))),
            refusal: (id.as_deref())
                .and_then(|id| self.tracked_refusal(id))
                .map(str::to_string),
            row: id,
        })
    }

    /// Opens tracked row `id`'s overview (`TrackedPrView`) next to PR node `from`: its PR
    /// node's "Open in panel".
    pub fn canvas_open_tracked(
        &mut self,
        id: &str,
        from: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.canvas_open_from(from, |ws| {
            ws.open_tracked_view(id, window, cx);
        });
    }

    /// Opens tracked row `id`'s walkthrough next to PR node `from`, or has one generated.
    pub fn canvas_tracked_walkthrough(
        &mut self,
        id: &str,
        from: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subject = Subject::Tracked(id.to_string());
        let shown =
            (self.tracked_prs.iter()).any(|row| row.id() == id && row.walkthrough.is_some());
        self.canvas_open_from(from, |ws| match shown {
            true => {
                ws.open_walkthrough(&subject, window, cx);
            }
            false => ws.generate_walkthrough(&subject, window, cx),
        });
    }

    /// Puts the node of the repo added as `path` on the canvas at `at` (world; else in the
    /// middle of the view), selected and in view, or, when it's there already, focuses it.
    pub fn canvas_add_repo(&mut self, path: &Path, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let item = Item::Repo {
            path: path.to_path_buf(),
        };
        if !self.canvas.canvas.contains(&item) {
            let center = self.canvas_center();
            self.canvas.canvas.add(item.clone(), None, at, center);
            self.canvas_lay_out(std::slice::from_ref(&item), cx);
            if at.is_some() {
                self.canvas_reveal(&item, cx);
                return;
            }
        }
        self.canvas_focus(&item, cx);
    }

    /// What the node of the repo added as `path` shows.
    pub fn canvas_repo(&self, path: &Path) -> Option<RepoCard> {
        let repo = self.repos.iter().find(|repo| repo.root() == path)?;
        let own = repo.own_worktree();
        let worktrees = (repo.worktrees().iter())
            .map(|worktree| RepoWorktree {
                path: worktree.path.clone(),
                dir: repo.worktree_dir(worktree),
                name: worktree.short_name(),
                own: Some(worktree) == own,
                removable: repo.removable(worktree),
            })
            .collect();
        Some(RepoCard {
            root: repo.root().to_path_buf(),
            in_git: !repo.worktrees().is_empty(),
            head: own.map(|worktree| worktree.path.clone()),
            worktrees,
            commits: (own.and_then(|own| self.canvas.commits.get(&own.path)))
                .and_then(|commits| commits.list.clone()),
        })
    }

    /// Reads the latest commits of repo checkout `head` for its node, in the background: the
    /// first time, and again when its branch moved against origin's (or a commit made it clean).
    pub fn canvas_load_commits(&mut self, head: &Path, cx: &mut Context<Self>) {
        let at = self.diff_counts.read(cx).head(head).cloned();
        if (self.canvas.commits.get(head)).is_some_and(|commits| commits.at == at) {
            return;
        }
        let dir = head.to_path_buf();
        let log = cx.background_spawn(async move { git::log(&dir, canvas::REPO_COMMITS) });
        let dir = head.to_path_buf();
        let load = cx.spawn(async move |this, cx| {
            let list = log.await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                if let Some(commits) = this.canvas.commits.get_mut(&dir) {
                    commits.list = Some(list);
                    cx.notify();
                }
            });
        });
        // What was read stays shown meanwhile.
        let list = self.canvas.commits.remove(head).and_then(|old| old.list);
        let commits = RepoCommits {
            at,
            list,
            _load: load,
        };
        self.canvas.commits.insert(head.to_path_buf(), commits);
    }

    /// Opens commit `sha` of the repo checked out in `dir` in a Diff panel in commit mode,
    /// next to repo node `from`: the one already showing one of its commits, else a new one.
    pub fn canvas_open_commit(
        &mut self,
        dir: &Path,
        sha: &str,
        from: Item,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.canvas_open_from(from, |ws| {
            let commit = DiffMode::Commit(sha.to_string());
            if let Some(view) = ws.open_commit_diff(dir.to_path_buf(), window, cx) {
                view.update(cx, |view, cx| view.set_mode(commit, cx));
            }
        });
    }

    /// The world point in the middle of the view.
    fn canvas_center(&self) -> (f32, f32) {
        let (w, h) = self.canvas_viewport();
        self.canvas.canvas.camera.to_world((w / 2., h / 2.))
    }

    /// Shows task `id`'s agents as its children, or hides them (with what was opened from them).
    pub fn canvas_show_agents(&mut self, id: &str, show: bool, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        let parent = Item::Task { id: id.to_string() };
        let agents: Vec<Item> = (task.agents.iter())
            .map(|agent| Item::Agent {
                worktree: agent.worktree.clone(),
            })
            .collect();
        // Shown from its node, they start its flow (`canvas_start_flow`).
        if show && self.canvas.canvas.contains(&parent) {
            self.canvas_start_flow(id, cx);
            return;
        }
        let center = self.canvas_center();
        for agent in agents {
            match show {
                true => (self.canvas.canvas).add(agent, Some(parent.clone()), None, center),
                false => self.canvas.canvas.remove(&agent),
            }
        }
        self.canvas_lay_out(&[], cx);
    }

    /// Task `id` started (Start / Run) or its agents are shown: when its node is on the
    /// canvas, its flow starts, its agents' nodes in it (`canvas_flow_agents`).
    pub fn canvas_start_flow(&mut self, id: &str, cx: &mut Context<Self>) {
        self.canvas.canvas.start_flow(id);
        self.canvas_flow_agents(id, cx);
    }

    /// Starts the flow of every started, unfinished task (`Task::wants_flow`) whose node is
    /// on the canvas without one: its node put there after it started (View chain, the task
    /// search, a restored canvas) or it started while canvas mode was off.
    pub fn canvas_ensure_flows(&mut self, cx: &mut Context<Self>) {
        let canvas = &self.canvas.canvas;
        let ids: Vec<String> = (self.tasks.iter())
            .filter(|task| task.wants_flow() && canvas.flow(&task.id).is_none())
            .filter(|task| {
                canvas.contains(&Item::Task {
                    id: task.id.clone(),
                })
            })
            .map(|task| task.id.clone())
            .collect();
        for id in ids {
            self.canvas_start_flow(&id, cx);
        }
    }

    /// Puts task `id`'s agents' nodes in its flow, when it has one, laid out: as they start.
    pub fn canvas_flow_agents(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return;
        };
        if self.canvas.canvas.flow(id).is_none() {
            return;
        }
        // The lead first, right after the task's node; its agents hang from it.
        let parent = Item::Lead {
            task: id.to_string(),
        };
        let agents: Vec<Item> = (task.agents.iter())
            .map(|agent| Item::Agent {
                worktree: agent.worktree.clone(),
            })
            .collect();
        let task_item = Item::Task { id: id.to_string() };
        self.canvas.canvas.join_flow(id, parent.clone(), task_item);
        for agent in agents {
            self.canvas.canvas.join_flow(id, agent, parent.clone());
        }
        self.canvas_lay_out(&[], cx);
    }

    /// The task node's "Lead": its lead's node, put in its flow (else next to its node) when
    /// it isn't there yet, and focused.
    pub fn canvas_show_lead(&mut self, id: &str, cx: &mut Context<Self>) {
        let item = Item::Lead {
            task: id.to_string(),
        };
        if !self.canvas.canvas.contains(&item) {
            if self.canvas.canvas.flow(id).is_some() {
                self.canvas_flow_agents(id, cx);
            } else {
                let task = Item::Task { id: id.to_string() };
                self.canvas.canvas.add_next_to(item.clone(), task);
                self.canvas_lay_out(std::slice::from_ref(&item), cx);
            }
        }
        self.canvas_focus(&item, cx);
    }

    /// Task `id`'s lead wrote progress notes `notes` (all of the task's, read again): its own
    /// newest one is kept for its node's recent lines when it's new.
    pub(super) fn canvas_lead_noted(
        &mut self,
        id: &str,
        notes: &[(task_mcp::Author, task_mcp::Progress)],
    ) {
        let Some((_, note)) = notes.iter().find(|(by, _)| *by == task_mcp::Author::Lead) else {
            return;
        };
        let recent = self.canvas.lead_recent.entry(id.to_string()).or_default();
        if recent.last() != Some(&note.note) {
            recent.push(note.note.clone());
            let extra = recent.len().saturating_sub(canvas::LEAD_RECENT);
            recent.drain(..extra);
        }
    }

    /// Task `id`'s lead proposed `plan`: kept with the one before for its node's cards.
    pub(super) fn canvas_plan_proposed(&mut self, id: &str, plan: &task_mcp::Plan) {
        let plans = &mut self.canvas.lead_plans;
        let before = match plans.remove(id) {
            // The same plan written again changes nothing.
            Some((last, before)) if last == *plan => before,
            last => last.map(|(last, _)| last),
        };
        plans.insert(id.to_string(), (plan.clone(), before));
    }

    /// Lays the flows out again and pushes what's in their frames' way out (`Canvas::lay_out`;
    /// `dropped`: what was just dragged or put there); what moved slides to its new place.
    pub fn canvas_lay_out(&mut self, dropped: &[Item], cx: &mut Context<Self>) {
        let drawn = self.canvas_slid();
        (self.canvas.slides).retain(|_, (_, start)| start.elapsed() < CAMERA_ANIMATION);
        self.canvas.canvas.lay_out(dropped);
        // Tests see where they end up right away: the slide goes by real time.
        if !crate::IN_TESTS {
            let now = Instant::now();
            for node in &self.canvas.canvas.nodes {
                let Some(was) = drawn.node(&node.item).map(|was| (was.x, was.y)) else {
                    continue;
                };
                if was != (node.x, node.y) {
                    self.canvas.slides.insert(node.item.clone(), (was, now));
                }
            }
        }
        cx.notify();
    }

    /// Reset layout: task `task`'s flow laid out again, where its nodes were put by hand
    /// forgotten.
    pub fn canvas_reset_layout(&mut self, task: &str, cx: &mut Context<Self>) {
        self.update_canvas(|canvas| canvas.reset_flow_layout(task), cx);
        self.canvas_lay_out(&[], cx);
    }

    /// The canvas as drawn now: the nodes the layout moved on their way to their places.
    pub fn canvas_slid(&self) -> Canvas {
        let mut canvas = self.canvas.canvas.clone();
        for node in &mut canvas.nodes {
            let Some(((x, y), start)) = self.canvas.slides.get(&node.item) else {
                continue;
            };
            let t = start.elapsed().as_secs_f32() / CAMERA_ANIMATION.as_secs_f32();
            let e = canvas::eased(t);
            node.x = x + (node.x - x) * e;
            node.y = y + (node.y - y) * e;
        }
        canvas
    }

    /// Whether any node is still sliding to its place.
    pub fn canvas_sliding(&self) -> bool {
        (self.canvas.slides.values()).any(|(_, start)| start.elapsed() < CAMERA_ANIMATION)
    }

    /// Whether any of task `id`'s agents is on the canvas.
    pub fn canvas_agents_shown(&self, id: &str) -> bool {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return false;
        };
        task.agents.iter().any(|agent| {
            self.canvas.canvas.contains(&Item::Agent {
                worktree: agent.worktree.clone(),
            })
        })
    }

    /// Takes `item`'s node (and what was opened from it) off the canvas: Remove / Hide. Panels
    /// on it stay open, hidden, as ⌘W leaves them.
    pub fn canvas_remove(&mut self, item: &Item, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.canvas_active_place(std::slice::from_ref(item));
        self.canvas.canvas.remove(item);
        self.canvas_lay_out(&[], cx);
        self.drop_unshown_selection();
        if let Item::Panel { id } = item
            && self.active_panel == Some(*id)
        {
            self.active_panel = None;
        }
        self.canvas_refocus(place, window, cx);
        cx.notify();
    }

    // What was taken off the canvas (with what hung from it) isn't selected anymore.
    fn drop_unshown_selection(&mut self) {
        let canvas = &mut self.canvas.canvas;
        let shown: Vec<Item> = canvas.nodes.iter().map(|node| node.item.clone()).collect();
        canvas.selected.retain(|item| shown.contains(item));
    }

    /// Gives the canvas focus (a panel's node left it).
    pub(super) fn focus_canvas(&self, window: &mut Window) {
        if let Some(focus) = self.canvas.focus_handle.as_ref().filter(|_| self.canvas.on) {
            window.focus(focus);
        }
    }

    /// Runs `open` (a node's menu action opening a panel) with `from` as the node the panel it
    /// opens goes next to, rather than the one its folder says.
    pub fn canvas_open_from(&mut self, from: Item, open: impl FnOnce(&mut Self)) {
        self.canvas.open_from = Some(from);
        open(self);
        self.canvas.open_from = None;
    }

    /// Opens `subject`'s walkthrough panel as its run starts, so it says it's generating right
    /// away: in canvas mode next to the node it was started from (`canvas_open_from`), and in
    /// a task's flow when that task has one; the walkthrough fills this same panel once proposed.
    pub(super) fn open_generating_walkthrough(
        &mut self,
        subject: &Subject,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Taken as the panel opens next to it.
        let from = self.canvas.open_from.clone();
        let Some(panel) = self.open_walkthrough(subject, window, cx) else {
            return;
        };
        let Subject::Task(id) = subject else {
            return;
        };
        if !self.canvas.on || self.canvas.canvas.flow(id).is_none() {
            return;
        }
        let item = Item::Panel { id: panel };
        let parent = from
            .filter(|from| self.canvas.canvas.contains(from))
            .unwrap_or(Item::Task { id: id.clone() });
        self.canvas.canvas.join_flow(id, item, parent);
        self.canvas_lay_out(&[], cx);
    }

    /// Runs `open` (a canvas menu row opening a panel) with world point `at` (where the menu
    /// was opened) as where the panel it opens goes; without, it goes where it would.
    pub fn canvas_open_at(&mut self, at: Option<(f32, f32)>, open: impl FnOnce(&mut Self)) {
        self.canvas.open_at = at;
        open(self);
        self.canvas.open_at = None;
    }

    /// Where the canvas menu running the row now was opened (world, `canvas_open_at`).
    pub fn canvas_open_place(&self) -> Option<(f32, f32)> {
        self.canvas.open_at
    }

    /// Adds the folders `roots` (canonical) as repos (`add_repos`) and, with `at` (where the
    /// canvas menu's Add repo was opened, world), puts their nodes there, one under the other.
    pub fn add_repos_at(
        &mut self,
        roots: Vec<PathBuf>,
        at: Option<(f32, f32)>,
        cx: &mut Context<Self>,
    ) {
        self.add_repos(roots.clone(), cx);
        let Some((x, mut y)) = at else {
            return;
        };
        // A folder that's a worktree of a repo isn't one: no node.
        let added: Vec<PathBuf> = (roots.into_iter())
            .filter(|root| self.repos.iter().any(|repo| repo.root() == root))
            .collect();
        for root in added {
            self.canvas_add_repo(&root, Some((x, y)), cx);
            let item = Item::Repo { path: root };
            let h = (self.canvas.canvas.node(&item)).map_or(0., |node| node.rect().h);
            y += h + canvas::COMPACT_GAP;
        }
    }

    /// Opens or shows panel `id` on the canvas (in canvas mode, instead of a tab): out of the
    /// tab it's in, next to the node whose menu opened it (`canvas_open_from`), else its
    /// agent's or task's node, and focused. One there already is only focused.
    pub(super) fn canvas_show_panel(&mut self, id: PanelId, cx: &mut Context<Self>) {
        let item = Item::Panel { id };
        if !self.canvas.canvas.contains(&item) {
            if let Some(tab) = self.tab_of(id) {
                self.take_out(id);
                // As `close_tab_if_empty`, without moving focus: the panel gets it.
                if self.tabs[tab].layout.is_none() && self.tabs.len() > 1 {
                    self.tabs.remove(tab);
                    if self.active_tab >= tab && self.active_tab > 0 {
                        self.active_tab -= 1;
                    }
                }
            }
            if self.popup == Some(id) {
                self.popup = None;
            }
            // Only the first panel the menu action opens goes next to its node, or where the
            // canvas menu was.
            let at = self.canvas.open_at.take();
            match self.canvas.open_from.take() {
                Some(from) if self.canvas.canvas.contains(&from) => {
                    self.canvas.canvas.add_next_to(item.clone(), from);
                }
                _ => {
                    let parent = self
                        .panel(id)
                        .and_then(|panel| self.canvas_parent(&panel.dir));
                    let center = self.canvas_center();
                    self.canvas.canvas.add(item.clone(), parent, at, center);
                }
            }
            // At its own size before the layout makes room for it.
            self.canvas_mark_claude();
            self.canvas_lay_out(std::slice::from_ref(&item), cx);
        }
        self.canvas_focus(&item, cx);
    }

    /// The node a panel in `dir` hangs from: its worktree's agent, else its task, else its
    /// repo (a panel opened from a repo node may open after a wait, past `canvas_open_from`).
    fn canvas_parent(&self, dir: &Path) -> Option<Item> {
        let canvas = &self.canvas.canvas;
        let agent = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| dir.starts_with(&agent.worktree))
            .map(|agent| Item::Agent {
                worktree: agent.worktree.clone(),
            });
        let task = self.task_owning(dir).map(|id| Item::Task { id: id.into() });
        let repo = self.repo_of(dir).map(|repo| Item::Repo {
            path: repo.root().to_path_buf(),
        });
        [agent, task, repo]
            .into_iter()
            .flatten()
            .find(|item| canvas.contains(item))
    }

    /// Focuses the Claude of the agent working in `worktree` (opened again when it was closed).
    pub fn canvas_open_claude(
        &mut self,
        worktree: &Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.focus_agent(worktree, window, cx);
    }

    /// Closes panel `id` from its node, as ⌘W does: an agent's is only hidden.
    pub fn canvas_close_panel(&mut self, id: PanelId, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_close_panel(id, window, cx);
    }

    /// Whether panel `id` is on the canvas.
    pub fn on_canvas(&self, id: PanelId) -> bool {
        self.canvas.canvas.contains(&Item::Panel { id })
    }

    /// Takes panel `id` off the canvas (shown in a tab, hidden or closed); `true` if it was on.
    pub(super) fn take_off_canvas(&mut self, id: PanelId) -> bool {
        let item = Item::Panel { id };
        let on = self.canvas.canvas.contains(&item);
        self.canvas.canvas.remove(&item);
        self.drop_unshown_selection();
        on
    }

    /// Hides panel `id`'s node (its close button, ⌘W): as `hide_panel`, the panel stays open.
    pub(super) fn hide_on_canvas(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.canvas_active_place(&[Item::Panel { id }]);
        self.take_off_canvas(id);
        self.canvas_after_panel_left(id, place, window, cx);
    }

    /// Panel `id`'s node just left the canvas from `place` (`canvas_active_place`, read
    /// before): it isn't the active panel anymore, and the canvas refocuses after it.
    pub(super) fn canvas_after_panel_left(
        &mut self,
        id: PanelId,
        place: Option<(f32, f32)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_panel == Some(id) {
            self.active_panel = None;
        }
        self.canvas_refocus(place, window, cx);
    }

    /// Where panel `id`'s node is when it's the active one, read before it's closed
    /// (`canvas_active_place`).
    pub(super) fn canvas_panel_place(&self, id: PanelId) -> Option<(f32, f32)> {
        self.canvas_active_place(&[Item::Panel { id }])
    }

    /// What task `id`'s node shows.
    pub fn canvas_task(&self, id: &str, cx: &App) -> Option<TaskCard> {
        let task = self.tasks.iter().find(|task| task.id == id)?;
        let lives = self.agents_live(task);
        let agents = (task.agents.iter().zip(&lives))
            .map(|(agent, live)| AgentRow {
                agent: agent.clone(),
                place: self.agent_place(&task.id, agent),
                color: self.worktree_color(&agent.worktree, cx),
                live: live.clone(),
            })
            .collect();
        let agent_live = |status| {
            (task.agents.iter().zip(&lives))
                .find(|(_, live)| live.status == Some(status))
                .map(|(agent, live)| (agent.worktree.clone(), live.clone()))
        };
        let lead = self.task_dir(id).map(|dir| {
            let note = self.progress_note(id, &task_mcp::Author::Lead);
            let live = self.claude_live(&dir, note);
            (dir, live)
        });
        let live = agent_live(Status::NeedsPermission)
            .or_else(|| agent_live(Status::Working))
            .or(lead.filter(|(_, live)| live.status.is_some()));
        Some(TaskCard {
            id: task.id.clone(),
            title: task.title.clone(),
            stage: stage_label(task, &self.tasks),
            state: self.task_state_of(task),
            chained: task.chained,
            summary: task.summary.clone(),
            agents,
            live,
        })
    }

    /// What task `id`'s lead's node shows.
    pub fn canvas_lead(&self, id: &str) -> Option<LeadCard> {
        let task = self.tasks.iter().find(|task| task.id == id)?;
        let dir = self.task_dir(id)?;
        let live = self.claude_live(&dir, self.progress_note(id, &task_mcp::Author::Lead));
        let running = (self.claude_status(&dir)).is_some_and(|status| status != Status::Done);
        let status = canvas::LeadStatus::of(task.plan.is_some(), !task.agents.is_empty(), running);
        let proposed = self.canvas.lead_plans.get(id);
        // The plan waiting, else the one its agents started from, as last proposed.
        let plan = (task.plan.as_ref()).or_else(|| {
            (!task.agents.is_empty())
                .then(|| proposed.map(|(last, _)| last))
                .flatten()
        });
        let before = proposed.and_then(|(_, before)| before.as_ref());
        let cards = plan.map_or(Vec::new(), |plan| {
            (plan.agents.iter())
                .map(|agent| PlanCard {
                    name: agent.name.clone(),
                    repo: agent.repo.clone(),
                    brief: agent.prompt.clone(),
                    changed: plan_card_changed(agent, before),
                })
                .collect()
        });
        let needs_you = (status == canvas::LeadStatus::PlanReady && !task.auto)
            || live.status == Some(Status::NeedsPermission);
        Some(LeadCard {
            task: id.to_string(),
            dir,
            status,
            live,
            needs_you,
            recent: self.canvas.lead_recent.get(id).cloned().unwrap_or_default(),
            plan: cards,
            note: plan.map_or(String::new(), |plan| plan.note.trim().to_string()),
        })
    }

    /// What the node of the task agent working in `worktree` shows.
    pub fn canvas_agent(&self, worktree: &Path, cx: &App) -> Option<AgentCard> {
        let (task, agent) = (self.tasks.iter()).find_map(|task| {
            let agent = task
                .agents
                .iter()
                .find(|agent| agent.worktree == worktree)?;
            Some((task, agent))
        })?;
        let author = task_mcp::Author::Agent(agent.name.clone());
        let live = self.claude_live(worktree, self.progress_note(&task.id, &author));
        let todo = (self.claude_in(worktree))
            .and_then(|id| self.agents.get(&id)?.reported.as_ref()?.todo.as_ref())
            .map(super::todo_line);
        Some(AgentCard {
            task: task.id.clone(),
            agent: agent.clone(),
            place: self.agent_place(&task.id, agent),
            color: self.worktree_color(worktree, cx),
            live,
            todo,
            dropped: (self.agent_claude_panel(worktree))
                .map_or_else(Vec::new, |id| self.claude_dropped(id)),
        })
    }

    /// "repo · branch" of task `task_id`'s `agent`.
    pub(super) fn agent_place(&self, task_id: &str, agent: &task::TaskAgent) -> String {
        (self.worktree_label(&agent.worktree)).unwrap_or_else(|| {
            super::repo_branch(&agent.repo, super::task_branch(&agent.branch, task_id))
        })
    }

    /// Whether `item`'s thing still exists: its task, its agent, its panel, its repo.
    pub fn canvas_item_exists(&self, item: &Item) -> bool {
        match item {
            Item::Task { id } | Item::Lead { task: id } => {
                self.tasks.iter().any(|task| task.id == *id)
            }
            Item::Agent { worktree } => (self.tasks.iter())
                .flat_map(|task| &task.agents)
                .any(|agent| agent.worktree == *worktree),
            Item::Panel { id } => self.panel(*id).is_some(),
            // Tracked, or a task agent's PR.
            Item::Pr { repo, branch } => {
                (self.tracked_prs.iter()).any(|row| row.has(repo, branch))
                    || self.pr_agent(repo, branch).is_some()
            }
            Item::Repo { path } => self.repos.iter().any(|repo| repo.root() == path),
        }
    }

    /// Brings back the saved canvas, its panels by their restored ids (`ids`: saved -> new),
    /// without the nodes whose task, agent or panel is gone.
    pub(super) fn restore_canvas(
        &mut self,
        state: &WorkspaceState,
        ids: &HashMap<PanelId, PanelId>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut canvas = state.canvas.clone();
        canvas.remap_panels(ids);
        canvas.retain(|item| self.canvas_item_exists(item));
        self.canvas.canvas = canvas;
        self.canvas.on = state.canvas_mode;
        self.canvas_ensure_flows(cx);
        // Made now, so the canvas can take focus before it's first drawn.
        if self.canvas.on {
            self.canvas_view(window, cx);
        }
    }

    /// What's saved of canvas mode: whether it's on, and the canvas (without its camera's move).
    pub(super) fn canvas_snapshot(&self) -> (bool, Canvas) {
        (self.canvas.on, self.canvas.canvas.clone())
    }
}

/// Whether plan agent `agent` isn't as in the plan proposed `before` (by its name): new, or
/// its repo or brief changed. Nothing's changed without a plan before.
fn plan_card_changed(agent: &task_mcp::PlanAgent, before: Option<&task_mcp::Plan>) -> bool {
    before.is_some_and(|before| {
        !(before.agents.iter()).any(|old| {
            old.name == agent.name && old.repo == agent.repo && old.prompt == agent.prompt
        })
    })
}

/// The stage pill of a task's node, among the workspace's `tasks`.
fn stage_label(task: &task::Task, tasks: &[task::Task]) -> String {
    match task.stage {
        _ if task.done => "Finished".to_string(),
        Stage::Proposed => "Proposed".to_string(),
        // As the Task panel says it: it runs once its dependencies are done.
        Stage::Todo if task.chained => {
            let waiting = task::waiting_on(task, tasks);
            format!("To do · {}", task::queued_note(&waiting))
        }
        Stage::Todo => "To do".to_string(),
        Stage::Started => "Started".to_string(),
    }
}
