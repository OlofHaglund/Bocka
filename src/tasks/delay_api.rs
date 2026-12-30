//! The server function for delaying a task (TK011, `design/task-model.md`
//! "Delaying"), called by the context menu. It does not redirect: errors carry only
//! an error code and set the HTTP status (see [`super::api`]).

use super::{
    book::{Book, Moment},
    calls::Change,
    error::TaskError,
};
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
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn delay_task(task: String, to: String) -> Result<String, ServerFnError> {
    crate::tasks::http::change(DelayTask { task, to }).await
}

impl Change<String> for DelayTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<String, TaskError> {
        let Self { task, to } = self;
        book.delay_task(&task, &to, now)
    }
}
