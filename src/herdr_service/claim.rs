//! Who brings the agents back after a stop of herdr: the login service or
//! the cswap layout in a herdr window. Both see the same agents waiting, and
//! two restores could each find the same empty shell and type a launch into
//! it. So the first one to ask after a start of herdr's core claims that
//! start, under the herdr state lock, and the other gives way for as long as
//! that core runs. A service that runs goes first even before it asks: it
//! waits for herdr to bring kept terminals back before it starts anything,
//! which the window does not.
//!
//! A start of the core is known by the core's process: its pid, its start
//! in the kernel's clock and the boot it ran in (`Core::id`). The clock on
//! the wall jumps at a resume from suspend and when it is set; the process
//! does not. Where the process cannot be read, the start time worked out
//! from the core's uptime stands in.
//!
//! The claim is also the record of the last automatic restore, which
//! `cswap herdr service status` and `cswap doctor` show.

use std::path::PathBuf;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::{fsx, paths};

/// Who restores by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum By {
    /// `cswap herdr service run`, started at login.
    Service,
    /// The cswap layout in a herdr window.
    Window,
}

impl By {
    pub fn word(self) -> &'static str {
        match self {
            By::Service => "service",
            By::Window => "window",
        }
    }

    /// As a person reads it.
    pub fn name(self) -> &'static str {
        match self {
            By::Service => "the login service",
            By::Window => "the herdr window",
        }
    }
}

/// Two reads of when the core started differ by a second or two: it is
/// worked out from the core's uptime and the clock. Used only when the
/// core's process cannot be read.
const SAME_CORE_SECS: i64 = 10;

/// A service that is not running may be between two runs: systemd starts
/// it again 30 s after it ends. Its claim stands for this long after it
/// last did something.
pub(crate) const SERVICE_GONE_SECS: i64 = 90;

/// One start of herdr's core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Core {
    /// When it started, in seconds since 1970, from its uptime.
    pub started: i64,
    /// Its process: `boot:pid:start ticks`. None when it cannot be read.
    pub id: Option<String>,
}

impl Core {
    /// Is it the start that `claim` is about?
    pub(crate) fn is(&self, claim: &Claim) -> bool {
        self.same(claim.core, claim.core_id.as_deref())
    }

    /// Is it the start `started`, with the process `id`?
    pub(crate) fn same(&self, started: i64, id: Option<&str>) -> bool {
        match (self.id.as_deref(), id) {
            (Some(a), Some(b)) => a == b,
            _ => same_core(self.started, started),
        }
    }
}

/// The login service tries the agents that wait this many rounds after one
/// start of the core: at once, then no sooner than this long after the round
/// before. The same times as the layout's (`RETRY_MS` in
/// `mods/cswap-chrome/runs.js`).
const RETRY_SECS: [i64; 2] = [2 * 60, 10 * 60];
pub(crate) const ROUNDS: u32 = RETRY_SECS.len() as u32 + 1;

/// The automatic restore after one start of herdr's core.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Claim {
    /// When that core started, in seconds since 1970.
    pub core: i64,
    /// Its process, as `Core::id`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub core_id: Option<String>,
    pub by: By,
    /// When it was claimed.
    pub at: i64,
    /// Rounds of tries the service started, and when the last one did.
    #[serde(default)]
    pub rounds: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_at: Option<i64>,
    /// When the last restore under this claim ended, and what it came to:
    /// agents that are back (or were there already), and agents that are not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_try: Option<i64>,
    #[serde(default)]
    pub back: usize,
    #[serde(default)]
    pub not_back: usize,
    /// Why the last restore failed as a whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

fn file() -> PathBuf {
    paths::root().join("herdr-restore.json")
}

/// The claim on disk. A file that does not parse is an error: then nobody
/// can tell who restores, and neither side may.
pub(crate) fn read() -> Result<Option<Claim>> {
    fsx::read_json(&file())
}

fn write(claim: &Claim) -> Result<()> {
    fsx::write_json(&file(), claim)
}

fn same_core(a: i64, b: i64) -> bool {
    (a - b).abs() <= SAME_CORE_SECS
}

/// When the claim's holder last did something under it.
fn last_seen(c: &Claim) -> i64 {
    [Some(c.at), c.round_at, c.last_try]
        .into_iter()
        .flatten()
        .max()
        .unwrap_or(c.at)
}

