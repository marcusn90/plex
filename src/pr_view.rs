//! Pull request panel (docs/GITHUB.md): for the branch checked out in a folder, what GitHub
//! setup is missing (with how to fix it), else a form creating its PR, or its PR's title and
//! description to edit; Generate writes the description with Claude Code. A task agent's branch
//! split into stacked PRs shows the stack instead: each part's PR, all made at once and linked
//! as a stack on GitHub (`gh stack link`), with Re-split and Restack.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Rems,
    SharedString, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::diff_counts;
use crate::git::{self, ChangeCounts};
use crate::github::{self, BranchStack, NewPr, PullRequest, Ready, Setup};
use crate::icon::{Icon, icon, icon_button};
use crate::markdown;
use crate::markdown_view;
use crate::paths::{folder_name, shell_word};
use crate::pr_status;
use crate::stack::{self, Stack, StackPart};
use crate::task;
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

/// `PrFound` for the part of the agent's stack on `branch`; the workspace keeps it in
/// `PrStatuses` and saves the PR with the stack.
pub struct PartPrFound {
    pub branch: String,
    pub pr: Option<PullRequest>,
}

/// Emitted by "Split into stacked PRs" / "Re-split": the workspace opens the split panel for
/// the panel's folder.
pub struct OpenSplit(pub PathBuf);

/// Emitted once the stack's PRs are linked as a stack on GitHub; the workspace saves that with
/// the stack.
pub struct StackLinked;

/// Emitted with the stack parts just pushed (branch, commit); the workspace saves each as its
/// part's `pushed`, the lease of its next push.
pub struct StackPushed(pub Vec<(String, String)>);

/// Emitted once the PRs of the chain the agent's PRs are stacked on and its own were linked as
/// one stack on GitHub; the workspace saves that with the agent (`TaskAgent::chain_linked`).
pub struct ChainLinked;

/// Emitted with follow-up work for the panel's task agent (merging or rebasing onto the branch
/// its PR is stacked on); the workspace sends it to the agent.
pub struct AskAgent(pub String);

/// Emitted once the agent's (bottom) PR was retargeted to `0` after the PR it was stacked on
/// merged; the workspace saves it as a split agent's stack base.
pub struct Retargeted(pub String);

/// What a dependent task agent's PRs are stacked on (docs/TASKS.md, "Stacked PRs across
/// tasks"), set by the workspace.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StackedOn {
    // The dependency task's id.
    pub task: String,
    // The branch its (bottom) PR merges into: the dependency agent's (top) PR branch.
    pub branch: String,
    // The chain's PR branches below its own, bottom first (the last is `branch`).
    pub below: Vec<String>,
    // The chain was linked as one stack on GitHub (`TaskAgent::chain_linked`).
    pub linked: bool,
}

/// What the PR stacked on `on` (`own`, open) should merge into once the dependency's PR `dep`
/// merged: `dep`'s base. `None` while `dep` isn't merged, once `own` merges elsewhere
/// (retargeted already), or in a linked stack (GitHub retargets it itself).
pub fn retarget_to(
    dep: Option<&PullRequest>,
    own: Option<&PullRequest>,
    on: &str,
    linked: bool,
) -> Option<String> {
    let (dep, own) = (dep?, own?);
    (!linked && dep.state == "MERGED" && own.state == "OPEN" && own.base_ref_name == on)
        .then(|| dep.base_ref_name.clone())
}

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
    // The branch is split into stacked PRs: each part's PR (`PrView::parts`).
    Stack(Ready),
}

/// A stack part's PR in the stack view: its title and description (prefilled until its PR is
/// made, then GitHub's), and its PR once looked up.
struct PartForm {
    title: Entity<TextInput>,
    body: Entity<TextInput>,
    // Its branch's newest PR, of any state.
    pr: Option<PullRequest>,
    // The description shows (it's collapsed at first), rendered as Markdown when `preview`.
    expanded: bool,
    preview: bool,
}

impl PartForm {
    fn new(cx: &mut Context<PrView>) -> Self {
        Self {
            title: cx.new(|cx| TextInput::new(false, "Title", cx)),
            body: cx.new(|cx| {
                TextInput::new(true, "What it changes and why…", cx)
                    .wrapped(20)
                    .min_lines(6)
            }),
            pr: None,
            expanded: false,
            preview: false,
        }
    }

    /// Its PR unless that was closed without merging (Create makes a new one then).
    fn live_pr(&self) -> Option<&PullRequest> {
        self.pr.as_ref().filter(|pr| pr.state != "CLOSED")
    }
}

pub struct PrView {
    // The worktree (or repo folder) whose checked-out branch the PR is from.
    dir: PathBuf,
    // `gh` to run; a stand-in in tests.
    gh: PathBuf,
    // Claude Code to run for Generate; a stand-in in tests.
    claude: PathBuf,
    // Its worktree's "repo · branch" and color, as its panel header shows them; set by the
    // workspace (none for a repo's own worktree).
    place: Option<(String, u32)>,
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
    // Each stack part's PR, bottom first; empty before a split.
    parts: Vec<PartForm>,
    // What goes into each stack part (files, lines), bottom first; empty until counted.
    counts: Vec<ChangeCounts>,
    // gh's stack extension is installed (looked up with the parts' PRs).
    stack_extension: bool,
    // The stack part whose description Generate is writing.
    generating_part: Option<usize>,
    // How many parts from the bottom were merged: Restack moves the ones above onto the base
    // branch.
    merged: usize,
    // Why a Re-split or Restack would overwrite commits someone else pushed to a part's PR, as
    // found with the parts' PRs.
    overwritten: Option<String>,
    // A dependent task agent's: what its PRs are stacked on.
    stacked_on: Option<StackedOn>,
    // The newest PR (any state) of the branch it's stacked on, once looked up.
    dep_pr: Option<PullRequest>,
    // The branch it's stacked on has commits this one doesn't.
    dep_moved: bool,
    // The stack found on GitHub the branch's PR is in (set by the workspace).
    found_stack: Option<BranchStack>,
    focus_handle: FocusHandle,
}

impl EventEmitter<RunInTerminal> for PrView {}
impl EventEmitter<PrFailed> for PrView {}
impl EventEmitter<PrFound> for PrView {}
impl EventEmitter<PartPrFound> for PrView {}
impl EventEmitter<OpenSplit> for PrView {}
impl EventEmitter<StackLinked> for PrView {}
impl EventEmitter<StackPushed> for PrView {}
impl EventEmitter<ChainLinked> for PrView {}
impl EventEmitter<AskAgent> for PrView {}
impl EventEmitter<Retargeted> for PrView {}

impl PrView {
    /// The panel for `dir`'s branch, running `gh` (and `claude` to generate a description);
    /// checks the setup right away.
    pub fn new(dir: PathBuf, gh: PathBuf, claude: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut view = Self {
            dir,
            gh,
            claude,
            place: None,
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
            parts: Vec::new(),
            counts: Vec::new(),
            stack_extension: false,
            generating_part: None,
            merged: 0,
            overwritten: None,
            stacked_on: None,
            found_stack: None,
            dep_pr: None,
            dep_moved: false,
            focus_handle: cx.focus_handle(),
        };
        view.check(cx);
        view
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn place(&self) -> Option<&(String, u32)> {
        self.place.as_ref()
    }

    pub fn set_place(&mut self, place: Option<(String, u32)>, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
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

    pub fn overwritten(&self) -> Option<&str> {
        self.overwritten.as_deref()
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

    /// The form's branch to merge into, as typed.
    pub fn base<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.base_input.read(cx).text()
    }

    pub fn body<'a>(&self, cx: &'a gpui::App) -> &'a str {
        self.body_input.read(cx).text()
    }

