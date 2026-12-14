//! Activity: twelve months of this computer's tokens as a heatmap, a column
//! per week and a row per weekday, then the streaks, the busiest day and the
//! totals of the time the filter covers. The days in it stand out on the
//! map, and the map moves back with a window older than a year.

use chrono::{Datelike, Duration, NaiveDate};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Usage};
use super::{filter, fmt, Grid, Scope};
use crate::tui::app::{Action, App};
use crate::tui::widgets::{self, card, card_note, Hits};
use crate::usage::ledger::report::{self, Activity};

const DAYS: i64 = 365;
/// The map's card.
const GRID: u16 = 12;
/// The narrowest it can be and still hold the weekdays and a few weeks.
const GRID_MIN_W: u16 = 16;
const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

/// Tokens a day from `first` to `last`, oldest first.
fn series(usage: &Usage, scope: &Scope, first: NaiveDate, last: NaiveDate) -> Vec<Activity> {
    let mut by_day = std::collections::BTreeMap::<NaiveDate, u64>::new();
    let keep = |e: &&crate::usage::ledger::Entry| scope.keeps(e) && data::days(e, first, last);
    for e in usage.entries.iter().filter(keep) {
        *by_day.entry(e.day).or_default() += e.totals.total_tokens;
    }
    first
        .iter_days()
        .take_while(|day| *day <= last)
        .map(|day| Activity {
            day,
            tokens: by_day.get(&day).copied().unwrap_or_default(),
        })
        .collect()
}

/// The last day of the map: today, or early enough that a window older than
/// the year is on it.
fn map_end(today: NaiveDate, span: &filter::Span) -> NaiveDate {
    if span.live {
        today
    } else {
        today.min(span.first + Duration::days(DAYS - 1))
    }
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

/// A line under `w` cells, its ends turned up to them.
fn bracket(w: u16) -> String {
    match w {
        0 | 1 => "╵".to_string(),
        w => format!("╰{}╯", "─".repeat(w as usize - 2)),
    }
}

fn heatmap(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    days: &[Activity],
    span: &filter::Span,
    totals: &str,
) {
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
    let map = Rect::new(area.x + LABEL, area.y, shown * step, area.height.min(8));
    app.analytics.grid.set(Grid {
        x: map.x,
        w: map.width,
        latest: 0,
    });
    hits.add(map, Action::AnalyticsChart);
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
        if y >= area.y + area.height {
            break;
        }
        if r % 2 == 0 {
            buf.set_string(area.x, y, name, t.s_dim());
        }
        for w in 0..shown {
            let day = start + Duration::weeks((skip + w) as i64) + Duration::days(r as i64);
            let Some(tokens) = by_day.get(&day) else {
                continue;
            };
            let x = area.x + LABEL + w * step;
            // The days counted under the map are whole; the rest are small.
            let counted = (span.first..=span.last).contains(&day);
            buf.set_string(
                x,
                y,
                if counted { "■" } else { "▪" },
                Style::default().fg(t.heat(level(*tokens, &cuts))),
            );
        }
    }
    // A bracket under the weeks with days that are counted below.
    let y = area.y + 8;
    let week = |d: NaiveDate| (d - start).num_days() / 7 - skip as i64;
    let (a, b) = (
        week(span.first).max(0),
        week(span.last).min(shown as i64 - 1),
    );
    if y < area.y + area.height && a <= b {
        let x = |w: i64| area.x + LABEL + w as u16 * step;
        buf.set_string(x(a), y, bracket(x(b) - x(a) + 1), t.s_accent());
    }
    // The legend under the grid.
    let y = area.y + 9;
    let mut spans = vec![
        Span::raw(" ".repeat(LABEL as usize)),
        Span::styled("less ", t.s_dim()),
    ];
    for l in 0..5 {
        spans.push(Span::styled("■ ", Style::default().fg(t.heat(l))));
    }
    spans.push(Span::styled("more", t.s_dim()));
    let note = format!("   {} counted {totals}", bracket(3));
    let used: usize = spans.iter().map(|s| widgets::width(&s.content)).sum();
    if used + widgets::width(&note) <= area.width as usize {
        spans.push(Span::styled(note, t.s_dim()));
    }
    if y < area.y + area.height {
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(area.x, y, area.width, 1),
        );
    }
}

/// The streak tile: the one running now, or, in a window moved back, the
/// longest in it.
fn streak_tile(app: &App, days: &[Activity], live: bool) -> [Line<'static>; 3] {
    let t = &app.theme;
    let words = |n: usize| format!("{n} {}", if n == 1 { "day" } else { "days" });
    let bold = |s: String| Span::styled(s, t.s_text().add_modifier(Modifier::BOLD));
    let streaks = report::streaks(days);
    let (value, caption, note) = if live {
        let longest = format!("longest {}", words(streaks.longest));
        (streaks.current, "current streak", longest)
    } else {
        (streaks.longest, "longest streak", String::new())
    };
    fmt::tile(
        t,
        bold(words(value)),
        caption,
        Span::styled(note, t.s_dim()),
    )
}

