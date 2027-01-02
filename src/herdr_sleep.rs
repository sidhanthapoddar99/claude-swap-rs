//! An idle agent in herdr holds a few hundred megabytes, and its MCP servers
//! more. Pausing it frees nothing, so sleep stops it, the way a restart does,
//! and puts a small sleeper in its terminal in its place. The terminal, its
//! tab, its place and its sub-agents stay as they are.
//!
//! The sleeper is `cswap herdr sleeper <b64>`: the payload is URL-safe base64
//! (no padding) of what a save writes for the agent (account, conversation,
//! options, folder, name). Those characters need no quoting in any shell,
//! herdr still shows the payload on the sleeper's command line (`hc get`), and
//! nothing on disk can go stale. The older raw JSON form is still read for
//! sleepers that are already running.
//!
//! The sleeper shows one line and waits. Enter wakes the agent; text typed or
//! pasted first, which is how `hc send` delivers a message, goes to the agent
//! as its first prompt, so a message to a sleeping agent is not lost. Waking
//! runs cswap's launch path in-process up to the final `exec` of the real
//! agent binary: same terminal, same pid, same account and conversation, and
//! any pre-launch error stays inside the sleeper without losing the message.
//!
//! When its account cannot start an agent (signed out, disabled or gone), the
//! sleeper lists the accounts that can, and starts the agent on the one a
//! person picks. The list opens on the agent's own account, and typed text
//! goes back there, so a message from another agent never picks one.
//!
//! A sleeper marks its terminal with the label `cswap.asleep`, so the cswap
//! layout can show it, and takes the label off on every exit path (including
//! SIGTERM and SIGHUP).
//!
//! An awake agent puts its conversation's title on its terminal, and herdr's
//! lists show it. The sleeper reads the same title from the conversation
//! (`sessions::title`) and puts it on the terminal in its place, so a row
//! keeps its title asleep, on every computer that shows the terminal.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use base64::Engine;
use ratatui::crossterm::cursor::{Hide, MoveTo, Show};
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{self, disable_raw_mode, enable_raw_mode, Clear, ClearType};
use serde_json::{json, Value};

use crate::cli::Ctx;
use crate::harness::Harness;
use crate::herdr::{self, hc, Running, Terminal};
use crate::herdr_guard;
use crate::herdr_saved::{self, Entry};
use crate::sessions::{self, Talk};
use crate::store::{Account, Registry, Settings};
use crate::text::{truncate, Paint};

/// The label on a sleeping agent's terminal. Its value is when it fell
/// asleep, in seconds since 1970.
pub const LABEL: &str = "cswap.asleep";

/// The label that says which agent a sleeper holds (`claude`, `codex`, `agy`,
/// `grok`). A herdr window on another computer sees this one's terminals but
/// cannot ask its cswap, so it reads the sleeping agent's icon from here. It
/// stays after a wake: it still names the agent in the terminal.
pub const AGENT_LABEL: &str = "cswap.agent";

/// The label on a terminal pinned in the agents list. Pins live in the herdr
/// window's own store, which cswap cannot read, so the list writes them here.
/// Its value is when it was pinned, in milliseconds since 1970.
pub const PIN_LABEL: &str = "cswap.pinned";

/// The label a restore puts on the new terminal of a pinned agent whose own
/// terminal is gone, so the pin goes with it when no window saw the restore.
/// The agents list takes it over as a pin there and clears it
/// (`PIN_MOVED` in mods/cswap-agents/decide.js). Its value: ms, as above.
pub const PIN_MOVED_LABEL: &str = "cswap.pin.moved";

/// The command a sleeper runs as, after the program's name.
const SUBCOMMAND: [&str; 2] = ["herdr", "sleeper"];

/// The key `cswap herdr wake` sends to wake a sleeper without submitting any
/// stray draft typed in its terminal.
const WAKE_KEY: &str = "ctrl+w";

// ------------------------------------------------------------------ the data

/// Encode `e` as URL-safe base64 without padding, safe unquoted in any shell.
pub(crate) fn encode_entry(e: &Entry) -> Result<String> {
    let raw = serde_json::to_vec(e).context("the agent's data cannot be written down")?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(raw))
}

/// Decode a sleeper payload: URL-safe base64, or raw JSON from older sleepers.
pub(crate) fn decode_entry(data: &str) -> Result<Entry> {
    if data.trim_start().starts_with('{') {
        return serde_json::from_str(data).context("the sleeper's data is not what a save writes");
    }
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(data)
        .context("the sleeper's data is not valid base64")?;
    serde_json::from_slice(&raw).context("the sleeper's data is not what a save writes")
}

/// The words that start a sleeper holding `e`.
pub(crate) fn sleeper_words(e: &Entry) -> Result<Vec<String>> {
    let data = encode_entry(e)?;
    Ok(["cswap", SUBCOMMAND[0], SUBCOMMAND[1]]
        .map(String::from)
        .into_iter()
        .chain([data])
        .collect())
}

/// What the sleeper with this command line holds; none when it is not a
/// sleeper.
pub(crate) fn sleeper_entry(argv: &[String]) -> Option<Entry> {
    if !sleeper_argv(argv) {
        return None;
    }
    decode_entry(argv.get(3)?).ok()
}

/// Is this cswap's sleeper's command line, whatever agent it holds?
pub(crate) fn sleeper_argv(argv: &[String]) -> bool {
    argv.first()
        .and_then(|a| Path::new(a).file_stem())
        .is_some_and(|p| p == "cswap")
        && argv.get(1..3).is_some_and(|w| w == SUBCOMMAND)
}

/// Is a sleeper in front in this terminal?
pub(crate) fn is_sleeper(term: &Terminal) -> bool {
    sleeper_entry(&term.front_argv).is_some()
}

/// Every sleeper on this machine: its terminal, its pid and what it holds.
/// Herdr tells a program its terminal in `HC_TERMINAL_ID`, and only Linux
/// lets cswap read that, as for the agents themselves.
pub(crate) fn sleepers() -> Vec<(String, u32, Entry)> {
    let Ok(entries) = std::fs::read_dir(sessions::proc_dir()) else {
        return Vec::new();
    };
    let mut out: Vec<(String, u32, Entry)> = entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_string_lossy().parse().ok()?;
            let comm = std::fs::read_to_string(entry.path().join("comm")).ok()?;
            if comm.trim() != "cswap" {
                return None;
            }
            let held = sleeper_entry(&sessions::command_line(pid))?;
            let terminal = sessions::env_of(pid, "HC_TERMINAL_ID")?;
            Some((terminal, pid, held))
        })
        .collect();
    out.sort_by(|a, b| (&a.0, a.1).cmp(&(&b.0, b.1)));
    out
}

