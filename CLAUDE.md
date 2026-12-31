# Plex

Desktop app (Rust + [gpui](https://www.gpui.rs/)) for working on coding tasks with an AI agent.
Goal: give IDE-level, precise control over agent-generated code — embedded terminal,
git diff view, interacting with the diff (accept/reject/edit hunks), etc.

## Commands

- `make up` — run the app
- `make test` — run all tests (UI tests live in `tests/`); each test binary stopped after
  `TEST_CAP` seconds (600), naming the tests still running (`scripts/capped-test`)
- `make lint` — clippy with `-D warnings`
- `make fmt` — format
- `make quick` — fmt check + lint, plus one test file with `TEST=<file>` (capped at 300s); while working
- `make check` — fmt check + lint + all tests; run once at the end, on the final commit
- `make release` — optimized build
- `make install` — release build installed as `~/.local/bin/plex` (`BIN_DIR=` for another folder)

## Layout

- `src/main.rs` — app entry, opens the main window
- `src/lib.rs` — app-wide actions/keybindings (`init`), module wiring; `IN_TESTS` (unit tests,
  or tests/ through the `test-support` feature): the real gh / claude / acli / zed /
  osascript / ioreg are never run
- `src/workspaces.rs` — root view: several workspaces; a rail on the left to add/switch them that
  expands into a resizable sidebar listing each workspace's panels: first its Workspace Agent
  (always listed), other workspace-level panels and the Tasks section heading over each task
  as a block (with their state, its panels, then its agents' worktrees as under their repos,
  their branches without the task id prefix, a line along them), a "New task…" row with Jira /
  PR buttons, the PRs section (`workspaces/prs_section.rs`: tracked PRs and stacks, a row each
  with its branch, changes, PR badge or stack button expanding to its parts (a click on the
  row opens its `TrackedPrView`), related task /
  worktree, its agent (a chip, its live line / "Needs you" under the row, answered from there
  as Workspaces emits `AnswerClaude` / `FocusAgent`), Update from main, Ask agent… (an inline
  box under the row), Pull, "⋮" menu (Open overview, Open PR, Ask agent…, Make a task…, Show
  on canvas, Stop tracking); "+"
  Add from GitHub, "Remove merged"), then a divider and the Repos section heading (its "+" adds a repo) over each repo
  (its heading: its own checkout's branch against origin, `diff_counts::render_head`)
  and worktree, each with an "Open:" row of panel-type icons (compact view: panels as a row of icons, actions in "⋮" menus on the
  headings; a worktree heading's diff counts, PR badge and stacked PRs as one stack button); a task in a chain has a link icon opening its Chain panel; task, repo and worktree headings collapse (chevron); status bar at the bottom; in canvas mode
  (the shown workspace's) no sidebar: a burger at the top right with its menu (leave canvas
  mode, add a task or PR (the task search), New task, notifications with the unseen dot,
  settings, switch workspace); the canvas' own menu is `canvas_view.rs`'
- `src/state.rs` — saved session (window, workspaces with their id and tasks, panels, tabs with
  their layouts, review comments, collapsed sidebar headings, tracked PRs with their
  walkthroughs, a tracked row's panels (`TrackedPr` / `TrackedWalkthrough { row }`); an old single `layout` loads as one tab) as versioned serde
  types (canvas mode and its canvas per workspace, its PR nodes: format 9, its repo nodes: 10, nodes
  taken off remembered with their size: 11, its selection: 12, its tasks' flows: 13, its lead nodes: 14); loads and atomically writes
  `state.json`; `read_versioned` / `JsonFile` + `Saved`
  (debounced background save, quit flush) shared by every saved JSON file; no views
- `src/paths.rs` — home folder, app data folder (`~/.plex`), working dir, folder names, `~`
  shortening, shell quoting; no gpui
- `src/notifications.rs` — `Notifications` entity: the last 20 notifications (an agent needs
  you, a plan to review, what a task's lead says through `notify_user`) tagged with their
  workspace and what they open, a task's new one replacing its unseen one of the same kind,
  seen flags, macOS banner (`osascript`); in memory; drawn by `workspaces.rs` as the bell's
  dropdown
- `src/status.rs` — `Messages` entity: errors/warnings/info tagged with their workspace; drawn by
  `workspaces.rs` as the bottom status bar + popup
- `src/config.rs` — workspace config files (`<name>.plex.json`): parse, id / path / data-dir
  checks, `ws-<id>/` data folder + lock, starting state from the config's panels, writing a
  new config ("Save as config…", generated id) and updating its `repos`; no gpui
- `src/launch.rs` — what a launch opens: the session in `~/.plex` (with the config workspaces
  it links to) or one config's workspace, locked for the process; `open_loaded` also opens
  configs from the UI; no gpui
- `src/workspace.rs` — one workspace (a group of repos): title bar (name + config path or
  "Session", then the tab strip: switch, rename (pencil, double-click or right-click menu),
  close, "+"; a tab shows the icons of its panels' kinds, `tab_icons`; then the buttons,
  ending with the notifications bell and its unseen dot; the canvas mode button, ⇧⌘K: then
  the canvas instead of the title bar and tabs, `workspace/canvas_mode.rs`), panel headers with their type's
  icon, tabs
  (`Tab`: name + its own split tree; a panel is in at most one, hidden when in none; `tab_of` /
  `tab_panels`), renders the
  active tab's split tree, panel drag/drop (also onto a tab), the panel "⋮" menu (move to
  tab; close and stop an agent), divider resize, new/close actions (⌘W hides an agent panel); the panel popup (a new panel
  once the active tab shows `POPUP_AT_PANELS`: "Keep as panel", Esc / backdrop hides it); a tab's task link (`open_task_in_tab` gathers a
  task's panels into its tab, where the task's new panels then open; `tab_for`) and status
  dot (`tab_status` / `tab_status_text`: the agent statuses of its panels, as their own dots);
  the workspace Claude (own folder in `~/.plex/workspaces/<id>`, repos added); its repos' own
  checkouts looked at against origin every 30 s, fetched every 2 min (`watch_heads`,
  `refresh_heads`); tasks (folders,
  making one, archiving / unarchiving one (`archive_task` / `unarchive_task`), finishing one or
  a chain's at once (`finish_tasks`, the worktrees to remove given; "Finish chain…":
  `chain_finishes`, `start_finish_chain`; the Tasks panel's bulk actions: `do_tasks`, Finish
  as `start_finish_tasks`), their lead Claude, plans, walkthroughs, starting agents in worktrees,
  their walkthrough's run (`generate_walkthrough`: its panel opened right away, generating,
  next to the node it came from and in the task's flow, `open_generating_walkthrough`; a
  failed / stopped run said there, `walkthrough_failed`),
  `status.json`, a PR task: "Continue from PR" (`continue_from_pr`), picking its PRs with a
  warning for a branch another task works on, checking their branches out as its agents');
  editing a task not started (`change_task`: the Task panel's Edit and the workspace Claude's
  `update_task`; a to-do one waiting on a running chain's task queued: `queue_if_joining`); task dependencies (Blocked asks before Start / Run: `start_or_confirm`; `run_chain` /
  `stop_chain`, queued tasks run as a lead says done; Add to chain…: `start_add_to_chain`
  opening the Task panel's picker, `add_to_chain` for the task picked; new agents start from a dependency's
  branch, `base_branch`, saved as the agent's `base`; the lead's `CLAUDE.md` lists them;
  `tasks.json` for the workspace Claude; a dependent agent's PRs stacked on the dependency's:
  `stacked_on` for its PR panel, `pr_chain_of`, `ask_agent` sending it follow-up work; the Chain
  panel of the chain a task is in, `open_chain` / `refresh_chain_views`); `sidebar_groups` (which panels the sidebar lists where: loose, per task with its agents'
  worktrees, per repo and worktree; which headings are collapsed, `toggle_collapsed`)
- `src/workspace/requests.rs` — the workspace Claude's requests (`task_mcp::Request`, taken
  by `watch_proposals`): a chain of proposals with taken ids remapped, update, accept /
  discard (`do_tasks`), start (a blocked one refused, no confirm), run chain, open; each by
  `TaskAction::of`'s rules, answered per task with its final id, what was done or why not
- `src/workspace/repo.rs` — a workspace's repo (any folder) and its worktrees, reloaded when its
  git dir changes; adding/removing repos
- `src/workspace/config_file.rs` — a workspace opened from a config: its source, saving itself
  in the config's data folder when in the session window, writing its repos back to the
  config, "Reload config"
- `src/workspace/tracked.rs` — a workspace's tracked PRs (`tracked_prs`): tracking the PRs
  Plex makes (looked up by branch first) and those picked for a task, the PR picker as a popup
  ("Add from GitHub"), grouping rows by a stack found on GitHub, untracking, where each is
  checked out, its task, its "Update from main" plan (`tracked_plan`, in `stack_plans`);
  "Ask agent…" (`start_ask`, its box, `ask_tracked`: each branch's worktree checked out in the
  background, Claude started in the top one's with its brief, saved as the row's agent;
  `tracked_agent` / `tracked_live`; the checkout shared as `check_out_branches`), "Make a
  task…" (`task_from_tracked`, as `pick_prs`); its panel (`open_tracked_view`, closed on
  untracking), its folder (`tracked_dir`: `prs/<row>`) and walkthrough
  (`generate_tracked_walkthrough`: branches checked out, `status.json` written, then
  `start_walkthrough`; refusals on the panel)
- `src/tracked_pr_view.rs` — tracked PR panel: a tracked PR or stack's overview, reading the
  workspace as it draws: header (repo · top branch, PR badge / stack button, Open on GitHub,
  Update from main + its run, Pull), a row per PR bottom first (badge, branch → base, title,
  changes, where it's checked out, its worktree's panels: `task_view::open_button`), its agent
  (`render_live`, its own "Ask agent…" box: `AskTracked`), "Changes" (Walk me through /
  Walkthrough / Generating…); `tracked_part` for badges and popovers
- `src/tracked_prs.rs` — tracked PRs (docs/GITHUB.md, "Tracked PRs"): what's saved (`Tracked`:
  one PR or a stack bottom first, of `TrackedPr`), adding with grouping (a PR stacked on /
  under a tracked one joins its row; `group_stack` for a stack found on GitHub), removing,
  finding; a row's agent (`agent`: its worktree, kept when rows merge) and its brief
  (`ask_brief`: the PRs, a stack's worktrees and rules, the user's instruction); its
  walkthrough and page, its folder's name (`folder_name`), each PR's base in it (`base_of`),
  its `status.json` naming its PRs as agents (`status_json`, `walk_name`); no gpui
- `src/workspace/worktree_menu.rs` — adding/removing worktrees: the sidebar's "New worktree" box
  and the removal confirm popup (create/remove in the background)
- `src/canvas.rs` — canvas mode's data (pure, no gpui, unit-tested): nodes (`Item`: a task,
  a task's lead (`Lead`, hidden its agents hang from the task again), an agent by its worktree, a panel, a PR by repo folder + branch, a repo by its folder) with their position and
  the node they hang from (a stack's PR nodes each from the part below, `stack_up`: a column,
  bottom lowest; moving, selected and removed as one: `group`, with descendants `family`; a
  selection's: `groups_of`; what a marquee's `Rect::spanning` touches: `nodes_in`; Compact
  selection: `compact`, the nodes at their kind's size, related ones grouped (nodes in
  columns by depth, parents left, then panels) and packed in rows by `pack`; several task
  areas stacked in the task list's order, the other nodes in a row under them; the saved
  selection (`selected`); Align / Distribute over the groups' drawn rects (Align lines them up as a column / row with a gap, `line_up`): `arrange`,
  `Arrange`; a chain's task nodes compacted and laid out again as its grid: `compact_chain`; Select related:
  `related`, its ancestors, family and the linked nodes the workspace finds, `canvas_related`),
  tasks' flows (`Flow`: a task node and the nodes laid out with it, `start_flow` / `join_flow`;
  `flow_layout` over `Rank`s: the task, its lead, its agents, their PRs left to right, each a
  column, then the panels opened from them (`adopt_panels`, each right of its node) (an agent joining under its lead hangs from it);
  `frame` around them; `lay_out`: every flow laid out from its origin (`flow_origin`: its task node, less the task node's own offset once moved alone), then what's in a
  frame's way pushed right out of it as a whole, chained, a dropped flow pushed by the others;
  `with_flows`: a flow dragged whole (by its frame label); its nodes put by hand, the task node too
  (`Flow::placed`, an offset from the flow's origin: `place_by_hand` after a drag, resize, Compact
  or Align / Distribute, `reset_flow_layout`) kept there, the rest laid out past them; its done nodes on its trail (`Node::trail`: `TRAIL_W` ×
  `TRAIL_H`, its rect so the layout reflows; `set_trail`, the ones opened again kept in
  `Flow::opened`: `open_trail`, `trail_opened`); `preview`: where ghost nodes would go and what they'd
  push, the canvas unchanged), the
  camera (screen ↔ world, zoom around a point, centering, fitting, panning just enough to
  show a rect, `revealing`, its eased move), the node nearest a point (`nearest`), placing a
  child right of its parent under its siblings, descendants, a chain's task nodes linked by
  their dependencies (`dependency_edges`; stacked agents' nodes: `agent_dependency_edges`) and put on as a grid, a row per depth and a column
  per branch side by side (`chain_grid`), those there staying (`add_chain`), a task with a flow
  taking its frame's room (`place_chain`, `chain_unit`; View chain places the ones it added
  again once their flows started), nodes taken off remembered whole (place, size, content size; a place given,
  where the menu was, beats the remembered one: `add`), resizing a
  node by its sides (a stack's PR nodes together) (`resize`, `Sides`, a minimum per kind) and its content
  size apart from the zoom (`set_scale`, 50–200%), how much a node shows by its size and its
  content (`fitting` over each level's height: a level from the one before's plus
  `LEVEL_PEEK`, clipped until it all fits, a `Hint` naming the next in the room left, its
  `Fitted` full height; shared: a task node's `task_level` over a
  `TaskFit`: compact, status, worktrees, buttons, description, full; a PR node's `pr_level`
  over a `PrFit`: compact, title, details, actions, description, full (an open PR's edit
  form); an agent node's `agent_level` over an `AgentFit`: compact, live, worktree, buttons,
  full; a lead node's `lead_fit`: compact (its `LeadStatus` pill) at its default size, else
  all of it (its body scrolls; not by its content, which changes as the lead works); a repo node's `repo_level` over a `RepoFit`: compact, worktrees, buttons, full; each
  from the height its rows, lines and buttons take; a Claude panel's node (`Node::claude`,
  `set_claude`: its own `CLAUDE_DEFAULT` / `CLAUDE_MIN` size) by `claude_fit`: compact, full
  (its body scrolls, never growing), and its overlays outside its rect, never in its size or
  the layout: the deck (`claude_deck`: 2 cards, a 3rd and more peek when pointed at), bubbles
  (`claude_bubbles`, `CLAUDE_BUBBLES` of them before "Show N earlier", each sliding out of
  `claude_bubble_from`, `claude_stagger`) and prompt box (`claude_box`); their moves eased
  (`ease_out`, `Tween`)), bounds, edges' bezier curves
  (top to bottom between nodes one over the other), dropping stale nodes and remapping restored panel ids
