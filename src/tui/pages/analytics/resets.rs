//! Resets: one account's weekly cycles. A chart of how much was used before
//! each reset, then the cycles newest first: their dates, how full the week
//! got, whether the reset came on time or early, and what this computer used
//! in it. The arrows pick the account.

use chrono::{DateTime, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Cycle, Sum};
use super::fmt;
use crate::store::Account;
use crate::tui::app::{Action, App};
use crate::tui::pages::{dot, head, paint_row, range_note, row_style};
use crate::tui::widgets::{self, card, card_note, fit, fit_right, Hits};
use crate::usage::resets::ResetKind;

const GAP: usize = 2;
/// `28 Nov–30 Dec`.
const DATES: usize = 13;
const PCT: usize = 4;
const PEAK: usize = 4;
/// `scheduled`, `early`, `in 6d 23h`.
const KIND: usize = 10;
const TOK: usize = 6;
const USD: usize = 7;
const PER: usize = 8;
const BAR_MIN: usize = 6;
const BAR_MAX: usize = 24;

/// One line of the list: a closed cycle, or the one running now.
struct Row {
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
    used: Option<f64>,
    peak: Option<f64>,
    kind: Kind,
    computer: Option<Sum>,
    /// Started and reset on one local day: the ledger's whole days cannot
    /// say what this computer spent in it.
    same_day: bool,
}

enum Kind {
    Closed(Option<ResetKind>),
    /// The week in progress, with how long it has left.
    Now(String),
}

/// Column widths. A narrow table gives up the peak, then the bar, then the
/// dollars per percent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    pub bar: usize,
    pub peak: bool,
    pub per: bool,
}

