//! The same data with and without SQL: a [`Change`] is made on both, and both must give the
//! same answer or error and have the same data afterwards. New records get other handles, so
//! those are compared by title or name.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::Value;
use sqlx::{AssertSqlSafe, PgPool, postgres::PgPoolOptions};

use super::{
    super::{
        super::{
            action_store, completed,
            custom_views::ViewForm,
            delay, delete, edit,
            error::TaskError,
            event_store,
            events::EventForm,
            list, phase_store, pin_store,
            recurrence::RecurFields,
            service::{self, Check, InEvent, NewTask, create_in_event},
            subtask_store, tag_edit, tag_store,
            tags::{ancestor_names, name_key},
            template_store,
            templates::EventTemplateForm,
            timer_store, view_store,
            views::View,
        },
        Book, Moment,
        records::{
            CreatedBy, CustomView, Event, EventTemplate, Notification, Task, TaskTemplate,
            TitleChange,
        },
        reminders::Fired,
        zone::Zone,
    },
    book_of,
    forms::{EventValues, PlanValues, TemplateValues, ViewValues},
    mirror, moment,
};
use crate::{
    backup::{self, check::Checked, export::Exported, import::Counts},
    clock::SECOND,
    reminders::{outbox, scheduler, sender::RecordingPush, store},
    storage::{Write, file::Storage, memory::Memory},
};

/// Calls `work` with the request values of a new task.
macro_rules! with_new_task {
    ($names:expr, $new:expr, |$task:ident, $in_event:ident| $work:expr) => {{
        let tags: Vec<String> = $new.tags.iter().map(|tag| $names.id(tag)).collect();
        let (tags, event) = (tags.join(" "), $names.id(&$new.event));
        let $task = NewTask {
            title: &$new.title,
            due: &$new.due,
            start: &$new.start,
            tags: &tags,
            recur: $new.recur(),
            remind: $new.remind,
        };
        let $in_event = InEvent {
            event: &event,
            phase: $new.phase,
        };
        $work
    }};
}

/// A change. Tasks, tags, views and events are named by title or name, templates by `tt:` and
/// their text or `et:` and their name; a name that doesn't exist is sent as it is, which is a
/// malformed handle.
#[derive(Debug, Clone)]
pub enum Change {
    /// Creates a task: title, due date, start date, tags, repeat rule, reminder, event, phase.
    Create(Box<New>),
    /// Adds a tag to a task: the task and the tag as typed.
    AddTag(String, String),
    /// Removes a tag from a task.
    RemoveTag(String, String),
    /// Creates a subtask: the parent and the title.
    Subtask(String, String),
    /// Connects a task to a parent; an empty parent makes it independent.
    SetParent(String, String),
    /// Pins or unpins `tag:<name>`, `custom:<name>`, `event:<name>` or a default view.
    Pin(String, bool),
    /// Checks a task: the due date shown, and whether its open subtasks are completed too.
    Check(String, String, bool),
    /// Unchecks a task.
    Uncheck(String),
    /// Saves a title.
    Title(String, String),
    /// Saves a description.
    Description(String, String),
    /// Saves the dates, the repeat rule and the reminder of a task; the other values of `New`
    /// are not used.
    Dates(String, Box<New>),
    /// Saves the actions of a task for a trigger, as the browser sends them.
    Actions(String, &'static str, String),
    /// Sets the phase of a task in an event.
    Phase(String, String, &'static str),
    /// Delays a task.
    Delay(String, String),
    /// Starts the timer of a task: its length as typed.
    StartTimer(String, &'static str),
    /// Stops the timer of a task.
    StopTimer(String),
    /// Ends the timers whose time is up.
    EndTimers,
    /// Deletes a task.
    Delete(String),
    /// Brings back what the delete with this number (from 0) removed; an unknown token when
    /// there was none.
    Undo(usize),
    /// Forgets the deleted tasks that can't be brought back any more.
    Purge,
    /// Sets how long completed tasks are kept.
    Keep(&'static str),
    /// Removes the old completed tasks.
    RemoveOld,
    /// Creates a custom view.
    CreateView(Box<ViewValues>),
    /// Changes a custom view.
    UpdateView(String, Box<ViewValues>),
    /// Deletes a custom view.
    DeleteView(String),
    /// Creates an event, with the tasks of an event template unless that is empty.
    CreateEvent(Box<EventValues>, String),
    /// Changes an event.
    UpdateEvent(String, Box<EventValues>),
    /// Deletes an event.
    DeleteEvent(String),
    /// Deletes those of the events that are old.
    DeleteOldEvents(Vec<String>),
    /// Saves a task template: a new one when the first value is empty.
    SaveTaskTemplate(String, Box<TemplateValues>),
    /// Saves an event template: a new one when the first value is empty.
    SaveEventTemplate(String, Box<PlanValues>),
    /// Deletes a template.
    DeleteTemplate(String),
    /// Creates a task from a task template.
    UseTemplate(String),
    /// Saves a task as a template.
    SaveTask(String),
    /// Saves an event as a template.
    SaveEvent(String),
    /// Renames a tag: its own part of the name, as typed.
    RenameTag(String, String),
    /// Deletes a tag; what the owner agreed to delete with it.
    DeleteTag(String, Vec<String>),
    /// Sends the reminders that are due.
    Remind,
    /// Sends the waiting notifications.
    Notify,
}

/// The values of a new task, or of the dates of one.
#[derive(Debug, Clone, Default)]
pub struct New {
    pub title: String,
    pub due: String,
    pub start: String,
    pub tags: Vec<String>,
    pub recur: &'static str,
    pub n: &'static str,
    pub unit: &'static str,
    pub weekday: &'static str,
    pub until: String,
    pub remind: &'static str,
    pub event: String,
    pub phase: &'static str,
}

impl New {
    /// A task with only a title.
    pub fn titled(title: impl Into<String>) -> Change {
        Change::Create(Box::new(Self {
            title: title.into(),
            ..Self::default()
        }))
    }

    /// The fields of the repeat rule.
    pub fn recur(&self) -> RecurFields<'_> {
        RecurFields {
            recur: self.recur,
            n: self.n,
            unit: self.unit,
            weekday: self.weekday,
            until: &self.until,
            ..RecurFields::default()
        }
    }
}

/// Names records in the order of the times in `texts` by their text: of several with the same
/// text the oldest has it alone; the others are called `text (2)` and so on.
fn numbered<'a>(mut texts: Vec<(i64, &'a str, String)>) -> Vec<(&'a str, String)> {
    texts.sort_by_key(|(created_at, ..)| *created_at);
    let mut count: BTreeMap<String, usize> = BTreeMap::new();
    let name = |(_, id, text): (i64, &'a str, String)| {
        let count = count.entry(text.clone()).or_default();
        *count += 1;
        match count {
            1 => (id, text),
            _ => (id, format!("{text} ({count})")),
        }
    };
    texts.into_iter().map(name).collect()
}

/// The handles of a book by title or name, and the other way around ([`numbered`]). Templates
/// have `tt:` or `et:` before their text or name.
pub struct Names {
    ids: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    /// The names of the tasks, in the order of the alphabet.
    pub tasks: Vec<String>,
}

impl Names {
    /// The names in `book`.
    pub fn of(book: &Book) -> Self {
        let tasks = book.tasks.iter();
        let tasks = numbered(
            tasks
                .map(|(id, task)| (task.created_at, id, task.title.clone()))
                .collect(),
        );
        let templates = book.task_templates.iter();
        let templates = numbered(
            templates
                .map(|(id, t)| (t.created_at, id, format!("tt:{}", t.text)))
                .collect(),
        );
        let plans = book.event_templates.iter();
        let plans = plans.map(|(id, plan)| (id, format!("et:{}", plan.name)));
        let tags = book.tags.iter().map(|(id, tag)| (id, tag.name.clone()));
        let views = book.views.iter().map(|(id, view)| (id, view.name.clone()));
        let events = book
            .events
            .iter()
            .map(|(id, event)| (id, event.name.clone()));
        let others = tags
            .chain(views)
            .chain(events)
            .chain(templates)
            .chain(plans);
        let names: BTreeMap<String, String> = tasks
            .iter()
            .cloned()
            .chain(others)
            .map(|(id, name)| (id.to_owned(), name))
            .collect();
        let ids: BTreeMap<_, _> = names
            .iter()
            .map(|(id, name)| (name.clone(), id.clone()))
            .collect();
        assert_eq!(ids.len(), names.len(), "the names must be different");
        let mut tasks: Vec<String> = tasks.into_iter().map(|(_, name)| name).collect();
        tasks.sort();
        Self { ids, names, tasks }
    }

