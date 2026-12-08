use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use super::{Amount, Totals};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Cycle {
    end: Option<DateTime<Utc>>,
    amount: Amount,
    models: BTreeMap<String, Amount>,
}

impl Cycle {
    pub(super) fn add(&mut self, model: &str, amount: &Amount) -> anyhow::Result<()> {
        self.amount.add(amount)?;
        self.models.entry(model.to_owned()).or_default().add(amount)
    }
}

/// Account totals cut at quota boundaries, using the same deduplicated,
/// attributed and priced requests as the local-day ledger.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CycleTotals {
    accounts: HashMap<String, BTreeMap<DateTime<Utc>, Cycle>>,
    through: DateTime<Utc>,
}

impl CycleTotals {
    pub fn new(through: DateTime<Utc>) -> Self {
        Self {
            through,
            ..Self::default()
        }
    }

    /// Track one of an account's non-overlapping cycles. Ends are exclusive.
    /// An open cycle includes requests through the time of the read.
    pub fn track(&mut self, account: &str, start: DateTime<Utc>, end: Option<DateTime<Utc>>) {
        if end.is_none_or(|end| start < end) {
            self.accounts.entry(account.to_owned()).or_default().insert(
                start,
                Cycle {
                    end,
                    amount: Amount::default(),
                    models: BTreeMap::new(),
                },
            );
        }
    }

    pub fn get(
        &self,
        account: &str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
    ) -> Option<Totals> {
        Some(self.get_cycle(account, start, end)?.amount.totals())
    }

    pub fn models(
        &self,
        account: &str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
    ) -> Option<Vec<(&str, Totals)>> {
        let cycle = self.get_cycle(account, start, end)?;
        let mut models: Vec<_> = cycle
            .models
            .iter()
            .map(|(name, value)| (name.as_str(), value.totals()))
            .collect();
        models.sort_unstable_by(|a, b| b.1.total_tokens.cmp(&a.1.total_tokens).then(a.0.cmp(b.0)));
        Some(models)
    }

    fn get_cycle(
        &self,
        account: &str,
        start: DateTime<Utc>,
        end: Option<DateTime<Utc>>,
    ) -> Option<&Cycle> {
        let cycle = self.accounts.get(account)?.get(&start)?;
        (cycle.end == end).then_some(cycle)
    }

    /// A later request through the same inventory can reuse the sums when
    /// both reads already include the newest timestamp in that inventory.
    pub(super) fn reuse(&mut self, cached: &Self, last_request: Option<DateTime<Utc>>) -> bool {
        let all_included = last_request.is_none_or(|last| self.through.min(cached.through) >= last);
        if !(all_included || self.through == cached.through)
            || self.accounts.len() != cached.accounts.len()
        {
            return false;
        }
        if !self.accounts.iter().all(|(account, cycles)| {
            cached.accounts.get(account).is_some_and(|old| {
                old.len() == cycles.len()
                    && cycles.iter().all(|(start, c)| {
                        old.get(start).is_some_and(|previous| c.end == previous.end)
                    })
            })
        }) {
            return false;
        }
        self.accounts.clone_from(&cached.accounts);
        true
    }

    pub(super) fn is_empty(&self) -> bool {
        self.accounts.is_empty()
    }

    pub(super) fn at(&mut self, account: &str, time: DateTime<Utc>) -> Option<&mut Cycle> {
        if time > self.through {
            return None;
        }
        let (_, cycle) = self
            .accounts
            .get_mut(account)?
            .range_mut(..=time)
            .next_back()?;
        cycle.end.is_none_or(|end| time < end).then_some(cycle)
    }
}

#[cfg(test)]
impl CycleTotals {
    /// Track a cycle with its totals set directly, for screens drawn from
    /// made-up data.
    pub fn set(
        &mut self,
        account: &str,
        start: DateTime<Utc>,
        tokens: crate::usage::tokens::Tokens,
        dollars: f64,
    ) {
        self.track(account, start, None);
        if let Some(cycle) = self
            .accounts
            .get_mut(account)
            .and_then(|c| c.get_mut(&start))
        {
            cycle.amount = Amount {
                tokens,
                priced: (dollars * super::PRICE_SCALE).round() as u64,
                unpriced: Default::default(),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{harness::Harness, store::Registry, testutil::Sandbox};
    use chrono::{Duration, Local, TimeZone};
    use serde_json::json;
    use std::fs;

    #[test]
    fn the_scanner_cuts_a_local_day_at_the_reset_on_cold_and_warm_loads() {
        let sandbox = Sandbox::new();
        let project = sandbox.native(Harness::Claude).join("projects/example");
        fs::create_dir_all(&project).unwrap();
        let start = Local
            .with_ymd_and_hms(2026, 6, 7, 12, 0, 0)
            .single()
            .unwrap()
            .to_utc();
        let before = start - Duration::seconds(1);
        let through = start + Duration::hours(1);
        let requests = [
            (before, 1000, "claude-opus-5-5"),
            (start, 50, "claude-opus-5-5"),
            (through, 25, "unpublished-model"),
            (through + Duration::seconds(1), 400, "claude-opus-5-5"),
        ];
        let transcript: String = requests
            .into_iter()
            .enumerate()
            .map(|(i, (time, count, model))| {
                let record = json!({
                    "type": "assistant",
                    "timestamp": time,
                    "sessionId": "example",
                    "message": {
                        "id": i.to_string(),
                        "model": model,
                        "usage": { "output_tokens": count }
                    }
                });
                format!("{record}\n")
            })
            .collect();
        fs::write(project.join("example.jsonl"), transcript).unwrap();
        let registry = Registry::load().unwrap();
        let usage = sandbox.root().join("ledger");
        let prior = start - Duration::hours(3);
        for _ in 0..2 {
            let mut cycles = CycleTotals::new(through);
            cycles.track("claude-0", prior, Some(start));
            cycles.track("claude-0", start, None);
            let (days, skipped) = super::super::entries(&usage, &registry, &mut cycles).unwrap();
            assert_eq!(skipped, 0);
            assert_eq!(
                days.iter().map(|e| e.totals.total_tokens).sum::<u64>(),
                1475
            );
            let closed = cycles.get("claude-0", prior, Some(start)).unwrap();
            let open = cycles.get("claude-0", start, None).unwrap();
            assert_eq!(closed.total_tokens, 1000);
            assert_eq!(open.total_tokens, 75);
            assert_eq!(open.dollars, None);
            assert_eq!(open.priced_dollars, 0.001);
            let models = cycles.models("claude-0", start, None).unwrap();
            assert_eq!(
                models
                    .iter()
                    .map(|(name, amount)| (*name, amount.total_tokens))
                    .collect::<Vec<_>>(),
                [("claude-opus-5-5", 50), ("unpublished-model", 25)]
            );
            assert_eq!(models[0].1.dollars, Some(0.001));
            assert_eq!(models[1].1.dollars, None);
            assert!(cycles.get("claude-1", start, None).is_none());
        }
        // The cached query ended before a request in the ledger. Changing
        // its 'through' time must make that request eligible on a warm read.
        let mut later = CycleTotals::new(through + Duration::seconds(2));
        later.track("claude-0", prior, Some(start));
        later.track("claude-0", start, None);
        super::super::entries(&usage, &registry, &mut later).unwrap();
        assert_eq!(
            later.models("claude-0", start, None).unwrap()[0]
                .1
                .total_tokens,
            450
        );
    }
}
