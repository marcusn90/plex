//! The workspace Claude's requests (`task_mcp::Request`): proposing a chain of tasks, updating,
//! accepting, discarding, starting and showing them, by the Task panel's rules
//! (`TaskAction::of`), answered with what became of each task.

use gpui::{Context, Window};

use super::Workspace;
use crate::task;
use crate::task_mcp::{Outcome, Proposal, Reply, Request, TaskUpdate};
use crate::task_view::TaskAction;

impl Workspace {
    /// Does `request` (unless it couldn't be read), never asking the user: what needs them is
    /// refused, saying why.
    pub(super) fn answer_request(
        &mut self,
        request: Result<Request, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        let request = match request {
            Ok(request) => request,
            Err(err) => return vec![Outcome::refused("", err)],
        };
        match request {
            Request::Propose { tasks } => self.propose_chain(tasks, cx),
            Request::Update(update) => vec![self.update_requested(update, cx)],
            Request::Accept { ids } => self.answer_action(&ids, TaskAction::Accept, window, cx),
            Request::Discard { ids } => self.answer_action(&ids, TaskAction::Discard, window, cx),
            Request::Start { ids, run } => (ids.iter())
                .map(|id| self.start_requested(id, run, window, cx))
                .collect(),
            Request::RunChain { id } => vec![self.run_chain_requested(&id, window, cx)],
            Request::Open { id, chain } => vec![self.open_requested(&id, chain, window, cx)],
        }
    }

    /// Adds `tasks` as proposed, in order; a taken id gets another, the dependents later in
    /// the list following it.
    fn propose_chain(&mut self, tasks: Vec<Proposal>, cx: &mut Context<Self>) -> Reply {
        // (asked for, given)
        let mut renamed: Vec<(String, String)> = Vec::new();
        let mut reply = Vec::new();
        for proposal in tasks {
            let links = proposal.links.join("\n");
            let asked = proposal.id.trim().to_string();
            let added = (self.propose_task(&asked, &proposal.summary, &links, cx))
                .or_else(|_| self.propose_task("", &proposal.summary, &links, cx));
            let id = match added {
                Ok(id) => id,
                Err(err) => {
                    reply.push(Outcome::refused(&asked, err));
                    continue;
                }
            };
            let mut note = "proposed".to_string();
            if !asked.is_empty() && asked != id {
                note = format!("proposed as {id}: {asked} was taken");
                renamed.push((asked, id.clone()));
            }
            let depends_on: Vec<String> = (proposal.depends_on.iter())
                .map(|dep| match renamed.iter().find(|(asked, _)| asked == dep) {
                    Some((_, given)) => given.clone(),
                    None => dep.clone(),
                })
                .collect();
            match self.set_depends_on(&id, &depends_on) {
                Ok(()) => {
                    let task = self.tasks.iter().find(|task| task.id == id);
                    let kept = task.map(|task| task.depends_on.clone()).unwrap_or_default();
                    let dropped: Vec<&str> = (depends_on.iter())
                        .filter(|dep| !kept.contains(dep))
                        .map(String::as_str)
                        .collect();
                    if !kept.is_empty() {
                        note.push_str(&format!(", depending on {}", kept.join(", ")));
                    }
                    if !dropped.is_empty() {
                        note.push_str(&format!("; not on {}: no such task", dropped.join(", ")));
                    }
                }
                Err(err) => note.push_str(&format!(", without its dependencies: {err}")),
            }
            reply.push(Outcome::done(&id, note));
        }
        self.refresh_all_task_views(cx);
        reply
    }

