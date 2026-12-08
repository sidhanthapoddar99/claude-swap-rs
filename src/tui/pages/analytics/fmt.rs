//! How the Analytics tabs write numbers, dates and names, and the small
//! pieces several of them draw: one copy each, so the tabs agree.

use chrono::{DateTime, NaiveDate, Utc};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::data::{Sum, NONE};
use crate::harness::Harness;
use crate::tui::app::App;
use crate::tui::theme::{Theme, BAR_FULL, DOT};
use crate::tui::widgets::{fit, fit_right, truncate, width};

/// `950`, `12.3k`, `4.2M`, `421M`, `1.3B`: at most five cells.
pub fn tokens(n: u64) -> String {
    let f = n as f64;
    let short = |v: f64, unit: &str| {
        if v < 9.95 {
            format!("{v:.1}{unit}")
        } else {
            format!("{v:.0}{unit}")
        }
    };
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => short(f / 1e3, "k"),
        1_000_000..=999_999_999 => short(f / 1e6, "M"),
        1_000_000_000..=999_999_999_999 => short(f / 1e9, "B"),
        _ => short(f / 1e12, "T"),
    }
}

/// `$0.42`, `$12.40`, `$1,234`, `$123k`, `$4.2M`, `$12M`, `$1.3B`: at
/// most seven cells. `?` when part of it has no price. Each form is chosen
/// by the value as it rounds, so `$999.996` reads `$1,000`, not `$1000.00`.
pub fn dollars(v: Option<f64>) -> String {
    let Some(v) = v else {
        return "?".to_string();
    };
    let v = v.max(0.0);
    if (v * 100.0).round() < 100_000.0 {
        return format!("${v:.2}");
    }
    let whole = v.round();
    if whole < 100_000.0 {
        let whole = whole as u64;
        return format!("${},{:03}", whole / 1000, whole % 1000);
    }
    if (v / 1e3).round() < 1000.0 {
        return format!("${:.0}k", v / 1e3);
    }
    let short = |x: f64, unit: &str| {
        if (x * 10.0).round() < 100.0 {
            format!("${x:.1}{unit}")
        } else {
            format!("${x:.0}{unit}")
        }
    };
    if (v / 1e6).round() < 1000.0 {
        short(v / 1e6, "M")
    } else {
        short(v / 1e9, "B")
    }
}

/// A sum's value in at most `w` cells: whole when every model has a
/// price; when some has none, the priced part as a floor, `$26,804+`; `?`
/// when nothing in it has a price. Never an estimate.
pub fn value(s: &Sum, w: usize) -> String {
    match s.dollars() {
        Some(v) => dollars(Some(v)),
        None if s.priced > 0.0 => floor(s.priced, w),
        None => "?".to_string(),
    }
}

/// `$26,804+`, or shorter, `$26.8k+`, when that does not fit `w` cells.
/// Rounded down, so the floor is never above what is known.
pub fn floor(v: f64, w: usize) -> String {
    let v = (v.max(0.0) * 100.0).floor() / 100.0;
    // Cents under $1,000, whole dollars under $100k: both exact.
    let exact = match v {
        v if v < 1e3 => Some(dollars(Some(v))),
        v if v < 1e5 => Some(dollars(Some(v.floor()))),
        _ => None,
    };
    if let Some(text) = exact.map(|d| format!("{d}+")) {
        if width(&text) <= w {
            return text;
        }
    }
    let down = |x: f64, unit: &str| {
        let tenth = (x * 10.0).floor() / 10.0;
        if tenth < 100.0 {
            format!("${tenth:.1}{unit}+")
        } else {
            format!("${:.0}{unit}+", x.floor())
        }
    };
    match v {
        v if v < 1e3 => format!("${:.0}+", v.floor()),
        v if v < 1e6 => down(v / 1e3, "k"),
        v if v < 1e9 => down(v / 1e6, "M"),
        v => down(v / 1e9, "B"),
    }
}

/// A sum's value as a span in `style`, or a `?` in the warning colour
/// when nothing in it has a price.
pub fn value_span(t: &Theme, s: &Sum, style: Style, w: usize) -> Span<'static> {
    let text = value(s, w);
    if text == "?" {
        Span::styled(text, t.s(t.warn()).add_modifier(style.add_modifier))
    } else {
        Span::styled(text, style)
    }
}

/// A sum's value, right-aligned in `w` cells (see [`value`]).
pub fn money(t: &Theme, s: &Sum, w: usize) -> Span<'static> {
    let text = value(s, w);
    let style = if text == "?" {
        t.s(t.warn())
    } else {
        t.s_text()
    };
    Span::styled(fit_right(&text, w), style)
}

