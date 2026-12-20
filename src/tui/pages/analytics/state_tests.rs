//! What the page remembers when something changes under it: the terminal's
//! size, the data, the account, the tab. And that what is drawn, what is
//! said about it and what a click finds stay one and the same.

use chrono::Duration;
use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, MouseButton, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::Terminal;

use super::chart::{self, Plot};
use super::data::GroupBy;
use super::readout::{reading_in, Reading};
use super::tests::{demo, on, pick};
use super::time_tests::{click, mouse, on_chart, target, usage_of_work};
use super::{cycles, fmt, shown, Choice, Filter, Scope, Tab};
use crate::tui::app::{Action, App, Page};
use crate::tui::tests::{key, screen};

fn cycles_of<'a>(app: &'a mut App, key: &str) -> &'a mut Vec<super::data::CycleRow> {
    let data = app.analytics.data.as_mut().unwrap();
    &mut data.history.get_mut(key).unwrap().cycles
}

#[test]
fn a_resize_leaves_nothing_under_the_pointer_until_the_next_frame() {
    let (_sb, mut app) = usage_of_work();
    let at = target(&app, on_chart);
    mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
    app.analytics.hover = Some(3);
    app.on_resize();
    assert!(app.hits.at(at.0, at.1).is_none());
    assert!(app.analytics.drag.is_none() && app.analytics.hover.is_none());
    // The rest of the drag was measured on the old screen: it moves nothing.
    let view = app.analytics.view.clone();
    let drag = MouseEventKind::Drag(MouseButton::Left);
    mouse(&mut app, drag, (at.0 + 60, at.1));
    assert_eq!(app.analytics.view, view);
}

#[test]
fn the_cycle_picked_stays_in_view_when_the_screen_shrinks() {
    let (_sb, mut app) = usage_of_work();
    app.filter_to_cycle(4);
    let dates = shown(&app).unwrap().cycle_dates();
    for (w, h) in [
        (120, 40),
        (84, 22),
        (120, 30),
        (84, 24),
        (200, 50),
        (84, 22),
    ] {
        let text = screen(&mut app, w, h);
        target(&app, |a| matches!(a, Action::AnalyticsCycle(4)));
        assert!(text.contains(&dates), "{w}x{h}\n{text}");
    }
}

#[test]
fn the_crosshair_steps_from_where_it_is_drawn_on_a_narrower_screen() {
    let (_sb, mut app) = usage_of_work();
    screen(&mut app, 200, 50);
    app.analytics.cursor = Some(150);
    screen(&mut app, 100, 40);
    let last = app.analytics.grid.get().w - 1;
    assert!(last < 150);
    key(&mut app, KeyCode::Char(','));
    assert_eq!(app.analytics.cursor, Some(last - 1));
    // The picked bar too, when there are fewer of them.
    on(&mut app, Tab::Tokens);
    screen(&mut app, 100, 40);
    app.analytics.pick = 25;
    app.analytics.set_view(Choice::Week.view());
    app.analytics.pick = 25;
    screen(&mut app, 100, 40);
    key(&mut app, KeyCode::Char('.'));
    assert_eq!(app.analytics.pick, 5);
}

#[test]
fn a_list_that_shortened_acts_on_the_row_it_lights() {
    let (_sb, mut app) = usage_of_work();
    key(&mut app, KeyCode::Char('c'));
    for _ in 0..6 {
        key(&mut app, KeyCode::Down);
    }
    assert_eq!(app.analytics.cycles.row, 6);
    cycles_of(&mut app, "claude-1").truncate(3);
    let start = cycles_of(&mut app, "claude-1")[2].start;
    screen(&mut app, 120, 40);
    key(&mut app, KeyCode::Enter);
    match &app.analytics.view.filter {
        Filter::Cycle(c) => assert_eq!(c.start, start),
        other => panic!("{other:?}"),
    }
}

#[test]
fn end_always_comes_back_to_now() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Week.view());
    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    // The account signed out: its newest cycle has ended too.
    let rows = cycles_of(&mut app, "claude-1");
    rows.remove(0);
    assert!(rows[0].end.is_some());
    assert!(!shown(&app).unwrap().live);
    let text = screen(&mut app, 120, 40);
    assert!(text.contains("End"), "{text}");
    key(&mut app, KeyCode::End);
    assert_eq!(app.analytics.view, Choice::Week.view());
    assert!(shown(&app).unwrap().live);
    let text = screen(&mut app, 120, 40);
    assert!(
        !text.contains("to now") && !text.contains("→ now"),
        "{text}"
    );
}

