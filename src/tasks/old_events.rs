//! Old events (EV004, `design/events.md` "Old events"): which events are over and
//! have nothing left to do, so the pane leaves them out. Nothing is stored; the
//! answer is worked out from the tasks every time. Server-only.

use std::collections::HashSet;

use sqlx::PgConnection;

use super::error::TaskError;

/// The handles of the events that are hidden on `today` (`YYYY-MM-DD` in the
/// owner's zone): the last day has passed, the event is not pinned and no open task
/// is part of it. Open tasks are the active ones without an active repeat rule; one
/// that is also part of an event that is not over does not count. Tags match with
/// their sub tags, as in the event view.
pub(super) async fn hidden(
    conn: &mut PgConnection,
    today: &str,
) -> Result<HashSet<String>, TaskError> {
    let handles: Vec<String> = sqlx::query_scalar(
        "WITH open AS MATERIALIZED (
             SELECT DISTINCT et.event_id, t.id AS task_id
               FROM event_tags et
               JOIN tags k ON k.id = et.tag_id
               JOIN tags g ON g.id = k.id OR starts_with(g.name_key, k.name_key || '/')
               JOIN task_tags tt ON tt.tag_id = g.id
               JOIN tasks t ON t.id = tt.task_id
              WHERE t.completed_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM task_recurrence r
                                 WHERE r.task_id = t.id AND r.active)),
         current AS MATERIALIZED (
             SELECT DISTINCT o.task_id
               FROM open o JOIN events e ON e.id = o.event_id
              WHERE e.end_date >= $1::date)
         SELECT e.public_id::text
           FROM events e
          WHERE e.end_date < $1::date AND e.pinned_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM open o
                             WHERE o.event_id = e.id
                               AND NOT EXISTS (SELECT 1 FROM current c
                                                WHERE c.task_id = o.task_id))",
    )
    .bind(today)
    .fetch_all(conn)
    .await?;
    Ok(handles.into_iter().collect())
}
