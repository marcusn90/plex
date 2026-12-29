//! What waits on the user across the canvas' task flows, without moving the view: the task
//! list docked at its top left (every task with a flow, the ones wanting the user first) and
//! the pills at the screen's edges pointing at a waiting node off screen
//! (`canvas_flow::pointers`). A click on either focuses that task and takes the camera there.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Entity, MouseButton, SharedString, div,
    prelude::*, pulsating_between, px, rems, rgb, rgba,
};

use super::{CanvasView, hard_shadow};
use crate::canvas::Rect;
use crate::canvas_flow::{self, Attention, NARRATION_H, RAIL_H, Side};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::workspace::Workspace;

// The task list's place (screen, under the stage rail), width and rows' height: fixed, so the
// edge pointers keep clear of it (`list_rect`).
const LIST_X: f32 = 12.;
const LIST_Y: f32 = RAIL_H + 8.;
const LIST_W: f32 = 280.;
const ROW_H: f32 = 26.;
const LIST_PAD: f32 = 4.;
// An edge pointer's height, its width at most, and its distance from the screen's edges.
const PILL_H: f32 = 24.;
const PILL_MAX_W: f32 = 280.;
const EDGE: f32 = 12.;

/// The task list's rect on screen with `rows` rows.
fn list_rect(rows: usize) -> Rect {
    Rect {
        x: LIST_X,
        y: LIST_Y,
        w: LIST_W,
        h: rows as f32 * ROW_H + 2. * LIST_PAD,
    }
}

/// About how wide a pill with `label` draws: its text, the padding and its border.
fn pill_w(label: &str) -> f32 {
    (label.chars().count() as f32 * 7. + 24.).min(PILL_MAX_W)
}

