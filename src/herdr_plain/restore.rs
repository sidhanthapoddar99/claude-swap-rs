//! Plain terminals after a stop of herdr: which wait, and bringing them
//! back.
//!
//! Every plain row of a save made before this start of herdr waits, as the
//! agents do, until a restore deals with it (`tried_at`). The first save
//! after the start writes that down per row (`waiting_since`), so later
//! saves carry the rows that are not back yet.
//!
//! A restore leaves alone a kept terminal herdr brought back in place: the
//! same address, made at the same time. herdr brings one back as a shell,
//! so a row whose command runs again has its command typed there, once
//! (`herdr::type_once`), until herdr can be told the command itself. A
//! kept terminal herdr has not brought back yet is skipped, to be tried
//! again: a new one beside it would be a second. Any other row is started
//! again in its folder, in its space.

use std::collections::{HashMap, HashSet};

use crate::herdr::{self, Terminal};
use crate::herdr_saved::{quoted, Did, Snapshot};

use super::{safe_viewer, start, Plain, Policy};

/// Why a kept terminal is skipped while herdr brings it back.
pub(crate) const COMING_BACK: &str = "herdr is still bringing it back";

/// What comes back for `row` when nobody chose: a read-only viewer runs
/// again, anything else is a shell. A viewer whose command was kept out of
/// the save has no argv to tell by; its saved policy, which only the viewer
/// default makes Command when nobody chose, says it was one, so the
/// restore can say why it is a shell.
fn by_default(row: &Plain) -> Policy {
    let refused_viewer = !row.chosen && row.policy == Policy::Command && row.refused.is_some();
    if safe_viewer(&row.argv) || refused_viewer {
        Policy::Command
    } else {
        Policy::Shell
    }
}

/// Since when `row` of `save` waits for a restore, if it does. `started`:
/// when herdr's core started.
pub(crate) fn waits(save: &Snapshot, row: &Plain, started: i64) -> Option<i64> {
    if row.policy == Policy::None {
        return None;
    }
    let before_stop = save.saved_at <= started && row.tried_at.is_none_or(|at| at < started);
    row.waiting_since.or(before_stop.then_some(save.saved_at))
}

/// The rows of `save` that wait.
pub(crate) fn waiting(save: &Snapshot, started: i64) -> Vec<&Plain> {
    save.plain
        .iter()
        .filter(|r| waits(save, r, started).is_some())
        .collect()
}

/// Carry the rows of `old` that wait into `rows`, the live ones a save
/// found. One whose terminal is not back stays as it was saved. One whose
/// kept terminal is back in place keeps its command until a restore types
/// it, while it is a shell idle at its prompt (`idle`: such terminals) and
/// its command is still to run again: the choice on the live terminal is
/// the latest, and a terminal someone has used since is theirs. One whose
/// command was kept out of the save keeps why, for the restore to say.
pub(crate) fn carry(rows: &mut Vec<Plain>, idle: &HashSet<String>, old: &Snapshot, started: i64) {
    for o in &old.plain {
        let Some(since) = waits(old, o, started) else {
            continue;
        };
        match rows.iter_mut().find(|r| r.key() == o.key()) {
            Some(r) => {
                let policy = if r.chosen { r.policy } else { by_default(o) };
                let to_run = o.rerun().is_some() || o.refused.is_some();
                if policy == Policy::Command && to_run && idle.contains(&r.terminal) {
                    r.argv.clone_from(&o.argv);
                    r.in_shell = o.in_shell;
                    r.policy = Policy::Command;
                    r.refused.clone_from(&o.refused);
                    r.waiting_since = Some(since);
                }
            }
            None => rows.push(Plain {
                waiting_since: Some(since),
                ..o.clone()
            }),
        }
    }
}

/// What a restore did with one plain row.
#[derive(Debug, Clone)]
pub struct Back {
    pub row: Plain,
    pub did: Did,
    /// The `hc` line it ran, or the command it typed.
    pub line: String,
    pub note: Option<String>,
}

