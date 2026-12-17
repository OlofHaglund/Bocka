//! Delaying a task (TK011, `design/task-model.md` "Delaying"): the pure rule for the
//! new dates and the database use case. Server-only.

use sqlx::PgPool;

use super::{
    error::TaskError,
    recurrence::{add_days, shifted_start},
    service::{find_task, lock_instance},
    template_store::today_in,
    validation::{CalDate, DateError, parse_date},
};

/// The word for the day after today in the owner's zone.
pub const TOMORROW: &str = "tomorrow";

/// Why a task cannot be delayed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DelayError {
    /// The new day is not after both today and the current due date.
    NotLater,
    /// The task is already checked.
    Done,
}

impl DelayError {
    /// The error code (texts in `messages`).
    pub fn code(self) -> &'static str {
        match self {
            Self::NotLater => "delay_date",
            Self::Done => "delay_done",
        }
    }
}

/// The start date of a task delayed to `to`: it moves as many days as the due date.
/// `to` must be after `today` and after the current due date (`delay_date`).
/// Without a due date the start date stays, and may not be after `to`
/// (`date_order`).
pub fn delayed_start(
    due: Option<CalDate>,
    start: Option<CalDate>,
    to: CalDate,
    today: CalDate,
) -> Result<Option<CalDate>, TaskError> {
    if to <= today || due.is_some_and(|due| to <= due) {
        return Err(DelayError::NotLater.into());
    }
    match due {
        Some(due) => Ok(shifted_start(due, start, to)),
        None if start.is_some_and(|start| start > to) => Err(DateError::Order.into()),
        None => Ok(start),
    }
}

/// Moves the due date of the active task `handle` to `raw_to` (`YYYY-MM-DD`, or
/// [`TOMORROW`] counted in `zone`) and its start date with it, and returns the new
/// due date. Only the dates change: the repeat rule keeps its anchor, so a
/// recurring task goes on as planned after this occurrence; the reminder is due
/// again on the new day. Runs in one transaction holding the instance lock, so it
/// never mixes with a check. `now` is the clock (tests).
pub async fn delay_task(
    pool: &PgPool,
    handle: &str,
    raw_to: &str,
    zone: &str,
    now: Option<i64>,
) -> Result<String, TaskError> {
    let chosen = if raw_to == TOMORROW {
        None
    } else {
        Some(parse_date(raw_to)?.ok_or(DateError::Invalid)?)
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id = find_task(&mut tx, handle).await?;
    let today = today_in(&mut tx, zone, now).await?;
    let (due, start, done): (Option<String>, Option<String>, bool) = sqlx::query_as(
        "SELECT to_char(due_date, 'YYYY-MM-DD'), to_char(start_date, 'YYYY-MM-DD'),
                completed_at IS NOT NULL
           FROM tasks WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if done {
        return Err(DelayError::Done.into());
    }
    let stored = |text: Option<String>| text.and_then(|t| parse_date(&t).ok().flatten());
    let to = chosen
        .or_else(|| add_days(today, 1))
        .ok_or(DateError::Range)?;
    let start = delayed_start(stored(due), stored(start), to, today).inspect_err(|e| {
        leptos::logging::warn!("delay rejected: code={}", e.code());
    })?;
    sqlx::query(
        "UPDATE tasks SET due_date = $2::text::date, start_date = $3::text::date,
                reminded_for = NULL, updated_at = clock_timestamp()
          WHERE id = $1",
    )
    .bind(id)
    .bind(to.to_string())
    .bind(start.map(|d| d.to_string()))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    leptos::logging::log!("task delayed");
    Ok(to.to_string())
}
