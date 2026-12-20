//! `cswap agent-info`: what a coding agent needs to know to use cswap.
//!
//! It is written for the agent, not the person: short, exact commands, and
//! what to leave alone. Everything it names is a real command of this binary;
//! the end-to-end tests run each one it lists.

/// The guide. `{version}` is filled in when it is printed.
const TEXT: &str = r#"# cswap {version}: a guide for agents

cswap keeps several logins ("accounts") for each coding agent (claude, codex,
grok, agy) and starts an agent on one of them. Accounts of one agent share
their settings, history and conversations; only the login differs. You may be
running on one now.

## Where you are

  echo "$CSWAP_ACCOUNT"        the account you run on, such as claude-2.
                               Empty: cswap did not start you (the root login).
  cswap ps --json              every running agent and its account
  cswap herdr ls --json        the same, per herdr terminal

## Starting another agent

Start it as `cswap <agent>`, never by its bare name. A bare `claude` reaches
cswap only where the user turned PATH shims on (`cswap shims` says). Anywhere
else it skips cswap and runs on the root login, whatever account you are on.

  cswap claude "<task>"                    the default the user set
  cswap claude --cswap=work "<task>"       the account named work
  cswap codex --cswap=auto "<task>"        the account with the most room now
  cswap claude --cswap=work,side "<task>"  the first of these that is free

In herdr, put cswap in front of the agent's own start command:

  hc run --bg --name w1 cswap claude "<task>"
  hc run --bg --name w2 cswap codex --no-daemon "<task>"

With no --cswap flag the account is, first match wins:
  1. CSWAP_CLAUDE, CSWAP_CODEX, CSWAP_GROK or CSWAP_AGY in the environment.
     cswap sets it for the agent it starts, so a program you run yourself,
     in your own shell tool, stays on your account.
  2. The agent's default, which the user set.

A terminal herdr starts (`hc run`) gets the login environment, not yours.
So a sub-agent started there is on its agent's default, whatever account you
are on and whatever kind of agent it is. To put it on your own account, name
it: --cswap="$CSWAP_ACCOUNT" works for an agent of your own kind.

Everything else on the command line goes to the agent untouched.

## Choosing an account

  cswap list --json            every account: agent, name, state, plan, usage
  cswap suggest [agent]        which account to use next, and why
  cswap usage [account]        limits and when they reset, from what is stored

These read what cswap has stored and ask no vendor. `cswap usage -r` and
`cswap refresh` do ask; do not run them in a loop.

## Global resets

  cswap resets                              deadlines, spares and estimates
  cswap resets global add codex "21/12/2026 18:30" PST --note "vendor estimate"
  cswap resets global list --json           all entries with IDs and status
  cswap resets global edit 1 codex "22/12/2026 08:30" IST
  cswap resets global remove 1
  cswap usage resets [account] --json       observed resets and cycles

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

## Checking this computer

  cswap root --json               the agents' own logins
  cswap doctor                    check for problems
  cswap sync --check              report shared links that need attention
  cswap instructions              which agents share the main file
  cswap usage service status      the background sampler and its last run
  cswap usage report --json       local tokens and API list value
  cswap usage prices --json       prices and sources
  cswap extensions --json         installed extensions and their versions
  cswap install-agent             installed agents and versions

Add --cache-pct to usage resets --json for each cycle's cache share.
It reads the logs. To rebuild the ledger use cswap usage scan. The commands
usage sample and usage prices update can make network requests.

## Choosing a model

  cswap models --latest --json   the newest model of each family, read from
                                 each agent's live list, with its start command

Pick the row by `harness` and `family` (astra, neon, hydrogen, opus, ...) and
use its `start` or `model`. Never take a model name from memory or from a
cache file such as ~/.codex/models_cache.json. A row with `error` set means
that list could not be read: tell the user rather than guess a name.

## Moving or restarting a running agent (herdr)

  cswap herdr info <terminal> --json     its account, and whether it can move
  cswap herdr switch <terminal> <account>
  cswap herdr restart <terminal>         the same account, to apply an update

A switch stops the agent and starts it again on the other account in the same
conversation, in the same terminal. A restart does that on the account it is
on. Both refuse in the middle of a turn, and while sub-agents of that agent
are working: a report sent to it meanwhile is lost. Do not pass --force
unless the user says so. Never switch or restart your own terminal: it stops
the agent in it, which is you.

## Checking herdr

  cswap herdr menu                installed agents and accounts as JSON
  cswap herdr status              whether the layout is installed
  cswap herdr trace --grep t7     recent sidebar requests for a terminal
  cswap herdr machine ls          machines and their state
  cswap herdr sleep-policy        when idle agents sleep
  cswap herdr closed --json       recently closed terminals and their keys

Only on request, use herdr sleep <terminal> or herdr wake <terminal>
for an idle agent, herdr reopen <key> for a closed terminal, or
herdr restore --plain for plain terminals after a stop.

## When herdr skips cswap

  cswap herdr path                 does a bare `claude` in herdr reach cswap?

If it does not, start agents as `cswap <agent>` and tell the user. The cswap
layout in herdr puts it right by itself within ten minutes, unless the user
turned that off. `cswap herdr path --fix` restarts herdr's core, so it is
theirs to run.

## After herdr was stopped

  cswap herdr restore --dry-run    what would be started again
  cswap herdr restore              start the saved agents again

cswap keeps a list of which agent, account and conversation is in which herdr
terminal (`cswap herdr save`; the layout does it every ten minutes). A
restore types the launch into a terminal that is back as a shell, and starts
a terminal that is gone with `hc run` under its old parent. It starts
programs in other terminals, so run it only when the user asks; `--dry-run`
is safe. A login service may do it already after a reboot:
`cswap herdr service status` says when it last restored.

## Account names

An account answers to its name (work), its aliases, its key (claude-2), its
number within the agent (2) and its email. `root` is the agent's own login.

## Leave these to the user

  add, login, remove, rename, alias, use, enable, disable, hide, show,
  migrate, update, sync --repair, usage service on|off, extensions refresh,
  herdr install, herdr service on|off, shims on, shims off, uninstall, setup,
  install-agent <agent>, skill install|remove, instructions changes
      They change the user's logins, defaults, programs or setup. Ask first.
  Files under ~/.cswap/accounts/*/config_dir hold tokens. Do not read, print
  or copy them.
  cswap shows spare resets and cannot spend one. Do not try to either.

More: cswap -h, and cswap <command> -h for one command.
"#;

pub fn text() -> String {
    TEXT.replace("{version}", env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    /// A terminal an agent reads in is often 80 cells wide.
    #[test]
    fn the_guide_fits_a_narrow_terminal() {
        for line in super::text().lines() {
            assert!(line.chars().count() <= 80, "too long: {line}");
        }
    }
}
