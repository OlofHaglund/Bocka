//! Tasks, tags, views, events and templates for the tests that go through the app: put in the
//! storage and looked at through the [`Book`], without the app's requests or limits.

use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};

use crate::{
    clock::{self, DAY, MINUTE, SECOND},
    storage::{ReadText as _, StorageError, file::Storage},
    tasks::{
        book::create::NewTask,
        book::{
            Book, Moment, Records, new_handle,
            records::{
                CustomView, DELETED_TASKS, EVENT_TEMPLATES, EVENTS, Event, NOTIFICATIONS, Repeat,
                TAGS, TASK_TEMPLATES, TASKS, Tag, Task, VIEWS,
            },
            zone::Zone,
        },
        custom_views::{DateRange, MatchMode, ViewForm},
        events::EventForm,
        recurrence::{RecurFields, Rule, add_days, parse_recurrence},
        templates::{EventTemplateForm, TaskTemplateForm},
        validation::{CalDate, parse_date},
    },
};

/// 2026-11-08 12:00:00 UTC (a Sunday), in seconds.
pub(crate) const NOW: i64 = 1_794_139_200;

/// A well-formed handle that exists nowhere.
pub(crate) const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

/// Changes the data directly, in one transaction.
pub(crate) async fn change<T: Send + 'static>(
    storage: &Storage,
    work: impl FnOnce(&mut Book) -> T + Send + 'static,
) -> T {
    let changed = crate::tasks::book::change(storage, |book| Ok(work(book)));
    changed.await.unwrap()
}

/// Looks at the data.
pub(crate) async fn look<T: Send + 'static>(
    storage: &Storage,
    work: impl FnOnce(&Book) -> T + Send + 'static,
) -> T {
    let seen = crate::tasks::book::read(storage, |book| Ok(work(book)));
    seen.await.unwrap()
}

/// Removes the records of one kind that `which` picks, without a trace and without looking
/// after what refers to them.
pub(crate) async fn remove_rows<R: Clone + Serialize + DeserializeOwned + 'static>(
    storage: &Storage,
    rows: fn(&mut Book) -> &mut Records<R>,
    which: impl Fn(&R) -> bool + Send + 'static,
) {
    change(storage, move |book| {
        let rows = rows(book);
        let picked = rows.iter().filter(|(_, row)| which(row));
        let ids: Vec<String> = picked.map(|(id, _)| id.to_owned()).collect();
        for id in ids {
            rows.remove(&id);
        }
    })
    .await;
}

/// Changes every record of one kind.
pub(crate) async fn edit_rows<R: Clone + Serialize + DeserializeOwned + 'static>(
    storage: &Storage,
    rows: fn(&mut Book) -> &mut Records<R>,
    work: impl Fn(&mut R) + Send + 'static,
) {
    change(storage, move |book| {
        let rows = rows(book);
        let ids: Vec<String> = rows.iter().map(|(id, _)| id.to_owned()).collect();
        for id in ids {
            work(rows.get_mut(&id).unwrap());
        }
    })
    .await;
}

/// Everything stored about tasks, tags, views, events and templates, to prove that a request
/// wrote nothing: take it before and after and compare. The settings are left out: any request
/// can store the time zone.
pub(crate) async fn world(storage: &Storage) -> String {
    let texts = |tx: &crate::storage::file::Reading| {
        let mut all = String::new();
        for table in [
            TASKS.name(),
            TAGS.name(),
            VIEWS.name(),
            EVENTS.name(),
            TASK_TEMPLATES.name(),
            EVENT_TEMPLATES.name(),
            DELETED_TASKS.name(),
            NOTIFICATIONS.name(),
        ] {
            for (key, text) in tx.all_texts(table)? {
                all += &format!("{table} {key} {text}\n");
            }
        }
        Ok::<_, StorageError>(all)
    };
    storage.read(texts).await.unwrap()
}

/// The day written as `YYYY-MM-DD`.
pub(crate) fn day(text: &str) -> CalDate {
    parse_date(text).unwrap().expect("a day")
}

/// The time written as `2026-01-01 10:00+00`, with or without seconds.
pub(crate) fn time(text: &str) -> i64 {
    let time: jiff::Timestamp = text.parse().unwrap();
    time.as_microsecond()
}

/// Today in `zone` plus `days`, as `YYYY-MM-DD`.
pub(crate) fn date_in(zone: &str, days: i32) -> String {
    let zone = Zone::named(zone).expect("a known zone");
    let today = zone.now().today();
    add_days(today, days.into()).unwrap().to_string()
}

