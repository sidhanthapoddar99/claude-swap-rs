//! API list prices. All rates here are USD per million tokens.

mod bundled;
mod log;
pub mod models_dev;
mod names;
mod search;
pub mod table;
mod update;

pub use search::{Next, State};
pub use update::{maybe_update, update};

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::tokens::{ByKind, Speed, Tokens, Turn};
use crate::fsx;

pub const PRICE_SCALE: f64 = 1_000_000_000_000.0;
pub(super) const SNAPSHOT: &str = "2026-12-08";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Rates {
    #[serde(skip_serializing_if = "Option::is_none")]
    input: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    output: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_read: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    write_short: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    write_long: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<f64>,
}

/// A downloaded rate to a millionth of a dollar. Without this, 0.2 comes out
/// of a per-token price as 0.19999999999999998 and looks like a change.
fn rounded(rate: f64) -> Option<f64> {
    (rate.is_finite() && rate >= 0.0).then(|| (rate * 1e6).round() / 1e6)
}

impl Rates {
    fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    fn overlay(self, other: Self) -> Self {
        Self {
            input: self.input.or(other.input),
            output: self.output.or(other.output),
            cache_read: self.cache_read.or(other.cache_read),
            write_short: self.write_short.or(other.write_short),
            write_long: self.write_long.or(other.write_long),
            reasoning: self.reasoning.or(other.reasoning),
        }
    }

    fn map(self, change: impl Fn(f64) -> Option<f64>) -> Self {
        Self {
            input: self.input.and_then(&change),
            output: self.output.and_then(&change),
            cache_read: self.cache_read.and_then(&change),
            write_short: self.write_short.and_then(&change),
            write_long: self.write_long.and_then(&change),
            reasoning: self.reasoning.and_then(&change),
        }
    }

    fn scaled(self, factor: f64) -> Self {
        self.map(|rate| Some(rate * factor))
    }

    /// What each kind of token costs, in parts of a dollar (`PRICE_SCALE`).
    fn charge(self, tokens: Tokens) -> Option<ByKind<u64>> {
        if tokens.cache_write_unspecified != 0 {
            return None;
        }
        let reasoning = self.reasoning.map_or(0, |_| tokens.reasoning);
        let short = tokens.cache_write_5m + tokens.cache_write_30m;
        let long = tokens.cache_write_1h + tokens.cache_write_12h;
        let answer = tokens.output.checked_sub(reasoning)?;
        Some(ByKind {
            cache_read: cost(&[(tokens.cache_read, self.cache_read)])?,
            cache_write: cost(&[(short, self.write_short), (long, self.write_long)])?,
            input: cost(&[(tokens.input, self.input)])?,
            output: cost(&[(answer, self.output), (reasoning, self.reasoning)])?,
        })
    }
}

