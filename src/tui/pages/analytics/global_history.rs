//! Announcements outlive the accounts and readings in the usage selector.
use crate::{
    global::{difference, zone::Zone, Status},
    harness::Harness,
    text::{fit, replace_controls},
    tui::{
        app::{Action, App, Focus, Modal},
        pages::{agent_dot, empty, head, paint_row, range_note, row_style, scroll_start},
        widgets::{card, Hits},
    },
};
use chrono::{DateTime, Duration, Utc};
use ratatui::{
    crossterm::event::KeyCode,
    layout::Rect,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::cmp::Reverse;

fn ordered(app: &App, now: DateTime<Utc>) -> Vec<&Status> {
    let mut rows: Vec<_> = app.globals.iter().flatten().collect();
    rows.sort_by_key(|r| {
        (
            !r.visible(now),
            Reverse(r.entry.expected),
            Reverse(r.entry.id),
        )
    });
    rows
}

fn agent(row: &Status) -> Harness {
    Harness::from_id(&row.entry.agent).expect("Book validates each agent")
}

impl App {
    pub(super) fn move_history(&mut self, by: i64) {
        let last = self
            .globals
            .as_ref()
            .map_or(0, |r| r.len().saturating_sub(1));
        self.analytics.global_row =
            (self.analytics.global_row.min(last) as i64 + by).clamp(0, last as i64) as usize;
    }

    pub(super) fn global_history_key(&mut self, key: KeyCode) -> bool {
        match key {
            KeyCode::Up | KeyCode::Char('k') => self.move_history(-1),
            KeyCode::Down | KeyCode::Char('j') => self.move_history(1),
            KeyCode::PageUp => self.move_history(-6),
            KeyCode::PageDown => self.move_history(6),
            KeyCode::Home => self.move_history(-i64::from(u32::MAX)),
            KeyCode::End | KeyCode::Char('G') => self.move_history(i64::from(u32::MAX)),
            KeyCode::Enter | KeyCode::Char(' ') => self.global_detail(self.analytics.global_row),
            KeyCode::Char('g') => self.dispatch(Action::GlobalEdit(None)),
            KeyCode::Char('r' | 'R') => crate::tui::global::reload(self),
            _ => return false,
        }
        true
    }

    pub(in crate::tui) fn global_detail(&mut self, index: usize) {
        let now = Utc::now();
        let rows = ordered(self, now);
        let Some(row) = rows.get(index.min(rows.len().saturating_sub(1))) else {
            return;
        };
        let e = &row.entry;
        let zone = Zone::parse(&e.zone).expect("Book validates each zone");
        let mut lines = vec![
            format!("Promised for   {}", Zone::System.show(e.expected)),
            format!(
                "Announced as   {} {}",
                zone.local(e.expected).format("%d/%m/%Y %-I:%M %p"),
                zone.label(e.expected)
            ),
            format!("Added          {}", Zone::System.show(e.added)),
        ];
        if let Some(note) = &e.note {
            lines.push(format!("Note           {}", replace_controls(note)));
        }
        lines.push(String::new());
        lines.push("ACCOUNTS".into());
        let accounts = row.account_lines(now);
        if accounts.is_empty() {
            lines.push("No eligible accounts with readings.".into());
        }
        lines.extend(accounts);
        let title = format!("Global reset #{} · {}", e.id, agent(row).name());
        self.analytics.global_row = index.min(rows.len() - 1);
        self.focus = Focus::Main;
        self.modal = Some(Modal::Doc {
            title,
            note: "~ estimated from readings".into(),
            text: lines.join("\n"),
            plain: true,
            offset: 0,
        });
    }
}

fn summary(rows: &[&Status], now: DateTime<Utc>) -> (String, String) {
    let mut came = 0;
    let mut missed = 0;
    let mut unseen = 0;
    let mut waiting = 0;
    let mut partial = 0;
    let mut total = Duration::zero();
    let mut approximate = false;
    for r in rows {
        if let Some(a) = r.latest() {
            if r.complete() {
                came += 1;
                total += a.at - r.entry.expected;
                approximate |= !a.exact;
            } else {
                partial += 1;
            }
        } else if r.state(now) == "not_seen" {
            unseen += 1;
        } else if r.expired(now) {
            missed += 1;
        } else {
            waiting += 1;
        }
    }
    let mut counts = format!("{} promised · {came} came", rows.len());
    if partial > 0 {
        counts.push_str(&format!(" · {partial} partial"));
    }
    if missed > 0 {
        counts.push_str(&format!(" · {missed} never came"));
    }
    if waiting > 0 {
        counts.push_str(&format!(" · {waiting} waiting"));
    }
    if unseen > 0 {
        counts.push_str(&format!(" · {unseen} not seen"));
    }
    let timing = if came == 0 {
        String::new()
    } else {
        let label = if came == 1 { "Arrival" } else { "Average" };
        let mark = if approximate { "~" } else { "" };
        format!("{label} {mark}{}", difference(total / came))
    };
    (counts, timing)
}

const HALF: i64 = 12;
fn track(delta: Option<Duration>, scale: i64) -> String {
    let offset = delta.map(|d| {
        let secs = d.num_seconds();
        let shift = (secs.abs() * HALF + scale / 2) / scale;
        secs.signum() * shift.max(1)
    });
    (-HALF..=HALF)
        .map(|x| {
            if Some(x) == offset {
                '◆'
            } else if x == 0 {
                '│'
            } else {
                '─'
            }
        })
        .collect()
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    if let Err(why) = &app.globals {
        empty(f, area, app, "Cannot read global resets", &[why]);
        return;
    }
    let now = Utc::now();
    let rows = ordered(app, now);
    if rows.is_empty() {
        empty(
            f,
            area,
            app,
            "No global resets yet",
            &["Press g to add a global reset."],
        );
        return;
    }
    let wide = area.width >= 101;
    let chart = area.width >= 132;
    let (counts, timing) = summary(&rows, now);
    let mut top = Vec::new();
    let mut line = String::new();
    for count in counts.split(" · ") {
        if !line.is_empty() && line.chars().count() + 3 + count.len() >= area.width as usize {
            top.push(Line::styled(std::mem::take(&mut line), t.s_bold()));
        }
        line.push_str(if line.is_empty() { " " } else { " · " });
        line.push_str(count);
    }
    top.push(Line::styled(line, t.s_bold()));
    if !timing.is_empty() {
        if top.last().unwrap().width() + timing.len() + 4 <= area.width as usize {
            top.last_mut()
                .unwrap()
                .spans
                .push(Span::styled(format!("   {timing}"), t.s_accent()));
        } else {
            top.push(Line::styled(format!(" {timing}"), t.s_accent()));
        }
    }
    let n = top.len() as u16;
    f.render_widget(Paragraph::new(top), area);
    let outer = Rect::new(area.x, area.y + n, area.width, area.height - n);
    let local = Zone::System.label(now);
    let inner = card(f, outer, &format!("Global resets · {local}"), t, None);
    let width = inner.width as usize;
    let height = if wide { 1 } else { 2 };
    let room = inner.height.saturating_sub(1) as usize / height;
    if room == 0 {
        return;
    }
    let selected = app.analytics.global_row.min(rows.len() - 1);
    let first = scroll_start(selected, rows.len(), room);
    if rows.len() > room {
        range_note(f, outer, app, first + 1, first + room, rows.len());
    }
    let scale = rows
        .iter()
        .filter_map(|r| {
            r.latest()
                .map(|a| (a.at - r.entry.expected).num_seconds().abs())
        })
        .max()
        .unwrap_or(0)
        .max(3600);
    let time_w = if wide { 24 } else { 17 };
    let mut labels = vec![
        head(t, "   AGENT", 17),
        head(t, "PROMISED FOR", time_w),
        head(t, "CAME", time_w),
    ];
    if wide {
        labels.push(head(t, "DIFFERENCE", 19));
        if chart {
            labels.push(head(t, "EARLY    PROMISED    LATE", 28));
        }
        labels.push(head(t, "NOTE", 5));
    }
    f.render_widget(
        Paragraph::new(Line::from(labels)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );
    let date = |at| {
        if wide {
            Zone::System.show(at)
        } else {
            Zone::System.local(at).format("%d/%m/%y %H:%M").to_string()
        }
    };
    for (i, row) in rows.iter().enumerate().skip(first).take(room) {
        let rect = Rect::new(
            inner.x,
            inner.y + 1 + ((i - first) * height) as u16,
            inner.width,
            height as u16,
        );
        let chosen = app.focus == Focus::Main && selected == i;
        let (mark, bg) = row_style(app, chosen);
        if chosen {
            paint_row(f, rect, bg);
        }
        let e = &row.entry;
        let h = agent(row);
        let mut line = vec![
            mark,
            agent_dot(app, h),
            Span::styled(fit(h.name(), 14), t.s_text()),
            Span::styled(fit(&date(e.expected), time_w), t.s_text()),
        ];
        let (when, diff, delta, color) = if let Some(a) = row.latest() {
            let d = a.at - e.expected;
            let when = format!("{}{}", a.mark(), date(a.at));
            let diff = a.difference(e.expected);
            (
                when,
                diff,
                Some(d),
                if d > Duration::zero() {
                    t.warn()
                } else {
                    t.ok()
                },
            )
        } else {
            let (state, color) = match row.state(now) {
                "missed" => ("never came", t.faint()),
                "not_seen" => ("not seen", t.faint()),
                "overdue" => ("overdue", t.warn()),
                _ => ("waiting", t.info()),
            };
            (state.into(), String::new(), None, color)
        };
        line.push(Span::styled(fit(&when, time_w), t.s(color)));
        let mut note = replace_controls(e.note.as_deref().unwrap_or(""));
        if row.state(now) == "partial" {
            let came = e.arrivals.len();
            let total = came + row.outstanding().len();
            let sep = if note.is_empty() { "" } else { " · " };
            note = format!("{came}/{total} came{sep}{note}").into();
        }
        let mut lines = vec![];
        if !wide {
            lines.push(Line::from(std::mem::take(&mut line)));
            line.push(Span::raw("   "));
        }
        if wide || !diff.is_empty() {
            line.push(Span::styled(fit(&diff, 19), t.s(color)));
        }
        if chart {
            line.push(Span::styled(
                track(delta, scale),
                t.s(if delta.is_some() { color } else { t.faint() }),
            ));
            line.push(Span::raw("   "));
        }
        let used: usize = line.iter().map(Span::width).sum();
        line.push(Span::styled(
            fit(&note, width.saturating_sub(used)),
            t.s_dim(),
        ));
        lines.push(Line::from(line));
        f.render_widget(Paragraph::new(lines), rect);
        hits.add(rect, Action::GlobalDetail(i));
    }
}

#[cfg(test)]
mod tests {
    use super::super::{
        time_tests::{click, mouse, target},
        Tab,
    };
    use super::*;
    use crate::tui::{
        app::Page,
        tests::{app, key, screen},
    };
    use ratatui::crossterm::event::MouseEventKind;

    #[test]
    fn history_works_without_accounts_and_has_its_own_selection() {
        let _sb = crate::testutil::Sandbox::new();
        let (mut app, _) = app();
        app.dispatch(Action::Go(Page::Analytics));
        screen(&mut app, 80, 22);
        let hit = target(
            &app,
            |a| matches!(a, Action::AnalyticsTab(i) if *i==Tab::GlobalResets.index()),
        );
        click(&mut app, hit);
        assert_eq!(app.analytics.tab, Tab::GlobalResets);
        assert!(screen(&mut app, 80, 22).contains("Press g"));
        key(&mut app, KeyCode::Char('g'));
        assert!(matches!(app.modal, Some(Modal::Global(_))));
        key(&mut app, KeyCode::Esc);
        for days in [-8, -2, 2] {
            let date = (Utc::now() + Duration::days(days))
                .format(crate::global::zone::FORMAT)
                .to_string();
            crate::global::Book::save(
                None,
                Harness::Codex,
                &date,
                "UTC",
                Some(format!("day {days}")),
                crate::global::Audience::All,
            )
            .unwrap();
        }
        key(&mut app, KeyCode::Char('r'));
        let text = screen(&mut app, 80, 22);
        assert!(text.find("day 2").unwrap() < text.find("day -2").unwrap());
        assert!(
            !text.contains("24hr")
                && !text.contains("filter")
                && !text.contains("EARLY    PROMISED")
        );
        mouse(&mut app, MouseEventKind::ScrollDown, (40, 12));
        assert_eq!(app.analytics.global_row, 1);
        key(&mut app, KeyCode::End);
        key(&mut app, KeyCode::Enter);
        let detail = screen(&mut app, 80, 22);
        assert!(
            detail.contains("day -8") && detail.contains("Added"),
            "{detail}"
        );
        key(&mut app, KeyCode::Esc);
        screen(&mut app, 200, 40);
        let first = target(&app, |a| matches!(a, Action::GlobalDetail(0)));
        click(&mut app, first);
        assert!(matches!(app.modal, Some(Modal::Doc { .. })));
        key(&mut app, KeyCode::Esc);
        key(&mut app, KeyCode::Tab);
        assert_eq!(app.analytics.tab, Tab::Summary);
        key(&mut app, KeyCode::Char('H'));
        assert_eq!(app.analytics.tab, Tab::GlobalResets);
    }

    #[test]
    fn summary_counts_every_promise_and_averages_only_completed_signed_deltas() {
        use crate::global::{Arrival, Audience, Book, Member, Target};
        let (_sb, app) = super::super::tests::demo(false);
        let now = Utc::now();
        let expected = now - Duration::hours(3);
        let entry = Book::save(
            None,
            Harness::Claude,
            &expected.format(crate::global::zone::FORMAT).to_string(),
            "UTC",
            None,
            Audience::All,
        )
        .unwrap();
        let waiting = Status::new(entry);
        let member = Member {
            target: Target::of(app.reg.get("claude-1").unwrap()),
            name: "amber".into(),
        };
        let make = |minutes, exact| {
            let mut r = waiting.clone();
            let at = r.entry.expected + Duration::minutes(minutes);
            r.entry.arrivals.push(Arrival {
                member: member.clone(),
                at,
                after: at - Duration::minutes(10),
                by: at,
                exact,
            });
            r
        };
        let first = make(-90, true);
        assert_eq!(
            summary(&[&first], now),
            ("1 promised · 1 came".into(), "Arrival 1h 30m early".into())
        );
        let late = make(30, false);
        let mut partial = make(100, true);
        partial.waiting.push(member);
        let mut missed = waiting.clone();
        missed.entry.expected -= Duration::days(2);
        let (counts, timing) = summary(&[&first, &late, &partial, &missed, &waiting], now);
        assert_eq!(timing, "Average ~30m early");
        for word in [
            "5 promised",
            "2 came",
            "1 partial",
            "1 never came",
            "1 waiting",
        ] {
            assert!(counts.contains(word), "{counts}");
        }
    }

    #[test]
    fn tracks_share_a_scale_centered_on_the_promise() {
        let mark = |mins| {
            track(Some(Duration::minutes(mins)), 7200)
                .chars()
                .position(|c| c == '◆')
                .unwrap()
        };
        assert_eq!([mark(-60), mark(0), mark(60)], [6, 12, 18]);
        assert!(!track(None, 7200).contains('◆'));
    }
}