- `src/canvas_flow.rs` — where a task's flow on the canvas is (pure, no gpui, unit-tested),
  from `canvas_ports::Facts`: which of its nodes are done and shrink to its trail (`trail`: a
  lead watching its agents, an agent done once review starts, a reviewed Task diff, a merged
  PR; never a waiting node), the nodes it's at (`active`: the suggested set's waiting node)
  and what Follow shows of them (`follow_rect`: with the end of the node before;
  `follow_camera`: between the rail and the narration), its `Stage` on the rail (`rail`) and
  a line on what's happening (`narration`, its `Tone`); with several flows, the focused task
  (`focused_task`, from the focus history), what's dimmed (`dimmed`: other tasks' nodes but
  their waiting ones), how much each wants the user (`attention` → `Attention`, the task list's
  order: `by_attention`; `waiting_who`) and the edge pointers' pills (`pointers`: side toward
  an off-screen node, stacked along an edge, clear of the task list)
- `src/canvas_ports.rs` — canvas mode's next-step ports (pure, no gpui, unit-tested): for a
  task's flow (`Facts`: its state, who asks what, its agents' PRs and PR steps, review comments,
  its Task diff's node), which nodes wait on the user, each with its ports (`ports` → a
  `Ports` per waiting node: an open / closed PR's, a done agent's own, the task-wide ones once
  on the Task diff or the last done agent; one `Suggested` port across them, `suggested`; label,
  each `Port` with title, what it does, `PortKind` suggested / normal / alternative, loses work,
  answers a question, a text box's placeholder, its `PortAct`, the `Ghost`s it would add), from
  `TaskAction::of` and the existing rules
