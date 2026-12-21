//! Database use cases for events (EV001, EV003, `design/events.md`): creating, reading,
//! changing and deleting one, and the checklist of recurring tasks. Showing an event is in [`super::list`], the
//! pauses are read by [`super::service`] when a recurring task is checked.
//!
//! All SQL is fixed text with bound parameters.

use std::collections::HashSet;

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use super::{
    api::{EventDetail, EventLink, RecurringTask, TagView},
    custom_views::ViewError,
    error::TaskError,
    event_pause,
    events::{EventForm, NewEvent, validate_event},
    list, old_events, recur_store,
    service::lock_instance,
    tag_store::delete_if_unused,
    template_store,
    validation::parse_handle,
    view_store::{Creating, MAX_EVENTS, check_limits, name_in_use, resolve_tags, view_gone},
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
/// the limits are checked ([`check_limits`]), the name must be free among
/// views and events (`view_name_taken`), then the event, its tags and its pauses
/// are inserted, and every selected task whose due date is inside the period
/// moves to its first occurrence after the end ([`event_pause::settle`]). Last, one
/// task per line of the template is created with the event's tags (the ones sent
/// with the form), a due date from the line's phase and days and the line's phase
/// in the event ([`template_store::create_line_task`]), a subtask line as a subtask
/// of the task before it (TK015); a task or tag limit fails the whole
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
    check_limits(&mut tx, Creating::Event, now).await?;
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
    // Only tasks due inside this period move; a date the owner put inside another
    // event's period is left alone.
    let inside: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM tasks
          WHERE id = ANY($1::bigint[]) AND due_date BETWEEN $2::text::date AND $3::text::date",
    )
    .bind(&task_ids)
    .bind(new.start.to_string())
    .bind(new.end.to_string())
    .fetch_all(&mut *tx)
    .await?;
    let moved = event_pause::settle(&mut tx, &inside, Some((new.start, new.end)), now).await?;
    let event_tags = new.tags.join(" ");
    // A subtask line belongs to the task line before it (TK015).
    let mut parent = None;
    for line in &lines {
        let event = (event_id, new.start, new.end);
        let id = template_store::create_line_task(&mut tx, line, event, &event_tags, now).await?;
        match parent {
            Some(parent) if line.subtask => {
                template_store::link_subtask(&mut tx, id, parent).await?
            }
            _ => parent = Some(id),
        }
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

/// The event named by `handle` with its tags and the active recurring tasks it pauses
/// (EV003), for the edit dialog. A malformed or unknown handle, and the handle of a
/// view, tag or task, is [`TaskError::ViewGone`].
pub async fn get_event(pool: &PgPool, handle: &str) -> Result<EventDetail, TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    // One snapshot, so a save in between cannot give old dates with new tags.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let row: Option<(i64, String, String, String)> = sqlx::query_as(
        "SELECT id, name, to_char(start_date, 'YYYY-MM-DD'), to_char(end_date, 'YYYY-MM-DD')
           FROM events WHERE public_id = $1::uuid",
    )
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, name, start_date, end_date)) = row else {
        return Err(view_gone());
    };
    let tags: Vec<(String, String)> = sqlx::query_as(
        "SELECT g.public_id::text, g.name
           FROM event_tags et JOIN tags g ON g.id = et.tag_id
          WHERE et.event_id = $1
          ORDER BY g.name_key, g.id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    let paused = event_pause::paused_tasks(&mut tx, id).await?;
    let pauses: Vec<String> = sqlx::query_scalar(
        "SELECT public_id::text FROM tasks WHERE id = ANY($1::bigint[]) ORDER BY id",
    )
    .bind(&paused)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(EventDetail {
        id: handle,
        name,
        start_date,
        end_date,
        tags: tags
            .into_iter()
            .map(|(id, name)| TagView { id, name })
            .collect(),
        pauses,
    })
}