impl Cols {
    pub fn new(w: usize) -> Cols {
        let fixed = |peak: bool, per: bool| {
            1 + DATES
                + GAP
                + PCT
                + if peak { GAP + PEAK } else { 0 }
                + GAP
                + KIND
                + GAP
                + TOK
                + 1
                + USD
                + if per { GAP + PER } else { 0 }
        };
        for (peak, bar, per) in [
            (true, true, true),
            (false, true, true),
            (false, false, true),
            (false, false, false),
        ] {
            let Some(room) = w.checked_sub(fixed(peak, per)) else {
                continue;
            };
            if bar && room < BAR_MIN + 1 {
                continue;
            }
            let bar = if bar { (room - 1).min(BAR_MAX) } else { 0 };
            return Cols { bar, peak, per };
        }
        Cols {
            bar: 0,
            peak: false,
            per: false,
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
        self.used_w() + if self.peak { GAP + PEAK } else { 0 } + GAP + KIND
    }

    fn computer_w(&self) -> usize {
        TOK + 1 + USD + if self.per { GAP + PER } else { 0 }
    }

    #[cfg(test)]
    pub fn width(&self) -> usize {
        1 + DATES + GAP + self.account_w() + GAP + self.computer_w()
    }
}

fn rows(app: &App, acc: &Account, now: DateTime<Utc>) -> Vec<Row> {
    let key = acc.key();
    let d = app.analytics.data.as_ref();
    let cycles: &[Cycle] = d
        .and_then(|d| d.quotas.get(&key))
        .map(|q| q.cycles.as_slice())
        .unwrap_or(&[]);
    let usage = d.and_then(|d| d.usage.as_ref().ok());
    let computer = |start: DateTime<Utc>, end: Option<DateTime<Utc>>| {
        let within = data::cycle_days(start, end)?;
        usage.map(|u| data::sum(&u.entries, |e| e.account == key && within(e)))
    };
    let mut out = Vec::new();
    // The week in progress, when the account says how full it is.
    let signed_in = app.derived.logged_in.contains(&key);
    if let Some(w) = acc
        .snapshot()
        .filter(|_| signed_in)
        .and_then(data::followed)
    {
        let start = super::overview::week_start(app, acc, now);
        let left = match w.resets_at {
            Some(at) if at > now => format!("in {}", crate::model::until(at, now)),
            _ => "now".to_string(),
        };
        out.push(Row {
            start,
            end: None,
            used: Some(w.used_now(now)),
            peak: None,
            kind: Kind::Now(left),
            computer: start.and_then(|s| computer(s, None)),
            same_day: false,
        });
    }
    for c in cycles.iter().rev() {
        out.push(Row {
            start: Some(c.start),
            end: Some(c.end),
            used: c.used,
            peak: c.peak,
            kind: Kind::Closed(c.kind),
            computer: computer(c.start, Some(c.end)),
            same_day: data::cycle_days(c.start, Some(c.end)).is_none(),
        });
    }
    out
}

fn dates(row: &Row) -> String {
    let day = |t: DateTime<Utc>| fmt::day(fmt::local_day(t));
    match (row.start, row.end) {
        (Some(a), Some(b)) => format!("{}–{}", day(a), day(b)),
        (Some(a), None) => format!("{}–now", day(a)),
        (None, _) => "this week".to_string(),
    }
}

fn line(app: &App, row: &Row, c: &Cols, selected: bool) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, selected);
    let now_row = matches!(row.kind, Kind::Now(_));
    let mut spans = vec![
        mark,
        Span::styled(
            fit(&dates(row), DATES),
            if now_row { t.s_bold() } else { t.s_text() },
        ),
        Span::raw(" ".repeat(GAP)),
    ];
    match row.used {
        Some(used) => {
            if c.bar > 0 {
                spans.extend(widgets::bar(t, used, c.bar, None));
                spans.push(Span::raw(" "));
            }
            spans.push(widgets::pct_span(t, used));
        }
        None => spans.push(Span::styled(fit_right("?", c.used_w()), t.s_faint())),
    }
    if c.peak {
        spans.push(Span::raw(" ".repeat(GAP)));
        let peak = row.peak.map_or("–".to_string(), |p| format!("{p:.0}%"));
        spans.push(Span::styled(fit_right(&peak, PEAK), t.s_dim()));
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    let (kind, style) = match &row.kind {
        Kind::Now(left) => (left.clone(), t.s(t.info())),
        Kind::Closed(Some(ResetKind::Scheduled)) => ("scheduled".to_string(), t.s_dim()),
        Kind::Closed(Some(ResetKind::Early)) => (
            "early".to_string(),
            t.s(t.warn()).add_modifier(Modifier::BOLD),
        ),
        Kind::Closed(None) => ("–".to_string(), t.s_faint()),
    };
    spans.push(Span::styled(fit(&kind, KIND), style));
    spans.push(Span::raw(" ".repeat(GAP)));
    match &row.computer {
        _ if row.same_day => spans.push(Span::styled(
            fit_right("within one day", c.computer_w()),
            t.s_faint(),
        )),
        Some(s) if s.tokens > 0 => {
            spans.push(fmt::tokens_cell(t, s.tokens, TOK));
            spans.push(Span::raw(" "));
            spans.push(fmt::money(t, s, USD));
            if c.per {
                spans.push(Span::raw(" ".repeat(GAP)));
                // What 1% of the week bought, if this computer used it all.
                let per = match (s.dollars(), row.used) {
                    (Some(v), Some(u)) if u >= 1.0 => fmt::dollars(Some(v / u)),
                    (None, Some(u)) if u >= 1.0 => "?".to_string(),
                    _ => "–".to_string(),
                };
                let style = if per == "?" {
                    t.s(t.warn())
                } else {
                    t.s_text()
                };
                spans.push(Span::styled(fit_right(&per, PER), style));
            }
        }
        Some(_) => spans.push(Span::styled(fit_right("–", c.computer_w()), t.s_faint())),
        None => spans.push(Span::styled(
            fit_right(
                if app.analytics.loading { "…" } else { "–" },
                c.computer_w(),
            ),
            t.s_faint(),
        )),
    }
    Line::from(spans)
}

