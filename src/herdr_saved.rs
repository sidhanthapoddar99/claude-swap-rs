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
//! changed; 0 turns it off). When herdr's core started after the file was
//! written, the agents in it that do not run now ended with a stop: the next
//! save keeps each of them, marked as waiting (`Entry::waiting_since`), beside
//! what runs. One waits until its conversation runs again, anywhere, or until
//! a person dismisses it (`cswap herdr restore <t> --dismiss`). No time ends
//! the wait.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli::Ctx;
use crate::folders::{Moves, Now};
use crate::harness::Harness;
use crate::herdr::{self, hc, Terminal};
use crate::herdr_plain::restore::{self as plain_restore, Back};
use crate::herdr_plain::{self, Plain};
use crate::herdr_service::claim::{self, By, Claim, Core};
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
    /// It was pinned in the agents list: see `herdr_sleep::by_itself`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
    /// The herdr space its terminal was last shown in, by id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space: Option<String>,
    /// "space / tab" as herdr last wrote it: where a closed agent goes back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<String>,
    /// It ended with a stop of herdr, or a restore did not bring it back, and
    /// it waits for a restore: when the last save that saw it run was made.
    /// Every save keeps it until its conversation is back or it is dismissed.
    /// A later stop sets it anew, which gives it new automatic tries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_since: Option<i64>,
    /// Why the last restore did not bring it back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restore_error: Option<String>,
    /// A live occupant owns this address now. In that case `terminal` is
    /// a unique saved-row selector only, never a destination for hc.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub displaced_from: Option<String>,
    /// Identifies a resuming process before it publishes its session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Seconds since 1970.
    pub saved_at: i64,
    pub terminals: Vec<Entry>,
    /// The plain terminals (`herdr_plain`), apart from the agents so that an
    /// older cswap, which needs an agent and an account in every row of
    /// `terminals`, reads the file and leaves them out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub plain: Vec<Plain>,
}

impl Snapshot {
    /// When this save was made, if herdr was stopped after that: `started` is
    /// when its core started. Nothing else ends every agent at once.
    fn before_stop(&self, started: i64) -> Option<i64> {
        (started >= self.saved_at).then_some(self.saved_at)
    }

    /// The agents that wait for a restore.
    fn waiting(&self) -> usize {
        let waits = |e: &&Entry| e.waiting_since.is_some();
        self.terminals.iter().filter(waits).count()
    }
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
    let mut unique = Vec::new();
    for entry in snapshot.terminals {
        add_unique(&mut unique, entry);
    }
    snapshot.terminals = unique;
    for entry in &mut snapshot.terminals {
        // A save from before `waiting_since` marked such a row by its error.
        if entry.restore_error.is_some() {
            entry.waiting_since.get_or_insert(snapshot.saved_at);
        }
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
    Ok(core(now)?.started)
}

/// herdr's core as it runs now: when it started, and which process it is.
pub(crate) fn core(now: i64) -> Result<Core> {
    let v: Value = serde_json::from_str(&hc(&["server", "status", "--json"])?)
        .context("hc server status did not print JSON")?;
    let up = v["uptime_ms"]
        .as_i64()
        .context("hc server status did not say how long herdr has been running")?;
    let id = v["pid"]
        .as_u64()
        .and_then(|pid| u32::try_from(pid).ok())
        .and_then(sessions::process_id);
    Ok(Core {
        started: now - up / 1000,
        id,
    })
}

/// What a save came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wrote {
    Yes,
    /// Automatic saving is turned off.
    Off,
    /// The last save is newer than the time between saves.
    NotDue,
    /// It was due, and the machine began to go down: nothing was written.
    Held,
}

impl Wrote {
    fn word(self) -> &'static str {
        match self {
            Wrote::Yes => "yes",
            Wrote::Off => "off",
            Wrote::NotDue => "not_due",
            Wrote::Held => "held",
        }
    }
}

/// What an automatic save does now, `minutes` being the time between saves and
/// `started` when herdr's core started. The first one after a stop is due at
/// once: it marks the agents that wait for a restore.
fn automatic(old: Option<&Snapshot>, now: i64, started: i64, minutes: u64) -> Wrote {
    if minutes == 0 {
        Wrote::Off
    } else if old
        .is_some_and(|o| o.before_stop(started).is_none() && now - o.saved_at < minutes as i64 * 60)
    {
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
        // A process can appear before the transcript. Restoring it as
        // "fresh" then silently starts another conversation.
        conversation: if session.is_some() { "open" } else { "unknown" }.into(),
        session,
        resume,
        options: herdr::recorded_options(acc.harness, pid)?,
        cwd,
        parent: term.parent.clone(),
        keep: term.keep,
        outlive: term.outlive,
        notify: term.notify,
        asleep: false,
        pinned: term.pinned,
        space: term.space.clone(),
        place: term.where_label.clone(),
        waiting_since: None,
        restore_error: None,
        displaced_from: None,
        resume_pid: Some(pid),
    })
}

/// The agent `pid` on `acc` in the terminal `term`, as a save writes it.
pub(crate) fn entry_of(term: &Terminal, pid: u32, acc: &Account) -> Result<Entry> {
    let talk = sessions::talk(acc.harness, pid, &acc.config_dir());
    entry_of_talk(term, pid, acc, &talk)
}

/// `e` in the folder that its own is now, when that was moved or removed, and
/// what to say of it. As it is when nothing says where the folder went.
pub(crate) fn where_now(e: &Entry, moves: &Moves) -> (Entry, Option<String>) {
    let Some(old) = e.cwd.as_deref() else {
        return (e.clone(), None);
    };
    let (cwd, note) = match moves.now(old) {
        Some(Now::Moved(to)) => {
            let note = format!("its folder was moved: {old} is {to} now");
            (to, note)
        }
        Some(Now::Repo(root)) => {
            let note = format!("its folder {old} was removed: it starts in {root}");
            (root, note)
        }
        Some(Now::Same) | None => return (e.clone(), None),
    };
    let mut e = e.clone();
    // Codex asks which folder to go on in when it is not the conversation's,
    // unless it is told.
    if e.agent == Harness::Codex.id() {
        e.options = in_folder(&e.options, &cwd);
    }
    e.cwd = Some(cwd);
    (e, Some(note))
}

/// Codex's options with `--cd <dir>` in place of any other folder.
fn in_folder(options: &[String], dir: &str) -> Vec<String> {
    let mut out = vec!["--cd".to_string(), dir.to_string()];
    let mut words = options.iter();
    while let Some(word) = words.next() {
        if word == "--cd" || word == "-C" {
            words.next();
        } else if !word.starts_with("--cd=") {
            out.push(word.clone());
        }
    }
    out
}

/// What a sleeper holds, in the folder it stands in when that was moved.
pub(crate) fn held_now(held: &Entry, term: &Terminal) -> Entry {
    let mut moves = Moves::load();
    if let (Some(old), Some(now)) = (&held.cwd, &term.front_cwd) {
        moves.learn(old, now);
    }
    where_now(held, &moves).0
}

/// A sleeping agent as a save writes it: what its sleeper holds, with the
/// terminal as herdr describes it now.
fn asleep_entry(term: &Terminal, held: &Entry) -> Entry {
    let mut moves = Moves::default();
    if let (Some(old), Some(now)) = (&held.cwd, &term.front_cwd) {
        moves.learn(old, now);
    }
    // Only a move is written down. A removed folder may come back.
    let held = match held.cwd.as_deref().and_then(|d| moves.now(d)) {
        Some(Now::Moved(_)) => &where_now(held, &moves).0,
        _ => held,
    };
    Entry {
        terminal: term.address.clone(),
        name: term.name.clone(),
        parent: term.parent.clone(),
        keep: term.keep,
        outlive: term.outlive,
        notify: term.notify,
        asleep: true,
        pinned: term.pinned,
        space: term.space.clone().or_else(|| held.space.clone()),
        place: term.where_label.clone().or_else(|| held.place.clone()),
        waiting_since: None,
        restore_error: None,
        displaced_from: None,
        resume_pid: None,
        ..held.clone()
    }
}

fn same_conversation(a: &Entry, b: &Entry) -> bool {
    a.agent == b.agent && a.session.is_some() && a.session == b.session
}

/// Old saves can include a helper with the same terminal id. Prefer the
/// resumable row regardless of the order in which the processes appeared.
fn add_unique(out: &mut Vec<Entry>, entry: Entry) {
    match out.iter_mut().find(|e| e.terminal == entry.terminal) {
        Some(old) if old.session.is_none() && entry.session.is_some() => *old = entry,
        Some(_) => {}
        None => out.push(entry),
    }
}

/// Every agent in a herdr terminal, as it runs now, and every sleeping one.
pub(crate) fn taken(c: &Ctx) -> Result<Vec<(Entry, Option<String>)>> {
    let mut out = Vec::new();
    let mut foreground = HashSet::new();
    for (address, pid, acc) in herdr::in_terminals(c) {
        let Some(term) = Terminal::lookup(&address)?.filter(|t| t.live) else {
            continue;
        };
        let entry = entry_of(&term, pid, acc)?;
        if term
            .front
            .and_then(|p| herdr::agent_of(c, p))
            .is_some_and(|(_, front)| front == pid)
        {
            foreground.insert(address);
            put(&mut out, entry);
        } else if !foreground.contains(&address) {
            add_unique(&mut out, entry);
        }
    }
    for (address, _, held) in herdr_sleep::sleepers() {
        if let Some(term) = Terminal::lookup(&address)?.filter(|t| t.live) {
            if let Some(front) = herdr_sleep::sleeper_entry(&term.front_argv) {
                put(&mut out, asleep_entry(&term, &front));
            } else if !foreground.contains(&address) {
                add_unique(&mut out, asleep_entry(&term, &held));
            }
        }
    }
    Ok(out
        .into_iter()
        .map(|e| {
            let place = e.place.clone();
            (e, place)
        })
        .collect())
}

