//! Analytics: how much of each account's cycle went, and what this
//! computer got out of it in tokens and list-price dollars.
//!
//! Two blocks. The top one picks what to look at: "Overview" for every
//! account together, or one account (see `selector`). The tabs under it
//! show that pick, each in its own module:
//!
//! 1. Summary: this computer's headline numbers; an account's limits.
//! 2. % usage: one account's percent over time as a chart, or every
//!    account's as sparklines.
//! 3. Tokens: stacked bars a day or a week, and the picked bar's split.
//! 4. Spaces: herdr spaces and project folders by value.
//! 5. Activity: a year of days as a heatmap, with streaks.
//!
//! 6. Global resets: the complete announcement history, independent of usage.
//!
//! One time filter holds for the five usage tabs (see `filter`), set from the bar
//! under the tabs (see `bar`) or from the cycle table under that (see
//! `cycles`). Both are there on the usage tabs.
//!
//! The percentages are the account's, from every computer that uses it. The
//! tokens and dollars are this computer's, read from the agents' own logs.
//! Reading the logs can take seconds, so `data::load` runs on a thread and
//! the page shows the last load until the next one lands.

use chrono::{DateTime, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use crate::store::Account;
use crate::tui::app::{Action, App};
use crate::tui::widgets::{width, Hits};
use crate::usage::ledger::Entry;

mod activity;
mod bar;
mod chart;
mod cycles;
pub mod data;
mod filter;
mod fmt;
#[cfg(test)]
mod frames;
mod global_history;
mod input;
mod kinds;
mod percent;
mod readout;
mod rows;
mod selector;
mod spaces;
#[cfg(test)]
mod state_tests;
mod summary;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod time_tests;
mod tokens;

pub use data::GroupBy;
pub use filter::{Choice, Filter, Per, View};
pub use selector::account as picked_account;
pub use spaces::folders_len;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tab {
    #[default]
    Summary,
    Usage,
    Tokens,
    Spaces,
    Activity,
    GlobalResets,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::Summary,
        Tab::Usage,
        Tab::Tokens,
        Tab::Spaces,
        Tab::Activity,
        Tab::GlobalResets,
    ];

    #[cfg(test)]
    fn usage_tabs() -> impl Iterator<Item = Self> + Clone {
        Self::ALL
            .into_iter()
            .filter(|tab| *tab != Self::GlobalResets)
    }

    pub fn title(self) -> &'static str {
        match self {
            Tab::Summary => "Summary",
            Tab::Usage => "% usage",
            Tab::Tokens => "Tokens",
            Tab::Spaces => "Spaces",
            Tab::Activity => "Activity",
            Tab::GlobalResets => "Global resets",
        }
    }

    pub fn index(self) -> usize {
        Tab::ALL.iter().position(|t| *t == self).unwrap_or(0)
    }

    /// The tab `dir` steps away, round the end.
    pub fn step(self, dir: i64) -> Tab {
        let n = Tab::ALL.len() as i64;
        Tab::ALL[(self.index() as i64 + dir).rem_euclid(n) as usize]
    }
}

/// Where the last chart drew its cells, so a key or the pointer finds the
/// column it means.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Grid {
    pub x: u16,
    pub w: u16,
    /// The column of the latest reading: where a crosshair starts.
    pub latest: u16,
}

impl Grid {
    /// The chart's column under a screen column, at its edge past it.
    pub fn cell(self, column: u16) -> u16 {
        column.saturating_sub(self.x).min(self.w.saturating_sub(1))
    }
}

