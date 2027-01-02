//! Herdr keeps agents in terminals that stay alive. This is what cswap does
//! for it: say which account the agent in a terminal runs on, list what a
//! launch menu can offer, and move a running agent to another account without
//! losing its conversation, or start it again on the account it is on.
//!
//! A switch stops the agent, waits for a shell in its place, and types the
//! launch on the new account with the arguments that resume the conversation.
//! The terminal, its tab, its place and its sub-agents stay as they are.
//! A restart is the same on the account the agent already runs on: it comes
//! back as the program on disk now, with its settings read again.
//!
//! Between the agent leaving and the launch being typed the terminal is a
//! bare shell, and herdr types whatever is sent to the terminal into it: a
//! sub-agent's report, for one. Such text is lost, and it can leave the
//! shell waiting for the end of a quote, where the launch would be swallowed
//! too. So an agent whose sub-agents are still working is left alone unless
//! forced, the prompt is cleared before the launch is typed, and the launch
//! is typed again when it did not run.
//! Herdr is driven through its own command, `hc`.
//!
//! There are two kinds of terminal. In one a shell started the agent, and the
//! shell is there again when the agent leaves on Ctrl+C. In the other the
//! agent is the terminal's own program: when it exits, the terminal ends. But
//! herdr puts a shell in place of a kept terminal's program when that program
//! is killed, so there cswap turns keeping on and kills the agent.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};

use crate::cli::{self, Ctx};
use crate::harness::Harness;
use crate::herdr_guard;
use crate::sessions::{self, Live, Talk};
use crate::store::{Account, Registry};
use crate::{manage, platform, view};

/// Programs that leave a prompt behind when the agent they ran ends.
const SHELLS: [&str; 9] = [
    "zsh", "bash", "fish", "sh", "dash", "ksh", "nu", "pwsh", "xonsh",
];

/// The label on a terminal cswap starts for itself, such as a footer
/// dashboard: the agents list never shows it (`UTILITY` in
/// mods/cswap-agents/decide.js).
pub const UTILITY_LABEL: &str = "cswap.utility";

/// The footer's dashboards by name, for those started before the label
/// (`UTILITY_NAMES` in mods/cswap-agents/decide.js).
const UTILITY_NAMES: [&str; 2] = ["cswap-dashboard", "fastgate-dashboard"];

/// What a terminal is to cswap: the one place Rust decides it, as
/// `kindOf` does in mods/cswap-agents/decide.js.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A coding agent in front: it reports a status, or cswap knows it.
    Agent,
    /// cswap's sleeper holds an agent there.
    Sleeper,
    /// cswap's own, such as a footer dashboard.
    Utility,
    /// Anything else: a shell, leaf, htop, a dev server.
    Plain,
}

/// Is this terminal on this machine? Another machine's is `devbox/t7`.
pub(crate) fn here(address: &str) -> bool {
    !address.contains('/')
}

/// Statuses in which an agent is in the middle of a turn.
const BUSY: [&str; 2] = ["working", "blocked"];

/// Read the replay options cswap saved before it applied folder trust.
pub(crate) fn recorded_options(h: Harness, pid: u32) -> Result<Vec<String>> {
    use crate::harness::launch;
    if let Some(options) = sessions::env_of(pid, launch::REPLAY_ENV)
        .and_then(|raw| launch::recorded_options(&raw, pid))
    {
        return Ok(options);
    }
    let old_args = sessions::command_line(pid);
    if old_args.is_empty() {
        bail!("cannot read the command line of process {pid}");
    }
    launch::legacy_options(h, old_args.get(1..).unwrap_or_default())
}

/// Run `hc` and return what it printed. `CSWAP_HC` names another program,
/// which is what the tests use.
pub(crate) fn hc(args: &[&str]) -> Result<String> {
    hc_output(args, false)?.context("hc returned no output")
}

