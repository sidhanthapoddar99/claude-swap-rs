//! Tokens: this computer's tokens as stacked bars, a day or a week each,
//! split by model, account, agent, herdr space or kind of token. The panel
//! beside the chart (under it on a narrow screen) lists the picked bar's
//! groups with their tokens and value, and a card under that splits the whole
//! span by kind. A long span has wider bars, so they stay readable.

use std::collections::BTreeMap;

use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::data::{self, Group, GroupBy, Sum, Usage};
use super::filter::{self, Slots};
use super::{fmt, kinds, Grid, Scope};
use crate::tui::app::{Action, App};
use crate::tui::pages::head;
use crate::tui::widgets::{self, card, fit, fit_right, Hits};
use crate::usage::tokens::TokenKind;

/// How many groups get a colour of their own; the rest are "other".
const TOP: usize = 5;
/// The panel's width beside the chart, from the least it needs to the most
/// its names may take, and the narrowest the page can be for it to sit there.
const PANEL_W: (u16, u16) = (28, 42);
const SIDE_MIN: u16 = 88;
/// The least height the panel keeps when the card of the kinds is under it.
/// By kind it has one row more: hiding two of four says too little.
const PANEL_MIN: u16 = 6;
/// The least the chart and its strip keep when the card is under both.
const CHART_MIN: u16 = 16;
/// What the chart keeps of the width before the card has longer bars.
const CHART_W: u16 = 48;
/// What the panel has beside a name: borders, the dot, the numbers.
const PANEL_REST: u16 = 4 + 2 + 1 + 6 + 1 + 7;
/// The most rows the legend takes.
const LEGEND_MAX: u16 = 3;
/// The y axis: a number and a space.
const AXIS: u16 = 5;

