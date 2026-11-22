//! Deleting a task and undoing it (TK007, `design/deleting.md`).
//!
//! Deleting copies the task into `deleted_tasks` first: one task record of the
//! backup format version 1 (`design/backup-format.md`), plus the tags with their
//! names and ids and the ids of the events that paused it. The task is then removed
//! for real (links, recurrence and pauses cascade) and tags that nothing uses any
//! more are cleaned up. The undo re-creates the task with its old handle from the
//! snapshot. Everything runs in a transaction holding the instance lock. Handles,
//! tokens and titles are never logged.
//!
//! The snapshot is checked on undo with the backup's own rules
//! ([`crate::backup::check`]), exactly as if it were a restored file with one task.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use sqlx::{PgConnection, PgPool};

use super::{
    error::TaskError,
    events::MAX_EVENT_PAUSES,
    service::{MAX_ACTIVE_TASKS, MAX_TOTAL_TASKS, find_task, lock_instance},
    tag_store::{self, MAX_TAGS},
    tags::TagError,
    validation::parse_handle,
};
use crate::backup::{
    check,
    export::read_task,
    format::{FORMAT, VERSION},
    import::{insert_rule, insert_task},
    instant::with_zone,
    v1,
};

/// How long an undo token works, in seconds. The banner shows for 10 seconds; the
/// margin covers slow networks.
pub const UNDO_SECS: i64 = 60;

/// What the undo needs to bring a task back.
#[derive(Debug, Serialize, Deserialize)]
struct Snapshot {
    /// The task record of the backup format (its `tags` are tag ids).
    task: v1::Task,
    /// The task's tags with id and name, so a cleaned-up tag can be re-created.
    tags: Vec<v1::Tag>,
    /// Ids of the events that paused the task.
    events: Vec<String>,
}

/// Deletes the task `handle` for good and returns the undo token (a random UUID).
///
/// Order: the task is found (`task_gone` for a malformed or unknown handle,
/// nothing written), the snapshot is stored, the task is deleted, and tags left
/// with no task, custom view or event are deleted in the same transaction.
pub async fn delete_task(pool: &PgPool, handle: &str) -> Result<String, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = find_task(&mut tx, handle).await?;
    let task = read_task(&mut tx, id).await?.ok_or(TaskError::Gone)?;
    let snapshot = Snapshot {
        task,
        tags: snapshot_tags(&mut tx, id).await?,
        events: paused_by(&mut tx, id).await?,
    };
    let data = serde_json::to_string(&snapshot)
        .map_err(|e| TaskError::Internal(format!("snapshot: {e}")))?;
    let tag_ids: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM task_tags WHERE task_id = $1")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    let token: String = sqlx::query_scalar(
        "INSERT INTO deleted_tasks (data) VALUES ($1::text::jsonb) RETURNING token::text",
    )
    .bind(&data)
    .fetch_one(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for tag in tag_ids {
        tag_store::delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    leptos::logging::log!("task deleted: tags={}", snapshot.tags.len());
    Ok(token)
}

/// The tags of the task as backup records (id, name, creation instant).
async fn snapshot_tags(conn: &mut PgConnection, task_id: i64) -> Result<Vec<v1::Tag>, TaskError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(concat!(
        "SELECT g.public_id::text, g.name, ",
        "to_json(g.created_at AT TIME ZONE 'UTC') #>> '{}'",
        " FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE tt.task_id = $1 ORDER BY g.name_key, g.id"
    ))
    .bind(task_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, created)| v1::Tag {
            id: Some(id),
            name: Some(name),
            created_at: Some(with_zone(&created)),
        })
        .collect())
}