/// Is the agent of `e` back, in what runs now? By its conversation, wherever
/// that runs. One whose conversation was not known cannot be resumed, so any
/// agent in its terminal ends the wait for it.
fn is_back(e: &Entry, live: &[Entry]) -> bool {
    live.iter()
        .any(|l| same_conversation(l, e) || (e.session.is_none() && l.terminal == e.terminal))
}

/// Keep the rows of `old` that wait for a restore beside the live scan. All
/// that are not back do when `old` is from before a stop (`stopped`, see
/// [`Snapshot::before_stop`]).
///
/// The live scan owns each terminal. A displaced conversation still needs
/// its own selector in the dialog and on the CLI, including for its children.
fn retain_missing(terminals: &mut Vec<Entry>, old: &[Entry], stopped: Option<i64>) {
    let mut moved = HashMap::new();
    for e in parents_first(old) {
        if let Some(live) = terminals.iter().find(|t| same_conversation(t, e)) {
            moved.insert(e.terminal.clone(), live.terminal.clone());
            continue;
        }
        let Some(since) = stopped.or(e.waiting_since) else {
            continue;
        };
        if is_back(e, terminals) {
            continue;
        }
        let mut kept = Entry {
            waiting_since: Some(since),
            ..e.clone()
        };
        if let Some(parent) = e.parent.as_ref().and_then(|p| moved.get(p)) {
            kept.parent = Some(parent.clone());
        }
        if terminals.iter().any(|t| t.terminal == e.terminal) {
            let mut key = format!("{}#saved", e.terminal);
            while terminals.iter().chain(old).any(|t| t.terminal == key) {
                key.push('#');
            }
            moved.insert(e.terminal.clone(), key.clone());
            kept.displaced_from = Some(e.terminal.clone());
            kept.terminal = key;
        }
        terminals.push(kept);
    }
}

/// `old` with the rows marked that wait for a restore now, for an answer when
/// nothing is written. The rows keep the selectors the file has.
fn marked(old: &Snapshot, live: &[Entry], started: i64) -> Snapshot {
    let stopped = old.before_stop(started);
    let mut now = old.clone();
    for e in &mut now.terminals {
        e.waiting_since = stopped.or(e.waiting_since).filter(|_| !is_back(e, live));
    }
    now
}

/// What a save did.
pub struct Saved {
    /// The file as it is now; none when there is none.
    pub snapshot: Option<Snapshot>,
    pub wrote: Wrote,
}

/// An automatic save asked for because an agent started: it is due now,
/// unless saving is off.
fn changed_now(wrote: Wrote, changed: bool) -> Wrote {
    if changed && wrote == Wrote::NotDue {
        Wrote::Yes
    } else {
        wrote
    }
}

/// `changed`: an agent started, so an automatic save does not wait for the
/// time between saves.
fn save(c: &Ctx, auto: bool, changed: bool, hold: Option<&dyn Fn() -> bool>) -> Result<Saved> {
    let now = c.now.timestamp();
    // Asked also for a save by hand: it fails here when herdr is not running.
    let started = core_started(now)?;
    let old = read_snapshot(&file(false))?;
    let wrote = if auto {
        let due = automatic(old.as_ref(), now, started, c.settings.herdr_save_minutes);
        changed_now(due, changed)
    } else {
        Wrote::Yes
    };
    let stopped = old.as_ref().and_then(|o| o.before_stop(started));
    let waits = stopped.is_some() || old.as_ref().is_some_and(|o| o.waiting() > 0);
    // The marks in the file are as good as the last save. With saving off
    // none is coming, so what still waits is looked up.
    if wrote == Wrote::NotDue || (wrote == Wrote::Off && !waits) {
        return Ok(Saved {
            snapshot: old,
            wrote,
        });
    }
    // An error here leaves the file as it is.
    let scan = taken(c)?;
    let mut terminals: Vec<_> = scan.iter().map(|(e, _)| e.clone()).collect();
    if let Some(old) = old.as_ref() {
        if auto {
            preserve_starting_sessions(&mut terminals, old, started);
        }
        if wrote == Wrote::Off {
            return Ok(Saved {
                snapshot: Some(marked(old, &terminals, started)),
                wrote,
            });
        }
        learn_moves(&old.terminals, &terminals);
        retain_missing(&mut terminals, &old.terminals, stopped);
    }
    let (mut plain, idle) = plain_now(c, &terminals, old.as_ref());
    if let Some(old) = old.as_ref() {
        plain_restore::carry(&mut plain, &idle, old, started);
    }
    let snapshot = Snapshot {
        saved_at: now,
        terminals,
        plain,
    };
    // Agents that ended while the scan ran may have ended with the machine.
    if hold.is_some_and(|hold| hold()) {
        return Ok(Saved {
            snapshot: old,
            wrote: Wrote::Held,
        });
    }
    // The list as the stop left it stays within reach too.
    let keep_prev = !auto || (stopped.is_some() && old.as_ref().is_some_and(as_rich_as_previous));
    write_snapshot(old.as_ref(), &snapshot, keep_prev, started)?;
    record_sightings(scan.iter().map(|(e, place)| (e, place.clone())), now);
    Ok(Saved {
        snapshot: Some(snapshot),
        wrote,
    })
}

/// Keep where the folders of the agents in `old` went, by where the same
/// conversations run now.
fn learn_moves(old: &[Entry], live: &[Entry]) {
    let mut moves = Moves::load();
    for was in old {
        if let Some(is) = live.iter().find(|e| same_conversation(was, e)) {
            if let (Some(from), Some(to)) = (&was.cwd, &is.cwd) {
                moves.learn(from, to);
            }
        }
    }
    moves.store();
}

/// The moves that explain the folders missing in `saved`: those known, and
/// those the agents' own terminals show. Herdr starts a kept terminal again
/// where it stood, which is the new place of a folder that was moved.
fn moves_of(saved: &[Entry]) -> Moves {
    let mut moves = Moves::load();
    for e in saved.iter().filter(|e| e.displaced_from.is_none()) {
        let Some(old) = gone_folder(e) else { continue };
        if let Ok(Some(term)) = Terminal::lookup(&e.terminal) {
            for now in [&term.front_cwd, &term.cwd].into_iter().flatten() {
                moves.learn(old, now);
            }
        }
    }
    moves
}

/// The terminals of the agents in `terminals` that run now. One that waits
/// for a restore ended with a stop of herdr: its address may be a new
/// terminal's now.
pub(crate) fn running_addresses(terminals: &[Entry]) -> HashSet<String> {
    terminals
        .iter()
        .filter(|e| e.waiting_since.is_none())
        .map(|e| e.terminal.clone())
        .collect()
}

/// The plain terminals to save beside `terminals`: every one on this
/// computer that is none of theirs, and those that are a shell idle at its
/// prompt. Best effort: when herdr cannot say, the last save's stay, none
/// counted idle, and the agents are saved all the same.
fn plain_now(
    c: &Ctx,
    terminals: &[Entry],
    old: Option<&Snapshot>,
) -> (Vec<Plain>, HashSet<String>) {
    herdr_plain::rows(c, &running_addresses(terminals))
        .inspect(|(rows, _)| herdr_plain::unkeep_unwanted(rows))
        .unwrap_or_else(|err| {
            eprintln!("cswap: could not save the plain terminals: {err:#}");
            (
                old.map(|o| o.plain.clone()).unwrap_or_default(),
                HashSet::new(),
            )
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
        // A different occupant may have woken or switched accounts while
        // this terminal still has an unresolved restore.
        let displaced = snapshot
            .terminals
            .iter()
            .find(|old| {
                old.terminal == entry.terminal
                    && old.waiting_since.is_some()
                    && !same_conversation(old, &entry)
            })
            .cloned();
        put(&mut snapshot.terminals, entry.clone());
        if let Some(old) = displaced {
            retain_missing(&mut snapshot.terminals, &[old], None);
        }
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

/// Do two saves list different agents or terminals? Their time aside.
fn lists_differ(a: &Snapshot, b: &Snapshot) -> bool {
    a.terminals != b.terminals || a.plain != b.plain
}

fn write_snapshot(
    old: Option<&Snapshot>,
    snapshot: &Snapshot,
    keep_prev: bool,
    started: i64,
) -> Result<()> {
    // A save by hand, or the one after a restore, replaces a file that may
    // list more than runs now: that one stays within reach.
    if keep_prev && old.is_some_and(|o| lists_differ(o, snapshot)) {
        fsx::write_json(&file(true), &old)?;
    }
    // Agents that ended since the last save stay within reach as closed
    // ones. Best effort: a save matters more than that list.
    if let Err(err) = herdr_closed::carry(old, snapshot, started) {
        eprintln!("cswap: could not keep the closed agents: {err:#}");
    }
    fsx::write_json(&file(false), snapshot)?;
    // Only a positively identified conversation or an ended terminal
    // releases a pending launch. A connection error keeps the guard.
    if let Err(err) = retire_launches(snapshot) {
        eprintln!("cswap: could not update pending launches: {err:#}");
    }
    Ok(())
}

/// A --changed save may run while a restored agent is opening its
/// transcript. The same address alone could be an unrelated occupant.
fn same_process_resuming(seen: &Entry, saved: &Entry) -> bool {
    seen.session.is_none()
        && seen.resume_pid.is_some()
        && seen.terminal == saved.terminal
        && seen.agent == saved.agent
        && seen.account == saved.account
        && seen.resume_pid == saved.resume_pid
        && saved.session.is_some()
        && saved.restore_error.is_none()
}

fn preserve_starting_sessions(terminals: &mut [Entry], old: &Snapshot, started: i64) {
    if started < old.saved_at {
        for seen in terminals {
            if let Some(saved) = old
                .terminals
                .iter()
                .find(|e| same_process_resuming(seen, e))
            {
                preserve_resume(seen, saved);
            }
        }
    }
}

fn preserve_resume(seen: &mut Entry, saved: &Entry) {
    seen.pinned |= saved.pinned;
    seen.session.clone_from(&saved.session);
    seen.conversation.clone_from(&saved.conversation);
    seen.resume.clone_from(&saved.resume);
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
                preserve_resume(seen, &entry);
            }
            // The mod can only transfer a pin once we return the new address.
            Some(seen) if same_conversation(seen, &entry) => seen.pinned |= entry.pinned,
            Some(_) => {}
            None => terminals.push(entry),
        }
    }
}

