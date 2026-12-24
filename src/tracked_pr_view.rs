//! Tracked PR panel: a tracked PR or stack's overview (docs/GITHUB.md, "Tracked PRs"): its
//! PRs bottom first with their changes and where they're checked out, its agent, and its
//! walkthrough. Reads the workspace when drawn; what it does goes back as events.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, KeyDownEvent, Rems,
    SharedString, WeakEntity, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_counts::{self, DiffCounts};
use crate::icon::{Icon, icon, icon_button};
use crate::panel::PanelType;
use crate::paths::folder_name;
use crate::pr_status::{self, PrStatus, PrStatuses};
use crate::stack::StackPart;
use crate::stack_updates::{self, StackUpdates};
use crate::task_view::{
    AnswerClaude, FocusAgent, OpenInWorktree, OpenPr, OpenWalkthrough, StopWalkthrough,
    WalkMeThrough, generating_walkthrough, open_button, render_live,
};
use crate::text_input::{self, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;
use crate::tracked_prs::{Tracked, TrackedPr};
use crate::walkthrough_view::Subject;
use crate::workspace::Workspace;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);

/// Panels a PR's row of icons opens in its worktree.
const PR_OPENS: [PanelType; 4] = [
    PanelType::Diff,
    PanelType::Review,
    PanelType::Claude,
    PanelType::PullRequest,
];

/// Emitted by its "Ask agent…" box: the workspace asks the row's agent (`ask_tracked`).
pub struct AskTracked {
    pub row: String,
    pub text: String,
}

pub struct TrackedPrView {
    // Read when drawing: the row, its PRs' state, its agent.
    workspace: WeakEntity<Workspace>,
    // `Tracked::id` of the row shown.
    row: String,
    ask_open: bool,
    ask_input: Entity<TextInput>,
    // The free answer box of its agent's question, by the agent's worktree.
    answer_inputs: HashMap<PathBuf, Entity<TextInput>>,
    focus_handle: FocusHandle,
}

impl EventEmitter<AskTracked> for TrackedPrView {}
impl EventEmitter<OpenInWorktree> for TrackedPrView {}
impl EventEmitter<OpenPr> for TrackedPrView {}
impl EventEmitter<FocusAgent> for TrackedPrView {}
impl EventEmitter<AnswerClaude> for TrackedPrView {}
impl EventEmitter<WalkMeThrough> for TrackedPrView {}
impl EventEmitter<StopWalkthrough> for TrackedPrView {}
impl EventEmitter<OpenWalkthrough> for TrackedPrView {}

impl TrackedPrView {
    /// The overview of `workspace`'s tracked row `row` (`Tracked::id`), drawn again as the
    /// workspace and its PRs' state (its `PrStatuses`, `DiffCounts`, `StackUpdates`) change.
    pub fn new(
        workspace: &Entity<Workspace>,
        (statuses, counts, updates): (Entity<PrStatuses>, Entity<DiffCounts>, Entity<StackUpdates>),
        row: String,
        cx: &mut Context<Self>,
    ) -> Self {
        // Not read here: made while the workspace is being updated.
        cx.observe(workspace, |_, _, cx| cx.notify()).detach();
        cx.observe(&statuses, |_, _, cx| cx.notify()).detach();
        cx.observe(&counts, |_, _, cx| cx.notify()).detach();
        cx.observe(&updates, |_, _, cx| cx.notify()).detach();
        Self {
            workspace: workspace.downgrade(),
            row,
            ask_open: false,
            ask_input: cx.new(|cx| TextInput::new(false, "What should the agent do?", cx)),
            answer_inputs: HashMap::new(),
            focus_handle: cx.focus_handle(),
        }
    }

    /// `Tracked::id` of the row it shows.
    pub fn row(&self) -> &str {
        &self.row
    }

