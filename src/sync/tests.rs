//! Tests of the sync (APP010, `design/sync.md`), without a browser: a [`Device`] keeps its
//! records in memory as a browser does in IndexedDB, a [`Server`] is a storage, and the tests
//! carry the requests and answers between them, at times they choose.
//!
//! By subject: [`fields`] (which change wins), [`queue`] (once, in order, lost and late
//! answers), [`merging`] (tags, names, limits, deleting, subtasks and checks on two devices),
//! [`clocks`], [`copies`] (full copies, other data files, restored backups, old files) and
//! [`stored`] (the text of the queue, and changes that can't be read). Long random sequences
//! on several devices are in `src/tasks/book/tests/syncing.rs`; `POST /sync` and the pages of
//! the real router in `src/auth/tests/sync.rs`.

mod clocks;
mod copies;
mod fields;
mod merging;
mod queue;
mod stored;

use std::collections::BTreeMap;

use serde_json::{Value, json};

use super::{Answer, Request, Waiting, copy, copy::Taken, op::Op, server, times};
use crate::{
    clock::SECOND,
    storage::{ReadText, WriteText, file::Storage, memory::Memory},
    tasks::{
        book::{Book, Moment, SYNCED, records::Task, zone::Zone},
        error::TaskError,
    },
};

/// Some seconds after 2026-11-08 12:00:00 UTC, a Sunday.
pub(crate) fn at(seconds: i64) -> i64 {
    (1_794_139_200 + seconds) * SECOND
}

