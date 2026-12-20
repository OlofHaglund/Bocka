//! Titles changed by actions (TK014, `design/timer.md`): the title that comes back at
//! the next occurrence of a repeating task, and undoing a check's changes when the task
//! is unchecked. Everything runs in the caller's transaction. Titles are never logged.

use sqlx::PgConnection;

use super::error::TaskError;

/// The titles of some tasks before a check: task (internal id), title, original.
pub(super) type Titles = Vec<(i64, String, Option<String>)>;

/// Changes the title of the task `id` for an action. For a repeating task, or a subtask
/// of one, the first title it replaces is kept as the original.
pub(super) async fn change(conn: &mut PgConnection, id: i64, title: &str) -> Result<(), TaskError> {
    sqlx::query(
        "INSERT INTO task_titles (task_id, original)
         SELECT t.id, t.title FROM tasks t JOIN task_recurrence r
             ON r.task_id IN (t.id, t.parent_id) AND r.active
          WHERE t.id = $1 AND t.title <> $2
         ON CONFLICT (task_id) DO UPDATE
            SET original = COALESCE(task_titles.original, EXCLUDED.original)",
    )
    .bind(id)
    .bind(title)
    .execute(&mut *conn)
    .await?;
    set(conn, id, title).await
}

/// Writes a title.
async fn set(conn: &mut PgConnection, id: i64, title: &str) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE tasks SET title = $2, updated_at = clock_timestamp()
          WHERE id = $1 AND title <> $2",
    )
    .bind(id)
    .bind(title)
    .execute(conn)
    .await?;
    Ok(())
}

/// Forgets the original title of the task `id` when the owner typed a `title` that
/// differs from the one it has: the title of now is the one to keep. Call before
/// writing the title.
pub(super) async fn keep_typed(
    conn: &mut PgConnection,
    id: i64,
    title: &str,
) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE task_titles s SET original = NULL
           FROM tasks t WHERE t.id = s.task_id AND t.id = $1 AND t.title <> $2",
    )
    .bind(id)
    .bind(title)
    .execute(conn)
    .await?;
    Ok(())
}

/// Forgets the original titles of the task `id` and its subtasks: its repeat rule was
/// removed, so the titles of now are the ones to keep.
pub(super) async fn forget_originals(conn: &mut PgConnection, id: i64) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE task_titles SET original = NULL
          WHERE task_id IN (SELECT id FROM tasks WHERE id = $1 OR parent_id = $1)",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Stores the original title of a restored task.
pub(crate) async fn insert_original(
    conn: &mut PgConnection,
    id: i64,
    original: &str,
) -> Result<(), TaskError> {
    sqlx::query("INSERT INTO task_titles (task_id, original) VALUES ($1, $2)")
        .bind(id)
        .bind(original)
        .execute(conn)
        .await?;
    Ok(())
}

/// The titles of the task `id` and its subtasks, read before a check.
pub(super) async fn read(conn: &mut PgConnection, id: i64) -> Result<Titles, TaskError> {
    Ok(sqlx::query_as(
        "SELECT t.id, t.title, s.original
           FROM tasks t LEFT JOIN task_titles s ON s.task_id = t.id
          WHERE t.id = $1 OR t.parent_id = $1 ORDER BY t.id",
    )
    .bind(id)
    .fetch_all(conn)
    .await?)
}

/// Brings back the original titles of the repeating task `id` and its subtasks, when it
/// moves on to its next occurrence.
pub(super) async fn restore_originals(conn: &mut PgConnection, id: i64) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE tasks t SET title = s.original, updated_at = clock_timestamp()
           FROM task_titles s
          WHERE s.task_id = t.id AND s.original IS NOT NULL AND (t.id = $1 OR t.parent_id = $1)",
    )
    .bind(id)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "UPDATE task_titles SET original = NULL
          WHERE task_id IN (SELECT id FROM tasks WHERE id = $1 OR parent_id = $1)",
    )
    .bind(id)
    .execute(conn)
    .await?;
    Ok(())
}

/// Remembers what a check changed, from the titles `before` it. `undone_with` is the
/// repeating parent whose uncheck undoes the whole check; otherwise each task's own.
/// Only the `checked` tasks are compared, or with `undone_with` all of them.
pub(super) async fn remember(
    conn: &mut PgConnection,
    before: &Titles,
    checked: &[i64],
    undone_with: Option<i64>,
) -> Result<(), TaskError> {
    for (id, title, original) in before {
        if undone_with.is_none() && !checked.contains(id) {
            continue;
        }
        sqlx::query(
            "INSERT INTO task_titles AS s
                    (task_id, before_title, before_original, after_title, checked_with)
             SELECT t.id, $2, $3, t.title, $4 FROM tasks t WHERE t.id = $1 AND t.title <> $2
             ON CONFLICT (task_id) DO UPDATE
                SET before_title = EXCLUDED.before_title,
                    before_original = EXCLUDED.before_original,
                    after_title = EXCLUDED.after_title, checked_with = EXCLUDED.checked_with",
        )
        .bind(id)
        .bind(title)
        .bind(original)
        .bind(undone_with.unwrap_or(*id))
        .execute(&mut *conn)
        .await?;
        // A check that left the title alone has nothing to undo.
        sqlx::query(
            "UPDATE task_titles s SET checked_with = NULL
               FROM tasks t WHERE t.id = s.task_id AND t.id = $1 AND t.title = $2",
        )
        .bind(id)
        .bind(title)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Puts back the titles that the latest check of the task `checked` changed, unless the
/// title was changed again since, and forgets the check. A notification of that check
/// that still waits is not sent.
pub(super) async fn undo(conn: &mut PgConnection, checked: i64) -> Result<(), TaskError> {
    sqlx::query(
        "DELETE FROM action_notifications
          WHERE task_id IN (SELECT id FROM tasks WHERE id = $1 OR parent_id = $1)",
    )
    .bind(checked)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "WITH undone AS (
            UPDATE tasks t SET title = s.before_title, updated_at = clock_timestamp()
              FROM task_titles s
             WHERE s.task_id = t.id AND s.checked_with = $1 AND t.title = s.after_title
         RETURNING t.id)
         UPDATE task_titles s
            SET original = CASE WHEN s.task_id IN (SELECT id FROM undone)
                                THEN s.before_original ELSE s.original END,
                checked_with = NULL
          WHERE s.checked_with = $1",
    )
    .bind(checked)
    .execute(conn)
    .await?;
    Ok(())
}
