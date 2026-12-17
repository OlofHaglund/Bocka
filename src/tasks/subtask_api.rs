//! The server functions of subtasks (TK009, `design/subtasks.md` "Creating a
//! subtask"): `create_subtask`, called by the detail view's "Add subtask" field;
//! and of connecting a task to another (TK010, "Connecting by dragging"):
//! `set_task_parent`, called on a drop, by Undo and by the context menu, and the
//! read-only `list_parent_candidates` of the "Make subtask of…" dialog. Dialog
//! functions: they do not redirect, they return their result or an error that
//! carries only an error code and sets a matching HTTP status
//! ([`super::http::reject`]).

use leptos::prelude::*;

use super::api::{SubtaskItem, TaskRef};

/// Creates a subtask of the task `parent` (a handle) for the signed-in user and
/// returns it (handle, title, tags, not completed). `#word` tokens in `title`
/// become tags, as in the create form; a subtask gets no dates. Errors:
/// `task_gone` (404) for a malformed, unknown or deleted parent, `subtask_depth`
/// when the parent is itself a subtask, `subtask_limit` at 50 subtasks, the title
/// and tag rules, and the task and tag limits (`task_total`, `task_limit`,
/// `task_rate`, `tag_limit`, ...). Runs the `Origin` guard first, then requires a
/// session; on any error nothing is written.
#[server]
pub async fn create_subtask(parent: String, title: String) -> Result<SubtaskItem, ServerFnError> {
    use crate::tasks::{http, subtask_store};
    let caller = http::begin_api().await?;
    subtask_store::create(&caller.state.pool, &parent, &title, None)
        .await
        .map_err(http::reject)
}

/// Makes the task `task` (a handle) a subtask of the task `parent` (a handle), or a
/// task of its own when `parent` is empty, and returns the handle of its previous
/// parent (`None` when it had none), which Undo sends back as `parent`. Moving a
/// subtask onto another task moves it. Errors: `task_gone` (404) for a malformed,
/// unknown or deleted handle in either field, `subtask_self` when both name one
/// task, `subtask_depth` when the parent is a subtask or the task has subtasks,
/// `subtask_recur` for a repeating task, `subtask_limit` when the parent has 50
/// subtasks. Runs the `Origin` guard first, then requires a session; the rules are
/// checked in a transaction holding the instance lock, and on any error nothing is
/// written.
#[server]
pub async fn set_task_parent(
    task: String,
    parent: String,
) -> Result<Option<String>, ServerFnError> {
    use crate::tasks::{http, subtask_store};
    let caller = http::begin_api().await?;
    subtask_store::set_parent(&caller.state.pool, &task, &parent)
        .await
        .map_err(http::reject)
}

/// Returns the tasks the task `task` (a handle) could become a subtask of, newest
/// first: active tasks that are not subtasks, not `task` itself or its current
/// parent, and below the subtask limit (handle and title; render titles as text
/// only). A task with subtasks is `subtask_depth`, a repeating task
/// `subtask_recur`, a malformed, unknown or deleted handle `task_gone` (404).
/// Read-only, so no `Origin` check; without a session this is status 401 and
/// nothing is read.
#[server]
pub async fn list_parent_candidates(task: String) -> Result<Vec<TaskRef>, ServerFnError> {
    use crate::tasks::{http, subtask_store};
    let caller = http::read_caller().await?;
    subtask_store::parent_candidates(&caller.state.pool, &task)
        .await
        .map_err(http::reject)
}
