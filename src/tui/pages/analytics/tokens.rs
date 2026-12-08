//! Tokens: this computer's tokens a day as stacked bars, split by model,
//! account, agent or herdr space. The arrows pick a bar; the panel beside
//! the chart (under it on a narrow screen) lists that day's groups with their
//! tokens and value. Over 90 days a bar is a week.

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Data, Group, GroupBy, Range, Sum, Usage};
use super::{fmt, Scope};
use crate::tui::app::{Action, App};
use crate::tui::pages::head;
use crate::tui::widgets::{self, card, fit, fit_right, Hits};

/// How many groups get a colour of their own; the rest are "other".
const TOP: usize = 5;
/// The panel's width beside the chart, and the narrowest the page can be
/// for it to sit there.
const PANEL_W: u16 = 28;
const SIDE_MIN: u16 = 88;
/// The y axis: a number and a space.
const AXIS: u16 = 5;

/// The groups with a colour of their own, in order, and the colour of each.
struct Series {
    by: GroupBy,
    keys: Vec<String>,
    colors: Vec<Color>,
}

impl Series {
    fn new(app: &App, by: GroupBy, top: &[Group]) -> Series {
        let t = &app.theme;
        let keys: Vec<String> = top.iter().take(TOP).map(|(k, _)| k.clone()).collect();
        let colors = keys
            .iter()
            .enumerate()
            .map(|(i, k)| match (by, fmt::harness(k)) {
                // An agent keeps its own colour everywhere.
                (GroupBy::Agent, Some(h)) => t.harness(h),
                _ => t.series(i),
            })
            .collect();
        Series { by, keys, colors }
    }

    /// The colour of a group, or the faint one for "other".
    fn color(&self, app: &App, key: &str) -> Color {
        self.keys
            .iter()
            .position(|k| k == key)
            .map_or(app.theme.faint(), |i| self.colors[i])
    }

    /// A slot's tokens split into the coloured groups, "other" last.
    fn split(&self, groups: &[Group]) -> Vec<u64> {
        let mut out = vec![0; self.keys.len() + 1];
        for (k, s) in groups {
            match self.keys.iter().position(|x| x == k) {
                Some(i) => out[i] += s.tokens,
                None => out[self.keys.len()] += s.tokens,
            }
        }
        out
    }
}

/// A round number at or above `v`, for the top of the axis.
fn nice(v: u64) -> u64 {
    if v == 0 {
        return 1;
    }
    let mag = 10f64.powi((v as f64).log10().floor() as i32);
    for step in [1.0, 1.5, 2.0, 2.5, 3.0, 4.0, 5.0, 6.0, 8.0, 10.0] {
        let top = step * mag;
        if top >= v as f64 {
            return top as u64;
        }
    }
    (10.0 * mag) as u64
}

/// Width of a bar and of the gap after it, for `n` bars in `w` cells.
fn bar_widths(n: usize, w: u16) -> (u16, u16) {
    // The last bar needs no gap after it.
    let slot = ((w as usize + 1) / n.max(1)).max(1) as u16;
    match slot {
        0..=1 => (1, 0),
        2 => (1, 1),
        3..=5 => (slot - 1, 1),
        _ => ((slot - 2).min(8), slot - (slot - 2).min(8)),
    }
}

