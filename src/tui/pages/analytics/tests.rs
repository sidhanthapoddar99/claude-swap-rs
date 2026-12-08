//! Every tab drawn into a text buffer with made-up data, at the sizes the
//! page has to work at, and the keys that move around it. Print the screens
//! with `CSWAP_SHOW=1 cargo test analytics -- --nocapture`.

use chrono::{Duration, NaiveDate, Utc};
use ratatui::crossterm::event::KeyCode;
use std::collections::HashMap;

use super::data::{Cycle, Data, Quota, Usage};
use super::{GroupBy, Range, Tab};
use crate::tui::app::{Action, App, Page};
use crate::tui::tests::{app, key, screen, show};
use crate::usage::ledger::{Entry, Totals};
use crate::usage::resets::ResetKind;
use crate::usage::tokens::Tokens;

const SIZES: [(u16, u16); 3] = [(120, 40), (100, 30), (84, 22)];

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

/// Six weeks of the work account resetting, one of them early.
fn cycles() -> Vec<Cycle> {
    let now = Utc::now();
    let end0 = now - Duration::hours(159);
    let used = [62.0, 88.0, 100.0, 45.0, 91.0, 77.0];
    used.iter()
        .enumerate()
        .map(|(i, u)| {
            let end = end0 - Duration::weeks(5 - i as i64);
            Cycle {
                start: end - Duration::weeks(1),
                end,
                used: Some(*u),
                peak: Some(u + if i == 2 { 0.0 } else { 3.0 }),
                kind: Some(if i == 3 {
                    ResetKind::Early
                } else {
                    ResetKind::Scheduled
                }),
            }
        })
        .collect()
}

fn data(entries: Vec<Entry>, with_cycles: bool) -> Data {
    let now = Utc::now();
    let mut quotas = HashMap::new();
    quotas.insert(
        "claude-1".to_string(),
        Quota {
            cycles: if with_cycles { cycles() } else { Vec::new() },
            samples: if with_cycles { 300 } else { 0 },
            first: Some(now - Duration::weeks(7)),
            error: None,
        },
    );
    quotas.insert("claude-2".to_string(), Quota::default());
    Data {
        loaded_at: now,
        today: now.with_timezone(&chrono::Local).date_naive(),
        usage: Ok(Usage {
            entries,
            skipped: 0,
        }),
        quotas,
    }
}

/// The demo accounts with made-up analytics, on the Analytics page.
fn demo(unpriced: bool) -> (crate::testutil::Sandbox, App) {
    let sb = crate::testutil::Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Analytics));
    let today = Utc::now().with_timezone(&chrono::Local).date_naive();
    app.analytics.data = Some(data(usage(today, unpriced), true));
    (sb, app)
}

fn on(app: &mut App, tab: Tab) {
    app.dispatch(Action::AnalyticsTab(tab.index()));
}

/// No line of the page runs past the frame's right edge, which would show
/// as a cut word against the border.
fn assert_tidy(text: &str, what: &str) {
    for line in text.lines() {
        assert!(!line.contains("…│"), "{what}: a cut cell\n{text}");
    }
}

#[test]
fn analytics_overview_labels_whose_numbers_are_whose() {
    let (_sb, mut app) = demo(false);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics overview {w}x{h}"), &text);
        for word in [
            "Overview",
            "Resets",
            "Tokens",
            "This computer",
            "work",
            "side",
        ] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        if w >= 100 {
            for word in [
                "last 7 days",
                "last 30 days",
                "tokens today",
                "account, all computers",
                "this computer",
                "AT RESET",
                "LAST 4",
                "TOKENS",
                "VALUE",
                "Claude Code",
                "Codex",
            ] {
                assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
            }
        }
        assert_tidy(&text, "overview");
    }
    let text = screen(&mut app, 120, 40);
    // The work account: 38% of its week, four small bars and their average.
    let row = text.lines().find(|l| l.contains(" work ")).unwrap();
    assert!(row.contains("38%"), "{row}");
    assert!(row.contains("78%"), "the last four average 78%: {row}");
    // The top model over thirty days.
    assert!(text.contains("claude-opus-4-5"), "{text}");
    // An account with no samples says so; one not signed in says that.
    let team = text.lines().find(|l| l.contains(" team ")).unwrap();
    assert!(team.contains("not signed in"), "{team}");
}

