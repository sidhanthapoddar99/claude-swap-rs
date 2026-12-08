//! What every harness reports, in one shape: usage windows, extra credits and
//! reset grants. Each harness module turns its own API response into this.

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

/// The kind of limit a window measures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    /// The short rolling window (5 hours on Claude and Codex).
    Session,
    /// A short rolling window for one model group.
    SessionScoped,
    /// The account-wide weekly limit.
    Weekly,
    /// A weekly limit for one model or one feature.
    WeeklyScoped,
    Daily,
    Monthly,
    #[serde(other)]
    Other,
}

impl WindowKind {
    /// Classify by window length when the API gives only seconds.
    pub fn from_secs(secs: i64) -> WindowKind {
        match secs {
            s if s <= 0 => WindowKind::Other,
            s if s <= 12 * 3600 => WindowKind::Session,
            s if s <= 36 * 3600 => WindowKind::Daily,
            s if s <= 8 * 86400 => WindowKind::Weekly,
            s if s <= 32 * 86400 => WindowKind::Monthly,
            _ => WindowKind::Other,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Window {
    #[serde(flatten, with = "window_kind_wire")]
    pub kind: WindowKind,
    /// Short label, such as `5h`, `week`, `Opus`.
    pub label: String,
    /// 0–100, as of `Snapshot::fetched_at`.
    pub used_pct: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
    /// Window length, when known. Lets the UI show pace against time elapsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_secs: Option<i64>,
}

mod window_kind_wire {
    use super::WindowKind;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    struct StoredKind {
        kind: WindowKind,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        session_scoped: bool,
    }

    // 1.5 can still read a scoped short window as Other. It ignores the
    // extra field, while 1.6 can recover the specific kind.
    pub fn serialize<S: Serializer>(kind: &WindowKind, serializer: S) -> Result<S::Ok, S::Error> {
        let session_scoped = *kind == WindowKind::SessionScoped;
        StoredKind {
            kind: if session_scoped {
                WindowKind::Other
            } else {
                *kind
            },
            session_scoped,
        }
        .serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<WindowKind, D::Error> {
        let stored = StoredKind::deserialize(deserializer)?;
        Ok(
            if stored.session_scoped && stored.kind == WindowKind::Other {
                WindowKind::SessionScoped
            } else {
                stored.kind
            },
        )
    }
}

impl Window {
    /// The stretch of time this limit covers, as a word for a sentence:
    /// `week`. The label cannot stand in for it, because it may name a group
    /// of models instead (`Gemini`).
    pub fn period(&self) -> &str {
        match self.kind {
            WindowKind::Weekly | WindowKind::WeeklyScoped => "week",
            WindowKind::SessionScoped => "5h",
            WindowKind::Monthly => "month",
            WindowKind::Daily => "day",
            _ => &self.label,
        }
    }

    /// Usage right now. A window whose reset time has passed since the fetch
    /// has started again from zero, whatever the stored number says.
    pub fn used_now(&self, now: DateTime<Utc>) -> f64 {
        match self.resets_at {
            Some(t) if t <= now => 0.0,
            _ => self.used_pct.clamp(0.0, 100.0),
        }
    }

    /// Has the stored reset time already passed?
    pub fn rolled_over(&self, now: DateTime<Utc>) -> bool {
        self.resets_at.is_some_and(|t| t <= now)
    }

    /// Share of the window's time that has elapsed, 0–100. `None` when the
    /// length or the reset time is unknown, or the window has rolled over.
    pub fn elapsed_pct(&self, now: DateTime<Utc>) -> Option<f64> {
        let (reset, secs) = (self.resets_at?, self.window_secs?);
        if secs <= 0 || reset <= now {
            return None;
        }
        let left = (reset - now).num_seconds() as f64;
        Some(((1.0 - left / secs as f64) * 100.0).clamp(0.0, 100.0))
    }

    /// Projected usage at reset if the current pace holds. `None` when there
    /// is too little of the window behind us to say.
    pub fn projected_pct(&self, now: DateTime<Utc>) -> Option<f64> {
        let elapsed = self.elapsed_pct(now)?;
        if elapsed < 5.0 {
            return None;
        }
        Some(self.used_now(now) / elapsed * 100.0)
    }
}

/// Pay-as-you-go usage on top of the plan (Claude "extra usage", Codex
/// credits).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Credits {
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub balance: Option<f64>,
    /// `USD`, `credits`, …
    #[serde(default)]
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,
}

/// Where a fact came from. Manual entries are never overwritten by a fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Api,
    // Keep values from unknown sources when applying metadata from a vendor.
    #[default]
    #[serde(other)]
    Manual,
}

/// A reset the account can still spend: it puts a limit back to zero before
/// its normal reset time, and is lost if not used by `expires_at`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Grant {
    /// What it resets: `weekly`, `session`, `monthly`, …
    pub scope: String,
    #[serde(default = "one")]
    pub count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    #[serde(default)]
    pub source: Source,
    /// Whether the vendor says it can be spent right now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usable_now: Option<bool>,
}

fn one() -> u32 {
    1
}

impl Grant {
    pub fn expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|t| t <= now)
    }
}

