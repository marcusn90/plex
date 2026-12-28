# GitHub pull requests

Plex makes a GitHub pull request from the branch checked out in a worktree (or a repo folder)
and edits its title and description, in the **Pull request** panel. Open it from the sidebar's
"Open:" row of a worktree (pull request icon), from a task agent's row in its task panel, or
with "Pull request" in the command palette (the focused panel's worktree).

## How Plex talks to GitHub

Options considered:

- **GitHub CLI (`gh`)**, run as a separate program with separate args (chosen). `gh` owns the
  login (`gh auth login`: browser or token, kept in the system keychain), handles GitHub.com
  and its API versions, SSO and 2FA. Plex stores no tokens and adds no HTTP / OAuth crates;
  each call is one `std::process::Command`, so it fits the codebase's "no shell, separate
  args" rule. The cost is one install the app can't do itself, which the panel walks the
  user through.
- **GitHub REST API with a token or the OAuth device flow.** Plex would need an HTTP client
  and TLS (new dependencies), an OAuth app registration (client id), token storage in the
  keychain, refresh / expiry handling and error mapping, all for two endpoints. More code,
  and Plex would hold credentials.
- **A GitHub App.** Meant for services acting on repos on their own behalf: needs a hosted
  app, installation per org and short-lived tokens from a server. Wrong shape for a desktop
  app acting as the user.

The branch itself is pushed with `git push` (the user's own git credentials; `gh auth login`
offers to set git up to use them), so Plex never sees a password either.

## Setup checks

`github::check` returns the first missing piece, in order; the panel shows it with what to do
and a "Check again" button:

1. `gh` runs (`gh --version`; found on PATH, else in Homebrew's folders, as an app opened from
   the Finder gets a short PATH). Missing: shows `brew install gh` to copy or run in a
   terminal, and a link to https://cli.github.com.
2. Logged in (`gh auth status`). Not: a button opens a terminal running `gh auth login`, and
   shows what gh said.
3. The repo has a github.com remote (`git remote -v`: `origin` if it's on GitHub, else the
   first that is; ssh, scp-like and https URLs). Not: how to add one, or `gh repo create` in a
   terminal.
4. GitHub knows the repo (`gh repo view <owner/name> --json defaultBranchRef`), giving the
   default branch.
5. HEAD is a branch, and not the default branch.

Not a blocker: a branch without an upstream, or with unpushed commits, is pushed by Create
(`git push --set-upstream -- <remote> refs/heads/<b>:refs/heads/<b>`, no terminal prompt); the
form says so.

## Flows

The panel looks up the branch's newest PR of any state (`gh pr list --repo= --head=<branch>
--state=all --limit=1`).

- **No open PR**: a form with title (the task's
  title for a task agent, else the subject of the branch's only commit since the default
  branch, else the branch name), the branch to merge into (the default branch), the
  description (a task agent's work summary) and Draft. Create pushes if needed, then
  `gh pr create --repo= --head= --base= --title= --body-file=- [--draft]` with the body on
  stdin, and shows the PR. When the newest PR was merged or closed, a line above the form
  says so ("PR #7 was merged: <title>", linking to it): a new PR can be made from the branch.
- **Open PR**: its number (opens it in the browser), state and branches, with its title and
  description editable. "Update description" runs `gh pr edit <n> --repo= --title=
  --body-file=-`, then reloads; "Reload from GitHub" drops edits.

### Merging, closing and reopening (canvas ports)

On the canvas, a task agent's open PR is the node that waits on the user, its ports
(`canvas_ports.rs`) offering **Merge**, **Request review** (opens the PR on GitHub, where
reviewers are picked) and, off the suggested path, **Close PR**; a closed one offers **Reopen
PR**. In the background, in the agent's worktree, with the repo taken from the PR's link:

- **Merge** first asks whether it can be (`gh pr view <n> --repo= --json=state,isDraft,
  mergeable,mergeStateStatus`) and refuses in plain words when GitHub says it can't
  (`github::merge_refusal`: merged or closed already, a draft, conflicting / dirty, blocked by a
  required review or check, behind its base, still being worked out); else `gh pr merge <n>
  --repo= --squash` (`merge_args`). The branch stays: finishing the task removes it with its
  worktree. A failing check GitHub doesn't require doesn't stop it, as on GitHub.
- **Close PR** / **Reopen PR**: `gh pr close <n> --repo=` / `gh pr reopen <n> --repo=`.

What it did goes to the status bar and the PR is looked up again; the port shows "on GitHub…"
meanwhile and can't be run twice.

## PR status in the task panel and sidebar

Whether each worktree's branch has a PR is kept per worktree path in the workspace's
`PrStatuses` (`pr_status.rs`), shared by its Task panels, sidebar and PR panels. Its lookup,
`github::branch_pr`, skips `check`'s slow setup steps: the GitHub remote from `git remote -v`,
the branch from `git symbolic-ref`, then the same `gh pr list` as the panel. When it can't
tell (gh missing or logged out, no GitHub remote, detached HEAD, gh failing) the status stays
unknown, quietly: no status-bar errors for a row.

- A task agent's row: with a PR, its icon and `#7` in the state's color (Theme `pr_open`,
  `pr_draft`, `pr_merged`, `pr_closed`), opening the PR panel, plus a button opening it on
  GitHub; without one, the muted icon ("No pull request yet — create one"); unknown, the plain
  icon.
