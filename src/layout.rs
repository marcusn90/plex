use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// Identifies a panel in the layout. Assigned by the workspace.
pub type PanelId = usize;

/// Share of the layout width one widen/narrow step moves a panel's edge.
pub const RESIZE_STEP: f32 = 0.1;

/// Width share of the main panel in the `main_stack` layout.
pub const MAIN_WIDTH: f32 = 0.6;

/// Panels needed before `main_stack` is offered; with two it's just a 60 / 40 column preset.
pub const MAIN_STACK_MIN_PANELS: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Axis {
    // Children side by side (left | right).
    Horizontal,
    // Children on top of each other (top / bottom).
    Vertical,
}

/// Where a dragged panel lands relative to the target panel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Edge {
    Left,
    Right,
    Top,
    Bottom,
    // Swap places with the target.
    Center,
}

/// Binary split tree of panels.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Layout {
    Panel(PanelId),
    Split {
        // Stable id so a divider drag keeps resizing the same split.
        id: usize,
        axis: Axis,
        // Share of space given to `first`, in 0..1.
        ratio: f32,
        first: Box<Layout>,
        second: Box<Layout>,
    },
}

impl Layout {
    pub fn panel_ids(&self) -> Vec<PanelId> {
        match self {
            Layout::Panel(id) => vec![*id],
            Layout::Split { first, second, .. } => {
                let mut ids = first.panel_ids();
                ids.extend(second.panel_ids());
                ids
            }
        }
    }

    /// Splits the `target` panel, placing `panel` on the given edge of it.
    /// `Edge::Center` is not a split and does nothing here; use `swap`.
    pub fn insert(&mut self, target: PanelId, panel: PanelId, edge: Edge, split_id: usize) {
        match self {
            Layout::Panel(id) if *id == target => {
                let (axis, new_first) = match edge {
                    Edge::Left => (Axis::Horizontal, true),
                    Edge::Right => (Axis::Horizontal, false),
                    Edge::Top => (Axis::Vertical, true),
                    Edge::Bottom => (Axis::Vertical, false),
                    Edge::Center => return,
                };
                let (first, second) = if new_first {
                    (Layout::Panel(panel), Layout::Panel(target))
                } else {
                    (Layout::Panel(target), Layout::Panel(panel))
                };
                *self = Layout::Split {
                    id: split_id,
                    axis,
                    ratio: 0.5,
                    first: Box::new(first),
                    second: Box::new(second),
                };
            }
            Layout::Panel(_) => {}
            Layout::Split { first, second, .. } => {
                first.insert(target, panel, edge, split_id);
                second.insert(target, panel, edge, split_id);
            }
        }
    }