/// Models that share quota. The label names the group's windows.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QuotaGroup {
    pub label: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub models: Vec<String>,
}

/// One successful usage fetch for one account.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub fetched_at: DateTime<Utc>,
    #[serde(default)]
    pub windows: Vec<Window>,
    /// The group used for account selection comes first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quota_groups: Vec<QuotaGroup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<Credits>,
    /// Resets the API itself reports as available.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub grants: Vec<Grant>,
    /// When `grants` was last read. They are asked for less often than usage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grants_at: Option<DateTime<Utc>>,
    /// What the usage answer revealed about how the plan bills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal_hint: Option<crate::store::Billing>,
}

impl Snapshot {
    pub fn new(windows: Vec<Window>) -> Snapshot {
        Snapshot {
            fetched_at: Utc::now(),
            windows,
            quota_groups: Vec::new(),
            credits: None,
            grants: Vec::new(),
            grants_at: None,
            renewal_hint: None,
        }
    }

    pub fn first(&self, kind: WindowKind) -> Option<&Window> {
        self.windows.iter().find(|w| w.kind == kind)
    }

    /// The headline window: weekly, or the longest one when there is no week.
    pub fn weekly(&self) -> Option<&Window> {
        self.first(WindowKind::Weekly)
            .or_else(|| self.first(WindowKind::Monthly))
            .or_else(|| self.first(WindowKind::Daily))
    }

    pub fn session(&self) -> Option<&Window> {
        self.selection_windows()
            .find(|w| matches!(w.kind, WindowKind::Session | WindowKind::SessionScoped))
    }

    pub fn selection_weekly(&self) -> Option<&Window> {
        self.selection_windows()
            .find(|w| matches!(w.kind, WindowKind::Weekly | WindowKind::WeeklyScoped))
            .or_else(|| {
                self.selection_windows()
                    .find(|w| w.kind == WindowKind::Monthly)
            })
            .or_else(|| {
                self.selection_windows()
                    .find(|w| w.kind == WindowKind::Daily)
            })
    }

    pub fn preferred_quota_group(&self) -> Option<&str> {
        self.quota_groups.first().map(|group| group.label.as_str())
    }

    pub fn model_groups(&self) -> impl Iterator<Item = &QuotaGroup> {
        self.quota_groups
            .iter()
            .filter(|group| !group.models.is_empty())
    }

    fn selection_windows(&self) -> impl Iterator<Item = &Window> {
        let group = self.preferred_quota_group();
        self.windows.iter().filter(move |w| match group {
            Some(group) => w.label == group && w.kind != WindowKind::Other,
            None => !matches!(
                w.kind,
                WindowKind::WeeklyScoped | WindowKind::SessionScoped | WindowKind::Other
            ),
        })
    }

    /// The account-wide or preferred group's limit that blocks a launch now.
    pub fn blocking(&self, now: DateTime<Utc>) -> Option<&Window> {
        self.selection_windows()
            .filter(|w| w.used_now(now) >= 99.5)
            .max_by_key(|w| w.resets_at)
    }
}

// ---------------------------------------------------------------- time text