impl CanvasView {
    /// The task list at the canvas' top left: a row per task with a flow, the ones wanting
    /// the user first; a click focuses it and takes the camera to where its flow is.
    pub(super) fn render_task_list(
        &self,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let rows = ws.canvas_task_rows(cx);
        if rows.is_empty() {
            return None;
        }
        let focused = ws.canvas_focused_task();
        let rect = list_rect(rows.len());
        let rows = rows.into_iter().map(|row| {
            let color = match row.attention {
                Attention::Asking | Attention::Waiting => theme.agent_permission,
                Attention::Working => theme.agent_working,
                Attention::Idle => theme.text_muted,
                Attention::Done => theme.agent_done,
            };
            let id = row.id.clone();
            let dot = div()
                .flex_none()
                .size(rems(0.5))
                .rounded_full()
                .bg(rgb(color));
            // An agent or lead asking: its dot pulses.
            let dot = match row.attention {
                Attention::Asking => dot
                    .with_animation(
                        SharedString::from(format!("canvas-task-row-dot-{id}")),
                        Animation::new(Duration::from_millis(1200))
                            .repeat()
                            .with_easing(pulsating_between(0.3, 1.)),
                        |dot, delta| dot.opacity(delta),
                    )
                    .into_any_element(),
                _ => dot.into_any_element(),
            };
            let tooltip = format!("{} · {} · {}", row.id, row.title, row.state.label());
            let workspace = workspace.downgrade();
            let drawn_h = self.drawn_h.clone();
            div()
                .id(SharedString::from(format!("canvas-task-row-{id}")))
                .debug_selector({
                    let id = id.clone();
                    move || format!("canvas-task-row-{id}")
                })
                .h(px(ROW_H))
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .text_sm()
                .cursor_pointer()
                .when(focused.as_deref() == Some(id.as_str()), |this| {
                    this.bg(rgb(theme.hover))
                })
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(tooltip))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let _ = workspace.update(cx, |ws, cx| {
                        ws.canvas_go_to_task(&id, &drawn_h.borrow(), cx)
                    });
                })
                .child(dot)
                .child(
                    div()
                        .flex_none()
                        .text_color(rgb(theme.text_muted))
                        .child(row.id.clone()),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(theme.text))
                        .child(row.title),
                )
                .child(
                    div()
                        .flex_none()
                        .text_xs()
                        .text_color(rgb(row.state.color(&theme)))
                        .child(row.state.label()),
                )
        });
        Some(
            div()
                .id("canvas-task-list")
                .debug_selector(|| "canvas-task-list".into())
                .absolute()
                .left(px(rect.x))
                .top(px(rect.y))
                .w(px(rect.w))
                .py(px(LIST_PAD))
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.header))
                .shadow(vec![hard_shadow(rgba(0x0000_0066), 3.)])
                .occlude()
                .children(rows)
                .into_any_element(),
        )
    }

    /// A pill at the screen's edge for each task waiting on the user whose waiting node (its
    /// suggested set's) is off screen, on
    /// the side toward it ("a · Agent api asks ↓"), stacked when several share a side; a
    /// click focuses its task and takes the camera there.
    pub(super) fn render_pointers(
        &mut self,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let size = ws.canvas_bounds().get().size;
        let (w, h): (f32, f32) = (size.width.into(), size.height.into());
        self.drawn_pointers.clear();
        if w <= 0. || h <= 0. {
            return Vec::new();
        }
        let camera = ws.canvas_camera();
        let data = ws.canvas();
        // One pill per task, at its suggested set's node (listed first): the one a click takes
        // the camera to; several pills for one task would all go to the same place.
        let mut tasks: Vec<String> = Vec::new();
        let waiting: Vec<_> = (ws.canvas_waiting(cx).into_iter())
            .filter(|waiting| {
                let first = !tasks.contains(&waiting.task);
                tasks.push(waiting.task.clone());
                first
            })
            .filter_map(|waiting| {
                let node = data.node(&waiting.node)?;
                let rect = self.drawn_rect(node);
                let (x, y) = camera.to_screen((rect.x, rect.y));
                let on_screen = Rect {
                    x,
                    y,
                    w: rect.w * camera.zoom,
                    h: rect.h * camera.zoom,
                };
                Some((waiting, on_screen))
            })
            .collect();
        let rows = ws.canvas_task_rows(cx).len();
        // Labels with their arrow; its width counted with any (they're as wide).
        let labels: Vec<String> = (waiting.iter())
            .map(|(waiting, _)| format!("{} · {}", waiting.task, waiting.who))
            .collect();
        let targets: Vec<(Rect, (f32, f32))> = (waiting.iter().zip(&labels))
            .map(|((_, rect), label)| (*rect, (pill_w(&format!("{label} ↓")), PILL_H)))
            .collect();
        let view = Rect { x: 0., y: 0., w, h };
        // Clear of the stage rail on top and the narration at the bottom.
        let area = Rect {
            x: EDGE,
            y: LIST_Y,
            w: (w - 2. * EDGE).max(1.),
            h: (h - LIST_Y - NARRATION_H).max(1.),
        };
        let list = (rows > 0).then(|| list_rect(rows));
        let placed = canvas_flow::pointers(view, area, list, &targets);
        let mut elements = Vec::new();
        for (((waiting, _), label), pointer) in waiting.iter().zip(labels).zip(placed) {
            let Some(pointer) = pointer else {
                continue;
            };
            let label = format!("{label} {}", pointer.side.arrow());
            let task = waiting.task.clone();
            self.drawn_pointers
                .push((task.clone(), label.clone(), pointer.side));
            let workspace = workspace.downgrade();
            let drawn_h = self.drawn_h.clone();
            let rect = pointer.rect;
            elements.push(
                div()
                    .id(SharedString::from(format!("canvas-pointer-{task}")))
                    .debug_selector({
                        let task = task.clone();
                        move || format!("canvas-pointer-{task}")
                    })
                    .absolute()
                    .left(px(rect.x))
                    .top(px(rect.y))
                    .w(px(rect.w))
                    .h(px(rect.h))
                    .flex()
                    .items_center()
                    .justify_center()
                    .px_2()
                    .border_1()
                    .border_color(rgb(theme.agent_permission))
                    .rounded_full()
                    .bg(rgb(theme.header))
                    .shadow(vec![hard_shadow(rgba(0x0000_0066), 2.)])
                    .text_xs()
                    .text_color(rgb(theme.agent_permission))
                    .cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.hover)))
                    .occlude()
                    .tooltip(Tooltip::text(format!("Go to task {task}: it needs you")))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let _ = workspace.update(cx, |ws, cx| {
                            ws.canvas_go_to_task(&task, &drawn_h.borrow(), cx)
                        });
                    })
                    .child(div().min_w_0().truncate().child(label))
                    .into_any_element(),
            );
        }
        elements
    }

    /// The edge pointers drawn last: (task, label, side).
    pub fn drawn_pointers(&self) -> &[(String, String, Side)] {
        &self.drawn_pointers
    }
}