/// Who restores after `core`, when `by` asks: the claim it may go on with,
/// or who has it. `service_runs`: a login service is running now.
pub(crate) fn decide(
    old: Option<&Claim>,
    by: By,
    core: &Core,
    service_runs: bool,
    now: i64,
) -> std::result::Result<Claim, By> {
    if let Some(old) = old.filter(|o| core.is(o)) {
        if old.by == by {
            return Ok(old.clone());
        }
        // A service that claimed and then went away for good (removed, or
        // it crashed and stayed down) leaves the rest to the window, once
        // a restart of it would have been seen. Whatever it started runs by
        // now, and a restore never starts a running conversation twice. A
        // service that tried every round leaves the rest to Restore.
        let gone = old.by == By::Service
            && !service_runs
            && old.rounds < ROUNDS
            && now - last_seen(old) > SERVICE_GONE_SECS;
        if !gone {
            return Err(old.by);
        }
    } else if by == By::Window && service_runs {
        return Err(By::Service);
    }
    Ok(Claim {
        core: core.started,
        core_id: core.id.clone(),
        by,
        at: now,
        rounds: 0,
        round_at: None,
        last_try: None,
        back: 0,
        not_back: 0,
        error: None,
    })
}

/// Claim the restore after `core` for `by`, or learn who has it. The caller
/// holds the herdr state lock.
pub(crate) fn take(by: By, core: &Core, now: i64) -> Result<std::result::Result<Claim, By>> {
    let old = read()?;
    let decided = decide(old.as_ref(), by, core, super::runs(), now);
    if let Ok(claim) = &decided {
        if old.as_ref() != Some(claim) {
            write(claim)?;
        }
    }
    Ok(decided)
}

/// Who restores after `core`, as far as is known now: the one that
/// claimed it, or a running service, which will.
pub(crate) fn owner(core: &Core, now: i64) -> Result<Option<By>> {
    let old = read()?;
    Ok(
        match decide(old.as_ref(), By::Window, core, super::runs(), now) {
            Err(by) => Some(by),
            // The window's own claim; else nobody has it yet.
            Ok(c) if old.as_ref() == Some(&c) => Some(By::Window),
            Ok(_) => None,
        },
    )
}

/// The claim on disk, when it is still `claim`'s: the same start of the
/// core and the same holder. Another one, written meanwhile, is left alone.
fn still(claim: &Claim) -> Result<Option<Claim>> {
    Ok(read()?.filter(|c| c.by == claim.by && c.core == claim.core && c.core_id == claim.core_id))
}

/// Write down what a restore under `claim` came to. False when the claim
/// is no longer there to write on. The caller holds the herdr state lock.
pub(crate) fn note_try(
    claim: &Claim,
    counts: Option<(usize, usize)>,
    error: Option<String>,
    now: i64,
) -> Result<bool> {
    let Some(mut claim) = still(claim)? else {
        return Ok(false);
    };
    claim.last_try = Some(now);
    // None: a try for plain terminals alone, which counts no agent.
    if let Some((back, not_back)) = counts {
        claim.back = back;
        claim.not_back = not_back;
    }
    claim.error = error;
    write(&claim)?;
    Ok(true)
}

/// What a round as a whole came to, over its tries. The caller holds the
/// herdr state lock.
pub(crate) fn note_counts(claim: &Claim, back: usize, not_back: usize) -> Result<()> {
    if let Some(mut claim) = still(claim)? {
        claim.back = back;
        claim.not_back = not_back;
        write(&claim)?;
    }
    Ok(())
}

/// A new round of the service's tries starts now. None when the claim is
/// no longer there. The caller holds the herdr state lock.
pub(crate) fn note_round(claim: &Claim, now: i64) -> Result<Option<Claim>> {
    let Some(mut claim) = still(claim)? else {
        return Ok(None);
    };
    claim.rounds += 1;
    claim.round_at = Some(now);
    write(&claim)?;
    Ok(Some(claim))
}

