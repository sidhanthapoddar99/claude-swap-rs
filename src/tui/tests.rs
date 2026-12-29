//! The dashboard drawn into a text buffer: every page has to fit its frame
//! and show what it is for, at the smallest size and at a roomy one.

use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{
    KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use ratatui::Terminal;
use std::sync::mpsc;

use super::app::{Action, App, Focus, Modal, Msg, Page, Session, Suspend, UpdateCheck};
use super::ui;
use crate::harness::Harness;
use crate::manage::SignIn;
use crate::store::Registry;
use crate::testutil::Sandbox;

pub(crate) fn app() -> (App, mpsc::Receiver<Msg>) {
    let (tx, rx) = mpsc::channel();
    (App::new(tx).unwrap(), rx)
}

pub(crate) fn screen(app: &mut App, w: u16, h: u16) -> String {
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..h {
        for x in 0..w {
            out.push_str(buf[(x, y)].symbol());
        }
        out.push('\n');
    }
    out
}

#[test]
fn the_dashboard_opens_with_healthy_accounts_when_one_file_is_corrupt() {
    let sb = Sandbox::new();
    sb.native(Harness::Claude);
    let account = crate::manage::create(Harness::Claude, "work").unwrap();
    sb.login(&account);
    let dir = crate::paths::account_dir("agy-2");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("settings.json"), "{bad").unwrap();

    let (mut app, _rx) = app();
    assert!(app.reg.get("claude-1").is_some());
    assert!(app.all.get("agy-2").is_none());
    assert_eq!(app.all.next_id(Harness::Agy), 3);
    assert!(app
        .derived
        .checks
        .iter()
        .any(|check| check.title == "agy-2 was skipped"));
    app.dispatch(Action::Go(Page::Accounts));
    let text = screen(&mut app, 84, 22);
    assert!(text.contains("work"), "{text}");
}

pub(crate) fn key(app: &mut App, code: KeyCode) {
    app.on_key(KeyEvent::new(code, KeyModifiers::NONE));
}

fn type_text(app: &mut App, text: &str) {
    for c in text.chars() {
        key(app, KeyCode::Char(c));
    }
}

/// Print every page when `CSWAP_SHOW=1`, to look at the layout by eye:
/// `CSWAP_SHOW=1 cargo test every_page -- --nocapture`.
pub(crate) fn show(name: &str, text: &str) {
    if std::env::var_os("CSWAP_SHOW").is_some() {
        println!("──── {name}\n{text}");
    }
}

#[test]
fn antigravity_groups_fit_the_narrow_usage_and_accounts_columns() {
    let sb = Sandbox::new();
    let mut agy = crate::manage::create(Harness::Agy, "agy-work").unwrap();
    sb.login(&agy);
    let now = chrono::Utc::now();
    let mut snap = crate::harness::agy::parse(
        include_str!("../../tests/fixtures/agy-usage.json"),
        "2026-12-01T08:55:00Z".parse().unwrap(),
    )
    .unwrap()
    .0;
    for w in &mut snap.windows {
        w.resets_at = w
            .window_secs
            .filter(|_| w.resets_at.is_some())
            .map(|secs| now + chrono::Duration::seconds(secs / 2));
    }
    snap.fetched_at = now;
    agy.update(|m| m.refresh.data = Some(snap)).unwrap();
    let (mut app, _rx) = app();
    for page in [Page::Usage, Page::Accounts] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 84, 22);
        show(&format!("Antigravity {page:?}"), &text);
        let other = if page == Page::Accounts {
            "C/GPT"
        } else {
            "Claude & GPT"
        };
        let week = format!("{other} wk");
        let session = format!("{other} 5h");
        for label in ["Gemini wk", "Gemini 5h", &week, &session] {
            assert!(text.contains(label), "{text}");
        }
        for row in text
            .lines()
            .filter(|l| l.contains(&week) || l.contains(&session))
        {
            assert!(row.contains("0%") && !row.contains("reset"), "{row}");
        }
        assert!(text.contains("m models"), "{text}");
        key(&mut app, KeyCode::Char('m'));
        let models = screen(&mut app, 84, 22);
        for name in [
            "Gemini",
            "Claude & GPT",
            "Gemini 4 Neon",
            "Orchestrator (Neon)",
            "Claude Opus 5.5",
            "Claude Sonnet 5.5",
        ] {
            assert!(models.contains(name), "{models}");
        }
        key(&mut app, KeyCode::Esc);
    }
    // A longer list still reaches the second group without a taller terminal.
    agy.update(|m| {
        let models = &mut m.refresh.data.as_mut().unwrap().quota_groups[0].models;
        models.extend((0..20).map(|i| format!("Gemini variant {i}")));
    })
    .unwrap();
    app.reload();
    key(&mut app, KeyCode::Char('m'));
    let initial = screen(&mut app, 84, 22);
    assert!(
        initial.contains("↑↓ scroll") && !initial.contains("Claude Sonnet 5.5"),
        "{initial}"
    );
    key(&mut app, KeyCode::PageDown);
    key(&mut app, KeyCode::PageDown);
    let after_scroll = screen(&mut app, 84, 22);
    assert!(after_scroll.contains("Claude Sonnet 5.5"), "{after_scroll}");
    key(&mut app, KeyCode::Esc);

    app.dispatch(Action::Go(Page::Overview));
    let overview = screen(&mut app, ui::MIN_W, ui::MIN_H);
    assert!(
        overview.contains("agy-work") && !overview.contains("1970"),
        "{overview}"
    );
}

#[test]
fn antigravity_analytics_keeps_the_same_quota_when_the_headline_changes() {
    use crate::model::{QuotaGroup, Snapshot, Window, WindowKind};
    use chrono::{Duration, Utc};

    let sb = Sandbox::new();
    let mut agy = crate::manage::create(Harness::Agy, "agy-work").unwrap();
    sb.login(&agy);
    let now = Utc::now();
    let reset = now + Duration::days(3);
    let snap = |hours_ago, gemini_used, other_used| {
        let window = |label: &str, used, lead| Window {
            label: label.into(),
            kind: if lead {
                WindowKind::Weekly
            } else {
                WindowKind::WeeklyScoped
            },
            used_pct: used,
            resets_at: Some(reset),
            window_secs: Some(7 * 86400),
        };
        let gemini_leads = gemini_used > other_used;
        let mut snap = Snapshot::new(vec![
            window("Gemini", gemini_used, gemini_leads),
            window("Claude & GPT", other_used, !gemini_leads),
        ]);
        snap.fetched_at = now - Duration::hours(hours_ago);
        snap.quota_groups = ["Gemini", "Claude & GPT"]
            .into_iter()
            .map(|label| QuotaGroup {
                label: label.into(),
                models: Vec::new(),
            })
            .collect();
        snap
    };
    let mut unlabelled = snap(18, 5.0, 6.0);
    unlabelled.quota_groups.clear();
    crate::usage::samples::record(
        &agy,
        &unlabelled,
        crate::usage::samples::SampleSource::Dashboard,
        365,
    )
    .unwrap();
    crate::usage::samples::record(
        &agy,
        &snap(12, 40.0, 39.0),
        crate::usage::samples::SampleSource::Dashboard,
        365,
    )
    .unwrap();
    let current = snap(0, 41.0, 97.0);
    assert_eq!(current.weekly().unwrap().label, "Claude & GPT");
    crate::usage::samples::record(
        &agy,
        &current,
        crate::usage::samples::SampleSource::Dashboard,
        365,
    )
    .unwrap();
    agy.update(|m| m.refresh.data = Some(current)).unwrap();

    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Analytics));
    // The row follows Gemini's week, the group auto-pick uses, even though
    // Claude & GPT is fuller now.
    let screen = screen(&mut app, 132, 40);
    let row = screen
        .lines()
        .find(|line| line.contains("agy-work"))
        .unwrap();
    assert!(
        row.contains("41%") && !row.contains("97%") && !row.contains("runs out"),
        "{screen}"
    );
}

#[test]
fn every_page_draws_at_both_sizes_and_shows_its_content() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    let expect: [(Page, &[&str]); 13] = [
        (
            Page::Overview,
            &[
                "Use next",
                "work",
                "Next reset",
                "Spare resets",
                "Attention",
                "RESETS IN",
            ],
        ),
        (
            Page::Usage,
            &[
                "Claude Code",
                "Codex",
                "LIMIT",
                "USED",
                "DATE",
                "Ultra",
                "week",
                "Opus",
                "5h",
                "extra",
                "$12.40 of $50.00",
            ],
        ),
        (
            Page::Accounts,
            &[
                "Add account",
                "Aliases",
                "Login",
                "Renewal",
                "Sign-in",
                "Launch",
                "Usage",
                "Resets",
                "Details",
            ],
        ),
        (
            Page::Root,
            &[
                "AGENT",
                "LOGIN",
                "dev@example.com",
                "Max",
                "SuperGrok",
                "root login",
            ],
        ),
        (Page::Sessions, &["Nothing is running"]),
        (
            Page::Resets,
            &[
                "Spare resets",
                "Weekly resets",
                "Renewals",
                "COUNT",
                "RESET",
                "EXPIRES",
                "DATE",
                "USED",
                "PLAN",
            ],
        ),
        (Page::Sync, &["work", "linked", "private", "settings.json"]),
        (
            Page::Instructions,
            &["Main file", "not set up", "Claude Code", "No main file yet"],
        ),
        (
            Page::Analytics,
            &["Overview", "Summary", "Tokens", "This computer", "AT RESET"],
        ),
        (Page::Health, &["Checks"]),
        (
            Page::Integrations,
            &[
                "herdr",
                "What it adds",
                "same conversation",
                "herdr is not on this machine",
            ],
        ),
        (
            Page::Settings,
            &[
                "Theme",
                "violet",
                "Refresh every",
                "10 min",
                "General",
                "Harness",
                "Shell",
                "Check for updates now",
            ],
        ),
        (
            Page::Help,
            &[
                "STARTING AN AGENT",
                "claude --cswap ",
                "pick the account from a list",
                "claude --cswap=<account>",
                "cswap claude",
                "export CSWAP_CLAUDE=work",
                "WORDS",
            ],
        ),
    ];
    for (w, h) in [(ui::MIN_W, ui::MIN_H), (132, 40)] {
        for (page, words) in expect {
            app.dispatch(Action::Go(page));
            let text = screen(&mut app, w, h);
            show(&format!("{page:?} {w}x{h}"), &text);
            assert!(
                text.contains(page.title()),
                "{page:?} at {w}x{h} has no title"
            );
            // The agent's own login is its "root", never "native". The short
            // windows are listed on the Usage page and in an account's own
            // Usage card, and nowhere else.
            let short = if matches!(page, Page::Usage | Page::Accounts) {
                "5-hour"
            } else {
                "  5h "
            };
            for word in ["native", "Native", "5h window", "5-hour", short] {
                assert!(
                    !text.contains(word),
                    "{page:?} at {w}x{h} says '{word}'\n{text}"
                );
            }
            if w > ui::MIN_W {
                for word in words {
                    assert!(
                        text.contains(word),
                        "{page:?} at {w}x{h} lacks '{word}'\n{text}"
                    );
                }
            }
        }
    }
    // Too small: say so instead of drawing a broken frame.
    let text = screen(&mut app, 60, 12);
    assert!(text.contains("more room"), "{text}");
}

#[test]
fn the_root_logins_are_on_their_own_page_and_nowhere_else() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    // Only cswap's accounts are rows; an agent's own login is not an account.
    assert_eq!(
        app.account_keys(Page::Accounts),
        ["claude-1", "claude-2", "codex-1"]
    );
    assert_eq!(app.root_keys(), ["claude-0", "codex-0", "agy-0", "grok-0"]);
    // What only the root logins have: a login and a plan of their own.
    for page in [
        Page::Overview,
        Page::Usage,
        Page::Accounts,
        Page::Resets,
        Page::Sync,
        Page::Analytics,
    ] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 132, 40);
        for word in ["dev@example.com", "SuperGrok"] {
            assert!(!text.contains(word), "{page:?} shows '{word}'\n{text}");
        }
    }
    app.dispatch(Action::Go(Page::Root));
    let text = screen(&mut app, 132, 40);
    show("root", &text);
    for word in ["Claude Code", "Codex", "Antigravity", "Grok", "47%"] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
}

#[test]
fn every_page_holds_a_frame_with_no_accounts_at_all() {
    let sb = Sandbox::new();
    sb.fake_agents();
    for h in Harness::ALL {
        sb.native(h);
    }
    let (mut app, _rx) = app();
    assert!(app.account_keys(Page::Accounts).is_empty());
    for page in Page::ALL {
        app.dispatch(Action::Go(page));
        for (w, h) in [(ui::MIN_W, ui::MIN_H), (132, 40)] {
            let text = screen(&mut app, w, h);
            assert!(text.contains(page.title()), "{page:?}\n{text}");
        }
    }
    // Every page of accounts says how to get the first one.
    for page in [
        Page::Overview,
        Page::Usage,
        Page::Accounts,
        Page::Resets,
        Page::Analytics,
    ] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 132, 40);
        show(&format!("{page:?}/empty"), &text);
        assert!(
            text.contains("No accounts yet") && text.contains("Press a to add one"),
            "{page:?}\n{text}"
        );
    }
}

#[test]
fn the_account_selected_on_the_accounts_page_is_spelled_out() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Accounts));
    let keys = app.account_keys(Page::Accounts);
    let work = keys
        .iter()
        .position(|k| k == "claude-1")
        .unwrap_or_else(|| panic!("{keys:?}"));
    app.sel[Page::Accounts.index()] = work;
    // Tall enough for every card whole: the details come last and take
    // what is left, so a shorter screen cuts them.
    let text = screen(&mut app, 132, 50);
    show("accounts/work", &text);
    for word in [
        "dev@corp.example",
        "Ultra",
        "claude --cswap=work",
        "accounts/claude-1",
        // Every limit it has, the short one too, and its credits.
        "╭ Usage",
        "LIMIT",
        "week",
        "Opus",
        "5h",
        "$12.40 of $50.00 spent",
        // The resets it holds, in a part of their own.
        "1 to spend",
        "COUNT",
        "weekly",
        // On or off, and the pages that show it: the `v` dialog's table.
        "╭ Enable and show",
        "[x] Enable account",
        "    [x] Overview",
        // The wordy part comes last.
        "Details",
        "monthly · set by hand",
        "Access token lasts",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    // The facts stay a line each: the renewal is a date and a count of days.
    let renewal = text
        .lines()
        .find(|l| l.contains("Renewal") && l.contains("in 12 days"))
        .unwrap_or_else(|| panic!("no renewal line\n{text}"));
    assert!(
        !renewal.contains("monthly") && !renewal.contains("press"),
        "{renewal}"
    );
    // The four parts, in order, with the add button on the last line of the list.
    let at = |word: &str| {
        text.find(word)
            .unwrap_or_else(|| panic!("no '{word}'\n{text}"))
    };
    assert!(at("Login") < at("╭ Usage") && at("╭ Usage") < at("╭ Resets"));
    assert!(at("╭ Resets") < at("╭ Enable and show"));
    assert!(at("╭ Enable and show") < at("╭ Details"));
    // The card says where it shows, so the facts do not.
    assert!(!text.contains(" Shown "), "{text}");
    let rows: Vec<&str> = text.lines().collect();
    let add = rows
        .iter()
        .position(|l| l.contains("+ Add account"))
        .unwrap();
    // The add button is the last line of the list, level with the bottom
    // of the card beside it, and every agent has a box of its own above it.
    assert!(rows[add].contains('╰'), "{text}");
    let boxed = |title: &str, name: &str| {
        let top = rows.iter().position(|l| l.contains(title)).unwrap();
        assert!(rows[top + 1].contains(name) && top < add, "{text}");
    };
    boxed("╭ Claude Code ─", "work");
    boxed("╭ Codex ─", "team");
}

