//! % usage: how much of each limit went, over time.
//!
//! With an account picked, a chart of its percent used, drawn in braille
//! like a trading chart: the line coloured by level, each reset a straight
//! drop with a mark saying how it came, gaps in the readings left empty,
//! and a dotted line from now to where the pace lands at the reset. A
//! crosshair walks it with ←→. Under it, the account's cycles, newest
//! first: how full each got, what it gained, how it ended, what this
//! computer used in it and on which model.
//!
//! With Overview picked, every account on one time axis: a sparkline of
//! its percent, where it stands now, what a cycle averages, and how many
//! resets of each kind the range holds.

use chrono::{DateTime, Duration, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::chart::{self, Plot};
use super::data::{CycleRow, Data, Point, ResetKind, Series, Sum};
use super::{fmt, selector, Scope};
use crate::store::Account;
use crate::tui::app::{Action, App};
use crate::tui::pages::{dot, head, name_cell, paint_row, range_note, row_style};
use crate::tui::widgets::{self, card, card_note, fit, fit_right, width, Hits};

const GAP: usize = 2;
/// `28 Nov–30 Dec`.
const DATES: usize = 13;
const PCT: usize = 4;
const PEAK: usize = 4;
/// `312%`, `1250%`.
const GAINED: usize = 6;
/// `planned ↺12`.
const END: usize = 11;
const TOK: usize = 6;
const USD: usize = 7;
const PER: usize = 8;
const MODEL_MIN: usize = 12;
/// The narrowest a sparkline is worth drawing.
const SPARK_MIN: usize = 12;

/// How far back the chart looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Period {
    Week,
    #[default]
    Month,
    Quarter,
    All,
}

impl Period {
    pub const ALL: [Period; 4] = [Period::Week, Period::Month, Period::Quarter, Period::All];

    pub fn word(self) -> &'static str {
        match self {
            Period::Week => "1w",
            Period::Month => "4w",
            Period::Quarter => "12w",
            Period::All => "all",
        }
    }

    fn long(self) -> &'static str {
        match self {
            Period::Week => "last week",
            Period::Month => "last 4 weeks",
            Period::Quarter => "last 12 weeks",
            Period::All => "every reading",
        }
    }

    fn span(self) -> Option<Duration> {
        match self {
            Period::Week => Some(Duration::weeks(1)),
            Period::Month => Some(Duration::weeks(4)),
            Period::Quarter => Some(Duration::weeks(12)),
            Period::All => None,
        }
    }

    pub fn next(self) -> Period {
        let i = Period::ALL.iter().position(|p| *p == self).unwrap_or(0);
        Period::ALL[(i + 1) % Period::ALL.len()]
    }

    pub fn index(self) -> usize {
        Period::ALL.iter().position(|p| *p == self).unwrap_or(0)
    }
}

