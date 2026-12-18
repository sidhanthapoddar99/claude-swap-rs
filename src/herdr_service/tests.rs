use super::*;
use crate::testutil::Sandbox;

/// A stand-in `hc` that answers `server status` with the uptime in the file
/// `uptime` next to it, and the pid in the file `pid` when there is one, and
/// knows no terminal. Gives back the uptime file.
fn fake_hc(sb: &Sandbox, uptime_ms: i64) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = sb.root().join("hc");
    std::fs::create_dir_all(&dir).unwrap();
    let uptime = dir.join("uptime");
    std::fs::write(&uptime, uptime_ms.to_string()).unwrap();
    let hc = dir.join("hc");
    std::fs::write(
        &hc,
        format!(
            "#!/bin/sh\ncase \"$1 $2\" in\n  'server status') printf '{{\"uptime_ms\":%s,\"pid\":%s}}\\n' \"$(cat '{}')\" \"$(cat '{}' 2>/dev/null || echo null)\" ;;\n  *) exit 3 ;;\nesac\n",
            uptime.display(),
            dir.join("pid").display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("CSWAP_HC", &hc);
    uptime
}

/// A saved agent, as a save writes it.
fn saved(terminal: &str, waiting_since: Option<i64>) -> Entry {
    serde_json::from_value(serde_json::json!({
        "terminal": terminal,
        "agent": "claude",
        "account": "claude-1",
        "account_name": "work",
        "conversation": "open",
        "session": format!("s-{terminal}"),
        "resume": ["--resume", format!("s-{terminal}")],
        "options": [],
        "keep": true,
        "outlive": false,
        "notify": true,
        "waiting_since": waiting_since,
    }))
    .unwrap()
}

fn write_save(saved_at: i64, terminals: Vec<Entry>) {
    let snapshot = herdr_saved::Snapshot {
        saved_at,
        terminals,
        plain: Vec::new(),
    };
    fsx::write_json(&herdr_saved::file(false), &snapshot).unwrap();
}

fn how() -> How {
    How {
        asleep: true,
        ..How::default()
    }
}

/// Who the restore gave way to; none when it went ahead.
fn owner_of(r: Result<(Ctx, Restore)>) -> Option<By> {
    match r.unwrap().1 {
        Restore::GaveWay(by) => Some(by),
        Restore::Done(..) => None,
    }
}

/// The service and the window go through the same restore. After one start
/// of herdr's core only the first to claim it restores; the other gives way
/// until the core starts again.
#[test]
fn the_service_and_the_window_never_both_restore_one_start_of_herdr() {
    let sb = Sandbox::new();
    let uptime = fake_hc(&sb, 60_000);
    // Nothing waits: a claim is taken, and nothing is tried.
    write_save(chrono::Utc::now().timestamp(), vec![saved("t1", None)]);

    // A running service goes first, before it has claimed anything.
    let while_service_runs = fsx::try_with_lock(&run_lock(), || {
        assert!(runs());
        Ok(owner_of(herdr_saved::restore_locked(
            &[],
            how(),
            Some(By::Window),
        )))
    })
    .unwrap()
    .expect("the test holds the service's lock");
    assert_eq!(while_service_runs, Some(By::Service));
    assert_eq!(claim::read().unwrap(), None, "giving way claims nothing");
    assert!(!runs());

    // With no service running, the window claims this start ...
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Window))),
        None
    );
    assert_eq!(claim::read().unwrap().unwrap().by, By::Window);
    // ... and the service, started later, leaves it to the window ...
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Service))),
        Some(By::Window)
    );
    // ... while the window goes on with its own tries.
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Window))),
        None
    );
    // A restore by hand claims nothing and is never refused.
    assert_eq!(
        owner_of(herdr_saved::restore_locked(
            &["t1".into()],
            How {
                dry_run: true,
                ..how()
            },
            None
        )),
        None
    );

    // herdr's core starts again: the claim is free, and the service has it.
    std::fs::write(&uptime, "5000").unwrap();
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Service))),
        None
    );
    assert_eq!(claim::read().unwrap().unwrap().by, By::Service);
    // While the service runs, the window gives way to its claim.
    let while_service_runs = fsx::try_with_lock(&run_lock(), || {
        Ok(owner_of(herdr_saved::restore_locked(
            &[],
            how(),
            Some(By::Window),
        )))
    })
    .unwrap()
    .unwrap();
    assert_eq!(while_service_runs, Some(By::Service));
    // Nor between two runs of it ...
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Window))),
        Some(By::Service)
    );
    // ... but a service that went away for good leaves the rest to the window.
    let mut gone = claim::read().unwrap().unwrap();
    let long_ago = chrono::Utc::now().timestamp() - claim::SERVICE_GONE_SECS - 10;
    gone.at = long_ago;
    gone.last_try = Some(long_ago);
    fsx::write_json(&paths::root().join("herdr-restore.json"), &gone).unwrap();
    assert_eq!(
        owner_of(herdr_saved::restore_locked(&[], how(), Some(By::Window))),
        None
    );
    assert_eq!(claim::read().unwrap().unwrap().by, By::Window);
}

