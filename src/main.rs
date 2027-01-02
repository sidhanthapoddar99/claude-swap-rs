//! cswap: accounts, usage and resets for coding agents, in one place.
//!
//! - `cswap` opens the dashboard.
//! - `cswap <agent> [args…]` runs an agent on the right account. Everything
//!   after the agent's name is the agent's, so it never goes through the
//!   argument parser below. `cswap --native <agent> [args…]` is the same on
//!   the agent's own login.
//! - `cswap <command>` is one of the plain commands.

use anyhow::{Context, Result};
use clap::{CommandFactory, FromArgMatches, Parser, Subcommand};
use std::process::ExitCode;

mod access;
mod agent_info;
mod agent_install;
mod claude_owner;
mod cli;
mod extensions;
mod folders;
mod fsx;
mod global;
mod harness;
mod health;
mod herdr;
mod herdr_address;
mod herdr_closed;
mod herdr_guard;
mod herdr_machines;
mod herdr_path;
mod herdr_plain;
mod herdr_saved;
mod herdr_service;
mod herdr_sleep;
mod history;
mod http;
mod instructions;
mod integration;
mod last_model;
mod manage;
mod migrate;
mod model;
mod models;
mod paths;
mod picker;
mod platform;
mod refresh;
mod sessions;
mod setup;
mod shell;
mod shim;
mod skill;
mod store;
mod suggest;
mod sync;
#[cfg(test)]
mod testutil;
mod text;
mod timing;
mod tui;
mod update;
pub mod usage;
mod view;
mod wrap;

use harness::Harness;
use text::Paint;

#[derive(Parser)]
#[command(
    name = "cswap",
    version,
    disable_help_subcommand = true,
    args_conflicts_with_subcommands = true
)]
struct Cli {
    /// Open the last dashboard page and Analytics tab
    #[arg(long)]
    last_page: bool,
    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand)]
enum InstructionsCmd {
    /// Make the main file from an agent's file and link every agent to it
    Setup {
        /// The file to start from; the first of ~/.claude/CLAUDE.md,
        /// ~/.codex/AGENTS.md and ~/.gemini/AGENTS.md that exists by default
        #[arg(long)]
        from: Option<std::path::PathBuf>,
    },
    /// Link every agent to the main file in one go, making what is missing
    Sync,
    /// Link an agent's instruction file to the main file
    Share {
        /// claude, codex or agy
        agent: String,
        /// Make the agent's folder first, when it is installed but has none
        #[arg(long)]
        create: bool,
    },
    /// Give an agent a copy of its own instead of the link
    Unshare {
        /// claude, codex or agy
        agent: String,
    },
    /// Put back the links of sharing agents whose file is a copy now
    Repair {
        /// One agent; every sharing one when left out
        agent: Option<String>,
    },
    /// Make an agent's own copy the main file, then link it back
    Take {
        /// claude, codex or agy
        agent: String,
    },
    /// Bring the main file back from its backup copy
    Restore,
    /// cswap's own short section in the main file: on, off or update
    #[command(
        after_help = "Examples:\n  cswap instructions section           where it stands, and the text it adds\n  cswap instructions section on        add it at the end of the main file\n  cswap instructions section update    bring it up to date after a cswap update\n  cswap instructions section off       take it out again\n\nThe section tells agents what cswap is and how to use it. It sits between\n<!-- cswap:begin … --> and <!-- cswap:end -->, and it is the only text cswap\never writes into the main file. Off until you turn it on. The main file is\nkept in ~/.cswap/parked/instructions/ before each change."
    )]
    Section {
        #[command(subcommand)]
        what: Option<SectionCmd>,
    },
}

#[derive(Subcommand)]
enum SectionCmd {
    /// Add the section, or bring it up to date
    On,
    /// Take the section out
    Off,
    /// Bring the section up to date, when it is on
    Update,
}

