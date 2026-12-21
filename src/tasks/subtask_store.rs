//! Database use cases of subtasks (TK009, `design/subtasks.md`): create a subtask,
//! the facts the rules of [`super::subtasks`] need, completing and reopening the
//! subtasks of a parent, and the reads of the detail view and the lists; and
//! connecting a task to another (TK010, "Connecting by dragging"): setting or
//! clearing a task's parent and the list of parents the "Make subtask of…" dialog
//! offers.
//!
//! The instance has one owner, so queries have no owner filter; the caller has
//! already checked the session. Changes run in a transaction that holds the
//! instance lock. All SQL is fixed text with bound parameters; lists of tasks are
//! read one level deep (`parent_id = ANY($1)`), never recursively. Handles and
//! titles are never logged.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::{
    api::{SubtaskItem, TaskRef, TaskView},
    error::TaskError,
    service::{MAX_ACTIVE_TASKS, NewTask, find_task, insert_valid, lock_instance, validate_new},
    subtasks::{LinkFacts, check_link},
    tag_store,
};

/// The facts of a proposed link "`child` becomes a subtask of `parent`" (internal
/// ids), read inside the caller's transaction, for [`check_link`]. `child` is
/// `None` for a task that does not exist yet (`create_subtask`). Shared with
/// connecting a task to another (TK010, `set_task_parent`).
pub async fn link_facts(
    conn: &mut PgConnection,
    child: Option<i64>,
    parent: i64,
) -> Result<LinkFacts, TaskError> {
    let (parent_is_subtask, parent_subtasks, child_has_subtasks, child_recurring): (
        bool,
        i64,
        bool,
        bool,
    ) = sqlx::query_as(
        "SELECT p.parent_id IS NOT NULL,
                (SELECT count(*) FROM tasks s
                  WHERE s.parent_id = p.id AND s.id IS DISTINCT FROM $2),
                EXISTS (SELECT 1 FROM tasks s WHERE s.parent_id = $2),
                EXISTS (SELECT 1 FROM task_recurrence r WHERE r.task_id = $2)
           FROM tasks p WHERE p.id = $1",
    )
    .bind(parent)
    .bind(child)
    .fetch_one(&mut *conn)
    .await?;
    Ok(LinkFacts {
        same_task: child == Some(parent),
        parent_is_subtask,
        child_has_subtasks,
        child_recurring,
        parent_subtasks: usize::try_from(parent_subtasks).unwrap_or(usize::MAX),
    })
}

