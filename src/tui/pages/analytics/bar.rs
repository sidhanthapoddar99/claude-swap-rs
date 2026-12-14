//! The filter bar under the tabs, the same on every one of them: the time
//! filters by name, what the averages are over, and what time is shown. On a
//! cycle its chip says which one: `cycle · 3–10 Dec`.

use ratatui::layout::Rect;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;
use ratatui::Frame;

use super::filter::{self, Choice, Per};
use super::{Scope, Tab};
use crate::tui::app::{Action, App};
use crate::tui::widgets::{line_width, width, Hits};

/// The width `choices` takes for a key and its items.
fn choices_w(key: &str, items: &[&str]) -> u16 {
    (width(key) + 1 + items.iter().map(|i| width(i) + 2).sum::<usize>()) as u16
}

/// `owner` is the name of the account the filter's cycle is of, where the tabs
/// show every account together.
pub fn draw(
    f: &mut Frame,
    area: Rect,
    app: &App,
    hits: &mut Hits,
    scope: &Scope,
    span: &Result<filter::Span, String>,
    owner: Option<&str>,
) {
    let state = &app.analytics;
    let view = state.view_for(scope.key());
    let end = area.x + area.width;
    let mut x = area.x + 1;
    let parts = fit(&Parts::of(app, scope, span, owner), end.saturating_sub(x));
    if let Some(cycle) = &parts.cycle {
        x += super::choices(
            f,
            (x, area.y),
            app,
            hits,
            "r",
            &words(cycle),
            Some(Choice::of(view).index()),
            Action::AnalyticsFilter,
        );
    }
    if parts.per {
        x += 2;
        super::choices(
            f,
            (x, area.y),
            app,
            hits,
            "w",
            &pers(),
            Some(state.per.index()),
            Action::AnalyticsPer,
        );
    }
    // At the right, how far from now it is.
    if let Some(note) = parts.note {
        let line = note_line(app, &note);
        let w = line_width(&line) as u16;
        let rect = Rect::new(end - w, area.y, w, 1);
        f.render_widget(Paragraph::new(line), rect);
        hits.add(rect, Action::AnalyticsNow);
    }
}

/// The chips, the last of them saying `cycle`.
fn words(cycle: &str) -> Vec<&str> {
    Choice::ALL
        .iter()
        .map(|c| match c {
            Choice::Cycle => cycle,
            c => c.word(),
        })
        .collect()
}

fn pers() -> Vec<&'static str> {
    Per::ALL.iter().map(|p| p.word()).collect()
}

/// The note at the right: what is shown, and the way back to now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Note {
    says: String,
    /// What follows the `End` key.
    back: &'static str,
}

fn note_line(app: &App, note: &Note) -> Line<'static> {
    let t = &app.theme;
    Line::from(vec![
        Span::styled(note.says.clone(), t.s(t.warn())),
        Span::styled("End", t.s_accent()),
        Span::styled(note.back, t.s_dim()),
    ])
}

/// What the bar can say.
struct Parts {
    /// The cycle chip, in groups from the one that says most: the bar gives up
    /// everything else before it goes on to the next group. In a group the
    /// longest comes first.
    cycle: Vec<Vec<String>>,
    /// The note at the right, the longest first. Empty when there is none.
    notes: Vec<Note>,
    /// Say the note in any case: nothing else tells that this is not now.
    must_note: bool,
    per: bool,
}

/// The form of each part that is shown. No chips at all only where the page
/// is too narrow for the shortest of them.
#[derive(Debug, Default)]
struct Shown {
    cycle: Option<String>,
    note: Option<Note>,
    per: bool,
}

/// The longest an account's name is on a chip with no room for it whole.
const NAME_SHORT: usize = 8;

/// What the cycle chip can say: the account where every one is shown, and the
/// dates. They are one chip's, so they never stand without its name.
fn cycle_words(owner: Option<&str>, dates: &str) -> Vec<Vec<String>> {
    let word = Choice::Cycle.word();
    let tight = dates.replace(" – ", "–");
    let with = |name: &str, dates: &str| match name {
        "" => format!("{word} · {dates}"),
        name => format!("{word} · {name} {dates}"),
    };
    let name = owner.unwrap_or_default();
    let mut out = vec![vec![with(name, dates), with(name, &tight)]];
    if width(name) > NAME_SHORT {
        let name = crate::tui::widgets::truncate(name, NAME_SHORT);
        out.push(vec![with(&name, &tight)]);
    }
    if !name.is_empty() {
        out.push(vec![with("", &tight)]);
    }
    out.push(vec![word.to_string()]);
    out
}

