//! The time as the storage keeps it (`design/storage.md`): microseconds since 1970, UTC.

use std::time::{SystemTime, UNIX_EPOCH};

/// One second.
pub const SECOND: i64 = 1_000_000;
/// One minute.
pub const MINUTE: i64 = 60 * SECOND;
/// One day of 24 hours.
pub const DAY: i64 = 24 * 60 * MINUTE;

/// The time now. A clock set before 1970 counts as 1970.
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_micros() as i64)
}