#[test]
fn an_account_is_renamed_and_given_aliases_from_its_page() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Accounts));
    assert_eq!(app.selected_key().as_deref(), Some("claude-1"));

    // e renames. The name cannot be emptied, and cannot be another's.
    key(&mut app, KeyCode::Char('e'));
    for _ in 0..4 {
        key(&mut app, KeyCode::Backspace);
    }
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        &app.modal,
        Some(Modal::Input { error: Some(_), .. })
    ));
    type_text(&mut app, "side");
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        &app.modal,
        Some(Modal::Input { error: Some(_), .. })
    ));
    for _ in 0..4 {
        key(&mut app, KeyCode::Backspace);
    }
    type_text(&mut app, "office");
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());

    // E sets the extra names.
    key(&mut app, KeyCode::Char('E'));
    type_text(&mut app, "w, corp");
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none(), "{:?}", app.modal);
    let reg = Registry::load().unwrap();
    let acc = reg.get("claude-1").unwrap();
    assert_eq!(acc.meta.label, "office");
    assert_eq!(acc.meta.aliases, ["w", "corp"]);
    for name in ["office", "w", "corp", "1"] {
        assert_eq!(reg.find(Harness::Claude, name).unwrap().key(), "claude-1");
    }
    let text = screen(&mut app, 132, 40);
    show("accounts/renamed", &text);
    assert!(
        text.contains("office") && text.contains("w, corp"),
        "{text}"
    );
}

#[test]
fn adding_an_account_asks_for_the_agent_then_a_name_then_hands_over() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('a'));
    let text = screen(&mut app, 132, 40);
    show("add: agent", &text);
    assert!(
        text.contains("Add an account") && text.contains("Claude Code"),
        "{text}"
    );

    // Codex is the second row.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    show("add: name", &text);
    assert!(
        text.contains("New Codex account") && text.contains("Name"),
        "{text}"
    );

    // No name is no account: every account has one.
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        &app.modal,
        Some(Modal::Input { error: Some(_), .. })
    ));
    assert!(app.suspend.is_none());
    // A name that is taken is refused in place.
    type_text(&mut app, "team");
    key(&mut app, KeyCode::Enter);
    assert!(matches!(
        &app.modal,
        Some(Modal::Input { error: Some(_), .. })
    ));
    for _ in 0..4 {
        key(&mut app, KeyCode::Backspace);
    }
    type_text(&mut app, "night");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('1')); // on this device
    assert!(app.modal.is_none());
    let Some(Suspend::Login {
        key: new_key,
        created: true,
        ..
    }) = app.suspend.take()
    else {
        panic!("the sign-in hand-off was not asked for");
    };
    let reg = Registry::load().unwrap();
    assert_eq!(reg.find(Harness::Codex, "night").unwrap().key(), new_key);

    // The sign-in was abandoned: the empty account is taken away again.
    app.after_login(&new_key, true, Ok(false));
    assert!(Registry::load().unwrap().get(&new_key).is_none());
    assert!(app
        .toast
        .as_ref()
        .is_some_and(|t| t.text.contains("Nothing was added")));
}

/// Press `c` on the Claude row of the Defaults page, accept the name on
/// offer, and let the fake agent sign in. Returns the new account's key.
fn account_from_root(app: &mut App) -> String {
    app.dispatch(Action::Go(Page::Root));
    assert_eq!(app.selected_key().as_deref(), Some("claude-0"));
    key(app, KeyCode::Char('c'));
    key(app, KeyCode::Enter);
    key(app, KeyCode::Char('1')); // on this device
    let Some(Suspend::Login {
        key: new_key,
        created: true,
        how: SignIn::Here,
    }) = app.suspend.take()
    else {
        panic!("no hand-off: {:?}", app.modal);
    };
    let mut reg = Registry::load().unwrap();
    let done = crate::manage::sign_in(reg.get_mut(&new_key).unwrap(), SignIn::Here);
    app.after_login(&new_key, true, done);
    new_key
}

#[test]
fn a_root_login_becomes_an_account_by_naming_it_and_signing_in_again() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Root));
    key(&mut app, KeyCode::Char('c'));
    let text = screen(&mut app, 132, 40);
    show("root: make account", &text);
    // The name on offer comes from the login's email, and nothing is copied.
    assert!(
        text.contains("root login") && text.contains("never copies a login"),
        "{text}"
    );
    assert!(
        matches!(&app.modal, Some(Modal::Input { value, .. }) if value == "dev"),
        "{:?}",
        app.modal
    );
    key(&mut app, KeyCode::Esc);

    let new_key = account_from_root(&mut app);
    let reg = Registry::load().unwrap();
    let acc = reg.get(&new_key).unwrap();
    assert_eq!(acc.meta.label, "dev");
    assert_eq!(acc.email(), "new@example.com");
    // Its login is its own: nothing of the root's was copied into it.
    assert!(!acc.is_native());
    assert_eq!(app.page, Page::Accounts);
    assert_eq!(app.selected_key().as_deref(), Some(new_key.as_str()));
}

/// An agent that hides its account stops a removal, but never the taking
/// back of an account whose sign-in did not work out, whichever way.
#[cfg(target_os = "linux")]
#[test]
fn a_new_account_is_taken_back_while_an_agent_hides_its_account() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    account_from_root(&mut app);
    sb.hidden_agent(42, "claude");
    let root = Registry::load().unwrap();
    assert_eq!(crate::sessions::untold(&root, Harness::Claude), [42]);
    for (name, how) in [("twin", 0), ("left", 1), ("broken", 2)] {
        let mut acc = crate::manage::create(Harness::Claude, name).unwrap();
        let key = acc.key();
        let done = match how {
            0 => crate::manage::sign_in(&mut acc, SignIn::Here),
            1 => Ok(false),
            _ => Err(anyhow::anyhow!("no such program")),
        };
        app.after_login(&key, true, done);
        assert!(!acc.dir().exists(), "{name} was kept");
    }
}

#[test]
fn a_new_account_asks_where_to_sign_in_before_it_exists() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    let before = Registry::load().unwrap().accounts.len();
    let name_it = |app: &mut App| {
        key(app, KeyCode::Char('a'));
        key(app, KeyCode::Enter); // Claude Code
        type_text(app, "server");
        key(app, KeyCode::Enter);
    };
    name_it(&mut app);
    let text = screen(&mut app, 132, 40);
    show("where to sign in", &text);
    assert!(
        text.contains("On this device") && text.contains("Remotely"),
        "{text}"
    );
    // Going back leaves nothing behind.
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none() && app.suspend.is_none());
    assert_eq!(Registry::load().unwrap().accounts.len(), before);

    name_it(&mut app);
    key(&mut app, KeyCode::Char('2'));
    assert!(
        matches!(
            &app.suspend,
            Some(Suspend::Login {
                created: true,
                how: SignIn::Remote,
                ..
            })
        ),
        "{:?}",
        app.modal
    );
    assert_eq!(Registry::load().unwrap().accounts.len(), before + 1);
}

#[test]
fn a_login_can_be_held_by_one_account_only() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    // The fake agent always signs in as the same person.
    let first = account_from_root(&mut app);
    assert!(Registry::load().unwrap().get(&first).is_some());

    key(&mut app, KeyCode::Char('a'));
    key(&mut app, KeyCode::Enter); // Claude Code
    type_text(&mut app, "again");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('1')); // on this device
    let Some(Suspend::Login {
        key: second,
        created: true,
        ..
    }) = app.suspend.take()
    else {
        panic!("no hand-off");
    };
    let mut reg = Registry::load().unwrap();
    let done = crate::manage::sign_in(reg.get_mut(&second).unwrap(), SignIn::Here);
    app.after_login(&second, true, done);

    let reg = Registry::load().unwrap();
    assert!(reg.get(&first).is_some());
    assert!(reg.get(&second).is_none(), "the second account was kept");
    assert!(
        app.toast
            .as_ref()
            .is_some_and(|t| t.text.contains("already holds that login")),
        "{:?}",
        app.toast.as_ref().map(|t| &t.text)
    );
}

#[test]
fn the_sessions_page_lists_what_is_running_and_where() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    let now = chrono::Utc::now();
    app.sessions = vec![
        Session {
            key: "claude-1".into(),
            pid: 4242,
            cwd: Some("/srv/api".into()),
            started: Some(now - chrono::Duration::hours(2)),
        },
        Session {
            key: "codex-0".into(),
            pid: 77,
            cwd: None,
            started: None,
        },
    ];
    app.dispatch(Action::Go(Page::Sessions));
    // Going to the page looks again; put the made-up sessions back.
    let made_up = app.sessions.is_empty();
    assert!(made_up || app.sessions.len() == 2);
    app.sessions = vec![
        Session {
            key: "claude-1".into(),
            pid: 4242,
            cwd: Some("/srv/api".into()),
            started: Some(now - chrono::Duration::hours(2)),
        },
        Session {
            key: "codex-0".into(),
            pid: 77,
            cwd: None,
            started: None,
        },
    ];
    let text = screen(&mut app, 132, 40);
    show("sessions", &text);
    for word in [
        "2 running",
        "work",
        "4242",
        "2h",
        "/srv/api",
        "Codex",
        "root",
        "77",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    // Nothing about sessions leaks onto the other pages.
    app.dispatch(Action::Go(Page::Overview));
    let text = screen(&mut app, 132, 40);
    assert!(
        !text.contains("Running now") && !text.contains("4242"),
        "{text}"
    );
}

#[test]
fn keys_move_between_the_menu_and_the_page() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    assert_eq!((app.page, app.focus), (Page::Overview, Focus::Nav));
    key(&mut app, KeyCode::Down);
    assert_eq!(app.page, Page::Usage);
    key(&mut app, KeyCode::Char('4'));
    assert_eq!((app.page, app.focus), (Page::Accounts, Focus::Main));
    key(&mut app, KeyCode::Down);
    assert_eq!(app.row(), 1);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus, Focus::Nav);
    // The pages in the order of the menu: 1 to 9, I for Instructions, i for
    // Integrations, 0 for Settings and ? for Help.
    let keys: String = Page::ALL.iter().map(|p| p.hotkey()).collect();
    assert_eq!(keys, "123456I789i0?");
    key(&mut app, KeyCode::Char('I'));
    assert_eq!(app.page, Page::Instructions);
    key(&mut app, KeyCode::Char('3'));
    assert_eq!(app.page, Page::Resets);
    key(&mut app, KeyCode::Char('5'));
    assert_eq!(app.page, Page::Root);
    key(&mut app, KeyCode::Char('7'));
    assert_eq!(app.page, Page::Sessions);
    key(&mut app, KeyCode::Char('i'));
    assert_eq!((app.page, app.focus), (Page::Integrations, Focus::Main));
    key(&mut app, KeyCode::Char('0'));
    assert_eq!(app.page, Page::Settings);
    // ? opens Help from anywhere, and a second ? goes back.
    key(&mut app, KeyCode::Char('?'));
    assert_eq!((app.page, app.focus), (Page::Help, Focus::Main));
    key(&mut app, KeyCode::Char('?'));
    assert_eq!(app.page, Page::Settings);
    // Escape steps back, and from the menu it quits. `q` is not a key.
    key(&mut app, KeyCode::Char('q'));
    assert!(!app.quit);
    key(&mut app, KeyCode::Char('3'));
    key(&mut app, KeyCode::Esc);
    assert_eq!((app.focus, app.quit), (Focus::Nav, false));
    key(&mut app, KeyCode::Esc);
    assert!(app.quit);
}

#[test]
fn a_page_is_named_by_its_title_in_any_case() {
    for page in Page::ALL {
        assert_eq!(Page::named(&page.title().to_lowercase()), Some(page));
    }
    assert_eq!(Page::named(" Usage "), Some(Page::Usage));
    assert_eq!(Page::named("usages"), None);
}

#[test]
fn a_click_lands_on_what_is_drawn_there() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    let text = screen(&mut app, 132, 40);
    // Find the "Usage" entry of the side menu and click it.
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.chars().take(26).collect::<String>().contains("Usage"))
        .expect("the menu lists Usage");
    let col = line.chars().take_while(|c| *c != 'U').count();
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: col as u16,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!((app.page, app.focus), (Page::Usage, Focus::Main));
    // The wheel moves the selection.
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::ScrollDown,
        column: 60,
        row: 10,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.row(), 1);
    // The key hints at the bottom are clickable too.
    let text = screen(&mut app, 132, 40);
    let (row, line) = text
        .lines()
        .enumerate()
        .find(|(_, l)| l.contains("? help"))
        .expect("the footer lists the help key");
    let col = line.split("? help").next().unwrap().chars().count();
    app.on_mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: col as u16,
        row: row as u16,
        modifiers: KeyModifiers::NONE,
    });
    assert_eq!(app.page, Page::Help);
}

#[test]
fn usage_settings_cycle_and_show_scheduler_state() {
    use crate::tui::pages::settings::{rows, Id};

    let _sandbox = Sandbox::new();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    for (id, expected) in [
        (Id::UsageSampleMinutes, "60 min"),
        (Id::UsageNearResetMinutes, "15 min"),
        (Id::UsageNearResetHours, "12 h"),
    ] {
        let i = rows(&app)
            .iter()
            .position(|row| row.id == Some(id))
            .unwrap();
        app.sel[Page::Settings.index()] = i;
        app.dispatch(Action::SettingChange(0));
        assert_eq!(rows(&app)[i].value, expected);
    }
    app.on_msg(super::app::Msg::UsageService(Ok(
        crate::usage::service::Status {
            installed: true,
            enabled: true,
            last_run: None,
            notice: None,
            history_warning: None,
        },
    )));
    let rows = rows(&app);
    assert_eq!(
        rows.iter()
            .find(|row| row.id == Some(Id::UsageService))
            .unwrap()
            .value,
        "on",
    );
    assert!(rows.iter().any(|row| row
        .group
        .as_ref()
        .is_some_and(|(title, _)| title == "Usage")));
}

#[test]
fn usage_service_keeps_known_state_when_a_toggle_fails() {
    use super::app::Msg;
    use crate::tui::pages::settings::{rows, Id};
    let _sandbox = Sandbox::new();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.on_msg(Msg::UsageService(Ok(crate::usage::service::Status {
        installed: true,
        enabled: true,
        last_run: None,
        notice: None,
        history_warning: None,
    })));
    app.usage_service_busy = true;
    app.on_msg(Msg::UsageService(Err(
        "Scheduler busy.\nSome more details.".into(),
    )));
    assert!(!app.usage_service_busy);
    assert_eq!(app.toast.as_ref().unwrap().text, "Scheduler busy.");
    assert_eq!(
        rows(&app)
            .iter()
            .find(|r| r.id == Some(Id::UsageService))
            .unwrap()
            .value,
        "on"
    );
}

#[cfg(unix)]
#[test]
fn usage_service_invokes_the_replacement_at_the_saved_executable_path() {
    use crate::usage::service::Action;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let installed = dir.path().join("cswap");
    std::fs::write(&installed, "#!/bin/sh\nexit 1\n").unwrap();
    let saved_path = installed.canonicalize().unwrap();
    let old = std::fs::File::open(&installed).unwrap();
    std::fs::remove_file(&installed).unwrap();
    std::fs::write(
        &installed,
        r#"#!/bin/sh
test "$*" = 'usage service status --json' || exit 2
echo '{"enabled":true,"installed":true,"last_run":null,"notice":null}'
"#,
    )
    .unwrap();
    std::fs::set_permissions(&installed, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        super::app::run_usage_service(&saved_path, Action::Status)
            .unwrap()
            .enabled
    );
    drop(old);
}