/// The window's minute and the service's minute both ask for an automatic
/// save. Each waits for the state lock, and only the first in each interval
/// writes.
#[test]
fn only_one_automatic_save_is_written_however_many_ask() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let c = Ctx::load().unwrap();
    // The other side holds the state lock for a while: this save waits.
    let (tx, rx) = std::sync::mpsc::channel();
    let other = std::thread::spawn(move || {
        herdr_closed::with_state_lock(|| {
            tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
            Ok(())
        })
        .unwrap()
    });
    rx.recv().unwrap();
    let begun = Instant::now();
    let first = herdr_saved::auto_save(&c, &|| false).unwrap();
    assert!(
        begun.elapsed() >= Duration::from_millis(250),
        "it waited for the lock"
    );
    other.join().unwrap();
    assert_eq!(first.wrote, Wrote::Yes);
    let written = herdr_saved::current().unwrap().unwrap().saved_at;
    // The other side's minute comes: not due, nothing written.
    let second = herdr_saved::auto_save(&Ctx::load().unwrap(), &|| false).unwrap();
    assert_eq!(second.wrote, Wrote::NotDue);
    assert_eq!(herdr_saved::current().unwrap().unwrap().saved_at, written);
}

/// A tick of the service after a stop: it never restores what the window
/// claimed, and nothing at all while "herdr restores asleep" is off.
#[test]
fn the_service_restores_nothing_the_window_has_or_the_settings_forbid() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let now = chrono::Utc::now().timestamp();
    // Saved before the core started: t1 waits for a restore now.
    write_save(now - 3_600, vec![saved("t1", None)]);
    let mut w = Watch {
        began: Instant::now(),
        core: None,
        said_no_core: false,
        said: Default::default(),
        error: None,
    };

    Settings::update(|s| s.herdr_restore_asleep = false).unwrap();
    assert!(matches!(tick(&mut w), Next::Wait(TICK)));
    let snapshot = herdr_saved::current().unwrap().unwrap();
    assert_eq!(
        herdr_saved::waiting_rows(&snapshot).len(),
        1,
        "the save marks it waiting"
    );
    assert_eq!(
        claim::read().unwrap(),
        None,
        "no claim while the setting is off"
    );

    Settings::update(|s| s.herdr_restore_asleep = true).unwrap();
    let core = herdr_saved::core(now).unwrap();
    herdr_closed::with_state_lock(|| claim::take(By::Window, &core, now))
        .unwrap()
        .unwrap();
    assert!(matches!(tick(&mut w), Next::Wait(TICK)));
    let claim = claim::read().unwrap().unwrap();
    assert_eq!((claim.by, claim.rounds), (By::Window, 0));

    Settings::update(|s| s.herdr_login_restore = false).unwrap();
    assert!(matches!(tick(&mut w), Next::Stop(_)));
}

#[test]
fn a_second_service_ends_at_once() {
    let _sb = Sandbox::new();
    let held = fsx::try_with_lock(&run_lock(), || {
        let begun = Instant::now();
        run_cmd().unwrap();
        Ok(begun.elapsed())
    })
    .unwrap()
    .unwrap();
    assert!(held < Duration::from_secs(5));
    assert!(std::fs::read_to_string(log_file())
        .unwrap()
        .contains("Another login service runs already"));
}

