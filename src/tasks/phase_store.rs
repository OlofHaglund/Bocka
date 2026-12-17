//! Database use cases for event phases (EV001 update, `design/events.md`
//! "Phases"): setting a task's phase in an event from the detail view, writing the
//! phase of a new task, and reading the phases for the detail view and the event
//! view.
//!
//! The phase is stored per task and event in `event_task_phases`; no row is
//! `before`. A task is part of an event when it has one of the event's tags or one
//! of their sub tags (TA003), the same rule as the event view's list. All SQL is
//! fixed text with bound parameters; handles are never logged.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::{
    api::{TaskDetail, TaskEvent},
    edit::load_detail,
    error::TaskError,
    phases::Phase,
    service::find_task,
    validation::parse_handle,
};

/// The condition that the task `t` is part of the event `e`: it has one of the
/// event's tags or one of their sub tags (the event view's predicate, TA003).
macro_rules! member {
    () => {
        "EXISTS (SELECT 1 FROM event_tags et JOIN tags k ON k.id = et.tag_id,
                        task_tags tt JOIN tags g ON g.id = tt.tag_id
                  WHERE et.event_id = e.id AND tt.task_id = t.id
                    AND (g.id = k.id OR starts_with(g.name_key, k.name_key || '/')))"
    };
}

/// Logs a missing event (never the handle) and returns [`TaskError::EventGone`].
fn event_gone() -> TaskError {
    leptos::logging::warn!("event gone");
    TaskError::EventGone
}

/// The internal id of the event named by `handle`; malformed or unknown is `None`.
async fn find_event(conn: &mut PgConnection, handle: &str) -> Result<Option<i64>, TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Ok(None);
    };
    Ok(
        sqlx::query_scalar("SELECT id FROM events WHERE public_id = $1::uuid")
            .bind(handle)
            .fetch_optional(&mut *conn)
            .await?,
    )
}

