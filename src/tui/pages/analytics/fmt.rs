//! How the Analytics tabs write numbers, dates and names, and the small
//! pieces several of them draw: one copy each, so the tabs agree.

use std::collections::BTreeSet;

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone, Utc};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::data::{Sum, NONE};
use crate::harness::Harness;
use crate::tui::app::App;
use crate::tui::theme::{Theme, BAR_FULL, DOT};
use crate::tui::widgets::{fit, fit_right, truncate, width};
use crate::usage::tokens::TokenKind;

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

/// The dim line under a value: which models have no price, so a `+` is not
/// read as a guess, and which have models.dev's. Empty when every model has
/// a list price.
pub fn price_note(t: &Theme, s: &Sum, w: usize) -> Option<Line<'static>> {
    let join = |names: &BTreeSet<String>| {
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        names.join(", ")
    };
    let mut parts = Vec::new();
    if !s.unpriced.is_empty() {
        let what = if s.priced > 0.0 {
            "plus unpriced:"
        } else {
            "? no list price for"
        };
        parts.push(format!("{what} {}", join(&s.unpriced)));
    }
    if !s.models_dev.is_empty() {
        parts.push(format!("models.dev price: {}", join(&s.models_dev)));
    }
    (!parts.is_empty()).then(|| {
        let text = truncate(&parts.join(" · "), w);
        Line::from(Span::styled(text, t.s_faint()))
    })
}

/// `8 Dec`.
pub fn day(d: NaiveDate) -> String {
    d.format("%-d %b").to_string()
}

/// `Mon 8 Dec`.
pub fn weekday(d: NaiveDate) -> String {
    d.format("%a %-d %b").to_string()
}

/// A day or a run of days: `8 Dec`, `1–7 Dec`, `28 Nov – 4 Dec`, with the
/// years when it runs over one's end.
pub fn days(from: NaiveDate, to: NaiveDate) -> String {
    if from.year() != to.year() {
        let full = |d: NaiveDate| d.format("%-d %b %Y").to_string();
        format!("{} – {}", full(from), full(to))
    } else {
        days_bare(from, to)
    }
}

/// [`days`] without the years, for a run of under a year.
pub fn days_bare(from: NaiveDate, to: NaiveDate) -> String {
    if from == to {
        day(from)
    } else if (from.year(), from.month()) == (to.year(), to.month()) {
        format!("{}–{}", from.day(), day(to))
    } else {
        format!("{} – {}", day(from), day(to))
    }
}

/// The clock: `14:00`, or `2:00 pm`.
pub fn clock(t: DateTime<Utc>, clock_24h: bool) -> String {
    let local = t.with_timezone(&Local);
    if clock_24h {
        local.format("%H:%M").to_string()
    } else {
        local.format("%-I:%M %p").to_string().to_lowercase()
    }
}

/// A stretch of time in one unit: `45m`, `4.8h`, `3.2 days`.
pub fn long(d: Duration) -> String {
    let hours = d.num_minutes() as f64 / 60.0;
    if hours < 1.0 {
        format!("{}m", d.num_minutes())
    } else if hours < 48.0 {
        format!("{hours:.1}h")
    } else {
        format!("{:.1} days", hours / 24.0)
    }
}

/// `Mon 14 Dec 10:09`.
pub fn moment(t: DateTime<Utc>, clock_24h: bool) -> String {
    format!("{} {}", weekday(local_day(t)), clock(t, clock_24h))
}

/// `08:00–17:00` within a day, else `3 Dec 14:10–4 Dec 02:10`.
pub fn stretch(a: DateTime<Utc>, b: DateTime<Utc>, clock_24h: bool) -> String {
    let (from, to) = (local_day(a), local_day(b));
    let at = |t| clock(t, clock_24h);
    if from == to {
        format!("{}–{}", at(a), at(b))
    } else {
        format!("{} {}–{} {}", day(from), at(a), day(to), at(b))
    }
}

/// `hour` o'clock of a local day. `None` when the clocks skip it.
pub fn at_hour(d: NaiveDate, hour: u32) -> Option<DateTime<Utc>> {
    Local
        .from_local_datetime(&d.and_hms_opt(hour, 0, 0)?)
        .earliest()
        .map(|t| t.with_timezone(&Utc))
}

/// When a local day starts: midnight, or the first hour there is where the
/// clocks change at midnight.
pub fn midnight(d: NaiveDate) -> DateTime<Utc> {
    (0..4)
        .find_map(|h| at_hour(d, h))
        .unwrap_or_else(|| d.and_time(chrono::NaiveTime::MIN).and_utc())
}

pub fn local_day(t: DateTime<Utc>) -> NaiveDate {
    t.with_timezone(&Local).date_naive()
}

/// The agent a ledger row names, if cswap knows it.
pub fn harness(id: &str) -> Option<Harness> {
    Harness::from_id(id)
}

