# Plex

Desktop app for working on coding tasks with an AI agent: embedded terminals and Claude Code
panels, a live git diff of what the agent changed, and inline review comments you can send back
to it. Built with Rust and [gpui](https://www.gpui.rs/). macOS only for now.

## Requirements

- Rust (stable, edition 2024): <https://rustup.rs>
- `git` on your `PATH`
- [Claude Code](https://claude.com/claude-code) (`claude`) for agent panels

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

The session (window, workspaces, panels, layout, review comments) is saved to
`~/.plex/state.json` and restored on every launch. Only one Plex can have it open at a time.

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
| ⌘T | New terminal |
| ⌘⇧C | New Claude panel |
| ⌘⇧G | New diff panel |
| ⌘⇧R | New review panel |
| ⌘1…9 | Focus panel |
| ⌘W | Close panel |
| ⌘⌥= / ⌘⌥- | Widen / narrow panel |
| ⌘= / ⌘- / ⌘0 | Zoom in / out / reset |

## Development

- `make up` — run a debug build
- `make test` — run all tests
- `make check` — format check, clippy and tests; must pass before finishing a change

See `CLAUDE.md` for the code layout and rules, `docs/CHANGELOG.md` for changes and
`docs/BACKLOG.md` for ideas and known issues.
