//! The one time filter as a person meets it: set on one tab and read on
//! the others, moved back through time by keys, wheel and drag, read off
//! the chart by pointer and crosshair, and set from the cycle table.
//! Print the screens with `CSWAP_SHOW=1 cargo test time_tests -- --nocapture`.

use chrono::{Duration, Utc};
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};

use super::tests::{demo, on, pick};
use super::{fmt, shown, Choice, Filter, Tab};
use crate::tui::app::{Action, App, Focus, Page};
use crate::tui::tests::{key, screen, show};

const W: u16 = 120;
const H: u16 = 40;

pub(super) fn mouse(app: &mut App, kind: MouseEventKind, (column, row): (u16, u16)) {
    app.on_mouse(MouseEvent {
        kind,
        column,
        row,
        modifiers: KeyModifiers::NONE,
    });
}

pub(super) fn click(app: &mut App, at: (u16, u16)) {
    mouse(app, MouseEventKind::Down(MouseButton::Left), at);
    mouse(app, MouseEventKind::Up(MouseButton::Left), at);
}

/// The first cell of the last screen whose click does what `want` says.
pub(super) fn target(app: &App, want: impl Fn(&Action) -> bool) -> (u16, u16) {
    (0..60)
        .flat_map(|y| (0..200).map(move |x| (x, y)))
        .find(|&(x, y)| app.hits.at(x, y).is_some_and(|a| want(&a)))
        .expect("a target")
}

pub(super) fn on_chart(a: &Action) -> bool {
    matches!(a, Action::AnalyticsChart)
}

/// The line under the chart that says what the crosshair stands on.
pub(super) fn readout(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let legend = lines
        .iter()
        .position(|l| l.contains("W weekly") && l.contains("G global"))
        .unwrap_or_else(|| panic!("no legend\n{text}"));
    lines[legend - 1].to_string()
}

