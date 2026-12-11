//! Claude Code's account guard. Since 2.1.341, resuming a conversation that
//! another account started stops at a question:
//!
//! ```text
//!  This session belongs to another account
//!  Started as another account, Logged in as me@example.com
//!  ❯ 1. Exit Claude Code
//!    2. Change login
//!    3. Copy to me@example.com and continue
//!  enter to confirm · esc to exit
//! ```
//!
//! Its default is Exit. A switch, a restart or a wake means "go on here", so
//! cswap picks the copy: Claude copies the conversation to the account it
//! runs on, and the original stays with the account that started it. Claude
//! then asks to confirm the copy:
//!
//! ```text
//!  Copy this session to me@example.com?
//!  Continuing this conversation in a new account shares its history,
//!  including the files that Claude read, with that account.
//!    Continue
//!  ❯ Go Back
//!  enter to confirm · esc to cancel
//! ```
//!
//! Its default is Go Back. cswap picks Continue when it names the account
//! the copy named.
//!
//! cswap presses a key only when it is sure:
//! - the screen is exactly one of the two as cswap knows them: the title is
//!   a whole line, the options come in order with one cursor, and nothing
//!   but blank lines or the frame sits below the hint;
//! - the question appeared after the launch: a screen that showed it before
//!   is never answered, and a confirmation counts only after cswap chose
//!   the copy;
//! - Claude, on the account it was launched on, is in front of the terminal
//!   right before each key;
//! - Enter goes only once the screen shows the cursor on cswap's choice.
//!
//! Claude counts as past its start (no question, or the copy done) only
//! from its live prompt: the input box at the bottom of the screen, with
//! only Claude's own status lines below it, read after cswap's last key, no
//! dialog anywhere on the screen, herdr not counting the terminal as
//! blocked, and all of that for a steady moment. The moment is short when
//! herdr says idle all along, and herdr's status changed since the watch
//! began, so that idle is about this Claude; otherwise a second. The
//! question going away is not enough, nor is an old prompt box left higher
//! on the screen. Anything else is left to a person, and the launch says
//! so. The watch starts only once herdr sees this Claude in front, as the
//! kernel does.
//!
//! The screen and herdr's status are read every `POLL` (100 ms), from the
//! launch to the end of the watch.

use crate::herdr::{hc, stopped, Tick};
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

const ASK_TITLE: &str = "this session belongs to another account";
const CONFIRM_FROM: &str = "Copy this session to ";
const CONFIRM_TILL: &str = "?";
const HINT: &str = "enter to confirm";
const EXIT: &str = "Exit Claude Code";
const LOGIN: &str = "Change login";
const COPY_FROM: &str = "Copy to ";
const COPY_TILL: &str = " and continue";
const CONTINUE: &str = "Continue";
const GO_BACK: &str = "Go Back";
/// The copy's place among the question's options.
const COPY: usize = 2;
/// Continue's place among the confirmation's options.
const GO_ON: usize = 0;
/// The most lines a dialog spans from its title to its hint (its text wraps
/// on a narrow terminal).
const SPAN: usize = 16;
/// The most lines a draft in Claude's prompt box may take.
const DRAFT: usize = 12;
/// The most lines Claude draws below its prompt box, each indented: its
/// status line, its hints, and a line for each background agent.
const BELOW: usize = 16;

/// How long a launch is watched for the question. Claude asks while it
/// loads the conversation, before its prompt shows; the watch ends as soon
/// as the prompt does. `CSWAP_GUARD_WATCH_MS` changes it for tests.
pub(crate) const WATCH: Duration = Duration::from_secs(6);
/// How long the screen may take to show a key's effect (short in unit
/// tests, whose fake screens change at once).
const SETTLE: Duration = if cfg!(test) {
    Duration::from_millis(600)
} else {
    Duration::from_secs(3)
};
/// How long Claude may take to ask the next thing, or to copy the
/// conversation and wait at its prompt.
const GONE: Duration = if cfg!(test) {
    Duration::from_millis(800)
} else {
    Duration::from_secs(8)
};
/// How long Claude must stay at its prompt before it counts: one dialog can
/// follow a moment after another went.
const STEADY: Duration = if cfg!(test) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(1)
};
/// As `STEADY`, while herdr says idle all along, once herdr's status
/// changed since the watch began: herdr says blocked as soon as Claude
/// shows a dialog, so the two together need fewer reads. An idle that never
/// changed may still be the Claude before this one's.
const AGREED: Duration = if cfg!(test) {
    Duration::from_millis(100)
} else {
    Duration::from_millis(300)
};

fn watch_for() -> Duration {
    std::env::var("CSWAP_GUARD_WATCH_MS")
        .ok()
        .and_then(|ms| ms.parse().ok())
        .map(Duration::from_millis)
        .unwrap_or(WATCH)
}

/// A line without its frame and the space around it.
fn bare(line: &str) -> &str {
    line.trim_matches(|c: char| c == '│' || c == '|' || c.is_whitespace())
}

/// A blank line, or only the frame: box-drawing and block characters (the
/// confirmation's top edge is a row of `▔`).
fn is_frame(line: &str) -> bool {
    line.chars()
        .all(|c| c.is_whitespace() || ('\u{2500}'..='\u{259F}').contains(&c) || c == '|')
}

/// A horizontal rule, as Claude draws above and below its prompt. Claude
/// Code 2.1.345 writes the conversation's title into the rule above it
/// (`──── Fix the deploy (Branch) ─`, as after a copy), so words may sit
/// between its ends.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    let rule = |c: char| c == '─' || c == '━';
    t.chars().filter(|&c| rule(c)).count() >= 10 && t.starts_with(rule) && t.ends_with(rule)
}

fn is_hint(line: &str) -> bool {
    bare(line).to_lowercase().starts_with(HINT)
}

/// An account as a dialog names it: some words, nothing around them.
fn account(words: &str) -> Option<&str> {
    (!words.is_empty() && words.trim() == words).then_some(words)
}

/// Which of Claude's two dialogs the screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Which account keeps the conversation.
    Ask,
    /// Whether to go ahead with the copy.
    Confirm,
}