/// The rule of the form fields.
pub(crate) fn rule(fields: &RecurFields<'_>, due: CalDate) -> Rule {
    parse_recurrence(fields, Some(due))
        .unwrap()
        .expect("a rule")
}

/// A text that lives as long as the test program: a transaction runs on another thread, so
/// what it uses can't be borrowed from the test.
pub(crate) fn keep(text: &str) -> &'static str {
    Box::leak(text.to_owned().into_boxed_str())
}

/// [`keep`] for the fields of a rule.
pub(crate) fn keep_recur(fields: &RecurFields<'_>) -> RecurFields<'static> {
    RecurFields {
        recur: keep(fields.recur),
        n: keep(fields.n),
        unit: keep(fields.unit),
        weekday: keep(fields.weekday),
        month: keep(fields.month),
        day: keep(fields.day),
        until: keep(fields.until),
    }
}

/// Repeats every Monday, first on `due`.
pub(crate) fn mondays(due: &str) -> Repeat {
    let due = day(due);
    let fields = RecurFields {
        recur: "weekly",
        weekday: "1",
        ..Default::default()
    };
    Repeat::new(rule(&fields, due), None, due)
}

// ---- tasks -----------------------------------------------------------------------------

/// Adds a task as it is and returns its handle. One without a time of creation gets the
/// next moment that no task has, so tasks keep the order they are added in.
pub(crate) async fn add_task(storage: &Storage, task: Task) -> String {
    let add = move |book: &mut Book| {
        let mut task = task;
        if task.created_at == 0 {
            let newest = book.tasks.iter().map(|(_, task)| task.created_at).max();
            task.created_at = clock::now().max(newest.unwrap_or(0) + 1);
        }
        let id = new_handle("test", "").unwrap();
        book.tasks.insert(&id, task);
        id
    };
    change(storage, add).await
}

/// Adds an active task with optional dates (`YYYY-MM-DD`) and returns its handle.
pub(crate) async fn add(
    storage: &Storage,
    title: &str,
    due: Option<&str>,
    start: Option<&str>,
) -> String {
    let task = Task {
        title: title.into(),
        due: due.map(day),
        start: start.map(day),
        ..Task::default()
    };
    add_task(storage, task).await
}

/// Adds a subtask of `parent`, made `n` seconds after an hour ago; returns its handle.
pub(crate) async fn add_subtask(storage: &Storage, parent: &str, title: &str, n: i64) -> String {
    let task = Task {
        title: title.into(),
        parent: Some(parent.into()),
        created_at: clock::now() - 60 * MINUTE + n * SECOND,
        ..Task::default()
    };
    add_task(storage, task).await
}

/// Changes one task.
pub(crate) async fn edit_task(
    storage: &Storage,
    task: impl AsRef<str>,
    work: impl FnOnce(&mut Task) + Send + 'static,
) {
    let id = task.as_ref().to_owned();
    change(storage, move |book| {
        work(book.tasks.get_mut(&id).expect("the task"));
    })
    .await;
}

/// Changes every task.
pub(crate) async fn edit_tasks(storage: &Storage, work: impl Fn(&mut Task) + Send + 'static) {
    edit_rows(storage, |book| &mut book.tasks, work).await;
}

/// The task with this handle.
pub(crate) async fn task(storage: &Storage, task: impl AsRef<str>) -> Task {
    let id = task.as_ref().to_owned();
    look(storage, move |book| {
        book.tasks.get(&id).expect("the task").clone()
    })
    .await
}

/// Every task with its handle, the oldest first.
pub(crate) async fn tasks(storage: &Storage) -> Vec<(String, Task)> {
    look(storage, |book| {
        let tasks = book.tasks.iter();
        let mut tasks: Vec<_> = tasks.map(|(id, task)| (id.into(), task.clone())).collect();
        tasks.sort_by_key(|(id, task): &(String, Task)| (task.created_at, id.clone()));
        tasks
    })
    .await
}

/// The only task called `title`: its handle and record.
pub(crate) async fn task_called(storage: &Storage, title: &str) -> (String, Task) {
    let mut found = tasks(storage).await;
    found.retain(|(_, task)| task.title == title);
    assert_eq!(found.len(), 1, "tasks called {title}");
    found.remove(0)
}

/// The due date of a task as text.
pub(crate) async fn due_of(storage: &Storage, handle: &str) -> Option<String> {
    task(storage, handle).await.due.map(|day| day.to_string())
}

/// The number of tasks, in any state.
pub(crate) async fn count(storage: &Storage) -> usize {
    look(storage, |book| book.tasks.len()).await
}

/// Removes every task, without a trace.
pub(crate) async fn remove_tasks(storage: &Storage) {
    remove_rows(storage, |book| &mut book.tasks, |_| true).await;
}

/// Adds `n` tasks made from `make(i)`, `i` from 1. Without a time of creation, each is a
/// second older than the one before and the first an hour and a second old. Returns the
/// handles in that order.
pub(crate) async fn add_many(
    storage: &Storage,
    n: i64,
    make: impl Fn(i64) -> Task + Send + 'static,
) -> Vec<String> {
    change(storage, move |book| {
        let hour_ago = clock::now() - 60 * MINUTE;
        let add = |i| {
            let id = new_handle("test", "").unwrap();
            let mut task = make(i);
            if task.created_at == 0 {
                task.created_at = hour_ago - i * SECOND;
            }
            book.tasks.insert(&id, task);
            id
        };
        (1..=n).map(add).collect()
    })
    .await
}

/// Adds `n` active tasks called `{prefix} {i}` ([`add_many`]).
pub(crate) async fn seed(storage: &Storage, n: i64, prefix: &str) -> Vec<String> {
    let prefix = prefix.to_owned();
    let make = move |i| Task {
        title: format!("{prefix} {i}"),
        ..Task::default()
    };
    add_many(storage, n, make).await
}

/// Like [`seed`], completed half an hour ago.
pub(crate) async fn seed_completed(storage: &Storage, n: i64, prefix: &str) -> Vec<String> {
    let prefix = prefix.to_owned();
    let done = clock::now() - 30 * MINUTE;
    let make = move |i| Task {
        title: format!("{prefix} {i}"),
        completed_at: Some(done),
        ..Task::default()
    };
    add_many(storage, n, make).await
}

/// Adds `n` active tasks that repeat every Monday and are due on Monday 2026-11-16.
pub(crate) async fn seed_mondays(storage: &Storage, n: i64) -> Vec<String> {
    let make = |i| Task {
        title: format!("weekly {i}"),
        due: Some(day("2026-11-16")),
        repeat: Some(mondays("2026-11-16")),
        ..Task::default()
    };
    add_many(storage, n, make).await
}

/// Makes every task old enough for the limit of new tasks per minute.
pub(crate) async fn backdate(storage: &Storage) {
    edit_tasks(storage, |task| task.created_at -= MINUTE + SECOND).await;
}

/// Makes a task completed at `at`: `now`, or a [`time`].
pub(crate) async fn complete_at(storage: &Storage, task: impl AsRef<str>, at: &str) {
    let at = if at == "now" { clock::now() } else { time(at) };
    edit_task(storage, task, move |task| task.completed_at = Some(at)).await;
}

/// Makes a task completed `days` ago.
pub(crate) async fn complete_days_ago(storage: &Storage, task: impl AsRef<str>, days: i64) {
    let at = clock::now() - days * DAY;
    edit_task(storage, task, move |task| task.completed_at = Some(at)).await;
}

/// When a task was completed.
pub(crate) async fn completed_of(storage: &Storage, handle: &str) -> Option<i64> {
    task(storage, handle).await.completed_at
}

/// Creates a task as the app does, at `now` (seconds); returns its handle.
pub(crate) async fn create(storage: &Storage, new: &NewTask<'_>, now: i64) -> String {
    let mut book = look(storage, Book::clone).await;
    let id = book.create_task(new, now * SECOND).unwrap();
    save(storage, book).await;
    id
}

/// Saves a book that was changed outside a transaction, as only a test does that has nothing
/// running at the same time.
async fn save(storage: &Storage, book: Book) {
    storage.write(move |tx| book.save(tx)).await.unwrap();
}

/// Changes the data directly at `now` (seconds, UTC) with a borrowed form.
pub(crate) async fn change_at<T>(
    storage: &Storage,
    now: i64,
    work: impl FnOnce(&mut Book, Moment<'_>) -> T,
) -> T {
    let mut book = look(storage, Book::clone).await;
    let utc = Zone::or_utc(None);
    let now = Moment {
        at: now * SECOND,
        calendar: &utc,
    };
    let done = work(&mut book, now);
    save(storage, book).await;
    done
}

/// Checks or unchecks a task at `now` (seconds, UTC); `shown` is the due date on the page.
pub(crate) async fn set_completed(
    storage: &Storage,
    task: &str,
    completed: bool,
    shown: &str,
    now: i64,
) {
    change_at(storage, now, |book, now| {
        if completed {
            book.check_task(task, shown, false, now).unwrap();
        } else {
            book.uncheck_task(task, now).unwrap();
        }
    })
    .await;
}

/// Saves the dates, the rule and the reminder of a task, as the app does.
pub(crate) async fn update_dates(
    storage: &Storage,
    task: &str,
    due: &str,
    start: &str,
    recur: &RecurFields<'_>,
    remind: &str,
) {
    change_at(storage, 0, |book, _| {
        book.update_dates(task, due, start, recur, remind).unwrap();
    })
    .await;
}

/// Saves the title of a task, as the app does.
pub(crate) async fn update_title(storage: &Storage, task: &str, title: &str) {
    change_at(storage, clock::now() / SECOND, |book, now| {
        book.update_title(task, title, now.at).unwrap();
    })
    .await;
}

/// Deletes a task; returns the undo token.
pub(crate) async fn delete_task(storage: &Storage, task: &str) -> String {
    let now = clock::now() / SECOND;
    change_at(storage, now, |book, now| {
        book.delete_task(task, now.at).unwrap()
    })
    .await
}

/// Brings a deleted task back.
pub(crate) async fn undo_delete_task(storage: &Storage, token: &str) {
    let now = clock::now() / SECOND;
    change_at(storage, now, |book, now| {
        book.undo_delete_task(token, now).unwrap();
    })
    .await;
}

/// Lets the time of every running timer be up now.
pub(crate) async fn finish_timers(storage: &Storage) {
    edit_tasks(storage, |task| {
        if let Some(timer) = &mut task.timer
            && timer.ends_at.is_some()
        {
            timer.ends_at = Some(clock::now());
        }
    })
    .await;
}

// ---- tags ------------------------------------------------------------------------------

/// Adds a tag and returns its handle. A sub tag needs its parent, as in the app.
pub(crate) async fn insert_tag(storage: &Storage, name: &str) -> String {
    let name = name.to_owned();
    change(storage, move |book| {
        let newest = book.tags.iter().map(|(_, tag)| tag.created_at).max();
        let id = new_handle("test", "").unwrap();
        let tag = Tag {
            name,
            created_at: clock::now().max(newest.unwrap_or(0) + 1),
            pinned_at: None,
        };
        book.tags.insert(&id, tag);
        id
    })
    .await
}

/// Puts a tag on a task.
pub(crate) async fn link(storage: &Storage, task: impl AsRef<str>, tag: impl AsRef<str>) {
    let tag = tag.as_ref().to_owned();
    edit_task(storage, task, move |task| {
        task.tags.push(tag);
        task.tags.sort();
    })
    .await;
}

/// The tags by name: handles.
pub(crate) async fn tags(storage: &Storage) -> BTreeMap<String, String> {
    look(storage, |book| {
        let tags = book.tags.iter();
        tags.map(|(id, tag)| (tag.name.clone(), id.to_owned()))
            .collect()
    })
    .await
}

/// The titles of all tasks, in alphabetical order.
pub(crate) async fn task_titles(storage: &Storage) -> Vec<String> {
    let tasks = tasks(storage).await.into_iter();
    let mut titles: Vec<String> = tasks.map(|(_, task)| task.title).collect();
    titles.sort();
    titles
}

/// The names of all tags, sorted.
pub(crate) async fn tag_names(storage: &Storage) -> Vec<String> {
    tags(storage).await.into_keys().collect()
}

/// The handle of the tag with this name.
pub(crate) async fn tag_handle(storage: &Storage, name: &str) -> String {
    let mut tags = tags(storage).await;
    tags.remove(name).expect("the tag")
}

/// The names of the tags of a task, sorted.
pub(crate) async fn names_on(storage: &Storage, handle: &str) -> Vec<String> {
    let handle = handle.to_owned();
    look(storage, move |book| {
        let tags = book.tags_of_task(&handle).into_iter();
        let mut names: Vec<String> = tags.map(|tag| tag.name).collect();
        names.sort();
        names
    })
    .await
}

// ---- views, events and templates ----------------------------------------------------

/// The form of a view called `name` that matches all of its conditions, but has none yet.
pub(crate) fn view_form(name: &str) -> ViewForm<'_> {
    ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "",
        due_to: "",
        window_basis: "",
        window_days: "",
    }
}

