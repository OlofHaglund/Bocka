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

use super::{
    book::{Book, Moment},
    calls::{Ask, Change, Submit},
    error::TaskError,
};
use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::{actions::TaskAction, recurrence::RecurSpec};

/// A tag as sent to the browser: its handle and display name. Internal details are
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

/// A custom view with its conditions, for the edit dialog (VL005). The values are the
/// field values of `create_view`, with the tags as handle and name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ViewDetail {
    /// The view's handle.
    pub id: String,
    /// The view's name; render as text only.
    pub name: String,
    /// `all` or `any`.
    pub match_mode: String,
    /// The view's tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
    /// Start range, first day (`YYYY-MM-DD`, empty: none).
    pub start_from: String,
    /// Start range, last day.
    pub start_to: String,
    /// Due range, first day.
    pub due_from: String,
    /// Due range, last day.
    pub due_to: String,
    /// `due`, `start` or empty.
    pub window_basis: String,
    /// The number of days, or empty.
    pub window_days: String,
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

/// An event with its tags and paused tasks, for the edit dialog (EV003).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventDetail {
    /// The event's handle.
    pub id: String,
    /// The event's name; render as text only.
    pub name: String,
    /// First day, `YYYY-MM-DD`.
    pub start_date: String,
    /// Last day, `YYYY-MM-DD`.
    pub end_date: String,
    /// The event's tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
    /// Handles of the active recurring tasks it pauses.
    pub pauses: Vec<String>,
}

/// One entry of "Pinned Views" in the pane (VL004).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum PinnedItem {
    /// A custom view.
    View(ViewLink),
    /// An event.
    Event(EventLink),
    /// A main tag or sub tag.
    Tag(TagView),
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

/// A task named by its handle and title: the parent of a subtask (TK009), for the
/// "in: <parent>" note of a row and "Back to <parent>" in the detail view.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskRef {
    /// The task's handle.
    pub id: String,
    /// The task title; render as text only.
    pub title: String,
}

/// A subtask as listed in its parent's detail view, and the result of
/// `create_subtask` (TK009).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct SubtaskItem {
    /// The subtask's handle.
    pub id: String,
    /// The title (without tags); render as text only.
    pub title: String,
    /// True while the subtask is checked.
    pub completed: bool,
    /// The subtask's tags, sorted by name ignoring case.
    pub tags: Vec<TagView>,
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
    /// In an event view, the task's phase in that event (`before`, `start_day`,
    /// `during`, `after`; EV001 phases) for the active list; `None` in other views
    /// and in the completed-today area.
    pub phase: Option<String>,
    /// For a subtask shown as a row of its own because its parent is not in the
    /// list: the parent (the "in: <parent>" note, TK009); `None` otherwise.
    pub parent: Option<TaskRef>,
    /// For a parent: its subtasks shown indented under it, oldest first (the
    /// active ones in the active list, the ones completed today in the completed
    /// area); empty otherwise.
    pub subtasks: Vec<TaskView>,
    /// How many of the task's subtasks are completed (the "2/5" count).
    pub subtasks_done: u32,
    /// How many subtasks the task has; 0 for a task that is not a parent.
    pub subtasks_total: u32,
}

/// An event a task is part of, with the task's phase in it (EV001 phases), for the
/// detail view's "Phase in <event name>" selects.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct TaskEvent {
    /// The event's handle.
    pub id: String,
    /// The event's name; render as text only.
    pub name: String,
    /// The task's phase in the event: `before`, `start_day`, `during` or `after`.
    pub phase: String,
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
    /// The events the task is part of (through its tags or their sub tags), oldest
    /// first, with the task's phase in each (EV001 phases).
    pub events: Vec<TaskEvent>,
    /// For a subtask, its parent (TK009); `None` otherwise.
    pub parent: Option<TaskRef>,
    /// For a task that is not a subtask, its subtasks, oldest first (TK009).
    pub subtasks: Vec<SubtaskItem>,
    /// What happens when the task is checked, in order (TK012).
    pub actions: Vec<TaskAction>,
    /// What happens when the time of its timer is up, in order (TK013).
    pub timer_actions: Vec<TaskAction>,
    /// The length of its latest timer in minutes (TK013).
    pub timer_minutes: Option<i32>,
}

/// The due date the create form of an event view prefills for each phase (EV001
/// phases): `None` when that day is outside the dates the task model accepts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhaseDates {
    /// Before: the day before the start.
    pub before: Option<String>,
    /// On the start day: the start.
    pub start_day: Option<String>,
    /// During: the start.
    pub during: Option<String>,
    /// After: the day after the end.
    pub after: Option<String>,
}