/// The row of an agent a restore at `now` did not bring back: it waits.
fn unresolved(o: &Outcome, now: i64) -> Option<Entry> {
    let reason = match &o.did {
        Did::Skipped(why) | Did::Failed(why) => why.clone(),
        Did::Typed { started: false } => "launch typed but not seen running".into(),
        _ => return None,
    };
    Some(Entry {
        waiting_since: o.saved.waiting_since.or(Some(now)),
        restore_error: Some(reason),
        parent: o.parent.clone(),
        ..o.saved.clone()
    })
}

fn resumable(snapshot: &Snapshot) -> usize {
    snapshot
        .terminals
        .iter()
        .filter_map(|e| e.session.as_ref().map(|s| (&e.agent, s)))
        .collect::<HashSet<_>>()
        .len()
}

/// May `save` take the place of the save before? Never trade a richer backup
/// for one with fewer distinct resumable conversations.
fn as_rich_as_previous(save: &Snapshot) -> bool {
    read_snapshot(&file(true))
        .is_ok_and(|prev| prev.is_none_or(|p| resumable(save) >= resumable(&p)))
}

/// Save a full restore, keeping unresolved work alongside the live scan.
/// Reopening a closed agent leaves every agent that waits waiting.
pub(crate) fn save_after_restore(done: &[Outcome], reopening: bool) -> Result<()> {
    let c = Ctx::load()?;
    let now = c.now.timestamp();
    let started = core_started(now)?;
    let old = current()?;
    let mut terminals: Vec<_> = taken(&c)?.into_iter().map(|(entry, _)| entry).collect();
    if let Some(old) = &old {
        preserve_starting_sessions(&mut terminals, old, started);
    }
    let extra = done.iter().filter_map(restored_entry).collect();
    merge_restored(&mut terminals, extra);
    if reopening {
        if let Some(old) = &old {
            retain_missing(&mut terminals, &old.terminals, old.before_stop(started));
        }
    } else {
        let missing: Vec<_> = done.iter().filter_map(|o| unresolved(o, now)).collect();
        retain_missing(&mut terminals, &missing, None);
    }
    let (mut plain, idle) = plain_now(&c, &terminals, old.as_ref());
    if let Some(old) = &old {
        plain_restore::carry(&mut plain, &idle, old, started);
    }
    move_plain_parents(&mut plain, done);
    let snapshot = Snapshot {
        saved_at: now,
        terminals,
        plain,
    };
    // A retry must not rotate the original out of reach.
    let rotate = !reopening
        && old.as_ref().is_some_and(|o| {
            !o.terminals.iter().any(|e| e.restore_error.is_some())
                && done
                    .iter()
                    .any(|o| matches!(o.did, Did::Run { .. } | Did::Typed { started: true }))
                && as_rich_as_previous(o)
        });
    write_snapshot(old.as_ref(), &snapshot, rotate, started)
}

/// The entry of an agent a restore brought back, where it runs now; none
/// when it did not come back.
fn restored_entry(o: &Outcome) -> Option<Entry> {
    let address = match &o.did {
        Did::There { .. } => return Some(o.entry.clone()),
        Did::Typed { started: true } => o.entry.terminal.clone(),
        Did::Run { address } if !address.is_empty() => address.clone(),
        _ => return None,
    };
    Some(match Terminal::get(&address) {
        Ok(term) if o.entry.asleep => Entry {
            pinned: term.pinned || o.entry.pinned,
            ..asleep_entry(&term, &o.entry)
        },
        Ok(term) => Entry {
            resume_pid: term.front,
            terminal: term.address,
            name: term.name,
            parent: term.parent,
            keep: term.keep,
            outlive: term.outlive,
            notify: term.notify,
            space: term.space.or_else(|| o.entry.space.clone()),
            place: term.where_label.or_else(|| o.entry.place.clone()),
            ..o.entry.clone()
        },
        Err(_) => Entry {
            terminal: address,
            parent: o.parent.clone(),
            ..o.entry.clone()
        },
    })
}

/// After a restore that does not save (some agents named, or the save
/// before used): each agent that came back takes the place of its own entry
/// in the last save, the one with the terminal, agent and conversation it
/// was saved with. No other entry changes, nor when the save was made, nor
/// the save before. The caller holds the state lock.
fn note_restored(done: &[Outcome], previous: bool) -> Result<()> {
    let Some(mut snapshot) = read_snapshot(&file(false))? else {
        return Ok(());
    };
    let saved_at = snapshot.saved_at;
    let agents = note_restored_in(&mut snapshot.terminals, done, |o| {
        restored_entry(o).or_else(|| (!previous).then(|| unresolved(o, saved_at)).flatten())
    });
    let parents = move_plain_parents(&mut snapshot.plain, done);
    if !agents && !parents {
        return Ok(());
    }
    fsx::write_json(&file(false), &snapshot)
}

/// A plain terminal that waits keeps the address its parent had: when a
/// restore started that agent again elsewhere, its new one. Only rows that
/// wait: a live terminal's parent is herdr's own word. True when one
/// changed.
fn move_plain_parents(plain: &mut [Plain], done: &[Outcome]) -> bool {
    let mut changed = false;
    for o in done {
        let Did::Run { address } = &o.did else {
            continue;
        };
        if address.is_empty() || *address == o.saved.terminal {
            continue;
        }
        for r in plain
            .iter_mut()
            .filter(|r| r.waiting_since.is_some() && r.parent.as_ref() == Some(&o.saved.terminal))
        {
            r.parent = Some(address.clone());
            changed = true;
        }
    }
    changed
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
        if address != o.saved.terminal {
            for child in terminals
                .iter_mut()
                .filter(|e| e.parent.as_ref() == Some(&o.saved.terminal))
            {
                child.parent = Some(address.clone());
            }
        }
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
    /// Every agent comes back as a sleeper, not running, but for a pinned
    /// one that the settings keep awake.
    pub asleep: bool,
    /// Only the plain terminals that wait: no agent.
    pub plain_only: bool,
}

/// What became of one saved agent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// Typed into the shell of its own terminal.
    Typed { started: bool },
    /// Its terminal was gone, and a new one was started.
    Run { address: String },
    /// Left alone but still needs attention.
    Skipped(String),
    /// Left alone because the agent is there already, awake or asleep; `why`
    /// says so for a person. There is nothing to restore.
    There { asleep: bool, why: String },
    /// It should have come back and did not.
    Failed(String),
}

