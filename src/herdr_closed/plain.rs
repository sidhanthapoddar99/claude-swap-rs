//! Plain terminals in the closed list: a shell, leaf or a dev server that
//! ended (End terminal, `exit`, a crash) is kept for a week like an agent,
//! in its own array of the book, and reopened as a new terminal in its
//! folder (`herdr_plain::start`).
//!
//! Only what ended while herdr ran is here: a terminal that ended with a
//! stop of herdr belongs to a restore. A plain terminal has no
//! conversation, so its key is the terminal itself (`Plain::key`).

use std::collections::HashSet;

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use super::{KEEP_SECS, MAX_KEPT};
use crate::herdr_plain::Plain;
use crate::herdr_saved::Snapshot;

/// One plain terminal that ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedPlain {
    #[serde(flatten)]
    pub row: Plain,
    pub key: String,
    /// When it was last seen running, in seconds since 1970.
    pub last_seen: i64,
}

/// A plain terminal someone took off the list, by key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlainForgot {
    pub key: String,
    pub at: i64,
}

impl ClosedPlain {
    fn of(row: &Plain, last_seen: i64) -> Self {
        Self {
            key: row.key(),
            row: row.clone(),
            last_seen,
        }
    }
}

/// The plain rows of `save` whose terminal no longer runs, when `save` was
/// made while this herdr ran (`started`): `live` has every live address.
pub(super) fn ended(save: &Snapshot, started: i64, live: &HashSet<String>) -> Vec<ClosedPlain> {
    if save.saved_at <= started {
        return Vec::new();
    }
    save.plain
        .iter()
        // One that waits for a restore ended with a stop of herdr.
        .filter(|row| !live.contains(&row.terminal) && row.waiting_since.is_none())
        .map(|row| ClosedPlain::of(row, save.saved_at))
        .collect()
}

/// One row per key, the one seen last.
fn by_key(rows: impl IntoIterator<Item = ClosedPlain>) -> Vec<ClosedPlain> {
    let mut out: Vec<ClosedPlain> = Vec::new();
    for c in rows {
        match out.iter_mut().find(|o| o.key == c.key) {
            Some(o) if o.last_seen <= c.last_seen => *o = c,
            Some(_) => {}
            None => out.push(c),
        }
    }
    out
}

/// `kept` with `add` in it, less what runs (`running`: keys in the new
/// save), what was forgotten and what is older than a week; at most
/// `MAX_KEPT`, the oldest going first.
pub(super) fn merge(
    kept: Vec<ClosedPlain>,
    add: Vec<ClosedPlain>,
    forgotten: &mut Vec<PlainForgot>,
    running: &HashSet<String>,
    now: i64,
) -> Vec<ClosedPlain> {
    forgotten.retain(|f| now - f.at < KEEP_SECS);
    let mut rows = by_key(kept.into_iter().chain(add));
    rows.retain(|c| {
        // An older cswap kept background jobs too.
        !c.row.background()
            && now - c.last_seen < KEEP_SECS
            && !running.contains(&c.key)
            && !forgotten.iter().any(|f| f.key == c.key)
    });
    rows.sort_by_key(|c| c.last_seen);
    let over = rows.len().saturating_sub(MAX_KEPT);
    rows.drain(..over);
    rows
}

/// The plain terminals to offer now: the book's, and the last save's that
/// ended since it was written. `live`: every live address; `started`: when
/// herdr's core started.
pub(super) fn listing(
    kept: &[ClosedPlain],
    forgotten: &[PlainForgot],
    save: Option<&Snapshot>,
    started: i64,
    live: &HashSet<String>,
    now: i64,
) -> Vec<ClosedPlain> {
    let saved = save.map_or_else(Vec::new, |s| ended(s, started, live));
    by_key(kept.iter().cloned().chain(saved))
        .into_iter()
        .filter(|c| {
            !c.row.background()
                && now - c.last_seen < KEEP_SECS
                && !forgotten.iter().any(|f| f.key == c.key)
                // Seen in this run of herdr and its address runs: it is back.
                && !(c.last_seen > started && live.contains(&c.row.terminal))
        })
        .collect()
}

/// The row `which` names: its key, else its terminal or name when only one
/// row has it. None when it is no plain row.
pub(super) fn select<'a>(all: &'a [ClosedPlain], which: &str) -> Result<Option<&'a ClosedPlain>> {
    if let Some(row) = all.iter().find(|c| c.key == which) {
        return Ok(Some(row));
    }
    let mut matches = all.iter().filter(|c| {
        c.row.terminal == which
            || c.row.name.as_deref() == Some(which)
            || c.row.label.as_deref() == Some(which)
    });
    let row = matches.next();
    if matches.next().is_some() {
        bail!("{which} matches several closed terminals: use the key from `cswap herdr closed`");
    }
    Ok(row)
}

