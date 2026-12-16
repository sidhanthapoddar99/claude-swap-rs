//! Accounts: the list on the left, in a box per agent, and everything about
//! the selected one on the right. Adding, signing in, naming and removing all
//! start here.
//!
//! The right side has five parts. First the facts, a line each. Then every
//! limit of the account and its pay-as-you-go credit, then the spare resets
//! it holds, then whether it is enabled and the pages that show it, as the
//! `v` dialog shows them. Last, the details: where the account lives, what
//! each fact means and which key changes it.

use chrono::{DateTime, Utc};
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Borders, Paragraph};
use ratatui::Frame;

use super::boxes::{plan, scroll};
use super::{
    dot_or_star, expiry_color, fit_date, head, launch_hint, limit_lines, name_cell, paint_row,
    plan_text, row_style, status, status_span, LimitCols,
};
use crate::harness::Harness;
use crate::model::{self, Source};
use crate::paths;
use crate::store::{self, Account};
use crate::tui::app::{Action, App, Focus};
use crate::tui::theme::STAR;
use crate::tui::widgets::{
    self, card, card_note, card_with, clip, fit, kv, kv_wrapped, truncate, Hits,
};
use crate::view;

const LABEL_W: usize = 11;

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let list_w = (area.width * 2 / 5).clamp(28, 40);
    let [left, right] =
        Layout::horizontal([Constraint::Length(list_w), Constraint::Min(20)]).areas(area);
    list(f, left, app, hits);
    match app.reg.accounts.get(app.row()) {
        Some(acc) => detail(f, right, app, acc),
        None => {
            let inner = card(f, right, "", &app.theme, None);
            super::no_accounts(f, inner, app);
        }
    }
}

/// What an agent's box says on its border, at the right: where a launch
/// that names no account goes when that is none of the accounts in the box
/// (those wear a star), or that the agent is missing.
fn box_note(app: &App, h: Harness) -> &'static str {
    let installed = app.derived.bins.get(&h).is_some_and(|b| b.is_some());
    match app.hs.get(&h).map(|s| s.start.as_str()) {
        _ if !installed => "not installed",
        Some("auto") => "default: auto",
        Some("root") => "default: root",
        _ => "",
    }
}

/// The accounts in a box per agent, and the add button under them.
fn list(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits) {
    let t = &app.theme;
    let focused = app.focus == Focus::Main;
    if area.height == 0 || area.width < 8 {
        return;
    }
    // The last line is the add button. The boxes scroll in what is above it.
    let add = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    f.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled("  + ", t.s_accent()),
            Span::styled("Add account", t.s_accent()),
            Span::styled("  a", t.s_faint()),
        ])),
        add,
    );
    hits.add(add, Action::AddAccount);

    let accounts = &app.reg.accounts;
    let view_h = (area.height as usize).saturating_sub(1);
    if accounts.is_empty() || view_h < 3 {
        return;
    }
    let agents: Vec<Harness> = accounts.iter().map(|a| a.harness).collect();
    // One line each.
    let lens = vec![1; accounts.len()];
    let plan = plan(&agents, &lens, 0);
    let sel = app.row().min(accounts.len() - 1);
    let top = scroll(&plan, &lens, sel, view_h);
    let end = top + view_h;
    let screen_y = |line: usize| area.y + (line - top) as u16;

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
        let note = box_note(app, g.harness);
        let room = (area.width as usize).saturating_sub(g.harness.name().len() + 10);
        if !note.is_empty() && sides.contains(Borders::TOP) && note.len() <= room {
            card_note(f, rect, Line::from(Span::styled(note, t.s_faint())), t);
        }

        let w = inner.width as usize;
        for i in g.accounts.clone() {
            let y = plan.at[i];
            if y < top || y >= end {
                continue;
            }
            let acc = &accounts[i];
            let rect = Rect::new(inner.x, screen_y(y), inner.width, 1);
            // The selected account keeps its shade while the menu has the
            // keys: the right side is about it either way.
            let (mark, bg) = row_style(app, i == sel);
            if i == sel {
                paint_row(f, rect, bg);
            }
            let state = status(app, acc);
            let state_w = 12.min(w / 3);
            // The default account of the agent has a star before its name.
            let star = if app.is_default(acc) {
                Span::styled(format!("{STAR} "), t.s(color))
            } else {
                Span::raw("  ")
            };
            let mut spans = vec![mark, star];
            spans.extend(name_cell(
                app,
                acc,
                w.saturating_sub(4 + state_w),
                focused && i == sel,
                false,
            ));
            spans.push(Span::raw(" "));
            let s = status_span(t, state);
            spans.push(Span::styled(fit(&s.content, state_w), s.style));
            f.render_widget(Paragraph::new(Line::from(spans)), rect);
            hits.add(rect, Action::Row(i));
        }
    }
}

