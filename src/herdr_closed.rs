//! An agent whose herdr terminal ends (Ctrl-C, /exit, a tab closed by
//! mistake) is gone from herdr, and with it its row in the cswap layout. Its
//! conversation is not: the save still says which agent, account,
//! conversation and folder it was. So cswap keeps such agents within reach as
//! closed ones for a week, and the layout lists them where they were. A click
//! reopens one: `cswap herdr reopen` starts it again in its conversation,
//! with its closed sub-agents asleep under it (awake when cswap may put none
//! to sleep by itself: see `herdr_sleep::by_itself`).
//!
//! A save lists only what runs, so each save carries the agents that ended
//! since the one before into `herdr-closed.json`. A sub-agent that ended
//! while its parent ran was ended on purpose, and is left out. Forgetting
//! one (the row's ✕, or closing it from the layout) keeps it out.
//!
//! Agents that ended with a stop of herdr belong to `cswap herdr restore`,
//! not to this list: the ones a save keeps for it (`waiting_since`) are not
//! offered here, nor is any of a save from before such a stop.
//!
//! Plain terminals are kept the same way, in an array of their own
//! (`plain`).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::cli::Ctx;
use crate::herdr;
use crate::herdr_saved::{self, Destination, Did, Entry, How, Outcome, Snapshot};
use crate::{fsx, herdr_plain, herdr_sleep, paths};

mod plain;
pub use plain::ClosedPlain;
use plain::PlainForgot;

/// How long a closed agent stays within reach, in seconds.
const KEEP_SECS: i64 = 7 * 86_400;
/// The most closed agents kept; the oldest go first.
const MAX_KEPT: usize = 300;

/// One agent that ended.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Closed {
    #[serde(flatten)]
    pub entry: Entry,
    /// Stable selector. The two addresses in Entry are only historical hints.
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub parent_key: Option<String>,
    /// When it was last seen running, in seconds since 1970.
    pub last_seen: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Forgot {
    session: String,
    /// Older records forgot a session id across all agents.
    #[serde(default)]
    agent: Option<String>,
    at: i64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Book {
    #[serde(default)]
    closed: Vec<Closed>,
    #[serde(default)]
    forgotten: Vec<Forgot>,
    /// Plain terminals, apart so that an older cswap reads the file.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plain: Vec<ClosedPlain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    plain_forgotten: Vec<PlainForgot>,
}

thread_local! {
    /// This thread holds the state lock now.
    static HELD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Hold across a read, any launches, and writes to either herdr state file.
/// Work that already holds it (a restore writing down what it started) runs
/// on in it: a second hold would wait on the first for good.
pub(crate) fn with_state_lock<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    if HELD.with(std::cell::Cell::get) {
        return f();
    }
    struct Release;
    impl Drop for Release {
        fn drop(&mut self) {
            HELD.with(|h| h.set(false));
        }
    }
    fsx::with_lock(&paths::root().join("herdr-state-lock"), || {
        HELD.with(|h| h.set(true));
        let _release = Release;
        f()
    })
}

fn file() -> PathBuf {
    paths::root().join("herdr-closed.json")
}

fn conversation_key(e: &Entry) -> Option<String> {
    e.session.as_ref().map(|s| format!("{}:{s}", e.agent))
}

impl Closed {
    fn from_entry(entry: &Entry, parent_key: Option<String>, last_seen: i64) -> Option<Self> {
        Some(Self {
            key: conversation_key(entry)?,
            entry: entry.clone(),
            parent_key,
            last_seen,
        })
    }
}

fn migrate(book: &mut Book) {
    // A shared last_seen identifies rows written from one old snapshot.
    // Addresses from unrelated snapshots cannot establish a family link.
    let mut keys = HashMap::new();
    for c in &book.closed {
        if let Some(key) = conversation_key(&c.entry) {
            keys.entry((c.last_seen, c.entry.terminal.clone()))
                .and_modify(|other| *other = None)
                .or_insert(Some(key));
        }
    }
    for c in &mut book.closed {
        if !c.key.is_empty() {
            continue;
        }
        if let Some(key) = conversation_key(&c.entry) {
            c.key = key;
        }
        c.parent_key = c
            .entry
            .parent
            .as_ref()
            .and_then(|p| keys.get(&(c.last_seen, p.clone())).cloned().flatten());
    }
}

fn read() -> Result<Book> {
    let mut book = fsx::read_json(&file())?.unwrap_or_default();
    migrate(&mut book);
    Ok(book)
}

fn write(book: &Book) -> Result<()> {
    fsx::write_json(&file(), book)
}

/// Follow the saved terminal hierarchy, including agents without a session.
fn ancestors<'a>(
    entry: &'a Entry,
    entries: &'a HashMap<&str, &Entry>,
) -> impl Iterator<Item = &'a str> {
    std::iter::successors(entry.parent.as_deref(), |p| {
        entries.get(p)?.parent.as_deref()
    })
    .take(32)
}

fn snapshot_rows(save: &Snapshot, live: Option<&HashSet<String>>) -> Vec<(Closed, bool)> {
    let entries: HashMap<_, _> = save
        .terminals
        .iter()
        .map(|e| (e.terminal.as_str(), e))
        .collect();
    save.terminals
        .iter()
        .filter_map(|e| {
            if e.conversation != "open" {
                return None;
            }
            let runs = live.is_some_and(|terms| {
                terms.contains(&e.terminal) || ancestors(e, &entries).any(|p| terms.contains(p))
            });
            let parent_key = ancestors(e, &entries).find_map(|p| conversation_key(entries.get(p)?));
            Some((Closed::from_entry(e, parent_key, save.saved_at)?, runs))
        })
        .collect()
}

