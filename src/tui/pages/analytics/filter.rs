//! The page's one time filter. [`super::State`] holds a single [`View`], and
//! every tab turns it into the same [`Span`] of time, so a choice made on one
//! tab holds on all of them. Moving the window back through time lives here
//! too, with how far it may go, and how a span is cut into bars or averaged.

use chrono::{DateTime, Datelike, Duration, Months, NaiveDate, Utc};

use super::data::{CycleRow, Listed, Sum};
use super::fmt;

/// How long a stretch of time the tabs show.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Filter {
    /// One local day, midnight to midnight.
    Day,
    Week,
    #[default]
    Month,
    Quarter,
    All,
    /// The pick's latest cycle, which is the one going on now.
    LatestCycle,
    /// One cycle picked from the table.
    Cycle(CycleRef),
}

/// A picked cycle, by account and start: a place in the table would point at
/// another cycle once the next reset adds one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleRef {
    pub account: String,
    pub start: DateTime<Utc>,
}

/// The filter, and how many days before now its window ends.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct View {
    pub filter: Filter,
    pub back: i64,
}

impl View {
    /// Is it a cycle, and not a window of days?
    pub fn is_cycle(&self) -> bool {
        matches!(self.filter, Filter::LatestCycle | Filter::Cycle(_))
    }
}

/// The latest cycle, where a picked one is not the account's shown.
pub static LATEST: View = View {
    filter: Filter::LatestCycle,
    back: 0,
};

/// The filters offered by name, the same for every pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Day,
    Week,
    Month,
    Quarter,
    All,
    Cycle,
}

impl Choice {
    pub const ALL: [Choice; 6] = [
        Choice::Day,
        Choice::Week,
        Choice::Month,
        Choice::Quarter,
        Choice::All,
        Choice::Cycle,
    ];

    /// `24hr` is one local day, midnight to midnight: the ledger has whole
    /// days only, and every tab shows the same time.
    pub fn word(self) -> &'static str {
        match self {
            Choice::Day => "24hr",
            Choice::Week => "7d",
            Choice::Month => "30d",
            Choice::Quarter => "3mo",
            Choice::All => "all",
            Choice::Cycle => "cycle",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn next(self) -> Choice {
        Choice::ALL[(self.index() + 1) % Choice::ALL.len()]
    }

    pub fn view(self) -> View {
        let filter = match self {
            Choice::Day => Filter::Day,
            Choice::Week => Filter::Week,
            Choice::Month => Filter::Month,
            Choice::Quarter => Filter::Quarter,
            Choice::All => Filter::All,
            Choice::Cycle => Filter::LatestCycle,
        };
        View { filter, back: 0 }
    }

    /// The choice a view is, wherever its window has moved to and whichever
    /// cycle it is on.
    pub fn of(view: &View) -> Choice {
        match view.filter {
            Filter::Day => Choice::Day,
            Filter::Week => Choice::Week,
            Filter::Month => Choice::Month,
            Filter::Quarter => Choice::Quarter,
            Filter::All => Choice::All,
            Filter::LatestCycle | Filter::Cycle(_) => Choice::Cycle,
        }
    }
}

/// What a view is resolved against: the pick's data and the clock.
pub struct Ctx<'a> {
    pub now: DateTime<Utc>,
    /// The local day the data was read on: the last day of every live window.
    pub today: NaiveDate,
    /// The first day the tab has anything for.
    pub oldest: Option<NaiveDate>,
    /// The picked account, the cycles of the table, newest first, and the
    /// account's next reset.
    pub account: Option<String>,
    pub cycles: Vec<Listed<'a>>,
    pub deadline: Option<DateTime<Utc>>,
}

/// The stretch of time every tab shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    /// The edges of a chart. A live one can end after now: at midnight, or
    /// far enough on to show where the pace leads.
    pub from: DateTime<Utc>,
    pub to: DateTime<Utc>,
    /// The local days it touches, both included, none after today.
    pub first: NaiveDate,
    pub last: NaiveDate,
    /// It reaches now.
    pub live: bool,
    /// It is a cycle: its first and last day are only partly in it.
    pub cycle: bool,
    /// `last 30 days`; a window moved back has only its dates.
    name: Option<&'static str>,
    today: NaiveDate,
}

impl Span {
    pub fn days(&self) -> i64 {
        (self.last - self.first).num_days() + 1
    }

