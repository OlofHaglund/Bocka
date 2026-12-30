//! The server functions of subtasks (TK009, `design/subtasks.md` "Creating a
//! subtask"): `create_subtask`, called by the detail view's "Add subtask" field;
//! and of connecting a task to another (TK010, "Connecting by dragging"):
//! `set_task_parent`, called on a drop, by Undo and by the context menu, and the
//! read-only `list_parent_candidates` of the "Make subtask of…" dialog. Dialog
//! functions: they do not redirect, they return their result or an error that
//! carries only an error code and sets a matching HTTP status
//! ([`super::http::reject`]).

use super::{
    book::{Book, Moment},
    calls::{Ask, Change},
    error::TaskError,
};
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
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn create_subtask(parent: String, title: String) -> Result<SubtaskItem, ServerFnError> {
    crate::tasks::http::change(CreateSubtask { parent, title }).await
}

impl Change<SubtaskItem> for CreateSubtask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<SubtaskItem, TaskError> {
        let Self { parent, title } = self;
        book.create_subtask(&parent, &title, now.at)
    }
}

/// Makes the task `task` (a handle) a subtask of the task `parent` (a handle), or a
/// task of its own when `parent` is empty, and returns the handle of its previous
/// parent (`None` when it had none), which Undo sends back as `parent`. Moving a
/// subtask onto another task moves it. Errors: `task_gone` (404) for a malformed,
/// unknown or deleted handle in either field, `subtask_self` when both name one
/// task, `subtask_depth` when the parent is a subtask or the task has subtasks,
/// `subtask_recur` for a repeating task, `subtask_limit` when the parent has 50
/// subtasks. Runs the `Origin` guard first, then requires a session; the rules are
/// checked in the same change, and on any error nothing is
/// written.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn set_task_parent(
    task: String,
    parent: String,
) -> Result<Option<String>, ServerFnError> {
    crate::tasks::http::change(SetTaskParent { task, parent }).await
}

impl Change<Option<String>> for SetTaskParent {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<Option<String>, TaskError> {
        let Self { task, parent } = self;
        book.set_parent(&task, &parent)
    }
}

/// Returns the tasks the task `task` (a handle) could become a subtask of, newest
/// first: active tasks that are not subtasks, not `task` itself or its current
/// parent, and below the subtask limit (handle and title; render titles as text
/// only). A task with subtasks is `subtask_depth`, a repeating task
/// `subtask_recur`, a malformed, unknown or deleted handle `task_gone` (404).
/// Read-only, so no `Origin` check; without a session this is status 401 and
/// nothing is read.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_parent_candidates(task: String) -> Result<Vec<TaskRef>, ServerFnError> {
    crate::tasks::http::ask(ListParentCandidates { task }).await
}

impl Ask<Vec<TaskRef>> for ListParentCandidates {
    fn ask(self, book: &Book, _: Moment<'_>) -> Result<Vec<TaskRef>, TaskError> {
        let Self { task } = self;
        book.parent_candidates(&task)
    }
}
