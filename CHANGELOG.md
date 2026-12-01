# Changelog

What changed in each cswap release. Releases before 1.6.0 are listed on the
[GitHub releases page](https://github.com/sidhanthapoddar99/claude-swap-rs/releases).

## Unreleased

- Settings has a Permissions tab for folder trust, start mode and sandbox for each agent. The start mode and sandbox pickers show choice descriptions, safety levels, model review, and the defaults read from agent config files.
- The pickers set the required sandbox when you choose Antigravity’s Auto mode or Codex’s automatic approval review.

## 1.6.0

### Antigravity is a full agent now

- Antigravity is no longer marked experimental.
- Every model group shows its own limits. Gemini and the Claude & GPT group (Claude Opus, Claude Sonnet) each show a weekly and a five-hour limit, on the Usage page, on each account's card and in `cswap usage`.
- Each account lists which models are in each group. Press `m` on the Accounts or Usage page to see the lists in full.
- A limit that has not started yet shows as unused, with no reset time.
- Auto-pick and the "use next" suggestion go by Gemini's limits. A full Claude & GPT group no longer stops cswap from picking that account for Gemini work.
- herdr switch, restart, save and restore resume an Antigravity conversation by its ID.
- Antigravity has no spare resets and doesn't report its plan to command-line tools, so cswap shows neither.

### Session defaults for every agent

New rows for each agent under **Settings → Harness** on the dashboard. All of them are off unless you turn them on, so a launch is unchanged until you do.

- **Start in**: the permission mode a session starts in, such as accept edits, auto, plan, or skip all checks. The modes that turn checks off say so.
- **Sandbox**: the sandbox a session runs in, where the agent has one. For Codex that is read-only, workspace-write or full access. Antigravity and Grok have their own sandboxes, and Claude Code gets one through its session settings.
- **Trust the folder it starts in**: the agent no longer stops to ask whether it may trust a new folder, such as a fresh worktree. This matters for agents that herdr starts with a task, which used to wait on that question. Turn it on only if you trust what is in any folder you start that agent in.
  - Claude Code saves the trust in the cswap account it starts on. Claude's root login is left alone.
  - Codex, Antigravity and Grok get it for that session only, so cswap writes nothing into `~/.codex`, `~/.gemini` or `~/.grok`.

A flag you type yourself always wins over a default. Agent subcommands such as `codex login` or `agy models` get no defaults. herdr keeps a session's mode and sandbox when it switches, restarts or restores it.

### Sturdier

- One account file that cswap can't read no longer stops every agent from starting. cswap skips that account with a warning, and every other account and agent still starts.
- A cswap version that meets a limit type it doesn't know yet, such as one written by a newer cswap, reads it as a plain limit instead of failing. 1.6.0 also saves its new limits in a form 1.5 can read.
- Settings files that cswap merges for a session are written privately (mode 0600) and passed by path, so their contents never show in a process list or in herdr's save. Files older than 30 days are cleaned up.
