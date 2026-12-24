//! Canvas mode's data: nodes (a task, an agent, a panel) placed on an endless plane, linked to
//! the node they were opened from, and the camera looking at it. Pure, no gpui; drawn by
//! `canvas_view.rs`.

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
// Dots of the background grid, in world units, and the closest they're drawn on screen.
const GRID: f32 = 24.;
const MIN_GRID_ON_SCREEN: f32 = 12.;

/// What a node shows: one per thing on the canvas.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Item {
    Task { id: String },
    // A task's agent, by its worktree.
    Agent { worktree: PathBuf },
    Panel { id: PanelId },
}

impl Item {
    /// Its size in world units (pixels at 100%). Task and agent cards grow with what they show;
    /// edges and fitting go by these.
    pub fn size(&self) -> (f32, f32) {
        match self {
            Item::Task { .. } => (300., 112.),
            Item::Agent { .. } => (272., 120.),
            Item::Panel { .. } => (480., 360.),
        }
    }

    /// The smallest it can be resized to.
    pub fn min_size(&self) -> (f32, f32) {
        match self {
            Item::Task { .. } => (180., 80.),
            Item::Agent { .. } => (180., 80.),
            Item::Panel { .. } => (200., 120.),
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

// Heights (world units at 100% content) a task's node needs for each level, measured for a
// task with two agents; the richer ones also need `TASK_RICH_MIN_W` of width. The default
// 300×112 stays compact.
const TASK_STATUS_H: f32 = 200.;
const TASK_WORKTREES_H: f32 = 250.;
const TASK_BUTTONS_H: f32 = 330.;
const TASK_DESCRIPTION_H: f32 = 430.;
const TASK_FULL_H: f32 = 480.;
const TASK_RICH_MIN_W: f32 = 260.;

/// What a task's node of world size `w`×`h` shows at content size `scale`. Divided by the
/// scale: bigger content takes more room, so it needs a bigger node for the same level.
pub fn task_level((w, h): (f32, f32), scale: f32) -> TaskLevel {
    let (w, h) = (w / scale, h / scale);
    if w < TASK_RICH_MIN_W {
        return TaskLevel::Compact;
    }
    match h {
        h if h >= TASK_FULL_H => TaskLevel::Full,
        h if h >= TASK_DESCRIPTION_H => TaskLevel::Description,
        h if h >= TASK_BUTTONS_H => TaskLevel::Buttons,
        h if h >= TASK_WORKTREES_H => TaskLevel::Worktrees,
        h if h >= TASK_STATUS_H => TaskLevel::Status,
        _ => TaskLevel::Compact,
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
}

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
        }
    }

    pub fn rect(&self) -> Rect {
        let (w, h) = self.size.unwrap_or_else(|| self.item.size());
        Rect {
            x: self.x,
            y: self.y,
            w,
            h,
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

    fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2., self.y + self.h / 2.)
    }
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

    /// Between `self` (at 0) and `to` (at 1), eased out: fast first, settling at the end.
    pub fn eased_to(&self, to: &Camera, t: f32) -> Camera {
        let t = t.clamp(0., 1.);
        let e = 1. - (1. - t).powi(3);
        let mix = |a: f32, b: f32| a + (b - a) * e;
        Camera {
            x: mix(self.x, to.x),
            y: mix(self.y, to.y),
            zoom: mix(self.zoom, to.zoom),
        }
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

/// The canvas: its nodes, drawn in order (the last on top), the camera, and where nodes taken
/// off it were, so they come back there.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Canvas {
    pub camera: Camera,
    pub nodes: Vec<Node>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub remembered: Vec<(Item, f32, f32)>,
}

impl Canvas {
    pub fn node(&self, item: &Item) -> Option<&Node> {
        self.nodes.iter().find(|node| node.item == *item)
    }

    pub fn contains(&self, item: &Item) -> bool {
        self.node(item).is_some()
    }

    /// Puts `item` on the canvas, opened from `parent` (when that's on it): where it was when
    /// taken off, else at `at` (world), else right of its parent (`child_place`), else
    /// centered on `center`. Nothing when it's there already.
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
            .find(|(known, ..)| *known == item)
            .map(|(_, x, y)| (*x, *y));
        let (x, y) = match (remembered, at, &parent) {
            (Some(at), ..) | (None, Some(at), _) => at,
            (None, None, Some(parent)) => self.child_place(&item, parent),
            (None, None, None) => {
                let (w, h) = item.size();
                (center.0 - w / 2., center.1 - h / 2.)
            }
        };
        self.nodes.push(Node::new(item, x, y, parent));
    }

    /// Puts `item` right next to `parent`'s node (opened from its menu): where it is now, not
    /// where `item` was when taken off. Nothing when `item` is there already or `parent` isn't.
    pub fn add_next_to(&mut self, item: Item, parent: Item) {
        if self.contains(&item) || !self.contains(&parent) {
            return;
        }
        self.remembered.retain(|(known, ..)| *known != item);
        let (x, y) = self.child_place(&item, &parent);
        self.nodes.push(Node::new(item, x, y, Some(parent)));
    }

    /// Where `item`, a new child of `parent`, goes: right of it, from its top down under the
    /// children there; children dragged out of that column or further down don't count.
    fn child_place(&self, item: &Item, parent: &Item) -> (f32, f32) {
        let Some(rect) = self.node(parent).map(Node::rect) else {
            return (0., 0.);
        };
        let (w, h) = item.size();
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

    /// Takes `item` and its descendants off the canvas, remembering where they were.
    pub fn remove(&mut self, item: &Item) {
        let mut gone = self.descendants(item);
        gone.push(item.clone());
        for node in self.nodes.iter().filter(|node| gone.contains(&node.item)) {
            self.remembered.retain(|(known, ..)| *known != node.item);
            self.remembered.push((node.item.clone(), node.x, node.y));
        }
        self.nodes.retain(|node| !gone.contains(&node.item));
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
    pub fn resize(&mut self, item: &Item, from: Rect, sides: Sides, (dx, dy): (f32, f32)) {
        let Some(node) = self.nodes.iter_mut().find(|node| node.item == *item) else {
            return;
        };
        let (min_w, min_h) = item.min_size();
        let (x, w) = axis(from.x, from.w, sides.x, dx, min_w);
        let (y, h) = axis(from.y, from.h, sides.y, dy, min_h);
        node.x = x;
        node.y = y;
        node.size = Some((w, h));
    }

    /// Sets `item`'s content size to `scale`, kept in `MIN_SCALE..=MAX_SCALE` on a 10% step.
    pub fn set_scale(&mut self, item: &Item, scale: f32) {
        if let Some(node) = self.nodes.iter_mut().find(|node| node.item == *item) {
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

    /// Drops the nodes whose thing is gone (`keep` says no) and what's remembered of them; a
    /// node whose parent was dropped stays, without a parent.
    pub fn retain(&mut self, keep: impl Fn(&Item) -> bool) {
        self.nodes.retain(|node| keep(&node.item));
        self.remembered.retain(|(item, ..)| keep(item));
        let items: Vec<Item> = self.nodes.iter().map(|node| node.item.clone()).collect();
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
        self.remembered.retain_mut(|(item, ..)| remap(item));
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
    fn children_go_right_of_their_parent_under_their_siblings() {
        let mut canvas = Canvas::default();
        canvas.add(task("t"), None, Some((0., 0.)), (0., 0.));
        canvas.add(agent("a"), Some(task("t")), None, (0., 0.));
        canvas.add(agent("b"), Some(task("t")), None, (0., 0.));
        let a = canvas.node(&agent("a")).unwrap();
        let b = canvas.node(&agent("b")).unwrap();
        assert_eq!((a.x, a.y), (300. + CHILD_GAP_X, 0.));
        assert_eq!((b.x, b.y), (a.x, 120. + CHILD_GAP_Y));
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
            (300. + CHILD_GAP_X, 160. + 120. + CHILD_GAP_Y)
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
                w: 872.,
                h: 420.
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
        canvas.remembered.push((task("old"), 1., 1.));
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
        assert_eq!(curve[3], (300. + CHILD_GAP_X, 60.));
        assert_eq!(bezier_point(&curve, 0.), curve[0]);
        assert_eq!(bezier_point(&curve, 1.), curve[3]);
        // A child dragged to the parent's left is linked from the parent's left side.
        canvas.move_to(&agent("a"), -600., 0.);
        let edges = canvas.edges();
        let curve = edge_curve(edges[0].0.rect(), edges[0].1.rect());
        assert_eq!(curve[0].0, 0.);
        assert_eq!(curve[3].0, -600. + 272.);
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

    #[test]
    fn a_task_node_shows_more_as_it_grows() {
        let level = |w, h| task_level((w, h), 1.);
        assert_eq!(level(300., 112.), TaskLevel::Compact);
        assert_eq!(task("t").size(), (300., 112.));
        assert_eq!(level(300., TASK_STATUS_H - 1.), TaskLevel::Compact);
        assert_eq!(level(300., TASK_STATUS_H), TaskLevel::Status);
        assert_eq!(level(300., TASK_WORKTREES_H), TaskLevel::Worktrees);
        assert_eq!(level(300., TASK_BUTTONS_H), TaskLevel::Buttons);
        assert_eq!(level(300., TASK_DESCRIPTION_H), TaskLevel::Description);
        assert_eq!(level(300., TASK_FULL_H - 1.), TaskLevel::Description);
        assert_eq!(level(300., TASK_FULL_H), TaskLevel::Full);
        // Too narrow for anything richer, however tall.
        assert_eq!(level(TASK_RICH_MIN_W - 1., 2000.), TaskLevel::Compact);
        assert_eq!(level(TASK_RICH_MIN_W, 2000.), TaskLevel::Full);
    }

    #[test]
    fn bigger_content_needs_a_bigger_task_node() {
        let size = (300., TASK_WORKTREES_H);
        assert_eq!(task_level(size, 1.), TaskLevel::Worktrees);
        assert_eq!(task_level(size, 0.5), TaskLevel::Full);
        let doubled = (600., TASK_WORKTREES_H * 2.);
        assert_eq!(task_level(doubled, 2.), TaskLevel::Worktrees);
        assert_eq!(
            task_level((400., TASK_WORKTREES_H * 2.), 2.),
            TaskLevel::Compact
        );
    }
}
