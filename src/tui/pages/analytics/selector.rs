//! The account selector: the top block of the page. One table, its first
//! row "Overview" for every account together, then one row per account.
//! The row picked here is what the tabs under it show.
//!
//! Each row has two halves, labelled over the columns: the account's
//! current period as the vendor counts it, from every computer on the
//! account (the bar, when it resets, where the pace lands), and what this
//! computer used of it since the account's latest reset.

use chrono::{DateTime, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, CycleRow, Sum};
use super::{chart, fmt};
use crate::model::{Window, WindowKind};
use crate::store::Account;
use crate::tui::app::{Action, App, Focus};
use crate::tui::pages::{
    dot, even_pace, head, name_cell, no_data, paint_row, range_note, row_style,
};
use crate::tui::widgets::{self, card, fit, fit_right, Hits};
use crate::usage::resets::JITTER;

const GAP: usize = 2;
const PCT: usize = 4;
/// The period's name after the percent, when the periods differ: `month`.
const WORD: usize = 5;
/// How long until the reset: `1d 23h`, `23h 59m`.
const IN: usize = 7;
const PACE: usize = 8;
const TOK: usize = 6;
/// The longest an amount is written out: `$26,804+`.
const VALUE_MAX: usize = 8;
/// The narrowest the value column is: its name.
const USD_MIN: usize = 5;
const BAR_MIN: usize = 6;
const NAME_MIN: usize = 10;
const NAME_MAX: usize = 22;
/// The mark of the selection, and the dot: `▌● `.
const LEAD: usize = 3;
/// Accounts the block always has room for, when there are that many.
const MIN_ACCOUNTS: u16 = 4;

/// Column widths for a table `w` cells wide. A narrow table gives up the
/// agent's name first, since the dot's colour still says it, then the bar,
/// since the percent beside it stays, then the tokens. The value is never
/// cut: half an amount reads as another one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    pub name: usize,
    /// Zero leaves the agent's name out.
    pub agent: usize,
    /// Zero leaves the bar out.
    pub bar: usize,
    /// Spare cells between the account's half and this computer's, so the
    /// table ends at the card's right edge with a bar that stays short.
    pub pad: usize,
    /// Each row names its period, because they are not all weeks.
    pub word: bool,
    /// Zero leaves the tokens out.
    pub tok: usize,
    /// As wide as the widest amount.
    pub usd: usize,
}

impl Cols {
    /// `longest` is the longest name in the list, `agent` the longest
    /// agent's name.
    pub fn new(w: usize, longest: usize, agent: usize, word: bool, usd: usize) -> Cols {
        let name_want = longest.clamp(NAME_MIN, NAME_MAX);
        let usd = usd.max(USD_MIN);
        let fixed = |agent: usize, tok: usize| {
            LEAD + if agent > 0 { GAP + agent } else { 0 }
                + GAP
                + PCT
                + if word { 1 + WORD } else { 0 }
                + GAP
                + IN
                + GAP
                + PACE
                + GAP
                + if tok > 0 { tok + 1 } else { 0 }
                + usd
        };
        for (agent, bar, tok) in [
            (agent, true, TOK),
            (0, true, TOK),
            (0, false, TOK),
            (0, false, 0),
        ] {
            let Some(room) = w.checked_sub(fixed(agent, tok) + NAME_MIN) else {
                continue;
            };
            // The name takes what it needs first; the bar gets the rest.
            let name = NAME_MIN + room.min(name_want - NAME_MIN);
            let left = room - (name - NAME_MIN);
            if bar && left < BAR_MIN + 1 {
                continue;
            }
            // The short bar of the page; what is left over goes between
            // the halves, so the numbers end at the card's right edge.
            let bar = if bar { (left - 1).min(chart::BAR) } else { 0 };
            let pad = left - if bar > 0 { bar + 1 } else { 0 };
            return Cols {
                name,
                agent,
                bar,
                pad,
                word,
                tok,
                usd,
            };
        }
        Cols {
            name: w.saturating_sub(fixed(0, 0)).max(6),
            agent: 0,
            bar: 0,
            pad: 0,
            word,
            tok: 0,
            usd,
        }
    }

    /// The bar, the percent and the period's name.
    fn period_w(&self) -> usize {
        let bar = if self.bar > 0 { self.bar + 1 } else { 0 };
        bar + PCT + if self.word { 1 + WORD } else { 0 }
    }