/// So many tokens, each at its rate. `None` when one that is used has none.
fn cost(parts: &[(u64, Option<f64>)]) -> Option<u64> {
    let mut bill = 0.0;
    for &(count, rate) in parts.iter().filter(|(count, _)| *count != 0) {
        bill += count as f64 * rate?;
    }
    let scaled = bill * (PRICE_SCALE / 1_000_000.0);
    (scaled.is_finite() && scaled >= 0.0 && scaled < u64::MAX as f64).then(|| scaled.round() as u64)
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tier {
    rates: Rates,
    #[serde(skip_serializing_if = "Rates::is_empty")]
    fast: Rates,
    #[serde(skip_serializing_if = "Rates::is_empty")]
    ultrafast: Rates,
    #[serde(skip_serializing_if = "Option::is_none")]
    fast_multiplier: Option<f64>,
}

impl Tier {
    fn overlay(self, fallback: &Self) -> Self {
        let same_mode = |primary: Rates, bundled: Rates| {
            if primary.is_empty() {
                bundled
            } else {
                primary
            }
        };
        Self {
            rates: self.rates.overlay(fallback.rates),
            // A partial special-speed price sheet can use a different
            // multiplier. Never fill it from another sheet.
            fast: same_mode(self.fast, fallback.fast),
            ultrafast: same_mode(self.ultrafast, fallback.ultrafast),
            fast_multiplier: self.fast_multiplier.or(fallback.fast_multiplier),
        }
    }

    fn rates(&self, speed: Speed) -> Option<Rates> {
        match speed {
            Speed::Standard => Some(self.rates),
            Speed::Ultrafast => (!self.ultrafast.is_empty()).then_some(self.ultrafast),
            Speed::Fast if !self.fast.is_empty() => Some(self.fast),
            Speed::Fast => self.fast_multiplier.map(|factor| self.rates.scaled(factor)),
            Speed::Unknown => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Price {
    base: Tier,
    // Key is the last prompt size that is still in the lower tier.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    long: BTreeMap<u64, Tier>,
}

impl Price {
    fn overlay(mut self, fallback: &Self) -> Self {
        self.base = self.base.overlay(&fallback.base);
        for (&after, tier) in &fallback.long {
            let current = self.long.remove(&after).unwrap_or_default();
            self.long.insert(after, current.overlay(tier));
        }
        self
    }

    fn charge(&self, tokens: Tokens, speed: Speed, requests: Option<u64>) -> Option<ByKind<u64>> {
        let long = self
            .long
            .range(..tokens.prompt())
            .next_back()
            .map(|(_, tier)| tier);
        // Summed counters establish that every request is short only when
        // the entire sum fits below the first threshold.
        if long.is_some() && requests != Some(1) {
            return None;
        }
        long.unwrap_or(&self.base).rates(speed)?.charge(tokens)
    }
}

const CATALOG_FORMAT: u32 = 2;

#[derive(Serialize, Deserialize)]
struct Download {
    #[serde(default)]
    format: u32,
    fetched_at: DateTime<Utc>,
    models: BTreeMap<String, Price>,
}

impl Download {
    /// The saved LiteLLM prices. Those saved by cswap 1.13.1 and older were
    /// not rounded.
    fn read(dir: &Path) -> Option<Self> {
        let mut download = fsx::read_json::<Self>(&path(dir))
            .ok()
            .flatten()
            .filter(|download| download.format == CATALOG_FORMAT)?;
        for price in download.models.values_mut() {
            for tier in std::iter::once(&mut price.base).chain(price.long.values_mut()) {
                for rates in [&mut tier.rates, &mut tier.fast, &mut tier.ultrafast] {
                    *rates = rates.map(rounded);
                }
            }
        }
        Some(download)
    }

    /// The same, unless the bundled prices are newer.
    fn load(dir: &Path) -> Option<Self> {
        Self::read(dir)
            .filter(|download| download.fetched_at.date_naive().to_string().as_str() >= SNAPSHOT)
    }
}

/// Where LiteLLM's prices are saved.
pub(super) fn path(dir: &Path) -> PathBuf {
    dir.join("prices.json")
}

/// Where a price comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum Source {
    #[serde(rename = "bundled")]
    Bundled,
    #[serde(rename = "litellm")]
    LiteLlm,
    #[serde(rename = "models.dev")]
    ModelsDev,
}

/// A model's price, with the name it is listed under and by whom.
pub(super) struct Found<'a> {
    pub id: &'a str,
    pub source: Source,
    price: &'a Price,
}

/// What one turn costs, in parts of a dollar (`PRICE_SCALE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Charge {
    /// The sum of `by_kind`.
    pub amount: u64,
    pub by_kind: ByKind<u64>,
    pub source: Source,
}

/// Every price cswap knows. The bundled list with LiteLLM's over it comes
/// first. models.dev fills in the models neither has.
pub(super) struct Book {
    list: BTreeMap<String, (Source, Price)>,
    litellm: Option<DateTime<Utc>>,
    models_dev: models_dev::Catalog,
}

impl Book {
    pub fn load(dir: &Path) -> Self {
        let mut list: BTreeMap<_, _> = bundled::models()
            .into_iter()
            .map(|(name, price)| (name, (Source::Bundled, price)))
            .collect();
        let download = Download::load(dir);
        let litellm = download.as_ref().map(|d| d.fetched_at);
        for (name, price) in download.into_iter().flat_map(|d| d.models) {
            let price = match list.get(&name) {
                Some((_, old)) => price.overlay(old),
                None => price,
            };
            list.insert(name, (Source::LiteLlm, price));
        }
        Self {
            list,
            litellm,
            models_dev: models_dev::Catalog::load(dir),
        }
    }

    /// The price of `model`, the one lookup for every caller. models.dev is
    /// asked only when the list has no form of the name.
    pub fn find<'a>(&'a self, model: &'a str) -> Option<Found<'a>> {
        let listed = |id| {
            let (source, price) = self.list.get(id)?;
            Some(Found {
                id,
                source: *source,
                price,
            })
        };
        let on_models_dev = |id| {
            Some(Found {
                id,
                source: Source::ModelsDev,
                price: self.models_dev.price(id)?,
            })
        };
        names::candidates(model)
            .find_map(listed)
            .or_else(|| names::candidates(model).find_map(on_models_dev))
    }

    /// The name of every model with a price.
    pub fn ids(&self) -> impl Iterator<Item = &str> {
        self.list
            .keys()
            .map(String::as_str)
            .chain(self.models_dev.ids())
    }

    /// Those of `models` with no price. Turns that name no model are left
    /// out: there is nothing to look for.
    pub fn missing<'a>(&self, models: impl IntoIterator<Item = &'a String>) -> Vec<String> {
        models
            .into_iter()
            .filter(|m| !m.is_empty() && *m != names::NOT_RECORDED && self.find(m).is_none())
            .cloned()
            .collect()
    }

    pub fn charge(&self, turn: &Turn, calls: Option<&[Tokens]>) -> Option<Charge> {
        let Found { source, price, .. } = self.find(&turn.model)?;
        let by_kind = match calls {
            Some(calls) => calls.iter().try_fold(ByKind::default(), |sum, &tokens| {
                price.charge(tokens, turn.speed, Some(1))?.checked_add(sum)
            }),
            None => price.charge(turn.tokens, turn.speed, turn.requests),
        }?;
        Some(Charge {
            amount: by_kind.total()?,
            by_kind,
            source,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn amount(book: &Book, turn: &Turn) -> Option<u64> {
        book.charge(turn, None).map(|charge| charge.amount)
    }

    #[test]
    fn gemini_effort_uses_the_base_price_only_when_the_catalog_has_no_exact_price() {
        let dir = tempfile::tempdir().unwrap();
        let turn = Turn {
            agent: "agy".into(),
            account: None,
            session_id: "example".into(),
            turn_id: "request".into(),
            time: Utc::now(),
            cwd: None,
            model: "gemini-3.8-flash-high".into(),
            speed: Speed::Standard,
            tokens: Tokens {
                input: 100,
                output: 20,
                cache_read: 1000,
                ..Tokens::default()
            },
            requests: Some(1),
            subagent: false,
        };
        assert_eq!(amount(&Book::load(dir.path()), &turn), Some(225_000_000));
        let exact = Price {
            base: Tier {
                rates: Rates {
                    input: Some(1.0),
                    output: Some(5.0),
                    cache_read: Some(0.2),
                    ..Rates::default()
                },
                ..Tier::default()
            },
            ..Price::default()
        };
        let catalog = Download {
            format: CATALOG_FORMAT,
            fetched_at: DateTime::parse_from_rfc3339("2026-12-08T00:00:00Z")
                .unwrap()
                .to_utc(),
            models: BTreeMap::from([(turn.model.clone(), exact)]),
        };
        fsx::write_json(&dir.path().join("prices.json"), &catalog).unwrap();
        assert_eq!(amount(&Book::load(dir.path()), &turn), Some(400_000_000));
        let turn = Turn {
            model: "unknown".into(),
            ..turn
        };
        assert_eq!(amount(&Book::load(dir.path()), &turn), None);
    }

    #[test]
    fn usage_rates_use_request_context_and_fast_mode() {
        let prices = bundled::models();
        let haiku = &prices["claude-haiku-5-5"];
        let prompt = Tokens {
            input: 99_700,
            cache_read: 100,
            cache_write_5m: 100,
            cache_write_1h: 100,
            output: 50,
            ..Tokens::default()
        };
        let total = |price: &Price, tokens, speed| price.charge(tokens, speed, Some(1))?.total();
        let short = total(haiku, prompt, Speed::Standard).unwrap();
        let mut long_prompt = prompt;
        long_prompt.input += 1;
        let long = total(haiku, long_prompt, Speed::Standard).unwrap();
        assert_eq!(short, 10_028_500_000);
        assert_eq!(long, 50_143_000_000);
        assert_eq!(haiku.charge(long_prompt, Speed::Standard, Some(2)), None);
        let opus = &prices["claude-opus-5-5"];
        let standard = total(opus, prompt, Speed::Standard).unwrap();
        assert_eq!(total(opus, prompt, Speed::Fast), Some(standard * 2));
        let sol = &prices["gpt-6.2-sol"];
        let short = Tokens {
            input: 100,
            ..Tokens::default()
        };
        assert_eq!(total(sol, short, Speed::Ultrafast), Some(600_000_000));
        assert_eq!(Speed::Ultrafast.reporting(), Speed::Fast);
    }

    #[test]
    fn published_gemini_thinking_levels_share_the_base_unit_rates() {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::load(dir.path());
        let charge = |model: &str| {
            amount(
                &book,
                &Turn {
                    agent: "agy".into(),
                    account: None,
                    session_id: "test".into(),
                    turn_id: "test".into(),
                    time: Utc::now(),
                    cwd: None,
                    model: model.to_owned(),
                    speed: Speed::Standard,
                    tokens: Tokens {
                        input: 100,
                        output: 50,
                        cache_read: 200,
                        ..Tokens::default()
                    },
                    requests: Some(1),
                    subagent: false,
                },
            )
        };
        for model in [
            "gemini-4-neon",
            "gemini-4-hydrogen",
            "gemini-3.8-flash",
            "gemini-3.6-flash",
        ] {
            let base = charge(model);
            assert!(base.is_some(), "{model}");
            for effort in ["minimal", "low", "medium", "high", "xhigh"] {
                assert_eq!(charge(&format!("{model}-{effort}")), base, "{model}");
            }
            assert_eq!(charge(&format!("{model}-turbo")), None, "{model}");
        }
        assert_eq!(charge("unlisted-gemini-model-low"), None);
    }

    #[test]
    fn usage_legacy_openai_models_use_the_published_long_context_tier() {
        let bundled = bundled::models();
        for (model, input, output) in [("gpt-5.6-sol", 10.0, 45.0), ("gpt-5.6-terra", 4.0, 18.0)] {
            let tier = &bundled[model].long[&272_000];
            assert_eq!(tier.rates.input, Some(input));
            assert_eq!(tier.rates.output, Some(output));
        }
    }

    #[test]
    fn usage_rates_keep_unknown_skus_and_ttls_unpriced() {
        let fixture = tempfile::tempdir().unwrap();
        let book = Book::load(fixture.path());
        let mut turn = Turn {
            agent: "codex".into(),
            account: None,
            session_id: "session".into(),
            turn_id: "request".into(),
            time: Utc::now(),
            cwd: None,
            model: "gpt-6.2-sol-unknown".into(),
            subagent: false,
            speed: Speed::Standard,
            tokens: Tokens {
                input: 100,
                ..Tokens::default()
            },
            requests: Some(1),
        };
        assert_eq!(amount(&book, &turn), None);
        turn.model = "gpt-6.2-sol".into();
        assert_eq!(amount(&book, &turn), Some(200_000_000));
        turn.tokens.cache_write_unspecified = 100;
        assert_eq!(amount(&book, &turn), None);
    }

    #[test]
    fn a_dated_name_on_models_dev_does_not_go_before_the_listed_model() {
        let dir = tempfile::tempdir().unwrap();
        let mut json = models_dev::tests::fixture();
        let models = &mut json["anthropic"]["models"];
        let dated = models["claude-opus-4-5-20251101"].clone();
        models["claude-opus-5-5-20260922"] = dated.clone();
        models["claude-opus-5-5-high"] = dated;
        let find = |model: &str| {
            let book = Book::load(dir.path());
            let found = book.find(model).unwrap();
            (found.id.to_owned(), found.source)
        };
        let names = ["claude-opus-5-5-20260922", "claude-opus-5-5-high"];
        let before = names.map(find);
        models_dev::tests::catalog(&json).save(dir.path()).unwrap();
        assert_eq!(names.map(find), before);
        assert_eq!(before[0], ("claude-opus-5-5".into(), Source::Bundled));
        // Neither list has any form of this one.
        assert_eq!(
            find("claude-opus-4-5-20251101-high"),
            ("claude-opus-4-5-20251101".into(), Source::ModelsDev)
        );
    }

    #[test]
    fn models_dev_prices_only_what_the_lists_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let mut json = models_dev::tests::fixture();
        // Were models.dev read first, these would show it.
        for (provider, id) in [
            ("anthropic", "claude-opus-5-5"),
            ("google", "gemini-4-neon"),
        ] {
            json[provider]["models"][id]["cost"]["input"] = 99.into();
        }
        models_dev::tests::catalog(&json).save(dir.path()).unwrap();
        let litellm = Download {
            format: CATALOG_FORMAT,
            fetched_at: Utc::now(),
            models: BTreeMap::from([("gpt-6.1-sol".to_owned(), Price::default())]),
        };
        fsx::write_json(&path(dir.path()), &litellm).unwrap();
        let book = Book::load(dir.path());
        for (model, id, source, input) in [
            (
                "claude-opus-5-5-high",
                "claude-opus-5-5",
                Source::Bundled,
                4.0,
            ),
            ("gemini-4-neon-high", "gemini-4-neon", Source::Bundled, 3.0),
            ("gpt-6.1-sol", "gpt-6.1-sol", Source::LiteLlm, 2.0),
            ("gpt-6.3-astra", "gpt-6.3-astra", Source::ModelsDev, 8.0),
            (
                "gemini-4-carbon-low",
                "gemini-4-carbon",
                Source::ModelsDev,
                4.0,
            ),
            (
                "claude-opus-4-5-20251101",
                "claude-opus-4-5-20251101",
                Source::ModelsDev,
                5.0,
            ),
        ] {
            let found = book.find(model).unwrap_or_else(|| panic!("{model}"));
            assert_eq!((found.id, found.source), (id, source), "{model}");
            assert_eq!(found.price.base.rates.input, Some(input), "{model}");
        }
        let names = [
            "gpt-6.3-astra",
            "gemini-4-hydrogen-tiered-high",
            "unknown",
            "",
        ];
        assert_eq!(
            book.missing(&names.map(str::to_owned)),
            ["gemini-4-hydrogen-tiered-high"]
        );
    }
}
