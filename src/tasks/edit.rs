//! Database use cases for the task detail view (TK004, TK005): read one task with
//! its description and tags, and change its title, description or dates.
//!
//! One function per field group, each changing only its own columns and
//! `updated_at`. None touches `completed_at`, `created_at`, `public_id` or
//! so an edit never moves a task into or out of the completed-today
//! area. A malformed or unknown handle is [`TaskError::Gone`] in every case. The last write wins (`design/task-model.md`). Text is never
//! logged, only lengths.

use sqlx::{PgConnection, PgPool};

use super::{
    action_store,
    actions::Trigger,
    api::TaskDetail,
    error::TaskError,
    phase_store, recur_store,
    recurrence::{RecurFields, parse_recurrence, parse_until},
    service::{find_task, lock_instance},
    subtask_store,
    subtasks::check_rule,
    tag_store,
    tags::parse_title,
    timer_store, title_store,
    validation::{CalDate, validate_dates, validate_description, validate_remind},
};

/// A task row as selected for the detail view.
type DetailRow = (
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
);

/// Loads the detail of the task with internal id `task_id` (already looked up
/// by handle), including its tags, the events it is part of with its phase in
/// each (EV001 phases), its parent or its subtasks (TK009),
/// its actions (TK012) and its timer (TK013).
pub(super) async fn load_detail(
    conn: &mut PgConnection,
    task_id: i64,
) -> Result<TaskDetail, TaskError> {
    let (id, title, description, due_date, start_date, remind_at, completed): DetailRow =
        sqlx::query_as(
            "SELECT public_id::text, title, description,
                to_char(due_date, 'YYYY-MM-DD'), to_char(start_date, 'YYYY-MM-DD'),
                to_char(remind_at, 'HH24:MI'), completed_at IS NOT NULL
           FROM tasks WHERE id = $1",
        )
        .bind(task_id)
        .fetch_one(&mut *conn)
        .await?;
    let tags = tag_store::task_tags(conn, task_id).await?;
    let recurrence = recur_store::load(conn, task_id)
        .await?
        .filter(|stored| stored.active)
        .map(|stored| stored.to_spec());
    let events = phase_store::events_of_task(conn, task_id).await?;
    let parent = subtask_store::parent_of(conn, task_id).await?;
    let subtasks = if parent.is_some() {
        Vec::new()
    } else {
        subtask_store::subtasks_of(conn, task_id).await?
    };
    Ok(TaskDetail {
        id,
        title,
        description,
        due_date,
        start_date,
        remind_at,
        tags,
        completed,
        recurrence,
        events,
        parent,
        subtasks,
        actions: action_store::load(conn, task_id, Trigger::Completed).await?,
        timer_actions: action_store::load(conn, task_id, Trigger::TimerEnded).await?,
        timer_minutes: timer_store::minutes(conn, task_id).await?,
    })
}

/// Returns the detail of the task `handle`. Read-only. A malformed or unknown handle is [`TaskError::Gone`].
pub async fn get_detail(pool: &PgPool, handle: &str) -> Result<TaskDetail, TaskError> {
    let mut tx = pool.begin().await?;
    let task_id = find_task(&mut tx, handle).await?;
    let detail = load_detail(&mut tx, task_id).await?;
    tx.commit().await?;
    Ok(detail)
}

/// Saves a new title for the task `handle` and returns the task as saved.
///
/// The raw title goes through the order of checks of `design/tags.md` (length and
/// characters, tag tokens, what is left): `#word` tokens become tags **added** to
/// the task (existing ones are kept) and leave the saved title; a title of only
/// tags is `title_empty`. Validation comes first and writes nothing on failure.
/// Without tag tokens this is one `UPDATE`; with tokens the instance lock is taken
/// and tag limits apply (`tag_count`, `tag_limit`, `tag_rate`), all in one
/// transaction. `now` is the clock for the tag rate window. A title the owner changes is
/// kept: one that an action replaced no longer comes back (TK014). Saving the same title
/// again (adding a tag) changes nothing of that.
pub async fn update_title(
    pool: &PgPool,
    handle: &str,
    raw_title: &str,
    now: Option<i64>,
) -> Result<TaskDetail, TaskError> {
    let parsed = parse_title(raw_title).map_err(TaskError::from)?;
    let mut tx = pool.begin().await?;
    // Also without tags: an action changing the title waits, or is waited for (TK014).
    lock_instance(&mut tx).await?;
    let task_id = find_task(&mut tx, handle).await?;
    tag_store::add_to_task(&mut tx, task_id, &[], &parsed.tags, now).await?;
    title_store::keep_typed(&mut tx, task_id, &parsed.title).await?;
    sqlx::query(
        "UPDATE tasks SET title = $2, updated_at = clock_timestamp()
          WHERE id = $1",
    )
    .bind(task_id)
    .bind(&parsed.title)
    .execute(&mut *tx)
    .await?;
    let detail = load_detail(&mut tx, task_id).await?;
    tx.commit().await?;
    leptos::logging::log!("task title saved: length={}", parsed.title.chars().count());
    Ok(detail)
}

