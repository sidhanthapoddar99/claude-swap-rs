//! A plain terminal (a shell, leaf, htop, a dev server) is a row in the
//! cswap layout like an agent, and so it is saved, closed and reopened like
//! one. What it has instead of a conversation is a folder and, at most, a
//! command, and what a restore does with it is its policy:
//!
//! - `shell`: a shell in its old folder, with its name, space and pin. The
//!   default.
//! - `command`: the same, with its command run again. The default for a few
//!   read-only viewers (`safe_viewer`), and otherwise only when someone
//!   turns on "Re-run its command": a command can have side effects (a dev
//!   server binding its port twice, a migration, a push), so none is run
//!   again without consent.
//! - `none`: not restored.
//!
//! A command line can hold a secret, so it is written down only for a
//! terminal whose policy is `command`, without `env`'s settings, and not at
//! all when anything in it may be a secret (`secret::clean_argv`): then the
//! terminal comes back as a shell, and its row says why (`Plain::refused`).
//!
//! The save keeps these rows in their own array (`Snapshot::plain`): an
//! older cswap reads the file and leaves them out.

use std::collections::HashSet;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cli::Ctx;
use crate::folders::Now;
use crate::herdr::{self, hc, Kind, Terminal};
use crate::herdr_saved::{quoted, Did};
use crate::herdr_sleep;

pub(crate) mod restore;
mod secret;
pub(crate) use secret::clean_argv;

/// The label that says what a restore does with a terminal, when someone
/// chose (`cswap.restore` in mods/cswap-agents/decide.js).
pub const POLICY_LABEL: &str = "cswap.restore";

/// What a restore does with a plain terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Policy {
    /// A shell in its old folder.
    Shell,
    /// Its command, run again in its old folder.
    Command,
    /// Not restored.
    None,
}

impl Policy {
    pub(crate) fn parse(word: &str) -> Option<Self> {
        match word.trim() {
            "shell" => Some(Self::Shell),
            "command" => Some(Self::Command),
            "none" => Some(Self::None),
            _ => None,
        }
    }

    /// The word in the label and the save.
    pub(crate) fn word(self) -> &'static str {
        match self {
            Self::Shell => "shell",
            Self::Command => "command",
            Self::None => "none",
        }
    }
}

