//! The page in colour, to look at by eye: made-up accounts, one HTML file a
//! frame. `COLORTERM=truecolor cargo test analytics_frames -- --ignored`
//! writes them into `/tmp/analytics-frames/`; a headless browser turns each
//! into a picture.

use chrono::{DateTime, Utc};
use ratatui::crossterm::event::KeyCode;

use super::data::ResetKind;
use super::tests::{demo, on, pick, side_given_back};
use super::{chart, shown, Choice, GroupBy, Tab};
use crate::tui::app::{Action, App, Page};
use crate::tui::tests::{html, key, screen};

const DIR: &str = "/tmp/analytics-frames";

/// A cell of the picture, in pixels: no taller than the font, so blocks and
/// borders join up as in a terminal. Then the space around the screen.
const CELL: (u16, u16) = (9, 17);
const PAD: u16 = 12;

/// Draw the app and write the frame as `<name>-<w>x<h>.html`. The screen
/// must hold every word of `says`, so a frame shows what its name claims.
fn write(app: &mut App, name: &str, (w, h): (u16, u16), says: &[&str]) {
    let text = screen(app, w, h);
    for word in says {
        assert!(text.contains(word), "{name} {w}x{h} lacks {word}\n{text}");
    }
    let page = frame_html(app, name, w, h);
    std::fs::write(format!("{DIR}/{name}-{w}x{h}.html"), page).unwrap();
}

fn frame_html(app: &mut App, name: &str, w: u16, h: u16) -> String {
    let body = html(app, w, h);
    assert!(body.contains("color:rgb("), "run with COLORTERM=truecolor");
    // Every cell is a box of one size, so a glyph from another font cannot
    // push its row out of line.
    let (cw, ch) = CELL;
    format!(
        "<!doctype html><meta charset=\"utf-8\"><title>{name} {w}x{h}</title><style>\
         body{{margin:0;background:#13161e}}\
         pre{{margin:0;padding:{PAD}px;width:{}px;color:#d6d8e0;\
         font:15px/{ch}px 'DejaVu Sans Mono',monospace}}\
         span{{display:inline-block;width:{cw}px;height:{ch}px;vertical-align:top}}\
         </style>{body}",
        w * cw
    )
}

/// Draw % usage with the crosshair on the cell `t` falls in.
fn read_at(app: &mut App, name: &str, size: (u16, u16), t: DateTime<Utc>, says: &str) {
    screen(app, size.0, size.1);
    let span = shown(app).unwrap();
    let w = app.analytics.grid.get().w;
    app.analytics.cursor = Some(chart::column(span.from, span.to, w, t));
    write(app, name, size, &[says]);
    app.analytics.cursor = None;
}

fn usage_frames(app: &mut App, size: (u16, u16)) {
    on(app, Tab::Usage);
    for (choice, name) in [
        (Choice::Day, "usage-24hr"),
        (Choice::Week, "usage-7d"),
        (Choice::Month, "usage-30d"),
        (Choice::All, "usage-all"),
    ] {
        app.analytics.set_view(choice.view());
        write(app, name, size, &["% used"]);
    }

    app.analytics.set_view(Choice::Month.view());
    key(app, KeyCode::Left);
    key(app, KeyCode::Left);
    write(app, "usage-30d-back-2-steps", size, &["back to now"]);
    key(app, KeyCode::End);

    let series = app.analytics.data.as_ref().unwrap().history["claude-1"]
        .series
        .clone();
    let last = series.points.last().unwrap().t;
    let (a, b) = *series.gaps.iter().max_by_key(|(a, b)| *b - *a).unwrap();
    let mut resets = series.events.iter();
    let unclear = resets.rfind(|e| e.kind == ResetKind::Unclear).unwrap().t;
    // A reading halfway along the cycle in progress.
    let reset = series.events.iter().rfind(|e| e.t < last).unwrap().t;
    let half = reset + (last - reset) / 2;
    let measured = series.points.iter().find(|p| p.t >= half).unwrap().t;
    let pace = last + (series.deadline.unwrap() - last) / 2;
    read_at(app, "readout-measured", size, measured, "▅ measured ");
    read_at(
        app,
        "readout-estimate",
        size,
        a + (b - a) / 2,
        "╌╌ estimate",
    );
    read_at(app, "readout-reset", size, unclear, "58%");
    // The pace is a few hours long: a day shows it, a month hides it.
    app.analytics.set_view(Choice::Day.view());
    read_at(app, "readout-pace", size, pace, "⠶◇ projected pace");

    // Pick the third cycle, then give the table the arrows again.
    app.analytics.set_view(Choice::Month.view());
    for code in [
        KeyCode::Char('c'),
        KeyCode::Down,
        KeyCode::Down,
        KeyCode::Enter,
        KeyCode::Char('c'),
    ] {
        key(app, code);
    }
    write(app, "cycles-focused-picked", size, &["cycle · ", "↑↓"]);
    key(app, KeyCode::Char('c'));
    app.analytics.set_view(Choice::Month.view());
}

