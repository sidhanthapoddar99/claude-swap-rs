//! The CLI and the form resolve the same wall clock, including DST gaps and folds.
use anyhow::{bail, ensure, Context, Result};
use chrono::{DateTime, FixedOffset, Local, LocalResult, NaiveDateTime, TimeZone, Utc};
use chrono_tz::Tz;
use std::sync::OnceLock;

#[cfg(test)]
static SYSTEM_LOOKUPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

// Resolve the system zone name only once. Check the offset at the actual
// instant before using its abbreviation, even if local settings change.
fn system_zone() -> Option<Tz> {
    static SYSTEM: OnceLock<Option<Tz>> = OnceLock::new();
    *SYSTEM.get_or_init(|| {
        #[cfg(test)]
        SYSTEM_LOOKUPS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        iana_time_zone::get_timezone().ok()?.parse().ok()
    })
}

pub const FORMAT: &str = "%d/%m/%Y %H:%M";
pub const DEFAULTS: [&str; 3] = ["System", "UTC", "PST"];

#[derive(Clone, Copy)]
pub enum Zone {
    System,
    Named(Tz),
    Offset(FixedOffset),
}

impl Zone {
    pub fn parse(name: &str) -> Result<Self> {
        let name = name.trim();
        let tz = match name.to_ascii_uppercase().as_str() {
            "SYSTEM" => return Ok(Self::System),
            "UTC" => chrono_tz::UTC,
            "PST" | "PT" | "PDT" => chrono_tz::America::Los_Angeles,
            "IST" => chrono_tz::Asia::Kolkata,
            _ if name.starts_with(['+', '-']) => {
                ensure!(
                    name.len() == 6
                        && name.as_bytes()[3] == b':'
                        && name
                            .bytes()
                            .skip(1)
                            .enumerate()
                            .all(|(i, b)| i == 2 || b.is_ascii_digit()),
                    "use an offset like +05:30"
                );
                let offset: FixedOffset = name.parse().context("invalid UTC offset")?;
                ensure!(
                    (-43_200..=50_400).contains(&offset.local_minus_utc()),
                    "UTC offset must be between -12:00 and +14:00"
                );
                return Ok(Self::Offset(offset));
            }
            _ => {
                // Short all-caps aliases such as EST can also be fixed-offset
                // tzdb entries. Require a region instead of assuming a meaning.
                let abbreviation = name.len() <= 4 && name.bytes().all(|b| b.is_ascii_uppercase());
                ensure!(
                    !abbreviation || matches!(name, "GMT" | "GB" | "NZ" | "PRC" | "ROC" | "ROK"),
                    "unknown or ambiguous zone '{name}', use an IANA name such as America/Chicago or Asia/Shanghai");
                name.parse().with_context(|| {
                    format!("unknown zone '{name}', use an IANA name such as Europe/Berlin")
                })?
            }
        };
        Ok(Self::Named(tz))
    }

    pub fn wall(text: &str) -> Result<NaiveDateTime> {
        let bad = "use DD/MM/YYYY HH:MM, for example 21/12/2026 18:30";
        let local = NaiveDateTime::parse_from_str(text, FORMAT).context(bad)?;
        ensure!(
            local.format(FORMAT).to_string() == text && text.len() == 16,
            bad
        );
        Ok(local)
    }

    pub fn resolve(self, text: &str) -> Result<DateTime<Utc>> {
        let local = Self::wall(text)?;
        let result = match self {
            Self::System => Local.from_local_datetime(&local).map(|d| d.to_utc()),
            Self::Named(tz) => tz.from_local_datetime(&local).map(|d| d.to_utc()),
            Self::Offset(tz) => tz.from_local_datetime(&local).map(|d| d.to_utc()),
        };
        match result {
            LocalResult::Single(t) => Ok(t),
            LocalResult::None => bail!("clock skips this time, choose another time"),
            LocalResult::Ambiguous(_, _) => bail!("clock repeats this time, specify a UTC offset"),
        }
    }

    pub fn local(self, t: DateTime<Utc>) -> NaiveDateTime {
        match self {
            Self::System => t.with_timezone(&Local).naive_local(),
            Self::Named(tz) => t.with_timezone(&tz).naive_local(),
            Self::Offset(tz) => t.with_timezone(&tz).naive_local(),
        }
    }

    pub fn label(self, t: DateTime<Utc>) -> String {
        match self {
            Self::System => {
                let local = self.local(t);
                if let Some(tz) =
                    system_zone().filter(|tz| t.with_timezone(tz).naive_local() == local)
                {
                    return Self::Named(tz).label(t);
                }
                t.with_timezone(&Local).format("%:z").to_string()
            }
            Self::Named(tz) => t.with_timezone(&tz).format("%Z").to_string(),
            Self::Offset(tz) => tz.to_string(),
        }
    }

    pub fn show(self, t: DateTime<Utc>) -> String {
        format!("{} {}", self.local(t).format(FORMAT), self.label(t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn system_labels_use_the_offset_for_the_selected_instant() {
        let utc = Zone::parse("UTC").unwrap();
        for date in ["01/01/2026 12:00", "01/07/2026 12:00"] {
            let at = utc.resolve(date).unwrap();
            let local = at.with_timezone(&Local);
            let expected = iana_time_zone::get_timezone()
                .ok()
                .and_then(|name| name.parse::<Tz>().ok())
                .filter(|tz| at.with_timezone(tz).naive_local() == local.naive_local())
                .map_or_else(
                    || local.format("%:z").to_string(),
                    |tz| at.with_timezone(&tz).format("%Z").to_string(),
                );
            assert_eq!(Zone::System.label(at), expected);
        }
        assert_eq!(SYSTEM_LOOKUPS.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn wall_clocks() {
        for name in ["PST", "PDT", "PT", "America/Los_Angeles"] {
            let zone = Zone::parse(name).unwrap();
            let t = zone.resolve("21/07/2026 18:30").unwrap();
            assert_eq!(zone.label(t), "PDT");
            assert_eq!(Zone::parse("UTC").unwrap().show(t), "22/07/2026 01:30 UTC");
            assert_eq!(zone.label(zone.resolve("21/12/2026 18:30").unwrap()), "PST");
            assert!(zone.resolve("08/03/2026 02:30").is_err());
            assert!(zone.resolve("01/11/2026 01:30").is_err());
        }
        let at = |s| Zone::parse(s).unwrap().resolve("21/12/2026 18:30").unwrap();
        assert_eq!(at("IST"), at("+05:30"));
        assert_eq!(at("Europe/Berlin"), at("+01:00"));
        assert_eq!(at("EST5EDT"), at("America/New_York"));
        assert_eq!(at("Japan"), at("Asia/Tokyo"));
        assert_eq!(at("+14:00"), at("Pacific/Kiritimati"));
        assert_eq!(at("-12:00"), at("Etc/GMT+12"));
        for name in [
            "CST", "EST", "-12:01", "+14:01", "+23:59", "-24:00", "+5:30", "+12:67", "Bad/Zone",
        ] {
            assert!(Zone::parse(name).is_err(), "{name}");
        }
        for time in ["1/02/2026 01:20", "31/02/2026 00:00", "21/12/2026 18:3"] {
            assert!(Zone::System.resolve(time).is_err());
        }
    }
}