/// The left edge of the chart: the period back from now, or the first
/// reading of any of `keys` for all of them.
fn start(d: &Data, keys: &[String], period: Period, now: DateTime<Utc>) -> DateTime<Utc> {
    match period.span() {
        Some(span) => now - span,
        None => keys
            .iter()
            .filter_map(|k| d.history.get(k)?.series.points.first().map(|p| p.t))
            .min()
            .filter(|t| *t < now - Duration::hours(1))
            .unwrap_or(now - Duration::weeks(1)),
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, scope: &Scope) {
    let t = &app.theme;
    let state = &app.analytics;
    let words: Vec<&str> = Period::ALL.iter().map(|p| p.word()).collect();
    let cw = super::choices(
        f,
        (area.x + 1, area.y),
        app,
        hits,
        "r",
        &words,
        state.period.index(),
        Action::AnalyticsPeriod,
    );
    if scope.is_account() && area.width > cw + 30 {
        let keys = "←→ crosshair · Home End";
        let kw = width(keys) as u16;
        f.render_widget(
            Paragraph::new(Span::styled(keys, t.s_faint())),
            Rect::new(area.x + area.width - kw - 1, area.y, kw, 1),
        );
    }
    // A blank row under the chips, unless an account's chart and cycles
    // need it on a short screen.
    let gap = if scope.is_account() && area.height < 2 + CHART_MIN + TABLE_MIN {
        1
    } else {
        2
    };
    let body = Rect::new(
        area.x,
        area.y + gap,
        area.width,
        area.height.saturating_sub(gap),
    );
    let Some(d) = &state.data else {
        super::super::empty(
            f,
            body,
            app,
            "Reading the limits' history…",
            &["cswap keeps every reading of every account's limits."],
        );
        return;
    };
    match scope.acc {
        Some(acc) => account(f, body, app, hits, d, acc),
        None => every_account(f, body, app, hits, d),
    }
}

// ------------------------------------------------------------- one account

/// The chart's card at its smallest beside the cycles: ten rows inside.
const CHART_MIN: u16 = 12;
/// The cycles' card at its smallest: the column titles and three cycles.
const TABLE_MIN: u16 = 6;

fn account(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, d: &Data, acc: &Account) {
    let t = &app.theme;
    let state = &app.analytics;
    let key = acc.key();
    let now = Utc::now();
    let Some(history) = d.history.get(&key).filter(|h| !h.series.points.is_empty()) else {
        if let Some(e) = d.quotas.get(&key).and_then(|q| q.error.as_deref()) {
            if !e.contains("no recorded quota window") {
                super::super::empty(
                    f,
                    area,
                    app,
                    &format!("Could not read the readings of {}", acc.title()),
                    &[e, "Press R to try again."],
                );
                return;
            }
        }
        super::super::empty(
            f,
            area,
            app,
            &format!("No readings of {} yet", acc.title()),
            &[
                "cswap reads each account's limits every few minutes and keeps them.",
                "Turn on sampling in Settings › General, under Usage, then come back.",
            ],
        );
        return;
    };
    let from = start(d, std::slice::from_ref(&key), state.period, now);
    // The chart runs on to the reset, when it is ahead, so the projection
    // shows; never more than half as far ahead as it looks back.
    let to = match history.series.deadline {
        Some(at) if at > now => at.min(now + (now - from) / 2),
        _ => now,
    };
    let series = d.series(&key, from, now).unwrap_or_else(|_| Series {
        points: Vec::new(),
        gaps: Vec::new(),
        events: Vec::new(),
        ..history.series.clone()
    });
    let cycles = in_range(d, &key, state.period, from);

    // The chart takes three fifths, the cycles the rest, never fewer than
    // three of them; a screen too short for both keeps only the chart.
    let table_want = cycles.len() as u16 + 6;
    let chart_h = if area.height < CHART_MIN + TABLE_MIN {
        area.height
    } else {
        (area.height * 3 / 5)
            .max(area.height.saturating_sub(table_want))
            .clamp(CHART_MIN, area.height - TABLE_MIN)
    };
    let top = Rect::new(area.x, area.y, area.width, chart_h);
    let inner = card(f, top, &chart_title(acc, now), t, None);
    if inner.height < 2 || inner.width < 20 {
        return;
    }
    // Axes, grid and marks need four rows of values; a shorter card draws
    // the line alone, every row of it, over what it reads.
    let full = inner.height >= 7;
    let look = if full { chart::FULL } else { chart::SPARK };
    let lines_under = if full && inner.height >= 9 { 2 } else { 1 };
    let chart_rect = Rect::new(
        inner.x + 1,
        inner.y,
        inner.width.saturating_sub(1),
        inner.height - lines_under,
    );
    let plot_w = chart::plot_area(chart_rect, look).width;
    let now_x = chart::column(from, to, plot_w, now);
    state.reach.set(now_x);
    let cursor = state.cursor.map(|back| {
        let x = now_x.saturating_sub(back);
        chart::column_mid(from, to, plot_w, x)
    });
    let plot = Plot {
        series: &series,
        from,
        to,
        now,
        cursor,
    };
    chart::draw(f.buffer_mut(), chart_rect, t, &plot, look);
    // The pace line's colour, for the legend.
    let pace = series
        .projection
        .map_or(t.dim(), |goal| chart::level(t, goal.min(100.0)));
    card_note(
        f,
        top,
        Line::from(Span::styled(state.period.long(), t.s_faint())),
        t,
    );
    // What the crosshair stands on, then what the marks mean.
    // The crosshair's cell, from its start to its end.
    let at = cursor.map(|c| {
        let x = chart::column(from, to, plot_w, c);
        (
            chart::column_start(from, to, plot_w, x),
            chart::column_end(from, to, plot_w, x),
        )
    });
    let readout = readout(app, acc, &series, &cycles, at, now);
    let w = inner.width.saturating_sub(1) as usize;
    let y = chart_rect.y + chart_rect.height;
    f.render_widget(
        Paragraph::new(Line::from(widgets::clip(readout, w))),
        Rect::new(inner.x + 1, y, w as u16, 1),
    );
    if lines_under > 1 {
        f.render_widget(
            Paragraph::new(legend(app, w, Some(pace))),
            Rect::new(inner.x + 1, y + 1, w as u16, 1),
        );
    }

    let rest = Rect::new(area.x, area.y + chart_h, area.width, area.height - chart_h);
    if rest.height >= TABLE_MIN {
        let picked = at.and_then(|(_, end)| cycle_at(&cycles, end));
        table(f, rest, app, hits, &cycles, picked);
    }
}

/// The cycles the table lists: those reaching into the range, or every
/// one for all of them.
fn in_range<'a>(d: &'a Data, key: &str, period: Period, from: DateTime<Utc>) -> Vec<&'a CycleRow> {
    d.cycle_rows(key)
        .iter()
        .filter(|c| period == Period::All || c.end.is_none_or(|e| e > from))
        .collect()
}

/// `% used · weekly limit, all computers`.
fn chart_title(acc: &Account, now: DateTime<Utc>) -> String {
    let word = acc
        .snapshot()
        .and_then(super::data::followed)
        .map(selector::period_word);
    let limit = match word.as_deref() {
        Some("week") => "weekly limit".to_string(),
        Some("month") => "monthly limit".to_string(),
        Some("day") => "daily limit".to_string(),
        Some(w) if w != "–" => format!("{w} limit"),
        _ => "limit".to_string(),
    };
    let _ = now;
    format!("% used · {limit}, all computers")
}

/// The cycle a time falls in.
fn cycle_at<'a>(cycles: &[&'a CycleRow], at: DateTime<Utc>) -> Option<&'a CycleRow> {
    cycles
        .iter()
        .find(|c| c.start <= at && c.end.is_none_or(|e| at < e))
        .copied()
}

/// What the chart knows at a time.
enum Reading<'a> {
    /// The last reading at or before it.
    At(&'a Point),
    /// It falls in a stretch with no readings, from one to the other.
    Gap(DateTime<Utc>, DateTime<Utc>),
    /// It is before the first reading.
    Before,
}

/// What the chart shows in the cell from `start` to `end`, by the rule it
/// draws by: the cell's last reading when it has one; else a gap, when one
/// lies across the cell and the line breaks over it; else the reading the
/// line runs on from.
fn reading_in(series: &Series, start: DateTime<Utc>, end: DateTime<Utc>) -> Reading<'_> {
    let Some(p) = series.points.iter().rev().find(|p| p.t <= end) else {
        return Reading::Before;
    };
    if p.t >= start {
        return Reading::At(p);
    }
    match series.gaps.iter().find(|&&(g0, g1)| g0 < end && g1 > start) {
        Some(&(g0, g1)) => Reading::Gap(g0, g1),
        None => Reading::At(p),
    }
}

