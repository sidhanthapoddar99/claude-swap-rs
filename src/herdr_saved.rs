//! Herdr does not know which conversation a terminal held. When it is stopped
//! (`hc server stop`, a reboot), every program in every terminal ends: a kept
//! terminal comes back as an empty shell, and a worker that was not kept does
//! not come back at all. Which agent, account and conversation was where then
//! has to be pieced together from logs.
//!
//! So cswap writes that down while everything runs (`cswap herdr save`), and
//! puts it back afterwards (`cswap herdr restore`): an agent whose terminal
//! is there again is started in it, in its conversation, and a terminal that
//! is gone is started again with `hc run`, under the parent it had.
//!
//! The layout asks for a save every minute, with `--auto`, and cswap writes
//! one when the last is older than the setting says (ten minutes unless
//! changed; 0 turns it off). Right after a stop that would write an empty
//! list over the one save worth having, so an automatic save leaves the file
//! alone when herdr's core started after the file was written and an agent
//! in it does not run where it did.
//! A restore, or a save by hand, starts the saving again.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli::Ctx;
use crate::harness::Harness;
use crate::herdr::{self, hc, Terminal};
use crate::sessions::{self, Talk};
use crate::store::{Account, Registry};
use crate::{claude_owner, fsx, herdr_closed, herdr_guard, herdr_sleep, last_model, paths};

/// One agent as it ran: enough to start it again where it was.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    /// The terminal's address when saved. A terminal that is started again
    /// gets a new one.
    pub terminal: String,
    pub name: Option<String>,
    pub agent: String,
    /// The account's key, and its title for a person to read.
    pub account: String,
    pub account_name: String,
    /// `open`, `fresh` or `unknown`: see `sessions::Talk`.
    pub conversation: String,
    pub session: Option<String>,
    /// The arguments that open the conversation again.
    pub resume: Vec<String>,
    /// The model and the like, from the launch that was running.
    pub options: Vec<String>,
    /// The folder the agent ran in.
    pub cwd: Option<String>,
    pub parent: Option<String>,
    pub keep: bool,
    pub outlive: bool,
    pub notify: bool,
    /// It was asleep: a sleeper held its place, and a restore brings it back
    /// asleep too.
    #[serde(default)]
    pub asleep: bool,
    /// The herdr space its terminal was last shown in, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// "space / tab" as herdr last wrote it: where a closed agent goes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Seconds since 1970.
    pub saved_at: i64,
    pub terminals: Vec<Entry>,
}

pub(crate) fn file(previous: bool) -> PathBuf {
    paths::root().join(if previous {
        "herdr-saved.prev.json"
    } else {
        "herdr-saved.json"
    })
}

fn read_snapshot(path: &Path) -> Result<Option<Snapshot>> {
    let Some(mut snapshot) = fsx::read_json::<Snapshot>(path)? else {
        return Ok(None);
    };
    for entry in &mut snapshot.terminals {
        if entry
            .options
            .first()
            .is_some_and(|word| crate::harness::launch::is_replay(word))
        {
            continue;
        }
        if let Some(h) = Harness::from_id(&entry.agent) {
            entry.options = crate::harness::launch::legacy_options(h, &entry.options)?;
        }
    }
    Ok(Some(snapshot))
}

/// The last save, if there is one.
pub(crate) fn current() -> Result<Option<Snapshot>> {
    read_snapshot(&file(false))
}

/// When herdr's core started, in seconds since 1970. A stop of herdr or of
/// the machine ends every program, and the core that runs afterwards is a
/// new one. An error when herdr does not say: a guess here would let an
/// empty list replace the one a restore needs.
pub(crate) fn core_started(now: i64) -> Result<i64> {
    let v: Value = serde_json::from_str(&hc(&["server", "status", "--json"])?)
        .context("hc server status did not print JSON")?;
    let up = v["uptime_ms"]
        .as_i64()
        .context("hc server status did not say how long herdr has been running")?;
    Ok(now - up / 1000)
}

/// What a save came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    Yes,
    /// The file is from before a stop and lists agents: it is what a restore
    /// needs, and what runs now is less.
    Kept,
    /// Automatic saving is turned off.
    Off,
    /// The last save is newer than the time between saves.
    NotDue,
}

impl Wrote {
    fn word(self) -> &'static str {
        match self {
            Wrote::Yes => "yes",
            Wrote::Kept => "kept",
            Wrote::Off => "off",
            Wrote::NotDue => "not_due",
        }
    }
}

/// What herdr and this machine say now, for an automatic save to go by.
struct Seen {
    now: i64,
    /// When herdr's core started.
    started: i64,
    /// The agent in each terminal: address and agent id.
    running: Vec<(String, String)>,
}

/// Is the file from before a stop, with agents that are not back yet? Both
/// must hold. The core started after the file was written: nothing else
/// ends every agent at once. And an agent in the file does not run where it
/// did: a core that was only restarted keeps its programs, and after a
/// restore by hand there is nothing left to bring back.
fn pending(old: Option<&Snapshot>, seen: &Seen) -> bool {
    old.is_some_and(|o| {
        seen.started >= o.saved_at
            && o.terminals.iter().any(|e| {
                !seen
                    .running
                    .contains(&(e.terminal.clone(), e.agent.clone()))
            })
    })
}

/// What an automatic save does now, `minutes` being the time between saves.
fn automatic(old: Option<&Snapshot>, seen: &Seen, minutes: u64) -> Wrote {
    if pending(old, seen) {
        Wrote::Kept
    } else if minutes == 0 {
        Wrote::Off
    } else if old.is_some_and(|o| seen.now - o.saved_at < minutes as i64 * 60) {
        Wrote::NotDue
    } else {
        Wrote::Yes
    }
}

/// The agent `pid` on `acc` in the terminal `term`, as a save writes it,
/// using a conversation already determined for `pid`. Its options are the
/// launch's as recorded: a resume follows the model (`as_resumed`).
pub(crate) fn entry_of_talk(
    term: &Terminal,
    pid: u32,
    acc: &Account,
    talk: &Talk,
) -> Result<Entry> {
    let (session, resume) = match talk {
        Talk::Open { id, resume } => (Some(id.clone()), resume.clone()),
        _ => (None, Vec::new()),
    };
    let cwd = sessions::details(pid)
        .cwd
        .map(|p| p.to_string_lossy().to_string())
        .or_else(|| term.cwd.clone());
    Ok(Entry {
        terminal: term.address.clone(),
        name: term.name.clone(),
        agent: acc.harness.id().to_string(),
        account: acc.key(),
        account_name: acc.title(),
        conversation: talk.word().to_string(),
        session,
        resume,
        options: herdr::recorded_options(acc.harness, pid)?,
        cwd,
        parent: term.parent.clone(),
        keep: term.keep,
        outlive: term.outlive,
        notify: term.notify,
        asleep: false,
        space: term.space.clone(),
        place: term.where_label.clone(),
    })
}

