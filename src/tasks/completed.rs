//! Old completed tasks (TK016, `design/task-model.md` "Old completed tasks"): the list
//! of the settings, the setting, and the removal of tasks checked more than a month
//! ago. Server-only. Titles are never logged.

use sqlx::{PgConnection, PgPool};

use super::{
    completed_api::{CompletedList, CompletedTask, LIST_MAX},
    error::TaskError,
    service::lock_instance,
    tag_store,
};

/// How long a completed task is kept, as SQL interval text. The list shows exactly the
/// tasks that are not removed yet.
const KEEP: &str = "1 month";
/// The pause before the first removal after an upgrade or after choosing `month`.
const GRACE: &str = "24 hours";
/// Tasks removed in one transaction.
const BATCH: i64 = 200;
/// Batches in one [`remove_old`] call; the rest waits for the next call.
const MAX_BATCHES: usize = 20;

/// The setting: `month` or `never`.
async fn keep(conn: &mut PgConnection) -> Result<String, TaskError> {
    Ok(
        sqlx::query_scalar("SELECT keep_completed FROM instance WHERE id = 1")
            .fetch_optional(conn)
            .await?
            .unwrap_or_else(|| "month".to_owned()),
    )
}

/// The completed tasks (subtasks too) checked in the last month, or all with `never`,
/// newest first, at most [`LIST_MAX`], with the day in `zone`. Read-only.
pub async fn list(pool: &PgPool, zone: &str, now: Option<i64>) -> Result<CompletedList, TaskError> {
    let mut conn = pool.acquire().await?;
    let keep = keep(&mut conn).await?;
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(
        "SELECT t.public_id::text, t.title,
                to_char(t.completed_at AT TIME ZONE $1, 'YYYY-MM-DD'), p.title
           FROM tasks t LEFT JOIN tasks p ON p.id = t.parent_id
          WHERE t.completed_at IS NOT NULL
            AND ($2 = 'never' OR t.completed_at
                 > COALESCE(to_timestamp($3::bigint::float8), clock_timestamp())
                   - $4::text::interval)
          ORDER BY t.completed_at DESC, t.id DESC
          LIMIT $5",
    )
    .bind(zone)
    .bind(&keep)
    .bind(now)
    .bind(KEEP)
    .bind(LIST_MAX as i64 + 1)
    .fetch_all(&mut *conn)
    .await?;
    let today: String = sqlx::query_scalar(
        "SELECT to_char(COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                        AT TIME ZONE $1, 'YYYY-MM-DD')",
    )
    .bind(zone)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let more = rows.len() > LIST_MAX;
    let handles: Vec<String> = rows.iter().take(LIST_MAX).map(|r| r.0.clone()).collect();
    let mut tags = tag_store::tags_of_tasks(&mut conn, &handles).await?;
    let tasks = rows
        .into_iter()
        .take(LIST_MAX)
        .map(|(id, title, completed_on, parent)| CompletedTask {
            tags: tags.remove(&id).unwrap_or_default(),
            id,
            title,
            completed_on,
            parent,
        })
        .collect();
    Ok(CompletedList {
        keep,
        tasks,
        more,
        today,
    })
}

/// Sets how long completed tasks are kept: `month` or `never` (`keep_invalid`).
/// Choosing `month` when it was `never` holds the removal back [`GRACE`], so a slip
/// can be taken back.
pub async fn set_keep(pool: &PgPool, raw: &str, now: Option<i64>) -> Result<(), TaskError> {
    if !matches!(raw, "month" | "never") {
        leptos::logging::warn!("keep setting rejected: code=keep_invalid");
        return Err(TaskError::KeepInvalid);
    }
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    sqlx::query(
        "UPDATE instance
            SET cleanup_after = CASE WHEN $1 = 'month' AND keep_completed = 'never'
                                     THEN COALESCE(to_timestamp($2::bigint::float8),
                                                   clock_timestamp()) + $3::text::interval
                                     ELSE cleanup_after END,
                keep_completed = $1
          WHERE id = 1",
    )
    .bind(raw)
    .bind(now)
    .bind(GRACE)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    leptos::logging::log!("keep completed tasks: {raw}");
    Ok(())
}

/// Removes the tasks checked more than a month ago at `now`, unless the setting is
/// `never` or the removal is held back (`cleanup_after`). A task goes with its
/// subtasks; it stays while one of them is open or checked within the month, while
/// its repeat rule is active, and a subtask stays with its parent. Tags that nothing
/// uses any more are removed. There is no undo. Runs in batches of [`BATCH`], each in
/// its own transaction under the instance lock, which checks everything again.
/// Returns the number of tasks removed, subtasks included.
pub async fn remove_old(pool: &PgPool, now: Option<i64>) -> Result<u64, TaskError> {
    let mut removed = 0;
    for _ in 0..MAX_BATCHES {
        let (count, full) = remove_batch(pool, now).await?;
        removed += count;
        if !full {
            break;
        }
    }
    if removed > 0 {
        leptos::logging::log!("old completed tasks removed: {removed}");
    }
    Ok(removed)
}

/// One batch of [`remove_old`]: the number removed, and whether the batch was full.
async fn remove_batch(pool: &PgPool, now: Option<i64>) -> Result<(u64, bool), TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "WITH clock AS (SELECT COALESCE(to_timestamp($1::bigint::float8), clock_timestamp())
                               AS now)
         SELECT t.id FROM tasks t, instance i, clock c
          WHERE i.id = 1 AND i.keep_completed = 'month'
            AND (i.cleanup_after IS NULL OR i.cleanup_after <= c.now)
            AND t.parent_id IS NULL
            AND t.completed_at <= c.now - $2::text::interval
            AND NOT EXISTS (SELECT 1 FROM task_recurrence r WHERE r.task_id = t.id AND r.active)
            AND NOT EXISTS (SELECT 1 FROM tasks s WHERE s.parent_id = t.id
                              AND (s.completed_at IS NULL
                                   OR s.completed_at > c.now - $2::text::interval))
          ORDER BY t.completed_at, t.id
          LIMIT $3",
    )
    .bind(now)
    .bind(KEEP)
    .bind(BATCH)
    .fetch_all(&mut *tx)
    .await?;
    if ids.is_empty() {
        return Ok((0, false));
    }
    let tags: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT tt.tag_id FROM task_tags tt JOIN tasks t ON t.id = tt.task_id
          WHERE t.id = ANY($1) OR t.parent_id = ANY($1)",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    let count: i64 = sqlx::query_scalar(
        "WITH gone AS (DELETE FROM tasks WHERE id = ANY($1) OR parent_id = ANY($1) RETURNING 1)
         SELECT count(*) FROM gone",
    )
    .bind(&ids)
    .fetch_one(&mut *tx)
    .await?;
    for tag in tags {
        tag_store::delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    Ok((u64::try_from(count).unwrap_or(0), ids.len() as i64 == BATCH))
}

/// Runs [`remove_old`] from the background loop and logs a failure.
pub async fn remove_old_logged(pool: &PgPool) {
    if let Err(e) = remove_old(pool, None).await {
        leptos::logging::warn!("old completed tasks not removed: code={}", e.code());
    }
}