/// The % usage tab of the work account, drawn once so the mouse has targets.
pub(super) fn usage_of_work() -> (crate::testutil::Sandbox, App) {
    let (sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    screen(&mut app, W, H);
    (sb, app)
}

#[test]
fn a_filter_set_on_one_tab_holds_on_every_tab() {
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    for (from, choice) in Tab::usage_tabs().cycle().zip(Choice::ALL) {
        on(&mut app, from);
        screen(&mut app, W, H);
        let i = choice.index();
        let at = target(&app, |a| matches!(a, Action::AnalyticsFilter(n) if *n == i));
        click(&mut app, at);
        let days = |app: &App| {
            let s = shown(app).unwrap();
            (s.first, s.last)
        };
        let want = days(&app);
        for tab in Tab::usage_tabs() {
            on(&mut app, tab);
            assert_eq!(app.analytics.view, choice.view(), "{choice:?} {tab:?}");
            // "All" is all the tab has: the readings start later than the logs.
            if choice != Choice::All {
                assert_eq!(days(&app), want, "{choice:?} {tab:?}");
            }
            for (w, h) in [(W, H), (84, 24), (200, 50)] {
                let text = screen(&mut app, w, h);
                show(&format!("{choice:?} on {tab:?} {w}x{h}"), &text);
                let chips = "r  24hr  7d  30d  3mo  all  cycle ";
                assert!(text.contains(chips), "{choice:?} {tab:?} {w}\n{text}");
            }
        }
    }
}

#[test]
fn r_goes_through_the_same_filters_for_every_pick() {
    let (_sb, mut app) = demo(false);
    for name in [None, Some("work"), Some("side")] {
        app.sel[Page::Analytics.index()] = 0;
        if let Some(name) = name {
            pick(&mut app, name);
        }
        app.analytics.set_view(Choice::Month.view());
        let mut went = Vec::new();
        for _ in Choice::ALL {
            key(&mut app, KeyCode::Char('r'));
            went.push(Choice::of(&app.analytics.view));
        }
        use Choice::*;
        assert_eq!(went, [Quarter, All, Cycle, Day, Week, Month], "{name:?}");
    }
    let text = screen(&mut app, W, H);
    for gone in ["today  ", "yesterday", "since reset", "pick an account"] {
        assert!(!text.contains(gone), "{gone}\n{text}");
    }
    // The chip is the cycle going on now, with its dates.
    key(&mut app, KeyCode::End);
    app.analytics.set_view(Choice::Cycle.view());
    let start = super::cycle_rows(&app)[0].row.start;
    let chip = format!(" cycle · {}–now ", fmt::day(fmt::local_day(start)));
    assert!(screen(&mut app, W, H).contains(&chip), "{chip}");
    assert!(shown(&app).unwrap().live);
    // An account with no cycles has none to go to: `r` passes it by, and a
    // click on it says why.
    pick(&mut app, "team");
    app.analytics.set_view(Choice::All.view());
    key(&mut app, KeyCode::Char('r'));
    assert_eq!(app.analytics.view, Choice::Day.view());
    screen(&mut app, W, H);
    let at = target(&app, |a| matches!(a, Action::AnalyticsFilter(5)));
    click(&mut app, at);
    assert_eq!(app.analytics.view, Choice::Day.view());
    assert!(screen(&mut app, W, H).contains("No cycles recorded for team"));
}

#[test]
fn a_day_moves_back_a_day_at_a_time_and_end_comes_back() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Day.view());
    let today = app.analytics.data.as_ref().unwrap().today;
    let text = screen(&mut app, W, H);
    show("one day, today", &text);
    assert!(
        text.contains(&format!("today · {}", fmt::weekday(today))),
        "{text}"
    );
    // Hours under the chart.
    assert!(text.contains("12:00"), "{text}");
    assert!(!text.contains("back to now"), "{text}");
    key(&mut app, KeyCode::Right);
    assert_eq!(app.analytics.view, Choice::Day.view(), "now is the end");
    for back in 1..=3 {
        key(&mut app, KeyCode::Left);
        let day = today - Duration::days(back);
        assert_eq!(shown(&app).unwrap().first, day);
        let text = screen(&mut app, W, H);
        show(&format!("one day, {back} back"), &text);
        assert!(text.contains(&fmt::weekday(day)), "{text}");
        assert!(text.contains("End back to now"), "{text}");
        assert!(text.contains("not now"), "{text}");
        assert!(text.contains("last in view"), "{text}");
        // The pace belongs to now.
        assert!(!text.contains("at reset  "), "{text}");
    }
    // The other tabs moved with it.
    on(&mut app, Tab::Tokens);
    let text = screen(&mut app, W, H);
    assert!(
        text.contains(&fmt::weekday(today - Duration::days(3))),
        "{text}"
    );
    let at = target(&app, |a| matches!(a, Action::AnalyticsNow));
    click(&mut app, at);
    assert_eq!(app.analytics.view, Choice::Day.view());
}

#[test]
fn home_stops_at_the_oldest_data_of_the_tab() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Week.view());
    key(&mut app, KeyCode::Home);
    let data = app.analytics.data.as_ref().unwrap();
    let first = fmt::local_day(
        data.first_reading(Some("claude-1"), &Default::default())
            .unwrap(),
    );
    assert_eq!(shown(&app).unwrap().first, first);
    let back = app.analytics.view.back;
    key(&mut app, KeyCode::Left);
    assert_eq!(app.analytics.view.back, back);
    // The logs go back further than the readings.
    on(&mut app, Tab::Tokens);
    key(&mut app, KeyCode::Home);
    let data = app.analytics.data.as_ref().unwrap();
    let first = data.first_day(|e| e.account == "claude-1").unwrap();
    assert_eq!(shown(&app).unwrap().first, first);
    // Where there are no readings the chart says so, and when they start.
    on(&mut app, Tab::Usage);
    let text = screen(&mut app, W, H);
    show("before the first reading", &text);
    assert!(
        text.contains("No readings in this range. The first is from"),
        "{text}"
    );
    key(&mut app, KeyCode::End);
    assert_eq!(app.analytics.view, Choice::Week.view());
}