#[test]
fn a_key_that_moves_nothing_keeps_the_other_accounts_cycle() {
    let (_sb, mut app) = usage_of_work();
    app.analytics.set_view(Choice::Week.view());
    key(&mut app, KeyCode::Char('c'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let cycle = app.analytics.view.clone();
    assert!(app.analytics.on_cycle(Some("claude-1")));
    // The other account is at now already.
    pick(&mut app, "side");
    for code in [KeyCode::Right, KeyCode::End] {
        key(&mut app, code);
        assert_eq!(app.analytics.view, cycle, "{code:?}");
    }
    // A key that does move takes the window, as asked.
    key(&mut app, KeyCode::Left);
    assert_ne!(app.analytics.view, cycle);
}

#[test]
fn another_tab_account_or_page_lets_the_pointer_go() {
    let moves: [fn(&mut App); 3] = [
        |app| on(app, Tab::Tokens),
        |app| key(app, KeyCode::Down),
        |app| app.dispatch(Action::Go(Page::Overview)),
    ];
    for (i, go) in moves.into_iter().enumerate() {
        let (_sb, mut app) = usage_of_work();
        let at = target(&app, on_chart);
        mouse(&mut app, MouseEventKind::Down(MouseButton::Left), at);
        assert!(app.analytics.drag.is_some());
        app.analytics.hover = Some(3);
        go(&mut app);
        assert!(app.analytics.drag.is_none(), "{i}");
        assert!(app.analytics.hover.is_none(), "{i}");
    }
}

#[test]
fn the_wheel_and_the_page_keys_scroll_the_list_and_leave_the_arrows() {
    let (_sb, mut app) = usage_of_work();
    let at = target(&app, |a| matches!(a, Action::AnalyticsCycle(1)));
    let before = screen(&mut app, 120, 40);
    mouse(&mut app, MouseEventKind::ScrollDown, at);
    assert!(!app.analytics.cycles.focused);
    let wheel = screen(&mut app, 120, 40);
    assert_ne!(wheel, before);
    key(&mut app, KeyCode::PageDown);
    assert!(!app.analytics.cycles.focused);
    assert!(screen(&mut app, 120, 40).contains("7–11 of 12"));
    for _ in 0..2 {
        key(&mut app, KeyCode::PageUp);
    }
    assert_eq!(screen(&mut app, 120, 40), before);
    // The arrows are still the accounts'.
    key(&mut app, KeyCode::Down);
    assert_eq!(app.row(), 2);
}

#[test]
fn the_list_keeps_the_keys_that_would_act_elsewhere() {
    let (_sb, mut app) = usage_of_work();
    key(&mut app, KeyCode::Char('c'));
    let view = app.analytics.view.clone();
    let others = [
        KeyCode::Char('x'),
        KeyCode::Char('d'),
        KeyCode::Char('o'),
        KeyCode::Char('l'),
        KeyCode::Char('u'),
        KeyCode::Char('a'),
        KeyCode::Char('r'),
        KeyCode::Char(','),
        KeyCode::Left,
        KeyCode::Right,
    ];
    for code in others {
        key(&mut app, code);
        assert!(app.modal.is_none(), "{code:?}");
        assert!(app.suspend.is_none(), "{code:?}");
        assert_eq!(app.analytics.view, view, "{code:?}");
        assert_eq!(app.analytics.cursor, None, "{code:?}");
        assert!(app.analytics.cycles.focused, "{code:?}");
    }
    // Going elsewhere still works.
    key(&mut app, KeyCode::Tab);
    assert_ne!(app.analytics.tab, Tab::Usage);
    assert!(!app.analytics.cycles.focused);
}

/// The chart drawn alone, with no crosshair over it.
fn drawn(app: &App, plot: &Plot, w: u16, h: u16) -> (Buffer, Rect) {
    let area = Rect::new(0, 0, w, h);
    let mut buf = Buffer::empty(area);
    chart::draw(&mut buf, area, &app.theme, plot, chart::FULL);
    (buf, chart::plot_area(area, chart::FULL))
}

#[test]
fn what_is_drawn_in_a_column_is_what_its_readout_says() {
    let (_sb, mut app) = usage_of_work();
    let series = app.analytics.data.as_ref().unwrap().history["claude-1"]
        .series
        .clone();
    let now = app.analytics.data.as_ref().unwrap().loaded_at;
    let mut seen = [0; 4];
    for choice in Choice::ALL {
        app.analytics.set_view(choice.view());
        let span = shown(&app).unwrap();
        for w in [40, 66, 100, 170] {
            let plot = Plot {
                forecast: None,
                series: &series,
                from: span.from,
                to: span.to,
                now,
                cursor: None,
                clock_24h: true,
            };
            let (buf, p) = drawn(&app, &plot, w, 14);
            let has = |x: u16, glyphs: &str| {
                (p.y + 1..p.y + p.height).any(|y| glyphs.contains(buf[(p.x + x, y)].symbol()))
            };
            for x in 0..p.width {
                let at = format!("{choice:?} {w} column {x}");
                match reading_in(&plot, p.width, x) {
                    Reading::Resets(_) => {
                        seen[0] += 1;
                        assert_ne!(buf[(p.x + x, p.y)].symbol(), " ", "{at}");
                    }
                    Reading::Measured(_) | Reading::Between { gap: false, .. } => {
                        seen[1] += 1;
                        assert!(has(x, "▁▃▅▇"), "{at}");
                        assert!(!has(x, chart::NO_READINGS), "{at}");
                    }
                    Reading::Between { gap: true, .. } => {
                        seen[2] += 1;
                        assert!(has(x, chart::NO_READINGS), "{at}");
                        assert!(!has(x, "▁▃▅▇"), "{at}");
                    }
                    Reading::Pace(_) => seen[3] += 1,
                    Reading::NotYet(_) | Reading::Before(_) => {
                        assert!(!has(x, "▁▃▅▇"), "{at}");
                        assert!(!has(x, chart::NO_READINGS), "{at}");
                    }
                }
            }
        }
    }
    assert!(seen.iter().all(|n| *n > 0), "each kind came up: {seen:?}");
}

#[test]
fn the_pace_has_its_mark_on_every_window_that_reaches_now() {
    let (_sb, mut app) = usage_of_work();
    for choice in [
        Choice::Day,
        Choice::Week,
        Choice::Month,
        Choice::Quarter,
        Choice::All,
        Choice::Cycle,
    ] {
        app.analytics.set_view(choice.view());
        let history = &app.analytics.data.as_ref().unwrap().history;
        let lands = history["claude-1"].series.deadline.unwrap();
        // Today ends at midnight, which the reset can lie past.
        let inside = lands <= shown(&app).unwrap().to;
        assert!(inside || choice == Choice::Day, "{choice:?}");
        for (w, h) in [(84, 22), (120, 40), (200, 50)] {
            let text = screen(&mut app, w, h);
            // Once in the legend, once on the chart.
            let marks = text.matches(chart::LANDING).count();
            assert_eq!(marks, 1 + usize::from(inside), "{choice:?} {w}x{h}\n{text}");
        }
    }
}

#[test]
fn a_click_right_of_the_bars_is_not_on_the_chart() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Tokens);
    for choice in [Choice::Day, Choice::Week, Choice::Month] {
        app.analytics.set_view(choice.view());
        screen(&mut app, 120, 40);
        let grid = app.analytics.grid.get();
        let beyond = (0..40)
            .flat_map(|y| (grid.x + grid.w..120).map(move |x| (x, y)))
            .filter_map(|(x, y)| app.hits.at(x, y))
            .find(|a| matches!(a, Action::AnalyticsPick(_) | Action::AnalyticsChart));
        assert!(beyond.is_none(), "{choice:?}: {beyond:?}");
    }
}

