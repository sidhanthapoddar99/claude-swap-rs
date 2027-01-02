//! The login service. herdr's core starts at login without a window, and
//! kept terminals come back in it as empty shells, but the cswap layout that
//! brings the agents back, and that saves what runs, lives in a herdr window.
//! With no window open nothing came back, and the save went stale.
//!
//! So `cswap herdr service run` starts at every login (`unit` installs it,
//! Settings › Integrations › herdr › "Restore agents at login" turns it on
//! and off). It waits for the core, then does what the layout's footer does
//! every minute: an automatic save, and after a stop of herdr the automatic
//! restore of the agents that wait, asleep, through `cswap herdr restore`'s
//! own code. It waits for herdr to bring kept terminals back first, so an
//! agent goes into its own terminal and not into a new one.
//!
//! The window and the service never both restore after one start of herdr
//! (`claim`), and only one of them writes a save at a time: both save under
//! the herdr state lock, and only when one is due.

pub(crate) mod claim;
pub(crate) mod shutdown;
pub(crate) mod unit;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Result;
use serde_json::json;

use crate::cli::Ctx;
use crate::herdr::Terminal;
use crate::herdr_plain::restore::{self as plain_restore, Back};
use crate::herdr_plain::Plain;
use crate::herdr_saved::{self, Did, Entry, How, Outcome, Restore, Wrote};
use crate::store::Settings;
use crate::{fsx, herdr_closed, herdr_sleep, paths};
use claim::By;

/// How long the service waits for herdr's core before it says so in its log.
/// It goes on asking after that, less often.
const CORE_WAIT: Duration = Duration::from_secs(5 * 60);
/// How long it waits for herdr to bring kept terminals back after a stop.
const SETTLE: Duration = Duration::from_secs(120);
/// How often it does the layout's minute: a save when one is due, and a
/// restore when agents wait.
const TICK: Duration = Duration::from_secs(60);
/// Within one round, a launch that failed or was not seen running is tried
/// again after these, as the layout does (`restoreWithRetries`).
const RETRY_WITHIN: [Duration; 2] = [Duration::from_secs(2), Duration::from_secs(8)];

/// The lock a running service holds for as long as it runs. A lock, not a
/// pid file: it goes when the process goes, however it ends.
fn run_lock() -> PathBuf {
    paths::root().join("herdr-service")
}

/// Does a login service run now, for this cswap home?
pub(crate) fn runs() -> bool {
    fsx::lock_held(&run_lock()).unwrap_or(false)
}

pub(crate) fn log_file() -> PathBuf {
    paths::root().join("logs").join("herdr-service.log")
}

/// A line in the service's log, and on stderr, which the service manager
/// keeps too. Best effort: the work matters more than its log.
fn log(line: &str) {
    let text = format!(
        "{} {line}\n",
        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
    );
    eprint!("{text}");
    let path = log_file();
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 1 << 20) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    use std::io::Write;
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
    {
        let _ = f.write_all(text.as_bytes());
    }
}

// ---------------------------------------------------------------------- run

