//! What the app does with the data, for the tests: every function of the pages as the server
//! runs it, in one transaction that saves all or nothing ([`book::change`]), but at a time and
//! in a time zone that the test chooses. `now` is in seconds, `None` is the real time.

use crate::{
    auth::tests::data::{keep, keep_recur},
    clock::{self, SECOND},
    storage::file::Storage,
    tasks::{
        api::{
            EventDetail, EventLink, RecurringTask, SubtaskItem, TagView, TaskDetail, TaskList,
            TaskRef, ViewDetail, ViewLink,
        },
        book::{
            self, Book, Moment,
            create::{InEvent, NewTask},
            zone::Zone,
        },
        completed_api::CompletedList,
        custom_views::ViewForm,
        error::TaskError,
        events::EventForm,
        recurrence::RecurFields,
        tag_api::TagUsage,
        template_api::{EventTemplate, TaskChoice, TaskTemplate, TemplateList},
        templates::{EventTemplateForm, TaskTemplateForm},
        timers::TimerStatus,
        views::View,
    },
};

/// No zone in the request: the one that is stored, or else UTC.
const STORED: &str = "";

/// The answer of a function.
type Answer<T> = Result<T, TaskError>;

/// Changes the data at `now` in `zone`; saves nothing if `work` fails.
async fn change<T: Send + 'static>(
    storage: &Storage,
    zone: &str,
    now: Option<i64>,
    work: impl FnOnce(&mut Book, Moment<'_>) -> Answer<T> + Send + 'static,
) -> Answer<T> {
    let zone = Zone::named(zone);
    let work = move |book: &mut Book| {
        let zone = book.zone_or_stored(zone);
        work(book, moment(&zone, now))
    };
    book::change(storage, work).await
}

/// Reads the data at `now` in `zone`.
async fn read<T: Send + 'static>(
    storage: &Storage,
    zone: &str,
    now: Option<i64>,
    work: impl FnOnce(&Book, Moment<'_>) -> Answer<T> + Send + 'static,
) -> Answer<T> {
    let zone = Zone::named(zone);
    let work = move |book: &Book| {
        let zone = book.zone_or_stored(zone);
        work(book, moment(&zone, now))
    };
    book::read(storage, work).await
}

/// `now` in `zone`.
fn moment(zone: &Zone, now: Option<i64>) -> Moment<'_> {
    Moment {
        at: now.map_or_else(clock::now, |now| now * SECOND),
        calendar: zone,
    }
}

// ---- tasks -----------------------------------------------------------------------------

/// How to set a task's completion: the target state and what the page showed.
#[derive(Debug, Clone, Copy)]
pub(super) struct Check<'a> {
    /// The target state: checked or unchecked.
    pub(super) completed: bool,
    /// The owner confirmed "Are all subtasks done?" (TK009).
    pub(super) complete_subtasks: bool,
    /// The due date the row showed (`YYYY-MM-DD`, empty for none).
    pub(super) shown_due: &'a str,
    /// The time zone of "today".
    pub(super) zone: &'a str,
}

/// A form that lives as long as the test program: a transaction runs on another thread.
fn keep_new(new: &NewTask<'_>) -> NewTask<'static> {
    NewTask {
        title: keep(new.title),
        due: keep(new.due),
        start: keep(new.start),
        tags: keep(new.tags),
        recur: keep_recur(&new.recur),
        remind: keep(new.remind),
    }
}

/// Creates a task; returns its handle.
pub(super) async fn create(
    storage: &Storage,
    new: &NewTask<'_>,
    now: Option<i64>,
) -> Answer<String> {
    create_in_event(storage, new, &InEvent::default(), now).await
}

/// Creates a task in a phase of an event; returns its handle.
pub(super) async fn create_in_event(
    storage: &Storage,
    new: &NewTask<'_>,
    in_event: &InEvent<'_>,
    now: Option<i64>,
) -> Answer<String> {
    let new = keep_new(new);
    let (event, phase) = (keep(in_event.event), keep(in_event.phase));
    let work = move |book: &mut Book, now: Moment<'_>| {
        book.create_task_in_event(&new, &InEvent { event, phase }, now.at)
    };
    change(storage, STORED, now, work).await
}

/// Checks or unchecks a task without confirming that its subtasks are done.
pub(super) async fn set_completed(
    storage: &Storage,
    task: &str,
    completed: bool,
    shown_due: &str,
    zone: &str,
    now: Option<i64>,
) -> Answer<()> {
    let check = Check {
        completed,
        complete_subtasks: false,
        shown_due,
        zone,
    };
    set_completed_with(storage, task, &check, now).await
}

