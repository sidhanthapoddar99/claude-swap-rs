//! % usage: how much of each limit went, over time.
//!
//! With an account picked, a chart of its percent used, drawn like a trading
//! chart: the line coloured by level, each reset an upright with a mark saying how it
//! came, gaps in the readings dashed, and dots from now to where the pace
//! lands at the reset. The pointer or a crosshair reads off any place on it,
//! and the cycle table over it marks the cycle that place is in.
//!
//! With Overview picked, every account on one time axis: a sparkline of
//! its percent, where it stands now, what a cycle averages, and how many
//! resets of each kind the range holds.

use chrono::{DateTime, Utc};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::chart::{self, Cursor, Plot};
use super::data::{Cause, CycleRow, Data, Event, Point, QuotaHistory, Series};
use super::readout::{reading_in, Reading};
use super::{cycles, filter, fmt, selector, Grid, Scope};
use crate::store::Account;
use crate::tui::app::{Action, App};
use crate::tui::pages::{dot, head, name_cell, range_note};
use crate::tui::widgets::{self, card, card_note, fit, fit_right, width, Hits};

const GAP: usize = 2;
/// The narrowest a sparkline is worth drawing.
const SPARK_MIN: usize = 12;

/// Draw the tab. Returns the time the crosshair stands at, when there is one.
pub fn draw(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    span: &Result<filter::Span, String>,
) -> Option<DateTime<Utc>> {
    let Some(d) = &app.analytics.data else {
        super::super::empty(
            f,
            area,
            app,
            "Reading the limits' history…",
            &["cswap keeps every reading of every account's limits."],
        );
        return None;
    };
    match (scope.acc, span) {
        (Some(acc), _) => account(f, area, app, hits, d, acc, span),
        (None, Ok(span)) => {
            every_account(f, area, app, hits, d, span);
            None
        }
        (None, Err(why)) => {
            super::no_span(f, area, app, why);
            None
        }
    }
}

// ------------------------------------------------------------- one account

fn account(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    d: &Data,
    acc: &Account,
    span: &Result<filter::Span, String>,
) -> Option<DateTime<Utc>> {
    let history = d.history.get(&acc.key());
    match history.filter(|h| !h.series.points.is_empty()) {
        Some(history) => main_chart(f, area, app, hits, acc, history, span),
        None => {
            no_history(f, area, app, d, acc);
            None
        }
    }
}

/// Why an account has no chart.
fn no_history(f: &mut Frame, area: Rect, app: &App, d: &Data, acc: &Account) {
    let error = d
        .unread
        .get(&acc.key())
        .filter(|e| !e.contains("no recorded quota window"));
    match error {
        Some(e) => super::super::empty(
            f,
            area,
            app,
            &format!("Could not read the readings of {}", acc.title()),
            &[e, "Press R to try again."],
        ),
        None => super::super::empty(
            f,
            area,
            app,
            &format!("No readings of {} yet", acc.title()),
            &[
                "cswap reads each account's limits every few minutes and keeps them.",
                "Turn on sampling in Settings › General, under Usage, then come back.",
            ],
        ),
    }
}

