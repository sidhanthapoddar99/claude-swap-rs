//! The cycle table: the cycles of plan usage, each from one reset to the next
//! of any kind, newest first, under the filter on every tab. When each began and ended, how it ended, how full it got,
//! what it gained, and what this computer used in it and on which model. One
//! account's, or with Overview picked every account's, each with its name.
//! Enter or a double click on a row makes that cycle the filter of every tab.

use std::cell::Cell;
use std::time::{Duration, Instant};

use chrono::{DateTime, Datelike, NaiveDate, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{CycleRow, Listed, ResetKind, Sum};
use super::{chart, filter, fmt, Scope};
use crate::store::Account;
use crate::tui::app::{Action, App};
use crate::tui::pages::{dot, head, name_cell, paint_row, range_note, row_style};
use crate::tui::widgets::{self, card, card_note, fit, fit_right, width, Hits};

const GAP: usize = 2;
/// `28 Nov – 30 Dec`.
const DATES: usize = 15;
/// `30 Nov 14:00`, and with a 12-hour clock `30 Nov 12:00 pm`.
const TIME: usize = 15;
const PCT: usize = 4;
const PEAK: usize = 4;
/// Its heading.
const GAINED: usize = 6;
/// `restored`.
const ENDED: usize = 8;
const TOK: usize = 6;
const USD: usize = 7;
/// `97.4%`, and its heading.
const CACHE: usize = 5;
const PER: usize = 8;
const MODEL_MIN: usize = 12;
/// The dot before an account's name, and the widest the name is.
const DOT: usize = 2;
const NAME_MAX: usize = 16;
/// And the narrowest, so its heading stands clear of the next one.
const NAME_MIN: usize = 5;

/// The most rows it shows at once; the rest scroll.
pub const ROWS: u16 = 5;
/// The borders and the column names.
const FRAME: u16 = 3;
/// The least a tab keeps under the table: below it, the table gives up its
/// rows, down to one line.
const BODY_MIN: u16 = 12;
/// With this much left to the tab, the table has its group titles too.
const BODY_ROOMY: u16 = 16;

/// Two clicks on one row this close together pick it.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// Where the list stands between frames.
#[derive(Debug, Default)]
pub struct List {
    /// The arrows move through it, instead of through the accounts.
    pub focused: bool,
    pub row: usize,
    /// The first row shown. Drawing moves it only when another row is to be
    /// in view, and then no further than it must, so a row never slides from
    /// under a double click and the wheel is free to scroll away.
    top: Cell<usize>,
    /// The row last brought into view, and how many rows there were then: on
    /// another screen it has to be brought there again.
    held: Cell<Option<(usize, usize)>>,
    last_click: Option<(usize, Instant)>,
}

impl List {
    /// Move the picked row of `len`; positive is older.
    pub fn step(&mut self, by: i64, len: usize) {
        let last = len.saturating_sub(1) as i64;
        let from = self.row_in(len) as i64;
        self.row = from.saturating_add(by).clamp(0, last) as usize;
        self.last_click = None;
    }

    /// The picked row of a list now `len` long: a new read can shorten it.
    pub fn row_in(&self, len: usize) -> usize {
        self.row.min(len.saturating_sub(1))
    }

    /// Scroll it, and leave the picked row and the arrows as they are.
    pub fn scroll(&self, by: i64, len: usize) {
        let last = len.saturating_sub(1) as i64;
        let top = (self.top.get() as i64).saturating_add(by).clamp(0, last);
        self.top.set(top as usize);
    }

    /// Give the arrows back.
    pub fn leave(&mut self) {
        self.focused = false;
        self.last_click = None;
    }

    /// A click on a row picks it. Says whether it was the second of two.
    pub fn click(&mut self, row: usize, at: Instant) -> bool {
        self.row = row;
        self.focused = true;
        let double = self.last_click.is_some_and(|(before, then)| {
            before == row && at.saturating_duration_since(then) <= DOUBLE_CLICK
        });
        // A third click starts over.
        self.last_click = (!double).then_some((row, at));
        double
    }

    /// The first row to show of `len` in `room`, with `row` in view the
    /// first time it is asked for.
    fn first(&self, row: Option<usize>, len: usize, room: usize) -> usize {
        if room == 0 || len == 0 {
            return 0;
        }
        let mut first = self.top.get();
        let hold = row.map(|row| (row, room));
        if let Some((row, _)) = hold.filter(|_| hold != self.held.get()) {
            let row = row.min(len - 1);
            first = first.clamp((row + 1).saturating_sub(room), row);
        }
        let first = first.min(len.saturating_sub(room));
        self.top.set(first);
        self.held.set(hold);
        first
    }
}

/// The height of the table of `len` cycles over a tab, in the `room` rows both
/// have: every row up to [`ROWS`], fewer before the tab is too small, then one
/// line in place of the card. The same on every tab, so nothing jumps.
pub fn height(len: usize, room: u16) -> u16 {
    let rows = len.min(ROWS as usize) as u16;
    let spare = room.saturating_sub(BODY_MIN);
    // With none, a line in the card says so.
    let (full, least) = if rows == 0 {
        (FRAME, FRAME)
    } else {
        (FRAME + rows, FRAME + rows.min(2))
    };
    if spare < least {
        return room.min(1);
    }
    let h = full.min(spare);
    let titles = rows > 0 && h == full && room > h + BODY_ROOMY;
    h + u16::from(titles)
}

/// `3–10 Dec`, or `10 Dec–now`: the days every tab counts it by.
pub fn dates(c: &CycleRow, today: NaiveDate) -> String {
    let (first, last) = filter::cycle_days(c, today);
    match c.end {
        Some(_) => fmt::days(first, last),
        None => format!("{}–now", fmt::day(first)),
    }
}

/// The same for the list's column, which has no room for years: the rows
/// follow each other, so they say it by their order.
fn dates_short(c: &CycleRow, today: NaiveDate) -> String {
    let (first, last) = filter::cycle_days(c, today);
    if c.end.is_some() && first.year() != last.year() {
        format!("{} – {}", fmt::day(first), fmt::day(last))
    } else {
        dates(c, today)
    }
}

/// Column widths of the table. A narrow one gives up the peak, the dollars
/// per point, half the bar and the model, then the times of day, then the
/// bar, then the cache share, the value and what it gained.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cols {
    /// The account's name; zero leaves the column out.
    pub name: usize,
    /// The start and the end each with its time, else both dates in one.
    pub times: bool,
    pub bar: usize,
    pub peak: bool,
    pub gained: bool,
    /// The value goes before any of it is cut: half a number reads as
    /// another one.
    pub value: bool,
    pub cache: bool,
    pub per: bool,
    /// The top model takes every spare cell; zero leaves it out.
    pub model: usize,
}

