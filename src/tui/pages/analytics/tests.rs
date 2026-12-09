//! Every tab drawn into a text buffer with made-up data, at the sizes the
//! page has to work at, and the keys that move around it. Print the screens
//! with `CSWAP_SHOW=1 cargo test analytics -- --nocapture`.

use chrono::{Duration, NaiveDate, Utc};
use ratatui::crossterm::event::KeyCode;
use std::collections::HashMap;

use super::data::{
    CycleRow, Data, Event, ModelShare, Point, Quota, QuotaHistory, ResetKind, Series, Usage,
};
use super::{GroupBy, Period, Range, Tab};
use crate::tui::app::{Action, App, Focus, Modal, Page};
use crate::tui::tests::{app, key, screen, show};
use crate::usage::ledger::{Entry, Totals};
use crate::usage::samples::WindowId;
use crate::usage::tokens::Tokens;

const SIZES: [(u16, u16); 3] = [(120, 40), (100, 30), (160, 50)];

#[allow(clippy::too_many_arguments)]
fn entry(
    day: NaiveDate,
    agent: &str,
    account: &str,
    model: &str,
    space: &str,
    project: &str,
    tokens: u64,
    dollars: Option<f64>,
) -> Entry {
    Entry {
        day,
        agent: agent.into(),
        account: account.into(),
        model: model.into(),
        project: project.into(),
        space: space.into(),
        totals: Totals {
            tokens: Tokens {
                input: tokens / 50,
                output: tokens / 25,
                cache_read: tokens - tokens / 50 - tokens / 25 - tokens / 20,
                cache_write_5m: tokens / 20,
                ..Tokens::default()
            },
            total_tokens: tokens,
            dollars,
            priced_dollars: dollars.unwrap_or(0.0),
            unpriced_models: if dollars.is_none() {
                vec![model.to_string()]
            } else {
                Vec::new()
            },
        },
    }
}

/// A year of made-up use: Opus most days on the work account, Sonnet on
/// the side account, Codex now and then; some of it outside herdr.
fn usage(today: NaiveDate, unpriced: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for back in 0..400i64 {
        let day = today - Duration::days(back);
        // A quiet day each week, and a quiet stretch in spring.
        if back % 7 == 3 || (150..170).contains(&back) {
            continue;
        }
        let wave = 1 + (back * 37 % 11) as u64;
        out.push(entry(
            day,
            "claude",
            "claude-1",
            "claude-opus-4-5",
            if back % 3 == 0 { "—" } else { "cswap" },
            "/srv/work/claude-swap-rs",
            wave * 3_100_000,
            Some(wave as f64 * 4.15),
        ));
        if back % 2 == 0 {
            out.push(entry(
                day,
                "claude",
                "claude-2",
                "claude-sonnet-4-5",
                "notes",
                "/srv/work/notes",
                wave * 900_000,
                Some(wave as f64 * 0.61),
            ));
        }
        if back % 5 == 1 {
            out.push(entry(
                day,
                "codex",
                "codex-1",
                "gpt-5.1-codex",
                "cswap",
                "/srv/work/claude-swap-rs",
                wave * 1_400_000,
                Some(wave as f64 * 1.2),
            ));
        }
    }
    if unpriced {
        out.push(entry(
            today,
            "grok",
            "grok (account unknown)",
            "grok-code-fast-2",
            "—",
            "—",
            2_000_000,
            None,
        ));
    }
    out
}

/// One made-up cycle: how many hours it ran, where it ended, the restores
/// in it as (fraction of the cycle, before, after), whether it ended
/// early, and a stretch with no readings, as fractions of the cycle.
struct Spec {
    hours: i64,
    end: f64,
    restores: &'static [(f64, f64, f64)],
    early: bool,
    gap: Option<(f64, f64)>,
}

const fn spec(hours: i64, end: f64) -> Spec {
    Spec {
        hours,
        end,
        restores: &[],
        early: false,
        gap: None,
    }
}

/// The work account: six closed weeks, one cut short by an early reset,
/// one given back five times, one with half a day unread; then the cycle
/// in progress at 38%.
const WORK: [Spec; 7] = [
    spec(168, 62.0),
    spec(168, 88.0),
    spec(168, 100.0),
    Spec {
        early: true,
        ..spec(120, 45.0)
    },
    Spec {
        restores: &[
            (0.12, 100.0, 10.0),
            (0.25, 65.0, 31.0),
            (0.38, 99.0, 3.0),
            (0.78, 100.0, 63.0),
            (0.82, 99.0, 58.0),
        ],
        ..spec(168, 100.0)
    },
    Spec {
        gap: Some((0.40, 0.47)),
        ..spec(168, 77.0)
    },
    spec(168, 38.0),
];

/// The side account: two closed weeks, one restore, now used up.
const SIDE: [Spec; 3] = [
    spec(168, 70.0),
    Spec {
        restores: &[(0.5, 80.0, 20.0)],
        ..spec(168, 55.0)
    },
    spec(168, 100.0),
];