/// Every tab with the filter on the cycle in row `row` of the table, for the
/// account `name` or for Overview.
fn cycle_frames(app: &mut App, size: (u16, u16), name: Option<&str>, row: usize) {
    match name {
        Some(name) => pick(app, name),
        None => app.sel[Page::Analytics.index()] = 0,
    }
    app.filter_to_cycle(row);
    let who = name.unwrap_or("overview");
    for tab in Tab::usage_tabs() {
        on(app, tab);
        let tab = format!("{tab:?}").to_lowercase();
        write(app, &format!("cycle-{who}-{tab}"), size, &["cycle · "]);
    }
    app.analytics.set_view(Choice::Month.view());
}

/// The filters and the table over every tab, and where there are no cycles.
fn table_frames(app: &mut App, size: (u16, u16)) {
    cycle_frames(app, size, None, 2);
    // One that began at a restore and ended at a partial reset.
    cycle_frames(app, size, Some("work"), 4);
    app.filter_to_cycle(1);
    pick(app, "team");
    on(app, Tab::Summary);
    write(app, "no-cycles", size, &["no cycles recorded for team"]);
    app.analytics.set_view(Choice::Month.view());
}

fn other_frames(app: &mut App, size: (u16, u16)) {
    app.analytics.set_view(Choice::Month.view());
    on(app, Tab::Usage);
    write(app, "usage-overview", size, &["no readings"]);
    on(app, Tab::Summary);
    write(app, "summary-30d", size, &[" a day"]);
    on(app, Tab::Tokens);
    write(app, "tokens-30d-by-day", size, &[" a day"]);
    key(app, KeyCode::Char('w'));
    write(app, "tokens-30d-by-week", size, &["Nov*"]);
    key(app, KeyCode::Char('w'));
    app.analytics.group = GroupBy::Kind;
    write(app, "tokens-30d-by-kind", size, &["● cache read"]);
    app.analytics.group = GroupBy::Model;
    on(app, Tab::Spaces);
    write(app, "spaces-30d", size, &["herdr spaces"]);
    on(app, Tab::Activity);
    write(app, "activity-30d", size, &["Last 12 months"]);
}

#[test]
#[ignore = "writes pictures of the Analytics page to look at by hand"]
fn analytics_frames() {
    std::fs::create_dir_all(DIR).unwrap();
    for size in [(200, 50), (120, 40)] {
        let (_sb, mut app) = demo(false);
        pick(&mut app, "work");
        usage_frames(&mut app, size);
        // Every account together: more than one model and space to tell apart.
        app.sel[Page::Analytics.index()] = 0;
        other_frames(&mut app, size);
        table_frames(&mut app, size);
        // One test home is alive at a time.
        drop((_sb, app));
        given_back_frames(size);
    }
    smallest_frames();
    grey_frame();
}