/// The agent `pid` on `acc` in the terminal `term`, as a save writes it.
pub(crate) fn entry_of(term: &Terminal, pid: u32, acc: &Account) -> Result<Entry> {
    let talk = sessions::talk(acc.harness, pid, &acc.config_dir());
    entry_of_talk(term, pid, acc, &talk)
}

/// A sleeping agent as a save writes it: what its sleeper holds, with the
/// terminal as herdr describes it now.
fn asleep_entry(term: &Terminal, held: &Entry) -> Entry {
    Entry {
        terminal: term.address.clone(),
        name: term.name.clone(),
        parent: term.parent.clone(),
        keep: term.keep,
        outlive: term.outlive,
        notify: term.notify,
        asleep: true,
        space: term.space.clone().or_else(|| held.space.clone()),
        place: term.where_label.clone().or_else(|| held.place.clone()),
        ..held.clone()
    }
}

/// Every agent in a herdr terminal, as it runs now, and every sleeping one.
pub(crate) fn taken(c: &Ctx) -> Result<Vec<(Entry, Option<String>)>> {
    let mut out: Vec<_> = herdr::in_terminals(c)
        .into_iter()
        .filter_map(|(address, pid, acc)| {
            // A terminal herdr no longer has: the agent is on its way out.
            let term = Terminal::get(&address).ok()?;
            Some(entry_of(&term, pid, acc).map(|entry| (entry, term.where_label)))
        })
        .collect::<Result<_>>()?;
    for (address, _, held) in herdr_sleep::sleepers() {
        if let Ok(term) = Terminal::get(&address) {
            out.push((asleep_entry(&term, &held), term.where_label));
        }
    }
    Ok(out)
}

/// What a save did.
pub struct Saved {
    /// The file as it is now; none when there is none.
    pub snapshot: Option<Snapshot>,
    pub wrote: Wrote,
}

/// An automatic save asked for because an agent started: it is due now,
/// unless saving is off or the file is what a restore needs.
fn changed_now(wrote: Wrote, changed: bool) -> Wrote {
    if changed && wrote == Wrote::NotDue {
        Wrote::Yes
    } else {
        wrote
    }
}

/// `changed`: an agent started, so an automatic save does not wait for the
/// time between saves.
fn save(c: &Ctx, auto: bool, changed: bool) -> Result<Saved> {
    let now = c.now.timestamp();
    // Asked also for a save by hand: it fails here when herdr is not running.
    let started = core_started(now)?;
    let old = read_snapshot(&file(false))?;
    let wrote = if auto {
        let seen = Seen {
            now,
            started,
            // A sleeping agent is back too: its sleeper holds its place.
            running: herdr::in_terminals(c)
                .into_iter()
                .map(|(address, _, acc)| (address, acc.harness.id().to_string()))
                .chain(
                    herdr_sleep::sleepers()
                        .into_iter()
                        .map(|(address, _, held)| (address, held.agent)),
                )
                .collect(),
        };
        changed_now(
            automatic(old.as_ref(), &seen, c.settings.herdr_save_minutes),
            changed,
        )
    } else {
        Wrote::Yes
    };
    if wrote != Wrote::Yes {
        return Ok(Saved {
            snapshot: old,
            wrote,
        });
    }
    let (terminals, locations): (Vec<_>, Vec<_>) = taken(c)?.into_iter().unzip();
    let snapshot = Snapshot {
        saved_at: now,
        terminals,
    };
    write_snapshot(old.as_ref(), &snapshot, !auto, started)?;
    record_sightings(snapshot.terminals.iter().zip(locations), now);
    Ok(Saved {
        snapshot: Some(snapshot),
        wrote,
    })
}

/// Note for the usage ledger which account each conversation runs on, and
/// where. Best effort: a save matters more.
fn record_sightings<'a>(seen: impl Iterator<Item = (&'a Entry, Option<String>)>, now: i64) {
    if let Err(error) = crate::usage::spaces::record(
        &paths::usage_dir(),
        seen.filter_map(|(entry, location)| {
            let session_id = entry.session.as_ref()?.clone();
            let (space, tab) = location
                .as_deref()
                .and_then(|label| label.split_once(" / "))
                .map_or((None, None), |(space, tab)| {
                    (Some(space.to_owned()), Some(tab.to_owned()))
                });
            Some(crate::usage::spaces::Sighting {
                agent: entry.agent.clone(),
                session_id,
                account: entry.account.clone(),
                space,
                tab,
                account_only: false,
                first_seen: now,
                last_seen: now,
            })
        }),
    ) {
        eprintln!("cswap: could not save usage locations: {error:#}");
    }
}

/// Write down in the last save how the agent in `t` runs now, after a launch
/// cswap made there (a switch, a restart, a wake): its account and the
/// conversation it is in, which is Claude's copy when Claude made one. Every
/// other entry, and when the save was made, stay as they are, so a save from
/// before a stop is still seen as one. Nothing when there is no save yet or
/// no agent cswap knows runs in `t`, and nothing unless the agent's own
/// files still name conversation `id`, which the launch learned: a guess, or
/// a moment when they name none, is never written over what the save knows.
pub(crate) fn note_running(c: &Ctx, t: &str, id: &str) -> Result<()> {
    herdr_closed::with_state_lock(|| {
        let Some(mut snapshot) = read_snapshot(&file(false))? else {
            return Ok(());
        };
        let term = Terminal::get(t)?;
        let live = sessions::scan(&c.reg);
        let Some((acc, pid)) = term
            .front
            .and_then(|pid| herdr::agent_in(&c.reg, &live, pid))
        else {
            return Ok(());
        };
        let entry = entry_of(&term, pid, acc)?;
        if entry.session.as_deref() != Some(id) {
            return Ok(());
        }
        put(&mut snapshot.terminals, entry.clone());
        fsx::write_json(&file(false), &snapshot)?;
        record_sightings(
            std::iter::once((&entry, term.where_label)),
            c.now.timestamp(),
        );
        Ok(())
    })
}

/// `entry` in place of every entry for its terminal, where the first was.
fn put(terminals: &mut Vec<Entry>, entry: Entry) {
    let address = entry.terminal.clone();
    let same = |e: &Entry| e.terminal == address;
    match terminals.iter().position(same) {
        Some(at) => {
            terminals[at] = entry;
            let mut i = 0;
            terminals.retain(|e| {
                let keep = i == at || !same(e);
                i += 1;
                keep
            });
        }
        None => terminals.push(entry),
    }
}

fn write_snapshot(
    old: Option<&Snapshot>,
    snapshot: &Snapshot,
    keep_prev: bool,
    started: i64,
) -> Result<()> {
    // A save by hand, or the one after a restore, replaces a file that may
    // list more than runs now: that one stays within reach.
    if keep_prev && old.is_some_and(|o| o.terminals != snapshot.terminals) {
        fsx::write_json(&file(true), &old)?;
    }
    // Agents that ended since the last save stay within reach as closed
    // ones. Best effort: a save matters more than that list.
    if let Err(err) = herdr_closed::carry(old, snapshot, started) {
        eprintln!("cswap: could not keep the closed agents: {err:#}");
    }
    fsx::write_json(&file(false), snapshot)
}