/// Readings every half hour, cycle after cycle, the last one running to
/// `deadline`; with the rows the load derives from them.
fn history(
    key: &str,
    specs: &[Spec],
    deadline: chrono::DateTime<Utc>,
    projection: Option<f64>,
    entries: &[Entry],
) -> QuotaHistory {
    let now = Utc::now();
    let step = Duration::minutes(30);
    // Each cycle's start and end, back from the one running now.
    let mut bounds = Vec::new();
    let mut end = deadline;
    for spec in specs.iter().rev() {
        let start = end - Duration::hours(spec.hours);
        bounds.push((start, end));
        end = start;
    }
    bounds.reverse();
    let (mut points, mut gaps, mut events, mut rows) =
        (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for (i, (spec, &(start, end))) in specs.iter().zip(&bounds).enumerate() {
        let open = i + 1 == specs.len();
        let len = (end - start).num_seconds() as f64;
        let at = |frac: f64| start + Duration::seconds((len * frac) as i64);
        let mut times = Vec::new();
        let mut t = start;
        while t < end && t <= now {
            let unread = spec.gap.is_some_and(|(a, b)| t > at(a) && t < at(b));
            if !unread {
                times.push(t);
            }
            t += step;
        }
        // The segments between restores, each rising from where the last
        // one left off, faster in the day than at night.
        let mut cuts: Vec<(usize, f64, f64)> = Vec::new();
        for &(frac, before, after) in spec.restores {
            let k = times.partition_point(|t| *t < at(frac));
            cuts.push((k, before, after));
        }
        let mut values = vec![0.0; times.len()];
        let mut from = 0;
        let mut low = 0.5;
        for seg in 0..=cuts.len() {
            let (to, high) = cuts
                .get(seg)
                .map_or((times.len(), spec.end), |c| (c.0, c.1));
            let weight = |t: &chrono::DateTime<Utc>| {
                use chrono::Timelike;
                let h = t.with_timezone(&chrono::Local).hour();
                if (9..23).contains(&h) {
                    1.0
                } else {
                    0.15
                }
            };
            let total: f64 = times[from..to].iter().skip(1).map(weight).sum();
            let mut run = 0.0;
            for k in from..to {
                if k > from {
                    run += weight(&times[k]);
                }
                values[k] = low + (high - low) * if total > 0.0 { run / total } else { 1.0 };
            }
            if let Some(&(k, before, after)) = cuts.get(seg) {
                if k > 0 && k < times.len() {
                    values[k - 1] = before;
                    events.push(Event {
                        t: times[k],
                        kind: ResetKind::Restored,
                        before,
                        after,
                    });
                }
                low = after;
            }
            from = to;
        }
        for w in times.windows(2) {
            if w[1] - w[0] > Duration::hours(3) {
                gaps.push((w[0], w[1]));
            }
        }
        // How the cycle before this one ended: the drop to this one's
        // first reading.
        if i > 0 {
            if let (Some(&t), Some(prev)) = (times.first(), points.last()) {
                let prev: &Point = prev;
                events.push(Event {
                    t,
                    kind: if specs[i - 1].early {
                        ResetKind::Early
                    } else {
                        ResetKind::Planned
                    },
                    before: prev.used,
                    after: values[0],
                });
            }
        }
        let gained = values.first().copied().unwrap_or(0.0)
            + values
                .windows(2)
                .map(|w| (w[1] - w[0]).max(0.0))
                .sum::<f64>();
        let longest_gap = times
            .windows(2)
            .map(|w| w[1] - w[0])
            .max()
            .unwrap_or_else(Duration::zero);
        let (day0, day1) = (super::fmt::local_day(start), super::fmt::local_day(end));
        let keep = |e: &Entry| e.account == key && e.day >= day0 && (open || e.day < day1);
        let tokens = super::data::sum(entries, keep);
        let models = super::data::groups(entries, GroupBy::Model, keep)
            .into_iter()
            .map(|(model, s)| ModelShare {
                model,
                tokens: s.tokens,
                value: s,
            })
            .collect();
        rows.push(CycleRow {
            start,
            end: (!open).then_some(end),
            end_kind: (!open).then_some(if spec.early {
                ResetKind::Early
            } else {
                ResetKind::Planned
            }),
            used_at_end: values.last().copied(),
            peak: values.iter().copied().reduce(f64::max),
            gained,
            restores: spec.restores.len(),
            restored_points: spec.restores.iter().map(|r| r.1 - r.2).sum(),
            restore_times: cuts
                .iter()
                .filter_map(|&(i, _, _)| times.get(i).copied())
                .collect(),
            readings: times.len(),
            longest_gap,
            tokens: Some(tokens),
            models,
        });
        points.extend(
            times
                .into_iter()
                .zip(values)
                .map(|(t, used)| Point { t, used }),
        );
    }
    events.sort_by_key(|e| e.t);
    rows.reverse();
    QuotaHistory {
        series: Series {
            window: WindowId {
                kind: crate::model::WindowKind::Weekly,
                label: "weekly".into(),
                quota_group: None,
            },
            points,
            gaps,
            events,
            deadline: Some(deadline),
            projection,
        },
        cycles: rows,
    }
}

fn data(entries: Vec<Entry>) -> Data {
    let now = Utc::now();
    let mut quotas = HashMap::new();
    quotas.insert("claude-1".to_string(), Quota::default());
    quotas.insert("claude-2".to_string(), Quota::default());
    Data {
        loaded_at: now,
        today: now.with_timezone(&chrono::Local).date_naive(),
        usage: Ok(Usage {
            entries,
            skipped: 0,
            ..Usage::default()
        }),
        quotas,
        history: Default::default(),
    }
}

/// Give the signed-in demo accounts their readings: their cycles end where
/// their limits say they reset.
fn with_history(app: &App, d: &mut Data) {
    let entries = d
        .usage
        .as_ref()
        .map(|u| u.entries.clone())
        .unwrap_or_default();
    for (key, specs) in [("claude-1", &WORK[..]), ("claude-2", &SIDE[..])] {
        let acc = app.reg.get(key).unwrap();
        let w = super::data::followed(acc.snapshot().unwrap()).unwrap();
        let projection = super::data::projection(w, acc.snapshot().unwrap().fetched_at);
        let h = history(key, specs, w.resets_at.unwrap(), projection, &entries);
        d.history.insert(key.to_string(), h);
    }
}

/// The demo accounts with made-up analytics, on the Analytics page.
fn demo(unpriced: bool) -> (crate::testutil::Sandbox, App) {
    let sb = crate::testutil::Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Analytics));
    let today = Utc::now().with_timezone(&chrono::Local).date_naive();
    let mut d = data(usage(today, unpriced));
    // Each signed-in account's cycle in progress, with this computer's
    // use of it: the fixture's days from the one the cycle began.
    for key in ["claude-1", "claude-2"] {
        let acc = app.reg.get(key).unwrap();
        let window = super::data::current_window(acc, d.loaded_at).unwrap();
        let start = super::data::cycle_start(window, d.loaded_at).unwrap();
        let usage = d.usage.as_mut().unwrap();
        let from = super::fmt::local_day(start);
        let s = super::data::sum(&usage.entries, |e| e.account == key && e.day >= from);
        usage.cycles.set(key, start, s.detail, s.priced);
    }
    with_history(&app, &mut d);
    app.analytics.data = Some(d);
    (sb, app)
}

fn on(app: &mut App, tab: Tab) {
    app.dispatch(Action::AnalyticsTab(tab.index()));
}

/// Pick an account in the selector, by name.
fn pick(app: &mut App, name: &str) {
    let row = row_of(app, name);
    app.sel[Page::Analytics.index()] = row;
}