/// Tokens right-aligned in `w` cells, faint when there are none.
pub fn tokens_cell(t: &Theme, n: u64, w: usize) -> Span<'static> {
    if n == 0 {
        Span::styled(fit_right("–", w), t.s_faint())
    } else {
        Span::styled(fit_right(&tokens(n), w), t.s_text())
    }
}

/// The dim line under a value that is partly unknown: which models have
/// no list price, so a `+` is not read as a guess. Empty when every model
/// has one.
pub fn unpriced_line(t: &Theme, s: &Sum, w: usize) -> Option<Line<'static>> {
    if s.unpriced.is_empty() {
        return None;
    }
    let names: Vec<&str> = s.unpriced.iter().map(String::as_str).collect();
    let text = if s.priced > 0.0 {
        format!("plus unpriced: {}", names.join(", "))
    } else {
        format!("? no list price for {}", names.join(", "))
    };
    Some(Line::from(Span::styled(truncate(&text, w), t.s_faint())))
}

/// `8 Dec`.
pub fn day(d: NaiveDate) -> String {
    d.format("%-d %b").to_string()
}

/// `Mon 8 Dec`.
pub fn weekday(d: NaiveDate) -> String {
    d.format("%a %-d %b").to_string()
}

/// A day or a run of days: `8 Dec`, or `1 Dec – 7 Dec`.
pub fn days(from: NaiveDate, to: NaiveDate) -> String {
    if from == to {
        day(from)
    } else {
        format!("{} – {}", day(from), day(to))
    }
}

pub fn local_day(t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&chrono::Local).date_naive()
}

/// The agent a ledger row names, if cswap knows it.
pub fn harness(id: &str) -> Option<Harness> {
    Harness::from_id(id)
}

/// How a ledger label reads in a list, with its dot's colour. Accounts get
/// their name and their agent's colour, agents their full name; an unknown
/// space or folder says so.
pub fn label(app: &App, by: super::data::GroupBy, key: &str) -> String {
    use super::data::GroupBy;
    match by {
        GroupBy::Account => account_name(app, key),
        GroupBy::Agent => harness(key).map_or(key.to_string(), |h| h.name().to_string()),
        GroupBy::Space if key == NONE => "— no space".to_string(),
        _ => key.to_string(),
    }
}

/// An account's name from its key: its title, `<agent> root` for an
/// agent's own login, and `unknown` for usage no account could claim.
pub fn account_name(app: &App, key: &str) -> String {
    match app.all.get(key) {
        Some(acc) if acc.is_native() => format!("{} root", acc.harness.spec().bins[0]),
        Some(acc) => acc.title(),
        None => match unknown_agent(key) {
            Some(agent) => {
                let name = harness(agent).map_or(agent, |h| h.name());
                format!("{name} · account unknown")
            }
            None => key.to_string(),
        },
    }
}

/// What the ledger writes for use no account could claim.
const UNKNOWN: &str = " (account unknown)";

/// The agent of a ledger key no account could claim, if it is one.
pub fn unknown_agent(key: &str) -> Option<&str> {
    key.strip_suffix(UNKNOWN)
}

/// The note under a list that has an unknown account.
pub const UNKNOWN_NOTE: &str =
    " Account unknown: older conversations cswap never saw running. New ones are matched from now on.";

/// A folder made to fit: the home folder as `~`, and the start cut when it
/// is long, since the end names the project.
pub fn folder(path: &str, w: usize) -> String {
    if path == NONE {
        return fit("— no folder", w);
    }
    let home = crate::paths::home();
    let home = home.to_string_lossy();
    let short = match path.strip_prefix(home.as_ref()) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    };
    fit(&crate::text::truncate_start(&short, w), w)
}

/// The label over a group of columns, with a rule to its end: the first
/// of `names` that fits in `w` cells, the rule filling the rest.
pub fn group_head(t: &Theme, names: &[&str], w: usize) -> Vec<Span<'static>> {
    let name = names
        .iter()
        .find(|n| width(n) <= w)
        .map_or(String::new(), |n| n.to_string());
    let rule = w.saturating_sub(width(&name) + 1);
    let mut out = vec![Span::styled(name.clone(), t.s_dim())];
    if rule > 0 {
        out.push(Span::styled(format!(" {}", "─".repeat(rule)), t.s_faint()));
    } else {
        out.push(Span::raw(" ".repeat(w - width(&name))));
    }
    out
}

/// Whose numbers a group of columns holds, longest first.
pub const ACCOUNT_HEAD: [&str; 3] = ["account, all computers", "all computers", "account"];
pub const COMPUTER_HEAD: [&str; 2] = ["this computer", "here"];

