//! The server function of a task's actions (TK012, `design/actions.md`). A dialog
//! function: it does not redirect; an error carries only its code.

use super::{
    book::{Book, Moment},
    calls::Change,
    error::TaskError,
};
use leptos::prelude::*;

use super::api::TaskDetail;

/// Replaces the actions that the task `task` (a handle) runs when `trigger` fires
/// (`completed` or `timer_ended`) and returns the task as saved. `actions` has one action per line, in
/// order: type, tab, days, tab, title (`create_task\t1\tPut the clothes away`); empty
/// removes them all. Errors: `task_gone` (404), `action_invalid`, `action_days`,
/// `action_limit` and the title and tag rules; nothing is written then. Runs the
/// `Origin` guard first and needs a session.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn save_task_actions(
    task: String,
    trigger: String,
    actions: String,
) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(SaveTaskActions {
        task,
        trigger,
        actions,
    })
    .await
}

impl Change<TaskDetail> for SaveTaskActions {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self {
            task,
            trigger,
            actions,
        } = self;
        book.save_actions(&task, &trigger, &actions)
    }
}