/// The ids of the events that pause the task.
async fn paused_by(conn: &mut PgConnection, task_id: i64) -> Result<Vec<String>, TaskError> {
    Ok(sqlx::query_scalar(
        "SELECT e.public_id::text FROM event_pauses p JOIN events e ON e.id = p.event_id
          WHERE p.task_id = $1 ORDER BY e.id",
    )
    .bind(task_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// Logs an undo that failed (the code only) and returns [`TaskError::UndoGone`].
fn undo_gone() -> TaskError {
    leptos::logging::warn!("undo failed: code=undo_gone");
    TaskError::UndoGone
}

/// Brings the task of the undo token back.
///
/// The token is single use: its row is deleted in the same transaction that
/// re-creates the task, so a second call finds nothing. A malformed, unknown, used
/// or expired (older than [`UNDO_SECS`]) token is `undo_gone`. The task comes back
/// with its old handle (`undo_gone` if a task has that handle again), its tags
/// (found by id, else by name, else re-created with the old id), and the pauses of
/// the events that still exist. Limits as for a create: `task_total`, `task_limit`
/// (only for an unchecked task), `tag_limit`; on any error nothing changes and the
/// token stays valid until it expires. `now` is Unix seconds (`None`: the database
/// clock).
pub async fn undo_delete_task(
    pool: &PgPool,
    token: &str,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let Some(token) = parse_handle(token) else {
        return Err(undo_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let found: Option<(String, i64)> = sqlx::query_as(
        "WITH c AS (SELECT COALESCE(to_timestamp($2::bigint::float8), clock_timestamp()) AS at)
         DELETE FROM deleted_tasks d USING c
          WHERE d.token = $1::uuid
            AND d.deleted_at > c.at - make_interval(secs => $3::float8)
      RETURNING d.data::text, extract(epoch FROM c.at)::bigint",
    )
    .bind(&token)
    .bind(now)
    .bind(UNDO_SECS as f64)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((data, seconds)) = found else {
        return Err(undo_gone());
    };
    let snapshot: Snapshot = serde_json::from_str(&data).map_err(|_| undo_gone())?;
    let backup = v1::Backup {
        format: FORMAT.to_owned(),
        version: VERSION,
        tags: snapshot.tags,
        tasks: vec![snapshot.task],
        ..v1::Backup::default()
    };
    let checked = check::check(&backup, seconds).map_err(|_| undo_gone())?;
    let task = checked.tasks.first().ok_or_else(undo_gone)?;
    check_room(&mut tx, task.completed_at.is_none()).await?;
    let taken: bool =
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tasks WHERE public_id = $1::uuid)")
            .bind(&task.id)
            .fetch_one(&mut *tx)
            .await?;
    if taken {
        return Err(undo_gone());
    }
    let tag_ids = relink_tags(&mut tx, &checked.tags).await?;
    let id = insert_task(&mut tx, task).await?;
    if let Some(rule) = &task.recurrence {
        insert_rule(&mut tx, id, rule).await?;
    }
    let tags: Vec<i64> = task.tags.iter().map(|t| tag_ids[t]).collect();
    sqlx::query(
        "INSERT INTO task_tags (task_id, tag_id) SELECT $1, t FROM unnest($2::bigint[]) AS t
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&tags)
    .execute(&mut *tx)
    .await?;
    if task.recurrence.is_some_and(|r| r.active) {
        restore_pauses(&mut tx, id, &snapshot.events).await?;
    }
    mark_passed_reminder(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!("task restored");
    Ok(())
}

/// The task limits for a task coming back: the total, and the active limit when
/// the task is unchecked.
async fn check_room(conn: &mut PgConnection, active_task: bool) -> Result<(), TaskError> {
    let (total, active): (i64, i64) =
        sqlx::query_as("SELECT count(*), count(*) FILTER (WHERE completed_at IS NULL) FROM tasks")
            .fetch_one(&mut *conn)
            .await?;
    if total >= MAX_TOTAL_TASKS {
        leptos::logging::warn!("undo failed: code=task_total");
        return Err(TaskError::TotalReached);
    }
    if active_task && active >= MAX_ACTIVE_TASKS {
        leptos::logging::warn!("undo failed: code=task_limit");
        return Err(TaskError::LimitReached);
    }
    Ok(())
}

/// Finds the snapshot's tags (by id, then by name) and re-creates the missing ones
/// with their old ids. Returns the tag's public id to internal id. A tag that exists
/// under another id but the same name is used, so the unique name holds. The
/// number of tags after the undo is checked against [`MAX_TAGS`] first
/// (`tag_limit`), so nothing is created on failure.
async fn relink_tags(
    conn: &mut PgConnection,
    tags: &[check::CheckedTag],
) -> Result<HashMap<String, i64>, TaskError> {
    let mut ids = HashMap::new();
    let mut missing = Vec::new();
    for tag in tags {
        let found: Option<i64> = sqlx::query_scalar(
            "SELECT id FROM tags WHERE public_id = $1::uuid OR name_key = $2
              ORDER BY (public_id = $1::uuid) DESC LIMIT 1",
        )
        .bind(&tag.id)
        .bind(&tag.key)
        .fetch_optional(&mut *conn)
        .await?;
        match found {
            Some(id) => {
                ids.insert(tag.id.clone(), id);
            }
            None => missing.push(tag),
        }
    }
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(&mut *conn)
        .await?;
    if total + missing.len() as i64 > MAX_TAGS {
        leptos::logging::warn!("undo failed: code=tag_limit");
        return Err(TagError::Limit.into());
    }
    for tag in missing {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO tags (public_id, name, name_key, created_at)
             VALUES ($1::uuid, $2, $3, COALESCE($4::text::timestamptz, clock_timestamp()))
             RETURNING id",
        )
        .bind(&tag.id)
        .bind(&tag.name)
        .bind(&tag.key)
        .bind(&tag.created_at)
        .fetch_one(&mut *conn)
        .await?;
        ids.insert(tag.id.clone(), id);
    }
    Ok(ids)
}

/// Pauses the task again for the events that still exist and have room (an event
/// pauses at most [`MAX_EVENT_PAUSES`] tasks).
async fn restore_pauses(
    conn: &mut PgConnection,
    task_id: i64,
    events: &[String],
) -> Result<(), TaskError> {
    let handles: Vec<String> = events.iter().filter_map(|e| parse_handle(e)).collect();
    sqlx::query(
        "INSERT INTO event_pauses (event_id, task_id)
         SELECT e.id, $1 FROM events e
          WHERE e.public_id = ANY($2::uuid[])
            AND (SELECT count(*) FROM event_pauses p WHERE p.event_id = e.id) < $3",
    )
    .bind(task_id)
    .bind(&handles)
    .bind(MAX_EVENT_PAUSES as i64)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Marks the task's reminder as sent when its fire time has passed (as a restore
/// does), so an undo never sends a burst of notifications; a reminder still in the
/// future stays due.
async fn mark_passed_reminder(conn: &mut PgConnection, task_id: i64) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE tasks SET reminded_for = due_date
          WHERE id = $1 AND remind_at IS NOT NULL AND due_date IS NOT NULL
            AND ((due_date + remind_at) AT TIME ZONE
                    (SELECT time_zone FROM instance WHERE id = 1)) <= now()",
    )
    .bind(task_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Deletes the undo snapshots older than [`UNDO_SECS`] and returns how many it
/// removed. Called by the scheduler loop. `now` is Unix seconds (`None`: the
/// database clock).
pub async fn purge_expired(pool: &PgPool, now: Option<i64>) -> Result<u64, sqlx::Error> {
    let removed = sqlx::query(
        "DELETE FROM deleted_tasks
          WHERE deleted_at <= COALESCE(to_timestamp($1::bigint::float8), clock_timestamp())
                              - make_interval(secs => $2::float8)",
    )
    .bind(now)
    .bind(UNDO_SECS as f64)
    .execute(pool)
    .await?
    .rows_affected();
    if removed > 0 {
        leptos::logging::log!("undo snapshots purged: count={removed}");
    }
    Ok(removed)
}
