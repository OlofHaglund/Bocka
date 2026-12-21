//! Database use cases for tasks: create (TK001, TA001) and check or uncheck
//! (TK003, with subtasks: TK009). Listing is in [`super::list`], editing in [`super::edit`], tags in
//! [`super::tag_store`] and custom views in [`super::view_store`].
//!
//! The instance has one owner, so queries have no owner filter; the caller has
//! already checked the session. All SQL uses bound parameters; the view only selects one of several fixed SQL texts.
//!
//! Time: each function takes `now: Option<i64>`, seconds since the Unix epoch.
//! `None` means the database clock; tests pass `Some(..)` to move time. The time
//! zone for "today" is a separate, already validated argument (see
//! [`super::timezone`]).

use sqlx::{PgConnection, PgPool, Postgres, Transaction};

use super::{
    action_store,
    custom_views::{ViewError, parse_tag_handles},
    error::TaskError,
    event_pause, phase_store,
    phases::Phase,
    recur_store,
    recurrence::{
        Pause, RecurFields, Rule, next_due, next_due_until, parse_recurrence, parse_until,
        shifted_start,
    },
    subtask_store,
    subtasks::check_completion,
    tag_store,
    tags::{TagError, parse_title},
    timer_store, title_store,
    validation::{CalDate, RemindAt, parse_date, parse_handle, validate_dates, validate_remind},
};

/// Most active (unchecked) tasks the instance can have.
pub const MAX_ACTIVE_TASKS: i64 = 500;
/// Most tasks in total, active and completed.
pub const MAX_TOTAL_TASKS: i64 = 2000;
/// Most tasks that can be created within [`RATE_WINDOW_SECS`].
pub const MAX_CREATES_PER_WINDOW: i64 = 20;
/// Length of the rolling creation window, in seconds.
pub const RATE_WINDOW_SECS: i64 = 60;

/// What to create: the raw request values of the create form.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewTask<'a> {
    /// The title as typed, with `#word` tags.
    pub title: &'a str,
    /// Due date text (empty: none).
    pub due: &'a str,
    /// Start date text (empty: none).
    pub start: &'a str,
    /// Tag handles separated by whitespace (the tags prefilled by the view).
    pub tags: &'a str,
    /// The repeat rule fields (all empty: no rule).
    pub recur: RecurFields<'a>,
    /// The reminder time `HH:MM` (empty: none).
    pub remind: &'a str,
}

/// Validates the input, then creates the task and returns its internal id.
///
/// Validation order: title and its tags (`design/tags.md`), due date, start date,
/// date order, the repeat rule (`recur_invalid`, `recur_needs_due`), the tag
/// handles (format, at most 10). Then, in one transaction
/// that first locks the instance row: total limit, active limit, rate limit, the
/// tag handles (any miss is `tag_gone`), new tags (`tag_count`, `tag_limit`,
/// `tag_rate`), insert (`created_at` is `now`), the rule anchored at the due date, links. Any error writes nothing,
/// not even a tag. Errors: [`TaskError::Title`], [`TaskError::Tag`],
/// [`TaskError::Date`], [`TaskError::Recur`], [`TaskError::TotalReached`], [`TaskError::LimitReached`],
/// [`TaskError::RateLimited`], [`TaskError::Internal`]. Only input lengths are logged.
pub async fn create(pool: &PgPool, new: &NewTask<'_>, now: Option<i64>) -> Result<i64, TaskError> {
    create_in_event(pool, new, &InEvent::default(), now).await
}

/// The event phase sent with the create form of an event view (EV001 phases): the
/// raw event handle and phase word, both empty outside an event view.
#[derive(Debug, Clone, Copy, Default)]
pub struct InEvent<'a> {
    /// The event's handle.
    pub event: &'a str,
    /// The phase word (`before`, `start_day`, `during`, `after`).
    pub phase: &'a str,
}

