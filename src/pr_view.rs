//! Pull request panel (docs/GITHUB.md): for the branch checked out in a folder, what GitHub
//! setup is missing (with how to fix it), else a form creating its PR, or its PR's title and
//! description to edit; Generate writes the description with Claude Code. A task agent's branch
//! split into stacked PRs shows each part's PR the same way (picked above the form), with
//! Re-split and Restack.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems,
    SharedString, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::github::{self, NewPr, PullRequest, Ready, Setup};
use crate::icon::{Icon, icon, icon_button};
use crate::markdown;
use crate::markdown_view;
use crate::paths::{folder_name, shell_word};
use crate::pr_status;
use crate::stack::{self, Stack};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const FONT_SIZE: Rems = Rems(0.8125);
const LINE_HEIGHT: Rems = Rems(1.125);
const SMALL_FONT_SIZE: Rems = Rems(0.6875);

/// Emitted to run a setup command (`gh auth login`, `brew install gh`) in a terminal in the
/// panel's folder; the workspace opens one.
pub struct RunInTerminal {
    pub title: String,
    pub command: String,
}

/// Emitted when talking to GitHub failed, for the status bar; also shown in the panel.
pub struct PrFailed(pub String);

/// Emitted with the branch's newest PR (any state) or `None`, each time the panel looked it up
/// (also after creating or updating one); the workspace's `PrStatuses` keeps it.
pub struct PrFound(pub Option<PullRequest>);

/// `PrFound` for part `part` (branch `branch`) of the agent's stack; the workspace keeps it in
/// `PrStatuses` and saves the PR with the stack.
pub struct PartPrFound {
    pub part: usize,
    pub branch: String,
    pub pr: Option<PullRequest>,
}

/// Emitted by "Split into stacked PRs" / "Re-split": the workspace opens the split panel for
/// the panel's folder.
pub struct OpenSplit(pub PathBuf);

/// What the panel shows.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Checking,
    // A setup step is missing (never `Setup::Ready`).
    Missing(Setup),
    // Ready; looking for the branch's PR.
    Loading(Ready),
    // No open PR: the form making one (`PrView::closed` says if an earlier one was merged or
    // closed).
    Create(Ready),
    // The branch's open (or draft) PR.
    Pr(Ready, PullRequest),
}

pub struct PrView {
    // The worktree (or repo folder) whose checked-out branch the PR is from.
    dir: PathBuf,
    // `gh` to run; a stand-in in tests.
    gh: PathBuf,
    // Claude Code to run for Generate; a stand-in in tests.
    claude: PathBuf,
    shown: Shown,
    title_input: Entity<TextInput>,
    base_input: Entity<TextInput>,
    body_input: Entity<TextInput>,
    // The user's own instructions for Generate, added to its prompt; kept for regenerating.
    instructions_input: Entity<TextInput>,
    draft: bool,
    // The description shows rendered as Markdown instead of its text box.
    preview: bool,
    // The branch's newest PR when it's merged or closed; shown above the form.
    closed: Option<PullRequest>,
    // Title and body a new PR starts with (a task agent's), instead of the commit's subject.
    prefill: Option<(String, String)>,
    // Creating, updating or generating; buttons wait.
    busy: bool,
    // Claude Code is writing the description.
    generating: bool,
    // Whether the repo has a pull request template; `None` until looked up (when ready).
    has_template: Option<bool>,
    // Why the last create / update / lookup failed.
    error: Option<String>,
    // A task agent's branch can be split into stacked PRs (set by the workspace).
    can_split: bool,
    // Its stack, once split.
    stack: Option<Stack>,
    // The stack's part shown (its index), else the branch itself.
    part: Option<usize>,
    // The part below the shown one was merged: Restack moves this one onto the base branch.
    below_merged: bool,
    focus_handle: FocusHandle,
}

impl EventEmitter<RunInTerminal> for PrView {}
impl EventEmitter<PrFailed> for PrView {}
impl EventEmitter<PrFound> for PrView {}
impl EventEmitter<PartPrFound> for PrView {}
impl EventEmitter<OpenSplit> for PrView {}