/// Where the account shows: on/off, and the pages it chose to stay off.
fn shown_fact(app: &App, acc: &Account) -> Vec<Span<'static>> {
    use crate::access::{self, Shown};
    let t = &app.theme;
    if !access::enabled(acc) {
        return vec![
            Span::styled("disabled", t.s(t.warn())),
            Span::styled(" · on this page only · press v", t.s_faint()),
        ];
    }
    let pages = |tabs: Vec<access::Tab>| {
        tabs.iter()
            .map(|t| t.title())
            .collect::<Vec<_>>()
            .join(", ")
    };
    match access::shown(acc) {
        Shown::All => vec![Span::styled("on every page", t.s_text())],
        Shown::None => vec![
            Span::styled("on no page", t.s_text()),
            Span::styled(" but this one · press v", t.s_faint()),
        ],
        Shown::Some => vec![
            Span::styled("not on ", t.s_text()),
            Span::styled(pages(access::hidden_tabs(acc)), t.s_text()),
            Span::styled(" · press v", t.s_faint()),
        ],
    }
}

fn days(n: i64) -> String {
    match n {
        0 => "today".to_string(),
        1 => "in 1 day".to_string(),
        n => format!("in {n} days"),
    }
}

// ------------------------------------------------------------------ the facts

/// Is the login signed in, and until when. One short line.
fn sign_in_fact(app: &App, acc: &Account, now: DateTime<Utc>) -> Vec<Span<'static>> {
    let t = &app.theme;
    let key = acc.key();
    if !app.derived.logged_in.contains(&key) {
        return vec![Span::styled("not signed in", t.s_faint())];
    }
    match app.derived.local.get(&key).and_then(|l| l.login_expires) {
        Some(at) if at <= now => vec![Span::styled(
            format!("expired {}", model::ago(at, now)),
            t.s(t.bad()),
        )],
        Some(at) => {
            let left = at - now;
            let color = if left.num_days() < 3 {
                t.bad()
            } else if left.num_days() < 10 {
                t.warn()
            } else {
                t.text()
            };
            vec![
                Span::styled(
                    format!("good for {}", model::until(at, now)),
                    Style::default().fg(color),
                ),
                Span::styled(format!(" · until {}", model::day(at)), t.s_dim()),
            ]
        }
        None => vec![Span::styled("signed in", t.s_text())],
    }
}

/// The short-lived token under the login: how long it is still good for.
fn token_fact(app: &App, acc: &Account, now: DateTime<Utc>) -> Option<Vec<Span<'static>>> {
    let t = &app.theme;
    let at = app.derived.local.get(&acc.key())?.token_expires?;
    Some(vec![if at > now {
        Span::styled(format!("fresh for {}", model::until(at, now)), t.s_text())
    } else {
        Span::styled(format!("ran out {}", model::ago(at, now)), t.s(t.warn()))
    }])
}

