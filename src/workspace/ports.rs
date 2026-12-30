//! A task flow's next-step ports in canvas mode (`canvas_ports.rs`): the facts they go by,
//! read from the workspace, and running a picked one through the paths the panels use.

use std::collections::HashMap;
use std::path::Path;

use gpui::{App, AppContext, Context, Window};

use super::Workspace;
use super::canvas_mode::FollowStep;
use crate::agent_hook::Status;
use crate::canvas::Item;
use crate::canvas_flow::{self, Attention, Rail, Tone};
use crate::canvas_ports::{self, AgentFacts, Asking, Facts, PortAct, Ports, PrFacts};
use crate::github;
use crate::panel::PanelType;
use crate::pr_actions;
use crate::pr_edit;
use crate::pr_status::PrStatus;
use crate::status::Level;
use crate::task_diff_view::TaskDiffView;
use crate::task_review_view::TaskReviewView;
use crate::task_view::{self, Answer, TaskState};
use crate::walkthrough_view::Subject;

/// Where the focused task's flow is, as the canvas' stage rail and narration show it.
pub struct FlowStage {
    pub id: String,
    pub title: String,
    pub rail: Rail,
    pub narration: String,
    pub tone: Tone,
}

/// A row of the canvas' task list: a task with a flow, how much it wants the user.
pub struct TaskRow {
    pub id: String,
    pub title: String,
    pub state: TaskState,
    pub attention: Attention,
}

/// A node waiting on the user, for its edge pointer: its task, the node, who waits there.
pub struct Waiting {
    pub task: String,
    pub node: Item,
    pub who: String,
}

impl Workspace {
    /// What task `id`'s flow waits on the user for (`canvas_ports::ports`), each set on a node
    /// on the canvas: the one waiting, else its task's (for one set only, the first; a set
    /// with neither is left out).
    pub fn canvas_ports(&self, id: &str, cx: &App) -> Vec<Ports> {
        let Some(facts) = self.port_facts(id, cx) else {
            return Vec::new();
        };
        self.ports_on_canvas(id, canvas_ports::ports(&facts))
    }

    /// `sets` of task `id` by nodes on the canvas: a set whose node isn't there goes on the
    /// task's node, one set per node.
    fn ports_on_canvas(&self, id: &str, sets: Vec<Ports>) -> Vec<Ports> {
        let canvas = &self.canvas.canvas;
        let task = Item::Task { id: id.to_string() };
        let mut on: Vec<Ports> = Vec::new();
        for mut set in sets {
            if !canvas.contains(&set.node) {
                set.node = task.clone();
            }
            if canvas.contains(&set.node) && !on.iter().any(|s| s.node == set.node) {
                on.push(set);
            }
        }
        on
    }

    /// Task `id`'s ports as the canvas draws them, and whether they're held (true): while its
    /// lead or an agent works, the ones from when its agents were last done stay where they
    /// were, inactive, instead of going and coming back as the lead takes a message; once
    /// it's all done, its ports then (the same or new ones) replace them.
    pub fn canvas_drawn_ports(&self, id: &str, cx: &App) -> (Vec<Ports>, bool) {
        let live = self.canvas_ports(id, cx);
        let working = self.task_state(id) == Some(TaskState::Working);
        match self.canvas.held_ports.get(id) {
            Some(held) if working && live.is_empty() => {
                (self.ports_on_canvas(id, held.clone()), true)
            }
            _ => (live, false),
        }
    }

    /// Keeps task `id`'s ports while its agents are done, for `canvas_drawn_ports` to hold
    /// once one of its Claudes works; drops them at any other step but working.
    fn canvas_hold_ports(&mut self, id: &str, cx: &App) {
        let Some(facts) = self.port_facts(id, cx) else {
            self.canvas.held_ports.remove(id);
            return;
        };
        match facts.state {
            TaskState::Waiting => {
                let sets = canvas_ports::ports(&facts);
                self.canvas.held_ports.insert(id.to_string(), sets);
            }
            TaskState::Working => {}
            _ => {
                self.canvas.held_ports.remove(id);
            }
        }
    }

