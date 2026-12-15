//! "New task from Jira" popup of the Tasks panel: checks acli is installed and signed in
//! (guiding the user through setup if not), then searches tickets as you type; picking one
//! emits it for New task's form.

use std::path::PathBuf;
use std::time::Duration;

use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, Focusable, Global,
    KeyDownEvent, MouseButton, Render, SharedString, Task, Window, div, prelude::*, rgb,
};

use crate::FONT_FAMILY;
use crate::icon::{Icon, icon, icon_button};
use crate::jira::{self, Hit, Issue, Problem};
use crate::text_input::{self, Changed, TextInput};
use crate::theme::Theme;
use crate::tooltip::Tooltip;

const DEBOUNCE: Duration = Duration::from_millis(300);

const INSTALL: [&str; 2] = ["brew tap atlassian/homebrew-acli", "brew install acli"];
const SIGN_IN_WEB: &str = "acli jira auth login --web";
const SIGN_IN_TOKEN: &str =
    "acli jira auth login --site <site>.atlassian.net --email <email> --token < token.txt";

// acli found signed in once, for the app's lifetime; and whether tests fake it.
#[derive(Default)]
struct JiraCli {
    ready: Option<PathBuf>,
    fake: bool,
}

impl Global for JiraCli {}

/// For tests: popups run no acli; results come in through `check_done`, `search_done` and
/// `issue_done`, called by the test.
pub fn fake_acli(cx: &mut App) {
    cx.default_global::<JiraCli>().fake = true;
}

