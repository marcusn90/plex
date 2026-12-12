# Workspace config files — design

Status: **proposal, awaiting approval**. No code yet. Line numbers are as of 2026-12-12.

## Goal

`plex ~/setups/todo-demo.plex.json` opens exactly the workspace that file describes — not
every workspace ever opened. A config can be shared (checked into a repo, sent to someone) or
kept per project.

Decided by the user:

1. **Config and state are separate.** The user writes the config; Plex only reads it. Plex saves
   the session (layout, panels, window, Claude session ids, review comments) to a separate
   state file that the config points at.
2. **One config file = one workspace** (a group of repos).
3. Design first; implementation after approval.

## Today

- Everything lives in one file, `~/Library/Application Support/plex/state.json`
  (`state::default_path`, src/state.rs:166). It holds `AppState` (src/state.rs:24): window,
  sidebar, zoom, active index and a `Vec<WorkspaceState>` (src/state.rs:85) with each
  workspace's name, repos, panels, layout, terminal count and review comments.
- `state::load` (src/state.rs:173) reads the version first and moves a newer or broken file
  aside; `prune` (src/state.rs:238) canonicalizes paths and drops gone folders; `state::save`
  (src/state.rs:226) writes atomically (temp + rename).
- `settings.json` (theme, src/theme.rs:624), `notes.json` (src/notes.rs:195) and the agents'
  status dir (src/agent_hook.rs:137) are all derived from `state::default_path()`.
- `main` (src/main.rs:18-25) takes one optional folder argument via `folder_arg`
  (src/workspace.rs:2457) and calls `open_or_activate` (src/workspaces.rs:445) on the restored
  session. `--hook` is handled first (src/main.rs:13).
- The title bar shows the name, and under it the repos' full paths joined by ", "
  (`render_workspace_title`, src/workspace.rs:2127, paths at 2159-2168, selector
  `workspace-path` at 2193). Test: tests/workspaces.rs:160-162.

## File format

**JSON, extension `.plex.json`** (e.g. `todo-demo.plex.json`).

- `serde_json` is already a dependency (Cargo.toml, "already pulled in by gpui"); TOML would
  need the `toml` crate, which CLAUDE.md asks to justify. The only real gain of TOML is
  comments, and a config this small doesn't need them.
- Same serde style as `state.rs`, so config panel kinds can reuse `PanelKind` / `DiffMode`
  names (`claude`, `diff`, `uncommitted`, ...).
- The double extension makes the file recognizable (`plex x.plex.json` vs `plex x.json`) while
  editors still treat it as JSON.
- `version` is required (starts at 1). A config from a newer Plex is refused with a message,
  same rule as `state::load` (src/state.rs:186). Unlike state, a config is **never** moved
  aside or rewritten — it's the user's file.
- `#[serde(deny_unknown_fields)]`: a typo (`"repo"` for `"repos"`) is an error rather than
  silently ignored. Adding a field bumps `version`.

### Example: two-repo workspace

`~/projects/setups/todo-demo.plex.json`:

```json
{
  "version": 1,
  "name": "Todo demo",
  "repos": [
    "../plex-demo/todo-server",
    "../plex-demo/todo-ui"
  ],
  "state": ".plex/todo-demo.state.json",
  "panels": [
    { "kind": "claude", "repo": "../plex-demo/todo-server" },
    { "kind": "diff", "repo": "../plex-demo/todo-server", "mode": "branch" },
    { "kind": "terminal", "repo": "../plex-demo/todo-ui" }
  ],
  "layout": "main_stack"
}
```

Minimal config (everything else defaults):

```json
{ "version": 1, "repos": ["."] }
```

## Fields

| Field | v1 | Meaning |
|---|---|---|
| `version` | required | Format version, `1`. |
| `name` | optional | Workspace name; default: config file stem (`todo-demo`). |
| `repos` | required (may be `[]`) | Folders, in order. Relative to the **config file's folder**; `~/` and absolute paths allowed. Canonicalized on load. |
| `state` | optional | Where the session is saved. Default `.plex/<stem>.state.json` next to the config. Rules under Security. |
| `panels` | optional | Panels opened **only when there's no state yet** (first open, or state deleted). Afterwards the state file wins. |
| `layout` | optional | `"columns"` (default, equal widths, `Layout::columns` src/layout.rs:164) or `"main_stack"` (src/layout.rs:174), applied to `panels`. |

**Default state path** is `.plex/<stem>.state.json` rather than `.plex/state.json`, so two
configs in one folder (e.g. `setups/`) don't share and overwrite one state file.