#[test]
fn settings_change_on_disk() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('0'));
    key(&mut app, KeyCode::Down); // past the theme
    key(&mut app, KeyCode::Right); // refresh every: 10 -> 15
    assert_eq!(crate::store::Settings::load().unwrap().refresh_minutes, 15);

    // One tab holds every agent's options, a group each, after the ones
    // they share. Where a launch starts is not set here.
    key(&mut app, KeyCode::Char(']'));
    let text = screen(&mut app, 132, 60);
    show("settings/harness", &text);
    // The keys that change tab are written beside the tabs: t and T, and
    // the brackets do the same.
    assert!(text.contains("t next tab · T previous"), "{text}");
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(app.settings_tab, 2);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(app.settings_tab, 3);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(app.settings_tab, 4);
    key(&mut app, KeyCode::Char('t'));
    assert_eq!(app.settings_tab, 0);
    key(&mut app, KeyCode::Char('T'));
    assert_eq!(app.settings_tab, 4);
    key(&mut app, KeyCode::Char('T'));
    assert_eq!(app.settings_tab, 3);
    key(&mut app, KeyCode::Char('['));
    assert_eq!(app.settings_tab, 2);
    key(&mut app, KeyCode::Char('['));
    assert_eq!(app.settings_tab, 1);
    for word in [
        "ALL AGENTS",
        "Auto-pick skips above",
        "CLAUDE CODE",
        "CODEX",
        "ANTIGRAVITY",
        "GROK BUILD",
        "Auto-pick the account",
        "Read spare resets",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    assert!(
        !text.contains("starts on") && !text.contains("Wrap `"),
        "{text}"
    );

    // Auto-pick is a switch: on stores `auto`, off goes back to the root login.
    let rows = crate::tui::pages::settings::rows(&app);
    let at = rows
        .iter()
        .position(|r| r.label == "Auto-pick the account")
        .unwrap();
    app.sel[Page::Settings.index()] = at;
    let start = || {
        crate::store::HarnessSettings::load(Harness::Claude)
            .unwrap()
            .start
    };
    key(&mut app, KeyCode::Enter);
    assert_eq!(start(), "auto");
    key(&mut app, KeyCode::Enter);
    assert_eq!(start(), "root");

    // The list is longer than a short screen: the selection stays in view.
    app.sel[Page::Settings.index()] = rows.len() - 1;
    let text = screen(&mut app, ui::MIN_W, ui::MIN_H);
    assert!(text.contains("GROK BUILD"), "{text}");
}

/// The Integrations tab holds herdr's settings, the sleep timer first. The
/// timer steps through its choices and goes round on Enter; while it is off,
/// the two settings that need it are greyed and do not change.
#[test]
fn herdrs_settings_have_a_section_under_integrations() {
    use crate::store::Settings;
    use crate::tui::pages::settings::{rows, tab, Id, Tab};
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('0'));
    let go = |app: &mut App, to: Tab| {
        while tab(app.settings_tab) != to {
            key(app, KeyCode::Char('t'));
        }
    };
    go(&mut app, Tab::Shell);
    assert!(rows(&app).iter().all(|r| !r.label.contains("herdr")));
    go(&mut app, Tab::Integrations);
    let labels: Vec<String> = rows(&app).into_iter().map(|r| r.label).collect();
    assert_eq!(
        labels,
        [
            "Auto sleep after",
            "Keep pinned agents awake",
            "herdr restores asleep",
            "Restore agents at login",
            "herdr save every",
            "herdr keeps to cswap",
            "Show fastgate in the sidebar",
        ]
    );
    for (w, h) in [(ui::MIN_W, ui::MIN_H), (132, 60)] {
        let text = screen(&mut app, w, h);
        show(&format!("settings/integrations {w}×{h}"), &text);
        for word in ["Integrations", "HERDR", "Auto sleep after", "30 min"] {
            assert!(text.contains(word), "missing '{word}'\n{text}");
        }
    }

    let load = || Settings::load().unwrap();
    let pick = |app: &mut App, id: Id| {
        app.sel[Page::Settings.index()] = rows(app).iter().position(|r| r.id == Some(id)).unwrap();
    };
    // Pinned agents stay awake until someone says otherwise.
    assert!(load().herdr_pinned_awake);
    pick(&mut app, Id::HerdrPinnedAwake);
    key(&mut app, KeyCode::Enter);
    assert!(!load().herdr_pinned_awake);
    key(&mut app, KeyCode::Enter);
    assert!(load().herdr_pinned_awake);

    assert_eq!(load().herdr_sleep_minutes, 30);
    pick(&mut app, Id::HerdrSleep);
    for minutes in [60, 120, 360, 1440, 1440] {
        key(&mut app, KeyCode::Right);
        assert_eq!(load().herdr_sleep_minutes, minutes);
    }
    assert!(screen(&mut app, 132, 60).contains("24 h"));
    for minutes in [0, 5, 10] {
        key(&mut app, KeyCode::Enter);
        assert_eq!(load().herdr_sleep_minutes, minutes);
    }
    for minutes in [5, 0, 0] {
        key(&mut app, KeyCode::Left);
        assert_eq!(load().herdr_sleep_minutes, minutes);
    }

    // Off: the two that need the timer say so, and keep their values.
    for id in [Id::HerdrPinnedAwake, Id::HerdrRestoreAsleep] {
        pick(&mut app, id);
        app.toast = None;
        key(&mut app, KeyCode::Enter);
        assert!(app
            .toast
            .as_ref()
            .unwrap()
            .text
            .contains("Auto sleep after"));
        let text = screen(&mut app, 132, 60);
        assert!(
            text.contains("Turn on \"Auto sleep after\" first"),
            "{text}"
        );
    }
    assert!(load().herdr_pinned_awake && load().herdr_restore_asleep);

    pick(&mut app, Id::HerdrSleep);
    key(&mut app, KeyCode::Enter);
    pick(&mut app, Id::HerdrRestoreAsleep);
    key(&mut app, KeyCode::Enter);
    assert!(!load().herdr_restore_asleep);
}

/// The fastgate row of herdr's sidebar is on unless someone turns it off, and
/// greyed where fastgate is not installed. The tab looks for it when shown.
#[test]
fn the_fastgate_row_of_the_sidebar_has_a_setting() {
    use crate::store::Settings;
    use crate::tui::pages::settings::{rows, tab, Id, Tab};
    let sb = Sandbox::new();
    sb.demo();
    let bin = crate::paths::home().join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    for name in crate::platform::program_names("fastgate") {
        let at = bin.join(name);
        std::fs::write(&at, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&at, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('0'));
    assert!(!app.fastgate_found, "looked for before its tab was shown");
    while tab(app.settings_tab) != Tab::Integrations {
        key(&mut app, KeyCode::Char('t'));
    }
    assert!(app.fastgate_found);
    app.sel[Page::Settings.index()] = rows(&app)
        .iter()
        .position(|r| r.id == Some(Id::HerdrFastgate))
        .unwrap();
    let on = || Settings::load().unwrap().herdr_fastgate;
    assert!(on());
    key(&mut app, KeyCode::Enter);
    assert!(!on());
    key(&mut app, KeyCode::Enter);
    assert!(on());

    // Not installed: still there, greyed, and it says why.
    app.fastgate_found = false;
    app.toast = None;
    key(&mut app, KeyCode::Enter);
    assert!(on(), "a greyed row changed");
    let why = "fastgate is not installed";
    assert_eq!(app.toast.as_ref().unwrap().text, why);
    let text = screen(&mut app, 132, 60);
    show("settings/integrations without fastgate", &text);
    assert!(text.contains("Show fastgate in the sidebar"), "{text}");
    assert!(text.contains(why), "{text}");
}

fn permission_row(app: &mut App, id: crate::tui::pages::settings::Id) {
    app.sel[Page::Settings.index()] = crate::tui::pages::settings::rows(app)
        .iter()
        .position(|row| row.id == Some(id))
        .unwrap();
}

#[test]
fn permissions_present_the_launch_choices_in_both_sizes() {
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    for (h, name, contents) in [
        (
            Harness::Claude,
            "settings.json",
            r#"{"permissions":{"defaultMode":"default"}}"#,
        ),
        (
            Harness::Codex,
            "config.toml",
            "sandbox_mode = 'read-only'\napproval_policy = 'on-request'",
        ),
        (
            Harness::Agy,
            "antigravity-cli/settings.json",
            r#"{"agentMode":"","enableTerminalSandbox":false}"#,
        ),
    ] {
        let path = sb.native(h).join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(1));
    assert!(crate::tui::pages::settings::rows(&app)
        .iter()
        .all(|row| !matches!(
            row.id,
            Some(Id::StartMode(_) | Id::Sandbox(_) | Id::TrustFolder(_))
        )));
    app.dispatch(Action::SettingsTab(2));
    for (w, h) in [(84, 22), (120, 36)] {
        let text = screen(&mut app, w, h);
        show(&format!("Permissions {w}×{h}"), &text);
        assert!(text.contains("Trust the folder it starts in"), "{text}");
        assert!(text.contains("Agent default · Manual"), "{text}");
    }
    key(&mut app, KeyCode::End);
    assert!(screen(&mut app, 84, 22).contains("GROK BUILD"));

    for (id, down, option, detail) in [
        (
            Id::StartMode(Harness::Claude),
            5,
            "Auto  AI",
            "A model reviews each tool call",
        ),
        (
            Id::StartMode(Harness::Agy),
            2,
            "Auto  SB",
            "Runs commands without asking",
        ),
        (
            Id::Sandbox(Harness::Codex),
            2,
            "Workspace write",
            "Commands can write in the workspace",
        ),
    ] {
        permission_row(&mut app, id);
        key(&mut app, KeyCode::Enter);
        let before = screen(&mut app, 84, 22);
        assert!(!before.contains(detail), "{before}");
        for _ in 0..down {
            key(&mut app, KeyCode::Down);
        }
        let text = screen(&mut app, 84, 22);
        show(&format!("{id:?} picker"), &text);
        let (highlight, _) = text
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(option) && line.contains('▸'))
            .unwrap_or_else(|| panic!("{text}"));
        let (description, _) = text
            .lines()
            .enumerate()
            .find(|(_, line)| line.contains(detail))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(description > highlight && text.contains("✓"));
        assert_eq!(
            before
                .lines()
                .position(|line| line.contains("SB needs sandbox")),
            text.lines()
                .position(|line| line.contains("SB needs sandbox")),
        );
        key(&mut app, KeyCode::Esc);
        assert!(app.modal.is_none());
    }
}

fn mouse_at(text: &str, label: &str, kind: MouseEventKind) -> MouseEvent {
    let (y, line) = text
        .lines()
        .enumerate()
        .find(|(_, line)| line.contains(label))
        .unwrap_or_else(|| panic!("missing {label} in {text}"));
    let x = line.split(label).next().unwrap().chars().count();
    MouseEvent {
        kind,
        column: x as u16,
        row: y as u16,
        modifiers: KeyModifiers::NONE,
    }
}

#[test]
fn permission_mouse_events_preview_without_leaking_to_the_background() {
    use crate::store::HarnessSettings;
    use crate::tui::pages::settings::Id;
    let _sb = Sandbox::new();
    let h = Harness::Claude;
    let saved = || HarnessSettings::load(h).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::TrustFolder(h));
    let text = screen(&mut app, 84, 22);
    let click = MouseEventKind::Down(MouseButton::Left);
    let trust = mouse_at(&text, "Trust the folder it starts in", click);
    app.on_mouse(mouse_at(&text, "Start in", click));
    // The rest of the queued events arrive before a new frame.
    app.on_mouse(trust);
    app.on_mouse(trust);
    assert!(!saved().trust_folder);
    assert!(matches!(&app.modal, Some(Modal::Permissions { title, .. })
        if title == "Claude Code · Start in"));

    let text = screen(&mut app, 84, 22);
    app.on_mouse(mouse_at(&text, "Auto  AI", MouseEventKind::Moved));
    assert!(saved().start_mode.is_none());
    let text = screen(&mut app, 84, 22);
    assert!(text.contains("A model reviews each tool call"));

    let accept = mouse_at(&text, "Accept edits", click);
    app.on_mouse(accept);
    assert!(saved().start_mode.is_none());
    let text = screen(&mut app, 84, 22);
    assert!(text.contains("Edits files in the workspace without asking."));
    app.on_mouse(accept);
    assert!(app.modal.is_none());
    assert_eq!(saved().start_mode.as_deref(), Some("acceptEdits"));
}

#[test]
fn codex_sandbox_picker_shows_the_sandbox_bundled_with_old_modes() {
    use crate::store::HarnessSettings;
    use crate::tui::pages::settings::Id;
    let _sb = Sandbox::new();
    let h = Harness::Codex;
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    for (mode, expected) in [
        ("bypass", "Full access (sandbox off)"),
        ("approve-for-me", "Workspace write"),
    ] {
        HarnessSettings::update(h, |hs| {
            hs.start_mode = Some(mode.into());
            hs.sandbox = Some("read-only".into());
        })
        .unwrap();
        app.reload();
        permission_row(&mut app, Id::Sandbox(h));
        assert!(screen(&mut app, 84, 22).contains(&format!("{expected} · set by mode")));
        key(&mut app, KeyCode::Enter);
        let Some(Modal::Permissions { items, current, .. }) = &app.modal else {
            panic!("expected a sandbox picker");
        };
        assert_eq!(items[*current].label, expected);
        let read_only = items
            .iter()
            .position(|item| item.label == "Read only")
            .unwrap();
        assert!(!items[read_only].enabled && !items[0].enabled);
        assert!(items[read_only].detail.contains("Change Start in"));
        app.dispatch(Action::ModalPick(read_only));
        assert!(app.modal.is_some());
        assert_eq!(
            HarnessSettings::load(h).unwrap().sandbox.as_deref(),
            Some("read-only")
        );
        key(&mut app, KeyCode::Esc);
    }
}

#[test]
fn confirming_a_codex_mode_sandbox_preserves_the_fallback_used_after_leaving_it() {
    use crate::store::{Account, AccountMeta, HarnessSettings};
    use crate::tui::pages::settings::Id;

    let _sb = Sandbox::new();
    let h = Harness::Codex;
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    for (mode, steps) in [("bypass", 6), ("approve-for-me", 4)] {
        HarnessSettings::update(h, |hs| {
            hs.start_mode = Some(mode.into());
            hs.sandbox = Some("read-only".into());
        })
        .unwrap();
        app.reload();

        permission_row(&mut app, Id::Sandbox(h));
        key(&mut app, KeyCode::Enter);
        key(&mut app, KeyCode::Enter);
        assert!(app.modal.is_none());
        assert_eq!(
            HarnessSettings::load(h).unwrap().sandbox.as_deref(),
            Some("read-only")
        );

        permission_row(&mut app, Id::StartMode(h));
        key(&mut app, KeyCode::Enter);
        for _ in 0..steps {
            key(&mut app, KeyCode::Up);
        }
        key(&mut app, KeyCode::Enter);
        let saved = HarnessSettings::load(h).unwrap();
        let account = Account {
            harness: h,
            meta: AccountMeta::default(),
        };
        let mut command = std::process::Command::new("codex");
        crate::harness::launch::apply(&mut command, &account, &saved, &["probe".to_string()])
            .unwrap();
        assert_eq!(
            command.get_args().collect::<Vec<_>>(),
            [
                "--ask-for-approval",
                "on-request",
                "--sandbox",
                "read-only",
                "probe"
            ]
        );
    }
}

#[test]
fn grok_sandbox_picker_distinguishes_an_override_from_the_saved_choice() {
    use crate::store::HarnessSettings;
    use crate::tui::pages::settings::Id;
    let _sb = Sandbox::new();
    let h = Harness::Grok;
    std::env::set_var("GROK_SANDBOX", "off");
    HarnessSettings::update(h, |hs| hs.sandbox = Some("read-only".into())).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::Sandbox(h));
    let text = screen(&mut app, 84, 22);
    assert!(
        text.contains("Off via GROK_SANDBOX · saved Read only"),
        "{text}"
    );
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 84, 22);
    assert!(
        text.contains("This shell uses Off from GROK_SANDBOX."),
        "{text}"
    );
    assert!(text.contains("✓ saved"));
    let Some(Modal::Permissions {
        items,
        marks,
        current,
        ..
    }) = &app.modal
    else {
        panic!("expected a sandbox picker");
    };
    assert_eq!(items[*current].label, "Read only");
    assert_eq!(items[0].label, "Agent default · Off");
    assert_eq!(
        marks[0].safety,
        Some(crate::harness::launch::Safety::Unchecked)
    );
    std::env::remove_var("GROK_SANDBOX");
}

#[test]
fn grok_agent_default_describes_the_config_used_without_the_shell_override() {
    use crate::store::HarnessSettings;
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    let h = Harness::Grok;
    let managed = crate::manage::create(h, "work")
        .unwrap()
        .config_dir()
        .join("config.toml");
    for path in [sb.native(h).join("config.toml"), managed.clone()] {
        std::fs::write(path, "[sandbox]\nprofile = 'off'").unwrap();
    }
    std::env::set_var("GROK_SANDBOX", "read-only");
    HarnessSettings::update(h, |hs| hs.sandbox = Some("workspace".into())).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::Sandbox(h));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Up);
    let text = screen(&mut app, 84, 22);
    assert!(text.contains("Agent default · Off"), "{text}");
    assert!(
        text.contains("This shell uses Read only from GROK_SANDBOX."),
        "{text}"
    );
    assert!(
        text.contains("With the override unset: Commands run with no sandbox."),
        "{text}"
    );
    key(&mut app, KeyCode::Enter);
    assert!(HarnessSettings::load(h).unwrap().sandbox.is_none());

    std::fs::write(managed, "[sandbox]\nprofile = 'strict'").unwrap();
    app.reload();
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 84, 22);
    assert!(
        text.contains("Agent default · differs by account"),
        "{text}"
    );
    assert!(
        text.contains("This shell uses Read only from GROK_SANDBOX."),
        "{text}"
    );
    key(&mut app, KeyCode::Esc);

    std::env::remove_var("GROK_SANDBOX");
    app.reload();
    let text = screen(&mut app, 84, 22);
    assert!(
        text.contains("Agent default · differs by account"),
        "{text}"
    );
}