    /// Opens the "Ask agent…" box, focused.
    pub fn start_ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ask_open = true;
        self.ask_input
            .update(cx, |input, cx| input.set_text("", cx));
        window.focus(&self.ask_input.read(cx).focus_handle(cx));
        cx.notify();
    }

    // Sends what's typed in the "Ask agent…" box to the row's agent.
    fn send_ask(&mut self, cx: &mut Context<Self>) {
        let text = self.ask_input.read(cx).text().trim().to_string();
        if text.is_empty() {
            return;
        }
        self.ask_open = false;
        cx.emit(AskTracked {
            row: self.row.clone(),
            text,
        });
        cx.notify();
    }

    fn render_header(
        &self,
        row: &Tracked,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let Some(top) = row.top().cloned() else {
            return div().into_any_element();
        };
        // What it shows of the workspace first: the buttons below borrow `cx` mutably.
        let ws = workspace.read(cx);
        let statuses: Vec<PrStatus> = (row.prs.iter())
            .map(|pr| ws.tracked_status(pr, cx))
            .collect();
        let worktree = ws.tracked_worktree(&top);
        let plan = ws.tracked_plan(row, cx);
        let updates = ws.stack_updates().clone();
        let pull = (worktree.as_ref()).and_then(|worktree| {
            diff_counts::render_behind(
                ws.diff_counts(),
                worktree,
                "tracked-pr-behind-origin",
                &theme,
                cx,
            )
        });
        let closed = ws.tracked_closed(row, cx);
        let badge = (!row.is_stack()).then(|| {
            let part = tracked_part(&top, 0);
            let status = statuses[0].clone();
            let tooltip = pr_status::part_tooltip(&part, &status);
            let open = worktree.clone();
            let branch = top.branch.clone();
            let url = top.url.clone();
            pr_status::part_badge("tracked-pr-badge", &part, status, &theme)
                .unwrap_or_else(|| div().id("tracked-pr-badge"))
                .debug_selector(|| "tracked-pr-badge".into())
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |_, _, _, cx| match &open {
                    Some(dir) => cx.emit(OpenPr {
                        worktree: dir.clone(),
                        branch: Some(branch.clone()),
                    }),
                    None => cx.open_url(&url),
                }))
        });
        let stack = row.is_stack().then(|| {
            let parts: Vec<(StackPart, PrStatus)> = (row.prs.iter().enumerate())
                .map(|(n, pr)| (tracked_part(pr, n), statuses[n].clone()))
                .collect();
            pr_status::stack_button("tracked-pr-stack".into(), parts.len(), &theme)
                .hoverable_tooltip(pr_status::stack_popover(
                    "tracked-pr-stack-part".into(),
                    parts,
                ))
        });
        let github = (!top.url.is_empty()).then(|| {
            let url = top.url.clone();
            icon_button(
                "tracked-pr-github",
                Icon::ExternalLink,
                theme.text_muted,
                &theme,
            )
            .debug_selector(|| "tracked-pr-github".into())
            .tooltip(Tooltip::text(format!("Open PR #{} on GitHub", top.number)))
            .on_click(move |_, _, cx| cx.open_url(&url))
        });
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
        let update = key.clone().filter(|_| !running).map(|key| {
            let (color, label, tip) = match &behind {
                Some(base) => (
                    theme.warning,
                    format!("Behind {base}"),
                    format!(
                        "Behind {base}: merge {base} up the stack, bottom first, and push each \
                        branch"
                    ),
                ),
                None => (
                    theme.text_muted,
                    format!("Update from {base}"),
                    format!(
                        "Update from {base}: merge {base} into it (up the stack, bottom first) \
                        and push"
                    ),
                ),
            };
            let updates = updates.clone();
            div()
                .id("tracked-pr-update")
                .debug_selector(|| "tracked-pr-update".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(color))
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(tip))
                .child(icon(Icon::GitMerge).text_color(rgb(color)))
                .child(label)
                .on_click(move |_, _, cx| {
                    updates.update(cx, |updates, cx| updates.ask_confirm(&key, true, cx))
                })
        });
        let run = (key.as_deref()).and_then(|key| {
            stack_updates::render_plan(&updates, key, "tracked-pr-run", &theme, cx)
        });
        let closed = closed.then(|| {
            let merged = (statuses.iter())
                .all(|status| matches!(status, PrStatus::Pr(pr) if pr.state == "MERGED"));
            div()
                .debug_selector(|| "tracked-pr-merged".into())
                .text_color(rgb(theme.pr_merged))
                .child(match merged {
                    true => "Merged: stop tracking it in the sidebar row's ⋮ menu",
                    false => "Closed: stop tracking it in the sidebar row's ⋮ menu",
                })
        });
        let title = format!("{} · {}", folder_name(&top.local), top.branch);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(
                        icon(if row.is_stack() {
                            Icon::Layers
                        } else {
                            Icon::GitPullRequest
                        })
                        .text_color(rgb(theme.text_muted)),
                    )
                    .child(
                        div()
                            .id("tracked-pr-title")
                            .debug_selector(|| "tracked-pr-title".into())
                            .min_w_0()
                            .truncate()
                            .text_color(rgb(theme.text_bright))
                            .tooltip(Tooltip::text(format!(
                                "{} ({}), branch {}",
                                folder_name(&top.local),
                                top.repo,
                                top.branch
                            )))
                            .child(title),
                    )
                    .children(badge)
                    .children(stack)
                    .children(github)
                    .children(update)
                    .children(pull),
            )
            .children(closed)
            .children(run)
            .into_any_element()
    }

    /// PR `n` (bottom first) of `row`: its badge, branch → base, title, changes, where it's
    /// checked out and the icons opening its worktree's panels.
    fn render_pr(
        &self,
        row: &Tracked,
        n: usize,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let pr = &row.prs[n];
        let selector = format!("tracked-pr-row-{n}");
        let ws = workspace.read(cx);
        let status = ws.tracked_status(pr, cx);
        let worktree = ws.tracked_worktree(pr);
        let counts = (worktree.as_ref()).and_then(|worktree| {
            let counts = ws.diff_counts().read(cx);
            let vs_task = counts.vs_task(worktree).map(str::to_string);
            let found = counts.get(worktree)?;
            let selector = format!("{selector}-diff");
            Some(
                diff_counts::label(&found, &theme)?
                    .id(SharedString::from(selector.clone()))
                    .debug_selector(move || selector.clone())
                    .tooltip(Tooltip::text(diff_counts::tooltip(
                        &found,
                        vs_task.as_deref(),
                    ))),
            )
        });
        let part = tracked_part(pr, n);
        let badge = {
            let selector = format!("{selector}-badge");
            let tooltip = pr_status::part_tooltip(&part, &status);
            let open = worktree.clone();
            let branch = pr.branch.clone();
            let url = pr.url.clone();
            pr_status::part_badge(
                SharedString::from(selector.clone()),
                &part,
                status.clone(),
                &theme,
            )
            .map(|badge| {
                badge
                    .debug_selector(move || selector.clone())
                    .tooltip(Tooltip::text(tooltip))
                    .on_click(cx.listener(move |_, _, _, cx| match &open {
                        Some(dir) => cx.emit(OpenPr {
                            worktree: dir.clone(),
                            branch: Some(branch.clone()),
                        }),
                        None => cx.open_url(&url),
                    }))
            })
        };
        let title = match &status {
            PrStatus::Pr(found) if !found.title.is_empty() => Some(found.title.clone()),
            _ => None,
        };
        let place = {
            let selector = format!("{selector}-place");
            let text = match &worktree {
                Some(worktree) => format!("in {}", folder_name(worktree)),
                None => "not checked out".to_string(),
            };
            div()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector.clone())
                .flex_none()
                .text_color(rgb(theme.text_muted))
                .tooltip(Tooltip::text(match &worktree {
                    Some(worktree) => format!("Checked out in {}", worktree.display()),
                    None => {
                        "Not checked out here: Ask agent… or Walk me through check it out in a \
                        worktree"
                            .to_string()
                    }
                }))
                .child(text)
        };
        let opens = worktree.as_ref().map(|worktree| {
            PR_OPENS.map(|kind| {
                let worktree = worktree.clone();
                open_button(
                    format!("{selector}-open-{}", kind.id()),
                    kind,
                    kind.tooltip(),
                    move |cx| cx.emit(OpenInWorktree(worktree.clone(), kind)),
                    &theme,
                    cx,
                )
            })
        });
        div()
            .debug_selector({
                let selector = selector.clone();
                move || selector.clone()
            })
            .flex()
            .flex_col()
            .py_0p5()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(badge)
                    .child(
                        div()
                            .flex_none()
                            .text_color(rgb(theme.text_muted))
                            .child(format!("{} → {}", pr.branch, row.base_of(n))),
                    )
                    .children(title.map(|title| div().min_w_0().truncate().child(title)))
                    .children(counts),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_0p5()
                    .pl(LINE_HEIGHT)
                    .child(place)
                    .children(opens.into_iter().flatten()),
            )
            .into_any_element()
    }

    /// Its agent: what it's doing (or "Needs you" with answers), checking out for it, and the
    /// "Ask agent…" button or box.
    fn render_agent(
        &mut self,
        row: &Tracked,
        workspace: &Entity<Workspace>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let ws = workspace.read(cx);
        let live = ws.tracked_live(row);
        let asking = ws.tracked_asking(&row.id());
        let closed = ws.tracked_closed(row, cx);
        // Only its question's box is kept.
        let questioned = (live.as_ref()).filter(|(_, live)| !live.questions.is_empty());
        self.answer_inputs
            .retain(|dir, _| questioned.is_some_and(|(asked, _)| asked == dir));
        let chip = live.as_ref().map(|(dir, _)| {
            let dir = dir.clone();
            div()
                .id("tracked-pr-agent")
                .debug_selector(|| "tracked-pr-agent".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_0p5()
                .px_0p5()
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(format!(
                    "Its agent, in {}: open its Claude",
                    folder_name(&dir)
                )))
                .child(icon(Icon::Bot).text_color(rgb(theme.text_muted)))
                .child(format!("Agent in {}", folder_name(&dir)))
                .on_click(cx.listener(move |_, _, _, cx| cx.emit(FocusAgent(dir.clone()))))
        });
        let line = live.and_then(|(dir, live)| {
            let input = (!live.questions.is_empty()).then(|| {
                (self.answer_inputs.entry(dir.clone()))
                    .or_insert_with(|| cx.new(|cx| TextInput::new(false, "Or type an answer…", cx)))
                    .clone()
            });
            let open = dir.clone();
            render_live(
                &live,
                dir,
                input,
                |what| format!("tracked-pr-agent-{what}"),
                move |_, cx| cx.emit(FocusAgent(open.clone())),
                cx,
            )
        });
        let checking_out = asking.then(|| {
            div()
                .debug_selector(|| "tracked-pr-agent-checking-out".into())
                .text_color(rgb(theme.text_muted))
                .child("Checking out its branches for the agent…")
        });
        let ask = (!closed && !self.ask_open).then(|| {
            div()
                .id("tracked-pr-ask")
                .debug_selector(|| "tracked-pr-ask".into())
                .flex()
                .flex_none()
                .items_center()
                .gap_1()
                .px_1()
                .rounded_sm()
                .cursor_pointer()
                .hover(|style| style.bg(rgb(theme.hover)))
                .tooltip(Tooltip::text(
                    "A Claude works on it in its branch's worktree (a stack's: each part's), \
                    without making a task; its agent once it has one",
                ))
                .child(icon(Icon::Bot).text_color(rgb(theme.text_muted)))
                .child("Ask agent…")
                .on_click(cx.listener(|this, _, window, cx| this.start_ask(window, cx)))
        });
        let ask_box = self.ask_open.then(|| {
            text_input::bind(div(), &self.ask_input, window, cx)
                .debug_selector(|| "tracked-pr-ask-input".into())
                .flex_1()
                .min_w_0()
                .px_1()
                .border_1()
                .border_color(rgb(theme.button))
                .on_action(cx.listener(|this, _: &text_input::Newline, _, cx| this.send_ask(cx)))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                    if event.keystroke.key == "escape" {
                        this.ask_open = false;
                        cx.stop_propagation();
                        cx.notify();
                    }
                }))
                .child(text_input::element(&self.ask_input))
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(chip)
                    .children(ask)
                    .children(ask_box),
            )
            .children(checking_out)
            .children(line)
            .into_any_element()
    }

    /// "Changes": the walkthrough's button, or it being generated (or its branches checked
    /// out first), and why it couldn't be.
    fn render_changes(
        &self,
        row: &Tracked,
        workspace: &Entity<Workspace>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let subject = Subject::Tracked(row.id());
        let ws = workspace.read(cx);
        let generating = ws.walkthrough_generating(&subject);
        let checking_out = ws.tracked_walkthrough_checking_out(&row.id());
        let refusal = ws.tracked_refusal(&row.id()).map(str::to_string);
        let button = div()
            .flex_none()
            .flex()
            .items_center()
            .gap_1()
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|style| style.bg(rgb(theme.hover)))
            .child(icon(Icon::Route).text_color(rgb(theme.text_muted)));
        let button = match () {
            _ if generating || checking_out => None,
            _ if row.walkthrough.is_some() => {
                let subject = subject.clone();
                Some(
                    button
                        .id("tracked-pr-open-walkthrough")
                        .debug_selector(|| "tracked-pr-open-walkthrough".into())
                        .child("Walkthrough")
                        .tooltip(Tooltip::text(
                            "The walkthrough of its changes; Re-generate is in its panel",
                        ))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.emit(OpenWalkthrough(subject.clone()))
                        })),
                )
            }
            _ => {
                let subject = subject.clone();
                Some(
                    button
                        .id("tracked-pr-walk-me-through")
                        .debug_selector(|| "tracked-pr-walk-me-through".into())
                        .child("Walk me through")
                        .tooltip(Tooltip::text(
                            "Have Claude Code write a step-by-step walkthrough of its changes \
                            (each PR's since its base), checking its branches out first: the \
                            flow first, then the code that shapes it, in the order it runs",
                        ))
                        .on_click(
                            cx.listener(move |_, _, _, cx| cx.emit(WalkMeThrough(subject.clone()))),
                        ),
                )
            }
        };
        let preparing = checking_out.then(|| {
            div()
                .debug_selector(|| "tracked-pr-walkthrough-checking-out".into())
                .flex()
                .items_center()
                .gap_1p5()
                .text_color(rgb(theme.text_muted))
                .child(crate::icon::spinner(theme.agent_working))
                .child("Checking out its branches for the walkthrough…")
        });
        let generating =
            generating.then(|| generating_walkthrough(&subject, "tracked-pr", &theme, cx));
        let refusal = refusal.map(|text| {
            div()
                .debug_selector(|| "tracked-pr-refusal".into())
                .text_color(rgb(theme.error))
                .child(text)
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_color(rgb(theme.text_muted)).child("Changes"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(button)
                    .children(preparing)
                    .children(generating),
            )
            .children(refusal)
            .into_any_element()
    }
}

