//! Detect quota resets between known observations of the same window.

use chrono::{DateTime, Duration, Utc};
use serde::Serialize;
use std::collections::BTreeMap;

use super::samples::{Sample, SampleWindow, WindowId};
use crate::model::WindowKind;
use crate::store::Settings;

const JITTER: Duration = Duration::minutes(2);
const DROP: f64 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetKind {
    Scheduled,
    Early,
}

#[derive(Debug, Clone, Serialize)]
pub struct Reset {
    pub window: WindowId,
    /// The last observation before the reset and the first after it.
    pub after: DateTime<Utc>,
    pub by: DateTime<Utc>,
    pub expected_reset: Option<DateTime<Utc>>,
    /// Unknown when there was no reset time to compare with.
    pub kind: Option<ResetKind>,
    pub gap_secs: i64,
    /// An entirely missed cycle has no usage measurements.
    pub used_before: Option<f64>,
    pub peak_used: Option<f64>,
}

impl Reset {
    pub(crate) fn estimated_time(&self) -> DateTime<Utc> {
        self.expected_reset
            .filter(|t| self.kind == Some(ResetKind::Scheduled) && *t > self.after && *t <= self.by)
            .unwrap_or(self.by)
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Cycle {
    pub window: WindowId,
    pub start: DateTime<Utc>,
    pub end: DateTime<Utc>,
    pub peak_used: Option<f64>,
    pub used_at_end: Option<f64>,
    pub samples: usize,
    pub complete: bool,
}

#[derive(Clone, Copy)]
struct Observation<'a> {
    t: DateTime<Utc>,
    window: &'a SampleWindow,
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
        self.window
            .resets_at
            .is_none_or(|t| t > self.t && settled.is_none_or(|passed| (t - passed).abs() > JITTER))
    }
}

fn boundaries(
    a: Observation<'_>,
    b: Observation<'_>,
    settled: Option<DateTime<Utc>>,
) -> Vec<Option<DateTime<Utc>>> {
    let old = a.window.resets_at;
    let new = b.window.resets_at;
    let current = a.current(settled);
    let crossed = current && old.is_some_and(|t| t <= b.t);
    let moved = old.zip(new).is_some_and(|(old, new)| new - old > JITTER);
    let dropped = b.current(settled) && a.window.used_pct - b.window.used_pct >= DROP;
    let mut found = Vec::new();
    // An expired deadline belongs to a cycle already crossed. A replacement
    // anchor or a delayed drop cannot count that boundary again.
    if crossed || current && (moved || dropped) {
        found.push(old);
    }
    if let (Some(old), Some(new), Some(secs)) = (old, new, a.window.window_secs) {
        if old <= b.t && new > b.t && b.window.window_secs == Some(secs) {
            infer_scheduled(&mut found, a.t, b.t, old, new, secs);
        }
    }
    found
}

fn infer_scheduled(
    found: &mut Vec<Option<DateTime<Utc>>>,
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
            inferred.push(Some(t));
        }
    }
    found.extend(inferred.into_iter().rev());
}

pub fn detect(samples: &[Sample]) -> Vec<Reset> {
    summarize(samples, None).0
}

pub(crate) fn summarize(
    samples: &[Sample],
    settings: Option<&Settings>,
) -> (Vec<Reset>, Vec<Cycle>) {
    let mut resets = Vec::new();
    let mut cycles = Vec::new();
    for (window, observations) in series(samples) {
        let (events, periods) = analyse(&window, &observations, settings);
        resets.extend(events);
        cycles.extend(periods);
    }
    resets.sort_by(|a, b| (a.by, a.after, &a.window).cmp(&(b.by, b.after, &b.window)));
    (resets, cycles)
}

pub fn cycles(samples: &[Sample], window: &WindowId, settings: &Settings) -> Vec<Cycle> {
    series(samples)
        .get(&identity(window))
        .map_or_else(Vec::new, |observations| {
            analyse(&identity(window), observations, Some(settings)).1
        })
}

#[derive(Default)]
struct Measurements<'a> {
    peak: Option<f64>,
    count: usize,
    last: Option<Observation<'a>>,
    gap: bool,
}

impl<'a> Measurements<'a> {
    fn add(&mut self, observation: Observation<'a>) {
        let value = observation.window.used_pct;
        self.peak = Some(self.peak.map_or(value, |p| p.max(value)));
        self.count += 1;
        self.last = Some(observation);
    }
}

fn long_gap(
    settings: Option<&Settings>,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    weekly_reset: Option<DateTime<Utc>>,
) -> bool {
    settings.is_some_and(|s| end - start > super::sampler::interval(s, start, weekly_reset) * 2)
}