    /// From the bar to the end of the account's own half.
    fn account_w(&self) -> usize {
        self.period_w() + GAP + IN + GAP + PACE
    }

    fn computer_w(&self) -> usize {
        self.usd + if self.tok > 0 { self.tok + 1 } else { 0 }
    }

    /// Everything left of the account's half.
    fn lead_w(&self) -> usize {
        LEAD + self.name + if self.agent > 0 { GAP + self.agent } else { 0 } + GAP
    }

    #[cfg(test)]
    pub fn width(&self) -> usize {
        self.lead_w() + self.account_w() + GAP + self.pad + self.computer_w()
    }
}

/// The account a selector row stands for: none for the Overview row.
pub fn account(app: &App, row: usize) -> Option<&Account> {
    row.checked_sub(1).and_then(|i| super::listed(app).get(i))
}

/// The window an account is followed by, while it is signed in and its
/// last reading still describes the cycle running now.
pub(super) fn window<'a>(app: &App, acc: &'a Account, now: DateTime<Utc>) -> Option<&'a Window> {
    if !app.derived.logged_in.contains(&acc.key()) {
        return None;
    }
    data::current_window(acc, now)
}

/// Signed in, with a reading that no longer describes now: the fetch
/// failed, or the window rolled over since.
pub(super) fn stale(app: &App, acc: &Account, now: DateTime<Utc>) -> bool {
    app.derived.logged_in.contains(&acc.key())
        && acc.snapshot().and_then(data::followed).is_some()
        && window(app, acc, now).is_none()
}

/// What a stale account says in place of its numbers.
pub(super) fn stale_text(acc: &Account, now: DateTime<Utc>) -> String {
    let read = acc
        .snapshot()
        .map(|s| crate::model::ago(s.fetched_at, now))
        .unwrap_or_default();
    format!("stale · read {read} · press u")
}

/// A period's name in a word: `week`, `month`, `day`, `5h`.
pub fn period_word(w: &Window) -> String {
    match w.kind {
        WindowKind::Weekly | WindowKind::WeeklyScoped => "week".to_string(),
        WindowKind::Monthly => "month".to_string(),
        WindowKind::Daily => "day".to_string(),
        _ => match w.window_secs {
            Some(s) if s >= 86_400 && s % 86_400 == 0 => format!("{}d", s / 86_400),
            Some(s) if s >= 3_600 => format!("{}h", s / 3_600),
            _ => "–".to_string(),
        },
    }
}

/// This computer's tokens and dollars on `acc` in its current cycle: since
/// its latest reset, as the cycle table counts it.
pub fn this_period(app: &App, acc: &Account) -> Option<Sum> {
    let now = Utc::now();
    open_cycle(app, acc, window(app, acc, now)?, now)?
        .tokens
        .clone()
}

/// The cycle in progress of `acc`, whose limit is `w` now, with what this
/// computer used in it. `None` until the page has read it, and when a reset
/// came since: the cycle that began there is not read yet.
fn open_cycle<'a>(
    app: &'a App,
    acc: &Account,
    w: &Window,
    now: DateTime<Utc>,
) -> Option<&'a CycleRow> {
    let d = app.analytics.data.as_ref()?;
    let start = app.cycle_starts.of(acc, w, now)?;
    d.open_cycle(&acc.key())
        .filter(|c| start.reset.is_none_or(|r| (c.start - r).abs() <= JITTER))
}

/// Where the pace lands at the reset, in words that fit eight cells: an
/// estimate, so `~`, and a dash until enough of the cycle has passed.
fn pace_cell(app: &App, acc: &Account, w: &Window, now: DateTime<Utc>) -> Span<'static> {
    let t = &app.theme;
    let (text, color) = match pace(app, acc, w, now) {
        Pace::UsedUp => ("used up".to_string(), t.bad()),
        Pace::RunsOut => ("runs out".to_string(), t.bad()),
        Pace::Lands(p) => (format!("~{p:.0}%"), chart::level(t, p)),
        Pace::Unknown => ("–".to_string(), t.faint()),
    };
    Span::styled(fit_right(&text, PACE), Style::default().fg(color))
}

enum Pace {
    UsedUp,
    RunsOut,
    Lands(f64),
    Unknown,
}

