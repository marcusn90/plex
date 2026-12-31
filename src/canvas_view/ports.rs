//! The next-step ports of the canvas' nodes that wait on the user (`canvas_ports`), drawn as
//! the first bubbles of their node's rail (`action_rail`); hovering one shows the nodes it
//! would add as ghosts where the flow's layout would put them; picking one runs it.

use gpui::{
    AnyElement, Context, Entity, Focusable, KeyDownEvent, SharedString, Window, div, prelude::*,
    px, rems, rgb, rgba,
};

use super::{CanvasView, Edge, node_label};
use crate::canvas::{Camera, Canvas, Item, Preview, Rect};
use crate::canvas_ports::{PortAct, PortKind, Ports};
use crate::icon::{Icon, icon_button};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

/// A set of a task's ports as drawn this frame: by its waiting node, as drawn.
pub(super) struct DrawnPorts {
    pub task: String,
    // Which of its task's sets (`canvas_ports::ports`), each by its own waiting node.
    pub set: usize,
    pub ports: Ports,
    // The waiting node's rect (world, as drawn).
    pub node: Rect,
    // The focused task's: Enter runs its suggested port.
    pub focused: bool,
    // Held while its lead or an agent works (`Workspace::canvas_drawn_ports`): drawn
    // inactive, nothing runs from them.
    pub held: bool,
}

/// A text port's box while it's open: its task, its set, its port, the box.
pub(super) struct PortInput {
    pub task: String,
    pub set: usize,
    pub port: usize,
    // Its title: the box closes once that index is another port (the flow moved on).
    pub title: String,
    pub input: Entity<TextInput>,
}