/// What the page remembers between frames.
#[derive(Debug, Default)]
pub struct State {
    pub tab: Tab,
    pub global_row: usize,
    /// The last load, kept on screen while the next one runs.
    pub data: Option<data::Data>,
    pub loading: bool,
    /// The one time filter, read by every usage tab through [`State::view_for`].
    view: View,
    /// The last filter by dates: what it goes back to when a cycle is left,
    /// or the pick has none.
    plain: View,
    /// Whether averages and bars are a day's or a week's.
    pub per: Per,
    pub group: GroupBy,
    /// The picked bar of the Tokens chart, counted back from the newest,
    /// and how many the last frame drew.
    pub pick: usize,
    pub bars: std::cell::Cell<usize>,
    /// The first folder shown on the Spaces tab.
    pub scroll: usize,
    /// The first account shown on the % usage tab of Overview.
    pub accounts: usize,
    /// The cycle table.
    pub cycles: cycles::List,
    /// The column of the % chart its crosshair is pinned to, and the one the
    /// pointer is over, which goes first.
    pub cursor: Option<u16>,
    pub hover: Option<u16>,
    pub grid: std::cell::Cell<Grid>,
    drag: Option<input::Drag>,
    /// The accounts the page leaves out, disabled or hidden here: the
    /// Overview pick counts none of their tokens, readings or cycles. The
    /// dashboard sets it on every reload.
    pub left_out: std::collections::HashSet<String>,
}

/// The groupings the Tokens tab offers: one account's tokens split by
/// account or by agent would be one bar of one colour.
pub fn groupings(scoped: bool) -> &'static [GroupBy] {
    if scoped {
        &[GroupBy::Model, GroupBy::Space, GroupBy::Kind]
    } else {
        &GroupBy::ALL
    }
}

impl State {
    /// The filter in use for the pick. A picked cycle is one account's: for
    /// another one it is that account's latest cycle. An account with no
    /// cycles has the dates chosen before.
    pub fn view_for(&self, account: Option<&str>) -> &View {
        match &self.view.filter {
            Filter::LatestCycle | Filter::Cycle(_) if self.lacks_cycles(account) => &self.plain,
            Filter::Cycle(c) if account.is_some_and(|a| a != c.account) => &filter::LATEST,
            // A cycle of an account the page leaves out is no longer offered.
            Filter::Cycle(c) if account.is_none() && self.left_out.contains(&c.account) => {
                &filter::LATEST
            }
            _ => &self.view,
        }
    }

    /// Known to have no cycles, which is not so before the first load.
    pub fn lacks_cycles(&self, account: Option<&str>) -> bool {
        self.data
            .as_ref()
            .is_some_and(|d| !d.has_cycles(account, &self.left_out))
    }

    /// Is a cycle the filter in use?
    pub fn on_cycle(&self, account: Option<&str>) -> bool {
        self.view_for(account).is_cycle()
    }

    /// Filter every usage tab to `view`.
    pub fn set_view(&mut self, view: View) {
        self.pan_to(view);
        self.cursor = None;
        self.drag = None;
    }

    /// Move the window: the pointer and a drag in progress stay.
    fn pan_to(&mut self, view: View) {
        if view == self.view {
            return;
        }
        if !view.is_cycle() {
            self.plain = view.clone();
        }
        self.view = view;
        self.cursor = None;
        self.pick = 0;
        self.scroll = 0;
    }

    /// Leave the cycle: back to the filter before it.
    pub fn leave_cycle(&mut self) {
        self.set_view(self.plain.clone());
    }

    /// The filter after the one in use. An account with no cycles has none
    /// to go to.
    pub fn next_view(&self, account: Option<&str>) -> View {
        let next = Choice::of(self.view_for(account)).next();
        if next == Choice::Cycle && self.lacks_cycles(account) {
            return next.next().view();
        }
        next.view()
    }

    /// Show another tab; the cycle table gives the arrows back.
    pub fn show(&mut self, tab: Tab) {
        if tab != self.tab {
            self.tab = tab;
            self.cycles.leave();
            self.let_go();
        }
    }

    /// Forget where the pointer is and what it holds: what was under it is
    /// about to be drawn somewhere else, or not at all.
    pub fn let_go(&mut self) {
        self.hover = None;
        self.drag = None;
    }

    pub fn set_per(&mut self, per: Per) {
        if per != self.per {
            self.per = per;
            self.pick = 0;
        }
    }

    /// Move the picked bar: positive is newer.
    pub fn move_pick(&mut self, dir: i64) {
        // From a bar there is: a narrower window can have fewer.
        let last = self.bars.get().saturating_sub(1) as i64;
        let from = (self.pick as i64).min(last);
        self.pick = (from - dir).clamp(0, last) as usize;
    }