/// A model as people say it, from the name its maker gives it: `Opus 4.5`
/// from `claude-opus-4-5-20251101`, `GPT-5.1 Codex` from `gpt-5.1-codex`. It
/// goes by the shape of the name alone, so a model nobody has heard of yet
/// reads as well as the rest.
pub fn model(id: &str) -> String {
    let number = |p: &str| p.starts_with(|c: char| c.is_ascii_digit());
    // `4` and `5` are one version; `0709` and `70b` are words of their own.
    let part = |p: &str| p.len() <= 2 && p.chars().all(|c| c.is_ascii_digit());
    let minor = |p: &str| part(p.split('[').next().unwrap_or(p));
    let dated = |p: &str| p.len() == 8 && p.chars().all(|c| c.is_ascii_digit());
    // Every Claude model starts with the family's name; the rest tells them
    // apart.
    let name = id.strip_prefix("claude-").unwrap_or(id);
    let mut out = String::new();
    let mut before: Option<&str> = None;
    for p in name.split('-').filter(|p| !p.is_empty() && !dated(p)) {
        let acronym = |p: &str| {
            p.len() <= 3
                && p.chars()
                    .all(|c| c.is_ascii_alphabetic() && !"aeiouy".contains(c))
        };
        match before {
            None => {}
            Some(b) if part(b) && minor(p) => out.push('.'),
            Some(b) if acronym(b) && number(p) => out.push('-'),
            Some(_) => out.push(' '),
        }
        if acronym(p) {
            out.push_str(&p.to_uppercase());
        } else {
            let mut letters = p.chars();
            out.extend(letters.next().map(|c| c.to_ascii_uppercase()));
            out.push_str(letters.as_str());
        }
        before = Some(p);
    }
    if out.is_empty() {
        id.to_string()
    } else {
        out
    }
}

/// How the groups of one list read, in order. Two models that would read
/// alike keep the names their makers gave them, so no two rows look the same.
pub fn labels(app: &App, by: super::data::GroupBy, keys: &[&str]) -> Vec<String> {
    let names: Vec<String> = keys.iter().map(|k| label(app, by, k)).collect();
    let alike = |n: &String| names.iter().filter(|o| *o == n).count() > 1;
    let model = by == super::data::GroupBy::Model;
    names
        .iter()
        .zip(keys)
        .map(|(n, k)| {
            if model && alike(n) {
                k.to_string()
            } else {
                n.clone()
            }
        })
        .collect()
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
        GroupBy::Model => model(key),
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
/// The same over numbers of each account's cycle in progress.
pub const CYCLE_HEAD: [&str; 3] = [
    "this computer, this cycle",
    "here, this cycle",
    "this cycle",
];

/// A dot in a colour, for a legend or a list.
pub fn dot(c: ratatui::style::Color) -> Span<'static> {
    Span::styled(format!("{DOT} "), Style::default().fg(c))
}

/// The colour of a kind of token, on the chart and in the card.
pub fn kind_color(t: &Theme, kind: TokenKind) -> ratatui::style::Color {
    let at = TokenKind::ALL.iter().position(|k| *k == kind);
    t.series(at.unwrap_or(usize::MAX))
}

/// How much of what was sent came from the cache, as `97.4%`. Never 100% when
/// some of it did not.
pub fn cache_pct(pct: f64) -> String {
    match (pct * 10.0).floor() / 10.0 {
        whole if whole >= 100.0 => "100%".to_string(),
        part => format!("{part:.1}%"),
    }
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
    fn a_cache_share_is_100_only_when_all_of_it_was() {
        assert_eq!(cache_pct(0.0), "0.0%");
        assert_eq!(cache_pct(97.46), "97.4%");
        assert_eq!(cache_pct(99.99), "99.9%");
        assert_eq!(cache_pct(100.0), "100%");
    }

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
    fn a_model_reads_as_people_say_it_whatever_its_name() {
        for (id, name) in [
            ("claude-opus-4-5-20251101", "Opus 4.5"),
            ("claude-sonnet-4-5", "Sonnet 4.5"),
            ("claude-sonnet-4-5[1m]", "Sonnet 4.5[1m]"),
            ("claude-3-5-haiku-20241022", "3.5 Haiku"),
            ("claude-opus-4-20250514", "Opus 4"),
            ("gpt-5.1-codex", "GPT-5.1 Codex"),
            ("gpt-5", "GPT-5"),
            ("gemini-3-pro", "Gemini 3 Pro"),
            ("grok-4-0709", "Grok 4 0709"),
            ("grok-code-fast-2", "Grok Code Fast 2"),
            ("llama-3-70b", "Llama 3 70b"),
            ("unheard-of", "Unheard Of"),
            ("claude-", "claude-"),
            ("", ""),
        ] {
            assert_eq!(model(id), name, "{id}");
        }
    }

    #[test]
    fn a_run_of_days_says_each_month_and_year_once() {
        let d = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        assert_eq!(days(d(2026, 12, 1), d(2026, 12, 1)), "1 Dec");
        assert_eq!(days(d(2026, 12, 1), d(2026, 12, 7)), "1–7 Dec");
        assert_eq!(days(d(2026, 11, 28), d(2026, 12, 4)), "28 Nov – 4 Dec");
        assert_eq!(
            days(d(2025, 12, 28), d(2026, 1, 4)),
            "28 Dec 2025 – 4 Jan 2026"
        );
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
