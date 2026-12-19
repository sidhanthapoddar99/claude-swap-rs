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

use anyhow::Context;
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

/// A cycle, and what this computer's logs say of it.
#[derive(serde::Serialize)]
struct CycleUse {
    #[serde(flatten)]
    cycle: cycles::Cycle,
    /// How much of what this computer sent on the account in the cycle came
    /// from the cache, `null` when it sent nothing. Not in the JSON at all
    /// when the logs were not read for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_pct: Option<Option<f64>>,
}

/// Put `cache_pct` in the cycles of each account, from this computer's logs.
fn cache_shares<'a, C>(
    registry: &crate::store::Registry,
    now: DateTime<Utc>,
    accounts: impl Iterator<Item = (&'a str, C)>,
) -> anyhow::Result<()>
where
    C: Iterator<Item = &'a mut CycleUse>,
{
    // The cycles of two limits overlap, so each limit of an account goes in a
    // set of its own.
    let mut sets: Vec<ledger::CycleTotals> = Vec::new();
    let mut placed = Vec::new();
    for (account, cycles) in accounts {
        let mut limits: Vec<WindowId> = Vec::new();
        for found in cycles {
            let window = &found.cycle.window;
            let set = limits.iter().position(|w| w == window).unwrap_or_else(|| {
                limits.push(window.clone());
                limits.len() - 1
            });
            if set == sets.len() {
                sets.push(ledger::CycleTotals::new(now));
            }
            sets[set].track(account, found.cycle.start, found.cycle.end);
            placed.push((account, set, found));
        }
    }
    ledger::fill(&crate::paths::usage_dir(), registry, &mut sets)?;
    for (account, set, found) in placed {
        found.cache_pct = sets[set]
            .get(account, found.cycle.start, found.cycle.end)
            .map(|totals| totals.tokens.cache_pct());
    }
    Ok(())
}

/// `cache_pct` puts the cache share in the JSON. It is for who asks: the logs
/// have to be read request by request, as a cycle starts within a day.
pub fn resets_cmd(account: Option<&str>, json: bool, cache_pct: bool) -> anyhow::Result<()> {
    use crate::store::Registry;
    use serde::Serialize;

    #[derive(Serialize)]
    struct AccountResets {
        account: String,
        resets: Vec<resets::Reset>,
        /// The closed ones only, so each has an end.
        cycles: Vec<CycleUse>,
        /// The one going on now of each limit.
        open_cycles: Vec<CycleUse>,
    }

    let registry = Registry::load()?;
    let settings = Settings::load()?;
    let globals = crate::global::Book::load()?;
    let accounts = match account {
        Some(account) => vec![registry.find_any(account)?],
        None => registry
            .accounts
            .iter()
            .filter(|a| crate::access::enabled(a))
            .collect(),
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
        for (window, mut trend) in resets::trends(&readings(account, now)?, &settings) {
            trend.announce(account.harness.id(), &globals.entries);
            let live = live_start(account, &window, now);
            let (closed, open): (Vec<_>, Vec<_>) = cycles::cycles(&window, &trend, live)
                .into_iter()
                .map(|cycle| CycleUse {
                    cycle,
                    cache_pct: None,
                })
                .partition(|c| c.cycle.end.is_some());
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
        if cache_pct {
            let found = output.iter_mut().map(|a| {
                (
                    a.account.as_str(),
                    a.cycles.iter_mut().chain(&mut a.open_cycles),
                )
            });
            cache_shares(&registry, now, found).context("could not read the agents' logs")?;
        }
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
                reset.cause.word(),
                reset.gap_secs,
            );
        }
        for CycleUse { cycle, .. } in account.cycles.into_iter().chain(account.open_cycles) {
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
                    .cause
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
    fn the_cache_share_of_a_cycle_is_of_its_own_tokens_when_limits_overlap() {
        use crate::harness::Harness;
        use chrono::Duration;
        let sandbox = crate::testutil::Sandbox::new();
        let project = sandbox.native(Harness::Claude).join("projects/example");
        std::fs::create_dir_all(&project).unwrap();
        let now = Utc::now();
        let hours = |n: i64| now - Duration::hours(n);
        // Half of it from the cache long ago, and 90% an hour ago.
        let log: String = [(hours(20), 50, 50), (hours(1), 10, 90)]
            .into_iter()
            .enumerate()
            .map(|(id, (time, input, read))| {
                let record = serde_json::json!({
                    "type": "assistant", "timestamp": time, "sessionId": "example",
                    "message": { "id": id.to_string(), "model": "claude-opus-5-5", "usage": {
                        "input_tokens": input, "cache_read_input_tokens": read, "output_tokens": 7
                    }}
                });
                format!("{record}\n")
            })
            .collect();
        std::fs::write(project.join("example.jsonl"), log).unwrap();
        let cycle = |kind, start, end| CycleUse {
            cycle: cycles::Cycle {
                window: WindowId {
                    kind,
                    label: "limit".into(),
                    quota_group: None,
                },
                start,
                end,
                ended: None,
                cause: None,
                peak_used: None,
                used_at_end: None,
                samples: 0,
                complete: false,
                began: None,
                left_over: 0.0,
                points: 0..0,
            },
            cache_pct: None,
        };
        let mut found = [
            cycle(WindowKind::Weekly, hours(30), None),
            cycle(WindowKind::Session, hours(21), Some(hours(16))),
            cycle(WindowKind::Session, hours(16), Some(hours(11))),
            cycle(WindowKind::Session, hours(2), None),
        ];
        let registry = crate::store::Registry::load().unwrap();
        for _ in 0..2 {
            found.iter_mut().for_each(|c| c.cache_pct = None);
            let accounts = [("claude-0", found.iter_mut())];
            cache_shares(&registry, now, accounts.into_iter()).unwrap();
            let shares: Vec<_> = found.iter().map(|c| c.cache_pct).collect();
            assert_eq!(
                shares,
                [
                    Some(Some(70.0)),
                    Some(Some(50.0)),
                    Some(None),
                    Some(Some(90.0))
                ]
            );
        }
    }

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
