//! Adding and removing worktrees: the sidebar's "New worktree" box and the removal confirm
//! (from the sidebar or the palette); the git work runs in the background.

use std::path::{Path, PathBuf};

use gpui::{
    AnyElement, ClipboardItem, Context, Div, Focusable, Stateful, Window, div, prelude::*, rems,
    rgb,
};

use super::Workspace;
use crate::git;
use crate::icon::{Icon, icon, icon_button};
use crate::paths::shell_word;
use crate::status::Level;
use crate::text_input::TextInput;
use crate::theme::Theme;
use crate::tooltip::Tooltip;

/// The confirm for removing a worktree.
pub(super) struct Removal {
    worktree: git::Worktree,
    // What removing it would lose; `None` while still checking.
    loss: Option<Result<git::WorktreeLoss, String>>,
    // Command whose copy button was just clicked, shown as a check.
    copied: Option<usize>,
    // The git commands to do it by hand are shown; hidden by default.
    show_commands: bool,
}

impl Workspace {
    pub fn removal_shown(&self) -> bool {
        self.removal.is_some()
    }

    pub fn removal_commands_shown(&self) -> bool {
        self.removal
            .as_ref()
            .is_some_and(|removal| removal.show_commands)
    }

    pub fn new_worktree_open(&self) -> bool {
        self.new_worktree.is_some()
    }

    /// Shows the confirm for removing `worktree`, and checks in the background what removing
    /// it would lose.
    pub fn start_removal(&mut self, worktree: git::Worktree, cx: &mut Context<Self>) {
        if !self.removable(&worktree) {
            return;
        }
        let check = {
            let worktree = worktree.clone();
            cx.background_spawn(async move { git::worktree_loss(&worktree) })
        };
        let path = worktree.path.clone();
        cx.spawn(async move |this, cx| {
            let loss = check.await;
            let _ = this.update(cx, |this, cx| {
                // Only if the confirm is still showing this worktree.
                if let Some(removal) = &mut this.removal
                    && removal.worktree.path == path
                {
                    removal.loss = Some(loss);
                    cx.notify();
                }
            });
        })
        .detach();
        self.removal = Some(Removal {
            worktree,
            loss: None,
            copied: None,
            show_commands: false,
        });
        cx.notify();
    }

    pub fn cancel_removal(&mut self, cx: &mut Context<Self>) {
        self.removal = None;
        cx.notify();
    }

