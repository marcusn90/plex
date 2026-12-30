//! Where a task's flow on the canvas is (pure, no gpui): which of its nodes are done and shrink
//! to its trail (`trail`), which node the camera follows and what it shows (`active`,
//! `follow_rect`, `follow_camera`), its stage on the rail (`rail`) and a line on what's
//! happening (`narration`), all from the `canvas_ports::Facts` the workspace reads. With
//! several flows: the task the user looks at (`focused_task`), what's dimmed (`dimmed`), how
//! much each task wants the user (`attention`, the task list's order) and the pills at the
//! screen's edges pointing at a waiting node off screen (`pointers`).

use std::collections::HashMap;

use crate::agent_hook::Status;
use crate::canvas::{self, Camera, Canvas, Item, Rect};
use crate::canvas_ports::{self, Facts, Ports};
use crate::task::TaskState;

// How much of the node before the active one the camera keeps in view: the flow reads as a
// line into it.
pub const FOLLOW_BEFORE: f32 = 120.;
// Room the follow leaves around what it shows, and above / below it for the stage rail and
// the narration drawn over the canvas.
pub const FOLLOW_PAD: f32 = 40.;
pub const RAIL_H: f32 = 48.;
pub const NARRATION_H: f32 = 56.;
// The follow zooms in no further than 100%.
const FOLLOW_MAX_ZOOM: f32 = 1.;

/// Working or asking: not done.
fn busy(status: Option<Status>) -> bool {
    matches!(status, Some(Status::Working | Status::NeedsPermission))
}

/// Which of `items` (a flow's nodes) shrink to its trail: done and not waiting on the user
/// (`waiting`, the nodes with their ports, or the one asking); `Canvas::set_trail` keeps those
/// the user opened again whole. A
/// lead watching its agents; an agent done once the flow moved on to review or a PR; the Task
/// diff once a PR is made; a merged PR. Never the task's node.
pub fn trail(facts: &Facts, waiting: &[Item], items: &[Item]) -> Vec<Item> {
    let asking = facts.asking.as_ref().map(|asking| &asking.item);
    let prs = || facts.agents.iter().filter_map(|agent| agent.pr.as_ref());
    let reviewing = facts.diff.is_some() || prs().next().is_some();
    (items.iter())
        .filter(|item| !waiting.contains(item) && Some(*item) != asking)
        .filter(|item| match item {
            Item::Lead { .. } => {
                !facts.task.agents.is_empty()
                    && facts.task.plan.is_none()
                    && !busy(facts.lead_status)
            }
            Item::Agent { worktree } => {
                reviewing
                    && (facts.agents.iter())
                        .any(|agent| agent.worktree == *worktree && !busy(agent.status))
            }
            Item::Panel { .. } => facts.diff.as_ref() == Some(*item) && prs().next().is_some(),
            Item::Pr { repo, branch } => {
                prs().any(|pr| pr.repo == *repo && pr.branch == *branch && pr.state == "MERGED")
            }
            Item::Task { .. } | Item::Repo { .. } => false,
        })
        .cloned()
        .collect()
}

/// The nodes where task `facts.task`'s flow is at, what the camera follows: of its nodes
/// waiting on the user (with `ports`), the one with the suggested port (else the first), else
/// its agents working, else its lead while it works or plans, else its task's node.
pub fn active(facts: &Facts, ports: &[Ports]) -> Vec<Item> {
    let waiting = canvas_ports::suggested(ports)
        .map(|(set, _)| set)
        .or(ports.first());
    if let Some(ports) = waiting {
        return vec![ports.node.clone()];
    }
    if let Some(asking) = &facts.asking {
        return vec![asking.item.clone()];
    }
    let working: Vec<Item> = (facts.agents.iter())
        .filter(|agent| busy(agent.status))
        .map(|agent| Item::Agent {
            worktree: agent.worktree.clone(),
        })
        .collect();
    if !working.is_empty() {
        return working;
    }
    let id = facts.task.id.clone();
    let planning = facts.state == TaskState::Planning && facts.task.agents.is_empty();
    if busy(facts.lead_status) || planning {
        return vec![Item::Lead { task: id }];
    }
    vec![Item::Task { id }]
}

/// What the camera shows following `active` (the nodes on `canvas` of them): them as drawn
/// (`drawn_h`), the ports of those waiting (`ports`: each waiting node and how many), and the right
/// `FOLLOW_BEFORE` of the node the first one hangs from, so the flow reads as a line into it.
pub fn follow_rect(
    canvas: &Canvas,
    active: &[Item],
    ports: &[(Item, usize)],
    drawn_h: &HashMap<Item, f32>,
) -> Option<Rect> {
    let drawn = |item: &Item| {
        let node = canvas.node(item)?;
        Some(node.drawn_rect(drawn_h.get(item).copied()))
    };
    let nodes: Vec<Rect> = active.iter().filter_map(drawn).collect();
    let first = active.iter().find(|item| canvas.contains(item))?;
    let ports = (ports.iter())
        .filter(|(item, _)| active.contains(item))
        .filter_map(|(item, count)| Some(canvas::ports_rect(drawn(item)?, *count)));
    let before = (canvas.node(first)?.parent.as_ref())
        .and_then(drawn)
        .map(|rect| {
            let w = rect.w.min(FOLLOW_BEFORE);
            Rect {
                x: rect.x + rect.w - w,
                w,
                ..rect
            }
        });
    canvas::bounds(nodes.into_iter().chain(ports).chain(before))
}