/// [`create`], and then in the same transaction the phase row of `in_event` when
/// the new task is part of that event ([`phase_store::write_if_member`]). A
/// malformed or unknown event handle or phase word, a `before` phase, or a task
/// that is not part of the event writes no row and is no error.
pub async fn create_in_event(
    pool: &PgPool,
    new: &NewTask<'_>,
    in_event: &InEvent<'_>,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let valid = validate_new(new)?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = insert_valid(&mut tx, &valid, true, now).await?;
    if let Some(phase) = Phase::parse(in_event.phase)
        && !in_event.event.is_empty()
    {
        phase_store::write_if_member(&mut tx, in_event.event, id, phase).await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// A task that passed [`validate_new`]: what [`insert_valid`] stores.
#[derive(Debug, Clone)]
pub(super) struct ValidTask {
    /// The title without its tags.
    pub title: String,
    /// The tag names found in the title.
    pub tag_names: Vec<String>,
    /// The tag handles sent with the form.
    pub handles: Vec<String>,
    /// The due date.
    pub due: Option<CalDate>,
    /// The start date.
    pub start: Option<CalDate>,
    /// The repeat rule (only with a due date).
    pub rule: Option<Rule>,
    /// The last day of the repeat rule (`None`: forever).
    pub until: Option<CalDate>,
    /// The reminder time (only with a due date).
    pub remind: Option<RemindAt>,
    /// The normalised description; `None` for none. The create form has no
    /// description; a task template (TK008) may have one.
    pub description: Option<String>,
}

/// The validation of [`create`], without the database: title and its tags, dates,
/// repeat rule, reminder and tag handles, in that order. Rejections are logged with
/// their code and input lengths only.
pub(super) fn validate_new(new: &NewTask<'_>) -> Result<ValidTask, TaskError> {
    let (raw_title, raw_due, raw_start) = (new.title, new.due, new.start);
    let parsed = parse_title(raw_title)
        .map_err(TaskError::from)
        .inspect_err(|e| {
            leptos::logging::warn!(
                "task rejected: code={} length={}",
                e.code(),
                raw_title.chars().count()
            );
        })?;
    let (due, start) = validate_dates(raw_due, raw_start).inspect_err(|e| {
        leptos::logging::warn!(
            "task rejected: code={} lengths={}/{}",
            TaskError::Date(*e).code(),
            raw_due.len(),
            raw_start.len()
        );
    })?;
    let recur =
        parse_recurrence(&new.recur, due).and_then(|rule| Ok((rule, parse_until(&new.recur)?)));
    let (rule, until) = recur.inspect_err(|e| {
        leptos::logging::warn!("task rejected: code={}", TaskError::Recur(*e).code());
    })?;
    let remind = validate_remind(new.remind, due).inspect_err(|e| {
        leptos::logging::warn!("task rejected: code={}", TaskError::Remind(*e).code());
    })?;
    let handles = parse_tag_handles(new.tags).map_err(|e| match e {
        // The limit is the same as a view's, the message is not.
        TaskError::View(ViewError::Tags) => TagError::Count.into(),
        e => e,
    })?;
    Ok(ValidTask {
        title: parsed.title,
        tag_names: parsed.tags,
        handles,
        due,
        start,
        rule,
        until,
        remind,
        description: None,
    })
}

/// Stores a validated task inside the caller's transaction, which already holds
/// the instance lock: total limit, active limit, the rate limit when `check_rate`
/// (the tasks an event template creates skip it, EV002), insert (`created_at` is
/// `now`), the rule anchored at the due date, the tag links (`tag_gone`,
/// `tag_count`, `tag_limit`, `tag_rate`). Returns the internal id. On error the
/// caller rolls back, so nothing is written.
pub(super) async fn insert_valid(
    tx: &mut Transaction<'_, Postgres>,
    valid: &ValidTask,
    check_rate: bool,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let (total, active, recent): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE completed_at IS NULL),
                count(*) FILTER (WHERE created_at >
                    COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                    - make_interval(secs => $1::float8))
           FROM tasks",
    )
    .bind(RATE_WINDOW_SECS as f64)
    .bind(now)
    .fetch_one(&mut **tx)
    .await?;
    if total >= MAX_TOTAL_TASKS {
        leptos::logging::warn!("task total limit reached");
        return Err(TaskError::TotalReached);
    }
    if active >= MAX_ACTIVE_TASKS {
        leptos::logging::warn!("task limit reached");
        return Err(TaskError::LimitReached);
    }
    if check_rate && recent >= MAX_CREATES_PER_WINDOW {
        leptos::logging::warn!("task rate limit hit");
        return Err(TaskError::RateLimited);
    }
    let [due_y, due_m, due_d] = date_parts(valid.due);
    let [start_y, start_m, start_d] = date_parts(valid.start);
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO tasks (title, created_at, due_date, start_date, remind_at, description)
         VALUES ($1, COALESCE(to_timestamp($2::bigint::float8), clock_timestamp()),
                 make_date($3::int, $4::int, $5::int), make_date($6::int, $7::int, $8::int),
                 $9::text::time, $10)
         RETURNING id",
    )
    .bind(&valid.title)
    .bind(now)
    .bind(due_y)
    .bind(due_m)
    .bind(due_d)
    .bind(start_y)
    .bind(start_m)
    .bind(start_d)
    .bind(valid.remind.map(|r| r.to_string()))
    .bind(&valid.description)
    .fetch_one(&mut **tx)
    .await?;
    if let (Some(rule), Some(due)) = (valid.rule, valid.due) {
        recur_store::save(tx, id, rule, valid.until, due).await?;
    }
    tag_store::add_to_task(tx, id, &valid.handles, &valid.tag_names, now).await?;
    leptos::logging::log!(
        "task created: title_length={} tags={} recurring={}",
        valid.title.chars().count(),
        valid.tag_names.len() + valid.handles.len(),
        valid.rule.is_some()
    );
    Ok(id)
}

