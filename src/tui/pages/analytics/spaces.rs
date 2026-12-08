//! Spaces: where this computer's tokens went, by herdr space and by project
//! folder, the most valuable first, each with its share of the whole.

use ratatui::layout::Rect;
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Group, Range, Sum, NONE};
use super::fmt;
use crate::tui::app::{Action, App};
use crate::tui::pages::{head, range_note};
use crate::tui::widgets::{self, card, fit, fit_right, Hits};

const GAP: usize = 2;
const TOK: usize = 6;
const USD: usize = 8;
const BAR_MAX: usize = 24;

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

    fn share(&self, s: &Sum) -> f64 {
        match self {
            Basis::Value(whole) => s.priced / whole,
            Basis::Tokens(whole) => s.tokens as f64 / whole,
        }
    }
}

/// Column widths: the name, and the bar of the share.
fn cols(w: usize) -> (usize, usize) {
    // Name, tokens, value, the bar and its percent.
    let fixed = 1 + GAP + TOK + 1 + USD + GAP + 1 + 4;
    let room = w.saturating_sub(fixed);
    // A folder's name matters more than the length of its bar.
    let bar = (room / 3).clamp(8, BAR_MAX).min(room.saturating_sub(12));
    (room - bar, bar)
}

/// One table of groups, scrolled so row `first` is at the top.
#[allow(clippy::too_many_arguments)]
fn table(
    f: &mut Frame,
    area: Rect,
    app: &App,
    title: &str,
    heading: &str,
    rows: &[Group],
    total: &Sum,
    first: usize,
    name: impl Fn(&str, usize) -> String,
) -> usize {
    let t = &app.theme;
    let inner = card(f, area, title, t, None);
    if inner.height < 2 {
        return 0;
    }
    let w = inner.width as usize;
    let (name_w, bar) = cols(w);
    let basis = Basis::of(total);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::raw(" "),
            head(t, heading, name_w + GAP),
            head(t, &fit_right("TOKENS", TOK), TOK + 1),
            head(t, &fit_right("VALUE", USD), USD + GAP),
            head(t, basis.head(), bar + 5),
        ])),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let room = (inner.height - 1) as usize;
    let first = first.min(rows.len().saturating_sub(room));
    for (k, (key, s)) in rows.iter().skip(first).take(room).enumerate() {
        let none = key == NONE;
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

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let state = &app.analytics;
    let ranges: Vec<&str> = Range::ALL.iter().map(|r| r.word()).collect();
    super::choices(
        f,
        (area.x + 1, area.y),
        app,
        hits,
        "r",
        &ranges,
        Range::ALL
            .iter()
            .position(|r| *r == state.range)
            .unwrap_or(0),
        Action::AnalyticsRange,
    );
    let body = Rect::new(
        area.x,
        area.y + 2,
        area.width,
        area.height.saturating_sub(2),
    );
    let Some(usage) = super::usage_or_say(f, body, app) else {
        return;
    };
    let Some(d) = &state.data else { return };
    let (from, to) = state.range.bounds(d.today);
    let keep = |e: &crate::usage::ledger::Entry| data::days(e, from, to);
    let total = data::sum(&usage.entries, keep);
    let spaces = data::groups_by_value(&usage.entries, keep, |e| &e.space);
    let folders = data::groups_by_value(&usage.entries, keep, |e| &e.project);

    // The whole, beside the range.
    let summary = Line::from(vec![
        Span::styled(format!("{} tokens", fmt::tokens(total.tokens)), t.s_bold()),
        Span::styled("  ·  ", t.s_faint()),
        match total.dollars() {
            Some(v) => Span::styled(
                fmt::dollars(Some(v)),
                t.s_accent().add_modifier(Modifier::BOLD),
            ),
            None => Span::styled("? value", t.s(t.warn())),
        },
        Span::styled(format!("   {}", fmt::days(from, to)), t.s_dim()),
    ]);
    let sw = widgets::line_width(&summary) as u16;
    if sw + 30 < area.width {
        f.render_widget(
            Paragraph::new(summary),
            Rect::new(area.x + area.width - sw - 1, area.y, sw, 1),
        );
    }

    if body.height < 8 {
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
        notes.push(Line::from(Span::styled(text, t.s_faint())));
    }
    if let Some(line) = fmt::unpriced_line(t, &total, (body.width as usize).saturating_sub(1)) {
        let mut spans = vec![Span::raw(" ")];
        spans.extend(line.spans);
        notes.push(Line::from(spans));
    }
    let notes_h = notes.len() as u16;
    let room = body.height.saturating_sub(notes_h);
    // Each table as tall as its rows, the spaces up to half the room.
    let spaces_h = (spaces.len() as u16 + 3).min(room / 2).max(4);
    let folders_h = (folders.len() as u16 + 3).min(room.saturating_sub(spaces_h));
    let top = Rect::new(body.x, body.y, body.width, spaces_h);
    table(
        f,
        top,
        app,
        "herdr spaces",
        "SPACE",
        &spaces,
        &total,
        0,
        |k, w| {
            if k == NONE {
                fit("— no space", w)
            } else {
                fit(k, w)
            }
        },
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
    let Ok(u) = &d.usage else { return 0 };
    let (from, to) = app.analytics.range.bounds(d.today);
    data::groups_by_value(&u.entries, |e| data::days(e, from, to), |e| &e.project).len()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_columns_fit() {
        for w in 40..200 {
            let (name, bar) = cols(w);
            let used = 1 + name + GAP + TOK + 1 + USD + GAP + if bar > 0 { bar + 1 } else { 0 } + 4;
            assert!(used <= w || w < 50, "{w}: {used}");
            assert!(bar <= BAR_MAX);
        }
    }
}