/// Creates a subtask of the task `parent_handle` and returns it.
///
/// Order: the title is split into title and tags with the create rules
/// (`design/tags.md`; no dates, no rule); then, in one transaction that locks the
/// instance: the parent must exist (`task_gone`, the same for a malformed,
/// unknown or deleted handle) and the link must pass [`check_link`]
/// (`subtask_depth` under a subtask, `subtask_limit` at 50); then every limit of
/// a create (`task_total`, `task_limit`, `task_rate`, the tag limits). Any error
/// writes nothing. Rejections are logged with their code only.
pub async fn create(
    pool: &PgPool,
    parent_handle: &str,
    raw_title: &str,
    now: Option<i64>,
) -> Result<SubtaskItem, TaskError> {
    let valid = validate_new(&NewTask {
        title: raw_title,
        ..NewTask::default()
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let parent = find_task(&mut tx, parent_handle).await?;
    let facts = link_facts(&mut tx, None, parent).await?;
    check_link(&facts).inspect_err(|e| {
        leptos::logging::warn!("subtask rejected: code={}", e.code());
    })?;
    let id = insert_valid(&mut tx, &valid, true, now).await?;
    sqlx::query("UPDATE tasks SET parent_id = $2 WHERE id = $1")
        .bind(id)
        .bind(parent)
        .execute(&mut *tx)
        .await?;
    let item = item(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!("subtask created");
    Ok(item)
}

/// Makes the task `task_handle` a subtask of the task `parent_handle`, or
/// independent when `parent_handle` is empty (TK010, `set_task_parent`). Returns
/// the handle of the task's previous parent (`None` when it had none), which
/// Undo sends back.
///
/// Runs in one transaction that holds the instance lock (concurrent
/// moves are serialised, so two tasks cannot become each other's subtask). Both
/// handles must name existing tasks: malformed, unknown and deleted handles are
/// `task_gone` alike, in either field. The link must pass [`check_link`], in its
/// order: `subtask_self`, `subtask_depth`, `subtask_recur`, `subtask_limit` (the
/// task itself not counted in the parent's subtasks, so moving it under its own
/// parent again is allowed and changes nothing). Any error writes nothing.
/// Rejections are logged with their code only, never with a handle.
pub async fn set_parent(
    pool: &PgPool,
    task_handle: &str,
    parent_handle: &str,
) -> Result<Option<String>, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let task = find_task(&mut tx, task_handle).await?;
    let parent = if parent_handle.is_empty() {
        None
    } else {
        Some(find_task(&mut tx, parent_handle).await?)
    };
    if let Some(parent) = parent {
        let facts = link_facts(&mut tx, Some(task), parent).await?;
        check_link(&facts).inspect_err(|e| {
            leptos::logging::warn!("task parent rejected: code={}", e.code());
        })?;
    }
    let previous: Option<String> = sqlx::query_scalar(
        "SELECT p.public_id::text FROM tasks t JOIN tasks p ON p.id = t.parent_id
          WHERE t.id = $1",
    )
    .bind(task)
    .fetch_optional(&mut *tx)
    .await?;
    sqlx::query("UPDATE tasks SET parent_id = $2 WHERE id = $1")
        .bind(task)
        .bind(parent)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    if parent.is_some() {
        leptos::logging::log!("task made a subtask");
    } else {
        leptos::logging::log!("task made independent");
    }
    Ok(previous)
}

/// The tasks the task `task_handle` could become a subtask of, for the "Make
/// subtask of…" dialog (TK010): active tasks that are not subtasks, not the task
/// itself, not its current parent, and with fewer than [`MAX_SUBTASKS`] subtasks;
/// newest first, as in the lists. A task that cannot become a subtask at all is
/// an error: `subtask_depth` when it has subtasks, `subtask_recur` when it
/// repeats; a malformed, unknown or deleted handle is `task_gone`. Read-only.
///
/// [`MAX_SUBTASKS`]: super::subtasks::MAX_SUBTASKS
pub async fn parent_candidates(
    pool: &PgPool,
    task_handle: &str,
) -> Result<Vec<TaskRef>, TaskError> {
    use super::subtasks::{MAX_SUBTASKS, SubtaskError};
    let mut conn = pool.acquire().await?;
    let task = find_task(&mut conn, task_handle).await?;
    let (has_subtasks, recurring): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM tasks s WHERE s.parent_id = $1),
                EXISTS (SELECT 1 FROM task_recurrence r WHERE r.task_id = $1)",
    )
    .bind(task)
    .fetch_one(&mut *conn)
    .await?;
    if has_subtasks {
        return Err(SubtaskError::Depth.into());
    }
    if recurring {
        return Err(SubtaskError::Recur.into());
    }
    let limit = i64::try_from(MAX_SUBTASKS).unwrap_or(i64::MAX);
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT p.public_id::text, p.title
           FROM tasks p
          WHERE p.completed_at IS NULL AND p.parent_id IS NULL AND p.id <> $1
            AND p.id IS DISTINCT FROM (SELECT t.parent_id FROM tasks t WHERE t.id = $1)
            AND (SELECT count(*) FROM tasks s WHERE s.parent_id = p.id) < $2
          ORDER BY p.created_at DESC, p.id DESC",
    )
    .bind(task)
    .bind(limit)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, title)| TaskRef { id, title })
        .collect())
}

/// One subtask as listed in the detail view.
async fn item(conn: &mut PgConnection, id: i64) -> Result<SubtaskItem, TaskError> {
    let (handle, title, completed): (String, String, bool) = sqlx::query_as(
        "SELECT public_id::text, title, completed_at IS NOT NULL FROM tasks WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *conn)
    .await?;
    Ok(SubtaskItem {
        id: handle,
        title,
        completed,
        tags: tag_store::task_tags(conn, id).await?,
    })
}

/// The subtasks of the task `parent` (internal id), oldest first, with their tags.
pub(super) async fn subtasks_of(
    conn: &mut PgConnection,
    parent: i64,
) -> Result<Vec<SubtaskItem>, TaskError> {
    let rows: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT public_id::text, title, completed_at IS NOT NULL FROM tasks
          WHERE parent_id = $1 ORDER BY created_at, id",
    )
    .bind(parent)
    .fetch_all(&mut *conn)
    .await?;
    let handles: Vec<String> = rows.iter().map(|row| row.0.clone()).collect();
    let mut tags = tag_store::tags_of_tasks(conn, &handles).await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, completed)| SubtaskItem {
            tags: tags.remove(&id).unwrap_or_default(),
            id,
            title,
            completed,
        })
        .collect())
}

