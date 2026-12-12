# Workspace config files — design

Status: **proposal, revision 2, awaiting approval**. No code yet. Line numbers are as of
2026-12-12.

## Goal

`plex ~/setups/todo-demo.plex.json` opens exactly the workspace that file describes — not
every workspace ever opened. A config can be shared (checked into a repo, sent to someone) or
kept per project.

Decided by the user:

1. **Config and saved data are separate.** The user writes the config; Plex only reads it. The
   config names a **data directory** where Plex keeps everything it saves for that workspace.
2. **One config file = one workspace** (a group of repos), identified by a required `id`. Its
   data lives in `<data_dir>/ws-<id>/`.
3. Design first; implementation after approval.

## Today

What Plex writes under `~/Library/Application Support/plex/` (everything is derived from
`state::default_path`, src/state.rs:166):

| File | Written by | Content |
|---|---|---|
| `state.json` | `Workspaces::save` (src/workspaces.rs:247) via `state::save` (src/state.rs:226) | `AppState` (src/state.rs:24): window, sidebar, zoom, active index and every `WorkspaceState` (src/state.rs:85): name, repos, panels, layout, Claude session ids, review comments |
| `settings.json` | `save_settings` (src/main.rs:124), path from `theme::default_path` (src/theme.rs:624) | Theme colors changed from the default |
| `notes.json` | `Notes::save` (src/notes.rs:175), path from `notes::default_path` (src/notes.rs:195) | App-wide notes, shared by every Notes panel |
| `agents/<session>.json` | the `plex --hook` process (`agent_hook::handle`, src/agent_hook.rs:119), dir from `events_dir` (src/agent_hook.rs:137) | Live status of each running agent panel; path passed to Claude Code in `$PLEX_EVENTS` (src/workspace.rs:2370) |
| `*.json.tmp`, `agents/*.tmp-<pid>` | `state::save` (src/state.rs:230), `agent_hook::handle` (src/agent_hook.rs:124) | Temp files of atomic writes |
| `*.json.broken`, `*.json.newer` | `move_aside` (src/state.rs:218), used by `state::load`, `notes::load`, `theme::load` | Unreadable files kept for the user |

Other facts the design relies on:

- `state::load` (src/state.rs:173) reads the version first and moves a newer or broken file
  aside; `prune` (src/state.rs:238) canonicalizes paths and drops gone folders.
- Each `Workspace` already has its own `agents_dir` (src/workspace.rs:146, set at 430,
  `set_agents_dir` at 895), and the status file name is the agent's session uuid
  (src/agent_hook.rs:143).
- At startup `main` deletes *every* file in `agents/` (`remove_leftovers`,
  src/main.rs:51-53, src/agent_hook.rs:149). A second Plex process therefore wipes the live
  status files of the first one's agents.
- `main` takes one optional folder argument via `folder_arg` (src/workspace.rs:2457) and calls
  `open_or_activate` (src/workspaces.rs:445). `--hook` is handled first (src/main.rs:13).
- The title bar shows the name and under it the repos' full paths
  (`render_workspace_title`, src/workspace.rs:2127, paths at 2159-2168, selector
  `workspace-path` at 2193). Test: tests/workspaces.rs:160-162.

## File format

**JSON, extension `.plex.json`** (e.g. `todo-demo.plex.json`).

- `serde_json` is already a dependency (Cargo.toml, "already pulled in by gpui"); TOML would
  need the `toml` crate, which CLAUDE.md asks to justify. TOML's only real gain is comments,
  and a config this small doesn't need them.
- Same serde style as `state.rs`, so config panel kinds reuse `PanelKind` / `DiffMode` names
  (`claude`, `diff`, `uncommitted`, ...).
- The double extension makes the file recognizable while editors still treat it as JSON.
- `version` is required (starts at 1). A config from a newer Plex is refused with a message,
  as `state::load` does (src/state.rs:186). Unlike saved data, a config is **never** moved
  aside or rewritten — it's the user's file.
- `#[serde(deny_unknown_fields)]`: a typo (`"repo"` for `"repos"`) is an error, not silently
  ignored. Adding a field bumps `version`.

### Example: two-repo workspace

`~/projects/setups/todo-demo.plex.json`:

```json
{
  "version": 1,
  "id": "todo-demo-k3f9",
  "name": "Todo demo",
  "repos": [
    "../plex-demo/todo-server",
    "../plex-demo/todo-ui"
  ],
  "data_dir": ".plex",
  "panels": [
    { "kind": "claude", "repo": "../plex-demo/todo-server" },
    { "kind": "diff", "repo": "../plex-demo/todo-server", "mode": "branch" },
    { "kind": "terminal", "repo": "../plex-demo/todo-ui" }
  ],
  "layout": "main_stack"
}
```

Its saved data:

```
~/projects/setups/
  todo-demo.plex.json
  other.plex.json            # another config sharing the same .plex/
  .plex/
    .gitignore               # "*", written when Plex creates .plex/
    ws-todo-demo-k3f9/
      state.json             # session of this workspace
      lock                   # held while a Plex process has it open
      agents/<session>.json  # live agent status (runtime only)
    ws-other-p2m7/
      ...
```

Minimal config (everything else defaults):

```json
{ "version": 1, "id": "scratch-a1b2", "repos": ["."] }
```

## Fields

| Field | v1 | Meaning |
|---|---|---|
| `version` | required | Format version, `1`. |
| `id` | required | Workspace id; its data is in `<data_dir>/ws-<id>/`. Rules below. |
| `name` | optional | Workspace name; default: config file name without `.plex.json`. |
| `repos` | required (may be `[]`) | Folders, in order. Relative to the **config file's folder**; `~/` and absolute paths allowed. Canonicalized on load. |
| `data_dir` | optional | Where Plex keeps this workspace's data. Default `.plex` next to the config. Rules under Security. |
| `panels` | optional | Panels opened **only when there's no `state.json` yet** (first open, or state deleted). Afterwards the saved state wins. |
| `layout` | optional | `"columns"` (default, equal widths, `Layout::columns` src/layout.rs:164) or `"main_stack"` (src/layout.rs:174), applied to `panels`. |

### Workspace id

The id names the folder `ws-<id>` and nothing else, so:

- **Several configs can share one `.plex/`** (e.g. a `setups/` folder of configs, or several
  configs at a repo root): each gets its own `ws-<id>/`.
- **Renaming or moving the config keeps its data**, as long as it stays next to the same data
  dir (or `data_dir` is updated to point at it). Renaming the workspace (`name`) keeps it too.
- Copying a config and changing only `id` gives a second, independent session of the same
  setup.

Rules (checked in `config.rs`, error otherwise):