impl Cols {
    /// `longest` is the longest name in an ACCOUNT column, or zero for none.
    pub fn new(w: usize, longest: usize) -> Cols {
        let full = Cols {
            name: if longest > 0 {
                longest.clamp(NAME_MIN, NAME_MAX)
            } else {
                0
            },
            times: true,
            bar: chart::BAR,
            peak: true,
            gained: true,
            value: true,
            cache: true,
            per: true,
            model: MODEL_MIN,
        };
        // Each gives up one thing more than the one before it.
        let mut c = full;
        let give: [fn(&mut Cols); 10] = [
            |c| c.peak = false,
            |c| c.per = false,
            |c| c.bar = chart::BAR / 2,
            |c| c.model = 0,
            |c| c.times = false,
            |c| c.bar = 0,
            |c| c.cache = false,
            |c| c.value = false,
            |c| c.gained = false,
            |_| (),
        ];
        for less in give {
            if let Some(spare) = w.checked_sub(c.width()) {
                // The top model takes every spare cell.
                if c.model > 0 {
                    c.model += spare;
                }
                return c;
            }
            less(&mut c);
        }
        // Then the name itself is cut.
        c.name = c.name.saturating_sub(c.width() - w.min(c.width()));
        c
    }

    fn name_w(&self) -> usize {
        if self.name > 0 {
            DOT + self.name + GAP
        } else {
            0
        }
    }

