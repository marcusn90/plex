# Changelog

Newest first. One short entry per change: what changed and why.

## 2026-12-31

- Canvas action rail: its line always grey (it turned amber while its node waited; the
  node's border and dots say that already). One dot at rest; with its node pointed at or selected, its dots slide
  out of it (all of up to 5, else the first 3 and the last 2, where a danger row's red dot
  is, a gap before those); pointed at, its bubbles fan out only after `RAIL_OPEN_DELAY`, so
  moving the pointer across nodes doesn't open them on the way.
- Canvas: files dropped on a Claude node or its prompt box wait in the box, under its text
  (images as thumbnails, other files as chips opening a File panel), each with an × to
  remove it, and go with Enter as their paths before the text, each pasted on its own and the
  text a moment later (Claude Code attaches an image only when its path is the whole paste:
  sent in one paste with the text, it stayed a path);
  the box stays out while it has text or files. Files dropped on an agent's node (no box)
  are pasted into its Claude's terminal and shown on the node ("Attached, sent with your
  next message") and in its Claude's box until a prompt after them is read. The border
  lights up while files are over a node or box.
- Claude node: the images a prompt was sent with (read from the transcript) show as
  thumbnails under it and in its opened bubble; a click previews one big over the canvas
  (a click or Esc closes it). A prompt too long for its line gets a chevron showing it whole
  (scrolling past a few lines; a new prompt starts cut). Its header keeps the status, its
  buttons and × together at the right edge (its gaps had gone past the × instead: a big gap
  at the border, none after the status); "Answered" alone with no earlier turns; a robot icon
  before its name (a blank spacer stood there while it had no status).
- Canvas action rail: no More… — pointing at a rail fans out all of a node's actions (a
  waiting node's next steps, then its menu's rows, grouped), 6 at a time in a window the wheel
  scrolls, with "↑ N above" / "↓ N more · scroll" hints over and under it; an open text box is
  scrolled into it. A click on the rail keeps the bubbles out until Esc, a click on the canvas
  or an action (it used to open the menu's rest). A Claude node's rail leaves out Clear /
  Compact context: its header has them.

## 2026-12-30

- Canvas, Claude node: an opened bubble shows whole. The bubbles' stack was capped at
  `CLAUDE_BUBBLES_MAX_H` and scrolled, so an open one (220 tall) with others under it was cut
  off at the node's top, reading as if it went under the node; the cap grows by an open
  bubble's height while one is open. An open bubble has its own tint (`canvas_claude_bubble`,
  a cool grey) instead of the node's header color, so it doesn't blend with the node.
- Canvas: a node's actions are an action rail (`canvas_view/action_rail.rs`) in place of the
  ports column beside a waiting node and its More… / Actions pill. Every node with actions
  (task, lead, agent, PR, repo, Claude node) has a line down its right edge with a dot per
  action it offers first: amber with the suggested one's dot blue while it waits on the user,
  grey otherwise. Pointing at the rail fans those actions out of their dots as bubbles, one
  after another like a Claude node's earlier turns (`canvas::stagger`, `rail_dots`,
  `rail_bubbles`): a waiting node's next steps (label, "or" over the alternatives) or else the
  "Now" rows of its menu, then More…; a click on the rail or on More… fans the rest of its
  "⋮" menu out under them, grouped. They fold back `RAIL_LINGER` after the pointer leaves, and
  stay folded after an action ran until the pointer comes back; Tab opens the focused waiting
  node's whole menu (kept until Esc), Enter still runs the suggested step, a text action opens
  its box in place. The bubbles overlay the canvas, kept on screen: flows no longer leave room
  for ports (`Flow::ports`, `set_ports`, `ports_rect`, `FLOW_PORTS_GAP_X`, `Rank::ports` and the
  collapsed ports columns are gone), so they're tighter, and Follow frames just the nodes.
  "Finish chain…" lays the chain out again once its confirm's node is in the top task's frame,
  which the ports' room used to hide. Each bubble is as wide as its text measured in the canvas' font (Menlo), so none is cut off. Prototyped first as a Design artifact (deck, then rail).
- Canvas, Claude node: its bubbles collapse `COLLAPSE` (250 ms) after the pointer leaves the
  deck and bubbles, back onto the node too (they stayed until it left the node); the prompt
  box stays while it's on the node. A pointer on the bubbles while they slide back brings
  them out again.
- Canvas, Claude node: its prompt box stays while the pointer's on it, focused or not. Where
  it's drawn was measured 37 px too low (an absolute child without `top`/`left` sits after the
  box's content), so the box hid once the pointer moved onto it; the pointer now reads it as
  last drawn, not as when the view rendered, and it's measured again each time it shows.
- Canvas, Claude node: its deck shows 2 cards at rest; with the pointer on the node it slides
  up a little and a 3rd card slides out from behind them (`claude_deck`). Pointing at the deck
  fans out up to 4 bubbles (was 3) before "Show N earlier". Its node and deck are now
  hit-tested by hitboxes drawn over them (`claude_hitboxes`) instead of by geometry, so a node
  on top of it no longer counts as pointing at it too (both showed their prompt box and peek).
  `ease_out` returns its ends exactly, so a deck at rest has no peeking card.
- Canvas: an × at the top right of every node's header (task, lead, agent, PR, repo, Claude
  node, trail node) takes it off without opening its menu: it runs that node's "Remove from
  canvas" / "Hide" menu row the same way (`close_row`, shared with the menu), so the node
  focused before is focused again. Shown on the node pointed at and the selected ones, to keep
  compact nodes uncluttered; a press on it doesn't drag or select the node. A panel node's
  header close button is the same × (always shown); its menu row and tooltip say "Hide" where
  closing only hides it (an agent's Claude, the workspace agent, an active task's panel:
  `Workspace::close_hides`).
- Canvas: text in nodes can be selected and copied. A new `selectable_text` element (a
  `StyledText` hit-tested through its `TextLayout`, so right at any zoom): press and drag
  selects (painted in the new `text_selection` theme color), a double-click selects a word, a
  triple-click all of it, ⌘C copies (a no-context binding; a focused text box's, terminal's or
  file preview's own ⌘C wins, the file preview passing it on with no lines selected), a press
  elsewhere clears it; one selection at a time. A press on a character starts a selection
  instead of dragging the node; the header, title row and any space beside the text still
  drag it, and marquee selection is unchanged. Selectable: an agent node's live line, todo
  item and work summary; a task node's summary; a lead node's live line, progress notes,
  plan note and plan briefs; a PR node's title and description; a repo node's commit
  subjects; a Claude node's prompt, work, answer and open bubbles. `markdown_view` renders
  through it, so the file preview's Markdown mode and the PR preview are selectable too;
  links (paths, task ids, web links) open on a click without a drag, a drag from one selects.
  A commit subject or plan brief opens / folds on a plain click as its row does; a bubble's
  one-line summary stays a button (`render_label`). Each node's "⋮" / More… menu also has
  "Copy text": an agent's work summary (else its live line / todo item), a task's title and
  summary, a lead's live line, notes and plan note, a PR's title and description, a repo's
  commit subjects, a Claude node's latest answer (else its prompt).
- Claude node (canvas): slash commands from its prompt box. Those that run without a picker
  (`/clear`, `/compact [instructions]`, `/context`, `/cost`, `/init`, `/review`, …: an
  allowlist, `sendable_command`) are sent to its terminal; interactive ones (`/model`,
  `/config`, `/resume`, unknown ones) keep the "Slash commands run in the terminal" note with
  "Open in panel", shown once what's typed can't become an allowed one (`needs_terminal`).
  Its header has Clear context (eraser) and Compact context (fold) buttons, also "Clear
  context…" / "Compact context" in its menu and More… list; Clear asks first in the node (it
  loses the conversation). Both are off while Claude works (a queued `/clear` would drop what
  it's at), said in their tooltips; the menu leaves them out then. After `/clear` the node
  shows the new session's turns at once, even before its transcript is written (a new
  transcript path drops the old turns); a compaction's summary and command lines stay out of
  its turns (checked against a real compact transcript, unit-tested).
- Claude node (canvas): Claude Code's suggested next prompt in its box. Claude Code gives it
  to hooks and transcripts nowhere (only to `--print` stream-json), so it's read off the
  terminal: the dim (SGR 2) text after `❯` on the cursor's row (`terminal::prompt_suggestion`,
  its empty-session `Try "…"` hint left out), looked at 0.7, 2 and 5 s after a Stop (it comes
  a moment after the turn), never as the node draws. It's the box's placeholder with a "Tab"
  chip; Tab fills it in, Enter sends it; typing over it or a new turn drops it.
- Claude node (canvas): its text is clickable as in the terminal. File paths with their lines
  (`src/a.rs:12`, inline code too) and the workspace's task ids in its answer, prompt line,
  live work lines and bubbles are links, as are relative Markdown links: a file opens in a
  File panel next to the node, a task id shows the task's node next to it. Found paths are
  links once resolved against the Claude's folder in the background (`link::Files`); the
  merging with Markdown links is pure (`markdown::link_ranges`: a Markdown link wins, then a
  task id, never overlapping). Shared in `markdown_view` (`Found`, `render_line`; `OpenFile`
  now carries the lines), off for the other views. Why: answers named files and tasks you
  couldn't open from the node.

- Claude node (canvas): its prompt box takes multi-line prompts. Shift+Enter makes a new line
  (`TextInput::enter_submits`, its `InsertNewline` on shift-enter), Enter sends. Long text
  wraps; the box grows down with its lines up to 6, then scrolls, Send at its bottom right,
  still an overlay under the node (its size, the layout and neighbours unchanged). The prompt
  goes into the terminal as one bracketed paste keeping its newlines, then Enter: control
  characters but newlines dropped, blank lines around it trimmed (`prompt_text`).

- Claude node (canvas): its header names which Claude it is instead of a bare "Claude":
  "Workspace agent", "Lead · <task id>" (the task's title in its tooltip), "Dev · <agent name>"
  with its repo · branch muted after it, else "Claude · <repo> · <branch>"; worked out from its
  folder (`Workspace::claude_role`, `ClaudeRole::label`), cut short with an ellipsis before
  its status, which always shows. The selection bar names its node the same way. Why: several
  Claude nodes on a canvas looked the same.

- Claude node (canvas), after trying it with ~8 turns: hovering the node no longer fans out
  its bubbles; its deck only peeks out a little more and its prompt box shows. Hovering the
  deck's strips fans it out; it stays while the pointer's on the deck, bubbles, node or box (or
  its box is typed in, or a bubble is open) and collapses 250 ms after leaving them all. Only
  the last 3 earlier turns show as bubbles, with a quiet "Show N earlier" link over them
  showing all (scrolling past 6 bubbles' height; "Show less" back; collapsing resets it). The
  bubbles slide up out of their deck cards, staggered newest first, their text fading in, and
  back down on collapse; the peek slides and the prompt box fades in sliding down 8px, all
  eased as the prototype (`cubic-bezier(.2,.8,.2,1)`, `canvas::Tween`, animation frames only
  while moving, no relayout). The pointer is now hit-tested against each node's parts as
  drawn, over every node, instead of per-element hover, which never heard a pointer leave a
  deck that vanished as it fanned out.

- Canvas: a Claude panel (the workspace agent, a worktree's or a task agent's Claude, a lead's
  Claude panel) shows as a Claude node instead of its raw terminal: a header ("Working · 14s"
  with a spinner, "Needs you" answered in place, "Answered · N earlier"), its last prompt on a
  line, then its live work (what it's on, its turn's steps ticked off) or its latest answer as
  Markdown, scrolling inside it; compact (status + the answer's first line) until resized
  taller. Its earlier turns are a deck of cards behind it that fans out on hover into bubbles
  above it (turn number + first sentence, or a `TL;DR:` line); a click opens one with its whole
  prompt and answer (click / Esc closes it). A prompt box floats under it on hover: Enter types
  it into its terminal (queued by Claude Code while it works); a `/` command points to "Open in
  panel", which (also in its menu) shows the real terminal, with "Show as Claude node" back.
  Sending, working or a new answer never resize it or move its neighbours: the overlays aren't
  part of its size or the layout. Turns come from the session's transcript
  (`src/transcript.rs`), whose path the hooks now report, read on in the background as they
  report. Why: the terminal is hard to read at canvas zoom levels; the node says what Claude is
  doing and answered at a glance.

- A task's lead (and the workspace Claude) no longer asks "Allow external CLAUDE.md file
  imports?" at every start: `plex --trust-folder` now also sets
  `hasClaudeMdExternalIncludesApproved` / `hasClaudeMdExternalIncludesWarningShown` for Plex's
  folders, where a repo's own `@AGENTS.md` counts as external (its `CLAUDE.md` is loaded through
  `--add-dir`). The prompt came before any hook, so Plex couldn't tell it waited.
- A Claude started with a prompt whose hooks say nothing for `STARTUP_WAIT` (10 s) counts as
  needing you: Claude Code asks something before its session starts. Its task is "Needs you",
  a notification says so, its live line reads "Asks something before it starts" (no Allow /
  Deny), and the canvas offers "Answer in its Claude" (`Live::startup`, `Asking::startup`).
  Before, a lead stuck there showed "No plan" with nothing to do.

## 2026-12-29

- Canvas: while a task's lead or an agent works (the lead taking a message, say), the ports
  its done agents had stay where they were, dimmed and inactive (no click, no Enter, no
  ghosts), instead of going for the turn and coming back, which shifted the flow back and
  forth; once it's all done, the ports then (the same or new ones) replace them
  (`Workspace::canvas_drawn_ports`, held in `CanvasMode::held_ports`).
- Walk me through opens its Walkthrough panel right away, saying "Generating walkthrough…"
  with a spinner, the time it has taken and Stop, instead of only once Claude proposed it
  minutes later; the walkthrough then fills that same panel. In canvas mode it lands next to
  the node it was started from (task node, port, PR node) and in the task's flow, so it
  doesn't jump (`Workspace::open_generating_walkthrough`). A tracked row's shows generating
  while its branches are checked out, Stop there ends the checkout too. A failed or stopped
  run leaves the panel saying so, with Walk me through to try again, rather than spinning
  (`WalkthroughView::set_ended`). Also fixed a warning's text running two lines together.
- Canvas task areas: a double-click on a task area's title (its frame's label) fits the area in
  view (`Workspace::canvas_focus_frame`). The task node now drags alone inside its area, like
  any flow node, the rest staying put and the frame wrapping wherever the nodes are; the whole
  area moves only by its title. The layout starts from the flow's origin, the task node keeping
  its own offset from it (`Flow::task_offset`, `Canvas::flow_origin`).
- Canvas: Create / Create and run in New task's form (opened from the canvas menu, Jira task,
  Continue from PR) closes the form's panel and puts the task's node where it was, selected;
  Run starts its flow from there, so the task goes on on the canvas instead of in a panel
  (`Workspace::canvas_form_made`). Its Task panel still opens from the node's menu.
- Canvas Compact (selection / all): with nodes of several task areas (flows), or of one and
  other nodes, each area is compacted on its own and the areas are stacked top to bottom in
  the task list's order, each framed whole; nodes in no area go in a row under them, so areas
  no longer end up side by side or mixed with loose nodes (`Canvas::compact`).
- Canvas ports: each waiting node's column of next-step ports collapses to its label row (a
  chevron, then "label · N"; amber when it holds a question) and opens again from there. Only
  the column holding its task's suggested port starts open, so a task with several done agents
  no longer shows a column by each; a toggle is remembered per node (in memory), and a
  collapsed column leaves room for its label row only (`Workspace::canvas_ports_collapsed`).
- Tasks: "Add to chain…" on a to-do / blocked task not queued (Task panel "⋮", canvas task
  node's menu / More…) picks a task to run after, chains' last tasks first
  (`task::chain_targets`). When that task is started or queued, the task is queued and runs by
  itself once it's done, so nobody has to wait and start it by hand. Editing "Depends on" (Edit
  form, the workspace Claude's `update_task`) onto a running chain's task queues a to-do task
  the same way (`task::joins_chain`); a proposed one stays unqueued, as `update_task`'s reply
  says. Queued tasks read "To do · queued: runs after <ids>" in the Task panel and on the canvas.
- Workspace Claude: `accept_tasks` on a task accepted already answers "already accepted"
  instead of refusing it as blocked. The state code was right (a proposed task reads Proposed
  and offers Accept whatever its dependencies, now unit-tested). But `tasks.json` lists an
  accepted task waiting on dependencies as Blocked, and the agent then asked to accept it again.

- Canvas: a task queued by Run chain ("To do · queued") gets no next-step ports: Start was
  suggested and Enter ran it, starting it before its dependencies were done. Its actions stay
  in its Actions pill and menu; its narration reads "Queued: runs after <deps>".

- Canvas task flows: a started task's node put on the canvas after it started gets its flow
  (frame, lead and agents' nodes, a row in the task list), as one started from its node does.
  Before, a flow only started on Start / Run / Show agents with the node there, so a task run
  from the workspace Claude, or started with canvas mode off, then shown by View chain, the
  task search, a link or a restored canvas, had a bare node. `Workspace::canvas_ensure_flows`
  starts the missing ones (`Task::wants_flow`: started, not finished or archived) after task
  nodes are added, when canvas mode is turned on or the canvas restored, and on each draw
  (`canvas_sync_ports`). View chain and Finish chain's layout space a chain task by its frame
  when it has one (`Canvas::place_chain`, `chain_unit`), so a running chain stays a column of
  frames, its task nodes lined up, instead of the frames pushing each other right.

- Canvas ports: every node of a task's flow that waits on the user gets its own ports, not
  just one per task. Each open PR its own Merge / Update from base / Request review / Close,
  each closed PR its Reopen and "Ask <agent> to rework…" (Finish anyway once), each done agent
  without a PR its own Create PR (when there are several to make) and Re-run; the task-wide
  ones (Review changes, Walk me through, Send N comments, Create N PRs, Finish task) once, on
  the Task diff's node, else with the last done agent's. `canvas_ports::ports` returns a set
  per waiting node, `Flow::ports` lists them (not saved, no state change), each waiting node's
  rank leaves room for its ports and a waiting node with another under it is as tall as its
  ports column, so two columns in one rank don't overlap; the frame takes them all in, and they
  go with a node put by hand. Exactly one port across a task stays Suggested (Enter, Follow,
  Tab into More…): the first set's in order (a question, open PRs, all merged, closed PRs, the
  task-wide set, done agents); the others' would-be suggested ports are plain Normal ones, not
  a lighter accent, so there's never a second accent to choose between. None of a task's
  waiting nodes shrinks to the trail or dims; the edge pointers stay one per task, at the
  suggested set's node (the one a click takes the camera to).

- Canvas task flows: a flow's nodes can be rearranged by hand. Pressing on one drags only it
  (with its stack, the selection or ⇧ its descendants), not the whole flow; where it's dropped
  stays (`Flow::placed`: its offset from the task node, saved), even outside the frame, which
  then grows (it's never pushed out of its own frame). The rest is laid out around it, going
  down past it. Compact / Align / Distribute on a flow's nodes stick the same way. The frame's
  `id · title` label is now a handle dragging the whole flow, as the task node does; "Reset
  layout" on the task node's menu forgets the hand placements.

- Canvas: a middle-button (wheel press) drag pans from anywhere on the canvas. It only did where
  the press reached the canvas' own listeners: over the selection bar, the task list, the
  More… box and the like nothing happened. Now the window hears it first.
- Canvas lead node: it no longer shows and hides its parts as the lead works (a question, its
  notes, a plan, or after reopening Plex): it picked the parts that fit its size from its
  content, so any change reshuffled them. Now its default size shows its header, any taller
  all of it in a body that scrolls (the wheel scrolls it while there's more, not the canvas).
  Its parts (Now / Asks, Recent, Plan, Plan note) fold, and a plan card's brief expands on a
  click. The brief is clipped by height: gpui's shaped text cache keeps a `line_clamp`ed text
  clipped once unclamped.
- Canvas: a panel opened from a task flow's node (an agent's Claude, its diff, …, or a panel
  opened from such a panel) joins that flow, laid out in its frame right of the node it came from (past
  the agents; a PR's panel past the PRs) and moving with it, instead of being treated as a loose node and pushed out of the frame.

## 2026-12-28

- Updating PRs from main: a PR's (or stack's) bottom branch is checked against `origin/main`
  as it is on origin, so a tracked PR not checked out here shows as behind (it never did) and
  a stale local branch doesn't; a task agent's single open PR gets "Update from main" too
  (only stacks did). On the canvas an open PR behind its base suggests "Update from main" as
  its next step, Merge after it. The action has one name everywhere ("Update from main", "…
  (behind)" when it is), not "Merge main up the stack" in some places.

## 2026-12-27

- Canvas nodes: the More… rail along a node's edge is a pill again, out on a short line from
  its right edge by its top: "Actions" on a node without suggested next steps, "More…" under
  a waiting node's ports (what it can do besides them).
- Canvas chains: a stacked agent's node is linked to the node of the agent it's stacked on
  by a dashed dependency edge, as task nodes are, with that agent's moved / merged base
  warning (and its menu) on it; a chain's warning with only one of its two tasks' nodes there
  (or only the agent's) shows over that node, with the same menu. Each warning shows once
  (agent edge, else task edge, else node), and its menu closes once its chip isn't drawn.
  Why: the warnings were lost unless both task nodes were on the canvas. `task::base_agent`
  now finds the dependency agent for `pr_chain` too.
- Canvas "View chain" and "Finish chain…": a chain with branches (two tasks on one) is laid
  out as columns side by side, a row per depth (`canvas::chain_grid`: a task's first
  dependent goes on in its column, each further one starts a new column to the right), rows
  lined up; a plain chain is one column as before. `Canvas::add_column` / `compact_column`
  became `add_chain` / `compact_chain`, taking the chain's dependencies. Why: a branched chain
  in one column hid which tasks were on which.
- Canvas nodes: the "⋮" button is gone, as the More… port offers the same actions; a node's
  menu is still a right-click. Off a waiting node's ports, More… is now a rail: a strip along
  the node's right edge, as tall as it, with a "⋮" icon and the count, opening the list
  centered on it.
- Canvas More… port: it can be reached now. On a node that isn't waiting or selected it shows
  while the node is pointed at and lingers `MORE_LINGER` (400 ms) once the pointer left the
  node, the pill or its box, so the pointer can get onto it; it's a small pill ("More…" and
  its count, `canvas::MORE_W` × `MORE_H`) at the node's top right, just past its "⋮". Pointing at it
  no longer opens its list: a click does (Tab still does for the pointed-at / waiting node),
  centered on the pill, without a search; Esc, a click on the canvas, picking a row or the
  pointer away for the linger delay closes it (not while typing in an Ask box, nor one opened
  by Tab). Why: the pill vanished as the pointer left its node, so it couldn't be reached.
- Canvas mode: starting a task's lead (Start) or its plan's agents (Run plan, follow-ups)
  opened their Claude panels onto the canvas next to the nodes already showing them; they now
  open in the background, as on auto, and "Open in panel" on the node opens them.
- Canvas ports: a hovered port's ghosts for a task with no flow yet (started before flows,
  or its flow gone) went under the ports, as the preview's new flow had no waiting node to
  leave room for: `Canvas::preview` now takes it. Picking a port starts the task's flow, so
  what it adds goes where the preview showed.
- Canvas task flows: several tasks at once, what waits on the user first. The focused task
  (the latest node selected, focused or whose port was picked that's in a flow:
  `canvas_flow::focused_task`) draws its frame brighter and its ports and More… whole; other
  tasks' frames and nodes are dimmed, but for a node waiting on the user, drawn bright with an
  amber border and its decision ports, answered in place (which focuses its task, the camera
  staying: pure `dimmed`). A task list docked at the canvas' top left, under the stage rail,
  lists every task with a flow, those wanting the user first (pure `attention` /
  `by_attention`: asking, a pulsing amber dot; waiting, amber; working, blue; not started,
  muted; done, green), with its id, title and state. A node waiting on the user that's off
  screen gets a pill at the screen's edge toward it ("a · Agent api asks ↑"), several on one
  edge stacked, clear of the list (pure `pointers`). A click on a row or a pill focuses that
  task and eases the camera to its step as Follow does (`Workspace::canvas_go_to_task`); the
  camera never moves to another task by itself. Why: with several tasks running, the user
  should see which need them without the view being pulled around.
- Canvas task flows: trail, follow, stage rail. A node of a flow that's done and not waiting on
  the user (a lead watching its agents, an agent done once the flow moved on to review or a PR,
  the Task diff once a PR is made, a merged PR) shrinks to its trail: a 210 px header with its
  kind icon, title and a status dot, dimmed, so the step under way stands out; a click on it or
  its expand button opens it again in place, the collapse button under its "⋮" shrinks it back,
  and the flow reflows (pure `canvas_flow::trail`, `Canvas::set_trail` / `open_trail`, the
  opened ones kept in its flow). Follow: once the focused task's flow is at a new step (its
  active nodes, `canvas_flow::active`, or whether it waits on the user, changed), the camera
  eases to that node with its ports and the end of the node before (`follow_rect`,
  `follow_camera`); a task focused anew is only noted, so it never jumps to another task, and a
  pan by hand stays until the next step; the zoom bar's Follow toggle (on by default) turns it
  off. A stage rail at the top of the canvas (Create → Plan → Build → Review → Ship → Finish:
  done ones green, the current highlighted, amber when it waits on the user) and a one-line
  narration at the bottom left (over the selection bar while it shows) say where the focused
  task is and whether the user needs to do anything (pure `canvas_flow::rail` / `narration`).
  Why: on a busy canvas the step under way, and what it needs, should be where the eye is.
- Canvas: a "More…" port with its count of actions, the last port of a node: always under
  the ports of the node waiting on the user (its room counted in the flow's layout:
  `canvas::ports_rect`, `MORE_H`) and on the selected node, on other task / lead / agent / PR /
  repo nodes while the pointer's on them (overlaid). Pointing at it opens a box under it with
  every action the node's "⋮" menu has (`menu_items`, the same rows run the same way), grouped
  Now / Open / Git / Manage / Danger (in red) by pure `canvas_view/more.rs` `group`, with a
  search on top (any case; empty groups hidden); it stays open while the pointer is on the
  port, the gap or the box, or the focus is in it; Esc closes it. Click or Tab focuses the
  search, Enter runs the first match. New text actions in the menus, "Ask agent…" (agent
  nodes) and "Ask lead…" (lead and started task nodes), open their box in place in the list
  (from the "⋮" menu too) and send as the ports do. Why: ports show only the decisions; the
  rest of a node's many actions are one port away, searchable, without a new set of rules.
- Canvas: next-step ports, the heart of the continuous canvas: the node of a task's flow that
  waits on the user gets a column of buttons 64 px right of its right edge (240 wide), each
  joined to it by a stub with a dot (the suggested one solid in the accent color, the others
  dashed; amber answering a question; red losing work), under a label ("Plan ready — what
  now?"), each with a line on what it does, alternatives under a small "or". Which ones by state
  (pure `canvas_ports.rs`, from `TaskAction::of` and the task / agent / PR state): to do (Start,
  Run on auto, Edit; or Discard task), plan ready on the lead's node (Run plan, Ask lead to
  change…, Edit plan; or Discard plan, then Plan again / with a note…), an agent or the lead
  asking (its options, Type an answer…; Allow / Deny), work done (Review changes: the Task diff
  as a node of the flow, Walk me through, Create PR; or Re-run an agent…), review (Send N
  comments, Create PR), an open PR (Merge, Request review; or Close PR), a closed one (Reopen,
  Ask agents to rework…; or Finish anyway, red), all merged (Finish task; or Keep worktrees); a
  finished task's flow folds back into its node. Text ports open a box with Send in the port
  (Esc cancels) and send as the panels do; Enter runs the focused task's suggested port; other
  tasks' ports show only their decisions. Hovering a port draws dashed ghosts of the nodes it
  would add where `Canvas::preview` puts them, a dashed edge to them, and "<name> moves here"
  outlines. The waiting node's rank leaves room for its ports (`Flow::ports`,
  `FLOW_PORTS_GAP_X` now 344) and its frame takes them in. Ports draw under the nodes in their
  own elements, so a node's redraw doesn't replay their pop-in. New theme colors
  `canvas_port`, `canvas_port_ghost`.
