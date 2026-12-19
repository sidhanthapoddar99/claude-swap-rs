//! Braille charts of how full an account's limit was over time: the big
//! chart of the % usage tab and the sparkline of each account under
//! Overview. Also the short `⁝` bar every table on the page uses.
//!
//! A sparkline is a braille line: a cell holds 2×4 dots, so a chart `w`
//! cells wide has `2w` columns of time, and each row of text four rows of
//! dots. Each column draws its slice of time from the lowest reading in it to
//! the highest, joined to the column before unless a gap in the readings lies
//! between them that leaves a whole cell empty. So a spike survives any zoom.
//!
//! On the big chart each kind of thing has a shape of its own, so it reads
//! without colour too. What was read is a solid area, its top edge the line; a
//! stretch with no readings is a dash with nothing under it; the pace to the
//! reset is squares of dots up to a `◇`; and a reset is an upright rule under
//! its letter in the row over the chart. All of them, the guide lines and the
//! percents beside them stand on one scale (`Canvas::dy`).

use chrono::{DateTime, Duration, Utc};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

#[cfg(test)]
use super::data::ResetKind;
use super::data::{self, Cause, Event, Point, Series};
use super::fmt;
use crate::tui::theme::{Theme, Tone};
use crate::tui::widgets::width;

/// The width of the short bar in the tables: long enough to read, short
/// enough to leave the row room for what it says.
pub const BAR: usize = 16;
/// The y axis at the right: ` 100%`.
const AXIS: u16 = 5;
/// The values with a guide line across the chart and a percent beside it, the
/// ones a short chart gives up last first. 50% and 80% are where the colour
/// of the level turns.
const GUIDES: [f64; 4] = [100.0, 0.0, 50.0, 80.0];

/// The glyphs that say how a value came to be: the same on the chart, in its
/// legend and in its readout.
pub const READ: &str = "▅";
pub const NO_READINGS: &str = "╌";
pub const PACE: &str = "⠶";
pub const LANDING: &str = "◇";
/// The crosshair where it meets the value it reads.
const CROSSING: char = '◆';

/// The level a percentage is at: green under 50%, yellow to 80%, red from
/// 80%. The chart, its sparklines and the short bars all use it.
pub fn tone(pct: f64) -> Tone {
    if pct < 50.0 {
        Tone::Ok
    } else if pct < 80.0 {
        Tone::Warn
    } else {
        Tone::Bad
    }
}

pub fn level(t: &Theme, pct: f64) -> Color {
    t.tone(tone(pct))
}

/// The short bar: `w` cells of `⁝`, as many lit in the level's colour as
/// the percent fills, the rest faint dots. `mark` puts a `│` where time
/// stands in the period, so the bar shows whether use runs ahead of it.
pub fn dots(t: &Theme, pct: f64, w: usize, mark: Option<f64>) -> Vec<Span<'static>> {
    if w == 0 {
        return Vec::new();
    }
    let pct = pct.clamp(0.0, 100.0);
    let mut lit = (pct / 100.0 * w as f64).round() as usize;
    if pct > 0.0 {
        lit = lit.max(1);
    }
    let lit = lit.min(w);
    let mark = mark.map(|m| ((m.clamp(0.0, 100.0) / 100.0 * w as f64) as usize).min(w - 1));
    let on = Style::default().fg(level(t, pct));
    let off = t.s_faint();
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut push = |text: &str, style: Style| match spans.last_mut() {
        Some(last) if last.style == style => last.content.to_mut().push_str(text),
        _ => spans.push(Span::styled(text.to_string(), style)),
    };
    for i in 0..w {
        if Some(i) == mark {
            push(
                "│",
                Style::default().fg(t.text()).add_modifier(Modifier::BOLD),
            );
        } else if i < lit {
            push("⁝", on);
        } else {
            push("·", off);
        }
    }
    spans
}

/// What a chart shows, and over what time.
pub struct Plot<'a> {
    pub series: &'a Series,
    /// Current announcement and pace, recomputed on draw so they can lapse.
    pub forecast: Option<(DateTime<Utc>, Option<f64>)>,
    /// The left and right edges. The right edge is past `now` when the
    /// reset is ahead: the projection runs to it.
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub now: DateTime<Utc>,
    pub cursor: Option<Cursor>,
    /// Write the hours of a short span as `14:00`, not `2:00 pm`.
    pub clock_24h: bool,
}

/// The crosshair: the cell column it stands in, and the value it reads
/// there when there is one.
#[derive(Debug, Clone, Copy)]
pub struct Cursor {
    pub x: u16,
    pub used: Option<f64>,
}

/// Which parts to draw: the big chart has them all, a sparkline only its
/// line.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// The percent axis at the right, the dates under, the guide lines, and
    /// a row over 100% for the reset marks.
    pub axes: bool,
    /// The readings as a filled area, not as a line.
    pub fill: bool,
}

pub const FULL: Look = Look {
    axes: true,
    fill: true,
};
pub const SPARK: Look = Look {
    axes: false,
    fill: false,
};

/// Where the dots go in `area`: less the axis at the right and the dates
/// under, for the big chart.
pub fn plot_area(area: Rect, look: Look) -> Rect {
    if look.axes {
        Rect::new(
            area.x,
            area.y,
            area.width.saturating_sub(AXIS),
            area.height.saturating_sub(1),
        )
    } else {
        area
    }
}

/// The cell column `t` falls in, of a plot `w` cells wide.
pub fn column(from: DateTime<Utc>, to: DateTime<Utc>, w: u16, t: DateTime<Utc>) -> u16 {
    // In whole seconds, so a time on the edge of two cells is in the later.
    let span = (to - from).num_seconds().max(1);
    let at = (t - from).num_seconds().max(0) * i64::from(w) / span;
    at.min(i64::from(w.saturating_sub(1))) as u16
}

/// When cell `x` starts: the end of the one before it.
pub fn column_start(from: DateTime<Utc>, to: DateTime<Utc>, w: u16, x: u16) -> DateTime<Utc> {
    match x.checked_sub(1) {
        Some(before) => column_end(from, to, w, before),
        None => from,
    }
}

