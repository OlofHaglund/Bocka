//! The server functions of task timers (TK013, `design/timer.md`). Dialog functions:
//! they do not redirect; an error carries only its code.

use super::{
    book::{Book, Moment},
    calls::{Ask, Change},
    error::TaskError,
};
use leptos::prelude::*;

use super::{api::TaskDetail, timers::TimerStatus};

/// Starts the timer of the task `task` (a handle) for `minutes` (1 to 1440), or starts
/// it over, and returns the task. The server works out the end time. Errors:
/// `timer_invalid`, `timer_checked`, `task_gone` (404). Runs the `Origin` guard first
/// and needs a session.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn start_timer(task: String, minutes: String) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(StartTimer { task, minutes }).await
}

impl Change<TaskDetail> for StartTimer {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task, minutes } = self;
        book.start_timer(&task, &minutes, now.at)
    }
}

/// Stops the timer of the task `task` without running its actions and returns the
/// task. Harmless when none runs. Errors: `task_gone` (404). Runs the `Origin` guard
/// first and needs a session.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn stop_timer(task: String) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(StopTimer { task }).await
}

impl Change<TaskDetail> for StopTimer {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task } = self;
        book.stop_timer(&task)
    }
}

/// The running timers and those that ended in the last 12 hours, of tasks that are not
/// checked. Read-only; needs a session (401 without).
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_timers() -> Result<TimerStatus, ServerFnError> {
    crate::tasks::http::ask(ListTimers {}).await
}

impl Ask<TimerStatus> for ListTimers {
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<TimerStatus, TaskError> {
        Ok(book.timers(now.at))
    }
}