    /// The handle of what is called `name`, or `name` itself.
    pub fn id(&self, name: &str) -> String {
        self.ids.get(name).cloned().unwrap_or(name.to_owned())
    }

    /// The name of the handle `id`.
    pub fn name(&self, id: &str) -> String {
        self.names.get(id).cloned().expect("a known handle")
    }

    /// The names of the handles `ids` as text, in the order of the alphabet.
    fn all(&self, ids: Vec<String>) -> String {
        let names: BTreeSet<String> = ids.iter().map(|id| self.name(id)).collect();
        assert_eq!(names.len(), ids.len());
        text(names)
    }

    /// `text` with every handle replaced by its name.
    pub fn readable(&self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        let mut rest = text;
        // A handle is 36 characters of ASCII.
        while let Some(char) = rest.chars().next() {
            let name = rest.get(..36).and_then(|id| self.names.get(id));
            let taken = match name {
                Some(name) => {
                    out.push_str(name);
                    36
                }
                None => {
                    out.push(char);
                    char.len_utf8()
                }
            };
            rest = &rest[taken..];
        }
        out
    }

    /// The view named like `tag:<name>`.
    pub fn view(&self, name: &str) -> View {
        match name.split_once(':') {
            Some((kind, name)) => View::parse(&format!("{kind}:{}", self.id(name))),
            None => View::parse(name),
        }
    }
}

/// Everything in a book, readable and without what differs on purpose: handles, and the
/// microseconds between records created at the same moment. Of a task that an action made
/// only the check that made it is compared, and deleted tasks not at all: with SQL both are
/// kept in another form.
fn contents(book: &Book, names: &Names) -> BTreeSet<String> {
    let named = |ids: &[String]| ids.iter().map(|id| names.name(id)).collect::<BTreeSet<_>>();
    let mut out = BTreeSet::new();
    for (id, task) in book.tasks.iter() {
        let phases = task
            .phases
            .iter()
            .map(|(event, phase)| (names.name(event), *phase));
        let change = |change: &TitleChange| TitleChange {
            undone_with: names.name(&change.undone_with),
            ..change.clone()
        };
        let created_by = |by: &CreatedBy| CreatedBy {
            undone_with: names.name(&by.undone_with),
            as_created: Box::default(),
        };
        let task = Task {
            created_at: task.created_at / SECOND,
            parent: task.parent.as_ref().map(|parent| names.name(parent)),
            tags: named(&task.tags).into_iter().collect(),
            phases: phases.collect(),
            title_change: task.title_change.as_ref().map(change),
            created_by: task.created_by.as_ref().map(created_by),
            ..task.clone()
        };
        out.insert(format!("{}: {task:?}", names.name(id)));
    }
    for (_, tag) in book.tags.iter() {
        let (at, pinned) = (tag.created_at / SECOND, tag.pinned_at.is_some());
        out.insert(format!("tag {} {at} {pinned}", tag.name));
    }
    let sorted = |ids: &[String]| named(ids).into_iter().collect::<Vec<_>>();
    let view = |(_, view): (_, &CustomView)| CustomView {
        tags: sorted(&view.tags),
        created_at: view.created_at / SECOND,
        pinned_at: view.pinned_at.map(|at| at / SECOND),
        ..view.clone()
    };
    out.extend(book.views.iter().map(view).map(text));
    let event = |(_, event): (_, &Event)| Event {
        tags: sorted(&event.tags),
        paused: sorted(&event.paused),
        created_at: event.created_at / SECOND,
        pinned_at: event.pinned_at.map(|at| at / SECOND),
        ..event.clone()
    };
    out.extend(book.events.iter().map(event).map(text));
    for (id, template) in book.task_templates.iter() {
        let template = TaskTemplate {
            created_at: template.created_at / SECOND,
            ..template.clone()
        };
        out.insert(format!("{}: {template:?}", names.name(id)));
    }
    let plan = |(_, plan): (_, &EventTemplate)| EventTemplate {
        tags: sorted(&plan.tags),
        paused: sorted(&plan.paused),
        created_at: plan.created_at / SECOND,
        ..plan.clone()
    };
    out.extend(book.event_templates.iter().map(plan).map(text));
    for (id, notification) in book.notifications.iter() {
        out.insert(format!("{} {notification:?}", names.name(id)));
    }
    out.insert(format!("{:?}", book.settings()));
    out
}

/// Checks that no record names a task, tag or event that is gone. Only the picture of how a
/// task of an action looked at first may have old tags: that task was changed since, so it
/// stays.
pub fn assert_nothing_is_gone(book: &Book) {
    let has_task = |id: &String| assert!(book.tasks.get(id).is_some(), "a task that is gone");
    let has_tag = |id: &String| assert!(book.tags.get(id).is_some(), "a tag that is gone");
    for (id, task) in book.tasks.iter() {
        task.tags.iter().for_each(has_tag);
        let unique: BTreeSet<_> = task.tags.iter().collect();
        assert_eq!(unique.len(), task.tags.len());
        if let Some(parent) = &task.parent {
            has_task(parent);
            assert_ne!(parent, id);
            assert_eq!(book.tasks.get(parent).unwrap().parent, None);
            assert_eq!(task.repeat, None);
        }
        for event in task.phases.keys() {
            assert!(book.events.get(event).is_some(), "an event that is gone");
        }
        if let Some(change) = &task.title_change {
            has_task(&change.undone_with);
        }
        if let Some(by) = &task.created_by {
            has_task(&by.undone_with);
        }
    }
    for (_, tag) in book.tags.iter() {
        for parent in ancestor_names(&tag.name) {
            let key = name_key(parent);
            assert!(book.tag_by_key(&key).is_some(), "a parent that is gone");
        }
    }
    for (_, event) in book.events.iter() {
        event.paused.iter().for_each(has_task);
        event.tags.iter().for_each(has_tag);
    }
    for (_, view) in book.views.iter() {
        view.tags.iter().for_each(has_tag);
    }
    for (_, template) in book.event_templates.iter() {
        template.paused.iter().for_each(has_task);
        template.tags.iter().for_each(has_tag);
    }
    for (id, _) in book.notifications.iter() {
        has_task(&id.to_owned());
    }
}

/// Connects to the database of `pool` with a clock that stands at `now`: `clock_timestamp()` and
/// `now()` are found in another schema first. For what takes no time with SQL.
pub async fn with_clock(pool: &PgPool, now: i64) -> PgPool {
    let sql = format!(
        "CREATE SCHEMA IF NOT EXISTS test_clock;
         CREATE OR REPLACE FUNCTION test_clock.clock_timestamp() RETURNS timestamptz
             LANGUAGE sql STABLE AS 'SELECT to_timestamp({now})';
         CREATE OR REPLACE FUNCTION test_clock.now() RETURNS timestamptz
             LANGUAGE sql STABLE AS 'SELECT to_timestamp({now})'"
    );
    sqlx::raw_sql(AssertSqlSafe(sql))
        .execute(pool)
        .await
        .unwrap();
    let options = (*pool.connect_options()).clone();
    let options = options.options([("search_path", "test_clock,public,pg_catalog")]);
    let pool = PgPoolOptions::new().max_connections(1);
    pool.connect_with(options).await.unwrap()
}

/// A storage with one device that push messages are sent to.
async fn with_device() -> Storage {
    let storage = Storage::in_memory();
    let device = store::Stored {
        p256dh: String::new(),
        auth: String::new(),
        saved_at: 0,
        last_success_at: None,
    };
    let save = move |tx: &mut crate::storage::file::Writing| {
        tx.put(&store::SUBSCRIPTIONS, "https://push.example/1", &device)
    };
    storage.write(save).await.unwrap();
    storage
}

/// What was sent, in order, and how much was too old to be sent.
fn sent(push: &RecordingPush, stale: u32) -> String {
    let payloads: Vec<String> = push.sent().into_iter().map(|sent| sent.payload).collect();
    format!("{payloads:?}, too old: {stale}")
}

/// The handles in the backup file `json` replaced by names, and lists of names in the order of
/// the alphabet.
fn readable_file(json: &[u8], names: &Names) -> String {
    fn sort(value: &mut Value) {
        match value {
            Value::Array(list) => {
                list.iter_mut().for_each(sort);
                if list.iter().all(Value::is_string) {
                    list.sort_by_key(|text| text.as_str().map(str::to_owned));
                }
            }
            Value::Object(fields) => {
                for (key, value) in fields {
                    // The order of these texts counts.
                    if key != "subtasks" {
                        sort(value);
                    }
                }
            }
            _ => {}
        }
    }
    let text = names.readable(std::str::from_utf8(json).unwrap());
    let mut value: Value = serde_json::from_str(&text).unwrap();
    sort(&mut value);
    serde_json::to_string_pretty(&value).unwrap()
}

/// The same data with and without SQL.
pub struct Pair<'a> {
    pool: &'a PgPool,
    zone: Zone,
    /// The records of the book.
    saved: Memory,
    /// What is in the test database.
    sql: Book,
    /// The undo tokens of the deleted tasks: with SQL and in the book.
    tokens: Vec<(String, String)>,
}