/// `Tue 1 Dec · 14:00 · 63% · cycle 26 Nov–3 Dec · 2 restores so far`, for
/// the crosshair's cell, from its start to its end, or, without one, the
/// latest reading.
fn readout(
    app: &App,
    acc: &Account,
    series: &Series,
    cycles: &[&CycleRow],
    at: Option<(DateTime<Utc>, DateTime<Utc>)>,
    now: DateTime<Utc>,
) -> Vec<Span<'static>> {
    let t = &app.theme;
    let clock = app.settings.clock_24h;
    let sep = || Span::styled(" · ", t.s_faint());
    let mut out = Vec::new();
    let (time, reading) = match at {
        None => {
            out.push(Span::styled("latest ", t.s_dim()));
            let Some(p) = series.points.last() else {
                out.push(Span::styled("no readings in this range", t.s_dim()));
                return out;
            };
            (p.t, Reading::At(p))
        }
        Some((start, end)) => {
            let end = end.min(now);
            (end, reading_in(series, start, end))
        }
    };
    match reading {
        Reading::At(p) => {
            out.push(Span::styled(crate::model::landing(p.t, clock), t.s_text()));
            out.push(sep());
            out.push(Span::styled(
                format!("{:.0}%", p.used),
                Style::default()
                    .fg(chart::level(t, p.used))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        gap => {
            out.push(Span::styled(crate::model::landing(time, clock), t.s_text()));
            out.push(sep());
            let text = match gap {
                Reading::Gap(a, b) => format!(
                    "no readings from {} to {}",
                    crate::model::landing(a, clock),
                    crate::model::landing(b, clock)
                ),
                _ => "no reading yet".to_string(),
            };
            out.push(Span::styled(text, t.s_faint()));
            return out;
        }
    }
    if let Some(c) = cycle_at(cycles, time) {
        out.push(sep());
        out.push(Span::styled(format!("cycle {}", dates(c)), t.s_dim()));
        let restores = c.restores_so_far(time);
        if restores > 0 {
            out.push(sep());
            let s = if restores == 1 { "" } else { "s" };
            out.push(Span::styled(
                format!("{restores} restore{s} so far"),
                t.s(t.info()),
            ));
        }
    }
    if at.is_none() && selector::stale(app, acc, now) {
        out.push(sep());
        out.push(Span::styled("stale · press u", t.s(t.warn())));
    }
    out
}

/// What the colours, and with `marks` the marks, mean: as much as fits.
/// `pace` is the colour of the dotted line to the reset; without one, the
/// chart has no marks either: the Overview's sparklines.
fn legend(app: &App, w: usize, pace: Option<Color>) -> Line<'static> {
    let t = &app.theme;
    let item = |glyph: &str, style: Style, text: &str| {
        vec![
            Span::styled(glyph.to_string(), style),
            Span::styled(format!(" {text}"), t.s_faint()),
        ]
    };
    // The three colours of the scale come and go together.
    let mut levels = item("━", t.s(t.ok()), "under 50%");
    levels.push(Span::raw("  "));
    levels.extend(item("━", t.s(t.warn()), "50–80%"));
    levels.push(Span::raw("  "));
    levels.extend(item("━", t.s(t.bad()), "80%+"));
    let shown_marks = [
        item("▼", t.s_dim(), "planned reset"),
        item("▼", t.s(t.warn()), "early reset"),
        item("▽", t.s(t.info()), "restored"),
    ];
    // The pace and a gap are both dotted: the colour tells them apart.
    let gaps = item("⠒⠒", t.s(t.faint()), "no readings");
    let join = |groups: Vec<Vec<Span<'static>>>| {
        let mut out = Vec::new();
        for (i, g) in groups.into_iter().enumerate() {
            if i > 0 {
                out.push(Span::raw("   "));
            }
            out.extend(g);
        }
        out
    };
    let mut all: Vec<Vec<Span<'static>>> = Vec::new();
    if let Some(pace) = pace {
        all.extend(shown_marks.iter().cloned());
        all.push(item("⠒⠒", t.s(pace), "pace to the reset"));
    }
    all.push(gaps);
    all.push(levels);
    // The marks matter most: then the pace, the gaps, then the colours.
    while all.len() > 1 {
        let line = join(all.clone());
        if widgets::line_width(&Line::from(line.clone())) <= w {
            return Line::from(line);
        }
        all.pop();
    }
    Line::from(join(all))
}

fn dates(c: &CycleRow) -> String {
    let day = |t: DateTime<Utc>| fmt::day(fmt::local_day(t));
    match c.end {
        Some(e) => format!("{}–{}", day(c.start), day(e)),
        None => format!("{}–now", day(c.start)),
    }
}

/// Column widths of the cycles table. A narrow table gives up the peak,
/// then the dollars per point, then half the bar, then the model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    pub bar: usize,
    pub peak: bool,
    pub per: bool,
    /// The top model takes every spare cell; zero leaves it out.
    pub model: usize,
}

