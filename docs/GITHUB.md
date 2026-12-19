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

Agents often touch many files with doc / comment-only edits while the real logic change is
small. A task agent's branch `X` can be split into two stacked PRs so reviewers focus on the
logic: `X-core` (the logic changes) into the default branch, and `X-docs` (the docs and
comments) into `X-core`. Only task agents' branches: the stack is saved with the agent
(`TaskAgent::stack`), and a plain worktree has nowhere to keep it.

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
prompt on stdin), asking for a JSON object of id → `"logic"` / `"docs"`. The answer is read
defensively (`stack::parse_sides`): the outermost `{…}` in it (prose or a fence around it is
fine); a missing, unknown or malformed entry is logic, as is everything when Claude fails (the
panel says so; hunks can still be moved by hand). Hunks are cut to 60 lines and 150 KB in
all in the prompt; ones past that stay logic.

**Adjusting.** Above the hunks, the panel draws the stack it makes from the base up: the base
branch, `X-core` on it (1. Logic PR, merges first, into the base), `X-docs` on that (2. Docs &
comments PR, on top, into `X-core`). The hunks are in two tabs, Logic and Docs & comments, each
with its hunk and file counts, grouped by file, each line colored as in the diff panel (a
`uniform_list` of the shown tab's rows). "→ Docs" / "→ Logic" moves one hunk (on its `@@`
row) or all of a file's hunks on that side (on the file's row), from either tab. Nothing is
made before Split.

**Building (no checkout, no conflicts).** `X` and its worktree are never checked out,
rewritten or touched, nor is the real index; all git calls are separate args in the
background:

1. A temporary index (`GIT_INDEX_FILE` in its own temp dir, removed after): `read-tree
   <merge-base>`, then `apply --cached` of a patch of the logic hunks only (`stack::patch`:
   each file's header once, its chosen hunks with their new-side starts moved for the hunks
   left out above them), `write-tree`.
2. `X-core` = `commit-tree <that tree> -p <merge-base>`.
3. `X-docs` = `commit-tree X^{tree} -p X-core`: its diff against `X-core` is exactly the docs
   hunks.
4. `update-ref` both branches.

Both sides need a hunk (an empty PR can't be made). **Uncommitted changes in `X` are refused**
("commit them first"): the stack is built from the branch's commits only, so it never
publishes work the agent hasn't committed, and `X-docs` matches `X`'s commit exactly.
Untracked files aren't part of the branch and are ignored.

**PRs.** After Split, the PR panel opens on the stack instead of the branch's own PR (a split
branch is reviewed as its parts; the whole-branch PR isn't offered). The stack view lists the
base branch, then each part bottom first, indented on the one below: "1. Logic PR", its
`branch → what it merges into · merges first / on top`, its PR badge (a link) once made, its
title (prefilled with the task's title and "(logic)" / "(docs & comments)", then GitHub's) and
its description, collapsed until shown; shown, it toggles between the raw text box and the
Markdown preview (`markdown_view`, as the plain PR form's). Generate per part describes the
part's own changes (`github::branch_changes` from its branch since what it merges into: `X-core`
for the top one), with one shared instructions box. **Create stacked PRs** pushes the parts that
have no PR yet with `--force-with-lease` (to the GitHub remote, `origin` first), runs `gh pr
create --head=<part> --base=<part below, or the base branch>` for each, bottom first, then links
all of them (below). Once made, each part has Update (its title and description) and "Reload
from GitHub". Each part's PR number and URL are saved with the stack; its status is looked up
per branch (`PrStatuses::get_branch`, `github::named_branch_pr`) and shown as badges on the
agent's row and the worktree's sidebar heading (muted with the saved number until looked up).
An unsplit branch's PR panel is the plain form / PR, with "Split into stacked PRs" for a task
agent.

**Linking as a stack on GitHub.** GitHub has native stacked PRs (public preview, on github.com
and GHEC): chained PRs (each based on the one below) show as plain PRs until linked into a
stack. A linked stack shows as one on GitHub, evaluates every PR's branch protection and CI as if
it targets the stack's base, merges as a unit up to a chosen PR, and **rebases the rest of the
stack itself once the bottom PR merges** (a "Rebase stack" button when it's not linear). Plex
links with GitHub's CLI extension (`gh extension install github/gh-stack`, needs gh 2.90.0+ and
Git 2.36+): after the PRs exist it runs `gh stack link <bottom PR URL> <top PR URL>` (separate
args, in the background; URLs rather than numbers, since a bare number can name a stack, and a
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
for stacks saved before) and shown as "Linked as a stack on GitHub". Linking on GitHub's website
instead isn't seen by Plex; Link as stack then just confirms it.

**Re-split.** After the agent made more changes, Re-split (the PR panel, or the agent's row
again) reloads the hunks. Hunks already sorted keep their side, matched by file path + a hash
of their content (`Hunk::key`, FNV-1a over the path and the hunk without its `@@` line, so
moved line numbers don't matter): the saved assignment, and what's on screen when reloading.
Only new or changed hunks go to Claude. Split then rebuilds both branches from `X`'s current
commit and force-pushes (`--force-with-lease`) the parts that have a PR; their PRs update. A
linked stack stays linked (GitHub links PRs, not commits, and the rebuilt parts are linear:
`X-docs` on `X-core`). If GitHub rebased the stack itself since ("Rebase stack"), the lease
refuses the push, as the remote branches moved: fetch, then re-split.

**After the bottom PR merges.** GitHub retargets the top PR to the default branch when the
bottom one merges and its branch is deleted. After a regular merge, `X-core`'s commit is in the
default branch, so the top PR shows only the docs. After a **squash merge** it isn't: the top's
history still has the pre-squash `X-core` commit, so its PR would show the logic changes again
(and may conflict). So once the part below is merged, the top part's panel offers
**Restack**: fetch the base branch, `merge-tree --write-tree --merge-base=X-core
<origin/base> X-docs` (the top's own changes merged onto the new tip, no checkout; a conflict
is an error saying to re-split or rebase by hand), `commit-tree -p <origin/base>`,
`update-ref`, force-push with lease, and `gh pr edit --base=<base>` in case GitHub didn't
retarget it (the bottom branch wasn't deleted). Re-split isn't meant for after a merge: use
Restack. **Only for a stack that isn't linked**: GitHub rebases a linked stack's top PR itself
after the bottom one merges, and Restack would race it with an older
`X-docs` (the lease would refuse its push anyway); the stack view says GitHub does it instead.

The saved stack is a list of parts (each with its branch, side and PR) plus the hunk
assignment, so more layers can come later; two for now.

## Not done

- Choosing among several templates in a `pull_request_template/` folder (the first is used).

- GitHub Enterprise hosts (only github.com remotes are recognized).
- PRs from forks (head in another repo than the base), reviewers, labels, CI status.
- A worktree switching branch keeps the PR status shown until refreshed.
- Telling whether a stack's PRs were linked on GitHub's website (needs GitHub's stacks API);
  Link as stack confirms it.
