//! Server functions for completed tasks (TK016, `design/task-model.md` "Old completed
//! tasks"): the list of the settings, how long completed tasks are kept, and
//! unchecking from the list. Deleting uses `delete_task` and its undo.
//!
//! `list_completed` is read-only; the others run the `Origin` guard and check the
//! session before they read or write anything.

use super::{
    book::{Book, Moment},
    calls::{Ask, Change},
    error::TaskError,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::api::TagView;

/// The most completed tasks the list returns; the list says when there are more.
pub const LIST_MAX: usize = 500;

/// One completed task in the list.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedTask {
    /// The task's handle (`public_id`, a UUID).
    pub id: String,
    /// The title; render as text only.
    pub title: String,
    /// Its tags.
    pub tags: Vec<TagView>,
    /// The day it was checked in the owner's zone, `YYYY-MM-DD`.
    pub completed_on: String,
    /// The title of its parent when it is a subtask; render as text only.
    pub parent: Option<String>,
}

/// The completed tasks and the setting.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompletedList {
    /// How long completed tasks are kept: `month` or `never`.
    pub keep: String,
    /// The tasks checked in the last month (all with `never`), newest first, at most
    /// [`LIST_MAX`].
    pub tasks: Vec<CompletedTask>,
    /// There are more than [`LIST_MAX`].
    pub more: bool,
    /// Today in the owner's zone, for the dates.
    pub today: String,
}

/// Returns the completed tasks for the settings. Read-only, so no `Origin` check;
/// without a session this is status 401 and nothing is read.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_completed() -> Result<CompletedList, ServerFnError> {
    crate::tasks::http::ask(ListCompleted {}).await
}

impl Ask<CompletedList> for ListCompleted {
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<CompletedList, TaskError> {
        Ok(book.completed_list(now))
    }
}

/// Sets how long completed tasks are kept: `month` or `never` (else `keep_invalid`).
/// Choosing `month` holds the removal back 24 hours. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn set_keep_completed(keep: String) -> Result<(), ServerFnError> {
    crate::tasks::http::change(SetKeepCompleted { keep }).await
}

impl Change<()> for SetKeepCompleted {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self { keep } = self;
        book.set_keep_completed(&keep, now.at)
    }
}

/// Unchecks the task `task` from the list, with the rules of the checkbox (the limit
/// of open tasks, a repeating task's undo). Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn reopen_task(task: String) -> Result<(), ServerFnError> {
    crate::tasks::http::change(ReopenTask { task }).await
}

impl Change<()> for ReopenTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self { task } = self;
        book.uncheck_task(&task, now)
    }
}
