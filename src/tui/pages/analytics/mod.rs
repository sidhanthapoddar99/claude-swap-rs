//! Analytics: how much of each account's period went, and what this
//! computer got out of it in tokens and list-price dollars.
//!
//! Two blocks. The top one picks what to look at: "Overview" for every
//! account together, or one account (see `selector`). The tabs under it
//! show that pick, each in its own module:
//!
//! 1. Summary: this computer's headline numbers; an account's limits.
//! 2. % usage: one account's percent over time as a chart, and its cycles;
//!    or every account's as sparklines.
//! 3. Tokens: daily stacked bars and the picked day's split.
//! 4. Spaces: herdr spaces and project folders by value.
//! 5. Activity: a year of days as a heatmap, with streaks.
//!
//! The percentages are the account's, from every computer that uses it. The
//! tokens and dollars are this computer's, read from the agents' own logs.
//! Reading the logs can take seconds, so `data::load` runs on a thread and
//! the page shows the last load until the next one lands.

use chrono::Utc;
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
mod chart;
pub mod data;
mod fmt;
mod percent;
mod selector;
mod spaces;
mod summary;
#[cfg(test)]
mod tests;
mod tokens;

pub use data::{GroupBy, Range};
pub use percent::rows_len as cycles_len;
pub use percent::Period;
pub use selector::account as picked_account;
pub use spaces::folders_len;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Summary,
    Usage,
    Tokens,
    Spaces,
    Activity,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Summary,
        Tab::Usage,
        Tab::Tokens,
        Tab::Spaces,
        Tab::Activity,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Summary => "Summary",
            Tab::Usage => "% usage",
            Tab::Tokens => "Tokens",
            Tab::Spaces => "Spaces",
            Tab::Activity => "Activity",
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

    /// Does `r` change the range here instead of refreshing usage?
    pub fn has_range(self) -> bool {
        matches!(self, Tab::Usage | Tab::Tokens | Tab::Spaces)
    }
}

/// What the page remembers between frames.
#[derive(Debug, Default)]
pub struct State {
    pub tab: Tab,
    /// The last load, kept on screen while the next one runs.
    pub data: Option<data::Data>,
    pub loading: bool,
    pub range: Range,
    pub group: GroupBy,
    /// The picked bar of the Tokens chart, counted back from the newest.
    pub pick: usize,
    /// The first folder shown on the Spaces tab.
    pub scroll: usize,
    /// The first cycle, or account, shown on the % usage tab.
    pub cycles: usize,
    /// How far back the % usage chart looks.
    pub period: Period,
    /// The chart's crosshair, in cells back from now; `None` shows the
    /// latest reading.
    pub cursor: Option<u16>,
    /// How many cells the last chart drew left of now, so the crosshair
    /// stops at its left edge.
    pub reach: std::cell::Cell<u16>,
}

/// The groupings the Tokens tab offers: one account's tokens split by
/// account or by agent would be one bar of one colour.
pub fn groupings(scoped: bool) -> &'static [GroupBy] {
    if scoped {
        &[GroupBy::Model, GroupBy::Space]
    } else {
        &GroupBy::ALL
    }
}

impl State {
    /// Move the picked bar: positive is newer.
    pub fn move_pick(&mut self, dir: i64) {
        let last = self.range.slots() as i64 - 1;
        self.pick = (self.pick as i64 - dir).clamp(0, last) as usize;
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
        self.cycles = 0;
        self.cursor = None;
    }

    /// Move the crosshair: positive is newer. It appears at now.
    pub fn move_cursor(&mut self, dir: i64) {
        let back = self.cursor.map_or(0, i64::from) - dir;
        self.cursor = Some(back.clamp(0, i64::from(self.reach.get())) as u16);
    }

    /// Another range for the % usage chart; the crosshair starts again.
    pub fn set_period(&mut self, period: Period) {
        if period != self.period {
            self.period = period;
            self.cursor = None;
            self.cycles = 0;
        }
    }

    /// The next range; the pick goes back to the newest bar.
    pub fn next_range(&mut self) {
        self.range = self.range.next();
        self.pick = 0;
        self.scroll = 0;
    }
}

/// Whose usage the tabs show: every account's, or the picked one's.
pub(super) struct Scope<'a> {
    pub acc: Option<&'a Account>,
    key: Option<String>,
}

impl<'a> Scope<'a> {
    pub fn of(app: &'a App) -> Scope<'a> {
        let acc = selector::account(app, app.row());
        Scope {
            acc,
            key: acc.map(Account::key),
        }
    }

    /// Is this ledger row the picked account's?
    pub fn keeps(&self, e: &Entry) -> bool {
        self.key.as_deref().is_none_or(|k| e.account == k)
    }

    pub fn is_account(&self) -> bool {
        self.acc.is_some()
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    if app.reg.accounts.is_empty() {
        super::no_accounts(f, area, app);
        return;
    }
    if area.height < 8 {
        return;
    }
    let top_h = selector::height(app, area.height);
    selector::draw(f, Rect::new(area.x, area.y, area.width, top_h), app, hits);
    let strip_y = area.y + top_h;
    strip(f, Rect::new(area.x, strip_y, area.width, 1), app, hits);
    // A blank row under the strip, when the page can spare it.
    let gap = u16::from(area.height - top_h >= 16);
    let body_y = strip_y + 1 + gap;
    let body = Rect::new(
        area.x,
        body_y,
        area.width,
        (area.y + area.height).saturating_sub(body_y),
    );
    let scope = Scope::of(app);
    match app.analytics.tab {
        Tab::Summary => summary::draw(f, body, app, &scope),
        Tab::Usage => percent::draw(f, body, app, hits, &scope),
        Tab::Tokens => tokens::draw(f, body, app, hits, &scope),
        Tab::Spaces => spaces::draw(f, body, app, hits, &scope),
        Tab::Activity => activity::draw(f, body, app, &scope),
    }
}

/// The tabs, the keys that switch them, and how fresh the numbers are.
fn strip(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let state = &app.analytics;
    let end = area.x + area.width;
    let mut x = area.x + 1;
    for tab in Tab::ALL {
        let label = format!(" {} ", tab.title());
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
    let status = if state.loading {
        Span::styled("reading the agents' logs…", t.s(t.info()))
    } else if let Some(d) = &state.data {
        Span::styled(
            format!("read {}", crate::model::ago(d.loaded_at, now)),
            t.s_faint(),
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
            Paragraph::new(Span::styled(keys, t.s_faint())),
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
            let name = scope.acc.map(Account::title).unwrap_or_default();
            super::empty(
                f,
                area,
                app,
                &format!("No token usage on {name} from this computer"),
                &[
                    "Its percentages come from every computer; the tokens only from this one.",
                    "Pick Overview above for every account's usage here.",
                ],
            );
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
    current: usize,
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
        let style = if i == current {
            Style::default()
                .fg(t.text())
                .bg(t.raised())
                .add_modifier(Modifier::BOLD)
        } else {
            t.s_faint()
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
