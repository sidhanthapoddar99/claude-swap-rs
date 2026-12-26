//! The four kinds of token a request is billed by. The card, the chart, the
//! report and the JSON all split by this one list.

use serde::{Deserialize, Serialize};

use super::Tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    CacheRead,
    /// However long the cache keeps it.
    CacheWrite,
    /// What was sent and is not in the cache.
    Input,
    /// With the reasoning.
    Output,
}

impl TokenKind {
    /// In the order they are listed and stacked.
    pub const ALL: [TokenKind; 4] = [
        TokenKind::CacheRead,
        TokenKind::CacheWrite,
        TokenKind::Input,
        TokenKind::Output,
    ];

    pub fn name(self) -> &'static str {
        match self {
            TokenKind::CacheRead => "cache read",
            TokenKind::CacheWrite => "cache write",
            TokenKind::Input => "new input",
            TokenKind::Output => "output",
        }
    }
}

/// One value for each kind of token.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ByKind<T> {
    pub cache_read: T,
    pub cache_write: T,
    pub input: T,
    pub output: T,
}

impl<T: Copy> ByKind<T> {
    pub fn of(value: impl Fn(TokenKind) -> T) -> Self {
        Self {
            cache_read: value(TokenKind::CacheRead),
            cache_write: value(TokenKind::CacheWrite),
            input: value(TokenKind::Input),
            output: value(TokenKind::Output),
        }
    }

    pub fn get(&self, kind: TokenKind) -> T {
        match kind {
            TokenKind::CacheRead => self.cache_read,
            TokenKind::CacheWrite => self.cache_write,
            TokenKind::Input => self.input,
            TokenKind::Output => self.output,
        }
    }
}

impl ByKind<u64> {
    /// `None` when it is too large to count.
    pub fn total(&self) -> Option<u64> {
        TokenKind::ALL
            .iter()
            .try_fold(0u64, |sum, kind| sum.checked_add(self.get(*kind)))
    }

    pub fn checked_add(self, other: Self) -> Option<Self> {
        Some(Self {
            cache_read: self.cache_read.checked_add(other.cache_read)?,
            cache_write: self.cache_write.checked_add(other.cache_write)?,
            input: self.input.checked_add(other.input)?,
            output: self.output.checked_add(other.output)?,
        })
    }
}

impl Tokens {
    pub fn by_kind(self) -> ByKind<u64> {
        ByKind {
            cache_read: self.cache_read,
            cache_write: self.cache_write(),
            input: self.input,
            output: self.output,
        }
    }

    /// The tokens of one kind alone.
    pub fn only(self, kind: TokenKind) -> Self {
        let none = Self::default();
        match kind {
            TokenKind::CacheRead => Self {
                cache_read: self.cache_read,
                ..none
            },
            TokenKind::CacheWrite => Self {
                cache_read: 0,
                input: 0,
                output: 0,
                reasoning: 0,
                ..self
            },
            TokenKind::Input => Self {
                input: self.input,
                ..none
            },
            TokenKind::Output => Self {
                output: self.output,
                reasoning: self.reasoning,
                ..none
            },
        }
    }

    /// How much of what was sent came from the cache, in percent. `None` when
    /// nothing was sent.
    pub fn cache_pct(self) -> Option<f64> {
        let sent = self.prompt();
        (sent > 0).then_some(self.cache_read as f64 / sent as f64 * 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKENS: Tokens = Tokens {
        input: 10,
        output: 40,
        cache_read: 900,
        cache_write_5m: 1,
        cache_write_1h: 2,
        cache_write_30m: 3,
        cache_write_12h: 4,
        cache_write_unspecified: 80,
        reasoning: 30,
    };

    #[test]
    fn the_kinds_add_up_to_the_total_and_split_nothing_twice() {
        let kinds = TOKENS.by_kind();
        assert_eq!(kinds.total(), Some(TOKENS.total()));
        assert_eq!(kinds.cache_write, 90);
        let mut again = Tokens::default();
        for kind in TokenKind::ALL {
            assert_eq!(TOKENS.only(kind).total(), kinds.get(kind), "{kind:?}");
            again += TOKENS.only(kind);
        }
        assert_eq!(again, TOKENS);
    }

    #[test]
    fn the_cache_share_is_of_what_was_sent_and_unknown_when_nothing_was() {
        // 900 of 10 + 900 + 90; the output is not sent.
        assert_eq!(TOKENS.cache_pct(), Some(90.0));
        let output = Tokens {
            output: 5,
            ..Tokens::default()
        };
        assert_eq!(output.cache_pct(), None);
        let input = Tokens {
            input: 5,
            ..Tokens::default()
        };
        assert_eq!(input.cache_pct(), Some(0.0));
    }
}