impl Cols {
    pub fn new(w: usize) -> Cols {
        let fixed = |bar: usize, peak: bool, per: bool| {
            1 + DATES
                + GAP
                + if bar > 0 { bar + 1 } else { 0 }
                + PCT
                + if peak { GAP + PEAK } else { 0 }
                + GAP
                + GAINED
                + GAP
                + END
                + GAP
                + TOK
                + 1
                + USD
                + if per { GAP + PER } else { 0 }
        };
        let tries = [
            (chart::BAR, true, true),
            (chart::BAR, false, true),
            (chart::BAR, false, false),
            (chart::BAR / 2, false, false),
            (0, false, false),
        ];
        for (bar, peak, per) in tries {
            let used = fixed(bar, peak, per);
            if used + GAP + MODEL_MIN <= w {
                let model = w - used - GAP;
                return Cols {
                    bar,
                    peak,
                    per,
                    model,
                };
            }
        }
        let fits = |bar| fixed(bar, false, false) <= w;
        Cols {
            bar: if fits(chart::BAR / 2) {
                chart::BAR / 2
            } else {
                0
            },
            peak: false,
            per: false,
            model: 0,
        }
    }

    fn used_w(&self) -> usize {
        if self.bar > 0 {
            self.bar + 1 + PCT
        } else {
            PCT
        }
    }

    fn account_w(&self) -> usize {
        self.used_w() + if self.peak { GAP + PEAK } else { 0 } + GAP + GAINED + GAP + END
    }

    fn computer_w(&self) -> usize {
        TOK + 1
            + USD
            + if self.per { GAP + PER } else { 0 }
            + if self.model > 0 { GAP + self.model } else { 0 }
    }

    #[cfg(test)]
    pub fn width(&self) -> usize {
        1 + DATES + GAP + self.account_w() + GAP + self.computer_w()
    }
}

fn header(app: &App, c: &Cols) -> [Line<'static>; 2] {
    let t = &app.theme;
    let mut top = vec![Span::raw(" ".repeat(1 + DATES + GAP))];
    top.extend(fmt::group_head(t, &fmt::ACCOUNT_HEAD, c.account_w()));
    top.push(Span::raw(" ".repeat(GAP)));
    top.extend(fmt::group_head(t, &fmt::COMPUTER_HEAD, c.computer_w()));
    let mut names = vec![Span::raw(" "), head(t, "CYCLE", DATES + GAP)];
    names.push(head(t, "USED", c.used_w()));
    if c.peak {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("PEAK", PEAK), PEAK));
    }
    names.push(Span::raw(" ".repeat(GAP)));
    names.push(head(t, &fit_right("GAINED", GAINED), GAINED + GAP));
    names.push(head(t, "END", END + GAP));
    names.push(head(t, &fit_right("TOKENS", TOK), TOK + 1));
    names.push(head(t, &fit_right("VALUE", USD), USD));
    if c.per {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("$ PER 1%", PER), PER));
    }
    if c.model > 0 {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, "TOP MODEL", c.model));
    }
    [Line::from(top), Line::from(names)]
}

/// A model's name without what every name of its maker says.
fn short_model(model: &str) -> String {
    let name = model.strip_prefix("claude-").unwrap_or(model);
    // A date stamp at the end: `-20250929`.
    match name.rsplit_once('-') {
        Some((head, tail)) if tail.len() == 8 && tail.chars().all(|c| c.is_ascii_digit()) => {
            head.to_string()
        }
        _ => name.to_string(),
    }
}

/// The models that took most of the cycle's tokens, as many as fit.
fn models(app: &App, c: &CycleRow, w: usize) -> Vec<Span<'static>> {
    let t = &app.theme;
    let total = c.tokens.as_ref().map_or(0, |s| s.tokens);
    if c.models.is_empty() || total == 0 {
        let text = match &c.tokens {
            Some(_) => "–",
            None if app.analytics.loading => "…",
            None => "–",
        };
        return vec![Span::styled(fit(text, w), t.s_faint())];
    }
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut used = 0;
    for (i, m) in c.models.iter().enumerate() {
        let share = m.tokens as f64 / total as f64 * 100.0;
        let pct = if share < 1.0 {
            "<1%".to_string()
        } else {
            format!("{share:.0}%")
        };
        let name = short_model(&m.model);
        let sep = if i == 0 { "" } else { " · " };
        let need = width(sep) + width(&name) + 1 + width(&pct);
        if i > 0 && used + need > w {
            break;
        }
        if i == 0 && need > w {
            // One name, cut to leave its share showing.
            let room = w.saturating_sub(width(&pct) + 1);
            out.push(Span::styled(fit(&name, room), t.s_text()));
            out.push(Span::styled(format!(" {pct}"), t.s_dim()));
            used = w;
            break;
        }
        out.push(Span::styled(sep.to_string(), t.s_faint()));
        let style = if i == 0 { t.s_text() } else { t.s_dim() };
        out.push(Span::styled(name, style));
        out.push(Span::styled(format!(" {pct}"), t.s_dim()));
        used += need;
    }
    out.push(Span::raw(" ".repeat(w.saturating_sub(used))));
    out
}

