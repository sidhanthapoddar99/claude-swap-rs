use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, TimeDelta, Utc};
use serde_json::Value;

use super::{Download, Price, Rates, Tier, CATALOG_FORMAT};
use crate::fsx;

const URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
const UPDATE_INTERVAL: TimeDelta = TimeDelta::days(7);
const FIELDS: [&str; 6] = [
    "input_cost_per_token",
    "output_cost_per_token",
    "cache_read_input_token_cost",
    "cache_creation_input_token_cost",
    "cache_creation_input_token_cost_above_1hr",
    "output_cost_per_reasoning_token",
];

fn rates(row: &Value, context: &str, speed: &str, openai: bool) -> Rates {
    let get = |name| {
        row[format!("{name}{context}{speed}")]
            .as_f64()
            .filter(|v| *v >= 0.0 && v.is_finite())
            .map(|v| v * 1_000_000.0)
    };
    Rates {
        input: get(FIELDS[0]),
        output: get(FIELDS[1]),
        cache_read: get(FIELDS[2]),
        write_short: get(FIELDS[3]),
        write_long: get(if openai {
            "cache_creation_input_token_cost_above_12hr"
        } else {
            FIELDS[4]
        }),
        reasoning: get(FIELDS[5]),
    }
}

fn direct_key(key: &str, row: &Value) -> Option<(&'static str, bool)> {
    match row["litellm_provider"].as_str()? {
        "anthropic" if !key.contains('/') => Some(("", false)),
        "openai" if !key.contains('/') => Some(("", true)),
        "gemini" if key.starts_with("gemini/") => Some(("gemini/", false)),
        "xai" if key.starts_with("xai/") => Some(("xai/", false)),
        _ => None,
    }
}

fn trim_catalog(json: Value) -> Result<BTreeMap<String, Price>> {
    let mut models = BTreeMap::new();
    for (key, row) in json
        .as_object()
        .context("LiteLLM catalog is not an object")?
    {
        let Some((prefix, openai)) = direct_key(key, row) else {
            continue;
        };
        let name = key.strip_prefix(prefix).unwrap_or(key);
        let base = Tier {
            rates: rates(row, "", "", openai),
            fast: rates(row, "", "_priority", openai),
            ultrafast: rates(row, "", "_ultrafast", openai),
            fast_multiplier: None,
        };
        if base.rates.input.is_none() || base.rates.output.is_none() {
            continue;
        }
        let mut long = BTreeMap::new();
        let thresholds = row
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(field, _)| {
                field
                    .strip_prefix("input_cost_per_token_above_")?
                    .strip_suffix("k_tokens")?
                    .parse::<u64>()
                    .ok()
            })
            .collect::<BTreeSet<_>>();
        for k in thresholds {
            let suffix = format!("_above_{k}k_tokens");
            let Some(mut after) = k.checked_mul(1000) else {
                continue;
            };
            // xAI's direct API lists the 200K tier as inclusive.
            if prefix == "xai/" && after == 200_000 {
                after -= 1;
            }
            let standard = rates(row, &suffix, "", openai);
            let fast = rates(row, &suffix, "_priority", openai);
            long.insert(
                after,
                Tier {
                    rates: standard,
                    fast,
                    ultrafast: rates(row, &suffix, "_ultrafast", openai),
                    fast_multiplier: None,
                },
            );
        }
        models.insert(name.to_owned(), Price { base, long });
    }
    if models.is_empty() {
        bail!("LiteLLM catalog has no usable direct model prices");
    }
    Ok(models)
}

fn due(dir: &Path, now: DateTime<Utc>) -> bool {
    let last = fsx::read_json::<DateTime<Utc>>(&dir.join("price-attempt.json"));
    !matches!(last, Ok(Some(last)) if now.signed_duration_since(last) < UPDATE_INTERVAL)
}

/// A separate, silent process can finish even after the report exits.
pub fn maybe_update(dir: &Path) {
    if crate::http::offline()
        || std::env::var_os("CSWAP_NO_UPDATE_CHECK").is_some()
        || !due(dir, Utc::now())
    {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(child) = background_command(&exe, dir).spawn() {
            reap(child);
        }
    }
}