#[test]
fn analytics_resets_lists_cycles_newest_first_with_early_ones_marked() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Resets);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics resets {w}x{h}"), &text);
        for word in ["work", "early", "scheduled", "Cycles, newest first"] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        // The chart gives way on a short screen.
        assert_eq!(
            text.contains("Used before each reset"),
            h >= 30,
            "{w}x{h}\n{text}"
        );
        if w >= 100 {
            for word in ["USED AT RESET", "$ PER 1%", "in 8h"] {
                assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
            }
        }
        assert_tidy(&text, "resets");
    }
    let text = screen(&mut app, 120, 40);
    // The week in progress is first, then the newest reset (77%).
    let rows: Vec<&str> = text
        .lines()
        .filter(|l| l.contains("–now") || l.contains("scheduled") || l.contains("early"))
        .collect();
    assert!(rows[0].contains("–now"), "{rows:#?}");
    assert!(rows[1].contains("77%"), "{rows:#?}");
    assert!(text.contains("average 77% · 6 resets"), "{text}");
    // Down picks the next account, which has seen no reset yet.
    key(&mut app, KeyCode::Down);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains("side") && text.contains("No samples yet"),
        "{text}"
    );
    assert!(text.contains("Settings › General"), "{text}");
}

#[test]
fn analytics_tokens_stacks_days_and_the_arrows_pick_one() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Tokens);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics tokens {w}x{h}"), &text);
        for word in ["7d", "30d", "90d", "model", "tokens", "▲", "claude-op"] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        // The picked day's split sits beside the chart when there is room.
        assert_eq!(text.contains("MODEL"), w >= 120, "{w}x{h}\n{text}");
        assert_tidy(&text, "tokens");
    }
    let today = app.analytics.data.as_ref().unwrap().today;
    let text = screen(&mut app, 120, 40);
    assert!(text.contains(&super::fmt::weekday(today)), "{text}");
    // Left picks yesterday; the panel follows.
    key(&mut app, KeyCode::Left);
    assert_eq!(app.analytics.pick, 1);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains(&super::fmt::weekday(today - Duration::days(1))),
        "{text}"
    );
    // r cycles the range, g the grouping; the pick goes back to today.
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(
        (app.analytics.range, app.analytics.pick),
        (Range::Quarter, 0)
    );
    key(&mut app, KeyCode::Char('g'));
    assert_eq!(app.analytics.group, GroupBy::Account);
    let text = screen(&mut app, 120, 40);
    show("analytics tokens 90d by account", &text);
    assert!(text.contains("ACCOUNT") && text.contains("work"), "{text}");
    key(&mut app, KeyCode::Char('g'));
    key(&mut app, KeyCode::Char('g'));
    let text = screen(&mut app, 100, 30);
    show("analytics tokens 90d by space", &text);
    assert!(text.contains("— no space"), "{text}");
    key(&mut app, KeyCode::Char('r'));
    let text = screen(&mut app, 120, 40);
    show("analytics tokens 7d by space", &text);
    assert!(text.contains("SPACE"), "{text}");
}

#[test]
fn analytics_spaces_sorts_by_value_and_explains_the_dash() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Spaces);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics spaces {w}x{h}"), &text);
        for word in ["herdr spaces", "Project folders", "cswap", "— no space"] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        if h >= 30 {
            assert!(text.contains("run outside herdr"), "{w}x{h}\n{text}");
        }
        assert_tidy(&text, "spaces");
    }
    let text = screen(&mut app, 120, 40);
    let at = |word: &str| text.find(word).unwrap();
    // cswap holds the most value, so it comes before notes.
    assert!(at("  cswap ") < at("  notes "), "{text}");
    assert!(text.contains("SHARE OF VALUE"), "{text}");
}

#[test]
fn analytics_activity_draws_a_year_with_streaks() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Activity);
    for (w, h) in SIZES {
        let text = screen(&mut app, w, h);
        show(&format!("analytics activity {w}x{h}"), &text);
        for word in ["Last 12 months", "less", "more", "Mo", "■"] {
            assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
        }
        if h >= 30 {
            for word in ["current streak", "longest", "busiest day", "12-month value"] {
                assert!(text.contains(word), "{w}x{h} lacks {word}\n{text}");
            }
        }
        assert_tidy(&text, "activity");
    }
    // A card wide enough for two cells a week puts a gap between weeks.
    let text = screen(&mut app, 160, 40);
    show("analytics activity 160x40", &text);
    let monday = text
        .lines()
        .find(|l| l.contains(" Mo "))
        .unwrap_or_default();
    assert!(monday.contains("■ ■ ■ ■"), "{text}");
}