pub fn draw(f: &mut Frame, area: Rect, app: &App, hits: &mut Hits, scope: &Scope) {
    let state = &app.analytics;
    // The choices first: they work before anything is loaded.
    let ranges: Vec<&str> = Range::ALL.iter().map(|r| r.word()).collect();
    let used = super::choices(
        f,
        (area.x + 1, area.y),
        app,
        hits,
        "r",
        &ranges,
        Range::ALL
            .iter()
            .position(|r| *r == state.range)
            .unwrap_or(0),
        Action::AnalyticsRange,
    );
    // One account's tokens are not split by account or agent.
    let offered = super::groupings(scope.is_account());
    let group = state.group_for(scope.is_account());
    let words: Vec<&str> = offered.iter().map(|g| g.word()).collect();
    super::choices(
        f,
        (area.x + 1 + used + 4, area.y),
        app,
        hits,
        "g",
        &words,
        offered.iter().position(|g| *g == group).unwrap_or(0),
        |i| {
            let all = GroupBy::ALL.iter().position(|g| *g == offered[i]);
            Action::AnalyticsGroup(all.unwrap_or(0))
        },
    );
    let body = Rect::new(
        area.x,
        area.y + 2,
        area.width,
        area.height.saturating_sub(2),
    );
    let Some(usage) = super::usage_or_say(f, body, app, scope) else {
        return;
    };
    let Some(d) = &state.data else { return };
    draw_loaded(f, body, app, hits, d, usage, scope);
}

/// The chart and its panel, for the usage `scope` keeps.
#[allow(clippy::too_many_arguments)]
fn draw_loaded(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    d: &Data,
    usage: &Usage,
    scope: &Scope,
) {
    let t = &app.theme;
    let state = &app.analytics;
    let (range, by) = (state.range, state.group_for(scope.is_account()));
    let (from, to) = range.bounds(d.today);
    let in_range = |e: &crate::usage::ledger::Entry| scope.keeps(e) && data::days(e, from, to);
    let total = data::sum(&usage.entries, in_range);
    let top = data::groups(&usage.entries, by, in_range);
    let series = Series::new(app, by, &top);
    // A short screen keeps the chart and drops the extras around it.
    let roomy = area.height >= 18;

    // The totals over the chart.
    let money = fmt::value_span(
        t,
        &total,
        Style::default().fg(t.accent()).add_modifier(Modifier::BOLD),
        12,
    );
    let mut lines = vec![Line::from(vec![
        Span::raw(" "),
        Span::styled(format!("{} tokens", fmt::tokens(total.tokens)), t.s_bold()),
        Span::styled("  ·  ", t.s_faint()),
        money,
        Span::styled(format!("   {}", fmt::days(from, to)), t.s_dim()),
    ])];
    if roomy {
        let x = total.detail;
        let write = x.cache_write_5m
            + x.cache_write_1h
            + x.cache_write_30m
            + x.cache_write_12h
            + x.cache_write_unspecified;
        let mut detail = format!(
            " {} input · {} output · {} cache read · {} cache write",
            fmt::tokens(x.input),
            fmt::tokens(x.output),
            fmt::tokens(x.cache_read),
            fmt::tokens(write)
        );
        match usage.skipped {
            0 => {}
            1 => detail.push_str(" · 1 log line unread"),
            n => detail.push_str(&format!(" · {n} log lines unread")),
        }
        lines.push(Line::from(Span::styled(
            widgets::truncate(&detail, area.width as usize),
            t.s_dim(),
        )));
    }
    if let Some(line) = fmt::unpriced_line(t, &total, (area.width as usize).saturating_sub(1)) {
        let mut spans = vec![Span::raw(" ")];
        spans.extend(line.spans);
        lines.push(Line::from(spans));
    }
    let head_h = lines.len() as u16 + u16::from(roomy);
    f.render_widget(
        Paragraph::new(lines),
        Rect::new(area.x, area.y, area.width, head_h),
    );
    let mut rest = Rect::new(
        area.x,
        area.y + head_h,
        area.width,
        area.height.saturating_sub(head_h),
    );

    // Every bar's groups, oldest first.
    let n = range.slots();
    let slots: Vec<Vec<Group>> = (0..n)
        .map(|i| {
            let (a, b) = range.slot(d.today, i);
            data::groups(&usage.entries, by, |e| {
                scope.keeps(e) && data::days(e, a, b)
            })
        })
        .collect();
    let picked = n - 1 - state.pick.min(n - 1);
    let days = range.slot(d.today, picked);

    // The picked bar's groups: beside the chart, or in a strip under it.
    if rest.width >= SIDE_MIN {
        let panel = Rect::new(rest.x + rest.width - PANEL_W, rest.y, PANEL_W, rest.height);
        rest.width -= PANEL_W + 1;
        side_panel(f, panel, app, &series, &slots[picked], days);
        chart(f, rest, app, hits, &series, &slots, picked, d, true);
    } else {
        let per_line = (rest.width as usize / STRIP_ITEM).max(1);
        // The chart keeps the rows it needs; the strip gets what is left.
        let chart_min = 6 + u16::from(roomy);
        let most = rest.height.saturating_sub(chart_min + 2).min(3);
        let lines = (slots[picked].len().div_ceil(per_line).max(1) as u16).min(most);
        let strip_h = 1 + lines;
        rest.height = rest.height.saturating_sub(strip_h + 1);
        let strip = Rect::new(rest.x, rest.y + rest.height + 1, rest.width, strip_h);
        chart(f, rest, app, hits, &series, &slots, picked, d, roomy);
        under_panel(f, strip, app, &series, &slots[picked], days);
    }
}