#[test]
fn long_codex_permission_profiles_are_distinguishable_in_picker_details() {
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    let cfg = sb.native(Harness::Codex).join("config.toml");
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    for repeats in [4, 20] {
        for suffix in ["audit-only", "audit-edit"] {
            let name = format!(
                "company-production-{}{suffix}",
                "permission-profile-".repeat(repeats)
            );
            std::fs::write(
                &cfg,
                format!("default_permissions = '{name}'\n[permissions.'{name}']\nextends = ':read-only'\n"),
            ).unwrap();
            app.reload();
            permission_row(&mut app, Id::Sandbox(Harness::Codex));
            key(&mut app, KeyCode::Enter);
            let text = screen(&mut app, 84, 22);
            let mut named = text
                .lines()
                .filter(|line| line.contains("company-production-"));
            let option = named.next().unwrap();
            assert!(
                option.contains("Agent default · ") && option.contains(suffix),
                "{text}"
            );
            let detail = named.next().unwrap();
            if repeats == 20 {
                assert!(name.len() > 4 * 84);
                assert!(detail.contains('…') && detail.contains(suffix), "{text}");
            } else {
                assert!(!detail.contains('…'), "{text}");
                assert!(
                    text.lines()
                        .filter(|line| !line.contains("Agent default"))
                        .any(|line| line.contains(suffix)),
                    "{text}"
                );
            }
            key(&mut app, KeyCode::Esc);
        }
    }
}

fn codex_profile_picker_at_minimum_size(name: &str) -> String {
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    let h = Harness::Codex;
    let quoted = serde_json::to_string(name).unwrap();
    std::fs::write(
        sb.native(h).join("config.toml"),
        format!("default_permissions = {quoted}\n[permissions.{quoted}]\nextends = ':read-only'\n"),
    )
    .unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::Sandbox(h));
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 84, 22);
    assert!(matches!(&app.modal, Some(Modal::Permissions { .. })));
    text
}

#[test]
fn codex_profile_picker_renders_both_lines_of_an_emoji_name() {
    for suffix in ["-audit-tail", "-edit-tail"] {
        let text =
            codex_profile_picker_at_minimum_size(&format!("build-{}{suffix}", "⚙️".repeat(40)));
        let option = text
            .lines()
            .find(|line| line.contains("Agent default · build-"))
            .unwrap();
        assert!(option.contains(suffix) && option.contains('✓'), "{text}");
        let mut details = text
            .lines()
            .skip_while(|line| !line.contains("build-") || line.contains("Agent default"));
        let first = details.next().unwrap();
        let second = details.next().unwrap();
        assert!(!first.contains('…') && second.contains(suffix), "{text}");
        assert_eq!(
            first.matches("⚙️").count() + second.matches("⚙️").count(),
            40
        );
    }
}

#[test]
fn codex_profile_picker_replaces_escaped_tabs_and_stays_open() {
    let text = codex_profile_picker_at_minimum_size(&format!("team-{}-tail", "\t".repeat(80)));
    let option = text
        .lines()
        .find(|line| line.contains("Agent default · team-"))
        .unwrap();
    assert!(
        text.contains("Codex · Sandbox") && option.contains('✓'),
        "{text}"
    );
    assert!(option.contains("-tail") && option.contains('�'), "{text}");
    assert!(
        text.lines()
            .any(|line| !line.contains("Agent default") && line.contains("�-tail")),
        "{text}"
    );
    assert!(!text.contains('\t'), "{text}");
}

#[test]
fn permission_picks_save_compatible_settings_and_enforce_sandbox_requirements() {
    use crate::store::HarnessSettings;
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    std::fs::create_dir_all(sb.native(Harness::Agy).join("antigravity-cli")).unwrap();
    let h = Harness::Agy;
    let saved = || HarnessSettings::load(h).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::TrustFolder(h));
    key(&mut app, KeyCode::Enter);
    assert!(saved().trust_folder);
    permission_row(&mut app, Id::StartMode(h));
    key(&mut app, KeyCode::Right);
    assert!(app.modal.is_none() && saved().start_mode.is_none());
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Esc);
    assert!(saved().start_mode.is_none());

    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('j'));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(saved().start_mode.as_deref(), Some("auto"));
    assert_eq!(saved().sandbox.as_deref(), Some("on"));
    assert!(app
        .toast
        .as_ref()
        .unwrap()
        .text
        .contains("Sandbox set to On"));
    let path = crate::paths::harness_settings("agy");
    let record = crate::fsx::read_json::<serde_json::Value>(&path)
        .unwrap()
        .unwrap();
    assert_eq!(record["start_mode"], "auto");
    assert_eq!(record["sandbox"], "on");
    assert_eq!(record["trust_folder"], true);
    assert!(record.get("sandbox_chosen").is_none());

    permission_row(&mut app, Id::Sandbox(h));
    key(&mut app, KeyCode::Enter);
    match &app.modal {
        Some(Modal::Permissions { items, current, .. }) => {
            assert_eq!(items[*current].label, "On (if supported)");
            let off = items.iter().find(|item| item.label == "Off").unwrap();
            assert!(!off.enabled && off.detail.contains("Auto"), "{off:?}");
        }
        _ => panic!("sandbox picker did not open"),
    }
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_some() && saved().sandbox.as_deref() == Some("on"));
    key(&mut app, KeyCode::Esc);
    permission_row(&mut app, Id::StartMode(h));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(saved().start_mode.as_deref(), Some("plan"));
    permission_row(&mut app, Id::Sandbox(h));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Enter);
    assert_eq!(saved().sandbox.as_deref(), Some("off"));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Char('k'));
    key(&mut app, KeyCode::Enter);
    assert!(saved().sandbox.is_none());
    let record = crate::fsx::read_json::<serde_json::Value>(&path)
        .unwrap()
        .unwrap();
    assert_eq!(record.get("sandbox"), Some(&serde_json::Value::Null));

    let h = Harness::Codex;
    permission_row(&mut app, Id::StartMode(h));
    key(&mut app, KeyCode::Enter);
    for _ in 0..5 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    let settings = HarnessSettings::load(h).unwrap();
    assert_eq!(settings.start_mode.as_deref(), Some("approve-for-me"));
    assert_eq!(settings.sandbox, None);
    permission_row(&mut app, Id::Sandbox(h));
    key(&mut app, KeyCode::Enter);
    let Some(Modal::Permissions { items, .. }) = &app.modal else {
        panic!("sandbox picker did not open");
    };
    assert!(
        !items
            .iter()
            .find(|item| item.label == "Read only")
            .unwrap()
            .enabled
    );
    assert!(
        !items
            .iter()
            .find(|item| item.label.starts_with("Full access"))
            .unwrap()
            .enabled
    );
}

#[test]
fn displayed_agent_defaults_are_scoped_to_the_configs_and_cached_until_reload() {
    use crate::tui::pages::settings::Id;
    let sb = Sandbox::new();
    let native = sb.native(Harness::Claude).join("settings.json");
    let work = crate::manage::create(Harness::Claude, "work").unwrap();
    let managed = work.config_dir().join("settings.json");
    let manual = r#"{"permissions":{"defaultMode":"manual"},"sandbox":{"enabled":true}}"#;
    std::fs::write(&native, manual).unwrap();
    std::fs::write(&managed, manual).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    permission_row(&mut app, Id::StartMode(Harness::Claude));
    let label = |app: &App| {
        crate::tui::pages::settings::rows(app)[app.row()]
            .value
            .clone()
    };
    assert_eq!(label(&app), "Agent default · Manual");
    std::fs::write(&managed, r#"{"permissions":{"defaultMode":"plan"}}"#).unwrap();
    assert_eq!(label(&app), "Agent default · Manual");
    app.reload();
    assert_eq!(label(&app), "Agent default · differs by account");
    std::fs::write(&managed, "{ invalid").unwrap();
    app.reload();
    assert_eq!(label(&app), "Agent default · unknown");

    permission_row(&mut app, Id::Sandbox(Harness::Agy));
    assert_eq!(label(&app), "Agent default · On in Auto");
    let grok = sb.native(Harness::Grok);
    std::fs::create_dir_all(&grok).unwrap();
    std::fs::write(
        grok.join("config.toml"),
        "[auto_mode]\nenabled = false\n[sandbox]\nprofile = 'strict'\n",
    )
    .unwrap();
    app.reload();
    permission_row(&mut app, Id::StartMode(Harness::Grok));
    assert_eq!(label(&app), "Agent default · Ask");
    permission_row(&mut app, Id::Sandbox(Harness::Grok));
    assert_eq!(label(&app), "Agent default · Strict");
}

#[test]
fn an_update_check_can_be_asked_for_and_says_what_it_found() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, rx) = app();
    key(&mut app, KeyCode::Char('0'));
    let rows = crate::tui::pages::settings::rows(&app);
    let at = rows
        .iter()
        .position(|r| r.label == "Check for updates now")
        .unwrap();
    app.sel[Page::Settings.index()] = at;
    let have = env!("CARGO_PKG_VERSION");
    assert!(screen(&mut app, 132, 40).contains(&format!("you have {have}")));

    // The tests run offline: the check says it could not tell, and never
    // that this is the newest.
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.update, UpdateCheck::Checking);
    let msg = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the check never answered");
    app.on_msg(msg);
    assert!(
        matches!(app.update, UpdateCheck::Failed(_)),
        "{:?}",
        app.update
    );
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("could not check"), "{text}");
    assert!(text.contains("offline"), "{text}");

    // What the two answers look like.
    app.on_msg(Msg::UpdateChecked(Ok(None)));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains(&format!("{have} is the newest")), "{text}");
    app.on_msg(Msg::UpdateChecked(Ok(Some("99.0.0".into()))));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("99.0.0 is out"), "{text}");
    assert!(text.contains("Install update"), "{text}");
}

#[test]
fn settings_update_shows_availability_progress_errors_and_restart() {
    use crate::tui::app::UpdateInstall;
    use crate::update::{Installed, Progress};

    let sb = Sandbox::new();
    sb.demo();
    let (mut app, rx) = app();
    key(&mut app, KeyCode::Char('0'));
    let install_row = |app: &App| {
        crate::tui::pages::settings::rows(app)
            .into_iter()
            .find(|r| r.label == "Install update")
            .unwrap()
    };
    assert!(install_row(&app).id.is_none());
    app.on_msg(Msg::UpdateChecked(Ok(Some("99.0.0".into()))));
    assert!(install_row(&app).id.is_some());

    app.install_update();
    assert!(matches!(
        app.update_install,
        UpdateInstall::Working(Progress::Downloading)
    ));
    let msg = rx.recv_timeout(std::time::Duration::from_secs(20)).unwrap();
    app.on_msg(msg);
    assert!(install_row(&app).help.contains("offline"));

    app.on_msg(Msg::UpdateProgress(Progress::Verifying));
    assert!(install_row(&app).id.is_none());
    assert!(install_row(&app).value.contains("Verifying"));
    app.on_msg(Msg::UpdateProgress(Progress::Installing));
    assert!(install_row(&app).value.contains("Installing"));
    app.on_msg(Msg::UpdateProgress(Progress::Refreshing));
    assert!(install_row(&app).value.contains("Refreshing"));

    let exe = sb.root().join("cswap");
    app.modal = Some(crate::tui::app::Modal::Info {
        title: "Already open".into(),
        body: vec!["Keep this dialog open until dismissed.".into()],
    });
    app.on_msg(Msg::UpdateInstalled(Ok(Installed {
        version: "99.0.0".into(),
        exe: exe.clone(),
        refresh: Err(anyhow::anyhow!("sample refresh error")),
    })));
    let rendered = screen(&mut app, 132, 40);
    assert!(rendered.contains("Already open"), "{rendered}");
    assert!(!rendered.contains("is out: cswap update"), "{rendered}");
    assert!(app
        .toast
        .as_ref()
        .unwrap()
        .text
        .contains("Extension report"));
    key(&mut app, KeyCode::Esc);
    let at = crate::tui::pages::settings::rows(&app)
        .iter()
        .position(|r| r.label == "Extension report")
        .unwrap();
    app.sel[Page::Settings.index()] = at;
    key(&mut app, KeyCode::Enter);
    let rendered = screen(&mut app, 132, 40);
    assert!(rendered.contains("sample refresh error"), "{rendered}");
    assert!(rendered.contains("cswap extensions refresh"), "{rendered}");
    key(&mut app, KeyCode::Esc);

    let report = serde_json::from_str(
        r#"{"extensions":[
      {"extension":"herdr layout","status":"current"},
      {"extension":"cswap skill","status":"current"},
      {"extension":"Usage service","status":"current"},
      {"extension":"PATH shims","status":"current"},
      {"extension":"Shell integration","status":"current"}
    ]}"#,
    )
    .unwrap();
    app.on_msg(Msg::ExtensionsRefreshed(Ok(report)));
    let rendered = screen(&mut app, 84, 22);
    assert!(
        rendered.contains("Usage service: already current"),
        "{rendered}"
    );
    assert!(
        rendered.contains("Shell integration: already current"),
        "{rendered}"
    );
    key(&mut app, KeyCode::Esc);
    let row = crate::tui::pages::settings::rows(&app)
        .into_iter()
        .find(|r| {
            r.label
                == if cfg!(unix) {
                    "Restart cswap"
                } else {
                    "Install update"
                }
        })
        .unwrap();
    assert!(row.help.contains("Installed extensions are current."));
    #[cfg(unix)]
    {
        app.install_update();
        assert!(
            matches!(app.exit, Some(crate::tui::app::Exit::Restart { exe: ref path }) if path == &exe)
        );
    }
    #[cfg(windows)]
    assert!(install_row(&app)
        .value
        .contains("Restart cswap to use 99.0.0"));
}

#[cfg(unix)]
#[test]
fn path_shims_are_turned_on_and_off_from_the_shell_tab() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('0'));
    key(&mut app, KeyCode::Char(']'));
    key(&mut app, KeyCode::Char(']'));
    key(&mut app, KeyCode::Char(']'));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("OTHER PROGRAMS"), "{text}");
    let row = text.lines().find(|l| l.contains("PATH shims   ")).unwrap();
    assert!(row.contains("off"), "{row}");

    // The row comes after the shells. Enter opens the boxes, none ticked.
    let at = app.derived.shells.len();
    app.sel[Page::Settings.index()] = at;
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    show("settings/shims dialog", &text);
    assert!(text.contains("Agents with a PATH shim"), "{text}");
    assert!(text.contains("[ ] claude"), "{text}");
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Enter);

    // Saved: the link, the line in the login shell's file, and what to do next.
    let text = screen(&mut app, 132, 40);
    show("settings/shims on", &text);
    assert!(text.contains("PATH shims are on for claude"), "{text}");
    assert!(
        text.contains("Added the PATH line to ~/.zprofile"),
        "{text}"
    );
    assert!(text.contains("hc server restart --fresh"), "{text}");
    assert_eq!(crate::store::Settings::load().unwrap().shims, ["claude"]);
    let link = crate::shim::dir().join("claude");
    assert!(std::fs::symlink_metadata(&link).unwrap().is_symlink());
    let zprofile = crate::paths::home().join(".zprofile");
    assert!(std::fs::read_to_string(&zprofile)
        .unwrap()
        .contains(".cswap/shims"));
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    let text = screen(&mut app, 132, 40);
    let row = text.lines().find(|l| l.contains("PATH shims   ")).unwrap();
    assert!(row.contains("claude"), "{row}");

    // The shim covers every shell, so each shell shows claude as integrated
    // and its tick there is locked, with the reason beside it.
    let zsh = app
        .derived
        .shells
        .iter()
        .position(|s| s.name == "zsh")
        .unwrap();
    assert!(app.derived.shells[zsh].wraps(Harness::Claude));
    assert!(!app.derived.shells[zsh].wraps(Harness::Codex));
    app.sel[Page::Settings.index()] = zsh;
    let text = screen(&mut app, 132, 40);
    show("settings/shell with a shim", &text);
    assert!(text.contains("tick here is locked"), "{text}");
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    show("settings/shell dialog with a shim", &text);
    assert!(text.contains("PATH shim is on"), "{text}");
    key(&mut app, KeyCode::Char(' ')); // claude: locked, stays ticked
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' ')); // codex
    key(&mut app, KeyCode::Enter);
    // Only the choice that was open is stored: claude is not put on the list.
    assert_eq!(
        crate::store::Settings::load().unwrap().shells["zsh"],
        ["codex"]
    );
    assert!(app.derived.shells[zsh].wraps(Harness::Claude));
    app.modal = None;

    // Unticked and saved, it is all gone again.
    app.sel[Page::Settings.index()] = at;
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app, 132, 40).contains("[x] claude"));
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("PATH shims are off"), "{text}");
    assert!(text.contains("out of ~/.zprofile"), "{text}");
    assert!(crate::store::Settings::load().unwrap().shims.is_empty());
    assert!(!crate::shim::dir().exists() && !zprofile.exists());
    // The shell's own list is what counts again.
    key(&mut app, KeyCode::Enter);
    assert!(!app.derived.shells[zsh].wraps(Harness::Claude));
    assert!(app.derived.shells[zsh].wraps(Harness::Codex));
}

