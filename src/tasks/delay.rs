//! Delaying a task (TK011, `design/task-model.md` "Delaying"): the rule for the
//! new dates. Server-only.

use super::{
    error::TaskError,
    recurrence::shifted_start,
    validation::{CalDate, DateError},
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
