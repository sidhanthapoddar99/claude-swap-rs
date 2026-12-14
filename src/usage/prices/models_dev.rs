//! Prices from <https://models.dev>, for models the price lists do not have.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::names::{self, PROVIDERS};
use super::{log, rounded, Price, Rates, Source, Tier};
use crate::fsx;

pub const URL: &str = "https://models.dev/api.json";
const FORMAT: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Model {
    pub name: Option<String>,
    pub family: Option<String>,
    pub release_date: Option<String>,
    pub last_updated: Option<String>,
    pub price: Price,
}

/// Models by provider, then by id.
type Models = BTreeMap<String, BTreeMap<String, Model>>;

/// What cswap keeps of models.dev: the four providers' prices.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    format: u32,
    pub fetched_at: Option<DateTime<Utc>>,
    providers: Models,
}

fn path(dir: &Path) -> PathBuf {
    dir.join("models-dev.json")
}

impl Catalog {
    /// The saved copy; empty when there is none this version can read.
    pub fn load(dir: &Path) -> Self {
        fsx::read_json::<Self>(&path(dir))
            .ok()
            .flatten()
            .filter(|catalog| catalog.format == FORMAT)
            .unwrap_or_default()
    }

    pub fn save(&self, dir: &Path) -> Result<()> {
        fsx::write_json(&path(dir), self)
    }

    /// The price under exactly this id. The name's start says whose model it
    /// is. When it does not, only one provider may have the id.
    pub fn price(&self, id: &str) -> Option<&Price> {
        if let Some(provider) = names::provider(id) {
            return Some(&self.providers.get(provider)?.get(id)?.price);
        }
        let mut found = self.providers.values().filter_map(|models| models.get(id));
        let only = found.next()?;
        found.next().is_none().then_some(&only.price)
    }

    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.providers
            .values()
            .flat_map(|models| models.keys().map(String::as_str))
    }

    pub fn count(&self) -> usize {
        self.providers.values().map(BTreeMap::len).sum()
    }

    /// This copy with a newer download over it. A model models.dev no longer
    /// lists keeps its last price, as usage of it is still in the logs.
    pub fn updated(&self, new: Models, now: DateTime<Utc>) -> Self {
        let mut providers = self.providers.clone();
        for (provider, models) in new {
            providers.entry(provider).or_default().extend(models);
        }
        Self {
            format: FORMAT,
            fetched_at: Some(now),
            providers,
        }
    }

    /// What changed from `old` to this copy.
    pub fn changes<'a>(&'a self, old: &'a Self, now: DateTime<Utc>) -> Vec<log::Change<'a>> {
        self.providers
            .iter()
            .flat_map(|(provider, models)| {
                let before = old.providers.get(provider);
                log::changes(
                    Source::ModelsDev,
                    now,
                    |_| Some(provider.as_str()),
                    |id| Some(&before?.get(id)?.price),
                    models.iter().map(|(id, model)| (id, &model.price)),
                )
            })
            .collect()
    }
}

/// Changes when a price does, not with each download, so the ledger is
/// valued again only when it has to be.
pub fn fingerprint(dir: &Path) -> Result<[u8; 32]> {
    let catalog = Catalog::load(dir);
    if catalog.count() == 0 {
        return Ok([0; 32]);
    }
    let prices: Vec<_> = catalog
        .providers
        .iter()
        .flat_map(|(provider, models)| models.iter().map(move |(id, m)| (provider, id, &m.price)))
        .collect();
    Ok(Sha256::digest(serde_json::to_vec(&prices)?).into())
}

/// The four providers' priced models. One of them missing is an error: the
/// file is not what cswap knows, so it cannot say a model is not listed.
pub fn parse(json: &Value) -> Result<Models> {
    PROVIDERS
        .into_iter()
        .map(|provider| {
            let models: BTreeMap<_, _> = json[provider]["models"]
                .as_object()
                .into_iter()
                .flatten()
                .filter_map(|(id, row)| Some((id.clone(), model(provider, row)?)))
                .collect();
            (!models.is_empty())
                .then(|| (provider.to_owned(), models))
                .with_context(|| format!("models.dev has no usable prices for {provider}"))
        })
        .collect()
}

