//! The Analytics page's keys and mouse: the tabs, the pick, the one filter
//! and its window, the crosshair, and the cycle table.

use std::time::Instant;

use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::{filter, Choice, Tab, View};
use crate::tui::app::{Action, App, Focus, Page, Tone};

/// Far enough to reach either end of anything.
const FAR: i64 = 100_000;

/// The rows a page key moves in the cycle table: a tableful.
const CYCLES: i64 = super::cycles::ROWS as i64;

/// The window being dragged: where it was grabbed, and where it stood then.
#[derive(Debug, Clone)]
pub struct Drag {
    from_x: u16,
    view: View,
    moved: bool,
}

/// How many days a drag of `dx` cells moves a window of `days` drawn `w`
/// cells wide: the day under the pointer stays under it. A window of a day
/// or two turns a day each third of the chart instead of each whole width.
pub fn drag_days(dx: i64, w: u16, days: i64) -> i64 {
    let per_day = f64::from(w.max(1)) / days.max(3) as f64;
    (dx as f64 / per_day).round() as i64
}

impl App {
    /// The page's own keys, while its content has the focus: Tab steps
    /// through the tabs, ↑↓ pick what they show, ←→ move the window through
    /// time. While the cycle table has the arrows, ↑↓ and Enter are its
    /// own. The number keys still jump to pages. Says whether the
    /// key was used.
    pub(in crate::tui) fn analytics_key(&mut self, key: KeyEvent) -> bool {
        if self.page != Page::Analytics || self.focus != Focus::Main {
            return false;
        }
        let tab = self.analytics.tab;
        if key.code == KeyCode::Char('H') {
            self.dispatch(Action::AnalyticsTab(Tab::GlobalResets.index()));
            return true;
        }
        let scoped = self.selected_key().is_some();
        if self.analytics.cycles.focused && self.cycle_table_key(key.code) {
            return true;
        }
        let shift = key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Tab | KeyCode::Char(']') | KeyCode::Char('t') => {
                self.dispatch(Action::AnalyticsTab(tab.step(1).index()))
            }
            KeyCode::BackTab | KeyCode::Char('[') | KeyCode::Char('T') => {
                self.dispatch(Action::AnalyticsTab(tab.step(-1).index()))
            }
            code if tab == Tab::GlobalResets => return self.global_history_key(code),
            KeyCode::Char('R') => self.dispatch(Action::AnalyticsReload),
            KeyCode::Char('r') => self.next_filter(),
            KeyCode::Char('w') if tab != Tab::Usage => {
                self.analytics.set_per(self.analytics.per.next())
            }
            KeyCode::Char('g') if tab == Tab::Tokens => self.analytics.next_group(scoped),
            KeyCode::Char('c') => self.focus_cycles(),
            // Some terminals keep Shift+←→ for themselves, so `,` and `.`
            // do the same.
            KeyCode::Left if shift => self.step_mark(-1),
            KeyCode::Right if shift => self.step_mark(1),
            KeyCode::Char(',') => self.step_mark(-1),
            KeyCode::Char('.') => self.step_mark(1),
            // ←→ only: `h` is back to the sidebar and `l` signs in, on
            // every page.
            KeyCode::Left => self.pan_analytics(1),
            KeyCode::Right => self.pan_analytics(-1),
            KeyCode::Home => self.pan_analytics(FAR),
            KeyCode::End => self.dispatch(Action::AnalyticsNow),
            // The page keys scroll the tab's long list, or the cycles.
            KeyCode::PageUp if tab == Tab::Spaces => self.scroll_folders(-8),
            KeyCode::PageDown if tab == Tab::Spaces => self.scroll_folders(8),
            KeyCode::PageUp if tab == Tab::Usage && !scoped => self.scroll_accounts(-8),
            KeyCode::PageDown if tab == Tab::Usage && !scoped => self.scroll_accounts(8),
            KeyCode::PageUp => self.scroll_cycles(-CYCLES),
            KeyCode::PageDown => self.scroll_cycles(CYCLES),
            // ↑↓ pick the row above on every tab; its lists start again.
            KeyCode::Up | KeyCode::Char('k') => self.pick_analytics(-1),
            KeyCode::Down | KeyCode::Char('j') => self.pick_analytics(1),
            KeyCode::Char('g') => self.pick_analytics(-FAR),
            KeyCode::Char('G') => self.pick_analytics(FAR),
            // One thing at a time goes: the crosshair, then the cycle.
            KeyCode::Esc if tab == Tab::Usage && scoped && self.analytics.cursor.is_some() => {
                self.analytics.cursor = None
            }
            KeyCode::Esc if self.analytics.on_cycle(self.selected_key().as_deref()) => {
                self.analytics.leave_cycle()
            }
            _ => return false,
        }
        true
    }

    /// The keys of the cycle table, while it has the arrows. The
    /// ones that go to another tab or page still do; the rest, which would
    /// move the window or act on the account, wait until the table is left.
    fn cycle_table_key(&mut self, code: KeyCode) -> bool {
        match code {
            KeyCode::Up | KeyCode::Char('k') => self.step_cycles(-1),
            KeyCode::Down | KeyCode::Char('j') => self.step_cycles(1),
            KeyCode::PageUp => self.step_cycles(-CYCLES),
            KeyCode::PageDown => self.step_cycles(CYCLES),
            KeyCode::Home | KeyCode::Char('g') => self.step_cycles(-FAR),
            KeyCode::End | KeyCode::Char('G') => self.step_cycles(FAR),
            KeyCode::Enter | KeyCode::Char(' ') => self.filter_to_cycle(self.analytics.cycles.row),
            KeyCode::Esc | KeyCode::Char('c') => self.analytics.cycles.leave(),
            KeyCode::Tab | KeyCode::BackTab => return false,
            KeyCode::Char('[' | ']' | 't' | 'T' | '?' | 'i' | 'I' | '0'..='9') => return false,
            _ => {}
        }
        true
    }

    /// Give the table the arrows, on the cycle shown now.
    pub(in crate::tui) fn focus_cycles(&mut self) {
        let key = self.selected_key();
        let rows = super::cycle_rows(self);
        if rows.is_empty() {
            return;
        }
        let shown = filter::cycle_index(self.analytics.view_for(key.as_deref()), &rows);
        self.analytics.cycles.focused = true;
        if let Some(row) = shown {
            self.analytics.cycles.row = row;
        }
    }

    fn step_cycles(&mut self, by: i64) {
        let len = super::cycle_rows(self).len();
        self.analytics.cycles.step(by, len);
    }

    fn scroll_cycles(&mut self, by: i64) {
        let len = super::cycle_rows(self).len();
        self.analytics.cycles.scroll(by, len);
    }

    /// Show only the cycle in `row` of the table, on every tab.
    pub(in crate::tui) fn filter_to_cycle(&mut self, row: usize) {
        let rows = super::cycle_rows(self);
        // The table can have shortened since the row was picked.
        let row = row.min(rows.len().saturating_sub(1));
        if let Some(view) = filter::cycle_view(&rows, row) {
            self.analytics.set_view(view);
            self.analytics.cycles.leave();
        }
    }

    /// A click on a row of the table: the second of two quick ones picks it.
    pub(in crate::tui) fn click_cycle(&mut self, row: usize) {
        self.focus = Focus::Main;
        if self.analytics.cycles.click(row, Instant::now()) {
            self.filter_to_cycle(row);
        }
    }

    /// Move the window one step: positive is earlier.
    fn pan_analytics(&mut self, steps: i64) {
        let view = self
            .analytics
            .view_for(self.selected_key().as_deref())
            .clone();
        self.pan_from(&view, steps.saturating_mul(filter::step(&view.filter)));
    }

    /// Put the window `days` before where `view` has it. One that cannot move
    /// leaves everything as it is, a cycle picked for another account with
    /// it.
    fn pan_from(&mut self, view: &View, days: i64) {
        let moved = filter::shift(view, days, &super::context(self, chrono::Utc::now()));
        if moved != *self.analytics.view_for(self.selected_key().as_deref()) {
            self.analytics.pan_to(moved);
        }
    }

    /// Back to the window that ends now, of the same length; from a cycle, to
    /// the one in progress, or with none in progress to the dates chosen
    /// before it.
    pub(in crate::tui) fn analytics_now(&mut self) {
        self.pan_analytics(-FAR);
        let on_cycle = self.analytics.on_cycle(self.selected_key().as_deref());
        if on_cycle && !super::shown(self).is_ok_and(|s| s.live) {
            self.analytics.leave_cycle();
        }
    }

    /// Move the chart's crosshair, or the picked bar: positive is newer.
    fn step_mark(&mut self, dir: i64) {
        match self.analytics.tab {
            Tab::Tokens => self.analytics.move_pick(dir),
            Tab::Usage if self.selected_key().is_some() => self.analytics.move_cursor(dir),
            _ => {}
        }
    }

    /// Move the pick; the lists of the new pick start at the top.
    pub(in crate::tui) fn pick_analytics(&mut self, delta: i64) {
        let before = self.row();
        self.move_row(delta);
        if self.row() != before {
            self.analytics.picked();
        }
    }

    fn scroll_folders(&mut self, delta: i64) {
        let len = super::folders_len(self) as i64;
        let s = &mut self.analytics.scroll;
        *s = (*s as i64 + delta).clamp(0, (len - 1).max(0)) as usize;
    }

    fn scroll_accounts(&mut self, delta: i64) {
        let len = super::listed(self).len() as i64;
        let s = &mut self.analytics.accounts;
        *s = (*s as i64 + delta).clamp(0, (len - 1).max(0)) as usize;
    }

    /// The page's mouse: the pointer reads the chart off, a click pins the
    /// crosshair, a drag and the wheel move the window through time. Says
    /// whether the event was used; a click on anything else is not.
    pub(in crate::tui) fn analytics_mouse(&mut self, ev: &MouseEvent) -> bool {
        if self.page != Page::Analytics || self.modal.is_some() {
            return false;
        }
        let at = self.hits.at(ev.column, ev.row);
        let on_usage =
            matches!(at, Some(Action::AnalyticsChart)) && self.analytics.tab == Tab::Usage;
        // The chart, or a bar standing in it.
        let on_chart = matches!(at, Some(Action::AnalyticsChart | Action::AnalyticsPick(_)));
        if matches!(ev.kind, MouseEventKind::Down(_)) {
            // A grab whose release never came ends here.
            self.analytics.drag = None;
        }
        match ev.kind {
            MouseEventKind::Moved => {
                self.analytics.hover = on_usage.then(|| self.analytics.grid.get().cell(ev.column));
                true
            }
            MouseEventKind::Down(MouseButton::Left) if on_chart => {
                self.focus = Focus::Main;
                self.analytics.cycles.leave();
                // The map of Activity is always twelve months, whatever the
                // filter: it has the wheel and the arrows, and no drag.
                self.analytics.drag = (self.analytics.tab != Tab::Activity).then(|| Drag {
                    from_x: ev.column,
                    view: self
                        .analytics
                        .view_for(self.selected_key().as_deref())
                        .clone(),
                    moved: false,
                });
                if on_usage {
                    self.analytics.cursor = Some(self.analytics.grid.get().cell(ev.column));
                    self.analytics.hover = None;
                }
                // A bar is picked by the click as well.
                on_usage || matches!(at, Some(Action::AnalyticsChart))
            }
            MouseEventKind::Drag(MouseButton::Left) => self.drag_analytics(ev.column),
            MouseEventKind::Up(MouseButton::Left) => self.analytics.drag.take().is_some(),
            MouseEventKind::ScrollUp | MouseEventKind::ScrollLeft if on_chart => {
                self.pan_analytics(1);
                true
            }
            MouseEventKind::ScrollDown | MouseEventKind::ScrollRight if on_chart => {
                self.pan_analytics(-1);
                true
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let by = if ev.kind == MouseEventKind::ScrollDown {
                    1
                } else {
                    -1
                };
                self.wheel_analytics(by, at.as_ref());
                true
            }
            _ => false,
        }
    }

    fn drag_analytics(&mut self, x: u16) -> bool {
        let Some(mut drag) = self.analytics.drag.take() else {
            return false;
        };
        let dx = i64::from(x) - i64::from(drag.from_x);
        if dx != 0 || drag.moved {
            drag.moved = true;
            let days = super::shown(self).map_or(1, |s| if s.cycle { 1 } else { s.days() });
            let w = self.analytics.grid.get().w;
            self.pan_from(&drag.view.clone(), drag_days(dx, w, days));
            // The grab was no click: it leaves no crosshair behind.
            self.analytics.cursor = None;
        }
        self.analytics.drag = Some(drag);
        true
    }

    /// The wheel off the chart: over the selector it moves the pick, and over
    /// a list it scrolls it. It moves nothing on a tab with none.
    fn wheel_analytics(&mut self, by: i64, at: Option<&Action>) {
        match (at, self.analytics.tab) {
            (_, Tab::GlobalResets) => self.move_history(by),
            (Some(Action::Row(_)), _) => self.pick_analytics(by),
            (Some(Action::AnalyticsCycle(_) | Action::AnalyticsCycles), _) => {
                self.scroll_cycles(by);
            }
            (_, Tab::Spaces) => self.scroll_folders(by),
            (_, Tab::Usage) if self.selected_key().is_none() => self.scroll_accounts(by),
            _ => {}
        }
    }

    /// What Esc does on the page before it leaves it, in a word or two.
    pub(in crate::tui) fn analytics_esc(&self) -> Option<&'static str> {
        if self.page != Page::Analytics || self.focus != Focus::Main {
            return None;
        }
        let key = self.selected_key();
        let state = &self.analytics;
        if state.tab == Tab::GlobalResets {
            return None;
        }
        let on_chart = state.tab == Tab::Usage && key.is_some();
        if state.cycles.focused {
            Some("leave table")
        } else if on_chart && state.cursor.is_some() {
            Some("no crosshair")
        } else if state.on_cycle(key.as_deref()) {
            Some("leave cycle")
        } else {
            None
        }
    }

    pub(in crate::tui) fn next_filter(&mut self) {
        let view = self.analytics.next_view(self.selected_key().as_deref());
        self.analytics.set_view(view);
    }

    /// Pick filter `i` of [`Choice::ALL`].
    pub(in crate::tui) fn choose_filter(&mut self, i: usize) {
        let Some(choice) = Choice::ALL.get(i) else {
            return;
        };
        let scope = super::Scope::of(self);
        if *choice == Choice::Cycle && self.analytics.lacks_cycles(scope.key()) {
            let name = scope.acc.map(crate::store::Account::title);
            let whose = name.map(|n| format!(" for {n}")).unwrap_or_default();
            self.say(Tone::Info, format!("No cycles recorded{whose} yet."));
            return;
        }
        self.analytics.set_view(choice.view());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drag_keeps_the_day_under_the_pointer() {
        // A week over 70 cells: ten cells a day.
        assert_eq!(drag_days(0, 70, 7), 0);
        assert_eq!(drag_days(4, 70, 7), 0);
        assert_eq!(drag_days(20, 70, 7), 2);
        assert_eq!(drag_days(-31, 70, 7), -3);
        // One day: a third of the chart turns to the next.
        assert_eq!(drag_days(24, 72, 1), 1);
        assert_eq!(drag_days(72, 72, 1), 3);
        assert_eq!(drag_days(5, 0, 1), 15);
    }
}
