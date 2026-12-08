//! An idle agent in herdr holds a few hundred megabytes, and its MCP servers
//! more. Pausing it frees nothing, so sleep stops it, the way a restart does,
//! and puts a small sleeper in its terminal in its place. The terminal, its
//! tab, its place and its sub-agents stay as they are.
//!
//! The sleeper is `cswap herdr sleeper '<json>'`: the JSON is what a save
//! writes for the agent (account, conversation, options, folder, name). It is
//! on the sleeper's own command line, so herdr shows it (`hc get` lists the
//! program in front with its arguments) and nothing on disk can go stale.
//!
//! The sleeper shows one line and waits. Enter wakes the agent; text typed or
//! pasted first, which is how `hc send` delivers a message, goes to the agent
//! as its first prompt, so a message to a sleeping agent is not lost. Waking
//! replaces the sleeper's process with the agent (`exec`): same terminal, same
//! pid, same account and conversation, and nothing of the sleeper stays.
//!
//! A sleeper marks its terminal with the label `cswap.asleep`, so the cswap
//! layout can show it, and takes the label off when it wakes or leaves.

use std::io::{IsTerminal, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{bail, Context, Result};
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
use crate::herdr_saved::{self, Entry};
use crate::sessions::{self, Talk};
use crate::store::{Registry, Settings};
use crate::text::{truncate, Paint};

/// The label on a sleeping agent's terminal. Its value is when it fell
/// asleep, in seconds since 1970.
pub const LABEL: &str = "cswap.asleep";

/// The command a sleeper runs as, after the program's name.
const SUBCOMMAND: [&str; 2] = ["herdr", "sleeper"];

// ------------------------------------------------------------------ the data

/// The words that start a sleeper holding `e`.
pub(crate) fn sleeper_words(e: &Entry) -> Result<Vec<String>> {
    let data = serde_json::to_string(e).context("the agent's data cannot be written down")?;
    Ok(["cswap", SUBCOMMAND[0], SUBCOMMAND[1]]
        .map(String::from)
        .into_iter()
        .chain([data])
        .collect())
}

/// What the sleeper with this command line holds; none when it is not a
/// sleeper.
pub(crate) fn sleeper_entry(argv: &[String]) -> Option<Entry> {
    let program = Path::new(argv.first()?).file_stem()?.to_string_lossy();
    if program != "cswap" || argv.get(1..3)? != SUBCOMMAND {
        return None;
    }
    serde_json::from_str(argv.get(3)?).ok()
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

/// What the cswap layout reads to decide when to put agents to sleep.
pub fn policy_json(s: &Settings) -> Value {
    json!({
        // 0: never on its own.
        "auto_sleep_minutes": s.herdr_sleep_minutes,
        "restore_asleep": s.herdr_restore_asleep,
        "label": LABEL,
    })
}

// ------------------------------------------------------------------ marking

/// Mark `t` as asleep. Best effort: the sleeper works without the label.
fn mark(t: &str) {
    let since = chrono::Utc::now().timestamp();
    let _ = hc(&["label", t, &format!("{LABEL}={since}")]);
}

/// Take the mark off `t`. Best effort, as `mark`.
pub(crate) fn unmark(t: &str) {
    let _ = hc(&["label", t, &format!("{LABEL}=")]);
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
    if r.talk == Talk::Unknown {
        return Some(format!(
            "cswap cannot tell which conversation {t} is in, and waking it would start a new one, {left}"
        ));
    }
    None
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

/// Stop the agent in `t` and put a sleeper in its place.
pub fn sleep(c: &Ctx, t: &str) -> Result<Slept> {
    let r = herdr::running(c, t)?;
    if let Some(why) = why_awake(&r) {
        bail!(why);
    }
    let held = Entry {
        asleep: true,
        ..herdr_saved::entry_of(&r.terminal, r.pid, r.acc)?
    };
    let line = herdr_saved::quoted(&sleeper_words(&held)?);
    let manual = herdr_saved::manual_line(c, &held);
    herdr::stop_to_shell(&r, &manual)?;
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
    pub session: Option<String>,
    /// Was the agent seen running?
    pub started: bool,
}

/// Wake the agent asleep in `t`, as Enter in its sleeper does.
pub fn wake(c: &Ctx, t: &str) -> Result<Woke> {
    let term = Terminal::get(t)?;
    let address = term.address.clone();
    if !term.live {
        bail!("{address} has ended");
    }
    let held =
        sleeper_entry(&term.front_argv).with_context(|| format!("{address} is not asleep"))?;
    let acc = c.reg.get(&held.account).with_context(|| {
        format!(
            "the account {} is gone, so {address} cannot wake on it",
            held.account_name
        )
    })?;
    if let Some(cwd) = held.cwd.as_deref().filter(|d| !Path::new(d).is_dir()) {
        bail!("the folder {address} ran in is gone: {cwd}");
    }
    hc(&["keys", &address, "enter"])?;
    let key = acc.key();
    let started = herdr::wait_for(&address, Duration::from_secs(15), |term| {
        let live = sessions::scan(&c.reg);
        Ok(term
            .front
            .is_some_and(|pid| live.get(&key).is_some_and(|pids| pids.contains(&pid))))
    })?;
    Ok(Woke {
        terminal: address,
        agent: acc.harness,
        account: acc.title(),
        session: held.session,
        started,
    })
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

/// The arguments for cswap that wake the agent of `e` on `selector`, with
/// `prompt` as its first message.
fn wake_args(e: &Entry, selector: &str, prompt: Option<&str>) -> Vec<String> {
    let mut words = herdr_saved::launch_words(e, selector);
    words.remove(0);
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
    Redraw,
}

/// The text typed or pasted so far.
#[derive(Debug, Default)]
struct Input {
    text: String,
}

impl Input {
    fn feed(&mut self, ev: &Event) -> Option<Ask> {
        match ev {
            Event::Paste(text) => {
                self.text.push_str(text);
                Some(Ask::Redraw)
            }
            Event::Resize(..) => Some(Ask::Redraw),
            Event::Key(k) if k.kind != KeyEventKind::Release => {
                let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
                match k.code {
                    KeyCode::Enter => {
                        let text = std::mem::take(&mut self.text);
                        let text = text.trim();
                        Some(Ask::Wake((!text.is_empty()).then(|| text.to_string())))
                    }
                    KeyCode::Char('c' | 'd') if ctrl => Some(Ask::Leave),
                    KeyCode::Char(ch) if !ctrl => {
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

fn draw(p: &Paint, e: &Entry, input: &Input, note: Option<&str>) -> Result<()> {
    let cols = terminal::size().map_or(80, |(w, _)| usize::from(w)).max(20) - 1;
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
    out.flush()?;
    Ok(())
}

/// Become the agent. Returns only when that could not be done, and why.
fn become_agent(e: &Entry, prompt: Option<&str>) -> anyhow::Error {
    let attempt = || -> Result<std::convert::Infallible> {
        let reg = Registry::load()?;
        let acc = reg
            .get(&e.account)
            .with_context(|| format!("the account {} is gone", e.account_name))?;
        if let Some(cwd) = &e.cwd {
            std::env::set_current_dir(cwd)
                .with_context(|| format!("its folder cannot be opened: {cwd}"))?;
        }
        let exe = std::env::current_exe().context("cswap cannot find its own program")?;
        let mut cmd = std::process::Command::new(exe);
        cmd.args(wake_args(e, &herdr::selector(acc), prompt));
        crate::platform::become_program(cmd)
    };
    match attempt() {
        Ok(never) => match never {},
        Err(err) => err,
    }
}

/// `cswap herdr sleeper '<json>'`: hold an agent's place until it is woken.
pub fn sleeper_cmd(data: &str) -> Result<()> {
    let held: Entry =
        serde_json::from_str(data).context("the sleeper's data is not what a save writes")?;
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        bail!("the sleeper needs a terminal to wait in");
    }
    let terminal = std::env::var("HC_TERMINAL_ID")
        .ok()
        .filter(|t| !t.is_empty());
    let p = Paint::stdout();
    let mut input = Input::default();
    let mut note: Option<String> = None;
    loop {
        if let Some(t) = &terminal {
            mark(t);
        }
        let ask = {
            let _raw = Raw::enter()?;
            loop {
                draw(&p, &held, &input, note.as_deref())?;
                match input.feed(&event::read()?) {
                    Some(Ask::Redraw) | None => {}
                    Some(ask) => break ask,
                }
            }
        };
        if let Some(t) = &terminal {
            unmark(t);
        }
        let prompt = match ask {
            Ask::Wake(prompt) => prompt,
            _ => {
                let selector = Registry::load()
                    .ok()
                    .and_then(|reg| reg.get(&held.account).map(herdr::selector))
                    .unwrap_or_else(|| held.account.clone());
                println!(
                    "{} stays stopped. Start it again with:\n  {}",
                    called(&held),
                    herdr_saved::quoted(&herdr_saved::launch_words(&held, &selector))
                );
                return Ok(());
            }
        };
        let err = become_agent(&held, prompt.as_deref());
        // Not woken: the message is kept, to go with the next try.
        if let Some(text) = prompt {
            input.text = text;
        }
        note = Some(format!("It did not wake: {err:#}"));
    }
}

// ------------------------------------------------------------------ commands

/// `cswap herdr sleep <terminal>`.
pub fn sleep_cmd(t: &str, as_json: bool) -> Result<()> {
    let c = Ctx::load()?;
    let s = sleep(&c, t)?;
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
    if !w.started {
        println!(
            "{}",
            c.p.warn(
                "Enter was pressed, but the agent is not seen running yet: look at the terminal."
            )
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
        0 => println!("Auto-sleep is off."),
        n => println!("An idle agent goes to sleep after {n} min."),
    }
    println!(
        "{}",
        if s.herdr_restore_asleep {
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

    #[test]
    fn a_sleeper_holds_its_agent_on_its_own_command_line() {
        let e = entry("claude", &["--resume", "abc"]);
        let words = sleeper_words(&e).unwrap();
        assert_eq!(words[..3], ["cswap", "herdr", "sleeper"]);
        assert_eq!(sleeper_entry(&words), Some(e.clone()));
        // As herdr shows it: the full path of the program.
        let mut shown = words.clone();
        shown[0] = "/home/me/.local/bin/cswap".to_string();
        assert_eq!(sleeper_entry(&shown), Some(e));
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
    fn waking_resumes_the_conversation_with_the_message_as_its_first_prompt() {
        let claude = entry("claude", &["--resume", "abc"]);
        assert_eq!(
            wake_args(&claude, "work", None),
            [
                "claude",
                "--cswap=work",
                "--model",
                "opus",
                "--resume",
                "abc"
            ]
        );
        // A message that starts like an option is still the prompt.
        assert_eq!(
            wake_args(&claude, "work", Some("-v please"))[6..],
            ["--", "-v please"]
        );
        let codex = entry("codex", &["resume", "abc"]);
        assert_eq!(
            wake_args(&codex, "root", Some("<hc from=\"t3 lead\">go on</hc>"))[3..],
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
            wake_args(&agy, "work", Some("hi"))[5..],
            ["abc", "--prompt-interactive", "hi"]
        );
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
}
