//! Where a task's flow on the canvas is (pure, no gpui): which of its nodes are done and shrink
//! to its trail (`trail`), which node the camera follows and what it shows (`active`,
//! `follow_rect`, `follow_camera`), its stage on the rail (`rail`) and a line on what's
//! happening (`narration`), all from the `canvas_ports::Facts` the workspace reads.

use std::collections::HashMap;

use crate::agent_hook::Status;
use crate::canvas::{self, Camera, Canvas, Item, Rect};
use crate::canvas_ports::{Facts, Ports};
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
/// (`waiting`, the node with its ports, or the one asking); `Canvas::set_trail` keeps those
/// the user opened again whole. A
/// lead watching its agents; an agent done once the flow moved on to review or a PR; the Task
/// diff once a PR is made; a merged PR. Never the task's node.
pub fn trail(facts: &Facts, waiting: Option<&Item>, items: &[Item]) -> Vec<Item> {
    let asking = facts.asking.as_ref().map(|asking| &asking.item);
    let prs = || facts.agents.iter().filter_map(|agent| agent.pr.as_ref());
    let reviewing = facts.diff.is_some() || prs().next().is_some();
    (items.iter())
        .filter(|item| Some(*item) != waiting && Some(*item) != asking)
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

/// The nodes where task `facts.task`'s flow is at, what the camera follows: the node waiting
/// on the user (with `ports`), else its agents working, else its lead while it works or plans,
/// else its task's node.
pub fn active(facts: &Facts, ports: Option<&Ports>) -> Vec<Item> {
    if let Some(ports) = ports {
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
/// (`drawn_h`), the ports of the waiting one (`ports`: its node and how many), and the right
/// `FOLLOW_BEFORE` of the node the first one hangs from, so the flow reads as a line into it.
pub fn follow_rect(
    canvas: &Canvas,
    active: &[Item],
    ports: Option<&(Item, usize)>,
    drawn_h: &HashMap<Item, f32>,
) -> Option<Rect> {
    let drawn = |item: &Item| {
        let node = canvas.node(item)?;
        Some(node.drawn_rect(drawn_h.get(item).copied()))
    };
    let nodes: Vec<Rect> = active.iter().filter_map(drawn).collect();
    let first = active.iter().find(|item| canvas.contains(item))?;
    let ports = ports
        .filter(|(item, _)| active.contains(item))
        .and_then(|(item, count)| Some(canvas::ports_rect(drawn(item)?, *count)));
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
pub fn rail(facts: &Facts, ports: Option<&Ports>) -> Rail {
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
    let waits = ports.is_some() || facts.asking.is_some() || facts.state == TaskState::NeedsYou;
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
pub fn narration(facts: &Facts, ports: Option<&Ports>) -> (String, Tone) {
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
        _ if facts.agents.is_empty() && facts.lead_done && ports.is_some() => {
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
        _ if ports.is_none() => {
            match prs.iter().all(|pr| pr.state == "MERGED") && !prs.is_empty() {
                true => ("All merged; its worktrees are kept.", Idle),
                false => ("Nothing waits on you.", Idle),
            }
        }
        _ => {
            if let Some(pr) = prs.iter().find(|pr| pr.state == "OPEN") {
                return (
                    format!("PR #{} is open: merge it when it's ready.", pr.number),
                    NeedsYou,
                );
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
        assert_eq!(trail(&f, None, &items), [lead()]);
        // Working, or asking, it's back.
        f.lead_status = Some(Status::Working);
        assert_eq!(trail(&f, None, &items), Vec::<Item>::new());
        f.lead_status = Some(Status::Done);
        f.asking = Some(Asking {
            item: lead(),
            dir: "/t".into(),
            name: "Lead".into(),
            options: None,
            permission: true,
            line: None,
        });
        assert_eq!(trail(&f, None, &items), Vec::<Item>::new());
        // Planning, with no agents yet: never.
        let task = started(0);
        let f = facts(&task, TaskState::Planning);
        assert_eq!(trail(&f, None, &[lead()]), Vec::<Item>::new());
    }

    #[test]
    fn done_agents_are_trail_once_review_starts() {
        let task = started(2);
        let mut f = facts(&task, TaskState::Waiting);
        f.agents[0].status = Some(Status::Done);
        f.agents[1].status = Some(Status::Done);
        let items = [lead(), agent(0), agent(1)];
        // Work done: the last agent waits with its ports, the other's not reviewed yet.
        assert_eq!(trail(&f, Some(&agent(1)), &items), [lead()]);
        // The Task diff's node joined: both agents are done steps.
        let diff = Item::Panel { id: 9 };
        f.diff = Some(diff.clone());
        let mut items = items.to_vec();
        items.push(diff.clone());
        assert_eq!(trail(&f, Some(&diff), &items), [lead(), agent(0), agent(1)]);
        // An agent working again (a comment sent) is back.
        f.agents[0].status = Some(Status::Working);
        assert_eq!(trail(&f, None, &items), [lead(), agent(1)]);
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
            trail(&f, Some(&pr_item("t/a1")), &items),
            [diff, pr_item("t/a0")]
        );
    }

    #[test]
    fn the_active_node_is_the_waiting_one_else_the_work() {
        let mut task = started(0);
        task.plan = Some(plan(2));
        let f = facts(&task, TaskState::PlanReady);
        let ports = canvas_ports::ports(&f);
        assert_eq!(active(&f, ports.as_ref()), [lead()]);
        // Planning: the lead.
        let task = started(0);
        let f = facts(&task, TaskState::Planning);
        assert_eq!(active(&f, None), [lead()]);
        // Agents working: them, not the lead watching.
        let task = started(2);
        let mut f = facts(&task, TaskState::Working);
        f.agents[1].status = Some(Status::Working);
        assert_eq!(active(&f, None), [agent(1)]);
        // To do: its task's node.
        let task = todo();
        let f = facts(&task, TaskState::Todo);
        assert_eq!(active(&f, None), [Item::Task { id: "t".into() }]);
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
        let rect = follow_rect(&canvas, &[lead()], Some(&ports), &drawn).unwrap();
        // From the task node's last `FOLLOW_BEFORE` to the ports' right edge.
        assert_eq!(rect.x, 300. - FOLLOW_BEFORE);
        let lead_rect = canvas.node(&lead()).unwrap().drawn_rect(Some(200.));
        let column = canvas::ports_rect(lead_rect, 4);
        assert_eq!(rect.x + rect.w, column.x + column.w);
        assert_eq!(rect.h, 200_f32.max(column.h));
        // Another node's ports don't count; nor do nodes not on the canvas.
        let other = follow_rect(&canvas, &[lead(), agent(0)], Some(&(agent(0), 3)), &drawn);
        assert_eq!(other.unwrap().x + other.unwrap().w, 400. + lead_rect.w);
        assert_eq!(follow_rect(&canvas, &[agent(0)], None, &drawn), None);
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
            rail(f, ports.as_ref())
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
            narration(f, ports.as_ref())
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
}