/// The camera showing `rect` in a `viewport` (width, height) between the stage rail and the
/// narration, zoomed in no further than 100%.
pub fn follow_camera(rect: Rect, (w, h): (f32, f32)) -> Camera {
    let room = (h - RAIL_H - NARRATION_H).max(1.);
    let camera = Camera::fit(rect, (w, room), FOLLOW_PAD, FOLLOW_MAX_ZOOM);
    Camera {
        y: camera.y + RAIL_H,
        ..camera
    }
}

/// A task's stages, as the rail names them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Stage {
    Create,
    Plan,
    Build,
    Review,
    Ship,
    Finish,
}

pub const STAGES: [Stage; 6] = [
    Stage::Create,
    Stage::Plan,
    Stage::Build,
    Stage::Review,
    Stage::Ship,
    Stage::Finish,
];

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Create => "Create",
            Stage::Plan => "Plan",
            Stage::Build => "Build",
            Stage::Review => "Review",
            Stage::Ship => "Ship",
            Stage::Finish => "Finish",
        }
    }
}

/// Where a task is on the stage rail: the stage it's at (the ones before done; `None` once
/// it's finished: all done), and whether that stage waits on the user.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rail {
    pub current: Option<Stage>,
    pub needs_you: bool,
}

/// Where task `facts.task` is on the stage rail, with `ports` (what its flow waits on the user
/// for, if anything).
pub fn rail(facts: &Facts, ports: &[Ports]) -> Rail {
    let prs: Vec<&str> = (facts.agents.iter())
        .filter_map(|agent| Some(agent.pr.as_ref()?.state.as_str()))
        .collect();
    let current = match facts.state {
        TaskState::Finished | TaskState::Archived => None,
        TaskState::Proposed | TaskState::Todo | TaskState::Blocked => Some(Stage::Create),
        _ if facts.agents.is_empty() => Some(Stage::Plan),
        _ if facts.agents.iter().any(|agent| busy(agent.status)) => Some(Stage::Build),
        _ if !prs.is_empty()
            && prs.len() == facts.agents.len()
            && prs.iter().all(|s| *s == "MERGED") =>
        {
            Some(Stage::Finish)
        }
        _ if !prs.is_empty() => Some(Stage::Ship),
        _ => Some(Stage::Review),
    };
    // Proposed or to do waits on the user to start it too, but that's no news: the rail
    // marks a step under way that stopped for them.
    let waits = !ports.is_empty() || facts.asking.is_some() || facts.state == TaskState::NeedsYou;
    Rail {
        current,
        needs_you: waits && current.is_some_and(|stage| stage != Stage::Create),
    }
}

/// How the narration reads: its dot's color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Working,
    NeedsYou,
    Idle,
}

/// "One", "Two"… for a count of agents, else the number.
fn count_word(n: usize) -> String {
    const WORDS: [&str; 9] = [
        "One", "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine",
    ];
    (n.checked_sub(1).and_then(|ix| WORDS.get(ix)))
        .map_or_else(|| n.to_string(), |word| word.to_string())
}