    /// `1–7 Dec`, or `Fri 12 Dec` for one day.
    pub fn dates(&self) -> String {
        let far = self.last.year() != self.today.year();
        match (self.first == self.last, far) {
            (true, false) => fmt::weekday(self.last),
            (true, true) => format!("{} {}", fmt::weekday(self.last), self.last.year()),
            (false, true) if self.first.year() == self.last.year() => {
                format!("{} {}", fmt::days(self.first, self.last), self.last.year())
            }
            // Under a year that ends in this one: its dates are clear without
            // their years, which would take the room of what stands beside.
            (false, false) if (self.last - self.first).num_days() < 365 => {
                fmt::days_bare(self.first, self.last)
            }
            _ => fmt::days(self.first, self.last),
        }
    }

    /// The dates of a cycle as the table has them: `3–10 Dec`, or
    /// `10 Dec–now` for one in progress.
    pub fn cycle_dates(&self) -> String {
        if self.live {
            format!("{}–now", fmt::day(self.first))
        } else {
            self.dates()
        }
    }

    /// `last 30 days · 15 Nov – 14 Dec`, or the dates alone when moved back.
    pub fn title(&self) -> String {
        match self.name {
            Some(name) => format!("{name} · {}", self.dates()),
            None if self.cycle => format!("cycle {}", self.dates()),
            None => self.dates(),
        }
    }

    /// Its name alone, for a narrow place.
    pub fn short(&self) -> String {
        match self.name {
            Some(name) => name.to_string(),
            None => self.dates(),
        }
    }

    /// The dates for a tab that counts by the day: a cycle starts and ends
    /// within a day, and the ledger has only whole ones.
    pub fn whole_days(&self) -> String {
        if self.cycle {
            format!("{}, whole days", self.dates())
        } else {
            self.dates()
        }
    }
}

/// How many days the window covers, `None` for those with no fixed length.
fn length(filter: &Filter, last: NaiveDate) -> Option<i64> {
    match filter {
        Filter::Day => Some(1),
        Filter::Week => Some(7),
        Filter::Month => Some(30),
        Filter::Quarter => {
            let next = last + Duration::days(1);
            let first = next.checked_sub_months(Months::new(3))?;
            Some((next - first).num_days())
        }
        Filter::All | Filter::LatestCycle | Filter::Cycle(_) => None,
    }
}

/// The same cycle after a new read of the data: its start can move by a few
/// minutes when a better reading of the reset comes in.
const SAME_START: Duration = Duration::hours(1);

/// Where a picked cycle sits in the table now.
fn position(cycles: &[Listed], of: &CycleRef) -> Option<usize> {
    cycles
        .iter()
        .enumerate()
        .filter(|(_, l)| l.account == of.account)
        .map(|(i, l)| (i, (l.row.start - of.start).abs()))
        .filter(|(_, off)| *off <= SAME_START)
        .min_by_key(|(_, off)| *off)
        .map(|(i, _)| i)
}

/// The latest cycle: the newest in progress, or with none in progress the
/// newest there is.
fn latest(cycles: &[Listed]) -> Option<usize> {
    cycles
        .iter()
        .position(|l| l.row.end.is_none())
        .or(if cycles.is_empty() { None } else { Some(0) })
}

/// Where the view's cycle sits in the table, when it is one and is there.
pub fn cycle_index(view: &View, cycles: &[Listed]) -> Option<usize> {
    match &view.filter {
        Filter::LatestCycle => latest(cycles),
        Filter::Cycle(c) => position(cycles, c),
        _ => None,
    }
}

/// The view of row `i` of the table.
pub fn cycle_view(cycles: &[Listed], i: usize) -> Option<View> {
    let l = cycles.get(i)?;
    Some(View {
        filter: Filter::Cycle(CycleRef {
            account: l.account.to_string(),
            start: l.row.start,
        }),
        back: 0,
    })
}

/// The view `older` cycles before the view's own, of the same account: in a
/// table of every account, the row below is another one's. Back at the latest
/// cycle it is that filter again, which moves on with the next reset.
fn shift_cycle(view: &View, older: i64, cycles: &[Listed]) -> Option<View> {
    let at = cycle_index(view, cycles)?;
    let own: Vec<usize> = (0..cycles.len())
        .filter(|i| cycles[*i].account == cycles[at].account)
        .collect();
    let from = own.iter().position(|i| *i == at)? as i64;
    let to = from.saturating_add(older).clamp(0, own.len() as i64 - 1) as usize;
    if own[to] == at {
        None
    } else if Some(own[to]) == latest(cycles) {
        Some(LATEST.clone())
    } else {
        cycle_view(cycles, own[to])
    }
}

