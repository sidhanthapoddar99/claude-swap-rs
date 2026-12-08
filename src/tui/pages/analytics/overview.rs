//! Overview: this computer's headline numbers, then one row per account.
//!
//! The headline is this computer's: dollars and tokens over 7 and 30 days,
//! today's tokens and the model that took the most. Each account row has two
//! halves, labelled over the columns: the week as the vendor counts it, from
//! every computer on the account (the bar, when it resets, where the pace
//! lands, and the last four cycles), and what this computer used of it since
//! the week began.

use chrono::{DateTime, Duration, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Sum};
use super::fmt;
use crate::harness::Harness;
use crate::store::Account;
use crate::tui::app::{Action, App, Focus};
use crate::tui::pages::{dot, head, name_cell, no_data, paint_row, row_style};
use crate::tui::widgets::{self, card, card_note, fit, fit_right, Hits};

const GAP: usize = 2;
const PCT: usize = 4;
const PACE: usize = 8;
/// Four small bars, a space and the average: `▃▅█▆ 72%`.
const LAST: usize = 8;
const TOK: usize = 6;
const USD: usize = 7;
/// How long until the reset: `1d 23h`, `23h 59m`.
const IN: usize = 7;
const BAR_MIN: usize = 6;
const BAR_MAX: usize = 18;
const NAME_MIN: usize = 12;
const NAME_MAX: usize = 22;

/// Column widths for a table `w` cells wide. A narrow table gives up the
/// bar first, since the percent beside it stays, then the last four cycles.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    pub name: usize,
    pub bar: usize,
    pub last: bool,
}

impl Cols {
    pub fn new(w: usize) -> Cols {
        // Everything but the name and the bar.
        let fixed = |last: bool| {
            3 + 1
                + PCT
                + GAP
                + IN
                + GAP
                + PACE
                + if last { GAP + LAST } else { 0 }
                + GAP
                + TOK
                + 1
                + USD
        };
        for (last, bar) in [(true, true), (true, false), (false, false)] {
            let Some(room) = w.checked_sub(fixed(last) + NAME_MIN) else {
                continue;
            };
            if bar && room < BAR_MIN + 1 {
                continue;
            }
            let bar = if bar { (room - 1).min(BAR_MAX) } else { 0 };
            let used = if bar > 0 { bar + 1 } else { 0 };
            let name = (NAME_MIN + room - used).min(NAME_MAX);
            return Cols { name, bar, last };
        }
        Cols {
            name: w.saturating_sub(fixed(false)).max(8),
            bar: 0,
            last: false,
        }
    }

    /// From the bar to the end of the account's own half.
    fn week_w(&self) -> usize {
        let bar = if self.bar > 0 { self.bar + 1 } else { 0 };
        bar + PCT + GAP + IN + GAP + PACE + if self.last { GAP + LAST } else { 0 }
    }

    fn computer_w(&self) -> usize {
        TOK + 1 + USD
    }

    #[cfg(test)]
    pub fn width(&self) -> usize {
        3 + self.name + 1 + self.week_w() + GAP + self.computer_w()
    }
}

/// When the account's current week began, for a signed-in account: a
/// signed-out one's saved snapshot says nothing about this week.
pub(super) fn week_start(app: &App, acc: &Account, now: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let key = acc.key();
    if !app.derived.logged_in.contains(&key) {
        return None;
    }
    let last = app
        .analytics
        .data
        .as_ref()
        .and_then(|d| d.quotas.get(&key))
        .and_then(|q| q.cycles.last());
    data::week_start(acc.snapshot().and_then(data::followed), last, now)
}

/// This computer's tokens and dollars on `acc` since its week began.
pub fn this_week(app: &App, acc: &Account) -> Option<Sum> {
    let usage = app.analytics.data.as_ref()?.usage.as_ref().ok()?;
    let start = week_start(app, acc, Utc::now())?;
    let key = acc.key();
    let within = data::cycle_days(start, None)?;
    Some(data::sum(&usage.entries, |e| e.account == key && within(e)))
}

/// The last four cycles' "used before the reset", oldest first, and their
/// average.
fn last_four(app: &App, key: &str) -> Option<(Vec<Option<f64>>, Option<f64>)> {
    let q = app.analytics.data.as_ref()?.quotas.get(key)?;
    if q.cycles.is_empty() {
        return None;
    }
    let mut v: Vec<Option<f64>> = q.cycles.iter().rev().take(4).map(|c| c.used).collect();
    v.reverse();
    let known: Vec<f64> = v.iter().flatten().copied().collect();
    let avg = (!known.is_empty()).then(|| known.iter().sum::<f64>() / known.len() as f64);
    Some((v, avg))
}