impl PrView {
    /// The panel for `dir`'s branch, running `gh` (and `claude` to generate a description);
    /// checks the setup right away.
    pub fn new(dir: PathBuf, gh: PathBuf, claude: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            dir,
            gh,
            claude,
            shown: Shown::Checking,
            title_input: cx.new(|cx| TextInput::new(false, "Title", cx)),
            base_input: cx.new(|cx| TextInput::new(false, "Branch to merge into", cx)),
            body_input: cx.new(|cx| {
                TextInput::new(true, "What it changes and why…", cx)
                    .wrapped(20)
                    .min_lines(8)
            }),
            instructions_input: cx.new(|cx| {
                TextInput::new(true, "Extra instructions for Generate (optional)", cx).wrapped(4)
            }),
            draft: false,
            preview: false,
            closed: None,
            prefill: None,
            busy: false,
            generating: false,
            has_template: None,
            error: None,
            can_split: false,
            stack: None,
            part: None,
            below_merged: false,
            focus_handle: cx.focus_handle(),
        };
        view.check(cx);
        view
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn shown(&self) -> &Shown {
        &self.shown
    }

    /// The branch's newest PR when it was merged or closed (the form makes a new one).
    pub fn closed(&self) -> Option<&PullRequest> {
        self.closed.as_ref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    pub fn is_generating(&self) -> bool {
        self.generating
    }

    /// Whether the description shows rendered as Markdown.
    pub fn previewing(&self) -> bool {
        self.preview
    }

    /// Switches the description between its text box and the rendered Markdown.
    pub fn toggle_preview(&mut self, cx: &mut Context<Self>) {
        self.preview = !self.preview;
        cx.notify();
    }

    /// Whether the repo has a pull request template; `None` until the panel is ready.
    pub fn has_template(&self) -> Option<bool> {
        self.has_template
    }

    /// The form's title and body as typed.
    pub fn title<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.title_input.read(cx).text()
    }