/// A dot in a colour, for a legend or a list.
pub fn dot(c: ratatui::style::Color) -> Span<'static> {
    Span::styled(format!("{DOT} "), Style::default().fg(c))
}

/// A share of a whole as a bar of `w` cells in `color` on the track, with
/// the percent after it: `w + 5` cells in all.
pub fn share(t: &Theme, frac: f64, w: usize, color: ratatui::style::Color) -> Vec<Span<'static>> {
    let frac = frac.clamp(0.0, 1.0);
    let mut filled = (frac * w as f64).round() as usize;
    if frac > 0.0 && filled == 0 && w > 0 {
        filled = 1;
    }
    let mut out = Vec::new();
    if w > 0 {
        out.push(Span::styled(
            BAR_FULL.repeat(filled),
            Style::default().fg(color),
        ));
        out.push(Span::styled(
            BAR_FULL.repeat(w - filled.min(w)),
            Style::default().fg(t.track()),
        ));
        out.push(Span::raw(" "));
    }
    let pct = frac * 100.0;
    let text = if pct > 0.0 && pct < 1.0 {
        "<1%".to_string()
    } else {
        format!("{pct:.0}%")
    };
    out.push(Span::styled(fit_right(&text, 4), t.s_dim()));
    out
}

/// A headline number in bold, its caption, and a note under both.
pub fn tile(
    t: &Theme,
    value: Span<'static>,
    caption: &str,
    note: Span<'static>,
) -> [Line<'static>; 3] {
    let style = value.style.add_modifier(Modifier::BOLD);
    [
        Line::from(Span::styled(value.content, style)),
        Line::from(Span::styled(caption.to_string(), t.s_dim())),
        Line::from(note),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stay_short() {
        assert_eq!(tokens(0), "0");
        assert_eq!(tokens(950), "950");
        assert_eq!(tokens(12_345), "12k");
        assert_eq!(tokens(1_234), "1.2k");
        assert_eq!(tokens(4_200_000), "4.2M");
        assert_eq!(tokens(421_000_000), "421M");
        assert_eq!(tokens(1_300_000_000), "1.3B");
        for n in [0, 9_999, 99_999, 999_999, 9_999_999_999, 99_999_999_999_999] {
            assert!(tokens(n).len() <= 5, "{n}: {}", tokens(n));
        }
        assert_eq!(dollars(Some(0.42)), "$0.42");
        assert_eq!(dollars(Some(142.1)), "$142.10");
        assert_eq!(dollars(Some(1234.4)), "$1,234");
        assert_eq!(dollars(Some(123_456.0)), "$123k");
        assert_eq!(dollars(None), "?");
        // Each form is picked as the value rounds, and none passes 7 cells.
        assert_eq!(dollars(Some(999.996)), "$1,000");
        assert_eq!(dollars(Some(99_999.6)), "$100k");
        assert_eq!(dollars(Some(999_600.0)), "$1.0M");
        assert_eq!(dollars(Some(123_456_789.0)), "$123M");
        assert_eq!(dollars(Some(4.2e12)), "$4200B");
        let mut v = 0.001;
        while v < 1e12 {
            for x in [v, v * 0.9995, v * 0.99995] {
                let s = dollars(Some(x));
                assert!(width(&s) <= 7, "{x}: {s}");
            }
            v *= 1.37;
        }
    }

    #[test]
    fn a_floor_fits_and_never_rounds_up() {
        assert_eq!(floor(26_804.9, 8), "$26,804+");
        assert_eq!(floor(26_899.0, 7), "$26.8k+");
        assert_eq!(floor(141.109, 8), "$141.10+");
        assert_eq!(floor(141.99, 7), "$141+");
        assert_eq!(floor(1_999_999.0, 7), "$1.9M+");
        let mut v = 0.01;
        while v < 1e11 {
            assert!(width(&floor(v, 7)) <= 7, "{v}: {}", floor(v, 7));
            v *= 1.37;
        }
    }

    #[test]
    fn a_long_folder_keeps_its_end() {
        let p = "/srv/work/clients/acme/very-long-project-name";
        let out = folder(p, 20);
        assert_eq!(width(&out), 20);
        assert!(
            out.starts_with('…') && out.ends_with("project-name"),
            "{out}"
        );
        assert_eq!(folder(NONE, 12).trim_end(), "— no folder");
        // Wide characters are counted by cells, and the end still shows.
        let wide = folder("/srv/work/プロジェクト名がとても長いフォルダ", 20);
        assert!(width(&wide) == 20, "{wide}");
        assert!(
            wide.starts_with('…') && wide.trim_end().ends_with("フォルダ"),
            "{wide}"
        );
        assert_eq!(wide.matches('…').count(), 1, "{wide}");
    }
}
