# Refactoring

Simplifications found by reviewing the code, measured against CLAUDE.md's Simplicity rules.
Before starting a feature, check here for items touching the same code and do them alongside.
Remove an item once done and note it in `docs/CHANGELOG.md`. Line numbers are as of 2026-12-11.

## Bugs found
- **B4** (minor) `notes::load` parses the whole file before checking `version`
  (notes.rs:207-209), so a newer, incompatible `notes.json` is moved aside as "broken", not
  "newer". `settings.json` has no version at all. → P1
- **B5** (possible) Settings writes aren't awaited on quit (main.rs:124-148), unlike notes and
  the session (`on_app_quit`): a color changed right before ⌘Q may not be written. → P1

## Persistence

### P1. One helper for JSON files (load + debounced save)
- **Where**: notes.rs:35-44, 58-81, 145-191, 201-228; workspaces.rs:104-110, 183-201, 224-274;
  main.rs:122-149; state.rs:173-222; theme.rs:618-639
- **Problem**: debounced save (`save_pending`, `last_saved`, timer task, skip-if-unchanged,
  clear-on-error, `on_app_quit` flush) is written twice (Notes, Workspaces) and a third,
  immediate variant for settings. The load path (NotFound → nothing, version check, move aside
  "broken"/"newer", message) is written three times with drift (B4, B5).
- **Refactor**: in state.rs, `read_versioned::<T>(path, what) -> (Option<T>, Vec<String>)`
  (version read first, as `state::load` does) and a `JsonFile { path, last_saved, pending }`
  with `write(json, cx) -> Option<Task<..>>` and the debounce. `state::load` keeps `prune` on
  top; `notes::load` / `theme::load` become a few lines (settings gets `version`, default 0).
  Settings use the same debounce + quit flush. `SAVE_DELAY` moves to state.rs (notes imports it
  from the root view today).
- **Payoff**: ~120 lines → ~50; one version / atomic-write / error policy; fixes B4, B5.
- **Size**: M
- **Do it when**: adding a 4th saved file (fonts / keybindings settings in BACKLOG) or bumping a
  file format.

### P2. `Workspaces::report`
- **Where**: main.rs:95-99, 106-111, 138-143; workspaces.rs:267-274
- **Problem**: `messages().clone().update(cx, |m, cx| m.push(level, None, text, cx))` spelled out
  each time; `Workspace` already has `report`.
- **Refactor**: `Workspaces::report(level, text, cx)`.
- **Payoff**: four call sites become one line each.
- **Size**: S
- **Do it when**: with P1.

## Panels / workspace

### W3. `open_*` return the new panel's id
- **Where** (lines as of 2026-12-12): workspace.rs:234-332 (`restore`: `panels.len() > count`
  + `last()`), 291-302 (diff mode set by downcasting the last panel), 811-835 (`open_claude`),
  1450-1475 (`retarget_diff`), 1098-1140 (`claude_typed`)
- **Problem**: callers infer whether and which panel opened by comparing counts; replacing a
  panel's view is done twice by hand (each must remember `track_active`; B2 was one that
  didn't, fixed 2026-12-12).
- **Refactor**: `open_terminal` / `open_agent` / `open_claude` / `open_diff` / ... return
  `Option<PanelId>`; `open_diff` takes the mode; `replace_view(id, view, window, cx)` does
  title / kind / focus handle / `track_active` for `retarget_diff` and `claude_typed`.
- **Payoff**: restore loop shrinks, no downcast; one place that replaces a view.
- **Size**: S
- **Do it when**: restoring more panel state (terminal cwd, diff filter in BACKLOG), or the
  next panel type.

