//! Activity: the last twelve months of this computer's tokens as a heatmap,
//! a column per week and a row per weekday, then the streaks, the busiest day
//! and the year's totals.

use chrono::{Datelike, Duration, NaiveDate};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Usage};
use super::{fmt, Scope};
use crate::tui::app::App;
use crate::tui::widgets::{self, card, card_note};
use crate::usage::ledger::report::{self, Activity};

const DAYS: i64 = 365;
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// Tokens a day for the year ending `today`, oldest first.
fn series(usage: &Usage, scope: &Scope, today: NaiveDate) -> Vec<Activity> {
    let start = today - Duration::days(DAYS - 1);
    let mut by_day = std::collections::BTreeMap::<NaiveDate, u64>::new();
    let keep = |e: &&crate::usage::ledger::Entry| scope.keeps(e) && data::days(e, start, today);
    for e in usage.entries.iter().filter(keep) {
        *by_day.entry(e.day).or_default() += e.totals.total_tokens;
    }
    start
        .iter_days()
        .take(DAYS as usize)
        .map(|day| Activity {
            day,
            tokens: by_day.get(&day).copied().unwrap_or_default(),
        })
        .collect()
}

/// The thresholds of the four busy levels: the quartiles of the days that
/// had any use, so one huge day does not wash the rest out.
fn levels(days: &[Activity]) -> [u64; 3] {
    let mut used: Vec<u64> = days.iter().map(|d| d.tokens).filter(|t| *t > 0).collect();
    if used.is_empty() {
        return [u64::MAX; 3];
    }
    used.sort_unstable();
    let q = |p: f64| used[((used.len() - 1) as f64 * p) as usize];
    [q(0.25), q(0.5), q(0.75)]
}

fn level(tokens: u64, cuts: &[u64; 3]) -> usize {
    if tokens == 0 {
        0
    } else {
        1 + cuts.iter().filter(|c| tokens > **c).count()
    }
}