/// Stores `phase` for the task `task_id` in the event `event_id` without a
/// membership check (the caller knows the task is part of the event): `before`
/// deletes the row, every other phase inserts or replaces it.
pub(super) async fn write(
    conn: &mut PgConnection,
    event_id: i64,
    task_id: i64,
    phase: Phase,
) -> Result<(), TaskError> {
    if phase == Phase::Before {
        sqlx::query("DELETE FROM event_task_phases WHERE event_id = $1 AND task_id = $2")
            .bind(event_id)
            .bind(task_id)
            .execute(&mut *conn)
            .await?;
    } else {
        sqlx::query(
            "INSERT INTO event_task_phases (event_id, task_id, phase) VALUES ($1, $2, $3)
             ON CONFLICT (event_id, task_id) DO UPDATE SET phase = EXCLUDED.phase",
        )
        .bind(event_id)
        .bind(task_id)
        .bind(phase.as_str())
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Writes the phase row of a new task (the create form of an event view): only
/// when `event` names an event and the task is part of it, checked in the same
/// statement that writes; `before` writes nothing. Returns whether a row was
/// written. An unknown or malformed handle writes nothing and is no error.
pub(super) async fn write_if_member(
    conn: &mut PgConnection,
    event: &str,
    task_id: i64,
    phase: Phase,
) -> Result<bool, TaskError> {
    if phase == Phase::Before {
        return Ok(false);
    }
    let Some(handle) = parse_handle(event) else {
        return Ok(false);
    };
    let written = sqlx::query(concat!(
        "INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT e.id, t.id, $3 FROM events e, tasks t
          WHERE e.public_id = $1::uuid AND t.id = $2 AND ",
        member!(),
        " ON CONFLICT (event_id, task_id) DO UPDATE SET phase = EXCLUDED.phase"
    ))
    .bind(handle)
    .bind(task_id)
    .bind(phase.as_str())
    .execute(&mut *conn)
    .await?
    .rows_affected();
    Ok(written > 0)
}

/// Sets the phase of the task `task` in the event `event` (both handles) and
/// returns the task as saved (`set_task_event_phase`).
///
/// Order: the phase word ([`Phase::parse`], else `event_phase`), the task
/// (`task_gone`), the event (`event_gone`), then in one statement the membership
/// check and the write (`event_not_member` when the task is not part of the
/// event). `before` deletes the row. Nothing is written on any error.
pub async fn set_phase(
    pool: &PgPool,
    task: &str,
    event: &str,
    phase: &str,
) -> Result<TaskDetail, TaskError> {
    let Some(phase) = Phase::parse(phase) else {
        leptos::logging::warn!("phase rejected: code=event_phase length={}", phase.len());
        return Err(TaskError::EventPhase);
    };
    let mut tx = pool.begin().await?;
    let task_id = find_task(&mut tx, task).await?;
    let event_id = find_event(&mut tx, event).await?.ok_or_else(event_gone)?;
    let changed = if phase == Phase::Before {
        let members: i64 = sqlx::query_scalar(concat!(
            "WITH m AS (SELECT e.id AS event_id, t.id AS task_id FROM events e, tasks t
                         WHERE e.id = $1 AND t.id = $2 AND ",
            member!(),
            "), d AS (DELETE FROM event_task_phases p USING m
                       WHERE p.event_id = m.event_id AND p.task_id = m.task_id)
             SELECT count(*) FROM m"
        ))
        .bind(event_id)
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;
        members > 0
    } else {
        sqlx::query(concat!(
            "INSERT INTO event_task_phases (event_id, task_id, phase)
             SELECT e.id, t.id, $3 FROM events e, tasks t
              WHERE e.id = $1 AND t.id = $2 AND ",
            member!(),
            " ON CONFLICT (event_id, task_id) DO UPDATE SET phase = EXCLUDED.phase"
        ))
        .bind(event_id)
        .bind(task_id)
        .bind(phase.as_str())
        .execute(&mut *tx)
        .await?
        .rows_affected()
            > 0
    };
    if !changed {
        leptos::logging::warn!("phase rejected: code=event_not_member");
        return Err(TaskError::EventNotMember);
    }
    let detail = load_detail(&mut tx, task_id).await?;
    tx.commit().await?;
    leptos::logging::log!("task phase saved: phase={}", phase.as_str());
    Ok(detail)
}

/// The events the task `task_id` is part of, oldest first, with its phase in each
/// (no row: `before`), for the detail view.
pub(super) async fn events_of_task(
    conn: &mut PgConnection,
    task_id: i64,
) -> Result<Vec<TaskEvent>, TaskError> {
    let rows: Vec<(String, String, Option<String>)> = sqlx::query_as(concat!(
        "SELECT e.public_id::text, e.name, p.phase
           FROM events e JOIN tasks t ON t.id = $1
           LEFT JOIN event_task_phases p ON p.event_id = e.id AND p.task_id = t.id
          WHERE ",
        member!(),
        " ORDER BY e.created_at, e.id"
    ))
    .bind(task_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, phase)| TaskEvent {
            id,
            name,
            phase: phase.unwrap_or_else(|| Phase::Before.as_str().to_owned()),
        })
        .collect())
}

/// The stored phases (not `before`) of the tasks `handles` in the event named by
/// `event`, by task handle, for the event view.
pub(super) async fn phases_in_event(
    conn: &mut PgConnection,
    event: &str,
    handles: &[String],
) -> Result<HashMap<String, Phase>, TaskError> {
    if handles.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.public_id::text, p.phase
           FROM event_task_phases p
           JOIN events e ON e.id = p.event_id
           JOIN tasks t ON t.id = p.task_id
          WHERE e.public_id = $1::uuid AND t.public_id = ANY($2::uuid[])",
    )
    .bind(event)
    .bind(handles)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, phase)| Some((id, Phase::parse(&phase)?)))
        .collect())
}