#[test]
fn analytics_overview_stays_at_the_top_of_a_tall_screen() {
    let (_sb, mut app) = demo(false);
    let text = screen(&mut app, 120, 60);
    show("analytics overview 120x60", &text);
    let row = |word: &str| text.lines().position(|l| l.contains(word)).unwrap_or(99);
    // The cards follow the tab strip with no gap opened above them.
    assert!(row("╭ This computer") < 8, "{text}");
    assert_eq!(row("╭ Accounts"), row("╭ This computer") + 5, "{text}");
}

#[test]
fn analytics_never_guesses_a_dollar_figure() {
    let (_sb, mut app) = demo(true);
    for tab in Tab::ALL {
        on(&mut app, tab);
        let text = screen(&mut app, 120, 40);
        show(&format!("analytics {tab:?} unpriced"), &text);
        if tab == Tab::Resets {
            continue;
        }
        assert!(
            text.contains("no list price for grok-code-fast-2"),
            "{tab:?}\n{text}"
        );
    }
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("? value"), "{text}");
    // A share of a value that is partly unknown would be a guess too.
    on(&mut app, Tab::Spaces);
    let text = screen(&mut app, 120, 40);
    assert!(
        text.contains("SHARE OF TOKENS") && !text.contains("SHARE OF VALUE"),
        "{text}"
    );
}

#[test]
fn analytics_says_what_to_do_when_there_is_nothing_yet() {
    let (_sb, mut app) = demo(false);
    app.analytics.data = Some(data(Vec::new(), false));
    for tab in Tab::ALL {
        on(&mut app, tab);
        for (w, h) in SIZES {
            let text = screen(&mut app, w, h);
            show(&format!("analytics {tab:?} empty {w}x{h}"), &text);
            let want = match tab {
                Tab::Overview => "No token usage on this computer yet",
                Tab::Resets => "No samples yet",
                _ => "No token usage on this computer yet",
            };
            assert!(text.contains(want), "{tab:?} {w}x{h}\n{text}");
        }
    }
    // Before the first load lands, the page says it is reading.
    app.analytics.data = None;
    app.analytics.loading = true;
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("Reading the agents' logs"), "{text}");
}

#[test]
fn analytics_tabs_switch_with_tab_and_the_number_keys_still_change_page() {
    let (_sb, mut app) = demo(false);
    assert_eq!(app.analytics.tab, Tab::Overview);
    key(&mut app, KeyCode::Tab);
    assert_eq!(app.analytics.tab, Tab::Resets);
    key(&mut app, KeyCode::BackTab);
    key(&mut app, KeyCode::BackTab);
    assert_eq!(app.analytics.tab, Tab::Activity);
    // A click on a tab picks it.
    let _ = screen(&mut app, 120, 40);
    let tokens = (0..120)
        .find(|x| matches!(app.hits.at(*x, 4), Some(Action::AnalyticsTab(2))))
        .expect("a clickable Tokens tab");
    app.on_mouse(ratatui::crossterm::event::MouseEvent {
        kind: ratatui::crossterm::event::MouseEventKind::Down(
            ratatui::crossterm::event::MouseButton::Left,
        ),
        column: tokens,
        row: 4,
        modifiers: ratatui::crossterm::event::KeyModifiers::NONE,
    });
    assert_eq!(app.analytics.tab, Tab::Tokens);
    // On the Tokens tab, r is the range, not a refresh.
    key(&mut app, KeyCode::Char('r'));
    assert!(app.busy.is_empty());
    // The number keys still go to pages.
    key(&mut app, KeyCode::Char('1'));
    assert_eq!(app.page, Page::Overview);
    // Coming back reads again and keeps the tab.
    app.dispatch(Action::Go(Page::Analytics));
    assert_eq!(app.analytics.tab, Tab::Tokens);
    assert!(!app.analytics.loading);
}