pub enum JiraEvent {
    Picked(Issue),
    Dismiss,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JiraState {
    Checking,
    // acli can't be used yet: install / sign-in steps, or what went wrong.
    Setup(Problem),
    Search,
}

pub struct JiraSearch {
    state: JiraState,
    // acli, once checked.
    acli: Option<PathBuf>,
    input: Entity<TextInput>,
    // The query searched last (trimmed); only its results are shown.
    query: String,
    hits: Vec<Hit>,
    selected: usize,
    searching: bool,
    // Key of the ticket being read for New task.
    fetching: Option<String>,
    // Why the last search or read failed.
    error: Option<String>,
    // Times the setup was checked.
    checks: usize,
    focus_handle: FocusHandle,
    // The check, search or read under way; replacing it drops a superseded one.
    _work: Task<()>,
}

impl EventEmitter<JiraEvent> for JiraSearch {}

impl JiraSearch {
    /// Shows the search at once if acli was found signed in before, else checks it.
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(false, "Search Jira: a key or words…", cx));
        cx.subscribe_in(&input, window, |this, _, _: &Changed, window, cx| {
            this.query_changed(window, cx)
        })
        .detach();
        let ready = cx.try_global::<JiraCli>().and_then(|cli| cli.ready.clone());
        let mut view = Self {
            state: JiraState::Checking,
            acli: None,
            input,
            query: String::new(),
            hits: Vec::new(),
            selected: 0,
            searching: false,
            fetching: None,
            error: None,
            checks: 0,
            focus_handle: cx.focus_handle(),
            _work: Task::ready(()),
        };
        view.focus_handle.focus(window);
        match ready {
            Some(acli) => view.check_done(Ok(acli), window, cx),
            None => view.check(window, cx),
        }
        view
    }

    pub fn state(&self) -> &JiraState {
        &self.state
    }

    pub fn hits(&self) -> &[Hit] {
        &self.hits
    }

    pub fn checks(&self) -> usize {
        self.checks
    }

    /// The query whose results are awaited or shown.
    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn fetching(&self) -> Option<&str> {
        self.fetching.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    fn fake(cx: &App) -> bool {
        cx.try_global::<JiraCli>().is_some_and(|cli| cli.fake)
    }

    /// Looks for acli and asks whether it's signed in, in the background.
    pub fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.checks += 1;
        self.state = JiraState::Checking;
        self.error = None;
        cx.notify();
        if Self::fake(cx) {
            return;
        }
        let check = cx.background_spawn(async { jira::check(jira::find_acli()) });
        self._work = cx.spawn_in(window, async move |this, cx| {
            let result = check.await;
            let _ = this.update_in(cx, |this, window, cx| this.check_done(result, window, cx));
        });
    }

    /// The setup check's result: the search, or what's missing.
    pub fn check_done(
        &mut self,
        result: Result<PathBuf, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(acli) => {
                cx.default_global::<JiraCli>().ready = Some(acli.clone());
                self.acli = Some(acli);
                self.state = JiraState::Search;
                self.input.focus_handle(cx).focus(window);
                self.query.clear();
                self.query_changed(window, cx);
            }
            Err(problem) => self.show_problem(problem, window, cx),
        }
        cx.notify();
    }

    // Setup steps for acli missing or signed out (also found while searching), else an error
    // line in the search.
    fn show_problem(&mut self, problem: Problem, window: &mut Window, cx: &mut Context<Self>) {
        match (&self.state, problem) {
            (JiraState::Search, Problem::Failed(error)) => self.error = Some(error),
            (_, problem) => {
                // Checked again on the next try.
                cx.default_global::<JiraCli>().ready = None;
                self.state = JiraState::Setup(problem);
                self.focus_handle.focus(window);
            }
        }
        self.searching = false;
        self.fetching = None;
        cx.notify();
    }

    // Searches the box's text after a pause in typing; an empty box shows nothing.
    fn query_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.input.read(cx).text().trim().to_string();
        if query == self.query && (self.searching || !self.hits.is_empty()) {
            return;
        }
        self.query = query.clone();
        self.error = None;
        self.fetching = None;
        self._work = Task::ready(());
        cx.notify();
        if query.is_empty() {
            self.hits.clear();
            self.searching = false;
            return;
        }
        self.searching = true;
        let Some(acli) = self.acli.clone().filter(|_| !Self::fake(cx)) else {
            return;
        };
        self._work = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(DEBOUNCE).await;
            let search = query.clone();
            let result = cx
                .background_spawn(async move { jira::search(&acli, &search) })
                .await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.search_done(&query, result, window, cx)
            });
        });
    }

    /// Results of searching `query`; dropped unless it's still the latest query.
    pub fn search_done(
        &mut self,
        query: &str,
        result: Result<Vec<Hit>, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if query != self.query || self.state != JiraState::Search {
            return;
        }
        self.searching = false;
        match result {
            Ok(hits) => {
                self.hits = hits;
                self.selected = 0;
            }
            Err(problem) => {
                self.hits.clear();
                self.show_problem(problem, window, cx);
            }
        }
        cx.notify();
    }

    /// Reads ticket `row` of the results, for New task.
    pub fn pick(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.hits.get(row).map(|hit| hit.key.clone()) else {
            return;
        };
        self.selected = row;
        self.fetching = Some(key.clone());
        self.error = None;
        cx.notify();
        let Some(acli) = self.acli.clone().filter(|_| !Self::fake(cx)) else {
            return;
        };
        let read = cx.background_spawn(async move { jira::view(&acli, &key) });
        self._work = cx.spawn_in(window, async move |this, cx| {
            let result = read.await;
            let _ = this.update_in(cx, |this, window, cx| this.issue_done(result, window, cx));
        });
    }

    /// The picked ticket, read: emitted for New task's form.
    pub fn issue_done(
        &mut self,
        result: Result<Issue, Problem>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.fetching.take().is_none() {
            return;
        }
        match result {
            Ok(issue) => cx.emit(JiraEvent::Picked(issue)),
            Err(problem) => self.show_problem(problem, window, cx),
        }
        cx.notify();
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

    fn render_setup(&self, problem: &Problem, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let about = "Plex searches Jira through Atlassian's CLI, acli, which you install and \
            sign in to; Plex stores no credentials.";
        let mut rows = Vec::new();
        match problem {
            Problem::NotInstalled => {
                rows.push(Self::message("jira-setup-install", about, theme.text));
                rows.push(Self::message(
                    "jira-install-steps",
                    "acli wasn't found. Install it with Homebrew, in a terminal:",
                    theme.text_muted,
                ));
                rows.push(self.command("jira-copy-tap", INSTALL[0], cx));
                rows.push(self.command("jira-copy-install", INSTALL[1], cx));
                rows.push(
                    div()
                        .id("jira-install-docs")
                        .debug_selector(|| "jira-install-docs".into())
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .text_color(rgb(theme.markdown_link))
                        .hover(|style| style.underline())
                        .tooltip(Tooltip::text("Atlassian's install guide, in your browser"))
                        .on_click(|_, _, cx| cx.open_url(jira::INSTALL_DOCS))
                        .child(icon(Icon::ExternalLink).text_color(rgb(theme.markdown_link)))
                        .child("Other ways to install it")
                        .into_any_element(),
                );
            }
            Problem::NotSignedIn => {
                rows.push(Self::message("jira-setup-sign-in", about, theme.text));
                rows.push(Self::message(
                    "jira-sign-in-steps",
                    "acli isn't signed in to Jira. Sign in in a terminal (a Plex terminal \
                    works); acli keeps the credentials, not Plex. In your browser:",
                    theme.text_muted,
                ));
                rows.push(self.command("jira-copy-web", SIGN_IN_WEB, cx));
                rows.push(Self::message(
                    "jira-token-steps",
                    "Or with an API token saved in token.txt:",
                    theme.text_muted,
                ));
                rows.push(self.command("jira-copy-token", SIGN_IN_TOKEN, cx));
            }
            Problem::Failed(error) => {
                let text = format!("acli failed: {error}");
                rows.push(Self::message("jira-check-failed", text, theme.error));
            }
        }
        rows.push(
            div()
                .flex()
                .px_2()
                .py_1()
                .child(
                    div()
                        .id("jira-check-again")
                        .debug_selector(|| "jira-check-again".into())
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

    fn render_row(&self, row: usize, hit: &Hit, cx: &mut Context<Self>) -> AnyElement {
        let theme = Theme::get(cx);
        let selected = row == self.selected;
        div()
            .id(("jira-row", row))
            .debug_selector(move || format!("jira-row-{row}"))
            .flex()
            .items_center()
            .gap_2()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .cursor_pointer()
            .whitespace_nowrap()
            .when(selected, |this| this.bg(rgb(theme.button)))
            .when(!selected, |this| {
                this.hover(|style| style.bg(rgb(theme.border)))
            })
            .on_click(cx.listener(move |this, _, window, cx| this.pick(row, window, cx)))
            .child(
                div()
                    .flex_none()
                    .text_color(rgb(theme.text_bright))
                    .child(hit.key.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(hit.summary.clone()),
            )
            .child(
                div()
                    .flex_none()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .child(hit.status.clone()),
            )
            .into_any_element()
    }

    fn render_search(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = Theme::get(cx);
        let input = div()
            .debug_selector(|| "jira-input".into())
            .px_2()
            .py_1()
            .border_b_1()
            .border_color(rgb(theme.border))
            .child(self.input.clone())
            .into_any_element();
        let status = if let Some(error) = &self.error {
            Some(Self::message("jira-error", error.clone(), theme.error))
        } else if let Some(key) = &self.fetching {
            Some(Self::message(
                "jira-fetching",
                format!("Opening {key}…"),
                theme.text_muted,
            ))
        } else if self.searching && self.hits.is_empty() {
            Some(Self::message(
                "jira-searching",
                "Searching…",
                theme.text_muted,
            ))
        } else if !self.query.is_empty() && self.hits.is_empty() {
            Some(Self::message(
                "jira-no-results",
                "No matching tickets",
                theme.text_muted,
            ))
        } else {
            None
        };
        let rows = (self.hits.iter().enumerate()).map(|(row, hit)| self.render_row(row, hit, cx));
        let list = div()
            .id("jira-rows")
            .max_h(gpui::rems(20.))
            .overflow_y_scroll()
            .p_1()
            .children(status)
            .children(rows)
            .into_any_element();
        vec![input, list]
    }
}

impl Focusable for JiraSearch {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for JiraSearch {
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
            .child(icon(Icon::Ticket).text_color(rgb(theme.text_muted)))
            .child(div().flex_1().child("New task from Jira"))
            .child(
                icon_button("jira-close", Icon::Close, theme.text_muted, &theme)
                    .debug_selector(|| "jira-close".into())
                    .tooltip(Tooltip::text("Close (esc)"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(JiraEvent::Dismiss))),
            );
        let body = match self.state.clone() {
            JiraState::Checking => vec![Self::message(
                "jira-checking",
                "Checking Jira CLI…",
                theme.text_muted,
            )],
            JiraState::Setup(problem) => {
                let mut rows = self.render_setup(&problem, cx);
                rows.insert(0, div().h_1().into_any_element());
                rows
            }
            JiraState::Search => self.render_search(cx),
        };
        div()
            .debug_selector(|| "jira-search".into())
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
            .shadow_lg()
            // Ahead of the box's own handling: up/down would move its cursor, not the selection.
            .capture_action(cx.listener(|this, _: &text_input::Up, _, cx| {
                cx.stop_propagation();
                this.move_selection(-1, cx);
            }))
            .capture_action(cx.listener(|this, _: &text_input::Down, _, cx| {
                cx.stop_propagation();
                this.move_selection(1, cx);
            }))
            // A single-line box passes enter on.
            .on_action(cx.listener(|this, _: &text_input::Newline, window, cx| {
                this.pick(this.selected, window, cx)
            }))
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    cx.emit(JiraEvent::Dismiss);
                }
            }))
            // Clicks inside don't reach the list below.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .children(body)
    }
}
