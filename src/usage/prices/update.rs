use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use chrono::{DateTime, Utc};
use serde_json::Value;

use super::{log, models_dev, names, rounded, search};
use super::{Book, Download, Price, Rates, Source, State, Tier, CATALOG_FORMAT};
use crate::fsx;

const URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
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
            .and_then(|v| rounded(v * 1_000_000.0))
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

fn litellm_due(dir: &Path, now: DateTime<Utc>) -> bool {
    let last = fsx::read_json::<DateTime<Utc>>(&dir.join("price-attempt.json"));
    !matches!(last, Ok(Some(last)) if !search::passed(last, search::REFRESH, now))
}

fn models_dev_due(dir: &Path, missing: &[String], now: DateTime<Utc>) -> bool {
    let fetched = models_dev::Catalog::load(dir).fetched_at;
    State::load(dir).due(fetched, missing, now)
}

/// Does cswap download prices on its own?
pub fn automatic() -> bool {
    !crate::http::offline() && std::env::var_os("CSWAP_NO_UPDATE_CHECK").is_none()
}

/// Download prices when the week is over, or when one of `unpriced` has no
/// price and its search is due. A separate, silent process does it, so it
/// can finish even after the report exits.
pub fn maybe_update<'a>(dir: &Path, unpriced: impl IntoIterator<Item = &'a String>) {
    if !automatic() {
        return;
    }
    let now = Utc::now();
    let missing = Book::load(dir).missing(unpriced);
    if !litellm_due(dir, now) && !models_dev_due(dir, &missing, now) {
        return;
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Ok(child) = background_command(&exe, dir, &missing).spawn() {
            reap(child);
        }
    }
}

/// The names go to cswap's own process, never out of this computer.
fn background_command(exe: &Path, dir: &Path, missing: &[String]) -> Command {
    let mut command = Command::new(exe);
    command
        .args(["usage", "prices", "update", "--background"])
        .args(missing.iter().map(|model| format!("--unpriced={model}")))
        .arg("--directory")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

fn reap(mut child: Child) -> JoinHandle<std::io::Result<ExitStatus>> {
    thread::spawn(move || child.wait())
}

/// How many models each source now prices; `None` for one not read.
#[derive(Default)]
pub struct Updated {
    pub litellm: Option<Result<usize>>,
    pub models_dev: Option<Result<usize>>,
}

impl Updated {
    /// Each source that was read, by name.
    pub fn sources(self) -> impl Iterator<Item = (&'static str, Result<usize>)> {
        [("LiteLLM", self.litellm), ("models.dev", self.models_dev)]
            .into_iter()
            .filter_map(|(name, result)| Some((name, result?)))
    }
}

/// Download the prices now; in the background, only those that are due, and
/// nothing while another cswap is at it.
pub fn update(dir: &Path, background: bool, unpriced: &[String]) -> Result<Updated> {
    if crate::http::offline() {
        bail!("cswap is offline (CSWAP_OFFLINE is set)");
    }
    update_with(dir, background, unpriced, &download)
}

fn update_with(
    dir: &Path,
    background: bool,
    unpriced: &[String],
    get: &dyn Fn(&str) -> Result<Value>,
) -> Result<Updated> {
    let lock = dir.join("price-lock");
    if background {
        let updated = fsx::try_with_lock(&lock, || update_due(dir, unpriced, get))?;
        return Ok(updated.unwrap_or_default());
    }
    fsx::with_lock(&lock, || {
        let now = Utc::now();
        // LiteLLM first: a model it prices is not looked for on models.dev.
        let litellm = update_litellm(dir, now, get);
        let missing = Book::load(dir).missing(unpriced);
        Ok(Updated {
            litellm: Some(litellm),
            models_dev: Some(update_models_dev(dir, &missing, now, get)),
        })
    })
}

fn update_due(
    dir: &Path,
    unpriced: &[String],
    get: &dyn Fn(&str) -> Result<Value>,
) -> Result<Updated> {
    let now = Utc::now();
    let litellm = litellm_due(dir, now).then(|| update_litellm(dir, now, get));
    let missing = Book::load(dir).missing(unpriced);
    let models_dev =
        models_dev_due(dir, &missing, now).then(|| update_models_dev(dir, &missing, now, get));
    Ok(Updated {
        litellm,
        models_dev,
    })
}

fn download(url: &str) -> Result<Value> {
    const MAX: u64 = 32 * 1024 * 1024;
    let response = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(30))
        .try_proxy_from_env(true)
        .user_agent(crate::http::USER_AGENT)
        .build()
        .get(url)
        .call()
        .map_err(public_error)?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX {
        bail!("the file is larger than 32 MiB");
    }
    Ok(serde_json::from_slice(&bytes)?)
}