/// The selector row of an account, by name.
fn row_of(app: &App, name: &str) -> usize {
    1 + app
        .reg
        .accounts
        .iter()
        .position(|a| a.title() == name)
        .unwrap_or_else(|| panic!("no account {name}"))
}

/// No line of the page runs past the frame's right edge, which would show
/// as a cut word against the border.
fn assert_tidy(text: &str, what: &str) {
    for line in text.lines() {
        assert!(!line.contains("…│"), "{what}: a cut cell\n{text}");
    }
}

#[test]
fn analytics_the_selector_is_one_table_with_overview_first() {
    let (_sb, mut app) = demo(false);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(
            &format!("analytics summary, overview picked {w}x{h}"),
            &text,
        );
        for word in [
            "Accounts",
            "Overview",
            "work",
            "side",
            "team",
            "account, all computers",
            "this computer",
            "CYCLE",
            "RESETS",
            "AT RESET",
            "TOKENS",
            "VALUE",
            "Summary",
            "Tokens",
            "last 7 days",
        ] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        // Gone: the last four cycles, the pace sentence, the resets line
        // and the footnote, and the agent headings between the rows.
        for word in [
            "LAST 4",
            "on pace for",
            "resets seen",
            "Week: all computers",
            "the week began",
        ] {
            assert!(!text.contains(word), "{w}x{h} still has {word}\n{text}");
        }
        let at = |word: &str| text.lines().position(|l| l.contains(word)).unwrap();
        // Overview, then each account on the next line: no rows between.
        assert_eq!(at("▌  Overview"), at("ACCOUNT") + 1, "{w}x{h}\n{text}");
        assert_eq!(at(" work "), at("▌  Overview") + 1, "{w}x{h}\n{text}");
        assert_eq!(at(" side "), at(" work ") + 1, "{w}x{h}\n{text}");
        assert_eq!(at(" team "), at(" side ") + 1, "{w}x{h}\n{text}");
        // The tabs sit right under the selector.
        assert_eq!(at(" Summary "), at(" team ") + 2, "{w}x{h}\n{text}");
        assert_tidy(&text, "selector");
    }
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("WEEKLY CYCLE"), "{text}");
    // The table reaches the card's right edge at any width: the value is
    // the last cell, and the same at every width. Its amount isn't pinned,
    // because the demo cycle starts a week before now, so the hour the test
    // runs decides whether its first day counts.
    let mut last = None;
    for w in [120, 160, 200] {
        let text = screen(&mut app, w, 40);
        let row = text.lines().find(|l| l.contains(" work ")).unwrap();
        let cell = row
            .trim_end()
            .strip_suffix(" │")
            .unwrap_or_else(|| panic!("{w}: {row}"));
        let value = cell.rsplit(' ').next().unwrap().to_string();
        let amount = value.strip_prefix('$').map(|v| v.replace(',', ""));
        assert!(
            amount.is_some_and(|v| v.parse::<f64>().is_ok()),
            "{w}: {row}"
        );
        assert!(last.as_ref().is_none_or(|l| *l == value), "{w}: {row}");
        last = Some(value);
    }
    let row = text.lines().find(|l| l.contains(" work ")).unwrap();
    // The projection is an estimate, and says so.
    assert!(
        row.contains("38%") && row.contains("~40%") && row.contains("Claude Code"),
        "{row}"
    );
    // The Overview row adds up this computer's value column.
    let money = |row: &str| -> f64 {
        let cell = row.trim_end().strip_suffix(" │").unwrap_or(row);
        let value = cell.rsplit(' ').next().unwrap();
        value
            .strip_prefix('$')
            .map_or(0.0, |v| v.replace(',', "").parse().unwrap())
    };
    let over = text.lines().find(|l| l.contains("▌  Overview")).unwrap();
    assert!(over.contains("1 used up"), "{over}");
    let accounts: f64 = [" work ", " side ", " team "]
        .iter()
        .map(|name| money(text.lines().find(|l| l.contains(name)).unwrap()))
        .sum();
    assert!(
        money(over) > 0.0 && (money(over) - accounts).abs() < 0.02,
        "{text}"
    );
    let team = text.lines().find(|l| l.contains(" team ")).unwrap();
    assert!(team.contains("not signed in"), "{team}");
}

#[test]
fn analytics_every_tab_shows_every_account_with_overview_picked() {
    let (_sb, mut app) = demo(false);
    let wants: [(Tab, &[&str]); 5] = [
        (
            Tab::Summary,
            &["This computer · every account", "last 30 days", "top model"],
        ),
        (
            Tab::Usage,
            &[
                "% used · every account",
                "NOW",
                "no readings",
                "last 4 weeks",
            ],
        ),
        (Tab::Tokens, &["7d", "30d", "90d", "account", "agent", "▲"]),
        (Tab::Spaces, &["herdr spaces", "Project folders", "cswap"]),
        (Tab::Activity, &["Last 12 months", "less", "more", "■"]),
    ];
    for (tab, words) in wants {
        on(&mut app, tab);
        for (w, h) in SIZES {
            let text = screen(&mut app, w, h);
            show(
                &format!("analytics {tab:?}, overview picked {w}x{h}"),
                &text,
            );
            for word in words {
                assert!(text.contains(word), "{tab:?} {w}x{h} lacks {word}\n{text}");
            }
            assert_tidy(&text, &format!("{tab:?}"));
        }
    }
}

#[test]
fn analytics_every_tab_shows_only_the_picked_account() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    let wants: [(Tab, &[&str]); 5] = [
        (
            Tab::Summary,
            &["This computer · work", "Limits · all computers", "Opus"],
        ),
        (
            Tab::Usage,
            &["% used · weekly limit", "latest", "100%", "~40% at reset"],
        ),
        (Tab::Tokens, &["7d", "model", "space", "▲"]),
        (Tab::Spaces, &["herdr spaces", "cswap"]),
        (Tab::Activity, &["Last 12 months", "■"]),
    ];
    for (tab, words) in wants {
        on(&mut app, tab);
        for (w, h) in SIZES {
            let text = screen(&mut app, w, h);
            show(&format!("analytics {tab:?}, work picked {w}x{h}"), &text);
            for word in words {
                assert!(text.contains(word), "{tab:?} {w}x{h} lacks {word}\n{text}");
            }
            assert!(text.contains("▌● work"), "{tab:?} {w}x{h}\n{text}");
            assert_tidy(&text, &format!("{tab:?}"));
        }
    }
    // Only the work account's tokens: the side account's model and its
    // folder are not there.
    on(&mut app, Tab::Tokens);
    app.analytics.group = GroupBy::Model;
    let text = screen(&mut app, 160, 50);
    assert!(!text.contains("sonnet"), "{text}");
    on(&mut app, Tab::Spaces);
    let text = screen(&mut app, 160, 50);
    assert!(!text.contains("notes"), "{text}");
    // Overview again: the side account's use is back.
    key(&mut app, KeyCode::Home);
    assert_eq!(app.row(), 0);
    let text = screen(&mut app, 160, 50);
    assert!(text.contains("notes"), "{text}");
}

