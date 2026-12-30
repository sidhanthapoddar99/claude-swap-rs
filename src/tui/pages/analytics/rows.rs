//! The rows of the cycle table: an account's cycles, with what their readings
//! say and what this computer used in them.

use chrono::{DateTime, Duration, Utc};

use super::data::{cycle_sum, CycleRow, ModelShare, Point, Sum, Usage};
use crate::usage::cycles::Cycle;
use crate::usage::ledger::CycleTotals;

/// Have the ledger add up this computer's requests in each cycle.
pub fn track(totals: &mut CycleTotals, account: &str, cycles: &[Cycle]) {
    for c in cycles {
        totals.track(account, c.start, c.end);
    }
}

/// The table's rows, newest first. Without `usage` they have no tokens.
pub fn rows(
    cycles: &[Cycle],
    points: &[Point],
    account: &str,
    usage: Option<&Usage>,
    now: DateTime<Utc>,
) -> Vec<CycleRow> {
    cycles
        .iter()
        .rev()
        .map(|c| CycleRow {
            tokens: usage.and_then(|u| cycle_sum(u, account, c.start, c.end)),
            models: usage.map_or_else(Vec::new, |u| models(u, account, c)),
            ..row(c, &points[c.points.clone()], now)
        })
        .collect()
}

/// What the readings say of a cycle.
fn row(cycle: &Cycle, readings: &[Point], now: DateTime<Utc>) -> CycleRow {
    let mut previous = cycle.start;
    let mut longest_gap = Duration::zero();
    let mut gained = 0.0;
    let mut used = cycle.left_over;
    for point in readings {
        longest_gap = longest_gap.max(point.t - previous);
        previous = point.t;
        gained += (point.used - used).max(0.0);
        used = point.used;
    }
    longest_gap = longest_gap.max(cycle.end.unwrap_or(now) - previous);
    CycleRow {
        start: cycle.start,
        end: cycle.end,
        cause: cycle.cause,
        #[cfg(test)]
        end_kind: cycle.ended,
        used_at_end: cycle.used_at_end,
        peak: cycle.peak_used,
        left_over: cycle.left_over,
        gained,
        readings: cycle.samples,
        longest_gap,
        tokens: None,
        models: Vec::new(),
    }
}

