//! Where the time of one command goes. Each step is marked as it ends, by
//! its time since the command began. A switch or a restart reports them in
//! `--json` as `timings`, and `CSWAP_TIMINGS=1` prints each to stderr as it
//! happens.

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

static START: OnceLock<Instant> = OnceLock::new();
static MARKS: Mutex<Vec<(&'static str, u64)>> = Mutex::new(Vec::new());

/// The command begins now: the steps count from here.
pub fn begin() {
    START.get_or_init(Instant::now);
}

/// The step `step` ended now.
pub fn mark(step: &'static str) {
    let at = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    if let Ok(mut marks) = MARKS.lock() {
        marks.push((step, at));
    }
    if std::env::var_os("CSWAP_TIMINGS").is_some_and(|v| v == "1") {
        eprintln!("cswap: {at:>6} ms  {step}");
    }
}

/// The steps so far: each with when it ended and how long it took since the
/// step before.
pub fn json() -> serde_json::Value {
    let marks = MARKS.lock().map(|m| m.clone()).unwrap_or_default();
    let mut last = 0;
    marks
        .into_iter()
        .map(|(step, at)| {
            let took = at.saturating_sub(last);
            last = at;
            serde_json::json!({ "step": step, "at_ms": at, "ms": took })
        })
        .collect()
}