/// Checks or unchecks a task.
pub(super) async fn set_completed_with(
    storage: &Storage,
    task: &str,
    check: &Check<'_>,
    now: Option<i64>,
) -> Answer<()> {
    let (task, shown) = (task.to_owned(), check.shown_due.to_owned());
    let (completed, all) = (check.completed, check.complete_subtasks);
    let work = move |book: &mut Book, now: Moment<'_>| match completed {
        true => book.check_task(&task, &shown, all, now),
        false => book.uncheck_task(&task, now),
    };
    change(storage, check.zone, now, work).await
}

/// The list of a view, with the pane.
pub(super) async fn list(
    storage: &Storage,
    view: View,
    zone: &str,
    now: Option<i64>,
) -> Answer<TaskList> {
    read(storage, zone, now, move |book, now| {
        Ok(book.list(&view, now))
    })
    .await
}

/// The detail view of a task.
pub(super) async fn get_detail(storage: &Storage, task: &str) -> Answer<TaskDetail> {
    let task = task.to_owned();
    read(storage, STORED, None, move |book, _| book.get_detail(&task)).await
}

/// Saves a title.
pub(super) async fn update_title(
    storage: &Storage,
    task: &str,
    title: &str,
    now: Option<i64>,
) -> Answer<TaskDetail> {
    let (task, title) = (task.to_owned(), title.to_owned());
    let work = move |book: &mut Book, now: Moment<'_>| book.update_title(&task, &title, now.at);
    change(storage, STORED, now, work).await
}

/// Saves a description.
pub(super) async fn update_description(
    storage: &Storage,
    task: &str,
    description: &str,
) -> Answer<TaskDetail> {
    let (task, text) = (task.to_owned(), description.to_owned());
    let work = move |book: &mut Book, _: Moment<'_>| book.update_description(&task, &text);
    change(storage, STORED, None, work).await
}

/// Saves the dates, the rule and the reminder.
pub(super) async fn update_dates(
    storage: &Storage,
    task: &str,
    due: &str,
    start: &str,
    recur: &RecurFields<'_>,
    remind: &str,
) -> Answer<TaskDetail> {
    let [task, due, start, remind] = [task, due, start, remind].map(String::from);
    let recur = keep_recur(recur);
    let work = move |book: &mut Book, _: Moment<'_>| {
        book.update_dates(&task, &due, &start, &recur, &remind)
    };
    change(storage, STORED, None, work).await
}

/// Moves a task to tomorrow or another day; returns the new due date.
pub(super) async fn delay_task(
    storage: &Storage,
    task: &str,
    to: &str,
    zone: &str,
    now: Option<i64>,
) -> Answer<String> {
    let (task, to) = (task.to_owned(), to.to_owned());
    change(storage, zone, now, move |book, now| {
        book.delay_task(&task, &to, now)
    })
    .await
}

/// Deletes a task at the real time; returns the undo token.
pub(super) async fn delete_task(storage: &Storage, task: &str) -> Answer<String> {
    let task = task.to_owned();
    change(storage, STORED, None, move |book, now| {
        book.delete_task(&task, now.at)
    })
    .await
}

/// Brings a deleted task back.
pub(super) async fn undo_delete_task(
    storage: &Storage,
    token: &str,
    now: Option<i64>,
) -> Answer<()> {
    let token = token.to_owned();
    change(storage, STORED, now, move |book, now| {
        book.undo_delete_task(&token, now)
    })
    .await
}

/// Forgets the deleted tasks that can't be brought back; returns how many.
pub(super) async fn purge_deleted(storage: &Storage, now: Option<i64>) -> Answer<usize> {
    change(storage, STORED, now, |book, now| {
        Ok(book.purge_deleted(now.at))
    })
    .await
}

/// The completed tasks for the settings.
pub(super) async fn completed_list(
    storage: &Storage,
    zone: &str,
    now: Option<i64>,
) -> Answer<CompletedList> {
    read(storage, zone, now, |book, now| Ok(book.completed_list(now))).await
}

/// Chooses how long completed tasks are kept.
pub(super) async fn set_keep(storage: &Storage, keep: &str, now: Option<i64>) -> Answer<()> {
    let keep = keep.to_owned();
    change(storage, STORED, now, move |book, now| {
        book.set_keep_completed(&keep, now.at)
    })
    .await
}

/// Removes the tasks completed more than a month ago; returns how many.
pub(super) async fn remove_old_completed(storage: &Storage, now: Option<i64>) -> Answer<usize> {
    change(storage, STORED, now, |book, now| {
        Ok(book.remove_old_completed(now.at))
    })
    .await
}

