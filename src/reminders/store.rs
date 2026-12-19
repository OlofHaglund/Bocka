//! Database access for reminders: push subscriptions (TK006-A1, A2, A5), the stored
//! time zone of the owner and the list of reminders that fired recently (for the
//! popup).

use sqlx::{PgConnection, PgPool};

use super::{
    api::DueReminder,
    endpoint::{validate_endpoint, validate_keys},
};
use crate::tasks::error::TaskError;

/// Most push subscriptions kept; a new one removes the oldest.
pub const MAX_SUBSCRIPTIONS: i64 = 10;
/// Longest endpoint the table accepts (its `CHECK`), in characters.
const MAX_ENDPOINT_CHARS: usize = 1024;
/// How long a fired reminder stays in the popup, in hours.
pub const POPUP_HOURS: i32 = 12;
/// Most reminders the popup asks for.
pub const POPUP_MAX: i64 = 50;

/// One stored push subscription.
#[derive(Clone, PartialEq, Eq)]
pub struct Subscription {
    /// Internal id (never sent to the browser).
    pub id: i64,
    /// The push-service address.
    pub endpoint: String,
    /// The browser's public key, base64url.
    pub p256dh: String,
    /// The browser's authentication secret, base64url.
    pub auth: String,
}

impl std::fmt::Debug for Subscription {
    /// Shows the host only: the endpoint path and the keys are secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Subscription")
            .field("id", &self.id)
            .field("endpoint", &"<redacted>")
            .finish()
    }
}

/// Whether a stored endpoint can have this text at all: not empty, not too long and
/// without control characters.
fn can_be_stored(endpoint: &str) -> bool {
    !endpoint.is_empty()
        && endpoint.chars().count() <= MAX_ENDPOINT_CHARS
        && !endpoint.chars().any(char::is_control)
}

/// Deletes the subscription whose endpoint equals `endpoint` exactly (APP005): a
/// bound parameter, no pattern, so `%` and `*` match nothing. An empty, too long or
/// control-character value (a NUL cannot even reach Postgres) deletes nothing
/// without a query; no stored endpoint has such characters (endpoint rules). An unknown endpoint is not an error.
/// Returns how many rows were deleted (0 or 1); only that count is logged.
pub async fn remove<'e>(db: impl sqlx::PgExecutor<'e>, endpoint: &str) -> Result<u64, sqlx::Error> {
    if !can_be_stored(endpoint) {
        return Ok(0);
    }
    let removed = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint = $1")
        .bind(endpoint)
        .execute(db)
        .await?
        .rows_affected();
    leptos::logging::log!("push subscription removed: count={removed}");
    Ok(removed)
}

/// Validates and stores a subscription. An endpoint that exists already gets its
/// keys refreshed and counts as the newest; afterwards at most
/// [`MAX_SUBSCRIPTIONS`] remain (the oldest are deleted). Validation comes first
/// and writes nothing on failure ([`TaskError::PushEndpoint`], [`TaskError::PushKeys`]).
/// Only the host and the counts are logged.
pub async fn save(
    pool: &PgPool,
    endpoint: &str,
    p256dh: &str,
    auth: &str,
) -> Result<(), TaskError> {
    validate_endpoint(endpoint).inspect_err(|_| {
        leptos::logging::warn!("push endpoint refused: host={:?}", host_for_log(endpoint));
    })?;
    validate_keys(p256dh, auth).inspect_err(|_| leptos::logging::warn!("push keys refused"))?;
    let mut tx = pool.begin().await?;
    sqlx::query_scalar::<_, i32>("SELECT 1 FROM instance WHERE id = 1 FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO push_subscriptions (endpoint, p256dh, auth) VALUES ($1, $2, $3)
         ON CONFLICT (endpoint)
         DO UPDATE SET p256dh = EXCLUDED.p256dh, auth = EXCLUDED.auth, created_at = now()",
    )
    .bind(endpoint)
    .bind(p256dh)
    .bind(auth)
    .execute(&mut *tx)
    .await?;
    let removed = sqlx::query(
        "DELETE FROM push_subscriptions WHERE id IN
           (SELECT id FROM push_subscriptions ORDER BY created_at DESC, id DESC OFFSET $1)",
    )
    .bind(MAX_SUBSCRIPTIONS)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    tx.commit().await?;
    leptos::logging::log!("push subscription saved: removed_oldest={removed}");
    Ok(())
}

