//! Detect quota resets between known observations of the same window.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use std::collections::BTreeMap;

use super::samples::{Sample, SampleWindow, WindowId};
use crate::model::WindowKind;
use crate::store::Settings;

pub(crate) const JITTER: Duration = Duration::minutes(2);
/// The least a percent falls by within a window for it to be a reset. Use only
/// ever rises there, so any fall is either a reset or noise in the reading.
/// The vendors round to whole points, which moves a reading by one or two;
/// in a month of recorded readings no fall under an unmoved deadline was less
/// than 36 points. Five is clear of both.
const DROP: f64 = 5.0;
/// A restore that left this much or less gave everything back. The first
/// reading after it can come an hour later, with some points used again: it
/// was 2% after an hour in recorded readings, and heavy use takes five points
/// in a quarter of one.
const EMPTY: f64 = 10.0;
/// How far apart two readings may be for the second to show what a reset
/// between them left. Further apart, it can hold use from since.
const CLOSE: Duration = Duration::minutes(30);

/// How a reset came.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetKind {
    /// At the time the vendor gave. The JSON has always called it `scheduled`.
    #[serde(rename = "scheduled")]
    Planned,
    /// Before it, with a new window from there.
    Early,
    /// Within the window, down to nothing or close to it.
    Restored,
    /// Within the window, down by a part only, such as 80% to 40%.
    Partial,
    /// Within the window, and no reading soon enough after it to tell whether
    /// it gave back everything or a part.
    #[serde(rename = "reset")]
    Unclear,
}

impl ResetKind {
    pub fn word(self) -> &'static str {
        match self {
            ResetKind::Planned => "planned",
            ResetKind::Early => "early",
            ResetKind::Restored => "restored",
            ResetKind::Partial => "partial",
            ResetKind::Unclear => "reset",
        }
    }

    /// Does it leave the window, and its deadline, as they were?
    pub fn within_a_window(self) -> bool {
        matches!(
            self,
            ResetKind::Restored | ResetKind::Partial | ResetKind::Unclear
        )
    }
}

/// A reset as the readings show it: a fall in the percent.
#[derive(Debug, Clone, PartialEq)]
pub struct Event {
    pub t: DateTime<Utc>,
    pub kind: ResetKind,
    pub before: f64,
    pub after: f64,
    /// How long nothing was read around it.
    pub unread: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Point {
    pub t: DateTime<Utc>,
    pub used: f64,
}

/// What the readings of one window tell.
#[derive(Default)]
pub(crate) struct Trend {
    pub points: Vec<Point>,
    /// How long after each point the next may come before it counts as late.
    pub next_due: Vec<Duration>,
    pub gaps: Vec<(DateTime<Utc>, DateTime<Utc>)>,
    /// The resets a reading shows.
    pub events: Vec<Event>,
    /// Every reset, also one with no reading to show it, oldest first.
    pub resets: Vec<Reset>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reset {
    pub window: WindowId,
    /// The last observation before the reset and the first after it.
    pub after: DateTime<Utc>,
    pub by: DateTime<Utc>,
    /// The deadline that stood before it.
    pub expected_reset: Option<DateTime<Utc>>,
    pub kind: ResetKind,
    pub gap_secs: i64,
    /// What the cycle it ended had used. An entirely missed cycle has no
    /// usage measurements.
    pub used_before: Option<f64>,
    pub peak_used: Option<f64>,
    /// When it was, as near as the readings tell.
    #[serde(skip)]
    pub(crate) t: DateTime<Utc>,
    /// Is that its time, or only the first reading after it?
    #[serde(skip)]
    pub(crate) exact: bool,
    /// The first reading after it, in the trend's points.
    #[serde(skip)]
    pub(crate) point: usize,
}

#[derive(Clone, Copy)]
struct Observation<'a> {
    t: DateTime<Utc>,
    window: &'a SampleWindow,
    /// Its deadline, or the one that still stood when it gave none.
    resets_at: Option<DateTime<Utc>>,
    weekly_reset: Option<DateTime<Utc>>,
}

/// The quota pool a window belongs to, the same while Antigravity moves its
/// headline between groups.
pub(crate) fn identity(id: &WindowId) -> WindowId {
    let mut id = id.clone();
    // Antigravity promotes the fullest group to the headline kind. The
    // underlying quota pool keeps the same label and length as it moves.
    if id.quota_group.is_some() {
        id.kind = match id.kind {
            WindowKind::Weekly => WindowKind::WeeklyScoped,
            WindowKind::Session => WindowKind::SessionScoped,
            kind => kind,
        };
    }
    id
}

fn series(samples: &[Sample]) -> BTreeMap<WindowId, Vec<Observation<'_>>> {
    let mut by_window = BTreeMap::<_, Vec<_>>::new();
    for sample in samples {
        let weekly_reset = sample.weekly_reset();
        for window in &sample.windows {
            by_window
                .entry(identity(&window.id))
                .or_default()
                .push(Observation {
                    t: sample.t,
                    window,
                    resets_at: window.resets_at,
                    weekly_reset,
                });
        }
    }
    for observations in by_window.values_mut() {
        observations.sort_by_key(|o| o.t);
        observations.dedup_by_key(|o| o.t);
    }
    by_window
}