/// Merge restored entries into the live scan when their terminal is not yet
/// visible in `/proc` (e.g. a sleeper just launched by `hc run --bg`).
fn merge_restored(terminals: &mut Vec<Entry>, extra: Vec<Entry>) {
    for entry in extra {
        match terminals.iter_mut().find(|t| t.terminal == entry.terminal) {
            Some(seen)
                if seen.agent == entry.agent
                    && seen.session.is_none()
                    && entry.session.is_some() =>
            {
                // The process may be visible before its resumed session is.
                seen.session = entry.session;
                seen.conversation = entry.conversation;
                seen.resume = entry.resume;
            }
            Some(_) => {}
            None => terminals.push(entry),
        }
    }
}

/// Save after a restore, reloading live processes and merging in every agent
/// or sleeper that this restore just launched. The caller holds the state lock.
pub(crate) fn save_after_restore(done: &[Outcome], how: How) -> Result<()> {
    let c = Ctx::load()?;
    let now = c.now.timestamp();
    let started = core_started(now)?;
    let old = read_snapshot(&file(false))?;
    let mut terminals: Vec<_> = taken(&c)?.into_iter().map(|(entry, _)| entry).collect();
    let extra = done.iter().filter_map(|o| restored_entry(o, how)).collect();
    merge_restored(&mut terminals, extra);
    let snapshot = Snapshot {
        saved_at: now,
        terminals,
    };
    write_snapshot(old.as_ref(), &snapshot, true, started)
}

/// The entry of an agent a restore brought back, where it runs now; none
/// when it did not come back.
fn restored_entry(o: &Outcome, how: How) -> Option<Entry> {
    let address = match &o.did {
        Did::Typed { started: true } => o.entry.terminal.clone(),
        Did::Run { address } if !address.is_empty() => address.clone(),
        _ => return None,
    };
    let asleep = how.asleep || o.entry.asleep;
    Some(match Terminal::get(&address) {
        Ok(term) if asleep => asleep_entry(&term, &o.entry),
        Ok(term) => Entry {
            terminal: term.address,
            name: term.name,
            parent: term.parent,
            keep: term.keep,
            outlive: term.outlive,
            notify: term.notify,
            asleep: false,
            space: term.space.or_else(|| o.entry.space.clone()),
            place: term.where_label.or_else(|| o.entry.place.clone()),
            ..o.entry.clone()
        },
        Err(_) => Entry {
            terminal: address,
            parent: o.parent.clone(),
            asleep,
            ..o.entry.clone()
        },
    })
}

/// After a restore that does not save (some agents named, or the save
/// before used): each agent that came back takes the place of its own entry
/// in the last save, the one with the terminal, agent and conversation it
/// was saved with. No other entry changes, nor when the save was made, nor
/// the save before. The caller holds the state lock.
fn note_restored(done: &[Outcome], how: How) -> Result<()> {
    let Some(mut snapshot) = read_snapshot(&file(false))? else {
        return Ok(());
    };
    if !note_restored_in(&mut snapshot.terminals, done, |o| restored_entry(o, how)) {
        return Ok(());
    }
    fsx::write_json(&file(false), &snapshot)
}

/// [`note_restored`] on a list: true when an entry changed.
fn note_restored_in(
    terminals: &mut Vec<Entry>,
    done: &[Outcome],
    entry_of: impl Fn(&Outcome) -> Option<Entry>,
) -> bool {
    let mut changed = false;
    for o in done {
        let Some(entry) = entry_of(o) else {
            continue;
        };
        let own = |e: &Entry| {
            e.terminal == o.saved.terminal
                && e.agent == o.saved.agent
                && e.session == o.saved.session
        };
        let Some(at) = terminals.iter().position(own) else {
            continue;
        };
        changed = true;
        let address = entry.terminal.clone();
        terminals[at] = entry;
        let mut i = 0;
        terminals.retain(|e| {
            let keep = i == at || e.terminal != address;
            i += 1;
            keep
        });
    }
    changed
}

/// `e` resuming conversation `id`, which its agent's files named after the
/// launch (Claude's copy of the one saved).
fn resuming(e: &Entry, id: &str) -> Entry {
    let old = e.session.as_deref();
    let resume = if e.agent == Harness::Claude.id() || e.resume.is_empty() {
        vec!["--resume".to_string(), id.to_string()]
    } else {
        e.resume
            .iter()
            .map(|a| {
                if Some(a.as_str()) == old {
                    id.to_string()
                } else {
                    a.clone()
                }
            })
            .collect()
    };
    Entry {
        conversation: "open".to_string(),
        session: Some(id.to_string()),
        resume,
        ..e.clone()
    }
}

/// How a restore is to go about it.
#[derive(Debug, Clone, Copy, Default)]
pub struct How {
    pub dry_run: bool,
    pub fresh: bool,
    pub previous: bool,
    /// Every agent comes back as a sleeper, not running.
    pub asleep: bool,
}

/// What became of one saved agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// Typed into the shell of its own terminal.
    Typed { started: bool },
    /// Its terminal was gone, and a new one was started.
    Run { address: String },
    /// Left alone, and why. Nothing is wrong.
    Skipped(String),
    /// It should have come back and did not.
    Failed(String),
}

pub struct Outcome {
    /// What it was restored as: on the account that owns its conversation,
    /// resuming the conversation it runs now when its files named one.
    pub entry: Entry,
    /// The entry as the save had it.
    pub saved: Entry,
    pub did: Did,
    /// The parent's address when this launch was attempted.
    pub parent: Option<String>,
    /// What was typed, or the `hc run` that was given.
    pub line: String,
    /// The line that starts it by hand, in a shell of your own.
    pub manual: String,
    /// Claude asks something cswap left to a person.
    pub note: Option<String>,
}

/// `e` as it resumes without Claude's account question: on the account that
/// owns its conversation, when Claude binds the conversation to an account
/// other than the one saved and cswap has that one signed in. Otherwise as
/// it is: Claude does not ask, or cswap cannot tell, and the guard answers.
pub(crate) fn on_owner(c: &Ctx, e: &Entry) -> Entry {
    on_owner_in(&c.reg, e, |a| c.signed_in(a))
}