    /// The grouping in use: the one chosen, or by model when the chosen
    /// one is not offered for the pick.
    pub fn group_for(&self, scoped: bool) -> GroupBy {
        if groupings(scoped).contains(&self.group) {
            self.group
        } else {
            GroupBy::Model
        }
    }

    /// The next grouping of those offered.
    pub fn next_group(&mut self, scoped: bool) {
        let list = groupings(scoped);
        let at = list.iter().position(|g| *g == self.group_for(scoped));
        self.group = list[at.map_or(0, |i| (i + 1) % list.len())];
    }

    /// The scrolled lists start again from the top, for a new pick.
    pub fn picked(&mut self) {
        self.scroll = 0;
        self.accounts = 0;
        self.cycles = cycles::List::default();
        self.cursor = None;
        self.let_go();
    }

    /// Move the crosshair: positive is newer. It starts where the pointer
    /// is, or at the latest reading.
    pub fn move_cursor(&mut self, dir: i64) {
        let grid = self.grid.get();
        let from = match (self.hover.take(), self.cursor) {
            (Some(x), _) | (None, Some(x)) => i64::from(x),
            (None, None) => i64::from(grid.latest),
        };
        let last = i64::from(grid.w.saturating_sub(1));
        // From a column there is: the screen can have become narrower.
        self.cursor = Some((from.min(last) + dir).clamp(0, last) as u16);
    }
}

/// Whose usage the tabs show: every account's, or the picked one's.
pub(super) struct Scope<'a> {
    pub acc: Option<&'a Account>,
    key: Option<String>,
    /// The accounts this page leaves out, disabled or hidden here: the
    /// Overview row's totals do not count them.
    left_out: &'a std::collections::HashSet<String>,
}

impl<'a> Scope<'a> {
    pub fn of(app: &'a App) -> Scope<'a> {
        let acc = selector::account(app, app.row());
        Scope {
            acc,
            key: acc.map(Account::key),
            left_out: &app.analytics.left_out,
        }
    }

    /// Is this ledger row the picked account's, or with none picked, one
    /// of an account the page counts?
    pub fn keeps(&self, e: &Entry) -> bool {
        match self.key.as_deref() {
            Some(k) => e.account == k,
            None => !self.left_out.contains(&e.account),
        }
    }

    /// Is it the pick's, and of a day the filter covers?
    pub fn in_span(&self, e: &Entry, span: &filter::Span) -> bool {
        self.keeps(e) && data::days(e, span.first, span.last)
    }

    pub fn is_account(&self) -> bool {
        self.acc.is_some()
    }

    pub fn key(&self) -> Option<&str> {
        self.key.as_deref()
    }
}

/// Said on the Overview pick when this computer's tokens are all of
/// accounts the page leaves out.
pub(super) const LEFT_OUT_ONLY: &str =
    "This computer's token usage is all on accounts this page leaves out";

/// The accounts this page lists: enabled and shown on Analytics.
pub(super) fn listed(app: &App) -> &[Account] {
    &app.on(crate::tui::app::Page::Analytics).accounts
}

/// The rows of the cycle table: the picked account's, or every account's, the
/// newest first.
fn cycle_rows(app: &App) -> Vec<data::Listed<'_>> {
    let Some(d) = &app.analytics.data else {
        return Vec::new();
    };
    match selector::account(app, app.row()) {
        Some(acc) => d.listed(std::iter::once(acc.key())),
        None => d.listed(listed(app).iter().map(Account::key)),
    }
}

/// The row of the cycle table the arrows are on.
pub fn cycle_row(app: &App) -> usize {
    app.analytics.cycles.row_in(cycle_rows(app).len())
}