fn header(app: &App, c: &Cols) -> [Line<'static>; 2] {
    let t = &app.theme;
    let mut top = vec![Span::raw(" ".repeat(1 + DATES + GAP))];
    top.extend(fmt::group_head(t, &fmt::ACCOUNT_HEAD, c.account_w()));
    top.push(Span::raw(" ".repeat(GAP)));
    top.extend(fmt::group_head(t, &fmt::COMPUTER_HEAD, c.computer_w()));
    let mut names = vec![Span::raw(" "), head(t, "WEEK", DATES + GAP)];
    let used = if c.bar > 0 { "USED AT RESET" } else { "USED" };
    names.push(head(t, used, c.used_w()));
    if c.peak {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("PEAK", PEAK), PEAK));
    }
    names.push(Span::raw(" ".repeat(GAP)));
    names.push(head(t, "RESET", KIND + GAP));
    names.push(head(t, &fit_right("TOKENS", TOK), TOK + 1));
    names.push(head(t, &fit_right("VALUE", USD), USD));
    if c.per {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("$ PER 1%", PER), PER));
    }
    [Line::from(top), Line::from(names)]
}

/// The account picker: its name, its agent, and where it is in the list.
fn picker(f: &mut Frame, area: Rect, app: &App, acc: &Account, sel: usize, hits: &mut Hits) {
    let t = &app.theme;
    let n = app.reg.accounts.len();
    // A long name is cut so the ▸ stays on screen and under the mouse.
    let agent = format!("  {}", acc.harness.name());
    let room = (area.width as usize).saturating_sub(1 + 2 + 2 + widgets::width(&agent) + 2);
    let mut spans = vec![
        Span::styled("◂ ", t.s_accent()),
        dot(app, acc),
        Span::styled(widgets::truncate(&acc.title(), room.max(4)), t.s_bold()),
        Span::styled(agent, t.s_dim()),
        Span::styled(" ▸", t.s_accent()),
    ];
    let lead = widgets::line_width(&Line::from(spans.clone()));
    let hint = format!("↑↓ another account · {} of {n}", sel + 1);
    if lead + 4 + widgets::width(&hint) <= area.width as usize {
        spans.push(Span::raw("    "));
        spans.push(Span::styled(hint, t.s_faint()));
    }
    let rect = Rect::new(area.x + 1, area.y, area.width.saturating_sub(1), 1);
    f.render_widget(Paragraph::new(Line::from(spans)), rect);
    // A click on the arrows steps through the accounts.
    hits.add(
        Rect::new(rect.x, rect.y, 2, 1),
        Action::AnalyticsAccount(sel.saturating_sub(1)),
    );
    hits.add(
        Rect::new(rect.x + lead as u16 - 2, rect.y, 2, 1),
        Action::AnalyticsAccount((sel + 1).min(n - 1)),
    );
}