/// `on_owner` for a caller without a `Ctx`, such as a sleeper waking:
/// `usable` says which accounts can start an agent now.
pub(crate) fn on_owner_in(reg: &Registry, e: &Entry, usable: impl Fn(&Account) -> bool) -> Entry {
    let owner = e
        .session
        .as_deref()
        .filter(|_| e.agent == Harness::Claude.id())
        .and_then(|id| match reg.get(&e.account) {
            Some(saved) => claude_owner::owner_instead(reg, id, saved, &usable),
            // The saved account is gone; the owner may not be.
            None => claude_owner::owner(reg, id)
                .filter(|o| o.bound)
                .and_then(|o| {
                    claude_owner::accounts_of(reg, &o)
                        .into_iter()
                        .find(|a| usable(a) && crate::access::may_auto_pick(a))
                }),
        });
    match owner {
        Some(acc) => Entry {
            account: acc.key(),
            account_name: acc.title(),
            ..e.clone()
        },
        None => e.clone(),
    }
}

/// `e` as it resumes: on the account that owns its conversation
/// ([`on_owner`]), and on the model its conversation last ran on
/// ([`following_model`]).
pub(crate) fn as_resumed(c: &Ctx, e: &Entry) -> Entry {
    as_resumed_in(&c.reg, e, |a| c.signed_in(a))
}

/// [`as_resumed`] for a caller without a `Ctx`, as [`on_owner_in`].
pub(crate) fn as_resumed_in(reg: &Registry, e: &Entry, usable: impl Fn(&Account) -> bool) -> Entry {
    following_model(reg, &on_owner_in(reg, e, usable))
}

/// `e` with the model its conversation last ran on, which a `/model` in
/// the conversation may have changed since the launch its options are
/// from. Only a recorded model option changes; the save keeps the launch's.
/// As it is when its account is gone or the agent's files name no model.
pub(crate) fn following_model(reg: &Registry, e: &Entry) -> Entry {
    let Some(acc) = reg.get(&e.account) else {
        return e.clone();
    };
    Entry {
        options: last_model::follow(reg, acc, e.session.as_deref(), &e.options),
        ..e.clone()
    }
}

/// Watch the launch of `e` on `acc` for Claude's account question? Not when
/// Claude is sure not to ask: the transcript binds the conversation to `acc`.
fn may_ask(c: &Ctx, e: &Entry, acc: &Account) -> bool {
    acc.harness == Harness::Claude
        && e.session
            .as_deref()
            .is_some_and(|id| !claude_owner::bound_to(&c.reg, id, acc))
}

/// The line a person can paste into a shell to start the agent of `e`.
pub(crate) fn manual_line(c: &Ctx, e: &Entry) -> String {
    let selector = c
        .reg
        .get(&e.account)
        .map_or_else(|| e.account.clone(), herdr::selector);
    let launch = quoted(&launch_words(e, &selector));
    match &e.cwd {
        Some(cwd) => format!("cd {} && {launch}", herdr::quote(cwd)),
        None => launch,
    }
}

/// The entries with every parent before its children, in their saved order
/// otherwise. A parent that is not in the list counts as there.
pub(crate) fn parents_first(entries: &[Entry]) -> Vec<&Entry> {
    let mut out: Vec<&Entry> = Vec::new();
    let mut left: Vec<&Entry> = entries.iter().collect();
    while !left.is_empty() {
        let waits = |e: &Entry, left: &[&Entry]| {
            e.parent.as_ref().is_some_and(|p| {
                left.iter()
                    .any(|l| &l.terminal == p && l.terminal != e.terminal)
            })
        };
        let (ready, rest): (Vec<&Entry>, Vec<&Entry>) = left.iter().partition(|e| !waits(e, &left));
        // Parents in a ring: herdr makes none, but a file can say anything.
        if ready.is_empty() {
            out.extend(rest);
            break;
        }
        out.extend(ready);
        left = rest;
    }
    out
}

/// The words that start the agent of `e` on `selector`.
pub(crate) fn launch_words(e: &Entry, selector: &str) -> Vec<String> {
    let mut words = vec![
        "cswap".to_string(),
        e.agent.clone(),
        format!("--cswap={selector}"),
    ];
    words.extend(e.options.iter().cloned());
    words.extend(e.resume.iter().cloned());
    words
}

