//! Scan local transcripts and aggregate usage by local day.

mod attribution;
mod blocks;
mod calendar;
mod cycles;
mod packed;
pub mod report;
mod scan;

pub use cycles::CycleTotals;
pub use report::{report, Group, Range};

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::prices::{Book, PRICE_SCALE};
use super::spaces::Locations;
use super::tokens::{Kind, Speed, Tokens, Turn};
use crate::{fsx, store::Registry};
use attribution::{claude, sightings::History, Evidence, Resolved};
use scan::{Cache, FileState, Inputs};

const NO_VALUE: &str = "—";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct DayKey {
    day: DateTime<Utc>,
    agent: String,
    account: String,
    model: String,
    project: String,
    space: String,
    speed: Speed,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Amount {
    tokens: Tokens,
    priced: u64,
    unpriced: BTreeSet<String>,
}

impl Amount {
    fn request(turn: &Turn, charge: Option<u64>) -> Self {
        Self {
            tokens: turn.tokens,
            priced: charge.unwrap_or_default(),
            unpriced: charge
                .is_none()
                .then(|| turn.model.clone())
                .into_iter()
                .collect(),
        }
    }

    fn add(&mut self, other: &Self) -> Result<()> {
        self.tokens += other.tokens;
        self.priced = self
            .priced
            .checked_add(other.priced)
            .context("usage price exceeds ledger capacity")?;
        self.unpriced.extend(other.unpriced.iter().cloned());
        Ok(())
    }

    fn totals(&self) -> Totals {
        let known = self.priced as f64 / PRICE_SCALE;
        Totals {
            tokens: self.tokens,
            total_tokens: self.tokens.total(),
            dollars: self.unpriced.is_empty().then_some(known),
            priced_dollars: known,
            unpriced_models: self.unpriced.iter().cloned().collect(),
        }
    }
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
struct DailyRow {
    key: DayKey,
    amount: Amount,
}

impl DailyRow {
    fn key(turn: Turn, attributed: Resolved, calendar: &mut calendar::Calendar) -> Result<DayKey> {
        Ok(DayKey {
            day: calendar.boundary(turn.time)?,
            account: attributed
                .account
                .unwrap_or_else(|| format!("{} (account unknown)", turn.agent)),
            agent: turn.agent,
            model: turn.model,
            project: attributed.cwd.unwrap_or_else(|| NO_VALUE.to_owned()),
            space: attributed.space.unwrap_or_else(|| NO_VALUE.to_owned()),
            speed: turn.speed.reporting(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Totals {
    pub tokens: Tokens,
    pub total_tokens: u64,
    /// Complete amount when every request could be priced.
    pub dollars: Option<f64>,
    pub priced_dollars: f64,
    pub unpriced_models: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub struct Scan {
    pub files_seen: usize,
    pub files_read: usize,
    pub daily_rows: usize,
    pub skipped_records: u64,
}

struct Record {
    file: usize,
    index: usize,
    time: DateTime<Utc>,
    tokens: u64,
}

/// Resolve cross-file collisions using exact IDs. Store only the winning
/// location and timestamp during this pass. Aggregate after the index is gone.
fn unique_turns(files: &[FileState], claude_only: bool) -> Result<Vec<Vec<bool>>> {
    let mut winners: Vec<_> = files
        .iter()
        .map(|file| {
            let requests = if claude_only && file.kind != Kind::Claude {
                0
            } else {
                file.requests
            };
            vec![true; requests]
        })
        .collect();
    let mut seen = HashMap::with_capacity(winners.iter().map(Vec::len).sum());
    for (file, state) in files.iter().enumerate() {
        if claude_only && state.kind != Kind::Claude {
            continue;
        }
        let mut count = 0;
        for (index, turn) in state.turns().enumerate() {
            let turn = turn?;
            anyhow::ensure!(index < state.requests, "usage ledger has too many requests");
            count += 1;
            let key = if state.kind == Kind::Claude {
                turn.turn_id.into_boxed_str()
            } else {
                format!(
                    "{}:{}{}",
                    turn.session_id.len(),
                    turn.session_id,
                    turn.turn_id
                )
                .into_boxed_str()
            };
            let tokens = turn.tokens.total();
            let current = Record {
                file,
                index,
                time: turn.time,
                tokens,
            };
            let entry = seen.entry((state.kind, key));
            match entry {
                std::collections::hash_map::Entry::Occupied(mut slot) => {
                    let previous: &Record = slot.get();
                    let keep_previous = if state.kind == Kind::Claude {
                        ((previous.tokens > 0), previous.time, previous.tokens)
                            > ((tokens > 0), turn.time, tokens)
                    } else {
                        previous.file != file && previous.time > turn.time
                    };
                    if keep_previous {
                        winners[file][index] = false;
                        continue;
                    }
                    winners[previous.file][previous.index] = false;
                    slot.insert(current);
                }
                std::collections::hash_map::Entry::Vacant(slot) => {
                    slot.insert(current);
                }
            }
        }
        anyhow::ensure!(count == state.requests, "missing requests in usage ledger");
    }
    Ok(winners)
}

type SessionTimes = Vec<(String, String, i64)>;

#[derive(Default, Serialize, Deserialize)]
struct Daily {
    rows: Vec<DailyRow>,
    sessions: SessionTimes,
    #[serde(default)]
    claude: Option<claude::Cached>,
}

impl Daily {
    fn replace_claude(&mut self, claude: claude::Cached) -> Result<()> {
        self.rows.retain(|row| row.key.agent != "claude");
        self.rows.extend(claude.rows()?);
        self.rows.sort_unstable_by(|a, b| a.key.cmp(&b.key));
        self.claude = Some(claude);
        Ok(())
    }
}

fn daily(
    registry: &Registry,
    files: &[FileState],
    dir: &Path,
    history: &History<'_>,
    rebuild: bool,
    claude_only: bool,
    mut cycles: Option<&mut CycleTotals>,
) -> Result<Daily> {
    let book = Book::load(dir);
    let evidence = (!claude_only)
        .then(|| Evidence::collect(registry, files))
        .transpose()?;
    let winners = unique_turns(files, claude_only)?;
    let mut rows = BTreeMap::<DayKey, Amount>::new();
    let mut sessions = BTreeMap::<_, i64>::new();
    let mut calendar = calendar::Calendar::default();
    let mut claude = claude::Capture::default();
    for (file_index, (file, winners)) in files.iter().zip(winners).enumerate() {
        for (index, (turn, _)) in file
            .turns()
            .zip(winners)
            .enumerate()
            .filter(|(_, (_, keep))| *keep)
        {
            let turn = turn?;
            if rebuild {
                let last = sessions
                    .entry((turn.agent.clone(), turn.session_id.clone()))
                    .or_insert(i64::MIN);
                *last = (*last).max(turn.time.timestamp());
            }
            if turn.tokens.total() == 0 {
                continue;
            }
            let attributed = match &evidence {
                Some(evidence) => evidence.for_turn(file, &turn, history),
                None => claude::resolve(history, file, &turn),
            };
            let cycle = cycles
                .as_deref_mut()
                .and_then(|cycles| cycles.at(attributed.account.as_deref()?, turn.time));
            if !rebuild && cycle.is_none() {
                continue;
            }
            let amount = Amount::request(&turn, book.charge(&turn, attributed.requests.as_deref()));
            if let Some(cycle) = cycle {
                cycle.add(&turn.model, &amount)?;
            }
            if rebuild {
                let session = (file.kind == Kind::Claude).then(|| turn.session_id.clone());
                let key = DailyRow::key(turn, attributed, &mut calendar)?;
                if let Some(session) = session {
                    claude.record(session, file_index, index, key, &amount)?;
                } else {
                    rows.entry(key).or_default().add(&amount)?;
                }
            }
        }
    }
    let mut daily = Daily {
        rows: rows
            .into_iter()
            .map(|(key, amount)| DailyRow { key, amount })
            .collect(),
        sessions: sessions
            .into_iter()
            .map(|((agent, id), end)| (agent, id, end))
            .collect(),
        claude: None,
    };
    if rebuild {
        daily.replace_claude(claude.finish(history)?)?;
    }
    Ok(daily)
}

/// The registry with each Codex login as it is on disk now, in memory only,
/// as the account list and `cswap add` see it. Saved settings can lag the
/// login or predate the fields that tell two people in one workspace apart.
fn current(registry: &Registry) -> Registry {
    let mut current = registry.clone();
    crate::refresh::observe_logins(&mut current, crate::harness::Harness::Codex);
    current
}

fn refresh(
    dir: &Path,
    registry: &Registry,
    force: bool,
    mut cycles: Option<&mut CycleTotals>,
) -> Result<(Vec<DailyRow>, Scan)> {
    let registry = &current(registry);
    fsx::with_lock(&dir.join("ledger-lock"), || {
        let path = dir.join("ledger.json");
        let read = || match Cache::load(&path) {
            Ok(cache) => (cache, force),
            Err(error) => {
                eprintln!("cswap: rebuilding {}: {error:#}", path.display());
                (Cache::default(), true)
            }
        };
        let (cache, rebuild) = read();
        match refresh_cache(dir, &path, registry, cache, rebuild, cycles.as_deref_mut()) {
            Err(error) if !rebuild && error.is::<blocks::ReadError>() => {
                eprintln!("cswap: rebuilding usage ledger: {error}");
                // Shards are read before the supplied cycle totals are touched.
                // Re-read valid manifest evidence and discard all cached requests.
                refresh_cache(dir, &path, registry, read().0, true, cycles)
            }
            result => result,
        }
    })
}

fn refresh_cache(
    dir: &Path,
    path: &Path,
    registry: &Registry,
    mut cache: Cache,
    force: bool,
    mut cycles: Option<&mut CycleTotals>,
) -> Result<(Vec<DailyRow>, Scan)> {
    let inventory = scan::inventory(registry)?;
    let spaces = Locations::load(dir)?;
    let history = History::load(
        &spaces,
        registry,
        dir,
        cache.daily.claude.as_ref().map(|claude| &claude.saved),
        &cache.saved_sightings,
    );
    let saved_sightings = history.other_saved();
    let sightings_changed = cache.saved_sightings != saved_sightings;
    cache.saved_sightings = saved_sightings;
    let mut inputs = Inputs::read(
        dir,
        registry,
        history.other_fingerprint(&cache.daily.sessions)?,
    )?;
    let mut files_read = 0;
    let store = blocks::Store::new(dir);
    if force {
        // Regenerate shards even when their original digest is known.
        cache.blocks.clear();
    } else {
        store.check(&cache.blocks, &cache.files)?;
    }
    if force || !cache.matches(&inventory) || cache.inputs != inputs {
        if !force {
            store.load(&cache.blocks, &mut cache.files)?;
        }
        let (read, dirty) = cache.update(inventory, force)?;
        files_read = read;
        cache.daily = daily(
            registry,
            &cache.files,
            dir,
            &history,
            true,
            false,
            cycles.as_deref_mut(),
        )?;
        cache.cycle_totals = cycles.as_deref().cloned();
        inputs.spaces = history.other_fingerprint(&cache.daily.sessions)?;
        cache.inputs = inputs;
        store.write(&mut cache.blocks, &mut cache.files, &dirty)?;
        cache.save(path)?;
        store.prune(&cache.blocks)?;
    } else {
        let changed = if let Some(mut claude) = cache.daily.claude.take() {
            let changed = claude.refresh(&history, &store, &cache.blocks, &mut cache.files, dir)?;
            if changed {
                cache.daily.replace_claude(claude)?;
            } else {
                cache.daily.claude = Some(claude);
            }
            changed
        } else {
            // An older manifest has no per-conversation Claude index.
            // Replay only Claude's request blocks when the other inputs match.
            for file in cache
                .files
                .iter_mut()
                .filter(|file| file.kind == Kind::Claude)
            {
                store.load(&cache.blocks, std::slice::from_mut(file))?;
            }
            let mut claude = daily(registry, &cache.files, dir, &history, true, true, None)?;
            cache
                .daily
                .replace_claude(claude.claude.take().context("missing Claude usage index")?)?;
            cache.inputs = inputs;
            true
        };
        if changed {
            cache.cycle_totals = None;
        }
        let mut save = changed || sightings_changed;
        if let Some(cycles) = cycles.filter(|c| !c.is_empty()) {
            let last_request = cache
                .daily
                .sessions
                .iter()
                .map(|(_, _, last)| *last)
                .max()
                .and_then(|last| DateTime::from_timestamp(last, 999_999_999));
            if !cache
                .cycle_totals
                .as_ref()
                .is_some_and(|cached| cycles.reuse(cached, last_request))
            {
                for file in &mut cache.files {
                    file.packed.clear();
                }
                store.load(&cache.blocks, &mut cache.files)?;
                daily(
                    registry,
                    &cache.files,
                    dir,
                    &history,
                    false,
                    false,
                    Some(cycles),
                )?;
                cache.cycle_totals = Some(cycles.clone());
                save = true;
            }
        }
        if save {
            cache.save(path)?;
        }
    }
    let summary = Scan {
        files_seen: cache.files.len(),
        files_read,
        daily_rows: cache.daily.rows.len(),
        skipped_records: cache.files.iter().map(|f| f.skipped_records).sum(),
    };
    Ok((cache.daily.rows, summary))
}

pub fn scan(dir: &Path, registry: &Registry, force: bool) -> Result<Scan> {
    refresh(dir, registry, force, None).map(|(_, summary)| summary)
}

/// One local day of usage for one agent, account, model, folder and herdr
/// space, the finest grain the ledger keeps.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub day: chrono::NaiveDate,
    pub agent: String,
    pub account: String,
    pub model: String,
    pub project: String,
    pub space: String,
    pub totals: Totals,
}

/// The ledger, brought up to date and returned a row per day and grouping,
/// with how many records could not be read. The dashboard regroups these.
pub fn entries(
    dir: &Path,
    registry: &Registry,
    cycles: &mut CycleTotals,
) -> Result<(Vec<Entry>, u64)> {
    let (rows, scan) = refresh(dir, registry, false, Some(cycles))?;
    Ok((merge(rows)?, scan.skipped_records))
}

/// The ledger's rows a row per local day and grouping.
fn merge(rows: Vec<DailyRow>) -> Result<Vec<Entry>> {
    // Speed is a pricing detail: fold the rows it splits back together.
    let mut merged = BTreeMap::<_, Amount>::new();
    for row in rows {
        let k = row.key;
        merged
            .entry((
                calendar::local_date(k.day),
                k.agent,
                k.account,
                k.model,
                k.project,
                k.space,
            ))
            .or_default()
            .add(&row.amount)?;
    }
    let entries = merged
        .into_iter()
        .map(
            |((day, agent, account, model, project, space), amount)| Entry {
                day,
                agent,
                account,
                model,
                project,
                space,
                totals: amount.totals(),
            },
        )
        .collect();
    Ok(entries)
}
