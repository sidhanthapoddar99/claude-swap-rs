//! `cswap usage prices`: which price each model has, from where and how old,
//! and which models have none.

use std::path::Path;

use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;

use super::{log, search, update, Book, Next, Source, State, SNAPSHOT};
use crate::model::{ago, until};
use crate::store::Registry;
use crate::text::{fit, fit_right, replace_controls, width, Paint};
use crate::{paths, usage::ledger};

#[derive(Serialize)]
struct Table {
    models: Vec<Row>,
    unknown: Vec<Unknown>,
    sources: Sources,
    /// Does cswap download prices on its own?
    automatic: bool,
    log: String,
}

/// US dollars per million tokens, at standard speed and for a short prompt.
#[derive(Serialize)]
struct Row {
    model: String,
    /// The name the price is listed under.
    listed_as: String,
    source: Source,
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
    /// Prompts over this many tokens cost more.
    long_context_after: Option<u64>,
}

#[derive(Serialize)]
struct Unknown {
    model: String,
    #[serde(flatten)]
    past: Option<search::Miss>,
    search: Word,
    /// `None` when it is due now or has stopped.
    next_search: Option<DateTime<Utc>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Word {
    Due,
    Waiting,
    Stopped,
}

#[derive(Serialize)]
struct Sources {
    bundled: String,
    litellm: Option<DateTime<Utc>>,
    #[serde(rename = "models.dev")]
    models_dev: Option<DateTime<Utc>>,
    /// The last read of models.dev, when it failed.
    failure: Option<search::Failure>,
    next_try: Option<DateTime<Utc>>,
}

impl Table {
    fn read(dir: &Path, used: &[String], all: bool, now: DateTime<Utc>) -> Self {
        let book = Book::load(dir);
        let state = State::load(dir);
        let mut names: Vec<&str> = used.iter().map(String::as_str).collect();
        if all {
            names.extend(book.ids());
        }
        names.sort_unstable();
        names.dedup();
        let models = names
            .into_iter()
            .filter_map(|model| Row::of(&book, model))
            .collect();
        let unknown = book
            .missing(used)
            .into_iter()
            .map(|model| Unknown::of(&state, model, now))
            .collect();
        Self {
            models,
            unknown,
            sources: Sources {
                bundled: SNAPSHOT.to_owned(),
                litellm: book.litellm,
                models_dev: book.models_dev.fetched_at,
                next_try: state.retry(now).and_then(time),
                failure: state.failure,
            },
            automatic: update::automatic(),
            log: paths::tilde(&log::path(dir)),
        }
    }

    fn print(&self, now: DateTime<Utc>, p: &Paint) {
        self.print_models(now, p);
        self.print_unknown(now, p);
        println!();
        for line in self.notes(now) {
            println!("{}", p.dim(&line));
        }
    }

    fn print_models(&self, now: DateTime<Utc>, p: &Paint) {
        if self.models.is_empty() {
            println!("No model used on this computer has a price yet.");
            return;
        }
        let name_w = self.models.iter().map(|m| width(&m.model)).max();
        let name_w = name_w.unwrap_or(0).clamp(5, 40);
        let line = |cells: [&str; 7]| {
            let [model, input, output, read, write, source, age] = cells;
            format!(
                "{}  {}  {}  {}  {}  {}  {age}",
                fit(model, name_w),
                fit_right(input, 7),
                fit_right(output, 7),
                fit_right(read, 10),
                fit_right(write, 11),
                fit(source, 10),
            )
        };
        let head = [
            "MODEL",
            "INPUT",
            "OUTPUT",
            "CACHE READ",
            "CACHE WRITE",
            "SOURCE",
            "AGE",
        ];
        println!("{}", p.dim(&line(head)));
        for m in &self.models {
            let mut age = self.sources.age(m.source, now);
            if m.listed_as != m.model {
                age.push_str(&format!(" · as {}", m.listed_as));
            }
            println!(
                "{}",
                line([
                    &m.model,
                    &dollars(m.input),
                    &dollars(m.output),
                    &dollars(m.cache_read),
                    &dollars(m.cache_write),
                    m.source.name(),
                    &age,
                ])
            );
        }
    }

    fn print_unknown(&self, now: DateTime<Utc>, p: &Paint) {
        if self.unknown.is_empty() {
            return;
        }
        println!("\n{}", p.bold("No price"));
        let name_w = self.unknown.iter().map(|u| width(&u.model)).max();
        for u in &self.unknown {
            let name = fit(&u.model, name_w.unwrap_or(0).min(40));
            println!("{name}  {}", u.text(self.automatic, now));
        }
    }

