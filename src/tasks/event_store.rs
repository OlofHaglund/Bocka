//! Database use cases for events (EV001, `design/events.md`): creating one and the
//! checklist of recurring tasks. Showing an event is in [`super::list`], the
//! pauses are read by [`super::service`] when a recurring task is checked.
//!
//! All SQL is fixed text with bound parameters.

use sqlx::{PgConnection, PgPool};

use super::{
    api::{EventLink, RecurringTask},
    custom_views::ViewError,
    error::TaskError,
    events::{EventForm, NewEvent, validate_event},
    recur_store,
    recurrence::{Pause, after_pause, shifted_start, skip_pauses},
    service::{lock_instance, pause_windows},
    template_store,
    validation::{CalDate, parse_date},
    view_store::{check_limits, name_in_use, resolve_tags, view_gone},
};

/// The name of the unique index on `events.name_key` (a name race that the
/// instance lock already rules out; kept as a second layer).
const NAME_INDEX: &str = "events_name_key";

/// Validates the form, then creates the event (EV001), without a template; see
/// [`create_event_from`].
pub async fn create_event(
    pool: &PgPool,
    form: &EventForm<'_>,
    now: Option<i64>,
) -> Result<EventLink, TaskError> {
    create_event_from(pool, form, None, now).await
}

/// Validates the form, then creates the event.
///
/// Validation first ([`validate_event`]; nothing is written on failure). Then, in
/// one transaction that locks the instance row: the event template named by
/// `template` is read when one is given (EV002; empty is none, malformed or unknown
/// is `template_gone`), the tag handles are resolved
/// (`tag_gone`), the task handles must be active recurring tasks (`task_gone`),
/// the shared limits are checked ([`check_limits`]), the name must be free among
/// views and events (`view_name_taken`), then the event, its tags and its pauses
/// are inserted, and every selected task whose due date is inside the period
/// moves to its first occurrence after the end ([`move_out_of_period`]). Last, one
/// task per line of the template is created with the event's tags (the ones sent
/// with the form), a due date from the line's phase and days and the line's phase
/// in the event ([`template_store::create_line_task`]); a task or tag limit fails the whole
/// create. Returns the new event. `now` is the clock for the rate window and
/// `created_at` (`None`: the database clock). Handles are never logged.
pub async fn create_event_from(
    pool: &PgPool,
    form: &EventForm<'_>,
    template: Option<&str>,
    now: Option<i64>,
) -> Result<EventLink, TaskError> {
    let new = validate_event(form).inspect_err(|e| {
        leptos::logging::warn!(
            "event rejected: code={} name_length={}",
            e.code(),
            form.name.chars().count()
        );
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let lines = match template.filter(|t| !t.is_empty()) {
        Some(handle) => template_store::event_template_lines(&mut tx, handle).await?,
        None => Vec::new(),
    };
    let tag_ids = resolve_tags(&mut tx, &new.tags).await?;
    let task_ids = resolve_recurring(&mut tx, &new.pauses).await?;
    check_limits(&mut tx, now).await?;
    if name_in_use(&mut tx, &new.name_key).await? {
        leptos::logging::warn!("event name taken");
        return Err(ViewError::NameTaken.into());
    }
    let (event_id, handle) = insert_event(&mut tx, &new, now).await?;
    sqlx::query(
        "INSERT INTO event_tags (event_id, tag_id) SELECT $1, t FROM unnest($2::bigint[]) AS t",
    )
    .bind(event_id)
    .bind(&tag_ids)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO event_pauses (event_id, task_id) SELECT $1, t FROM unnest($2::bigint[]) AS t",
    )
    .bind(event_id)
    .bind(&task_ids)
    .execute(&mut *tx)
    .await?;
    let moved = move_out_of_period(&mut tx, &task_ids, &new).await?;
    let event_tags = new.tags.join(" ");
    for line in &lines {
        let event = (event_id, new.start, new.end);
        template_store::create_line_task(&mut tx, line, event, &event_tags, now).await?;
    }
    tx.commit().await?;
    leptos::logging::log!(
        "event created: name_length={} tags={} pauses={} moved={moved} tasks={}",
        new.name.chars().count(),
        tag_ids.len(),
        task_ids.len(),
        lines.len()
    );
    Ok(EventLink {
        id: handle,
        name: new.name,
        start_date: new.start.to_string(),
        end_date: new.end.to_string(),
        paused: task_ids.len() as i64,
    })
}

/// Resolves the task handles to ids; each must name an active, unfinished
/// recurring task, any miss is [`TaskError::Gone`] for the whole call (the same
/// for malformed, unknown, completed and non-recurring tasks).
pub(super) async fn resolve_recurring(
    conn: &mut PgConnection,
    handles: &[String],
) -> Result<Vec<i64>, TaskError> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT t.id FROM tasks t JOIN task_recurrence r ON r.task_id = t.id
          WHERE t.public_id = ANY($1::uuid[]) AND t.completed_at IS NULL AND r.active",
    )
    .bind(handles)
    .fetch_all(&mut *conn)
    .await?;
    if ids.len() != handles.len() {
        leptos::logging::warn!("task gone");
        return Err(TaskError::Gone);
    }
    Ok(ids)
}

