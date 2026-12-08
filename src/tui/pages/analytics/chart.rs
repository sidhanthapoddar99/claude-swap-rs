//! Braille charts of how full an account's limit was over time: the big
//! chart of the % usage tab and the sparkline of each account under
//! Overview. Also the short `⁝` bar every table on the page uses.
//!
//! A braille cell holds 2×4 dots, so a chart `w` cells wide has `2w`
//! columns of time, and each row of text four rows of dots. Each column
//! draws its slice of time from the lowest reading in it to the highest,
//! joined to the column before unless a gap in the readings lies between
//! them that leaves a whole cell empty. So a reset is a straight drop, a
//! spike survives any zoom, and a stretch with no readings stays empty
//! instead of being made up, once it is wide enough to see: a night's gap
//! on a month's chart is a column or two, and breaking the line there would
//! only leave loose dots.

use chrono::{DateTime, Duration, Local, TimeZone, Utc};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;

use super::data::{self, Point, ResetKind, Series};
use super::fmt;
use crate::tui::theme::{Theme, Tone};
use crate::tui::widgets::width;

/// The width of the short bar in the tables: long enough to read, short
/// enough to leave the row room for what it says.
pub const BAR: usize = 16;
/// The y axis at the right: ` 100%`.
const AXIS: u16 = 5;
/// The values with a dotted line across the chart.
const GRID: [f64; 5] = [0.0, 25.0, 50.0, 75.0, 100.0];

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
    /// The left and right edges. The right edge is past `now` when the
    /// reset is ahead: the projection runs to it.
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    pub now: DateTime<Utc>,
    /// The time the crosshair stands at.
    pub cursor: Option<DateTime<Utc>>,
}

/// Which parts to draw: the big chart has them all, a sparkline only its
/// line.
#[derive(Debug, Clone, Copy)]
pub struct Look {
    /// The percent axis at the right, the dates under, the grid, and a row
    /// of headroom over 100% for the reset marks.
    pub axes: bool,
    /// The soft fill under the line.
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
    let span = (to - from).num_seconds().max(1) as f64;
    let at = (t - from).num_seconds() as f64 / span * w as f64;
    (at.floor().max(0.0) as u16).min(w.saturating_sub(1))
}

/// The time in the middle of cell column `x`, where a crosshair stands.
pub fn column_mid(from: DateTime<Utc>, to: DateTime<Utc>, w: u16, x: u16) -> DateTime<Utc> {
    let span = (to - from).num_milliseconds().max(1);
    let ms = span * (2 * x as i64 + 1) / (2 * w.max(1) as i64);
    from + Duration::milliseconds(ms)
}

/// The time at the right edge of cell column `x`: what a crosshair there
/// reads, the last reading in its slice of time.
/// When cell `x` starts: the end of the one before it.
pub fn column_start(from: DateTime<Utc>, to: DateTime<Utc>, w: u16, x: u16) -> DateTime<Utc> {
    match x.checked_sub(1) {
        Some(before) => column_end(from, to, w, before),
        None => from,
    }
}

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
    /// Rows of headroom over 100%, where the reset marks sit.
    top: usize,
    /// The line's dots, and the highest value each cell holds: its colour.
    line: Vec<u8>,
    peak: Vec<f64>,
    proj: Vec<u8>,
    /// Faint dots across a gap, from the last reading before to the first
    /// after.
    bridge: Vec<u8>,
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
        let (y0, y1) = (self.dy(a.max(b)), self.dy(a.min(b)));
        for y in y0..=y1 {
            let i = self.at(x / 2, y / 4);
            self.line[i] |= bit(x % 2, y % 4);
            self.peak[i] = self.peak[i].max(self.value(y));
        }
    }

    /// Write `s` from cell `x` on row `y` if every cell is free, with a
    /// free cell after it so two labels never run together.
    fn label(&mut self, x: usize, y: usize, s: &str, style: Style) -> bool {
        self.label_at(x, y, s, style, true)
    }

    fn label_at(&mut self, x: usize, y: usize, s: &str, style: Style, pad: bool) -> bool {
        let n = s.chars().count();
        if x + n > self.w || y >= self.h {
            return false;
        }
        let free = (x..x + n).all(|cx| {
            let i = self.at(cx, y);
            self.line[i] == 0 && self.text[i].is_none() && self.proj[i] == 0
        }) && (!pad || x + n == self.w || self.text[self.at(x + n, y)].is_none());
        if free {
            for (k, c) in s.chars().enumerate() {
                let i = self.at(x + k, y);
                self.text[i] = Some((c, style));
            }
        }
        free
    }
}