/// The local days a cycle touches, both included: one that ends at midnight
/// has none of the next day, and one in progress runs to `today`.
pub fn cycle_days(row: &CycleRow, today: NaiveDate) -> (NaiveDate, NaiveDate) {
    let first = fmt::local_day(row.start).min(today);
    let last = match row.end {
        Some(end) => fmt::local_day(end - Duration::seconds(1)),
        None => today,
    };
    (first, last.max(first))
}

/// The time a view covers, or why that is not known.
pub fn resolve(view: &View, ctx: &Ctx) -> Result<Span, String> {
    let span = |from, to, first, last, live, name| Span {
        from,
        to,
        first,
        last,
        live,
        cycle: false,
        name,
        today: ctx.today,
    };
    if let Some(i) = cycle_index(view, &ctx.cycles) {
        let row = ctx.cycles[i].row;
        let (first, last) = cycle_days(row, ctx.today);
        return Ok(match row.end {
            Some(end) => Span {
                cycle: true,
                ..span(row.start, end, first, last, false, None)
            },
            None => Span {
                cycle: true,
                ..span(
                    row.start,
                    // On to the reset, but early in a cycle no further ahead
                    // than leaves what there is a third of the chart.
                    ahead(row.start, 2, 1, ctx),
                    first,
                    last,
                    true,
                    // Every account together has a cycle each: the dates say
                    // which one this is.
                    ctx.account.as_ref().map(|_| "this cycle"),
                )
            },
        });
    }
    let days = |last: NaiveDate, n: i64, name| {
        let first = last - Duration::days(n - 1);
        let live = last >= ctx.today;
        let from = fmt::midnight(first);
        let to = if live && n > 1 {
            // Never more than half as far ahead as it looks back.
            ahead(from, 1, 2, ctx)
        } else {
            fmt::midnight(last + Duration::days(1))
        };
        span(from, to, first, last, live, name)
    };
    let last = ctx.today - Duration::days(view.back.max(0));
    if let Some(n) = length(&view.filter, last) {
        let name = match (&view.filter, view.back) {
            (Filter::Day, 0) => Some("today"),
            (Filter::Day, 1) => Some("yesterday"),
            (Filter::Week, 0) => Some("last 7 days"),
            (Filter::Month, 0) => Some("last 30 days"),
            (Filter::Quarter, 0) => Some("last 3 months"),
            _ => None,
        };
        return Ok(days(last, n, name));
    }
    match view.filter {
        Filter::LatestCycle => Err("No cycles recorded yet".to_string()),
        Filter::Cycle(_) => Err("That cycle is no longer in the history".to_string()),
        _ => {
            let first = ctx.oldest.unwrap_or(ctx.today).min(ctx.today);
            let n = (ctx.today - first).num_days() + 1;
            Ok(days(ctx.today, n, Some("everything")))
        }
    }
}

/// The right edge of a live window: on to the reset, so the pace shows, but
/// at most `times / per` as far ahead as it looks back. However near the
/// reset is, there is a cell after now for the mark where the pace lands.
fn ahead(from: DateTime<Utc>, times: i32, per: i32, ctx: &Ctx) -> DateTime<Utc> {
    let back = ctx.now - from;
    match ctx.deadline {
        Some(at) if at > ctx.now => at
            .min(ctx.now + back * times / per)
            .max(ctx.now + back / NARROWEST),
        _ => ctx.now,
    }
}

/// The cells across the narrowest chart there is.
const NARROWEST: i32 = 40;

/// How many days one step moves the window: a day, or a part of a long one.
pub fn step(filter: &Filter) -> i64 {
    match filter {
        Filter::Month => 7,
        Filter::Quarter => 14,
        _ => 1,
    }
}

