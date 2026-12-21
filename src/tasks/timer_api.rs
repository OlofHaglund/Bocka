//! The server functions of task timers (TK013, `design/timer.md`). Dialog functions:
//! they do not redirect; an error carries only its code.

use leptos::prelude::*;

use super::{api::TaskDetail, timers::TimerStatus};

/// Starts the timer of the task `task` (a handle) for `minutes` (1 to 1440), or starts
/// it over, and returns the task. The server works out the end time. Errors:
/// `timer_invalid`, `timer_checked`, `task_gone` (404). Runs the `Origin` guard first
/// and needs a session.
#[server]
pub async fn start_timer(task: String, minutes: String) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{http, timer_store};
    let caller = http::begin_api().await?;
    timer_store::start(&caller.state.pool, &task, &minutes, None)
        .await
        .map_err(http::reject)
}

/// Stops the timer of the task `task` without running its actions and returns the
/// task. Harmless when none runs. Errors: `task_gone` (404). Runs the `Origin` guard
/// first and needs a session.
#[server]
pub async fn stop_timer(task: String) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{http, timer_store};
    let caller = http::begin_api().await?;
    timer_store::stop(&caller.state.pool, &task)
        .await
        .map_err(http::reject)
}

/// The running timers and those that ended in the last 12 hours, of tasks that are not
/// checked. Read-only; needs a session (401 without).
#[server]
pub async fn list_timers() -> Result<TimerStatus, ServerFnError> {
    use crate::tasks::{http, timer_store};
    let caller = http::read_caller().await?;
    timer_store::status(&caller.state.pool, None)
        .await
        .map_err(http::reject)
}