### W4. Small layout helpers
- **Where**: workspace.rs:741-752 and 1726-1741 (same "insert right of target, else only
  panel" match); `layout.map_or(0, |l| l.panel_ids().len())` at workspace.rs:2148, 2286, 2634,
  workspaces.rs:835
- **Problem**: duplicated snippets.
- **Refactor**: `insert_right_of(target, id)` and `shown_count()`.
- **Payoff**: two copies of the split logic → one.
- **Size**: S
- **Do it when**: layout presets / resizing stacked panels (BACKLOG).

### W5. Sending text to a terminal
- **Where**: `SendText` defined in diff_view.rs:31 but emitted by notes_view / review_view;
  workspace.rs:1357-1378, 1418-1421, 1490-1495, 1588-1595 (four subscribe blocks); `sending` +
  `sent()` in diff_view.rs:109, 716-738, review_view.rs:41, 128-147, file_view.rs:323-327;
  `ReviewView::sending_comment` read back by the workspace to choose `new_line`
- **Problem**: near-identical subscriptions; the view decides what `new_line` should be but the
  workspace has to ask it.
- **Refactor**: `SendText { text, new_line }` in panel.rs; one `forward_sends(view, on_sent)`
  helper in the workspace.
- **Payoff**: 4 blocks → 1; `sending_comment` goes.
- **Size**: S
- **Do it when**: "choose which terminal to send to" (BACKLOG).

## Root view: sidebar, palette

### S1. Sidebar grouping as data
- **Where**: workspaces.rs:1168-1416 (`render_sidebar_panels`, ~250 lines), 1178-1243 (tuples
  `(usize, Option<Worktree>, PathBuf, Vec<_>)`, parallel `own_groups` / `removable` / `repos`),
  1249-1252 (5-tuple destructured and rebuilt), 1421-1435
- **Problem**: which panel goes under which repo / worktree is mixed with building elements;
  fields by tuple position; the rules can only be tested through the UI.
- **Refactor**: `Workspace::sidebar_groups() -> Vec<RepoGroup>` (plain structs: worktree, own,
  removable, dir, panels) plus loose panels; rendering just maps them.
- **Payoff**: render code about halves; grouping rules get unit tests; palette can reuse it.
- **Size**: M
- **Do it when**: collapsing worktree headings, closing panels from rows, worktree status dots
  (all BACKLOG).

### S2. Shortcut text from the keymap
- **Where**: ~49 literals with ⌘⇧⌃⌥ outside lib.rs: `PanelType::label` (panel.rs:32-42),
  palette items (workspaces.rs:748-898), tooltips, `menu_item` args, empty-state text
  (workspace.rs:2601-2605); number hints re-implemented at workspaces.rs:949-953, 1098-1102,
  1527-1536, workspace.rs:2032-2041 although `palette::number_hint` exists
- **Problem**: bindings live in lib.rs:42-93 and their labels are typed again elsewhere; they'll
  drift, and user keybindings (BACKLOG) would make them wrong.
- **Refactor**: `shortcut(action, window) -> String` from
  `window.highest_precedence_binding_for_action` (gpui 0.2.2), formatted as glyphs; palette's
  `action(..)` builder takes only the action; use `number_hint` everywhere.
- **Payoff**: one source of truth for shortcuts.
- **Size**: M
- **Do it when**: keybinding settings, or adding/changing a shortcut.

### S3. Workspace UI drawn by `Workspaces`
- **Where**: workspaces.rs:926-939 (`render_removal_popup` through `workspace.update` in
  render), 1366 (`render_new_worktree_input`); worktree_menu.rs:211-255
- **Problem**: element trees with `Workspace` listeners are built inside `Workspaces::render`;
  the state and its placement live in different views.
- **Refactor**: `Workspace` draws the removal popup itself as a deferred overlay (as its menus
  do, workspace.rs:2192-2205), or the state moves to `Workspaces`.
- **Payoff**: no cross-entity rendering; the popup becomes the app's dialog.
- **Size**: S
- **Do it when**: in-app confirm dialogs (BACKLOG).

### S4. Name boxes
- **Where**: workspaces.rs:1053-1080 (new workspace), worktree_menu.rs:211-249 (new worktree)
- **Problem**: the same bordered box with raw `"enter"` / `"escape"` key handling; the palette
  and finder use the `text_input::Newline` action instead.
- **Refactor**: `name_box(id, input, on_submit, on_cancel)` using the action.
- **Payoff**: one box, one key path.
- **Size**: S
- **Do it when**: renaming workspaces (BACKLOG).

### S5. Confirm prompts
- **Where**: workspaces.rs:504-528, workspace/repo.rs:139-174
- **Problem**: same `window.prompt` + `spawn_in` + `answer == Ok(0)` dance.
- **Refactor**: `confirm(window, cx, title, detail, ok, then)`.
- **Payoff**: small; matters once there's a third confirm.
- **Size**: S
- **Do it when**: the next confirm, or own-style dialogs.

## Diff and review

### D1. Per-file ranges of a diff
- **Where**: git.rs:508-514 (`with_context`), 627-634 (`expandable_paths`); diff_view.rs:407-411
  (`reveal_comment`), 676-679 (`selected_text`), 746-751 (`comment_selection`), 937-944
  (`update_visible`), 1709-1721 (`file_paths`), 1724-1737 (`file_counts`); review.rs:212-224
  (`find`)
- **Problem**: nine hand-written scans for the next / previous `LineKind::File`; DiffView keeps
  `paths` and `counts` as two `HashMap<usize, _>` keyed by header index.
- **Refactor**: `git::file_ranges(lines) -> Vec<Range<usize>>`; DiffView builds
  `files: Vec<FileInfo { lines, path, counts }>` in `update_lines` with `file_of(ix)` (binary
  search).
- **Payoff**: one boundary rule; backward scans become lookups; `header_label`, `file_header`,
  `copy_path`, `open_file` index a Vec.
- **Size**: M
- **Do it when**: accept / reject hunks (BACKLOG), which needs file and hunk ranges anyway.

### D2. Line selection shared by diff and file preview
- **Where**: diff_view.rs:122-130, 619-668, 1200-1243, 1599-1628; file_view.rs:64-72, 256-332,
  335-380, 819-842
- **Problem**: anchor/head selection, `selecting` / `deselect` flags, mouse-up rule, escape,
  popup placement and scroll-hides-popup are copied, already drifting.
- **Refactor**: `LineSelection { range, selecting, deselect, actions_at }` with `press`, `drag`,
  `release`, `contains`, `clear`, plus a `selection_popup(position, buttons)` helper.
- **Payoff**: ~100 lines less; selection improvements land in both panels.
- **Size**: M
- **Do it when**: keyboard / auto-scroll selection (BACKLOG), file preview reload.

### D3. Click-to-edit text boxes
- **Where**: notes_view.rs:190-240 vs review_view.rs:290-353 (copied `render_text_box`);
  editing bookkeeping in notes_view.rs:46-59, 85-106, 131-136, review_view.rs:53-56, 73-115,
  168-175, diff_view.rs:183-197, 775-808, 820-832
- **Problem**: three views each keep `editing: Option<Target>` + one shared `TextInput`, copy
  text in, write back on `Changed`, swap text ↔ input on click, stop on escape.
- **Refactor**: one `text_box(id, editing, input, text, placeholder, max_lines)` render fn in
  text_input.rs. Alternative for Notes: a `TextInput` per note field, dropping the copy-in /
  write-back step.
- **Payoff**: one copy of the box; new editable fields are cheap.
- **Size**: S
- **Do it when**: the next Notes feature (search, reorder) or review editing changes.

### D4. Parent mouse-down handlers force `stop_propagation` on children
- **Where**: diff filter bar focuses its input on any mouse down (diff_view.rs:1063-1071) →
  stops at 1101, 1124, 1166, 1258, 1302; panel roots end editing on mouse down
  (review_view.rs:452-458, notes_view.rs:305-308, diff_view.rs:1634-1640) → stops at
  review_view.rs:220, 227, 388, notes_view.rs:146, 278, diff_view.rs:1224, 1360, 1372
- **Problem**: 19 `on_mouse_down(.., stop_propagation)` in src; every new button must remember
  it or it steals focus / ends the edit.
- **Refactor**: put the filter's focus handler on the input area only (diff_view.rs:1046-1057);
  end editing with `on_mouse_down_out` on the box or on blur (as the inline diff comment does,
  diff_view.rs:789-795).
- **Payoff**: most of the 19 calls and their comments go.
- **Size**: S
- **Do it when**: adding toolbar buttons.

### D5. Group DiffView's derived state
- **Where**: diff_view.rs:71-163 (~45 fields), 519-543, 932-1014
- **Problem**: per-line caches (`lines`, `numbers`, `number_width`, `gaps`, `expanders`,
  `merged`, `paths`, `counts`, `comments_at`, `commented`, `visible`, `widest`) are rebuilt by
  three update fns in an implicit order.
- **Refactor**: what `update_lines` rebuilds becomes one struct from a pure fn of
  (`raw`, `contents`, `revealed`), with D1's `files`.
- **Payoff**: invalidation = replace one struct; testable without gpui.
- **Size**: M
- **Do it when**: with D1.

### D6. Small diff items
- **Where / Refactor**:
  - `hunk_starts` (git.rs:440-451) re-parses what `hunk_ranges` (455-471) parses; use its
    starts (they differ only for empty sides, which get no lines).
  - Each refresh runs `git rev-parse --show-toplevel` twice (inside `git::diff` /
    `branch_diff`, then diff_view.rs:463), though `DiffView.repo` is already the root
    (workspace.rs:1385, diff_view.rs:345).
- **Payoff**: correct light theme; less git work per refresh.
- **Size**: S
- **Do it when**: next diff change.

## Files and paths

### F1. Safe text-file reading
- **Where**: git.rs:650-683 (`file_lines`: 1 MB, no symlinks, contained, NUL, lossy),
  git.rs:715-752 (`untracked_file`: 1 MB, no symlinks, NUL, lossy, reasons as Meta lines),
  file_view.rs:688-703 (`read_lines`: 2 MB, follows symlinks, NUL, lossy); two
  `MAX_FILE_SIZE` (git.rs:33, file_view.rs:53)
- **Problem**: the same checks three times with different limits.
- **Refactor**: `read_text(path, max) -> Result<String, Unreadable>` with
  `Unreadable { NotFile, TooLarge(u64), Binary, Io(..) }` + `Display`; one limit.
- **Payoff**: one place for the binary / size / symlink policy.
- **Size**: S
- **Do it when**: file preview reload or syntax highlighting (BACKLOG).

### F2. Repo-relative path check
- **Where**: file_finder.rs:260-266 (`inside`), git.rs:651-657, diff_view.rs:605-612 (each
  `components().all(Normal)`); containment via canonicalize at git.rs:665-671,
  file_finder.rs:270-280
- **Problem**: one rule for untrusted git paths, written three times.
- **Refactor**: `git::repo_path(root, rel) -> Option<PathBuf>` used by all three.
- **Payoff**: one security check to review.
- **Size**: S
- **Do it when**: with F1.

### F3. Path / shell helpers in view modules
- **Where**: `folder_name`, `app_dir`, `home_dir`, `folder_arg` (workspace.rs:2493-2519);
  `home_relative` (workspaces.rs:1876; imported by settings_view.rs:12; its doc comment sits on
  `sidebar_order` at 1851); `$HOME` read in state.rs:167, link.rs, workspaces.rs:1877,
  workspace.rs:2495; `shell_word` in terminal_view.rs:638, used by workspace.rs:2400 and
  worktree_menu.rs:156
- **Problem**: non-UI helpers live in views, so views import each other for them.
- **Refactor**: a small no-gpui module (e.g. `paths.rs`; `shell_word` next to it or agent_hook).
- **Payoff**: fewer cross-view imports.
- **Size**: S
- **Do it when**: touching any of them.

## Text input

### T1. Motions as action data
- **Where**: text_input.rs:15-48 (29 actions), 249-371 (21 one-line handlers), 553-581 (29
  `on_action` lines), 57-92 (bindings); file_finder.rs:224-231, palette.rs:249-256 capture Up/Down
- **Problem**: each motion is an action + handler + listener + binding; move / select pairs
  differ only in `move_to` vs `select_to`.
- **Refactor**: `Move(Motion)` / `Select(Motion)` actions with data (like `FocusPanel`) and
  `target(motion) -> usize`.
- **Payoff**: ~150 lines less; a new motion is one enum arm.
- **Size**: M
- **Do it when**: keybinding settings or new motions.

## Terminal

### R1. Links computed during render
- **Where**: terminal_view.rs:380 (`update_links` from `render`), 198-240; terminal.rs:235-240
  (`visible_rows` copies the screen); terminal_view.rs:481-592 (`build_rows` walks it again,
  517-523 checks every link per cell)
- **Problem**: render reads the screen twice, mutates `self.links` and spawns lookups.
- **Refactor**: update links when the terminal notifies (the observe at :78) or in
  `build_rows`' single pass; render only reads; links per row.
- **Payoff**: pure render, one screen pass per frame.
- **Size**: M
- **Do it when**: OSC 8 or wrapped-path links (BACKLOG).

### R2. Small terminal items
- **Where**: `Terminal.term` is a pub field the view locks to read the mode
  (terminal_view.rs:106, 345); `cell_at` computed twice in `on_mouse_down` (264, 275)
- **Refactor**: `Terminal::mode()`; compute once.
- **Size**: S
- **Do it when**: next terminal input change (mouse reporting in BACKLOG).

## Shared pieces

### U1. Background file watchers
- **Where**: workspace.rs:967-1031 (agents dir), workspace/repo.rs:234-287 (git dir),
  diff_view.rs:257-316 (repo + git dir, debounced)
- **Problem**: same setup three times: watcher in the background → unbounded channel → drain
  bursts → update the entity.
- **Refactor**: `watch(paths, filter) -> Result<(Watcher, UnboundedReceiver<()>), String>` and
  `drain(&mut rx)`.
- **Payoff**: three ~40-line blocks shrink; the next watchers are one call.
- **Size**: M
- **Do it when**: reload the file preview on change, or watch `settings.json` (both BACKLOG).

### U2. Pickers: palette and file finder
- **Where**: file_finder.rs:98-119 vs palette.rs:109-130 (`update_matches`, `move_selection`
  identical); file_finder.rs:181-256 vs palette.rs:213-280 (Up/Down capture, Newline, escape,
  list height)
- **Problem**: same picker written twice.
- **Refactor**: `PickerState { matches, selected, scroll }` with `reset` / `move_by`, plus one
  fn wiring the keys onto the container.
- **Payoff**: fixes / features (match highlighting) land once.
- **Size**: M
- **Do it when**: the palette lists files, or match highlighting (BACKLOG).

### U3. Panel text constants and empty states
- **Where**: `FONT_SIZE` / `LINE_HEIGHT` identical in diff_view.rs:39, file_view.rs:49,
  review_view.rs:22, notes_view.rs:17, settings_view.rs:14, terminal_view.rs:44; empty-state
  `message(..)` at diff_view.rs:1996, file_view.rs:718, file_finder.rs:185
- **Refactor**: constants next to `FONT_FAMILY` in lib.rs; one `message(text, color)`.
- **Payoff**: code font size setting (BACKLOG) changes one place.
- **Size**: S
- **Do it when**: font / size settings.

### U4. Copy-button feedback
- **Where**: diff_view.rs:582-598 (✓ for 1.5 s), worktree_menu.rs:396-430 (✓ until closed),
  notes_view.rs:108-112 (none)
- **Refactor**: pick one behavior; share the timer if it's the diff's.
- **Size**: S
- **Do it when**: next copy button.

### U5. Dead code
- **Where**: `Repo::contains` (workspace/repo.rs:65-68) has no callers.
- **Refactor**: remove.
- **Size**: S
- **Do it when**: next repo.rs change.

## Tests

### X1. `tests/common/mod.rs`
- **Where**: `TempDir` in 6 files (diff, notes, palette, review, settings, workspaces); `click`
  in 5 (notes, review, settings, workspace, workspaces); `git` / `git_init` in 4;
  `wait_for_terminal` / `wait_for_screen` / `wait_until` in 5; `open_workspace` in 4;
  `line_center` / `click_line` / `hover` / `drag` in 2 each
- **Problem**: copies drift (canonical path or not, leaked selector or `&'static str`).
- **Refactor**: shared `tests/common/mod.rs` with TempDir (canonical), `git`,
  `repo_with_commit`, `click` / `hover` / `drag`, `wait_until(cx, timeout, pred)`.
- **Payoff**: shorter test files; new tests start from working helpers.
- **Size**: M (mechanical)
- **Do it when**: writing the next test file.

### X2. Unit-test temp dirs
- **Where**: own temp-dir code in the unit tests of state.rs, notes.rs, git.rs, file_view.rs,
  agent_task.rs, markdown.rs
- **Refactor**: a `#[cfg(test)]` TempDir in the crate.
- **Size**: S
- **Do it when**: with X1.

### Lower priority
- **Theme field lists**: each color is listed in the struct, `default`, `light`, `COLORS`
  (22 near-identical ansi / worktree entries) and a test literal. The test keeps them in sync;
  a macro would cost readability. Only if many colors get added.

## Looked at, fine as is
- layout.rs: pure, well tested. `Layout::contains` allocates `panel_ids` per call (called in
  loops via `is_hidden`); fine at a handful of panels.
- git.rs `git()` command layer and `with_context` / `push_gap`: complex but pure and tested.
- agent_hook.rs, agent_task.rs: self-contained, no gpui. `agent_hook::handle`'s per-pid temp
  file is deliberate (concurrent hooks), so it isn't merged with `state::save`.
- link.rs, markdown.rs: pure. `link::resolve` and `markdown::link_target` look alike but have
  different trust rules (terminal paths go anywhere; Markdown links are relative to the file).
- palette.rs: manual `Clone` for `Command` is needed (`Box<dyn Action>`).
- status.rs, icon.rs, tooltip.rs, panel.rs: small and clear.
- text_input.rs `Element` impl: shapes text in both measure and prepaint, as gpui's example.
- terminal.rs: `process_cwd` / `process_args` / `tcgetpgrp` unsafe blocks are justified.
- `Workspaces` saving on every notify (`observe_self`): debounced and compared with the last
  JSON, so cheap.
- `Workspace::with_shell` / `with_claude`: a few duplicated lines, not worth a parameter.
- Test-only pub accessors (`removal_shown`, `pulsing`, `heading`, `visible_lines`,
  `screen_text`, `Messages::last`, ...): the UI tests need them.
