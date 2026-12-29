//! The same data with and without SQL: a [`Change`] is made on both, and both must give the
//! same answer or error and have the same data afterwards. New records get other handles, so
//! those are compared by title or name.

use std::collections::{BTreeMap, BTreeSet};

use sqlx::{AssertSqlSafe, PgPool};

use super::{
    super::{
        super::{
            action_store, completed, delay, delete, edit,
            error::TaskError,
            list, phase_store, pin_store,
            recurrence::RecurFields,
            service::{self, Check, InEvent, NewTask, create_in_event},
            subtask_store, tag_store,
            tags::{ancestor_names, name_key},
            timer_store,
            views::View,
        },
        Book, Moment,
        records::{CreatedBy, CustomView, Event, Task, TitleChange},
        zone::Zone,
    },
    book_of, mirror, moment,
};
use crate::{clock::SECOND, storage::memory::Memory};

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

/// A change. Tasks, tags, views and events are named by title or name; a name that doesn't
/// exist is sent as it is, which is a malformed handle.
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
    fn recur(&self) -> RecurFields<'_> {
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

/// The handles of a book by title or name, and the other way around. Of several tasks with
/// the same title the oldest has it alone; the others are called `title (2)` and so on.
pub struct Names {
    ids: BTreeMap<String, String>,
    names: BTreeMap<String, String>,
    /// The names of the tasks, in the order of the alphabet.
    pub tasks: Vec<String>,
}

impl Names {
    /// The names in `book`.
    pub fn of(book: &Book) -> Self {
        let mut tasks: Vec<_> = book.tasks.iter().collect();
        tasks.sort_by_key(|(_, task)| task.created_at);
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        let tasks: Vec<(&str, String)> = tasks
            .into_iter()
            .map(|(id, task)| {
                let count = count.entry(&task.title).or_default();
                *count += 1;
                match count {
                    1 => (id, task.title.clone()),
                    _ => (id, format!("{} ({count})", task.title)),
                }
            })
            .collect();
        let tags = book.tags.iter().map(|(id, tag)| (id, tag.name.clone()));
        let views = book.views.iter().map(|(id, view)| (id, view.name.clone()));
        let events = book
            .events
            .iter()
            .map(|(id, event)| (id, event.name.clone()));
        let others = tags.chain(views).chain(events);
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
    let view = |(_, view): (_, &CustomView)| format!("{} {}", view.name, view.pinned_at.is_some());
    out.extend(book.views.iter().map(view));
    let event = |(_, event): (_, &Event)| {
        let (pinned, paused) = (event.pinned_at.is_some(), named(&event.paused));
        format!("{} {pinned} {paused:?}", event.name)
    };
    out.extend(book.events.iter().map(event));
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
    for (id, _) in book.notifications.iter() {
        has_task(&id.to_owned());
    }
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
    })
}
