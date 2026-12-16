use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{ensure, Context, Result};
use chrono::{DateTime, Days, NaiveDate, Utc};
use clap::ValueEnum;
use serde::{Deserialize, Serialize};

use crate::store::Registry;

use super::{calendar::local_date, refresh, Amount, DayKey, Totals};

#[derive(Debug, Clone, Copy, Default, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Group {
    #[default]
    Model,
    Account,
    Agent,
    Space,
    Project,
    Day,
}

impl Group {
    fn label(self, key: &DayKey) -> String {
        match self {
            Self::Model => key.model.clone(),
            Self::Account => key.account.clone(),
            Self::Agent => key.agent.clone(),
            Self::Space => key.space.clone(),
            Self::Project => key.project.clone(),
            Self::Day => local_date(key.day).to_string(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub enum Range {
    Days(u32),
    Since(NaiveDate),
}

impl Range {
    fn start(self, today: NaiveDate) -> Result<NaiveDate> {
        match self {
            Self::Days(days) => {
                ensure!(days > 0, "--days must be at least 1");
                today
                    .checked_sub_days(Days::new(u64::from(days - 1)))
                    .context("--days is out of range")
            }
            Self::Since(since) => {
                ensure!(since <= today, "--since must be on or before today");
                Ok(since)
            }
        }
    }
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Row {
    pub label: String,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct Day {
    pub day: NaiveDate,
    #[serde(flatten)]
    pub totals: Totals,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Activity {
    pub day: NaiveDate,
    pub tokens: u64,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Streaks {
    pub current: usize,
    pub longest: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Report {
    pub since: NaiveDate,
    pub through: NaiveDate,
    pub by: Group,
    pub totals: Totals,
    pub rows: Vec<Row>,
    pub days: Vec<Day>,
    pub activity: Vec<Activity>,
    pub streaks: Streaks,
    pub busiest_day: Option<Activity>,
    pub skipped_records: u64,
    /// The models with no price on any day the ledger has, so one download
    /// looks for them all, whatever the range.
    #[serde(skip)]
    pub ever_unpriced: BTreeSet<String>,
}

/// The current and the longest run of days with any usage. Today, still
/// empty, does not break the current run.
pub fn streaks(activity: &[Activity]) -> Streaks {
    let mut consecutive = 0;
    let mut longest = 0;
    for day in activity {
        if day.tokens == 0 {
            consecutive = 0;
        } else {
            consecutive += 1;
            longest = longest.max(consecutive);
        }
    }
    // Today can still be active later. Keep yesterday's running streak
    // through the current day until today's first request arrives.
    let current = activity
        .iter()
        .rev()
        .enumerate()
        .skip_while(|(i, day)| *i == 0 && day.tokens == 0)
        .take_while(|(_, day)| day.tokens > 0)
        .count();
    Streaks { current, longest }
}

pub fn report(
    dir: &Path,
    registry: &Registry,
    now: DateTime<Utc>,
    range: Range,
    by: Group,
) -> Result<Report> {
    let today = local_date(now);
    let since = range.start(today)?;
    let activity_start = today
        .checked_sub_days(Days::new(364))
        .context("activity window is out of range")?;
    let (daily, scan) = refresh(dir, registry, false, &mut [])?;
    // As the dashboard's Analytics counts: a disabled account's tokens stay
    // in the ledger, but no report adds them in until it is enabled again.
    let disabled: BTreeSet<String> = registry
        .accounts
        .iter()
        .filter(|a| !crate::access::enabled(a))
        .map(|a| a.key())
        .collect();
    let mut totals = Amount::default();
    let mut groups = BTreeMap::<String, Amount>::new();
    let mut days = BTreeMap::<NaiveDate, Amount>::new();
    let mut recent = BTreeMap::<NaiveDate, u64>::new();
    let mut ever_unpriced = BTreeSet::new();
    for row in daily {
        ever_unpriced.extend(row.amount.unpriced.iter().cloned());
        if disabled.contains(&row.key.account) {
            continue;
        }
        let day = local_date(row.key.day);
        if day > today {
            continue;
        }
        if day >= activity_start {
            *recent.entry(day).or_default() += row.amount.tokens.total();
        }
        if day >= since {
            totals.add(&row.amount)?;
            groups
                .entry(by.label(&row.key))
                .or_default()
                .add(&row.amount)?;
            days.entry(day).or_default().add(&row.amount)?;
        }
    }
    let mut rows: Vec<_> = groups
        .into_iter()
        .map(|(label, amount)| Row {
            label,
            totals: amount.totals(),
        })
        .collect();
    if !matches!(by, Group::Day) {
        rows.sort_by_key(|r| std::cmp::Reverse(r.totals.total_tokens));
    }
    let days = days
        .into_iter()
        .map(|(day, amount)| Day {
            day,
            totals: amount.totals(),
        })
        .collect();
    let activity: Vec<_> = activity_start
        .iter_days()
        .take(365)
        .map(|day| Activity {
            day,
            tokens: recent.get(&day).copied().unwrap_or_default(),
        })
        .collect();
    let busiest_day = activity
        .iter()
        .filter(|day| day.tokens > 0)
        .max_by_key(|day| day.tokens)
        .copied();
    let streaks = streaks(&activity);
    Ok(Report {
        since,
        through: today,
        by,
        totals: totals.totals(),
        rows,
        days,
        activity,
        streaks,
        busiest_day,
        skipped_records: scan.skipped_records,
        ever_unpriced,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::testutil::Sandbox;

    #[test]
    fn a_short_report_still_names_every_model_with_no_price() {
        let sb = Sandbox::new();
        let now = Utc::now();
        let logs = sb.native(Harness::Claude).join("projects/p");
        std::fs::create_dir_all(&logs).unwrap();
        let line = |id: &str, model: &str, days: i64| {
            let event = serde_json::json!({
                "type": "assistant", "sessionId": "s", "requestId": id, "cwd": "/work",
                "timestamp": now - chrono::TimeDelta::days(days),
                "message": {"id": id, "model": model, "usage": {"input_tokens": 5, "output_tokens": 1}}
            });
            format!("{event}\n")
        };
        let text = line("a", "mystery-old", 20) + &line("b", "mystery-new", 0);
        std::fs::write(logs.join("s.jsonl"), text).unwrap();
        let registry = Registry::load().unwrap();
        let dir = crate::paths::usage_dir();
        let report = report(&dir, &registry, now, Range::Days(1), Group::Model).unwrap();
        assert_eq!(report.totals.unpriced_models, ["mystery-new"]);
        assert!(report
            .ever_unpriced
            .iter()
            .eq(["mystery-new", "mystery-old"]));
    }

    #[test]
    fn a_disabled_accounts_tokens_are_left_out_of_the_report() {
        let sb = Sandbox::new();
        let now = Utc::now();
        sb.native(Harness::Claude);
        let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
        let logs = work.config_dir().join("projects/p");
        std::fs::create_dir_all(&logs).unwrap();
        let event = serde_json::json!({
            "type": "assistant", "sessionId": "s", "requestId": "a", "cwd": "/work",
            "timestamp": now,
            "message": {"id": "a", "model": "claude-opus-4-1", "usage": {"input_tokens": 5, "output_tokens": 1}}
        });
        std::fs::write(logs.join("s.jsonl"), format!("{event}\n")).unwrap();
        let dir = crate::paths::usage_dir();
        let by_account = || {
            let registry = Registry::load().unwrap();
            let r = report(&dir, &registry, now, Range::Days(1), Group::Account).unwrap();
            let rows: Vec<String> = r.rows.iter().map(|r| r.label.clone()).collect();
            (rows, r.totals.total_tokens)
        };
        assert_eq!(by_account(), (vec!["claude-1".to_string()], 6));
        crate::manage::set_enabled(&mut work, false).unwrap();
        assert_eq!(by_account(), (Vec::<String>::new(), 0));
    }
}