/// What the filter is resolved against on the tab shown: the % chart goes
/// back to the first reading, the other tabs to the first day in the logs.
fn context(app: &App, now: DateTime<Utc>) -> filter::Ctx<'_> {
    let scope = Scope::of(app);
    let data = app.analytics.data.as_ref();
    let history = data.zip(scope.key()).and_then(|(d, k)| d.history.get(k));
    filter::Ctx {
        now,
        today: data.map_or_else(|| fmt::local_day(now), |d| d.today),
        oldest: data.and_then(|d| match app.analytics.tab {
            Tab::Usage => d
                .first_reading(scope.key(), &app.analytics.left_out)
                .map(fmt::local_day),
            _ => d.first_day(|e| scope.keeps(e)),
        }),
        cycles: cycle_rows(app),
        deadline: history.and_then(|h| {
            let acc = scope.acc?;
            let expected =
                selector::window(app, acc, now).and_then(|w| app.window_end(acc, w, now)?.expected);
            expected.map(|e| e.at).or(h.series.deadline)
        }),
        account: scope.key,
    }
}

/// The time the filter in use covers on the tab shown, or why that is not
/// known.
fn shown(app: &App) -> Result<filter::Span, String> {
    let ctx = context(app, Utc::now());
    filter::resolve(app.analytics.view_for(ctx.account.as_deref()), &ctx)
}

/// Say why the filter has no time to show, and how to pick another.
pub(super) fn no_span(f: &mut Frame, area: Rect, app: &App, why: &str) {
    super::empty(f, area, app, why, &["Press r for another filter."]);
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let history = app.analytics.tab == Tab::GlobalResets;
    if history || listed(app).is_empty() {
        strip(f, Rect::new(area.x, area.y, area.width, 1), app, hits);
        let body = Rect::new(
            area.x,
            area.y + 1,
            area.width,
            area.height.saturating_sub(1),
        );
        if history {
            global_history::draw(f, body, app, hits);
        } else if app.reg.accounts.is_empty() {
            super::no_accounts(f, body, app);
        } else {
            super::all_left_out(f, body, app);
        }
        return;
    }
    if area.height < 8 {
        return;
    }
    let scope = Scope::of(app);
    let rows = cycle_rows(app);
    let top_h = selector::height(app, area.height);
    selector::draw(f, Rect::new(area.x, area.y, area.width, top_h), app, hits);
    let strip_y = area.y + top_h;
    strip(f, Rect::new(area.x, strip_y, area.width, 1), app, hits);
    // The bar, then the cycle table, then the tab, with a blank row under the
    // strip when the page can spare it.
    let room = area.height - top_h - 2;
    let table_h = cycles::height(rows.len(), room);
    let blank = u16::from(room - table_h > ROOMY);
    let bar_y = strip_y + 1 + blank;
    let table = Rect::new(area.x, bar_y + 1, area.width, table_h);
    let body = Rect::new(
        area.x,
        table.y + table_h,
        area.width,
        room - table_h - blank,
    );
    let span = shown(app);
    let chosen = filter::cycle_index(app.analytics.view_for(scope.key()), &rows);
    let owner = chosen
        .filter(|_| !scope.is_account())
        .map(|i| cycles::owner(app, &rows[i]));
    let bar = Rect::new(area.x, bar_y, area.width, 1);
    bar::draw(f, bar, app, hits, &scope, &span, owner.as_deref());
    // The tab first: the table marks the cycle its crosshair is in.
    let at = tab(f, body, app, hits, &scope, span);
    let marks = cycles::Marks {
        chosen,
        under: at.and_then(|at| rows.iter().position(|l| l.row.holds(at))),
    };
    cycles::draw(f, table, app, hits, &scope, &rows, marks);
}

/// With this much left to the tab, a blank row goes over the filter bar.
const ROOMY: u16 = 18;

