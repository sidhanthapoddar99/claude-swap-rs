//! Summary: this computer's headline numbers for the pick above, and for
//! an account, every limit it has.
//!
//! The headline is this computer's: dollars and tokens over 7 and 30 days,
//! today's tokens and the model that took the most. An account adds its
//! limits as the vendor counts them, from every computer on it: the
//! selector above shows only the one it follows.

use chrono::{Duration, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Sum};
use super::{fmt, Scope};
use crate::store::Account;
use crate::tui::app::App;
use crate::tui::pages::{limit_lines, LimitCols};
use crate::tui::widgets::{self, card, card_note};

/// This computer's headline numbers.
struct Numbers {
    week: Sum,
    month: Sum,
    day: Sum,
    /// The model with the most tokens over 30 days, and its share.
    top: Option<(String, f64)>,
}

/// The headline numbers, or what to say instead and whether it is a warning.
fn numbers(app: &App, scope: &Scope) -> Result<Numbers, (String, bool)> {
    let Some(d) = &app.analytics.data else {
        return Err((
            "Reading the agents' logs for this computer's tokens…".to_string(),
            false,
        ));
    };
    let usage = match &d.usage {
        Ok(u) if u.entries.iter().any(|e| scope.keeps(e)) => u,
        Ok(u) if !u.entries.is_empty() => {
            let name = scope.acc.map(Account::title).unwrap_or_default();
            return Err((
                format!("No token usage on {name} from this computer."),
                false,
            ));
        }
        Ok(_) => {
            return Err((
                "No token usage on this computer yet. Use an agent, then press R.".to_string(),
                false,
            ))
        }
        Err(e) => return Err((format!("Could not read the agents' logs: {e}"), true)),
    };
    let today = d.today;
    let last = |n: i64| {
        let from = today - Duration::days(n - 1);
        data::sum(&usage.entries, |e| {
            scope.keeps(e) && data::days(e, from, today)
        })
    };
    let month = last(30);
    let top = data::groups(&usage.entries, data::GroupBy::Model, |e| {
        scope.keeps(e) && data::days(e, today - Duration::days(29), today)
    })
    .into_iter()
    .next()
    .map(|(model, s)| (model, s.tokens as f64 / month.tokens.max(1) as f64 * 100.0));
    Ok(Numbers {
        week: last(7),
        day: last(1),
        month,
        top,
    })
}

/// A value in the accent colour: a floor with `+` when part of it has no
/// price, a `?` in the warning colour when none of it has.
fn money(app: &App, s: &Sum) -> Span<'static> {
    let t = &app.theme;
    fmt::value_span(t, s, Style::default().fg(t.accent()), 12)
}

/// The headline as four tiles: value over 7 and 30 days, today's tokens and
/// the top model.
fn tiles(app: &App, n: &Numbers) -> Vec<[Line<'static>; 3]> {
    let t = &app.theme;
    let toks = |s: &Sum| Span::styled(format!("{} tokens", fmt::tokens(s.tokens)), t.s_faint());
    let mut items = vec![
        fmt::tile(t, money(app, &n.week), "last 7 days", toks(&n.week)),
        fmt::tile(t, money(app, &n.month), "last 30 days", toks(&n.month)),
        fmt::tile(
            t,
            Span::styled(fmt::tokens(n.day.tokens), t.s_text()),
            "tokens today",
            Span::styled(
                if n.day.tokens == 0 {
                    "nothing yet".to_string()
                } else {
                    fmt::value(&n.day, 12)
                },
                t.s_faint(),
            ),
        ),
    ];
    if let Some((model, share)) = &n.top {
        items.push(fmt::tile(
            t,
            Span::styled(model.clone(), t.s_text()),
            "top model, 30d",
            Span::styled(format!("{share:.0}% of tokens"), t.s_faint()),
        ));
    }
    items
}

/// The same numbers on one line, for a short screen.
fn compact(app: &App, n: &Numbers) -> Line<'static> {
    let t = &app.theme;
    let bold = |s: Span<'static>| {
        let style = s.style.add_modifier(Modifier::BOLD);
        Span::styled(s.content, style)
    };
    let mut spans = vec![
        bold(money(app, &n.week)),
        Span::styled(" 7 days   ", t.s_dim()),
        bold(money(app, &n.month)),
        Span::styled(" 30 days   ", t.s_dim()),
        bold(Span::styled(fmt::tokens(n.day.tokens), t.s_text())),
        Span::styled(" tokens today", t.s_dim()),
    ];
    if let Some((model, _)) = &n.top {
        spans.push(Span::styled("   top ", t.s_dim()));
        spans.push(Span::styled(model.clone(), t.s_text()));
    }
    Line::from(spans)
}