/// The readings with each reset's drop added as two readings at its time,
/// before and after, so the drop is straight down however the readings
/// around it fall.
fn readings(series: &Series) -> Vec<Point> {
    let mut out = series.points.clone();
    for e in &series.events {
        out.push(Point {
            t: e.t,
            used: e.before,
        });
        out.push(Point {
            t: e.t,
            used: e.after,
        });
    }
    // Stable: the drop's two readings keep their order.
    out.sort_by_key(|p| p.t);
    out
}

/// Draw the line of `plot` into the canvas.
fn trace(c: &mut Canvas, plot: &Plot) {
    let n = c.w * 2;
    let to = plot.now.min(plot.to);
    // The buckets run over the whole width; the ones past now stay empty.
    let points = readings(plot.series);
    let buckets = data::bucket(&points, plot.from, plot.to, n);
    let span = (plot.to - plot.from).num_milliseconds().max(1) as f64;
    let edge = |x: usize| plot.from + Duration::milliseconds((span * x as f64 / n as f64) as i64);
    // Two columns join unless a stretch with no readings lies between
    // that leaves a whole cell, two columns, empty.
    let joined = |a: usize, b: usize| {
        let (end_a, start_b) = (edge(a + 1), edge(b));
        b - a <= 2
            || !plot
                .series
                .gaps
                .iter()
                .any(|&(g0, g1)| g0 < start_b && g1 > end_a)
    };
    let mut prev: Option<(usize, f64)> = None;
    for (x, b) in buckets.iter().enumerate() {
        let Some((lo, hi, last)) = *b else { continue };
        if edge(x) > to {
            break;
        }
        let (mut bottom, mut top) = (lo, hi);
        if let Some((px, pv)) = prev.filter(|&(px, _)| joined(px, x)) {
            // A straight line over the columns with no reading of their
            // own, to where this column's readings start.
            let target = pv.clamp(lo, hi);
            let steps = x - px;
            let mut v0 = pv;
            for k in 1..steps {
                let v = pv + (target - pv) * k as f64 / steps as f64;
                c.vertical(px + k, v0, v);
                v0 = v;
            }
            bottom = bottom.min(v0);
            top = top.max(v0);
        } else if let Some((px, pv)) = prev {
            // Across a gap wide enough to see, faint dots from the last
            // reading before it to the first after: the eye can follow
            // the way, and nobody takes it for readings.
            let first = points
                .get(points.partition_point(|p| p.t < edge(x)))
                .map_or(pv, |p| p.used);
            let steps = x - px;
            for k in (1..steps).filter(|k| (px + k) % 2 == 0) {
                let y = c.dy(pv + (first - pv) * k as f64 / steps as f64);
                let i = c.at((px + k) / 2, y / 4);
                c.bridge[i] |= bit((px + k) % 2, y % 4);
            }
        }
        c.vertical(x, bottom, top);
        prev = Some((x, last));
    }
}

/// Where the pace lands, in the words the account selector uses: used up
/// already, runs out before the reset, or about how full at it.
pub fn pace_words(used: f64, goal: f64) -> (String, Tone) {
    if used >= 99.5 {
        ("used up".to_string(), Tone::Bad)
    } else if goal >= 100.0 {
        ("runs out before the reset".to_string(), Tone::Bad)
    } else {
        (format!("~{goal:.0}% at reset"), tone(goal))
    }
}

