//! Server functions for events (EV001): creating one from the dialog (optionally
//! from an event template, EV002), listing the recurring tasks for its checklist,
//! and setting a task's phase in an event from the detail view (EV001 phases). `create_event` does not redirect: it
//! returns the new event, or an error that carries only an error code (see
//! [`super::api`]); the dialog then goes to `/?view=event:<id>`.

use super::{
    book::{Book, Moment},
    calls::{Ask, Change},
    error::TaskError,
};
use leptos::prelude::*;

use super::api::{EventDetail, EventLink, RecurringTask, TaskDetail};

/// Creates an event for the signed-in user. All parameters are text so that
/// parsing and every error code stay under the server's control: `start_date` and
/// `end_date` are the date field texts (both required); `tags` is 1 to 10 tag
/// handles and `pauses` any number of recurring task handles, each separated by
/// spaces. `template` is the handle of an event template (EV002; missing or empty:
/// none): one task per task line is created with the event's tags, all or nothing;
/// an unknown or malformed handle is `template_gone`. Runs the `Origin` guard
/// first. Returns the new event.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn create_event(
    name: String,
    start_date: String,
    end_date: String,
    tags: String,
    pauses: String,
    template: Option<String>,
) -> Result<EventLink, ServerFnError> {
    crate::tasks::http::change(CreateEvent {
        name,
        start_date,
        end_date,
        tags,
        pauses,
        template,
    })
    .await
}

impl Change<EventLink> for CreateEvent {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<EventLink, TaskError> {
        use crate::tasks::events::EventForm;
        let Self {
            name,
            start_date,
            end_date,
            tags,
            pauses,
            template,
        } = self;
        let form = EventForm {
            name: &name,
            start: &start_date,
            end: &end_date,
            tags: &tags,
            pauses: &pauses,
        };
        book.create_event(&form, template.as_deref().unwrap_or_default(), now)
    }
}

/// The event `event` (a handle) with its tags and paused tasks, for the edit dialog.
/// Anything that is not an event is `view_gone`. Read-only; needs a session.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn get_event(event: String) -> Result<EventDetail, ServerFnError> {
    crate::tasks::http::ask(GetEvent { event }).await
}

impl Ask<EventDetail> for GetEvent {
    fn ask(self, book: &Book, _: Moment<'_>) -> Result<EventDetail, TaskError> {
        let Self { event } = self;
        book.get_event(&event)
    }
}

/// Replaces the name, period, tags and paused tasks of the event `event` (a handle).
/// The other parameters, rules and error codes are those of [`create_event`], without
/// its limits on the number of events. Paused tasks move out of the new period, and
/// tasks the event moved before go back when it no longer pauses them. Anything that is
/// not an event is `view_gone`; on any error nothing is written. Runs the `Origin`
/// guard first. Returns the event as saved.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn update_event(
    event: String,
    name: String,
    start_date: String,
    end_date: String,
    tags: String,
    pauses: String,
) -> Result<EventLink, ServerFnError> {
    crate::tasks::http::change(UpdateEvent {
        event,
        name,
        start_date,
        end_date,
        tags,
        pauses,
    })
    .await
}

impl Change<EventLink> for UpdateEvent {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<EventLink, TaskError> {
        use crate::tasks::events::EventForm;
        let Self {
            event,
            name,
            start_date,
            end_date,
            tags,
            pauses,
        } = self;
        let form = EventForm {
            name: &name,
            start: &start_date,
            end: &end_date,
            tags: &tags,
            pauses: &pauses,
        };
        book.update_event(&event, &form, now)
    }
}

/// The old events that are hidden from the pane (EV004), oldest first, for the settings
/// page (EV005). Read-only; needs a session.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_old_events() -> Result<Vec<EventLink>, ServerFnError> {
    crate::tasks::http::ask(ListOldEvents {}).await
}

impl Ask<Vec<EventLink>> for ListOldEvents {
    fn ask(self, book: &Book, now: Moment<'_>) -> Result<Vec<EventLink>, TaskError> {
        Ok(book.old_event_links(now.today()))
    }
}

/// Deletes those of the events `events` (handles separated by spaces, the ones the
/// owner confirmed) that are still hidden from the pane, and returns how many that
/// were (EV005). The others are skipped. A malformed handle or more than 100 is
/// `view_gone` with nothing written. Runs the `Origin` guard first.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn delete_old_events(events: String) -> Result<u32, ServerFnError> {
    crate::tasks::http::change(DeleteOldEvents { events }).await
}

impl Change<u32> for DeleteOldEvents {
    fn change(self, book: &mut Book, now: Moment<'_>) -> Result<u32, TaskError> {
        let Self { events } = self;
        book.delete_old_events(&events, now)
    }
}

/// Returns the active recurring tasks (title and rule description), newest first,
/// for the event dialog's checklist. Read-only, so no `Origin` check; without a
/// session this is status 401 and nothing is read.
#[server(protocol = crate::tasks::calls::Asks)]
pub async fn list_recurring_tasks() -> Result<Vec<RecurringTask>, ServerFnError> {
    crate::tasks::http::ask(ListRecurringTasks {}).await
}

impl Ask<Vec<RecurringTask>> for ListRecurringTasks {
    fn ask(self, book: &Book, _: Moment<'_>) -> Result<Vec<RecurringTask>, TaskError> {
        Ok(book.recurring_tasks())
    }
}

/// Sets the phase of the task `task` in the event `event` (both handles; EV001
/// phases) and returns the task as saved. `phase` is `before`, `start_day`,
/// `during` or `after` (exact words; anything else is `event_phase`); `before`
/// removes the stored phase. A malformed or unknown task handle is `task_gone`, an
/// event handle `event_gone` (both status 404); a task that has none of the
/// event's tags or their sub tags is `event_not_member`. Nothing is written on any
/// error. Runs the `Origin` guard first and needs a session.
#[server(protocol = crate::tasks::calls::Changes)]
pub async fn set_task_event_phase(
    task: String,
    event: String,
    phase: String,
) -> Result<TaskDetail, ServerFnError> {
    crate::tasks::http::change(SetTaskEventPhase { task, event, phase }).await
}

impl Change<TaskDetail> for SetTaskEventPhase {
    fn change(self, book: &mut Book, _: Moment<'_>) -> Result<TaskDetail, TaskError> {
        let Self { task, event, phase } = self;
        book.set_phase(&task, &event, &phase)
    }
}