fn ended(save: &Snapshot, live: &Live) -> Vec<Closed> {
    let addresses = (save.saved_at > live.started).then_some(&live.terminals);
    snapshot_rows(save, addresses)
        .into_iter()
        .filter_map(|(row, runs)| (!runs).then_some(row))
        .collect()
}

impl Forgot {
    fn matches(&self, e: &Entry) -> bool {
        e.session.as_ref() == Some(&self.session)
            && self.agent.as_ref().is_none_or(|agent| agent == &e.agent)
    }
}

/// Put `add` in the book. What runs again, what was forgotten and what
/// is older than a week go.
fn merge(book: &mut Book, add: Vec<Closed>, live: &Live, now: i64) {
    let mut rows = by_key(std::mem::take(&mut book.closed).into_iter().chain(add));
    book.forgotten.retain(|f| now - f.at < KEEP_SECS);
    rows.retain(|c| {
        now - c.last_seen < KEEP_SECS
            && !live.keys.contains(&c.key)
            && !book.forgotten.iter().any(|f| f.matches(&c.entry))
    });
    rows.sort_by_key(|c| c.last_seen);
    let over = rows.len().saturating_sub(MAX_KEPT);
    rows.drain(..over);
    book.closed = rows;
}

/// Keep the agents that ended between saves. The caller holds the state lock.
pub(crate) fn carry(old: Option<&Snapshot>, new: &Snapshot, started: i64) -> Result<()> {
    let mut live = Live::new(started, &new.terminals);
    if old.is_some_and(|o| o.saved_at > started) {
        live.terminals.extend(herdr::live_addresses()?);
    }
    let add = old.map_or_else(Vec::new, |o| ended(o, &live));
    let add_plain = old.map_or_else(Vec::new, |o| plain::ended(o, started, &live.terminals));
    if add.is_empty() && add_plain.is_empty() && !file().exists() {
        return Ok(());
    }
    let mut book = read()?;
    merge(&mut book, add, &live, new.saved_at);
    let running = new.plain.iter().map(herdr_plain::Plain::key).collect();
    book.plain = plain::merge(
        std::mem::take(&mut book.plain),
        add_plain,
        &mut book.plain_forgotten,
        &running,
        new.saved_at,
    );
    write(&book)
}

struct Live {
    started: i64,
    terminals: HashSet<String>,
    keys: HashSet<String>,
}

impl Live {
    fn new(started: i64, entries: &[Entry]) -> Self {
        Self {
            started,
            // Not an agent that waits for a restore: its address may be
            // another terminal's now.
            terminals: herdr_saved::running_addresses(entries),
            keys: entries.iter().filter_map(conversation_key).collect(),
        }
    }
}

fn by_key(rows: impl IntoIterator<Item = Closed>) -> Vec<Closed> {
    let mut out: Vec<Closed> = Vec::new();
    for c in rows {
        match out.iter_mut().find(|o| o.key == c.key) {
            Some(o) if o.last_seen <= c.last_seen => *o = c,
            Some(_) => {}
            None => out.push(c),
        }
    }
    out
}

fn has_live_ancestor(
    c: &Closed,
    rows: &HashMap<&str, &Closed>,
    live: &Live,
    suppressed: &HashSet<String>,
) -> bool {
    let mut at = c;
    for _ in 0..32 {
        if at.last_seen > live.started
            && at
                .entry
                .parent
                .as_ref()
                .is_some_and(|p| live.terminals.contains(p))
        {
            return true;
        }
        let Some(key) = at.parent_key.as_deref() else {
            break;
        };
        if live.keys.contains(key) || suppressed.contains(key) {
            return true;
        }
        let Some(up) = rows.get(key) else { break };
        at = up;
    }
    false
}

/// Saved rows from before a stop are left to `restore`. The book can contain
/// older rows as well: only their conversations identify them after a stop.
fn listing(book: &Book, save: Option<&Snapshot>, live: &Live, now: i64) -> Vec<Closed> {
    let mut suppressed = HashSet::new();
    let save = save.filter(|s| s.saved_at > live.started);
    let waits: HashSet<_> = save
        .iter()
        .flat_map(|s| &s.terminals)
        .filter(|e| e.waiting_since.is_some())
        .filter_map(conversation_key)
        .collect();
    let saved = save
        .into_iter()
        .flat_map(|s| snapshot_rows(s, Some(&live.terminals)))
        .map(|(row, runs)| {
            if runs {
                suppressed.insert(row.key.clone());
            }
            row
        });
    let all = by_key(book.closed.iter().cloned().chain(saved));
    let rows = all.iter().map(|c| (c.key.as_str(), c)).collect();
    all.iter()
        .filter(|c| {
            !c.key.is_empty()
                && c.entry.conversation == "open"
                && (c.last_seen <= live.started || !live.terminals.contains(&c.entry.terminal))
                && !live.keys.contains(&c.key)
                && !suppressed.contains(&c.key)
                && !waits.contains(&c.key)
                && now - c.last_seen < KEEP_SECS
                && !book.forgotten.iter().any(|f| f.matches(&c.entry))
                && !has_live_ancestor(c, &rows, live, &suppressed)
        })
        .cloned()
        .collect()
}

/// What the closed list offers now.
pub struct Listed {
    pub agents: Vec<Closed>,
    pub plain: Vec<ClosedPlain>,
}