/// May cswap put an agent to sleep, or bring it back asleep, when nobody
/// asked for that on this agent? Every path that does so by itself asks here.
pub(crate) fn by_itself(s: &Settings, pinned: bool) -> bool {
    s.herdr_sleep_minutes > 0 && !stays_awake(s, pinned)
}

/// Is this a pinned agent that the setting keeps awake? The setting changes
/// nothing while auto-sleep is off, and Settings greys it then. Nothing
/// sleeps by itself in that case, so a restore told `--asleep` is a person
/// asking, and means the pinned ones too. With auto-sleep on it may as well
/// be the layout's own restore after a stop.
fn stays_awake(s: &Settings, pinned: bool) -> bool {
    pinned && s.herdr_pinned_awake && s.herdr_sleep_minutes > 0
}

/// Does a restore bring an agent back asleep? `asked`: the whole restore was
/// asked to (`--asleep`). `was`: the agent slept when it was saved.
pub(crate) fn back_asleep(s: &Settings, asked: bool, was: bool, pinned: bool) -> bool {
    (asked && !stays_awake(s, pinned)) || (was && by_itself(s, pinned))
}

/// Does the automatic restore after a stop of herdr bring the agents back
/// asleep? Only then is there one: with it off they wait for a person. The
/// layout and the login service both ask here.
pub(crate) fn restores_asleep(s: &Settings) -> bool {
    s.herdr_restore_asleep && by_itself(s, false)
}

/// What the cswap layout reads: when to put agents to sleep, and whether its
/// sidebar shows fastgate.
pub fn policy_json(s: &Settings) -> Value {
    json!({
        // 0: never on its own.
        "auto_sleep_minutes": s.herdr_sleep_minutes,
        // As it works now: it does nothing with auto-sleep off.
        "keep_pinned_awake": stays_awake(s, true),
        // With auto-sleep off nothing comes back asleep by itself.
        "restore_asleep": restores_asleep(s),
        "label": LABEL,
        // `path`: null when fastgate is not installed here.
        "fastgate": {
            "show": s.herdr_fastgate,
            "path": crate::integration::fastgate_bin(),
        },
    })
}

// ------------------------------------------------------------------ marking

/// The labels that mark a terminal asleep since `since`, holding `agent`.
fn mark_labels(since: i64, agent: &str) -> Vec<String> {
    let mut labels = vec![format!("{LABEL}={since}")];
    if !agent.is_empty() {
        labels.push(format!("{AGENT_LABEL}={agent}"));
    }
    labels
}

/// Mark `t` as asleep, holding `agent`. Best effort: the sleeper works
/// without the labels.
fn mark(t: &str, agent: &str) {
    let labels = mark_labels(chrono::Utc::now().timestamp(), agent);
    let mut args = vec!["label", t];
    args.extend(labels.iter().map(String::as_str));
    let _ = hc(&args);
}

/// Take the mark off `t`. Best effort, as `mark`.
pub(crate) fn unmark(t: &str) {
    let _ = hc(&["label", t, &format!("{LABEL}=")]);
}

// --------------------------------------------------------------------- title

/// The title of the conversation `e` holds, as its agent names it. None when
/// the agent keeps none, or its account is gone.
pub(crate) fn held_title(reg: &Registry, e: &Entry) -> Option<String> {
    sessions::title(reg, reg.get(&e.account)?, e.session.as_deref()?)
}

/// The escape that sets a terminal's title (OSC 2). `title` has no control
/// characters (`sessions::title`); an empty one clears it.
fn title_escape(title: &str) -> String {
    format!("\x1b]2;{title}\x07")
}

/// Shows the held conversation's title on the terminal while the sleeper
/// holds it, as the awake agent did. Cleared when the sleeper returns; a
/// wake replaces the process, and the agent sets its own.
struct TitleGuard(bool);

impl TitleGuard {
    fn show(title: Option<&str>) -> TitleGuard {
        let Some(title) = title else {
            return TitleGuard(false);
        };
        let mut out = std::io::stdout();
        let shown = write!(out, "{}", title_escape(title)).and_then(|()| out.flush());
        TitleGuard(shown.is_ok())
    }
}

impl Drop for TitleGuard {
    fn drop(&mut self) {
        if self.0 {
            let mut out = std::io::stdout();
            let _ = write!(out, "{}", title_escape(""));
            let _ = out.flush();
        }
    }
}

// -------------------------------------------------------------------- sleep

/// Why this agent is not put to sleep now, if it is not.
fn why_awake(r: &Running) -> Option<String> {
    let t = &r.terminal.address;
    let left = "so it was left awake.";
    if r.terminal.status.as_deref() == Some("blocked") {
        return Some(format!("{t} is waiting for an answer from you, {left}"));
    }
    if r.terminal.busy() {
        return Some(format!("{t} is in the middle of a turn, {left}"));
    }
    if let Some(why) = herdr::why_not(r) {
        return Some(why);
    }
    if !r.working_under.is_empty() {
        return Some(format!(
            "{} It was left awake.",
            herdr::children_note(t, &r.working_under)
        ));
    }
    if !r.terminal.inner_working.is_empty() {
        return Some(format!(
            "{t} has helpers at work inside it: {}. It was left awake.",
            r.terminal.inner_working.join(", ")
        ));
    }
    match &r.talk {
        Talk::Open { .. } => None,
        Talk::Fresh => Some(format!(
            "{t} has no conversation to resume yet, {left}"
        )),
        Talk::Unknown => Some(format!(
            "cswap cannot tell which conversation {t} is in, and waking it would start a new one, {left}"
        )),
    }
}

/// What a sleep did.
pub struct Slept {
    pub terminal: String,
    pub agent: Harness,
    pub account: String,
    /// The conversation it wakes into; none when nothing was said yet.
    pub session: Option<String>,
    /// Was the sleeper seen in the terminal?
    pub asleep: bool,
    /// What was typed to start the sleeper.
    pub line: String,
    /// What starts the agent by hand, in its folder.
    pub manual: String,
}