fn line(app: &App, row: &CycleRow, c: &Cols, picked: bool) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, picked);
    let open = row.end.is_none();
    let mut spans = vec![
        mark,
        Span::styled(
            fit(&dates(row), DATES),
            if open { t.s_bold() } else { t.s_text() },
        ),
        Span::raw(" ".repeat(GAP)),
    ];
    match row.used_at_end {
        Some(used) => {
            if c.bar > 0 {
                spans.extend(chart::dots(t, used, c.bar, None));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                format!("{:>3.0}%", used.clamp(0.0, 999.0)),
                Style::default()
                    .fg(chart::level(t, used))
                    .add_modifier(Modifier::BOLD),
            ));
        }
        None => spans.push(Span::styled(fit_right("?", c.used_w()), t.s_faint())),
    }
    if c.peak {
        spans.push(Span::raw(" ".repeat(GAP)));
        let peak = row.peak.map_or("–".to_string(), |p| format!("{p:.0}%"));
        spans.push(Span::styled(fit_right(&peak, PEAK), t.s_dim()));
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    // More than a whole cycle's worth: what the restores gave.
    let gained = if row.readings == 0 {
        Span::styled(fit_right("–", GAINED), t.s_faint())
    } else if row.gained > 100.5 {
        Span::styled(
            fit_right(&format!("{:.0}%", row.gained), GAINED),
            t.s(t.info()).add_modifier(Modifier::BOLD),
        )
    } else {
        Span::styled(
            fit_right(&format!("{:.0}%", row.gained), GAINED),
            t.s_text(),
        )
    };
    spans.push(gained);
    spans.push(Span::raw(" ".repeat(GAP)));
    let (word, style) = match row.end_kind {
        _ if open => ("now", t.s(t.info())),
        Some(ResetKind::Planned) => ("planned", t.s_dim()),
        Some(ResetKind::Early) => ("early", t.s(t.warn()).add_modifier(Modifier::BOLD)),
        Some(ResetKind::Restored) | None => ("–", t.s_faint()),
    };
    let restores = if row.restores > 0 {
        format!(" ↺{}", row.restores)
    } else {
        String::new()
    };
    spans.push(Span::styled(word.to_string(), style));
    spans.push(Span::styled(restores.clone(), t.s(t.info())));
    spans.push(Span::raw(
        " ".repeat(END.saturating_sub(width(word) + width(&restores))),
    ));
    spans.push(Span::raw(" ".repeat(GAP)));
    spans.extend(computer(app, row, c));
    if c.model > 0 {
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.extend(models(app, row, c.model));
    }
    Line::from(spans)
}

/// This computer's tokens, value and dollars per point gained. A dash for
/// unknown, `0` and `$0.00` for known to be nothing, `…` while loading.
fn computer(app: &App, row: &CycleRow, c: &Cols) -> Vec<Span<'static>> {
    let t = &app.theme;
    let cells = |tok: &str, usd: &str, per: &str| {
        let mut out = vec![
            Span::styled(fit_right(tok, TOK), t.s_faint()),
            Span::raw(" "),
            Span::styled(fit_right(usd, USD), t.s_faint()),
        ];
        if c.per {
            out.push(Span::raw(" ".repeat(GAP)));
            out.push(Span::styled(fit_right(per, PER), t.s_faint()));
        }
        out
    };
    match &row.tokens {
        Some(s) if s.tokens > 0 => {
            let mut out = vec![
                fmt::tokens_cell(t, s.tokens, TOK),
                Span::raw(" "),
                fmt::money(t, s, USD),
            ];
            if c.per {
                out.push(Span::raw(" ".repeat(GAP)));
                let per = per_point(s, row.gained);
                let style = if per == "?" {
                    t.s(t.warn())
                } else {
                    t.s_text()
                };
                out.push(Span::styled(fit_right(&per, PER), style));
            }
            out
        }
        Some(_) => cells("0", "$0.00", "–"),
        None if app.analytics.loading => cells("…", "…", "…"),
        None => cells("–", "–", "–"),
    }
}

/// What one point gained bought: the value over the points gained. Part
/// of it unpriced: the floor, with `+`.
fn per_point(s: &Sum, gained: f64) -> String {
    if gained < 1.0 {
        return "–".to_string();
    }
    match s.dollars() {
        Some(v) => fmt::dollars(Some(v / gained)),
        None if s.priced > 0.0 => fmt::floor(s.priced / gained, PER),
        None => "?".to_string(),
    }
}

fn table(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    cycles: &[&CycleRow],
    picked: Option<&CycleRow>,
) {
    let t = &app.theme;
    // Three cycles come first: then the group titles over the columns,
    // then one line of notes under the card, then two.
    let notes_h = match area.height {
        h if h >= 10 => 2,
        h if h >= 8 => 1,
        _ => 0,
    };
    let card_area = Rect::new(area.x, area.y, area.width, area.height - notes_h);
    let inner = card(f, card_area, "Cycles, newest first", t, None);
    if inner.height < 2 {
        return;
    }
    let c = Cols::new(inner.width as usize);
    let head = header(app, &c);
    let head: Vec<Line> = if inner.height >= 5 {
        head.to_vec()
    } else {
        head[1..].to_vec()
    };
    let head_h = head.len() as u16;
    f.render_widget(
        Paragraph::new(head),
        Rect::new(inner.x, inner.y, inner.width, head_h),
    );
    let room = (inner.height - head_h) as usize;
    let first = app.analytics.cycles.min(cycles.len().saturating_sub(room));
    for (k, row) in cycles.iter().skip(first).take(room).enumerate() {
        let is_picked = picked.is_some_and(|p| std::ptr::eq(p, *row));
        let rect = Rect::new(inner.x, inner.y + head_h + k as u16, inner.width, 1);
        let (_, style) = row_style(app, is_picked);
        paint_row(f, rect, style);
        f.render_widget(Paragraph::new(line(app, row, &c, is_picked)), rect);
        let _ = &hits;
    }
    if cycles.len() > room {
        range_note(
            f,
            card_area,
            app,
            first + 1,
            (first + room).min(cycles.len()),
            cycles.len(),
        );
    }
    let w = area.width.saturating_sub(1) as usize;
    // What GAINED and $ PER 1% mean, the second only when it is shown.
    let gained = [
        " GAINED adds up every rise in a cycle, so restores can take it past 100%; with readings missing it is the least it was.",
        " GAINED adds up every rise, past 100% with restores; at least that, if readings are missing.",
    ];
    let per = " $ PER 1% is this computer's value for each point gained.";
    let notes: Vec<&str> = if notes_h == 2 {
        let first = gained
            .into_iter()
            .find(|l| width(l) <= w)
            .unwrap_or(gained[1]);
        if c.per {
            vec![first, per]
        } else {
            vec![first]
        }
    } else if c.per {
        vec![" GAINED: every rise added up, at least · $ PER 1%: value per point gained."]
    } else {
        vec![" GAINED: every rise in the cycle added up; at least that, with readings missing."]
    };
    let lines: Vec<Line> = notes
        .into_iter()
        .take(notes_h as usize)
        .map(|n| Line::from(Span::styled(widgets::truncate(n, w), t.s_faint())))
        .collect();
    f.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x, card_area.y + card_area.height, area.width, notes_h),
    );
}