#[test]
fn analytics_a_month_is_never_called_a_week() {
    let (_sb, mut app) = demo(false);
    // The Codex account signs in on a free plan: one monthly window.
    let team = app
        .reg
        .accounts
        .iter()
        .find(|a| a.title() == "team")
        .unwrap()
        .key();
    app.derived.logged_in.insert(team.clone());
    let acc = app
        .reg
        .accounts
        .iter_mut()
        .find(|a| a.key() == team)
        .unwrap();
    acc.meta.refresh.data = Some(crate::model::Snapshot::new(vec![crate::model::Window {
        kind: crate::model::WindowKind::Monthly,
        label: "month".into(),
        used_pct: 12.0,
        resets_at: Some(Utc::now() + Duration::days(20)),
        window_secs: Some(30 * 86_400),
    }]));
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics a monthly account {w}x{h}"), &text);
        assert!(
            text.contains(" CYCLE ") && !text.contains("WEEKLY"),
            "{text}"
        );
        let row = text.lines().find(|l| l.contains(" team ")).unwrap();
        assert!(row.contains("12% month"), "{w}x{h}: {row}");
        let row = text.lines().find(|l| l.contains(" work ")).unwrap();
        assert!(row.contains("38% week"), "{w}x{h}: {row}");
    }
}

#[test]
fn analytics_a_stale_account_shows_no_current_numbers() {
    let (_sb, mut app) = demo(false);
    // The side account's login expired: its last reading is from a cycle
    // that rolled over nine days ago.
    let acc = app
        .reg
        .accounts
        .iter_mut()
        .find(|a| a.title() == "side")
        .unwrap();
    let snap = acc.meta.refresh.data.as_mut().unwrap();
    for w in &mut snap.windows {
        w.resets_at = Some(Utc::now() - Duration::days(9));
    }
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics a stale account {w}x{h}"), &text);
        let row = text.lines().find(|l| l.contains(" side ")).unwrap();
        assert!(row.contains("stale"), "{w}x{h}: {row}");
        assert!(!row.contains('%') && !row.contains("2d"), "{w}x{h}: {row}");
    }
    // Its Limits card says so too, not the old percentages.
    pick(&mut app, "side");
    let text = screen(&mut app, 120, 40);
    show("analytics a stale account's summary", &text);
    let limits = text.find("Limits · all computers").unwrap();
    let card = &text[limits..];
    let card = &card[..card.find('╰').unwrap()];
    assert!(card.contains("stale") && !card.contains("100%"), "{text}");
    // A failed fetch is stale too.
    let acc = app
        .reg
        .accounts
        .iter_mut()
        .find(|a| a.title() == "work")
        .unwrap();
    acc.meta.refresh.error = Some("token expired".into());
    let text = screen(&mut app, 120, 40);
    let row = text.lines().find(|l| l.contains(" work ")).unwrap();
    assert!(row.contains("stale") && !row.contains("38%"), "{row}");
}

#[test]
fn analytics_a_stale_row_keeps_the_columns_of_the_overview() {
    let (_sb, mut app) = demo(false);
    let acc = app
        .reg
        .accounts
        .iter_mut()
        .find(|a| a.title() == "side")
        .unwrap();
    for w in &mut acc.meta.refresh.data.as_mut().unwrap().windows {
        w.resets_at = Some(Utc::now() - Duration::days(9));
    }
    on(&mut app, Tab::Usage);
    let mut narrow = false;
    for w in 84..=160 {
        let text = screen(&mut app, w, 40);
        let lines: Vec<&str> = text.lines().collect();
        let card = lines
            .iter()
            .position(|l| l.contains("% used · every account"))
            .unwrap();
        let row = |name: &str| {
            lines[card..]
                .iter()
                .find(|l| l.contains(&format!(" {name} ")))
                .unwrap()
                .to_string()
        };
        let (work, side) = (row("work"), row("side"));
        assert!(side.contains("stale"), "{w}: {side}");
        // The resets start in the same column on both rows: the marks of
        // the short form, or the columns' last digit.
        let at = |l: &str| match l.chars().position(|c| c == '▼') {
            Some(x) => x,
            None => l.trim_end_matches(['│', ' ']).chars().count(),
        };
        narrow |= !text.contains("AT END") && work.contains('▼');
        assert_eq!(at(&work), at(&side), "{w}\n{work}\n{side}");
    }
    assert!(narrow, "a width without the averages");
}

#[test]
fn analytics_summary_draws_in_a_sliver() {
    let (_sb, mut app) = demo(false);
    let scope = super::Scope::of(&app);
    for (w, h) in [(4, 20), (1, 30), (20, 3), (0, 0)] {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w.max(1), h.max(1))).unwrap();
        term.draw(|f| {
            super::summary::draw(f, ratatui::layout::Rect::new(0, 0, w, h), &app, &scope)
        })
        .unwrap();
    }
    let _ = &mut app;
}

