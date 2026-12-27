//! The next-step ports beside the canvas' nodes that wait on the user (`canvas_ports`): a
//! column right of the node, each port joined to the node's edge by a stub; hovering one shows
//! the nodes it would add as ghosts where the flow's layout would put them. Drawn apart from
//! the nodes, so a node's redraw doesn't replay their pop-in.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Entity, Focusable, KeyDownEvent, MouseButton,
    SharedString, Window, div, prelude::*, px, rems, rgb, rgba,
};

use super::{BASE_REM, CanvasView, Edge, Scaled, mix, node_label};
use crate::canvas::{self, Camera, Canvas, Item, Preview, Rect};
use crate::canvas_ports::{PortAct, PortKind, Ports};
use crate::icon::{Icon, icon_button};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

// Heights (world) of a port off the suggested path and of the "or" over them.
const ALT_H: f32 = 34.;
const OR_H: f32 = 18.;
// How long a port takes to pop in.
const POP_IN: Duration = Duration::from_millis(260);

/// A task's ports as drawn this frame: by its waiting node, as drawn.
pub(super) struct DrawnPorts {
    pub task: String,
    pub ports: Ports,
    // The waiting node's rect (world, as drawn).
    pub node: Rect,
    // The focused task's: all of it (label, what each does, alternatives); others show only
    // the decisions.
    pub focused: bool,
}

/// A text port's box while it's open: its task, its port, the box.
pub(super) struct PortInput {
    pub task: String,
    pub port: usize,
    // Its title: the box closes once that index is another port (the flow moved on).
    pub title: String,
    pub input: Entity<TextInput>,
}

/// Each port's top (world, from the column's top) and height: under the label, the
/// alternatives under a small "or".
pub(super) fn port_rows(ports: &Ports) -> Vec<(f32, f32)> {
    let mut y = canvas::PORTS_LABEL_H;
    let mut or = false;
    (ports.ports.iter())
        .map(|port| {
            let alt = port.kind == PortKind::Alternative;
            if alt && !or {
                or = true;
                y += OR_H;
            }
            let h = if alt { ALT_H } else { canvas::PORT_H };
            let row = (y, h);
            y += h + canvas::PORT_GAP;
            row
        })
        .collect()
}

/// A port's name in its debug selector: its title in lowercase words joined by dashes.
fn slug(title: &str) -> String {
    let words: Vec<String> = (title.split(|c: char| !c.is_alphanumeric()))
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect();
    words.join("-")
}

/// Whether a port shows for a task that isn't focused: only its decisions.
fn shown(drawn: &DrawnPorts, kind: PortKind) -> bool {
    drawn.focused || kind != PortKind::Alternative
}