    /// Each of task `id`'s waiting nodes with how many ports it shows, as its flow keeps them
    /// (none while collapsed: only its label row); held ones too (`canvas_drawn_ports`).
    fn canvas_port_counts(&self, id: &str, cx: &App) -> Vec<(Item, usize)> {
        (self.canvas_drawn_ports(id, cx).0.into_iter())
            .map(|set| {
                let count = match self.canvas_ports_collapsed(&set) {
                    true => 0,
                    false => set.ports.len(),
                };
                (set.node, count)
            })
            .collect()
    }

    /// Whether a set of ports draws collapsed to its label row: as the user toggled it on its
    /// node, else collapsed unless it holds its task's suggested port, so a task with several
    /// waiting nodes shows one column open.
    pub fn canvas_ports_collapsed(&self, set: &Ports) -> bool {
        (self.canvas.ports_toggled.get(&set.node).copied()).unwrap_or(set.suggested().is_none())
    }

    /// Collapses (or opens) the ports' column by waiting node `node`; the flow lays out again
    /// with the room it takes now (`canvas_sync_ports`).
    pub fn canvas_collapse_ports(&mut self, node: &Item, collapsed: bool, cx: &mut Context<Self>) {
        self.canvas.ports_toggled.insert(node.clone(), collapsed);
        cx.notify();
    }