    pub fn body<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.body_input.read(cx).text()
    }

    /// Fills in the title and body of a PR made here (a task agent's); its form, if shown and
    /// still empty, gets them now.
    pub fn set_prefill(&mut self, title: String, body: String, cx: &mut Context<Self>) {
        self.prefill = Some((title, body));
        if let Shown::Create(_) = &self.shown {
            self.fill_form(None, cx);
        }
    }

    /// Lets the branch be split into stacked PRs (a task agent's) and shows `stack`'s parts once
    /// split; a part no longer there goes back to the branch.
    pub fn set_stack(&mut self, can_split: bool, stack: Option<Stack>, cx: &mut Context<Self>) {
        let parts = stack.as_ref().map_or(0, |stack| stack.parts.len());
        self.can_split = can_split;
        self.stack = stack;
        if self.part.is_some_and(|part| part >= parts) {
            self.show_part(None, cx);
        }
        cx.notify();
    }

    /// The stack part shown, else the branch itself.
    pub fn part(&self) -> Option<usize> {
        self.part
    }

    /// Shows part `part` of the stack (`None`: the branch itself), looking its PR up.
    pub fn show_part(&mut self, part: Option<usize>, cx: &mut Context<Self>) {
        if self.part == part || self.busy {
            return;
        }
        self.part = part;
        // The boxes held the other PR's.
        for input in [&self.title_input, &self.body_input, &self.base_input] {
            input.update(cx, |input, cx| input.set_text("", cx));
        }
        self.closed = None;
        self.below_merged = false;
        self.shown = Shown::Checking;
        self.check(cx);
    }

    /// The shown part's branch and the branch its PR merges into.
    fn part_branch(&self) -> Option<(String, String)> {
        let (stack, part) = (self.stack.as_ref()?, self.part?);
        let branch = stack.parts.get(part)?.branch.clone();
        Some((branch, stack.part_base(part).to_string()))
    }

    /// Claude Code to run for Generate instead (tests).
    pub fn set_claude(&mut self, claude: PathBuf) {
        self.claude = claude;
    }

    /// Sets the title and body boxes as if typed (tests).
    pub fn set_text(&mut self, title: &str, body: &str, cx: &mut Context<Self>) {
        self.title_input
            .update(cx, |input, cx| input.set_text(title, cx));
        self.body_input
            .update(cx, |input, cx| input.set_text(body, cx));
    }

    /// Sets the instructions box for Generate as if typed (tests).
    pub fn set_instructions(&mut self, instructions: &str, cx: &mut Context<Self>) {
        self.instructions_input
            .update(cx, |input, cx| input.set_text(instructions, cx));
    }

    /// Checks the setup again and looks for the branch's PR, in the background.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.shown = match &self.shown {
            // Keeps the form or PR up while it reloads.
            Shown::Create(ready) | Shown::Pr(ready, _) => Shown::Loading(ready.clone()),
            _ => Shown::Checking,
        };
        cx.notify();
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let part = self.part_branch();
        let below = (self.part.zip(self.stack.as_ref()))
            .and_then(|(part, stack)| Some(stack.parts.get(part.checked_sub(1)?)?.branch.clone()));
        let stack_base = self.stack.as_ref().map(|stack| stack.base.clone());
        let job = cx.background_spawn(async move {
            let mut ready = match github::check(&gh, &dir) {
                Setup::Ready(ready) => ready,
                missing => return (missing, Ok(None), String::new(), None, false),
            };
            let mut title = github::default_title(&dir, &ready);
            if let Some((branch, base)) = part {
                // A part is never checked out; Create force-pushes it itself.
                title = branch.clone();
                ready.branch = branch;
                ready.default_branch = base;
                ready.upstream = true;
                ready.ahead = 0;
            }
            let pr = github::pr_for_branch(&gh, &dir, &ready);
            let below_merged = below.is_some_and(|below| {
                let pr = github::named_branch_pr(&gh, &dir, &below);
                pr.is_ok_and(|pr| pr.is_some_and(|pr| pr.state == "MERGED"))
            });
            // Once the part below merged, this one merges into the base branch.
            if let Some(base) = stack_base.filter(|_| below_merged) {
                ready.default_branch = base;
            }
            let has_template = github::pr_template(&dir).is_some();
            (
                Setup::Ready(ready),
                pr,
                title,
                Some(has_template),
                below_merged,
            )
        });
        cx.spawn(async move |this, cx| {
            let (setup, pr, title, has_template, below_merged) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.has_template = has_template;
                this.below_merged = below_merged;
                this.loaded(setup, pr, title, cx)
            });
        })
        .detach();
    }

    fn loaded(
        &mut self,
        setup: Setup,
        pr: Result<Option<PullRequest>, String>,
        title: String,
        cx: &mut Context<Self>,
    ) {
        let ready = match setup {
            Setup::Ready(ready) => ready,
            missing => {
                self.shown = Shown::Missing(missing);
                cx.notify();
                return;
            }
        };
        if let Ok(pr) = &pr {
            match self.part {
                Some(part) => cx.emit(PartPrFound {
                    part,
                    branch: ready.branch.clone(),
                    pr: pr.clone(),
                }),
                None => cx.emit(PrFound(pr.clone())),
            }
        }
        // A merged or closed PR is history: the form makes a new one.
        let (pr, closed) = match pr {
            Ok(Some(pr)) if pr.state != "OPEN" => (Ok(None), Some(pr)),
            pr => (pr, None),
        };
        self.closed = closed;
        match pr {
            Ok(Some(pr)) => {
                // Reloading shows what GitHub has, over anything typed.
                self.title_input
                    .update(cx, |input, cx| input.set_text(&pr.title, cx));
                self.body_input
                    .update(cx, |input, cx| input.set_text(&pr.body, cx));
                self.shown = Shown::Pr(ready, pr);
            }
            Ok(None) => {
                let base = ready.default_branch.clone();
                self.shown = Shown::Create(ready);
                if self.base_input.read(cx).text().is_empty() {
                    self.base_input
                        .update(cx, |input, cx| input.set_text(&base, cx));
                }
                self.fill_form(Some(title), cx);
            }
            Err(err) => {
                let err = format!("Couldn't look up the pull request: {err}");
                // Shown as the step to retry, with "Check again".
                self.shown = Shown::Missing(Setup::Failed(err.clone()));
                cx.emit(PrFailed(err));
            }
        }
        cx.notify();
    }

    /// Puts the prefill (else `title`) into the form's empty boxes; a part's title says which
    /// part it is.
    fn fill_form(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        let (mut title, body) = match &self.prefill {
            Some((title, body)) => (Some(title.clone()), body.clone()),
            None => (title, String::new()),
        };
        let side = (self.part.zip(self.stack.as_ref()))
            .and_then(|(part, stack)| Some(stack.parts.get(part)?.side));
        if let (Some(side), Some(prefill)) = (side, &self.prefill) {
            title = Some(format!("{} ({})", prefill.0, side.label().to_lowercase()));
        }
        if let Some(title) = title
            && self.title_input.read(cx).text().is_empty()
        {
            self.title_input
                .update(cx, |input, cx| input.set_text(&title, cx));
        }
        if self.body_input.read(cx).text().is_empty() {
            self.body_input
                .update(cx, |input, cx| input.set_text(&body, cx));
        }
    }

    fn fail(&mut self, err: String, cx: &mut Context<Self>) {
        self.error = Some(err.clone());
        cx.emit(PrFailed(err));
        cx.notify();
    }

    /// Creates the PR from the form (pushing the branch first if needed), then shows it.
    pub fn create(&mut self, cx: &mut Context<Self>) {
        let Shown::Create(ready) = &self.shown else {
            return;
        };
        if self.busy {
            return;
        }
        let pr = NewPr {
            base: self.base_input.read(cx).text().trim().to_string(),
            title: self.title_input.read(cx).text().trim().to_string(),
            body: self.body_input.read(cx).text().to_string(),
            draft: self.draft,
        };
        if pr.title.is_empty() || pr.base.is_empty() {
            self.error = Some("A pull request needs a title and a branch to merge into.".into());
            cx.notify();
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, ready) = (self.gh.clone(), self.dir.clone(), ready.clone());
        let part = self.part.is_some();
        let job = cx.background_spawn(async move {
            if part {
                stack::push(&dir, &ready.remote, &[ready.branch.as_str()])?;
            }
            github::create_pr(&gh, &dir, &ready, &pr)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(_) => this.check(cx),
                    Err(err) => this.fail(format!("Creating the pull request failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Sets the PR's title and description to what's typed, then reloads it.
    pub fn update_pr(&mut self, cx: &mut Context<Self>) {
        let Shown::Pr(ready, pr) = &self.shown else {
            return;
        };
        if self.busy {
            return;
        }
        let title = self.title_input.read(cx).text().trim().to_string();
        if title.is_empty() {
            self.error = Some("A pull request needs a title.".into());
            cx.notify();
            return;
        }
        let body = self.body_input.read(cx).text().to_string();
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, repo, number) = (
            self.gh.clone(),
            self.dir.clone(),
            ready.repo.clone(),
            pr.number,
        );
        let job =
            cx.background_spawn(
                async move { github::edit_pr(&gh, &dir, &repo, number, &title, &body) },
            );
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.check(cx),
                    Err(err) => this.fail(format!("Updating the pull request failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Has Claude Code write the description (from the template, if any, the title, the
    /// branch's changes since the base branch and the user's instructions) into the body box,
    /// replacing its text.
    pub fn generate(&mut self, cx: &mut Context<Self>) {
        let (ready, base) = match &self.shown {
            Shown::Create(ready) => {
                let base = self.base_input.read(cx).text().trim();
                let base = if base.is_empty() {
                    ready.default_branch.clone()
                } else {
                    base.to_string()
                };
                (ready.clone(), base)
            }
            Shown::Pr(ready, pr) => (ready.clone(), pr.base_ref_name.clone()),
            _ => return,
        };
        if self.busy {
            return;
        }
        let title = self.title_input.read(cx).text().to_string();
        let instructions = self.instructions_input.read(cx).text().to_string();
        self.busy = true;
        self.generating = true;
        self.error = None;
        cx.notify();
        let (claude, dir) = (self.claude.clone(), self.dir.clone());
        // A part's changes are its branch's over the part below (or the base branch).
        let head = match self.part {
            Some(_) => ready.branch.clone(),
            None => "HEAD".to_string(),
        };
        let job = cx.background_spawn(async move {
            let changes = github::branch_changes(&dir, &ready.remote, &base, &head)?;
            let template = github::pr_template(&dir);
            let prompt =
                github::describe_prompt(&title, template.as_deref(), &changes, &instructions);
            github::generate_description(&claude, &dir, &prompt)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.generating = false;
                match result {
                    Ok(body) => {
                        this.body_input
                            .update(cx, |input, cx| input.set_text(&body, cx));
                        cx.notify();
                    }
                    Err(err) => this.fail(format!("Generating the description failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Once the part below merged (a squash merge leaves its commit out of the base branch),
    /// rebuilds the shown part onto the base branch, force-pushes it, and points its PR there.
    pub fn restack(&mut self, cx: &mut Context<Self>) {
        let (ready, number) = match &self.shown {
            Shown::Create(ready) => (ready.clone(), None),
            Shown::Pr(ready, pr) => (ready.clone(), Some(pr.number)),
            _ => return,
        };
        let Some(stack) = self.stack.clone() else {
            return;
        };
        if self.busy || !self.below_merged {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            stack::restack(&dir, &stack, &ready.remote)?;
            match number {
                Some(number) => github::set_base(&gh, &dir, &ready.repo, number, &stack.base),
                None => Ok(()),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.check(cx),
                    Err(err) => this.fail(format!("Restacking failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Whether the part below the shown one was merged (Restack is offered).
    pub fn below_merged(&self) -> bool {
        self.below_merged
    }

    /// The branch / parts switcher and Split / Re-split, for a task agent's branch.
    fn render_parts(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.can_split {
            return None;
        }
        let theme = Theme::get(cx);
        let tab = |id: String, label: String, part: Option<usize>, tooltip: String| {
            let active = self.part == part;
            div()
                .id(SharedString::from(id.clone()))
                .debug_selector(move || id.clone())
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .when(active, |this| this.bg(rgb(theme.tab_active)))
                .text_color(rgb(if active {
                    theme.text_bright
                } else {
                    theme.text_muted
                }))
                .hover(|style| style.bg(rgb(theme.border)))
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(move |this, _, _, cx| this.show_part(part, cx)))
                .child(label)
        };
        let mut tabs = Vec::new();
        if let Some(stack) = &self.stack {
            tabs.push(tab(
                "pr-part-branch".into(),
                "Branch".into(),
                None,
                "The agent's branch's own PR".into(),
            ));
            for (ix, part) in stack.parts.iter().enumerate() {
                tabs.push(tab(
                    format!("pr-part-{ix}"),
                    format!("{} PR", part.side.label()),
                    Some(ix),
                    format!("{} → {}", part.branch, stack.part_base(ix)),
                ));
            }
        }
        let (label, tooltip) = if self.stack.is_some() {
            (
                "Re-split",
                "Sort the branch's hunks again (new ones by Claude Code) and rebuild both parts",
            )
        } else {
            (
                "Split into stacked PRs",
                "Split the branch into a logic PR and a docs & comments PR stacked on it",
            )
        };
        let dir = self.dir.clone();
        let split = button("pr-split", Icon::Layers, label, &theme)
            .tooltip(Tooltip::text(tooltip))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSplit(dir.clone()))));
        let restack = self.below_merged.then(|| {
            let base = self
                .stack
                .as_ref()
                .map(|s| s.base.clone())
                .unwrap_or_default();
            div()
                .debug_selector(|| "pr-restack-note".into())
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .whitespace_normal()
                        .text_color(rgb(theme.warning))
                        .child(format!(
                            "The part below was merged: restack this one onto {base}, or its PR \
                            shows the merged changes again after a squash merge."
                        )),
                )
                .child(
                    button("pr-restack", Icon::Refresh, "Restack", &theme)
                        .tooltip(Tooltip::text(format!(
                            "Rebuild this part on {base}'s tip with only its own changes, \
                            force-push it and make its PR merge into {base}"
                        )))
                        .on_click(cx.listener(|this, _, _, cx| this.restack(cx))),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .children(tabs)
                        .child(div().flex_1())
                        .child(split),
                )
                .children(restack)
                .into_any_element(),
        )
    }

    /// `gh <args>` as a command line for a terminal.
    fn gh_command(&self, args: &str) -> String {
        // A bare `gh` is found on the terminal's own PATH; a path (tests) is quoted.
        let gh = self.gh.to_string_lossy();
        let gh = shell_word(&gh).unwrap_or_else(|| github::GH.to_string());
        format!("{gh} {args}")
    }

    fn run_in_terminal(&mut self, title: &str, command: String, cx: &mut Context<Self>) {
        cx.emit(RunInTerminal {
            title: title.to_string(),
            command,
        });
    }

    fn render_missing(&self, setup: &Setup, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let (heading, text): (String, String) = match setup {
            Setup::NotInstalled => (
                "Install the GitHub CLI".into(),
                "Plex creates and edits pull requests with the GitHub CLI (gh), which also keeps \
                your GitHub login. Install it, then log in."
                    .into(),
            ),
            Setup::NotLoggedIn(said) => (
                "Log in to GitHub".into(),
                format!(
                    "gh isn't logged in. Run gh auth login and follow its steps (pick GitHub.com, \
                    then log in with a browser).\n\ngh said: {said}"
                ),
            ),
            Setup::NoGithubRemote => (
                "Add a GitHub remote".into(),
                "This repo has no remote on github.com. Add one with git remote add origin \
                git@github.com:<owner>/<repo>.git, or make the repo on GitHub with gh repo create."
                    .into(),
            ),
            Setup::Failed(err) => ("Couldn't check the repo".into(), err.clone()),
            Setup::Detached => (
                "Check out a branch".into(),
                "HEAD is detached: a pull request is made from a branch.".into(),
            ),
            Setup::OnDefaultBranch(branch) => (
                format!("{branch} is the default branch"),
                format!(
                    "Pull requests merge into {branch}. Open this panel for a worktree or branch \
                    with your changes."
                ),
            ),
            Setup::Ready(_) => (String::new(), String::new()),
        };
        let command = match setup {
            Setup::NotInstalled => Some((
                "pr-install",
                "Install gh",
                github::INSTALL_COMMAND.to_string(),
            )),
            Setup::NotLoggedIn(_) => {
                Some(("pr-login", "Log in", self.gh_command(github::LOGIN_ARGS)))
            }
            Setup::NoGithubRemote => Some((
                "pr-repo-create",
                "Create the repo on GitHub",
                self.gh_command("repo create"),
            )),
            _ => None,
        };
        let command_row = command.map(|(id, label, command)| {
            let copy = command.clone();
            let title = label.to_string();
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    div()
                        .debug_selector(|| "pr-command".into())
                        .px_1()
                        .rounded_sm()
                        .bg(rgb(theme.markdown_code_bg))
                        .child(command.clone()),
                )
                .child(
                    icon_button("pr-copy-command", Icon::Copy, theme.text_muted, &theme)
                        .debug_selector(|| "pr-copy-command".into())
                        .tooltip(Tooltip::text("Copy the command"))
                        .on_click(move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        }),
                )
                .child(
                    button(id, Icon::Terminal, label, &theme)
                        .tooltip(Tooltip::text("Run it in a terminal here"))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.run_in_terminal(&title, command.clone(), cx)
                        })),
                )
        });
        let link = matches!(setup, Setup::NotInstalled).then(|| {
            div()
                .id("pr-install-link")
                .debug_selector(|| "pr-install-link".into())
                .flex()
                .items_center()
                .gap_1()
                .text_color(rgb(theme.accent))
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(|_, _, cx| cx.open_url(github::INSTALL_URL))
                .child(icon(Icon::ExternalLink).text_color(rgb(theme.accent)))
                .child(format!("Other ways to install: {}", github::INSTALL_URL))
        });
        div()
            .debug_selector(|| "pr-setup".into())
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_sm()
            .border_1()
            .border_color(rgb(theme.warning))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.text_bright))
                    .child(icon(Icon::Warning).text_color(rgb(theme.warning)))
                    .child(
                        div()
                            .debug_selector(|| "pr-setup-heading".into())
                            .child(heading),
                    ),
            )
            .child(div().whitespace_normal().child(text))
            .children(command_row)
            .children(link)
            .child(
                div().flex().child(
                    button("pr-check-again", Icon::Refresh, "Check again", &theme)
                        .tooltip(Tooltip::text("Check the GitHub setup again"))
                        .on_click(cx.listener(|this, _, _, cx| this.check(cx))),
                ),
            )
            .into_any_element()
    }

    /// The form (`pr` is `None`) or the PR's editable title and description.
    fn render_edit(
        &self,
        ready: &Ready,
        pr: Option<&PullRequest>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let draft = div()
            .id("pr-draft")
            .debug_selector(|| "pr-draft".into())
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.draft = !this.draft;
                cx.notify();
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(LINE_HEIGHT)
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .when(self.draft, |this| {
                        this.child(icon(Icon::Check).text_color(rgb(theme.text)))
                    }),
            )
            .child("Draft");
        let push_note = (pr.is_none() && ready.needs_push()).then(|| {
            let text = if ready.upstream {
                format!(
                    "{} commit(s) not pushed yet: Create pushes {} to {} first.",
                    ready.ahead, ready.branch, ready.remote
                )
            } else {
                format!(
                    "{} isn't on GitHub yet: Create pushes it to {} first.",
                    ready.branch, ready.remote
                )
            };
            div()
                .debug_selector(|| "pr-push-note".into())
                .text_color(rgb(theme.text_muted))
                .child(text)
        });
        // While generating, the submit button just waits.
        let submitting = self.busy && !self.generating;
        let (id, label, tooltip) = match (pr, submitting) {
            (None, true) => ("pr-create", "Creating…", "Creating the pull request"),
            (None, false) => (
                "pr-create",
                "Create pull request",
                "Push the branch if needed and open the pull request on GitHub",
            ),
            (Some(_), true) => ("pr-update", "Updating…", "Updating the pull request"),
            (Some(_), false) => (
                "pr-update",
                "Update description",
                "Set the pull request's title and description on GitHub to these",
            ),
        };
        let mut submit =
            button(id, Icon::GitPullRequest, label, &theme).tooltip(Tooltip::text(tooltip));
        if self.busy {
            submit = submit
                .bg(rgb(theme.border))
                .text_color(rgb(theme.text_muted));
        } else {
            let creating = pr.is_none();
            submit = submit.on_click(cx.listener(move |this, _, _, cx| {
                if creating {
                    this.create(cx)
                } else {
                    this.update_pr(cx)
                }
            }));
        }
        let generate = {
            let (label, tooltip) = if self.generating {
                ("Generating…", "Claude Code is writing the description")
            } else if self.has_template == Some(true) {
                (
                    "Generate",
                    "Have Claude Code fill in the repo's pull request template from the branch's \
                    changes, replacing the description",
                )
            } else {
                (
                    "Generate",
                    "Have Claude Code describe the branch's changes, replacing the description",
                )
            };
            let mut generate = button("pr-generate", Icon::Generate, label, &theme)
                .tooltip(Tooltip::text(tooltip));
            if self.busy {
                generate = generate
                    .bg(rgb(theme.border))
                    .text_color(rgb(theme.text_muted));
            } else {
                generate = generate.on_click(cx.listener(|this, _, _, cx| this.generate(cx)));
            }
            generate.into_any_element()
        };
        let template_hint = (self.has_template == Some(false)).then(|| {
            div()
                .debug_selector(|| "pr-template-hint".into())
                .whitespace_normal()
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(theme.text_muted))
                .child(
                    "No pull request template in this repo: Generate writes a plain summary. \
                    Add one at .github/pull_request_template.md.",
                )
        });
        let (which, tip) = if self.preview {
            (Icon::Code, "Edit Markdown")
        } else {
            (Icon::Preview, "Preview Markdown")
        };
        let preview_toggle = icon_button("pr-body-preview-toggle", which, theme.text_muted, &theme)
            .debug_selector(|| "pr-body-preview-toggle".into())
            .tooltip(Tooltip::text(tip))
            .on_click(cx.listener(|this, _, _, cx| this.toggle_preview(cx)))
            .into_any_element();
        let body = if self.preview {
            self.render_preview(&theme, cx)
        } else {
            self.body_input.clone().into_any_element()
        };
        let reload = pr.is_some().then(|| {
            button("pr-reload", Icon::Refresh, "Reload from GitHub", &theme)
                .tooltip(Tooltip::text(
                    "Show the title and description GitHub has, dropping edits",
                ))
                .on_click(cx.listener(|this, _, _, cx| this.check(cx)))
        });
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(field(
                "pr-title",
                "Title",
                self.title_input.clone().into_any_element(),
                None,
                &theme,
            ))
            .when(pr.is_none(), |this| {
                this.child(field(
                    "pr-base",
                    "Merge into",
                    self.base_input.clone().into_any_element(),
                    None,
                    &theme,
                ))
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(field(
                        "pr-instructions",
                        "Instructions for Generate",
                        self.instructions_input.clone().into_any_element(),
                        Some(generate),
                        &theme,
                    ))
                    .children(template_hint),
            )
            .child(field(
                "pr-body",
                "Description",
                body,
                Some(preview_toggle),
                &theme,
            ))
            .when(pr.is_none(), |this| this.child(draft))
            .children(push_note)
            .children(self.error.clone().map(|error| {
                div()
                    .debug_selector(|| "pr-error".into())
                    .whitespace_normal()
                    .text_color(rgb(theme.error))
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .children(reload)
                    .child(submit),
            )
            .into_any_element()
    }

    /// The description's current text rendered as Markdown; parsed on each render, so it shows
    /// edits and what Generate wrote (descriptions are short).
    fn render_preview(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let blocks = markdown::parse(self.body_input.read(cx).text());
        // Web links open; relative links (resolved from the worktree) have nowhere to show here.
        let open_file: markdown_view::OpenFile = Rc::new(|_, _| {});
        div()
            .debug_selector(|| "pr-body-preview".into())
            .min_h(LINE_HEIGHT * 8.)
            .py_1()
            .cursor_default()
            .when(blocks.is_empty(), |this| {
                this.child(
                    div()
                        .debug_selector(|| "pr-body-preview-empty".into())
                        .px_1()
                        .text_color(rgb(theme.text_muted))
                        .child("Nothing to preview"),
                )
            })
            .children(blocks.iter().enumerate().map(|(ix, block)| {
                markdown_view::render_block(ix, block, &self.dir, &open_file, theme)
            }))
            .into_any_element()
    }

    /// "PR #7 was merged" (or closed), linking to it, above the form making a new one.
    fn render_closed(&self, pr: &PullRequest, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let color = pr_status::state_color(pr, &theme);
        let url = pr.url.clone();
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(icon(Icon::GitPullRequest).text_color(rgb(color)))
            .child(div().debug_selector(|| "pr-closed".into()).child(format!(
                "PR #{} was {}:",
                pr.number,
                pr_status::state_name(pr)
            )))
            .child(
                div()
                    .id("pr-closed-link")
                    .debug_selector(|| "pr-closed-link".into())
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.accent))
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .tooltip(Tooltip::text(format!("Open {} in the browser", pr.url)))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(div().min_w_0().truncate().child(pr.title.clone()))
                    .child(icon(Icon::ExternalLink).text_color(rgb(theme.accent))),
            )
            .into_any_element()
    }

    /// `#7 · Open · main ← branch`, linking to the PR.
    fn render_pr_header(
        &self,
        pr: &PullRequest,
        ready: &Ready,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        let state = match (pr.state.as_str(), pr.is_draft) {
            ("OPEN", true) => "Draft".to_string(),
            ("OPEN", false) => "Open".to_string(),
            (other, _) => other.to_lowercase(),
        };
        let url = pr.url.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("pr-link")
                    .debug_selector(|| "pr-link".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_color(rgb(theme.accent))
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .tooltip(Tooltip::text(format!("Open {} in the browser", pr.url)))
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child(format!("#{}", pr.number))
                    .child(icon(Icon::ExternalLink).text_color(rgb(theme.accent))),
            )
            .child(div().debug_selector(|| "pr-state".into()).child(state))
            .child(
                div()
                    .text_color(rgb(theme.text_muted))
                    .child(format!("{} ← {}", pr.base_ref_name, ready.branch)),
            )
            .into_any_element()
    }
}

/// A button with an icon and a label.
fn button(
    id: &'static str,
    which: Icon,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .debug_selector(move || id.into())
        .flex()
        .flex_none()
        .items_center()
        .gap_1p5()
        .px_2()
        .py_1()
        .rounded_sm()
        .bg(rgb(theme.button))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.button_hover)))
        .child(icon(which).text_color(rgb(theme.text)))
        .child(label)
}

/// A labelled box around `input` (a text box, or the description's preview), with `action` (a button) at the end of the label's row.
fn field(
    name: &'static str,
    label: &'static str,
    input: AnyElement,
    action: Option<AnyElement>,
    theme: &Theme,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .items_end()
                .justify_between()
                .gap_2()
                .child(
                    div()
                        .text_size(SMALL_FONT_SIZE)
                        .text_color(rgb(theme.text_muted))
                        .child(label),
                )
                .children(action),
        )
        .child(
            div()
                .debug_selector(move || name.into())
                // Columns down to the input, so it's stretched to the box width.
                .flex()
                .flex_col()
                .p_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .bg(rgb(theme.background))
                .cursor_text()
                .child(input),
        )
        .into_any_element()
}

