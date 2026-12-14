//! Turn the model name an agent logs into the name a price list uses.

/// The providers whose models the agents run, as models.dev names them.
pub const PROVIDERS: [&str; 4] = ["anthropic", "openai", "google", "xai"];

/// What an agent logs when it does not say which model ran.
pub const NOT_RECORDED: &str = "unknown";

/// Reasoning efforts Antigravity adds to a name. They change how much a
/// model writes, not its price per token. `max` is left out: in
/// `gpt-5.1-codex-max` it is another model.
const EFFORTS: [&str; 5] = ["minimal", "low", "medium", "high", "xhigh"];

/// Whose model this is, when the name says so.
pub fn provider(model: &str) -> Option<&'static str> {
    const FIRST_WORDS: [(&str, &str); 8] = [
        ("claude", "anthropic"),
        ("gpt", "openai"),
        ("o1", "openai"),
        ("o3", "openai"),
        ("o4", "openai"),
        ("gemini", "google"),
        ("gemma", "google"),
        ("grok", "xai"),
    ];
    let first = model.split('-').next()?;
    FIRST_WORDS
        .into_iter()
        .find_map(|(word, provider)| (first == word).then_some(provider))
}

/// The names to look up for `model`, the exact one first. Each next one has
/// one more known ending taken off, so a name never turns into that of
/// another model.
pub fn candidates(model: &str) -> impl Iterator<Item = &str> {
    std::iter::successors(Some(model), |name| shorter(name))
}

fn shorter(model: &str) -> Option<&str> {
    // Claude Code's mark for the one-million-token context.
    if let Some(base) = model.strip_suffix("[1m]") {
        return Some(base);
    }
    let (base, end) = model.rsplit_once('-')?;
    let known = EFFORTS.contains(&end)
        // Anthropic's dated name of the same model. OpenAI's dates
        // (2024-05-13) stay: gpt-4o was priced differently from its first
        // dated version.
        || (model.starts_with("claude-") && end.len() == 8 && end.bytes().all(|b| b.is_ascii_digit()))
        || matches!(model, "grok-4.7-latest" | "grok-4.6-latest" | "grok-4.5-latest");
    known.then_some(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_lose_only_known_endings() {
        for (model, wanted) in [
            ("claude-opus-5-5", &["claude-opus-5-5"][..]),
            (
                "claude-opus-5-5[1m]",
                &["claude-opus-5-5[1m]", "claude-opus-5-5"],
            ),
            (
                "claude-opus-5-5-high",
                &["claude-opus-5-5-high", "claude-opus-5-5"],
            ),
            (
                "claude-haiku-4-5-20251001-low[1m]",
                &[
                    "claude-haiku-4-5-20251001-low[1m]",
                    "claude-haiku-4-5-20251001-low",
                    "claude-haiku-4-5-20251001",
                    "claude-haiku-4-5",
                ],
            ),
            ("gpt-6.3-astra", &["gpt-6.3-astra"]),
            ("gpt-5.1-codex-max", &["gpt-5.1-codex-max"]),
            ("gpt-4o-2024-05-13", &["gpt-4o-2024-05-13"]),
            (
                "gemini-4-neon-xhigh",
                &["gemini-4-neon-xhigh", "gemini-4-neon"],
            ),
            ("gemini-4-neon-turbo", &["gemini-4-neon-turbo"]),
            (
                "gemini-4-hydrogen-tiered-high",
                &["gemini-4-hydrogen-tiered-high", "gemini-4-hydrogen-tiered"],
            ),
            ("grok-4.7", &["grok-4.7"]),
            ("grok-4.7-latest", &["grok-4.7-latest", "grok-4.7"]),
            ("grok-4.7-build", &["grok-4.7-build"]),
            ("grok-4.20-0309", &["grok-4.20-0309"]),
        ] {
            assert_eq!(candidates(model).collect::<Vec<_>>(), wanted, "{model}");
        }
    }

    #[test]
    fn the_provider_comes_from_the_start_of_the_name() {
        for (model, wanted) in [
            ("claude-opus-5-5-high", Some("anthropic")),
            ("gpt-6.3-astra", Some("openai")),
            ("o3-pro", Some("openai")),
            ("o3", Some("openai")),
            ("o10-mini", None),
            ("o3x", None),
            ("gemini-4-neon-high", Some("google")),
            ("grok-4.7", Some("xai")),
            ("composer-2.5", None),
            ("unknown", None),
        ] {
            assert_eq!(provider(model), wanted, "{model}");
        }
    }
}
