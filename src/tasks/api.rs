//! Server functions called by the home page, and the data they return.
//!
//! The form actions (`create_task`, `set_task_completed`) take a plain
//! `application/x-www-form-urlencoded` POST. Their result is a redirect back to
//! the view: `/?view=<view>` on success, `/?view=<view>&error=<code>` on failure
//! (see [`super::messages`]). The functions the dialogs call (`get_task_detail`,
//! `update_task_*`; tags in [`super::tag_api`], views in [`super::view_api`]) do
//! not redirect: they return the saved values, or an error that carries only an
//! error code and set a matching HTTP status. `list_tasks` and `get_task_detail`
//! are read-only.

// The create and dates functions carry the repeat and reminder fields as form fields.
#![allow(clippy::too_many_arguments)]

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::recurrence::RecurSpec;

/// A tag as sent to the browser: its handle and display name. Database ids are
/// deliberately not included.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TagView {
    /// The tag's handle (`public_id`, a UUID): names the tag in links and requests.
    pub id: String,
    /// The display name, without `#`; render as text only.
    pub name: String,
}

/// A custom view as sent to the browser, for the pane and as the result of
/// `create_view`.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ViewLink {
    /// The view's handle (`public_id`, a UUID): names the view in `/?view=custom:<id>`.
    pub id: String,
    /// The view's name; render as text only.
    pub name: String,
}

/// An event as sent to the browser, for the pane, the event view's header and as
/// the result of `create_event` (EV001).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EventLink {
    /// The event's handle (`public_id`, a UUID): names the view in `/?view=event:<id>`.
    pub id: String,
    /// The event's name; render as text only.
    pub name: String,
    /// First day, `YYYY-MM-DD`.
    pub start_date: String,
    /// Last day, `YYYY-MM-DD`.
    pub end_date: String,
    /// How many recurring tasks the event pauses.
    pub paused: i64,
}

/// An active recurring task as sent to the browser for the event dialog's
/// checklist (EV001).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RecurringTask {
    /// The task's handle.
    pub id: String,
    /// The task title; render as text only.
    pub title: String,
    /// The rule's short description, built from the stored rule.
    pub rule: String,
}

/// A task as sent to the browser. Database ids are deliberately not included.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskView {
    /// The task's handle (`public_id`, a UUID): only a name for the checkbox form.
    pub id: String,
    /// The task title (without tags); render as text only.
    pub title: String,
    /// Due date as `YYYY-MM-DD`, if set.
    pub due_date: Option<String>,
    /// Start date as `YYYY-MM-DD`, if set.
    pub start_date: Option<String>,
    /// Reminder time `HH:MM` in the owner's zone, if set (active list only).
    pub remind_at: Option<String>,
    /// The task's tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
    /// The task's active recurrence rule, if it has one.
    pub recurrence: Option<RecurSpec>,
}

/// Everything the detail view shows about one task (the description is only
/// here, never in the list).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskDetail {
    /// The task's handle.
    pub id: String,
    /// The task title (without tags); render as text only.
    pub title: String,
    /// The description, plain text; `None` when empty.
    pub description: Option<String>,
    /// Due date as `YYYY-MM-DD`, if set.
    pub due_date: Option<String>,
    /// Start date as `YYYY-MM-DD`, if set.
    pub start_date: Option<String>,
    /// Reminder time `HH:MM` in the owner's zone, if set.
    pub remind_at: Option<String>,
    /// The task's tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
    /// True while the task is checked.
    pub completed: bool,
    /// The task's active recurrence rule, if it has one.
    pub recurrence: Option<RecurSpec>,
}

/// What the create form is prefilled with in a tag, custom or event view (the default
/// views are prefilled by the page from today's date).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Prefill {
    /// Tags to attach (the tag of a tag view, the tags of a custom `all` view or
    /// of an event).
    pub tags: Vec<TagView>,
    /// Due date: a custom view's due range when it is one exact day, the day
    /// before an event starts.
    pub due_date: Option<String>,
    /// Start date, only when the custom view's start range is one exact day.
    pub start_date: Option<String>,
}

