# Backlog

## Ideas
- Canvas text selection, follow-ups: a selection spans one text run (a paragraph, a line), not
  several blocks of a Markdown answer at once; no shift-click / word-by-word drag after a
  double-click; truncated (one-line) texts select within what's drawn; an agent node's "Copy
  text" can't give its latest answer (its Claude's turns are only read while its Claude node
  is drawn); the node's name / header and a PR node's branch line aren't selectable (they're
  the drag handles); a selection in a node removed from the canvas stays copyable until the
  next press.
- Claude node (canvas), follow-ups: a model-written one-line summary per turn for its bubbles
  (now the answer's first sentence, or a `TL;DR:` line, which no agent is asked to write yet:
  an agent setting could ask for it); interactive slash commands (`/model`, `/config`, `/resume`, custom ones…) from its
  prompt box (they open a picker: the box points to the terminal); Claude Code's prompt
  suggestion when it wraps past its input row, or comes later than 5 s after the turn (it's
  looked for 0.7 / 2 / 5 s after the Stop, off the screen: Claude Code gives it to hooks and
  transcripts nowhere, only to `--print` stream-json); the bubbles and box scaled with the node's content size (they follow the
  zoom only); a node on top of a Claude node still counts as pointing at it (its hover is
  hit-tested by geometry); subagents' work in its live
  steps.
- Generating walkthrough, live line: run `claude -p --output-format stream-json --verbose` in
  `walkthrough_job` and show the latest tool use (Read <file>, Grep …) under the spinner, as
  `render_live` does for agents (the result text still parsed for its errors). Also a
  dedicated walkthrough canvas node rather than the Walkthrough panel's.
- Canvas parity (the Task / Tasks panels can, a canvas task node or its quick list can't;
  where it goes on the canvas is the user's call): a started task's plan to review (edit,
  Start agents, Discard plan); the lead's work summary; "Generating…" + Stop for a task's
  walkthrough (the menu then has no walkthrough row); a PR task's stack buttons and
  out-of-date alerts (`render_stack_buttons`, `render_stack_state`); dependency / dependent
  rows (the canvas has edges and View chain); Archive shown off with why while unfinished tasks
  depend on it (the canvas menu has no disabled rows: it's refused in the status bar); Delete
  task… on an archived task's quick-list row (only Unarchive there); Open in tab (no tabs in
  canvas mode). PR, agent and repo nodes (shown as blocks in the dashboard, not actions):
  the Task panel's "Task A's branch moved" / "PR merged" warning under an agent row, on the
  agent node (the edge's warning shows it only while both task nodes are there); the
  merge-up-the-stack run's progress (`stack_updates::render_plan`) on agent / repo nodes; the
  PR panel's split stack view (each part's title / description / Update, Restack, Re-split)
  on PR nodes; a task agent's PR failure + fix under its worktree row on a repo node; the
  Chain panel's "Running…" row while a PR action runs (the canvas menu just leaves it out).
- Canvas mode, follow-ups: the prototype's radial "⋮" menu (a plain dropdown now); more node
  kinds (the workspace agent); a minimap; pinch to zoom (gpui has no magnify event; ⌘+scroll
  does it); the app's own
  zoom (⌘+/⌘−) can't be changed in canvas mode, where those keys zoom the canvas. A repo node's
  commits are read again only when its branch's standing against origin changes (ahead,
  behind, uncommitted), so a commit on a branch with no upstream and a clean tree before and
  after shows late; a panel that
  opens after a wait (the workspace agent's Claude, a diff) goes where it would, not where the
  canvas menu was opened.
- Canvas lead node, follow-ups: its recent lines and the plan before (for "changed" marks)
  are in memory only, gone after a restart, and its plan cards after the agents started too
  (`task.plan` is cleared on start); "changed" compares with the plan the lead proposed before,
  not with the user's own edits in the Task panel's plan form; no Start / Discard plan buttons
  on the node yet (the task node and Task panel have them); its "Needs you" border is only on
  the lead's node, agent nodes still show it on their edges only.
- Canvas task flows, follow-ups: ports (`Rank::ports` is always off); the layout goes by nodes' sizes, not their drawn height, so an agent node growing with
  its live line can come closer than 44 px to the one under it; pushing only goes right,
  so a frame growing down into a node to its left pushes it far right; a panel opened next to
  a flow's task node lands in its frame and is pushed out right of it.
- Canvas View chain with flows: only the tasks it just put there are placed again by their
  frames; a frame that grows later (agents joining, ports) pushes the tasks under it right,
  not down, so the column can break until Finish chain… (or a new View chain of a fresh
  canvas) lays it out again.
- Canvas flows, hand placements, follow-ups: a node put by hand stays at its offset from the
  flow's origin even as the nodes laid out around it grow (they go down past it, not around it);
  Compact all pins every flow node; the frame label has no right-click menu (Reset layout is
  on the task node's menu); a task node dragged away leaves its slot empty (the rest keeps its
  place), until Reset layout.
- Canvas trail / Follow / stage rail, follow-ups: the
  rail and narration show only once a node of a flow was selected or focused (nothing for a
  canvas with flows but no focus); Follow off isn't saved; a trail node has no "⋮" button
  (right-click or its More… port); an agent whose Claude isn't open counts as done for the
  trail and the rail.
- Canvas task flows, several at once, follow-ups: the same frame / flow approach for other
  flows (a tracked PR row's "Update from main" or walkthrough run, a chain's "Run chain") with
  their own rows in the task list; the task list has no cap or scroll for many flows, and
  covers nodes at the canvas' top left (no collapse); the edge pointers' width is estimated
  from their label's length; a task with no node waiting but working has no pointer (only its
  row); a dimmed task's More… shows only on hover; no keyboard way through the list (next
  waiting task).