/// The dialog whose title `line` is, as a whole line, and the account the
/// title names (only the confirmation's does).
fn title_of(line: &str) -> Option<(Kind, Option<&str>)> {
    let b = bare(line);
    if b.eq_ignore_ascii_case(ASK_TITLE) {
        return Some((Kind::Ask, None));
    }
    let to = account(b.strip_prefix(CONFIRM_FROM)?.strip_suffix(CONFIRM_TILL)?)?;
    Some((Kind::Confirm, Some(to)))
}

/// One line of a dialog: whether the cursor is on it, whether it is
/// numbered like an option, and its words without the frame, cursor and
/// number.
fn line_of(line: &str) -> (bool, bool, &str) {
    let s = bare(line);
    let (cursor, s) = match s.strip_prefix('❯') {
        Some(rest) => (true, rest.trim_start()),
        None => (false, s),
    };
    match s.split_once(". ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => {
            (cursor, true, rest.trim())
        }
        _ => (cursor, false, s.trim()),
    }
}

/// Which of the dialog's options `words` are, if any, and the account the
/// copy names.
fn option_of(kind: Kind, words: &str) -> Option<(usize, Option<&str>)> {
    match kind {
        Kind::Ask if words == EXIT => Some((0, None)),
        Kind::Ask if words == LOGIN => Some((1, None)),
        Kind::Ask => {
            let to = account(words.strip_prefix(COPY_FROM)?.strip_suffix(COPY_TILL)?)?;
            Some((COPY, Some(to)))
        }
        Kind::Confirm if words == CONTINUE => Some((GO_ON, None)),
        Kind::Confirm if words == GO_BACK => Some((1, None)),
        Kind::Confirm => None,
    }
}

/// Where Claude's live prompt is: a `❯` line between two rules (its input
/// box), with nothing below the closing rule but Claude's own lines (at most
/// `BELOW`, each indented, none a `❯` or a dialog's). A box with anything
/// else below it, such as a shell line or the start of a new Claude, is an
/// old one left on the screen.
fn prompt_at(lines: &[&str]) -> Option<usize> {
    let last = lines.iter().rposition(|l| !l.trim().is_empty())?;
    let close = (0..=last).rev().find(|&i| is_rule(lines[i]))?;
    let below: Vec<&str> = lines[close + 1..=last]
        .iter()
        .copied()
        .filter(|l| !l.trim().is_empty())
        .collect();
    let status = |l: &str| {
        l.starts_with(char::is_whitespace)
            && !l.contains('❯')
            && title_of(l).is_none()
            && !is_hint(l)
    };
    if below.len() > BELOW || !below.iter().all(|l| status(l)) {
        return None;
    }
    // The `❯` line under the opening rule, with only the draft between it
    // and the closing rule.
    (close.saturating_sub(DRAFT)..close)
        .rev()
        .find(|&i| i > 0 && lines[i].trim_start().starts_with('❯') && is_rule(lines[i - 1]))
        .filter(|&i| !lines[i + 1..close].iter().any(|l| is_rule(l)))
}

/// What the screen shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seen {
    /// No dialog.
    Clear,
    /// The question as cswap knows it, with the cursor on option `cursor`
    /// (0 Exit, 1 Change login, 2 the copy to account `to`).
    Ask { cursor: usize, to: String },
    /// The confirmation of a copy to account `to`, with the cursor on
    /// option `cursor` (0 Continue, 1 Go Back).
    Confirm { cursor: usize, to: String },
    /// Something like them, worded or laid out otherwise: hands off.
    Odd,
}

/// Read a screen for Claude's dialogs.
pub(crate) fn seen(screen: &str) -> Seen {
    let lines: Vec<&str> = screen.lines().collect();
    let Some((at, (kind, named))) = lines
        .iter()
        .enumerate()
        .rev()
        .find_map(|(i, l)| title_of(l).map(|t| (i, t)))
    else {
        return Seen::Clear;
    };
    // Claude's prompt below the title: the dialog, if it was one, is over.
    if prompt_at(&lines).is_some_and(|p| p > at) {
        return Seen::Clear;
    }
    let rest = &lines[at + 1..];
    let Some(hint) = rest.iter().take(SPAN).position(|l| is_hint(l)) else {
        return Seen::Odd;
    };
    let mut options = Vec::new();
    let mut cursor = Vec::new();
    let mut copy_to = None;
    for l in &rest[..hint] {
        if is_frame(l) {
            continue;
        }
        let (on, numbered, words) = line_of(l);
        if words.is_empty() {
            continue;
        }
        match option_of(kind, words) {
            Some((i, to)) => {
                if on {
                    cursor.push(options.len());
                }
                options.push(i);
                copy_to = copy_to.or(to);
            }
            // Its other words ("Started as another account, …") come
            // before the options; anything else is a layout cswap does not know.
            None if options.is_empty() && !on && !numbered => {}
            None => return Seen::Odd,
        }
    }
    // Nothing may sit below the hint but blank lines and the frame.
    if !rest[hint + 1..].iter().all(|l| is_frame(l)) {
        return Seen::Odd;
    }
    match (
        kind,
        options.as_slice(),
        cursor.as_slice(),
        named.or(copy_to),
    ) {
        (Kind::Ask, [0, 1, COPY], [c], Some(to)) => Seen::Ask {
            cursor: *c,
            to: to.to_string(),
        },
        (Kind::Confirm, [GO_ON, 1], [c], Some(to)) => Seen::Confirm {
            cursor: *c,
            to: to.to_string(),
        },
        _ => Seen::Odd,
    }
}

/// Claude's live prompt shows, and no dialog anywhere on the screen: no
/// dialog title and no hint line, even above the prompt.
pub(crate) fn ready(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    prompt_at(&lines).is_some() && !lines.iter().any(|l| title_of(l).is_some() || is_hint(l))
}

/// What came of watching a launch for Claude's question.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guard {
    /// Claude did not ask.
    NotAsked,
    /// Claude asked, cswap chose the copy (and confirmed it when Claude
    /// asked to), and Claude waits at its prompt.
    Copied,
    /// Claude asks in a way cswap does not know, the question was there
    /// before the launch, or cswap's choice did not take: a person answers.
    Left,
    /// cswap chose the copy, but Claude still waits for something: a
    /// follow-up cswap does not know, a confirmation it could not answer, or
    /// herdr still counts the terminal as blocked.
    Waits,
    /// Claude is no longer in front of the terminal.
    Ended,
}

