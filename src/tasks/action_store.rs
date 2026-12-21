//! Database side of a task's actions (TK012, `design/actions.md`): reading and saving
//! them, running them when the task is checked, and undoing what they did when it is
//! unchecked. Running and undoing happen in the caller's transaction, which holds the
//! instance lock, so a check and its actions are saved together or not at all.
//!
//! Titles are never logged.

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use super::{
    actions::{Action, ActionError, ActionKind, TaskAction, Trigger, parse_actions},
    api::TaskDetail,
    delete::phases_of,
    edit::load_detail,
    error::TaskError,
    recurrence::{RecurFields, add_days},
    service::{NewTask, find_task, insert_valid, lock_instance, validate_new},
    tag_store::delete_if_unused,
    tags::{TAGS_PER_TASK, name_key},
    title_store,
    validation::CalDate,
};
use crate::{backup::export::read_task, reminders::outbox};

/// The actions of the task (internal id) for `trigger`, in order.
pub(super) async fn load(
    conn: &mut PgConnection,
    task_id: i64,
    trigger: Trigger,
) -> Result<Vec<TaskAction>, TaskError> {
    let rows: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT kind, text, days FROM task_actions
          WHERE task_id = $1 AND trigger = $2 ORDER BY position",
    )
    .bind(task_id)
    .bind(trigger.as_str())
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, text, days)| TaskAction { kind, text, days })
        .collect())
}

/// Stores the actions of a task that has none yet for `trigger`.
pub(crate) async fn insert(
    conn: &mut PgConnection,
    task_id: i64,
    trigger: Trigger,
    actions: &[Action],
) -> Result<(), TaskError> {
    let kinds: Vec<&str> = actions.iter().map(|a| a.kind.as_str()).collect();
    let texts: Vec<&str> = actions.iter().map(|a| a.text.as_str()).collect();
    let days: Vec<Option<i32>> = actions.iter().map(|a| a.days).collect();
    sqlx::query(
        "INSERT INTO task_actions (task_id, trigger, position, kind, text, days)
         SELECT $1, $2, (l.n - 1)::int, l.kind, l.text, l.days
           FROM unnest($3::text[], $4::text[], $5::int[]) WITH ORDINALITY
                AS l(kind, text, days, n)",
    )
    .bind(task_id)
    .bind(trigger.as_str())
    .bind(&kinds)
    .bind(&texts)
    .bind(&days)
    .execute(conn)
    .await?;
    Ok(())
}

