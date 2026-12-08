//! Analytics: how much of each account's week went, and what this computer
//! got out of it in tokens and list-price dollars. Five tabs, each in its own
//! module:
//!
//! 1. Overview: headline numbers, then one row per account.
//! 2. Resets: one account's weekly cycles, newest first, with a chart.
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

use crate::tui::app::{Action, App};
use crate::tui::widgets::{width, Hits};

mod activity;
pub mod data;
mod fmt;
mod overview;
mod resets;
mod spaces;
#[cfg(test)]
mod tests;
mod tokens;

pub use data::{GroupBy, Range};
pub use resets::rows_len as cycles_len;
pub use spaces::folders_len;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Overview,
    Resets,
    Tokens,
    Spaces,
    Activity,
}

impl Tab {
    pub const ALL: [Tab; 5] = [
        Tab::Overview,
        Tab::Resets,
        Tab::Tokens,
        Tab::Spaces,
        Tab::Activity,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Resets => "Resets",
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

    /// Does the tab show one account, picked with the arrows?
    pub fn has_account(self) -> bool {
        matches!(self, Tab::Overview | Tab::Resets)
    }

    /// Does `r` change the range here instead of refreshing usage?
    pub fn has_range(self) -> bool {
        matches!(self, Tab::Tokens | Tab::Spaces)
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
    /// The first cycle shown on the Resets tab.
    pub cycles: usize,
}

impl State {
    /// Move the picked bar: positive is newer.
    pub fn move_pick(&mut self, dir: i64) {
        let last = self.range.slots() as i64 - 1;
        self.pick = (self.pick as i64 - dir).clamp(0, last) as usize;
    }

    /// The next range; the pick goes back to the newest bar.
    pub fn next_range(&mut self) {
        self.range = self.range.next();
        self.pick = 0;
        self.scroll = 0;
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    if app.reg.accounts.is_empty() {
        super::no_accounts(f, area, app);
        return;
    }
    if area.height < 4 {
        return;
    }
    strip(f, area, app, hits);
    let body = Rect::new(area.x, area.y + 2, area.width, area.height - 2);
    match app.analytics.tab {
        Tab::Overview => overview::draw(f, body, app, hits),
        Tab::Resets => resets::draw(f, body, app, hits),
        Tab::Tokens => tokens::draw(f, body, app, hits),
        Tab::Spaces => spaces::draw(f, body, app, hits),
        Tab::Activity => activity::draw(f, body, app),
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

/// This computer's usage when it is loaded. Otherwise say why not, in the
/// middle of `area`, and return `None`.
pub(super) fn usage_or_say<'a>(f: &mut Frame, area: Rect, app: &'a App) -> Option<&'a data::Usage> {
    let state = &app.analytics;
    match state.data.as_ref().map(|d| &d.usage) {
        Some(Ok(u)) if !u.entries.is_empty() => Some(u),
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