    fn notes(&self, now: DateTime<Utc>) -> Vec<String> {
        let mut notes = vec![
            "US dollars per million tokens, at standard speed. Long prompts and fast mode \
             can cost more."
                .to_owned(),
            format!("Price changes are logged in {}", self.log),
        ];
        if let Some(failure) = &self.sources.failure {
            let next = self.automatic.then_some(self.sources.next_try);
            notes.push(failed(failure, next, now));
        }
        if !self.automatic {
            notes.push("Automatic price downloads are off.".to_owned());
        }
        notes
    }
}

impl Row {
    fn of(book: &Book, model: &str) -> Option<Self> {
        let found = book.find(model)?;
        let rates = found.price.base.rates;
        Some(Self {
            model: model.to_owned(),
            listed_as: found.id.to_owned(),
            source: found.source,
            input: rates.input,
            output: rates.output,
            cache_read: rates.cache_read,
            cache_write: rates.write_short,
            long_context_after: found.price.long.keys().next().copied(),
        })
    }
}

impl Unknown {
    fn of(state: &State, model: String, now: DateTime<Utc>) -> Self {
        let next = state.next(&model, now);
        Self {
            past: state.unknown.get(&model).cloned(),
            model,
            search: match next {
                Next::Now => Word::Due,
                Next::At(_) => Word::Waiting,
                Next::Stopped => Word::Stopped,
            },
            next_search: time(next),
        }
    }

    fn text(&self, automatic: bool, now: DateTime<Utc>) -> String {
        let past = match &self.past {
            None => "not searched for yet".to_owned(),
            Some(m) if m.misses == 1 => {
                format!("not on models.dev, searched {}", ago(m.last_try, now))
            }
            Some(m) => format!(
                "not on models.dev in {} searches, the last {}",
                m.misses,
                ago(m.last_try, now)
            ),
        };
        if !automatic {
            return past;
        }
        let next = match (self.search, self.next_search) {
            (Word::Stopped, _) => {
                "no more searches; the weekly download still looks for it".to_owned()
            }
            (_, Some(at)) => format!("next search in {}", until(at, now)),
            (_, None) => "next search now".to_owned(),
        };
        format!("{past} · {next}")
    }
}

impl Sources {
    fn age(&self, source: Source, now: DateTime<Utc>) -> String {
        let fetched = match source {
            Source::Bundled => return self.bundled.clone(),
            Source::LiteLlm => self.litellm,
            Source::ModelsDev => self.models_dev,
        };
        fetched.map_or_else(|| "—".to_owned(), |at| ago(at, now))
    }
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Bundled => "bundled",
            Self::LiteLlm => "LiteLLM",
            Self::ModelsDev => "models.dev",
        }
    }
}

fn time(next: Next) -> Option<DateTime<Utc>> {
    match next {
        Next::At(at) => Some(at),
        Next::Now | Next::Stopped => None,
    }
}

/// `next` is when it is tried again: `None` for never, `Some(None)` for now.
fn failed(
    failure: &search::Failure,
    next: Option<Option<DateTime<Utc>>>,
    now: DateTime<Utc>,
) -> String {
    let next = match next {
        None => String::new(),
        Some(None) => " Next try now.".to_owned(),
        Some(Some(at)) => format!(" Next try in {}.", until(at, now)),
    };
    format!(
        "models.dev could not be read {}: {}.{next}",
        ago(failure.at, now),
        replace_controls(&failure.error)
    )
}

/// The line a report adds when the last read of models.dev failed.
pub fn failure_note(dir: &Path, now: DateTime<Utc>) -> Option<String> {
    let state = State::load(dir);
    let next = update::automatic().then(|| state.retry(now).and_then(time));
    Some(failed(state.failure.as_ref()?, next, now))
}

/// At least two decimals, and a third when it is needed: `4.00`, `0.075`.
fn dollars(rate: Option<f64>) -> String {
    let Some(rate) = rate else {
        return "—".to_owned();
    };
    let text = format!("{rate:.4}");
    let keep = text.trim_end_matches('0').len();
    text[..keep.max(text.len() - 2)].to_owned()
}

/// Show the prices of the models used here, or with `all` every one known.
/// False when a download asked for did not work.
pub fn command(refresh: bool, all: bool, json: bool) -> Result<bool> {
    let dir = paths::usage_dir();
    let used: Vec<String> = ledger::models(&dir, &Registry::load()?)?
        .into_iter()
        .collect();
    let mut ok = true;
    if refresh {
        for (_, result) in super::update(&dir, false, &used)?.sources() {
            if let Err(error) = result {
                eprintln!("cswap: {error:#}");
                ok = false;
            }
        }
    } else {
        super::maybe_update(&dir, &used);
    }
    let now = Utc::now();
    let table = Table::read(&dir, &used, all, now);
    if json {
        println!("{}", serde_json::to_string_pretty(&table)?);
    } else {
        table.print(now, &Paint::stdout());
    }
    Ok(ok)
}

#[cfg(test)]
mod tests {
    use super::super::models_dev::tests::{catalog, fixture};
    use super::*;
    use chrono::TimeDelta;

