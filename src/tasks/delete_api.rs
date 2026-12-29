//! Server functions for deleting (TK007, VL003; `design/deleting.md`): a task with
//! undo, a custom view and an event. They do not redirect: errors carry only an
//! error code and set the HTTP status (see [`super::api`]). Every one runs the
//! `Origin` guard and checks the session first.

use leptos::prelude::*;

/// Deletes the task `task` for good and returns the undo token (a random UUID the
/// page keeps in memory; it works for 60 seconds). The task's tag links,
/// recurrence and pauses go with it, and unused tags are cleaned up. A malformed
/// or unknown handle is `task_gone`. Runs the `Origin` guard first.
#[server]
pub async fn delete_task(task: String) -> Result<String, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.delete_task(&task, now.at))
        .await
        .map_err(http::reject)
}

/// Brings back the task of an undo token (single use, 60 seconds), with its old
/// handle, tags and pauses. An unknown, used, expired or malformed token is
/// `undo_gone`; the task limits apply (`task_limit`, `task_total`, `tag_limit`).
/// Runs the `Origin` guard first.
#[server]
pub async fn undo_delete_task(token: String) -> Result<(), ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.undo_delete_task(&token, now))
        .await
        .map_err(http::reject)
}

/// Deletes the custom view `view` (a handle). Tasks are not changed. Anything that
/// is not a custom view (an event, tag, task, a default view, junk) is `view_gone`
/// and deletes nothing. Runs the `Origin` guard first.
#[server]
pub async fn delete_view(view: String) -> Result<(), ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, _| book.delete_view(&view))
        .await
        .map_err(http::reject)
}

/// Deletes the event `event` (a handle). Tasks are not changed. Anything that is
/// not an event is `view_gone` and deletes nothing. Runs the `Origin` guard first.
#[server]
pub async fn delete_event(event: String) -> Result<(), ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.delete_event(&event, now))
        .await
        .map_err(http::reject)
}
