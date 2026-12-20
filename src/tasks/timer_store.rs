//! Database side of task timers (TK013, `design/timer.md`): start, stop, the data for
//! the page, and the background loop that runs the actions when the time is up.
//!
//! `now` is Unix seconds (`None`: the database clock). Titles are never logged.

use std::time::Duration;

use leptos::logging::{log, warn};
use sqlx::{Acquire, PgConnection, PgPool};

use super::{
    action_store,
    api::TaskDetail,
    edit::load_detail,
    error::TaskError,
    service::{find_task, lock_instance},
    timers::{EndedTimer, RunningTimer, TimerError, TimerStatus, parse_minutes},
    validation::parse_date,
};

/// Time between two looks for timers whose time is up.
pub const INTERVAL: Duration = Duration::from_secs(5);
/// Most timers ended in one pass; more are left for the next pass.
pub const MAX_PER_RUN: i64 = 50;
/// How long the popup shows a timer that ended.
pub const POPUP_HOURS: i32 = 12;
/// Most ended timers in the popup.
pub const POPUP_MAX: i64 = 50;

/// Starts the timer of the task `handle`, or starts it over.
pub async fn start(
    pool: &PgPool,
    handle: &str,
    minutes: &str,
    now: Option<i64>,
) -> Result<TaskDetail, TaskError> {
    let minutes =
        parse_minutes(minutes).inspect_err(|e| warn!("timer rejected: code={}", e.code()))?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = find_task(&mut tx, handle).await?;
    let completed: bool =
        sqlx::query_scalar("SELECT completed_at IS NOT NULL FROM tasks WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
    if completed {
        return Err(TimerError::Checked.into());
    }
    sqlx::query(
        "INSERT INTO task_timers (task_id, minutes, ends_at)
         VALUES ($1, $2, COALESCE(to_timestamp($3::bigint::float8), clock_timestamp())
                         + make_interval(mins => $2))
         ON CONFLICT (task_id) DO UPDATE
            SET minutes = EXCLUDED.minutes, ends_at = EXCLUDED.ends_at,
                ended_at = NULL, failed = NULL",
    )
    .bind(id)
    .bind(minutes)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    let detail = load_detail(&mut tx, id).await?;
    tx.commit().await?;
    log!("timer started: minutes={minutes}");
    Ok(detail)
}

/// Stops the timer of the task `handle`; its actions don't run.
pub async fn stop(pool: &PgPool, handle: &str) -> Result<TaskDetail, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = find_task(&mut tx, handle).await?;
    stop_tasks(&mut tx, &[id]).await?;
    let detail = load_detail(&mut tx, id).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Stops the timers of the tasks (internal ids) and takes ended ones out of the popup:
/// the owner stopped them or checked the task.
pub(super) async fn stop_tasks(conn: &mut PgConnection, ids: &[i64]) -> Result<(), TaskError> {
    let stopped = sqlx::query(
        "UPDATE task_timers SET ends_at = NULL, ended_at = NULL, failed = NULL
          WHERE task_id = ANY($1) AND (ends_at IS NOT NULL OR ended_at IS NOT NULL)",
    )
    .bind(ids)
    .execute(conn)
    .await?
    .rows_affected();
    if stopped > 0 {
        log!("timers stopped: count={stopped}");
    }
    Ok(())
}

/// The length of the task's latest timer in minutes.
pub(super) async fn minutes(
    conn: &mut PgConnection,
    task_id: i64,
) -> Result<Option<i32>, TaskError> {
    Ok(
        sqlx::query_scalar("SELECT minutes FROM task_timers WHERE task_id = $1")
            .bind(task_id)
            .fetch_optional(conn)
            .await?,
    )
}

/// Stores the length of a timer that does not run, for a restored task.
pub(crate) async fn insert_minutes(
    conn: &mut PgConnection,
    task_id: i64,
    minutes: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO task_timers (task_id, minutes) VALUES ($1, $2)")
        .bind(task_id)
        .bind(minutes)
        .execute(conn)
        .await?;
    Ok(())
}

/// The running timers and the recently ended ones of active tasks. Read-only.
pub async fn status(pool: &PgPool, now: Option<i64>) -> Result<TimerStatus, TaskError> {
    let mut tx = pool.begin().await?;
    let now: i64 = match now {
        Some(now) => now,
        None => {
            sqlx::query_scalar("SELECT floor(extract(epoch FROM clock_timestamp()))::bigint")
                .fetch_one(&mut *tx)
                .await?
        }
    };
    let running: Vec<(String, i64)> = sqlx::query_as(
        "SELECT t.public_id::text, floor(extract(epoch FROM r.ends_at))::bigint
           FROM task_timers r JOIN tasks t ON t.id = r.task_id
          WHERE r.ends_at IS NOT NULL AND t.completed_at IS NULL
          ORDER BY r.ends_at, t.id",
    )
    .fetch_all(&mut *tx)
    .await?;
    let ended: Vec<(String, String, i64, Option<String>)> = sqlx::query_as(
        "SELECT t.public_id::text, t.title, floor(extract(epoch FROM r.ended_at))::bigint, r.failed
           FROM task_timers r JOIN tasks t ON t.id = r.task_id
          WHERE r.ended_at > to_timestamp($1::bigint::float8) - make_interval(hours => $2::int)
            AND t.completed_at IS NULL
          ORDER BY r.ended_at DESC, t.id DESC LIMIT $3",
    )
    .bind(now)
    .bind(POPUP_HOURS)
    .bind(POPUP_MAX)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(TimerStatus {
        now,
        running: running
            .into_iter()
            .map(|(task, ends_at)| RunningTimer { task, ends_at })
            .collect(),
        ended: ended
            .into_iter()
            .map(|(task, title, ended_at, failed)| EndedTimer {
                task,
                title,
                ended_at,
                failed,
            })
            .collect(),
    })
}

/// Ends every timer whose time is up, the earliest first, and runs its actions; returns
/// how many ended. Each timer has its own transaction under the instance lock, which
/// also marks it as ended, so it runs once even when the server stops halfway. A
/// database error leaves that timer for the next pass and the others go on.
pub async fn run_due(pool: &PgPool, now: Option<i64>) -> Result<u32, TaskError> {
    let due: Vec<i64> = sqlx::query_scalar(
        "SELECT task_id FROM task_timers
          WHERE ends_at <= COALESCE(to_timestamp($1::bigint::float8), clock_timestamp())
          ORDER BY ends_at, task_id LIMIT $2",
    )
    .bind(now)
    .bind(MAX_PER_RUN)
    .fetch_all(pool)
    .await?;
    let mut ended = 0;
    for task in due {
        match end(pool, task, now).await {
            Ok(true) => ended += 1,
            Ok(false) => {}
            Err(e) => warn!("timer not ended: {e}"),
        }
    }
    Ok(ended)
}

/// Ends the timer of the task `id` if it is still due (it may have been stopped or
/// started over meanwhile) and runs its actions, all of them or none. When a limit or
/// rule refuses them, the timer ends anyway with the error code for the popup.
async fn end(pool: &PgPool, id: i64, now: Option<i64>) -> Result<bool, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let today: Option<String> = sqlx::query_scalar(
        "WITH c AS (SELECT COALESCE(to_timestamp($2::bigint::float8), clock_timestamp()) AS at)
         UPDATE task_timers SET ends_at = NULL, ended_at = c.at, failed = NULL
           FROM c, instance i
          WHERE task_id = $1 AND ends_at <= c.at AND i.id = 1
      RETURNING to_char((c.at AT TIME ZONE i.time_zone)::date, 'YYYY-MM-DD')",
    )
    .bind(id)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(today) = today else {
        return Ok(false);
    };
    let today = parse_date(&today)
        .ok()
        .flatten()
        .ok_or_else(|| TaskError::Internal("today is not a date".into()))?;
    let mut actions = tx.begin().await?;
    match action_store::run_timer_ended(&mut actions, id, today, now).await {
        Ok(()) => actions.commit().await?,
        Err(e @ TaskError::Internal(_)) => return Err(e),
        Err(e) => {
            actions.rollback().await?;
            warn!("timer actions refused: code={}", e.code());
            sqlx::query("UPDATE task_timers SET failed = $2 WHERE task_id = $1")
                .bind(id)
                .bind(e.code())
                .execute(&mut *tx)
                .await?;
            action_store::notify_timer_refused(&mut tx, id, now).await?;
        }
    }
    tx.commit().await?;
    log!("timer ended");
    Ok(true)
}

/// Starts the background loop: one [`run_due`] every [`INTERVAL`], the first right away,
/// for the life of the server. Errors are logged and the loop goes on.
pub fn spawn(pool: PgPool) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if let Err(e) = run_due(&pool, None).await {
                warn!("timer run failed: {e}");
            }
        }
    })
}