#[test]
fn the_wheel_and_a_drag_move_the_window() {
    for tab in [Tab::Usage, Tab::Tokens, Tab::Activity] {
        let (_sb, mut app) = demo(false);
        on(&mut app, tab);
        pick(&mut app, "work");
        app.analytics.set_view(Choice::Week.view());
        screen(&mut app, W, H);
        let (x, y) = target(&app, |a| {
            matches!(a, Action::AnalyticsChart | Action::AnalyticsPick(_))
        });
        let back = |app: &App| app.analytics.view.back;
        mouse(&mut app, MouseEventKind::ScrollUp, (x, y));
        mouse(&mut app, MouseEventKind::ScrollUp, (x, y));
        assert_eq!((back(&app), app.row()), (2, 1), "{tab:?}");
        mouse(&mut app, MouseEventKind::ScrollDown, (x, y));
        assert_eq!(back(&app), 1, "{tab:?}");
        // Two days' worth to the right: two days earlier. Back again, and
        // past now: now.
        let day = app.analytics.grid.get().w / 7;
        let drag = MouseEventKind::Drag(MouseButton::Left);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), (x, y));
        mouse(&mut app, drag, (x + 2 * day, y));
        if tab == Tab::Activity {
            // Its map is always a year: the pointer drags nothing on it.
            assert_eq!(back(&app), 1);
            continue;
        }
        assert_eq!(back(&app), 3, "{tab:?}");
        mouse(&mut app, drag, (x, y));
        assert_eq!(back(&app), 1, "{tab:?}");
        mouse(&mut app, drag, (x.saturating_sub(3 * day), y));
        assert_eq!(back(&app), 0, "{tab:?}");
        mouse(&mut app, MouseEventKind::Up(MouseButton::Left), (x, y));
        // Let go: the pointer moves nothing, and leaves no crosshair.
        mouse(&mut app, drag, (x + 3 * day, y));
        assert_eq!((back(&app), app.analytics.cursor), (0, None), "{tab:?}");
    }
}

#[test]
fn the_pointer_and_the_crosshair_read_the_chart_the_same() {
    let (_sb, mut app) = usage_of_work();
    let grid = app.analytics.grid.get();
    let (_, y) = target(&app, on_chart);
    // Over the last reading: measured, with its date, time and percent.
    let at = (grid.x + grid.latest, y + 2);
    mouse(&mut app, MouseEventKind::Moved, at);
    let over = readout(&screen(&mut app, W, H));
    show("the pointer on the last reading", &over);
    let today = fmt::weekday(app.analytics.data.as_ref().unwrap().today);
    for word in [today.as_str(), ":", "%", "▅ measured", "cycle"] {
        assert!(over.contains(word), "lacks {word}: {over}");
    }
    // Off the chart it goes; a click pins it, and the arrows walk it on.
    mouse(&mut app, MouseEventKind::Moved, (2, 2));
    assert!(readout(&screen(&mut app, W, H)).contains("latest"));
    click(&mut app, at);
    mouse(&mut app, MouseEventKind::Moved, (2, 2));
    assert_eq!(app.analytics.cursor, Some(grid.latest));
    assert_eq!(readout(&screen(&mut app, W, H)), over);
    let shift = |code| KeyEvent::new(code, KeyModifiers::SHIFT);
    app.on_key(shift(KeyCode::Left));
    key(&mut app, KeyCode::Char(','));
    assert_eq!(app.analytics.cursor, Some(grid.latest - 2));
    app.on_key(shift(KeyCode::Right));
    key(&mut app, KeyCode::Char('.'));
    assert_eq!(readout(&screen(&mut app, W, H)), over);
    // Esc takes it away before it leaves the page.
    key(&mut app, KeyCode::Esc);
    assert_eq!((app.analytics.cursor, app.focus), (None, Focus::Main));
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus, Focus::Nav);
}

