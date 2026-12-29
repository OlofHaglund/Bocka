//! The reminder scheduler (TK006, `design/reminders.md`, "Scheduler").
//!
//! [`run_once`] is one pass: a plain async function of the pool, the storage, a
//! [`PushSender`] and `now`, so tests drive it directly. [`spawn`] runs it every 30 seconds in the
//! background of the server; the same loop purges the expired undo snapshots of
//! deleted tasks (TK007).

use std::{collections::HashSet, sync::Arc, time::Duration};

use leptos::logging::{log, warn};
use sqlx::PgPool;

use super::{
    sender::PushSender,
    store::{self, Subscription},
};
use crate::{
    clock,
    storage::{StorageError, file::Storage},
};

/// Time between two passes.
pub const INTERVAL: Duration = Duration::from_secs(30);
/// Time between two cleanups of expired sessions and old login attempts.
pub const CLEANUP_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Most tasks handled in one pass; more are left for the next pass.
pub const MAX_PER_RUN: i64 = 50;
/// A reminder whose fire time is older than this many hours is only marked, not sent.
pub const STALE_HOURS: i32 = 24;

/// What one pass did (counts only, never titles).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct RunReport {
    /// Tasks whose reminder was sent (to every subscription).
    pub notified: u32,
    /// Tasks whose reminder was over [`STALE_HOURS`] old: marked, not sent.
    pub stale: u32,
    /// Tasks completed, moved or deleted after they were marked: not sent.
    pub skipped: u32,
    /// Pushes the push services accepted.
    pub delivered: u32,
    /// Pushes that failed (other status, no answer, refused).
    pub failed: u32,
    /// Subscriptions deleted because the push service answered 404 or 410.
    pub removed: u32,
}

impl RunReport {
    /// Logs the counts of a pass, named `what`.
    pub(super) fn log(&self, what: &str) {
        log!(
            "{what}: notified={} stale={} skipped={} delivered={} failed={} removed_subscriptions={}",
            self.notified,
            self.stale,
            self.skipped,
            self.delivered,
            self.failed,
            self.removed
        );
    }
}

/// A task selected for a reminder: internal id, due date and reminder time (text),
/// and whether it is stale.
type DueRow = (i64, String, String, bool);

/// One pass. `now` is Unix seconds (`None`: the database clock).
///
/// First, in one short transaction, it marks what is due (`mark_due`). Then it
/// sends, without holding any lock, so an edit never waits for a push service. Right
/// before each one is sent the task is read again: if it was completed, moved or
/// deleted meanwhile, nothing is sent. So a reminder is sent at most once per due
/// date. If the server stops between the two steps the push is lost; the popup in
/// the app still shows the reminder.
///
/// Every reminder goes to every subscription, read anew each time, because a device
/// may have logged out meanwhile. A 404 or 410 answer deletes that subscription; one
/// that cannot be reached is skipped for the rest of the pass. A database error
/// while sending is logged and the pass goes on, since the tasks are marked already.
pub async fn run_once<S: PushSender>(
    pool: &PgPool,
    storage: &Storage,
    sender: &S,
    now: Option<i64>,
) -> Result<RunReport, sqlx::Error> {
    let mut report = RunReport::default();
    let due = mark_due(pool, now).await?;
    if due.is_empty() {
        return Ok(report);
    }
    let mut unreachable: HashSet<String> = HashSet::new();
    for (id, due_date, time, stale) in due {
        if stale {
            report.stale += 1;
            continue;
        }
        let title = match still_due(pool, id, &due_date, &time).await {
            Ok(Some(title)) => title,
            Ok(None) => {
                report.skipped += 1;
                continue;
            }
            Err(e) => {
                warn!("reminder not sent: {e}");
                continue;
            }
        };
        let subscriptions = match storage.read(store::all).await {
            Ok(subscriptions) => subscriptions,
            Err(e) => {
                warn!("reminder not sent: {e}");
                continue;
            }
        };
        let payload =
            serde_json::json!({"title": format!("Due: {title}"), "time": time}).to_string();
        send_to_all(
            storage,
            sender,
            &subscriptions,
            &payload,
            &mut unreachable,
            &mut report,
        )
        .await;
        report.notified += 1;
    }
    report.log("reminders");
    Ok(report)
}

