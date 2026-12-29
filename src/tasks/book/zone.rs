//! Time zones on the server. The data is part of the program (`jiff`), so it doesn't depend
//! on the computer or the container; new rules come with an update of the library.

use std::sync::LazyLock;

use jiff::{
    Timestamp, civil,
    tz::{TimeZone, TimeZoneDatabase},
};

use super::{
    super::{
        timezone::FALLBACK_ZONE,
        validation::{CalDate, RemindAt},
    },
    Book, Calendar, Moment,
};
use crate::clock;

/// The time zone data in the program.
static ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

/// Longest accepted zone name.
const NAME_MAX: usize = 64;

/// The owner's time zone.
#[derive(Debug, Clone)]
pub struct Zone(TimeZone);

impl Zone {
    /// The zone called exactly `name`, as the browser spells it (`Europe/Stockholm`).
    pub fn named(name: &str) -> Option<Self> {
        if name.len() > NAME_MAX {
            return None;
        }
        // The library ignores case and knows a zone for "unknown".
        let zone = ZONES.get(name).ok()?;
        (!zone.is_unknown() && zone.iana_name() == Some(name)).then_some(Self(zone))
    }

    /// The zone called `name`, or UTC when it is missing or unknown.
    pub fn or_utc(name: Option<&str>) -> Self {
        name.and_then(Self::named).unwrap_or(Self(TimeZone::UTC))
    }

    /// This moment, in this zone.
    pub fn now(&self) -> Moment<'_> {
        Moment {
            at: clock::now(),
            calendar: self,
        }
    }

    /// The name of the zone.
    pub fn name(&self) -> &str {
        self.0.iana_name().unwrap_or(FALLBACK_ZONE)
    }
}

impl Book {
    /// `zone`, or without one the zone the owner was in last, or UTC.
    pub fn zone_or_stored(&self, zone: Option<Zone>) -> Zone {
        zone.unwrap_or_else(|| Zone::or_utc(self.settings().time_zone.as_deref()))
    }
}

impl Calendar for Zone {
    fn day(&self, at: i64) -> CalDate {
        // Only a time thousands of years away doesn't fit; no clock says that.
        let at = Timestamp::from_microsecond(at).unwrap_or(Timestamp::UNIX_EPOCH);
        let date = self.0.to_datetime(at).date();
        CalDate {
            year: date.year().into(),
            month: date.month().unsigned_abs().into(),
            day: date.day().unsigned_abs().into(),
        }
    }

    fn moment(&self, day: CalDate, time: RemindAt) -> i64 {
        // Both types only hold real dates and times; the epoch is never used.
        let small = |number: u32| i8::try_from(number).unwrap_or_default();
        let date = civil::DateTime::new(
            i16::try_from(day.year).unwrap_or_default(),
            small(day.month),
            small(day.day),
            small(time.hour),
            small(time.minute),
            0,
            0,
        );
        date.ok()
            .and_then(|date| self.0.to_ambiguous_timestamp(date).later().ok())
            .unwrap_or(Timestamp::UNIX_EPOCH)
            .as_microsecond()
    }
}