impl Observation<'_> {
    fn current(self, settled: Option<DateTime<Utc>>) -> bool {
        self.resets_at
            .is_none_or(|t| t > self.t && settled.is_none_or(|passed| (t - passed).abs() > JITTER))
    }

    /// This reading, with the deadline of the one before it when it gives none
    /// and that one is still to come. Antigravity gives none for a limit with
    /// nothing used, also after a restore, and the deadline would be forgotten.
    fn after(mut self, before: Self, settled: Option<DateTime<Utc>>) -> Self {
        if self.resets_at.is_none() && before.current(settled) {
            self.resets_at = before.resets_at.filter(|deadline| *deadline > self.t);
        }
        self
    }
}

fn boundaries(
    a: Observation<'_>,
    b: Observation<'_>,
    settled: Option<DateTime<Utc>>,
) -> Vec<DateTime<Utc>> {
    let (old, new) = (a.resets_at, b.resets_at);
    let current = a.current(settled);
    let mut found = Vec::new();
    if let Some(old) = old.filter(|_| current) {
        // A crossed deadline still bounds a cycle even when the sampler did
        // not observe the drop. An expired reading cannot close it twice.
        if old <= b.t || shifted_anchor(a, b).is_some() {
            found.push(old);
        }
    }
    if let (Some(old), Some(new), Some(secs)) = (old, new, a.window.window_secs) {
        if old <= b.t && new > b.t && b.window.window_secs == Some(secs) {
            infer_scheduled(&mut found, a.t, b.t, old, new, secs);
        }
    }
    found
}

/// A changed deadline and a drop corroborate a rollover near the two readings.
fn shifted_anchor(a: Observation<'_>, b: Observation<'_>) -> Option<DateTime<Utc>> {
    let (old, new) = (a.resets_at?, b.resets_at?);
    if old <= b.t || new - old <= JITTER || b.window.used_pct >= a.window.used_pct {
        return None;
    }
    let secs = b.window.window_secs.or(a.window.window_secs).or({
        // Legacy records did not save a duration. The standard period
        // can corroborate an anchor when it fits the observation bracket.
        match a.window.id.kind {
            WindowKind::Weekly | WindowKind::WeeklyScoped => Some(7 * 86_400),
            WindowKind::Daily => Some(86_400),
            WindowKind::Session | WindowKind::SessionScoped => Some(18_000),
            _ => None,
        }
    })?;
    let len = Duration::try_seconds(secs)?;
    let anchor = new.checked_sub_signed(len)?;
    if new <= b.t || len <= JITTER || anchor - a.t < -JITTER || anchor - b.t > JITTER {
        return None;
    }
    Some(anchor)
}

