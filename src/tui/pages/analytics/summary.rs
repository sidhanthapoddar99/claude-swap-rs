//! Summary: this computer's headline numbers for the pick above over the
//! time the filter covers, and for an account, every limit it has.
//!
//! The headline is this computer's: dollars and tokens, what they come to a
//! day or a week, the busiest day and the model that took the most. An
//! account adds its limits as the vendor counts them, from every computer
//! on it: the selector above shows only the one it follows.

use chrono::{NaiveDate, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, GroupBy, Sum};
use super::{filter, fmt, Scope};
use crate::store::Account;
use crate::tui::app::App;
use crate::tui::pages::{limit_lines, LimitCols};
use crate::tui::widgets::{self, card, card_note};

/// This computer's headline numbers over the span.
struct Numbers {
    total: Sum,
    /// What it comes to a day or a week, when there is one to average.
    average: Option<Sum>,
    /// The day with the most tokens.
    busiest: Option<(NaiveDate, u64)>,
    /// The model with the most tokens, and its share.
    top: Option<(String, f64)>,
}

/// The headline numbers, or what to say instead and whether it is a warning.
fn numbers(app: &App, scope: &Scope, span: &filter::Span) -> Result<Numbers, (String, bool)> {
    let Some(d) = &app.analytics.data else {
        return Err((
            "Reading the agents' logs for this computer's tokens…".to_string(),
            false,
        ));
    };
    let usage = match &d.usage {
        Ok(u) if u.entries.iter().any(|e| scope.keeps(e)) => u,
        Ok(u) if !u.entries.is_empty() => {
            let text = match scope.acc {
                Some(acc) => format!("No token usage on {} from this computer.", acc.title()),
                None => format!("{}.", super::LEFT_OUT_ONLY),
            };
            return Err((text, false));
        }
        Ok(_) => {
            return Err((
                "No token usage on this computer yet. Use an agent, then press R.".to_string(),
                false,
            ))
        }
        Err(e) => return Err((format!("Could not read the agents' logs: {e}"), true)),
    };
    let keep = |e: &crate::usage::ledger::Entry| scope.in_span(e, span);
    let total = data::sum(&usage.entries, keep);
    let models = data::groups(&usage.entries, GroupBy::Model, keep);
    let ids: Vec<&str> = models.iter().map(|(id, _)| id.as_str()).collect();
    let names = fmt::labels(app, GroupBy::Model, &ids);
    let top = names
        .into_iter()
        .zip(&models)
        .next()
        .map(|(name, (_, s))| (name, s.tokens as f64 / total.tokens.max(1) as f64 * 100.0));
    Ok(Numbers {
        average: super::average(app, scope, span, &total),
        busiest: data::busiest_day(&usage.entries, keep),
        total,
        top,
    })
}

/// A value in the accent colour: a floor with `+` when part of it has no
/// price, a `?` in the warning colour when none of it has.
fn money(app: &App, s: &Sum) -> Span<'static> {
    let t = &app.theme;
    fmt::value_span(t, s, Style::default().fg(t.accent()), 12)
}

/// The narrowest a tile may get before the one of the cache is left out.
const TILE_MIN: u16 = 16;

/// The headline as tiles for `w` cells: the value, its average, the busiest
/// day, the top model and, where there is room, the share from the cache.
fn tiles(app: &App, n: &Numbers, span: &filter::Span, w: u16) -> Vec<[Line<'static>; 3]> {
    let t = &app.theme;
    let note = |text: String| Span::styled(text, t.s_dim());
    let toks = |s: &Sum| note(format!("{} tokens", fmt::tokens(s.tokens)));
    let per = app.analytics.per.word();
    let average = match &n.average {
        Some(avg) => (money(app, avg), toks(avg)),
        None => (
            Span::styled("–", t.s_dim()),
            note(format!("needs a whole {per}")),
        ),
    };
    let mut items = vec![fmt::tile(
        t,
        money(app, &n.total),
        &span.short(),
        toks(&n.total),
    )];
    // One day by the day would say its total again.
    if span.days() > 1 || app.analytics.per == filter::Per::Week {
        items.push(fmt::tile(
            t,
            average.0,
            &format!("average a {per}"),
            average.1,
        ));
    }
    if let Some((day, tokens)) = n.busiest.filter(|_| span.days() > 1) {
        items.push(fmt::tile(
            t,
            Span::styled(fmt::tokens(tokens), t.s_text()),
            "busiest day",
            note(fmt::weekday(day)),
        ));
    }
    if let Some((model, share)) = &n.top {
        items.push(fmt::tile(
            t,
            Span::styled(model.clone(), t.s_text()),
            "top model",
            note(format!("{share:.0}% of tokens")),
        ));
    }
    let room = (w + 2) / (items.len() as u16 + 1) >= TILE_MIN + 2;
    if let Some(pct) = n.total.detail.cache_pct().filter(|_| room) {
        items.push(fmt::tile(
            t,
            Span::styled(fmt::cache_pct(pct), t.s_text()),
            "from cache",
            note("of tokens sent".to_string()),
        ));
    }
    items
}

