<h1 align="center">cswap</h1>

<p align="center">
  <b>One place for the accounts of your coding agents.</b><br>
  Claude Code · Codex · Grok Build · Antigravity
</p>

<p align="center">
  <a href="https://github.com/sidhanthapoddar99/claude-swap-rs/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/sidhanthapoddar99/claude-swap-rs?color=8b7cf6"></a>
  <a href="https://github.com/sidhanthapoddar99/claude-swap-rs/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/sidhanthapoddar99/claude-swap-rs/actions/workflows/ci.yml/badge.svg"></a>
  <a href="LICENSE"><img alt="MIT license" src="https://img.shields.io/badge/license-MIT-3fb950"></a>
  <img alt="Linux, macOS and Windows" src="https://img.shields.io/badge/platform-Linux%20%C2%B7%20macOS%20%C2%B7%20Windows-4f8ef7">
  <img alt="Written in Rust" src="https://img.shields.io/badge/built%20with-Rust-d97757">
  <a href="#herdr"><img alt="herdr layout included" src="https://img.shields.io/badge/herdr-layout%20included-e8a48c"></a>
</p>

<p align="center">
  <a href="#install">Install</a> ·
  <a href="#five-minute-tour">Tour</a> ·
  <a href="#the-dashboard">Dashboard</a> ·
  <a href="#herdr">herdr</a> ·
  <a href="#commands">Commands</a>
</p>

<p align="center">
  <img alt="The cswap dashboard: what to use next, and every account at a glance" src="docs/img/overview.webp" width="900">
</p>

One place for the accounts of your coding agents: **Claude Code**, **Codex**, **Grok Build** and **Antigravity** (`agy`).

- Keep several logins per agent, each under a name you choose, and start any of them with one flag: `claude --cswap=work`.
- See every account's weekly limits, when each resets, and which resets you still hold.
- Get told which account to use next, so a week that is about to reset is not wasted.
- Settings, history, skills and plugins are shared by every account of an agent. Only the login differs.

`cswap` is a single Rust binary for Linux, macOS and Windows. Starting an agent through it adds a few milliseconds and no network call. The agent then runs as itself: cswap replaces its own process with the agent's, so signals, exit codes and the terminal are the agent's own.

| Usage: every limit of every account | Accounts: one account in full |
| --- | --- |
| ![The Usage page](docs/img/usage.webp) | ![The Accounts page](docs/img/accounts.webp) |
| **Resets: what resets when, and the resets you hold** | **Integrations: cswap inside herdr** |
| ![The Resets page](docs/img/resets.webp) | ![The Integrations page](docs/img/integrations.webp) |

The pictures are drawn by the dashboard itself with made-up accounts; `scripts/shots.sh` makes them again.

## Install

**Linux and macOS**

```bash
curl -fsSL https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.sh | bash
```

**Windows** (PowerShell)

```powershell
irm https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.ps1 | iex
```

Both download the latest release, check its SHA-256 and install the binary. Then they run `cswap setup`, which asks a few questions, each with a recommended answer:

- **Shells.** It finds bash, zsh and fish (on Windows, your PowerShell profile) and offers to add the one line that makes `claude`, `codex`, `agy` and `grok` go through cswap. Recommended: yes.
- **Agents.** It lists the agents that are not installed, with the vendor's own install command for each, and installs the ones you name. Recommended: none, unless you name them.
- **PATH shims.** So that agents other programs start, such as herdr, go through cswap too. Recommended when herdr is on the machine.
- **The cswap skill.** A link in each installed agent's skills folder, so your agents know how to use cswap. Recommended: yes.
- **Background usage.** A scheduler that collects quota samples while the dashboard is closed. Recommended: yes.

It ends with a summary of what changed. `cswap uninstall` undoes all of it, except agents it installed.

One command, no questions:

```bash
curl -fsSL https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.sh | bash -s -- --yes
curl -fsSL https://raw.githubusercontent.com/sidhanthapoddar99/claude-swap-rs/main/install.sh | bash -s -- --server --agents claude,codex
```

`--yes` takes every recommended answer. `--server` does the same for a machine with no screen, and leaves out the dashboard hints. `--agents claude,codex` also installs those agents. `install.sh` also takes `--no-modify-rc` (leave the rc files alone) and `--dir <path>`. `install.ps1`, saved to a file, takes `-Yes`, `-Server`, `-Agents <list>`, `-NoProfile`, `-NoModifyPath` and `-Dir <path>`.

Run `cswap setup` again at any time. What is done already is left alone.

**Install the agents**

```bash
cswap install-agent             # each agent, installed or not, with its version and command
cswap install-agent claude      # install Claude Code, or update it
```

cswap runs each vendor's own installer, never a download of its own. It shows the exact command and asks first. The command runs in your terminal, and then cswap checks `<agent> --version`. An agent that is already installed gets its own update command, such as `claude update`, so an install made another way (npm, brew) updates the way it was made. In the dashboard: **Settings, Harness tab**, the **Installed** row of each agent.