impl PhaseDates {
    /// The prefilled due date for `phase`.
    pub fn of(&self, phase: super::phases::Phase) -> Option<String> {
        use super::phases::Phase;
        match phase {
            Phase::Before => self.before.clone(),
            Phase::StartDay => self.start_day.clone(),
            Phase::During => self.during.clone(),
            Phase::After => self.after.clone(),
        }
    }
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
    /// In an event view, the event's handle: sent with the create form so the new
    /// task gets the chosen phase (EV001 phases).
    pub event: Option<String>,
    /// In an event view, the due date to prefill for each phase.
    pub phase_dates: Option<PhaseDates>,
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
    /// The pinned views, events and tags, first pinned first (pane, VL004). They are
    /// also in `views`, `events` and `tags` (a sub tag is not); the pane shows each
    /// only once.
    pub pinned: Vec<PinnedItem>,
    /// The custom views, oldest first (pane).
    pub views: Vec<ViewLink>,
    /// The events, oldest first (pane, listed after the custom views).
    pub events: Vec<EventLink>,
    /// The event that is shown, when the view is an event (header line).
    pub event: Option<EventLink>,
    /// The main tags (TA003: no sub tags), sorted by name ignoring case (pane).
    pub tags: Vec<TagView>,
    /// The create form's prefill for tag and custom views.
    pub prefill: Prefill,
    /// In a tag view, the viewed tag's sub tags at every level, sorted by name
    /// ignoring case (the "Sub tags" line, TA003); empty in other views.
    pub sub_tags: Vec<TagView>,
    /// In the view of a sub tag, its parent (the "in #parent" link, TA003);
    /// `None` otherwise.
    pub parent_tag: Option<TagView>,
}

/// Creates a task for the signed-in user. `due_date` and `start_date` are the
/// text of the date fields (empty: none). `tags` holds tag handles separated by
/// spaces (the tags the view prefilled); `#word` tokens in `title` become tags too.
/// `recur`, `recur_n`, `recur_unit`, `recur_weekday`, `recur_month` and `recur_day`
/// are the repeat rule (`design/recurrence.md`; missing or empty `recur` means
/// no rule); `recur_until` is its last day (missing or empty: forever). `remind_at` is the reminder time `HH:MM` (`design/reminders.md`;
/// missing or empty means none). `event` and `phase` (EV001 phases; optional) are
/// an event handle and a phase word: when the new task is part of that event (it
/// has one of the event's tags or their sub tags), its phase row is written in the
/// same transaction; otherwise, or with an unknown event or phase, they are ignored.
/// `view` is only used for the redirect. The owner comes from the session. Runs the
/// `Origin` guard first; without a valid session it writes nothing and redirects
/// to `/login`.
#[server(protocol = crate::tasks::calls::Submits)]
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
    recur_until: Option<String>,
    remind_at: Option<String>,
    event: Option<String>,
    phase: Option<String>,
) -> Result<bool, ServerFnError> {
    crate::tasks::http::submit(CreateTask {
        title,
        due_date,
        start_date,
        tags,
        view,
        recur,
        recur_n,
        recur_unit,
        recur_weekday,
        recur_month,
        recur_day,
        recur_until,
        remind_at,
        event,
        phase,
    })
    .await
}

impl Change<()> for CreateTask {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        use crate::tasks::{
            book::create::{InEvent, NewTask},
            recurrence::RecurText,
        };
        let Self {
            title,
            due_date,
            start_date,
            tags,
            recur,
            recur_n,
            recur_unit,
            recur_weekday,
            recur_month,
            recur_day,
            recur_until,
            remind_at,
            event,
            phase,
            ..
        } = self;
        let recur = RecurText::from_request(
            recur,
            recur_n,
            recur_unit,
            recur_weekday,
            recur_month,
            recur_day,
            recur_until,
        );
        let new = NewTask {
            title: &title,
            due: &due_date,
            start: &start_date,
            tags: tags.as_deref().unwrap_or_default(),
            recur: recur.as_fields(),
            remind: remind_at.as_deref().unwrap_or_default(),
        };
        let in_event = InEvent {
            event: event.as_deref().unwrap_or_default(),
            phase: phase.as_deref().unwrap_or_default(),
        };
        book.create_task_in_event(&new, &in_event, now.at).map(drop)
    }
}

impl Submit for CreateTask {
    fn view(&self) -> &str {
        &self.view
    }
}