/// Splits an optional date into year, month and day for `make_date`; `NULL`
/// parts make it `NULL` (an absent date).
fn date_parts(date: Option<CalDate>) -> [Option<i32>; 3] {
    match date {
        Some(d) => [Some(d.year), Some(d.month as i32), Some(d.day as i32)],
        None => [None; 3],
    }
}

/// Takes the lock on the `instance` row that serialises creates, unchecks and
/// tag and view creation (`design/conventions.md`, "Single owner").
pub async fn lock_instance(tx: &mut Transaction<'_, Postgres>) -> Result<(), TaskError> {
    sqlx::query_scalar::<_, i32>("SELECT 1 FROM instance WHERE id = 1 FOR UPDATE")
        .fetch_one(&mut **tx)
        .await?;
    Ok(())
}

/// The task as read by [`set_completed`]: internal id, checked, due date, start
/// date (text), checked-recurring-today, and today in the zone (text).
type CheckRow = (i64, bool, Option<String>, Option<String>, bool, String);

/// How to set a task's completion: the target state and what the page showed.
#[derive(Debug, Clone, Copy)]
pub struct Check<'a> {
    /// The target state: checked (`true`) or unchecked.
    pub completed: bool,
    /// The owner confirmed "Are all subtasks done?" (TK009): checking a parent
    /// completes its open subtasks too.
    pub complete_subtasks: bool,
    /// The due date the row showed (`YYYY-MM-DD`, empty for none).
    pub shown_due: &'a str,
    /// The validated time zone of "today".
    pub zone: &'a str,
}

/// Sets the task named by `handle` to checked (`completed = true`) or unchecked,
/// without confirming the completion of open subtasks: see [`set_completed_with`].
pub async fn set_completed(
    pool: &PgPool,
    handle: &str,
    completed: bool,
    shown_due: &str,
    zone: &str,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let check = Check {
        completed,
        complete_subtasks: false,
        shown_due,
        zone,
    };
    set_completed_with(pool, handle, &check, now).await
}

