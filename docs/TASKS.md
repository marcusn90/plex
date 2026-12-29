# Tasks, workspace Claude and config setup

Status: **approved; phases 1 and 2 implemented** (2026-12-12). Line numbers are as of 2026-12-12,
before phase 1.

Phase 1 as built: the workspace Claude runs in a folder Plex owns under `~/.plex`, with every
repo added; repos stay wherever they are, and there's no other "workspace folder". (First built
in the repos' common folder, where Claude would reach every other folder under it too, e.g.
all of `~/projects`; then briefly with a user-set workspace folder for terminals, dropped as the
Plex folder already holds what a workspace needs.) W3 moved to phase 2, where restoring task
panels and starting agents need the new panels' ids (phase 1 adds no panel kind).

Phase 2 as built: New task has no shortcut (⌘⇧N is New workspace); it's in the sidebar's
Workspace group, the workspace menu and the palette. The task folder is
`~/.plex/workspaces/<workspace id>/tasks/<task id>/`; its `CLAUDE.md` (task, links, files,
repos) is rewritten at every start of the lead, whose first message only points at it (a
multi-line summary can't go through the shell as one word). No `state` / `lead` fields yet:
a task's panels are the ones in its folder (its panel, its lead), and "Lead" starts a new
session when no lead is open. The saved task panel is `{ "kind": "task", "task": <id> }`, as
`id` is the panel's own. State `VERSION` 6. The subagent "task" is now `subagent_task.rs` /
`SubagentTask` / `Worktree.subagent`.

Phase 6 as built: "Finish task…" shows its confirm inline in the task panel (not a popup):
each agent's worktree with what removing it loses (`git::worktree_loss`, uncommitted changes
and commits on no other branch) and "Also delete their branches" (off by default). Finishing
closes the agents' panels first (stopping their Claude), then the lead, task diff and review
panels, removes the worktrees in the background (looked up with `git worktree list`, not the
sidebar's cached list, which may lag behind new ones), and marks the task `done`; the task
panel stays, showing it's done with "Delete task…", which asks (system alert, via the new
`confirm` helper of refactor S5) and deletes the task and its folder. Done tasks are
labelled "(done)" in the sidebar.

Phase 5 as built: the task review has stacked sections like the task diff, each the
worktree's own `ReviewView` (so `ReviewView` didn't change). Its header has "Send to agents"
(each section's review pasted into its worktree's agent) and "Send to lead" (all of them in
one message, each under the agent's name, repo, branch and worktree). With W5 done, a view's
sends can target a folder: everything sent from a task diff or review section (lines,
comments, a review) goes to the agent in that worktree, never to whichever terminal had focus.
Opened with "Review" in the task panel.

Phase 4 as built (decided with the user): not one list with sections, but **stacked
sections**. The Task diff panel (`src/task_diff_view.rs`) has a collapsible heading per agent
(repo · branch, +/- counts) over that worktree's own `DiffView` in branch mode; open sections
share the height and each scrolls and filters on its own. Being the same view, comments go to
the worktree's `Review`, and expanding, sending and "Code review" work as in the worktree's own
diff. So `DiffView` didn't change, and D1 wasn't needed (it stays in REFACTORING for hunk
actions). Opened from the task panel's "Diff" (under its agents); listed with the task in the
sidebar; saved as `{ "kind": "task_diff", "task": <id> }`; new agents get a section.

Phase 3 as built: plan cards show the repo the lead chose but can't change it (discard and ask
the lead instead), and can't add agents. Agents get their instructions from a brief file
(`agents/<name>.md` in the task folder) their first message points to, as a multi-line prompt
can't go through the shell; the system prompt isn't changed. The brief (`task::CHECK_STYLE`)
says to run only the tests for the changed code plus the linter while working, and the repo's
full check once at the end, on the final commit, saying in the summary that it passed and on
which commit; the lead's `CLAUDE.md` (`LEAD_CHECK`) and its "agents finished" note say not to
run it again for an agent that reported it green on its last commit, only when combining agents'
work or when an agent didn't report it (several agents and leads re-running it kept every core
busy). Branch names carry the task id (`PROJ-1/api`), which the sidebar and panel headers
already show, so there are no separate chips or task colors yet. The lead is told when agents
start, stop (panel closed, Claude quit), come back, and when they finish (see "Telling the lead"
below). Not done yet: "Add to task…" for existing worktrees, W5.

