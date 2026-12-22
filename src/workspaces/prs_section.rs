//! The sidebar's PRs section (docs/GITHUB.md, "Tracked PRs"): a workspace's tracked PRs and
//! stacks, a row each with its branch, changes, PR badge or stack button, what it's related to,
//! and its actions (open its PR panel, Update from main, pull, untrack); a stack expands to its
//! parts.

use gpui::{AnyElement, Context, Div, FontWeight, SharedString, Stateful, div, prelude::*, rgb};

use super::{
    SidebarAction, TREE_ICON_SIZE, Workspaces, section_heading, tree_icon_slot, tree_indent,
};
use crate::diff_counts;
use crate::icon::{Icon, icon, icon_button};
use crate::paths::folder_name;
use crate::pr_status::{self, PrStatus};
use crate::stack::StackPart;
use crate::stack_updates;
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_prs::{Tracked, TrackedPr};

/// Collapse key of the section heading.
pub const PRS_KEY: &str = "prs";

impl Workspaces {
    /// Workspace `ix`'s PRs section: its heading, then unless collapsed a row per tracked PR or
    /// stack.
    pub(super) fn render_sidebar_prs(&self, ix: usize, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let workspace = self.entries[ix].workspace.clone();
        let ws = workspace.read(cx);
        let rows: Vec<Tracked> = ws.tracked_prs().to_vec();
        let collapsed = ws.is_collapsed(PRS_KEY);
        let merged = rows.iter().any(|row| ws.tracked_closed(row, cx));
        let mut out = vec![self.render_sidebar_prs_heading(ix, collapsed, merged, cx)];
        if collapsed {
            return out;
        }
        if rows.is_empty() {
            let theme = Theme::get(cx);
            out.push(
                div()
                    .debug_selector(move || format!("sidebar-prs-empty-{ix}"))
                    .pl(tree_indent(1))
                    .pr_2()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child("PRs you make or add show here")
                    .into_any_element(),
            );
        }
        for (r, row) in rows.into_iter().enumerate() {
            out.extend(self.render_sidebar_pr(ix, r, row, cx));
        }
        out
    }

