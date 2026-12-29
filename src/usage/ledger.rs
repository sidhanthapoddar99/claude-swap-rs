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

use super::prices::{Book, Charge, Source, PRICE_SCALE};
use super::spaces::Locations;
use super::tokens::{ByKind, Kind, Speed, Tokens, Turn};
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
    /// The sum of `priced_by_kind`.
    priced: u64,
    #[serde(default)]
    priced_by_kind: ByKind<u64>,
    /// The tokens with no price.
    #[serde(default)]
    unpriced_by_kind: ByKind<u64>,
    unpriced: BTreeSet<String>,
    /// The models whose price is from models.dev.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    models_dev: BTreeSet<String>,
}

impl Amount {
    fn request(turn: &Turn, charge: Option<Charge>) -> Self {
        let model_if = |yes: bool| yes.then(|| turn.model.clone()).into_iter().collect();
        Self {
            tokens: turn.tokens,
            priced: charge.map_or(0, |c| c.amount),
            priced_by_kind: charge.map_or_else(ByKind::default, |c| c.by_kind),
            unpriced_by_kind: match charge {
                Some(_) => ByKind::default(),
                None => turn.tokens.by_kind(),
            },
            unpriced: model_if(charge.is_none()),
            models_dev: model_if(charge.is_some_and(|c| c.source == Source::ModelsDev)),
        }
    }

    fn add(&mut self, other: &Self) -> Result<()> {
        self.tokens += other.tokens;
        (self.priced, self.priced_by_kind) = self
            .priced_by_kind
            .checked_add(other.priced_by_kind)
            .and_then(|kinds| Some((kinds.total()?, kinds)))
            .context("usage price exceeds ledger capacity")?;
        let unpriced = &self.unpriced_by_kind;
        let more = &other.unpriced_by_kind;
        self.unpriced_by_kind =
            ByKind::of(|kind| unpriced.get(kind).saturating_add(more.get(kind)));
        self.unpriced.extend(other.unpriced.iter().cloned());
        self.models_dev.extend(other.models_dev.iter().cloned());
        Ok(())
    }

