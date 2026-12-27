//! A task flow's next-step ports in canvas mode (`canvas_ports.rs`): the facts they go by,
//! read from the workspace, and running a picked one through the paths the panels use.

use std::path::Path;

use gpui::{App, AppContext, Context, Window};

use super::Workspace;
use crate::agent_hook::Status;
use crate::canvas::Item;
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

impl Workspace {
    /// What task `id`'s flow waits on the user for, on a node on the canvas: the one waiting,
    /// else its task's; `None` without either.
    pub fn canvas_ports(&self, id: &str, cx: &App) -> Option<Ports> {
        let canvas = &self.canvas.canvas;
        let facts = self.port_facts(id, cx)?;
        let mut ports = canvas_ports::ports(&facts)?;
        if !canvas.contains(&ports.node) {
            ports.node = Item::Task { id: id.to_string() };
        }
        canvas.contains(&ports.node).then_some(ports)
    }

    fn port_facts(&self, id: &str, cx: &App) -> Option<Facts<'_>> {
        let task = self.tasks.iter().find(|task| task.id == id)?;
        let canvas = &self.canvas.canvas;
        let statuses = self.pr_statuses.read(cx);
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
                permission: live.questions.is_empty(),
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
        let agents = (task.agents.iter())
            .map(|agent| {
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
                    }),
                    _ => None,
                };
                AgentFacts {
                    name: agent.name.clone(),
                    worktree: agent.worktree.clone(),
                    repo: agent.repo.clone(),
                    branch: agent.branch.clone(),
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
        Some(Facts {
            task,
            state: self.task_state_of(task),
            chain_finishes: self.chain_finishes(id),
            lead_done: (lead_dir.as_ref()).and_then(|dir| self.claude_status(dir))
                == Some(Status::Done),
            asking: agent_asks.or(lead_asks),
            agents,
            comments,
            diff,
            walkthrough: task.walkthrough.is_some(),
            kept: self.canvas.kept.contains(id),
        })
    }

    /// Has each flow's rank with its waiting node leave room for its ports, laid out again
    /// when that changed; a finished task's flow folds back into its node.
    pub fn canvas_sync_ports(&mut self, cx: &mut Context<Self>) {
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
            let ports = (self.canvas_ports(id, cx)).map(|ports| (ports.node, ports.ports.len()));
            changed |= self.canvas.canvas.set_ports(id, ports);
        }
        if changed {
            self.canvas_lay_out(&[], cx);
        }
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