/// Records as text, by table and key.
pub(crate) type Texts = BTreeMap<(&'static str, String), String>;

/// The synced records in a storage.
fn synced(tx: &impl ReadText) -> Texts {
    let mut texts = Texts::new();
    for table in SYNCED {
        for (key, text) in tx.all_texts(table).unwrap() {
            texts.insert((table, key), text);
        }
    }
    texts
}

/// Checks that two copies are equal, and shows only what differs.
pub(crate) fn assert_equal(one: &Texts, other: &Texts, what: &str) {
    let only = |some: &Texts, others: &Texts| -> Vec<String> {
        let differs = some
            .iter()
            .filter(|(place, text)| others.get(*place) != Some(*text));
        differs
            .map(|(place, text)| format!("{place:?} {text}"))
            .collect()
    };
    let (first, second) = (only(one, other), only(other, one));
    assert!(
        first.is_empty() && second.is_empty(),
        "{what}\nonly in the first: {first:#?}\nonly in the second: {second:#?}"
    );
}

/// The server.
pub(crate) struct Server {
    /// Its data.
    pub(crate) storage: Storage,
}

impl Server {
    /// A server without data.
    pub(crate) fn new() -> Self {
        Self {
            storage: Storage::in_memory(),
        }
    }

    /// Another server (with another data file) that has these records.
    async fn with(texts: &Texts) -> Self {
        let server = Self::new();
        let texts = texts.clone();
        let put = move |tx: &mut _| {
            for ((table, key), text) in &texts {
                WriteText::put_text(tx, table, key, text)?;
            }
            Ok::<_, TaskError>(())
        };
        server.storage.write(put).await.unwrap();
        server
    }

    /// Answers a request that arrives at `now`. Both travel as JSON.
    pub(crate) async fn answer(&self, request: &Request, now: i64) -> Answer {
        let request = serde_json::to_string(request).unwrap();
        let request: Request = serde_json::from_str(&request).unwrap();
        let work = move |tx: &mut _| server::receive(tx, request, now);
        let answer = self.storage.write(work).await.unwrap();
        serde_json::from_str(&serde_json::to_string(&answer).unwrap()).unwrap()
    }

    /// Changes the data at `now` as the server's own work does, in the owner's zone.
    pub(crate) async fn change<T: Send + 'static>(
        &self,
        now: i64,
        work: impl FnOnce(&mut Book, Moment<'_>) -> Result<T, TaskError> + Send + 'static,
    ) -> Result<T, TaskError> {
        let work = move |tx: &mut _| {
            let mut book = Book::load(tx)?;
            let zone = book.zone_or_stored(None);
            let moment = Moment {
                at: now,
                calendar: &zone,
            };
            let value = work(&mut book, moment)?;
            times::save(&book, tx, now)?;
            Ok(value)
        };
        self.storage.write(work).await
    }

    /// Its synced records.
    pub(crate) async fn texts(&self) -> Texts {
        let look = |tx: &_| Ok::<_, TaskError>(synced(tx));
        self.storage.read(look).await.unwrap()
    }

    /// Its data.
    pub(crate) async fn book(&self) -> Book {
        let look = |tx: &_| Ok::<_, TaskError>(Book::load(tx)?);
        self.storage.read(look).await.unwrap()
    }

    /// Every record of one table.
    async fn table(&self, table: &'static str) -> BTreeMap<String, String> {
        let look = move |tx: &_| Ok::<_, TaskError>(ReadText::all_texts(tx, table)?);
        let all = self.storage.read(look).await.unwrap();
        all.into_iter().collect()
    }
}

/// A browser with its copy.
pub(crate) struct Device {
    /// What IndexedDB has.
    saved: Texts,
    /// The time zone it is in.
    zone: Zone,
    /// How much its clock is ahead, in seconds.
    pub(crate) ahead: i64,
    /// Nothing was sent yet since its page was opened.
    is_opening: bool,
}

impl Device {
    /// A device without data, in UTC and with the right time.
    pub(crate) fn new() -> Self {
        Self::ahead(0)
    }

    /// A device whose clock is ahead by some seconds.
    pub(crate) fn ahead(seconds: i64) -> Self {
        Self {
            saved: Texts::new(),
            zone: Zone::named("UTC").unwrap(),
            ahead: seconds,
            is_opening: true,
        }
    }

    /// The device in another zone.
    pub(crate) fn in_zone(mut self, zone: &str) -> Self {
        self.zone = Zone::named(zone).unwrap();
        self
    }

    /// The time on its clock.
    fn clock(&self, now: i64) -> i64 {
        now + self.ahead * SECOND
    }

    /// Its records, to read.
    fn memory(&self) -> Memory {
        let mut memory = Memory::default();
        for ((table, key), text) in &self.saved {
            memory.load(table, key.clone(), text.clone());
        }
        memory
    }

    /// Runs `work` in a transaction: without success nothing is saved.
    fn work<T>(
        &mut self,
        work: impl FnOnce(&mut Memory) -> Result<T, TaskError>,
    ) -> Result<T, TaskError> {
        let mut memory = self.memory();
        let value = work(&mut memory)?;
        for (place, text) in memory.into_changes() {
            match text {
                Some(text) => drop(self.saved.insert(place, text)),
                None => drop(self.saved.remove(&place)),
            }
        }
        Ok(value)
    }

    /// Makes the change `op` at the true time `now`, or returns the error code.
    pub(crate) fn run(&mut self, op: Op, now: i64) -> Result<(), &'static str> {
        let zone = self.zone.clone();
        let now = Moment {
            at: self.clock(now),
            calendar: &zone,
        };
        let change = |tx: &mut Memory| {
            copy::change(tx, op.clone(), zone.name(), now, |book, now| {
                op.run(book, now)
            })
        };
        self.work(change).map_err(|e| e.code())
    }

    /// [`Device::run`] for a change that must succeed, as JSON.
    pub(crate) fn done(&mut self, op: Value, now: i64) {
        let what = op.to_string();
        let op: Op = serde_json::from_value(op).unwrap_or_else(|e| panic!("{e}: {what}"));
        self.run(op, now)
            .unwrap_or_else(|code| panic!("{code}: {what}"));
    }

    /// The error code of a change that must fail, as JSON.
    fn refused(&mut self, op: Value, now: i64) -> &'static str {
        let op: Op = serde_json::from_value(op).unwrap();
        self.run(op, now).expect_err("must be refused")
    }

    /// The next request.
    pub(crate) fn ask(&mut self, now: i64) -> Request {
        let (now, zone) = (self.clock(now), self.zone.name().to_owned());
        let is_opening = self.is_opening;
        self.work(|tx| copy::request(tx, now, &zone, is_opening))
            .unwrap()
    }

    /// Takes the answer to `asked` over.
    pub(crate) fn take(&mut self, asked: &Request, answer: Answer, now: i64) -> Taken {
        let (now, zone) = (self.clock(now), self.zone.clone());
        let cursor = asked.cursor.as_ref();
        self.is_opening = false;
        self.work(|tx| copy::receive(tx, cursor, answer, now, &zone))
            .unwrap()
    }

    /// Syncs until nothing waits, as `device::sync` does.
    pub(crate) async fn sync(&mut self, server: &Server, now: i64) {
        for _ in 0..50 {
            let request = self.ask(now);
            let answer = server.answer(&request, now).await;
            match self.take(&request, answer, now) {
                Taken::OtherData => panic!("another data file"),
                Taken::Outdated => continue,
                Taken::Copied(_) if self.waiting().is_empty() => return,
                Taken::Copied(_) => {}
            }
        }
        panic!("it never ends");
    }

    /// What waits in its queue.
    pub(crate) fn waiting(&self) -> Vec<Waiting> {
        let [queue, ..] = copy::DEVICE_TABLES;
        let texts = self.memory().all_texts(queue).unwrap();
        let read = |(_, text): (String, String)| serde_json::from_str(&text).unwrap();
        texts.into_iter().map(read).collect()
    }

    /// What its pages say about the sync.
    pub(crate) fn status(&self) -> copy::Status {
        copy::status(&self.memory()).unwrap()
    }

    /// Its copy: the synced records with its own changes.
    pub(crate) fn texts(&self) -> Texts {
        synced(&self.memory())
    }

    /// Its copy as it was before the changes that wait: what the server had.
    pub(crate) fn originals(&self) -> Texts {
        let mut texts = self.texts();
        let [_, _, base] = copy::DEVICE_TABLES;
        for (place, text) in self.memory().all_texts(base).unwrap() {
            let (table, key) = place.split_once('/').unwrap();
            let table = SYNCED.into_iter().find(|name| *name == table).unwrap();
            match serde_json::from_str::<Option<String>>(&text).unwrap() {
                Some(text) => drop(texts.insert((table, key.to_owned()), text)),
                None => drop(texts.remove(&(table, key.to_owned()))),
            }
        }
        texts
    }

    /// Its data.
    pub(crate) fn book(&self) -> Book {
        Book::load(&self.memory()).unwrap()
    }
}