#[test]
fn analytics_the_selector_scrolls_and_keeps_the_pick_in_view() {
    let (_sb, mut app) = demo(false);
    for i in 0..9 {
        crate::manage::create(crate::harness::Harness::Codex, &format!("extra-{i:02}")).unwrap();
    }
    app.reload();
    assert_eq!(app.reg.accounts.len(), 12);
    let (w, h) = (100, 30);
    let text = screen(&mut app, w, h);
    show("analytics 12 accounts 100x30", &text);
    // Four accounts and the Overview row; the rest scroll.
    assert!(text.contains("1–4 of 12"), "{text}");
    assert!(
        text.contains("Overview") && !text.contains("extra-08"),
        "{text}"
    );
    for _ in 0..12 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(app.row(), 12);
    let text = screen(&mut app, w, h);
    show("analytics 12 accounts, the last picked 100x30", &text);
    let picked = text.lines().find(|l| l.contains("▌●")).unwrap();
    assert!(picked.contains("extra-08"), "{text}");
    // The Overview row stays at the top while the accounts scroll.
    assert!(
        text.contains("Overview") && !text.contains(" work "),
        "{text}"
    );
    assert!(text.contains("9–12 of 12"), "{text}");
    // A taller page shows more of them, up to about 40% of it.
    let text = screen(&mut app, 120, 40);
    show("analytics 12 accounts 120x40", &text);
    assert!(text.contains("5–12 of 12"), "{text}");
    // A page tall enough shows them all.
    let text = screen(&mut app, 120, 60);
    assert!(!text.contains("of 12") && text.contains(" work "), "{text}");
}

#[test]
fn analytics_never_guesses_a_dollar_figure() {
    let (_sb, mut app) = demo(true);
    for tab in Tab::ALL {
        on(&mut app, tab);
        let text = screen(&mut app, 120, 40);
        show(&format!("analytics {tab:?} unpriced"), &text);
        if tab == Tab::Usage {
            continue;
        }
        assert!(
            text.contains("plus unpriced: grok-code-fast-2"),
            "{tab:?}\n{text}"
        );
    }
    // The priced part is shown as a floor, never as a whole or a guess.
    on(&mut app, Tab::Summary);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains("$162.29+") && text.contains("$716.03+"),
        "{text}"
    );
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("$716.03+"), "{text}");
    // Nothing priced at all: a `?`, still no number.
    let grok = super::data::sum(
        &[entry(
            Utc::now().date_naive(),
            "grok",
            "x",
            "grok-code-fast-2",
            "—",
            "—",
            10,
            None,
        )],
        |_| true,
    );
    assert_eq!(super::fmt::value(&grok, 8), "?");
    // A share of a value that is partly unknown would be a guess too.
    on(&mut app, Tab::Spaces);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains("SHARE OF TOKENS") && !text.contains("SHARE OF VALUE"),
        "{text}"
    );
    // The unpriced use is no account's: one account's value is whole.
    pick(&mut app, "work");
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("SHARE OF VALUE"), "{text}");
}

#[test]
fn analytics_unknown_accounts_say_whose_agent_and_come_last() {
    let (_sb, mut app) = demo(true);
    for (w, h) in [(120, 40), (160, 50)] {
        let text = screen(&mut app, w, h);
        show(&format!("analytics unknown account {w}x{h}"), &text);
        let at = |word: &str| text.lines().position(|l| l.contains(word)).unwrap();
        assert!(
            at("Grok Build · account unknown") > at("  team  "),
            "{text}"
        );
        assert!(
            text.contains("Account unknown: older conversations"),
            "{text}"
        );
        assert!(!text.contains("grok · unknown"), "{text}");
    }
}

#[test]
fn analytics_a_cycle_says_dash_for_unknown_and_zero_for_none() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    on(&mut app, Tab::Usage);
    // This computer used nothing in the cycle in progress, and the closed
    // ones could not be counted.
    if let Some(d) = &mut app.analytics.data {
        let rows = &mut d.history.get_mut("claude-1").unwrap().cycles;
        rows[0].tokens = Some(Default::default());
        rows[0].models.clear();
        for r in &mut rows[1..] {
            r.tokens = None;
            r.models.clear();
        }
    }
    let text = screen(&mut app, 160, 50);
    show("analytics cycles, zero and unknown", &text);
    let now = text
        .lines()
        .find(|l| l.contains("–now") && l.contains('⁝'))
        .unwrap();
    assert!(now.contains("    0   $0.00") && now.contains('–'), "{now}");
    // Unknown: a dash under each column, never $0.00.
    let past = text
        .lines()
        .find(|l| l.contains("planned") && l.contains('⁝'))
        .unwrap();
    assert!(
        past.contains("     –       –         –") && !past.contains("$0.00"),
        "{past}"
    );
}

#[test]
fn analytics_says_what_to_do_when_there_is_nothing_yet() {
    let (_sb, mut app) = demo(false);
    app.analytics.data = Some(data(Vec::new()));
    for tab in Tab::ALL {
        on(&mut app, tab);
        for (w, h) in SIZES {
            let text = screen(&mut app, w, h);
            show(&format!("analytics {tab:?} empty {w}x{h}"), &text);
            let want = match tab {
                Tab::Usage => "no readings",
                _ => "No token usage on this computer yet",
            };
            assert!(text.contains(want), "{tab:?} {w}x{h}\n{text}");
        }
    }
    // An account this computer never used says so, and where to look.
    crate::manage::create(crate::harness::Harness::Codex, "fresh").unwrap();
    app.reload();
    app.analytics.data = Some(data(usage(Utc::now().date_naive(), false)));
    pick(&mut app, "fresh");
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, 120, 40);
    show("analytics tokens, an unused account", &text);
    assert!(text.contains("No token usage on fresh"), "{text}");
    on(&mut app, Tab::Usage);
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, an account with no readings", &text);
    assert!(text.contains("No readings of fresh yet"), "{text}");
    assert!(text.contains("Settings › General"), "{text}");
    // Before the first load lands, the page says it is reading.
    app.analytics.data = None;
    app.analytics.loading = true;
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("Reading the agents' logs"), "{text}");
}

