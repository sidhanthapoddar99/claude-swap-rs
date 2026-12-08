//! API list prices. All rates here are USD per million tokens.

mod bundled;
mod update;

pub use update::{maybe_update, update};

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::tokens::{Speed, Tokens, Turn};
use crate::fsx;

pub const PRICE_SCALE: f64 = 1_000_000_000_000.0;
pub(super) const SNAPSHOT: &str = "2026-12-08";

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Rates {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    write_short: Option<f64>,
    write_long: Option<f64>,
    reasoning: Option<f64>,
}

impl Rates {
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

    fn scaled(self, factor: f64) -> Self {
        let scale = |rate: Option<f64>| rate.map(|r| r * factor);
        Self {
            input: scale(self.input),
            output: scale(self.output),
            cache_read: scale(self.cache_read),
            write_short: scale(self.write_short),
            write_long: scale(self.write_long),
            reasoning: scale(self.reasoning),
        }
    }

    fn charge(self, tokens: Tokens) -> Option<u64> {
        if tokens.cache_write_unspecified != 0 {
            return None;
        }
        let reasoning = self.reasoning.map_or(0, |_| tokens.reasoning);
        let components = [
            (tokens.input, self.input),
            (tokens.output.checked_sub(reasoning)?, self.output),
            (tokens.cache_read, self.cache_read),
            (
                tokens.cache_write_5m + tokens.cache_write_30m,
                self.write_short,
            ),
            (
                tokens.cache_write_1h + tokens.cache_write_12h,
                self.write_long,
            ),
            (reasoning, self.reasoning),
        ];
        let mut bill = 0.0;
        for (count, rate) in components {
            if count != 0 {
                bill += count as f64 * rate?;
            }
        }
        let scaled = bill * (PRICE_SCALE / 1_000_000.0);
        (scaled.is_finite() && scaled >= 0.0 && scaled < u64::MAX as f64)
            .then(|| scaled.round() as u64)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Tier {
    rates: Rates,
    fast: Rates,
    ultrafast: Rates,
    fast_multiplier: Option<f64>,
}

impl Tier {
    fn overlay(self, fallback: &Self) -> Self {
        let same_mode = |primary: Rates, bundled: Rates| {
            if primary == Rates::default() {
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
            Speed::Ultrafast => (self.ultrafast != Rates::default()).then_some(self.ultrafast),
            Speed::Fast if self.fast != Rates::default() => Some(self.fast),
            Speed::Fast => self.fast_multiplier.map(|factor| self.rates.scaled(factor)),
            Speed::Unknown => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
struct Price {
    base: Tier,
    // Key is the last prompt size that is still in the lower tier.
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

    fn charge(&self, tokens: Tokens, speed: Speed, requests: Option<u64>) -> Option<u64> {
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

pub(super) struct Book {
    models: BTreeMap<String, Price>,
}

impl Book {
    pub fn load(dir: &Path) -> Self {
        let mut models = bundled::models();
        if let Ok(Some(download)) = fsx::read_json::<Download>(&dir.join("prices.json")) {
            if download.format == CATALOG_FORMAT
                && download.fetched_at.date_naive().to_string().as_str() >= SNAPSHOT
            {
                for (name, price) in download.models {
                    let price = match models.get(&name) {
                        Some(old) => price.overlay(old),
                        None => price,
                    };
                    models.insert(name, price);
                }
            }
        }
        Self { models }
    }

    pub fn charge(&self, turn: &Turn, calls: Option<&[Tokens]>) -> Option<u64> {
        let price = self
            .models
            .get(&turn.model)
            .or_else(|| self.models.get(alias(&turn.model)))?;
        match calls {
            Some(calls) => calls.iter().try_fold(0u64, |total, &tokens| {
                total.checked_add(price.charge(tokens, turn.speed, Some(1))?)
            }),
            None => price.charge(turn.tokens, turn.speed, turn.requests),
        }
    }
}

/// These CLI names use the named API SKU. Effort does not change Gemini's
/// unit rates. Grok's Build SKU keeps its own context threshold and price.
fn alias(model: &str) -> &str {
    if let Some((base, effort)) = model.rsplit_once('-') {
        // Google documents each of these as a thinking setting on one SKU.
        // https://ai.google.dev/gemini-api/docs/thinking#thinking-levels
        let supported = match base {
            "gemini-4-neon" | "gemini-4-hydrogen" => {
                matches!(effort, "low" | "medium" | "high" | "xhigh")
            }
            "gemini-3.8-flash" => matches!(effort, "low" | "medium" | "high"),
            "gemini-3.6-flash" => matches!(effort, "minimal" | "low" | "medium" | "high"),
            _ => false,
        };
        if supported {
            return base;
        }
    }
    match model {
        "grok-4.7-latest" => "grok-4.7",
        "grok-4.6-latest" => "grok-4.6",
        "grok-4.5-latest" => "grok-4.5",
        _ => model,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert_eq!(
            Book::load(dir.path()).charge(&turn, None),
            Some(225_000_000)
        );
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
        assert_eq!(
            Book::load(dir.path()).charge(&turn, None),
            Some(400_000_000)
        );
        let turn = Turn {
            model: "unknown".into(),
            ..turn
        };
        assert_eq!(Book::load(dir.path()).charge(&turn, None), None);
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
        let short = haiku.charge(prompt, Speed::Standard, Some(1)).unwrap();
        let mut long_prompt = prompt;
        long_prompt.input += 1;
        let long = haiku.charge(long_prompt, Speed::Standard, Some(1)).unwrap();
        assert_eq!(short, 10_028_500_000);
        assert_eq!(long, 50_143_000_000);
        assert_eq!(haiku.charge(long_prompt, Speed::Standard, Some(2)), None);
        let opus = &prices["claude-opus-5-5"];
        let standard = opus.charge(prompt, Speed::Standard, Some(1)).unwrap();
        assert_eq!(
            opus.charge(prompt, Speed::Fast, Some(1)),
            Some(standard * 2)
        );
        let sol = &prices["gpt-6.2-sol"];
        let short = Tokens {
            input: 100,
            ..Tokens::default()
        };
        assert_eq!(
            sol.charge(short, Speed::Ultrafast, Some(1)),
            Some(600_000_000)
        );
        assert_eq!(Speed::Ultrafast.reporting(), Speed::Fast);
    }

    #[test]
    fn published_gemini_thinking_levels_share_the_base_unit_rates() {
        let dir = tempfile::tempdir().unwrap();
        let book = Book::load(dir.path());
        let charge = |model: &str| {
            book.charge(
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
                None,
            )
        };
        for (model, supported) in [
            ("gemini-4-neon", &["low", "medium", "high", "xhigh"][..]),
            ("gemini-4-hydrogen", &["low", "medium", "high", "xhigh"][..]),
            ("gemini-3.8-flash", &["low", "medium", "high"][..]),
            (
                "gemini-3.6-flash",
                &["minimal", "low", "medium", "high"][..],
            ),
        ] {
            let base = charge(model);
            assert!(base.is_some(), "{model}");
            for effort in ["minimal", "low", "medium", "high", "xhigh", "turbo"] {
                let name = format!("{model}-{effort}");
                assert_eq!(
                    charge(&name),
                    if supported.contains(&effort) {
                        base
                    } else {
                        None
                    },
                    "{name}"
                );
            }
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
        assert_eq!(book.charge(&turn, None), None);
        turn.model = "gpt-6.2-sol".into();
        assert_eq!(book.charge(&turn, None), Some(200_000_000));
        turn.tokens.cache_write_unspecified = 100;
        assert_eq!(book.charge(&turn, None), None);
    }
}