/// Inserts the event row and returns its internal id and handle. A violation of
/// the unique name index is [`ViewError::NameTaken`].
async fn insert_event(
    conn: &mut PgConnection,
    new: &NewEvent,
    now: Option<i64>,
) -> Result<(i64, String), TaskError> {
    let result: Result<(i64, String), sqlx::Error> = sqlx::query_as(
        "INSERT INTO events (name, name_key, start_date, end_date, created_at)
         VALUES ($1, $2, $3::text::date, $4::text::date,
                 COALESCE(to_timestamp($5::bigint::float8), clock_timestamp()))
         RETURNING id, public_id::text",
    )
    .bind(&new.name)
    .bind(&new.name_key)
    .bind(new.start.to_string())
    .bind(new.end.to_string())
    .bind(now)
    .fetch_one(&mut *conn)
    .await;
    match result {
        Ok(row) => Ok(row),
        Err(sqlx::Error::Database(db)) if db.constraint() == Some(NAME_INDEX) => {
            leptos::logging::warn!("event name taken");
            Err(ViewError::NameTaken.into())
        }
        Err(e) => Err(e.into()),
    }
}

/// A selected task as read for the move: id, due date, start date (text).
type MoveRow = (i64, Option<String>, Option<String>);

/// Moves every selected task whose due date is inside the event's period to its
/// first occurrence after the end (`AfterDone`: the day after the end), skipping
/// the periods of other events too; the start date keeps its distance. A task
/// with no such date (past 2100-12-31) is left as it is. Nothing else changes.
/// Runs after the pauses are inserted, in the creating transaction. Returns how
/// many tasks moved.
async fn move_out_of_period(
    conn: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    task_ids: &[i64],
    new: &NewEvent,
) -> Result<usize, TaskError> {
    let rows: Vec<MoveRow> = sqlx::query_as(
        "SELECT id, to_char(due_date, 'YYYY-MM-DD'), to_char(start_date, 'YYYY-MM-DD')
           FROM tasks
          WHERE id = ANY($1::bigint[]) AND due_date BETWEEN $2::text::date AND $3::text::date",
    )
    .bind(task_ids)
    .bind(new.start.to_string())
    .bind(new.end.to_string())
    .fetch_all(&mut **conn)
    .await?;
    let mut moved = 0;
    for (id, due, start) in rows {
        let (Some(stored), Some(due)) = (recur_store::load(conn, id).await?, date_of(due)) else {
            continue;
        };
        let pauses: Vec<Pause> = pause_windows(conn, id).await?;
        let next = after_pause(stored.rule, stored.anchor, new.end)
            .and_then(|date| skip_pauses(stored.rule, stored.anchor, date, &pauses));
        let Some(next) = next else {
            leptos::logging::warn!("task not moved: no date after the event");
            continue;
        };
        sqlx::query(
            "UPDATE tasks SET due_date = $2::text::date, start_date = $3::text::date,
                    updated_at = clock_timestamp()
              WHERE id = $1",
        )
        .bind(id)
        .bind(next.to_string())
        .bind(shifted_start(due, date_of(start), next).map(|d| d.to_string()))
        .execute(&mut **conn)
        .await?;
        moved += 1;
    }
    Ok(moved)
}

/// A stored date text as a date.
fn date_of(text: Option<String>) -> Option<CalDate> {
    text.and_then(|d| parse_date(&d).ok().flatten())
}

/// The active recurring tasks, newest first (at most 500, the active task limit),
/// with the description of their rule, for the event dialog's checklist.
pub async fn recurring_tasks(pool: &PgPool) -> Result<Vec<RecurringTask>, TaskError> {
    let mut conn = pool.acquire().await?;
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.public_id::text, t.title
           FROM tasks t JOIN task_recurrence r ON r.task_id = t.id
          WHERE t.completed_at IS NULL AND r.active
          ORDER BY t.created_at DESC, t.id DESC LIMIT 500",
    )
    .fetch_all(&mut *conn)
    .await?;
    let handles: Vec<String> = rows.iter().map(|(id, _)| id.clone()).collect();
    let rules = recur_store::specs_of_tasks(&mut conn, &handles).await?;
    Ok(rows
        .into_iter()
        .filter_map(|(id, title)| {
            let rule = rules.get(&id)?.describe()?;
            Some(RecurringTask { id, title, rule })
        })
        .collect())
}

/// Deletes the event named by `handle` (VL003). A malformed or unknown handle, and
/// the handle of a view, tag or task, is [`TaskError::ViewGone`] with nothing
/// written. Its tag links and pauses go with it (cascade); unused tags are cleaned
/// up. Tasks are not changed: dates already moved past the event stay, and later
/// checks no longer skip its period.
pub async fn delete_event(pool: &PgPool, handle: &str) -> Result<(), TaskError> {
    let Some(handle) = crate::tasks::validation::parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM events WHERE public_id = $1::uuid")
        .bind(&handle)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(id) = id else {
        return Err(view_gone());
    };
    let tags: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM event_tags WHERE event_id = $1")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM events WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for tag in tags {
        super::tag_store::delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    leptos::logging::log!("event deleted");
    Ok(())
}