/// Sets the task named by `handle` to checked (`check.completed = true`) or
/// unchecked. Repeating a call gives the same state.
///
/// `check.shown_due` is the due date the row showed and `check.zone` the validated
/// time zone of "today" (see [`super::timezone`]). Everything runs in a transaction
/// holding the instance lock.
///
/// Check of a parent with open subtasks (TK009, `design/subtasks.md` "Checking"):
/// without `check.complete_subtasks` nothing is written and the error is
/// `subtask_open`; with it the open subtasks are completed in the same
/// transaction, with the same completion time as the parent.
///
/// Check of a normal task: keeps an existing completion time. Check of a task
/// with an active recurrence rule: only if the stored due date equals `shown_due`
/// (compare-and-set; otherwise nothing changes and the result is success) the task
/// moves to its next due date ([`next_due_until`]), with the start date at the same
/// distance, the previous dates and `last_completed_at` stored, `completed_at`
/// left null; then all its subtasks are active again (a checklist per occurrence;
/// `task_limit` when that would pass [`MAX_ACTIVE_TASKS`], nothing written). When
/// the next date would pass the rule's last day or 2100-12-31 the task is completed like a normal one
/// and its rule ends.
///
/// Uncheck of a completed task: fails with [`TaskError::LimitReached`] when
/// [`MAX_ACTIVE_TASKS`] are already active; a rule that had ended is active again.
/// Uncheck of a recurring task that was checked today restores the previous due
/// and start dates (one level); in every other state it changes nothing. An
/// uncheck changes only the task itself, never its subtasks or its parent.
/// A check that completes a task (or moves it on) stops its timer (TK013) and runs its actions (TK012), also those of
/// the subtasks completed with it; a task or tag limit then refuses the whole check. An
/// uncheck removes what the actions of that check created, if it is unchanged
/// ([`action_store`]), and puts back the titles it changed ([`title_store`], TK014).
/// A malformed or unknown handle is [`TaskError::Gone`] in every case, with
/// nothing written. Handles are never logged.
pub async fn set_completed_with(
    pool: &PgPool,
    handle: &str,
    check: &Check<'_>,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Err(gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let row: Option<CheckRow> = sqlx::query_as(
        "WITH c AS (SELECT COALESCE(to_timestamp($2::bigint::float8), clock_timestamp()) AS at)
         SELECT t.id, t.completed_at IS NOT NULL,
                to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.start_date, 'YYYY-MM-DD'),
                COALESCE((t.last_completed_at AT TIME ZONE $3::text)::date
                         = (c.at AT TIME ZONE $3::text)::date, false),
                to_char((c.at AT TIME ZONE $3::text)::date, 'YYYY-MM-DD')
           FROM tasks t, c WHERE t.public_id = $1::uuid",
    )
    .bind(&handle)
    .bind(now)
    .bind(check.zone)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, was_completed, due, start, done_today, today)) = row else {
        return Err(gone());
    };
    let stored = recur_store::load(&mut tx, id).await?;
    if check.completed {
        let open = subtask_store::open_subtasks(&mut tx, id).await?;
        check_completion(open.len() as i64, check.complete_subtasks).inspect_err(|e| {
            leptos::logging::warn!("check refused: code={}", e.code());
        })?;
        // The day the actions count from (TK012).
        let day = parse_date(&today)
            .ok()
            .flatten()
            .ok_or_else(|| TaskError::Internal("today is not a date".into()))?;
        // The tasks this check completes: the task itself if it was open, and its
        // open subtasks.
        let checked: Vec<i64> = (!was_completed)
            .then_some(id)
            .into_iter()
            .chain(open)
            .collect();
        let titles = title_store::read(&mut tx, id).await?;
        // Whether something was checked, and the task whose uncheck undoes it all.
        let undone_with = match stored {
            Some(stored) if stored.active && !was_completed => {
                let state = RecurringState {
                    id,
                    due,
                    start,
                    today,
                };
                match advance_recurring(&mut tx, &state, stored, check.shown_due, now).await? {
                    Advanced::MovedOn => {
                        subtask_store::reopen_all(&mut tx, id).await?;
                        title_store::restore_originals(&mut tx, id).await?;
                        Some(Some(id))
                    }
                    Advanced::Ended => {
                        subtask_store::complete_open(&mut tx, id).await?;
                        Some(None)
                    }
                    Advanced::Ignored => None,
                }
            }
            _ => {
                check_plain(&mut tx, id, now).await?;
                subtask_store::complete_open(&mut tx, id).await?;
                Some(None)
            }
        };
        if let Some(undone_with) = undone_with {
            timer_store::stop_tasks(&mut tx, &checked).await?;
            action_store::run_completed(&mut tx, &checked, undone_with, day, now).await?;
            title_store::remember(&mut tx, &titles, &checked, undone_with).await?;
        }
    } else if was_completed {
        // First, so the tasks it removes make room under the active limit.
        action_store::undo_completed(&mut tx, id).await?;
        title_store::undo(&mut tx, id).await?;
        uncheck_completed(&mut tx, id).await?;
    } else if stored.is_some() && done_today && restore_previous_dates(&mut tx, id).await? {
        action_store::undo_completed(&mut tx, id).await?;
        title_store::undo(&mut tx, id).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Marks a normal task completed, keeping an existing completion time.
async fn check_plain(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
    now: Option<i64>,
) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE tasks
            SET completed_at = COALESCE(completed_at,
                    COALESCE(to_timestamp($2::bigint::float8), clock_timestamp()))
          WHERE id = $1",
    )
    .bind(id)
    .bind(now)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Makes a completed task active again (within the active limit) and revives a