/// Stop the agent in `t` and put a sleeper in its place. `auto`: the layout's
/// timer asks, not a person, so the settings have to allow it.
pub fn sleep(c: &Ctx, t: &str, auto: bool) -> Result<Slept> {
    if !cfg!(target_os = "linux") {
        bail!("herdr sleep is supported on Linux only: cswap needs /proc to read a running agent's options and track sleepers");
    }
    let r = herdr::running(c, t)?;
    if auto && !by_itself(&c.settings, r.terminal.pinned) {
        let why = if c.settings.herdr_sleep_minutes == 0 {
            "auto-sleep is off"
        } else {
            "it is pinned, and pinned agents stay awake"
        };
        bail!("{} was left awake: {why}.", r.terminal.address);
    }
    if let Some(why) = why_awake(&r) {
        bail!(why);
    }
    // A sleeper on a disabled account could never wake: leave it running.
    if !crate::access::may_launch(r.acc) {
        bail!(
            "{} is left awake: {}",
            r.terminal.address,
            crate::access::refusal(r.acc)
        );
    }
    let held = Entry {
        asleep: true,
        ..herdr_saved::entry_of_talk(&r.terminal, r.pid, r.acc, &r.talk)?
    };
    if held.session.is_none() {
        bail!(
            "{} has no conversation to resume, so it was left awake.",
            r.terminal.address
        );
    }
    let line = herdr_saved::quoted(&sleeper_words(&held)?);
    let manual = herdr_saved::manual_line(c, &held);
    herdr::stop_to_shell(&r.terminal, r.pid, r.acc.harness, &manual)?;
    let asleep = herdr::launch_until(&r.terminal.address, &line, r.terminal.shell, is_sleeper)?;
    Ok(Slept {
        terminal: r.terminal.address.clone(),
        agent: r.acc.harness,
        account: r.acc.title(),
        session: held.session,
        asleep,
        line,
        manual,
    })
}

// --------------------------------------------------------------------- wake

/// What a wake did.
pub struct Woke {
    pub terminal: String,
    pub agent: Harness,
    pub account: String,
    /// The conversation it runs now: after Claude's copy, the copy.
    pub session: Option<String>,
    /// The conversation it woke to resume, when it runs another now.
    pub copied_from: Option<String>,
    /// Was the agent seen running?
    pub started: bool,
    /// Claude copied the conversation to this account, as its account guard asks.
    pub copied: bool,
    /// What a person should be told: Claude asks something cswap left alone.
    pub note: Option<String>,
}

/// Why no agent can start on the account `acc`, called `name`, if none can:
/// it is gone, disabled or signed out. Another account is the way on then.
pub(crate) fn cannot_start(
    acc: Option<&Account>,
    name: &str,
    signed_in: impl Fn(&Account) -> bool,
) -> Option<String> {
    match acc {
        None => Some(format!("the account {name} is gone")),
        Some(acc) => herdr::can_start(acc, signed_in(acc))
            .err()
            .map(|e| e.to_string()),
    }
}

/// `e` as a restore brings it back: asleep when its account cannot start an
/// agent and another one can, because its sleeper then offers those. With why.
/// None when it comes back as it says.
pub(crate) fn asleep_instead(c: &Ctx, e: &Entry) -> Option<(Entry, String)> {
    let h = Harness::from_id(&e.agent)?;
    if !cfg!(target_os = "linux") || e.session.is_none() {
        return None;
    }
    let why = cannot_start(c.reg.get(&e.account), &e.account_name, |a| c.signed_in(a))?;
    if herdr::ready_accounts(c, h, &e.account).is_empty() {
        return None;
    }
    let e = Entry {
        asleep: true,
        ..e.clone()
    };
    Some((
        e,
        format!("{why}. It is asleep: its terminal offers the other accounts"),
    ))
}

/// Wake the agent asleep in `t`, without submitting any draft typed in its
/// sleeper.
pub fn wake(c: &Ctx, t: &str) -> Result<Woke> {
    let term = Terminal::get(t)?;
    let address = term.address.clone();
    if !term.live {
        bail!("{address} has ended");
    }
    let held =
        sleeper_entry(&term.front_argv).with_context(|| format!("{address} is not asleep"))?;
    // The sleeper wakes on the account that owns its conversation, as
    // `become_agent` decides it there, so Claude does not ask.
    let held = herdr_saved::held_now(&herdr_saved::on_owner(c, &held), &term);
    let acc = c.reg.get(&held.account);
    if let Some(why) = cannot_start(acc, &held.account_name, |a| c.signed_in(a)) {
        let others = Harness::from_id(&held.agent)
            .is_some_and(|h| !herdr::ready_accounts(c, h, &held.account).is_empty());
        if !others {
            bail!(why);
        }
        // The sleeper finds the same, stays, and lists the other accounts.
        hc(&["keys", &address, WAKE_KEY])?;
        bail!(
            "{why}. Or go on with another account: pick one in its terminal, or run \
             cswap herdr switch {address} <account>"
        );
    }
    let acc = acc.with_context(|| format!("the account {} is gone", held.account_name))?;
    if let Some(cwd) = held.cwd.as_deref().filter(|d| !Path::new(d).is_dir()) {
        bail!("the folder {address} ran in is gone: {cwd}");
    }
    // Claude's account question: only one that shows after the wake counts.
    let claude = acc.harness == Harness::Claude;
    let before = if claude && held.session.is_some() {
        herdr_guard::snapshot(&address)
    } else {
        None
    };
    hc(&["keys", &address, WAKE_KEY])?;
    let key = acc.key();
    let started = herdr::wait_for(&address, Duration::from_secs(15), |term| {
        Ok(herdr::seen_on(&c.reg, term, &key))
    })?;
    let landed = settle(c, &address, &key, before, started, held.session.as_deref());
    Ok(Woke {
        terminal: address,
        agent: acc.harness,
        account: acc.title(),
        copied_from: held
            .session
            .filter(|old| landed.session.as_ref() != Some(old)),
        session: landed.session,
        started: landed.started,
        copied: landed.copied,
        note: landed.note,
    })
}

/// See a sleeper's agent through Claude's account question, and write down
/// the conversation it runs then, as its own files name it: the next save,
/// restore or wake resumes that one.
fn settle(
    c: &Ctx,
    t: &str,
    key: &str,
    before: Option<String>,
    started: bool,
    session: Option<&str>,
) -> herdr::Landed {
    let landed = herdr::land(c, t, key, before, started, session);
    if let Some(id) = landed.to_write(session) {
        if let Err(e) = herdr_saved::note_running(c, t, id) {
            eprintln!("cswap: {t} was not written down in the save: {e:#}");
        }
    }
    landed
}

/// `cswap herdr landing <terminal> <account> <conversation>`: what a sleeper
/// leaves behind when it becomes the agent on an account a person picked in
/// it. Claude then asks whether to copy the conversation to that account, and
/// the sleeper is gone, so this answers as a switch does. Nobody reads what
/// it says: a question it leaves alone stays on the screen.
pub fn landing_cmd(t: &str, key: &str, session: &str) -> Result<()> {
    let c = Ctx::load()?;
    let started = herdr::wait_for(t, Duration::from_secs(15), |term| {
        Ok(herdr::seen_on(&c.reg, term, key))
    })?;
    // The sleeper had cleared the screen, so a question on it is a new one.
    settle(&c, t, key, Some(String::new()), started, Some(session));
    Ok(())
}