- `src/canvas_view/ports.rs` — the ports as drawn (`DrawnPorts`, `lay_out_ports`), drawn as
  their waiting node's rail's first bubbles (`action_rail.rs`); hovering one draws its ghosts
  where `Canvas::preview` puts them and what it'd move (`port_preview`); a text port's box with
  Send (Esc cancels); picking one runs it (`pick_port`); Enter runs the focused task's
  suggested port (`run_suggested`)
- `src/canvas_view/claude.rs` — a Claude panel's node: header (spinner / status dot, its role,
  `status_text`: "Working · 14s", "Needs you", "Answered · N earlier"; Clear / Compact context
  buttons, off while it works, Clear asking first in the node: `render_context_buttons`,
  `render_clear_confirm`, also its menu's rows), its last prompt, its live
  work (what it's on, the turn's steps ticked off) or latest answer as Markdown, scrolling (one
  `ScrollHandle` each), "Needs you" answered in place (`render_live`); compact the first line;
  paths, relative links and task ids in its text (prompt, work, answer, bubbles) clickable
  (`claude_links`: the file in a File panel / the task's node next to it; found paths
  resolved in the background, `resolve_claude_files`);
  its earlier turns as a deck behind it (`render_claude_deck`, peeking more with the pointer on
  the node), fanned out when the pointer's on the deck into bubbles above it (`#n` +
  `transcript::summary`; the last 3, "Show N earlier" for all, scrolling), sliding out
  animated, one opening with its whole prompt and answer (click / Esc), and a prompt box under
  it fading in (`TextInput`, multi-line, growing to 6 lines: Enter `send_to_claude` as one paste, Shift+Enter a new line; a slash command sent when it
  needs no picker, `workspace::sendable_command`, else its note with "Open in panel",
  `needs_terminal`; Claude Code's suggested prompt as its placeholder with a "Tab" chip, Tab
  filling it in, dropped once typed over: `offered`), drawn over every node (`render_claude_overlays`); the pointer hit-tested against
  each node's parts as drawn (`Zones`, `claude_pointer`; its node and deck by hitboxes drawn
  over them, `claude_hitboxes`, so a node on top keeps the pointer off it), the `COLLAPSE` delay, the open
  bubble and the moves (`Tween`s) per node in `ClaudeUi`, in memory
- `src/canvas_view/action_rail.rs` — a node's action rail (any node but a plain panel and a
  trail node): a line down its right edge, always there (amber while it waits, the suggested
  dot blue), one dot at rest, its dots sliding out of it while its node is pointed at or
  selected (`canvas::rail_shown` / `rail_dot_places`: up to 5, else the first 3 and last 2),
  drawn in its node's frame with a hitbox (a node on top keeps the pointer off it:
  `render_rail`); pointed at for `RAIL_OPEN_DELAY`, its actions fan out of
  their dots as bubbles one after another (`canvas::rail_dots`, `rail_bubbles`, `stagger`; over
  every node, `render_rails`): a waiting node's ports (label, "or" over alternatives), then its
  "⋮" menu's rows (`menu_items` but a Claude node's Clear / Compact context, its header's:
  `rail_rows`; run by `run_from`) grouped by pure `group` / `grouped` (Now, Open, Git, Manage,
  Danger in red; `entries`); `canvas::RAIL_SHOWN` at a time in a window
  (`canvas::RAIL_WINDOW_H`) the wheel scrolls, "↑ N above" / "↓ N more" hints over and under
  it, an open box scrolled into it; a click on the rail keeps them out (`pinned`, also Tab:
  `tab_into_rail`); folded `RAIL_LINGER` after the pointer left (`rail_pointer`, not while a
  box is typed in or kept out), by Esc, a click on the canvas or an action run (then out again
  only once the pointer came back); text actions (`text_box`: Ask agent… / Ask lead…) open
  their box in place, also from the "⋮" menu (`open_rail_ask`); per node in `RailUi`, in memory