/// A port's name in its debug selector: its title in lowercase words joined by dashes.
pub(super) fn slug(title: &str) -> String {
    let words: Vec<String> = (title.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.join("-")
}

/// A port's key: its task, its set, its index there.
pub(super) type PortKey = (String, usize, usize);

/// What a set of ports' debug selectors start with: `canvas-port-<task>` for a task's first
/// set, `canvas-port-<task>.<set>` for the others (as its label's: `canvas-ports-…`).
pub(super) fn set_name(task: &str, set: usize) -> String {
    match set {
        0 => task.to_string(),
        set => format!("{task}.{set}"),
    }
}

impl CanvasView {
    /// The ports of the tasks on the canvas, each set by its waiting node; the hovered port's
    /// preview kept (`port_preview`), its ghosts' edges added (in `edges`).
    pub(super) fn lay_out_ports(
        &mut self,
        ws: &Workspace,
        data: &Canvas,
        camera: &Camera,
        edges: &mut Vec<Edge>,
        cx: &gpui::App,
    ) {
        let theme = Theme::get(cx);
        let tasks: Vec<String> = (ws.tasks().iter()).map(|task| task.id.clone()).collect();
        let mut drawn: Vec<DrawnPorts> = (tasks.into_iter())
            .flat_map(|task| {
                let (sets, held) = ws.canvas_drawn_ports(&task, cx);
                (sets.into_iter().enumerate())
                    .filter_map(|(set, ports)| {
                        let node = self.drawn_rect(data.node(&ports.node)?);
                        Some(DrawnPorts {
                            task: task.clone(),
                            set,
                            ports,
                            node,
                            focused: false,
                            held,
                        })
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        // The focused task (`Workspace::canvas_focused_task`), else, none focused yet, the only
        // one waiting.
        let focused = ws.canvas_focused_task().or_else(|| {
            let first = drawn.first()?;
            (drawn.iter().all(|d| d.task == first.task)).then(|| first.task.clone())
        });

        for d in &mut drawn {
            d.focused = focused.as_ref() == Some(&d.task);
        }
        self.port_preview = None;
        let mut previews = Vec::new();
        for d in &drawn {
            for (ix, port) in d.ports.ports.iter().enumerate() {
                let hovered = self.port_hover.as_ref() == Some(&(d.task.clone(), d.set, ix));
                if !hovered || d.held || port.ghosts.is_empty() {
                    continue;
                }
                // What it would add, where the flow's layout would put them.
                let ghosts: Vec<(Item, String)> = (port.ghosts.iter())
                    .map(|ghost| ghost.item(&d.task))
                    .filter(|(item, _)| !data.contains(item))
                    .collect();
                let sized: Vec<(Item, (f32, f32))> = (ghosts.iter())
                    .map(|(item, _)| (item.clone(), item.size()))
                    .collect();
                let preview = ws.canvas().preview(&d.task, &sized);
                for ((item, _), at) in ghosts.iter().zip(&preview.ghosts) {
                    let (w, h) = item.size();
                    let ghost = Rect {
                        x: at.0,
                        y: at.1,
                        w,
                        h,
                    };
                    // From its node's rail, where its bubble fans out.
                    let from = (d.node.x + d.node.w, d.node.y + d.node.h / 2.);
                    let to = (ghost.x, ghost.y + (ghost.h / 2.).min(60.));
                    let third = ((to.0 - from.0) / 3.).abs().max(30.);
                    let curve = [from, (from.0 + third, from.1), (to.0 - third, to.1), to];
                    edges.push(Edge {
                        curve: curve.map(|point| camera.to_screen(point)),
                        color: theme.canvas_port_ghost,
                        highlighted: false,
                        flow: None,
                        dashed: true,
                    });
                }
                let names = ghosts.into_iter().map(|(_, name)| name).collect();
                previews.push((preview, names));
            }
        }
        // One port is hovered at most.
        self.port_preview = previews.pop();
        self.drawn_ports = drawn;
    }

    /// The hovered port's ghosts, as laid out (`lay_out_ports`).
    pub(super) fn render_port_ghosts(
        &mut self,
        ws: &Entity<Workspace>,
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let zoom = camera.zoom;
        let mut elements = Vec::new();
        // The ghosts first, under the ports.
        if let Some((preview, names)) = &self.port_preview {
            let data = ws.read(cx).canvas();
            let ghost = |selector: String, rect: Rect, label: String| {
                let (x, y) = camera.to_screen((rect.x, rect.y));
                div()
                    .debug_selector(move || selector)
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(rect.w * zoom))
                    .h(px(rect.h * zoom))
                    .flex()
                    .items_center()
                    .justify_center()
                    .border_1()
                    .border_dashed()
                    .rounded(px(10. * zoom))
                    .border_color(rgb(theme.canvas_port_ghost))
                    .bg(rgba((theme.canvas_port_ghost << 8) | 0x0c))
                    .text_size(px(12. * zoom))
                    .text_color(rgb(theme.canvas_port_ghost))
                    .child(label)
                    .into_any_element()
            };
            for (ix, (at, name)) in preview.ghosts.iter().zip(names).enumerate() {
                let (w, h) = self.port_ghost_size(ix).unwrap_or((240., 60.));
                let rect = Rect {
                    x: at.0,
                    y: at.1,
                    w,
                    h,
                };
                elements.push(ghost(format!("canvas-port-ghost-{ix}"), rect, name.clone()));
            }
            for (ix, (item, at)) in preview.moved.iter().enumerate() {
                let Some(node) = data.node(item) else {
                    continue;
                };
                let rect = Rect {
                    x: at.0,
                    y: at.1,
                    ..self.drawn_rect(node)
                };
                let name = node_label(ws.read(cx), item, cx).1;
                elements.push(ghost(
                    format!("canvas-port-moved-{ix}"),
                    rect,
                    format!("{name} moves here"),
                ));
            }
        }
        elements
    }

    /// The hovered port's `ix`th ghost's size (world).
    fn port_ghost_size(&self, ix: usize) -> Option<(f32, f32)> {
        let (task, set, port) = self.port_hover.as_ref()?;
        let d = (self.drawn_ports.iter()).find(|d| d.task == *task && d.set == *set)?;
        let ghosts: Vec<Item> = (d.ports.ports.get(*port)?.ghosts.iter())
            .map(|ghost| ghost.item(task).0)
            .collect();
        ghosts.get(ix).map(Item::size)
    }

    /// A text port's box and its Send, in the port: Enter sends, Esc cancels.
    pub(super) fn render_port_input(
        &mut self,
        selector: &str,
        key: PortKey,
        input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (field, send_id) = (format!("{selector}-input"), format!("{selector}-send"));
        let send_key = key.clone();
        div()
            .size_full()
            .flex()
            .items_center()
            .gap_1()
            .px(rems(0.375))
            .rounded(rems(0.625))
            .border_1()
            .border_color(rgb(theme.accent))
            .bg(rgb(theme.background))
            .text_size(rems(0.8125))
            .child(
                div()
                    .debug_selector(move || field)
                    .flex_1()
                    .min_w_0()
                    .cursor_text()
                    .child(input),
            )
            .child(
                icon_button(
                    SharedString::from(send_id.clone()),
                    Icon::Send,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || send_id.clone())
                .tooltip(Tooltip::text("Send (Enter)"))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.send_port_input(send_key.clone(), window, cx);
                })),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.send_port_input(key.clone(), window, cx),
                    "escape" => {
                        this.port_input = None;
                        window.focus(&this.focus_handle);
                        cx.notify();
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .into_any_element()
    }

    /// The set of ports drawn for task `task` as its `set`th.
    fn drawn_set(&self, task: &str, set: usize) -> Option<&DrawnPorts> {
        (self.drawn_ports.iter()).find(|d| d.task == task && d.set == set)
    }

    /// Picks port `key` as drawn: a text port opens its box, others run.
    pub fn pick_port(&mut self, key: PortKey, window: &mut Window, cx: &mut Context<Self>) {
        let (task, set, ix) = key.clone();
        let Some(d) = self.drawn_set(&task, set) else {
            return;
        };
        let Some(port) = d.ports.ports.get(ix).filter(|_| !d.held) else {
            return;
        };
        // Its task is the one looked at now: picked on a task not focused, it's focused (the
        // camera stays).
        self.update_workspace(cx, |ws, cx| ws.canvas_focus_task_of(&d.ports.node, cx));
        if let Some(placeholder) = port.input {
            let input = cx.new(|cx| TextInput::new(false, placeholder, cx));
            window.focus(&input.focus_handle(cx));
            self.port_input = Some(PortInput {
                task,
                set,
                port: ix,
                title: port.title.clone(),
                input,
            });
            cx.notify();
            return;
        }
        self.run_port(key, None, window, cx);
    }

    /// Sends what text port `key`'s box has; nothing while it's empty.
    fn send_port_input(&mut self, key: PortKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) =
            (self.port_input.as_ref()).filter(|o| (o.task.clone(), o.set, o.port) == key)
        else {
            return;
        };
        let text = open.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.port_input = None;
        window.focus(&self.focus_handle);
        self.run_port(key, Some(text), window, cx);
    }

    fn run_port(
        &mut self,
        (task, set, ix): PortKey,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.drawn_set(&task, set) else {
            return;
        };
        let Some(port) = d.ports.ports.get(ix).filter(|_| !d.held) else {
            return;
        };
        let (node, act) = (d.ports.node.clone(), port.act.clone());
        self.port_hover = None;
        self.update_workspace(cx, |ws, cx| {
            if let PortAct::Merge(worktree, _) | PortAct::ClosePr(worktree, _) = &act
                && ws.canvas_pr_busy(worktree)
            {
                return;
            }
            ws.canvas_run_port(&task, &node, &act, text, window, cx)
        });
        cx.notify();
    }

    /// Enter: the focused task's suggested port (one across its sets, `canvas_ports::ports`).
    pub(super) fn run_suggested(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = (self.drawn_ports.iter().filter(|d| d.focused && !d.held)).find_map(|d| {
            let ix = (d.ports.ports.iter()).position(|p| p.kind == PortKind::Suggested)?;
            Some((d.task.clone(), d.set, ix))
        });
        if let Some(key) = key {
            self.pick_port(key, window, cx);
        }
    }

    /// What the hovered port would add and move (`Canvas::preview`), with its ghosts' names,
    /// as last drawn.
    pub fn port_preview(&self) -> Option<&(Preview, Vec<String>)> {
        self.port_preview.as_ref()
    }

    /// The ports drawn last, a set each, by task: (its waiting node, its ports' titles).
    pub fn drawn_ports(&self) -> Vec<(String, Item, Vec<String>)> {
        (self.drawn_ports.iter())
            .map(|d| {
                let titles = d.ports.ports.iter().map(|p| p.title.clone()).collect();
                (d.task.clone(), d.ports.node.clone(), titles)
            })
            .collect()
    }
}