Telling the lead (was open question 2: notes as they happen, or only `task_status`?): both.
When a task agent finishes its turn (its `Stop` / `StopFailure` hook; the idle notification
after an interrupt doesn't count) or writes its summary, Plex queues a line for the lead, waits
2s for more, then types one note into the lead's terminal: `Plex: agents of this task
finished:` with a line per agent (repo, branch, what it did), asking it to check their work
(their summaries are in `task_status`), then update the task summary (`write_summary`) if they're
done, or tell the user what's left. Only while the lead is idle (its last hook said done), so it isn't interrupted; otherwise the
note waits until it is. Nothing is queued while the task is paused; a finished or deleted
task's notes are dropped. Queued notes live in memory only.

Auto mode (task t-1773, as built): **Run** (rocket icon, next to Start on a to-do task's panel
and its Tasks-list row) or **Create and run** in New task's form starts the task with
`Task.auto` set (saved). Its lead's `CLAUDE.md` says the plan it proposes starts without the
user's review, so it proposes once the repos and agents are clear and asks the user
(AskUserQuestion, or in its terminal) when the task is unclear; its agents' briefs say to ask
with AskUserQuestion rather than guess. A plan arriving for an auto task (not paused or done)
starts its agents at once, through the same `start_agents` as "Start agents" (which no longer
needs the task panel: errors are kept on the task, `Task.start_error`, not saved, and shown on
its panel, or in the status bar while none is open). A plan failing the checks (unknown repo,
bad name, empty prompt) stays for review, and the lead is told what's wrong so it can propose
again; the note about started agents says Plex started them automatically. Start keeps the
review flow. "In the background": the lead's and its agents' panels open without focus and
hidden (`Workspace::open_hidden`, consumed by `open_claude`), or, when the task has a tab, in
that tab without switching to it; they're listed under the task in the sidebar and on its
panel, and open from there. **Needs you**: AskUserQuestion fires `PreToolUse` (tool
`AskUserQuestion`), then `PermissionRequest` and a `permission_prompt` notification (Claude
Code 2.1.308, auto permission mode); Plex hooks `PreToolUse` (for every tool, see "Live line"
below) and counts that tool as needing the user whatever the permission mode (status
`NeedsPermission`, shown as "Needs you"). An auto task whose lead ended its turn with no plan and no agents is "Needs
you" too, and a task's tab dot shows its task's "Needs you".

Follow-up plans (task t-85f0, as built): after its agents finished, the user asks the lead for
more changes. A plan agent named as one the task already has (`task.agents`) continues that
agent instead of failing as a duplicate: its prompt goes into a follow-up brief
(`task::follow_up_brief`: `brief`, its part headed as follow-up changes in the same worktree and
branch) at `agents/<name>/follow-up-<n>.md` (the next free number; the first brief stays), and
`Read <brief> and do the work it describes.` is typed into its Claude when open, else its
Claude is reopened as when clicked (`open_task_claude`: its saved session resumed, else a new
one), sent that instead of the comeback note; an auto task's in the background. No new
worktree or entry in `task.agents`. A plan can mix new and continuing agents; the lead's note
lists the follow-ups ("continues with follow-up changes"), and the plan card marks them
"continues". Checks: a name twice in one plan; a continuing agent named with another repo
("Agent X already works in repo Y; pick another name for an agent in Z."); its worktree gone
(the task was finished) fails that agent. The lead learns this from `propose_plan`'s
description and its `CLAUDE.md`.

Since then the lead sends follow-ups itself, unreviewed: they showed as a plan card ("Plan
proposed by the lead", "Start Dev agents") that didn't say it was a message to a running agent,
and stayed even after the user told the lead to drop it. `message_agent { agent, message }`
writes `messages/<time>-<uuid>.json`; Plex takes them in order and sends each through the same
follow-up path (`start_agents` with `message`: brief, typed or reopened; the plan under review
is left alone) and tells the lead "your message is sent" (or why not). The agent keeps it as
`last_message`, shown under its row on the task's page ("Lead asked: …", all of it on hover).
`propose_plan` now refuses a started agent's name, pointing to `message_agent`; the user can
still edit a plan's name into one, which continues it as above. `withdraw_plan` hands Plex an
empty plan, which drops the one shown.

## Dependencies and chains

As built (task t-98cf: dependencies and chains, then stacked PRs across tasks below). A task
can depend on other tasks of its workspace (`Task.depends_on`, their ids):
it builds on their work.

- **Done**: a dependency is done once its lead called `notify_user` with kind "done"
  (`Task.lead_done`, saved) or the task is finished. `lead_done` is cleared when work starts
  again: a new plan from its lead, or its lead messaging an agent (`message_agent`); those are
  the only ways a lead puts agents to work, so a lead answering in its terminal doesn't count.
- **Picking**: New task's form and the edit form have a "Depends on" row: chips of the tasks
  picked (remove) and "Add" with a list of the workspace's unfinished tasks not waiting on this
  one. Checked when saved (`task::check_depends_on`: each a task of the workspace, not itself,
  no cycle). The workspace Claude's `propose_task` takes `depends_on` too, so it proposes a
  chain (the first with an id, then the next depending on it): ids that aren't in the
  `tasks.json` Plex keeps in the workspace's own folder (id, title, summary, stage, state,
  dependencies, for it to read), or proposed before and not read by Plex yet, are dropped and the tool's reply
  says so; Plex checks again when it adds the task. Its `propose_tasks` proposes a whole chain
  in one call (see "Workspace Claude's task tools"). Deleting a task takes it off the others'.
- **Blocked**: a to-do task with a dependency not done is `TaskState::Blocked` (listed under the
  Tasks panel's "To do" chip). Start / Run on it ask first (system alert, "Start anyway"). The
  task panel lists its dependencies ("Depends on") and the tasks depending on it ("Needed by")
  as rows (id · title, state) opening that task. The Tasks panel's rows and the sidebar's task
  headings show a link icon when a task has dependencies (its tooltip, or the heading's, lists
  them).
- **Branches**: a new agent in a repo where a dependency's agent worked starts its worktree from
  that agent's branch (`git::add_worktree_from`, `git worktree add -b <branch> <path> <start>`),
  not the main branch: the first dependency in `depends_on` order with an agent there; when
  others have one too, the brief names them, to merge what it needs. Its brief says which branch
  it starts from (`task::base_note`). A branch gone by then (deleted when its task finished)
  falls back to the main branch. The lead's `CLAUDE.md` has a "Builds on" section: each
  dependency's id, title, state, work summary and its agents' repo / branch / worktree.
- **Run chain** (a blocked task's panel and Tasks-panel row, and the palette): every task of the
  chain (the task and what it depends on, directly or not) that isn't done or started is queued
  (`Task.chained`, saved; proposed ones are accepted), and the ones whose dependencies are all
  done run now in auto mode (`run_task`). When a lead says done (or a task is finished), the
  queued tasks that just became unblocked run, in the background as auto mode does. A task that
  needs the user or is paused holds up its dependents. "Stop chain" on a queued task unqueues it
  and the tasks depending on it.
- **Add to chain…** (a to-do / blocked task not queued: its Task panel's "⋮" menu, the canvas
  task node's menu and More… port; `TaskAction::AddToChain`): a picker in its Task panel (from
  the canvas the panel opens with it, as Edit does) lists the tasks it can run after
  (`task::chain_targets`: unfinished, unarchived, not depended on yet, no cycle; chains' last
  tasks, those no other unfinished task depends on, first), with their state. The one picked is
  added to its `depends_on` (`Workspace::add_to_chain`, checked by `check_depends_on`, a refusal
  in the status bar). When that task is started or queued (`task::waits_on_running`), the task
  is queued (`task::joins_chain`, `queue_if_joining`) and runs by itself once it's done; its
  agents start from that task's branch as any dependent's. When it's to do and not queued, the
  task only waits on it, and the status bar says Run chain on it runs them in order.
- **Edits join the queue**: editing "Depends on" (the Task panel's Edit, the workspace Claude's
  `update_task`, both `change_task`) of a to-do task onto a started or queued task queues it,
  by the same rule. It then waits on all its dependencies, the ones not running too. A proposed
  task is never queued this way: it waits to be accepted (`update_task`'s reply says so), and
  always reads Proposed and offers Accept / Discard, whatever it depends on.
- **Queued, shown**: the Task panel's state line and the canvas task node read "To do · queued:
  runs after <ids>" (its dependencies not done: `task::queued_note`); the canvas gives a queued
  task no next-step ports.

### Stacked PRs across tasks

When task B depends on task A and B's agent in repo R started from A's agent's branch there, B's
PR merges into A's, and the tasks' PRs in R form one GitHub stack (docs/GITHUB.md, "Stacked
PRs"), A's at the bottom.

- **Start point**: the agent saves where its branch started (`TaskAgent::base`: A's id and
  branch; `None` from the main branch, as for agents made before). Its brief says its PR is
  stacked on A's; the lead's "Builds on" says such PRs merge into the dependency's branch and
  Plex links them as a stack.
- **Changes counted and shown since A's branch**: B's branch changes, everywhere Plex shows
  them (the sidebar, Task and Chain panels' counts, the task diff and B's Diff panel's branch
  mode, the walkthrough's uncovered changes and the "has changes" check), compare with A's
  branch, as B's PR does, not the main branch: `git::branch_diff` / `branch_counts` take the
  dependency's branch and use its merge-base with `HEAD`: the local branch, else
  `origin/<branch>`, else (quietly) the main worktree's branch as before. They're labelled:
  "vs task A" on the task diff's heading and the Diff panel's "Branch vs task A" toggle, "since
  the branch left task A's branch" in the counts' tooltip; falling back to main, labelled as
  for any worktree. The walkthrough's prompt says so too.
- **The chain** (`task::pr_chain`, pure): from an agent down its `base`s (the dependency's
  agent in the same repo with that branch, then that one's base, …), bottom first, each
  agent's PRs: its stack's built parts once split (`TaskAgent::stack`), else its branch. So
  B's PR, or B's bottom part when split, merges into A's top PR branch: A's branch, or A's top
  part's when A is split. A split of B made then starts its stack on that branch (the split
  panel's `base`).
- **PR panel** (`pr_view::StackedOn`, set by the workspace for an agent with a `base`): a line
  "Stacked on task A's PR" with its badge (looked up by branch), else "… branch X (no PR
  yet)". The create form's "Branch to merge into" defaults to A's branch, so Generate
  describes only B's changes. Create (and Create stacked PRs) first checks that branch is on
  GitHub (`git ls-remote`); if not it says "Task A's branch X isn't on GitHub yet, and this PR
  merges into it: make task A's PR first (or push X), then Create": Plex doesn't push another
  task's branch.
- **Linking**: once B's PRs and A's (open) exist and aren't linked, "Link as stack" runs `gh
  stack link` with the chain's PR URLs bottom first (the chain's looked up by branch; gh's
  stack extension checked first). Create stacked PRs on a split B links the chain too when
  A's PRs are all made, else just B's parts (Link as stack then). Saved as
  `TaskAgent::chain_linked` (and a split B's `Stack::linked`); a chain C → B → A links from C's
  panel, all of it. GitHub has the last word: the stack B's PR is in, as found on GitHub with
  its PR lookup (docs/GITHUB.md, "Stacks found on GitHub"), sets both, so a chain linked on
  the website or with `gh stack` shows as linked (no Link as stack), and one unlinked there
  as unlinked.
- **A's branch moved**: when A's PR branch has commits B's `HEAD` doesn't (`git merge-base
  --is-ancestor`, `git::lacks_commits_of`, looked up with the panel's PRs), the panel says
  "Task A's branch moved" with "Ask agent to merge": B's agent gets follow-up work
  (`task::merge_base_brief`: merge it, resolve conflicts, test, commit; no rebase), through the
  same path as the lead's `message_agent` (its lead is told the user sent it). Plex doesn't
  merge or rebase by itself. A split after B started counts too: B then merges A's top part.
- **A's PR merged**: with B's (bottom) PR still into A's branch (`pr_view::retarget_to`, pure),
  "Retarget" points it at A's base (`gh pr edit --base`; a split B's stack base is saved as
  that too), and "Ask agent to rebase" has B's agent move its own commits onto the base
  (`task::rebase_brief`: `git rebase --onto origin/<base> <A's branch>`), needed after a
  squash merge, where A's commits aren't in the base and B's PR would show them again (Restack
  rebuilds a stack's own parts, not an unsplit branch, so it isn't reused). A linked chain shows
  only that GitHub retargets and rebases it itself: the PR panel's note, the Chain panel's
  "its PR merged: GitHub retargets and rebases this" between the blocks (no Ask agent to
  rebase in its menu), and no "PR merged" warning on the Task panel's agent row.