/// Validates the form, then replaces the name, period, tags and paused tasks of the
/// event named by `handle` (EV003).
///
/// Validation first, as for a create. Then, in one transaction that locks the instance
/// row: the event is found ([`TaskError::ViewGone`]), the tags (`tag_gone`) and the
/// active recurring tasks (`task_gone`) are resolved, a name that a view or another
/// event has is `view_name_taken`, and everything is replaced. Pauses of tasks that are
/// completed or do not repeat now are not in the dialog and stay. When the period or
/// the pauses changed, the tasks concerned get the date that fits
/// ([`event_pause::settle`]). Tags nothing uses any more are deleted. The handle,
/// creation time, pin and the phases of the tasks stay. On any error nothing is
/// written. `now` is the clock (`None`: the database clock).
pub async fn update_event(
    pool: &PgPool,
    handle: &str,
    form: &EventForm<'_>,
    now: Option<i64>,
) -> Result<EventLink, TaskError> {
    let new = validate_event(form).inspect_err(|e| {
        leptos::logging::warn!(
            "event change rejected: code={} name_length={}",
            e.code(),
            form.name.chars().count()
        );
    })?;
    let Some(handle) = parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let found: Option<(i64, String, bool)> = sqlx::query_as(
        "SELECT id, name_key, start_date = $2::text::date AND end_date = $3::text::date
           FROM events WHERE public_id = $1::uuid",
    )
    .bind(&handle)
    .bind(new.start.to_string())
    .bind(new.end.to_string())
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, old_key, same_period)) = found else {
        return Err(view_gone());
    };
    let tag_ids = resolve_tags(&mut tx, &new.tags).await?;
    let task_ids = resolve_recurring(&mut tx, &new.pauses).await?;
    if new.name_key != old_key && name_in_use(&mut tx, &new.name_key).await? {
        leptos::logging::warn!("event name taken");
        return Err(ViewError::NameTaken.into());
    }
    let before = event_pause::paused_tasks(&mut tx, id).await?;
    sqlx::query(
        "UPDATE events SET name = $2, name_key = $3, start_date = $4::text::date,
                end_date = $5::text::date
          WHERE id = $1",
    )
    .bind(id)
    .bind(&new.name)
    .bind(&new.name_key)
    .bind(new.start.to_string())
    .bind(new.end.to_string())
    .execute(&mut *tx)
    .await?;
    let removed_tags: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM event_tags WHERE event_id = $1 AND tag_id <> ALL($2::bigint[])
         RETURNING tag_id",
    )
    .bind(id)
    .bind(&tag_ids)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO event_tags (event_id, tag_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&tag_ids)
    .execute(&mut *tx)
    .await?;
    let released: Vec<i64> = before
        .iter()
        .copied()
        .filter(|task| !task_ids.contains(task))
        .collect();
    sqlx::query("DELETE FROM event_pauses WHERE event_id = $1 AND task_id = ANY($2::bigint[])")
        .bind(id)
        .bind(&released)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO event_pauses (event_id, task_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&task_ids)
    .execute(&mut *tx)
    .await?;
    let mut concerned = released;
    concerned.extend(
        task_ids
            .iter()
            .filter(|task| !same_period || !before.contains(task)),
    );
    let moved = event_pause::settle(&mut tx, &concerned, Some((new.start, new.end)), now).await?;
    for tag in removed_tags {
        delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    leptos::logging::log!(
        "event changed: name_length={} tags={} pauses={} moved={moved}",
        new.name.chars().count(),
        tag_ids.len(),
        task_ids.len()
    );
    Ok(EventLink {
        id: handle,
        name: new.name,
        start_date: new.start.to_string(),
        end_date: new.end.to_string(),
        paused: task_ids.len() as i64,
    })
}

/// Deletes the event named by `handle` (VL003). A malformed or unknown handle, and
/// the handle of a view, tag or task, is [`TaskError::ViewGone`] with nothing
/// written. Its tag links and pauses go with it (cascade); unused tags are cleaned
/// up. Later checks no longer skip its period, and a task that the event moved goes
/// back ([`event_pause::settle`]); other tasks are not changed.
pub async fn delete_event(pool: &PgPool, handle: &str) -> Result<(), TaskError> {
    delete_event_at(pool, handle, None).await
}