#[test]
fn the_shell_tab_lists_shells_and_a_dialog_wraps_agents_in_one() {
    let sb = Sandbox::new();
    sb.demo();
    sb.fake_agents();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('0'));
    key(&mut app, KeyCode::Char(']'));
    key(&mut app, KeyCode::Char(']'));
    key(&mut app, KeyCode::Char(']'));
    let text = screen(&mut app, 132, 40);
    show("settings/shell", &text);
    for word in [
        "INTEGRATION",
        "SHELL",
        "INTEGRATED",
        "NOT INTEGRATED",
        "zsh",
        "yours",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    // The rc file does not load cswap yet, so zsh wraps nothing.
    let zsh = app
        .derived
        .shells
        .iter()
        .position(|s| s.name == "zsh")
        .unwrap();
    assert_eq!(app.derived.shells[zsh].loaded, Some(false));
    assert!(!app.derived.shells[zsh].wraps(Harness::Claude));
    let rc = crate::shell::rc_file("zsh").unwrap();
    assert!(!rc.exists());

    // Enter opens the boxes. Nothing is ticked, and escape changes nothing.
    app.sel[Page::Settings.index()] = zsh;
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    show("settings/shell dialog", &text);
    assert!(text.contains("Agents wrapped in zsh"), "{text}");
    assert!(text.contains("saving adds one line to ~/.zshrc"), "{text}");
    assert!(
        text.contains("[ ] claude") && text.contains("[ ] codex"),
        "{text}"
    );
    key(&mut app, KeyCode::Char(' '));
    let text = screen(&mut app, 132, 40);
    assert!(
        text.contains("[x] claude") && text.contains("not saved"),
        "{text}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none() && !rc.exists());
    assert!(crate::store::Settings::load().unwrap().shells.is_empty());

    // Tick two and save: the list is stored and the line is added once.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char(' ')); // claude
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' ')); // codex
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none(), "{:?}", app.modal);
    let saved = crate::store::Settings::load().unwrap();
    assert_eq!(saved.shells["zsh"], ["claude", "codex"]);
    let text = std::fs::read_to_string(&rc).unwrap();
    assert_eq!(text.matches("cswap shell-init zsh").count(), 1, "{text}");
    let toast = app
        .toast
        .as_ref()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(
        toast.contains("zsh now wraps claude, codex") && toast.contains("~/.zshrc"),
        "{toast}"
    );
    assert!(app.derived.shells[zsh].wraps(Harness::Claude));
    assert!(!app.derived.shells[zsh].wraps(Harness::Grok));

    // Opened again, what is saved is ticked. Unticking one and saving
    // unwraps it, and the rc file is left as it is.
    key(&mut app, KeyCode::Enter);
    let dialog = screen(&mut app, 132, 40);
    assert!(
        dialog.contains("[x] claude") && dialog.contains("[x] codex"),
        "{dialog}"
    );
    assert!(dialog.contains("~/.zshrc loads cswap"), "{dialog}");
    key(&mut app, KeyCode::Char(' ')); // claude off
    key(&mut app, KeyCode::Enter);
    assert_eq!(
        crate::store::Settings::load().unwrap().shells["zsh"],
        ["codex"]
    );
    assert_eq!(std::fs::read_to_string(&rc).unwrap(), text);
    // What `cswap shell-init zsh` prints follows the list.
    let agents = crate::shell::chosen(&crate::store::Settings::load().unwrap(), "zsh", |_| true);
    assert_eq!(agents, [Harness::Codex]);
}

#[test]
fn an_account_is_made_the_default_and_wears_a_star_before_its_name() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Accounts));
    app.focus = Focus::Main;
    let text = screen(&mut app, 132, 40);
    // Nothing is starred while the root login is the default; the section says so.
    assert!(!text.contains('★'), "{text}");
    assert!(text.contains("default: root"), "{text}");

    // The actions come in groups, and one of them sets the default.
    key(&mut app, KeyCode::Enter);
    let menu = screen(&mut app, 132, 40);
    show("accounts/menu", &menu);
    for word in [
        "LAUNCH",
        "USAGE",
        "ACCOUNT",
        "Set as default",
        "what `cswap claude` starts on",
    ] {
        assert!(menu.contains(word), "missing '{word}'\n{menu}");
    }
    assert!(!menu.contains("Start a bare"), "{menu}");
    let at = |word: &str| menu.find(word).unwrap();
    assert!(at("LAUNCH") < at("Set as default") && at("Set as default") < at("USAGE"));
    assert!(at("ACCOUNT") < at("Rename") && at("Rename") < at("Remove account"));
    // On a screen too short for the titles, every action is still there.
    let short = screen(&mut app, ui::MIN_W, ui::MIN_H);
    assert!(short.contains("Remove account"), "{short}");

    key(&mut app, KeyCode::Char('d'));
    assert!(app.modal.is_none());
    let start = |h| crate::store::HarnessSettings::load(h).unwrap().start;
    assert_eq!(start(Harness::Claude), "1");
    assert_eq!(start(Harness::Codex), "root");
    let text = screen(&mut app, 132, 50);
    show("accounts/default", &text);
    assert!(text.contains("★ work"), "{text}");
    assert_eq!(text.matches("default: root").count(), 1, "{text}");
    assert!(text.contains("★ `cswap claude` starts here."), "{text}");

    // One default per agent: making another the default moves the star.
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(start(Harness::Claude), "2");
    let text = screen(&mut app, 132, 40);
    assert!(
        text.contains("★ side") && !text.contains("★ work"),
        "{text}"
    );
    // Asking again says so and changes nothing.
    key(&mut app, KeyCode::Char('d'));
    let toast = app
        .toast
        .as_ref()
        .map(|t| t.text.clone())
        .unwrap_or_default();
    assert!(toast.contains("already the default"), "{toast}");

    // The star is never in the dot's place but on the Accounts page. The
    // Overview has it in a column of its own; no other page has one.
    for page in Page::ALL {
        if matches!(page, Page::Accounts | Page::Overview | Page::Help) {
            continue;
        }
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 132, 40);
        assert!(!text.contains('★'), "{page:?} has a star\n{text}");
    }
    app.dispatch(Action::Go(Page::Overview));
    let text = screen(&mut app, 132, 40);
    show("overview/default", &text);
    assert!(text.contains("DEFAULT"), "{text}");
    let starred = |name: &str| {
        text.lines()
            .any(|l| l.contains(&format!("● {name} ")) && l.contains(" ★ "))
    };
    assert!(starred("side") && !starred("work"), "{text}");
    assert_eq!(text.matches('★').count(), 1, "{text}");

    // The root login gets the default back from its own page.
    app.dispatch(Action::Go(Page::Root));
    app.focus = Focus::Main;
    key(&mut app, KeyCode::Char('d'));
    assert_eq!(start(Harness::Claude), "root");
    let text = screen(&mut app, 132, 40);
    show("root/default", &text);
    assert!(
        text.contains("● Claude Code") && text.contains("The default:") && !text.contains('★'),
        "{text}"
    );
}

#[test]
fn the_theme_is_switched_in_settings_and_every_theme_draws_every_page() {
    use super::theme::Scheme;
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    assert_eq!(app.theme.scheme(), Scheme::Violet);
    key(&mut app, KeyCode::Char('0'));
    // The theme is the first row. Left of the first theme is the last one.
    key(&mut app, KeyCode::Left);
    assert_eq!(app.theme.scheme(), Scheme::Terminal);
    assert_eq!(crate::store::Settings::load().unwrap().theme, "terminal");
    for expected in Scheme::ALL {
        key(&mut app, KeyCode::Right);
        assert_eq!(app.theme.scheme(), expected);
        assert_eq!(
            crate::store::Settings::load().unwrap().theme,
            expected.name()
        );
        let text = screen(&mut app, 132, 40);
        assert!(text.contains(expected.name()), "{text}");
        for page in Page::ALL {
            app.dispatch(Action::Go(page));
            let text = screen(&mut app, ui::MIN_W, ui::MIN_H);
            assert!(text.contains(page.title()), "{expected:?} {page:?}");
        }
        app.dispatch(Action::Go(Page::Settings));
    }
    // A name nobody knows, typed into the file by hand, is the first theme.
    crate::store::Settings::update(|s| s.theme = "plaid".into()).unwrap();
    app.reload();
    assert_eq!(app.theme.scheme(), Scheme::Violet);
}

#[test]
fn the_resets_page_has_three_parts_and_one_weekly_figure_per_account() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Resets));
    for (w, h) in [(ui::MIN_W, ui::MIN_H), (132, 40)] {
        let text = screen(&mut app, w, h);
        // No combined list, no type column, and a weekly reset is called
        // that, whatever model limits reset with it.
        for word in ["Coming up", "TYPE", "week +", "Opus", "Fable"] {
            assert!(!text.contains(word), "{w}x{h} says '{word}'\n{text}");
        }
        // A date is a date.
        let lower = text.to_lowercase();
        for word in ["tomorrow", "tmrw", "today"] {
            assert!(!lower.contains(word), "{w}x{h} says '{word}'\n{text}");
        }
        for word in [
            "Spare resets",
            "Weekly resets",
            "Renewals",
            "weekly",
            "USED",
        ] {
            assert!(text.contains(word), "{w}x{h} lacks '{word}'\n{text}");
        }
        // The week's own figure for `work`, on its spare reset and on its
        // weekly reset; the model limits beside it are not shown.
        assert_eq!(text.matches(" 38%").count(), 2, "{text}");
    }
}

#[test]
fn enter_or_a_second_click_fades_every_other_accounts_resets() {
    use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Resets));
    app.focus = Focus::Main;
    let faint = app.theme.faint();
    // For each row of an account, top to bottom: where it is on the screen,
    // whether it has a marker in front, and whether its name is faded.
    let rows = |app: &mut App, name: &str| {
        let mut term = Terminal::new(TestBackend::new(132, 40)).unwrap();
        term.draw(|f| ui::draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        let mut out = Vec::new();
        for y in 0..40 {
            let row: String = (0..132).map(|x| buf[(x, y)].symbol()).collect();
            if let Some(at) = row.find(&format!("● {name}")) {
                let x = row[..at].chars().count() as u16;
                let marked = buf[(x - 1, y)].symbol() == "▌";
                out.push((y, marked, buf[(x + 2, y)].fg == faint));
            }
        }
        out
    };
    let look = |app: &mut App, name: &str| -> Vec<(bool, bool)> {
        rows(app, name)
            .into_iter()
            .map(|(_, m, f)| (m, f))
            .collect()
    };
    const PLAIN: (bool, bool) = (false, false);
    const SELECTED: (bool, bool) = (true, false);
    const FADED: (bool, bool) = (false, true);

    // After the Add button, top to bottom: work's spare reset, the weekly resets of work
    // and side, then the renewals of side and work. Selecting one marks that
    // row and nothing else.
    app.sel[Page::Resets.index()] = 1;
    assert_eq!(look(&mut app, "work"), [SELECTED, PLAIN, PLAIN]);
    assert_eq!(look(&mut app, "side"), [PLAIN, PLAIN]);
    assert!(screen(&mut app, 132, 40).contains("⏎ only this account"));

    // Enter narrows the page to the row's account: the others fade.
    key(&mut app, KeyCode::Enter);
    assert_eq!(app.spot.as_deref(), Some("claude-1"));
    assert_eq!(look(&mut app, "work"), [SELECTED, PLAIN, PLAIN]);
    assert_eq!(look(&mut app, "side"), [FADED, FADED]);
    let text = screen(&mut app, 132, 40);
    assert!(
        text.contains("⏎ show all") && text.contains("esc show all"),
        "{text}"
    );

    // The selection still moves anywhere; a faded row keeps its marker.
    app.sel[Page::Resets.index()] = 3;
    assert_eq!(look(&mut app, "side"), [(true, true), FADED]);
    // Enter there narrows to that account instead.
    key(&mut app, KeyCode::Enter);
    assert_eq!(look(&mut app, "side"), [SELECTED, PLAIN]);
    assert_eq!(look(&mut app, "work"), [FADED, FADED, FADED]);
    // Enter on a row of the account shows them all again.
    key(&mut app, KeyCode::Enter);
    assert!(app.spot.is_none());
    assert_eq!(look(&mut app, "work"), [PLAIN, PLAIN, PLAIN]);

    // Escape shows all first, and only then goes back to the menu.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Esc);
    assert!(app.spot.is_none() && app.focus == Focus::Main);
    key(&mut app, KeyCode::Esc);
    assert_eq!(app.focus, Focus::Nav);

    // One click selects a row; a second click on it narrows the page.
    let (y, ..) = rows(&mut app, "work")[1];
    let click = MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: 60,
        row: y,
        modifiers: KeyModifiers::NONE,
    };
    app.on_mouse(click);
    assert_eq!((app.row(), app.spot.is_none()), (2, true));
    assert_eq!(look(&mut app, "side"), [PLAIN, PLAIN]);
    app.on_mouse(click);
    assert_eq!(look(&mut app, "work"), [PLAIN, SELECTED, PLAIN]);
    assert_eq!(look(&mut app, "side"), [FADED, FADED]);

    // Leaving the page shows everything again.
    app.dispatch(Action::Go(Page::Overview));
    app.dispatch(Action::Go(Page::Resets));
    assert!(app.spot.is_none());
}

#[test]
fn the_usage_page_boxes_accounts_by_agent_and_lists_every_limit() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Usage));
    for (w, h) in [(ui::MIN_W, ui::MIN_H), (132, 40)] {
        let text = screen(&mut app, w, h);
        let at = |word: &str| {
            text.find(word)
                .unwrap_or_else(|| panic!("no '{word}' at {w}x{h}\n{text}"))
        };
        // One box per agent, each holding its own accounts.
        assert!(at("╭ Claude Code") < at("● work") && at("● side") < at("╭ Codex"));
        assert!(at("╭ Codex") < at("● team"));
        // The plan sits under the name, beside the second limit.
        let rows: Vec<&str> = text.lines().collect();
        let work = rows.iter().position(|l| l.contains("● work")).unwrap();
        assert!(rows[work].contains("week") && rows[work].contains("38%"));
        assert!(rows[work + 1].contains("Ultra") && rows[work + 1].contains("Opus"));
        // The short window is listed on this page, after the weekly limits.
        assert!(rows[work + 2].contains(" 5h ") && rows[work + 2].contains("12%"));
    }
    // A wide screen has the date each limit resets as well.
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("DATE") && text.contains(" · "), "{text}");
    assert!(!screen(&mut app, ui::MIN_W, ui::MIN_H).contains("DATE"));
}

