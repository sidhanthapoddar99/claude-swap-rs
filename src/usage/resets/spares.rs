//! Grant readings can be hours apart. Match them to detected drops only
//! after all the windows have been analysed, without changing their shape.
use super::{Reset, ResetKind, Sample, Trend, WindowId, JITTER};
use chrono::{DateTime, Duration, Utc};
use std::collections::BTreeMap;

const MAX_BORROW: Duration = Duration::hours(12);

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Spare {
    /// No pair of balances. Keep the historical shape-based label.
    Missing,
    /// There are balances, but they cannot establish what happened.
    Unknown,
    Used,
    Intact,
}

fn buckets(sample: &Sample) -> Option<BTreeMap<DateTime<Utc>, u64>> {
    let mut counts = BTreeMap::new();
    let mut total = sample.spare_no_expiry;
    for &(expiry, count) in &sample.spare_expiries {
        if expiry <= sample.t {
            return None;
        }
        total = total.checked_add(u64::from(count))?;
        *counts.entry(expiry).or_default() += u64::from(count);
    }
    (total == sample.spare_count?).then_some(counts)
}

/// A new grant can mask a spend in the total. Compare complete balances
/// by expiry, ignoring grants that ran out by the second reading.
fn spent(a: &Sample, b: &Sample) -> Option<bool> {
    let before = buckets(a)?;
    let after = buckets(b)?;
    Some(
        a.spare_no_expiry > b.spare_no_expiry
            || before.into_iter().any(|(expiry, count)| {
                expiry > b.t && after.get(&expiry).copied().unwrap_or(0) < count
            }),
    )
}

/// Each limit can drop once. All observation intervals must overlap, and
/// the earliest and latest exact anchors must agree within vendor jitter.
fn one_event(trends: &[(WindowId, Trend)], a: &Sample, b: &Sample) -> bool {
    let (mut after, mut by) = (a.t, b.t);
    let (mut first, mut last) = (DateTime::<Utc>::MAX_UTC, DateTime::<Utc>::MIN_UTC);
    for (_, trend) in trends {
        let start = trend.resets.partition_point(|r| r.by <= a.t);
        let mut seen = false;
        for r in trend.resets[start..]
            .iter()
            .take_while(|r| r.after < b.t)
            .filter(|r| r.kind != ResetKind::Planned)
        {
            after = after.max(r.after);
            by = by.min(r.by);
            if seen || after >= by {
                return false;
            }
            seen = true;
            if r.exact {
                first = first.min(r.t);
                last = last.max(r.t);
                if last - first > JITTER {
                    return false;
                }
            }
        }
    }
    true
}

fn evidence(reset: &Reset, balances: &[&Sample], trends: &[(WindowId, Trend)]) -> Spare {
    let left = balances.partition_point(|s| s.t <= reset.after);
    let right = balances.partition_point(|s| s.t < reset.by);
    let (Some(a), Some(b)) = (balances[..left].last(), balances.get(right)) else {
        return Spare::Missing;
    };
    if reset.after - a.t > MAX_BORROW || b.t - reset.by > MAX_BORROW {
        return Spare::Missing;
    }
    match spent(a, b) {
        Some(false) => Spare::Intact,
        Some(true) if one_event(trends, a, b) => Spare::Used,
        _ => Spare::Unknown,
    }
}

pub(super) fn apply(samples: &[Sample], trends: &mut [(WindowId, Trend)]) {
    let mut balances: Vec<_> = samples.iter().filter(|s| s.spare_count.is_some()).collect();
    if balances.len() < 2 {
        return;
    }
    balances.sort_unstable_by_key(|s| s.t);
    let mut updates = Vec::new();
    for (i, (_, trend)) in trends.iter().enumerate() {
        for (j, r) in trend.resets.iter().enumerate() {
            if r.kind != ResetKind::Planned {
                updates.push((i, j, evidence(r, &balances, trends)));
            }
        }
    }
    for (i, j, spare) in updates {
        let trend = &mut trends[i].1;
        let reset = &mut trend.resets[j];
        reset.spare = spare;
        reset.relabel(&mut trend.events, false);
    }
}