/// The time at the right edge of cell column `x`: what a crosshair there
/// reads, the last reading in its slice of time.
pub fn column_end(from: DateTime<Utc>, to: DateTime<Utc>, w: u16, x: u16) -> DateTime<Utc> {
    let span = (to - from).num_seconds().max(1);
    let secs = span * (x as i64 + 1) / w.max(1) as i64;
    (from + Duration::seconds(secs)).min(to)
}

/// One braille dot's bit: column `c` of 2, row `r` of 4.
fn bit(c: usize, r: usize) -> u8 {
    [[0x01, 0x02, 0x04, 0x40], [0x08, 0x10, 0x20, 0x80]][c][r]
}

/// The dots before they are painted, cell by cell.
struct Canvas {
    w: usize,
    h: usize,
    /// Rows over 100%, for the reset marks.
    top: usize,
    /// The line's dots, and the highest value each cell holds: its colour.
    line: Vec<u8>,
    peak: Vec<f64>,
    proj: Vec<u8>,
    /// The way across a gap on a sparkline, from the last reading before to
    /// the first after; and on the big chart the cells of one.
    bridge: Vec<u8>,
    gap: Vec<bool>,
    /// The upright of a reset, in its colour.
    drop: Vec<Option<Color>>,
    grid: Vec<u8>,
    /// A mark or a letter of a label, over everything else.
    text: Vec<Option<(char, Style)>>,
}

impl Canvas {
    fn new(w: usize, h: usize, top: usize) -> Canvas {
        let n = w * h;
        Canvas {
            w,
            h,
            top,
            line: vec![0; n],
            peak: vec![f64::MIN; n],
            proj: vec![0; n],
            bridge: vec![0; n],
            gap: vec![false; n],
            drop: vec![None; n],
            grid: vec![0; n],
            text: vec![None; n],
        }
    }

    /// Rows of dots that values use.
    fn rows(&self) -> usize {
        4 * (self.h - self.top)
    }

    /// The dot row of a value: 100% at the top of the value rows.
    fn dy(&self, v: f64) -> usize {
        let frac = 1.0 - v.clamp(0.0, 100.0) / 100.0;
        4 * self.top + (frac * (self.rows() - 1) as f64).round() as usize
    }

    /// The value a dot row stands for.
    fn value(&self, dy: usize) -> f64 {
        let r = dy.saturating_sub(4 * self.top) as f64;
        (1.0 - r / (self.rows() - 1).max(1) as f64) * 100.0
    }

    fn at(&self, x: usize, y: usize) -> usize {
        y * self.w + x
    }

    /// The line from `a` to `b` down column `x`.
    fn vertical(&mut self, x: usize, a: f64, b: f64) {
        for y in self.dy(a.max(b))..=self.dy(a.min(b)) {
            let i = self.at(x / 2, y / 4);
            self.line[i] |= bit(x % 2, y % 4);
            self.peak[i] = self.peak[i].max(self.value(y));
        }
    }

    /// Write `s` from cell `x` on row `y` if every cell is free, with a
    /// free cell after it so two labels never run together.
    fn label(&mut self, x: usize, y: usize, s: &str, style: Style) -> bool {
        let n = s.chars().count();
        if x + n > self.w || y >= self.h {
            return false;
        }
        let free = (x..x + n).all(|cx| {
            let i = self.at(cx, y);
            self.line[i] == 0
                && self.text[i].is_none()
                && self.proj[i] == 0
                && self.drop[i].is_none()
        }) && (x + n == self.w || self.text[self.at(x + n, y)].is_none());
        if free {
            for (k, c) in s.chars().enumerate() {
                let i = self.at(x + k, y);
                self.text[i] = Some((c, style));
            }
        }
        free
    }
}

/// The readings cut at each reset: a run ends at the reset with what was
/// used before it, and the next starts there with what was left after.
pub fn runs(series: &Series) -> Vec<Vec<Point>> {
    let mut out = Vec::new();
    let mut run: Vec<Point> = Vec::new();
    let mut at = 0;
    for e in &series.events {
        let next = at + series.points[at..].partition_point(|p| p.t < e.t);
        run.extend_from_slice(&series.points[at..next]);
        run.push(Point {
            t: e.t,
            used: e.before,
        });
        out.push(std::mem::take(&mut run));
        run.push(Point {
            t: e.t,
            used: e.after,
        });
        at = next;
    }
    run.extend_from_slice(&series.points[at..]);
    if !run.is_empty() {
        out.push(run);
    }
    out
}

/// The resets a plot shows. One right at its start closed the cycle before.
pub fn events_in(
    series: &Series,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
) -> impl Iterator<Item = &Event> {
    series
        .events
        .iter()
        .filter(move |e| e.t > from && e.t <= to)
}

/// The readings a plot shows: from its left edge up to its right one, and at
/// the right edge itself only when that is now. One taken as a closed cycle
/// ended is the first of the next.
pub fn shown(
    series: &Series,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
    now: DateTime<Utc>,
) -> std::ops::Range<usize> {
    let points = &series.points;
    let start = points.partition_point(|p| p.t < from);
    let end = points.partition_point(|p| p.t < to || (p.t == to && to >= now));
    start..end.max(start)
}

/// The value at `t` on the straight line between the readings around it, or
/// between a reading and the reset beside it, and the times of those two.
/// `None` before the first reading and from the last one on.
pub fn between(series: &Series, t: DateTime<Utc>) -> Option<(f64, DateTime<Utc>, DateTime<Utc>)> {
    for run in runs(series) {
        let i = run.partition_point(|p| p.t <= t);
        if i == 0 || i == run.len() {
            continue;
        }
        let (a, b) = (&run[i - 1], &run[i]);
        let secs = |d: Duration| d.num_milliseconds() as f64;
        let along = secs(t - a.t) / secs(b.t - a.t).max(1.0);
        return Some((a.used + (b.used - a.used) * along, a.t, b.t));
    }
    None
}