/// Saves a new description for the task `handle` (empty clears it) and returns the
/// task as saved, with the description normalised ([`validate_description`]).
/// Writes only `description` and `updated_at`.
pub async fn update_description(
    pool: &PgPool,
    handle: &str,
    raw_description: &str,
) -> Result<TaskDetail, TaskError> {
    let description = validate_description(raw_description).map_err(TaskError::from)?;
    let mut tx = pool.begin().await?;
    let task_id = find_task(&mut tx, handle).await?;
    sqlx::query(
        "UPDATE tasks SET description = $2, updated_at = clock_timestamp()
          WHERE id = $1",
    )
    .bind(task_id)
    .bind(&description)
    .execute(&mut *tx)
    .await?;
    let detail = load_detail(&mut tx, task_id).await?;
    tx.commit().await?;
    leptos::logging::log!(
        "task description saved: length={}",
        description.map_or(0, |d| d.chars().count())
    );
    Ok(detail)
}

/// The text of an optional date for a bound `::date` parameter (`YYYY-MM-DD`).
pub(super) fn date_text(date: Option<CalDate>) -> Option<String> {
    date.map(|d| d.to_string())
}

/// Saves both dates, the repeat rule and the reminder time of the task `handle`
/// together and returns the task as saved.
///
/// Everything is validated from the request values by the rules of the task
/// model (never against the stored values): a bad date is `date_invalid` or
/// `date_range`, a start after the due date `date_order`, a bad rule
/// `recur_invalid`, a rule without a due date `recur_needs_due`, a bad reminder
/// time `remind_invalid`, a reminder without a due date `remind_needs_due`. Empty
/// text clears a date; an empty rule removes the rule; an empty reminder removes
/// the reminder. A changed due date or reminder time makes the reminder due
/// again (`reminded_for` is cleared). Writes the two dates, the rule
/// and `updated_at`. A rule that is new or changed, or any change of the dates,
/// starts the rule afresh: the anchor is the due date, the undo information and
/// `last_completed_at` are cleared. Saving the same values again changes nothing
/// of that, and neither does a change of only the rule's last day.
pub async fn update_dates(
    pool: &PgPool,
    handle: &str,
    raw_due: &str,
    raw_start: &str,
    raw_recur: &RecurFields<'_>,
    raw_remind: &str,
) -> Result<TaskDetail, TaskError> {
    let (due, start) = validate_dates(raw_due, raw_start).map_err(TaskError::from)?;
    let recur =
        parse_recurrence(raw_recur, due).and_then(|rule| Ok((rule, parse_until(raw_recur)?)));
    let (rule, until) = recur.inspect_err(|e| {
        leptos::logging::warn!("dates rejected: code={}", TaskError::Recur(*e).code());
    })?;
    let remind = validate_remind(raw_remind, due).inspect_err(|e| {
        leptos::logging::warn!("dates rejected: code={}", TaskError::Remind(*e).code());
    })?;
    let mut tx = pool.begin().await?;
    // Also without a rule: removing one forgets titles that actions would bring back.
    lock_instance(&mut tx).await?;
    let task_id = find_task(&mut tx, handle).await?;
    if rule.is_some() {
        let is_subtask = subtask_store::is_subtask(&mut tx, task_id).await?;
        check_rule(is_subtask, true).inspect_err(|e| {
            leptos::logging::warn!("dates rejected: code={}", e.code());
        })?;
    }
    let (old_due, old_start, old_remind): (Option<String>, Option<String>, Option<String>) =
        sqlx::query_as(
            "SELECT to_char(due_date, 'YYYY-MM-DD'), to_char(start_date, 'YYYY-MM-DD'),
                    to_char(remind_at, 'HH24:MI')
           FROM tasks WHERE id = $1",
        )
        .bind(task_id)
        .fetch_one(&mut *tx)
        .await?;
    let old = recur_store::load(&mut tx, task_id)
        .await?
        .filter(|stored| stored.active);
    let old_rule = old.map(|stored| stored.rule);
    let until_same = old.and_then(|stored| stored.until) == until;
    let remind_text = remind.map(|r| r.to_string());
    let reminder_same = old_due == date_text(due) && old_remind == remind_text;
    let unchanged = old_due == date_text(due) && old_start == date_text(start) && old_rule == rule;
    sqlx::query(
        "UPDATE tasks SET due_date = $2::text::date, start_date = $3::text::date,
                last_completed_at = CASE WHEN $4 THEN last_completed_at ELSE NULL END,
                remind_at = $5::text::time,
                reminded_for = CASE WHEN $6 THEN reminded_for ELSE NULL END,
                updated_at = clock_timestamp()
          WHERE id = $1",
    )
    .bind(task_id)
    .bind(date_text(due))
    .bind(date_text(start))
    .bind(unchanged)
    .bind(remind_text)
    .bind(reminder_same)
    .execute(&mut *tx)
    .await?;
    match (rule, due) {
        _ if unchanged && until_same => {}
        _ if unchanged => recur_store::set_until(&mut tx, task_id, until).await?,
        (Some(rule), Some(due)) => recur_store::save(&mut tx, task_id, rule, until, due).await?,
        _ => {
            recur_store::delete(&mut tx, task_id).await?;
            title_store::forget_originals(&mut tx, task_id).await?;
        }
    }
    let detail = load_detail(&mut tx, task_id).await?;
    tx.commit().await?;
    Ok(detail)
}
