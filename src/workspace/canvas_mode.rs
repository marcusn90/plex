//! Canvas mode (`canvas.rs`, drawn by `canvas_view.rs`): the workspace shown as an endless
//! canvas of task, agent and panel nodes instead of its tabs. A panel is on the canvas or in a
//! tab, never both; opening one in canvas mode puts it on the canvas, next to the node whose menu
//! opened it, else its agent or task.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Pixels, Window};

use super::{PanelId, Workspace};
use crate::agent_hook::Status;
use crate::canvas::{Camera, Canvas, Item};
use crate::canvas_view::CanvasView;
use crate::state::WorkspaceState;
use crate::task::{self, Stage};
use crate::task_mcp;
use crate::task_view::{AnswerClaude, FocusAgent, Live, OpenInWorktree, OpenPr, TaskState};

/// How long the camera takes to move to a node it focuses.
pub const CAMERA_ANIMATION: Duration = Duration::from_millis(380);
// Room left around what Focus / Fit shows, and how far in they zoom at most (a panel's Focus
// zooms to exactly 100%, where it's drawn as everywhere else).
const FIT_PAD: f32 = 60.;
const FIT_MAX_ZOOM: f32 = 1.;
const GROUP_MAX_ZOOM: f32 = 1.1;

/// A workspace's canvas mode: whether it's on, the canvas, and the camera's move under way.
#[derive(Default)]
pub struct CanvasMode {
    on: bool,
    canvas: Canvas,
    // The camera moves from this one (since then) to `canvas.camera`.
    from: Option<(Camera, Instant)>,
    selected: Option<Item>,
    // The node whose menu is opening a panel (`canvas_open_from`): it goes next to that one.
    open_from: Option<Item>,
    // The canvas' bounds in the window as last drawn, set by the view.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    view: Option<Entity<CanvasView>>,
    // The view's, kept here: the workspace never reads the view, which calls into it.
    focus_handle: Option<FocusHandle>,
}

/// What a task's node shows.
pub struct TaskCard {
    pub id: String,
    pub title: String,
    pub stage: &'static str,
    pub state: TaskState,
    // What it's about (its description), for a node big enough to show it.
    pub summary: String,
    pub agents: Vec<AgentRow>,
    // The one live line: an agent that needs you, else one working, else its lead; with the
    // folder of the Claude it's about.
    pub live: Option<(PathBuf, Live)>,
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

/// What an agent's node shows.
pub struct AgentCard {
    pub task: String,
    pub name: String,
    // "repo · branch".
    pub place: String,
    pub color: Option<u32>,
    pub live: Live,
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
        let entities = (self.pr_statuses.clone(), self.diff_counts.clone());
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
        cx.subscribe_in(&view, window, |this, _, event: &OpenPr, window, cx| {
            this.open_pr(event.0.clone(), window, cx);
        })
        .detach();
        self.canvas.focus_handle = Some(view.focus_handle(cx));
        self.canvas.view = Some(view.clone());
        view
    }

    pub fn canvas(&self) -> &Canvas {
        &self.canvas.canvas
    }

    /// Changes the canvas (moving nodes, panning, zooming), stopping the camera's move.
    pub fn update_canvas(&mut self, f: impl FnOnce(&mut Canvas), cx: &mut Context<Self>) {
        self.canvas.from = None;
        f(&mut self.canvas.canvas);
        cx.notify();
    }

    pub fn canvas_selected(&self) -> Option<&Item> {
        self.canvas.selected.as_ref()
    }

    pub fn canvas_select(&mut self, item: Option<Item>, cx: &mut Context<Self>) {
        if let Some(item) = &item {
            self.canvas.canvas.bring_to_front(item);
        }
        self.canvas.selected = item;
        cx.notify();
    }

    /// Where the view keeps the canvas' bounds in the window, for focusing and fitting.
    pub fn canvas_bounds(&self) -> Rc<Cell<Bounds<Pixels>>> {
        self.canvas.bounds.clone()
    }