    fn when_w(&self) -> usize {
        if self.times {
            TIME + GAP + TIME
        } else {
            DATES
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
        self.used_w()
            + if self.peak { GAP + PEAK } else { 0 }
            + if self.gained { GAP + GAINED } else { 0 }
            + GAP
            + ENDED
    }

    fn computer_w(&self) -> usize {
        TOK + if self.value { 1 + USD } else { 0 }
            + if self.cache { GAP + CACHE } else { 0 }
            + if self.per { GAP + PER } else { 0 }
            + if self.model > 0 { GAP + self.model } else { 0 }
    }

    pub fn width(&self) -> usize {
        1 + self.name_w() + self.when_w() + GAP + self.account_w() + GAP + self.computer_w()
    }
}

fn header(app: &App, c: &Cols) -> [Line<'static>; 2] {
    let t = &app.theme;
    let mut top = vec![Span::raw(" ".repeat(1 + c.name_w() + c.when_w() + GAP))];
    top.extend(fmt::group_head(t, &fmt::ACCOUNT_HEAD, c.account_w()));
    top.push(Span::raw(" ".repeat(GAP)));
    top.extend(fmt::group_head(t, &fmt::COMPUTER_HEAD, c.computer_w()));
    let mut names = vec![Span::raw(" ")];
    if c.name > 0 {
        names.push(head(t, "ACCOUNT", c.name_w()));
    }
    if c.times {
        names.push(head(t, "START", TIME + GAP));
        names.push(head(t, "END", TIME + GAP));
    } else {
        names.push(head(t, "DATES", DATES + GAP));
    }
    names.push(head(t, "USED", c.used_w()));
    if c.peak {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("PEAK", PEAK), PEAK));
    }
    if c.gained {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("GAINED", GAINED), GAINED));
    }
    names.push(Span::raw(" ".repeat(GAP)));
    names.push(head(t, "ENDED", ENDED + GAP));
    names.push(head(t, &fit_right("TOKENS", TOK), TOK));
    if c.value {
        names.push(Span::raw(" "));
        names.push(head(t, &fit_right("VALUE", USD), USD));
    }
    if c.cache {
        names.push(Span::raw(" ".repeat(GAP)));
        names.push(head(t, &fit_right("CACHE", CACHE), CACHE));
    }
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
        let name = fmt::model(&m.model);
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

/// Whose cycle it is: the agent's dot and the name.
fn name(app: &App, l: &Listed, w: usize) -> Vec<Span<'static>> {
    match account(app, l) {
        Some(acc) => {
            let mut out = vec![dot(app, acc)];
            out.extend(name_cell(app, acc, w, false, true));
            out
        }
        None => vec![Span::styled(fit(l.account, DOT + w), app.theme.s_dim())],
    }
}

/// The account a row is of. None once it is removed, until the next load.
fn account<'a>(app: &'a App, l: &Listed) -> Option<&'a Account> {
    super::listed(app).iter().find(|a| a.key() == l.account)
}

/// The name of the account a row is of.
pub fn owner(app: &App, l: &Listed) -> String {
    account(app, l).map_or_else(|| l.account.to_string(), Account::title)
}

/// When the cycle began and ended, the one the tabs are filtered to in the
/// accent colour.
fn when(app: &App, row: &CycleRow, c: &Cols, chosen: bool) -> Vec<Span<'static>> {
    let t = &app.theme;
    let style = match (chosen, row.end) {
        (true, _) => t.s_accent().add_modifier(Modifier::BOLD),
        (false, None) => t.s_bold(),
        (false, Some(_)) => t.s_text(),
    };
    if !c.times {
        let today = fmt::local_day(Utc::now());
        return vec![Span::styled(fit(&dates_short(row, today), DATES), style)];
    }
    let time = |at: DateTime<Utc>| {
        let clock = fmt::clock(at, app.settings.clock_24h);
        fit(&format!("{} {clock}", fmt::day(fmt::local_day(at))), TIME)
    };
    vec![
        Span::styled(time(row.start), style),
        Span::raw(" ".repeat(GAP)),
        Span::styled(row.end.map_or(fit("now", TIME), time), style),
    ]
}

