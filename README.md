# Plex

Desktop app for working on coding tasks with AI agents: Claude Code and terminal panels, a live
git diff of what the agents changed, inline review comments sent back to them, tasks run by a
lead Claude across worktrees, and GitHub PRs (also stacked). Rust + [gpui](https://www.gpui.rs/),
macOS only for now.

## Install

Needs [Rust](https://rustup.rs), `git` and [Claude Code](https://claude.com/claude-code)
(`claude`). Optional: [GitHub CLI](https://cli.github.com) (`gh`, logged in) for PRs, its
`gh-stack` extension for stacked PRs, and Atlassian's `acli` for Jira tickets. Plex keeps no
credentials; panels say what's missing and how to set it up.

```sh
git clone https://github.com/marcusn90/plex.git && cd plex
make install        # release build as ~/.local/bin/plex (BIN_DIR=... for another folder)
```

Make sure that folder is on your `PATH`, and re-run `make install` after pulling.

```sh
plex                # restore the last session
plex ~/code/app     # open (or add) this folder's workspace
plex x.plex.json    # only the workspace this config describes
```

## Main features

- **Workspaces**: a group of repos with their worktrees; the sidebar lists panels per repo,
  worktree and task with agent status dots.
- **Panels** in split layouts and tabs: terminal, Claude, diff, review, file preview, notes,
  pull request, settings. ⌘P opens the command palette.
- **Review**: comment on diff lines and send the comments to the agent (⌘↩).
- **Tasks**: a lead Claude plans the work and starts agents in their own worktrees; task diff,
  review and walkthrough cover all of them. Tasks can depend on each other and run as a chain.
- **Pull requests**: create or update a PR from a worktree's branch, with a description written
  by Claude; split a branch into stacked PRs.

## Getting started

1. **Workspace**: run `plex` in a project folder, or add a workspace from the rail on the left
   (⌘⇧N). Its Workspace Agent is a Claude with every repo added: ask it what to do next and it
   proposes tasks.
2. **Repos**: add more with "Add repo…" in the workspace menu (⋮); each repo's "Open:" row opens a
   terminal, Claude, diff and more in it, and "New worktree" adds a worktree.
3. **Tasks**: in the Tasks panel, "+ New task" (or from a Jira ticket, a selection with ⇧⌘T, or
   the Workspace Agent's proposals). Start opens its lead, which proposes a plan; starting it
   launches the agents. Run does the same without stopping for review. Finish removes the
   worktrees.
4. **PRs**: open an agent's pull request panel, Generate the description, Create.
5. **Stacked PRs**: in the PR panel, "Split into stacked PRs" sorts the branch's hunks into
   layers (Logic → Tests → Docs by default, editable), builds a branch per layer, then "Create
   stacked PRs" opens and links them. A task depending on another stacks its PRs on that one's.

More: [docs/TASKS.md](docs/TASKS.md), [docs/GITHUB.md](docs/GITHUB.md),
[docs/WORKSPACE_CONFIG.md](docs/WORKSPACE_CONFIG.md) (sharing a workspace as a `.plex.json`
config).

## Development

`make up` runs a debug build, `make check` runs format check, clippy and tests. See
[CLAUDE.md](CLAUDE.md) for the code layout and rules.