- `src/canvas_view/attachments.rs` — files on Claude and agent nodes: a prompt's images
  (`transcript::Image`, made gpui's once: `Images`) as thumbnails, files as a row
  (`render_files`: images as thumbnails, others as chips opening a File panel, an × each in a
  Claude node's box: `CanvasView::claude_attach` / `claude_unattach`, sent with its text by
  `claude_send`), those an agent's node pasted into its Claude's terminal
  (`Workspace::canvas_drop_paths`, `claude_dropped`, until a prompt after them is read: the
  node's `render_dropped`), an image's preview over the canvas
  (`Preview`, a click or Esc closes it)
- `src/canvas_view/attention.rs` — the task list docked at the canvas' top left (every task
  with a flow, waiting first, its dot: asking pulsing amber, waiting amber, working blue, done
  green) and the edge pointers' pills for off-screen waiting nodes; a click on either:
  `Workspace::canvas_go_to_task`
- `src/canvas_view.rs` — canvas mode's view: the focused task's flow whole, others' frames and
  nodes dimmed (`DIM_OPACITY`, `dim_of`) but their waiting node, amber; a trail node
  (`render_trail`: kind icon, title,
  status dot, expand button, dimmed; a click opens it; an opened one's collapse button under
  its "⋮"); the focused task's stage rail at the top and narration at the bottom left
  (`render_stage`), the zoom bar's Follow toggle; a lead node (`render_lead`, `lead_node_level`:
  "Lead" and its status pill, then a body that scrolls (the wheel scrolls it while it
  overflows): its live line answered in place, last progress notes, a card per plan agent
  marked "changed" (a click shows all of its brief, `render_plan_card`), the plan's note, each
  part folding (`lead_section`), and a button to its Claude; while it needs you an
  amber border and a dashed amber edge into it; "⋮" Open in panel: `Workspace::open_lead`; the
  task node's "Lead" adds / focuses it); each task flow's dashed frame with its `id · title`
  behind the nodes (`render_frames`; brighter for the focused task's flow, others dimmed; its
  label a handle dragging the whole flow, `press_frame`, a double-click fitting the frame in view,
  `Workspace::canvas_focus_frame`), the flows laid
  out again when a drag or resize ends (`dropped`; a flow's node dragged alone stays where
  dropped, `Canvas::place_by_hand`; "Reset layout" on the task node's menu); the dot grid and edges (moving dots for a working
  agent's, the permission color for one that needs you; dashed dependency edges between task
  nodes and between a stacked agent's node and its stacked-on agent's, with a stacked agent's
  moved / merged base as a warning on the agent edge's middle, else the task edge's, else over
  the lone task's (or agent's) node (`render_chain_warnings`), checked in the background
  (`check_moved`), its menu: Ask agent to merge / rebase, Retarget, Chain panel), task / agent / panel / PR / repo nodes (a PR
  node richer as it's resized (`pr_node_level`): badge (opening its page), repo · branch →
  base, state; title; changes, worktree, its tracked row's agent answered in place (top node);
  its buttons (`pr_buttons`: a tracked row's stack-wide ones on its top node only, with its
  update run and walkthrough state, `render_pr_status`; and a task agent's Create PR run in
  place: `render_pr_action`); its description as Markdown (Show more); an open PR's `PrEdit`
  form, kept per node (`pr_edit_of`); a tracked row's "Ask agent…" box (the sidebar's,
  `render_ask_input`) on its top node at any size; its menu: Open in panel (a tracked row's
  overview), PR panel, GitHub, Update from main, Pull, Pull all, Ask agent…, Walkthrough,
  Make a task…, Stop tracking: `pr_actions`; a task agent's PR's, its agent's PR rows:
  `agent_pr_items`; the real
  panel's view (a Claude panel's as a Claude node, `canvas_view/claude.rs`, unless "Open in
  panel" shows it raw, its header's button back); an agent node richer as it's resized (`agent_node_level`): status dot,
  name; what it's doing or "Needs you" answered in place; its worktree's row (PR badge
  opening the PR node, Pull when behind origin's, Remove worktree… when removable:
  `remove_worktree_button`); its panels' buttons and PR action; its todo item and work summary
  (Show more); its menu: its panels, PR on canvas, what its Chain panel line offers about its
  PRs (`agent_pr_items` over `chain_view::pr_rows`, run by `run_agent_pr`: Split, Create PR /
  stacked PRs / Link as stack, Retarget, Ask agent to merge / rebase), Pull, Remove worktree…; a task node richer as it's resized: its agents' status, their
  worktrees' rows, with their panel buttons and the task's actions, its summary (Show more),
  a button to the Task panel; each agent's line with a "⋮" opening its agent node's menu,
  its panels next to the task's node; text wrapped to the node; a repo node richer as it's
  resized (`repo_node_level`): its name with its own checkout against origin
  (`diff_counts::render_head`); its worktrees with changes, Pull, PR badge (opening the PR
  node), stacked PRs button (`stack_parts_button`), stack behind its base and Remove worktree…
  as the sidebar heading's;
  each worktree's panel buttons; its checkout's latest commits, each opening its diff in a
  Diff panel next to it; the "New worktree" box at any level while open; its menu: New
  worktree…, Remove worktree <name>… per removable one, Remove from workspace…); their text
  selectable (`selectable_text`: an agent's live line, todo item and summary, a task's
  summary, a lead's live line, notes, plan note and briefs, a PR's title and description, a
  repo's commit subjects, a Claude node's prompt, work, answer and open bubbles; a press on a
  character selects, beside it or on the header drags the node), their "⋮" / right-click menus (with the node's content size;
  "Copy text": the node's main text, `node_text`;
  "Select related" while it has related nodes: `menu_items`, also its rail's bubbles; Ask
  agent… / Ask lead…, text actions opening their box on its rail; a task's actions as its Task
  panel offers them (`task_view::TaskAction::of`, `offered_task_actions`: Accept / Discard,
  Start / Run, Run chain / Stop chain, Pause / Resume, also its buttons on a big enough node;
  then the menu-only Edit (its Task panel's form), Finish task… (its panel with the finish
  confirm), Archive, Delete task… (confirm), Finish chain… (its confirm's node next to the
  chain, laid out again), run by `Workspace::do_task_action`), its Task
  diff, Task review and Walk me through / Walkthrough; "Open in panel": a PR's PR
  panel, a task's Task panel (and a chained task's "View chain" and "Chain panel"), an agent's
  Claude), an × at the top right of each node's header
  (`close_button`: its Remove from canvas / Hide / Close row, `close_row`; shown on the node
  pointed at or selected, always on a panel's header), resize
  handles on their sides and corners, a double-click on a node or panel header focusing it, selecting several (⌘-click toggles; a drag on the empty
  canvas draws a marquee, ⌘ adding to the selection; ⌘A every node, with the canvas itself
  focused; a click there or Esc clears it), dragging
  (a stack as one, a selection together; ⇧ with descendants), the selection's menu (right-click
  / "⋮" on a node of 2+ selected: Compact selection, Align / Distribute, Show agents: `selection_actions`, Remove N nodes), the selection bar docked at the bottom while
  any is selected (`render_selection_bar`: one node's kind icon and name, its menu's Focus /
  Remove / Hide / Close rows as buttons and the rest behind "⋮" (`menu_items`, shared with its
  menu), or "N nodes selected", Fit to selection, Compact selection (then fitted), Align / Distribute, Show agents, Remove N;
  × clears) and panning (Space + drag,
  middle-button drag),
  wheel / ⌘+wheel, F / 0 keys, zoom buttons, the canvas menu (`/`, a double- or right-click on
  the empty canvas; keys ↑ ↓ ← → Enter Esc: Workspace agent, New task, Jira task, Continue
  from PR, Add repo, then Tasks ▸ (Board: the Tasks panel there, or the open one focused;
  then the Tasks panel's filters, `Filter`) opening the task search with only that filter's
  tasks, its back row (Esc, Backspace in an empty box) returning to Tasks ▸, PRs ▸ adding a tracked row's PR nodes, then Add from GitHub… (the picked rows' nodes
  there: `canvas_add_picked`) and Remove merged, and Repos ▸
  adding a repo's node; a submenu replaces the rows, under a row going back; what it adds goes
  where it was opened), the task search (`CommandPalette`, `search_items`; tracked PRs too
  with All; each task row's `TaskAction::on_row` actions as icon buttons, run with the list
  left open, its rows rebuilt as the workspace changes: `refresh_search`; the burger's "Add
  a task or PR" opens it directly); reads
  the workspace as it draws and changes it directly. Zoom scales nodes and their contents'
  rem size (`Scaled`), times the node's own content size (a panel's header's − / % / +, ⌥= /
  ⌥− / ⌥0); a node past its compact level keeps its size, its hint at its bottom
  (`render_hint`); edges attach to nodes as tall as last drawn (measured as laid out); a
  panel's content draws from `PANEL_MIN_ZOOM` of the two (else a placeholder), and
  focusing a panel zooms to 100%