/// Draw the headline into the card's inside.
fn headline(f: &mut Frame, area: Rect, app: &App, scope: &Scope, short: bool) {
    let t = &app.theme;
    let n = match numbers(app, scope) {
        Ok(n) => n,
        Err((text, warn)) => {
            let style = if warn { t.s(t.warn()) } else { t.s_dim() };
            f.render_widget(
                Paragraph::new(Span::styled(
                    widgets::truncate(&text, area.width as usize),
                    style,
                )),
                area,
            );
            return;
        }
    };
    let w = area.width as usize;
    let rows = if short {
        let line = Line::from(widgets::clip(compact(app, &n).spans, w));
        f.render_widget(
            Paragraph::new(line),
            Rect::new(area.x, area.y, area.width, 1),
        );
        1
    } else {
        let items = tiles(app, &n);
        let min_w = (area.width / items.len() as u16).saturating_sub(2).max(14);
        // Four rows a row of tiles, less the gap under the last.
        (super::tiles(f, area, &items, min_w) * 4).saturating_sub(1)
    };
    if let Some(line) = fmt::unpriced_line(t, &n.month, w) {
        if rows < area.height {
            f.render_widget(
                Paragraph::new(line),
                Rect::new(area.x, area.y + rows, area.width, 1),
            );
        }
    }
}

/// How tall the headline's inside is: tiles, or one line when `short`.
fn headline_h(app: &App, scope: &Scope, w: u16, short: bool) -> u16 {
    let Ok(n) = numbers(app, scope) else {
        return 1;
    };
    let rows = if short {
        1
    } else {
        let count = tiles(app, &n).len();
        let min_w = (w / count as u16).saturating_sub(2).max(14);
        super::tiles_h(count, w, min_w)
    };
    rows + u16::from(!n.month.unpriced.is_empty())
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, scope: &Scope) {
    let t = &app.theme;
    let inner_w = area.width.saturating_sub(4);
    // Tiles when they fit on one row; one line on a short screen.
    let short = area.height < 12 || headline_h(app, scope, inner_w, false) > 4;
    let head_h = (headline_h(app, scope, inner_w, short) + 2).min(area.height);
    let top = Rect::new(area.x, area.y, area.width, head_h);
    let title = match scope.acc {
        Some(acc) => format!("This computer · {}", acc.title()),
        None => "This computer · every account".to_string(),
    };
    card(f, top, &title, t, None);
    if area.width > 60 {
        card_note(
            f,
            top,
            Line::from(Span::styled("API list prices", t.s_faint())),
            t,
        );
    }
    let inner = Rect::new(
        top.x + 2,
        top.y + 1,
        top.width.saturating_sub(4),
        top.height.saturating_sub(2),
    );
    headline(f, inner, app, scope, short);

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
    split(f, rest, app, scope);
}

/// The last 30 days split the other way from the pick: every account's
/// share for Overview, every model's for one account.
fn split(f: &mut Frame, area: Rect, app: &App, scope: &Scope) {
    let Some(d) = &app.analytics.data else { return };
    let Ok(usage) = &d.usage else { return };
    let from = d.today - Duration::days(29);
    let keep = |e: &crate::usage::ledger::Entry| scope.keeps(e) && data::days(e, from, d.today);
    let total = data::sum(&usage.entries, keep);
    if total.tokens == 0 || area.height < 4 {
        return;
    }
    if scope.is_account() {
        let rows = data::groups_by_value(&usage.entries, keep, |e| &e.model);
        let h = (rows.len() as u16 + 3).min(area.height);
        let rect = Rect::new(area.x, area.y, area.width, h);
        super::spaces::table(
            f,
            rect,
            app,
            "By model · last 30 days",
            "MODEL",
            &rows,
            &total,
            0,
            widgets::fit,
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
                Paragraph::new(Span::styled(note, app.theme.s_faint())),
                Rect::new(area.x, area.y + h, area.width, 1),
            );
        }
        super::spaces::table(
            f,
            rect,
            app,
            "By account · last 30 days",
            "ACCOUNT",
            &rows,
            &total,
            0,
            |k, w| widgets::fit(&fmt::account_name(app, k), w),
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
