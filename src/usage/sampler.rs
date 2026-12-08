//! Run one background round under a lock shared by all sampler invocations.

use anyhow::{bail, Result};
use chrono::{DateTime, Duration, Utc};
use serde::Serialize;

use super::{codex_logs, samples::SampleSource};
use crate::model::WindowKind;
use crate::refresh::Schedule;
use crate::store::{Account, Registry, Settings, MIN_REFRESH_MINUTES};
use crate::{fsx, paths, refresh};

pub fn interval(
    settings: &Settings,
    now: DateTime<Utc>,
    weekly_reset: Option<DateTime<Utc>>,
) -> Duration {
    let near = weekly_reset.is_some_and(|t| {
        t >= now && t - now <= Duration::hours(settings.usage_near_reset_hours as i64)
    });
    let normal = settings.usage_sample_minutes;
    let minutes = if near {
        settings.usage_near_reset_minutes.min(normal)
    } else {
        normal
    };
    Duration::minutes(minutes.max(MIN_REFRESH_MINUTES) as i64)
}

pub fn account_interval(settings: &Settings, account: &Account, now: DateTime<Utc>) -> Duration {
    let reset = account
        .snapshot()
        .and_then(|snap| {
            let week = snap.selection_weekly()?;
            if !matches!(week.kind, WindowKind::Weekly | WindowKind::WeeklyScoped) {
                return None;
            }
            week.resets_at.filter(|t| *t >= snap.fetched_at)
        })
        .map(|t| t.max(now));
    // Keep the short interval until one observation passes the deadline.
    interval(settings, now, reset)
}

#[derive(Debug, Default, Serialize)]
pub struct Round {
    pub fetched: Vec<String>,
    pub imported: usize,
    pub shared_codex_dirs: usize,
    pub errors: Vec<String>,
}

pub fn run() -> Result<Round> {
    fsx::with_lock(&paths::usage_dir().join("sampler"), || {
        let settings = Settings::load()?;
        let mut registry = Registry::load()?;
        // Discover a root login that matches a profile before choosing which
        // account to ask, including on the first run after setup.
        crate::view::facts(&mut registry);
        let now = Utc::now();
        let mut result = Round::default();
        match codex_logs::import(&registry, now, settings.history_days) {
            Ok(import) => {
                result.imported = import.samples;
                result.shared_codex_dirs = import.shared_dirs;
                result.errors = import.errors;
            }
            Err(e) => result.errors.push(format!("Codex logs: {e:#}")),
        }
        let schedule = Schedule::Background(&settings);
        let due = refresh::round(&registry.accounts, schedule, now, |_| false);
        for (key, outcome) in refresh::fetch_many(&due, Some(schedule), SampleSource::Background) {
            match outcome {
                Ok(true) => result.fetched.push(key),
                Ok(false) => {}
                Err(e) => result.errors.push(format!("{key}: {e}")),
            }
        }
        Ok(result)
    })
}

pub fn command(quiet: bool, json: bool) -> Result<()> {
    let round = run()?;
    if !quiet && json {
        println!("{}", serde_json::to_string_pretty(&round)?);
    } else if !quiet {
        if round.fetched.is_empty() {
            println!("No usage fetched.");
        }
        for account in &round.fetched {
            println!("Fetched {account}.");
        }
        println!("Imported {} Codex quota samples.", round.imported);
        if round.shared_codex_dirs > 0 {
            println!(
                "Skipped {} shared Codex session directories with unknown account ownership.",
                round.shared_codex_dirs
            );
        }
    }
    if !round.errors.is_empty() {
        bail!("{}", round.errors.join("\n"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::testutil::Sandbox;

    #[test]
    fn usage_sampler_does_not_pull_accounts_into_a_round_early() {
        let sandbox = Sandbox::new();
        let mut a = crate::manage::create(Harness::Claude, "a").unwrap();
        let mut b = crate::manage::create(Harness::Claude, "b").unwrap();
        sandbox.login(&a);
        sandbox.login(&b);
        let now = Utc::now();
        a.meta.refresh.last_attempt = Some(now - Duration::minutes(30));
        b.meta.refresh.last_attempt = Some(now - Duration::minutes(18));
        let settings = Settings::default();
        assert_eq!(
            refresh::round(
                &[a.clone(), b.clone()],
                Schedule::Background(&settings),
                now,
                |_| false
            ),
            [a.key()]
        );
        b.meta.refresh.data = Some(crate::testutil::week(20.0, 10.0, 6));
        b.meta.refresh.data.as_mut().unwrap().windows[1].resets_at = Some(now + Duration::hours(6));
        assert_eq!(
            refresh::round(
                &[a.clone(), b.clone()],
                Schedule::Background(&settings),
                now,
                |_| false
            ),
            [a.key(), b.key()]
        );
        b.meta.refresh.retry_at = Some(now + Duration::hours(1));
        assert_eq!(
            refresh::round(
                &[a.clone(), b],
                Schedule::Background(&settings),
                now,
                |_| false
            ),
            [a.key()]
        );
    }

    #[test]
    fn usage_sampler_respects_the_minimum_and_keeps_sampling_past_a_deadline() {
        let now = Utc::now();
        let settings = Settings {
            usage_near_reset_minutes: 0,
            ..Settings::default()
        };
        let mut snapshot = crate::testutil::week(0.0, 0.0, -1);
        snapshot.fetched_at = now - Duration::hours(2);
        let mut account = Account {
            harness: Harness::Claude,
            meta: crate::store::AccountMeta {
                refresh: crate::store::Refresh {
                    data: Some(snapshot),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        assert_eq!(
            account_interval(&settings, &account, now),
            Duration::minutes(MIN_REFRESH_MINUTES as i64)
        );
        account.meta.refresh.data.as_mut().unwrap().fetched_at = now;
        assert_eq!(
            account_interval(&settings, &account, now),
            Duration::minutes(30)
        );
    }
}