- 1–40 characters from `a-z`, `0-9`, `-`, `_`; must start with a letter or digit.
- That rules out `/`, `\`, `.`, `..`, empty and hidden names, and names starting with `-`, so
  `ws-<id>` is always one plain path component.
- Lowercase only: macOS file systems are case-insensitive by default, so `Todo` and `todo`
  would silently be the same folder.

**Two configs with the same id in the same data dir** share one `ws-<id>/` — by design that's
"the same workspace" (e.g. the config moved, or two copies of it). They can't be open at the
same time: the lock (CLI section) refuses the second one with a message naming the folder.
`state.json` records the config path it was last opened from (`AppState.config`, new), so the
message and the title-bar tooltip can say which config used it.

**Generated ids** ("Save as config…"): the workspace name turned into a slug (lowercase,
other characters → `-`, cut to 30) plus `-` and 4 random characters from `a-z0-9` (from the
`uuid` crate, already a dependency), e.g. `todo-demo-k3f9`. Readable, and unique enough that
two people's configs dropped in one folder won't collide. If `ws-<id>` already exists, draw
again.

### Worktrees

Not listed in the config. As today they're discovered from git per repo (`load_worktrees`,
src/workspace/repo.rs:290, refreshed by the git-dir watcher at 234) and shown under the repo in
the sidebar; Claude subagent worktrees under `.claude/worktrees/agent-<id>` keep working. A
`repos` entry may itself point at a worktree folder — it's just a folder.

### Initial panels

`kind` is one of `terminal`, `claude`, `diff` (+ `mode`: `uncommitted` | `branch`), `review`,
`notes`, `file` (+ `path` relative to its repo, optional `line`). `repo` must equal one `repos`
entry as written (default: the first). They go through the same `open_*` calls as
`Workspace::restore` (src/workspace.rs:234), so `MAX_PANELS_PER_KIND` (src/workspace.rs:92)
and the "fixed variant, not a command" rule (src/state.rs:133) apply. No `command`, `args` or
env fields.

## Where each saved file goes

| Today (`Application Support/plex/`) | Config workspace | Global session (no config) |
|---|---|---|
| `state.json` | `<data_dir>/ws-<id>/state.json` | unchanged in v1; later split the same way (below) |
| `agents/<session>.json` | `<data_dir>/ws-<id>/agents/` (`set_agents_dir`, src/workspace.rs:895) | unchanged in v1; later `ws-<id>/agents/` |
| `notes.json` | stays **global** in v1 (open question 1) | global |
| `settings.json` | stays **global** (open question 2) | global |
| temp / `.broken` / `.newer` | next to the file they belong to, as today | as today |

**Agent status files under `ws-<id>/`.** They're runtime data, but per *workspace* is the
right scope: only the process holding `ws-<id>/lock` runs that workspace's agents, so only it
writes or reads `ws-<id>/agents/`. That replaces the per-process folder idea from revision 1:
after taking the lock, the process clears `ws-<id>/agents/` (the leftovers of a crash or of
panels closed with the workspace) — it can't hit another process's live files, because no
other process can hold that workspace. File names stay the session uuid. The hook needs no
change, since each agent already gets its file path in `$PLEX_EVENTS`.

**Global session (no config).** Keeps `~/Library/Application Support/plex/` as its data dir.
v1 changes only what's needed for safety: a `lock` there for the session (a second plain
`plex` is refused), and `remove_leftovers` runs after taking it. Recommended follow-up (phase
4, open question 4): give the session the same layout — each session workspace gets a
generated `id` and its data in `Application Support/plex/ws-<id>/` (`state.json`, `agents/`),
and the root `state.json` keeps only the window and the rail (list of session workspace ids
and linked config paths). Then a session workspace and a config workspace are loaded by the
same code, and "Save as config…" just moves a `ws-<id>/` folder.

## Config vs state

| Data (existing type) | Config | `ws-<id>/state.json` | Global `state.json` |
|---|---|---|---|
| `WorkspaceState.name`, `.repos` | ✔ source of truth | written, ignored on load | session workspaces |
| `.panels`, `.layout`, `.active_panel`, `.terminal_count`, `.expanded` | initial `panels`/`layout` only | ✔ | session workspaces |
| `PanelKind::Claude.session` | — | ✔ | session workspaces |
| `.reviews` (`ReviewState`) | — | ✔ | session workspaces |
| `AppState.window`, `sidebar_open`, `sidebar_width`, `zoom` | — | ✔ when launched with the config | ✔ in session mode |
| New `AppState.config: Option<PathBuf>` | — | ✔ config last opened from | — |
| New `WorkspaceState.config: Option<PathBuf>` | — | — | ✔ link to a config workspace on the session's rail |

**Reuse of `state.rs`:** `ws-<id>/state.json` is a plain `AppState` with one entry in
`workspaces`, so `state::load`, `prune`, `save`, `move_aside` and the version policy are
reused unchanged. After loading, `name` and `repos` are replaced by the config's (if the user
removed a repo, its panels and comments are pruned as today). Changes in `state.rs`:

- `AppState.config` and `WorkspaceState.config` (bump `VERSION` to 5). An older Plex would read
  a linked entry as an empty workspace and drop the link on save, so this needs the bump; an
  older Plex then moves `state.json` aside as "newer" (src/state.rs:186-195).
- `default_path()` becomes `app_data_dir()` (the folder), and `theme`/`notes`/`agent_hook`
  join their file names onto it.
- A new small `config.rs` (no gpui): `Config` type, `load_config(path)`, id check, path
  resolution and the `data_dir` check. Pure and unit-tested like `layout.rs`.

## Per-config vs global settings

| Setting | Where | Why |
|---|---|---|
| Theme (`settings.json`) | **global** | A user preference, not workspace data; a shared config shouldn't restyle someone's app. Later maybe an optional accent color in the config to tell windows apart (colors are harmless). |
| Editor command ("Open in Zed", src/file_view.rs:660; BACKLOG.md:106-110 "once there's a config file") | **global** `settings.json` | A per-machine choice *and* a command to run; a shared config must not decide what Plex executes. |
| Notes | global in v1 | See open question 1. |
| Claude args (model, permission mode, ...) | not supported | Would let a shared file pass e.g. `--dangerously-skip-permissions`. |

## CLI and startup

| Command | Behavior |
|---|---|
| `plex` | Global session as today (now taking the session lock). Config workspaces linked from it are reopened from their configs. |
| `plex <folder>` | Unchanged: session + `open_or_activate(folder)`. |
| `plex <file>.plex.json` (any existing *file* arg) | **Config mode**: window with only that workspace, restored from `ws-<id>/state.json`. The global `state.json` is neither read nor written; `settings.json` and `notes.json` are still the global ones. |
| several configs | Later: `plex a.plex.json b.plex.json` in one window. v1 takes one argument, as today. |

`main` decides by `is_dir()` vs `is_file()`; `folder_arg` becomes `path_arg` returning
`Folder(PathBuf) | Config(PathBuf)`. `--hook` stays first.

**Locking.** Plex has no single-instance hand-off, so a second `plex` is a second process.
Opening a workspace takes an advisory lock (`flock` via `libc`, already a dependency) on
`ws-<id>/lock` (session: `Application Support/plex/lock`). If it's held, the workspace is
**not opened** and the status bar says which folder is in use. Opening it without saving was
considered and dropped: its Claude panels would resume the same sessions the other process is
running. The lock is released when the process exits, also on a crash.

**Opening a config from a running window** ("Open config…", below) adds it as a rail entry
using its own `ws-<id>/` and lock; the global session stores only the config path
(`WorkspaceState.config`). If a workspace with the same canonical `ws-<id>` folder is already
open in this window, switch to it (as `open_or_activate` does for folders).

**Config changed on disk** (v1): read once on open. A palette action "Reload config" re-reads
it: name changes apply; added repos go through `add_repo` (src/workspace/repo.rs:120), removed
ones through `remove_repo` (178), which closes their panels; `panels`/`layout` are ignored. A
changed `id` or `data_dir` asks to reopen the workspace (it's a different data folder). Later:
watch the file (with REFACTORING U1's shared watcher) and offer the reload in the status bar.

**Errors** (status bar via `Messages`, like the load notes at src/main.rs:95-99):

| Case | Behavior |
|---|---|
| Config missing / unreadable / invalid JSON / unknown field / bad or missing `id` / newer `version` | Config mode: one empty workspace named after the file, the error shown, **nothing saved**. From the rail: not added. Never move the config aside. |
| `data_dir` rejected (Security) | Error; workspace opens but isn't saved, agent statuses don't show. |
| `ws-<id>` locked by another process | Not opened; message names the folder. In config mode the window shows the message on an empty workspace. |
| A repo missing or not a folder | Warning per repo; workspace opens with the rest (as `prune`, src/state.rs:250-256). |
| No `state.json` yet | Config `panels`/`layout`, else one Claude panel in the first repo (as `Workspace::with_claude`). |
| `state.json` broken / newer | As today: moved aside inside `ws-<id>/`, start fresh. |
| Linked config gone (session mode) | Warning; the rail entry is dropped from the session. |

Known trade-off, same as today: a repo missing for a moment (not cloned yet, unmounted disk)
has its panels and review comments pruned from the state on the next save.

## Creating and adding configs from the UI

- **Workspace menu → "Save as config…"** (next to "Add repo…", src/workspace.rs:2228): save
  dialog (`cx.prompt_for_new_path`) defaulting to `<name>.plex.json` in the first repo's
  folder. Writes `version`, a generated `id`, `name`, `repos` (relative to the config's folder
  when they share a parent, else absolute) and the current panels/layout as initial `panels`.
  `data_dir` is left out (default `.plex`). The workspace's current state is written to the
  new `ws-<id>/state.json`, the workspace becomes a config workspace, and the session keeps
  only the link. This is the only time Plex writes a config; afterwards it's read-only.
- **"Open config…"**: rail button next to "New workspace" (src/workspaces.rs:1920, icon
  button with tooltip), palette item, file picker (`prompt_for_paths`, files only, as
  src/workspace/repo.rs:85 does for folders).
- "Copy config path" / "Reveal config" in the workspace menu: later.

## Title bar

Replace the repo-paths line (src/workspace.rs:2159-2196) with the workspace's **source**:

- Config workspace: config path shortened by `home_relative` (src/workspaces.rs:1876), e.g.
  `~/setups/todo-demo.plex.json`, truncated with `.truncate()`. Tooltip (per the
  shortened-names rule): full config path, the `ws-<id>` data folder, and the repos' full
  paths.
- Session workspace: muted `Session`. Tooltip: the full `state.json` path and the repos' full
  paths, so the folders are still one hover away.
- Selector renamed `workspace-path` → `workspace-source`; tests/workspaces.rs:162 updated.

## Security

Configs are shared files, so treat them as untrusted input.

- **Paths**: repo and file paths are resolved against the config's folder, canonicalized and
  checked to be a dir/file (as `prune` does). `file` panel paths must stay inside their repo
  (reuse the repo-relative check, REFACTORING F2).
- **No commands**: no field runs anything — no shell command, Claude args, editor or env.
  Panel kinds are a fixed enum (src/state.rs:133). A future "run on open" field would need an
  explicit per-machine approval stored outside the config.
- **`data_dir` limits.** Plex writes and renames files there (`state::save` renames a temp file
  over its target, src/state.rs:226-233) and deletes files in `ws-<id>/agents/`, so a shared
  config must not be able to aim that at arbitrary files:
  - relative, with only normal components (no `..`, no absolute path, no `~`);
  - a **strict subfolder** of the config's folder (not `.` itself), so the `.gitignore` below
    can never hide the config or the repo's files;
  - no component that exists may be a symlink (checked with `symlink_metadata`, each
    component), and after creating it, its canonical path must still be inside the config's
    canonical folder;
  - no component may be `.git` (Plex must not write into a git dir);
  - Plex creates only `data_dir` and `ws-<id>/` and their files; the `id` rules keep
    `ws-<id>` a single component; files inside are fixed names Plex chooses.
- **`.gitignore`**: when Plex itself creates `data_dir`, it writes `<data_dir>/.gitignore`
  containing `*`. The data holds absolute paths, Claude session ids, review comments and
  (maybe) notes, which shouldn't be committed by accident. If the folder already exists,
  Plex doesn't touch it (the user decided).
- Opening a repo runs `git` in it, and git config can run programs (e.g. `core.fsmonitor`).
  That's true for any folder Plex opens today; worth a BACKLOG note (`-c core.fsmonitor=` on
  Plex's git calls) rather than part of this feature.
- Claude panels start Claude Code in the repo; its own folder-trust prompt still applies.
  Session ids come only from `state.json`, which Plex writes.

## Migration

None required in v1: the global `state.json`, `settings.json`, `notes.json` and `agents/`
stay where they are. `VERSION` 4 → 5 only adds the optional `config` fields. Moving a session
workspace to a config is "Save as config…". Downgrading moves a v5 `state.json` aside as
"newer" (existing behavior). If the session later moves to the `ws-<id>/` layout (phase 4),
the first v6 launch splits `state.json` into `ws-<id>/state.json` folders, keeping the old file
as `state.json.v5`.

## Related items

- REFACTORING **P1** (one helper for JSON files) — "do it when adding a 4th saved file": the
  workspace data folders are that; do it first. Also fixes **B4/B5** (notes/settings
  versioning, settings not flushed on quit).
- REFACTORING **F3** — `folder_arg`, `app_dir`, `home_relative` and the `$HOME` reads (incl.
  `state::default_path`) move to a no-gpui `paths.rs`; this feature touches all of them.
- REFACTORING **F2** — repo-relative path check, for `file` panels in configs.
- REFACTORING **U1** — shared file watcher, for watching configs (later).
- BACKLOG.md:106-110 — editor command "once there's a config file": goes to global settings.
- BACKLOG.md:153 — debounced vs quit save race; applies to `ws-<id>/state.json` too.
- BACKLOG.md:156 — review comments per workspace: a config workspace and a session workspace on
  the same repo keep separate comments.

## Test plan

- **Unit (config.rs)**: parse the example and minimal configs; defaults (`name`, `data_dir`);
  relative / `~` / absolute repo paths; unknown field, newer `version`, missing `id` rejected;
  id rules (accepts `todo-demo-k3f9`; rejects empty, `..`, `.x`, `-x`, `a/b`, `A`, 41 chars);
  `data_dir` rejects absolute, `~`, `..`, `.`, a symlinked component, a `.git` component;
  generated ids pass the rules and skip existing folders; initial panels with an unknown
  `repo` rejected.
- **Unit (state.rs)**: v5 round trip with both `config` fields; a v4 file loads unchanged.
- **UI (`TestAppContext`)**: open a config in a temp dir with two `git init` repos → one
  workspace with that name and repos, initial panels in the given layout, title shows
  `workspace-source` with the shortened config path; reopen → layout and comments come from
  `ws-<id>/state.json`, not the config's `panels`; two configs in one folder get separate
  `ws-<id>/`; renaming the config keeps its data; `.plex/.gitignore` written only when Plex
  creates `.plex/`; missing repo → warning, other repo open; invalid config → error, nothing
  written; "Save as config…" writes a config that reopens to the same workspace and leaves only
  a link in the session; "Reload config" adds and removes repos; session title shows
  `Session`.
- **e2e**: `path_arg` decides config vs folder; a held `ws-<id>/lock` refuses a second open;
  clearing leftovers after taking the lock leaves other workspaces' `agents/` alone.

## Phased plan

1. **Prep**: REFACTORING P1 (JSON file helper) and F3 (`paths.rs`, `app_data_dir`).
2. **MVP**: `config.rs` (format, id, path rules, `data_dir` check); `plex <config>` config
   mode with `ws-<id>/state.json`, `ws-<id>/agents/` and `ws-<id>/lock`; `.gitignore`; session
   lock and leftovers cleared only under it; initial panels/layout; title-bar source line +
   tooltip; tests; CHANGELOG.
3. **UI**: "Open config…" in rail and palette; config workspaces linked from the session
   (`VERSION` 5); "Save as config…" with generated id; "Reload config".
4. **Later**: session in the same `ws-<id>/` layout; per-workspace notes (if chosen); watch the
   config file; several configs per launch; hand-off to a running instance; accent color in
   the config.

## Open questions (with recommendations)

1. **Notes.** Today they're app-wide, shared by every Notes panel (src/notes.rs,
   `PanelKind::Notes` saves nothing per panel). Per workspace only would make prompts written
   for one project vanish from others. *Recommendation:* global stays the default (v1
   unchanged); later add per-workspace notes in `ws-<id>/notes.json`, shown as a second
   section in the same Notes panel (global plus per-workspace).
2. **`settings.json` (theme).** *Recommendation:* stays global — it's a user preference, not
   workspace data, and a shared config shouldn't restyle the app. At most an optional accent
   color in the config later.
3. **Agent status files.** *Recommendation:* `ws-<id>/agents/`, protected by the per-workspace
   lock instead of a per-process folder (see "Where each saved file goes"). Confirm that
   refusing a second open of a locked workspace (rather than opening it without saving) is
   acceptable, or whether hand-off to the running window is a must.
4. **Global session.** *Recommendation:* keeps `Application Support/plex/` as its data dir,
   unchanged in v1 apart from a lock; later (phase 4) the same `ws-<id>/` layout so session
   and config workspaces share code. OK to defer the layout change?
5. **Absolute `data_dir`** (e.g. to keep data out of a synced folder). *Recommendation:* not
   in v1; if wanted, only paths under `Application Support/plex/`.
6. **Config mode and the session.** Should a config-mode window still offer the global
   session's workspaces (e.g. in the palette), or stay strictly one workspace?
   *Recommendation:* strictly one in v1.
7. **Title bar for session workspaces.** *Recommendation:* muted `Session` label, repos in the
   tooltip. Alternatives: nothing, or keep the repo paths there.
8. **`plex <folder>` with exactly one `*.plex.json` in it.** Open that config automatically,
   or always the plain folder? *Recommendation:* always the folder.
9. **"Save as config…" content.** Write the current panels as initial `panels`, or only `id`,
   `name` and `repos`? *Recommendation:* include panels; they're only used when there's no
   state.