/// The dotted line from the last reading to the reset, toward where the
/// pace lands, never over 100%: a limit cannot go past full. Returns the
/// cell its label goes after, the last reading and the projection.
fn project(c: &mut Canvas, plot: &Plot) -> Option<(usize, usize, f64, f64)> {
    let s = plot.series;
    let (deadline, goal) = (s.deadline?, s.projection?);
    let last = s.points.last()?;
    if deadline <= plot.now || last.t < plot.from {
        return None;
    }
    let n = c.w * 2;
    let span = (plot.to - plot.from).num_milliseconds().max(1) as f64;
    let at = |t: DateTime<Utc>| (t - plot.from).num_milliseconds() as f64 / span * n as f64;
    let dx = |t: DateTime<Utc>| (at(t).max(0.0) as usize).min(n - 1);
    // However short the way to the reset is at this zoom, the label says
    // where it lands.
    let (x0, x1) = (dx(last.t), dx(deadline.min(plot.to)).max(dx(last.t)));
    // A straight line to the reset; cut at the right edge when the reset
    // lies past it.
    let run = (at(deadline) - x0 as f64).max(1.0);
    let reach = |x: usize| (last.used + (goal - last.used) * (x - x0) as f64 / run).min(100.0);
    for x in (x0 + 1..=x1).filter(|x| x % 2 == 0) {
        let y = c.dy(reach(x));
        let i = c.at(x / 2, y / 4);
        c.proj[i] |= bit(x % 2, y % 4);
    }
    let end = reach(x1);
    Some((x1 / 2, c.dy(end) / 4, last.used, goal))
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
    if look.axes {
        for v in GRID {
            let y = c.dy(v);
            // A dot every other cell: a line to read across, faint enough
            // not to compete with the one that matters.
            for x in (0..w).step_by(2) {
                let i = c.at(x, y / 4);
                c.grid[i] |= bit(0, y % 4);
            }
        }
    }
    trace(&mut c, plot);
    let projected = if look.axes {
        project(&mut c, plot)
    } else {
        None
    };
    if look.axes {
        marks(&mut c, plot, t);
        if let Some((x, y, used, goal)) = projected {
            let (text, tone) = pace_words(used, goal);
            let style = Style::default().fg(t.tone(tone));
            // Over the end of the dotted line, else under it.
            let x = (x + 1).saturating_sub(width(&text));
            if !(y > 0 && c.label(x, y - 1, &text, style)) {
                c.label(x, y + 1, &text, style);
            }
        }
    }
    let cursor = plot
        .cursor
        .map(|at| column(plot.from, plot.to, p.width, at) as usize);
    paint(buf, p, t, &c, plot, look, cursor);
    if look.axes {
        axis(buf, area, p, t, &c);
        dates(buf, p, t, plot);
    }
}

/// The marks at the top of each drop, coloured by how the reset came, and
/// a word beside each where there is room.
fn marks(c: &mut Canvas, plot: &Plot, t: &Theme) {
    // The marks first, every one; then the words, so a word never ends
    // against the next mark.
    let mut words = Vec::new();
    for e in &plot.series.events {
        if e.t < plot.from || e.t > plot.to {
            continue;
        }
        let x = column(plot.from, plot.to, c.w as u16, e.t) as usize;
        let y = (c.dy(e.before) / 4).saturating_sub(1);
        let (glyph, style, word) = match e.kind {
            ResetKind::Planned => ('▼', t.s_dim(), "planned".to_string()),
            ResetKind::Early => ('▼', t.s(t.warn()), "early".to_string()),
            ResetKind::Restored => (
                '▽',
                t.s(t.info()),
                format!("+{:.0}", (e.before - e.after).max(0.0)),
            ),
        };
        let i = c.at(x, y);
        if c.text[i].is_some() {
            continue;
        }
        c.text[i] = Some((glyph, style.add_modifier(Modifier::BOLD)));
        words.push((x, y, word, style));
    }
    for (x, y, word, style) in words {
        let n = width(&word);
        // Left of the mark, it sits against the mark it names; it still
        // keeps clear of whatever is before it.
        if !c.label(x + 1, y, &word, style) && x > n && c.text[c.at(x - n - 1, y)].is_none() {
            c.label_at(x - n, y, &word, style, false);
        }
    }
}

/// How strong the fill is on row `y`: strongest under the 100% line,
/// fading toward the floor. `crest` is the cell the line runs through.
fn fill_amount(c: &Canvas, y: usize, crest: bool) -> f64 {
    let rows = (c.h - c.top).max(2) - 1;
    let k = (y.saturating_sub(c.top)) as f64 / rows as f64;
    let amount = 0.26 - 0.18 * k;
    if crest {
        amount * CREST
    } else {
        amount
    }
}

/// How much of the fill the line's own cell takes.
const CREST: f64 = 0.55;