impl<'a> Pair<'a> {
    /// The data that is in the test database now, for an owner in UTC.
    pub async fn new(pool: &'a PgPool) -> Self {
        Self::in_zone(pool, "UTC").await
    }

    /// The data that is in the test database now, for an owner in `zone`.
    pub async fn in_zone(pool: &'a PgPool, zone: &str) -> Self {
        sqlx::query("UPDATE instance SET time_zone = $1")
            .bind(zone)
            .execute(pool)
            .await
            .unwrap();
        let saved = mirror(pool).await;
        Self {
            pool,
            zone: Zone::named(zone).unwrap(),
            sql: Book::load(&saved).unwrap(),
            saved,
            tokens: Vec::new(),
        }
    }

    /// The book as saved.
    pub fn book(&self) -> Book {
        Book::load(&self.saved).unwrap()
    }

    /// The task called `name` in the book.
    pub fn task(&self, name: &str) -> Task {
        let book = self.book();
        let task = book.tasks.get(&Names::of(&book).id(name));
        task.unwrap_or_else(|| panic!("no task {name}")).clone()
    }

    /// Changes the book by hand, for what it can't do yet; the caller has done the same in the
    /// test database.
    pub fn edit(&mut self, work: impl FnOnce(&mut Book)) {
        let mut book = self.book();
        work(&mut book);
        book.save(&mut self.saved).unwrap();
    }