/// The renewal date and how many days it is off.
fn renewal_fact(app: &App, acc: &Account) -> Vec<Span<'static>> {
    let t = &app.theme;
    let b = &acc.meta.billing;
    let today = store::today();
    let Some(date) = b.next(today) else {
        return vec![Span::styled("not set", t.s_faint())];
    };
    let left = (date - today).num_days();
    let day = view::day_of(date);
    match (b.cancelled, left < 0) {
        (true, true) => vec![Span::styled(format!("ended {day}"), t.s(t.bad()))],
        (true, false) => vec![
            Span::styled(format!("ends {day}"), t.s(t.warn())),
            Span::styled(format!(" · {}", days(left)), t.s_dim()),
        ],
        _ => vec![
            Span::styled(day, t.s_text()),
            Span::styled(format!(" · {}", days(left)), t.s_dim()),
        ],
    }
}

/// The facts about an account, one line each.
fn info(
    app: &App,
    acc: &Account,
    now: DateTime<Utc>,
    w: usize,
    spaced: bool,
    shown: bool,
) -> Vec<Line<'static>> {
    let t = &app.theme;
    let key = acc.key();
    let room = w.saturating_sub(LABEL_W);
    let signed_in = app.derived.logged_in.contains(&key);
    let plain = |s: String| vec![Span::styled(truncate(&s, room), t.s_text())];
    let dim = |s: String| vec![Span::styled(truncate(&s, room), t.s_dim())];
    let faint = |s: &str| vec![Span::styled(truncate(s, room), t.s_faint())];
    let mut lines: Vec<Line> = Vec::new();
    let gap = |lines: &mut Vec<Line<'static>>| {
        if spaced {
            lines.push(Line::default());
        }
    };

    // Who it is.
    let id = &acc.meta.identity;
    let mut who = id.email.clone().unwrap_or_default();
    if let Some(org) = id.org.as_ref().filter(|o| !o.is_empty()) {
        if !who.is_empty() {
            who.push_str(" · ");
        }
        who.push_str(org);
    }
    if who.is_empty() {
        who = if signed_in { "signed in" } else { "–" }.to_string();
    }
    lines.push(kv(t, "Login", LABEL_W, plain(who)));
    let plan = plan_text(app, acc);
    lines.push(kv(
        t,
        "Plan",
        LABEL_W,
        if plan.is_empty() {
            faint("unknown")
        } else {
            plain(plan)
        },
    ));
    lines.push(kv(
        t,
        "Aliases",
        LABEL_W,
        if acc.meta.aliases.is_empty() {
            faint("none")
        } else {
            plain(acc.meta.aliases.join(", "))
        },
    ));
    // Said here only when the "Enable and show" card has no room.
    if shown {
        lines.push(kv(t, "Shown", LABEL_W, clip(shown_fact(app, acc), room)));
    }
    gap(&mut lines);

    // What runs out when.
    lines.push(kv(
        t,
        "Renewal",
        LABEL_W,
        clip(renewal_fact(app, acc), room),
    ));
    lines.push(kv(
        t,
        "Sign-in",
        LABEL_W,
        clip(sign_in_fact(app, acc, now), room),
    ));
    if signed_in {
        if let Some(spans) = token_fact(app, acc, now) {
            lines.push(kv(t, "Token", LABEL_W, clip(spans, room)));
        }
    }
    gap(&mut lines);

    // How to start it.
    let launch = if crate::access::may_launch(acc) {
        vec![Span::styled(
            truncate(&launch_hint(app, acc), room),
            t.s(t.accent()),
        )]
    } else {
        faint(&format!("disabled · cswap enable {key}"))
    };
    lines.push(kv(t, "Launch", LABEL_W, launch));
    let used = match acc.meta.last_used {
        Some(at) => model::ago(at, now),
        None => "never".to_string(),
    };
    lines.push(kv(t, "Last used", LABEL_W, dim(used)));
    lines
}

// ------------------------------------------------------------------ the usage