    /// Fills in the title and body of a PR made here (a task agent's); its form, if shown and
    /// still empty, gets them now.
    pub fn set_prefill(&mut self, title: String, body: String, cx: &mut Context<Self>) {
        self.prefill = Some((title, body));
        match &self.shown {
            Shown::Create(_) => self.fill_form(None, cx),
            Shown::Stack(_) => {
                for ix in 0..self.parts.len() {
                    if self.parts[ix].live_pr().is_none() {
                        self.fill_part(ix, cx);
                    }
                }
            }
            _ => {}
        }
    }

    /// Lets the branch be split into stacked PRs (a task agent's), and shows `stack` instead of
    /// the branch's own PR once split: its built parts (empty layers have no branch or PR).
    pub fn set_stack(&mut self, can_split: bool, stack: Option<Stack>, cx: &mut Context<Self>) {
        let stack = stack.map(|stack| stack.built());
        let branches = |stack: &Option<Stack>| {
            let parts = stack
                .as_ref()
                .map(|stack| &stack.parts[..])
                .unwrap_or_default();
            parts
                .iter()
                .map(|part| part.branch.clone())
                .collect::<Vec<_>>()
        };
        let changed = branches(&self.stack) != branches(&stack);
        // A re-split moves hunks between layers without changing their branches.
        let recount = self.stack != stack;
        self.can_split = can_split;
        self.stack = stack;
        if recount && !changed {
            self.count_stack(cx);
        }
        if changed {
            self.counts.clear();
            let count = branches(&self.stack).len();
            self.parts = (0..count).map(|_| PartForm::new(cx)).collect();
            self.shown = Shown::Checking;
            self.check(cx);
        }
        cx.notify();
    }

    /// Shows the stack found on GitHub the branch's PR is in (`None`: none).
    pub fn set_found_stack(&mut self, stack: Option<BranchStack>, cx: &mut Context<Self>) {
        if self.found_stack != stack {
            self.found_stack = stack;
            cx.notify();
        }
    }

    /// Stacks the agent's PRs on a dependency's (`None`: on the default branch): the form's
    /// branch to merge into, and the line saying so; looks the dependency's PR up.
    pub fn set_stacked_on(&mut self, on: Option<StackedOn>, cx: &mut Context<Self>) {
        if self.stacked_on == on {
            return;
        }
        let was = self.stacked_on.take().map(|on| on.branch);
        self.stacked_on = on;
        // A base the user typed stays; the one Plex put there follows.
        let base = self.base_input.read(cx).text().to_string();
        if let Shown::Create(ready) = &self.shown
            && (base == ready.default_branch || Some(&base) == was.as_ref())
        {
            let base = self.default_base(ready);
            self.base_input
                .update(cx, |input, cx| input.set_text(&base, cx));
        }
        self.dep_pr = None;
        self.dep_moved = false;
        self.check_dep(cx);
        cx.notify();
    }

    pub fn stacked_on(&self) -> Option<&StackedOn> {
        self.stacked_on.as_ref()
    }

    /// The PR of the branch it's stacked on, once looked up.
    pub fn dep_pr(&self) -> Option<&PullRequest> {
        self.dep_pr.as_ref()
    }

    /// Whether the branch it's stacked on has commits this one doesn't.
    pub fn dep_moved(&self) -> bool {
        self.dep_moved
    }

    /// The branch a new PR merges into: the one it's stacked on, else the default branch.
    fn default_base(&self, ready: &Ready) -> String {
        match &self.stacked_on {
            Some(on) => on.branch.clone(),
            None => ready.default_branch.clone(),
        }
    }

