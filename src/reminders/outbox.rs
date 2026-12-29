//! Notifications of the action "Notify my devices" (TK014, `design/timer.md`). An
//! action only writes a row, in the same transaction as its other changes; the loop
//! here sends it afterwards, at most once.

use std::{collections::HashSet, sync::Arc, time::Duration};

use leptos::logging::warn;
use sqlx::{PgConnection, PgPool};

use super::{
    scheduler::{RunReport, STALE_HOURS, send_to_all},
    sender::PushSender,
    store,
};
use crate::storage::file::Storage;

/// Time between two passes.
pub const INTERVAL: Duration = Duration::from_secs(5);
/// Most notifications sent in one pass; more are left for the next pass.
pub const MAX_PER_RUN: i64 = 50;

/// Queues a notification with the title the task (internal id) has now and the fixed
/// text `body`. One that still waits for the same task is replaced.
pub async fn add(
    conn: &mut PgConnection,
    task_id: i64,
    body: &str,
    now: Option<i64>,
) -> Result<(), sqlx::Error> {
    sqlx::query(
        "INSERT INTO action_notifications (task_id, title, body, created_at)
         SELECT id, title, $2, COALESCE(to_timestamp($3::bigint::float8), clock_timestamp())
           FROM tasks WHERE id = $1
         ON CONFLICT (task_id) DO UPDATE
            SET title = EXCLUDED.title, body = EXCLUDED.body, created_at = EXCLUDED.created_at",
    )
    .bind(task_id)
    .bind(body)
    .bind(now)
    .execute(conn)
    .await?;
    Ok(())
}

/// One pass: takes the waiting notifications out of the queue, the oldest first, and
/// then sends each to every subscribed device. One that waited more than
/// [`STALE_HOURS`] is dropped. If the server stops in between, they are lost rather than
/// sent twice.
pub async fn send_waiting<S: PushSender>(
    pool: &PgPool,
    storage: &Storage,
    sender: &S,
    now: Option<i64>,
) -> Result<RunReport, sqlx::Error> {
    let mut report = RunReport::default();
    let mut waiting: Vec<(String, String, bool, i64)> = sqlx::query_as(
        "DELETE FROM action_notifications WHERE task_id IN
            (SELECT task_id FROM action_notifications ORDER BY created_at, task_id
              LIMIT $3 FOR UPDATE SKIP LOCKED)
      RETURNING title, body,
                COALESCE(to_timestamp($1::bigint::float8), clock_timestamp()) - created_at
                    > make_interval(hours => $2::int),
                (extract(epoch FROM created_at) * 1000000)::bigint",
    )
    .bind(now)
    .bind(STALE_HOURS)
    .bind(MAX_PER_RUN)
    .fetch_all(pool)
    .await?;
    waiting.sort_by_key(|row| row.3);
    let mut unreachable = HashSet::new();
    for (title, body, stale, _) in waiting {
        if stale {
            report.stale += 1;
            continue;
        }
        let subscriptions = match storage.read(store::all).await {
            Ok(subscriptions) => subscriptions,
            Err(e) => {
                warn!("action notification not sent: {e}");
                continue;
            }
        };
        let payload = serde_json::json!({"title": title, "body": body}).to_string();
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
    if report != RunReport::default() {
        report.log("action notifications");
    }
    Ok(report)
}

/// Starts the background loop: one [`send_waiting`] every [`INTERVAL`] for the life of
/// the server. It has a loop of its own, so a slow push service holds up neither timers
/// nor reminders.
pub fn spawn<S: PushSender + 'static>(
    pool: PgPool,
    storage: Storage,
    sender: Arc<S>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if let Err(e) = send_waiting(&pool, &storage, sender.as_ref(), None).await {
                warn!("action notifications failed: {e}");
            }
        }
    })
}