/// The parent of the task `id` (internal id), if it is a subtask.
pub(super) async fn parent_of(
    conn: &mut PgConnection,
    id: i64,
) -> Result<Option<TaskRef>, TaskError> {
    let row: Option<(String, String)> = sqlx::query_as(
        "SELECT p.public_id::text, p.title
           FROM tasks t JOIN tasks p ON p.id = t.parent_id WHERE t.id = $1",
    )
    .bind(id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(|(id, title)| TaskRef { id, title }))
}

/// True when the task `id` (internal id) is a subtask.
pub(super) async fn is_subtask(conn: &mut PgConnection, id: i64) -> Result<bool, TaskError> {
    Ok(
        sqlx::query_scalar("SELECT parent_id IS NOT NULL FROM tasks WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?,
    )
}

/// The open (unchecked) subtasks of the task `parent`, oldest first.
pub(super) async fn open_subtasks(
    conn: &mut PgConnection,
    parent: i64,
) -> Result<Vec<i64>, TaskError> {
    Ok(sqlx::query_scalar(
        "SELECT id FROM tasks WHERE parent_id = $1 AND completed_at IS NULL
          ORDER BY created_at, id",
    )
    .bind(parent)
    .fetch_all(&mut *conn)
    .await?)
}

/// Completes the open subtasks of the task `parent` with the parent's completion
/// time, so all are completed at the same instant. Called after the parent was
/// completed in the same transaction.
pub(super) async fn complete_open(conn: &mut PgConnection, parent: i64) -> Result<(), TaskError> {
    let done = sqlx::query(
        "UPDATE tasks s SET completed_at = p.completed_at
           FROM tasks p
          WHERE p.id = $1 AND s.parent_id = p.id
            AND s.completed_at IS NULL AND p.completed_at IS NOT NULL",
    )
    .bind(parent)
    .execute(&mut *conn)
    .await?
    .rows_affected();
    if done > 0 {
        leptos::logging::log!("subtasks completed with their parent: count={done}");
    }
    Ok(())
}

/// Makes every subtask of the recurring task `parent` active again after it moved
/// on to its next occurrence (`design/subtasks.md` "Checking"). Fails with
/// [`TaskError::LimitReached`] when that would pass [`MAX_ACTIVE_TASKS`]; the
/// caller then rolls back, so the check writes nothing.
pub(super) async fn reopen_all(conn: &mut PgConnection, parent: i64) -> Result<(), TaskError> {
    let (active, reopened): (i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE completed_at IS NULL),
                count(*) FILTER (WHERE parent_id = $1 AND completed_at IS NOT NULL)
           FROM tasks",
    )
    .bind(parent)
    .fetch_one(&mut *conn)
    .await?;
    if reopened == 0 {
        return Ok(());
    }
    if active + reopened > MAX_ACTIVE_TASKS {
        leptos::logging::warn!("task limit reached on reopening subtasks");
        return Err(TaskError::LimitReached);
    }
    sqlx::query("UPDATE tasks SET completed_at = NULL WHERE parent_id = $1")
        .bind(parent)
        .execute(&mut *conn)
        .await?;
    leptos::logging::log!("subtasks reopened for the next occurrence: count={reopened}");
    Ok(())
}

/// The parents of the tasks named by `handles` that are subtasks, keyed by the
/// subtask's handle (for the "in: <parent>" note of the lists).
pub(super) async fn parents_of(
    conn: &mut PgConnection,
    handles: &[String],
) -> Result<HashMap<String, TaskRef>, TaskError> {
    if handles.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT t.public_id::text, p.public_id::text, p.title
           FROM tasks t JOIN tasks p ON p.id = t.parent_id
          WHERE t.public_id = ANY($1::uuid[])",
    )
    .bind(handles)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(child, id, title)| (child, TaskRef { id, title }))
        .collect())
}

/// The subtask counts (completed, all) of the tasks named by `handles` that have
/// subtasks, keyed by the parent's handle.
pub(super) async fn counts(
    conn: &mut PgConnection,
    handles: &[String],
) -> Result<HashMap<String, (u32, u32)>, TaskError> {
    if handles.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, i64, i64)> = sqlx::query_as(
        "SELECT p.public_id::text, count(*) FILTER (WHERE s.completed_at IS NOT NULL), count(*)
           FROM tasks p JOIN tasks s ON s.parent_id = p.id
          WHERE p.public_id = ANY($1::uuid[])
          GROUP BY p.public_id",
    )
    .bind(handles)
    .fetch_all(&mut *conn)
    .await?;
    let small = |n: i64| u32::try_from(n).unwrap_or(u32::MAX);
    Ok(rows
        .into_iter()
        .map(|(id, done, all)| (id, (small(done), small(all))))
        .collect())
}

