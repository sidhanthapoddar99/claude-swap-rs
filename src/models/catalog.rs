//! Reading the agents' model lists, and the rules for families and "newest".
//!
//! Everything here is pure: text in, models out. Running the agents, the
//! cache and the output live in `models.rs`.
//!
//! The samples in `tests/fixtures/` were captured from the real commands on
//! 2026-12-14: `codex debug models` (codex-cli 0.177.4, trimmed to the fields
//! read here), `agy models`, and `grok models` signed in and signed out.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;

/// One entry of an agent's catalog, in the catalog's own order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub model: String,
    /// The catalog lists it but hides it from the agent's own picker.
    pub hidden: bool,
}

/// What a model name says about the model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    /// `astra` for `gpt-6.3-astra`, `neon` for `gemini-4-neon-high`.
    pub family: String,
    /// `6.3`. Dash-separated numbers join with dots: `claude-opus-5-5` is 5.5.
    pub version: String,
    /// A reasoning effort the name ends in: `high` for `gemini-4-neon-high`.
    pub variant: Option<String>,
}

/// One model an agent can run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    pub model: String,
    pub family: String,
    /// `None` for an alias, which names no version.
    pub version: Option<String>,
    pub variant: Option<String>,
    pub hidden: bool,
    /// The flag that picks it: `-m gpt-6.3-astra`.
    pub flag: String,
    /// The whole start command: `codex --no-daemon -m gpt-6.3-astra`.
    pub start: String,
}

/// A catalog entry left out, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Skipped {
    pub model: String,
    pub reason: String,
}

/// The newest model of one family.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Latest {
    pub family: String,
    pub model: Model,
    /// Every model of the newest version, the chosen one first: the same
    /// model at other reasoning efforts.
    pub variants: Vec<String>,
}

/// Name endings that are a reasoning effort, not part of the family.
const EFFORTS: [&str; 6] = ["minimal", "low", "medium", "high", "xhigh", "max"];

/// A version piece: digits, or digits with dots (`4`, `6.3`). A run of six
/// or more digits is a date stamp, not a version.
fn version_piece(token: &str) -> bool {
    !token.is_empty()
        && token
            .split('.')
            .all(|p| !p.is_empty() && p.len() < 6 && p.chars().all(|c| c.is_ascii_digit()))
}

/// The skip rule. A model belongs to a family when its name carries a version
/// number: `gpt-6.3-astra`, `gemini-4-neon-high`, `grok-4.6`. A name without
/// one (`codex-auto-review`, `gpt-reserve`, `gemini-pro-orchestrator`) is a
/// utility entry or a moving pointer, so it has no place in "newest" and is
/// listed as skipped.
///
/// The family is the words after the version, less a trailing effort; when
/// none are left, the words before it, less the vendor's first word
/// (`claude-opus-5-5-high` is opus); else that first word (`grok-4.6` is grok).
pub fn classify(name: &str) -> Result<Name, &'static str> {
    let tokens: Vec<&str> = name.split('-').collect();
    let start = tokens
        .iter()
        .position(|t| version_piece(t))
        .ok_or("no version number in the name, so not a family model")?;
    let end = start
        + tokens[start..]
            .iter()
            .take_while(|t| version_piece(t))
            .count();
    let version = tokens[start..end].join(".");
    let mut after: Vec<&str> = tokens[end..]
        .iter()
        .copied()
        .filter(|t| !t.chars().all(|c| c.is_ascii_digit()))
        .collect();
    let variant = match after.last() {
        Some(last) if EFFORTS.contains(last) => after.pop().map(str::to_string),
        _ => None,
    };
    let before = &tokens[..start];
    let family = if !after.is_empty() {
        after.join("-")
    } else if before.len() > 1 {
        before[1..].join("-")
    } else if let Some(first) = before.first().filter(|f| !f.is_empty()) {
        first.to_string()
    } else {
        return Err("no family word in the name");
    };
    Ok(Name {
        family: family.to_lowercase(),
        version,
        variant,
    })
}