/// What the home page needs to draw one view and the left pane.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskList {
    /// Today's date in the browser's time zone, `YYYY-MM-DD` (prefill for the form).
    pub today: String,
    /// The canonical view that is shown (`today`, `tag:<uuid>`, ...). A tag or
    /// custom view handle that is unknown shows as `today`.
    pub view: String,
    /// Active tasks of the view, newest first.
    pub active: Vec<TaskView>,
    /// Tasks completed today that match the view.
    pub completed: Vec<TaskView>,
    /// The custom views, oldest first (pane).
    pub views: Vec<ViewLink>,
    /// The events, oldest first (pane, listed after the custom views).
    pub events: Vec<EventLink>,
    /// The event that is shown, when the view is an event (header line).
    pub event: Option<EventLink>,
    /// All tags, sorted by name ignoring case (pane).
    pub tags: Vec<TagView>,
    /// The create form's prefill for tag and custom views.
    pub prefill: Prefill,
}

/// Creates a task for the signed-in user. `due_date` and `start_date` are the
/// text of the date fields (empty: none). `tags` holds tag handles separated by
/// spaces (the tags the view prefilled); `#word` tokens in `title` become tags too.
/// `recur`, `recur_n`, `recur_unit`, `recur_weekday`, `recur_month` and `recur_day`
/// are the repeat rule (`design/recurrence.md`; missing or empty `recur` means
/// no rule). `remind_at` is the reminder time `HH:MM` (`design/reminders.md`;
/// missing or empty means none). `view` is only used for the redirect. The owner comes from the session. Runs the
/// `Origin` guard first; without a valid session it writes nothing and redirects
/// to `/login`.
#[server]
pub async fn create_task(
    title: String,
    due_date: String,
    start_date: String,
    tags: Option<String>,
    view: String,
    recur: Option<String>,
    recur_n: Option<String>,
    recur_unit: Option<String>,
    recur_weekday: Option<String>,
    recur_month: Option<String>,
    recur_day: Option<String>,
    remind_at: Option<String>,
) -> Result<(), ServerFnError> {
    use crate::tasks::{http, recurrence::RecurText, service, views::View};
    let view = View::parse(&view);
    let Some(caller) = http::begin(&view).await else {
        return Ok(());
    };
    let recur = RecurText::from_request(
        recur,
        recur_n,
        recur_unit,
        recur_weekday,
        recur_month,
        recur_day,
    );
    let new = service::NewTask {
        title: &title,
        due: &due_date,
        start: &start_date,
        tags: tags.as_deref().unwrap_or_default(),
        recur: recur.as_fields(),
        remind: remind_at.as_deref().unwrap_or_default(),
    };
    match service::create(&caller.state.pool, &new, None).await {
        Ok(_) => http::done(&view),
        Err(e) => http::fail(&e, &view),
    }
    Ok(())
}

/// Checks (`completed = true`) or unchecks the task named by the handle `task`
/// for the signed-in user. A target state, not a toggle, so a repeat changes
/// nothing. `due_date` is the due date the row showed: checking a recurring task
/// moves it on only if that is still its due date (compare-and-set,
/// `design/recurrence.md`), otherwise nothing changes and the call succeeds. The
/// time zone for "today" comes from the `tz` cookie. `view` is only used for the
/// redirect. Runs the `Origin` guard first;
/// without a valid session it writes nothing and redirects to `/login`.
#[server]
pub async fn set_task_completed(
    task: String,
    completed: bool,
    view: String,
    due_date: Option<String>,
) -> Result<(), ServerFnError> {
    use crate::tasks::{http, service, views::View};
    let view = View::parse(&view);
    let Some(caller) = http::begin(&view).await else {
        return Ok(());
    };
    let zone = http::request_zone(&caller.state.pool).await;
    let shown = due_date.unwrap_or_default();
    match service::set_completed(&caller.state.pool, &task, completed, &shown, &zone, None).await {
        Ok(()) => http::done(&view),
        Err(e) => http::fail(&e, &view),
    }
    Ok(())
}

