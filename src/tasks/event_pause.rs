//! Moving repeating tasks out of the events that pause them, and back when an event
//! no longer does (EV001, EV003; `design/events.md` "Pausing"). Every function runs in
//! the caller's transaction, which holds the instance lock.

use sqlx::{PgConnection, Postgres, Transaction};

use super::{
    error::TaskError,
    recur_store,
    recurrence::{settled_due, shifted_start},
    service::pause_windows,
    validation::{CalDate, parse_date},
};

/// Remembers that the task would be due on `unpaused` if no event paused it, while it
/// is due on `moved`. The same date twice forgets it: nothing was moved.
pub(super) async fn remember(
    conn: &mut PgConnection,
    task_id: i64,
    unpaused: CalDate,
    moved: CalDate,
) -> Result<(), TaskError> {
    let pair = (unpaused != moved).then(|| (unpaused.to_string(), moved.to_string()));
    let (unpaused, moved) = pair.unzip();
    sqlx::query(
        "UPDATE task_recurrence
            SET unpaused_due_date = $2::text::date, moved_due_date = $3::text::date
          WHERE task_id = $1",
    )
    .bind(task_id)
    .bind(unpaused)
    .bind(moved)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The active repeating tasks that the event pauses.
pub(super) async fn paused_tasks(
    conn: &mut PgConnection,
    event_id: i64,
) -> Result<Vec<i64>, TaskError> {
    Ok(sqlx::query_scalar(
        "SELECT p.task_id FROM event_pauses p
           JOIN tasks t ON t.id = p.task_id
           JOIN task_recurrence r ON r.task_id = t.id
          WHERE p.event_id = $1 AND t.completed_at IS NULL AND r.active
          ORDER BY p.task_id",
    )
    .bind(event_id)
    .fetch_all(&mut *conn)
    .await?)
}

/// What [`settle`] reads: due and start date, the remembered date without pauses (only
/// while the task is still due where it was moved to), and today in the owner's zone.
type SettleRow = (Option<String>, Option<String>, Option<String>, String);

/// Gives each of the repeating tasks the due date that fits the pauses as they are
/// stored now ([`settled_due`]): out of a period that pauses it, or back when its
/// period changed or is gone. The start date keeps its distance. A task with no date
/// after the pause (past 2100-12-31) stays as it is. A task without a remembered date
/// was not moved by an event: it only moves if it is due inside `period`, the period of
/// the event that is saved (`None` when it is deleted), so a date the owner put inside
/// another event's period is left alone. Returns how many tasks moved.
/// `now` is the clock (`None`: the database clock).
pub(super) async fn settle(
    tx: &mut Transaction<'_, Postgres>,
    task_ids: &[i64],
    period: Option<(CalDate, CalDate)>,
    now: Option<i64>,
) -> Result<usize, TaskError> {
    let date = |text: Option<String>| text.and_then(|d| parse_date(&d).ok().flatten());
    let mut moved = 0;
    for &id in task_ids {
        let row: Option<SettleRow> = sqlx::query_as(
            "SELECT to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.start_date, 'YYYY-MM-DD'),
                    CASE WHEN r.moved_due_date = t.due_date
                         THEN to_char(r.unpaused_due_date, 'YYYY-MM-DD') END,
                    to_char((COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                             AT TIME ZONE i.time_zone)::date, 'YYYY-MM-DD')
               FROM tasks t JOIN task_recurrence r ON r.task_id = t.id, instance i
              WHERE t.id = $1 AND t.completed_at IS NULL AND r.active AND i.id = 1",
        )
        .bind(id)
        .bind(now)
        .fetch_optional(&mut **tx)
        .await?;
        let Some((due, start, unpaused, today)) = row else {
            continue;
        };
        let (Some(stored), Some(due), Some(today)) = (
            recur_store::load(tx, id).await?,
            date(due),
            date(Some(today)),
        ) else {
            continue;
        };
        let unpaused = date(unpaused);
        let inside = period.is_some_and(|(from, to)| from <= due && due <= to);
        if unpaused.is_none() && !inside {
            continue;
        }
        let pauses = pause_windows(tx, id).await?;
        let next = settled_due(stored.rule, stored.anchor, due, unpaused, today, &pauses);
        let Some(next) = next else {
            leptos::logging::warn!("task not moved: no date after the event");
            continue;
        };
        if next == due {
            continue;
        }
        sqlx::query(
            "UPDATE tasks SET due_date = $2::text::date, start_date = $3::text::date,
                    updated_at = clock_timestamp()
              WHERE id = $1",
        )
        .bind(id)
        .bind(next.to_string())
        .bind(shifted_start(due, date(start), next).map(|d| d.to_string()))
        .execute(&mut **tx)
        .await?;
        remember(tx, id, unpaused.unwrap_or(due), next).await?;
        moved += 1;
    }
    Ok(moved)
}
