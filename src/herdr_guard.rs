//! Claude Code's account guard. Since 2.1.341, resuming a conversation that
//! another account started stops at a dialog:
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
//! runs on, and the original stays with the account that started it.
//!
//! cswap presses a key only when it is sure:
//! - the dialog is exactly as cswap knows it: the title is a whole line, the
//!   three options come in order with one cursor, and nothing but blank lines
//!   or the frame sits below the hint;
//! - it appeared after the launch: a screen that showed it before is never
//!   answered;
//! - Claude, on the account it was launched on, is in front of the terminal
//!   right before each key;
//! - Enter goes only once the screen shows the cursor on the copy.
//!
//! A copy counts only when the dialog has gone and Claude is still running.
//! Anything else is left to a person, and the launch says so.

use crate::herdr::hc;
use anyhow::{Context, Result};
use std::time::{Duration, Instant};

const TITLE: &str = "this session belongs to another account";
const HINT: &str = "enter to confirm";
const EXIT: &str = "Exit Claude Code";
const LOGIN: &str = "Change login";
const COPY_FROM: &str = "Copy to ";
const COPY_TILL: &str = " and continue";
/// The copy's place among the options.
const COPY: usize = 2;
/// The most lines the dialog spans from its title to its hint.
const SPAN: usize = 12;

/// How long a launch is watched for the dialog. Claude asks while it loads
/// the conversation, before its prompt shows; the watch ends as soon as the
/// prompt does. `CSWAP_GUARD_WATCH_MS` changes it for tests.
pub(crate) const WATCH: Duration = Duration::from_secs(6);
/// How long the screen may take to show a key's effect.
const SETTLE: Duration = Duration::from_secs(3);
/// How long Claude may take to copy the conversation and go on.
const GONE: Duration = Duration::from_secs(8);
const POLL: Duration = Duration::from_millis(150);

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

/// A blank line, or only the frame: box-drawing characters.
fn is_frame(line: &str) -> bool {
    line.chars()
        .all(|c| c.is_whitespace() || ('\u{2500}'..='\u{257F}').contains(&c) || c == '|')
}

/// A horizontal rule, as Claude draws above and below its prompt.
fn is_rule(line: &str) -> bool {
    let t = line.trim();
    t.chars().count() >= 10 && t.chars().all(|c| c == '─' || c == '━')
}

fn is_title(line: &str) -> bool {
    bare(line).eq_ignore_ascii_case(TITLE)
}

fn is_hint(line: &str) -> bool {
    bare(line).to_lowercase().starts_with(HINT)
}

/// One line of the dialog: whether the cursor is on it, whether it is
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

/// Which of the dialog's options `words` are, if any.
fn option_of(words: &str) -> Option<usize> {
    if words == EXIT {
        Some(0)
    } else if words == LOGIN {
        Some(1)
    } else if words
        .strip_prefix(COPY_FROM)
        .and_then(|w| w.strip_suffix(COPY_TILL))
        .is_some_and(|account| !account.trim().is_empty())
    {
        Some(COPY)
    } else {
        None
    }
}

/// Where Claude's own prompt is: a `❯` line between two rules (its input
/// box), the last one on the screen.
fn prompt_at(lines: &[&str]) -> Option<usize> {
    (1..lines.len()).rev().find(|&i| {
        lines[i].trim_start().starts_with('❯')
            && is_rule(lines[i - 1])
            && lines[i + 1..].iter().take(3).any(|l| is_rule(l))
    })
}

/// What the screen shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Seen {
    /// No dialog.
    Clear,
    /// The dialog as cswap knows it, with the cursor on option `cursor`
    /// (0 Exit, 1 Change login, 2 the copy).
    Dialog { cursor: usize },
    /// Something like it, worded or laid out otherwise: hands off.
    Odd,
}

