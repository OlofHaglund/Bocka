//! Attempt throttling stored in Postgres (`auth_attempts`).
//!
//! Every failed password attempt (a wrong login password, a wrong current
//! password in change password, a refused setup) is one `login_failure` row.
//! An attempt is refused when the client IP has [`IP_LIMIT`] failures within
//! [`IP_WINDOW_MINUTES`], or all clients together have [`TOTAL_LIMIT`] failures
//! within [`TOTAL_WINDOW_MINUTES`] (AS-44). The limits are checked before any
//! hashing. Check-then-record is not atomic, so concurrent requests can exceed a
//! limit by a few attempts; that is acceptable for abuse control.

use sqlx::PgPool;

use super::error::AuthError;

/// Failures per client IP allowed within [`IP_WINDOW_MINUTES`].
pub const IP_LIMIT: i64 = 10;
/// Sliding window of the per-IP limit.
pub const IP_WINDOW_MINUTES: i32 = 15;
/// Failures across all IPs allowed within [`TOTAL_WINDOW_MINUTES`].
pub const TOTAL_LIMIT: i64 = 100;
/// Sliding window of the global limit.
pub const TOTAL_WINDOW_MINUTES: i32 = 60;

/// True when this IP or the instance as a whole has too many recent failures.
pub async fn login_blocked(pool: &PgPool, ip: &str) -> Result<bool, AuthError> {
    let (by_ip, total): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE ip = $1 AND created_at > now() - make_interval(mins => $2)),
                count(*)
           FROM auth_attempts
          WHERE kind = 'login_failure'
            AND created_at > now() - make_interval(mins => $3)",
    )
    .bind(ip)
    .bind(IP_WINDOW_MINUTES)
    .bind(TOTAL_WINDOW_MINUTES)
    .fetch_one(pool)
    .await?;
    Ok(by_ip >= IP_LIMIT || total >= TOTAL_LIMIT)
}

/// Records one failed attempt from `ip`.
pub async fn record_login_failure(pool: &PgPool, ip: &str) -> Result<(), AuthError> {
    sqlx::query("INSERT INTO auth_attempts (kind, ip) VALUES ('login_failure', $1)")
        .bind(ip)
        .execute(pool)
        .await?;
    Ok(())
}

/// Deletes attempts older than a day, longer than any window; returns the count.
pub async fn purge_old(pool: &PgPool) -> Result<u64, AuthError> {
    let result =
        sqlx::query("DELETE FROM auth_attempts WHERE created_at < now() - interval '1 day'")
            .execute(pool)
            .await?;
    Ok(result.rows_affected())
}