/// A stand-in for busctl and systemctl. `busctl` answers "b true" from its
/// `from`-th call on (0: never), and `systemctl` prints what the file
/// `state` holds. Gives back the folder they read.
fn fake_service_managers(sb: &Sandbox, from: u32, state: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let dir = sb.root().join("managers");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("from"), from.to_string()).unwrap();
    std::fs::write(dir.join("state"), state).unwrap();
    let d = dir.display();
    let busctl = format!(
        "#!/bin/sh\nn=$(( $(cat '{d}/calls' 2>/dev/null || echo 0) + 1 ))\necho $n > '{d}/calls'\nfrom=$(cat '{d}/from')\nif [ \"$from\" -gt 0 ] && [ \"$n\" -ge \"$from\" ]; then echo 'b true'; else echo 'b false'; fi\n"
    );
    let systemctl = format!("#!/bin/sh\ncat '{d}/state'\n");
    for (name, text) in [("busctl", busctl), ("systemctl", systemctl)] {
        let path = dir.join(name);
        std::fs::write(&path, text).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::env::set_var("CSWAP_BUSCTL", dir.join("busctl"));
    std::env::set_var("CSWAP_SYSTEMCTL", dir.join("systemctl"));
    dir
}

fn watch() -> Watch {
    Watch {
        began: Instant::now(),
        core: None,
        said_no_core: false,
        said: Default::default(),
        error: None,
    }
}

/// While the machine goes down the service writes no save, so the agents
/// that end with it stay in the list the next boot restores.
#[cfg(target_os = "linux")]
#[test]
fn no_save_is_written_while_the_machine_shuts_down() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let before = chrono::Utc::now().timestamp() - 3_600;
    write_save(before, vec![saved("t1", None), saved("t2", None)]);
    let saved_at = || herdr_saved::current().unwrap().unwrap().saved_at;

    // logind says a shutdown is being prepared: nothing is saved.
    let dir = fake_service_managers(&sb, 1, "running");
    assert!(shutdown::going_down());
    assert!(matches!(tick(&mut watch()), Next::Wait(_)));
    assert_eq!(saved_at(), before);
    assert!(std::fs::read_to_string(log_file())
        .unwrap()
        .contains("The system is shutting down: no save and no restore"));

    // The user manager stops this login's units: the same.
    std::fs::write(dir.join("from"), "0").unwrap();
    std::fs::write(dir.join("state"), "stopping").unwrap();
    assert!(shutdown::going_down());
    assert!(matches!(tick(&mut watch()), Next::Wait(_)));
    assert_eq!(saved_at(), before);

    // The shutdown is announced while the save scans: it is not written.
    std::fs::write(dir.join("state"), "running").unwrap();
    std::fs::write(dir.join("calls"), "0").unwrap();
    // The tick asks first (call 1), the save asks before it writes (call 2).
    std::fs::write(dir.join("from"), "2").unwrap();
    let mut w = watch();
    assert!(matches!(tick(&mut w), Next::Wait(_)));
    assert_eq!(saved_at(), before);
    assert!(std::fs::read_to_string(log_file())
        .unwrap()
        .contains("began shutting down during a save"));

    // Running again: the save is written.
    std::fs::write(dir.join("from"), "0").unwrap();
    assert!(!shutdown::going_down());
    assert!(matches!(tick(&mut watch()), Next::Wait(_)));
    assert!(saved_at() > before);
}

/// The guard is asked after the scan, right before the write.
#[test]
fn a_save_held_back_at_the_last_moment_writes_nothing() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let before = chrono::Utc::now().timestamp() - 3_600;
    write_save(before, vec![saved("t1", None)]);
    let asked = std::cell::Cell::new(0);
    let held = herdr_saved::auto_save(&Ctx::load().unwrap(), &|| {
        asked.set(asked.get() + 1);
        true
    })
    .unwrap();
    assert_eq!(held.wrote, Wrote::Held);
    assert_eq!(asked.get(), 1);
    assert_eq!(herdr_saved::current().unwrap().unwrap().saved_at, before);
    assert_eq!(herdr_saved::current().unwrap().unwrap().terminals.len(), 1);
}

