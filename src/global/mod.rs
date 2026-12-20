//! Announcements are local reminders. Only readings can create a reset.
mod command;
mod history;
pub(crate) use history::eligible;
pub use history::{difference, Arrival, Member, Status};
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub id: u64,
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accounts: Option<Vec<Target>>,
    pub expected: DateTime<Utc>,
    pub zone: String,
    pub note: Option<String>,
    pub added: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub arrivals: Vec<Arrival>,
    /// Logins that could not be observed. Frozen with the outcome on closing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unseen: Vec<Member>,
    /// None while pending. Completion or timeout freezes the missing names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<Vec<Member>>,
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

pub fn pending(rows: &[Status]) -> impl Iterator<Item = &Status> + Clone {
    rows.iter().filter(|r| r.entry.missed.is_none())
}

pub fn end<'a>(
    entries: impl IntoIterator<Item = &'a Status>,
    account: &Account,
    window: &model::Window,
    now: DateTime<Utc>,
) -> Option<End> {
    let vendor = window.resets_at?;
    let expected = entries
        .into_iter()
        .filter(|r| r.pending_for(account))
        .map(|r| &r.entry)
        .filter(|e| e.expected > now && e.expected < vendor)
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
}
#[derive(PartialEq, Serialize, Deserialize)]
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
            let mut entry = if let Some(id) = id {
                book.take(id)?
            } else {
                let id = book.next_id;
                book.next_id = id.checked_add(1).context("global reset IDs exhausted")?;
                Entry {
                    id,
                    agent: agent.id().into(),
                    accounts: None,
                    expected,
                    zone: String::new(),
                    note: None,
                    added: Utc::now(),
                    arrivals: vec![],
                    unseen: vec![],
                    missed: None,
                }
            };
            let accounts = match audience {
                Audience::Keep => entry.accounts.clone(),
                Audience::All => None,
                Audience::Only(targets) => Some(targets),
            };
            let same_accounts = match (&entry.accounts, &accounts) {
                (Some(a), Some(b)) => a.len() == b.len() && a.iter().all(|id| b.contains(id)),
                (None, None) => true,
                _ => false,
            };
            let same_promise = entry.expected == expected && entry.agent == agent.id();
            if !same_promise {
                entry.arrivals.clear();
            }
            if !same_promise || !same_accounts {
                entry.missed = None;
                entry.unseen.clear();
            }
            book.last_zone = zone.trim().into();
            entry.zone.clone_from(&book.last_zone);
            entry.note = note.or(entry.note).filter(|s| !s.is_empty());
            entry.agent = agent.id().into();
            entry.expected = expected;
            entry.accounts = accounts;
            entry.validate_accounts()?;
            if let Some(ids) = &entry.accounts {
                entry.arrivals.retain(|a| ids.contains(&a.member.target));
            }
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
}
impl Status {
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
        let status = match self.latest() {
            Some(a) if self.complete() => format!("arrived {}", a.difference(e.expected)),
            Some(_) => {
                let got = e.arrivals.len();
                let total = got + self.outstanding().len();
                let rest = if self.expired(now) {
                    "missed"
                } else if now > e.expected {
                    "overdue"
                } else {
                    "waiting"
                };
                format!("{got}/{total} arrived · {rest}")
            }
            None if self.state(now) == "not_seen" => "not seen".into(),
            None if self.expired(now) => "never came".into(),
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
            arrivals: vec![],
            unseen: vec![],
            missed: None,
        };
        let mut w = model::Window {
            kind: model::WindowKind::Session,
            label: "5h".into(),
            used_pct: 25.,
            resets_at: Some(now + Duration::hours(4)),
            window_secs: Some(18000),
        };
        let entries = [entry(1, 4), entry(2, 3), entry(3, 1), entry(4, -1)].map(Status::new);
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
}