/// How many cycles the picked account lists, for scrolling.
pub fn rows_len(app: &App) -> usize {
    let Some(d) = &app.analytics.data else {
        return 0;
    };
    match selector::account(app, app.row()) {
        Some(acc) => {
            let key = acc.key();
            let now = Utc::now();
            let period = app.analytics.period;
            let from = start(d, std::slice::from_ref(&key), period, now);
            in_range(d, &key, period, from).len()
        }
        None => app.reg.accounts.len(),
    }
}

// ------------------------------------------------------------ every account

/// The Overview columns: the name, the sparkline taking the rest, then
/// the numbers. A narrow table writes the resets as `2▼ 1▼ 3▽`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wide {
    name: usize,
    spark: usize,
    averages: bool,
    /// The resets as three columns, else one short one.
    resets: bool,
}

const LEAD: usize = 3;
const NOW: usize = 4;
const AT_END: usize = 6;
const GAIN: usize = 6;
const PLANNED: usize = 7;
const EARLY: usize = 5;
const RESTORED: usize = 8;
const RESETS_SHORT: usize = 10;

impl Wide {
    fn new(w: usize, longest: usize) -> Wide {
        let name = longest.clamp(8, 18);
        let fixed = |name: usize, averages: bool, resets: bool| {
            LEAD + name
                + GAP
                + GAP
                + NOW
                + if averages {
                    GAP + AT_END + GAP + GAIN
                } else {
                    0
                }
                + GAP
                + if resets {
                    PLANNED + GAP + EARLY + GAP + RESTORED
                } else {
                    RESETS_SHORT
                }
        };
        for (averages, resets) in [(true, true), (true, false), (false, false)] {
            for name in [name, name.min(10)] {
                if let Some(spark) = w.checked_sub(fixed(name, averages, resets)) {
                    if spark >= SPARK_MIN {
                        return Wide {
                            name,
                            spark,
                            averages,
                            resets,
                        };
                    }
                }
            }
        }
        let name = name.min(10);
        Wide {
            name,
            spark: w.saturating_sub(fixed(name, false, false)),
            averages: false,
            resets: false,
        }
    }

    fn numbers_x(&self) -> usize {
        LEAD + self.name + GAP + self.spark + GAP
    }
}

/// One account's numbers over the range.
struct Brief {
    series: Option<Series>,
    at_end: Option<f64>,
    gained: Option<f64>,
    resets: [usize; 3],
}

fn brief(d: &Data, key: &str, from: DateTime<Utc>, now: DateTime<Utc>) -> Brief {
    let series = d
        .history
        .get(key)
        .filter(|h| !h.series.points.is_empty())
        .and_then(|_| d.series(key, from, now).ok());
    let closed: Vec<&CycleRow> = d
        .cycle_rows(key)
        .iter()
        .filter(|c| c.end.is_some_and(|e| e > from))
        .collect();
    let mean = |v: Vec<f64>| (!v.is_empty()).then(|| v.iter().sum::<f64>() / v.len() as f64);
    let at_end = mean(closed.iter().filter_map(|c| c.used_at_end).collect());
    let gained = mean(
        closed
            .iter()
            .filter(|c| c.readings > 0)
            .map(|c| c.gained)
            .collect(),
    );
    let mut resets = [0; 3];
    for e in series.iter().flat_map(|s| &s.events) {
        resets[match e.kind {
            ResetKind::Planned => 0,
            ResetKind::Early => 1,
            ResetKind::Restored => 2,
        }] += 1;
    }
    Brief {
        series,
        at_end,
        gained,
        resets,
    }
}