/// Every page with a pace mark, after a restore within the week that leaves
/// the side account running out early.
fn given_back_frames(size: (u16, u16)) {
    let (_sb, mut app, _) = side_given_back(40.0);
    for page in [Page::Overview, Page::Usage, Page::Resets] {
        app.dispatch(Action::Go(page));
        let name = format!("given-back-{page:?}").to_lowercase();
        write(&mut app, &name, size, &["side", "40%"]);
    }
    app.dispatch(Action::Go(Page::Analytics));
    pick(&mut app, "side");
    on(&mut app, Tab::Summary);
    write(
        &mut app,
        "given-back-summary",
        size,
        &["runs out", " early"],
    );
}

/// The smallest screen the app draws on, every tab.
fn smallest_frames() {
    let size = (84, 22);
    let (_sb, mut app) = demo(false);
    pick(&mut app, "work");
    usage_frames(&mut app, size);
    app.sel[Page::Analytics.index()] = 0;
    other_frames(&mut app, size);
    table_frames(&mut app, size);
}

/// Without colour, where the shapes alone tell things apart.
fn grey_frame() {
    let (_sb, mut app) = demo(false);
    crate::store::Settings::update(|s| s.theme = "grey".into()).unwrap();
    app.reload();
    pick(&mut app, "work");
    on(&mut app, Tab::Usage);
    write(&mut app, "usage-30d-grey", (120, 40), &["% used"]);
}

