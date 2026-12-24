//! A PR's title and description boxes, Generate writing the description with Claude Code, and
//! Update setting them on GitHub: shared by the PR panel and the canvas' PR nodes.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, IntoElement, ParentElement, Render,
    SharedString, Styled, Window, div, prelude::*, rgb,
};

use crate::github::{self, PullRequest};
use crate::icon::{Icon, icon};
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

/// A PR's title, description and Generate's instructions, as typed.
pub struct PrForm {
    pub title: Entity<TextInput>,
    pub body: Entity<TextInput>,
    // The user's own instructions for Generate, added to its prompt; kept for regenerating.
    pub instructions: Entity<TextInput>,
}

impl PrForm {
    /// The PR panel's: a tall description box.
    pub fn new(cx: &mut App) -> Self {
        Self::with_lines((20, 8), 4, cx)
    }

    /// A description box `body` lines tall at most and at least, and an instructions box up to
    /// `instructions` lines.
    pub fn with_lines(body: (usize, usize), instructions: usize, cx: &mut App) -> Self {
        Self {
            title: cx.new(|cx| TextInput::new(false, "Title", cx)),
            body: cx.new(|cx| {
                TextInput::new(true, "What it changes and why…", cx)
                    .wrapped(body.0)
                    .min_lines(body.1)
            }),
            instructions: cx.new(|cx| {
                TextInput::new(true, "Extra instructions for Generate (optional)", cx)
                    .wrapped(instructions)
            }),
        }
    }

    pub fn set_text(&self, title: &str, body: &str, cx: &mut App) {
        self.title.update(cx, |input, cx| input.set_text(title, cx));
        self.body.update(cx, |input, cx| input.set_text(body, cx));
    }
}

/// Generate's job: Claude Code describing `head`'s changes since `base` (on `remote`, else the
/// local one) in the repo in `dir`, from its PR template if any, the PR's `title` and the user's
/// `instructions`. Blocking (git, then the model).
pub fn describe(
    claude: &Path,
    dir: &Path,
    (remote, base, head): (&str, &str, &str),
    title: &str,
    instructions: &str,
) -> Result<String, String> {
    let changes = github::branch_changes(dir, remote, base, head)?;
    let template = github::pr_template(dir);
    let prompt = github::describe_prompt(title, template.as_deref(), &changes, instructions);
    github::generate_description(claude, dir, &prompt)
}