/// The stretch with no readings that a cell from `start` to `end` shows: one
/// at least half a cell long, over the cell's middle or with its own middle
/// in the cell. So the shortest that counts still takes one cell, and a cell
/// mostly read is never shown as missing.
pub fn gap_in(
    series: &Series,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
    let half = (end - start) / 2;
    let middle = start + half;
    series.gaps.iter().copied().find(|&(a, b)| {
        let own = a + (b - a) / 2;
        b - a >= half && ((a <= middle && middle < b) || (start < own && own <= end))
    })
}

/// One column of dots a run passes: its readings' lowest, highest, first
/// and last. The reading just outside each edge stands in a column there,
/// so the line comes in from the left and leaves at the right.
struct Stop {
    x: i64,
    lo: f64,
    hi: f64,
    first: f64,
    last: f64,
}

fn stops(run: &[Point], plot: &Plot, n: usize) -> Vec<Stop> {
    let span = (plot.to - plot.from).num_milliseconds().max(1) as f64;
    let col = |t: DateTime<Utc>| {
        ((t - plot.from).num_milliseconds() as f64 / span * n as f64).floor() as i64
    };
    let one = |x, v| Stop {
        x,
        lo: v,
        hi: v,
        first: v,
        last: v,
    };
    let start = run.partition_point(|p| p.t < plot.from);
    let end = run.partition_point(|p| p.t <= plot.to);
    let inside = &run[start..end];
    let mut out = Vec::new();
    if let Some(p) = start.checked_sub(1).map(|i| &run[i]) {
        out.push(one(col(p.t).min(-1), p.used));
    }
    let edge = |x: usize| plot.from + Duration::milliseconds((span * x as f64 / n as f64) as i64);
    for (x, b) in data::bucket(inside, plot.from, plot.to, n)
        .into_iter()
        .enumerate()
    {
        let Some((lo, hi, last)) = b else { continue };
        let first = inside
            .get(inside.partition_point(|p| p.t < edge(x)))
            .map_or(lo, |p| p.used);
        out.push(Stop {
            x: x as i64,
            lo,
            hi,
            first,
            last,
        });
    }
    if let Some(p) = run.get(end) {
        out.push(one(col(p.t).max(n as i64), p.used));
    }
    out
}

/// Draw the line of `plot` into the canvas, run by run, and the resets
/// between them.
fn trace(c: &mut Canvas, plot: &Plot, look: Look, t: &Theme) {
    for run in runs(plot.series) {
        let outside = run.last().is_none_or(|p| p.t <= plot.from)
            || run.first().is_none_or(|p| p.t >= plot.to);
        if !outside {
            trace_run(c, plot, &run);
        }
    }
    if look.axes {
        clear_gaps(c, plot);
    }
    for e in events_in(plot.series, plot.from, plot.to) {
        if look.axes {
            let x = column(plot.from, plot.to, c.w as u16, e.t) as usize;
            // From under its mark down to what was left.
            for y in c.top..=c.dy(e.after.min(e.before)) / 4 {
                let i = c.at(x, y);
                c.drop[i] = Some(kind_mark(t, e.cause).1);
            }
        } else {
            let x = column(plot.from, plot.to, 2 * c.w as u16, e.t) as usize;
            c.vertical(x, e.before, e.after);
        }
    }
}

/// Take the line out of every cell that has no readings to show, and dash
/// the way across instead.
fn clear_gaps(c: &mut Canvas, plot: &Plot) {
    let w = c.w as u16;
    for x in 0..w {
        let start = column_start(plot.from, plot.to, w, x);
        let end = column_end(plot.from, plot.to, w, x);
        if gap_in(plot.series, start, end).is_none() {
            continue;
        }
        for y in 0..c.h {
            let i = c.at(usize::from(x), y);
            c.line[i] = 0;
        }
        if let Some((used, ..)) = between(plot.series, start + (end - start) / 2) {
            let i = c.at(usize::from(x), c.dy(used) / 4);
            c.gap[i] = true;
        }
    }
}

fn trace_run(c: &mut Canvas, plot: &Plot, run: &[Point]) {
    let n = c.w * 2;
    let span = (plot.to - plot.from).num_milliseconds().max(1) as f64;
    let edge = |x: i64| plot.from + Duration::milliseconds((span * x as f64 / n as f64) as i64);
    // Two columns join unless a stretch with no readings lies between
    // that leaves a whole cell, two columns, empty.
    let joined = |a: i64, b: i64| {
        let (end_a, start_b) = (edge(a + 1), edge(b));
        b - a <= 2
            || !plot
                .series
                .gaps
                .iter()
                .any(|&(g0, g1)| g0 < start_b && g1 > end_a)
    };
    let mut prev: Option<(i64, f64)> = None;
    for s in stops(run, plot, n) {
        let (mut bottom, mut top) = (s.lo, s.hi);
        if let Some((px, pv)) = prev {
            let steps = s.x - px;
            // The columns between the two that are on the chart.
            let between = 1.max(-px)..steps.min(n as i64 - px);
            let along = |to: f64, k: i64| pv + (to - pv) * k as f64 / steps as f64;
            if joined(px, s.x) {
                // A straight line over the columns with no reading of
                // their own, to where this column's readings start.
                let target = pv.clamp(s.lo, s.hi);
                for k in between {
                    c.vertical((px + k) as usize, along(target, k - 1), along(target, k));
                }
                let near = along(target, steps - 1);
                bottom = bottom.min(near);
                top = top.max(near);
            } else {
                // Across a gap wide enough to see, from the last reading
                // before it to the first after: the eye can follow the
                // way, and nobody takes it for readings.
                for k in between.filter(|k| (px + k) % 2 == 0) {
                    let x = (px + k) as usize;
                    let y = c.dy(along(s.first, k));
                    let i = c.at(x / 2, y / 4);
                    c.bridge[i] |= bit(x % 2, y % 4);
                }
            }
        }
        if (0..n as i64).contains(&s.x) {
            c.vertical(s.x as usize, bottom, top);
        }
        prev = Some((s.x, s.last));
    }
}

