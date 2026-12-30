//! Every tab drawn into a text buffer with made-up data, at the sizes the
//! page has to work at, and the keys that move around it. Print the screens
//! with `CSWAP_SHOW=1 cargo test analytics -- --nocapture`.

use chrono::{Duration, NaiveDate, Utc};
use ratatui::crossterm::event::KeyCode;
use std::collections::HashMap;

use super::data::{CycleRow, Data, ModelShare, QuotaHistory, ResetKind, Series, Usage};
use super::{rows, Choice, GroupBy, Tab};
use crate::model::Window;
use crate::tui::app::{Action, App, Focus, Modal, Page};
use crate::tui::tests::{app, key, screen, show};
use crate::usage::cycles::{current_cycle_start, cycles};
use crate::usage::ledger::{Entry, Totals};
use crate::usage::resets;
use crate::usage::samples::{Sample, SampleSource, SampleWindow, WindowId};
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
        totals: Totals::made_up(
            model,
            Tokens {
                input: tokens / 50,
                output: tokens / 25,
                cache_read: tokens - tokens / 50 - tokens / 25 - tokens / 20,
                cache_write_5m: tokens / 20,
                reasoning: tokens / 100,
                ..Tokens::default()
            },
            dollars,
        ),
    }
}

/// A year of made-up use: Opus most days on the work account, Sonnet on
/// the side account, Codex now and then; some of it outside herdr.
pub(super) fn usage(today: NaiveDate, unpriced: bool) -> Vec<Entry> {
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

/// One made-up window: how many hours it ran, where it ended, the restores
/// and partial resets in it as (fraction of the window, before, after), each
/// of which cuts it in two cycles, whether it ended early, and a stretch with
/// no readings, as fractions of the window.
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
/// one given back five times, so six cycles, one with half a day unread; then
/// the cycle in progress at 38%. Twelve cycles in all.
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
        // Four hours with no reading before the last one.
        gap: Some((0.795, 0.82)),
        ..spec(168, 100.0)
    },
    Spec {
        gap: Some((0.40, 0.47)),
        ..spec(168, 77.0)
    },
    spec(168, 38.0),
];

/// The side account: two closed weeks, one given back a part halfway, now
/// used up. Four cycles in all.
const SIDE: [Spec; 3] = [
    spec(168, 70.0),
    Spec {
        restores: &[(0.5, 80.0, 20.0)],
        ..spec(168, 55.0)
    },
    spec(168, 100.0),
];

/// Readings every half hour, window after window, the last one running to
/// the deadline of `w`.
fn readings(specs: &[Spec], w: &Window) -> Vec<Sample> {
    let now = Utc::now();
    let deadline = w.resets_at.unwrap();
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
    let week = Duration::weeks(1);
    let id = window_id(w);
    let sample = |t, used_pct, resets_at| Sample {
        t,
        source: SampleSource::Background,
        spare_count: None,
        spare_expiries: vec![],
        spare_no_expiry: 0,
        also_observed_by: Vec::new(),
        preferred_quota_group: None,
        windows: vec![SampleWindow {
            id: id.clone(),
            used_pct,
            resets_at: Some(resets_at),
            window_secs: Some(week.num_seconds()),
        }],
        credits: None,
    };
    // One reading of the week before the first one, so its reset is seen. It
    // has no length, so that week is no cycle.
    let mut samples = vec![sample(bounds[0].0 - step, 50.0, bounds[0].0)];
    samples[0].windows[0].window_secs = None;
    for (spec, &(start, end)) in specs.iter().zip(&bounds) {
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
        let restores: Vec<(usize, f64, f64)> = spec
            .restores
            .iter()
            .map(|&(frac, before, after)| (times.partition_point(|t| *t < at(frac)), before, after))
            .collect();
        let mut values = vec![0.0; times.len()];
        let mut from = 0;
        let mut low = 0.5;
        for seg in 0..=restores.len() {
            let (to, high) = restores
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
            if let Some(&(k, before, after)) = restores.get(seg) {
                if k > 0 && k < times.len() {
                    values[k - 1] = before;
                }
                low = after;
            }
            from = to;
        }
        // An early reset comes before the deadline the readings gave.
        let due = if spec.early { start + week } else { end };
        samples.extend(
            times
                .into_iter()
                .zip(values)
                .map(|(t, used)| sample(t, used, due)),
        );
    }
    samples
}

fn window_id(w: &Window) -> WindowId {
    WindowId {
        kind: w.kind,
        label: w.label.clone(),
        quota_group: None,
    }
}