/// Every limit of the account, a line each, the same as on the Usage page.
/// The header comes apart from the lines, as it does for the resets.
fn usage(
    app: &App,
    acc: &Account,
    now: DateTime<Utc>,
    w: usize,
) -> (Option<Line<'static>>, Vec<Line<'static>>) {
    let signed_in = app.derived.logged_in.contains(&acc.key());
    let snapshot = acc.snapshot().filter(|_| signed_in);
    let grouped = snapshot.is_some_and(|s| !s.quota_groups.is_empty());
    let c = LimitCols::new(w, 24, app.settings.clock_24h, grouped);
    let top = snapshot
        .filter(|s| !s.windows.is_empty())
        .map(|_| Line::from(clip(c.header(&app.theme), w)));
    let lines = limit_lines(app, acc, &c, now)
        .into_iter()
        .map(|cells| Line::from(clip(cells, w)))
        .collect();
    (top, lines)
}

// ----------------------------------------------------------------- the resets

/// Every spare reset the account holds, a line each. The header of the
/// table comes apart from it: a card with too little room leaves the header
/// out and keeps the resets.
fn resets(
    app: &App,
    acc: &Account,
    now: DateTime<Utc>,
    w: usize,
) -> (Option<Line<'static>>, Vec<Line<'static>>) {
    let t = &app.theme;
    let mut top = None;
    let mut lines: Vec<Line> = Vec::new();
    let rows = view::grants_of(acc, now);
    if rows.is_empty() {
        lines.push(Line::from(Span::styled(
            truncate("No spare reset held right now.", w),
            t.s_faint(),
        )));
    } else {
        // count, what resets, how long it is still good for, and the date.
        let wide = w >= 40;
        let (count, gap) = if wide { (5, 2) } else { (2, 1) };
        let what = if wide { 10 } else { 8 };
        let left = if wide { 9 } else { 7 };
        let date = w.saturating_sub(count + gap + what + 1 + left + 1);
        let date = if date >= 10 { date } else { 0 };
        let mut header = vec![
            head(
                t,
                &format!("{:>count$}", if wide { "COUNT" } else { "#" }),
                count + gap,
            ),
            head(t, "RESET", what + 1),
            head(t, "EXPIRES", left + 1),
        ];
        if date > 0 {
            header.push(head(t, "DATE", date));
        }
        top = Some(Line::from(header));
        for row in &rows {
            let n = row.count.unwrap_or(1);
            let (when, on) = match row.at {
                Some(_) => (
                    row.countdown(now),
                    fit_date(row.date(now, app.settings.clock_24h), date),
                ),
                None => ("–".to_string(), "does not expire".to_string()),
            };
            let mut spans = vec![
                Span::styled(format!("{n:>count$}{}", " ".repeat(gap)), t.s_text()),
                Span::styled(fit(&row.what, what + 1), t.s(t.info())),
                Span::styled(
                    fit(&when, left + 1),
                    Style::default().fg(expiry_color(t, row.at, now)),
                ),
            ];
            if date > 0 {
                spans.push(Span::styled(fit(&on, date), t.s_dim()));
            }
            lines.push(Line::from(spans));
        }
    }
    (top, lines)
}

// ------------------------------------------------------------- the wordy part

