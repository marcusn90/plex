# Plex

Desktop app for working on coding tasks with AI agents: embedded terminals and Claude Code
panels, a live git diff of what the agent changed, and inline review comments you can send back
to it. Built with Rust and [gpui](https://www.gpui.rs/). macOS only for now.

- **Workspaces**: a group of repos (any folders) with their worktrees, switched from the rail
  on the left; the sidebar lists each workspace's panels per repo and worktree, with agent
  status dots.
- **Panels** in split layouts, grouped into tabs: terminal, Claude, diff (uncommitted or since
  the branch's merge-base), code review, file preview (Markdown rendered), notes, pull request,
  settings.
- **Workspace Agent**: a Claude for the whole workspace, in its own folder with every repo
  added; it can propose tasks.
- **Tasks** ([docs/TASKS.md](docs/TASKS.md)): a lead Claude plans the work and proposes agents,
  each started in its own worktree; a task diff and task review cover all of them, and finishing
  removes the worktrees. "Run" (auto mode) starts the plan's agents without stopping for review.
  New tasks come from the Tasks panel, a terminal or file selection (⇧⌘T), the Workspace
  Agent's proposals or a Jira ticket.
- **GitHub pull requests** ([docs/GITHUB.md](docs/GITHUB.md)): create a PR from a worktree's
  branch (pushing it first) or edit an open PR's title and description.

## Requirements

- Rust (stable, edition 2024): <https://rustup.rs>
- `git` on your `PATH`
- [Claude Code](https://claude.com/claude-code) (`claude`) for agent panels and tasks
- Optional: [GitHub CLI](https://cli.github.com) (`gh`, logged in) for pull requests, and
  Atlassian's CLI (`acli`, signed in) for New task from Jira. Plex keeps no credentials; the
  panels show what's missing and how to set it up.

## Build and install

```sh
make release                                    # builds target/release/plex
install target/release/plex ~/.local/bin/plex   # any folder on your PATH works
```

Make sure that folder is on your `PATH` (e.g. `export PATH="$HOME/.local/bin:$PATH"` in
`~/.zshrc`). Use `install` (or `rm` then `cp`) rather than `cp` when updating: on Apple
Silicon, copying over the existing file can get the new binary killed at launch.

Re-run both commands after pulling changes. Claude panels' hooks call the binary that started
them, so a stable installed copy keeps working while you rebuild.

## Usage

```sh
plex            # restore the last session
plex .          # same, then switch to this folder's workspace (added if it isn't open)
plex ~/code/x   # any folder, absolute or relative
plex todo.plex.json   # only the workspace this config file describes
```

The session (window, workspaces, tasks, panels, tabs with their layouts, review comments) is
saved to
`~/.plex/state.json` and restored on every launch; closed Claude panels of a task come back
in their session. Only one Plex can have it open at a time. The Workspace Agent's and tasks'
folders (briefs, plans, summaries) live in `~/.plex/workspaces/<id>/`.

### Workspace configs

A config file describes one workspace, so you can keep a setup per project or share it:

```json
{
  "version": 1,
  "id": "todo-demo",
  "name": "Todo demo",
  "repos": ["todo-server", "todo-ui"],
  "panels": [
    { "kind": "claude", "repo": "todo-server" },
    { "kind": "diff", "repo": "todo-server" },
    { "kind": "terminal", "repo": "todo-ui" }
  ],
  "layout": "main_stack"
}
```

- `id` (required): lowercase letters, digits, `-` and `_`. The workspace is saved in
  `.plex/ws-<id>/` next to the config (or in `data_dir`, a folder below the config's). Renaming
  the config keeps its data; several configs can share one `.plex/`. Plex adds a `.gitignore`
  to `.plex/` when it creates it.
- `repos` (required): folders relative to the config, `~/...` or absolute.
- `panels` and `layout` (`columns` or `main_stack`): what opens the first time; after that the
  saved state wins. Panel kinds: `terminal`, `claude`, `diff` (`mode`: `uncommitted` |
  `branch`), `review`, `notes`, `file` (`path` in its repo, `line`). `repo` defaults to the
  first one.
- `name` defaults to the file name. Unknown fields are errors. Nothing in a config runs
  commands.

In the session window, "Open config…" (rail button or palette) adds a config's workspace: it's
saved in the config's `.plex/ws-<id>/`, and the session only keeps a link to it, reopened on
the next launch. "Save as config…" in the workspace menu (⋮) writes the current workspace as a
new config (generated `id`, current panels as `panels`) and makes it that config's workspace.
Adding or removing a repo in a config workspace updates `repos` in its config (the file is
rewritten, so its formatting isn't kept); edits made to the file outside Plex come in with
"Reload config" (workspace menu or palette). A window
opened with `plex x.plex.json` shows only that workspace. How it all fits together:
[docs/WORKSPACE_CONFIG.md](docs/WORKSPACE_CONFIG.md#how-it-works).

Theme and notes stay global (`~/.plex/settings.json`, `~/.plex/notes.json`).

| Shortcut | Action |
| --- | --- |
| ⌘P | Command palette |
| ⌘⇧N / ⌘⇧W | New / close workspace |
| ⌃1…9 | Switch workspace |
| ⌘B | Toggle sidebar |
| ⌘⌥T | New tab |
| ⌘⇧] / ⌘⇧[ | Next / previous tab |
| ⌘T | New terminal |
| ⌘⇧C | New Claude panel |
| ⌘⇧G | New diff panel |
| ⌘⇧R | New review panel |
| ⌘O | Find file (preview) |
| ⌘, | Settings |
| ⌘⇧T | New task from the selection (terminal, file preview) |
| ⌘↩ | Send selection / review to the agent |
| ⌘1…9 | Focus panel |
| ⌘W / ⌘⇧H | Close / hide panel |
| ⌘⌥= / ⌘⌥- | Widen / narrow panel |
| ⌘= / ⌘- / ⌘0 | Zoom in / out / reset |

## Development

- `make up` — run a debug build
- `make test` — run all tests
- `make check` — format check, clippy and tests; must pass before finishing a change

See `CLAUDE.md` for the code layout and rules, `docs/CHANGELOG.md` for changes and
`docs/BACKLOG.md` for ideas and known issues.