#[allow(clippy::too_many_arguments)]
fn chart(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    series: &Series,
    slots: &[Vec<Group>],
    picked: usize,
    d: &Data,
    legend: bool,
) {
    let t = &app.theme;
    let state = &app.analytics;
    // Rows: room for a label, the bars, the floor, the dates, the legend.
    let fixed = 3 + u16::from(legend);
    if area.height < fixed + 3 || area.width < AXIS + 10 {
        return;
    }
    let bars_h = area.height - fixed;
    let n = slots.len();
    let plot_w = area.width - AXIS;
    let (bw, gap) = bar_widths(n, plot_w);
    let used_w = n as u16 * (bw + gap) - gap;
    let x0 = area.x + AXIS + plot_w.saturating_sub(used_w) / 2;
    let totals: Vec<u64> = slots
        .iter()
        .map(|g| g.iter().fold(0u64, |a, (_, s)| a.saturating_add(s.tokens)))
        .collect();
    let top = nice(totals.iter().copied().max().unwrap_or(0));
    let floor = area.y + 1 + bars_h;

    // The axis: the top, the middle and zero.
    let axis = |v: u64| Span::styled(fit_right(&fmt::tokens(v), AXIS as usize - 1), t.s_faint());
    for (y, v) in [
        (area.y + 1, top),
        (area.y + 1 + bars_h / 2, top / 2),
        (floor, 0),
    ] {
        f.render_widget(Paragraph::new(axis(v)), Rect::new(area.x, y, AXIS - 1, 1));
    }
    let buf = f.buffer_mut();
    buf.set_string(
        area.x + AXIS,
        floor,
        "─".repeat(plot_w as usize),
        t.s_faint(),
    );

    // Wide bars carry their totals; narrow ones only the picked bar's, in
    // the free row at the top.
    let every = bw >= 4;
    for (i, groups) in slots.iter().enumerate() {
        let x = x0 + i as u16 * (bw + gap);
        let parts = series.split(groups);
        let total = totals[i];
        let h8 = ((total as f64 / top as f64) * bars_h as f64 * 8.0).round() as u64;
        // Where each group ends, in eighths of a cell from the floor.
        let ends = segment_ends(&parts, h8, total);
        let color_at = |e: u64| {
            let j = ends
                .iter()
                .position(|end| *end > e)
                .unwrap_or(parts.len() - 1);
            if j < series.keys.len() {
                series.colors[j]
            } else {
                t.faint()
            }
        };
        for r in 0..bars_h as u64 {
            let lo = r * 8;
            if h8 <= lo {
                break;
            }
            let (glyph, color) = if h8 >= lo + 8 {
                ("█", color_at(lo + 4))
            } else {
                let k = (h8 - lo) as usize;
                (["", "▁", "▂", "▃", "▄", "▅", "▆", "▇"][k], color_at(h8 - 1))
            };
            for dx in 0..bw {
                if let Some(cell) = buf.cell_mut((x + dx, floor - 1 - r as u16)) {
                    cell.set_symbol(glyph).set_fg(color);
                }
            }
        }
        // The smallest day still shows on the floor.
        if total > 0 && h8 == 0 {
            for dx in 0..bw {
                if let Some(cell) = buf.cell_mut((x + dx, floor - 1)) {
                    cell.set_symbol("▁").set_fg(color_at(0));
                }
            }
        }
        // Wide bars carry their totals; the picked day's total is in the
        // card beside the chart, so a narrow bar gets only the ▲.
        let is_pick = i == picked;
        if every && total > 0 {
            let label = fmt::tokens(total);
            let lw = widgets::width(&label) as u16;
            let ly = label_row(floor, h8, bars_h);
            let lx = (x + bw / 2 + 1)
                .saturating_sub(lw.div_ceil(2))
                .clamp(area.x + AXIS, (area.x + area.width).saturating_sub(lw));
            let style = if is_pick {
                t.s_accent().add_modifier(Modifier::BOLD)
            } else {
                t.s_dim()
            };
            buf.set_string(lx, ly, &label, style);
        }
        if is_pick {
            buf.set_string(x + bw / 2, floor, "▲", t.s_accent());
        }
        hits.add(
            Rect::new(x, area.y, bw + gap, bars_h + 3),
            Action::AnalyticsPick(n - 1 - i),
        );
    }

    // The dates under the floor: the picked one first, then as many others
    // as fit without touching, newest first so today keeps its label.
    let label = |i: usize| {
        let (a, _) = state.range.slot(d.today, i);
        if state.range == Range::Week {
            a.format("%a %-d").to_string()
        } else {
            fmt::day(a)
        }
    };
    let mut taken: Vec<(u16, u16)> = Vec::new();
    let mut place = |i: usize| -> Option<(u16, String)> {
        let text = label(i);
        let w = widgets::width(&text) as u16;
        let mid = x0 + i as u16 * (bw + gap) + bw / 2;
        let lx = (mid + 1)
            .saturating_sub(w.div_ceil(2))
            .clamp(area.x + AXIS, (area.x + area.width).saturating_sub(w));
        let span = (lx.saturating_sub(1), lx + w + 1);
        if taken.iter().any(|(a, b)| span.0 < *b && *a < span.1) {
            return None;
        }
        taken.push(span);
        Some((lx, text))
    };
    let mut labels = Vec::new();
    if let Some(l) = place(picked) {
        labels.push((l, true));
    }
    for i in (0..n).rev().filter(|i| *i != picked) {
        if let Some(l) = place(i) {
            labels.push((l, false));
        }
    }
    let buf = f.buffer_mut();
    for ((lx, text), lit) in labels {
        let style = if lit {
            t.s_accent().add_modifier(Modifier::BOLD)
        } else {
            t.s_faint()
        };
        buf.set_string(lx, floor + 1, text, style);
    }

    if legend {
        legend_line(
            f,
            Rect::new(area.x, floor + 2, area.width, 1),
            app,
            series,
            slots,
        );
    }
}