/// Is a percent this much lower than one before it in the same window a
/// reset, and not noise?
pub(crate) fn fell(before: f64, after: f64) -> bool {
    before - after >= DROP
}

/// Was usage given back between two readings of one window? Its deadline has
/// not come, and most often has not moved either.
fn given_back(a: Observation<'_>, b: Observation<'_>, settled: Option<DateTime<Utc>>) -> bool {
    a.current(settled)
        && b.current(settled)
        && fell(a.window.used_pct, b.window.used_pct)
        && a.resets_at.is_some_and(|deadline| deadline > b.t)
}

/// All of it or a part, by the first reading after, `unread` after the one
/// before. Use only rises, so a low one was no higher at the reset, however
/// late it came. A late one that is higher can be a part that was left, or all
/// of it given back and used again.
fn restore_kind(before: f64, after: f64, unread: Duration) -> ResetKind {
    if after <= EMPTY && after < before / 2.0 {
        ResetKind::Restored
    } else if unread <= CLOSE {
        ResetKind::Partial
    } else {
        ResetKind::Unclear
    }
}

fn infer_scheduled(
    found: &mut Vec<DateTime<Utc>>,
    after: DateTime<Utc>,
    by: DateTime<Utc>,
    old: DateTime<Utc>,
    new: DateTime<Utc>,
    secs: i64,
) {
    if secs <= JITTER.num_seconds() * 2 {
        return;
    }
    let delta = (new - old).num_seconds();
    let periods = (delta + secs / 2) / secs;
    if periods < 2 || (delta - periods * secs).abs() > JITTER.num_seconds() {
        return;
    }
    // Count backwards from the observed new deadline so a small advance
    // that lands inside the bracket is visible. Only include complete steps.
    let mut inferred = Vec::new();
    for index in 1..periods {
        let t = new - Duration::seconds(index * secs);
        if t <= after {
            break;
        }
        if t <= by {
            inferred.push(t);
        }
    }
    found.extend(inferred.into_iter().rev());
}

/// The trend of every window in the samples.
pub(crate) fn trends(samples: &[Sample], settings: &Settings) -> Vec<(WindowId, Trend)> {
    series(samples)
        .into_iter()
        .map(|(window, observations)| {
            let trend = analyse(&window, &observations, settings);
            (window, trend)
        })
        .collect()
}

pub(crate) fn trend(samples: &[Sample], window: &WindowId, settings: &Settings) -> Trend {
    let window = identity(window);
    series(samples)
        .get(&window)
        .map_or_else(Trend::default, |observations| {
            analyse(&window, observations, settings)
        })
}

/// The readings without the late ones of another source, which still carry a
/// deadline that was given up. One is late only when what follows goes back to
/// the deadline before it: a vendor can also go back to the old deadline after
/// an odd reading or two, and then it is the old one that stands.
fn in_step<'a>(observations: &[Observation<'a>]) -> Vec<Observation<'a>> {
    let same = |a: DateTime<Utc>, b: DateTime<Utc>| (a - b).abs() <= JITTER;
    let mut out: Vec<Observation> = Vec::with_capacity(observations.len());
    for (i, o) in observations.iter().enumerate() {
        let late = out
            .last()
            .and_then(|before| before.resets_at)
            .zip(o.resets_at)
            .is_some_and(|(stands, old)| {
                let next = || {
                    observations[i + 1..]
                        .iter()
                        .find(|n| n.resets_at.is_none_or(|t| !same(t, old)))
                        .and_then(|n| n.resets_at)
                };
                stands - old > JITTER && next().is_some_and(|t| same(t, stands))
            });
        if !late {
            out.push(*o);
        }
    }
    out
}