#[test]
fn the_dot_tells_the_agent_so_its_name_is_written_only_without_colour() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    // The Usage page boxes its accounts by agent, so it never needs the tag.
    let pages = [Page::Overview, Page::Resets, Page::Analytics];
    for page in pages.into_iter().chain([Page::Usage]) {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 132, 40);
        for tag in ["work claude", "side claude", "team codex"] {
            assert!(!text.contains(tag), "{page:?} says '{tag}'\n{text}");
        }
    }
    // Greyscale has no colour to tell the agents apart, so there it is said.
    crate::store::Settings::update(|s| s.theme = "grey".into()).unwrap();
    app.reload();
    for page in pages {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 132, 40);
        // Analytics names the agent in a column of its own when it fits.
        let said = if page == Page::Analytics {
            text.lines()
                .any(|l| l.contains(" work ") && l.contains("Claude Code"))
        } else {
            text.contains("work claude")
        };
        assert!(said, "{page:?}\n{text}");
    }
    // Too narrow for that column, Analytics tags the name instead.
    app.dispatch(Action::Go(Page::Analytics));
    let text = screen(&mut app, 100, 30);
    assert!(text.contains("work claude"), "{text}");
}

/// One cell's colour as CSS, or `None` for the terminal's own.
fn css(c: ratatui::style::Color) -> Option<String> {
    match c {
        ratatui::style::Color::Rgb(r, g, b) => Some(format!("rgb({r},{g},{b})")),
        _ => None,
    }
}

/// The screen as HTML, cell by cell, with the colours the terminal would show.
pub(crate) fn html(app: &mut App, w: u16, h: u16) -> String {
    use ratatui::style::Modifier;
    let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
    term.draw(|f| ui::draw(f, app)).unwrap();
    let buf = term.backend().buffer().clone();
    // The padding around the screen takes the screen's own background.
    let bg = css(buf[(0, 0)].bg).unwrap_or_else(|| "#13161e".to_string());
    let mut out = format!("<pre style=\"background:{bg}\">");
    for y in 0..h {
        for x in 0..w {
            let cell = &buf[(x, y)];
            let mut style = String::new();
            if let Some(c) = css(cell.fg) {
                style.push_str(&format!("color:{c};"));
            }
            if let Some(c) = css(cell.bg) {
                style.push_str(&format!("background:{c};"));
            }
            if cell.modifier.contains(Modifier::BOLD) {
                style.push_str("font-weight:600;");
            }
            let text = cell
                .symbol()
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            out.push_str(&format!("<span style=\"{style}\">{text}</span>"));
        }
        out.push('\n');
    }
    out.push_str("</pre>");
    out
}

/// `COLORTERM=truecolor cargo test readme_shots -- --ignored` writes the
/// pages the README shows into `target/shots/` as HTML, with made-up
/// accounts. `scripts/shots.sh` turns them into the pictures.
#[test]
#[ignore = "writes the README's pictures"]
fn readme_shots() {
    let sb = Sandbox::new();
    sb.demo();
    std::env::remove_var("HERDR_APP_HOME");
    std::fs::create_dir_all(crate::paths::home().join(".config/herdr-app")).unwrap();
    let (mut app, _rx) = app();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    for (page, name) in [
        (Page::Overview, "overview"),
        (Page::Usage, "usage"),
        (Page::Accounts, "accounts"),
        (Page::Resets, "resets"),
        (Page::Integrations, "integrations"),
    ] {
        app.dispatch(Action::Go(page));
        app.focus = Focus::Main;
        let page = format!(
            "<!doctype html><meta charset=\"utf-8\"><style>\
             body{{margin:0;background:#ff00ff;}}\
             pre{{display:inline-block;margin:0;padding:18px 20px;color:#d6d8e0;\
             font:15px/normal 'DejaVu Sans Mono',monospace;}}</style>{}",
            html(&mut app, 118, 30)
        );
        std::fs::write(dir.join(format!("{name}.html")), page).unwrap();
    }
}

#[test]
fn the_help_page_scrolls_to_its_end_and_no_further() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('?'));
    let top = screen(&mut app, ui::MIN_W, ui::MIN_H);
    show("help/top", &top);
    assert!(top.contains("STARTING AN AGENT"), "{top}");
    assert!(!top.contains("KEYS · SETTINGS PAGE"), "{top}");
    // Far more key presses than there are lines: the last line is on screen,
    // and one step up moves the text at once.
    for _ in 0..500 {
        key(&mut app, KeyCode::Down);
    }
    let end = screen(&mut app, ui::MIN_W, ui::MIN_H);
    show("help/end", &end);
    assert!(end.contains("save them all"), "{end}");
    key(&mut app, KeyCode::Up);
    assert_ne!(screen(&mut app, ui::MIN_W, ui::MIN_H), end);
    // The page tells every flag the command line takes.
    app.sel[Page::Help.index()] = 0;
    let text = screen(&mut app, 132, 60);
    for (flag, what) in crate::wrap::FLAGS {
        assert!(text.contains(flag) && text.contains(what), "{flag}\n{text}");
    }
}

/// The Integrations page installs the herdr layout from the files of this
/// repository, on a thread, and says where it stands before and after.
#[test]
fn the_herdr_layout_installs_from_the_integrations_page() {
    let sb = Sandbox::new();
    sb.demo();
    std::env::set_var(
        "CSWAP_INTEGRATIONS",
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("integrations"),
    );
    std::env::remove_var("HERDR_APP_HOME");
    std::env::set_var("CSWAP_HERDR_APP", "/nonexistent/herdr-app");
    let (mut app, rx) = app();

    // No herdr: nothing to install into, and the menu says so.
    key(&mut app, KeyCode::Char('i'));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("herdr is not on this machine"), "{text}");
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("Install"), "{text}");
    key(&mut app, KeyCode::Enter);
    assert!(!app.installing, "an install started without herdr");
    key(&mut app, KeyCode::Esc);

    // With herdr's folder there: not installed, then installed.
    let home = crate::paths::home().join(".config").join("herdr-app");
    std::fs::create_dir_all(&home).unwrap();
    app.dispatch(Action::Go(Page::Integrations));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("not installed"), "{text}");
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Enter);
    assert!(app.installing);
    assert!(screen(&mut app, 132, 40).contains("installing"));
    let msg = rx
        .recv_timeout(std::time::Duration::from_secs(20))
        .expect("the install never answered");
    app.on_msg(msg);
    assert!(!app.installing);
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("installed 1."), "{text}");
    assert!(text.contains("files written"), "{text}");
    assert!(home.join("layouts/cswap.json").is_file());
    assert!(home.join("mods/cswap-chrome/main.js").is_file());

    // Showing it needs herdr's own tool; without it the page says what to do.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('s'));
    let text = screen(&mut app, 132, 40);
    assert!(text.contains("Settings → Layout"), "{text}");

    std::env::remove_var("CSWAP_INTEGRATIONS");
    std::env::remove_var("CSWAP_HERDR_APP");
}

#[test]
fn permission_details_name_the_agents_own_mode_and_the_flags_cswap_adds() {
    use crate::tui::pages::settings::Id;
    let _sb = Sandbox::new();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(2));
    for (id, down, shows, adds) in [
        (
            Id::StartMode(Harness::Codex),
            6,
            "Codex shows: Full Access",
            "cswap adds: --ask-for-approval never --sandbox danger-full-access",
        ),
        (
            Id::StartMode(Harness::Claude),
            8,
            "Claude Code shows: ⏵⏵ bypass permissions on",
            "cswap adds: --permission-mode bypassPermissions",
        ),
        (
            Id::Sandbox(Harness::Codex),
            1,
            "Codex shows: read-only",
            "cswap adds: --sandbox read-only",
        ),
    ] {
        permission_row(&mut app, id);
        key(&mut app, KeyCode::Enter);
        for _ in 0..down {
            key(&mut app, KeyCode::Down);
        }
        let text = screen(&mut app, 84, 22);
        show(&format!("{id:?} details"), &text);
        assert!(text.contains(shows), "{text}");
        assert!(text.contains(adds), "{text}");
        assert!(text.contains("SB needs sandbox"), "{text}");
        key(&mut app, KeyCode::Esc);
    }
}

#[test]
fn enter_on_a_health_sync_warning_offers_the_repair() {
    let sb = Sandbox::new();
    std::fs::write(sb.native(Harness::Claude).join("settings.json"), "native").unwrap();
    let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
    sb.login(&work);
    // A new account links the shared file; a real file in its place hides it.
    let own = work.config_dir().join("settings.json");
    let _ = std::fs::remove_file(&own);
    std::fs::write(&own, "account wrote this").unwrap();
    let report = crate::sync::check_account(&mut work, &Default::default()).unwrap();
    assert_eq!(
        report.names(crate::sync::State::Shadowed),
        vec!["settings.json"]
    );
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Health));
    let row = app
        .derived
        .checks
        .iter()
        .position(|c| matches!(c.fix, Some(crate::health::Fix::SyncRepair(_))))
        .unwrap_or_else(|| {
            let titles: Vec<_> = app.derived.checks.iter().map(|c| c.title.clone()).collect();
            panic!("no sync warning with a fix: {titles:?}")
        });
    while app.row() < row {
        key(&mut app, KeyCode::Down);
    }
    assert!(screen(&mut app, 84, 22).contains("repair"));
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&app.modal, Some(Modal::Confirm { title, .. }) if title.starts_with("Repair")),
        "{:?}",
        app.modal.as_ref().map(|_| "another dialog")
    );
}

#[test]
fn the_instructions_page_shows_who_reads_the_main_file_and_repairs_a_saved_over_link() {
    let sb = Sandbox::new();
    let claude = sb.native(Harness::Claude).join("CLAUDE.md");
    let codex = sb.native(Harness::Codex).join("AGENTS.md");
    std::fs::write(
        &claude,
        "# Hard limits\n\n- Use **plain** words.\n\n| Agent | File |\n|---|---|\n| Codex | `AGENTS.md` |\n",
    )
    .unwrap();
    let work = crate::manage::create(Harness::Claude, "work").unwrap();
    crate::instructions::setup(&claude).unwrap();
    crate::sync::apply(Harness::Claude, &work.config_dir(), &[]).unwrap();

    let (mut app, _rx) = app();
    key(&mut app, KeyCode::Char('I'));
    assert_eq!((app.page, app.focus), (Page::Instructions, Focus::Main));
    let text = screen(&mut app, 132, 36);
    show("instructions", &text);
    for word in [
        "Main file",
        "Claude Code",
        "Codex",
        "linked",
        "work",
        "follows Claude",
        "Read by Claude Code, Codex",
        "Hard limits",
        "Use plain words.",
        "Codex │ AGENTS.md",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    // The whole file opens in a viewer that scrolls.
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.modal, Some(Modal::Doc { .. })));
    let text = screen(&mut app, 100, 30);
    show("instructions viewer", &text);
    assert!(
        text.contains("~/.cswap/instructions.md") && text.contains("esc close"),
        "{text}"
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());

    // An editor saves over Codex's link: the page and the menu badge say so,
    // and R puts the link back after asking.
    crate::platform::remove_link(&codex).unwrap();
    std::fs::write(&codex, "# Rules, edited\n").unwrap();
    app.reload();
    assert_eq!(super::pages::instructions::attention(&app), 1);
    assert!(app
        .derived
        .checks
        .iter()
        .any(|c| c.fix == Some(crate::health::Fix::Instructions(Harness::Codex))));
    let rows = super::pages::instructions::rows(&app);
    let codex_row = rows
        .iter()
        .position(|r| *r == super::pages::instructions::Row::Agent(Harness::Codex))
        .unwrap();
    app.dispatch(Action::Row(codex_row));
    let text = screen(&mut app, 132, 36);
    show("instructions drift", &text);
    assert!(
        text.contains("own copy, newer") && text.contains("its own copy"),
        "{text}"
    );
    key(&mut app, KeyCode::Char('R'));
    assert!(matches!(app.modal, Some(Modal::Confirm { .. })));
    key(&mut app, KeyCode::Char('y'));
    assert!(app.modal.is_none());
    assert_eq!(
        std::fs::read_link(&codex).unwrap(),
        crate::instructions::main_file()
    );
    assert_eq!(super::pages::instructions::attention(&app), 0);
    // The edited copy was kept, not deleted.
    let parked = crate::paths::parked_dir("instructions");
    let kept: Vec<_> = walk(&parked)
        .into_iter()
        .filter(|p| p.ends_with("codex-AGENTS.md"))
        .collect();
    assert!(
        kept.iter()
            .any(|p| std::fs::read_to_string(p).unwrap() == "# Rules, edited\n"),
        "{kept:?}"
    );
}

/// Say whether `h` is installed here, whatever the machine has on PATH.
fn installed(sb: &Sandbox, h: Harness, yes: bool) {
    let bin = sb.root().join("bin").join(h.id());
    if yes {
        std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
        std::fs::write(&bin, "").unwrap();
    }
    std::env::set_var(format!("CSWAP_{}_BIN", h.id().to_uppercase()), &bin);
}

/// Go to Health and put the selection on the first check with this fix.
fn health_row(app: &mut App, fix: crate::health::Fix) {
    app.dispatch(Action::Go(Page::Health));
    let row = app
        .derived
        .checks
        .iter()
        .position(|c| c.fix.as_ref() == Some(&fix))
        .unwrap_or_else(|| {
            let titles: Vec<_> = app.derived.checks.iter().map(|c| c.title.clone()).collect();
            panic!("no check with {fix:?}: {titles:?}")
        });
    key(app, KeyCode::Home);
    while app.row() < row {
        key(app, KeyCode::Down);
    }
}

#[test]
fn s_on_the_instructions_page_links_every_agent_and_makes_a_missing_folder() {
    use crate::health::{Fix, Level};
    use crate::instructions as ins;
    let sb = Sandbox::new();
    let claude = sb.native(Harness::Claude).join("CLAUDE.md");
    std::fs::write(&claude, "# Rules\n").unwrap();
    // Codex is installed but has not run yet; Antigravity is not installed.
    installed(&sb, Harness::Codex, true);
    installed(&sb, Harness::Agy, false);
    let codex = ins::agent_file(Harness::Codex).unwrap();

    let (mut app, _rx) = app();
    // Health offers it before anything is set up, as a note, not a warning.
    let note = app
        .derived
        .checks
        .iter()
        .find(|c| c.fix == Some(Fix::InstructionsSync))
        .expect("a note that offers to share one file");
    assert_eq!(note.level, Level::Info);

    key(&mut app, KeyCode::Char('I'));
    let text = screen(&mut app, 132, 36);
    show("instructions, nothing set up", &text);
    for word in ["no folder yet", "not installed", "s sync all"] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    key(&mut app, KeyCode::Char('s'));
    assert!(matches!(app.modal, Some(Modal::Confirm { .. })));
    let text = screen(&mut app, 132, 36);
    show("instructions, sync all", &text);
    for word in [
        "Share one instruction file",
        "with a backup copy beside it.",
        "Codex: make ",
        "Nothing is deleted.",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    assert_eq!(ins::read_main().as_deref(), Some("# Rules\n"));
    for p in [&claude, &codex] {
        assert_eq!(std::fs::read_link(p).unwrap(), ins::main_file());
    }
    assert!(!Harness::Agy.native_dir().exists());
    let text = screen(&mut app, 132, 36);
    show("instructions, all linked", &text);
    assert!(text.contains("Read by Claude Code, Codex."), "{text}");
    assert!(!text.contains("sync all"), "{text}");
    assert!(app
        .derived
        .checks
        .iter()
        .any(|c| c.level == Level::Ok && c.title.starts_with("2 agents read")));

    // Codex goes back to a file of its own: Health notes it, and Enter there
    // asks to share again in one step.
    ins::unshare(Harness::Codex).unwrap();
    app.reload();
    health_row(&mut app, Fix::Instructions(Harness::Codex));
    let check = app.derived.checks[app.row()].clone();
    assert_eq!(check.level, Level::Info, "{}", check.title);
    assert!(screen(&mut app, 100, 30).contains("⏎ link"));
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&app.modal, Some(Modal::Confirm { title, .. }) if title == "Share the main file"),
    );
    key(&mut app, KeyCode::Enter);
    assert_eq!(std::fs::read_link(&codex).unwrap(), ins::main_file());
}

