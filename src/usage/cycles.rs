//! Cycles of one quota window, cut at its resets. A cycle runs from one reset
//! to the next of any kind: planned, early, restored or partial. A week of
//! the vendor's whose usage is given back on Monday is two cycles, one on each
//! side of it, though its deadline never moved. The Analytics page and
//! `cswap usage resets` both read them from here.

use std::ops::Range;

use chrono::{DateTime, Utc};
use serde::Serialize;

use super::resets::{Cause, Point, Reset, ResetKind, Trend, JITTER};
use super::samples::WindowId;

/// The stretch between two resets, or from the last one to now.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Cycle {
    pub window: WindowId,
    pub start: DateTime<Utc>,
    /// `None` while it is open, and then not in the JSON.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub end: Option<DateTime<Utc>>,
    /// The reset that ended it. In the JSON it has the words of a reset's
    /// `kind`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended: Option<ResetKind>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cause: Option<Cause>,
    pub peak_used: Option<f64>,
    pub used_at_end: Option<f64>,
    pub samples: usize,
    /// It is over, and was read all the way through with no long gap.
    pub complete: bool,
    /// The reset it began with, when that was seen.
    #[serde(skip)]
    pub began: Option<ResetKind>,
    /// What was used already at its first reading, when the reset before it
    /// did not give everything back, or may not have.
    #[serde(skip)]
    pub left_over: f64,
    /// Its readings, in the points of the trend.
    #[serde(skip)]
    pub points: Range<usize>,
}

/// From where the pace of the cycle in progress counts, on every page and in
/// every command, and what was used already there.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CycleStart {
    pub at: DateTime<Utc>,
    pub left_over: f64,
    /// The reset the cycle began with, when that was seen. It is before `at`
    /// when the account stood idle after it.
    pub reset: Option<DateTime<Utc>>,
}

/// The start of the cycle in progress: the latest reset of any kind, or the
/// start of the vendor's window, `live`, when that came later. A vendor starts
/// a new window at the first use, and the idle time before it is in the cycle
/// but is no part of the pace. `None` when no cycle is known to be in progress.
pub(crate) fn current_cycle_start(cycles: &[Cycle], live: DateTime<Utc>) -> Option<CycleStart> {
    let open = cycles.last().filter(|c| c.end.is_none())?;
    let idle = live - open.start > JITTER;
    Some(CycleStart {
        at: if idle { live } else { open.start },
        left_over: if idle { 0.0 } else { open.left_over },
        reset: open.began.map(|_| open.start),
    })
}

/// How a cycle ended, in a word.
pub fn ended(kind: Option<Cause>) -> &'static str {
    kind.map_or("now", Cause::word)
}

/// Where a cycle begins.
struct Start<'a> {
    t: DateTime<Utc>,
    /// The first reading in it.
    point: usize,
    /// The reset it began with. `None` when that was not seen, and the start
    /// is the one the vendor gives for the window.
    reset: Option<&'a Reset>,
}

/// The cycles of a window, oldest first. `live` is the start of the vendor's
/// window in progress: with none, what comes after the last reset is not
/// known, and there is no open cycle. No reset was seen before the first cycle
/// of an account, so it starts where the vendor's window did. With no deadline
/// in the readings that is not known, and it is no cycle.
pub(crate) fn cycles(window: &WindowId, trend: &Trend, live: Option<DateTime<Utc>>) -> Vec<Cycle> {
    let unseen = live
        .filter(|at| began_unseen(&trend.resets, *at))
        .or_else(|| first_window(trend))
        .map(|t| Start {
            t,
            point: trend.points.partition_point(|p| p.t < t),
            reset: None,
        });
    let seen = trend.resets.iter().map(|r| Start {
        t: r.t,
        point: r.point,
        reset: Some(r),
    });
    let starts: Vec<Start> = unseen.into_iter().chain(seen).collect();
    let mut out: Vec<Cycle> = starts
        .windows(2)
        .map(|pair| cycle(window, trend, &pair[0], Some(&pair[1])))
        .collect();
    if let Some(last) = starts.last().filter(|_| live.is_some()) {
        out.push(cycle(window, trend, last, None));
    }
    out
}

/// Did the window in progress begin before any reset on record? Once one has
/// moved the deadline, that reset is where the window began.
fn began_unseen(resets: &[Reset], start: DateTime<Utc>) -> bool {
    resets
        .iter()
        .all(|r| r.kind.within_a_window() && start < r.t)
}

/// The start of the window the first reset on record ended, when a reading of
/// it was kept.
fn first_window(trend: &Trend) -> Option<DateTime<Utc>> {
    let first = trend.resets.first()?;
    let began = first.window_began.filter(|t| *t < first.t)?;
    trend.points[..first.point]
        .iter()
        .any(|p| p.t >= began)
        .then_some(began)
}

fn cycle(window: &WindowId, trend: &Trend, start: &Start, next: Option<&Start>) -> Cycle {
    let points = start.point..next.map_or(trend.points.len(), |n| n.point);
    let readings = &trend.points[points.clone()];
    Cycle {
        window: window.clone(),
        start: start.t,
        end: next.map(|n| n.t),
        cause: next.and_then(|n| n.reset).map(|r| r.cause),
        ended: next.and_then(|n| n.reset).map(|r| r.kind),
        peak_used: peak(readings),
        used_at_end: readings.last().map(|p| p.used),
        samples: readings.len(),
        complete: next.is_some_and(|n| read_through(trend, start, &points, n.t)),
        began: start.reset.map(|r| r.kind),
        left_over: match (start.reset.map(|r| r.kind), readings.first()) {
            (Some(ResetKind::Partial | ResetKind::Unclear), Some(first)) => first.used,
            _ => 0.0,
        },
        points,
    }
}

pub(super) fn peak(readings: &[Point]) -> Option<f64> {
    readings.iter().map(|p| p.used).reduce(f64::max)
}

/// Was every reading of a cycle that ended at `end` there when it was due,
/// from its start to its end?
fn read_through(trend: &Trend, start: &Start, points: &Range<usize>, end: DateTime<Utc>) -> bool {
    if points.is_empty() {
        return false;
    }
    let in_time = |from: DateTime<Utc>, to: DateTime<Utc>, reading: usize| {
        to - from <= trend.next_due[reading]
    };
    let at = |i: usize| trend.points[i].t;
    let (first, last) = (points.start, points.end - 1);
    // A reset whose time is not known came anywhere since the reading before.
    let opening = match start.reset.filter(|r| !r.exact) {
        Some(r) => in_time(r.after, r.by, first.saturating_sub(1)),
        None => true,
    };
    opening
        && in_time(start.t, at(first), first)
        && (first..last).all(|i| in_time(at(i), at(i + 1), i))
        && in_time(at(last), end, last)
}