/// recurrence rule that had ended.
async fn uncheck_completed(tx: &mut Transaction<'_, Postgres>, id: i64) -> Result<(), TaskError> {
    let active: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE completed_at IS NULL")
        .fetch_one(&mut **tx)
        .await?;
    if active >= MAX_ACTIVE_TASKS {
        leptos::logging::warn!("task limit reached on uncheck");
        return Err(TaskError::LimitReached);
    }
    sqlx::query("UPDATE tasks SET completed_at = NULL WHERE id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    sqlx::query("UPDATE task_recurrence SET active = true WHERE task_id = $1")
        .bind(id)
        .execute(&mut **tx)
        .await?;
    Ok(())
}

/// Undoes the latest check of a recurring task: the previous due and start dates
/// come back and the undo information is cleared, so a repeat changes nothing. Returns
/// whether there was a check to undo.
async fn restore_previous_dates(
    tx: &mut Transaction<'_, Postgres>,
    id: i64,
) -> Result<bool, TaskError> {
    let restored = sqlx::query(
        "UPDATE tasks t
            SET due_date = r.prev_due_date, start_date = r.prev_start_date,
                last_completed_at = NULL, updated_at = clock_timestamp()
           FROM task_recurrence r
          WHERE t.id = $1 AND r.task_id = t.id AND r.prev_due_date IS NOT NULL",
    )
    .bind(id)
    .execute(&mut **tx)
    .await?;
    if restored.rows_affected() > 0 {
        sqlx::query(
            "UPDATE task_recurrence SET prev_due_date = NULL, prev_start_date = NULL
              WHERE task_id = $1",
        )
        .bind(id)
        .execute(&mut **tx)
        .await?;
    }
    Ok(restored.rows_affected() > 0)
}

/// What [`advance_recurring`] needs to know about the task.
struct RecurringState {
    /// Internal id.
    id: i64,
    /// Stored due date (`YYYY-MM-DD`).
    due: Option<String>,
    /// Stored start date.
    start: Option<String>,
    /// Today in the owner's zone (`YYYY-MM-DD`).
    today: String,
}

/// The pauses that apply to a recurring task (`design/recurrence.md`, step 2 of
/// "Checking a recurring task"): the period of every event that pauses it
/// (`event_pauses`, EV001), in start order.
pub(super) async fn pause_windows(
    tx: &mut Transaction<'_, Postgres>,
    task_id: i64,
) -> Result<Vec<Pause>, TaskError> {
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT to_char(e.start_date, 'YYYY-MM-DD'), to_char(e.end_date, 'YYYY-MM-DD')
           FROM event_pauses p JOIN events e ON e.id = p.event_id
          WHERE p.task_id = $1
          ORDER BY e.start_date, e.id",
    )
    .bind(task_id)
    .fetch_all(&mut **tx)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(from, to)| {
            let from = parse_date(&from).ok().flatten()?;
            let to = parse_date(&to).ok().flatten()?;
            Some(Pause { from, to })
        })
        .collect())
}