- A worktree's heading in the sidebar: the same badge when it has a PR; nothing otherwise.

Looked up when a Task panel shows a task (its agents' worktrees), when the sidebar first lists
a worktree, and with the refresh button on the task's "Dev agents" heading; a PR panel's own
lookup (also after Create, Update and "Check again") updates it. Never on a timer; a lookup
running isn't started again.

Values go as `--flag=value`, so a title starting with `-` can't be read as a flag. Failures
show in the panel and in the status bar.

## Generating the description

"Generate", on an "Instructions for Generate" box above the Description box (in the form and
for an open PR), has Claude Code write the description, replacing the box's text. The
optional instructions (e.g. "mention ticket ABC-1") go into the prompt and stay in the box
for generating again:

1. In the background: the branch's commits and diff since its merge-base with the base branch
   (the form's "Merge into", or the open PR's base; `<remote>/<base>`, else the local branch),
   as the PR shows them: committed work only. The diff is `--stat` then the patch, cut at
   100 KB at a line end; `--no-ext-diff --no-textconv`, as repo config is untrusted.
2. The repo's PR template (`github::pr_template`), where GitHub looks, names in any case,
   `.md` or `.txt`: `pull_request_template` in `.github/`, the root, `docs/`, else the first
   file (by name) of a `pull_request_template/` folder in one of those. A path resolving
   outside the worktree (a symlink) is ignored.
3. A prompt (`github::describe_prompt`) with the title, the template to fill in briefly (or,
   without one, a request for a what-and-why summary), the commits and the diff, asking for
   only the description's Markdown. Both ask for a short description: only the main changes,
   no trivial ones, no file-by-file restating of the diff, and concrete examples (request /
   response JSON, calls in code blocks) for API changes rather than prose. The user's
   instructions, if any, come last in an `<instructions>` block that wins over this
   guidance where they conflict.
4. `claude -p --strict-mcp-config --no-session-persistence --output-format text --tools ""`
   in the worktree, the prompt on stdin. No tools and no MCP servers: everything is in the
   prompt, and Claude Code talks only to its model. `claude` is found like `gh` (PATH,
   Homebrew, `~/.local/bin`, `~/.claude/local`); the workspace's Claude program is used, so
   tests use a stand-in.

While it runs the button says "Generating…" and the other buttons wait. Claude missing, a
non-zero exit or empty output shows as an error, the box left as it was. Without a template a
muted hint under the box says so and where to add one; whether there is one is looked up with
the setup check, not on each render.

## Stacked PRs

Agents often touch many files with doc / comment-only edits, or tests, while the real logic
change is small. A task agent's branch `X` can be split into stacked PRs, one per **layer**, so
reviewers focus on one kind of change at a time. By default three layers, bottom first: Logic
(`X-core`, into the default branch), Tests (`X-tests`, into `X-core`) and Docs & comments
(`X-docs`, into the one below). The user can add their own layers ("renames / mechanical
refactor", "config / build", …), edit, reorder, split, merge and remove them. Only task agents'
branches: the stack is saved with the agent (`TaskAgent::stack`), and a plain worktree has
nowhere to keep it.

**Layers.** Each layer (`StackPart`) has a stable id (what the hunk assignment names; `logic`,
`tests`, `docs` for the defaults, `l<n>` for new ones), a name, an instruction (free text: what
belongs in it, for Claude) and its branch, set when the layer is made: `X-<slug of the name>`,
made unique in the stack with a number, checked with `git check-ref-format`; kept on rename, so
a PR made for it stays. Stacks saved before layers (parts with `side: "logic" | "docs"`) load
as two layers, Logic and Docs & comments, with the built-in instructions and their branches
unchanged (serde `from` a `SavedPart`, `side` an alias of the id); their saved hunk sides
`"logic"` / `"docs"` are those layers' ids.

**Entry points.** The layers button on the agent's row in the task panel, or "Split into
stacked PRs" in the agent's PR panel, opens the split panel (`split_view.rs`,
`PanelType::Split`, not saved with the session: it's sorted again when reopened).

**Sorting the hunks.** In the background, `stack::load` reads `X`'s committed changes since
its merge-base with the base branch (the saved stack's, else `origin/HEAD`'s branch, else the
main worktree's; from `origin/<base>` when there is one, as the PR shows them), with
`--unified=1` (so a doc comment right above a changed line is a hunk of its own),
`--no-renames` (a rename is a delete + add, each applying on its own) and `--binary` (binary
files apply too). Each hunk (or a file change without hunks: binary, mode only) gets an id
`h1`, `h2`, … and goes to `claude -p` as in Generate (`--tools ""`, `--strict-mcp-config`,
prompt on stdin) with the layers, bottom first, as `l1`, `l2`, … with their names and
instructions (`stack::classify_prompt`), asking for a JSON object of hunk id → layer id; a hunk
that fits no layer, or when unsure, goes to `l1`, the bottom layer. The answer is read
defensively (`stack::parse_sides`): the outermost `{…}` in it (prose or a fence around it is
fine); a missing, unknown or malformed entry is the bottom layer, as is everything when Claude
fails (the panel says so; hunks can still be moved by hand). Hunks are cut to 60 lines and
150 KB in all in the prompt; ones past that stay in the bottom layer.

**Adjusting.** Above the hunks, the panel draws the stack, top layer first down to the base
branch, so "up" is up: each layer's number and name (its instruction on hover), branch, PR
number once made, hunk count with `merges first / then / on top, into <branch below>` (or
"empty, skipped" in the warning color), a "+" adding a layer above it (the base row's "+" adds
one at the bottom) and a "⋮" menu: **Rename / edit instruction…**, **Split in two…**, **Merge
with the one above / below**, **Move up / down**, **Remove…**. Adding, editing and splitting open
a form under the diagram with name and instruction boxes (two pairs for a split); Remove's form
picks which layer gets its hunks (the one below by default, the one above for the bottom one).
The hunks are in a tab per layer, bottom first, each with its hunk and file counts, grouped by
file, each line colored as in the diff panel (a `uniform_list` of the shown tab's rows). "Move to
▸" on a hunk's `@@` row or a file's row (all of its hunks in that layer) opens a menu of the
other layers. Nothing is made before Split. The operations are plain methods on `Stack`
(`add_layer`, `edit_layer`, `move_layer`, `split_layer`, `merge_layers`, `remove_layer`), which
also move the hunks of a merged or removed layer.

- **Split a layer**: the lower half keeps the layer's id, branch and PR with the first name and
  instruction; the upper half is a new layer. Only the split layer's hunks go to Claude, with
  the two halves' instructions.
- **Merge** two adjacent layers: the lower keeps its id, branch and PR, the names joined with
  " + " and the instructions one after the other; the upper's hunks move to it.
- **PRs of merged or removed layers are left open on GitHub**: Plex never closes a PR by
  itself. Remove's form warns before, and the panel says after merging or removing, that the
  PR is left open, to close there if not needed.
- **Reordering** layers that have PRs: the next Split rebuilds them in the new order and
  force-pushes them (with lease), as Re-split does; a part's PR whose base on GitHub isn't the
  part below anymore shows that in the stack view, and its Update sets the base (`gh pr edit
  --base`). A linked stack's `gh stack link` fixes the chain's bases too.

**Empty layers are skipped**: a layer without hunks gets no branch and no PR (an empty PR
can't be made), is saved with `empty: true`, and the next layer up merges into the nearest
built one below (`Stack::part_base`, `Stack::built`: the stack the PR view and the badges
show). The diagram and its tab say "empty, skipped", the status after Split names the skipped
ones. So a branch without tests needs no change to the default layers. Except: **a layer with
a PR can't be empty**: Split refuses with "<layer> has PR #n but no hunks now: move some to it,
or remove the layer", as building on would leave that PR's branch out of the chain.

**Building (no checkout, no conflicts).** `X` and its worktree are never checked out,
rewritten or touched, nor is the real index; all git calls are separate args in the
background. For each built (non-empty) layer k, bottom first:

1. Its tree: for the top built layer, `X^{tree}` itself (the top of the stack always matches the
   branch). Below that, a fresh temporary index (`GIT_INDEX_FILE` in its own temp dir, removed
   after): `read-tree <merge-base>`, then `apply --cached` of the patch of the hunks in layers
   0..=k (`stack::patch`: each file's header once, its chosen hunks with their new-side starts
   moved for the hunks left out above them), `write-tree`. Cumulative from the merge-base each
   time, so each patch applies onto the old side it was cut from.
2. Its commit: `commit-tree <tree> -p <the part below, else the merge-base>`; its diff against
   the part below is exactly its layer's hunks.
3. Once all are made, `update-ref` each branch.

A patch that doesn't apply (a reordered layer's hunk depending on one in a layer now above it)
fails the build naming the layer and the file git names ("Applying the Tests layer failed in
src/a.rs: a hunk there may depend on one in a layer above it (move them together): …").
**Uncommitted changes in `X` are refused** ("commit them first"): the stack is built from the
branch's commits only, so it never publishes work the agent hasn't committed, and the top part
matches `X`'s commit exactly. Untracked files aren't part of the branch and are ignored.

**PRs.** After Split, the PR panel opens on the stack instead of the branch's own PR (a split
branch is reviewed as its parts; the whole-branch PR isn't offered). The stack view lists the
base branch, then each built part bottom first, indented on the one below: "1. Logic PR" (the
layer's name), its `branch → what it merges into · merges first / then, merges after the one
below / on top`, its PR badge (a link) once made, its title (prefilled with the task's title and
the layer's name in lowercase, "(logic)", then GitHub's) and
its description, collapsed until shown; shown, it toggles between the raw text box and the
Markdown preview (`markdown_view`, as the plain PR form's). Generate per part describes the
part's own changes (`github::branch_changes` from its branch since what it merges into, the
part below), with one shared instructions box. **Create stacked PRs** pushes the parts that
have no PR yet with a lease (below; to the GitHub remote, `origin` first), runs `gh pr
create --head=<part> --base=<part below, or the base branch>` for each, bottom first, then links
all of them (below). Once made, each part has Update (its title and description) and "Reload
from GitHub". Each part's PR number and URL are saved with the stack; its status is looked up
per branch (`PrStatuses::get_branch`, `github::named_branch_pr`) and shown as badges on the
agent's row and the worktree's sidebar heading (muted with the saved number until looked up).
An unsplit branch's PR panel is the plain form / PR, with "Split into stacked PRs" for a task
agent.

**Never overwriting others' pushes.** A part's PR branch may get commits Plex didn't make:
review fixes pushed by someone, GitHub's "Update branch", "Rebase stack". A bare
`--force-with-lease` doesn't protect them: git compares the remote with the local
remote-tracking ref, which any fetch since (the user, an agent, an editor's auto-fetch) moved
onto their commit, so the lease passes. So each part saves the commit Plex last pushed for it
(`StackPart::pushed`, set after Create, Split / Re-split and Restack pushed it), and each push
names its own lease (`stack::push_args`): `--force-with-lease=refs/heads/<part>:<pushed>`. A
part never pushed and without a PR keeps git's lease against the remote-tracking ref
(`--force-with-lease=refs/heads/<part>`). Before Re-split builds or Restack sets anything,
`stack::leases` looks up the remote heads of the parts with a PR (`git ls-remote`, in the
background): one that isn't the saved commit stops it, nothing built or pushed, with "<layer>
(#N) has commits on GitHub that Plex didn't push: someone changed this PR. Re-splitting or
restacking would overwrite them." Unless GitHub only brought it up to date with what's below
it ("Rebase" / "Update branch" on its PR, which force-push the part's branch): then the parts'
branches and the base are fetched (into remote-tracking refs only), and the saved commit merged
(`git merge-tree --write-tree`) with what's below (`origin/<base>` for the bottom part, the
part below's remote head for the others), or with that and the head's merge-base when the base
moved again since, giving the head's own tree means it adds nothing a rebuild doesn't have: it's
leased at the remote head and pushed over. A part whose branch is gone from the remote (merged and
deleted) has nothing to overwrite: its lease is "must not exist" (`<part>:`). A stack saved
before Plex kept `pushed`: a part's remote head that is its local branch (what was built last)
is adopted as the lease, one that isn't is refused the same way. The split panel (when it reads
the branch) and the PR panel's stack view (with the parts' PRs) show that warning ahead of time,
and git's own refusal (`stale info`) is turned into the same words. Such a stack is continued
from its PRs (Continue from PR, which starts from what's on GitHub), not re-split.

**Linking as a stack on GitHub.** GitHub has native stacked PRs (public preview, on github.com
and GHEC): chained PRs (each based on the one below) show as plain PRs until linked into a
stack. A linked stack shows as one on GitHub, evaluates every PR's branch protection and CI as if
it targets the stack's base, merges as a unit up to a chosen PR, and **rebases the rest of the
stack itself once the bottom PR merges** (a "Rebase stack" button when it's not linear). Plex
links with GitHub's CLI extension (`gh extension install github/gh-stack`, needs gh 2.90.0+ and
Git 2.36+): after the PRs exist it runs `gh stack link <PR URL> …` with every part's PR, bottom to top
(the gh-stack README: `gh stack link [flags] <branch-or-pr> <branch-or-pr> [...]`, "in stack
order (bottom to top)"; separate args, in the background; URLs rather than numbers, since a bare number can name a stack, and a
URL names the repo). `link` only calls GitHub's API: no local tracking, nothing in the
worktree; it reuses open PRs, fixes a wrong base in the chain, and is additive (running it again
on a linked stack changes nothing), so retrying is safe. Exit codes (GitHub's "Stacked PRs CLI
commands" docs): 0 ok, 4 GitHub API failure, 5 invalid arguments, 9 "stacked PRs are not enabled
for this repository" (`github::stack_link_result` says which). **No setting needs enabling**:
GitHub's docs ("Rolling out stacked PRs") say stacks need no setup or enablement; code 9 is
for a repository where they aren't available. Stacks across forks
aren't supported.

The setup check looks for the extension in `gh extension list` (`github::has_stack_extension`;
the `github/gh-stack` repo column). Missing, the stack view shows how to install it like the
other gh steps (the command, copy, run in a terminal, Check again) and Create waits. If linking
fails, the error says so, the PRs made stay, and the button becomes **Link as stack** (only
`gh stack link`, no new PRs). Success is saved with the stack (`Stack::linked`, default false
for stacks saved before) and shown as "Linked as a stack on GitHub". A stack linked on GitHub's
website or with `gh stack` in a terminal is found there too (below), and then shows as linked.

**Stacks found on GitHub.** For any worktree branch (not only a task agent's) with an open PR,
`github::branch_stack` finds the stack it's in, bottom first, from a repo folder and a branch
name (so Continue from PR can call it with a PR's head branch too):

- **What gh-stack offers to read one.** Its commands for a stack (`gh stack view --json`,
  `checkout`) read the stack tracked locally in `.git/gh-stack` (what `gh stack init` / `add`
  made), so they don't know a stack made on the website or by Plex (`link` keeps no local
  tracking). What they read remotely is GitHub's **stacks REST API** (gh-stack's
  `internal/github/github.go`): `GET repos/{owner}/{repo}/stacks?pull_request=N` lists the
  stack PR N is in (none: `[]`), each with `number`, `base.ref` and `pull_requests` bottom to top
  (`number`, `state`, `merged_at`, `head.ref`); a 404 means stacked PRs aren't available for
  the repo. Merged PRs stay in the list. GraphQL has nothing for stacks yet. So Plex calls that
  endpoint with `gh api` (no extension needed, gh's login).
- **Lookup.** One `gh pr list --state=open --limit=200` for the repo (number, title, state,
  base and head branch; forks' PRs left out); the branch's newest open PR among them; then the
  stacks API for it. In a stack there: **linked**, its PRs in GitHub's order (a merged or
  closed one, not among the open ones, read with `gh pr view N`). Else **inferred from the
  bases**: down through the PRs whose head branch the one above merges into, up while exactly
  one PR merges into the top one's (several are a tree, not a chain); a chain of one isn't a
  stack. Inferred is "not linked" when the API said `[]`, unknown when it couldn't be asked
  (404, offline). The pure parts (`parse_open_prs`, `parse_stack`, `inferred_stack`, the args)
  are unit-tested.
- **When.** With the branch's PR lookup in `PrStatuses` (same triggers: a worktree first
  listed or switching branch, a Task panel's refresh, stack parts and chain PRs looked up),
  in the background, only when that PR is open; kept per worktree / branch
  (`PrStatuses::stack` / `branch_stack`), what was known staying when it can't be told. A
  change is emitted (`StackFound`).
- **Use.** A task agent's linked state comes from GitHub once known: the workspace sets its
  split stack's `Stack::linked`, and `TaskAgent::chain_linked` when the dependency's PR is in
  the same stack (unlinked there sets them back). So Link as stack isn't offered for a stack
  already linked, and once the bottom PR merges the PR and Chain panels say GitHub retargets
  and rebases it instead of offering Retarget / Ask agent to rebase. After Plex links, the
  stack is looked up again (`PrStatuses::look_again`), so a lookup running meanwhile can't
  undo it. A plain worktree's branch in a found stack shows the stack button with its parts'
  PR badges (`pr_status::found_parts`, "Part 1" …) in its sidebar heading and above its PR in
  the PR panel, saying whether it's linked.

**In place.** Create stacked PRs and Link as stack (and Create PR for an unsplit agent) are
also on the Task panel's agent row and the Chain panel's agent menu, run without opening the
PR panel (`pr_actions.rs`, shared with it: the same setup checks, titles from the task, pushes
with lease and linking); a failure shows there with its fix command (docs/TASKS.md, "Making and
linking in place").

**Re-split.** After the agent made more changes, Re-split (the PR panel, or the agent's row
again) reloads the hunks, with the layers as edited (the saved ones, else the defaults).
Hunks already sorted keep their layer (unless that layer is gone: then they're sorted again),
matched by file path + a hash
of their content (`Hunk::key`, FNV-1a over the path and the hunk without its `@@` line, so
moved line numbers don't matter): the saved assignment, and what's on screen when reloading.
Only new or changed hunks go to Claude. Split then rebuilds the parts from `X`'s current
commit and force-pushes (with each part's lease, above) the parts that have a PR; their PRs
update. A linked stack stays linked (GitHub links PRs, not commits, and the rebuilt parts are
linear, each on the one below). If a part's PR got commits Plex didn't push since (someone's
fix, or GitHub rebasing the stack itself, "Rebase stack"), Re-split refuses before building, as
it would overwrite them; fetching doesn't change that. Continue the stack from its PRs instead
(Continue from PR).

**After the bottom PR merges.** GitHub retargets the next PR to the default branch when the
bottom one merges and its branch is deleted. After a regular merge, the bottom part's commit is
in the default branch, so the PRs above show only their own changes. After a **squash merge**
it isn't: their history still has the pre-squash commit, so their PRs would show the merged
changes again (and may conflict). So once the bottom parts are merged (`merged`: how many, from
the bottom, the PR view counts), the stack view offers **Restack** (`stack::restack(…,
merged)`): fetch the base branch, then for each part above the merged ones, bottom first,
`merge-tree --write-tree --merge-base=<its old part below> <the restacked part below, or
origin/base> <its old commit>` (its own changes merged onto the new one below, no checkout; a
conflict is an error saying to re-split or rebase by hand) and `commit-tree -p <the new one
below>`; once all merged cleanly, `update-ref` each, force-push them with their leases (a part
changed on GitHub stops it before anything is set, as for Re-split), and `gh pr edit
--base=<base>` for the lowest open one in case GitHub didn't retarget it (the bottom branch
wasn't deleted). After the next one merges, Restack again. Re-split isn't meant for after a
merge: use Restack. **Only for a stack that isn't linked**: GitHub rebases a linked stack's
PRs itself after the bottom one merges, and Restack would race it with older commits (the
lease would refuse its push anyway); the stack view says GitHub does it instead.

**Continuing a published stack.** Once its PRs are out, a stack (Plex's split or made
elsewhere) is continued through Continue from PR, as ordinary PRs: pick the whole stack, one PR
agent per PR in its real branch, changes made in the lowest PR they belong in and merged up
into the ones above, normal pushes (never forced). Re-split isn't used on it anymore: it would
rebuild the parts from the source branch over the work done in the PRs. docs/TASKS.md,
"Continue from PR", "Stacks".

**Across tasks.** A task depending on another stacks its agent's PR on the dependency's (its
bottom part's, when split), and the chain's PRs link as one stack: docs/TASKS.md, "Stacked PRs
across tasks".

## Updating a stack from its base

When a stack's bottom branch is behind `origin/<base>` (usually main: GitHub says the stack
needs updating, or has conflicts), **"Update from main"** (named after the base) merges it up the stack, doing
what you'd do by hand, by merging: no rebase, no force-push of a branch, PR history kept
(`stack_update.rs`, no gpui; `StackUpdates` in `stack_updates.rs`).

- **Stacks.** The workspace's (`Workspace::stack_plans`): each task chain (docs/TASKS.md,
  "Stacked PRs across tasks") from its top, bottom first, of tasks not finished, when it's
  more than one branch, a split agent or a single branch with an open PR (a split agent's own
  branch is in it once); and the
  stacks found on GitHub (above) with two or more open PRs that no task agent's branch is in.
  The base is the bottom PR's (a split's `Stack::base`), else the repo's default branch.
- **Detection.** In the background: `git fetch origin` (at most every 2 minutes per repo, when
  the stacks or PR statuses are looked up or change), then the bottom branch lacks commits of
  `origin/<base>` (`git::ref_lacks_commits_of`): its branch on origin, the PR's (a tracked PR
  isn't checked out here, a local one may be stale), else its local one, not pushed yet. Shown
  as "Behind main" (warning color) with the button on the Task panel's agent row, each agent line of the Chain panel, the PR panel,
  and as a warning icon in the sidebar's worktree heading (`stack_updates::render`,
  `render_behind_icon`); on the canvas, an open PR's ports suggest "Update from main" before
  Merge, and its PR node's button says "Update from main (behind)".
- **Confirm.** An alert lists each step bottom first ("Merge origin/main into a", "Merge a into
  b", …; a split agent's "then rebuild its stacked PRs") and that each is pushed.
- **Refusals,** before anything, after a fetch (`stack_update::prepare`): a branch checked out
  in no worktree ("Add a worktree": `git::checkout_worktree`, then it runs), a worktree with
  uncommitted changes, a branch and `origin/<b>` that both have commits the other lacks
  (diverged: "merge origin/<b> into it in <worktree>", with "Ask agent to merge origin/<b>"
  for a task agent's branch, else "Open terminal"). A clean branch only behind `origin/<b>`
  (pushed from elsewhere, or an old local copy of a PR's branch) is fast-forwarded
  (`git::fast_forward`) and the run goes on. The refusal shows in full, with its action, on
  the refused branch's row only; the other branches' rows say "stopped at <branch>, see its
  row", so one refusal doesn't look like every branch failing.
- **Local base.** After the fetch, the local base branch (main) is fast-forwarded to
  `origin/<base>` too, so it isn't left behind the stack (`stack_update::catch_up_base`): only
  when it's just behind, and checked out nowhere (`git::fast_forward_ref`) or in a worktree
  without uncommitted changes. Otherwise it's left as it is. The run always merges
  `origin/<base>`, fetched just before: the same commit an updated local main would be, and
  local commits never pushed to main can't slip into the PRs.
- **Each step,** in the branch's worktree, in the background: `git merge --no-edit -m <git's
  own message> <full ref>` (`origin/<base>` into the bottom one, else the branch below; full
  refs, so a tag of the same name isn't taken). Clean: Plex runs nothing else (no tests) and
  pushes (`git push -- origin refs/heads/b:refs/heads/b`, never forced; a branch not on origin
  stays local). A split agent's branch then has its parts rebuilt from it, each hunk in its
  saved layer, and the parts with a PR pushed with their leases (`stack::rebuild`, as Re-split
  does; decided with the user: its parts get new commits, rather than merging into each part).
  A part GitHub only rebased or updated from its base is pushed over (above, "Never
  overwriting others' pushes"); one with someone's own commits leaves every layer as it was,
  saying what's done and what isn't: "Merged origin/main into a and pushed it, but didn't
  rebuild its stacked PRs: <layer> (#N) has commits on GitHub that Plex didn't push: … so every
  layer was left as it was." (no Continue from PR there: the merge is already pushed).
  The branch above a split agent merges the agent's own branch, which it started from.
- **Conflict:** `git merge --abort`. A task agent's branch: the agent gets follow-up work
  (`task::merge_up_brief`: merge, resolve keeping both sides' intent, run the tests, commit,
  push; no rebase), and the run waits; it goes on once that branch has what it merges in,
  checked when the agent finishes a turn and on "Check again" (Plex pushes it if the agent
  didn't). Any other branch: the run stops there with "Open terminal" in its worktree and
  "Check again".
- **Progress** per branch (to do / merging… / waiting on its agent / conflict / done / failed,
  with what stops it) on the agent's row and line, and every branch's in the PR panel; dismissed
  with ×. Once done, the stacks are checked again.
- **PR task stacks** (docs/TASKS.md, "Stacks: propagation and alerts") are plans too, bottom
  first by their PRs' `below` links, each branch its PR agent's: "Update from <base>" is this
  run. They also run without the base, **"Update the PRs above"**: the bottom branch only
  pushed, then each branch merged into the one above as here (`Run::from_base` false,
  `stack_update::merge_step`). Their branches are checked against the ones below (behind,
  uncommitted changes: `stack_update::states`) for the out-of-date alerts.

## Pulling a branch

A worktree's branch behind `origin`'s (commits on `origin/<b>` it lacks) shows "↓3" (warning
color) with a **Pull** button (`arrow-down-to-line`): on the Task panel's agent row, the Chain
panel's agent line and its "⋮" menu, the PR panel's heading, and the sidebar's worktree heading
(its "⋮" menu when compact). `diff_counts.rs`: `DiffCounts` counts it with the branch's
changes (`git::behind_remote`, from the last fetch, never fetching on render), again once
`StackUpdates`' throttled fetch ran (`StackUpdateEvent::Fetched`).

- **Pull** (`git::pull_ff`, in the background): `git fetch origin +refs/heads/<b>:refs/remotes/
  origin/<b>`, then `git merge --ff-only origin/<b>`: never forced, never a merge commit.
  Refused, in plain words, with uncommitted changes, or when both have commits the other lacks
  ("ask its agent to merge origin/<b>"). What it did or why it didn't goes to the status bar.
- **Pull all,** on the Task panel's "Dev agents" heading (several agents) and atop the Chain
  panel: each branch pulled in order, a stack's or chain's bottom first, stopping at the first
  refused ("Pull all stopped at <b>: …", saying which below it were pulled).
- **Continue from PR** (`git::checkout_worktree`) fetches a PR branch that exists locally too,
  and fast-forwards it when it's only behind (`git branch -f` before adding the worktree, or
  Pull in a reused one of ours when clean); a diverged one is checked out as it is. Why: an old
  local copy of stacked PRs made here was checked out stale, and "Update from main" then
  refused every branch.

## The repo's own checkout

Agents work in worktrees; the repo's own folder usually stays on main. Its heading in the
sidebar's Repos section shows how that checkout stands, so local commits not pushed, new
commits on origin, or both (diverged) are noticed (`diff_counts::render_head`):

- the branch checked out, muted; in the warning color when it isn't the default branch
  (`origin/HEAD`, else origin's `main` / `master`) or HEAD is detached;
- "↑2": commits origin's branch lacks (not pushed); "↓3": origin's commits it lacks, with Pull
  when it's only behind (as above); both: the tooltips say it diverged;
- "●": uncommitted changes to tracked files.

`git::branch_sync` reads it; `DiffCounts::refresh_head` runs it in the background (`heads`),
when the repo's worktrees reload (its git dir changed; a `git fetch` the first time), after a
pull or `StackUpdates`' fetch (`refresh_all`), and every 30 s (`Workspace::watch_heads`, not in
tests), fetching origin every 2 minutes, then recounting the worktrees' "↓N" too.

## Tracked PRs

The PRs and stacks you work on, per workspace, in the sidebar's **PRs** section between Tasks
and Repos, so a stack can be seen and updated as a whole without making a task for it
(`tracked_prs.rs`, no gpui; `Workspace`'s side in `workspace/tracked.rs`, the rows in
`workspaces/prs_section.rs`).

- **What's saved** (`WorkspaceState::tracked_prs`, also in a config workspace's own state): a
  row per single PR or stack, its PRs bottom first, each with its GitHub repo, local repo
  folder, number, URL, head branch and base as last known.
- **Tracked automatically:** the PRs Plex makes or links (the PR panel's Create PR, Create
  stacked PRs, Link as stack; the Task / Chain panels' in-place actions), looked up by branch
  in the background once made (`PrStatuses`), and the PRs picked for a Continue from PR task.
- **Add from GitHub** (the heading's "+", or "Track PRs from GitHub…" in the palette): the PR
  picker on its own over the panels; its Add tracks the PRs picked (a whole stack too).
- **Grouping.** A PR joins the row of a PR it's stacked on or under (its base is the other's
  head branch, same repo), and the rows holding PRs of a stack found on GitHub for one of them
  (`PrStatuses::branch_stack`) become one row with that stack's open PRs. A PR is listed once.
- **A row:** repo · branch (a stack's top branch, the tooltip listing it bottom first), the
  changes where the top branch is checked out, "↓N" + Pull, the PR badge or the stack button
  with its popover, a link to the task whose branch it is (else the worktree it's checked out
  in), its agent, "Update from main", "Ask agent…", and a "⋮" menu: Open PR, Ask agent…,
  Update, Pull, Make a task…, Stop tracking (untrack only: nothing on GitHub or in git
  changes). A click on a row opens its panel (below; also "Open overview" in its menu and
  "PR overview" in the palette); a stack's button expands it to its parts (branch, badge; a
  click opens its PR panel). A PR not checked out here opens on GitHub instead.
- **Ask agent…** (the row's robot button or its menu), for follow-ups too small for a task
  ("address the review comments", "fix CI", "rename X across the stack"): a box under the row
  for the instruction (Enter sends, Esc cancels). Each branch of the row gets a worktree in the
  background: the one it's checked out in, else a new one (`git::checkout_worktree`: fetched,
  fast-forwarded when only behind); a branch still behind origin's (diverged, or uncommitted
  changes) is said in the status bar and the agent is told to merge it first; a failure stops
  there, in the status bar. Then Claude starts in the top branch's worktree (a Claude already
  open there is sent it instead), pointed at its brief (`tracked_prs::ask_brief`, written to
  `asks/` in the workspace's folder): the PR (number, URL, branch) or the stack bottom first
  with each part's PR, branch and worktree and its rules (a change in the lowest branch it
  belongs to, then merged up branch by branch; merges only), pushing never forced, Plex's
  commit style, then the instruction. The row shows its agent (a chip focusing its Claude)
  and, as a task agent's row, what it's doing or "Needs you" with ways to answer. Saved with
  the row (`Tracked::agent`, its worktree): after a restart it's the row's agent again while a
  Claude is open there, and none once that's closed. Asking again while it's open sends the
  instruction to it.
- **Make a task…** (the row's menu): New task's form with the row's PRs picked, as Continue
  from PR does (`Workspace::pick_prs`), for bigger work.
- **Update from main** is the one above on a plan of the row's open PRs
  (`Workspace::tracked_plan`, also in `stack_plans`; one branch for a single PR): the same
  confirm, refusals ("Add a worktree" for a branch not checked out) and progress, shown under
  the row; the button turns to the warning color while the row is behind its base.
- **Its panel** (`tracked_pr_view.rs`, `PanelType::TrackedPr`, one per row by `Tracked::id`,
  saved as `PanelKind::TrackedPr { row }`, closed when the row is untracked; it reads the
  workspace as it draws): repo · top branch, the PR badge or stack button, Open on GitHub,
  Update from / Behind main with its run's progress, "↓N" + Pull; a row per PR bottom first
  (badge, branch → base, title, changes, where it's checked out or "not checked out", icons
  opening its worktree's Diff / Review / Claude / PR panels); its agent (chip, live line or
  "Needs you" with answers, an "Ask agent…" box of its own sending to `ask_tracked`); and
  "Changes": Walk me through, "Generating…" with Stop, then Walkthrough.
- **Its walkthrough** (docs/TASKS.md, "Walkthroughs"), as a task's: each branch gets a
  worktree first, in the background, as for Ask agent (`check_out_branches`; a failure in
  plain words on the panel), then `claude -p` runs in the row's folder
  (`~/.plex/workspaces/<id>/prs/<repo>-pr-<bottom number>/`), whose `status.json` lists its
  PRs as the agents its steps name (its branch, or `#<number>` when that isn't a valid name:
  `tracked_prs::status_json`). Each PR's changes are since the part below (the bottom's since
  its base), with its title and description when looked up. Saved with the row
  (`Tracked::walkthrough`, its page), its panel as `PanelKind::TrackedWalkthrough { row }`;
  the panel's Ask goes to the row's agent with the step's code (one starts if none is open).
- **Merged / closed** rows stay, muted with "Merged" (or "Closed") under them and no Update
  or Ask agent; "Remove merged" on the heading untracks those. Nothing is removed on its own.

## Not done

- Choosing among several templates in a `pull_request_template/` folder (the first is used).

- GitHub Enterprise hosts (only github.com remotes are recognized).
- PRs from forks (head in another repo than the base), reviewers, labels, CI status.
- A worktree switching branch keeps the PR status shown until refreshed.
- Telling whether a stack's PRs were linked on GitHub's website (needs GitHub's stacks API);
  Link as stack confirms it.