    /// Removes `panel`; its sibling takes over the parent split's space.
    /// Returns `None` when the removed panel was the only one.
    pub fn remove(self, panel: PanelId) -> Option<Layout> {
        match self {
            Layout::Panel(id) if id == panel => None,
            Layout::Panel(_) => Some(self),
            Layout::Split {
                id,
                axis,
                ratio,
                first,
                second,
            } => match (first.remove(panel), second.remove(panel)) {
                (Some(first), Some(second)) => Some(Layout::Split {
                    id,
                    axis,
                    ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    pub fn swap(&mut self, a: PanelId, b: PanelId) {
        match self {
            Layout::Panel(id) if *id == a => *id = b,
            Layout::Panel(id) if *id == b => *id = a,
            Layout::Panel(_) => {}
            Layout::Split { first, second, .. } => {
                first.swap(a, b);
                second.swap(a, b);
            }
        }
    }

    /// Moves `panel` next to `target` (or swaps them for `Edge::Center`).
    pub fn move_panel(
        self,
        panel: PanelId,
        target: PanelId,
        edge: Edge,
        split_id: usize,
    ) -> Layout {
        if panel == target {
            return self;
        }
        if edge == Edge::Center {
            let mut layout = self;
            layout.swap(panel, target);
            return layout;
        }
        // `panel != target`, so at least `target` survives the removal.
        let Some(mut layout) = self.clone().remove(panel) else {
            return self;
        };
        layout.insert(target, panel, edge, split_id);
        layout
    }

    pub fn contains(&self, panel: PanelId) -> bool {
        self.panel_ids().contains(&panel)
    }

    /// Panels on the other side of the split holding `panel`, in layout order: what sits right
    /// next to it. Empty when it's the only panel or not in the layout.
    pub fn neighbours(&self, panel: PanelId) -> Vec<PanelId> {
        let Layout::Split { first, second, .. } = self else {
            return Vec::new();
        };
        match (first.as_ref(), second.as_ref()) {
            (Layout::Panel(id), other) | (other, Layout::Panel(id)) if *id == panel => {
                other.panel_ids()
            }
            _ if first.contains(panel) => first.neighbours(panel),
            _ => second.neighbours(panel),
        }
    }

    /// Arranges `panels` side by side, left to right, with `widths` as their shares of the
    /// layout width (one per panel). `None` without panels.
    pub fn columns(
        panels: &[PanelId],
        widths: &[f32],
        split_id: &mut impl FnMut() -> usize,
    ) -> Option<Layout> {
        Layout::chain(panels, widths, Axis::Horizontal, split_id)
    }

    /// The first of `panels` as a wide column on the left (`MAIN_WIDTH`), the rest stacked top
    /// to bottom in equal rows on the right. `None` without panels.
    pub fn main_stack(panels: &[PanelId], split_id: &mut impl FnMut() -> usize) -> Option<Layout> {
        let (&main, rest) = panels.split_first()?;
        let Some(stack) = Layout::chain(rest, &vec![1.; rest.len()], Axis::Vertical, split_id)
        else {
            return Some(Layout::Panel(main));
        };
        Some(Layout::Split {
            id: split_id(),
            axis: Axis::Horizontal,
            ratio: MAIN_WIDTH,
            first: Box::new(Layout::Panel(main)),
            second: Box::new(stack),
        })
    }

    // `panels` one after another along `axis`, each taking its share of `sizes`.
    fn chain(
        panels: &[PanelId],
        sizes: &[f32],
        axis: Axis,
        split_id: &mut impl FnMut() -> usize,
    ) -> Option<Layout> {
        let (&panel, rest) = panels.split_first()?;
        if rest.is_empty() {
            return Some(Layout::Panel(panel));
        }
        // Chained to the right / bottom: each split gives `first` its share of what is left.
        let total: f32 = sizes.iter().sum();
        let second = Layout::chain(rest, &sizes[1..], axis, split_id)?;
        Some(Layout::Split {
            id: split_id(),
            axis,
            ratio: sizes[0] / total,
            first: Box::new(Layout::Panel(panel)),
            second: Box::new(second),
        })
    }

    /// Whether `panel` sits in a side-by-side split, i.e. its width can change.
    pub fn can_resize_width(&self, panel: PanelId) -> bool {
        match self {
            Layout::Panel(_) => false,
            Layout::Split {
                axis,
                first,
                second,
                ..
            } => {
                (*axis == Axis::Horizontal && self.contains(panel))
                    || first.can_resize_width(panel)
                    || second.can_resize_width(panel)
            }
        }
    }

    /// Widens (`delta > 0`) or narrows `panel` by `delta`, a share of the whole layout width, by
    /// moving the divider of its closest side-by-side split.
    pub fn resize_width(&mut self, panel: PanelId, delta: f32) {
        self.resize_width_in(panel, delta, 1.);
    }

    // `width` is this subtree's share of the layout width. Returns true once a split moved.
    fn resize_width_in(&mut self, panel: PanelId, delta: f32, width: f32) -> bool {
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = self
        else {
            return false;
        };
        let horizontal = *axis == Axis::Horizontal;
        let in_first = first.contains(panel);
        if !in_first && !second.contains(panel) {
            return false;
        }
        let (child, share) = if in_first {
            (first, *ratio)
        } else {
            (second, 1. - *ratio)
        };
        let child_width = if horizontal { width * share } else { width };
        // The closest split wins, so only the panel's direct neighbours give up space.
        if child.resize_width_in(panel, delta, child_width) {
            return true;
        }
        if !horizontal {
            return false;
        }
        // `delta` is relative to the whole layout; this split only spans `width` of it.
        let step = delta / width;
        *ratio = clamp_ratio(if in_first {
            *ratio + step
        } else {
            *ratio - step
        });
        true
    }

    /// Copy with panel ids replaced by their entry in `panels`, taking each entry once, and
    /// fresh split ids. Unmapped (or repeated) panels are dropped like `remove`; `None` when no
    /// panel is left. Used to restore a saved layout, which comes from an untrusted file.
    pub fn remap(
        &self,
        panels: &mut HashMap<PanelId, PanelId>,
        split_id: &mut impl FnMut() -> usize,
    ) -> Option<Layout> {
        match self {
            Layout::Panel(id) => panels.remove(id).map(Layout::Panel),
            Layout::Split {
                axis,
                ratio,
                first,
                second,
                ..
            } => match (
                first.remap(panels, split_id),
                second.remap(panels, split_id),
            ) {
                (Some(first), Some(second)) => Some(Layout::Split {
                    id: split_id(),
                    axis: *axis,
                    ratio: if ratio.is_nan() {
                        0.5
                    } else {
                        clamp_ratio(*ratio)
                    },
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            },
        }
    }

    pub fn set_ratio(&mut self, split: usize, new_ratio: f32) {
        if let Layout::Split {
            id,
            ratio,
            first,
            second,
            ..
        } = self
        {
            if *id == split {
                *ratio = clamp_ratio(new_ratio);
            } else {
                first.set_ratio(split, new_ratio);
                second.set_ratio(split, new_ratio);
            }
        }
    }
}

// Keeps both sides of a split usable; a fully collapsed panel can't be grabbed again.
fn clamp_ratio(ratio: f32) -> f32 {
    ratio.clamp(0.1, 0.9)
}

/// Column layouts offered for `count` panels: a name and each column's width share, left to
/// right. Empty below two panels.
pub fn column_presets(count: usize) -> Vec<(&'static str, Vec<f32>)> {
    if count < 2 {
        return Vec::new();
    }
    let mut presets = vec![("Equal width", vec![1. / count as f32; count])];
    match count {
        2 => presets.extend([
            ("60 / 40", vec![0.6, 0.4]),
            ("40 / 60", vec![0.4, 0.6]),
            ("75 / 25", vec![0.75, 0.25]),
            ("25 / 75", vec![0.25, 0.75]),
        ]),
        3 => presets.extend([
            ("50 / 25 / 25", vec![0.5, 0.25, 0.25]),
            ("25 / 50 / 25", vec![0.25, 0.5, 0.25]),
            ("25 / 25 / 50", vec![0.25, 0.25, 0.5]),
        ]),
        _ => {}
    }
    presets
}

/// Picks the drop edge from the pointer position relative to the target, both in 0..1.
pub fn drop_edge(x: f32, y: f32) -> Edge {
    if (0.25..=0.75).contains(&x) && (0.25..=0.75).contains(&y) {
        return Edge::Center;
    }
    // Closest edge wins.
    let distances = [
        (x, Edge::Left),
        (1. - x, Edge::Right),
        (y, Edge::Top),
        (1. - y, Edge::Bottom),
    ];
    distances
        .into_iter()
        .min_by(|a, b| a.0.total_cmp(&b.0))
        .map(|(_, edge)| edge)
        .unwrap_or(Edge::Center)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn split(id: usize, axis: Axis, first: Layout, second: Layout) -> Layout {
        Layout::Split {
            id,
            axis,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    #[test]
    fn insert_splits_target_on_edge() {
        let mut layout = Layout::Panel(1);
        layout.insert(1, 2, Edge::Right, 10);
        assert_eq!(
            layout,
            split(10, Axis::Horizontal, Layout::Panel(1), Layout::Panel(2))
        );

        layout.insert(2, 3, Edge::Top, 11);
        assert_eq!(
            layout,
            split(
                10,
                Axis::Horizontal,
                Layout::Panel(1),
                split(11, Axis::Vertical, Layout::Panel(3), Layout::Panel(2)),
            )
        );
        assert_eq!(layout.panel_ids(), vec![1, 3, 2]);
    }

    #[test]
    fn neighbours_are_the_other_side_of_the_split() {
        // 1 | (2 / (3 | 4))
        let layout = split(
            10,
            Axis::Horizontal,
            Layout::Panel(1),
            split(
                11,
                Axis::Vertical,
                Layout::Panel(2),
                split(12, Axis::Horizontal, Layout::Panel(3), Layout::Panel(4)),
            ),
        );
        assert_eq!(layout.neighbours(1), vec![2, 3, 4]);
        assert_eq!(layout.neighbours(2), vec![3, 4]);
        assert_eq!(layout.neighbours(3), vec![4]);
        assert_eq!(layout.neighbours(4), vec![3]);
        assert!(layout.neighbours(5).is_empty());
        assert!(Layout::Panel(1).neighbours(1).is_empty());
    }

    #[test]
    fn remove_collapses_parent_split() {
        let layout = split(
            10,
            Axis::Horizontal,
            Layout::Panel(1),
            split(11, Axis::Vertical, Layout::Panel(2), Layout::Panel(3)),
        );
        let layout = layout.remove(2).unwrap();
        assert_eq!(
            layout,
            split(10, Axis::Horizontal, Layout::Panel(1), Layout::Panel(3))
        );
        assert_eq!(Layout::Panel(1).remove(1), None);
    }

    #[test]
    fn move_panel_to_edge_and_center() {
        let layout = split(10, Axis::Horizontal, Layout::Panel(1), Layout::Panel(2));

        // Dragging 1 under 2 leaves a single vertical split.
        let moved = layout.clone().move_panel(1, 2, Edge::Bottom, 11);
        assert_eq!(
            moved,
            split(11, Axis::Vertical, Layout::Panel(2), Layout::Panel(1))
        );

        let swapped = layout.clone().move_panel(1, 2, Edge::Center, 11);
        assert_eq!(
            swapped,
            split(10, Axis::Horizontal, Layout::Panel(2), Layout::Panel(1))
        );

        assert_eq!(layout.clone().move_panel(1, 1, Edge::Left, 11), layout);
    }

    #[test]
    fn set_ratio_is_clamped() {
        let mut layout = split(10, Axis::Horizontal, Layout::Panel(1), Layout::Panel(2));
        layout.set_ratio(10, 0.99);
        let Layout::Split { ratio, .. } = layout else {
            unreachable!()
        };
        assert_eq!(ratio, 0.9);
    }

    fn ratio(layout: &Layout) -> f32 {
        let Layout::Split { ratio, .. } = layout else {
            unreachable!()
        };
        *ratio
    }

    fn assert_close(a: f32, b: f32) {
        assert!((a - b).abs() < 1e-4, "{a} != {b}");
    }

    #[test]
    fn resize_width_moves_closest_side_by_side_split() {
        // 1 | (2 / 3): both 2 and 3 are resized by the root split.
        let mut layout = split(
            10,
            Axis::Horizontal,
            Layout::Panel(1),
            split(11, Axis::Vertical, Layout::Panel(2), Layout::Panel(3)),
        );
        layout.resize_width(1, RESIZE_STEP);
        assert_close(ratio(&layout), 0.6);
        layout.resize_width(3, RESIZE_STEP);
        assert_close(ratio(&layout), 0.5);
        assert!(layout.can_resize_width(3));

        // Clamped so the other side stays grabbable.
        for _ in 0..10 {
            layout.resize_width(2, RESIZE_STEP);
        }
        assert_close(ratio(&layout), 0.1);
    }

    #[test]
    fn resize_width_step_is_share_of_whole_layout() {
        // 1 | (2 | 3): the inner split spans half the width, so a 10% step is 0.2 of it.
        let mut layout = split(
            10,
            Axis::Horizontal,
            Layout::Panel(1),
            split(11, Axis::Horizontal, Layout::Panel(2), Layout::Panel(3)),
        );
        layout.resize_width(3, RESIZE_STEP);
        let Layout::Split { second, .. } = &layout else {
            unreachable!()
        };
        assert_close(ratio(&layout), 0.5);
        assert_close(ratio(second), 0.3);
    }

    #[test]
    fn stacked_panels_cannot_resize_width() {
        let mut layout = split(10, Axis::Vertical, Layout::Panel(1), Layout::Panel(2));
        assert!(!layout.can_resize_width(1));
        layout.resize_width(1, RESIZE_STEP);
        assert_close(ratio(&layout), 0.5);
        assert!(!Layout::Panel(1).can_resize_width(1));
    }

    #[test]
    fn columns_get_requested_widths() {
        let mut next = 10;
        let mut split_id = || {
            next += 1;
            next
        };
        let layout = Layout::columns(&[1, 2, 3], &[0.25, 0.5, 0.25], &mut split_id).unwrap();
        assert_eq!(layout.panel_ids(), vec![1, 2, 3]);
        let Layout::Split { axis, second, .. } = &layout else {
            unreachable!()
        };
        assert_eq!(*axis, Axis::Horizontal);
        assert_close(ratio(&layout), 0.25);
        // 0.5 of the remaining 0.75.
        assert_close(ratio(second), 2. / 3.);

        assert_eq!(
            Layout::columns(&[1], &[1.], &mut split_id),
            Some(Layout::Panel(1))
        );
        assert_eq!(Layout::columns(&[], &[], &mut split_id), None);
    }

    #[test]
    fn remap_renumbers_and_drops_unmapped_panels() {
        // 1 | (2 / 1): the repeated 1 and the unmapped 3 are dropped.
        let mut layout = split(
            10,
            Axis::Horizontal,
            Layout::Panel(1),
            split(
                11,
                Axis::Vertical,
                Layout::Panel(2),
                split(12, Axis::Vertical, Layout::Panel(1), Layout::Panel(3)),
            ),
        );
        layout.set_ratio(10, 0.3);
        let mut panels = HashMap::from([(1, 5), (2, 6)]);
        let mut next = 100;
        let mut split_id = || {
            next += 1;
            next
        };
        let remapped = layout.remap(&mut panels, &mut split_id).unwrap();
        let Layout::Split {
            id,
            ratio,
            first,
            second,
            ..
        } = remapped
        else {
            unreachable!()
        };
        assert_eq!(id, 101);
        assert_close(ratio, 0.3);
        assert_eq!(*first, Layout::Panel(5));
        assert_eq!(*second, Layout::Panel(6));
        assert!(panels.is_empty());

        assert_eq!(
            Layout::Panel(1).remap(&mut HashMap::new(), &mut split_id),
            None
        );
    }

    #[test]
    fn presets_match_panel_count() {
        assert!(column_presets(1).is_empty());
        for count in 2..=6 {
            let presets = column_presets(count);
            assert_eq!(presets[0].0, "Equal width");
            for (name, widths) in presets {
                assert_eq!(widths.len(), count, "{name}");
                assert_close(widths.iter().sum(), 1.);
            }
        }
    }

    #[test]
    fn main_stack_puts_first_panel_left_and_stacks_the_rest() {
        let mut next = 100;
        let mut split_id = || {
            next += 1;
            next
        };
        let layout = Layout::main_stack(&[1, 2, 3, 4], &mut split_id).unwrap();
        assert_eq!(layout.panel_ids(), vec![1, 2, 3, 4]);
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = &layout
        else {
            panic!("not a split");
        };
        assert_eq!(*axis, Axis::Horizontal);
        assert_close(*ratio, MAIN_WIDTH);
        assert_eq!(**first, Layout::Panel(1));
        // Right column: 2 / (3 / 4), each a third of the height.
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = &**second
        else {
            panic!("right side is not a split");
        };
        assert_eq!(*axis, Axis::Vertical);
        assert_close(*ratio, 1. / 3.);
        assert_eq!(**first, Layout::Panel(2));
        let Layout::Split {
            axis,
            ratio,
            first,
            second,
            ..
        } = &**second
        else {
            panic!("lower stack is not a split");
        };
        assert_eq!(*axis, Axis::Vertical);
        assert_close(*ratio, 0.5);
        assert_eq!(**first, Layout::Panel(3));
        assert_eq!(**second, Layout::Panel(4));

        // Fewer panels still give a valid tree.
        let two = Layout::main_stack(&[1, 2], &mut split_id).unwrap();
        assert_eq!(two.panel_ids(), vec![1, 2]);
        assert_eq!(
            Layout::main_stack(&[7], &mut split_id),
            Some(Layout::Panel(7))
        );
        assert_eq!(Layout::main_stack(&[], &mut split_id), None);
    }

    #[test]
    fn drop_edge_picks_closest_edge_or_center() {
        assert_eq!(drop_edge(0.5, 0.5), Edge::Center);
        assert_eq!(drop_edge(0.05, 0.5), Edge::Left);
        assert_eq!(drop_edge(0.95, 0.4), Edge::Right);
        assert_eq!(drop_edge(0.5, 0.1), Edge::Top);
        assert_eq!(drop_edge(0.6, 0.9), Edge::Bottom);
    }
}