/// Where the pace lands, in the words the account selector uses: used up
/// already, runs out before the reset, or about how full at it.
pub fn pace_words(used: f64, goal: f64) -> (String, Tone) {
    if used >= 99.5 {
        ("used up".to_string(), Tone::Bad)
    } else if goal > 100.0 {
        ("runs out before the reset".to_string(), Tone::Bad)
    } else {
        (format!("~{goal:.0}% at reset"), tone(goal))
    }
}

/// Use the live estimate while it applies. The recorded series keeps the vendor end.
fn landing(plot: &Plot) -> Option<(DateTime<Utc>, f64)> {
    match plot.forecast {
        Some((at, goal)) => Some((at, goal?)),
        None => Some((plot.series.deadline?, plot.series.projection?)),
    }
}

/// Where the pace from the last reading stands at `t`, on the straight line
/// to the reset. A limit cannot go past full.
fn pace_at(plot: &Plot, t: DateTime<Utc>) -> Option<f64> {
    let (deadline, goal) = landing(plot)?;
    let last = plot.series.points.last()?;
    if t < last.t || t > deadline || deadline <= last.t {
        return None;
    }
    let secs = |d: Duration| d.num_milliseconds() as f64;
    let along = secs(t - last.t) / secs(deadline - last.t);
    Some((last.used + (goal - last.used) * along).min(100.0))
}

/// The pace at `t` as this plot shows it. Only a window that reaches now has
/// one: an older window is about what was read in it.
pub fn pace_in(plot: &Plot, t: DateTime<Utc>) -> Option<f64> {
    let ahead = landing(plot).is_some_and(|(at, _)| at > plot.now);
    if !ahead || plot.to < plot.now || t < plot.from || t > plot.to {
        return None;
    }
    pace_at(plot, t)
}

/// The dots from the last reading to the reset, with a `◇` where it lands,
/// or on to the right edge when the reset lies past it. However short the way
/// is at this zoom, the `◇` has a cell of its own after the last reading.
fn project(c: &mut Canvas, plot: &Plot, t: &Theme) {
    let s = plot.series;
    let (Some((deadline, goal)), Some(last)) = (landing(plot), s.points.last()) else {
        return;
    };
    let w = c.w as u16;
    let end = deadline.min(plot.to);
    if pace_in(plot, end).is_none() {
        return;
    }
    // From the cell after the last reading, or from the left edge when that
    // lies before it.
    let start = if last.t < plot.from {
        0
    } else {
        column(plot.from, plot.to, w, last.t) as usize + 1
    };
    let x1 = (column(plot.from, plot.to, w, end) as usize)
        .max(start)
        .min(c.w - 1);
    // With no cell left after the last reading its words alone say it: the
    // mark would hide what was read.
    let lands = deadline <= plot.to && x1 >= start;
    let value = |at: DateTime<Utc>| pace_in(plot, at.clamp(last.t, end)).unwrap_or(last.used);
    for x in (start..=x1).filter(|x| (x1 - x) % 2 == 0 && !(lands && *x == x1)) {
        // A square of four dots, as fine on the scale as the readings, at
        // the value the crosshair reads in the cell.
        let (a, b) = (
            column_start(plot.from, plot.to, w, x as u16),
            column_end(plot.from, plot.to, w, x as u16),
        );
        let y = c.dy(value(a + (b - a) / 2)).min(4 * c.h - 2);
        for dy in [y, y + 1] {
            let i = c.at(x, dy / 4);
            c.proj[i] |= bit(0, dy % 4) | bit(1, dy % 4);
        }
    }
    let y = c.dy(value(end)) / 4;
    if lands {
        let i = c.at(x1, y);
        let style = t.s(t.accent()).add_modifier(Modifier::BOLD);
        c.text[i] = LANDING.chars().next().map(|g| (g, style));
    }
    let (text, tone) = pace_words(last.used, goal);
    let style = t.s(t.tone(tone));
    // Over the end of the dots, else under it; the percent alone where the
    // words would cover something.
    let brief = format!("~{goal:.0}%");
    let brief = text.starts_with(&brief).then_some(brief.as_str());
    for words in [Some(text.as_str()), brief].into_iter().flatten() {
        let x = (x1 + 1).saturating_sub(width(words));
        if (y > c.top && c.label(x, y - 1, words, style)) || c.label(x, y + 1, words, style) {
            break;
        }
    }
}

/// Draw `plot` into `area` of the buffer: a big chart when `look` has
/// axes, a sparkline when not.
pub fn draw(buf: &mut Buffer, area: Rect, t: &Theme, plot: &Plot, look: Look) {
    let p = plot_area(area, look);
    let top = usize::from(look.axes);
    if p.width < 4 || (p.height as usize) <= top || plot.to <= plot.from {
        return;
    }
    let (w, h) = (p.width as usize, p.height as usize);
    let mut c = Canvas::new(w, h, top);
    trace(&mut c, plot, look, t);
    if look.axes {
        for v in GUIDES {
            let y = c.dy(v);
            // A dot every other cell: a line to read across, faint enough
            // not to compete with the one that matters.
            for x in (0..w).step_by(2) {
                let i = c.at(x, y / 4);
                c.grid[i] |= bit(0, y % 4);
            }
        }
        marks(&mut c, plot, t);
        project(&mut c, plot, t);
    }
    paint(buf, p, t, &c, look, plot.cursor);
    if look.axes {
        axis(buf, area, p, t, &c);
        dates(buf, p, t, plot);
    }
}

/// A reset's letter and its colour, by how it came.
pub fn kind_mark(t: &Theme, kind: Cause) -> (&'static str, Color) {
    match kind {
        Cause::Weekly => ("W", t.text()),
        Cause::Monthly => ("M", t.text()),
        Cause::Scheduled => ("S", t.text()),
        Cause::Global => ("G", t.warn()),
        Cause::Banked => ("B", t.info()),
        Cause::Partial => ("P", t.info()),
        Cause::Reset => ("R", t.info()),
    }
}