/// The program's name, without its folder.
fn stem(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// A read-only viewer, safe to run again by itself: it shows something and
/// changes nothing.
pub(crate) fn safe_viewer(argv: &[String]) -> bool {
    let Some(first) = argv.first() else {
        return false;
    };
    let rest = &argv[1..];
    match stem(first) {
        // Not watch: it runs any command it is given, again and again.
        "leaf" | "htop" | "btop" | "less" => true,
        "tail" => rest
            .iter()
            .any(|w| w == "-f" || w == "-F" || w == "--follow" || w.starts_with("--follow=")),
        "fastgate" => rest.first().is_some_and(|w| w == "tui"),
        _ => false,
    }
}

/// The command a terminal runs, and whether it runs inside a shell: the
/// program in front when that is not a shell, else the terminal's own when
/// that is not one. Empty for a shell at its prompt.
pub(crate) fn command_of(term: &Terminal) -> (Vec<String>, bool) {
    if !term.front_shell && !term.front_argv.is_empty() {
        return (term.front_argv.clone(), term.shell);
    }
    if !term.shell && !term.argv.is_empty() {
        return (term.argv.clone(), false);
    }
    (Vec::new(), term.shell)
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn yes() -> bool {
    true
}

/// One plain terminal as it ran: enough to start it again where it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plain {
    pub terminal: String,
    /// Its herdr name, for `--name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The name the list shows (`cswap.name`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The program in front, by name, for a row that shows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    /// Its command, only when its policy is `command` and `clean_argv` let
    /// it through.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    /// Why its command was not written down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<String>,
    pub policy: Policy,
    /// Did someone choose the policy (`POLICY_LABEL`)?
    #[serde(default, skip_serializing_if = "is_false")]
    pub chosen: bool,
    /// Did the command run inside a shell, typed at its prompt?
    #[serde(default, skip_serializing_if = "is_false")]
    pub in_shell: bool,
    #[serde(default)]
    pub keep: bool,
    #[serde(default)]
    pub outlive: bool,
    #[serde(default = "yes")]
    pub notify: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub pinned: bool,
    /// The herdr space it was last shown in, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// "space / tab", from herdr's `where` label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// When herdr made it, in ms since 1970.
    #[serde(default)]
    pub created_ms: i64,
    /// Since when it waits for a restore: it ended with a stop of herdr,
    /// or herdr brought it back as a shell and its command is still to be
    /// typed (`restore`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_since: Option<i64>,
    /// When a restore last dealt with it, in seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tried_at: Option<i64>,
}

impl Plain {
    /// One terminal for all time: herdr gives an address again only to a
    /// terminal made at another time.
    pub fn key(&self) -> String {
        format!("term:{}:{}", self.terminal, self.created_ms)
    }

    /// A job another terminal ran in the background, that nobody saw: no
    /// herdr space of its own, not kept, not pinned and no choice made for
    /// it. Its `place` says nothing: herdr gives a hidden terminal its
    /// parent's `where` label.
    pub(crate) fn background(&self) -> bool {
        self.parent.is_some() && self.space.is_none() && !self.keep && !self.pinned && !self.chosen
    }

    /// What reopening it runs: its command when that is to be run again.
    pub(crate) fn rerun(&self) -> Option<&[String]> {
        (self.policy == Policy::Command && !self.argv.is_empty()).then_some(self.argv.as_slice())
    }
}

/// The row a save writes for this plain terminal, or none when nobody ever
/// saw it (never shown, not kept), such as a job an agent ran in the
/// background. One that herdr removes when it exits (`--rm`) counts too: a
/// to-do view in a pane is started so.
pub(crate) fn row_of(term: &Terminal) -> Option<Plain> {
    if !term.live || term.utility || !herdr::here(&term.address) {
        return None;
    }
    if term.where_label.is_none() && term.space.is_none() && !term.keep {
        return None;
    }
    let (command, in_shell) = command_of(term);
    let chosen = term.policy_label.as_deref().and_then(Policy::parse);
    let policy = chosen.unwrap_or(if safe_viewer(&command) {
        Policy::Command
    } else {
        Policy::Shell
    });
    let (argv, refused) = match policy {
        Policy::Command if !command.is_empty() => match clean_argv(&command) {
            Ok(words) => (words, None),
            Err(why) => (Vec::new(), Some(why)),
        },
        _ => (Vec::new(), None),
    };
    let program = command
        .first()
        .or(term.argv.first())
        .map(|w| stem(w).to_string());
    let row = Plain {
        terminal: term.address.clone(),
        name: term.name.clone(),
        label: term.name_label.clone().filter(|n| !n.is_empty()),
        program,
        cwd: term.front_cwd.clone().or_else(|| term.cwd.clone()),
        argv,
        refused,
        policy,
        chosen: chosen.is_some(),
        in_shell,
        keep: term.keep,
        outlive: term.outlive,
        notify: term.notify,
        parent: term.parent.clone(),
        pinned: term.pinned,
        space: term.space.clone(),
        place: term.where_label.clone(),
        created_ms: term.created_ms.unwrap_or_default(),
        waiting_since: None,
        tried_at: None,
    };
    (!row.background()).then_some(row)
}

/// Every plain terminal on this computer to save, and those of them that
/// are a shell idle at its prompt. `agents`: the terminals the save already
/// has as agents.
pub(crate) fn rows(c: &Ctx, agents: &HashSet<String>) -> Result<(Vec<Plain>, HashSet<String>)> {
    let mut out = Vec::new();
    let mut idle = HashSet::new();
    for address in herdr::live_addresses()? {
        if agents.contains(&address) || !herdr::here(&address) {
            continue;
        }
        // One that ended since the list was read is passed over.
        let Some(term) = Terminal::lookup(&address)? else {
            continue;
        };
        if term.kind(|pid| herdr::agent_of(c, pid).is_some()) != Kind::Plain {
            continue;
        }
        if term.front_shell {
            idle.insert(term.address.clone());
        }
        out.extend(row_of(&term));
    }
    Ok((out, idle))
}

/// The terminals of `rows` (plain, local and live, as `rows()` finds them)
/// set not to come back that herdr still keeps: herdr keeps a terminal each
/// time the window shows it, and brings a kept one back by itself after a
/// stop. The window turns keep off again soon after; the save does it too,
/// so a stop before the window gets to it does not bring one back.
pub(crate) fn kept_but_unwanted(rows: &[Plain]) -> Vec<&str> {
    rows.iter()
        .filter(|r| r.keep && r.chosen && r.policy == Policy::None && herdr::here(&r.terminal))
        .map(|r| r.terminal.as_str())
        .collect()
}

/// Turn herdr's keep off for each of `rows` set not to come back, one call
/// each. A failure is said and passed over: the save goes on, and the next
/// save tries again.
pub(crate) fn unkeep_unwanted(rows: &[Plain]) {
    for t in kept_but_unwanted(rows) {
        if let Err(err) = herdr::hc(&["keep", "--off", t]) {
            eprintln!("cswap: could not stop herdr keeping {t}, set not to come back: {err:#}");
        }
    }
}

/// `hc run`'s words for a new terminal for `row`. `name`: its name when no
/// live terminal holds it; `parent`: its parent when that runs;
/// `pin_stamp`: when its pin moves to the new terminal; `space`: the herdr
/// space to show it in, as a new tab there. A command that ran
/// on its own runs so again; one typed at a shell is typed again afterwards.
pub(crate) fn run_args(
    row: &Plain,
    name: Option<&str>,
    parent: Option<&str>,
    pin_stamp: i64,
    space: Option<&str>,
) -> Vec<String> {
    let mut args: Vec<String> = ["run", "--bg", "--json"].map(String::from).to_vec();
    let mut flag = |name: &str, value: Option<String>| {
        args.push(name.to_string());
        args.extend(value);
    };
    if let Some(name) = name {
        flag("--name", Some(name.to_string()));
    }
    // With no folder known, the home folder, not wherever cswap runs.
    let cwd = row
        .cwd
        .clone()
        .unwrap_or_else(|| crate::paths::home().to_string_lossy().into_owned());
    flag("--cwd", Some(cwd));
    match parent {
        Some(p) => flag("--parent", Some(p.to_string())),
        None => flag("--no-parent", None),
    }
    if row.outlive && parent.is_some() {
        flag("--outlive-parent", None);
    }
    // Not one set not to come back: herdr would bring a kept one back by
    // itself, as a shell, after a stop.
    if row.keep && row.policy != Policy::None {
        flag("--keep", None);
    }
    if !row.notify {
        flag("--no-notify", None);
    }
    if let Some(label) = &row.label {
        flag("--label", Some(format!("cswap.name={label}")));
    }
    if row.chosen {
        flag(
            "--label",
            Some(format!("{POLICY_LABEL}={}", row.policy.word())),
        );
    }
    if row.pinned {
        flag(
            "--label",
            Some(format!("{}={pin_stamp}", herdr_sleep::PIN_MOVED_LABEL)),
        );
    }
    if let Some(space) = space {
        flag("--label", Some(format!("herdr.space={space}")));
    }
    if let Some(argv) = row.rerun().filter(|_| !row.in_shell) {
        args.push("--".into());
        args.extend(argv.iter().cloned());
    }
    args
}

/// What starting a plain row again did.
pub struct Started {
    pub did: Did,
    /// The `hc` line it ran, or would run.
    pub line: String,
    /// Something a person should know: why its command was not run, or not
    /// typed.
    pub note: Option<String>,
}

/// Start `row` again in a new terminal, in its folder, under `parent`.
/// `strict`: a live terminal that holds its name stops it, rather than the
/// name being left off. `space`: the herdr space to show it in; none
/// leaves it hidden, for the layout to place.
pub(crate) fn start(
    row: &Plain,
    parent: Option<&str>,
    strict: bool,
    dry_run: bool,
    space: Option<&str>,
) -> Started {
    let fail = |why: String, line: String| Started {
        did: Did::Failed(why),
        line,
        note: None,
    };
    let skip = |why: String| Started {
        did: Did::Skipped(why),
        line: String::new(),
        note: None,
    };
    // A moved folder is followed. A removed one is not replaced: a command
    // could do harm in another folder.
    let mut here = row.clone();
    if let Some(cwd) = row.cwd.as_deref() {
        match crate::folders::Moves::load().now(cwd) {
            Some(Now::Same) => {}
            Some(Now::Moved(to)) => here.cwd = Some(to),
            Some(Now::Repo(_)) | None => return skip(format!("its folder is gone: {cwd}")),
        }
    }
    let row = &here;
    let mut name = row.name.as_deref();
    if let Some(taken) = name {
        match Terminal::lookup(taken) {
            Err(err) => return fail(err.to_string(), String::new()),
            Ok(Some(t)) if t.live => {
                if strict {
                    return skip(format!("a terminal named {taken} is running"));
                }
                name = None;
            }
            _ => {}
        }
    }
    let args = run_args(
        row,
        name,
        parent,
        chrono::Utc::now().timestamp_millis(),
        space,
    );
    let line = format!("hc {}", quoted(&args));
    if dry_run {
        return Started {
            did: Did::Run {
                address: String::new(),
            },
            line,
            note: None,
        };
    }
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let address = match hc(&refs) {
        Ok(out) => match serde_json::from_str::<Value>(&out).ok().and_then(|v| {
            v["address"]
                .as_str()
                .filter(|a| !a.is_empty())
                .map(str::to_string)
        }) {
            Some(address) => address,
            None => return fail("hc run did not say which terminal it started".into(), line),
        },
        Err(e) => return fail(e.to_string(), line),
    };
    // A command typed at its shell, as it ran before: once, never again,
    // so a command that ends at once does not run a second time.
    let mut note = row
        .refused
        .clone()
        .filter(|_| row.policy == Policy::Command);
    if let Some(argv) = row.rerun().filter(|_| row.in_shell) {
        let typed = quoted(argv);
        if let Err(err) = herdr::type_once(&address, &typed) {
            note = Some(format!("`{typed}` could not be typed in {address}: {err}"));
        }
    }
    Started {
        did: Did::Run { address },
        line,
        note,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words(ws: &[&str]) -> Vec<String> {
        ws.iter().map(|w| (*w).to_string()).collect()
    }

    fn term(v: Value) -> Terminal {
        let address = v["address"].as_str().unwrap_or("t1").to_string();
        Terminal::from_json(&v, &address)
    }

    /// Only a kept row someone set not to come back is unkept by a save,
    /// and never another computer's.
    #[test]
    fn only_a_kept_terminal_set_not_to_come_back_is_unkept() {
        let none = json!({"where": "a / b", POLICY_LABEL: "none"});
        let mut rows = vec![row_of(&term(shell_with(None, none.clone()))).unwrap()];
        let mut unkept_now = rows[0].clone();
        unkept_now.keep = false;
        let mut remote = rows[0].clone();
        remote.terminal = "box/t5".into();
        let shell = row_of(&term(shell_with(
            None,
            json!({"where": "a / b", POLICY_LABEL: "shell"}),
        )))
        .unwrap();
        rows.extend([unkept_now, remote, shell]);
        assert_eq!(kept_but_unwanted(&rows), ["t5"]);
    }

    /// The layout sets the label this file reads, with the same words.
    #[test]
    fn the_layout_and_the_save_agree_on_the_policy_label() {
        let js = include_str!("../integrations/herdr/mods/cswap-agents/decide.js");
        assert!(js.contains(&format!("export const RESTORE = \"{POLICY_LABEL}\";")));
        for p in [Policy::Shell, Policy::Command, Policy::None] {
            assert!(js.contains(&format!("{{ id: \"{}\",", p.word())), "{p:?}");
            assert_eq!(Policy::parse(p.word()), Some(p));
            assert_eq!(serde_json::to_value(p).unwrap(), json!(p.word()));
        }
    }

    /// The viewers that run again by themselves, and lookalikes that do not.
    #[test]
    fn only_read_only_viewers_run_again_by_default() {
        for yes in [
            &["leaf", "-w", "todo.md"][..],
            &["/usr/bin/htop"],
            &["btop"],
            &["less", "log.txt"],
            &["tail", "-f", "x.log"],
            &["tail", "--follow=name", "x.log"],
            &["/home/me/.local/bin/fastgate", "tui"],
        ] {
            assert!(safe_viewer(&words(yes)), "{yes:?}");
        }
        for no in [
            &["tail", "x.log"][..],
            // It runs whatever it is given.
            &["watch", "-n", "2", "curl", "https://x"],
            &["fastgate", "run"],
            &["npm", "run", "dev"],
            &["cargo", "run"],
            &["zsh"],
            &[],
        ] {
            assert!(!safe_viewer(&words(no)), "{no:?}");
        }
    }

    fn shell_with(front: Option<&[&str]>, labels: Value) -> Value {
        let mut v = json!({
            "address": "t5", "state": "live", "argv": ["/usr/bin/zsh"], "pid": 10,
            "cwd": "/home/me", "keep": true, "created_ms": 1_800_000_000_000_i64,
            "labels": labels,
        });
        match front {
            Some(argv) => {
                v["foreground"] =
                    json!({"pid": 11, "name": argv[0], "argv": argv, "cwd": "/home/me/notes"});
            }
            None => {
                v["foreground"] =
                    json!({"pid": 10, "name": "zsh", "argv": ["-zsh"], "cwd": "/home/me/src"});
            }
        }
        v
    }

    /// A shell at its prompt is saved as a shell in its folder now; a viewer
    /// in it keeps its command; a chosen policy wins.
    #[test]
    fn a_plain_terminal_is_saved_with_its_folder_and_its_policy() {
        let shown = json!({"where": "work / notes", "herdr.space": "s1", "cswap.name": "notes"});
        let at_prompt = row_of(&term(shell_with(None, shown.clone()))).unwrap();
        assert_eq!(at_prompt.policy, Policy::Shell);
        assert_eq!(at_prompt.cwd.as_deref(), Some("/home/me/src"));
        assert!(at_prompt.argv.is_empty() && !at_prompt.chosen);
        assert_eq!(at_prompt.label.as_deref(), Some("notes"));
        assert_eq!(at_prompt.key(), "term:t5:1800000000000");

        let leaf = row_of(&term(shell_with(
            Some(&["leaf", "-w", "todo.md"]),
            shown.clone(),
        )))
        .unwrap();
        assert_eq!((leaf.policy, leaf.in_shell), (Policy::Command, true));
        assert_eq!(leaf.argv, words(&["leaf", "-w", "todo.md"]));
        assert_eq!(leaf.program.as_deref(), Some("leaf"));

        // A dev server is a shell unless someone chose otherwise.
        let dev = row_of(&term(shell_with(
            Some(&["npm", "run", "dev"]),
            shown.clone(),
        )))
        .unwrap();
        assert_eq!(dev.policy, Policy::Shell);
        assert!(
            dev.argv.is_empty(),
            "no command written down for a shell row"
        );
        let mut chosen = shown.clone();
        chosen[POLICY_LABEL] = json!("command");
        let dev = row_of(&term(shell_with(Some(&["npm", "run", "dev"]), chosen))).unwrap();
        assert_eq!((dev.policy, dev.chosen), (Policy::Command, true));
        assert_eq!(dev.argv, words(&["npm", "run", "dev"]));
        let mut off = shown.clone();
        off[POLICY_LABEL] = json!("none");
        assert_eq!(
            row_of(&term(shell_with(Some(&["leaf"]), off)))
                .unwrap()
                .policy,
            Policy::None
        );

        // A secret keeps the command out, and says so.
        let mut opted = shown;
        opted[POLICY_LABEL] = json!("command");
        let secret = row_of(&term(shell_with(Some(&["deploy", "--token", "x"]), opted))).unwrap();
        assert!(secret.argv.is_empty() && secret.refused.is_some());
    }

    /// Only what someone saw or kept is saved: not an agent's background job,
    /// and not cswap's own. One herdr removes when it exits is saved when
    /// shown, as a to-do view in a pane is.
    #[test]
    fn background_jobs_and_cswaps_own_are_not_saved() {
        let mut hidden = shell_with(Some(&["cargo", "test"]), json!({}));
        hidden["keep"] = json!(false);
        assert!(row_of(&term(hidden.clone())).is_none());
        hidden["keep"] = json!(true);
        assert!(row_of(&term(hidden)).is_some(), "kept, so meant to last");
        // Under a parent, herdr gives it the parent's place, not one of its own.
        let mut job = shell_with(Some(&["sh", "lint.sh"]), json!({"where": "work / lead"}));
        job["keep"] = json!(false);
        assert!(
            row_of(&term(job.clone())).is_some(),
            "no parent: its own tab"
        );
        job["parent"] = json!("t1");
        assert!(row_of(&term(job.clone())).is_none());
        job["labels"]["herdr.space"] = json!("s1");
        assert!(row_of(&term(job)).is_some(), "a helper shown in a pane");
        let mut rm = shell_with(Some(&["leaf", "-w", "todo.md"]), json!({"where": "a / b"}));
        rm["rm"] = json!(true);
        assert_eq!(row_of(&term(rm)).unwrap().policy, Policy::Command);
        assert!(row_of(&term(shell_with(
            None,
            json!({"where": "a / b", "cswap.utility": "1"})
        )))
        .is_none());
        let mut ended = shell_with(None, json!({"where": "a / b"}));
        ended["state"] = json!("finished");
        assert!(row_of(&term(ended)).is_none());
    }

    /// A new terminal for a closed row: its folder, name, parent, pin and
    /// policy, and its command only when it is to run again.
    #[test]
    fn a_plain_row_starts_again_as_it_was() {
        let shown = json!({"where": "work / logs", "cswap.name": "logs", POLICY_LABEL: "command"});
        let mut row = row_of(&term(shell_with(Some(&["tail", "-f", "x.log"]), shown))).unwrap();
        row.pinned = true;
        row.in_shell = false;
        assert_eq!(
            run_args(&row, Some("logs"), None, 42, None),
            words(&[
                "run",
                "--bg",
                "--json",
                "--name",
                "logs",
                "--cwd",
                "/home/me/notes",
                "--no-parent",
                "--keep",
                "--label",
                "cswap.name=logs",
                "--label",
                "cswap.restore=command",
                "--label",
                "cswap.pin.moved=42",
                "--",
                "tail",
                "-f",
                "x.log",
            ])
        );
        // Typed at its shell afterwards, not run on its own.
        row.in_shell = true;
        assert!(!run_args(&row, None, Some("t1"), 0, None).contains(&"--".to_string()));
        // A shell row never runs a command.
        row.policy = Policy::Shell;
        row.in_shell = false;
        assert!(row.rerun().is_none());
        assert!(!run_args(&row, None, Some("t1"), 0, None).contains(&"--".to_string()));
        // One set not to come back is reopened unkept, so herdr does not
        // bring it back by itself after a stop; its choice goes with it.
        row.policy = Policy::None;
        let unkept = run_args(&row, None, None, 0, None);
        assert!(row.keep);
        assert!(!unkept.contains(&"--keep".to_string()), "{unkept:?}");
        assert!(unkept.contains(&"cswap.restore=none".to_string()));
    }
}