fn every_account(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, d: &Data) {
    let t = &app.theme;
    let state = &app.analytics;
    let now = Utc::now();
    let accounts = &app.reg.accounts;
    let keys: Vec<String> = accounts.iter().map(Account::key).collect();
    let from = start(d, &keys, state.period, now);
    let briefs: Vec<Brief> = keys.iter().map(|k| brief(d, k, from, now)).collect();
    let unsampled = briefs.iter().filter(|b| b.series.is_none()).count();

    let notes_h: u16 = if area.height >= 12 { 2 } else { 0 };
    // As tall as its rows, two each when the room allows.
    let n = accounts.len() as u16;
    let want = 2 + 2 + 2 * n;
    let card_h = want
        .min(area.height - notes_h)
        .max((2 + 2 + n).min(area.height - notes_h));
    let card_area = Rect::new(area.x, area.y, area.width, card_h);
    let inner = card(f, card_area, "% used · every account", t, None);
    card_note(
        f,
        card_area,
        Line::from(Span::styled(state.period.long(), t.s_faint())),
        t,
    );
    if inner.height < 3 || inner.width < 30 {
        return;
    }
    // The agent's name sits under the account's, in the same column.
    let longest = accounts
        .iter()
        .map(|a| width(&a.title()).max(width(a.harness.name())))
        .max()
        .unwrap_or(8);
    let c = Wide::new(inner.width as usize, longest);
    f.render_widget(
        Paragraph::new(overview_header(app, &c).to_vec()),
        Rect::new(inner.x, inner.y, inner.width, 2),
    );
    let room = inner.height.saturating_sub(2) as usize;
    // Two rows each when they all fit, so the lines have eight levels.
    let tall = 2 * accounts.len() <= room;
    let each = if tall { 2 } else { 1 };
    let shown = (room / each).min(accounts.len());
    let first = state.cycles.min(accounts.len().saturating_sub(shown));
    for (k, (i, acc)) in accounts
        .iter()
        .enumerate()
        .skip(first)
        .take(shown)
        .enumerate()
    {
        let y = inner.y + 2 + (k * each) as u16;
        let rect = Rect::new(inner.x, y, inner.width, each as u16);
        hits.add(rect, Action::AnalyticsAccount(i + 1));
        overview_row(f, rect, app, acc, &briefs[i], &c, from, now);
    }
    if accounts.len() > shown {
        range_note(f, card_area, app, first + 1, first + shown, accounts.len());
    }
    if notes_h > 0 {
        let w = area.width.saturating_sub(1) as usize;
        let mut lines = vec![Line::from(widgets::clip(
            {
                let lead = " Pick an account above for its chart and cycles.   ";
                let mut s = vec![Span::styled(lead, t.s_faint())];
                s.extend(legend(app, w.saturating_sub(width(lead)), None).spans);
                s
            },
            w,
        ))];
        if unsampled > 0 {
            let s = if unsampled == 1 { "" } else { "s" };
            lines.push(Line::from(Span::styled(
                widgets::truncate(
                    &format!(" No readings for {unsampled} account{s}: turn on sampling in Settings › General, under Usage."),
                    w,
                ),
                t.s_faint(),
            )));
        }
        f.render_widget(
            Paragraph::new(lines),
            Rect::new(area.x, card_area.y + card_area.height, area.width, notes_h),
        );
    }
}

fn overview_header(app: &App, c: &Wide) -> [Line<'static>; 2] {
    let t = &app.theme;
    let mut top = vec![Span::raw(" ".repeat(c.numbers_x() + NOW))];
    let mut names = vec![
        Span::raw(" ".repeat(LEAD)),
        head(t, "ACCOUNT", c.name + GAP),
        head(t, "% USED OVER TIME", c.spark + GAP),
        head(t, &fit_right("NOW", NOW), NOW),
    ];
    if c.averages {
        top.push(Span::raw(" ".repeat(GAP)));
        top.extend(fmt::group_head(
            t,
            &["cycle average", "average", "avg"],
            AT_END + GAP + GAIN,
        ));
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("AT END", AT_END), AT_END + GAP));
        names.push(head(t, &fit_right("GAINED", GAIN), GAIN));
    }
    top.push(Span::raw(" ".repeat(GAP)));
    names.push(Span::raw(" ".repeat(GAP)));
    if c.resets {
        top.extend(fmt::group_head(
            t,
            &["resets in range", "resets"],
            PLANNED + GAP + EARLY + GAP + RESTORED,
        ));
        names.push(head(t, &fit_right("PLANNED", PLANNED), PLANNED + GAP));
        names.push(head(t, &fit_right("EARLY", EARLY), EARLY + GAP));
        names.push(head(t, &fit_right("RESTORED", RESTORED), RESTORED));
    } else {
        names.push(head(t, &fit_right("RESETS", RESETS_SHORT), RESETS_SHORT));
    }
    [Line::from(top), Line::from(names)]
}