fn line(app: &App, l: &Listed, c: &Cols, picked: bool, chosen: bool) -> Line<'static> {
    let t = &app.theme;
    let row = l.row;
    let (mark, _) = row_style(app, picked);
    let mut spans = vec![mark];
    if c.name > 0 {
        spans.extend(name(app, l, c.name));
        spans.push(Span::raw(" ".repeat(GAP)));
    }
    spans.extend(when(app, row, c, chosen));
    spans.push(Span::raw(" ".repeat(GAP)));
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
    if c.gained {
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.push(gained(app, row));
    }
    spans.push(Span::raw(" ".repeat(GAP)));
    let (word, style) = ended(app, row);
    spans.push(Span::styled(fit(word, ENDED), style));
    spans.push(Span::raw(" ".repeat(GAP)));
    spans.extend(computer(app, row, c));
    if c.model > 0 {
        spans.push(Span::raw(" ".repeat(GAP)));
        spans.extend(models(app, row, c.model));
    }
    Line::from(spans)
}

/// Every rise in the cycle added up.
fn gained(app: &App, row: &CycleRow) -> Span<'static> {
    let t = &app.theme;
    let (text, style) = if row.readings == 0 {
        ("–".to_string(), t.s_faint())
    } else {
        (format!("{:.0}%", row.gained), t.s_text())
    };
    Span::styled(fit_right(&text, GAINED), style)
}

/// How much of what was sent came from the cache.
fn cache(app: &App, s: &Sum) -> Span<'static> {
    let t = &app.theme;
    match s.detail.cache_pct() {
        Some(pct) => Span::styled(fit_right(&fmt::cache_pct(pct), CACHE), t.s_text()),
        None => Span::styled(fit_right("–", CACHE), t.s_faint()),
    }
}