// ---- subtasks, actions and timers ----------------------------------------------------

/// Adds a subtask.
pub(super) async fn create_subtask(
    storage: &Storage,
    parent: &str,
    title: &str,
    now: Option<i64>,
) -> Answer<SubtaskItem> {
    let (parent, title) = (parent.to_owned(), title.to_owned());
    change(storage, STORED, now, move |book, now| {
        book.create_subtask(&parent, &title, now.at)
    })
    .await
}

/// Makes a task a subtask of `parent`, or independent (empty); returns the parent before.
pub(super) async fn set_parent(
    storage: &Storage,
    task: &str,
    parent: &str,
) -> Answer<Option<String>> {
    let (task, parent) = (task.to_owned(), parent.to_owned());
    let work = move |book: &mut Book, _: Moment<'_>| book.set_parent(&task, &parent);
    change(storage, STORED, None, work).await
}

/// Moves a task right next to `other`, to the side of the newer tasks or of the older ones.
pub(super) async fn move_task(
    storage: &Storage,
    task: &str,
    other: &str,
    newer: bool,
    now: Option<i64>,
) -> Answer<()> {
    let (task, other) = (task.to_owned(), other.to_owned());
    change(storage, STORED, now, move |book, now| {
        book.move_task(&task, &other, newer, now.at)
    })
    .await
}

/// The tasks that can become the parent of a task.
pub(super) async fn parent_candidates(storage: &Storage, task: &str) -> Answer<Vec<TaskRef>> {
    let task = task.to_owned();
    read(storage, STORED, None, move |book, _| {
        book.parent_candidates(&task)
    })
    .await
}

/// Saves the actions of a task.
pub(super) async fn save_actions(
    storage: &Storage,
    task: &str,
    trigger: &str,
    actions: &str,
) -> Answer<TaskDetail> {
    let [task, trigger, actions] = [task, trigger, actions].map(String::from);
    let work = move |book: &mut Book, _: Moment<'_>| book.save_actions(&task, &trigger, &actions);
    change(storage, STORED, None, work).await
}

/// Starts a timer.
pub(super) async fn start_timer(
    storage: &Storage,
    task: &str,
    minutes: &str,
    now: Option<i64>,
) -> Answer<TaskDetail> {
    let (task, minutes) = (task.to_owned(), minutes.to_owned());
    change(storage, STORED, now, move |book, now| {
        book.start_timer(&task, &minutes, now.at)
    })
    .await
}

/// Stops a timer, or closes its "Time is up".
pub(super) async fn stop_timer(storage: &Storage, task: &str) -> Answer<TaskDetail> {
    let task = task.to_owned();
    change(storage, STORED, None, move |book, _| book.stop_timer(&task)).await
}

/// The running and the ended timers.
pub(super) async fn timers(storage: &Storage, now: Option<i64>) -> Answer<TimerStatus> {
    read(storage, STORED, now, |book, now| Ok(book.timers(now.at))).await
}

/// Ends the timers whose time is up, as the server does; returns how many.
pub(super) async fn end_timers(storage: &Storage, now: Option<i64>) -> Answer<usize> {
    let now = now.map_or_else(clock::now, |now| now * SECOND);
    crate::background::end_timers(storage, now).await
}

// ---- tags ------------------------------------------------------------------------------

/// Adds a tag to a task; returns the task's tags.
pub(super) async fn add_task_tag(
    storage: &Storage,
    task: &str,
    name: &str,
    now: Option<i64>,
) -> Answer<Vec<TagView>> {
    let (task, name) = (task.to_owned(), name.to_owned());
    change(storage, STORED, now, move |book, now| {
        book.add_task_tag(&task, &name, now.at)
    })
    .await
}

/// Takes a tag off a task; returns the task's tags.
pub(super) async fn remove_task_tag(
    storage: &Storage,
    task: &str,
    tag: &str,
) -> Answer<Vec<TagView>> {
    let (task, tag) = (task.to_owned(), tag.to_owned());
    let work = move |book: &mut Book, _: Moment<'_>| book.remove_task_tag(&task, &tag);
    change(storage, STORED, None, work).await
}

/// The suggestions for a typed tag.
pub(super) async fn search_tags(storage: &Storage, prefix: &str) -> Answer<Vec<TagView>> {
    let prefix = prefix.to_owned();
    read(storage, STORED, None, move |book, _| {
        Ok(book.search_tags(&prefix))
    })
    .await
}

/// Where a tag is used.
pub(super) async fn tag_usage(storage: &Storage, tag: &str) -> Answer<TagUsage> {
    let tag = tag.to_owned();
    read(storage, STORED, None, move |book, _| book.tag_usage(&tag)).await
}