pub struct Outcome {
    /// What it was restored as: on the account that owns its conversation,
    /// resuming the conversation it runs now when its files named one, and
    /// asleep only if it came back so.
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

/// Watch the launch of `e` on its account for Claude's account question? Not when
/// Claude is sure not to ask: the transcript binds the conversation to it.
fn may_ask(c: &Ctx, e: &Entry) -> bool {
    let (Some(acc), Some(id)) = (c.reg.get(&e.account), e.session.as_deref()) else {
        return false;
    };
    acc.harness == Harness::Claude && !claude_owner::bound_to(&c.reg, id, acc)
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
    Saved {
        parent: Option<&'a str>,
        terminal: Option<&'a Terminal>,
    },
    /// Reopen into a new terminal. A supplied parent must be present.
    Closed(Option<&'a str>),
}

/// Bring one saved agent back: what became of it, what was typed or run,
/// and what Claude asks that cswap left to a person. `e` is resumed on the
/// account it names, and asleep when it says so; `on_owner` picks the account
/// and `herdr_sleep::back_asleep` the sleep first. An agent whose account
/// cannot start it comes back asleep too (`herdr_sleep::asleep_instead`).
pub(crate) fn restore_one(c: &Ctx, e: &Entry, destination: Destination<'_>, how: How) -> Restored {
    let mut learned = None;
    let instead = herdr_sleep::asleep_instead(c, e);
    let (e, why) = match &instead {
        Some((e, why)) => (e, Some(why.clone())),
        None => (e, None),
    };
    let (did, line, note) = launch_saved(c, e, destination, how, &mut learned);
    let back = !matches!(did, Did::Skipped(_) | Did::Failed(_));
    Restored {
        note: note.or(why.filter(|_| back)),
        did,
        line,
        learned,
        asleep: instead.is_some(),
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
    /// It came back asleep because its account cannot start it.
    pub(crate) asleep: bool,
}

impl Restored {
    fn left(did: Did) -> Self {
        Self {
            did,
            line: String::new(),
            note: None,
            learned: None,
            asleep: false,
        }
    }

    /// `e` as it came back.
    pub(crate) fn entry(&self, e: &Entry) -> Entry {
        let e = match &self.learned {
            Some(id) => resuming(e, id),
            None => e.clone(),
        };
        Entry {
            asleep: e.asleep || self.asleep,
            ..e
        }
    }
}

fn occupied(e: &Entry, agent: &str, session: Option<&str>) -> String {
    let why = if agent != e.agent {
        "a different agent runs there"
    } else if e.session.is_some() && session.is_some() && session != e.session.as_deref() {
        "a different conversation is there"
    } else {
        "cannot confirm the conversation there"
    };
    format!(
        "{} is occupied: {why}",
        e.displaced_from.as_ref().unwrap_or(&e.terminal)
    )
}

/// `hc run` can succeed while the subsequent observation fails. Remember
/// its address independently of either snapshot: the same failure can also
/// prevent a fresh process scan, and --previous must stay read-only. The
/// herdr state lock covers both this record and the launch.
fn starting_file() -> PathBuf {
    paths::root().join("herdr-starting.json")
}

fn launch_key(e: &Entry) -> String {
    match &e.session {
        Some(id) => format!("{}:{id}", e.agent),
        None => format!("{}:fresh:{}", e.agent, e.terminal),
    }
}

fn starting() -> Result<HashMap<String, String>> {
    Ok(fsx::read_json(&starting_file())?.unwrap_or_default())
}

fn retire_launches(snapshot: &Snapshot) -> Result<()> {
    let mut launches = starting()?;
    let before = launches.len();
    launches.retain(|key, address| {
        !snapshot
            .terminals
            .iter()
            .any(|e| e.restore_error.is_none() && e.session.is_some() && launch_key(e) == *key)
            && Terminal::lookup(address).map_or(true, |term| term.is_some_and(|t| t.live))
    });
    if launches.len() != before {
        fsx::write_json(&starting_file(), &launches)?;
    }
    Ok(())
}

fn still_starting(e: &Entry) -> Result<Option<String>> {
    let Some(address) = starting()?.remove(&launch_key(e)) else {
        return Ok(None);
    };
    Ok(Terminal::lookup(&address)?
        .filter(|t| t.live)
        .map(|t| t.address))
}

fn unconfirmed(e: &Entry, address: &str, reason: String) -> Did {
    // The original terminal can still be starting. Do not kill a program
    // because its session metadata or the core took too long to respond.
    let remember = || -> Result<()> {
        let mut launches = starting()?;
        launches.insert(launch_key(e), address.to_owned());
        fsx::write_json(&starting_file(), &launches)
    };
    match remember() {
        Ok(()) => Did::Failed(format!("{reason} (launch in {address})")),
        Err(err) => Did::Skipped(format!("{reason}. Check {address} before retrying: {err}")),
    }
}

/// A background launch only acknowledges terminal creation. A sleeper
/// must still hold this conversation after the first foreground report.
fn confirm_launch(c: &Ctx, address: &str, e: &Entry, asleep: bool) -> Result<()> {
    let holds = |term: &Terminal| {
        herdr_sleep::sleeper_entry(&term.front_argv)
            .is_some_and(|held| held.agent == e.agent && held.session == e.session)
    };
    let started = herdr::wait_for(address, Duration::from_secs(8), |term| {
        if !term.live {
            bail!("{address} ended during launch");
        }
        if asleep {
            Ok(holds(term))
        } else {
            Ok(herdr::seen_on(&c.reg, term, &e.account))
        }
    })?;
    if !started {
        bail!("could not confirm the launch in {address}");
    }
    if asleep {
        std::thread::sleep(herdr::POLL * 2);
        let term = Terminal::get(address)?;
        if !term.live || !holds(&term) {
            bail!("the sleeper in {address} did not stay running");
        }
    }
    Ok(())
}

fn launch_saved(
    c: &Ctx,
    e: &Entry,
    destination: Destination<'_>,
    how: How,
    learned: &mut Option<String>,
) -> (Did, String, Option<String>) {
    let skip = |why: String| (Did::Skipped(why), String::new(), None);
    // A row a person wrote, or another tool's, may name no agent cswap runs.
    if Harness::from_id(&e.agent).is_none() {
        let known: Vec<&str> = Harness::ALL.iter().map(|h| h.id()).collect();
        return skip(format!(
            "\"{}\" is not an agent cswap starts: it starts {}",
            e.agent,
            known.join(", ")
        ));
    }
    // Skipped, not dropped: the save keeps it for when its account is back.
    // A sleeper needs no account yet, and offers the others that can start.
    if herdr_sleep::asleep_instead(c, e).is_none() {
        if let Some(why) =
            herdr_sleep::cannot_start(c.reg.get(&e.account), &e.account_name, |a| c.signed_in(a))
        {
            return skip(why);
        }
    }
    if (e.conversation == "unknown" || e.session.is_none()) && !how.fresh {
        return skip(
            "its conversation was not known when it was saved: `--fresh` starts a new one"
                .to_string(),
        );
    }
    if let Some(cwd) = e.cwd.as_deref().filter(|d| !Path::new(d).is_dir()) {
        return skip(format!("its folder is gone: {cwd}"));
    }
    match still_starting(e) {
        Ok(Some(address)) => {
            return skip(format!(
                "a previous launch in {address} is still live but its conversation is unconfirmed"
            ))
        }
        Err(err) => return (Did::Failed(err.to_string()), String::new(), None),
        Ok(None) => {}
    }
    let asleep = e.asleep;
    if asleep && !cfg!(target_os = "linux") {
        return skip("sleeping agents are supported on Linux only".to_string());
    }
    let words = if asleep {
        match herdr_sleep::sleeper_words(e) {
            Ok(words) => words,
            Err(err) => return (Did::Failed(err.to_string()), String::new(), None),
        }
    } else {
        let on = c.reg.get(&e.account);
        launch_words(e, &on.map_or_else(|| e.account.clone(), herdr::selector))
    };

    // Its own terminal is there: the agent goes back into it.
    let failed = |err: anyhow::Error| (Did::Failed(err.to_string()), String::new(), None);
    if let Destination::Saved {
        terminal: Some(term),
        ..
    } = destination
    {
        // The kernel can see an agent before herdr notices it. A wrapper
        // may legitimately be the foreground process group leader.
        if let Some((there, _)) = term
            .front
            .into_iter()
            .chain(term.kernel_front())
            .find_map(|pid| herdr::agent_now(&c.reg, pid))
        {
            return skip(occupied(e, there.harness.id(), None));
        }
        if let Some(held) = herdr_sleep::sleeper_entry(&term.front_argv) {
            return skip(occupied(e, &held.agent, held.session.as_deref()));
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
                Ok(true) => match confirm_launch(c, &term.address, e, true) {
                    Ok(()) => Did::Typed { started: true },
                    Err(err) => Did::Failed(err.to_string()),
                },
                Ok(false) => Did::Typed { started: false },
                Err(e) => Did::Failed(e.to_string()),
            };
            return (did, line, None);
        }
        // A label left by a sleeper that ended with herdr's stop.
        if term.asleep_label {
            herdr_sleep::unmark(&term.address);
        }
        let key = e.account.clone();
        let watch = may_ask(c, e);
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
    if let Some(taken) = name {
        match Terminal::lookup(taken) {
            Err(err) => return failed(err),
            Ok(Some(t)) if t.live => {
                if matches!(destination, Destination::Saved { .. }) {
                    return skip(format!("a terminal named {taken} is running"));
                }
                name = None;
            }
            _ => {}
        }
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
        Destination::Saved {
            parent: Some(p), ..
        } => match Terminal::lookup(p) {
            Ok(Some(t)) if t.live => Some(p),
            Ok(_) => None,
            Err(err) => return failed(err),
        },
        Destination::Saved { parent: None, .. } => None,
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
    // The pin was on the terminal that is gone: it goes to the new one.
    let pin;
    if e.pinned {
        pin = format!(
            "{}={}",
            herdr_sleep::PIN_MOVED_LABEL,
            chrono::Utc::now().timestamp_millis()
        );
        flag("--label", Some(&pin));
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
    if let Err(err) = confirm_launch(c, &address, e, asleep) {
        return (unconfirmed(e, &address, err.to_string()), line, None);
    }
    // A new terminal showed nothing before the launch.
    let mut note = None;
    if !asleep && may_ask(c, e) {
        let landed = herdr::land(
            c,
            &address,
            &e.account,
            Some(String::new()),
            true,
            e.session.as_deref(),
        );
        if !landed.started {
            return (
                unconfirmed(e, &address, format!("the agent in {address} did not start")),
                line,
                landed.note,
            );
        }
        *learned = landed.to_write(e.session.as_deref()).map(str::to_string);
        note = landed.note;
    }
    (Did::Run { address }, line, note)
}

/// Bring the saved agents back. `only` picks some by address or name.
/// The agents and the plain terminals a restore did. `plain_all`: every
/// plain terminal that waits, whatever `only` names (the automatic restore).
fn restore(
    c: &Ctx,
    only: &[String],
    how: How,
    plain_all: bool,
) -> Result<(Snapshot, Vec<Outcome>, Vec<Back>)> {
    if how.asleep && !cfg!(target_os = "linux") {
        bail!("herdr restore --asleep is supported on Linux only: cswap needs /proc to track sleeping agents");
    }
    let path = file(how.previous);
    let mut snapshot = read_snapshot(&path)?.with_context(|| {
        format!(
            "nothing is saved in {}: `cswap herdr save` writes it while the agents run",
            path.display()
        )
    })?;
    // Fails here when herdr is not running, before anything is tried.
    let started = core_started(c.now.timestamp())?;
    // In the save before, nothing waits: the last save has what does.
    let stopped = snapshot.before_stop(started);
    for e in &mut snapshot.terminals {
        e.waiting_since = stopped.or(e.waiting_since).filter(|_| !how.previous);
    }
    let picked = |e: &Entry| {
        only.is_empty()
            || only
                .iter()
                .any(|o| *o == e.terminal || Some(o) == e.name.as_ref())
    };
    let named_plain = |r: &Plain| {
        only.iter().any(|o| {
            *o == r.terminal
                || Some(o) == r.name.as_ref()
                || Some(o) == r.label.as_ref()
                || *o == r.key()
        })
    };
    // With --plain, a name must be a plain terminal's: an agent's would
    // be left alone without a word.
    if let Some(missing) = only.iter().find(|o| {
        (how.plain_only
            || !snapshot
                .terminals
                .iter()
                .any(|e| **o == e.terminal || Some(*o) == e.name.as_ref()))
            && !snapshot.plain.iter().any(|r| {
                **o == r.terminal
                    || Some(*o) == r.name.as_ref()
                    || Some(*o) == r.label.as_ref()
                    || **o == r.key()
            })
    }) {
        if how.plain_only {
            bail!("{missing} is not a plain terminal in the save");
        }
        bail!("{missing} is not in the save");
    }
    let live = taken(c)?;
    // A previous save can refer to the same newly resumed process by its
    // old address. Its current entry is a reason to wait, not proof of a
    // session match.
    let latest = if how.previous { current()? } else { None };
    let mut folders = moves_of(&snapshot.terminals);
    if !how.dry_run {
        folders.store();
    }
    let mut moved = HashMap::new();
    let mut occupied_parents = HashSet::new();
    let mut attempted = HashSet::new();
    let mut out = Vec::new();
    for saved in parents_first(&snapshot.terminals) {
        let present = live
            .iter()
            .map(|(e, _)| e)
            .find(|e| same_conversation(saved, e));
        if let Some(e) = present {
            moved.insert(saved.terminal.clone(), e.terminal.clone());
        }
        let original = saved.displaced_from.as_ref().unwrap_or(&saved.terminal);
        let occupant = live.iter().find(|(t, _)| &t.terminal == original);
        if present.is_none() && occupant.is_some() {
            occupied_parents.insert(&saved.terminal);
        }
        if !picked(saved) || how.plain_only {
            continue;
        }
        let parent = saved
            .parent
            .as_ref()
            .map(|p| moved.get(p).unwrap_or(p).clone());
        let (mut e, went) = where_now(&as_resumed(c, saved), &folders);
        e.waiting_since = None;
        e.restore_error = None;
        let manual = manual_line(c, &e);
        let r = if let Some(found) = present {
            e = found.clone();
            let lost = gone_folder(&e).filter(|d| folders.now(d).is_none());
            let why = if let Some(cwd) = lost.filter(|_| e.asleep) {
                format!(
                    "asleep in {}, but cannot wake because its folder is gone: {cwd}",
                    e.terminal
                )
            } else if e.asleep {
                format!(
                    "this conversation is asleep in {}: `cswap herdr wake {}` wakes it",
                    e.terminal, e.terminal
                )
            } else {
                format!("this conversation already runs in {}", e.terminal)
            };
            Restored::left(Did::There {
                asleep: e.asleep,
                why,
            })
        } else if e
            .session
            .as_ref()
            .is_some_and(|id| !attempted.insert((e.agent.clone(), id.clone())))
        {
            Restored::left(Did::Skipped(
                "another row already requested this conversation".into(),
            ))
        } else if let Some(starting) =
            latest
                .as_ref()
                .filter(|s| s.saved_at > started)
                .and_then(|s| {
                    s.terminals.iter().find(|t| {
                        same_conversation(t, saved)
                            && live.iter().any(|(seen, _)| same_process_resuming(seen, t))
                    })
                })
        {
            Restored::left(Did::Skipped(format!(
                "waiting for {} to report its conversation",
                starting.terminal
            )))
        } else if let Some((there, _)) = occupant {
            Restored::left(Did::Skipped(occupied(
                &e,
                &there.agent,
                there.session.as_deref(),
            )))
        } else if saved
            .parent
            .as_ref()
            .is_some_and(|p| occupied_parents.contains(p))
        {
            Restored::left(Did::Skipped(
                "its parent's terminal holds another conversation".into(),
            ))
        } else if parent.as_ref().is_some_and(|p| {
            snapshot
                .terminals
                .iter()
                .any(|t| &t.terminal == p && t.displaced_from.is_some())
        }) {
            Restored::left(Did::Skipped(
                "its displaced parent has not been restored yet".into(),
            ))
        } else {
            // Use the same lookup for the pin and the destination. A
            // reconnect error neither clears a pin nor permits a new launch.
            let lookup = if e.displaced_from.take().is_some() {
                // Its former address belongs to a separate saved row.
                Ok(None)
            } else {
                Terminal::lookup(&e.terminal)
            };
            match lookup {
                Err(err) => Restored::left(Did::Failed(err.to_string())),
                Ok(term) => {
                    let terminal = term.as_ref().filter(|t| t.live);
                    e.pinned |= terminal.is_some_and(|t| t.pinned);
                    e.asleep =
                        herdr_sleep::back_asleep(&c.settings, how.asleep, e.asleep, e.pinned);
                    let destination = Destination::Saved {
                        parent: parent.as_deref(),
                        terminal,
                    };
                    restore_one(c, &e, destination, how)
                }
            }
        };
        if let Did::Run { address } = &r.did {
            if !address.is_empty() {
                moved.insert(saved.terminal.clone(), address.clone());
            }
        }
        out.push(Outcome {
            manual,
            entry: r.entry(&e),
            saved: saved.clone(),
            parent,
            note: r
                .note
                .or(went.filter(|_| !matches!(r.did, Did::Skipped(_) | Did::Failed(_)))),
            did: r.did,
            line: r.line,
        });
    }
    // The plain terminals: those that wait, or those named. From the save
    // before, only those named: its rows may run elsewhere now, or have
    // been closed on purpose, and nothing there says which.
    let plain = plain_restore::restore(
        &snapshot,
        started,
        how.previous,
        |r, waits| {
            if how.previous {
                named_plain(r)
            } else if plain_all || only.is_empty() {
                waits
            } else {
                named_plain(r)
            }
        },
        &moved,
        how.dry_run,
    );
    Ok((snapshot, out, plain))
}

/// Write down in the last save what a restore did with its plain
/// terminals. The caller holds the state lock.
fn note_plain(done: &[Back]) -> Result<()> {
    if done.is_empty() {
        return Ok(());
    }
    let Some(mut snapshot) = read_snapshot(&file(false))? else {
        return Ok(());
    };
    let now = chrono::Utc::now().timestamp();
    let started = core_started(now)?;
    if plain_restore::note(&mut snapshot, done, started, now) {
        fsx::write_json(&file(false), &snapshot)?;
    }
    Ok(())
}

// ------------------------------------------------------------------- commands

fn ago(c: &Ctx, at: i64) -> String {
    ago_at(c.now.timestamp(), at)
}

/// How long before `now` `at` was, in a few words: "4 min ago".
pub(crate) fn ago_at(now: i64, at: i64) -> String {
    let secs = (now - at).max(0);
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

/// The folder the agent runs in, when it is not there any more.
fn gone_folder(e: &Entry) -> Option<&str> {
    e.cwd.as_deref().filter(|d| !Path::new(d).is_dir())
}

/// When the agent's conversation was last written to, in seconds since 1970.
fn active_at(c: &Ctx, e: &Entry) -> Option<i64> {
    last_model::active_at(&c.reg, c.reg.get(&e.account)?, e.session.as_deref()?)
}

/// `t107 build-r1`, or the address alone.
fn called(e: &Entry) -> String {
    match &e.name {
        Some(name) => format!("{} {name}", e.terminal),
        None => e.terminal.clone(),
    }
}

/// An automatic save, as the layout's timer asks for one: written only when
/// one is due. The layout and the login service both ask every minute; the
/// state lock lets one write at a time, and the time between saves lets
/// only the first write in each.
/// `hold`: asked again after the scan, right before the write; true holds
/// the write back (the login service asks whether the machine goes down).
pub(crate) fn auto_save(c: &Ctx, hold: &dyn Fn() -> bool) -> Result<Saved> {
    herdr_closed::with_state_lock(|| save(c, true, false, Some(hold)))
}

/// The rows of `snapshot` that wait for a restore.
pub(crate) fn waiting_rows(snapshot: &Snapshot) -> Vec<&Entry> {
    snapshot
        .terminals
        .iter()
        .filter(|e| e.waiting_since.is_some())
        .collect()
}

/// `cswap herdr save`.
pub fn save_cmd(auto: bool, changed: bool, as_json: bool) -> Result<()> {
    let (c, s, restore_by, plain_waiting) = herdr_closed::with_state_lock(|| {
        let c = Ctx::load()?;
        // An automatic save is not written while the machine goes down: its
        // agents are ending. One asked for by hand is.
        let going_down: &dyn Fn() -> bool = &crate::herdr_service::shutdown::going_down;
        let s = save(
            &c,
            auto || changed,
            changed,
            (auto || changed).then_some(going_down),
        )?;
        // Who restores after this start of herdr. Best effort: the layout
        // asks again, with --claim, before it restores anything.
        let now = c.now.timestamp();
        let core = core(now).ok();
        let restore_by = core
            .as_ref()
            .and_then(|core| claim::owner(core, now).ok())
            .flatten();
        // Unknown when herdr does not answer: none is restored then.
        let plain_waiting = match (&s.snapshot, &core) {
            (Some(snapshot), Some(core)) => plain_restore::waiting(snapshot, core.started).len(),
            _ => 0,
        };
        Ok((c, s, restore_by, plain_waiting))
    })?;
    let terminals = s.snapshot.as_ref().map_or(&[][..], |f| &f.terminals);
    let saved_at = s.snapshot.as_ref().map(|f| f.saved_at);
    let waiting = s.snapshot.as_ref().map_or(0, Snapshot::waiting);
    if as_json {
        let v = json!({
            "file": file(false),
            "wrote": s.wrote.word(),
            // How many agents wait for a restore: the rows with
            // `waiting_since`. `agents` counts every row.
            "waiting": waiting,
            // How many plain terminals wait for a restore: `restore
            // --plain` brings them back, whatever the sleep settings say.
            "plain_waiting": plain_waiting,
            // Does one wait that no restore has tried? A layout from before
            // `waiting` restores the whole list for each save that says so,
            // and would never stop over an agent that cannot come back.
            "pending": terminals
                .iter()
                .any(|e| e.waiting_since.is_some() && e.restore_error.is_none()),
            "every_minutes": c.settings.herdr_save_minutes,
            // Who restores the agents that wait, after this start of
            // herdr: "service" (cswap's login service), "window" (a
            // layout claimed it), or null when nobody has yet.
            "restore_by": restore_by.map(By::word),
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
    let count = |n: usize| format!("{n} agent{}", if n == 1 { "" } else { "s" });
    let agents = count(terminals.len() - waiting);
    let when = saved_at.map_or_else(|| "never".to_string(), |at| ago(&c, at));
    match s.wrote {
        Wrote::Yes => println!("Saved {agents} in {}.", file(false).display()),
        Wrote::Off => println!("Automatic saving is off. Last save: {when}."),
        Wrote::NotDue => println!(
            "Not due: the last save is from {when}, and cswap saves every {} min.",
            c.settings.herdr_save_minutes
        ),
        Wrote::Held => println!("Not saved: the system is shutting down. Last save: {when}."),
    }
    if waiting > 0 {
        println!(
            "Not back yet after a stop of herdr: {}. `cswap herdr restore` brings them back, and \
             `cswap herdr restore <terminal> --dismiss` takes one off the list.",
            count(waiting)
        );
    }
    if s.wrote != Wrote::Yes {
        return Ok(());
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
            c.p.dim(&if e.waiting_since.is_some() {
                format!("{talk} · waits for a restore")
            } else {
                talk
            })
        );
    }
    Ok(())
}

/// `cswap herdr restore <t> --dismiss`: take these out of the save, which
/// keeps them until they are back otherwise. None goes when one of them does
/// not wait: the next save would list a running one again anyway.
pub fn dismiss_cmd(which: &[String], as_json: bool) -> Result<()> {
    let gone = herdr_closed::with_state_lock(|| {
        let now = Ctx::load()?.now.timestamp();
        let mut snapshot = current()?.context("nothing is saved")?;
        let stopped = snapshot.before_stop(core_started(now)?);
        let waits = |e: &Entry, o: &String| {
            (*o == e.terminal || Some(o) == e.name.as_ref())
                && stopped.or(e.waiting_since).is_some()
        };
        let started = core_started(now)?;
        let plain_waits = |r: &Plain, o: &String| {
            (*o == r.terminal
                || Some(o) == r.name.as_ref()
                || Some(o) == r.label.as_ref()
                || *o == r.key())
                && plain_restore::waits(&snapshot, r, started).is_some()
        };
        if let Some(o) = which.iter().find(|o| {
            !snapshot.terminals.iter().any(|e| waits(e, o))
                && !snapshot.plain.iter().any(|r| plain_waits(r, o))
        }) {
            bail!("{o} does not wait for a restore");
        }
        let (gone_plain, kept_plain): (Vec<_>, Vec<_>) = snapshot
            .plain
            .clone()
            .into_iter()
            .partition(|r| which.iter().any(|o| plain_waits(r, o)));
        let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut snapshot.terminals)
            .into_iter()
            .partition(|e| which.iter().any(|o| waits(e, o)));
        snapshot.terminals = kept;
        snapshot.plain = kept_plain;
        fsx::write_json(&file(false), &snapshot)?;
        Ok((gone, gone_plain))
    })?;
    let (gone, gone_plain) = gone;
    if as_json {
        let v = json!({
            "dismissed": gone.iter().map(|e| &e.terminal).collect::<Vec<_>>(),
            "dismissed_plain": gone_plain.iter().map(Plain::key).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
    } else {
        for e in &gone {
            println!("Dismissed {}.", called(e));
        }
        for r in &gone_plain {
            let who = r.label.as_ref().or(r.name.as_ref()).unwrap_or(&r.terminal);
            println!("Dismissed terminal {who}.");
        }
    }
    Ok(())
}

/// What a restore came to.
pub(crate) enum Restore {
    /// It was the automatic one after a stop, and someone else does that.
    GaveWay(By),
    Done(Snapshot, Vec<Outcome>, Vec<Back>),
}

/// Did this agent come back, or is it there already?
pub(crate) fn came_back(did: &Did) -> bool {
    matches!(
        did,
        Did::There { .. } | Did::Typed { started: true } | Did::Run { .. }
    )
}

/// Should it have come back, and did not? Worth another try.
pub(crate) fn failed(did: &Did) -> bool {
    matches!(did, Did::Failed(_) | Did::Typed { started: false })
}

/// Restore under the state lock. `only`: these rows, or all when empty.
/// `claim`: this is the automatic restore after a stop, by `By`, which
/// gives way to whoever claimed it first (see `herdr_service::claim`). It
/// then restores the rows in `only`, or with none named the rows that wait.
pub(crate) fn restore_locked(only: &[String], how: How, by: Option<By>) -> Result<(Ctx, Restore)> {
    herdr_closed::with_state_lock(|| {
        let c = Ctx::load()?;
        let now = c.now.timestamp();
        let claimed: Option<(Claim, i64)> = match by {
            None => None,
            Some(by) => {
                let core = core(now)?;
                match claim::take(by, &core, now)? {
                    Ok(claimed) => Some((claimed, core.started)),
                    Err(owner) => return Ok((c, Restore::GaveWay(owner))),
                }
            }
        };
        // The automatic restore picks the rows that wait: with none named
        // all of them, else the named ones that still wait (one may have
        // been restored or dismissed since). With saving off the save on
        // disk has no marks, and every row of a save from before this start
        // of herdr waits, as `dismiss_cmd` counts them.
        let picked: Vec<String>;
        let mut how = how;
        let only = if let Some((_, started)) = &claimed {
            let snapshot = current()?.context("nothing is saved")?;
            let stopped = snapshot.before_stop(*started);
            let waits = |e: &&Entry| stopped.or(e.waiting_since).is_some();
            let named = |e: &&Entry| {
                only.is_empty()
                    || only
                        .iter()
                        .any(|o| *o == e.terminal || Some(o) == e.name.as_ref())
            };
            picked = snapshot
                .terminals
                .iter()
                .filter(waits)
                .filter(named)
                .map(|e| e.terminal.clone())
                .collect();
            // No agent waits: the plain terminals that do, alone.
            if picked.is_empty() {
                if plain_restore::waiting(&snapshot, *started).is_empty() {
                    return Ok((c, Restore::Done(snapshot, Vec::new(), Vec::new())));
                }
                how.plain_only = true;
            }
            &picked[..]
        } else {
            only
        };
        let result = restore(&c, only, how, claimed.is_some()).and_then(|result| {
            // Keep the restored save as the previous one, and include agents
            // just launched that are not yet visible in the process scan.
            // Not for the plain terminals alone: the agents that wait stay.
            if !how.dry_run && only.is_empty() && !how.previous && !how.plain_only {
                save_after_restore(&result.1, false)?;
            } else if !how.dry_run {
                note_restored(&result.1, how.previous)?;
            }
            // The save before is never written: only the last save waits.
            if !how.dry_run && !how.previous {
                note_plain(&result.2)?;
            }
            Ok(result)
        });
        if let Some((claimed, _)) = &claimed {
            // The counts are of agents: a try for plain terminals alone
            // leaves the last ones as they are.
            let (counts, error) = match &result {
                Ok(_) if how.plain_only => (None, None),
                Ok((_, done, _)) => {
                    let back = done.iter().filter(|o| came_back(&o.did)).count();
                    (Some((back, done.len() - back)), None)
                }
                Err(err) => (Some((0, 0)), Some(format!("{err:#}"))),
            };
            // When it ended, not when it began: the next round counts from here.
            let ended = chrono::Utc::now().timestamp();
            if let Err(err) = claim::note_try(claimed, counts, error, ended) {
                eprintln!("cswap: could not write down the restore: {err:#}");
            }
        }
        let (snapshot, done, plain) = result?;
        if !how.dry_run {
            crate::herdr_address::tell(&done);
        }
        Ok((c, Restore::Done(snapshot, done, plain)))
    })
}

/// `cswap herdr restore`. False when an agent should have come back and did
/// not. `by`: see [`restore_locked`].
pub fn restore_cmd(only: &[String], how: How, by: Option<By>, as_json: bool) -> Result<bool> {
    let (c, (snapshot, done, plain)) = match restore_locked(only, how, by)? {
        (c, Restore::Done(snapshot, done, plain)) => (c, (snapshot, done, plain)),
        (c, Restore::GaveWay(owner)) => {
            if as_json {
                let v = json!({
                    "claimed_by": owner.word(),
                    "now": c.now.timestamp(),
                    "dry_run": how.dry_run,
                    "previous": how.previous,
                    "asleep": how.asleep,
                    "ok": true,
                    "terminals": [],
                    "plain": [],
                });
                println!("{}", serde_json::to_string_pretty(&v)?);
            } else {
                println!(
                    "Left alone: {} brings the agents back after this start of herdr.",
                    owner.name()
                );
            }
            return Ok(true);
        }
    };
    let ok = how.dry_run
        || !(done.iter().any(|o| failed(&o.did))
            || plain.iter().any(|b| matches!(b.did, Did::Failed(_))));
    if as_json {
        let known = Moves::load();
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
                    Did::Skipped(why) | Did::There { why, .. } => {
                        ("skipped", Some(why.clone()), None, None)
                    }
                    Did::Failed(why) => ("failed", Some(why.clone()), None, None),
                };
                json!({
                    "terminal": o.saved.terminal,
                    // It ended with a stop, or a restore failed, and it is
                    // not back: `--dismiss` takes it out of the save.
                    "waiting": o.saved.waiting_since.is_some()
                        && !matches!(o.did, Did::There { .. })
                        && (how.dry_run
                            || !matches!(o.did, Did::Run { .. } | Did::Typed { started: true })),
                    "restore_error": o.saved.restore_error,
                    "name": o.entry.name,
                    "agent": o.entry.agent,
                    "agent_name": agent_name(&o.entry),
                    "account": o.entry.account_name,
                    "session": o.entry.session,
                    "did": what,
                    // A skipped agent that is there already: "running" or
                    // "asleep". Null for one that something else stops.
                    "there": match &o.did {
                        Did::There { asleep: true, .. } => Some("asleep"),
                        Did::There { asleep: false, .. } => Some("running"),
                        _ => None,
                    },
                    // Can an agent asleep there wake? `why` says what stops
                    // it. Null for one that is not asleep there.
                    "can_wake": matches!(o.did, Did::There { asleep: true, .. })
                        .then(|| gone_folder(&o.entry).is_none_or(|d| known.now(d).is_some())),
                    // As it comes back: a restore decided that already, and a
                    // pinned one is awake even with `--asleep`.
                    "asleep": o.entry.asleep,
                    "pinned": o.entry.pinned,
                    "now": address,
                    "started": started,
                    "why": note.or_else(|| if how.dry_run {
                        o.saved.restore_error.as_ref().map(|why| format!("Last restore failed • {why}"))
                    } else {
                        None
                    }),
                    // Claude asks something cswap left to a person.
                    "note": o.note,
                    "line": o.line,
                    "manual": o.manual,
                    "cwd": o.entry.cwd,
                    // What a list of them sorts and groups by: the
                    // conversation's title, when it was last active, and
                    // the herdr space it was in, by id and as "space / tab".
                    "title": herdr_sleep::held_title(&c.reg, &o.entry),
                    "active_at": active_at(&c, &o.entry),
                    "space": o.entry.space,
                    "place": o.entry.place,
                })
            })
            .collect();
        let v = json!({
            // Who restored: the one named with --claim, or null.
            "claimed_by": by.map(By::word),
            "saved_at": snapshot.saved_at,
            "now": c.now.timestamp(),
            "dry_run": how.dry_run,
            "previous": how.previous,
            "asleep": how.asleep,
            "ok": ok,
            "terminals": rows,
            // The plain terminals it brought back, or tried to.
            "plain": plain.iter().map(plain_json).collect::<Vec<_>>(),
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
            if e.asleep { ", asleep" } else { "" }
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
            Did::Skipped(why) | Did::There { why, .. } => {
                c.p.dim(&format!("left alone: {why}"))
            }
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
    if done.is_empty() && plain.is_empty() {
        println!("{}", c.p.dim("The save lists no agent."));
    }
    for b in &plain {
        let who = b
            .row
            .label
            .as_ref()
            .or(b.row.name.as_ref())
            .unwrap_or(&b.row.terminal);
        let what = match &b.did {
            Did::Typed { .. } if how.dry_run => format!("type `{}` at its shell", b.line),
            Did::Run { .. } if how.dry_run => "start a new terminal for it".to_string(),
            Did::Typed { .. } => format!("back, `{}` typed at its shell", b.line),
            Did::Run { address } => format!("back in a new terminal, {address}"),
            Did::Skipped(why) | Did::There { why, .. } => c.p.dim(&format!("left alone: {why}")),
            Did::Failed(why) => c.p.warn(&format!("not started: {why}")),
        };
        println!("{}  {what}", c.p.bold(&format!("terminal {who}")));
        if let Some(note) = &b.note {
            println!("  {}", c.p.warn(&format!("{note}.")));
        }
        if how.dry_run && matches!(b.did, Did::Run { .. }) {
            println!("  {}", c.p.dim(&b.line));
        }
    }
    Ok(ok)
}

/// One plain terminal of a restore, as `restore --json` lists it.
fn plain_json(b: &Back) -> Value {
    let (did, why, now) = match &b.did {
        Did::Typed { .. } => ("typed", None, Some(b.row.terminal.clone())),
        Did::Run { address } => ("run", None, Some(address.clone()).filter(|a| !a.is_empty())),
        Did::There { why, .. } => ("there", Some(why.clone()), Some(b.row.terminal.clone())),
        Did::Skipped(why) => ("skipped", Some(why.clone()), None),
        Did::Failed(why) => ("failed", Some(why.clone()), None),
    };
    json!({
        "key": b.row.key(),
        "terminal": b.row.terminal,
        "name": b.row.name,
        "label": b.row.label,
        "program": b.row.program,
        "cwd": b.row.cwd,
        "policy": b.row.policy.word(),
        "did": did,
        "why": why,
        "now": now,
        // Is it still to come back: a later restore tries it again.
        "waiting": b.still_waits(),
        "line": b.line,
        "note": b.note,
        "space": b.row.space,
        "place": b.row.place,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The save turns herdr's keep off for a plain terminal of this computer
    /// set not to come back that herdr still keeps, one call each, and goes
    /// on past a failure. Never for one not kept, one set to come back, a
    /// sleeper, an agent or another computer's.
    #[cfg(unix)]
    #[test]
    fn a_save_stops_herdr_keeping_a_plain_terminal_set_not_to_come_back() {
        use std::os::unix::fs::PermissionsExt;
        let sb = crate::testutil::Sandbox::new();
        let dir = sb.root().to_path_buf();
        let hc = dir.join("hc");
        let script = format!(
            r#"#!/bin/sh
d='{}'
echo "$*" >> "$d/calls"
case "$1" in
  ls) cat "$d/ls.json" ;;
  get) [ -f "$d/$2.json" ] || exit 3; cat "$d/$2.json" ;;
  keep) [ "$3" = t7 ] && {{ echo "no such terminal" >&2; exit 1; }}; echo '{{}}' ;;
esac
"#,
            dir.display()
        );
        std::fs::write(&hc, script).unwrap();
        std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::env::set_var("CSWAP_HC", &hc);
        let addresses = ["t1", "t2", "t3", "t4", "t5", "box/t6", "t7"];
        let ls = serde_json::json!({"terminals": addresses.iter().map(|a| serde_json::json!({"address": a})).collect::<Vec<_>>()});
        std::fs::write(dir.join("ls.json"), ls.to_string()).unwrap();
        let none = serde_json::json!({"where": "s / tab", herdr_plain::POLICY_LABEL: "none"});
        let term = |address: &str, keep: bool, labels: &Value, front: Value, extra: Value| {
            let mut v = serde_json::json!({
                "address": address, "state": "live", "keep": keep, "argv": ["/usr/bin/zsh"],
                "pid": 10, "cwd": "/", "created_ms": 1, "labels": labels, "foreground": front,
            });
            for (k, x) in extra.as_object().unwrap() {
                v[k] = x.clone();
            }
            std::fs::write(dir.join(format!("{address}.json")), v.to_string()).unwrap();
        };
        let shell = serde_json::json!({"pid": 10, "name": "zsh", "argv": ["-zsh"], "cwd": "/"});
        let no = serde_json::json!({});
        term("t1", true, &none, shell.clone(), no.clone());
        term("t2", false, &none, shell.clone(), no.clone()); // not kept now
        let shown = serde_json::json!({"where": "s / tab"});
        term("t3", true, &shown, shell.clone(), no.clone()); // set to come back
        let sleeper = serde_json::json!({"pid": 11, "name": "cswap", "argv": ["cswap", "herdr", "sleeper", "x"], "cwd": "/"});
        term("t4", true, &none, sleeper, no.clone());
        term(
            "t5",
            true,
            &none,
            shell.clone(),
            serde_json::json!({"status": {"state": "idle"}}),
        ); // an agent
        term("t7", true, &none, shell, no);
        let c = Ctx::load().unwrap();
        let (rows, _) = plain_now(&c, &[], None);
        let calls = std::fs::read_to_string(dir.join("calls")).unwrap();
        let keeps: Vec<_> = calls.lines().filter(|l| l.starts_with("keep")).collect();
        assert_eq!(keeps, ["keep --off t1", "keep --off t7"], "{calls}");
        assert!(
            !calls.contains("box/t6"),
            "another computer's is never looked at: {calls}"
        );
        // The failure on t7 is passed over: the save has its rows.
        let saved: Vec<_> = rows.iter().map(|r| r.terminal.as_str()).collect();
        assert!(saved.contains(&"t1") && saved.contains(&"t7"), "{saved:?}");
        assert!(
            !saved.contains(&"t5") && !saved.contains(&"t4"),
            "{saved:?}"
        );
    }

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
            let e = Entry {
                asleep,
                ..entry("t7", None)
            };
            for destination in [
                Destination::Saved {
                    parent: None,
                    terminal: None,
                },
                Destination::Closed(None),
            ] {
                let r = restore_one(&c, &e, destination, How::default());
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
            pinned: false,
            space: None,
            place: None,
            waiting_since: None,
            restore_error: None,
            displaced_from: None,
            resume_pid: None,
        }
    }

    #[test]
    fn codex_is_told_its_new_folder_and_the_others_just_start_in_it() {
        let sb = crate::testutil::Sandbox::new();
        let text = |p: std::path::PathBuf| p.to_str().unwrap().to_string();
        let (old, new) = (sb.root().join("a/app"), sb.root().join("b/app"));
        std::fs::create_dir_all(&new).unwrap();
        let (old, new) = (text(old), text(new));
        let mut moves = Moves::default();
        moves.learn(&old, &new);
        let mut e = entry("t7", None);
        e.cwd = Some(old.clone());
        e.options = ["--model", "m", "-C", &old, "--cd=/x"]
            .map(Into::into)
            .to_vec();
        let (claude, note) = where_now(&e, &moves);
        assert_eq!(
            (claude.cwd.as_ref(), &claude.options),
            (Some(&new), &e.options)
        );
        assert!(note.unwrap().contains("was moved"));
        e.agent = "codex".into();
        let codex = where_now(&e, &moves).0;
        assert_eq!(codex.options, ["--cd", &new, "--model", "m"]);
        // In its own folder nothing changes, and nothing is said.
        let (same, note) = where_now(&codex, &moves);
        assert_eq!((same, note), (codex, None));
    }

    #[test]
    fn an_unknown_saved_row_never_replaces_a_known_occupant() {
        let running = entry("t7", None);
        let mut old = running.clone();
        old.session = None;
        old.conversation = "unknown".into();
        old.resume.clear();
        old.restore_error = Some("unknown conversation".into());
        old.waiting_since = Some(1000);
        for stopped in [None, Some(1000)] {
            let mut live = vec![running.clone()];
            retain_missing(&mut live, std::slice::from_ref(&old), stopped);
            assert_eq!(live, std::slice::from_ref(&running));
        }
    }

    #[test]
    fn a_different_process_does_not_inherit_the_saved_session() {
        let mut known = entry("t7", None);
        known.resume_pid = Some(100);
        let mut new = known.clone();
        new.session = None;
        new.resume.clear();
        new.resume_pid = Some(101);
        let old = snap(vec![known]);
        preserve_starting_sessions(std::slice::from_mut(&mut new), &old, old.saved_at - 1);
        assert!(new.session.is_none());
        new.resume_pid = Some(100);
        preserve_starting_sessions(std::slice::from_mut(&mut new), &old, old.saved_at);
        assert!(new.session.is_none(), "a reboot can reuse process IDs");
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

    /// When a restore starts an agent in a new terminal, a plain terminal
    /// that waits under it follows it there; a live one keeps the parent
    /// herdr says it has.
    #[test]
    fn a_waiting_plain_terminal_follows_its_parent_to_its_new_terminal() {
        let plain = |t: &str, waits: bool| -> Plain {
            let mut r: Plain = serde_json::from_value(
                json!({"terminal": t, "policy": "shell", "created_ms": 1, "parent": "t1"}),
            )
            .unwrap();
            r.waiting_since = waits.then_some(5);
            r
        };
        let mut rows = vec![plain("t5", true), plain("t6", false)];
        let done = [Outcome {
            entry: entry("t1", None),
            saved: entry("t1", None),
            did: Did::Run {
                address: "t50".into(),
            },
            parent: None,
            line: String::new(),
            manual: String::new(),
            note: None,
        }];
        assert!(move_plain_parents(&mut rows, &done));
        assert_eq!(rows[0].parent.as_deref(), Some("t50"));
        assert_eq!(rows[1].parent.as_deref(), Some("t1"));
    }

    /// A row that names no agent cswap starts says so, not that its
    /// account is gone.
    #[test]
    fn a_row_that_is_no_agent_says_so() {
        let _sb = crate::testutil::Sandbox::new();
        let c = Ctx::load().unwrap();
        let e = Entry {
            agent: "leaf".into(),
            ..entry("t1", None)
        };
        let destination = Destination::Saved {
            parent: None,
            terminal: None,
        };
        let (did, _, _) = launch_saved(&c, &e, destination, How::default(), &mut None);
        let Did::Skipped(why) = did else {
            panic!("{did:?}");
        };
        assert!(
            why.starts_with("\"leaf\" is not an agent cswap starts: it starts claude"),
            "{why}"
        );
    }

    /// The save and the one before hold folders and command lines: only
    /// their owner reads them.
    #[cfg(unix)]
    #[test]
    fn the_saves_are_written_for_their_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let _sb = crate::testutil::Sandbox::new();
        let first = snap(vec![entry("t1", None)]);
        write_snapshot(None, &first, true, 0).unwrap();
        write_snapshot(Some(&first), &snap(vec![entry("t2", None)]), true, 0).unwrap();
        for previous in [false, true] {
            let mode = std::fs::metadata(file(previous))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "previous: {previous}");
        }
    }

    /// The save before stays within reach when only its plain terminals
    /// differ, as when only its agents do.
    #[test]
    fn a_save_whose_plain_terminals_changed_keeps_the_one_before() {
        let row = |t: &str| -> Plain {
            serde_json::from_value(json!({"terminal": t, "policy": "shell", "created_ms": 1}))
                .unwrap()
        };
        let a = Snapshot {
            plain: vec![row("t1")],
            ..snap(Vec::new())
        };
        let b = Snapshot {
            plain: vec![row("t2")],
            ..snap(Vec::new())
        };
        assert!(lists_differ(&a, &b));
        assert!(!lists_differ(
            &a,
            &Snapshot {
                saved_at: 9,
                ..a.clone()
            }
        ));
        assert!(lists_differ(&a, &snap(vec![entry("t3", None)])));
    }

    /// A file written at second 1000.
    fn snap(terminals: Vec<Entry>) -> Snapshot {
        Snapshot {
            saved_at: 1000,
            terminals,
            plain: Vec::new(),
        }
    }

    /// The agent of `t` in a conversation of its own.
    fn talking(t: &str, parent: Option<&str>) -> Entry {
        Entry {
            session: Some(format!("s-{t}")),
            ..entry(t, parent)
        }
    }

    fn waiting(terminals: &[Entry]) -> Vec<(&str, i64)> {
        terminals
            .iter()
            .filter_map(|e| Some((e.terminal.as_str(), e.waiting_since?)))
            .collect()
    }

    #[test]
    fn an_automatic_save_goes_on_after_a_stop() {
        let full = snap(vec![talking("t1", None), talking("t2", None)]);
        // Due at once when herdr started after the save, however new it is.
        assert_eq!(automatic(Some(&full), 1001, 1000, 10), Wrote::Yes);
        assert_eq!(automatic(Some(&full), 99_999, 2000, 10), Wrote::Yes);
        assert_eq!(automatic(None, 99_999, 2000, 10), Wrote::Yes);
        // With saving off nothing is written, and the answer says who waits.
        assert_eq!(automatic(Some(&full), 99_999, 2000, 0), Wrote::Off);
        let now = marked(&full, &[talking("t2", None)], 2000);
        assert_eq!(waiting(&now.terminals), [("t1", 1000)]);
        assert_eq!(now.waiting(), 1);
        assert_eq!(marked(&full, &[], 500), full, "the same core: none waits");
    }

    /// The rows from before a stop wait beside the live agents, through any
    /// number of saves and stops, and each clears when its conversation is
    /// back, also in another terminal.
    #[test]
    fn a_row_waits_until_its_conversation_is_back() {
        let old = [talking("t1", None), talking("t2", Some("t1"))];
        let new = talking("t5", None);
        let mut saved = vec![new.clone()];
        retain_missing(&mut saved, &old, Some(1000));
        assert_eq!(saved[0], new);
        assert_eq!(waiting(&saved), [("t1", 1000), ("t2", 1000)]);

        // The next save, in the same core: t5 ended and is not kept.
        let mut later = vec![talking("t6", None)];
        retain_missing(&mut later, &saved, None);
        assert_eq!(waiting(&later), [("t1", 1000), ("t2", 1000)]);
        assert!(!later.iter().any(|e| e.terminal == "t5"));

        // t1 is back as t9, and t2 hangs under it there.
        let moved = Entry {
            terminal: "t9".into(),
            ..talking("t1", None)
        };
        let mut back = vec![moved.clone()];
        retain_missing(&mut back, &later, None);
        assert_eq!(back[0], moved);
        assert_eq!(waiting(&back), [("t2", 1000)]);
        assert_eq!(back[1].parent.as_deref(), Some("t9"));

        // Another stop: what ran waits too, and the mark is new for both.
        let mut again = Vec::new();
        retain_missing(&mut again, &back, Some(5000));
        assert_eq!(waiting(&again), [("t9", 5000), ("t2", 5000)]);
    }

    /// Another agent has the terminal of one that waits: both are listed,
    /// and the one that waits has a selector of its own.
    #[test]
    fn a_waiting_row_does_not_give_way_to_another_agent_in_its_terminal() {
        let mut other = talking("t1", None);
        other.session = Some("other".into());
        let mut saved = vec![other.clone()];
        retain_missing(&mut saved, &[talking("t1", None)], Some(1000));
        assert_eq!(saved[0], other);
        assert_eq!(waiting(&saved), [("t1#saved", 1000)]);
        assert_eq!(saved[1].displaced_from.as_deref(), Some("t1"));
        // An agent there whose conversation is not known does not end the wait.
        other.session = None;
        let mut saved = vec![other];
        retain_missing(&mut saved, &[talking("t1", None)], Some(1000));
        assert_eq!(waiting(&saved), [("t1#saved", 1000)]);
    }

    #[test]
    fn an_automatic_save_waits_for_the_time_between_saves() {
        let full = snap(vec![entry("t1", None)]);
        let at = |now, minutes| automatic(Some(&full), now, 500, minutes);
        assert_eq!(at(1599, 10), Wrote::NotDue);
        // An agent that just started is saved at once, but not with saving off.
        assert_eq!(changed_now(Wrote::NotDue, true), Wrote::Yes);
        assert_eq!(changed_now(Wrote::NotDue, false), Wrote::NotDue);
        assert_eq!(changed_now(Wrote::Off, true), Wrote::Off);
        assert_eq!(at(1600, 10), Wrote::Yes);
        assert_eq!(at(1060, 1), Wrote::Yes);
        // Turned off: only a save by hand writes.
        assert_eq!(at(99_999, 0), Wrote::Off);
        assert_eq!(automatic(None, 0, 500, 0), Wrote::Off);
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