    /// Removes the worktree the confirm shows, in the background, and closes the panels open
    /// in it.
    pub fn remove_worktree(
        &mut self,
        delete_branch: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(Removal { worktree, .. }) = self.removal.take() else {
            return;
        };
        cx.notify();
        let Some(root) = self
            .repo_with(&worktree)
            .map(|repo| repo.root().to_path_buf())
        else {
            return;
        };
        let removed = {
            let worktree = worktree.clone();
            let root = root.clone();
            cx.background_spawn(
                async move { git::remove_worktree(&root, &worktree, delete_branch) },
            )
        };
        cx.spawn_in(window, async move |this, cx| {
            let removed = removed.await;
            let _ = this.update_in(cx, |this, window, cx| {
                if let Err(err) = removed {
                    this.report(
                        Level::Error,
                        format!("Failed to remove worktree: {err}"),
                        cx,
                    );
                }
                // Also after a failure, the folder may be gone (e.g. only the branch failed).
                if !worktree.path.exists() {
                    for id in this.panels_in(&worktree.path) {
                        this.close_panel(id, window, cx);
                    }
                    // Its agent's node shows a worktree that's gone.
                    let item = crate::canvas::Item::Agent {
                        worktree: worktree.path.clone(),
                    };
                    if this.canvas().contains(&item) {
                        this.canvas_remove(&item, window, cx);
                    }
                }
                this.load_worktrees(root, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// The commands removing the confirm's worktree (and its branch), for the user to run
    /// themselves; the same args the app runs. Empty when a path can't be typed as shell input.
    fn removal_commands(&self, worktree: &git::Worktree) -> Vec<String> {
        let main = self
            .repo_with(worktree)
            .and_then(|repo| repo.worktrees().first());
        let Some(main) = main else {
            return Vec::new();
        };
        let mut commands = vec![git::remove_worktree_args(worktree)];
        commands.extend(
            worktree
                .branch
                .as_deref()
                .map(|branch| Some(git::delete_branch_args(branch))),
        );
        let main = main.path.to_str().unwrap_or_default();
        commands
            .into_iter()
            .map(|args| {
                let words = ["git", "-C", main]
                    .into_iter()
                    .map(String::from)
                    .chain(args?)
                    .map(|word| shell_word(&word))
                    .collect::<Option<Vec<_>>>()?;
                Some(words.join(" "))
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    }

    /// Shows the sidebar's branch name box for a worktree of the repo at `repo`, focused.
    pub fn start_new_worktree(
        &mut self,
        repo: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let input = cx.new(|cx| TextInput::new(false, "Branch name", cx));
        input.focus_handle(cx).focus(window);
        self.new_worktree = Some((repo, input));
        cx.notify();
    }

    /// Creates a worktree on the branch typed in the box, in the background; it then shows up
    /// in the sidebar. Errors go to the status bar and keep the box for a fix.
    fn create_worktree(&mut self, cx: &mut Context<Self>) {
        let Some((root, input)) = &self.new_worktree else {
            return;
        };
        let branch = input.read(cx).text().trim().to_string();
        if branch.is_empty() {
            return;
        }
        let root = root.clone();
        let added = cx.background_spawn({
            let root = root.clone();
            async move { git::add_worktree(&root, &branch) }
        });
        cx.spawn(async move |this, cx| {
            let added = added.await;
            let _ = this.update(cx, |this, cx| match added {
                Ok(_) => {
                    this.new_worktree = None;
                    this.load_worktrees(root, cx);
                    cx.notify();
                }
                Err(err) => this.report(
                    Level::Error,
                    format!("Failed to create worktree: {err}"),
                    cx,
                ),
            });
        })
        .detach();
    }

    /// The sidebar's branch name box for a new worktree of the repo at `repo`, while it's open.
    pub fn render_new_worktree_input(
        &self,
        repo: &Path,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let theme = Theme::get(cx);
        let input = match &self.new_worktree {
            Some((root, input)) if root == repo => input.clone(),
            _ => return None,
        };
        Some(
            div()
                .id("new-worktree-input")
                .debug_selector(|| "new-worktree-input".into())
                .flex()
                .items_center()
                .h(rems(1.5))
                .mx_1()
                .my_0p5()
                .px_1()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.button))
                .child(div().flex_1().min_w_0().child(input))
                // The box's enter goes on to here (a single-line box doesn't use it).
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                    match event.keystroke.key.as_str() {
                        "enter" => this.create_worktree(cx),
                        "escape" => {
                            this.new_worktree = None;
                            cx.notify();
                        }
                        _ => return,
                    }
                    cx.stop_propagation();
                }))
                .into_any_element(),
        )
    }

    /// The removal confirm while it's shown; `Workspaces` draws it as a popup.
    pub fn render_removal_popup(&self, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let removal = self.removal.as_ref()?;
        Some(self.render_removal(removal, cx))
    }

    /// The confirm for removing a worktree: what would be lost, the commands to do
    /// it by hand with copy buttons, and the remove / cancel buttons.
    fn render_removal(&self, removal: &Removal, cx: &mut Context<Self>) -> Stateful<Div> {
        let theme = Theme::get(cx);
        let worktree = &removal.worktree;
        let lines = match &removal.loss {
            None => vec!["Checking for changes…".to_string()],
            Some(loss) => removal_warning(worktree, loss, self.panels_in(&worktree.path).len()),
        };
        // Built before the button listeners below, which hold on to `cx`.
        let command_rows: Vec<_> = if removal.show_commands {
            let commands = self.removal_commands(worktree).into_iter().enumerate();
            commands
                .map(|(ix, command)| Self::render_command(removal, ix, command, cx))
                .collect()
        } else {
            Vec::new()
        };
        let checked = removal.loss.is_some();
        let button = |id: &'static str, label: &'static str, danger: bool| {
            div()
                .id(id)
                .debug_selector(move || id.into())
                .px_2()
                .py_0p5()
                .rounded_sm()
                .border_1()
                .border_color(rgb(theme.border))
                .when(danger, |this| this.bg(rgb(theme.danger)))
                .when(danger && !checked, |this| {
                    this.text_color(rgb(theme.text_muted))
                })
                .when(!danger || checked, |this| {
                    this.cursor_pointer().hover(|style| {
                        style.bg(rgb(if danger {
                            theme.danger_hover
                        } else {
                            theme.button
                        }))
                    })
                })
                .child(label)
        };
        let remove = |delete_branch: bool| {
            cx.listener(move |this: &mut Self, _: &gpui::ClickEvent, window, cx| {
                // Not before knowing what would be lost.
                if this.removal.as_ref().is_some_and(|r| r.loss.is_some()) {
                    this.remove_worktree(delete_branch, window, cx);
                }
            })
        };
        div()
            .id("remove-worktree-confirm")
            .debug_selector(|| "remove-worktree-confirm".into())
            // Wide enough for the text to wrap into a few lines.
            .w(rems(22.5))
            .p_3()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.border))
            .bg(rgb(theme.header))
            .text_sm()
            .child(format!(
                "Remove worktree \u{201c}{}\u{201d}?",
                worktree.name()
            ))
            .children(
                lines
                    .into_iter()
                    .map(|line| div().text_color(rgb(theme.text_muted)).child(line)),
            )
            .child(
                div()
                    .id("remove-worktree-show-commands")
                    .debug_selector(|| "remove-worktree-show-commands".into())
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(theme.text_muted))
                    .cursor_pointer()
                    .hover(|style| style.text_color(rgb(theme.text)))
                    .child(icon(if removal.show_commands {
                        Icon::ChevronDown
                    } else {
                        Icon::ChevronRight
                    }))
                    .child(if removal.show_commands {
                        "Hide commands"
                    } else {
                        "Show commands"
                    })
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(removal) = &mut this.removal {
                            removal.show_commands = !removal.show_commands;
                        }
                        cx.notify();
                    })),
            )
            .when(removal.show_commands, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        // Small: long paths, there to be copied rather than read.
                        .text_size(rems(0.625))
                        .children(command_rows),
                )
            })
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(button("remove-worktree-remove", "Remove", true).on_click(remove(false)))
                    .when(worktree.branch.is_some(), |this| {
                        this.child(
                            button("remove-worktree-remove-branch", "Remove + branch", true)
                                .on_click(remove(true)),
                        )
                    })
                    .child(
                        button("remove-worktree-cancel", "Cancel", false)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel_removal(cx))),
                    ),
            )
    }

    /// One command of the removal confirm, with its copy button.
    fn render_command(
        removal: &Removal,
        ix: usize,
        command: String,
        cx: &mut Context<Self>,
    ) -> Div {
        let theme = Theme::get(cx);
        let copied = removal.copied == Some(ix);
        div()
            .flex()
            .items_start()
            .gap_1()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(theme.background))
                    .text_color(rgb(theme.text))
                    .child(command.clone()),
            )
            .child(
                icon_button(
                    ("remove-worktree-copy", ix),
                    if copied { Icon::Check } else { Icon::Copy },
                    theme.text_muted,
                    &theme,
                )
                .debug_selector(move || format!("remove-worktree-copy-{ix}"))
                .tooltip(Tooltip::text(if copied {
                    "Copied"
                } else {
                    "Copy command"
                }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(command.clone()));
                    if let Some(removal) = &mut this.removal {
                        removal.copied = Some(ix);
                    }
                    cx.notify();
                })),
            )
    }
}

