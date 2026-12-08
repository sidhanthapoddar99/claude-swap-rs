//! Scan local transcripts and aggregate usage by UTC day.

mod attribution;
pub mod report;
mod scan;

pub use report::{report, Group, Range};

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

use super::prices::{Book, PRICE_SCALE};
use super::spaces::Locations;
use super::tokens::{Speed, Tokens, Turn};
use crate::{fsx, store::Registry};
use attribution::Evidence;
use scan::{Cache, FileState};

const NO_VALUE: &str = "—";

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
struct DayKey {
    day: NaiveDate,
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

fn unique_turns(files: &[FileState]) -> BTreeMap<(&str, &str, &str), (&FileState, &Turn)> {
    let mut seen: BTreeMap<_, (&FileState, &Turn)> = BTreeMap::new();
    for file in files {
        for turn in &file.parsed.turns {
            let session = if turn.agent == "claude" {
                ""
            } else {
                &turn.session_id
            };
            let key = (turn.agent.as_str(), session, turn.turn_id.as_str());
            if let Some((prior_file, prior)) = seen.get(&key) {
                if !std::ptr::eq(*prior_file, file) && prior.time > turn.time {
                    continue;
                }
            }
            seen.insert(key, (file, turn));
        }
    }
    seen
}

fn daily(registry: &Registry, files: &[FileState], dir: &Path) -> Result<Vec<DailyRow>> {
    let book = Book::load(dir);
    let spaces = Locations::load(dir)?;
    let evidence = Evidence::collect(registry, files);
    let mut rows = BTreeMap::<DayKey, Amount>::new();
    for (file, turn) in unique_turns(files).into_values() {
        if turn.tokens.total() == 0 {
            continue;
        }
        let attributed = evidence.for_turn(file, turn, &spaces);
        let key = DayKey {
            day: turn.time.date_naive(),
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
                    .context("usage price exceeds ledger capacity")?
            }
            None => {
                amount.unpriced.insert(turn.model.clone());
            }
        }
    }
    Ok(rows
        .into_iter()
        .map(|(key, amount)| DailyRow { key, amount })
        .collect())
}

fn refresh(dir: &Path, registry: &Registry, force: bool) -> Result<(Vec<DailyRow>, Scan)> {
    fsx::with_lock(&dir.join("ledger-lock"), || {
        let path = dir.join("ledger.json");
        let mut cache = if force {
            Cache::default()
        } else {
            Cache::load(&path)?
        };
        let (changed, files_read) = cache.update(registry, force)?;
        let rows = daily(registry, &cache.files, dir)?;
        if changed || rows != cache.daily {
            cache.daily = rows;
            cache.save(&path)?;
        } else {
            cache.daily = rows;
        }
        let summary = Scan {
            files_seen: cache.files.len(),
            files_read,
            daily_rows: cache.daily.len(),
            skipped_records: cache.files.iter().map(|f| f.skipped_records).sum(),
        };
        Ok((cache.daily, summary))
    })
}

pub fn scan(dir: &Path, registry: &Registry, force: bool) -> Result<Scan> {
    refresh(dir, registry, force).map(|(_, summary)| summary)
}