/// What the load finds in the readings: the resets and the rows.
fn history(
    key: &str,
    samples: &[Sample],
    w: &Window,
    read_at: chrono::DateTime<Utc>,
    entries: &[Entry],
) -> QuotaHistory {
    let now = Utc::now();
    let id = window_id(w);
    let trend = resets::trend(samples, &id, &crate::store::Settings::default());
    let live = w.began(now);
    let cycles = cycles(&id, &trend, live);
    let start = current_cycle_start(&cycles, live.unwrap()).unwrap();
    let projection = start.lands(w, read_at);
    let mut rows = rows::rows(&cycles, &trend.points, key, None, now);
    for row in &mut rows {
        use_in(row, key, entries);
    }
    QuotaHistory {
        series: Series {
            window: id,
            points: trend.points,
            gaps: trend.gaps,
            events: trend.events,
            deadline: w.resets_at,
            projection,
        },
        cycles: rows,
    }
}

/// Give a cycle the fixture's usage, which has whole days only.
fn use_in(row: &mut CycleRow, key: &str, entries: &[Entry]) {
    let first = super::fmt::local_day(row.start);
    let end = row.end.map(super::fmt::local_day);
    let keep = |e: &Entry| e.account == key && e.day >= first && end.is_none_or(|end| e.day < end);
    row.tokens = Some(super::data::sum(entries, keep));
    row.models = super::data::groups(entries, GroupBy::Model, keep)
        .into_iter()
        .map(|(model, value)| ModelShare {
            model,
            tokens: value.tokens,
            value,
        })
        .collect();
}

fn data(entries: Vec<Entry>) -> Data {
    let now = Utc::now();
    Data {
        loaded_at: now,
        today: now.with_timezone(&chrono::Local).date_naive(),
        usage: Ok(Usage {
            entries,
            skipped: 0,
            ..Usage::default()
        }),
        unread: HashMap::new(),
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
        let samples = readings(specs, w);
        let h = history(
            key,
            &samples,
            w,
            acc.snapshot().unwrap().fetched_at,
            &entries,
        );
        d.history.insert(key.to_string(), h);
    }
}

/// The demo accounts with made-up analytics, on the Analytics page.
pub(super) fn demo(unpriced: bool) -> (crate::testutil::Sandbox, App) {
    let sb = crate::testutil::Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Analytics));
    let today = Utc::now().with_timezone(&chrono::Local).date_naive();
    let mut d = data(usage(today, unpriced));
    with_history(&app, &mut d);
    app.analytics.data = Some(d);
    (sb, app)
}

pub(super) fn on(app: &mut App, tab: Tab) {
    app.dispatch(Action::AnalyticsTab(tab.index()));
}

/// Pick an account in the selector, by name.
pub(super) fn pick(app: &mut App, name: &str) {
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
            "LIMIT",
            "RESETS",
            "AT RESET",
            "TOKENS",
            "VALUE",
            "Summary",
            "Tokens",
            "last 30 days",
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
    assert!(text.contains("WEEKLY LIMIT"), "{text}");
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
                "last 30 days",
            ],
        ),
        (Tab::Tokens, &["7d", "30d", "3mo", "account", "agent", "▲"]),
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
    key(&mut app, KeyCode::Char('g'));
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
    app.derive_lists();
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics a monthly account {w}x{h}"), &text);
        assert!(
            text.contains(" LIMIT ") && !text.contains("WEEKLY"),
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
    app.derive_lists();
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
    app.derive_lists();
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
    app.derive_lists();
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
        // The pace lands on the marks' column when there is no AT END.
        let at = |l: &str| match l.chars().position(|c| c == 'W') {
            Some(x) => x,
            None => l.trim_end_matches(['│', ' ']).chars().count(),
        };
        narrow |= !text.contains("AT END") && work.contains('W');
        assert_eq!(at(&work), at(&side), "{w}\n{work}\n{side}");
    }
    assert!(narrow, "a width without the averages");
}