/// The closed agents and plain terminals to offer now. The caller holds
/// the state lock.
fn closed(c: &Ctx) -> Result<Listed> {
    let book = read()?;
    let save = herdr_saved::current()?;
    let started = herdr_saved::core_started(c.now.timestamp())?;
    let taken: Vec<_> = herdr_saved::taken(c)?.into_iter().map(|(e, _)| e).collect();
    let mut live = Live::new(started, &taken);
    live.terminals.extend(herdr::live_addresses()?);
    // A newly reopened terminal can be live before its process is visible.
    if let Some(save) = save.as_ref().filter(|s| s.saved_at > started) {
        live.keys.extend(
            save.terminals
                .iter()
                .filter(|e| live.terminals.contains(&e.terminal))
                .filter_map(conversation_key),
        );
    }
    let plain = plain::listing(
        &book.plain,
        &book.plain_forgotten,
        save.as_ref(),
        started,
        &live.terminals,
        c.now.timestamp(),
    );
    Ok(Listed {
        agents: listing(&book, save.as_ref(), &live, c.now.timestamp()),
        plain,
    })
}

/// Resolve old CLI aliases only when they identify a single conversation.
fn select<'a>(all: &'a [Closed], which: &str) -> Result<Option<&'a Closed>> {
    if let Some(row) = all.iter().find(|c| c.key == which) {
        return Ok(Some(row));
    }
    let mut matches = all
        .iter()
        .filter(|c| c.entry.terminal == which || c.entry.name.as_deref() == Some(which));
    let row = matches.next();
    if matches.next().is_some() {
        bail!("{which} matches several conversations: use the key from `cswap herdr closed`");
    }
    Ok(row)
}

/// Append descendants in parent-first order, visiting each conversation once.
fn with_subs<'a>(all: &'a [Closed], mut out: Vec<&'a Closed>) -> Vec<&'a Closed> {
    let mut i = 0;
    while i < out.len() {
        for e in all {
            if e.parent_key.as_deref() == Some(out[i].key.as_str())
                && !out.iter().any(|o| o.key == e.key)
            {
                out.push(e);
            }
        }
        i += 1;
    }
    out
}

/// Keep these agents and their sub-agents out of the closed list.
fn forget(c: &Ctx, which: &[String]) -> Result<Vec<String>> {
    let mut book = read()?;
    let saved = herdr_saved::current()?;
    let now = c.now.timestamp();
    let (started, running) = if which.iter().any(|w| w.starts_with("live:")) {
        let started = herdr_saved::core_started(now)?;
        let terminals = herdr_saved::taken(c)?.into_iter().map(|(e, _)| e).collect();
        (
            started,
            Some(Snapshot {
                saved_at: now,
                terminals,
                plain: Vec::new(),
            }),
        )
    } else {
        (0, None)
    };
    let saved_rows = saved
        .iter()
        .chain(&running)
        .flat_map(|s| snapshot_rows(s, None).into_iter().map(|(row, _)| row));
    let all = by_key(book.closed.iter().cloned().chain(saved_rows));
    let mut roots = Vec::new();
    // The selectors that may name a plain terminal: every `live:` one, and
    // the others that named no agent.
    let mut for_plain = Vec::new();
    for selector in which {
        let row = match selector.strip_prefix("live:") {
            // Sidebar close uses addresses from the current herdr core only.
            Some(address) => all
                .iter()
                .filter(|r| r.last_seen > started && r.entry.terminal == address)
                .max_by_key(|r| r.last_seen),
            None => select(&all, selector)?,
        };
        if row.is_none() || selector.starts_with("live:") {
            for_plain.push(selector.clone());
        }
        if let Some(row) = row.filter(|r| !roots.iter().any(|o: &&Closed| o.key == r.key)) {
            roots.push(row);
        }
    }
    let picked = with_subs(&all, roots);
    let mut sessions = forget_in(&mut book, picked.iter().map(|row| &row.entry), now);
    // A plain terminal's address or name is looked up in what the list
    // shows, which needs to know when herdr started.
    let plain_started = if running.is_some() {
        Some(started)
    } else if for_plain.iter().any(|w| !w.starts_with("term:")) {
        herdr_saved::core_started(now).ok()
    } else {
        None
    };
    let live: HashSet<String> = match plain_started {
        Some(_) => herdr::live_addresses()?.into_iter().collect(),
        None => HashSet::new(),
    };
    let keys = plain::keys_of(
        &for_plain,
        saved.as_ref(),
        plain_started.map(|at| (at, &live)),
        &book.plain,
    )?;
    plain::forget(&mut book.plain, &mut book.plain_forgotten, &keys, now);
    if !sessions.is_empty() || !keys.is_empty() {
        write(&book)?;
    }
    sessions.sort();
    sessions.dedup();
    sessions.extend(keys);
    Ok(sessions)
}

/// Keep `entries`' conversations out of the book from now on, and take
/// their rows out. The sessions forgotten.
fn forget_in<'a>(
    book: &mut Book,
    entries: impl Iterator<Item = &'a Entry>,
    now: i64,
) -> Vec<String> {
    book.forgotten.retain(|f| now - f.at < KEEP_SECS);
    let mut sessions = Vec::new();
    for e in entries {
        let Some(session) = &e.session else {
            continue;
        };
        sessions.push(session.clone());
        if !book.forgotten.iter().any(|f| f.matches(e)) {
            book.forgotten.push(Forgot {
                session: session.clone(),
                agent: Some(e.agent.clone()),
                at: now,
            });
        }
    }
    if !sessions.is_empty() {
        merge(book, Vec::new(), &Live::new(0, &[]), now);
    }
    sessions
}

