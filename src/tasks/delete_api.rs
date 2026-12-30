//! Server functions for deleting (TK007, VL003; `design/deleting.md`): a task with
//! undo, a custom view and an event. They do not redirect: errors carry only an
//! error code and set the HTTP status (see [`super::api`]). Every one runs the
//! `Origin` guard and checks the session first.

use super::{
    book::{Book, Moment},
    calls::Change,
    error::TaskError,
};
use leptos::prelude::*;

/// Deletes the task `task` for good and returns the undo token (a random UUID the
/// page keeps in memory; it works for 60 seconds). The task's tag links,
/// recurrence and pauses go with it, and unused tags are cleaned up. A malformed
/// or unknown handle is `task_gone`. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn delete_task(task: String) -> Result<String, ServerFnError> {
    crate::tasks::http::change(DeleteTask { task }).await
}

impl Change<String> for DeleteTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<String, TaskError> {
        let Self { task } = self;
        book.delete_task(&task, now.at)
    }
}

/// Brings back the task of an undo token (single use, 60 seconds), with its old
/// handle, tags and pauses. An unknown, used, expired or malformed token is
/// `undo_gone`; the task limits apply (`task_limit`, `task_total`, `tag_limit`).
/// Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn undo_delete_task(token: String) -> Result<(), ServerFnError> {
    crate::tasks::http::change(UndoDeleteTask { token }).await
}

impl Change<()> for UndoDeleteTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self { token } = self;
        book.undo_delete_task(&token, now)
    }
}

/// Deletes the custom view `view` (a handle). Tasks are not changed. Anything that
/// is not a custom view (an event, tag, task, a default view, junk) is `view_gone`
/// and deletes nothing. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn delete_view(view: String) -> Result<(), ServerFnError> {
    crate::tasks::http::change(DeleteView { view }).await
}

impl Change<()> for DeleteView {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<(), TaskError> {
        let Self { view } = self;
        book.delete_view(&view)
    }
}

/// Deletes the event `event` (a handle). Tasks are not changed. Anything that is
/// not an event is `view_gone` and deletes nothing. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn delete_event(event: String) -> Result<(), ServerFnError> {
    crate::tasks::http::change(DeleteEvent { event }).await
}

impl Change<()> for DeleteEvent {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self { event } = self;
        book.delete_event(&event, now)
    }
}
