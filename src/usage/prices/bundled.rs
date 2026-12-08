//! December 8, 2026 list prices from the vendor pages in the pricing research.
//! https://platform.claude.com/docs/en/about-claude/pricing
//! https://developers.openai.com/api/docs/pricing
//! https://aistudio.google.com/docs/pricing
//! https://docs.grok.com/developers/pricing
//! https://docs.grok.com/build/agents-window/models-and-pricing

use std::collections::BTreeMap;

use super::{Price, Rates, Tier};

fn rates(input: f64, output: f64, read: Option<f64>) -> Rates {
    Rates {
        input: Some(input),
        output: Some(output),
        cache_read: read,
        ..Rates::default()
    }
}

fn with_writes(mut rates: Rates, short: f64, long: f64) -> Rates {
    rates.write_short = Some(short);
    rates.write_long = Some(long);
    rates
}

fn tier(rates: Rates, fast_multiplier: Option<f64>) -> Tier {
    Tier {
        rates,
        fast_multiplier,
        ..Tier::default()
    }
}

fn base(rates: Rates, fast: Option<f64>) -> Price {
    Price {
        base: tier(rates, fast),
        ..Price::default()
    }
}

fn long(mut price: Price, after: u64, tier: Tier) -> Price {
    price.long.insert(after, tier);
    price
}

fn claude(input: f64, output: f64, read: f64, fast: Option<f64>) -> Price {
    base(
        with_writes(rates(input, output, Some(read)), input * 1.25, input * 2.0),
        fast,
    )
}

fn codex(input: f64, output: f64, read: f64, long_output: Option<f64>) -> Price {
    let fast = Some(2.0);
    let price = base(
        with_writes(rates(input, output, Some(read)), input * 1.25, input * 2.0),
        fast,
    );
    match long_output {
        Some(output) => long(
            price,
            272_000,
            tier(
                with_writes(
                    rates(input * 2.0, output, Some(read * 2.0)),
                    input * 2.5,
                    input * 4.0,
                ),
                fast,
            ),
        ),
        None => price,
    }
}

fn with_ultrafast(mut price: Price, multiplier: f64) -> Price {
    price.base.ultrafast = price.base.rates.scaled(multiplier);
    for tier in price.long.values_mut() {
        tier.ultrafast = tier.rates.scaled(multiplier);
    }
    price
}

fn grok(input: f64, output: f64, read: f64, after: u64, fast_long: Option<f64>) -> Price {
    long(
        base(rates(input, output, Some(read)), fast_long.map(|_| 2.0)),
        after,
        tier(
            rates(input * 2.0, output * 2.0, Some(read * 2.0)),
            fast_long,
        ),
    )
}

pub(super) fn models() -> BTreeMap<String, Price> {
    let haiku = claude(0.10, 0.50, 0.01, None);
    let long_haiku = tier(haiku.base.rates.scaled(5.0), None);
    let mut composer = base(rates(0.50, 2.50, Some(0.20)), None);
    composer.base.fast = rates(3.0, 15.0, Some(0.50));
    let mut grok_45 = grok(2.0, 6.0, 0.30, 199_999, None);
    grok_45.base.fast = rates(4.0, 18.0, Some(1.0));
    [
        ("claude-fable-5-2", claude(8.0, 40.0, 0.20, Some(2.0))),
        ("claude-opus-5-5", claude(4.0, 20.0, 0.20, Some(2.0))),
        ("claude-sonnet-5-5", claude(2.0, 10.0, 0.10, None)),
        ("claude-haiku-5-5", long(haiku, 100_000, long_haiku)),
        // The 6.2 promotion was in effect on the snapshot date.
        (
            "gpt-6.2-sol",
            with_ultrafast(codex(2.0, 10.0, 0.10, Some(15.0)), 3.0),
        ),
        (
            "gpt-6.2-astra",
            with_ultrafast(codex(8.0, 40.0, 0.40, Some(60.0)), 3.0),
        ),
        (
            "gpt-6-astra",
            with_ultrafast(codex(10.0, 50.0, 1.0, Some(75.0)), 6.0),
        ),
        (
            "gpt-6.1-sol",
            with_ultrafast(codex(2.0, 10.0, 0.10, Some(15.0)), 6.0),
        ),
        ("gpt-6.1-terra", codex(1.0, 5.0, 0.05, Some(7.5))),
        ("gpt-6-sol", codex(2.0, 10.0, 0.20, Some(15.0))),
        ("gpt-6-luna", codex(0.10, 0.50, 0.01, Some(0.75))),
        ("gpt-5.6-luna", codex(0.20, 1.20, 0.02, Some(1.80))),
        ("gpt-5.6-sol", {
            let mut price = codex(5.0, 30.0, 0.50, Some(45.0));
            price.base.rates.write_long = Some(12.50);
            price.long.get_mut(&272_000).unwrap().rates.write_long = Some(25.0);
            price
        }),
        ("gpt-5.6-terra", codex(2.0, 12.0, 0.20, Some(18.0))),
        (
            "gpt-5.3-codex",
            base(rates(1.75, 14.0, Some(0.175)), Some(2.0)),
        ),
        (
            // Google's December 2026 introductory API list price.
            "gemini-3.8-flash",
            base(rates(0.75, 3.75, Some(0.075)), Some(1.8)),
        ),
        (
            "gemini-4-neon",
            base(rates(3.0, 15.0, Some(0.15)), Some(1.8)),
        ),
        (
            // The same December introductory standard rates as Flash 3.8.
            "gemini-3.6-flash",
            base(rates(0.75, 3.75, Some(0.075)), None),
        ),
        (
            "gemini-4-hydrogen",
            base(rates(1.50, 7.50, Some(0.075)), Some(1.8)),
        ),
        ("grok-4.7", grok(2.0, 6.0, 0.50, 199_999, Some(1.5))),
        ("grok-4.7-build", grok(2.0, 6.0, 0.50, 256_000, Some(1.5))),
        ("grok-4.6", grok(2.0, 6.0, 0.50, 199_999, Some(1.0))),
        ("grok-4.5", grok_45),
        ("composer-2.5", composer),
        ("grok-build-0.1", base(rates(1.0, 2.0, None), None)),
        ("grok-4.3", grok(1.25, 2.50, 0.20, 199_999, None)),
        ("grok-4.20-0309", grok(1.25, 2.50, 0.20, 199_999, None)),
        (
            "grok-4.20-0309-reasoning",
            grok(1.25, 2.50, 0.20, 199_999, None),
        ),
        (
            "grok-4.20-0309-non-reasoning",
            grok(1.25, 2.50, 0.20, 199_999, None),
        ),
        // LiteLLM's direct xAI catalog supplies these legacy SKUs.
        ("grok-build-latest", grok(2.0, 6.0, 0.30, 199_999, None)),
        ("grok-code-fast-1", grok(1.0, 2.0, 0.20, 199_999, None)),
    ]
    .into_iter()
    .map(|(id, price)| (id.to_owned(), price))
    .collect()
}
