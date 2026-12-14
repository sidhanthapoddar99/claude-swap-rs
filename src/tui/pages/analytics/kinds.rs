//! The card of the Tokens tab that splits the filter's tokens by kind: cache
//! read, cache write, new input and output, each with its value at its own
//! price and its share of all the tokens.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::Sum;
use super::fmt;
use crate::tui::app::App;
use crate::tui::pages::head;
use crate::tui::widgets::{card, fit, fit_right, width};
use crate::usage::tokens::TokenKind;

const GAP: usize = 2;
/// `cache write`.
const NAME: usize = 11;
const TOK: usize = 6;
const USD: usize = 8;
const PCT: usize = 4;
/// The shortest bar worth drawing, and the longest.
const BAR: (usize, usize) = (4, 24);
/// The borders of the card, and the space inside them.
const FRAME: usize = 4;

/// The narrowest it can be, with a dot before each name.
pub const MIN_W: u16 = (FRAME + 2 + NAME + 1 + TOK + 1 + USD + GAP + PCT) as u16;

/// The shortest it can be: the borders, the column names and the kinds.
pub const MIN_H: u16 = 2 + 1 + TokenKind::ALL.len() as u16;

/// How tall it wants to be: with a line for the reasoning in the output when
/// the agents reported any.
pub fn height(total: &Sum) -> u16 {
    MIN_H + u16::from(total.detail.reasoning > 0)
}

/// Draw it for the days `dates` names. With `keyed` each kind has the colour
/// of its part of the bars; else no dots, since the bars' colours then stand
/// for something else.
pub fn draw(f: &mut Frame, area: Rect, app: &App, total: &Sum, dates: &str, keyed: bool) {
    let t = &app.theme;
    let inner = card(f, area, &title(total, dates, area.width), t, None);
    let dot_w = if keyed { 2 } else { 0 };
    let fixed = dot_w + NAME + 1 + TOK + 1 + USD + GAP + PCT;
    // The bar and the space after it.
    let room = (inner.width as usize).saturating_sub(fixed + 1);
    let bar = if room < BAR.0 { 0 } else { room.min(BAR.1) };
    let share_w = PCT + if bar > 0 { bar + 1 } else { 0 };
    let share = ["SHARE OF TOKENS", "TOKEN SHARE", "SHARE"]
        .into_iter()
        .find(|name| width(name) <= share_w)
        .unwrap_or("  %");
    let mut lines = vec![Line::from(vec![
        head(t, "KIND", dot_w + NAME + 1),
        head(t, &fit_right("TOKENS", TOK), TOK + 1),
        head(t, &fit_right("VALUE", USD), USD + GAP),
        head(t, share, share_w),
    ])];
    for kind in TokenKind::ALL {
        let part = total.kind(kind);
        let mut spans = Vec::new();
        if keyed {
            spans.push(fmt::dot(fmt::kind_color(t, kind)));
        }
        spans.extend([
            Span::styled(fit(kind.name(), NAME), t.s_text()),
            Span::raw(" "),
            fmt::tokens_cell(t, part.tokens, TOK),
            Span::raw(" "),
            fmt::money(t, &part, USD),
            Span::raw(" ".repeat(GAP)),
        ]);
        let frac = part.tokens as f64 / total.tokens.max(1) as f64;
        let color = if keyed {
            fmt::kind_color(t, kind)
        } else {
            t.accent()
        };
        spans.extend(fmt::share(t, frac, bar, color));
        lines.push(Line::from(spans));
        let reasoning = total.detail.reasoning;
        if kind == TokenKind::Output && reasoning > 0 && area.height > MIN_H {
            let text = format!("of which {} reasoning", fmt::tokens(reasoning));
            let lead = " ".repeat(dot_w + GAP);
            lines.push(Line::from(Span::styled(lead + &text, t.s_dim())));
        }
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// The days and the total, as much of it as fits in a card `w` wide.
fn title(total: &Sum, dates: &str, w: u16) -> String {
    let tokens = fmt::tokens(total.tokens);
    let value = fmt::value(total, 12);
    [
        format!("{dates} · {tokens} tokens · {value}"),
        format!("{dates} · {tokens} · {value}"),
        format!("All · {tokens} · {value}"),
    ]
    .into_iter()
    .find(|title| width(title) + 5 <= w as usize)
    .unwrap_or_else(|| "By kind".to_string())
}
