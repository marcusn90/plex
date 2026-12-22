//! Pull request picker at the top of New task's form: checks gh is installed and logged in
//! (guiding the user through setup if not), then searches the open PRs of every workspace repo
//! on GitHub as you type; the PRs picked go on with Continue (docs/TASKS.md, "Continue from PR"),
//! or are tracked with Add (the sidebar's PRs section, `set_tracking`).

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, Render, SharedString, Task, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::github::{self, PrHit, Setup};
use crate::icon::{Icon, icon, icon_button};
use crate::paths::folder_name;
use crate::task;
use crate::text_input::{self, Changed, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const DEBOUNCE: Duration = Duration::from_millis(300);
const LOGIN: &str = "gh auth login";
const FORK_TOOLTIP: &str = "PRs from forks aren't supported yet";

// Whether tests fake gh.
#[derive(Default)]
struct GhSearch {
    fake: bool,
}

impl Global for GhSearch {}

/// For tests: no gh runs; results come in through `check_done`, `search_done` and
/// `open_done`, called by the test.
pub fn fake_gh(cx: &mut App) {
    cx.default_global::<GhSearch>().fake = true;
}

pub enum PrSearchEvent {
    // Continue with the PRs picked.
    Continue(Vec<PrHit>),
    Dismiss,
}

#[derive(Clone, Debug, PartialEq)]
pub enum PrSearchState {
    Checking,
    // gh can't be used yet (`NotInstalled`, `NotLoggedIn`), no repo is on GitHub
    // (`NoGithubRemote`), or what went wrong.
    Setup(Setup),
    Search,
}

pub struct PrSearch {
    state: PrSearchState,
    gh: PathBuf,
    // The workspace's folders to search, and those on GitHub (folder, `owner/name`) once checked.
    roots: Vec<PathBuf>,
    repos: Vec<(PathBuf, String)>,
    input: Entity<TextInput>,
    // The query searched last (trimmed); only its results are shown.
    query: String,
    hits: Vec<PrHit>,
    // Every repo's open PRs, listed once after the check, to find whole stacks in (not only
    // among the hits); and the stack each hit is in, bottom first (`github::hit_stack`).
    open: Vec<PrHit>,
    stacks: Vec<Option<Vec<PrHit>>>,
    // A stacked PR clicked: the stack offered whole ("Pick the whole stack") or the PR alone.
    offer: Option<(PrHit, Vec<PrHit>)>,
    // Picked so far, in the order picked; kept across searches.
    picked: Vec<PrHit>,
    selected: usize,
    searching: bool,
    // Why the last search failed (in some repo).
    error: Option<String>,
    checks: usize,
    // Picking PRs to track (the sidebar's "Add from GitHub"), not to continue in a task.
    tracking: bool,
    focus_handle: FocusHandle,
    // The check or search under way; replacing it drops a superseded one.
    _work: Task<()>,
    // Listing the open PRs.
    _open: Task<()>,
}

impl EventEmitter<PrSearchEvent> for PrSearch {}

impl PrSearch {
    /// Checks gh with `gh`, then searches the open PRs of `roots` that are on GitHub.
    pub fn new(
        gh: PathBuf,
        roots: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| TextInput::new(false, "Search open PRs: a number or words…", cx));
        cx.subscribe_in(&input, window, |this, _, _: &Changed, window, cx| {
            this.query_changed(window, cx)
        })
        .detach();
        let mut view = Self {
            state: PrSearchState::Checking,
            gh,
            roots,
            repos: Vec::new(),
            input,
            query: String::new(),
            hits: Vec::new(),
            open: Vec::new(),
            stacks: Vec::new(),
            offer: None,
            picked: Vec::new(),
            selected: 0,
            searching: false,
            error: None,
            checks: 0,
            tracking: false,
            focus_handle: cx.focus_handle(),
            _work: Task::ready(()),
            _open: Task::ready(()),
        };
        view.focus_handle.focus(window);
        view.check(window, cx);
        view
    }

    /// Picks PRs to track (the sidebar's PRs section) instead: its title and button say so.
    pub fn set_tracking(&mut self, cx: &mut Context<Self>) {
        self.tracking = true;
        cx.notify();
    }

    pub fn state(&self) -> &PrSearchState {
        &self.state
    }

    pub fn hits(&self) -> &[PrHit] {
        &self.hits
    }

    /// The stack hit `row` is in, bottom first, if any.
    pub fn stack(&self, row: usize) -> Option<&[PrHit]> {
        self.stacks.get(row)?.as_deref()
    }

    /// The stack offered whole after a stacked PR was clicked.
    pub fn offer(&self) -> Option<&[PrHit]> {
        self.offer.as_ref().map(|(_, stack)| stack.as_slice())
    }

    /// The PRs picked so far.
    pub fn picked(&self) -> &[PrHit] {
        &self.picked
    }

    pub fn checks(&self) -> usize {
        self.checks
    }

    /// The query whose results are awaited or shown.
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn fake(cx: &App) -> bool {
        cx.try_global::<GhSearch>().is_some_and(|gh| gh.fake)
    }

    /// Checks gh and which repos are on GitHub, in the background.
    pub fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checks += 1;
        self.state = PrSearchState::Checking;
        self.error = None;
        cx.notify();
        if Self::fake(cx) {
            return;
        }
        let (gh, roots) = (self.gh.clone(), self.roots.clone());
        let check = cx.background_spawn(async move { github::search_setup(&gh, &roots) });
        self._work = cx.spawn_in(window, async move |this, cx| {
            let result = check.await;
            let _ = this.update_in(cx, |this, window, cx| this.check_done(result, window, cx));
        });
    }

    /// The setup check's result: the search over `repos` (folder, `owner/name`), or what's
    /// missing.
    pub fn check_done(
        &mut self,
        result: Result<Vec<(PathBuf, String)>, Setup>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(repos) => {
                self.repos = repos;
                self.state = PrSearchState::Search;
                self.list_open(cx);
                self.input.focus_handle(cx).focus(window);
                self.query.clear();
                self.query_changed(window, cx);
            }
            Err(setup) => {
                self.state = PrSearchState::Setup(setup);
                self.focus_handle.focus(window);
            }
        }
        cx.notify();
    }

    // Searches the box's text after a pause in typing; an empty box lists the open PRs.
    fn query_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_string();
        if query == self.query && (self.searching || !self.hits.is_empty()) {
            return;
        }
        self.query = query.clone();
        self.error = None;
        self.searching = true;
        self._work = Task::ready(());
        cx.notify();
        if Self::fake(cx) {
            return;
        }
        let (gh, repos) = (self.gh.clone(), self.repos.clone());
        self._work = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let search = query.clone();
            let (hits, errors) = cx
                .background_spawn(async move {
                    // Every repo's, in the workspace's order; an error from one doesn't hide
                    // the others' PRs.
                    let mut hits = Vec::new();
                    let mut errors = Vec::new();
                    for (local, repo) in &repos {
                        match github::search_prs(&gh, local, repo, &search) {
                            Ok(found) => hits.extend(found),
                            Err(err) => errors.push(format!("{repo}: {err}")),
                        }
                    }
                    (hits, errors)
                })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.search_done(&query, Ok(hits), window, cx);
                if !errors.is_empty() && query == this.query {
                    this.error = Some(errors.join("\n"));
                }
            });
        });
    }

    // Lists every repo's open PRs in the background, for whole stacks.
    fn list_open(&mut self, cx: &mut Context<Self>) {
        if Self::fake(cx) {
            return;
        }
        let (gh, repos) = (self.gh.clone(), self.repos.clone());
        let list = cx.background_spawn(async move {
            // A repo whose list fails only shows the stacks among its search hits.
            let lists = repos
                .iter()
                .map(|(local, repo)| github::open_pr_hits(&gh, local, repo));
            lists.flat_map(Result::unwrap_or_default).collect()
        });
        self._open = cx.spawn(async move |this, cx| {
            let open = list.await;
            let _ = this.update(cx, |this, cx| this.open_done(open, cx));
        });
    }

    /// The workspace repos' open PRs, listed: the hits' stacks are found among them too.
    pub fn open_done(&mut self, open: Vec<PrHit>, cx: &mut Context<Self>) {
        self.open = open;
        self.find_stacks();
        cx.notify();
    }

    fn find_stacks(&mut self) {
        // The hits too: a PR opened since the list was made.
        let mut all = self.open.clone();
        for hit in &self.hits {
            if !all
                .iter()
                .any(|pr| pr.repo == hit.repo && pr.number == hit.number)
            {
                all.push(hit.clone());
            }
        }
        self.stacks = (self.hits.iter())
            .map(|hit| github::hit_stack(&all, hit))
            .collect();
    }

    /// Results of searching `query`; dropped unless it's still the latest query.
    pub fn search_done(
        &mut self,
        query: &str,
        result: Result<Vec<PrHit>, String>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if query != self.query || self.state != PrSearchState::Search {
            return;
        }
        self.searching = false;
        match result {
            Ok(hits) => {
                self.hits = hits;
                // On the first PR that can be picked.
                self.selected = (self.hits.iter())
                    .position(|hit| !hit.is_cross_repository)
                    .unwrap_or(0);
            }
            Err(error) => {
                self.hits.clear();
                self.error = Some(error);
            }
        }
        self.find_stacks();
        cx.notify();
    }

    /// Picks PR `row` of the results, or unpicks it; not one from a fork.
    pub fn pick(&mut self, row: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(row) else {
            return;
        };
        if hit.is_cross_repository {
            self.error = Some(format!("#{}: {FORK_TOOLTIP}.", hit.number));
            cx.notify();
            return;
        }
        let stack = self.stack(row).map(<[PrHit]>::to_vec);
        self.offer = None;
        match (self.picked_ix(hit), stack) {
            (Some(ix), _) => drop(self.picked.remove(ix)),
            // In a stack not all picked yet: offered whole, or alone.
            (None, Some(stack)) if stack.iter().any(|pr| self.picked_ix(pr).is_none()) => {
                self.offer = Some((hit.clone(), stack));
            }
            (None, _) => self.picked.push(hit.clone()),
        }
        cx.notify();
    }

    /// Picks every PR of the stack offered, bottom first.
    pub fn pick_whole_stack(&mut self, cx: &mut Context<Self>) {
        let Some((_, stack)) = self.offer.take() else {
            return;
        };
        for pr in stack {
            if self.picked_ix(&pr).is_none() {
                self.picked.push(pr);
            }
        }
        cx.notify();
    }

    /// Picks only the PR whose stack is offered.
    pub fn pick_alone(&mut self, cx: &mut Context<Self>) {
        if let Some((hit, _)) = self.offer.take() {
            self.picked.push(hit);
            cx.notify();
        }
    }

    fn picked_ix(&self, hit: &PrHit) -> Option<usize> {
        (self.picked.iter()).position(|p| p.repo == hit.repo && p.number == hit.number)
    }

    /// Goes on with the PRs picked, if any.
    pub fn continue_with_picked(&mut self, cx: &mut Context<Self>) {
        if !self.picked.is_empty() {
            cx.emit(PrSearchEvent::Continue(self.picked.clone()));
        }
    }

    fn move_selection(&mut self, delta: isize, cx: &mut Context<Self>) {
        let count = self.hits.len() as isize;
        if count > 0 {
            self.selected = (self.selected as isize + delta).rem_euclid(count) as usize;
            cx.notify();
        }
    }

    fn message(selector: &'static str, text: impl Into<SharedString>, color: u32) -> AnyElement {
        div()
            .debug_selector(move || selector.into())
            .px_2()
            .py_1()
            .whitespace_normal()
            .text_color(rgb(color))
            .child(text.into())
            .into_any_element()
    }

    // A command to run in a terminal, with a copy button.
    fn command(
        &self,
        id: &'static str,
        command: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = Theme::get(cx);
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(theme.background))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .whitespace_normal()
                    .font_family(FONT_FAMILY)
                    .text_color(rgb(theme.text_bright))
                    .child(command),
            )
            .child(
                icon_button(id, Icon::Copy, theme.text_muted, &theme)
                    .debug_selector(move || id.into())
                    .tooltip(Tooltip::text("Copy"))
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(command.to_string()))
                    }),
            )
            .into_any_element()
    }

    fn render_setup(&self, setup: &Setup, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let about = "Plex finds pull requests through the GitHub CLI, gh, which you install and \
            log in to; Plex stores no credentials.";
        let mut rows = Vec::new();
        match setup {
            Setup::NotInstalled => {
                rows.push(Self::message("prs-setup-install", about, theme.text));
                rows.push(Self::message(
                    "prs-install-steps",
                    "gh wasn't found. Install it with Homebrew, in a terminal:",
                    theme.text_muted,
                ));
                rows.push(self.command("prs-copy-install", github::INSTALL_COMMAND, cx));
                rows.push(
                    div()
                        .id("prs-install-docs")
                        .debug_selector(|| "prs-install-docs".into())
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .text_color(rgb(theme.markdown_link))
                        .hover(|style| style.underline())
                        .tooltip(Tooltip::text("gh's install guide, in your browser"))
                        .on_click(|_, _, cx| cx.open_url(github::INSTALL_URL))
                        .child(icon(Icon::ExternalLink).text_color(rgb(theme.markdown_link)))
                        .child("Other ways to install it")
                        .into_any_element(),
                );
            }
            Setup::NotLoggedIn(_) => {
                rows.push(Self::message("prs-setup-login", about, theme.text));
                rows.push(Self::message(
                    "prs-login-steps",
                    "gh isn't logged in to GitHub. Log in in a terminal (a Plex terminal works); \
                    gh keeps the credentials, not Plex:",
                    theme.text_muted,
                ));
                rows.push(self.command("prs-copy-login", LOGIN, cx));
            }
            Setup::NoGithubRemote => rows.push(Self::message(
                "prs-no-github",
                "None of the workspace's repos has a remote on github.com.",
                theme.text_muted,
            )),
            Setup::Failed(error) => {
                let text = format!("gh failed: {error}");
                rows.push(Self::message("prs-check-failed", text, theme.error));
            }
            // Not from `search_setup`.
            Setup::Detached
            | Setup::OnDefaultBranch(_)
            | Setup::NoStackExtension
            | Setup::Ready(_) => {}
        }
        rows.push(
            div()
                .flex()
                .px_2()
                .py_1()
                .child(
                    div()
                        .id("prs-check-again")
                        .debug_selector(|| "prs-check-again".into())
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .bg(rgb(theme.button))
                        .text_color(rgb(theme.text_bright))
                        .hover(|style| style.bg(rgb(theme.button_hover)))
                        .on_click(cx.listener(|this, _, window, cx| this.check(window, cx)))
                        .child("Check again"),
                )
                .into_any_element(),
        );
        rows
    }

    fn render_row(&self, row: usize, hit: &PrHit, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let selected = row == self.selected;
        let fork = hit.is_cross_repository;
        let picked = self.picked_ix(hit).is_some();
        let muted = |this: gpui::Div| this.text_xs().text_color(rgb(theme.text_muted));
        // The repo's folder name, as the workspace shows it; the GitHub name on hover.
        let tooltip = format!(
            "{} ({})\n{} ← {}{}",
            hit.repo,
            hit.local.display(),
            hit.base_ref_name,
            hit.head_ref_name,
            if fork {
                format!("\n\n{FORK_TOOLTIP}")
            } else {
                String::new()
            }
        );
        div()
            .id(("prs-row", row))
            .debug_selector(move || format!("prs-row-{row}"))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .whitespace_nowrap()
            .tooltip(Tooltip::text(tooltip))
            .when(fork, |this| this.text_color(rgb(theme.text_muted)))
            .when(!fork, |this| {
                this.cursor_pointer()
                    .when(selected, |this| this.bg(rgb(theme.button)))
                    .when(!selected, |this| {
                        this.hover(|style| style.bg(rgb(theme.border)))
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.pick(row, cx)))
            })
            .child(
                icon(if picked { Icon::Check } else { Icon::Stop })
                    .flex_none()
                    .text_color(rgb(if picked {
                        theme.accent
                    } else {
                        theme.text_muted
                    })),
            )
            .child(muted(div().flex_none()).child(folder_name(&hit.local)))
            .child(
                div()
                    .flex_none()
                    .when(!fork, |this| this.text_color(rgb(theme.text_bright)))
                    .child(format!("#{}", hit.number)),
            )
            .child(div().flex_1().min_w_0().truncate().child(hit.title.clone()))
            .children(self.stack(row).map(|stack| {
                let at = stack
                    .iter()
                    .position(|pr| pr.number == hit.number)
                    .unwrap_or(0);
                let order: Vec<(u64, &str)> = (stack.iter())
                    .map(|pr| (pr.number, pr.title.as_str()))
                    .collect();
                div()
                    .id(("prs-stack", row))
                    .debug_selector(move || format!("prs-stack-{row}"))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(theme.border))
                    .text_xs()
                    .text_color(rgb(theme.accent))
                    .tooltip(Tooltip::text(format!(
                        "In a stack of {} PRs, bottom first: {}",
                        stack.len(),
                        task::stack_order(&order)
                    )))
                    .child(icon(Icon::Layers).text_color(rgb(theme.accent)))
                    .child(format!("stack {}/{}", at + 1, stack.len()))
            }))
            .child(
                muted(div().flex_none().max_w(gpui::rems(10.)).truncate())
                    .font_family(FONT_FAMILY)
                    .child(hit.head_ref_name.clone()),
            )
            .child(muted(div().flex_none()).child(hit.author.clone()))
            .into_any_element()
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let input = div()
            .debug_selector(|| "prs-input".into())
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(self.input.clone())
            .into_any_element();
        let status = if let Some(error) = &self.error {
            Some(Self::message("prs-error", error.clone(), theme.error))
        } else if self.searching && self.hits.is_empty() {
            Some(Self::message(
                "prs-searching",
                "Searching…",
                theme.text_muted,
            ))
        } else if self.hits.is_empty() {
            Some(Self::message(
                "prs-no-results",
                "No matching open pull requests",
                theme.text_muted,
            ))
        } else {
            None
        };
        let rows = (self.hits.iter().enumerate()).map(|(row, hit)| self.render_row(row, hit, cx));
        let list = div()
            .id("prs-rows")
            .max_h(gpui::rems(20.))
            .overflow_y_scroll()
            .p_1()
            .children(status)
            .children(rows)
            .into_any_element();
        let mut body = vec![input, list];
        body.extend(self.render_offer(cx));
        body.push(self.render_continue(cx));
        body
    }

    // After a stacked PR was clicked: its stack in order, "Pick the whole stack" (enter) or
    // only that PR.
    fn render_offer(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let (hit, stack) = self.offer.as_ref()?;
        let order: Vec<(u64, &str)> = (stack.iter())
            .map(|pr| (pr.number, pr.title.as_str()))
            .collect();
        let button = |id: &'static str, label: String, main: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .flex_none()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .text_color(rgb(theme.text_bright))
                .bg(rgb(if main { theme.button } else { theme.header }))
                .border_1()
                .border_color(rgb(theme.border))
                .hover(|style| style.bg(rgb(theme.button_hover)))
                .child(label)
        };
        Some(
            div()
                .debug_selector(|| "prs-offer".into())
                .flex()
                .flex_col()
                .gap_1()
                .mx_2()
                .p_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.accent))
                .child(
                    div()
                        .whitespace_normal()
                        .text_color(rgb(theme.text))
                        .child(format!(
                            "#{} is in a stack of {} PRs, bottom first:",
                            hit.number,
                            stack.len()
                        )),
                )
                .child(
                    div()
                        .debug_selector(|| "prs-offer-order".into())
                        .whitespace_normal()
                        .text_color(rgb(theme.text_bright))
                        .child(task::stack_order(&order)),
                )
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(
                            button(
                                "prs-pick-stack",
                                format!("Pick the whole stack ({} PRs)", stack.len()),
                                true,
                            )
                            .tooltip(Tooltip::text(match self.tracking {
                                true => "Track the whole stack as one row (enter)",
                                false => {
                                    "Continue every PR of the stack, each in its own branch (enter)"
                                }
                            }))
                            .on_click(cx.listener(|this, _, _, cx| this.pick_whole_stack(cx))),
                        )
                        .child(
                            button("prs-pick-alone", format!("Only #{}", hit.number), false)
                                .on_click(cx.listener(|this, _, _, cx| this.pick_alone(cx))),
                        ),
                )
                .into_any_element(),
        )
    }

    // The PRs picked so far (also those the current search doesn't list) and Continue.
    fn render_continue(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let can = !self.picked.is_empty();
        let (verb, tooltip) = match self.tracking {
            true => (
                "Add",
                "Add them to the sidebar's PRs section, a stack as one row",
            ),
            false => (
                "Continue",
                "Continue: New task's form, with these PRs, asks what's left to do",
            ),
        };
        let picked = match self.picked.as_slice() {
            [] if self.tracking => "Pick the PRs to track: click them, or ↑↓ and enter".to_string(),
            [] => "Pick the PRs to continue: click them, or ↑↓ and enter".to_string(),
            picked => {
                let names: Vec<String> = (picked.iter())
                    .map(|hit| format!("{} #{}", folder_name(&hit.local), hit.number))
                    .collect();
                format!("Picked: {}", names.join(", "))
            }
        };
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .child(
                div()
                    .debug_selector(|| "prs-picked".into())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(picked),
            )
            .child(
                div()
                    .id("prs-continue")
                    .debug_selector(|| "prs-continue".into())
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .tooltip(Tooltip::text(tooltip))
                    .when(can, |this| {
                        this.cursor_pointer()
                            .bg(rgb(theme.button))
                            .text_color(rgb(theme.text_bright))
                            .hover(|style| style.bg(rgb(theme.button_hover)))
                            .on_click(cx.listener(|this, _, _, cx| this.continue_with_picked(cx)))
                    })
                    .when(!can, |this| {
                        this.bg(rgb(theme.border)).text_color(rgb(theme.text_muted))
                    })
                    .child(match (self.picked.len(), self.tracking) {
                        (0 | 1, _) => verb.to_string(),
                        (n, true) => format!("Add {n}"),
                        (n, false) => format!("Continue with {n}"),
                    }),
            )
            .into_any_element()
    }
}

