//! Server functions for templates (TK008, EV002, `design/templates.md`) and the
//! data they return.
//!
//! `create_task_from_template` is a form action like `create_task`: it redirects
//! back to the view, with `&notice=from_template` on success or `&error=<code>`
//! on failure. The others are dialog functions: they return the saved values or an
//! error that carries only an error code (see [`super::api`]). `list_templates` and
//! `list_task_choices` are read-only; every other function runs the `Origin` guard and checks the session
//! before it reads or writes anything. Using an event template is part of
//! `create_event` ([`super::event_api`]).

// The task template function carries the repeat and reminder fields as form fields.
#![allow(clippy::too_many_arguments)]

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::{api::TagView, recurrence::RecurSpec};

/// The phase word of a subtask line of an event template in `save_event_template`
/// (TK015).
pub const SUBTASK_LINE: &str = "sub";

/// A task template as sent to the browser. Database ids are not included.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskTemplate {
    /// The template's handle (`public_id`, a UUID).
    pub id: String,
    /// The text with its `#tag` words; render as text only.
    pub text: String,
    /// The description; render as text only.
    pub description: Option<String>,
    /// The due date in days after the day of use.
    pub due_offset: Option<i32>,
    /// The start date in days after the day of use.
    pub start_offset: Option<i32>,
    /// The repeat rule.
    pub recurrence: Option<RecurSpec>,
    /// The reminder time `HH:MM`.
    pub remind_at: Option<String>,
    /// The subtask texts with their `#tag` words, in order (TK015); render as text
    /// only.
    pub subtasks: Vec<String>,
    /// A short summary built from the offsets and the rule only ("due in 3 days ·
    /// Every Monday"); no user text.
    pub summary: String,
}

/// One task line of an event template.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TemplateTask {
    /// The text with its `#tag` words; render as text only.
    pub text: String,
    /// The line's number of days for its phase (days before the start, 0 on the
    /// start day, days after the start, days after the end); `None`: no due date.
    pub days_before: Option<i32>,
    /// The phase of the created task in the event: `before`, `start_day`,
    /// `during` or `after` (EV001 phases).
    pub phase: String,
    /// A subtask of the nearest task line before it (TK015).
    pub subtask: bool,
}

/// An event template as sent to the browser.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EventTemplate {
    /// The template's handle (`public_id`, a UUID).
    pub id: String,
    /// The name; render as text only.
    pub name: String,
    /// Days from start to end, both included; `None` when it differs from time to time.
    pub length_days: Option<i32>,
    /// The tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
    /// Handles of the paused tasks that are still active recurring tasks (a task
    /// whose rule ended or was removed is left out).
    pub pauses: Vec<String>,
    /// The task lines in order.
    pub tasks: Vec<TemplateTask>,
}

/// Both kinds of templates, for the Templates page, the create form's menu and the
/// create-event dialog.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TemplateList {
    /// Task templates, by text ignoring case.
    pub tasks: Vec<TaskTemplate>,
    /// Event templates, by name ignoring case.
    pub events: Vec<EventTemplate>,
}

/// An active task offered by the "Choose tasks" dialog of the event template
/// dialog, with the text a task line gets from it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskChoice {
    /// The task's handle (`public_id`, a UUID), only to tell the choices apart.
    pub id: String,
    /// The title with ` #tag` for each of the task's tags; render as text only.
    pub text: String,
    /// The texts of its subtasks, checked ones too, in the same form (TK015).
    pub subtasks: Vec<String>,
}

/// Returns the active tasks (subtasks included), newest first, that can be copied
/// into the task lines of an event template. Read-only, so no `Origin` check;
/// without a session this is status 401 and nothing is read.
#[server]
pub async fn list_task_choices() -> Result<Vec<TaskChoice>, ServerFnError> {
    use crate::tasks::http;
    let caller = http::read_caller().await?;
    caller
        .read(|book, _| Ok(book.task_choices()))
        .await
        .map_err(http::reject)
}

/// Returns all templates. Read-only, so no `Origin` check; without a session this
/// is status 401 and nothing is read.
#[server]
pub async fn list_templates() -> Result<TemplateList, ServerFnError> {
    use crate::tasks::http;
    let caller = http::read_caller().await?;
    caller
        .read(|book, _| Ok(book.templates()))
        .await
        .map_err(http::reject)
}