/// The conversations a reopen brought back as another one: Claude copied
/// them to the account they run on now, and the copy goes on in their
/// place, so they are not closed agents to offer any more.
fn copied_away(done: &[Outcome]) -> impl Iterator<Item = &Entry> {
    done.iter()
        .filter(|o| {
            let back = match &o.did {
                Did::Run { address } => !address.is_empty(),
                Did::Typed { started } => *started,
                _ => false,
            };
            back && o.saved.session.is_some() && o.entry.session != o.saved.session
        })
        .map(|o| &o.saved)
}

/// A picked child brings its closed ancestors and their other children.
fn tree_of<'a>(list: &'a [Closed], which: &str) -> Result<Vec<&'a Closed>> {
    let mut root = select(list, which)?.with_context(|| {
        format!("{which} is not a closed agent cswap can reopen: `cswap herdr closed` lists them")
    })?;
    for _ in 0..32 {
        let Some(up) = list
            .iter()
            .find(|c| Some(c.key.as_str()) == root.parent_key.as_deref())
        else {
            break;
        };
        root = up;
    }
    Ok(with_subs(list, vec![root]))
}

/// What a reopen did.
pub struct Reopened {
    /// The agent picked, as it was saved.
    pub entry: Entry,
    /// Its terminal now, when it came back.
    pub address: Option<String>,
    pub done: Vec<Outcome>,
}

/// Start the closed agent `which` again in its conversation, in a new
/// terminal, with its closed sub-agents asleep under it.
fn reopen(c: &Ctx, list: &[Closed], which: &str) -> Result<Reopened> {
    let tree = tree_of(list, which)?;
    let mut moved: HashMap<String, String> = HashMap::new();
    let mut done = Vec::new();
    let how = How::default();
    let folders = crate::folders::Moves::load();
    for (i, row) in tree.iter().enumerate() {
        // The one clicked comes back awake; its sub-agents wait asleep, when
        // the settings let cswap put them to sleep by itself. Each on the
        // account that owns its conversation, so Claude does not ask.
        let e = herdr_saved::as_resumed(
            c,
            &Entry {
                asleep: i > 0 && herdr_sleep::by_itself(&c.settings, row.entry.pinned),
                ..row.entry.clone()
            },
        );
        let (e, went) = herdr_saved::where_now(&e, &folders);
        if e.asleep && !cfg!(target_os = "linux") {
            continue;
        }
        let parent = row.parent_key.as_ref().and_then(|p| moved.get(p)).cloned();
        let (did, line, note, entry) = if i > 0 && parent.is_none() {
            (
                Did::Skipped("its parent did not reopen".into()),
                String::new(),
                None,
                e.clone(),
            )
        } else {
            let r = herdr_saved::restore_one(c, &e, Destination::Closed(parent.as_deref()), how);
            let entry = r.entry(&e);
            let note = r.note.or(went.filter(|_| herdr_saved::came_back(&r.did)));
            (r.did, r.line, note, entry)
        };
        if let Did::Run { address } = &did {
            moved.insert(row.key.clone(), address.clone());
        }
        done.push(Outcome {
            manual: herdr_saved::manual_line(c, &e),
            saved: row.entry.clone(),
            entry,
            parent,
            did,
            line,
            note,
        });
        if i == 0 && moved.is_empty() {
            break;
        }
    }
    let address = moved.remove(&tree[0].key);
    if address.is_some() {
        // Save while the lock is still held, before another reopen can list.
        herdr_saved::save_after_restore(&done, true)?;
    }
    if copied_away(&done).next().is_some() {
        let mut book = read()?;
        forget_in(&mut book, copied_away(&done), c.now.timestamp());
        write(&book)?;
    }
    // As it was closed: its key is the one the list knows.
    let entry = done[0].saved.clone();
    Ok(Reopened {
        entry,
        address,
        done,
    })
}

fn did_json(d: &Did) -> (&'static str, Option<String>) {
    match d {
        Did::Typed { started: true } => ("typed", None),
        Did::Typed { started: false } => ("failed", Some("not seen running yet".to_string())),
        Did::Run { .. } => ("run", None),
        Did::Skipped(why) | Did::There { why, .. } => ("skipped", Some(why.clone())),
        Did::Failed(why) => ("failed", Some(why.clone())),
    }
}

/// A closed plain terminal as the layout reads it: its row, marked plain.
fn plain_json(k: &ClosedPlain) -> Result<Value> {
    let mut v = serde_json::to_value(k)?;
    v["plain"] = json!(true);
    v["parent_key"] = Value::Null;
    Ok(v)
}

/// `cswap herdr closed`.
pub fn closed_cmd(forget_these: &[String], as_json: bool) -> Result<()> {
    if !forget_these.is_empty() {
        let gone = with_state_lock(|| forget(&Ctx::load()?, forget_these))?;
        if as_json {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({ "forgotten": gone }))?
            );
        } else if gone.is_empty() {
            println!("Nothing to forget: none of them is a closed agent or terminal.");
        } else {
            println!("Forgot {} closed agent(s) and terminal(s).", gone.len());
        }
        return Ok(());
    }
    let (c, list) = with_state_lock(|| {
        let c = Ctx::load()?;
        let list = closed(&c)?;
        Ok((c, list))
    })?;
    if as_json {
        let mut rows = list
            .agents
            .iter()
            .map(serde_json::to_value)
            .collect::<Result<Vec<_>, _>>()?;
        for k in &list.plain {
            rows.push(plain_json(k)?);
        }
        let v = json!({ "now": c.now.timestamp(), "closed": rows });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if list.agents.is_empty() && list.plain.is_empty() {
        println!("No closed agents or terminals.");
        return Ok(());
    }
    for k in &list.agents {
        let e = &k.entry;
        let name = e.name.as_deref().unwrap_or("");
        let place = e.place.as_deref().unwrap_or("no space");
        println!(
            "{}  {:<20} {} on {} · {}{}",
            k.key,
            name,
            e.agent,
            e.account_name,
            place,
            k.parent_key
                .as_deref()
                .map_or_else(String::new, |p| format!(" · under {p}"))
        );
    }
    for k in &list.plain {
        let r = &k.row;
        let name = r.label.as_deref().or(r.name.as_deref()).unwrap_or("");
        let what = match r.rerun() {
            Some(argv) => format!("runs {} again", herdr_saved::quoted(argv)),
            None => format!(
                "{} in {}",
                r.program.as_deref().unwrap_or("shell"),
                r.cwd.as_deref().unwrap_or("~")
            ),
        };
        let place = r.place.as_deref().unwrap_or("no space");
        println!("{}  {name:<20} {what} · {place}", k.key);
    }
    println!(
        "{}",
        c.p.dim("`cswap herdr reopen <key>` brings one back: an agent in its conversation, a terminal in its folder.")
    );
    Ok(())
}