/// The tab shown, under the filter bar and the cycle table. Returns the time
/// its crosshair stands at, when it has one.
fn tab(
    f: &mut Frame,
    body: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    span: Result<filter::Span, String>,
) -> Option<DateTime<Utc>> {
    let span = match (app.analytics.tab, span) {
        // It says by itself why it has nothing to show.
        (Tab::Usage, span) => return percent::draw(f, body, app, hits, scope, &span),
        (_, Ok(span)) => span,
        (_, Err(why)) => {
            // Nothing read yet comes first, and says so itself.
            if usage_or_say(f, body, app, scope).is_some() {
                no_span(f, body, app, &why);
            }
            return None;
        }
    };
    match app.analytics.tab {
        Tab::GlobalResets => return None,
        Tab::Summary => summary::draw(f, body, app, scope, &span),
        Tab::Tokens => tokens::draw(f, body, app, hits, scope, &span),
        Tab::Spaces => spaces::draw(f, body, app, scope, &span),
        Tab::Usage | Tab::Activity => activity::draw(f, body, app, hits, scope, &span),
    }
    None
}

/// The average a day or a week over `span`, from the first day the logs
/// have: the days before it were not read, so they are not zeros.
pub(super) fn average(
    app: &App,
    scope: &Scope,
    span: &filter::Span,
    sum: &data::Sum,
) -> Option<data::Sum> {
    let first = app.analytics.data.as_ref()?.first_day(|e| scope.keeps(e))?;
    let days = (span.last - span.first.max(first)).num_days() + 1;
    app.analytics.per.average(sum, days)
}

/// `avg 4.2M a day`, with `write` for the number. Nothing for one day by
/// the day, which would say its total again.
pub(super) fn average_words(
    app: &App,
    scope: &Scope,
    span: &filter::Span,
    sum: &data::Sum,
    write: impl Fn(&data::Sum) -> String,
) -> String {
    let per = app.analytics.per;
    if span.days() == 1 && per == Per::Day {
        return String::new();
    }
    match average(app, scope, span, sum) {
        Some(avg) => format!("avg {} a {}", write(&avg), per.word()),
        None => format!("no {} to average", per.word()),
    }
}

/// The tabs, the keys that switch them, and how fresh the numbers are.
fn strip(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let state = &app.analytics;
    let end = area.x + area.width;
    let mut x = area.x + 1;
    for tab in Tab::ALL {
        let label = if area.width < 67 {
            tab.title().to_string()
        } else {
            format!(" {} ", tab.title())
        };
        let w = width(&label) as u16;
        if x + w > end {
            break;
        }
        let style = if tab == state.tab {
            Style::default()
                .fg(t.on_accent())
                .bg(t.accent())
                .add_modifier(Modifier::BOLD)
        } else {
            t.s_dim()
        };
        let rect = Rect::new(x, area.y, w, 1);
        f.render_widget(Paragraph::new(Span::styled(label, style)), rect);
        hits.add(rect, Action::AnalyticsTab(tab.index()));
        x += w + 1;
    }
    // How fresh the numbers are, at the right; the keys if there is room.
    let now = Utc::now();
    let status = if state.tab == Tab::GlobalResets {
        Span::raw("")
    } else if state.loading {
        Span::styled("reading the agents' logs…", t.s(t.info()))
    } else if let Some(d) = &state.data {
        Span::styled(
            format!("read {}", crate::model::ago(d.loaded_at, now)),
            t.s_dim(),
        )
    } else {
        Span::raw("")
    };
    let keys = "⇥ next tab";
    let sw = width(&status.content) as u16;
    let kw = width(keys) as u16;
    let mut right = end;
    if sw > 0 && x + 2 + sw <= right {
        right -= sw;
        f.render_widget(Paragraph::new(status), Rect::new(right, area.y, sw, 1));
    }
    if x + 2 + kw + 3 <= right {
        f.render_widget(
            Paragraph::new(Span::styled(keys, t.s_dim())),
            Rect::new(x + 2, area.y, kw, 1),
        );
    }
}