/// The row over the chart: a mark over each reset, coloured by how it came,
/// or how many there are where several share a cell; then what each restore
/// gave back, where there is room for it to stand clear of the next mark.
fn marks(c: &mut Canvas, plot: &Plot, t: &Theme) {
    let mut cells: Vec<(usize, Vec<&Event>)> = Vec::new();
    for e in events_in(plot.series, plot.from, plot.to) {
        let x = column(plot.from, plot.to, c.w as u16, e.t) as usize;
        match cells.last_mut() {
            Some((at, here)) if *at == x => here.push(e),
            _ => cells.push((x, vec![e])),
        }
    }
    for (x, here) in &cells {
        let (glyph, color) = match here.as_slice() {
            [e] => kind_mark(t, e.cause),
            _ => ("", t.text()),
        };
        let count = char::from_digit(here.len() as u32, 10).unwrap_or('+');
        let glyph = glyph.chars().next().unwrap_or(count);
        c.text[*x] = Some((glyph, t.s(color).add_modifier(Modifier::BOLD)));
    }
    for (x, here) in &cells {
        if let [e] = here.as_slice() {
            if e.kind.within_a_window() {
                let gain = format!("+{:.0}", (e.before - e.after).max(0.0));
                c.label(x + 1, 0, &gain, t.s(t.info()));
            }
        }
    }
}

/// How strong the area is on row `y`: strongest under the 100% line, fading
/// toward the floor.
fn fill_amount(c: &Canvas, y: usize) -> f64 {
    let rows = (c.h - c.top).max(2) - 1;
    let k = (y.saturating_sub(c.top)) as f64 / rows as f64;
    0.34 - 0.16 * k
}

/// How strong its top edge is.
const EDGE: f64 = 0.85;

/// The top of the area in the cell its highest dot is in: a block up to the
/// middle of that dot, so it stands on the same scale as everything else.
fn edge(bits: u8) -> char {
    let row = (0..4)
        .find(|&r| bits & (bit(0, r) | bit(1, r)) != 0)
        .unwrap_or(3);
    ['▇', '▅', '▃', '▁'][row]
}

fn paint(buf: &mut Buffer, p: Rect, t: &Theme, c: &Canvas, look: Look, cursor: Option<Cursor>) {
    // The area: in each column of cells the line runs through, every cell
    // from the floor up to the highest one it reaches, in the colour of the
    // line's level there. A column in a gap has no line and stays clear.
    let crests: Vec<Option<(usize, f64)>> = (0..c.w)
        .map(|x| {
            (c.top..c.h)
                .find(|&y| c.line[c.at(x, y)] != 0)
                .map(|y| (y, c.peak[c.at(x, y)]))
        })
        .collect();
    let crossing = cursor.and_then(|k| Some((usize::from(k.x), c.dy(k.used?) / 4)));
    for y in 0..c.h {
        for x in 0..c.w {
            let i = c.at(x, y);
            let mut style = Style::default();
            let area = crests[x].filter(|&(crest, _)| look.fill && y >= crest);
            let under = area.filter(|&(crest, _)| y > crest);
            // Where colours cannot be mixed, a light shade stands for them.
            let fill = under.map(|(_, peak)| (peak, t.tint(tone(peak), fill_amount(c, y))));
            if let Some((_, Some(bg))) = fill {
                style = style.bg(bg);
            }
            let on_cursor = cursor.is_some_and(|k| usize::from(k.x) == x) && y >= c.top;
            if on_cursor {
                style = style.bg(t.raised());
            }
            let (ch, fg) = if crossing == Some((x, y)) {
                style = t.s_bold().add_modifier(Modifier::REVERSED);
                (CROSSING, None)
            } else if let Some((ch, s)) = c.text[i] {
                style = style.patch(s);
                (ch, None)
            } else if let Some(color) = c.drop[i] {
                ('│', Some(color))
            } else if c.gap[i] {
                style = style.add_modifier(Modifier::BOLD);
                (NO_READINGS.chars().next().unwrap_or('-'), Some(t.text()))
            } else if let Some((_, peak)) = area.filter(|&(crest, _)| y == crest) {
                let color = t.tint(tone(peak), EDGE);
                (edge(c.line[i]), Some(color.unwrap_or(level(t, peak))))
            } else if on_cursor {
                ('┊', Some(t.text()))
            } else if let Some((peak, None)) = fill {
                ('░', Some(level(t, peak)))
            } else if c.line[i] != 0 && !look.fill {
                (braille(c.line[i]), Some(level(t, c.peak[i])))
            } else if c.proj[i] != 0 {
                (braille(c.proj[i]), Some(t.accent()))
            } else if c.bridge[i] != 0 && !look.axes {
                (braille(c.bridge[i]), Some(t.faint()))
            } else if c.grid[i] != 0 {
                (braille(c.grid[i]), Some(t.track()))
            } else {
                (' ', None)
            };
            if let Some(fg) = fg {
                style = style.fg(fg);
            }
            let cell = &mut buf[(p.x + x as u16, p.y + y as u16)];
            cell.set_char(ch);
            cell.set_style(style);
        }
    }
}

fn braille(bits: u8) -> char {
    char::from_u32(0x2800 + bits as u32).unwrap_or(' ')
}

/// The percents at the right, level with their guide lines: the two where the
/// level turns in the colour it turns to. One whose row is taken is left out.
fn axis(buf: &mut Buffer, area: Rect, p: Rect, t: &Theme, c: &Canvas) {
    let x = p.x + p.width;
    let mut used = Vec::new();
    for v in GUIDES {
        let y = c.dy(v) / 4;
        if used.contains(&y) {
            continue;
        }
        used.push(y);
        let text = format!("{:>4}", format!("{v:.0}%"));
        let w = (area.x + area.width).saturating_sub(x + 1);
        let style = match tone(v) {
            Tone::Ok => t.s_dim(),
            _ if v >= 100.0 => t.s_dim(),
            turn => t.s(t.tone(turn)),
        };
        buf.set_stringn(x + 1, p.y + y as u16, &text, w as usize, style);
    }
}

/// A time the axis can name, and what it says.
type Tick = (DateTime<Utc>, String);