- `src/workspace/ports.rs` — a task flow's ports from the workspace (and its trail, Follow and
  stage: `canvas_sync_ports` shrinking its done nodes, `canvas_open_trail`; the focused task,
  `canvas_focused_task`: the latest node in the focus history that's in a flow;
  `canvas_follow`, the camera eased to its next step (`FollowStep`), never to another task;
  `canvas_stage` → `FlowStage` for the rail and narration; the task list's `TaskRow`s,
  `canvas_task_rows`, and the `Waiting` nodes, all of a task's, `canvas_waiting`; a port picked focusing its
  task, `canvas_focus_task_of`; a row or pill clicked, `canvas_go_to_task`: its task focused,
  the camera to its step): `canvas_ports` (the
  `canvas_ports::Facts` read from it, each set on its waiting node or its task's),
  `canvas_sync_ports` (missing flows started first, `canvas_ensure_flows`; a finished task's flow folded into its
  node), `canvas_run_port` (through the panels' paths: `do_task_action`, `start_agents`,
  `submit_to` the lead, `answer_claude`, `ask_agent`, `open_task_diff` joined to the flow,
  `run_pr_action`, `send_task_review`) and a PR's merge / close / reopen in the background
  (`canvas_pr_busy`)
- `src/workspace/canvas_mode.rs` — a workspace's canvas mode (tasks' flows: started on Start /
  Run or Show agents with the task's node there, `canvas_start_flow`, or once a started task's
  node is put there / the canvas shown or restored, `canvas_ensure_flows` (`Task::wants_flow`;
  also on each draw from `canvas_sync_ports`), its lead's node then its agents joining as they
  start, `canvas_flow_agents`; the lead's node added / focused,
  `canvas_show_lead`, its `LeadCard` (`canvas_lead`: status, live line, its last progress notes
  and plans proposed kept in memory, `canvas_lead_noted` / `canvas_plan_proposed`, `PlanCard`s
  marked changed since the plan before), an agent's PRs too; `canvas_lay_out` after nodes are added,
  removed or dropped, what moved sliding there, `canvas_slid`; `CanvasMode`: on / off, the
  canvas, the camera's move, the selection: several nodes, kept (and saved) in the canvas, the last clicked
  `canvas_selected`, `canvas_toggle_select`, `canvas_remove_selected`,
  `canvas_arrange_selection`, `canvas_show_selected_agents`; a short focus history (`canvas_note_focus`; its latest node in a flow is the focused task) of the
  nodes selected / focused: when the selected / active node is removed, hidden or closed, the
  one before it still there is focused, else the nearest, `canvas_refocus`; the view):
  toggling it, the cards' data (`TaskCard` with its `AgentRow`s, an agent as its Chain panel
  line sees it: `canvas_chain_agent`,
  `AgentCard`: its `TaskAgent`, live line, todo item, `PrCard`: `canvas_pr` (a tracked row's top node, stack worktrees, ask / walkthrough state), `RepoCard` with its `RepoWorktree`s and latest commits: `canvas_repo`,
  read in the background, again once its branch moved: `canvas_load_commits`), adding a
  repo's node or focusing it (`canvas_add_repo`; New task's form made a task: its panel closed, the
  task's node in its place, `canvas_form_made`; a task's, tracked row's or repo's node put
  where the canvas menu was is selected and panned into view, `canvas_reveal`), "View chain" as the chain's task nodes
  in their grid, a column per branch (`canvas_view_chain`, from `Workspace::open_chain` in
  canvas mode; the panel itself: `open_chain_panel`; laid out again as that grid for "Finish chain…": `canvas_lay_out_chain`), the dependencies and stacked agents its edges and warnings show
  (`canvas_dependencies`, `canvas_agent_dependencies`, `canvas_stacked`), a commit's diff next to it
  (`canvas_open_commit`), focusing / fitting / zooming, showing agents, adding a
  tracked row's PRs (`canvas_add_tracked`) or a task agent's next to its node
  (`canvas_show_agent_prs`), nodes first: a PR badge's `OpenPr` opening its PR node
  (`show_pr`, `canvas_open_pr`: a stack part's, "No PR yet" without one) and opening a task its
  node (`show_task`), next to the node clicked in (`canvas_opener`), else their panels, a PR node's overview ("Open in panel", `canvas_open_tracked`) / walkthrough next to it, a panel shown in canvas mode
  going onto the canvas next to the node whose menu opened it (`canvas_open_from`), else where
  the canvas menu was opened (`canvas_open_at`), else by its agent's, task's or repo's node
  (out of its tab; out of canvas mode back
  to a tab), hiding / closing panel nodes, saving and restoring the canvas; a Claude panel's
  node (`workspace/claude_node.rs`: `ClaudeCard` (`canvas_claude`) with who it is
  (`claude_role` → `ClaudeRole`: workspace agent, lead, dev, other; its header's `label`), its turns read on from its
  transcript in the background as its hooks report (`canvas_load_turns`, `ClaudeTurns`; another
  session's after `/clear`; Claude Code's suggested prompt read off its terminal after a Stop,
  `look_for_suggestion`), raw
  or not (`canvas_show_claude_raw`), its prompt box's text into its terminal (`send_to_claude`)); a PR node's
  in-place PR actions (`RunPrAction` / `RunFix` from the view)
- `src/layout.rs` — pure split-tree data (insert/remove/move/swap/resize panels, column presets); no gpui, unit-tested
- `src/palette.rs` — command palette (⌘P): search box + list over items `Workspaces` builds
  (panels, workspaces, worktrees, tracked PRs, actions; the canvas' task search too, its
  task rows with icon buttons on their right, `RowAction`, emitting `PaletteEvent::Act` with
  the list left open; `set_items` refreshes the rows keeping the query; `with_back`: a back
  row, Esc and Backspace in an empty box emitting `PaletteEvent::Back`); pure ranking `filter`
- `src/panel.rs` — `Panel`: type (`PanelType`: name, shortcut, icon) + title + any gpui view
  (`AnyView`) + focus handle. A new content kind is a new view and a `PanelType` variant.
  `SendText`, emitted by views to send text to an agent's terminal; `NewTaskFrom` (+ the
  `NewTaskFromSelection` action, ⇧⌘T), emitted by views to start New task with their selection
- `src/agent_hook.rs` — Claude Code hooks for agent panels: `plex --hook` writes the agent's
  status, current session, whether Claude quit, its activity (a line on the tool it runs), its
  todo list's current item, the questions it asks the user (`AskUserQuestion`) and its
  session's transcript path to a file the workspace watches, and each of its subagents' status to a file next to it; the
  `--settings` JSON; no gpui
- `src/claude_trust.rs` — `plex --trust-folder <dir>`, run in an agent's shell before Claude
  starts in the workspace's own folder: marks it trusted in Claude Code's `.claude.json`, its
  external `CLAUDE.md` imports allowed (only those keys, written atomically; a missing / odd
  file is left alone); no gpui
- `src/transcript.rs` — a Claude Code session's transcript (JSONL) as `Turn`s: each prompt
  (tool results, meta / command / sidechain lines and a compaction's summary skipped; its images decoded, the last turns' kept) with Claude's text after its last
  tool call, the turn's steps (`agent_hook::activity` lines, ticked off by their results),
  interrupted ones; `Reader` reading on from where it was (whole lines only, again from the
  start once shorter); `summary`: an answer's `TL;DR:` line or first sentence, Markdown
  stripped, capped; no gpui
- `src/subagent_task.rs` — what a Claude Code subagent's worktree (`agent-<id>`) was made for
  (its "subagent task", not a Plex task), read from Claude Code's
  `subagents/agent-<id>.meta.json`; no gpui
- `src/task.rs` — tasks (docs/TASKS.md): what's saved of one (id, title, summary, links,
  files, lead session, plan, agents, stage: proposed / todo / started, auto mode, the lead's
  and agents' work summaries, the walkthrough and its page, the PRs it continues: `prs` of
  `TaskPr`, an older single `pr` loading as one; an agent's stacked PRs, `stack`, the
  dependency's branch it started from, `base`, and its chain linked, `chain_linked`; the tasks it
  depends on, `depends_on`, whether its lead said done, `lead_done`, and queued by Run chain,
  `chained`; archived, `archived`, apart from the stage), where a task is (`TaskState`, its
  label / color in `task_view.rs`) and which can be archived (pure `can_archive`,
  `unfinished_dependents` refusing it) or finished (`can_finish`; a chain at once:
  `chain_finishes`), whether its canvas node gets a flow (`wants_flow`), the chain of PRs an agent's are stacked on (pure `pr_chain`; the dependency agent it started from: `base_agent`), editing, name rules (and making a folder name
  a valid one), agents' briefs (a PR agent's too, and its name: `pr_agent_name`; the branch it
  starts from, `base_note`; merging / rebasing onto it, `merge_base_brief` / `rebase_brief`), dependency rules (pure: `check_depends_on`, `is_blocked`,
  `waiting_on`, `chain`, `dependents`; queueing a to-do task waiting on a running chain's task:
  `waits_on_running`, `joins_chain`; Add to chain…'s picks, chains' last tasks first:
  `chain_targets`; "queued: runs after …": `queued_note`; the Chain panel's chain, dependencies first:
  `linked_chain`), a stack's rules shared with tracked PRs' agents (`STACK_ONCE`, …), copying files into its folder; no gpui