#[allow(clippy::too_many_arguments)]
fn overview_row(
    f: &mut Frame,
    rect: Rect,
    app: &App,
    acc: &Account,
    b: &Brief,
    c: &Wide,
    from: DateTime<Utc>,
    now: DateTime<Utc>,
) {
    let t = &app.theme;
    let pct = |v: Option<f64>, w: usize| match v {
        Some(v) => Span::styled(
            fit_right(&format!("{v:.0}%"), w),
            Style::default().fg(chart::level(t, v)),
        ),
        None => Span::styled(fit_right("–", w), t.s_faint()),
    };
    let mut spans = vec![Span::raw(" "), dot(app, acc)];
    spans.extend(name_cell(app, acc, c.name, false, false));
    spans.push(Span::raw(" ".repeat(GAP + c.spark + GAP)));
    let now_cell = match selector::window(app, acc, now) {
        Some(w) => {
            let used = w.used_now(now);
            Span::styled(
                fit_right(&format!("{used:.0}%"), NOW),
                Style::default()
                    .fg(chart::level(t, used))
                    .add_modifier(Modifier::BOLD),
            )
        }
        None if selector::stale(app, acc, now) => {
            Span::styled(fit_right("stale", NOW + 1), t.s(t.warn()))
        }
        None => Span::styled(fit_right("–", NOW), t.s_faint()),
    };
    // "stale" takes a cell of the gap after it, so the columns after stay
    // put, with the averages or without.
    let stale_wide = width(&now_cell.content) > NOW;
    spans.push(now_cell);
    spans.push(Span::raw(" ".repeat(if stale_wide {
        GAP - 1
    } else {
        GAP
    })));
    if c.averages {
        spans.push(pct(b.at_end, AT_END));
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.push(match b.gained {
            Some(g) if g > 100.5 => Span::styled(
                fit_right(&format!("{g:.0}%"), GAIN),
                t.s(t.info()).add_modifier(Modifier::BOLD),
            ),
            Some(g) => Span::styled(fit_right(&format!("{g:.0}%"), GAIN), t.s_text()),
            None => Span::styled(fit_right("–", GAIN), t.s_faint()),
        });
        spans.push(Span::raw(" ".repeat(GAP)));
    }
    let [planned, early, restored] = b.resets;
    let count = |n: usize, w: usize, style: Style| {
        if b.series.is_none() {
            Span::styled(fit_right("–", w), t.s_faint())
        } else if n == 0 {
            Span::styled(fit_right("0", w), t.s_faint())
        } else {
            Span::styled(fit_right(&n.to_string(), w), style)
        }
    };
    if c.resets {
        spans.push(count(planned, PLANNED, t.s_text()));
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.push(count(early, EARLY, t.s(t.warn())));
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.push(count(restored, RESTORED, t.s(t.info())));
    } else if b.series.is_some() {
        let parts = [
            (planned, "▼", t.s_dim()),
            (early, "▼", t.s(t.warn())),
            (restored, "▽", t.s(t.info())),
        ];
        let text: String = parts
            .iter()
            .map(|(n, g, _)| format!("{n}{g}"))
            .collect::<Vec<_>>()
            .join(" ");
        spans.push(Span::raw(
            " ".repeat(RESETS_SHORT.saturating_sub(width(&text))),
        ));
        for (i, (n, g, style)) in parts.into_iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" "));
            }
            let s = if n == 0 { t.s_faint() } else { style };
            spans.push(Span::styled(format!("{n}{g}"), s));
        }
    } else {
        spans.push(Span::styled(fit_right("–", RESETS_SHORT), t.s_faint()));
    }
    f.render_widget(
        Paragraph::new(Line::from(spans)),
        Rect::new(rect.x, rect.y, rect.width, 1),
    );
    if rect.height > 1 {
        f.render_widget(
            Paragraph::new(Span::styled(fit(acc.harness.name(), c.name), t.s_faint())),
            Rect::new(rect.x + LEAD as u16, rect.y + 1, c.name as u16, 1),
        );
    }
    let spark = Rect::new(
        rect.x + (LEAD + c.name + GAP) as u16,
        rect.y,
        c.spark as u16,
        rect.height,
    );
    match &b.series {
        Some(series) => {
            let plot = Plot {
                series,
                from,
                to: now,
                now,
                cursor: None,
            };
            chart::draw(f.buffer_mut(), spark, t, &plot, chart::SPARK);
        }
        None => f.render_widget(
            Paragraph::new(Span::styled(fit("no readings", c.spark), t.s_faint())),
            Rect::new(spark.x, spark.y, spark.width, 1),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_readout_reads_a_cell_as_the_chart_draws_it() {
        use crate::model::WindowKind;
        let base = Utc::now() - Duration::days(2);
        let at = |h: i64| base + Duration::hours(h);
        let series = Series {
            window: crate::usage::samples::WindowId {
                kind: WindowKind::Weekly,
                label: "weekly".into(),
                quota_group: None,
            },
            points: [0, 4, 8, 10, 14, 18]
                .iter()
                .map(|&h| Point {
                    t: at(h),
                    used: h as f64,
                })
                .collect(),
            // A night with no readings, from 10:00 to 14:00.
            gaps: vec![(at(10), at(14))],
            events: Vec::new(),
            deadline: None,
            projection: None,
        };
        let used = |r: Reading| match r {
            Reading::At(p) => Ok(p.used),
            Reading::Gap(a, b) => Err(Some((a, b))),
            Reading::Before => Err(None),
        };
        // A cell with readings shows its last, though it ends inside a gap.
        assert_eq!(used(reading_in(&series, at(9), at(11))), Ok(10.0));
        // An empty cell inside the gap: the line breaks there.
        assert_eq!(
            used(reading_in(&series, at(11), at(13))),
            Err(Some((at(10), at(14))))
        );
        // An empty cell with no gap: the line runs on from the reading before.
        assert_eq!(used(reading_in(&series, at(5), at(7))), Ok(4.0));
        // Before the first reading.
        assert_eq!(used(reading_in(&series, at(-3), at(-1))), Err(None));
    }

    #[test]
    fn the_cycle_columns_fit_and_spare_width_goes_to_the_model() {
        for w in 40..220 {
            let c = Cols::new(w);
            if w >= 60 {
                assert!(c.width() <= w, "{w}: {} {c:?}", c.width());
            }
            if c.model > 0 {
                assert_eq!(c.width(), w, "{w}: {c:?}");
                assert!(c.model >= MODEL_MIN);
            }
            assert!(c.bar <= chart::BAR);
        }
        // Wide: everything, and a long model column.
        let c = Cols::new(156);
        assert!(
            c.peak && c.per && c.bar == chart::BAR && c.model > 40,
            "{c:?}"
        );
    }

    #[test]
    fn the_overview_columns_keep_a_sparkline() {
        for w in 50..220 {
            let c = Wide::new(w, 14);
            assert!(c.spark >= SPARK_MIN || w < 60, "{w}: {c:?}");
        }
        assert!(Wide::new(129, 14).resets);
    }

    #[test]
    fn model_names_lose_their_maker_and_date() {
        assert_eq!(short_model("claude-opus-4-5-20251101"), "opus-4-5");
        assert_eq!(short_model("claude-sonnet-4-5"), "sonnet-4-5");
        assert_eq!(short_model("gpt-5-codex"), "gpt-5-codex");
        assert_eq!(
            short_model("gemini-3.8-flash-high"),
            "gemini-3.8-flash-high"
        );
    }

    #[test]
    fn periods_cycle_and_name_themselves() {
        let mut p = Period::default();
        assert_eq!(p, Period::Month);
        let words: Vec<_> = (0..4)
            .map(|_| {
                p = p.next();
                p.word()
            })
            .collect();
        assert_eq!(words, ["12w", "all", "1w", "4w"]);
    }
}