/// Start [`landing_cmd`] on its own, out of this terminal's way.
fn leave_landing(t: &str, key: &str, session: &str) -> Result<()> {
    let exe = std::env::current_exe().context("cswap cannot find its own program")?;
    let mut cmd = std::process::Command::new(exe);
    cmd.args(["herdr", "landing", t, key, session]);
    crate::platform::start_detached(&mut cmd)
        .context("cannot start the watch for Claude's question")
}

// ------------------------------------------------------------- the sleeper

/// The words a message adds to the launch, as the agent's first prompt.
/// Antigravity takes it with a flag; the others as the last argument, after
/// `--` so an option of the launch cannot take it as its value.
fn prompt_words(agent: &str, text: &str) -> Vec<String> {
    match agent {
        "agy" => vec!["--prompt-interactive".to_string(), text.to_string()],
        _ => vec!["--".to_string(), text.to_string()],
    }
}

/// The agent arguments passed to `wrap::launch_account` when waking `e` with
/// an optional first message. Does not include `cswap`, `<agent>`, or
/// `--cswap=…`, so `--cswap` text in a message is never stripped by cswap.
fn wake_agent_args(e: &Entry, prompt: Option<&str>) -> Vec<String> {
    let mut words = e.options.clone();
    words.extend(e.resume.iter().cloned());
    if let Some(text) = prompt {
        words.extend(prompt_words(&e.agent, text));
    }
    words
}

/// What a key or a paste asks of the sleeper.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Ask {
    /// Wake, with this first message, if any.
    Wake(Option<String>),
    /// Leave without waking: the shell comes back.
    Leave,
    /// Stopped externally by SIGTERM or SIGHUP.
    Terminated,
    Redraw,
}

/// The text typed or pasted so far.
#[derive(Debug, Default)]
struct Input {
    text: String,
    /// The accounts on offer, below the agent's own.
    others: usize,
    /// The one picked: 0 is the agent's own account.
    at: usize,
}

impl Input {
    fn feed(&mut self, ev: &Event) -> Option<Ask> {
        match ev {
            Event::Paste(text) => {
                self.at = 0;
                self.text.push_str(text);
                Some(Ask::Redraw)
            }
            Event::Resize(..) => Some(Ask::Redraw),
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Enter
                        if k.modifiers
                            .intersects(KeyModifiers::SHIFT | KeyModifiers::ALT) =>
                    {
                        self.text.push('\n');
                        Some(Ask::Redraw)
                    }
                    KeyCode::Enter => {
                        let text = std::mem::take(&mut self.text);
                        let text = text.trim();
                        Some(Ask::Wake((!text.is_empty()).then(|| text.to_string())))
                    }
                    KeyCode::Up if self.at > 0 => {
                        self.at -= 1;
                        Some(Ask::Redraw)
                    }
                    KeyCode::Down if self.at < self.others => {
                        self.at += 1;
                        Some(Ask::Redraw)
                    }
                    KeyCode::Tab => {
                        self.at = 0;
                        self.text.push('\t');
                        Some(Ask::Redraw)
                    }
                    KeyCode::Char('w') if ctrl => {
                        self.at = 0;
                        Some(Ask::Wake(None))
                    }
                    KeyCode::Char('c' | 'd') if ctrl => Some(Ask::Leave),
                    KeyCode::Char(ch) if !ctrl => {
                        // Typed text may be another agent's message, whose
                        // Enter must not start a picked account.
                        self.at = 0;
                        self.text.push(ch);
                        Some(Ask::Redraw)
                    }
                    KeyCode::Backspace => {
                        self.text.pop();
                        Some(Ask::Redraw)
                    }
                    KeyCode::Esc => {
                        self.text.clear();
                        Some(Ask::Redraw)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }
}

/// The agent's name as the sleeper shows it.
fn called(e: &Entry) -> String {
    match &e.name {
        Some(name) => name.clone(),
        None => {
            let agent = Harness::from_id(&e.agent).map_or(e.agent.as_str(), |h| h.name());
            format!("{agent} on {}", e.account_name)
        }
    }
}

/// Raw mode with pastes marked, put back however the sleeper ends.
struct Raw;

impl Raw {
    fn enter() -> Result<Raw> {
        enable_raw_mode()?;
        execute!(std::io::stdout(), EnableBracketedPaste, Hide)?;
        Ok(Raw)
    }
}

impl Drop for Raw {
    fn drop(&mut self) {
        let _ = execute!(
            std::io::stdout(),
            DisableBracketedPaste,
            Show,
            Clear(ClearType::All),
            MoveTo(0, 0)
        );
        let _ = disable_raw_mode();
    }
}

/// Marks the terminal asleep on entry and always unmarks it on drop.
struct LabelGuard(Option<String>);

impl LabelGuard {
    fn enter(terminal: Option<&str>, agent: &str) -> LabelGuard {
        let owned = terminal.map(str::to_string);
        if let Some(t) = &owned {
            mark(t, agent);
        }
        LabelGuard(owned)
    }
}

impl Drop for LabelGuard {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            unmark(t);
        }
    }
}

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[cfg(unix)]
extern "C" fn on_stop_signal(_sig: libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

/// Catch SIGTERM and SIGHUP so the sleeper unmarks the terminal and restores
/// terminal mode cleanly instead of dying raw and labeled.
struct Signals {
    #[cfg(unix)]
    prev_term: libc::sigaction,
    #[cfg(unix)]
    prev_hup: libc::sigaction,
}

impl Signals {
    fn install() -> Signals {
        STOP_REQUESTED.store(false, Ordering::SeqCst);
        #[cfg(unix)]
        unsafe {
            let mut action: libc::sigaction = std::mem::zeroed();
            action.sa_sigaction = on_stop_signal as *const () as usize;
            libc::sigemptyset(&mut action.sa_mask);
            action.sa_flags = 0;
            let mut prev_term: libc::sigaction = std::mem::zeroed();
            let mut prev_hup: libc::sigaction = std::mem::zeroed();
            libc::sigaction(libc::SIGTERM, &action, &mut prev_term);
            libc::sigaction(libc::SIGHUP, &action, &mut prev_hup);
            Signals {
                prev_term,
                prev_hup,
            }
        }
        #[cfg(not(unix))]
        Signals {}
    }

    fn requested() -> bool {
        STOP_REQUESTED.load(Ordering::SeqCst)
    }
}

impl Drop for Signals {
    fn drop(&mut self) {
        #[cfg(unix)]
        unsafe {
            libc::sigaction(libc::SIGTERM, &self.prev_term, std::ptr::null_mut());
            libc::sigaction(libc::SIGHUP, &self.prev_hup, std::ptr::null_mut());
        }
    }
}

/// An account the sleeper offers in place of the agent's own.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Other {
    key: String,
    name: String,
    usage: String,
}