- `src/task_mcp.rs` — `plex --mcp`: the MCP server a task's lead gets (`propose_plan` writes
  `plan.json` for new agents (or a PR task's PR agents, `waiting` in `status.json`),
  `withdraw_plan` an empty one, `message_agent` writes
  `messages/*.json` (follow-ups Plex sends a started agent right away), `propagate_stack`
  writes `propagate.json` (updating a PR task's stack, run right away), `task_status` reads
  `status.json`, `notify_user` writes `notice.json`,
  `propose_walkthrough` checks its steps' anchors and writes `walkthrough.json` in the task
  folder), its agents get
  (`write_summary`, also the lead's, writes `summaries/*.md`; `report_progress`, also the
  lead's, writes `progress/*.json`) and the workspace Claude gets
  (`propose_task` writes `proposals/*.json` in the workspace's folder, its `depends_on` checked
  against the `tasks.json` Plex writes there; `propose_tasks` (a chain in one call),
  `update_task` (a to-do task depending on a running chain's task is queued, a proposed one
  not), `accept_tasks`, `discard_tasks`, `start_tasks`, `run_chain`, `open_task`
  write a `Request` into `requests/` and wait for Plex's `Reply` in `replies/`, `ask`), its
  `--mcp-config`; no gpui
- `src/jira.rs` — Jira through Atlassian's CLI `acli` (Plex keeps no credentials): finding it,
  the signed-in check, search / view args (JQL), their JSON, ADF descriptions → Markdown,
  errors; no gpui
- `src/jira_search_view.rs` — Jira search at the top of New task's form: checking acli,
  install / sign-in steps, search as you type; a picked ticket fills the form
- `src/pr_search_view.rs` — PR picker in New task's form ("Continue from PR"): checking gh,
  install / login steps, searching the workspace repos' open PRs as you type (forks disabled),
  picking several, Continue puts them in the form (`Workspace::pick_prs`); also the sidebar's
  "Add from GitHub" popup (`set_tracking`: Add tracks them)
- `src/task_diff_view.rs` — task diff panel: a collapsible section per agent of a task, each
  its worktree's `DiffView` in branch mode under a repo · branch heading with +/- counts;
  "Walk me through" (or "Walkthrough" once there's one, "Generating…" with Stop meanwhile)
- `src/walkthrough_job.rs` — generating a task's (or tracked PR's) walkthrough: `claude -p`
  in the task's (row's) folder with read-only tools and Plex's MCP server, in the background;
  dropping its `Job` stops it; no gpui (the prompt: `workspace::walkthrough_prompt`, over
  `WalkBranch`es)
- `src/walkthrough_view.rs` — walkthrough panel: a task's or tracked PR's walkthrough (its
  `Subject`), filled by `set_shown` with its `Branch`es; with none yet, "Generating
  walkthrough…" centered while one is (spinner, elapsed time, Stop: `set_generating`), else how
  the last run ended (`set_ended`: failed / stopped, Walk me through again); step by step: header
  (repo · file:lines · agent, Re-generate, Prev / Next, ←/→, step list), the step's Markdown
  explanation (only that for an overview step) over its code
  (pure `step_rows`: diff lines where it changed, file lines elsewhere), "code changed since",
  comments on diff lines into the worktree's `Review`, Ask (to the lead, or the tracked row's
  agent); then the changes no
  step shows (pure `uncovered`)
- `src/task_review_view.rs` — task review panel: a collapsible section per agent of a task, each
  its worktree's `ReviewView`; sends every section to its agent, or all to the lead
- `src/task_list_view.rs` — Tasks panel: the workspace's tasks with their state (and a PR
  task's PR badges, a link icon listing its dependencies and opening its Chain panel), filter chips (all, proposed, to do
  with blocked, active, paused, finished, archived: only there, not in All), its
  `TaskAction::on_row` actions per row (Accept / Discard / Start / Run / Run chain / Stop
  chain / Pause / Resume / Archive; Unarchive / Delete on an archived one), emitted as `DoTask`,
  a checkbox per row and a bulk bar over the list under filters with bulk actions
  (`Filter::bulk_actions`: Proposed Accept / Discard, To do and Finished Archive, Active
  Finish…; select all of `shown`, "N selected", the skipped count, clear), the selection in
  memory, cleared on a filter change, pruned to `shown` (`selected`), emitted as `DoTasks`
  (`Workspace::do_tasks`),
  a "+ New task" button opening New task's form, a Jira button
  opening it with its Jira search, a "Continue from PR" button with its PR picker;
  a clicked task shows in the Task panel next to the list when there is one