/// What the facts mean and which key changes each. Everything long goes
/// here, so the facts above stay a line each.
fn details(app: &App, acc: &Account, now: DateTime<Utc>, w: usize) -> Vec<Line<'static>> {
    let t = &app.theme;
    let key = acc.key();
    let h = acc.harness;
    let bin = h.spec().bins[0];
    let room = w.saturating_sub(LABEL_W);
    let signed_in = app.derived.logged_in.contains(&key);
    let local = app.derived.local.get(&key);
    let mut lines: Vec<Line> = Vec::new();
    let mut say = |label: &str, spans: Vec<Span<'static>>| {
        lines.extend(kv_wrapped(t, label, LABEL_W, spans, room));
    };
    let dim = |s: String| vec![Span::styled(s, t.s_dim())];

    // Where it stands among the agent's accounts.
    if let Some(pick) = app
        .derived
        .picks
        .get(&h)
        .and_then(|p| p.iter().find(|p| p.key == key))
    {
        let mut spans = Vec::new();
        if app.best(h).is_some_and(|b| b.key == key) {
            spans.push(Span::styled("best pick · ", t.s(t.accent())));
        }
        spans.push(Span::styled(
            pick.reasons.join(" · "),
            if pick.usable {
                t.s_dim()
            } else {
                t.s(t.warn())
            },
        ));
        say("Advice", spans);
    }
    if app.is_default(acc) {
        say(
            "Default",
            vec![
                Span::styled(format!("{STAR} "), t.s(t.harness(h))),
                Span::styled(format!("`cswap {bin}` starts here."), t.s_dim()),
            ],
        );
    }

    // Where it lives.
    say("Folder", dim(paths::tilde(&acc.dir())));
    {
        let s = &acc.meta.sync;
        let mut text = format!("{} linked · {} private", s.linked, s.private);
        if !s.shadowed.is_empty() {
            text.push_str(&format!(" · {} shadowed", s.shadowed.len()));
        }
        if let Some(at) = s.last_synced {
            text.push_str(&format!(" · synced {}", model::ago(at, now)));
        }
        say(
            "Shared",
            vec![Span::styled(
                text,
                if s.shadowed.is_empty() {
                    t.s_dim()
                } else {
                    t.s(t.warn())
                },
            )],
        );
    }

    // The login and the token under it.
    let expired = local
        .and_then(|l| l.login_expires)
        .is_some_and(|at| at <= now);
    say(
        "Sign-in",
        if !signed_in {
            dim(format!(
                "Press l to sign in. {}'s own sign-in runs in this terminal.",
                h.name()
            ))
        } else if expired {
            vec![Span::styled(
                "The login has run out. Press l to sign in again.".to_string(),
                t.s(t.bad()),
            )]
        } else {
            dim(h.spec().login_life.to_string())
        },
    );
    if signed_in
        && local
            .and_then(|l| l.token_expires)
            .is_some_and(|at| at <= now)
    {
        say(
            "Token",
            dim(format!(
                "`{bin}` renews it the next time it runs on this account. cswap never does."
            )),
        );
    }

    // The plan and its renewal.
    let b = &acc.meta.billing;
    say(
        "Renewal",
        match b.next(store::today()) {
            None => dim("No date is set. Press b to add one.".to_string()),
            Some(_) if b.cancelled => dim(
                "Cancelled: the plan ends on that date and does not renew. b changes it."
                    .to_string(),
            ),
            Some(_) => dim(format!(
                "{} · {} · b changes it",
                b.cycle.map(|c| c.label()).unwrap_or("one date"),
                match b.source {
                    Source::Api => "from the vendor",
                    Source::Manual => "set by hand",
                }
            )),
        },
    );
    if plan_text(app, acc).is_empty() {
        say(
            "Plan",
            dim("The vendor does not report it. Press p to name it.".to_string()),
        );
    } else if acc.meta.plan_source == Source::Manual && acc.meta.plan.is_some() {
        say("Plan", dim("Set by hand. p changes it.".to_string()));
    }
    if acc.meta.aliases.is_empty() {
        say("Aliases", dim("None yet. Press E to add some.".to_string()));
    }
    lines
}

// ------------------------------------------------------------------ the cards

/// How tall each card is, top to bottom, in `avail` lines: one for each of
/// `want`, which is what each asks for, borders included, and one more after
/// them that takes what is left. A card that cannot have three lines is left
/// out, and so is every card after it. Whatever is over goes to the last
/// card shown.
fn heights(want: &[u16], avail: u16) -> Vec<u16> {
    let mut out = vec![0u16; want.len() + 1];
    let mut left = avail;
    for (i, need) in want.iter().enumerate() {
        // The first card is always there, however little room it gets.
        if i > 0 && left < 3 {
            break;
        }
        out[i] = (*need).min(left);
        left -= out[i];
    }
    let shown = out.iter().take(want.len()).all(|h| *h > 0);
    if shown && left >= 3 {
        out[want.len()] = left;
    } else if let Some(last) = out.iter_mut().rev().find(|h| **h > 0) {
        *last += left;
    }
    out
}