/// The chart of one account in its card, with the readout and the legend
/// under it. Returns the time the crosshair stands at.
fn main_chart(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    acc: &Account,
    history: &QuotaHistory,
    span: &Result<filter::Span, String>,
) -> Option<DateTime<Utc>> {
    let t = &app.theme;
    let state = &app.analytics;
    let now = Utc::now();
    let inner = card(f, area, &chart_title(acc), t, None);
    if inner.height < 2 || inner.width < 20 {
        return None;
    }
    let span = match span {
        Ok(span) => span,
        Err(why) => {
            super::no_span(f, inner, app, why);
            return None;
        }
    };
    span_note(f, area, app, &chart_title(acc), span);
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
    let p = chart::plot_area(chart_rect, look);
    let (from, to) = (span.from, span.to);
    let series = &history.series;
    let latest = last_in(series, span);
    state.grid.set(Grid {
        x: p.x,
        w: p.width,
        // Where the latest reading in view is, for the crosshair to start at.
        latest: latest.map_or(0, |r| chart::column(from, to, p.width, r.t)),
    });
    hits.add(p, Action::AnalyticsChart);
    let x = state
        .hover
        .or(state.cursor)
        .map(|x| x.min(p.width.saturating_sub(1)));
    let mut plot = Plot {
        forecast: selector::window(app, acc, now).and_then(|w| {
            let expected = app.window_end(acc, w, now)?.expected?;
            Some((expected.at, selector::projection(app, acc, w, now)))
        }),
        series,
        from,
        to,
        now,
        cursor: None,
        clock_24h: app.settings.clock_24h,
    };
    // What the crosshair stands on, which the chart marks and the line under
    // it says.
    let reading = x.map(|x| (x, reading_in(&plot, p.width, x)));
    plot.cursor = reading.as_ref().map(|(x, r)| Cursor {
        x: *x,
        used: r.used(),
    });
    chart::draw(f.buffer_mut(), chart_rect, t, &plot, look);
    if latest.is_none() && chart::pace_in(&plot, now).is_none() {
        nothing_read(f.buffer_mut(), p, app, series, span);
    }
    let mut expected = None;
    let mut marked = None;
    for row in app.globals.iter().flatten().filter(|r| {
        r.pending_for(acc) && r.visible(now) && r.entry.expected >= from && r.entry.expected <= to
    }) {
        let state = if row.entry.expected < now {
            "overdue"
        } else {
            "expected"
        };
        marked = Some(match marked {
            Some(previous) if previous != state => "expected/overdue",
            _ => state,
        });
        let col = chart::column(from, to, p.width, row.entry.expected);
        if p.width > 0 && p.height > 0 {
            let cell = &mut f.buffer_mut()[(p.x + col, p.y)];
            cell.set_symbol("~")
                .set_style(t.s(t.warn()).add_modifier(Modifier::BOLD));
        }
        if x == Some(col) {
            expected = Some(row);
        }
    }
    let at = x.map(|x| {
        let start = chart::column_start(from, to, p.width, x);
        start + (chart::column_end(from, to, p.width, x) - start) / 2
    });
    let readout = if let Some(row) = expected {
        vec![Span::styled(
            row.display(now, inner.width < 78),
            t.s(t.warn()),
        )]
    } else {
        match (at, &reading) {
            (Some(at), Some((_, r))) => at_cell(app, history, r, at),
            _ => at_rest(app, acc, history, span, now),
        }
    };
    let w = inner.width.saturating_sub(1) as usize;
    let y = chart_rect.y + chart_rect.height;
    let readout = whole_parts(readout, w);
    let said = widgets::line_width(&Line::from(readout.clone()));
    f.render_widget(
        Paragraph::new(Line::from(widgets::clip(readout, w))),
        Rect::new(inner.x + 1, y, w as u16, 1),
    );
    // Until it is used, how to read any other place on it.
    let hint = [
        "hover or click to inspect, or , and .",
        "hover/click to inspect",
        "hover to inspect",
    ]
    .into_iter()
    .find(|h| at.is_none() && said + 3 + width(h) <= w);
    if let Some(hint) = hint {
        let hw = width(hint) as u16;
        f.render_widget(
            Paragraph::new(Span::styled(hint, t.s_dim())),
            Rect::new(inner.x + 1 + w as u16 - hw, y, hw, 1),
        );
    }
    if lines_under > 1 {
        f.render_widget(
            Paragraph::new({
                if let Some(state) = marked.filter(|_| w < 80) {
                    Line::from(vec![
                        Span::styled(format!("~ {state} global reset"), t.s(t.warn())),
                        Span::styled("   ▅ read  ╌ gap  ◇ pace", t.s_dim()),
                    ])
                } else {
                    legend(
                        app,
                        w,
                        Some(Cause::scheduled(series.window.kind)),
                        marked.unwrap_or("expected"),
                    )
                }
            }),
            Rect::new(inner.x + 1, y + 1, w as u16, 1),
        );
    }
    at
}

/// The last reading in the span.
fn last_in<'a>(series: &'a Series, span: &filter::Span) -> Option<&'a Point> {
    let now = if span.live { span.to } else { Utc::now() };
    series.points[chart::shown(series, span.from, span.to, now)].last()
}

/// The time shown, at the right of a card's title: its name and its dates,
/// or one of them beside a long title.
fn span_note(f: &mut Frame, area: Rect, app: &App, title: &str, span: &filter::Span) {
    let t = &app.theme;
    let room = (area.width as usize).saturating_sub(width(title) + 8);
    let note = [span.title(), span.short()]
        .into_iter()
        .find(|n| width(n) <= room);
    if let Some(note) = note {
        card_note(f, area, Line::from(Span::styled(note, t.s_dim())), t);
    }
}