#[test]
fn analytics_summary_draws_in_a_sliver() {
    let (_sb, mut app) = demo(false);
    let scope = super::Scope::of(&app);
    let span = super::shown(&app).unwrap();
    for (w, h) in [(4, 20), (1, 30), (20, 3), (0, 0)] {
        let mut term =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(w.max(1), h.max(1))).unwrap();
        term.draw(|f| {
            super::summary::draw(
                f,
                ratatui::layout::Rect::new(0, 0, w, h),
                &app,
                &scope,
                &span,
            )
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
fn analytics_names_the_models_priced_by_models_dev() {
    let (_sb, mut app) = demo(true);
    let usage = app.analytics.data.as_mut().unwrap().usage.as_mut().unwrap();
    for e in &mut usage.entries {
        if e.model.starts_with("gpt-") {
            e.totals.models_dev_models = vec!["gpt-6.3-astra".into()];
        }
    }
    for tab in Tab::usage_tabs().filter(|tab| *tab != Tab::Usage) {
        on(&mut app, tab);
        let text = screen(&mut app, 160, 50);
        show(&format!("analytics {tab:?} models.dev"), &text);
        assert!(
            text.contains("plus unpriced: grok-code-fast-2 · models.dev price: gpt-6.3-astra"),
            "{tab:?}\n{text}"
        );
    }
}

#[test]
fn analytics_never_guesses_a_dollar_figure() {
    let (_sb, mut app) = demo(true);
    for tab in Tab::usage_tabs() {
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
        text.contains("$716.03+") && text.contains("$23.86+"),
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
fn analytics_the_cycle_table_has_the_cache_share_after_the_value() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    on(&mut app, Tab::Summary);
    let text = screen(&mut app, 160, 50);
    assert!(text.contains("VALUE  CACHE  $ PER 1%"), "{text}");
    // The fixture reads 89% of its tokens from the cache, of the 96% it sent.
    let now = text.lines().find(|l| l.contains(" now  ")).unwrap();
    assert!(now.contains(" 92.7% "), "{now}");
    assert!(text.contains("from cache"), "{text}");
    // A screen of 120 columns still has it, for one account and for all.
    for row in [1, 0] {
        app.sel[Page::Analytics.index()] = row;
        let text = screen(&mut app, 120, 40);
        show(&format!("analytics cache share, row {row} 120x40"), &text);
        assert!(text.contains("VALUE  CACHE"), "{text}");
        assert!(text.contains(" 92.7% "), "{text}");
    }
}

/// The inside of the card that splits the span by kind of token.
fn kinds_card(text: &str) -> Vec<&str> {
    let mut lines = text
        .lines()
        .skip_while(|l| !l.contains("KIND") || !l.contains("SHARE"));
    let mut out = vec![lines.next().unwrap_or_default()];
    out.extend(lines.take(5));
    out
}

#[test]
fn analytics_the_tokens_tab_splits_the_span_by_kind() {
    let (_sb, mut app) = demo(true);
    on(&mut app, Tab::Tokens);
    for (w, h) in [(120, 46), (160, 50), (100, 56)] {
        for group in [GroupBy::Model, GroupBy::Kind] {
            app.analytics.group = group;
            let text = screen(&mut app, w, h);
            show(&format!("analytics Tokens card {group:?} {w}x{h}"), &text);
            let card = kinds_card(&text);
            let names = ["cache read", "cache write", "new input", "output"];
            for (line, name) in card[1..].iter().zip(names) {
                assert!(line.contains(name) && line.contains('%'), "{w}x{h}\n{text}");
                // A model with no price used some of every kind.
                assert!(line.contains('+'), "{w}x{h} {name}\n{text}");
            }
            let reasoning = card[5].contains("of which 5.8M reasoning");
            assert!(reasoning, "{w}x{h}\n{text}");
            assert!(!text.contains("and 2 more"), "{w}x{h}\n{text}");
            assert!(text.contains('▲'), "the chart keeps its room\n{text}");
            assert_tidy(&text, "the card of the kinds");
        }
    }
    // A shorter one leaves the reasoning out, and the card by kind too.
    for (group, has_card) in [(GroupBy::Model, true), (GroupBy::Kind, false)] {
        app.analytics.group = group;
        let text = screen(&mut app, 120, 40);
        assert_eq!(text.contains("SHARE"), has_card, "{text}");
        assert!(!text.contains("reasoning"), "{text}");
        assert!(!text.contains(" more "), "{text}");
    }
    // No room for the card: the group says it, on the chart and in the strip.
    let text = screen(&mut app, 100, 30);
    show("analytics Tokens by kind 100x30", &text);
    assert!(!text.contains("KIND"), "{text}");
    assert!(text.contains("● cache read"), "{text}");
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
        .find(|l| l.contains(" now ") && l.contains('⁝') && l.contains("│ │"))
        .unwrap();
    assert!(now.contains("    0   $0.00") && now.contains('–'), "{now}");
    // Unknown: a dash under each column, never $0.00.
    let past = text
        .lines()
        .find(|l| l.contains("weekly") && l.contains('⁝'))
        .unwrap();
    assert!(
        past.contains("     –       –      –         –") && !past.contains("$0.00"),
        "{past}"
    );
}

#[test]
fn analytics_says_what_to_do_when_there_is_nothing_yet() {
    let (_sb, mut app) = demo(false);
    app.analytics.data = Some(data(Vec::new()));
    for tab in Tab::usage_tabs() {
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
    assert_eq!(app.analytics.tab, Tab::GlobalResets);
    key(&mut app, KeyCode::BackTab);
    assert_eq!(app.analytics.tab, Tab::Activity);
    // ↑↓ move the pick on every tab, and the tab follows it.
    for tab in Tab::usage_tabs() {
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
    // is split by model, space or kind only.
    key(&mut app, KeyCode::Char('r'));
    assert!(app.busy.is_empty());
    assert_eq!(app.analytics.view, Choice::Quarter.view());
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Space);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Kind);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Model);
    // Overview offers every grouping again.
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.row(), 0);
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Account);
    let text = screen(&mut app, 120, 40);
    show("analytics tokens 3mo by account", &text);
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
    key(&mut app, KeyCode::Char(','));
    assert_eq!(app.analytics.pick, 1);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains(&super::fmt::weekday(today - Duration::days(1))),
        "{text}"
    );
    // A new range goes back to today.
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(
        (&app.analytics.view, app.analytics.pick),
        (&Choice::Quarter.view(), 0)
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
            "W",
            "G",
            "B",
            "80%",
            "~40% at reset",
            "latest",
            "38%",
        ] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        assert!(text.contains('▅') && text.contains('╌'), "{text}");
        assert_tidy(&text, "% usage");
    }
    let text = screen(&mut app, 160, 50);
    // The cycle in progress first.
    let first = text
        .lines()
        .find(|l| {
            l.contains('⁝')
                && (l.contains(" now ") || l.contains("weekly"))
                && !l.contains(" work ")
        })
        .unwrap();
    assert_eq!(first.matches(" now ").count(), 2, "{first}");
    // The top model and its share; the dollars are per point gained.
    assert!(text.contains("Opus 4.5 100%"), "{text}");
    assert!(
        text.contains("$ PER 1%") && text.contains("GAINED"),
        "{text}"
    );
}