- `src/task_view.rs` — task panel: New task's form (Jira search to fill it in, or the PR
  picker and the PRs picked as rows (link, remove, a warning when another task is on the
  branch) over "What needs to be done?"; title, summary, links, "Depends on" (chips + Add list),
  dropped / picked files, id; makes a task to do, or Create and run; also edits a task
  not started yet), then the task: title with View chain (a task with dependencies or dependents: its Chain
  panel, `OpenChain`), Open in tab and a "⋮" menu (Edit, Finish
  task…, Archive (off while unfinished tasks depend on it) / Unarchive, Delete task…), state · agents, a controls bar (Accept / Discard (proposed), Start /
  Run (to do; Run: auto mode; a blocked one's Run chain / a queued one's Stop chain; in the "⋮"
  menu, a to-do one's Add to chain…: a picker of the tasks to run after, `JoinChain`), or Lead +
  Pause / Resume; which of these a task offers: `TaskAction::of`, shared with the Tasks panel
  and the canvas, `in_menu` / `on_row` saying where each goes; Finish chain… in the menu of a
  task whose chain can be finished at once, `TaskLinks::chain_finishes`), its dependencies and dependents as rows opening them, a "Changes" section (Diff, Review,
  Walkthrough), the lead's summary (a row of icons on its heading: its Claude, task diff,
  review, walkthrough) and plan (edit, start, discard), the agents started with their status, PR badge (refresh on
  their heading), next to it the stacked PRs button (highlighted once their PRs are made) and
  the stacked PR parts' badges, the chain of dependencies' PRs it's stacked on (stack button),
  "Task A's branch moved" / "PR merged" under it, a row of icons
  opening panels in its worktree (`OpenInWorktree`, as the sidebar's "Open:" row) ending with
  the PR action it needs run in place (Create PR / Create stacked PRs / Link as stack:
  `render_pr_action`, its failure with the fix under the row: `render_pr_failure`), and summaries
  (while the lead or an agent works: a live line on what it works on with its tool as detail;
  or "Needs you" with its question's options and a free answer box, or Allow / Deny for a
  permission, typed into its Claude: `AnswerClaude`), where the
  task is (planning … finished), and finishing (confirm with what removing the worktrees
  loses) / deleting it; the live line, PR badge and stacked parts' badges are shared functions
  (`render_live`, `render_pr`, `render_stack`) the Chain panel draws too; `OpenPr` names a stack part's
  branch
- `src/chain_view.rs` — Chain panel: the chain of dependent tasks a task is in
  (`task::linked_chain`) as one waterfall, top first: "Finish chain…" in its header while
  `task::chain_finishes` (`StartFinishChain`); a block per task (id · title, state,
  opening its Task panel), a line per agent (repo · branch, diff counts, PR badge or stacked
  parts, live line / "Needs you", a "⋮" menu: its Claude and panels, Split, Create PR / Create
  stacked PRs / Link as stack / Retarget run in place (`pr_actions`, a failure under the line),
  Ask agent to merge / rebase), between blocks what each agent is stacked
  on and whether that branch moved (`moved_bases`, in the background) or its PR merged
  (`base_warning`, also on the Task panel's agent row and the canvas' dependency edges; a
  linked stack's: GitHub rebases it, a note instead); what an agent can be asked or retargeted
  to about it, shared with the canvas (`base_asks`, `dep_status`, `retarget`; its menu's PR
  rows: `pr_rows`); set by the
  workspace (`open_chain_panel`; `open_chain` is "View chain", task nodes in canvas mode,
  one panel per chain, `refresh_chain_views`)
- `src/finish_chain_view.rs` — "Finish chain…"'s confirm, also the Tasks panel's bulk Finish
  (`PanelType::FinishChain`, not saved; `chain`: the task it's for, `None` for a list): the
  chain's tasks dependencies first, or the selected ones (`ChainTask`; those `task::can_finish` doesn't
  allow greyed, left as they are), each one's worktrees with what removing it loses and an
  "Also remove the worktree" tick (`ChainWorktree`), "Also delete the branches", "Finish N
  tasks" (`ConfirmFinishChain`) / Cancel; set up and run by `Workspace::start_finish_chain` /
  `start_finish_tasks` (both building it with `finish_confirm`) / `finish_tasks`
- `src/stack.rs` — stacked PRs (docs/GITHUB.md): a task agent's branch split into layers
  (default Logic → Tests → Docs & comments), each a part on the one below; what's saved
  (`Stack`: base, parts = layers with id, name, instruction, branch, empty, PR, the commit last
  pushed; each hunk's
  layer; whether it's linked on GitHub; old two-side stacks load as two layers), the layer
  operations (add, edit, move, split, merge, remove), the branch's hunks with content keys, the
  patch of chosen hunks, Claude's sorting prompt from the layers' instructions and its answer
  read defensively, building N parts with git plumbing in a temporary index (no checkout; empty
  layers skipped), pushing with a lease on each part's last pushed commit (refusing, in plain
  words, a part someone else pushed to, but not one GitHub only rebased / updated from what's
  below it: `leases`), restacking the parts above merged ones,
  rebuilding them from the branch as it is now (`rebuild`, after a merge up the stack); no
  gpui
- `src/stack_update.rs` — "Merge <base> up the stack" (docs/GITHUB.md, "Updating a stack from
  its base"): a stack's plan (`Plan`: repo, base, branches bottom first with their worktree,
  agent, split stack), whether its bottom branch is behind `origin/<base>` (`behind`), the
  checks before a run (`prepare`: fetch, a worktree per branch, no uncommitted changes, a
  branch only behind its remote one fast-forwarded, a diverged one refused; `Refusal` in plain
  words; the local base fast-forwarded when clean, `catch_up_base`), each step's merge + push (+ a split's rebuild,
  `merge_step`, `publish`; without the base: "Update the PRs above" of a PR task's stack), how
  each branch stands against the ones below (`states`: behind, uncommitted); no gpui
- `src/stack_updates.rs` — `StackUpdates` entity: the workspace's stack plans
  (`Workspace::stack_plans`: task chains, stacks found on GitHub), which are behind (checked
  in the background after a throttled fetch), the runs with each branch's step (merging,
  waiting on its agent, conflict, done, failed; a refusal on its branch's row, with "Ask agent
  to merge origin/<b>" for a diverged one), events the workspace acts on (confirm, ask an
  agent, open a terminal, save a rebuilt split, fetched); a PR task stack's out-of-date alerts
  (`alerts`, `render_stack_state`: behind / uncommitted below, the top's "Run the app from
  here" mark), its Task panel buttons (`render_stack_buttons`), auto updates; the "Behind main" +
  button / progress the Chain, Task and PR panels draw (`render`; a tracked PR row's run,
  `render_plan`) and the sidebar's warning icon (`render_behind_icon`)
- `src/split_view.rs` — split panel: a task agent's branch's hunks in a tab per layer (with
  files and +/− lines; Claude sorts the new ones), a resizable list of the tab's files left of
  them (click to scroll there), files collapsing one or all, the stack it makes drawn top layer
  first (files and lines per layer), where layers are managed ("+" to add, "⋮" to rename / edit instruction, split, merge, move, remove, with an
  inline form), "Move to ▸" a hunk or file to any layer, Split / Re-split building the stack
  (a new one on a dependency's branch for a dependent task's agent)
- `src/diff_counts.rs` — `DiffCounts` entity: each worktree's branch changes counted
  (`git::branch_counts`; a dependent task agent's since its dependency's branch, `vs_task`) and
  how far it's behind origin's (`git::behind_remote`, last fetch) in the background, shared by
  a workspace's Task, Chain and PR panels and sidebar, counted again as its agent works or once
  fetched; Pull / Pull all (`git::pull_ff`, bottom first, stopping at the first refused;
  `PullDone` to the status bar); the `3 files +120 −45` label and the "↓3" + Pull button
  (`render_behind`) they draw; each repo's own checkout against origin (`heads`,
  `refresh_head`, fetching when asked; `render_head`: branch, ↑ahead, ↓behind + Pull,
  uncommitted, on the sidebar's repo heading)
- `src/terminal.rs` — `Terminal` entity: shell in a PTY + emulated screen (alacritty_terminal);
  Claude Code's suggested next prompt off its screen (`prompt_suggestion`: dim text after `❯`
  on the cursor's row)
- `src/terminal_view.rs` — renders the terminal grid, maps keys/paste/scroll to PTY input, mouse selection + copy,
  New task from the selection; paths and task ids as links (`OpenFile`, `OpenTask`)
- `src/git.rs` — runs the `git` CLI: parses `git diff` output into typed lines (uncommitted,
  since a worktree's merge-base with the main branch or a dependency's, `BranchBase`, or one
  commit's), the latest commits (`log`), splices in extra
  context lines read from the working tree (or the commit), lists/adds/removes worktrees (also
  one on an existing branch, fetched from origin and fast-forwarded when only behind, or a new
  branch from another, `add_worktree_from`), whether a branch moved past `HEAD` (`lacks_commits_of`, any two refs:
  `ref_lacks_commits_of`) or is on a remote (`remote_has_branch`), fetching (one branch:
  `fetch_branch`), how far a branch is behind origin's (`behind_remote`; a checkout's branch ahead / behind
  / uncommitted, with the repo's default branch: `branch_sync`), pulling it
  fast-forward only (`pull_ff` / `fast_forward`, refused when dirty or diverged; a branch
  checked out nowhere: `fast_forward_ref`), merging (a
  conflict aborted) and pushing a branch (never forced); no gpui
- `src/icon.rs` — Lucide SVG icons embedded from `assets/icons/`, `icon(..)` / `icon_button(..)` helpers
- `src/tooltip.rs` — `Tooltip::text(..)` builder for `.tooltip(...)` on icon buttons
- `src/diff_view.rs` — diff panel: loads `git::diff` in the background, renders colored lines; watches the repo (`notify`) and refreshes on changes; line selection and inline review comments; expander rows to show hidden unchanged lines
  around hunks; folder picker to switch repo; a Commits list (latest commits on HEAD) to show
  one commit's diff under a header with a way back (no review comments there)
- `src/link.rs` — finds file paths (`path:line:col`) in terminal text and resolves them, and
  the workspace's task ids in it (`find_ids`); which found paths are files (`Files`); no gpui
- `src/file_view.rs` — read-only file preview panel (line numbers, highlighted line range, "Open in
  Zed"), opened by clicking a path in a terminal or via its file finder (⌘O, sidebar "Open:" row);
  Markdown files toggle to a rendered preview; selected lines can be sent, copied or made a task
- `src/markdown.rs` — Markdown parsed (pulldown-cmark) into flat blocks with styled text ranges,
  link targets, a text's clickable ranges (`link_ranges`); drawn by `markdown_view.rs`; no gpui
- `src/markdown_view.rs` — draws `markdown::` blocks (styles, clickable links); shared by the
  file preview's Markdown mode, the PR description's preview and the Claude node; their text
  selectable (`selectable_text`; each block's text under a `markdown-text-<block>-<cell>`
  selector), links opening on a click without a drag; with
  `Found` (off elsewhere) plain paths with their lines and task ids are links too
  (`markdown::link_ranges`, the paths once `link::Files` resolved them), also in plain text
  (`render_line`; `render_label`: not selectable, for a line that's a button itself)
- `src/selectable_text.rs` — `SelectableText` element (`selectable(id, text)`): a `StyledText`
  hit-tested through its `TextLayout` (right at any zoom); press + drag selects, double-click a
  word (`word_at`), triple-click all, a press on a character not reaching what's under it (a
  canvas node's drag), a press elsewhere clearing it; clickable ranges (`on_click`, or the whole
  text as its row's click: `on_click_all`) open on a click without a drag; one selection
  app-wide (a `Global`), ⌘C copying it (`CopySelection`, bound without a context so a focused
  view's own ⌘C wins; `selected_text`)
- `src/file_finder.rs` — file finder shown by the preview: search box over `git::files` with
  a pure fuzzy `filter` (subsequence, prefers file-name matches, runs, shorter paths)
- `src/review.rs` — `Review` entity: comments on diff lines for one repo (shared by diff and
  review panels), and finding them again in a refreshed diff; no rendering
- `src/notes.rs` — `Notes` entity: the app-wide saved notes / prompts (global, shared by every
  Notes panel), loaded from and atomically saved to `notes.json` next to `state.json`; no
  rendering
- `src/notes_view.rs` — Notes panel: list of notes with editable title / body, add, delete,
  copy, send to the agent's terminal
- `src/github.rs` — GitHub pull requests through the `gh` CLI: setup checks (installed, logged
  in, GitHub remote, branch), the branch's newest PR (also a light lookup without the
  checks), searching repos' open PRs (`PrHit`, with its setup check), create (pushing first)
  and edit; squash-merge (`merge_pr`: `merge_args`, refused in plain words by `merge_refusal`),
  close / reopen (`set_pr_open`); gh's stack extension: its check and `gh stack link` (args, exit codes); the stack
  a branch's open PR is in (`branch_stack`: GitHub's stacks API through `gh api`, else inferred
  from the open PRs' bases, pure `inferred_stack`); parsing; the repo's PR template, the branch's
  changes and the prompt for `claude -p` writing the description; no gpui
- `src/pr_status.rs` — `PrStatuses` entity: each worktree branch's PR (`github::branch_pr`,
  looked up when asked, in the background), and each stacked PR part's branch's, with the
  stack found on GitHub its open PR is in (`stack` / `branch_stack`, `StackFound` when it
  changed, `look_again` after linking), shared by a workspace's Task panels, sidebar and
  PR panels; the colored `#123` PR badge they draw; a stack's PRs as one button (layers icon +
  count) with a hover popover listing its parts (`stack_button`, `stack_popover`; a chain of
  stacked PRs across tasks as parts, `chain_part` / `chain_status`; a found stack's,
  `found_parts`)
- `src/pr_actions.rs` — making and linking a task agent's PRs, shared by the PR panel and the
  Task / Chain panels: setup steps with their fix command (`setup_step`), create a PR, a
  stack's missing PRs + link them (`create_stack`), link a chain, retarget (blocking
  functions); what's offered in place (pure `offered`), a whole in-place `Job` (`run`), and
  the `PrActions` entity running them in the background (running / failed per worktree;
  `RunPrAction`, `RunFix`, `Finished` saved by the workspace as the PR panel's events)
- `src/pr_edit.rs` — a PR's title / description / Generate instructions boxes (`PrForm`),
  Generate's job (`describe`: the branch's changes, template, `claude -p`), the bordered box
  (`boxed`), shared by the PR panel and the canvas' PR nodes; `PrEdit`: an open PR's edit
  form on a PR node (Update via `gh pr edit`, `Edited` to look it up again; Generate)
- `src/pr_view.rs` — pull request panel for a worktree's branch: the missing setup step with
  how to fix it (copy, run in a terminal, "Check again"), else the create form (under a line
  on a merged / closed PR) or the open PR's title and description to update (`pr_edit`'s
  boxes); Generate
  (description by Claude Code, optional extra instructions), a hint without a PR template;
  the description toggles to a Markdown preview; for a task agent, "Split into stacked PRs";
  once split, the stack view instead: the built parts bottom first, one per layer (branch →
  base, PR badge, a PR whose base changed and Update retargeting it, title, collapsed
  description: raw / preview, Generate, Update), "Create stacked PRs" making the missing PRs
  and linking them all (`gh stack link`; the extension's install step, "Link as stack" to
  retry), linked state, Re-split, Restack (unlinked, the parts above the merged ones), a
  warning when a part's PR has commits Plex didn't push; for a dependent task's agent
  (`StackedOn`), "Stacked on task A's PR", the form merging into A's branch (Create refused
  while it isn't on GitHub), Link as stack for the chain, and when A's branch moved or its PR
  merged, Retarget (pure `retarget_to`) and asking the agent to merge / rebase (`AskAgent`);
  for any other PR in a stack found on GitHub, its stack button (`set_found_stack`); its setup
  steps, create / link / retarget work is `pr_actions`'
- `src/usage.rs` — what the Plex process itself uses: CPU time (`getrusage`), memory footprint,
  GPU time (Apple silicon, parsed from `ioreg`), usage between two samples; no gpui
- `src/usage_view.rs` — status bar readout of `usage`, sampled every 2s in the background
- `src/review_view.rs` — code review panel: lists a repo's comments with their lines, editable
- `src/theme.rs` — `Theme` global: every UI color (views read it in `render` via
  `Theme::get(cx)`; the canvas' task frames: `canvas_frame`, `canvas_frame_focused`,
  `canvas_frame_label`; selected text in canvas nodes and rendered Markdown: `text_selection`), the `COLORS` list the settings panel shows, `settings.json` load/save
- `src/settings_view.rs` — settings panel (⌘,): each color with swatch, usage note, hex box,
  reset
- `src/text_input.rs` — `TextInput` entity: editable text box (cursor, selection, word/line motions,
  clipboard, IME, wrap + max lines); used by the diff filter, inline comments and review panel
- `tests/` — UI / e2e tests (gpui `TestAppContext`); `tests/common/mod.rs` has shared helpers;
  they never run the real external CLIs (`IN_TESTS`): a test needing one scripts a fake and
  sets it by path (`set_gh_program`, `set_claude_program`)
- `scripts/capped-test` — cargo's test runner in `make test` / `check` / `quick`: one test
  binary in its own process group, stopped after `TEST_CAP` seconds, listing unfinished tests
- `docs/CHANGELOG.md` — log of changes
- `docs/BACKLOG.md` — ideas, todos, known issues
- `docs/WORKSPACE_CONFIG.md` — how workspace configs work (session vs config workspaces, data
  folders, links, locks), then their design
- `docs/TASKS.md` — workspace Claude and tasks with their lead (built), then the plan: Tasks (lead +
  agents across repos) and config setup mode (cloning repos)
- `docs/GITHUB.md` — GitHub integration: options considered (gh CLI chosen), setup checks,
  create / edit flows, merging / closing from the canvas' ports
- `docs/REFACTORING.md` — refactoring backlog: simplifications and bugs found in review, each
  with where it is and which feature work it fits

## Rules

### Simplicity
- Write super simple, straightforward code. Solve the current problem first.
- No abstractions "for the future": no trait/generic/config layer that covers a single
  use case. Introduce an abstraction only once it unifies several *existing* cases.
- Prefer plain functions and concrete types; avoid indirection that isn't paying for itself now.

### UI
- Icons are Lucide SVGs: add the file to `assets/icons/` (same pinned version) and an entry in
  `icon.rs`. Use `icon_button(..)` for clickable icons.
- No color literals in views: use a `Theme` field (`let theme = Theme::get(cx);` in render),
  or add a new one to `theme.rs` with an entry in `COLORS` saying where it's used.
- Every icon-only button gets a tooltip (`.tooltip(Tooltip::text("..."))`), including its
  shortcut if it has one.

### Canvas nodes
- In canvas mode, prefer a thing's node over its panel: what has a node (task, agent, PR,
  repo) opens or focuses that node, next to the node it was opened from; its panel opens from
  the node's "⋮" menu ("Open in panel"), which must open the real panel.