/// Why the agent `held` cannot start on its account, and the accounts it can
/// start on instead. None when its own account can start it.
fn stuck(held: &Entry) -> Option<(String, Vec<Other>)> {
    let c = Ctx::load().ok()?;
    let e = herdr_saved::on_owner(&c, held);
    let why = cannot_start(c.reg.get(&e.account), &e.account_name, |a| c.signed_in(a))?;
    let others = herdr::ready_accounts(&c, Harness::from_id(&e.agent)?, &e.account)
        .into_iter()
        .map(|a| Other {
            key: a.key(),
            name: a.title(),
            usage: herdr::usage_note(&c, a),
        })
        .collect();
    Some((why, others))
}

/// The lines that offer `others`: at most `room` accounts, the picked one
/// among them.
fn offer_lines(e: &Entry, others: &[Other], at: usize, room: usize) -> Vec<String> {
    if others.is_empty() {
        return Vec::new();
    }
    let wide = others.iter().map(|o| o.name.chars().count()).max();
    let rows = std::iter::once(format!("Try {} again", e.account_name)).chain(
        others
            .iter()
            .map(|o| format!("{:<w$}  {}", o.name, o.usage, w = wide.unwrap_or(0))),
    );
    let room = room.max(1);
    let from = (at + 1).saturating_sub(room);
    std::iter::once("Start it on another account? ↑↓ to choose, Enter to start".to_string())
        .chain(
            rows.enumerate()
                .skip(from)
                .take(room)
                .map(|(i, row)| format!("{} {}", if i == at { "❯" } else { " " }, row.trim_end())),
        )
        .collect()
}

fn draw(p: &Paint, e: &Entry, input: &Input, note: Option<&str>, others: &[Other]) -> Result<()> {
    let (cols, lines) =
        terminal::size().map_or((80, 24), |(w, h)| (usize::from(w), usize::from(h)));
    let cols = cols.max(20) - 1;
    let mut out = std::io::stdout();
    execute!(out, Clear(ClearType::All), MoveTo(0, 0))?;
    let line = format!("💤 {} is asleep · press Enter to wake", called(e));
    write!(out, "{}\r\n", truncate(&line, cols))?;
    if !input.text.is_empty() {
        let shown = input.text.replace(['\r', '\n'], " ");
        let tail: String = {
            let chars: Vec<char> = shown.chars().collect();
            let keep = chars.len().min(cols.saturating_sub(2));
            chars[chars.len() - keep..].iter().collect()
        };
        write!(out, "\r\n{}\r\n", p.dim(&format!("› {tail}")))?;
        write!(
            out,
            "{}\r\n",
            p.dim(&truncate(
                "Enter wakes it with this as its first message.",
                cols
            ))
        )?;
    }
    if let Some(note) = note {
        write!(out, "\r\n{}\r\n", p.warn(&truncate(note, cols)))?;
    }
    // What the lines above and the offer's own heading take.
    let taken = 6 + if input.text.is_empty() { 0 } else { 3 };
    for (i, line) in offer_lines(e, others, input.at, lines.saturating_sub(taken))
        .iter()
        .enumerate()
    {
        let line = truncate(line, cols);
        let gap = if i == 0 { "\r\n" } else { "" };
        let line = if i == input.at + 1 {
            p.bold(&line)
        } else {
            line
        };
        write!(out, "{gap}{line}\r\n")?;
    }
    out.flush()?;
    Ok(())
}

/// The accounts, and `e` as a wake resumes it. As `wake` decides it, from
/// the same identities as its `Ctx`: on the account that owns the
/// conversation, and on the model the conversation last ran on.
fn resumed(e: &Entry) -> Result<(Registry, Entry)> {
    let mut reg = Registry::load()?;
    crate::view::native_claude_ids(&mut reg);
    let e = herdr_saved::as_resumed_in(&reg, e, |a| a.harness.logged_in(&a.config_dir()));
    Ok((reg, e))
}

/// Become the agent in-process up to the final `exec` of the real agent binary.
/// `on`: the account a person picked instead of its own; `terminal`: where
/// this runs. Returns only when waking failed, leaving the sleeper alive with
/// its message.
fn become_agent(
    e: &Entry,
    prompt: Option<&str>,
    on: Option<&Other>,
    terminal: Option<&str>,
) -> anyhow::Error {
    let prev_cwd = std::env::current_dir().ok();
    let attempt = || -> Result<std::convert::Infallible> {
        let (reg, e) = resumed(e)?;
        let mut folders = crate::folders::Moves::load();
        if let (Some(old), Some(now)) = (&e.cwd, prev_cwd.as_deref().and_then(Path::to_str)) {
            folders.learn(old, now);
        }
        let (mut e, _) = herdr_saved::where_now(&e, &folders);
        if let Some(o) = on {
            e.account = o.key.clone();
            e.account_name = o.name.clone();
        }
        let e = &e;
        let acc = reg
            .get(&e.account)
            .with_context(|| format!("the account {} is gone", e.account_name))?
            .clone();
        herdr::can_start(&acc, acc.harness.logged_in(&acc.config_dir()))?;
        if let Some(cwd) = &e.cwd {
            std::env::set_current_dir(cwd)
                .with_context(|| format!("its folder cannot be opened: {cwd}"))?;
        }
        // Another account's Claude asks before it goes on.
        if let (Some(_), Harness::Claude, Some(t), Some(id)) =
            (on, acc.harness, terminal, e.session.as_deref())
        {
            // Without the watch the question waits for a person.
            let _ = leave_landing(t, &acc.key(), id);
        }
        crate::wrap::launch_account(acc, wake_agent_args(e, prompt))
    };
    match attempt() {
        Ok(never) => match never {},
        Err(err) => {
            if let Some(prev) = prev_cwd {
                let _ = std::env::set_current_dir(prev);
            }
            err
        }
    }
}