#[test]
fn analytics_every_reset_ends_a_row_of_the_table() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    // The week given back five times is six cycles, after the early one.
    let ended: Vec<_> = super::cycle_rows(&app)
        .iter()
        .map(|l| l.row.end_kind)
        .collect();
    use ResetKind::{Early, Partial, Planned, Restored, Unclear};
    let week = [
        Planned, Unclear, Partial, Restored, Partial, Restored, Early,
    ];
    assert_eq!(ended[2..9], week.map(Some));
    assert!(super::cycle_rows(&app)
        .iter()
        .all(|l| l.row.gained <= 100.0));
    let first = screen(&mut app, 160, 50);
    key(&mut app, KeyCode::PageDown);
    let text = first + &screen(&mut app, 160, 50);
    show("analytics, the week of five restores", &text);
    for word in ["weekly", "global", "banked", "partial", "reset"] {
        assert!(text.contains(&format!("%  {word} ")), "{word}\n{text}");
    }
    assert!(!text.contains(" ↺"), "no counts of restores\n{text}");
}

/// The demo, with the side account's week given back on its third day and
/// `used` percent used again since: it is the fourth day now. The readings are
/// on disk, as the sampler leaves them.
pub(super) fn side_given_back(used: f64) -> (crate::testutil::Sandbox, App, Window) {
    side_with_restore(used, &[(3.0 / 7.0, 85.0, 0.0)])
}

fn side_with_restore(
    used: f64,
    restores: &'static [(f64, f64, f64)],
) -> (crate::testutil::Sandbox, App, Window) {
    let specs = [
        spec(168, 90.0),
        Spec {
            restores,
            ..spec(168, used)
        },
    ];
    let (sb, mut app) = demo(false);
    let mut acc = app.reg.get("claude-2").unwrap().clone();
    let mut snapshot = acc.snapshot().unwrap().clone();
    let w = {
        let id = window_id(super::data::followed(&snapshot).unwrap());
        let week = snapshot.windows.iter_mut().find(|w| window_id(w) == id);
        let week = week.unwrap();
        week.used_pct = used;
        week.clone()
    };
    let read_at = snapshot.fetched_at;
    acc.update(|m| m.refresh.data = Some(snapshot)).unwrap();
    let samples = readings(&specs, &w);
    crate::usage::samples::write(&acc, samples.clone(), Utc::now(), 30).unwrap();
    app.reload();
    let d = app.analytics.data.as_mut().unwrap();
    let h = history("claude-2", &samples, &w, read_at, &[]);
    d.history.insert("claude-2".into(), h);
    (sb, app, w)
}