/// Where the pace lands at the reset, in words that fit eight cells.
fn pace_cell(app: &App, w: &crate::model::Window, now: DateTime<Utc>) -> Span<'static> {
    let t = &app.theme;
    let used = w.used_now(now);
    let (text, color) = match w.projected_pct(now) {
        _ if used >= 99.5 => ("used up".to_string(), t.bad()),
        Some(p) if p >= 100.0 => ("runs out".to_string(), t.bad()),
        Some(p) => (format!("{p:.0}%"), t.severity(p)),
        None => ("–".to_string(), t.faint()),
    };
    Span::styled(fit_right(&text, PACE), Style::default().fg(color))
}

fn row(app: &App, acc: &Account, c: &Cols, selected: bool, now: DateTime<Utc>) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, selected);
    let mut spans = vec![mark, dot(app, acc)];
    spans.extend(name_cell(app, acc, c.name, selected, true));
    spans.push(Span::raw(" "));
    let signed_in = app.derived.logged_in.contains(&acc.key());
    let window = acc
        .snapshot()
        .filter(|_| signed_in)
        .and_then(data::followed);
    let week_w = c.week_w() - if c.last { GAP + LAST } else { 0 };
    match window {
        Some(w) => {
            if c.bar > 0 {
                spans.extend(widgets::bar(t, w.used_now(now), c.bar, w.elapsed_pct(now)));
                spans.push(Span::raw(" "));
            }
            spans.push(widgets::pct_span(t, w.used_now(now)));
            spans.push(Span::raw(" ".repeat(GAP)));
            spans.push(Span::styled(
                fit(&crate::tui::pages::resets_in(w, now), IN),
                t.s_dim(),
            ));
            spans.push(Span::raw(" ".repeat(GAP)));
            spans.push(pace_cell(app, w, now));
        }
        None => {
            let (text, color) = no_data(app, acc);
            spans.push(Span::styled(fit(&text, week_w), Style::default().fg(color)));
        }
    }
    if c.last {
        spans.push(Span::raw(" ".repeat(GAP)));
        match last_four(app, &acc.key()) {
            Some((values, avg)) => {
                spans.push(Span::raw(" ".repeat(4 - values.len())));
                spans.extend(fmt::minibars(t, &values));
                let avg = avg.map_or("–".to_string(), |a| format!("{a:.0}%"));
                spans.push(Span::styled(fit_right(&avg, LAST - 4), t.s_text()));
            }
            None => spans.push(Span::styled(fit_right("–", LAST), t.s_faint())),
        }
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    match this_week(app, acc) {
        Some(s) => {
            spans.push(fmt::tokens_cell(t, s.tokens, TOK));
            spans.push(Span::raw(" "));
            if s.tokens == 0 {
                spans.push(Span::styled(fit_right("–", USD), t.s_faint()));
            } else {
                spans.push(fmt::money(t, &s, USD));
            }
        }
        None => {
            let mark = if app.analytics.loading { "…" } else { "–" };
            spans.push(Span::styled(fit_right(mark, TOK), t.s_faint()));
            spans.push(Span::raw(" "));
            spans.push(Span::styled(fit_right(mark, USD), t.s_faint()));
        }
    }
    Line::from(spans)
}

/// The two lines over the columns: which half is whose, then the names.
fn header(app: &App, c: &Cols) -> [Line<'static>; 2] {
    let t = &app.theme;
    let mut top = vec![Span::raw(" ".repeat(3 + c.name + 1))];
    top.extend(fmt::group_head(t, &fmt::ACCOUNT_HEAD, c.week_w()));
    top.push(Span::raw(" ".repeat(GAP)));
    top.extend(fmt::group_head(t, &fmt::COMPUTER_HEAD, c.computer_w()));

    let mut names = vec![Span::raw("   "), head(t, "ACCOUNT", c.name + 1)];
    let bar = if c.bar > 0 { c.bar + 1 } else { 0 };
    names.push(head(t, "WEEK", bar + PCT + GAP));
    names.push(head(t, "RESETS", IN + GAP));
    names.push(head(t, &fit_right("AT RESET", PACE), PACE));
    if c.last {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("LAST 4", LAST), LAST));
    }
    names.push(Span::raw(" ".repeat(GAP)));
    names.push(head(t, &fit_right("TOKENS", TOK), TOK + 1));
    names.push(head(t, &fit_right("VALUE", USD), USD));
    [Line::from(top), Line::from(names)]
}