/// Hours within a day or two, a date at each midnight: the closest together
/// whose labels have room. `None` when only whole days have.
fn hour_ticks(plot: &Plot, per_cell: f64) -> Option<Vec<Tick>> {
    let room = if plot.clock_24h { 9.0 } else { 11.0 };
    let step = [1, 2, 3, 4, 6, 12]
        .into_iter()
        .find(|h| *h as f64 * 3600.0 / per_cell >= room)?;
    let (first, last) = (fmt::local_day(plot.from), fmt::local_day(plot.to));
    let mut out = Vec::new();
    for d in first.iter_days().take_while(|d| *d <= last) {
        for h in (0..24).step_by(step) {
            let Some(at) = fmt::at_hour(d, h) else {
                continue;
            };
            let text = match h {
                0 => fmt::day(d),
                _ => fmt::clock(at, plot.clock_24h),
            };
            out.push((at, text));
        }
    }
    out.reverse();
    Some(out)
}

/// Dates at local midnights, counted back from the window's last day so that
/// one is always named.
fn day_ticks(plot: &Plot, per_cell: f64) -> Vec<Tick> {
    // The smallest step whose labels stand nine cells apart.
    let step = [1, 2, 7, 14, 28, 56, 91, 182, 364]
        .into_iter()
        .find(|d| *d as f64 * 86_400.0 / per_cell >= 9.0)
        .unwrap_or(728);
    let first = fmt::local_day(plot.from);
    // A window that ends at midnight has none of the next day.
    let end = (plot.to - Duration::seconds(1)).max(plot.from);
    let mut d = fmt::local_day(plot.now.min(end));
    let mut out = Vec::new();
    while d >= first {
        out.push((fmt::midnight(d), fmt::day(d)));
        d -= Duration::days(step);
    }
    out
}