/// The same numbers on one line, for a short screen.
fn compact(app: &App, n: &Numbers, span: &filter::Span, w: usize) -> Line<'static> {
    let t = &app.theme;
    let bold = |s: Span<'static>| {
        let style = s.style.add_modifier(Modifier::BOLD);
        Span::styled(s.content, style)
    };
    let mut spans = vec![
        bold(money(app, &n.total)),
        Span::styled(format!(" {}", span.short()), t.s_dim()),
    ];
    let whole = span.days() > 1 || app.analytics.per == filter::Per::Week;
    if let Some(avg) = n.average.as_ref().filter(|_| whole) {
        spans.push(Span::raw("   "));
        spans.push(bold(money(app, avg)));
        spans.push(Span::styled(
            format!(" a {}", app.analytics.per.word()),
            t.s_dim(),
        ));
    }
    if let Some((model, _)) = &n.top {
        spans.push(Span::styled("   top ", t.s_dim()));
        spans.push(Span::styled(model.clone(), t.s_text()));
    }
    if let Some(pct) = n.total.detail.cache_pct() {
        let part = [
            Span::styled(format!("   {}", fmt::cache_pct(pct)), t.s_text()),
            Span::styled(" from cache", t.s_dim()),
        ];
        let used = widgets::line_width(&Line::from(spans.clone()));
        if used + widgets::line_width(&Line::from(part.to_vec())) <= w {
            spans.extend(part);
        }
    }
    Line::from(spans)
}

/// The headline numbers, or what to say instead.
type Headline = Result<Numbers, (String, bool)>;

/// Draw the headline into the card's inside.
fn headline(f: &mut Frame, area: Rect, app: &App, n: &Headline, span: &filter::Span, short: bool) {
    let t = &app.theme;
    let n = match n {
        Ok(n) => n,
        Err((text, warn)) => {
            let style = if *warn { t.s(t.warn()) } else { t.s_dim() };
            f.render_widget(
                Paragraph::new(Span::styled(
                    widgets::truncate(text, area.width as usize),
                    style,
                )),
                area,
            );
            return;
        }
    };
    let w = area.width as usize;
    let rows = if short {
        let line = Line::from(widgets::clip(compact(app, n, span, w).spans, w));
        f.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, area.y, area.width, 1),
        );
        1
    } else {
        let items = tiles(app, n, span, area.width);
        let min_w = (area.width / items.len() as u16).saturating_sub(2).max(14);
        // Four rows a row of tiles, less the gap under the last.
        (super::tiles(f, area, &items, min_w) * 4).saturating_sub(1)
    };
    if let Some(line) = fmt::price_note(t, &n.total, w) {
        if rows < area.height {
            f.render_widget(
                Paragraph::new(line),
                Rect::new(area.x, area.y + rows, area.width, 1),
            );
        }
    }
}

/// How tall the headline's inside is: tiles, or one line when `short`.
fn headline_h(app: &App, n: &Headline, span: &filter::Span, w: u16, short: bool) -> u16 {
    let Ok(n) = n else {
        return 1;
    };
    let rows = if short {
        1
    } else {
        let count = tiles(app, n, span, w).len();
        let min_w = (w / count as u16).saturating_sub(2).max(14);
        super::tiles_h(count, w, min_w)
    };
    rows + u16::from(n.total.has_price_note())
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, scope: &Scope, span: &filter::Span) {
    let t = &app.theme;
    let inner_w = area.width.saturating_sub(4);
    // Read once: every pass goes over the whole ledger.
    let n = numbers(app, scope, span);
    // Tiles when they fit on one row; one line on a short screen.
    let short = area.height < 12 || headline_h(app, &n, span, inner_w, false) > 4;
    let head_h = (headline_h(app, &n, span, inner_w, short) + 2).min(area.height);
    let top = Rect::new(area.x, area.y, area.width, head_h);
    let title = match scope.acc {
        Some(acc) => format!("This computer · {}", acc.title()),
        None => "This computer · every account".to_string(),
    };
    card(f, top, &title, t, None);
    let note = [
        format!("{} · API list prices", span.whole_days()),
        span.whole_days(),
    ]
    .into_iter()
    .find(|n| widgets::width(n) + widgets::width(&title) + 8 <= area.width as usize);
    if let Some(note) = note {
        card_note(f, top, Line::from(Span::styled(note, t.s_dim())), t);
    }
    let inner = Rect::new(
        top.x + 2,
        top.y + 1,
        top.width.saturating_sub(4),
        top.height.saturating_sub(2),
    );
    headline(f, inner, app, &n, span, short);

    let mut rest = Rect::new(
        area.x,
        area.y + top.height,
        area.width,
        area.height.saturating_sub(top.height),
    );
    if let Some(acc) = scope.acc {
        let h = limits(f, rest, app, acc);
        rest.y += h;
        rest.height -= h;
    }
    split(f, rest, app, scope, span);
}