/// Each colour's share of the whole range, under the chart.
fn legend_line(f: &mut Frame, area: Rect, app: &App, series: &Series, slots: &[Vec<Group>]) {
    let t = &app.theme;
    let all: u64 = slots.iter().flatten().map(|(_, s)| s.tokens).sum();
    let share = |key: &str| -> u64 {
        slots
            .iter()
            .flatten()
            .filter(|(g, _)| g == key)
            .map(|(_, s)| s.tokens)
            .sum()
    };
    let mut items: Vec<(Option<&str>, u64)> = series
        .keys
        .iter()
        .map(|k| (Some(k.as_str()), share(k)))
        .collect();
    let other = all.saturating_sub(items.iter().map(|(_, v)| v).sum());
    if other > 0 {
        items.push((None, other));
    }
    let mut spans = vec![Span::raw(" ".repeat(AXIS as usize))];
    let mut used = AXIS as usize;
    for (key, v) in items {
        let (name, color) = match key {
            Some(k) => (fmt::label(app, series.by, k), series.color(app, k)),
            None => ("other".to_string(), t.faint()),
        };
        let pct = v as f64 / all.max(1) as f64 * 100.0;
        let name = widgets::truncate(&name, 20);
        let piece = vec![
            fmt::dot(color),
            Span::styled(name, t.s_text()),
            Span::styled(format!(" {pct:.0}%   "), t.s_dim()),
        ];
        let w = widgets::line_width(&Line::from(piece.clone()));
        if used + w > area.width as usize + 3 {
            break;
        }
        used += w;
        spans.extend(piece);
    }
    f.render_widget(Paragraph::new(Line::from(spans)), area);
}