#[test]
#[ignore = "writes global reset pages to /tmp/ui-116/tui-frames"]
fn global_reset_frames() {
    use crate::{
        global::{zone::FORMAT, Book},
        harness::Harness,
    };
    let dir = "/tmp/ui-116/tui-frames";
    std::fs::create_dir_all(dir).unwrap();
    for (w, h) in [(160, 48), (84, 24)] {
        let (_sb, mut app) = demo(false);
        let write = |app: &mut App, name: &str, word: &str| {
            let text = screen(app, w, h);
            std::fs::write(format!("{dir}/{name}-{w}x{h}.txt"), &text).unwrap();
            std::fs::write(
                format!("{dir}/{name}-{w}x{h}.html"),
                frame_html(app, name, w, h),
            )
            .unwrap();
            assert!(text.contains(word), "{name} lacks {word}\n{text}");
        };
        let data = app.analytics.data.clone();
        app.dispatch(Action::Go(Page::Resets));
        write(&mut app, "resets-empty", "+ Add a global reset");
        app.dispatch(Action::Go(Page::Analytics));
        app.analytics.data = data;
        pick(&mut app, "work");
        on(&mut app, Tab::Usage);
        app.analytics.set_view(Choice::Cycle.view());
        let at = Utc::now() + chrono::Duration::hours(4);
        Book::save(
            None,
            Harness::Claude,
            &at.format(FORMAT).to_string(),
            "UTC",
            Some("Vendor estimate".into()),
            crate::global::Audience::All,
        )
        .unwrap();
        crate::tui::global::reload(&mut app);
        write(&mut app, "chart", "~ expected");
        let span = shown(&app).unwrap();
        let columns = app.analytics.grid.get().w;
        let time = app.globals.as_ref().unwrap()[0].entry.expected;
        app.analytics.cursor = Some(chart::column(span.from, span.to, columns, time));
        write(&mut app, "chart-readout", "Vendor estimate");
        app.analytics.cursor = None;
        on(&mut app, Tab::Summary);
        write(&mut app, "summary", "~");
        app.dispatch(Action::Go(Page::Resets));
        write(&mut app, "resets", "Vendor estimate");
        Book::save(
            None,
            Harness::Codex,
            &(Utc::now() + chrono::Duration::hours(39))
                .format(FORMAT)
                .to_string(),
            "UTC",
            Some("Second estimate".into()),
            crate::global::Audience::All,
        )
        .unwrap();
        crate::tui::global::reload(&mut app);
        write(&mut app, "resets-two", "● Codex");
        let date = crate::model::landing(time, app.settings.clock_24h);
        assert!(screen(&mut app, w, h).contains(&format!("~{date}")));
        if w < 100 {
            let extra = Book::save(
                None,
                Harness::Claude,
                &(at + chrono::Duration::days(3)).format(FORMAT).to_string(),
                "UTC",
                Some("Later estimate".into()),
                crate::global::Audience::All,
            )
            .unwrap();
            crate::tui::global::reload(&mut app);
            for _ in 0..7 {
                key(&mut app, KeyCode::Down);
            }
            write(&mut app, "resets-scrolled", "Later estimate");
            Book::remove(extra.id).unwrap();
        }
        Book::save(
            Some(2),
            Harness::Codex,
            &(Utc::now() - chrono::Duration::minutes(15))
                .format(FORMAT)
                .to_string(),
            "UTC",
            Some("Still waiting".into()),
            crate::global::Audience::All,
        )
        .unwrap();
        crate::tui::global::reload(&mut app);
        key(&mut app, KeyCode::Home);
        write(&mut app, "overdue", "overdue");
        app.dispatch(Action::Go(Page::Usage));
        write(&mut app, "usage", "~");
        app.dispatch(Action::Go(Page::Overview));
        write(&mut app, "overview", "~");
        app.dispatch(Action::Go(Page::Accounts));
        write(&mut app, "accounts", "Accounts");
        app.dispatch(Action::AccountMenu("claude-1".into()));
        write(&mut app, "account-menu", "Add a global reset");
        key(&mut app, KeyCode::Char('g'));
        write(&mut app, "form", "[x] work");
        key(&mut app, KeyCode::BackTab);
        write(&mut app, "form-accounts", "space tick · a all accounts");
        key(&mut app, KeyCode::Esc);
        app.dispatch(Action::Go(Page::Help));
        for row in (0..350).step_by(8) {
            app.sel[Page::Help.index()] = row;
            if screen(&mut app, w, h).contains("KEYS · RESETS PAGE") {
                app.sel[Page::Help.index()] += 7;
                break;
            }
        }
        write(&mut app, "help", "earlier estimates");
        app.dispatch(Action::Go(Page::Settings));
        let zones = crate::tui::pages::settings::rows(&app)
            .iter()
            .position(|r| r.label == "Reset time zones")
            .unwrap();
        app.sel[Page::Settings.index()] = zones;
        write(&mut app, "settings", "Reset time zones");
    }
}