/// The span split the other way from the pick: every account's share for
/// Overview, every model's for one account.
fn split(f: &mut Frame, area: Rect, app: &App, scope: &Scope, span: &filter::Span) {
    let Some(d) = &app.analytics.data else { return };
    let Ok(usage) = &d.usage else { return };
    let keep = |e: &crate::usage::ledger::Entry| scope.in_span(e, span);
    let total = data::sum(&usage.entries, keep);
    if total.tokens == 0 || area.height < 4 {
        return;
    }
    if scope.is_account() {
        let rows = data::groups_by_value(&usage.entries, keep, |e| &e.model);
        let h = (rows.len() as u16 + 3).min(area.height);
        let rect = Rect::new(area.x, area.y, area.width, h);
        let ids: Vec<&str> = rows.iter().map(|(id, _)| id.as_str()).collect();
        let names = fmt::labels(app, GroupBy::Model, &ids);
        let name = |k: &str, w: usize| {
            let at = ids.iter().position(|id| *id == k);
            widgets::fit(at.map_or(k, |i| names[i].as_str()), w)
        };
        super::spaces::table(
            f,
            rect,
            app,
            &format!("By model · {}", span.short()),
            "MODEL",
            &rows,
            &total,
            0,
            super::spaces::longest(&rows, name),
            name,
        );
    } else {
        // The table orders the rows by its share, the unknown last.
        let rows = data::groups_by_value(&usage.entries, keep, |e| &e.account);
        let has_unknown = rows.iter().any(|(k, _)| fmt::unknown_agent(k).is_some());
        let note_h = u16::from(has_unknown && area.height >= rows.len() as u16 + 4);
        let h = (rows.len() as u16 + 3).min(area.height - note_h);
        let rect = Rect::new(area.x, area.y, area.width, h);
        if note_h > 0 {
            let note = widgets::truncate(fmt::UNKNOWN_NOTE, area.width as usize);
            f.render_widget(
                Paragraph::new(Span::styled(note, app.theme.s_dim())),
                Rect::new(area.x, area.y + h, area.width, 1),
            );
        }
        let name = |k: &str, w: usize| widgets::fit(&fmt::account_name(app, k), w);
        super::spaces::table(
            f,
            rect,
            app,
            &format!("By account · {}", span.short()),
            "ACCOUNT",
            &rows,
            &total,
            0,
            super::spaces::longest(&rows, name),
            name,
        );
    }
}

/// Every limit of the account, from every computer on it, in a card as
/// tall as its lines. Returns the height it took.
fn limits(f: &mut Frame, area: Rect, app: &App, acc: &Account) -> u16 {
    let t = &app.theme;
    if area.height < 4 {
        return 0;
    }
    let w = area.width.saturating_sub(4) as usize;
    let grouped = acc.snapshot().is_some_and(|s| !s.quota_groups.is_empty());
    let c = LimitCols::new(w, 24, app.settings.clock_24h, grouped);
    let now = Utc::now();
    // A stale reading's percentages are not now's: say so instead.
    let stale = super::selector::stale(app, acc, now);
    let lines = if stale {
        let read = acc
            .snapshot()
            .map(|s| crate::model::ago(s.fetched_at, now))
            .unwrap_or_default();
        let text = format!(
            "stale · last read {read} · those limits are not this cycle's · press u to refresh"
        );
        vec![vec![Span::styled(
            widgets::truncate(&text, w),
            t.s(t.warn()),
        )]]
    } else {
        limit_lines(app, acc, &c, now)
    };
    let has_limits =
        !stale && acc.snapshot().is_some() && app.derived.logged_in.contains(&acc.key());
    let h = (lines.len() as u16 + 2 + u16::from(has_limits)).min(area.height);
    let rect = Rect::new(area.x, area.y, area.width, h);
    card(f, rect, "Limits · all computers", t, None);
    // Column titles only over limits: not over why there are none.
    let mut out = Vec::new();
    if has_limits {
        out.push(Line::from(c.header(t)));
    }
    out.extend(lines.into_iter().map(Line::from));
    f.render_widget(
        Paragraph::new(out),
        Rect::new(
            rect.x + 2,
            rect.y + 1,
            rect.width.saturating_sub(4),
            h.saturating_sub(2),
        ),
    );
    h
}