/// herdr's core as the fake `hc` and a fake /proc show it: process `pid`,
/// started `ticks` after this boot.
fn fake_core_process(sb: &Sandbox, pid: u32, ticks: u64) {
    let hc = sb.root().join("hc");
    std::fs::write(hc.join("pid"), pid.to_string()).unwrap();
    let proc = crate::sessions::proc_dir();
    let random = proc.join("sys/kernel/random");
    std::fs::create_dir_all(&random).unwrap();
    std::fs::write(random.join("boot_id"), "boot-1\n").unwrap();
    let mut fields = vec!["S".to_string()];
    fields.extend(std::iter::repeat_n("0".to_string(), 18));
    fields.push(ticks.to_string());
    fields.extend(std::iter::repeat_n("0".to_string(), 5));
    let dir = proc.join(pid.to_string());
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("stat"),
        format!("{pid} (herdr core) {}\n", fields.join(" ")),
    )
    .unwrap();
}

/// The blocker of the review: `on` started the service while the setting
/// still said off, so it ended at once and stayed ended. The setting is on
/// before systemd starts it now, and goes back when that fails.
#[cfg(target_os = "linux")]
#[test]
fn turning_the_service_on_sets_the_setting_before_the_service_starts() {
    use std::os::unix::fs::PermissionsExt;
    let sb = Sandbox::new();
    std::env::set_var("XDG_CONFIG_HOME", sb.root().join("config"));
    let seen = sb.root().join("setting-at-start");
    let fail = sb.root().join("fail");
    let fake = sb.root().join("systemctl");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\ncase \"$*\" in\n  *'enable --now'*)\n    [ -e '{fail}' ] && exit 1\n    cp '{settings}' '{seen}' ;;\nesac\nexit 0\n",
            fail = fail.display(),
            settings = paths::settings_file().display(),
            seen = seen.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("CSWAP_SYSTEMCTL", &fake);

    Settings::update(|s| s.herdr_login_restore = false).unwrap();
    set(true).unwrap();
    let at_start: Settings =
        serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
    assert!(at_start.herdr_login_restore, "on before the service starts");
    assert!(Settings::load().unwrap().herdr_login_restore);

    // systemd refuses: the setting is as it was.
    set(false).unwrap();
    std::fs::write(&fail, "").unwrap();
    assert!(set(true).is_err());
    assert!(!Settings::load().unwrap().herdr_login_restore);
}

/// Review finding 2: herdr started again while the service waited for the
/// kept terminals. The round of the old start is dropped, and nothing is
/// written over the new start's claim.
#[cfg(target_os = "linux")]
#[test]
fn a_round_is_dropped_when_herdr_started_again_during_the_wait() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    fake_core_process(&sb, 57, 9_000);
    let now = chrono::Utc::now().timestamp();
    write_save(now - 3_600, vec![saved("t1", Some(now - 60))]);
    let waiting = herdr_saved::current().unwrap().unwrap().terminals;
    // The tick saw the start before: process 42.
    let old = claim::Core {
        started: now - 60,
        id: Some("boot-1:42:900".into()),
    };
    let mut w = watch();
    restore_due(&mut w, &Settings::load().unwrap(), &old, now, &waiting, &[]);
    let on_disk = claim::read().unwrap().unwrap();
    assert_eq!(on_disk.core_id.as_deref(), Some("boot-1:57:9000"));
    assert_eq!(
        (on_disk.by, on_disk.rounds, on_disk.round_at),
        (By::Service, 0, None)
    );
    assert_eq!(on_disk.last_try, None, "nothing was restored");
    assert!(std::fs::read_to_string(log_file())
        .unwrap()
        .contains("herdr started again"));
}