/// The chart: one bar per cycle, oldest at the left, the week in progress
/// last and lighter. The percent sits on each bar and the date it reset
/// under it; an early reset's date is in the warning colour.
fn chart(f: &mut Frame, area: Rect, app: &App, rows: &[Row]) {
    let t = &app.theme;
    // Rows: room for the top label, the bars, the floor, the dates.
    if area.height < 5 || area.width < 20 {
        return;
    }
    // No y axis: each bar carries its own percent.
    let plot_w = area.width - 2;
    let bars_h = area.height - 3;
    // As many of the newest as fit at seven cells each; wider when few.
    let fit_n = (plot_w / 7) as usize;
    let mut shown: Vec<&Row> = rows.iter().take(fit_n).collect();
    shown.reverse();
    let slot = (plot_w / shown.len().max(1) as u16).clamp(7, 12);
    let bar_w = slot - 3;
    let floor = area.y + 1 + bars_h;
    // The bars sit in the middle of the floor.
    let left = area.x + 1 + plot_w.saturating_sub(slot * shown.len() as u16) / 2;
    let buf = f.buffer_mut();
    buf.set_string(area.x + 1, floor, "─".repeat(plot_w as usize), t.s_faint());
    for (i, row) in shown.iter().enumerate() {
        let x0 = left + i as u16 * slot + 1;
        let now_row = matches!(row.kind, Kind::Now(_));
        let used = row.used.unwrap_or(0.0).clamp(0.0, 100.0);
        let color = if now_row { t.dim() } else { t.severity(used) };
        // In eighths of a cell, so small differences still show.
        let eighths = (used / 100.0 * bars_h as f64 * 8.0).round() as u16;
        for r in 0..bars_h {
            let fill = eighths.saturating_sub(r * 8).min(8);
            if fill == 0 {
                break;
            }
            let glyph = if now_row {
                // The week in progress is shaded, whole cells only.
                if fill < 4 {
                    break;
                }
                "░"
            } else {
                ["", "▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][fill as usize]
            };
            for dx in 0..bar_w {
                if let Some(cell) = buf.cell_mut((x0 + dx, floor - 1 - r)) {
                    cell.set_symbol(glyph).set_fg(color);
                }
            }
        }
        // The percent on the row above the bar's top.
        let painted = eighths.div_ceil(8).min(bars_h);
        let label = match row.used {
            Some(u) => format!("{u:.0}%"),
            None => "?".to_string(),
        };
        let lw = widgets::width(&label) as u16;
        let lx = x0 + bar_w.saturating_sub(lw) / 2;
        let style = if now_row { t.s_dim() } else { t.s_text() };
        buf.set_string(lx, floor - 1 - painted, &label, style);
        // The day it reset under the floor; the week in progress says so.
        let under = match (now_row, row.end) {
            (true, _) => "now".to_string(),
            (false, Some(end)) => fmt::day(fmt::local_day(end)),
            (false, None) => String::new(),
        };
        let style = match row.kind {
            Kind::Closed(Some(ResetKind::Early)) => t.s(t.warn()).add_modifier(Modifier::BOLD),
            Kind::Now(_) => t.s(t.info()),
            _ => t.s_faint(),
        };
        let uw = widgets::width(&under) as u16;
        let ux = (x0 + bar_w / 2).saturating_sub(uw / 2);
        buf.set_string(ux, floor + 1, &under, style);
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let now = Utc::now();
    let n = app.reg.accounts.len();
    let sel = app.row().min(n - 1);
    let acc = &app.reg.accounts[sel];
    picker(f, area, app, acc, sel, hits);
    let body = Rect::new(
        area.x,
        area.y + 2,
        area.width,
        area.height.saturating_sub(2),
    );
    if body.height < 5 {
        return;
    }
    let list = rows(app, acc, now);
    let quota = app
        .analytics
        .data
        .as_ref()
        .and_then(|d| d.quotas.get(&acc.key()));
    let closed = list
        .iter()
        .filter(|r| matches!(r.kind, Kind::Closed(_)))
        .count();
    if closed == 0 {
        // Nothing has reset yet: say what it takes for something to show.
        let text = match quota {
            None if app.analytics.loading || app.analytics.data.is_none() => {
                vec!["Reading the samples…".to_string()]
            }
            Some(q) if q.error.is_some() => vec![
                "Could not read the samples".to_string(),
                q.error.clone().unwrap_or_default(),
            ],
            Some(q) if q.samples > 0 => vec![
                format!(
                    "No reset seen yet: {} samples since {}.",
                    q.samples,
                    q.first
                        .map(fmt::local_day)
                        .map(fmt::day)
                        .unwrap_or_default()
                ),
                "A cycle shows here once the week resets.".to_string(),
            ],
            _ => vec![
                "No samples yet".to_string(),
                format!(
                    "cswap samples usage every {} minutes in the background.",
                    app.settings.usage_sample_minutes
                ),
                "Turn that on in Settings › General, under Usage.".to_string(),
            ],
        };
        let lines: Vec<&str> = text.iter().map(String::as_str).collect();
        let (title, rest) = lines.split_first().map_or(("", &[][..]), |(a, b)| (*a, b));
        crate::tui::pages::empty(f, body, app, title, rest);
        return;
    }

    // The list as tall as it needs, the chart what is left, within reason.
    let total = list
        .iter()
        .filter_map(|r| r.computer.as_ref())
        .fold(Sum::default(), |mut a, s| {
            a.merge(s);
            a
        });
    let unpriced_h = u16::from(!total.unpriced.is_empty());
    let table_want = list.len() as u16 + 4 + unpriced_h;
    // A second note says how the days are counted, when there is room.
    let note_h = if body.height >= table_want + 1 + 2 + 10 {
        2
    } else {
        1
    };
    // A short screen drops the chart: the list says the same in numbers.
    let chart_h = if body.height < 18 {
        0
    } else {
        body.height
            .saturating_sub(table_want + note_h)
            .clamp(10, 14)
            .min(body.height.saturating_sub(6 + note_h))
    };
    if chart_h > 0 {
        let chart_card = Rect::new(body.x, body.y, body.width, chart_h);
        let inner = card(f, chart_card, "Used before each reset", t, None);
        let known: Vec<f64> = list
            .iter()
            .filter(|r| matches!(r.kind, Kind::Closed(_)))
            .filter_map(|r| r.used)
            .collect();
        if !known.is_empty() {
            let avg = known.iter().sum::<f64>() / known.len() as f64;
            let note = format!("average {avg:.0}% · {} resets", closed);
            card_note(f, chart_card, Line::from(Span::styled(note, t.s_dim())), t);
        }
        chart(f, inner, app, &list);
    }

    let table = Rect::new(
        body.x,
        body.y + chart_h,
        body.width,
        body.height.saturating_sub(chart_h + note_h).min(table_want),
    );
    if table.height < 5 {
        return;
    }
    let inner = card(f, table, "Cycles, newest first", t, None);
    let c = Cols::new(inner.width as usize);
    let [groups, names] = header(app, &c);
    f.render_widget(
        Paragraph::new(groups),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    f.render_widget(
        Paragraph::new(names),
        Rect::new(inner.x, inner.y + 1, inner.width, 1),
    );
    let unpriced = fmt::unpriced_line(t, &total, inner.width as usize);
    let rows_h = inner
        .height
        .saturating_sub(2 + u16::from(unpriced.is_some())) as usize;
    let first = app.analytics.cycles.min(list.len().saturating_sub(rows_h));
    for (k, row) in list.iter().skip(first).take(rows_h).enumerate() {
        let rect = Rect::new(inner.x, inner.y + 2 + k as u16, inner.width, 1);
        if matches!(row.kind, Kind::Now(_)) {
            paint_row(f, rect, Style::default().bg(t.raised()));
        }
        f.render_widget(Paragraph::new(line(app, row, &c, false)), rect);
    }
    if list.len() > rows_h {
        let last = (first + rows_h).min(list.len());
        range_note(f, table, app, first + 1, last, list.len());
    }
    if let Some(line) = unpriced {
        f.render_widget(
            Paragraph::new(line),
            Rect::new(inner.x, inner.y + inner.height - 1, inner.width, 1),
        );
    }
    let long =
        " $ per 1% = this computer's value ÷ % used: what 1% bought if only this computer used it.";
    let short = " $ per 1%: what 1% bought if only this computer used it.";
    let note = if !c.per {
        " Value: this computer's, at API list prices."
    } else if widgets::width(long) <= area.width as usize {
        long
    } else {
        short
    };
    let mut notes = vec![note];
    if note_h > 1 {
        notes.push(
            " Tokens and value count whole local days; a reset's day goes to the week it starts.",
        );
    }
    let notes: Vec<Line> = notes
        .into_iter()
        .map(|n| {
            Line::from(Span::styled(
                widgets::truncate(n, area.width as usize),
                t.s_faint(),
            ))
        })
        .collect();
    let h = notes.len() as u16;
    f.render_widget(
        Paragraph::new(notes),
        Rect::new(area.x, table.y + table.height, area.width, h),
    );
}

/// How many cycle rows the selected account has, for scrolling.
pub fn rows_len(app: &App) -> usize {
    let n = app.reg.accounts.len();
    if n == 0 {
        return 0;
    }
    let acc = &app.reg.accounts[app.row().min(n - 1)];
    rows(app, acc, Utc::now()).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_fit_and_give_up_the_peak_first() {
        for w in 45..200 {
            let c = Cols::new(w);
            if w >= 49 {
                assert!(c.width() <= w, "{w}: {} {c:?}", c.width());
            }
            assert!(
                c.bar == 0 || (BAR_MIN..=BAR_MAX).contains(&c.bar),
                "{w}: {c:?}"
            );
        }
        assert_eq!(
            Cols::new(89),
            Cols {
                bar: BAR_MAX,
                peak: true,
                per: true
            }
        );
        let c = Cols::new(69);
        assert!(!c.peak && c.bar >= BAR_MIN && c.per, "{c:?}");
        let c = Cols::new(53);
        assert!(!c.peak && c.bar == 0, "{c:?}");
    }
}