pub(super) fn projection(app: &App, acc: &Account, w: &Window, now: DateTime<Utc>) -> Option<f64> {
    let start = app.cycle_starts.of(acc, w, now)?;
    start.lands(
        &app.window_end(acc, w, now)?.for_pace(w),
        acc.snapshot()?.fetched_at,
    )
}

/// The projection from the last reading, as of when it was taken.
fn pace(app: &App, acc: &Account, w: &Window, now: DateTime<Utc>) -> Pace {
    let lands = projection(app, acc, w, now);
    match lands {
        _ if w.used_now(now) >= 99.5 => Pace::UsedUp,
        Some(p) if p > 100.0 => Pace::RunsOut,
        Some(p) => Pace::Lands(p),
        None => Pace::Unknown,
    }
}

/// This computer's tokens and value, or a dash, or `…` while loading.
fn computer_cells(app: &App, sum: Option<&Sum>, c: &Cols) -> Vec<Span<'static>> {
    let t = &app.theme;
    let faint = |text: &str, w| Span::styled(fit_right(text, w), t.s_faint());
    let (tokens, value) = match sum {
        Some(s) if s.tokens > 0 => (
            fmt::tokens_cell(t, s.tokens, c.tok),
            fmt::money(t, s, c.usd),
        ),
        // Known to be nothing, which is not the same as unknown.
        Some(_) => (faint("0", c.tok), faint("$0.00", c.usd)),
        None => {
            let mark = if app.analytics.loading { "…" } else { "–" };
            (faint(mark, c.tok), faint(mark, c.usd))
        }
    };
    if c.tok > 0 {
        vec![tokens, Span::raw(" "), value]
    } else {
        vec![value]
    }
}

fn row(app: &App, acc: &Account, c: &Cols, selected: bool, now: DateTime<Utc>) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, selected);
    let mut spans = vec![mark, dot(app, acc)];
    // Without the agent column, a theme with no colour still names it.
    spans.extend(name_cell(app, acc, c.name, selected, c.agent == 0));
    if c.agent > 0 {
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.push(Span::styled(fit(acc.harness.name(), c.agent), t.s_dim()));
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    match window(app, acc, now) {
        Some(w) => {
            let used = w.used_now(now);
            if c.bar > 0 {
                let even = even_pace(app, acc, w, now);
                spans.extend(chart::dots(t, used, c.bar, even));
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(
                format!("{:>3.0}%", used.clamp(0.0, 999.0)),
                Style::default()
                    .fg(chart::level(t, used))
                    .add_modifier(Modifier::BOLD),
            ));
            if c.word {
                spans.push(Span::raw(" "));
                spans.push(Span::styled(fit(&period_word(w), WORD), t.s_faint()));
            }
            spans.push(Span::raw(" ".repeat(GAP)));
            spans.push(Span::styled(
                fit(
                    &crate::tui::pages::fit_countdown(
                        crate::tui::pages::resets_in(app, acc, w, now),
                        IN,
                    ),
                    IN,
                ),
                t.s_dim(),
            ));
            spans.push(Span::raw(" ".repeat(GAP)));
            spans.push(pace_cell(app, acc, w, now));
        }
        None if stale(app, acc, now) => {
            let text = stale_text(acc, now);
            spans.push(Span::styled(fit(&text, c.account_w()), t.s(t.warn())));
        }
        None => {
            let (text, color) = no_data(app, acc);
            spans.push(Span::styled(
                fit(&text, c.account_w()),
                Style::default().fg(color),
            ));
        }
    }
    spans.push(Span::raw(" ".repeat(GAP + c.pad)));
    spans.extend(computer_cells(app, this_period(app, acc).as_ref(), c));
    Line::from(spans)
}

/// How many accounts are out of their limit or run out before its reset, or
/// how many there are when none does.
fn standing(app: &App, now: DateTime<Utc>) -> (String, Style) {
    let t = &app.theme;
    let accounts = super::listed(app);
    let (mut out, mut short) = (0, 0);
    for acc in accounts {
        match window(app, acc, now).map(|w| pace(app, acc, w, now)) {
            Some(Pace::UsedUp) => out += 1,
            Some(Pace::RunsOut) => short += 1,
            _ => {}
        }
    }
    let mut words = Vec::new();
    if out > 0 {
        words.push(format!("{out} used up"));
    }
    if short > 0 {
        words.push(format!("{short} runs out"));
    }
    if words.is_empty() {
        let n = accounts.len();
        let s = if n == 1 { "" } else { "s" };
        (format!("{n} account{s}"), t.s_dim())
    } else {
        (words.join(" · "), t.s(t.bad()))
    }
}