impl Focusable for PrView {
    fn focus_handle(&self, _: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PrView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let where_ = match &self.shown {
            Shown::Loading(ready) | Shown::Create(ready) | Shown::Pr(ready, _) => {
                format!("{} · {}", ready.repo, ready.branch)
            }
            _ => folder_name(&self.dir),
        };
        let shown = self.shown.clone();
        let body = match &shown {
            Shown::Checking => div()
                .debug_selector(|| "pr-checking".into())
                .text_color(rgb(theme.text_muted))
                .child("Checking the GitHub setup…")
                .into_any_element(),
            Shown::Missing(setup) => self.render_missing(setup, cx),
            Shown::Loading(ready) => div()
                .debug_selector(|| "pr-loading".into())
                .text_color(rgb(theme.text_muted))
                .child(format!("Looking for a pull request from {}…", ready.branch))
                .into_any_element(),
            Shown::Create(ready) => div()
                .flex()
                .flex_col()
                .gap_3()
                .children(self.closed.clone().map(|pr| self.render_closed(&pr, cx)))
                .child(self.render_edit(ready, None, cx))
                .into_any_element(),
            Shown::Pr(ready, pr) => div()
                .flex()
                .flex_col()
                .gap_3()
                .child(self.render_pr_header(pr, ready, cx))
                .child(self.render_edit(ready, Some(pr), cx))
                .into_any_element(),
        };
        let heading = match &shown {
            Shown::Create(_) => "New pull request",
            _ => "Pull request",
        };
        div()
            .debug_selector(|| "pr".into())
            .track_focus(&self.focus_handle)
            .size_full()
            .bg(rgb(theme.background))
            .text_color(rgb(theme.text))
            .font_family(FONT_FAMILY)
            .text_size(FONT_SIZE)
            .line_height(LINE_HEIGHT)
            .child(
                div().id("pr-scroll").size_full().overflow_y_scroll().child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_3()
                        .p_3()
                        .child(
                            div()
                                .id("pr-heading")
                                .flex()
                                .items_center()
                                .gap_2()
                                .tooltip(Tooltip::text(self.dir.display().to_string()))
                                .child(icon(Icon::GitPullRequest).text_color(rgb(theme.text_muted)))
                                .child(div().text_color(rgb(theme.text_bright)).child(heading))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_color(rgb(theme.text_muted))
                                        .child(SharedString::from(where_)),
                                ),
                        )
                        .children(self.render_parts(cx))
                        .child(body),
                ),
            )
    }
}