#[test]
fn the_readout_tells_readings_from_estimates_the_pace_and_resets() {
    let (_sb, mut app) = usage_of_work();
    // Put the crosshair on a time in the window shown.
    let read = |app: &mut App, t: chrono::DateTime<Utc>| {
        screen(app, 200, 50);
        let span = shown(app).unwrap();
        let grid = app.analytics.grid.get();
        let x = super::chart::column(span.from, span.to, grid.w, t);
        app.analytics.cursor = Some(x);
        let text = screen(app, 200, 50);
        let line = readout(&text);
        show("the crosshair", &text);
        line
    };
    let series = |app: &App| {
        app.analytics.data.as_ref().unwrap().history["claude-1"]
            .series
            .clone()
    };
    // Half a day with no readings, two weeks back.
    let s = series(&app);
    let (a, b) = *s.gaps.iter().max_by_key(|(a, b)| *b - *a).unwrap();
    let gap = read(&mut app, a + (b - a) / 2);
    assert!(
        gap.contains("~") && gap.contains("╌╌ estimate, no readings"),
        "{gap}"
    );
    // After the last reading, on the way to the reset.
    let last = s.points.last().unwrap().t;
    let pace = read(&mut app, last + (s.deadline.unwrap() - last) / 2);
    assert!(
        pace.contains("~") && pace.contains("⠶◇ projected pace"),
        "{pace}"
    );
    let e = s.events.iter().rfind(|e| e.t < last).unwrap().clone();
    let reset = read(&mut app, e.t);
    assert!(
        reset.contains("weekly reset") && reset.contains("→"),
        "{reset}"
    );
    // A day at 200 cells: less than half an hour a cell, so some have no
    // reading of their own.
    app.analytics.set_view(Choice::Day.view());
    key(&mut app, KeyCode::Left);
    let s = series(&app);
    let from = shown(&app).unwrap().from;
    let i = s
        .points
        .partition_point(|p| p.t < from + Duration::hours(9));
    let t = s.points[i].t + (s.points[i + 1].t - s.points[i].t) / 2;
    let between = read(&mut app, t);
    assert!(between.contains("estimate, between readings"), "{between}");
}

/// The start of the cycle the tabs are filtered to.
fn start(app: &App) -> chrono::DateTime<Utc> {
    match &app.analytics.view.filter {
        Filter::Cycle(c) => c.start,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_double_click_on_a_cycle_filters_every_tab_to_it() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Week.view());
    screen(&mut app, W, H);
    let row = target(&app, |a| matches!(a, Action::AnalyticsCycle(2)));
    let cycle = super::cycle_rows(&app)[2].row.clone();
    click(&mut app, row);
    // One click picks the row and no more.
    assert_eq!(app.analytics.view, Choice::Week.view());
    assert_eq!(
        (app.analytics.cycles.row, app.analytics.cycles.focused),
        (2, true)
    );
    let text = screen(&mut app, W, H);
    show("a cycle's row picked in the table", &text);
    assert_eq!(
        target(&app, |a| matches!(a, Action::AnalyticsCycle(2))),
        row
    );
    click(&mut app, row);
    assert!(app.analytics.on_cycle(Some("claude-1")));
    let today = app.analytics.data.as_ref().unwrap().today;
    let days = super::filter::cycle_days(&cycle, today);
    let dates = fmt::days(days.0, days.1);
    // Closer together on the narrow one when it spans two months.
    let chips = [
        format!(" all  cycle · {dates} "),
        format!(" all  cycle · {} ", dates.replace(" – ", "–")),
    ];
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        let span = shown(&app).unwrap();
        assert_eq!((span.first, span.last), days, "{tab:?}");
        for (w, h) in [(W, H), (84, 24), (84, 22)] {
            let text = screen(&mut app, w, h);
            show(&format!("one cycle on {tab:?} {w}x{h}"), &text);
            let said = chips.iter().any(|c| text.contains(c));
            assert!(said, "{tab:?} {w}x{h}\n{text}");
            // No chip of its own beside the filters.
            assert!(!text.contains('×') && !text.contains("filter:"), "{text}");
        }
        let text = screen(&mut app, W, H);
        // Its row is marked in the table.
        let marked = lit(&text);
        assert!(marked.contains(&fmt::day(days.0)), "{tab:?}\n{text}");
        if tab != Tab::Usage {
            assert!(text.contains("whole days"), "{tab:?}\n{text}");
        }
    }
    on(&mut app, Tab::Usage);
    let text = screen(&mut app, W, H);
    // The last reading is the cycle's own, not the first of the next.
    assert!(readout(&text).contains("100%"), "{text}");
    // Another chip leaves it, and so does Esc.
    let picked = app.analytics.view.clone();
    let at = target(&app, |a| matches!(a, Action::AnalyticsFilter(2)));
    click(&mut app, at);
    assert_eq!(app.analytics.view, Choice::Month.view());
    for view in [picked, Choice::Cycle.view()] {
        app.analytics.set_view(Choice::Week.view());
        app.analytics.set_view(view);
        key(&mut app, KeyCode::Esc);
        assert_eq!(
            (&app.analytics.view, app.focus),
            (&Choice::Week.view(), Focus::Main)
        );
    }
}

