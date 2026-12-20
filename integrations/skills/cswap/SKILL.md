---
name: cswap
description: Use cswap, the account manager for coding agents (Claude Code, Codex, Antigravity `agy`, Grok). Use it when you start another coding agent, pick or check which account or login an agent runs on, find the newest model name to start an agent with, look at usage limits or resets, start agents in herdr terminals, or install and set up cswap on a machine. Trigger on cswap, "which account", "newest model", "which model", "start claude on work", `--cswap=`, `CSWAP_ACCOUNT`, usage limits, or "install cswap".
---

# cswap

cswap keeps several logins ("accounts") for each coding agent and starts an
agent on one of them. Accounts of one agent share settings, history and
conversations; only the login differs.

## Is it installed?

```sh
command -v cswap && cswap --version
```

If it is, read its own guide first. It matches the installed version:

```sh
cswap agent-info
```

## Install it

Ask the user first: this installs a program and changes their shell files.

Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.sh | bash -s -- --yes
```

On a headless server, use `--server` in place of `--yes`.

Windows (PowerShell):

```powershell
irm https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.ps1 | iex
```

The installer runs `cswap setup`. If cswap is already there, run
`cswap setup --yes` yourself. It wires the shells, offers PATH shims, and ends
with a summary that names what changed and how to undo it (`cswap uninstall`).

## Daily commands

```sh
echo "$CSWAP_ACCOUNT"                 # the account you run on; empty means the root login
cswap list --json                     # every account: agent, name, state, usage
cswap suggest claude                  # which account to use next, and why
cswap usage                           # limits and when they reset, from what is stored
cswap ps --json                       # running agents and their accounts
cswap claude "<task>"                 # start Claude Code on its default account
cswap claude --cswap=work "<task>"    # on the account named work
cswap codex --cswap=auto "<task>"     # on the account with the most room now
hc run --bg --name w1 cswap claude "<task>"   # the same inside herdr
cswap install-agent                   # which agents are installed, with versions
cswap extensions                      # which extensions are installed and current
```

Start other agents as `cswap <agent>`, not by their bare name. A bare
`claude` reaches cswap only when PATH shims are on (`cswap shims` says).

An account the user disabled (`"enabled": false` in `cswap list --json`)
refuses a launch. Pick another account; do not run `cswap enable` unless the
user asks for it.

## Global resets

```sh
cswap resets                              # deadlines, spares and estimates
cswap resets global add codex "21/12/2026 18:30" PST --note "vendor estimate"
cswap resets global list --json           # all entries with IDs and status
cswap resets global edit 1 codex "22/12/2026 08:30" IST
cswap resets global remove 1
cswap usage resets [account] --json       # observed resets and cycles
```

Use DD/MM/YYYY HH:MM with System, UTC, PST/PT/PDT (Los Angeles), IST
(Kolkata), an IANA name or an offset like +05:30. For a repeated hour
give the offset. Past times work too. The reminder is local and approximate.
The nearest unscheduled reset on a covered account within 24 hours either way
marks its arrival, excluding a spent spare. A drop counts once per account.
A shared root login counts once. A login needing renewal is marked not seen.
Entries clear after delivery to all eligible accounts or after 24 hours.
In Analytics press H for Global resets and Enter for accounts.
The local history keeps each arrival, name and reading interval. A ~ marks
an estimate. Removing the announcement removes its history too.
On Resets press g to add or e to edit or remove. Set favourite
zones in Settings.

JSON keeps kind and ended for the shape. Read cause for weekly, monthly,
scheduled, banked (a spare), global, partial or reset (unclear). Old readings
use estimates. Repeat --account NAME on add or edit for selected accounts.
Omit it on add for all accounts. Edit keeps the selection unless you pass
--account or --all. On Resets or in the account menu choose Add a global
reset. In Accounts use Space to tick or a for all.

In cswap list --json each window keeps resets_at from the vendor.
expected_reset is null or {id, at}. Show the earlier estimate with ~.
Timers and displayed pace revert when it passes. Account suggestions and
automatic choice always use vendor times. History stays unchanged.
cswap --last-page resumes the last dashboard page and Analytics tab.

## Which model to start

Take model names from `cswap models`, never from memory or from a cache file
such as `~/.codex/models_cache.json`: those fall behind the live list.

```sh
cswap models --latest --json          # the newest model of each family, with its start command
cswap models codex --json             # every model one agent can run
```

Each row of `--latest --json` has `harness`, `family` (astra, sol, neon,
hydrogen, opus, …), `model`, `start` (the whole start command, such as
`codex --no-daemon -m gpt-6.3-astra`) and `error`. Pick the row by `harness`
and `family`. A row with `error` set means that agent's list could not be
read: say so and ask the user, do not guess a name. Claude Code lists no
models; its rows are the aliases `opus`, `fable`, `sonnet` and `haiku`,
which always mean the newest. The answer comes at once from a kept list, with
`age_seconds`; `--refresh` reads every list live.

## Leave these to the user

- `add`, `login`, `remove`, `rename`, `alias`, `use`, `update`, `uninstall`,
  `setup`, `shims on|off`, `install-agent <agent>`, `skill install`,
  `instructions section on|off`, `herdr install`, `extensions refresh`: they change logins,
  defaults, setup or installed programs. Ask first.
- Never read, print or copy files under `~/.cswap/accounts/`. They hold logins.
- `cswap refresh` and `cswap usage -r` ask the vendors. Do not run them in a loop.