impl CanvasView {
    /// The ports of the tasks on the canvas, each by its waiting node, and the stubs joining
    /// them to it (in `edges`); the hovered port's preview kept (`port_preview`), its ghosts'
    /// edges added.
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
            .filter_map(|task| {
                let ports = ws.canvas_ports(&task, cx)?;
                let node = self.drawn_rect(data.node(&ports.node)?);
                Some(DrawnPorts {
                    task,
                    ports,
                    node,
                    focused: false,
                })
            })
            .collect();
        // The focused task (`Workspace::canvas_focused_task`), else, none focused yet, the only
        // one waiting.
        let focused = ws.canvas_focused_task().or_else(|| match drawn.as_slice() {
            [only] => Some(only.task.clone()),
            _ => None,
        });
        for d in &mut drawn {
            d.focused = focused.as_ref() == Some(&d.task);
        }
        self.port_preview = None;
        for d in &drawn {
            let column = (d.node.x + d.node.w + canvas::PORTS_OFF_X, d.node.y);
            for (ix, (port, (top, h))) in d.ports.ports.iter().zip(port_rows(&d.ports)).enumerate()
            {
                if !shown(d, port.kind) {
                    continue;
                }
                let y = column.1 + top + h / 2.;
                // Into the node's edge at the port's height, or its bottom for a short node.
                let from = (d.node.x + d.node.w, y.min(d.node.y + d.node.h - 12.));
                let to = (column.0, y);
                let third = (to.0 - from.0) / 3.;
                let curve = [from, (from.0 + third, from.1), (to.0 - third, to.1), to];
                let color = match port.kind {
                    _ if port.question => theme.agent_permission,
                    _ if port.loses_work => theme.error,
                    PortKind::Suggested => theme.accent,
                    _ => theme.border,
                };
                edges.push(Edge {
                    curve: curve.map(|point| camera.to_screen(point)),
                    color,
                    highlighted: d.focused && port.kind == PortKind::Suggested,
                    flow: None,
                    dashed: port.kind != PortKind::Suggested,
                });
                let hovered = self.port_hover.as_ref() == Some(&(d.task.clone(), ix));
                if !hovered || port.ghosts.is_empty() {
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
                let ports = Some((d.ports.node.clone(), d.ports.ports.len()));
                let preview = ws.canvas().preview(&d.task, ports, &sized);
                for ((item, _), at) in ghosts.iter().zip(&preview.ghosts) {
                    let (w, h) = item.size();
                    let ghost = Rect {
                        x: at.0,
                        y: at.1,
                        w,
                        h,
                    };
                    let from = (column.0 + canvas::PORTS_W, y);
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
                self.port_preview = Some((preview, names));
            }
        }
        self.drawn_ports = drawn;
    }

    /// The ports' columns and the hovered port's ghosts, as laid out (`lay_out_ports`).
    pub(super) fn render_ports(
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
        let drawn = std::mem::take(&mut self.drawn_ports);
        for d in &drawn {
            elements.push(self.render_column(d, ws, camera, cx));
        }
        self.drawn_ports = drawn;
        elements
    }

    /// The hovered port's `ix`th ghost's size (world).
    fn port_ghost_size(&self, ix: usize) -> Option<(f32, f32)> {
        let (task, port) = self.port_hover.as_ref()?;
        let d = self.drawn_ports.iter().find(|d| d.task == *task)?;
        let ghosts: Vec<Item> = (d.ports.ports.get(*port)?.ghosts.iter())
            .map(|ghost| ghost.item(task).0)
            .collect();
        ghosts.get(ix).map(Item::size)
    }

    /// Task `d.task`'s column of ports.
    fn render_column(
        &mut self,
        d: &DrawnPorts,
        ws: &Entity<Workspace>,
        camera: &Camera,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let zoom = camera.zoom;
        let rows = port_rows(&d.ports);
        let (x, y) = camera.to_screen((d.node.x + d.node.w + canvas::PORTS_OFF_X, d.node.y));
        let w = canvas::PORTS_W * zoom;
        let task = d.task.clone();
        let prefix = format!("canvas-port-{task}");
        let mut column = div()
            .absolute()
            .left(px(x))
            .top(px(y))
            .w(px(w))
            .h(px(rows.last().map_or(0., |(top, h)| top + h) * zoom));
        if d.focused {
            let selector = format!("canvas-ports-{task}-label");
            column = column.child(
                div()
                    .debug_selector(move || selector)
                    .absolute()
                    .top_0()
                    .left_0()
                    .w_full()
                    .truncate()
                    .text_size(px(11.5 * zoom))
                    .text_color(rgb(theme.text_muted))
                    .child(d.ports.label.clone()),
            );
            let first_alt = (d.ports.ports.iter().zip(&rows))
                .find(|(port, _)| port.kind == PortKind::Alternative);
            if let Some((_, (top, _))) = first_alt {
                column = column.child(
                    div()
                        .absolute()
                        .left_0()
                        .top(px((top - OR_H) * zoom))
                        .text_size(px(11. * zoom))
                        .text_color(rgb(theme.text_muted))
                        .child("or"),
                );
            }
        }
        let busy: Vec<bool> = (d.ports.ports.iter())
            .map(|port| match &port.act {
                PortAct::Merge(worktree, _)
                | PortAct::ClosePr(worktree, _)
                | PortAct::Reopen(worktree, _) => ws.read(cx).canvas_pr_busy(worktree),
                _ => false,
            })
            .collect();
        for (ix, (port, (top, h))) in d.ports.ports.iter().zip(rows).enumerate() {
            if !shown(d, port.kind) {
                continue;
            }
            let selector = format!("{prefix}-{}", slug(&port.title));
            let alt = port.kind == PortKind::Alternative;
            let (bg, border, text) = match port.kind {
                PortKind::Suggested if port.question => (
                    mix(theme.canvas_port, theme.agent_permission, 0.3),
                    theme.agent_permission,
                    theme.text,
                ),
                PortKind::Suggested => (theme.button, theme.accent, theme.text),
                _ if port.question => (
                    mix(theme.canvas_port, theme.agent_permission, 0.12),
                    mix(theme.border, theme.agent_permission, 0.6),
                    theme.text,
                ),
                _ if port.loses_work => (theme.canvas_port, theme.border, theme.error),
                PortKind::Alternative => (theme.background, theme.border, theme.text_muted),
                PortKind::Normal => (theme.canvas_port, theme.border, theme.text),
            };
            let open_input = (self.port_input.as_ref())
                .filter(|open| open.task == d.task && open.port == ix && open.title == port.title)
                .map(|open| open.input.clone());
            let content = match open_input {
                Some(input) => self.render_port_input(&selector, &task, ix, input, cx),
                None => {
                    let working = busy[ix];
                    let what = match working {
                        true => Some("on GitHub…".to_string()),
                        false => port.what.clone().filter(|_| d.focused && !alt),
                    };
                    let enter = (d.focused && port.kind == PortKind::Suggested).then(|| {
                        div()
                            .id(SharedString::from(format!("{selector}-enter")))
                            .flex_none()
                            .px(rems(0.3))
                            .border_1()
                            .rounded(rems(0.25))
                            .border_color(rgba((text << 8) | 0x55))
                            .text_size(rems(0.6875))
                            .text_color(rgba((text << 8) | 0xaa))
                            .tooltip(Tooltip::text("Enter runs it"))
                            .child("↵")
                    });
                    div()
                        .size_full()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px(rems(0.75))
                        .rounded(rems(0.625))
                        .border_1()
                        .border_color(rgb(border))
                        .when(alt && !port.loses_work, |this| this.border_dashed())
                        .bg(rgb(bg))
                        .text_color(rgb(text))
                        .text_size(rems(if alt { 0.75 } else { 0.8125 }))
                        .when(!working, |this| {
                            this.cursor_pointer().hover(|style| {
                                style.border_color(rgb(if port.loses_work {
                                    theme.danger_hover
                                } else {
                                    theme.accent_hover
                                }))
                            })
                        })
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .flex()
                                .flex_col()
                                .child(div().truncate().child(port.title.clone()))
                                .children(what.map(|what| {
                                    div()
                                        .truncate()
                                        .text_size(rems(0.71875))
                                        .text_color(rgba((text << 8) | 0xaa))
                                        .child(what)
                                })),
                        )
                        .children(enter)
                        .into_any_element()
                }
            };
            let (hover_task, click_task) = (task.clone(), task.clone());
            let item = div()
                .id(SharedString::from(selector.clone()))
                .debug_selector({
                    let selector = selector.clone();
                    move || selector
                })
                .absolute()
                .left_0()
                .top(px(top * zoom))
                .w(px(w))
                .h(px(h * zoom))
                .child(Scaled {
                    rem: px(BASE_REM * zoom),
                    child: content,
                })
                // Not a press on the empty canvas under it.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    let key = (hover_task.clone(), ix);
                    if *hovered {
                        this.port_hover = Some(key);
                    } else if this.port_hover.as_ref() == Some(&key) {
                        this.port_hover = None;
                    }
                    cx.notify();
                }))
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.pick_port(&click_task, ix, window, cx);
                }))
                .with_animation(
                    SharedString::from(format!("{selector}-in")),
                    Animation::new(POP_IN),
                    |this, delta| this.opacity(delta),
                );
            column = column.child(item);
        }
        column.into_any_element()
    }

    /// A text port's box and its Send, in the port: Enter sends, Esc cancels.
    fn render_port_input(
        &mut self,
        selector: &str,
        task: &str,
        ix: usize,
        input: Entity<TextInput>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let (field, send_id) = (format!("{selector}-input"), format!("{selector}-send"));
        let (key_task, send_task) = (task.to_string(), task.to_string());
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
                    this.send_port_input(&send_task, ix, window, cx);
                })),
            )
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
                match event.keystroke.key.as_str() {
                    "enter" => this.send_port_input(&key_task, ix, window, cx),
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

    /// Picks task `task`'s port `ix` as drawn: a text port opens its box, others run.
    pub fn pick_port(
        &mut self,
        task: &str,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.drawn_ports.iter().find(|d| d.task == task) else {
            return;
        };
        let Some(port) = d.ports.ports.get(ix) else {
            return;
        };
        // Its task is the one looked at now: picked on a task not focused, it's focused (the
        // camera stays).
        self.update_workspace(cx, |ws, cx| ws.canvas_focus_task_of(&d.ports.node, cx));
        if let Some(placeholder) = port.input {
            let input = cx.new(|cx| TextInput::new(false, placeholder, cx));
            window.focus(&input.focus_handle(cx));
            self.port_input = Some(PortInput {
                task: task.to_string(),
                port: ix,
                title: port.title.clone(),
                input,
            });
            cx.notify();
            return;
        }
        self.run_port(task, ix, None, window, cx);
    }

    /// Sends what task `task`'s text port `ix`'s box has; nothing while it's empty.
    fn send_port_input(
        &mut self,
        task: &str,
        ix: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self
            .port_input
            .as_ref()
            .filter(|o| o.task == task && o.port == ix)
        else {
            return;
        };
        let text = open.input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.port_input = None;
        window.focus(&self.focus_handle);
        self.run_port(task, ix, Some(text), window, cx);
    }

    fn run_port(
        &mut self,
        task: &str,
        ix: usize,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(d) = self.drawn_ports.iter().find(|d| d.task == task) else {
            return;
        };
        let Some(port) = d.ports.ports.get(ix) else {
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
            ws.canvas_run_port(task, &node, &act, text, window, cx)
        });
        cx.notify();
    }

    /// Enter: the focused task's suggested port.
    pub(super) fn run_suggested(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((task, ix)) = (self.drawn_ports.iter().find(|d| d.focused)).and_then(|d| {
            let ix = d
                .ports
                .ports
                .iter()
                .position(|p| p.kind == PortKind::Suggested)?;
            Some((d.task.clone(), ix))
        }) else {
            return;
        };
        self.pick_port(&task, ix, window, cx);
    }

    /// What the hovered port would add and move (`Canvas::preview`), with its ghosts' names,
    /// as last drawn.
    pub fn port_preview(&self) -> Option<&(Preview, Vec<String>)> {
        self.port_preview.as_ref()
    }

    /// The ports drawn last, by task: (its waiting node, its ports' titles).
    pub fn drawn_ports(&self) -> Vec<(String, Item, Vec<String>)> {
        (self.drawn_ports.iter())
            .map(|d| {
                let titles = d.ports.ports.iter().map(|p| p.title.clone()).collect();
                (d.task.clone(), d.ports.node.clone(), titles)
            })
            .collect()
    }
}