#[test]
fn the_cycles_are_picked_with_the_keys_on_every_tab() {
    let (_sb, mut app) = usage_of_work();
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        app.analytics.set_view(Choice::Month.view());
        screen(&mut app, W, H);
        key(&mut app, KeyCode::Char('c'));
        assert!(app.analytics.cycles.focused, "{tab:?}");
        key(&mut app, KeyCode::Home);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        assert_eq!(
            (app.analytics.cycles.row, app.row()),
            (2, 1),
            "the account stays"
        );
        key(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none() && !app.analytics.cycles.focused);
        let rows = super::cycle_rows(&app);
        assert_eq!(start(&app), rows[2].row.start, "{tab:?}");
    }
    let starts: Vec<_> = super::cycle_rows(&app)
        .iter()
        .map(|l| l.row.start)
        .collect();
    // ←→ go to the cycle before and after; End to the one in progress.
    key(&mut app, KeyCode::Left);
    assert_eq!(start(&app), starts[3]);
    key(&mut app, KeyCode::Right);
    key(&mut app, KeyCode::Right);
    assert_eq!(start(&app), starts[1]);
    key(&mut app, KeyCode::End);
    assert_eq!(app.analytics.view, Choice::Cycle.view());
    // `c` starts on the cycle shown, and `c` or Esc leave the table.
    for leave in [KeyCode::Char('c'), KeyCode::Esc] {
        key(&mut app, KeyCode::Char('c'));
        assert_eq!(app.analytics.cycles.row, 0);
        key(&mut app, leave);
        assert!(!app.analytics.cycles.focused);
        assert_eq!(app.focus, Focus::Main);
        assert_eq!(app.analytics.view, Choice::Cycle.view());
    }
    // Off the table, Enter is the account's actions again.
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_some());
}

/// What the table says of how a cycle ended.
const ENDED: [&str; 6] = ["now", "weekly", "global", "banked", "partial", "reset"];

/// The rows of the cycle table on a screen, between its title and its end.
fn table(text: &str) -> Vec<String> {
    text.lines()
        .skip_while(|l| !l.contains("╭ Cycles · newest first"))
        .skip(1)
        .take_while(|l| !l.contains('╰'))
        .filter(|l| ENDED.iter().any(|w| l.contains(w)))
        .map(str::to_string)
        .collect()
}

/// The one row of the table that is lit.
fn lit(text: &str) -> String {
    let mut rows = table(text);
    rows.retain(|l| l.contains("│ ▌"));
    assert_eq!(rows.len(), 1, "{text}");
    rows.remove(0)
}

#[test]
fn the_filters_and_then_the_table_stand_over_every_tab() {
    let (_sb, mut app) = demo(false);
    for name in [None, Some("work")] {
        app.sel[Page::Analytics.index()] = 0;
        if let Some(name) = name {
            pick(&mut app, name);
        }
        let len = super::cycle_rows(&app).len();
        assert!(len > 5);
        for (w, h) in [(120, 40), (160, 50), (200, 60), (84, 40)] {
            let mut places = Vec::new();
            for tab in Tab::usage_tabs() {
                on(&mut app, tab);
                let text = screen(&mut app, w, h);
                show(&format!("{tab:?} of {name:?} {w}x{h}"), &text);
                let at = |word: &str| {
                    let mut lines = text.lines();
                    lines
                        .position(|l| l.contains(word))
                        .unwrap_or_else(|| panic!("{tab:?} {w}x{h} lacks {word}\n{text}"))
                };
                let (tabs, bar, cycles) = (at(" Summary "), at("  30d  "), at("Cycles · newest"));
                assert!(tabs < bar && bar + 1 == cycles, "{tab:?} {w}x{h}\n{text}");
                let rows = table(&text);
                assert_eq!(rows.len(), 5, "{tab:?} {w}x{h}\n{text}");
                // There are more, and how many.
                assert!(text.contains(&format!("1–5 of {len}")), "{text}");
                assert!(text.contains("c cycles") || w < 160, "{text}");
                places.push(cycles);
            }
            // Nothing jumps from tab to tab.
            assert!(places.windows(2).all(|p| p[0] == p[1]), "{places:?}");
        }
    }
}

