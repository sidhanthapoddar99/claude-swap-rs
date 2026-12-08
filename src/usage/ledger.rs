//! Scan local transcripts and aggregate usage by local day.

mod attribution;
mod blocks;
mod calendar;
mod packed;
pub mod report;
mod scan;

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
use attribution::Evidence;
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
fn unique_turns(files: &[FileState]) -> Result<Vec<Vec<bool>>> {
    let mut winners: Vec<_> = files.iter().map(|file| vec![true; file.requests]).collect();
    let mut seen = HashMap::with_capacity(files.iter().map(|file| file.requests).sum());
    for (file, state) in files.iter().enumerate() {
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

fn add_turn(
    file: &FileState,
    turn: &Turn,
    evidence: &Evidence<'_>,
    spaces: &Locations,
    book: &Book,
    rows: &mut BTreeMap<DayKey, Amount>,
    calendar: &mut calendar::Calendar,
) -> Result<()> {
    if turn.tokens.total() == 0 {
        return Ok(());
    }
    let attributed = evidence.for_turn(file, turn, spaces);
    let key = DayKey {
        day: calendar.boundary(turn.time)?,
        agent: turn.agent.clone(),
        account: attributed
            .account
            .unwrap_or_else(|| format!("{} (account unknown)", turn.agent)),
        model: turn.model.clone(),
        project: attributed.cwd.unwrap_or_else(|| NO_VALUE.to_owned()),
        space: attributed.space.unwrap_or_else(|| NO_VALUE.to_owned()),
        speed: turn.speed.reporting(),
    };
    let amount = rows.entry(key).or_default();
    amount.tokens += turn.tokens;
    match book.charge(turn, attributed.requests.as_deref()) {
        Some(price) => {
            amount.priced = amount
                .priced
                .checked_add(price)
                .context("usage price exceeds ledger capacity")?;
        }
        None => {
            amount.unpriced.insert(turn.model.clone());
        }
    }
    Ok(())
}

type SessionTimes = Vec<(String, String, i64)>;

#[derive(Default, Serialize, Deserialize)]
struct Daily {
    rows: Vec<DailyRow>,
    sessions: SessionTimes,
}

fn daily(
    registry: &Registry,
    files: &[FileState],
    dir: &Path,
    spaces: &Locations,
) -> Result<Daily> {
    let book = Book::load(dir);
    let evidence = Evidence::collect(registry, files)?;
    let winners = unique_turns(files)?;
    let mut rows = BTreeMap::<DayKey, Amount>::new();
    let mut sessions = BTreeMap::<_, i64>::new();
    let mut calendar = calendar::Calendar::default();
    for (file, winners) in files.iter().zip(winners) {
        for (turn, keep) in file.turns().zip(winners) {
            if keep {
                let turn = turn?;
                let last = sessions
                    .entry((turn.agent.clone(), turn.session_id.clone()))
                    .or_insert(i64::MIN);
                *last = (*last).max(turn.time.timestamp());
                add_turn(
                    file,
                    &turn,
                    &evidence,
                    spaces,
                    &book,
                    &mut rows,
                    &mut calendar,
                )?;
            }
        }
    }
    Ok(Daily {
        rows: rows
            .into_iter()
            .map(|(key, amount)| DailyRow { key, amount })
            .collect(),
        sessions: sessions
            .into_iter()
            .map(|((agent, id), end)| (agent, id, end))
            .collect(),
    })
}

fn refresh(dir: &Path, registry: &Registry, force: bool) -> Result<(Vec<DailyRow>, Scan)> {
    fsx::with_lock(&dir.join("ledger-lock"), || {
        let path = dir.join("ledger.json");
        let mut cache = Cache::load(&path)?;
        let inventory = scan::inventory(registry)?;
        let spaces = Locations::load(dir)?;
        let mut inputs = Inputs::read(dir, registry, spaces.fingerprint(&cache.daily.sessions)?)?;
        let mut files_read = 0;
        if force || !cache.matches(&inventory) || cache.inputs != inputs {
            let store = blocks::Store::new(dir);
            if !force {
                store.load(&cache.blocks, &mut cache.files)?;
            }
            let (read, dirty) = cache.update(inventory, force)?;
            files_read = read;
            cache.daily = daily(registry, &cache.files, dir, &spaces)?;
            inputs.spaces = spaces.fingerprint(&cache.daily.sessions)?;
            cache.inputs = inputs;
            store.write(&mut cache.blocks, &mut cache.files, &dirty)?;
            cache.save(&path)?;
            store.prune(&cache.blocks)?;
        }
        let summary = Scan {
            files_seen: cache.files.len(),
            files_read,
            daily_rows: cache.daily.rows.len(),
            skipped_records: cache.files.iter().map(|f| f.skipped_records).sum(),
        };
        Ok((cache.daily.rows, summary))
    })
}

pub fn scan(dir: &Path, registry: &Registry, force: bool) -> Result<Scan> {
    refresh(dir, registry, force).map(|(_, summary)| summary)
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
pub fn entries(dir: &Path, registry: &Registry) -> Result<(Vec<Entry>, u64)> {
    let (rows, scan) = refresh(dir, registry, false)?;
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
    Ok((entries, scan.skipped_records))
}