    /// The number of deletes so far.
    pub fn deletes(&self) -> usize {
        self.tokens.len()
    }

    /// The moment `now` (seconds) for the owner.
    fn moment(&self, now: i64) -> Moment<'_> {
        moment(now, &self.zone)
    }

    /// Runs `change` at `now` (seconds) on both, checks that the answers and the data are the
    /// same and returns the answer: a readable text, or the error code.
    pub async fn run(&mut self, change: &Change, now: i64) -> Result<String, &'static str> {
        let unknown = "00000000-0000-4000-8000-000000000000".to_owned();
        let tokens = match change {
            Change::Undo(number) => self.tokens.get(*number).cloned(),
            _ => None,
        };
        let (sql_token, token) = tokens.unwrap_or((unknown.clone(), unknown));

        let before = Names::of(&self.sql);
        let sql = self.with_sql(&before, change, &sql_token, now).await;
        self.sql = book_of(self.pool).await;
        if matches!(change, Change::Undo(_)) && sql.is_ok() {
            self.mark_reminders(&before, now).await;
            self.sql = book_of(self.pool).await;
        }
        let sql_names = Names::of(&self.sql);

        let mut book = self.book();
        let names = Names::of(&book);
        let new = with_book(&mut book, &names, change, &token, self.moment(now));
        if new.is_ok() {
            book.save(&mut self.saved).unwrap();
        } else {
            // Half a change may be in it.
            book = self.book();
        }
        let names = Names::of(&book);
        let is_delete = matches!(change, Change::Delete(_));
        let (sql, new) = match (sql, new) {
            (Ok(sql), Ok(new)) if is_delete => {
                self.tokens.push((sql, new));
                (Ok(String::new()), Ok(String::new()))
            }
            (sql, new) => (
                sql.map(|text| sql_names.readable(&text)),
                new.map(|text| names.readable(&text)),
            ),
        };
        let (sql, new) = (sql.map_err(|e| e.code()), new.map_err(|e| e.code()));
        assert_eq!(sql, new, "{change:?} at {now}");

        let (old, new) = (contents(&self.sql, &sql_names), contents(&book, &names));
        let only_sql: Vec<_> = old.difference(&new).collect();
        let only_new: Vec<_> = new.difference(&old).collect();
        assert!(
            only_sql.is_empty() && only_new.is_empty(),
            "after {change:?} at {now} = {sql:?}\nonly with SQL: {only_sql:#?}\nonly in the book: {only_new:#?}"
        );
        assert_nothing_is_gone(&book);
        sql
    }

    /// [`Pair::run`] for a change that must succeed.
    pub async fn done(&mut self, change: Change, now: i64) -> String {
        let answer = self.run(&change, now).await;
        answer.unwrap_or_else(|code| panic!("{code}: {change:?}"))
    }

    /// Whether a reminder has passed when a task comes back is decided by the real clock with
    /// SQL, which can't be set. This decides it again for the time `now` for the tasks that
    /// were not there `before`, with the same expression. A parent tag that had to be made has
    /// the real time as well; it is only set right where the test's time is long past.
    async fn mark_reminders(&self, before: &Names, now: i64) {
        let is_new = |id: &&str| !before.names.contains_key(*id);
        let ids: Vec<&str> = self.sql.tasks.iter().map(|(id, _)| id).collect();
        let ids: Vec<&str> = ids.into_iter().filter(is_new).collect();
        assert!(!ids.is_empty());
        sqlx::query(
            "UPDATE tasks SET reminded_for =
                    CASE WHEN ((due_date + remind_at) AT TIME ZONE
                               (SELECT time_zone FROM instance WHERE id = 1)) <= to_timestamp($2)
                         THEN due_date END
              WHERE public_id = ANY($1::uuid[])",
        )
        .bind(&ids)
        .bind(now as f64)
        .execute(self.pool)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE tags SET created_at = to_timestamp($1)
              WHERE created_at > clock_timestamp() - interval '1 minute'
                AND to_timestamp($1) < clock_timestamp() - interval '1 day'",
        )
        .bind(now as f64)
        .execute(self.pool)
        .await
        .unwrap();
    }

    /// Checks that both show the same list for `view`.
    pub async fn check(&self, view: &str, now: i64) {
        let book = self.book();
        let (sql_names, names) = (Names::of(&self.sql), Names::of(&book));
        let sql = list::list(self.pool, sql_names.view(view), self.zone.name(), Some(now));
        let sql = serde_json::to_string(&sql.await.unwrap()).unwrap();
        let new = book.list(&names.view(view), self.moment(now));
        let new = serde_json::to_string(&new).unwrap();
        assert_same_text(&sql_names.readable(&sql), &names.readable(&new), view);
    }

    /// Checks that both show the same details of the tasks called `tasks`, the same timers
    /// and the same completed tasks.
    pub async fn check_details(&self, tasks: &[String], now: i64) {
        let book = self.book();
        let (sql_names, names) = (Names::of(&self.sql), Names::of(&book));
        for task in tasks {
            let sql = edit::get_detail(self.pool, &sql_names.id(task)).await;
            let sql = sql_names.readable(&format!("{:?}", sql.unwrap()));
            let new = format!("{:?}", book.get_detail(&names.id(task)).unwrap());
            assert_eq!(sql, names.readable(&new));
        }
        let sql = timer_store::status(self.pool, Some(now)).await.unwrap();
        let new = book.timers(now * SECOND);
        assert_same_text(
            &sql_names.readable(&format!("{sql:?}")),
            &names.readable(&format!("{new:?}")),
            "timers",
        );
        let sql = completed::list(self.pool, self.zone.name(), Some(now)).await;
        let new = book.completed_list(self.moment(now));
        assert_same_text(
            &sql_names.readable(&format!("{:?}", sql.unwrap())),
            &names.readable(&format!("{new:?}")),
            "completed tasks",
        );
        let sql = store::due_reminders(self.pool, Some(now)).await.unwrap();
        let new = book.due_reminders(self.moment(now));
        assert_same_text(
            &sql_names.readable(&format!("{sql:?}")),
            &names.readable(&format!("{new:?}")),
            "reminders of the popup",
        );
    }

    /// The backup files of both, made at `now`: with SQL and of the book.
    pub async fn export(&self, now: i64) -> (Exported, Exported) {
        let clock = with_clock(self.pool, now).await;
        let sql = backup::export::export(&clock, self.zone.name()).await;
        clock.close().await;
        let new = backup::book::export(&self.book(), self.moment(now));
        let (sql, new) = (sql.unwrap(), new.unwrap());
        assert_eq!(sql.file_date, new.file_date);
        assert_eq!(sql.tasks, new.tasks);
        (sql, new)
    }

    /// Checks that both make the same backup file, apart from the handles.
    pub async fn check_export(&self, now: i64) {
        let (sql, new) = self.export(now).await;
        let sql = readable_file(&sql.json, &Names::of(&self.sql));
        let new = readable_file(&new.json, &Names::of(&self.book()));
        assert_same_text(&sql, &new, "backup file");
    }

    /// Restores a checked file at `now` in both, and checks that the counts and the data are
    /// the same. Returns the counts before and after.
    pub async fn restore(&mut self, checked: &Checked, now: i64) -> (Counts, Counts) {
        let clock = with_clock(self.pool, now).await;
        let sql = backup::import::restore(&clock, checked).await.unwrap();
        clock.close().await;
        self.sql = book_of(self.pool).await;
        let moment = moment(now, &self.zone);
        let new = backup::book::restore(&mut self.saved, checked, moment).unwrap();
        assert_eq!(sql, new);
        let counts = new;
        let book = self.book();
        let sql = contents(&self.sql, &Names::of(&self.sql));
        let new = contents(&book, &Names::of(&book));
        let only_sql: Vec<_> = sql.difference(&new).collect();
        let only_new: Vec<_> = new.difference(&sql).collect();
        assert!(
            only_sql.is_empty() && only_new.is_empty(),
            "after a restore\nonly with SQL: {only_sql:#?}\nonly in the book: {only_new:#?}"
        );
        assert_nothing_is_gone(&book);
        counts
    }

    /// Checks that the backup file of the book, restored in both, gives the same data, and that
    /// both then make exactly that file again.
    pub async fn check_restore(&mut self, now: i64) {
        let (_, file) = self.export(now).await;
        let parsed = backup::format::parse(&file.json).unwrap();
        let checked = backup::check::check(&parsed, now);
        let checked = checked.unwrap_or_else(|e| panic!("{e:?}"));
        self.restore(&checked, now).await;
        let (sql, new) = self.export(now).await;
        let text = |json: &[u8]| String::from_utf8(json.to_owned()).unwrap();
        assert_same_text(&text(&sql.json), &text(&file.json), "SQL after the restore");
        assert_same_text(
            &text(&file.json),
            &text(&new.json),
            "book after the restore",
        );
    }

    /// Checks that both show the same for every view, event and tag in their dialogs, and the
    /// same templates, tasks to choose from, repeating tasks and old events.
    pub async fn check_dialogs(&self, now: i64) {
        let (pool, zone, book) = (self.pool, self.zone.name(), self.book());
        let (sql_names, names) = (Names::of(&self.sql), Names::of(&book));
        let same = |sql: String, new: String, what: &str| {
            assert_same_text(&sql_names.readable(&sql), &names.readable(&new), what);
        };
        for (_, view) in book.views.iter() {
            let sql = view_store::get_view(pool, &sql_names.id(&view.name)).await;
            let new = book.get_view(&names.id(&view.name));
            same(text(sql.unwrap()), text(new.unwrap()), &view.name);
        }
        for (_, event) in book.events.iter() {
            let sql = event_store::get_event(pool, &sql_names.id(&event.name)).await;
            let new = book.get_event(&names.id(&event.name));
            same(text(sql.unwrap()), text(new.unwrap()), &event.name);
        }
        for (_, tag) in book.tags.iter() {
            let sql = tag_edit::tag_usage(pool, &sql_names.id(&tag.name)).await;
            let new = book.tag_usage(&names.id(&tag.name));
            same(text(sql.unwrap()), text(new.unwrap()), &tag.name);
        }
        let sql = template_store::list(pool).await.unwrap();
        same(text(sql), text(book.templates()), "templates");
        let sql = template_store::task_choices(pool).await.unwrap();
        same(text(sql), text(book.task_choices()), "tasks to choose");
        let sql = event_store::recurring_tasks(pool).await.unwrap();
        same(text(sql), text(book.recurring_tasks()), "repeating tasks");
        let sql = event_store::old_events(pool, zone, Some(now)).await;
        let new = book.old_event_links(self.moment(now).today());
        same(text(sql.unwrap()), text(new), "old events");
    }

    /// The change with SQL; the answer has handles.
    async fn with_sql(
        &self,
        names: &Names,
        change: &Change,
        token: &str,
        now: i64,
    ) -> Result<String, TaskError> {
        let (pool, zone, at) = (self.pool, self.zone.name(), Some(now));
        let id = |name: &str| names.id(name);
        let check = |completed, complete_subtasks, shown_due| Check {
            completed,
            complete_subtasks,
            shown_due,
            zone,
        };
        Ok(match change {
            Change::Create(new) => {
                let task = with_new_task!(names, new, |task, in_event| {
                    create_in_event(pool, &task, &in_event, at).await?
                });
                sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
                    .bind(task)
                    .fetch_one(pool)
                    .await?
            }
            Change::AddTag(task, tag) => {
                text(tag_store::add_task_tag(pool, &id(task), tag, at).await?)
            }
            Change::RemoveTag(task, tag) => {
                text(tag_store::remove_task_tag(pool, &id(task), &id(tag)).await?)
            }
            Change::Subtask(parent, title) => {
                text(subtask_store::create(pool, &id(parent), title, at).await?)
            }
            Change::SetParent(task, parent) => {
                text(subtask_store::set_parent(pool, &id(task), &id(parent)).await?)
            }
            Change::Pin(view, pinned) => {
                let view = names.view(view);
                pin_store::set_pinned(pool, &view, *pinned).await?;
                // SQL always takes the real time for a new pin.
                let (table, id, was_pinned) = match &view {
                    View::Tag(id) => ("tags", id, self.sql.tags.get(id).unwrap().pinned_at),
                    View::Custom(id) => ("views", id, self.sql.views.get(id).unwrap().pinned_at),
                    View::Event(id) => ("events", id, self.sql.events.get(id).unwrap().pinned_at),
                    _ => return Ok(text(())),
                };
                if *pinned && was_pinned.is_none() {
                    let sql = format!(
                        "UPDATE {table} SET pinned_at = to_timestamp($1) WHERE public_id = $2::uuid"
                    );
                    let sql = sqlx::query(AssertSqlSafe(sql)).bind(now as f64).bind(id);
                    sql.execute(pool).await?;
                }
                text(())
            }
            Change::Check(task, due, subtasks) => {
                let check = check(true, *subtasks, due);
                text(service::set_completed_with(pool, &id(task), &check, at).await?)
            }
            Change::Uncheck(task) => {
                let check = check(false, false, "");
                text(service::set_completed_with(pool, &id(task), &check, at).await?)
            }
            Change::Title(task, title) => {
                text(edit::update_title(pool, &id(task), title, at).await?)
            }
            Change::Description(task, value) => {
                text(edit::update_description(pool, &id(task), value).await?)
            }
            Change::Dates(task, new) => {
                let (task, recur) = (id(task), new.recur());
                text(
                    edit::update_dates(pool, &task, &new.due, &new.start, &recur, new.remind)
                        .await?,
                )
            }
            Change::Actions(task, trigger, raw) => {
                text(action_store::save(pool, &id(task), trigger, raw).await?)
            }
            Change::Phase(task, event, phase) => {
                text(phase_store::set_phase(pool, &id(task), &id(event), phase).await?)
            }
            Change::Delay(task, to) => delay::delay_task(pool, &id(task), to, zone, at).await?,
            Change::StartTimer(task, minutes) => {
                text(timer_store::start(pool, &id(task), minutes, at).await?)
            }
            Change::StopTimer(task) => text(timer_store::stop(pool, &id(task)).await?),
            Change::EndTimers => timer_store::run_due(pool, at).await?.to_string(),
            Change::Delete(task) => {
                let token = delete::delete_task(pool, &id(task)).await?;
                // SQL always takes the real time here.
                sqlx::query(
                    "UPDATE deleted_tasks SET deleted_at = to_timestamp($2) WHERE token = $1::uuid",
                )
                .bind(&token)
                .bind(now as f64)
                .execute(pool)
                .await?;
                token
            }
            Change::Undo(_) => text(delete::undo_delete_task(pool, token, at).await?),
            Change::Purge => delete::purge_expired(pool, at).await?.to_string(),
            Change::Keep(keep) => text(completed::set_keep(pool, keep, at).await?),
            Change::RemoveOld => completed::remove_old(pool, at).await?.to_string(),
            Change::CreateView(view) => {
                let create =
                    async |form: ViewForm<'_>| view_store::create_view(pool, &form, at).await;
                text(view.with(names, create).await?)
            }
            Change::UpdateView(view, new) => {
                let id = id(view);
                let update =
                    async |form: ViewForm<'_>| view_store::update_view(pool, &id, &form).await;
                text(new.with(names, update).await?)
            }
            Change::DeleteView(view) => text(view_store::delete_view(pool, &id(view)).await?),
            Change::CreateEvent(event, template) => {
                let template = id(template);
                let create = async |form: EventForm<'_>| {
                    event_store::create_event_from(pool, &form, Some(&template), at).await
                };
                text(event.with(names, create).await?)
            }
            Change::UpdateEvent(event, new) => {
                let id = id(event);
                let update = async |form: EventForm<'_>| {
                    event_store::update_event(pool, &id, &form, at).await
                };
                text(new.with(names, update).await?)
            }
            Change::DeleteEvent(event) => {
                text(event_store::delete_event_at(pool, &id(event), at).await?)
            }
            Change::DeleteOldEvents(events) => {
                let events: Vec<String> = events.iter().map(|event| id(event)).collect();
                let events = events.join(" ");
                text(event_store::delete_old_events(pool, &events, zone, at).await?)
            }
            Change::SaveTaskTemplate(template, new) => {
                let (id, form) = (id(template), new.form());
                text(template_store::save_task_template(pool, &id, &form, at).await?)
            }
            Change::SaveEventTemplate(template, new) => {
                let id = id(template);
                let save = async |form: EventTemplateForm<'_>| {
                    template_store::save_event_template(pool, &id, &form, at).await
                };
                text(new.with(names, save).await?)
            }
            Change::DeleteTemplate(template) => {
                text(template_store::delete_template(pool, &id(template)).await?)
            }
            Change::UseTemplate(template) => {
                let id = id(template);
                let task = template_store::create_task_from_template(pool, &id, zone, at).await?;
                sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
                    .bind(task)
                    .fetch_one(pool)
                    .await?
            }
            Change::SaveTask(task) => {
                text(template_store::save_task_as_template(pool, &id(task), zone, at).await?)
            }
            Change::SaveEvent(event) => {
                text(template_store::save_event_as_template(pool, &id(event), at).await?)
            }
            Change::RenameTag(tag, new) => text(tag_edit::rename_tag(pool, &id(tag), new).await?),
            Change::DeleteTag(tag, confirmed) => {
                let confirmed: Vec<String> = confirmed.iter().map(|name| id(name)).collect();
                let clock = with_clock(pool, now).await;
                let gone = tag_edit::delete_tag(&clock, &id(tag), &confirmed.join(" ")).await;
                clock.close().await;
                names.all(gone?)
            }
            Change::Remind => {
                let push = RecordingPush::new();
                let report = scheduler::run_once(pool, &with_device().await, &push, at).await?;
                assert_eq!(report.skipped + report.failed, 0);
                sent(&push, report.stale)
            }
            Change::Notify => {
                let push = RecordingPush::new();
                let report = outbox::send_waiting(pool, &with_device().await, &push, at).await?;
                assert_eq!(report.failed, 0);
                sent(&push, report.stale)
            }
        })
    }
}