/// Returns the signed-in user's tasks for `view` (unknown values mean Today),
/// the tasks completed today, today's date and the pane data. Read-only, so no
/// `Origin` check. Being logged in comes from the request's `Option<Authenticated>`
/// extension and the time zone from the `tz` cookie; without a session this is an
/// error with status 401 and no rows are read.
#[server]
pub async fn list_tasks(view: String) -> Result<TaskList, ServerFnError> {
    use crate::tasks::{http, list, views::View};
    let caller = http::read_caller().await?;
    let zone = http::request_zone(&caller.state.pool).await;
    http::remember_zone(&caller.state.pool).await;
    list::list(&caller.state.pool, View::parse(&view), &zone, None)
        .await
        .map_err(|e| {
            leptos::logging::warn!("task list failed: {e}");
            ServerFnError::new("server")
        })
}

/// Returns the detail of the task named by the handle `task` (title, description,
/// dates, tags, completion). Read-only. A malformed or unknown handle is
/// the error `task_gone` (status 404), the same in both cases; no session is
/// status 401.
#[server]
pub async fn get_task_detail(task: String) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{edit, http};
    let caller = http::read_caller().await?;
    edit::get_detail(&caller.state.pool, &task)
        .await
        .map_err(http::reject)
}

/// Saves a new title for the task `task` and returns the task as saved. `#word`
/// tokens in the title become tags added to the task and leave the title; a title
/// of only tags is `title_empty`. Runs the `Origin` guard first.
#[server]
pub async fn update_task_title(task: String, title: String) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{edit, http};
    let caller = http::begin_api().await?;
    edit::update_title(&caller.state.pool, &task, &title, None)
        .await
        .map_err(http::reject)
}

/// Saves the description of the task `task` (empty clears it) and returns the task
/// as saved, with the description normalised. Runs the `Origin` guard first.
#[server]
pub async fn update_task_description(
    task: String,
    description: String,
) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{edit, http};
    let caller = http::begin_api().await?;
    edit::update_description(&caller.state.pool, &task, &description)
        .await
        .map_err(http::reject)
}

/// Saves the due date and the start date of the task `task` together (empty text
/// clears a date) and the repeat rule (`recur` and the `recur_*` fields as in
/// [`create_task`]; missing or empty `recur` removes the rule) and the reminder
/// time `remind_at` (`HH:MM`; missing or empty removes it) and returns the task
/// as saved. Runs the `Origin` guard first.
#[server]
pub async fn update_task_dates(
    task: String,
    due_date: String,
    start_date: String,
    recur: Option<String>,
    recur_n: Option<String>,
    recur_unit: Option<String>,
    recur_weekday: Option<String>,
    recur_month: Option<String>,
    recur_day: Option<String>,
    remind_at: Option<String>,
) -> Result<TaskDetail, ServerFnError> {
    use crate::tasks::{edit, http, recurrence::RecurText};
    let caller = http::begin_api().await?;
    let recur = RecurText::from_request(
        recur,
        recur_n,
        recur_unit,
        recur_weekday,
        recur_month,
        recur_day,
    );
    edit::update_dates(
        &caller.state.pool,
        &task,
        &due_date,
        &start_date,
        &recur.as_fields(),
        remind_at.as_deref().unwrap_or_default(),
    )
    .await
    .map_err(http::reject)
}

/// The error code carried by a failed dialog call (`task_gone`, `title_empty`,
/// `server`, ...): the last word of the error text if it is a code that has its
/// own text in [`super::messages`]. Anything else (a network failure, a framework
/// error, foreign text) is `server`, so no unknown text reaches the page.
pub fn error_code(err: &ServerFnError) -> String {
    let text = err.to_string();
    let code = text.rsplit([' ', ':', '|']).next().unwrap_or_default();
    let known = code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        && super::messages::task_error_message(code)
            != super::messages::task_error_message("server");
    if known { code } else { "server" }.to_owned()
}
