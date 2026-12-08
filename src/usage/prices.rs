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
        Self {
            rates: self.rates.overlay(fallback.rates),
            fast: self.fast.overlay(fallback.fast),
            ultrafast: self.ultrafast.overlay(fallback.ultrafast),
            fast_multiplier: self.fast_multiplier.or(fallback.fast_multiplier),
        }
    }

    fn rates(&self, speed: Speed) -> Option<Rates> {
        match speed {
            Speed::Standard => Some(self.rates),
            Speed::Ultrafast
                if self.ultrafast.input.is_some() && self.ultrafast.output.is_some() =>
            {
                Some(self.ultrafast)
            }
            Speed::Ultrafast => None,
            Speed::Fast => match self.fast_multiplier {
                Some(factor) => Some(self.fast.overlay(self.rates.scaled(factor))),
                None if self.fast.input.is_some() && self.fast.output.is_some() => Some(self.fast),
                None => None,
            },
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

#[derive(Serialize, Deserialize)]
struct Download {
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
            if download.fetched_at.date_naive().to_string().as_str() >= SNAPSHOT {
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
        let price = self.models.get(alias(&turn.model))?;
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
    match model {
        "gemini-4-neon-high" | "gemini-4-neon-xhigh" => "gemini-4-neon",
        "gemini-4-hydrogen-high" | "gemini-4-hydrogen-xhigh" => "gemini-4-hydrogen",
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