/// What the list holds, top to bottom.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Item {
    Agent(Harness),
    Account(usize),
    Gap,
}

fn items(app: &App, roomy: bool) -> Vec<Item> {
    let mut out = Vec::new();
    let mut last = None;
    for (i, acc) in app.reg.accounts.iter().enumerate() {
        if last != Some(acc.harness) {
            if last.is_some() && roomy {
                out.push(Item::Gap);
            }
            out.push(Item::Agent(acc.harness));
            last = Some(acc.harness);
        }
        out.push(Item::Account(i));
    }
    out
}

/// This computer's headline numbers.
struct Numbers {
    week: Sum,
    month: Sum,
    day: Sum,
    /// The model with the most tokens over 30 days, and its share.
    top: Option<(String, f64)>,
}

/// The headline numbers, or what to say instead and whether it is a warning.
fn numbers(app: &App) -> Result<Numbers, (String, bool)> {
    let Some(d) = &app.analytics.data else {
        return Err((
            "Reading the agents' logs for this computer's tokens…".to_string(),
            false,
        ));
    };
    let usage = match &d.usage {
        Ok(u) if !u.entries.is_empty() => u,
        Ok(_) => {
            return Err((
                "No token usage on this computer yet. Use an agent, then press R.".to_string(),
                false,
            ))
        }
        Err(e) => return Err((format!("Could not read the agents' logs: {e}"), true)),
    };
    let today = d.today;
    let last = |n: i64| {
        let from = today - Duration::days(n - 1);
        data::sum(&usage.entries, |e| data::days(e, from, today))
    };
    let month = last(30);
    let top = data::groups(&usage.entries, data::GroupBy::Model, |e| {
        data::days(e, today - Duration::days(29), today)
    })
    .into_iter()
    .next()
    .map(|(model, s)| (model, s.tokens as f64 / month.tokens.max(1) as f64 * 100.0));
    Ok(Numbers {
        week: last(7),
        day: last(1),
        month,
        top,
    })
}

/// A value in the accent colour, or a `?` in the warning colour.
fn money(app: &App, s: &Sum) -> Span<'static> {
    let t = &app.theme;
    match s.dollars() {
        Some(v) => Span::styled(fmt::dollars(Some(v)), Style::default().fg(t.accent())),
        None => Span::styled("?", t.s(t.warn())),
    }
}

/// The headline as four tiles: value over 7 and 30 days, today's tokens and
/// the top model.
fn tiles(app: &App, n: &Numbers) -> Vec<[Line<'static>; 3]> {
    let t = &app.theme;
    let toks = |s: &Sum| Span::styled(format!("{} tokens", fmt::tokens(s.tokens)), t.s_faint());
    let mut items = vec![
        fmt::tile(t, money(app, &n.week), "last 7 days", toks(&n.week)),
        fmt::tile(t, money(app, &n.month), "last 30 days", toks(&n.month)),
        fmt::tile(
            t,
            Span::styled(fmt::tokens(n.day.tokens), t.s_text()),
            "tokens today",
            Span::styled(
                if n.day.tokens == 0 {
                    "nothing yet".to_string()
                } else {
                    fmt::dollars(n.day.dollars())
                },
                t.s_faint(),
            ),
        ),
    ];
    if let Some((model, share)) = &n.top {
        items.push(fmt::tile(
            t,
            Span::styled(model.clone(), t.s_text()),
            "top model, 30d",
            Span::styled(format!("{share:.0}% of tokens"), t.s_faint()),
        ));
    }
    items
}

/// The same numbers on one line, for a short screen.
fn compact(app: &App, n: &Numbers) -> Line<'static> {
    let t = &app.theme;
    let bold = |s: Span<'static>| {
        let style = s.style.add_modifier(Modifier::BOLD);
        Span::styled(s.content, style)
    };
    let mut spans = vec![
        bold(money(app, &n.week)),
        Span::styled(" 7 days   ", t.s_dim()),
        bold(money(app, &n.month)),
        Span::styled(" 30 days   ", t.s_dim()),
        bold(Span::styled(fmt::tokens(n.day.tokens), t.s_text())),
        Span::styled(" tokens today", t.s_dim()),
    ];
    if let Some((model, _)) = &n.top {
        spans.push(Span::styled("   top ", t.s_dim()));
        spans.push(Span::styled(model.clone(), t.s_text()));
    }
    Line::from(spans)
}