#[test]
fn the_table_shrinks_before_the_tab_and_never_goes() {
    let (_sb, mut app) = demo(true);
    for name in [None, Some("work")] {
        app.sel[Page::Analytics.index()] = 0;
        if let Some(name) = name {
            pick(&mut app, name);
        }
        for tab in Tab::usage_tabs() {
            on(&mut app, tab);
            let mut before = 0;
            for h in 22..=46 {
                let text = screen(&mut app, 120, h);
                let rows = table(&text).len();
                let line = text
                    .lines()
                    .any(|l| l.contains("c cycles  ") && l.contains(" of "));
                assert!(rows >= 2 || line, "{tab:?} {h}\n{text}");
                assert!(rows <= 5, "{tab:?} {h}\n{text}");
                // The accounts get their block at one height, once.
                assert!(rows >= before || h < 30, "{tab:?} {h}\n{text}");
                before = rows;
                if tab == Tab::Usage && name.is_some() {
                    for word in ["100%", "50%", "0%", "latest"] {
                        assert!(text.contains(word), "{h} lacks {word}\n{text}");
                    }
                }
            }
            assert_eq!(before, 5, "{tab:?}");
        }
    }
}

#[test]
fn the_smallest_screen_has_the_table_on_one_line() {
    let (_sb, mut app) = usage_of_work();
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        app.analytics.set_view(Choice::Month.view());
        app.analytics.picked();
        let text = screen(&mut app, 84, 22);
        show(&format!("the smallest screen, {tab:?}"), &text);
        assert!(
            text.contains("c cycles") && text.contains("1 of 12"),
            "{tab:?}\n{text}"
        );
        assert!(!text.contains("Cycles · newest"), "{text}");
        // The wheel over it and the page keys go through them.
        let at = target(&app, |a| matches!(a, Action::AnalyticsCycle(0)));
        mouse(&mut app, MouseEventKind::ScrollDown, at);
        assert!(screen(&mut app, 84, 22).contains("2 of 12"), "{tab:?}");
        // So do the arrows, and Enter picks the one shown.
        key(&mut app, KeyCode::Char('c'));
        key(&mut app, KeyCode::Home);
        key(&mut app, KeyCode::Down);
        key(&mut app, KeyCode::Down);
        let text = screen(&mut app, 84, 22);
        assert!(
            text.contains("↑↓ cycles") && text.contains("3 of 12"),
            "{text}"
        );
        key(&mut app, KeyCode::Enter);
        assert_eq!(start(&app), super::cycle_rows(&app)[2].row.start);
        let text = screen(&mut app, 84, 22);
        assert!(
            text.contains("3 of 12") && text.contains(" cycle · "),
            "{text}"
        );
        // A double click picks it too.
        app.analytics.set_view(Choice::Month.view());
        click(&mut app, at);
        screen(&mut app, 84, 22);
        click(&mut app, at);
        assert!(app.analytics.view.is_cycle(), "{tab:?}");
    }
}

