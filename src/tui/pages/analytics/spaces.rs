//! Spaces: where this computer's tokens went, by herdr space and by project
//! folder, the most valuable first, each with its share of the whole.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Group, Sum, NONE};
use super::{filter, fmt, Scope};
use crate::tui::app::App;
use crate::tui::pages::{head, range_note};
use crate::tui::widgets::{self, card, fit, fit_right};

const GAP: usize = 2;
const TOK: usize = 6;
const USD: usize = 8;
const BAR_MAX: usize = 24;
/// The narrowest the name column is: its heading. And more than any screen
/// gives it.
const NAME_MIN: usize = 8;
const NAME_MAX: usize = 400;

/// What a share is of: the value when all of it has a price, else tokens,
/// since a share of a partly unknown value would be a guess.
enum Basis {
    Value(f64),
    Tokens(f64),
}

impl Basis {
    fn of(total: &Sum) -> Basis {
        match total.dollars() {
            Some(v) if v > 0.0 => Basis::Value(v),
            _ => Basis::Tokens(total.tokens.max(1) as f64),
        }
    }

    fn head(&self) -> &'static str {
        match self {
            Basis::Value(_) => "SHARE OF VALUE",
            Basis::Tokens(_) => "SHARE OF TOKENS",
        }
    }

    fn short(&self) -> &'static str {
        match self {
            Basis::Value(_) => "VALUE SHARE",
            Basis::Tokens(_) => "TOKEN SHARE",
        }
    }

    fn share(&self, s: &Sum) -> f64 {
        match self {
            Basis::Value(whole) => s.priced / whole,
            Basis::Tokens(whole) => s.tokens as f64 / whole,
        }
    }
}

/// The rows largest share first, by what the share column measures, so
/// the shares read in order; use no account claimed goes last.
fn in_share_order<'a>(rows: &'a [Group], basis: &Basis) -> Vec<&'a Group> {
    let mut out: Vec<&Group> = rows.iter().collect();
    out.sort_by(|(ka, a), (kb, b)| {
        let unknown = |k: &str| fmt::unknown_agent(k).is_some();
        unknown(ka)
            .cmp(&unknown(kb))
            .then(basis.share(b).total_cmp(&basis.share(a)))
            .then(ka.cmp(kb))
    });
    out
}

/// Column widths: the name, no wider than the `longest` there is, and the bar
/// of the share. What is left over stays empty after the bar, so a number
/// is never far from its name.
fn cols(w: usize, longest: usize) -> (usize, usize) {
    // Name, tokens, value, the bar and its percent.
    let fixed = 1 + GAP + TOK + 1 + USD + GAP + 1 + 4;
    let room = w.saturating_sub(fixed);
    // A folder's name matters more than the length of its bar.
    let bar = (room / 3).clamp(8, BAR_MAX).min(room.saturating_sub(12));
    ((room - bar).min(longest.max(NAME_MIN)), bar)
}

/// The longest name in `rows`, as `name` writes it.
pub(super) fn longest(rows: &[Group], name: impl Fn(&str, usize) -> String) -> usize {
    let w = |k: &str| widgets::width(name(k, NAME_MAX).trim_end());
    rows.iter().map(|(k, _)| w(k)).max().unwrap_or(0)
}