/// The handle of the only task with this title.
fn task_id(book: &Book, title: &str) -> String {
    let found: Vec<&str> = book
        .tasks
        .iter()
        .filter(|(_, task)| task.title == title)
        .map(|(id, _)| id)
        .collect();
    assert_eq!(found.len(), 1, "tasks called {title}");
    found[0].to_owned()
}

/// The only task with this title.
fn task(book: &Book, title: &str) -> Task {
    book.tasks.get(&task_id(book, title)).unwrap().clone()
}

/// The handle of a tag, view, event or template by its name or text.
fn id_of(book: &Book, name: &str) -> String {
    let tags = book.tags.iter().map(|(id, tag)| (id, &tag.name));
    let views = book.views.iter().map(|(id, view)| (id, &view.name));
    let events = book.events.iter().map(|(id, event)| (id, &event.name));
    let templates = book.task_templates.iter().map(|(id, t)| (id, &t.text));
    let plans = book.event_templates.iter().map(|(id, t)| (id, &t.name));
    let all = tags
        .chain(views)
        .chain(events)
        .chain(templates)
        .chain(plans);
    let found: Vec<&str> = all.filter(|(_, n)| *n == name).map(|(id, _)| id).collect();
    assert_eq!(found.len(), 1, "records called {name}");
    found[0].to_owned()
}

