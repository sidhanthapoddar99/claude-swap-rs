//! Announcements are local reminders. Only readings can create a reset.
mod command;
pub mod zone;
pub use command::{Command, HELP};

use crate::{
    fsx,
    harness::Harness,
    model, paths,
    store::{Registry, Settings},
    usage,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use zone::Zone;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub agent: String,
    pub expected: DateTime<Utc>,
    pub zone: String,
    pub note: Option<String>,
    pub added: DateTime<Utc>,
}

impl Entry {
    pub fn nearest<'a>(
        &self,
        resets: impl Iterator<Item = &'a usage::resets::Reset>,
    ) -> Option<DateTime<Utc>> {
        resets
            .filter(|r| r.candidate())
            .map(|r| r.t)
            .filter(|t| (*t - self.expected).abs() <= Duration::hours(24))
            .min_by_key(|t| ((*t - self.expected).abs(), *t))
    }
}

#[derive(Serialize, Deserialize)]
pub struct Book {
    schema: u32,
    next_id: u64,
    pub last_zone: String,
    pub entries: Vec<Entry>,
}

impl Book {
    pub fn load() -> Result<Self> {
        let mut book: Self = fsx::read_json(&paths::global_resets())?.unwrap_or_else(|| Self {
            schema: 1,
            next_id: 1,
            last_zone: "System".into(),
            entries: vec![],
        });
        ensure!(
            book.schema == 1,
            "unsupported global reset schema {}",
            book.schema
        );
        Zone::parse(&book.last_zone)?;
        let mut ids = std::collections::HashSet::new();
        ensure!(book.next_id > 0, "invalid next global reset ID");
        for e in &book.entries {
            ensure!(
                e.id > 0 && e.id < book.next_id && ids.insert(e.id),
                "invalid global reset ID {}",
                e.id
            );
            ensure!(
                Harness::ALL.iter().any(|h| h.id() == e.agent),
                "unknown agent {}",
                e.agent
            );
            Zone::parse(&e.zone)?;
        }
        book.entries.sort_by_key(|e| (e.expected, e.id));
        Ok(book)
    }

    fn update<T>(change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        fsx::with_lock(&paths::root(), || {
            let mut book = Self::load()?;
            let value = change(&mut book)?;
            fsx::write_json(&paths::global_resets(), &book)?;
            Ok(value)
        })
    }

    pub fn save(
        id: Option<u64>,
        agent: Harness,
        date: &str,
        zone: &str,
        note: Option<String>,
    ) -> Result<Entry> {
        let expected = Zone::parse(zone)?.resolve(date)?;
        Self::update(|book| {
            let (id, added, note) = if let Some(id) = id {
                let old = book.take(id)?;
                (id, old.added, note.or(old.note))
            } else {
                let id = book.next_id;
                book.next_id = id.checked_add(1).context("global reset IDs exhausted")?;
                (id, Utc::now(), note)
            };
            book.last_zone = zone.trim().into();
            let entry = Entry {
                id,
                agent: agent.id().into(),
                expected,
                zone: book.last_zone.clone(),
                note: note.filter(|s| !s.is_empty()),
                added,
            };
            book.entries.push(entry.clone());
            Ok(entry)
        })
    }

    fn take(&mut self, id: u64) -> Result<Entry> {
        let i = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .with_context(|| format!("no global reset #{id}"))?;
        Ok(self.entries.remove(i))
    }

    pub fn remove(id: u64) -> Result<()> {
        Self::update(|book| book.take(id).map(drop))
    }

    pub fn statuses(
        self,
        reg: &Registry,
        settings: &Settings,
        now: DateTime<Utc>,
    ) -> Result<Vec<Status>> {
        let mut rows: Vec<_> = self
            .entries
            .into_iter()
            .map(|entry| Status {
                entry,
                arrived: None,
            })
            .collect();
        for account in &reg.accounts {
            let mut matching = rows
                .iter_mut()
                .filter(|r| r.entry.agent == account.harness.id())
                .peekable();
            if matching.peek().is_none() {
                continue;
            }
            let samples = usage::readings(account, now)?;
            let trends = usage::resets::trends(&samples, settings);
            for row in matching {
                if let Some(at) = row
                    .entry
                    .nearest(trends.iter().flat_map(|(_, trend)| &trend.resets))
                {
                    let distance = |t: DateTime<Utc>| ((t - row.entry.expected).abs(), t);
                    if row.arrived.is_none_or(|old| distance(at) < distance(old)) {
                        row.arrived = Some(at);
                    }
                }
            }
        }
        Ok(rows)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Status {
    #[serde(flatten)]
    pub entry: Entry,
    pub arrived: Option<DateTime<Utc>>,
}

impl Status {
    pub fn visible(&self, now: DateTime<Utc>) -> bool {
        now - self.arrived.unwrap_or(self.entry.expected) <= Duration::days(3)
    }
    pub fn state(&self, now: DateTime<Utc>) -> &'static str {
        if self.arrived.is_some() {
            "arrived"
        } else if self.entry.expected < now {
            "overdue"
        } else {
            "expected"
        }
    }
    pub fn line(&self, now: DateTime<Utc>) -> String {
        self.display(now, false)
    }

    pub fn display(&self, now: DateTime<Utc>, compact: bool) -> String {
        let e = &self.entry;
        let difference = |a: DateTime<Utc>, b: DateTime<Utc>| {
            if a - b < Duration::minutes(1) {
                "<1m".to_string()
            } else {
                model::until(a, b)
            }
        };
        let status = match self.arrived {
            Some(t) if t == e.expected => "arrived on time".into(),
            Some(t) if t < e.expected => format!("arrived {} early", difference(e.expected, t)),
            Some(t) => format!("arrived {} late", difference(t, e.expected)),
            None if now > e.expected => format!("overdue {}", model::until(now, e.expected)),
            None if compact => countdown(e.expected, now),
            None => format!("expected in {}", model::until(e.expected, now)),
        };
        let date = if compact {
            Zone::System
                .local(e.expected)
                .format("%d/%m %H:%M")
                .to_string()
        } else {
            Zone::System.show(e.expected)
        };
        format!(
            "#{} {} ~{} · {}  {}",
            e.id,
            e.agent,
            date,
            status,
            crate::text::replace_controls(e.note.as_deref().unwrap_or(""))
        )
    }
}

pub fn countdown(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if at >= now {
        format!("in {}", model::until(at, now))
    } else {
        format!("{} ago", model::until(now, at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_day_visibility_counts_from_arrival_or_the_missed_estimate() {
        let now = Utc::now();
        let cutoff = now - Duration::days(3);
        let mut row = Status {
            entry: Entry {
                id: 1,
                agent: "codex".into(),
                zone: "UTC".into(),
                note: None,
                expected: cutoff,
                added: cutoff,
            },
            arrived: None,
        };
        assert!(row.visible(now));
        row.entry.expected -= Duration::hours(1);
        assert_eq!(row.state(now), "overdue");
        assert!(!row.visible(now));
        row.arrived = Some(cutoff);
        assert_eq!(row.state(now), "arrived");
        assert!(row.visible(now));
        assert!(!row.visible(now + Duration::seconds(1)));
    }
}