fn analyse(
    window: &WindowId,
    observations: &[Observation<'_>],
    settings: Option<&Settings>,
) -> (Vec<Reset>, Vec<Cycle>) {
    let mut resets: Vec<Reset> = Vec::new();
    let mut cycles = Vec::new();
    let Some(first) = observations.first().copied() else {
        return (resets, cycles);
    };
    let mut observed = Measurements::default();
    let mut settled = None;
    if first.current(settled) {
        observed.add(first);
    }
    for pair in observations.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        for expected in boundaries(a, b, settled) {
            let reset = Reset {
                window: window.clone(),
                after: a.t,
                by: b.t,
                expected_reset: expected,
                kind: expected.map(|t| {
                    if b.t - t >= -JITTER {
                        ResetKind::Scheduled
                    } else {
                        ResetKind::Early
                    }
                }),
                gap_secs: (b.t - a.t).num_seconds(),
                used_before: observed.last.map(|o| o.window.used_pct),
                peak_used: observed.peak,
            };
            let end = reset.estimated_time();
            if let (Some(settings), Some(start)) = (settings, resets.last()) {
                let closing_gap = observed
                    .last
                    .is_some_and(|last| long_gap(Some(settings), last.t, end, last.weekly_reset));
                cycles.push(Cycle {
                    window: window.clone(),
                    start: start.estimated_time(),
                    end,
                    peak_used: observed.peak,
                    used_at_end: reset.used_before,
                    samples: observed.count,
                    complete: observed.count > 0 && !observed.gap && !closing_gap,
                });
            }
            let known_boundary = expected.is_some_and(|t| t == end && t > a.t);
            observed = Measurements {
                gap: !known_boundary && long_gap(settings, a.t, b.t, a.weekly_reset),
                ..Measurements::default()
            };
            if reset.kind == Some(ResetKind::Scheduled) {
                settled = expected;
            }
            resets.push(reset);
        }
        // An expired deadline can carry the previous cycle's usage. It
        // locates the rollover but supplies no reading for the next cycle.
        if b.current(settled) {
            if let Some(last) = observed.last {
                observed.gap |= long_gap(settings, last.t, b.t, last.weekly_reset);
            } else if let Some(start) = resets.last() {
                observed.gap |= long_gap(settings, start.estimated_time(), b.t, b.weekly_reset);
            }
            observed.add(b);
        }
    }
    (resets, cycles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::samples::SampleSource;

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
        assert_eq!(reset.kind, Some(ResetKind::Scheduled));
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
    fn usage_early_reset_can_be_a_drop_or_a_shifted_deadline() {
        for next in [sample(300, 45.0, Some(900)), sample(300, 50.0, Some(1021))] {
            let found = detect(&[sample(0, 50.0, Some(900)), next]);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].kind, Some(ResetKind::Early));
        }
        let close = detect(&[sample(0, 50.0, Some(900)), sample(780, 0.0, Some(900))]);
        assert_eq!(close[0].kind, Some(ResetKind::Scheduled));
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
        let cycles = cycles(&samples, &samples[0].windows[0].id, &Settings::default());
        assert_eq!(cycles.len(), 1);
        assert_eq!((cycles[0].start, cycles[0].end), (time(100), time(18_100)));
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
    fn usage_stale_rollover_never_adds_a_second_reset_or_cycle() {
        for (stale_use, b_time, c_time, new_deadline) in
            [(0.0, 1500, 5100, 23000), (80.0, 1005, 1060, 19000)]
        {
            let samples = [
                sample(900, 80.0, Some(1000)),
                sample(b_time, stale_use, Some(1000)),
                sample(c_time, 0.0, Some(new_deadline)),
            ];
            let (resets, cycles) = summarize(&samples, Some(&Settings::default()));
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
        let (resets, cycles) = summarize(&samples, Some(&Settings::default()));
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
        let (_, cycles) = summarize(&samples, Some(&Settings::default()));
        assert_eq!(cycles.len(), 1);
        assert_eq!(
            (cycles[0].start, cycles[0].end),
            (time(14_400), time(18_000))
        );
        assert!(cycles[0].complete);
    }

    #[test]
    fn usage_a_second_reset_with_negative_jitter_fits_before_the_last_reading() {
        let samples = [
            sample(0, 50.0, Some(100)),
            sample(18_050, 3.0, Some(36_040)),
        ];
        let (resets, cycles) = summarize(&samples, Some(&Settings::default()));
        assert_eq!(resets.len(), 2);
        assert_eq!(resets[1].expected_reset, Some(time(18_040)));
        assert_eq!(resets[1].used_before, None);
        assert_eq!(cycles[0].end, time(18_040));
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
            sample(3_600, 0.0, Some(21_600)),
            sample(7_300, 0.0, Some(39_600)),
        ]);
        let window = &samples[0].windows[0].id;
        let found = cycles(&samples, window, &Settings::default());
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
        let found = detect(&[before, after]);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].window.kind, WindowKind::SessionScoped);
        assert_eq!(found[0].kind, Some(ResetKind::Early));
    }

    #[test]
    fn usage_windows_from_different_quota_groups_are_independent() {
        let first = sample(0, 55.0, None);
        let mut second = sample(60, 5.0, None);
        second.windows[0].id.quota_group = Some("Separate pool".into());
        assert!(detect(&[first.clone(), second]).is_empty());
        let found = detect(&[first, sample(60, 5.0, None)]);
        assert_eq!(found[0].kind, None);
    }
}
