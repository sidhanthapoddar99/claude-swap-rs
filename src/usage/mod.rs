//! Usage analytics: account-wide quota observations and reset history, and
//! this computer's tokens and their list-price value.

pub mod ledger;
pub mod prices;
pub mod resets;
pub mod sampler;
pub mod samples;
pub mod service;
pub mod spaces;
pub mod tokens;

mod codex_logs;

pub use samples::{latest, samples};

use crate::store::Settings;
use samples::WindowId;

pub fn resets(key: &str) -> anyhow::Result<Vec<resets::Reset>> {
    Ok(resets::detect(&samples(key, None)?))
}

pub fn cycles(key: &str, window: &WindowId) -> anyhow::Result<Vec<resets::Cycle>> {
    let settings = Settings::load()?;
    Ok(resets::cycles(&samples(key, None)?, window, &settings))
}

pub(crate) fn forget_account(key: &str) -> anyhow::Result<()> {
    samples::forget(key)?;
    match std::fs::remove_file(crate::paths::history_file(key)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    codex_logs::forget(key)
}

fn window_name(window: &WindowId) -> String {
    use crate::model::WindowKind::*;
    let period = match window.kind {
        Session | SessionScoped => "5h",
        Weekly | WeeklyScoped => "week",
        Daily => "day",
        Monthly => "month",
        Other => return window.label.clone(),
    };
    if window.quota_group.is_some() || matches!(window.kind, WeeklyScoped | SessionScoped) {
        format!("{} ({period})", window.label)
    } else {
        window.label.clone()
    }
}

pub fn resets_cmd(account: Option<&str>, json: bool) -> anyhow::Result<()> {
    use crate::store::Registry;
    use serde::Serialize;

    #[derive(Serialize)]
    struct AccountResets {
        account: String,
        resets: Vec<resets::Reset>,
        cycles: Vec<resets::Cycle>,
    }

    let registry = Registry::load()?;
    let settings = Settings::load()?;
    let accounts = match account {
        Some(account) => vec![registry.find_any(account)?],
        None => registry.accounts.iter().collect(),
    };
    let mut output = Vec::new();
    for account in accounts {
        let key = account.key();
        let (resets, cycles) = resets::summarize(&samples(&key, None)?, Some(&settings));
        output.push(AccountResets {
            account: key,
            resets,
            cycles,
        });
    }
    if json {
        println!("{}", serde_json::to_string_pretty(&output)?);
        return Ok(());
    }
    for account in output {
        println!("{}", account.account);
        if account.resets.is_empty() {
            println!("  No observed resets.");
        }
        for reset in account.resets {
            let used = reset
                .used_before
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            let timing = match reset.kind {
                Some(resets::ResetKind::Scheduled) => "scheduled",
                Some(resets::ResetKind::Early) => "early",
                None => "unknown timing",
            };
            println!(
                "  {} reset between {} and {} · {timing} · {used} used before · {}s gap",
                window_name(&reset.window),
                reset.after,
                reset.by,
                reset.gap_secs,
            );
        }
        for cycle in account.cycles {
            let peak = cycle
                .peak_used
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            let end = cycle
                .used_at_end
                .map_or_else(|| "unknown".into(), |n| format!("{n:.1}%"));
            println!(
                "  {} cycle {} to {} · {peak} peak · {end} at end · {} samples{}",
                window_name(&cycle.window),
                cycle.start,
                cycle.end,
                cycle.samples,
                if cycle.complete { "" } else { " · incomplete" },
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::WindowKind;

    #[test]
    fn usage_reset_text_distinguishes_each_window_in_a_quota_group() {
        let mut window = WindowId {
            kind: WindowKind::SessionScoped,
            label: "Gemini".into(),
            quota_group: Some("Gemini".into()),
        };
        assert_eq!(window_name(&window), "Gemini (5h)");
        window.kind = WindowKind::WeeklyScoped;
        assert_eq!(window_name(&window), "Gemini (week)");
    }
}