/// The picked bar's title: a weekday, or the run of days.
fn pick_title((from, to): (chrono::NaiveDate, chrono::NaiveDate)) -> String {
    if from == to {
        fmt::weekday(from)
    } else {
        fmt::days(from, to)
    }
}

/// The picked bar's tokens and value, in bold.
fn pick_sum(app: &App, groups: &[Group]) -> (Sum, Vec<Span<'static>>) {
    let t = &app.theme;
    let mut sum = Sum::default();
    for (_, s) in groups {
        sum.merge(s);
    }
    let spans = vec![
        Span::styled(format!("{} tokens", fmt::tokens(sum.tokens)), t.s_bold()),
        Span::styled("  ·  ", t.s_faint()),
        fmt::value_span(t, &sum, t.s_accent().add_modifier(Modifier::BOLD), 12),
    ];
    (sum, spans)
}

/// The picked bar's groups in a card beside the chart: the name on its own
/// line when the names are long, then the tokens and the value.
fn side_panel(
    f: &mut Frame,
    area: Rect,
    app: &App,
    series: &Series,
    groups: &[Group],
    days: (chrono::NaiveDate, chrono::NaiveDate),
) {
    let t = &app.theme;
    if area.height < 3 {
        return;
    }
    let mut sum = Sum::default();
    for (_, s) in groups {
        sum.merge(s);
    }
    // The day's total is in the title: the date, then its tokens when
    // they fit.
    let date = pick_title(days);
    let n = fmt::tokens(sum.tokens);
    let title = [format!("{date} · {n} tokens"), format!("{date} · {n}")]
        .into_iter()
        .find(|t| sum.tokens > 0 && widgets::width(t) + 5 <= area.width as usize)
        .unwrap_or_else(|| date.clone());
    let inner = card(f, area, &title, t, Some(t.accent()));
    if sum.tokens == 0 {
        // The date is in the title already.
        let text = widgets::truncate("Nothing used then.", inner.width as usize);
        f.render_widget(Paragraph::new(Span::styled(text, t.s_dim())), inner);
        return;
    }
    let money = fmt::value_span(t, &sum, t.s_accent().add_modifier(Modifier::BOLD), 12);
    let w = inner.width as usize;
    let note = [" at API list prices", " at list prices", ""]
        .into_iter()
        .find(|n| widgets::width(&money.content) + widgets::width(n) <= w)
        .unwrap_or("");
    let mut lines = vec![
        Line::from(vec![money, Span::styled(note, t.s_dim())]),
        Line::default(),
    ];
    // The token column as wide as its widest number, so names get the rest.
    let tok = groups
        .iter()
        .map(|(_, s)| widgets::width(&fmt::tokens(s.tokens)))
        .max()
        .unwrap_or(4)
        .max(4);
    let usd = 7;
    // One line a group: the name cut to fit. A very narrow card gives the
    // name its own line.
    let one_line = w >= 24;
    let w = w.max(tok + 1 + usd + 4);
    let group = series.by;
    let names: Vec<String> = groups
        .iter()
        .map(|(k, _)| fmt::label(app, group, k))
        .collect();
    let one_line_w = w.saturating_sub(2 + 1 + tok + 1 + usd);
    let names = if one_line {
        drop_shared_start(names, one_line_w)
    } else {
        names
    };
    let numbers = |s: &Sum| {
        vec![
            Span::raw(" "),
            fmt::tokens_cell(t, s.tokens, tok),
            Span::raw(" "),
            fmt::money(t, s, usd),
        ]
    };
    lines.push(Line::from(vec![
        // TOKENS ends where the numbers end, reaching into the name column.
        head(t, &group.word().to_uppercase(), w - 6 - 1 - usd),
        head(t, "TOKENS", 7),
        head(t, &fit_right("VALUE", usd), usd),
    ]));
    let per = if one_line { 1 } else { 2 };
    let unpriced = fmt::unpriced_line(t, &sum, w);
    let room =
        (inner.height as usize).saturating_sub(lines.len() + usize::from(unpriced.is_some()));
    let fits = room / per;
    let shown = if groups.len() > fits {
        fits.saturating_sub(1)
    } else {
        groups.len()
    };
    for ((k, s), name) in groups.iter().zip(&names).take(shown) {
        let dot = fmt::dot(series.color(app, k));
        if one_line {
            let mut spans = vec![dot, Span::styled(fit(name, one_line_w), t.s_text())];
            spans.extend(numbers(s));
            lines.push(Line::from(spans));
        } else {
            lines.push(Line::from(vec![
                dot,
                Span::styled(widgets::truncate(name, w - 2), t.s_text()),
            ]));
            let mut spans = vec![Span::raw(" ".repeat(w - 1 - tok - 1 - usd))];
            spans.extend(numbers(s));
            lines.push(Line::from(spans));
        }
    }
    if shown < groups.len() {
        lines.push(Line::from(Span::styled(
            format!("  and {} more", groups.len() - shown),
            t.s_faint(),
        )));
    }
    if let Some(line) = unpriced {
        lines.push(line);
    }
    f.render_widget(Paragraph::new(lines), inner);
}