impl Back {
    /// Is it there now, or started again?
    pub(crate) fn came_back(&self) -> bool {
        matches!(
            self.did,
            Did::There { .. } | Did::Typed { started: true } | Did::Run { .. }
        )
    }

    /// Does it still wait: a try that failed, or herdr still at work?
    pub(crate) fn still_waits(&self) -> bool {
        match &self.did {
            Did::Failed(_) | Did::Typed { started: false } => true,
            Did::Skipped(why) => why == COMING_BACK,
            _ => false,
        }
    }
}

/// Bring back the rows of `save` that `pick` names: `pick(row, waits)`.
/// `moved`: where saved terminals run now, for parents. A row from the
/// save before (`previous`) is never typed into: its terminal may have run
/// something else since.
pub(crate) fn restore(
    save: &Snapshot,
    started: i64,
    previous: bool,
    pick: impl Fn(&Plain, bool) -> bool,
    moved: &HashMap<String, String>,
    dry_run: bool,
) -> Vec<Back> {
    let mut moved = moved.clone();
    let mut out = Vec::new();
    for row in parents_first(&save.plain) {
        let waiting = waits(save, row, started).is_some() && !previous;
        if !pick(row, waiting) {
            continue;
        }
        // Only a parent known to be the one it had: where a restore put
        // it, or the same terminal still in place. An address alone may be
        // another terminal's now.
        let parent = row.parent.as_ref().and_then(|p| {
            moved.get(p).cloned().or_else(|| {
                let saved = save.plain.iter().find(|o| &o.terminal == p)?;
                in_place(saved).then(|| p.clone())
            })
        });
        let back = one(row, waiting, parent.as_deref(), dry_run);
        match &back.did {
            Did::Run { address } if !address.is_empty() => {
                moved.insert(row.terminal.clone(), address.clone());
            }
            Did::There { .. } | Did::Typed { started: true } => {
                moved.insert(row.terminal.clone(), row.terminal.clone());
            }
            _ => {}
        }
        out.push(back);
    }
    out
}

/// `rows` with each one after its plain parent, at any depth. A loop,
/// which herdr does not make, keeps its order.
fn parents_first(rows: &[Plain]) -> Vec<&Plain> {
    let mut out: Vec<&Plain> = Vec::new();
    let mut left: Vec<&Plain> = rows.iter().collect();
    while !left.is_empty() {
        let placed = |r: &&Plain| {
            r.parent.as_ref().is_none_or(|p| {
                !left
                    .iter()
                    .any(|o| &o.terminal == p && o.terminal != r.terminal)
            })
        };
        let (ready, rest): (Vec<&Plain>, Vec<&Plain>) = left.iter().copied().partition(placed);
        if ready.is_empty() {
            out.extend(rest);
            break;
        }
        out.extend(ready);
        left = rest;
    }
    out
}

/// Is the terminal `row` was saved from live in place now?
fn in_place(row: &Plain) -> bool {
    matches!(Terminal::lookup(&row.terminal), Ok(Some(t)) if t.live && same(row, &t))
}

/// Is `t` the terminal `row` was saved from: its address, made then?
fn same(row: &Plain, t: &Terminal) -> bool {
    row.created_ms != 0 && t.created_ms == Some(row.created_ms)
}

/// Why a kept terminal that ended before the stop is not brought back.
pub(crate) const ENDED: &str = "it ended before the stop of herdr";

