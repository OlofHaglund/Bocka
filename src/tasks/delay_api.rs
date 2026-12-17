//! The server function for delaying a task (TK011, `design/task-model.md`
//! "Delaying"), called by the context menu. It does not redirect: errors carry only
//! an error code and set the HTTP status (see [`super::api`]).

use leptos::prelude::*;

/// Delays the active task `task` (a handle) to the day `to`: `YYYY-MM-DD`, or the
/// word `tomorrow`, which the server counts in the owner's zone, so a page left
/// open past midnight still means the right day. Returns the new due date. The
/// start date moves by the same number of days; a repeat rule is not changed.
/// Errors: `task_gone` (404), `delay_done` for a checked task, `delay_date` for a
/// day that is not after today and the current due date, `date_invalid`,
/// `date_range`, and `date_order` for a task without a due date that starts later.
/// Runs the `Origin` guard first, then requires a session; on any error nothing is
/// written.
#[server]
pub async fn delay_task(task: String, to: String) -> Result<String, ServerFnError> {
    use crate::tasks::{delay, http};
    let caller = http::begin_api().await?;
    let zone = http::request_zone(&caller.state.pool).await;
    delay::delay_task(&caller.state.pool, &task, &to, &zone, None)
        .await
        .map_err(http::reject)
}