- Canvas selection, follow-ups: Space pans only while the canvas itself has focus (not while
  a panel node's terminal does).
- PR task stacks, follow-ups: uncommitted changes made outside an agent (an editor) show
  only at the next check (an agent's activity, a branch moving); a stack split at a PR with
  two PRs on it (a tree) isn't one plan; the Chain panel doesn't show PR task stacks.
- Merge main up the stack, follow-ups: a dependency with several dependents (a tree) is
  updated one chain at a time (the second run finds the shared bottom up to date); a worktree
  heading's stack popover doesn't list the steps (its heading has the warning icon, the PR
  panel and a tracked stack's row the progress); a run isn't saved, so it's gone after a
  restart (running it again skips the branches already merged).
- Tracked PRs, follow-ups: a split task agent's tracked parts are updated as plain branches
  (merged into one by one, not rebuilt from the agent's branch as its task chain's plan does);
  a PR whose branch isn't checked out opens on GitHub rather than adding a worktree for its PR
  panel; the rows' PRs are looked up once per launch (and when Plex makes one), not refreshed
  on their own; reordering rows.
- Tracked PRs' "Ask agent…", follow-ups: a stack's agent runs in the top worktree, so Claude
  Code asks before editing the other parts' worktrees (no `--add-dir` for them); its brief file
  (`asks/` in the workspace's folder) is overwritten by the next ask after its agent closed;
  a narrow sidebar cuts the row's label and changes to make room for its buttons (the row
  could move them to a second line or show them on hover).
- Stacked PRs across tasks, follow-ups: rebuilding a dependent's commits onto main after a
  squash merge as Restack does (its agent is asked to rebase now); a PR panel links its chain
  downward only (the tasks depending on it link from their own PR panels).
- Task panel's answers in place: several questions at once and multi-select questions (answered
  in the agent's Claude now; its prompt steps through them with tabs and a Submit screen); the
  todo item from Claude Code's newer TaskCreate / TaskUpdate tools (only `TodoWrite` is read: a
  TaskUpdate names the task by id, so its subject would have to be kept from the TaskCreate).
- Panel popup: drag its header into the layout (the backdrop covers the drop targets now), a
  setting for `POPUP_AT_PANELS`, and a way to dismiss a terminal's popup by key (Escape is
  the shell's).
- Status bar usage: also Plex's child processes (terminals' shells, agents, `gh` / `git`), whose
  share is mostly network; network per process has no public macOS API (`nettop` uses a private
  framework), and Plex's own process barely uses any.
- Agent personalities: give the Workspace, Lead and Dev agents each a personality / voice of
  their own (in their prompts), beyond their role.
- Continue from PR: PRs from forks (shown disabled in the search: their branch is in the fork,
  so it'd need the fork as a remote or `gh pr checkout`); closed / merged PRs; a progress line
  on the task while the PRs' branches are fetched (only a status-bar note now).
- GitHub PRs: GitHub Enterprise hosts, PRs from forks, reviewers
  and labels, CI status; a "Pull request" button on the task panel for all its agents at once.
- PR descriptions: pick among several templates in a `pull_request_template/` folder (Generate
  uses the first), streaming the generated text in as it's written, a Cancel for a slow
  Generate, and generating the title too.
- Markdown preview: text can't be selected or sent to the agent (switch to the lines for that);
  no syntax highlighting in code blocks; images show as their alt text (a link); the preview
  doesn't keep the scroll position of the lines when toggled.
- Interact with the diff: accept / reject / edit individual hunks (`stack::parse_hunks` /
  `stack::patch` build a patch of chosen hunks already).
- Stacked PRs: splitting a plain worktree's branch outside a task, splitting one hunk's lines
  between layers, dragging layers to reorder them, closing the PR of a merged or removed layer
  from Plex (it's left open on GitHub, with a note), a branch name following a renamed layer
  that has no PR yet, a link to
  the other part in each PR's description, a "Stacked on #N" note, and restacking a part after
  a regular merge of the one below without the merged-PR lookup; a Draft option for "Create
  stacked PRs".
- Walkthroughs: the lead answers a step's question with a tool that adds the answer under the
  step (or inserts a sub-step) instead of in its terminal; comments on unchanged lines outside
  the diff (`Comment` would need a file-line anchor; only diff lines take comments now);
  re-anchoring a step whose code changed (like `review::find`) instead of only marking it;
  steps in repos no agent of the task works in; syntax highlighting of a step's code.
- Commit history: review comments on a commit's diff (hidden there today, as comments are tied
  to working-tree lines); a "Commits…" command palette item per worktree opening its diff
  panel with the list open; more than the latest 50 commits (paging, search), other branches,
  merge commits vs other parents than the first.
- Diff context expansion: expanded lines never collapse; they're kept by new-side line number,
  so an edit above shifts which lines show. A comment on an expanded line goes outdated
  (as for hunk lines) only when that line no longer reads the same at the same place: the file
  changed so it doesn't match. Not saved between launches, nor shared with a second diff panel
  of the repo: there, comments on expanded lines show as outdated until the lines are expanded
  again. Expanding clears the line selection. No expansion for deleted files (would need the
  old side from git) or files over 1 MB.
- Code review: choose which terminal to send to (currently the last-focused one); keep a history
  of sent reviews instead of clearing.
- Code review: choose the repo per review panel (⇧⌘R uses the workspace root's repo; the diff's
  "Code review" button already follows the diff's repo).
- Workspaces: rename them (the name is only given when creating one), reorder them and their
  repos.
- Tasks: New Task takes a summary, links and dropped files; a task lead Claude proposes which
  repos and agents are needed, you approve, Plex creates the worktrees and starts the agents.
  The task's worktrees and agents carry its id; task-level diff and code review span their
  changes. Planned in docs/TASKS.md, part 2; making a task, its lead and the lead's agents
  and the task diff, review, finishing and deleting are built (phases 2 to 6).
- A note could start New task too, as terminal and file preview selections do (⇧⌘T). A
  lead could propose follow-up tasks (`propose_task` is the workspace Claude's only).
- Task panel header: wrap its buttons (Accept / Discard / Start / Lead) in a narrow panel;
  today they stick out over the panel next to it, where clicks land.
- Config setup mode: a config's repos carry `clone` URLs (and a `root` folder to clone into),
  so a shared config clones the repos on first open; "Save as config…" fills `clone` from each
  repo's `origin`. Planned in docs/TASKS.md, part 3.
- Sidebar: close a panel from its row; drag panels between rows/workspaces.
- Tabs inside a panel (split tree leaves as tab groups).
- Workspace tabs: reorder them by dragging; drag a panel onto "+" for a new tab; a close-tab
  shortcut.
- Task auto mode: a setting (per workspace or config) to make Run the default for new tasks;
  a way to turn auto off for a running task (or on for one started with Start). A plan that
  fails the checks waits for review and the lead is told, but nothing retries if the lead
  doesn't propose again. Hidden panels start at the terminal's default size until shown, so
  Claude's first screen is drawn narrow. The trust key is set in `~/.claude.json` while Claude
  Code may be writing it too (rare; the dialog then shows once and the next start sets it
  again).
- Task tabs: an option to open every task in its own tab when it's started; a tab's dot
  ignores subagents (as panel dots do) and a "done" clears only once its panel is focused, so
  a tab can stay green until you look at each agent. A panel of a task's tab dragged to
  another tab stays there, but the task's next new panels still open in the task's tab.
  Opening a task's panel in its tab switches to that tab, also when an agent is started in the
  background.
- Let the user save named layouts (e.g. their current arrangement) next to the built-in presets
  in the layout dropdown. `Layout` already serializes (saved between launches).
- More layout presets with rows (e.g. a grid, main on top with the others side by side below;
  "Main + stack" done), and presets for 4+ panels beyond "Equal width" / "Main + stack". Let
  "Main + stack" pick the focused panel as main instead of the first one.
- Resize height of stacked panels (buttons/shortcuts only change width today).
- Keyboard navigation between panels by direction (focus left/right/up/down); `⌘<n>` done.
- A `claude` typed in a terminal is restarted in a new terminal: the shell's scrollback,
  history and variables (e.g. `FOO=1 claude`) don't carry over.
- Agent button: other agents besides Claude Code (`Workspace::open_agent` takes any command).
- Investigate OpenCode as a task agent (it picks any model / provider): status from
  `opencode serve`'s event stream (or a plugin) in place of Claude's hooks (`agent_hook.rs`),
  Plex's MCP server and prompt through its config (`OPENCODE_CONFIG_CONTENT`, `AGENTS.md`) in
  place of `--mcp-config` / `--append-system-prompt` (`claude_context`), whether a session id
  can be chosen or learned, answering its permissions / questions through the API, the TUI in
  Plex's PTY (`opencode attach`). Then an `AgentKind` at the places that start or read Claude
  (`open_claude`, `claude_command`, `agent_hook`, `subagent_task`, `claude_trust`,
  `walkthrough_job`), task agents first, leads later.
- Notes: user-assigned shortcuts to send a note; reorder notes; search them (or list them in
  the palette). Two panels editing the same note box at once don't see each other's typing
  until the box is clicked again.
- Confirm dialogs in the app's own style instead of the native system alert (close workspace
  uses `window.prompt`). `cx.set_prompt_builder(..)` swaps the renderer for every
  `window.prompt`, so callers and tests (`has_pending_prompt`) stay as they are. Worth it once
  there's a second confirm or the native look bothers.

- Settings beyond colors: UI and monospace fonts (terminal only monospace), code font size and
  line height (with limits), shell, Claude command / prompt, keybindings.
- Settings: a row's "Reset" (and its "changed" marker) compares with the dark default, so after
  picking the Light preset every row offers a reset back to its dark color.
- Settings: a color picker next to the hex box; editing `settings.json` by hand only applies
  after a restart (could watch it with `notify` like the diff does).

- Jira (New task from Jira): filter the search to my tickets or a project; copy the ticket's
  attachments into the task's files; update the ticket's status when the task finishes; give
  agents Atlassian's MCP server; a "Run sign-in in a terminal" button in the setup popup.

## Todo
- Canvas ports: "PR ready" goes by the PR being open, not its checks (Plex doesn't read
  them yet): Merge is offered while checks run, and `gh pr view`'s merge state refuses it then.
  Read checks (`gh pr checks`) and show them on the PR node, Merge suggested once they pass.
- Canvas ports: Edit plan opens the Task panel's plan editor, not the plan cards in place;
  Re-run an agent sends it a follow-up (`ask_agent`), not a fresh start from its brief.
- Canvas ports: a merge of a whole stack bottom first (each PR now has its own Merge); a
  waiting node with another under it in its rank leaves room for its ports below it, the last
  one doesn't (so a column of one lays out as before), so a column of ports may reach past the
  rank's bottom node into the frame's room; the edge pointers point at a task's suggested
  waiting node only, not each of them.
- Canvas ports of a task not in a flow (a task to do) don't push other
  nodes out of their way: they draw under any node over them.
- Canvas More… port: no ↑ / ↓ / Enter through its list; a long list doesn't scroll (the
  wheel pans the canvas) and its box isn't kept inside the canvas; a hovered node's More…
  pill overlays the nodes right of it; a tracked PR's "Ask agent…" opens the sidebar's box on its node, not a box in the
  list; a task node has no "Ask agent…" (its agents' nodes do), only "Ask lead…".
- Notifications: keep them across restarts (now in memory only); settings to mute kinds (e.g.
  plain Claude panels finishing); a sound.
- Answer an agent's AskUserQuestion options directly from the task view (the PreToolUse hook
  already sees the question and options).
- Worktrees (steps 1–4 done: pick, create or remove one in the sidebar, branch label on
  panels, saved folders, branch diff, sidebar groups, colors):
  - "New worktree" box: no spinner while git runs; a second ↩ meanwhile tries again and fails
    with "already exists".
  - Branch diff: pick the base branch (now always the main worktree's); refresh when the
    base branch moves (only the worktree is watched).
  - Sidebar: collapsed heading keys of removed tasks, repos and worktrees stay in state.json.
  - Resume the subagent's Claude session when opening a Claude panel in a worktree a subagent
    created (`agent-<id>`), instead of starting a fresh session there. Find the session from
    the subagent's files next to its `meta.json`.
  - Agent worktree tasks are read from Claude Code's undocumented subagent `meta.json`;
    re-check after Claude Code updates. Not shown yet in panel headers (only their tooltip).
  - Worktree colors: past 6 worktrees colors repeat; pick a color per worktree by hand. A
    new worktree can shift another's color when it takes that one's hashed pick first.
  - Claude Code subagents create worktrees inside the repo, at `.claude/worktrees/agent-<id>`
    (branch `worktree-agent-<id>`). If the repo doesn't ignore that folder, the main diff shows
    it as an untracked entry. Tell the user: e.g. a status bar warning when such a worktree shows
    up and `git check-ignore` says it isn't ignored, offering to add `.claude/worktrees/` to
    `.gitignore` (or `.git/info/exclude`, so the repo's files don't change).
- Save and restore state between launches (in progress: window, sidebar, workspaces, panels,
  layout, review comments and Claude sessions done). Later: terminals (cwd, then scrollback);
  diffs (filter, collapsed, scroll). Whatever can't be restored becomes a status bar message.
- Status bar: messages have no timestamps; the popup doesn't mark messages arriving while it's
  open as seen.
- Claude Code hooks (`agent_hook`): `agents/` is emptied at startup, which would break the
  status dots of a second Plex running at the same time. An interrupt (esc) fires no
  `Stop`: "working" stays until the ~60s idle notification (which isn't taken as a finish for
  the task lead's notes). Panels that ran Claude without
  hooks (no home folder, or `disableAllHooks` / `--bare`) still don't notice a quit.
- Agent status dots pulse by redrawing the whole window ~15/s while any dot shows: ~13% of a
  core in the debug build (4 idle terminals). A "done" dot can stay for long; if it matters,
  keep "done" steady or lower the rate.
- Agent panels for other agents than Claude (`open_agent` takes any command) don't notice a
  quit; Claude's does through its hooks.
- Terminal selection: auto-scroll while dragging past the top/bottom edge (drags outside the
  panel are ignored today); shift-click to extend; shift+drag to select when the app tracks the
  mouse (needed once clicks are reported to apps).
- Terminal: mouse click/drag/motion reporting for TUIs (wheel reporting is done).
- Terminal links (detected `path:line` done): OSC 8 hyperlinks; paths wrapped across rows;
  `a/` / `b/` prefixes from git output; http(s) URLs (open in the browser on ⌘-click). A
  path whose file didn't exist when first shown stays unstyled until the next `cd` (the lookup
  is cached); hovering still finds it.
- Command palette: fuzzy (subsequence) matching and highlighting the matched text; files
  (once the file finder below exists); recently used items first; per-worktree "New Claude
  Code in …" items (a worktree item only opens a terminal now).
- File finder: highlight the matched characters; recently opened files first; list files
  outside a git repo (now shows git's error); keep the list between openings instead of
  running `git ls-files` each time. Only one file preview is open at a time (a pick or a
  terminal link replaces its file); maybe allow several. Filtering runs on the UI thread per
  keystroke: fine for tens of thousands of files, move to the background if huge repos lag.
- File preview: `syntect` highlighting; reload when the file changes on disk (then clamp or
  drop the line selection, which is only cleared when another file is opened); sticky line
  numbers when scrolled sideways; later a ⌘-hover peek.
- Open in editor: only Zed for now (`zed` on PATH). Launched from Finder the app gets a minimal
  PATH without `/usr/local/bin`, so `zed` isn't found there; read the login shell's PATH once
  at startup, or let the editor command be configured. Let the user pick the
  editor (VS Code `code -g path:line`, Cursor, ...) once there's a config file; also offer it
  from the diff (file header) and at the selected line.
- Terminal: F1–F12 keys.
- Terminal: window title, bell, OSC 52 clipboard (decide on security policy first).
- Terminal: blinking cursor, beam/underline cursor shapes (currently always block).
- Diff: a visible horizontal scrollbar.
- Diff: file "cards" (border around each file, sticky header) drawn from the per-line rows;
  staying on `uniform_list` (decided over a per-file `list`). Blank gap rows looked off.
- Diff filter: jump to next/previous match;
  option to show only matching lines (not whole files).
- Diff selection: character-level selection; auto-scroll while dragging past the panel edge;
  keyboard extension (shift+arrows); choose the target panel to send to (currently always
  the last-focused terminal, which is fine for now).
- Workspaces: pick the first workspace's folder at launch (launched from Finder the app's
  working directory is `/`). Changing folders later is done: add the new repo, remove the old.
- Initialize git repo + CI (build, clippy, test).

- Inline diff comments: wrap text to the panel width as extra rows, max 4 then scroll (now cut off at the edge).
- Text boxes: the first click into a box that isn't being edited puts the cursor at the end
  (only clicks once it's the input place it); no undo/redo, no cursor blink; up/down forget
  the column across short lines; motions step by char, not grapheme (emoji with modifiers
  take several presses).
- Diff: side-by-side view toggle. Old/new line numbers are already parsed (`git::line_numbers`); needs
  pairing removed/added runs into rows, two columns per row. First
  version read-only (selection/comments stay in unified mode); full parity needs a row → line mapping.

## Known issues
- Canvas lead node: its plan cards and recent notes are kept in memory only
  (`CanvasMode::lead_plans` / `lead_recent`; `plan.json` is taken once read), so after
  reopening Plex a started task's lead node shows no plan and only its newest note.
- Tests: `make check` once stalled in tests/task.rs (4 of 36 done); not reproduced (4 copies
  of task.rs at 16 threads, every binary at once, a full run next to 6 busy loops). The
  binary runner (`scripts/capped-test`) now names the stuck tests if it happens again. Under
  heavy load many tests fail rather than hang: their 10 s waits for a terminal's shell or the
  Claude stand-in to start run out (a login shell starts slowly then).
- Task panel: whether a summary is long is guessed from its length (~70 chars a line), not
  measured, so a narrow panel may wrap a "short" one past four lines unclipped.
- Jira: acli's `--json` output and `jira auth status` aren't documented; Plex was written
  against Jira's REST shapes (a list of issues or `{issues: [...]}`; an issue with `key`,
  `self`, `fields.summary/status/description`, description in ADF or plain text) and reads
  signed-out from the status's output / exit code. Check against a real acli. acli 1.3.x was
  reported to fail `workitem view --json` with "unexpected error": shown as the popup's error.
- Test `sent_path_is_relative_to_the_terminal_folder` (tests/file_view.rs) fails when the
  checkout's path is longer than its terminal is wide (e.g. a worktree under
  `.claude/worktrees/`): the sent path wraps, so the screen text doesn't contain it in one line.
- Task pause: Pause interrupts what's running (Esc) but nothing keeps a paused agent from
  being prompted again; Resume only reaches agents whose Claude is open (others are reported).
  The overview's state comes from hooks, so it only knows agents started (or resumed) by Plex.
- Claude sessions keep running in the background when Plex quits (Claude Code's choice);
  restored panels attach to them. Plex doesn't stop them, list them, or offer to attach to
  background sessions it didn't start. An attached session's hooks still write to the status
  file named after the session it was first started with. A resumed task agent or lead is
  told to go on (`--resume` with a message), an attached one isn't, as a background session
  kept working; not checked against a session that was mid-turn when Plex quit. After a
  restart the lead hears which agents came back, but not which of them resumed or attached
  (decided by the shell as each starts).
- Task diff / review: each section has its own filter and scroll (no filter across
  sections). A diff section's folder button does nothing (it switches a diff panel's repo).
  Opened only from the task panel (not the sidebar or palette). Sends to an agent need its
  Claude (or a terminal) open in its worktree; there's no "open it and send".
- Right-aligned button rows (plan card, New task's Start, a review's footer) stick out of a
  narrow panel's left edge, over the panel next to it; the task review's header wraps instead.
- Task plans (phase 3): a card's repo can't be changed and agents can't be added by hand
  (discard and ask the lead). Existing worktrees can't join a task ("Add to task…").
- Test `sent_path_is_relative_to_the_terminal_folder` (tests/file_view.rs) fails when the repo
  lives at a long path (e.g. a `.claude/worktrees/...` worktree): the absolute path it looks
  for wraps across terminal rows.
- Test `finds_actions_by_verb_and_synonym` (tests/palette.rs) runs over the real repo, so a
  worktree whose name contains "new" (e.g. another task's `t-8f6c/tasks-new-button`) outranks
  "New terminal" and fails it.
- Notes to a task's lead about finished agents: typed into its prompt even if the user is
  typing there (mixed into their text); lost on restart (in memory only); a lead not open or
  not yet idle-reported gets them only once it reports done; an interrupted agent (esc) sends
  none until its next `Stop`.
- Subagent statuses come from the hooks of agents started by Plex: a subagent's own events
  carry its `agent_id` (Claude Code 2.1.308; undocumented, re-check after updates). They're
  only known while their agent is open here, and lost on restart (agents' status files are
  cleared at launch). A finished subagent stays listed until its agent's next prompt.
- Tasks: New task's form isn't saved, so a half-filled one is gone after a restart. Folders can't be added to a task, only
  files. Tasks can't be renamed or edited, a proposed one neither (discard it and make
  another). Only a finished, to-do or proposed task can be deleted; a task can't be
  reopened once finished. The Tasks panel isn't virtualized, and its filter isn't saved.
  Bulk actions only under Proposed, To do, Active and Finished: All, Paused and Archived have
  no checkboxes or bar (no bulk Resume, Unarchive or Delete yet). Finishing is in the task panel and a canvas task node's menu (not the palette), and done
  tasks are labelled "(done)" in the sidebar rather than collapsed.
- Workspace Claude: its `CLAUDE.md` and `--add-dir`s are as the repos were when it started; a
  repo added later shows up on its next start or resume. Closing a workspace leaves its `~/.plex/workspaces/<id>/` folder behind.
- A repo removed from a config keeps its saved panels when the workspace is opened (only
  folders that are gone are pruned); "Reload config" closes them.
- Writing a config's repos back (repo added / removed in the app) rewrites the whole file as
  serde prints it: the user's formatting and key order aren't kept. A renamed workspace isn't
  written back (there's no rename in the app yet; BACKLOG idea).
- "Save as config…" writes terminal / Claude panels in a worktree outside the repos as panels
  of the first repo, writes only the shown tab's panels, and doesn't write the layout
  (columns) or the tabs; the workspace itself keeps both,
  as its state is saved with the config. Its running agents keep reporting to the session's
  `agents/` folder until restarted.
- Opening the same config twice at once (two "Open config…" before the first finishes): the
  second says it's open in another Plex.
- Test `sent_path_is_relative_to_the_terminal_folder` (tests/file_view.rs) fails when the
  checkout's path is long (e.g. a `.claude/worktrees/agent-…` worktree): the sent absolute path
  wraps in the test terminal, so the one-line `screen_text` search misses it.
- Claude panels: after widening (or narrowing) a panel, Claude Code's classic (inline) renderer
  leaves its earlier output at the old width in scrollback above the redraw: on SIGWINCH it only
  erases and repaints the visible rows (`ESC[H` + `ESC[2K` per row), never `ESC[2J`/`ESC[3J`
  (seen with 2.1.308). Claude Code's own behavior, the same in any terminal; its fullscreen
  renderer (`/tui fullscreen`, or `CLAUDE_CODE_NO_FLICKER=1`) repaints cleanly. Claude Code
  turns fullscreen off by itself after launches that die before they're healthy
  (`fullscreenAutoDisabled` in `~/.claude.json`, per version). Plex could set
  `CLAUDE_CODE_NO_FLICKER=1` for agent panels, but that overrides the user's renderer choice.
- `sent_path_is_relative_to_the_terminal_folder` (tests/file_view.rs) fails when the checkout's
  path is long (e.g. a Claude worktree under `.claude/worktrees/`): the absolute path wraps on
  the test terminal's screen, so the needle isn't found on one line.
- Double-clicking a file path in a terminal (to select it) opens the preview on the first click;
  the second still selects the word. Opening only after the double-click interval would avoid
  it, at the cost of a delay on every link click.
- Whether a Claude session can be resumed is checked by looking for `<id>.jsonl` under
  `~/.claude/projects/*/` (or `$CLAUDE_CONFIG_DIR`), Claude Code's own storage layout. If that
  changes, panels start new sessions instead of resuming (`--session-id` on a saved id may fail).
- Saved state: a debounced save still writing when the quit save runs could finish last and
  leave the slightly older state. Unlikely (both write within ms), but possible.
- `open_agent` with a command other than Claude is restored as a plain terminal.
- Review comments are per workspace: two workspaces on the same repo don't share comments. Move
  `Workspace::reviews` up to `Workspaces` if they should.
- The panel caps (`MAX_PANELS_PER_KIND`, `MAX_TERMINALS`) are per workspace, so all workspaces together can run more
  terminals; only the shown workspace renders, so this shouldn't bring back the freeze.
- Diff watcher also fires on ignored dirs (e.g. `target/` during builds), refreshing up to every
  ~2s while they churn. Filter ignored paths if it costs noticeable CPU.
- SVG icon rendering isn't covered by tests (gpui doesn't expose its rasterizer); check visually.
- Diff copy-path: paths git quotes (containing `"`, `\`, tabs or newlines) aren't unquoted and
  get no copy button.
- Diff filter rescans (and lowercases) every line on each keystroke; fine for normal diffs,
  may lag on huge ones. Precompute lowercase text or debounce if it shows up.
- Diff panel needs `git` on PATH; without it the panel shows the spawn error.
- During a panel drag, the drop highlight stays on the last hovered panel when the pointer leaves
  all panels (e.g. over the title bar); dropping there does nothing, which is correct.
- New terminal title numbers keep increasing after closing panels (Terminal 3 even if only one is open).
- gpui 0.2.2 pulls deps (`block`, `proc-macro-error2`) flagged by rustc future-incompat warnings.
- Quitting the app relies on the OS hanging up each terminal's PTY: a shell still starting at
  that moment (the first few ms, `login` ignores the hangup) can outlive the app. Closing a
  panel is handled (`terminal::hang_up`), quitting doesn't wait for it.
- Terminal rows are laid out as text, not per cell: wide (CJK/emoji) chars or glyphs from
  fallback fonts can misalign columns.
- Every panel redraws whenever any panel changes, e.g. idle terminals and the diff while one
  terminal prints (paced to ≤60/s since 2026-12-09, which removed the freeze). Panels are capped
  at 4 per kind (`MAX_PANELS_PER_KIND`), terminals at 20 (`MAX_TERMINALS`), because of it. gpui's view caching (`AnyView::cached`)
  would redraw only the changed panel, but tried in 0.2.2 it left stale pixels: the diff's
  selection buttons (a `deferred` popup) stayed after the selection was gone or reappeared.
  Other options: a custom terminal grid element instead of a div per row (taffy layout is a
  good part of a frame), cheaper per-cell work in `build_rows`.
- Diff horizontal scroll width assumes one column per char: wide (CJK/emoji) chars can make the
  longest line slightly wider than the scrollable area.
- IME composition (e.g. dead keys, CJK input) isn't supported in the terminal.
- Typing into an inline diff comment whose rows are scrolled out of view does nothing: the
  input only takes text while one of its rows is drawn.
- Test `task_view_shows_what_agents_are_doing` (tests/task.rs) is flaky under the full suite's
  load: its `task-agent-summary-0` absence check reads `debug_bounds`, which gpui never clears,
  so a summary drawn for a frame before the agent's working status arrives fails it; check
  app state instead.
- Test `restores_saved_workspaces` (tests/workspaces.rs) failed once under the full suite (the
  restored diff and review panels had different `Review` entities) and passes alone; likely a
  race in resolving the restored panels' repo roots.