/// What [`advance_recurring`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Advanced {
    /// The task moved on to its next occurrence.
    MovedOn,
    /// The next date would pass the last day or 2100-12-31: the task was completed and its rule ended.
    Ended,
    /// The shown due date was not the stored one: nothing changed.
    Ignored,
}

/// Checks a recurring task: moves it on if `shown_due` is still its due date,
/// otherwise changes nothing (a replay or a stale page).
async fn advance_recurring(
    tx: &mut Transaction<'_, Postgres>,
    state: &RecurringState,
    stored: recur_store::Stored,
    shown_due: &str,
    now: Option<i64>,
) -> Result<Advanced, TaskError> {
    let current = state
        .due
        .as_deref()
        .and_then(|d| parse_date(d).ok().flatten());
    let shown = parse_date(shown_due).ok().flatten();
    let (Some(current), Some(today)) = (
        current.filter(|due| shown == Some(*due)),
        parse_date(&state.today).ok().flatten(),
    ) else {
        leptos::logging::warn!("recurring check ignored: shown due date is not the stored one");
        return Ok(Advanced::Ignored);
    };
    let start = state
        .start
        .as_deref()
        .and_then(|d| parse_date(d).ok().flatten());
    let pauses = pause_windows(tx, state.id).await?;
    let next = next_due_until(
        stored.rule,
        stored.until,
        stored.anchor,
        current,
        today,
        &pauses,
    );
    match next {
        Some(next) => {
            sqlx::query(
                "UPDATE tasks
                    SET due_date = $2::text::date, start_date = $3::text::date,
                        last_completed_at =
                            COALESCE(to_timestamp($4::bigint::float8), clock_timestamp()),
                        updated_at = clock_timestamp()
                  WHERE id = $1",
            )
            .bind(state.id)
            .bind(next.to_string())
            .bind(shifted_start(current, start, next).map(|d| d.to_string()))
            .bind(now)
            .execute(&mut **tx)
            .await?;
            sqlx::query(
                "UPDATE task_recurrence
                    SET prev_due_date = $2::text::date, prev_start_date = $3::text::date
                  WHERE task_id = $1",
            )
            .bind(state.id)
            .bind(current.to_string())
            .bind(state.start.as_deref())
            .execute(&mut **tx)
            .await?;
            // Without the pauses the next date may have been an earlier one.
            let unpaused = next_due(stored.rule, stored.anchor, current, today, &[]);
            event_pause::remember(tx, state.id, unpaused.unwrap_or(next), next).await?;
            Ok(Advanced::MovedOn)
        }
        None => {
            leptos::logging::log!("recurrence ended: next date is past the last day");
            check_plain(tx, state.id, now).await?;
            sqlx::query("UPDATE task_recurrence SET active = false WHERE task_id = $1")
                .bind(state.id)
                .execute(&mut **tx)
                .await?;
            Ok(Advanced::Ended)
        }
    }
}

/// Logs a missing task (never the handle) and returns [`TaskError::Gone`].
fn gone() -> TaskError {
    leptos::logging::warn!("task gone");
    TaskError::Gone
}

/// Finds the internal id of the task named by `handle`. A malformed or unknown
/// handle is [`TaskError::Gone`] in every case (logged without the handle).
pub(super) async fn find_task(conn: &mut PgConnection, handle: &str) -> Result<i64, TaskError> {
    let found: Option<i64> = match parse_handle(handle) {
        Some(handle) => {
            sqlx::query_scalar("SELECT id FROM tasks WHERE public_id = $1::uuid")
                .bind(handle)
                .fetch_optional(conn)
                .await?
        }
        None => None,
    };
    found.ok_or_else(gone)
}