/// The models this computer used in a cycle, the most tokens first.
fn models(usage: &Usage, account: &str, cycle: &Cycle) -> Vec<ModelShare> {
    usage
        .cycles
        .models(account, cycle.start, cycle.end)
        .unwrap_or_default()
        .into_iter()
        .map(|(model, totals)| ModelShare {
            model: model.to_owned(),
            tokens: totals.total_tokens,
            value: Sum::of(&totals),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;
    use crate::store::Settings;
    use crate::usage::cycles::cycles;
    use crate::usage::resets::{self, ResetKind};
    use crate::usage::samples::{Sample, SampleSource, SampleWindow, WindowId};
    use ResetKind::{Early, Partial, Planned, Restored, Unclear};

    const WEEK: i64 = 168;

    /// A time by its hours after Friday noon, when the week resets.
    fn at(hour: i64) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-04T12:00:00Z")
            .unwrap()
            .to_utc()
            + Duration::hours(hour)
    }

    fn week() -> WindowId {
        WindowId {
            kind: WindowKind::Weekly,
            label: "week".into(),
            quota_group: None,
        }
    }

    /// Readings as (hour, percent, the hour of the deadline it came with). One
    /// of the week that ends at hour 0 has no length, so where that week began is
    /// not known: it is there to show the reset at 0 and is no cycle.
    fn samples(readings: &[(i64, f64, i64)]) -> Vec<Sample> {
        readings
            .iter()
            .map(|&(hour, used_pct, due)| Sample {
                t: at(hour),
                source: SampleSource::Background,
                spare_count: None,
                spare_expiries: vec![],
                spare_no_expiry: 0,
                also_observed_by: Vec::new(),
                preferred_quota_group: None,
                windows: vec![SampleWindow {
                    id: week(),
                    used_pct,
                    resets_at: Some(at(due)),
                    window_secs: (due > 0).then_some(WEEK * 3600),
                }],
                credits: None,
            })
            .collect()
    }

    /// The rows of the readings, newest first. `live` is the hour the window
    /// in progress began.
    fn rows_of(readings: &[(i64, f64, i64)], live: Option<i64>, now: i64) -> Vec<CycleRow> {
        rows_from(&samples(readings), live, now)
    }

    fn rows_from(samples: &[Sample], live: Option<i64>, now: i64) -> Vec<CycleRow> {
        let trend = resets::trend(samples, &week(), &Settings::default());
        let cycles = cycles(&week(), &trend, live.map(at));
        rows(&cycles, &trend.points, "claude-1", None, at(now))
    }

    type Brief = (i64, Option<i64>, Option<ResetKind>);

    /// Each row's start and end, in hours, and how it ended.
    fn brief(rows: &[CycleRow]) -> Vec<Brief> {
        let hour = |t: DateTime<Utc>| (t - at(0)).num_hours();
        rows.iter()
            .map(|r| (hour(r.start), r.end.map(hour), r.end_kind))
            .collect()
    }

    #[test]
    fn a_restore_on_monday_makes_two_cycles_of_the_week() {
        // The week resets on Friday. On Monday the vendor gives the use back,
        // and the Friday after is still when it resets.
        let (monday, friday) = (72, WEEK);
        let readings = [
            (-1, 90.0, 0),
            (1, 2.0, friday),
            (71, 85.0, friday),
            (monday, 0.0, friday),
            (73, 4.0, friday),
            (167, 60.0, friday),
            (169, 1.0, 2 * WEEK),
        ];
        let rows = rows_of(&readings, Some(friday), 170);
        assert_eq!(
            brief(&rows),
            [
                (friday, None, None),
                (monday, Some(friday), Some(Planned)),
                (0, Some(monday), Some(Restored)),
            ]
        );
        // Each has its own readings, and gains from nothing.
        let numbers = |r: &CycleRow| (r.used_at_end, r.peak, r.gained, r.readings);
        assert_eq!(numbers(&rows[0]), (Some(1.0), Some(1.0), 1.0, 1));
        assert_eq!(numbers(&rows[1]), (Some(60.0), Some(60.0), 60.0, 3));
        assert_eq!(numbers(&rows[2]), (Some(85.0), Some(85.0), 85.0, 2));
    }

    #[test]
    fn a_partial_reset_ends_the_cycle_and_the_next_gains_from_what_was_left() {
        let readings = [
            (-1, 90.0, 0),
            (1, 2.0, WEEK),
            (49, 80.0, WEEK),
            (50, 40.0, WEEK),
            (60, 55.0, WEEK),
        ];
        // Read an hour apart, what it left is not known. Half an hour apart it
        // is. Both gain from the first reading after it.
        let late = samples(&readings);
        let mut soon = late.clone();
        soon[2].t = at(50) - Duration::minutes(30);
        for (samples, kind) in [(late, Unclear), (soon, Partial)] {
            let rows = rows_from(&samples, Some(0), 61);
            assert_eq!(brief(&rows), [(50, None, None), (0, Some(50), Some(kind))]);
            assert_eq!((rows[0].used_at_end, rows[0].gained), (Some(55.0), 15.0));
            assert_eq!((rows[1].used_at_end, rows[1].gained), (Some(80.0), 80.0));
        }
        // Falls of a point or two are the vendor's rounding.
        let noise = [(-1, 90.0, 0), (1, 40.0, WEEK), (2, 38.0, WEEK)];
        assert_eq!(brief(&rows_of(&noise, Some(0), 3)), [(0, None, None)]);
    }

    #[test]
    fn five_restores_in_a_week_make_six_cycles_and_none_gains_over_100() {
        let readings = [
            (-1, 92.0, 0),
            (1, 100.0, WEEK),
            (2, 10.0, WEEK),
            (24, 65.0, WEEK),
            (25, 31.0, WEEK),
            (48, 99.0, WEEK),
            (49, 3.0, WEEK),
            (120, 100.0, WEEK),
            (121, 63.0, WEEK),
            (122, 99.0, WEEK),
            (123, 58.0, WEEK),
            (167, 100.0, WEEK),
            (169, 0.0, 2 * WEEK),
        ];
        let rows = rows_of(&readings, None, 170);
        let ended: Vec<_> = rows.iter().rev().filter_map(|r| r.end_kind).collect();
        assert_eq!(
            ended,
            [Restored, Unclear, Restored, Unclear, Unclear, Planned]
        );
        let gained: Vec<_> = rows.iter().rev().map(|r| r.gained).collect();
        assert_eq!(gained, [100.0, 65.0, 68.0, 100.0, 36.0, 42.0]);
        assert_eq!(rows[2].longest_gap, Duration::hours(71));
    }

    #[test]
    fn two_resets_close_together_leave_a_very_short_cycle() {
        // Given back an hour before the planned reset.
        let readings = [
            (-1, 90.0, 0),
            (1, 2.0, WEEK),
            (166, 99.0, WEEK),
            (167, 1.0, WEEK),
            (169, 3.0, 2 * WEEK),
        ];
        let rows = rows_of(&readings, Some(WEEK), 170);
        assert_eq!(
            brief(&rows),
            [
                (WEEK, None, None),
                (167, Some(WEEK), Some(Planned)),
                (0, Some(167), Some(Restored)),
            ]
        );
        assert_eq!((rows[1].readings, rows[1].gained), (1, 1.0));
    }

    #[test]
    fn a_restore_with_no_reading_before_it_is_not_guessed() {
        // The first reading came after the restore: nothing shows it, and the
        // vendor's start of the week is all there is.
        let unseen = [(73, 4.0, WEEK), (80, 9.0, WEEK)];
        assert_eq!(brief(&rows_of(&unseen, Some(0), 81)), [(0, None, None)]);
        // One reading before it is enough, also with no reset before that.
        let seen = [(70, 85.0, WEEK), (72, 0.0, WEEK), (80, 9.0, WEEK)];
        let rows = rows_of(&seen, Some(0), 81);
        assert_eq!(
            brief(&rows),
            [(72, None, None), (0, Some(72), Some(Restored))]
        );
        assert_eq!((rows[1].readings, rows[1].gained), (1, 85.0));
        // Once the week is over, its start is known from the readings.
        let later = [
            (70, 85.0, WEEK),
            (72, 0.0, WEEK),
            (167, 60.0, WEEK),
            (169, 1.0, 2 * WEEK),
        ];
        assert_eq!(
            brief(&rows_of(&later, Some(WEEK), 170)),
            [
                (WEEK, None, None),
                (72, Some(WEEK), Some(Planned)),
                (0, Some(72), Some(Restored))
            ]
        );
    }

    #[test]
    fn the_cycle_an_account_was_added_in_is_listed() {
        // Added unused at 10, its week began with the first use at 11, and an
        // early reset came at 22. While unused, the deadline moves along.
        let due = 11 + WEEK;
        let added = [
            (10, 0.0, 10 + WEEK),
            (11, 0.0, due),
            (12, 6.0, due),
            (21, 98.0, due),
            (22, 0.0, 22 + WEEK),
            (24, 2.0, 22 + WEEK),
        ];
        let rows = rows_of(&added, Some(22), 25);
        assert_eq!(
            rows.iter()
                .map(|r| (r.start, r.end, r.peak))
                .collect::<Vec<_>>(),
            [
                (at(22), None, Some(2.0)),
                (at(11), Some(at(22)), Some(98.0))
            ]
        );
        // One in use before it was added began before its first reading, and
        // the row says how long nothing was read.
        let late = [(50, 40.0, WEEK), (51, 41.0, WEEK), (60, 0.0, 60 + WEEK)];
        let rows = rows_of(&late, Some(60), 61);
        assert_eq!((rows[1].start, rows[1].end), (at(0), Some(at(60))));
        assert_eq!(rows[1].longest_gap, Duration::hours(50));
    }

    #[test]
    fn a_gap_in_the_readings_across_a_reset_keeps_the_reset() {
        // The computer slept over the planned reset: it was when it was due.
        let slept = [(-1, 90.0, 0), (100, 70.0, WEEK), (200, 12.0, 2 * WEEK)];
        let rows = rows_of(&slept, Some(WEEK), 201);
        assert_eq!(
            brief(&rows),
            [(WEEK, None, None), (0, Some(WEEK), Some(Planned))]
        );
        assert_eq!(rows[1].longest_gap, Duration::hours(100));
        // Over a restore: it was seen at the first reading after, and that one
        // cannot tell how much was given back.
        let slept = [(-1, 90.0, 0), (20, 70.0, WEEK), (100, 25.0, WEEK)];
        assert_eq!(
            brief(&rows_of(&slept, Some(0), 101)),
            [(100, None, None), (0, Some(100), Some(Unclear))]
        );
        // Two weeks asleep: both resets were due, with nothing read between.
        let slept = [(-1, 90.0, 0), (20, 70.0, WEEK), (340, 5.0, 3 * WEEK)];
        let rows = rows_of(&slept, Some(2 * WEEK), 341);
        assert_eq!(
            brief(&rows),
            [
                (2 * WEEK, None, None),
                (WEEK, Some(2 * WEEK), Some(Planned)),
                (0, Some(WEEK), Some(Planned)),
            ]
        );
        assert_eq!((rows[1].readings, rows[1].used_at_end), (0, None));
    }

    #[test]
    fn an_early_reset_cuts_once() {
        // Codex: the use is gone and a new week starts from there.
        let readings = [
            (-1, 90.0, 0),
            (1, 2.0, WEEK),
            (99, 50.0, WEEK),
            (100, 1.0, 100 + WEEK),
            (101, 3.0, 100 + WEEK),
        ];
        assert_eq!(
            brief(&rows_of(&readings, Some(100), 102)),
            [(100, None, None), (0, Some(100), Some(Early))]
        );
        // Idle after it, its week slides on until the first use. The cycle
        // still began at the reset.
        let idle = [
            (-1, 90.0, 0),
            (99, 50.0, WEEK),
            (100, 0.0, 100 + WEEK),
            (110, 0.0, 110 + WEEK),
            (130, 2.0, 128 + WEEK),
        ];
        assert_eq!(
            brief(&rows_of(&idle, Some(128), 131)),
            [(100, None, None), (0, Some(100), Some(Early))]
        );
    }

    #[test]
    fn there_is_an_open_cycle_only_while_the_window_is_known() {
        let readings = [(-1, 90.0, 0), (20, 70.0, WEEK), (21, 0.0, WEEK)];
        assert_eq!(
            brief(&rows_of(&readings, Some(0), 22)),
            [(21, None, None), (0, Some(21), Some(Restored))]
        );
        assert_eq!(
            brief(&rows_of(&readings, None, 22)),
            [(0, Some(21), Some(Restored))]
        );
        assert_eq!(brief(&rows_of(&[], Some(0), 22)), [(0, None, None)]);
        assert!(rows_of(&[], None, 22).is_empty());
    }

    #[test]
    fn a_deadline_that_wobbles_by_a_minute_starts_no_cycle_of_its_own() {
        let readings = [(-1, 90.0, 0), (1, 2.0, WEEK), (2, 3.0, WEEK)];
        let trend = resets::trend(&samples(&readings), &week(), &Settings::default());
        for off in [-1, 1] {
            let live = at(0) + Duration::minutes(off);
            let cycles = cycles(&week(), &trend, Some(live));
            assert_eq!(cycles.len(), 1);
            assert_eq!((cycles[0].start, cycles[0].points.clone()), (at(0), 1..3));
        }
    }

    #[test]
    fn this_computers_tokens_are_cut_at_a_restore() {
        use crate::{harness::Harness, store::Registry, testutil::Sandbox};
        use serde_json::json;

        let sandbox = Sandbox::new();
        let project = sandbox.native(Harness::Claude).join("projects/test");
        std::fs::create_dir_all(&project).unwrap();
        let second = Duration::seconds(1);
        let transcript: String = [(at(72) - second, 300), (at(72), 100), (at(80), 20)]
            .into_iter()
            .enumerate()
            .map(|(i, (time, tokens))| {
                let record = json!({
                    "type": "assistant",
                    "timestamp": time,
                    "sessionId": "test",
                    "message": {
                        "id": i.to_string(),
                        "model": "claude-opus-5-5",
                        "usage": { "output_tokens": tokens }
                    }
                });
                format!("{record}\n")
            })
            .collect();
        std::fs::write(project.join("test.jsonl"), transcript).unwrap();

        let readings = [(-1, 90.0, 0), (71, 85.0, WEEK), (72, 0.0, WEEK)];
        let trend = resets::trend(&samples(&readings), &week(), &Settings::default());
        let cycles = cycles(&week(), &trend, Some(at(0)));
        let mut totals = CycleTotals::new(at(81));
        track(&mut totals, "claude-0", &cycles);
        let registry = Registry::load().unwrap();
        let dir = crate::paths::usage_dir();
        let (entries, skipped) =
            crate::usage::ledger::entries(&dir, &registry, &mut totals).unwrap();
        let usage = Usage {
            entries,
            skipped,
            cycles: totals,
        };
        let rows = rows(&cycles, &trend.points, "claude-0", Some(&usage), at(81));
        let tokens: Vec<_> = rows
            .iter()
            .map(|r| r.tokens.as_ref().unwrap().tokens)
            .collect();
        assert_eq!(tokens, [120, 300]);
        assert_eq!(rows[1].tokens.as_ref().unwrap().dollars(), Some(0.006));
        assert_eq!(rows[0].models[0].tokens, 120);
    }
}