#[test]
fn health_links_every_agent_at_once_and_makes_an_installed_agents_folder() {
    use crate::health::{Fix, Level};
    use crate::instructions as ins;
    let sb = Sandbox::new();
    let claude = sb.native(Harness::Claude).join("CLAUDE.md");
    let codex = sb.native(Harness::Codex).join("AGENTS.md");
    std::fs::write(&claude, "# Rules\n").unwrap();
    std::fs::write(&codex, "# Codex rules\n").unwrap();
    installed(&sb, Harness::Agy, false);
    ins::setup(&claude).unwrap();
    ins::unshare(Harness::Codex).unwrap();
    // Antigravity gets installed afterwards, and has not run yet.
    installed(&sb, Harness::Agy, true);
    let agy = ins::agent_file(Harness::Agy).unwrap();

    let (mut app, _rx) = app();
    let folder = app
        .derived
        .checks
        .iter()
        .find(|c| c.fix == Some(Fix::Instructions(Harness::Agy)))
        .expect("a note about the missing folder");
    assert_eq!(folder.level, Level::Info);
    assert!(
        folder.title.contains("does not exist yet"),
        "{}",
        folder.title
    );

    // Enter on that note asks to make the folder, and nothing else.
    health_row(&mut app, Fix::Instructions(Harness::Agy));
    key(&mut app, KeyCode::Enter);
    assert!(
        matches!(&app.modal, Some(Modal::Confirm { title, .. }) if title.starts_with("Make its folder")),
    );
    key(&mut app, KeyCode::Esc);
    assert!(!Harness::Agy.native_dir().exists());

    // Two agents are out, so one line links them both.
    health_row(&mut app, Fix::InstructionsSync);
    assert!(app.derived.checks[app.row()]
        .title
        .starts_with("2 agents do not read"));
    key(&mut app, KeyCode::Enter);
    let text = screen(&mut app, 132, 36);
    show("health, link every agent", &text);
    for word in [
        "Link every agent to the main file",
        "Codex: ",
        "moves aside, then is linked.",
        "Antigravity: make ",
    ] {
        assert!(text.contains(word), "missing '{word}'\n{text}");
    }
    key(&mut app, KeyCode::Enter);
    assert!(app.modal.is_none());
    for p in [&claude, &codex, &agy] {
        assert_eq!(std::fs::read_link(p).unwrap(), ins::main_file());
    }
    assert!(app.derived.instructions.gaps().is_empty());
    assert!(app
        .derived
        .checks
        .iter()
        .all(|c| c.area != "instructions" || c.level == Level::Ok));
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

#[test]
fn the_markdown_reader_scrolls_to_its_last_row_and_no_further() {
    let _sb = Sandbox::new();
    let (mut app, _rx) = app();
    let text: String = (1..=120)
        .map(|i| format!("- item {i} with enough words in it to wrap onto a second row of the reader, which is narrow here\n"))
        .collect();
    app.modal = Some(Modal::Doc {
        title: "~/.cswap/instructions.md".to_string(),
        note: String::new(),
        text,
        plain: false,
        offset: 0,
    });
    screen(&mut app, 84, 30);
    let (rows, shown) = app.doc_view;
    assert!(rows > 120, "the long items wrap: {rows}");
    key(&mut app, KeyCode::Char('G'));
    let text = screen(&mut app, 84, 30);
    show("reader end", &text);
    assert!(text.contains("item 120"), "{text}");
    assert!(text.contains(&format!("of {rows}")), "{text}");
    let Some(Modal::Doc { offset, .. }) = &app.modal else {
        panic!("the reader closed")
    };
    assert_eq!(*offset, rows - shown);
    // One more row down changes nothing.
    key(&mut app, KeyCode::Down);
    let Some(Modal::Doc { offset: after, .. }) = &app.modal else {
        panic!("the reader closed")
    };
    assert_eq!(*after, rows - shown);
}

#[test]
fn the_cswap_section_switch_and_an_agents_install_row_ask_first() {
    let sb = Sandbox::new();
    sb.fake_agents();
    let claude = sb.native(Harness::Claude).join("CLAUDE.md");
    std::fs::write(&claude, "# Mine\n").unwrap();
    crate::instructions::setup(&claude).unwrap();
    let (mut app, _rx) = app();

    // The switch is the row under the main file. It asks, then writes.
    app.dispatch(Action::Go(Page::Instructions));
    app.focus = Focus::Main;
    app.dispatch(Action::Row(1));
    let text = screen(&mut app, 132, 36);
    show("instructions section", &text);
    assert!(
        text.contains("cswap section") && text.contains("off"),
        "{text}"
    );
    key(&mut app, KeyCode::Enter);
    assert!(matches!(app.modal, Some(Modal::Confirm { .. })));
    key(&mut app, KeyCode::Char('y'));
    let main = crate::instructions::read_main().unwrap();
    assert!(main.starts_with("# Mine\n\n<!-- cswap:begin"), "{main}");

    // Settings › Harness: the install row shows the command and asks; only
    // a yes hands the terminal over.
    app.dispatch(Action::Go(Page::Settings));
    app.dispatch(Action::SettingsTab(1));
    let row = super::pages::settings::rows(&app)
        .iter()
        .position(|r| r.id == Some(super::pages::settings::Id::InstallAgent(Harness::Codex)))
        .unwrap();
    app.dispatch(Action::Row(row));
    app.dispatch(Action::SettingChange(0));
    let Some(Modal::Confirm { body, .. }) = &app.modal else {
        panic!("no question was asked");
    };
    assert!(body.iter().any(|l| l.contains("codex update")), "{body:?}");
    assert!(app.suspend.is_none());
    key(&mut app, KeyCode::Char('y'));
    assert!(matches!(
        app.suspend,
        Some(Suspend::Install(
            Harness::Codex,
            crate::agent_install::Plan::Update
        ))
    ));
}

/// The dashboard reads sign-in with the launch's own check: an account with
/// stored usage but no login says so, and is never counted as signed in.
#[test]
fn a_signed_out_account_says_so_on_the_dashboard_whatever_usage_it_kept() {
    let sb = Sandbox::new();
    sb.native(Harness::Grok);
    let mut acc = crate::manage::create(Harness::Grok, "sid").unwrap();
    acc.update(|m| {
        m.refresh.data = Some(crate::model::Snapshot::new(Vec::new()));
    })
    .unwrap();
    let (app, _rx) = app();
    assert!(!acc.signed_in());
    assert!(!app.derived.logged_in.contains(&acc.key()));
    let shown = app.all.get(&acc.key()).unwrap();
    assert_eq!(
        crate::tui::pages::no_data(&app, shown).0,
        "not signed in · press l"
    );
    sb.login(&acc);
    let (app, _rx) = self::app();
    assert!(app.derived.logged_in.contains(&acc.key()));
}

/// The demo, with `name` picked on the Accounts page and the keys on it.
fn on_account(app: &mut App, name: &str) -> String {
    app.dispatch(Action::Go(Page::Accounts));
    app.focus = Focus::Main;
    let i = app
        .reg
        .accounts
        .iter()
        .position(|a| a.title() == name)
        .unwrap();
    app.sel[Page::Accounts.index()] = i;
    app.reg.accounts[i].key()
}

/// The lines of a page that name the account `name` as a word.
fn naming(text: &str, name: &str) -> Vec<String> {
    let word = format!(" {name} ");
    text.lines()
        .filter(|l| l.contains(&word))
        .map(str::to_string)
        .collect()
}

#[test]
fn a_disabled_account_is_on_the_accounts_page_and_nowhere_else() {
    let sb = Sandbox::new();
    sb.demo();
    let reg = Registry::load().unwrap();
    let mut work = reg.find(Harness::Claude, "work").unwrap().clone();
    crate::manage::set_enabled(&mut work, false).unwrap();
    let (mut app, _rx) = app();
    for page in [
        Page::Overview,
        Page::Usage,
        Page::Resets,
        Page::Analytics,
        Page::Sync,
        Page::Health,
        Page::Instructions,
    ] {
        app.dispatch(Action::Go(page));
        app.focus = Focus::Main;
        for (w, h) in [(84, 22), (140, 44)] {
            let text = screen(&mut app, w, h);
            show(&format!("disabled work on {page:?} {w}x{h}"), &text);
            assert!(naming(&text, "work").is_empty(), "{page:?}\n{text}");
            assert!(!text.contains("dev@corp.example"), "{page:?}\n{text}");
        }
        // No row of the page is it, so no key on the page reaches it.
        for row in 0..app.rows_len() {
            app.sel[page.index()] = row;
            assert_ne!(app.selected_key().as_deref(), Some("claude-1"), "{page:?}");
        }
    }
    // The pages that leave it out say so beside their title.
    for page in [Page::Overview, Page::Usage, Page::Resets, Page::Analytics] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 140, 44);
        let title = text.lines().find(|l| l.contains(page.title())).unwrap();
        assert!(title.contains("· 1 disabled"), "{title}");
    }
    // The menu counts the enabled accounts: side for Claude Code.
    let text = screen(&mut app, 140, 44);
    let claude = text
        .lines()
        .map(|l| l.chars().take(26).collect::<String>())
        .find(|l| l.contains("Claude Code"))
        .unwrap();
    assert!(
        claude.trim_end_matches([' ', '│']).ends_with('1'),
        "{claude}"
    );
    // Use next never offers it.
    assert!(app
        .best(Harness::Claude)
        .is_none_or(|p| p.key != "claude-1"));

    // The Accounts page has it, dimmed and tagged.
    on_account(&mut app, "work");
    let text = screen(&mut app, 140, 44);
    show("disabled work on Accounts", &text);
    assert!(!naming(&text, "work").is_empty(), "{text}");
    assert!(text.contains("– disabled"), "{text}");
    // Its "Enable and show" card has the dialog's table, the pages greyed.
    assert!(text.contains("Enable and show"), "{text}");
    assert!(text.contains("v changes"), "{text}");
    assert!(text.contains("[ ] Enable account"), "{text}");
    assert!(
        text.contains("[x] Show in tabs      applies once enabled"),
        "{text}"
    );
    assert!(text.contains("    [x] Resets"), "{text}");
    // The card says it, so the facts do not.
    assert!(!text.contains(" Shown "), "{text}");
    assert!(text.contains("disabled · cswap enable claude-1"), "{text}");
    // No room for the card: the facts say it in one line instead.
    let text = screen(&mut app, 84, 22);
    show("disabled work on Accounts 84x22", &text);
    assert!(!text.contains("Enable and show"), "{text}");
    assert!(text.contains("Shown      disabled"), "{text}");
    // Its menu will not open the agent on it, nor make it the default.
    key(&mut app, KeyCode::Enter);
    let Some(Modal::Choice { items, .. }) = &app.modal else {
        panic!("no menu")
    };
    for k in ['o', 'd'] {
        let item = items.iter().find(|i| i.key == Some(k)).unwrap();
        assert!(!item.enabled && item.detail == "it is disabled", "{item:?}");
    }
    let v = items.iter().position(|i| i.key == Some('v')).unwrap();
    assert_eq!(items[v].label, "Enable and show in tabs…");
    assert_eq!(items[v].detail, "disabled · on the Accounts page only");
    // In a group of its own, between ACCOUNT and Remove.
    assert_eq!(items[v].heading, Some(""));
    assert_eq!(items[v - 1].key, Some('b'));
    assert_eq!(items[v + 1].key, Some('x'));
    assert_eq!(items[v + 1].heading, Some(""));
    key(&mut app, KeyCode::Esc);
    // `o` on the page is refused too, and the dashboard stays open.
    key(&mut app, KeyCode::Char('o'));
    assert!(app.exit.is_none());
    assert!(app.toast.as_ref().unwrap().text.contains("is disabled"));
}

#[test]
fn a_page_says_how_many_accounts_it_hides_and_leaves_them_out_of_its_list() {
    let sb = Sandbox::new();
    sb.demo();
    let reg = Registry::load().unwrap();
    let mut side = reg.find(Harness::Claude, "side").unwrap().clone();
    crate::manage::set_shown(&mut side, &[crate::access::Tab::Usage], false).unwrap();
    let (mut app, _rx) = app();
    app.dispatch(Action::Go(Page::Usage));
    let text = screen(&mut app, 140, 44);
    show("side hidden on Usage", &text);
    let title = text.lines().find(|l| l.contains("Usage")).unwrap();
    assert!(title.contains("Usage  · 1 hidden"), "{title}");
    assert!(naming(&text, "side").is_empty(), "{text}");
    assert!(!naming(&text, "work").is_empty(), "{text}");
    assert_eq!(app.account_keys(Page::Usage), ["claude-1", "codex-1"]);
    // Every other page still lists it, with no note.
    for page in [Page::Overview, Page::Resets, Page::Analytics] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 140, 44);
        assert!(!naming(&text, "side").is_empty(), "{page:?}\n{text}");
        assert!(!text.contains(" hidden"), "{page:?}\n{text}");
    }
    // Hidden everywhere: a page with nothing left says why.
    let mut all = app.reg.clone();
    for acc in &mut all.accounts {
        crate::manage::set_shown(acc, &[crate::access::Tab::Usage], false).unwrap();
    }
    app.reload();
    app.dispatch(Action::Go(Page::Usage));
    let text = screen(&mut app, 140, 44);
    assert!(
        text.contains("No account is shown here (3 hidden)"),
        "{text}"
    );
}

#[test]
fn the_visibility_dialog_toggles_saves_at_once_and_greys_the_pages_while_off() {
    use crate::access::Tab;
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    let k = on_account(&mut app, "work");
    let saved = || {
        Registry::load()
            .unwrap()
            .get("claude-1")
            .unwrap()
            .meta
            .clone()
    };
    // The account's menu has it on `v`, in a group of its own.
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Char('v'));
    assert!(matches!(&app.modal, Some(Modal::Visibility { key, sel: 0 }) if *key == k));
    let text = screen(&mut app, 140, 44);
    show("visibility dialog", &text);
    for line in [
        "[x] Enable account",
        "[x] Show in tabs",
        "    [x] Overview",
        "    [x] Analytics",
        "    [x] Usage",
        "    [x] Resets",
    ] {
        assert!(text.contains(line), "{line}\n{text}");
    }

    // One page off: saved at once, and the group shows it is mixed.
    for _ in 0..3 {
        key(&mut app, KeyCode::Char('j'));
    }
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(
        saved().hidden_in.into_iter().collect::<Vec<_>>(),
        [Tab::Analytics]
    );
    let text = screen(&mut app, 140, 44);
    assert!(text.contains("[-] Show in tabs"), "{text}");
    assert!(text.contains("    [ ] Analytics"), "{text}");
    // The group turns every page on when only some are, then every one off.
    key(&mut app, KeyCode::Char('k'));
    key(&mut app, KeyCode::Char('k'));
    key(&mut app, KeyCode::Enter);
    assert!(saved().hidden_in.is_empty());
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(saved().hidden_in.len(), Tab::ALL.len());
    assert!(screen(&mut app, 140, 44).contains("[ ] Show in tabs"));
    key(&mut app, KeyCode::Char(' '));
    assert!(saved().hidden_in.is_empty());
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(
        saved().hidden_in.into_iter().collect::<Vec<_>>(),
        [Tab::Overview]
    );

    // Off: saved at once, and the pages are greyed and stay as they were.
    key(&mut app, KeyCode::Home);
    for _ in 0..3 {
        key(&mut app, KeyCode::Up);
    }
    key(&mut app, KeyCode::Char(' '));
    assert!(!saved().enabled);
    assert!(app
        .toast
        .as_ref()
        .unwrap()
        .text
        .starts_with("work is disabled."));
    let text = screen(&mut app, 140, 44);
    assert!(text.contains("[ ] Enable account"), "{text}");
    assert!(text.contains("[-] Show in tabs"), "{text}");
    assert!(text.contains("applies once enabled"), "{text}");
    for _ in 0..2 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(
        saved().hidden_in.into_iter().collect::<Vec<_>>(),
        [Tab::Overview]
    );
    assert!(app
        .toast
        .as_ref()
        .unwrap()
        .text
        .starts_with("Enable the account first"));
    key(&mut app, KeyCode::Char('k'));
    key(&mut app, KeyCode::Char(' '));
    assert_eq!(
        saved().hidden_in.into_iter().collect::<Vec<_>>(),
        [Tab::Overview]
    );
    // The dialog stays open over the page, which still lists it.
    assert!(matches!(app.modal, Some(Modal::Visibility { .. })));
    // On again: the choices it kept apply once more.
    key(&mut app, KeyCode::Char('k'));
    key(&mut app, KeyCode::Char(' '));
    assert!(saved().enabled);
    assert_eq!(app.account_keys(Page::Overview), ["claude-2", "codex-1"]);
    assert_eq!(
        app.account_keys(Page::Usage),
        ["claude-1", "claude-2", "codex-1"]
    );
    key(&mut app, KeyCode::Esc);
    assert!(app.modal.is_none());
}