#[test]
fn analytics_keys_pick_on_every_tab_and_tab_switches_tabs() {
    let (_sb, mut app) = demo(false);
    assert_eq!((app.analytics.tab, app.row()), (Tab::Summary, 0));
    assert_eq!(app.selected_key(), None);
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.analytics.tab, Tab::Usage);
    key(&mut app, KeyCode::BackTab);
    key(&mut app, KeyCode::BackTab);
    assert_eq!(app.analytics.tab, Tab::Activity);
    // ↑↓ move the pick on every tab, and the tab follows it.
    for tab in Tab::ALL {
        on(&mut app, tab);
        key(&mut app, KeyCode::Down);
        assert_eq!(app.selected_key().as_deref(), Some("claude-1"), "{tab:?}");
        key(&mut app, KeyCode::Up);
        assert_eq!(app.selected_key(), None, "{tab:?}");
    }
    // A click on a tab picks it, and a click on a row picks the row.
    let _ = screen(&mut app, 120, 40);
    let click = |app: &mut App, x: u16, y: u16| {
        app.on_mouse(ratatui::crossterm::event::MouseEvent {
            kind: ratatui::crossterm::event::MouseEventKind::Down(
                ratatui::crossterm::event::MouseButton::Left,
            ),
            column: x,
            row: y,
            modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
        })
    };
    let find = |app: &App, want: fn(Option<Action>) -> bool| {
        (0..40)
            .flat_map(|y| (0..120).map(move |x| (x, y)))
            .find(|(x, y)| want(app.hits.at(*x, *y)))
            .expect("a target")
    };
    let (x, y) = find(&app, |a| matches!(a, Some(Action::AnalyticsTab(2))));
    click(&mut app, x, y);
    assert_eq!(app.analytics.tab, Tab::Tokens);
    let (x, y) = find(&app, |a| matches!(a, Some(Action::Row(2))));
    click(&mut app, x, y);
    assert_eq!(app.selected_key().as_deref(), Some("claude-2"));
    // On the Tokens tab, r is the range and g the grouping; one account
    // is split by model or space only.
    key(&mut app, KeyCode::Char('r'));
    assert!(app.busy.is_empty());
    assert_eq!(app.analytics.range, Range::Quarter);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Space);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Model);
    // Overview offers every grouping again. (Home picks the oldest day
    // here, so go up.)
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.row(), 0);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Account);
    let text = screen(&mut app, 120, 40);
    show("analytics tokens 90d by account", &text);
    assert!(text.contains("ACCOUNT") && text.contains("work"), "{text}");
    // The number keys still go to pages.
    key(&mut app, KeyCode::Char('1'));
    assert_eq!(app.page, Page::Overview);
    // Coming back reads again and keeps the tab.
    app.dispatch(Action::Go(Page::Analytics));
    assert_eq!(app.analytics.tab, Tab::Tokens);
}

#[test]
fn analytics_the_tokens_tab_picks_a_day_with_the_arrows() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Tokens);
    let today = app.analytics.data.as_ref().unwrap().today;
    let text = screen(&mut app, 120, 40);
    assert!(text.contains(&super::fmt::weekday(today)), "{text}");
    key(&mut app, KeyCode::Left);
    assert_eq!(app.analytics.pick, 1);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains(&super::fmt::weekday(today - Duration::days(1))),
        "{text}"
    );
    // A new range goes back to today.
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(
        (app.analytics.range, app.analytics.pick),
        (Range::Quarter, 0)
    );
}

#[test]
fn analytics_the_usage_chart_shows_drops_marks_and_the_pace() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics % usage, work {w}x{h}"), &text);
        // The axis, the marks of each kind, the pace, the latest reading.
        for word in [
            "100%",
            "50%",
            "0%",
            "▼",
            "▽",
            "~40% at reset",
            "latest",
            "38%",
        ] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        assert!(text.contains('\u{28c0}') || text.contains('⣀'), "{text}");
        assert_tidy(&text, "% usage");
    }
    let text = screen(&mut app, 160, 50);
    // The restored week: five restores, its rises add up past 100%.
    let week = text.lines().find(|l| l.contains("↺5")).unwrap();
    assert!(week.contains("398%") && week.contains("planned"), "{week}");
    // The early one, and the cycle in progress first.
    assert!(text.lines().any(|l| l.contains("early")), "{text}");
    let first = text
        .lines()
        .find(|l| {
            l.contains('⁝')
                && (l.contains("–now") || l.contains("planned"))
                && !l.contains(" work ")
        })
        .unwrap();
    assert!(first.contains("–now") && first.contains(" now"), "{first}");
    // The top model and its share; the dollars are per point gained.
    assert!(text.contains("opus-4-5 100%"), "{text}");
    assert!(
        text.contains("$ PER 1%") && text.contains("each point gained"),
        "{text}"
    );
    assert!(text.contains("past 100%"), "{text}");
}

#[test]
fn analytics_the_crosshair_walks_the_chart() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    let text = screen(&mut app, 160, 50);
    assert!(text.contains("latest"), "{text}");
    for _ in 0..30 {
        key(&mut app, KeyCode::Left);
    }
    assert_eq!(app.analytics.cursor, Some(30));
    let text = screen(&mut app, 160, 50);
    show("analytics % usage, crosshair moved 160x50", &text);
    let readout = text.lines().find(|l| l.contains("· cycle ")).unwrap();
    assert!(!readout.contains("latest"), "{readout}");
    // The cycle under the crosshair is marked in the table.
    let picked = text
        .lines()
        .filter(|l| l.contains("▌") && (l.contains("planned") || l.contains("early")))
        .count();
    assert_eq!(picked, 1, "{text}");
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, crosshair moved 120x40", &text);
    // Home goes to the left edge and stops there; End comes back to now.
    key(&mut app, KeyCode::Home);
    let reach = app.analytics.reach.get();
    assert_eq!(app.analytics.cursor, Some(reach));
    key(&mut app, KeyCode::Left);
    assert_eq!(app.analytics.cursor, Some(reach));
    key(&mut app, KeyCode::End);
    assert_eq!(app.analytics.cursor, Some(0));
    // A new range or a new pick starts without one.
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.analytics.cursor, None);
    key(&mut app, KeyCode::Left);
    key(&mut app, KeyCode::Down);
    assert_eq!(app.analytics.cursor, None);
    // On an account Home is the chart's; Overview has no crosshair.
    app.sel[Page::Analytics.index()] = 0;
    key(&mut app, KeyCode::Left);
    assert_eq!(app.analytics.cursor, None);
}

#[test]
fn analytics_l_signs_in_and_h_goes_back_on_the_chart_and_the_days() {
    for tab in [Tab::Usage, Tab::Tokens] {
        let (_sb, mut app) = demo(false);
        on(&mut app, tab);
        pick(&mut app, "work");
        // Neither letter walks the crosshair or the day.
        key(&mut app, KeyCode::Char('l'));
        assert_eq!((app.analytics.cursor, app.analytics.pick), (None, 0));
        // `l` is the account's sign-in: work is signed in, so it asks.
        assert!(
            matches!(&app.modal, Some(Modal::Confirm { title, .. }) if title.starts_with("Sign in")),
            "{tab:?}: {:?}",
            app.modal.is_some()
        );
        app.modal = None;
        // `h` goes back to the sidebar, as on every page.
        key(&mut app, KeyCode::Char('h'));
        assert_eq!(app.focus, Focus::Nav, "{tab:?}");
        assert_eq!((app.analytics.cursor, app.analytics.pick), (None, 0));
    }
}