/// Say over an empty window that nothing was read in it, and where the
/// readings start when it lies before them.
fn nothing_read(buf: &mut Buffer, p: Rect, app: &App, series: &Series, span: &filter::Span) {
    let first = series
        .points
        .first()
        .filter(|r| r.t > span.to)
        .map(|r| {
            let day = fmt::local_day(r.t).format("%-d %b %Y");
            format!(" The first is from {day}.")
        })
        .unwrap_or_default();
    let text = format!(" No readings in this range.{first} ");
    let text = widgets::truncate(&text, p.width as usize);
    let x = p.x + (p.width - width(&text) as u16) / 2;
    buf.set_string(x, p.y + p.height / 2, text, app.theme.s_dim());
}

/// `% used · weekly limit, all computers`.
fn chart_title(acc: &Account) -> String {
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
    format!("% used · {limit}, all computers")
}

/// The cycle a time falls in.
fn cycle_at(cycles: &[CycleRow], at: DateTime<Utc>) -> Option<usize> {
    cycles.iter().position(|c| c.holds(at))
}

/// How sure a value on the chart is, in the glyph and the colour the chart
/// and its legend give it.
enum Sure {
    Measured,
    Inferred,
    /// Worked out between two readings close together, which the chart joins.
    Joined,
    Pace,
}

impl Sure {
    fn glyph(&self) -> String {
        match self {
            Sure::Measured | Sure::Joined => chart::READ.to_string(),
            Sure::Inferred => chart::NO_READINGS.repeat(2),
            Sure::Pace => format!("{}{}", chart::PACE, chart::LANDING),
        }
    }

    fn style(&self, app: &App) -> Style {
        let t = &app.theme;
        match self {
            Sure::Measured | Sure::Inferred => t.s_text(),
            Sure::Joined => t.s_dim(),
            Sure::Pace => t.s(t.accent()),
        }
    }

    fn word(&self) -> &'static str {
        match self {
            Sure::Measured => "measured",
            Sure::Inferred => "estimate, no readings",
            Sure::Joined => "estimate, between readings",
            Sure::Pace => "projected pace",
        }
    }
}

/// How sure it is, then the percent in bold, with `~` before one that was not
/// read.
fn value(app: &App, used: f64, sure: Sure) -> Vec<Span<'static>> {
    let t = &app.theme;
    let about = match sure {
        Sure::Measured => "",
        _ => "~",
    };
    vec![
        Span::styled(
            format!("{} {} ", sure.glyph(), sure.word()),
            sure.style(app),
        ),
        Span::styled(
            format!("{about}{used:.0}%"),
            t.s(chart::level(t, used)).add_modifier(Modifier::BOLD),
        ),
    ]
}

const SEP: &str = " · ";

fn sep(app: &App) -> Span<'static> {
    Span::styled(SEP, app.theme.s_dim())
}

/// As many parts of a readout as fit whole in `w`, the first ones first: half
/// a date or half a percent reads as another one.
fn whole_parts(mut line: Vec<Span<'static>>, w: usize) -> Vec<Span<'static>> {
    while widgets::line_width(&Line::from(line.clone())) > w {
        match line.iter().rposition(|s| s.content == SEP) {
            Some(i) => line.truncate(i),
            None => break,
        }
    }
    line
}

/// ` · Tue 1 Dec 14:00`.
fn time(app: &App, at: DateTime<Utc>) -> Vec<Span<'static>> {
    let text = fmt::moment(at, app.settings.clock_24h);
    vec![sep(app), Span::styled(text, app.theme.s_bold())]
}

/// The cycle a time is in.
fn cycle_note(app: &App, cycles: &[CycleRow], at: DateTime<Utc>) -> Vec<Span<'static>> {
    let t = &app.theme;
    let Some(c) = cycle_at(cycles, at).map(|i| &cycles[i]) else {
        return Vec::new();
    };
    let dates = cycles::dates(c, fmt::local_day(Utc::now()));
    vec![sep(app), Span::styled(format!("cycle {dates}"), t.s_dim())]
}