/// This computer's usage when it is loaded and the pick has some.
/// Otherwise say why not, in the middle of `area`, and return `None`.
pub(super) fn usage_or_say<'a>(
    f: &mut Frame,
    area: Rect,
    app: &'a App,
    scope: &Scope,
) -> Option<&'a data::Usage> {
    let state = &app.analytics;
    match state.data.as_ref().map(|d| &d.usage) {
        Some(Ok(u)) if u.entries.iter().any(|e| scope.keeps(e)) => Some(u),
        Some(Ok(u)) if !u.entries.is_empty() => {
            match scope.acc {
                Some(acc) => super::empty(
                    f,
                    area,
                    app,
                    &format!("No token usage on {} from this computer", acc.title()),
                    &[
                        "Its percentages come from every computer; the tokens only from this one.",
                        "Pick Overview above for every account's usage here.",
                    ],
                ),
                None => super::empty(
                    f,
                    area,
                    app,
                    LEFT_OUT_ONLY,
                    &["Show one here from its menu on the Accounts page: press v there."],
                ),
            }
            None
        }
        Some(Ok(_)) => {
            super::empty(
                f,
                area,
                app,
                "No token usage on this computer yet",
                &[
                    "cswap reads Claude Code, Codex, Antigravity and Grok Build logs.",
                    "Use an agent, then press R to read them again.",
                ],
            );
            None
        }
        Some(Err(e)) => {
            super::empty(
                f,
                area,
                app,
                "Could not read the agents' logs",
                &[e.as_str(), "Press R to try again."],
            );
            None
        }
        None => {
            super::empty(
                f,
                area,
                app,
                "Reading the agents' logs…",
                &["The first read of a long history can take a few seconds."],
            );
            None
        }
    }
}

/// Headline tiles side by side, as many to a row as fit at `min_w` cells
/// each, the rows under each other. Returns how many rows it drew.
pub(super) fn tiles(f: &mut Frame, area: Rect, items: &[[Line<'static>; 3]], min_w: u16) -> u16 {
    if items.is_empty() || area.width == 0 {
        return 0;
    }
    let per_row = ((area.width + 2) / (min_w + 2)).clamp(1, items.len() as u16);
    let rows = (items.len() as u16).div_ceil(per_row);
    let tile_w = (area.width + 2) / per_row - 2;
    for (i, item) in items.iter().enumerate() {
        let (row, col) = (i as u16 / per_row, i as u16 % per_row);
        let y = area.y + row * 4;
        if y + 3 > area.y + area.height {
            return row;
        }
        let rect = Rect::new(area.x + col * (tile_w + 2), y, tile_w, 3);
        // A long name is cut with an ellipsis, never wrapped.
        let lines: Vec<Line> = item
            .iter()
            .map(|l| Line::from(crate::tui::widgets::clip(l.spans.clone(), tile_w as usize)))
            .collect();
        f.render_widget(Paragraph::new(lines), rect);
    }
    rows
}

/// The height `tiles` needs for `n` tiles in `w` cells.
pub(super) fn tiles_h(n: usize, w: u16, min_w: u16) -> u16 {
    let per_row = ((w + 2) / (min_w + 2)).clamp(1, n.max(1) as u16);
    let rows = (n as u16).div_ceil(per_row);
    rows * 4 - 1
}

/// A line of choices, `key  one  two  three`, with the current one lit.
/// A click on a choice picks it. Returns the width it took.
#[allow(clippy::too_many_arguments)]
pub(super) fn choices(
    f: &mut Frame,
    at: (u16, u16),
    app: &App,
    hits: &mut Hits,
    key: &str,
    items: &[&str],
    current: Option<usize>,
    action: impl Fn(usize) -> Action,
) -> u16 {
    let t = &app.theme;
    let (mut x, y) = at;
    let start = x;
    let kw = width(key) as u16;
    f.render_widget(
        Paragraph::new(Span::styled(key.to_string(), t.s_accent())),
        Rect::new(x, y, kw, 1),
    );
    x += kw + 1;
    for (i, item) in items.iter().enumerate() {
        let w = width(item) as u16 + 2;
        let style = if Some(i) == current {
            Style::default()
                .fg(t.text())
                .bg(t.raised())
                .add_modifier(Modifier::BOLD)
        } else {
            t.s_dim()
        };
        let rect = Rect::new(x, y, w, 1);
        f.render_widget(
            Paragraph::new(Span::styled(format!(" {item} "), style)),
            rect,
        );
        hits.add(rect, action(i));
        x += w;
    }
    x - start
}