#[test]
fn analytics_the_usage_range_is_a_week_to_every_reading() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    let rows = |text: &str| {
        text.lines()
            .filter(|l| l.contains('⁝'))
            .filter(|l| l.contains("–now") || l.contains("planned") || l.contains("early"))
            .count()
    };
    // 4w, then 12w, all, 1w.
    assert_eq!(app.analytics.period, Period::Month);
    key(&mut app, KeyCode::Char('r'));
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.analytics.period, Period::All);
    let text = screen(&mut app, 160, 50);
    show("analytics % usage, all readings", &text);
    // Every cycle, the oldest from before the first reading too.
    assert_eq!(rows(&text), 7, "{text}");
    assert!(text.contains("every reading"), "{text}");
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.analytics.period, Period::Week);
    let text = screen(&mut app, 160, 50);
    show("analytics % usage, one week", &text);
    assert!(rows(&text) <= 2 && text.contains("last week"), "{text}");
    // A click on a range picks it.
    let (x, y) = (0..50)
        .flat_map(|y| (0..160).map(move |x| (x, y)))
        .find(|(x, y)| matches!(app.hits.at(*x, *y), Some(Action::AnalyticsPeriod(1))))
        .unwrap();
    app.on_mouse(ratatui::crossterm::event::MouseEvent {
        kind: ratatui::crossterm::event::MouseEventKind::Down(
            ratatui::crossterm::event::MouseButton::Left,
        ),
        column: x,
        row: y,
        modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.analytics.period, Period::Month);
}

#[test]
fn analytics_one_reading_and_no_readings_still_draw() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    if let Some(d) = &mut app.analytics.data {
        let h = d.history.get_mut("claude-1").unwrap();
        let last = h.series.points.pop().unwrap();
        h.series.points = vec![last];
        h.series.events.clear();
        h.series.gaps.clear();
        h.cycles.truncate(1);
    }
    pick(&mut app, "work");
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics % usage, one reading {w}x{h}"), &text);
        assert!(text.contains("latest") && text.contains("38%"), "{text}");
        assert_tidy(&text, "one reading");
    }
    // The team account has none.
    pick(&mut app, "team");
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, no readings", &text);
    assert!(text.contains("No readings of team yet"), "{text}");
}

#[test]
fn analytics_the_usage_overview_puts_every_account_on_one_axis() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    let text = screen(&mut app, 160, 50);
    for word in [
        "PLANNED",
        "EARLY",
        "RESTORED",
        "AT END",
        "GAINED",
        "cycle average",
    ] {
        assert!(text.contains(word), "lacks {word}\n{text}");
    }
    let work = text
        .lines()
        .find(|l| l.contains(" work ") && l.contains("38%"))
        .unwrap();
    // Two rows each: the sparkline's second row has the agent's name.
    assert!(text.contains("Claude Code"), "{text}");
    let side = text
        .lines()
        .find(|l| l.contains(" side ") && l.contains("100%"))
        .unwrap();
    assert!(side.contains("100%"), "{side}");
    assert!(work.contains('5'), "{work}");
    // A click on an account's row picks it.
    let (x, y) = (0..50)
        .flat_map(|y| (0..160).map(move |x| (x, y)))
        .filter(|(_, y)| *y > 20)
        .find(|(x, y)| matches!(app.hits.at(*x, *y), Some(Action::AnalyticsAccount(2))))
        .unwrap();
    app.on_mouse(ratatui::crossterm::event::MouseEvent {
        kind: ratatui::crossterm::event::MouseEventKind::Down(
            ratatui::crossterm::event::MouseButton::Left,
        ),
        column: x,
        row: y,
        modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.selected_key().as_deref(), Some("claude-2"));
    // Its chart says it is used up, not a percent past full.
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, a used-up account", &text);
    assert!(
        text.contains("used up") && !text.contains("% at reset"),
        "{text}"
    );
    // Narrow: the resets fold into one column of marks.
    app.sel[Page::Analytics.index()] = 0;
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("RESETS") && text.contains("5▽"), "{text}");
}

// ------------------------------------------------------- review findings

#[test]
fn analytics_a_signed_out_account_has_no_period_on_this_computer() {
    let (_sb, app) = demo(false);
    let out = app
        .reg
        .accounts
        .iter()
        .find(|a| !app.derived.logged_in.contains(&a.key()))
        .expect("the demo has a signed-out account");
    assert!(super::selector::this_period(&app, out).is_none());
    let signed = app
        .reg
        .accounts
        .iter()
        .find(|a| a.key() == "claude-1")
        .expect("claude-1");
    assert!(super::selector::this_period(&app, signed).is_some());
}

#[test]
fn analytics_no_average_when_no_cycle_was_measured() {
    let (_sb, mut app) = demo(false);
    if let Some(d) = &mut app.analytics.data {
        let h = d.history.get_mut("claude-1").unwrap();
        for c in &mut h.cycles[1..] {
            c.used_at_end = None;
            c.readings = 0;
        }
    }
    on(&mut app, Tab::Usage);
    let text = screen(&mut app, 160, 50);
    show("analytics % usage, nothing measured", &text);
    let row = text
        .lines()
        .find(|l| l.contains(" work ") && l.contains("38%") && !l.contains('⁝'))
        .unwrap();
    let after_now = &row[row.find("38%").unwrap() + 3..];
    assert!(!after_now.contains('%') && after_now.contains('–'), "{row}");
}