/// A line on what task `facts.task` is doing and whether the user needs to do anything, with
/// `ports` (what its flow waits on them for).
pub fn narration(facts: &Facts, ports: &[Ports]) -> (String, Tone) {
    use Tone::*;
    let task = facts.task;
    if let Some(asking) = &facts.asking {
        let who = match asking.name.as_str() {
            "Lead" => "The lead".to_string(),
            name => format!("Agent {name}"),
        };
        let what = match (&asking.line, asking.permission) {
            (_, true) => "it asks for a permission.".to_string(),
            (Some(line), false) => line.clone(),
            (None, false) => "it asks a question.".to_string(),
        };
        return (format!("{who} needs you: {what}"), NeedsYou);
    }
    let prs: Vec<_> = facts.agents.iter().filter_map(|a| a.pr.as_ref()).collect();
    let working = (facts.agents.iter())
        .filter(|agent| busy(agent.status))
        .count();
    let queued = matches!(facts.state, TaskState::Todo | TaskState::Blocked) && task.chained;
    if queued {
        // Queued by Run chain: it starts by itself once its dependencies are done.
        let deps = task.depends_on.join(", ");
        return (format!("Queued: runs after {deps}."), Idle);
    }
    let line = match facts.state {
        TaskState::Finished => ("Finished: its flow folds back into its node.", Idle),
        TaskState::Archived => ("Archived.", Idle),
        TaskState::Proposed => (
            "Proposed: accept it to make it a task, or discard it.",
            Idle,
        ),
        TaskState::Todo => (
            "To do: start it and its lead plans the work first; you approve the plan.",
            Idle,
        ),
        TaskState::Blocked => ("Blocked: it waits on the tasks it depends on.", Idle),
        TaskState::Paused => ("Paused: resume it to carry on.", Idle),
        _ if task.plan.is_some() && !task.auto => {
            let n = task.plan.as_ref().map_or(0, |plan| plan.agents.len());
            let agents = match n {
                1 => "One agent".to_string(),
                n => format!("{} agents", count_word(n)),
            };
            let line = format!("The plan is ready: review it. {agents}, each in its own worktree.");
            return (line, NeedsYou);
        }
        _ if working > 0 => {
            let agents = match working {
                1 => "One agent is working.".to_string(),
                n => format!("{} agents are working.", count_word(n)),
            };
            return (
                format!("{agents} You'll be told when one needs you."),
                Working,
            );
        }
        _ if facts.agents.is_empty() && facts.lead_done && !ports.is_empty() => {
            ("The lead stopped without a plan: plan again.", NeedsYou)
        }
        _ if facts.agents.is_empty() => match task.auto {
            true => (
                "The lead is planning. On auto, the plan runs as soon as it's ready.",
                Working,
            ),
            false => (
                "The lead is planning. You'll be asked to approve the plan.",
                Working,
            ),
        },
        _ if busy(facts.lead_status) => ("The lead is working.", Working),
        _ if ports.is_empty() => {
            match prs.iter().all(|pr| pr.state == "MERGED") && !prs.is_empty() {
                true => ("All merged; its worktrees are kept.", Idle),
                false => ("Nothing waits on you.", Idle),
            }
        }
        _ => {
            let open: Vec<_> = prs.iter().filter(|pr| pr.state == "OPEN").collect();
            match open.as_slice() {
                [] => {}
                [pr] => {
                    return (
                        format!("PR #{} is open: merge it when it's ready.", pr.number),
                        NeedsYou,
                    );
                }
                open => {
                    let n = count_word(open.len());
                    return (
                        format!("{n} PRs are open: merge each when it's ready."),
                        NeedsYou,
                    );
                }
            }
            if let Some(pr) = prs.iter().find(|pr| pr.state == "CLOSED") {
                let line = format!(
                    "PR #{} is closed, not merged: reopen it, or finish the task.",
                    pr.number
                );
                return (line, NeedsYou);
            }
            if !prs.is_empty() && prs.iter().all(|pr| pr.state == "MERGED") {
                (
                    "All merged: finish the task to remove its worktrees.",
                    NeedsYou,
                )
            } else if facts.diff.is_none() {
                (
                    "Work done: review the changes, or go straight to a PR.",
                    NeedsYou,
                )
            } else {
                return match facts.comments {
                    0 => (
                        "Reviewing the changes: create the PR when they look right.".into(),
                        NeedsYou,
                    ),
                    1 => (
                        "1 comment: send it to its agent, or create the PR.".into(),
                        NeedsYou,
                    ),
                    n => (
                        format!("{n} comments: send them to their agents, or create the PR."),
                        NeedsYou,
                    ),
                };
            }
        }
    };
    (line.0.to_string(), line.1)
}

/// The task whose flow the user looks at: the one of the latest node in `history` (the nodes
/// selected or focused, the latest last) that's in a flow.
pub fn focused_task<'a>(canvas: &'a Canvas, history: &[Item]) -> Option<&'a str> {
    history.iter().rev().find_map(|item| canvas.flow_of(item))
}

/// Whether node `item` draws dimmed: it's in another task's flow than the `focused` one, and
/// it isn't one of the nodes waiting on the user (`waiting`). Nothing's dimmed with no task
/// focused, nor a node out of any flow.
pub fn dimmed(canvas: &Canvas, item: &Item, focused: Option<&str>, waiting: &[Item]) -> bool {
    let Some(focused) = focused else {
        return false;
    };
    canvas.flow_of(item).is_some_and(|task| task != focused) && !waiting.contains(item)
}

/// How much a task wants the user, as its dot in the task list shows it; the list goes in this
/// order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Attention {
    // A lead or agent asks a question or for a permission: a pulsing amber dot.
    Asking,
    // A step under way stopped for the user (a plan to review, work to review, a PR to merge):
    // amber.
    Waiting,
    // Its lead or agents work: blue.
    Working,
    // Not started, blocked or paused: muted.
    Idle,
    // Nothing to do, nothing working: green.
    Done,
}