/// Use next on Overview offers only what Overview shows: an account hidden
/// there gives way to the next best, though a launch may still pick it.
#[test]
fn use_next_on_overview_passes_over_an_account_hidden_there() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _rx) = app();
    let best = app.best(Harness::Claude).unwrap().key.clone();
    let mut acc = Registry::load().unwrap().get(&best).unwrap().clone();
    crate::manage::set_shown(&mut acc, &[crate::access::Tab::Overview], false).unwrap();
    app.reload();
    assert_eq!(app.best(Harness::Claude).unwrap().key, best);
    let next = crate::tui::pages::overview::next_here(&app, Harness::Claude);
    assert!(next.is_none_or(|(p, _)| p.key != best));
    app.dispatch(Action::Go(Page::Overview));
    let text = screen(&mut app, 140, 44);
    show("Use next with the best hidden on Overview", &text);
    let line = text
        .lines()
        .find(|l| l.contains("Claude Code") && l.contains("│ ● "))
        .unwrap_or("");
    assert!(!line.contains(&acc.title()), "{line}\n{text}");
}

/// A page with every account left out says so, and how to bring one back.
/// Root is never left out, so this is a computer with no root login.
#[test]
fn overview_and_resets_say_when_they_leave_every_account_out() {
    let sb = Sandbox::new();
    let native = sb.native(Harness::Claude);
    let mut work = crate::manage::create(Harness::Claude, "work").unwrap();
    std::fs::remove_dir_all(&native).unwrap();
    crate::manage::set_enabled(&mut work, false).unwrap();
    let (mut app, _rx) = app();
    assert_eq!(app.reg.accounts.len(), 1);
    for page in [Page::Overview, Page::Resets] {
        app.dispatch(Action::Go(page));
        let text = screen(&mut app, 140, 44);
        show(&format!("{page:?} with every account left out"), &text);
        assert!(
            text.contains("No account is shown here"),
            "{page:?}\n{text}"
        );
    }
}

#[test]
fn global_reset_mouse_and_keyboard_save_edit_and_confirm_removal() {
    use super::pages::settings::{self, Id};
    use crate::global::Book;
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _) = app();
    settings::set_text(&mut app, Id::ResetZones, "IST, Europe/Berlin").unwrap();
    assert!(settings::set_text(&mut app, Id::ResetZones, "CST").is_err());
    app.reload();
    assert_eq!(app.settings.reset_zones, ["IST", "Europe/Berlin"]);
    app.dispatch(Action::Go(Page::Resets));
    let click = |app: &mut App, label: &str| {
        let text = screen(app, 84, 24);
        app.on_mouse(mouse_at(
            &text,
            label,
            MouseEventKind::Down(MouseButton::Left),
        ));
    };
    click(&mut app, "add global");
    let text = screen(&mut app, 84, 24);
    assert!(text.contains("System ·") && text.contains("UTC"), "{text}");
    click(&mut app, "Zone ");
    let wheel = mouse_at(&screen(&mut app, 84, 24), "Zone ", MouseEventKind::ScrollUp);
    for _ in 0..3 {
        app.on_mouse(wheel);
    }
    key(&mut app, KeyCode::Tab);
    for c in "note".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    click(&mut app, "save");
    let book = Book::load().unwrap();
    assert_eq!(book.last_zone, "IST");
    assert_eq!(book.entries[0].note.as_deref(), Some("note"));
    click(&mut app, "#1 ● Codex");
    assert!(screen(&mut app, 84, 24).contains("Edit global reset #1"));
    click(&mut app, "Day ");
    for c in "18".chars() {
        key(&mut app, KeyCode::Char(c));
    }
    key(&mut app, KeyCode::Enter);
    assert_eq!(Book::load().unwrap().entries.len(), 1);
    key(&mut app, KeyCode::Char('e'));
    key(&mut app, KeyCode::Enter);
    key(&mut app, KeyCode::Delete);
    key(&mut app, KeyCode::Enter);
    assert_eq!(Book::load().unwrap().entries.len(), 1);
    key(&mut app, KeyCode::Esc);
    assert!(screen(&mut app, 84, 24).contains("Edit global reset #1"));
    click(&mut app, "Zone ");
    key(&mut app, KeyCode::Delete);
    assert!(screen(&mut app, 84, 24).contains("Zone     IS "));
    key(&mut app, KeyCode::Char('T'));
    key(&mut app, KeyCode::Tab);
    key(&mut app, KeyCode::Delete);
    assert!(screen(&mut app, 84, 24).contains("Note     not "));
    key(&mut app, KeyCode::Char('!'));
    click(&mut app, "× remove");
    assert!(screen(&mut app, 84, 24).contains("history from Analytics"));
    key(&mut app, KeyCode::Char('n'));
    assert!(screen(&mut app, 84, 24).contains("Note     not!"));
    click(&mut app, "× remove");
    click(&mut app, "esc cancel");
    assert!(screen(&mut app, 84, 24).contains("Note     not!"));
    assert_eq!(
        Book::load().unwrap().entries[0].note.as_deref(),
        Some("note")
    );
    key(&mut app, KeyCode::Tab);
    click(&mut app, "Del remove");
    click(&mut app, "y remove");
    let book = Book::load().unwrap();
    assert!(book.entries.is_empty());
    assert_eq!(book.last_zone, "IST");
}

#[test]
fn reset_tree_and_account_picker_follow_arrows_clicks_and_visibility() {
    use crate::global::Book;
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _) = app();
    let click = |app: &mut App, label: &str| {
        let text = screen(app, 128, 40);
        app.on_mouse(mouse_at(
            &text,
            label,
            MouseEventKind::Down(MouseButton::Left),
        ));
    };
    app.dispatch(Action::Go(Page::Resets));
    let empty = screen(&mut app, 84, 22);
    assert!(
        !empty.contains("None announced") && empty.contains("+ Add a global reset"),
        "{empty}"
    );
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Up);
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app, 84, 22).contains("Add global reset"));
    key(&mut app, KeyCode::Esc);
    click(&mut app, "+ Add a global reset");
    assert!(screen(&mut app, 84, 22).contains("[x] All accounts"));
    key(&mut app, KeyCode::Esc);
    app.dispatch(Action::AccountMenu("claude-1".into()));
    click(&mut app, "Add a global reset");
    let form = screen(&mut app, 84, 22);
    assert!(
        form.contains("[x] work") && form.contains("[ ] side"),
        "{form}"
    );
    click(&mut app, "[ ] side");
    assert!(screen(&mut app, 84, 22).contains("[x] side"));
    key(&mut app, KeyCode::Char('a'));
    assert!(screen(&mut app, 84, 22).contains("[x] All accounts"));
    key(&mut app, KeyCode::Down);
    key(&mut app, KeyCode::Char(' '));
    key(&mut app, KeyCode::Enter);
    let entry = Book::load().unwrap().entries.remove(0);
    assert_eq!(entry.agent, "claude");
    assert!(entry.covers(app.reg.get("claude-1").unwrap()));
    assert!(!entry.covers(app.reg.get("claude-2").unwrap()));
    let page = screen(&mut app, 128, 40);
    assert!(
        page.contains("└─ ● work") && !page.contains("└─ ● side"),
        "{page}"
    );
    click(&mut app, "└─ ● work");
    click(&mut app, "[ ] All accounts");
    key(&mut app, KeyCode::Enter);
    let page = screen(&mut app, 128, 40);
    assert!(
        page.contains("├─ ● root") && page.contains("├─ ● work") && page.contains("└─ ● side"),
        "{page}"
    );
    key(&mut app, KeyCode::Home);
    // The header and the three independent logins, including root.
    for _ in 0..4 {
        key(&mut app, KeyCode::Down);
    }
    key(&mut app, KeyCode::Enter);
    assert!(screen(&mut app, 84, 22).contains("Add global reset"));
    key(&mut app, KeyCode::Esc);
    let mut side = app.reg.get("claude-2").unwrap().clone();
    side.update(|m| {
        m.hidden_in.insert(crate::access::Tab::Resets);
    })
    .unwrap();
    app.reload();
    let page = screen(&mut app, 128, 40);
    assert!(
        page.contains("└─ ● work") && !page.contains("● side"),
        "{page}"
    );
}

#[test]
fn shrinking_or_removing_a_reset_keeps_the_last_row_selected() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _) = app();
    app.dispatch(Action::Go(Page::Resets));
    app.dispatch(Action::GlobalEdit(None));
    key(&mut app, KeyCode::Char('c'));
    app.dispatch(Action::GlobalSave);
    let last = app.rows_len() - 1;
    app.sel[Page::Resets.index()] = last;
    app.dispatch(Action::GlobalEdit(Some(1)));
    app.dispatch(Action::GlobalToggle(1));
    app.dispatch(Action::GlobalSave);
    // All three logins became one. The previous last row moved up two.
    assert_eq!(app.rows_len(), last - 1);
    assert_eq!(app.row(), last - 2);
    app.dispatch(Action::GlobalRemove(1));
    assert_eq!(app.row(), app.rows_len() - 1);
    assert!(super::pages::resets::selected_account(&app).is_some());
}

#[test]
fn a_scrolled_account_picker_stays_under_the_mouse() {
    let sb = Sandbox::new();
    sb.native(Harness::Codex);
    for i in 1..=8 {
        crate::manage::create(Harness::Codex, &format!("blue{i}")).unwrap();
    }
    let (mut app, _) = app();
    app.dispatch(Action::GlobalEdit(None));
    key(&mut app, KeyCode::BackTab);
    key(&mut app, KeyCode::Up);
    let text = screen(&mut app, 84, 24);
    assert!(text.contains("4–8 of 8"), "{text}");
    let click = |name| mouse_at(&text, name, MouseEventKind::Down(MouseButton::Left));
    app.on_mouse(click("blue4"));
    let next = screen(&mut app, 84, 24);
    assert!(next.contains("4–8 of 8"), "{next}");
    app.on_mouse(click("blue5"));
    let both = screen(&mut app, 84, 24);
    assert!(
        both.contains("[x] blue4") && both.contains("[x] blue5"),
        "{both}"
    );
    assert!(both.contains("space tick · a all accounts"));
}

#[test]
fn delivered_schema_one_reset_clears_with_a_carried_root_and_an_expired_login() {
    use crate::{
        global::zone::Zone,
        testutil::week,
        usage::samples::{self, SampleSource},
    };
    use chrono::{Duration, Utc};
    let sb = Sandbox::new();
    sb.native(Harness::Codex);
    let now = Utc::now();
    let expected = now - Duration::minutes(20);
    let times = [
        expected - Duration::hours(2),
        expected - Duration::minutes(116),
    ];
    for (i, name) in ["amber", "violet", "mint", "slate"].into_iter().enumerate() {
        let mut a = crate::manage::create(Harness::Codex, name).unwrap();
        sb.login(&a);
        let mut snap = week(20., 85., 96);
        snap.fetched_at = now - Duration::days(3);
        if i < 2 {
            snap.fetched_at = times[i] - Duration::minutes(10);
            samples::record(&a, &snap, SampleSource::Background, 30).unwrap();
            snap.fetched_at = times[i];
            snap.windows[1].used_pct = 3.;
        }
        a.update(|m| {
            m.refresh.data = Some(snap);
            m.refresh.last_attempt = Some(now);
            m.refresh.needs_user = i == 2;
            m.enabled = i != 3;
        })
        .unwrap();
    }
    let (mut app, _) = app();
    for id in ["codex-0", "codex-1"] {
        let a = app.all.get_mut(id).unwrap();
        a.meta.identity.user_id = Some("person-a".into());
        a.meta.identity.account_id = Some("workspace-a".into());
    }
    app.derived.logged_in.insert("codex-0".into());
    app.all.get_mut("codex-0").unwrap().meta.refresh.data = Some(week(20., 85., 96));
    let file = crate::paths::global_resets();
    crate::fsx::write_json(&file,&serde_json::json!({"schema":1,"next_id":2,"last_zone":"UTC",
        "entries":[{"id":1,"agent":"codex","expected":expected,"zone":"UTC","added":expected-Duration::days(1)}]})).unwrap();
    app.dispatch(Action::Go(Page::Resets));
    let text = screen(&mut app, 120, 36);
    assert!(
        !text.contains("#1 ● Codex") && text.contains("+ Add a global reset"),
        "{text}"
    );
    let status = &app.globals.as_ref().unwrap()[0];
    assert_eq!(
        status
            .entry
            .arrivals
            .iter()
            .map(|a| a.at)
            .collect::<Vec<_>>(),
        times
    );
    assert!(status.waiting.is_empty());
    app.dispatch(Action::Go(Page::Analytics));
    key(&mut app, KeyCode::Char('H'));
    assert!(screen(&mut app, 80, 24).contains("1 promised · 1 came"));
    key(&mut app, KeyCode::Enter);
    let detail = screen(&mut app, 120, 40);
    for (name, at) in ["amber", "violet"].into_iter().zip(times) {
        assert!(
            detail.contains(&format!("{name} · ~{}", Zone::System.show(at))),
            "{detail}"
        );
    }
    assert!(
        detail.contains("mint · not seen · its login needs renewing"),
        "{detail}"
    );
    assert!(
        detail.contains("Announced as") && !detail.contains("slate") && !detail.contains("root ·")
    );
}

#[test]
fn standalone_root_is_in_the_tree_and_partial_without_note_has_no_separator() {
    let sb = Sandbox::new();
    sb.demo();
    let (mut app, _) = app();
    let at = chrono::Utc::now() + chrono::Duration::hours(1);
    crate::global::Book::save(
        None,
        Harness::Claude,
        &at.format(crate::global::zone::FORMAT).to_string(),
        "UTC",
        None,
        crate::global::Audience::All,
    )
    .unwrap();
    app.dispatch(Action::Go(Page::Resets));
    let page = screen(&mut app, 120, 40);
    assert!(page.contains("● root "), "{page}");
    app.dispatch(Action::Go(Page::Analytics));
    key(&mut app, KeyCode::Char('H'));
    let status = &mut app.globals.as_mut().unwrap()[0];
    let member = status.waiting.remove(0);
    status.entry.arrivals.push(crate::global::Arrival {
        member,
        at,
        after: at - chrono::Duration::minutes(5),
        by: at,
        exact: true,
    });
    for w in [80, 200] {
        let text = screen(&mut app, w, 30);
        assert!(
            text.contains("1/3 came") && !text.contains("1/3 came ·"),
            "{text}"
        );
    }
}

#[test]
fn global_tree_lines_up_unseen_waiting_and_no_data_branches() {
    let sb = Sandbox::new();
    sb.demo();
    let mut fresh = crate::manage::create(Harness::Claude, "fresh").unwrap();
    sb.login(&fresh);
    fresh.update(|m| m.refresh.data = None).unwrap();
    let (mut app, _) = app();
    app.all.get_mut("claude-1").unwrap().meta.refresh.needs_user = true;
    let at = chrono::Utc::now() + chrono::Duration::hours(1);
    crate::global::Book::save(
        None,
        Harness::Claude,
        &at.format(crate::global::zone::FORMAT).to_string(),
        "UTC",
        None,
        crate::global::Audience::All,
    )
    .unwrap();
    app.dispatch(Action::Go(Page::Resets));
    for width in [80, 200] {
        let text = screen(&mut app, width, 36);
        let branches: Vec<_> = text.lines().filter(|s| s.contains("─ ● ")).collect();
        let pos = |line: &str| line.chars().position(|c| c == '●').unwrap();
        assert!(
            branches.iter().all(|line| pos(line) == pos(branches[0])),
            "{text}"
        );
        for (name, state) in [
            ("work", "unseen"),
            ("side", "waiting"),
            ("fresh", "no data"),
        ] {
            assert!(
                branches
                    .iter()
                    .any(|l| l.contains(name) && l.contains(state)),
                "{text}"
            );
        }
    }
}