- **Making and linking in place** (`pr_actions.rs`): the task panel's agent row (at the end of
  its row of icons) and the Chain panel's agent "⋮" offer what its PRs need next, as the PR
  panel would (`pr_actions::offered`): "Create PR" (no PR or a closed one, not split; titled
  after the task, the agent's summary as description, into A's branch when stacked), "Create
  stacked PRs" (split, parts without a PR; also links), "Link as stack" (all made, not linked:
  its own parts, or the chain with A's open PR), and in the Chain panel "Retarget onto X" (A's
  PR merged). Linked means as found on GitHub too: a stack linked there gets no Link as stack,
  nor Retarget once A's PR merged (GitHub retargets it). They run in place in the background (`PrActions`), with the PR panel's code and
  setup checks; a failure shows under the agent's row / line, with its fix (Log in, Install gh
  stack, …) run in a terminal in the worktree, and in the status bar. What they did is saved as
  the PR panel's events are (PRs found, pushed, linked, chain linked, retargeted base), and an
  open PR panel on the worktree looks its PRs up again.
- **Where it shows**: the task panel's agent row and the sidebar's worktree heading show the
  chain's PRs as the stack button (`pr_status::stack_button`, count of PRs made; its popover
  lists them as "Task A", "Task A · Logic", …, top first), opening the PR panel. The agent row
  also says "Task A's branch moved" / "Task A's PR merged" (`chain_view::base_warning`; git in
  the background as its chain or diff counts change), opening the PR panel.