fn analyse(window: &WindowId, observations: &[Observation<'_>], settings: &Settings) -> Trend {
    let observations = in_step(observations);
    let mut trend = Trend::default();
    let Some(first) = observations.first().copied() else {
        return trend;
    };
    let mut settled = None;
    let mut pending_drop = None;
    if first.current(settled) {
        trend.point(first, settings);
    }
    let mut a = first;
    for &next in &observations[1..] {
        let b = next.after(a, settled);
        let cutoffs = boundaries(a, b, settled);
        if cutoffs.is_empty() && given_back(a, b, settled) {
            let (before, after) = (a.window.used_pct, b.window.used_pct);
            let kind = restore_kind(before, after, b.t - a.t);
            // It came somewhere between the two readings.
            trend.reset(window, (a, b), a.resets_at, kind, (b.t, false));
            trend.events.push(Event {
                t: b.t,
                kind,
                before,
                after,
                unread: b.t - a.t,
            });
        }
        for &expected in &cutoffs {
            let shifted = (expected > b.t).then(|| shifted_anchor(a, b)).flatten();
            let kind = if shifted.is_some_and(|anchor| (expected - anchor).abs() > JITTER) {
                ResetKind::Early
            } else {
                ResetKind::Planned
            };
            let (t, exact) = match shifted {
                Some(anchor) => (anchor.clamp(a.t + Duration::nanoseconds(1), b.t), true),
                None if expected > a.t && expected <= b.t => (expected, true),
                None => (b.t, false),
            };
            trend.reset(window, (a, b), Some(expected), kind, (t, exact));
            if kind == ResetKind::Planned {
                settled = Some(expected);
            }
            pending_drop = trend
                .resets
                .last()
                .and_then(|r| r.used_before)
                .filter(|_| cutoffs.len() == 1)
                .map(|before| (t, before, kind, b.t - a.t));
        }
        // An expired deadline can carry the previous cycle's usage. It
        // locates the rollover but supplies no reading for the next cycle.
        if b.current(settled) {
            if let Some((t, before, kind, unread)) = pending_drop
                .take()
                .filter(|(_, before, ..)| *before > b.window.used_pct)
            {
                trend.events.push(Event {
                    t,
                    kind,
                    before,
                    after: b.window.used_pct,
                    unread,
                });
            }
            trend.point(b, settings);
        }
        a = b;
    }
    trend
}

impl Trend {
    /// A reset between two readings, at `t`, before the next point.
    fn reset(
        &mut self,
        window: &WindowId,
        (a, b): (Observation<'_>, Observation<'_>),
        expected: Option<DateTime<Utc>>,
        kind: ResetKind,
        (t, exact): (DateTime<Utc>, bool),
    ) {
        let ended = &self.points[self.resets.last().map_or(0, |r| r.point)..];
        self.resets.push(Reset {
            window: window.clone(),
            after: a.t,
            by: b.t,
            expected_reset: expected,
            kind,
            gap_secs: (b.t - a.t).num_seconds(),
            used_before: ended.last().map(|p| p.used),
            peak_used: super::cycles::peak(ended),
            t,
            exact,
            point: self.points.len(),
        });
    }

    fn point(&mut self, reading: Observation<'_>, settings: &Settings) {
        if let Some((last, due)) = self.points.last().zip(self.next_due.last()) {
            if reading.t - last.t > Duration::hours(3).max(*due) {
                self.gaps.push((last.t, reading.t));
            }
        }
        let interval = super::sampler::interval(settings, reading.t, reading.weekly_reset);
        self.next_due.push(interval * 2);
        self.points.push(Point {
            t: reading.t,
            used: reading.window.used_pct,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::cycles::{self, Cycle};
    use crate::usage::samples::SampleSource;

    fn detect(samples: &[Sample]) -> Vec<Reset> {
        summarize(samples).0
    }

    /// The resets and the closed cycles of every window.
    fn summarize(samples: &[Sample]) -> (Vec<Reset>, Vec<Cycle>) {
        let (mut resets, mut closed) = (Vec::new(), Vec::new());
        for (window, trend) in trends(samples, &Settings::default()) {
            closed.extend(cycles::cycles(&window, &trend, None));
            resets.extend(trend.resets);
        }
        (resets, closed)
    }

    fn time(seconds: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000 + seconds, 0).unwrap()
    }

    fn sample(at: i64, pct: f64, due: Option<i64>) -> Sample {
        Sample {
            t: time(at),
            source: SampleSource::Background,
            also_observed_by: Vec::new(),
            preferred_quota_group: None,
            windows: vec![SampleWindow {
                id: WindowId {
                    kind: WindowKind::Session,
                    label: "5h".into(),
                    quota_group: None,
                },
                used_pct: pct,
                resets_at: due.map(time),
                window_secs: Some(18_000),
            }],
            credits: None,
        }
    }

    #[test]
    fn usage_scheduled_reset_keeps_observation_bounds_and_peak() {
        let samples = [
            sample(200, 57.0, Some(600)),
            sample(590, 53.0, Some(600)),
            sample(690, 11.0, Some(18_600)),
        ];
        let resets = detect(&samples);
        assert_eq!(resets.len(), 1);
        let reset = &resets[0];
        assert_eq!(reset.kind, ResetKind::Planned);
        assert_eq!(
            (reset.after, reset.by, reset.gap_secs),
            (time(590), time(690), 100)
        );
        assert_eq!(
            (reset.used_before, reset.peak_used),
            (Some(53.0), Some(57.0))
        );
        assert_eq!(reset.expected_reset, Some(time(600)));
    }

    #[test]
    fn sliding_deadlines_at_zero_are_not_early_resets() {
        let observations = [
            sample(0, 0.0, Some(18_000)),
            sample(600, 0.0, Some(18_600)),
            sample(1200, 7.0, Some(19_200)),
            sample(1800, 8.0, Some(19_200)),
            sample(2000, 0.0, Some(20_000)),
        ];
        let resets = detect(&observations);
        assert_eq!(resets.len(), 1);
        assert_eq!(resets[0].used_before, Some(8.0));
        assert_eq!(resets[0].kind, ResetKind::Early);
    }

    #[test]
    fn an_early_reset_requires_a_drop_and_a_fresh_deadline() {
        let first = sample(0, 50.0, Some(900));
        let found = detect(&[first.clone(), sample(300, 45.0, Some(18_280))]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, ResetKind::Early);
        assert_eq!(found[0].t, time(280));
        for next in [
            sample(300, 45.0, Some(900)),
            sample(300, 50.0, Some(18_300)),
            sample(300, 45.0, Some(9_000)),
        ] {
            let found = detect(&[first.clone(), next]);
            assert!(found.iter().all(|r| r.kind == ResetKind::Partial));
        }
        let near_deadline = [first, sample(780, 0.0, Some(900))];
        let timeline = trend(
            &near_deadline,
            &near_deadline[0].windows[0].id,
            &Settings::default(),
        );
        assert_eq!(timeline.resets.len(), 1);
        assert_eq!(timeline.events[0].kind, ResetKind::Restored);
    }

    #[test]
    fn usage_two_resets_fit_in_a_gap_with_matching_deadlines() {
        let samples = [
            sample(0, 39.0, Some(100)),
            sample(19_000, 4.0, Some(36_100)),
        ];
        let found = detect(&samples);
        assert_eq!(found.len(), 2);
        assert_eq!(found[1].expected_reset, Some(time(18_100)));
        assert_eq!((found[1].used_before, found[1].peak_used), (None, None));
        let (_, cycles) = summarize(&samples);
        assert_eq!(cycles.len(), 1);
        assert_eq!(
            (cycles[0].start, cycles[0].end),
            (time(100), Some(time(18_100)))
        );
        assert_eq!(cycles[0].samples, 0);
        assert!(!cycles[0].complete);
        let shifted = detect(&[samples[0].clone(), sample(19_000, 4.0, Some(36_300))]);
        assert_eq!(shifted.len(), 1);
    }

    #[test]
    fn usage_idle_rollover_does_not_repeat_a_stale_deadline() {
        let found = detect(&[
            sample(0, 0.0, Some(60)),
            sample(60, 0.0, Some(60)),
            sample(120, 0.0, Some(60)),
        ]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].used_before, Some(0.0));
    }

    #[test]
    fn a_later_fresh_reading_confirms_a_drop_at_the_planned_deadline() {
        let samples = [
            sample(900, 80.0, Some(1000)),
            sample(1010, 80.0, Some(1000)),
            sample(1100, 2.0, Some(19_000)),
        ];
        let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
        assert_eq!(
            trend.points.iter().map(|p| p.t).collect::<Vec<_>>(),
            [time(900), time(1100)]
        );
        assert_eq!(
            trend.events,
            [Event {
                t: time(1000),
                kind: ResetKind::Planned,
                before: 80.0,
                after: 2.0,
                unread: Duration::seconds(110),
            }]
        );
    }

    #[test]
    fn a_rollover_just_before_the_previous_deadline_is_planned_within_jitter() {
        let samples = [
            sample(900, 80.0, Some(1030)),
            sample(1010, 2.0, Some(19_000)),
            sample(1020, 3.0, Some(19_000)),
        ];
        let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
        assert_eq!(trend.resets.len(), 1);
        let reset = &trend.resets[0];
        assert_eq!(reset.kind, ResetKind::Planned);
        assert_eq!(reset.expected_reset, Some(time(1030)));
        assert_eq!(reset.t, time(1000));
        assert_eq!(trend.events[0].kind, ResetKind::Planned);
        assert_eq!((reset.exact, reset.point), (true, 1));
    }

    #[test]
    fn a_fall_within_a_window_is_a_restore_or_a_partial_reset() {
        let due = Some(9_000);
        let late_fall = |before, after, moved, unread| {
            let samples = [sample(0, before, due), sample(unread, after, moved)];
            let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
            assert!(trend.resets.len() <= 1);
            let kinds: Vec<_> = trend.events.iter().map(|e| e.kind).collect();
            assert_eq!(
                kinds,
                trend.resets.iter().map(|c| c.kind).collect::<Vec<_>>()
            );
            assert!(trend
                .events
                .iter()
                .all(|e| e.unread == Duration::seconds(unread)));
            kinds
        };
        let fall = |before, after, moved| late_fall(before, after, moved, 300);
        assert_eq!(fall(80.0, 0.0, due), [ResetKind::Restored]);
        // Used again by the time of the first reading after.
        assert_eq!(fall(80.0, 9.0, due), [ResetKind::Restored]);
        assert_eq!(fall(80.0, 40.0, due), [ResetKind::Partial]);
        assert_eq!(fall(15.0, 10.0, due), [ResetKind::Partial]);
        // Noise: less than five points.
        assert_eq!(fall(80.0, 75.1, due), []);
        // A deadline that moved to no window from here, as a new plan's may.
        assert_eq!(fall(80.0, 40.0, Some(12_000)), [ResetKind::Partial]);
        // Read half an hour after the reading before, 40% is what was left. Any
        // later, and it may be used again since.
        assert_eq!(late_fall(80.0, 40.0, due, 1_800), [ResetKind::Partial]);
        assert_eq!(late_fall(80.0, 40.0, due, 1_801), [ResetKind::Unclear]);
        assert_eq!(late_fall(15.0, 10.0, due, 1_801), [ResetKind::Unclear]);
        // However late, a low one was no higher at the reset.
        assert_eq!(late_fall(80.0, 10.0, due, 8_000), [ResetKind::Restored]);
        assert_eq!(late_fall(80.0, 10.1, due, 8_000), [ResetKind::Unclear]);
        // Noise stays noise.
        assert_eq!(late_fall(80.0, 75.1, due, 8_000), []);
    }

    #[test]
    fn a_stale_reading_after_an_early_reset_is_not_another_reset() {
        // Another source still carries the deadline that was given up.
        let week = 604_800;
        let (old, new) = (Some(168 * 3_600), Some(100 * 3_600 + week));
        let mut samples = [
            sample(99 * 3_600, 50.0, old),
            sample(100 * 3_600, 0.0, new),
            sample(101 * 3_600, 50.0, old),
            sample(102 * 3_600, 1.0, new),
        ];
        for s in &mut samples {
            s.windows[0].window_secs = Some(week);
        }
        let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
        let kinds: Vec<_> = trend.resets.iter().map(|r| r.kind).collect();
        assert_eq!(kinds, [ResetKind::Early]);
        let used: Vec<_> = trend.points.iter().map(|p| p.used).collect();
        assert_eq!(used, [50.0, 0.0, 1.0]);
    }

    #[test]
    fn a_deadline_the_vendor_goes_back_to_stands() {
        // Antigravity, 1 December 2026: two readings of a fresh week, then the
        // week it was for two more days, up to the early reset that ended it.
        let week = 604_800;
        let (old, hour) = (Some(160 * 3_600), 3_600);
        let mut samples = [
            sample(0, 5.0, old),
            sample(600, 0.0, Some(600 + week)),
            sample(720, 0.0, Some(720 + week)),
            sample(1_320, 6.0, old),
            sample(24 * hour, 24.0, old),
            sample(33 * hour, 37.0, old),
            sample(46 * hour, 0.0, Some(46 * hour + week)),
        ];
        for s in &mut samples {
            s.windows[0].window_secs = Some(week);
        }
        let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
        assert_eq!(trend.points.len(), samples.len());
        let last = trend.resets.last().unwrap();
        assert_eq!((last.kind, last.t), (ResetKind::Early, time(46 * hour)));
        assert_eq!(last.used_before, Some(37.0));
    }

    #[test]
    fn a_deadline_stands_through_readings_that_give_none() {
        let samples = [
            sample(0, 80.0, Some(9_000)),
            sample(300, 0.0, None),
            sample(600, 0.0, None),
            sample(9_300, 0.0, None),
            sample(9_600, 5.0, Some(27_000)),
        ];
        let trend = trend(&samples, &samples[0].windows[0].id, &Settings::default());
        let found: Vec<_> = trend.resets.iter().map(|r| (r.kind, r.t)).collect();
        assert_eq!(
            found,
            [
                (ResetKind::Restored, time(300)),
                (ResetKind::Planned, time(9_000)),
            ]
        );
    }

    #[test]
    fn trend_deduplicates_readings_and_uses_the_larger_gap_threshold() {
        let samples = [
            sample(0, 10.0, Some(70_000)),
            sample(0, 10.0, Some(70_000)),
            sample(10_800, 20.0, Some(70_000)),
            sample(25_200, 30.0, Some(70_000)),
            sample(57_600, 40.0, Some(70_000)),
        ];
        let id = &samples[0].windows[0].id;
        let normal = trend(&samples, id, &Settings::default());
        assert_eq!(normal.points.len(), 4);
        assert_eq!(
            normal.gaps,
            [(time(10_800), time(25_200)), (time(25_200), time(57_600))]
        );
        let slow = Settings {
            usage_sample_minutes: 240,
            ..Settings::default()
        };
        assert_eq!(
            trend(&samples, id, &slow).gaps,
            [(time(25_200), time(57_600))]
        );
    }

    #[test]
    fn usage_stale_rollover_never_adds_a_second_reset_or_cycle() {
        for (stale_use, b_time, c_time, new_deadline) in
            [(0.0, 1500, 5100, 23000), (80.0, 1005, 1060, 19000)]
        {
            let samples = [
                sample(900, 80.0, Some(1000)),
                sample(b_time, stale_use, Some(1000)),
                sample(c_time, 0.0, Some(new_deadline)),
            ];
            let (resets, cycles) = summarize(&samples);
            assert_eq!(resets.len(), 1);
            assert_eq!(resets[0].used_before, Some(80.0));
            assert!(cycles.is_empty());
        }
    }

    #[test]
    fn usage_stale_deadline_with_jitter_does_not_count_as_another_rollover() {
        let samples = [
            sample(900, 80.0, Some(1000)),
            sample(1005, 80.0, Some(1010)),
            sample(1120, 6.0, Some(19_000)),
            sample(19_010, 1.0, Some(37_000)),
        ];
        let (resets, cycles) = summarize(&samples);
        assert_eq!(resets.len(), 2);
        assert_eq!(resets[1].used_before, Some(6.0));
        assert_eq!(cycles.len(), 1);
        assert_eq!(cycles[0].peak_used, Some(6.0));
    }

    #[test]
    fn usage_a_long_gap_before_a_scheduled_reset_does_not_poison_the_next_cycle() {
        let samples = [
            sample(0, 45.0, Some(14_400)),
            sample(14_520, 2.0, Some(18_000)),
            sample(16_200, 5.0, Some(18_000)),
            sample(18_120, 1.0, Some(36_000)),
        ];
        let (_, cycles) = summarize(&samples);
        assert_eq!(cycles.len(), 1);
        assert_eq!(
            (cycles[0].start, cycles[0].end),
            (time(14_400), Some(time(18_000)))
        );
        assert!(cycles[0].complete);
    }

    #[test]
    fn usage_a_second_reset_with_negative_jitter_fits_before_the_last_reading() {
        let samples = [
            sample(0, 50.0, Some(100)),
            sample(18_050, 3.0, Some(36_040)),
        ];
        let (resets, cycles) = summarize(&samples);
        assert_eq!(resets.len(), 2);
        assert_eq!(resets[1].expected_reset, Some(time(18_040)));
        assert_eq!(resets[1].used_before, None);
        assert_eq!(cycles[0].end, Some(time(18_040)));
        assert!(!cycles[0].complete);
    }

    #[test]
    fn usage_small_drops_and_second_level_jitter_are_not_resets() {
        assert!(detect(&[
            sample(0, 40.0, Some(900)),
            sample(100, 36.0, Some(925)),
            sample(200, 35.0, Some(805)),
        ])
        .is_empty());
        assert!(detect(&[sample(0, 40.0, Some(900)), sample(300, 40.0, Some(1020))]).is_empty());
    }

    #[test]
    fn usage_cycles_count_samples_and_mark_large_gaps() {
        let mut samples = vec![sample(0, 55.0, Some(60))];
        samples.extend([
            sample(120, 5.0, Some(3_600)),
            sample(180, 13.0, Some(3_600)),
            sample(720, 12.0, Some(3_600)),
            sample(3_600, 1.0, Some(21_600)),
            sample(7_300, 0.0, Some(25_300)),
        ]);
        let (_, found) = summarize(&samples);
        assert_eq!(found.len(), 2);
        assert!(found[0].complete);
        assert_eq!(
            (found[0].samples, found[0].peak_used, found[0].used_at_end),
            (3, Some(13.0), Some(12.0))
        );
        assert!(!found[1].complete);
    }

    #[test]
    fn usage_named_group_tracks_a_window_after_headline_promotion() {
        let mut before = sample(0, 49.0, Some(900));
        before.windows[0].id.quota_group = Some("Gemini".into());
        before.windows[0].id.label = "Gemini".into();
        let mut after = before.clone();
        after.t = time(120);
        after.windows[0].id.kind = WindowKind::SessionScoped;
        after.windows[0].used_pct = 0.0;
        after.windows[0].resets_at = Some(time(18_120));
        let found = detect(&[before, after]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].window.kind, WindowKind::SessionScoped);
        assert_eq!(found[0].kind, ResetKind::Early);
    }

    #[test]
    fn usage_windows_from_different_quota_groups_are_independent() {
        let first = sample(0, 55.0, None);
        let mut second = sample(60, 5.0, None);
        second.windows[0].id.quota_group = Some("Separate pool".into());
        assert!(detect(&[first.clone(), second]).is_empty());
        let same = [first, sample(60, 5.0, None)];
        let timeline = trend(&same, &same[0].windows[0].id, &Settings::default());
        assert!(timeline.resets.is_empty());
        assert!(timeline.events.is_empty());
        assert_eq!(timeline.points.len(), 2);
    }
}