impl Focusable for PrSearch {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for PrSearch {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let header = div()
            .flex()
            .items_center()
            .gap_1p5()
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .text_color(rgb(theme.text_bright))
            .child(icon(Icon::GitPullRequest).text_color(rgb(theme.text_muted)))
            .child(div().flex_1().child(match self.tracking {
                true => "Track pull requests",
                false => "Continue from pull requests",
            }))
            .child(
                icon_button("prs-close", Icon::Close, theme.text_muted, &theme)
                    .debug_selector(|| "prs-close".into())
                    .tooltip(Tooltip::text("Close (esc)"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(PrSearchEvent::Dismiss))),
            );
        let body = match self.state.clone() {
            PrSearchState::Checking => vec![Self::message(
                "prs-checking",
                "Checking GitHub CLI…",
                theme.text_muted,
            )],
            PrSearchState::Setup(setup) => {
                let mut rows = self.render_setup(&setup, cx);
                rows.insert(0, div().h_1().into_any_element());
                rows
            }
            PrSearchState::Search => self.render_search(cx),
        };
        div()
            .debug_selector(|| "pr-search".into())
            .track_focus(&self.focus_handle)
            .flex()
            .flex_col()
            .gap_1()
            .w_full()
            .pb_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            // Ahead of the box's own handling: up/down would move its cursor, not the selection.
            .capture_action(cx.listener(|this, _: &text_input::Up, _, cx| {
                cx.stop_propagation();
                this.move_selection(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &text_input::Down, _, cx| {
                cx.stop_propagation();
                this.move_selection(1, cx);
            }))
            // A single-line box passes enter on: it picks the selected row (or unpicks it).
            // With a stack offered, it picks the whole stack.
            .on_action(cx.listener(|this, _: &text_input::Newline, _, cx| {
                if this.offer.is_some() {
                    this.pick_whole_stack(cx);
                } else {
                    this.pick(this.selected, cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    // Closes a stack's offer first.
                    if this.offer.take().is_some() {
                        cx.notify();
                    } else {
                        cx.emit(PrSearchEvent::Dismiss);
                    }
                }
            }))
            .child(header)
            .children(body)
    }
}