/// `cswap herdr sleeper <data>`: hold an agent's place until it is woken.
pub fn sleeper_cmd(data: &str) -> Result<()> {
    let held = decode_entry(data)?;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("the sleeper needs a terminal to wait in");
    }
    // It stands in the agent's folder, and so goes along when that is moved.
    if let Some(cwd) = &held.cwd {
        let _ = std::env::set_current_dir(cwd);
    }
    let terminal = std::env::var("HC_TERMINAL_ID")
        .ok()
        .filter(|t| !t.is_empty());
    let p = Paint::stdout();
    let reg = Registry::load().ok();
    let title = reg.as_ref().and_then(|reg| held_title(reg, &held));
    let _title = TitleGuard::show(title.as_deref());
    let mut input = Input::default();
    let mut note: Option<String> = None;
    // Everything is read only when its account cannot start it: after a stop
    // of herdr many sleepers start at once.
    let mut others = Vec::new();
    let usable = |a: &Account| a.harness.logged_in(&a.config_dir());
    if reg.as_ref().is_some_and(|reg| {
        cannot_start(reg.get(&held.account), &held.account_name, usable).is_some()
    }) {
        if let Some((why, list)) = stuck(&held) {
            note = Some(format!("It cannot wake: {why}"));
            others = list;
        }
    }
    loop {
        input.others = others.len();
        let ask = {
            // Enter raw mode and bracketed paste BEFORE marking the terminal
            // asleep so an `hc send` that reacts to the label never lands in
            // cooked mode.
            let _raw = Raw::enter()?;
            let _signals = Signals::install();
            let _label = LabelGuard::enter(terminal.as_deref(), &held.agent);
            draw(&p, &held, &input, note.as_deref(), &others)?;
            loop {
                if Signals::requested() {
                    break Ask::Terminated;
                }
                match event::poll(Duration::from_millis(100)) {
                    Ok(true) => match event::read() {
                        Ok(ev) => match input.feed(&ev) {
                            Some(Ask::Redraw) => draw(&p, &held, &input, note.as_deref(), &others)?,
                            None => {}
                            Some(ask) => break ask,
                        },
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(e) => return Err(e.into()),
                    },
                    Ok(false) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(e.into()),
                }
            }
        };
        let prompt = match ask {
            Ask::Wake(prompt) => prompt,
            Ask::Terminated => return Ok(()),
            _ => {
                // The line starts it as a wake would.
                let (selector, held) = match resumed(&held) {
                    Ok((reg, e)) => (
                        reg.get(&e.account)
                            .map_or_else(|| e.account.clone(), herdr::selector),
                        e,
                    ),
                    Err(_) => (held.account.clone(), held.clone()),
                };
                println!(
                    "{} stays stopped. Start it again with:\n  {}",
                    called(&held),
                    herdr_saved::quoted(&herdr_saved::launch_words(&held, &selector))
                );
                if let Some((why, others)) = stuck(&held) {
                    println!("{why}.");
                    if let Some(first) = others.first() {
                        println!(
                            "To start it on another account:\n  {}",
                            herdr_saved::quoted(&herdr_saved::launch_words(&held, &first.key))
                        );
                    }
                }
                return Ok(());
            }
        };
        let picked = input.at.checked_sub(1).and_then(|i| others.get(i));
        let err = become_agent(&held, prompt.as_deref(), picked, terminal.as_deref());
        // Not woken: the message is kept, to go with the next try.
        if let Some(text) = prompt {
            input.text = text;
        }
        note = Some(format!("It did not wake: {err:#}"));
        input.at = 0;
        others = stuck(&held).map_or_else(Vec::new, |(_, list)| list);
    }
}

// ------------------------------------------------------------------ commands