/// Creates a view as the app does, at `now` (seconds); returns its handle.
pub(crate) async fn create_view(storage: &Storage, form: &ViewForm<'_>, now: i64) -> String {
    change_at(storage, now, |book, now| {
        book.create_view(form, now.at).unwrap().id
    })
    .await
}

/// Creates an event as the app does, at `now` (seconds); returns its handle.
pub(crate) async fn create_event(storage: &Storage, form: &EventForm<'_>, now: i64) -> String {
    change_at(storage, now, |book, now| {
        book.create_event(form, "", now).unwrap().id
    })
    .await
}

/// Saves a new task template as the app does; returns its handle. Each is made a minute after
/// the one before, outside the limit of new templates per minute.
pub(crate) async fn save_task_template(storage: &Storage, form: &TaskTemplateForm<'_>) -> String {
    let now = template_time(storage).await;
    change_at(storage, now, |book, now| {
        book.save_task_template("", form, now.at).unwrap().id
    })
    .await
}

/// Saves a new event template, like [`save_task_template`].
pub(crate) async fn save_event_template(storage: &Storage, form: &EventTemplateForm<'_>) -> String {
    let now = template_time(storage).await;
    change_at(storage, now, |book, now| {
        book.save_event_template("", form, now.at).unwrap().id
    })
    .await
}