fn model(provider: &str, row: &Value) -> Option<Model> {
    let text = |field: &str| row[field].as_str().map(str::to_owned);
    Some(Model {
        name: text("name"),
        family: text("family"),
        release_date: text("release_date"),
        last_updated: text("last_updated"),
        price: price(provider, row)?,
    })
}

/// `None` without an input and an output price, or with a tier that does not
/// go by prompt size: a price known in part would give a wrong sum.
fn price(provider: &str, row: &Value) -> Option<Price> {
    let cost = &row["cost"];
    let mode = |name: &str| rates(provider, &row["experimental"]["modes"][name]["cost"]);
    let base = Tier {
        rates: rates(provider, cost),
        fast: mode("fast"),
        ultrafast: mode("ultrafast"),
        fast_multiplier: None,
    };
    if base.rates.input.is_none() || base.rates.output.is_none() {
        return None;
    }
    let fast_multiplier = fast_factor(&base);
    let long = context_tiers(cost)?
        .into_iter()
        .map(|(size, tier)| {
            // The size is the last one at the lower price. xAI's is the
            // first at the higher.
            let after = size.checked_sub(u64::from(provider == "xai"))?;
            let rates = rates(provider, tier);
            let whole = after > 0 && rates.input.is_some() && rates.output.is_some();
            whole.then(|| {
                let tier = Tier {
                    rates,
                    fast_multiplier,
                    ..Tier::default()
                };
                (after, tier)
            })
        })
        .collect::<Option<_>>()?;
    Some(Price { base, long })
}

/// The prices of long prompts, each with its prompt size. `tiers` has the
/// exact sizes. `context_over_200k` is the older field, which a model may
/// have alone. `None` when either is not what cswap knows.
fn context_tiers(cost: &Value) -> Option<Vec<(u64, &Value)>> {
    let tiers = match &cost["tiers"] {
        Value::Null => &[],
        tiers => tiers.as_array()?.as_slice(),
    };
    let over_200k = &cost["context_over_200k"];
    if tiers.is_empty() && !over_200k.is_null() {
        return Some(vec![(200_000, over_200k)]);
    }
    tiers
        .iter()
        .map(|row| {
            let tier = &row["tier"];
            (tier["type"] == "context").then(|| Some((tier["size"].as_u64()?, row)))?
        })
        .collect()
}

/// How many times the standard price fast mode costs, when every kind of token
/// agrees on it. models.dev gives no fast price for a long prompt.
/// The vendors use the same factor there: on 14 December 2026 all 20 models
/// LiteLLM lists both prices for did.
fn fast_factor(base: &Tier) -> Option<f64> {
    let pairs = [
        (base.fast.input, base.rates.input),
        (base.fast.output, base.rates.output),
        (base.fast.cache_read, base.rates.cache_read),
        (base.fast.write_short, base.rates.write_short),
        (base.fast.write_long, base.rates.write_long),
        (base.fast.reasoning, base.rates.reasoning),
    ];
    let mut factor = None;
    for (fast, standard) in pairs {
        let this = match (fast, standard) {
            (None, None) => continue,
            (Some(fast), Some(standard)) if standard > 0.0 => fast / standard,
            _ => return None,
        };
        if factor.is_some_and(|f: f64| (f - this).abs() > 1e-6) {
            return None;
        }
        factor.get_or_insert(this);
    }
    factor
}