/// The names of the tags of the only task with this title, in the order of the alphabet.
fn tags_on(book: &Book, title: &str) -> Vec<String> {
    let tags = task(book, title).tags.into_iter();
    let mut names: Vec<String> = tags
        .map(|id| book.tags.get(&id).unwrap().name.clone())
        .collect();
    names.sort();
    names
}

/// The titles of all tasks, in the order of the alphabet.
fn titles(book: &Book) -> Vec<String> {
    let mut titles: Vec<String> = book
        .tasks
        .iter()
        .map(|(_, task)| task.title.clone())
        .collect();
    titles.sort();
    titles
}

/// The change that creates a task: the title as typed, with `#` tags.
fn create(title: &str) -> Value {
    create_with(title, json!({}))
}

/// [`create`] with more arguments.
fn create_with(title: &str, more: Value) -> Value {
    let mut call = json!({"title": title, "due_date": "", "start_date": "", "view": "all"});
    let more = more.as_object().unwrap().clone();
    call.as_object_mut().unwrap().extend(more);
    json!({ "CreateTask": call })
}

/// The change of a title.
fn retitle(task: &str, title: &str) -> Value {
    json!({"UpdateTaskTitle": {"task": task, "title": title}})
}

/// The change of a description.
fn describe(task: &str, description: &str) -> Value {
    json!({"UpdateTaskDescription": {"task": task, "description": description}})
}

/// Checking a task that has this due date, or unchecking it.
fn check(task: &str, due: &str, completed: bool) -> Value {
    json!({"SetTaskCompleted": {"task": task, "completed": completed, "view": "all",
        "due_date": due, "complete_subtasks": true}})
}

/// Creating a custom view that shows the tasks with one of the tags.
fn create_view(name: &str, tags: &str) -> Value {
    json!({"CreateView": {"name": name, "match_mode": "any", "tags": tags, "start_from": "",
        "start_to": "", "due_from": "", "due_to": "", "window_basis": "", "window_days": ""}})
}

/// Creating an event that pauses nothing.
fn create_event(name: &str, tags: &str) -> Value {
    json!({"CreateEvent": {"name": name, "start_date": "2026-11-10", "end_date": "2026-11-12",
        "tags": tags, "pauses": "", "template": ""}})
}

/// Creating a task template with only a text.
fn create_template(text: &str) -> Value {
    json!({"SaveTaskTemplate": {"id": "", "text": text, "description": "", "due_offset": "",
        "start_offset": ""}})
}

/// Creating an event template without tasks.
fn create_plan(name: &str, tags: &str) -> Value {
    json!({"SaveEventTemplate": {"id": "", "name": name, "length_days": "", "tags": tags,
        "pauses": "", "tasks": ""}})
}

/// A server and two devices that have the tasks `made` by the first one. All was made in the
/// minute before [`at`]`(0)`.
async fn two_devices(made: &[Value]) -> (Server, Device, Device) {
    let server = Server::new();
    let (mut one, mut two) = (Device::new(), Device::new());
    one.sync(&server, at(-60)).await;
    for op in made {
        one.done(op.clone(), at(-50));
    }
    one.sync(&server, at(-40)).await;
    two.sync(&server, at(-40)).await;
    assert_equal(&one.texts(), &two.texts(), "both have the same");
    (server, one, two)
}

/// Syncs both until they have everything, and checks that all three copies are equal.
async fn settle(server: &Server, one: &mut Device, two: &mut Device, now: i64) -> Book {
    one.sync(server, now).await;
    two.sync(server, now).await;
    one.sync(server, now).await;
    let expected = server.texts().await;
    assert_equal(&one.texts(), &expected, "the first device and the server");
    assert_equal(&two.texts(), &expected, "the second device and the server");
    assert_equal(&one.originals(), &expected, "nothing waits");
    server.book().await
}
