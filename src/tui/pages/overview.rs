//! Overview: four numbers, what to use next for each agent, and every account
//! on one line. Only cswap's accounts: each agent's own login is on Root.

use chrono::{DateTime, Utc};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::{
    dot, head, launch_hint, main_window, name_cell, no_data, paint_row, plan_text, row_style,
    scroll_start, status, status_span, window_cells, window_w,
};
use crate::harness::Harness;
use crate::health::{self, Level};
use crate::model;
use crate::store::Account;
use crate::suggest::Pick;
use crate::tui::app::{Action, App, Focus, Page};
use crate::tui::theme::{ARROW, DOT};
use crate::tui::widgets::{self, card, fit, fit_right, width, Hits};

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let now = Utc::now();
    if app.reg.accounts.is_empty() {
        super::no_accounts(f, area, app);
        return;
    }
    if app.on(Page::Overview).accounts.is_empty() {
        super::all_left_out(f, area, app);
        return;
    }
    // One "use next" line per agent that has somewhere to launch.
    let agents: Vec<Harness> = Harness::ALL
        .into_iter()
        .filter(|h| app.on(Page::Overview).of(*h).next().is_some())
        .filter(|h| app.derived.bins.get(h).is_some_and(|b| b.is_some()))
        .collect();
    let next_h = if agents.is_empty() {
        0
    } else {
        agents.len() as u16 + 2
    };
    let [tiles_area, next_area, table_area] = Layout::vertical([
        Constraint::Length(4),
        Constraint::Length(next_h),
        Constraint::Min(4),
    ])
    .areas(area);

    tiles(f, tiles_area, app, hits, now);
    if !agents.is_empty() {
        use_next(f, next_area, app, hits, &agents);
    }
    table(f, table_area, app, hits, now);
}

/// One number with a caption. `short` is used when the long form does not
/// fit, so a narrow terminal shows `6 / 7` instead of a cut-off sentence.
fn tile(
    f: &mut Frame,
    area: Rect,
    app: &App,
    title: &str,
    value: Span<'static>,
    caption: String,
    short: (&str, &str),
) {
    let t = &app.theme;
    let inner = card(f, area, title, t, None);
    let w = inner.width as usize;
    let fits = width(&value.content) <= w;
    let (text, caption) = if fits {
        (value.content.to_string(), caption)
    } else {
        (short.0.to_string(), short.1.to_string())
    };
    let value = Span::styled(widgets::truncate(&text, w), value.style);
    f.render_widget(
        Paragraph::new(vec![
            Line::from(value),
            Line::from(Span::styled(widgets::truncate(&caption, w), t.s_faint())),
        ]),
        inner,
    );
}