- Nodes are compact by default and show more as they're resized, as the task node does
  (`task_level` / `TaskFit` in `src/canvas.rs`).

### Comments
- Comments go next to the code they explain (the *why*, non-obvious decisions).
- Top-of-file and top-of-function doc comments stay short and general — one or two lines.

### Tests
- Cover main functionality with UI tests (`#[gpui::test]` + `TestAppContext` /
  `VisualTestContext`) and e2e tests for real flows (e.g. spawning a terminal, reading a real
  git repo in a temp dir).
- Use `.debug_selector(|| "name".into())` on elements tests need to find; it's a no-op
  outside test builds.
- gpui never clears `debug_bounds` of removed elements; assert absence via app state, not bounds.
- Every new feature or bug fix comes with a test.
- The full test run is slow (~200s) and agents work in parallel, so run it once: while working,
  run only the tests for the code changed (`cargo test --test <file>`, or `cargo test --lib
  <module>` for unit tests, with a time cap: the Bash tool's timeout, as macOS has no
  `timeout`) plus `cargo clippy --all-targets -- -D warnings` (`make quick TEST=<file>` does
  both). Run `make check` once at the end, on the final commit, and say in the summary that it
  passed on that commit.
- If the only changes since the last passing run don't change behavior (docs, comments,
  changelog / backlog, renaming in comments), don't re-run the tests on your own: ask the user
  whether to re-run them, and say in the summary which commit they last passed on.

### Security
- Never build shell commands by string concatenation; pass args to `std::process::Command`
  as separate arguments. Don't invoke a shell unless that is the feature (the terminal).
- Treat repo contents, agent output and file paths as untrusted: validate/canonicalize paths,
  don't follow them outside the working directory without intent.
- No secrets in code, logs or tests. No `unsafe` without a comment justifying it.
- Keep dependencies minimal and well-known; justify each new crate.

### Speed
- Never block the UI thread: run IO, git and process work on `cx.background_spawn`
  and update views via `cx.spawn` / entity updates.
- Use virtualized lists (`uniform_list` / `list`) for large content like diffs and terminal
  scrollback. Avoid re-rendering or re-computing what didn't change.
- Release profile uses thin LTO; measure before optimizing anything non-obvious.

### Tracking
- After each change, add an entry to `docs/CHANGELOG.md` (date, what and why, briefly).
- Record new ideas, todos and known issues in `docs/BACKLOG.md`; remove items once done
  (and note them in the changelog).
- Before starting a feature, check `docs/REFACTORING.md` for items touching the same code and
  do them alongside; remove items once done (and note them in the changelog).