#[derive(Subcommand)]
enum UsagePricesCmd {
    /// Download fresh copies of the public price lists
    Update {
        #[arg(long, hide = true)]
        background: bool,
        #[arg(long, hide = true, requires = "background")]
        directory: Option<std::path::PathBuf>,
        #[arg(long, hide = true, requires = "background")]
        unpriced: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SkillCmd {
    /// Link the skill into each installed agent's skills folder
    Install {
        /// Do not ask first
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove the links cswap made
    Remove,
}

#[derive(Subcommand)]
enum HerdrCmd {
    /// Every installed agent with its accounts, as JSON
    Menu,
    /// Which account each herdr terminal's agent runs on
    Ls {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// What the agents list asked of cswap lately, and how each ended: the
    /// trace it keeps in ~/.cswap/logs/herdr-list.log
    Trace {
        /// How many of the last lines to print
        #[arg(long, default_value_t = 100)]
        lines: usize,
        /// Only the lines with this text, such as a terminal or a run id
        #[arg(long)]
        grep: Option<String>,
    },
    /// The account the agent in a terminal runs on
    Info {
        /// The terminal: `t7` or its name
        terminal: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Move the agent in a terminal to another account, same conversation.
    /// One that sleeps starts there, whatever became of its own account
    Switch {
        /// The terminal: `t7` or its name
        terminal: String,
        /// The account to move to: a name, an alias or `root`
        account: String,
        /// Start a new conversation when the running one cannot be told
        #[arg(long)]
        fresh: bool,
        /// Go ahead while its sub-agents are still working
        #[arg(long)]
        force: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Stop the agent in a terminal and start it again, same conversation
    Restart {
        /// The terminal: `t7` or its name
        terminal: String,
        /// Start a new conversation when the running one cannot be told
        #[arg(long)]
        fresh: bool,
        /// Go ahead while its sub-agents are still working
        #[arg(long)]
        force: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Stop an idle agent and leave a sleeper in its terminal, to wake later
    Sleep {
        /// The terminal: `t7` or its name
        terminal: String,
        /// Only when the settings let cswap do it by itself: not with
        /// auto-sleep off, nor a pinned agent. What the layout's timer passes
        #[arg(long)]
        auto: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Wake a sleeping agent: same terminal, conversation and account
    Wake {
        /// The terminal: `t7` or its name
        terminal: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// When the cswap layout puts agents to sleep, and how they come back
    SleepPolicy {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// The program that holds a sleeping agent's place (started by `sleep`)
    #[command(hide = true)]
    Sleeper {
        /// The agent, as a save writes it, in JSON
        data: String,
    },
    /// Answers Claude's account question after a sleeper started its agent on
    /// another account (started by the sleeper)
    #[command(hide = true)]
    Landing {
        terminal: String,
        account: String,
        session: String,
    },
    /// Write down which agent runs in which terminal, to restore later
    Save {
        /// Only when one is due by the setting
        #[arg(long)]
        auto: bool,
        /// As --auto, without waiting for the time between saves: an agent started
        #[arg(long)]
        changed: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Start the saved agents again, each in its conversation, and the plain
    /// terminals that ended with a stop of herdr, each in its folder
    Restore {
        /// Only these terminals, by their saved address or name
        terminals: Vec<String>,
        /// Say what would be done and do nothing
        #[arg(long)]
        dry_run: bool,
        /// Start a new conversation where the saved one was not known
        #[arg(long)]
        fresh: bool,
        /// Use the save before the last one
        #[arg(long)]
        previous: bool,
        /// Bring every agent back asleep: nothing loads until it is woken.
        /// A pinned one comes back awake while the settings keep those awake
        #[arg(long)]
        asleep: bool,
        /// Only the plain terminals (not agents) that wait after a stop of
        /// herdr, or the ones named
        #[arg(long, conflicts_with = "previous")]
        plain: bool,
        /// Start nothing: take these out of the save, which keeps an agent
        /// from before a stop of herdr until it is back
        #[arg(
            long,
            requires = "terminals",
            conflicts_with_all = ["dry_run", "fresh", "previous", "asleep", "plain"]
        )]
        dismiss: bool,
        /// As the automatic restore after a stop of herdr, by `service` or
        /// `window`: it gives way when the other one restores after this
        /// start of herdr. With no terminals named, the agents that wait
        #[arg(long, value_enum, conflicts_with_all = ["dry_run", "previous", "dismiss"])]
        claim: Option<herdr_service::claim::By>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// The login service that brings the agents back after a reboot, with
    /// no herdr window, and keeps the save current
    Service {
        #[command(subcommand)]
        action: HerdrServiceCmd,
        /// Print JSON
        #[arg(long, global = true)]
        json: bool,
    },
    /// Agents and plain terminals whose terminal ended, which `reopen`
    /// brings back
    Closed {
        /// Keep these out of the list from now on, with their sub-agents
        #[arg(long, num_args = 1..)]
        forget: Vec<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Start a closed agent again in its conversation, sub-agents asleep,
    /// or a closed terminal in its folder
    Reopen {
        /// Its key, or its old address or name if unique
        key: String,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Turn another machine off (herdr forgets it, cswap keeps what brings
    /// it back; its terminals keep running there) and on again
    Machine {
        /// ls, off, on, or forget (an off machine's record)
        #[arg(value_parser = ["ls", "off", "on", "forget"])]
        what: String,
        /// The machine's name, as `hc machine ls` shows it (not for ls)
        name: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Does herdr start the agents through cswap? `--fix` makes it
    Path {
        /// Restart herdr's core with cswap's shims first; agents keep running
        #[arg(long)]
        fix: bool,
        /// The same, when the setting allows it: what the layout asks by itself
        #[arg(long, conflicts_with = "fix")]
        auto: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Put the cswap layout into herdr, or bring it up to date
    Install {
        /// Show the layout in herdr once it is installed
        #[arg(long)]
        show: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Whether the cswap layout is installed in herdr
    Status {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand)]
enum HerdrServiceCmd {
    /// Install it and start it at every login (Settings: "Restore agents at login")
    On,
    /// Stop it and remove it
    Off,
    /// Whether it is installed and runs, and the last restore after a stop
    Status,
    /// What the login service runs: wait for herdr, restore, then save on time
    #[command(hide = true)]
    Run,
}

#[derive(Subcommand)]
enum ShimsCmd {
    /// Make shims: for the agents named, or every installed one
    On {
        /// claude, codex, agy, grok
        agents: Vec<String>,
    },
    /// Remove the shims and the PATH lines
    Off,
}

#[derive(Subcommand)]
enum UsageCmd {
    /// Record usage for accounts whose next background sample is due
    Sample {
        /// Print only errors
        #[arg(long)]
        quiet: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
    },
    /// Install, remove or check the background sampler
    Service {
        #[command(subcommand)]
        action: UsageServiceCmd,
        /// Print JSON
        #[arg(long, global = true)]
        json: bool,
    },
    /// Show observed quota resets, their causes and cycles
    #[command(
        after_help = "Causes: weekly, monthly or scheduled at the vendor's deadline, banked
when a spare was spent, global for an unexpected vendor reset, partial
for a smaller drop, reset when unclear. Old readings use estimates.
JSON keeps kind and ended for the shape and adds cause for the label.
Use cswap resets global to register an announcement."
    )]
    Resets {
        /// One account; all of them when left out
        account: Option<String>,
        /// Print JSON
        #[arg(long)]
        json: bool,
        /// In the JSON, add how much of what this computer sent in each cycle
        /// came from the cache (slower: it reads the agents' logs)
        #[arg(long, requires = "json")]
        cache_pct: bool,
    },
    /// Report token use and API list prices for this computer
    Report {
        /// Number of local days, including today (default: 30)
        #[arg(long, conflicts_with = "since")]
        days: Option<u32>,
        /// First local day to include (YYYY-MM-DD)
        #[arg(long)]
        since: Option<chrono::NaiveDate>,
        /// Group rows by this field
        #[arg(long, value_enum, default_value = "model")]
        by: usage::ledger::Group,
        /// Print JSON, including the chart and activity series
        #[arg(long)]
        json: bool,
    },
    /// Rebuild the local usage ledger from the agent logs
    Scan {
        /// Rebuild from the logs, as scan does by default
        #[arg(long)]
        force: bool,
    },
    /// Show each model's API price, where it is from, and models with none
    #[command(
        args_conflicts_with_subcommands = true,
        after_help = "The prices built into cswap and LiteLLM's public list come first. A model\nneither has is looked up on models.dev (Anthropic, OpenAI, Google and xAI).\nBoth lists are downloaded again every 7 days. A model with no price starts a\nsearch of models.dev at once; while it is not found, the next ones wait 3, 6,\n12 and then 24 hours, for 7 days. After that only the weekly download can\nfind it.\n\nOnly the public files are downloaded. No model name leaves this computer.\nCSWAP_NO_UPDATE_CHECK=1 turns the automatic downloads off."
    )]
    Prices {
        /// Download both lists now
        #[arg(long)]
        refresh: bool,
        /// Every model with a price, not only those used on this computer
        #[arg(long)]
        all: bool,
        /// Print JSON
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        what: Option<UsagePricesCmd>,
    },
}

#[derive(Subcommand)]
enum UsageServiceCmd {
    /// Install and enable the five-minute scheduler
    On,
    /// Disable and remove the scheduler
    Off,
    /// Show whether the scheduler is installed and enabled
    Status,
}

#[derive(Subcommand)]
enum Cmd {
    /// How a coding agent uses cswap: a short guide written for the agent
    AgentInfo,

    /// Open the dashboard (what a bare `cswap` does), on a page if you name one
    #[command(
        visible_alias = "ui",
        after_help = "Examples:\n  cswap dashboard            the Overview\n  cswap dashboard usage      the Usage page\n\nPages: overview, usage, resets, accounts, root, sync, sessions, analytics,\nhealth, integrations, settings, help."
    )]
    Dashboard {
        /// The page to open on
        page: Option<String>,
    },

    /// Pick an agent and an account, then run it
    #[command(
        after_help = "Examples:\n  cswap start                 ask for the agent, then the account\n  cswap start --default       ask for the agent, start on its default account\n  cswap start codex           ask only for the account\n  cswap start -- --resume     pass --resume to the agent"
    )]
    Start {
        /// Only ask for the agent; start it on its default account
        #[arg(long)]
        default: bool,
        /// The agent, to skip the first question: claude, codex, agy or grok
        agent: Option<String>,
        /// Arguments for the agent, after `--`
        #[arg(last = true)]
        args: Vec<String>,
    },

    /// Agents in herdr terminals: which account, switch it, restart it
    #[command(
        after_help = "Examples:\n  cswap herdr ls                  which account each terminal's agent runs on\n  cswap herdr info t7              the account the agent in t7 runs on\n  cswap herdr switch t7 work      stop it, start it on `work`, same conversation\n  cswap herdr restart t7          stop it, start it again where it is, same conversation\n  cswap herdr sleep t7            stop it and leave a sleeper; Enter or a message wakes it\n  cswap herdr wake t7             wake it: same terminal, conversation and account\n  cswap herdr switch t7 work      also starts a sleeping agent, on `work`\n  cswap herdr menu                agents and accounts for a launch menu, as JSON\n  cswap herdr save                write down which agent is in which terminal\n  cswap herdr restore --dry-run   what would be started again after a stop\n  cswap herdr restore             start them again, same conversations\n  cswap herdr restore --asleep    bring them back asleep, to wake one at a time\n  cswap herdr machine off devbox   herdr forgets devbox; cswap keeps what brings it back\n  cswap herdr machine on devbox    add it again, same name\n  cswap herdr install --show      put the cswap layout into herdr and show it\n  cswap herdr status              whether the layout is installed\n\nA switch presses Ctrl+C until the agent leaves, then types the launch on the\nnew account at the shell behind it. A restart does the same on the account it\nis on, so an update takes hold. Both refuse in the middle of a turn, and while\nsub-agents of the agent are still working: a report they send meanwhile would\nbe lost. `--force` goes ahead anyway.\n\nA stop of herdr ends every agent. `save` keeps the list a `restore` needs:\nagent, account, conversation, folder and parent of every terminal. The layout\nsaves every ten minutes; Settings changes that.\n\nA sleeping agent uses no memory but its sleeper's. A message sent to it with\n`hc send` wakes it and becomes its first prompt. Sleep refuses an agent in a\nturn, waiting for you, with sub-agents at work, or whose conversation cswap\ncannot tell. The layout puts idle agents to sleep by itself: Settings, in the\nIntegrations tab, has the timer and keeps pinned agents awake."
    )]
    Herdr {
        #[command(subcommand)]
        what: HerdrCmd,
    },

    /// Which agents are running, and on which account
    Ps {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },

    /// Every account and its state
    #[command(
        visible_alias = "ls",
        after_help = "Windows keep the vendor’s resets_at. An earlier global estimate appears
in expected_reset as {id, at}, otherwise null. Display it with ~.
Suggestions and automatic account choice use vendor deadlines."
    )]
    List {
        /// Print JSON
        #[arg(long)]
        json: bool,
    },

    /// Limits, pace, resets and this computer's token use
    #[command(
        subcommand_precedence_over_arg = true,
        args_conflicts_with_subcommands = true,
        after_help = "An earlier announced reset shortens timers and displayed pace, marked ~.
Suggestions and automatic account choice use the vendor deadline."
    )]
    Usage {
        /// One account; all of them when left out
        account: Option<String>,
        /// Fetch from the vendor first
        #[arg(short, long)]
        refresh: bool,
        #[command(subcommand)]
        what: Option<UsageCmd>,
    },

    /// Spare resets, deadlines and approximate global resets
    #[command(after_help=global::HELP)]
    Resets {
        #[command(subcommand)]
        action: Option<global::Command>,
    },

    /// Which models each agent can run, read live, and the newest of each family
    #[command(
        after_help = "Examples:\n  cswap models                  every model of every agent\n  cswap models codex            only Codex's\n  cswap models --latest         the newest of each family, with its start command\n  cswap models --latest --json  the same, for a program\n  cswap models --refresh        read every list again now\n\nSources: Codex `codex debug models`, Antigravity `agy models`, Grok `grok\nmodels`, all read at once. Each runs on the account `cswap <agent>` would\nstart on, with no terminal and a 20 s limit. Claude Code lists no models: its\naliases opus, fable, sonnet and haiku always mean the newest, and Claude Code\nresolves them.\n\nThe family comes from the name (gpt-6.3-astra is astra, gemini-4-neon-high is\nneon) and the newest is the highest version, compared number by number. A\nname with no version (codex-auto-review) is skipped, and models the agent\nhides are not counted as newest.\n\nLists that worked are kept up to 12 hours and shown with their age. One\nolder than 10 minutes is still shown at once, and a silent background\nrefresh reads every list again for the next call. Older than 12 hours, or\nwith --refresh, the lists are read now. A list that cannot be read is an\nerror for that agent, never an old list; the exit code is 1 only when every\nagent failed.\n\nOutput: JSON when stdout is not a terminal or an agent runs it (CLAUDECODE,\nAI_AGENT, CODEX_CI, CODEX_THREAD_ID or ANTIGRAVITY_AGENT is set), else text.\n--json or --text decides instead.\n\nJSON: --json gives {\"harnesses\": [{harness, name, account, source, note,\nread_at, cached, refreshing, age_seconds, error, models: [{model, family,\nversion, variant, hidden, flag, start}], skipped: [{model, reason}]}]}.\n--latest --json gives {\"latest\": [{harness, family, model, version,\nvariants, flag, start, account, source, read_at, cached, refreshing,\nage_seconds, note, error}]}, with one row whose error is set for each agent\nthat failed."
    )]
    Models {
        /// claude, codex, agy or grok; every agent when left out
        agent: Option<String>,
        /// Only the newest model of each family, with its start command
        #[arg(long)]
        latest: bool,
        /// Read every list again now instead of using a kept one
        #[arg(long)]
        refresh: bool,
        /// Print JSON, even at a terminal
        #[arg(long, conflicts_with = "text")]
        json: bool,
        /// Print text, even for a program or an agent
        #[arg(long)]
        text: bool,
        /// The silent refresh a stale list starts
        #[arg(long, hide = true, requires = "refresh")]
        background: bool,
    },