    /// Looks up, in the background, the PR of the branch it's stacked on and whether that branch
    /// has commits this one doesn't; and gh's stack extension, to link them.
    fn check_dep(&mut self, cx: &mut Context<Self>) {
        let Some(on) = self.stacked_on.clone() else {
            return;
        };
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            // Saved state: checked before it names anything to git or gh.
            for branch in on.below.iter().chain([&on.branch]) {
                git::check_branch(&dir, branch)?;
            }
            let pr = github::named_branch_pr(&gh, &dir, &on.branch).unwrap_or(None);
            let moved = git::lacks_commits_of(&dir, &on.branch);
            let extension = github::has_stack_extension(&gh, &dir);
            Ok((on, pr, moved, extension))
        });
        cx.spawn(async move |this, cx| {
            let found: Result<_, String> = job.await;
            let _ = this.update(cx, |this, cx| match found {
                // Stacked on another branch meanwhile: that one's lookup counts.
                Ok((on, pr, moved, extension)) => {
                    if this.stacked_on.as_ref() == Some(&on) {
                        this.dep_pr = pr;
                        this.dep_moved = moved;
                        this.stack_extension = extension;
                        cx.notify();
                    }
                }
                Err(err) => this.fail(err, cx),
            });
        })
        .detach();
    }

    /// The agent's own open PRs, bottom first, when every one is made: the split parts', else
    /// the branch's.
    fn own_prs(&self) -> Option<Vec<PullRequest>> {
        match (&self.shown, &self.stack) {
            (Shown::Stack(_), Some(_)) => (self.parts.iter())
                .map(|part| part.live_pr().cloned())
                .collect(),
            (Shown::Pr(_, pr), None) => Some(vec![pr.clone()]),
            _ => None,
        }
    }

    /// The agent's bottom open PR: the one merging into the branch it's stacked on.
    fn own_bottom(&self) -> Option<&PullRequest> {
        match (&self.shown, &self.stack) {
            (Shown::Stack(_), Some(_)) => self.parts.first().and_then(PartForm::live_pr),
            (Shown::Pr(_, pr), None) => Some(pr),
            _ => None,
        }
    }

    /// Where the agent's bottom PR should merge now that the PR it's stacked on merged (see
    /// `retarget_to`).
    pub fn retarget(&self) -> Option<String> {
        let on = self.stacked_on.as_ref()?;
        retarget_to(
            self.dep_pr.as_ref(),
            self.own_bottom(),
            &on.branch,
            on.linked,
        )
    }

    /// Whether "Link as stack" links the chain: its PRs and the dependency's exist (open), and
    /// they aren't linked yet.
    pub fn can_link_chain(&self) -> bool {
        let Some(on) = &self.stacked_on else {
            return false;
        };
        !on.linked
            && self.dep_pr.as_ref().is_some_and(|pr| pr.state == "OPEN")
            && self.own_prs().is_some()
    }

    /// Links the PRs of the chain it's stacked on and its own as one stack on GitHub (`gh stack
    /// link`, bottom first), the chain's looked up by branch.
    pub fn link_chain(&mut self, cx: &mut Context<Self>) {
        if self.busy || !self.can_link_chain() {
            return;
        }
        let (Some(on), Some(own)) = (self.stacked_on.clone(), self.own_prs()) else {
            return;
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            if !github::has_stack_extension(&gh, &dir) {
                return Err(format!(
                    "Linking needs gh's stack extension: run {} {}",
                    github::GH,
                    github::STACK_INSTALL_ARGS
                ));
            }
            let mut urls = chain_urls(&gh, &dir, &on)?;
            urls.extend(own.into_iter().map(|pr| pr.url));
            github::link_stack(&gh, &dir, &urls)
                .map_err(|err| format!("Linking the chain's PRs as a stack failed: {err}"))
        });
        let split = self.stack.is_some();
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        cx.emit(ChainLinked);
                        // Its own parts are in the stack too.
                        if split {
                            cx.emit(StackLinked);
                        }
                        this.check(cx);
                    }
                    Err(err) => this.fail(err, cx),
                }
            });
        })
        .detach();
    }

    /// Points the agent's bottom PR at the base of the PR it was stacked on, once that merged.
    pub fn retarget_pr(&mut self, cx: &mut Context<Self>) {
        let (Some(base), Some(number)) = (self.retarget(), self.own_bottom().map(|pr| pr.number))
        else {
            return;
        };
        let ready = match &self.shown {
            Shown::Pr(ready, _) | Shown::Stack(ready) => ready.clone(),
            _ => return,
        };
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let to = base.clone();
        let job = cx.background_spawn(async move {
            git::check_branch(&dir, &to)?;
            github::set_base(&gh, &dir, &ready.repo, number, &to)
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => {
                        if let Some(stack) = &mut this.stack {
                            stack.base = base.clone();
                        }
                        cx.emit(Retargeted(base));
                        this.check(cx);
                    }
                    Err(err) => {
                        this.fail(format!("Retargeting the pull request failed: {err}"), cx)
                    }
                }
            });
        })
        .detach();
    }

    /// Asks the agent to merge the branch it's stacked on (it moved), or to rebase onto the base
    /// once that branch's PR merged (`rebase`).
    pub fn ask_agent(&mut self, rebase: bool, cx: &mut Context<Self>) {
        let Some(on) = &self.stacked_on else {
            return;
        };
        let brief = match (rebase, &self.dep_pr) {
            (true, Some(dep)) => task::rebase_brief(&on.task, &on.branch, &dep.base_ref_name),
            (true, None) => return,
            (false, _) => task::merge_base_brief(&on.task, &on.branch),
        };
        cx.emit(AskAgent(brief));
    }

    /// Whether gh's stack extension was found (looked up with a stack's PRs).
    pub fn has_stack_extension(&self) -> bool {
        self.stack_extension
    }

    /// What goes into stack part `ix`, once counted.
    pub fn part_counts(&self, ix: usize) -> Option<ChangeCounts> {
        self.counts.get(ix).copied()
    }

    /// Counts what goes into each stack part in the background; the counts shown stay until
    /// the new ones are in, and none show when they can't be counted.
    fn count_stack(&mut self, cx: &mut Context<Self>) {
        let Some(stack) = self.stack.clone() else {
            return;
        };
        let dir = self.dir.clone();
        let job = cx.background_spawn({
            let stack = stack.clone();
            async move { stack::counts(&dir, &stack) }
        });
        cx.spawn(async move |this, cx| {
            let counts = job.await;
            let _ = this.update(cx, |this, cx| {
                // The stack changed meanwhile: its own count follows.
                if this.stack.as_ref() != Some(&stack) {
                    return;
                }
                this.counts = counts.unwrap_or_default();
                cx.notify();
            });
        })
        .detach();
    }

    /// Stack part `ix`'s PR, once looked up (any state).
    pub fn part_pr(&self, ix: usize) -> Option<&PullRequest> {
        self.parts.get(ix)?.pr.as_ref()
    }

    /// Stack part `ix`'s title and description as typed.
    pub fn part_title<'a>(&self, ix: usize, cx: &'a gpui::App) -> &'a str {
        self.parts
            .get(ix)
            .map_or("", |part| part.title.read(cx).text())
    }

    pub fn part_body<'a>(&self, ix: usize, cx: &'a gpui::App) -> &'a str {
        self.parts
            .get(ix)
            .map_or("", |part| part.body.read(cx).text())
    }

    /// Sets stack part `ix`'s title and description boxes as if typed (tests).
    pub fn set_part_text(&mut self, ix: usize, title: &str, body: &str, cx: &mut Context<Self>) {
        if let Some(part) = self.parts.get(ix) {
            part.title.update(cx, |input, cx| input.set_text(title, cx));
            part.body.update(cx, |input, cx| input.set_text(body, cx));
        }
    }

    /// Whether stack part `ix`'s description shows, and whether as rendered Markdown.
    pub fn part_expanded(&self, ix: usize) -> bool {
        self.parts.get(ix).is_some_and(|part| part.expanded)
    }

    pub fn part_previewing(&self, ix: usize) -> bool {
        self.parts.get(ix).is_some_and(|part| part.preview)
    }

    /// Shows or hides stack part `ix`'s description.
    pub fn toggle_part_description(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(part) = self.parts.get_mut(ix) {
            part.expanded = !part.expanded;
            cx.notify();
        }
    }

    /// Switches stack part `ix`'s description between its text box and rendered Markdown.
    pub fn toggle_part_preview(&mut self, ix: usize, cx: &mut Context<Self>) {
        if let Some(part) = self.parts.get_mut(ix) {
            part.preview = !part.preview;
            cx.notify();
        }
    }

    /// The branch stack part `ix`'s PR merges into: the part below, else the base branch (also
    /// once the part below was merged).
    fn merges_into(&self, ix: usize) -> String {
        let Some(stack) = &self.stack else {
            return String::new();
        };
        let below_merged = (ix.checked_sub(1).and_then(|below| self.parts.get(below)))
            .and_then(|below| below.pr.as_ref())
            .is_some_and(|pr| pr.state == "MERGED");
        if below_merged {
            return stack.base.clone();
        }
        stack.part_base(ix).to_string()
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

    /// Checks the setup again and looks for the branch's PR (a split branch's parts' PRs), in
    /// the background.
    pub fn check(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        self.shown = match &self.shown {
            // Keeps the form or PR up while it reloads.
            Shown::Create(ready) | Shown::Pr(ready, _) | Shown::Stack(ready) => {
                Shown::Loading(ready.clone())
            }
            _ => Shown::Checking,
        };
        cx.notify();
        self.check_dep(cx);
        if self.stack.is_some() {
            self.check_stack(cx);
            return;
        }
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let job = cx.background_spawn(async move {
            let ready = match github::check(&gh, &dir) {
                Setup::Ready(ready) => ready,
                missing => return (missing, Ok(None), String::new(), None),
            };
            let title = github::default_title(&dir, &ready);
            let pr = github::pr_for_branch(&gh, &dir, &ready);
            let has_template = github::pr_template(&dir).is_some();
            (Setup::Ready(ready), pr, title, Some(has_template))
        });
        cx.spawn(async move |this, cx| {
            let (setup, pr, title, has_template) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.has_template = has_template;
                if this.stack.is_some() {
                    // Split meanwhile: look up the parts instead.
                    this.check(cx);
                    return;
                }
                this.loaded(setup, pr, title, cx)
            });
        })
        .detach();
    }

    /// `check` for a split branch: the setup, each part's PR and gh's stack extension; counts
    /// what goes into each part meanwhile.
    fn check_stack(&mut self, cx: &mut Context<Self>) {
        self.count_stack(cx);
        let (gh, dir) = (self.gh.clone(), self.dir.clone());
        let branches: Vec<String> = (self.stack.iter())
            .flat_map(|stack| &stack.parts)
            .map(|part| part.branch.clone())
            .collect();
        let saved = self.stack.clone();
        let job = cx.background_spawn(async move {
            let ready = match github::check(&gh, &dir) {
                Setup::Ready(ready) => ready,
                missing => return (missing, Ok(Vec::new()), false, None, None),
            };
            // A part is never checked out: its PR is looked up by branch name.
            let prs = (branches.iter())
                .map(|branch| {
                    let part = Ready {
                        branch: branch.clone(),
                        ..ready.clone()
                    };
                    github::pr_for_branch(&gh, &dir, &part)
                })
                .collect::<Result<Vec<_>, _>>();
            let extension = github::has_stack_extension(&gh, &dir);
            let has_template = github::pr_template(&dir).is_some();
            let overwritten =
                (saved.as_ref()).and_then(|saved| stack::overwritten(&dir, &ready.remote, saved));
            let setup = Setup::Ready(ready);
            (setup, prs, extension, Some(has_template), overwritten)
        });
        let count = self.parts.len();
        cx.spawn(async move |this, cx| {
            let (setup, prs, extension, has_template, overwritten) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.has_template = has_template;
                this.stack_extension = extension;
                this.overwritten = overwritten;
                if this.parts.len() != count || this.stack.is_none() {
                    // The stack changed meanwhile.
                    this.check(cx);
                    return;
                }
                this.stack_loaded(setup, prs, cx)
            });
        })
        .detach();
    }

    fn stack_loaded(
        &mut self,
        setup: Setup,
        prs: Result<Vec<Option<PullRequest>>, String>,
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
        let prs = match prs {
            Ok(prs) => prs,
            Err(err) => {
                let err = format!("Couldn't look up the pull requests: {err}");
                self.shown = Shown::Missing(Setup::Failed(err.clone()));
                cx.emit(PrFailed(err));
                cx.notify();
                return;
            }
        };
        let branches: Vec<String> = (self.stack.iter())
            .flat_map(|stack| &stack.parts)
            .map(|part| part.branch.clone())
            .collect();
        for (ix, (pr, branch)) in prs.into_iter().zip(branches).enumerate() {
            cx.emit(PartPrFound {
                branch,
                pr: pr.clone(),
            });
            let Some(part) = self.parts.get_mut(ix) else {
                continue;
            };
            part.pr = pr;
            match part.live_pr().cloned() {
                // Reloading shows what GitHub has, over anything typed.
                Some(pr) => {
                    let (title, body) = (part.title.clone(), part.body.clone());
                    title.update(cx, |input, cx| input.set_text(&pr.title, cx));
                    body.update(cx, |input, cx| input.set_text(&pr.body, cx));
                }
                None => self.fill_part(ix, cx),
            }
        }
        self.merged = (self.parts.iter())
            .take_while(|part| part.pr.as_ref().is_some_and(|pr| pr.state == "MERGED"))
            .count();
        self.shown = Shown::Stack(ready);
        cx.notify();
    }

    /// Puts the prefill into stack part `ix`'s empty boxes, its title saying which part it is
    /// (else the part's branch).
    fn fill_part(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(part) = self.stack.as_ref().and_then(|stack| stack.parts.get(ix)) else {
            return;
        };
        let (title, body) = match &self.prefill {
            Some((title, body)) => (
                format!("{title} ({})", part.name.to_lowercase()),
                body.clone(),
            ),
            None => (part.branch.clone(), String::new()),
        };
        let Some(form) = self.parts.get(ix) else {
            return;
        };
        for (input, text) in [(&form.title, title), (&form.body, body)] {
            if input.read(cx).text().is_empty() {
                input.update(cx, |input, cx| input.set_text(&text, cx));
            }
        }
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
            cx.emit(PrFound(pr.clone()));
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
                let base = self.default_base(&ready);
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

    /// Puts the prefill (else `title`) into the form's empty boxes.
    fn fill_form(&mut self, title: Option<String>, cx: &mut Context<Self>) {
        let (title, body) = match &self.prefill {
            Some((title, body)) => (Some(title.clone()), body.clone()),
            None => (title, String::new()),
        };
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
        let on = self.stacked_on.clone().filter(|on| on.branch == pr.base);
        let job = cx.background_spawn(async move {
            if let Some(on) = on {
                dep_pushed(&dir, &ready.remote, &on)?;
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
        let job = cx.background_spawn(async move {
            let changes = github::branch_changes(&dir, &ready.remote, &base, "HEAD")?;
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

    /// Creates the PRs of the stack's parts that have none, bottom first (pushing them with
    /// lease first), then links all of them as a stack on GitHub; with every PR made, just
    /// links them (a retry). Then reloads them.
    pub fn create_stack(&mut self, cx: &mut Context<Self>) {
        let Shown::Stack(ready) = &self.shown else {
            return;
        };
        let Some(stack) = self.stack.clone() else {
            return;
        };
        if self.busy || !self.stack_extension {
            return;
        }
        // Per part: its branch, its PR's URL, else the PR to make.
        let mut parts = Vec::new();
        // The parts to push: those without a PR.
        let mut new = Vec::new();
        for (ix, part) in stack.parts.iter().enumerate() {
            let Some(form) = self.parts.get(ix) else {
                return;
            };
            let entry = match form.live_pr() {
                Some(pr) => (part.branch.clone(), Ok(pr.url.clone())),
                None => {
                    let title = form.title.read(cx).text().trim().to_string();
                    if title.is_empty() {
                        self.error = Some(format!("The PR of {} needs a title.", part.branch));
                        cx.notify();
                        return;
                    }
                    let pr = NewPr {
                        base: self.merges_into(ix),
                        title,
                        body: form.body.read(cx).text().to_string(),
                        draft: false,
                    };
                    new.push(part.clone());
                    (part.branch.clone(), Err(pr))
                }
            };
            parts.push(entry);
        }
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, ready) = (self.gh.clone(), self.dir.clone(), ready.clone());
        let on = self.stacked_on.clone().filter(|on| !on.linked);
        let bottom_new = (self.parts.first()).is_some_and(|part| part.live_pr().is_none());
        // What was pushed (saved also when a later step fails), then how it went.
        let job = cx.background_spawn(async move {
            let new: Vec<&StackPart> = new.iter().collect();
            let mut pushed = Vec::new();
            if let Some(on) = &on
                && bottom_new
                && stack.base == on.branch
                && let Err(err) = dep_pushed(&dir, &ready.remote, on)
            {
                return (pushed, Err(err));
            }
            if !new.is_empty() {
                let pushing = stack::leases(&dir, &ready.remote, &new)
                    .and_then(|leases| stack::push(&dir, &ready.remote, &new, &leases));
                match pushing {
                    Ok(commits) => pushed = commits,
                    Err(err) => return (pushed, Err(err)),
                }
            }
            // The chain it's stacked on goes below its parts once all of its PRs are made.
            let below = (on.as_ref()).and_then(|on| chain_urls(&gh, &dir, on).ok());
            let made = make_and_link(&gh, &dir, &ready, below.as_deref(), &parts);
            (pushed, made.map(|()| below.is_some()))
        });
        cx.spawn(async move |this, cx| {
            let (pushed, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.pushed(pushed, cx);
                // Shows the PRs made, also when a later step failed.
                this.check(cx);
                match result {
                    Ok(chain) => {
                        cx.emit(StackLinked);
                        if chain {
                            cx.emit(ChainLinked);
                        }
                    }
                    Err(err) => this.fail(err, cx),
                }
            });
        })
        .detach();
    }

    /// Saves the stack parts just pushed (branch, commit) as their `pushed`, here at once (a
    /// check started now compares with them) and with the agent's stack (`StackPushed`).
    fn pushed(&mut self, pushed: Vec<(String, String)>, cx: &mut Context<Self>) {
        if pushed.is_empty() {
            return;
        }
        if let Some(stack) = &mut self.stack {
            stack.set_pushed(&pushed);
        }
        cx.emit(StackPushed(pushed));
    }

    /// Sets stack part `ix`'s PR's title and description to what's typed, then reloads.
    pub fn update_part(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Shown::Stack(ready) = &self.shown else {
            return;
        };
        let Some(form) = self.parts.get(ix) else {
            return;
        };
        let Some(number) = form.live_pr().map(|pr| pr.number) else {
            return;
        };
        if self.busy {
            return;
        }
        let title = form.title.read(cx).text().trim().to_string();
        if title.is_empty() {
            self.error = Some("A pull request needs a title.".into());
            cx.notify();
            return;
        }
        let body = form.body.read(cx).text().to_string();
        // Layers reordered, merged or removed since it was made: it merges into another part now.
        let base = (self.wrong_base(ix)).map(|_| self.merges_into(ix));
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, repo) = (self.gh.clone(), self.dir.clone(), ready.repo.clone());
        let job = cx.background_spawn(async move {
            github::edit_pr(&gh, &dir, &repo, number, &title, &body)?;
            match base {
                Some(base) => github::set_base(&gh, &dir, &repo, number, &base),
                None => Ok(()),
            }
        });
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

    /// Generate for stack part `ix`: describes its own changes (its branch over the one it
    /// merges into) into its description, replacing its text.
    pub fn generate_part(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Shown::Stack(ready) = &self.shown else {
            return;
        };
        let Some(part) = self.stack.as_ref().and_then(|stack| stack.parts.get(ix)) else {
            return;
        };
        let Some(form) = self.parts.get_mut(ix) else {
            return;
        };
        if self.busy {
            return;
        }
        form.expanded = true;
        let title = form.title.read(cx).text().to_string();
        let instructions = self.instructions_input.read(cx).text().to_string();
        let (head, base) = (part.branch.clone(), self.merges_into(ix));
        self.busy = true;
        self.generating = true;
        self.generating_part = Some(ix);
        self.error = None;
        cx.notify();
        let (claude, dir, remote) = (self.claude.clone(), self.dir.clone(), ready.remote.clone());
        let job = cx.background_spawn(async move {
            let changes = github::branch_changes(&dir, &remote, &base, &head)?;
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
                this.generating_part = None;
                match result {
                    Ok(text) => {
                        if let Some(form) = this.parts.get(ix) {
                            form.body.update(cx, |input, cx| input.set_text(&text, cx));
                        }
                        cx.notify();
                    }
                    Err(err) => this.fail(format!("Generating the description failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Once the bottom parts merged (a squash merge leaves their commits out of the base
    /// branch), rebuilds the parts above onto the base branch, force-pushes them, and points the
    /// lowest one's PR there. Not for a linked stack: GitHub rebases that one itself.
    pub fn restack(&mut self, cx: &mut Context<Self>) {
        let Shown::Stack(ready) = &self.shown else {
            return;
        };
        let Some(stack) = self.stack.clone() else {
            return;
        };
        if self.busy || !self.below_merged() || stack.linked {
            return;
        }
        let merged = self.merged;
        let number = (self.parts.get(merged))
            .and_then(PartForm::live_pr)
            .map(|pr| pr.number);
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, ready) = (self.gh.clone(), self.dir.clone(), ready.clone());
        // What was pushed (saved also when retargeting fails), then how it went.
        let job = cx.background_spawn(async move {
            let pushed = match stack::restack(&dir, &stack, &ready.remote, merged) {
                Ok(pushed) => pushed,
                Err(err) => return (Vec::new(), Err(err)),
            };
            let retargeted = match number {
                Some(number) => github::set_base(&gh, &dir, &ready.repo, number, &stack.base),
                None => Ok(()),
            };
            (pushed, retargeted)
        });
        cx.spawn(async move |this, cx| {
            let (pushed, result) = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.pushed(pushed, cx);
                match result {
                    Ok(()) => this.check(cx),
                    Err(err) => this.fail(format!("Restacking failed: {err}"), cx),
                }
            });
        })
        .detach();
    }

    /// Whether the bottom part was merged and a part above it wasn't (Restack is offered unless
    /// the stack is linked).
    pub fn below_merged(&self) -> bool {
        self.merged > 0 && self.merged < self.parts.len()
    }

    /// The branch part `ix`'s open PR merges into on GitHub, when that isn't the part below
    /// (layers reordered, merged or removed since it was made); Update sets it.
    pub fn wrong_base(&self, ix: usize) -> Option<String> {
        let pr = self.parts.get(ix)?.live_pr()?;
        let into = self.merges_into(ix);
        (pr.state == "OPEN" && !pr.base_ref_name.is_empty() && pr.base_ref_name != into)
            .then(|| pr.base_ref_name.clone())
    }

    /// "Split into stacked PRs", for a task agent's branch not split yet.
    fn render_split(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.can_split || self.stack.is_some() {
            return None;
        }
        let theme = Theme::get(cx);
        let dir = self.dir.clone();
        let split = button("pr-split", Icon::Layers, "Split into stacked PRs", &theme)
            .tooltip(Tooltip::text(
                "Split the branch into stacked PRs by layer: logic, tests, docs & comments, or \
                your own",
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSplit(dir.clone()))));
        Some(div().flex().justify_end().child(split).into_any_element())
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
            Setup::NoStackExtension => (
                "Install gh's stack extension".into(),
                "Chained PRs become a stack on GitHub only once they're linked, which Plex does \
                with GitHub's gh stack extension (needs gh 2.90.0 or later). Install it, then \
                check again."
                    .into(),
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
            Setup::NoStackExtension => Some((
                "pr-stack-install",
                "Install gh stack",
                self.gh_command(github::STACK_INSTALL_ARGS),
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

    /// The stack view: the base branch, then each part on the one below with its PR's title and
    /// collapsed description; one button makes the missing PRs and links them as a stack.
    fn render_stack(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let Some(stack) = self.stack.clone() else {
            return div().into_any_element();
        };
        let all_made = self.parts.iter().all(|part| part.live_pr().is_some());
        let linked = stack.linked && all_made;
        let state = if linked {
            (
                "Linked as a stack on GitHub",
                theme.pr_open,
                "GitHub shows these PRs as one stack and rebases the top one itself once the \
                bottom one merges",
            )
        } else if all_made {
            (
                "Not linked as a stack",
                theme.warning,
                "The PRs exist but GitHub shows them as plain PRs until they're linked",
            )
        } else {
            (
                "Not created yet",
                theme.text_muted,
                "Create stacked PRs makes every part's PR, bottom first, and links them",
            )
        };
        let state = div()
            .id("pr-stack-state")
            .debug_selector(|| "pr-stack-state".into())
            .text_color(rgb(state.1))
            .tooltip(Tooltip::text(state.2))
            .child(state.0);
        let dir = self.dir.clone();
        let resplit = button("pr-split", Icon::Layers, "Re-split", &theme)
            .tooltip(Tooltip::text(
                "Sort the branch's hunks again (new ones by Claude Code), edit the layers and \
                rebuild the parts; parts with a PR are force-pushed (with lease)",
            ))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(OpenSplit(dir.clone()))));
        let heading = div()
            .flex()
            .items_center()
            .gap_2()
            .child(icon(Icon::Layers).text_color(rgb(theme.text_muted)))
            .child(div().text_color(rgb(theme.text_bright)).child("Stack"))
            .child(state)
            .child(div().flex_1())
            .child(resplit);
        let base = div()
            .debug_selector(|| "pr-stack-base".into())
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(theme.markdown_code_bg))
                    .text_color(rgb(theme.text_bright))
                    .child(stack.base.clone()),
            )
            .child(div().text_color(rgb(theme.text_muted)).child("base branch"));
        let parts: Vec<AnyElement> = (0..stack.parts.len())
            .map(|ix| self.render_stack_part(&stack, ix, cx))
            .collect();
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
        let install = (!linked && !self.stack_extension)
            .then(|| self.render_missing(&Setup::NoStackExtension, cx));
        let note = if linked && self.below_merged() {
            Some((
                "pr-linked-note",
                format!(
                    "The bottom PR was merged: GitHub rebases the rest of a linked stack onto {} \
                    itself.",
                    stack.base
                ),
                theme.text_muted,
            ))
        } else {
            None
        };
        let note = note.map(|(id, text, color)| {
            div()
                .debug_selector(move || id.into())
                .whitespace_normal()
                .text_color(rgb(color))
                .child(text)
        });
        let restack = (self.below_merged() && !stack.linked).then(|| {
            let base = stack.base.clone();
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
                            "The bottom PR was merged: restack the parts above onto {base}, or \
                            their PRs show the merged changes again after a squash merge."
                        )),
                )
                .child(
                    button("pr-restack", Icon::Refresh, "Restack", &theme)
                        .tooltip(Tooltip::text(format!(
                            "Rebuild each part above the merged ones on {base}'s tip with only \
                            its own changes, force-push them and make the lowest one's PR merge \
                            into {base}"
                        )))
                        .on_click(cx.listener(|this, _, _, cx| this.restack(cx))),
                )
        });
        let submitting = self.busy && !self.generating;
        let create = (!linked).then(|| {
            let (label, tooltip) = match (all_made, submitting) {
                (_, true) => ("Working…", "Creating and linking the pull requests"),
                (false, false) => (
                    "Create stacked PRs",
                    "Push the parts (with lease), create their PRs bottom first, then link them \
                    as a stack on GitHub (gh stack link)",
                ),
                (true, false) => (
                    "Link as stack",
                    "Link the parts' PRs as a stack on GitHub (gh stack link)",
                ),
            };
            let id = if all_made {
                "pr-stack-link"
            } else {
                "pr-stack-create"
            };
            let mut create =
                button(id, Icon::GitPullRequest, label, &theme).tooltip(Tooltip::text(tooltip));
            if self.busy || !self.stack_extension {
                create = create
                    .bg(rgb(theme.border))
                    .text_color(rgb(theme.text_muted));
            } else {
                create = create.on_click(cx.listener(|this, _, _, cx| this.create_stack(cx)));
            }
            create
        });
        let reload = button("pr-reload", Icon::Refresh, "Reload from GitHub", &theme)
            .tooltip(Tooltip::text(
                "Look the PRs up again, showing the titles and descriptions GitHub has",
            ))
            .on_click(cx.listener(|this, _, _, cx| this.check(cx)));
        div()
            .debug_selector(|| "pr-stack".into())
            .flex()
            .flex_col()
            .gap_3()
            .child(heading)
            .children(self.overwritten.clone().map(|text| {
                div()
                    .debug_selector(|| "pr-stack-overwritten".into())
                    .whitespace_normal()
                    .text_color(rgb(theme.warning))
                    .child(text)
            }))
            .child(div().flex().flex_col().gap_2().child(base).children(parts))
            .children(install)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(field(
                        "pr-instructions",
                        "Instructions for Generate (each part's)",
                        self.instructions_input.clone().into_any_element(),
                        None,
                        &theme,
                    ))
                    .children(template_hint),
            )
            .children(note)
            .children(restack)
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
                    .child(reload)
                    .children(create),
            )
            .into_any_element()
    }

    /// Stack part `ix`, indented on the one below: which PR it is, its branch → what it merges
    /// into, its PR's badge once made, the title, and the description (collapsed at first;
    /// raw or rendered when shown), with Generate and, once made, Update.
    fn render_stack_part(&self, stack: &Stack, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let (part, form) = (&stack.parts[ix], &self.parts[ix]);
        let into = self.merges_into(ix);
        let order = match ix {
            0 => "merges first",
            ix if ix + 1 == stack.parts.len() => "on top",
            _ => "then, merges after the one below",
        };
        let badge = form.pr.as_ref().map(|pr| {
            let url = pr.url.clone();
            pr_status::badge(SharedString::from(format!("pr-stack-pr-{ix}")), pr, &theme)
                .debug_selector(move || format!("pr-stack-pr-{ix}"))
                .tooltip(Tooltip::text(format!(
                    "PR #{} ({}) — open {} in the browser",
                    pr.number,
                    pr_status::state_name(pr),
                    pr.url
                )))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_muted))
                    .child("└"),
            )
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_bright))
                    .child(format!("{}. {} PR", ix + 1, part.name)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("pr-stack-branch-{ix}")))
                    .debug_selector(move || format!("pr-stack-branch-{ix}"))
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(theme.text_muted))
                    .tooltip(Tooltip::text(format!("{} → {into} ({order})", part.branch)))
                    .child(format!("{} → {into} · {order}", part.branch)),
            )
            .child(div().flex_1())
            .children(self.counts.get(ix).and_then(|counts| {
                Some(
                    diff_counts::label(counts, &theme)?
                        .id(SharedString::from(format!("pr-stack-counts-{ix}")))
                        .debug_selector(move || format!("pr-stack-counts-{ix}"))
                        .tooltip(Tooltip::text(layer_tooltip(counts))),
                )
            }))
            .children(badge);
        let wrong_base = self.wrong_base(ix).map(|on_github| {
            div()
                .debug_selector(move || format!("pr-stack-wrong-base-{ix}"))
                .pl(Rems(1.25))
                .whitespace_normal()
                .text_size(SMALL_FONT_SIZE)
                .text_color(rgb(theme.warning))
                .child(format!(
                    "Its PR merges into {on_github} on GitHub: Update makes it merge into {into}."
                ))
        });
        let chevron = if form.expanded {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        };
        let toggle = div()
            .id(SharedString::from(format!("pr-stack-desc-toggle-{ix}")))
            .debug_selector(move || format!("pr-stack-desc-toggle-{ix}"))
            .flex()
            .items_center()
            .gap_1()
            .cursor_pointer()
            .text_size(SMALL_FONT_SIZE)
            .text_color(rgb(theme.text_muted))
            .hover(|style| style.text_color(rgb(theme.text)))
            .tooltip(Tooltip::text(if form.expanded {
                "Hide the description"
            } else {
                "Show the description"
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle_part_description(ix, cx)))
            .child(icon(chevron).text_color(rgb(theme.text_muted)))
            .child("Description");
        let generating = self.generating_part == Some(ix);
        let generate = {
            let label = if generating {
                "Generating…"
            } else {
                "Generate"
            };
            let id = SharedString::from(format!("pr-stack-generate-{ix}"));
            let selector = id.clone();
            let mut generate = small_button(id, Icon::Generate, label, &theme)
                .debug_selector(move || selector.to_string())
                .tooltip(Tooltip::text(
                    "Have Claude Code describe this part's own changes, replacing its description",
                ));
            if self.busy {
                generate = generate.text_color(rgb(theme.text_muted));
            } else {
                generate = generate
                    .on_click(cx.listener(move |this, _, _, cx| this.generate_part(ix, cx)));
            }
            generate
        };
        let preview_toggle = form.expanded.then(|| {
            let (which, tip) = if form.preview {
                (Icon::Code, "Edit Markdown")
            } else {
                (Icon::Preview, "Preview Markdown")
            };
            let id = format!("pr-stack-preview-toggle-{ix}");
            let selector = id.clone();
            icon_button(SharedString::from(id), which, theme.text_muted, &theme)
                .debug_selector(move || selector.clone())
                .tooltip(Tooltip::text(tip))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_part_preview(ix, cx)))
        });
        let update = form
            .live_pr()
            .is_some_and(|pr| pr.state == "OPEN")
            .then(|| {
                let id = SharedString::from(format!("pr-stack-update-{ix}"));
                let selector = id.clone();
                let mut update = small_button(id, Icon::GitPullRequest, "Update", &theme)
                    .debug_selector(move || selector.to_string())
                    .tooltip(Tooltip::text(
                        "Set this PR's title and description on GitHub to these",
                    ));
                if self.busy {
                    update = update.text_color(rgb(theme.text_muted));
                } else {
                    update = update
                        .on_click(cx.listener(move |this, _, _, cx| this.update_part(ix, cx)));
                }
                update
            });
        let description = form.expanded.then(|| {
            let body = if form.preview {
                self.render_markdown(
                    form.body.read(cx).text(),
                    format!("pr-stack-preview-{ix}"),
                    &theme,
                )
            } else {
                form.body.clone().into_any_element()
            };
            boxed(format!("pr-stack-body-{ix}"), body, &theme)
        });
        div()
            .debug_selector(move || format!("pr-stack-part-{ix}"))
            .flex()
            .flex_col()
            .gap_1()
            // Each part sits on the one below it.
            .ml(Rems(1.25 * ix as f32))
            .child(header)
            .children(wrong_base)
            .child(
                div()
                    .pl(Rems(1.25))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(boxed(
                        format!("pr-stack-title-{ix}"),
                        form.title.clone().into_any_element(),
                        &theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(toggle)
                            .child(div().flex_1())
                            .children(preview_toggle)
                            .child(generate)
                            .children(update),
                    )
                    .children(description),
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
            let text = self.body_input.read(cx).text();
            self.render_markdown(text, "pr-body-preview".into(), &theme)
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

    /// `text` (a description) rendered as Markdown, as `selector`; parsed on each render, so it
    /// shows edits and what Generate wrote (descriptions are short).
    fn render_markdown(&self, text: &str, selector: String, theme: &Theme) -> AnyElement {
        let blocks = markdown::parse(text);
        // Web links open; relative links (resolved from the worktree) have nowhere to show here.
        let open_file: markdown_view::OpenFile = Rc::new(|_, _| {});
        let empty = format!("{selector}-empty");
        div()
            .debug_selector(move || selector.clone())
            .min_h(LINE_HEIGHT * 6.)
            .py_1()
            .cursor_default()
            .when(blocks.is_empty(), |this| {
                this.child(
                    div()
                        .debug_selector(move || empty.clone())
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

    /// Above a PR not in a stack Plex made (a plain worktree's): the stack found on GitHub it's
    /// in, as the stack button with its parts' PRs, and whether it's linked there.
    fn render_found_stack(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.stack.is_some() || self.stacked_on.is_some() {
            return None;
        }
        let found = self.found_stack.as_ref()?;
        let theme = Theme::get(cx);
        let what = match found.linked {
            Some(true) => "In a stack linked on GitHub",
            _ => "Stacked on other PRs by their bases (not linked as a stack)",
        };
        let parts = pr_status::found_parts(found);
        let button = pr_status::stack_button("pr-found-stack".into(), parts.len(), &theme)
            .hoverable_tooltip(pr_status::stack_popover(
                "pr-found-stack-part".into(),
                parts,
            ));
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(button)
                .child(div().text_color(rgb(theme.text_muted)).child(what))
                .into_any_element(),
        )
    }

    /// Above a dependent task agent's form, PR or stack: what its PRs are stacked on (the
    /// dependency's PR badge) and whether the chain is linked (else Link as stack); what to do
    /// when that branch moved, or its PR merged.
    fn render_stacked_on(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let on = self.stacked_on.as_ref()?;
        let theme = Theme::get(cx);
        let what = match &self.dep_pr {
            Some(_) => format!("Stacked on task {}'s PR", on.task),
            None => format!(
                "Stacked on task {}'s branch {} (no PR yet)",
                on.task, on.branch
            ),
        };
        let badge = self.dep_pr.as_ref().map(|pr| {
            let url = pr.url.clone();
            pr_status::badge("pr-dep-pr", pr, &theme)
                .debug_selector(|| "pr-dep-pr".into())
                .tooltip(Tooltip::text(pr_status::tooltip(pr)))
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        let linked = on.linked.then(|| {
            div()
                .debug_selector(|| "pr-chain-linked".into())
                .text_color(rgb(theme.pr_open))
                .child("linked as one stack on GitHub")
        });
        let link = self.can_link_chain().then(|| {
            button("pr-chain-link", Icon::Layers, "Link as stack", &theme)
                .tooltip(Tooltip::text(format!(
                    "Link task {}'s PRs and this branch's as one stack on GitHub, bottom first \
                    (gh stack link)",
                    on.task
                )))
                .on_click(cx.listener(|this, _, _, cx| this.link_chain(cx)))
        });
        let heading = div()
            .debug_selector(|| "pr-stacked-on".into())
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(icon(Icon::Layers).text_color(rgb(theme.text_muted)))
            .child(div().text_color(rgb(theme.text_muted)).child(what))
            .children(badge)
            .children(linked)
            .child(div().flex_1())
            .children(link);
        let note = |id: &'static str, text: String, color: u32| {
            div()
                .debug_selector(move || id.into())
                .flex_1()
                .min_w_0()
                .whitespace_normal()
                .text_color(rgb(color))
                .child(text)
        };
        let merged = self.dep_pr.as_ref().filter(|pr| pr.state == "MERGED");
        let moved = (self.dep_moved && merged.is_none()).then(|| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(note(
                    "pr-dep-moved",
                    format!(
                        "Task {}'s branch moved: {} has commits this branch doesn't.",
                        on.task, on.branch
                    ),
                    theme.warning,
                ))
                .child(
                    button("pr-dep-merge", Icon::Send, "Ask agent to merge", &theme)
                        .tooltip(Tooltip::text(format!(
                            "Send this task's agent follow-up work: merge {} into its branch \
                            and resolve any conflicts",
                            on.branch
                        )))
                        .on_click(cx.listener(|this, _, _, cx| this.ask_agent(false, cx))),
                )
        });
        let merged = merged.map(|dep| {
            let base = dep.base_ref_name.clone();
            if on.linked {
                return div().child(note(
                    "pr-dep-merged",
                    format!(
                        "Task {}'s PR merged: GitHub retargets and rebases the rest of a linked \
                        stack onto {base} itself.",
                        on.task
                    ),
                    theme.text_muted,
                ));
            }
            let retarget = self.retarget().map(|to| {
                button("pr-retarget", Icon::GitPullRequest, "Retarget", &theme)
                    .tooltip(Tooltip::text(format!(
                        "Make this PR merge into {to} (gh pr edit --base)"
                    )))
                    .on_click(cx.listener(|this, _, _, cx| this.retarget_pr(cx)))
            });
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(note(
                    "pr-dep-merged",
                    format!(
                        "Task {}'s PR merged into {base}: point this PR at {base}; after a \
                        squash merge, have the agent rebase too, or the PR shows task {}'s \
                        changes again.",
                        on.task, on.task
                    ),
                    theme.warning,
                ))
                .children(retarget)
                .child(
                    button("pr-dep-rebase", Icon::Send, "Ask agent to rebase", &theme)
                        .tooltip(Tooltip::text(format!(
                            "Send this task's agent follow-up work: rebase its own commits onto \
                            {base} and force-push (with lease)"
                        )))
                        .on_click(cx.listener(|this, _, _, cx| this.ask_agent(true, cx))),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(heading)
                .children(moved)
                .children(merged)
                .into_any_element(),
        )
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

/// `3 files changed, 120 lines added, 45 removed in this part`, for its counts' tooltip.
fn layer_tooltip(counts: &ChangeCounts) -> String {
    let plural =
        |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
    format!(
        "{} changed, {} added, {} removed in this part: its layer's hunks of the branch",
        plural(counts.files, "file", "files"),
        plural(counts.added, "line", "lines"),
        counts.removed
    )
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

/// A smaller button with an icon and a label, for a stack part's row.
fn small_button(
    id: SharedString,
    which: Icon,
    label: &'static str,
    theme: &Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap_1()
        .px_1p5()
        .rounded_sm()
        .text_size(SMALL_FONT_SIZE)
        .bg(rgb(theme.button))
        .cursor_pointer()
        .hover(|style| style.bg(rgb(theme.button_hover)))
        .child(icon(which).text_color(rgb(theme.text)))
        .child(label)
}

/// A bordered box around `input` (a text box, or a description's preview), as `name`.
fn boxed(name: String, input: AnyElement, theme: &Theme) -> AnyElement {
    div()
        .debug_selector(move || name.clone())
        // Columns down to the input, so it's stretched to the box width.
        .flex()
        .flex_col()
        .p_1()
        .rounded_sm()
        .border_1()
        .border_color(rgb(theme.border))
        .bg(rgb(theme.background))
        .cursor_text()
        .child(input)
        .into_any_element()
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
        let where_ = match (&self.place, &self.shown) {
            (Some((place, _)), _) => place.clone(),
            (None, Shown::Loading(ready))
            | (None, Shown::Create(ready))
            | (None, Shown::Pr(ready, _))
            | (None, Shown::Stack(ready)) => format!("{} · {}", ready.repo, ready.branch),
            _ => folder_name(&self.dir),
        };
        let where_color = self
            .place
            .as_ref()
            .map_or(theme.text_muted, |(_, color)| *color);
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
                .child(match &self.stack {
                    Some(_) => {
                        format!("Looking for the pull requests of {}'s stack…", ready.branch)
                    }
                    None => format!("Looking for a pull request from {}…", ready.branch),
                })
                .into_any_element(),
            Shown::Stack(_) => self.render_stack(cx),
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
            _ if self.stack.is_some() => "Stacked pull requests",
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
                                        .text_color(rgb(where_color))
                                        .child(SharedString::from(where_)),
                                ),
                        )
                        .children(match &shown {
                            Shown::Create(_) | Shown::Pr(..) | Shown::Stack(_) => {
                                self.render_stacked_on(cx)
                            }
                            _ => None,
                        })
                        .children(match &shown {
                            Shown::Pr(..) => self.render_found_stack(cx),
                            _ => None,
                        })
                        .children(self.render_split(cx))
                        .child(body),
                ),
            )
    }
}

/// Create stacked PRs after the push: makes the PRs of `parts` that have none (an `Err` with
/// the PR to make), bottom first, then links all of them as a stack, on the PRs (URLs) of the
/// chain it's stacked on, `below`, when given. Blocking.
fn make_and_link(
    gh: &Path,
    dir: &Path,
    ready: &Ready,
    below: Option<&[String]>,
    parts: &[(String, Result<String, NewPr>)],
) -> Result<(), String> {
    let mut urls = below.unwrap_or_default().to_vec();
    for (branch, pr) in parts {
        let url = match pr {
            Ok(url) => url.clone(),
            Err(pr) => {
                // Just pushed: `create_pr` doesn't push again.
                let part = Ready {
                    branch: branch.clone(),
                    upstream: true,
                    ahead: 0,
                    ..ready.clone()
                };
                github::create_pr(gh, dir, &part, pr)
                    .map_err(|err| format!("Creating the pull request of {branch} failed: {err}"))?
            }
        };
        urls.push(url);
    }
    github::link_stack(gh, dir, &urls).map_err(|err| {
        format!(
            "The pull requests are made, but linking them as a stack failed ({err}). \
            Fix that, then Link as stack."
        )
    })
}

/// The URLs of the open PRs of the chain's branches below the agent's own (`on.below`), bottom
/// first; an error naming the first without one. Blocking.
fn chain_urls(gh: &Path, dir: &Path, on: &StackedOn) -> Result<Vec<String>, String> {
    (on.below.iter())
        .map(|branch| {
            git::check_branch(dir, branch)?;
            match github::named_branch_pr(gh, dir, branch)? {
                Some(pr) if pr.state == "OPEN" => Ok(pr.url),
                _ => Err(format!(
                    "{branch} has no open pull request: make the PRs of task {} first.",
                    on.task
                )),
            }
        })
        .collect()
}

/// Checks the branch the agent's PR is stacked on (task `on.task`'s) is on GitHub: a PR can't
/// merge into a branch that isn't. Blocking (network).
fn dep_pushed(dir: &Path, remote: &str, on: &StackedOn) -> Result<(), String> {
    match git::remote_has_branch(dir, remote, &on.branch) {
        Ok(true) => Ok(()),
        Ok(false) => Err(format!(
            "Task {task}'s branch {branch} isn't on GitHub yet, and this PR merges into it: make \
            task {task}'s PR first (or push {branch}), then Create.",
            task = on.task,
            branch = on.branch
        )),
        Err(err) => Err(format!("Couldn't check {} is on GitHub: {err}", on.branch)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(state: &str, base: &str) -> PullRequest {
        PullRequest {
            number: 1,
            url: String::new(),
            title: String::new(),
            body: String::new(),
            state: state.into(),
            is_draft: false,
            base_ref_name: base.into(),
        }
    }

    #[test]
    fn retargets_once_the_dependencys_pr_merged() {
        let (merged, open) = (pr("MERGED", "main"), pr("OPEN", "a/dev"));
        assert_eq!(
            retarget_to(Some(&merged), Some(&open), "a/dev", false).as_deref(),
            Some("main")
        );
        // Not merged yet, retargeted already, its own not open, or linked (GitHub does it).
        let dep_open = pr("OPEN", "main");
        assert_eq!(
            retarget_to(Some(&dep_open), Some(&open), "a/dev", false),
            None
        );
        let moved = pr("OPEN", "main");
        assert_eq!(
            retarget_to(Some(&merged), Some(&moved), "a/dev", false),
            None
        );
        let closed = pr("CLOSED", "a/dev");
        assert_eq!(
            retarget_to(Some(&merged), Some(&closed), "a/dev", false),
            None
        );
        assert_eq!(retarget_to(Some(&merged), Some(&open), "a/dev", true), None);
        assert_eq!(retarget_to(None, Some(&open), "a/dev", false), None);
        assert_eq!(retarget_to(Some(&merged), None, "a/dev", false), None);
    }
}