/// Real dashboard layout with made-up announcements and observations.
#[test]
#[ignore = "writes the global history frames to /tmp/global-history/frames"]
fn global_history_frames() {
    use crate::global::{Arrival, Entry, Member, Status, Target};
    use chrono::Duration;
    let dir = "/tmp/global-history/frames";
    std::fs::create_dir_all(dir).unwrap();
    for (w, h) in [(80, 24), (200, 44)] {
        let (_sb, mut app) = demo(false);
        let write = |app: &mut App, name: &str, word: &str| {
            let text = screen(app, w, h);
            assert!(text.contains(word), "{name} lacks {word}\n{text}");
            std::fs::write(format!("{dir}/{name}-{w}.txt"), text).unwrap();
            std::fs::write(
                format!("{dir}/{name}-{w}.html"),
                frame_html(app, name, w, h),
            )
            .unwrap();
        };
        let member = |key| {
            let a = app.all.get(key).unwrap();
            Member {
                target: Target::of(a),
                name: a.title(),
            }
        };
        let a = member("claude-1");
        let b = member("claude-2");
        let root = member("claude-0");
        let expected = Utc::now() + Duration::hours(1);
        let mut r = Status {
            entry: Entry {
                id: 1,
                agent: "claude".into(),
                accounts: Some(vec![a.target.clone(), b.target.clone()]),
                zone: "PST".into(),
                expected,
                added: expected - Duration::days(2),
                note: Some("Service credit".into()),
                arrivals: vec![],
                unseen: vec![],
                missed: None,
            },
            waiting: vec![a.clone(), b.clone()],
            no_data: vec![],
        };
        let arrival = |member, at| Arrival {
            member,
            at,
            after: at - Duration::minutes(75),
            by: at,
            exact: false,
        };
        app.dispatch(Action::Go(Page::Resets));
        app.globals = Ok(vec![r.clone()]);
        write(&mut app, "box-before", "Service credit");
        let mut all = r.clone();
        all.entry.accounts = None;
        all.waiting.insert(0, root);
        app.globals = Ok(vec![all]);
        write(&mut app, "box-standalone-root", "● root");
        app.dispatch(Action::GlobalAccount("claude-1".into()));
        write(&mut app, "form-standalone-root", "[ ] root");
        key(&mut app, KeyCode::Esc);
        r.entry
            .arrivals
            .push(arrival(a, expected - Duration::hours(2)));
        r.waiting.remove(0);
        app.globals = Ok(vec![r.clone()]);
        write(&mut app, "box-partial", "waiting");
        let partial = r.clone();
        r.entry
            .arrivals
            .push(arrival(b.clone(), expected - Duration::minutes(90)));
        r.waiting.clear();
        r.entry.missed = Some(vec![]);
        app.globals = Ok(vec![r.clone()]);
        write(&mut app, "box-after", "+ Add a global reset");
        assert!(!screen(&mut app, w, h).contains("arrived"));
        app.dispatch(Action::Go(Page::Analytics));
        key(&mut app, KeyCode::Char('H'));
        write(&mut app, "history-empty", "Press g");
        app.globals = Ok(vec![r.clone()]);
        write(&mut app, "history-one", "1 promised");
        assert!(!screen(&mut app, w, h).contains("Average"));
        let mut expired = r.clone();
        expired.entry.accounts = None;
        let mut third = app.reg.get("claude-1").unwrap().clone();
        third.meta.id = 3;
        expired.entry.unseen.push(Member {
            target: Target::of(&third),
            name: "mint".into(),
        });
        app.globals = Ok(vec![expired]);
        key(&mut app, KeyCode::Enter);
        write(
            &mut app,
            "history-expired-login",
            "its login needs renewing",
        );
        key(&mut app, KeyCode::Esc);
        app.globals = Ok(vec![partial.clone()]);
        write(&mut app, "history-partial", "1 partial");
        key(&mut app, KeyCode::Enter);
        write(&mut app, "history-detail", "Between");
        key(&mut app, KeyCode::Esc);
        let mut list = vec![partial];
        for i in 2..=30 {
            let mut row = r.clone();
            let e = &mut row.entry;
            e.id = i;
            e.expected = expected - Duration::days(i as i64 * 2);
            e.added = e.expected - Duration::days(1);
            e.note = Some(
                [
                    "Monthly credit",
                    "Launch week",
                    "Usage adjustment",
                    "Service credit",
                ][i as usize % 4]
                    .into(),
            );
            e.arrivals.clear();
            if i == 2 {
                e.expected = expected + Duration::days(3);
                e.missed = None;
                row.waiting = vec![b.clone()];
            } else if i % 5 == 0 {
                e.missed = Some(vec![b.clone()]);
            } else {
                let minutes = [-210, 35, 90, -40, -110, 0, -62][i as usize % 7];
                let mut seen = arrival(b.clone(), e.expected + Duration::minutes(minutes));
                seen.exact = true;
                e.arrivals.push(seen);
            }
            list.push(row);
        }
        app.globals = Ok(list);
        write(&mut app, "history-30", "1 waiting");
        assert!(screen(&mut app, w, h).contains("30 promised"));
        key(&mut app, KeyCode::End);
        write(&mut app, "history-end", "never came");
    }
}