/// One reset alone: what it was, when, and from where to where. Several in
/// one cell: how many, then each with its time and what it gave back, so
/// none of them is lost where the chart has room for a count only.
fn resets(app: &App, events: &[Event]) -> Vec<Span<'static>> {
    let t = &app.theme;
    let clock = app.settings.clock_24h;
    let bold = |color| t.s(color).add_modifier(Modifier::BOLD);
    if let [e] = events {
        let (glyph, color) = chart::kind_mark(t, e.cause);
        let word = if e.cause == Cause::Reset {
            "reset".to_string()
        } else {
            format!("{} reset", e.cause.word())
        };
        let mut out = vec![
            Span::styled(format!("{glyph} {word} "), bold(color)),
            Span::styled(format!("{:.0}% → {:.0}%", e.before, e.after), t.s_text()),
        ];
        if e.cause == Cause::Reset && e.kind != crate::usage::resets::ResetKind::Unclear {
            out.extend([sep(app), Span::styled("spare use unclear", t.s_dim())]);
        } else if e.cause == Cause::Reset {
            let unread = format!("no reading for {}", fmt::long(e.unread));
            for text in ["kind not known".to_string(), unread] {
                out.extend([sep(app), Span::styled(text, t.s_dim())]);
            }
        }
        out.extend(time(app, e.t));
        return out;
    }
    let mut out = vec![Span::styled(format!("{} resets", events.len()), t.s_bold())];
    let mut day = None;
    for e in events {
        let (glyph, color) = chart::kind_mark(t, e.cause);
        let on = fmt::local_day(e.t);
        let mut at = fmt::clock(e.t, clock);
        if day.replace(on) != Some(on) {
            at = format!("{} {at}", fmt::day(on));
        }
        out.push(sep(app));
        out.push(Span::styled(format!("{glyph} "), bold(color)));
        out.push(Span::styled(
            format!("{at} {:.0}%→{:.0}%", e.before, e.after),
            t.s_text(),
        ));
    }
    out
}

/// What the crosshair's cell holds: whether it was read, worked out between
/// readings, or is the pace, then the percent, the date and the time.
fn at_cell(
    app: &App,
    history: &QuotaHistory,
    reading: &Reading,
    middle: DateTime<Utc>,
) -> Vec<Span<'static>> {
    let t = &app.theme;
    let clock = app.settings.clock_24h;
    let plain = |text: String| vec![Span::styled(text, t.s_dim())];
    let (at, mut out) = match reading {
        Reading::Resets(events) => {
            let mut out = resets(app, events);
            if let [e] = events.as_slice() {
                out.extend(cycle_note(app, &history.cycles, e.t));
            }
            return out;
        }
        Reading::Measured(p) => (p.t, value(app, p.used, Sure::Measured)),
        Reading::Between {
            used,
            before,
            after,
            gap,
        } => {
            let (sure, word) = if *gap {
                (Sure::Inferred, "gap ")
            } else {
                (Sure::Joined, "")
            };
            let mut out = value(app, *used, sure);
            out.extend(time(app, middle));
            out.push(sep(app));
            let between = fmt::stretch(*before, *after, clock);
            out.push(Span::styled(format!("{word}{between}"), t.s_text()));
            out.extend(cycle_note(app, &history.cycles, middle));
            return out;
        }
        Reading::Pace(used) => (middle, value(app, *used, Sure::Pace)),
        Reading::NotYet(last) => {
            let text = format!("no reading since {}", fmt::moment(*last, clock));
            (middle, plain(text))
        }
        Reading::Before(Some(first)) => {
            let text = format!("no reading until {}", fmt::moment(*first, clock));
            (middle, plain(text))
        }
        Reading::Before(None) => (middle, plain("no readings".to_string())),
    };
    out.extend(time(app, at));
    out.extend(cycle_note(app, &history.cycles, at));
    out
}

/// With no crosshair: the latest reading in view.
fn at_rest(
    app: &App,
    acc: &Account,
    history: &QuotaHistory,
    span: &filter::Span,
    now: DateTime<Utc>,
) -> Vec<Span<'static>> {
    let t = &app.theme;
    let lead = if span.live {
        "latest "
    } else {
        "last in view "
    };
    let mut out = vec![Span::styled(lead, t.s_dim())];
    let Some(p) = last_in(&history.series, span) else {
        out.push(Span::styled("no readings in this range", t.s_dim()));
        return out;
    };
    out.extend(value(app, p.used, Sure::Measured));
    out.extend(time(app, p.t));
    if span.live && selector::stale(app, acc, now) {
        out.push(sep(app));
        out.push(Span::styled("stale · press u", t.s(t.warn())));
    }
    out.extend(cycle_note(app, &history.cycles, p.t));
    out
}