/// This computer's tokens, value, cache share and dollars per point gained. A dash for
/// unknown, `0` and `$0.00` for known to be nothing, `…` while loading.
fn computer(app: &App, row: &CycleRow, c: &Cols) -> Vec<Span<'static>> {
    let t = &app.theme;
    let cells = |tok: &str, usd: &str, cache: &str, per: &str| {
        let mut out = vec![Span::styled(fit_right(tok, TOK), t.s_faint())];
        if c.value {
            out.push(Span::raw(" "));
            out.push(Span::styled(fit_right(usd, USD), t.s_faint()));
        }
        if c.cache {
            out.push(Span::raw(" ".repeat(GAP)));
            out.push(Span::styled(fit_right(cache, CACHE), t.s_faint()));
        }
        if c.per {
            out.push(Span::raw(" ".repeat(GAP)));
            out.push(Span::styled(fit_right(per, PER), t.s_faint()));
        }
        out
    };
    match &row.tokens {
        Some(s) if s.tokens > 0 => {
            let mut out = vec![fmt::tokens_cell(t, s.tokens, TOK)];
            if c.value {
                out.push(Span::raw(" "));
                out.push(fmt::money(t, s, USD));
            }
            if c.cache {
                out.push(Span::raw(" ".repeat(GAP)));
                out.push(cache(app, s));
            }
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
        Some(_) => cells("0", "$0.00", "–", "–"),
        None if app.analytics.loading => cells("…", "…", "…", "…"),
        None => cells("–", "–", "–", "–"),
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

/// The rows that stand out: the one the tabs are filtered to, and the one the
/// crosshair of the chart is in.
#[derive(Debug, Clone, Copy, Default)]
pub struct Marks {
    pub chosen: Option<usize>,
    pub under: Option<usize>,
}

const TITLE: &str = "Cycles · newest first";

/// Draw the table in the height [`height`] gave it.
pub fn draw(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    rows: &[Listed],
    marks: Marks,
) {
    let t = &app.theme;
    let list = &app.analytics.cycles;
    if area.height == 0 || area.width == 0 {
        return;
    }
    // Under the rows, so a click beside them still takes the list.
    hits.add(area, Action::AnalyticsCycles);
    if area.height < FRAME {
        return one_line(f, area, app, hits, scope, rows, marks);
    }
    let accent = list.focused.then(|| t.accent());
    let inner = card(f, area, TITLE, t, accent);
    if rows.is_empty() {
        let said = widgets::truncate(&none(app, scope), inner.width.saturating_sub(1) as usize);
        f.render_widget(
            Paragraph::new(Span::styled(format!(" {said}"), t.s_dim())),
            inner,
        );
        return;
    }
    let hint = if list.focused {
        "↑↓ move · ⏎ picks · esc"
    } else {
        "c or double-click picks one"
    };
    if area.width as usize > width(hint) + width(TITLE) + 8 {
        card_note(f, area, Line::from(Span::styled(hint, t.s_dim())), t);
    }
    let names = rows.iter().map(|l| width(&owner(app, l)) + tag_w(app, l));
    let longest = if scope.is_account() {
        0
    } else {
        names.max().unwrap_or(0)
    };
    let c = Cols::new(inner.width as usize, longest);
    let [titles, names] = header(app, &c);
    let header = if inner.height > 1 + rows.len().min(ROWS as usize) as u16 {
        vec![titles, names]
    } else {
        vec![names]
    };
    let head_h = header.len() as u16;
    if inner.height <= head_h {
        return;
    }
    f.render_widget(
        Paragraph::new(header),
        Rect::new(inner.x, inner.y, inner.width, head_h),
    );
    let room = (inner.height - head_h) as usize;
    let first = list.first(anchor(list, rows, marks), rows.len(), room);
    let picked = lit(list, rows, marks);
    for (i, row) in rows.iter().enumerate().skip(first).take(room) {
        let y = inner.y + head_h + (i - first) as u16;
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let (picked, chosen) = (picked == Some(i), marks.chosen == Some(i));
        paint_row(f, rect, row_style(app, picked).1);
        f.render_widget(Paragraph::new(line(app, row, &c, picked, chosen)), rect);
        hits.add(rect, Action::AnalyticsCycle(i));
    }
    if rows.len() > room {
        let last = (first + room).min(rows.len());
        range_note(f, area, app, first + 1, last, rows.len());
    }
}

/// The room an agent's command takes after a name, in a theme whose colours
/// do not tell the agents apart.
fn tag_w(app: &App, l: &Listed) -> usize {
    match account(app, l) {
        Some(acc) if !app.theme.agents_by_colour() => 1 + width(acc.harness.spec().bins[0]),
        _ => 0,
    }
}

/// The row to bring into view: the picked one while the list has the arrows,
/// else the cycle the tabs are filtered to.
fn anchor(list: &List, rows: &[Listed], marks: Marks) -> Option<usize> {
    if list.focused {
        Some(list.row_in(rows.len()))
    } else {
        marks.chosen
    }
}

/// The row that is lit: the picked one while the list has the arrows, else
/// the one under the crosshair, else the filter's.
fn lit(list: &List, rows: &[Listed], marks: Marks) -> Option<usize> {
    if list.focused {
        anchor(list, rows, marks)
    } else {
        marks.under.or(marks.chosen)
    }
}

/// Why there are no rows, and what the tabs show when a cycle was asked for.
fn none(app: &App, scope: &Scope) -> String {
    let state = &app.analytics;
    if state.data.is_none() {
        return "reading the limits' history…".to_string();
    }
    let mut said = match scope.acc {
        Some(acc) => format!("no cycles recorded for {}", acc.title()),
        None => "no cycles recorded yet".to_string(),
    };
    let view = state.view_for(scope.key());
    if state.view.is_cycle() && !view.is_cycle() {
        said.push_str(&format!(" · showing {}", filter::Choice::of(view).word()));
    }
    said
}

/// The table on one line, for a screen with no room for its card: one cycle,
/// its place in the list, and the key that moves through them. The wheel, the
/// arrows and a double click work on it as on the card.
fn one_line(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    rows: &[Listed],
    marks: Marks,
) {
    let t = &app.theme;
    let list = &app.analytics.cycles;
    let key = if list.focused { "↑↓" } else { "c" };
    let (mark, style) = row_style(app, list.focused);
    let mut left = vec![
        mark,
        Span::styled(key, t.s_accent()),
        Span::styled(" cycles  ", t.s_dim()),
    ];
    let line = Rect::new(area.x, area.y, area.width, 1);
    if rows.is_empty() {
        left.push(Span::styled(none(app, scope), t.s_dim()));
        let left = widgets::clip(left, area.width as usize);
        f.render_widget(Paragraph::new(Line::from(left)), line);
        return;
    }
    paint_row(f, line, style);
    let first = list.first(anchor(list, rows, marks), rows.len(), 1);
    let i = marks.under.filter(|_| !list.focused).unwrap_or(first);
    let l = &rows[i.min(rows.len() - 1)];
    if !scope.is_account() {
        left.extend(name(app, l, width(&owner(app, l)).min(NAME_MAX)));
        left.push(Span::raw(" "));
    }
    let today = fmt::local_day(Utc::now());
    let style = if marks.chosen == Some(i) {
        t.s_accent().add_modifier(Modifier::BOLD)
    } else {
        t.s_bold()
    };
    left.push(Span::styled(dates(l.row, today), style));
    if let Some(used) = l.row.used_at_end {
        let style = t.s(chart::level(t, used)).add_modifier(Modifier::BOLD);
        left.push(Span::styled(format!("  {used:.0}%"), style));
    }
    let (word, style) = ended(app, l.row);
    left.push(Span::styled(format!("  {word}"), style));
    let place = format!("{} of {} ", i + 1, rows.len());
    let pw = (width(&place) as u16).min(area.width);
    let w = area.width.saturating_sub(pw + 1);
    f.render_widget(
        Paragraph::new(Line::from(widgets::clip(left, w as usize))),
        Rect::new(area.x, area.y, w, 1),
    );
    f.render_widget(
        Paragraph::new(Span::styled(place, t.s_dim())),
        Rect::new(area.x + area.width - pw, area.y, pw, 1),
    );
    hits.add(line, Action::AnalyticsCycle(i));
}

/// The reset that ended a cycle, in a word.
fn ended(app: &App, row: &CycleRow) -> (&'static str, Style) {
    let t = &app.theme;
    let style = match row.end_kind {
        None | Some(ResetKind::Restored | ResetKind::Partial | ResetKind::Unclear) => t.s(t.info()),
        Some(ResetKind::Planned) => t.s_dim(),
        Some(ResetKind::Early) => t.s(t.warn()).add_modifier(Modifier::BOLD),
    };
    (crate::usage::cycles::ended(row.end_kind), style)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cycle_columns_fit_and_spare_width_goes_to_the_model() {
        for longest in [0, 4, 8, 30] {
            for w in 40..220 {
                let c = Cols::new(w, longest);
                // From the narrowest page on, nothing is cut.
                if w >= 53 {
                    assert!(c.width() <= w, "{w} {longest}: {} {c:?}", c.width());
                    assert_eq!(c.name > 0, longest > 0, "{w}: {c:?}");
                }
                if c.model > 0 {
                    assert_eq!(c.width(), w, "{w}: {c:?}");
                    assert!(c.model >= MODEL_MIN);
                }
                assert!(c.bar <= chart::BAR && c.name <= NAME_MAX);
            }
        }
        // Wide: everything, and a long model column.
        let c = Cols::new(156, 0);
        assert!(
            c.peak && c.per && c.bar == chart::BAR && c.model > 40,
            "{c:?}"
        );
        // The cache share outlasts all but the value and what was gained: a
        // screen of 120 columns, which leaves the table 91, has it with
        // every length of name.
        for longest in 0..=30 {
            assert!(Cols::new(91, longest).cache, "{longest}");
            for w in 53..220 {
                let c = Cols::new(w, longest);
                let more = c.peak || c.per || c.times || c.bar > 0 || c.model > 0;
                assert!(c.cache || !more, "{w} {longest}: {c:?}");
                assert!(c.value && c.gained || !c.cache, "{w} {longest}: {c:?}");
            }
        }
        // A narrow one with names still has the dates, the percent, the end
        // and the tokens.
        assert!(Cols::new(54, 6).name == 6);
    }

    #[test]
    fn the_table_has_five_rows_at_most_and_shrinks_to_one_line() {
        // Five rows of any longer list, with the titles when there is room.
        assert_eq!(height(5, 60), 9);
        assert_eq!(height(400, 60), 9);
        assert_eq!(height(3, 60), 7);
        assert_eq!(height(0, 60), 3);
        for len in [0, 1, 2, 3, 5, 9] {
            let mut before = 0;
            for room in 0..60 {
                let h = height(len, room);
                // A taller screen never takes a row away, and there is always
                // a line of it.
                assert!(h >= before, "{len} {room}");
                assert!(h >= 1 || room == 0, "{len} {room}");
                // More than a line only once the tab has its rows.
                assert!(h <= 1 || room - h >= BODY_MIN, "{len} {room}: {h}");
                before = h;
            }
        }
    }

    #[test]
    fn two_quick_clicks_on_one_row_are_a_double_click() {
        let t0 = Instant::now();
        let ms = |n| t0 + Duration::from_millis(n);
        let mut list = List::default();
        assert!(!list.click(2, ms(0)));
        assert_eq!((list.row, list.focused), (2, true));
        assert!(list.click(2, ms(400)), "within the time");
        assert!(!list.click(2, ms(500)), "a third click starts over");
        assert!(!list.click(2, ms(901)), "too slow");
        assert!(!list.click(3, ms(950)), "another row");
        assert!(list.click(3, ms(1000)));
    }

    #[test]
    fn the_list_scrolls_only_as_far_as_it_must() {
        let mut list = List::default();
        assert_eq!(list.first(Some(list.row), 10, 4), 0);
        list.step(3, 10);
        assert_eq!(list.first(Some(list.row), 10, 4), 0, "still in view");
        list.step(1, 10);
        assert_eq!(list.first(Some(list.row), 10, 4), 1);
        // A click on a row in view moves nothing under the pointer.
        list.click(2, Instant::now());
        assert_eq!(list.first(Some(list.row), 10, 4), 1);
        list.step(100, 10);
        assert_eq!((list.row, list.first(Some(list.row), 10, 4)), (9, 6));
        list.step(-100, 10);
        assert_eq!((list.row, list.first(Some(list.row), 10, 4)), (0, 0));
        // Fewer rows than before, and none at all.
        list.row = 9;
        assert_eq!(list.first(Some(list.row), 3, 4), 0);
        assert_eq!(list.first(Some(list.row), 0, 4), 0);
        // And no room to show any.
        assert_eq!(list.first(Some(2), 10, 0), 0);
    }

    #[test]
    fn the_wheel_scrolls_without_the_picked_row() {
        let mut list = List::default();
        assert_eq!(list.first(Some(0), 10, 4), 0);
        list.scroll(3, 10);
        assert_eq!((list.row, list.focused), (0, false));
        // It stays where the wheel put it, frame after frame.
        assert_eq!(list.first(Some(0), 10, 4), 3);
        assert_eq!(list.first(Some(0), 10, 4), 3);
        list.scroll(100, 10);
        assert_eq!(list.first(Some(0), 10, 4), 6);
        // Until the table has another height: then the row is sought again.
        assert_eq!(list.first(Some(0), 10, 2), 0);
        list.scroll(6, 10);
        // The arrows bring their row back into view.
        list.step(1, 10);
        assert_eq!(list.first(Some(list.row), 10, 4), 1);
    }

    #[test]
    fn a_list_that_shortened_steps_from_its_last_row() {
        let mut list = List {
            row: 8,
            ..List::default()
        };
        assert_eq!(list.row_in(3), 2);
        list.step(-1, 3);
        assert_eq!(list.row, 1);
    }

    #[test]
    fn keys_between_two_clicks_make_them_two_single_ones() {
        let t0 = Instant::now();
        let soon = t0 + Duration::from_millis(100);
        let mut list = List::default();
        list.click(2, t0);
        list.leave();
        assert!(!list.click(2, soon), "left in between");
        list.step(1, 9);
        list.step(-1, 9);
        assert!(!list.click(2, soon), "moved in between");
    }
}
