//! Group by the local calendar and store the boundary as a UTC instant.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use serde::{Deserialize, Serialize};

use super::scan::Stamp;

#[derive(Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Timezone {
    name: Option<String>,
    tz: Option<String>,
    zonefile: Option<Stamp>,
}

impl Timezone {
    pub fn local() -> Result<Self> {
        let tz = std::env::var("TZ").ok();
        // TZ can name either an IANA zone or an explicit zoneinfo file.
        let configured = tz
            .as_deref()
            .map(|tz| Path::new(tz.trim_start_matches(':')));
        let zonefile = match configured {
            Some(tz) if tz.is_absolute() => Stamp::read(tz)?,
            #[cfg(unix)]
            Some(tz) => Stamp::read(&Path::new("/usr/share/zoneinfo").join(tz))?,
            #[cfg(unix)]
            None => Stamp::read(Path::new("/etc/localtime"))?,
            #[cfg(not(unix))]
            _ => None,
        };
        Ok(Self {
            name: iana_time_zone::get_timezone().ok(),
            tz,
            zonefile,
        })
    }
}

#[derive(Default)]
pub(super) struct Calendar {
    days: BTreeMap<NaiveDate, DateTime<Utc>>,
}

impl Calendar {
    pub fn boundary(&mut self, time: DateTime<Utc>) -> Result<DateTime<Utc>> {
        let date = local_date(time);
        if let Some(boundary) = self.days.get(&date) {
            return Ok(*boundary);
        }
        // Some clocks skip midnight. Choose the first valid minute on the
        // local date, or the request itself for a sub-minute historical day.
        let boundary = (0..1440)
            .find_map(|minute| {
                let local = date.and_hms_opt(minute / 60, minute % 60, 0)?;
                Local
                    .from_local_datetime(&local)
                    .earliest()
                    .map(|time| time.to_utc())
            })
            .or_else(|| (local_date(time) == date).then_some(time))
            .context("cannot find a local day boundary")?;
        self.days.insert(date, boundary);
        Ok(boundary)
    }
}

pub(super) fn local_date(time: DateTime<Utc>) -> NaiveDate {
    time.with_timezone(&Local).date_naive()
}