/// `cswap herdr sleep <terminal>`.
pub fn sleep_cmd(t: &str, auto: bool, as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    let s = sleep(&c, t, auto)?;
    if as_json {
        let v = json!({
            "terminal": s.terminal,
            "agent": s.agent.id(),
            "account": s.account,
            "session": s.session,
            "asleep": s.asleep,
            "label": LABEL,
            "line": s.line,
            "manual": s.manual,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if s.asleep {
        println!(
            "{}  {} on {} is asleep. `cswap herdr wake {}` or Enter in its terminal wakes it.",
            c.p.bold(&s.terminal),
            s.agent.name(),
            s.account,
            s.terminal
        );
    } else {
        println!(
            "{}",
            c.p.warn(&format!(
                "{}: the agent stopped, but its sleeper is not seen yet: look at the terminal. \
                 To start the agent by hand: {}",
                s.terminal, s.manual
            ))
        );
    }
    Ok(())
}

/// `cswap herdr wake <terminal>`.
pub fn wake_cmd(t: &str, as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    let w = wake(&c, t)?;
    if as_json {
        let v = json!({
            "terminal": w.terminal,
            "agent": w.agent.id(),
            "account": w.account,
            "session": w.session,
            "resumed": w.session.is_some(),
            "started": w.started,
            "copied": w.copied,
            "copied_from": w.copied_from,
            "note": w.note,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let how = if w.session.is_some() {
        "same conversation"
    } else {
        "new conversation"
    };
    println!(
        "{}  {} woke on {}, {how}.",
        c.p.bold(&w.terminal),
        w.agent.name(),
        c.p.bold(&w.account)
    );
    if w.copied {
        println!(
            "Claude copied the conversation to {}{}; the original stays with the account that started it.",
            w.account,
            w.session.as_deref().map_or_else(String::new, |id| format!(" as {id}"))
        );
    }
    if let Some(note) = &w.note {
        println!("{}", c.p.warn(&format!("{note}.")));
    } else if !w.started {
        println!(
            "{}",
            c.p.warn("Wake was sent, but the agent is not seen running yet: look at the terminal.")
        );
    }
    Ok(())
}

/// `cswap herdr sleep-policy`.
pub fn policy_cmd(as_json: bool) -> Result<()> {
    let s = Settings::load()?;
    if as_json {
        println!("{}", serde_json::to_string_pretty(&policy_json(&s))?);
        return Ok(());
    }
    match s.herdr_sleep_minutes {
        0 => println!("Auto-sleep is off: cswap puts no agent to sleep by itself."),
        n => println!(
            "An idle agent goes to sleep after {n} min{}.",
            if s.herdr_pinned_awake {
                ", unless it is pinned"
            } else {
                ", pinned or not"
            }
        ),
    }
    println!(
        "{}",
        if restores_asleep(&s) {
            "After a stop of herdr, saved agents come back asleep."
        } else {
            "After a stop of herdr, saved agents come back running."
        }
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::{KeyEvent, KeyEventState};

    fn entry(agent: &str, resume: &[&str]) -> Entry {
        Entry {
            terminal: "t7".to_string(),
            name: None,
            agent: agent.to_string(),
            account: format!("{agent}-1"),
            account_name: "work".to_string(),
            conversation: "open".to_string(),
            session: Some("abc".to_string()),
            resume: resume.iter().map(|w| w.to_string()).collect(),
            options: vec!["--model".to_string(), "opus".to_string()],
            cwd: Some("/tmp/it's here".to_string()),
            parent: None,
            keep: true,
            outlive: true,
            notify: true,
            asleep: true,
            pinned: false,
            space: None,
            place: None,
            waiting_since: None,
            restore_error: None,
            displaced_from: None,
            resume_pid: None,
        }
    }

    fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
        Event::Key(KeyEvent {
            code,
            modifiers,
            kind: KeyEventKind::Press,
            state: KeyEventState::NONE,
        })
    }

    /// The one rule every path that sleeps by itself asks.
    #[test]
    fn auto_sleep_off_and_pins_keep_agents_awake() {
        let on = Settings::default();
        assert_eq!((on.herdr_sleep_minutes, on.herdr_pinned_awake), (30, true));
        assert!(by_itself(&on, false) && !by_itself(&on, true));
        // Saved asleep, or a restore asked to: asleep, but never a pinned one.
        assert!(back_asleep(&on, false, true, false) && back_asleep(&on, true, false, false));
        assert!(!back_asleep(&on, false, false, false));
        assert!(!back_asleep(&on, true, true, true));

        let unpinned_rule = Settings {
            herdr_pinned_awake: false,
            ..Settings::default()
        };
        assert!(by_itself(&unpinned_rule, true));
        assert!(back_asleep(&unpinned_rule, false, true, true));

        let off = Settings {
            herdr_sleep_minutes: 0,
            ..Settings::default()
        };
        assert!(!by_itself(&off, false) && !by_itself(&off, true));
        assert!(!back_asleep(&off, false, true, false));
        // `restore --asleep` is a person asking.
        assert!(back_asleep(&off, true, false, false));
        // For a pinned agent too: the pin rule is greyed and does nothing.
        assert!(back_asleep(&off, true, false, true) && back_asleep(&off, true, true, true));
        assert!(!back_asleep(&off, false, true, true));
        assert_eq!(policy_json(&off)["keep_pinned_awake"], false);
        assert_eq!(policy_json(&on)["keep_pinned_awake"], true);
        assert_eq!(policy_json(&off)["restore_asleep"], false);
        assert_eq!(policy_json(&on)["restore_asleep"], true);
    }

    #[test]
    fn a_sleeper_holds_its_agent_on_its_own_command_line() {
        let mut e = entry("claude", &["--resume", "abc"]);
        // Characters that would break or inject in non-POSIX shells (pwsh, nu, fish).
        e.cwd = Some(r#"/tmp/it's\here';id;#"#.to_string());
        let words = sleeper_words(&e).unwrap();
        assert_eq!(words[..3], ["cswap", "herdr", "sleeper"]);
        // Payload is URL-safe base64 without padding: needs no shell quoting at all.
        assert!(words[3]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_')));
        assert_eq!(herdr::quote(&words[3]), words[3]);
        assert_eq!(sleeper_entry(&words), Some(e.clone()));
        // As herdr shows it: the full path of the program.
        let mut shown = words.clone();
        shown[0] = "/home/me/.local/bin/cswap".to_string();
        assert_eq!(sleeper_entry(&shown), Some(e.clone()));
        // Older raw JSON sleepers still decode.
        let legacy = vec![
            "cswap".to_string(),
            "herdr".to_string(),
            "sleeper".to_string(),
            serde_json::to_string(&e).unwrap(),
        ];
        assert_eq!(sleeper_entry(&legacy), Some(e));
        // Anything else is not a sleeper.
        let other = ["cswap", "herdr", "ls"].map(String::from);
        assert_eq!(sleeper_entry(&other), None);
        let mut bad = words.clone();
        bad[3] = "{not json".to_string();
        assert_eq!(sleeper_entry(&bad), None);
        let mut renamed = words;
        renamed[0] = "claude".to_string();
        assert_eq!(sleeper_entry(&renamed), None);
        assert_eq!(sleeper_entry(&[]), None);
    }

    #[test]
    fn a_sleeper_marks_the_agent_it_holds_beside_the_time() {
        assert_eq!(
            mark_labels(1_796_720_516, "codex"),
            ["cswap.asleep=1796720516", "cswap.agent=codex"]
        );
        // An entry without an agent still marks the time.
        assert_eq!(mark_labels(5, ""), ["cswap.asleep=5"]);
    }

    #[test]
    fn waking_resumes_the_conversation_with_the_message_as_its_first_prompt() {
        let claude = entry("claude", &["--resume", "abc"]);
        assert_eq!(
            wake_agent_args(&claude, None),
            ["--model", "opus", "--resume", "abc"]
        );
        // A message that starts like an option is still the prompt.
        assert_eq!(
            wake_agent_args(&claude, Some("-v please"))[4..],
            ["--", "-v please"]
        );
        let codex = entry("codex", &["resume", "abc"]);
        assert_eq!(
            wake_agent_args(&codex, Some("<hc from=\"t3 lead\">go on</hc>"))[1..],
            [
                "opus",
                "resume",
                "abc",
                "--",
                "<hc from=\"t3 lead\">go on</hc>"
            ]
        );
        let agy = entry("agy", &["--conversation", "abc"]);
        assert_eq!(
            wake_agent_args(&agy, Some("--cswap=other"))[3..],
            ["abc", "--prompt-interactive", "--cswap=other"]
        );
    }

    #[test]
    fn failed_wake_returns_an_error_in_process_without_exec() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Claude);
        let acc = crate::manage::create(Harness::Claude, "work").unwrap();
        // Account exists, is NOT signed in, and has no binary.
        let mut e = entry("claude", &["--resume", "abc"]);
        e.account = acc.key();
        e.account_name = acc.title();
        e.cwd = Some(sb.root().to_string_lossy().to_string());
        let err = become_agent(&e, Some("keep this message"), None, None);
        assert!(err.to_string().contains("not signed in"), "{err:#}");
    }

    #[test]
    fn typed_and_pasted_text_goes_with_the_wake() {
        let none = KeyModifiers::NONE;
        let mut input = Input::default();
        // Enter alone wakes it with nothing to say.
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(None))
        );
        // What `hc send` does: a paste, then Enter.
        input.feed(&Event::Paste("<hc from=\"t3\">two\nlines</hc>".to_string()));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(Some(
                "<hc from=\"t3\">two\nlines</hc>".to_string()
            )))
        );
        assert!(input.text.is_empty());
        // Shift+Enter, Alt+Enter and Tab stay in the draft instead of waking.
        input.feed(&key(KeyCode::Char('a'), none));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, KeyModifiers::SHIFT)),
            Some(Ask::Redraw)
        );
        assert_eq!(input.feed(&key(KeyCode::Tab, none)), Some(Ask::Redraw));
        input.feed(&key(KeyCode::Char('b'), none));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, KeyModifiers::ALT)),
            Some(Ask::Redraw)
        );
        input.feed(&key(KeyCode::Char('c'), none));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(Some("a\n\tb\nc".to_string())))
        );
        // External wake (Ctrl+W) wakes with NO message even with a stray draft.
        input.feed(&key(KeyCode::Char('j'), none));
        assert_eq!(
            input.feed(&key(KeyCode::Char('w'), KeyModifiers::CONTROL)),
            Some(Ask::Wake(None))
        );
        assert_eq!(input.text, "j");
        input.feed(&key(KeyCode::Esc, none));
        // Typed by hand, with a mistake taken back.
        for ch in "hix".chars() {
            input.feed(&key(KeyCode::Char(ch), none));
        }
        input.feed(&key(KeyCode::Backspace, none));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(Some("hi".to_string())))
        );
        // Esc clears, and blank text is no message.
        input.feed(&key(KeyCode::Char('x'), none));
        input.feed(&key(KeyCode::Esc, none));
        input.feed(&Event::Paste("  \n".to_string()));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(None))
        );
        // Ctrl+C leaves it stopped, and is not typed.
        input.feed(&key(KeyCode::Char('a'), none));
        assert_eq!(
            input.feed(&key(KeyCode::Char('c'), KeyModifiers::CONTROL)),
            Some(Ask::Leave)
        );
        assert_eq!(input.text, "a");
    }

    /// The cursor opens on the agent's own account and goes back there with
    /// any typed text, so the Enter of an `hc send` never picks another one.
    #[test]
    fn only_a_person_at_the_list_picks_another_account() {
        let none = KeyModifiers::NONE;
        let mut input = Input::default();
        // Nothing on offer: the arrows do nothing.
        assert_eq!(input.feed(&key(KeyCode::Down, none)), None);
        input.others = 2;
        for (press, at) in [
            (KeyCode::Down, 1),
            (KeyCode::Down, 2),
            (KeyCode::Down, 2),
            (KeyCode::Up, 1),
        ] {
            input.feed(&key(press, none));
            assert_eq!(input.at, at);
        }
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(None))
        );
        assert_eq!(input.at, 1, "Enter starts the picked one");
        // A message, pasted or typed, and `cswap herdr wake`.
        input.feed(&Event::Paste("a report".to_string()));
        assert_eq!(input.at, 0);
        input.feed(&key(KeyCode::Down, none));
        assert_eq!(
            input.feed(&key(KeyCode::Enter, none)),
            Some(Ask::Wake(Some("a report".to_string())))
        );
        assert_eq!(input.at, 1, "a kept message goes to the picked one");
        input.feed(&key(KeyCode::Char('1'), none));
        assert_eq!(input.at, 0);
        input.feed(&key(KeyCode::Down, none));
        input.feed(&key(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(input.at, 0);
    }

    #[test]
    fn the_offer_keeps_the_picked_account_in_view() {
        let other = |name: &str, usage: &str| Other {
            key: "claude-2".into(),
            name: name.into(),
            usage: usage.into(),
        };
        let e = entry("claude", &["--resume", "abc"]);
        let own = &e.account_name;
        let others = [other("work", "week 42%"), other("personal", "")];
        let lines = offer_lines(&e, &others, 1, 9);
        assert_eq!(
            lines[1..],
            [
                format!("  Try {own} again"),
                "❯ work      week 42%".to_string(),
                "  personal".to_string()
            ]
        );
        // A small pane.
        assert_eq!(offer_lines(&e, &others, 2, 1)[1..], ["❯ personal"]);
        assert!(offer_lines(&e, &[], 0, 9).is_empty());
    }

    /// Signed out, disabled or gone: each says so and offers the accounts of
    /// the same agent that can start. A working account offers nothing.
    #[test]
    fn a_stuck_sleeper_offers_the_accounts_that_can_start() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
        let spare = crate::manage::create(Harness::Claude, "spare").unwrap();
        crate::manage::create(Harness::Claude, "empty").unwrap();
        sb.login(&spare);
        let mut e = entry("claude", &["--resume", "abc"]);
        e.account = work.key();
        e.account_name = work.title();
        let own = work.key();
        let offered = |e: &Entry| {
            let (why, others) = stuck(e).expect("stuck");
            assert!(others.iter().any(|o| o.key == spare.key()), "{others:?}");
            assert!(others.iter().all(|o| o.key != own && o.name != "empty"));
            why
        };
        assert!(offered(&e).contains("not signed in"));
        sb.login(&work);
        assert_eq!(stuck(&e), None);
        crate::manage::set_enabled(&mut work, false).unwrap();
        assert!(offered(&e).contains("is disabled"));
        e.account = "claude-9".into();
        assert!(offered(&e).contains("is gone"));
    }

    /// A sleeper on an account disabled since never wakes: it stays, with
    /// the refusal, so enabling the account brings it back.
    #[test]
    fn a_sleeper_reads_its_conversations_title_through_the_account() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Claude);
        let work = crate::manage::create(Harness::Claude, "work").unwrap();
        let id = "331f417b-2a65-495b-800a-ce4414c36502";
        let folder = work.config_dir().join("projects").join("-tmp-it-s-here");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(
            folder.join(format!("{id}.jsonl")),
            "{\"type\":\"ai-title\",\"aiTitle\":\"Internet lagging and slow\"}\n",
        )
        .unwrap();
        let reg = Registry::load().unwrap();
        let mut e = entry("claude", &["--resume", id]);
        e.session = Some(id.to_string());
        assert_eq!(
            held_title(&reg, &e).as_deref(),
            Some("Internet lagging and slow")
        );
        // No conversation, or an account that is gone: no title.
        e.session = None;
        assert_eq!(held_title(&reg, &e), None);
        e.session = Some(id.to_string());
        e.account = "claude-9".to_string();
        assert_eq!(held_title(&reg, &e), None);
    }

    #[test]
    fn the_title_goes_on_the_terminal_as_osc_2() {
        assert_eq!(
            title_escape("Internet lagging"),
            "\u{1b}]2;Internet lagging\u{7}"
        );
        assert_eq!(title_escape(""), "\u{1b}]2;\u{7}");
    }

    #[test]
    fn a_sleeper_on_a_disabled_account_does_not_wake() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
        sb.login(&work);
        crate::manage::set_enabled(&mut work, false).unwrap();
        let err = become_agent(
            &entry("claude", &["--resume", "abc"]),
            Some("go on"),
            None,
            None,
        );
        assert_eq!(
            err.to_string(),
            "claude-1 (work) is disabled. Enable it in the dashboard or run: cswap enable claude-1"
        );
    }
}