/// What the shapes, the marks and the colours mean, in the longest words
/// that fit: the shapes first, since they say what was read. The sparklines
/// of Overview have no marks and no pace, and dot their gaps.
fn legend(app: &App, w: usize, schedule: Option<Cause>, reminder: &str) -> Line<'static> {
    let t = &app.theme;
    let item = |glyph: &str, style: Style, text: &str| {
        vec![
            Span::styled(glyph.to_string(), style.add_modifier(Modifier::BOLD)),
            Span::styled(format!(" {text}"), t.s_dim()),
        ]
    };
    let sure = |s: Sure, text| item(&s.glyph(), s.style(app), text);
    let brief = |glyph: &str, s: Sure, text| item(glyph, s.style(app), text);
    let shapes = |of_readings: [Vec<Span<'static>>; 3]| {
        let mut out = Vec::from(of_readings);
        for kind in [
            schedule.unwrap_or(Cause::Scheduled),
            Cause::Global,
            Cause::Banked,
            Cause::Partial,
            Cause::Reset,
        ] {
            let (glyph, color) = chart::kind_mark(t, kind);
            out.push(item(glyph, t.s(color), kind.word()));
        }
        out.push(item("~", t.s(t.warn()), reminder));
        out
    };
    let big = schedule.is_some();
    // The colours of the scale, which the percents beside the chart name
    // too, come and go together.
    let mut levels = item("━", t.s(t.ok()), "under 50%");
    levels.push(Span::raw("  "));
    levels.extend(item("━", t.s(t.warn()), "50–80%"));
    levels.push(Span::raw("  "));
    levels.extend(item("━", t.s(t.bad()), "80%+"));
    let mut full = if big {
        shapes([
            sure(Sure::Measured, "measured"),
            sure(Sure::Inferred, "no readings"),
            sure(Sure::Pace, "projected pace"),
        ])
    } else {
        vec![item("⠒⠒", t.s_faint(), "no readings")]
    };
    let marks = full.clone();
    full.push(levels);
    let short = || {
        shapes([
            brief(chart::READ, Sure::Measured, "read"),
            brief(chart::NO_READINGS, Sure::Inferred, "gap"),
            brief(chart::LANDING, Sure::Pace, "pace"),
        ])
    };
    let join = |items: &[Vec<Span<'static>>], gap: &str| {
        let mut line = Vec::new();
        for (i, group) in items.iter().enumerate() {
            if i > 0 {
                line.push(Span::raw(gap.to_string()));
            }
            line.extend(group.iter().cloned());
        }
        Line::from(line)
    };
    let mut forms = vec![join(&full, "   "), join(&marks, "   "), join(&marks, "  ")];
    if big {
        let mut short = short();
        forms.push(join(&short, "  "));
        // Closer together before any of them goes.
        forms.push(join(&short, " "));
        while !short.is_empty() {
            forms.push(join(&short, "  "));
            short.pop();
        }
    }
    forms
        .into_iter()
        .find(|l| widgets::line_width(l) <= w)
        .unwrap_or_default()
}

// ------------------------------------------------------------ every account

/// The Overview columns: the name, the sparkline taking the rest, then
/// the numbers. A narrow table writes the resets as `2W 1G 3B 1P 0R`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Wide {
    name: usize,
    spark: usize,
    averages: bool,
    /// The resets as five columns, else one short one.
    resets: bool,
}

const LEAD: usize = 3;
const NOW: usize = 4;
const AT_END: usize = 6;
const GAIN: usize = 6;
const HEADS: [&str; 5] = ["SCHEDULED", "GLOBAL", "BANKED", "PARTIAL", "RESET"];
const RESETS_W: usize = 9 + 6 + 6 + 7 + 5 + 4 * GAP;
const RESETS_SHORT: usize = 14;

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
                + if resets { RESETS_W } else { RESETS_SHORT }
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
struct Brief<'a> {
    series: Option<&'a Series>,
    at_end: Option<f64>,
    gained: Option<f64>,
    resets: [usize; 5],
}

