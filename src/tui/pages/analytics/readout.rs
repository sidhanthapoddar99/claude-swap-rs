//! What the % chart knows at one place in time, and whether it was read,
//! worked out between readings, or is where the pace leads. It follows the
//! rules the chart is drawn by, so the words match the line.

use chrono::{DateTime, Utc};

use super::chart::{self, Plot};
use super::data::{Event, Point};

/// What stands in one cell of the chart.
#[derive(Debug, Clone, PartialEq)]
pub enum Reading {
    /// The last reading taken in it.
    Measured(Point),
    /// One or more resets fall in it, the oldest first.
    Resets(Vec<Event>),
    /// It was not read: a straight line between the two readings around it.
    /// `gap` when they lie so far apart that readings are missing.
    Between {
        used: f64,
        before: DateTime<Utc>,
        after: DateTime<Utc>,
        gap: bool,
    },
    /// After the last reading: where the pace to the reset stands.
    Pace(f64),
    /// After the last reading, with no pace to go by.
    NotYet(DateTime<Utc>),
    /// Before the first reading, or there is none at all.
    Before(Option<DateTime<Utc>>),
}

impl Reading {
    /// The percent it stands for, where the crosshair meets the chart.
    pub fn used(&self) -> Option<f64> {
        match self {
            Reading::Measured(p) => Some(p.used),
            Reading::Resets(events) => events.last().map(|e| e.after),
            Reading::Between { used, .. } | Reading::Pace(used) => Some(*used),
            Reading::NotYet(_) | Reading::Before(_) => None,
        }
    }
}