/// The time of the next template: a minute and a second after the one before.
async fn template_time(storage: &Storage) -> i64 {
    let saved = look(storage, |book| {
        book.task_templates.len() + book.event_templates.len()
    });
    NOW - 100_000 + 61 * saved.await as i64
}

/// The names of the events, the oldest first.
pub(crate) async fn event_names(storage: &Storage) -> Vec<String> {
    look(storage, |book| {
        let events = book.events.iter();
        let mut events: Vec<_> = events
            .map(|(_, event)| (event.created_at, event.name.clone()))
            .collect();
        events.sort();
        events.into_iter().map(|(_, name)| name).collect()
    })
    .await
}

/// The handle of one of the events.
pub(crate) async fn one_event(storage: &Storage) -> String {
    look(storage, |book| {
        book.events.iter().next().unwrap().0.to_owned()
    })
    .await
}

/// Adds `n` views called `old{i}`, made an hour ago.
pub(crate) async fn seed_views(storage: &Storage, n: i64) {
    change(storage, move |book| {
        for i in 1..=n {
            let view = CustomView {
                name: format!("old{i}"),
                mode: MatchMode::All,
                start: DateRange::default(),
                due: DateRange {
                    from: Some(day("2026-01-01")),
                    to: None,
                },
                window: None,
                tags: Vec::new(),
                created_at: clock::now() - 60 * MINUTE + i,
                pinned_at: None,
            };
            book.views.insert(&new_handle("test", "").unwrap(), view);
        }
    })
    .await;
}