/// The times under the chart, as many as fit apart, newest first.
fn dates(buf: &mut Buffer, p: Rect, t: &Theme, plot: &Plot) {
    let y = p.y + p.height;
    let span = plot.to - plot.from;
    let per_cell = span.num_seconds().max(1) as f64 / p.width.max(1) as f64;
    let ticks = (span <= Duration::days(3))
        .then(|| hour_ticks(plot, per_cell))
        .flatten()
        .unwrap_or_else(|| day_ticks(plot, per_cell));
    let end = p.x + p.width;
    // The axis column beside the plot is blank on this row.
    let mut taken_until = end + 1;
    for (at, text) in ticks {
        if at < plot.from || at > plot.to {
            continue;
        }
        let n = width(&text) as u16;
        let x = p.x + column(plot.from, plot.to, p.width, at);
        // Centred on its time, inside the plot, clear of the next one.
        let left = x.saturating_sub(n / 2).min(end.saturating_sub(n)).max(p.x);
        if left + n + 1 > taken_until {
            continue;
        }
        buf.set_string(left, y, &text, t.s_dim());
        taken_until = left;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;
    use crate::usage::samples::WindowId;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn at(h: i64) -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap() + Duration::hours(h)
    }

    fn series(points: &[(i64, f64)]) -> Series {
        Series {
            window: WindowId {
                kind: WindowKind::Weekly,
                label: "weekly".into(),
                quota_group: None,
            },
            points: points
                .iter()
                .map(|&(h, used)| Point { t: at(h), used })
                .collect(),
            gaps: Vec::new(),
            events: Vec::new(),
            deadline: None,
            projection: None,
        }
    }

    fn theme() -> Theme {
        Theme::detect(true, "violet")
    }

    fn buffer(plot: &Plot, w: u16, h: u16, look: Look) -> Buffer {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| {
            let area = f.area();
            draw(f.buffer_mut(), area, &theme(), plot, look)
        })
        .unwrap();
        term.backend().buffer().clone()
    }

    fn render(plot: &Plot, w: u16, h: u16, look: Look) -> Vec<String> {
        let buf = buffer(plot, w, h, look);
        (0..h)
            .map(|y| (0..w).map(|x| buf[(x, y)].symbol().to_string()).collect())
            .collect()
    }

    fn dots_in(line: &str) -> usize {
        line.chars()
            .filter(|c| ('\u{2801}'..='\u{28ff}').contains(c))
            .count()
    }

    #[test]
    fn levels_turn_at_fifty_and_eighty() {
        assert_eq!(tone(49.9), Tone::Ok);
        assert_eq!(tone(50.0), Tone::Warn);
        assert_eq!(tone(79.9), Tone::Warn);
        assert_eq!(tone(80.0), Tone::Bad);
    }

    #[test]
    fn a_short_bar_is_always_its_width() {
        // No room: no bar, and no panic over where its mark goes.
        assert!(dots(&theme(), 50.0, 0, Some(50.0)).is_empty());
        let t = Theme::detect(true, "violet");
        for pct in [0.0, 0.4, 3.0, 50.0, 99.0, 100.0, 140.0] {
            let spans = dots(&t, pct, BAR, Some(40.0));
            let n: usize = spans.iter().map(|s| width(&s.content)).sum();
            assert_eq!(n, BAR, "{pct}");
        }
        let lit = |pct| {
            dots(&t, pct, BAR, None)
                .iter()
                .map(|s| s.content.matches('⁝').count())
                .sum::<usize>()
        };
        assert_eq!((lit(0.0), lit(0.4), lit(50.0), lit(100.0)), (0, 1, 8, 16));
    }

    #[test]
    fn a_gap_breaks_the_line() {
        let mut s = series(&[(0, 20.0), (1, 22.0), (2, 24.0), (30, 40.0), (31, 42.0)]);
        let plot = |s: &Series| {
            let p = Plot {
                forecast: None,
                series: s,
                from: at(0),
                to: at(32),
                now: at(32),
                cursor: None,
                clock_24h: true,
            };
            buffer(&p, 32, 4, SPARK)
        };
        let faint = theme().faint();
        // The cells of columns `xs` that hold dots, and their colours.
        let cells = |buf: &Buffer, xs: std::ops::Range<u16>| -> Vec<Color> {
            (0..4)
                .flat_map(|y| xs.clone().map(move |x| (x, y)))
                .filter(|&(x, y)| dots_in(buf[(x, y)].symbol()) > 0)
                .map(|(x, y)| buf[(x, y)].fg)
                .collect()
        };
        let middle = |buf: &Buffer| cells(buf, 6..24);
        let joined = middle(&plot(&s));
        assert!(
            joined.len() >= 18 && joined.iter().all(|&c| c != faint),
            "{joined:?}"
        );
        s.gaps.push((at(2), at(30)));
        // Across the gap only faint dots, a cell apart: no reading's colour.
        let broken = middle(&plot(&s));
        assert!(
            !broken.is_empty() && broken.iter().all(|&c| c == faint),
            "{broken:?}"
        );
        // A gap within a cell is too narrow to see: the line runs on.
        let mut s = series(&[(0, 20.0), (1, 22.0), (2, 24.0), (3, 26.0), (4, 28.0)]);
        let full = cells(&plot(&s), 0..32);
        assert!(full.iter().all(|&c| c != faint), "{full:?}");
        s.gaps.push((at(2), at(3)));
        assert_eq!(cells(&plot(&s), 0..32), full);
    }

    #[test]
    fn the_fill_runs_from_the_floor_up_to_the_line_and_leaves_a_gap_clear() {
        let t = theme();
        assert!(t.tint(Tone::Ok, 0.2).is_some(), "this theme paints a fill");
        let mut s = series(&[(0, 30.0), (1, 34.0), (2, 38.0), (3, 42.0)]);
        s.points
            .extend(series(&[(20, 60.0), (21, 64.0), (22, 70.0)]).points);
        s.gaps.push((at(3), at(20)));
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(24),
            now: at(24),
            cursor: None,
            clock_24h: true,
        };
        let (w, h) = (40, 14);
        let buf = buffer(&plot, w, h, FULL);
        let p = plot_area(Rect::new(0, 0, w, h), FULL);
        let (mut filled, mut clear, mut dashes) = (0, 0, 0);
        for x in p.x..p.x + p.width {
            let column: Vec<_> = (p.y + 1..p.y + p.height).map(|y| &buf[(x, y)]).collect();
            dashes += column.iter().filter(|c| c.symbol() == NO_READINGS).count();
            let crest = column.iter().position(|c| "▁▃▅▇".contains(c.symbol()));
            match crest {
                Some(crest) => {
                    filled += 1;
                    assert!(
                        column[..=crest].iter().all(|c| c.bg == Color::Reset),
                        "column {x}: nothing over the edge"
                    );
                    assert!(
                        column[crest + 1..].iter().all(|c| c.bg != Color::Reset),
                        "column {x}: the floor up to the edge"
                    );
                }
                None => {
                    clear += 1;
                    assert!(
                        column.iter().all(|c| c.bg == Color::Reset),
                        "column {x}: no line, no fill"
                    );
                }
            }
        }
        // The two runs of readings, and the gap between them.
        assert!(filled >= 4 && clear >= 10, "{filled} {clear}");
        // One dash for each column of the gap, and none elsewhere.
        assert!((20..=clear).contains(&dashes), "{dashes} of {clear}");
        // The colour follows the line's level: green under 50%, yellow above.
        let tint_at = |hour: i64| {
            let x = column(plot.from, plot.to, p.width, at(hour));
            (0..p.height)
                .map(|y| buf[(x, p.y + p.height - 1 - y)].bg)
                .next()
                .unwrap()
        };
        assert_eq!(tint_at(1), t.tint(Tone::Ok, fill_amount_floor()).unwrap());
        assert_eq!(
            tint_at(21),
            t.tint(Tone::Warn, fill_amount_floor()).unwrap()
        );
    }

    /// The fill's strength on the floor row of a 14-row chart.
    fn fill_amount_floor() -> f64 {
        let c = Canvas::new(1, 13, 1);
        fill_amount(&c, 12)
    }

    #[test]
    fn a_reset_drops_straight_down_in_one_column() {
        let mut s = series(&[(0, 10.0), (10, 95.0), (12, 2.0), (20, 10.0)]);
        s.events.push(data::Event {
            t: at(11),
            kind: ResetKind::Planned,
            cause: Cause::Weekly,
            before: 95.0,
            after: 2.0,
            unread: Duration::hours(1),
        });
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(20),
            now: at(20),
            cursor: None,
            clock_24h: true,
        };
        let rows = render(&plot, 26, 10, FULL);
        let text = rows.join("\n");
        // The drop's column has its rule on every value row it crosses.
        let w = plot_area(Rect::new(0, 0, 26, 10), FULL).width;
        let x = column(at(0), at(20), w, at(11)) as usize;
        let full = (1..9).all(|y| rows[y].chars().nth(x) == Some('│'));
        assert!(full, "{text}");
        // Its mark stands over it.
        assert_eq!(rows[0].chars().nth(x), Some('W'), "{text}");
        assert!(text.contains("100%") && text.contains("0%"), "{text}");
    }

    #[test]
    fn the_projection_runs_to_the_reset_and_says_where() {
        let mut s = series(&[(0, 5.0), (24, 30.0), (48, 50.0)]);
        s.deadline = Some(at(96));
        s.projection = Some(82.0);
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(96),
            now: at(48),
            cursor: None,
            clock_24h: true,
        };
        let text = render(&plot, 60, 12, FULL).join("\n");
        assert!(text.contains("~82% at reset"), "{text}");
        // The pace is on the readings' scale: its first dots stand no more
        // than a dot over the last of them, and it ends in one mark.
        assert_eq!(text.matches(LANDING).count(), 1, "{text}");
        // So short a way that it is all in the last reading's cell still has
        // its mark, in the cell after.
        let soon = Series {
            deadline: Some(at(49)),
            ..s.clone()
        };
        let plot = Plot {
            to: at(2000),
            series: &soon,
            ..plot
        };
        let text = render(&plot, 60, 12, FULL).join("\n");
        assert_eq!(text.matches(LANDING).count(), 1, "{text}");
    }

    #[test]
    fn the_pace_shows_on_a_day_with_no_reading_yet() {
        let s = Series {
            deadline: Some(at(60)),
            projection: Some(80.0),
            ..series(&[(0, 10.0), (40, 50.0)])
        };
        // Read last before the left edge; now is right after it.
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(42),
            to: at(66),
            now: at(43),
            cursor: None,
            clock_24h: true,
        };
        let text = render(&plot, 60, 12, FULL).join("\n");
        assert!(
            text.contains(LANDING) && text.contains("~80% at reset"),
            "{text}"
        );
        // A window that ended before now has none, nor does its readout.
        let past = Plot {
            now: at(67),
            ..plot
        };
        let text = render(&past, 60, 12, FULL).join("\n");
        assert!(!text.contains(LANDING), "{text}");
        assert_eq!(pace_in(&past, at(50)), None);
    }

    #[test]
    fn the_last_day_of_a_window_is_always_named() {
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 12, d).unwrap();
        let s = series(&[]);
        let plot = Plot {
            forecast: None,
            series: &s,
            from: fmt::midnight(day(1)),
            to: fmt::midnight(day(8)),
            now: fmt::midnight(day(14)),
            cursor: None,
            clock_24h: true,
        };
        for w in 30..120 {
            let rows = render(&plot, w, 10, FULL);
            let dates = rows.last().unwrap();
            assert!(dates.contains("7 Dec"), "{w}: {dates}");
            assert!(!dates.contains("8 Dec"), "{w}: {dates}");
        }
    }

    #[test]
    fn everything_stands_on_one_scale() {
        for h in [7, 10, 11, 14, 23] {
            let c = Canvas::new(1, h, 1);
            // Readings, the pace and the guide lines: the same dot row.
            assert_eq!(c.dy(100.0), 4, "{h}");
            assert_eq!(c.dy(0.0), 4 * h - 1, "{h}");
            let middle = (c.dy(100.0) + c.dy(0.0)) as f64 / 2.0;
            assert!((c.dy(50.0) as f64 - middle).abs() <= 1.0, "{h}");
        }
        // The edge of the area ends in the middle of its highest dot.
        assert_eq!(edge(bit(0, 0) | bit(0, 3)), '▇');
        assert_eq!(edge(bit(1, 1)), '▅');
        assert_eq!(edge(bit(0, 2)), '▃');
        assert_eq!(edge(bit(1, 3)), '▁');
    }

    #[test]
    fn the_shortest_gap_that_counts_takes_one_cell() {
        // Cells of four hours; readings every hour but for a stretch.
        let shown = |a: i64, b: i64| {
            let used: Vec<(i64, f64)> = (0..=80)
                .filter(|h| *h <= a || *h >= b)
                .map(|h| (h, h as f64))
                .collect();
            let mut s = series(&used);
            s.gaps.push((at(a), at(b)));
            (0..20)
                .filter(|x| gap_in(&s, at(x * 4), at(x * 4 + 4)).is_some())
                .count()
        };
        // Half a cell, wherever it falls: one cell, never none.
        for a in 8..16 {
            assert_eq!(shown(a, a + 2), 1, "{a}");
            assert_eq!(shown(a, a + 8), 2, "{a}");
        }
        // Less than that is too short to see.
        assert_eq!(shown(9, 10), 0);
    }

    #[test]
    fn resets_close_together_stay_countable() {
        let mut s = series(&[(0, 10.0), (100, 90.0)]);
        for (h, kind) in [
            (20, ResetKind::Restored),
            (50, ResetKind::Restored),
            (52, ResetKind::Restored),
            (80, ResetKind::Planned),
            (80, ResetKind::Restored),
        ] {
            s.events.push(data::Event {
                t: at(h),
                kind,
                cause: if kind == ResetKind::Planned {
                    Cause::Weekly
                } else {
                    Cause::Banked
                },
                before: 60.0,
                after: 20.0,
                unread: Duration::hours(1),
            });
        }
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(100),
            now: at(100),
            cursor: None,
            clock_24h: true,
        };
        let rows = render(&plot, 55, 10, FULL);
        // One alone says what it gave back; of two side by side only the one
        // with room; two in one cell are counted.
        assert_eq!(rows[0].matches("B+40").count(), 2, "{}", rows[0]);
        assert_eq!(rows[0].matches('B').count(), 3, "{}", rows[0]);
        assert!(
            rows[0].contains("BB+40") && rows[0].contains('2'),
            "{}",
            rows[0]
        );
    }

    #[test]
    fn the_crosshair_marks_its_column() {
        let s = series(&[(0, 5.0), (48, 50.0)]);
        let plot = Plot {
            forecast: None,
            series: &s,
            from: at(0),
            to: at(48),
            now: at(48),
            cursor: Some(Cursor {
                x: 8,
                used: Some(15.0),
            }),
            clock_24h: true,
        };
        let rows = render(&plot, 40, 10, FULL);
        let bars = rows
            .iter()
            .filter(|r| r.chars().nth(8) == Some('┊'))
            .count();
        assert!(bars >= 5, "{}", rows.join("\n"));
        // Where it meets the value, a mark of its own.
        let marks = |r: &&String| r.chars().nth(8) == Some(CROSSING);
        assert_eq!(rows.iter().filter(marks).count(), 1, "{}", rows.join("\n"));
    }

    #[test]
    fn one_reading_is_one_dot_and_nothing_breaks() {
        let s = series(&[(5, 40.0)]);
        for (w, h) in [(1, 1), (4, 1), (10, 3), (40, 12)] {
            let plot = Plot {
                forecast: None,
                series: &s,
                from: at(0),
                to: at(10),
                now: at(10),
                cursor: Some(Cursor { x: 5, used: None }),
                clock_24h: true,
            };
            for look in [FULL, SPARK] {
                render(&plot, w, h, look);
            }
        }
        let empty = series(&[]);
        let plot = Plot {
            forecast: None,
            series: &empty,
            from: at(0),
            to: at(10),
            now: at(10),
            cursor: None,
            clock_24h: true,
        };
        render(&plot, 40, 12, FULL);
    }
}