    fn canvas_viewport(&self) -> (f32, f32) {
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

    pub fn canvas_moving(&self) -> bool {
        self.canvas
            .from
            .is_some_and(|(_, start)| start.elapsed() < CAMERA_ANIMATION)
    }

    /// Moves the camera to `to`, animated.
    fn move_camera(&mut self, to: Camera, cx: &mut Context<Self>) {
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
        let canvas = &self.canvas.canvas;
        let Some(node) = canvas.node(item) else {
            return;
        };
        let viewport = self.canvas_viewport();
        let to = match item {
            Item::Panel { .. } => Camera::centered(node.rect(), viewport, 1.),
            _ => {
                let mut group = canvas.descendants(item);
                group.push(item.clone());
                let rect = canvas.bounds_of(&group).unwrap_or(node.rect());
                Camera::fit(rect, viewport, FIT_PAD, GROUP_MAX_ZOOM)
            }
        };
        self.canvas_select(Some(item.clone()), cx);
        self.move_camera(to, cx);
    }

    /// Fits every node in view (F).
    pub fn canvas_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(rect) = self.canvas.canvas.bounds() {
            let to = Camera::fit(rect, self.canvas_viewport(), FIT_PAD, FIT_MAX_ZOOM);
            self.move_camera(to, cx);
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

    /// Puts task `id` on the canvas at `at` (world; else in the middle of the view), or, when
    /// it's there already, focuses it.
    pub fn canvas_add_task(&mut self, id: &str, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let item = Item::Task { id: id.to_string() };
        if !self.canvas.canvas.contains(&item) {
            let center = self.canvas_center();
            self.canvas.canvas.add(item.clone(), None, at, center);
            if at.is_some() {
                self.canvas_select(Some(item), cx);
                return;
            }
        }
        self.canvas_focus(&item, cx);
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
        let center = self.canvas_center();
        for agent in agents {
            match show {
                true => (self.canvas.canvas).add(agent, Some(parent.clone()), None, center),
                false => self.canvas.canvas.remove(&agent),
            }
        }
        cx.notify();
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
        self.canvas.canvas.remove(item);
        if self.canvas.selected.as_ref() == Some(item) {
            self.canvas.selected = None;
        }
        self.focus_canvas(window);
        cx.notify();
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
            // Only the first panel the menu action opens goes next to its node.
            match self.canvas.open_from.take() {
                Some(from) if self.canvas.canvas.contains(&from) => {
                    self.canvas.canvas.add_next_to(item.clone(), from);
                }
                _ => {
                    let parent = self
                        .panel(id)
                        .and_then(|panel| self.canvas_parent(&panel.dir));
                    let center = self.canvas_center();
                    self.canvas.canvas.add(item.clone(), parent, None, center);
                }
            }
        }
        self.canvas_focus(&item, cx);
    }

    /// The node a panel in `dir` hangs from: its worktree's agent, else its task.
    fn canvas_parent(&self, dir: &Path) -> Option<Item> {
        let canvas = &self.canvas.canvas;
        let agent = (self.tasks.iter())
            .flat_map(|task| &task.agents)
            .find(|agent| dir.starts_with(&agent.worktree))
            .map(|agent| Item::Agent {
                worktree: agent.worktree.clone(),
            });
        let task = self.task_owning(dir).map(|id| Item::Task { id: id.into() });
        [agent, task]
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
        if self.canvas.selected == Some(item) {
            self.canvas.selected = None;
        }
        on
    }

    /// Hides panel `id`'s node (its close button, ⌘W): as `hide_panel`, the panel stays open.
    pub(super) fn hide_on_canvas(
        &mut self,
        id: PanelId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_off_canvas(id);
        if self.active_panel == Some(id) {
            self.active_panel = None;
        }
        self.focus_canvas(window);
        cx.notify();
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
            stage: stage_label(task),
            state: self.task_state_of(task),
            summary: task.summary.clone(),
            agents,
            live,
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
        Some(AgentCard {
            task: task.id.clone(),
            name: agent.name.clone(),
            place: self.agent_place(&task.id, agent),
            color: self.worktree_color(worktree, cx),
            live,
        })
    }

    /// "repo · branch" of task `task_id`'s `agent`.
    fn agent_place(&self, task_id: &str, agent: &task::TaskAgent) -> String {
        (self.worktree_label(&agent.worktree)).unwrap_or_else(|| {
            super::repo_branch(&agent.repo, super::task_branch(&agent.branch, task_id))
        })
    }

    /// Whether `item`'s thing still exists: its task, its agent, its panel.
    pub fn canvas_item_exists(&self, item: &Item) -> bool {
        match item {
            Item::Task { id } => self.tasks.iter().any(|task| task.id == *id),
            Item::Agent { worktree } => (self.tasks.iter())
                .flat_map(|task| &task.agents)
                .any(|agent| agent.worktree == *worktree),
            Item::Panel { id } => self.panel(*id).is_some(),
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

/// The stage pill of a task's node.
fn stage_label(task: &task::Task) -> &'static str {
    match task.stage {
        _ if task.done => "Finished",
        Stage::Proposed => "Proposed",
        Stage::Todo => "To do",
        Stage::Started => "Started",
    }
}