/// What a person is told when cswap leaves the question to them.
pub(crate) fn note(t: &str) -> String {
    format!("Claude asks which account keeps the conversation; answer it in {t}")
}

/// What a person is told when Claude still waits after cswap's answer.
pub(crate) fn note_waits(t: &str) -> String {
    format!("cswap chose to copy the conversation, but Claude still waits for an answer in {t}; answer it there")
}

/// The screen of `t`, as `hc read` gives it.
pub(crate) fn screen(t: &str) -> Result<String> {
    let out = hc(&["read", t, "--json"])?;
    let v: serde_json::Value = serde_json::from_str(&out).context("hc read printed no JSON")?;
    v["text"]
        .as_str()
        .map(String::from)
        .context("hc read gave no screen text")
}

/// The screen before a launch: none when it could not be read, which keeps
/// cswap's hands off whatever shows next.
pub(crate) fn snapshot(t: &str) -> Option<String> {
    screen(t).ok()
}

/// One launch to watch.
pub(crate) struct Watch<'a> {
    pub(crate) t: &'a str,
    /// The screen before the launch.
    pub(crate) before: Option<String>,
    /// Is Claude, on the account it was launched on, in front in `t` now?
    pub(crate) here: &'a dyn Fn() -> Result<bool>,
    /// herdr's status for `t` now: `idle`, `blocked` (waiting on a
    /// person)... None when herdr gives none.
    pub(crate) status: &'a dyn Fn() -> Result<Option<String>>,
}

/// Press `keys` in `t`, only while Claude is in front. False when it is not.
fn press(w: &Watch, keys: &[&str]) -> Result<bool> {
    if !(w.here)()? {
        return Ok(false);
    }
    let mut args = vec!["keys", w.t];
    args.extend_from_slice(keys);
    hc(&args)?;
    Ok(true)
}

/// Read `t` until `done` says yes about the screen or Claude leaves, for at
/// most `wait`. The last sight, or none when Claude left.
fn watch(w: &Watch, wait: Duration, done: impl Fn(&str) -> bool) -> Result<Option<String>> {
    let until = Instant::now() + wait;
    let mut tick = Tick::new();
    loop {
        if !(w.here)()? {
            return Ok(None);
        }
        let text = screen(w.t)?;
        if done(&text) || Instant::now() >= until {
            return Ok(Some(text));
        }
        tick.wait();
    }
}

/// The cursor of the question on a screen, if it shows the question with
/// the copy to account `to`.
fn ask_cursor(s: &str, to: &str) -> Option<usize> {
    match seen(s) {
        Seen::Ask { cursor, to: named } if named == to => Some(cursor),
        _ => None,
    }
}

/// The cursor of the confirmation on a screen, if it shows one for a copy
/// to account `to`.
fn confirm_cursor(s: &str, to: &str) -> Option<usize> {
    match seen(s) {
        Seen::Confirm { cursor, to: named } if named == to => Some(cursor),
        _ => None,
    }
}

/// Follows how long Claude has been at its live prompt, read after cswap's
/// last key, with herdr not counting the terminal as blocked; how long
/// herdr has said idle with it; and whether herdr's status was anything but
/// idle since the watch began.
#[derive(Default)]
struct Steady {
    ready: Option<Instant>,
    idle: Option<Instant>,
    moved: bool,
}

impl Steady {
    /// Is Claude at its prompt on this screen, and has it been for `STEADY`,
    /// or for `AGREED` with herdr saying idle all along?
    fn holds(&mut self, w: &Watch, text: &str) -> Result<bool> {
        let status = (w.status)()?;
        Ok(self.at(Instant::now(), ready(text), status.as_deref()))
    }

    /// The rule, read at `now`: does the screen show Claude's live prompt
    /// (`prompt`), and what does herdr say (`status`)?
    fn at(&mut self, now: Instant, prompt: bool, status: Option<&str>) -> bool {
        let idle = status == Some("idle");
        self.moved |= !idle;
        if !prompt || stopped(status) {
            self.ready = None;
            self.idle = None;
            return false;
        }
        if self.ready.is_none() {
            crate::timing::mark("guard.prompt");
        }
        let ready = *self.ready.get_or_insert(now);
        if idle && self.moved {
            if now - *self.idle.get_or_insert(now) >= AGREED {
                return true;
            }
        } else {
            self.idle = None;
        }
        now - ready >= STEADY
    }
}

/// Move the cursor of the dialog on the screen from `from` to option `to`,
/// and press Enter only once the screen, read by `cursor`, shows it there.
/// None once Enter went in; otherwise why it stopped.
fn choose(
    w: &Watch,
    from: usize,
    to: usize,
    cursor: impl Fn(&str) -> Option<usize>,
) -> Result<Option<Guard>> {
    if from != to {
        let key = if from < to { "down" } else { "up" };
        if !press(w, &vec![key; from.abs_diff(to)])? {
            return Ok(Some(Guard::Ended));
        }
    }
    let there = |s: &str| cursor(s) == Some(to);
    match watch(w, SETTLE, there)? {
        None => return Ok(Some(Guard::Ended)),
        Some(s) if !there(&s) => return Ok(Some(Guard::Left)),
        Some(_) => {}
    }
    if !press(w, &["enter"])? {
        return Ok(Some(Guard::Ended));
    }
    Ok(None)
}