    /// Which account to use next, and why
    Suggest {
        /// One agent; all of them when left out
        agent: Option<String>,
    },

    /// Add an account and sign in
    #[command(
        after_help = "Examples:\n  cswap add claude work       a Claude Code account called work\n  cswap add codex             asks for the name\n\nThe agent's own sign-in runs next. The account is kept only if it completes,\nand only if no other account already holds that login."
    )]
    Add {
        /// claude, codex, agy or grok
        agent: String,
        /// The account's name, used as --cswap=<name>
        name: Option<String>,
        /// Sign in with a browser on another device
        #[arg(long, conflicts_with = "here")]
        remote: bool,
        /// Sign in with the browser on this device
        #[arg(long)]
        here: bool,
    },

    /// Sign in to an account again
    Login {
        /// An alias, a key such as claude-2, or an email
        account: String,
        /// Sign in with a browser on another device
        #[arg(long, conflicts_with = "here")]
        remote: bool,
        /// Sign in with the browser on this device
        #[arg(long)]
        here: bool,
    },

    /// Delete an account's login
    #[command(visible_alias = "rm")]
    Remove {
        /// An alias, a key such as claude-2, or an email
        account: String,
        /// Do not ask
        #[arg(short, long)]
        yes: bool,
    },

    /// Give an account another name
    Rename {
        /// A name, a key such as claude-2, or an email
        account: String,
        /// The new name
        name: String,
    },

    /// Show or set the extra names an account answers to
    #[command(
        after_help = "Examples:\n  cswap alias work              show them\n  cswap alias work w office     set them\n  cswap alias work --clear      remove them"
    )]
    Alias {
        /// A name, a key such as claude-2, or an email
        account: String,
        /// The aliases; they replace the ones it has
        aliases: Vec<String>,
        /// Remove every alias
        #[arg(long, conflicts_with = "aliases")]
        clear: bool,
    },

    /// Switch an account on again: picked, launched and refreshed as usual
    Enable {
        /// A name, a key such as claude-2, or an email
        account: String,
    },

    /// Switch an account off: never picked, launched or refreshed by itself
    #[command(
        after_help = "A disabled account is never picked by itself: not as the default (that\nmoves to the next enabled account, or to root), not by --cswap=auto, not from\na list such as --cswap=a,b, not by a herdr switch. A launch that names it is\nrefused. Its usage is not fetched in the background; its history stays. The\ndashboard lists it on the Accounts page only, dimmed. Agents already running\non it go on. `cswap enable <account>` undoes it."
    )]
    Disable {
        /// A name, a key such as claude-2, or an email
        account: String,
    },

    /// Show an account on dashboard pages again
    #[command(
        after_help = "Examples:\n  cswap show work all             on every page\n  cswap show work usage resets    on Usage and Resets\n\nPages: overview, analytics, usage, resets, or all. The Accounts page always\nlists every account."
    )]
    Show {
        /// A name, a key such as claude-2, or an email
        account: String,
        /// overview, analytics, usage, resets, or all
        #[arg(required = true)]
        pages: Vec<String>,
    },

    /// Leave an account off dashboard pages; its usage is still fetched
    #[command(
        after_help = "Examples:\n  cswap hide work analytics       not on Analytics\n  cswap hide work all             on the Accounts page only\n\nA page that leaves accounts out says how many beside its title, so its\ntotals are never partial without a word. Usage is still fetched and sampled."
    )]
    Hide {
        /// A name, a key such as claude-2, or an email
        account: String,
        /// overview, analytics, usage, resets, or all
        #[arg(required = true)]
        pages: Vec<String>,
    },

    /// Show or set an agent's default: where `cswap <agent>` starts
    #[command(
        alias = "default",
        after_help = "Examples:\n  cswap use claude            show it\n  cswap use claude work       always start on work\n  cswap use claude auto       let cswap pick at every launch\n  cswap use claude root       the agent's own login"
    )]
    Use {
        /// claude, codex, agy or grok
        agent: String,
        /// An account, `root` or `auto`
        account: Option<String>,
    },

    /// The agents' own logins
    #[command(alias = "defaults")]
    Root {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },

    /// Fetch usage now
    Refresh {
        /// One account; every signed-in one when left out
        account: Option<String>,
    },

    /// Bring an account's shared links up to date
    Sync {
        /// One account; all of them when left out
        account: Option<String>,
        /// Move files that hide a link to ~/.cswap/parked/ and relink
        #[arg(long)]
        repair: bool,
        /// Only report; change nothing
        #[arg(long, conflicts_with = "repair")]
        check: bool,
    },

    /// One instruction file for every agent
    #[command(
        after_help = "Examples:\n  cswap instructions                 the main file and who reads it\n  cswap instructions setup           copy ~/.claude/CLAUDE.md to ~/.cswap/instructions.md and link the agents to it\n  cswap instructions sync            link every agent in one go, making what is missing\n  cswap instructions unshare codex   Codex keeps a copy of its own\n  cswap instructions share codex     Codex reads the main file again\n  cswap instructions share agy --create   make ~/.gemini first, when Antigravity has not run yet\n  cswap instructions repair          put back links that a tool saved over\n  cswap instructions take claude     make Claude's own copy the main file\n  cswap instructions restore         bring the main file back from its backup\n  cswap instructions section on      add cswap's own short section to it\n\nThe main file is ~/.cswap/instructions.md. Each agent that shares it reads it\nthrough a link: ~/.claude/CLAUDE.md, ~/.codex/AGENTS.md, ~/.gemini/AGENTS.md.\nGrok reads Claude's. A file in the way is moved to ~/.cswap/parked/instructions/,\nnever deleted. ~/.cswap/instructions.backup.md follows the main file.\nAn agent's folder is made only for an agent that is installed. cswap never\nedits the text, except its own marked section when you turn it on."
    )]
    Instructions {
        #[command(subcommand)]
        what: Option<InstructionsCmd>,
    },

    /// Check for problems
    Doctor,

    /// Move the profiles of cswap 0.6 into ~/.cswap
    Migrate,

    /// Print shell integration for bash, zsh, fish or powershell
    #[command(
        after_help = "Add one line to your shell's rc file:\n  bash, zsh    eval \"$(cswap shell-init zsh)\"\n  fish         cswap shell-init fish | source\n  powershell   Invoke-Expression (& cswap shell-init powershell | Out-String)\n\nAfter that, `claude`, `codex`, `agy` and `grok` run through cswap."
    )]
    ShellInit {
        /// bash, zsh, fish or powershell
        shell: String,
    },

    /// PATH shims: agents started by other programs go through cswap too
    #[command(
        after_help = "Examples:\n  cswap shims                where they stand\n  cswap shims on             a shim for every installed agent\n  cswap shims on claude      only for Claude Code\n  cswap shims off            remove them and the PATH lines again\n\nA shim is a link named after an agent, in ~/.cswap/shims, which is put first\non PATH in your login files. A program that starts `claude` itself, such as\nherdr, then reaches cswap. Off by default. Linux and macOS."
    )]
    Shims {
        #[command(subcommand)]
        what: Option<ShimsCmd>,
    },

    /// Remove the background sampler, shims, shell lines and skill links
    #[command(
        after_help = "Removes the usage service, PATH shims, cswap shell lines and cswap skill\nlinks. It then shows how to remove the binary and ~/.cswap. That folder\nholds your logins."
    )]
    Uninstall {
        /// Do not ask first
        #[arg(short, long)]
        yes: bool,
    },

    /// Guided setup for shells, agents, shims, the skill and sampling
    #[command(
        after_help = "Examples:\n  cswap setup                    ask about each step\n  cswap setup --yes              take every recommended answer\n  cswap setup --server           the same, for a machine with no screen\n  cswap setup --yes --agents claude,codex   also install these agents\n\nThe installers run it after they put the binary in place. It wires your\nshells (one line in each rc file), offers the missing agents with their\nvendors' own installers, offers PATH shims (recommended when herdr is here)\nand links the cswap skill for your agents. It also offers background usage\nsampling and ends with what changed.\n`cswap uninstall` undoes all of it except the agents it installed.\nSafe to run again: what is done already is left alone."
    )]
    Setup {
        /// Take every recommended answer without asking
        #[arg(short, long)]
        yes: bool,
        /// --yes for a headless machine: no dashboard hints
        #[arg(long)]
        server: bool,
        /// Leave the shells' rc files alone
        #[arg(long)]
        no_shell: bool,
        /// Install these agents when missing: claude,codex,agy,grok
        #[arg(long, value_name = "LIST")]
        agents: Vec<String>,
        /// PowerShell's profile; the Windows installer passes it
        #[arg(long, hide = true)]
        profile: Option<std::path::PathBuf>,
    },

    /// Install or update an agent with its vendor's own installer
    #[command(
        after_help = "Examples:\n  cswap install-agent            each agent, installed or not, with its version\n  cswap install-agent claude     install Claude Code, or update it\n  cswap install-agent codex -y   without asking\n\nIt shows the exact command and asks first. A missing agent gets its vendor's\ninstaller (Claude Code: curl -fsSL https://claude.ai/install.sh | bash).\nAn installed one gets its own update command, such as `claude update`.\nThe command runs in this terminal, then cswap checks `<agent> --version`."
    )]
    InstallAgent {
        /// claude, codex, agy or grok; every agent's state when left out
        agent: Option<String>,
        /// Do not ask first
        #[arg(short, long)]
        yes: bool,
    },

    /// The cswap skill for your agents: where it is linked
    #[command(
        after_help = "Examples:\n  cswap skill              where it is linked\n  cswap skill install      link it for every installed agent, after asking\n  cswap skill remove       remove the links again\n\nThe skill teaches an agent when and how to use cswap, and how to install it.\ncswap keeps it in ~/.cswap/skills/cswap; each agent gets a link to that folder:\n~/.claude/skills/cswap (Claude Code), ~/.agents/skills/cswap (Codex, Grok)\nand ~/.gemini/config/skills/cswap (Antigravity). Anything else already\ncalled cswap there is left alone."
    )]
    Skill {
        #[command(subcommand)]
        what: Option<SkillCmd>,
    },

    /// Show or refresh installed extensions
    #[command(
        after_help = "Extensions include the herdr layout, cswap skill, usage service, PATH shims and shell integration."
    )]
    Extensions {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
        #[command(subcommand)]
        what: Option<ExtensionsCmd>,
    },

    /// Install the latest release and refresh installed extensions
    #[command(
        visible_alias = "upgrade",
        after_help = "The new binary refreshes the herdr layout, skill, usage service and PATH shims
