//! Usage analytics: account-wide quota observations and reset history, and
//! this computer's tokens and their list-price value.

pub(crate) mod cycles;
pub mod ledger;
pub mod pace;
pub mod prices;
pub mod resets;
pub mod sampler;
pub mod samples;
pub mod service;
pub mod spaces;
pub mod tokens;

mod codex_logs;

pub use samples::{latest, samples};

use chrono::{DateTime, Utc};

use crate::model::{Snapshot, Window};
use crate::store::{Account, Settings};
use samples::{Sample, SampleSource, WindowId};

/// An account's readings up to now, the one it is shown by among them.
pub(crate) fn readings(account: &Account, now: DateTime<Utc>) -> anyhow::Result<Vec<Sample>> {
    let mut readings = samples(&account.key(), None)?;
    readings.retain(|s| s.t <= now);
    if let Some(snapshot) = account.snapshot().filter(|s| s.fetched_at <= now) {
        let at = readings.partition_point(|s| s.t < snapshot.fetched_at);
        if readings.get(at).is_none_or(|s| s.t != snapshot.fetched_at) {
            let reading = Sample::from_snapshot(snapshot, SampleSource::Dashboard);
            readings.insert(at, reading);
        }
    }
    Ok(readings)
}

/// When the vendor says the window in progress began. `None` when the last
/// fetch failed, or its window is over: then what runs now is not known.
pub(crate) fn live_start(
    account: &Account,
    window: &WindowId,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if account.meta.refresh.error.is_some() {
        return None;
    }
    let snapshot = account.snapshot()?;
    let w = snapshot
        .windows
        .iter()
        .find(|w| resets::identity(&WindowId::of(snapshot, w)) == *window)?;
    window_start(snapshot, w, now)
}

/// When the window in progress of a snapshot began: by the time it was read,
/// since it ran then.
fn window_start(snapshot: &Snapshot, w: &Window, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    Some(w.began(now)?.min(snapshot.fetched_at))
}

pub(crate) fn forget_account(key: &str) -> anyhow::Result<()> {
    samples::forget(key)?;
    match std::fs::remove_file(crate::paths::history_file(key)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    codex_logs::forget(key)
}

fn window_name(window: &WindowId) -> String {
    use crate::model::WindowKind::*;
    let period = match window.kind {
        Session | SessionScoped => "5h",
        Weekly | WeeklyScoped => "week",
        Daily => "day",
        Monthly => "month",
        Other => return window.label.clone(),
    };
    if window.quota_group.is_some() || matches!(window.kind, WeeklyScoped | SessionScoped) {
        format!("{} ({period})", window.label)
    } else {
        window.label.clone()
    }
}

pub fn resets_cmd(account: Option<&str>, json: bool) -> anyhow::Result<()> {
    use crate::store::Registry;
    use serde::Serialize;

    #[derive(Serialize)]
    struct AccountResets {
        account: String,
        resets: Vec<resets::Reset>,
        /// The closed ones only, so each has an end.
        cycles: Vec<cycles::Cycle>,
        /// The one going on now of each limit.
        open_cycles: Vec<cycles::Cycle>,
    }

    let registry = Registry::load()?;
    let settings = Settings::load()?;
    let accounts = match account {
        Some(account) => vec![registry.find_any(account)?],
        None => registry.accounts.iter().collect(),
    };
    let now = Utc::now();
    let mut output = Vec::new();
    for account in accounts {
        let key = account.key();
        let mut found = AccountResets {
            account: key,
            resets: Vec::new(),
            cycles: Vec::new(),
            open_cycles: Vec::new(),
        };
        for (window, trend) in resets::trends(&readings(account, now)?, &settings) {
            let live = live_start(account, &window, now);
            let (closed, open): (Vec<_>, Vec<_>) = cycles::cycles(&window, &trend, live)
                .into_iter()
                .partition(|c| c.end.is_some());
            found.cycles.extend(closed);
            found.open_cycles.extend(open);
            found.resets.extend(trend.resets);
        }
        found
            .resets
            .sort_by(|a, b| (a.by, a.after, &a.window).cmp(&(b.by, b.after, &b.window)));
        output.push(found);
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    for account in output {
        println!("{}", account.account);
        if account.resets.is_empty() {
            println!("  No observed resets.");
        }
        for reset in account.resets {
            let used = reset
                .used_before
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            println!(
                "  {} reset between {} and {} · {} · {used} used before · {}s gap",
                window_name(&reset.window),
                reset.after,
                reset.by,
                reset.kind.word(),
                reset.gap_secs,
            );
        }
        for cycle in account.cycles.into_iter().chain(account.open_cycles) {
            let peak = cycle
                .peak_used
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            let end = cycle
                .used_at_end
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            let open = cycle.end.is_none();
            println!(
                "  {} cycle {} to {} · {}{peak} peak · {end} {} · {} samples{}",
                window_name(&cycle.window),
                cycle.start,
                cycle.end.map_or_else(|| "now".into(), |t| t.to_string()),
                cycle
                    .ended
                    .map_or_else(String::new, |k| format!("ended {} · ", k.word())),
                if open { "so far" } else { "at end" },
                cycle.samples,
                if open || cycle.complete {
                    ""
                } else {
                    " · incomplete"
                },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;

    #[test]
    fn usage_reset_text_distinguishes_each_window_in_a_quota_group() {
        let mut window = WindowId {
            kind: WindowKind::SessionScoped,
            label: "Gemini".into(),
            quota_group: Some("Gemini".into()),
        };
        assert_eq!(window_name(&window), "Gemini (5h)");
        window.kind = WindowKind::WeeklyScoped;
        assert_eq!(window_name(&window), "Gemini (week)");
    }
}