**Worktrees** are not listed in the config. As today they're discovered from git per repo
(`load_worktrees`, src/workspace/repo.rs:290, refreshed by the git-dir watcher at 234) and
shown under the repo in the sidebar; Claude subagent worktrees under
`.claude/worktrees/agent-<id>` keep working as they do now. A `repos` entry may itself point at
a worktree folder — it's just a folder.

**Initial panels** (v1): `kind` is one of `terminal`, `claude`, `diff` (+ `mode`:
`uncommitted` | `branch`), `review`, `notes`, `file` (+ `path` relative to its repo, optional
`line`). `repo` must equal one `repos` entry as written (default: the first). They go through
the same `open_*` calls as `Workspace::restore` (src/workspace.rs:234), so `at_limit` /
`MAX_PANELS_PER_KIND` (src/workspace.rs:92) and the "fixed variant, not a command" rule
(src/state.rs:133) apply. No `command`, `args` or env fields.

### Settings: per config vs global

| Setting | Where | Why |
|---|---|---|
| Theme colors | global `settings.json` (v1). Later: optional `"theme": { "accent": "#..." }` override in the config | Colors are harmless to share; an accent per project helps tell windows apart. Not needed for v1. |
| Editor command ("Open in Zed", src/file_view.rs:660; BACKLOG.md:106-110 "once there's a config file") | **global** `settings.json` | It's a per-machine choice *and* a command to run; a shared config must not decide what Plex executes. |
| Notes | **global** `notes.json` | `Notes` is an app-wide entity (src/notes.rs), `PanelKind::Notes` has nothing per panel. Per-project notes are a possible later feature. |
| Claude args (model, permission mode, ...) | not supported | Would let a shared file pass e.g. `--dangerously-skip-permissions`. |

## Config vs state

The config describes *what* the workspace is; the state file records *how it was left*.

| Data (existing type) | Config | Config workspace's state file | Global `state.json` |
|---|---|---|---|
| `WorkspaceState.name`, `.repos` | ✔ (source of truth) | written but ignored on load | session workspaces only |
| `.panels`, `.layout`, `.active_panel`, `.terminal_count`, `.expanded` | initial `panels`/`layout` only | ✔ | session workspaces only |
| `PanelKind::Claude.session` | — | ✔ | session workspaces only |
| `.reviews` (`ReviewState`) | — | ✔ | session workspaces only |
| `AppState.window`, `sidebar_open`, `sidebar_width`, `zoom` | — | ✔ when launched with the config | ✔ in session mode |
| New `WorkspaceState.config: Option<PathBuf>` | — | — | ✔ a session that has a config workspace on its rail stores just the link |

**Reuse of `state.rs`:** the state file of a config workspace is a plain `AppState` with exactly
one entry in `workspaces`. So `state::load`, `prune`, `save`, `move_aside` and the version
policy are reused unchanged; only the caller differs. After loading, `name` and `repos` are
replaced by the config's (the config wins; if the user edited repos, state for removed repos is
pruned as today). New in `state.rs`:

- `WorkspaceState.config: Option<PathBuf>` (bump `VERSION` to 5). An older Plex would read
  such an entry as an empty workspace and drop the link on its next save, so this needs the
  bump; an older Plex then moves `state.json` aside as "newer" (src/state.rs:186-195).
- A small `config.rs` (no gpui): `Config` type, `load_config(path) -> Result<Config, String>`,
  path resolution and the state-path check. Pure and unit-tested like `layout.rs`.

## CLI and startup

| Command | Behavior |
|---|---|
| `plex` | Unchanged: global session from `state.json`. Config workspaces linked from it are reopened from their configs. |
| `plex <folder>` | Unchanged: session + `open_or_activate(folder)`. |
| `plex <file>.plex.json` (any existing *file* arg) | **Config mode**: window with only that workspace, restored from its state file. `state.json` is neither read nor written. |
| `plex a.plex.json b.plex.json` | Later (v2): several configs in one window; window state goes to the first one's state file. v1 takes one argument, as today. |

`main` decides by `metadata().is_dir()` vs `is_file()`; `folder_arg` becomes `path_arg`
returning `Folder(PathBuf) | Config(PathBuf)`. `--hook` stays first.

**Plex already running.** Plex has no single-instance hand-off today, so a second `plex`
starts a second process. Two consequences to handle in v1:

- `main` calls `agent_hook::remove_leftovers` at startup (src/main.rs:51-53), which deletes
  *every* file in the shared agents dir — including live status files of the first process's
  agents. Config mode makes running two processes normal, so v1 must only delete files whose
  agent session isn't running (e.g. per-process subdir `agents/<pid>/`, removing dirs of dead
  pids).
- Two processes on one state file would overwrite each other. v1: take an advisory lock
  (`flock` through `libc`, already a dependency) on the state file; if it's held, open the
  workspace without saving and say so in the status bar. Forwarding to the running window is
  a later item.

**Opening a config from a running window** (rail / palette "Open config…", below): adds it as
a rail entry with its own state file; the global session remembers only its path
(`WorkspaceState.config`). If that config is already open, switch to it (as
`open_or_activate` does for folders).

**Config changed on disk** (v1): read once on open. A palette action "Reload config" re-reads
it: name changes apply; added repos go through `add_repo` (src/workspace/repo.rs:120), removed
ones through `remove_repo` (178), which closes their panels; `panels`/`layout` are ignored
(they're initial only). Later: watch the file (with REFACTORING U1's shared watcher) and offer
the reload in the status bar.

**Errors** (all go to the status bar via `Messages`, like the load notes at src/main.rs:95-99):

| Case | Behavior |
|---|---|
| Config missing / unreadable / invalid JSON / unknown field / newer `version` | In config mode: open one empty workspace named after the file, show the error, **save nothing**. From the rail: not added. Never move the config aside. |
| A repo missing or not a folder | Warning per repo; workspace opens with the rest (as `prune`, src/state.rs:250-256). |
| State file missing | First open: use config `panels`/`layout`, else one Claude panel in the first repo (as `Workspace::with_claude`). |
| State file broken / newer | Same as today: moved aside next to itself (`.json.broken` / `.json.newer`), start fresh. |
| State path rejected (Security) | Error; workspace opens but isn't saved. |
| Linked config gone (session mode) | Warning; the rail entry is dropped from `state.json`. |

Known trade-off, same as today: a repo missing for a moment (not cloned yet, unmounted disk)
has its panels and review comments pruned from the state on the next save.

## Creating and adding configs from the UI