/// Draw the headline into the card's inside.
fn headline(f: &mut Frame, area: Rect, app: &App, short: bool) {
    let t = &app.theme;
    let n = match numbers(app) {
        Ok(n) => n,
        Err((text, warn)) => {
            let style = if warn { t.s(t.warn()) } else { t.s_dim() };
            f.render_widget(
                Paragraph::new(Span::styled(
                    widgets::truncate(&text, area.width as usize),
                    style,
                )),
                area,
            );
            return;
        }
    };
    let w = area.width as usize;
    let rows = if short {
        let line = Line::from(widgets::clip(compact(app, &n).spans, w));
        f.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, area.y, area.width, 1),
        );
        1
    } else {
        let items = tiles(app, &n);
        let min_w = (area.width / items.len() as u16).saturating_sub(2).max(14);
        super::tiles(f, area, &items, min_w) * 4 - 1
    };
    if let Some(line) = fmt::unpriced_line(t, &n.month, w) {
        if rows < area.height {
            f.render_widget(
                Paragraph::new(line),
                Rect::new(area.x, area.y + rows, area.width, 1),
            );
        }
    }
}

/// How tall the headline's inside is: tiles, or one line when `short`.
fn headline_h(app: &App, w: u16, short: bool) -> u16 {
    let Ok(n) = numbers(app) else {
        return 1;
    };
    let rows = if short {
        1
    } else {
        let count = tiles(app, &n).len();
        let min_w = (w / count as u16).saturating_sub(2).max(14);
        super::tiles_h(count, w, min_w)
    };
    rows + u16::from(!n.month.unpriced.is_empty())
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let now = Utc::now();
    let inner_w = area.width.saturating_sub(4);
    // Tiles when they fit on one row and leave room for the accounts.
    let short = area.height < 20 || {
        let h = headline_h(app, inner_w, false);
        h > 4
    };
    let head_h = headline_h(app, inner_w, short) + 2;
    let top = Rect::new(area.x, area.y, area.width, head_h.min(area.height));
    card(f, top, "This computer", t, None);
    if area.width > 50 {
        card_note(
            f,
            top,
            Line::from(Span::styled("API list prices", t.s_faint())),
            t,
        );
    }
    let inner = Rect::new(
        top.x + 2,
        top.y + 1,
        top.width.saturating_sub(4),
        top.height.saturating_sub(2),
    );
    headline(f, inner, app, short);

    // The accounts, as tall as they need, under a note that says whose
    // numbers are whose.
    let rest_y = area.y + top.height;
    let avail = (area.y + area.height).saturating_sub(rest_y + 1);
    if avail < 5 {
        return;
    }
    let tight = items(app, false).len() as u16;
    let inside = avail - 2;
    // The selected account in words, under a blank line, when there is room.
    let words = inside >= 2 + tight + 3;
    let rows_room = inside - 2 - if words { 3 } else { 0 };
    let roomy = items(app, true).len() as u16 <= rows_room;
    let list_items = items(app, roomy);
    let rows_h = (list_items.len() as u16).min(rows_room);
    let list_h = 2 + 2 + rows_h + if words { 3 } else { 0 };
    let list = Rect::new(area.x, rest_y, area.width, list_h);
    let focused = app.focus == Focus::Main;
    let inner = card(f, list, "Accounts", t, focused.then(|| t.accent()));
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

    let rows_h = rows_h as usize;
    let sel = app.row().min(app.reg.accounts.len().saturating_sub(1));
    let at = list_items
        .iter()
        .position(|i| *i == Item::Account(sel))
        .unwrap_or(0);
    let start = crate::tui::pages::scroll_start(at, list_items.len(), rows_h);
    for (k, item) in list_items.iter().enumerate().skip(start).take(rows_h) {
        let rect = Rect::new(inner.x, inner.y + 2 + (k - start) as u16, inner.width, 1);
        match *item {
            Item::Agent(h) => {
                let line = Line::from(vec![
                    Span::raw(" "),
                    Span::styled(
                        h.name(),
                        Style::default()
                            .fg(t.harness(h))
                            .add_modifier(Modifier::BOLD),
                    ),
                ]);
                f.render_widget(Paragraph::new(line), rect);
            }
            Item::Account(i) => {
                let selected = focused && i == sel;
                if selected {
                    paint_row(f, rect, row_style(app, true).1);
                }
                let acc = &app.reg.accounts[i];
                f.render_widget(Paragraph::new(row(app, acc, &c, selected, now)), rect);
                hits.add(rect, Action::Row(i));
            }
            Item::Gap => {}
        }
    }
    if list_items.len() > rows_h {
        crate::tui::pages::range_note(f, list, app, start + 1, start + rows_h, list_items.len());
    }
    if words {
        if let Some(acc) = app.reg.accounts.get(sel) {
            let y = inner.y + inner.height - 2;
            let lines = about(app, acc, now, inner.width as usize);
            f.render_widget(Paragraph::new(lines), Rect::new(inner.x, y, inner.width, 2));
        }
    }

    let note = "The week is the account's, from every computer on it. Tokens and value are this computer's since the week began.";
    let short = "Week: all computers. Tokens and value: this computer, this week.";
    let shortest = "Week: all computers. Tokens, value: this computer.";
    let room = area.width as usize;
    let text = [note, short, shortest]
        .into_iter()
        .find(|t| widgets::width(t) + 2 <= room)
        .unwrap_or(shortest);
    f.render_widget(
        Paragraph::new(Span::styled(format!(" {text}"), t.s_faint())),
        Rect::new(area.x, list.y + list.height, area.width, 1),
    );
}