/// Checks (`completed = true`) or unchecks the task named by the handle `task`
/// for the signed-in user. A target state, not a toggle, so a repeat changes
/// nothing. `due_date` is the due date the row showed: checking a recurring task
/// moves it on only if that is still its due date (compare-and-set,
/// `design/recurrence.md`), otherwise nothing changes and the call succeeds. The
/// time zone for "today" comes from the `tz` cookie. `view` is only used for the
/// redirect. Checking a parent with open subtasks (TK009) needs
/// `complete_subtasks` true (sent only after the owner confirmed "Are all subtasks
/// done?"): it then completes the open subtasks too; without it nothing is written
/// and the error is `subtask_open`. Runs the `Origin` guard first;
/// without a valid session it writes nothing and redirects to `/login`.
#[server(protocol = crate::tasks::calls::Submits)]
pub async fn set_task_completed(
    task: String,
    completed: bool,
    view: String,
    due_date: Option<String>,
    complete_subtasks: Option<bool>,
) -> Result<bool, ServerFnError> {
    crate::tasks::http::submit(SetTaskCompleted {
        task,
        completed,
        view,
        due_date,
        complete_subtasks,
    })
    .await
}

impl Change<()> for SetTaskCompleted {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<(), TaskError> {
        let Self {
            task,
            completed,
            due_date,
            complete_subtasks,
            ..
        } = self;
        let shown = due_date.unwrap_or_default();
        let complete_subtasks = complete_subtasks.unwrap_or(false);
        if completed {
            book.check_task(&task, &shown, complete_subtasks, now)
        } else {
            book.uncheck_task(&task, now)
        }
    }
}

impl Submit for SetTaskCompleted {
    fn view(&self) -> &str {
        &self.view
    }
}

/// Returns the signed-in user's tasks for `view` (unknown values mean Today),
/// the tasks completed today, today's date and the pane data. Read-only, so no
/// `Origin` check. Being logged in comes from the request's `Option<Authenticated>`
/// extension and the time zone from the `tz` cookie; without a session this is an
/// error with status 401 and no rows are read.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_tasks(view: String) -> Result<TaskList, ServerFnError> {
    crate::tasks::http::ask_from_page(ListTasks { view }).await
}

impl Ask<TaskList> for ListTasks {
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<TaskList, TaskError> {
        use crate::tasks::views::View;
        let Self { view } = self;
        Ok(book.list(&View::parse(&view), now))
    }
}

/// Returns the detail of the task named by the handle `task` (title, description,
/// dates, tags, completion, and its parent or its subtasks, TK009). Read-only. A malformed or unknown handle is
/// the error `task_gone` (status 404), the same in both cases; no session is
/// status 401.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn get_task_detail(task: String) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::ask(GetTaskDetail { task }).await
}

impl Ask<TaskDetail> for GetTaskDetail {
    fn ask(self, book: &Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task } = self;
        book.get_detail(&task)
    }
}

/// Saves a new title for the task `task` and returns the task as saved. `#word`
/// tokens in the title become tags added to the task and leave the title; a title
/// of only tags is `title_empty`. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn update_task_title(task: String, title: String) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(UpdateTaskTitle { task, title }).await
}

impl Change<TaskDetail> for UpdateTaskTitle {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task, title } = self;
        book.update_title(&task, &title, now.at)
    }
}

/// Saves the description of the task `task` (empty clears it) and returns the task
/// as saved, with the description normalised. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn update_task_description(
    task: String,
    description: String,
) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(UpdateTaskDescription { task, description }).await
}

impl Change<TaskDetail> for UpdateTaskDescription {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task, description } = self;
        book.update_description(&task, &description)
    }
}

/// Saves the due date and the start date of the task `task` together (empty text
/// clears a date) and the repeat rule (`recur` and the `recur_*` fields as in
/// [`create_task`]; missing or empty `recur` removes the rule) and the reminder
/// time `remind_at` (`HH:MM`; missing or empty removes it) and returns the task
/// as saved. A rule on a subtask is `subtask_recur` (TK009). Runs the `Origin`
/// guard first.
#[server(protocol = crate::tasks::calls::Changes)]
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
    recur_until: Option<String>,
    remind_at: Option<String>,
) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(UpdateTaskDates {
        task,
        due_date,
        start_date,
        recur,
        recur_n,
        recur_unit,
        recur_weekday,
        recur_month,
        recur_day,
        recur_until,
        remind_at,
    })
    .await
}

impl Change<TaskDetail> for UpdateTaskDates {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        use crate::tasks::recurrence::RecurText;
        let Self {
            task,
            due_date,
            start_date,
            recur,
            recur_n,
            recur_unit,
            recur_weekday,
            recur_month,
            recur_day,
            recur_until,
            remind_at,
        } = self;
        let recur = RecurText::from_request(
            recur,
            recur_n,
            recur_unit,
            recur_weekday,
            recur_month,
            recur_day,
            recur_until,
        );
        let remind = remind_at.as_deref().unwrap_or_default();
        book.update_dates(&task, &due_date, &start_date, &recur.as_fields(), remind)
    }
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
