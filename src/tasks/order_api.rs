//! The server function for changing the order of the tasks (TK017, `design/task-model.md`
//! "Order"), called on a drop and by the context menu. It does not redirect: errors carry only
//! an error code and set the HTTP status (see [`super::api`]).

use super::{
    book::{Book, Moment},
    calls::Change,
    error::TaskError,
};
use leptos::prelude::*;

/// Moves the task `task` right next to the task `other` (handles) in every list: to the side
/// of the newer tasks with `newer`, otherwise of the older ones. Views show the newest first
/// and a parent its oldest subtask first, so the page decides which one is above. A malformed,
/// unknown or deleted handle in either field is `task_gone` (404) and nothing is written.
/// Runs the `Origin` guard first, then requires a session.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn move_task(task: String, other: String, newer: bool) -> Result<(), ServerFnError> {
    crate::tasks::http::change(MoveTask { task, other, newer }).await
}

impl Change<()> for MoveTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self { task, other, newer } = self;
        book.move_task(&task, &other, newer, now.at)
    }
}
