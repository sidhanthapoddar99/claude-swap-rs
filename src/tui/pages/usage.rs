//! Usage: every limit of every account, in one box per agent. The columns are
//! the same in every box, so the bars, the percents, the countdowns and the
//! dates line up down the page.

use chrono::{DateTime, Utc};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::boxes::{plan, scroll};
use super::{dot, head, limit_lines, name_cell, paint_row, plan_text, row_style, LimitCols};
use crate::harness::Harness;
use crate::store::Account;
use crate::tui::app::{Action, App, Focus, Page};
use crate::tui::widgets::{self, card_with, fit, Hits};

/// The widest the bar gets.
const BAR_MAX: usize = 30;

/// Column widths for a box whose inside is `w` cells wide.
struct Cols {
    name: usize,
    lim: LimitCols,
}

impl Cols {
    fn new(w: usize, clock_24h: bool, grouped: bool) -> Cols {
        let name = (w / 5).clamp(14, 22);
        // The marker, the dot, the name and a space; the limit has the rest.
        let lim = LimitCols::new(w.saturating_sub(3 + name + 1), BAR_MAX, clock_24h, grouped);
        Cols { name, lim }
    }

    /// The whole line.
    fn width(&self) -> usize {
        3 + self.name + 1 + self.lim.width()
    }
}

/// The lines of one account. The name is on the first and the plan on the
/// second; beside them one line per limit, with a warning under the limit it
/// is about.
fn block(
    app: &App,
    acc: &Account,
    c: &Cols,
    selected: bool,
    now: DateTime<Utc>,
) -> Vec<Line<'static>> {
    let t = &app.theme;
    // What goes right of the name, a line at a time.
    let mut rows = limit_lines(app, acc, &c.lim, now);

    // The plan has the second line of the name column, so it gets a line
    // even when the account has one limit only.
    let plan = plan_text(app, acc);
    if !plan.is_empty() && rows.len() < 2 {
        rows.push(Vec::new());
    }
    let (mark, _) = row_style(app, selected);
    rows.into_iter()
        .enumerate()
        .map(|(i, cells)| {
            let mut spans = vec![mark.clone()];
            match i {
                0 => {
                    spans.push(dot(app, acc));
                    // The box names the agent, so the name stands alone.
                    spans.extend(name_cell(app, acc, c.name, selected, false));
                }
                1 if !plan.is_empty() => {
                    spans.push(Span::raw("  "));
                    spans.push(Span::styled(fit(&plan, c.name), t.s_faint()));
                }
                _ => spans.push(Span::raw(" ".repeat(2 + c.name))),
            }
            spans.push(Span::raw(" "));
            spans.extend(cells);
            Line::from(spans)
        })
        .collect()
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let now = Utc::now();
    if app.reg.accounts.is_empty() {
        super::no_accounts(f, area, app);
        return;
    }
    let accounts = &app.on(Page::Usage).accounts;
    if accounts.is_empty() {
        super::all_left_out(f, area, app);
        return;
    }
    if area.height < 4 || area.width < 12 {
        return;
    }
    let focused = app.focus == Focus::Main;
    // Every box has a border and a cell of padding on each side.
    let grouped = accounts
        .iter()
        .any(|a| a.snapshot().is_some_and(|s| !s.quota_groups.is_empty()));
    let c = Cols::new(area.width as usize - 4, app.settings.clock_24h, grouped);
    let sel = app.row().min(accounts.len() - 1);
    let blocks: Vec<Vec<Line>> = accounts
        .iter()
        .enumerate()
        .map(|(i, a)| block(app, a, &c, focused && i == sel, now))
        .collect();
    let agents: Vec<Harness> = accounts.iter().map(|a| a.harness).collect();
    let lens: Vec<usize> = blocks.iter().map(Vec::len).collect();

    // One header for all the boxes, above the first.
    let view_h = area.height as usize - 1;
    let mut header = vec![Span::raw("   "), head(t, "ACCOUNT", c.name + 1)];
    header.extend(c.lim.header(t));
    f.render_widget(
        Paragraph::new(Line::from(header)),
        Rect::new(area.x + 2, area.y, area.width - 4, 1),
    );

    // A blank line between accounts when everything still fits.
    let roomy = plan(&agents, &lens, 1);
    let plan = if roomy.total <= view_h {
        roomy
    } else {
        plan(&agents, &lens, 0)
    };
    let top = scroll(&plan, &lens, sel, view_h);
    let end = top + view_h;
    let screen_y = |line: usize| area.y + 1 + (line - top) as u16;

    for g in &plan.groups {
        let Some((from, to, sides)) = g.shown(top, end) else {
            continue;
        };
        // The box with the selection wears its agent's colour.
        let color = t.harness(g.harness);
        let border = if focused && g.accounts.contains(&sel) {
            color
        } else {
            t.border()
        };
        let title = Line::from(Span::styled(
            g.harness.name(),
            Style::default().fg(color).add_modifier(Modifier::BOLD),
        ));
        let rect = Rect::new(area.x, screen_y(from), area.width, (to - from) as u16);
        let inner = card_with(f, rect, title, t, border, sides);

        for i in g.accounts.clone() {
            let selected = focused && i == sel;
            for (k, line) in blocks[i].iter().enumerate() {
                let y = plan.at[i] + k;
                if y < top || y >= end {
                    continue;
                }
                let rect = Rect::new(inner.x, screen_y(y), inner.width, 1);
                if selected {
                    paint_row(f, rect, Style::default().bg(t.raised()));
                }
                f.render_widget(Paragraph::new(line.clone()), rect);
                hits.add(rect, Action::Row(i));
            }
        }
    }

    // Say so when accounts are out of view, at the end of the header.
    if plan.total > view_h {
        let whole = |i: &usize| plan.at[*i] >= top && plan.at[*i] + lens[*i] <= end;
        let shown: Vec<usize> = (0..accounts.len()).filter(whole).collect();
        if let (Some(first), Some(last)) = (shown.first(), shown.last()) {
            let text = format!("{}–{} of {}", first + 1, last + 1, accounts.len());
            let tw = widgets::width(&text);
            if c.width() + 2 + tw + 4 <= area.width as usize {
                f.render_widget(
                    Paragraph::new(Span::styled(text, t.s_faint())),
                    Rect::new(area.x + area.width - tw as u16 - 2, area.y, tw as u16, 1),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::pages::BAR_MIN;

    #[test]
    fn the_columns_never_ask_for_more_than_the_width() {
        // 53 cells is what the smallest frame leaves inside a box.
        for clock_24h in [true, false] {
            for w in 53..200 {
                let c = Cols::new(w, clock_24h, false);
                assert!(c.width() <= w, "{w}: {}", c.width());
                assert!(
                    (BAR_MIN..=BAR_MAX).contains(&c.lim.bar),
                    "{w}: {}",
                    c.lim.bar
                );
                assert!(c.lim.date == 0 || c.lim.date >= 16, "{w}: {}", c.lim.date);
                let grouped = Cols::new(w, clock_24h, true);
                assert!(grouped.width() <= w, "{w}: {}", grouped.width());
                assert_eq!(grouped.lim.label, crate::view::GROUP_LABEL_W);
            }
            // The date is the first thing a narrow screen gives up.
            assert_eq!(Cols::new(53, clock_24h, false).lim.date, 0);
            assert!(Cols::new(100, clock_24h, false).lim.date >= 18);
        }
    }
}