    fn totals(&self) -> Totals {
        let known = self.priced as f64 / PRICE_SCALE;
        let tokens = self.tokens.by_kind();
        Totals {
            tokens: self.tokens,
            total_tokens: self.tokens.total(),
            dollars: self.unpriced.is_empty().then_some(known),
            priced_dollars: known,
            by_kind: ByKind::of(|kind| {
                let priced = self.priced_by_kind.get(kind) as f64 / PRICE_SCALE;
                let whole = self.unpriced_by_kind.get(kind) == 0;
                KindTotals {
                    tokens: tokens.get(kind),
                    dollars: whole.then_some(priced),
                    priced_dollars: priced,
                }
            }),
            unpriced_models: self.unpriced.iter().cloned().collect(),
            models_dev_models: self.models_dev.iter().cloned().collect(),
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
    /// The same, split by kind of token.
    pub by_kind: ByKind<KindTotals>,
    pub unpriced_models: Vec<String>,
    /// The models valued at models.dev's price, as no price list has them.
    pub models_dev_models: Vec<String>,
}

#[cfg(test)]
impl Totals {
    /// Made-up use of one model. The dollars are split by kind in about the
    /// proportions of a real price list.
    pub fn made_up(model: &str, tokens: Tokens, dollars: Option<f64>) -> Self {
        let counts = tokens.by_kind();
        let weights = ByKind {
            cache_read: 0.1,
            cache_write: 1.25,
            input: 1.0,
            output: 5.0,
        };
        let weigh = |kind| counts.get(kind) as f64 * weights.get(kind);
        let all: f64 = super::tokens::TokenKind::ALL.into_iter().map(weigh).sum();
        let model_if = |yes: bool| yes.then(|| model.to_owned()).into_iter().collect();
        Self {
            tokens,
            total_tokens: tokens.total(),
            dollars,
            priced_dollars: dollars.unwrap_or(0.0),
            by_kind: ByKind::of(|kind| match counts.get(kind) {
                0 => KindTotals::default(),
                n => {
                    let part = dollars.map(|d| d * weigh(kind) / all);
                    KindTotals {
                        tokens: n,
                        dollars: part,
                        priced_dollars: part.unwrap_or(0.0),
                    }
                }
            }),
            unpriced_models: model_if(dollars.is_none()),
            models_dev_models: Vec::new(),
        }
    }
}

/// One kind's part of [`Totals`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct KindTotals {
    pub tokens: u64,
    /// Complete amount when all of these tokens could be priced.
    pub dollars: Option<f64>,
    pub priced_dollars: f64,
}

/// No tokens, which cost nothing.
impl Default for KindTotals {
    fn default() -> Self {
        Self {
            tokens: 0,
            dollars: Some(0.0),
            priced_dollars: 0.0,
        }
    }
}

impl std::ops::AddAssign for KindTotals {
    fn add_assign(&mut self, other: Self) {
        self.tokens = self.tokens.saturating_add(other.tokens);
        self.dollars = self.dollars.zip(other.dollars).map(|(a, b)| a + b);
        self.priced_dollars += other.priced_dollars;
    }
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
    cycles: &mut [CycleTotals],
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
            let account = attributed.account.as_deref();
            let in_cycles: Vec<_> = cycles
                .iter_mut()
                .filter_map(|cycles| cycles.at(account?, turn.time))
                .collect();
            if !rebuild && in_cycles.is_empty() {
                continue;
            }
            let amount = Amount::request(&turn, book.charge(&turn, attributed.requests.as_deref()));
            for cycle in in_cycles {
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
    cycles: &mut [CycleTotals],
) -> Result<(Vec<DailyRow>, Scan)> {
    let registry = &current(registry);
    fsx::with_lock(&dir.join("ledger-lock"), || {
        let path = dir.join("ledger.json");
        let read = || match Cache::load(&path) {
            Ok(cache) => {
                let rebuild = force || cache.outdated();
                (cache, rebuild)
            }
            Err(error) => {
                eprintln!("cswap: rebuilding {}: {error:#}", path.display());
                (Cache::default(), true)
            }
        };
        let (cache, rebuild) = read();
        match refresh_cache(dir, &path, registry, cache, rebuild, cycles) {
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
    cycles: &mut [CycleTotals],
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
        cache.daily = daily(registry, &cache.files, dir, &history, true, false, cycles)?;
        cache.cycle_totals = match cycles {
            [one] => Some(one.clone()),
            _ => None,
        };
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
            let mut claude = daily(registry, &cache.files, dir, &history, true, true, &mut [])?;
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
        if cycles.iter().any(|c| !c.is_empty()) {
            let last_request = cache
                .daily
                .sessions
                .iter()
                .map(|(_, _, last)| *last)
                .max()
                .and_then(|last| DateTime::from_timestamp(last, 999_999_999));
            // Only the sums of a single set are kept, the dashboard's.
            let reused = match (&mut *cycles, &cache.cycle_totals) {
                ([one], Some(cached)) => one.reuse(cached, last_request),
                _ => false,
            };
            if !reused {
                for file in &mut cache.files {
                    file.packed.clear();
                }
                store.load(&cache.blocks, &mut cache.files)?;
                daily(registry, &cache.files, dir, &history, false, false, cycles)?;
                if let [one] = cycles {
                    cache.cycle_totals = Some(one.clone());
                    save = true;
                }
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
    refresh(dir, registry, force, &mut []).map(|(_, summary)| summary)
}

/// Every model this computer's logs name, with the ledger brought up to date.
pub fn models(dir: &Path, registry: &Registry) -> Result<BTreeSet<String>> {
    let (rows, _) = refresh(dir, registry, false, &mut [])?;
    Ok(rows.into_iter().map(|row| row.key.model).collect())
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
    let (rows, scan) = refresh(dir, registry, false, std::slice::from_mut(cycles))?;
    Ok((merge(rows)?, scan.skipped_records))
}

/// Add up every set of `cycles` in one read of the ledger. Each set holds the
/// cycles of one limit an account, since those of two limits overlap.
pub fn fill(dir: &Path, registry: &Registry, cycles: &mut [CycleTotals]) -> Result<()> {
    refresh(dir, registry, false, cycles).map(|_| ())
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

#[cfg(test)]
mod tests {
    use super::super::tokens::TokenKind;
    use super::*;

    fn turn(model: &str, tokens: Tokens) -> Turn {
        Turn {
            agent: "claude".into(),
            account: None,
            session_id: "s".into(),
            turn_id: "t".into(),
            time: Utc::now(),
            cwd: None,
            model: model.into(),
            subagent: false,
            speed: Speed::Standard,
            tokens,
            requests: Some(1),
        }
    }

    fn amount(turns: &[Turn]) -> Amount {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::load(dir.path());
        let mut sum = Amount::default();
        for turn in turns {
            let one = Amount::request(turn, book.charge(turn, None));
            sum.add(&one).unwrap();
        }
        sum
    }

    const PROMPT: Tokens = Tokens {
        input: 1_003,
        output: 777,
        cache_read: 912_345,
        cache_write_5m: 4_321,
        cache_write_1h: 1_234,
        cache_write_30m: 0,
        cache_write_12h: 0,
        cache_write_unspecified: 0,
        reasoning: 333,
    };

    #[test]
    fn the_kinds_add_up_to_the_total_to_the_last_part_of_a_dollar() {
        let models = [
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "gemini-3.8-flash-high",
        ];
        for model in models {
            let mut tokens = PROMPT;
            if model.starts_with("gemini") {
                (tokens.cache_write_5m, tokens.cache_write_1h) = (0, 0);
            }
            let sum = amount(&[turn(model, tokens), turn(model, tokens)]);
            assert!(sum.priced > 0, "{model} has a price");
            assert_eq!(sum.priced_by_kind.total(), Some(sum.priced), "{model}");
            let totals = sum.totals();
            let kinds = TokenKind::ALL.map(|kind| totals.by_kind.get(kind));
            let tokens: u64 = kinds.iter().map(|k| k.tokens).sum();
            assert_eq!(tokens, totals.total_tokens, "{model}");
            let dollars: f64 = kinds.iter().map(|k| k.dollars.unwrap()).sum();
            assert!((dollars - totals.dollars.unwrap()).abs() < 1e-9, "{model}");
        }
    }

    #[test]
    fn each_kind_has_its_own_price() {
        // Opus 5.5, a million tokens of each.
        let million = 1_000_000;
        let totals = amount(&[turn(
            "claude-opus-5-5",
            Tokens {
                input: million,
                output: million,
                cache_read: million,
                cache_write_5m: million,
                cache_write_1h: million,
                ..Tokens::default()
            },
        )])
        .totals();
        let dollars = TokenKind::ALL.map(|kind| totals.by_kind.get(kind).dollars);
        assert_eq!(dollars, [Some(0.2), Some(13.0), Some(4.0), Some(20.0)]);
    }

    #[test]
    fn only_the_kinds_an_unpriced_model_used_lose_their_whole_value() {
        let mystery = Tokens {
            input: 10,
            output: 5,
            ..Tokens::default()
        };
        let sum = amount(&[turn("claude-opus-5-5", PROMPT), turn("mystery", mystery)]);
        let totals = sum.totals();
        assert_eq!(totals.dollars, None);
        assert_eq!(sum.priced_by_kind.total(), Some(sum.priced));
        assert_eq!(sum.unpriced_by_kind, mystery.by_kind());
        let whole = TokenKind::ALL.map(|kind| totals.by_kind.get(kind).dollars.is_some());
        assert_eq!(whole, [true, true, false, false]);
        assert!(totals.by_kind.output.priced_dollars > 0.0);
    }
}