/// `cswap herdr service run`: what the login service runs. One per cswap
/// home: a second one ends at once.
pub fn run_cmd() -> Result<()> {
    // A probe from `runs` holds the lock for a moment: try a few times.
    for _ in 0..10 {
        if let Some(()) = fsx::try_with_lock(&run_lock(), serve)? {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    log("Another login service runs already: this one ends.");
    Ok(())
}

/// What the service does next.
enum Next {
    Wait(Duration),
    /// It is not wanted: end, and stay ended.
    Stop(String),
    /// End with an error, so the service manager starts it again.
    Restart(String),
}

/// What the service has seen, so that it says each thing once.
struct Watch {
    began: Instant,
    /// The start of the core it last reached.
    core: Option<claim::Core>,
    said_no_core: bool,
    said: std::collections::HashSet<&'static str>,
    error: Option<String>,
}

impl Watch {
    fn once(&mut self, key: &'static str, line: &str) {
        if self.said.insert(key) {
            log(line);
        }
    }

    /// Say an error when it is new; the same one again every minute is noise.
    fn error(&mut self, line: String) {
        if self.error.as_ref() != Some(&line) {
            log(&line);
            self.error = Some(line);
        }
    }
}

fn serve() -> Result<()> {
    log(&format!(
        "Started (pid {}, cswap {}).",
        std::process::id(),
        env!("CARGO_PKG_VERSION")
    ));
    let mut w = Watch {
        began: Instant::now(),
        core: None,
        said_no_core: false,
        said: Default::default(),
        error: None,
    };
    loop {
        match tick(&mut w) {
            Next::Wait(d) => std::thread::sleep(d),
            Next::Stop(why) => {
                log(&why);
                return Ok(());
            }
            Next::Restart(why) => {
                log(&why);
                anyhow::bail!(why);
            }
        }
    }
}

/// Was this program replaced on disk, by an update? Then the service
/// manager should start the new one.
fn replaced() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_link("/proc/self/exe")
            .is_ok_and(|p| p.to_string_lossy().ends_with(" (deleted)"))
}

/// One minute of the service.
fn tick(w: &mut Watch) -> Next {
    if replaced() {
        return Next::Restart("cswap was updated: ending, so the new one starts.".into());
    }
    let c = match Ctx::load() {
        Ok(c) => c,
        Err(e) => {
            w.error(format!("Cannot read cswap's settings: {e:#}"));
            return Next::Wait(TICK);
        }
    };
    if !c.settings.herdr_login_restore {
        return Next::Stop(
            "\"Restore agents at login\" is off in Settings: the service ends. `cswap herdr service off` removes it.".into(),
        );
    }
    // While the machine goes down its agents end: a save now would list
    // fewer than ran, and a restore would start what is about to end.
    if shutdown::going_down() {
        w.once(
            "going-down",
            "The system is shutting down: no save and no restore from now on.",
        );
        return Next::Wait(Duration::from_secs(10));
    }
    let now = c.now.timestamp();
    let core = match herdr_saved::core(now) {
        Ok(core) => core,
        Err(e) => {
            if w.core.is_some() {
                w.error(format!("herdr's core does not answer: {e:#}"));
                return Next::Wait(Duration::from_secs(10));
            }
            let waited = w.began.elapsed();
            if waited < CORE_WAIT {
                return Next::Wait(Duration::from_secs(2));
            }
            if !w.said_no_core {
                w.said_no_core = true;
                log(&format!(
                    "herdr's core has not answered in {} min, so nothing is restored yet ({e:#}). The service goes on asking every 30 s.",
                    CORE_WAIT.as_secs() / 60
                ));
            }
            return Next::Wait(Duration::from_secs(30));
        }
    };
    if !w
        .core
        .as_ref()
        .is_some_and(|old| core.same(old.started, old.id.as_deref()))
    {
        let at = chrono::DateTime::from_timestamp(core.started, 0)
            .map(|t| {
                t.with_timezone(&chrono::Local)
                    .format("%H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default();
        log(&format!("herdr's core answers; it started at {at}."));
        w.core = Some(core.clone());
        w.said.clear();
    }
    w.error = None;
    let saved = match herdr_saved::auto_save(&c, &shutdown::going_down) {
        Ok(saved) => saved,
        Err(e) => {
            w.error(format!("Could not save: {e:#}"));
            return Next::Wait(TICK);
        }
    };
    if saved.wrote == Wrote::Held {
        w.once(
            "going-down",
            "The system began shutting down during a save: it was not written.",
        );
        return Next::Wait(Duration::from_secs(10));
    }
    let Some(snapshot) = saved.snapshot else {
        return Next::Wait(TICK);
    };
    let waiting: Vec<Entry> = herdr_saved::waiting_rows(&snapshot)
        .into_iter()
        .cloned()
        .collect();
    let plain: Vec<Plain> = plain_restore::waiting(&snapshot, core.started)
        .into_iter()
        .cloned()
        .collect();
    if saved.wrote == Wrote::Yes {
        log(&format!(
            "Saved {} agents{}{}.",
            snapshot.terminals.len() - waiting.len(),
            match waiting.len() {
                0 => String::new(),
                n => format!("; {n} wait for a restore"),
            },
            match plain.len() {
                0 => String::new(),
                n => format!("; {n} plain terminals wait"),
            }
        ));
    }
    if waiting.is_empty() && plain.is_empty() {
        return Next::Wait(TICK);
    }
    restore_due(w, &c.settings, &core, now, &waiting, &plain);
    Next::Wait(TICK)
}

/// After a stop of herdr: claim the restore, and run a round of it when one
/// is due.
fn restore_due(
    w: &mut Watch,
    settings: &Settings,
    core: &claim::Core,
    now: i64,
    waiting: &[Entry],
    plain: &[Plain],
) {
    // The same rule as the layout's: only "herdr restores asleep" brings
    // agents back by itself. A plain terminal comes back as a shell, or
    // with a command it was told to run again, whatever that setting says.
    let agents_too = herdr_sleep::restores_asleep(settings) && !waiting.is_empty();
    if !herdr_sleep::restores_asleep(settings) && !waiting.is_empty() {
        w.once(
            "asleep-off",
            &format!(
                "{} agents wait for a restore. \"herdr restores asleep\" is off, so they wait for Restore in herdr or `cswap herdr restore`.",
                waiting.len()
            ),
        );
    }
    if !agents_too && plain.is_empty() {
        return;
    }
    let waiting = if agents_too { waiting } else { &[] };
    let claimed = match herdr_closed::with_state_lock(|| claim::take(By::Service, core, now)) {
        Ok(Ok(claimed)) => claimed,
        Ok(Err(owner)) => {
            w.once(
                "owner",
                &format!(
                    "{} brings the agents back after this start of herdr: the service leaves them alone.",
                    capital(owner.name())
                ),
            );
            return;
        }
        Err(e) => {
            w.error(format!("Cannot claim the restore: {e:#}"));
            return;
        }
    };
    if !claim::round_due(&claimed, now) {
        if claimed.rounds >= claim::ROUNDS {
            w.once(
                "given-up",
                &format!(
                    "{} agents and {} plain terminals still wait after {} rounds: they are left to Restore in herdr or `cswap herdr restore`.",
                    waiting.len(),
                    plain.len(),
                    claimed.rounds
                ),
            );
        }
        return;
    }
    if claimed.rounds == 0 {
        settle(waiting, plain);
    }
    // The settle wait can take two minutes: the machine may be going down
    // now, herdr may have started again, or the window may have the claim.
    if shutdown::going_down() {
        log("The system is shutting down: the restore waits for the next start.");
        return;
    }
    let now = chrono::Utc::now().timestamp();
    let Ok(core) = herdr_saved::core(now) else {
        log("herdr's core stopped answering during the wait: no restore this time.");
        return;
    };
    let round = herdr_closed::with_state_lock(|| match claim::take(By::Service, &core, now)? {
        Ok(fresh) if fresh == claimed => claim::note_round(&fresh, now),
        _ => Ok(None),
    });
    let round = match round {
        Ok(Some(c)) => c,
        Ok(None) => {
            log("herdr started again, or the window took over, during the wait: no restore this time.");
            return;
        }
        Err(e) => {
            w.error(format!("Cannot write down the restore: {e:#}"));
            return;
        }
    };
    log(&format!(
        "Round {}: restoring the {} agents that wait, asleep, and {} plain terminals.",
        round.rounds,
        waiting.len(),
        plain.len()
    ));
    // By name: with saving off, the marks are in this save's answer only.
    restore_round(
        &round,
        waiting.iter().map(|e| e.terminal.clone()).collect(),
        !agents_too,
    );
}

fn capital(text: &str) -> String {
    let mut chars = text.chars();
    chars
        .next()
        .map(|c| c.to_uppercase().chain(chars).collect())
        .unwrap_or_default()
}

/// The saved terminals of `rows` and `plain` that herdr is still bringing
/// back: kept ones that ended with the stop. A terminal herdr cannot be
/// asked about is counted too: waiting is safe, a second terminal is not.
fn recovering(rows: &[Entry], plain: &[Plain]) -> Vec<String> {
    // A plain terminal is its own only when made at the same time: its
    // address may be another's now.
    let agents = rows
        .iter()
        .filter(|e| e.keep && e.displaced_from.is_none())
        .map(|e| (&e.terminal, None));
    let plain = plain
        .iter()
        .filter(|r| r.keep)
        .map(|r| (&r.terminal, Some(r.created_ms)));
    agents
        .chain(plain)
        .filter(|(t, made)| match Terminal::lookup(t) {
            Ok(Some(t)) => t.recovering() && made.is_none_or(|ms| t.created_ms == Some(ms)),
            Ok(None) => false,
            Err(_) => true,
        })
        .map(|(t, _)| t.clone())
        .collect()
}

/// Wait until herdr has brought back the kept terminals of `rows`, or for
/// `SETTLE` at most. Otherwise the restore would find such a terminal ended
/// and start the agent in a new one, beside the empty shell herdr brings back.
fn settle(rows: &[Entry], plain: &[Plain]) {
    let begun = Instant::now();
    let mut said = false;
    loop {
        let left = recovering(rows, plain);
        if left.is_empty() {
            if said {
                log("herdr brought the kept terminals back.");
            }
            return;
        }
        if begun.elapsed() >= SETTLE {
            log(&format!(
                "herdr has not brought back {} after {} s: restoring anyway.",
                left.join(", "),
                SETTLE.as_secs()
            ));
            return;
        }
        if !said {
            log(&format!(
                "Waiting for herdr to bring back kept terminals: {}.",
                left.join(", ")
            ));
            said = true;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// One round under `claimed`: restore the agents in `only`, the ones that
/// wait, and the plain terminals that wait, then retry the launches that
/// failed or were not seen running, as the layout does. `plain_only`: no
/// agent. The claim ends with what the round as a whole came to.
fn restore_round(claimed: &claim::Claim, mut only: Vec<String>, mut plain_only: bool) {
    // Each agent of the round, and whether it is back by its latest try.
    let mut back_by_now: std::collections::BTreeMap<String, bool> = Default::default();
    let delays = std::iter::once(Duration::ZERO).chain(RETRY_WITHIN);
    for (i, delay) in delays.enumerate() {
        std::thread::sleep(delay);
        if i > 0 && shutdown::going_down() {
            log("The system is shutting down: no more tries.");
            break;
        }
        let how = How {
            asleep: true,
            plain_only,
            ..How::default()
        };
        match herdr_saved::restore_locked(&only, how, Some(By::Service)) {
            Ok((_, Restore::GaveWay(owner))) => {
                log(&format!(
                    "{} restores now: the service gives way.",
                    capital(owner.name())
                ));
                return;
            }
            Ok((_, Restore::Done(_, done, plain))) => {
                for b in &plain {
                    log(&plain_line(b));
                }
                for o in &done {
                    log(&outcome_line(o));
                    back_by_now.insert(o.saved.terminal.clone(), herdr_saved::came_back(&o.did));
                }
                only = done
                    .iter()
                    .filter(|o| herdr_saved::failed(&o.did))
                    .map(|o| o.saved.terminal.clone())
                    .collect();
                let back = done
                    .iter()
                    .filter(|o| herdr_saved::came_back(&o.did))
                    .count();
                let plain_back = plain.iter().filter(|b| b.came_back()).count();
                log(&format!(
                    "Try {}: {back} of {} agents and {plain_back} of {} plain terminals back or there already.",
                    i + 1,
                    done.len(),
                    plain.len()
                ));
                // The agents are done: a try more for the plain terminals
                // still coming back, alone.
                if only.is_empty() {
                    if !plain.iter().any(Back::still_waits) {
                        break;
                    }
                    plain_only = true;
                }
            }
            Err(e) => log(&format!("Try {}: the restore failed: {e:#}", i + 1)),
        }
    }
    // Each try wrote down its own agents only: the round's totals instead.
    if !back_by_now.is_empty() {
        let back = back_by_now.values().filter(|b| **b).count();
        let not_back = back_by_now.len() - back;
        let noted = herdr_closed::with_state_lock(|| claim::note_counts(claimed, back, not_back));
        if let Err(e) = noted {
            log(&format!("Cannot write down the restore: {e:#}"));
        }
    }
}

/// One agent of a restore, for the log.
fn outcome_line(o: &Outcome) -> String {
    let e = &o.entry;
    let who = format!(
        "{} {} on {}{}",
        o.saved.terminal,
        e.agent,
        e.account_name,
        if e.asleep { ", asleep" } else { "" }
    );
    let what = match &o.did {
        Did::Typed { started: true } => format!("back in {}", e.terminal),
        Did::Typed { started: false } => format!("typed into {}, not seen running yet", e.terminal),
        Did::Run { address } => format!("back in a new terminal, {address}"),
        Did::There { why, .. } | Did::Skipped(why) => format!("left alone: {why}"),
        Did::Failed(why) => format!("not started: {why}"),
    };
    format!("  {who}: {what}")
}

/// One plain terminal of a restore, for the log.
fn plain_line(b: &Back) -> String {
    let r = &b.row;
    let who = format!(
        "{} {}",
        r.terminal,
        r.label
            .as_ref()
            .or(r.name.as_ref())
            .or(r.program.as_ref())
            .map_or("terminal", |n| n)
    );
    let what = match &b.did {
        Did::Typed { .. } => format!("back, `{}` typed at its shell", b.line),
        Did::Run { address } => format!("back in a new terminal, {address}"),
        Did::There { why, .. } | Did::Skipped(why) => format!("left alone: {why}"),
        Did::Failed(why) => format!("not started: {why}"),
    };
    format!("  {who}: {what}")
}

// ------------------------------------------------------------------ manage

/// Turn "Restore agents at login" on or off: the setting, and the service
/// with it.
pub fn set(on: bool) -> Result<()> {
    if on {
        anyhow::ensure!(unit::SUPPORTED, "{}", unit::UNSUPPORTED);
        // The setting first: a service that starts and finds it off ends,
        // and does not come back by itself.
        let was = Settings::load()?.herdr_login_restore;
        Settings::update(|s| s.herdr_login_restore = true)?;
        if let Err(e) = unit::on() {
            let _ = Settings::update(|s| s.herdr_login_restore = was);
            return Err(e);
        }
    } else {
        // The setting first: a service that cannot be removed ends by itself.
        Settings::update(|s| s.herdr_login_restore = false)?;
        unit::off()?;
    }
    Ok(())
}

/// Where the login service stands.
pub struct Status {
    pub setting: bool,
    pub unit: unit::State,
    pub runs: bool,
    pub last: Option<claim::Claim>,
    pub saved_at: Option<i64>,
}

impl Status {
    /// The setting says on, and the service is not there to do it. Never
    /// on an OS it does not run on.
    pub fn missing(&self) -> bool {
        unit::SUPPORTED && self.setting && !(self.unit.installed && self.unit.enabled)
    }
}

pub fn status() -> Result<Status> {
    Ok(Status {
        setting: Settings::load()?.herdr_login_restore,
        unit: unit::state()?,
        runs: runs(),
        last: claim::read()?,
        saved_at: herdr_saved::current()?.map(|s| s.saved_at),
    })
}

/// "4 min ago", from seconds since 1970.
fn ago(at: i64) -> String {
    herdr_saved::ago_at(chrono::Utc::now().timestamp(), at)
}

/// The last automatic restore after a stop, in a line; none when there was none.
pub fn last_line(last: &claim::Claim) -> String {
    match last.last_try {
        None => format!(
            "{} claimed it {}, nothing tried yet",
            last.by.name(),
            ago(last.at)
        ),
        Some(at) => {
            let mut line = format!(
                "{} by {}: {} back, {} not",
                ago(at),
                last.by.name(),
                last.back,
                last.not_back
            );
            if let Some(error) = &last.error {
                line.push_str(&format!(" ({error})"));
            }
            line
        }
    }
}

fn print_status(s: &Status, json_out: bool) -> Result<()> {
    if json_out {
        let v = json!({
            "setting": s.setting,
            "installed": s.unit.installed,
            "enabled": s.unit.enabled,
            "runs": s.runs,
            "supported": unit::SUPPORTED,
            "notice": s.unit.notice,
            "last_restore": s.last,
            "saved_at": s.saved_at,
            "log": log_file(),
        });
        println!("{}", serde_json::to_string_pretty(&v)?);
        return Ok(());
    }
    if !unit::SUPPORTED {
        println!(
            "Restore agents at login: {}. The herdr window restores and saves while it is open.",
            capital(unit::UNSUPPORTED)
        );
        return Ok(());
    }
    let yes = |b: bool| if b { "yes" } else { "no" };
    println!(
        "Restore agents at login: {}",
        if s.setting { "on" } else { "off" }
    );
    println!(
        "cswap's login service ({}) installed: {}, enabled: {}, running: {}",
        unit::SYSTEMD_UNIT,
        yes(s.unit.installed),
        yes(s.unit.enabled),
        yes(s.runs)
    );
    match &s.last {
        Some(last) => println!("Last restore after a stop: {}", last_line(last)),
        None => println!("Last restore after a stop: none yet"),
    }
    println!(
        "Last save: {}",
        s.saved_at.map_or_else(|| "never".to_string(), ago)
    );
    let log = log_file();
    let none = if log.exists() {
        ""
    } else {
        " (not written yet)"
    };
    println!("Log: {}{none}", paths::tilde(&log));
    if let Some(notice) = &s.unit.notice {
        println!("{notice}");
    }
    if s.missing() {
        println!(
            "The setting is on but the service is not set up: `cswap herdr service on` sets it up."
        );
    }
    Ok(())
}

/// `cswap herdr service status`. False when the setting is on and the
/// service is not there.
pub fn status_cmd(json_out: bool) -> Result<bool> {
    let s = status()?;
    print_status(&s, json_out)?;
    Ok(!s.missing())
}

/// `cswap herdr service on`.
pub fn on_cmd(json_out: bool) -> Result<()> {
    set(true)?;
    if !json_out {
        println!("The login service is on: it starts at every login, and runs now.");
    }
    print_status(&status()?, json_out)
}

/// `cswap herdr service off`.
pub fn off_cmd(json_out: bool) -> Result<()> {
    set(false)?;
    if !json_out {
        println!("The login service is off and removed. The herdr window still restores and saves while it is open.");
    }
    print_status(&status()?, json_out)
}

// They stand in for herdr with a shell script.
#[cfg(all(test, unix))]
mod tests;
