//! The reminder scheduler (TK006, `design/reminders.md`, "Scheduler").
//!
//! [`run_once`] is one pass: a plain async function of the pool, a [`PushSender`]
//! and `now`, so tests drive it directly. [`spawn`] runs it every 30 seconds in the
//! background of the server; the same loop purges the expired undo snapshots of
//! deleted tasks (TK007).

use std::{collections::HashSet, sync::Arc, time::Duration};

use leptos::logging::{log, warn};
use sqlx::PgPool;

use super::{sender::PushSender, store};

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
    /// Pushes the push services accepted.
    pub delivered: u32,
    /// Pushes that failed (other status, no answer, refused).
    pub failed: u32,
    /// Subscriptions deleted because the push service answered 404 or 410.
    pub removed: u32,
}

/// A task selected for a reminder: internal id, title, due date and reminder time
/// (text), and whether it is stale.
type DueRow = (i64, String, String, String, bool);

/// One pass. In one transaction it selects the active tasks with a reminder whose
/// fire time (due date plus reminder time in the stored owner zone) has passed and
/// whose `reminded_for` is not their current due date, oldest first, at most
/// [`MAX_PER_RUN`], locked with `SKIP LOCKED`. A stale one is only marked. Every
/// other one is pushed to every subscription (a 404 or 410 answer deletes that
/// subscription; a subscription that cannot be reached is skipped for the rest of
/// the pass), and then marked `reminded_for = due_date`, committed together: a
/// reminder is sent at most once per due date (a crash before the commit may send
/// it twice, GAP-76). `now` is Unix seconds (`None`: the database clock).
pub async fn run_once<S: PushSender>(
    pool: &PgPool,
    sender: &S,
    now: Option<i64>,
) -> Result<RunReport, sqlx::Error> {
    let mut report = RunReport::default();
    let mut tx = pool.begin().await?;
    let due: Vec<DueRow> = sqlx::query_as(
        "WITH c AS (SELECT COALESCE(to_timestamp($1::bigint::float8), now()) AS at,
                           (SELECT time_zone FROM instance WHERE id = 1) AS zone)
         SELECT t.id, t.title, to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.remind_at, 'HH24:MI'),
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
    if due.is_empty() {
        return Ok(report);
    }
    let mut subscriptions = if due.iter().any(|row| !row.4) {
        store::all(&mut tx).await?
    } else {
        Vec::new()
    };
    let mut unreachable: HashSet<i64> = HashSet::new();
    for (id, title, _, time, stale) in due {
        if stale {
            report.stale += 1;
        } else {
            let payload =
                serde_json::json!({"title": format!("Due: {title}"), "time": time}).to_string();
            let mut gone = Vec::new();
            for subscription in &subscriptions {
                if unreachable.contains(&subscription.id) {
                    continue;
                }
                match sender.send(subscription, &payload).await {
                    Ok(200..=299) => {
                        report.delivered += 1;
                        store::mark_success(&mut tx, subscription.id).await?;
                    }
                    Ok(404 | 410) => gone.push(subscription.id),
                    Ok(status) => {
                        report.failed += 1;
                        warn!("push refused by the push service: status={status}");
                    }
                    Err(e) => {
                        report.failed += 1;
                        unreachable.insert(subscription.id);
                        warn!("push not sent: {e:?}");
                    }
                }
            }
            for sub_id in gone {
                store::delete(&mut tx, sub_id).await?;
                subscriptions.retain(|s| s.id != sub_id);
                report.removed += 1;
            }
            report.notified += 1;
        }
        sqlx::query("UPDATE tasks SET reminded_for = due_date WHERE id = $1")
            .bind(id)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    log!(
        "reminders: notified={} stale={} delivered={} failed={} removed_subscriptions={}",
        report.notified,
        report.stale,
        report.delivered,
        report.failed,
        report.removed
    );
    Ok(report)
}

/// Starts the background loop: one [`run_once`] every [`INTERVAL`] and the auth
/// cleanup every [`CLEANUP_INTERVAL`] (both the first time right away), for the life
/// of the server. Errors are logged and the loop goes on.
pub fn spawn<S: PushSender + 'static>(pool: PgPool, sender: Arc<S>) -> tokio::task::JoinHandle<()> {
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
                crate::auth::service::cleanup(&pool).await;
                last_cleanup = Some(tokio::time::Instant::now());
            }
            if let Err(e) = run_once(&pool, sender.as_ref(), None).await {
                warn!("reminder run failed: {e}");
            }
            // Undo snapshots of deleted tasks (TK007) expire after 60 seconds.
            if let Err(e) = crate::tasks::delete::purge_expired(&pool, None).await {
                warn!("undo purge failed: {e}");
            }
        }
    })
}