/// The cards' heights with the "Enable and show" card, when it fits whole
/// before the details, else without it: `[info, usage, resets, access,
/// details]`. A cut table would hide the pages it is about.
fn layout(info: u16, usage: u16, resets: u16, access: Option<u16>, avail: u16) -> [u16; 5] {
    if let Some(access) = access {
        let h = heights(&[info, usage, resets, access], avail);
        if h[3] >= access {
            return [h[0], h[1], h[2], h[3], h[4]];
        }
    }
    let h = heights(&[info, usage, resets], avail);
    [h[0], h[1], h[2], 0, h[3]]
}

fn detail(f: &mut Frame, area: Rect, app: &App, acc: &Account) {
    let t = &app.theme;
    let now = Utc::now();
    if area.width < 8 || area.height < 3 {
        return;
    }
    // Every card has a border and a cell of padding on each side.
    let w = area.width as usize - 4;
    let (usage_head, mut usage_lines) = usage(app, acc, now, w);
    let usage_n = usage_lines.len() + usize::from(usage_head.is_some());
    let (reset_head, mut reset_lines) = resets(app, acc, now, w);
    let reset_n = reset_lines.len() + usize::from(reset_head.is_some());
    let detail_lines = details(app, acc, now, w);
    // Root has no switch and no pages to choose: no card for it.
    let access_lines = (!acc.is_native()).then(|| crate::tui::visibility::table(t, acc, w));
    let access_want = access_lines.as_ref().map(|l| l.len() as u16 + 2);
    // Top to bottom: the facts, the usage, the resets and the switches get
    // what they need, and the wordy part what is left. With the switches'
    // card on screen the facts leave out the line that repeats it.
    let fit = |spaced: bool| {
        let with = info(app, acc, now, w, spaced, false).len() as u16 + 2;
        let h = layout(
            with,
            usage_n as u16 + 2,
            reset_n as u16 + 2,
            access_want,
            area.height,
        );
        if h[3] > 0 {
            return (info(app, acc, now, w, spaced, false), h);
        }
        let lines = info(app, acc, now, w, spaced, true);
        let h = layout(
            lines.len() as u16 + 2,
            usage_n as u16 + 2,
            reset_n as u16 + 2,
            None,
            area.height,
        );
        (lines, h)
    };
    // The facts are set apart in groups when every card still fits whole.
    let (info_lines, [info_h, usage_h, resets_h, access_h, details_h]) = {
        let spaced = fit(true);
        let whole = spaced.1[..4]
            .iter()
            .zip([
                spaced.0.len() + 2,
                usage_n + 2,
                reset_n + 2,
                access_want.unwrap_or(0) as usize,
            ])
            .all(|(h, want)| *h as usize == want)
            && spaced.1[4] as usize >= detail_lines.len() + 2;
        if whole {
            spaced
        } else {
            fit(false)
        }
    };
    // A table's header is the first thing to go when its card is cut.
    if let Some(header) = usage_head.filter(|_| usage_h as usize >= usage_n + 2) {
        usage_lines.insert(0, header);
    }
    if let Some(header) = reset_head.filter(|_| resets_h as usize >= reset_n + 2) {
        reset_lines.insert(0, header);
    }

    // Who it is, on the border of the first card. A default account has a
    // star in place of its dot.
    let mut title = vec![
        dot_or_star(app, acc),
        Span::styled(
            acc.title(),
            Style::default().fg(t.text()).add_modifier(Modifier::BOLD),
        ),
    ];
    let state = status_span(t, status(app, acc));
    let sub = format!("  {} · {}", acc.key(), acc.harness.name());
    let used = widgets::line_width(&Line::from(title.clone())) + widgets::width(&state.content);
    if used + widgets::width(&sub) + 12 <= area.width as usize {
        title.push(Span::styled(sub, t.s_faint()));
    }
    let rect = Rect::new(area.x, area.y, area.width, info_h);
    let inner = card_with(f, rect, Line::from(title), t, t.border(), Borders::ALL);
    card_note(f, rect, Line::from(state), t);
    f.render_widget(Paragraph::new(info_lines), inner);

    let mut y = area.y + info_h;
    if usage_h > 0 {
        let rect = Rect::new(area.x, y, area.width, usage_h);
        let inner = card(f, rect, "Usage", t, None);
        if let Some(at) = acc.snapshot().map(|s| s.fetched_at) {
            card_note(
                f,
                rect,
                Line::from(Span::styled(
                    format!("read {}", model::ago(at, now)),
                    t.s_faint(),
                )),
                t,
            );
        }
        f.render_widget(Paragraph::new(usage_lines), inner);
        y += usage_h;
    }
    if resets_h > 0 {
        let rect = Rect::new(area.x, y, area.width, resets_h);
        let inner = card(f, rect, "Resets", t, None);
        let n: u32 = acc.grants(now).iter().map(|g| g.count).sum();
        if n > 0 {
            card_note(
                f,
                rect,
                Line::from(Span::styled(format!("{n} to spend"), t.s(t.info()))),
                t,
            );
        }
        f.render_widget(Paragraph::new(reset_lines), inner);
        y += resets_h;
    }
    if let Some(lines) = access_lines.filter(|_| access_h > 0) {
        let rect = Rect::new(area.x, y, area.width, access_h);
        let inner = card(f, rect, "Enable and show", t, None);
        card_note(
            f,
            rect,
            Line::from(Span::styled("v changes", t.s_faint())),
            t,
        );
        f.render_widget(Paragraph::new(lines), inner);
        y += access_h;
    }
    if details_h > 0 {
        let rect = Rect::new(area.x, y, area.width, details_h);
        let inner = card(f, rect, "Details", t, None);
        f.render_widget(Paragraph::new(detail_lines), inner);
    }
}