/// The groups with a colour of their own, in order, and the colour of each.
struct Series {
    by: GroupBy,
    keys: Vec<String>,
    colors: Vec<Color>,
    /// Every group's name, by its key, no two models alike.
    names: BTreeMap<String, String>,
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
                // A kind of token has the one it has in its card.
                (GroupBy::Kind, _) => kind_color(app, k),
                _ => t.series(i),
            })
            .collect();
        let all: Vec<&str> = top.iter().map(|(k, _)| k.as_str()).collect();
        let names = all
            .iter()
            .map(|k| k.to_string())
            .zip(fmt::labels(app, by, &all))
            .collect();
        Series {
            by,
            keys,
            colors,
            names,
        }
    }

    fn name<'a>(&'a self, key: &'a str) -> &'a str {
        self.names.get(key).map_or(key, String::as_str)
    }

    /// The groups as they are stacked, from the floor up, then the ones that
    /// share the colour of "other", the largest first.
    fn stacked<'a>(&self, groups: &'a [Group]) -> Vec<&'a Group> {
        let mut out: Vec<&Group> = groups.iter().collect();
        let place = |k: &str| self.keys.iter().position(|x| x == k);
        out.sort_by_key(|(k, _)| place(k).unwrap_or(usize::MAX));
        out
    }

    /// How wide the panel beside the chart is: enough for the longest name.
    fn panel_w(&self) -> u16 {
        let longest = self.names.values().map(|n| widgets::width(n)).max();
        (longest.unwrap_or(0) as u16)
            .saturating_add(PANEL_REST)
            .clamp(PANEL_W.0, PANEL_W.1)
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

/// The colour of the kind of token a group is.
fn kind_color(app: &App, key: &str) -> Color {
    let kind = TokenKind::ALL.into_iter().find(|k| k.name() == key);
    kind.map_or(app.theme.faint(), |k| fmt::kind_color(&app.theme, k))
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

pub fn draw(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    span: &filter::Span,
) {
    let state = &app.analytics;
    // One account's tokens are not split by account or agent.
    let offered = super::groupings(scope.is_account());
    let group = state.group_for(scope.is_account());
    let words: Vec<&str> = offered.iter().map(|g| g.word()).collect();
    super::choices(
        f,
        (area.x + 1, area.y),
        app,
        hits,
        "g",
        &words,
        offered.iter().position(|g| *g == group),
        |i| {
            let all = GroupBy::ALL.iter().position(|g| *g == offered[i]);
            Action::AnalyticsGroup(all.unwrap_or(0))
        },
    );
    let gap = 1 + u16::from(area.height >= 18);
    let body = Rect::new(
        area.x,
        area.y + gap,
        area.width,
        area.height.saturating_sub(gap),
    );
    let Some(usage) = super::usage_or_say(f, body, app, scope) else {
        return;
    };
    draw_loaded(f, body, app, hits, usage, scope, span);
}

/// What the bars come to a day or a week, what a bar is when it is more than
/// a day, and how short the oldest one is, marked `*` under the chart. Each
/// in its forms, the longest first, the least needed last.
fn rates(
    app: &App,
    scope: &Scope,
    span: &filter::Span,
    total: &Sum,
    cut: &Slots,
) -> Vec<Vec<String>> {
    let average = super::average_words(app, scope, span, total, |s| fmt::tokens(s.tokens));
    let mut out = Vec::new();
    if let Some(n) = cut.partial() {
        let s = if n == 1 { "" } else { "s" };
        let bar = if cut.each == 7 { "week" } else { "bar" };
        out.push(vec![
            format!("* partial {bar} · {n} day{s}"),
            format!("* {n} day{s}"),
        ]);
    }
    if !average.is_empty() {
        // The number says by itself that it is one, where room is short.
        let brief = average.trim_start_matches("avg ").to_string();
        out.push(vec![average, brief]);
    }
    if cut.each > 1 {
        out.push(vec![format!("a bar is {} days", cut.each)]);
    }
    out
}

/// How many tokens of each kind, where there is no room for their card, and
/// what could not be read.
fn detail(usage: &Usage, total: &Sum, has_card: bool) -> Option<String> {
    let mut parts = Vec::new();
    if !has_card {
        let x = total.detail;
        for (n, what) in [
            (x.input, "input"),
            (x.output, "output"),
            (x.cache_read, "cache read"),
            (x.cache_write(), "cache write"),
        ] {
            parts.push(format!("{} {what}", fmt::tokens(n)));
        }
    }
    match usage.skipped {
        0 => {}
        1 => parts.push("1 log line unread".to_string()),
        n => parts.push(format!("{n} log lines unread")),
    }
    (!parts.is_empty()).then(|| format!(" {}", parts.join(" · ")))
}

/// Where the card of the kinds goes, when there is room for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CardAt {
    /// In the column beside the chart, under the picked bar's panel.
    Side,
    /// Under the chart and the strip.
    Under,
}

/// `rows` are those left for the chart and all that goes with it.
/// `want` is how tall the card wants to be; with its place comes how tall it
/// gets.
fn card_at(by: GroupBy, width: u16, rows: u16, want: u16) -> Option<(CardAt, u16)> {
    let (at, keep) = if width >= SIDE_MIN {
        (CardAt::Side, PANEL_MIN + u16::from(by == GroupBy::Kind))
    } else {
        (CardAt::Under, CHART_MIN + 1)
    };
    let h = rows.saturating_sub(keep).min(want);
    (h >= kinds::MIN_H).then_some((at, h))
}

/// How wide the column beside the chart is with the card in it: the bars of
/// the card take what the chart can spare.
fn side_w(panel_w: u16, width: u16) -> u16 {
    let spare = width.saturating_sub(CHART_W + 1);
    spare.clamp(kinds::MIN_W, kinds::MIN_W + 8).max(panel_w)
}

/// The chart and its panel, for the usage `scope` keeps.
fn draw_loaded(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    usage: &Usage,
    scope: &Scope,
    span: &filter::Span,
) {
    let t = &app.theme;
    let state = &app.analytics;
    let by = state.group_for(scope.is_account());
    let cut = Slots::new(span.first, span.last, state.per);
    let in_range = |e: &crate::usage::ledger::Entry| scope.in_span(e, span);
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
    let mut first = vec![
        Span::raw(" "),
        Span::styled(format!("{} tokens", fmt::tokens(total.tokens)), t.s_bold()),
        Span::styled("  ·  ", t.s_dim()),
        money,
        Span::styled(format!("   {}", span.whole_days()), t.s_dim()),
    ];
    // Each of the rest that fits whole.
    for forms in rates(app, scope, span, &total, &cut) {
        let used = widgets::line_width(&Line::from(first.clone()));
        let room = (area.width as usize).saturating_sub(used + 3);
        if let Some(text) = forms.into_iter().find(|s| widgets::width(s) <= room) {
            first.push(Span::styled(format!("   {text}"), t.s_dim()));
        }
    }
    let mut lines = vec![Line::from(widgets::clip(first, area.width as usize))];
    let note = fmt::price_note(t, &total, (area.width as usize).saturating_sub(1));
    // The total, its note, a line for what could not be read and the gap.
    let over =
        1 + u16::from(note.is_some()) + u16::from(roomy) + u16::from(roomy && usage.skipped > 0);
    let left = area.height.saturating_sub(over);
    let card = card_at(by, area.width, left, kinds::height(&total)).filter(|_| total.tokens > 0);
    if let Some(text) = detail(usage, &total, card.is_some()).filter(|_| roomy) {
        lines.push(Line::from(Span::styled(
            widgets::truncate(&text, area.width as usize),
            t.s_dim(),
        )));
    }
    if let Some(line) = note {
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
    let n = cut.len();
    state.bars.set(n);
    let slots: Vec<Vec<Group>> = (0..n)
        .map(|i| {
            let (a, b) = cut.get(i);
            data::groups(&usage.entries, by, |e| {
                scope.keeps(e) && data::days(e, a, b)
            })
        })
        .collect();
    let picked = n - 1 - state.pick.min(n - 1);
    let days = cut.get(picked);

    let draw_card = |f: &mut Frame, rect| {
        let keyed = by == GroupBy::Kind;
        kinds::draw(f, rect, app, &total, &span.dates(), keyed);
    };
    if let Some((CardAt::Under, card_h)) = card {
        rest.height -= card_h + 1;
        let y = rest.y + rest.height + 1;
        draw_card(f, Rect::new(rest.x, y, rest.width, card_h));
    }

    // The picked bar's groups: beside the chart, or in a strip under it.
    if rest.width >= SIDE_MIN {
        let mut w = series.panel_w();
        if card.is_some() {
            w = side_w(w, rest.width);
        }
        let mut panel = Rect::new(rest.x + rest.width - w, rest.y, w, rest.height);
        rest.width -= w + 1;
        if let Some((_, card_h)) = card {
            panel.height -= card_h;
            let y = panel.y + panel.height;
            draw_card(f, Rect::new(panel.x, y, w, card_h));
        }
        side_panel(f, panel, app, &series, &slots[picked], days);
        chart(f, rest, app, hits, &series, &slots, picked, &cut, true);
    } else if rest.height < 8 {
        // Too short for both: the bars, and what their colours are.
        let legend = rest.height >= 7;
        chart(f, rest, app, hits, &series, &slots, picked, &cut, legend);
    } else {
        // The chart keeps the rows it needs; the strip gets what is left.
        // With no legend the strip names every colour, used that day or not.
        let chart_min = 6 + u16::from(roomy);
        let most = rest.height.saturating_sub(chart_min + 2).min(3);
        let pieces = strip_pieces(app, &series, &slots[picked], !roomy);
        let strip = fit_lines(&pieces, 3, rest.width, most);
        let lines = strip.len() as u16;
        let strip_h = 1 + lines;
        rest.height = rest.height.saturating_sub(strip_h + 1);
        let under = Rect::new(rest.x, rest.y + rest.height + 1, rest.width, strip_h);
        chart(f, rest, app, hits, &series, &slots, picked, &cut, roomy);
        under_panel(f, under, app, &slots[picked], days, strip);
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
    cut: &Slots,
    legend: bool,
) {
    let t = &app.theme;
    // Rows: room for a label, the bars, the floor, the dates, the legend.
    let most = area.height.saturating_sub(3 + 4).clamp(1, LEGEND_MAX);
    let legend = if legend {
        legend_lines(app, series, slots, area.width, most)
    } else {
        Vec::new()
    };
    let fixed = 3 + legend.len() as u16;
    if area.height < fixed + 3 || area.width < AXIS + 10 {
        return;
    }
    let bars_h = area.height - fixed;
    let n = slots.len();
    let plot_w = area.width - AXIS;
    let (bw, gap) = bar_widths(n, plot_w);
    // The wheel and a drag move the window anywhere over the plot; a bar
    // on it, added later, is also there to click.
    let plot = Rect::new(area.x + AXIS, area.y, plot_w, bars_h + 3);
    app.analytics.grid.set(Grid {
        x: plot.x,
        w: plot.width,
        latest: 0,
    });
    hits.add(plot, Action::AnalyticsChart);
    let used_w = n as u16 * (bw + gap) - gap;
    let x0 = area.x + AXIS + plot_w.saturating_sub(used_w) / 2;
    let totals: Vec<u64> = slots
        .iter()
        .map(|g| g.iter().fold(0u64, |a, (_, s)| a.saturating_add(s.tokens)))
        .collect();
    let top = nice(totals.iter().copied().max().unwrap_or(0));
    let floor = area.y + 1 + bars_h;

    // The axis: the top, the middle and zero.
    let axis = |v: u64| Span::styled(fit_right(&fmt::tokens(v), AXIS as usize - 1), t.s_dim());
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
        let color_of = |lo: u64, hi: u64| {
            let j = main_part(&ends, lo, hi);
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
                ("█", color_of(lo, lo + 8))
            } else {
                let k = (h8 - lo) as usize;
                (["", "▁", "▂", "▃", "▄", "▅", "▆", "▇"][k], color_of(lo, h8))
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
                    cell.set_symbol("▁").set_fg(color_of(0, 1));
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
        // Up to the next bar, and the last one no further than itself: what
        // is right of the plot is not the chart's.
        let reach = if i + 1 < n { bw + gap } else { bw };
        let reach = reach.min((area.x + area.width).saturating_sub(x));
        hits.add(
            Rect::new(x, area.y, reach, bars_h + 3),
            Action::AnalyticsPick(n - 1 - i),
        );
    }

    // The dates under the floor: the picked one first, then the oldest when
    // it is short of a whole bar, so it says so, then as many others as fit
    // without touching, newest first so today keeps its label.
    let whole = |i: usize| {
        let (a, b) = cut.get(i);
        fmt::days(a, b)
    };
    // The run of days each bar holds, where every one of them has the room.
    let runs = cut.each > 1 && (0..n).all(|i| widgets::width(&whole(i)) < (bw + gap).into());
    let short = cut.partial().is_some();
    let label = |i: usize| {
        let (a, _) = cut.get(i);
        match () {
            _ if i == 0 && short => format!("{}*", whole(0)),
            _ if runs => whole(i),
            _ if n <= 7 && cut.each == 1 => a.format("%a %-d").to_string(),
            _ => fmt::day(a),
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
        // At least a blank between two.
        if taken.iter().any(|(a, b)| lx < b + 1 && *a < lx + w + 1) {
            return None;
        }
        taken.push((lx, lx + w));
        Some((lx, text))
    };
    let mut labels = Vec::new();
    if let Some(l) = place(picked) {
        labels.push((l, true));
    }
    let rest = short.then_some(0).into_iter().chain((0..n).rev());
    for i in rest.filter(|i| *i != picked) {
        if let Some(l) = place(i) {
            labels.push((l, false));
        }
    }
    let buf = f.buffer_mut();
    for ((lx, text), lit) in labels {
        let style = if lit {
            t.s_accent().add_modifier(Modifier::BOLD)
        } else {
            t.s_dim()
        };
        buf.set_string(lx, floor + 1, text, style);
    }

    let rows = legend.len() as u16;
    f.render_widget(
        Paragraph::new(legend),
        Rect::new(area.x, floor + 2, area.width, rows),
    );
}

/// Each colour's name and its share of the whole range, in the order they
/// are stacked, on as many lines as that takes in `w` cells. Past `most`
/// lines it says how many it had to leave out.
fn legend_lines(
    app: &App,
    series: &Series,
    slots: &[Vec<Group>],
    w: u16,
    most: u16,
) -> Vec<Line<'static>> {
    let t = &app.theme;
    let mut parts = vec![0u64; series.keys.len() + 1];
    for slot in slots {
        for (sum, v) in parts.iter_mut().zip(series.split(slot)) {
            *sum = sum.saturating_add(v);
        }
    }
    let all = parts.iter().sum::<u64>().max(1);
    let colors = series.colors.iter().copied().chain([t.faint()]);
    let names = series.keys.iter().map(|k| series.name(k)).chain(["other"]);
    let pieces: Vec<Vec<Span<'static>>> = names
        .zip(colors)
        .zip(&parts)
        .filter(|(_, v)| **v > 0)
        .map(|((name, color), v)| {
            let pct = *v as f64 / all as f64 * 100.0;
            vec![
                fmt::dot(color),
                Span::styled(widgets::truncate(name, 28), t.s_text()),
                Span::styled(format!(" {pct:.0}%"), t.s_dim()),
            ]
        })
        .collect();
    fit_lines(&pieces, AXIS as usize, w, most)
}

/// `pieces` wrapped, on at most `most` lines: past that it says how many it
/// had to leave out.
fn fit_lines(
    pieces: &[Vec<Span<'static>>],
    indent: usize,
    w: u16,
    most: u16,
) -> Vec<Line<'static>> {
    let (w, most) = (w as usize, most as usize);
    let lines = wrap(pieces, indent, w);
    if lines.len() <= most {
        return lines;
    }
    (1..pieces.len())
        .rev()
        .map(|kept| {
            let mut some = pieces[..kept].to_vec();
            some.push(vec![Span::raw(format!("and {} more", pieces.len() - kept))]);
            wrap(&some, indent, w)
        })
        .find(|lines| lines.len() <= most)
        .unwrap_or_default()
}

/// `pieces` on lines of `w` cells, each line starting after `indent`, none
/// of them broken over two.
fn wrap(pieces: &[Vec<Span<'static>>], indent: usize, w: usize) -> Vec<Line<'static>> {
    const APART: usize = 3;
    let mut lines: Vec<Line> = Vec::new();
    let mut used = w;
    for piece in pieces {
        let pw = widgets::line_width(&Line::from(piece.clone()));
        if lines.is_empty() || used + APART + pw > w {
            lines.push(Line::from(Span::raw(" ".repeat(indent))));
            used = indent;
        } else {
            used += APART;
        }
        let gap = if used == indent { 0 } else { APART };
        if let Some(line) = lines.last_mut() {
            line.spans.push(Span::raw(" ".repeat(gap)));
            line.spans.extend(piece.iter().cloned());
        }
        used += pw;
    }
    lines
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
        Span::styled("  ·  ", t.s_dim()),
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
    // they fit. A short card has the value there too, for another row.
    let date = pick_title(days);
    let n = fmt::tokens(sum.tokens);
    let fits = |t: &String| sum.tokens > 0 && widgets::width(t) + 5 <= area.width as usize;
    let short = (area.height as usize) < (4 + groups.len()).min(9);
    let valued = Some(format!("{date} · {n} · {}", fmt::value(&sum, 12)))
        .filter(|title| short && fits(title));
    let in_title = valued.is_some();
    let title = valued
        .into_iter()
        .chain([format!("{date} · {n} tokens"), format!("{date} · {n}")])
        .find(fits)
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
    let mut lines = Vec::new();
    if !in_title {
        lines.push(Line::from(vec![money, Span::styled(note, t.s_dim())]));
    }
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
    let groups = series.stacked(groups);
    let names: Vec<String> = groups
        .iter()
        .map(|(k, _)| series.name(k).to_string())
        .collect();
    let one_line_w = w.saturating_sub(2 + 1 + tok + 1 + usd);
    let names = if one_line {
        drop_shared_start(names, one_line_w)
    } else {
        names
    };
    // A short card gives its rows to the groups: the blank line goes first,
    // then what has no price, which stands over the chart for every bar.
    let per = if one_line { 1 } else { 2 };
    let used = lines.len() + 1 + groups.len() * per;
    let wants = |extra: usize| used + extra <= inner.height as usize;
    let note = fmt::price_note(t, &sum, w).filter(|_| wants(1));
    if wants(1 + usize::from(note.is_some())) {
        lines.push(Line::default());
    }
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
    let room = (inner.height as usize).saturating_sub(lines.len() + usize::from(note.is_some()));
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
            t.s_dim(),
        )));
    }
    if let Some(line) = note {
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

/// The part that fills most of a cell from `lo` to `hi`, the lower one of two
/// that fill it alike. A cell has one colour, so a thin part between two
/// others never hides a thicker one. Past the last end it is the last part.
fn main_part(ends: &[u64], lo: u64, hi: u64) -> usize {
    let mut from = 0;
    let mut best = (ends.len().saturating_sub(1), 0);
    for (i, &end) in ends.iter().enumerate() {
        let fills = end.min(hi).saturating_sub(from.max(lo));
        if fills > best.1 {
            best = (i, fills);
        }
        from = end;
    }
    best.0
}

/// The row of a bar's total: just above its top, which for a day too small
/// to reach an eighth is the `▁` drawn on the floor.
fn label_row(floor: u16, h8: u64, bars_h: u16) -> u16 {
    let painted = h8.div_ceil(8).max(1) as u16;
    floor - 1 - painted.min(bars_h)
}

/// The picked bar's groups, each with its tokens and value, in the order they
/// are stacked; with `all`, the coloured ones it has none of too.
fn strip_pieces(
    app: &App,
    series: &Series,
    groups: &[Group],
    all: bool,
) -> Vec<Vec<Span<'static>>> {
    let t = &app.theme;
    let named = |k: &str| {
        let name = widgets::truncate(series.name(k), 28);
        vec![
            fmt::dot(series.color(app, k)),
            Span::styled(name, t.s_text()),
            Span::raw(" "),
        ]
    };
    let mut out: Vec<_> = series
        .stacked(groups)
        .into_iter()
        .map(|(k, s)| {
            let mut piece = named(k);
            let tokens = fmt::tokens(s.tokens);
            piece.push(fmt::tokens_cell(t, s.tokens, widgets::width(&tokens)));
            piece.push(Span::raw(" "));
            piece.push(fmt::value_span(t, s, t.s_dim(), 8));
            piece
        })
        .collect();
    let used = |k: &String| groups.iter().any(|(g, _)| g == k);
    for k in series.keys.iter().filter(|k| all && !used(k)) {
        let mut piece = named(k);
        piece.push(Span::styled("0", t.s_dim()));
        out.push(piece);
    }
    out
}

/// The picked bar's total and the `strip` of its groups under the chart, for
/// a screen too narrow for the side panel.
fn under_panel(
    f: &mut Frame,
    area: Rect,
    app: &App,
    groups: &[Group],
    days: (chrono::NaiveDate, chrono::NaiveDate),
    strip: Vec<Line<'static>>,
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
    let mut lines = vec![Line::from(widgets::clip(head, area.width as usize))];
    lines.extend(strip);
    f.render_widget(Paragraph::new(lines), area);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_card_of_the_kinds_goes_only_where_the_rest_keeps_its_room() {
        for width in 40..220 {
            for rows in 0..60 {
                let want = kinds::MIN_H + 1;
                match card_at(GroupBy::Model, width, rows, want) {
                    Some((CardAt::Side, h)) => {
                        assert!(width >= SIDE_MIN && rows - h >= PANEL_MIN && h <= want);
                    }
                    Some((CardAt::Under, h)) => {
                        assert!(width < SIDE_MIN && rows - h > CHART_MIN && h <= want);
                    }
                    None => assert!(rows <= kinds::MIN_H + CHART_MIN),
                }
            }
            if width >= SIDE_MIN {
                let w = side_w(PANEL_W.0, width);
                assert!(w >= kinds::MIN_W && width - w > 44, "{width}: {w}");
            }
        }
    }

    #[test]
    fn huge_counts_stack_without_overflow() {
        let big = 1_000_000_000_000_000_000u64;
        assert_eq!(segment_ends(&[big, big], 160, 2 * big), vec![80, 160]);
        assert_eq!(segment_ends(&[5], 10, 0), vec![0]);
    }

    #[test]
    fn a_cell_has_the_colour_of_the_part_that_fills_most_of_it() {
        // Three parts end in the first cell, the thin one at its middle.
        let ends = [3, 5, 24, 24];
        assert_eq!(main_part(&ends, 0, 8), 0);
        assert_eq!(main_part(&ends, 8, 16), 2);
        assert_eq!(main_part(&[4, 5, 8], 0, 8), 0);
        assert_eq!(main_part(&[1, 2, 8], 0, 8), 2);
        // A bar that paints nothing yet.
        assert_eq!(main_part(&[0, 0, 0], 0, 1), 2);
    }

    #[test]
    fn the_legend_wraps_whole_names_and_never_drops_one() {
        let pieces: Vec<Vec<Span<'static>>> = (0..6)
            .map(|i| vec![Span::raw(format!("Model Number {i}")), Span::raw(" 10%")])
            .collect();
        for w in 25..120 {
            let lines = wrap(&pieces, 5, w);
            let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
            for i in 0..6 {
                assert!(
                    text.contains(&format!("Model Number {i} 10%")),
                    "{w}: {text}"
                );
            }
            assert!(
                lines.iter().all(|l| widgets::line_width(l) <= w),
                "{w}: {text}"
            );
        }
        assert_eq!(wrap(&pieces, 5, 200).len(), 1);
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
