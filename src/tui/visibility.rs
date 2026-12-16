//! The dialog behind `v` in an account's menu: switch the account on or off,
//! and choose the pages that show it.
//!
//! ```text
//! [x] Enable account
//! [-] Show in tabs
//!     [x] Overview
//!     [ ] Analytics
//!     [x] Usage
//!     [x] Resets
//! ```
//!
//! Space or Enter toggles the row under the cursor, and the change is saved
//! at once. "Show in tabs" turns every page on, or every page off when all
//! are on; it shows `-` when only some are. While the account is disabled
//! the pages are greyed and cannot be toggled: a disabled account is on the
//! Accounts page only. Its choices are kept for when it is enabled again.
//! The rules themselves live in `access`.

use anyhow::Result;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::app::{Action, App, Modal};
use super::theme::{Theme, ARROW};
use super::widgets::{self, card, fit, Chip, Hits};
use crate::access::{self, Shown, Tab};
use crate::manage;
use crate::store::Account;

/// One line of the dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Enable,
    /// "Show in tabs": every page at once.
    Tabs,
    Tab(Tab),
}

pub const ROWS: [Row; 6] = [
    Row::Enable,
    Row::Tabs,
    Row::Tab(Tab::Overview),
    Row::Tab(Tab::Analytics),
    Row::Tab(Tab::Usage),
    Row::Tab(Tab::Resets),
];

/// What a box shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    On,
    Off,
    /// Some pages, not all: `[-]`.
    Mixed,
}

impl Mark {
    fn boxed(self) -> &'static str {
        match self {
            Mark::On => "[x]",
            Mark::Off => "[ ]",
            Mark::Mixed => "[-]",
        }
    }
}

pub fn mark(acc: &Account, row: Row) -> Mark {
    let on = |b: bool| if b { Mark::On } else { Mark::Off };
    match row {
        Row::Enable => on(access::enabled(acc)),
        Row::Tabs => match access::shown(acc) {
            Shown::All => Mark::On,
            Shown::None => Mark::Off,
            Shown::Some => Mark::Mixed,
        },
        Row::Tab(tab) => on(access::chosen_on(acc, tab)),
    }
}

/// Can the row be toggled now? The pages wait while the account is off.
pub fn active(acc: &Account, row: Row) -> bool {
    match row {
        Row::Enable => true,
        Row::Tabs | Row::Tab(_) => access::enabled(acc),
    }
}

fn label(row: Row) -> &'static str {
    match row {
        Row::Enable => "Enable account",
        Row::Tabs => "Show in tabs",
        Row::Tab(tab) => tab.title(),
    }
}

/// Said after the box, dim.
fn detail(acc: &Account, row: Row) -> &'static str {
    match row {
        Row::Enable if access::enabled(acc) => "launched, picked and refreshed",
        Row::Enable => "Accounts page only · no launch, no refresh",
        Row::Tabs if !access::enabled(acc) => "applies once enabled",
        _ => "",
    }
}

/// Toggle `row` and save it. Returns what to say, when there is more to it
/// than the box that changed.
pub fn toggle(acc: &mut Account, row: Row) -> Result<Option<String>> {
    if !active(acc, row) {
        return Ok(Some(
            "Enable the account first: its pages count only while it is on.".to_string(),
        ));
    }
    match row {
        Row::Enable => {
            let on = !access::enabled(acc);
            let done = manage::set_enabled(acc, on)?;
            let what = if on {
                format!("{} is enabled.", acc.title())
            } else {
                format!("{} is disabled.", acc.title())
            };
            Ok(Some(match done.note(acc.harness) {
                Some(note) => format!("{what} {note}"),
                None => what,
            }))
        }
        Row::Tabs => {
            let show = access::shown(acc) != Shown::All;
            manage::set_shown(acc, &Tab::ALL, show)?;
            Ok(None)
        }
        Row::Tab(tab) => {
            let show = !access::chosen_on(acc, tab);
            manage::set_shown(acc, &[tab], show)?;
            Ok(None)
        }
    }
}