fn tiles(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, now: DateTime<Utc>) {
    let t = &app.theme;
    let [a, b, c, d] = Layout::horizontal([Constraint::Ratio(1, 4); 4]).areas(area);
    let big = |color: Color| Style::default().fg(color).add_modifier(Modifier::BOLD);

    // Accounts: the ones this page shows.
    let reg = app.on(Page::Overview);
    let total = reg.accounts.len();
    let signed = reg
        .accounts
        .iter()
        .filter(|x| app.derived.logged_in.contains(&x.key()))
        .count();
    let agents = Harness::ALL
        .into_iter()
        .filter(|h| reg.of(*h).any(|x| app.derived.logged_in.contains(&x.key())))
        .count();
    tile(
        f,
        a,
        app,
        "Accounts",
        Span::styled(format!("{signed} signed in"), big(t.text())),
        format!(
            "of {total} · {agents} agent{}",
            if agents == 1 { "" } else { "s" }
        ),
        (&format!("{signed} / {total}"), "signed in"),
    );
    hits.add(a, Action::Go(Page::Accounts));

    // The next weekly reset.
    let soonest = reg
        .accounts
        .iter()
        .filter(|x| app.derived.logged_in.contains(&x.key()))
        .filter_map(|x| {
            let w = main_window(x.snapshot()?)?;
            Some((
                app.window_end(x, w, now).filter(|end| end.at > now)?,
                x,
                w.used_now(now),
            ))
        })
        .min_by_key(|(end, _, _)| end.at);
    let (value, caption, short) = match soonest {
        Some((end, acc, used)) => (
            Span::styled(format!("in {}", end.countdown(now)), big(t.text())),
            format!("{} · {:.0}% used", acc.title(), used),
            (end.countdown(now), acc.title()),
        ),
        None => (
            Span::styled("unknown", big(t.dim())),
            "no usage fetched yet".to_string(),
            ("–".to_string(), "no data".to_string()),
        ),
    };
    tile(
        f,
        b,
        app,
        "Next reset",
        value,
        caption,
        (&short.0, &short.1),
    );
    hits.add(b, Action::Go(Page::Resets));

    // Spare resets held, and the first one to expire.
    let spare = crate::view::grants(reg, now);
    let held = crate::view::grant_count(reg, now);
    let first = spare.iter().find(|e| e.at.is_some());
    let (value, caption) = match (held, first) {
        (0, _) => (
            Span::styled("none", big(t.dim())),
            "no account holds one".to_string(),
        ),
        (n, Some(e)) => (
            Span::styled(format!("{n} held"), big(t.info())),
            format!(
                "{} · {} left",
                reg.get(&e.key).map(Account::title).unwrap_or_default(),
                e.at.map(|at| model::until(at, now)).unwrap_or_default()
            ),
        ),
        (n, None) => (
            Span::styled(format!("{n} held"), big(t.info())),
            "none of them expires".to_string(),
        ),
    };
    tile(
        f,
        c,
        app,
        if c.width >= 18 {
            "Spare resets"
        } else {
            "Spare"
        },
        value,
        caption,
        (&held.to_string(), "spare"),
    );
    hits.add(c, Action::Go(Page::Resets));

    // What needs a look.
    let n = health::attention(&app.derived.checks);
    let first = app
        .derived
        .checks
        .iter()
        .filter(|c| c.level >= Level::Warn)
        .max_by_key(|c| c.level);
    let (value, caption) = match first {
        Some(c) => (
            Span::styled(
                format!("{n} to look at"),
                big(if c.level == Level::Bad {
                    t.bad()
                } else {
                    t.warn()
                }),
            ),
            c.title.clone(),
        ),
        None => (
            Span::styled("all clear", big(t.ok())),
            "every check passes".to_string(),
        ),
    };
    let short = if n == 0 {
        ("clear", "all checks")
    } else {
        (&*n.to_string(), "to look at")
    };
    tile(f, d, app, "Attention", value, caption, (short.0, short.1));
    hits.add(d, Action::Go(Page::Health));
}

/// An agent's picks that Overview shows, best first: an account hidden
/// here is never offered here.
pub(crate) fn picks_here(app: &App, h: Harness) -> impl Iterator<Item = (&Pick, &Account)> {
    let here = app.on(Page::Overview);
    app.derived
        .picks
        .get(&h)
        .into_iter()
        .flatten()
        .filter_map(move |p| here.get(&p.key).map(|a| (p, a)))
}

/// The pick Use next offers for `h`.
pub(crate) fn next_here(app: &App, h: Harness) -> Option<(&Pick, &Account)> {
    picks_here(app, h).find(|(p, _)| p.usable)
}

fn use_next(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, agents: &[Harness]) {
    let t = &app.theme;
    let inner = card(f, area, "Use next", t, None);
    let w = inner.width as usize;
    let agent_w = 13;
    // As wide as the longest name on offer, so the reason starts close by.
    let name_w = agents
        .iter()
        .filter_map(|h| next_here(app, *h))
        .map(|(_, a)| width(&a.title()))
        .max()
        .unwrap_or(0)
        .clamp(4, 22);
    for (i, h) in agents.iter().enumerate() {
        let rect = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        if rect.y >= inner.y + inner.height {
            break;
        }
        let mut spans = vec![
            Span::styled(format!(" {DOT} "), Style::default().fg(t.harness(*h))),
            Span::styled(fit(h.name(), agent_w), t.s_dim()),
        ];
        match next_here(app, *h) {
            Some((pick, acc)) => {
                let cmd = launch_hint(app, acc);
                // On a narrow terminal the reason matters more than the
                // command, which the Accounts page also shows.
                let cmd_w = if w < 72 { 0 } else { width(&cmd).min(w / 3) };
                let room = w.saturating_sub(3 + agent_w + 2 + name_w + 2 + cmd_w + 1);
                // An arrow, not a star: the star marks an agent's default.
                spans.push(Span::styled(format!("{ARROW} "), t.s(t.accent())));
                spans.push(Span::styled(fit(&acc.title(), name_w), t.s_bold()));
                spans.push(Span::raw("  "));
                spans.push(Span::styled(fit(&pick.headline, room), t.s_dim()));
                spans.push(Span::raw(" "));
                spans.push(Span::styled(fit_right(&cmd, cmd_w), t.s(t.accent())));
                hits.add(rect, Action::AccountMenu(acc.key()));
            }
            None => {
                let why = picks_here(app, *h)
                    .next()
                    .map(|(p, _)| p.headline.clone())
                    .unwrap_or_else(|| "no account".to_string());
                let room = w.saturating_sub(3 + agent_w);
                spans.push(Span::styled(
                    fit(&format!("nothing usable right now · {why}"), room),
                    t.s(t.warn()),
                ));
            }
        }
        f.render_widget(Paragraph::new(Line::from(spans)), rect);
    }
}