/// Draw one part of the page alone into `area` of a screen.
fn part(area: Rect, draw: impl FnOnce(&mut ratatui::Frame, Rect)) -> Buffer {
    let backend = ratatui::backend::TestBackend::new(100, 24);
    let mut term = Terminal::new(backend).unwrap();
    term.draw(|f| draw(f, area)).unwrap();
    term.backend().buffer().clone()
}

#[test]
fn no_part_panics_or_paints_outside_however_small_it_is() {
    let (_sb, mut app) = demo(true);
    pick(&mut app, "work");
    let span = shown(&app).unwrap();
    let rows = super::cycle_rows(&app);
    for h in 0..14 {
        for w in [0, 1, 2, 8, 84] {
            for (x, y) in [(0, 0), (5, 7)] {
                let area = Rect::new(x, y, w, h);
                let list = |rows: &[super::data::Listed]| {
                    part(area, |f, a| {
                        let mut hits = Default::default();
                        let marks = cycles::Marks {
                            chosen: Some(1),
                            under: None,
                        };
                        cycles::draw(f, a, &app, &mut hits, &Scope::of(&app), rows, marks)
                    })
                };
                let map = part(area, |f, a| {
                    let mut hits = Default::default();
                    super::activity::draw(f, a, &app, &mut hits, &Scope::of(&app), &span)
                });
                for buf in [list(&rows), list(&[]), map] {
                    for cy in 0..24 {
                        for cx in 0..100 {
                            let inside = area.contains((cx, cy).into());
                            let blank = buf[(cx, cy)].symbol() == " ";
                            assert!(inside || blank, "{area:?}: {cx},{cy}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn the_filters_stay_on_the_bar_beside_a_cycle_on_every_tab() {
    let (_sb, mut app) = usage_of_work();
    let cycle = super::filter::cycle_view(&super::cycle_rows(&app), 2).unwrap();
    let back = super::filter::View {
        back: 9,
        ..Choice::Month.view()
    };
    for tab in Tab::usage_tabs() {
        on(&mut app, tab);
        for w in [84, 100, 120] {
            app.analytics.set_view(cycle.clone());
            let text = screen(&mut app, w, 30);
            let chips = " 24hr  7d  30d  3mo  all  cycle ";
            assert!(text.contains(&format!("{chips}· ")), "{tab:?} {w}\n{text}");
            app.analytics.set_view(back.clone());
            let text = screen(&mut app, w, 30);
            assert!(text.contains(chips), "{tab:?} {w}\n{text}");
            target(&app, |a| matches!(a, Action::AnalyticsNow));
        }
    }
}

#[test]
fn the_smallest_screen_gives_its_rows_to_the_tab_and_cuts_no_amount() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Usage);
    pick(&mut app, "work");
    let text = screen(&mut app, 84, 22);
    let line = text.lines().find(|l| l.contains("▌● work")).unwrap();
    assert!(line.contains("38% of the week"), "{text}");
    assert!(line.contains("2 of 4"), "{text}");
    for says in ["c cycles", "100%", "50%", "0%", "▅ read", "B banked"] {
        assert!(text.contains(says), "lacks {says}\n{text}");
    }
    // A taller one has every account again, the values whole.
    let value = |text: &str, name: &str| {
        let of = |l: &&str| l.contains(&format!("● {name}"));
        let row = text.lines().find(of).unwrap();
        let last = row.split_whitespace().rfind(|w| *w != "│").unwrap();
        last.to_string()
    };
    let wide = screen(&mut app, 200, 50);
    assert!(value(&wide, "work").starts_with('$'), "{wide}");
    for (w, h) in [(84, 40), (90, 40), (100, 40), (120, 40)] {
        let text = screen(&mut app, w, h);
        for name in ["work", "side"] {
            assert_eq!(value(&text, name), value(&wide, name), "{w}\n{text}");
        }
        assert!(text.contains("this cycle"), "{w}\n{text}");
    }
    // The arrows still change the account there.
    screen(&mut app, 84, 22);
    key(&mut app, KeyCode::Down);
    assert!(screen(&mut app, 84, 22).contains("▌● side"));
    let at = target(&app, |a| matches!(a, Action::AnalyticsTab(0)));
    click(&mut app, at);
    assert_eq!(app.analytics.tab, Tab::Summary);
}

#[test]
fn every_model_is_named_on_every_width_and_no_two_alike() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Tokens);
    for (w, h) in [(84, 22), (84, 40), (100, 30), (120, 40), (200, 50)] {
        let text = screen(&mut app, w, h);
        for model in ["Opus 4.5", "Sonnet 4.5", "GPT-5.1 Codex"] {
            assert!(text.contains(model), "{w}x{h} lacks {model}\n{text}");
        }
    }
    // Two builds of one model keep their full names; the rest are short.
    let ids = [
        "claude-opus-4-5-20251101",
        "claude-opus-4-5-20260101",
        "claude-sonnet-4-5",
    ];
    assert_eq!(
        fmt::labels(&app, GroupBy::Model, &ids),
        [ids[0], ids[1], "Sonnet 4.5"]
    );
}

#[test]
fn a_bar_short_of_a_week_says_so() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Tokens);
    key(&mut app, KeyCode::Char('w'));
    let span = shown(&app).unwrap();
    let oldest = fmt::days(span.first, span.first + Duration::days(1));
    for (w, h, note) in [
        (84, 22, "* 2 days"),
        (120, 40, "* partial week · 2 days"),
        (200, 50, "* partial week · 2 days"),
    ] {
        let text = screen(&mut app, w, h);
        assert!(text.contains(&format!("{oldest}*")), "{w}\n{text}");
        assert!(text.contains(note), "{w}\n{text}");
    }
    // Whole weeks have nothing to mark.
    app.analytics.set_view(Choice::Week.view());
    assert!(!screen(&mut app, 120, 40).contains("partial week"));
}

#[test]
fn activity_has_its_dates_over_its_numbers_and_a_bracket_under_its_weeks() {
    let (_sb, mut app) = demo(false);
    on(&mut app, Tab::Activity);
    let text = screen(&mut app, 120, 40);
    let dates = shown(&app).unwrap().dates();
    let lines: Vec<&str> = text.lines().collect();
    let heading = format!("{dates} · last 30 days");
    let i = lines.iter().position(|l| l.contains(&heading)).unwrap();
    assert!(lines[i + 1].contains("$"), "{text}");
    let su = lines.iter().position(|l| l.contains("Su ▪")).unwrap();
    assert!(
        lines[su + 1].contains("╰──") && lines[su + 1].contains('╯'),
        "{text}"
    );
    assert!(text.contains("╰─╯ counted below"), "{text}");
}