/// Review finding 3: a resume from suspend moves the start worked out from
/// the clock; the core's process says it is the same start. A stop and a
/// start of herdr within seconds is a new one.
#[cfg(target_os = "linux")]
#[test]
fn the_core_is_known_by_its_process_across_a_suspend_and_a_quick_restart() {
    let sb = Sandbox::new();
    let uptime = fake_hc(&sb, 3_000);
    fake_core_process(&sb, 42, 900);
    let now = chrono::Utc::now().timestamp();
    let core = herdr_saved::core(now).unwrap();
    assert_eq!(core.id.as_deref(), Some("boot-1:42:900"));
    herdr_closed::with_state_lock(|| claim::take(By::Window, &core, now))
        .unwrap()
        .unwrap();
    // An hour asleep: the uptime did not grow, the clock did.
    let woke = herdr_saved::core(now + 3_600).unwrap();
    assert_eq!(woke.started - core.started, 3_600);
    assert_eq!(
        herdr_closed::with_state_lock(|| claim::take(By::Service, &woke, now + 3_600)).unwrap(),
        Err(By::Window)
    );
    // herdr stopped and started again 4 s later: another process.
    std::fs::write(&uptime, "1000").unwrap();
    fake_core_process(&sb, 57, 9_000);
    let next = herdr_saved::core(now + 5).unwrap();
    assert!((next.started - core.started).abs() <= 10, "close in time");
    let claimed = herdr_closed::with_state_lock(|| claim::take(By::Service, &next, now + 5))
        .unwrap()
        .unwrap();
    assert_eq!((claimed.by, claimed.rounds), (By::Service, 0));
}

/// Review finding 4: the window's automatic save is held back while the
/// machine goes down, as the service's is. A save asked for by hand is not.
#[cfg(target_os = "linux")]
#[test]
fn the_windows_automatic_save_waits_while_the_machine_shuts_down() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let before = chrono::Utc::now().timestamp() - 3_600;
    write_save(before, vec![saved("t1", None), saved("t2", None)]);
    let saved_at = || herdr_saved::current().unwrap().unwrap().saved_at;
    fake_service_managers(&sb, 1, "running");
    herdr_saved::save_cmd(true, false, true).unwrap();
    assert_eq!(saved_at(), before, "--auto");
    herdr_saved::save_cmd(false, true, true).unwrap();
    assert_eq!(saved_at(), before, "--changed");
    herdr_saved::save_cmd(false, false, true).unwrap();
    assert!(saved_at() > before, "by hand");
}

/// Review finding 5: between two runs of the service (systemd waits 30 s)
/// the window does not take its claim, nor after the service tried every
/// round.
#[cfg(target_os = "linux")]
#[test]
fn the_window_waits_for_a_service_between_two_runs() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    fake_core_process(&sb, 42, 900);
    let now = chrono::Utc::now().timestamp();
    let core = herdr_saved::core(now).unwrap();
    let mut service = herdr_closed::with_state_lock(|| claim::take(By::Service, &core, now))
        .unwrap()
        .unwrap();
    service = herdr_closed::with_state_lock(|| claim::note_round(&service, now))
        .unwrap()
        .unwrap();
    assert!(!runs(), "no service runs in the test");
    let window =
        |at: i64| herdr_closed::with_state_lock(|| claim::take(By::Window, &core, at)).unwrap();
    assert_eq!(window(now + 30), Err(By::Service));
    assert!(
        window(now + claim::SERVICE_GONE_SECS + 1).is_ok(),
        "gone for good"
    );
    // A service that tried every round keeps its claim.
    let mut done = service.clone();
    done.rounds = claim::ROUNDS;
    fsx::write_json(&paths::root().join("herdr-restore.json"), &done).unwrap();
    assert_eq!(window(now + 10_000), Err(By::Service));
}