/// Sends one `payload` to every device of `subscriptions` and counts the answers in
/// `report`. A 404 or 410 deletes the subscription; a device that cannot be reached is
/// added to `unreachable` and skipped from then on.
pub(super) async fn send_to_all<S: PushSender>(
    storage: &Storage,
    sender: &S,
    subscriptions: &[Subscription],
    payload: &str,
    unreachable: &mut HashSet<String>,
    report: &mut RunReport,
) {
    for subscription in subscriptions {
        if unreachable.contains(&subscription.endpoint) {
            continue;
        }
        let stored = match sender.send(subscription, payload).await {
            Ok(200..=299) => {
                report.delivered += 1;
                record(storage, &subscription.endpoint, true).await
            }
            Ok(404 | 410) => {
                report.removed += 1;
                record(storage, &subscription.endpoint, false).await
            }
            Ok(status) => {
                report.failed += 1;
                warn!("push refused by the push service: status={status}");
                Ok(())
            }
            Err(e) => {
                report.failed += 1;
                unreachable.insert(subscription.endpoint.clone());
                warn!("push not sent: {e:?}");
                Ok(())
            }
        };
        if let Err(e) = stored {
            warn!("push result not stored: {e}");
        }
    }
}

/// Selects the active tasks with a reminder whose fire time (due date plus reminder
/// time in the stored owner zone) has passed and whose `reminded_for` is not their
/// current due date, oldest first, at most [`MAX_PER_RUN`], locked with `SKIP
/// LOCKED`, and marks them `reminded_for = due_date` in the same transaction.
async fn mark_due(pool: &PgPool, now: Option<i64>) -> Result<Vec<DueRow>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    let due: Vec<DueRow> = sqlx::query_as(
        "WITH c AS (SELECT COALESCE(to_timestamp($1::bigint::float8), now()) AS at,
                           (SELECT time_zone FROM instance WHERE id = 1) AS zone)
         SELECT t.id, to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.remind_at, 'HH24:MI'),
                c.at - ((t.due_date + t.remind_at) AT TIME ZONE c.zone)
                    > make_interval(hours => $2::int)
           FROM tasks t, c
          WHERE t.completed_at IS NULL AND t.remind_at IS NOT NULL AND t.due_date IS NOT NULL
            AND t.reminded_for IS DISTINCT FROM t.due_date
            AND ((t.due_date + t.remind_at) AT TIME ZONE c.zone) <= c.at
          ORDER BY (t.due_date + t.remind_at) AT TIME ZONE c.zone, t.id
          LIMIT $3
            FOR UPDATE OF t SKIP LOCKED",
    )
    .bind(now)
    .bind(STALE_HOURS)
    .bind(MAX_PER_RUN)
    .fetch_all(&mut *tx)
    .await?;
    let ids: Vec<i64> = due.iter().map(|row| row.0).collect();
    sqlx::query("UPDATE tasks SET reminded_for = due_date WHERE id = ANY($1)")
        .bind(&ids)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(due)
}

/// The current title of a marked task; `None` when the task is completed, deleted, or has another due date or reminder time than when it was
/// marked.
async fn still_due(
    pool: &PgPool,
    id: i64,
    due_date: &str,
    time: &str,
) -> Result<Option<String>, sqlx::Error> {
    sqlx::query_scalar(
        "SELECT title FROM tasks
          WHERE id = $1 AND completed_at IS NULL AND reminded_for = due_date
            AND to_char(due_date, 'YYYY-MM-DD') = $2 AND to_char(remind_at, 'HH24:MI') = $3",
    )
    .bind(id)
    .bind(due_date)
    .bind(time)
    .fetch_optional(pool)
    .await
}

/// Stores the answer for a subscription: delivered, or gone (it is deleted).
async fn record(storage: &Storage, endpoint: &str, delivered: bool) -> Result<(), StorageError> {
    let endpoint = endpoint.to_owned();
    storage
        .write(move |tx| {
            if delivered {
                store::mark_success(tx, &endpoint, clock::now())
            } else {
                store::remove(tx, &endpoint).map(drop)
            }
        })
        .await
}

/// Starts the background loop: one [`run_once`] every [`INTERVAL`] and the auth
/// cleanup every [`CLEANUP_INTERVAL`] (both the first time right away), for the life
/// of the server. Errors are logged and the loop goes on.
pub fn spawn<S: PushSender + 'static>(
    pool: PgPool,
    storage: Storage,
    sender: Arc<S>,
) -> tokio::task::JoinHandle<()> {
    log!(
        "reminder scheduler started (every {} s)",
        INTERVAL.as_secs()
    );
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_cleanup: Option<tokio::time::Instant> = None;
        loop {
            ticker.tick().await;
            // Expired sessions and old login attempts, also when nobody logs in.
            if last_cleanup.is_none_or(|at| at.elapsed() >= CLEANUP_INTERVAL) {
                crate::auth::service::cleanup(&storage).await;
                // Tasks checked more than a month ago (TK016).
                crate::tasks::completed::remove_old_logged(&pool).await;
                last_cleanup = Some(tokio::time::Instant::now());
            }
            if let Err(e) = run_once(&pool, &storage, sender.as_ref(), None).await {
                warn!("reminder run failed: {e}");
            }
            // Undo snapshots of deleted tasks (TK007) expire after 60 seconds.
            if let Err(e) = crate::tasks::delete::purge_expired(&pool, None).await {
                warn!("undo purge failed: {e}");
            }
        }
    })
}