/// One table of groups, scrolled so row `first` is at the top: the name,
/// tokens, value and a share bar. `longest` is the width its names want.
/// Returns the first row it showed.
#[allow(clippy::too_many_arguments)]
pub(super) fn table(
    f: &mut Frame,
    area: Rect,
    app: &App,
    title: &str,
    heading: &str,
    rows: &[Group],
    total: &Sum,
    first: usize,
    longest: usize,
    name: impl Fn(&str, usize) -> String,
) -> usize {
    let t = &app.theme;
    let inner = card(f, area, title, t, None);
    if inner.height < 2 {
        return 0;
    }
    let w = inner.width as usize;
    let (name_w, bar) = cols(w, longest);
    let basis = Basis::of(total);
    // The whole title when it fits over the bar; a narrow one says less.
    let share_head = if widgets::width(basis.head()) <= bar + 5 {
        basis.head()
    } else {
        basis.short()
    };
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            head(t, heading, name_w + GAP),
            head(t, &fit_right("TOKENS", TOK), TOK + 1),
            head(t, &fit_right("VALUE", USD), USD + GAP),
            head(t, share_head, bar + 5),
        ])),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let room = (inner.height - 1) as usize;
    let rows = in_share_order(rows, &basis);
    let first = first.min(rows.len().saturating_sub(room));
    for (k, (key, s)) in rows.iter().skip(first).take(room).enumerate() {
        // Use nobody could place reads dim: no space, no known account.
        let none = key == NONE || fmt::unknown_agent(key).is_some();
        let mut spans = vec![
            Span::raw(" "),
            Span::styled(name(key, name_w), if none { t.s_dim() } else { t.s_text() }),
            Span::raw(" ".repeat(GAP)),
            fmt::tokens_cell(t, s.tokens, TOK),
            Span::raw(" "),
            fmt::money(t, s, USD),
            Span::raw(" ".repeat(GAP)),
        ];
        let color = if none { t.faint() } else { t.accent() };
        spans.extend(fmt::share(t, basis.share(s), bar, color));
        f.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(inner.x, inner.y + 1 + k as u16, inner.width, 1),
        );
    }
    if rows.len() > room {
        range_note(
            f,
            area,
            app,
            first + 1,
            (first + room).min(rows.len()),
            rows.len(),
        );
    }
    first
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, scope: &Scope, span: &filter::Span) {
    let t = &app.theme;
    let state = &app.analytics;
    let Some(usage) = super::usage_or_say(f, area, app, scope) else {
        return;
    };
    let keep = |e: &crate::usage::ledger::Entry| scope.in_span(e, span);
    let total = data::sum(&usage.entries, keep);
    let spaces = data::groups_by_value(&usage.entries, keep, |e| &e.space);
    let folders = data::groups_by_value(&usage.entries, keep, |e| &e.project);

    // The whole, then what it comes to a day or a week.
    let average = super::average_words(app, scope, span, &total, |avg| {
        format!("{} · {}", fmt::tokens(avg.tokens), fmt::value(avg, 12))
    });
    let mut summary = vec![
        Span::raw(" "),
        Span::styled(format!("{} tokens", fmt::tokens(total.tokens)), t.s_bold()),
        Span::styled("  ·  ", t.s_dim()),
        fmt::value_span(t, &total, t.s_accent().add_modifier(Modifier::BOLD), 12),
        Span::styled(format!("   {}", span.whole_days()), t.s_dim()),
    ];
    let used = widgets::line_width(&Line::from(summary.clone()));
    // Whole or not at all: half an amount reads as another one.
    let brief = average.trim_start_matches("avg ");
    if let Some(text) = [average.as_str(), brief]
        .into_iter()
        .find(|s| used + 3 + widgets::width(s) <= area.width as usize)
    {
        summary.push(Span::styled(format!("   {text}"), t.s_dim()));
    }
    f.render_widget(
        Paragraph::new(Line::from(widgets::clip(summary, area.width as usize))),
        Rect::new(area.x, area.y, area.width, area.height.min(1)),
    );
    let gap = 1 + u16::from(area.height >= 18);
    let body = Rect::new(
        area.x,
        area.y + gap,
        area.width,
        area.height.saturating_sub(gap),
    );

    if body.height < 4 {
        return;
    }
    // The notes under the tables: what the dashes mean, what has no price.
    let mut notes: Vec<Line> = Vec::new();
    if spaces.iter().any(|(k, _)| k == NONE) {
        let long = " — no space: run outside herdr, or before herdr recorded where it ran (cswap herdr save).";
        let short = " — no space: run outside herdr, or before herdr saved where it ran.";
        let shortest = " — no space: run outside herdr.";
        let text = [long, short]
            .into_iter()
            .find(|t| widgets::width(t) <= body.width as usize)
            .unwrap_or(shortest);
        notes.push(Line::from(Span::styled(text, t.s_dim())));
    }
    if let Some(line) = fmt::unpriced_line(t, &total, (body.width as usize).saturating_sub(1)) {
        let mut spans = vec![Span::raw(" ")];
        spans.extend(line.spans);
        notes.push(Line::from(spans));
    }
    // A short page keeps one table and drops the notes.
    let notes_h = if body.height >= 12 {
        notes.len() as u16
    } else {
        0
    };
    let room = body.height.saturating_sub(notes_h);
    // Each table as tall as its rows, the spaces up to half the room.
    let spaces_h = if room < 8 {
        room
    } else {
        (spaces.len() as u16 + 3).min(room / 2).max(4)
    };
    let folders_h = (folders.len() as u16 + 3).min(room.saturating_sub(spaces_h));
    let top = Rect::new(body.x, body.y, body.width, spaces_h);
    let space = |k: &str, w: usize| fit(if k == NONE { "— no space" } else { k }, w);
    // One width for both, so the numbers line up from table to table.
    let name_w = longest(&spaces, space).max(longest(&folders, fmt::folder));
    table(
        f,
        top,
        app,
        "herdr spaces",
        "SPACE",
        &spaces,
        &total,
        0,
        name_w,
        space,
    );
    let low = Rect::new(body.x, body.y + spaces_h, body.width, folders_h);
    if low.height >= 3 {
        table(
            f,
            low,
            app,
            "Project folders",
            "FOLDER",
            &folders,
            &total,
            state.scroll,
            name_w,
            fmt::folder,
        );
    }
    let notes_rect = Rect::new(body.x, low.y + low.height, body.width, notes_h);
    let notes: Vec<Line> = notes
        .into_iter()
        .map(|l| widgets::clip(l.spans, body.width as usize))
        .map(Line::from)
        .collect();
    f.render_widget(Paragraph::new(notes), notes_rect);
}