/// The Overview row: how many accounts are short of their limit, and this
/// computer's tokens and value over every account's current period.
fn overview_row(app: &App, c: &Cols, selected: bool, now: DateTime<Utc>) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, selected);
    let name_style = if selected {
        t.s_bold()
    } else {
        t.s_text().add_modifier(Modifier::BOLD)
    };
    let mut spans = vec![
        mark,
        Span::raw("  "),
        Span::styled(fit("Overview", c.name), name_style),
    ];
    if c.agent > 0 {
        spans.push(Span::raw(" ".repeat(GAP + c.agent)));
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    let (text, style) = standing(app, now);
    spans.push(Span::styled(fit(&text, c.account_w()), style));
    spans.push(Span::raw(" ".repeat(GAP + c.pad)));
    spans.extend(computer_cells(app, every_period(app).as_ref(), c));
    Line::from(spans)
}

/// What this computer used of every account's period in progress.
fn every_period(app: &App) -> Option<Sum> {
    let accounts = super::listed(app).iter();
    accounts
        .filter_map(|a| this_period(app, a))
        .reduce(|mut a, s| {
            a.merge(&s);
            a
        })
}

/// The two lines over the columns: which half is whose, then the names.
fn header(app: &App, c: &Cols) -> [Line<'static>; 2] {
    let t = &app.theme;
    // The label says what time its columns are over, which the filter below
    // does not change. It may start in the spare cells before them, and the
    // shortest takes what it lacks from the rule beside it.
    let room = c.pad + c.computer_w();
    let fits = |n: &&&str| widgets::width(n) <= room;
    let label = fmt::CYCLE_HEAD.iter().find(fits);
    let label = label
        .or(fmt::CYCLE_HEAD.last())
        .copied()
        .unwrap_or_default();
    let label_w = widgets::width(label).max(c.computer_w());
    let over = label_w.saturating_sub(room);
    let mut top = vec![Span::raw(" ".repeat(c.lead_w()))];
    top.extend(fmt::group_head(t, &fmt::ACCOUNT_HEAD, c.account_w() - over));
    top.push(Span::raw(" ".repeat(GAP + room + over - label_w)));
    top.extend(fmt::group_head(t, &[label], label_w));

    let mut names = vec![Span::raw(" ".repeat(LEAD)), head(t, "ACCOUNT", c.name)];
    if c.agent > 0 {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, "AGENT", c.agent));
    }
    names.push(Span::raw(" ".repeat(GAP)));
    let period = if c.word { "LIMIT" } else { "WEEKLY LIMIT" };
    names.push(head(t, period, c.period_w() + GAP));
    names.push(head(t, "RESETS", IN + GAP));
    names.push(head(t, &fit_right("AT RESET", PACE), PACE));
    names.push(Span::raw(" ".repeat(GAP + c.pad)));
    if c.tok > 0 {
        names.push(head(t, &fit_right("TOKENS", c.tok), c.tok + 1));
    }
    names.push(head(t, &fit_right("VALUE", c.usd), c.usd));
    [Line::from(top), Line::from(names)]
}

/// The columns for the accounts there are, in `w` cells.
fn cols(app: &App, w: usize) -> Cols {
    let accounts = super::listed(app);
    // Without colour, a name may carry its agent's command after it.
    let tag = |a: &Account| {
        if app.theme.agents_by_colour() {
            0
        } else {
            1 + widgets::width(a.harness.spec().bins[0])
        }
    };
    let longest = accounts
        .iter()
        .map(|a| widgets::width(&a.title()) + tag(a))
        .chain([widgets::width("Overview")])
        .max()
        .unwrap_or(NAME_MIN);
    let agent = accounts
        .iter()
        .map(|a| widgets::width(a.harness.name()))
        .max()
        .unwrap_or(0);
    // Every period a week: the header says so once. Otherwise each row
    // names its own, so a month is never read as a week.
    let now = Utc::now();
    let windows: Vec<&Window> = accounts
        .iter()
        .filter_map(|a| window(app, a, now))
        .collect();
    let weeks = !windows.is_empty() && windows.iter().all(|w| period_word(w) == "week");
    let usd = accounts
        .iter()
        .filter_map(|a| this_period(app, a))
        .chain(every_period(app))
        .map(|s| widgets::width(&fmt::value(&s, VALUE_MAX)))
        .max()
        .unwrap_or(USD_MIN);
    let c = Cols::new(w, longest, agent, !weeks, usd);
    // Too narrow to say "weekly" over the column: each row says it.
    if !c.word && c.period_w() + GAP < widgets::width("WEEKLY LIMIT") + 1 {
        return Cols::new(w, longest, agent, true, usd);
    }
    c
}

