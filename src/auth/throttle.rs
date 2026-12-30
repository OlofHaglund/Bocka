//! The limit on failed password attempts.
//!
//! Every failed attempt (a wrong login password, a wrong current password in change
//! password, a refused setup) is stored as a time under the client IP. An attempt is
//! refused when the IP has [`IP_LIMIT`] failures within [`IP_WINDOW_MINUTES`], or all
//! clients together have [`TOTAL_LIMIT`] failures within [`TOTAL_WINDOW_MINUTES`]. The
//! limits are checked before any hashing. Check-then-record is not atomic, so concurrent
//! requests can exceed a limit by a few attempts; that is acceptable for abuse control.

use crate::{
    clock::{DAY, MINUTE},
    storage::{Read, StorageError, Table, Write},
};

/// Failures per client IP allowed within [`IP_WINDOW_MINUTES`].
pub const IP_LIMIT: usize = 10;
/// Sliding window of the per-IP limit.
pub const IP_WINDOW_MINUTES: i64 = 15;
/// Failures across all IPs allowed within [`TOTAL_WINDOW_MINUTES`].
pub const TOTAL_LIMIT: usize = 100;
/// Sliding window of the global limit.
pub const TOTAL_WINDOW_MINUTES: i64 = 60;

/// The times of the failures ([`crate::clock`]) by client IP.
pub(crate) const FAILURES: Table<Vec<i64>> = Table::new("login_failures");

/// True when this IP or the instance as a whole has too many recent failures.
pub fn login_blocked(tx: &impl Read, ip: &str, now: i64) -> Result<bool, StorageError> {
    let recent = |times: &[i64], minutes: i64| {
        times
            .iter()
            .filter(|&&at| at > now - minutes * MINUTE)
            .count()
    };
    let (mut by_ip, mut total) = (0, 0);
    for (key, times) in tx.all(&FAILURES)? {
        total += recent(&times, TOTAL_WINDOW_MINUTES);
        if key == ip {
            by_ip = recent(&times, IP_WINDOW_MINUTES);
        }
    }
    Ok(by_ip >= IP_LIMIT || total >= TOTAL_LIMIT)
}

/// Records one failed attempt from `ip`.
pub fn record_login_failure(tx: &mut impl Write, ip: &str, now: i64) -> Result<(), StorageError> {
    let mut times = tx.get(&FAILURES, ip)?.unwrap_or_default();
    times.push(now);
    tx.put(&FAILURES, ip, &times)
}

/// Deletes attempts older than a day, longer than any window; returns the count.
pub fn purge_old(tx: &mut impl Write, now: i64) -> Result<usize, StorageError> {
    let mut purged = 0;
    for (ip, times) in tx.all(&FAILURES)? {
        let kept: Vec<i64> = times
            .iter()
            .copied()
            .filter(|&at| at >= now - DAY)
            .collect();
        if kept.len() == times.len() {
            continue;
        }
        purged += times.len() - kept.len();
        if kept.is_empty() {
            tx.remove(&FAILURES, &ip)?;
        } else {
            tx.put(&FAILURES, &ip, &kept)?;
        }
    }
    Ok(purged)
}