/// `5d 3h`, `2h 47m`, `47m`, `now`: two units at most, coarsest first.
pub fn span(d: Duration) -> String {
    let mins = d.num_minutes();
    if mins <= 0 {
        return "now".to_string();
    }
    let (days, hours, m) = (mins / 1440, (mins % 1440) / 60, mins % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

/// `just now`, `4m ago`, `3h ago`, `2d ago`.
pub fn ago(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (now - t).num_seconds();
    match secs {
        s if s < 45 => "just now".to_string(),
        s if s < 3600 => format!("{}m ago", (s + 30) / 60),
        s if s < 86400 => format!("{}h ago", s / 3600),
        s => format!("{}d ago", s / 86400),
    }
}

/// How long until `at`: days and hours (`2d 14h`) when it is a day or more
/// off, hours and minutes (`14h 05m`) within a day, minutes within an hour.
pub fn until(at: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let secs = (at - now).num_seconds().max(0);
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    if d > 0 {
        format!("{d}d {h}h")
    } else if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

/// `Sat 14 Nov` in local time: the day, always as a date. The year is added
/// when the day is in another year and more than half a year off, where the
/// month alone could be read as one that has passed.
pub fn day(t: DateTime<Utc>) -> String {
    day_from(t, Utc::now())
}

fn day_from(t: DateTime<Utc>, now: DateTime<Utc>) -> String {
    use chrono::Datelike;
    let local = t.with_timezone(&chrono::Local);
    let far = (t - now).num_days().abs() > 182
        && local.year() != now.with_timezone(&chrono::Local).year();
    local
        .format(if far { "%a %-d %b %Y" } else { "%a %-d %b" })
        .to_string()
}

/// `Sat 14 Nov · 09:30` in local time. Always the date itself, never a word
/// such as "tomorrow": a date reads the same whenever it is looked at.
pub fn landing(t: DateTime<Utc>, clock_24h: bool) -> String {
    let local = t.with_timezone(&chrono::Local);
    let clock = if clock_24h {
        local.format("%H:%M").to_string()
    } else {
        local.format("%-I:%M %p").to_string().to_lowercase()
    };
    format!("{} · {clock}", day(t))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_day_names_its_year_only_when_it_is_far_off_in_another_year() {
        use chrono::TimeZone;
        let now = chrono::Local
            .with_ymd_and_hms(2026, 11, 11, 12, 0, 0)
            .unwrap()
            .with_timezone(&Utc);
        let in_days = |d: i64| day_from(now + Duration::days(d), now);
        assert_eq!(in_days(0), "Wed 11 Nov");
        assert_eq!(in_days(3), "Sat 14 Nov");
        // Next March is next year, and plainly ahead.
        assert_eq!(in_days(118), "Tue 9 Mar");
        // Next October could be read as last month.
        assert_eq!(in_days(348), "Mon 25 Oct 2027");
    }

    #[test]
    fn days_come_with_hours_and_minutes_only_within_a_day() {
        let now = Utc::now();
        let at = |mins: i64| until(now + Duration::minutes(mins), now);
        assert_eq!(at(2 * 1440 + 14 * 60 + 30), "2d 14h");
        assert_eq!(at(9 * 1440), "9d 0h");
        assert_eq!(at(1440), "1d 0h");
        assert_eq!(at(14 * 60 + 5), "14h 05m");
        assert_eq!(at(47), "47m");
    }

    fn win(pct: f64, reset_in_h: i64, secs: i64) -> Window {
        Window {
            kind: WindowKind::Weekly,
            label: "week".into(),
            used_pct: pct,
            resets_at: Some(Utc::now() + Duration::hours(reset_in_h)),
            window_secs: Some(secs),
        }
    }

    #[test]
    fn a_window_past_its_reset_reads_zero() {
        let w = win(88.0, -1, 7 * 86400);
        assert_eq!(w.used_now(Utc::now()), 0.0);
        assert!(w.rolled_over(Utc::now()));
        assert!(w.elapsed_pct(Utc::now()).is_none());
    }

    #[test]
    fn pace_projects_from_time_elapsed() {
        // Half the week gone, 25% used: on pace for 50%.
        let w = win(25.0, 84, 7 * 86400);
        let now = Utc::now();
        assert!((w.elapsed_pct(now).unwrap() - 50.0).abs() < 0.1);
        assert!((w.projected_pct(now).unwrap() - 50.0).abs() < 0.5);
    }

    #[test]
    fn kinds_from_window_length() {
        assert_eq!(WindowKind::from_secs(18000), WindowKind::Session);
        assert_eq!(WindowKind::from_secs(86400), WindowKind::Daily);
        assert_eq!(WindowKind::from_secs(604800), WindowKind::Weekly);
        assert_eq!(WindowKind::from_secs(30 * 86400), WindowKind::Monthly);
    }

    #[test]
    fn spans_use_two_units() {
        assert_eq!(span(Duration::minutes(0)), "now");
        assert_eq!(span(Duration::minutes(47)), "47m");
        assert_eq!(span(Duration::minutes(167)), "2h 47m");
        assert_eq!(span(Duration::minutes(7380)), "5d 3h");
    }

    #[test]
    fn blocking_ignores_scoped_and_rolled_over_windows() {
        let now = Utc::now();
        let mut scoped = win(100.0, 5, 604800);
        scoped.kind = WindowKind::WeeklyScoped;
        let snap = Snapshot::new(vec![scoped, win(100.0, -2, 604800)]);
        assert!(snap.blocking(now).is_none());
        let snap = Snapshot::new(vec![win(100.0, 3, 604800)]);
        assert!(snap.blocking(now).is_some());
    }
}