#[test]
fn overview_has_every_accounts_cycles_and_keeps_them_all_in_view() {
    let (_sb, mut app) = demo(false);
    let rows = super::cycle_rows(&app);
    assert!(rows.windows(2).all(|p| p[0].row.start >= p[1].row.start));
    for account in ["claude-1", "claude-2"] {
        assert!(rows.iter().any(|l| l.account == account));
    }
    // The chip: the newest one in progress, with whose it is.
    let newest = rows.iter().position(|l| l.row.end.is_none()).unwrap();
    let name = super::cycles::owner(&app, &rows[newest]);
    let from = fmt::day(fmt::local_day(rows[newest].row.start));
    // A closed one of the other account, and the chip it lights.
    let i = rows
        .iter()
        .position(|l| l.account == "claude-2" && l.row.end.is_some())
        .unwrap();
    let today = app.analytics.data.as_ref().unwrap().today;
    let days = super::filter::cycle_days(rows[i].row, today);
    let picked = rows[i].row.start;
    let older = rows
        .iter()
        .filter(|l| l.account == "claude-2" && l.row.start < picked)
        .map(|l| l.row.start)
        .max()
        .unwrap();
    screen(&mut app, W, H);
    let at = target(&app, |a| matches!(a, Action::AnalyticsFilter(5)));
    click(&mut app, at);
    let text = screen(&mut app, W, H);
    assert!(
        text.contains(&format!("cycle · {name} {from}–now")),
        "{text}"
    );
    let row = lit(&text);
    assert!(row.contains(&name) && row.contains("now"), "{row}");

    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Home);
    for _ in 0..i {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    assert_eq!(start(&app), picked);
    assert_eq!(app.row(), 0, "still every account");
    let chip = format!("cycle · side {}", fmt::days(days.0, days.1));
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        let s = shown(&app).unwrap();
        assert_eq!((s.first, s.last), days, "{tab:?}");
        let text = screen(&mut app, 160, 50);
        show(&format!("Overview in a cycle of side, {tab:?}"), &text);
        assert!(text.contains(&chip), "{tab:?}\n{text}");
        let rows = table(&text);
        for name in ["● work", "● side"] {
            let has = rows.iter().any(|l| l.contains(name));
            assert!(has && text.contains("ACCOUNT"), "{tab:?} {name}\n{text}");
        }
        // The numbers are both accounts' in that time.
        if tab == Tab::Summary {
            let by = &text[text.find("By account").unwrap()..];
            assert!(by.contains("work") && by.contains("side"), "{text}");
        }
    }
    // ← goes to the one before it of the same account, not to the next row.
    key(&mut app, KeyCode::Left);
    assert_eq!(start(&app), older);
    // On a narrow page the chip still says whose it is.
    for (w, h) in [(84, 22), (84, 40), (100, 30)] {
        let text = screen(&mut app, w, h);
        assert!(text.contains(" cycle · side "), "{w}x{h}\n{text}");
    }
    // One account has no such column.
    pick(&mut app, "side");
    let text = screen(&mut app, 160, 50);
    assert!(table(&text).iter().all(|l| !l.contains("side")), "{text}");
}

#[test]
fn another_account_falls_back_to_its_own_cycle_or_to_the_dates() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Week.view());
    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let picked = (app.analytics.view.clone(), shown(&app).unwrap());
    // Another account has its own: the one it is in, and the chip stays lit.
    pick(&mut app, "side");
    let own = super::cycle_rows(&app)[0].row.start;
    assert_eq!(shown(&app).unwrap().from, own);
    let text = screen(&mut app, W, H);
    let from = fmt::day(fmt::local_day(own));
    assert!(text.contains(&format!("cycle · {from}–now")), "{text}");
    // One with none has the dates chosen before, and the table says so.
    pick(&mut app, "team");
    assert_eq!(
        app.analytics.view_for(Some("codex-1")),
        &Choice::Week.view()
    );
    assert_eq!(shown(&app).unwrap().days(), 7);
    for (tab, (w, h)) in Tab::usage_tabs().zip([(W, H), (84, 22)].into_iter().cycle()) {
        on(&mut app, tab);
        let text = screen(&mut app, w, h);
        show(&format!("no cycles, {tab:?} {w}x{h}"), &text);
        let said = "no cycles recorded for team · showing 7d";
        assert!(text.contains(said), "{tab:?} {w}x{h}\n{text}");
    }
    // `c` has nothing to move through there.
    key(&mut app, KeyCode::Char('c'));
    assert!(!app.analytics.cycles.focused);
    // The cycle picked is still there on the way back, and on Overview.
    for row in [1, 0] {
        app.sel[Page::Analytics.index()] = row;
        assert_eq!(app.analytics.view, picked.0);
        let s = shown(&app).unwrap();
        assert_eq!((s.from, s.to), (picked.1.from, picked.1.to), "{row}");
    }
}