/// Which subtasks [`children`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Children {
    /// The active (unchecked) subtasks.
    Active,
    /// The subtasks completed today in the zone.
    CompletedToday,
}

/// The subtasks of the parents named by `parents` (one level: `parent_id =
/// ANY(..)`), oldest first, as `(parent handle, row)` without tags. `zone` is
/// the validated zone and `now` the clock (`None`: the database clock) of
/// "today" for [`Children::CompletedToday`]. Active rows carry their reminder
/// time; completed ones none, as in the lists.
pub(super) async fn children(
    conn: &mut PgConnection,
    parents: &[String],
    which: Children,
    zone: &str,
    now: Option<i64>,
) -> Result<Vec<(String, TaskView)>, TaskError> {
    if parents.is_empty() {
        return Ok(Vec::new());
    }
    type ChildRow = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<ChildRow> = sqlx::query_as(
        "WITH c AS (SELECT (COALESCE(to_timestamp($3::bigint::float8), now())
                            AT TIME ZONE $2::text)::date AS today)
         SELECT p.public_id::text, s.public_id::text, s.title,
                to_char(s.due_date, 'YYYY-MM-DD'), to_char(s.start_date, 'YYYY-MM-DD'),
                CASE WHEN $4 THEN to_char(s.remind_at, 'HH24:MI') END
           FROM tasks p JOIN tasks s ON s.parent_id = p.id, c
          WHERE p.public_id = ANY($1::uuid[])
            AND CASE WHEN $4 THEN s.completed_at IS NULL
                     ELSE s.completed_at IS NOT NULL
                          AND (s.completed_at AT TIME ZONE $2::text)::date = c.today END
          ORDER BY s.created_at, s.id",
    )
    .bind(parents)
    .bind(zone)
    .bind(now)
    .bind(which == Children::Active)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(parent, id, title, due_date, start_date, remind_at)| {
            let row = TaskView {
                id,
                title,
                due_date,
                start_date,
                remind_at,
                tags: Vec::new(),
                recurrence: None,
                phase: None,
                parent: None,
                subtasks: Vec::new(),
                subtasks_done: 0,
                subtasks_total: 0,
            };
            (parent, row)
        })
        .collect())
}

/// Arranges the rows of one list (TK009, `design/subtasks.md` "Showing subtasks in
/// lists"): a row whose parent is also a row is left out at the top level and
/// shown under its parent instead; a subtask whose parent is not a row keeps its
/// place and gets the parent for the "in:" note (`parents`); a parent gets its
/// `children` (already oldest first) and its counts. No task is listed twice. At
/// most `cap` rows are kept in all, subtasks included, in the order shown.
pub(super) fn nest(
    rows: Vec<TaskView>,
    children: Vec<(String, TaskView)>,
    parents: &HashMap<String, TaskRef>,
    counts: &HashMap<String, (u32, u32)>,
    cap: usize,
) -> Vec<TaskView> {
    let shown: std::collections::HashSet<String> = rows.iter().map(|r| r.id.clone()).collect();
    let mut by_parent: HashMap<String, Vec<TaskView>> = HashMap::new();
    for (parent, child) in children {
        by_parent.entry(parent).or_default().push(child);
    }
    let mut out = Vec::new();
    let mut used = 0usize;
    let mut placed: std::collections::HashSet<String> = std::collections::HashSet::new();
    for mut row in rows {
        if used >= cap {
            break;
        }
        match parents.get(&row.id) {
            Some(parent) if shown.contains(&parent.id) => continue,
            Some(parent) => row.parent = Some(parent.clone()),
            None => {}
        }
        if !placed.insert(row.id.clone()) {
            continue;
        }
        if let Some(&(done, all)) = counts.get(&row.id) {
            row.subtasks_done = done;
            row.subtasks_total = all;
        }
        used += 1;
        for child in by_parent.remove(&row.id).unwrap_or_default() {
            if used >= cap {
                break;
            }
            if placed.insert(child.id.clone()) {
                used += 1;
                row.subtasks.push(child);
            }
        }
        out.push(row);
    }
    out
}