fn one(row: &Plain, waiting: bool, parent: Option<&str>, dry_run: bool) -> Back {
    let back = |did: Did, line: String| Back {
        row: row.clone(),
        did,
        line,
        note: None,
    };
    let found = match Terminal::lookup(&row.terminal) {
        Err(err) => return back(Did::Failed(err.to_string()), String::new()),
        Ok(t) => t.filter(|t| same(row, t)),
    };
    // The latest choice wins: the label on its terminal, which herdr keeps
    // through a stop; none there now means the default. A terminal herdr
    // no longer has: the choice the save has.
    let policy = match &found {
        Some(t) => t
            .policy_label
            .as_deref()
            .and_then(Policy::parse)
            .unwrap_or_else(|| by_default(row)),
        None => row.policy,
    };
    if let Some(t) = &found {
        if t.live {
            // herdr brought it back as a shell: its command, once, and only
            // into a shell idle at its prompt.
            let typed = (policy == Policy::Command && waiting && t.front_shell)
                .then(|| row.rerun())
                .flatten();
            if let Some(argv) = typed {
                let line = quoted(argv);
                if dry_run {
                    return back(Did::Typed { started: false }, line);
                }
                return match herdr::type_once(&t.address, &line) {
                    Ok(()) => back(Did::Typed { started: true }, line),
                    Err(err) => back(
                        Did::Failed(format!(
                            "`{line}` could not be typed in {}: {err}",
                            t.address
                        )),
                        line,
                    ),
                };
            }
            let why = format!("it is back in {}", t.address);
            // A command kept out of the save: back as a shell, and why.
            let note = row
                .refused
                .clone()
                .filter(|_| policy == Policy::Command && waiting);
            return Back {
                note,
                ..back(Did::There { asleep: false, why }, String::new())
            };
        }
        if t.recovering() {
            return back(Did::Skipped(COMING_BACK.into()), String::new());
        }
        // It exited, or was ended, before the stop: herdr leaves that final.
        if t.keep {
            return back(Did::Skipped(ENDED.into()), String::new());
        }
    }
    if policy == Policy::None {
        return back(
            Did::Skipped("it is set not to come back".into()),
            String::new(),
        );
    }
    // Under its parent only while that runs: else on its own.
    let parent = parent.filter(|p| matches!(Terminal::lookup(p), Ok(Some(t)) if t.live));
    let as_chosen = Plain {
        policy,
        ..row.clone()
    };
    let started = start(&as_chosen, parent, true, dry_run, row.space.as_deref());
    Back {
        row: row.clone(),
        did: started.did,
        line: started.line,
        note: started.note,
    }
}

