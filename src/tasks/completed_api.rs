//! Server functions for completed tasks (TK016, `design/task-model.md` "Old completed
//! tasks"): the list of the settings, how long completed tasks are kept, and
//! unchecking from the list. Deleting uses `delete_task` and its undo.
//!
//! `list_completed` is read-only; the others run the `Origin` guard and check the
//! session before they read or write anything.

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
#[server]
pub async fn list_completed() -> Result<CompletedList, ServerFnError> {
    use crate::tasks::{completed, http};
    let caller = http::read_caller().await?;
    let zone = http::request_zone(&caller.state.pool).await;
    completed::list(&caller.state.pool, &zone, None)
        .await
        .map_err(http::reject)
}

/// Sets how long completed tasks are kept: `month` or `never` (else `keep_invalid`).
/// Choosing `month` holds the removal back 24 hours. Runs the `Origin` guard first.
#[server]
pub async fn set_keep_completed(keep: String) -> Result<(), ServerFnError> {
    use crate::tasks::{completed, http};
    let caller = http::begin_api().await?;
    completed::set_keep(&caller.state.pool, &keep, None)
        .await
        .map_err(http::reject)
}

/// Unchecks the task `task` from the list, with the rules of the checkbox (the limit
/// of open tasks, a repeating task's undo). Runs the `Origin` guard first.
#[server]
pub async fn reopen_task(task: String) -> Result<(), ServerFnError> {
    use crate::tasks::{http, service};
    let caller = http::begin_api().await?;
    let zone = http::request_zone(&caller.state.pool).await;
    let check = service::Check {
        completed: false,
        complete_subtasks: false,
        shown_due: "",
        zone: &zone,
    };
    service::set_completed_with(&caller.state.pool, &task, &check, None)
        .await
        .map_err(http::reject)
}