/// Column widths of the accounts table for an inner width of `w`.
struct Cols {
    name: usize,
    plan: usize,
    /// Says which account is its agent's default. Zero leaves it out.
    default: usize,
    bar: usize,
    status: usize,
}

fn cols(w: usize) -> Cols {
    let name = (w / 4).clamp(12, 26);
    let plan = if w >= 72 { 12 } else { 0 };
    let status = if w >= 60 { 12 } else { 0 };
    // As wide as its title, and room after it before the bar.
    let default = if w >= 84 { 9 } else { 0 };
    let gaps = |n: usize| if n > 0 { n + 1 } else { 0 };
    // marker, dot, name, the bar's own cells and the spaces between.
    let fixed = 3 + name + 1 + gaps(plan) + gaps(default) + window_w(0) + gaps(status);
    Cols {
        name,
        plan,
        default,
        bar: w.saturating_sub(fixed).clamp(6, 40),
        status,
    }
}

fn account_row(
    app: &App,
    acc: &Account,
    c: &Cols,
    selected: bool,
    now: DateTime<Utc>,
) -> Line<'static> {
    let t = &app.theme;
    let (mark, _) = row_style(app, selected);
    let mut spans = vec![mark, dot(app, acc)];
    spans.extend(name_cell(app, acc, c.name, selected, true));
    spans.push(Span::raw(" "));
    if c.plan > 0 {
        spans.push(Span::styled(fit(&plan_text(app, acc), c.plan), t.s_dim()));
        spans.push(Span::raw(" "));
    }
    if c.default > 0 {
        // A star in its own column, under the middle of the title; the dot
        // in front of the name stays a dot.
        let star = if app.is_default(acc) {
            format!("   {}", crate::tui::theme::STAR)
        } else {
            String::new()
        };
        spans.push(Span::styled(
            fit(&star, c.default),
            t.s(t.harness(acc.harness)),
        ));
        spans.push(Span::raw(" "));
    }
    let signed_in = app.derived.logged_in.contains(&acc.key());
    match acc.snapshot().and_then(main_window).filter(|_| signed_in) {
        Some(w) => spans.extend(window_cells(app, acc, w, c.bar, now)),
        None => {
            let (text, color) = no_data(app, acc);
            spans.push(Span::styled(
                fit(&text, window_w(c.bar)),
                Style::default().fg(color),
            ));
        }
    }
    if c.status > 0 {
        spans.push(Span::raw(" "));
        spans.push(status_span(t, status(app, acc)));
    }
    Line::from(spans)
}

fn table(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, now: DateTime<Utc>) {
    let t = &app.theme;
    let focused = app.focus == Focus::Main;
    let inner = card(f, area, "Accounts", t, focused.then(|| t.accent()));
    if inner.height < 2 {
        return;
    }
    let accounts = &app.on(Page::Overview).accounts;
    let c = cols(inner.width as usize);
    let mut header = vec![Span::raw("   "), head(t, "ACCOUNT", c.name + 1)];
    if c.plan > 0 {
        header.push(head(t, "PLAN", c.plan + 1));
    }
    if c.default > 0 {
        header.push(head(t, "DEFAULT", c.default + 1));
    }
    header.push(head(t, "USED", c.bar + 1 + 4 + 2));
    header.push(head(t, "RESETS IN", super::IN_W));
    if c.status > 0 {
        header.push(Span::raw(" "));
        header.push(head(t, "STATE", c.status));
    }
    f.render_widget(
        Paragraph::new(Line::from(header)),
        Rect::new(inner.x, inner.y, inner.width, 1),
    );

    let list_h = inner.height as usize - 1;
    let sel = app.row();
    let start = scroll_start(sel, accounts.len(), list_h);
    for (i, acc) in accounts.iter().enumerate().skip(start).take(list_h) {
        let rect = Rect::new(inner.x, inner.y + 1 + (i - start) as u16, inner.width, 1);
        let selected = focused && i == sel;
        if selected {
            paint_row(f, rect, Style::default().bg(t.raised()));
        }
        f.render_widget(
            Paragraph::new(account_row(app, acc, &c, selected, now)),
            rect,
        );
        hits.add(rect, Action::Row(i));
    }
}