fn background_command(exe: &Path, dir: &Path) -> Command {
    let mut command = Command::new(exe);
    command
        .args(["usage", "prices", "update", "--background", "--directory"])
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn reap(mut child: Child) -> JoinHandle<std::io::Result<ExitStatus>> {
    thread::spawn(move || child.wait())
}

pub fn update(dir: &Path, background: bool) -> Result<Option<usize>> {
    if crate::http::offline() {
        bail!("cswap is offline (CSWAP_OFFLINE is set)");
    }
    fsx::with_lock(&dir.join("price-lock"), || {
        let now = Utc::now();
        if background && !due(dir, now) {
            return Ok(None);
        }
        fsx::write_json(&dir.join("price-attempt.json"), &now)?;
        let response = ureq::AgentBuilder::new()
            .timeout(Duration::from_secs(15))
            .build()
            .get(URL)
            .call()
            .context("could not download LiteLLM prices")?;
        const MAX: u64 = 32 * 1024 * 1024;
        let mut bytes = Vec::new();
        response
            .into_reader()
            .take(MAX + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX {
            bail!("LiteLLM catalog exceeded 32 MiB");
        }
        let models = trim_catalog(serde_json::from_slice(&bytes)?)?;
        let count = models.len();
        fsx::write_json(
            &dir.join("prices.json"),
            &Download {
                format: CATALOG_FORMAT,
                fetched_at: now,
                models,
            },
        )?;
        Ok(Some(count))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_price_catalog_keeps_direct_rates_and_tiers() {
        let json = serde_json::json!({
            "gpt-example": {
                "litellm_provider": "openai",
                "input_cost_per_token": 0.000002,
                "output_cost_per_token": 0.00001,
                "input_cost_per_token_above_272k_tokens": 0.000004,
                "output_cost_per_token_above_272k_tokens": 0.000015,
                "cache_creation_input_token_cost_above_12hr_above_272k_tokens": 0.000010,
                "input_cost_per_token_above_272k_tokens_priority": 0.000008
            },
            "thirdparty/gpt-example": {
                "litellm_provider": "thirdparty",
                "input_cost_per_token": 0,
                "output_cost_per_token": 0
            }
        });
        let models = trim_catalog(json).unwrap();
        assert_eq!(models.len(), 1);
        let model = &models["gpt-example"];
        assert_eq!(model.base.rates.input, Some(2.0));
        assert_eq!(model.long[&272_000].rates.write_long, Some(10.0));
        assert_eq!(model.long[&272_000].fast.input, Some(8.0));
    }

    #[test]
    fn usage_price_catalog_does_not_cross_context_or_speed_tiers() {
        let data = serde_json::json!({
            "claude-haiku-5-5": {
                "litellm_provider":"anthropic",
                "input_cost_per_token":0.0000001, "output_cost_per_token":0.0000005,
                "input_cost_per_token_above_100k_tokens":0.0000005,
                "output_cost_per_token_above_100k_tokens":0.0000025,
                "cache_creation_input_token_cost_above_1hr":0.0000002
            },
            "xai/grok-build-0.1": {
                "litellm_provider":"xai", "input_cost_per_token":0.000001,
                "output_cost_per_token":0.000002, "cache_read_input_token_cost":0.0000002,
                "input_cost_per_token_above_200k_tokens":0.000002,
                "output_cost_per_token_above_200k_tokens":0.000004
            },
            "gpt-6.2-sol": {
                "litellm_provider":"openai","input_cost_per_token":0.000002,
                "output_cost_per_token":0.00001,
                "input_cost_per_token_ultrafast":0.000012,
                "output_cost_per_token_ultrafast":0.00006
            }
        });
        let mut download = trim_catalog(data).unwrap();
        let bundled = super::super::bundled::models();
        let haiku = download
            .remove("claude-haiku-5-5")
            .unwrap()
            .overlay(&bundled["claude-haiku-5-5"]);
        assert_eq!(haiku.long[&100_000].rates.write_long, Some(1.0));
        let grok = download
            .remove("grok-build-0.1")
            .unwrap()
            .overlay(&bundled["grok-build-0.1"]);
        assert_eq!(grok.long[&199_999].rates.cache_read, None);
        let sol = download
            .remove("gpt-6.2-sol")
            .unwrap()
            .overlay(&bundled["gpt-6.2-sol"]);
        assert_eq!(sol.base.ultrafast.input, Some(12.0));
        assert_eq!(sol.base.ultrafast.cache_read, None);
    }

    #[cfg(unix)]
    #[test]
    fn usage_background_prices_keep_the_requested_directory_and_reap_the_child() {
        let dir = tempfile::tempdir().unwrap();
        let command = background_command(Path::new("cswap"), dir.path());
        assert_eq!(command.get_args().nth(4).unwrap(), "--directory");
        assert_eq!(command.get_args().last().unwrap(), dir.path().as_os_str());
        let child = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
        assert_eq!(reap(child).join().unwrap().unwrap().code(), Some(7));
    }

    #[test]
    fn usage_price_attempt_is_due_after_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        assert!(due(dir.path(), now));
        fsx::write_json(&dir.path().join("price-attempt.json"), &now).unwrap();
        assert!(!due(dir.path(), now + TimeDelta::days(6)));
        assert!(due(dir.path(), now + TimeDelta::days(7)));
    }
}