/// How much task `facts.task` wants the user, with `ports` (what its flow waits on them for).
pub fn attention(facts: &Facts, ports: &[Ports]) -> Attention {
    if facts.asking.is_some() {
        return Attention::Asking;
    }
    if rail(facts, ports).needs_you {
        return Attention::Waiting;
    }
    if narration(facts, ports).1 == Tone::Working {
        return Attention::Working;
    }
    match facts.state {
        TaskState::Proposed | TaskState::Todo | TaskState::Blocked | TaskState::Paused => {
            Attention::Idle
        }
        _ => Attention::Done,
    }
}

/// The task list's rows in order: the ones wanting the user most first, else as given.
pub fn by_attention<T>(mut rows: Vec<(T, Attention)>) -> Vec<(T, Attention)> {
    rows.sort_by_key(|(_, attention)| *attention);
    rows
}

/// What waits in task `facts.task`'s node `node` (its ports' or the one asking), for its edge
/// pointer: "Agent api asks", "Lead waits"…
pub fn waiting_who(facts: &Facts, node: &Item) -> String {
    let agent = |worktree: &std::path::Path| {
        (facts.agents.iter())
            .find(|agent| agent.worktree == worktree)
            .map_or("Agent".to_string(), |agent| format!("Agent {}", agent.name))
    };
    let who = match node {
        Item::Lead { .. } => "Lead".to_string(),
        Item::Agent { worktree } => agent(worktree),
        Item::Task { .. } => "Task".to_string(),
        Item::Pr { .. } => "PR".to_string(),
        Item::Panel { .. } => "Review".to_string(),
        Item::Repo { .. } => "Repo".to_string(),
    };
    let asks = (facts.asking.as_ref()).is_some_and(|asking| asking.item == *node);
    format!("{who} {}", if asks { "asks" } else { "waits" })
}

/// The screen's edge an edge pointer sits on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Top,
    Bottom,
    Left,
    Right,
}

impl Side {
    /// The arrow its pill ends with, toward the node.
    pub fn arrow(self) -> &'static str {
        match self {
            Side::Top => "↑",
            Side::Bottom => "↓",
            Side::Left => "←",
            Side::Right => "→",
        }
    }
}

/// An edge pointer's pill: its side and where it's drawn (screen).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pointer {
    pub side: Side,
    pub rect: Rect,
}

// The room between two pills stacked on one edge, and between a pill and the task list.
pub const POINTER_GAP: f32 = 6.;