fn rates(provider: &str, cost: &Value) -> Rates {
    let rate = |field: &str| cost[field].as_f64().and_then(rounded);
    let input = rate("input");
    let write = rate("cache_write");
    Rates {
        input,
        output: rate("output"),
        cache_read: rate("cache_read"),
        write_short: write,
        // models.dev has only the five-minute write. Anthropic sells the
        // one-hour write at twice the input price for every model.
        // https://platform.claude.com/docs/en/about-claude/pricing
        write_long: write
            .and(input)
            .filter(|_| provider == "anthropic")
            .map(|input| input * 2.0),
        reasoning: rate("reasoning"),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::usage::tokens::{Speed, Tokens};

    /// A cut of the real file of 14 December 2026, with a fifth provider.
    pub fn fixture() -> Value {
        serde_json::from_str(include_str!("fixtures/models-dev.json")).unwrap()
    }

    pub fn catalog(json: &Value) -> Catalog {
        Catalog::default().updated(parse(json).unwrap(), Utc::now())
    }

    #[test]
    fn the_four_providers_prices_are_kept_with_fast_mode_and_tiers() {
        let catalog = catalog(&fixture());
        let gpt = catalog.price("gpt-6.3-astra").unwrap();
        let million = Tokens {
            input: 1_000_000,
            ..Tokens::default()
        };
        assert_eq!(gpt.base.rates.output, Some(40.0));
        assert_eq!(gpt.base.fast.output, Some(80.0));
        assert_eq!(gpt.base.rates.write_long, None);
        assert_eq!(gpt.long[&272_000].rates.output, Some(60.0));
        let dollars = |speed| {
            gpt.charge(million, speed, Some(1))
                .and_then(|kinds| kinds.total())
                .map(|n| n as f64 / super::super::PRICE_SCALE)
        };
        assert_eq!(dollars(Speed::Standard), Some(16.0));
        // Twice the price, as for a short prompt.
        assert_eq!(dollars(Speed::Fast), Some(32.0));
        let opus = catalog.price("claude-opus-5-5").unwrap();
        assert_eq!(opus.base.rates.write_short, Some(5.0));
        assert_eq!(opus.base.rates.write_long, Some(8.0));
        assert_eq!(opus.base.fast.write_long, Some(16.0));
        let grok = catalog.price("grok-4.7").unwrap();
        assert_eq!(grok.long[&199_999].rates.input, Some(4.0));
        // No price in the file, and a provider cswap does not use.
        assert_eq!(catalog.price("gpt-image-2"), None);
        assert_eq!(catalog.price("mystery-1"), None);
        assert_eq!(catalog.providers.len(), 4);
        assert_eq!(catalog.count(), 9);
    }

    #[test]
    fn the_bundled_prices_agree_with_models_dev() {
        let catalog = catalog(&fixture());
        let bundled = super::super::bundled::models();
        for id in [
            "claude-opus-5-5",
            "claude-haiku-5-5",
            "gemini-4-neon",
            "grok-4.7",
        ] {
            let (ours, theirs) = (&bundled[id], catalog.price(id).unwrap());
            assert_eq!(ours.base.rates, theirs.base.rates, "{id}");
            assert!(ours.long.keys().eq(theirs.long.keys()), "{id}");
        }
    }

    #[test]
    fn a_long_fast_prompt_has_no_price_when_fast_mode_has_no_single_factor() {
        for (field, value) in [
            ("output", 70.into()),
            ("cache_read", Value::Null),
            ("cache_write", Value::Null),
            ("cache_write", 15.into()),
            ("reasoning", 80.into()),
        ] {
            let mut json = fixture();
            let model = &mut json["openai"]["models"]["gpt-6.3-astra"];
            model["experimental"]["modes"]["fast"]["cost"][field] = value;
            let catalog = catalog(&json);
            let long = &catalog.price("gpt-6.3-astra").unwrap().long[&272_000];
            assert_eq!(long.rates(Speed::Fast), None, "{field}");
        }
    }

    #[test]
    fn a_file_without_one_of_the_providers_is_an_error() {
        let mut json = fixture();
        json["xai"]["models"] = serde_json::json!({});
        assert!(parse(&json).unwrap_err().to_string().contains("xai"));
        assert!(parse(&serde_json::json!({"error": "down"})).is_err());
    }

    /// `gpt-6.3-astra` with this in place of its tiers and its
    /// `context_over_200k`.
    fn with_tiers(tiers: Value, over_200k: Value) -> Option<Price> {
        let mut json = fixture();
        let cost = &mut json["openai"]["models"]["gpt-6.3-astra"]["cost"];
        cost["tiers"] = tiers;
        cost["context_over_200k"] = over_200k;
        catalog(&json).price("gpt-6.3-astra").cloned()
    }

    #[test]
    fn a_long_prompt_price_may_be_in_the_older_field_alone() {
        let over = serde_json::json!({"input": 20, "output": 70});
        for tiers in [Value::Null, serde_json::json!([])] {
            let price = with_tiers(tiers, over.clone()).unwrap();
            assert!(price.long.keys().eq(&[200_000]));
            assert_eq!(price.long[&200_000].rates.input, Some(20.0));
        }
        // With both, the tiers have the exact size.
        let gpt = catalog(&fixture()).price("gpt-6.3-astra").cloned().unwrap();
        assert!(gpt.long.keys().eq(&[272_000]));
        // xAI's size is the first at the higher price.
        let mut json = fixture();
        json["xai"]["models"]["grok-4.7"]["cost"]["tiers"] = Value::Null;
        let grok = catalog(&json).price("grok-4.7").cloned().unwrap();
        assert!(grok.long.keys().eq(&[199_999]));
        // No long price at all is a price for every size.
        assert!(with_tiers(Value::Null, Value::Null)
            .unwrap()
            .long
            .is_empty());
    }

    #[test]
    fn a_long_prompt_price_cswap_cannot_read_makes_the_model_unpriced() {
        let tier = |size: u64, cost: Value| {
            let mut tier = cost;
            tier["tier"] = serde_json::json!({"type": "context", "size": size});
            serde_json::json!([tier])
        };
        let whole = || serde_json::json!({"input": 16, "output": 60});
        assert!(with_tiers(tier(272_000, whole()), Value::Null).is_some());
        for (tiers, over) in [
            (serde_json::json!({"272000": whole()}), Value::Null),
            ("272000".into(), Value::Null),
            (tier(0, whole()), Value::Null),
            (tier(272_000, serde_json::json!({"input": 16})), Value::Null),
            (
                tier(272_000, serde_json::json!({"output": 60})),
                Value::Null,
            ),
            (Value::Null, 6.into()),
            (Value::Null, serde_json::json!({"input": 16})),
        ] {
            let shown = format!("{tiers} {over}");
            assert_eq!(with_tiers(tiers, over), None, "{shown}");
        }
    }

    #[test]
    fn a_price_cswap_cannot_read_whole_is_no_price() {
        let mut json = fixture();
        let models = &mut json["openai"]["models"];
        models["gpt-6.3-astra"]["cost"]["tiers"][0]["tier"]["type"] = "weekday".into();
        models["gpt-6.1-sol"]["cost"]["output"] = Value::Null;
        models["gpt-image-2"]["cost"] = serde_json::json!({"input": 1, "output": 2});
        let catalog = catalog(&json);
        assert_eq!(catalog.price("gpt-6.3-astra"), None);
        assert_eq!(catalog.price("gpt-6.1-sol"), None);
        assert!(catalog.price("gpt-image-2").is_some());
    }

    #[test]
    fn an_id_whose_name_tells_no_provider_must_be_the_only_one() {
        let mut json = fixture();
        let row = json["xai"]["models"]["grok-4.3"].clone();
        json["xai"]["models"]["composer-9"] = row.clone();
        assert!(catalog(&json).price("composer-9").is_some());
        json["google"]["models"]["composer-9"] = row.clone();
        assert!(catalog(&json).price("composer-9").is_none());
        // A name that tells one is never read from another provider.
        json["google"]["models"]["grok-9"] = row;
        assert!(catalog(&json).price("grok-9").is_none());
    }

    #[test]
    fn the_fingerprint_follows_the_prices_and_not_the_download() {
        let dir = tempfile::tempdir().unwrap();
        let print = || fingerprint(dir.path()).unwrap();
        assert_eq!(print(), [0; 32]);
        let mut json = fixture();
        catalog(&json).save(dir.path()).unwrap();
        let first = print();
        assert_ne!(first, [0; 32]);
        json["openai"]["models"]["gpt-6.3-astra"]["last_updated"] = "2026-12-20".into();
        catalog(&json).save(dir.path()).unwrap();
        assert_eq!(print(), first);
        json["openai"]["models"]["gpt-6.3-astra"]["cost"]["input"] = 7.into();
        catalog(&json).save(dir.path()).unwrap();
        assert_ne!(print(), first);
    }
}