pub fn draw(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    span: &filter::Span,
) {
    let t = &app.theme;
    let Some(usage) = super::usage_or_say(f, area, app, scope) else {
        return;
    };
    let Some(d) = &app.analytics.data else { return };
    let end = map_end(d.today, span);
    let year = series(usage, scope, end - Duration::days(DAYS - 1), end);

    let days = series(usage, scope, span.first, span.last);
    let total = data::sum(&usage.entries, |e| scope.in_span(e, span));
    let busiest = days
        .iter()
        .filter(|d| d.tokens > 0)
        .max_by_key(|d| d.tokens);
    let active = days.iter().filter(|d| d.tokens > 0).count();

    // The grid: months, seven weekdays, a blank line, the legend. A page
    // too short for the weekdays has only the numbers.
    let tokens = |s: &data::Sum| fmt::tokens(s.tokens);
    let token_rate = super::average_words(app, scope, span, &total, tokens);
    let value_rate = super::average_words(app, scope, span, &total, |s| fmt::value(s, 12));
    let grid_h = if area.height >= GRID && area.width >= GRID_MIN_W {
        GRID
    } else {
        0
    };
    let grid = Rect::new(area.x, area.y, area.width, grid_h);
    let numbers = area.height >= grid_h + 1 + 3;
    if grid_h > 0 {
        let title = if end == d.today {
            "Last 12 months".to_string()
        } else {
            format!("12 months to {}", end.format("%-d %b %Y"))
        };
        let inner = card(f, grid, &title, t, None);
        // With no room under the map, its border has the totals.
        let note = if numbers {
            "tokens a day".to_string()
        } else {
            // With their dates when the title leaves room for them.
            let short = format!("{} tokens   {token_rate}", tokens(&total));
            let long = format!("{}   {short}", span.whole_days());
            let room = (area.width as usize).saturating_sub(widgets::width(&title) + 8);
            if widgets::width(&long) <= room {
                long
            } else {
                short
            }
        };
        card_note(f, grid, Line::from(Span::styled(note, t.s_dim())), t);
        let totals = if numbers { "below" } else { "above" };
        heatmap(f, inner, app, hits, &year, span, totals);
    }

    // The numbers under it, right below the dates they are of.
    let gap = if area.height > grid_h + 1 + 3 && grid_h > 0 {
        2
    } else {
        1
    };
    let below = Rect::new(
        area.x + 1,
        area.y + grid.height + gap,
        area.width.saturating_sub(2),
        area.height.saturating_sub(grid.height + gap),
    );
    if below.height < 3 || below.width == 0 {
        return;
    }
    let mut heading = vec![Span::styled(span.whole_days(), t.s_bold())];
    if span.short() != span.dates() {
        heading.push(Span::styled(format!(" · {}", span.short()), t.s_dim()));
    }
    // With no row for it under the tiles, what has no price goes beside the
    // dates: the `+` on the value never stands unexplained.
    if below.height < 4 {
        let used = widgets::line_width(&Line::from(heading.clone())) + 3;
        let room = (below.width as usize).saturating_sub(used);
        if let Some(line) = fmt::unpriced_line(t, &total, room).filter(|_| room > 0) {
            heading.push(Span::raw("   "));
            heading.extend(line.spans);
        }
    }
    f.render_widget(
        Paragraph::new(Line::from(widgets::clip(heading, below.width as usize))),
        Rect::new(below.x, below.y - 1, below.width, 1),
    );
    let note = |s: String| Span::styled(s, t.s_dim());
    let bold = |s: String| Span::styled(s, t.s_text().add_modifier(Modifier::BOLD));
    let items = vec![
        streak_tile(app, &days, span.live),
        fmt::tile(
            t,
            bold(busiest.map_or("–".to_string(), |b| fmt::tokens(b.tokens))),
            "busiest day",
            note(busiest.map_or(String::new(), |b| fmt::weekday(b.day))),
        ),
        fmt::tile(
            t,
            bold(fmt::tokens(total.tokens)),
            &format!("tokens, {active} active"),
            note(token_rate),
        ),
        fmt::tile(
            t,
            fmt::value_span(t, &total, t.s_accent(), 12),
            "API list value",
            note(value_rate),
        ),
    ];
    let min_w = (below.width / items.len() as u16).saturating_sub(2).max(14);
    let rows = super::tiles(f, below, &items, min_w);
    // Under the last row of tiles, when there was room for one.
    let y = below.y + (rows * 4).saturating_sub(1);
    if rows == 0 {
        return;
    }
    if let Some(line) = fmt::unpriced_line(t, &total, below.width as usize) {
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
    fn the_bracket_is_as_wide_as_the_weeks_it_is_under() {
        for (w, shape) in [(1, "╵"), (2, "╰╯"), (9, "╰───────╯")] {
            assert_eq!(bracket(w), shape);
            assert_eq!(widgets::width(&bracket(w)), w as usize);
        }
    }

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