fn side_row(text: &str) -> &str {
    text.lines()
        .find(|l| l.contains("● side") && l.contains("2d"))
        .unwrap_or_else(|| panic!("no side account\n{text}"))
}

#[test]
fn analytics_at_reset_and_the_pace_count_from_a_restore_within_the_week() {
    let (_sb, mut app, w) = side_given_back(20.0);
    let acc = app.reg.get("claude-2").unwrap().clone();
    let read_at = acc.snapshot().unwrap().fetched_at;
    let open = super::cycle_rows(&app)
        .iter()
        .find(|l| l.account == "claude-2")
        .unwrap()
        .row
        .clone();
    let monday = w.began(read_at).unwrap() + Duration::days(3);
    assert!(
        (open.start - monday).abs() <= Duration::minutes(30),
        "{open:?}"
    );
    // What the pages count from is the start of the row in the table.
    let start = app.cycle_starts.of(&acc, &w, Utc::now()).unwrap();
    let counted = (start.reset, start.at, start.left_over);
    assert_eq!(counted, (Some(open.start), open.start, open.left_over));
    let days = |a: chrono::DateTime<Utc>, b: chrono::DateTime<Utc>| {
        (b - a).num_seconds() as f64 / 86_400.0
    };
    let reset = w.resets_at.unwrap();
    let lands = 20.0 * days(open.start, reset) / days(open.start, read_at);
    let by_the_week = 20.0 * 7.0 / days(w.began(read_at).unwrap(), read_at);
    assert!(lands > by_the_week + 20.0, "{lands} {by_the_week}");

    pick(&mut app, "side");
    on(&mut app, Tab::Usage);
    app.analytics.set_view(Choice::Week.view());
    let text = screen(&mut app, 160, 50);
    show("analytics, a week given back on its third day", &text);
    assert!(
        side_row(&text).contains(&format!("~{lands:.0}%")),
        "{lands}\n{text}"
    );
    assert!(
        text.contains(&format!("~{lands:.0}% at reset")),
        "{lands}\n{text}"
    );

    // Given back again since the page read its data. The new cycle is too
    // young for a pace, and what this computer used in it is not read yet.
    let mut acc = acc;
    let mut snapshot = acc.snapshot().unwrap().clone();
    snapshot.fetched_at = Utc::now();
    for w in &mut snapshot.windows {
        w.used_pct = 1.0;
    }
    acc.update(|m| m.refresh.data = Some(snapshot)).unwrap();
    app.reload();
    let text = screen(&mut app, 160, 50);
    let row = side_row(&text);
    assert!(!row.contains('~') && row.contains("1%"), "{row}");
    let acc = app.reg.get("claude-2").unwrap();
    assert_eq!(super::selector::this_period(&app, acc), None);
}

#[test]
fn analytics_a_reset_found_after_the_load_does_not_show_the_old_cycles_tokens() {
    // The vendor reset the week early a minute before the page read its data,
    // and the fetch that shows it came only after.
    let (_sb, mut app) = demo(false);
    let acc = app.reg.get("claude-2").unwrap().clone();
    assert!(super::selector::this_period(&app, &acc).unwrap().tokens > 0);
    let loaded_at = app.analytics.data.as_ref().unwrap().loaded_at;
    let anchor = loaded_at - Duration::minutes(1);
    let mut snapshot = acc.snapshot().unwrap().clone();
    snapshot.fetched_at = loaded_at - Duration::minutes(10);
    let before = Sample::from_snapshot(&snapshot, SampleSource::Background);
    crate::usage::samples::write(&acc, [before], Utc::now(), 30).unwrap();
    snapshot.fetched_at = Utc::now();
    for w in &mut snapshot.windows {
        w.used_pct = 1.0;
        w.resets_at = Some(anchor + Duration::seconds(w.window_secs.unwrap()));
    }
    let mut acc = acc;
    acc.update(|m| m.refresh.data = Some(snapshot)).unwrap();
    app.reload();
    let acc = app.reg.get("claude-2").unwrap();
    let w = super::data::current_window(acc, Utc::now()).unwrap();
    let start = app.cycle_starts.of(acc, w, Utc::now()).unwrap();
    assert!(start.at < loaded_at, "{start:?}");
    assert_eq!(super::selector::this_period(&app, acc), None);
}