/// Watch `t` for Claude's question for at most `wait`, and answer it with
/// the copy, confirming it when Claude asks to.
pub(crate) fn answer(w: &Watch, wait: Duration) -> Result<Guard> {
    // Only a question that appeared after the launch is answered.
    let fresh = w.before.as_deref().is_some_and(|b| seen(b) == Seen::Clear);
    let until = Instant::now() + wait;
    let mut steady = Steady::default();
    let mut tick = Tick::new();
    let text = loop {
        if !(w.here)()? {
            return Ok(Guard::Ended);
        }
        let text = screen(w.t)?;
        if matches!(seen(&text), Seen::Ask { .. }) {
            crate::timing::mark("guard.asked");
            break text;
        }
        if steady.holds(w, &text)? {
            crate::timing::mark("guard.steady");
            return Ok(Guard::NotAsked);
        }
        if Instant::now() >= until {
            break text;
        }
        tick.wait();
    };
    // A dialog half drawn reads as odd for a moment, so odd counts only at
    // the end of the watch.
    let (cursor, to) = match seen(&text) {
        Seen::Clear => return Ok(Guard::NotAsked),
        Seen::Ask { .. } if !fresh => return Ok(Guard::Left),
        Seen::Ask { cursor, to } => (cursor, to),
        // A confirmation with no question before it, or a layout cswap does
        // not know.
        Seen::Confirm { .. } | Seen::Odd => return Ok(Guard::Left),
    };
    // Enter only on the copy: never on Exit.
    if let Some(stop) = choose(w, cursor, COPY, |s| ask_cursor(s, &to))? {
        return Ok(stop);
    }
    crate::timing::mark("guard.copy_chosen");
    // Claude asks to confirm the copy, then waits at its prompt. The
    // question going away is not enough: Claude must be at its live prompt
    // for a steady moment, and herdr must not count it as blocked.
    let mut until = Instant::now() + GONE;
    let mut confirmed = false;
    let mut steady = Steady::default();
    let mut tick = Tick::new();
    loop {
        if !(w.here)()? {
            return Ok(Guard::Ended);
        }
        let text = screen(w.t)?;
        match seen(&text) {
            // Only the copy cswap chose, and only once.
            Seen::Confirm { cursor, to: named } if !confirmed && named == to => {
                crate::timing::mark("guard.confirm_seen");
                if let Some(stop) = choose(w, cursor, GO_ON, |s| confirm_cursor(s, &to))? {
                    return Ok(if stop == Guard::Ended {
                        stop
                    } else {
                        Guard::Waits
                    });
                }
                confirmed = true;
                crate::timing::mark("guard.continue_chosen");
                until = Instant::now() + GONE;
                steady = Steady::default();
            }
            _ if steady.holds(w, &text)? => {
                crate::timing::mark("guard.steady");
                return Ok(Guard::Copied);
            }
            _ => {}
        }
        if Instant::now() >= until {
            return Ok(Guard::Waits);
        }
        tick.wait();
    }
}

/// A launch after the watch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Guarded {
    pub(crate) started: bool,
    /// Claude copied the conversation to the account it now runs on.
    pub(crate) copied: bool,
    pub(crate) note: Option<String>,
}

/// After an agent was seen starting in `t` on a resumed conversation: answer
/// Claude's account question if it asks. Whether the agent counts as
/// started, and what a person should be told.
pub(crate) fn after_launch(w: &Watch, started: bool, resumed: bool, claude: bool) -> Guarded {
    guarded(w, started, resumed, claude, watch_for())
}