that are already installed. If cswap is current, it still refreshes them.
Run cswap extensions refresh to retry an extension refresh."
    )]
    Update {
        /// Only say whether a newer release exists
        #[arg(long)]
        check: bool,
    },
}

#[derive(Subcommand)]
enum ExtensionsCmd {
    /// Refresh installed extensions that have changed
    Refresh {
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
}

/// The top-level help, written by hand so the commands sit in groups.
fn help(p: &Paint) -> String {
    const W: usize = 26;
    let head = |s: &str| format!("{}\n", p.bold(s));
    // One row: the command padded to a fixed column, then what it does.
    let row = |cmd: &str, what: &str| format!("  {}{what}\n", p.info(&text::fit(cmd, W)));
    let mut out = String::new();

    out.push_str(&format!(
        "{} {}\nAccounts, usage and resets for your coding agents.\n\n",
        p.bold("cswap"),
        env!("CARGO_PKG_VERSION")
    ));

    // First, because an agent reads from the top and stops early.
    out.push_str(&head("FOR AGENTS"));
    out.push_str(&row(
        "cswap agent-info",
        "how an agent uses cswap. If you are one, read it first",
    ));
    out.push('\n');

    out.push_str(&head("USAGE"));
    out.push_str(&row("cswap", "open the dashboard"));
    out.push_str(&row(
        "cswap --last-page",
        "return to the last dashboard page and Analytics tab",
    ));
    out.push_str(&row(
        "cswap dashboard [page]",
        "open it on a page: usage, resets, …",
    ));
    out.push_str(&row(
        "cswap <agent> [args…]",
        "run an agent on the account it starts on",
    ));
    out.push_str(&row(
        "cswap --native <agent>",
        "run an agent on its own login, as --cswap=root",
    ));
    out.push_str(&row(
        "cswap start [--default]",
        "pick an agent and an account, then run it",
    ));
    out.push_str(&row(
        "cswap <command> [options]",
        "one of the commands below",
    ));

    out.push('\n');
    out.push_str(&head("AGENTS"));
    for a in Harness::ALL {
        out.push_str(&row(a.spec().bins[0], a.name()));
    }
    out.push_str("\n  Everything after the agent's name goes to the agent untouched, except:\n");
    for (flag, what) in wrap::FLAGS.iter().chain(&wrap::NATIVE_FLAGS) {
        out.push_str(&row(&format!("  {flag}"), what));
    }

    let groups: [(&str, &[(&str, &str)]); 4] = [
        (
            "LOOK",
            &[
                ("list", "every account and its state"),
                ("root", "the agents' own logins"),
                ("ps", "which agents are running, on which account"),
                ("usage [account]", "usage limits and when they reset"),
                (
                    "usage sample",
                    "sample due accounts and import Codex quota logs",
                ),
                ("usage service", "manage the background quota sampler"),
                (
                    "usage resets",
                    "observed resets and cycles (--json, --cache-pct)",
                ),
                (
                    "usage report",
                    "tokens and API list prices for this computer",
                ),
                (
                    "usage prices",
                    "each model's API price and its source (--refresh, --all, --json)",
                ),
                (
                    "usage scan",
                    "rebuild this computer's ledger from the agents' logs",
                ),
                ("resets", "spares, deadlines and approximate global resets"),
                (
                    "resets global",
                    "add, list [--json], edit or remove a local announcement",
                ),
                (
                    "models [agent]",
                    "models each agent runs, read live (--latest: newest per family)",
                ),
                ("suggest [agent]", "which account to use next, and why"),
            ],
        ),
        (
            "ACCOUNTS",
            &[
                ("add <agent> <name>", "add an account and sign in"),
                ("login <account>", "sign in again"),
                ("rename <account> <name>", "give an account another name"),
                (
                    "alias <account> [names…]",
                    "extra names an account answers to",
                ),
                (
                    "use <agent> [account]",
                    "the agent's default: where it starts",
                ),
                (
                    "disable <account>",
                    "never pick, launch or refresh it by itself",
                ),
                ("enable <account>", "switch a disabled account on again"),
                (
                    "hide <account> <pages>",
                    "leave it off dashboard pages: overview, usage, all, …",
                ),
                ("show <account> <pages>", "show it on those pages again"),
                ("remove <account>", "delete an account's login"),
            ],
        ),
        (
            "UPKEEP",
            &[
                ("refresh [account]", "fetch usage now"),
                (
                    "sync [account]",
                    "bring shared links up to date (--check, --repair)",
                ),
                (
                    "instructions",
                    "one instruction file for every agent (setup, share, section)",
                ),
                ("doctor", "check for problems"),
                ("migrate", "move the profiles of cswap 0.6 into ~/.cswap"),
            ],
        ),
        (
            "SETUP",
            &[
                (
                    "setup [--yes|--server]",
                    "guided setup: shells, agents, shims, the skill, sampling",
                ),
                (
                    "install-agent [agent]",
                    "install or update an agent with its vendor's installer",
                ),
                ("skill [install|remove]", "the cswap skill for your agents"),
                (
                    "shell-init <shell>",
                    "print shell integration: bash, zsh, fish, powershell",
                ),
                (
                    "update",
                    "install the latest release and refresh extensions (--check only looks)",
                ),
                (
                    "extensions [refresh]",
                    "show or refresh installed extensions (--json)",
                ),
                (
                    "shims [on|off]",
                    "PATH shims: agents started by other programs use cswap too",
                ),
                (
                    "uninstall",
                    "remove the usage service, shims, shell lines and skill links",
                ),
                (
                    "herdr ls | info <t>",
                    "terminals and accounts, or one agent's details (--json)",
                ),
                ("herdr menu", "installed agents and accounts as JSON"),
                (
                    "herdr trace",
                    "recent sidebar requests and results (--grep, --lines)",
                ),
                ("herdr path", "check whether launches go through cswap"),
                ("herdr status", "check the layout installation"),
                ("herdr sleep-policy", "when agents sleep and how they wake"),
                (
                    "herdr closed",
                    "list recently closed agents and plain terminals",
                ),
                (
                    "herdr reopen <key>",
                    "bring one closed agent or terminal back",
                ),
                (
                    "herdr machine",
                    "list, disconnect, reconnect or forget a machine",
                ),
                ("herdr service", "restore at login (status, on, off)"),
                (
                    "herdr switch <t> <acct>",
                    "move a herdr terminal's agent to another account",
                ),
                (
                    "herdr restart <t>",
                    "start a herdr terminal's agent again, same conversation",
                ),
                (
                    "herdr sleep | wake <t>",
                    "stop an idle agent to free memory; wake it where it was",
                ),
                (
                    "herdr save | restore",
                    "write down what runs in herdr; bring it back after a stop",
                ),
                (
                    "herdr install",
                    "put the cswap layout into herdr (--show switches to it)",
                ),
            ],
        ),
    ];
    for (title, rows) in groups {
        out.push('\n');
        out.push_str(&head(title));
        for (cmd, what) in rows {
            out.push_str(&row(cmd, what));
        }
    }

    out.push('\n');
    out.push_str(&head("RESETS"));
    out.push_str(
        "  Weekly, monthly or scheduled at the deadline. Banked uses a spare. Global
  covers all or selected accounts. Partial and reset mean a smaller or unclear drop.
  Register an estimate in DD/MM/YYYY HH:MM with a zone (System, UTC, PST,
  IST, an IANA name or an offset). Use cswap resets global -h for examples.
  Press g on Resets to add or e to edit. Use --account NAME or --all in the CLI.
  Earlier estimates (~) apply until that account receives the reset or time
  runs out. Press H in Analytics for history or use cswap resets global list.
  Suggestions and automatic account choice always use vendor deadlines.

",
    );
    out.push_str(&head("ACCOUNT NAMES"));
    out.push_str(&format!(
        "  Every account has a name ({}). It also answers to its aliases, its key\n  ({}), its number within the agent ({}) and its email. {} is the\n  agent's own login.\n",
        p.info("work"),
        p.info("claude-2"),
        p.info("2"),
        p.info("root")
    ));

    out.push('\n');
    out.push_str(&head("EXAMPLES"));
    out.push_str(&format!(
        "  claude --cswap=work                     {}\n",
        p.dim("with shell integration")
    ));
    out.push_str("  cswap codex --cswap=auto exec \"fix it\"\n");
    out.push_str("  cswap add claude work\n");
    out.push_str("  cswap start\n");
    out.push_str("  cswap resets global add codex \"21/12/2026 18:30\" PST\n");

    out.push('\n');
    out.push_str(&format!(
        "  {}\n",
        p.dim("cswap <command> -h    more on one command")
    ));
    out.push_str(&format!(
        "  {}\n",
        p.dim("files: ~/.cswap  ·  https://github.com/sidhanthapoddar99/claude-swap-rs")
    ));
    out
}

/// Which sign-in the options name, if one does.
fn said_where(remote: bool, here: bool) -> Option<manage::SignIn> {
    match (remote, here) {
        (true, _) => Some(manage::SignIn::Remote),
        (_, true) => Some(manage::SignIn::Here),
        _ => None,
    }
}

fn dashboard(page: Option<tui::app::Page>, last_page: bool) -> Result<()> {
    // The check runs beside the dashboard and is read from its cache there.
    let settings = store::Settings::load()?;
    if update::enabled(&settings) {
        std::thread::spawn(update::check_if_due);
    }
    match tui::run(page, last_page)? {
        Some(tui::app::Exit::Launch { key }) => {
            let (h, _) =
                store::parse_key(&key).ok_or_else(|| anyhow::anyhow!("bad account key {key}"))?;
            wrap::run(h, vec![format!("--cswap={key}")])
        }
        #[cfg(unix)]
        Some(tui::app::Exit::Restart { exe }) => {
            use std::os::unix::process::CommandExt;
            let error = std::process::Command::new(&exe)
                .args(std::env::args_os().skip(1))
                .exec();
            Err(error).with_context(|| format!("cannot restart {}", exe.display()))
        }
        None => {
            if let Some(v) = update::known_newer().filter(|_| update::enabled(&settings)) {
                eprintln!(
                    "{}",
                    Paint::stderr()
                        .dim(&format!("cswap {v} is out. Install it with: cswap update"))
                );
            }
            Ok(())
        }
    }
}

fn run() -> Result<ExitCode> {
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();

    // Started through a PATH shim, under an agent's own name: every word
    // belongs to the agent.
    if let Some(h) = shim::invoked_as() {
        wrap::run(h, args)?;
        return Ok(ExitCode::SUCCESS);
    }

    // An agent's name first: the rest belongs to the agent, word for word.
    if let Some(h) = args.first().and_then(|a| Harness::from_id(a)) {
        wrap::run(h, args[1..].to_vec())?;
        return Ok(ExitCode::SUCCESS);
    }
    // `--native` and an agent's name: the agent on its own login.
    if let Some(native) = wrap::native_form(&args) {
        let (h, args) = native?;
        wrap::run(h, args)?;
        return Ok(ExitCode::SUCCESS);
    }
    if args.is_empty() {
        dashboard(None, false)?;
        return Ok(ExitCode::SUCCESS);
    }

    let command = Cli::command().override_help(help(&Paint::stdout()));
    let cli = Cli::from_arg_matches(&command.get_matches())?;
    let Some(cmd) = cli.command else {
        dashboard(None, cli.last_page)?;
        return Ok(ExitCode::SUCCESS);
    };
    // Commands whose output is read by a program, or that start an agent,
    // stay silent about updates.
    let quiet = matches!(
        cmd,
        Cmd::ShellInit { .. }
            | Cmd::Resets { action: Some(_) }
            | Cmd::AgentInfo
            | Cmd::Start { .. }
            | Cmd::Dashboard { .. }
            | Cmd::Update { .. }
            | Cmd::Extensions { .. }
            | Cmd::Setup { .. }
            | Cmd::Ps { json: true }
            | Cmd::List { json: true }
            | Cmd::Root { json: true }
            | Cmd::Models { .. }
            | Cmd::Usage { what: Some(_), .. }
            | Cmd::Herdr { .. }
    );
    let mut ok = true;
    match cmd {
        Cmd::AgentInfo => print!("{}", agent_info::text()),
        Cmd::Dashboard { page } => {
            let page = match page {
                Some(word) => Some(tui::app::Page::named(&word).with_context(|| {
                    let all: Vec<String> = tui::app::Page::ALL
                        .iter()
                        .map(|p| p.title().to_lowercase())
                        .collect();
                    format!("'{word}' is not a page. Use one of: {}", all.join(", "))
                })?),
                None => None,
            };
            dashboard(page, false)?
        }
        Cmd::Start {
            default,
            agent,
            args,
        } => cli::start(default, agent.as_deref(), args)?,
        Cmd::Ps { json } => cli::ps(json)?,
        Cmd::Herdr { what } => match what {
            HerdrCmd::Menu => herdr::menu_cmd()?,
            HerdrCmd::Ls { json } => herdr::ls_cmd(json)?,
            HerdrCmd::Info { terminal, json } => herdr::info_cmd(&terminal, json)?,
            HerdrCmd::Trace { lines, grep } => herdr::trace_cmd(lines, grep.as_deref())?,
            HerdrCmd::Switch {
                terminal,
                account,
                fresh,
                force,
                json,
            } => herdr::switch_cmd(&terminal, &account, herdr::Allow { fresh, force }, json)?,
            HerdrCmd::Restart {
                terminal,
                fresh,
                force,
                json,
            } => herdr::restart_cmd(&terminal, herdr::Allow { fresh, force }, json)?,
            HerdrCmd::Sleep {
                terminal,
                auto,
                json,
            } => herdr_sleep::sleep_cmd(&terminal, auto, json)?,
            HerdrCmd::Wake { terminal, json } => herdr_sleep::wake_cmd(&terminal, json)?,
            HerdrCmd::SleepPolicy { json } => herdr_sleep::policy_cmd(json)?,
            HerdrCmd::Sleeper { data } => herdr_sleep::sleeper_cmd(&data)?,
            HerdrCmd::Landing {
                terminal,
                account,
                session,
            } => herdr_sleep::landing_cmd(&terminal, &account, &session)?,
            HerdrCmd::Save {
                auto,
                changed,
                json,
            } => herdr_saved::save_cmd(auto, changed, json)?,
            HerdrCmd::Path { fix, auto, json } => {
                let ask = match (fix, auto) {
                    (true, _) => herdr_path::Ask::Fix,
                    (_, true) => herdr_path::Ask::Auto,
                    _ => herdr_path::Ask::Look,
                };
                ok = herdr_path::path_cmd(ask, json)?
            }
            HerdrCmd::Restore {
                terminals,
                dry_run,
                fresh,
                previous,
                asleep,
                plain,
                dismiss,
                claim,
                json,
            } => {
                let how = herdr_saved::How {
                    dry_run,
                    fresh,
                    previous,
                    asleep,
                    plain_only: plain,
                };
                if dismiss {
                    herdr_saved::dismiss_cmd(&terminals, json)?
                } else {
                    ok = herdr_saved::restore_cmd(&terminals, how, claim, json)?
                }
            }
            HerdrCmd::Service { action, json } => match action {
                HerdrServiceCmd::On => herdr_service::on_cmd(json)?,
                HerdrServiceCmd::Off => herdr_service::off_cmd(json)?,
                HerdrServiceCmd::Status => ok = herdr_service::status_cmd(json)?,
                HerdrServiceCmd::Run => herdr_service::run_cmd()?,
            },
            HerdrCmd::Closed { forget, json } => herdr_closed::closed_cmd(&forget, json)?,
            HerdrCmd::Reopen { key, json } => ok = herdr_closed::reopen_cmd(&key, json)?,
            HerdrCmd::Machine { what, name, json } => {
                herdr_machines::machine_cmd(&what, name.as_deref(), json)?
            }
            HerdrCmd::Install { show, json } => integration::install_cmd(show, json)?,
            HerdrCmd::Status { json } => ok = integration::status_cmd(json)?,
        },
        Cmd::List { json } => cli::list(json)?,
        Cmd::Usage {
            account,
            refresh,
            what,
        } => match what {
            None => cli::usage(account.as_deref(), refresh)?,
            Some(UsageCmd::Sample { quiet, json }) => usage::sampler::command(quiet, json)?,
            Some(UsageCmd::Service { action, json }) => {
                use usage::service::Action;
                let action = match action {
                    UsageServiceCmd::On => Action::On,
                    UsageServiceCmd::Off => Action::Off,
                    UsageServiceCmd::Status => Action::Status,
                };
                usage::service::command(action, json)?;
            }
            Some(UsageCmd::Resets {
                account,
                json,
                cache_pct,
            }) => usage::resets_cmd(account.as_deref(), json, cache_pct)?,
            Some(UsageCmd::Report {
                days,
                since,
                by,
                json,
            }) => {
                let range = since.map_or(
                    usage::ledger::Range::Days(days.unwrap_or(30)),
                    usage::ledger::Range::Since,
                );
                cli::usage_report(range, by, json)?;
            }
            Some(UsageCmd::Scan { .. }) => cli::usage_scan()?,
            Some(UsageCmd::Prices {
                refresh,
                all,
                json,
                what: None,
            }) => ok = usage::prices::table::command(refresh, all, json)?,
            Some(UsageCmd::Prices {
                what:
                    Some(UsagePricesCmd::Update {
                        background,
                        directory,
                        unpriced,
                    }),
                ..
            }) => {
                let directory = directory.unwrap_or_else(paths::usage_dir);
                let updated = usage::prices::update(&directory, background, &unpriced)?;
                for (source, result) in updated.sources() {
                    match result {
                        Ok(count) if !background => {
                            println!("Updated {count} prices from {source}.")
                        }
                        Ok(_) => {}
                        Err(error) => {
                            eprintln!("cswap: {error:#}");
                            ok = false;
                        }
                    }
                }
            }
        },
        Cmd::Resets { action: None } => cli::resets()?,
        Cmd::Resets {
            action: Some(action),
        } => action.run()?,
        Cmd::Models {
            agent,
            latest,
            refresh,
            json,
            text,
            background,
        } => {
            ok = models::command(models::Ask {
                agent: agent.as_deref(),
                latest,
                refresh,
                json,
                text,
                background,
            })?
        }
        Cmd::Suggest { agent } => cli::suggest_cmd(agent.as_deref())?,
        Cmd::Add {
            agent,
            name,
            remote,
            here,
        } => cli::add(&agent, name.as_deref(), said_where(remote, here))?,
        Cmd::Login {
            account,
            remote,
            here,
        } => cli::login(&account, said_where(remote, here))?,
        Cmd::Remove { account, yes } => cli::remove(&account, yes)?,
        Cmd::Rename { account, name } => cli::rename(&account, &name)?,
        Cmd::Alias {
            account,
            aliases,
            clear,
        } => cli::alias(&account, &aliases, clear)?,
        Cmd::Use { agent, account } => cli::use_cmd(&agent, account.as_deref())?,
        Cmd::Enable { account } => cli::enable_cmd(&account, true)?,
        Cmd::Disable { account } => cli::enable_cmd(&account, false)?,
        Cmd::Show { account, pages } => cli::show_cmd(&account, &pages, true)?,
        Cmd::Hide { account, pages } => cli::show_cmd(&account, &pages, false)?,
        Cmd::Root { json } => cli::root(json)?,
        Cmd::Refresh { account } => cli::refresh_cmd(account.as_deref())?,
        Cmd::Extensions { json, what } => match what {
            None => ok = extensions::run(json, false)?,
            Some(ExtensionsCmd::Refresh { json: refresh_json }) => {
                ok = extensions::run(json || refresh_json, true)?
            }
        },
        Cmd::Sync {
            account,
            repair,
            check,
        } => cli::sync_cmd(account.as_deref(), repair, check)?,
        Cmd::Instructions { what } => match what {
            None => cli::instructions_status()?,
            Some(InstructionsCmd::Setup { from }) => cli::instructions_setup(from.as_deref())?,
            Some(InstructionsCmd::Sync) => cli::instructions_sync()?,
            Some(InstructionsCmd::Share { agent, create }) => {
                cli::instructions_share(&agent, create)?
            }
            Some(InstructionsCmd::Unshare { agent }) => cli::instructions_unshare(&agent)?,
            Some(InstructionsCmd::Repair { agent }) => cli::instructions_repair(agent.as_deref())?,
            Some(InstructionsCmd::Take { agent }) => cli::instructions_take(&agent)?,
            Some(InstructionsCmd::Restore) => cli::instructions_restore()?,
            Some(InstructionsCmd::Section { what }) => match what {
                None => cli::instructions_section_status()?,
                Some(SectionCmd::On) => cli::instructions_section(true, false)?,
                Some(SectionCmd::Off) => cli::instructions_section(false, false)?,
                Some(SectionCmd::Update) => cli::instructions_section(true, true)?,
            },
        },
        Cmd::Setup {
            yes,
            server,
            no_shell,
            agents,
            profile,
        } => setup::run(setup::Options {
            yes,
            server,
            no_shell,
            agents,
            profile,
        })?,
        Cmd::InstallAgent { agent: None, .. } => agent_install::list_cmd()?,
        Cmd::InstallAgent {
            agent: Some(agent),
            yes,
        } => agent_install::install_cmd(&agent, yes, cli::confirm)?,
        Cmd::Skill { what: None } => skill::status_cmd()?,
        Cmd::Skill {
            what: Some(SkillCmd::Install { yes }),
        } => skill::install_cmd(yes, cli::confirm)?,
        Cmd::Skill {
            what: Some(SkillCmd::Remove),
        } => skill::remove_cmd()?,
        Cmd::Doctor => ok = cli::doctor()?,
        Cmd::Migrate => migrate::run()?,
        Cmd::ShellInit { shell } => cli::shell_init(&shell)?,
        Cmd::Update { check } => update::run(check)?,
        Cmd::Shims { what: None } => ok = cli::shims_status()?,
        Cmd::Shims {
            what: Some(ShimsCmd::On { agents }),
        } => cli::shims_on(&agents)?,
        Cmd::Shims {
            what: Some(ShimsCmd::Off),
        } => cli::shims_off()?,
        Cmd::Uninstall { yes } => cli::uninstall(yes)?,
    }
    if !quiet {
        if let Ok(settings) = store::Settings::load() {
            update::nudge(&settings);
        }
    }
    Ok(if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// Stack for the thread that runs cswap. Windows gives the main thread only
/// 1 MB, which an unoptimised build of the command dispatch outgrows; every
/// platform gets the same room so a build behaves the same everywhere.
const STACK_BYTES: usize = 16 * 1024 * 1024;

fn main() -> ExitCode {
    let worker = std::thread::Builder::new()
        .name("cswap".into())
        .stack_size(STACK_BYTES)
        .spawn(run);
    let outcome = match worker {
        Ok(handle) => match handle.join() {
            Ok(outcome) => outcome,
            // The panic message is already printed by the panic hook.
            Err(_) => return ExitCode::FAILURE,
        },
        Err(e) => Err(anyhow::anyhow!("could not start: {e}")),
    };
    match outcome {
        Ok(code) => code,
        Err(e) => {
            eprintln!("{} {e:#}", Paint::stderr().bad("cswap:"));
            ExitCode::FAILURE
        }
    }
}
