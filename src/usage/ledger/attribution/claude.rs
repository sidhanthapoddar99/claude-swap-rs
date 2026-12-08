use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::usage::prices::Book;
use crate::usage::tokens::Turn;

use super::{
    sightings::{History, SavedSightings},
    Resolved,
};
use crate::usage::ledger::{blocks, calendar, scan::FileState, Amount, DailyRow, DayKey};

pub(in crate::usage::ledger) fn resolve(
    history: &History<'_>,
    file: &FileState,
    turn: &Turn,
) -> Resolved {
    let time = turn.time.timestamp();
    let account = turn
        .account
        .as_deref()
        .or_else(|| file.source.account())
        .or_else(|| history.account("claude", &turn.session_id, time));
    Resolved {
        account: account.map(str::to_owned),
        cwd: turn.cwd.clone(),
        space: history
            .locations
            .space("claude", &turn.session_id, time)
            .map(str::to_owned),
        requests: None,
    }
}

#[derive(Default)]
pub(in crate::usage::ledger) struct Capture(BTreeMap<String, CaptureSession>);

#[derive(Default)]
struct CaptureSession {
    files: BTreeMap<usize, Vec<[usize; 2]>>,
    rows: BTreeMap<DayKey, Amount>,
}

impl Capture {
    pub fn record(
        &mut self,
        session: String,
        file: usize,
        index: usize,
        key: DayKey,
        amount: &Amount,
    ) -> Result<()> {
        let session = self.0.entry(session).or_default();
        let ranges = session.files.entry(file).or_default();
        if let Some([_, end]) = ranges.last_mut().filter(|[_, end]| *end == index) {
            *end += 1;
        } else {
            ranges.push([index, index + 1]);
        }
        session.rows.entry(key).or_default().add(amount)
    }

    pub fn finish(self, history: &History<'_>) -> Result<Cached> {
        let mut sessions = BTreeMap::new();
        for (id, session) in self.0 {
            let evidence = history.fingerprint("claude", &id)?;
            sessions.insert(
                id,
                CachedSession {
                    files: session.files,
                    rows: daily_rows(session.rows),
                    evidence,
                },
            );
        }
        Ok(Cached {
            sessions,
            saved: history.claude_saved(),
        })
    }
}

#[derive(Serialize, Deserialize)]
struct CachedSession {
    // Half-open runs of winning request indices in the unchanged file inventory.
    files: BTreeMap<usize, Vec<[usize; 2]>>,
    rows: Vec<DailyRow>,
    evidence: [u8; 32],
}

fn daily_rows(rows: BTreeMap<DayKey, Amount>) -> Vec<DailyRow> {
    rows.into_iter()
        .map(|(key, amount)| DailyRow { key, amount })
        .collect()
}

#[derive(Serialize, Deserialize)]
pub(in crate::usage::ledger) struct Cached {
    sessions: BTreeMap<String, CachedSession>,
    // A later herdr save can replace the previous snapshot. Keep any
    // ownership observations that were missing from the append-only journal.
    pub saved: SavedSightings,
}

impl Cached {
    pub fn rows(&self) -> Result<Vec<DailyRow>> {
        let mut rows = BTreeMap::<DayKey, Amount>::new();
        for row in self.sessions.values().flat_map(|session| &session.rows) {
            rows.entry(row.key.clone()).or_default().add(&row.amount)?;
        }
        Ok(daily_rows(rows))
    }

    pub fn refresh(
        &mut self,
        history: &History<'_>,
        store: &blocks::Store,
        blocks: &blocks::Index,
        files: &mut [FileState],
        dir: &Path,
    ) -> Result<bool> {
        let mut book = None;
        let mut calendar = calendar::Calendar::default();
        for (id, session) in &mut self.sessions {
            let evidence = history.fingerprint("claude", id)?;
            if evidence == session.evidence {
                continue;
            }
            let book = book.get_or_insert_with(|| Book::load(dir));
            let mut rows = BTreeMap::<DayKey, Amount>::new();
            for (&file, ranges) in &session.files {
                let state = files
                    .get_mut(file)
                    .context("Claude usage source missing from cache")?;
                if state.packed.is_empty() {
                    store.load(blocks, std::slice::from_mut(state))?;
                }
                let mut turns = state.turns();
                let mut next = 0;
                for index in ranges.iter().flat_map(|&[start, end]| start..end) {
                    let skip = index
                        .checked_sub(next)
                        .context("unordered Claude usage requests")?;
                    let turn = turns
                        .nth(skip)
                        .context("Claude usage request missing from cache")??;
                    next = index + 1;
                    ensure!(
                        turn.session_id == *id,
                        "Claude usage request has the wrong session"
                    );
                    let attributed = resolve(history, state, &turn);
                    let amount = Amount::request(&turn, book.charge(&turn, None));
                    let key = DailyRow::key(turn, attributed, &mut calendar)?;
                    rows.entry(key).or_default().add(&amount)?;
                }
            }
            session.rows = daily_rows(rows);
            session.evidence = evidence;
        }
        let saved = history.claude_saved();
        let saved_changed = self.saved != saved;
        if saved_changed {
            self.saved = saved;
        }
        Ok(book.is_some() || saved_changed)
    }
}