#[test]
fn every_page_counts_the_pace_from_the_latest_reset_of_any_kind() {
    use crate::tui::theme::{BAR_FULL, BAR_PACE};
    // 40% in a day, since it was given back: it runs out long before the
    // reset. Over the four days of the week it would last.
    let (_sb, mut app, w) = side_given_back(40.0);
    let now = Utc::now();
    let acc = app.reg.get("claude-2").unwrap().clone();
    let even = crate::tui::pages::even_pace(&app, &acc, &w, now).unwrap();
    let passed = (now - w.began(now).unwrap()).num_seconds() as f64 / 604_800.0 * 100.0;
    assert!(even < 30.0 && passed > 50.0, "{even} {passed}");

    // The mark of the first bar on a line, as a percent of its width.
    let mark = |line: &str| {
        let bar: Vec<String> = line
            .chars()
            .map(String::from)
            .skip_while(|c| c != BAR_FULL && c != BAR_PACE)
            .take_while(|c| c == BAR_FULL || c == BAR_PACE)
            .collect();
        let at = bar.iter().position(|c| c == BAR_PACE).expect("a mark");
        (
            at as f64 / bar.len() as f64 * 100.0,
            100.0 / bar.len() as f64,
        )
    };
    for page in [Page::Overview, Page::Usage, Page::Resets] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 160, 50);
        show("the pace since the latest reset", &text);
        let row = text
            .lines()
            .find(|l| l.contains("side") && l.contains("40%"))
            .unwrap_or_else(|| panic!("no side account\n{text}"));
        let (at, cell) = mark(row);
        assert!(at <= even && even < at + cell + 0.1, "{even} {row}");
        assert_eq!(text.contains("runs out"), page == Page::Usage, "{text}");
    }
    // The limits of the Summary tab, and the selector above them.
    app.dispatch(Action::Go(Page::Analytics));
    pick(&mut app, "side");
    on(&mut app, Tab::Summary);
    let text = screen(&mut app, 160, 50);
    show("analytics, runs out early", &text);
    assert!(side_row(&text).contains("runs out"), "{text}");
    assert!(text.contains(" early"), "{text}");
    let (_, limits) = text.split_once("Limits · all computers").unwrap();
    let row = limits.lines().find(|l| l.contains("40%")).unwrap();
    let (at, cell) = mark(row);
    assert!(at <= even && even < at + cell + 0.1, "{even} {row}");
}

#[test]
fn expected_marker_keeps_the_partial_reset_floor() {
    use crate::global::{zone::FORMAT, Audience, Book};
    let (_sb, mut app, w) = side_with_restore(60., &[(3. / 7., 90., 50.)]);
    let now = Utc::now();
    let entry = Book::save(
        None,
        crate::harness::Harness::Claude,
        &(now + Duration::hours(44)).format(FORMAT).to_string(),
        "UTC",
        None,
        Audience::All,
    )
    .unwrap();
    app.reload();
    let acc = app.reg.get("claude-2").unwrap();
    let start = app.cycle_starts.of(acc, &w, now).unwrap();
    assert_eq!(start.left_over, 50.);
    let fraction = (now - start.at).as_seconds_f64() / (entry.expected - start.at).as_seconds_f64();
    let marker = crate::tui::pages::even_pace(&app, acc, &w, now).unwrap();
    assert!((marker - (50. + 50. * fraction)).abs() < 0.001, "{marker}");
}

#[test]
fn selected_announcement_changes_live_pace_on_every_page_and_lapses() {
    use crate::global::{zone::FORMAT, Audience, Book, Target};
    let (_sb, mut app, w) = side_given_back(40.);
    let acc = app.reg.get("claude-2").unwrap().clone();
    let now = Utc::now();
    let start = app.cycle_starts.of(&acc, &w, now).unwrap();
    let original = super::selector::projection(&app, &acc, &w, now).unwrap();
    assert!(original > 100.);
    let entry = Book::save(
        None,
        acc.harness,
        &(now + Duration::hours(8)).format(FORMAT).to_string(),
        "UTC",
        Some("estimate".into()),
        Audience::Only(vec![Target::of(&acc)]),
    )
    .unwrap();
    app.reload();
    assert_eq!(app.cycle_starts.of(&acc, &w, now), Some(start));
    let goal = super::selector::projection(&app, &acc, &w, now).unwrap();
    assert!((40.0..60.).contains(&goal), "{goal}");
    let marker = crate::tui::pages::even_pace(&app, &acc, &w, now).unwrap();
    let fraction = (now - start.at).as_seconds_f64() / (entry.expected - start.at).as_seconds_f64();
    assert!((marker - 100. * fraction).abs() < 0.001, "{marker}");
    let reading = acc.snapshot().unwrap().fetched_at;
    assert_eq!(
        super::selector::projection(&app, &acc, &w, entry.expected),
        start.lands(&w, reading)
    );
    for page in [Page::Usage, Page::Resets, Page::Analytics] {
        app.dispatch(Action::Go(page));
        if page == Page::Analytics {
            pick(&mut app, "side");
            on(&mut app, Tab::Usage);
            app.analytics.set_view(Choice::Cycle.view());
        }
        let text = screen(&mut app, 160, 50);
        let row = text
            .lines()
            .find(|l| l.contains("● side") && l.contains("~7h"))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(!row.contains("runs out"));
        if page == Page::Analytics {
            assert!(
                row.contains(&format!("~{goal:.0}%"))
                    && text.contains(&format!("~{goal:.0}% at reset")),
                "{text}"
            );
        } else {
            assert_eq!(row.matches('~').count(), 2, "{text}");
            let date = crate::model::landing(entry.expected, app.settings.clock_24h);
            assert!(row.contains(&format!("~{date}")), "{row}");
        }
    }
}