    fn start() -> DateTime<Utc> {
        "2026-12-14T00:00:00Z".parse().unwrap()
    }

    fn hours(h: i64) -> DateTime<Utc> {
        start() + TimeDelta::hours(h)
    }

    fn state(misses: u32, last_try: DateTime<Utc>, failure: Option<DateTime<Utc>>) -> State {
        let miss = search::Miss {
            first_miss: start(),
            misses,
            last_try,
        };
        State {
            failure: failure.map(|at| search::Failure {
                times: 4,
                at,
                error: "no network".into(),
            }),
            unknown: [("mystery-1".to_owned(), miss)].into(),
        }
    }

    #[test]
    fn the_table_shows_the_models_used_or_all_of_them() {
        let dir = tempfile::tempdir().unwrap();
        catalog(&fixture()).save(dir.path()).unwrap();
        state(1, start(), None).save(dir.path()).unwrap();
        let used = [
            "gemini-4-neon-high",
            "gpt-6.3-astra",
            "mystery-1",
            "unknown",
        ];
        let used = used.map(str::to_owned);
        let table = Table::read(dir.path(), &used, false, hours(1));
        let rows: Vec<_> = table
            .models
            .iter()
            .map(|m| (m.model.as_str(), m.listed_as.as_str(), m.source))
            .collect();
        assert_eq!(
            rows,
            [
                ("gemini-4-neon-high", "gemini-4-neon", Source::Bundled),
                ("gpt-6.3-astra", "gpt-6.3-astra", Source::ModelsDev),
            ]
        );
        assert_eq!(table.models[1].long_context_after, Some(272_000));
        assert_eq!(table.unknown.len(), 1);
        assert_eq!(table.unknown[0].next_search, Some(hours(3)));

        let all = Table::read(dir.path(), &used, true, hours(1));
        let count = |name: &str| all.models.iter().filter(|m| m.model == name).count();
        // One row each, also for a model on both lists and used here.
        for name in ["grok-4.7", "gemini-4-carbon", "gpt-6.3-astra"] {
            assert_eq!(count(name), 1, "{name}");
        }
        assert_eq!(all.unknown.len(), 1);
    }

    #[test]
    fn a_retry_past_the_last_day_shows_no_next_search() {
        let last_try = hours(5 * 24 + 22);
        for (failed, search, next) in [
            (hours(6 * 24 + 20), Word::Waiting, Some(hours(6 * 24 + 23))),
            (hours(6 * 24 + 22), Word::Stopped, None),
        ] {
            let state = state(8, last_try, Some(failed));
            let unknown = Unknown::of(&state, "mystery-1".into(), failed);
            assert_eq!((unknown.search, unknown.next_search), (search, next));
        }
    }

    #[test]
    fn the_text_says_what_happens_next_only_when_something_does() {
        let text = |state: &State, automatic: bool, now| {
            Unknown::of(state, "mystery-1".into(), now).text(automatic, now)
        };
        let twice = state(2, hours(3), None);
        let past = "not on models.dev in 2 searches, the last 2h ago";
        assert_eq!(text(&twice, false, hours(5)), past);
        assert_eq!(
            text(&twice, true, hours(5)),
            format!("{past} · next search in 4h 00m")
        );
        assert_eq!(
            text(&twice, true, hours(9)),
            "not on models.dev in 2 searches, the last 6h ago · next search now"
        );
        let stopped = text(&twice, true, hours(8 * 24));
        assert!(stopped.ends_with("the weekly download still looks for it"));
        // With the downloads off, no weekly one looks for it either.
        assert!(text(&twice, false, hours(8 * 24)).ends_with("the last 7d ago"));
        assert_eq!(
            text(&State::default(), true, start()),
            "not searched for yet · next search now"
        );
    }

    #[test]
    fn a_failure_is_one_clean_line() {
        let failure = search::Failure {
            times: 1,
            at: start(),
            error: "odd\n\x1b[31mtext".into(),
        };
        let text = |next| failed(&failure, next, hours(1));
        let what = "models.dev could not be read 1h ago: odd��[31mtext.";
        assert_eq!(text(None), what);
        assert_eq!(text(Some(None)), format!("{what} Next try now."));
        assert_eq!(
            text(Some(Some(hours(3)))),
            format!("{what} Next try in 2h 00m.")
        );
    }

    #[test]
    fn dollars_keep_two_decimals_and_show_small_parts() {
        for (rate, text) in [
            (None, "—"),
            (Some(0.0), "0.00"),
            (Some(4.0), "4.00"),
            (Some(0.5), "0.50"),
            (Some(0.075), "0.075"),
            (Some(0.0125), "0.0125"),
            (Some(150.0), "150.00"),
        ] {
            assert_eq!(dollars(rate), text);
        }
    }
}