/// Names cut to `w` cells all read alike when they share a long start,
/// like `claude-opus-4-5` and `claude-sonnet-4-5`. When some name is too
/// long, drop the start they all share, up to a `-`, so the part that
/// tells them apart stays.
fn drop_shared_start(names: Vec<String>, w: usize) -> Vec<String> {
    if names.len() < 2 || names.iter().all(|n| widgets::width(n) <= w) {
        return names;
    }
    let first = &names[0];
    let mut cut = 0;
    for (i, c) in first.char_indices() {
        if names.iter().any(|n| n.get(..=i) != first.get(..=i)) {
            break;
        }
        if c == '-' {
            cut = i + 1;
        }
    }
    if cut == 0 || names.iter().any(|n| n.len() == cut) {
        return names;
    }
    names.into_iter().map(|n| n[cut..].to_string()).collect()
}

/// Where each stacked part of a bar ends, in eighths of a cell from the
/// floor, for a bar `h8` eighths tall. Wide enough for any token count.
fn segment_ends(parts: &[u64], h8: u64, total: u64) -> Vec<u64> {
    let mut acc = 0u128;
    parts
        .iter()
        .map(|p| {
            acc += u128::from(*p);
            (acc * u128::from(h8))
                .checked_div(u128::from(total))
                .map_or(0, |v| v.min(u128::from(h8)) as u64)
        })
        .collect()
}

/// The row of a bar's total: just above its top, which for a day too small
/// to reach an eighth is the `▁` drawn on the floor.
fn label_row(floor: u16, h8: u64, bars_h: u16) -> u16 {
    let painted = h8.div_ceil(8).max(1) as u16;
    floor - 1 - painted.min(bars_h)
}

/// The width of one group in the strip under a narrow chart.
const STRIP_ITEM: usize = 36;