| Agent | Linux and macOS | Windows (PowerShell) | Update | Source |
| --- | --- | --- | --- | --- |
| Claude Code | `curl -fsSL https://claude.ai/install.sh \| bash` | `irm https://claude.ai/install.ps1 \| iex` | `claude update` | [docs](https://code.claude.com/docs/en/setup) |
| Codex | `curl -fsSL https://chatgpt.com/codex/install.sh \| sh` | `irm https://chatgpt.com/codex/install.ps1 \| iex` | `codex update` | [docs](https://learn.chatgpt.com/docs/codex/cli) |
| Antigravity | `curl -fsSL https://antigravity.google/cli/install.sh \| bash` | `irm https://antigravity.google/cli/install.ps1 \| iex` | `agy update` | [docs](https://antigravity.google/docs/cli) |
| Grok Build | `curl -fsSL https://x.ai/cli/unified/install.sh \| bash` | `irm https://x.ai/cli/unified/install.ps1 \| iex` | `grok update` | [docs](https://docs.grok.com/build/agents-window/help/getting-started/install.md) |

The Gemini CLI is not one of cswap's agents. Antigravity (`agy`) is.

**The cswap skill**

```bash
cswap skill            # where it is linked
cswap skill install    # link it for every installed agent, after asking
cswap skill remove     # remove the links
```

The skill ([integrations/skills/cswap/SKILL.md](integrations/skills/cswap/SKILL.md)) tells an agent when to use cswap, how to check it is installed, how to install it, and the daily commands. So an agent that has it can set cswap up on a new machine by itself, once you say yes. cswap keeps the skill in `~/.cswap/skills/cswap`, and each agent gets a link to that folder, so a newer cswap brings the newer text to every agent:

- Claude Code: `~/.claude/skills/cswap`
- Codex and Grok Build: `~/.agents/skills/cswap` (both read that folder)
- Antigravity: `~/.gemini/config/skills/cswap` (its CLI, app and IDE read it)

A link is made only for an agent that is installed and has its folder. Anything else already called `cswap` in a skills folder is yours and is left alone.

**From source**

```bash
cargo install --git https://github.com/sidhanthapoddar99/claude-swap-rs
```

**Update**

```bash
cswap update          # install the latest release and refresh installed extensions
cswap update --check  # only look
cswap extensions                      # show which extensions are installed and current (--json)
cswap extensions refresh              # refresh changed extensions already installed
cswap extensions refresh --json       # report each extension as JSON
```

cswap checks for a release at most once every 24 hours and leaves installation to you. Turn automatic checks off in Settings or with `CSWAP_NO_UPDATE_CHECK=1`. In **Settings → General → Updates**, select **Check for updates now**, then **Install update** when a release is available. Restart the dashboard when the install finishes.

After `cswap update`, the new binary refreshes the herdr layout, skill, usage scheduler and PATH shims that are already installed. Running `cswap update` on the latest version also checks those extensions. The Linux and macOS installer refreshes them when replacing an existing installation in its target directory. New shells pick up the current shell integration when they start.

If an extension fails to refresh, the binary update still succeeds. Run `cswap extensions refresh` to retry, including after installing the binary another way. **Refresh extensions** in Settings shows the same per-extension report.

### Shell integration

With it, the plain commands `claude`, `codex`, `agy` and `grok` go through cswap. Without it, type `cswap claude`, `cswap codex` and so on.

The easy way is the dashboard: **Settings, Shell tab**. It lists the shells on your machine with the agents each one wraps and the ones it does not. Press Enter on a shell, tick the agents, and save. cswap stores the list, and adds one line to that shell's rc file if the line is not there yet. Unticking an agent unwraps it. Open a new terminal to see the change.

By hand, the line is:

```bash
eval "$(cswap shell-init zsh)"        # ~/.zshrc; use bash in ~/.bashrc
cswap shell-init fish | source        # ~/.config/fish/config.fish
```

```powershell
Invoke-Expression (& cswap shell-init powershell | Out-String)   # $PROFILE
```

The line is the same whichever agents you wrap: `cswap shell-init <shell>` prints a wrapper for each agent ticked for that shell, and a shell you never chose for wraps every installed agent. cswap cannot find PowerShell's profile by itself. When the Windows installer has told it where the profile is, it writes the line there; otherwise it shows you the line to add.

`command claude` skips the wrapper. With a PATH shim on for that agent it still reaches cswap; `claude --cswap=root` is the agent's own login either way.

### PATH shims

Optional, and off until you turn it on. Linux and macOS.

Shell integration works where you type. A program that starts `claude` itself never reads your rc file: herdr running `hc run claude "<task>"`, a script, an editor, another agent. It finds the real binary on `PATH` and the agent runs on its root login. A shim closes that gap.

```bash
cswap shims on            # a shim for every installed agent
cswap shims on claude     # only for Claude Code
cswap shims               # where they stand in this environment
cswap shims off           # remove all of it again
```

Or in the dashboard: **Settings, Shell tab, PATH shims**.

What turning it on does, and nothing more:

- It makes a link named after each agent in `~/.cswap/shims`, pointing at cswap. Started under an agent's name, cswap runs that agent on the account the [usual order](#starting-agents) gives, and finds the real binary further along `PATH`.
- It adds two lines, a comment and one `PATH` line, at the end of your login files (`~/.profile`, `~/.zprofile`, `~/.bash_profile`: the ones that exist, and your login shell's own). The line puts `~/.cswap/shims` first on `PATH`.
- `cswap shell-init` puts the folder first again in every shell that loads it, after whatever your rc file added to `PATH`.

When it takes hold: a new terminal sees it at once if its shell loads cswap; every other program sees it after your next login. herdr keeps the `PATH` it started with, and after a reboot it may be started by something whose `PATH` has no shims. An agent herdr then starts by its bare name runs on the root login. `cswap herdr path` says whether that is so, and `cswap herdr path --fix` puts it right: it restarts herdr's core with the core's own environment and the shims folder first, and running programs keep running. The cswap layout in herdr does that by itself: it asks `cswap herdr path --auto` when it starts and every ten minutes, and tells you when it restarted the core. A restart that did not help is not tried a second time. **herdr keeps to cswap** on the dashboard's Settings page, under Shell, turns that off, and then the layout only tells you. The dashboard offers the fix under Integrations too. By hand it is `hc server restart --fresh` in a terminal outside herdr.

While an agent has a shim it runs through cswap in every shell, so its tick in the shell table is locked. The per-shell lists are kept and count again when the shim goes. The line in your rc file stays: it is what keeps the shims first in that shell.

`cswap shims off` removes the links, the folder and the lines, and deletes a login file only if cswap made it and nothing else is in it. If you delete cswap by hand instead, a link to nothing is skipped by every `PATH` search, so the real agent starts as before.

Good to know:

- `cswap shims` and the Health page say, for the environment they run in, whether a bare launch reaches cswap, and name the program that comes first when it does not. With herdr running they also ask herdr which program it would start, so you can see when it still has the old `PATH`.
- With herdr on the machine and the shims off, the Health page says that agents herdr starts by a bare name skip cswap.
- A program started by its full path (`/usr/bin/claude`, `~/.local/bin/claude`) skips the shim.
- If your own `claude` is a script that runs `claude` from `PATH`, it would call the shim back for ever. cswap stops after four turns and says so. Set the real binary in Settings, or `CSWAP_CLAUDE_BIN`.

## Five-minute tour

```bash
cswap                     # open the dashboard on Overview
cswap --last-page         # resume the last page and Analytics tab
cswap add claude work     # add a Claude account named "work", then sign in
cswap add codex vps --remote  # sign in with a browser on another device
claude --cswap=work       # start Claude Code on it
claude                    # start it on its root login, as before
cswap use claude work     # make "work" the default: a plain `claude` starts there"
cswap suggest             # which account to use next, and why
```

Nothing changes until you add an account. The login you already have in `~/.claude`, `~/.codex`, `~/.gemini` or `~/.grok` is that agent's **root login**. cswap shows it on its own page, reads it and never writes to it.

## Accounts, root logins and the default

There are two kinds of login, and cswap keeps them apart.

- An **account** is a login cswap holds for you. Every account has a **name** (`work`); it is asked for when you add the account and cannot be left empty. An account can also have **aliases**, extra names it answers to. Names and aliases are unique within an agent.
- A **root login** is an agent's own login, the one in `~/.claude` and friends. Each agent has exactly one. It is called `root`, and it is listed on the Root page and by `cswap root`, not among your accounts.

The **default** is a different thing: it is where `cswap <agent>` starts when you name no account. Each agent has one default at most. Out of the box it is the root login. Make an account the default with `d` in the dashboard or `cswap use <agent> <account>`, and the Accounts page puts a ★ before its name; the Overview has a ★ in its DEFAULT column. With auto-pick on (Settings, Harness tab, or `cswap use <agent> auto`) there is no default: cswap takes the best account at every launch.

One login belongs to one account. If you sign a new account in as someone an account of that agent already holds, cswap says so and adds nothing. The one exception is the root login: an account may hold the same login as its agent's root.

### Disabling an account, and the pages that show it

`v` on an account (or **Enable and show in tabs…** in its menu) opens a small dialog. Space or Enter toggles a box, and the change is saved at once:

```
[x] Enable account
[x] Show in tabs
    [x] Overview
    [x] Analytics
    [x] Usage
    [x] Resets
```

Everything is on for a new account and for every account you already have.

The Accounts page shows the same table for the picked account, in an **Enable and show** card above Details, when the screen has room for it whole. On a shorter screen a **Shown** line among the account's facts says the same in a few words.

A **disabled** account is set aside without being removed:

- cswap never picks it by itself. It is not the default, not chosen by `--cswap=auto` or from a list such as `--cswap=a,b,c`, and not a target of `cswap herdr switch`. If it was its agent's default, the default moves to the next enabled account, or to the root login when none is left, and cswap says so.
- A launch that names it is refused: `claude-2 (work) is disabled. Enable it in the dashboard or run: cswap enable claude-2`.
- Its usage is not fetched in the background or sampled. Its history stays on disk.
- The dashboard lists it on the Accounts page only, dimmed and tagged `disabled`. Its page choices are greyed in the dialog and kept for when it is enabled again.
- Agents already running on it go on.

**Show in tabs** picks the pages that list an enabled account. It turns all four on, or all off when all are on, and shows `[-]` when only some are. A page that leaves accounts out of its list also leaves them out of its totals, and says so beside its title, such as `Usage · 2 hidden · 1 disabled`, so its numbers are never partial without a word. A hidden account's usage is still fetched and sampled. The Accounts page always lists every account.

From the command line: `cswap disable <account>`, `cswap enable <account>`, `cswap hide <account> <pages…|all>` and `cswap show <account> <pages…|all>`, where the pages are `overview`, `analytics`, `usage` and `resets`. `cswap list` says which accounts are disabled and which pages leave one out, and `--json` has `enabled` and `hidden_in`. The root logins are always enabled and shown.

To turn a root login into an account, press `c` on the Root page (or run `cswap add <agent> <name>`), name it, and sign in once more. cswap does not copy the root's login into the account. The vendors replace a login's token every time it is renewed, so two copies of one login sign each other out.

**Signing in on a server.** After the name, cswap asks where you want to sign in. **On this device** opens the browser here. **Remotely** shows a link to open on any other device, such as your laptop or phone. Codex and Grok show a code to enter there; Claude Code and Antigravity give you one to paste back. `cswap add` and `cswap login` take `--remote` or `--here` to skip the question.

## How accounts work

Each agent keeps all its state in one directory, and each has an official way to point it somewhere else:

| Agent | Command | Its own dir | Moved with |
| --- | --- | --- | --- |
| Claude Code | `claude` | `~/.claude` | `CLAUDE_CONFIG_DIR` |
| Codex | `codex` | `~/.codex` | `CODEX_HOME` |
| Grok Build | `grok` | `~/.grok` | `GROK_HOME` |
| Antigravity | `agy` | `~/.gemini` | `--gemini_dir=` |

A cswap account is a directory of its own that mirrors the agent's dir with links. Only the login and a few per-machine files are real:

```
~/.cswap/
  settings.json                     cswap's own settings, and the agents each shell wraps
  harness/claude/settings.json      per agent: the default, sync rules
  accounts/
    claude-1/
      settings.json                 name, aliases, identity, plan, last refresh and its data
      config_dir/                   what the agent is pointed at
        .credentials.json           real: this account's login
        .claude.json                real: who it is
        settings.json  -> ~/.claude/settings.json     \
        CLAUDE.md      -> ~/.claude/CLAUDE.md          |  links, made by sync
        projects/      -> ~/.claude/projects           |
        skills/        -> ~/.claude/skills            /
    codex-1/ …
```

If an account's settings file is unreadable, cswap warns on stderr and skips that account. Other accounts stay available, and the dashboard's Health page shows the skipped account.

What follows from this:

- **Install once, use everywhere.** A plugin, skill or MCP server set up under one account is there under every account of that agent.
- **History is shared.** Hit a limit, switch account, resume the same conversation.
- **New files are picked up by themselves.** Sync looks at the agent's dir before every launch, so a file a future version invents is linked without a cswap release.
- **The agent's own login is left alone.** cswap never writes into the agent's own dir, except the one instruction file you choose to share (see [One instruction file](#one-instruction-file-for-every-agent)). Your editor extension and anything else that reads it keep working.

### Sync

Sync runs before every launch and from the dashboard's Sync page. It links whatever is new, drops links whose target is gone, and reports **shadowed** entries: a real file in an account where a link should be, which means the agent wrote something there that is not shared. `cswap sync --repair` moves such files to `~/.cswap/parked/` and puts the link back. Nothing is deleted.

Each agent has a short built-in list of names that stay private (logins, identity, locks, caches). Add your own per agent in Settings.

### One instruction file for every agent

Claude Code reads `~/.claude/CLAUDE.md`, Codex reads `~/.codex/AGENTS.md` and Antigravity reads `~/.gemini/AGENTS.md`. To keep one set of instructions for all of them:

```bash
cswap instructions sync
```

This copies the first of those files that exists (or `--from <file>` with `setup`) to `~/.cswap/instructions.md`, the **main file**, with a backup copy beside it at `~/.cswap/instructions.backup.md`. Then each agent's file becomes a link to the main file. Run it again whenever something is out of step: it links every agent that does not read the main file, in one go. In the dashboard, press `s` on the Instructions page, or Enter on the Health line that offers it. Grok Build has no file of its own: it reads Claude Code's `CLAUDE.md` through its Claude support, so it follows. Accounts follow too, because sync links their instruction file to the agent's.

- **Nothing is deleted.** A real file in the way moves to `~/.cswap/parked/instructions/<time>/` first, even when its text is the same.
- **Edit the main file with any editor.** cswap shows it and edits only its own marked section, when you turn that on (below). The backup copy follows the main file whenever cswap looks at it: in the dashboard, and in `cswap instructions`.
- **An editor that saves over a link.** Some editors replace a link with a plain file when they save. Then that agent reads its own copy. The Health page and the Instructions page say so, and you choose: put the link back (`cswap instructions repair`, the copy is parked) or make that copy the main file (`cswap instructions take <agent>`, the old main file is parked).
- **Per agent.** `cswap instructions unshare codex` gives Codex a plain copy of today's text, and `share codex` links it again.
- **An agent with no folder yet.** An agent that is installed but has never run has no `~/.codex` or `~/.gemini` yet, so it would start without your instructions. `sync` makes the folder and links the file; for one agent, `cswap instructions share agy --create`. cswap makes no folder for an agent that is not installed, because a folder is how it knows an agent has a login.
- **Left alone on purpose.** When an agent's own copy is newer than the main file, `sync` does not pick a side. It names the agent, and you choose with `take` or `repair`.
- **A cswap section, if you want one.** `cswap instructions section on` adds a short block at the end of the main file: what cswap is, `cswap agent-info`, how to start an agent on an account, and what to leave to you. It sits between `<!-- cswap:begin … -->` and `<!-- cswap:end -->`. It is the only text cswap writes into the main file, and only while it is on. The main file is parked before each change. `section update` brings it up to date after a cswap update, and `section off` takes it out. In the dashboard, it is the **cswap section** row on the Instructions page.
- **Codex's budget.** Codex has a 32 KiB instruction budget (`project_doc_max_bytes`). This file counts against it, and a project's `AGENTS.md` files get what is left; Codex cuts those to fit. cswap shows what is left and warns from 28 KiB.

```
cswap instructions                 the main file and who reads it
cswap instructions sync            link every agent in one go, making what is missing
cswap instructions setup           make the main file and link the agents to it   (--from <file>)
cswap instructions share <agent>   link an agent's file to the main file   (--create makes its folder)
cswap instructions unshare <agent> the agent keeps a copy of its own
cswap instructions repair [agent]  put back links that were saved over
cswap instructions take <agent>    make an agent's own copy the main file
cswap instructions restore         bring the main file back from its backup
cswap instructions section [on|off|update]   cswap's own short section in the main file
```

## Starting agents

```bash
cswap claude [args…]            # the default
cswap claude --cswap            # pick from a list
cswap claude --cswap=work       # by name or alias
cswap claude --cswap=2          # by number
cswap claude --cswap=root       # the agent's root login
cswap claude --cswap=native     # the same, in a plain word
cswap --native claude [args…]   # the same as cswap claude --cswap=root [args…]
cswap claude --cswap=auto       # the best account right now
cswap claude --cswap=work,side  # the first of these that is free
cswap start                     # pick the agent, then the account
cswap start --default           # pick the agent, start on its default
```

Arguments after the agent's name go to the agent, including `--help` and `-h`. cswap takes out `--cswap` and `--cswap=…` and applies any session defaults you set on the dashboard.

With the shell integration, `claude` is `cswap claude`, so every line above also works without the `cswap` in front: `claude --cswap`, `claude --cswap=work`.

Which account a launch uses, first match wins:

1. `--cswap=<account>` on the command line
2. `CSWAP_CLAUDE`, `CSWAP_CODEX`, `CSWAP_AGY` or `CSWAP_GROK` in the environment (`export CSWAP_CLAUDE=work` pins one terminal)
3. the agent's default: its `root` login, an account, or `auto`. Set it with `d` in the dashboard or `cswap use <agent> <account>`

cswap sets the variable of step 2 for the agent it starts, so a program that agent runs itself stays on the same account. herdr starts every terminal in the login environment instead, so a sub-agent started with `hc run` begins on its agent's default, whatever account its parent runs on. That holds for every pair of agents: a Codex under a Claude and a Claude under a Claude are treated alike. Name an account with `--cswap=` to put it somewhere else.

One kind of command skips all of this: a command about the installed program itself, `codex update` and `claude update`. It involves no account, and Codex finds its installation under its own home, so on an account's home it fails with "Could not detect the Codex installation method". cswap runs it on the agent's own home, whatever account is the default or is named.

All of this needs the launch to reach cswap. `cswap claude …` always does. A bare `claude` that no shell wraps, as in `hc run claude "<task>"`, reaches it only with [PATH shims](#path-shims) on; without them it runs on the root login.

`cswap agent-info` prints a short guide written for the agents themselves: how to see the account they are on, how to start another agent on it or on another one, and what to leave to you. Point an agent at it, or put the line in its instructions.

An account answers to its name (`work`), its aliases, its key (`claude-2`), its number within the agent (`2`) and its email. `root` is the agent's own login; `native` means the same, and `default`, its name in earlier versions, still works.

An account that is not signed in, for example because the vendor ended its login, still starts when you run it from a terminal. cswap prints one line saying so, and the agent's own sign-in runs on that account and saves the login there, as `cswap login <account>` does. Run by a program or a script, with no terminal to sign in at, the launch stops instead and names both ways out: `cswap login <account>`, or `<agent> --cswap=root` for the agent's own login. `cswap list` and the dashboard read sign-in with the same check as the launch.

`cswap ps` lists the agents that are running and which account each is on.

### Session defaults

Open **Settings → Permissions** to set defaults for each agent. Out of the box, each agent starts with its own permission mode, sandbox and folder trust rules.

- **Start in** sets the session's permission mode. Modes that bypass checks or approve every tool request are labelled in the list.
- **Sandbox** sets the session's access limits. Picking Antigravity's Auto mode enables its terminal sandbox. Codex uses Workspace write during automatic approval review and turns sandboxing off during bypass mode. The sandbox picker marks incompatible options while one of those modes is set. When a Codex mode controls the sandbox, the row shows the sandbox it uses. Your saved sandbox applies again when you leave that mode. A sandbox you name on the command line comes first. For Grok, the picker explains the dashboard shell's `GROK_SANDBOX` override and shows which choice would apply with it unset. Antigravity needs host support to apply its terminal sandbox.
- **Trust the folder it starts in** skips the agent's own folder safety question. Turn this on only if you trust the contents of any folder where you start that agent, including its local hooks and settings. For Claude, cswap saves the choice in the selected cswap account and counts a trusted parent folder. Claude's root login keeps its own trust rules. Codex and Antigravity use trust overrides for the launch. Grok skips the folder trust gate for the whole session.

Click **Start in** or **Sandbox**, or press Enter on the row, to see the choices. Each option shows cswap's name and, dimmed on the right, the agent's own name for it, as its status line or permission menu shows it (for example Claude Code's `⏵⏵ accept edits on` or Codex's `Full Access`). The dot in front says how much the option lets the agent do before anyone checks:

| Dot | Meaning | Examples |
|---|---|---|
| Green | It can only read. | Plan, read-only sandbox |
| Blue | It asks you before edits and commands, or runs only what your rules allow. | Manual, Ask, Deny instead of asking |
| Purple | It writes on its own inside limits, and asks or stops at the rest. | Accept edits, Codex's Ask for approval, workspace-write sandbox |
| Marigold | A model reviews its requests. Also tagged **AI**. | Claude Code's and Grok's Auto, Codex's Approve for me |
| Red | Nothing checks it. | Bypass, Full Access, approve all, sandbox off |

**SB** marks a mode that needs the agent's sandbox. The details under the list explain the option, name it as the agent does, and show the exact flags cswap adds, such as `--dangerously-bypass-approvals-and-sandbox`. Codex's own presets, Read Only, Ask for approval, Approve for me and Full Access, are in the list with the separate approval and bypass modes. Claude Code's list includes Manual with bypass in the Shift+Tab cycle (`--allow-dangerously-skip-permissions`). The picker marks the current choice with a check. Hover over an option or move with ↑/↓ or `j`/`k` to read its details below the list. Enter picks the highlighted option and Esc closes the picker. If your terminal only reports clicks, click once to see the details and again to pick. **Agent default** shows the shared value from the agent's account configs or tells you when accounts differ. Project settings can override that value. Long profile names show both ends when the whole name won't fit. Control characters in profile names appear as `�`.

These settings apply to agent sessions started through cswap, including shell wrappers and PATH shims. Commands such as `codex login`, `claude mcp` and `agy models` keep their own behavior. A mode or sandbox you set on the command line wins. herdr keeps the launch's mode, sandbox, and original settings file path when it switches accounts, restarts, or saves and restores a session. cswap works out automatic folder trust again for the destination account and folder. When a launch needs merged session settings, cswap passes a path to a private file in its cache. Writing a new cache file clears settings cache files older than 30 days that neither herdr save still uses.

## The dashboard

Run `cswap` with no arguments. Keys: `1`–`9`, `I`, `i` and `0` or the arrow keys to move, `Enter` to act, `?` for the Help page. `Esc` steps back: out of a dialog, out of the page, then out of cswap. The mouse works too.

The pages are numbered in the order of the menu, so `1` is Overview; `I` is Instructions, `i` is Integrations and `0` is Settings. `?` opens Help from anywhere, and a second `?` goes back.

| Page | What it shows |
| --- | --- |
| **Overview** | What to use next for each agent, and every account on one line. |
| **Usage** | Every limit of every account, in one box per agent: the plan under the name, then a line per limit with a bar and its pace marker (the use that would just last to the reset, counted from the latest reset of any kind), the percent used, how long until it resets and the date. The short windows of a few hours are listed here too. |
| **Resets** | Global resets show each affected account, its usage and its original vendor deadline. Press `g` to add or `e` to edit or remove. Below the tree are the spare resets you hold with how many and when they expire, when each account's weekly limit resets, and when each plan renews. Every row gives the account, the reset, how long until then, the date, and how much of the account's week is used. Enter on a row, or a second click on it, fades every other account's rows in all three parts, so one account's resets stand out; Enter on it again or Esc shows them all. |
| **Accounts** | Add, sign in, rename, set aliases, remove. The accounts are listed in a box per agent. For the selected account: its facts a line each, then every limit it has with its credits, then the spare resets it holds, then the details that explain them. Enter opens its actions in groups; `d` makes it the default of its agent. |
| **Root** | Each agent's own login and its usage, which account holds the same login, `c` to make an account from it, and `d` to make it the default again. |
| **Sync** | Per account: what is linked, what is private, what is shadowed, and when it was last synced. Enter syncs the selected account, `s` syncs all, and `R` repairs shadowed files: it moves them to `~/.cswap/parked/` and relinks. |
| **Instructions** | The main instruction file in colour, with its size, when it changed and how much of Codex's budget is left; then each agent and its accounts, and whether each reads the main file. Enter on the file reads it all. Enter on an agent shares it, stops sharing, puts its link back or makes its copy the main file, each after you confirm; `R` puts a link back, and `s` links every agent at once, making the main file and missing folders. The **cswap section** row switches cswap's own short block in the main file on or off. Otherwise view only: edit the file in your own editor. |
| **Sessions** | The agents running right now: which account each is on, since when, and in which folder. |
| **Analytics** | Press **H** for **Global resets** and Enter for each account’s arrival. The other five tabs have two blocks. On top, one table of accounts: the first row, **Overview**, is every account together, then each account with its agent, how much of its current limit is used, when it resets, where the pace since its latest reset of any kind lands at the next one (`~`, an estimate, shown once enough of that time has passed), and this computer's tokens and API list value since its latest reset. When the accounts' limits run over different periods, each row names its own (week, month). A stale or expired reading says so instead of a percentage. ↑↓ pick a row; the tabs under it show that pick. One time filter holds for those five tabs: `24hr` (one day, midnight to midnight), `7d`, `30d`, `3mo`, `all`, or `cycle`, the cycle of plan usage going on now. A cycle runs from one reset to the next, whatever the kind: when a week that resets on Friday is given back on Monday, Friday to Monday is one cycle and Monday to Friday the next. ←→, the wheel or a drag on a chart move its window back through time (on Activity, ←→ and the wheel), and `End` comes back to now. Under the filter, on those tabs, is the **cycle table**: the account's cycles, newest first and five at a time, with when each began and ended, how full it got, what it gained, the reset that ended it (`weekly`, `monthly`, `scheduled`, `global`, `banked`, `partial` or `reset`), this computer's tokens and their value, the share of what it sent that came from the cache (`CACHE`), value per point gained, and top model. With Overview picked it has every account's cycles. A double click, or `c` and Enter, filters those tabs to one cycle, and the `cycle` filter shows its dates; another filter, or Esc, leaves it. **Summary**: this computer's tokens and value over that time, their average a day or a week, the busiest day and the top model; for an account, also all its limits. **% usage**: one account's percent used over time as a filled area, coloured by level, with lines at 50% and 80% where the colour turns. Each reset is an upright under its mark: `W` weekly, `M` monthly, `S` scheduled, `G` global, `B` banked, `P` partial, `R` reset, `~` expected global reset, or a number where several fall together. A stretch with no readings is a bright dash with nothing under it, and dots run to a `◇` where the pace lands at the reset, so each reads without colour too. Point at it, or move a crosshair with `,` and `.`, to read the date, the time and the percent, and whether it was measured, is an estimate or is the projected pace. For Overview, a sparkline per account on one time axis, with the average at the end of a cycle and the resets of each kind. **Tokens**: stacked bars a day or a week, by model, account, agent, herdr space or kind of token, with a card that splits the whole range into cache read, cache write, new input and output, each with its value and its share. **Spaces**: tokens and value by herdr space and project folder. **Activity**: a 12-month heatmap with the days of the filter marked, and streaks. On a small terminal the accounts and the cycle table fold into one line each, so the tab keeps the room. Percentages are the account's, from every computer on it; tokens and value are this computer's. A partly unpriced value shows its priced part as a floor, such as `$26,804+`, and a fully unpriced one `?`, never a guess. Keys: ↑↓ for the row, Tab for the tab, `r` for the filter, `c` for the cycle table, ←→ for earlier or later, `w` for day or week, `g` for the grouping, `R` to read the logs again. |
| **Health** | Anything that needs attention: signed-out accounts, two accounts on one login, shadowed files (press Enter on one to repair it), an agent whose instruction file is a copy instead of the link (Enter to choose), agents that do not read the shared instruction file or have no folder yet (Enter links them, all at once or one by one), a missing shell integration. The checks are grouped: cswap, the shells, the PATH shims, then each agent with its accounts, and a group's title says how many of its checks need a look. |
| **Integrations** | cswap inside other programs. One so far: the [herdr](#herdr) layout, with what it adds, whether it is installed, and Enter to install or show it. The layout files ship with cswap. |
| **Settings** | Use `t` and `T` to move between four tabs. General covers theme, refresh and updates. Harness lists account options by agent. Permissions holds folder trust, start mode and sandbox options. Shell shows which agents each shell wraps and lets you change them. |
| **Help** | How to start an agent on an account with every flag, what cswap's words mean, and every key. |

Every bar, percent and countdown sits in the same column on every page. Limit and global reset timers show days and hours (`3d 9h`), then hours and minutes (`4h 25m`) within a day. Under an hour they show minutes alone. The exact date is on the Usage and Resets pages, always as a date such as `Sat 14 Nov`, with the time of day when it is within two days.

The colour of the dot in front of an account's name tells its agent, so the agent is not written again beside the name. The dot stays a dot on every page: the default account of an agent is marked with a ★ on the Accounts page only, and in the Overview's DEFAULT column. The `grey` theme has no colours, so there the agent's command follows the name, except on the Usage page, where each agent has its own box.

The weekly and monthly limits are what every page works with. The Usage page, each account’s Usage card, `cswap usage` and `cswap list --json` also show short limits. Antigravity lists each model group's week and five-hour limit in both places and in `cswap usage`. A window that has yet to start shows zero usage with no reset time. Press `m` on Accounts or Usage to see all the models in each group.

Usage is fetched when the dashboard opens and then in one round every 10 minutes while it stays open (change it in Settings). Each login is asked once per round: a root login that an account also holds takes that account's answer. Two dashboards open at once share the rounds instead of each asking. After a rate limit an account is left alone for half an hour. Nothing is fetched in the background when the dashboard is closed, and starting an agent never fetches.

**Adding an account**: press `a`, pick the agent, type its name, press `Enter`. cswap steps aside and the agent's own sign-in runs in your terminal. When it finishes you are back in the dashboard with the new account. If the sign-in is abandoned, or another account already holds that login, nothing is added.

### Themes

Settings → General → Theme steps through six: `violet` (the one in the picture), `blue`, `green`, `dark` (true black), `grey` (no colour at all: how full a bar is shows as brightness) and `terminal`, which uses your terminal's own 16 colours and so follows the theme you already have. The choice is kept in `~/.cswap/settings.json` as `theme`.

`cswap --last-page` reads the last page and Analytics tab from `~/.cswap/last-page.json`. Navigation saves them immediately. If several dashboards are open, the last one you close saves its page again. Plain `cswap` starts on Overview.

### Spare and global resets

cswap shows the resets an account holds and when they expire. It cannot spend one, and it never calls a vendor route that does. Spend a reset in the agent or on the vendor's site.

Each window in `cswap list --json` keeps its vendor deadline in `resets_at`. An earlier upcoming announcement adds `"expected_reset": {"id": 1, "at": "2026-12-20T00:00:00Z"}`. Otherwise `expected_reset` is `null`.

An announcement covers every account of the agent by default, including accounts added later. To choose individual accounts, repeat `--account` on add or edit. Edit keeps the existing selection if you omit it. Use `--all` to return to every account. Renaming an account keeps its selection. Removed accounts disappear from the list.

```sh
cswap resets global add codex "21/12/2026 18:30" PST --note "Vendor estimate"
cswap resets global list --json
cswap resets global edit 1 codex "22/12/2026 08:30" IST --account work --account side
cswap resets global edit 1 codex "22/12/2026 08:30" IST --all
cswap resets global remove 1
```

Use **DD/MM/YYYY HH:MM** and a zone. System follows the computer. PST, PDT and PT follow Los Angeles, including summer time. IST means Kolkata. UTC, IANA names such as Europe/Berlin and offsets from −12:00 to +14:00 such as +05:30 also work. For an ambiguous abbreviation give the city. Choose another time for a skipped hour or give the offset for a repeated one. Past announcements work too. Edit keeps the note unless you pass `--note`, with `--note ""` to clear it.

On Resets, press **g**, click **+ Add a global reset** or select it with the arrows and Enter. The same action in an account’s Usage menu starts with that account selected. In **Accounts**, move with ↑ ↓ and tick a name with Space, or click it. Press **a** or click **All accounts** for every account. The form starts at the current time in the last zone used, initially System. Tab and ← → move between fields. Use ↑ ↓ or the wheel to change a value, type digits or type a zone directly. **Settings → General → Reset time zones** takes a comma-separated list. Check the system and UTC times, then press Enter. Click a reminder or press **e** to edit one. In Note and Zone, Delete erases the last character. In other fields, Del then **y** removes the reminder. Cancelling removal returns to the draft.

The Resets page tracks each account separately. The nearest unscheduled reset within 24 hours on either side of the promise counts, unless a spare was spent. As accounts receive the reset, the tree shows which are still waiting. One drop cannot count for a second announcement on that account. The earlier promise keeps the match.

The announcement clears after at least one arrival, once every eligible account has received it. Otherwise it stays overdue until 24 hours after the promised time. Accounts count when enabled, signed in and observed. A separate root login counts as **root**. A root login shared with a managed account counts only once. A login that needs renewing is marked **not seen**. It counts again if renewed while the promise is open. A temporary network failure leaves the account waiting.

In **Analytics**, press **H** or click **Global resets**. This tab shows all announcements, independently of the account and time filters. Waiting entries appear first. The summary counts complete announcements and uses the final account’s arrival for each. With two or more completed resets it shows their average signed difference. On wide screens each row shares the same scale. The center line is the promised time. A mark to the left means early and one to the right means late.

Use ↑ ↓ or the wheel, then Enter, or click a row to see each account, when the reminder was added and the original time zone. The main times use the system zone. A **~** marks an estimate. The details show the readings around it. The dashboard and background sampler save the first observed match and account name in `~/.cswap/global-resets.json`. History survives renamed or removed accounts and pruned readings. Changing the promised time rechecks the readings still available. Removing the announcement removes its history too. Older versions can read the file, but editing announcements with an older version can discard saved arrivals.

`cswap resets global list` includes the history. Its `--json` output includes `state`, `arrived`, `delta_seconds` (negative means early), and the individual `arrivals` with names and reading bounds. The most recent arrival is shown for a partial reset too. `waiting` lists outstanding accounts. Once closed, `missed` lists accounts that never received it. When present, `unseen` lists accounts whose login needs renewing. `accounts` holds the selected account keys or `null` for all. `account_names` lists current names for accounts in the result.

For each covered limit, the earliest upcoming announcement before the vendor deadline moves the displayed end to that estimate, marked **~**. The start stays put. Bars, warnings and Analytics projections use this shorter time, including on five-hour limits. When the estimate passes, the next eligible announcement or the original deadline applies. Past cycles and stored readings stay unchanged. Suggestions and automatic account choice always use the vendor deadline.

### Background usage and reset history

```sh
cswap usage sample [--quiet] [--json]
cswap usage service on
cswap usage service off
cswap usage service status
cswap usage resets [account] [--json [--cache-pct]]
```

`usage sample` checks which signed-in accounts are due and fetches those accounts in one round. The dashboard and manual refreshes also save a sample whenever a fetch succeeds. Each sample holds the vendor's account-wide usage percentage, reset deadlines and credits where reported. It keeps every reported window, including model or feature limits.

Settings → General → Usage sets the normal interval (15, 30 or 60 minutes, default 30), the near-reset interval (5, 10 or 15 minutes, default 10), and how far ahead of a weekly reset to use it (3, 6, 12 or 24 hours, default 6). The corresponding settings are `usage_sample_minutes`, `usage_near_reset_minutes` and `usage_near_reset_hours`. `history_days` defaults to 365. Samples live in `~/.cswap/usage/samples/`, and old history files are still read. The sampler also imports new rate-limit observations from Codex rollout logs when it can identify which account owns the session directory. It reports shared directories it skipped.

`usage service on` starts a five-minute scheduler using a systemd user timer on Linux, a launchd agent on macOS, or a scheduled task on Windows. If the Linux user manager is unavailable, cswap prints a line for `crontab -e`. The Settings service row shows its state. Enter switches it on or off. `usage service status` also shows the last background sample.

`usage resets` shows the time bounds for each detected reset, its likely cause and how much quota was used beforehand. It also shows each cycle, from one reset to the next of any kind, as the Analytics page does: how it ended, its peak, last reading and sample count, and last the one going on now. In the JSON, `cycles` has closed cycles only, each with its `end` and, in `ended`, the `kind` of the reset that ended it: `scheduled`, `early`, `restored`, `partial` or `reset`. The new `cause` on resets and closed cycles gives the display label. `open_cycles` has the one going on now of each limit. With `--cache-pct` each cycle also has `cache_pct`: how much of what this computer sent on the account in that time came from the cache, in percent, or `null` when its logs have nothing sent then. It reads the agents' logs, so it can take a few seconds. A long gap makes a cycle incomplete. If a whole cycle passes between samples, its usage is unknown.

At the vendor’s deadline the cause is **weekly**, **monthly** or **scheduled** for another period. cswap looks for the closest reported spare balances up to 12 hours either side of the readings that show the reset. It compares grants by expiry, counting non-expiring grants separately. An unreadable grant list leaves spending unknown. A drop in a still-valid group means **banked** when it can be traced to one event. Several limits can share that event if each drops once, their time ranges overlap and any exact times agree within two minutes. Otherwise the spend is unclear. A matching announcement or a full reset with confirmed intact spares means **global**. Inconclusive full resets say **reset**. Without a pair of reported balances, a new window before the deadline suggests **global** and a full return within the window suggests **banked**. These are estimates. A smaller drop stays **partial**, or **reset** when a gap hides how much came back, unless a spent spare or announcement explains it. Old samples and settings load directly.

### Which account to use next

The suggestion follows one idea: use what you would otherwise lose. An account whose week resets soon with room left goes first, and so does a cancelled plan with days left. An account that is at its limit, signed out, or whose plan has ended goes last. `cswap suggest` prints the ranking with the reason for each line, and `--cswap=auto` uses the top one.

## herdr

[herdr](https://herdr.dev) keeps coding agents in terminals that stay alive. cswap ships a layout for it, called `cswap`, that puts your accounts where you start and watch agents:

<p align="center">
  <img alt="The cswap layout in herdr: each agent's account in the list, two agents selected, and the menu that moves them to another account" src="docs/img/herdr.webp" width="900">
</p>

| Where | What you get |
| --- | --- |
| **+ menu** | Every agent has an arrow that opens its accounts, with how much of each is used. Pick one and the agent starts on it. "Best available" lets cswap choose. |
| **Right-click an agent** | **Rename…** names it as you name a tab: herdr asks for the name, and the tab and the row both show it. A sub-agent's name is kept by the layout and shown on its row only. **Switch account** shows the account it runs on and moves it to another one: the agent stops and starts again there, in the same conversation. **Add sub-agent…** opens the + menu and starts your pick under that agent, which is told about it. **Restart agent** stops it and starts it again on the same account and conversation, so an update takes hold. Both ask first when sub-agents of that agent are still working, because a report they send meanwhile would be lost. |
| **Ctrl+click agents** | Select several (Cmd+click on a Mac), then right-click one of them: move them all to one account, restart them, or close them all, one after the other. Switching needs agents of one kind; an agent in the middle of a turn, or with sub-agents at work, stays where it is. |
| **Panes** | The top bar has no tabs: the agents list shows every terminal instead, agent or not. A shell, leaf or a dev server is a row of its own, named, pinned, hidden and dragged like an agent, and **End terminal…** in its right-click menu ends it. Right-click an agent, **Show on the right** or **Show below**, to put it beside the pane you are on. A pane's **✕**, or **Hide** in the right-click menu, hides any terminal: the pane goes, it keeps running and stays greyed under its space. **Unhide** gives it a tab again. The eye icon beside ⇄ leaves hidden terminals out of the list. A mod's panel closes as before. |
| **Agents list** | A **+** on each space's header opens the + menu, and the agent or terminal you pick starts in a new tab in that space. The ⇄ icon beside the sort icon shows each agent's account in place of its time and status. Click it again to go back. |
| **Sidebar** | **cswap**, between Settings and Add machine, opens this dashboard in a popup over the window, on its Usage page. |

A sub-agent starts on the default of its agent unless you pick another account, from the menu or with `--cswap=`. Agents mostly type the bare `hc run … claude "<task>"`, which herdr starts without cswap, on the root login: turn [PATH shims](#path-shims) on and that goes to the default too. The Health page warns while herdr is here and the shims are off.

The picture is a drawing with made-up names. cswap bundles the layout files from [`integrations/herdr/`](integrations/herdr), so it can install or refresh them offline.

```
cswap herdr install            install the layout into ~/.config/herdr-app
cswap herdr install --show     the same, then switch the running herdr to it
cswap herdr status             whether it is installed and current
```

Or open the dashboard's **Integrations** page (`i`) and press Enter. An install writes only `layouts/cswap.*` and `mods/cswap-*`. Your own layout and mods stay as they are, and you switch back in herdr's settings or with `ctrl-shift-l`. A file of yours that is in the way is kept beside the new one as `<file>.mine`, never overwritten. To remove it, switch to another layout and delete those files.

The footer of the layout's sidebar has rows for herdr's settings, cswap, fastgate, the spaces and the machines. **cswap** opens the dashboard over the window, on the page where you left it, and **fastgate** opens `fastgate tui` the same way: the tests and checks that run on this machine. The ✕ ends the dashboard, and the next one opens where you left it. A fastgate that does not have `fastgate tui --last-page` yet opens on its first page. The fastgate row shows only where fastgate is installed, and **Show fastgate in the sidebar** on the Settings page, in the Integrations tab, turns it off. When the selected space is on another machine, both rows open their dashboard on that machine, and the fastgate row follows that machine's cswap. cswap must be installed there.

The bottom bar has a ring for each account that is enabled, signed in and shown on the Usage page: how much of its main limit is used (the weekly one, else the first with data), in its agent's colour. A dim ring has no usage or old usage; its hover says which. A click on the rings, or anywhere between them, opens every account's limits above the bar, with the time to each reset. The numbers are cswap's last refresh, read about once a minute with `cswap list --json`, which asks no vendor. The popup's header says when they were fetched, such as `3m ago`. Its refresh button, or the palette's **Refresh usage**, runs `cswap refresh` for every enabled, signed-in account, all at the same time. Each account's new numbers show as soon as it answers: most take under a second, Antigravity about six. The button at the end of an account's line refreshes that account and no other. These are the only times the bar asks a vendor. When some accounts fail, they keep their last numbers and a line under the header says so. When the bar is too narrow, the last rings give way to `+2`. The bar follows the machine of the selected space, like its left label: on another machine it shows that machine's accounts and agents, read by running cswap there, and the popup's title names the machine. When that machine is off or out of reach, or its cswap is missing or too old, the rings are grey and the popup says why.

To see every machine at once, turn on **All machines in the bottom bar** in herdr under Settings › Look. Each machine then has its own part of the bar: its icon and name, its agents and its rings, which open that machine's usage. A temporary machine (`hc machine add --temp`) is there while it is connected.

Six keys you can bind in herdr's `keys.json`: `cswap-chrome.dashboard` opens the dashboard popup, `cswap-chrome.fastgate` opens fastgate's, `cswap-chrome.restore` opens the restore dialog, `cswap-agents.accounts` flips the accounts view, `cswap-status.usage` opens or closes the usage popup, and `cswap-status.refresh` opens it and refreshes, like its button.

### After a reboot, with or without a window

herdr's core starts at login by itself, but the layout lives in a herdr window. So on Linux cswap also installs a small login service with the layout, as a systemd user unit; it is Linux only for now. It waits for herdr's core, then for herdr to bring its kept terminals back, and restores the saved agents asleep, as the layout does, and the plain terminals too. While it runs it saves what runs, on the "herdr save every" timer. The layout and the service never both restore after one start of herdr: the first one to start claims it, and a running service goes first. **Restore agents at login** under Settings › Integrations turns it off, which removes it. It saves nothing while the machine shuts down, so the agents that end with it stay in the save. A pinned agent that comes back in a new terminal stays pinned.

```
cswap herdr service status     installed, running, and the last restore after a stop
cswap herdr service on         install it and start it now and at every login
cswap herdr service off        stop it and remove it
```

Its log is `~/.cswap/logs/herdr-service.log`, and `cswap doctor` says whether it runs.

### Moving or restarting a running agent from the command line

The layout's menus run these, and they work without it:

```
cswap herdr ls                 which account each terminal's agent runs on
cswap herdr info t7            the account the agent in terminal t7 runs on
cswap herdr switch t7 work     stop it, start it on `work`, same conversation
cswap herdr restart t7         stop it, start it again where it is, same conversation
cswap herdr menu               every agent with its accounts, as JSON, for a launch menu
cswap herdr trace              what the agents list asked of cswap lately, and how each ended
```

A switch stops the agent, then types the launch on the new account at the shell in its place, with the model and other options it had and the arguments that resume the conversation (`claude --resume <id>`, `codex resume <id>`, `grok --resume <id>`, `agy --conversation <id>`). The terminal, its tab, its place and its sub-agents stay as they are. It works because accounts share their conversations and differ only in the login.

An agent that a shell started is stopped with Ctrl+C, and the shell is there again. An agent that is the terminal's own program (`hc run claude …`) has no shell behind it and a clean exit would end the terminal, so cswap turns herdr's keeping on for it and kills the agent: herdr then puts a shell in its place.

A restart is a switch onto the account the agent is already on. The agent comes back as the program on disk now and reads its settings again, so that is how an update to the agent or to cswap takes hold without losing the conversation.

Both refuse when the agent is in the middle of a turn and when cswap cannot tell which conversation the agent is in. `--fresh` allows the second case and starts a new conversation.

Both also refuse while sub-agents of the agent are still working. A sub-agent reports by having herdr type into its parent's terminal, and while the parent is stopped that terminal is a bare shell: the report is lost there. Wait for them, or pass `--force` and check on them afterwards; the layout asks first. `cswap herdr info` lists them. Before the launch is typed cswap clears the prompt, and it types the launch again if the shell swallowed it. Finding the conversation reads `/proc`, so this is Linux only for Codex and Antigravity. Antigravity's `-c` opens the most recent conversation. When its current conversation can be identified from open files, cswap records that ID for moves and restores.

Since Claude Code 2.1.341 a conversation belongs to the account that started it. Resumed on another account, Claude asks what to do, and a switch answers by copying the conversation to the new account. The copy is a new conversation with its own ID. After each switch, restart, wake, reopen and restore, cswap reads the ID Claude runs from its session file and saves that one, so the next restore resumes the copy and Claude does not ask again. A restore, a wake or a reopen resumes a conversation on the account Claude binds it to, even when the save names another. So does a bare `claude --resume <id>` through cswap's shim, unless `--cswap=` names an account. cswap reads the owner from the `session-owner` records in the conversation's transcript and matches it to each account's Claude account ID, which cswap keeps in its own settings. It never opens a login file. A conversation that Claude does not bind (an older one, whose owner records have no `via`) stays on the account the save names, and Claude goes on there without asking.

### After herdr was stopped: save and restore

`hc server stop` and a reboot end every program in every terminal. A terminal you opened comes back as an empty shell, a worker started with `hc run` does not come back, and herdr does not know which conversation was where. cswap writes that down while the agents run and puts it back afterwards:

```
cswap herdr save               write down which agent, account and conversation is in which terminal
cswap herdr restore --dry-run  say what a restore would do
cswap herdr restore            start them again, each in its conversation
cswap herdr restore t1x build  only these, by saved address or name
cswap herdr restore t1x --dismiss  take it off the list: it is not to come back
cswap herdr path               does herdr start the agents through cswap?
cswap herdr path --fix         make it: restart herdr's core with the shims first
cswap herdr path --auto        the same when the setting allows it: what the layout asks
```

The layout saves by itself, every 10 minutes unless you change it, so you do not have to think of it before a stop. The time between saves is **herdr save every** on the dashboard's Settings page, in the Integrations tab; off leaves only the saves you ask for. An agent started after the last save is not in the list. The list is `~/.cswap/herdr-saved.json`.

In the layout, the row above the footer's line says when the agents were last saved and how many, with **Save** to do it now and **Restore** to open the list. After a stop the row reads "herdr was stopped · 20 agents to restore". The dialog shows what a restore would do with each agent. **Restore** brings one back, **Restore all** every one that is not running, and **Copy command** gives the line that starts an agent by hand, for when a restore does not work: paste it into any terminal. **✕** takes an agent from before the stop off the list.

A restore goes through the list, parents before their sub-agents:

- **Its terminal is there, at a shell:** the launch is typed into it, on the account it had, with its model and other options, in the folder it ran in and in the same conversation.
- **Its terminal is gone:** a new one is started with `hc run`, with the name it had and under the parent it had. It gets a new address, and its sub-agents are started under that. The old terminal keeps the new address as the label `cswap.now`, which `hc get` shows. An agent that started others and is awake gets one note that names their old and new addresses; one that sleeps gets none, as a note would wake it.
- **Left alone:** a terminal where an agent or another program already runs, an account that is gone or signed out, a folder that is gone with nothing to say where it went, and an agent whose conversation cswap could not tell when it saved. `--fresh` starts that last one in a new conversation.
- **Moved and removed folders:** when a project was moved, its agents come back in the new place. cswap learns the new place from a terminal that still stands in the folder, and keeps it in `~/.cswap/herdr-moved.json`. When only an agent's git worktree was removed, the agent comes back in the repository's folder, with a note. Claude Code lists conversations by folder, so cswap then links the conversation (`projects/<new folder>/<id>.jsonl`) to its one real file as it starts Claude.

Every agent comes back idle: no message starts it working. A new terminal is not put in a tab; herdr's own commands show it. Run a restore twice and the second one finds everything running and does nothing.

Saving goes on after a stop. Each agent in the list that does not run any more is kept and marked as waiting, beside the agents that run now, and no time ends the wait. It ends when the conversation runs again, in any terminal, or when you dismiss the agent. `cswap herdr restore --dry-run` prints the same lines as Copy command. A restore then saves what runs now, and the list it used stays as `herdr-saved.prev.json`; `cswap herdr restore --previous` uses that one.

To restart herdr without losing anything in the first place, use `hc server restart`: it keeps the programs running.

### Sleep: idle agents that use no memory

An idle Claude Code holds about 300 MB, and the MCP servers it starts about 200 MB more. Pausing a process frees none of that, so sleep stops the agent and leaves a small sleeper in its terminal (about 6 MB). The terminal keeps its tab, its place and its sub-agents.

```
cswap herdr sleep t7               stop it and leave a sleeper in its place
cswap herdr wake t7                wake it: same terminal, conversation and account
cswap herdr switch t7 work         start it on `work` instead, same terminal and conversation
cswap herdr restore --asleep       bring the saved agents back asleep
cswap herdr sleep-policy --json    the auto-sleep timer, the pin rule, the restore setting and the fastgate row
```

The sleeper shows one line: "💤 work is asleep · press Enter to wake". Enter wakes the agent in the same terminal, on the same account, in the same conversation. Text typed into the sleeper goes to the agent as its first prompt, and `hc send` types its text the same way. So a message sent to a sleeping agent wakes it and is not lost; it arrives once the agent has started, a few seconds later. Ctrl+C leaves the sleeper without waking the agent, and prints the line that starts it by hand.

When its account cannot start an agent any more, because it is signed out, disabled or gone, the sleeper says so and lists the accounts of that agent that can, with their usage. Pick one with ↑ and ↓ and press Enter: the same conversation goes on there, and Claude's question about the other account is answered as a switch answers it. The list opens on the agent's own account and typed text goes back to it, so a message from another agent never picks one for you. **Switch account** in a sleeping agent's menu and `cswap herdr switch` do the same from outside, and also when its own account works. A restore or a reopen brings such an agent back asleep, so its terminal offers the choice; with no other account ready it is skipped, and the save keeps it.

Sleep refuses an agent in a turn, one waiting for your answer, one with sub-agents or helpers at work, and one whose conversation cswap cannot tell, because waking that one would start a new conversation. It says why. `cswap herdr ls` lists sleeping agents with their account, and a save writes them down as asleep, so a restore brings them back asleep too, unless a setting below keeps them awake.

A sleeping terminal carries the herdr label `cswap.asleep`, set to the time it fell asleep. The settings are on the dashboard's Settings page, in the Integrations tab, under herdr:

- **Auto sleep after** is how long an agent may sit idle before the layout puts it to sleep: off, 5, 10 or 30 minutes, or 1, 2, 6 or 24 hours, 30 minutes unless changed. An agent in a turn, waiting for you, on screen, or with a sub-agent at work never falls asleep, and a sub-agent does not while its parent's terminal runs. Off: cswap puts no agent to sleep by itself, and a restore or a reopen brings agents back awake. Agents already asleep stay so until you wake them.
- **Keep pinned agents awake** leaves the agents you pinned in the agents list out of all that: the timer passes over them, and a restore brings them back awake, also with `--asleep`. It is on unless changed, and does nothing while auto-sleep is off: `--asleep` then brings every agent back asleep. Pins count on the computer they were made on.
- **herdr restores asleep** brings the saved agents back asleep by itself after a stop of herdr, so nothing loads until you wake it. An agent that does not come back is tried again after 2 and after 10 more minutes, and then left to the Restore dialog. It is on unless changed, and does nothing while auto-sleep is off.

Sleep in an agent's menu and `cswap herdr sleep` are you asking, so they work on a pinned agent and with auto-sleep off.

Sleeping agents are found through `/proc`, so this is Linux only, like the rest of `cswap herdr ls`. An agent on another machine sleeps only when cswap is installed there.

### Closed agents and terminals come back

An agent whose terminal ends (Ctrl+C, `/exit`, a tab closed by mistake) stays in the sidebar as a closed row, dimmed, in its space at its old place, with its sub-agents under it. A click reopens it in its conversation, in a new terminal with its old tab name and place; its sub-agents come back asleep under it (awake when pinned, or with auto-sleep off). Hover the row and click ✕ to forget it. Closing an agent from its menu forgets it too, and a closed agent is dropped after a week.

A plain terminal that ends (**End terminal…**, `exit`, a program that quits) comes back the same way: a click opens a new terminal in its old folder, with its name and place. A shell comes back as a shell. A read-only viewer (leaf, htop, btop, less, `tail -f`, `fastgate tui`) runs its command again, typed once at a new shell when it ran in one. Any other command runs again only when you choose **On restore › Re-run its command** in the terminal's right-click menu (a terminal of this computer), because a command such as a dev server or a migration can do harm when it runs twice. **Don't restore** keeps a terminal out of restores, and it does not come back after a restart of herdr or of the computer: cswap turns herdr's keep off for it, again each time it is shown in a pane and at each save, and any other choice turns keep back on. Hidden, it still runs until herdr stops. A command line that may hold a secret is not saved at all, and the terminal comes back as a shell, with a note that says why: a header, a user or password flag, a secret in a flag, a setting or any query parameter, a user in a link, a known token anywhere in a word, or a program that takes a password on its command line. A command handed to a shell or a wrapper in one word (`bash -c "…"`, `watch "…"`, `env -S`) is never saved. `env`'s settings are left out. A command line you opt in is stored in a private 0600 file, like shell history. Only terminals that were shown in a pane or started with `--keep` are saved, so the background jobs agents run do not fill the list: they show under their agent while they run, and go when they end.

After a reboot or a stop of herdr, the plain terminals come back by themselves, whatever **herdr restores asleep** says, through the layout or the login service. herdr brings a kept terminal back in place as a shell. cswap leaves it there, and when it ran a command that comes back, types that command once at its prompt (until herdr can be told the command itself). It types only into a shell idle at its prompt, and the latest **On restore** choice wins, also one made after the stop. Any other terminal starts again in its folder, as a new tab in its space, under its parent when that is back. One whose folder is gone, or a kept one you ended before the stop, is left out. `cswap herdr restore --plain` does the same by hand, `--previous` brings back only the terminals you name from the save before, `--dry-run` shows what it would do, and `cswap herdr restore <terminal> --dismiss` takes one off the list.

```
cswap herdr closed [--json]          the agents and terminals that ended, from the saves
cswap herdr closed --forget <key>…  keep these out of the list, with their sub-agents
cswap herdr reopen <key> [--json]    start it again: an agent in its conversation, sub-agents asleep; a terminal in its folder
```

Use the key from `cswap herdr closed`: `claude:<session>` for an agent, `term:<address>:<created>` for a terminal. An old terminal address or name also works when it identifies one row.

cswap knows them from its saves, so the layout saves as soon as an agent or a terminal starts. The save keeps terminals in a list of their own, which an older cswap leaves alone. Each save keeps the agents that ended since the last one in `~/.cswap/herdr-closed.json`. A sub-agent that ended while an ancestor ran is left out. Agents that ended with a stop of herdr are `cswap herdr restore`'s to bring back.

### Add a machine

**Machines** › **Add machine** in the layout's footer lists the hosts of your ssh config, the temporary machines and the ones already added. Click one to see its configuration: what `ssh -G` works out for it, and its lines in the config as written. That connects to nothing. **Add** adds it. **Add as temporary** does too, but herdr gives a temporary machine no spaces, so its terminals can't be moved. To make a temporary one permanent, remove it with `hc machine rm` and add it again without `--temp`; its terminals keep running there.

### Machine icons

Every other machine has an icon in a color. It stands after the agent's icon on each row in the sidebar that runs there, so a sub-agent on another machine is easy to tell. A machine starts with a random icon, which it keeps. To pick another, open **Machines** in the layout's footer and click the machine's icon. Pick one of 80, such as Apple, NVIDIA, ASUS, AWS, Azure, Google Cloud, NAS, home server and laptop, then one of ten colors. A brand also has its original color, the first one. **No icon** takes it away. The choice is this computer's own.

### Machines off and on

herdr can forget another machine but not pause it. The Machines panel in the layout's footer, and these commands, turn one off by forgetting it after cswap has written down what brings it back: its name, target (or `--via` command), session and whether it is temporary. Its terminals keep running there. On adds it again under the same name; cswap drops the record once herdr lists it again. A machine whose `hc machine ls` entry holds something cswap can't give back stays on, and says what.

```
cswap herdr machine ls [--json]        every machine, and the ones that are off
cswap herdr machine off <name>         forget it here, keeping what brings it back
cswap herdr machine on <name>          add it again from that record
cswap herdr machine forget <name>      drop an off machine's record too
```

The records live in `~/.cswap/herdr-machines-off.json` on the computer that turned the machine off.

## Commands

```
cswap                      open the dashboard
cswap --last-page          return to the last page and Analytics tab
cswap dashboard [page]     open it on a page: usage, resets, accounts, …
cswap <agent> [args…]      run an agent on the account it starts on
cswap start [--default]    pick an agent and an account, then run it

list                       every account and its state        (--json)
root                       the agents' own logins             (--json)
ps                         which agents are running, on which account
usage [account]            usage limits and when they reset   (--refresh)
usage sample               fetch due quota samples            (--quiet, --json)
usage service on|off|status  manage background usage sampling
usage resets [account]     observed quota resets and cycles   (--json, --cache-pct)
resets                     spares, deadlines and global reset estimates
resets global              add, list [--json], edit or remove a reminder
suggest [agent]            which account to use next, and why
models [agent]             models each agent runs, read live  (--latest, --refresh, --json, --text)

add <agent> <name>         add an account and sign in
login <account>            sign in again
rename <account> <name>    give an account another name
alias <account> [names…]   show or set its extra names        (--clear)
use <agent> [account]      show or set the agent's default
disable|enable <account>   switch an account off, or on again
hide|show <account> <pages…>  leave it off dashboard pages, or show it: overview, analytics, usage, resets, all
remove <account>           delete an account's login          (--yes)

refresh [account]          fetch usage now
sync [account]             bring links up to date             (--check, --repair)
instructions [what]        one instruction file for every agent: sync, setup, share, unshare, repair, take, restore, section
doctor                     check for problems
migrate                    move cswap 0.6 profiles into ~/.cswap
setup                      guided setup: shells, agents, shims, the skill, sampling
install-agent [agent]      install or update an agent with its vendor's installer   (--yes)
skill [install|remove]     the cswap skill for your agents
shell-init <shell>         print shell integration
shims [on|off]             PATH shims: agents other programs start use cswap too
uninstall                  remove the usage service, shims, shell lines and skill links
herdr ls|info|switch       agents in herdr terminals: account and switch
herdr restart <terminal>   start a terminal's agent again, same conversation
herdr sleep|wake <t>       stop an idle agent to free memory; wake it where it was
herdr save|restore         write down what runs in herdr; bring it back after a stop
herdr closed|reopen <t>    agents and terminals that ended; start one again where it was
herdr machine off|on <m>   forget another machine, keeping what brings it back; add it again
herdr path [--fix|--auto]  does herdr start the agents through cswap; make it
herdr install|status       the cswap layout for herdr
agent-info                 how a coding agent uses cswap: a guide for the agent
extensions [refresh]       show or refresh installed extensions   (--json)
update                     install the latest release and refresh extensions   (--check)
```

`cswap -h` prints this with examples. `cswap <command> -h` explains one command.

### Which models each agent can run

`cswap models` asks each agent for its model list, live, and `cswap models --latest` gives the newest model of each family with the command that starts it:

```bash
cswap models --latest              # codex --no-daemon -m gpt-6.3-astra, agy --model gemini-4-neon-high, …
cswap models codex                 # every Codex model: newest, hidden and skipped marked
cswap models --latest --json       # the same for a program: one row per family
```

| Agent | Where the list comes from |
| --- | --- |
| Codex | `codex debug models`, its live catalog. Codex prints its bundled list when it cannot fetch, so cswap checks that the catalog was fetched during the run, and says so when it was not. |
| Antigravity | `agy models` |
| Grok Build | `grok models`. Signed out, grok prints a built-in list; cswap reports that as an error. |
| Claude Code | No command lists models. The aliases `opus`, `fable`, `sonnet` and `haiku` always mean the newest, and Claude Code resolves them itself, so those are the answer. |

- Each list is read on the account a plain `cswap <agent>` would start on, with no terminal and a 20-second limit. The agents are read at the same time, so a live read takes as long as the slowest one. Which account is active does not change. Accounts can see different models, so the account is shown.
- The family comes from the name: `gpt-6.3-astra` is astra, `gemini-4-neon-high` is neon. The newest is the highest version, compared number by number, so 6.10 is newer than 6.9. Where one version comes at several reasoning efforts, the `high` one is shown and the rest are listed as its variants.
- A name with no version in it, such as `codex-auto-review` or `gpt-reserve`, is not a family model. It is listed as skipped. A model the agent hides from its own picker is listed, but never counts as the newest.
- Lists that worked are kept up to 12 hours in `~/.cswap/cache/models/` and shown with their age, so a call answers at once. A list older than 10 minutes is still shown, and one silent background `cswap models --refresh` (one at a time, behind a lock) reads every list again for the next call. Older than 12 hours, or with `--refresh`, the lists are read now.
- The output is JSON when stdout is not a terminal, or when an agent runs the command: `CLAUDECODE` or `AI_AGENT` (Claude Code), `CODEX_CI` or `CODEX_THREAD_ID` (Codex), `ANTIGRAVITY_AGENT` (Antigravity). Otherwise it is text. `--json` or `--text` decides instead.
- A list that cannot be read is an error for that agent, in the text and as `error` in the JSON. An old list is never shown in its place. The exit code is 1 only when every agent failed.

JSON fields. `--json` prints `{"harnesses": [...]}`, one object per agent: `harness`, `name`, `account`, `source`, `note`, `read_at`, `cached`, `refreshing`, `age_seconds`, `error`, `models` (each `model`, `family`, `version`, `variant`, `hidden`, `flag`, `start`) and `skipped` (each `model`, `reason`). `--latest --json` prints `{"latest": [...]}`, one row per family: `harness`, `family`, `model`, `version`, `variants`, `flag`, `start`, `account`, `source`, `read_at`, `cached`, `refreshing`, `age_seconds`, `note` and `error`. `refreshing` is true for a kept list a background refresh is reading again. An agent that failed gets one row with `error` set and no `model`.

## Local tokens and API list value

```bash
cswap usage report
cswap usage report --days 90 --by account
cswap usage report --since 2026-12-01 --by space --json
cswap usage scan
cswap usage prices                 # each model's price, its source and its age
cswap usage prices --refresh       # download the price lists now
```

The report reads this computer's Claude Code, Codex, Antigravity and Grok
Build logs. It shows token counts and the estimated value at API list prices.
The estimate is separate from subscription limits and bills. The default
range is 30 local calendar days, including today. It splits the total by kind of
token: cache read, cache write, new input and output. An agent sends the whole
conversation again with each request, and what the vendor still has is a cache
read at about a tenth of the input price, so most tokens are cache reads. In the
JSON each total has the split in `by_kind`. Group by model, account, agent, space,
project or day. JSON includes the days with usage, 365 activity days, streaks
and the busiest day. Today's streak can still continue from yesterday.

Some agents share their logs between accounts. cswap shows an unknown account
when it lacks evidence of the login used. `cswap herdr save` records the
conversation's space and tab. A conversation with no recorded space shows
`—`. Usage that cannot be priced still counts toward token totals. The report
lists the models with unpriced usage and shows what it could price. The
report shows a skipped-record count if it finds broken lines in the logs.

The report updates its private ledger in `~/.cswap/usage/`. `cswap usage scan`
rebuilds it from the available logs.

### Where the prices come from

1. The list prices built into cswap, with LiteLLM's public list over them.
2. [models.dev](https://models.dev), only for a model the first two do not have.
   cswap reads the prices of Anthropic, OpenAI, Google and xAI there.

`cswap usage prices` shows which one each model's price is from. The report and
the Analytics tabs also name the models that have models.dev's price.

- Both lists are downloaded again every 7 days, in the background, when you run
  the report or open the dashboard. `cswap usage prices --refresh` does it now.
- A model with no price starts a search of models.dev at once. While it is not
  found, the next searches wait 3, 6, 12 and then 24 hours. Seven days after the
  first one they stop. If the model appears later, the weekly download finds it.
- A download that fails changes no price. One of models.dev does not count as a
  search. It is tried again after 10 minutes, 30 minutes, 1 hour, then every 3
  hours, and the report says so. LiteLLM's is tried again a week later.
- A name is looked up as it is, then without an effort (`-low` to `-xhigh`), the
  `[1m]` mark or Anthropic's date. models.dev is asked only when the first two
  have none of these forms of the name. cswap never takes the price of another model:
  with no match, the model has no price.
- models.dev does not list two prices, so cswap works them out. A one-hour cache
  write for a Claude model is twice the input price, as Anthropic publishes. Fast
  mode on a long prompt costs the same multiple as on a short one, when all of
  the model's fast prices share one.
- All usage is valued at the current price, also the usage from before a price
  changed. `~/.cswap/usage/prices-log.jsonl` has a line for each change, with
  the time, the source, the old price and the new one.

The downloads are public files. No model name, session or account data is sent.
`CSWAP_NO_UPDATE_CHECK=1` disables the automatic downloads. `CSWAP_OFFLINE=1`
disables network requests.

## What each agent reports

| | Limits | Spare resets | Plan | Renewal date |
| --- | --- | --- | --- | --- |
| Claude Code | week, per-model week, extra usage | count and expiry | yes | set by hand |
| Codex | week | count and expiry | yes | yes |
| Grok Build | monthly credits | not reported | yes | not reported |
| Antigravity | week and five hours per model group, through `agy /usage` | not reported | when reported by agy | not reported |

Antigravity's fullest week is the headline bar. Auto-pick and suggestions use Gemini's weekly and five-hour limits when agy reports them. If agy only reports other groups, cswap uses the first group it lists. Gemini stays available when the Claude & GPT group reaches its limit. Analytics uses the same weekly quota as auto-pick, and its account table and % usage tab chart samples from that group.

Where the vendor does not report a renewal date or a reset, you can note it by hand on the Accounts page.

The plan is read again whenever usage is fetched and whenever the dashboard opens. For Claude Code it comes from Claude Code's own login files, not from Anthropic: the plan's name when the files carry it, else the rate-limit tier in the profile, else the tier stored with the token. The profile comes before the token because the token keeps the tier it had at sign-in, which can be a plan behind after an upgrade. A plan you typed by hand is never overwritten.

## What cswap does and does not do

- It **never renews a token**. Each agent renews its own login when it runs. An account you have not started for a while can show its last known usage until you start it or sign in again.
- It **never writes** into an agent's own config dir, except the instruction file of an agent you share the main instruction file with (`cswap instructions`), and the `skills/cswap` link when you install the cswap skill. The file that was there is moved aside, never deleted, and a skill folder that is not cswap's is left alone.
- It **never edits your instructions**, except its own marked section in the main file, and only when you turn it on.
- It **never installs an agent** unless you ask, and then only with the vendor's own command, shown to you first.
- It writes **one line into a shell's rc file**, and only when you save a selection for that shell in Settings, or say yes to it in the installer. The line is added at the end and nothing else in the file is touched.
- It writes **one `PATH` line into your login files** only when you turn PATH shims on, and takes it out again when you turn them off.
- It calls **only the endpoints the vendor's own CLI calls** for account limits: `api.anthropic.com`, `chatgpt.com` and `cli-chat-proxy.grok.com`, each with that account's own login. For Antigravity it runs `agy` itself. Claude lists spare resets only to its CLI, so cswap identifies as the CLI for that one read. Turn that off per agent in Settings (`cli_identity`) and the reset details are skipped.
- It contacts `api.github.com` once a day to look for a new release, unless you turn that off.
- It downloads two public price lists, from `raw.githubusercontent.com` (LiteLLM) and `models.dev`, every 7 days, and models.dev sooner for a model with no price. `CSWAP_NO_UPDATE_CHECK=1` turns that off.
- No telemetry.

Logins are stored the way each agent stores them, in files only you can read (`0700` directories, `0600` files).

## Coming from cswap 0.6

0.6 handled Claude Code only and kept profiles in `~/.local/share/cswap`.

```bash
cswap migrate
```

Each old profile becomes a Claude account. Its first alias becomes its name and the rest stay as aliases; a profile with no usable alias is named after its email. The profile's directory is moved, and a link is left at the old path so that paths recorded by Claude still resolve.

| 0.6 | now |
| --- | --- |
| `cswap login <name>` | `cswap add claude <name>` |
| `cswap activate <name>` | `export CSWAP_CLAUDE=<name>` |
| `cswap run <name>` | `cswap claude --cswap=<name>` |
| `cswap watch` | `cswap` (the dashboard) |
| `cswap upgrade` | `cswap update` (`upgrade` still works) |

## Platforms

| | Status |
| --- | --- |
| Linux | Developed and tested here. |
| macOS | Built in CI. Claude Code keeps its login in the keychain there, which cswap reads with `/usr/bin/security`. Not yet tested on a real Mac. |
| Windows | Built in CI. The agent runs as a child process, since Windows cannot replace a process. Linking needs Developer Mode or an elevated shell. No PATH shims. Not yet tested on a real PC. |

`cswap ps` and the Sessions page read `/proc` on Linux and see every session. On macOS and Windows they list the sessions that were started through cswap.

## Environment

| Variable | Effect |
| --- | --- |
| `CSWAP_HOME` | where cswap keeps its data (default `~/.cswap`) |
| `CSWAP_CLAUDE`, `CSWAP_CODEX`, `CSWAP_AGY`, `CSWAP_GROK` | the account a launch uses in this environment |
| `CSWAP_CLAUDE_BIN`, … | the real binary, when it is not the first on `PATH` |
| `CSWAP_NO_UPDATE_CHECK` | never look for a newer release, or download prices on its own |
| `CSWAP_INSTALL_CLAUDE`, … | the command `install-agent` runs in place of the vendor's installer |
| `CSWAP_INTEGRATIONS` | a checkout’s `integrations/` folder to use for `cswap herdr install` |
| `HERDR_APP_HOME` | herdr's folder, when it is not `~/.config/herdr-app` |
| `NO_COLOR` | plain text output |
| `CSWAP_ACCOUNT` | set by cswap for the agent it starts: the account's key |
| `CSWAP_GUARD` | set by cswap for the agent it starts: how it notices a program that keeps calling it back |

## Uninstall

```bash
cswap uninstall
```

It asks first (`-y` skips the question), then removes the background usage service, the PATH shims with their lines in your login files, the cswap line in each shell's rc file, and the links to the cswap skill. A line you changed by hand is not cswap's any more and stays.

It then prints the two things left, and does not do them for you: delete the binary, and delete `~/.cswap`. The accounts' logins live in that folder, so sign in to anything you still need first, with the agent itself.

If you share an instruction file, run `cswap instructions unshare` for each agent before you delete `~/.cswap`: the agents' instruction files are links into it, and each becomes a plain copy again. The agents' own directories were not changed otherwise.

## Develop

```bash
fastgate run                                 # every test, lint and format check
fastgate run --only tests --delta main       # only the tests your branch reaches
CSWAP_SHOW=1 cargo test every_page -- --nocapture   # print every dashboard page
scripts/shots.sh                             # make the pictures in docs/img again (needs a Chromium-family browser and ImageMagick)
```

The checks run through [fastgate](https://github.com/sidhanthapoddar99/fastgate), and [AGENTS.md](AGENTS.md) says how to work here. Tests run in a fabricated home with shell scripts standing in for the agents. They never touch your logins or the network.

Inspired by [claude-swap](https://github.com/realiti4/claude-swap).

## License

See [LICENSE](LICENSE).