/// How many folder rows there are to scroll through.
pub fn folders_len(app: &App) -> usize {
    let Some(d) = &app.analytics.data else {
        return 0;
    };
    let (Ok(u), Ok(span)) = (&d.usage, super::shown(app)) else {
        return 0;
    };
    let scope = Scope::of(app);
    let keep = |e: &crate::usage::ledger::Entry| scope.in_span(e, &span);
    data::groups_by_value(&u.entries, keep, |e| &e.project).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(key: &str, tokens: u64, priced: f64) -> Group {
        let mut s = Sum {
            tokens,
            priced,
            ..Sum::default()
        };
        if key == "c" {
            s.unpriced.insert("mystery".into());
        }
        (key.to_string(), s)
    }

    #[test]
    fn rows_follow_the_share_they_show_and_the_unknown_go_last() {
        let rows = [
            group("claude (account unknown)", 900, 9.0),
            group("a", 10, 50.0),
            group("b", 500, 1.0),
            group("c", 100, 0.0),
        ];
        let keys = |basis: &Basis| -> Vec<String> {
            in_share_order(&rows, basis)
                .into_iter()
                .map(|(k, _)| k.clone())
                .collect()
        };
        // A share of tokens: most tokens first.
        assert_eq!(
            keys(&Basis::Tokens(1510.0)),
            ["b", "c", "a", "claude (account unknown)"]
        );
        // A share of value: most value first.
        assert_eq!(
            keys(&Basis::Value(60.0)),
            ["a", "b", "c", "claude (account unknown)"]
        );
    }

    #[test]
    fn the_columns_fit() {
        for w in 40..200 {
            let (name, bar) = cols(w, NAME_MAX);
            let used = 1 + name + GAP + TOK + 1 + USD + GAP + if bar > 0 { bar + 1 } else { 0 } + 4;
            assert!(used <= w || w < 50, "{w}: {used}");
            assert!(bar <= BAR_MAX);
            // Short names keep their numbers beside them, at any width.
            assert_eq!(cols(w, 12), (name.min(12), bar));
        }
    }
}