/// [`delete_event`] with the clock `now` (`None`: the database clock).
pub async fn delete_event_at(
    pool: &PgPool,
    handle: &str,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let Some(handle) = parse_handle(handle) else {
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
    let moved = remove(&mut tx, id, now).await?;
    tx.commit().await?;
    leptos::logging::log!("event deleted: moved={moved}");
    Ok(())
}

/// Deletes the event with the internal `id` in the caller's transaction, which holds
/// the instance lock: the row with its links, the dates of the tasks it moved, and the
/// tags nothing uses any more. Returns how many tasks moved back.
async fn remove(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    now: Option<i64>,
) -> Result<usize, TaskError> {
    let tags: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM event_tags WHERE event_id = $1")
        .bind(id)
        .fetch_all(&mut **tx)
        .await?;
    let paused = event_pause::paused_tasks(tx, id).await?;
    sqlx::query("DELETE FROM events WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    let moved = event_pause::settle(tx, &paused, None, now).await?;
    for tag in tags {
        delete_if_unused(tx, tag).await?;
    }
    Ok(moved)
}

/// Today's date (`YYYY-MM-DD`) in `zone` at the clock `now` (`None`: the database clock).
async fn today_in(
    conn: &mut PgConnection,
    zone: &str,
    now: Option<i64>,
) -> Result<String, TaskError> {
    Ok(sqlx::query_scalar(
        "SELECT to_char((COALESCE(to_timestamp($2::bigint::float8), now())
                         AT TIME ZONE $1::text)::date, 'YYYY-MM-DD')",
    )
    .bind(zone)
    .bind(now)
    .fetch_one(conn)
    .await?)
}

/// The events that are hidden from the pane (EV004), oldest first, for the settings
/// page (EV005). `zone` is the owner's zone.
pub async fn old_events(
    pool: &PgPool,
    zone: &str,
    now: Option<i64>,
) -> Result<Vec<EventLink>, TaskError> {
    let mut tx = pool.begin().await?;
    let today = today_in(&mut tx, zone, now).await?;
    let hidden = old_events::hidden(&mut tx, &today).await?;
    let mut events = list::events(&mut tx).await?;
    tx.commit().await?;
    events.retain(|event| hidden.contains(&event.id));
    Ok(events)
}

/// Deletes those of the events `handles` (separated by spaces) that are hidden from
/// the pane now (EV005), each like [`delete_event`], in one transaction. Any other
/// handle is skipped, so an event that is in use again stays. A malformed handle, or
/// more than [`MAX_EVENTS`], is [`TaskError::ViewGone`] with nothing written. Returns
/// how many were deleted.
pub async fn delete_old_events(
    pool: &PgPool,
    handles: &str,
    zone: &str,
    now: Option<i64>,
) -> Result<u32, TaskError> {
    // Counted before repeated ones are dropped, so nothing is cut off silently.
    if handles.split_ascii_whitespace().count() > MAX_EVENTS as usize {
        return Err(view_gone());
    }
    let handles: HashSet<String> = handles
        .split_ascii_whitespace()
        .map(|raw| parse_handle(raw).ok_or_else(view_gone))
        .collect::<Result<_, _>>()?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let today = today_in(&mut tx, zone, now).await?;
    let hidden = old_events::hidden(&mut tx, &today).await?;
    let wanted: Vec<&String> = handles.intersection(&hidden).collect();
    let ids: Vec<i64> =
        sqlx::query_scalar("SELECT id FROM events WHERE public_id = ANY($1::uuid[]) ORDER BY id")
            .bind(&wanted)
            .fetch_all(&mut *tx)
            .await?;
    let mut moved = 0;
    for id in &ids {
        moved += remove(&mut tx, *id, now).await?;
    }
    tx.commit().await?;
    leptos::logging::log!(
        "old events deleted: deleted={} skipped={} moved={moved}",
        ids.len(),
        handles.len() - ids.len()
    );
    Ok(ids.len() as u32)
}