pub(crate) fn quoted(words: &[String]) -> String {
    words
        .iter()
        .map(|w| herdr::quote(w))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) enum Destination<'a> {
    /// Reuse the saved terminal when available. The parent may be gone.
    Saved(Option<&'a str>),
    /// Reopen into a new terminal. A supplied parent must be present.
    Closed(Option<&'a str>),
}

/// Bring one saved agent back: what became of it, what was typed or run,
/// and what Claude asks that cswap left to a person. `e` is resumed on the
/// account it names; `on_owner` picks the account first.
pub(crate) fn restore_one(c: &Ctx, e: &Entry, destination: Destination<'_>, how: How) -> Restored {
    let mut learned = None;
    let (did, line, note) = launch_saved(c, e, destination, how, &mut learned);
    Restored {
        did,
        line,
        note,
        learned,
    }
}

/// What came of [`restore_one`].
pub(crate) struct Restored {
    pub(crate) did: Did,
    pub(crate) line: String,
    pub(crate) note: Option<String>,
    /// The conversation it runs, as its files named it once it ran or once
    /// it ran another one than `e` resumed (Claude's copy).
    pub(crate) learned: Option<String>,
}

impl Restored {
    /// `e` as it came back.
    pub(crate) fn entry(&self, e: &Entry) -> Entry {
        match &self.learned {
            Some(id) => resuming(e, id),
            None => e.clone(),
        }
    }
}

fn launch_saved(
    c: &Ctx,
    e: &Entry,
    destination: Destination<'_>,
    how: How,
    learned: &mut Option<String>,
) -> (Did, String, Option<String>) {
    let skip = |why: String| (Did::Skipped(why), String::new(), None);
    let Some(acc) = Harness::from_id(&e.agent).and_then(|_| c.reg.get(&e.account)) else {
        return skip(format!("the account {} is gone", e.account_name));
    };
    // Skipped, not dropped: the save keeps it for when it is enabled again.
    if !crate::access::may_launch(acc) {
        return skip(crate::access::refusal(acc));
    }
    if !c.signed_in(acc) {
        return skip(format!("{} is not signed in", acc.title()));
    }
    if e.conversation == "unknown" && !how.fresh {
        return skip(
            "its conversation was not known when it was saved: `--fresh` starts a new one"
                .to_string(),
        );
    }
    if let Some(cwd) = e.cwd.as_deref().filter(|d| !Path::new(d).is_dir()) {
        return skip(format!("its folder is gone: {cwd}"));
    }
    let asleep = how.asleep || e.asleep;
    if asleep && !cfg!(target_os = "linux") {
        return skip("sleeping agents are supported on Linux only".to_string());
    }
    let words = if asleep {
        match herdr_sleep::sleeper_words(&Entry {
            asleep: true,
            ..e.clone()
        }) {
            Ok(words) => words,
            Err(err) => return (Did::Failed(err.to_string()), String::new(), None),
        }
    } else {
        launch_words(e, &herdr::selector(acc))
    };

    // Its own terminal is there: the agent goes back into it.
    if let Some(term) = matches!(destination, Destination::Saved(_))
        .then(|| Terminal::get(&e.terminal).ok().filter(|t| t.live))
        .flatten()
    {
        if let Some((there, _)) = term.front.and_then(|pid| herdr::agent_of(c, pid)) {
            return skip(format!("{} already runs there", there.harness.name()));
        }
        if herdr_sleep::sleeper_entry(&term.front_argv).is_some() {
            return skip(format!(
                "it is asleep there: `cswap herdr wake {}` wakes it",
                term.address
            ));
        }
        if !term.front_shell {
            return skip("another program is running there".to_string());
        }
        let line = if asleep {
            quoted(&words)
        } else {
            manual_line(c, e)
        };
        if how.dry_run {
            return (Did::Typed { started: false }, line, None);
        }
        if asleep {
            let did = match herdr::launch_until(&term.address, &line, true, herdr_sleep::is_sleeper)
            {
                Ok(started) => Did::Typed { started },
                Err(e) => Did::Failed(e.to_string()),
            };
            return (did, line, None);
        }
        // A label left by a sleeper that ended with herdr's stop.
        if term.asleep_label {
            herdr_sleep::unmark(&term.address);
        }
        let key = acc.key();
        let watch = may_ask(c, e, acc);
        let before = watch
            .then(|| herdr_guard::snapshot(&term.address))
            .flatten();
        return match herdr::launch(c, &term.address, &line, &key, true) {
            Ok(started) if watch => {
                let landed = herdr::land(
                    c,
                    &term.address,
                    &key,
                    before,
                    started,
                    e.session.as_deref(),
                );
                *learned = landed.to_write(e.session.as_deref()).map(str::to_string);
                (
                    Did::Typed {
                        started: landed.started,
                    },
                    line,
                    landed.note,
                )
            }
            Ok(started) => (Did::Typed { started }, line, None),
            Err(e) => (Did::Failed(e.to_string()), line, None),
        };
    }

    // It is gone: a new terminal, under the parent it had if that is there.
    let mut name = e.name.as_deref();
    if let Some(taken) = name.filter(|name| Terminal::get(name).is_ok_and(|t| t.live)) {
        if matches!(destination, Destination::Saved(_)) {
            return skip(format!("a terminal named {taken} is running"));
        }
        name = None;
    }
    let mut args: Vec<String> = ["run", "--bg", "--json"].map(String::from).to_vec();
    let mut flag = |name: &str, value: Option<&str>| {
        args.push(name.to_string());
        args.extend(value.map(str::to_string));
    };
    if let Some(name) = name {
        flag("--name", Some(name));
    }
    if let Some(cwd) = &e.cwd {
        flag("--cwd", Some(cwd));
    }
    let parent = match destination {
        Destination::Saved(parent) => parent.filter(|p| Terminal::get(p).is_ok_and(|t| t.live)),
        Destination::Closed(parent) => parent,
    };
    match parent {
        Some(p) => flag("--parent", Some(p)),
        // Without this it would become a child of whoever runs the restore.
        None => flag("--no-parent", None),
    }
    if e.outlive && parent.is_some() {
        flag("--outlive-parent", None);
    }
    if e.keep {
        flag("--keep", None);
    }
    if !e.notify {
        flag("--no-notify", None);
    }
    args.extend(words);
    let line = format!("hc {}", quoted(&args));
    if how.dry_run {
        return (
            Did::Run {
                address: String::new(),
            },
            line,
            None,
        );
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
            None => {
                let why = "hc run did not say which terminal it started".to_string();
                return (Did::Failed(why), line, None);
            }
        },
        Err(e) => return (Did::Failed(e.to_string()), line, None),
    };
    // A new terminal showed nothing before the launch, so a question on it
    // came after.
    let note = (!asleep && may_ask(c, e, acc))
        .then(|| {
            let key = acc.key();
            let started = herdr::wait_for(&address, Duration::from_secs(15), |_| {
                herdr::runs_on(c, &address, &key)
            })
            .unwrap_or(false);
            let landed = herdr::land(
                c,
                &address,
                &key,
                Some(String::new()),
                started,
                e.session.as_deref(),
            );
            *learned = landed.to_write(e.session.as_deref()).map(str::to_string);
            landed.note
        })
        .flatten();
    (Did::Run { address }, line, note)
}

/// Bring the saved agents back. `only` picks some by address or name.
fn restore(c: &Ctx, only: &[String], how: How) -> Result<(Snapshot, Vec<Outcome>)> {
    if how.asleep && !cfg!(target_os = "linux") {
        bail!("herdr restore --asleep is supported on Linux only: cswap needs /proc to track sleeping agents");
    }
    let path = file(how.previous);
    let snapshot = read_snapshot(&path)?.with_context(|| {
        format!(
            "nothing is saved in {}: `cswap herdr save` writes it while the agents run",
            path.display()
        )
    })?;
    // Fails here when herdr is not running, before anything is tried.
    core_started(c.now.timestamp())?;
    let picked = |e: &Entry| {
        only.is_empty()
            || only
                .iter()
                .any(|o| *o == e.terminal || Some(o) == e.name.as_ref())
    };
    if let Some(missing) = only.iter().find(|o| {
        !snapshot
            .terminals
            .iter()
            .any(|e| **o == e.terminal || Some(*o) == e.name.as_ref())
    }) {
        bail!("{missing} is not in the save");
    }
    let mut moved: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for e in parents_first(&snapshot.terminals) {
        if !picked(e) {
            continue;
        }
        let parent = e.parent.as_ref().map(|p| moved.get(p).unwrap_or(p).clone());
        let saved = e.clone();
        let e = &as_resumed(c, e);
        let r = restore_one(c, e, Destination::Saved(parent.as_deref()), how);
        if let Did::Run { address } = &r.did {
            if !address.is_empty() {
                moved.insert(e.terminal.clone(), address.clone());
            }
        }
        out.push(Outcome {
            manual: manual_line(c, e),
            entry: r.entry(e),
            saved,
            parent,
            did: r.did,
            line: r.line,
            note: r.note,
        });
    }
    Ok((snapshot, out))
}

// ------------------------------------------------------------------- commands