- GitHub: squash-merging a PR (`github::merge_pr`: `gh pr merge <n> --repo= --squash` after `gh
  pr view` says it can be, refused in plain words otherwise), closing and reopening one; run in
  the background from the canvas' PR ports.

- Canvas: a task's lead as a node of its own in the task's flow, between the task's node and
  its agents (edges task → lead → each agent; hiding it hangs the agents from the task again).
  Compact, it shows a status pill (Planning / Plan ready / Watching agents / No plan); resized,
  its live line (answered in place when it asks), its last progress notes, a card per agent of
  its plan (name · repo, brief clipped; "changed" on one the lead changed since its plan before)
  and the plan's note with a button to its Claude (`LeadFit` / `lead_level`). A plan waiting
  for review gives it an amber border and a dashed amber edge into it. Its "⋮" "Open in panel"
  opens the lead's Claude (`Workspace::open_lead`); the task node's "Lead" now adds or focuses
  the lead's node. Saved: state format 14.

## 2026-12-26

- Canvas: a task's flow in a frame, the first step of the continuous canvas. Started (Start /
  Run on its node) or its agents shown, a task's node starts a flow: its agents' nodes, then
  their PR nodes, laid out in ranks left to right (`canvas::flow_layout`: 44 px apart in a rank,
  110 between ranks, more after a rank showing ports, for later), its agents joining as they
  start instead of `add_next_to`. A dashed frame around it with the task's `id · title`, brighter
  for the selected node's flow, pushes whatever else is in its way right out of it as a whole
  (a stack, another flow), chained, the pushed places kept; a node dropped in it is pushed back
  out. Moved nodes slide there. The flow drags as one. `Canvas::preview` says where ghost nodes
  added to a flow would go and what they'd push, for later steps. Saved: state format 13.
- Canvas: a double-click on a node or a panel node's header focuses it (centered; a panel at
  100%), as the selection bar's Focus does; not one in a card's text box, which selects a word.
- Workspace Claude: splits big work into a chain of tasks and walks the user through it. New
  tools: `propose_tasks` (a chain in one call, dependencies on tasks earlier in the list, taken
  ids remapped for the dependents), `update_task` (as the Task panel's Edit: refused once
  started), `accept_tasks` / `discard_tasks` (proposed only, as the Tasks panel's bulk
  actions), `start_tasks` (a blocked task refused instead of the confirm popup), `run_chain`
  and `open_task` (Task panel or View chain). Each writes `requests/<name>.json`; the workspace
  applies it by `TaskAction::of`'s rules (`workspace/requests.rs`) and replies in
  `replies/<name>.json` with each task's final id and what was done or refused, which the tool
  waits for (10 s, then takes the request back). Its `CLAUDE.md` gives the flow: propose, ask to
  review / accept / discard, ask to run the chain, never acting without the user's word.
  `tasks.json` lists each task's summary and stage; `edit_task`'s checks are `change_task`,
  shared with `update_task`.
- Canvas menu → Tasks ▸: the task search opened from it has a "‹ Tasks" back row at its top
  (also Esc, and Backspace in an empty box) reopening the menu where it was, on Tasks ▸, so
  what's picked afterwards still goes where the menu was opened; the burger's search has none
  and Esc closes it. A "Board" row first in Tasks ▸ opens the Tasks panel on the canvas there,
  or focuses the open one. `CommandPalette::with_back` adds the back row.
- Tasks panel bulk actions: under Proposed, To do, Active and Finished each row has a
  checkbox, and a bar over the list selects all the filter shows; while any is selected it
  says how many, offers the filter's actions (Proposed: Accept / Discard; To do and Finished:
  Archive; Active: Finish…) and clears. The selection is in memory, cleared on a filter change,
  and drops tasks that leave the filter. Each runs through `do_task_action` / `archive_task`
  per task (`Workspace::do_tasks`); Archive skips tasks unfinished ones depend on (counted in
  the bar, said once in the status bar). Finish… opens the "Finish chain…" confirm over the
  selected tasks: `start_finish_tasks` builds it for any list, `start_finish_chain` calls the
  same builder; a list leaves queued chain runs as they are.
- "Finish chain…": every started task of a chain finished at once, from a task's "⋮" menu
  (Task panel, canvas node) or the Chain panel's header (`TaskAction::FinishChain`, offered by
  `TaskAction::of` while `task::chain_finishes`). Its confirm is a new panel kind
  (`finish_chain_view.rs`): the chain's tasks dependencies first, each worktree with what
  removing it loses and its own "Also remove the worktree" tick, "Also delete the branches";
  tasks not started or finished are left. Outside canvas mode it opens next to the Chain panel;
  in canvas mode the chain's task nodes are laid out again as a compacted column
  (`Canvas::compact_column`) with the confirm's node right of it. Finishing marks them all done
  before queued tasks run, stops the chain's queued run, and removes only the ticked worktrees:
  `finish_task` became `finish_tasks`, taking the worktrees to remove.
- Canvas parity for PR, agent and repo nodes: a tracked row's PR nodes offer Make a task… and
  Stop tracking (menu, and buttons on the top node; its nodes go off the canvas, as they now
  do for the sidebar's Stop tracking and Remove merged too). The canvas menu's PRs ▸ ends
  with Add from GitHub… (the picked PRs' nodes go where the menu was) and Remove merged. An
  agent's node and its PRs' nodes offer what its Chain panel line does about its PRs (Split
  into stacked PRs, Create PR / stacked PRs / Link as stack, Retarget, Ask agent to merge /
  rebase), one function now (`chain_view::pr_rows`) shared with the Chain panel; an agent's
  node also Pull (↓N) and Remove worktree… (the sidebar's confirm; its node goes once
  removed), as buttons on its worktree row too. A repo node's worktree rows get the sidebar
  heading's Pull, stacked PRs button (`Workspace::stack_parts`, shared), "behind its base"
  warning and Remove worktree… (also a menu row per removable worktree).
- Canvas task parity: which actions a task offers is one function now, `task_view::TaskAction::of`
  (replacing `ChainAction`), shared by the Task panel (controls and "⋮" menu), the Tasks
  panel's rows and the canvas, so they offer the same. Canvas task nodes gain Discard (a
  proposed node can be declined), Pause / Resume, and in their menu Edit (the Task panel's
  form, next to the node), Archive (the node goes, focus as on Remove), Delete task… (its
  confirm), Task review and Walk me through / Walkthrough. The canvas' task search (Tasks ▸
  filters, "Add a task or PR") gives each task row its actions as icon buttons (Accept /
  Discard, Start / Run, Run chain / Stop chain, Pause / Resume, Archive / Unarchive:
  `palette::RowAction`), run with the list left open and its rows following the tasks. Tasks
  panel rows gain Pause / Resume; a proposed task's Task panel "⋮" no longer repeats Discard
  as Delete task…; a deleted task's canvas node is taken off.
- Tasks can be archived (docs/TASKS.md, "Archived tasks"): one with nothing running
  (Finished, Proposed, To do, Blocked: `task::can_archive`) gets an Archive icon on its Tasks
  panel row and Archive in its Task panel's "⋮" menu. Archived (`Task.archived`, apart from
  the stage, so Unarchive restores its state), it's only in the new Archived filter chip
  (with Unarchive / Delete per row), not in All, the sidebar, the palette or the canvas
  (its node is taken off); `tasks.json` marks it for the workspace Claude. Refused while
  unfinished tasks depend on it. `TaskState` moved to `task.rs` (re-exported by `task_view`).
- Canvas task nodes: a blocked task's menu (and its buttons, and the selection bar's "⋮")
  offers Run chain, a task queued by it Stop chain, as the Task and Tasks panels do, so a
  chain runs without opening a panel; a queued task's node says "To do · queued". Which of
  the two a task offers is one helper now (`task_view::ChainAction`), shared by all three.