/// How far back the window may go: until it holds the oldest day.
fn max_back(filter: &Filter, ctx: &Ctx) -> i64 {
    let first = |last: NaiveDate| length(filter, last).map(|n| last - Duration::days(n - 1));
    let Some((oldest, start)) = ctx.oldest.zip(first(ctx.today)) else {
        return 0;
    };
    if start <= oldest {
        return 0;
    }
    // The last day of the newest window that holds the oldest day. Three
    // months are 89 to 92 days, so the length at today only comes close.
    let mut last = ctx.today - (start - oldest);
    while first(last).is_some_and(|f| f > oldest) {
        last -= Duration::days(1);
    }
    while last < ctx.today && first(last + Duration::days(1)).is_some_and(|f| f <= oldest) {
        last += Duration::days(1);
    }
    (ctx.today - last).num_days()
}

/// The view moved `older` days back, or cycles when it is one; negative is
/// toward now. It stops at now and at the oldest data. A window already past
/// the oldest data of this tab or account stays where it is when asked to go
/// earlier, and comes back a step at a time.
pub fn shift(view: &View, older: i64, ctx: &Ctx) -> View {
    match &view.filter {
        Filter::All => view.clone(),
        Filter::LatestCycle | Filter::Cycle(_) => {
            shift_cycle(view, older, &ctx.cycles).unwrap_or_else(|| view.clone())
        }
        filter => {
            let most = max_back(filter, ctx).max(view.back);
            View {
                filter: filter.clone(),
                back: view.back.saturating_add(older).clamp(0, most),
            }
        }
    }
}

/// What the averages are over, and how much time a bar of a chart is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Per {
    #[default]
    Day,
    Week,
}

impl Per {
    pub const ALL: [Per; 2] = [Per::Day, Per::Week];

    pub fn word(self) -> &'static str {
        match self {
            Per::Day => "day",
            Per::Week => "week",
        }
    }

    pub fn index(self) -> usize {
        self as usize
    }

    pub fn next(self) -> Per {
        match self {
            Per::Day => Per::Week,
            Per::Week => Per::Day,
        }
    }

    /// `sum`, made over `days` days, per day or per week. `None` for a week
    /// when there is less than one to average.
    pub fn average(self, sum: &Sum, days: i64) -> Option<Sum> {
        match self {
            _ if days < 1 => None,
            Per::Day => Some(sum.scaled(1.0 / days as f64)),
            Per::Week if days < 7 => None,
            Per::Week => Some(sum.scaled(7.0 / days as f64)),
        }
    }
}

/// A span cut into the bars of a chart, ending with its last day.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slots {
    first: NaiveDate,
    last: NaiveDate,
    /// Days in a bar; the oldest bar holds what is left over.
    pub each: i64,
}

impl Slots {
    pub fn new(first: NaiveDate, last: NaiveDate, per: Per) -> Slots {
        // Few enough bars to read however long the span is.
        let fits = match (last - first).num_days() + 1 {
            ..=45 => 1,
            46..=280 => 7,
            281..=1120 => 28,
            _ => 91,
        };
        let each = match per {
            Per::Day => fits,
            Per::Week => fits.max(7),
        };
        Slots { first, last, each }
    }

    pub fn len(&self) -> usize {
        let days = (self.last - self.first).num_days() + 1;
        ((days + self.each - 1) / self.each).max(1) as usize
    }

    /// How many days the oldest bar holds when it is short of a whole one.
    pub fn partial(&self) -> Option<i64> {
        let (a, b) = self.get(0);
        let days = (b - a).num_days() + 1;
        (days < self.each).then_some(days)
    }

    /// The days of bar `i`, counted from the oldest.
    pub fn get(&self, i: usize) -> (NaiveDate, NaiveDate) {
        let after = (self.len() - 1).saturating_sub(i) as i64;
        let end = self.last - Duration::days(after * self.each);
        (
            (end - Duration::days(self.each - 1)).max(self.first),
            end.max(self.first),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, m, d).unwrap()
    }

    fn at(d: NaiveDate, hour: u32) -> DateTime<Utc> {
        fmt::midnight(d) + Duration::hours(hour.into())
    }

    /// Cycles of a week each: one since 10 Dec 14:00, then two closed.
    fn cycles() -> Vec<CycleRow> {
        let row = |start, end| CycleRow {
            start,
            end,
            end_kind: None,
            cause: None,
            used_at_end: None,
            peak: None,
            left_over: 0.0,
            gained: 0.0,
            readings: 0,
            longest_gap: Duration::zero(),
            tokens: None,
            models: Vec::new(),
        };
        let (a, b, c) = (at(day(11, 26), 14), at(day(12, 3), 14), at(day(12, 10), 14));
        vec![row(c, None), row(b, Some(c)), row(a, Some(b))]
    }