#[test]
fn analytics_a_reset_after_a_long_gap_says_why_its_kind_is_not_known() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    on(&mut app, Tab::Usage);
    app.analytics.set_view(Choice::Month.view());
    // Wherever the crosshair meets it.
    let found = (0..150).find_map(|column| {
        app.analytics.cursor = Some(column);
        let text = screen(&mut app, 160, 50);
        text.contains("R reset 99% → 58%").then_some(text)
    });
    let text = found.expect("a column with the reset");
    show("analytics, a reset of a kind that is not known", &text);
    assert!(
        text.contains("58% · kind not known · no reading for 4."),
        "{text}"
    );
}

#[test]
fn analytics_the_cycle_filter_is_since_the_latest_reset_of_any_kind() {
    // The side account's week was given back a part halfway: that part is a
    // cycle of its own, next to the one before it.
    let (_sb, mut app) = demo(false);
    pick(&mut app, "side");
    on(&mut app, Tab::Usage);
    let rows: Vec<_> = super::cycle_rows(&app)
        .iter()
        .map(|l| l.row.clone())
        .collect();
    assert_eq!(rows.len(), 4);
    app.analytics.set_view(Choice::Cycle.view());
    let span = |app: &App| super::shown(app).unwrap();
    assert_eq!(span(&app).from, rows[0].start);
    // ← goes over the partial reset as over any other.
    for row in &rows[1..] {
        screen(&mut app, 160, 50);
        key(&mut app, KeyCode::Left);
        assert_eq!((span(&app).from, Some(span(&app).to)), (row.start, row.end));
    }
    assert_eq!(rows[2].end_kind, Some(ResetKind::Partial));
    // Given back within the week in progress, the cycle began there, and so
    // do the tokens of the account table.
    let d = app.analytics.data.as_mut().unwrap();
    let open = &mut d.history.get_mut("claude-2").unwrap().cycles[0];
    open.start = Utc::now() - Duration::hours(5);
    open.tokens = Some(super::data::Sum {
        tokens: 777,
        ..Default::default()
    });
    let start = open.start;
    app.analytics.set_view(Choice::Cycle.view());
    assert_eq!(span(&app).from, start);
    let acc = app.reg.get("claude-2").unwrap();
    assert_eq!(super::selector::this_period(&app, acc).unwrap().tokens, 777);
}