/// The remove-worktree confirm's text: what would be lost, and what else happens.
fn removal_warning(
    worktree: &git::Worktree,
    loss: &Result<git::WorktreeLoss, String>,
    panels: usize,
) -> Vec<String> {
    let plural = |n: usize, one: &str, many: &str| {
        if n == 1 {
            format!("1 {one}")
        } else {
            format!("{n} {many}")
        }
    };
    let mut lines = Vec::new();
    match loss {
        Err(err) => lines.push(format!("Couldn't check it for changes: {err}")),
        Ok(loss) => {
            if loss.changes > 0 {
                let changes = plural(loss.changes, "uncommitted change", "uncommitted changes");
                lines.push(format!("{changes} will be lost."));
            }
            if loss.unique_commits > 0 {
                let commits = plural(loss.unique_commits, "commit isn't", "commits aren't");
                lines.push(format!(
                    "{commits} on any other branch or remote (not pushed); removing the branch \
                     too loses them."
                ));
            }
            if loss.changes == 0 && loss.unique_commits == 0 {
                lines.push("No uncommitted changes or unpushed commits.".to_string());
            }
        }
    }
    if worktree.locked {
        lines.push("It's locked, maybe by a running Claude Code agent.".to_string());
    }
    if panels > 0 {
        let panels = plural(panels, "panel", "panels");
        lines.push(format!("{panels} open in it will be closed."));
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn removal_warning_says_what_is_lost() {
        let worktree = git::Worktree {
            path: PathBuf::from("/repo/.claude/worktrees/feat"),
            branch: Some("feat".into()),
            locked: true,
            subagent: None,
        };
        let loss = Ok(git::WorktreeLoss {
            changes: 3,
            unique_commits: 1,
        });
        assert_eq!(
            removal_warning(&worktree, &loss, 2),
            [
                "3 uncommitted changes will be lost.",
                "1 commit isn't on any other branch or remote (not pushed); removing the branch \
                 too loses them.",
                "It's locked, maybe by a running Claude Code agent.",
                "2 panels open in it will be closed.",
            ]
        );
        let clean = git::Worktree {
            locked: false,
            ..worktree
        };
        assert_eq!(
            removal_warning(&clean, &Ok(git::WorktreeLoss::default()), 0),
            ["No uncommitted changes or unpushed commits."]
        );
    }
}