    fn render_sidebar_prs_heading(
        &self,
        ix: usize,
        collapsed: bool,
        merged: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let add = format!("sidebar-prs-add-{ix}");
        let remove = format!("sidebar-prs-remove-merged-{ix}");
        section_heading("PRs", false, &theme)
            .debug_selector(move || format!("sidebar-prs-{ix}"))
            .when(merged, |this| {
                this.child(
                    div()
                        .id(SharedString::from(remove.clone()))
                        .debug_selector(move || remove.clone())
                        .flex_none()
                        .cursor_pointer()
                        .font_weight(FontWeight::NORMAL)
                        .text_color(rgb(theme.accent))
                        .hover(|style| style.underline())
                        .tooltip(Tooltip::text(
                            "Stop tracking the PRs and stacks that are all merged or closed \
                            (nothing on GitHub changes)",
                        ))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let workspace = this.entries[ix].workspace.clone();
                            workspace.update(cx, |ws, cx| ws.untrack_merged(cx));
                        }))
                        .child("Remove merged"),
                )
            })
            .child(
                icon_button(
                    SharedString::from(add.clone()),
                    Icon::Plus,
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || add.clone())
                .tooltip(Tooltip::text(
                    "Add from GitHub: pick open PRs (a whole stack too) to track here",
                ))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.activate(ix, window, cx);
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| ws.open_pr_picker(window, cx));
                })),
            )
            .child(self.render_collapse_button(
                ix,
                format!("sidebar-collapse-prs-{ix}"),
                PRS_KEY.to_string(),
                collapsed,
                cx,
            ))
            .into_any_element()
    }

    /// Row `r` of workspace `ix`'s tracked PRs (`row`), then its parts when it's an expanded
    /// stack. Selected as `sidebar-pr-{ix}-{r}`, its parts' and buttons' after it.
    fn render_sidebar_pr(
        &self,
        ix: usize,
        r: usize,
        row: Tracked,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let compact = self.sidebar_compact;
        let workspace = self.entries[ix].workspace.clone();
        let ws = workspace.read(cx);
        let Some(top) = row.top().cloned() else {
            return Vec::new();
        };
        let selector = format!("sidebar-pr-{ix}-{r}");
        let statuses: Vec<PrStatus> = (row.prs.iter())
            .map(|pr| ws.tracked_status(pr, cx))
            .collect();
        let closed = ws.tracked_closed(&row, cx);
        let worktree = ws.tracked_worktree(&top);
        let task = ws.tracked_task(&top).map(str::to_string);
        let plan = ws.tracked_plan(&row, cx);
        let updates = ws.stack_updates().clone();
        let counts_entity = ws.diff_counts().clone();
        let expanded = row.is_stack() && ws.tracked_expanded(&row.id());
        let id = row.id();
        // The top branch's changes, where it's checked out.
        let counts = (worktree.as_ref()).and_then(|worktree| {
            let counts = ws.diff_counts().read(cx);
            let vs_task = counts.vs_task(worktree).map(str::to_string);
            Some((counts.get(worktree)?, vs_task))
        });
        let names: Vec<String> = (row.prs.iter())
            .map(|pr| format!("#{} {}", pr.number, pr.branch))
            .collect();
        let tooltip = match row.is_stack() {
            true => format!(
                "Stack in {}, bottom first:\n{}\n\nClick to show its PRs",
                folder_name(&top.local),
                names.join("\n")
            ),
            false => format!(
                "PR #{} of {} ({} → {})\n\nClick to open its PR panel",
                top.number, top.repo, top.branch, top.base
            ),
        };
        let key = plan.as_ref().map(|plan| plan.key());
        let running = (key.as_deref())
            .and_then(|key| updates.read(cx).run(key))
            .is_some_and(|run| !run.finished());
        let behind = (key.as_deref())
            .and_then(|key| updates.read(cx).plan_behind(key))
            .map(str::to_string);
        let base = (plan.as_ref())
            .map(|plan| updates.read(cx).base_name(plan))
            .unwrap_or_else(|| "main".to_string());

        let badge = (!row.is_stack()).then(|| {
            let selector = format!("{selector}-badge");
            let (pr, status) = (top.clone(), statuses[0].clone());
            let badge = match &status {
                PrStatus::Pr(found) => {
                    pr_status::badge(SharedString::from(selector.clone()), found, &theme)
                        .tooltip(Tooltip::text(pr_status::tooltip(found)))
                }
                _ => pr_status::part_badge(
                    SharedString::from(selector.clone()),
                    &tracked_part(&pr, 0),
                    status,
                    &theme,
                )
                .unwrap_or_else(|| div().id(SharedString::from(selector.clone())))
                .tooltip(Tooltip::text(format!(
                    "PR #{} (not looked up yet)",
                    pr.number
                ))),
            };
            badge
                .debug_selector(move || selector.clone())
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.open_tracked(ix, &pr, window, cx);
                }))
        });
        let stack = row.is_stack().then(|| {
            let selector = format!("{selector}-stack");
            let parts: Vec<(StackPart, PrStatus)> = (row.prs.iter().enumerate())
                .map(|(n, pr)| (tracked_part(pr, n), statuses[n].clone()))
                .collect();
            let id = id.clone();
            pr_status::stack_button(selector.clone(), parts.len(), &theme)
                .hoverable_tooltip(pr_status::stack_popover(format!("{selector}-part"), parts))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let workspace = this.entries[ix].workspace.clone();
                    workspace.update(cx, |ws, cx| ws.toggle_tracked_expanded(&id, cx));
                }))
        });
        // What it's related to: the task whose branch it is, else the worktree it's checked out in.
        let related = match (&task, &worktree) {
            (Some(task), _) => {
                let selector = format!("{selector}-task");
                let task = task.clone();
                Some(
                    related_chip(selector, Icon::Task, task.clone(), &theme)
                        .tooltip(Tooltip::text(format!("Task {task}: open it")))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.activate(ix, window, cx);
                            let workspace = this.entries[ix].workspace.clone();
                            workspace.update(cx, |ws, cx| ws.open_task(&task, window, cx));
                        })),
                )
            }
            (None, Some(worktree)) if !row.is_stack() => {
                let selector = format!("{selector}-worktree");
                let name = folder_name(worktree);
                let pr = top.clone();
                Some(
                    related_chip(selector, Icon::GitBranch, name.clone(), &theme)
                        .tooltip(Tooltip::text(format!(
                            "Checked out in worktree {name}: open its PR panel"
                        )))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.open_tracked(ix, &pr, window, cx);
                        })),
                )
            }
            _ => None,
        };
        let update = (key.clone()).filter(|_| !running && !compact).map(|key| {
            let selector = format!("{selector}-update");
            let (color, tip) = match &behind {
                Some(base) => (
                    theme.warning,
                    format!(
                        "Behind {base}: merge {base} up the stack, bottom first, and push each \
                        branch"
                    ),
                ),
                None => (
                    theme.text_muted,
                    format!("Update from {base}: merge {base} into it (up the stack, bottom first) and push"),
                ),
            };
            let updates = updates.clone();
            icon_button(SharedString::from(selector.clone()), Icon::GitMerge, color, &theme)
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(tip))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx))
                })
        });
        let open = (!compact).then(|| {
            let selector = format!("{selector}-open");
            let pr = top.clone();
            let tip = match &worktree {
                Some(_) => format!("Open the PR panel of #{}", pr.number),
                None => format!(
                    "Open #{} on GitHub (its branch isn't checked out here)",
                    pr.number
                ),
            };
            icon_button(
                SharedString::from(selector.clone()),
                match &worktree {
                    Some(_) => Icon::GitPullRequest,
                    None => Icon::ExternalLink,
                },
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(tip))
            .on_click(cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                this.open_tracked(ix, &pr, window, cx);
            }))
        });
        let untrack = (!compact).then(|| {
            let selector = format!("{selector}-untrack");
            icon_button(
                SharedString::from(selector.clone()),
                Icon::Close,
                theme.text_muted,
                &theme,
            )
            .debug_selector(move || selector.clone())
            .tooltip(Tooltip::text(
                "Stop tracking (nothing on GitHub or in git changes)",
            ))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                let workspace = this.entries[ix].workspace.clone();
                workspace.update(cx, |ws, cx| ws.untrack(r, cx));
            }))
        });
        let mut items = vec![(
            format!("Open PR #{}", top.number),
            "",
            SidebarAction::OpenTrackedPr(top.clone()),
        )];
        if let Some(key) = key.clone().filter(|_| !running) {
            items.push((
                format!("Update from {base}"),
                "",
                SidebarAction::UpdateTracked(key),
            ));
        }
        if let Some(worktree) = &worktree {
            let counts = counts_entity.read(cx);
            if let Some((_, behind)) = counts
                .behind(worktree)
                .filter(|_| !counts.pulling(worktree))
            {
                items.push((
                    format!("Pull (↓{behind} from origin)"),
                    "",
                    SidebarAction::Pull(worktree.clone()),
                ));
            }
        }
        items.push(("Stop tracking".to_string(), "", SidebarAction::Untrack(r)));
        let menu = self.render_sidebar_menu_button(
            ix,
            format!("{selector}-menu"),
            "PR actions: open its PR panel, update it from main, pull it, stop tracking it",
            items,
            cx,
        );
        let label = selector.clone() + "-label";
        let heading = div()
            .flex()
            .items_center()
            .gap_1()
            .pt_1()
            .pl(tree_indent(1))
            .pr_2()
            .text_xs()
            .text_color(rgb(if closed { theme.text_muted } else { theme.text }))
            .child(
                tree_icon_slot().child(
                    icon(if row.is_stack() {
                        Icon::Layers
                    } else {
                        Icon::GitPullRequest
                    })
                    .size(TREE_ICON_SIZE)
                    .text_color(rgb(theme.text_muted)),
                ),
            )
            .child(
                div()
                    .debug_selector(move || label.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(format!("{} · {}", folder_name(&top.local), top.branch)),
            )
            .children(counts.and_then(|(counts, vs_task)| {
                let selector = format!("{selector}-diff");
                Some(
                    diff_counts::label(&counts, &theme)?
                        .id(SharedString::from(selector.clone()))
                        .debug_selector(move || selector.clone())
                        .tooltip(Tooltip::text(diff_counts::tooltip(
                            &counts,
                            vs_task.as_deref(),
                        ))),
                )
            }))
            .children(
                (!compact)
                    .then(|| {
                        let worktree = worktree.as_ref()?;
                        diff_counts::render_behind(
                            &counts_entity,
                            worktree,
                            &format!("{selector}-behind-origin"),
                            &theme,
                            cx,
                        )
                    })
                    .flatten(),
            )
            .children(badge)
            .children(stack)
            .children(related)
            .children(update)
            .children(open)
            .child(menu)
            .children(untrack);
        let merged_note = closed.then(|| {
            let selector = format!("{selector}-merged");
            let word = match statuses
                .iter()
                .all(|status| matches!(status, PrStatus::Pr(pr) if pr.state == "MERGED"))
            {
                true => "Merged",
                false => "Closed",
            };
            div()
                .debug_selector(move || selector)
                .pl(tree_indent(2))
                .text_xs()
                .text_color(rgb(theme.pr_merged))
                .child(format!("{word}: stop tracking it with ×"))
        });
        let run = key.as_deref().and_then(|key| {
            stack_updates::render_plan(&updates, key, &format!("{selector}-run"), &theme, cx)
        });
        let pr = top.clone();
        let toggle = id.clone();
        let stacked = row.is_stack();
        let mut out = vec![
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.sidebar_hover)))
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if stacked {
                        let workspace = this.entries[ix].workspace.clone();
                        workspace.update(cx, |ws, cx| ws.toggle_tracked_expanded(&toggle, cx));
                    } else {
                        this.open_tracked(ix, &pr, window, cx);
                    }
                }))
                .child(heading)
                .children(merged_note)
                .children(run.map(|run| div().pl(tree_indent(2)).pr_2().text_xs().child(run)))
                .into_any_element(),
        ];
        if expanded {
            // Top first, as the stack's popover lists them.
            for (n, pr) in row.prs.iter().enumerate().rev() {
                out.push(self.render_sidebar_pr_part(ix, r, n, pr, statuses[n].clone(), cx));
            }
        }
        out
    }

    /// Part `n` (bottom first) of expanded stack row `r`: its branch and badge; a click opens
    /// its PR panel.
    fn render_sidebar_pr_part(
        &self,
        ix: usize,
        r: usize,
        n: usize,
        pr: &TrackedPr,
        status: PrStatus,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let ws = self.entries[ix].workspace.read(cx);
        let worktree = ws.tracked_worktree(pr);
        let counts = ws.diff_counts().clone();
        let selector = format!("sidebar-pr-{ix}-{r}-part-{n}");
        let badge = pr_status::part_badge(
            SharedString::from(format!("{selector}-badge")),
            &tracked_part(pr, n),
            status.clone(),
            &theme,
        )
        .map(|badge| {
            let selector = format!("{selector}-badge");
            badge
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(pr_status::part_tooltip(
                    &tracked_part(pr, n),
                    &status,
                )))
        });
        let behind = (worktree.as_ref()).and_then(|worktree| {
            diff_counts::render_behind(
                &counts,
                worktree,
                &format!("{selector}-behind-origin"),
                &theme,
                cx,
            )
        });
        let open = pr.clone();
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector.clone())
            .flex()
            .items_center()
            .gap_1()
            .pl(tree_indent(2))
            .pr_2()
            .rounded_sm()
            .text_xs()
            .cursor_pointer()
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.bg(rgb(theme.sidebar_hover)))
            .tooltip(Tooltip::text(match &worktree {
                Some(_) => format!("{}: open its PR panel", pr.branch),
                None => format!(
                    "{}: open its PR on GitHub (not checked out here)",
                    pr.branch
                ),
            }))
            .on_click(
                cx.listener(move |this, _, window, cx| this.open_tracked(ix, &open, window, cx)),
            )
            .child(div().flex_1().min_w_0().truncate().child(pr.branch.clone()))
            .children(behind)
            .children(badge)
            .into_any_element()
    }

    /// Switches to workspace `ix` and opens tracked `pr`'s PR panel (or its page on GitHub).
    pub(super) fn open_tracked(
        &mut self,
        ix: usize,
        pr: &TrackedPr,
        window: &mut gpui::Window,
        cx: &mut Context<Self>,
    ) {
        self.activate(ix, window, cx);
        let workspace = self.entries[ix].workspace.clone();
        workspace.update(cx, |ws, cx| ws.open_tracked_pr(pr, window, cx));
    }
}

/// Tracked `pr` as part `n` of its stack, for the PR badge and stack popover.
fn tracked_part(pr: &TrackedPr, n: usize) -> StackPart {
    StackPart {
        name: format!("Part {}", n + 1),
        branch: pr.branch.clone(),
        pr: Some(pr.number),
        url: pr.url.clone(),
        ..StackPart::default()
    }
}

/// A small link to what a tracked PR is related to: an icon and `label`.
fn related_chip(selector: String, which: Icon, label: String, theme: &Theme) -> Stateful<Div> {
    div()
        .id(SharedString::from(selector.clone()))
        .debug_selector(move || selector)
        .flex()
        .flex_none()
        .items_center()
        .gap_0p5()
        .px_0p5()
        .rounded_sm()
        .cursor_pointer()
        .text_color(rgb(theme.text_muted))
        .hover(|style| style.bg(rgb(theme.border)))
        .child(
            icon(which)
                .size(TREE_ICON_SIZE)
                .text_color(rgb(theme.text_muted)),
        )
        .child(label)
}