    /// The table of one account's cycles.
    fn listed<'a>(account: &'a str, cycles: &'a [CycleRow]) -> Vec<Listed<'a>> {
        cycles.iter().map(|row| Listed { account, row }).collect()
    }

    fn ctx(cycles: &[CycleRow]) -> Ctx<'_> {
        Ctx {
            now: at(day(12, 14), 9),
            today: day(12, 14),
            oldest: Some(day(11, 1)),
            account: Some("claude-1".into()),
            cycles: listed("claude-1", cycles),
            deadline: Some(at(day(12, 17), 14)),
        }
    }

    #[test]
    fn each_choice_is_its_span_of_whole_local_days() {
        let rows = cycles();
        let ctx = ctx(&rows);
        let of = |c: Choice| resolve(&c.view(), &ctx).unwrap();
        let days = |c| (of(c).first, of(c).last, of(c).live);
        assert_eq!(days(Choice::Day), (day(12, 14), day(12, 14), true));
        assert_eq!(days(Choice::Week), (day(12, 8), day(12, 14), true));
        assert_eq!(days(Choice::Month), (day(11, 15), day(12, 14), true));
        assert_eq!(days(Choice::Quarter), (day(9, 15), day(12, 14), true));
        assert_eq!(days(Choice::All), (day(11, 1), day(12, 14), true));
        assert_eq!(days(Choice::Cycle), (day(12, 10), day(12, 14), true));
        // A day runs midnight to midnight, today's too.
        for (back, d) in [(0, 14), (1, 13)] {
            let view = View {
                back,
                ..Choice::Day.view()
            };
            let s = resolve(&view, &ctx).unwrap();
            assert_eq!((s.first, s.last), (day(12, d), day(12, d)));
            assert_eq!((s.from, s.to), (at(day(12, d), 0), at(day(12, d + 1), 0)));
        }
        // The cycle: from its reset on to the next one.
        let s = of(Choice::Cycle);
        assert_eq!((s.from, s.to), (rows[0].start, ctx.deadline.unwrap()));
        assert_eq!(s.title(), "this cycle · 10–14 Dec");
        assert_eq!(s.cycle_dates(), "10 Dec–now");
        assert_eq!(of(Choice::Day).title(), "today · Mon 14 Dec");
        assert_eq!(of(Choice::Week).title(), "last 7 days · 8–14 Dec");
    }

    #[test]
    fn the_filters_are_named_and_ordered_as_asked() {
        let words = Choice::ALL.map(Choice::word);
        assert_eq!(words, ["24hr", "7d", "30d", "3mo", "all", "cycle"]);
        for (i, c) in Choice::ALL.into_iter().enumerate() {
            assert_eq!((c.index(), Choice::of(&c.view())), (i, c));
        }
        assert_eq!(Choice::Cycle.next(), Choice::Day);
    }

    #[test]
    fn a_cycle_spans_its_own_time_and_steps_to_its_neighbours() {
        let rows = cycles();
        let ctx = ctx(&rows);
        let one = cycle_view(&ctx.cycles, 1).unwrap();
        let s = resolve(&one, &ctx).unwrap();
        assert_eq!((s.from, Some(s.to)), (rows[1].start, rows[1].end));
        assert_eq!((s.first, s.last, s.live), (day(12, 3), day(12, 10), false));
        assert_eq!(s.title(), "cycle 3–10 Dec");
        assert_eq!(s.cycle_dates(), "3–10 Dec");
        assert_eq!(s.whole_days(), "3–10 Dec, whole days");
        // The one in progress, picked or by the chip, is the same time.
        let now = Choice::Cycle.view();
        let picked = cycle_view(&ctx.cycles, 0).unwrap();
        assert_eq!(resolve(&picked, &ctx), resolve(&now, &ctx));
        // Back and forth, stopping at both ends.
        assert_eq!(shift(&now, 1, &ctx), one);
        assert_eq!(shift(&picked, 1, &ctx), one);
        assert_eq!(shift(&one, -1, &ctx), now);
        assert_eq!(shift(&one, -9, &ctx), now);
        assert_eq!(shift(&picked, -1, &ctx), picked);
        let two = cycle_view(&ctx.cycles, 2).unwrap();
        assert_eq!(shift(&now, 9, &ctx), two);
        assert_eq!(shift(&two, 1, &ctx), two);
        // A start that moved a little is the same cycle; a lost one is said.
        let moved = |by| View {
            filter: Filter::Cycle(CycleRef {
                account: "claude-1".into(),
                start: rows[1].start + by,
            }),
            back: 0,
        };
        assert!(resolve(&moved(Duration::minutes(5)), &ctx).is_ok());
        assert!(resolve(&moved(Duration::hours(30)), &ctx).is_err());
        // None in progress: the latest is the newest there is, and it is over.
        let closed = Ctx {
            cycles: listed("claude-1", &rows[1..]),
            ..ctx
        };
        let s = resolve(&now, &closed).unwrap();
        assert_eq!((s.first, s.live), (day(12, 3), false));
        assert_eq!(shift(&now, 1, &closed), two);
        let none = Ctx {
            cycles: Vec::new(),
            ..closed
        };
        assert!(resolve(&now, &none).is_err());
        assert_eq!(shift(&now, 1, &none), now);
    }

    #[test]
    fn in_a_table_of_every_account_a_cycle_steps_through_its_own() {
        // The other account's cycles fall a day before the first one's.
        let rows = cycles();
        let mut side = cycles();
        for c in &mut side {
            c.start -= Duration::days(1);
            c.end = c.end.map(|e| e - Duration::days(1));
        }
        let mut all = listed("claude-1", &rows);
        all.extend(listed("claude-2", &side));
        all.sort_by_key(|l| std::cmp::Reverse(l.row.start));
        let ctx = Ctx {
            account: None,
            cycles: all,
            deadline: None,
            ..ctx(&[])
        };
        let view = |i| cycle_view(&ctx.cycles, i).unwrap();
        // The newest one in progress is the latest.
        let now = Choice::Cycle.view();
        assert_eq!(cycle_index(&now, &ctx.cycles), Some(0));
        assert_eq!(shift(&now, 1, &ctx), view(2));
        assert_eq!(shift(&view(2), -1, &ctx), now);
        // The other account's own, up to its one in progress.
        assert_eq!(shift(&view(3), 1, &ctx), view(5));
        assert_eq!(shift(&view(5), -9, &ctx), view(1));
        // Two accounts' cycles with one start are told apart.
        let same = [listed("claude-1", &rows), listed("claude-2", &rows)].concat();
        let picked = cycle_view(&same, 4).unwrap();
        assert_eq!(cycle_index(&picked, &same), Some(4));
        // With each account in a cycle of its own, the dates say which.
        assert_eq!(resolve(&now, &ctx).unwrap().title(), "cycle 10–14 Dec");
    }

    #[test]
    fn the_window_stops_at_now_and_at_the_oldest_day() {
        let ctx = ctx(&[]);
        let today = Choice::Day.view();
        assert_eq!(shift(&today, 1, &ctx).back, 1);
        assert_eq!(shift(&today, -1, &ctx), today);
        for choice in [Choice::Day, Choice::Week, Choice::Month] {
            let far = shift(&choice.view(), 10_000, &ctx);
            assert_eq!(resolve(&far, &ctx).unwrap().first, day(11, 1), "{choice:?}");
            assert_eq!(shift(&far, -10_000, &ctx), choice.view());
        }
        // Longer than the data, or all of it: nowhere to go.
        for choice in [Choice::Quarter, Choice::All] {
            assert_eq!(shift(&choice.view(), 5, &ctx), choice.view());
        }
        // A moved window is named by its dates and ends at midnight.
        let week = resolve(&shift(&Choice::Week.view(), 6, &ctx), &ctx).unwrap();
        assert_eq!((week.title().as_str(), week.live), ("2–8 Dec", false));
        assert_eq!(week.to, at(day(12, 9), 0));
        // Past this tab's data, from one that goes back further: earlier
        // stays put, and later is one step, not a jump.
        let far = View {
            filter: Filter::Week,
            back: 300,
        };
        assert_eq!(shift(&far, 1, &ctx), far);
        assert_eq!(shift(&far, -1, &ctx).back, 299);
        assert_eq!(shift(&far, -10_000, &ctx), Choice::Week.view());
        // Nothing read yet: nowhere to go either.
        let empty = Ctx {
            oldest: None,
            ..ctx
        };
        assert_eq!(shift(&today, 1, &empty), today);
    }

    #[test]
    fn three_months_reach_the_oldest_day_whatever_the_months_length() {
        let y = |y, m, d| NaiveDate::from_ymd_opt(y, m, d).unwrap();
        let mut pairs = vec![
            (y(2026, 10, 15), y(2026, 2, 15)),
            (y(2026, 5, 15), y(2025, 10, 1)),
        ];
        pairs.extend((0..400).map(|k| (y(2026, 12, 14), y(2025, 8, 1) + Duration::days(k))));
        for (today, oldest) in pairs {
            let ctx = Ctx {
                now: at(today, 9),
                today,
                oldest: Some(oldest),
                ..ctx(&[])
            };
            let far = shift(&Choice::Quarter.view(), 10_000, &ctx);
            let first = resolve(&far, &ctx).unwrap().first;
            assert!(first <= oldest, "{today} {oldest}: {first}");
            // One step nearer no longer holds it, unless it is at now.
            let nearer = resolve(&shift(&far, -1, &ctx), &ctx).unwrap().first;
            assert!(
                far.back == 0 || nearer > oldest,
                "{today} {oldest}: {nearer}"
            );
        }
    }

    #[test]
    fn a_cycle_that_ends_at_midnight_has_none_of_the_next_day() {
        let mut row = cycles()[1].clone();
        row.start = at(day(12, 1), 0);
        row.end = Some(at(day(12, 8), 0));
        let today = day(12, 14);
        assert_eq!(cycle_days(&row, today), (day(12, 1), day(12, 7)));
        let rows = [row.clone()];
        let one = cycle_view(&listed("claude-1", &rows), 0).unwrap();
        assert_eq!(resolve(&one, &ctx(&rows)).unwrap().title(), "cycle 1–7 Dec");
        row.end = None;
        assert_eq!(cycle_days(&row, today), (day(12, 1), today));
    }

    #[test]
    fn early_in_a_cycle_what_there_is_keeps_a_third_of_the_chart() {
        let mut rows = cycles();
        rows[0].start = at(day(12, 14), 7);
        let ctx = Ctx {
            deadline: Some(at(day(12, 21), 7)),
            ..ctx(&rows)
        };
        let s = resolve(&Choice::Cycle.view(), &ctx).unwrap();
        let (past, all) = (ctx.now - s.from, s.to - s.from);
        assert_eq!(all, past * 3);
    }

    #[test]
    fn slots_cover_the_span_without_an_extra_day_or_a_gap() {
        for (first, per, len, each) in [
            (day(12, 14), Per::Day, 1, 1),
            (day(12, 8), Per::Day, 7, 1),
            (day(12, 8), Per::Week, 1, 7),
            (day(11, 15), Per::Day, 30, 1),
            (day(11, 15), Per::Week, 5, 7),
            (day(9, 15), Per::Day, 13, 7),
            (day(1, 1), Per::Day, 13, 28),
        ] {
            let s = Slots::new(first, day(12, 14), per);
            assert_eq!((s.len(), s.each), (len, each), "{first} {per:?}");
            assert_eq!(s.get(0).0, first);
            assert_eq!(s.get(len - 1).1, day(12, 14));
            for i in 1..len {
                assert_eq!(s.get(i).0, s.get(i - 1).1 + Duration::days(1));
            }
        }
        // The bar with what is left over says so.
        let of = |first| Slots::new(first, day(12, 14), Per::Week).partial();
        assert_eq!((of(day(11, 15)), of(day(12, 1))), (Some(2), None));
        // Ten years still fit a narrow chart.
        let long = Slots::new(day(12, 14) - Duration::days(3650), day(12, 14), Per::Day);
        assert!(long.len() <= 41, "{}", long.len());
    }

    #[test]
    fn an_average_week_needs_a_week() {
        let sum = Sum {
            tokens: 1400,
            priced: 14.0,
            ..Sum::default()
        };
        assert_eq!(Per::Day.average(&sum, 14).unwrap().tokens, 100);
        assert_eq!(Per::Week.average(&sum, 14).unwrap().dollars(), Some(7.0));
        assert_eq!(Per::Week.average(&sum, 6), None);
        assert_eq!(Per::Day.average(&sum, 0), None);
    }
}