/// Creates a task from the task template `template` (a handle), with its dates
/// counted from today in the owner's zone (the `tz` cookie). The task goes through
/// the same code as `create_task`, so every task and tag rule and limit applies.
/// `view` is only used for the redirect: `/?view=<view>&notice=from_template`, or
/// `&error=<code>` (`template_gone` for a malformed or unknown handle). Runs the
/// `Origin` guard first; without a valid session it writes nothing and redirects to
/// `/login`.
#[server]
pub async fn create_task_from_template(
    template: String,
    view: String,
) -> Result<(), ServerFnError> {
    use crate::tasks::{http, views::View};
    let view = View::parse(&view);
    let Some(caller) = http::begin(&view).await else {
        return Ok(());
    };
    let created = caller
        .change(move |book, now| book.create_task_from_template(&template, now))
        .await;
    match created {
        Ok(_) => leptos_axum::redirect(&format!("/?view={}&notice=from_template", view.to_value())),
        Err(e) => http::fail(&e, &view),
    }
    Ok(())
}

/// Saves a task template: a new one when `id` is empty, otherwise the template
/// with that handle, all fields replaced (unknown or malformed: `template_gone`).
/// `text` is the title as typed with `#tag` words, `description` the description,
/// `due_offset` and `start_offset` the days after the day of use (empty: none),
/// `recur` and the `recur_*` fields the repeat rule and `remind_at` the reminder
/// time, as in `create_task`, and `subtasks` the subtask texts, one per line (TK015).
/// Returns the saved template. Runs the `Origin` guard
/// first.
#[server]
pub async fn save_task_template(
    id: String,
    text: String,
    description: String,
    due_offset: String,
    start_offset: String,
    recur: Option<String>,
    recur_n: Option<String>,
    recur_unit: Option<String>,
    recur_weekday: Option<String>,
    recur_month: Option<String>,
    recur_day: Option<String>,
    remind_at: Option<String>,
    subtasks: Option<String>,
) -> Result<TaskTemplate, ServerFnError> {
    use crate::tasks::{http, recurrence::RecurText, templates::TaskTemplateForm};
    let caller = http::begin_api().await?;
    let recur = RecurText::from_request(
        recur,
        recur_n,
        recur_unit,
        recur_weekday,
        recur_month,
        recur_day,
        // A template has no last day: its dates are relative.
        None,
    );
    caller
        .change(move |book, now| {
            let form = TaskTemplateForm {
                text: &text,
                description: &description,
                due_offset: &due_offset,
                start_offset: &start_offset,
                recur: recur.as_fields(),
                remind: remind_at.as_deref().unwrap_or_default(),
                subtasks: subtasks.as_deref().unwrap_or_default(),
            };
            book.save_task_template(&id, &form, now.at)
        })
        .await
        .map_err(http::reject)
}

/// Saves an event template: a new one when `id` is empty, otherwise the template
/// with that handle, all fields replaced (`template_gone` when unknown).
/// `length_days` is the length in days (empty: it differs), `tags` 1 to 10 tag handles and `pauses` any
/// number of recurring task handles (separated by spaces). `tasks` holds the task
/// lines, separated by a line feed; each line is an optional phase word
/// (`before`, `start_day`, `during`, `after`; missing means `before`) and a tab,
/// then the line's days for that phase (empty: no due date), a tab, and the text
/// with `#tag` words (design/templates.md). The phase `sub` with empty days makes a
/// subtask of the task line before it (TK015). Returns the saved
/// template. Runs the `Origin` guard first.
#[server]
pub async fn save_event_template(
    id: String,
    name: String,
    length_days: String,
    tags: String,
    pauses: String,
    tasks: String,
) -> Result<EventTemplate, ServerFnError> {
    use crate::tasks::{http, templates::EventTemplateForm};
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| {
            let form = EventTemplateForm {
                name: &name,
                length: &length_days,
                tags: &tags,
                pauses: &pauses,
                tasks: &tasks,
            };
            book.save_event_template(&id, &form, now.at)
        })
        .await
        .map_err(http::reject)
}

/// Saves the current state of the task `task` (a handle) as a new task template:
/// the title with ` #tag` per tag, the description, the dates as offsets from today
/// in the owner's zone, the active repeat rule and the reminder. The task is not
/// changed. A malformed or unknown handle is `task_gone`; a text over 200
/// characters is `template_text_long`. Runs the `Origin` guard first.
#[server]
pub async fn save_task_as_template(task: String) -> Result<TaskTemplate, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.save_task_as_template(&task, now))
        .await
        .map_err(http::reject)
}

/// Saves the event `event` (a handle) as a new event template: its name, length,
/// tags, paused tasks and one task line per active task that is part of it. A
/// malformed or unknown handle is `view_gone`; a name used by an event template is
/// `template_name_taken`. Runs the `Origin` guard first.
#[server]
pub async fn save_event_as_template(event: String) -> Result<EventTemplate, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.save_event_as_template(&event, now.at))
        .await
        .map_err(http::reject)
}

/// Deletes the template `id` (a handle of either kind), for good. Unknown or
/// malformed is `template_gone` and deletes nothing. Runs the `Origin` guard
/// first.
#[server]
pub async fn delete_template(id: String) -> Result<(), ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, _| book.delete_template(&id))
        .await
        .map_err(http::reject)
}