/// What a reopen did: an agent and its sub-agents, or a plain terminal.
enum Reopen {
    Agent(Reopened),
    Plain {
        row: ClosedPlain,
        address: Option<String>,
        started: herdr_plain::Started,
    },
}

/// Start the closed plain terminal `k` again in a new terminal, in its
/// folder, under its parent when that runs, and take it off the list.
fn reopen_plain(c: &Ctx, k: &ClosedPlain) -> Result<Reopen> {
    let parent = match k.row.parent.as_deref() {
        Some(p) => match herdr::Terminal::lookup(p)? {
            Some(t) if t.live => Some(p),
            _ => None,
        },
        None => None,
    };
    let started = herdr_plain::start(&k.row, parent, false, false, None);
    let address = match &started.did {
        Did::Run { address } if !address.is_empty() => Some(address.clone()),
        _ => None,
    };
    if address.is_some() {
        let mut book = read()?;
        plain::forget(
            &mut book.plain,
            &mut book.plain_forgotten,
            std::slice::from_ref(&k.key),
            c.now.timestamp(),
        );
        write(&book)?;
    }
    Ok(Reopen::Plain {
        row: k.clone(),
        address,
        started,
    })
}

/// `cswap herdr reopen`. False when the agent or terminal did not come back.
pub fn reopen_cmd(which: &str, as_json: bool) -> Result<bool> {
    let r = with_state_lock(|| {
        let c = Ctx::load()?;
        let list = closed(&c)?;
        // An agent's key, terminal or name wins; else a plain terminal's.
        if select(&list.agents, which)?.is_none() {
            if let Some(row) = plain::select(&list.plain, which)? {
                return reopen_plain(&c, row);
            }
        }
        Ok(Reopen::Agent(reopen(&c, &list.agents, which)?))
    })?;
    match r {
        Reopen::Agent(r) => print_reopened(&r, as_json),
        Reopen::Plain {
            row,
            address,
            started,
        } => print_reopened_plain(&row, address, &started, as_json),
    }
}