/// A bordered box around `input` (a text box, or a description's preview), as `name`.
pub fn boxed(name: String, input: AnyElement, theme: &Theme) -> AnyElement {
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

/// The PR's title and description were set on GitHub: look it up again.
pub struct Edited;

/// An open PR's title and description to edit on a canvas PR node, with Generate and Update.
pub struct PrEdit {
    form: PrForm,
    // Where git and `gh` run: its worktree, else its repo's folder.
    dir: PathBuf,
    gh: PathBuf,
    claude: PathBuf,
    // Its `owner/name`, number, the branch it merges into and its own.
    repo: String,
    number: u64,
    base: String,
    head: String,
    // Selectors start with it: `<prefix>-title`, …
    prefix: String,
    // Updating or generating; buttons wait.
    busy: bool,
    generating: bool,
    error: Option<String>,
}

impl EventEmitter<Edited> for PrEdit {}

impl PrEdit {
    /// `pr`'s form, of branch `head` in `dir`, filled with its title and description.
    pub fn new(
        pr: &PullRequest,
        (dir, head): (PathBuf, String),
        (gh, claude): (PathBuf, PathBuf),
        prefix: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let form = PrForm::with_lines((4, 4), 2, cx);
        form.set_text(&pr.title, &pr.body, cx);
        Self {
            form,
            dir,
            gh,
            claude,
            repo: pr_repo(&pr.url).unwrap_or_default(),
            number: pr.number,
            base: pr.base_ref_name.clone(),
            head,
            prefix,
            busy: false,
            generating: false,
            error: None,
        }
    }

    pub fn form(&self) -> &PrForm {
        &self.form
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Sets the PR's title and description on GitHub to what's typed.
    pub fn update(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let title = self.form.title.read(cx).text().trim().to_string();
        if title.is_empty() {
            self.error = Some("A pull request needs a title.".into());
            cx.notify();
            return;
        }
        if self.repo.is_empty() {
            self.error = Some("Couldn't tell the PR's repo on GitHub from its link.".into());
            cx.notify();
            return;
        }
        let body = self.form.body.read(cx).text().to_string();
        self.busy = true;
        self.error = None;
        cx.notify();
        let (gh, dir, repo, number) = (
            self.gh.clone(),
            self.dir.clone(),
            self.repo.clone(),
            self.number,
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
                    Ok(()) => cx.emit(Edited),
                    Err(err) => {
                        this.error = Some(format!("Updating the pull request failed: {err}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Has Claude Code write the description into its box (`describe`), replacing its text.
    pub fn generate(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let title = self.form.title.read(cx).text().to_string();
        let instructions = self.form.instructions.read(cx).text().to_string();
        self.busy = true;
        self.generating = true;
        self.error = None;
        cx.notify();
        let (claude, dir) = (self.claude.clone(), self.dir.clone());
        let (base, head) = (self.base.clone(), self.head.clone());
        let job = cx.background_spawn(async move {
            // Its GitHub remote's base branch, as the PR panel's; the local one without one.
            let remote = github::remote_in(&dir).map_or("origin".into(), |(remote, _)| remote);
            describe(
                &claude,
                &dir,
                (&remote, &base, &head),
                &title,
                &instructions,
            )
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |this, cx| {
                this.busy = false;
                this.generating = false;
                match result {
                    Ok(body) => (this.form.body).update(cx, |input, cx| input.set_text(&body, cx)),
                    Err(err) => {
                        this.error = Some(format!("Generating the description failed: {err}"))
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A small button `name` with `which` and `label`, waiting while busy.
    fn button(
        &self,
        name: &str,
        (which, label, tooltip): (Icon, &'static str, &'static str),
        run: fn(&mut Self, &mut Context<Self>),
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let selector = format!("{}-{name}", self.prefix);
        div()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex()
            .flex_none()
            .items_center()
            .gap_1()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .text_xs()
            .bg(rgb(if self.busy {
                theme.border
            } else {
                theme.button
            }))
            .text_color(rgb(if self.busy {
                theme.text_muted
            } else {
                theme.text
            }))
            .tooltip(Tooltip::text(tooltip))
            .when(!self.busy, |this| {
                this.cursor_pointer()
                    .hover(|style| style.bg(rgb(theme.button_hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        // Not also the node's press.
                        cx.stop_propagation();
                        run(this, cx)
                    }))
            })
            .child(icon(which))
            .child(label)
            .into_any_element()
    }
}

impl Render for PrEdit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx);
        let generate = match self.generating {
            true => (
                Icon::Generate,
                "Generating…",
                "Claude Code is writing the description",
            ),
            false => (
                Icon::Generate,
                "Generate",
                "Have Claude Code describe the branch's changes (from the repo's PR template, if \
                any, and these instructions), replacing the description",
            ),
        };
        let update = match self.busy && !self.generating {
            true => (
                Icon::GitPullRequest,
                "Updating…",
                "Updating the pull request",
            ),
            false => (
                Icon::GitPullRequest,
                "Update",
                "Set the pull request's title and description on GitHub to these",
            ),
        };
        let prefix = &self.prefix;
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(boxed(
                format!("{prefix}-title"),
                self.form.title.clone().into_any_element(),
                &theme,
            ))
            .child(boxed(
                format!("{prefix}-body"),
                self.form.body.clone().into_any_element(),
                &theme,
            ))
            .child(boxed(
                format!("{prefix}-instructions"),
                self.form.instructions.clone().into_any_element(),
                &theme,
            ))
            .children(self.error.clone().map(|error| {
                let selector = format!("{prefix}-error");
                div()
                    .debug_selector(move || selector)
                    .text_xs()
                    .line_clamp(2)
                    .text_color(rgb(theme.error))
                    .child(error)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_1()
                    .child(self.button("generate", generate, Self::generate, &theme, cx))
                    .child(self.button("update", update, Self::update, &theme, cx)),
            )
    }
}

/// The `owner/name` of a PR from its link (`https://github.com/<owner>/<name>/pull/<n>`).
pub fn pr_repo(url: &str) -> Option<String> {
    let (repo, _) = url.split_once("/pull/")?;
    github::github_repo(repo)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prs_repo_is_read_from_its_link() {
        assert_eq!(
            pr_repo("https://github.com/me/plex/pull/7").as_deref(),
            Some("me/plex")
        );
        assert_eq!(pr_repo("https://example.com/me/plex/pull/7"), None);
        assert_eq!(pr_repo(""), None);
    }
}