// hc reserves exit code 3 for not_found. A connection failure must never
// be taken as permission to start a second terminal.
fn hc_output(args: &[&str], allow_missing: bool) -> Result<Option<String>> {
    let bin = std::env::var_os("CSWAP_HC").unwrap_or_else(|| "hc".into());
    let out = Command::new(&bin)
        .args(args)
        // With no sender, a send is typed as it is, without an `<hc>` tag.
        .env_remove("HC_TERMINAL_ID")
        .output()
        .context("herdr's `hc` could not be run: is herdr installed?")?;
    if allow_missing && out.status.code() == Some(3) {
        return Ok(None);
    }
    if !out.status.success() {
        bail!(
            "hc {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(Some(String::from_utf8_lossy(&out.stdout).to_string()))
}

/// How often a watch reads a terminal: each round starts this long after the
/// one before, however long its own reads took.
pub(crate) const POLL: Duration = Duration::from_millis(100);

/// Paces the rounds of a watch to one every `POLL`.
pub(crate) struct Tick(Instant);

impl Tick {
    pub(crate) fn new() -> Tick {
        Tick(Instant::now())
    }

    /// Sleep until the next round is due.
    pub(crate) fn wait(&mut self) {
        let next = self.0 + POLL;
        let now = Instant::now();
        if next > now {
            std::thread::sleep(next - now);
            self.0 = next;
        } else {
            self.0 = now;
        }
    }
}

/// How long a send may take to type its line: herdr holds a line back for a
/// person's draft for up to 60 s, then waits 5 s for an agent turn (short in
/// unit tests).
const SEND_LIMIT: Duration = if cfg!(test) {
    Duration::from_secs(2)
} else {
    Duration::from_secs(90)
};

/// A `hc send` that types a launch at a shell. herdr types the line at
/// once, then waits up to 5 s for an agent turn the text started, which a
/// shell never starts. That wait is not the launch's, so the send runs
/// beside the watch for the launch. It is stopped only once its line was
/// seen on the screen: herdr's docs do not say that a stopped send drops a
/// line it still holds back, so one that was not seen is waited for.
struct Typing {
    child: Child,
    what: String,
    ended: bool,
    begun: Instant,
    t: String,
    /// The line, as the screen shows it, without its spaces.
    line: String,
    /// How often the screen showed the line before the send; none when the
    /// screen could not be read then, and so cannot prove the line came.
    before: Option<usize>,
    /// Did the screen show the line once more than before the send?
    seen: bool,
}

/// How often `screen` shows `line`, both read without their spaces, so a
/// line the terminal wrapped still counts.
fn shows(screen: &str, line: &str) -> usize {
    let flat: String = screen.split_whitespace().collect();
    if line.is_empty() {
        return 0;
    }
    flat.matches(line).count()
}

impl Typing {
    fn start(t: &str, line: &str) -> Result<Typing> {
        let flat: String = line.split_whitespace().collect();
        let before = herdr_guard::screen(t).ok().map(|s| shows(&s, &flat));
        let bin = std::env::var_os("CSWAP_HC").unwrap_or_else(|| "hc".into());
        let child = Command::new(&bin)
            .args(["send", t, line])
            // With no sender, the line is typed as it is, without an `<hc>` tag.
            .env_remove("HC_TERMINAL_ID")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .context("herdr's `hc` could not be run: is herdr installed?")?;
        Ok(Typing {
            child,
            what: format!("hc send {t} {line}"),
            ended: false,
            begun: Instant::now(),
            t: t.to_string(),
            line: flat,
            before,
            seen: false,
        })
    }

    /// Read the screen for the line, until it was seen once.
    fn look(&mut self) {
        let Some(before) = self.before.filter(|_| !self.seen) else {
            return;
        };
        self.seen = herdr_guard::screen(&self.t).is_ok_and(|s| shows(&s, &self.line) > before);
    }

    /// Has the send ended? Its error, as `hc` gives it, when it failed.
    fn ended(&mut self) -> Result<bool> {
        if self.ended {
            return Ok(true);
        }
        match self.child.try_wait()? {
            None => Ok(false),
            Some(status) => self.end(status).map(|()| true),
        }
    }

    fn end(&mut self, status: ExitStatus) -> Result<()> {
        self.ended = true;
        if status.success() {
            return Ok(());
        }
        let mut err = String::new();
        if let Some(mut out) = self.child.stderr.take() {
            let _ = out.read_to_string(&mut err);
        }
        bail!("{}: {}", self.what, err.trim())
    }
}

impl Drop for Typing {
    /// Once its line was seen, all the send has left is its wait for an
    /// agent turn, and it is stopped. Otherwise it is waited for, up to
    /// `SEND_LIMIT` in all.
    fn drop(&mut self) {
        if self.ended {
            return;
        }
        if !self.seen {
            while self.begun.elapsed() < SEND_LIMIT {
                if !matches!(self.child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(POLL);
            }
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// What herdr says about one terminal.
pub(crate) struct Terminal {
    pub(crate) address: String,
    pub(crate) live: bool,
    /// `working`, `idle`, `blocked`, `done`; none for a plain program.
    pub(crate) status: Option<String>,
    /// The terminal's own program: its shell, or the agent it was started as.
    pub(crate) pid: Option<u32>,
    /// The program in front, which is the agent while one runs, as herdr
    /// last saw it.
    pub(crate) front: Option<u32>,
    /// Is the program in front a shell, waiting at its prompt?
    pub(crate) front_shell: bool,
    /// Is the terminal's own program a shell, with the agent started in it?
    pub(crate) shell: bool,
    /// Does herdr put a shell in place of the program when it is killed?
    pub(crate) keep: bool,
    /// The name it was given, if any.
    pub(crate) name: Option<String>,
    /// The folder it was started in.
    pub(crate) cwd: Option<String>,
    /// The terminal it was started from.
    pub(crate) parent: Option<String>,
    /// Does it go on when its parent's program ends?
    pub(crate) outlive: bool,
    /// Are notes about it typed into its parent?
    pub(crate) notify: bool,
    /// The command line of the program in front, when herdr says.
    pub(crate) front_argv: Vec<String>,
    /// The agent's own helpers inside its process (herdr's `records`) that
    /// are in a turn, by their title.
    pub(crate) inner_working: Vec<String>,
    /// Does it carry the label that marks a sleeping agent?
    pub(crate) asleep_label: bool,
    /// Is it pinned in the cswap layout's agents list on this computer?
    pub(crate) pinned: bool,
    pub(crate) where_label: Option<String>,
    /// The herdr space it was last shown in, by id, from its labels.
    pub(crate) space: Option<String>,
    /// Did cswap start it for itself (`UTILITY_LABEL`)?
    pub(crate) utility: bool,
    /// The command line it was started with: its shell, or the program.
    pub(crate) argv: Vec<String>,
    /// The folder of the program in front, which for a shell at its prompt
    /// is where the person is now.
    pub(crate) front_cwd: Option<String>,
    /// When herdr made it, in ms since 1970: with the address, one terminal
    /// for all time.
    pub(crate) created_ms: Option<i64>,
    /// The name cswap's list shows for it (`cswap.name`).
    pub(crate) name_label: Option<String>,
    /// What a restore does with it, when someone chose (`herdr_plain::POLICY_LABEL`).
    pub(crate) policy_label: Option<String>,
    /// Why a finished terminal ended, as herdr says ("exited", "killed").
    pub(crate) reason: Option<String>,
    /// Its program's exit code, when it exited.
    pub(crate) exit_code: Option<i64>,
}

impl Terminal {
    /// Is herdr still to bring it back: kept, ended, and not by an exit of
    /// its own or a kill, which herdr leaves final? With neither reason nor
    /// exit code known it counts as coming back: waiting is safe, a second
    /// terminal is not.
    pub(crate) fn recovering(&self) -> bool {
        !self.live
            && self.keep
            && self.exit_code.is_none()
            && !matches!(self.reason.as_deref(), Some("exited" | "killed"))
    }

    pub(crate) fn get(t: &str) -> Result<Terminal> {
        Self::lookup(t)?.with_context(|| format!("no terminal {t}"))
    }

    pub(crate) fn lookup(t: &str) -> Result<Option<Terminal>> {
        let Some(raw) = hc_output(&["get", t, "--json"], true)? else {
            return Ok(None);
        };
        let v: Value = serde_json::from_str(&raw).context("hc get did not print JSON")?;
        if !matches!(v["state"].as_str(), Some("live" | "finished")) {
            bail!("hc get {t} did not report a terminal state");
        }
        Ok(Some(Terminal::from_json(&v, t)))
    }

    /// The terminal as `hc get --json` describes it.
    pub(crate) fn from_json(v: &Value, t: &str) -> Terminal {
        let name = |path: &str| {
            Path::new(path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string()
        };
        let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
        let program = name(v["argv"][0].as_str().unwrap_or_default());
        let pid_of = |v: &Value| v.as_u64().and_then(|p| u32::try_from(p).ok());
        let pid = pid_of(&v["pid"]);
        // herdr leaves out a program that hides its process, as Codex does.
        // The kernel still says who is in front. Another user's program, such
        // as the shell of `sudo -i`, stays left out.
        let address = v["address"].as_str().unwrap_or(t).to_string();
        let hidden = pid
            .filter(|_| v["state"] == "live" && v["foreground"].is_null())
            .filter(|_| here(&address) && here(t))
            .and_then(sessions::foreground_of)
            .filter(|&pid| sessions::ours(pid))
            .and_then(|pid| Some((pid, sessions::program(pid)?)));
        let front = match &hidden {
            Some((_, program)) => program.clone(),
            None => name(v["foreground"]["name"].as_str().unwrap_or_default()),
        };
        let hidden = hidden.map(|(pid, _)| pid);
        let words = |v: &Value| -> Vec<String> {
            v.as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(|w| w.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut inner_working: Vec<String> = v["records"]
            .as_object()
            .map(|all| {
                all.iter()
                    .filter(|(_, r)| r["state"].as_str().is_some_and(|s| BUSY.contains(&s)))
                    .map(|(id, r)| r["title"].as_str().unwrap_or(id).to_string())
                    .collect()
            })
            .unwrap_or_default();
        inner_working.sort();
        Terminal {
            address,
            live: v["state"] == "live",
            status: v["status"]["state"].as_str().map(str::to_string),
            pid,
            front: hidden.or_else(|| pid_of(&v["foreground"]["pid"])),
            front_shell: SHELLS.contains(&front.as_str()),
            shell: SHELLS.contains(&program.as_str()),
            keep: v["keep"] == true,
            name: text(&v["name"]),
            cwd: text(&v["cwd"]),
            parent: text(&v["parent"]),
            outlive: v["die_with_parent"] == false,
            notify: v["notify"] != false,
            front_argv: hidden.map_or_else(
                || words(&v["foreground"]["argv"]),
                |pid| {
                    let mut argv = sessions::command_line(pid);
                    // Each word ends in a NUL, so the last split is empty.
                    if argv.last().is_some_and(String::is_empty) {
                        argv.pop();
                    }
                    argv
                },
            ),
            inner_working,
            asleep_label: v["labels"][crate::herdr_sleep::LABEL].is_string(),
            pinned: text(&v["labels"][crate::herdr_sleep::PIN_LABEL]).is_some()
                || text(&v["labels"][crate::herdr_sleep::PIN_MOVED_LABEL]).is_some(),
            where_label: text(&v["labels"]["where"]),
            space: text(&v["labels"]["herdr.space"]),
            utility: text(&v["labels"][UTILITY_LABEL]).is_some()
                || text(&v["name"]).is_some_and(|n| UTILITY_NAMES.contains(&n.as_str())),
            argv: words(&v["argv"]),
            front_cwd: text(&v["foreground"]["cwd"]),
            created_ms: v["created_ms"].as_i64(),
            name_label: text(&v["labels"]["cswap.name"]).map(|n| n.trim().to_string()),
            policy_label: text(&v["labels"][crate::herdr_plain::POLICY_LABEL]),
            reason: text(&v["reason"]),
            exit_code: v["exit_code"].as_i64(),
        }
    }

    /// What it is. `is_agent`: is this pid, or a parent of it, an agent
    /// cswap knows (`agent_of`)? An agent that reports a status counts
    /// even when cswap does not know its account.
    pub(crate) fn kind(&self, is_agent: impl Fn(u32) -> bool) -> Kind {
        if self.utility {
            Kind::Utility
        } else if crate::herdr_sleep::sleeper_argv(&self.front_argv) {
            Kind::Sleeper
        } else if self.status.is_some() || self.front.is_some_and(is_agent) {
            Kind::Agent
        } else {
            Kind::Plain
        }
    }

    pub(crate) fn busy(&self) -> bool {
        self.status.as_deref().is_some_and(|s| BUSY.contains(&s))
    }

    /// The program in front as the kernel has it: the leader of the
    /// terminal's foreground process group. The kernel tells at once; herdr
    /// sees a new program in front a few hundred ms later. None where the
    /// kernel cannot be read, and for a terminal on another machine, whose
    /// pids mean nothing here.
    pub(crate) fn kernel_front(&self) -> Option<u32> {
        self.pid
            .filter(|_| here(&self.address))
            .and_then(sessions::foreground_of)
    }

    /// The programs a launch may be seen running as: the kernel's program in
    /// front, and herdr's unless it is a shell. herdr names the program that
    /// reads the terminal, which can be a wrapper's child; the kernel names
    /// the group's leader.
    pub(crate) fn seen_in_front(&self) -> Vec<u32> {
        let herdr = self.front.filter(|_| !self.front_shell);
        let mut pids: Vec<u32> = self.kernel_front().into_iter().chain(herdr).collect();
        pids.dedup();
        pids
    }

    /// The program keys typed now go to, when cswap can be sure: herdr's
    /// program in front, not a shell, and the same one the kernel has in
    /// front where the kernel tells. When the two differ (a child of the
    /// agent in front, a wrapper, or herdr not caught up yet) none is.
    pub(crate) fn keys_to(&self) -> Option<u32> {
        let front = self.front.filter(|_| !self.front_shell)?;
        match self.kernel_front() {
            Some(kernel) if kernel != front => None,
            _ => Some(front),
        }
    }
}

/// The agent in a terminal: its account and its conversation.
pub(crate) struct Running<'a> {
    pub(crate) terminal: Terminal,
    pub(crate) acc: &'a Account,
    pub(crate) pid: u32,
    pub(crate) talk: Talk,
    /// The terminals under this one, at any depth, whose agent is in the
    /// middle of a turn: they report to this agent when they are done.
    pub(crate) working_under: Vec<String>,
}

/// One terminal as `hc ls` lists it: its address, the terminal it was
/// started from, and its agent's status.
type Listed = (String, Option<String>, Option<String>);

/// Every live terminal herdr has.
fn listed() -> Result<Vec<Listed>> {
    let v: Value =
        serde_json::from_str(&hc(&["ls", "--json"])?).context("hc ls did not print JSON")?;
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_string);
    Ok(v["terminals"]
        .as_array()
        .context("hc ls listed no terminals")?
        .iter()
        .filter_map(|t| Some((text(&t["address"])?, text(&t["parent"]), text(&t["status"]))))
        .collect())
}

/// The address of every live terminal herdr has.
pub(crate) fn live_addresses() -> Result<Vec<String>> {
    Ok(listed()?
        .into_iter()
        .map(|(address, _, _)| address)
        .collect())
}

/// The terminals under `t`, children and theirs, that are in a turn.
fn working_under(all: &[Listed], t: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut todo = vec![t.to_string()];
    let mut seen = vec![t.to_string()];
    while let Some(at) = todo.pop() {
        for (address, parent, status) in all {
            if parent.as_deref() != Some(at.as_str()) || seen.contains(address) {
                continue;
            }
            seen.push(address.clone());
            todo.push(address.clone());
            if status.as_deref().is_some_and(|s| BUSY.contains(&s)) {
                out.push(address.clone());
            }
        }
    }
    out.sort();
    out
}

/// The account whose agent is `pid`, or a parent of `pid`: a tool the agent
/// runs can be the program in front for a while.
pub(crate) fn agent_of(c: &Ctx, pid: u32) -> Option<(&Account, u32)> {
    agent_in(&c.reg, &c.live, pid)
}

/// `agent_of` for a caller that has not read everything a command reads.
pub(crate) fn agent_in<'a>(reg: &'a Registry, live: &Live, pid: u32) -> Option<(&'a Account, u32)> {
    let mut at = pid;
    for _ in 0..8 {
        let hit = live
            .iter()
            .find(|(_, pids)| pids.contains(&at))
            .and_then(|(key, _)| reg.get(key));
        if let Some(acc) = hit {
            return Some((acc, at));
        }
        at = sessions::parent(at)?;
    }
    None
}

/// `agent_in` read now, from `pid` and its parents alone: what a watch asks
/// every round.
pub(crate) fn agent_now(reg: &Registry, pid: u32) -> Option<(&Account, u32)> {
    let mut at = pid;
    for _ in 0..8 {
        if let Some(acc) = sessions::account_of(reg, at).and_then(|key| reg.get(&key)) {
            return Some((acc, at));
        }
        at = sessions::parent(at)?;
    }
    None
}

/// Is the program `pid` the agent on account `key`, now?
pub(crate) fn runs_as(reg: &Registry, pid: u32, key: &str) -> bool {
    sessions::account_of(reg, pid).as_deref() == Some(key)
}

pub(crate) fn running<'a>(c: &'a Ctx, t: &str) -> Result<Running<'a>> {
    let terminal = Terminal::get(t)?;
    let name = terminal.address.clone();
    if !terminal.live {
        bail!("{name} has ended");
    }
    match terminal.kind(|pid| agent_of(c, pid).is_some()) {
        Kind::Sleeper => bail!("{name} is asleep. Wake it first: cswap herdr wake {name}"),
        Kind::Plain | Kind::Utility => {
            let what = terminal
                .front_argv
                .first()
                .map(|w| w.rsplit('/').next().unwrap_or(w).to_string())
                .unwrap_or_else(|| "a program".into());
            bail!("{name} is a plain terminal running {what}, not an agent")
        }
        Kind::Agent => {}
    }
    let (acc, pid) = terminal
        .front
        .and_then(|pid| agent_of(c, pid))
        .with_context(|| format!("{name} is not running an agent that cswap knows"))?;
    let talk = sessions::talk(acc.harness, pid, &acc.config_dir());
    let working_under = working_under(&listed()?, &terminal.address);
    Ok(Running {
        terminal,
        acc,
        pid,
        talk,
        working_under,
    })
}

/// Why this agent cannot be moved now, if it cannot.
pub(crate) fn why_not(r: &Running) -> Option<String> {
    let t = &r.terminal.address;
    if r.terminal.busy() {
        Some(format!(
            "{t} is in the middle of a turn. Try again when it stops."
        ))
    } else if !r.terminal.shell && !cfg!(unix) {
        Some(format!(
            "{t} has no shell behind its agent, and this system cannot put one there."
        ))
    } else {
        None
    }
}

/// Usage in a few words: `week 76% · 5h 12%`.
pub(crate) fn usage_note(c: &Ctx, acc: &Account) -> String {
    if !c.signed_in(acc) {
        return "not signed in".to_string();
    }
    match acc.snapshot() {
        Some(snap) => view::all_windows(snap)
            .iter()
            .map(|w| {
                format!(
                    "{} {:.0}%",
                    view::limit_label(snap, w, usize::MAX),
                    w.used_now(c.now)
                )
            })
            .collect::<Vec<_>>()
            .join(" · "),
        None => String::new(),
    }
}

/// One account as a menu row. `current` is the key of the account in use.
fn row(c: &Ctx, acc: &Account, current: Option<&str>) -> Value {
    let mut v = cli::account_json(c, acc);
    v["root"] = json!(acc.is_native());
    // What `--cswap=` takes to start on this account.
    v["selector"] = json!(selector(acc));
    v["usage"] = json!(usage_note(c, acc));
    v["current"] = json!(current == Some(acc.key().as_str()));
    v
}

/// The root login, then the enabled accounts: a disabled one is offered in
/// no menu.
fn rows(c: &Ctx, h: Harness, current: Option<&str>) -> Vec<Value> {
    offered(c, h)
        .into_iter()
        .map(|a| row(c, a, current))
        .collect()
}

/// The accounts a menu offers, in its order.
fn offered(c: &Ctx, h: Harness) -> Vec<&Account> {
    let (roots, rest): (Vec<&Account>, Vec<&Account>) = c
        .reg
        .of(h)
        .filter(|a| crate::access::may_auto_pick(a))
        .partition(|a| a.is_native());
    roots.into_iter().chain(rest).collect()
}

/// How `--cswap=` names an account in a line a person will read: its name
/// when that is one plain word, its key otherwise.
pub(crate) fn selector(acc: &Account) -> String {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    if acc.is_native() {
        "root".to_string()
    } else if plain(&acc.meta.label) {
        acc.meta.label.clone()
    } else {
        acc.key()
    }
}

pub(crate) fn quote(arg: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "-_=./:@,+".contains(c);
    if !arg.is_empty() && arg.chars().all(safe) {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

/// The line that starts `to`'s agent again, typed at the shell.
fn launch_line(to: &Account, options: &[String], resume: &[String]) -> String {
    let h = to.harness;
    let mut words = vec![
        "cswap".to_string(),
        h.id().to_string(),
        format!("--cswap={}", selector(to)),
    ];
    words.extend(options.iter().cloned());
    words.extend(resume.iter().cloned());
    words.iter().map(|w| quote(w)).collect::<Vec<_>>().join(" ")
}

fn gone_within(pid: u32, wait: Duration) -> bool {
    let until = Instant::now() + wait;
    loop {
        if !platform::pid_alive(pid) {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(40));
    }
}

/// Stop an agent that a shell started, the way a person would. An agent
/// leaves cleanly on Ctrl+C: once when it is idle, more with a draft or a
/// dialog open. The presses come quicker than an agent forgets the one
/// before. A signal is the last resort, because some agents leave the
/// terminal in their own mode when killed.
fn stop(t: &str, pid: u32, h: Harness) -> Result<()> {
    for press in 0..6 {
        hc(&["keys", t, "ctrl+c"])?;
        if gone_within(pid, after_press(press, h)) {
            return Ok(());
        }
    }
    if gone_within(pid, Duration::from_secs(2)) {
        return Ok(());
    }
    platform::terminate(pid, false);
    if gone_within(pid, Duration::from_secs(3)) {
        return Ok(());
    }
    bail!("the agent in {t} (pid {pid}) did not stop; nothing else was changed")
}

/// How long an agent gets to leave after Ctrl+C number `press` (from 0)
/// before the next. An idle Claude asks for a second press to leave, so it
/// follows soon; other agents may leave on one, and get their time to.
fn after_press(press: usize, h: Harness) -> Duration {
    Duration::from_millis(if press == 0 && h == Harness::Claude {
        150
    } else {
        350
    })
}

/// Stop an agent that is the terminal's own program. A clean exit would end
/// the terminal, and its place in the window with it. Herdr puts a shell in
/// place of a kept terminal's program only when that program is killed, so
/// keeping is turned on and the agent is killed. It is idle, and an agent
/// writes its conversation down as it goes, so nothing said is lost.
fn replace_with_shell(term: &Terminal, pid: u32) -> Result<()> {
    let t = &term.address;
    if !term.keep {
        hc(&["keep", t])?;
    }
    platform::terminate(pid, true);
    if !gone_within(pid, Duration::from_secs(3)) {
        bail!("the agent in {t} (pid {pid}) did not stop; nothing else was changed");
    }
    Ok(())
}

/// Wait until `seen` says yes about the terminal, for at most `wait`.
pub(crate) fn wait_for(
    t: &str,
    wait: Duration,
    seen: impl Fn(&Terminal) -> Result<bool>,
) -> Result<bool> {
    let until = Instant::now() + wait;
    let mut tick = Tick::new();
    loop {
        if seen(&Terminal::get(t)?)? {
            return Ok(true);
        }
        if Instant::now() >= until {
            return Ok(false);
        }
        tick.wait();
    }
}

/// What a switch or a restart did.
pub struct Switched {
    pub terminal: String,
    pub agent: Harness,
    pub from: String,
    pub to: String,
    /// The conversation it runs now; none when it started a new one. After
    /// Claude's copy, the copy.
    pub session: Option<String>,
    /// The conversation it was launched to resume, when it runs another now.
    pub copied_from: Option<String>,
    /// Was the agent seen running on the new account?
    pub started: bool,
    /// Claude copied the conversation to the new account, as its account
    /// guard asks (the original stays with the account that started it).
    pub copied: bool,
    /// What a person should be told: Claude asks something cswap left alone.
    pub note: Option<String>,
    pub line: String,
}

/// What the caller allows a switch or a restart to do.
#[derive(Debug, Clone, Copy, Default)]
pub struct Allow {
    /// A new conversation, when the running one cannot be told.
    pub fresh: bool,
    /// Going ahead while sub-agents are still working.
    pub force: bool,
}

/// Can an agent start on `target`? Asked before anything is stopped or
/// woken: a disabled account never starts again, not even for the agent that
/// runs on it now. `signed_in`: does `target` hold a login?
pub(crate) fn can_start(target: &Account, signed_in: bool) -> Result<()> {
    crate::access::check_launch(target)?;
    if !signed_in {
        bail!(
            "{} is not signed in: run `cswap login {}` first",
            target.title(),
            target.key()
        );
    }
    Ok(())
}

/// The accounts an agent of `h` can start on now, other than `except`: signed
/// in and enabled, the root login first.
pub(crate) fn ready_accounts<'a>(c: &'a Ctx, h: Harness, except: &str) -> Vec<&'a Account> {
    offered(c, h)
        .into_iter()
        .filter(|a| a.key() != except && c.signed_in(a))
        .collect()
}

/// The terminal `t` and the agent its sleeper holds, when one sleeps there.
fn asleep_in(t: &str) -> Result<Option<(Terminal, crate::herdr_saved::Entry)>> {
    let terminal = Terminal::get(t)?;
    let held = crate::herdr_sleep::sleeper_entry(&terminal.front_argv).filter(|_| terminal.live);
    Ok(held.map(|held| (terminal, held)))
}

/// Move the agent in terminal `t` to the account `to`.
pub fn switch(c: &Ctx, t: &str, to: &str, allow: Allow) -> Result<Switched> {
    if let Some((terminal, held)) = asleep_in(t)? {
        return switch_asleep(c, terminal, &held, to, allow);
    }
    let r = running(c, t)?;
    let target = c.reg.find(r.acc.harness, to)?;
    if target.key() == r.acc.key() {
        bail!(
            "{} already runs on {}. To start it again there: cswap herdr restart {}",
            r.terminal.address,
            target.title(),
            r.terminal.address
        );
    }
    relaunch(c, r, target, allow)
}

/// Stop the agent in terminal `t` and start it again on the account it is on,
/// in the same conversation. The new one is the program on disk now, which is
/// how an update to the agent, to cswap or to the agent's settings takes hold.
pub fn restart(c: &Ctx, t: &str, allow: Allow) -> Result<Switched> {
    let r = running(c, t)?;
    let target = r.acc;
    relaunch(c, r, target, allow)
}

/// Why an agent with sub-agents at work is left alone.
pub(crate) fn children_note(t: &str, working: &[String]) -> String {
    format!(
        "{t} has {} still working: {}. A report one of them sends while {t} is stopped \
         is typed into its shell and lost.",
        if working.len() == 1 {
            "a sub-agent".to_string()
        } else {
            format!("{} sub-agents", working.len())
        },
        working.join(", ")
    )
}

/// Is the agent on account `key` in front in `t`, live and not a shell,
/// as herdr and the kernel both have it? What a key needs.
pub(crate) fn runs_on(c: &Ctx, t: &str, key: &str) -> Result<bool> {
    Ok(keys_reach(&c.reg, &Terminal::get(t)?, key))
}

/// `runs_on` for a terminal already read.
fn keys_reach(reg: &Registry, term: &Terminal, key: &str) -> bool {
    term.live && term.keys_to().is_some_and(|pid| runs_as(reg, pid, key))
}

/// Is the agent on account `key` seen running in front in `t`, by the
/// kernel or by herdr? What a launch is seen by; never enough for a key.
pub(crate) fn seen_on(reg: &Registry, term: &Terminal, key: &str) -> bool {
    term.live
        && term
            .seen_in_front()
            .into_iter()
            .any(|pid| runs_as(reg, pid, key))
}

/// Does herdr count `t` as stopped on something: its agent waits on a
/// person, or ended its turn in an error?
pub(crate) fn blocked(t: &str) -> Result<bool> {
    Ok(stopped(Terminal::get(t)?.status.as_deref()))
}

/// herdr's status for the agent in `t`: `idle`, `working`, `blocked`...
pub(crate) fn status(t: &str) -> Result<Option<String>> {
    Ok(Terminal::get(t)?.status)
}

/// Is herdr's status one where the agent is stopped on something?
pub(crate) fn stopped(status: Option<&str>) -> bool {
    matches!(status, Some("blocked" | "error"))
}

/// Type the launch at the shell in `t` and wait for the agent to run on
/// `key`. Text that reached the shell first, such as a report meant for the
/// agent, can leave it waiting for the end of a quote, and a line typed there
/// never runs. So the prompt is cleared before the line is typed when the
/// shell was there all along (`clear`), and when the shell is still in front
/// a while after the line, the prompt is cleared and the line typed again.
/// A new shell is not cleared at first: a Ctrl+C would stop it reading its
/// own rc file. False when the agent is not seen running in the end.
pub(crate) fn launch(c: &Ctx, t: &str, line: &str, key: &str, clear: bool) -> Result<bool> {
    launch_until(t, line, clear, |term| seen_on(&c.reg, term, key))
}

/// Type `line` at the shell in `t`, as `launch` does, and wait until `runs`
/// says yes about the terminal.
pub(crate) fn launch_until(
    t: &str,
    line: &str,
    clear: bool,
    runs: impl Fn(&Terminal) -> bool,
) -> Result<bool> {
    // How long a shell may stay in front after the line before the line
    // counts as not run. A shell that was there runs it at once; one that
    // herdr has just started may still be loading.
    let settle = Duration::from_millis(if clear { 2500 } else { 8000 });
    for attempt in 0..3 {
        if clear || attempt > 0 {
            hc(&["keys", t, "ctrl+c"])?;
        }
        let mut send = Typing::start(t, line)?;
        crate::timing::mark("launch.typed");
        // The waits count from when the line is surely in: once the send has
        // ended. Before that herdr may still hold it back for a person's
        // draft, so the line is neither typed again nor given up on. The
        // agent may run before the send ends; the launch counts once the
        // screen showed the line, or the send ended.
        let mut typed: Option<Instant> = None;
        let mut tick = Tick::new();
        loop {
            send.look();
            let term = Terminal::get(t)?;
            if runs(&term) && (send.seen || send.ended()?) {
                crate::timing::mark("launch.running");
                return Ok(true);
            }
            if typed.is_none() && send.ended()? {
                typed = Some(Instant::now());
            }
            if let Some(at) = typed {
                let not_run = term.front_shell && at.elapsed() >= settle;
                if not_run || at.elapsed() >= Duration::from_secs(8) {
                    break;
                }
            }
            if typed.is_none() && send.begun.elapsed() >= SEND_LIMIT {
                bail!(
                    "herdr did not finish typing the launch in {t} within {} s; look at the terminal. The line: {line}",
                    SEND_LIMIT.as_secs()
                );
            }
            tick.wait();
        }
        // Something other than a shell is in front: the line ran, and what
        // it started is not to be interrupted.
        if !Terminal::get(t)?.front_shell {
            return Ok(false);
        }
    }
    Ok(false)
}

/// How long a new shell may take to be in front before a line is typed.
const PROMPT_WAIT: Duration = if cfg!(test) {
    Duration::from_millis(600)
} else {
    Duration::from_secs(10)
};

/// Type `line` at the shell in `t` once: when the shell is in front, and
/// never cleared or typed again, so a command that runs and ends at once
/// runs once. Done once herdr has the line: the screen shows it, or the
/// send ended. Unlike `launch_until`, nothing is watched for afterwards.
pub(crate) fn type_once(t: &str, line: &str) -> Result<()> {
    let ready = wait_for(t, PROMPT_WAIT, |term| {
        if !term.live {
            bail!("{t} ended before the line was typed");
        }
        Ok(term.front_shell)
    })?;
    if !ready {
        bail!(
            "no shell came up in {t} within {} s",
            PROMPT_WAIT.as_secs_f32()
        );
    }
    let mut send = Typing::start(t, line)?;
    let mut tick = Tick::new();
    loop {
        send.look();
        if send.seen || send.ended()? {
            return Ok(());
        }
        if send.begun.elapsed() >= SEND_LIMIT {
            bail!(
                "herdr did not finish typing in {t} within {} s; look at the terminal. The line: {line}",
                SEND_LIMIT.as_secs()
            );
        }
        tick.wait();
    }
}

/// Stop `h`'s agent, or the sleeper that holds one, which is program `old` in
/// `terminal`, and wait for a shell in its place. `line` is what starts it
/// again by hand, said when something goes wrong half way.
pub(crate) fn stop_to_shell(terminal: &Terminal, old: u32, h: Harness, line: &str) -> Result<()> {
    let t = &terminal.address;
    let back = if terminal.shell {
        stop(t, old, h)?;
        crate::timing::mark("stop.exited");
        // A shell takes the front; herdr notices a moment after the kernel.
        // The launch is typed only once both have.
        wait_for(t, Duration::from_secs(4), |term| {
            if !term.live {
                bail!("{t} ended with its agent. Start it again with: {line}");
            }
            Ok(term.front != Some(old) && term.kernel_front() != Some(old))
        })?
    } else {
        replace_with_shell(terminal, old)?;
        wait_for(t, Duration::from_secs(6), |term| {
            Ok(term.live && term.shell && term.front != Some(old))
        })?
    };
    if !back {
        bail!("the agent in {t} stopped but no shell came back. Start it again with: {line}");
    }
    crate::timing::mark("stop.shell");
    Ok(())
}

/// Refuse to stop what runs in `t` while its sub-agents `working` are in a
/// turn, unless the caller goes ahead anyway.
fn check_children(t: &str, working: &[String], allow: Allow) -> Result<()> {
    if !allow.force && !working.is_empty() {
        bail!(
            "{} Wait for them, or go ahead with `--force` and check on them afterwards.",
            children_note(t, working)
        );
    }
    Ok(())
}

/// Start the agent asleep in `terminal` on the account `to`, in the
/// conversation the sleeper holds. The account it slept on is not needed, so
/// this is the way on when that one is signed out, disabled or gone.
fn switch_asleep(
    c: &Ctx,
    terminal: Terminal,
    held: &crate::herdr_saved::Entry,
    to: &str,
    allow: Allow,
) -> Result<Switched> {
    let t = terminal.address.clone();
    let h = Harness::from_id(&held.agent)
        .with_context(|| format!("{t} holds an agent that cswap does not know"))?;
    let target = c.reg.find(h, to)?;
    can_start(target, c.signed_in(target))?;
    // Where a wake would start it: on the owner of its conversation.
    if crate::herdr_saved::on_owner(c, held).account == target.key() {
        bail!(
            "{t} sleeps on {} already. To wake it there: cswap herdr wake {t}",
            target.title()
        );
    }
    let held = &crate::herdr_saved::held_now(held, &terminal);
    if let Some(cwd) = held.cwd.as_deref().filter(|d| !Path::new(d).is_dir()) {
        bail!("the folder {t} ran in is gone: {cwd}");
    }
    if held.session.is_none() && !allow.fresh {
        bail!("cswap cannot tell which conversation {t} was in. `--fresh` starts a new one.");
    }
    check_children(&t, &working_under(&listed()?, &t), allow)?;
    let pid = terminal
        .front
        .with_context(|| format!("herdr does not say which program runs in {t}"))?;
    let options = crate::herdr_saved::following_model(&c.reg, held).options;
    // The shell behind a sleeper may be in another folder than its agent was.
    let launch = launch_line(target, &options, &held.resume);
    let line = match &held.cwd {
        Some(cwd) => format!("cd {} && {launch}", quote(cwd)),
        None => launch,
    };
    stop_to_shell(&terminal, pid, h, &line)?;
    // A sleeper that had to be killed could not take its label off.
    crate::herdr_sleep::unmark(&t);
    let from = c
        .reg
        .get(&held.account)
        .map_or_else(|| held.account_name.clone(), Account::title);
    start_on(
        c,
        target,
        Start {
            t,
            clear: terminal.shell,
            from,
            session: held.session.clone(),
            line,
        },
    )
}

/// Stop the agent `r` and start it on `target` with its conversation.
fn relaunch(c: &Ctx, r: Running, target: &Account, allow: Allow) -> Result<Switched> {
    let t = r.terminal.address.clone();
    let h = r.acc.harness;
    can_start(target, c.signed_in(target))?;
    if let Some(why) = why_not(&r) {
        bail!(why);
    }
    check_children(&t, &r.working_under, allow)?;
    let (session, resume) = match &r.talk {
        Talk::Open { id, resume } => (Some(id.clone()), resume.clone()),
        Talk::Fresh => (None, Vec::new()),
        Talk::Unknown if allow.fresh => (None, Vec::new()),
        Talk::Unknown => bail!(
            "cswap cannot tell which conversation {t} is in, so it was left alone. \
             `--fresh` goes ahead anyway and starts a new one."
        ),
    };
    // The conversation resumes on the model it last ran on, not the launch's.
    let options = crate::last_model::follow(
        &c.reg,
        r.acc,
        session.as_deref(),
        &recorded_options(h, r.pid)?,
    );
    let line = launch_line(target, &options, &resume);
    crate::timing::mark("check");
    stop_to_shell(&r.terminal, r.pid, h, &line)?;
    start_on(
        c,
        target,
        Start {
            t,
            clear: r.terminal.shell,
            from: r.acc.title(),
            session,
            line,
        },
    )
}

/// A launch to type at the shell that a stop left.
struct Start {
    /// The terminal.
    t: String,
    /// Was the shell there all along (`launch`)?
    clear: bool,
    /// The account it ran on, as a person reads it.
    from: String,
    /// The conversation the launch resumes.
    session: Option<String>,
    line: String,
}

/// Type the launch `s` on `target` and see it through Claude's question.
fn start_on(c: &Ctx, target: &Account, s: Start) -> Result<Switched> {
    let Start {
        t,
        clear,
        from,
        session,
        line,
    } = s;
    let h = target.harness;
    // Claude's account question: only one that shows after the launch counts.
    let asks = h == Harness::Claude && session.is_some();
    let before = if asks {
        herdr_guard::snapshot(&t)
    } else {
        None
    };
    let key = target.key();
    let started = launch(c, &t, &line, &key, clear)?;
    let landed = land(c, &t, &key, before, started, session.as_deref());
    // The next save, restore or wake resumes the conversation it runs now,
    // as its own files name it.
    if let Some(id) = landed.to_write(session.as_deref()) {
        if let Err(e) = crate::herdr_saved::note_running(c, &t, id) {
            eprintln!("cswap: {t} was not written down in the save: {e:#}");
        }
        crate::timing::mark("save");
    }
    Ok(Switched {
        terminal: t,
        agent: h,
        from,
        to: target.title(),
        copied_from: session.filter(|old| landed.session.as_ref() != Some(old)),
        session: landed.session,
        started: landed.started,
        copied: landed.copied,
        note: landed.note,
        line,
    })
}

/// What came of a launch that may resume a conversation.
pub(crate) struct Landed {
    /// Was the agent seen running, past Claude's question if it asked?
    pub(crate) started: bool,
    /// Claude copied the conversation to the account it runs on.
    pub(crate) copied: bool,
    /// What a person should be told: Claude asks something cswap left alone.
    pub(crate) note: Option<String>,
    /// The conversation it runs now: after a copy, the copy. The one it was
    /// launched with when that cannot be read.
    pub(crate) session: Option<String>,
    /// The conversation the agent's own files say it runs: none when they
    /// do not say yet. Only this is written down.
    pub(crate) learned: Option<String>,
}

impl Landed {
    /// The conversation to write down for the agent: only one its own files
    /// named, and only once it runs or runs another one than it resumed.
    pub(crate) fn to_write(&self, resumed: Option<&str>) -> Option<&str> {
        let id = self.learned.as_deref()?;
        (self.started || Some(id) != resumed).then_some(id)
    }
}

/// After a launch of `key`'s agent in `t` that resumes `session`: answer
/// Claude's account question if it asks (`before` is the screen before the
/// launch), then read which conversation the agent runs now. A copy is a
/// new conversation that the account it runs on owns, so that is the one
/// the next resume uses, and Claude does not ask again.
pub(crate) fn land(
    c: &Ctx,
    t: &str,
    key: &str,
    before: Option<String>,
    started: bool,
    session: Option<&str>,
) -> Landed {
    let claude = c.reg.get(key).is_some_and(|a| a.harness == Harness::Claude);
    // The launch may be seen by the kernel alone. A key needs herdr to see
    // the same Claude in front, which it does a moment later: the watch
    // starts once it does. When it never does, the launch counts as not
    // seen running, as when herdr alone watched it.
    let started = if started && claude && session.is_some() {
        let agreed = wait_for(t, Duration::from_secs(3), |term| {
            Ok(keys_reach(&c.reg, term, key))
        })
        .unwrap_or(false);
        crate::timing::mark("launch.agreed");
        agreed
    } else {
        started
    };
    let here = || runs_on(c, t, key);
    let says = || status(t);
    let w = herdr_guard::Watch {
        t,
        before,
        here: &here,
        status: &says,
    };
    let g = herdr_guard::after_launch(&w, started, session.is_some(), claude);
    crate::timing::mark("guard");
    // Claude's own file says which conversation it runs, whatever the watch
    // made of the screen. When Claude asked, a copy may still show the old
    // id for a moment, so it is read again for a little while.
    let asked = g.copied || g.note.is_some();
    let now = if started && session.is_some() {
        session_now(c, t, key, session, asked)
    } else {
        None
    };
    crate::timing::mark("session");
    let moved = now.is_some() && now.as_deref() != session;
    if claude && moved && !g.copied {
        // Claude resumed `session` and runs another conversation now: the
        // copy went through, though the watch did not see it end.
        let clear = herdr_guard::screen(t).is_ok_and(|s| herdr_guard::ready(&s))
            && !blocked(t).unwrap_or(true);
        return Landed {
            started: true,
            copied: true,
            note: (!clear).then(|| {
                format!("Claude copied the conversation, but shows something more in {t}; look at the terminal")
            }),
            session: now.clone(),
            learned: now,
        };
    }
    Landed {
        started: g.started,
        copied: g.copied,
        note: g.note,
        session: now.clone().or_else(|| session.map(str::to_string)),
        learned: now,
    }
}

/// The conversation of the agent on `key` in front in `t`, from its own
/// files, as `cswap herdr info` reads it. Claude writes a copy's id a moment
/// after the copy, so when Claude asked (`asked`) and the file still shows
/// the old id, it is read again for a little while.
fn session_now(c: &Ctx, t: &str, key: &str, old: Option<&str>, asked: bool) -> Option<String> {
    let until = Instant::now() + Duration::from_secs(3);
    let mut tick = Tick::new();
    loop {
        let id = Terminal::get(t)
            .ok()
            .and_then(|term| {
                term.seen_in_front()
                    .into_iter()
                    .find_map(|pid| agent_now(&c.reg, pid).filter(|(acc, _)| acc.key() == key))
            })
            .and_then(
                |(acc, pid)| match sessions::talk(acc.harness, pid, &acc.config_dir()) {
                    Talk::Open { id, .. } => Some(id),
                    _ => None,
                },
            );
        if !read_again(asked, id.as_deref(), old) || Instant::now() >= until {
            return id;
        }
        tick.wait();
    }
}

/// After Claude asked, its files may not name the copy yet: they still name
/// the original, or nothing for a moment (the file being written, or the
/// copy's transcript not there yet). Either way, read again.
fn read_again(asked: bool, id: Option<&str>, old: Option<&str>) -> bool {
    asked && (id.is_none() || id == old)
}

// ------------------------------------------------------------------- commands

/// `cswap herdr menu`: every installed agent with its accounts, as JSON.
pub fn menu_cmd() -> Result<()> {
    let c = Ctx::load()?;
    let agents: Vec<Value> = Harness::ALL
        .into_iter()
        .filter(|h| manage::installed(*h))
        .map(|h| {
            json!({
                "agent": h.id(),
                "name": h.name(),
                "bins": h.spec().bins,
                // `auto`, or the key of the account a plain launch uses.
                "start": match c.hs[&h].start.as_str() {
                    "auto" => "auto".to_string(),
                    _ => c.reg.of(h).find(|a| c.is_default(a)).map(Account::key).unwrap_or_default(),
                },
                "accounts": rows(&c, h, None),
            })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&agents)?);
    Ok(())
}

/// The agent in each herdr terminal and its account. Herdr tells a program
/// its terminal in `HC_TERMINAL_ID`, so nothing is asked of herdr here. An
/// agent that another agent started in the same terminal is left out: the
/// terminal's agent is the outer one.
pub(crate) fn in_terminals(c: &Ctx) -> Vec<(String, u32, &Account)> {
    let mut found: Vec<(String, u32, &Account)> = Vec::new();
    for acc in &c.reg.accounts {
        for pid in c.live.get(&acc.key()).into_iter().flatten() {
            if let Some(terminal) = sessions::terminal_of(*pid) {
                found.push((terminal, *pid, acc));
            }
        }
    }
    let inner = |terminal: &str, pid: u32| {
        let mut at = pid;
        for _ in 0..8 {
            match sessions::parent(at) {
                Some(up) if found.iter().any(|(t, p, _)| t == terminal && *p == up) => return true,
                Some(up) => at = up,
                None => break,
            }
        }
        false
    };
    let mut outer: Vec<_> = found
        .iter()
        .filter(|(t, pid, _)| !inner(t, *pid))
        .cloned()
        .collect();
    outer.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    outer
}

/// `cswap herdr ls`: which account each herdr terminal's agent runs on, and
/// the agents asleep in their terminals.
pub fn ls_cmd(as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    let rows = in_terminals(&c);
    let asleep = crate::herdr_sleep::sleepers();
    // The account's title now, or the one the sleeper was given.
    let title = |e: &crate::herdr_saved::Entry| {
        c.reg
            .get(&e.account)
            .map_or_else(|| e.account_name.clone(), Account::title)
    };
    if as_json {
        let awake = rows.iter().map(|(terminal, pid, acc)| {
            json!({
                "terminal": terminal,
                "agent": acc.harness.id(),
                "account": acc.key(),
                "name": acc.title(),
                "pid": pid,
                "asleep": false,
            })
        });
        let sleeping = asleep.iter().map(|(terminal, pid, e)| {
            json!({
                "terminal": terminal,
                "agent": e.agent,
                "account": e.account,
                "name": title(e),
                // The sleeper's.
                "pid": pid,
                "asleep": true,
                "session": e.session,
                // The conversation's title, which the sleeper also puts on
                // its terminal: a sleeper started by an older cswap does not.
                "title": crate::herdr_sleep::held_title(&c.reg, e),
            })
        });
        let all: Vec<Value> = awake.chain(sleeping).collect();
        println!("{}", serde_json::to_string_pretty(&all)?);
        return Ok(());
    }
    if rows.is_empty() && asleep.is_empty() {
        println!("No agent is running in a herdr terminal.");
        return Ok(());
    }
    for (terminal, _, acc) in &rows {
        println!(
            "{}  {} on {}",
            c.p.bold(&format!("{terminal:<6}")),
            acc.harness.name(),
            c.p.bold(&acc.title())
        );
    }
    for (terminal, _, e) in &asleep {
        let agent = Harness::from_id(&e.agent).map_or(e.agent.as_str(), |h| h.name());
        println!(
            "{}  {agent} on {} {}",
            c.p.bold(&format!("{terminal:<6}")),
            c.p.bold(&title(e)),
            c.p.dim("· asleep")
        );
    }
    Ok(())
}

/// `cswap herdr info <terminal>`: the account in use and the ones on offer.
pub fn info_cmd(t: &str, as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    if let Some((terminal, held)) = asleep_in(t)? {
        return info_asleep(&c, &terminal, &held, as_json);
    }
    let r = running(&c, t)?;
    let h = r.acc.harness;
    let key = r.acc.key();
    if as_json {
        let session = match &r.talk {
            Talk::Open { id, .. } => Some(id.as_str()),
            _ => None,
        };
        let v = json!({
            "terminal": r.terminal.address,
            "agent": h.id(),
            "agent_name": h.name(),
            "pid": r.pid,
            "asleep": false,
            "account": key,
            "name": r.acc.title(),
            "status": r.terminal.status,
            "conversation": r.talk.word(),
            "session": session,
            // Who Claude says owns the conversation, and whether it asks
            // before it goes on under another account.
            "owner": session.and_then(|id| owner_json(&c, h, id)),
            "why_not": why_not(&r),
            // Sub-agents in a turn: a switch or a restart needs `--force`.
            "children_working": r.working_under,
            "accounts": rows(&c, h, Some(&key)),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    println!(
        "{}  {} on {} ({key})",
        c.p.bold(&r.terminal.address),
        h.name(),
        c.p.bold(&r.acc.title())
    );
    let talk = match &r.talk {
        Talk::Open { id, .. } => format!("conversation {id}"),
        Talk::Fresh => "nothing said yet".to_string(),
        Talk::Unknown => "conversation not found: a switch or a restart needs --fresh".to_string(),
    };
    println!("{}", c.p.dim(&talk));
    if let Some(why) = why_not(&r) {
        println!("{}", c.p.warn(&why));
    }
    if !r.working_under.is_empty() {
        println!(
            "{}",
            c.p.warn(&format!(
                "{} A switch or a restart needs --force.",
                children_note(&r.terminal.address, &r.working_under)
            ))
        );
    }
    Ok(())
}

/// `info_cmd` for an agent that sleeps: the account a wake starts it on, and
/// the ones a switch can start it on instead.
fn info_asleep(
    c: &Ctx,
    terminal: &Terminal,
    held: &crate::herdr_saved::Entry,
    as_json: bool,
) -> Result<()> {
    let t = &terminal.address;
    let h = Harness::from_id(&held.agent)
        .with_context(|| format!("{t} holds an agent that cswap does not know"))?;
    let e = crate::herdr_saved::on_owner(c, held);
    let acc = c.reg.get(&e.account);
    let name = acc.map_or_else(|| e.account_name.clone(), Account::title);
    let cannot_wake = crate::herdr_sleep::cannot_start(acc, &e.account_name, |a| c.signed_in(a));
    if as_json {
        let v = json!({
            "terminal": t,
            "agent": h.id(),
            "agent_name": h.name(),
            "pid": terminal.front,
            "asleep": true,
            "account": e.account,
            "name": name,
            "status": null,
            "conversation": if e.session.is_some() { "open" } else { "unknown" },
            "session": e.session,
            "owner": e.session.as_deref().and_then(|id| owner_json(c, h, id)),
            "why_not": null,
            // Why its own account cannot start it, if it cannot.
            "cannot_wake": cannot_wake,
            "children_working": working_under(&listed()?, t),
            "accounts": rows(c, h, Some(&e.account)),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    println!(
        "{}  {} asleep on {} ({})",
        c.p.bold(t),
        h.name(),
        c.p.bold(&name),
        e.account
    );
    if let Some(id) = &e.session {
        println!("{}", c.p.dim(&format!("conversation {id}")));
    }
    if let Some(why) = cannot_wake {
        println!("{}", c.p.warn(&format!("It cannot wake: {why}")));
        println!("Start it on another account: cswap herdr switch {t} <account>");
    }
    Ok(())
}

/// The owner of Claude conversation `id`, as `cswap herdr info` says it:
/// cswap's accounts for it (none when cswap has none) and whether Claude
/// binds the conversation to it.
fn owner_json(c: &Ctx, h: Harness, id: &str) -> Option<Value> {
    if h != Harness::Claude {
        return None;
    }
    let o = crate::claude_owner::owner(&c.reg, id)?;
    let accounts: Vec<String> = crate::claude_owner::accounts_of(&c.reg, &o)
        .into_iter()
        .filter(|a| crate::access::may_auto_pick(a))
        .map(Account::key)
        .collect();
    Some(json!({ "accounts": accounts, "binds": o.bound }))
}

/// `cswap herdr trace`: the last `lines` lines of the agents list's trace
/// (with `grep`, of the ones that hold that text).
pub fn trace_cmd(lines: usize, grep: Option<&str>) -> Result<()> {
    let file = crate::paths::herdr_trace_file();
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "No trace yet: {} is not there. The agents list writes it once it runs a cswap command.",
                file.display()
            );
            return Ok(());
        }
        Err(e) => bail!("cannot read {}: {e}", file.display()),
    };
    let shown: Vec<&str> = text
        .lines()
        .filter(|l| grep.is_none_or(|g| l.contains(g)))
        .collect();
    for line in &shown[shown.len().saturating_sub(lines)..] {
        println!("{line}");
    }
    Ok(())
}

/// `cswap herdr switch <terminal> <account>`.
pub fn switch_cmd(t: &str, to: &str, allow: Allow, as_json: bool) -> Result<()> {
    crate::timing::begin();
    let c = Ctx::load()?;
    crate::timing::mark("load");
    let s = switch(&c, t, to, allow)?;
    if as_json {
        let v = json!({
            "terminal": s.terminal,
            "agent": s.agent.id(),
            "from": s.from,
            "to": s.to,
            "session": s.session,
            "resumed": s.session.is_some(),
            "started": s.started,
            "copied": s.copied,
            "copied_from": s.copied_from,
            "note": s.note,
            "line": s.line,
            "timings": crate::timing::json(),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let how = if s.session.is_some() {
        "same conversation"
    } else {
        "new conversation"
    };
    println!(
        "{}  {} moved from {} to {}, {how}.",
        c.p.bold(&s.terminal),
        s.agent.name(),
        s.from,
        c.p.bold(&s.to)
    );
    say_after_launch(&c, &s);
    Ok(())
}

/// The lines after a switch or a restart: Claude's copy, or what is left
/// to a person.
fn say_after_launch(c: &Ctx, s: &Switched) {
    if s.copied {
        println!(
            "Claude copied the conversation to {}{}; the original stays with the account that started it.",
            s.to,
            s.session.as_deref().map_or_else(String::new, |id| format!(" as {id}"))
        );
    }
    if let Some(note) = &s.note {
        println!("{}", c.p.warn(&format!("{note}.")));
    } else if !s.started {
        println!(
            "{}",
            c.p.warn("The launch was typed, but the agent is not seen running yet: look at the terminal.")
        );
    }
}

/// `cswap herdr restart <terminal>`.
pub fn restart_cmd(t: &str, allow: Allow, as_json: bool) -> Result<()> {
    crate::timing::begin();
    let c = Ctx::load()?;
    crate::timing::mark("load");
    let s = restart(&c, t, allow)?;
    if as_json {
        let v = json!({
            "terminal": s.terminal,
            "agent": s.agent.id(),
            "account": s.to,
            "session": s.session,
            "resumed": s.session.is_some(),
            "started": s.started,
            "copied": s.copied,
            "copied_from": s.copied_from,
            "note": s.note,
            "line": s.line,
            "timings": crate::timing::json(),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let how = if s.session.is_some() {
        "same conversation"
    } else {
        "new conversation"
    };
    println!(
        "{}  {} started again on {}, {how}.",
        c.p.bold(&s.terminal),
        s.agent.name(),
        c.p.bold(&s.to)
    );
    say_after_launch(&c, &s);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// After Claude asked, its files are read again while they name the
    /// original or nothing yet; at once otherwise.
    #[test]
    fn claudes_files_are_read_again_until_they_name_the_copy() {
        let old = Some("old");
        assert!(read_again(true, Some("old"), old));
        assert!(read_again(true, None, old));
        assert!(!read_again(true, Some("copy"), old));
        assert!(!read_again(false, None, old));
        assert!(!read_again(false, Some("old"), old));
    }

    /// Only a conversation the agent's own files named is written down:
    /// once it runs, or when it is another one than it resumed.
    #[test]
    fn only_a_conversation_the_files_named_is_written_down() {
        let landed = |started: bool, learned: Option<&str>| Landed {
            started,
            copied: false,
            note: None,
            session: Some("old".into()),
            learned: learned.map(str::to_string),
        };
        assert_eq!(landed(true, Some("old")).to_write(Some("old")), Some("old"));
        assert_eq!(
            landed(false, Some("copy")).to_write(Some("old")),
            Some("copy")
        );
        assert_eq!(landed(false, Some("old")).to_write(Some("old")), None);
        // Nothing named: nothing written, however it went.
        assert_eq!(landed(true, None).to_write(Some("old")), None);
    }
    use crate::testutil::Sandbox;

    #[test]
    fn an_agent_stopped_on_a_question_or_an_error_is_not_at_rest() {
        assert!(stopped(Some("blocked")));
        assert!(stopped(Some("error")));
        for at_rest in [Some("idle"), Some("done"), Some("working"), None] {
            assert!(!stopped(at_rest), "{at_rest:?}");
        }
    }

    #[test]
    fn the_launch_line_names_the_account_keeps_herdrs_flag_and_resumes() {
        let sb = Sandbox::new();
        sb.demo();
        let c = Ctx::load().unwrap();
        let codex = c.reg.of(Harness::Codex).find(|a| !a.is_native()).unwrap();
        // The options come along; the old conversation and the task do not.
        let old = [
            "codex",
            "--no-daemon",
            "-m",
            "some-model",
            "-c",
            "model_reasoning_effort=\"high\"",
            "resume",
            "01a1c441-6f3c-7d70-8853-ed8d54d0fb51",
            "A task that says --model in passing",
        ]
        .map(String::from);
        let resume = ["resume", "01a18f0e-3563-7043-886f-5dd31ed516a2"].map(String::from);
        let options = crate::harness::launch::legacy_options(Harness::Codex, &old[1..]).unwrap();
        assert_eq!(
            launch_line(codex, &options, &resume),
            format!(
                "cswap codex --cswap={} --no-daemon -m some-model -c 'model_reasoning_effort=\"high\"' resume 01a18f0e-3563-7043-886f-5dd31ed516a2",
                selector(codex)
            )
        );
        let claude = [
            "claude",
            "--model=opus",
            "--effort",
            "high",
            "--continue",
            "go",
        ]
        .map(String::from);
        assert_eq!(
            crate::harness::launch::legacy_options(Harness::Claude, &claude[1..]).unwrap(),
            ["--model=opus", "--effort", "high"]
        );
        // An option whose value is missing is dropped, not passed half.
        let cut = ["claude", "--model"].map(String::from);
        assert!(
            crate::harness::launch::legacy_options(Harness::Claude, &cut[1..])
                .unwrap()
                .is_empty()
        );
        // A launch that had no such flag gets none, and a fresh start no resume.
        let root = c.reg.of(Harness::Claude).find(|a| a.is_native()).unwrap();
        assert_eq!(launch_line(root, &[], &[]), "cswap claude --cswap=root");
    }

    #[test]
    fn sub_agents_at_work_are_found_at_any_depth() {
        let t = |a: &str, parent: Option<&str>, status: Option<&str>| {
            (
                a.to_string(),
                parent.map(str::to_string),
                status.map(str::to_string),
            )
        };
        let all = [
            t("t1", None, Some("idle")),
            t("t2", Some("t1"), Some("done")),
            t("t3", Some("t1"), Some("working")),
            // Under a child that is itself done.
            t("t4", Some("t2"), Some("blocked")),
            // A plain program has no status.
            t("t5", Some("t1"), None),
            // Someone else's.
            t("t6", Some("t9"), Some("working")),
            t("t9", None, Some("idle")),
        ];
        assert_eq!(working_under(&all, "t1"), ["t3", "t4"]);
        assert_eq!(working_under(&all, "t2"), ["t4"]);
        assert!(working_under(&all, "t3").is_empty());
        assert_eq!(working_under(&all, "t9"), ["t6"]);
    }

    /// What sleep checks besides the status: the agent's own helpers, the
    /// program in front, and the sleep label.
    #[test]
    fn a_terminal_says_its_helpers_its_program_and_its_label() {
        let v = json!({
            "address": "t7z", "state": "live", "argv": ["/usr/bin/zsh"],
            "foreground": {"pid": 42, "name": "cswap",
                "argv": ["/home/me/.local/bin/cswap", "herdr", "sleeper", "{}"]},
            "labels": {"cswap.asleep": "1796707788", "where": "x / y"},
            "records": {
                "a1": {"app": "claude-code", "state": "working", "title": "Build the track"},
                "a2": {"app": "claude-code", "state": "done", "title": "Old"},
                "a3": {"app": "claude-code", "state": "blocked"},
            },
            "status": {"app": "claude-code", "state": "idle"},
        });
        let t = Terminal::from_json(&v, "t7z");
        assert_eq!(t.inner_working, ["Build the track", "a3"]);
        assert_eq!(t.front_argv[1..3], ["herdr", "sleeper"]);
        assert!(t.asleep_label);
        assert!(t.shell && !t.front_shell && !t.busy());
        // Herdr says less of a plain terminal.
        let bare = Terminal::from_json(&json!({"address": "t1", "state": "live"}), "t1");
        assert!(bare.inner_working.is_empty() && bare.front_argv.is_empty() && !bare.asleep_label);
    }

    /// One answer to "what is this terminal": an agent by its status or by
    /// cswap knowing the program in front, a sleeper by cswap's sleeper,
    /// cswap's own by its label or a dashboard's name, else plain.
    #[test]
    fn a_terminal_is_an_agent_a_sleeper_cswaps_own_or_plain() {
        let t = |v: serde_json::Value| Terminal::from_json(&v, "t1");
        let shell = json!({"address": "t1", "state": "live", "argv": ["/usr/bin/zsh"],
            "foreground": {"pid": 7, "name": "leaf", "argv": ["leaf", "-w", "todo.md"]}});
        let none = |_: u32| false;
        assert_eq!(t(shell.clone()).kind(none), Kind::Plain);
        // cswap knows the program in front, or it reports a status.
        assert_eq!(t(shell.clone()).kind(|pid| pid == 7), Kind::Agent);
        let mut reporting = shell.clone();
        reporting["status"] = json!({"app": "pi", "state": "idle"});
        assert_eq!(t(reporting).kind(none), Kind::Agent);
        let mut asleep = shell.clone();
        asleep["foreground"]["argv"] =
            json!(["/home/me/.local/bin/cswap", "herdr", "sleeper", "{}"]);
        assert_eq!(t(asleep).kind(|_| true), Kind::Sleeper);
        let mut own = shell.clone();
        own["labels"] = json!({"cswap.utility": "1"});
        assert_eq!(t(own).kind(|_| true), Kind::Utility);
        let mut dashboard = shell;
        dashboard["name"] = json!("fastgate-dashboard");
        assert_eq!(t(dashboard).kind(none), Kind::Utility);
    }

    /// The kernel's program in front counts only when it runs, leads the
    /// group, and shares the terminal's session and tty. A key needs herdr
    /// and the kernel to agree; a launch may be seen by either.
    #[test]
    fn keys_need_herdr_and_the_kernel_to_agree_on_the_program_in_front() {
        let _sb = crate::testutil::Sandbox::new();
        let proc = sessions::proc_dir();
        // pid (name) state ppid pgrp session tty_nr tpgid ...
        let stat = |pid: u32, state: &str, pgrp: i64, session: i64, tty: i64, tpgid: i64| {
            let dir = proc.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let line = format!("{pid} (a b) {state} 1 {pgrp} {session} {tty} {tpgid} 4194560 0");
            std::fs::write(dir.join("stat"), line).unwrap();
        };
        let term = |pid: Option<u32>, front: u32, name: &str| {
            let mut v = json!({"address": "t5", "state": "live", "argv": ["/usr/bin/zsh"],
                "foreground": {"pid": front, "name": name}});
            if let Some(pid) = pid {
                v["pid"] = json!(pid);
            }
            Terminal::from_json(&v, "t5")
        };
        // The shell 70 started Claude as job 80; herdr still has the shell.
        let shell = || stat(70, "S", 70, 70, 34816, 80);
        shell();
        stat(80, "S", 80, 70, 34816, 80);
        let caught_up = term(Some(70), 80, "claude");
        let lagging = term(Some(70), 70, "zsh");
        assert_eq!(lagging.kernel_front(), Some(80));
        assert_eq!(lagging.seen_in_front(), [80]);
        assert_eq!(lagging.keys_to(), None);
        assert_eq!(caught_up.keys_to(), Some(80));
        // A child of Claude reads the terminal: herdr has it, the kernel has
        // the leader. Seen running, but no key.
        let child = term(Some(70), 81, "node");
        assert_eq!(child.seen_in_front(), [80, 81]);
        assert_eq!(child.keys_to(), None);
        // A leader that is not one to trust: herdr's view alone, as before.
        for (state, pgrp, session, tty) in [
            ("Z", 80, 70, 34816),  // ended, not yet reaped
            ("S", 79, 70, 34816),  // leads another group
            ("S", 80, 200, 34816), // another session
            ("S", 80, 70, 34820),  // another terminal
        ] {
            stat(80, state, pgrp, session, tty, 80);
            let t = term(Some(70), 80, "claude");
            assert_eq!(t.kernel_front(), None, "{state} {pgrp} {session} {tty}");
            assert_eq!(t.keys_to(), Some(80));
            assert_eq!(term(Some(70), 70, "zsh").seen_in_front(), Vec::<u32>::new());
        }
        // No terminal, no group, a leader gone, no pid of its own given.
        stat(80, "S", 80, 70, 34816, 80);
        stat(70, "S", 70, 70, 0, 80);
        assert_eq!(caught_up.kernel_front(), None);
        stat(70, "S", 70, 70, 34816, -1);
        assert_eq!(caught_up.kernel_front(), None);
        stat(70, "S", 70, 70, 34816, 99);
        assert_eq!(caught_up.kernel_front(), None);
        shell();
        assert_eq!(term(None, 80, "claude").kernel_front(), None);
        assert_eq!(term(None, 80, "claude").keys_to(), Some(80));
        // herdr's shell never counts, whatever the kernel says.
        assert_eq!(term(None, 70, "zsh").keys_to(), None);
    }

    /// herdr names no program in front when that one hides its process. The
    /// kernel's is taken then, and only then.
    #[cfg(unix)]
    #[test]
    fn a_program_herdr_cannot_see_is_the_one_the_kernel_has_in_front() {
        use crate::testutil::proc_status;
        let _sb = crate::testutil::Sandbox::new();
        let proc = sessions::proc_dir();
        for (pid, name) in [(70, "zsh"), (80, "codex")] {
            let dir = proc.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            let line = format!("{pid} ({name}) S 1 {pid} 70 34816 80 0");
            std::fs::write(dir.join("stat"), line).unwrap();
            std::fs::write(dir.join("comm"), format!("{name}\n")).unwrap();
            std::fs::write(dir.join("cmdline"), format!("{name}\0--model\0x\0")).unwrap();
            proc_status(&dir, "S", 0);
        }
        let term = |v: Value| Terminal::from_json(&v, "t5");
        let unseen = |address: &str| json!({"address": address, "state": "live", "pid": 70, "argv": ["zsh"]});
        let hidden = term(unseen("t5"));
        assert_eq!(hidden.front, Some(80));
        assert_eq!(hidden.front_argv, ["codex", "--model", "x"]);
        assert!(!hidden.front_shell && hidden.shell);
        assert_eq!(hidden.keys_to(), Some(80));
        assert_eq!(hidden.kind(|pid| pid == 80), Kind::Agent);

        let seen = term(json!({"address": "t5", "state": "live", "pid": 70,
            "foreground": {"pid": 70, "name": "zsh", "argv": ["zsh"]}}));
        assert_eq!(seen.front, Some(70));
        assert!(seen.front_shell);
        let ended = term(json!({"address": "t5", "state": "finished", "pid": 70}));
        assert_eq!(ended.front, None);

        // Another machine's pids say nothing about this one's programs.
        let remote = term(unseen("devbox/t5"));
        assert_eq!((remote.front, remote.kernel_front()), (None, None));
        assert!(remote.front_argv.is_empty());
        let asked = Terminal::from_json(&unseen("t5"), "devbox/t5");
        assert_eq!(asked.front, None);
        // Another user's shell, as `sudo -i` starts one, is no idle prompt.
        let front = proc.join("80");
        std::fs::write(front.join("comm"), "zsh\n").unwrap();
        assert!(term(unseen("t5")).front_shell);
        proc_status(&front, "S", 1);
        let root = term(unseen("t5"));
        assert!(root.front.is_none() && !root.front_shell);
        // One that ended before its name was read.
        proc_status(&front, "S", 0);
        std::fs::remove_file(front.join("comm")).unwrap();
        let gone = term(unseen("t5"));
        assert!(gone.front.is_none() && gone.front_argv.is_empty());
    }

    /// herdr types a launch at once and then waits for an agent turn a
    /// shell never starts. The launch counts without that wait once the
    /// screen showed its line once more than before; until then the send is
    /// waited for, and a send that fails says why.
    #[test]
    fn only_claude_gets_its_second_ctrl_c_sooner() {
        assert_eq!(after_press(0, Harness::Claude), Duration::from_millis(150));
        assert_eq!(after_press(1, Harness::Claude), Duration::from_millis(350));
        for h in [Harness::Codex, Harness::Grok, Harness::Agy] {
            assert_eq!(after_press(0, h), Duration::from_millis(350), "{h:?}");
        }
    }

    /// A reopened terminal's command is typed once, after its shell is in
    /// front: never cleared or typed again, even when nothing is seen
    /// running afterwards (it may have ended at once).
    #[cfg(unix)]
    #[test]
    fn a_reopened_command_is_typed_exactly_once() {
        use std::os::unix::fs::PermissionsExt;
        let sb = crate::testutil::Sandbox::new();
        let dir = sb.root().to_path_buf();
        let hc = dir.join("hc");
        let script = format!(
            r#"#!/bin/sh
d='{}'
case "$1" in
  send) echo "send $3" >> "$d/calls"; echo "$3" >> "$d/screen" ;;
  keys) echo "keys $3" >> "$d/calls" ;;
  read) printf '{{"text":"%s"}}\n' "$(cat "$d/screen" 2>/dev/null | tr '\n' ' ')" ;;
  get) printf '{{"address":"t5","state":"live","foreground":{{"pid":1,"name":"%s"}}}}\n' "$(cat "$d/front")" ;;
esac
"#,
            dir.display()
        );
        std::fs::write(&hc, script).unwrap();
        std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_HC", &hc);
        let calls = || std::fs::read_to_string(dir.join("calls")).unwrap_or_default();
        // The shell is at its prompt, and stays so: the command ended at once.
        std::fs::write(dir.join("front"), "zsh").unwrap();
        type_once("t5", "make check").unwrap();
        assert_eq!(calls(), "send make check\n");
        // No shell in front: nothing is typed.
        std::fs::remove_file(dir.join("calls")).unwrap();
        std::fs::write(dir.join("front"), "vim").unwrap();
        let err = type_once("t5", "make check").unwrap_err().to_string();
        assert!(err.contains("no shell came up in t5"), "{err}");
        assert_eq!(calls(), "");
    }

    #[cfg(unix)]
    #[test]
    fn a_launch_runs_without_waiting_for_the_sends_own_wait() {
        use std::os::unix::fs::PermissionsExt;
        let sb = crate::testutil::Sandbox::new();
        let dir = sb.root().to_path_buf();
        let hc = dir.join("hc");
        let script = format!(
            r#"#!/bin/sh
d='{}'
case "$1" in
  send) [ -f "$d/refuse" ] && {{ echo "t5 is blocked" >&2; exit 1; }}
        [ -f "$d/hide" ] || echo "$3" >> "$d/screen"
        touch "$d/runs"
        exec sleep "$(cat "$d/wait")" ;;
  read) if [ -f "$d/blind" ]; then rm "$d/blind"; exit 1; fi
        printf '{{"text":"%s"}}\n' "$(cat "$d/screen" 2>/dev/null | tr '\n' ' ')" ;;
  get) printf '{{"address":"t5","state":"live","foreground":{{"pid":1,"name":"zsh"}}}}\n' ;;
esac
"#,
            dir.display()
        );
        std::fs::write(&hc, script).unwrap();
        std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_HC", &hc);
        let runs = dir.join("runs");
        let line = "claude --resume x";
        let launch = || launch_until("t5", line, false, |_| runs.exists());
        // Seen on the screen: the send's own wait is not waited for.
        std::fs::write(dir.join("wait"), "5").unwrap();
        let begun = Instant::now();
        assert!(launch().unwrap());
        assert!(
            begun.elapsed() < Duration::from_secs(4),
            "{:?}",
            begun.elapsed()
        );
        // The same line was on the screen already, and the send's own does
        // not show: the send is waited for, so it cannot type it later.
        std::fs::remove_file(&runs).unwrap();
        std::fs::write(dir.join("hide"), "").unwrap();
        std::fs::write(dir.join("wait"), "1").unwrap();
        let begun = Instant::now();
        assert!(launch().unwrap());
        assert!(
            begun.elapsed() >= Duration::from_secs(1),
            "{:?}",
            begun.elapsed()
        );
        // The screen could not be read before the send: the line already
        // on it proves nothing, so the send is waited for.
        std::fs::remove_file(&runs).unwrap();
        std::fs::write(dir.join("blind"), "").unwrap();
        let begun = Instant::now();
        assert!(launch().unwrap());
        assert!(
            begun.elapsed() >= Duration::from_secs(1),
            "{:?}",
            begun.elapsed()
        );
        // A send that typed its line before the limit: the launch goes on
        // past the limit, until the agent runs.
        std::fs::remove_file(&runs).unwrap();
        std::fs::write(dir.join("wait"), "0.5").unwrap();
        let begun = Instant::now();
        let late = |_: &Terminal| {
            runs.exists() && begun.elapsed() > SEND_LIMIT + Duration::from_millis(300)
        };
        assert!(launch_until("t5", line, false, late).unwrap());
        // A send that fails: its error, as hc gives it.
        std::fs::remove_file(&runs).unwrap();
        std::fs::write(dir.join("refuse"), "").unwrap();
        let err = launch_until("t5", "claude", false, |_| false).unwrap_err();
        assert!(err.to_string().contains("t5 is blocked"), "{err:#}");
        assert!(!runs.exists());
    }

    #[test]
    fn a_line_on_the_screen_is_found_however_it_wraps() {
        let line: String = "cswap claude --cswap=work --resume 32ef"
            .split_whitespace()
            .collect();
        assert_eq!(
            shows("$ cswap claude --cswap=work --resume 32ef\n", &line),
            1
        );
        assert_eq!(
            shows("$ cswap claude --cswap=wo\nrk --resume 32ef", &line),
            1
        );
        assert_eq!(shows("$ cswap claude --cswap=work --resume 32ef\n$ cswap claude --cswap=work --resume 32ef", &line), 2);
        assert_eq!(shows("$ cswap claude --cswap=home --resume 32ef", &line), 0);
    }

    #[test]
    fn a_word_that_a_shell_would_read_is_quoted() {
        assert_eq!(quote("--cswap=work"), "--cswap=work");
        assert_eq!(quote("two words"), "'two words'");
        assert_eq!(quote("it's"), r"'it'\''s'");
        assert_eq!(quote(""), "''");
    }

    #[test]
    fn a_switch_or_restart_to_a_disabled_account_is_refused_before_any_stop() {
        let sb = Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
        sb.login(&work);
        let c = Ctx::load().unwrap();
        let start = |c: &Ctx| {
            let acc = c.reg.get("claude-1").unwrap();
            can_start(acc, c.signed_in(acc))
        };
        assert!(start(&c).is_ok());
        crate::manage::set_enabled(&mut work, false).unwrap();
        let c = Ctx::load().unwrap();
        let err = start(&c).unwrap_err();
        assert!(
            err.to_string().ends_with("run: cswap enable claude-1"),
            "{err}"
        );
        // The launch menu offers it nowhere.
        let listed = rows(&c, Harness::Claude, None);
        assert!(listed.iter().all(|r| r["key"] != "claude-1"), "{listed:?}");
    }
}