/// Is a round of tries due for `claim` at `now`?
pub(crate) fn round_due(claim: &Claim, now: i64) -> bool {
    match (claim.rounds, claim.round_at) {
        (0, _) | (_, None) => true,
        (n, Some(at)) => RETRY_SECS
            .get(n as usize - 1)
            .is_some_and(|wait| now - at >= *wait),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CORE: i64 = 1_000_000;

    /// A start of the core known by its time only.
    fn at(started: i64) -> Core {
        Core { started, id: None }
    }

    fn claimed(by: By) -> Claim {
        decide(None, by, &at(CORE), false, CORE + 5).unwrap()
    }

    #[test]
    fn whoever_claims_a_start_first_restores_and_the_other_gives_way() {
        let service = claimed(By::Service);
        assert_eq!(
            decide(Some(&service), By::Window, &at(CORE + 3), true, CORE + 60),
            Err(By::Service)
        );
        assert_eq!(
            decide(Some(&service), By::Service, &at(CORE - 2), true, CORE + 60),
            Ok(service)
        );
        let window = claimed(By::Window);
        assert_eq!(
            decide(Some(&window), By::Service, &at(CORE), true, CORE + 60),
            Err(By::Window),
            "a running service still gives way to a window that claimed first"
        );
        assert_eq!(
            decide(Some(&window), By::Window, &at(CORE), true, CORE + 60),
            Ok(window)
        );
    }

    #[test]
    fn a_running_service_goes_first_before_it_has_claimed() {
        assert_eq!(
            decide(None, By::Window, &at(CORE), true, CORE + 1),
            Err(By::Service)
        );
        assert_eq!(
            decide(None, By::Window, &at(CORE), false, CORE + 1)
                .unwrap()
                .by,
            By::Window
        );
    }

    #[test]
    fn a_claim_ends_with_its_core_or_with_a_service_that_is_gone() {
        let window = claimed(By::Window);
        let later = CORE + 3_600;
        let next = decide(Some(&window), By::Service, &at(later), true, later + 1).unwrap();
        assert_eq!((next.by, next.core, next.rounds), (By::Service, later, 0));
        let service = claimed(By::Service);
        assert_eq!(
            decide(Some(&service), By::Window, &at(CORE), false, CORE + 600)
                .unwrap()
                .by,
            By::Window
        );
    }

    /// systemd starts a service that ended again 30 s later: its claim
    /// stands meanwhile. One that tried every round keeps it for good.
    #[test]
    fn a_service_between_two_runs_or_done_keeps_its_claim() {
        let mut service = claimed(By::Service);
        service.rounds = 1;
        service.round_at = Some(CORE + 200);
        let core = at(CORE);
        for now in [CORE + 230, CORE + 200 + SERVICE_GONE_SECS] {
            assert_eq!(
                decide(Some(&service), By::Window, &core, false, now),
                Err(By::Service),
                "{now}"
            );
        }
        let later = CORE + 201 + SERVICE_GONE_SECS;
        assert!(decide(Some(&service), By::Window, &core, false, later).is_ok());
        service.rounds = ROUNDS;
        assert_eq!(
            decide(Some(&service), By::Window, &core, false, later + 10_000),
            Err(By::Service)
        );
    }

    /// The core's process says which start it is, whatever the clock does.
    #[test]
    fn a_start_of_the_core_is_known_by_its_process_and_by_time_without_one() {
        let core = |started, id: &str| Core {
            started,
            id: Some(id.into()),
        };
        let window = decide(None, By::Window, &core(CORE, "b:42:900"), false, CORE).unwrap();
        // A resume from suspend, or the clock set, moves the start by an hour.
        assert_eq!(
            decide(
                Some(&window),
                By::Service,
                &core(CORE + 3_600, "b:42:900"),
                true,
                CORE + 3_700
            ),
            Err(By::Window)
        );
        // herdr stopped and started again within seconds: a new start.
        let next = decide(
            Some(&window),
            By::Service,
            &core(CORE + 4, "b:57:1300"),
            true,
            CORE + 5,
        )
        .unwrap();
        assert_eq!(
            (next.by, next.core_id.as_deref()),
            (By::Service, Some("b:57:1300"))
        );
        // Without the process, the time decides.
        assert!(at(CORE + 9).is(&window));
        assert!(!at(CORE + 11).is(&window));
    }

    #[test]
    fn the_service_tries_three_rounds_two_and_ten_minutes_apart() {
        let mut c = claimed(By::Service);
        assert!(round_due(&c, CORE));
        c.rounds = 1;
        c.round_at = Some(CORE);
        assert!(!round_due(&c, CORE + 119));
        assert!(round_due(&c, CORE + 120));
        c.rounds = 2;
        assert!(!round_due(&c, CORE + 599));
        assert!(round_due(&c, CORE + 600));
        c.rounds = 3;
        assert!(!round_due(&c, CORE + 100_000));
    }

    #[test]
    fn the_claim_on_disk_is_shared_by_both_sides() {
        let _s = crate::testutil::Sandbox::new();
        assert_eq!(read().unwrap(), None);
        let first = take(By::Window, &at(CORE), CORE + 1).unwrap().unwrap();
        assert_eq!(
            take(By::Service, &at(CORE + 2), CORE + 3).unwrap(),
            Err(By::Window)
        );
        assert_eq!(owner(&at(CORE), CORE + 4).unwrap(), Some(By::Window));
        assert!(note_try(&first, Some((4, 1)), None, CORE + 9).unwrap());
        let on_disk = read().unwrap().unwrap();
        assert_eq!(
            (on_disk.back, on_disk.not_back, on_disk.last_try),
            (4, 1, Some(CORE + 9))
        );
        // A later start of the core is free again.
        assert_eq!(owner(&at(CORE + 3_600), CORE + 3_600).unwrap(), None);
        let next = take(By::Service, &at(CORE + 3_600), CORE + 3_601)
            .unwrap()
            .unwrap();
        assert_eq!(note_round(&next, CORE + 3_602).unwrap().unwrap().rounds, 1);
        // A claim of another start, written meanwhile, is not written over.
        assert_eq!(note_round(&first, CORE + 3_603).unwrap(), None);
        assert!(!note_try(&first, Some((1, 0)), None, CORE + 3_603).unwrap());
        assert_eq!(read().unwrap().unwrap().core, CORE + 3_600);
        std::fs::write(file(), "{").unwrap();
        assert!(
            take(By::Window, &at(CORE), CORE).is_err(),
            "a claim nobody can read stops both sides"
        );
    }
}