/// The host part of an endpoint for a log line (at most 100 printable characters),
/// never the path, which identifies the browser.
fn host_for_log(endpoint: &str) -> String {
    endpoint
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_graphic)
        .take(100)
        .collect()
}

/// All subscriptions, oldest first.
pub async fn all(conn: &mut PgConnection) -> Result<Vec<Subscription>, sqlx::Error> {
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, endpoint, p256dh, auth FROM push_subscriptions ORDER BY created_at, id",
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, endpoint, p256dh, auth)| Subscription {
            id,
            endpoint,
            p256dh,
            auth,
        })
        .collect())
}

/// Deletes one subscription (the push service said it is gone).
pub async fn delete(conn: &mut PgConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("DELETE FROM push_subscriptions WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Records a delivered push.
pub async fn mark_success(conn: &mut PgConnection, id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("UPDATE push_subscriptions SET last_success_at = now() WHERE id = $1")
        .bind(id)
        .execute(conn)
        .await?;
    Ok(())
}

/// Deletes every subscription (password change, CLI reset: a device that was
/// logged in with the old password must stop receiving titles, TK006-A2); returns
/// how many were removed.
pub async fn delete_all(conn: &mut PgConnection) -> Result<u64, sqlx::Error> {
    let removed = sqlx::query("DELETE FROM push_subscriptions")
        .execute(conn)
        .await?
        .rows_affected();
    leptos::logging::log!("push subscriptions deleted: {removed}");
    Ok(removed)
}

/// Deletes every subscription except the one with exactly `endpoint` (an unknown or
/// empty one keeps none); returns how many. Used when the owner logs out all other
/// devices (APP004).
pub async fn delete_others(
    conn: &mut sqlx::PgConnection,
    endpoint: &str,
) -> Result<u64, sqlx::Error> {
    let keep = if can_be_stored(endpoint) {
        endpoint
    } else {
        ""
    };
    let removed = sqlx::query("DELETE FROM push_subscriptions WHERE endpoint <> $1")
        .bind(keep)
        .execute(conn)
        .await?;
    Ok(removed.rows_affected())
}

/// Number of stored subscriptions.
pub async fn count(pool: &PgPool) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar("SELECT count(*) FROM push_subscriptions")
        .fetch_one(pool)
        .await
}

/// Stores the owner's zone for the scheduler when it differs from the stored one.
/// `zone` must already be a name that passed [`crate::tasks::timezone`]. Nothing is
/// written (and no lock is taken) when it is unchanged.
pub async fn remember_zone(pool: &PgPool, zone: &str) -> Result<(), sqlx::Error> {
    let stored: Option<String> = sqlx::query_scalar("SELECT time_zone FROM instance WHERE id = 1")
        .fetch_optional(pool)
        .await?;
    if stored.as_deref() != Some(zone) {
        sqlx::query("UPDATE instance SET time_zone = $1 WHERE id = 1")
            .bind(zone)
            .execute(pool)
            .await?;
        leptos::logging::log!("owner time zone updated");
    }
    Ok(())
}

/// The active tasks whose reminder fired within the last [`POPUP_HOURS`] hours (the
/// fire time is the due date plus the reminder time in the stored zone), the
/// earliest first, at most [`POPUP_MAX`]. `now` is Unix seconds (`None`: the
/// database clock). Read-only.
pub async fn due_reminders(pool: &PgPool, now: Option<i64>) -> Result<Vec<DueReminder>, TaskError> {
    let rows: Vec<(String, String, String, String)> = sqlx::query_as(
        "WITH c AS (SELECT COALESCE(to_timestamp($1::bigint::float8), now()) AS at)
         SELECT t.public_id::text, t.title,
                to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.remind_at, 'HH24:MI')
           FROM tasks t, instance i, c
          WHERE i.id = 1 AND t.completed_at IS NULL
            AND t.remind_at IS NOT NULL AND t.due_date IS NOT NULL
            AND ((t.due_date + t.remind_at) AT TIME ZONE i.time_zone) <= c.at
            AND ((t.due_date + t.remind_at) AT TIME ZONE i.time_zone)
                > c.at - make_interval(hours => $2::int)
          ORDER BY (t.due_date + t.remind_at) AT TIME ZONE i.time_zone, t.id
          LIMIT $3",
    )
    .bind(now)
    .bind(POPUP_HOURS)
    .bind(POPUP_MAX)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, due_date, time)| DueReminder {
            id,
            title,
            due_date,
            time,
        })
        .collect())
}