/// A page shorter than this gives the rows to the tabs: the picked row alone
/// stands over them.
const SHORT: u16 = 22;

/// How tall the block is in a page `page_h` rows tall: every row when they
/// fit in about 40% of the page, never fewer than four accounts' worth; on a
/// short page, one.
pub fn height(app: &App, page_h: u16) -> u16 {
    if page_h < SHORT {
        return 1;
    }
    block_h(super::listed(app).len() as u16, page_h)
}

fn block_h(n: u16, page_h: u16) -> u16 {
    // Borders, the two header lines and the Overview row.
    let frame = 2 + 2 + 1;
    let want = frame + n;
    let floor = frame + n.min(MIN_ACCOUNTS);
    let share = page_h * 2 / 5;
    // The tabs under it keep the strip and a few rows of their own.
    want.min(floor.max(share))
        .min(page_h.saturating_sub(6))
        .max(frame.min(page_h))
}

/// The picked row on a line of its own: the name, where it stands, what this
/// computer used of its cycle, and its place among the rows. What does not
/// fit is left out whole, the least needed first.
fn one_line(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let now = Utc::now();
    let sel = app.row();
    let (mark, style) = row_style(app, true);
    paint_row(f, area, style);
    hits.add(area, Action::Row(sel));
    let acc = account(app, sel);
    let mut left = vec![mark];
    let mut facts: Vec<Vec<Span<'static>>> = Vec::new();
    let sum = match acc {
        Some(acc) => {
            left.push(dot(app, acc));
            let name_w = widgets::width(&acc.title()).min(NAME_MAX);
            left.extend(name_cell(app, acc, name_w, true, false));
            match window(app, acc, now) {
                Some(w) => {
                    let used = w.used_now(now);
                    let style = t.s(chart::level(t, used)).add_modifier(Modifier::BOLD);
                    facts.push(vec![
                        Span::styled(format!("{used:.0}%"), style),
                        Span::styled(format!(" of the {}", period_word(w)), t.s_dim()),
                    ]);
                    let left = crate::tui::pages::resets_in(app, acc, w, now);
                    facts.push(vec![Span::styled(format!("resets {left}"), t.s_dim())]);
                }
                None if stale(app, acc, now) => {
                    facts.push(vec![Span::styled(stale_text(acc, now), t.s(t.warn()))]);
                }
                None => {
                    let (text, color) = no_data(app, acc);
                    facts.push(vec![Span::styled(text, t.s(color))]);
                }
            }
            this_period(app, acc)
        }
        None => {
            left.push(Span::styled(" Overview", t.s_bold()));
            let (text, style) = standing(app, now);
            facts.push(vec![Span::styled(text, style)]);
            every_period(app)
        }
    };
    if let Some(s) = sum.filter(|s| s.tokens > 0) {
        facts.push(vec![
            Span::styled(fmt::value(&s, VALUE_MAX), t.s_text()),
            Span::styled(" this cycle", t.s_dim()),
        ]);
    }
    let rows = super::listed(app).len() + 1;
    let place = Line::from(vec![
        Span::styled("↑↓", t.s_accent()),
        Span::styled(format!(" {} of {rows} ", sel + 1), t.s_dim()),
    ]);
    let place_w = widgets::line_width(&place);
    let w = (area.width as usize).saturating_sub(place_w + 1);
    loop {
        let mut line = left.clone();
        for fact in &facts {
            line.push(Span::raw("  "));
            line.extend(fact.iter().cloned());
        }
        if facts.is_empty() || widgets::line_width(&Line::from(line.clone())) <= w {
            let line = Line::from(widgets::clip(line, w));
            f.render_widget(Paragraph::new(line), area);
            break;
        }
        facts.pop();
    }
    let x = area.x + area.width.saturating_sub(place_w as u16);
    f.render_widget(
        Paragraph::new(place),
        Rect::new(x, area.y, area.width.min(place_w as u16), 1),
    );
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    if area.height == 1 {
        return one_line(f, area, app, hits);
    }
    let t = &app.theme;
    let now = Utc::now();
    let focused = app.focus == Focus::Main;
    let inner = card(f, area, "Accounts", t, focused.then(|| t.accent()));
    if inner.height < 3 {
        return;
    }
    let c = cols(app, inner.width as usize);
    let [groups, names] = header(app, &c);
    let line = |k: u16| Rect::new(inner.x, inner.y + k, inner.width, 1);
    f.render_widget(Paragraph::new(groups), line(0));
    f.render_widget(Paragraph::new(names), line(1));

    let sel = app.row();
    let rect = line(2);
    if sel == 0 {
        paint_row(f, rect, row_style(app, true).1);
    }
    f.render_widget(Paragraph::new(overview_row(app, &c, sel == 0, now)), rect);
    hits.add(rect, Action::Row(0));

    // The accounts under it scroll; the Overview row stays.
    let accounts = super::listed(app);
    let room = inner.height.saturating_sub(3) as usize;
    let start = crate::tui::pages::scroll_start(sel.saturating_sub(1), accounts.len(), room);
    for (k, acc) in accounts.iter().enumerate().skip(start).take(room) {
        let selected = sel == k + 1;
        let rect = line(3 + (k - start) as u16);
        if selected {
            paint_row(f, rect, row_style(app, true).1);
        }
        f.render_widget(Paragraph::new(row(app, acc, &c, selected, now)), rect);
        hits.add(rect, Action::Row(k + 1));
    }
    if accounts.len() > room && room > 0 {
        let last = (start + room).min(accounts.len());
        range_note(f, area, app, start + 1, last, accounts.len());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_fit_every_width_and_give_up_the_agent_first() {
        for word in [false, true] {
            for w in 50..200 {
                let c = Cols::new(w, 18, 11, word, 7);
                if w >= 54 {
                    assert!(c.width() <= w, "{w}: {} {c:?}", c.width());
                }
                assert!(c.bar == 0 || c.bar >= BAR_MIN, "{w}: {c:?}");
                assert!(c.bar <= chart::BAR, "{w}: {c:?}");
                // With a bar, the table reaches the card's right edge.
                if c.bar > 0 {
                    assert_eq!(c.width(), w, "{w}: {c:?}");
                }
                assert!(c.name <= NAME_MAX, "{w}: {c:?}");
            }
        }
        // 120 columns leave 89 inside the card: everything.
        let c = Cols::new(89, 12, 11, false, 7);
        assert!(c.agent == 11 && c.bar >= BAR_MIN, "{c:?}");
        // 100 leave 69: the agent's name goes, the bar stays.
        let c = Cols::new(69, 12, 11, false, 7);
        assert!(c.agent == 0 && c.bar >= BAR_MIN, "{c:?}");
        // Short names leave the bar the room, never the name more than it
        // needs.
        let c = Cols::new(129, 8, 11, true, 7);
        assert_eq!(c.name, NAME_MIN, "{c:?}");
        assert_eq!(c.width(), 129, "{c:?}");
    }

    #[test]
    fn a_period_says_what_it_is() {
        let w = |kind, secs| Window {
            kind,
            label: String::new(),
            used_pct: 0.0,
            resets_at: None,
            window_secs: secs,
        };
        assert_eq!(period_word(&w(WindowKind::Weekly, None)), "week");
        assert_eq!(period_word(&w(WindowKind::Monthly, None)), "month");
        assert_eq!(period_word(&w(WindowKind::Session, Some(18_000))), "5h");
        assert_eq!(period_word(&w(WindowKind::Other, Some(3 * 86_400))), "3d");
    }

    #[test]
    fn the_block_keeps_four_accounts_and_gives_the_rest_to_the_tabs() {
        // 2 borders, 2 header lines, the Overview row: 5, then the rows.
        // Few accounts: all of them, however tall the page.
        assert_eq!(block_h(3, 34), 8);
        assert_eq!(block_h(3, 80), 8);
        // Many: four at the least, else about 40% of the page.
        assert_eq!(block_h(12, 24), 9);
        assert_eq!(block_h(12, 34), 13);
        assert_eq!(block_h(12, 60), 17);
        // A page too short for both still leaves the tabs their rows.
        assert_eq!(block_h(12, 12), 6);
    }
}