#[test]
fn analytics_shows_a_cycle_within_one_day() {
    let (_sb, mut app) = demo(false);
    let now = Utc::now();
    let local_noon = now
        .with_timezone(&chrono::Local)
        .date_naive()
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(chrono::Local)
        .unwrap()
        .with_timezone(&Utc)
        - Duration::weeks(5);
    if let Some(d) = &mut app.analytics.data {
        let rows = &mut d.history.get_mut("claude-1").unwrap().cycles;
        let mut row = rows.last().unwrap().clone();
        row.start = local_noon - Duration::hours(2);
        row.end = Some(local_noon + Duration::hours(2));
        row.used_at_end = Some(30.0);
        row.end_kind = Some(ResetKind::Early);
        rows.push(row);
    }
    on(&mut app, Tab::Usage);
    app.analytics.period = Period::All;
    pick(&mut app, "work");
    key(&mut app, KeyCode::PageDown);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.lines()
            .any(|line| line.contains("30%") && line.contains("early")),
        "{text}"
    );
}

#[test]
fn analytics_the_cycles_scroll_with_page_keys() {
    let (_sb, mut app) = demo(false);
    // Twenty more weeks of history than the list can show.
    if let Some(d) = &mut app.analytics.data {
        let rows = &mut d.history.get_mut("claude-1").unwrap().cycles;
        let oldest = rows.last().unwrap().clone();
        for i in 1..=20 {
            let mut row = oldest.clone();
            let end = oldest.start - Duration::weeks(i - 1);
            row.start = end - Duration::weeks(1);
            row.end = Some(end);
            row.used_at_end = Some(50.0);
            rows.push(row);
        }
    }
    on(&mut app, Tab::Usage);
    app.analytics.period = Period::All;
    pick(&mut app, "work");
    let text = screen(&mut app, 120, 40);
    let table = |text: &str| text[text.find("Cycles, newest first").unwrap()..].to_string();
    assert!(table(&text).contains("–now"), "{text}");
    key(&mut app, KeyCode::PageDown);
    assert_eq!(app.analytics.cycles, 8);
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, cycles scrolled", &text);
    assert!(
        !table(&text).contains("–now") && text.contains("9–"),
        "{text}"
    );
    // Picking another account starts its list from the top.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.analytics.cycles, 0);
}

#[test]
fn analytics_the_wheel_moves_the_pick_only_over_the_selector() {
    use ratatui::crossterm::event::{KeyModifiers, MouseEvent, MouseEventKind};
    let (_sb, mut app) = demo(false);
    let wheel = |app: &mut App, row: u16| {
        app.on_mouse(MouseEvent {
            kind: MouseEventKind::ScrollDown,
            column: 60,
            row,
            modifiers: KeyModifiers::NONE,
        })
    };
    let at_row =
        |text: &str, word: &str| text.lines().position(|l| l.contains(word)).unwrap() as u16;
    for tab in [Tab::Tokens, Tab::Activity] {
        on(&mut app, tab);
        let text = screen(&mut app, 120, 40);
        // Under the tabs: nothing to scroll, so nothing moves.
        wheel(&mut app, 35);
        assert_eq!(app.row(), 0, "{tab:?}");
        // Over the selector: the pick moves.
        wheel(&mut app, at_row(&text, "▌  Overview"));
        assert_eq!(app.row(), 1, "{tab:?}");
        app.sel[Page::Analytics.index()] = 0;
    }
    // On Spaces the wheel and the page keys scroll the folders.
    on(&mut app, Tab::Spaces);
    let _ = screen(&mut app, 120, 40);
    wheel(&mut app, 35);
    assert_eq!((app.row(), app.analytics.scroll), (0, 1));
    key(&mut app, KeyCode::PageDown);
    assert_eq!(app.analytics.scroll, super::folders_len(&app) - 1);
    // A new pick starts its folders from the top.
    key(&mut app, KeyCode::Down);
    assert_eq!(app.analytics.scroll, 0);
    // Over the accounts of % usage for Overview the wheel scrolls them; the
    // pick stays on Overview.
    app.sel[Page::Analytics.index()] = 0;
    on(&mut app, Tab::Usage);
    let _ = screen(&mut app, 120, 30);
    let (x, y) = (0..30)
        .flat_map(|y| (0..120).map(move |x| (x, y)))
        .find(|&(x, y)| matches!(app.hits.at(x, y), Some(Action::AnalyticsAccount(_))))
        .unwrap();
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!((app.row(), app.analytics.cycles), (0, 1));
}

#[test]
fn analytics_a_short_screen_still_holds_the_page() {
    let (_sb, mut app) = demo(true);
    for tab in Tab::ALL {
        on(&mut app, tab);
        for row in [0, 1] {
            app.sel[Page::Analytics.index()] = row;
            let text = screen(&mut app, 84, 22);
            show(&format!("analytics {tab:?} row {row} 84x22"), &text);
            assert!(
                text.contains("Overview") && text.contains("Summary"),
                "{text}"
            );
            assert_tidy(&text, &format!("{tab:?} 84x22"));
        }
    }
}

#[test]
fn analytics_a_usage_refresh_reads_the_page_again() {
    let (_sb, mut app) = demo(false);
    app.analytics.data = None;
    app.on_msg(crate::tui::app::Msg::Refreshed {
        key: "claude-1".into(),
        error: None,
    });
    assert!(app.analytics.data.is_some());
    // The loop wakes often while the logs are read, so the result shows at
    // once; at rest it sleeps a second.
    assert_eq!(app.poll_ms(), 1000);
    app.analytics.loading = true;
    assert_eq!(app.poll_ms(), 100);
}

#[test]
fn analytics_a_short_screen_keeps_three_cycles_under_the_chart() {
    let (_sb, mut app) = demo(true);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    let (mut both, mut tight) = (false, false);
    for h in 28..=46 {
        let text = screen(&mut app, 120, h);
        let lines: Vec<&str> = text.lines().collect();
        let chart = lines.iter().position(|l| l.contains("╭ % used")).unwrap();
        let Some(cycles) = lines.iter().position(|l| l.contains("╭ Cycles")) else {
            // Once both fit, a taller screen never drops the cycles.
            assert!(!both, "{h}: the cycles went\n{text}");
            continue;
        };
        both = true;
        let inside = cycles - chart - 2;
        assert!(inside >= 10, "{h}: the chart has {inside} rows\n{text}");
        tight |= inside == 10;
        let rows = lines[cycles..]
            .iter()
            .take_while(|l| !l.contains('╰'))
            .filter(|l| l.contains('⁝'))
            .count();
        assert!(rows >= 3, "{h}: {rows} cycles\n{text}");
    }
    assert!(
        both && tight,
        "a screen short enough for the smallest chart"
    );
}