/// Why a public file could not be read. There is no login to be wrong, and
/// the answer's text can be any page a proxy puts there, so only its number
/// is kept.
fn public_error(error: ureq::Error) -> anyhow::Error {
    match error {
        ureq::Error::Status(code, _) => anyhow::anyhow!("the server answered HTTP {code}"),
        error => crate::http::explain(error).into(),
    }
}

fn update_litellm(
    dir: &Path,
    now: DateTime<Utc>,
    get: impl FnOnce(&str) -> Result<Value>,
) -> Result<usize> {
    fsx::write_json(&dir.join("price-attempt.json"), &now)?;
    let models = get(URL)
        .and_then(trim_catalog)
        .context("could not read LiteLLM prices")?;
    let old = Download::read(dir).map_or_else(BTreeMap::new, |d| d.models);
    let changes = log::changes(
        Source::LiteLlm,
        now,
        names::provider,
        |id| old.get(id),
        models.iter(),
    );
    log::append(dir, &changes)?;
    let count = models.len();
    fsx::write_json(
        &super::path(dir),
        &Download {
            format: CATALOG_FORMAT,
            fetched_at: now,
            models,
        },
    )?;
    Ok(count)
}

/// Read models.dev and note which of `missing` it still does not have.
fn update_models_dev(
    dir: &Path,
    missing: &[String],
    now: DateTime<Utc>,
    get: impl FnOnce(&str) -> Result<Value>,
) -> Result<usize> {
    let mut state = State::load(dir);
    let models = match get(models_dev::URL).and_then(|json| models_dev::parse(&json)) {
        Ok(models) => models,
        Err(error) => {
            state.failed(format!("{error:#}"), now);
            state.save(dir)?;
            return Err(error.context("could not read models.dev prices"));
        }
    };
    let old = models_dev::Catalog::load(dir);
    let catalog = old.updated(models, now);
    // The log first: a line written twice is better than one lost.
    log::append(dir, &catalog.changes(&old, now))?;
    catalog.save(dir)?;
    let book = Book::load(dir);
    state.read(missing, |model| book.find(model).is_some(), now);
    state.save(dir)?;
    Ok(catalog.count())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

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
        let missing = ["-odd name".to_owned()];
        let command = background_command(Path::new("cswap"), dir.path(), &missing);
        let args: Vec<_> = command.get_args().collect();
        assert_eq!(args[4], "--unpriced=-odd name");
        assert_eq!(args[5], "--directory");
        assert_eq!(command.get_args().last().unwrap(), dir.path().as_os_str());
        let child = Command::new("sh").args(["-c", "exit 7"]).spawn().unwrap();
        assert_eq!(reap(child).join().unwrap().unwrap().code(), Some(7));
    }

    #[test]
    fn usage_price_attempt_is_due_after_seven_days() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now();
        assert!(litellm_due(dir.path(), now));
        fsx::write_json(&dir.path().join("price-attempt.json"), &now).unwrap();
        assert!(!litellm_due(dir.path(), now + TimeDelta::days(6)));
        assert!(litellm_due(dir.path(), now + TimeDelta::days(7)));
        // The clock went back: the last try is in the future.
        assert!(litellm_due(dir.path(), now - TimeDelta::seconds(1)));
    }

    /// A moment on 14 December 2026, `days` later.
    fn day(days: i64) -> DateTime<Utc> {
        "2026-12-14T12:00:00Z".parse::<DateTime<Utc>>().unwrap() + TimeDelta::days(days)
    }

    fn read(dir: &Path, json: &Value, missing: &[&str], now: DateTime<Utc>) -> Result<usize> {
        let missing: Vec<_> = missing.iter().map(|m| m.to_string()).collect();
        update_models_dev(dir, &missing, now, |url| {
            assert_eq!(url, "https://models.dev/api.json");
            Ok(json.clone())
        })
    }

    fn log_lines(dir: &Path) -> Vec<Value> {
        std::fs::read_to_string(log::path(dir))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    #[test]
    fn the_log_gets_a_line_only_when_a_price_changes() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut json = models_dev::tests::fixture();
        assert_eq!(read(dir, &json, &[], day(0)).unwrap(), 9);
        let lines = log_lines(dir);
        assert_eq!(lines.len(), 9);
        assert!(lines
            .iter()
            .all(|l| l["change"] == "added" && l["old"].is_null() && l["source"] == "models.dev"));
        // The same prices, and only a new date on one of them.
        json["xai"]["models"]["grok-4.3"]["last_updated"] = "2026-12-20".into();
        read(dir, &json, &[], day(7)).unwrap();
        assert_eq!(log_lines(dir).len(), 9);
        json["openai"]["models"]["gpt-6.3-astra"]["cost"]["input"] = 7.into();
        read(dir, &json, &[], day(14)).unwrap();
        let lines = log_lines(dir);
        assert_eq!(lines.len(), 10);
        let change = &lines[9];
        assert_eq!(change["time"], "2026-12-28T12:00:00Z");
        assert_eq!(change["provider"], "openai");
        assert_eq!(change["model"], "gpt-6.3-astra");
        assert_eq!(change["change"], "changed");
        assert_eq!(change["old"]["base"]["rates"]["input"], 8.0);
        assert_eq!(change["new"]["base"]["rates"]["input"], 7.0);
    }

    #[test]
    fn a_model_that_leaves_models_dev_keeps_its_price() {
        let dir = tempfile::tempdir().unwrap();
        let mut json = models_dev::tests::fixture();
        read(dir.path(), &json, &[], day(0)).unwrap();
        let models = json["openai"]["models"].as_object_mut().unwrap();
        models.remove("gpt-6.3-astra");
        read(dir.path(), &json, &[], day(7)).unwrap();
        assert!(Book::load(dir.path()).find("gpt-6.3-astra").is_some());
        assert_eq!(log_lines(dir.path()).len(), 9);
    }

    #[test]
    fn a_failed_download_keeps_the_prices_and_is_not_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let json = models_dev::tests::fixture();
        read(dir, &json, &["mystery-1"], day(0)).unwrap();
        let missed = State::load(dir).unknown;
        assert_eq!(missed["mystery-1"].misses, 1);

        let missing = ["mystery-1".to_owned()];
        let fails = |error: &'static str| {
            update_models_dev(dir, &missing, day(1), |_| bail!(error)).unwrap_err()
        };
        assert!(format!("{:#}", fails("no network")).contains("no network"));
        // An answer that is not the catalog is a failure too.
        let odd = serde_json::json!({"anthropic": {"models": {}}});
        assert!(read(dir, &odd, &["mystery-1"], day(1)).is_err());
        let state = State::load(dir);
        assert_eq!(state.unknown, missed);
        assert_eq!(state.failure.unwrap().times, 2);
        assert!(Book::load(dir).find("gpt-6.3-astra").is_some());
        assert!(!models_dev_due(dir, &missing, day(1)));
        assert_eq!(
            State::load(dir).retry(day(1)),
            Some(search::Next::At(day(1) + TimeDelta::minutes(30)))
        );

        // The next one that works clears it and counts the miss.
        read(dir, &json, &["mystery-1"], day(2)).unwrap();
        let state = State::load(dir);
        assert_eq!(state.failure, None);
        assert_eq!(state.unknown["mystery-1"].misses, 2);
    }

    #[test]
    fn a_model_that_appears_later_is_priced_by_the_weekly_download() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let missing = ["grok-9-high".to_owned()];
        let mut json = models_dev::tests::fixture();
        for days in 0..7 {
            read(dir, &json, &["grok-9-high"], day(days)).unwrap();
        }
        // Seven days after the first miss nothing searches for it, and the
        // weekly download is the only one left.
        assert_eq!(
            State::load(dir).search(&missing[0], day(7)),
            search::Next::Stopped
        );
        assert!(!models_dev_due(dir, &missing, day(12)));
        assert!(models_dev_due(dir, &missing, day(13)));
        json["xai"]["models"]["grok-9"] = json["xai"]["models"]["grok-4.7"].clone();
        read(dir, &json, &["grok-9-high"], day(13)).unwrap();
        assert_eq!(Book::load(dir).find("grok-9-high").unwrap().id, "grok-9");
        assert!(State::load(dir).unknown.is_empty());
    }

    #[test]
    fn litellm_changes_are_logged_too() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let get = |input: f64| {
            move |_: &str| {
                Ok(serde_json::json!({"claude-opus-5-5": {
                    "litellm_provider": "anthropic",
                    "input_cost_per_token": input / 1e6, "output_cost_per_token": 0.00002,
                    "cache_read_input_token_cost": 0.0000002
                }}))
            }
        };
        update_litellm(dir, day(0), get(4.0)).unwrap();
        update_litellm(dir, day(7), get(4.0)).unwrap();
        // 0.0000002 * 1e6 is 0.19999999999999998, which is no other price.
        let read = &log_lines(dir)[0]["new"]["base"]["rates"]["cache_read"];
        assert_eq!(read, 0.2);
        // Nor is it one in a file an older cswap saved.
        let mut saved = fsx::read_value(&super::super::path(dir)).unwrap();
        saved["models"]["claude-opus-5-5"]["base"]["rates"]["output"] = 19.999999999999996.into();
        fsx::write_json(&super::super::path(dir), &saved).unwrap();
        update_litellm(dir, day(8), get(4.0)).unwrap();
        assert_eq!(log_lines(dir).len(), 1);
        update_litellm(dir, day(14), get(3.0)).unwrap();
        let lines = log_lines(dir);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[1]["source"], "litellm");
        assert_eq!(lines[1]["provider"], "anthropic");
        assert_eq!(lines[1]["new"]["base"]["rates"]["input"], 3.0);
    }

    /// Both lists, and which of them was asked for.
    fn lists(asked: &std::cell::RefCell<Vec<String>>) -> impl Fn(&str) -> Result<Value> + '_ {
        |url| {
            asked.borrow_mut().push(url.to_owned());
            Ok(if url == URL {
                serde_json::json!({"claude-opus-5-5": {
                    "litellm_provider": "anthropic",
                    "input_cost_per_token": 0.000004, "output_cost_per_token": 0.00002
                }})
            } else {
                models_dev::tests::fixture()
            })
        }
    }

    #[test]
    fn a_background_update_leaves_when_another_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let asked = std::cell::RefCell::default();
        let get = lists(&asked);
        fsx::with_lock(&dir.join("price-lock"), || {
            let updated = update_with(dir, true, &["mystery-1".into()], &get)?;
            assert!(updated.litellm.is_none() && updated.models_dev.is_none());
            Ok(())
        })
        .unwrap();
        assert!(asked.borrow().is_empty());
        assert!(litellm_due(dir, Utc::now()), "nothing was tried");
    }

    #[test]
    fn one_download_looks_for_every_model_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let asked = std::cell::RefCell::default();
        let get = lists(&asked);
        let names = ["mystery-1".to_owned(), "mystery-2".to_owned()];
        let updated = update_with(dir, true, &names, &get).unwrap();
        let counts: Vec<_> = updated.sources().map(|(s, n)| (s, n.unwrap())).collect();
        assert_eq!(counts, [("LiteLLM", 1), ("models.dev", 9)]);
        assert_eq!(*asked.borrow(), [URL, models_dev::URL]);
        // Neither is due again, for one of the models or for both.
        for names in [&names[..], &names[1..]] {
            let again = update_with(dir, true, names, &get).unwrap();
            assert!(again.litellm.is_none() && again.models_dev.is_none());
        }
        // A model seen first now is looked for, on models.dev alone.
        update_with(dir, true, &["mystery-3".into()], &get).unwrap();
        assert_eq!(asked.borrow()[2..], [models_dev::URL]);
        // Asked for by hand, both are read whatever is due.
        update_with(dir, false, &[], &get).unwrap();
        assert_eq!(asked.borrow()[3..], [URL, models_dev::URL]);
    }

    #[test]
    fn an_http_error_says_only_its_number() {
        let page = "<html>\x1b[31mlog in\nhere";
        for code in [403, 500] {
            let answer = ureq::Response::new(code, "Odd", page).unwrap();
            let error = public_error(ureq::Error::Status(code, answer));
            assert_eq!(
                error.to_string(),
                format!("the server answered HTTP {code}")
            );
        }
    }
}