fn print_reopened_plain(
    k: &ClosedPlain,
    address: Option<String>,
    started: &herdr_plain::Started,
    as_json: bool,
) -> Result<bool> {
    let ok = address.is_some();
    let name = k.row.label.clone().or_else(|| k.row.name.clone());
    let (did, why) = did_json(&started.did);
    if as_json {
        let v = json!({
            "ok": ok,
            "plain": true,
            "key": k.key,
            "terminal": k.row.terminal,
            "name": name,
            "address": address,
            "space": k.row.space,
            "place": k.row.place,
            "reran": k.row.rerun().is_some(),
            // The hc line it ran, to start it by hand when it failed.
            "line": started.line,
            "terminals": [{
                "key": k.key,
                "terminal": k.row.terminal,
                "name": name,
                "asleep": false,
                "did": did,
                "why": why,
                "now": address,
                "note": started.note,
            }],
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(ok);
    }
    println!(
        "{:<6} {}{}{}",
        k.row.terminal,
        did,
        address.map_or_else(String::new, |a| format!(", now {a}")),
        why.map_or_else(String::new, |w| format!(": {w}"))
    );
    if let Some(note) = &started.note {
        println!("       {note}.");
    }
    Ok(ok)
}

fn print_reopened(r: &Reopened, as_json: bool) -> Result<bool> {
    let ok = r.address.is_some();
    if as_json {
        let rows: Vec<_> = r
            .done
            .iter()
            .map(|o| {
                let (did, why) = did_json(&o.did);
                let now = match &o.did {
                    Did::Run { address } if !address.is_empty() => Some(address.clone()),
                    Did::Typed { .. } => Some(o.entry.terminal.clone()),
                    _ => None,
                };
                json!({
                    // The key the closed list knows it by, even when it came
                    // back as Claude's copy, so the list can take it off.
                    "key": conversation_key(&o.saved),
                    "terminal": o.entry.terminal,
                    "name": o.entry.name,
                    "asleep": o.entry.asleep,
                    "did": did,
                    "why": why,
                    "now": now,
                    // Claude asks something cswap left to a person.
                    "note": o.note,
                })
            })
            .collect();
        let v = json!({
            "ok": ok,
            "key": conversation_key(&r.entry),
            "terminal": r.entry.terminal,
            "name": r.entry.name,
            "address": r.address,
            "space": r.entry.space,
            "place": r.entry.place,
            "terminals": rows,
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(ok);
    }
    for o in &r.done {
        let (did, why) = did_json(&o.did);
        let now = match &o.did {
            Did::Run { address } => format!(", now {address}"),
            _ => String::new(),
        };
        println!(
            "{:<6} {}{}{}{}",
            o.entry.terminal,
            did,
            if o.entry.asleep { ", asleep" } else { "" },
            now,
            why.map_or_else(String::new, |w| format!(": {w}"))
        );
        if let Some(note) = &o.note {
            println!("       {note}.");
        }
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reopened as Claude's copy: the closed list drops the original, both
    /// in the book and by the key the reopen reports.
    #[test]
    fn a_conversation_reopened_as_a_copy_leaves_the_closed_list() {
        let old = "0ld00000-0000-4000-8000-000000000001";
        let copy = "c0py0000-0000-4000-8000-000000000002";
        let saved = entry("t7", old, None);
        let outcome = |did: Did, session: &str| Outcome {
            entry: Entry {
                session: Some(session.into()),
                ..saved.clone()
            },
            saved: saved.clone(),
            did,
            parent: None,
            line: String::new(),
            manual: String::new(),
            note: None,
        };
        let copied = outcome(
            Did::Run {
                address: "t9".into(),
            },
            copy,
        );
        let same = outcome(
            Did::Run {
                address: "t9".into(),
            },
            old,
        );
        let failed = outcome(Did::Failed("no".into()), copy);
        let done = [copied, same, failed];
        let away: Vec<&Entry> = copied_away(&done).collect();
        assert_eq!(away, [&saved]);
        // The original's row goes, and stays gone; another stays.
        let mut book = Book {
            closed: vec![
                row("t7", old, 100),
                row("t8", "keep0000-0000-4000-8000-000000000003", 100),
            ],
            ..Book::default()
        };
        assert_eq!(forget_in(&mut book, copied_away(&done), 200), [old]);
        let keys: Vec<&str> = book.closed.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["claude:keep0000-0000-4000-8000-000000000003"]);
        assert!(book.forgotten.iter().any(|f| f.matches(&saved)));
        merge(
            &mut book,
            vec![row("t7", old, 300)],
            &Live::new(0, &[]),
            300,
        );
        assert_eq!(book.closed.len(), 1);
    }

    /// A restore holds the lock and writes down each agent it started,
    /// which takes the lock again: that must not wait on itself.
    #[test]
    fn the_state_lock_can_be_taken_again_inside_itself() {
        let _sb = crate::testutil::Sandbox::new();
        let n = with_state_lock(|| with_state_lock(|| Ok(7))).unwrap();
        assert_eq!(n, 7);
        // Released after, and after a failure inside too.
        assert!(with_state_lock(|| -> Result<()> { anyhow::bail!("no") }).is_err());
        assert!(!HELD.with(std::cell::Cell::get));
        assert_eq!(with_state_lock(|| Ok(1)).unwrap(), 1);
    }

    fn entry(terminal: &str, session: &str, parent: Option<&str>) -> Entry {
        Entry {
            terminal: terminal.to_string(),
            name: Some(format!("{terminal}-name")),
            agent: "claude".to_string(),
            account: "claude-1".to_string(),
            account_name: "work".to_string(),
            conversation: "open".to_string(),
            session: Some(session.to_string()),
            resume: vec!["--resume".to_string(), session.to_string()],
            options: Vec::new(),
            cwd: None,
            parent: parent.map(str::to_string),
            keep: true,
            outlive: false,
            notify: true,
            asleep: false,
            pinned: false,
            space: Some("sp1".to_string()),
            place: Some("open-src / fastgate".to_string()),
            waiting_since: None,
            restore_error: None,
            displaced_from: None,
            resume_pid: None,
        }
    }

    /// The book holds folders and command lines: only its owner reads it.
    #[cfg(unix)]
    #[test]
    fn the_book_is_written_for_its_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let _sb = crate::testutil::Sandbox::new();
        write(&Book::default()).unwrap();
        let mode = std::fs::metadata(file()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    /// After a stop of herdr, an agent that waits for a restore keeps its
    /// old address in the save. A plain terminal that has that address now
    /// is saved, and closed when it ends, all the same.
    #[test]
    fn an_agent_that_waits_does_not_hide_a_terminal_with_its_old_address() {
        let waiting = Entry {
            waiting_since: Some(50),
            ..entry("t1", "a", None)
        };
        let running = entry("t2", "b", None);
        let rows = [waiting, running];
        let live = Live::new(100, &rows);
        assert!(!live.terminals.contains("t1") && live.terminals.contains("t2"));
        assert!(
            live.keys.contains("claude:a"),
            "its conversation still waits"
        );
        assert_eq!(
            herdr_saved::running_addresses(&rows),
            ["t2".to_string()].into_iter().collect()
        );
        let plain: herdr_plain::Plain =
            serde_json::from_value(json!({"terminal": "t1", "policy": "shell", "created_ms": 9}))
                .unwrap();
        let old = Snapshot {
            saved_at: 200,
            terminals: rows.to_vec(),
            plain: vec![plain],
        };
        let closed = plain::ended(&old, 100, &live.terminals);
        assert_eq!(closed.len(), 1, "t1, the plain terminal, ended");
    }

    /// An older cswap, whose rows all need an agent and an account, reads
    /// a save and a closed list with plain terminals in them, and this one
    /// reads theirs.
    #[test]
    fn files_with_plain_terminals_read_in_an_older_cswap() {
        #[derive(Deserialize)]
        struct OlderSave {
            saved_at: i64,
            terminals: Vec<Entry>,
        }
        #[derive(Deserialize)]
        struct OlderBook {
            closed: Vec<Closed>,
        }
        let plain: herdr_plain::Plain = serde_json::from_value(
            json!({"terminal": "t5", "policy": "command", "argv": ["leaf"], "created_ms": 7}),
        )
        .unwrap();
        let save = Snapshot {
            saved_at: 100,
            terminals: vec![entry("t1", "a", None)],
            plain: vec![plain.clone()],
        };
        let text = serde_json::to_string(&save).unwrap();
        let older: OlderSave = serde_json::from_str(&text).unwrap();
        assert_eq!((older.saved_at, older.terminals.len()), (100, 1));
        let book = Book {
            closed: vec![row("t1", "a", 100)],
            plain: vec![ClosedPlain {
                key: plain.key(),
                row: plain,
                last_seen: 100,
            }],
            ..Book::default()
        };
        let older: OlderBook =
            serde_json::from_str(&serde_json::to_string(&book).unwrap()).unwrap();
        assert_eq!(older.closed.len(), 1);
        // Theirs, with no plain array, read here.
        let theirs = r#"{"saved_at": 5, "terminals": []}"#;
        assert!(serde_json::from_str::<Snapshot>(theirs)
            .unwrap()
            .plain
            .is_empty());
        let theirs: Book = serde_json::from_str(r#"{"closed": [], "forgotten": []}"#).unwrap();
        assert!(theirs.plain.is_empty() && theirs.plain_forgotten.is_empty());
        // Nothing plain, nothing new written.
        let bare = Snapshot {
            plain: Vec::new(),
            ..save
        };
        assert!(!serde_json::to_string(&bare).unwrap().contains("plain"));
    }

    fn snap(at: i64, terminals: Vec<Entry>) -> Snapshot {
        Snapshot {
            saved_at: at,
            terminals,
            plain: Vec::new(),
        }
    }

    fn live(started: i64, terms: &[&str], keys: &[&str]) -> Live {
        Live {
            started,
            terminals: terms.iter().map(|s| s.to_string()).collect(),
            keys: keys.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn row(terminal: &str, session: &str, seen: i64) -> Closed {
        Closed::from_entry(&entry(terminal, session, None), None, seen).unwrap()
    }

    #[test]
    fn an_agent_gone_since_the_last_save_is_carried_with_its_sub_agents() {
        let old = snap(
            100,
            vec![
                entry("t1", "a", None),
                entry("t2", "b", Some("t1")),
                entry("t3", "c", None),
            ],
        );
        let rows = ended(&old, &live(0, &["t3"], &[]));
        assert_eq!(
            rows.iter().map(|c| c.key.as_str()).collect::<Vec<_>>(),
            ["claude:a", "claude:b"]
        );
        assert_eq!(rows[1].parent_key.as_deref(), Some("claude:a"));
        assert!(rows.iter().all(|c| c.last_seen == 100));
    }

    #[test]
    fn children_and_grandchildren_of_a_live_agent_are_not_carried_or_listed() {
        let old = snap(
            100,
            vec![
                entry("t1", "a", None),
                entry("t2", "b", Some("t1")),
                entry("t3", "c", Some("t2")),
            ],
        );
        let lead = live(0, &["t1"], &[]);
        assert!(ended(&old, &lead).is_empty());
        assert!(listing(&Book::default(), Some(&old), &lead, 101).is_empty());

        let kept = Book {
            closed: ended(&old, &live(0, &[], &[])),
            ..Book::default()
        };
        let moved_lead = live(200, &["t9"], &["claude:a"]);
        assert!(listing(&kept, None, &moved_lead, 300).is_empty());
    }

    #[test]
    fn same_terminal_is_only_evidence_in_the_same_core() {
        let old = snap(100, vec![entry("t1", "a", None)]);
        assert!(ended(&old, &live(0, &["t1"], &[])).is_empty());
        let restarted = live(101, &["t1"], &["claude:b"]);
        let closed = ended(&old, &restarted);
        assert_eq!(closed.len(), 1);
        assert_eq!(closed[0].key, "claude:a");
        assert!(listing(&Book::default(), Some(&old), &restarted, 102).is_empty());
    }

    /// An agent that waits for a restore is the Restore dialog's, not a
    /// closed one, whatever the book says about it.
    #[test]
    fn an_agent_that_waits_for_a_restore_is_not_listed_as_closed() {
        let mut waits = entry("t1", "a", None);
        waits.waiting_since = Some(50);
        let save = snap(100, vec![waits, entry("t2", "b", None)]);
        let book = Book {
            closed: vec![row("t1", "a", 40)],
            ..Book::default()
        };
        let listed = listing(&book, Some(&save), &live(60, &[], &[]), 101);
        let keys: Vec<&str> = listed.iter().map(|c| c.key.as_str()).collect();
        assert_eq!(keys, ["claude:b"]);
    }

    #[test]
    fn an_unknown_intermediary_still_links_to_its_live_ancestor() {
        let mut middle = entry("t2", "b", Some("t1"));
        middle.conversation = "unknown".into();
        middle.session = None;
        let old = snap(
            100,
            vec![entry("t1", "a", None), middle, entry("t3", "c", Some("t2"))],
        );
        assert!(ended(&old, &live(0, &["t1"], &[])).is_empty());
        let gone = ended(&old, &live(0, &[], &[]));
        assert_eq!(gone.len(), 2);
        assert_eq!(gone[1].parent_key.as_deref(), Some("claude:a"));
    }

    #[test]
    fn merge_drops_old_forgotten_and_running_again() {
        let mut book = Book::default();
        let now = 1_000 + KEEP_SECS + 10;
        merge(
            &mut book,
            vec![
                row("t1", "a", 1_000),
                row("t2", "b", now),
                row("t3", "c", now),
            ],
            &live(0, &[], &["claude:c"]),
            now,
        );
        assert_eq!(
            book.closed
                .iter()
                .map(|c| c.key.as_str())
                .collect::<Vec<_>>(),
            ["claude:b"]
        );
        book.forgotten.push(Forgot {
            session: "b".into(),
            agent: None,
            at: now,
        });
        merge(&mut book, Vec::new(), &live(0, &[], &[]), now + 1);
        assert!(book.closed.is_empty());
    }

    #[test]
    fn new_rows_replace_the_same_conversation_but_do_not_cross_agents() {
        let mut book = Book::default();
        let mut other = entry("t1", "a", None);
        other.agent = "codex".into();
        let live = live(0, &[], &[]);
        merge(
            &mut book,
            vec![
                row("t1", "a", 100),
                Closed::from_entry(&other, None, 100).unwrap(),
            ],
            &live,
            200,
        );
        merge(&mut book, vec![row("t9", "a", 300)], &live, 400);
        assert_eq!(book.closed.len(), 2);
        assert_eq!(
            select(&book.closed, "claude:a")
                .unwrap()
                .unwrap()
                .entry
                .terminal,
            "t9"
        );
        book.forgotten.push(Forgot {
            session: "a".into(),
            agent: Some("claude".into()),
            at: 400,
        });
        assert_eq!(listing(&book, None, &live, 401)[0].key, "codex:a");
    }

    #[test]
    fn listing_offers_the_newest_sighting_and_hides_forgotten_conversations() {
        let book = Book {
            closed: vec![row("t1", "a", 100)],
            forgotten: vec![Forgot {
                session: "f".into(),
                agent: None,
                at: 150,
            }],
            ..Book::default()
        };
        let save = snap(
            200,
            vec![
                entry("t5", "e", None),
                entry("t6", "x", Some("t5")),
                entry("t7", "y", None),
                entry("t8", "z", Some("t7")),
                entry("t9", "f", None),
                entry("t2", "a", None),
            ],
        );
        let got = listing(&book, Some(&save), &live(0, &["t5"], &["claude:e"]), 300);
        assert_eq!(
            got.iter()
                .map(|c| c.entry.terminal.as_str())
                .collect::<Vec<_>>(),
            ["t2", "t7", "t8"]
        );
        assert_eq!(got[0].last_seen, 200);
    }

    #[test]
    fn listing_leaves_out_a_conversation_that_runs_elsewhere_and_old_ones() {
        let book = Book {
            closed: vec![row("t1", "a", 100), row("t2", "b", 100)],
            ..Book::default()
        };
        let got = listing(
            &book,
            None,
            &live(0, &["t40"], &["claude:a"]),
            100 + KEEP_SECS - 1,
        );
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].key, "claude:b");
        assert!(listing(&book, None, &live(0, &[], &[]), 100 + KEEP_SECS).is_empty());
    }

    #[test]
    fn a_sub_agent_picked_alone_reopens_with_its_parent_first() {
        let saved = snap(
            100,
            vec![
                entry("t2", "b", Some("t1")),
                entry("t1", "a", None),
                entry("t3", "c", Some("t2")),
                entry("t4", "d", None),
            ],
        );
        let list = ended(&saved, &live(0, &[], &[]));
        let terms = |which| {
            tree_of(&list, which)
                .unwrap()
                .iter()
                .map(|c| c.entry.terminal.as_str())
                .collect::<Vec<_>>()
        };
        assert_eq!(terms("claude:c"), ["t1", "t2", "t3"]);
        assert_eq!(terms("t4-name"), ["t4"]);
        assert!(tree_of(&list, "t99").is_err());
        let root = select(&list, "t1").unwrap().unwrap();
        assert_eq!(with_subs(&list, vec![root]).len(), 3);
    }

    #[test]
    fn legacy_rows_migrate_only_their_own_snapshots_family() {
        let rows = [
            (entry("t1", "a", None), 10),
            (entry("t2", "b", Some("t1")), 10),
            (entry("t1", "c", None), 20),
            (entry("t2", "d", Some("t1")), 20),
        ]
        .map(|(entry, at)| {
            let mut v = serde_json::to_value(entry).unwrap();
            v["last_seen"] = json!(at);
            v
        });
        let mut book: Book = serde_json::from_value(json!({ "closed": rows })).unwrap();
        migrate(&mut book);
        let got = listing(&book, None, &live(30, &["t1", "t2"], &[]), 50);
        assert_eq!(got.len(), 4);
        assert!(select(&got, "t1").is_err());
        assert_eq!(tree_of(&got, "claude:b").unwrap()[0].key, "claude:a");
        assert_eq!(tree_of(&got, "claude:d").unwrap()[0].key, "claude:c");
    }

    #[test]
    fn closed_entries_read_and_write_with_the_entry_flattened() {
        let c = row("t1", "a", 7);
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["terminal"], "t1");
        assert_eq!(v["key"], "claude:a");
        assert_eq!(v["last_seen"], 7);
        assert_eq!(v["place"], "open-src / fastgate");
        let back: Closed = serde_json::from_value(v).unwrap();
        assert_eq!(back, c);
        let mut old = serde_json::to_value(entry("t2", "b", None)).unwrap();
        old.as_object_mut().unwrap().remove("space");
        old.as_object_mut().unwrap().remove("place");
        let e: Entry = serde_json::from_value(old).unwrap();
        assert_eq!(e.space, None);
    }
}