/// With no agent waiting after a stop of herdr, the automatic restore
/// still brings back the plain terminals that do, and writes down which
/// still wait: here herdr refuses to start one, so it waits on.
#[test]
fn the_automatic_restore_brings_back_plain_terminals_alone() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let now = chrono::Utc::now().timestamp();
    let row: Plain = serde_json::from_value(serde_json::json!({
        "terminal": "t1", "created_ms": 1, "policy": "shell", "cwd": "/",
    }))
    .unwrap();
    let snapshot = herdr_saved::Snapshot {
        saved_at: now - 3600,
        terminals: Vec::new(),
        plain: vec![row],
    };
    fsx::write_json(&herdr_saved::file(false), &snapshot).unwrap();
    let (_, done) = herdr_saved::restore_locked(&[], how(), Some(By::Window)).unwrap();
    let Restore::Done(_, agents, plain) = done else {
        panic!("the window has the claim");
    };
    assert!(agents.is_empty());
    assert_eq!(plain.len(), 1);
    assert!(matches!(plain[0].did, Did::Failed(_)), "{:?}", plain[0].did);
    let after = herdr_saved::current().unwrap().unwrap();
    assert!(after.plain[0].waiting_since.is_some() && after.plain[0].tried_at.is_some());
    assert_eq!(
        plain_restore::waiting(&after, now - 60).len(),
        1,
        "it waits on"
    );
}

fn plain_row(terminal: &str) -> Plain {
    serde_json::from_value(serde_json::json!({
        "terminal": terminal, "created_ms": 1, "policy": "shell", "cwd": "/",
    }))
    .unwrap()
}

/// Blocker 2: the save before has rows that may run elsewhere now, or were
/// closed on purpose. Unnamed, none of them is started; a named one is
/// tried, and the last save is not written for it.
#[test]
fn a_restore_from_the_save_before_starts_only_the_plain_terminals_named() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let now = chrono::Utc::now().timestamp();
    let last = herdr_saved::Snapshot {
        saved_at: now,
        terminals: Vec::new(),
        plain: vec![plain_row("t9")],
    };
    fsx::write_json(&herdr_saved::file(false), &last).unwrap();
    let before = herdr_saved::Snapshot {
        saved_at: now - 3600,
        terminals: Vec::new(),
        plain: vec![plain_row("t1"), plain_row("t2")],
    };
    fsx::write_json(&herdr_saved::file(true), &before).unwrap();
    let previous = How {
        previous: true,
        ..How::default()
    };
    let plain_of = |r: Result<(Ctx, Restore)>| match r.unwrap().1 {
        Restore::Done(_, _, plain) => plain,
        Restore::GaveWay(_) => panic!("no claim"),
    };
    assert!(plain_of(herdr_saved::restore_locked(&[], previous, None)).is_empty());
    let named = plain_of(herdr_saved::restore_locked(&["t1".into()], previous, None));
    assert_eq!(named.len(), 1);
    assert_eq!(named[0].row.terminal, "t1");
    assert_eq!(
        herdr_saved::current().unwrap().unwrap(),
        last,
        "the last save is as it was"
    );
}

/// `restore --plain` with an agent's name says so, instead of doing
/// nothing.
#[test]
fn restore_plain_refuses_an_agents_name() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    write_save(chrono::Utc::now().timestamp(), vec![saved("t1", None)]);
    let plain = How {
        plain_only: true,
        ..How::default()
    };
    let err = herdr_saved::restore_locked(&["t1".into()], plain, None)
        .err()
        .expect("t1 is an agent");
    assert!(
        format!("{err:#}").contains("t1 is not a plain terminal in the save"),
        "{err:#}"
    );
}

/// Finding 5: a try for plain terminals alone keeps the agents' counts the
/// claim has.
#[test]
fn a_try_for_plain_terminals_keeps_the_agents_counts() {
    let sb = Sandbox::new();
    fake_hc(&sb, 60_000);
    let now = chrono::Utc::now().timestamp();
    let before_stop = herdr_saved::Snapshot {
        saved_at: now - 3600,
        terminals: Vec::new(),
        plain: vec![plain_row("t1")],
    };
    fsx::write_json(&herdr_saved::file(false), &before_stop).unwrap();
    herdr_saved::restore_locked(&[], how(), Some(By::Window)).unwrap();
    let claimed = claim::read().unwrap().unwrap();
    herdr_closed::with_state_lock(|| claim::note_try(&claimed, Some((3, 0)), None, now)).unwrap();
    herdr_saved::restore_locked(&[], how(), Some(By::Window)).unwrap();
    let after = claim::read().unwrap().unwrap();
    assert_eq!((after.back, after.not_back), (3, 0));
    assert!(after.last_try.is_some_and(|at| at >= now));
}