/// One row of the table, `width` cells wide: the dialog's, and the
/// Accounts page's card, which shows the same table. `cursor` is whether the
/// row is the dialog's picked one; `None` draws it with no cursor column,
/// as the card does.
pub fn row_line(
    t: &Theme,
    acc: &Account,
    row: Row,
    cursor: Option<bool>,
    width: usize,
) -> Line<'static> {
    const LABEL_W: usize = 18;
    let selected = cursor == Some(true);
    let bg = if selected { t.raised() } else { t.panel() };
    let live = active(acc, row);
    let m = mark(acc, row);
    let color = if !live {
        t.faint()
    } else {
        match m {
            Mark::On => t.ok(),
            Mark::Mixed => t.warn(),
            Mark::Off => t.dim(),
        }
    };
    let indent = if matches!(row, Row::Tab(_)) {
        "    "
    } else {
        ""
    };
    let text = if !live {
        t.faint()
    } else if selected || cursor.is_none() {
        t.text()
    } else {
        t.dim()
    };
    let gutter = if cursor.is_some() { 2 } else { 0 };
    let room = width.saturating_sub(gutter + 4 + LABEL_W);
    let mut spans = Vec::new();
    if cursor.is_some() {
        spans.push(Span::styled(
            if selected {
                format!("{ARROW} ")
            } else {
                "  ".to_string()
            },
            Style::default().fg(t.accent()).bg(bg),
        ));
    }
    spans.extend([
        Span::styled(
            format!("{indent}{} ", m.boxed()),
            Style::default().fg(color).bg(bg),
        ),
        Span::styled(
            fit(label(row), LABEL_W.saturating_sub(indent.len())),
            Style::default().fg(text).bg(bg).add_modifier(if selected {
                Modifier::BOLD
            } else {
                Modifier::empty()
            }),
        ),
        Span::styled(
            widgets::truncate(detail(acc, row), room),
            Style::default().fg(t.faint()).bg(bg),
        ),
    ]);
    Line::from(spans)
}

/// The whole table, as the Accounts page's card shows it.
pub fn table(t: &Theme, acc: &Account, width: usize) -> Vec<Line<'static>> {
    ROWS.into_iter()
        .map(|row| row_line(t, acc, row, None, width))
        .collect()
}

pub fn draw(f: &mut Frame, screen: Rect, app: &App, hits: &mut Hits) {
    let Some(Modal::Visibility { key, sel }) = &app.modal else {
        return;
    };
    let Some(acc) = app.all.get(key) else {
        return;
    };
    let t = &app.theme;
    let title = format!("{} · {}", acc.harness.name(), acc.title());
    let hint = "saved as soon as you toggle";
    let w = 60u16.max(widgets::width(&title) as u16 + 8);
    // Borders, the hint and a blank line, the rows, a blank line, the keys.
    let h = ROWS.len() as u16 + 6;
    let rect = super::ui::dialog(f, screen, w, h);
    let inner = card(f, rect, &title, t, Some(t.accent()));
    // A click on the dialog that misses every row leaves it open.
    hits.add(rect, Action::Ignore);
    f.render_widget(
        Paragraph::new(Span::styled(
            widgets::truncate(hint, inner.width as usize),
            t.s_faint(),
        )),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    for (i, row) in ROWS.into_iter().enumerate() {
        let y = inner.y + 2 + i as u16;
        if y >= inner.y + inner.height {
            break;
        }
        let rect = Rect::new(inner.x, y, inner.width, 1);
        let selected = i == *sel;
        let bg = if selected { t.raised() } else { t.panel() };
        super::pages::paint_row(f, rect, Style::default().bg(bg));
        let line = row_line(t, acc, row, Some(selected), inner.width as usize);
        f.render_widget(Paragraph::new(line), rect);
        hits.add(rect, Action::Tick(i));
    }
    widgets::chips(
        f,
        Rect::new(inner.x, rect.y + rect.height - 2, inner.width, 1),
        &[
            Chip {
                key: "space",
                label: "toggle",
                action: Action::Tick(*sel),
            },
            Chip {
                key: "esc",
                label: "close",
                action: Action::ModalCancel,
            },
        ],
        hits,
        t,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::harness::Harness;
    use crate::store::AccountMeta;

    fn account() -> Account {
        Account {
            harness: Harness::Codex,
            meta: AccountMeta {
                id: 1,
                label: "work".into(),
                ..AccountMeta::default()
            },
        }
    }

    #[test]
    fn show_in_tabs_is_on_off_or_mixed_from_the_pages() {
        let mut acc = account();
        assert_eq!(mark(&acc, Row::Tabs), Mark::On);
        acc.meta.hidden_in.insert(Tab::Analytics);
        assert_eq!(mark(&acc, Row::Tabs), Mark::Mixed);
        assert_eq!(mark(&acc, Row::Tab(Tab::Analytics)), Mark::Off);
        acc.meta.hidden_in.extend(Tab::ALL);
        assert_eq!(mark(&acc, Row::Tabs), Mark::Off);
    }

    #[test]
    fn the_pages_are_greyed_while_disabled_and_keep_their_marks() {
        let mut acc = account();
        acc.meta.hidden_in.insert(Tab::Usage);
        acc.meta.enabled = false;
        assert!(active(&acc, Row::Enable));
        assert!(!active(&acc, Row::Tabs));
        assert!(ROWS[2..].iter().all(|r| !active(&acc, *r)));
        // The choices stay as they were, to come back on enabling.
        assert_eq!(mark(&acc, Row::Tabs), Mark::Mixed);
        assert_eq!(mark(&acc, Row::Tab(Tab::Usage)), Mark::Off);
        assert_eq!(detail(&acc, Row::Tabs), "applies once enabled");
    }
}
