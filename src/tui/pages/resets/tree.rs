//! One selectable line per announcement and visible account. The Add
//! button stays in view while a long tree scrolls above it.
use super::*;
use crate::{global::Status, store::Account};

enum Item<'a> {
    Header(&'a Status),
    Branch(&'a Status, &'a Account, bool),
}
impl Item<'_> {
    fn id(&self) -> u64 {
        match self {
            Self::Header(row) | Self::Branch(row, ..) => row.entry.id,
        }
    }
}

fn items(app: &App, now: DateTime<Utc>) -> Vec<Item<'_>> {
    let mut lines = Vec::new();
    for row in app.globals.iter().flatten().filter(|r| r.visible(now)) {
        lines.push(Item::Header(row));
        let mut accounts = row
            .accounts(&app.all)
            .filter(|a| a.is_native() || app.on(Page::Resets).get(&a.key()).is_some())
            .peekable();
        while let Some(acc) = accounts.next() {
            lines.push(Item::Branch(row, acc, accounts.peek().is_none()));
        }
    }
    lines
}

pub(super) fn len(app: &App) -> usize {
    items(app, Utc::now()).len() + 1
}

pub(super) fn selected(app: &App) -> Option<Action> {
    let entries = items(app, Utc::now());
    (app.row() <= entries.len()).then(|| Action::GlobalEdit(entries.get(app.row()).map(Item::id)))
}

fn branch(
    app: &App,
    acc: &Account,
    last: bool,
    w: usize,
    now: DateTime<Utc>,
) -> Vec<Span<'static>> {
    let t = &app.theme;
    let mut spans = vec![
        Span::styled(if last { "  └─ " } else { "  ├─ " }, t.s_dim()),
        dot(app, acc),
    ];
    let name = (w / 4).clamp(10, 23);
    spans.extend(super::super::name_cell(app, acc, name, false, true));
    spans.push(Span::raw("  "));
    let Some(window) = acc.snapshot().and_then(main_window).filter(|w| {
        !w.rolled_over(now)
            && acc.meta.refresh.error.is_none()
            && app.derived.logged_in.contains(&acc.key())
    }) else {
        spans.push(Span::styled("no current reading", t.s_dim()));
        return spans;
    };
    let used = window.used_now(now);
    let bar = w.saturating_sub(name + 35).clamp(5, 20);
    spans.extend(widgets::bar(
        t,
        used,
        bar,
        super::super::even_pace(app, acc, window, now),
    ));
    spans.push(Span::raw(" "));
    spans.push(widgets::pct_span(t, used));
    let remaining = w.saturating_sub(name + bar + 16);
    let when = window.resets_at.map_or_else(
        || "unknown".into(),
        |at| super::super::fit_date(crate::model::landing(at, app.settings.clock_24h), remaining),
    );
    let label = if remaining >= 30 { "vendor " } else { "" };
    spans.push(Span::styled(format!("  {label}{when}"), t.s_dim()));
    spans
}

pub(super) fn draw(
    f: &mut Frame,
    mut area: Rect,
    app: &App,
    hits: &mut Hits,
    now: DateTime<Utc>,
) -> (Rect, usize) {
    let t = &app.theme;
    let lines = items(app, now);
    let add = lines.len();
    let reserve = if app.on(Page::Resets).accounts.is_empty() {
        4
    } else {
        9
    };
    let room = area.height.saturating_sub(reserve + 3).max(2) as usize;
    let n = room.min(add.max(2));
    let rect = Rect {
        height: n as u16 + 3,
        ..area
    };
    let inner = card(f, rect, "Global resets · approximate", t, None);
    let start = scroll_start(app.row().min(add.saturating_sub(1)), add, n);
    if n < add {
        super::super::range_note(f, rect, app, start + 1, start + n, add);
    }
    let width = inner.width.saturating_sub(1) as usize;
    let row = |i: usize| Rect {
        y: inner.y + i as u16,
        height: 1,
        ..inner
    };
    let selected = |i| app.focus == Focus::Main && app.row() == i;
    if let Err(text) = &app.globals {
        f.render_widget(
            Paragraph::new(Span::styled(format!(" {text}"), t.s(t.bad()))),
            row(0),
        );
    }
    for (i, item) in lines.iter().enumerate().skip(start).take(n) {
        let r = row(i - start);
        let (mark, bg) = row_style(app, selected(i));
        if selected(i) {
            paint_row(f, r, bg);
        }
        let mut spans = vec![mark];
        match item {
            Item::Header(status) => {
                let agent = crate::harness::Harness::from_id(&status.entry.agent)
                    .expect("Book validates each agent");
                let id = format!("#{} ", status.entry.id);
                let room = width.saturating_sub(id.len() + 2);
                spans.push(Span::styled(id, t.s_accent()));
                spans.push(super::super::agent_dot(app, agent));
                let text = format!("{} {}", agent.name(), status.details(now, width < 76));
                spans.push(Span::styled(fit(&text, room), t.s_accent()));
            }
            Item::Branch(status, acc, last) => {
                let label = if status.entry.unseen.iter().any(|m| m.target.matches(acc)) {
                    "unseen"
                } else if status.entry.arrivals.is_empty()
                    && status.entry.unseen.is_empty()
                    && status.no_data.is_empty()
                {
                    ""
                } else if status.entry.arrival(acc).is_some() {
                    "arrived"
                } else if status.waiting.iter().any(|m| m.target.matches(acc)) {
                    "waiting"
                } else {
                    "no data"
                };
                if !label.is_empty() {
                    spans.push(Span::styled(
                        format!("{label:7} "),
                        if label == "arrived" {
                            t.s(t.ok())
                        } else {
                            t.s_dim()
                        },
                    ));
                }
                let room = if label.is_empty() {
                    width
                } else {
                    width.saturating_sub(8)
                };
                spans.extend(branch(app, acc, *last, room, now));
            }
        }
        f.render_widget(Paragraph::new(Line::from(spans)), r);
        hits.add(r, Action::GlobalEdit(Some(item.id())));
    }
    let (mark, bg) = row_style(app, selected(add));
    let button = row(n);
    if selected(add) {
        paint_row(f, button, bg);
    }
    f.render_widget(
        Paragraph::new(Line::from(vec![
            mark,
            Span::styled("+ Add a global reset", t.s_accent()),
        ])),
        button,
    );
    hits.add(button, Action::GlobalEdit(None));
    area.y += rect.height;
    area.height = area.height.saturating_sub(rect.height);
    (area, add + 1)
}