/// The picked bar's groups in a strip under the chart, two or more to a
/// line, for a screen too narrow for the side panel.
fn under_panel(
    f: &mut Frame,
    area: Rect,
    app: &App,
    series: &Series,
    groups: &[Group],
    days: (chrono::NaiveDate, chrono::NaiveDate),
) {
    let t = &app.theme;
    if area.height == 0 {
        return;
    }
    let (sum, head_spans) = pick_sum(app, groups);
    let mut head = vec![
        Span::styled(" ▲ ", t.s_accent()),
        Span::styled(
            format!("{}   ", pick_title(days)),
            t.s_accent().add_modifier(Modifier::BOLD),
        ),
    ];
    if sum.tokens == 0 {
        head.push(Span::styled("nothing used", t.s_dim()));
    } else {
        head.extend(head_spans);
    }
    let w = area.width as usize;
    let per_line = (w / STRIP_ITEM).max(1);
    let item_w = w / per_line;
    let lines_room = (area.height as usize).saturating_sub(1);
    // "and N more" goes in the header line, so every row holds groups.
    let shown = groups.len().min(lines_room * per_line);
    if shown < groups.len() {
        head.push(Span::styled(
            format!("   and {} more", groups.len() - shown),
            t.s_faint(),
        ));
    }
    let mut lines = vec![Line::from(widgets::clip(head, w))];
    let (tok, usd) = (6, 8);
    let name_w = item_w.saturating_sub(3 + tok + 1 + usd + 2);
    for chunk in groups[..shown].chunks(per_line) {
        let mut spans = Vec::new();
        for (k, s) in chunk {
            spans.push(Span::raw(" "));
            spans.push(fmt::dot(series.color(app, k)));
            spans.push(Span::styled(
                fit(&fmt::label(app, series.by, k), name_w),
                t.s_text(),
            ));
            spans.push(fmt::tokens_cell(t, s.tokens, tok));
            spans.push(Span::raw(" "));
            spans.push(fmt::money(t, s, usd));
            spans.push(Span::raw("  "));
        }
        lines.push(Line::from(spans));
    }
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_counts_stack_without_overflow() {
        let big = 1_000_000_000_000_000_000u64;
        assert_eq!(segment_ends(&[big, big], 160, 2 * big), vec![80, 160]);
        assert_eq!(segment_ends(&[5], 10, 0), vec![0]);
    }

    #[test]
    fn a_tiny_day_keeps_its_floor_mark_under_its_label() {
        // Floor at row 20: a bar too small to paint shows ▁ on row 19, so
        // its total goes on row 18.
        assert_eq!(label_row(20, 0, 10), 18);
        assert_eq!(label_row(20, 16, 10), 17);
        assert_eq!(label_row(20, 400, 10), 9);
    }

    #[test]
    fn shared_starts_give_way_to_what_differs() {
        let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let out = drop_shared_start(names(&["claude-opus-4-5", "claude-sonnet-4-5"]), 8);
        assert_eq!(out, names(&["opus-4-5", "sonnet-4-5"]));
        // Nothing shared, or everything fits: left alone.
        let mixed = names(&["claude-opus-4-5", "gpt-5.1-codex"]);
        assert_eq!(drop_shared_start(mixed.clone(), 8), mixed);
        let short = names(&["claude-a", "claude-b"]);
        assert_eq!(drop_shared_start(short.clone(), 8), short);
    }

    #[test]
    fn the_axis_tops_out_at_a_round_number() {
        assert_eq!(nice(0), 1);
        assert_eq!(nice(7), 8);
        assert_eq!(nice(1_234_000), 1_500_000);
        assert_eq!(nice(1_300_000_000), 1_500_000_000);
        assert_eq!(nice(900), 1000);
    }

    #[test]
    fn bars_always_fit_their_chart() {
        for n in [7usize, 13, 30] {
            for w in 30..120u16 {
                let (bw, gap) = bar_widths(n, w);
                assert!(bw >= 1);
                if n as u16 <= w {
                    assert!(n as u16 * (bw + gap) - gap <= w, "{n} {w}: {bw}+{gap}");
                }
                if 2 * n as u16 - 1 <= w {
                    assert_eq!(gap.min(1), 1, "{n} {w}: room for a gap");
                }
            }
        }
    }
}