/// Adds `n` events called `event{i}`, made an hour ago. They lie far ahead, so the pane
/// never hides them as old ones (EV004).
pub(crate) async fn seed_events(storage: &Storage, n: i64) {
    change(storage, move |book| {
        for i in 1..=n {
            let event = Event {
                name: format!("event{i}"),
                start: day("2090-12-01"),
                end: day("2090-12-02"),
                tags: Vec::new(),
                paused: Vec::new(),
                created_at: clock::now() - 60 * MINUTE + i,
                pinned_at: None,
            };
            book.events.insert(&new_handle("test", "").unwrap(), event);
        }
    })
    .await;
}

/// Every phase that is not "before": event, task and word, in order.
pub(crate) async fn phases(storage: &Storage) -> Vec<(String, String, String)> {
    let mut rows = Vec::new();
    for (id, task) in tasks(storage).await {
        for (event, phase) in task.phases {
            rows.push((event, id.clone(), phase.as_str().to_owned()));
        }
    }
    rows.sort();
    rows
}

// ---- a storage in a file -----------------------------------------------------------

/// A data file of its own for a test that looks at whether the file was written to. Removed
/// at the end of the test.
pub(crate) struct DataFile(super::harness::SiteRoot);

impl DataFile {
    /// Makes the file and opens it.
    pub(crate) fn open() -> (Self, Storage) {
        let file = Self(super::harness::SiteRoot::new(false));
        let storage = Storage::open(&file.path()).unwrap();
        (file, storage)
    }

    /// Where it is.
    pub(crate) fn path(&self) -> std::path::PathBuf {
        self.0.path.join("bocka.redb")
    }

    /// Its content. Every saved transaction changes it, also one that saves the same again.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        std::fs::read(self.path()).unwrap()
    }
}