/// Renames a tag.
pub(super) async fn rename_tag(storage: &Storage, tag: &str, name: &str) -> Answer<()> {
    let (tag, name) = (tag.to_owned(), name.to_owned());
    let work = move |book: &mut Book, _: Moment<'_>| book.rename_tag(&tag, &name);
    change(storage, STORED, None, work).await
}

/// Deletes a tag at the real time; returns the names of the views, events and templates that
/// went with it.
pub(super) async fn delete_tag(
    storage: &Storage,
    tag: &str,
    confirmed: &str,
) -> Answer<Vec<String>> {
    let (tag, confirmed) = (tag.to_owned(), confirmed.to_owned());
    change(storage, STORED, None, move |book, now| {
        book.delete_tag(&tag, &confirmed, now)
    })
    .await
}

// ---- views and pins --------------------------------------------------------------------

/// See [`keep_new`].
fn keep_view(form: &ViewForm<'_>) -> ViewForm<'static> {
    ViewForm {
        name: keep(form.name),
        match_mode: keep(form.match_mode),
        tags: keep(form.tags),
        start_from: keep(form.start_from),
        start_to: keep(form.start_to),
        due_from: keep(form.due_from),
        due_to: keep(form.due_to),
        window_basis: keep(form.window_basis),
        window_days: keep(form.window_days),
    }
}

/// Creates a view.
pub(super) async fn create_view(
    storage: &Storage,
    form: &ViewForm<'_>,
    now: Option<i64>,
) -> Answer<ViewLink> {
    let form = keep_view(form);
    change(storage, STORED, now, move |book, now| {
        book.create_view(&form, now.at)
    })
    .await
}

/// A view for its dialog.
pub(super) async fn get_view(storage: &Storage, view: &str) -> Answer<ViewDetail> {
    let view = view.to_owned();
    read(storage, STORED, None, move |book, _| book.get_view(&view)).await
}

/// Changes a view.
pub(super) async fn update_view(
    storage: &Storage,
    view: &str,
    form: &ViewForm<'_>,
) -> Answer<ViewLink> {
    let (view, form) = (view.to_owned(), keep_view(form));
    let work = move |book: &mut Book, _: Moment<'_>| book.update_view(&view, &form);
    change(storage, STORED, None, work).await
}

/// Deletes a view.
pub(super) async fn delete_view(storage: &Storage, view: &str) -> Answer<()> {
    let view = view.to_owned();
    change(storage, STORED, None, move |book, _| {
        book.delete_view(&view)
    })
    .await
}

/// Pins or unpins at the real time.
pub(super) async fn set_pinned(storage: &Storage, view: &View, pinned: bool) -> Answer<()> {
    let view = view.clone();
    change(storage, STORED, None, move |book, now| {
        book.set_pinned(&view, pinned, now.at)
    })
    .await
}

// ---- events ----------------------------------------------------------------------------

/// See [`keep_new`].
fn keep_event(form: &EventForm<'_>) -> EventForm<'static> {
    EventForm {
        name: keep(form.name),
        start: keep(form.start),
        end: keep(form.end),
        tags: keep(form.tags),
        pauses: keep(form.pauses),
    }
}

/// Creates an event.
pub(super) async fn create_event(
    storage: &Storage,
    form: &EventForm<'_>,
    now: Option<i64>,
) -> Answer<EventLink> {
    create_event_from(storage, form, None, now).await
}

/// Creates an event, with the tasks of a template.
pub(super) async fn create_event_from(
    storage: &Storage,
    form: &EventForm<'_>,
    template: Option<&str>,
    now: Option<i64>,
) -> Answer<EventLink> {
    let (form, template) = (keep_event(form), keep(template.unwrap_or_default()));
    change(storage, STORED, now, move |book, now| {
        book.create_event(&form, template, now)
    })
    .await
}

/// The tasks an event can pause.
pub(super) async fn recurring_tasks(storage: &Storage) -> Answer<Vec<RecurringTask>> {
    read(storage, STORED, None, |book, _| Ok(book.recurring_tasks())).await
}

/// An event for its dialog.
pub(super) async fn get_event(storage: &Storage, event: &str) -> Answer<EventDetail> {
    let event = event.to_owned();
    read(storage, STORED, None, move |book, _| book.get_event(&event)).await
}

/// Changes an event.
pub(super) async fn update_event(
    storage: &Storage,
    event: &str,
    form: &EventForm<'_>,
    now: Option<i64>,
) -> Answer<EventLink> {
    let (event, form) = (event.to_owned(), keep_event(form));
    change(storage, STORED, now, move |book, now| {
        book.update_event(&event, &form, now)
    })
    .await
}

/// Deletes an event.
pub(super) async fn delete_event(storage: &Storage, event: &str) -> Answer<()> {
    delete_event_at(storage, event, None).await
}

/// Deletes an event at `now`.
pub(super) async fn delete_event_at(
    storage: &Storage,
    event: &str,
    now: Option<i64>,
) -> Answer<()> {
    let event = event.to_owned();
    change(storage, STORED, now, move |book, now| {
        book.delete_event(&event, now)
    })
    .await
}

/// The old events for the settings.
pub(super) async fn old_events(
    storage: &Storage,
    zone: &str,
    now: Option<i64>,
) -> Answer<Vec<EventLink>> {
    read(storage, zone, now, |book, now| {
        Ok(book.old_event_links(now.today()))
    })
    .await
}

/// Deletes these events if they are still old; returns how many.
pub(super) async fn delete_old_events(
    storage: &Storage,
    events: &str,
    zone: &str,
    now: Option<i64>,
) -> Answer<u32> {
    let events = events.to_owned();
    change(storage, zone, now, move |book, now| {
        book.delete_old_events(&events, now)
    })
    .await
}

/// Moves a task to a phase of an event.
pub(super) async fn set_phase(
    storage: &Storage,
    task: &str,
    event: &str,
    phase: &str,
) -> Answer<TaskDetail> {
    let [task, event, phase] = [task, event, phase].map(String::from);
    let work = move |book: &mut Book, _: Moment<'_>| book.set_phase(&task, &event, &phase);
    change(storage, STORED, None, work).await
}

// ---- templates -------------------------------------------------------------------------

/// All templates.
pub(super) async fn templates(storage: &Storage) -> Answer<TemplateList> {
    read(storage, STORED, None, |book, _| Ok(book.templates())).await
}

/// Saves a task template; a new one without a handle.
pub(super) async fn save_task_template(
    storage: &Storage,
    template: &str,
    form: &TaskTemplateForm<'_>,
    now: Option<i64>,
) -> Answer<TaskTemplate> {
    let template = template.to_owned();
    let form = TaskTemplateForm {
        text: keep(form.text),
        description: keep(form.description),
        due_offset: keep(form.due_offset),
        start_offset: keep(form.start_offset),
        recur: keep_recur(&form.recur),
        remind: keep(form.remind),
        subtasks: keep(form.subtasks),
    };
    change(storage, STORED, now, move |book, now| {
        book.save_task_template(&template, &form, now.at)
    })
    .await
}

/// Saves an event template; a new one without a handle.
pub(super) async fn save_event_template(
    storage: &Storage,
    template: &str,
    form: &EventTemplateForm<'_>,
    now: Option<i64>,
) -> Answer<EventTemplate> {
    let template = template.to_owned();
    let form = EventTemplateForm {
        name: keep(form.name),
        length: keep(form.length),
        tags: keep(form.tags),
        pauses: keep(form.pauses),
        tasks: keep(form.tasks),
    };
    change(storage, STORED, now, move |book, now| {
        book.save_event_template(&template, &form, now.at)
    })
    .await
}

/// Deletes a template.
pub(super) async fn delete_template(storage: &Storage, template: &str) -> Answer<()> {
    let template = template.to_owned();
    change(storage, STORED, None, move |book, _| {
        book.delete_template(&template)
    })
    .await
}

/// Creates the task of a template; returns its handle.
pub(super) async fn create_task_from_template(
    storage: &Storage,
    template: &str,
    zone: &str,
    now: Option<i64>,
) -> Answer<String> {
    let template = template.to_owned();
    change(storage, zone, now, move |book, now| {
        book.create_task_from_template(&template, now)
    })
    .await
}

/// The tasks that can be copied into an event template.
pub(super) async fn task_choices(storage: &Storage) -> Answer<Vec<TaskChoice>> {
    read(storage, STORED, None, |book, _| Ok(book.task_choices())).await
}

/// "Save as template" of a task.
pub(super) async fn save_task_as_template(
    storage: &Storage,
    task: &str,
    zone: &str,
    now: Option<i64>,
) -> Answer<TaskTemplate> {
    let task = task.to_owned();
    change(storage, zone, now, move |book, now| {
        book.save_task_as_template(&task, now)
    })
    .await
}

/// "Save as template" of an event.
pub(super) async fn save_event_as_template(
    storage: &Storage,
    event: &str,
    now: Option<i64>,
) -> Answer<EventTemplate> {
    let event = event.to_owned();
    change(storage, STORED, now, move |book, now| {
        book.save_event_as_template(&event, now.at)
    })
    .await
}