fn ago(c: &Ctx, at: i64) -> String {
    let secs = (c.now.timestamp() - at).max(0);
    match secs {
        0..=89 => "just now".to_string(),
        90..=5399 => format!("{} min ago", (secs + 30) / 60),
        5400..=172_799 => format!("{} h ago", (secs + 1800) / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

/// The agent's name as a person knows it.
fn agent_name(e: &Entry) -> String {
    Harness::from_id(&e.agent).map_or_else(|| e.agent.clone(), |h| h.name().to_string())
}

/// `t107 build-r1`, or the address alone.
fn called(e: &Entry) -> String {
    match &e.name {
        Some(name) => format!("{} {name}", e.terminal),
        None => e.terminal.clone(),
    }
}

/// `cswap herdr save`.
pub fn save_cmd(auto: bool, changed: bool, as_json: bool) -> Result<()> {
    let (c, s) = herdr_closed::with_state_lock(|| {
        let c = Ctx::load()?;
        let s = save(&c, auto || changed, changed)?;
        Ok((c, s))
    })?;
    let terminals = s.snapshot.as_ref().map_or(&[][..], |f| &f.terminals);
    let saved_at = s.snapshot.as_ref().map(|f| f.saved_at);
    if as_json {
        let v = json!({
            "file": file(false),
            "wrote": s.wrote.word(),
            // Agents from before a stop that a restore would bring back.
            "pending": s.wrote == Wrote::Kept,
            "every_minutes": c.settings.herdr_save_minutes,
            // Read here too, so the layout's timer needs no second call.
            "sleep": herdr_sleep::policy_json(&c.settings),
            "saved_at": saved_at,
            "now": c.now.timestamp(),
            "agents": terminals.len(),
            "terminals": terminals,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    let n = terminals.len();
    let agents = if n == 1 {
        "1 agent".to_string()
    } else {
        format!("{n} agents")
    };
    let when = saved_at.map_or_else(|| "never".to_string(), |at| ago(&c, at));
    match s.wrote {
        Wrote::Yes => println!("Saved {agents} in {}.", file(false).display()),
        Wrote::Kept => {
            println!(
                "Left the save of {agents} from {when} as it is: herdr was stopped since, and \
                 they are not back yet."
            );
            println!(
                "{}",
                c.p.dim("`cswap herdr restore` brings them back; `cswap herdr save` without --auto saves what runs now.")
            );
            return Ok(());
        }
        Wrote::Off => {
            println!("Automatic saving is off. Last save: {when}.");
            return Ok(());
        }
        Wrote::NotDue => {
            println!(
                "Not due: the last save is from {when}, and cswap saves every {} min.",
                c.settings.herdr_save_minutes
            );
            return Ok(());
        }
    }
    for e in terminals {
        let talk = match (&e.session, e.conversation.as_str()) {
            (Some(id), _) => format!("conversation {id}"),
            (None, "fresh") => "nothing said yet".to_string(),
            _ => "conversation not known".to_string(),
        };
        println!(
            "{}  {} on {} · {}",
            c.p.bold(&format!("{:<6}", e.terminal)),
            agent_name(e),
            e.account_name,
            c.p.dim(&talk)
        );
    }
    Ok(())
}

/// `cswap herdr restore`. False when an agent should have come back and did
/// not.
pub fn restore_cmd(only: &[String], how: How, as_json: bool) -> Result<bool> {
    let (c, (snapshot, done)) = herdr_closed::with_state_lock(|| {
        let c = Ctx::load()?;
        let result = restore(&c, only, how)?;
        // Keep the restored save as the previous one, and include agents
        // just launched that are not yet visible in the process scan.
        if !how.dry_run && only.is_empty() && !how.previous {
            save_after_restore(&result.1, how)?;
        } else if !how.dry_run {
            note_restored(&result.1, how)?;
        }
        Ok((c, result))
    })?;
    let failed = |d: &Did| matches!(d, Did::Failed(_) | Did::Typed { started: false });
    let ok = how.dry_run || !done.iter().any(|o| failed(&o.did));
    if as_json {
        let rows: Vec<Value> = done
            .iter()
            .map(|o| {
                let (what, note, address, started) = match &o.did {
                    Did::Typed { started } => (
                        "typed",
                        None,
                        Some(o.entry.terminal.clone()),
                        Some(*started),
                    ),
                    Did::Run { address } => (
                        "run",
                        None,
                        Some(address.clone()).filter(|a| !a.is_empty()),
                        None,
                    ),
                    Did::Skipped(why) => ("skipped", Some(why.clone()), None, None),
                    Did::Failed(why) => ("failed", Some(why.clone()), None, None),
                };
                json!({
                    "terminal": o.entry.terminal,
                    "name": o.entry.name,
                    "agent": o.entry.agent,
                    "agent_name": agent_name(&o.entry),
                    "account": o.entry.account_name,
                    "session": o.entry.session,
                    "did": what,
                    "asleep": how.asleep || o.entry.asleep,
                    "now": address,
                    "started": started,
                    "why": note,
                    // Claude asks something cswap left to a person.
                    "note": o.note,
                    "line": o.line,
                    "manual": o.manual,
                    "cwd": o.entry.cwd,
                })
            })
            .collect();
        let v = json!({
            "saved_at": snapshot.saved_at,
            "now": c.now.timestamp(),
            "dry_run": how.dry_run,
            "previous": how.previous,
            "asleep": how.asleep,
            "ok": ok,
            "terminals": rows,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(ok);
    }
    println!(
        "{} from the save of {}:",
        if how.dry_run {
            "What a restore would do"
        } else {
            "Restored"
        },
        ago(&c, snapshot.saved_at)
    );
    let wide = done
        .iter()
        .map(|o| called(&o.entry).len())
        .max()
        .unwrap_or(0);
    for o in &done {
        let e = &o.entry;
        let who = format!(
            "{} on {}{}",
            agent_name(e),
            e.account_name,
            if how.asleep || e.asleep {
                ", asleep"
            } else {
                ""
            }
        );
        let talk = match &e.session {
            Some(_) => "same conversation",
            None => "new conversation",
        };
        let what = match &o.did {
            Did::Typed { .. } if how.dry_run => format!("{who}: start it in its terminal, {talk}"),
            Did::Run { .. } if how.dry_run => format!("{who}: start a new terminal for it, {talk}"),
            Did::Typed { started: true } => format!("{who}, {talk}"),
            Did::Typed { started: false } => c.p.warn(&format!(
                "{who}: the launch was typed, but the agent is not seen running yet: look at the terminal"
            )),
            Did::Run { address } => format!("{who}, {talk}, now {address}"),
            Did::Skipped(why) => c.p.dim(&format!("left alone: {why}")),
            Did::Failed(why) => c.p.warn(&format!("{who}: not started: {why}")),
        };
        println!("{}  {what}", c.p.bold(&format!("{:<wide$}", called(e))));
        if let Some(note) = &o.note {
            println!("{:<wide$}  {}", "", c.p.warn(&format!("{note}.")));
        }
        // By hand: the same line works in any shell of your own.
        if how.dry_run {
            let line = if o.line.is_empty() {
                &o.manual
            } else {
                &o.line
            };
            println!("{:<wide$}  {}", "", c.p.dim(line));
        }
    }
    if done.is_empty() {
        println!("{}", c.p.dim("The save lists no agent."));
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sleeper's payload or a save names an account; the conversation is
    /// bound to another one. It resumes on the owner, keeping all else; a
    /// gone saved account does not stop that, and an owner that cannot be
    /// used leaves the entry as it is.
    #[test]
    fn an_entry_resumes_on_the_account_its_conversation_is_bound_to() {
        let sb = crate::testutil::Sandbox::new();
        let id = "32efd4c2-3347-4240-a60a-61b639bc1ece";
        let uuid = "81e436b5-0000-4000-8000-000000000002";
        let native = sb.native(Harness::Claude);
        let work = crate::manage::create(Harness::Claude, "work").unwrap();
        work.clone()
            .update(|m| m.identity.account_id = Some(uuid.into()))
            .unwrap();
        let dir = native.join("projects/-home-me-code");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(format!("{id}.jsonl")),
            format!(
                r#"{{"type":"session-owner","accountUuid":"{uuid}","organizationUuid":"o","via":"login","sessionId":"{id}"}}"#
            ),
        )
        .unwrap();
        let reg = Registry::load().unwrap();
        let saved = Entry {
            account: "claude-0".into(),
            account_name: "root".into(),
            session: Some(id.into()),
            resume: vec!["--resume".into(), id.into()],
            asleep: true,
            ..entry("t7", None)
        };
        let all = |_: &Account| true;
        let moved = on_owner_in(&reg, &saved, all);
        assert_eq!(
            (moved.account.as_str(), moved.account_name.as_str()),
            ("claude-1", "work")
        );
        assert_eq!(
            moved,
            Entry {
                account: "claude-1".into(),
                account_name: "work".into(),
                ..saved.clone()
            }
        );
        let gone = Entry {
            account: "claude-9".into(),
            ..saved.clone()
        };
        assert_eq!(on_owner_in(&reg, &gone, all).account, "claude-1");
        assert_eq!(on_owner_in(&reg, &saved, |_: &Account| false), saved);
        // Codex keeps no owner: as it is.
        let codex = Entry {
            agent: "codex".into(),
            ..saved.clone()
        };
        assert_eq!(on_owner_in(&reg, &codex, all), codex);
        // A disabled owner is passed over, saved account gone or not.
        let mut off = reg.get("claude-1").unwrap().clone();
        crate::manage::set_enabled(&mut off, false).unwrap();
        let reg = Registry::load().unwrap();
        assert_eq!(on_owner_in(&reg, &saved, all), saved);
        assert_eq!(on_owner_in(&reg, &gone, all), gone);
    }

    /// A restore or a reopen passes over a disabled account with its
    /// reason, and the save keeps it, asleep or not.
    #[test]
    fn a_saved_agent_on_a_disabled_account_is_skipped_with_the_refusal() {
        let sb = crate::testutil::Sandbox::new();
        sb.native(Harness::Claude);
        let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
        sb.login(&work);
        crate::manage::set_enabled(&mut work, false).unwrap();
        let c = Ctx::load().unwrap();
        let refusal =
            "claude-1 (work) is disabled. Enable it in the dashboard or run: cswap enable claude-1";
        for asleep in [false, true] {
            let how = How {
                dry_run: false,
                fresh: false,
                previous: false,
                asleep,
            };
            for destination in [Destination::Saved(None), Destination::Closed(None)] {
                let r = restore_one(&c, &entry("t7", None), destination, how);
                assert_eq!(r.did, Did::Skipped(refusal.into()));
                assert!(r.line.is_empty());
            }
        }
    }

    /// A launch's entry takes the place of its terminal's, and leaves no
    /// twin behind.
    #[test]
    fn an_entry_written_after_a_launch_replaces_its_old_one_in_place() {
        let mut list = vec![
            entry("t1", None),
            entry("t7", None),
            entry("t9", None),
            entry("t7", None),
        ];
        let moved = Entry {
            session: Some("copy".into()),
            ..entry("t7", None)
        };
        put(&mut list, moved.clone());
        let order: Vec<&str> = list.iter().map(|e| e.terminal.as_str()).collect();
        assert_eq!(order, ["t1", "t7", "t9"]);
        assert_eq!(list[1], moved);
        // Not in the save: added at the end.
        put(&mut list, entry("t3", None));
        assert_eq!(list.len(), 4);
    }

    /// A restore that does not save puts each agent that came back in place
    /// of its own entry only: the one with its terminal, agent and
    /// conversation. Another agent that took the same address keeps its
    /// entry, and a twin under the new address goes.
    #[test]
    fn a_restore_that_does_not_save_changes_only_the_entries_it_restored() {
        let ours = entry("t7", None);
        let other = Entry {
            session: Some("other".into()),
            ..entry("t7", None)
        };
        let outcome = |saved: &Entry, did: Did| Outcome {
            entry: saved.clone(),
            saved: saved.clone(),
            did,
            parent: None,
            line: String::new(),
            manual: String::new(),
            note: None,
        };
        // Came back in a new terminal t2a, in Claude's copy, on its owner.
        let back = |o: &Outcome| {
            (!matches!(o.did, Did::Skipped(_))).then(|| Entry {
                terminal: "t2a".into(),
                account: "claude-2".into(),
                ..resuming(&o.saved, "copy")
            })
        };
        let mut list = vec![entry("t1", None), ours.clone(), entry("t2a", None)];
        let done = [outcome(
            &ours,
            Did::Run {
                address: "t2a".into(),
            },
        )];
        assert!(note_restored_in(&mut list, &done, back));
        assert_eq!(list.len(), 2);
        assert_eq!(list[0], entry("t1", None));
        assert_eq!(list[1].terminal, "t2a");
        assert_eq!(list[1].session.as_deref(), Some("copy"));
        assert_eq!(list[1].resume, ["--resume", "copy"]);
        assert_eq!(list[1].account, "claude-2");
        // The save has another agent at t7 now: nothing changes.
        let mut list = vec![other.clone()];
        assert!(!note_restored_in(&mut list, &done, back));
        assert_eq!(list, [other]);
        // An agent that did not come back changes nothing.
        let mut list = vec![ours.clone()];
        let skipped = [outcome(&ours, Did::Skipped("gone".into()))];
        assert!(!note_restored_in(&mut list, &skipped, back));
        assert_eq!(list, [ours]);
    }

    fn entry(terminal: &str, parent: Option<&str>) -> Entry {
        Entry {
            terminal: terminal.to_string(),
            name: None,
            agent: "claude".to_string(),
            account: "claude-1".to_string(),
            account_name: "work".to_string(),
            conversation: "open".to_string(),
            session: Some("abc".to_string()),
            resume: vec!["--resume".to_string(), "abc".to_string()],
            options: vec!["--model".to_string(), "opus".to_string()],
            cwd: None,
            parent: parent.map(str::to_string),
            keep: false,
            outlive: true,
            notify: true,
            asleep: false,
            space: None,
            place: None,
        }
    }

    #[test]
    fn merge_restored_keeps_sleepers_not_yet_seen_by_proc_scan() {
        let mut live = vec![entry("t1", None)];
        let mut r1 = entry("t1", None);
        r1.asleep = true;
        let mut r2 = entry("t9", Some("t1"));
        r2.asleep = true;
        merge_restored(&mut live, vec![r1, r2.clone()]);
        assert_eq!(live.len(), 2);
        assert_eq!(live[0].terminal, "t1");
        assert!(!live[0].asleep, "already-seen live entry is kept");
        assert_eq!(live[1], r2);
    }

    #[test]
    fn merge_restored_keeps_the_session_until_the_live_process_reports_it() {
        let resumed = entry("t9", None);
        let mut seen = resumed.clone();
        seen.session = None;
        seen.conversation = "unknown".into();
        seen.resume.clear();
        let mut live = vec![seen];
        merge_restored(&mut live, vec![resumed.clone()]);
        assert_eq!(live, [resumed]);
    }

    /// A file written at second 1000.
    fn snap(terminals: Vec<Entry>) -> Snapshot {
        Snapshot {
            saved_at: 1000,
            terminals,
        }
    }

    /// Herdr's core started at `started`, and Claude Code runs in `running`.
    fn seen(now: i64, started: i64, running: &[&str]) -> Seen {
        Seen {
            now,
            started,
            running: running
                .iter()
                .map(|t| (t.to_string(), "claude".to_string()))
                .collect(),
        }
    }

    #[test]
    fn an_automatic_save_keeps_the_list_from_before_a_stop() {
        let full = snap(vec![entry("t1", None), entry("t2", Some("t1"))]);
        // herdr started after the save and an agent is not back: kept, with
        // the timer off too, and however old the file is.
        assert_eq!(
            automatic(Some(&full), &seen(99_999, 2000, &["t1"]), 10),
            Wrote::Kept
        );
        assert_eq!(
            automatic(Some(&full), &seen(99_999, 2000, &[]), 0),
            Wrote::Kept
        );
        // Everything is back, by a restore or by hand: saving goes on.
        assert_eq!(
            automatic(Some(&full), &seen(99_999, 2000, &["t1", "t2"]), 10),
            Wrote::Yes
        );
        // Nothing worth keeping.
        assert_eq!(
            automatic(Some(&snap(vec![])), &seen(99_999, 2000, &[]), 10),
            Wrote::Yes
        );
        assert_eq!(automatic(None, &seen(99_999, 2000, &[]), 10), Wrote::Yes);
    }

    /// Saving once stopped for good: a file that only looked like one from
    /// before a stop was never written over.
    #[test]
    fn an_agent_that_left_does_not_stop_the_saving() {
        let full = snap(vec![entry("t1", None), entry("t2", Some("t1"))]);
        // The same core as at the save: t2 just ended.
        assert_eq!(
            automatic(Some(&full), &seen(1600, 500, &["t1"]), 10),
            Wrote::Yes
        );
        assert_eq!(
            automatic(Some(&full), &seen(1600, 500, &[]), 10),
            Wrote::Yes
        );
    }

    #[test]
    fn an_automatic_save_waits_for_the_time_between_saves() {
        let full = snap(vec![entry("t1", None)]);
        let at = |now| seen(now, 500, &["t1"]);
        assert_eq!(automatic(Some(&full), &at(1599), 10), Wrote::NotDue);
        // An agent that just started is saved at once, but never over a
        // save a restore needs, nor with saving off.
        assert_eq!(changed_now(Wrote::NotDue, true), Wrote::Yes);
        assert_eq!(changed_now(Wrote::NotDue, false), Wrote::NotDue);
        assert_eq!(changed_now(Wrote::Kept, true), Wrote::Kept);
        assert_eq!(changed_now(Wrote::Off, true), Wrote::Off);
        assert_eq!(automatic(Some(&full), &at(1600), 10), Wrote::Yes);
        assert_eq!(automatic(Some(&full), &at(1060), 1), Wrote::Yes);
        // Turned off: only a save by hand writes.
        assert_eq!(automatic(Some(&full), &at(99_999), 0), Wrote::Off);
        assert_eq!(automatic(None, &at(0), 0), Wrote::Off);
    }

    #[test]
    fn a_parent_is_restored_before_its_children() {
        let all = [
            entry("t3", Some("t2")),
            entry("t2", Some("t1")),
            entry("t1", None),
            // Its parent is not in the save.
            entry("t4", Some("t9")),
        ];
        let order: Vec<&str> = parents_first(&all)
            .iter()
            .map(|e| e.terminal.as_str())
            .collect();
        assert_eq!(order, ["t1", "t4", "t2", "t3"]);
        // A ring ends, with everything in it.
        let ring = [entry("t1", Some("t2")), entry("t2", Some("t1"))];
        assert_eq!(parents_first(&ring).len(), 2);
    }

    #[test]
    fn the_launch_carries_the_account_the_options_and_the_conversation() {
        let words = launch_words(&entry("t1", None), "work");
        assert_eq!(
            quoted(&words),
            "cswap claude --cswap=work --model opus --resume abc"
        );
    }

    /// Started on Fable, switched to Opus with `/model`: the record still
    /// says Fable, and the resume goes by the transcript.
    #[test]
    fn a_resume_runs_on_the_model_the_conversation_last_used() {
        let sb = crate::testutil::Sandbox::new();
        let id = "32efd4c2-3347-4240-a60a-61b639bc1ece";
        let dir = sb.native(Harness::Claude).join("projects/-home-me-code");
        std::fs::create_dir_all(&dir).unwrap();
        let reply = |model: &str| {
            format!(r#"{{"type":"assistant","isSidechain":false,"message":{{"model":"{model}"}}}}"#)
        };
        std::fs::write(
            dir.join(format!("{id}.jsonl")),
            [reply("claude-fable-5-2"), reply("claude-opus-5-5")].join("\n"),
        )
        .unwrap();
        let reg = Registry::load().unwrap();
        let saved = Entry {
            account: "claude-0".into(),
            account_name: "root".into(),
            session: Some(id.into()),
            resume: vec!["--resume".into(), id.into()],
            options: [
                "--cswap-replay",
                "--permission-mode",
                "auto",
                "--model",
                "claude-fable-5-2",
            ]
            .map(String::from)
            .to_vec(),
            ..entry("t7", None)
        };
        let resumed = as_resumed_in(&reg, &saved, |_: &Account| true);
        assert_eq!(
            quoted(&launch_words(&resumed, "root")),
            format!("cswap claude --cswap=root --cswap-replay --permission-mode auto --model claude-opus-5-5 --resume {id}")
        );
        // Nothing else about the entry changes.
        assert_eq!(
            resumed,
            Entry {
                options: resumed.options.clone(),
                ..saved.clone()
            }
        );
        // A launch with no model option keeps following the agent's settings.
        let bare = Entry {
            options: vec!["--cswap-replay".into()],
            ..saved.clone()
        };
        assert_eq!(as_resumed_in(&reg, &bare, |_: &Account| true), bare);
        // A conversation its files do not name a model for keeps its options.
        let unknown = Entry {
            session: Some("01a1bf9a-76b0-7b43-bb3d-7bdb7ad98004".into()),
            ..saved.clone()
        };
        assert_eq!(following_model(&reg, &unknown), unknown);
    }
}