/// Where the edge pointers go: for each of `targets` (a waiting node's rect on screen and its
/// pill's size), `None` while any of the node is in `view` (the canvas on screen), else a pill
/// in `area` (the room the overlays leave) on the side toward the node, as near its center as
/// the side allows. Top and left pills keep clear of the task `list` docked at the top left.
/// Several on one side stack along it, in the order of their nodes, without overlapping.
pub fn pointers(
    view: Rect,
    area: Rect,
    list: Option<Rect>,
    targets: &[(Rect, (f32, f32))],
) -> Vec<Option<Pointer>> {
    let (cx, cy) = area.center();
    let right = area.x + area.w;
    let bottom = area.y + area.h;
    let mut placed: Vec<Option<(Pointer, f32)>> = (targets.iter())
        .map(|(rect, (w, h))| {
            if rect.intersects(&view) {
                return None;
            }
            let (tx, ty) = rect.center();
            // Toward the node from the middle, by the side it's furthest past.
            let dx = (tx - cx) / (area.w / 2.).max(1.);
            let dy = (ty - cy) / (area.h / 2.).max(1.);
            let side = match dx.abs() > dy.abs() {
                true if dx < 0. => Side::Left,
                true => Side::Right,
                false if dy < 0. => Side::Top,
                false => Side::Bottom,
            };
            let (x, y) = match side {
                Side::Top => (tx - w / 2., area.y),
                Side::Bottom => (tx - w / 2., bottom - h),
                Side::Left => (area.x, ty - h / 2.),
                Side::Right => (right - w, ty - h / 2.),
            };
            let rect = Rect { x, y, w: *w, h: *h };
            // Where it'd like to be along its side, for their order.
            let along = match side {
                Side::Top | Side::Bottom => tx,
                Side::Left | Side::Right => ty,
            };
            Some((Pointer { side, rect }, along))
        })
        .collect();
    for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
        let horizontal = matches!(side, Side::Top | Side::Bottom);
        // The room along the side: clear of the task list for the top and left ones.
        let start = match (side, list) {
            (Side::Top, Some(list)) => (list.x + list.w + POINTER_GAP).max(area.x),
            (Side::Left, Some(list)) => (list.y + list.h + POINTER_GAP).max(area.y),
            _ if horizontal => area.x,
            _ => area.y,
        };
        let end = if horizontal { right } else { bottom };
        let mut on: Vec<usize> = (0..placed.len())
            .filter(|ix| placed[*ix].is_some_and(|(p, _)| p.side == side))
            .collect();
        on.sort_by(|a, b| {
            let along = |ix: &usize| placed[*ix].map_or(0., |(_, along)| along);
            along(a).total_cmp(&along(b))
        });
        let span = |p: &Pointer| match horizontal {
            true => (p.rect.x, p.rect.w),
            false => (p.rect.y, p.rect.h),
        };
        let set = |p: &mut Pointer, at: f32| match horizontal {
            true => p.rect.x = at,
            false => p.rect.y = at,
        };
        // Each after the one before, then back from the end where they ran past it.
        let mut next = start;
        for ix in &on {
            let Some((p, _)) = placed[*ix].as_mut() else {
                continue;
            };
            let (at, size) = span(p);
            let at = at.clamp(start, (end - size).max(start)).max(next);
            set(p, at);
            next = at + size + POINTER_GAP;
        }
        let mut limit = end;
        for ix in on.iter().rev() {
            let Some((p, _)) = placed[*ix].as_mut() else {
                continue;
            };
            let (at, size) = span(p);
            let at = at.min(limit - size).max(start);
            set(p, at);
            limit = at - POINTER_GAP;
        }
    }
    placed.into_iter().map(|p| p.map(|(p, _)| p)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::canvas::Node;
    use crate::canvas_ports::tests::{facts, pr, started, todo};
    use crate::canvas_ports::{self, Asking};
    use crate::task_mcp::{Plan, PlanAgent};

    fn agent(ix: usize) -> Item {
        Item::Agent {
            worktree: format!("/wt/a{ix}").into(),
        }
    }

    fn lead() -> Item {
        Item::Lead { task: "t".into() }
    }

    fn plan(n: usize) -> Plan {
        Plan {
            agents: (0..n)
                .map(|ix| PlanAgent {
                    name: format!("p{ix}"),
                    ..PlanAgent::default()
                })
                .collect(),
            note: String::new(),
        }
    }

    #[test]
    fn a_lead_watching_its_agents_is_trail_while_they_work() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[0].status = Some(Status::Working);
        f.agents[1].status = Some(Status::Working);
        let items = [lead(), agent(0), agent(1)];
        assert_eq!(trail(&f, &[], &items), [lead()]);
        // Working, or asking, it's back.
        f.lead_status = Some(Status::Working);
        assert_eq!(trail(&f, &[], &items), Vec::<Item>::new());
        f.lead_status = Some(Status::Done);
        f.asking = Some(Asking {
            item: lead(),
            dir: "/t".into(),
            name: "Lead".into(),
            options: None,
            permission: true,
            startup: false,
            line: None,
        });
        assert_eq!(trail(&f, &[], &items), Vec::<Item>::new());
        // Planning, with no agents yet: never.
        let task = started(0);
        let f = facts(&task, TaskState::Planning);
        assert_eq!(trail(&f, &[], &[lead()]), Vec::<Item>::new());
    }

    #[test]
    fn done_agents_are_trail_once_review_starts() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].status = Some(Status::Done);
        f.agents[1].status = Some(Status::Done);
        let items = [lead(), agent(0), agent(1)];
        // Work done: each agent waits with its own ports.
        let waiting = |f: &Facts| -> Vec<Item> {
            canvas_ports::ports(f)
                .into_iter()
                .map(|set| set.node)
                .collect()
        };
        assert_eq!(waiting(&f), [agent(1), agent(0)]);
        assert_eq!(trail(&f, &waiting(&f), &items), [lead()]);
        // The Task diff's node joined: both agents are done steps.
        let diff = Item::Panel { id: 9 };
        f.diff = Some(diff.clone());
        let mut items = items.to_vec();
        items.push(diff.clone());
        assert_eq!(
            trail(&f, std::slice::from_ref(&diff), &items),
            [lead(), agent(0), agent(1)]
        );
        // But while they still wait with their own ports (no PR yet), neither shrinks.
        assert_eq!(waiting(&f), [diff.clone(), agent(0), agent(1)]);
        assert_eq!(trail(&f, &waiting(&f), &items), [lead()]);
        // An agent working again (a comment sent) is back.
        f.agents[0].status = Some(Status::Working);
        assert_eq!(trail(&f, &[], &items), [lead(), agent(1)]);
    }

    #[test]
    fn a_reviewed_diff_and_merged_prs_are_trail() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Waiting);
        let diff = Item::Panel { id: 9 };
        f.diff = Some(diff.clone());
        f.agents[0].pr = Some(pr("MERGED"));
        f.agents[1].pr = Some(canvas_ports::PrFacts {
            branch: "t/a1".into(),
            ..pr("OPEN")
        });
        let pr_item = |branch: &str| Item::Pr {
            repo: "/repo".into(),
            branch: branch.into(),
        };
        let items = [diff.clone(), pr_item("t/a0"), pr_item("t/a1")];
        assert_eq!(
            trail(&f, &[pr_item("t/a1")], &items),
            [diff, pr_item("t/a0")]
        );
    }

    #[test]
    fn the_active_node_is_the_waiting_one_else_the_work() {
        let mut task = started(0);
        task.plan = Some(plan(2));
        let f = facts(&task, TaskState::PlanReady);
        let ports = canvas_ports::ports(&f);
        assert_eq!(active(&f, &ports), [lead()]);
        // Planning: the lead.
        let task = started(0);
        let f = facts(&task, TaskState::Planning);
        assert_eq!(active(&f, &[]), [lead()]);
        // Agents working: them, not the lead watching.
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[1].status = Some(Status::Working);
        assert_eq!(active(&f, &[]), [agent(1)]);
        // To do: its task's node.
        let task = todo();
        let f = facts(&task, TaskState::Todo);
        assert_eq!(active(&f, &[]), [Item::Task { id: "t".into() }]);
    }

    #[test]
    fn the_follow_shows_the_active_node_its_ports_and_the_end_of_the_one_before() {
        let mut canvas = Canvas::default();
        let task = Item::Task { id: "t".into() };
        canvas.nodes.push(Node::new(task.clone(), 0., 0., None));
        canvas
            .nodes
            .push(Node::new(lead(), 400., 0., Some(task.clone())));
        let ports = (lead(), 4);
        let drawn = HashMap::from([(lead(), 200.)]);
        let rect = follow_rect(&canvas, &[lead()], &[ports], &drawn).unwrap();
        // From the task node's last `FOLLOW_BEFORE` to the ports' right edge.
        assert_eq!(rect.x, 300. - FOLLOW_BEFORE);
        let lead_rect = canvas.node(&lead()).unwrap().drawn_rect(Some(200.));
        let column = canvas::ports_rect(lead_rect, 4);
        assert_eq!(rect.x + rect.w, column.x + column.w);
        assert_eq!(rect.h, 200_f32.max(column.h));
        // Another node's ports don't count; nor do nodes not on the canvas.
        let other = follow_rect(&canvas, &[lead(), agent(0)], &[(agent(0), 3)], &drawn);
        assert_eq!(other.unwrap().x + other.unwrap().w, 400. + lead_rect.w);
        assert_eq!(follow_rect(&canvas, &[agent(0)], &[], &drawn), None);
    }

    #[test]
    fn the_follow_camera_keeps_clear_of_the_rail_and_the_narration() {
        let rect = Rect {
            x: 0.,
            y: 0.,
            w: 400.,
            h: 200.,
        };
        let camera = follow_camera(rect, (1000., 800.));
        assert_eq!(camera.zoom, 1.);
        let (_, top) = camera.to_screen((0., 0.));
        let (_, bottom) = camera.to_screen((0., 200.));
        let mid = RAIL_H + (800. - RAIL_H - NARRATION_H) / 2.;
        assert_eq!((top + bottom) / 2., mid);
        // Too big: zoomed out to fit between them.
        let tall = Rect { h: 2000., ..rect };
        let camera = follow_camera(tall, (1000., 800.));
        let (_, top) = camera.to_screen((0., 0.));
        assert!(top >= RAIL_H + FOLLOW_PAD - 0.01);
    }

    #[test]
    fn the_rail_goes_by_the_tasks_state_agents_and_prs() {
        let at = |f: &Facts| {
            let ports = canvas_ports::ports(f);
            rail(f, &ports)
        };
        let task = todo();
        let rail_at = at(&facts(&task, TaskState::Todo));
        assert_eq!(rail_at.current, Some(Stage::Create));
        assert!(!rail_at.needs_you);
        let mut task = started(0);
        task.plan = Some(plan(1));
        assert_eq!(
            at(&facts(&task, TaskState::PlanReady)),
            Rail {
                current: Some(Stage::Plan),
                needs_you: true
            }
        );
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[0].status = Some(Status::Working);
        assert_eq!(
            at(&f),
            Rail {
                current: Some(Stage::Build),
                needs_you: false
            }
        );
        let mut f = facts(&task, TaskState::Waiting);
        assert_eq!(
            at(&f),
            Rail {
                current: Some(Stage::Review),
                needs_you: true
            }
        );
        f.agents[0].pr = Some(pr("OPEN"));
        assert_eq!(at(&f).current, Some(Stage::Ship));
        f.agents[0].pr = Some(pr("MERGED"));
        f.agents[1].pr = Some(pr("MERGED"));
        assert_eq!(at(&f).current, Some(Stage::Finish));
        let f = facts(&task, TaskState::Finished);
        assert_eq!(at(&f).current, None);
    }

    #[test]
    fn the_narration_says_whats_happening_and_what_waits_on_you() {
        let say = |f: &Facts| {
            let ports = canvas_ports::ports(f);
            narration(f, &ports)
        };
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[0].status = Some(Status::Working);
        f.agents[1].status = Some(Status::Working);
        assert_eq!(
            say(&f),
            (
                "Two agents are working. You'll be told when one needs you.".into(),
                Tone::Working
            )
        );
        f.asking = Some(Asking {
            item: agent(1),
            dir: "/wt/a1".into(),
            name: "a1".into(),
            options: Some(Vec::new()),
            permission: false,
            startup: false,
            line: Some("Keep real waits?".into()),
        });
        assert_eq!(
            say(&f),
            (
                "Agent a1 needs you: Keep real waits?".into(),
                Tone::NeedsYou
            )
        );
        let mut task = started(0);
        task.plan = Some(plan(2));
        assert_eq!(
            say(&facts(&task, TaskState::PlanReady)),
            (
                "The plan is ready: review it. Two agents, each in its own worktree.".into(),
                Tone::NeedsYou
            )
        );
        let task = started(1);
        let mut f = facts(&task, TaskState::Waiting);
        assert_eq!(say(&f).1, Tone::NeedsYou);
        assert!(say(&f).0.starts_with("Work done"));
        f.agents[0].pr = Some(pr("OPEN"));
        assert_eq!(say(&f).0, "PR #7 is open: merge it when it's ready.");
        let task = todo();
        assert_eq!(say(&facts(&task, TaskState::Todo)).1, Tone::Idle);
    }

    #[test]
    fn a_task_queued_by_run_chain_waits_on_its_dependencies_not_the_user() {
        let mut task = todo();
        task.depends_on = vec!["a".into(), "b".into()];
        task.chained = true;
        for state in [TaskState::Todo, TaskState::Blocked] {
            let f = facts(&task, state);
            let ports = canvas_ports::ports(&f);
            assert_eq!(attention(&f, &ports), Attention::Idle);
            assert!(!rail(&f, &ports).needs_you);
            assert_eq!(
                narration(&f, &ports),
                ("Queued: runs after a, b.".into(), Tone::Idle)
            );
        }
        // Not queued: the line it had.
        task.chained = false;
        let f = facts(&task, TaskState::Blocked);
        assert_eq!(
            narration(&f, &[]).0,
            "Blocked: it waits on the tasks it depends on."
        );
    }

    fn flows() -> Canvas {
        let mut canvas = Canvas::default();
        for (ix, id) in ["t", "u"].into_iter().enumerate() {
            let y = ix as f32 * 1000.;
            let task = Item::Task { id: id.into() };
            canvas.nodes.push(Node::new(task.clone(), 0., y, None));
            canvas.start_flow(id);
            let lead = Item::Lead { task: id.into() };
            canvas
                .nodes
                .push(Node::new(lead.clone(), 400., y, Some(task.clone())));
            canvas.join_flow(id, lead, task);
        }
        canvas
    }

    #[test]
    fn the_focused_task_is_the_latest_node_in_a_flow_and_the_others_are_dimmed() {
        let canvas = flows();
        let lead_u = Item::Lead { task: "u".into() };
        let repo = Item::Repo {
            path: "/repo".into(),
        };
        assert_eq!(focused_task(&canvas, &[]), None);
        let history = [lead(), lead_u.clone(), repo.clone()];
        // A node out of any flow doesn't change it.
        assert_eq!(focused_task(&canvas, &history), Some("u"));
        assert_eq!(focused_task(&canvas, &history[..1]), Some("t"));
        // T's nodes dimmed while U is focused, but for the one waiting on the user.
        let task_t = Item::Task { id: "t".into() };
        assert!(dimmed(&canvas, &task_t, Some("u"), &[]));
        assert!(dimmed(&canvas, &lead(), Some("u"), &[]));
        assert!(!dimmed(&canvas, &lead(), Some("u"), &[lead()]));
        assert!(!dimmed(&canvas, &lead_u, Some("u"), &[]));
        assert!(!dimmed(&canvas, &repo, Some("u"), &[]));
        assert!(!dimmed(&canvas, &task_t, None, &[]));
    }

    #[test]
    fn asking_comes_first_then_waiting_working_idle_and_done() {
        let at = |f: &Facts| attention(f, &canvas_ports::ports(f));
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[0].status = Some(Status::Working);
        assert_eq!(at(&f), Attention::Working);
        f.asking = Some(Asking {
            item: agent(0),
            dir: "/wt/a0".into(),
            name: "a0".into(),
            options: None,
            permission: true,
            startup: false,
            line: None,
        });
        assert_eq!(at(&f), Attention::Asking);
        let mut task = started(0);
        task.plan = Some(plan(1));
        assert_eq!(at(&facts(&task, TaskState::PlanReady)), Attention::Waiting);
        let task = todo();
        assert_eq!(at(&facts(&task, TaskState::Todo)), Attention::Idle);
        let task = started(1);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].pr = Some(pr("MERGED"));
        f.kept = true;
        assert_eq!(at(&f), Attention::Done);

        let rows = vec![
            ("done", Attention::Done),
            ("working", Attention::Working),
            ("waiting", Attention::Waiting),
            ("idle", Attention::Idle),
            ("asking", Attention::Asking),
            ("working too", Attention::Working),
        ];
        let order: Vec<&str> = by_attention(rows).into_iter().map(|(id, _)| id).collect();
        assert_eq!(
            order,
            [
                "asking",
                "waiting",
                "working",
                "working too",
                "idle",
                "done"
            ]
        );
    }

    #[test]
    fn a_waiting_node_is_named_by_who_waits_there() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Waiting);
        assert_eq!(waiting_who(&f, &lead()), "Lead waits");
        f.asking = Some(Asking {
            item: agent(1),
            dir: "/wt/a1".into(),
            name: "a1".into(),
            options: None,
            permission: true,
            startup: false,
            line: None,
        });
        assert_eq!(waiting_who(&f, &agent(1)), "Agent a1 asks");
        assert_eq!(waiting_who(&f, &agent(0)), "Agent a0 waits");
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> Rect {
        Rect { x, y, w, h }
    }

    #[test]
    fn an_off_screen_waiting_node_gets_a_pill_on_the_edge_toward_it() {
        let view = rect(0., 0., 1000., 800.);
        let area = rect(10., 60., 980., 680.);
        let pill = (160., 24.);
        let node = |x, y| (rect(x, y, 200., 100.), pill);
        let placed = pointers(
            view,
            area,
            None,
            &[
                node(400., 300.),
                node(400., 2000.),
                node(-900., 350.),
                node(1500., 300.),
                node(400., -600.),
            ],
        );
        // On screen: none.
        assert_eq!(placed[0], None);
        // Below: on the bottom edge, under its center.
        let below = placed[1].unwrap();
        assert_eq!(below.side, Side::Bottom);
        assert_eq!(below.rect, rect(420., 716., 160., 24.));
        let left = placed[2].unwrap();
        assert_eq!(left.side, Side::Left);
        assert_eq!(left.rect, rect(10., 388., 160., 24.));
        let right = placed[3].unwrap();
        assert_eq!(right.side, Side::Right);
        assert_eq!(right.rect.x, 990. - 160.);
        assert_eq!(placed[4].unwrap().side, Side::Top);
        assert_eq!(placed[4].unwrap().rect.y, 60.);
        // Past a corner: kept inside the area.
        let far = pointers(view, area, None, &[node(5000., 5000.)])[0].unwrap();
        assert_eq!(far.side, Side::Bottom);
        assert_eq!(far.rect.x, 990. - 160.);
    }

    #[test]
    fn pills_on_one_edge_stack_without_overlapping_and_keep_clear_of_the_list() {
        let view = rect(0., 0., 1000., 800.);
        let area = rect(10., 60., 980., 680.);
        let pill = (160., 24.);
        // Three below, at about the same place, the last one the leftmost.
        let targets = [
            (rect(500., 2000., 10., 10.), pill),
            (rect(510., 2000., 10., 10.), pill),
            (rect(480., 2000., 10., 10.), pill),
        ];
        let placed: Vec<Pointer> = (pointers(view, area, None, &targets).into_iter())
            .map(Option::unwrap)
            .collect();
        let xs: Vec<f32> = placed.iter().map(|p| p.rect.x).collect();
        assert_eq!(xs[2], 405.);
        assert_eq!(xs[0], 405. + 160. + POINTER_GAP);
        assert_eq!(xs[1], 405. + 2. * (160. + POINTER_GAP));
        // Run past the end: pushed back from it.
        let targets = [
            (rect(980., 2000., 10., 10.), pill),
            (rect(990., 2000., 10., 10.), pill),
        ];
        let placed = pointers(view, area, None, &targets);
        assert_eq!(placed[1].unwrap().rect.x, 990. - 160.);
        assert_eq!(placed[0].unwrap().rect.x, 990. - 2. * 160. - POINTER_GAP);
        // Left of the screen, near the top: under the task list.
        let list = rect(10., 60., 280., 200.);
        let up_left = pointers(view, area, Some(list), &[(rect(-900., 0., 10., 10.), pill)]);
        assert_eq!(up_left[0].unwrap().side, Side::Left);
        assert_eq!(up_left[0].unwrap().rect.y, 260. + POINTER_GAP);
        // Above, on the left: right of it.
        let above = pointers(
            view,
            area,
            Some(list),
            &[(rect(20., -900., 10., 10.), pill)],
        );
        assert_eq!(above[0].unwrap().side, Side::Top);
        assert_eq!(above[0].unwrap().rect.x, 290. + POINTER_GAP);
    }
}