/// Tracked `pr` as part `n` of its stack, for the PR badge and stack popover.
pub fn tracked_part(pr: &TrackedPr, n: usize) -> StackPart {
    StackPart {
        name: format!("Part {}", n + 1),
        branch: pr.branch.clone(),
        pr: Some(pr.number),
        url: pr.url.clone(),
        ..StackPart::default()
    }
}

/// A section's small heading.
fn heading(text: &'static str, theme: &Theme) -> impl IntoElement {
    div().text_color(rgb(theme.text_muted)).child(text)
}

impl Focusable for TrackedPrView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for TrackedPrView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let workspace = self.workspace.upgrade();
        let row = (workspace.as_ref()).and_then(|ws| {
            (ws.read(cx).tracked_prs().iter())
                .find(|row| row.id() == self.row)
                .cloned()
        });
        let body: Vec<AnyElement> = match (workspace, row) {
            (Some(workspace), Some(row)) => {
                let header = self.render_header(&row, &workspace, cx);
                let prs: Vec<AnyElement> = (0..row.prs.len())
                    .map(|n| self.render_pr(&row, n, &workspace, cx))
                    .collect();
                let agent = self.render_agent(&row, &workspace, window, cx);
                let changes = self.render_changes(&row, &workspace, cx);
                let prs_heading = match row.is_stack() {
                    true => "PRs, bottom first",
                    false => "PR",
                };
                vec![
                    header,
                    div()
                        .flex()
                        .flex_col()
                        .child(heading(prs_heading, &theme))
                        .children(prs)
                        .into_any_element(),
                    div()
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(heading("Agent", &theme))
                        .child(agent)
                        .into_any_element(),
                    changes,
                ]
            }
            _ => vec![
                div()
                    .debug_selector(|| "tracked-pr-gone".into())
                    .text_color(rgb(theme.text_muted))
                    .child("This PR isn't tracked any more.")
                    .into_any_element(),
            ],
        };
        div()
            .debug_selector(|| "tracked-pr".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div()
                    .id("tracked-pr-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .p_2()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(body),
            )
    }
}