fn guarded(w: &Watch, started: bool, resumed: bool, claude: bool, wait: Duration) -> Guarded {
    let t = w.t;
    let as_is = Guarded {
        started,
        copied: false,
        note: None,
    };
    if !(started && resumed && claude) {
        return as_is;
    }
    let left = |note: String| Guarded {
        started: false,
        copied: false,
        note: Some(note),
    };
    match answer(w, wait) {
        Ok(Guard::NotAsked) => as_is,
        Ok(Guard::Copied) => Guarded {
            started: true,
            copied: true,
            note: None,
        },
        Ok(Guard::Left) => left(note(t)),
        Ok(Guard::Waits) => left(note_waits(t)),
        Ok(Guard::Ended) => left(format!(
            "Claude stopped running in {t} as it started; look at the terminal"
        )),
        Err(e) => left(format!(
            "cswap could not check {t} for Claude's account question ({e:#}); look at the terminal"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::Sandbox;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::Path;

    const TO: &str = "me@example.com";

    /// The question as Claude Code 2.1.341 draws it, with the cursor on `at`.
    fn dialog(at: usize) -> String {
        let opt = |i: usize, words: &str| {
            format!("│ {} {}. {words}", if i == at { "❯" } else { " " }, i + 1)
        };
        [
            "$ cswap claude --cswap=work --resume 32ef".to_string(),
            "╭──────────────────────────────────────────╮".to_string(),
            "│ This session belongs to another account".to_string(),
            format!("│ Started as another account, Logged in as {TO}"),
            "│".to_string(),
            opt(0, "Exit Claude Code"),
            opt(1, "Change login"),
            opt(2, &format!("Copy to {TO} and continue")),
            "╰──────────────────────────────────────────╯".to_string(),
            "  enter to confirm · esc to exit".to_string(),
            "".to_string(),
        ]
        .join("\n")
    }

    /// The confirmation Claude shows once the copy is chosen, as it was
    /// read from a live terminal, with the cursor on `at` (0 Continue, 1 Go
    /// Back) and the copy going to `to`.
    fn confirm(at: usize, to: &str) -> String {
        let opt = |i: usize, words: &str| format!("  {} {words}", if i == at { "❯" } else { " " });
        [
            "▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔".to_string(),
            "  Copy this session to ".to_string() + to + "?",
            "".to_string(),
            "  Continuing this conversation in a new account shares its history,".to_string(),
            "  including the files that Claude read, with that account.".to_string(),
            "".to_string(),
            opt(0, "Continue"),
            opt(1, "Go Back"),
            "".to_string(),
            "".to_string(),
            "  enter to confirm · esc to cancel".to_string(),
        ]
        .join("\n")
    }

    /// Claude's prompt as it shows once it is past its start.
    const PROMPT: &str = "● Copied to me@example.com. The original stays with the account that started it.\n\n────────────────────────────────────\n❯ \n────────────────────────────────────\n  ⏵⏵ auto mode on (shift+tab to cycle)";

    fn ask(cursor: usize) -> Seen {
        Seen::Ask {
            cursor,
            to: TO.into(),
        }
    }

    #[test]
    fn the_question_is_known_by_its_words_and_its_three_options() {
        assert_eq!(seen(&dialog(0)), ask(0));
        assert_eq!(seen(&dialog(2)), ask(2));
        // Drawn without a frame or numbers, as the lead copied it.
        let plain = "This session belongs to another account\nStarted as another account, Logged in as a@b.c\n❯ Exit Claude Code\n  Change login\n  Copy to a@b.c and continue\nenter to confirm · esc to exit";
        assert_eq!(
            seen(plain),
            Seen::Ask {
                cursor: 0,
                to: "a@b.c".into()
            }
        );
        assert_eq!(seen("❯ hello\n● Hi there"), Seen::Clear);
        assert_eq!(seen(""), Seen::Clear);
        assert!(ready(PROMPT));
        assert!(!ready(&dialog(0)));
        assert!(!ready("$ "));
        // Claude's prompt with a draft in it, after a no-break space.
        assert!(ready("───────────────\n❯\u{a0}wait until after the deploy\n───────────────\n  Opus 5.5 │ ✻ high"));
    }

    #[test]
    fn the_confirmation_is_known_by_its_title_and_its_two_options() {
        assert_eq!(
            seen(&confirm(1, TO)),
            Seen::Confirm {
                cursor: 1,
                to: TO.into()
            }
        );
        assert_eq!(
            seen(&confirm(0, TO)),
            Seen::Confirm {
                cursor: 0,
                to: TO.into()
            }
        );
        assert!(!ready(&confirm(0, TO)));
        // Below an earlier question on the screen, the confirmation counts.
        assert_eq!(
            seen(&format!("{}\n{}", dialog(2), confirm(1, TO))),
            Seen::Confirm {
                cursor: 1,
                to: TO.into()
            }
        );
        let c = confirm(1, TO);
        // Worded otherwise, or another option.
        assert_eq!(seen(&c.replace("Go Back", "Go back")), Seen::Odd);
        assert_eq!(seen(&c.replace("Continue\n", "Continue here\n")), Seen::Odd);
        assert_eq!(
            seen(&c.replace("  ❯ Go Back", "  ❯ Go Back\n    Cancel")),
            Seen::Odd
        );
        // A title with no account, or inside a sentence.
        assert_eq!(
            seen(&c.replace(&format!(" to {TO}?"), " to ?")),
            Seen::Clear
        );
        assert_eq!(
            seen(&c.replace("  Copy this session", "  It asks: Copy this session")),
            Seen::Clear
        );
        // No cursor, two, or something below the hint.
        assert_eq!(seen(&c.replace('❯', " ")), Seen::Odd);
        assert_eq!(seen(&c.replace("    Continue", "  ❯ Continue")), Seen::Odd);
        assert_eq!(seen(&format!("{c}\n  Opus 5.5 | high")), Seen::Odd);
    }

    #[test]
    fn a_conversation_that_quotes_the_question_is_not_the_question() {
        // The title inside a sentence is not a title.
        let inline = "● It stops at 'This session belongs to another account', with the hint 'enter to confirm'.";
        assert_eq!(seen(&format!("{inline}\n{PROMPT}")), Seen::Clear);
        // The whole dialog quoted, then Claude's prompt below it: it is
        // history, not a dialog to answer, but not a clear screen either:
        // Claude counts as at its prompt only with no dialog anywhere.
        let quoted = format!("{}\n{PROMPT}", dialog(2));
        assert_eq!(seen(&quoted), Seen::Clear);
        assert!(!ready(&quoted));
        assert!(!ready(&format!("{}\n{PROMPT}", confirm(0, TO))));
        // A stale dialog with a shell below it: not a dialog to answer.
        assert_eq!(seen(&format!("{}\n$ ", dialog(2))), Seen::Odd);
    }

    /// After a copy, Claude Code 2.1.345 names the conversation in the rule
    /// above its prompt, as read from a live terminal. That is its prompt.
    #[test]
    fn a_rule_with_the_conversations_title_still_frames_the_prompt() {
        let rule = "─".repeat(60);
        let screen = format!(
            "❯ Reply with just the word ok.\n\n● ok\n\n✻ Cooked for 1s · done 7:27 PM\n\n∷ Copied to {TO}. The original stays with the account that started it.\n\n\n{rule} Reply with just the word ok. (Branch) ─\n❯ \n{rule}──\n  Opus 5.5 │ ✻ high │ 38k/400k 9%\n  ⏵⏵ auto mode on (shift+tab to cycle) · ← 3 agents"
        );
        assert!(ready(&screen));
        assert_eq!(seen(&screen), Seen::Clear);
        // Words alone, or a rule cut short, are not a rule.
        assert!(!ready(&format!("Reply (Branch)\n❯ \n{rule}\n  Opus 5.5")));
        assert!(!ready(&format!("── Reply ─\n❯ \n{rule}\n  Opus 5.5")));
        // The question Claude 2.1.345 draws in place of the prompt box,
        // after that conversation: still the question.
        let question = format!(
            "❯ Reply with just the word ok.\n● ok\n{}\n  This session belongs to another account\n  Started as    another account\n  Logged in as  {TO}\n\n  ❯ Exit Claude Code\n    Change login\n    Copy to {TO} and continue\n\n  enter to confirm · esc to exit\n",
            "▔".repeat(60)
        );
        assert_eq!(seen(&question), ask(0));
    }

    #[test]
    fn only_the_live_prompt_at_the_bottom_counts() {
        assert!(ready(PROMPT));
        // An old box left above a shell, as a stopped Claude leaves it.
        assert!(!ready(&format!("{PROMPT}\n$ ")));
        assert!(!ready(&format!(
            "{PROMPT}\n$ cswap claude --cswap=work --resume 32ef"
        )));
        // An old box higher up, with Claude's start below it.
        assert!(!ready(&format!(
            "{PROMPT}\n$ cswap claude\n● Resuming the conversation…"
        )));
        // More below the box than Claude's status lines.
        let rule = "────────────────────";
        let many = format!("{rule}\n❯ \n{rule}\n{}", "  x\n".repeat(BELOW + 1));
        assert!(!ready(&many));
        // Claude's status, then its background agents, as a live screen shows them.
        let agents = format!(
            "✻ Waiting for 2 background agents to finish\n\n{rule}\n❯\u{a0}yes, land both\n{rule}\n  Opus 5.5 │ ✻ high │ 147k/400k 36%\n  ⏵⏵ auto mode on · 3 background tasks · ← 3 agents · ↓ to manage\n\n  ● main\n  ◯ general-purpose  Viewing migrate.ts captured test output\n  ◯ general-purpose  Rerunning release tests on restored tree   "
        );
        assert!(ready(&agents));
        assert!(ready(&format!(
            "{rule}\n❯ \n{rule}\n  a\n  b\n\n  c\n  d\n\n\n"
        )));
        // A draft of several lines in the box.
        assert!(ready(&format!(
            "{rule}\n❯ one\n  two\n  three\n  four\n{rule}\n  Opus 5.5"
        )));
        // A `❯` with no rule above it is not the box.
        assert!(!ready(&format!("❯ \n{rule}\n  Opus 5.5")));
    }

    #[test]
    fn anything_worded_otherwise_is_left_alone() {
        let d = dialog(0);
        let copy = format!("Copy to {TO} and continue");
        assert_eq!(seen(&d.replace(&copy, "Continue here")), Seen::Odd);
        assert_eq!(seen(&d.replace(&copy, "Copy to and continue")), Seen::Odd);
        // A fourth option, numbered or not.
        assert_eq!(seen(&d.replace("╰", "│   4. Move it\n╰")), Seen::Odd);
        assert_eq!(seen(&d.replace("╰", "│     Move it\n╰")), Seen::Odd);
        // The options in another order.
        let swapped = d
            .replace("Exit Claude Code", "TMP")
            .replace("Change login", "Exit Claude Code")
            .replace("TMP", "Change login");
        assert_eq!(seen(&swapped), Seen::Odd);
        // No hint yet: not all drawn.
        assert_eq!(seen(&d.replace("enter to confirm", "")), Seen::Odd);
        // No cursor, or two.
        assert_eq!(seen(&d.replace('❯', " ")), Seen::Odd);
        assert_eq!(seen(&d.replace("  2. Change", "❯ 2. Change")), Seen::Odd);
        // Something below the hint.
        assert_eq!(seen(&format!("{d}\n  Opus 5.5 | high")), Seen::Odd);
    }

    /// A fake hc whose screen is `screen-<state>.json`. Keys move the state
    /// as Claude would: Down and Up move the cursor; Enter on the copy shows
    /// the confirmation (`c1`, on Go Back) or, with `no-confirm`, Claude's
    /// prompt (with `exit-on-copy` Claude ends there); Enter on Continue
    /// shows the prompt, on Go Back the question again; Enter anywhere else
    /// exits. With `stuck`, arrows do nothing. Claude is in front while the
    /// file `here` exists; herdr counts it blocked on a dialog or while the
    /// file `blocked` exists. Every call is logged.
    fn fake_hc(dir: &Path, first: &str) {
        let screens: [(&str, String); 12] = [
            ("0", dialog(0)),
            ("1", dialog(1)),
            ("2", dialog(2)),
            ("c0", confirm(0, TO)),
            ("c1", confirm(1, TO)),
            ("clear", PROMPT.to_string()),
            (
                "booting",
                "$ cswap claude --cswap=work --resume 32ef\n".to_string(),
            ),
            ("exited", "$ ".to_string()),
            // An old prompt box above the launch line.
            (
                "stale",
                format!("{PROMPT}\n$ cswap claude --cswap=work --resume 32ef"),
            ),
            // The moment between the question and the confirmation, under
            // an old box.
            (
                "gap",
                format!("{PROMPT}\n$ cswap claude --cswap=work --resume 32ef\n"),
            ),
            // Claude's prompt for a moment between the two dialogs.
            ("flash", PROMPT.to_string()),
            ("c0x", confirm(0, "else@example.com")),
        ];
        for (state, text) in screens {
            let json = serde_json::json!({ "complete": true, "how": "screen", "text": text });
            fs::write(dir.join(format!("screen-{state}.json")), json.to_string()).unwrap();
        }
        fs::write(dir.join("state"), first).unwrap();
        fs::write(dir.join("here"), "").unwrap();
        let script = format!(
            r#"#!/bin/sh
d='{d}'
echo "$*" >> "$d/log"
case "$1" in
  read)
    s=$(cat "$d/state")
    cat "$d/screen-$s.json"
    if [ -e "$d/next-$s" ]; then cat "$d/next-$s" > "$d/state"; fi ;;
  keys)
    shift 2
    for k in "$@"; do
      s=$(cat "$d/state")
      go() {{ echo "$1" > "$d/state"; }}
      case "$k" in
        down) [ -e "$d/stuck" ] || case "$s" in 0) go 1 ;; 1) go 2 ;; c0) go c1 ;; esac ;;
        up) [ -e "$d/stuck" ] || case "$s" in 1) go 0 ;; 2) go 1 ;; c1) if [ -e "$d/swap-account" ]; then go c0x; else go c0; fi ;; esac ;;
        enter)
          case "$s" in
            2)
              if [ -e "$d/exit-on-copy" ]; then go exited; rm -f "$d/here"
              elif [ -e "$d/no-confirm" ]; then go clear
              elif [ -e "$d/after-copy" ]; then go "$(cat "$d/after-copy")"
              else go c1; fi ;;
            c0) go clear ;;
            c1) go 2 ;;
            *) go exited; rm -f "$d/here" ;;
          esac ;;
      esac
    done ;;
  *) exit 2 ;;