fn heatmap(f: &mut Frame, area: Rect, app: &App, days: &[Activity]) {
    let t = &app.theme;
    let Some(first) = days.first().map(|d| d.day) else {
        return;
    };
    // Weeks start on Monday; the first column starts on or before day one.
    let start = first - Duration::days(first.weekday().num_days_from_monday() as i64);
    let weeks = ((days.last().map_or(first, |d| d.day) - start).num_days() / 7 + 1) as u16;
    const LABEL: u16 = 3;
    let room = area.width.saturating_sub(LABEL);
    // A gap between weeks when there is room for one.
    let step: u16 = if weeks * 2 <= room { 2 } else { 1 };
    let shown = weeks.min(room / step);
    let skip = weeks - shown;
    // The grid sits in the middle of the card, its labels with it.
    let pad = (room - shown * step) / 2;
    let area = Rect::new(area.x + pad, area.y, area.width - pad, area.height);
    let cuts = levels(days);
    let by_day: std::collections::HashMap<NaiveDate, u64> =
        days.iter().map(|d| (d.day, d.tokens)).collect();

    // Month names over the week each month starts in.
    let buf = f.buffer_mut();
    let mut last_end = 0u16;
    for w in 0..shown {
        let week = start + Duration::weeks((skip + w) as i64);
        let month_starts = (0..7)
            .map(|k| week + Duration::days(k))
            .find(|d| d.day() == 1 && d >= &first);
        // Only a month that starts in view is named, so the first label
        // never crowds the second.
        let Some(label) = month_starts.map(|d| d.format("%b").to_string()) else {
            continue;
        };
        let x = area.x + LABEL + w * step;
        if x < last_end || x + 3 > area.x + area.width {
            continue;
        }
        buf.set_string(x, area.y, &label, t.s_dim());
        last_end = x + 4;
    }
    for (r, name) in WEEKDAYS.iter().enumerate() {
        let y = area.y + 1 + r as u16;
        if r % 2 == 0 {
            buf.set_string(area.x, y, name, t.s_faint());
        }
        for w in 0..shown {
            let day = start + Duration::weeks((skip + w) as i64) + Duration::days(r as i64);
            let Some(tokens) = by_day.get(&day) else {
                continue;
            };
            let x = area.x + LABEL + w * step;
            buf.set_string(
                x,
                y,
                "■",
                Style::default().fg(t.heat(level(*tokens, &cuts))),
            );
        }
    }
    // The legend under the grid.
    let y = area.y + 9;
    let mut spans = vec![
        Span::raw(" ".repeat(LABEL as usize)),
        Span::styled("less ", t.s_faint()),
    ];
    for l in 0..5 {
        spans.push(Span::styled("■ ", Style::default().fg(t.heat(l))));
    }
    spans.push(Span::styled("more", t.s_faint()));
    if y < area.y + area.height {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, scope: &Scope) {
    let t = &app.theme;
    let Some(usage) = super::usage_or_say(f, area, app, scope) else {
        return;
    };
    let Some(d) = &app.analytics.data else { return };
    let days = series(usage, scope, d.today);
    let streaks = report::streaks(&days);
    let busiest = days
        .iter()
        .filter(|d| d.tokens > 0)
        .max_by_key(|d| d.tokens);
    let start = d.today - Duration::days(DAYS - 1);
    let year = data::sum(&usage.entries, |e| {
        scope.keeps(e) && data::days(e, start, d.today)
    });
    let active = days.iter().filter(|d| d.tokens > 0).count();

    // The grid: months, seven weekdays, a blank line, the legend.
    let grid_h = 10 + 2;
    let grid = Rect::new(area.x, area.y, area.width, grid_h.min(area.height));
    let inner = card(f, grid, "Last 12 months", t, None);
    card_note(
        f,
        grid,
        Line::from(Span::styled("tokens a day".to_string(), t.s_faint())),
        t,
    );
    heatmap(f, inner, app, &days);

    // The numbers under it.
    let below = Rect::new(
        area.x + 1,
        area.y + grid.height + 1,
        area.width.saturating_sub(2),
        area.height.saturating_sub(grid.height + 1),
    );
    if below.height < 3 {
        return;
    }
    let plural = |n: usize| if n == 1 { "day" } else { "days" };
    let bold = |s: String| Span::styled(s, t.s_text().add_modifier(Modifier::BOLD));
    let money = fmt::value_span(t, &year, t.s_accent(), 12);
    let items = vec![
        fmt::tile(
            t,
            bold(format!("{} {}", streaks.current, plural(streaks.current))),
            "current streak",
            Span::styled(
                format!("longest {} {}", streaks.longest, plural(streaks.longest)),
                t.s_faint(),
            ),
        ),
        fmt::tile(
            t,
            bold(busiest.map_or("–".to_string(), |b| fmt::tokens(b.tokens))),
            "busiest day",
            Span::styled(
                busiest.map_or(String::new(), |b| fmt::weekday(b.day)),
                t.s_faint(),
            ),
        ),
        fmt::tile(
            t,
            bold(fmt::tokens(year.tokens)),
            "12-month tokens",
            Span::styled(format!("{active} active days"), t.s_faint()),
        ),
        fmt::tile(
            t,
            money,
            "12-month value",
            Span::styled("API list prices", t.s_faint()),
        ),
    ];
    let min_w = (below.width / items.len() as u16).saturating_sub(2).max(14);
    let rows = super::tiles(f, below, &items, min_w);
    let y = below.y + rows * 4 - 1;
    if let Some(line) = fmt::unpriced_line(t, &year, below.width as usize) {
        if y < below.y + below.height {
            f.render_widget(
                Paragraph::new(Line::from(widgets::clip(line.spans, below.width as usize))),
                Rect::new(below.x, y, below.width, 1),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_levels_split_the_active_days_in_four() {
        let day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let days: Vec<Activity> = (0..8)
            .map(|i| Activity {
                day: day + Duration::days(i),
                tokens: i as u64 * 100,
            })
            .collect();
        let cuts = levels(&days);
        assert_eq!(level(0, &cuts), 0);
        assert_eq!(level(100, &cuts), 1);
        assert_eq!(level(700, &cuts), 4);
    }
}