/// Compare versions number by number: 6.10 > 6.9 > 6, and 6 equals 6.0.
pub fn cmp_version(a: &str, b: &str) -> Ordering {
    let nums = |v: &str| -> Vec<u64> { v.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    let (a, b) = (nums(a), nums(b));
    for i in 0..a.len().max(b.len()) {
        let (x, y) = (
            a.get(i).copied().unwrap_or(0),
            b.get(i).copied().unwrap_or(0),
        );
        match x.cmp(&y) {
            Ordering::Equal => continue,
            other => return other,
        }
    }
    Ordering::Equal
}

/// Sort a catalog into family models and skipped entries. `prefix` starts
/// the command (`codex --no-daemon`) and `flag` picks the model (`-m`).
pub fn build(entries: &[Entry], prefix: &str, flag: &str) -> (Vec<Model>, Vec<Skipped>) {
    let mut models = Vec::new();
    let mut skipped = Vec::new();
    for e in entries {
        match classify(&e.model) {
            Ok(name) => {
                let pick = format!("{flag} {}", e.model);
                models.push(Model {
                    model: e.model.clone(),
                    family: name.family,
                    version: Some(name.version),
                    variant: name.variant,
                    hidden: e.hidden,
                    start: format!("{prefix} {pick}"),
                    flag: pick,
                });
            }
            Err(reason) => skipped.push(Skipped {
                model: e.model.clone(),
                reason: reason.to_string(),
            }),
        }
    }
    (models, skipped)
}

/// The newest model of each family, families in the order the catalog first
/// names them. Hidden models never count: the agent itself does not offer
/// them. Among models of the newest version, the one at `high` effort wins,
/// else the one with no effort in its name, else the catalog's first; the
/// rest are its variants. A model with no version (an alias) is its own
/// newest.
pub fn latest(models: &[Model]) -> Vec<Latest> {
    let mut families: Vec<&str> = Vec::new();
    for m in models.iter().filter(|m| !m.hidden) {
        if !families.contains(&m.family.as_str()) {
            families.push(&m.family);
        }
    }
    families
        .into_iter()
        .filter_map(|family| {
            let of: Vec<&Model> = models
                .iter()
                .filter(|m| !m.hidden && m.family == family)
                .collect();
            let top = of.iter().fold(None::<&Model>, |best, m| match best {
                Some(b) if cmp_version(ver(m), ver(b)) != Ordering::Greater => Some(b),
                _ => Some(m),
            })?;
            let same: Vec<&Model> = of
                .iter()
                .copied()
                .filter(|m| cmp_version(ver(m), ver(top)) == Ordering::Equal)
                .collect();
            let newest = same
                .iter()
                .find(|m| m.variant.as_deref() == Some("high"))
                .or_else(|| same.iter().find(|m| m.variant.is_none()))
                .copied()
                .unwrap_or(same[0]);
            let variants = std::iter::once(newest)
                .chain(same.iter().copied().filter(|m| m.model != newest.model))
                .map(|m| m.model.clone())
                .collect();
            Some(Latest {
                family: family.to_string(),
                model: newest.clone(),
                variants,
            })
        })
        .collect()
}

fn ver(m: &Model) -> &str {
    m.version.as_deref().unwrap_or("0")
}

/// `codex debug models`: a JSON object whose `models` each have a `slug`
/// and a `visibility` of `list` or `hide`.
pub fn parse_codex(stdout: &str) -> Result<Vec<Entry>, String> {
    let v: Value = serde_json::from_str(stdout.trim())
        .map_err(|e| format!("its output is not the JSON catalog ({e})"))?;
    let list = v
        .get("models")
        .and_then(Value::as_array)
        .ok_or("its JSON has no `models` list")?;
    let entries: Vec<Entry> = list
        .iter()
        .filter_map(|m| {
            let slug = m.get("slug")?.as_str()?.trim();
            (!slug.is_empty()).then(|| Entry {
                model: slug.to_string(),
                hidden: m.get("visibility").and_then(Value::as_str) == Some("hide"),
            })
        })
        .collect();
    if entries.is_empty() {
        return Err("its catalog lists no models".into());
    }
    Ok(entries)
}

/// `agy models`: one model per line, `<id><TAB><display name>`.
pub fn parse_agy(stdout: &str) -> Result<Vec<Entry>, String> {
    let entries: Vec<Entry> = stdout
        .lines()
        .filter(|l| l.contains('\t'))
        .filter_map(|l| l.split('\t').next())
        .map(str::trim)
        .filter(|id| !id.is_empty() && !id.contains(' '))
        .map(|id| Entry {
            model: id.to_string(),
            hidden: false,
        })
        .collect();
    if entries.is_empty() {
        return Err("it listed no models".into());
    }
    Ok(entries)
}

/// `grok models`: the names after `Available models:`, each behind `*` (the
/// default) or `-`. Signed out, grok prints only its built-in list after
/// "You are not authenticated.", which is not the live catalog, so that is
/// an error.
pub fn parse_grok(stdout: &str) -> Result<Vec<Entry>, String> {
    if stdout.to_lowercase().contains("not authenticated") {
        return Err(
            "grok says it is not signed in, so it printed only its built-in list, not the live one"
                .into(),
        );
    }
    let entries: Vec<Entry> = stdout
        .lines()
        .skip_while(|l| !l.trim().to_lowercase().starts_with("available models"))
        .skip(1)
        .filter_map(|l| {
            let rest = l.trim().strip_prefix(['*', '-'])?;
            let id = rest.split_whitespace().next()?;
            Some(Entry {
                model: id.to_string(),
                hidden: false,
            })
        })
        .collect();
    if entries.is_empty() {
        return Err("it listed no models".into());
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CODEX: &str = include_str!("../../tests/fixtures/codex-debug-models.json");
    const AGY: &str = include_str!("../../tests/fixtures/agy-models.txt");
    const GROK_SIGNED_OUT: &str = include_str!("../../tests/fixtures/grok-models-signed-out.txt");
    const GROK: &str = include_str!("../../tests/fixtures/grok-models.txt");

    fn name(family: &str, version: &str, variant: Option<&str>) -> Name {
        Name {
            family: family.into(),
            version: version.into(),
            variant: variant.map(str::to_string),
        }
    }

    #[test]
    fn families_and_versions_come_from_the_name() {
        assert_eq!(
            classify("gpt-6.3-astra").unwrap(),
            name("astra", "6.3", None)
        );
        assert_eq!(classify("gpt-6-luna").unwrap(), name("luna", "6", None));
        assert_eq!(
            classify("gemini-4-neon-high").unwrap(),
            name("neon", "4", Some("high"))
        );
        assert_eq!(
            classify("claude-opus-5-5-low").unwrap(),
            name("opus", "5.5", Some("low"))
        );
        assert_eq!(classify("grok-4.6").unwrap(), name("grok", "4.6", None));
        assert_eq!(
            classify("grok-code-fast-1").unwrap(),
            name("code-fast", "1", None)
        );
        assert_eq!(classify("gpt-5.5").unwrap(), name("gpt", "5.5", None));
        // A date stamp is neither the version nor the family.
        assert_eq!(
            classify("claude-sonnet-4-20250514").unwrap(),
            name("sonnet", "4", None)
        );
    }

    #[test]
    fn names_without_a_version_are_skipped() {
        for n in [
            "codex-auto-review",
            "gpt-reserve",
            "gemini-pro-orchestrator",
            "gemini-pro-orchestrator-neon",
            "gpt-daybreak-blue-latest",
            "",
        ] {
            assert!(classify(n).is_err(), "{n}");
        }
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert_eq!(cmp_version("6.3", "6.2"), Ordering::Greater);
        assert_eq!(cmp_version("6.2", "6"), Ordering::Greater);
        assert_eq!(cmp_version("6.10", "6.9"), Ordering::Greater);
        assert_eq!(cmp_version("6", "6.0"), Ordering::Equal);
        assert_eq!(cmp_version("5.6", "6"), Ordering::Less);
    }

    #[test]
    fn the_codex_catalog_reads_with_its_hidden_entries() {
        let entries = parse_codex(CODEX).unwrap();
        assert_eq!(entries.len(), 13);
        assert_eq!(entries[0].model, "gpt-6.3-astra");
        assert!(entries.iter().any(|e| e.model == "gpt-reserve" && e.hidden));
        assert!(entries.iter().any(|e| e.model == "gpt-5.6-sol" && e.hidden));
        assert!(parse_codex("not json").is_err());
        assert!(parse_codex(r#"{"models": []}"#).is_err());
    }

    #[test]
    fn the_codex_catalog_gives_the_newest_of_each_family() {
        let (models, skipped) = build(&parse_codex(CODEX).unwrap(), "codex --no-daemon", "-m");
        let skipped: Vec<&str> = skipped.iter().map(|s| s.model.as_str()).collect();
        assert_eq!(skipped, ["gpt-reserve", "codex-auto-review"]);
        let newest: Vec<(String, String)> = latest(&models)
            .into_iter()
            .map(|l| (l.family, l.model.model))
            .collect();
        let want = [
            ("astra", "gpt-6.3-astra"),
            ("sol", "gpt-6.2-sol"),
            ("terra", "gpt-6.1-terra"),
            ("luna", "gpt-6-luna"),
        ];
        assert_eq!(
            newest,
            want.map(|(f, m)| (f.to_string(), m.to_string())).to_vec()
        );
        let astra = models.iter().find(|m| m.model == "gpt-6.3-astra").unwrap();
        assert_eq!(astra.start, "codex --no-daemon -m gpt-6.3-astra");
        assert_eq!(astra.flag, "-m gpt-6.3-astra");
    }

    #[test]
    fn the_agy_list_gives_families_with_their_effort_variants() {
        let entries = parse_agy(AGY).unwrap();
        assert_eq!(entries.len(), 20);
        let (models, skipped) = build(&entries, "agy", "--model");
        assert_eq!(skipped.len(), 3, "the three orchestrators");
        let newest = latest(&models);
        let neon = newest.iter().find(|l| l.family == "neon").unwrap();
        assert_eq!(neon.model.model, "gemini-4-neon-high");
        assert_eq!(neon.model.start, "agy --model gemini-4-neon-high");
        assert_eq!(neon.variants.len(), 4);
        // The `high` one wins even where the catalog names another first.
        let carbon = newest.iter().find(|l| l.family == "carbon").unwrap();
        assert_eq!(carbon.model.model, "gemini-4-carbon-high");
        assert_eq!(carbon.variants[0], "gemini-4-carbon-high");
        let opus = newest.iter().find(|l| l.family == "opus").unwrap();
        assert_eq!(opus.model.model, "claude-opus-5-5-high");
        let families: Vec<&str> = newest.iter().map(|l| l.family.as_str()).collect();
        assert_eq!(families, ["neon", "carbon", "hydrogen", "opus", "sonnet"]);
        // The progress line agy prints is not a model.
        assert!(parse_agy("Fetching available models...\n").is_err());
    }

    #[test]
    fn grok_signed_out_is_an_error_not_a_list() {
        let e = parse_grok(GROK_SIGNED_OUT).unwrap_err();
        assert!(e.contains("not signed in"), "{e}");
    }

    #[test]
    fn the_grok_list_gives_the_newest_of_each_family() {
        let names: Vec<String> = parse_grok(GROK)
            .unwrap()
            .into_iter()
            .map(|e| e.model)
            .collect();
        assert_eq!(
            names,
            ["grok-4.7", "grok-4.7-build-fast", "grok-4.6", "grok-4.5"]
        );
        let (models, skipped) = build(&parse_grok(GROK).unwrap(), "grok", "--model");
        assert!(skipped.is_empty());
        let newest: Vec<(String, String)> = latest(&models)
            .into_iter()
            .map(|l| (l.family, l.model.start))
            .collect();
        assert_eq!(
            newest,
            [
                ("grok".to_string(), "grok --model grok-4.7".to_string()),
                (
                    "build-fast".to_string(),
                    "grok --model grok-4.7-build-fast".to_string()
                ),
            ]
        );
    }

    #[test]
    fn a_hidden_newer_model_does_not_count_as_newest() {
        let entries = [
            Entry {
                model: "gpt-7-astra".into(),
                hidden: true,
            },
            Entry {
                model: "gpt-6-astra".into(),
                hidden: false,
            },
            Entry {
                model: "gpt-1-ghost".into(),
                hidden: true,
            },
        ];
        let (models, _) = build(&entries, "codex", "-m");
        let newest = latest(&models);
        assert_eq!(
            newest.len(),
            1,
            "a family with only hidden models is left out"
        );
        assert_eq!(newest[0].model.model, "gpt-6-astra");
    }
}
