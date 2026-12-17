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

## Not done

- Choosing among several templates in a `pull_request_template/` folder (the first is used).

- GitHub Enterprise hosts (only github.com remotes are recognized).
- PRs from forks (head in another repo than the base), reviewers, labels, CI status.
- A worktree switching branch keeps the PR status shown until refreshed.
