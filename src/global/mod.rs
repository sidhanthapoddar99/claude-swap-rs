//! Announcements are local reminders. Only readings can create a reset.
mod command;
pub mod zone;
pub use command::{Command, HELP};

use crate::{
    fsx,
    harness::Harness,
    model, paths,
    store::{Account, Registry, Settings},
    usage,
};
use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use zone::Zone;

/// Numeric account keys survive renames but may be reused after removal.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Target {
    key: String,
    created_at: Option<DateTime<Utc>>,
}
impl Target {
    pub fn of(account: &Account) -> Self {
        Self {
            key: account.key(),
            created_at: account.meta.created_at,
        }
    }
    pub fn matches(&self, account: &Account) -> bool {
        self.key == account.key() && self.created_at == account.meta.created_at
    }
}

pub enum Audience {
    Keep,
    All,
    Only(Vec<Target>),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<Target>>,
    pub expected: DateTime<Utc>,
    pub zone: String,
    pub note: Option<String>,
    pub added: DateTime<Utc>,
}

/// The vendor clock stays on Window. Only the live display uses this end.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Expected {
    pub id: u64,
    pub at: DateTime<Utc>,
}

#[derive(Clone, Copy)]
pub struct End {
    pub at: DateTime<Utc>,
    pub expected: Option<Expected>,
}

impl End {
    pub fn mark(self) -> &'static str {
        if self.expected.is_some() {
            "~"
        } else {
            ""
        }
    }
    pub fn countdown(self, now: DateTime<Utc>) -> String {
        format!("{}{}", self.mark(), model::until(self.at, now))
    }
    /// Compute the start from the original window before using this view.
    pub fn for_pace(self, w: &model::Window) -> std::borrow::Cow<'_, model::Window> {
        let mut display = std::borrow::Cow::Borrowed(w);
        if self.expected.is_some() {
            display.to_mut().resets_at = Some(self.at);
        }
        display
    }
}

pub fn pending(rows: &[Status]) -> impl Iterator<Item = &Entry> + Clone {
    rows.iter()
        .filter(|r| r.arrived.is_none())
        .map(|r| &r.entry)
}

pub fn end<'a>(
    entries: impl IntoIterator<Item = &'a Entry>,
    account: &Account,
    window: &model::Window,
    now: DateTime<Utc>,
) -> Option<End> {
    let vendor = window.resets_at?;
    let expected = entries
        .into_iter()
        .filter(|e| e.covers(account) && e.expected > now && e.expected < vendor)
        .min_by_key(|e| (e.expected, e.id))
        .map(|e| Expected {
            id: e.id,
            at: e.expected,
        });
    Some(End {
        at: expected.map_or(vendor, |e| e.at),
        expected,
    })
}

impl Entry {
    pub fn covers(&self, account: &Account) -> bool {
        self.agent == account.harness.id()
            && self
                .accounts
                .as_ref()
                .is_none_or(|targets| targets.iter().any(|t| t.matches(account)))
    }

    fn validate_accounts(&self) -> Result<()> {
        if let Some(targets) = &self.accounts {
            ensure!(
                !targets.is_empty(),
                "choose at least one account or all accounts"
            );
            for t in targets {
                ensure!(
                    crate::store::parse_key(&t.key).is_some_and(|(h, _)| h.id() == self.agent),
                    "{} does not belong to {}",
                    t.key,
                    self.agent
                );
            }
        }
        Ok(())
    }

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
            e.validate_accounts()?;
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
        audience: Audience,
    ) -> Result<Entry> {
        let expected = Zone::parse(zone)?.resolve(date)?;
        Self::update(|book| {
            let (id, added, note, previous) = if let Some(id) = id {
                let old = book.take(id)?;
                (id, old.added, note.or(old.note), old.accounts)
            } else {
                let id = book.next_id;
                book.next_id = id.checked_add(1).context("global reset IDs exhausted")?;
                (id, Utc::now(), note, None)
            };
            book.last_zone = zone.trim().into();
            let entry = Entry {
                id,
                agent: agent.id().into(),
                accounts: match audience {
                    Audience::Keep => previous,
                    Audience::All => None,
                    Audience::Only(targets) => Some(targets),
                },
                expected,
                zone: book.last_zone.clone(),
                note: note.filter(|s| !s.is_empty()),
                added,
            };
            entry.validate_accounts()?;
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

    pub fn upcoming(
        mut self,
        reg: &Registry,
        settings: &Settings,
        now: DateTime<Utc>,
    ) -> Result<Vec<Entry>> {
        self.entries.retain(|e| e.expected > now);
        Ok(self
            .statuses(reg, settings, now)?
            .into_iter()
            .filter(|r| r.arrived.is_none())
            .map(|r| r.entry)
            .collect())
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
                .filter(|r| {
                    r.entry.covers(account) && r.entry.expected <= now + Duration::hours(24)
                })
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
        format!(
            "#{} {} {}",
            self.entry.id,
            self.entry.agent,
            self.details(now, compact)
        )
    }

    pub fn details(&self, now: DateTime<Utc>, compact: bool) -> String {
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
            None if compact => model::until(e.expected, now),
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
        let note = crate::text::replace_controls(e.note.as_deref().unwrap_or(""));
        if compact {
            format!("~{date} {status} {note}")
        } else {
            format!("~{date} · {status}  {note}")
        }
    }
}

pub fn countdown(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if (at - now).abs() < Duration::minutes(1) {
        "now".into()
    } else if at > now {
        format!("in {}", model::until(at, now))
    } else {
        format!("{} ago", model::until(now, at))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn earlier_estimates_only_shorten_live_windows() {
        let now = Utc::now();
        let account = Account {
            harness: Harness::Codex,
            meta: Default::default(),
        };
        let entry = |id, hours| Entry {
            id,
            agent: "codex".into(),
            accounts: None,
            expected: now + Duration::hours(hours),
            zone: "UTC".into(),
            note: None,
            added: now,
        };
        let mut w = model::Window {
            kind: model::WindowKind::Session,
            label: "5h".into(),
            used_pct: 25.,
            resets_at: Some(now + Duration::hours(4)),
            window_secs: Some(18000),
        };
        let entries = [entry(1, 4), entry(2, 3), entry(3, 1), entry(4, -1)];
        let pick = |w: &model::Window, hours| {
            end(&entries, &account, w, now + Duration::hours(hours))
                .and_then(|e| e.expected)
                .map(|e| e.id)
        };
        assert_eq!(pick(&w, 0), Some(3));
        assert_eq!(pick(&w, 1), Some(2));
        assert_eq!(pick(&w, 3), None);
        assert_eq!(pick(&w, 5), None);
        w.resets_at = None;
        assert_eq!(pick(&w, 0), None);
        for (mins, expected) in [
            (3 * 1440 + 9 * 60, "3d 9h"),
            (2880, "2d 0h"),
            (1980, "1d 9h"),
            (597, "9h 57m"),
            (-5, "0m"),
        ] {
            let at = now + Duration::minutes(mins);
            let mut end = End { at, expected: None };
            assert_eq!(end.countdown(now), expected);
            end.expected = Some(Expected { id: 1, at });
            assert_eq!(end.countdown(now), format!("~{expected}"));
        }
    }

    #[test]
    fn three_day_visibility_counts_from_arrival_or_the_missed_estimate() {
        let now = Utc::now();
        let cutoff = now - Duration::days(3);
        let mut row = Status {
            entry: Entry {
                id: 1,
                agent: "codex".into(),
                accounts: None,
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