impl Parts {
    fn of(
        app: &App,
        scope: &Scope,
        span: &Result<filter::Span, String>,
        owner: Option<&str>,
    ) -> Parts {
        let on_cycle = app.analytics.on_cycle(scope.key());
        let cycle = match span {
            Ok(span) if on_cycle => cycle_words(owner, &span.cycle_dates()),
            _ => vec![vec![Choice::Cycle.word().to_string()]],
        };
        let back = span.as_ref().is_ok_and(|s| !s.live);
        let mut notes = Vec::new();
        if back {
            let note = |says: String, back| Note { says, back };
            // The cycle chip has the dates already.
            if !on_cycle {
                let dates = span.as_ref().map(filter::Span::dates).unwrap_or_default();
                notes.push(note(format!("{dates} · not now · "), " back to now"));
            }
            notes.push(note("not now · ".to_string(), " back to now"));
            notes.push(note(String::new(), " back to now"));
            notes.push(note(String::new(), " → now"));
        }
        Parts {
            cycle,
            notes,
            must_note: back && !on_cycle,
            per: app.analytics.tab != Tab::Usage,
        }
    }
}

/// The parts that fit in `w` cells. The day or week choice goes first, since
/// `w` still turns it; then the way back to now beside a cycle, whose dates
/// say it is past; then what the cycle chip says. The chips go last.
fn fit(parts: &Parts, w: u16) -> Shown {
    let mut pers = vec![parts.per];
    if parts.per {
        pers.push(false);
    }
    let mut notes: Vec<Vec<Option<&Note>>> = vec![parts.notes.iter().map(Some).collect()];
    if !parts.must_note {
        notes.push(vec![None]);
    }
    for group in &parts.cycle {
        for per in &pers {
            for notes in &notes {
                for cycle in group {
                    for note in notes {
                        if needs(cycle, *note, *per) <= w {
                            return Shown {
                                cycle: Some(cycle.clone()),
                                note: note.cloned(),
                                per: *per,
                            };
                        }
                    }
                }
            }
        }
    }
    let bare = Choice::Cycle.word();
    Shown {
        cycle: (needs(bare, None, false) <= w).then(|| bare.to_string()),
        ..Shown::default()
    }
}

/// The cells the bar takes with these parts.
fn needs(cycle: &str, note: Option<&Note>, per: bool) -> u16 {
    let per = if per { 2 + choices_w("w", &pers()) } else { 0 };
    let note = note.map_or(0, |n| 2 + width(&n.says) + width("End") + width(n.back));
    choices_w("r", &words(cycle)) + per + note as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(cycle: Option<(Option<&str>, &str)>, back: bool) -> Parts {
        let note = |says: &str, back| Note {
            says: says.to_string(),
            back,
        };
        Parts {
            cycle: cycle.map_or(vec![vec!["cycle".to_string()]], |(owner, dates)| {
                cycle_words(owner, dates)
            }),
            notes: if back {
                vec![note("not now · ", " back to now"), note("", " → now")]
            } else {
                Vec::new()
            },
            must_note: back && cycle.is_none(),
            per: true,
        }
    }

    #[test]
    fn the_chips_outlast_the_day_or_week_choice() {
        // 84 and 100 columns leave 56 and 72 cells.
        for w in [56, 72, 92, 170] {
            for back in [false, true] {
                let s = fit(&parts(None, back), w);
                assert_eq!(s.cycle.as_deref(), Some("cycle"), "{w} {back}: {s:?}");
                // A window moved back always has its way to now.
                assert_eq!(s.note.is_some(), back, "{w}: {s:?}");
            }
            for owner in [None, Some("work")] {
                for dates in ["3–10 Dec", "24 Nov – 11 Dec"] {
                    let s = fit(&parts(Some((owner, dates)), true), w);
                    let said = s.cycle.clone().unwrap();
                    let tight = dates.replace(" – ", "–");
                    assert!(
                        said.contains(dates) || said.contains(&tight),
                        "{w} {owner:?}: {s:?}"
                    );
                    assert!(said.contains(owner.unwrap_or("")), "{w}: {s:?}");
                }
            }
        }
        assert!(!fit(&parts(None, true), 56).per);
        assert!(fit(&parts(Some((Some("work"), "3–10 Dec")), true), 170).per);
    }

    #[test]
    fn a_long_name_is_cut_before_the_dates_go() {
        let long = parts(Some((Some("a-very-long-name"), "24 Nov – 1 Dec")), true);
        let said = |w| fit(&long, w).cycle.unwrap();
        assert_eq!(said(170), "cycle · a-very-long-name 24 Nov – 1 Dec");
        assert!(said(60).starts_with("cycle · a-very-"), "{}", said(60));
        assert!(said(60).ends_with(" 24 Nov–1 Dec"), "{}", said(60));
        assert_eq!(said(52), "cycle · 24 Nov–1 Dec");
        assert_eq!(said(40), "cycle");
        assert!(fit(&long, 20).cycle.is_none());
    }
}
