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

- **No open PR** (`gh pr list --head=<branch> --state=open`): a form with title (the task's
  title for a task agent, else the subject of the branch's only commit since the default
  branch, else the branch name), the branch to merge into (the default branch), the
  description (a task agent's work summary) and Draft. Create pushes if needed, then
  `gh pr create --repo= --head= --base= --title= --body-file=- [--draft]` with the body on
  stdin, and shows the PR.
- **Open PR**: its number (opens it in the browser), state and branches, with its title and
  description editable. "Update description" runs `gh pr edit <n> --repo= --title=
  --body-file=-`, then reloads; "Reload from GitHub" drops edits.

Values go as `--flag=value`, so a title starting with `-` can't be read as a flag. Failures
show in the panel and in the status bar.

## Not done

- GitHub Enterprise hosts (only github.com remotes are recognized).
- PRs from forks (head in another repo than the base), closed / merged PRs (only an open PR
  is found; otherwise the form shows), reviewers, labels, CI status.