esac
"#,
            d = dir.display()
        );
        let hc = dir.join("hc");
        fs::write(&hc, script).unwrap();
        fs::set_permissions(&hc, fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_HC", &hc);
    }

    fn keys(dir: &Path) -> Vec<String> {
        fs::read_to_string(dir.join("log"))
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("keys"))
            .map(String::from)
            .collect()
    }

    fn state(dir: &Path) -> String {
        fs::read_to_string(dir.join("state"))
            .unwrap()
            .trim()
            .to_string()
    }

    const SHORT: Duration = Duration::from_millis(300);
    const BEFORE: &str = "$ ";

    /// Is Claude in front, and herdr's status, as the fake says: blocked
    /// while a dialog shows, idle at the prompt only with an `idle` file.
    #[allow(clippy::type_complexity)]
    fn checks(
        dir: &Path,
    ) -> (
        impl Fn() -> Result<bool>,
        impl Fn() -> Result<Option<String>>,
    ) {
        let d = dir.to_path_buf();
        let here = move || Ok(d.join("here").exists());
        let d = dir.to_path_buf();
        let status = move || {
            let s = fs::read_to_string(d.join("state"))?;
            let blocked = d.join("blocked").exists()
                || !matches!(
                    s.trim(),
                    "clear" | "booting" | "exited" | "stale" | "gap" | "flash"
                );
            Ok(if blocked {
                Some("blocked".to_string())
            } else if d.join("idle").exists() {
                Some("idle".to_string())
            } else {
                None
            })
        };
        (here, status)
    }

    /// Answer on a fresh fake screen starting at `first`.
    fn run(dir: &Path, first: &str, before: Option<&str>) -> Guard {
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, first);
        let (here, blocked) = checks(dir);
        let w = Watch {
            t: "t5",
            before: before.map(String::from),
            here: &here,
            status: &blocked,
        };
        answer(&w, SHORT).unwrap()
    }

    #[test]
    fn cswap_chooses_the_copy_then_continue_and_presses_enter_only_there() {
        let sb = Sandbox::new();
        let dir = sb.root();
        assert_eq!(run(dir, "0", Some(BEFORE)), Guard::Copied);
        assert_eq!(
            keys(dir),
            [
                "keys t5 down down",
                "keys t5 enter",
                "keys t5 up",
                "keys t5 enter"
            ]
        );
        assert_eq!(state(dir), "clear");
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 enter", "keys t5 up", "keys t5 enter"]);
        assert_eq!(run(dir, "1", Some(BEFORE)), Guard::Copied);
        assert_eq!(
            keys(dir),
            [
                "keys t5 down",
                "keys t5 enter",
                "keys t5 up",
                "keys t5 enter"
            ]
        );
        // A Claude that asks no confirmation goes straight to its prompt.
        fs::write(dir.join("no-confirm"), "").unwrap();
        assert_eq!(run(dir, "0", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 down down", "keys t5 enter"]);
    }

    #[test]
    fn when_the_cursor_does_not_reach_the_choice_enter_is_never_pressed() {
        let sb = Sandbox::new();
        let dir = sb.root();
        fs::write(dir.join("stuck"), "").unwrap();
        assert_eq!(run(dir, "0", Some(BEFORE)), Guard::Left);
        assert_eq!(keys(dir), ["keys t5 down down"]);
        assert_eq!(state(dir), "0");
        // On the confirmation: Up does not move off Go Back, so no Enter.
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Waits);
        assert_eq!(keys(dir), ["keys t5 enter", "keys t5 up"]);
        assert_eq!(state(dir), "c1");
    }

    #[test]
    fn the_question_going_away_is_not_a_copy() {
        let sb = Sandbox::new();
        let dir = sb.root();
        // Something cswap does not know follows the copy: nothing more is pressed.
        let odd = confirm(1, TO).replace("Go Back", "Go back");
        let json = serde_json::json!({ "complete": true, "how": "screen", "text": odd });
        for after in ["odd", "booting"] {
            fs::write(dir.join("after-copy"), after).unwrap();
            let _ = fs::remove_file(dir.join("log"));
            fake_hc(dir, "2");
            fs::write(dir.join("screen-odd.json"), json.to_string()).unwrap();
            let (here, blocked) = checks(dir);
            let w = Watch {
                t: "t5",
                before: Some(BEFORE.into()),
                here: &here,
                status: &blocked,
            };
            assert_eq!(answer(&w, SHORT).unwrap(), Guard::Waits, "{after}");
            assert_eq!(keys(dir), ["keys t5 enter"], "{after}");
        }
        fs::remove_file(dir.join("after-copy")).unwrap();
        // A confirmation for another account than the copy named: hands off.
        fake_hc(dir, "2");
        let other = serde_json::json!({ "complete": true, "how": "screen", "text": confirm(1, "else@example.com") });
        fs::write(dir.join("screen-c1.json"), other.to_string()).unwrap();
        let _ = fs::remove_file(dir.join("log"));
        let (here, blocked) = checks(dir);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
            status: &blocked,
        };
        assert_eq!(answer(&w, SHORT).unwrap(), Guard::Waits);
        assert_eq!(keys(dir), ["keys t5 enter"]);
        // Claude at its prompt, but herdr still counts it blocked: not done.
        assert_eq!(
            {
                fake_hc(dir, "2");
                fs::write(dir.join("blocked"), "").unwrap();
                let _ = fs::remove_file(dir.join("log"));
                answer(&w, SHORT).unwrap()
            },
            Guard::Waits
        );
        assert_eq!(keys(dir), ["keys t5 enter", "keys t5 up", "keys t5 enter"]);
        assert_eq!(state(dir), "clear");
        fake_hc(dir, "2");
        let g = guarded(&w, true, true, true, SHORT);
        assert!(!g.started && !g.copied);
        assert_eq!(
            g.note.as_deref(),
            Some("cswap chose to copy the conversation, but Claude still waits for an answer in t5; answer it there")
        );
    }

    #[test]
    fn an_old_prompt_box_never_passes_for_claude_at_its_prompt() {
        let sb = Sandbox::new();
        let dir = sb.root();
        // The launch line under an old box, then the question: answered, not
        // taken for "not asked".
        fs::write(dir.join("next-stale"), "0").unwrap();
        assert_eq!(run(dir, "stale", Some(BEFORE)), Guard::Copied);
        assert_eq!(
            keys(dir),
            [
                "keys t5 down down",
                "keys t5 enter",
                "keys t5 up",
                "keys t5 enter"
            ]
        );
        fs::remove_file(dir.join("next-stale")).unwrap();
        // Between the question and the confirmation, an old box higher up
        // or Claude's prompt for a moment: the confirmation still gets its
        // answer, and only then is it a copy.
        for between in ["gap", "flash"] {
            fs::write(dir.join("after-copy"), between).unwrap();
            fs::write(dir.join(format!("next-{between}")), "c1").unwrap();
            assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Copied, "{between}");
            assert_eq!(
                keys(dir),
                ["keys t5 enter", "keys t5 up", "keys t5 enter"],
                "{between}"
            );
            assert_eq!(state(dir), "clear", "{between}");
            fs::remove_file(dir.join(format!("next-{between}"))).unwrap();
        }
        fs::remove_file(dir.join("after-copy")).unwrap();
    }

    #[test]
    fn enter_on_the_confirmation_needs_it_to_still_name_the_copys_account() {
        let sb = Sandbox::new();
        let dir = sb.root();
        fs::write(dir.join("swap-account"), "").unwrap();
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Waits);
        assert_eq!(keys(dir), ["keys t5 enter", "keys t5 up"]);
        assert_eq!(state(dir), "c0x");
    }

    #[test]
    fn a_dialog_already_on_the_screen_before_the_launch_is_never_answered() {
        let sb = Sandbox::new();
        let dir = sb.root();
        assert_eq!(run(dir, "2", Some(&dialog(2))), Guard::Left);
        assert!(keys(dir).is_empty());
        // A screen that could not be read before the launch: hands off too.
        assert_eq!(run(dir, "2", None), Guard::Left);
        assert!(keys(dir).is_empty());
        // A confirmation with no question before it: hands off.
        assert_eq!(run(dir, "c1", Some(BEFORE)), Guard::Left);
        assert!(keys(dir).is_empty());
    }

    #[test]
    fn no_key_goes_in_unless_claude_is_in_front() {
        let sb = Sandbox::new();
        let dir = sb.root();
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, "0");
        let no = || Ok(false);
        let none = || Ok(None);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &no,
            status: &none,
        };
        assert_eq!(answer(&w, SHORT).unwrap(), Guard::Ended);
        assert!(keys(dir).is_empty());
    }

    #[test]
    fn a_copy_counts_only_if_claude_is_still_running_after_it() {
        let sb = Sandbox::new();
        let dir = sb.root();
        fs::write(dir.join("exit-on-copy"), "").unwrap();
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Ended);
        assert_eq!(keys(dir), ["keys t5 enter"]);
        fake_hc(dir, "2");
        let (here, blocked) = checks(dir);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
            status: &blocked,
        };
        let g = guarded(&w, true, true, true, SHORT);
        assert!(!g.started && !g.copied);
        assert_eq!(
            g.note.as_deref(),
            Some("Claude stopped running in t5 as it started; look at the terminal")
        );
    }

    #[test]
    fn a_normal_resume_ends_the_watch_at_claudes_prompt() {
        let sb = Sandbox::new();
        let dir = sb.root();
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, "clear");
        let (here, blocked) = checks(dir);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
            status: &blocked,
        };
        let begun = Instant::now();
        assert_eq!(answer(&w, Duration::from_secs(5)).unwrap(), Guard::NotAsked);
        assert!(
            begun.elapsed() < Duration::from_secs(1),
            "{:?}",
            begun.elapsed()
        );
        // Still booting: the whole watch, then not asked.
        fake_hc(dir, "booting");
        assert_eq!(answer(&w, SHORT).unwrap(), Guard::NotAsked);
        assert!(keys(dir).is_empty());
    }

    /// The steady moment, read at given times: short only while herdr says
    /// idle, after its status changed since the watch began; a second
    /// otherwise. A dialog or herdr saying blocked starts it again.
    #[test]
    fn the_prompt_counts_sooner_only_when_herdr_says_idle_after_a_change() {
        let t0 = Instant::now();
        let ms = |n: u64| t0 + Duration::from_millis(n);
        let tick = Duration::from_millis(10);
        // When does a run of reads with this status say Claude is there?
        let first_yes = |s: &mut Steady, from: u64, prompt: bool, status: Option<&str>| {
            (from..from + 3000)
                .step_by(10)
                .find(|&n| s.at(ms(n), prompt, status))
        };
        let agreed = AGREED.as_millis() as u64;
        let steady = STEADY.as_millis() as u64;
        // herdr says idle from the first read: it may be the Claude before.
        let mut s = Steady::default();
        assert_eq!(first_yes(&mut s, 0, true, Some("idle")), Some(steady));
        // herdr says nothing at first, then idle: the short moment.
        let mut s = Steady::default();
        assert!(!s.at(ms(0), true, None));
        assert_eq!(first_yes(&mut s, 50, true, Some("idle")), Some(50 + agreed));
        // herdr says nothing all along: the whole second.
        let mut s = Steady::default();
        assert_eq!(first_yes(&mut s, 0, true, None), Some(steady));
        // Blocked, then idle at the prompt: short, counted from the idle.
        let mut s = Steady::default();
        assert!(!s.at(ms(0), true, Some("blocked")));
        assert_eq!(
            first_yes(&mut s, 100, true, Some("idle")),
            Some(100 + agreed)
        );
        // A dialog on the screen stops the count; it starts again after.
        let mut s = Steady::default();
        assert!(!s.at(ms(0), true, None));
        assert!(!s.at(ms(agreed - 10), true, Some("idle")));
        assert!(!s.at(ms(agreed), false, Some("idle")));
        assert_eq!(
            first_yes(&mut s, 400, true, Some("idle")),
            Some(400 + agreed)
        );
        // An error at the prompt never counts.
        let mut s = Steady::default();
        assert_eq!(first_yes(&mut s, 0, true, Some("error")), None);
        assert!(tick < AGREED && AGREED < STEADY);
    }

    /// The watch still ends with herdr idle all along, after the full moment.
    #[test]
    fn a_resume_with_herdr_idle_all_along_still_ends_at_the_prompt() {
        let sb = Sandbox::new();
        let dir = sb.root();
        fs::write(dir.join("idle"), "").unwrap();
        assert_eq!(run(dir, "clear", Some(BEFORE)), Guard::NotAsked);
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 enter", "keys t5 up", "keys t5 enter"]);
    }

    #[test]
    fn an_odd_dialog_or_an_unreadable_screen_presses_nothing_and_says_so() {
        let sb = Sandbox::new();
        let dir = sb.root();
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, "0");
        let odd = dialog(0).replace("Change login", "Log in again");
        let json = serde_json::json!({ "complete": true, "how": "screen", "text": odd });
        fs::write(dir.join("screen-odd.json"), json.to_string()).unwrap();
        fs::write(dir.join("state"), "odd").unwrap();
        let (here, blocked) = checks(dir);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
            status: &blocked,
        };
        let g = guarded(&w, true, true, true, SHORT);
        assert_eq!(
            g,
            Guarded {
                started: false,
                copied: false,
                note: Some(
                    "Claude asks which account keeps the conversation; answer it in t5".into()
                ),
            }
        );
        // A screen with no text is an error, not a clear screen.
        fs::write(dir.join("screen-odd.json"), "{\"complete\":true}").unwrap();
        let g = guarded(&w, true, true, true, SHORT);
        assert!(!g.started);
        assert!(g.note.unwrap().contains("could not check t5"));
        // Only a resumed Claude conversation is watched.
        assert!(guarded(&w, true, false, true, SHORT).started);
        assert!(guarded(&w, true, true, false, SHORT).started);
        assert!(!guarded(&w, false, true, true, SHORT).started);
        assert!(keys(dir).is_empty());
    }
}