#[cfg(test)]
mod tests {
    use super::heights;

    #[test]
    fn the_cards_share_the_height_top_to_bottom() {
        // Room for all: the last card takes what is left.
        assert_eq!(heights(&[9, 6, 4], 30), [9, 6, 4, 11]);
        // No room for the last: what is over goes to the one before it.
        assert_eq!(heights(&[9, 6, 4], 21), [9, 6, 6, 0]);
        // A card is cut before it is left out, and left out under three lines.
        assert_eq!(heights(&[9, 6, 4], 18), [9, 6, 3, 0]);
        assert_eq!(heights(&[9, 6, 4], 17), [9, 8, 0, 0]);
        // The first card is there on any screen.
        assert_eq!(heights(&[9, 6, 4], 5), [5, 0, 0, 0]);
        for avail in 3..40 {
            assert_eq!(heights(&[9, 6, 4], avail).iter().sum::<u16>(), avail);
        }
    }

    /// The switches' card is drawn whole or not at all.
    #[test]
    fn the_enable_and_show_card_is_whole_or_left_out() {
        use super::layout;
        assert_eq!(layout(9, 6, 4, Some(8), 40), [9, 6, 4, 8, 13]);
        // Room for it, but not for the details after it.
        assert_eq!(layout(9, 6, 4, Some(8), 28), [9, 6, 4, 9, 0]);
        // Not whole: left out, and the cards before it share the room.
        assert_eq!(layout(9, 6, 4, Some(8), 25), [9, 6, 4, 0, 6]);
        assert_eq!(layout(9, 6, 4, None, 40), [9, 6, 4, 0, 21]);
    }
}