/// The selected account in two lines: where its pace lands, and how full
/// its weeks got before they reset.
fn about(app: &App, acc: &Account, now: DateTime<Utc>, w: usize) -> Vec<Line<'static>> {
    let t = &app.theme;
    let win = acc.snapshot().and_then(data::followed);
    let pace = match (
        win,
        win.and_then(|w| crate::view::pace_text(w, now, app.settings.clock_24h)),
    ) {
        (_, Some((text, _))) => format!("{}: {text}.", acc.title()),
        (Some(w), None) if w.used_now(now) >= 99.5 => {
            format!("{}: the {} limit is used up.", acc.title(), w.label)
        }
        _ => format!("{}: not enough data for a projection yet.", acc.title()),
    };
    let history = match app
        .analytics
        .data
        .as_ref()
        .and_then(|d| d.quotas.get(&acc.key()))
    {
        Some(q) if !q.cycles.is_empty() => {
            let known: Vec<f64> = q.cycles.iter().filter_map(|c| c.used).collect();
            let early = q
                .cycles
                .iter()
                .filter(|c| c.kind == Some(crate::usage::resets::ResetKind::Early))
                .count();
            let mut text = format!("{} resets seen", q.cycles.len());
            // No average when no cycle's end was measured.
            if !known.is_empty() {
                let avg = known.iter().sum::<f64>() / known.len() as f64;
                text.push_str(&format!(" · {avg:.0}% used before a reset on average"));
            }
            if early > 0 {
                text.push_str(&format!(" · {early} came early"));
            }
            text
        }
        Some(q) if q.samples > 0 => format!(
            "{} samples since {}, no reset seen yet.",
            q.samples,
            q.first
                .map(fmt::local_day)
                .map(fmt::day)
                .unwrap_or_default()
        ),
        Some(_) => {
            "No samples yet: turn on sampling in Settings › General, under Usage.".to_string()
        }
        None => String::new(),
    };
    vec![
        Line::from(Span::styled(
            widgets::truncate(&format!(" {pace}"), w),
            t.s_text(),
        )),
        Line::from(Span::styled(
            widgets::truncate(&format!(" {history}"), w),
            t.s_dim(),
        )),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_fit_every_width_and_give_up_the_bar_first() {
        for w in 40..200 {
            let c = Cols::new(w);
            if w >= 53 {
                assert!(c.width() <= w, "{w}: {} {c:?}", c.width());
            }
            assert!(
                c.bar == 0 || (BAR_MIN..=BAR_MAX).contains(&c.bar),
                "{w}: {c:?}"
            );
            assert!(c.name <= NAME_MAX && (w < 53 || c.name >= 8), "{w}: {c:?}");
        }
        // 120 columns leave 89 inside the card: everything.
        let c = Cols::new(89);
        assert!(c.last && c.bar >= BAR_MIN, "{c:?}");
        // 100 leave 69: the percent without its bar, and the last cycles.
        let c = Cols::new(69);
        assert!(c.last && c.bar == 0, "{c:?}");
        // The smallest frame keeps the numbers and drops the extras.
        let c = Cols::new(53);
        assert!(!c.last && c.bar == 0, "{c:?}");
    }
}