/// Read a screen for the dialog.
pub(crate) fn seen(screen: &str) -> Seen {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(at) = lines.iter().rposition(|l| is_title(l)) else {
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
    for l in &rest[..hint] {
        if is_frame(l) {
            continue;
        }
        let (on, numbered, words) = line_of(l);
        if words.is_empty() {
            continue;
        }
        match option_of(words) {
            Some(i) => {
                if on {
                    cursor.push(options.len());
                }
                options.push(i);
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
    match (options.as_slice(), cursor.as_slice()) {
        ([0, 1, COPY], [c]) => Seen::Dialog { cursor: *c },
        _ => Seen::Odd,
    }
}

/// Claude's prompt shows and no dialog is open: Claude is past its start.
pub(crate) fn ready(screen: &str) -> bool {
    let lines: Vec<&str> = screen.lines().collect();
    prompt_at(&lines).is_some() && seen(screen) == Seen::Clear
}

/// What came of watching a launch for the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Guard {
    /// Claude did not ask.
    NotAsked,
    /// Claude asked, cswap chose the copy, and Claude went on.
    Copied,
    /// Claude asks in a way cswap does not know, the dialog was there before
    /// the launch, or the choice did not take: a person answers.
    Left,
    /// Claude is no longer in front of the terminal.
    Ended,
}

/// What a person is told when cswap leaves the dialog to them.
pub(crate) fn note(t: &str) -> String {
    format!("Claude asks which account keeps the conversation; answer it in {t}")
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
    loop {
        if !(w.here)()? {
            return Ok(None);
        }
        let text = screen(w.t)?;
        if done(&text) || Instant::now() >= until {
            return Ok(Some(text));
        }
        std::thread::sleep(POLL);
    }
}

/// Watch `t` for the dialog for at most `wait`, and answer it with the copy.
pub(crate) fn answer(w: &Watch, wait: Duration) -> Result<Guard> {
    // Only a dialog that appeared after the launch is answered.
    let fresh = w.before.as_deref().is_some_and(|b| seen(b) == Seen::Clear);
    let Some(text) = watch(w, wait, |s| {
        ready(s) || matches!(seen(s), Seen::Dialog { .. })
    })?
    else {
        return Ok(Guard::Ended);
    };
    // A dialog half drawn reads as odd for a moment, so odd counts only at
    // the end of the watch.
    let cursor = match seen(&text) {
        Seen::Clear => return Ok(Guard::NotAsked),
        Seen::Odd => return Ok(Guard::Left),
        Seen::Dialog { .. } if !fresh => return Ok(Guard::Left),
        Seen::Dialog { cursor } => cursor,
    };
    if cursor < COPY {
        let downs = vec!["down"; COPY - cursor];
        if !press(w, &downs)? {
            return Ok(Guard::Ended);
        }
    }
    // Enter only once the screen shows the cursor on the copy: never on Exit.
    let on_copy = |s: &str| seen(s) == Seen::Dialog { cursor: COPY };
    match watch(w, SETTLE, on_copy)? {
        None => return Ok(Guard::Ended),
        Some(s) if !on_copy(&s) => return Ok(Guard::Left),
        Some(_) => {}
    }
    if !press(w, &["enter"])? {
        return Ok(Guard::Ended);
    }
    // The dialog goes once Claude has copied the conversation, and Claude
    // must still be running then.
    match watch(w, GONE, |s| seen(s) == Seen::Clear)? {
        None => Ok(Guard::Ended),
        Some(s) if seen(&s) != Seen::Clear => Ok(Guard::Left),
        Some(_) if !(w.here)()? => Ok(Guard::Ended),
        Some(_) => Ok(Guard::Copied),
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

    /// The dialog as Claude Code 2.1.341 draws it, with the cursor on `at`.
    fn dialog(at: usize) -> String {
        let opt = |i: usize, words: &str| {
            format!("│ {} {}. {words}", if i == at { "❯" } else { " " }, i + 1)
        };
        [
            "$ cswap claude --cswap=work --resume 32ef".to_string(),
            "╭──────────────────────────────────────────╮".to_string(),
            "│ This session belongs to another account".to_string(),
            "│ Started as another account, Logged in as me@example.com".to_string(),
            "│".to_string(),
            opt(0, "Exit Claude Code"),
            opt(1, "Change login"),
            opt(2, "Copy to me@example.com and continue"),
            "╰──────────────────────────────────────────╯".to_string(),
            "  enter to confirm · esc to exit".to_string(),
            "".to_string(),
        ]
        .join("\n")
    }

    /// Claude's prompt as it shows once it is past its start.
    const PROMPT: &str = "● Copied to me@example.com. The original stays with the account that started it.\n\n────────────────────────────────────\n❯ \n────────────────────────────────────\n  ⏵⏵ auto mode on (shift+tab to cycle)";

    #[test]
    fn the_dialog_is_known_by_its_words_and_its_three_options() {
        assert_eq!(seen(&dialog(0)), Seen::Dialog { cursor: 0 });
        assert_eq!(seen(&dialog(2)), Seen::Dialog { cursor: 2 });
        // Drawn without a frame or numbers, as the lead copied it.
        let plain = "This session belongs to another account\nStarted as another account, Logged in as a@b.c\n❯ Exit Claude Code\n  Change login\n  Copy to a@b.c and continue\nenter to confirm · esc to exit";
        assert_eq!(seen(plain), Seen::Dialog { cursor: 0 });
        assert_eq!(seen("❯ hello\n● Hi there"), Seen::Clear);
        assert_eq!(seen(""), Seen::Clear);
        assert!(ready(PROMPT));
        assert!(!ready(&dialog(0)));
        assert!(!ready("$ "));
    }

    #[test]
    fn a_conversation_that_quotes_the_dialog_is_not_the_dialog() {
        // The title inside a sentence is not a title.
        let inline = "● It stops at 'This session belongs to another account', with the hint 'enter to confirm'.";
        assert_eq!(seen(&format!("{inline}\n{PROMPT}")), Seen::Clear);
        // The whole dialog quoted, then Claude's prompt below it: it is history.
        let quoted = format!("{}\n{PROMPT}", dialog(2));
        assert_eq!(seen(&quoted), Seen::Clear);
        assert!(ready(&quoted));
        // A stale dialog with a shell below it: not a dialog to answer.
        assert_eq!(seen(&format!("{}\n$ ", dialog(2))), Seen::Odd);
    }

    #[test]
    fn anything_worded_otherwise_is_left_alone() {
        let d = dialog(0);
        let copy = "Copy to me@example.com and continue";
        assert_eq!(seen(&d.replace(copy, "Continue here")), Seen::Odd);
        assert_eq!(seen(&d.replace(copy, "Copy to and continue")), Seen::Odd);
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

    /// A fake hc whose screen is `screen-<state>.json`. `down` and `enter`
    /// move the state as Claude would: Enter on the copy clears the dialog
    /// (and with `exit-on-copy` Claude ends there), on anything else Claude
    /// exits. With `stuck`, arrows do nothing. Claude is in front while the
    /// file `here` exists. Every call is logged.
    fn fake_hc(dir: &Path, first: &str) {
        let screens: [(&str, String); 6] = [
            ("0", dialog(0)),
            ("1", dialog(1)),
            ("2", dialog(2)),
            ("clear", PROMPT.to_string()),
            (
                "booting",
                "$ cswap claude --cswap=work --resume 32ef\n".to_string(),
            ),
            ("exited", "$ ".to_string()),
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
  read) cat "$d/screen-$(cat "$d/state").json" ;;
  keys)
    shift 2
    for k in "$@"; do
      s=$(cat "$d/state")
      case "$k" in
        down) [ -e "$d/stuck" ] || case "$s" in 0) echo 1 > "$d/state" ;; 1) echo 2 > "$d/state" ;; esac ;;
        enter)
          if [ "$s" = 2 ]; then
            if [ -e "$d/exit-on-copy" ]; then echo exited > "$d/state"; rm -f "$d/here"; else echo clear > "$d/state"; fi
          else echo exited > "$d/state"; rm -f "$d/here"; fi ;;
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

    /// Answer on a fresh fake screen starting at `first`.
    fn run(dir: &Path, first: &str, before: Option<&str>) -> Guard {
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, first);
        let here_file = dir.join("here");
        let here = move || Ok(here_file.exists());
        let w = Watch {
            t: "t5",
            before: before.map(String::from),
            here: &here,
        };
        answer(&w, SHORT).unwrap()
    }

    #[test]
    fn cswap_moves_to_the_copy_and_presses_enter_only_there() {
        let sb = Sandbox::new();
        let dir = sb.root();
        assert_eq!(run(dir, "0", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 down down", "keys t5 enter"]);
        assert_eq!(state(dir), "clear");
        assert_eq!(run(dir, "2", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 enter"]);
        assert_eq!(run(dir, "1", Some(BEFORE)), Guard::Copied);
        assert_eq!(keys(dir), ["keys t5 down", "keys t5 enter"]);
    }

    #[test]
    fn when_the_cursor_does_not_reach_the_copy_enter_is_never_pressed() {
        let sb = Sandbox::new();
        let dir = sb.root();
        fs::write(dir.join("stuck"), "").unwrap();
        assert_eq!(run(dir, "0", Some(BEFORE)), Guard::Left);
        assert_eq!(keys(dir), ["keys t5 down down"]);
        assert_eq!(state(dir), "0");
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
    }

    #[test]
    fn no_key_goes_in_unless_claude_is_in_front() {
        let sb = Sandbox::new();
        let dir = sb.root();
        let _ = fs::remove_file(dir.join("log"));
        fake_hc(dir, "0");
        let no = || Ok(false);
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &no,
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
        let here_file = dir.join("here");
        let here = move || Ok(here_file.exists());
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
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
        let here_file = dir.join("here");
        let here = move || Ok(here_file.exists());
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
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
        let here_file = dir.join("here");
        let here = move || Ok(here_file.exists());
        let w = Watch {
            t: "t5",
            before: Some(BEFORE.into()),
            here: &here,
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