/// The reading in cell `x` of a plot `w` cells wide. A time is in the cell
/// the chart draws it in, so one on the edge of two is in the later alone.
pub fn reading_in(plot: &Plot, w: u16, x: u16) -> Reading {
    let series = plot.series;
    let column = |t| chart::column(plot.from, plot.to, w, t);
    let resets: Vec<Event> = chart::events_in(series, plot.from, plot.to)
        .filter(|e| column(e.t) == x)
        .cloned()
        .collect();
    if !resets.is_empty() {
        return Reading::Resets(resets);
    }
    let points = &series.points;
    let start = chart::column_start(plot.from, plot.to, w, x);
    let end = chart::column_end(plot.from, plot.to, w, x);
    let middle = start + (end - start) / 2;
    // Mostly without readings, as the chart dashes it.
    let gap = chart::gap_in(series, start, end).is_some();
    let shown = points[chart::shown(series, plot.from, plot.to, plot.now)]
        .iter()
        .rfind(|p| column(p.t) == x);
    if let Some(p) = shown.filter(|_| !gap) {
        return Reading::Measured(p.clone());
    }
    if let Some((used, before, after)) = chart::between(series, middle) {
        return Reading::Between {
            used,
            before,
            after,
            gap,
        };
    }
    match points.iter().rfind(|p| p.t <= middle) {
        None => Reading::Before(points.first().map(|p| p.t)),
        Some(last) => match chart::pace_in(plot, middle) {
            Some(used) => Reading::Pace(used),
            None => Reading::NotYet(last.t),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::super::data::Series;
    use super::*;
    use crate::model::WindowKind;
    use crate::tui::pages::analytics::data::ResetKind;
    use chrono::Duration;

    fn at(h: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::hours(h)
    }

    /// Readings at 0, 4, 8 and 10; a night without any to 14; a reset at 20
    /// from 40% to nothing; the last reading at 22, with a pace to 50% at 42.
    fn series() -> Series {
        let used = [
            (0, 0.0),
            (4, 4.0),
            (8, 8.0),
            (10, 10.0),
            (14, 30.0),
            (18, 40.0),
            (22, 10.0),
        ];
        Series {
            window: crate::usage::samples::WindowId {
                kind: WindowKind::Weekly,
                label: "weekly".into(),
                quota_group: None,
            },
            points: used.map(|(h, used)| Point { t: at(h), used }).into(),
            gaps: vec![(at(10), at(14))],
            events: vec![Event {
                t: at(20),
                kind: ResetKind::Planned,
                cause: crate::usage::resets::Cause::Weekly,
                before: 40.0,
                after: 0.0,
                unread: Duration::hours(1),
            }],
            deadline: Some(at(42)),
            projection: Some(50.0),
        }
    }

    /// What the cell from `a` to `b` hours reads, in a chart read at hour 22
    /// that goes ten such cells back and nine on.
    fn read(s: &Series, a: i64, b: i64) -> Reading {
        let plot = Plot {
            forecast: None,
            series: s,
            from: at(a - 10 * (b - a)),
            to: at(a + 10 * (b - a)),
            now: at(22),
            cursor: None,
            clock_24h: true,
        };
        reading_in(&plot, 20, 10)
    }

    #[test]
    fn a_cell_says_whether_it_was_read_or_worked_out() {
        let s = series();
        let cell = |a, b| read(&s, a, b);
        // A cell mostly read shows its last, though it ends inside a gap.
        assert!(matches!(cell(7, 11), Reading::Measured(p) if p.used == 10.0));
        // One mostly in the gap is in the gap, as the chart dashes it.
        assert!(matches!(cell(9, 12), Reading::Between { gap: true, .. }));
        // Between two readings close together, and across the night.
        let want = |used, before, after, gap| Reading::Between {
            used,
            before: at(before),
            after: at(after),
            gap,
        };
        assert_eq!(cell(5, 7), want(6.0, 4, 8, false));
        assert_eq!(cell(11, 13), want(20.0, 10, 14, true));
        // The reset's own cell, then the rise from nothing after it.
        assert!(matches!(cell(19, 21), Reading::Resets(e) if e.len() == 1 && e[0].before == 40.0));
        let s2 = Series {
            points: s.points[..6]
                .iter()
                .cloned()
                .chain([Point {
                    t: at(24),
                    used: 10.0,
                }])
                .collect(),
            ..s.clone()
        };
        assert_eq!(
            read(&s2, 21, 23),
            Reading::Between {
                used: 5.0,
                // From the reset, not from the reading before it.
                before: at(20),
                after: at(24),
                gap: false
            }
        );
        // Before the first reading.
        assert_eq!(cell(-3, -1), Reading::Before(Some(at(0))));
    }

    #[test]
    fn after_the_last_reading_it_is_the_pace_or_nothing() {
        let mut s = series();
        // Halfway from 10% at 22 to 50% at 42.
        assert_eq!(read(&s, 31, 33), Reading::Pace(30.0));
        // Past the reset nothing is known, nor with no pace.
        assert_eq!(read(&s, 43, 45), Reading::NotYet(at(22)));
        s.projection = None;
        assert_eq!(read(&s, 31, 33), Reading::NotYet(at(22)));
        s.points.clear();
        assert_eq!(read(&s, 31, 33), Reading::Before(None));
    }

    #[test]
    fn a_window_without_the_pace_drawn_does_not_read_it() {
        let s = series();
        let plot = |from, to, now| Plot {
            forecast: None,
            series: &s,
            from: at(from),
            to: at(to),
            now: at(now),
            cursor: None,
            clock_24h: true,
        };
        // Yesterday, with the last reading from before it.
        assert_eq!(
            reading_in(&plot(24, 34, 36), 10, 5),
            Reading::NotYet(at(22))
        );
        // Today, read last before midnight: the pace is on the chart.
        assert!(matches!(
            reading_in(&plot(24, 48, 25), 24, 6),
            Reading::Pace(_)
        ));
    }

    #[test]
    fn a_reading_on_the_edge_of_two_cells_is_in_one() {
        let s = series();
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(22),
            now: at(40),
            cursor: None,
            clock_24h: true,
        };
        let on: Vec<u16> = (0..11)
            .filter(|x| matches!(reading_in(&plot, 11, *x), Reading::Measured(p) if p.used == 4.0))
            .collect();
        assert_eq!(on, [2]);
        // A closed cycle's end is the next one's first reading, not its own.
        assert!(!matches!(
            reading_in(&plot, 11, 10),
            Reading::Measured(p) if p.t == at(22)
        ));
    }
}