/// Write down in `save` what a restore did, at `now`. A row started again
/// leaves the save: its new terminal is saved as itself. A row that is
/// back, or that a restore cannot bring back (its folder gone), waits no
/// more; one that is not there yet still waits. True when a row changed.
pub(crate) fn note(save: &mut Snapshot, done: &[Back], started: i64, now: i64) -> bool {
    let mut changed = false;
    for b in done {
        let key = b.row.key();
        let Some(at) = save.plain.iter().position(|r| r.key() == key) else {
            continue;
        };
        let since = waits(save, &save.plain[at], started);
        changed = true;
        match &b.did {
            Did::Run { address } if !address.is_empty() => {
                save.plain.remove(at);
            }
            _ if b.still_waits() => {
                let row = &mut save.plain[at];
                row.waiting_since = since.or(Some(save.saved_at));
                row.tried_at = Some(now);
            }
            _ => {
                let row = &mut save.plain[at];
                row.waiting_since = None;
                row.tried_at = Some(now);
            }
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(terminal: &str, created_ms: i64, policy: Policy, argv: &[&str]) -> Plain {
        serde_json::from_value(serde_json::json!({
            "terminal": terminal,
            "created_ms": created_ms,
            "policy": policy.word(),
            "argv": argv,
            "cwd": "/",
            "keep": true,
            "space": "s1",
        }))
        .unwrap()
    }

    fn set(xs: &[&str]) -> HashSet<String> {
        xs.iter().map(|x| (*x).to_string()).collect()
    }

    fn save(saved_at: i64, plain: Vec<Plain>) -> Snapshot {
        Snapshot {
            saved_at,
            terminals: Vec::new(),
            plain,
        }
    }

    /// A save from before this start of herdr: every row waits but one
    /// that is not to come back, and one a restore dealt with since. A
    /// later save: only the rows it marks.
    #[test]
    fn the_rows_of_a_save_from_before_a_stop_wait() {
        let mut dealt = row("t3", 3, Policy::Shell, &[]);
        dealt.tried_at = Some(150);
        let old = save(
            100,
            vec![
                row("t1", 1, Policy::Shell, &[]),
                row("t2", 2, Policy::None, &[]),
                dealt,
            ],
        );
        let keys: Vec<_> = waiting(&old, 120).iter().map(|r| r.key()).collect();
        assert_eq!(keys, ["term:t1:1"]);
        assert!(waiting(&old, 90).is_empty(), "saved after herdr started");
        let mut marked = save(200, vec![row("t1", 1, Policy::Shell, &[])]);
        marked.plain[0].waiting_since = Some(100);
        assert_eq!(waits(&marked, &marked.plain[0], 120), Some(100));
    }

    /// A save carries the rows that are not back yet, and the command of a
    /// kept one herdr brought back as a shell; a shell back is just back.
    #[test]
    fn a_save_carries_the_rows_that_wait() {
        let old = save(
            100,
            vec![
                row("t1", 1, Policy::Shell, &[]),
                row("t2", 2, Policy::Shell, &[]),
                row("t3", 3, Policy::Command, &["leaf", "x.md"]),
            ],
        );
        // t2 and t3 are back in place; t3 as a shell, with no command.
        let mut live = vec![
            row("t2", 2, Policy::Shell, &[]),
            row("t3", 3, Policy::Command, &[]),
        ];
        carry(&mut live, &set(&["t2", "t3"]), &old, 120);
        let got: Vec<_> = live
            .iter()
            .map(|r| (r.terminal.as_str(), r.waiting_since, r.argv.len()))
            .collect();
        assert_eq!(
            got,
            [("t2", None, 0), ("t3", Some(100), 2), ("t1", Some(100), 0)]
        );
    }

    /// After a restore: a row started again leaves the save, one back waits
    /// no more, one herdr still brings back waits on, marked as such.
    #[test]
    fn a_restore_writes_down_what_it_did() {
        let rows = vec![
            row("t1", 1, Policy::Shell, &[]),
            row("t2", 2, Policy::Command, &["leaf"]),
            row("t3", 3, Policy::Shell, &[]),
        ];
        let mut s = save(100, rows.clone());
        let done = [
            Back {
                row: rows[0].clone(),
                did: Did::Run {
                    address: "t9".into(),
                },
                line: String::new(),
                note: None,
            },
            Back {
                row: rows[1].clone(),
                did: Did::Typed { started: true },
                line: "leaf".into(),
                note: None,
            },
            Back {
                row: rows[2].clone(),
                did: Did::Skipped(COMING_BACK.into()),
                line: String::new(),
                note: None,
            },
        ];
        assert!(note(&mut s, &done, 120, 130));
        let left: Vec<_> = waiting(&s, 120)
            .iter()
            .map(|r| r.terminal.clone())
            .collect();
        assert_eq!(left, ["t3"], "only the one herdr still brings back");
        assert_eq!(s.plain.len(), 2, "t1 is saved as its new terminal");
        // A save after that carries t3 alone, never t2's command again.
        let mut live = vec![row("t2", 2, Policy::Command, &[])];
        carry(&mut live, &set(&["t2"]), &s, 120);
        assert_eq!(live.len(), 2);
        assert!(live[0].waiting_since.is_none() && live[0].argv.is_empty());
    }

    /// A stand-in `hc` in the sandbox: `get <t>` answers `<t>.json` when
    /// there is one (else "no terminal"), `run` starts t50, and every call
    /// is logged in `calls`. Gives back the folder.
    #[cfg(unix)]
    fn fake_hc(sb: &crate::testutil::Sandbox) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let dir = sb.root().to_path_buf();
        let hc = dir.join("hc");
        let script = format!(
            r#"#!/bin/sh
d='{}'
echo "$*" >> "$d/calls"
case "$1" in
  get) [ -f "$d/$2.json" ] || exit 3; cat "$d/$2.json" ;;
  run) echo '{{"address":"t50"}}' ;;
  read) printf '{{"text":"%s"}}\n' "$(cat "$d/screen" 2>/dev/null)" ;;
  send) echo "$3" > "$d/screen" ;;