- **Workspace menu → "Save as config…"** (next to "Add repo…", src/workspace.rs:2228): save
  dialog (`cx.prompt_for_new_path`) defaulting to `<name>.plex.json` in the first repo's
  folder. Writes `version`, `name`, `repos` (relative to the config's folder when they share
  a parent, else absolute), and the current panels/layout as initial `panels` (`layout` picked
  as `main_stack` when that's the shape, else `columns`). The workspace's current state is
  written to the new state file, the workspace becomes a config workspace, and `state.json`
  keeps only the link. This is the only time Plex writes a config; afterwards it's read-only.
  Creating `.plex/` also writes `.plex/.gitignore` containing `*`, so session ids, absolute
  paths and comments aren't committed by accident.
- **"Open config…"**: rail button next to "New workspace" (src/workspaces.rs:1920, icon
  button with tooltip), palette item, file picker (`prompt_for_paths`, files only, as
  src/workspace/repo.rs:85 does for folders).
- "Copy config path" / "Reveal config" in the workspace menu: later.

## Title bar

Replace the repo-paths line (src/workspace.rs:2159-2196) with the workspace's **source**:

- Config workspace: config path shortened by `home_relative` (src/workspaces.rs:1876), e.g.
  `~/setups/todo-demo.plex.json`, truncated with `.truncate()`. Tooltip (per the
  shortened-names rule): full config path, the state path, and the repos' full paths.
- Session workspace: muted `Session` (no path to show — it lives in the shared `state.json`).
  Tooltip: the full `state.json` path and the repos' full paths, so the folders are still one
  hover away.
- Selector renamed `workspace-path` → `workspace-source`; tests/workspaces.rs:162 updated.
- Sidebar workspace rows could show a small file icon for config workspaces (later).

## Security

Configs are shared files, so treat them like any untrusted input.

- **Paths**: every repo and file path is resolved against the config's folder, then
  canonicalized and checked to be a dir/file (as `prune` does). `file` panel paths must stay
  inside their repo (reuse the repo-relative check, REFACTORING F2).
- **No commands**: the config has no field that runs anything — no shell command, no Claude
  args, no editor, no env. Panel kinds are a fixed enum, the same rule as
  src/state.rs:133. Any future "run on open" field needs an explicit per-config, per-machine
  approval stored outside the config.
- **State path limits** (`state::save` would otherwise overwrite any file: it renames a temp
  file over the target, src/state.rs:226-233):
  - must be relative, end in `.json`, and resolve (after `..` normalization and
    canonicalizing its parent) **inside the config's folder**; absolute paths and `~` are
    rejected in v1 (open question);
  - the final file must not be a symlink, and must not be inside any `.git` dir;
  - Plex only creates the dirs on that path, never outside the config's folder.
- Opening a repo runs `git` in it (diff, worktree list), and git config can run hooks such as
  `core.fsmonitor`. That's true for any folder Plex opens today; worth a BACKLOG note
  (`-c core.fsmonitor=` on Plex's git calls) rather than part of this feature.
- Claude panels start Claude Code in the repo; Claude Code's own folder-trust prompt still
  applies. Session ids come only from the state file, which Plex writes.

## Migration

None required: `state.json` keeps working and is loaded as before; `VERSION` 4 → 5 only adds
the optional `config` link. Moving an existing workspace to a config is "Save as config…".
Downgrading to an older Plex moves a v5 `state.json` aside as "newer" (existing behavior).

## Related items

- REFACTORING **P1** (one helper for JSON files) — "do it when adding a 4th saved file": config
  state files are that; do it first. Also fixes **B4/B5** (notes/settings versioning, settings
  not flushed on quit).
- REFACTORING **F3** — `folder_arg`, `app_dir`, `home_relative` move to a no-gpui `paths.rs`;
  this feature touches all three.
- REFACTORING **F2** — repo-relative path check, for `file` panels in configs.
- REFACTORING **U1** — shared file watcher, for watching configs (phase 3).
- BACKLOG.md:106-110 — editor command "once there's a config file": goes to global settings.
- BACKLOG.md:153 — debounced vs quit save race; also applies to config state files.
- BACKLOG.md:156 — review comments per workspace: a config workspace and a session workspace on
  the same repo keep separate comments.

## Test plan

- **Unit (config.rs)**: parse the example and minimal configs; defaults (`name` = stem, state
  path); relative / `~` / absolute repo paths; unknown field and newer `version` rejected;
  state-path check rejects absolute, `..` escape, non-`.json`, symlink and `.git` targets;
  initial panels with an unknown `repo` rejected.
- **Unit (state.rs)**: v5 round trip with `config` link; v4 file loads unchanged.
- **UI (`TestAppContext`)**: open a config in a temp dir with two `git init` repos → one
  workspace with that name and repos, initial panels in the given layout, title shows
  `workspace-source` with the shortened config path; reopen → layout and review comments come
  from the state file, not the config's `panels`; config with a missing repo → warning, other
  repo open; invalid config → error and nothing written; "Save as config…" writes a config that
  reopens to the same workspace and leaves only a link in the session; "Reload config" adds and
  removes repos; session workspace title shows `Session`.
- **e2e**: `plex <config>` via `path_arg` decides config vs folder; the state lock makes a
  second instance read-only; `remove_leftovers` leaves another live process's agent files.

## Phased plan

1. **Prep**: REFACTORING P1 (JSON file helper) and F3 (`paths.rs`).
2. **MVP**: `config.rs` (format, path rules, state-path check); `plex <config>` config mode
   (one workspace, its own state file, global session untouched); initial panels/layout; title
   bar source line + tooltip; per-process agents dir; state lock; tests; CHANGELOG.
3. **UI**: "Open config…" in rail and palette; config workspaces linked from the session
   (`VERSION` 5); "Save as config…" with `.plex/.gitignore`; "Reload config".
4. **Later**: watch the config file; several configs per launch; hand-off to a running
   instance; theme accent override; per-project notes.

## Open questions

1. Default state location: `.plex/<stem>.state.json` next to the config (proposed), or Plex's
   own folder (`~/Library/Application Support/plex/configs/<hash>.json`) so shared folders
   never get written to?
2. Should `state` allow absolute / `~` paths (e.g. state outside a synced folder), given the
   overwrite risk? Proposed: no in v1.
3. In config mode, should the window still offer the global session's workspaces (e.g. via
   the palette), or stay strictly one workspace?
4. Title bar for session workspaces: `Session` label (proposed), nothing, or keep the repo
   paths there?
5. `plex <folder>` where the folder holds exactly one `*.plex.json`: open that config
   automatically, or always the plain folder (proposed)?
6. Is "Save as config…" writing the current panels as initial `panels` wanted, or should a new
   config only have `name` + `repos`?
7. Is an advisory lock + read-only second instance acceptable for v1, or is forwarding to the
   running window a must?