/// Checks that two long texts are the same, and shows only where they begin to differ.
fn assert_same_text(sql: &str, book: &str, what: &str) {
    let same = sql.chars().zip(book.chars()).take_while(|(a, b)| a == b);
    let same = same.count();
    let near = |text: &str| -> String {
        text.chars()
            .skip(same.saturating_sub(150))
            .take(500)
            .collect()
    };
    assert!(
        sql == book,
        "{what}\nwith SQL: {}\nin the book: {}",
        near(sql),
        near(book)
    );
}

/// An answer as text.
fn text(answer: impl std::fmt::Debug) -> String {
    format!("{answer:?}")
}

/// The change on the book; the answer has handles.
fn with_book(
    book: &mut Book,
    names: &Names,
    change: &Change,
    token: &str,
    now: Moment<'_>,
) -> Result<String, TaskError> {
    let id = |name: &str| names.id(name);
    let at = now.at;
    Ok(match change {
        Change::Create(new) => with_new_task!(names, new, |task, in_event| {
            book.create_task_in_event(&task, &in_event, at)?
        }),
        Change::AddTag(task, tag) => text(book.add_task_tag(&id(task), tag, at)?),
        Change::RemoveTag(task, tag) => text(book.remove_task_tag(&id(task), &id(tag))?),
        Change::Subtask(parent, title) => text(book.create_subtask(&id(parent), title, at)?),
        Change::SetParent(task, parent) => text(book.set_parent(&id(task), &id(parent))?),
        Change::Pin(view, pinned) => text(book.set_pinned(&names.view(view), *pinned, at)?),
        Change::Check(task, due, subtasks) => {
            text(book.check_task(&id(task), due, *subtasks, now)?)
        }
        Change::Uncheck(task) => text(book.uncheck_task(&id(task), now)?),
        Change::Title(task, title) => text(book.update_title(&id(task), title, at)?),
        Change::Description(task, value) => text(book.update_description(&id(task), value)?),
        Change::Dates(task, new) => {
            text(book.update_dates(&id(task), &new.due, &new.start, &new.recur(), new.remind)?)
        }
        Change::Actions(task, trigger, raw) => text(book.save_actions(&id(task), trigger, raw)?),
        Change::Phase(task, event, phase) => text(book.set_phase(&id(task), &id(event), phase)?),
        Change::Delay(task, to) => book.delay_task(&id(task), to, now)?,
        Change::StartTimer(task, minutes) => text(book.start_timer(&id(task), minutes, at)?),
        Change::StopTimer(task) => text(book.stop_timer(&id(task))?),
        Change::EndTimers => book.end_timers(now)?.to_string(),
        Change::Delete(task) => book.delete_task(&id(task), at)?,
        Change::Undo(_) => text(book.undo_delete_task(token, now)?),
        Change::Purge => book.purge_deleted(at).to_string(),
        Change::Keep(keep) => text(book.set_keep_completed(keep, at)?),
        Change::RemoveOld => book.remove_old_completed(at).to_string(),
        Change::CreateView(view) => text(view.with_now(names, |form| book.create_view(&form, at))?),
        Change::UpdateView(view, new) => {
            text(new.with_now(names, |form| book.update_view(&id(view), &form))?)
        }
        Change::DeleteView(view) => text(book.delete_view(&id(view))?),
        Change::CreateEvent(event, template) => {
            let create = |form: EventForm<'_>| book.create_event(&form, &id(template), now);
            text(event.with_now(names, create)?)
        }
        Change::UpdateEvent(event, new) => {
            text(new.with_now(names, |form| book.update_event(&id(event), &form, now))?)
        }
        Change::DeleteEvent(event) => text(book.delete_event(&id(event), now)?),
        Change::DeleteOldEvents(events) => {
            let events: Vec<String> = events.iter().map(|event| id(event)).collect();
            text(book.delete_old_events(&events.join(" "), now)?)
        }
        Change::SaveTaskTemplate(template, new) => {
            text(book.save_task_template(&id(template), &new.form(), at)?)
        }
        Change::SaveEventTemplate(template, new) => {
            let save =
                |form: EventTemplateForm<'_>| book.save_event_template(&id(template), &form, at);
            text(new.with_now(names, save)?)
        }
        Change::DeleteTemplate(template) => text(book.delete_template(&id(template))?),
        Change::UseTemplate(template) => book.create_task_from_template(&id(template), now)?,
        Change::SaveTask(task) => text(book.save_task_as_template(&id(task), now)?),
        Change::SaveEvent(event) => text(book.save_event_as_template(&id(event), at)?),
        Change::RenameTag(tag, new) => text(book.rename_tag(&id(tag), new)?),
        Change::DeleteTag(tag, confirmed) => {
            let confirmed: Vec<String> = confirmed.iter().map(|name| id(name)).collect();
            names.all(book.delete_tag(&id(tag), &confirmed.join(" "), now)?)
        }
        Change::Remind => {
            let taken = book.take_due_reminders(now);
            let (old, new): (Vec<_>, Vec<_>) = taken.iter().partition(|fired| fired.is_stale);
            let payload = |fired: &&Fired| {
                let title = book.title_if_still_due(fired).expect("still due");
                let title = format!("Due: {title}");
                serde_json::json!({"title": title, "time": fired.time.to_string()}).to_string()
            };
            let payloads: Vec<String> = new.iter().map(payload).collect();
            format!("{payloads:?}, too old: {}", old.len())
        }
        Change::Notify => {
            let taken = book.take_notifications(at);
            let (old, new): (Vec<_>, Vec<_>) = taken.into_iter().partition(|(_, stale)| *stale);
            let payload = |(sent, _): (Notification, bool)| {
                serde_json::json!({"title": sent.title, "body": sent.body}).to_string()
            };
            let payloads: Vec<String> = new.into_iter().map(payload).collect();
            format!("{payloads:?}, too old: {}", old.len())
        }
    })
}