- **Chain panel** (`chain_view.rs`, `PanelType::Chain`): the whole chain a task is in as one
  waterfall. The chain is every task linked to it through dependencies either way, directly or
  not (the connected part of the `depends_on` graph, `task::linked_chain`: its dependencies and
  dependents, theirs, and tasks sharing a dependency), ordered so a dependency comes before what
  builds on it (ties in the tasks' order). It's drawn top first, as the split view and the stack
  popover draw a stack: the tasks depending on others above, the bottom dependency last. Each
  task is a block: `id · title` and its state as the Task panel says it (a click opens its Task
  panel), then a line per agent: repo · branch, its diff counts (`DiffCounts`), its PR badge
  (a split agent's parts' badges instead), and while it works its live line or "Needs you" with
  the answers (the Task panel's `task_view::render_live`). The rest is in the line's "⋮": its
  Claude, terminal, diff, review, files, PR panel, Split into stacked PRs, and for a stacked
  agent "Ask agent to merge" (its base moved) / "to rebase" (its base's PR merged) sent as the
  PR panel sends them, and the PR actions run in place: Create PR / Create stacked PRs / Link
  as stack, "Retarget onto X" (`pr_view::retarget_to`; see "Making and linking in place").
  Between a block and the one below: each agent's line on
  what it's stacked on (task, branch, that PR's badge, linked) with the moved / merged warning;
  a task without stacked agents says what it builds on. Opened from any task of the chain (the
  Task panel's "View chain" in its title row (link icon, next to Open in tab; only for a task
  with dependencies or dependents), the Tasks panel's and sidebar's link icon,
  the palette's "Chain: …"), it's one panel: one showing a chain with that task is focused
  instead. It's a workspace-level panel, saved with the task it was opened for
  (`PanelKind::Chain`); follows dependencies added or removed; when that task is deleted it
  shows the chain of another task it showed, and says so when none is left. Refreshed with the
  Task panels (`refresh_task_views`), the PR statuses and diff counts; nothing blocks in render.
- **Merging main up the chain**: when the chain's bottom branch is behind `origin/<base>`, the
  agent rows (Task panel), agent lines (Chain panel), PR panel and sidebar say "Behind main"
  with "Update from main": after a confirm, Plex merges `origin/main` into the bottom
  branch, then each branch into the one above, pushing each (no rebase, no force-push); a
  conflict goes to that branch's agent (`task::merge_up_brief`) and the chain goes on once it
  merged; a split agent's parts are rebuilt from its merged branch. Details in docs/GITHUB.md,
  "Updating a stack from its base".
- **Safety**: gh / git args are separate arguments; branch names from saved state are checked
  with `git check-ref-format` (`git::check_branch`) before they're used.

Trust (as built): Claude Code keeps "Do you trust this folder?" answers in `~/.claude.json`
(`$CLAUDE_CONFIG_DIR/.claude.json` when set) as `projects["<dir>"].hasTrustDialogAccepted`,
and a trusted folder covers its subfolders (checked in 2.1.308: no dialog in a subfolder of a
trusted folder, the dialog in a sibling). So before Claude starts in the workspace's own folder
(`~/.plex/workspaces/<id>`: the workspace Claude, the tasks' leads), its shell first runs
`plex --trust-folder <that folder>` (`claude_trust.rs`), which sets that one key and writes the
file back atomically (keys keep their order: serde_json's `preserve_order` is on through a
dependency); a missing or unparsable file is left alone (the dialog shows, with a note
on stderr). Run in the agent's shell, it waits for nothing on the UI thread, comes before
Claude by construction, and finds the config as Claude does (a `CLAUDE_CONFIG_DIR` from the
user's shell profile, which a GUI app doesn't see). Repos and agents' worktrees are never
marked: those are covered by the user's own trust of the repo.

After phase 2: tasks save their lead's session (`Task.lead`); "Lead" resumes it when no lead is
open. A lead or agent coming back (after a Plex restart, or its panel reopened) while its task
is active is resumed with a message to go on (or, without a saved session, started anew with
its first message: the lead's, or the agent's brief); a restarted lead also hears which of its
agents came back. Paused and finished tasks' Claudes come back without one (Resume nudges
them). Plex shows the status of the Claude Code subagents an agent (e.g. the lead) spawns, from
their hooks: listed under the agent in the sidebar, and on their worktrees.

Three parts:

1. **Workspace Claude**: a Claude for the whole workspace, given every repo (and only them)
   and told about them, so it works with the bigger picture.
2. **Tasks**: a workspace-level unit of work. New Task takes a summary and resources (links,
   dropped files); a **task lead** Claude works out which repos are involved and proposes
   agents. Once you approve, Plex creates their worktrees and starts them. The task's agents
   and worktrees carry its id as a label, and the task has its own diff and code review across
   their changes.
3. **Setup mode**: a config names its repos' clone URLs and the folder they go in, so someone
   given the config runs `plex todo.plex.json` and gets the repos cloned.

Decided with the user:

- No workspace-level diff, review or file preview: those belong to a task (part 2).
- Workspace Claude runs in a folder Plex owns, with `--add-dir` for every repo, so it reaches
  exactly the workspace's repos (changed after phase 1 was first built in the common folder).
- Each task has its own lead Claude, in its task folder (also Plex's); a general workspace
  Claude exists besides.
- The lead **proposes** a plan through a tool Plex gives it; Plex shows it, you edit and
  approve, and Plex (not Claude) creates the worktrees and starts the agents.
- A task can have any number of agents per repo, each in its own worktree and branch.
- Dropped files are copied into the task's folder; links are passed to Claude as text.
- Setup format: `root` plus repo entries that can carry a `clone` URL.
- Plan first; build phase by phase after approval.

## Today

- A workspace is a name + repos (`Workspace::repos`, src/workspace.rs:491). Each panel has a
  `dir`; the sidebar files it under the repo and worktree that `dir` is in, and panels outside
  every repo are listed first (`render_sidebar_panels`, src/workspaces.rs:1398).
- `git::add_worktree` (src/git.rs:239) makes a branch and a worktree at
  `<main worktree>/.claude/worktrees/<branch>`; the sidebar's "New worktree" box uses it
  (src/workspace/worktree_menu.rs).
- Claude starts via `open_claude` (src/workspace.rs:852) as a command run by the login shell
  (`agent_shell`, `claude_command`, src/workspace.rs:2426-2439), already with
  `--append-system-prompt`, and resumes only from the folder it started in. Hooks reach the app
  through a status file (`plex --hook`, src/agent_hook.rs).
- Diff (src/diff_view.rs:73) and review panels show one folder. Comments live in one `Review`
  entity per folder (`Workspace::reviews`, src/workspace.rs:180), shared by that folder's diff
  and review panels.
- **Name clash** (resolved in phase 2): "task" meant what a Claude Code *subagent* was asked to
  do; renamed to "subagent task" in code (`subagent_task.rs`, `Worktree.subagent`).

## Part 1: workspace Claude

A workspace lives in Plex's folder (`~/.plex/workspaces/<workspace id>/`), with whatever it
needs (its Claude's folder, later task folders); its repos stay wherever they are. There's no
other folder standing for the workspace. `Workspace::root()` stays as is (first repo, else home).

### Workspace Claude

- Runs in `~/.plex/workspaces/<workspace id>/claude/` (`Workspace::claude_dir`), a folder Plex
  makes and that holds only a `CLAUDE.md` Plex writes: the workspace's name and each repo with
  its path and branch. Rewritten at every start and resume, so it follows the repos.
- Every repo is passed with `--add-dir`, so the repos are exactly what it reaches without
  asking. `CLAUDE_CODE_ADDITIONAL_DIRECTORIES_CLAUDE_MD=1` makes Claude Code also load each
  repo's own `CLAUDE.md` (it doesn't for added folders by default; checked in Claude Code
  2.1.308).
- Its system prompt asks for absolute file paths (they're clickable; relative ones would be
  relative to its own folder).
- The user-wide `~/.claude/CLAUDE.md` is read too, as everywhere.
- The workspace id (`WorkspaceState.id`, a uuid) is given on creation and saved, so the folder
  and its Claude sessions (Claude Code keeps them per folder) stay the same across launches and
  "Save as config…".
- Saved as today (`PanelKind::Claude { dir: Some(claude_dir), session }`). A Claude panel in
  `claude_dir` is the workspace Claude; nothing new to save.
- The sidebar's group for panels outside every repo becomes the **workspace group**, listed
  first in a workspace with repos: the **Workspace Agent** (the workspace Claude's panel, always
  listed: a row starting it again while it doesn't run), its other panels, then a "Tasks"
  heading (on the repos' level) over each task and "New task…". The agent can't be closed:
  ⌘W hides it, and when its Claude quits the panel goes instead of leaving a shell. New panels
  opened while it's focused go to the first repo, as before.
- Repos' own `.claude/settings.json` (permissions, hooks) presumably don't apply to it, as it
  doesn't start in them (not checked); Plex could write settings into its folder if needed.

### Workspace Claude's task tools: chains, review, accept, start

The workspace Claude turns big work into a chain of tasks and walks the user through it. Its
`CLAUDE.md` gives the flow: propose the chain (`propose_tasks`), then ask whether to review the
tasks first, accept them all or discard them (on review: change them with `update_task`, not
new proposals); once accepted, ask whether to run the whole chain now (`run_chain` on its last
task), else name the tasks by id and say which is last (its Task panel has View chain). It
never accepts, discards or starts tasks unless the user said so in the conversation; the tools
are allowed without asking (`WORKSPACE_TOOLS`), so that rule is the agent's.

| Tool | Input | What Plex does |
|---|---|---|
| `propose_task` | `summary`, `links`, `id`, `depends_on` | One task, as before: `proposals/*.json`, no reply. |
| `propose_tasks` | `tasks: [...]` of those | Checked first by the server (summaries, ids, no id twice; each `depends_on` a task earlier in the list or in `tasks.json`). Added whole and in order; a taken id gets another and the dependents later in the list follow it. |
| `update_task` | `id`, any of `title`, `summary`, `links`, `depends_on` | As the Task panel's Edit (`Workspace::change_task`, shared): refused once started; unknown dependencies and cycles refused. A to-do task now waiting on a started / queued one is queued, and the reply says so; a proposed one's says it isn't. |
| `accept_tasks` / `discard_tasks` | `ids` | Proposed ones only, through `do_tasks` as the Tasks panel's bulk actions; Accept on one accepted already answers "already accepted" (`tasks.json` says Blocked for one waiting on dependencies, which made the agent ask again). |
| `start_tasks` | `ids`, `run` | Start / Run as the Task panel's buttons; a blocked task is refused ("use run_chain") instead of the "Start anyway" confirm. |
| `run_chain` | `id` (the last task) | Run chain (`TaskAction::RunChain`); a task with nothing left to wait for is just run. |
| `open_task` | `id`, `chain` | Its Task panel (its node in canvas mode), or with `chain` View chain (`open_chain`). |

Each tool but `propose_task` writes a request (`task_mcp::Request`, an `action` field) into
`requests/<name>.json` in the workspace's own folder, whole then renamed. `watch_proposals` takes
it (`take_requests`), applies it by the Task panel's rules (`TaskAction::of`; `workspace/requests.rs`)
and writes `replies/<name>.json`: per task its final id, what was done or why it was refused.
The tool waits up to 10 s for it (`REPLY_TIMEOUT`) and returns it as a line per task; on time
out it takes its request back, so nothing is done later by surprise, and says Plex didn't
answer. `tasks.json` lists each task's summary and stage too, so the agent sees what it updates.

## Part 2: Tasks

### What a task is

| Field | Meaning |
|---|---|
| `id` | Given by the user (`PROJ-123`) or generated (`t-k3f9`). 1-40 of `A-Z a-z 0-9 . _ -`, not starting with `.` or `-`, unique in the workspace. It's used in branch names, so it must also pass `git check-ref-format`. |
| `title` | Short name; the first line of the summary unless given. |
| `summary` | What you want done, as typed in New Task. |
| `links` | URLs as typed (Jira, Figma, docs). Plex doesn't fetch them; Claude does, with whatever tools / MCP servers the user has. |
| `files` | Names of files copied into the task folder. |
| `lead` | The lead Claude's session id (resumed with the task). |
| `agents` | Per agent: `name`, repo, branch, worktree path, Claude session, and the prompt it started with. |
| `plan` | The plan the lead proposed last, while it waits for approval. |
| `state` | `planning` → `running` → `done`. |

Saved in `WorkspaceState.tasks` (state `VERSION` bump), so a config workspace keeps its tasks
in `ws-<id>/state.json`. Tasks aren't part of a config: they're local work, not shared setup.

The **task folder** holds its copied files and the files Plex and the lead exchange:
`~/.plex/workspaces/<workspace id>/tasks/<task-id>/`, next to the workspace Claude's folder.

### The task panel

One new panel kind, `PanelType::Task`, shows one task. What it shows depends on the state:

1. **New task** (⌘⇧N, "New task" in the workspace group and palette): a form with id (optional),
   summary (multi-line text box), links (one per line) and a drop zone for files (gpui
   `on_drop::<ExternalPaths>`, plus a "Add files…" picker). "Start" creates the task, copies the
   files in the background and starts the lead.
2. **Planning**: the task's summary and resources, and once the lead proposes one, **the
   plan**: a card per agent with repo (picker), name, branch (`<task-id>/<name>`, editable) and
   prompt (editable), plus add / remove agent. "Start agents" makes the worktrees and starts the
   agents; "Ask lead to revise" sends your note to the lead's terminal.
3. **Running**: each agent with its repo, branch, status dot (from hooks, as today) and a
   button to focus it; "Task diff", "Task review", "Finish task".

As built: the form also has an optional **title** (the summary's first line when empty). Until
it's started (proposed or to do), a task's title, summary and links can be **edited** (the
pencil next to its state: the form again, Save / Cancel); after, the lead and agents work from
what it was. Each agent's **summary of its changes** shows under its row, the lead's summary
of the whole task above the plan (`write_summary`, below). "Delete task…" is red.

**Live line** (as built): while the lead or an agent works, a single line under its row (the
lead's in a "Lead" section) says what it's doing right now, so its Claude panel needn't be open;
when it's done, its summary shows there instead. Two sources:
- Its hooks (baseline, automatic): `PreToolUse` runs for every tool and stores a short
  `activity` in the status file from the tool's name and input ("Editing src/x.rs", "Running:
  <Bash description>", "Subagent: <description>", "Asking: <question>", …; paths relative to
  where Claude runs; one line, at most 100 chars, as the input is untrusted). Later events of
  the turn keep it; `UserPromptSubmit`, `Stop` and session starts / ends clear it. A subagent's
  tools show with its type ("Explore: Reading x"). Costs one more `plex --hook` run per tool
  call (~6ms in a release build).
- Its progress note (override): `report_progress` (one sentence, at milestones; the brief and
  the lead's CLAUDE.md ask for it) writes `progress/lead.json` or `progress/agent-<name>.json`
  with the time. It's shown instead of the hook activity while it's fresh (under 3 minutes) and
  was written in the current working stretch (since Plex saw it go from idle to busy), so an
  old note doesn't outlive its turn.

Waiting for a permission or an answer, the row says **Needs you** (in the "needs permission"
color) with a button to its Claude, next to the hook activity (e.g. the question asked).

Restored like other panels: `PanelKind::Task { id }`.

**Task tab** ("Open in tab": the tab icon in the task panel's header, on the task's sidebar
row on hover, and "Open in tab: <task>" in the palette): moves every panel of the task — its
panel, its lead, its agents' panels (anything in their worktrees), task diff and review,
hidden ones too — into a workspace tab named after the task (its title, else its id), made
the first time and reused after, and shows it; opens the task panel there if it wasn't open.
Panels of other tasks or of no task stay where they are. The tab remembers its task
(`TabState.task`, saved), and from then on the task's new panels open in it (and switch to
it): agents started from the plan, the lead, task diff / review, a hidden panel of the task
shown again. Which task a panel belongs to is decided by its folder (`task_owning`: the
task's folder or inside an agent's worktree). Finishing or deleting the task asks whether to
close its tab ("Close tab" / "Keep tab"); a kept tab is no longer linked. Like every tab, it
has a status dot for its agents (see CLAUDE.md, workspace tabs).

### The lead

Started in its task folder, like the workspace Claude in its own (`--add-dir` for every repo,
their `CLAUDE.md` files loaded), so it reaches the repos and the task's resources only, with:

- An appended system prompt saying it leads task `<id>`: read the resources, look at the repos,
  decide which repos and how many agents are needed, and call `propose_plan`. It doesn't edit
  code itself.
- The first message: the summary, the links, and the copied files' paths.
- Plex's MCP server (below), allowed without asking (`--allowedTools mcp__plex__propose_plan`,
  `mcp__plex__task_status`).

It stays with the task: you can ask it to add an agent later (it proposes again; the card shows
only the new agents), or to check on the others.

### `plex --mcp`: the tools Plex gives Claude

A small MCP server over stdio, run by Claude Code as `plex --mcp` (like `plex --hook`), given to
the lead with `--mcp-config` as a JSON string. JSON-RPC 2.0 by hand with `serde_json` (already
a dependency; three methods: `initialize`, `tools/list`, `tools/call`), so no new crate. It finds
the task through `PLEX_TASK` (the task folder), set on the lead's `claude` process the way
`PLEX_EVENTS` is today.

| Tool | Input | What it does |
|---|---|---|
| `propose_plan` | `agents: [{ repo, name, prompt }]`, `note` | New agents only (a started agent's name is refused: `message_agent`). Writes `plan.json` into the task folder; the workspace watches it (`notify`, as for agent status files) and shows the plan card. Returns at once ("shown to the user"); it doesn't wait for approval. |
| `withdraw_plan` | — | Writes an empty `plan.json`: Plex drops the plan it shows. |
| `message_agent` | `agent`, `message` | A started agent's follow-up work, sent right away without review: `messages/*.json`, taken in order. |
| `task_status` | none | Reads `status.json`, which Plex writes into the task folder on every change: each agent's repo, branch, worktree path, status, whether it has changes, and its latest summary (`write_summary`; Plex takes the summary files, so this is where the lead reads them). |
| `propagate_stack` | `from_base` (optional) | Lead only, for a task continuing a stack of PRs: writes `propagate.json`; Plex updates the PRs above right away (each branch merged into the one above, bottom first, pushed; the base first with `from_base`). See "Stacks: propagation and alerts". |
| `report_progress` | `note` | Lead and agents: one sentence on what it's doing now, written with the time to `progress/lead.json` or `progress/agent-<name>.json`; shown as its live line while fresh (see "Live line"). |
| `propose_walkthrough` | `title`, `steps: [{ title, agent or repo, file, lines: [first, last], explanation }]` (`file` / `lines` left out for an overview) | Lead only. Checks each step against `status.json`'s agents (agent, or the one agent in that repo; the file canonicalized and inside the agent's worktree; the lines in the file, at most 20; a step without `file` and `lines` is an overview, kept as is), keeps a hash of the lines, writes `walkthrough.json` with a bad step's error instead (the others still show) and tells the lead which steps failed. See "Walkthroughs". |
| `write_summary` | `summary` | Lead and agents (an agent's server also gets `PLEX_AGENT`, its name, and only this tool and `report_progress`). Writes `summaries/lead.md` or `summaries/agent-<name>.md` into the task folder; Plex takes it into the task (`work_summary`, saved) and shows it on the overview. Writing again replaces it. |

`repo` in a plan must be one of the workspace's repos (by name or path); anything else shows as
an error on its card. The plan is agent output, so nothing in it runs before you press "Start
agents", and it can only say *which* repo, name and prompt, never a command.

When you press "Start agents" (or revise), Plex types a short note into the lead's terminal
(as review sends do today): which agents started, with edits you made, so the lead knows.

### Starting the agents

For each approved agent:

1. `git::add_worktree(repo, "<task-id>/<name>")`, in the background; the worktree lands at
   `<repo>/.claude/worktrees/<task-id>-<name>`.
2. `open_claude` in that worktree with `--add-dir <task folder>`, an appended system prompt
   naming the task and the other agents (repo + branch, so it can coordinate through you or
   the lead), and the agent's prompt as the first message.
3. The agent is saved in the task's `agents`.

A failed worktree (branch exists, folder exists) shows on its card; the others go on.

Existing worktrees can join a task too: "Add to task…" in a worktree's sidebar menu and the
palette (no agent started, the worktree just gets the label and shows up in the task diff /
review).

### Labels

- Sidebar: a task's worktrees show a chip with the task id (full title in its tooltip) on
  their worktree heading. Each task gets a color the way worktrees do today
  (`worktree_color`).
- Panel title bars of a task's agents and terminals show the same chip.
- The workspace group lists the tasks: id + title, a status dot summing up their agents
  (needs-you wins over working), expanding to the lead and the agents; click focuses.
- Palette: tasks are items ("PROJ-123 · Add dark mode"), and a task's agents list the id in
  their detail.

### Task diff

One `DiffView` over the task's worktrees, each a **section**: a heading row (repo · branch,
collapsible, +/- counts), then that worktree's diff in **branch mode** (since its merge-base),
which is what an agent's worktree has done.

- `DiffView` keeps `sections: Vec<Section { dir, review, lines: Range<usize> }>` instead of one
  `repo` + `review`. A normal diff is one section. Loads run per section in the background; the
  watcher watches each.
- Everything keyed by file today (collapsed files, revealed context, `contents`, comments) is
  looked up through the line's section, so the same path in two repos doesn't mix.
- Comments go to the section's `Review` (one per worktree, as today), so they also show in
  that worktree's own diff and review panels. No new comment storage.
- Saved as `PanelKind::TaskDiff { id }`.

Do **D1** (per-file ranges, docs/REFACTORING.md) first: sections need the same "which file /
section is line N in" lookups.

### Task review

`ReviewView` takes a list of `Review` entities instead of one: the task's worktrees, each under
a heading. "Send review" sends each worktree's comments **to that worktree's agent**; "Send to
lead" sends them all to the lead. Saved as `PanelKind::TaskReview { id }`.

### Walkthroughs

A guided tour of a task's changes in the order the code runs (route → handler → query →
mapping → response), not diff order, instead of reading long summaries: first an overview of
the flows in prose, then the few lines that shape each flow (at most 20 per step, routine
changes skipped; `task_mcp::WALKTHROUGH_STYLE`, shared by the tool, the prompt and the lead's
`CLAUDE.md`).

- "Walk me through" on the task panel and the task diff generates it at once: Plex runs
  `claude -p` in the background in the task's folder (`walkthrough_job.rs`; prompt on stdin,
  no session saved, built-in tools limited to Read / Grep / Glob / Bash with only git's
  read-only commands allowed, the agents' worktrees added, Plex's MCP server in the lead's
  scope), which reads each agent's branch diff and calls `propose_walkthrough`. Disabled
  (tooltip says why) until an agent's branch has changes. While it runs, the task panel, task
  diff and Walkthrough panel show "Generating walkthrough…" with a spinner and Stop (kills
  Claude). Claude failing, or exiting without proposing one, is an error in the status bar.
  Runs are in memory only (`Workspace::walkthrough_runs`); starting another stops the last.
- Once a task has a walkthrough, its task panel and task diff offer only "Walkthrough" (opens
  it); the Walkthrough panel's header has Re-generate. The lead still has the tool, for when
  the user asks it in its terminal.
- `walkthrough.json` is taken once (as `plan.json`; also right when the run ends) into the
  task (`walkthrough`, saved with it, with the page shown last, `walkthrough_page`); a new
  one replaces it. The Walkthrough
  panel (`walkthrough_view.rs`, `PanelKind::Walkthrough { task }`) opens in the task's tab, or
  is focused and updated.
- The panel: title, "Step 3 of 6 · Query logic", repo · file:lines · agent (repo first:
  steps go across repos), Re-generate, Prev / Next (←/→),
  a step list (errors and changed steps marked), reload. Each step: its explanation (Markdown)
  over its lines with 3 around them, taken from the worktree's branch diff where it changed
  them (removed lines where they were) and from the file elsewhere, the step's lines marked.
  Diffs and files load in the background. A step whose lines' hash differs now says "code
  changed since". An overview step (no `file` / `lines`) shows only its explanation.
- After the last step, "Not covered by this walkthrough": per agent, the hunks no step's lines
  overlap (a deletion counts when a step is next to it) and files changed without hunks no
  step is in; each opens its file.
- Comments: select lines (click, shift-click, drag) and type one; it goes into the worktree's
  `Review` like the diff's, so the diff, review and task review panels show and send it. Only
  diff lines (changed and their context) take comments for now: unchanged lines outside the
  diff have no anchor in `Comment` (BACKLOG).
- Ask: a box per step sends the lead "Walkthrough step N (title, file:lines): question" with
  the step's code; the lead answers in its terminal.
- A tracked PR or stack (docs/GITHUB.md, "Tracked PRs") gets one too, from its PR panel,
  without a task: the walkthrough's subject (`walkthrough_view::Subject`: a task or a tracked
  row) keys the runs and the panel and says where it's saved (`Tracked::walkthrough` /
  `walkthrough_page`) and where Ask goes (the row's agent, see GITHUB.md). It's generated the
  same way in the row's folder, whose `status.json` lists its PRs as the agents; one prompt
  (`walkthrough_prompt`) takes the branches either way.

### Notifications

The bell at the right of each workspace's title bar lists the last 20 notifications
(`notifications.rs`, app-wide, in memory only) with a dot on it until they're looked at; a
system banner too while Plex isn't the active window. Clicking one switches to its workspace and
focuses the agent's panel, else opens the task. One event is one entry: never while you're
looking at it (the panel focused; for a task, a panel in its folder), and a task's new
notification replaces its earlier unseen one of the same kind (`Notifications::push`).
Task notifications come from real events, not from the task's state changing (a chat with the
lead while a plan waits, or the lead handling Plex's notes about its agents, sends nothing):
- **Needs you**:
  - an agent panel (a task's lead or Dev agent too) asks for permission or a question, saying
    what (`Workspace::notify_agent`, from the hook's activity line: "agent `api` needs you:
    Running: cargo test", "lead needs you: Asking: Which API version?");
  - a task's lead proposes a new or changed plan (`plan.json`, not one equal to the plan
    already waiting): "plan ready to review" with the plan's note, else its agents' names. In
    auto mode the plan starts right away, so there's none;
  - the lead calls `notify_user` with kind `needs_you`: blocked on a decision only the user can
    make, in its own words.
- **Finished**: the lead calls `notify_user` with kind `done` once the task's work is complete
  (its `CLAUDE.md` says when: not after answering the user, not to repeat an agent's prompt);
  an agent panel outside any task finishes its turn. A task's Dev agents never notify
  "finished".

### Finishing a task

"Finish task" (task panel, palette) asks to confirm with what would be lost per worktree
(`git::worktree_loss`, as the worktree removal popup does), then removes the worktrees (branches
kept unless ticked), closes the task's panels, and marks it `done`. Done tasks stay in the list,
collapsed, until deleted ("Delete task" also deletes its task folder).

"Finish chain…" (a task's "⋮" menu in its Task panel or canvas node, the Chain panel's header;
offered while the task is in a chain with a task Finish task… would finish:
`task::chain_finishes`) finishes a chain's tasks at once. Its confirm (`FinishChainView`, a
panel next to the Chain panel, or in canvas mode a node right of the chain's task nodes, laid
out again as a compacted column) lists the chain's tasks dependencies first, each started one's
worktrees with what removing it loses and "Also remove the worktree" (ticked by default), and
"Also delete the branches" for the ones removed; tasks not started or finished already are
listed greyed and left as they are. "Finish N tasks" stops a queued run of the chain, marks
them all done before anything waiting on them runs, and removes only the ticked worktrees
(`Workspace::finish_tasks`, which Finish task… uses with all of a task's worktrees).

### Safety

- Plex never fetches links; agents do, with the user's own tools and permissions.
- Dropped files: regular files only (no symlinks, no folders in the first version), at most
  50 MB each, copied under a sanitized name (no path separators, no leading `.`) into the task
  folder.
- Task ids, agent names and branch names pass `git check-ref-format --branch` and can't start
  with `-`; prompts reach `claude` as one quoted argument (`claude_command` already does this).
- The MCP server only reads / writes files in the task folder from `PLEX_TASK`, and only the
  files named above (`plan.json`, `status.json`, `notice.json`, `summaries/`, `progress/`).

### Task list, Todo and proposed tasks

- A task has a stage (`task::Stage`): **Proposed** (suggested by an agent, waiting for review),
  **Todo** (made, its lead not started) or **Started** (its lead was started once; tasks saved
  before stages existed are Started). Every task made in New task's form (also from a
  selection, ⇧⌘T) is Todo; its panel's Start starts the lead. A proposed task's Accept makes
  it Todo, Discard deletes it.
- The Tasks panel (`PanelType::Tasks`, one per workspace) lists every task: id · title, state
  dot and label, the summary's start; filter chips with counts: All, Proposed, Todo, Active
  (planning, plan ready, working, needs you, waiting: the dot tells which), Paused, Finished,
  Archived. Proposed rows have Accept / Discard, Todo rows Start; clicking a row opens the
  task's panel. Opened from the sidebar's workspace group ("Tasks" row, with the number
  proposed) and the palette. Proposed tasks aren't listed in the sidebar.

### Archived tasks

- A task with nothing running (`task::can_archive`: Finished, Proposed, To do, Blocked; not
  Paused nor an active one) can be archived: the Archive icon on its Tasks panel row, or
  Archive in its Task panel's "⋮" menu (`Workspace::archive_task`). It's saved as
  `Task.archived`, apart from its stage and `done`, so Unarchive (the Archived list's rows,
  the "⋮" menu; `unarchive_task`) brings back the state it had.
- Archived (`TaskState::Archived`, derived from the flag first), it's left out of every
  filter but the Archived chip (All included), the sidebar's Tasks section, the palette's task
  rows and the canvas menu's Tasks ▸ lists but its Archived one; its node (and what hangs from
  it) is taken off the canvas. The Archived list's rows have Unarchive and Delete (asks
  first). `tasks.json` lists it with `"archived": true` and state "Archived" for the
  workspace Claude.
- **Dependents: archiving is refused** while an unfinished task (not done, not archived)
  depends on it, directly or not (`task::unfinished_dependents`): an archived To do task is
  still not done, so they'd wait on a task no list shows. The Archive icon is muted with a
  tooltip naming them, the menu item off; `archive_task` says so in the status bar. In
  chains an archived task counts as its underlying state (an archived finished one is done);
  Run chain doesn't queue it, nor does "Depends on" offer it. Archiving one queued by Run
  chain unqueues it.
- Then the workspace Claude gets `propose_task` (title, summary, links, id), the same MCP
  server with the workspace's folder instead of a task's; Plex adds the task as Proposed. So
  "what next?" over the backlog becomes tasks to review in the Tasks panel.

### New task from Jira

- The Tasks panel's Jira button (or the sidebar's "Import from Jira…" row, or the palette
  action) opens New task's form with a search on top to find a Jira Cloud ticket by key or
  words (the form's own Jira button reopens it); picking one fills the
  form in from it: id = the key, title = its summary,
  summary = its description as Markdown (or the title when it has none), link = its page
  (`https://<site>/browse/<KEY>`, the site read from the ticket's `self` URL, so no settings).
- Plex stores and handles no Jira credentials: it runs Atlassian's CLI, `acli`, which the user
  installs (`brew tap atlassian/homebrew-acli`, `brew install acli`) and signs in to
  (`acli jira auth login --web`, in any terminal). Each click checks it in the background
  (`acli` on the PATH, else Homebrew's folders; `acli jira auth status`) and shows the install
  or sign-in steps, copyable, with Check again; once ready, the rest of the app's run skips
  the check. A sign-in error while searching goes back to the sign-in steps.
- Searching runs `acli jira workitem search --jql …` (text, and the key when the query looks
  like one, falling back to text alone if Jira rejects the key) after a pause in typing;
  picking runs `acli jira workitem view <KEY> --json`. Each call gives up after 20s.
  `src/jira.rs` (acli, JQL, JSON, ADF → Markdown), `src/jira_search_view.rs` (the search).

### Continue from PR

Continue existing GitHub pull requests as a task: pick one or more PRs, say what's left, then
Start / Run as usual, with the task's lead, diff, review, walkthrough and PR badges.
- A PR task is a task with `Task::prs` (each: GitHub repo `owner/name`, number, url, head
  branch, local repo folder), not a stage: stages stay proposed / todo / started. Its row in
  the Tasks panel and its panel show each PR's badge (in its state's color once looked up),
  opening it on GitHub. Saved as `prs`, left out when empty; an older `state.json` with a
  single `pr` (or `null`) loads as one (`one_or_many`).
- "Continue from PR" in the Tasks panel, the sidebar row under "New task…" and the palette
  (`workspace::ContinueFromPr`) all open New task's form with the PR picker instead of its
  fields (the form's own "PR" button reopens it, adding to the PRs it has): `gh` checked
  (installed, logged in; the install or `gh auth login` steps otherwise, with Check again),
  then the open PRs of every workspace repo with a GitHub remote, searched as you type
  (`gh pr list --repo=… --state=open --search=…`). Rows show a check box · repo · #N · title ·
  head branch · author; a click (or ↑↓ and enter) picks or unpicks one, kept across searches;
  a fork's PR is disabled ("PRs from forks aren't supported yet": its branch isn't in the
  repo). "Continue" goes on with the PRs picked. `src/pr_search_view.rs`,
  `github::search_setup` / `search_prs`.
- The form then shows the PRs as rows (#N linking to the PR, repo, title, branch, a remove
  button) above "What needs to be done?", the task's summary. Title: the first PR's, `+N` for
  the others; id `pr-<N>` of the first (`<repo>-pr-<N>` when taken); the PRs' pages are added
  to the links (`Workspace::pick_prs`, `TaskView::set_prs`). An empty summary becomes
  "Address review comments and fix failing checks." (`task::PR_DEFAULT_SUMMARY`). Then the
  usual Create / Create and run.
- A PR whose branch an unfinished task already works on (in its `prs`, or an agent on that
  repo and branch) isn't redirected to that task: its row warns "Task <id> already works on
  this branch: several agents may end up working in the same worktree." The user can go on:
  `git::checkout_worktree` reuses a `.claude/worktrees` worktree on that branch, so both
  tasks' agents share it.
- Start / Run of a PR task first checks out every PR's branch that has no worktree yet, in
  the background, all before the lead starts (`check_out_prs`, `git::checkout_worktree`:
  `git worktree add <path> <branch>` in `.claude/worktrees/`, or for a branch only on origin
  `git fetch origin` then `--track -b`; a branch in the main worktree or elsewhere is an error
  saying to switch it). Each is registered as a `TaskAgent` on the PR's branch (not
  `<task id>/<name>`), named after the repo's folder, `<repo>-<N>` when two PRs share a repo
  (`task::pr_agent_name`). One failing shows on the task; the others stay checked out, and the
  next Start only checks out what's missing. No Dev Claude starts there: its brief
  (`agents/<name>.md`, `task::pr_brief`) says the worktree has PR #N checked out, pushing
  updates the PR, and to wait for the lead's work.
- The lead is a normal lead. Its `CLAUDE.md` (`lead_prs_section`) lists the PR branches as
  existing agents (name, repo, branch, worktree), says the summary is what still needs to be
  done, to get each PR's state as context (`gh pr view --comments`, `gh pr checks`, the diff
  against its base), then to plan as usual: work on a PR goes to its agent by naming it in
  `propose_plan` (a follow-up brief in the PR's worktree) or with `message_agent` once it has
  started; new agents only for other repos or branches. Auto mode (Run) is as for any task.
  `propose_plan` rejects started agents' names, but not a PR agent no Claude ran in yet:
  `status.json` marks those `waiting`.
- Agents' branches only matter as names: tabs, sidebar groups and task panels go by worktree
  path, PR lookups by the worktree's checked-out branch, finishing by `git worktree list`.

#### Stacks

A published stack of PRs (Plex's split, or made elsewhere) is continued as ordinary PRs: one PR
agent per PR in its real branch, normal pushes, never force-pushed, never rebuilt from a source
branch. A change goes to the lowest PR it belongs in and reaches the ones above by merges.
- Detection, in the picker: a PR is stacked on another of the same repo when its base is the
  other's head. Once gh is checked, every repo's open PRs are listed once in the background
  (`github::open_pr_hits`, up to 200, not only the search hits), and each hit's whole chain is
  found among them and the hits (`github::hit_stack`, reusing `inferred_stack`: down through
  the bases, up while exactly one PR is on the top one; forks' PRs never in one). Such a row
  shows a "stack 2/3" badge (the order on hover). Clicking one not all picked yet offers its
  stack, bottom first (`#12 Logic → #13 Tests → #14 Docs`), with **Pick the whole stack (3
  PRs)**, the default (enter), or **Only #13**; esc closes the offer. A fork's PR stays
  disabled.
- The model: `TaskPr::below`, the head branch of the PR it's stacked on when that PR is one of
  the task's too (left out of the JSON when `None`, so older tasks load unchanged).
  `Workspace::pick_prs` sets it from the picked PRs' bases and orders `prs` with each stack
  together, bottom first (`task::stacks_bottom_first`). `task::pr_stacks` finds the stacks
  again from these links, bottom first (only two or more; a PR whose below isn't picked, or a
  cycle, isn't one). New task's form and the task panel show each stack's order, bottom → top
  (`#12 Logic → #13 Tests → #14 Docs`, the titles in the panel once its PRs are looked up).
- The briefs say it explicitly. The lead's (`lead_prs_section`, a "Stack in <repo>" part per
  stack) and each PR agent's (`task::pr_brief`, "It's #13, 2 of 3 … on #12's branch") list the
  stack's order with each PR's agent and branch, and the rules: each PR's branch contains
  everything below it; a change goes to the LOWEST PR it belongs in (a logic fix to the bottom
  PR's agent, a test change to the tests PR's), never the same change in two PRs; agents commit
  their work (uncommitted changes don't propagate); after lower PRs change, the PRs above must
  be updated (the lead calls `propagate_stack` once the lower agents finished and committed, or
  the user clicks "Update the PRs above"); no rebase or force-push of stack branches, merges
  only. Briefs of PRs not in a stack are unchanged.
- Where to test: only the top PR's worktree has the whole stack. Never test the whole feature
  before the lower changes are merged up, and only there; the lower worktrees show only their
  layer and the ones below (their agents' briefs say so, naming the top PR's agent).
- The task that made the stack: when a picked PR's branch is one an unfinished task works on,
  the form's warning also says not to use that task's Re-split anymore (its PRs are continued
  here, and re-splitting would rebuild them).

#### Stacks: propagation and alerts

A PR task continuing a stack (its `prs` linked by `TaskPr::below`, `task::pr_stacks`) keeps
each PR in its own real branch, continued with merges only: a change goes to the lowest PR it
belongs in and is carried up. The risk this guards against: changing a lower PR and running
the app from the top one without that change.
- **The stack as a plan.** Each stack of an unfinished PR task is a `stack_update::Plan`
  (`Workspace::stack_plans`, `Plan::task` set): bottom first, each branch its PR agent's
  worktree, the base the bottom PR's base (else the default branch). A stack found on GitHub
  with a task agent's branch isn't listed again.
- **"Update the PRs above"** (propagation): bottom first, the bottom branch pushed when origin
  lacks its commits, then in each branch's worktree a real `git merge <refs/heads/branch
  below>` (files on disk update, so a running dev server reloads) and a normal `git push`
  (never forced; nothing is rebased, no hunk re-sorted). A branch already having the one below
  is merged as a no-op. "Update from <base>" merges `origin/<base>` into the bottom one first:
  the existing "Update from <base>" (docs/GITHUB.md). Both from the stack's row under
  the Task panel's Dev agents heading ("Stack #12 → #14:", each after a confirm listing the
  steps) and the alert's button; `StackUpdates::start(key, from_base)`.
- **Refusals** before anything, naming the branch and worktree: uncommitted changes in any of
  the stack's worktrees, a branch in no worktree, origin ahead of a branch
  (`stack_update::prepare`).
- **Conflicts:** the merge is aborted; that PR's agent gets follow-up work
  (`task::merge_up_brief`, as `message_agent` sends it) to merge, resolve, test, commit and
  push; nothing above it is touched. The run waits and goes on once that branch has the one
  below (checked when the agent finishes a turn, or "Check again"); or it's run again.
- **Out of date** (`stack_update::states`, in `StackUpdates`' background check, no fetch
  needed): a branch is behind when the branch below isn't an ancestor of it (local branches,
  `git merge-base --is-ancestor`) or the one below is behind; plus whether each worktree has
  uncommitted changes (`git::has_changes`). Checked again when a branch moves (the repo's git
  dir watch now includes `refs/heads/`), when an agent acts or finishes a turn, and when the
  stacks change.
- **Alerts** (warning color, `stack_updates::alerts`): "Behind #12: lower changes not
  propagated" with the "Update the PRs above" button on the PR agent's row in the Task panel
  (and the PR / Chain panels' update line), a warning icon on its worktree heading in the
  sidebar (a click updates), a warning icon on any tab showing its worktree (the lines as its
  tooltip); "#12 has uncommitted changes: they won't appear in the top until committed and
  propagated" on that agent's row and the top's. The top PR's warnings are boxed under
  "Don't run the app from here yet".
- **Where to test:** the top PR's row is marked "Run the app from here: has the whole stack"
  (the sidebar's heading a ▶ icon), turning into the boxed warning while anything below isn't
  propagated or has uncommitted changes; lower rows note "Shows only its PR and the ones
  below".
- **The lead:** `propagate_stack` (lead only; `from_base: true` merges the base first) writes
  `propagate.json` in the task folder; Plex runs it right away, without a confirm (the lead
  asked). `task_status` shows each stacked PR agent's `stack`: position, of, the stack
  (`#12 → #13 → #14`), top, behind (the PR it lacks), uncommitted, and the last update's step
  (or why it was refused).
- **Auto mode:** when a PR agent of an auto task finishes a turn and the branches above lack
  its commits, the PRs above are updated on their own once every worktree from the lowest one
  behind up is clean (`StackUpdates::propagate_when_behind`).

### Refactors to do alongside

- **W3** (`open_*` return the new panel's id): new panel kinds go into `restore`, and starting
  agents needs the new panel's id.
- **S1** (sidebar grouping as data): the workspace group, task list and chips; doing it on top
  of the tuple code would make it worse.
- **W5** (sending text to a terminal): review sends to several agents, plus notes to the lead.
- **D1**, before the task diff.

## Part 3: setup mode (config version 2)

### Format

```json
{
  "version": 2,
  "id": "todo-k3f9",
  "name": "Todo",
  "root": "~/work/todo",
  "repos": [
    { "path": "todo-server", "clone": "git@github.com:acme/todo-server.git" },
    { "path": "todo-ui", "clone": "https://github.com/acme/todo-ui.git", "branch": "dev" },
    "../shared-lib"
  ]
}
```

| Field | Meaning |
|---|---|
| `root` | Optional. Where repos are resolved from and cloned to (setup only; it isn't a folder the workspace runs in). Relative to the config's folder; `~/` and absolute allowed. Default: the config's folder (as in v1). |
| `repos[]` | A string (a folder, as in v1) or an object: `path` (required, as the string form), `clone` (URL to clone it from when the folder is missing), `branch` (optional, branch to check out on clone). Unknown fields are errors. |

Version 1 configs load unchanged. Plex writes version 2 only when a config uses `root` or an
object entry, so others stay readable by older Plex versions.

### What happens on open

1. The config loads as today; repos that aren't folders are dropped with a warning, **except**
   those with `clone`: they're kept as **missing**.
2. If any are missing, the workspace shows a **Setup** card in its panel area (also "Set up
   repos…" in the workspace menu and palette while any are missing): each missing repo with
   its URL → full target path, and "Clone" / "Clone all". Nothing is cloned without that click:
   the config is untrusted, and cloning writes to disk and talks to the network.
3. Clones run in the background, one row each: cloning / done / failed (git's last error line).
   A done repo is added to the workspace as "Add repo…" does.
4. On the **first** open (no `ws-<id>/state.json`), the config's starting `panels` for a missing
   repo open once its clone finishes; the other repos' panels open right away.

Config mode (`plex todo.plex.json`) and "Open config…" in a session window behave the same.

### Running git clone

`std::process::Command::new("git")` with separate args, never a shell:

```
git clone [--branch <branch>] -- <url> <path>
```

with `GIT_TERMINAL_PROMPT=0` (no password prompt for HTTPS; a credential helper still works),
`GIT_SSH_COMMAND="ssh -o BatchMode=yes"` (no passphrase / host-key prompt, which would hang
without a terminal) and `GIT_ALLOW_PROTOCOL=https:ssh` (also covers what git fetches on its
behalf). No `--recurse-submodules`.

If a clone fails because it needed input (unknown host key, passphrase), its row offers
**"Clone in terminal"**: a terminal panel running the same `git clone` directly (the terminal's
`Shell::new(program, args)`, no shell) so the user can answer git / ssh; the repo is added once
the folder exists.

### Safety

On top of today's rules (src/config.rs `check_id`, `check_data_dir`, file panels inside their
repo):

- `clone` must be `https://…`, `ssh://…` or scp-like `user@host:path`; anything else
  (`file://`, `ext::`, local paths, a leading `-`) is an error for that repo. `branch` must not
  start with `-` and must pass `git check-ref-format --branch`.
- A repo with `clone` must be a plain relative path below `root` (no `..`, not absolute, no
  symlinked parent), so a config can't clone into `~/.ssh` or over another folder. Its target
  must not exist, or be an empty folder.
- `root` must be below home and not home itself. It's created only when the user clicks Clone.
- The Setup card shows every URL and full target path before anything runs.

### Writing (`write_repos`, "Save as config…")

- `write_repos` keeps object entries as written; a repo added in the app is appended as a
  string relative to `root` (or the config's folder). Removing a repo drops its entry.
- **"Save as config…"** writes, for each repo with an
  `origin` remote, an object entry with `clone` set to its URL (`git remote get-url origin`, in
  the background). Making a shareable config is then: Save as config…, send the file.

### Data dir of a shared config

Unchanged: `data_dir` (default `.plex`) next to the config. A recipient who keeps the config in
Downloads gets `Downloads/.plex/`: works, just untidy. Allowing `data_dir` under `root` can come
later.

## Phases

Each phase ends with `make check` green, tests, changelog, and the docs updated (this file,
docs/WORKSPACE_CONFIG.md "How it works", CLAUDE.md layout).

| # | What | Main code | Tests |
|---|---|---|---|
| 1 ✓ | Workspace group in the sidebar, workspace Claude in its own folder under `~/.plex` (`WorkspaceState.id`, `--add-dir` per repo, generated `CLAUDE.md`). S1. | workspace.rs, workspaces.rs, state.rs | `CLAUDE.md` text (unit); sidebar group + open row; Claude's folder, env, args; saved id |
| 2 ✓ | W3. Rename subagent "task" in code and UI. Tasks: state, task folder, task panel (form with links + dropped files), lead started with the summary; task list in the sidebar. | new src/task.rs (no gpui), new src/task_view.rs, workspace.rs, workspaces.rs | id rules, file copy rules (unit); New Task → lead command has prompt, add-dirs; restore |
| 3 ✓ | `plex --mcp` (`propose_plan`, `task_status`), plan card, starting agents (worktrees + Claude), chips, "Add to task…", notes to the lead. W5. | new src/task_mcp.rs (no gpui), task_view.rs, workspace.rs | MCP request / response (unit); plan file → card; Start → worktrees in a temp repo + agent commands with the stand-in Claude |
| 4 ✓ | Task diff panel: a section per agent, each its worktree's `DiffView` in branch mode + `PanelKind::TaskDiff`. (D1 not needed for that.) | new task_diff_view.rs, workspace.rs | e2e with two temp repos' worktrees: sections, collapse, filter, comment lands in the right `Review`, same path in two repos |
| 5 ✓ | Task review (sections, as the task diff) + `PanelKind::TaskReview`, send per agent / to lead; W5. | new task_review_view.rs, workspace.rs, panel.rs | lists both worktrees' comments; each send reaches its agent |
| 6 ✓ | Finish / delete task; S5. | task_view.rs, workspace.rs | worktrees removed, branches kept, task folder deleted on delete |
| 7 | Config v2: `root`, object repo entries, checks; `write_repos` keeps objects. | config.rs | parse / reject cases; round trip |
| 8 | Setup: missing repos, Setup card, background clone, deferred starting panels, "Clone in terminal". | config.rs, new src/workspace/setup.rs, git.rs | clone from a local bare repo through a test-only allowance (`file://` stays refused outside tests); failure row; panels open after clone |
| 9 | "Save as config…" writes `root` and `clone` from `origin`. | config.rs, workspaces.rs | written config loads back with clone URLs |
| 10 ✓ | Task stages (Proposed, Todo, Started): New task makes a Todo task, Start starts its lead; Tasks panel with filters, Accept / Discard / Start; sidebar row + palette. | task.rs, new task_list_view.rs, task_view.rs, workspace.rs, workspaces.rs, state.rs | old saved task is Started (unit); form → Todo, Start → lead; list filters, accept, discard; restore |
| 11 ✓ | `propose_task` for the workspace Claude: proposals land as Proposed tasks. | task_mcp.rs, workspace.rs | MCP request writes a proposal (unit); proposal → Proposed task in the list |

Parts are independent past phase 1: setup (7-9) can go before tasks (2-6) if it matters more.

## Open questions

1. **Sidebar**: should a task's worktrees move under the task in the sidebar (one place per
   task), or stay under their repos with a chip (the plan)? Moving them reads better per task
   but splits a repo's worktrees across places.
2. **Workspace Claude starting tasks**: should the workspace Claude also get a
   `propose_task` tool, so a conversation there can turn into a task? Left out for now.
3. **Branch base**: task worktrees branch from each repo's main worktree HEAD (as "New worktree"
   does). Should the plan let the lead pick a base branch per repo (e.g. `develop`)?