    /// Changes task `update.id` as the Task panel's Edit does: refused once started.
    fn update_requested(&mut self, update: TaskUpdate, cx: &mut Context<Self>) -> Outcome {
        let id = update.id;
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return Outcome::refused(&id, format!("there's no task {id}"));
        };
        if let Some(dep) = (update.depends_on.iter().flatten())
            .find(|dep| !self.tasks.iter().any(|task| task.id == **dep))
        {
            return Outcome::refused(&id, format!("there's no task {dep} to depend on"));
        }
        let title = update.title.unwrap_or_else(|| task.title.clone());
        let summary = update.summary.unwrap_or_else(|| task.summary.clone());
        let links = update
            .links
            .unwrap_or_else(|| task.links.clone())
            .join("\n");
        let depends_on = update.depends_on.unwrap_or_else(|| task.depends_on.clone());
        match self.change_task(&id, &title, &summary, &links, &depends_on) {
            Ok(queued) => {
                self.refresh_all_task_views(cx);
                self.refresh_chain_views(cx);
                let task = self.tasks.iter().find(|task| task.id == id);
                let waits = || task.map(|task| task::waiting_on(task, &self.tasks).join(", "));
                let proposed = task.is_some_and(|task| {
                    task.stage == task::Stage::Proposed && task::waits_on_running(task, &self.tasks)
                });
                let note = if queued {
                    format!(
                        "updated; queued: it runs by itself after {} once that's done",
                        waits().unwrap_or_default()
                    )
                } else if proposed {
                    format!(
                        "updated; not queued while proposed: once accepted, run_chain runs it \
                        after {}",
                        waits().unwrap_or_default()
                    )
                } else {
                    "updated".to_string()
                };
                Outcome::done(&id, note)
            }
            Err(err) => Outcome::refused(&id, err),
        }
    }

    /// Why task `id` doesn't offer `action` (`TaskAction::of`), if it doesn't.
    fn not_offered(&self, id: &str, action: TaskAction) -> Option<String> {
        let Some(task) = self.tasks.iter().find(|task| task.id == id) else {
            return Some(format!("there's no task {id}"));
        };
        let state = self.task_state_of(task);
        let offered = TaskAction::of(task, state, false).contains(&action);
        (!offered).then(|| {
            format!(
                "it's {}: {} isn't offered for it",
                state.label().to_lowercase(),
                action.label()
            )
        })
    }

    /// Accept or Discard of tasks `ids`, as the Tasks panel's bulk action (`do_tasks`).
    fn answer_action(
        &mut self,
        ids: &[String],
        action: TaskAction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Reply {
        // Accepted already (by the user, or a call asked again): it's to do, as asked, though
        // waiting on its dependencies it says Blocked.
        let accepted = |id: &String| {
            action == TaskAction::Accept
                && (self.tasks.iter())
                    .any(|task| task.id == *id && task.stage == task::Stage::Todo && !task.archived)
        };
        let reply: Reply = (ids.iter())
            .map(|id| match self.not_offered(id, action) {
                Some(_) if accepted(id) => Outcome::done(id, "already accepted: it's to do"),
                Some(why) => Outcome::refused(id, why),
                None => {
                    let done = match action {
                        TaskAction::Discard => "discarded",
                        _ => "accepted: it's to do",
                    };
                    Outcome::done(id, done)
                }
            })
            .collect();
        let ids: Vec<String> = (reply.iter())
            .filter(|outcome| outcome.ok)
            .map(|outcome| outcome.id.clone())
            .collect();
        self.do_tasks(&ids, action, window, cx);
        reply
    }

    /// Start (or `run`) task `id`, as its Task panel's button; one waiting on its
    /// dependencies is refused instead of asking the user to start it anyway.
    fn start_requested(
        &mut self,
        id: &str,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        let action = if run {
            TaskAction::Run
        } else {
            TaskAction::Start
        };
        if let Some(why) = self.not_offered(id, action) {
            return Outcome::refused(id, why);
        }
        if let Some(task) =
            (self.tasks.iter()).find(|task| task.id == id && task::is_blocked(task, &self.tasks))
        {
            let waits = task::waiting_on(task, &self.tasks).join(", ");
            return Outcome::refused(
                id,
                format!("blocked by {waits}, not done yet; use run_chain to run them first"),
            );
        }
        self.do_task_action(id, action, window, cx);
        let done = if run {
            "running in auto mode"
        } else {
            "started: its lead plans it"
        };
        Outcome::done(id, done)
    }

    /// Run chain on task `id`: its dependencies run first. One with nothing left to wait for
    /// is just run.
    fn run_chain_requested(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        if self.not_offered(id, TaskAction::RunChain).is_none() {
            let chain = task::chain(id, &self.tasks);
            self.do_task_action(id, TaskAction::RunChain, window, cx);
            return Outcome::done(
                id,
                format!(
                    "running its chain, each task once its dependencies are done: {}",
                    chain.join(" → ")
                ),
            );
        }
        if self.tasks.iter().any(|task| task.id == id && task.chained) {
            return Outcome::done(id, "already queued to run in its chain");
        }
        let blocked =
            (self.tasks.iter()).any(|task| task.id == id && task::is_blocked(task, &self.tasks));
        if !blocked && self.not_offered(id, TaskAction::Run).is_none() {
            self.do_task_action(id, TaskAction::Run, window, cx);
            return Outcome::done(
                id,
                "nothing it depends on is left to do: running it in auto mode",
            );
        }
        let why = self
            .not_offered(id, TaskAction::RunChain)
            .unwrap_or_default();
        Outcome::refused(id, why)
    }

    /// Shows task `id`: its Task panel (its node in canvas mode), or with `chain` the chain
    /// it's in (`open_chain`).
    fn open_requested(
        &mut self,
        id: &str,
        chain: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Outcome {
        if !self.tasks.iter().any(|task| task.id == id) {
            return Outcome::refused(id, format!("there's no task {id}"));
        }
        if chain {
            self.open_chain(id, window, cx);
            Outcome::done(id, "showing the chain it's in")
        } else {
            self.show_task(id, None, window, cx);
            Outcome::done(id, "shown")
        }
    }
}