    fn port_facts(&self, id: &str, cx: &App) -> Option<Facts<'_>> {
        let task = self.tasks.iter().find(|task| task.id == id)?;
        let canvas = &self.canvas.canvas;
        let statuses = self.pr_statuses.read(cx);
        let updates = self.stack_updates.read(cx);
        let lead_dir = self.task_dir(id);
        let asks = |item: Item, dir: &Path, name: &str, live: &task_view::Live| {
            (live.status == Some(Status::NeedsPermission)).then(|| Asking {
                item,
                dir: dir.to_path_buf(),
                name: name.to_string(),
                options: task_view::answerable(live).map(|question| {
                    (question.options.iter())
                        .map(|option| (option.label.clone(), option.description.clone()))
                        .collect()
                }),
                permission: live.questions.is_empty() && !live.startup,
                startup: live.startup,
                line: live.line.clone(),
            })
        };
        let lives = self.agents_live(task);
        let agent_asks = (task.agents.iter().zip(&lives)).find_map(|(agent, live)| {
            let item = Item::Agent {
                worktree: agent.worktree.clone(),
            };
            asks(item, &agent.worktree, &agent.name, live)
        });
        let lead_asks = lead_dir.as_ref().and_then(|dir| {
            let note = self.progress_note(id, &crate::task_mcp::Author::Lead);
            let live = self.claude_live(dir, note);
            let item = Item::Lead { task: id.into() };
            asks(item, dir, "Lead", &live)
        });
        let agents = (task.agents.iter().zip(&lives))
            .map(|(agent, live)| {
                let pr = match statuses.get(&agent.worktree) {
                    PrStatus::Pr(pr) => Some(PrFacts {
                        repo: agent.repo.clone(),
                        branch: agent.branch.clone(),
                        number: pr.number,
                        url: pr.url.clone(),
                        state: pr.state.clone(),
                        base: pr.base_ref_name.clone(),
                        shown: canvas.contains(&Item::Pr {
                            repo: agent.repo.clone(),
                            branch: agent.branch.clone(),
                        }),
                        behind: (updates.plan_of(&agent.worktree)).and_then(|plan| {
                            let key = plan.key();
                            Some((updates.plan_behind(&key)?.to_string(), key))
                        }),
                    }),
                    _ => None,
                };
                AgentFacts {
                    name: agent.name.clone(),
                    worktree: agent.worktree.clone(),
                    repo: agent.repo.clone(),
                    branch: agent.branch.clone(),
                    status: live.status,
                    pr,
                    pr_action: pr_actions::offered(agent, statuses, None),
                }
            })
            .collect();
        let comments = (task.agents.iter())
            .filter_map(|agent| self.reviews.get(&agent.worktree))
            .map(|review| review.read(cx).comments().len())
            .sum();
        // Its Task diff, as a node of its flow.
        let diff = (self.panels.iter())
            .filter(|panel| panel.kind == PanelType::TaskDiff)
            .filter(|panel| {
                (panel.view.clone().downcast::<TaskDiffView>())
                    .is_ok_and(|view| view.read(cx).task() == id)
            })
            .map(|panel| Item::Panel { id: panel.id })
            .find(|item| canvas.flow_of(item) == Some(id));
        let lead_status = (lead_dir.as_ref()).and_then(|dir| self.claude_status(dir));
        Some(Facts {
            task,
            state: self.task_state_of(task),
            chain_finishes: self.chain_finishes(id),
            lead_done: lead_status == Some(Status::Done),
            lead_status,
            asking: agent_asks.or(lead_asks),
            agents,
            comments,
            diff,
            walkthrough: task.walkthrough.is_some(),
            kept: self.canvas.kept.contains(id),
        })
    }

    /// Has each flow's ranks with its waiting nodes leave room for their ports and its done nodes
    /// shrink to its trail (`canvas_flow::trail`), laid out again when that changed; a
    /// finished task's flow folds back into its node.
    pub fn canvas_sync_ports(&mut self, cx: &mut Context<Self>) {
        // A Claude panel's node put there (or restored) at its own size.
        self.canvas_mark_claude();
        // A started task's node put on the canvas by any way gets its flow.
        self.canvas_ensure_flows(cx);
        let tasks: Vec<String> = (self.canvas.canvas.flows.iter())
            .map(|flow| flow.task.clone())
            .collect();
        let mut changed = false;
        for id in &tasks {
            let finished = (self.tasks.iter())
                .find(|task| task.id == *id)
                .is_some_and(|task| self.task_state_of(task) == TaskState::Finished);
            if finished {
                let items = (self.canvas.canvas.flow(id)).map_or(Vec::new(), |f| f.items.clone());
                for item in &items {
                    self.canvas.canvas.remove(item);
                }
                changed |= !items.is_empty();
            }
            self.canvas_hold_ports(id, cx);
            let ports = self.canvas_port_counts(id, cx);
            let waiting: Vec<Item> = ports.iter().map(|(item, _)| item.clone()).collect();
            let items = (self.canvas.canvas.flow(id)).map_or(Vec::new(), |f| f.items.clone());
            let trail = (self.port_facts(id, cx))
                .map(|facts| canvas_flow::trail(&facts, &waiting, &items))
                .unwrap_or_default();
            changed |= self.canvas.canvas.set_ports(id, ports);
            changed |= self.canvas.canvas.set_trail(id, &trail);
        }
        if changed {
            self.canvas_lay_out(&[], cx);
        }
    }

    /// The task whose flow the user looks at: the one of the node selected or focused last
    /// that's in a flow.
    pub fn canvas_focused_task(&self) -> Option<String> {
        canvas_flow::focused_task(&self.canvas.canvas, &self.canvas.history).map(str::to_string)
    }

    /// The tasks with a flow on the canvas, those wanting the user most first
    /// (`canvas_flow::by_attention`): the canvas' task list.
    pub fn canvas_task_rows(&self, cx: &App) -> Vec<TaskRow> {
        let rows = (self.canvas.canvas.flows.iter())
            .filter_map(|flow| {
                let facts = self.port_facts(&flow.task, cx)?;
                let ports = self.canvas_ports(&flow.task, cx);
                let attention = canvas_flow::attention(&facts, &ports);
                let row = TaskRow {
                    id: flow.task.clone(),
                    title: facts.task.title.clone(),
                    state: facts.state,
                    attention,
                };
                Some((row, attention))
            })
            .collect();
        (canvas_flow::by_attention(rows).into_iter())
            .map(|(row, _)| row)
            .collect()
    }

    /// The nodes waiting on the user (each with its ports), in the task list's order; a
    /// task's with the suggested port first.
    pub fn canvas_waiting(&self, cx: &App) -> Vec<Waiting> {
        (self.canvas_task_rows(cx).into_iter())
            .filter(|row| matches!(row.attention, Attention::Asking | Attention::Waiting))
            .flat_map(|row| {
                let Some(facts) = self.port_facts(&row.id, cx) else {
                    return Vec::new();
                };
                let mut sets = self.canvas_ports(&row.id, cx);
                // Stable: the suggested set first, the others in their order.
                sets.sort_by_key(|set| set.suggested().is_none());
                (sets.into_iter())
                    .map(|set| Waiting {
                        who: canvas_flow::waiting_who(&facts, &set.node),
                        node: set.node,
                        task: row.id.clone(),
                    })
                    .collect()
            })
            .collect()
    }

    /// Notes `item` as the node the user looks at, unselected: its task's focused (a port
    /// picked, answered in place).
    pub fn canvas_focus_task_of(&mut self, item: &Item, cx: &mut Context<Self>) {
        self.canvas_note_focus(item.clone());
        cx.notify();
    }

    /// The task list's row or an edge pointer clicked: task `id` focused, its waiting node
    /// (else its active one) selected, and the camera to where its flow is as Follow shows it
    /// (with the nodes' drawn heights `drawn_h`). Follow then goes on from there.
    pub fn canvas_go_to_task(
        &mut self,
        id: &str,
        drawn_h: &HashMap<Item, f32>,
        cx: &mut Context<Self>,
    ) {
        let Some(facts) = self.port_facts(id, cx) else {
            return;
        };
        let ports = self.canvas_ports(id, cx);
        let active = canvas_flow::active(&facts, &ports);
        let canvas = &self.canvas.canvas;
        let node = (active.iter().find(|item| canvas.contains(item)).cloned())
            .unwrap_or(Item::Task { id: id.to_string() });
        let waiting = canvas
            .flow(id)
            .map_or(Vec::new(), |flow| flow.ports.clone());
        let rect = canvas_flow::follow_rect(canvas, &active, &waiting, drawn_h);
        self.canvas_select(Some(node), cx);
        // Noted as followed: Follow doesn't move the camera again for this step.
        self.canvas.followed = Some(FollowStep {
            task: id.to_string(),
            active,
            waiting: !ports.is_empty(),
        });
        let viewport = self.canvas_viewport();
        if let Some(rect) = rect
            && viewport.0 > 0.
            && viewport.1 > 0.
        {
            self.move_camera(canvas_flow::follow_camera(rect, viewport), cx);
        }
    }

    /// Where the focused task's flow is: its id and title, its stage on the rail and a line on
    /// what's happening (`canvas_flow::rail`, `narration`).
    pub fn canvas_stage(&self, cx: &App) -> Option<FlowStage> {
        let id = self.canvas_focused_task()?;
        let facts = self.port_facts(&id, cx)?;
        let ports = self.canvas_ports(&id, cx);
        let (narration, tone) = canvas_flow::narration(&facts, &ports);
        Some(FlowStage {
            title: facts.task.title.clone(),
            rail: canvas_flow::rail(&facts, &ports),
            narration,
            tone,
            id,
        })
    }

    /// Follow: once the focused task's flow is at a new step (its active nodes changed:
    /// `canvas_flow::active`), the camera eases to it (`follow_rect` with the nodes' drawn
    /// heights `drawn_h`). A task focused anew is only noted: the camera never jumps to another
    /// task by itself, and a pan by hand stays until the next step.
    pub fn canvas_follow(&mut self, drawn_h: &HashMap<Item, f32>, cx: &mut Context<Self>) {
        let Some(id) = self.canvas_focused_task() else {
            self.canvas.followed = None;
            return;
        };
        let Some(facts) = self.port_facts(&id, cx) else {
            return;
        };
        let ports = self.canvas_ports(&id, cx);
        let active = canvas_flow::active(&facts, &ports);
        let step = Some(FollowStep {
            task: id.clone(),
            active: active.clone(),
            waiting: !ports.is_empty(),
        });
        let same_task = (self.canvas.followed.as_ref()).is_some_and(|step| step.task == id);
        if self.canvas.followed == step {
            return;
        }
        // Not yet drawn: nothing to move to yet.
        let viewport = self.canvas_viewport();
        if viewport.0 <= 0. || viewport.1 <= 0. {
            return;
        }
        let canvas = &self.canvas.canvas;
        let waiting = canvas
            .flow(&id)
            .map_or(Vec::new(), |flow| flow.ports.clone());
        let Some(rect) = canvas_flow::follow_rect(canvas, &active, &waiting, drawn_h) else {
            return;
        };
        self.canvas.followed = step;
        if same_task && !self.canvas.follow_off {
            let to = canvas_flow::follow_camera(rect, viewport);
            if to != self.canvas.canvas.camera {
                self.move_camera(to, cx);
            }
        }
    }

    /// What a trail node's lead or agent Claude is doing, for its dot.
    pub fn canvas_trail_status(&self, item: &Item) -> Option<Status> {
        match item {
            Item::Lead { task } => self.claude_status(&self.task_dir(task)?),
            Item::Agent { worktree } => self.claude_status(worktree),
            _ => None,
        }
    }

    /// Opens trail node `item` again in place, or shrinks it back (`open`); its flow is laid
    /// out again.
    pub fn canvas_open_trail(&mut self, item: &Item, open: bool, cx: &mut Context<Self>) {
        self.canvas.canvas.open_trail(item, open);
        let Some(id) = self.canvas.canvas.flow_of(item).map(str::to_string) else {
            return;
        };
        let waiting: Vec<Item> = (self.canvas.canvas.flow(&id)).map_or(Vec::new(), |flow| {
            flow.ports.iter().map(|p| p.0.clone()).collect()
        });
        let items = (self.canvas.canvas.flow(&id)).map_or(Vec::new(), |f| f.items.clone());
        let trail = (self.port_facts(&id, cx))
            .map(|facts| canvas_flow::trail(&facts, &waiting, &items))
            .unwrap_or_default();
        if self.canvas.canvas.set_trail(&id, &trail) {
            self.canvas_lay_out(&[], cx);
        }
        cx.notify();
    }

    /// Types `said` into task `id`'s lead's Claude; a warning when it isn't open.
    pub fn canvas_ask_lead(&mut self, id: &str, said: &str, cx: &mut Context<Self>) {
        let sent = (self.task_dir(id)).is_some_and(|dir| self.submit_to(&dir, said, cx));
        if !sent {
            let text = "The lead's Claude isn't open: open it from its node's menu.";
            self.report(Level::Warning, text, cx);
        }
    }

    /// Does what port `act` of task `id` says (`text`: what its box had), from node `node`.
    pub fn canvas_run_port(
        &mut self,
        id: &str,
        node: &Item,
        act: &PortAct,
        text: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // A task started before it had a flow gets one now: what the port adds goes in it, where
        // its preview showed.
        self.canvas.canvas.start_flow(id);
        let text = text.unwrap_or_default();
        let lead_says = |this: &mut Self, said: String, cx: &mut Context<Self>| {
            this.canvas_ask_lead(id, &said, cx)
        };
        match act {
            PortAct::Task(action) => self.do_task_action(id, *action, window, cx),
            PortAct::RunPlan => {
                let Some(plan) = (self.tasks.iter().find(|task| task.id == id))
                    .and_then(|task| task.plan.clone())
                else {
                    return;
                };
                if let Err(err) = self.start_agents(id, plan.agents, None, window, cx) {
                    self.report(Level::Error, err, cx);
                }
            }
            PortAct::AskLead => lead_says(self, format!("Change the plan: {text}"), cx),
            PortAct::PlanAgain => lead_says(self, "Plan again: propose a new plan.".into(), cx),
            PortAct::PlanAgainNote => {
                lead_says(self, format!("Plan again, with this in mind: {text}"), cx)
            }
            PortAct::EditPlan => {
                self.canvas_open_from(node.clone(), |ws| {
                    ws.open_task(id, window, cx);
                });
            }
            PortAct::DiscardPlan => {
                if let Some(task) = self.tasks.iter_mut().find(|task| task.id == id) {
                    task.plan = None;
                    task.start_error = None;
                }
                self.refresh_task_views(id, cx);
            }
            PortAct::Answer(dir, answer) => self.answer_claude(dir, answer, cx),
            PortAct::TypeAnswer(dir, options) => {
                let answer = Answer::Text {
                    options: *options,
                    text,
                };
                self.answer_claude(dir, &answer, cx)
            }
            PortAct::OpenClaude(Item::Agent { worktree }) => {
                self.canvas_open_claude(worktree, window, cx)
            }
            PortAct::OpenClaude(_) => self.open_lead(id, window, cx),
            PortAct::ReviewChanges => {
                let mut panel = None;
                self.canvas_open_from(node.clone(), |ws| {
                    panel = ws.open_task_diff(id, window, cx);
                });
                // In the flow, after its agents.
                if let Some(panel) = panel
                    && self.canvas.canvas.flow(id).is_some()
                {
                    let item = Item::Panel { id: panel };
                    self.canvas.canvas.join_flow(id, item.clone(), node.clone());
                    self.canvas_lay_out(&[], cx);
                    self.canvas_focus(&item, cx);
                }
            }
            PortAct::WalkMeThrough => {
                let subject = Subject::Task(id.to_string());
                let has = (self.tasks.iter()).any(|t| t.id == id && t.walkthrough.is_some());
                self.canvas_open_from(node.clone(), |ws| match has {
                    true => {
                        ws.open_walkthrough(&subject, window, cx);
                    }
                    false => ws.generate_walkthrough(&subject, window, cx),
                });
            }
            PortAct::CreatePr(steps) => {
                for (worktree, action) in steps {
                    self.run_pr_action(worktree, *action, cx);
                }
            }
            PortAct::SendComments => {
                let Some(panel) = self.open_task_review(id, window, cx) else {
                    return;
                };
                let view = (self.panel(panel))
                    .and_then(|panel| panel.view.clone().downcast::<TaskReviewView>().ok());
                if let Some(view) = view {
                    self.send_task_review(&view, false, window, cx);
                }
            }
            PortAct::AskAgent(worktree) => self.ask_agent(worktree, text, window, cx),
            PortAct::Merge(worktree, pr) => {
                self.port_pr_command(worktree, pr, PrCommand::Merge, cx)
            }
            PortAct::ClosePr(worktree, pr) => {
                self.port_pr_command(worktree, pr, PrCommand::Close, cx)
            }
            PortAct::Reopen(worktree, pr) => {
                self.port_pr_command(worktree, pr, PrCommand::Reopen, cx)
            }
            PortAct::UpdateFromBase(key) => {
                let updates = self.stack_updates.clone();
                updates.update(cx, |updates, cx| updates.ask_confirm(key, true, cx));
            }
            PortAct::RequestReview(url) => cx.open_url(url),
            PortAct::KeepWorktrees => {
                self.canvas.kept.insert(id.to_string());
                cx.notify();
            }
        }
    }

    /// Whether a port's merge, close or reopen of the PR in `worktree` is under way.
    pub fn canvas_pr_busy(&self, worktree: &Path) -> bool {
        self.canvas.pr_busy.contains(worktree)
    }

    /// Merges, closes or reopens `pr` (checked out in `worktree`) in the background; what it
    /// did to the status bar, its PR looked up again.
    fn port_pr_command(
        &mut self,
        worktree: &Path,
        pr: &PrFacts,
        command: PrCommand,
        cx: &mut Context<Self>,
    ) {
        let Some(repo) = pr_edit::pr_repo(&pr.url) else {
            let text = format!(
                "Couldn't tell #{}'s repo on GitHub from its link.",
                pr.number
            );
            self.report(Level::Error, text, cx);
            return;
        };
        if !self.canvas.pr_busy.insert(worktree.to_path_buf()) {
            return;
        }
        cx.notify();
        let (gh, dir, number) = (self.gh_program.clone(), worktree.to_path_buf(), pr.number);
        let job = cx.background_spawn(async move {
            match command {
                PrCommand::Merge => github::merge_pr(&gh, &dir, &repo, number),
                PrCommand::Close => github::set_pr_open(&gh, &dir, &repo, number, false),
                PrCommand::Reopen => github::set_pr_open(&gh, &dir, &repo, number, true),
            }
        });
        let worktree = worktree.to_path_buf();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.canvas.pr_busy.remove(&worktree);
                match result {
                    Ok(()) => {
                        let done = match command {
                            PrCommand::Merge => "Merged",
                            PrCommand::Close => "Closed",
                            PrCommand::Reopen => "Reopened",
                        };
                        this.report(Level::Info, format!("{done} #{number}."), cx);
                    }
                    Err(err) => this.report(Level::Error, err, cx),
                }
                (this.pr_statuses).update(cx, |statuses, cx| statuses.refresh(&worktree, cx));
                cx.notify();
            });
        })
        .detach();
    }
}

#[derive(Clone, Copy)]
enum PrCommand {
    Merge,
    Close,
    Reopen,
}