/// Replaces the actions of the task `handle` for `trigger` and returns the task as
/// saved. See [`super::action_api::save_task_actions`] for the format and errors.
pub async fn save(
    pool: &PgPool,
    handle: &str,
    trigger: &str,
    raw: &str,
) -> Result<TaskDetail, TaskError> {
    let parsed = Trigger::parse(trigger)
        .ok_or_else(|| ActionError::Invalid.into())
        .and_then(|trigger| Ok((trigger, parse_actions(raw)?)));
    let (trigger, actions) = parsed.inspect_err(|e: &TaskError| {
        leptos::logging::warn!("actions rejected: code={}", e.code());
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = find_task(&mut tx, handle).await?;
    sqlx::query("DELETE FROM task_actions WHERE task_id = $1 AND trigger = $2")
        .bind(id)
        .bind(trigger.as_str())
        .execute(&mut *tx)
        .await?;
    insert(&mut tx, id, trigger, &actions).await?;
    sqlx::query("UPDATE tasks SET updated_at = clock_timestamp() WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let detail = load_detail(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!("task actions saved: count={}", actions.len());
    Ok(detail)
}

/// Forgets what the latest check of the task created, before a new check is remembered.
async fn forget(conn: &mut PgConnection, checked: i64) -> Result<(), TaskError> {
    sqlx::query("DELETE FROM action_created_tasks WHERE checked_task_id = $1")
        .bind(checked)
        .execute(conn)
        .await?;
    Ok(())
}

/// Runs the `completed` actions of the tasks `sources` (internal ids), which were just
/// checked on the day `today`, in order. What they create is remembered for the task
/// itself, or for `undone_with` when that is set: the repeating parent whose uncheck
/// undoes the whole check.
///
/// Any error (a limit on tasks or tags) is returned; the caller then rolls back, so the
/// check is not saved either.
pub(super) async fn run_completed(
    tx: &mut Transaction<'_, Postgres>,
    sources: &[i64],
    undone_with: Option<i64>,
    today: CalDate,
    now: Option<i64>,
) -> Result<(), TaskError> {
    if let Some(checked) = undone_with {
        forget(tx, checked).await?;
    }
    let mut created = 0;
    for &source in sources {
        if undone_with.is_none() {
            forget(tx, source).await?;
        }
        let actions = load(tx, source, Trigger::Completed).await?;
        for action in &actions {
            let Some(id) = run(tx, source, action, today, now).await? else {
                continue;
            };
            let as_created = look(tx, id).await?;
            sqlx::query(
                "INSERT INTO action_created_tasks (task_id, checked_task_id, as_created)
                 VALUES ($1, $2, $3)",
            )
            .bind(id)
            .bind(undone_with.unwrap_or(source))
            .bind(as_created)
            .execute(&mut **tx)
            .await?;
            created += 1;
        }
        notify(tx, source, &actions, "Checked", now).await?;
    }
    if created > 0 {
        leptos::logging::log!("actions run: tasks_created={created}");
    }
    Ok(())
}

/// Runs the `timer_ended` actions of the task `source`, whose time was up on the day
/// `today`, in order (TK013). Nothing is remembered: unchecking doesn't undo them. After
/// an error the caller rolls back.
pub(super) async fn run_timer_ended(
    tx: &mut Transaction<'_, Postgres>,
    source: i64,
    today: CalDate,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let actions = load(tx, source, Trigger::TimerEnded).await?;
    for action in &actions {
        run(tx, source, action, today, now).await?;
    }
    notify(tx, source, &actions, "Time is up", now).await?;
    if !actions.is_empty() {
        leptos::logging::log!("timer actions run: count={}", actions.len());
    }
    Ok(())
}

/// Queues the notification of a timer whose other actions were refused: the owner waits
/// for it, and the time is up all the same.
pub(super) async fn notify_timer_refused(
    tx: &mut Transaction<'_, Postgres>,
    source: i64,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let actions = load(tx, source, Trigger::TimerEnded).await?;
    let body = "Time is up. The other actions were not run.";
    notify(tx, source, &actions, body, now).await
}

/// Queues one notification for the task `source` when its `actions` have a `notify`
/// (TK014), with the title the task has after the others.
async fn notify(
    tx: &mut Transaction<'_, Postgres>,
    source: i64,
    actions: &[TaskAction],
    body: &str,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let wanted = ActionKind::Notify.as_str();
    if actions.iter().any(|action| action.kind == wanted) {
        outbox::add(tx, source, body, now).await?;
    }
    Ok(())
}

/// Runs one action of the task `source`; returns the task it created, if any. `notify`
/// waits for the others ([`notify`]).
async fn run(
    tx: &mut Transaction<'_, Postgres>,
    source: i64,
    action: &TaskAction,
    today: CalDate,
    now: Option<i64>,
) -> Result<Option<i64>, TaskError> {
    match ActionKind::parse(&action.kind) {
        Some(ActionKind::CreateTask) => {
            Ok(Some(create_task(tx, source, action, today, now).await?))
        }
        Some(ActionKind::ChangeTitle) => {
            title_store::change(tx, source, &action.text).await?;
            Ok(None)
        }
        Some(ActionKind::Notify) => Ok(None),
        None => Err(TaskError::Internal("unknown stored action".into())),
    }
}

/// Creates the task of a `create_task` action: the action's text and tags, then the
/// tags of the task `source` as far as there is room, its phases in its events, and a
/// due date counted from `today`. No per-minute rate, as for event templates.
async fn create_task(
    tx: &mut Transaction<'_, Postgres>,
    source: i64,
    action: &TaskAction,
    today: CalDate,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let due = action
        .days
        .and_then(|days| add_days(today, i64::from(days)))
        .map(|date| date.to_string())
        .unwrap_or_default();
    let mut valid = validate_new(&NewTask {
        title: &action.text,
        due: &due,
        start: "",
        tags: "",
        recur: RecurFields::default(),
        remind: "",
    })?;
    let own: Vec<String> = valid.tag_names.iter().map(|n| name_key(n)).collect();
    valid.handles = sqlx::query_scalar(
        "SELECT g.public_id::text FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE tt.task_id = $1 AND NOT (g.name_key = ANY($2::text[]))
          ORDER BY g.name_key LIMIT $3",
    )
    .bind(source)
    .bind(&own)
    .bind(TAGS_PER_TASK.saturating_sub(own.len()) as i64)
    .fetch_all(&mut **tx)
    .await?;
    let id = insert_valid(tx, &valid, false, now).await?;
    sqlx::query(
        "INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT event_id, $2, phase FROM event_task_phases WHERE task_id = $1",
    )
    .bind(source)
    .bind(id)
    .execute(&mut **tx)
    .await?;
    Ok(id)
}

/// Everything the owner can change on a task, as text to compare: its backup record
/// (with tags and actions) and its phases in events.
async fn look(conn: &mut PgConnection, id: i64) -> Result<String, TaskError> {
    let mut task = read_task(conn, id).await?.ok_or(TaskError::Gone)?;
    task.tags.sort();
    let phases = phases_of(conn, id).await?;
    serde_json::to_string(&(task, phases))
        .map_err(|e| TaskError::Internal(format!("created task: {e}")))
}

/// Deletes the tasks that the latest check of the task `checked` created, when nobody
/// has changed them and they have no subtasks; the others stay. Then forgets them all,
/// so a repeated uncheck does nothing.
pub(super) async fn undo_completed(conn: &mut PgConnection, checked: i64) -> Result<(), TaskError> {
    let rows: Vec<(i64, String, bool)> = sqlx::query_as(
        "SELECT c.task_id, c.as_created,
                EXISTS (SELECT 1 FROM tasks s WHERE s.parent_id = c.task_id)
           FROM action_created_tasks c WHERE c.checked_task_id = $1 ORDER BY c.task_id",
    )
    .bind(checked)
    .fetch_all(&mut *conn)
    .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let (mut removed, mut kept) = (0, 0);
    for (id, as_created, has_subtasks) in rows {
        if has_subtasks || look(conn, id).await? != as_created {
            kept += 1;
            continue;
        }
        let tags: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM task_tags WHERE task_id = $1")
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
        sqlx::query("DELETE FROM tasks WHERE id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await?;
        for tag in tags {
            delete_if_unused(conn, tag).await?;
        }
        removed += 1;
    }
    forget(conn, checked).await?;
    leptos::logging::log!("actions undone: removed={removed} kept={kept}");
    Ok(())
}