#[test]
fn analytics_the_crosshair_walks_the_chart() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    let text = screen(&mut app, 160, 50);
    assert!(text.contains("latest"), "{text}");
    let start = app.analytics.grid.get().latest;
    for _ in 0..30 {
        key(&mut app, KeyCode::Char(','));
    }
    assert_eq!(app.analytics.cursor, Some(start - 30));
    let text = screen(&mut app, 160, 50);
    show("analytics % usage, crosshair moved 160x50", &text);
    let readout = text.lines().find(|l| l.contains("· cycle ")).unwrap();
    assert!(!readout.contains("latest"), "{readout}");
    // The cycle under the crosshair is marked in the table.
    let picked = text
        .lines()
        .filter(|l| l.contains("▌") && (l.contains("weekly") || l.contains("global")))
        .count();
    assert_eq!(picked, 1, "{text}");
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, crosshair moved 120x40", &text);
    // It stops at both edges of the chart.
    for _ in 0..300 {
        key(&mut app, KeyCode::Char(','));
    }
    assert_eq!(app.analytics.cursor, Some(0));
    for _ in 0..300 {
        key(&mut app, KeyCode::Char('.'));
    }
    let last = app.analytics.grid.get().w - 1;
    assert_eq!(app.analytics.cursor, Some(last));
    // A new filter or a new pick starts without one.
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.analytics.cursor, None);
    key(&mut app, KeyCode::Char(','));
    key(&mut app, KeyCode::Down);
    assert_eq!(app.analytics.cursor, None);
    // Overview has no crosshair.
    app.sel[Page::Analytics.index()] = 0;
    key(&mut app, KeyCode::Char(','));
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
        "SCHEDULED",
        "GLOBAL",
        "BANKED",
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
    assert!(
        text.contains("RESETS") && text.contains("2B 2P 1R"),
        "{text}"
    );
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
        row.cause = Some(super::data::Cause::Global);
        rows.push(row);
    }
    on(&mut app, Tab::Usage);
    app.analytics.set_view(Choice::All.view());
    pick(&mut app, "work");
    for _ in 0..2 {
        screen(&mut app, 120, 40);
        key(&mut app, KeyCode::PageDown);
    }
    let text = screen(&mut app, 120, 40);
    assert!(
        text.lines()
            .any(|line| line.contains("30%") && line.contains("global")),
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
    app.analytics.set_view(Choice::All.view());
    pick(&mut app, "work");
    let text = screen(&mut app, 120, 40);
    let table = |text: &str| text[text.find("Cycles · newest first").unwrap()..].to_string();
    let rows = |text: &str| table(text).lines().take(8).collect::<String>();
    assert!(rows(&text).contains(" now "), "{text}");
    key(&mut app, KeyCode::PageDown);
    // It scrolls, and the arrows still move the account.
    assert_eq!(
        (app.analytics.cycles.row, app.analytics.cycles.focused),
        (0, false)
    );
    let text = screen(&mut app, 120, 40);
    show("analytics % usage, cycles scrolled", &text);
    assert!(
        !rows(&text).contains(" now ") && text.contains("6–10 of 32"),
        "{text}"
    );
    // Picking another account starts its list from the top.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Up);
    assert_eq!(app.analytics.cycles.row, 0);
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
    assert_eq!((app.row(), app.analytics.accounts), (0, 1));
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

/// Overview counts only what the page lists: with every token on an account
/// left out, it says so (no blank name), and the left-out account's readings,
/// cycles and picked cycle stop counting.
#[test]
fn analytics_overview_leaves_out_what_the_page_leaves_out() {
    let (_sb, mut app) = demo(false);
    let out = std::collections::HashSet::from(["claude-1".to_string(), "claude-2".to_string()]);
    let none = std::collections::HashSet::new();
    {
        let d = app.analytics.data.as_ref().unwrap();
        assert!(d.has_cycles(None, &none));
        assert!(!d.has_cycles(None, &out));
        assert!(d.has_cycles(Some("claude-1"), &out), "a pick is its own");
        let all = d.first_reading(None, &none).unwrap();
        let side = d.first_reading(Some("claude-2"), &none).unwrap();
        let without_work = d.first_reading(
            None,
            &std::collections::HashSet::from(["claude-1".to_string()]),
        );
        assert_eq!(without_work, Some(side));
        assert!(all <= side);
        assert_eq!(d.first_reading(None, &out), None);
    }

    // A cycle of work picked, then work left out: Overview drops it.
    pick(&mut app, "work");
    on(&mut app, Tab::Usage);
    app.analytics.set_view(Choice::Cycle.view());
    screen(&mut app, 160, 50);
    key(&mut app, KeyCode::Left);
    assert!(matches!(
        app.analytics.view_for(None).filter,
        super::filter::Filter::Cycle(_)
    ));
    app.analytics.left_out.insert("claude-1".into());
    assert!(!matches!(
        app.analytics.view_for(None).filter,
        super::filter::Filter::Cycle(_)
    ));

    // Every token is work's, and work is hidden here.
    let mut work = app.reg.get("claude-1").unwrap().clone();
    crate::manage::set_shown(&mut work, &[crate::access::Tab::Analytics], false).unwrap();
    app.reload();
    let today = Utc::now().with_timezone(&chrono::Local).date_naive();
    let only_work: Vec<Entry> = usage(today, false)
        .into_iter()
        .filter(|e| e.account == "claude-1")
        .collect();
    app.analytics.data = Some(data(only_work));
    app.sel[Page::Analytics.index()] = 0;
    for tab in [Tab::Summary, Tab::Tokens] {
        on(&mut app, tab);
        let text = screen(&mut app, 120, 40);
        show(&format!("analytics {tab:?}, all tokens left out"), &text);
        assert!(
            text.contains("all on accounts this page leaves out"),
            "{tab:?}\n{text}"
        );
        assert!(!text.contains("No token usage on  from"), "{tab:?}\n{text}");
        assert!(!text.contains("Pick Overview above"), "{tab:?}\n{text}");
    }
}