- Canvas: closing, hiding or removing the selected / active node (its menu, its header's
  close button, ⌘W, the selection's Remove) now focuses the node focused before it that's
  still there (a panel's gets the keys), else the nearest one, instead of leaving the camera
  on empty space; a node that wasn't the active one goes without moving the camera. A short
  focus history (`CanvasMode::history`, the last 20 selected / focused) keeps the order.
- Canvas menu: a node taken off and opened again (Tasks ▸ / task search, PRs ▸, Repos ▸, a
  panel row) lands where the menu was opened, not where it was before (`Canvas::add`: the
  place given beats the remembered one; size and content size still come back), and the
  camera pans just enough to show all of it (`Camera::revealing`), selected; one already on
  the canvas is focused.

## 2026-12-25

- Canvas Distribute horizontally / vertically never piles nodes up: with no room for equal
  gaps between the outermost (a column distributed horizontally), it lays them out as a row /
  column `COMPACT_GAP` apart from the first instead. Their labels (menu rows, bar tooltips)
  say what they do: "(equal gaps, the outer two stay)".
- Canvas Align lines the selected nodes up without overlap: Align left / horizontal centers
  make a column (ordered by their tops), Align top / vertical centers a row (ordered by their
  lefts), from the selection's top left, `COMPACT_GAP` apart as Compact selection's
  (`canvas::line_up`); before, each group only moved along one axis, so nodes on one row
  overlapped after Align left. Labels say "(a column)" / "(a row)".
- Canvas selection: the selection's menu and bar offer Align left / top, Align horizontal
  centers (a column) / vertical centers (a row) with 2+ groups, Distribute horizontally /
  vertically (equal gaps, the outermost staying) with 3+, a stack moving as one, by the nodes'
  drawn rects (`Canvas::arrange`, new Lucide align icons); Show agents for the selected task
  nodes; the selection is saved with the canvas (`Canvas::selected`, state format 12) and
  comes back without nodes no longer there; Compact selection keeps parents left of their
  children inside a related group (columns by depth). These were backlog items.
- Canvas node sizes: edges attach to a node as tall as it's drawn (a compact card growing
  with what it shows was measured at its kind's height; heights measured as laid out,
  `Node::drawn_rect`); a node taken off comes back at its size and content size, not only
  its place (`Canvas::remembered` holds whole nodes; state format 11, older places load at
  the kind's size and 100%); resizing a stack's PR node resizes (and rescales) the whole stack,
  kept a column; the canvas menu's Add repo puts the repos' nodes where it was opened
  (`add_repos_at`). These were backlog items.
- Terminal: the workspace's task ids in the output (an agent naming `canvas-arrange`) are
  links like file paths: underlined on hover, a click opens the task, its node in canvas mode
  (next to the terminal's node) or its Task panel otherwise (`link::find_ids`, `OpenTask`).
- Canvas: the workspace's name is printed in capitals (32 px) in the background grid, in the
  dots' color at a quarter opacity, every 10 major squares each way, each row shifted by its
  own fixed pseudo-random number of squares so the names don't line up in columns; they move
  with the grid (`Camera::watermark_spots`).
- Worktree colors moved off the canvas node kinds' hues (violet, cyan, green, orange) as well
  as the agent statuses': fuchsia, pink, rose, yellow, lime, leaf in both presets, so an
  agent's worktree color (on its edges, panels, sidebar) never reads as a node kind; a test
  keeps every worktree color at least 18° of hue from them.
- Canvas: with several nodes selected, a faint dashed rectangle in the selection color (the
  marquee's) is drawn around them all, behind them, so the selection reads as one area now
  that nodes have their own colors.
- Canvas: a selected node's shadow is only a little longer than an unselected one's (5 vs 4)
  and stays dark, faintly tinted with its kind's color, instead of a long bright one.
- Canvas: the zoom bar's "Fit" is an icon (Lucide `scan`, new) with its tooltip, and a new
  "Compact all" button next to it (`canvas_compact_all`) compacts every node as Compact
  selection does, without selecting them first, then fits everything.
- Canvas: a squared, colored look instead of the generic rounded cards: each node kind has its
  own color (new theme colors `canvas_task` / `_agent` / `_pr` / `_repo` / `_panel`), drawn as
  a strip along the node's top, a tinted border and a wash fading down from it; square corners
  and hard offset shadows (in the kind's color once selected) on nodes, menus, the selection
  bar and zoom buttons; square status dots, edge ports and flow dots; plain edges in their
  parent's kind color; a small cross every 4th grid dot.
- Canvas: Compact selection groups related nodes instead of going by reading order alone:
  selected nodes that Select related would link (a task with its agents, their PR nodes and
  panels; agents of one task, even with the task not selected) are packed as one group, its
  nodes left of its panels, and the groups packed in reading order (`Canvas::compact` takes
  each selected node's `canvas_related`).

- Canvas: a node focused before the canvas was first drawn (a panel shown at launch in canvas
  mode) is no longer centered in a 0×0 view, which left it at the top left with the view on
  empty space: the camera jumps to it once the canvas has its size (`canvas_drawn`).
- Canvas: a node's menu (and so the selection bar's "⋮") has "Select related", replacing the
  selection with the node, the nodes it hangs from up to the root (not their other children),
  what hangs from it, and the same thing's other nodes even when not hung from it: a task's
  agents, an agent's task, panels in its worktree and its PR nodes, a PR's agent, a repo's
  worktrees' agents and panels (`Canvas::related`, `Workspace::canvas_related`). Offered only
  when something besides the node is related.

- Canvas: "Compact selection" (the selection's menu, the selection bar's grid button, 2+
  nodes) brings the selected nodes together: each back to its kind's default size (its content
  size kept), packed in reading order in rows of about √n, `COMPACT_GAP` apart, from where the
  selection's top left was, so nothing else moves; a stack's PR nodes stay one column
  (`Canvas::compact`, `canvas::pack`), then frames them as Fit to selection does (eased
  camera move), so they're centered on screen. New `layout-grid` icon.

- Canvas: while nodes are selected, a small bar docked at the canvas' bottom shows what is
  selected and what can be done with it. For one node: its icon and name, its menu's Focus and
  Remove / Hide / Close as buttons and its whole menu behind "⋮" (the same rows, `menu_items`,
  opening upward). For several: "N nodes selected", Fit to selection and Remove N nodes. Its ×
  (or Esc) clears the selection; clicks on it don't reach the canvas under it.

- Canvas: ⌘A selects every node on the canvas (a stack's parts too), to drag them or remove
  them from the selection's menu. Only while the canvas itself has focus: in a panel's text
  box or the task search, ⌘A still selects text.

- Canvas: several nodes can be selected to act on together. ⌘-click adds a node to the
  selection or takes it out; a drag on the empty canvas draws a marquee selecting the nodes it
  touches (⌘ adds to the selection), a click there or Esc clears it. Dragging a selected node
  moves the whole selection; right-click or "⋮" on one opens the selection's menu, "Remove N
  nodes from canvas". Since a plain drag on the empty canvas now selects, it pans with Space
  held or the middle button (scrolling still pans). The selection (`CanvasMode.selected`) is
  a list now, the last clicked one still what ⌥= / ⌥− / ⌥0 size; it isn't saved, as before.

- Canvas: a node being resized no longer shows an empty space before its next section. A
  level now shows once the one before fits with `LEVEL_PEEK` (a hint and a line) to spare, the
  rest clipped until the node is taller (`canvas::fitting`, `level_starts`); before that, the
  room left under its content shows a hint naming what's next ("Taller for latest commits",
  or "Wider to show more" when too narrow: `Hint`, `canvas_view::render_hint`). Task, agent
  and repo nodes past their compact level keep their size like PR nodes, so what's clipped
  stays inside (a repo's open "New worktree" box, an expanded summary still grow them).

## 2026-12-24

- Canvas: a started task's node menu has "Finish task…", which wasn't reachable from the
  canvas. It opens the task's Task panel next to the node with its finish confirm shown
  (`Workspace::start_finish_task`), so what removing the worktrees loses is shown as before.
- Canvas: a tracked PR row's overview lives on its PR nodes. Its stack-wide actions are on the
  top node's buttons (Update from main, or "Behind main", with its run's progress under them;
  Pull all, bottom first, for a stack; Ask agent…; Walk me through / Walkthrough, with
  "Generating…" and Stop or why it couldn't be) and on every node's "⋮" menu, not repeated on
  the lower nodes, which keep their own Pull. Ask agent… opens the sidebar's box
  (`start_ask` / `ask_tracked`) on the top node at any size, the node growing to show it,
  rather than opening the panel. The row's agent's live line / "Needs you" is on the top node
  only, answerable there, its question and answers now counted in the node's levels as on an
  agent's node (`canvas::live_h`, shared). The menu's "Open overview" is now "Open in panel"
  (the TrackedPr panel); the worktree's PR panel is "PR panel"; the badge opens the PR on
  GitHub instead of the overview. The update button's label is shared with the PR panel
  (`stack_updates::update_label`).
- Canvas: task chains as linked task nodes rather than only the Chain panel. A task's node is
  linked to the nodes of the tasks depending on it by a dashed edge in its own color
  (`canvas_dependency`), dependency above dependent, when both are on the canvas
  (`Canvas::dependency_edges`). In canvas mode "View chain" (Task panel, Tasks panel, sidebar,
  palette, and a new row on a chained task node's menu / buttons) puts the chain's tasks on the
  canvas as a column, those there already staying put (`Canvas::add_column`), and fits them in
  view, opening no panel; the Chain panel opens from the node's menu ("Chain panel", next to
  it), and a saved one comes back as before (`open_chain_panel`). A dependent agent's base
  branch that moved or whose PR merged shows as a warning on the edge's middle (checked in the
  background as the Chain panel does), its menu offering the Chain panel's Ask agent to merge
  / rebase and Retarget (run in place), and the Chain panel; a linked stack's merged PR as a
  note. The Chain panel's merge / rebase / retarget logic is now shared
  (`chain_view::base_asks`, `dep_status`, `retarget`).
- Canvas repo node: compact by default (its name and its own checkout against origin; now
  320×43) and richer as it's resized, as the other nodes: its worktrees (branch, changes, PR
  badge opening the PR's node next to it); each worktree's buttons opening its panels next to
  the node (instead of one "Open:" row for the repo); its checkout's latest commits (`git::log`
  in the background, read again once its branch moves), a click showing that commit's diff in
  a Diff panel in commit mode next to the node (the one already showing one of its commits,
  else a new one). The "New worktree…" box shows at any level while open. Levels by height
  through `canvas::fitting_level` (`repo_level`, `RepoFit`).
- Canvas agent node: compact by default (its status dot, name and status; now 240×43) and
  richer as it's resized, as the task and PR nodes: what it's doing, or "Needs you" with its
  question's options and free answer box (or Allow / Deny) typed into its Claude; its
  worktree's row (repo · branch, changes, PR badge / stacked PRs opening the PR's node next to
  it); buttons opening its panels and the PR action it needs run in place (Create PR, …); its
  todo list's current item and its latest work summary as Markdown (Show more). Levels by
  height through `canvas::fitting_level` (`agent_level`, `AgentFit`). Also: a click in a text
  box on a canvas node (an answer, a PR node's form) now keeps the focus there instead of the
  canvas taking it, and doesn't drag the node.
- Canvas PR node: compact by default, richer as it's resized, as the task node: its badge,
  repo, branch → base and state; then its title (two lines, at its default size, now 300×92);
  its changes, worktree and tracked row's agent's live line / "Needs you"; its buttons (its
  "⋮" menu's Update from main, Pull, Ask agent…, Walkthrough, and for a task agent's branch
  Create PR / Create stacked PRs / Link as stack run in place as the Task panel runs them);
  its description as Markdown (a few lines, Show more); and for an open PR its title and
  description to edit, with Generate (optional instructions) and Update. The level-by-height
  logic is now one function both nodes use (`canvas::fitting_level`), and the PR panel's
  title / description boxes and Generate job moved to `pr_edit.rs`, shared with the node's
  form (`PrEdit`).
- Canvas: nodes first. In canvas mode a PR badge or button (Task, Chain, tracked PR panels,
  a task node's worktree rows) opens or focuses the PR's node next to the node it was clicked
  in, not the PR panel: a stack part's badge that part's node (with its stack), a branch with
  no PR its node saying "No PR yet" (`Workspace::show_pr`, `OpenPr` now carries the part's
  branch). Opening a task (Chain panel blocks, Task panel dependency rows, the Tasks list,
  ⌘P, notifications) adds or focuses its node the same way (`show_task`). Each node's "⋮"
  menu gets "Open in panel" for its panel: a PR's PR panel (beside a tracked one's Open
  overview), a task's Task panel (was "Open Task panel"), an agent's Claude (was "Claude").
  Outside canvas mode nothing changes. CLAUDE.md gets a "Canvas nodes" rule.
- Canvas PR node: its repo's name (full path on hover) next to its badge, before branch →
  base, as the branch alone doesn't say which repo the PR is in.
- Canvas menu: a PRs ▸ row lists the tracked PRs and stacks (a click puts one on the canvas
  where the menu was opened, or focuses it when it's there already), and a submenu now
  replaces the menu's rows (under a "‹ Tasks" row going back, ← too) instead of opening
  beside them, so the pointer needn't travel; hovering a row no longer opens its submenu.
- Canvas menu: `/`, a double-click or a right-click on the empty canvas now open a menu of
  actions instead of the task search: Workspace agent, New task, Jira task, Continue from PR,
  Add repo, then Tasks ▸ (All, Proposed, To do, Active, Paused, Finished, with counts: the
  task search with only that filter's tasks, still typable; All also lists tracked PRs) and
  Repos ▸ (the repo's node; focused when it's on the canvas already). Keys: ↑ ↓, → / Enter
  into a submenu, ← / Esc out, Esc closes. What it adds goes where it was opened (a panel
  opened right away too: New task's form; one opening after a wait, as the workspace agent,
  where it would). The burger is as it was (its "Add a task or PR" opens the search) without
  the "/" hint, now the menu's key; the empty canvas' hint says so.
- Canvas repo nodes (`canvas::Item::Repo`, by the repo's folder): the repo's name with its own
  checkout's branch against origin (+ Pull), its worktrees with changes and PR badge, and an
  "Open:" row whose panels go next to it (a panel in the repo hangs from its node when no
  agent or task node is its parent); its menu: New worktree… (the box, in the node), Remove
  from workspace…, Focus, Remove from canvas. Dropped when the repo leaves the workspace.
  Saved format 10.
- Canvas PR nodes: a PR is a node of its own (`canvas::Item::Pr`, by repo folder + branch) with
  its badge, branch → base, title, changes, worktree and its tracked row's agent (live line /
  "Needs you"); a stack is a column of PR nodes, bottom part lowest, each hanging from the one
  below (an edge between them), that drag, select, focus and come off the canvas as one
  (`Canvas::group` / `family`; each still resizes alone). Added from the canvas' search (now
  listing tracked PRs), ⌘P, the sidebar PRs row's "Show on canvas", or a task agent node's
  "PR on canvas" (its PR, or its split stack's parts, next to it). Its menu: Open overview
  (the PR panel next to it), Open on GitHub, Update from main, Pull, Ask agent…, Walkthrough,
  Remove from canvas. Edges between nodes one above the other run top to bottom. A node
  whose PR is no longer tracked or a task agent's is dropped. Saved format 9.
- Canvas task node levels follow its content: `canvas::task_level` works out each level's
  height from what the node draws (title lines, live lines, a line per agent, their buttons,
  the actions' rows, the summary's lines; `TaskFit`) instead of fixed heights measured for two
  agents, so a task with one agent and no summary shows its worktree, buttons and actions
  without a big empty area first. Extra room stays at the bottom; the default 300×112 node
  stays compact. An agent's "⋮" on its status line and worktree row opens its agent node's
  menu (Claude, Diff, PR, Review, Files), its panels going next to the task's node. Long
  titles, statuses, live lines and summaries wrap inside the node (clamped to a few lines;
  the canvas' `render_live_wrapped`, the Task / Chain panels unchanged) instead of running
  one line past it; names on a line are cut short instead.
- Tests can't stall `make test` / `check` / `quick` silently: each test binary runs through
  `scripts/capped-test` (cargo's runner, set only there), stopped after `TEST_CAP` seconds
  (600; 300 in `quick`) in its own process group, so what it started stops too, failing with
  the tests that hadn't finished. The stall seen in tests/task.rs couldn't be reproduced
  (several loaded runs, the tests' Rust-side waits all have deadlines); with the cap, the next
  one names its test.
- The tests' stand-in loops end on their own: the walkthrough stand-ins' wait for `go`
  (tests/walkthrough.rs, tests/tracked_prs.rs: `common::wait_for_file`, 60 s) and the redraw
  script in tests/workspace.rs (60 s). A test that died before writing `go` left its stand-in
  running for good (one for 1.5 h).

## 2026-12-23

- Canvas zoom buttons stay in place: a panel header's content-size % is always shown (100%
  too) in a fixed width, and the zoom bar's % has a fixed width, so − / + / Fit no longer move
  as the percentage changes (a second click on − hit the "90%" that had just appeared).

- A canvas task node grows richer as it's resized, so a big one becomes a task view
  (`canvas::task_level`, thresholds measured for a task with two agents; a bigger content
  size needs a bigger node): a status line per agent; then each agent's worktree as a row
  (repo · branch, changes, PR / stacked PRs, its status and live line); then each row's panel
  buttons (Claude, terminal, diff, review, files, PR) and the task's actions; then its summary,
  three lines with Show more / Show less (a summary's line breaks no longer escape the clip);
  then a button to the full Task panel. The default size stays the compact card; a richer
  node is drawn at exactly its size (taller while its whole summary shows).

- Canvas: a panel opened from a node's "⋮" / right-click menu (a task's Lead / Task diff /
  Task panel, an agent's Claude / Diff / PR / …) goes right next to that node, where it is
  now: the menu passes its node as the parent instead of guessing one from the panel's folder
  (which missed, centering it on the view), and a place remembered from an earlier time on the
  canvas no longer wins. New children stack under only the siblings still next to their
  parent, so ones dragged away don't push them far off.

- A task's lead finds its Dev agents' summaries: `status.json` (the lead's `task_status`) has
  each agent's latest `write_summary` text, rewritten as one arrives, and the "agents
  finished" note and the lead's CLAUDE.md say to read them there. Plex takes the summary files
  as they're written, so a lead looking for them on disk found nothing.

- Canvas zoom fixes: quick clicks on the zoom buttons no longer fall through to the canvas
  (a double-click there opened the task search) and each zooms from the current zoom, not the
  one drawn; ⌘= / ⌘− / ⌘0 zoom the canvas in canvas mode instead of scaling the UI around it.

- Canvas nodes resize by dragging their sides or corners (a panel to that size, a task or
  agent card at least that size; a left / top side moves the node), down to a minimum per
  kind, and each node's content has its own size apart from the canvas zoom (50–200% in 10%
  steps: − / % / + in its "⋮" menu and on a panel's header, ⌥= / ⌥− / ⌥0 on the selected
  node), so more of a terminal or diff fits in a node. Both saved with the node (old canvases
  load unchanged); a panel's content draws while zoom × its size reaches 50%.

- Canvas mode (⇧⌘K, or the title bar's waypoints button), per workspace and saved: the
  workspace becomes an endless canvas of nodes instead of its sidebar, title bar and tabs, to
  see tasks, their agents and the agents' real panels side by side with the links between
  them. Double-click (or `/`) pulls up a task from a search; a node's "⋮" (or right-click) menu
  shows its agents, opens its lead, task diff or Task panel, an agent's Claude, diff, PR,
  review or files, focuses or removes it. Agent nodes show their status, live line, changes,
  PR badge and answer "Needs you" in place. Panels opened in canvas mode land on the canvas next
  to their agent or task, out of any tab; out of it they go back to a tab. Curved edges in the
  worktree's color, moving dots while an agent works; drag to move (⇧ with what hangs off it),
  drag the canvas or scroll to pan, ⌘+scroll to zoom, F fits, 0 is 100%. A burger at the top
  right leaves the mode, switches workspace, adds a task, opens notifications, New task and
  settings. Zoom scales nodes and their contents (the rem size); a real panel draws only from
  50%, and focusing one zooms to 100%. Pure data in `canvas.rs`, the view in `canvas_view.rs`,
  the workspace side in `workspace/canvas_mode.rs`; state format 8.

- A tracked PR or stack opens in a panel of its own (click its sidebar row, "Open overview" in
  its menu, or the palette): its PRs bottom first with their changes, where they're checked
  out and their worktree's panels, Update from main and Pull, its agent's live line and an
  "Ask agent…" box, so a PR can be reviewed without making a task. It also gets a walkthrough
  as a task does: its branches are checked out first, then Claude Code writes it in the row's
  folder (`prs/<row>/`, a `status.json` naming its PRs), each PR's changes since the one below;
  it's saved with the row and its Ask goes to the row's agent. Walkthroughs are keyed by
  `walkthrough_view::Subject` (task or tracked row); `walkthrough_prompt` takes the branches
  either way; a stack row's button (not the row) expands it now.

- The repo folder's own row in the sidebar no longer shows "↓N" + Pull: its repo heading
  does, so it showed twice.

- The sidebar's repo heading shows how the repo's own checkout (usually main, while agents
  work in worktrees) stands against origin: its branch (warning color when it isn't the
  default branch), "↑N" commits not pushed, "↓N" new on origin with Pull when it's only
  behind, both when diverged, "●" for uncommitted changes. Looked at in the background when
  the repo's git dir changes, after pulls and fetches, and every 30 s; origin fetched every 2
  minutes (`git::branch_sync`, `DiffCounts::refresh_head` / `render_head`,
  `Workspace::watch_heads`).

- "Merge main up the stack" also fast-forwards the local main to `origin/main`, so it isn't
  left behind the PRs it was merged into: only when it's just behind and its worktree is clean
  (or it's checked out nowhere: `git::fast_forward_ref`); otherwise it's left alone. The run
  still merges `origin/main` (fetched just before), so local commits never pushed can't slip
  into the PRs.

## 2026-12-22

- Sidebar section headings read "Tasks", "PRs", "Repos" as written: no more spaced capitals
  ("P R S" read oddly for a short label).

- Test fix: "sidebar sections group each task" failed or passed with the number of worktrees
  of the repo the tests run in (workspace 0 opens there and lists them): gpui snaps the task
  block's bounds to half pixels on its own, so its line could end half a pixel past it. The
  check allows that half pixel.

- Tracked PRs: "Ask agent…" on a row (its robot button or "⋮" menu) for small follow-ups on a
  PR or stack without making a task: an inline box for the instruction; Enter checks each
  branch out in a worktree (reusing one it's checked out in; fetched and fast-forwarded, a
  diverged one said in the status bar and merged first by the agent) in the background, then
  starts Claude in the top branch's worktree with a brief (`tracked_prs::ask_brief`: its PRs,
  for a stack each part's worktree and the stack's rules, pushing never forced, commit style)
  ending in the instruction. The row then shows the agent (a chip focusing its Claude) and
  what it's doing or asks ("Needs you" with answers, as task agents' rows); saved with the row
  (`Tracked::agent`), so it's back after a restart while its Claude is; asking again sends to
  the same agent. "Make a task…" in the menu opens New task's form with the row's PRs picked,
  as Continue from PR does. The stack rules shared with PR task agents' briefs are now
  `task::STACK_ONCE` / `STACK_COMMIT` / `STACK_MERGES_ONLY`. The row's "open PR panel" and ×
  buttons moved into its "⋮" menu (Open PR, Stop tracking), and its changes label shrinks:
  a stack row's buttons overflowed the default sidebar width.

- Tracked PRs: a sidebar "PRs" section (between Tasks and Repos, collapsible) listing the PRs
  and stacks you work on, so "Update from main" is one click instead of making a Continue from
  PR task. Tracked when Plex makes or links them (PR panel, Task / Chain panel actions), when
  picked for a Continue from PR task, or with "Add from GitHub" (the PR picker as a popup, Add
  instead of Continue; also in the palette). A PR joins the row of the stack it's in (by its
  base, or a stack found on GitHub). A row: repo · branch, changes, Pull, PR badge or stack
  button (expanding to its parts), the related task or worktree, Update from main (a stack
  update plan of its open PRs, a single PR's too), open PR panel, "⋮" menu, × untrack; merged
  rows say so and "Remove merged" drops them. Saved with the workspace (`tracked_prs`).
  Tracked PRs are in the palette. A tracked stack is offered for update even with a task
  agent's branch in it (was a BACKLOG item). New `tracked_prs.rs`, `workspace/tracked.rs`,
  `workspaces/prs_section.rs`; `stack_updates::render_plan`; `pr_actions::Finished` carries
  its action; `pr_view::Created`.

- A dependent task's agent (started from task A's branch, `TaskAgent::base`) has its branch
  changes counted and shown since A's branch, like its PR, instead of the main branch, which
  added A's changes: sidebar / Task / Chain counts, the task diff and Diff panel's branch mode,
  the walkthrough's uncovered changes and its prompt, the "has changes" check.
  `git::branch_diff` / `branch_counts` take the dependency's branch (local, else
  `origin/<branch>`, else the main branch with no error) and return what they compared with
  (`BranchBase`); labelled "vs task A" (task diff heading, "Branch vs task A", counts tooltip).

- Outdated PR branches: Continue from PR fetched a PR's branch only when no local copy
  existed, so an old local copy (e.g. of stacked PRs made here) was checked out stale, and
  "Update from main" refused every branch with "pull first". Now `git::checkout_worktree`
  fetches it and fast-forwards a branch only behind origin's, and a stack update
  (`stack_update::prepare`) fast-forwards such a branch and goes on; only a diverged branch is
  refused (`Refusal::Diverged`, naming the branch and its worktree, with "Ask agent to merge
  origin/<b>" or "Open terminal"), shown on that branch's row only, the others saying where it
  stopped. New: a "↓N" marker with a Pull button (fast-forward only, `git::pull_ff`) wherever
  a worktree's branch shows (Task panel agent row, Chain panel line and menu, PR panel, sidebar
  worktree heading / menu), counted by `DiffCounts` from the last fetch; "Pull all" (bottom
  first, stopping at the first refused) on the Task and Chain panels; results in the status bar.
- Sidebar less cluttered: "Tasks" and a new "Repos" are section headings (small spaced
  capitals, semibold, muted), split by a divider; "Add repo…" is the Repos heading's "+". Each
  task is a block apart from the next, with a line (new `sidebar_group` color) down from its
  icon along its panels and worktrees; task and repo headings are semibold. A worktree under a
  task drops the `<task id>/` branch prefix its heading already says (`plex · picker`; full
  name in the tooltip, `workspace::task_branch`). "Import from Jira…" and "Continue from PR…"
  are icon buttons on the "New task…" row instead of rows of their own.
- Test fix: `task_view_shows_what_agents_are_doing` writes the agent's summary only once its
  live line shows, as a summary drawn even for one frame keeps its debug bounds (it failed
  under load).
- Fix: a task's `status.json` could be left at an older state: its background writes could
  finish out of order (and shared a temp file), so a lead's `task_status` missed a change.
  Batches are numbered and written one at a time; an older one never replaces a newer one.
- A PR task continuing a stack of PRs (`TaskPr::below`, `task::pr_stacks`) carries lower PRs'
  changes up (docs/TASKS.md, "Stacks: propagation and alerts"): its stack is a stack-update
  plan (no longer skipped as a found stack with agent branches), with "Update the PRs above"
  (each branch merged into the one above in its worktree, pushed, never forced; a conflict
  aborted and handed to that PR's agent, nothing above touched) and "Update from <base>"; out
  of date alerts ("Behind #12: lower changes not propagated", uncommitted changes below) on
  the agent's row, the sidebar heading and tabs, boxed on the top PR, which is otherwise
  marked "Run the app from here: has the whole stack"; the lead's `propagate_stack` MCP tool
  and each PR agent's place in the stack in `task_status`; auto tasks update on their own
  once the worktrees above are clean. Why: changing a lower PR and testing from the top
  without the change must be impossible to miss.
- Continue from PR picks stacks (docs/TASKS.md, "Continue from PR", "Stacks"): the picker lists
  each repo's open PRs once to find a PR's whole chain from bases (`github::open_pr_hits`,
  `hit_stack`), shows "stack 2/3" on such rows and offers "Pick the whole stack (N PRs)" (the
  default) or only that PR. The task saves the order (`TaskPr::below`, `task::pr_stacks`),
  shown bottom → top in New task's form and the task panel. The lead's and PR agents' briefs
  get the stack's order and rules (changes in the lowest PR, commit, merges up, test only from
  the top PR's worktree, no rebase / force-push), so a lower change isn't missed in the top.
  The picker's "already works on this branch" warning says that task's Re-split mustn't be
  used anymore.
- Split stacks no longer refuse to push over a layer PR that GitHub only rebased or updated
  from its base ("Rebase" / "Update branch" force-push it): `stack::leases` (now given the
  `Stack`) fetches the parts and accepts a remote head whose tree is what Plex pushed merged with
  what's below (the base, or the part below; or their merge-base once the base moved again),
  leasing at that head. Seen in "Merge main up the stack", whose rebuild refused; Re-split and
  Restack get it too. Someone's own commits still refuse; in "Merge main up the stack" the
  message now says the merge was pushed and the layers left as they were, without suggesting
  Continue from PR.

## 2026-12-21

- "Merge main up the stack" (docs/GITHUB.md, "Updating a stack from its base"): a stack whose
  bottom branch is behind `origin/<base>` (a task chain, or a stack found on GitHub; checked in
  the background after a throttled `git fetch`) says "Behind main" on the Task panel's agent
  row, the Chain panel, the PR panel and the sidebar, with one button that, after a confirm
  listing the steps, merges `origin/main` into the bottom branch and each branch into the one
  above, pushing each (never forced). A conflict is aborted and handed to the branch's task
  agent (`task::merge_up_brief`), the stack going on once it merged; without an agent it
  stops with a terminal to merge it. Refuses a dirty worktree, a remote branch ahead, a branch
  in no worktree (offering one). A split agent's branch is merged into, then its parts
  rebuilt and pushed with their leases (`stack::rebuild`). New `stack_update.rs` (no gpui) and
  `stack_updates.rs` (`StackUpdates`); `git::fetch`, `merge`, `push_branch`,
  `ref_lacks_commits_of`, `has_changes`.
- Create PR / Create stacked PRs / Link as stack where you look: on the Task panel's agent row
  and in the Chain panel's agent "⋮" (with Retarget), run in place instead of opening the PR
  panel, offered only where they apply; a failure (gh logged out, stack extension missing, …)
  shows under the agent with its fix run in a terminal. The PR panel's create / link /
  retarget / setup-step code moved to `pr_actions.rs`, shared by all three; results are saved
  as the PR panel's are, and the stack found on GitHub is looked up again after linking; a stack
  GitHub reports as linked gets no Link as stack or Retarget. Removes the backlog item on the
  Chain panel opening the PR panel.
- Stacks found on GitHub (docs/GITHUB.md, "Stacks found on GitHub"): with each branch's PR
  lookup, the stack its open PR is in, from GitHub's stacks API (`gh api
  repos/{owner}/{repo}/stacks?pull_request=N`, what gh-stack reads too; no extension needed),
  else inferred from the open PRs' bases (`github::branch_stack`). A task agent's linked state
  now follows GitHub, so a stack linked on the website or with `gh stack` shows as linked (no
  Link as stack) and, once its bottom PR merges, the PR and Chain panels say GitHub retargets
  and rebases it instead of offering Retarget / Ask agent to rebase. A plain worktree in a
  found stack shows its stack button in the sidebar heading and the PR panel. Removed the
  backlog's "Reading a stack's linked state from GitHub".
- Chain panel (`chain_view.rs`, docs/TASKS.md "Stacked PRs across tasks"): a chain of dependent
  tasks (every task linked through dependencies either way, `task::linked_chain`) as one
  waterfall, top first as the split view draws a stack: a block per task (id · title, state,
  opening its Task panel), a line per agent (repo · branch, diff counts, PR badge or stacked
  parts, its live line or "Needs you", a "⋮" menu with its Claude, panels, Split, Ask agent to
  merge / rebase, Retarget and Link as stack), and between blocks what each agent's branch is
  stacked on with "Task A's branch moved" / "PR merged". Opened from any task of the chain (the
  same panel, not a second one): the Task panel's "View chain" (link icon in its title row, for
  a task with dependencies or dependents), the Tasks panel's and sidebar's link icon (now also on a task only others depend on), the palette
  ("Chain: …"); saved with the session. The Task panel's live line, PR badge and stacked parts'
  badges became shared functions (`task_view::render_live`, `render_pr`, `render_stack`), and
  its agent row now says "Task A's branch moved" / "PR merged" too (from the backlog). Its icon
  is Lucide's `link`, as the dependency hints'.
- README shortened: install, main features and getting started (workspace, repos, tasks, PRs,
  stacked PRs), details left to the docs.
- Stacked PRs across dependent tasks (docs/TASKS.md, "Stacked PRs across tasks"), phase 2 of
  task dependencies: an agent started from a dependency's branch saves it (`TaskAgent::base`),
  so its PR (or a split stack's bottom part) merges into the dependency's PR branch, not main,
  and shows only its own changes. Its PR panel says "Stacked on task A's PR #N", refuses
  Create in plain words while that branch isn't on GitHub, links the chain's PRs bottom first
  as one stack ("Link as stack", `gh stack link`; saved as `TaskAgent::chain_linked`), and
  when the dependency's branch moved or its PR merged offers to have the agent merge / rebase
  (follow-up work) and to retarget the PR (`gh pr edit --base`). The task panel's agent row
  and the sidebar show the chain's PRs as the stack button. The lead's "Builds on" says so.
- Task dependencies and chains (docs/TASKS.md, "Dependencies and chains"): a task can depend on
  others (picked in New task's / the edit form, or `depends_on` in the workspace Claude's
  `propose_task`, checked against the `tasks.json` Plex keeps), so work that builds on other work
  waits for it. A to-do task with a dependency not done is Blocked (Start / Run ask first); its
  panel lists what it depends on and what depends on it. Its agents start from a dependency's
  agent's branch in the same repo (`git::add_worktree_from`), and its lead's `CLAUDE.md` says
  what it builds on. "Run chain" runs the dependencies in auto mode and queues the rest, run as
  each dependency's lead says it's done. New icons `link` and `workflow` (Lucide).

## 2026-12-20

- Split panel: a resizable file list left of the hunks lists the shown layer's files (name,
  muted folder, +/− lines; a click scrolls to the file); files collapse one by one (chevron on
  their row) or all at once, remembered by path across reloads and moves. Tabs and the stack's
  layers say `5 files +120 −45` (the diff's colors) instead of hunk counts, and "Move to ▸" is a
  colored button that's easy to spot.
- PR panel's stack view: each part's row shows what goes into its layer as the compact
  `3 files +120 −45` label (with a tooltip), so the layers' sizes show at a glance. Counted in
  the background from the branch's hunks and the stack's saved sides (`stack::layer_counts`),
  else from the parts' branches (`git diff --numstat`) when the branch has uncommitted changes;
  counted again when the stack changes or reloads.
- CLAUDE.md: agents ask before re-running the tests when the only changes since they last
  passed are docs or comments, instead of spending another slow full run on them.
- Sidebar: a worktree's stacked PRs show as one stack button (layers icon + how many PRs)
  instead of a badge per part, which pushed the worktree's name out of the heading. Hovering it
  lists the parts top first (PR number in its state's color, opening it on GitHub, the title
  once looked up, layer · branch); clicking it still opens the PR panel. The branch's own PR
  badge is left out when it's one of the stack's.
- Fix: an agent's live line showed the raw shell command (`Running: cd /…/worktrees/t-1; make
  fmt >/dev…`) when Claude gave its Bash call no description. It now names the programs the
  command runs with their subcommand (`Running make fmt, cargo clippy`), leaving out `cd`s,
  env assignments, paths, flags, redirections and quoted text.
- Fix: Re-split, Restack and Create stacked PRs could overwrite commits someone else pushed to a
  part's PR branch: the bare `--force-with-lease` compared with the remote-tracking ref, which
  any fetch moves. Each part now saves the commit Plex last pushed (`pushed`) and is pushed with
  `--force-with-lease=refs/heads/<part>:<pushed>`; Re-split and Restack first check the parts'
  remote heads (`ls-remote`, in the background) and refuse, building nothing, when a PR has
  commits Plex didn't push. The split panel and the PR panel's stack view warn ahead of time,
  git's "stale info" refusal says the same in plain words, and stacks saved before adopt a part
  whose remote head is its local branch.
- Task panel: the live line under a lead's or agent's row says what it works on (its fresh
  progress note, else its todo list's current item from `TodoWrite`, with "(n/m done)"), with
  the tool it runs as smaller detail after it (all of it on hover), instead of just the
  command. Agents are told to report progress at each new part of the work.
- Task panel: a question a lead or agent asks (`AskUserQuestion`) shows under its row, with a
  button per option and a box for a free answer typed into its Claude (single question, one
  choice; others are answered in its Claude, opened by the button kept next to "Needs you"). A
  permission prompt gets Allow (its "1. Yes") and Deny (Esc). Keys checked against Claude Code
  2.1.308's prompts.
- Task panel agent rows and the sidebar's worktree rows show the worktree's branch changes
  (`3 files +120 −45`, as the task diff counts them), so you don't open the diff to check;
  counted in the background by `git::branch_counts` (`--numstat` + untracked files), shared in
  the workspace's `DiffCounts`, again whenever an agent's hook reports something; the Task
  panel's opens the task diff.
- Task panel: an agent's stacked PRs button moved from its row of panel icons to its heading,
  next to its PR button, and is highlighted once its stacked PRs are made (as the PR button is
  with a PR), so it shows which of the two was created.
- Fix: the tab titles' panel icons were invisible, as they had no color of their own (gpui
  doesn't paint an svg without one); they now take the tab name's color.
- Fix: the tab titles' panel icons were drawn over the name, as their overlap's negative
  margin made their stack 0 wide in layout; each but the last now sits in a narrower slot.
- Panel headers show their panel type's icon before the title (a robot for Claude Code, etc.),
  and each tab's title shows the icons of the kinds of panels in it: one per icon, at most 3,
  in panel order, stacked and slightly overlapping (tooltip: their names). Tells panels and
  tabs apart at a glance.
- Stacked PRs in layers: a split has three default layers, Logic → Tests → Docs & comments
  (tests get a PR of their own where they can be separated), each with a name and an
  instruction Claude sorts the hunks by. The split panel's stack diagram is where layers are
  managed: "+" adds one above any layer (or at the bottom), a "⋮" per layer renames / edits its
  instruction, splits it in two (only its hunks re-sorted by Claude), merges it with the one
  above / below, moves it up / down, or removes it (its hunks to a layer picked). Tabs are one
  per layer; "Move to ▸" moves a hunk or file to any layer. Build and Restack work for N parts
  (each part = the merge-base plus the layers up to it; the top one is the branch's tree), `gh
  stack link` gets all parts bottom to top, middle parts say "then". Empty layers are skipped
  (no branch, no PR) unless they have a PR (refused). PRs of merged or removed layers are left
  open on GitHub, and the panel says so; a PR whose base changed shows it, Update retargets it.
  Stacks saved before load as their two layers, branches unchanged. Asked for: more than two
  layers, the user's own ones, and tests separate.

## 2026-12-19

- Closing or hiding a tab's last panel closes the tab: a Tasks or Settings tab (or any other)
  stayed open, empty, still named after the panel that was in it. The only tab's last panel
  leaves an empty tab, as closing the last tab does.
- Agents run the full check once, not over and over: an agent ran `make check` several times and
  the lead again, so tasks in parallel kept every core busy (the full test run is ~200s). Dev
  agents' briefs (`task::CHECK_STYLE`) now say to run only the changed code's tests plus the
  linter while working, the repo's full check once on the final commit, and to say in the
  summary that it passed on which commit; the lead's `CLAUDE.md` and "agents finished" note say
  not to re-run it for such agents, only when combining work or when an agent didn't report it.
  General wording (Plex works on any repo); this repo's CLAUDE.md says the commands, with a new
  `make quick [TEST=<file>]` (fmt check + clippy + one test file).
- Tasks panel: no more empty gap between the filter chips and the first task. With a task whose
  summary wraps, taffy sized the chips' row (a flex item of the panel's column) as if a chip sat
  on each line. The panel's scroll area is a plain block now, the rows a column inside it.
- New panels pop up once a tab shows 3 (`POPUP_AT_PANELS`): every opened panel used to split
  into the active tab, which quickly became unmanageable. Below 3 a new (or shown hidden) panel
  still splits in; from 3 on it opens in a popup over the tab's panels (dimmed backdrop,
  focused) with the panel's header plus "Keep as panel" (splits it in, any number of panels),
  Hide and Close (agents: Hide only, closing from "⋮" as in the layout); Escape or a click
  outside hides it (still in the sidebar, agents keep running). One popup at a time: another
  replaces it, the previous hidden; showing a panel already in the layout focuses it and hides
  the popup's; switching tabs hides it too (simplest). Not saved (its panel saves as hidden),
  not draggable (it covers the layout; "Keep as panel" or "⋮ → Move to tab" instead). Drawn
  as an overlay, not `deferred`: gpui panics on a deferred draw inside another, and panels'
  menus are. In a terminal Escape stays the shell's (Claude's interrupt). Also fixed: a
  panel header's Close also focused the closed panel, leaving none focused.
- Tests never run the real `gh`, `claude`, `acli`, `zed`, `osascript` or `ioreg`: a test build
  (`plex::IN_TESTS`: unit tests, or tests/ through the lib's `test-support` feature, a
  self dev-dependency) resolves a program given by name to a missing path, finds no acli or
  Zed, shows no macOS banner and reads no GPU time. One `cargo test` ran ~768 real
  `gh pr list` calls (PR badges looked up on the test's thread), and agents' shells could
  start the real Claude Code; with several agents' `make check` that hit GitHub rate limits.
  Tests with scripted fakes set them by path, as before. `cargo test`: 130s → 78s; with
  logging stub CLIs first on PATH none of them ran. Also fixed a race in the tests' Claude
  stand-ins (their `started` file could be read half-written), now written aside and moved.
- `make install`: release build installed as `~/.local/bin/plex` (`BIN_DIR=` to change), the
  README's two install steps in one. Running an installed copy keeps agents' hooks off
  `target/debug/plex`, which any build in the main checkout replaces.
- Task panel: each agent has a row of panel icons under its heading (Terminal, its Claude,
  Diff, Code review, File, Pull request) opening that panel in its worktree through the
  sidebar's "Open:" path (`OpenInWorktree` → `open_new_panel`), then Split (stacked PRs),
  moved there from the heading, which keeps the PR's state badge; its Claude icon focuses the
  agent's own Claude rather than starting another. The lead's heading gets one too: its Claude, the task diff and
  review, and the walkthrough once there's one. Gets to an agent's panels without finding its
  worktree in the sidebar. Opening a Diff there or from the sidebar now focuses the repo's
  open diff instead of adding a second one, as Review, File and PR already did (⇧⌘G's New diff
  still always opens one); terminals still open
  a new shell each time. Panel buttons' tooltips no longer show empty "()" without a shortcut
  (`PanelType::tooltip`).
- An agent's or worktree's branch now always shows with its repo, as "repo · branch"
  (`workspace::repo_branch`; `Workspace::worktree_label` returns it), in the worktree's color:
  panel headers (and so the palette / drag preview), palette worktree and "Remove worktree"
  items, the sidebar's task worktrees, Task panel agent rows and finish confirm, task diff /
  review section headings (now colored), the walkthrough header, split and PR panel headers
  (the split one named the worktree folder, not the repo) and agent notifications. With several
  repos a branch or agent name alone didn't say which repo it was in.
- Sidebar: each task also lists the worktrees its agents work in (`repo · branch` in the
  worktree's color, with its panels and "Open:" row) under its own panels; they stay listed under
  their repos too. Task, repo and worktree headings collapse with a chevron (Collapse / Expand),
  saved per workspace in state.json (`collapsed` keys; a worktree under a task collapses apart
  from under its repo). Makes a sidebar with several repos and tasks easier to organize; covers
  the backlog's "Sidebar worktree headings: collapse them". The worktree rows are drawn by one
  function (`render_sidebar_worktree`) for both places.
- Stacked PRs are real GitHub stacks now: after making a split branch's PRs, Plex links them
  with `gh stack link <bottom PR> <top PR>` (GitHub's `gh stack` extension), as chained PRs
  show as plain PRs until linked. A setup step shows how to install the extension; a failed
  link keeps the PRs and offers "Link as stack". The stack saves whether it's linked; Restack is
  only offered for an unlinked stack, as GitHub rebases a linked one itself after the bottom PR
  merges. Findings (no repo setting needed, exit codes) in docs/GITHUB.md.
- Split panel: Logic and Docs & comments are tabs (with hunk and file counts) instead of one
  long list, and a diagram shows the stack it makes: base ← logic part (merges first) ← docs
  part (on top).
- PR panel of a split branch: one stack view instead of Branch / Logic PR / Docs PR tabs (no
  whole-branch PR next to the parts): the parts bottom first with branch → base, PR title and a
  collapsed description (raw or Markdown preview), Generate / Update per part, and one "Create
  stacked PRs" button making the missing PRs bottom first and linking them.
- Task panel: the task's summary, the lead's summary and agents' summaries collapse to about
  four lines (faded, with an Expand button) when longer, so they don't push the plan, agents
  and changes off screen; Collapse folds them again. Long is guessed from line count and
  length; what's expanded is kept per task and block, in memory.
- Agent panels (any panel with a running Claude: a task's lead or Dev agent, the workspace
  agent, a Claude in a repo) are hidden by ⌘W and have no X, since closing one stops its
  agent and you usually just want it out of the way; it stays in the sidebar. "Close and stop
  agent" is in the panel's "⋮" menu instead, asking first ("Close and stop the … agent?",
  Cancel the default) for a task's lead or Dev agent. The workspace agent's closes without
  asking, as its sidebar row resumes its folder's last session (like after its Claude quits).
  Plain terminals and other panels keep closing with ⌘W / X.
- Tests: `picking_a_hidden_panel_shows_it` opens an empty temp folder instead of the plex repo,
  where a worktree branch named like "hide panel" outranked the action in the palette search.
- Status bar: what Plex itself uses, at its left: CPU (last 2s, 100% = one core), GPU (Apple
  silicon: the process's GPU time from the IO registry via `ioreg`, as task_info's GPU field
  stays 0) and memory (its footprint, as Activity Monitor shows). Sampled every 2s in the
  background, in its own `UsageView` so a sample doesn't make `Workspaces` re-save its state.
- Tasks panel: the filter chips still wrapped one per line (`w_full` resolved against an
  unknown width); the chip row now sits in a plain block, whose width taffy knows before
  wrapping. The test checks the chips share a line.
- Tasks panel: the filter chips were stretched very tall and rows overflowed the panel. A
  multi-line summary under `line_clamp` overflows inside gpui (a panic in debug builds, no
  clamp in release), so the row's preview is now one line; the chip row gets a definite
  width so taffy doesn't measure it one chip per line.

## 2026-12-18

- Stacked PRs: a task agent's branch can be split into a logic PR and a docs & comments PR
  stacked on it, so reviewers focus on the logic. Claude Code sorts the branch's hunks, the
  new split panel lets the user move hunks and files between sides, then Split builds
  `<branch>-core` and `<branch>-docs` with git plumbing in a temporary index (the agent's
  branch and worktree are untouched; uncommitted changes are refused). The PR panel picks a
  part to create / edit its PR (Generate per part, with the right base), Re-split keeps the
  sides already chosen and sends only new hunks to Claude, and Restack moves the top part onto
  the base branch after the bottom one is squash-merged. Both parts' PR badges show on the
  agent's row and the sidebar (`PrStatuses` per branch now). Saved as `TaskAgent::stack`.

- Import from Jira: a sidebar row under "New task…" (next to "Continue from PR…") and a
  palette action open New task's form with its Jira search, like the Tasks panel's Jira
  button, so a task can start from a ticket without opening the Tasks panel first.

## 2026-12-17

- Continue from PR (replaces "Task from a PR"): the Tasks panel's "Continue from PR", a sidebar
  row under "New task…" and a palette action open a PR picker where several PRs can be picked
  (across the workspace's repos), then Continue. The form shows them as rows above "What needs
  to be done?" (title from the first, `+N`; id `pr-<N>`; their pages as links; an empty summary
  becomes "Address review comments and fix failing checks."). A PR another task works on no
  longer redirects to it (nor reopens a finished one): its row warns that both may share the
  worktree. `Task::pr` became `prs` (an older single `pr` still loads); Start / Run checks out
  every PR's branch as an agent (`<repo>-<N>` when a repo has several), and the lead plans as
  usual instead of summarizing and waiting: PR work goes to those agents by naming them in
  `propose_plan` (allowed for PR agents no Claude ran in yet, `waiting` in `status.json`) or
  with `message_agent`. So a PR is picked up with what's left to do, not only reviewed.
- Fix: a worktree's PR badge kept the old branch's PR after switching branches (e.g. a
  checkout in a terminal): PR statuses were looked up only once per worktree path. A worktree
  reload now forgets and looks up again the PR of any worktree whose branch changed
  (`PrStatuses::branch_changed`, also re-running a lookup that was in flight).
- Task from a PR: an open GitHub pull request can be continued as a task ("From PR" in the
  Tasks panel, "PR" in New task's form: a search over the workspace repos' open PRs through
  `gh`). A task that has it already is shown (a finished one reopened: worktree made again,
  lead told); else the form is filled in from it and the task keeps it (`Task::pr`, a PR badge
  on its row and panel). Starting it checks the PR's branch out in a worktree, registered as an
  agent on that branch (`git::checkout_worktree`, fetching it when it's only on origin), and
  starts only the lead, told the work is done: it gets the PR's state, summarizes it and waits
  for the user. So a PR made outside Plex gets the task features too. A follow-up brief no
  longer says the agent worked on the task before (a PR's agent didn't).
- The lead sends follow-up work to a started agent itself (`message_agent`), right away, no
  review: it used to come as a plan card ("Plan proposed by the lead", "Start Dev agents") that
  didn't say it was a message to a running agent. The agent's row shows what it was asked last.
  `propose_plan` is for new agents only now, and the lead can take a plan back
  (`withdraw_plan`), so telling it to drop one clears the card.
- Task panel regrouped, its buttons were piled in one wrapping row: the title on its own line
  with Open in tab and a new "⋮" menu (Edit, Finish task…, Delete task…), where the task is
  under it (state · N agents), then one bar of what to do now (Accept / Discard, Start / Run,
  or Lead with Pause / Resume next to it); Diff, Review and Walkthrough in a "Changes" section
  under the agents, "Generating walkthrough…" on its own line under them; the finish confirm
  right under the controls.
- Walkthroughs generate on click: "Walk me through" runs `claude -p` in the background in the
  task's folder (read-only tools, git's read-only commands, Plex's `propose_walkthrough`)
  instead of pasting a prompt into the lead's terminal for the user to send. While it runs,
  the task panel, task diff and Walkthrough panel show "Generating walkthrough…" with a
  spinner and Stop; a failure or a run that proposes nothing is reported. Once there's a
  walkthrough, only "Walkthrough" is offered (no second "Walk me through"); its panel gets
  Re-generate. The step header names the repo first (repo · file:lines · agent). Walkthroughs
  are now flow-first and granular: an overview step in prose (no code; new), then the few
  lines that shape each flow, at most 20 per step (was 200), routine changes skipped. All
  because the old ones were a hunk per step with a short note, and waited on the user.
- "Walk me through" (task panel, task diff) is disabled, muted, with a tooltip saying why,
  until a Dev agent's branch has changes: there's nothing to walk through before. The task
  panel checks the agents' branch diffs in the background when its agents or what they're
  doing change, and again on hovering the disabled button; the task diff uses its sections'
  loaded diffs.
- Task walkthroughs: "Walk me through" (task panel, task diff) asks the lead for a
  step-by-step tour of the changes in the order the code runs; it answers with a new lead-only
  MCP tool `propose_walkthrough` (`walkthrough.json`, taken once; each step's agent, file and
  lines checked, a path outside the worktree or lines not in the file kept as that step's
  error while the rest shows). A new Walkthrough panel (opens in the task's tab) shows each
  step's explanation over its code (diff lines where it changed, file lines elsewhere), Prev /
  Next with ←/→ and a step list, "code changed since" when the lines' hash differs, then the
  hunks no step shows. Comments on a step's diff lines go into the worktree's review; Ask sends
  the lead a question with the step's code. Saved with the task (and its page), asking again
  replaces it. So a task's change can be read as a flow, not as diff order or long summaries.
- Task notifications come from real events, once, saying what they're about: "plan ready to
  review" only when the lead proposes a new or changed plan (with its note, else its agents;
  none in auto mode, where it starts right away), no longer when the state goes back to "Plan
  ready" after a chat; the "all agents finished" and auto lead "waiting for you" ones are gone.
  Instead the lead calls a new lead-only MCP tool `notify_user { kind: needs_you | done,
  message }` (`notice.json`, taken once), told in its `CLAUDE.md` to use it only when the task
  is done or blocked on the user. A permission / question entry says what's asked (the hook's
  activity line). A task's new notification replaces its earlier unseen one of the same kind.
  So one event is one notification.
- Diff panel: a Commits button (Lucide `history`, next to the mode toggle) opens a list of the
  50 latest commits on HEAD (short sha, subject, author, relative date; arrow keys, enter,
  escape), loaded in the background and refreshed with the repo. Picking one shows what it
  changed (vs its first parent; the root commit vs the empty tree) under a header with the
  commit and a button back to the uncommitted changes; the mode (`DiffMode::Commit(sha)`) is
  saved with the panel and older saved modes still load. Expanded context lines come from the
  commit's files (`git cat-file`). Review comments, tied to working-tree lines, are hidden on
  a commit's diff (lines can still be selected, copied and sent). A sha that's gone shows an
  error. So past commits can be read without leaving the panel. New `git::log`, `commit`,
  `commit_diff`, `file_lines_at`.
- Diff refresh no longer runs `git rev-parse --show-toplevel` twice: `git::diff` /
  `branch_diff` take the repo root the panel already has; `hunk_starts` reuses `hunk_ranges`
  (REFACTORING D6, removed).
- Pull requests: whether a worktree's branch has a PR shows on task agents' rows (icon and
  `#123` colored by open / draft / merged / closed, new Theme colors `pr_*`, a button opening
  it on GitHub, a refresh button on "Dev agents") and on worktrees in the sidebar, so it's clear
  without opening the PR panel. Looked up lightly (`github::branch_pr`, no setup checks) and
  kept per worktree in the workspace's `PrStatuses`, shared with PR panels. The PR panel now
  finds the newest PR of any state: a merged / closed one shows as a line above the create
  form (done from BACKLOG: "showing closed / merged PRs").

## 2026-12-16
- Tasks: a plan naming an agent the task already has gives it follow-up work in its same
  worktree and branch (brief `agents/<name>/follow-up-<n>.md`, typed into its Claude or its
  session reopened), instead of failing with "There's already an agent … in this task." So the
  user can ask the lead for updates after the agents finished. The plan card marks such agents
  "continues"; a name twice in one plan or in another repo fails clearly; `propose_plan`'s
  description and the lead's `CLAUDE.md` say how.
- Notifications: a bell at the right of the title bar lists the last 20 (newest first, with the
  workspace when another and how long ago; Clear), with a dot (new Theme color
  `notification_dot`) until opened. They come when an agent needs you (permission or a
  question, an auto lead waiting, a plan ready) and when a task's agents are all done or a
  Claude outside tasks finishes, only on entering that state and not while you're looking at
  it; a macOS banner too while Plex isn't in front. Clicking one opens its agent or task. So
  agents working in the background don't need watching.
- Task panel: a working lead's or agent's line on what it's doing starts with a spinning
  loader (Lucide `loader-circle`), so a line that hasn't changed in a while still shows it's busy.
- Tasks list: clicking a task with no panel open switches the Task panel right next to the
  list (`Layout::neighbours`) to it, instead of opening a new panel per task clicked through.
  Not New task's form, a task being edited / started / finished, or a panel in a task's tab;
  an open task is still focused, and without a Task panel next to the list one opens as before.
- PR panel: the Description has a Preview / Edit toggle (icon by its label, in the create form
  and for an open PR) showing the current text rendered as Markdown, including what Generate
  just wrote, to check a description before sending it. The drawing of Markdown blocks moved
  out of the file preview into `markdown_view.rs`, shared by both.
- Task overview: while the lead or a Dev agent works, a live line under its row says what it's
  doing ("Editing src/github.rs", "Running: Run the tests", or a note it wrote); its summary
  shows there once it's done; "Needs you" with a button to its Claude when it waits for a
  permission or an answer. Following a task needed every Claude panel open. The line comes from
  a `PreToolUse` hook now run for every tool (~6ms per run, release build; was only
  AskUserQuestion), overridden by a fresh `report_progress` note (new MCP tool, lead and agents,
  asked for at milestones). `status.json` is only rewritten when it changes, as hooks now report
  every tool call.
- Closing a task's running Lead or Dev agent panel (its close button or ⌘W) asks first, as it
  stops the agent: Hide (keeps it running), Close and stop agent, or Cancel. Closes Plex does
  itself (finishing a task, removing a worktree or repo) don't ask.
- A Claude started again by hand in a task's folder or agent worktree (e.g. after it quit) is
  titled "Lead" / "Dev" like one Plex started, not "Claude", so its header says its role.
- Plex's agents (workspace Claude, Lead, Dev agents) commit with one short sentence and no
  "Co-Authored-By: Claude" trailer: their `--settings` turn off Claude Code's commit / PR
  attribution (`attribution`, plus the older `includeCoAuthoredBy`), and their prompts say how
  to write commit messages. The trailer cluttered the user's history.
- PR panel: Generate takes optional extra instructions, typed in a box above the Description
  (added to Claude Code's prompt, winning over its defaults; kept for regenerating), and its
  descriptions are short by default: only the main changes, no file-by-file restating, a
  template filled in briefly, and concrete examples (JSON, calls) for API changes. Generated
  descriptions came out long and couldn't be steered.
- Up to 20 task panels can be open (was 4, the limit for every panel kind): they're light
  (text only), and following several tasks hit the limit.
- Fixed: deeply nested splits (many panels, each opened next to the last) froze the UI: a
  split's second side had no cross size, so layout ran 2^depth times (12 panels took 11s).

## 2026-12-15
- Compact sidebar view, toggled next to "Open config" in the sidebar header (saved with the
  session): a group's open panels show as one row of icons (title, ⌘<n> and agent status on
  hover / as a dot), and the "Open:" row, "New worktree…" row and the repo / worktree remove
  buttons move into a "⋮" menu on the repo and worktree headings. Subagent rows are left out.
  The full view lists a row per panel, which gets cluttered with many worktrees and panels.
- Task summaries are short by default: the Lead and Dev agents are asked (in `write_summary`'s
  description, their briefs and the Lead's CLAUDE.md) for a few one-line Markdown bullets, no
  prose, so the overview reads at a glance; more detail is for the user to ask the Lead.
- Task worktree agents are now "Dev agents": their panels are titled "Dev" (as the Lead's is
  "Lead"), the task overview lists "Dev agents" and starts them with "Start Dev agents", and
  their briefs and the Lead's prompts say so. With the Workspace Agent: Workspace, Lead, Dev.
- Jira search moved from a popup over the Tasks list (it looked like broken layout) into New
  task's panel: the Tasks panel's Jira button opens New task's form with the search on top,
  and a picked ticket fills the form in place; the form's own Jira button reopens it. The
  Jira button now reads "Jira", and New task's "+" icon shows (it had no color set).
- Pull request panel: "Generate" next to the description, in the create form and for an open
  PR, has Claude Code (`claude -p`, no tools or MCP servers, in the background) write it from
  the branch's commits and diff since the base branch (capped at 100 KB), the title, and the
  repo's PR template when there is one (GitHub's locations, any case, `.md` / `.txt`, a
  `pull_request_template/` folder's first file; never through a symlink out of the
  worktree). Without a template a hint under the box says so. Errors show like the panel's
  others. Finding `claude` also looks in `~/.local/bin` and `~/.claude/local`. New `sparkles`
  icon. Checked that a task agent's PR button opens / focuses the same panel as the sidebar's
  (new test). Tests: template lookup, prompt, diff cut; generate with a stand-in `claude`
  (fills the body from the template, an open PR, failures), the hint.
- README brought up to date: a feature overview (workspaces, panels and tabs, Workspace Agent,
  tasks, GitHub PRs, Jira), optional `gh` / `acli` requirements, where task folders live, and
  the tab, file finder, settings, New task and hide-panel shortcuts.
- Tasks panel: New task from Jira (ticket button). A popup checks Atlassian's CLI, `acli`, is
  installed and signed in (in the background, every click until it's ready once), showing the
  install or sign-in steps with copy buttons and Check again; then searches Jira as you type
  and fills New task's form from the picked ticket (key, summary, description converted from
  ADF to Markdown, browse link). Plex keeps no credentials: acli does. New `src/jira.rs`,
  `src/jira_search_view.rs`, `ticket` icon. Tests: acli lookup, check, timeouts, JQL, JSON and
  ADF fixtures with fake acli scripts; UI tests for each popup state and filling the form.
- Tests: file preview tests waiting for text in a terminal also find it when the terminal
  wrapped it onto the next row, so `sent_path_is_relative_to_the_terminal_folder` passes when
  run from a deeply nested folder (a task worktree), where the sent path is longer than a row.

## 2026-12-14
- GitHub pull requests (docs/GITHUB.md): a Pull request panel for a worktree's branch, opened
  from the sidebar's "Open:" row, a task agent's row in its task panel, or the palette. It
  checks what's set up (gh installed, logged in, a github.com remote, a branch that isn't the
  default) and shows the first missing step with what to do: copy or run `brew install gh`,
  run `gh auth login` in a terminal, "Check again". Then it creates the PR (pushing the branch
  first if needed; a task agent's starts with its task's title and its work summary) or edits
  an open PR's title and description. Talks to GitHub through the `gh` CLI (`src/github.rs`),
  so Plex holds no tokens and adds no crates. Saved with the session. `find_on_path` moved to
  paths.rs for it. Tests: parsing and args; check / create / edit against a real repo and a
  stand-in `gh`; the panel's setup step, create form, update, and a task agent's restored
  panel. Started REFACTORING X1 with `tests/common/mod.rs`.
- Terminals: shells no longer outlive the process (seen after test runs as stray `zsh`
  processes stuck starting). A shell is hung up when its panel closes, by a thread that died
  when the process exited right after, and open terminals were left to the PTY closing, which
  `login` ignores while it starts the shell. Running shells are now tracked and hung up at
  exit (`atexit`), when tests finish and when the app quits. Test: a child test process leaks
  login shells at many points of their start and exits; none may survive.
- Terminals (shells and Claude panels together) are capped at 20 per workspace instead of 4
  (`MAX_TERMINALS`), so more agents can run at once; redraw pacing keeps that usable. Other
  panel kinds stay at 4. Tests lower it (`set_max_terminals`) so they
  don't start 20 shells.
- Sidebar: the Tasks heading's "N proposed" is clickable, opening (or focusing) the Tasks
  panel on its Proposed filter (`Workspace::open_tasks_filtered`), so proposed tasks are one
  click away. The Board button keeps the panel's filter. Test: from no panel and from an open
  one on another filter.

## 2026-12-13
- Tasks: auto mode ("planless"), so a clear task starts with one click. Run (task panel and
  Tasks list, on a to-do task) and Create and run (New task) start the lead in the background
  (its panel hidden, or in the task's tab unfocused); the plan it proposes starts its agents
  right away, also in the background, while a plan failing the checks stays for review and the
  lead is told why. The lead and agents are told to ask the user (AskUserQuestion) rather than
  guess. `start_agents` no longer needs the task panel; its errors are kept on the task.
  Claude asking a question (AskUserQuestion's `PreToolUse`, hooked for that tool only) counts
  as needing you, shown as "Needs you"; an auto task whose lead stopped without a plan or
  agents is "Needs you", and a task tab's dot follows its task. No more "Do you trust this
  folder?" for the workspace Claude and leads: their shell runs `plex --trust-folder` on the
  workspace's own folder first (new `claude_trust.rs`; a trusted folder covers its subfolders,
  checked in Claude Code 2.1.308). Tests: Run / Create and run / Tasks-list Run, auto plan
  starts agents, invalid auto plan, needs-you states, trust JSON update, hook mapping.
- Tabs: renaming is discoverable. Each tab has a pencil button next to its "x" (on hover)
  and a right-click menu with Rename tab / Close tab
  (`Menu::Tab`); before, only double-clicking the name renamed it, which nobody found.
- Sidebar task rows: on hover, the state dot / icon gives way to a close button (tasks not
  active: closes the panels in the task's folder, taking it off the sidebar) or, for active
  tasks, a hide button (hides them; the task stays listed). Test: both from the row.
- Sidebar and tabs: Settings and Notes are listed at the workspace level under the Workspace
  Agent, not under the repo whose folder they open in. Under Tasks, active tasks (started, not
  finished; paused ones too) are always listed, other tasks only while a panel of theirs is
  open (shown or hidden), so their overviews no longer show loose under the workspace;
  closing an active task's panel only hides it (`task_active`). Hovering a task's row highlights its agents' worktrees. Worktrees get
  different colors while the palette lasts (`Theme::worktree_color_among`: the hashed pick,
  else the next free one, in path order across the workspace), in the sidebar, panel headers
  and the task panel's agent list. The Tasks panel, Settings and the Workspace Agent open (or
  show again) in a tab of their own (`tab_to_open`; an empty active tab is reused).
  Tests: Settings / Notes listed loose, own tabs, which tasks are listed and closing their
  panels, hover highlight,
  distinct colors.
- Tasks panel: a "+ New task" button at the right of its header opens New task's form, so a
  task can be made straight from the list, not only from the sidebar or ⇧⌘T. The empty list
  points to it.
- Task tabs and tab status dots. "Open in tab" (task panel header, the task's sidebar row on
  hover, palette "Open in tab: <task>") moves every panel of a task (its panel, lead, agents'
  panels in their worktrees, task diff and review, hidden ones too) into a tab named after
  the task, made once and reused, and shows it; other panels stay put. The tab keeps the
  task's id (`TabState.task`, optional, so older state loads), and the task's panels opened
  later (agents started from the plan, lead, diff / review, a hidden one shown again) go into
  it, through one rule in `add_panel_with_id` / `show_panel` (`tab_for`). Finishing or deleting
  the task asks whether to close its tab; kept, the link is dropped. Every tab shows one status
  dot for the agents of its panels (needs permission, else working, else done; none without
  agents), as their panel dots do, with a tooltip counting them ("2 working, 1 needs
  permission"); pure `tab_status` / `tab_status_text`. New icon `app-window` (Lucide).
  Tests: open in tab moves only the task's panels and reuses its tab, new review / agent
  panels land there, the tab's dot, save / restore of the link, finish / delete closing or
  keeping the tab (UI); the dot's rule and tooltip, old tab state (unit).
- Workspace tabs: each tab is its own split tree of panels, so several tasks' panels don't
  crowd one screen. A tab strip in the title bar (right of the workspace name): click switches
  (focusing the tab's panel that last had focus), double-click renames inline (Enter / leaving
  the box renames, Escape or a blank name keeps it), "x" closes, "+" adds "Tab <n>" (next
  unused number). ⌥⌘T new tab (⌘T is New terminal), ⇧⌘] / ⇧⌘[ next / previous; in the
  palette too. Closing a tab hides its panels rather than closing them, with no confirm since
  nothing is lost (agents keep running, the sidebar lists them); closing the last leaves an
  empty one. A panel's new "⋮" header menu moves it to another tab or a new one, and dropping
  a dragged panel on a tab moves it there (right of its last panel); moving to an existing tab
  stays on the current one, a new tab is shown. Opening panels puts them in the shown tab;
  showing a panel of another tab (sidebar, palette) switches there. Presets, resizing and ⌘<n>
  act on the shown tab. The sidebar dims other tabs' panels (tooltip names the tab), the
  palette names their tab. `Workspace::tab_of` / `tab_panels` for the follow-up (a task's
  panels in their own tab). Saved: state format 7 with `tabs` + `active_tab`; an older
  state's `layout` (session or config workspace) loads as "Tab 1"; a config's starting
  panels are one tab. New theme color `tab_active`. Also REFACTORING W4: `insert_right_of`
  and `shown_count` replace the duplicated split / count snippets. Tests: tabs add / switch /
  close / rename / next-prev, opening and showing panels across tabs, moving by menu and by
  drag, presets and ⌘<n> per tab, save / restore and migration (UI, config, unit).
- Fix: after Plex restarted, or a task agent's panel was closed and reopened, the resumed
  agent or lead sat idle, and the lead wasn't told. Now, while its task is active, a resumed
  agent gets a message to go on (or say it had finished), and a resumed lead hears that, which
  of its agents came back or aren't running, and to check `task_status`; an agent reopened
  without a saved session starts on its brief again (it got no message before). An open lead
  is told when one of its agents stops (panel closed, Claude quit) and when it's reopened;
  finishing a task marks it done first, so that's not reported. Restore and "reopen" share
  `comeback_message`. Tests: restored claudes of an active / paused task, lead told when its
  agent stops and comes back (UI), the lead's message (unit).
- A task's lead is told when its agents finish (was open question 2 in docs/TASKS.md and a
  known issue). Hook reports get `stopped`, set only by `Stop` / `StopFailure`, so the idle
  notification after an interrupt (esc) isn't taken as a finish. An agent's finish or its
  `write_summary` queues a line for the lead; after 2s (so agents finishing together, or a
  Stop and its summary, make one note) Plex types one `Plex: agents of this task finished:`
  note into the lead's terminal, asking it to check their work and update the task summary
  or tell the user what's left, only while the lead is idle (else when it next is). Tests:
  `stopped` per event (unit); lead told once, only when idle, not for an interrupt (e2e).
- Fix: a Claude started in a repo (or a task agent's worktree) inherited
  `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` when Plex itself ran with it (e.g. started
  from a workspace Claude's terminal), loading the `--add-dir` folders' `CLAUDE.md`. Its
  command now sets it empty. Caught by the existing workspace Claude test failing when run
  from such a terminal.
- Sidebar: a task's own panel ("Overview") no longer gets a nested row under the task; the
  task's row stands for it and turns white while it's the active panel, like the Tasks heading
  for the Tasks panel. Test: clicking the task row shows and highlights its panel (UI).
- Tasks get a title, editing and work summaries. New task's form has an optional Title (the
  summary's first line when empty; `Task::new` takes it). A task not started yet (proposed or
  to do) can be edited: a pencil by its state opens the form filled in (title, summary, links),
  Save (`EditTask`, `Task::edit`) or Cancel; started, it can't, as the lead and agents work from
  it. "Delete task…" is a red button. New MCP tool `write_summary`: agents now get Plex's MCP
  server too (`Scope::Agent`, `PLEX_AGENT`, only that tool) to summarize their worktree's
  changes, the lead to summarize the task; written to `summaries/` in the task folder, taken in
  by the proposals watcher into `work_summary` (saved) and shown on the overview (under each
  agent, "Lead's summary"). Briefs and the lead's `CLAUDE.md` say to call it. Tests: title and
  edit rules (unit), summaries written once per author (unit), editing until started (UI),
  agents' MCP config and summaries shown and saved (e2e).
- Sidebar: the Tasks panel no longer gets a row of its own next to the "Tasks" heading
  (it showed twice). The heading is no longer clickable; a "View all tasks" button on its right
  (a board icon, Lucide `square-kanban`) opens the panel, and the heading turns white while that panel is the active one, like an
  active panel's row. Test: opened from the button, heading highlighted, no separate row.
- Sidebar: "Tasks" is now a heading on the repos' level with the tasks and "New task…" under
  it. The workspace Claude is the **Workspace Agent** (`WORKSPACE_AGENT`), always listed instead
  of an "Open:" row: its panel, else a row starting it again (resuming its folder's last
  session, `open_workspace_agent`). It can't be closed: no close button, ⌘W hides it; when
  its Claude quits the panel goes instead of leaving a shell. So the agent that proposes tasks
  is always one click away. Test: the agent row, title, ⌘W hiding, quit and restart.
- The workspace Claude proposes tasks (docs/TASKS.md, phase 11): it gets Plex's MCP server
  for the workspace's own folder (`PLEX_WORKSPACE`, `task_mcp::Scope`) with one tool,
  `propose_task` (summary whose first line is the title, links, optional id), allowed without
  asking. Each call writes a file into `proposals/`; the watcher (now `watch_proposals`, over
  the whole workspace folder, also started by the workspace Claude and looking once at start
  for what came while Plex wasn't watching) adds them in order as Proposed tasks, a taken id
  replaced. Its `CLAUDE.md` says to look at what the repos say is left and propose a task
  each when asked what's next. Tests: the tool's tasks handed over in order, bad ones refused,
  lead tools not offered (unit); the config with `PLEX_WORKSPACE`; end to end, proposals
  showing as Proposed tasks.
- Tasks have a stage (`task::Stage`): Proposed (by an agent, to review), Todo (made, lead not
  started) or Started; tasks saved before are Started. New task's form now makes a task to do
  ("Create"); its panel's Start starts the lead, so work can be lined up and started one at a
  time. New Tasks panel (`task_list_view.rs`, `PanelType::Tasks`, saved): every task with
  its state dot, filter chips with counts (All, Proposed, To do, Active, Paused, Finished),
  Accept / Discard on proposed rows and Start on to-do ones; a row opens the task. Opened
  from the sidebar's "Tasks" row (showing "N proposed") and the palette; proposed tasks
  aren't listed in the sidebar. A proposed task's panel has Accept / Discard too.
  `Workspace::propose_task` adds one, for the coming `propose_task` tool (docs/TASKS.md,
  phases 10 and 11). Tests: stage saving (unit); Create → to do, Start → lead (the task tests
  now start their lead); the panel's filters, accept, discard, start, row click; a proposed
  task's panel accepting / discarding it.
- File preview: selected lines get a New task button (also ⇧⌘T) next to Send and Copy; New
  task's form opens with the lines as the summary and `From <path>:<lines>` after them, so a
  backlog item becomes a task in one click (`file_view::task_summary`). The event and action
  are shared with the terminal's (`panel::NewTaskFrom`, `panel::NewTaskFromSelection`). Tests:
  the summary text (unit); the button fills the form from a workspace preview.
- New task's summary is a text area: six lines tall even when empty, wrapping long lines and
  growing up to 20 lines before it scrolls (was one line, up to 10), so a pasted ticket or a
  terminal selection is readable while editing (`TextInput::min_lines`). Test: its height
  empty and with a long line.
- Terminal: selecting text (e.g. an agent's list of what to do next) shows Copy and New task
  buttons where the pointer let go; New task (also ⇧⌘T) opens New task's form with the
  selection as its summary, to edit and start, so work found in a conversation becomes a task
  without copy-paste (`terminal_view::NewTaskFrom`, `Workspace::new_task_from`). Tests: the
  buttons and ⇧⌘T in a terminal; the form filled from a workspace terminal and started.
- Task overview: an agent's branch is in its worktree's color, as the sidebar shows the
  worktree, so the two are easy to match up.
- Sidebar: a task agent's worktree heading shows the agent's status dot (working, needs
  permission, done), or the orange pause icon while its task is paused, as Claude Code
  subagents' worktrees show theirs (`Workspace::task_agent_status`). Test: the working agent's
  dot and the paused icon on its worktree.
- A paused task's sidebar icon and overview dot use the theme's warning color (orange), so a
  paused task stands out; finished stays muted.
- Sidebar: a git repo's heading has Lucide's `folder-git-2` icon instead of the plain folder,
  which other folders keep. Test: icons of a plain folder and two repos.
- Sidebar: a task's row shows where it is, as its overview does: a dot (planning, plan ready,
  working, needs you, waiting) or a pause / check icon (paused, finished), the state named in
  its tooltip; was only "(done)" in the label, so pausing didn't show. The "Workspace" heading
  is gone: the workspace Claude, its "Open:" row, tasks and "New task…" sit right under the
  workspace's name, a level shallower. Test: the paused and resumed state as the sidebar reads
  it.
- Task overview shows where the task is and can pause it. A badge next to the title: Planning
  (no agents yet), Plan ready, Working, Needs you (the lead or an agent waits for permission),
  Waiting for you (agents started, none working), Paused, Finished, from the task and its lead's
  and agents' hook reports; each agent has its status dot. Pause interrupts the agents and lead
  that are working or asking (Esc, as in Claude Code; idle ones are left alone, where Esc would
  clear what's typed) and marks the task paused (`Task.paused`, saved); Resume unmarks it and
  asks its open agents to continue. New Lucide `pause` and `play` icons. Test: the states from
  hook reports, the agent's dot, Esc reaching the working agent, the resume message.

## 2026-12-12
- Task panels: the icons of their buttons (Lead, Diff, Review, Start, Start agents, Send) show
  again; they were drawn without a color, leaving a blank gap. "Finish task…" is a red button
  (the theme's danger color) with an icon instead of plain text. `Task.paused` added (saved,
  not used yet) for the planned Pause.
- A task's closed agents come back in their session. Each agent saves the Claude session it's
  in (`TaskAgent.session`, set on start, followed after `/clear`, like the lead's). Clicking an
  agent in the task overview focuses its Claude, or reopens it (was an info message);
  "Open: Claude" / ⇧⌘C in an agent's worktree or a task's folder with no Claude open there
  reopens the agent or lead (with one open, a new session as before). Reopening resumes (or
  attaches to) the saved session if Claude Code kept it, else the newest session Claude Code
  saved for that folder (agents started before this change), else starts a new one.
  `open_lead` uses the same path. Tests: newest transcript of a folder (unit); an agent
  resumed from the overview and from "Open: Claude", a second Claude while one is open, the
  folder's last session as fallback.
- Sidebar under a task: Claude Code's own helper "subagents" (e.g. the one naming a session)
  no longer show as empty robot rows. They start with an empty `agent_type` and keep no files;
  a subagent is now listed only once `SubagentStart` gives it a type, and later events only
  update one that's listed. A task's panel is titled "Overview" and its lead "Lead" (was "Task"
  and "Claude"), so the rows under the task heading say what they are. Also: the notes palette
  test opens a temp folder, as the repo's worktrees (a task's `t-…/selection-notes`) and a
  temp folder named `notes-test-…` out-ranked "Notes".
- A restored Claude panel attaches to its session when it's still running in the background,
  instead of failing with "That session is running in the background". Claude Code (2.1.308)
  keeps a session running when its terminal closes (e.g. Plex quits) and refuses `--resume`
  for it. The panel's shell now first asks `plex --background-session <claude> <session>`
  (reads `claude agents --json`, exits 0 with the short id for a background session), then
  runs `claude attach <id>`, else `claude --resume` as before; restoring stays non-blocking.
  Applies to every resume (restored panels, a task's lead). Tests: the listing parsed (unit),
  the shell picking attach or resume (unit), the real binary's answer from a stand-in
  `claude` (e2e).
- Finishing and deleting tasks (docs/TASKS.md, phase 6). "Finish task…" in the task panel
  shows a confirm with each agent's worktree and what removing it would lose (uncommitted
  changes; commits on no other branch, lost if the branch is deleted) and "Also delete their
  branches" (off by default). Finishing closes the agents' panels (stopping their Claude), the
  lead and the task diff and review, removes the worktrees in the background (found with
  `git worktree list`, so it works right after agents started), and marks the task done
  (`Task.done`, saved; "(done)" in the sidebar). A finished task's panel offers "Delete
  task…": after a confirm, the task, its panels and its folder are gone; branches stay.
  Refactor S5 done alongside: `workspace::confirm` replaces the copied `window.prompt` dance
  (closing a workspace, removing a repo, deleting a task). Tests: losses shown, worktrees and
  branches removed, panels closed, done saved, deleted with its folder; branches kept by
  default.
- Task review (docs/TASKS.md, phase 5): a panel with a collapsible section per agent (repo ·
  branch, comment count), each its worktree's code review. "Send to agents" pastes each
  section's review into its worktree's agent; "Send to lead" pastes all of them as one message
  (each under the agent's name, repo, branch and worktree) into the task's lead; sent comments
  leave the review. Lines and comments sent from a task diff or review section now go to that
  worktree's agent instead of the last focused terminal. Opened with "Review" in the task
  panel; saved and restored (`PanelKind::TaskReview`). Its header buttons wrap in a narrow
  panel instead of sticking out over the panel next to it (found by the test). Refactor W5
  done alongside: `SendText { text, new_line }` lives in `panel.rs`, views say whether to
  continue on a new line (`ReviewView::sending_comment` is gone), one `forward_sends` helper
  replaces four subscriptions, and `send_text` takes the folder whose agent to send to. Test:
  diff lines to one agent only, a review to its agent, all reviews to the lead, saved.
- Task diff (docs/TASKS.md, phase 4): a panel with a collapsible section per agent of a task
  (heading: repo · branch, +/- counts; first one open), each the agent's worktree's diff in
  branch mode, i.e. what its branch changed since it left the main branch, committed or not.
  Open sections share the height and scroll on their own. It's the existing diff view per
  worktree, so comments, expanding, sending and code review work as in a worktree's own diff
  and comments show there too. Chosen with the user over reworking the diff view into one list
  with sections (a much larger change). Opened with "Diff" in the task panel; listed with the
  task in the sidebar; saved and restored (`PanelKind::TaskDiff`); agents started later get a
  section. Test: two agents' worktrees, the change of one shown, toggling, focusing an open
  one, saved and restored.
- Task leads propose agents, the user starts them (docs/TASKS.md, phase 3). `plex --mcp` is a
  small MCP server (stdio JSON-RPC by hand with `serde_json`, `src/task_mcp.rs`) given to a
  task's lead with `--mcp-config` (its task folder in `PLEX_TASK`) and `--allowedTools`:
  `propose_plan` writes `plan.json` into the task folder, `task_status` reads the
  `status.json` Plex keeps there (each agent's repo, branch, worktree, status). Plex watches
  the tasks' folders; a proposed plan shows in the task panel as cards (repo, editable name and
  prompt, remove) with "Start agents" / "Discard". Starting checks names (branch-safe, unique),
  repos (the workspace's) and prompts, then in the background writes each agent's brief to
  `agents/<name>.md` in the task folder (its part, the other agents, the task) and makes a
  worktree on `<task id>/<name>`; Claude starts there with the task folder added, told to read
  its brief (a multi-line prompt can't go through the shell). Agents that fail are reported,
  the others start. The lead is told which started (typed into its terminal and submitted),
  noting edits; its `CLAUDE.md` explains the tools and lists started agents. The task panel
  lists its agents (click focuses one). Tests: MCP protocol, plan hand-over, status (unit);
  agent brief (unit); end to end with a git and a non-git repo: lead's MCP args, proposed plan
  shown, an unknown repo refused, an agent started in its worktree with its brief, one failing,
  the lead told, `status.json`, a reused name refused, discard, focusing the agent.
- A task's lead resumes after being closed: the task saves its lead's session (`Task.lead`,
  followed when the lead switches sessions, e.g. `/clear`), and "Lead" with no lead open resumes
  it in the task's folder if Claude Code saved it (checked in the background), else starts a
  new one told to start on the task. Was: always a new session.
- Claude Code subagents' status (backlog: status indicators on worktrees). The hooks now also
  take `SubagentStart` / `SubagentStop` and the `agent_id` on a subagent's own events, writing
  each subagent's status (working / needs permission / done), type and description (from Claude
  Code's `meta.json` for it) to `<agent>.agent-<id>.json` next to its agent's file; finished
  ones are cleared on the agent's next prompt. The sidebar lists an agent's subagents under its
  row (description, status dot; click focuses the agent), so a task's lead shows what it
  spawned, and a subagent's worktree (`agent-<id>`) gets its status dot on its heading. Tests:
  hook files (unit); a lead's subagent in a real worktree working → done → cleared, a followed
  `/clear`, resuming the closed lead, a fresh one without a saved session.
- Tasks with a lead Claude (docs/TASKS.md, phase 2). "New task…" (sidebar Workspace group,
  workspace menu, palette; no shortcut) opens a task panel with a form: summary, links, files
  (dropped or picked; copied into the task in the background: regular files up to 50 MB, safe
  unique names), and an optional id (else `t-xxxx`; rules keep it a valid folder and branch
  name part). Start makes the task (saved with the workspace, `WorkspaceState.tasks`, state
  `VERSION` 6), its folder `~/.plex/workspaces/<workspace id>/tasks/<id>/`, and starts its lead
  there: every repo added, a `CLAUDE.md` with the task, links, files and repos, first message
  "Start on the task described in CLAUDE.md.". The panel then shows the task with a "Lead"
  button. The sidebar lists tasks under the Workspace group with their panels; the palette
  finds them. New `clipboard-list` Lucide icon. Refactor W3 done first: `open_*` return the new
  panel's id, `replace_view` replaces a panel's content (diff repo switch, typed `claude`).
  The Claude Code subagent's "task" is renamed `subagent_task` / `Worktree.subagent`, so it
  doesn't clash. Tests: task rules and file copying (unit), New task end to end (folder,
  files, lead's folder / args / `CLAUDE.md`, sidebar, duplicate id, saved and restored), form
  errors.
- Workspace Claude (docs/TASKS.md, phase 1): a Claude for the whole workspace, in a folder
  Plex owns, `~/.plex/workspaces/<workspace id>/claude/`, holding only a `CLAUDE.md` Plex writes
  at every start (the workspace's repos with paths and branches), with `--add-dir` for every
  repo and `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` so each repo's own `CLAUDE.md`
  loads too; its prompt asks for absolute paths. It reaches exactly the repos: started in their
  common folder (as first planned) it would reach every other folder under it too (e.g. all of
  `~/projects`). Workspaces get a saved id (`WorkspaceState.id`) naming that folder; repos stay
  wherever they are, with no other workspace folder. The sidebar heads a workspace with repos
  with a "Workspace" group: its panels outside the repos and an "Open:" row with Claude.
  Refactor S1 done alongside: `Workspace::sidebar_groups()` builds the sidebar's repo /
  worktree groups as plain structs, which the render maps. Tests: `CLAUDE.md` text, the
  workspace Claude's folder / env / args, sidebar group, saved and restored id.
- Plan for a workspace Claude, Tasks (a lead Claude proposes agents and worktrees across
  repos; task diff and review) and config setup mode (cloning a shared config's repos) in
  docs/TASKS.md, waiting for approval; the ideas are in the backlog.
- Closing a terminal panel ends its shell again. alacritty's PTY only sends SIGHUP to the
  spawned process (`login` on macOS) and then waits for it with the PTY still open; `login`
  ignores it while starting the shell, so shells of panels closed early (and of most UI
  tests) lived on as `login` + `zsh` orphans. The terminal now keeps hanging up its
  foreground job and the spawned process group from a short-lived thread until it has quit,
  flushing the unread PTY so an exiting process isn't stuck on its last output. Test: shells
  dropped right after start or later are gone.
- Config workspaces' repos can be added and removed in the app again ("Add repo…", sidebar,
  palette), and the change is written back to the config's `repos` (`config::write_repos`):
  existing entries keep how they're written, new ones are appended, starting panels of a
  removed repo are dropped, entries that aren't folders right now are kept. The remove
  confirmation says the config changes too. Was: the app refused and pointed at the file +
  "Reload config", which stays for edits made outside Plex. Tests: written back on add and
  remove, missing entries kept, a newer config left alone.
- Workspace locks (`config::Lock`) are released with an explicit unlock on drop instead of by
  closing the file: a terminal being started at that moment shares the lock file until its
  program runs, which kept the lock held (seen as a flaky "open in another Plex" in tests). Test: a lock whose file is still shared is free once dropped.
- Removed the one-time move of `~/Library/Application Support/plex` to `~/.plex`
  (`paths::move_old_app_data`, from phase 1): it never applied once `~/.plex` existed, and
  there are no other installs to migrate.
- `docs/WORKSPACE_CONFIG.md` starts with a "How it works" section (session vs config
  workspaces, what's where on disk, opening, lifecycle, locks, safety, code map), since the
  design doc alone mixes the plan with later changes; README and CLAUDE.md link to it.
- Workspace config phase 3 (UI). "Open config…" (rail / sidebar button, palette) adds a
  config's workspace to the session window: locked and saved in its own `ws-<id>/` (it writes
  its `state.json` itself), while the session's `state.json` keeps only a link
  (`WorkspaceState.config`, `VERSION` 5) that's reopened on launch; opening it again switches
  to it. A link whose config is gone is dropped with a warning; one that can't be opened (open
  in another Plex) stays for the next launch. "Save as config…" (workspace menu, palette) writes
  the workspace as a new config (generated id `<name-slug>-xxxx`, repos relative to the config
  when they share a folder below home, shown panels as `panels`) and makes it that config's
  workspace. "Reload config" (menu, palette) applies a changed name and repos (removed repos
  close their panels). A config workspace's repos can't be added / removed in the UI (the
  status bar points at the config). Closing a config workspace saves it and frees its lock; the
  confirm says it stays saved. Config-mode windows refuse new workspaces and other configs
  (was: new workspaces were saved into the config's `state.json`), also with a broken config.
  The lock file names who holds it, so "open in another Plex" says which config. Fix:
  `Saved::save` now returns the background write itself, since gpui only runs background tasks
  while it waits on quit observers: a save pending at quit no longer waits out the shutdown
  timeout (and no longer panics in tests). REFACTORING U5: dead `Repo::contains` removed.
  Tests: link saved / restored / kept / dropped, open twice, close frees the lock, save as
  config + reload, config window refusals, written configs load back, generated ids, repo
  paths in a written config, lock owner in the message.
- Workspace config phase 2 (MVP): `plex <file>.plex.json` opens only the workspace that config
  describes (`config.rs`: `version`, required `id`, `name`, `repos` relative to the config,
  `data_dir`, starting `panels` + `layout`; unknown fields are errors; id and data-dir rules so
  a shared config can't aim Plex's writes elsewhere). Saved in `<data_dir>/ws-<id>/`
  (`state.json`, `agents/`), default `.plex/` next to the config, which gets a `.gitignore`
  when Plex creates it; the config's name and repos win over the saved ones, its panels apply
  only before anything is saved. Each workspace's data, and the session's `~/.plex`, is locked
  per process (`File::try_lock`): a second Plex on the same data opens an unsaved window with
  a message instead of resuming the same Claude sessions; agent leftovers are cleared only
  under the lock. Broken config: an empty workspace named after the file, nothing written.
  Title bar: the config path (`~`-shortened) instead of the repo folders, or "Session"; full
  config, data folder and repo paths on hover (selector `workspace-source`). `folder_arg` →
  `path_arg` (folder or file). Startup logic moved to `launch.rs` so it's tested. Tests:
  config parsing and rules, data dir + lock, opening / saving / reopening a config, a locked
  or broken config, configs sharing a folder and renamed, session title.
- Workspace config phase 1 (prep, no new feature). Data folder moved from
  `~/Library/Application Support/plex` to `~/.plex`, consistent with the `.plex/` folders
  configs will use; the old folder is moved there once on launch (if `~/.plex` doesn't exist).
  REFACTORING P1: `state::read_versioned` (version read first) loads `state.json`,
  `notes.json` and `settings.json` alike, and `state::JsonFile` + the `Saved` trait give all
  three the same debounced background save, skip-if-unchanged and quit flush (settings were
  written immediately before, and not awaited on quit). Fixes B4 (a newer `notes.json` in a
  shape this version can't parse was moved aside as "broken") and B5 (a color changed right
  before ⌘Q could be lost); `settings.json` gets a `version`. P2: `Workspaces::report`. F3:
  path / shell helpers (`home_dir`, `app_data_dir`, `working_dir` (was `app_dir`),
  `folder_arg`, `folder_name`, `home_relative`, `shell_word`) moved out of views into
  `paths.rs`. Tests: old data folder moved once and never over an existing one; theme changes
  saved debounced and not at startup; newer `settings.json` / `notes.json` moved aside as
  newer. Design doc: open questions recorded as decisions.
- Design doc for workspace config files (`docs/WORKSPACE_CONFIG.md`), not implemented yet:
  `plex <name>.plex.json` opens just the one workspace a user-written JSON config describes
  (required `id`, name, repos relative to the config, initial panels). Revised after review:
  the config names a data dir (default `.plex/`) and everything saved for the workspace
  (`state.json` in the same `AppState` format, agent status files) lives in
  `<data_dir>/ws-<id>/`, so configs can share a folder and keep their data when renamed; a
  lock per `ws-<id>` keeps two processes off one workspace. Covers CLI, title bar showing the
  config path, path-safety rules, tests, phases and open questions for approval.
- Investigated a Claude panel keeping a copy of its output at the old, narrow width after
  widening (closing the panel beside it). Not a Plex bug: Plex resizes the grid and the PTY on
  any layout change and honors clear-scrollback (`ESC[3J`). Claude Code's classic (inline)
  renderer, on SIGWINCH, only erases and repaints the visible rows, so the narrow copy stays in
  scrollback in any terminal; its fullscreen renderer (alt screen) repaints cleanly. Test: a TUI
  that clears and redraws on SIGWINCH leaves no copy at the old width after a neighbor closes.
  Known issue noted in BACKLOG.
- Refactor (REFACTORING W1, W2): a panel's type is stored on `Panel` (`kind: PanelType`, set
  when it's added; Terminal ↔ Claude follows the `agents` map) instead of being found by
  trying downcasts in a fixed order. `NewPanel` became `PanelType` in panel.rs, covering
  every panel type (`OPENABLE` keeps the sidebar's five); `panel_kind` / `panel_icon` read its
  `label()`, the palette compares the enum, `snapshot` matches on it, `at_limit` counts by
  type. One `focus_open` helper finds an open panel of a type (matching its view), focuses it
  through `focus_panel_id`, else lets the caller open one: used by settings, notes, code
  review, file preview, file finder and showing a comment. `downcast` calls in workspace.rs:
  21 → 7 (only where the view's data is read). No behavior change. Test: Claude panels count
  toward the terminal limit.
- Fixed (REFACTORING B2): after picking another folder in a diff panel, focusing that diff
  (e.g. clicking it) no longer made it the active panel (sidebar highlight, folder new panels
  open in), as the new view's focus handle had no listener; `retarget_diff` now calls
  `track_active` like `claude_typed`. Test: retarget, focus another panel, focus the diff.

## 2026-12-11
- Fixed (REFACTORING B1): reusing an open Settings, code review, file preview (also via ⌘O)
  or diff panel (showing a comment) focused it without showing it, so a hidden panel took
  the keys off screen; all go through `focus_panel_id` now. Tests for each.
- Fixed (REFACTORING B3): the diff line hover tint was a white literal, invisible on the
  Light preset; now the `diff_line_hover` theme color (white / black) drawn at 4% opacity.
  Test: the presets' tint contrasts with their background.
- `docs/REFACTORING.md`: a refactoring backlog from a review of the whole codebase
  (duplicated logic, parallel chains, data shapes, gpui friction, test helpers) and 5 bugs
  found along the way; CLAUDE.md now says to check it before starting a feature.

## 2026-12-10
- Diff: expand context around hunks, like GitHub. Hidden unchanged lines above the first hunk,
  between hunks and below the last one show as a row with buttons: show 20 more lines down
  (continuing the hunk above) / up (above the hunk below), or all when 20 or fewer are left.
  At the file's start / end only the direction toward the hunk is offered. Lines are read from
  the working-tree file (the new side in both modes), in the background with the diff, only
  for paths inside the repo that aren't symlinks, big or binary, and only when the hunks match
  what's on disk. They show as context lines with their old/new numbers; a fully shown gap
  merges the hunks (its header is hidden). Expansion only grows, with no collapsing back:
  revealed lines are kept per file (new-side line numbers) across refreshes, still shown when
  the hunks move away from them, and come back when their file leaves the diff and returns.
  They can be selected, sent and commented on; such a comment goes outdated only when its line
  changes on disk. Comments' "outdated" flag is now only updated when a diff panel's lines
  change or comments come or go (not on every edit), so two panels of a repo that disagree
  (mode, revealed lines) can't flip it back and forth forever. Tests: gap/splice logic, path checks, expand up / down / all, file-end
  bounds, line numbers, refresh with a comment, two disagreeing panels, moved hunks, a file
  leaving and returning, a commented line changing.
- Notes panel for saved prompts / notes: a list of notes (title + body) to add, edit (click a
  title or body), delete, copy the body to the clipboard or send it to the agent (pasted into
  the last-focused terminal, like a code review). Notes are app-wide, kept in `notes.json` next
  to the session (written atomically in the background, debounced); every Notes panel shows the
  same `Notes` entity, so they stay in sync. Opened by a new title-bar button between the agent
  and settings buttons, or "Notes" in the palette; open Notes panels are saved with the session
  (state format 4). Tests: opening, editing, copy, send, persistence, sync.
  Merged with hidden panels: the Notes button shows a hidden Notes panel again instead of
  focusing it out of view (test).
- Panels can be hidden without closing them: an eye-off button in the panel header (or ⇧⌘H,
  or "Hide panel" in the palette) takes the panel out of the layout but keeps it open, so a
  terminal's shell or agent keeps running and a diff keeps its state. The sidebar still lists it,
  dimmed with an eye-off mark and no ⌘<n>; clicking it there (or picking it in the palette,
  which lists hidden panels after the shown ones) puts it back right of the active panel and
  focuses it. Saved in `state.json` as a `hidden` flag (missing in older files: shown). Tests:
  hide / show via sidebar, keybinding and palette; restore round-trip.
- Diff: file headers get an "Open file preview" button next to "Copy path", showing the
  file in the preview panel (reusing an open one), to read a changed file whole. Test: click
  opens the file without folding it.
- Sidebar: a Claude Code fork's worktree no longer warns "No prompt for worktree": a fork's
  transcript starts with a `fork-context-ref` line, not its prompt, so it shows just the
  description. Fixed the flaky `agent_worktree_shows_its_task` test: it counted every warning
  in the shared status bar, including ones from the first workspace (this repo, with real
  Claude Code worktrees); it now counts only its own workspace's. Test: fork transcript.
- File preview: Markdown files (`.md`, `.markdown`) get a top-bar button to switch between their
  lines and a rendered preview (headings, paragraphs with bold / italic / code / strikethrough,
  links, nested lists, task boxes, quotes, code blocks, rules, tables), to read docs agents write
  without leaving the app. Parsed with `pulldown-cmark` (new dependency) into flat blocks
  (`markdown.rs`) drawn in a virtualized `list`. Web links open in the browser, relative links to
  existing files open in the preview. New "Markdown preview" colors in settings. Tests: block
  parsing, link targets, toggling and following a link.
- Diff: a file's name bar lightens under the mouse, since clicking it folds the file (new
  "File header hover" color in settings; a selected header keeps its selection color).
- Sidebar reads as a tree: repos at the left edge, their worktrees one step in, panels and
  "Open:" rows under a worktree another step in (one step outside git). Each panel row starts
  with a small icon of its kind (the same as its "Open:" button); the active panel's icon is
  bright like its title instead of having a dot. Worktree headings start with a branch icon in
  the worktree's color (muted for the repo's own), replacing the color dot; the color stripe
  hangs from it as the tree line of its panels.
- Workspaces are named groups of repos instead of one folder, since daily work often spans
  several repos. "+" / ⇧⌘N asks for a name (a box at the end of the sidebar) and adds an empty
  workspace; folders are picked only when adding repos: "Add repo…" (sidebar row, workspace ⋮
  menu, palette). Repos may sit inside another added folder (e.g. repos kept in a common
  folder); only the same folder, or a worktree of a repo already there, is refused. The sidebar
  heads each repo with its name and an × that takes it out after a confirm (closes its
  panels, drops its review comments, leaves the folder alone), then its worktrees with "Open:"
  and "New worktree…" rows; panels outside every repo are listed first, and a workspace
  without repos gets an "Open:" row starting in the home folder. Each repo watches its own git
  dir (`workspace/repo.rs`). New panels follow the focused panel's repo, else the first. File
  preview titles are relative to their repo; lines sent from the preview are relative to the
  receiving terminal's folder (absolute outside it), so an agent in another repo can open
  them. `plex <path>` and the first launch still open a workspace of that folder, named after
  it. Saved state format 3: `name` and `repos` replace `root` (older files are migrated, named
  after their folder); workspaces whose folders are gone now stay, empty. Tests: named empty
  workspace (save/restore, terminal in it), repos in a common folder, dedup, grouping,
  removal with confirm down to none, palette item, state migration and pruning, sent paths.
- Sidebar: an agent worktree's task now shows up when the worktree appears live. Claude Code
  writes the subagent's meta file just after creating the worktree, so the reload the new
  worktree triggered found no task and nothing looked again. A reload that misses the task of a
  Claude-made worktree (`worktree-agent-<id>` branch) now retries up to 5 times, 1s apart, and
  reports lookup problems only after the last try. Test: meta file written after the worktree
  shows up.
- File preview: select lines (click, drag, shift-click; click a selected line or escape to
  clear) and send them to the agent like diff lines, without a comment: a send button shows by
  the pointer (with a copy button), ⌘↩ sends, ⌘C copies the lines' text. The message is the
  path (relative to the workspace) with line numbers, then the code in a block tagged with the
  file's extension (`file_view::lines_message`; the fence helper `review::fenced` is shared
  with review comments). A selection hides the linked-lines highlight and is cleared when
  another file is opened. Tests: click / shift-click / drag / escape, ⌘C and the copy button,
  ⌘↩ and the send button pasting into a terminal, the message format.
- Sidebar (experiment): each worktree's "New panel" row, which opened a menu of panel types, is
  now an "Open:" row with one icon per type — Terminal (`square-terminal`), Claude Code (`bot`),
  Diff (`file-diff`), Code review (`message-square`), File (`file-text`) — that opens it
  in that worktree in one click; tooltips name the type and its shortcut. The icons wrap in a
  narrow sidebar. The menu, its open state and the workspace's `menu_worktree` are gone. Tests:
  each icon opens its type, and in the worktree whose row it's in.

## 2026-12-09
- Sidebar worktrees refresh live: the workspace watches the repo's git dir and reloads its
  worktrees when one is added or removed (`worktrees/<name>`) or a branch is switched (a
  `HEAD`), so agents' worktrees show up without switching workspaces. Index and object writes
  are filtered out. Test: a worktree added, switched and removed with the git CLI shows up.
- Sidebar: an agent worktree's task is a one-line, cropped subtitle under its name instead of
  sharing the name's line (where both got cut short); the heading's tooltip has the whole task.
- Light theme: the settings panel has "Dark" / "Light" preset buttons that replace every color
  (saved like any edit). Changing single colors on the dark palette gave mismatched combos; the
  light palette (`Theme::light`) uses pale buttons and diff backgrounds so the dark text on them
  reads. Tests: clicking the presets sets and shows every color, light saves and loads back;
  light differs from dark in all but three terminal colors.
- Layout dropdown (and palette): "Main + stack" preset for 3+ panels — the first panel as a
  60% column on the left, the others stacked in equal rows on the right — for watching one main
  panel (e.g. the agent) next to several smaller ones. `layout::Layout::main_stack` builds the
  tree (shares the chaining with `columns`). Tests: tree shape/ratios/all panels kept, picking it
  in the dropdown (not offered for 2 panels), and from the palette.
- Claude Code subagent worktrees (`agent-<id>`) show what the agent was asked to do: the task
  description from Claude Code's `<session>/subagents/agent-<id>.meta.json` is shown next to the
  name in the sidebar, and in the palette (searchable); the tooltip adds the start of the prompt
  (first transcript line). The file format is undocumented, so problems are reported in the
  status bar, once per workspace: a warning for an unreadable meta file or transcript, invalid
  JSON or missing fields (format changed?), info when a Claude-made worktree
  (`worktree-agent-<id>` branch) has no meta file. Tests: lookup (id/path checks, long prompts,
  each problem), sidebar label, tooltip, palette search, warning shown once across reloads.
- Title bar: the "+" new panel button is gone (panels are added from the sidebar's
  per-worktree "New panel" rows, the palette or shortcuts); a settings (cog) button opens the
  settings panel in its place. Tests: cog opens settings once, tooltip; the sidebar menu opens
  each panel type.
- Worktrees are added and removed from the sidebar, no longer from the title bar's "+" menu
  (which now only picks the panel type and opens it in the focused panel's worktree). A
  workspace's list ends with "New worktree…", which turns into the branch name box; each
  removable worktree heading has a trash button. "Remove worktree <name>" is also in the
  palette, and "New worktree" there opens the sidebar's box. Removing always shows the same
  confirm (what's lost, commands to do it by hand), now as a popup near the top of the window;
  a click outside cancels it. Tests: add (and the error case) and remove from the sidebar,
  remove from the palette.
- Sidebar: an expanded workspace lists every worktree of its repo (the workspace's own first,
  also ones without panels), each with its panels and its own "New panel" row. That row's menu
  only picks the panel type and opens it in that worktree, instead of picking a worktree inside
  the menu first, which was confusing. The title bar's "+" menu keeps its worktree list (and
  adding/removing worktrees). Worktrees are reloaded on switching to a workspace and expanding
  it, so ones an agent added show up. Test: both worktrees listed with their rows; each row
  opens the panel in its worktree.
- File finder: a click anywhere outside it closes it. Before, only escape did, and only while
  the search box had focus, so clicking into the preview left the finder stuck open. Test:
  click in the search box keeps it, click below it closes it.
- Worktrees: each worktree but the workspace's own gets a color, picked from a 6-color palette
  by a hash of its folder (FNV, so it stays the same across launches). Shown as a stripe on its
  panels' headers and sidebar rows, a dot by its sidebar heading and "+" menu row, and its name
  in panel headers, so panels of different worktrees are told apart at a glance. The colors are
  editable in settings ("Worktrees"). Tests: stable pick per path; colored in sidebar, header
  and menu, root worktree uncolored.
- File preview opens on its own: ⌘O, "File" in the "+" menu or "Open file…" in the command
  palette show a fuzzy file finder (type to filter, ↑/↓, ↩ opens, esc dismisses) over the
  repo's files from `git ls-files --cached --others --exclude-standard` (listed in the
  background). It opens an empty preview, or reuses the open one; a search button in the
  preview's header switches its file the same way. Matching is a subsequence match scored for
  file-name matches, word starts and contiguous runs, shorter paths winning ties. Paths from
  git are checked to stay inside the repo, including symlinks pointing out of it. A preview with no file picked isn't saved. Tests:
  fuzzy ranking, path check, listing a real temp repo (ignored files and outward links left out), arrows / enter
  / click / escape, ⌘O opening a panel that shows the picked file.
- Diff: files start collapsed (headers with their `+/-` counts), so a big diff opens as an
  overview to pick files from. Files you expand stay expanded across refreshes; files that
  newly show up in the diff come in collapsed. Test: opens collapsed; expanded file kept, new
  file collapsed after a refresh. Other diff tests expand everything first.
- Sidebar: the expand and collapse buttons sit at the same spot (top-left, in a rail-wide,
  title-high box), so toggling twice doesn't need a mouse move. The expand button used to be
  at the bottom of the rail and the collapse button at the right of the sidebar header, after
  "New workspace". Test: same position before and after toggling, above the workspace tabs.
- Diff: a collapsed file's header shows how many lines it adds and removes (`+3 -1`, in the
  added/removed colors), so you can see how big a change is without opening it. Test: counts
  per file; shown once collapsed.
- Diff: a plain click on a selected line clears the selection (before, it started a new
  one-line selection there). A drag starting on a selected line still selects, and lines with
  a comment stay selected when clicked. Dropped the backlog idea of making hunk / meta lines
  unselectable: not worth it. Tests: single and multi-line selections, drag, commented line.
- Typing `claude` in a terminal restarts it the way the app starts Claude: the panel's shell
  is swapped (same place in the layout) for a new terminal running Claude with our hooks
  (status dot, session saved and resumed) and prompt, in the shell's current folder, with the
  typed args passed on (e.g. `claude -c`). Its shell takes over when it quits, as for any
  Claude panel. Each terminal checks its foreground process twice a second; Claude is
  recognized by `argv[0]` (the executable is `node` or a version number for some installs).
  Print mode, help, version and subcommands (`claude mcp ...`) are left alone. Tests: a
  `sleep` named `claude` replaced by a stand-in that records its folder and args; which
  typed commands are taken over.
- Colors are configurable. All of them (about 160 literals and per-file consts, many the same
  value under different names) now come from one `Theme` global (`theme.rs`) with 46 named
  colors, including the terminal's 16 ANSI colors. A new Settings panel (⌘,, the command
  palette, or the workspace's ⋮ menu) lists each with a swatch, a note on where it's used
  and a hex box; edits apply to every window right away, and "Reset" / "Reset all" bring the
  defaults back. Only changed colors are saved, to `settings.json` next to `state.json`, so
  later default changes still reach the rest; unknown keys or bad values are skipped with a
  warning, and a file that doesn't parse is moved aside (`settings.json.broken`) like
  `state.json`. A few near-duplicates were merged (tooltip border uses Border, the worktree
  removal box uses Header). Tests: editing, invalid input, reset, sync between panels,
  save/load round trip.
- File paths in terminals are always drawn as links (blue, underlined; lighter under the
  pointer), not only underlined on hover. Every visible path-like word is looked up once in
  the background (`link::find_paths` + a per-terminal cache, cleared after a `cd`), and only
  those that resolve to a file are styled, so look-alikes such as `e.g.` aren't. Test: a
  real shell printing a real and a missing path.
- Claude panels start Claude with `--append-system-prompt` asking it to write file mentions
  as paths relative to the working directory (with `:line`), never bare file names: a bare
  name only resolves (and becomes a clickable link) when the file is in the terminal's
  working directory. Test: the prompt reaches `claude` intact through a real shell.
- Added `README.md`: requirements, building and installing the release binary, `plex <path>`
  usage, shortcuts, dev commands.
- `plex <path>` opens a folder from the command line: the saved session is restored, then the
  workspace rooted at that folder is switched to, or added if there's none. Before, the launch
  folder was only used when nothing was saved, so `plex` in a project reopened the last
  session's workspaces. The path is canonicalized (saved roots are too) and must be a folder;
  otherwise a warning is shown and nothing extra opens. Tests: switch vs add, argument checks.
- Agent status files left in `agents/` by panels closed with their workspace or by a crash
  are deleted at startup (before any agent runs; restored ones write theirs anew).
- Claude panels follow the session Claude is in: every hook event's `session_id` goes into
  the status file, and the panel saves it, so after `/clear`, `/resume` or a fork a relaunch
  resumes the conversation you were last in, not the first one. The file keeps the name of the
  session the panel started with.
- When Claude quits in a panel (`SessionEnd` other than `clear` / `resume`, which just switch
  sessions), the panel becomes the plain terminal it now is: titled "Terminal n", no status
  dot, saved and restored as a terminal; its status file is deleted. Event order checked
  against Claude Code 2.1.308 (`/clear`: SessionEnd clear, then SessionStart with a new id;
  `/exit`: SessionEnd prompt_input_exit). Tests: report mapping, session follow, quit.
- Agent status: Claude panels show a dot in the header and sidebar row: blue working, amber
  needs permission, green done (until you focus the panel; not shown if you were looking).
  Claude is started with `--settings` adding hooks (per the docs, merged with your own) that run this
  binary as `plex --hook`, without a shell: it maps the event (UserPromptSubmit, PostToolUse,
  PermissionRequest, Stop, SessionStart…) to a status and writes it atomically to
  `~/Library/Application Support/plex/agents/<session>.json`, named by `PLEX_EVENTS` on the
  `claude` process. The app watches that folder (`notify`). Prints nothing (SessionStart output
  would reach Claude's context) and never fails Claude's turn. Checked against Claude Code
  2.1.308. Tests: event mapping, file writes, the command through a real shell, header and
  sidebar dots from status files.
- The agent status dots pulse: a slow fade (2.4s) while working or done, quicker (0.9s) when
  it needs permission. Stepped ~15 times a second by a timer that runs only while a dot is
  shown, not gpui's per-frame animation: every redraw is the whole window, and at 120fps that
  would bring back the load fixed above. Costs ~13% of a core in the debug build with 4 idle
  terminals (measured), less in release.
- Command palette: layout presets (same as the title bar's layout menu, with 2+ panels),
  badged "Layout" and found by "layout", "columns", "arrange" or the ratio ("75"). Run through
  a new `workspace::ApplyLayout(n)` action. Test added.
- Command palette rows: two lines, the label above a small muted subtitle (workspace, path
  with `~` for home), both cut off with an ellipsis; shortcut and a fixed-width type badge on
  the right; rows span the full width. Worktree subtitles no longer carry the tooltip's line
  break, which spilled them into the next rows.
- Command palette (`⌘P`): a search box over everything that can be opened or done without
  clicking through the app: panels of every workspace (switches there and focuses it),
  workspaces, the shown workspace's worktrees (opens a terminal in it) and actions (new
  terminal / Claude Code / diff / code review / worktree / workspace, close panel / workspace,
  sidebar, zoom), with their shortcuts. Every typed word has to appear in the name, type
  ("terminal", "diff", "workspace"…) or hidden synonyms ("create", "add" find the "New …"
  actions); name matches rank first. ↑/↓ wrap, ↩ or click runs, `esc` / outside click / `⌘P`
  close and give focus back. Actions are dispatched like their shortcuts, so they reuse the
  existing handlers. New `workspace::NewWorktree` action opens the "+" menu's branch box.
  Tests: ranking unit tests, UI tests for open/close, search by verb/synonym, keyboard and
  mouse runs, cross-workspace focus, new worktree.
- Fix: the diff's comment / send buttons stayed where the selection ended when a file was
  collapsed or expanded (or all of them, or the filter changed), floating over unrelated lines.
  They hide now, like on scroll. Not on the automatic refresh, which would make them vanish
  every few seconds while an agent edits files.
- Fix: the UI froze with several terminals open. Profiled with macOS `sample` on 4 terminals
  printing nonstop: the UI thread was 100% busy redrawing in `make up`'s debug build. Fixes:
  - A printing terminal redraws at most ~60 times a second instead of at the display's rate
    (120Hz); output arriving meanwhile is handled in one batch, and output after a pause shows
    at once. Paced with `smol`'s timer (already pulled in by gpui) because gpui's timers don't
    run on real time in tests.
  - Debug builds optimize dependencies (`[profile.dev.package."*"] opt-level = 2`): unoptimized
    gpui/taffy were most of a frame. Slower first build; our own crate rebuilds as fast.
  UI thread idle time in the debug build, 1 printing + 3 idle terminals: 0% → 66%; 4 printing:
  0% → 38%. Test: steady output notifies ≤ ~60/s. Also tried caching panel views (redraw only
  the panel that changed); reverted, it left stale buttons in the diff (see backlog).

## 2026-12-08
- Refactor: the worktree parts of the "+" menu (worktree list, "New worktree" box, removal
  confirm, `removal_warning`) moved from `workspace.rs` (~2,300 lines) into
  `workspace/worktree_menu.rs`, a child module so it keeps using `Workspace`'s fields. No
  behavior change.
- Panel headers all read `<kind> · <worktree>` ("Claude · plex", "Terminal 6 · agent-afca433b…",
  "Diff · plex"). Diff and review titles carried their repo name while terminals showed the
  worktree only outside the root and in a different style; now titles hold just the kind and
  the header adds the worktree (the workspace folder for its own worktree, the folder for a
  repo outside it), with the full name and path on hover.
- UI zoom: ⌘= / ⌘- / ⌘0 scale the whole app (text, icons, spacing, terminal and diff font) in
  10% steps from 50% to 200%, saved in the session (`zoom`). Zoom sets gpui's rem size, so the
  hardcoded pixel sizes (title/status bar, rail, icons, code fonts and line heights) are now in
  rems; borders, dividers and the dragged sidebar width stay in pixels.
- Worktrees, step 4: the sidebar lists a workspace's panels in other worktrees under the
  worktree's name (the workspace's own worktree first, unlabelled; ⌘<n> hints unchanged).
- Claude Code's `worktree-agent-<id>` branches show as `agent-<8 chars>…` in the sidebar, panel
  headers and the "+" menu. Short or truncated names now show the full text on hover: worktree
  names (with their folder), panel titles in headers and the sidebar, workspace names (their
  full path).
- Worktrees, step 3: diff panels of linked worktrees get an "Uncommitted | Branch vs <main>"
  switch. Branch shows everything since the worktree's branch left the main worktree's branch
  (their merge-base, like a PR), committed or not, plus untracked files, so an agent's commits
  stay visible. Saved per panel (`mode`, older files load as uncommitted); errors (no branch in
  the main worktree, no common history) show in the panel.
- Fix: a diff of a linked worktree didn't refresh after a commit there. Its index and HEAD
  live in the main repo's `.git/worktrees/<name>`, outside the watched folder; that git dir is
  watched too now.
- Fix: worktree rows in the "+" menu narrower than the menu were laid out shifted (names and
  trash buttons out of line with the widest row); the check slot and name now have explicit
  sizes.
- Worktrees: a trash button on each worktree in the "+" menu (not the main one, nor the one the
  workspace is in) removes it after a confirm shown in its place in the menu. The confirm says
  what would be lost: uncommitted changes (`git status` entries) and commits on no other branch
  or remote (unpushed), whether it's locked (Claude Code locks its agents' worktrees) and how
  many panels in it will close. "Show commands" expands the git commands to do it by hand (small
  print), each with a copy button; they're built from the same args the app runs. "Remove" keeps the branch;
  "Remove + branch" also runs `git branch -D`. In the menu rather than a native alert, which
  can't hold copy buttons.
- Fix: the "New worktree" branch box stretched the "+" menu across the window; it now fills
  the menu's width without widening it.
- Worktrees, step 2: "New worktree…" in the "+" menu's worktree list (now shown in any repo)
  asks for a branch name; ↩ runs `git worktree add -b <branch>` from the main worktree's HEAD
  into `.claude/worktrees/<branch>` (`/` → `-`), where Claude Code puts its subagents'
  worktrees, and picks it for the next panel. Names are checked with `git check-ref-format`
  (and no leading `-`) first; git errors go to the status bar and keep the box. Esc cancels.
- Worktrees, step 1: the "+" menu lists the repo's worktrees (`git worktree list`, reloaded
  each time it opens) when there are several; the picked one is where the new terminal, Claude,
  diff or code review opens. Shortcuts open terminals / Claude in the focused panel's worktree.
  Panels outside the workspace root's worktree show its branch next to their title. Terminal
  and Claude panels save their folder and start there again after a relaunch, which also makes
  Claude resume its session in the right project; a folder that's gone falls back to the
  workspace root, reported in the status bar.
- Open in Zed: only the `zed` command on PATH is used (no fallback to the CLI inside Zed.app);
  without it, a warning says to run "cli: install" in Zed.
- Terminal links with a line range (`web/src/nav-drawer.tsx:75-83`) open the preview at the
  first line with the whole range highlighted (saved between launches as `line` + `last_line`).
- File preview: hovering a line shows an "Open in Zed" button after its line number, opening Zed
  at that line; the top bar button opens the first highlighted line.
- File preview: a top bar with an "Open in Zed" button, opening the file at the highlighted line.
  Runs Zed's CLI with the path as its own argument (no shell): `zed` on PATH, else the CLI
  inside Zed.app (an app started from Finder has a minimal PATH). Errors (Zed not found, CLI
  failed) go to the status bar. New `external-link` Lucide icon.
- Terminal: file paths are links without holding ⌘: hovering underlines one (once it's known
  to be a file) and a click opens it; dragging from it still selects text. ⌘-click still opens
  right away.
- Terminal: ⌘-click a file path in the output (`src/main.rs`, `src/main.rs:12`,
  `src/main.rs:12:5`, also inside brackets/quotes like `Read(src/main.rs)`) to open a read-only
  preview panel next to it, scrolled to and highlighting the line. Holding ⌘ underlines the path
  under the pointer once it's known to be a file (looked up in the background, relative to the
  shell's / agent's folder, `~/` and absolute paths too). One preview is reused for later
  clicks. Big (>2 MB) and binary files aren't shown. Previews are saved between launches; the
  state format is now version 2.
- Session saving, step 3: Claude panels resume their Claude Code session after a relaunch. A new
  Claude panel starts `claude --session-id <uuid>` and saves the id; on restore it runs
  `claude --resume <id>`, or starts fresh with the same id when Claude never saved the session
  (nothing was sent yet; resuming it would fail). Checked on load, before the UI starts.
  Claude panels from older files start a new session. `uuid` (v4 + serde) is a new direct
  dependency, already pulled in by gpui.
- Session saving, step 2: code review comments and summaries are saved per workspace and come
  back with it (shown in the repo's diff and code review panels, outdated ones marked once the
  diff loads). Only reviews with something in them are saved; comment ids are renumbered on
  load. Reviews of folders that are gone are reported in the status bar.
- Saved state has a format `version`. A file from a newer Plex isn't restored or overwritten;
  it's moved to `state.json.newer` and reported. Files without one (step 1) load as is.
- Fix: only the first debounced save of the session was reliable; the save task dropped its
  own handle when it ran, cancelling itself and the write behind it.
- Session is saved between launches (step 1): the window (size, position, maximized), sidebar
  (open, width), workspaces (root, expanded in the sidebar, which one is shown) and each one's
  panels in their layout (split ratios included) and which one had focus. Saved to
  `~/Library/Application Support/plex/state.json` a second after changes and on quit (atomic
  write, only when something changed); read before the app starts. Panels start fresh:
  terminals in the workspace root, Claude as a new session, diffs and code reviews of their
  repo. Workspace or repo folders that are gone are skipped, and an unreadable file is moved to
  `state.json.broken`; both are reported in the status bar. New deps `serde` / `serde_json`,
  already pulled in by gpui.
- Fix: typing into a code review box (summary or comment) showed no text or cursor in some
  layouts, e.g. an empty review next to a terminal or a diff, toggling as panels opened and
  closed; the text appeared once the box was left. Laid out inside blocks, taffy kept a
  max-content layout of the input, where it measured 0 wide. The input, and the review box
  around it, are now flex columns, which stretch it to the box width.
- Status bar at the bottom of the window with error / warning / info icons and counts; a click
  opens a popup listing that level's messages, newest first, each with the workspace it came
  from (click to switch there, "(closed)" once it's gone), a dismiss button and "Clear all".
  Unread messages tint their icon; a repeated message bumps a ×N count instead of piling up.
  Replaces the red error line under the title bar (failed terminal, panel limit, nothing to
  send to, failed workspace folder). Groundwork for reporting what couldn't be restored when
  state is saved between launches. A new message (or a repeat) briefly flashes the
  bar in its level's color, to catch the eye.
- Terminal: macOS line editing keys work in shells and Claude Code, sent like iTerm2's
  "Natural Text Editing": ⌘←/→ line start/end (^A/^E), ⌥←/→ and ⌃←/→ by word (ESC b/f),
  ⌘⌫ to line start (^U), ⌥⌫ word back (^W), ⌥⌦ word forward (ESC d). Fixes ⌥← clearing
  Claude Code's input: it sent ESC + the arrow (ESC ESC [D), read as Esc Esc. ⌘ arrows were
  dropped and ⌃ arrows lost their modifier. Other modified cursor keys (e.g. ⇧↑) now use
  xterm's CSI 1;<mod> form.
- Text boxes (diff filter, inline diff comments, code review comments and summary) are now
  real editors: a cursor moved by arrows, ⌥/⌘+arrows, home/end and clicks; ⇧ to select, drag
  and double-click to select; ⌥⌫ / ⌘⌫ to delete a word / to line start; ⌘A/C/X/V; IME
  composition (dead keys, CJK). `TextInput` adapts gpui's `examples/input.rs` to multiple
  lines, no new dependency. Text still lives in `Review`; the edited box shows the input and
  writes changes back. Inline comments draw the input once per row, clipped, so it keeps
  working as rows scroll; review boxes scroll inside the input to follow the cursor.
- Code review panel: a send button on each comment sends just that comment with its lines and
  removes it; the rest of the review (other comments, summary) stays to send later. Followed by
  a new line, like sends from the diff.
- Diff: finishing a selection (click, drag or shift-click) shows comment and send buttons next
  to the pointer, where you're looking, instead of buttons at the line's start or the top bar.
  Send (⌘↩) sends the lines and clears the selection; comment opens the inline comment, whose
  header now also has a send button (⌘↩) that sends lines + comment and dismisses it. Unsent
  comments stay in the code review as before; shift-click moves a comment being typed to the
  extended selection. The buttons hide on Esc, scroll or a new click. Hovering a line only
  highlights it now; count and copy stay in the top bar.
- Diff: an empty inline comment is dropped when focus moves to another panel too (was only on
  Esc or a click in the diff). Fixes the known issue.
- Fix: the new line after lines sent from the diff got Claude Code to submit; it's now sent as
  its own keypress 150ms after the paste. Arriving right behind the paste, ESC and CR were read
  as two keys.
- Diff: lines sent to the terminal are followed by a new line (shift+enter's ESC+CR), so you
  can type the question right below them. Only sent when the app has bracketed paste on (Claude
  Code, zsh), since in a plain shell CR would run the line. Code review sends are unchanged.
- Terminal: shift+enter sends ESC+CR, so Claude Code inserts a newline instead of submitting
  (what its `/terminal-setup` configures elsewhere). Fixes the known issue.
- Terminal: files dropped from Finder are pasted as shell-escaped paths (with a drop highlight),
  and the terminal takes focus. Claude Code attaches dropped image paths, e.g. screenshots.
  Paths with control characters are skipped since they can't be pasted as one word.

## 2026-12-07
- Workspaces: several independent panel setups in one window, each rooted at a folder. "+" /
  ⇧⌘N picks the folder (system picker; cancelling creates nothing) and opens a workspace with
  Claude, like the app at launch (whose first workspace uses the app's working directory). New
  terminals start in the root; new diffs follow the last focused terminal as before, falling
  back to the root; ⇧⌘R code review uses the root's repo, resolved to the repo root in the
  background (fixes the subfolder known issue). Switch with ⌃1..⌃9 or the rail/sidebar; hidden
  workspaces keep their terminals and diff watchers running, and focus is restored on return.
  New root view `Workspaces` wraps `Workspace`. Review comments and the panel cap stay per
  workspace (see backlog).
- Workspace title bar: the root folder's name (in place of "Plex") with its full path in small
  grey text below, and a "⋮" menu with "Close workspace" (⇧⌘W; greyed out for the only one).
  Closing asks first with a system alert, since its terminals and agents are stopped and its
  code review comments lost. Menu items can now be disabled.
- Workspace sidebar: the rail of workspace numbers expands (⌘B or its button) into a sidebar,
  resizable by its right edge (140–480px). Each workspace is a block: its name and ⌃<n>, then
  (chevron to show/hide) its panels in layout order and a "New panel" row with the "+" menu's
  items. The active workspace's block, and its number in the rail, sit on a light grey
  background. Panel rows use a smaller font; clicking one switches to its workspace and focuses
  it. The active panel of the shown workspace has white text and a white dot plus ⌘<n> hints on
  its rows; hidden workspaces show no hints (⌘<n> doesn't reach them) and a dot in the title's
  color on the panel they'll focus on return.
- Tests (`tests/workspaces.rs`): per-workspace panels, switching (also from a focused terminal)
  and focus restore, root folders for terminals/diff/review, close via menu and shortcut with
  cancel/confirm and the last-workspace guard, sidebar collapse/resize/expand, panel list and
  focus, adding a panel from the sidebar, active/remembered dots, hints only when shown.
- New diff panels (⇧⌘G, "+" menu) open on the repo of the last focused terminal, following its
  `cd`, instead of the app's working directory (still the fallback). The directory is read from
  the PTY's foreground process (`tcgetpgrp` + `proc_pidinfo` on macOS, `/proc` elsewhere), so no
  shell setup (OSC 7) is needed; the spawned pid alone isn't enough since macOS login shells run
  under `login`. Resolved to the repo root, so subfolders share the repo's comments. Adds `libc`
  (already a transitive dependency). Tests: `cd` is tracked; ⇧⌘G follows the terminal.
- Terminal: select text with the mouse (drag; double-click selects a word, triple-click a line)
  and copy it with ⌘C. Uses alacritty's own selection, so it follows scrollback and copies
  without trailing blanks; typing clears it. ⌘C without a selection does nothing (ctrl-c still
  interrupts). Tests: drag + ⌘C copies, double-click selects a word, typing clears it.
- Diff: folder button in the toolbar picks another folder (system picker); the panel then shows
  that repo's diff in place, with the repo's comments. A subfolder resolves to its repo root, so
  it shares comments with the root. Diff and code review panel titles now name the repo
  ("Diff · plex") to tell panels apart. Tests: retarget to a subfolder of another repo, non-repo
  folder.
- Claude button (bot icon, ⇧⌘C, also in the "+" menu) opens a "Claude" terminal panel running
  Claude Code. `claude` is now the PTY program itself (`$SHELL -l -i -c 'claude; exec "$SHELL" -l'`)
  instead of being typed into a shell, so there's no flash of a prompt + typed command; login +
  interactive keeps the user's PATH, and a shell takes over when Claude exits. The startup
  terminal uses the same path (`Workspace::with_claude`); `run_command` is gone.
  Tests: e2e agent terminal (stand-in command, then the shell), button tooltip.
- Diff: line-number gutter with the old and new file line number of each line (counted from
  the `@@` headers by `git::line_numbers`; hunk/meta lines and `\ No newline` notes get none).
  It stays pinned when scrolled sideways: an opaque copy sits over the in-flow one, so no pixel
  widths need measuring. Tests: unit test for the numbering, UI test for numbers and pinning.
- Code review panel: click a comment's lines to show them in the diff. The repo's diff panel
  scrolls them to the middle, selects them and gets focus; their file is expanded and a filter
  hiding them is cleared. Without a diff panel one is opened, and the jump happens once it has
  loaded. Outdated comments aren't clickable (their lines are gone). Tests: jump into a
  collapsed + filtered diff, and with the diff panel closed.
- Fix: a comment on a line that repeats earlier in its hunk (e.g. `+}`) showed under the earlier
  copy. Comments now also remember their offset from the hunk (or file) header, and `find`
  picks the matching lines closest to that spot instead of the first match.
- Quick panel resizing: panels in a side-by-side split get "narrower"/"wider" icons in their
  header, and ⌥⌘- / ⌥⌘= do the same for the focused panel. One step is 10% of the window width
  (converted to the closest side-by-side split's ratio, so nested splits move by the same amount);
  clamped like divider drags. Lone or only-stacked panels show no buttons.
- Layout presets: hovering the columns icon next to "+" (shown with 2+ panels) opens a dropdown
  that rearranges all panels into columns, in on-screen order: "Equal width" always, plus 60/40,
  40/60, 75/25, 25/75 for two panels and 50/25/25, 25/50/25, 25/25/50 for three. It closes when
  the pointer leaves the button and menu; a transparent strip bridges the gap between them. No
  tooltip on that button (it would cover the menu); the menu has a "Panel layout" title instead.
  Both dropdowns share the menu box styling. Logic lives in `layout.rs` (`resize_width`,
  `columns`, `column_presets`). Tests: layout unit tests, UI tests for the buttons, shortcuts,
  presets, hover open/close and tooltips.
- The app now runs `claude` in the initial terminal on startup, so the agent is ready right
  away. Done from `main.rs` via the new `Workspace::run_command` (types the command + Enter into
  the last-focused terminal), so tests that build a `Workspace` don't launch it.
  Test: e2e command run in the initial terminal.

## 2026-12-06
- Diff comment button now shows on any hovered line, not only on selected ones. Clicking it
  inside the selection comments on the whole selection; on any other line it comments on just
  that line (the selection moves there). Hover is tracked by enter/leave events, so the button
  hides when the pointer leaves the line. Test: commenting on an unselected line.
- Fix: summary and comment boxes in the code review panel didn't wrap, so long text ran out of
  the box. They now wrap like text areas, grow from 2 up to 4 lines, then scroll vertically,
  staying scrolled to the end while typing. The caret is drawn as a character after the text so
  it wraps with it. Test: wrapping, growth, the 4-line cap and following the end.
- Code review panel: summary box pinned at the bottom and a "Send to agent" button (⌘↩). It
  pastes one Markdown message into the last-focused terminal: `# Code review`, the summary, then
  per comment its path (noting if outdated), its lines in a ```diff block (fence lengthened if the
  code contains backticks) and the comment. Blank comments are skipped; the button is disabled
  with nothing written. After a successful send the review (comments + summary) is cleared; with
  no terminal open it's kept and an error is shown. `Workspace::send_text` now reports success.
  Tests: message format unit test, e2e send to a real shell, no-content / no-terminal cases.
- Review comments: hover selected diff lines and click the comment icon to add a comment, typed
  into a box right under the lines (Enter for a new line, ⌘V, Esc to leave; an empty comment is
  dropped, the trash icon deletes). Once a repo has comments, "Code review (N)" in the diff bar
  opens or focuses its **Code review** panel, which lists every comment with its lines, editable;
  also from "+" or ⇧⌘R (current directory's repo). Comments live in a `Review` entity per repo
  that the diff and review panels share, so edits show up in both. They're stored as a snapshot of
  the lines and found again by content after each refresh; when the lines change they're hidden
  in the diff and marked "outdated" in the panel. Inline comments are rows of the diff's
  `uniform_list` (one per text line), so the list stays virtualized. Typing/paste handling for
  the filter and comments is now shared in `text_input.rs`. Tests: `tests/review.rs`, unit tests
  for finding comments and text editing.
- Diff: select lines (click, shift-click, or drag) and copy them (⌘C) or send them to a terminal
  (⌘↩, or the send button next to the selection count), e.g. to discuss them with an agent
  running there. The sent text is prefixed with the file path and hunk header so the agent knows
  where it's from; it goes in as a bracketed paste (inserted, not run) into the terminal that last
  had focus, which then gets focus so you can type your question. Escape clears the selection.
  Line-based for now, not character-based. `Terminal::paste` is the entry point for sending
  input to a terminal from other panels. Tests: click/shift-click/drag/escape, copy, tooltips,
  e2e send into a real shell, error when no terminal is open.
- Diff: the header of the file at the top of the view stays pinned while its lines scroll, so
  it's always clear which file you're in; the next file's header pushes it up as it arrives.
  Drawn as an overlay over the list (computed from the scroll offset; rows are uniform height),
  so the list stays virtualized. Clicking the pinned header collapses the file and scrolls back
  to its header. Tests: pinning, push-up, switch to next file, collapse from pinned header.
- UI font is monospace everywhere: one `plex::FONT_FAMILY` (Menlo) set on the workspace root,
  tooltips and the drag preview (separate views, so they don't inherit it), and reused by the
  terminal and diff. Chrome previously fell back to gpui's default system font (San Francisco).
  No test: gpui's test platform has a no-op text system, so font metrics can't be asserted.
- Diff: file header names at 10px, with their own line height so they're vertically centered
  in the header bar instead of sitting in the 18px code-line box. Test: label centered in bar.
- Diff: search icon (Lucide `search`) leading the filter input; file names in headers a size
  smaller (12px) so the bold path doesn't dominate the code. Tried an empty row between files;
  dropped, it looked off. Tests: icon placement, files sit flush (no gap rows).
- Diff: long lines scroll horizontally (trackpad or shift+wheel) instead of being cut off at the
  panel edge. Uses gpui's `uniform_list` unconstrained horizontal sizing; the list measures only
  the widest row (most characters, since the font is monospace), so it stays virtualized. File
  headers stay pinned while scrolling (offset back by the scroll amount) and show just the path
  instead of `diff --git a/.. b/..`, truncated with an ellipsis; the filter matches headers on that
  path. Tests: scroll offset, pinned headers, clamping at the line end, no scroll when it fits.
- Fix: mouse wheel did nothing in full-screen terminal apps (e.g. Claude Code's chat, less, vim):
  the view only scrolled its own scrollback, which the alternate screen doesn't have. Now, like
  xterm/alacritty: if the app tracks the mouse, the wheel is sent as mouse button 64/65 reports
  (SGR or legacy encoding, at the cell under the pointer); else on the alternate screen it's sent
  as ↑/↓ (alternate scroll, honoring app-cursor mode); otherwise scrollback scrolls as before.
  Tests: encoding unit tests; e2e with a real shell for both alt-screen arrows and SGR reports.
- `⌘1`..`⌘9` focus panels; each panel header shows its `⌘<n>` hint. Numbers follow the on-screen
  layout order (left→right, top→bottom), so they stay correct after panels are moved. One
  `FocusPanel(n)` action (gpui `no_json`, no serde needed). Test: focus by number in layout order.
- Fix: diff panel went stale (e.g. still showed changes after committing from the terminal). It
  now watches the repo root, `.git/` included, and refreshes automatically, batching event bursts
  (200ms quiet, at most 2s). New dep `notify` (standard Rust file watcher; FSEvents on macOS):
  instant updates with no idle cost, unlike polling git. All git calls use `--no-optional-locks` so
  our reads never write `.git/index` (would race user git commands and retrigger the watcher).
  Unchanged results skip re-rendering. Test: edit then commit in a temp repo, no manual refresh.
- Icons: replaced Unicode glyphs (+ × ⧉ ⊟ ⊞ ✓ ▾ ▸) with Lucide SVGs (v0.460.0, ISC; license in
  `assets/icons/LICENSE`) for consistent size/weight regardless of installed fonts. Embedded with
  `include_bytes!` and served by `icon::Assets` (no new crate). Shared `icon_button` helper for the
  four icon buttons. Test: every icon loads as SVG.
- Tooltips on all icon buttons: new panel (+), close panel (×), copy path (⧉ / "Copied"),
  collapse/expand all (⊟/⊞). Shared `Tooltip` view in `tooltip.rs`. Tests hover each button.
- Diff: collapse/expand-all button (⊟/⊞) on the right of the diff toolbar. Collapses every file if
  any is expanded, otherwise expands all. Test added.
- Fix: diff rows sized to their text, so file header bars (and the copy button) and added/removed
  backgrounds stopped short of the panel edge. Rows are now full width. Test added.
- Diff: copy button (⧉) on the right of each file header copies the repo-relative path; shows ✓
  for 1.5s. Path comes from `rename to` / `+++ b/` / `--- a/` (deleted) lines, else the symmetric
  `diff --git` header, so renames and paths with spaces work. `git diff` now forces `a/`/`b/`
  prefixes so user config (`diff.noprefix`) can't break parsing. Tests: path parsing unit tests,
  UI test that copying sets the clipboard and doesn't collapse the file.
- Fix: Enter (and Tab) in the diff filter inserted a newline; the filter now ignores control
  characters so it stays a single line. Test added.
- Diff: filter bar (`⌘F` or click) shows only files whose path or any line contains the query
  (ASCII case-insensitive), highlights matches and shows "N of M files". `esc` clears, `⌘V` pastes.
  The `diff --git` header prefix isn't searched so e.g. "git" doesn't match every file. Minimal
  hand-rolled input (gpui 0.2 has no text field). Tests: content/path filtering, escape, click+paste.
- Diff: click a file header (▾/▸) to collapse or expand that file's diff. Collapsed files are
  remembered by header across refreshes; the visible-row list is recomputed only on toggle/reload,
  not per frame. Test: collapse, refresh keeps it collapsed, expand.
- "+" button in the title bar opens a dropdown to pick a new panel's type (Terminal, Diff), with
  shortcut hints. Clicking anywhere outside closes it (window-sized backdrop that blocks clicks to
  what's beneath). Tests: open each type from the menu, close on outside click / second "+" click.
- Limit open panels to 4 per kind (terminals, diffs); opening another shows an error until one is
  closed. Workaround for the UI freezing with many terminals open. Tests for both limits.
- Diff panel: `⇧⌘G` opens a panel showing all uncommitted changes vs HEAD (staged, unstaged and
  untracked files) as a red/green unified diff; `⌘R` refreshes. Uses the `git` CLI (no new crate,
  same output as the user's `git diff`) run in the background, with repo-config hooks disabled
  (`--no-ext-diff`, `--no-textconv`, `core.fsmonitor=false`). Rendered with `uniform_list`.
  Repos without commits diff against the empty tree. Tests: parser unit tests, e2e against temp
  repos (modified/untracked/staged/no-commit/not-a-repo/refresh), workspace action test.
- Renamed project from Pointa to Plex (crate `plex`, binary `plex`, window title, docs).
- Fix: `cmd-t` did nothing after closing all panels. Nothing held focus, so no key context matched;
  the workspace now has its own focus handle that takes focus when no panel is left.
- Panels: workspace is a binary split tree of panels (`layout.rs`). A `Panel` wraps any view, so
  terminals and future content kinds share the same shell. Drag a panel header onto another panel's
  edge to dock it there, or its center to swap; drag dividers to resize. `cmd-t` new terminal (splits
  focused panel), `cmd-w` / × closes a panel (shuts down its shell). Tests: tree unit tests,
  UI tests for new/close/drag-to-edge/swap/divider resize, terminal release on close.
- Terminal emulation: embedded shell via `alacritty_terminal` (PTY + VT parsing on its own thread).
  Renders 256/true colors, bold/italic/underline/inverse, cursor; keys incl. ctrl/alt/arrows,
  `cmd-v` paste (bracketed paste with ESC stripped), wheel scrollback, resize to pane bounds.
  Tests: e2e with real `/bin/sh`, UI typing/paste tests, key-mapping and palette unit tests.
- Makefile: `make up` starts the app; `build`, `release`, `test`, `lint`, `fmt`, `check`, `clean` targets.
- Initial gpui project: main window with `Workspace` root view and title bar,
  `cmd-q` quit action, UI smoke test (`tests/ui.rs`), CLAUDE.md with project rules.