/// Keep `keys` off the list from now on, and take their rows out.
pub(super) fn forget(
    kept: &mut Vec<ClosedPlain>,
    forgotten: &mut Vec<PlainForgot>,
    keys: &[String],
    now: i64,
) {
    for key in keys {
        if !forgotten.iter().any(|f| &f.key == key) {
            forgotten.push(PlainForgot {
                key: key.clone(),
                at: now,
            });
        }
    }
    kept.retain(|c| !keys.contains(&c.key));
}

/// The keys `selectors` name. `live:<address>`, as the layout passes when
/// it closes a tree: the terminal at that address in the last save, when
/// that save is from this run of herdr (`started`). A plain key: itself.
/// Anything else: the row with that address or name among the book's and
/// the last save's that ended, as the list shows them; an error when
/// several have it. `now`: when herdr started, and the terminals live.
pub(super) fn keys_of(
    selectors: &[String],
    save: Option<&Snapshot>,
    now: Option<(i64, &HashSet<String>)>,
    kept: &[ClosedPlain],
) -> Result<Vec<String>> {
    let this_run = save.filter(|s| now.is_some_and(|(at, _)| s.saved_at > at));
    // A terminal that still runs is not closed: never named by its address.
    let saved = match (save, now) {
        (Some(s), Some((started, live))) => ended(s, started, live),
        _ => Vec::new(),
    };
    let all = by_key(kept.iter().cloned().chain(saved));
    let mut out = Vec::new();
    for selector in selectors {
        let key = match selector.strip_prefix("live:") {
            Some(address) => this_run
                .and_then(|s| s.plain.iter().find(|r| r.terminal == address))
                .map(Plain::key),
            None if selector.starts_with("term:") => Some(selector.clone()),
            None => select(&all, selector)?.map(|c| c.key.clone()),
        };
        out.extend(key.filter(|k| !out.contains(k)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::herdr_plain::Policy;

    fn row(terminal: &str, created_ms: i64) -> Plain {
        Plain {
            terminal: terminal.into(),
            name: None,
            label: Some(format!("{terminal}-name")),
            program: Some("zsh".into()),
            cwd: Some("/home/me".into()),
            argv: Vec::new(),
            refused: None,
            policy: Policy::Shell,
            chosen: false,
            in_shell: true,
            keep: true,
            outlive: false,
            notify: true,
            parent: None,
            pinned: false,
            space: None,
            place: Some("work / 1".into()),
            created_ms,
            waiting_since: None,
            tried_at: None,
        }
    }

    fn save(at: i64, plain: Vec<Plain>) -> Snapshot {
        Snapshot {
            saved_at: at,
            terminals: Vec::new(),
            plain,
        }
    }

    fn set(xs: &[&str]) -> HashSet<String> {
        xs.iter().map(|x| (*x).to_string()).collect()
    }

    /// A terminal that ended while herdr ran is closed; one that ended with
    /// a stop of herdr is left to a restore; one that runs is not closed.
    #[test]
    fn a_plain_terminal_that_ended_while_herdr_ran_is_closed() {
        let old = save(2000, vec![row("t1", 1), row("t2", 2)]);
        let closed = ended(&old, 1000, &set(&["t2"]));
        assert_eq!(
            closed.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
            ["term:t1:1"]
        );
        assert_eq!(closed[0].last_seen, 2000);
        // herdr started after the save: every one ended with the stop.
        assert!(ended(&old, 2500, &set(&[])).is_empty());
    }

    /// The list has the book's rows and the save's ended ones, once each,
    /// without what was forgotten, what is a week old or what is back.
    #[test]
    fn the_list_has_each_closed_terminal_once() {
        let week = KEEP_SECS;
        let now = 10 * week;
        let kept = vec![
            ClosedPlain::of(&row("t1", 1), now - 10),
            ClosedPlain::of(&row("t3", 3), now - week - 1),
            ClosedPlain::of(&row("t4", 4), now - 20),
        ];
        let forgotten = vec![PlainForgot {
            key: "term:t4:4".into(),
            at: now,
        }];
        let last = save(now - 5, vec![row("t1", 1), row("t5", 5), row("t6", 6)]);
        let started = now - 1000;
        let rows = listing(&kept, &forgotten, Some(&last), started, &set(&["t6"]), now);
        let mut keys: Vec<_> = rows.iter().map(|c| c.key.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["term:t1:1", "term:t5:5"]);
        assert_eq!(
            rows.iter()
                .find(|c| c.key == "term:t1:1")
                .unwrap()
                .last_seen,
            now - 5
        );
    }

    /// A background job an older cswap kept leaves the list and the book;
    /// one that had a pane, or was kept, pinned or given a choice, stays.
    #[test]
    fn a_background_job_from_an_older_cswap_is_dropped() {
        let now = 100_000;
        let job = |t: &str, ms: i64| Plain {
            keep: false,
            parent: Some("t0".into()),
            ..row(t, ms)
        };
        let mut shown = job("t2", 2);
        shown.space = Some("s1".into());
        let mut kept = job("t3", 3);
        kept.keep = true;
        let mut pinned = job("t4", 4);
        pinned.pinned = true;
        let mut chosen = job("t5", 5);
        chosen.chosen = true;
        let book: Vec<_> = [job("t1", 1), shown, kept, pinned, chosen]
            .iter()
            .map(|r| ClosedPlain::of(r, now - 10))
            .collect();
        let want = ["term:t2:2", "term:t3:3", "term:t4:4", "term:t5:5"];
        let keys = |rows: Vec<ClosedPlain>| rows.into_iter().map(|c| c.key).collect::<Vec<_>>();
        let listed = listing(&book, &[], None, now - 1000, &set(&[]), now);
        assert_eq!(keys(listed), want);
        let merged = merge(book, Vec::new(), &mut Vec::new(), &set(&[]), now);
        assert_eq!(keys(merged), want);
    }

    /// Forgetting by key, by the live address the layout passes, or by an
    /// address or name keeps a row out, even when the next save would carry
    /// it in.
    #[test]
    fn a_forgotten_terminal_stays_off_the_list() {
        let now = 100_000;
        let last = save(now, vec![row("t1", 1), row("t2", 2), row("t3", 3)]);
        let mut kept = vec![ClosedPlain::of(&row("t9", 9), now)];
        let keys = keys_of(
            &[
                "live:t1".into(),
                "term:t9:9".into(),
                "t9".into(),
                "live:t7".into(),
                // Ended since the last save, by name.
                "t3-name".into(),
            ],
            Some(&last),
            Some((now - 10, &set(&["t2"]))),
            &kept,
        )
        .unwrap();
        assert_eq!(keys, ["term:t1:1", "term:t9:9", "term:t3:3"]);
        let mut forgotten = Vec::new();
        forget(&mut kept, &mut forgotten, &keys, now);
        assert!(kept.is_empty());
        let add = ended(&last, 0, &set(&["t2"]));
        let rows = merge(Vec::new(), add, &mut forgotten, &set(&[]), now + 1);
        assert!(rows.is_empty(), "t1 and t3 were forgotten, t2 runs");
    }

    /// A row that waits for a restore ended with a stop of herdr: the
    /// restore brings it back, so it is not listed as closed.
    #[test]
    fn a_terminal_that_waits_for_a_restore_is_not_closed() {
        let mut waiting = row("t1", 1);
        waiting.waiting_since = Some(50);
        let last = save(100, vec![waiting, row("t2", 2)]);
        let closed: Vec<_> = ended(&last, 60, &set(&[]))
            .into_iter()
            .map(|c| c.key)
            .collect();
        assert_eq!(closed, ["term:t2:2"]);
    }

    /// A terminal that still runs is never forgotten by its address or
    /// name: only a closed one with it is, and one closed row is no clash.
    #[test]
    fn forgetting_by_address_skips_a_terminal_that_runs() {
        let now = 100_000;
        let last = save(now, vec![row("t5", 2)]);
        let kept = vec![ClosedPlain::of(&row("t5", 1), now - 50)];
        let running = set(&["t5"]);
        let keys = keys_of(
            &["t5".into()],
            Some(&last),
            Some((now - 10, &running)),
            &kept,
        )
        .unwrap();
        assert_eq!(keys, ["term:t5:1"], "the closed t5, not the live one");
        let keys = keys_of(&["t5".into()], Some(&last), Some((now - 10, &running)), &[]).unwrap();
        assert!(keys.is_empty(), "the live t5 is not forgotten");
    }

    /// A save from before a stop of herdr names other terminals: a live
    /// address forgets nothing of it, and two rows with one address ask for
    /// the key.
    #[test]
    fn forgetting_by_address_reads_only_this_run_of_herdr() {
        let before_stop = save(500, vec![row("t5", 1)]);
        let live = keys_of(
            &["live:t5".into()],
            Some(&before_stop),
            Some((600, &set(&[]))),
            &[],
        )
        .unwrap();
        assert!(live.is_empty());
        let kept = vec![
            ClosedPlain::of(&row("t5", 1), 400),
            ClosedPlain::of(&row("t5", 2), 700),
        ];
        assert!(keys_of(&["t5".into()], None, None, &kept).is_err());
    }

    /// A row is found by its key, or by its terminal or name when that is
    /// one row's; two rows with one name ask for the key.
    #[test]
    fn a_closed_terminal_is_picked_by_key_terminal_or_name() {
        let all = vec![
            ClosedPlain::of(&row("t1", 1), 5),
            ClosedPlain::of(&row("t1", 2), 6),
        ];
        assert_eq!(select(&all, "term:t1:2").unwrap().unwrap().last_seen, 6);
        assert!(select(&all, "t1").is_err());
        assert!(select(&all, "nothing").unwrap().is_none());
    }
}