fn brief<'a>(d: &'a Data, key: &str, span: &filter::Span) -> Brief<'a> {
    let series = d
        .history
        .get(key)
        .map(|h| &h.series)
        .filter(|s| !s.points.is_empty());
    let closed: Vec<&CycleRow> = d
        .cycle_rows(key)
        .iter()
        .filter(|c| c.end.is_some_and(|e| e > span.from && e <= span.to))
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
    let mut resets = [0; 5];
    for e in series
        .iter()
        .flat_map(|s| chart::events_in(s, span.from, span.to))
    {
        resets[match e.cause {
            Cause::Weekly | Cause::Monthly | Cause::Scheduled => 0,
            Cause::Global => 1,
            Cause::Banked => 2,
            Cause::Partial => 3,
            Cause::Reset => 4,
        }] += 1;
    }
    Brief {
        series,
        at_end,
        gained,
        resets,
    }
}

fn every_account(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    d: &Data,
    span: &filter::Span,
) {
    let t = &app.theme;
    let state = &app.analytics;
    let now = Utc::now();
    let accounts = super::listed(app);
    let keys: Vec<String> = accounts.iter().map(Account::key).collect();
    let briefs: Vec<Brief> = keys.iter().map(|k| brief(d, k, span)).collect();
    let unsampled = briefs.iter().filter(|b| b.series.is_none()).count();

    let notes_h: u16 = if area.height >= 12 { 2 } else { 0 };
    // As tall as its rows, two each when the room allows.
    let n = accounts.len() as u16;
    let want = 2 + 2 + 2 * n;
    let card_h = want
        .min(area.height - notes_h)
        .max((2 + 2 + n).min(area.height - notes_h));
    let card_area = Rect::new(area.x, area.y, area.width, card_h);
    let title = "% used · every account";
    let inner = card(f, card_area, title, t, None);
    span_note(f, card_area, app, title, span);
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
    let first = state.accounts.min(accounts.len().saturating_sub(shown));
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
        overview_row(f, rect, app, acc, &briefs[i], &c, span, now);
    }
    if accounts.len() > shown {
        range_note(f, card_area, app, first + 1, first + shown, accounts.len());
    }
    if notes_h > 0 {
        let w = area.width.saturating_sub(1) as usize;
        let mut lines = vec![Line::from(widgets::clip(
            {
                let lead = " Pick an account above for its chart and crosshair.   ";
                let mut s = vec![Span::styled(lead, t.s_dim())];
                s.extend(legend(app, w.saturating_sub(width(lead)), None, "").spans);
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
        top.extend(fmt::group_head(t, &["resets in range", "resets"], RESETS_W));
        for (i, label) in HEADS.iter().enumerate() {
            names.push(head(t, label, label.len() + if i == 4 { 0 } else { GAP }));
        }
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
    span: &filter::Span,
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
            Some(g) => Span::styled(fit_right(&format!("{g:.0}%"), GAIN), t.s_text()),
            None => Span::styled(fit_right("–", GAIN), t.s_faint()),
        });
        spans.push(Span::raw(" ".repeat(GAP)));
    }
    let schedule = b
        .series
        .map_or(Cause::Scheduled, |s| Cause::scheduled(s.window.kind));
    let parts = [
        schedule,
        Cause::Global,
        Cause::Banked,
        Cause::Partial,
        Cause::Reset,
    ]
    .into_iter()
    .zip(b.resets)
    .map(|(kind, n)| {
        let (glyph, color) = chart::kind_mark(t, kind);
        (n, glyph, t.s(color))
    })
    .collect::<Vec<_>>();
    if c.resets {
        for (i, (n, _, style)) in parts.iter().enumerate() {
            if i > 0 {
                spans.push(Span::raw(" ".repeat(GAP)));
            }
            let value = if b.series.is_none() {
                "–".into()
            } else {
                n.to_string()
            };
            spans.push(Span::styled(
                fit_right(&value, HEADS[i].len()),
                if *n == 0 { t.s_faint() } else { *style },
            ));
        }
    } else if b.series.is_some() {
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
                forecast: None,
                series,
                from: span.from,
                to: span.to,
                now,
                cursor: None,
                clock_24h: app.settings.clock_24h,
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
    fn the_overview_columns_keep_a_sparkline() {
        for w in 50..220 {
            let c = Wide::new(w, 14);
            assert!(c.spark >= SPARK_MIN || w < 60, "{w}: {c:?}");
        }
        assert!(Wide::new(129, 14).resets);
    }
}