#[test]
fn a_cycle_gone_from_the_history_is_said_not_guessed() {
    let (_sb, mut app) = usage_of_work();
    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let data = app.analytics.data.as_mut().unwrap();
    data.history.get_mut("claude-1").unwrap().cycles.truncate(1);
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        let text = screen(&mut app, W, H);
        assert!(text.contains("no longer in the history"), "{tab:?}\n{text}");
    }
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.analytics.view, Choice::Month.view());
}

#[test]
fn w_counts_by_the_week_on_the_tabs_that_count() {
    let (_sb, mut app) = demo(false);
    for (tab, day, week) in [
        (Tab::Summary, "average a day", "average a week"),
        (Tab::Tokens, " a day", "* partial week · 2 days"),
        (Tab::Spaces, " a day", " a week"),
        (Tab::Activity, " a day", " a week"),
    ] {
        on(&mut app, tab);
        let text = screen(&mut app, W, H);
        assert!(text.contains(day), "{tab:?}\n{text}");
        key(&mut app, KeyCode::Char('w'));
        let text = screen(&mut app, W, H);
        show(&format!("by the week on {tab:?}"), &text);
        assert!(text.contains(week), "{tab:?}\n{text}");
        key(&mut app, KeyCode::Char('w'));
    }
    // Thirty days are five bars by the week; a day has no week in it.
    on(&mut app, Tab::Tokens);
    key(&mut app, KeyCode::Char('w'));
    screen(&mut app, W, H);
    assert_eq!(app.analytics.bars.get(), 5);
    app.analytics.set_view(Choice::Day.view());
    let text = screen(&mut app, W, H);
    assert_eq!(app.analytics.bars.get(), 1);
    assert!(text.contains("no week to average"), "{text}");
}

#[test]
fn overdue_announcement_stays_on_the_chart_until_arrival_or_expiry() {
    use crate::global::{Arrival, Entry, Member, Status, Target};
    let (_sb, mut app) = usage_of_work();
    let now = Utc::now();
    let check = |app: &mut App,
                 age: Duration,
                 arrived: Option<chrono::DateTime<Utc>>,
                 shown_marker: bool| {
        let expected = now - age;
        let entry = Entry {
            id: 7,
            agent: "claude".into(),
            accounts: None,
            expected,
            zone: "UTC".into(),
            note: Some("Check arrival".into()),
            added: now,
            unseen: vec![],
            missed: None,
            arrivals: arrived
                .into_iter()
                .map(|at| Arrival {
                    member: Member {
                        target: Target::of(app.reg.get("claude-1").unwrap()),
                        name: "work".into(),
                    },
                    at,
                    after: at - Duration::minutes(5),
                    by: at,
                    exact: false,
                })
                .collect(),
        };
        // The other account is still waiting, even when this chart's
        // account has received the reset and must lose its marker.
        let side = app.reg.get("claude-2").unwrap();
        let status = Status {
            entry,
            no_data: vec![],
            waiting: vec![Member {
                target: Target::of(side),
                name: side.title(),
            }],
        };
        assert_eq!(status.visible(now), age < Duration::hours(24));
        assert!(status.pending_for(side));
        app.globals = Ok(vec![status]);
        let span = shown(app).unwrap();
        let grid = app.analytics.grid.get();
        let x = super::chart::column(span.from, span.to, grid.w, expected);
        app.analytics.cursor = Some(x);
        let text = screen(app, W, H);
        let marker = text
            .lines()
            .skip_while(|l| !l.contains("╭ % used"))
            .nth(1)
            .unwrap();
        assert_eq!(
            marker.chars().nth((grid.x + x) as usize) == Some('~'),
            shown_marker,
            "{text}"
        );
        assert_eq!(text.contains("~ overdue"), shown_marker, "{text}");
        let line = readout(&text);
        assert_eq!(
            line.contains("overdue") && line.contains("Check arrival"),
            shown_marker,
            "{line}"
        );
    };
    check(&mut app, Duration::minutes(5), None, true);
    check(&mut app, Duration::minutes(5), Some(now), false);
    check(&mut app, Duration::hours(24), None, false);
}