esac
"#,
            dir.display()
        );
        std::fs::write(&hc, script).unwrap();
        std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_HC", &hc);
        dir
    }

    /// Write what `hc get` says of `address`: its state, when it was made,
    /// keep, the program in front, labels, and how it ended.
    fn term(dir: &std::path::Path, address: &str, extra: serde_json::Value) {
        let mut v = serde_json::json!({
            "address": address, "state": "live", "created_ms": 1, "keep": true,
            "argv": ["/usr/bin/zsh"], "foreground": {"pid": 1, "name": "zsh", "argv": ["zsh"]},
        });
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        std::fs::write(dir.join(format!("{address}.json")), v.to_string()).unwrap();
    }

    fn calls(dir: &std::path::Path) -> String {
        std::fs::read_to_string(dir.join("calls")).unwrap_or_default()
    }

    /// Against a fake `hc`: a kept terminal back as a shell has its command
    /// typed once; one herdr still brings back is left; a gone one, or one
    /// whose address another terminal has now, starts again in its folder
    /// and its space; one not to come back is left.
    #[cfg(unix)]
    #[test]
    fn each_plain_row_comes_back_its_own_way() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        term(&dir, "t1", serde_json::json!({}));
        term(
            &dir,
            "t2",
            serde_json::json!({"state": "finished", "created_ms": 2}),
        );
        term(
            &dir,
            "t4",
            serde_json::json!({"created_ms": 99, "keep": false}),
        );
        let s = save(
            100,
            vec![
                row("t1", 1, Policy::Command, &["leaf", "x.md"]),
                row("t2", 2, Policy::Shell, &[]),
                row("t3", 3, Policy::Shell, &[]), // gone
                row("t4", 4, Policy::Shell, &[]),
                row("t5", 5, Policy::None, &[]),
            ],
        );
        let done = restore(&s, 120, false, |_, _| true, &HashMap::new(), false);
        let did: Vec<_> = done
            .iter()
            .map(|b| (b.row.terminal.as_str(), b.did.clone()))
            .collect();
        assert_eq!(did[0], ("t1", Did::Typed { started: true }));
        assert_eq!(did[1], ("t2", Did::Skipped(COMING_BACK.into())));
        assert_eq!(
            did[2],
            (
                "t3",
                Did::Run {
                    address: "t50".into()
                }
            )
        );
        assert_eq!(
            did[3],
            (
                "t4",
                Did::Run {
                    address: "t50".into()
                }
            )
        );
        assert_eq!(
            did[4],
            ("t5", Did::Skipped("it is set not to come back".into()))
        );
        let log = calls(&dir);
        let sends: Vec<_> = log.lines().filter(|l| l.starts_with("send")).collect();
        assert_eq!(sends, ["send t1 leaf x.md"], "typed once, in t1 only");
        assert!(!log.contains("keys"), "never cleared");
        let runs: Vec<_> = log.lines().filter(|l| l.starts_with("run")).collect();
        assert_eq!(runs.len(), 2);
        assert!(
            runs.iter()
                .all(|l| l.contains("--cwd /") && l.contains("herdr.space=s1")),
            "{runs:?}"
        );
        // A restore with the save before never types: t1 runs something else.
        std::fs::remove_file(dir.join("calls")).unwrap();
        let before = restore(
            &s,
            120,
            true,
            |r, _| r.terminal == "t1",
            &HashMap::new(),
            false,
        );
        assert!(matches!(before[0].did, Did::There { .. }));
        assert!(!calls(&dir).contains("send"));
    }

    /// Blocker 1: the choice on the live terminal is the latest. Changed to
    /// a shell or to "don't restore", or cleared to the default for a
    /// command that is no viewer, nothing is typed; and nothing is ever
    /// typed into a terminal with a program in front.
    #[cfg(unix)]
    #[test]
    fn the_latest_restore_choice_wins_and_only_an_idle_shell_is_typed_into() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        let label = |p: &str| serde_json::json!({"labels": {crate::herdr_plain::POLICY_LABEL: p}});
        term(&dir, "t1", label("shell"));
        term(&dir, "t2", label("none"));
        term(&dir, "t3", serde_json::json!({})); // cleared: npm is no viewer
        term(
            &dir,
            "t4",
            serde_json::json!({"foreground": {"pid": 2, "name": "vim", "argv": ["vim"]}}),
        );
        term(&dir, "t5", label("command"));
        let mut chosen = row("t3", 1, Policy::Command, &["npm", "run", "dev"]);
        chosen.chosen = true;
        let s = save(
            100,
            vec![
                row("t1", 1, Policy::Command, &["npm", "run", "dev"]),
                row("t2", 1, Policy::Command, &["npm", "run", "dev"]),
                chosen,
                row("t4", 1, Policy::Command, &["leaf", "x.md"]),
                row("t5", 1, Policy::Command, &["npm", "run", "dev"]),
            ],
        );
        let done = restore(&s, 120, false, |_, _| true, &HashMap::new(), false);
        for b in &done[..4] {
            assert!(
                matches!(b.did, Did::There { .. }),
                "{}: {:?}",
                b.row.terminal,
                b.did
            );
        }
        assert_eq!(done[4].did, Did::Typed { started: true });
        let sends: Vec<_> = calls(&dir)
            .lines()
            .filter(|l| l.starts_with("send"))
            .map(String::from)
            .collect();
        assert_eq!(sends, ["send t5 npm run dev"]);

        // A save after the stop keeps the command only for an idle shell
        // still set to run it again.
        let old = save(
            100,
            vec![
                row("t1", 1, Policy::Command, &["npm", "run", "dev"]),
                row("t4", 1, Policy::Command, &["leaf", "x.md"]),
                row("t6", 1, Policy::Command, &["leaf", "y.md"]),
            ],
        );
        let mut shell = row("t1", 1, Policy::Shell, &[]);
        shell.chosen = true;
        let mut live = vec![
            shell,
            row("t4", 1, Policy::Shell, &[]),
            row("t6", 1, Policy::Shell, &[]),
        ];
        carry(&mut live, &set(&["t1", "t6"]), &old, 120);
        let typed: Vec<_> = live
            .iter()
            .filter(|r| r.waiting_since.is_some())
            .map(|r| r.terminal.as_str())
            .collect();
        assert_eq!(typed, ["t6"], "t1 chose a shell; t4 runs vim");
    }

    /// A kept terminal set to run its command again, whose command was kept
    /// out of the save, is back in place as a shell: the restore says why,
    /// once, and types nothing.
    #[cfg(unix)]
    #[test]
    fn a_refused_command_back_in_place_says_why() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        let label = serde_json::json!({"labels": {crate::herdr_plain::POLICY_LABEL: "command"}});
        term(&dir, "t1", label);
        let why = "its command was not saved: it may hold a secret (\"api-key\")";
        let mut refused = row("t1", 1, Policy::Command, &[]);
        refused.refused = Some(why.into());
        let s = save(100, vec![refused]);
        let done = restore(&s, 120, false, |_, _| true, &HashMap::new(), false);
        assert!(
            matches!(done[0].did, Did::There { .. }),
            "{:?}",
            done[0].did
        );
        assert_eq!(done[0].note.as_deref(), Some(why));
        assert!(!calls(&dir).contains("send"));
        // Once: a restore when it no longer waits says nothing.
        let later = restore(&s, 120, true, |_, _| true, &HashMap::new(), false);
        assert_eq!(later[0].note, None);
    }

    /// A save after the start (the window's, the service's) runs before the
    /// restore. It finds the refused terminal back as an idle shell with no
    /// reason of its own: the reason and the wait carry over, so the restore
    /// on the new save, of waiting rows only, still says why.
    #[cfg(unix)]
    #[test]
    fn a_refused_command_still_says_why_after_a_save_before_the_restore() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        let label = serde_json::json!({"labels": {crate::herdr_plain::POLICY_LABEL: "command"}});
        term(&dir, "t1", label);
        let why = "its command was not saved: it may hold a secret (\"api-key\")";
        let mut refused = row("t1", 1, Policy::Command, &[]);
        refused.refused = Some(why.into());
        let old = save(100, vec![refused]);
        // What the save scans now: t1, chosen to re-run, a shell at its prompt.
        let mut live = row("t1", 1, Policy::Command, &[]);
        live.chosen = true;
        let mut rows = vec![live];
        carry(&mut rows, &set(&["t1"]), &old, 120);
        assert_eq!(rows[0].refused.as_deref(), Some(why));
        assert_eq!(rows[0].waiting_since, Some(100));
        let new = save(130, rows);
        assert_eq!(waiting(&new, 120).len(), 1);
        let done = restore(&new, 120, false, |_, w| w, &HashMap::new(), false);
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].note.as_deref(), Some(why));
        assert!(!calls(&dir).contains("send"));
        // Used since, or set to a shell: nothing carries, nothing to say.
        let mut shell = row("t1", 1, Policy::Shell, &[]);
        shell.chosen = true;
        let mut rows = vec![shell];
        carry(&mut rows, &set(&["t1"]), &old, 120);
        assert_eq!(rows[0].refused, None);
        assert_eq!(rows[0].waiting_since, None);
        let mut busy = vec![row("t1", 1, Policy::Command, &[])];
        busy[0].chosen = true;
        carry(&mut busy, &set(&[]), &old, 120);
        assert_eq!(busy[0].waiting_since, None);
    }

    /// A viewer nobody chose for, such as `leaf password-notes.md`, runs
    /// again by default, but its command was refused: after a stop it is
    /// back as a shell, and the save before the restore and the restore
    /// still say why. One chosen once and cleared since is a shell, silent.
    #[cfg(unix)]
    #[test]
    fn a_refused_default_viewer_says_why_it_is_a_shell() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        term(&dir, "t1", serde_json::json!({})); // no label: the default
        let why = "its command was not saved: it may hold a secret (\"password\")";
        let mut viewer = row("t1", 1, Policy::Command, &[]);
        viewer.refused = Some(why.into());
        assert_eq!(by_default(&viewer), Policy::Command);
        let old = save(100, vec![viewer.clone()]);
        // The save after the start finds a shell with no label and no command.
        let mut rows = vec![row("t1", 1, Policy::Shell, &[])];
        carry(&mut rows, &set(&["t1"]), &old, 120);
        assert_eq!(rows[0].refused.as_deref(), Some(why));
        let new = save(130, rows);
        let done = restore(&new, 120, false, |_, w| w, &HashMap::new(), false);
        assert_eq!(done.len(), 1);
        assert!(
            matches!(done[0].did, Did::There { .. }),
            "{:?}",
            done[0].did
        );
        assert_eq!(done[0].note.as_deref(), Some(why));
        assert!(!calls(&dir).contains("send"));
        // Chosen once, then cleared to the default: no viewer to tell by.
        let mut cleared = viewer;
        cleared.chosen = true;
        assert_eq!(by_default(&cleared), Policy::Shell);
        let quiet = restore(
            &save(100, vec![cleared]),
            120,
            false,
            |_, _| true,
            &HashMap::new(),
            false,
        );
        assert_eq!(quiet[0].note, None);
    }

    /// "Don't restore" turned herdr's keep off, so after a stop herdr left
    /// the terminal ended: a restore that names it leaves it so, and never
    /// waits for herdr to bring it back.
    #[cfg(unix)]
    #[test]
    fn an_unkept_terminal_set_not_to_come_back_stays_ended() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        let ended = serde_json::json!({
            "state": "finished", "keep": false, "reason": "restarted",
            "labels": {crate::herdr_plain::POLICY_LABEL: "none"},
        });
        term(&dir, "t1", ended);
        let s = save(100, vec![row("t1", 1, Policy::None, &[])]);
        assert!(waiting(&s, 120).is_empty());
        let done = restore(&s, 120, false, |_, _| true, &HashMap::new(), false);
        assert_eq!(
            done[0].did,
            Did::Skipped("it is set not to come back".into())
        );
        assert!(!done[0].still_waits());
        assert!(!calls(&dir).lines().any(|l| l.starts_with("run")));
    }

    /// Blocker 3: a parent is passed only when it is known to be the one:
    /// where this restore put it, or the same plain terminal in place. An
    /// address another terminal has now is no parent.
    #[cfg(unix)]
    #[test]
    fn a_restored_terminal_goes_under_its_own_parent_only() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        term(&dir, "t1", serde_json::json!({"created_ms": 77})); // not the agent t1 was
        term(&dir, "t2", serde_json::json!({"created_ms": 2})); // a plain parent, in place
        term(&dir, "t60", serde_json::json!({"created_ms": 3}));
        let child = |t: &str, created: i64, parent: &str| Plain {
            parent: Some(parent.into()),
            keep: false,
            ..row(t, created, Policy::Shell, &[])
        };
        let mut s = save(
            100,
            vec![
                child("t7", 7, "t1"),
                child("t8", 8, "t2"),
                row("t2", 2, Policy::Shell, &[]),
                child("t9", 9, "t5"),
            ],
        );
        s.plain[2].keep = true;
        let moved: HashMap<String, String> = [("t5".to_string(), "t60".to_string())].into();
        restore(&s, 120, false, |r, _| r.terminal != "t2", &moved, false);
        let runs: Vec<_> = calls(&dir)
            .lines()
            .filter(|l| l.starts_with("run"))
            .map(String::from)
            .collect();
        assert_eq!(runs.len(), 3, "{runs:?}");
        // t7 and t9 first, then t8 after its plain parent t2.
        assert!(runs[0].contains("--no-parent"), "t7: {}", runs[0]);
        assert!(runs[1].contains("--parent t60"), "t9: {}", runs[1]);
        assert!(runs[2].contains("--parent t2"), "t8: {}", runs[2]);
    }

    /// Finding 4: a kept terminal that exited, or was ended, before the
    /// stop is not coming back: it waits no more and starts nothing. One
    /// herdr says nothing about is still coming back.
    #[cfg(unix)]
    #[test]
    fn a_kept_terminal_that_ended_before_the_stop_is_not_waited_for() {
        let sb = crate::testutil::Sandbox::new();
        let dir = fake_hc(&sb);
        term(
            &dir,
            "t1",
            serde_json::json!({"state": "finished", "reason": "exited", "exit_code": 0}),
        );
        term(
            &dir,
            "t2",
            serde_json::json!({"state": "finished", "reason": "killed"}),
        );
        term(&dir, "t3", serde_json::json!({"state": "finished"}));
        let s = save(
            100,
            vec![
                row("t1", 1, Policy::Shell, &[]),
                row("t2", 1, Policy::Shell, &[]),
                row("t3", 1, Policy::Shell, &[]),
            ],
        );
        let done = restore(&s, 120, false, |_, _| true, &HashMap::new(), false);
        assert_eq!(done[0].did, Did::Skipped(ENDED.into()));
        assert_eq!(done[1].did, Did::Skipped(ENDED.into()));
        assert_eq!(done[2].did, Did::Skipped(COMING_BACK.into()));
        assert!(!done[0].still_waits() && !done[1].still_waits() && done[2].still_waits());
        assert!(!calls(&dir).contains("run"));
    }

    /// A child after its parent at any depth, however the save lists them.
    #[test]
    fn rows_come_parents_first_at_any_depth() {
        let child = |t: &str, p: &str| Plain {
            parent: Some(p.into()),
            ..row(t, 1, Policy::Shell, &[])
        };
        let rows = vec![
            child("t4", "t3"),
            child("t3", "t2"),
            child("t2", "t1"),
            row("t1", 1, Policy::Shell, &[]),
        ];
        let order: Vec<_> = parents_first(&rows)
            .iter()
            .map(|r| r.terminal.as_str())
            .collect();
        assert_eq!(order, ["t1", "t2", "t3", "t4"]);
    }
}