fn paint(
    buf: &mut Buffer,
    p: Rect,
    t: &Theme,
    c: &Canvas,
    plot: &Plot,
    look: Look,
    cursor: Option<usize>,
) {
    let goal = plot.series.projection.unwrap_or(0.0);
    // The fill: in each column of cells the line runs through, every cell
    // from the floor up to the highest one it reaches, so its dots sit on
    // the area; a column in a gap has no line and stays clear. Each column
    // takes the colour of the line's level there.
    let crests: Vec<Option<(usize, f64)>> = (0..c.w)
        .map(|x| {
            (c.top..c.h)
                .find(|&y| c.line[c.at(x, y)] != 0)
                .map(|y| (y, c.peak[c.at(x, y)]))
        })
        .collect();
    for y in 0..c.h {
        for x in 0..c.w {
            let i = c.at(x, y);
            let mut style = Style::default();
            if let Some((crest, peak)) = crests[x].filter(|&(crest, _)| look.fill && y >= crest) {
                if let Some(bg) = t.tint(tone(peak), fill_amount(c, y, y == crest)) {
                    style = style.bg(bg);
                }
            }
            let on_cursor = cursor == Some(x) && y >= c.top;
            let (ch, fg) = if let Some((ch, s)) = c.text[i] {
                style = style.patch(s);
                (ch, None)
            } else if c.line[i] != 0 {
                if on_cursor {
                    style = style.bg(t.raised());
                }
                let bits = c.line[i] | c.proj[i];
                (braille(bits), Some(level(t, c.peak[i])))
            } else if c.proj[i] != 0 {
                (braille(c.proj[i]), Some(level(t, goal.min(100.0))))
            } else if c.bridge[i] != 0 {
                (braille(c.bridge[i]), Some(t.faint()))
            } else if on_cursor {
                ('│', Some(t.dim()))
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

/// The percents at the right, level with their grid lines.
fn axis(buf: &mut Buffer, area: Rect, p: Rect, t: &Theme, c: &Canvas) {
    let x = p.x + p.width;
    let mut used = Vec::new();
    for v in GRID.iter().rev() {
        let y = c.dy(*v) / 4;
        if used.contains(&y) {
            continue;
        }
        used.push(y);
        let text = format!("{:>4}", format!("{v:.0}%"));
        let w = (area.x + area.width).saturating_sub(x + 1);
        buf.set_stringn(x + 1, p.y + y as u16, &text, w as usize, t.s_faint());
    }
}

/// The dates under the chart, at local midnights, as many as fit apart.
fn dates(buf: &mut Buffer, p: Rect, t: &Theme, plot: &Plot) {
    let y = p.y + p.height;
    let span = plot.to - plot.from;
    let per_cell = span.num_seconds() as f64 / p.width.max(1) as f64;
    // The smallest step whose labels stand nine cells apart.
    let step = [1, 2, 7, 14, 28, 56, 91, 182, 364]
        .into_iter()
        .map(Duration::days)
        .find(|d| d.num_seconds() as f64 / per_cell >= 9.0)
        .unwrap_or(Duration::days(728));
    // Count back from today's midnight, so today is always labelled when
    // it is in view.
    let midnight = |t: DateTime<Utc>| {
        let d = fmt::local_day(t);
        Local
            .from_local_datetime(&d.and_hms_opt(0, 0, 0).unwrap_or_default())
            .earliest()
            .map(|l| l.with_timezone(&Utc))
            .unwrap_or(t)
    };
    let mut at = midnight(plot.now.min(plot.to));
    let mut taken_until = p.x + p.width;
    let mut labels = Vec::new();
    while at >= plot.from {
        if at <= plot.to {
            labels.push(at);
        }
        // Step in local days, so a change of clocks does not drift it.
        let back = fmt::local_day(at) - step;
        at = midnight(
            Local
                .from_local_datetime(&back.and_hms_opt(12, 0, 0).unwrap_or_default())
                .earliest()
                .map(|l| l.with_timezone(&Utc))
                .unwrap_or(at - step),
        );
    }
    for at in labels {
        let text = fmt::day(fmt::local_day(at));
        let n = width(&text) as u16;
        let x = p.x + column(plot.from, plot.to, p.width, at);
        // Centred on its midnight, inside the plot, clear of the next one.
        let left = x.saturating_sub(n / 2).max(p.x);
        if left + n + 1 > taken_until {
            continue;
        }
        buf.set_string(left, y, &text, t.s_faint());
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
                series: s,
                from: at(0),
                to: at(32),
                now: at(32),
                cursor: None,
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
            series: &s,
            from: at(0),
            to: at(24),
            now: at(24),
            cursor: None,
        };
        let (w, h) = (40, 14);
        let buf = buffer(&plot, w, h, FULL);
        let p = plot_area(Rect::new(0, 0, w, h), FULL);
        let (mut filled, mut clear) = (0, 0);
        for x in p.x..p.x + p.width {
            let column: Vec<_> = (p.y + 1..p.y + p.height).map(|y| &buf[(x, y)]).collect();
            // The line: dots in a level's colour, not the gap's or the grid's.
            let crest = column
                .iter()
                .position(|c| dots_in(c.symbol()) > 0 && c.fg != t.faint() && c.fg != t.track());
            match crest {
                Some(crest) => {
                    filled += 1;
                    assert!(
                        column[..crest].iter().all(|c| c.bg == Color::Reset),
                        "column {x}: nothing over the line"
                    );
                    assert!(
                        column[crest..].iter().all(|c| c.bg != Color::Reset),
                        "column {x}: the floor up to the line, the line's cell too"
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
        fill_amount(&c, 12, false)
    }

    #[test]
    fn a_reset_drops_straight_down_in_one_column() {
        let mut s = series(&[(0, 10.0), (10, 95.0), (12, 2.0), (20, 10.0)]);
        s.events.push(data::Event {
            t: at(11),
            kind: ResetKind::Planned,
            before: 95.0,
            after: 2.0,
        });
        let plot = Plot {
            series: &s,
            from: at(0),
            to: at(20),
            now: at(20),
            cursor: None,
        };
        let rows = render(&plot, 26, 10, FULL);
        let text = rows.join("\n");
        // The drop's column has a dot on every value row.
        let w = plot_area(Rect::new(0, 0, 26, 10), FULL).width;
        let x = column(at(0), at(20), w, at(11)) as usize;
        let full = (1..9).all(|y| {
            let c = rows[y].chars().nth(x).unwrap();
            ('\u{2801}'..='\u{28ff}').contains(&c)
        });
        assert!(full, "{text}");
        // Its mark sits over it, with the word if it fits.
        assert!(rows[0].contains('▼'), "{text}");
        assert!(text.contains("100%") && text.contains("0%"), "{text}");
    }

    #[test]
    fn the_projection_runs_to_the_reset_and_says_where() {
        let mut s = series(&[(0, 5.0), (24, 30.0), (48, 50.0)]);
        s.deadline = Some(at(96));
        s.projection = Some(82.0);
        let plot = Plot {
            series: &s,
            from: at(0),
            to: at(96),
            now: at(48),
            cursor: None,
        };
        let text = render(&plot, 60, 12, FULL).join("\n");
        assert!(text.contains("~82% at reset"), "{text}");
    }

    #[test]
    fn the_crosshair_marks_its_column() {
        let s = series(&[(0, 5.0), (48, 50.0)]);
        let plot = Plot {
            series: &s,
            from: at(0),
            to: at(48),
            now: at(48),
            cursor: Some(at(12)),
        };
        let rows = render(&plot, 40, 10, FULL);
        let x = column(at(0), at(48), 35, at(12)) as usize;
        let bars = rows
            .iter()
            .filter(|r| r.chars().nth(x) == Some('│'))
            .count();
        assert!(bars >= 5, "{}", rows.join("\n"));
    }

    #[test]
    fn one_reading_is_one_dot_and_nothing_breaks() {
        let s = series(&[(5, 40.0)]);
        for (w, h) in [(1, 1), (4, 1), (10, 3), (40, 12)] {
            let plot = Plot {
                series: &s,
                from: at(0),
                to: at(10),
                now: at(10),
                cursor: Some(at(5)),
            };
            for look in [FULL, SPARK] {
                render(&plot, w, h, look);
            }
        }
        let empty = series(&[]);
        let plot = Plot {
            series: &empty,
            from: at(0),
            to: at(10),
            now: at(10),
            cursor: None,
        };
        render(&plot, 40, 12, FULL);
    }
}
