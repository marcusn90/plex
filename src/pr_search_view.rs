//! Pull request picker at the top of New task's form: checks gh is installed and logged in
//! (guiding the user through setup if not), then searches the open PRs of every workspace repo
//! on GitHub as you type; the PRs picked go on with Continue (docs/TASKS.md, "Continue from PR").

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

/// For tests: no gh runs; results come in through `check_done` and `search_done`, called by
/// the test.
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
    // Picked so far, in the order picked; kept across searches.
    picked: Vec<PrHit>,
    selected: usize,
    searching: bool,
    // Why the last search failed (in some repo).
    error: Option<String>,
    checks: usize,
    focus_handle: FocusHandle,
    // The check or search under way; replacing it drops a superseded one.
    _work: Task<()>,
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
            picked: Vec::new(),
            selected: 0,
            searching: false,
            error: None,
            checks: 0,
            focus_handle: cx.focus_handle(),
            _work: Task::ready(()),
        };
        view.focus_handle.focus(window);
        view.check(window, cx);
        view
    }

    pub fn state(&self) -> &PrSearchState {
        &self.state
    }

    pub fn hits(&self) -> &[PrHit] {
        &self.hits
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
        match self.picked_ix(hit) {
            Some(ix) => drop(self.picked.remove(ix)),
            None => self.picked.push(hit.clone()),
        }
        cx.notify();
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
        vec![input, list, self.render_continue(cx)]
    }

    // The PRs picked so far (also those the current search doesn't list) and Continue.
    fn render_continue(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let can = !self.picked.is_empty();
        let picked = match self.picked.as_slice() {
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
                    .tooltip(Tooltip::text(
                        "Continue: New task's form, with these PRs, asks what's left to do",
                    ))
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
                    .child(match self.picked.len() {
                        0 | 1 => "Continue".to_string(),
                        n => format!("Continue with {n}"),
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
            .child(div().flex_1().child("Continue from pull requests"))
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
            .on_action(
                cx.listener(|this, _: &text_input::Newline, _, cx| this.pick(this.selected, cx)),
            )
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(PrSearchEvent::Dismiss);
                }
            }))
            .child(header)
            .children(body)
    }
}
