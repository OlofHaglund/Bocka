//! The data of tasks, tags, views, events and templates, and what can be done with it
//! (`design/storage.md` "The book").
//!
//! A [`Book`] holds all records in memory. The rules are plain code on it, the same for the
//! server and the devices. [`read`] and [`change`] load it in a transaction of the storage;
//! [`change`] saves the records that changed, and only if the work succeeded.

use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

use serde::{Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use super::{
    error::TaskError,
    validation::{CalDate, RemindAt, parse_handle},
};
#[cfg(feature = "ssr")]
use crate::storage::file::Storage;
use crate::storage::{Read, StorageError, Table, Write};
use records::{
    CustomView, DELETED_TASKS, DeletedTask, EVENT_TEMPLATES, EVENTS, Event, EventTemplate,
    NOTIFICATIONS, Notification, SETTINGS, SETTINGS_ID, Settings, TAGS, TASK_TEMPLATES, TASKS, Tag,
    Task, TaskTemplate, VIEWS,
};

pub mod actions;
pub mod check;
pub mod completed;
pub mod create;
pub mod delete;
pub mod edit;
pub mod events;
pub mod list;
mod order;
pub mod pins;
pub mod records;
pub mod reminders;
pub mod subtasks;
pub mod tag_edit;
pub mod tags;
pub mod templates;
#[cfg(test)]
mod tests;
pub mod timers;
pub mod titles;
pub mod views;
#[cfg(feature = "ssr")]
pub mod zone;

/// The records of one table, by handle, with a note of which ones changed.
#[derive(Clone)]
pub struct Records<R: 'static> {
    /// Where they are stored.
    table: &'static Table<R>,
    /// The records as they are now.
    rows: BTreeMap<String, R>,
    /// Added, changed and removed records as they were before; `None` for an added one.
    before: BTreeMap<String, Option<R>>,
}

impl<R: Clone + Serialize + DeserializeOwned> Records<R> {
    /// No records, whatever is stored.
    fn empty(table: &'static Table<R>) -> Self {
        Self {
            table,
            rows: BTreeMap::new(),
            before: BTreeMap::new(),
        }
    }

    /// Loads every record.
    fn load(tx: &impl Read, table: &'static Table<R>) -> Result<Self, StorageError> {
        Ok(Self {
            table,
            rows: tx.all(table)?.into_iter().collect(),
            before: BTreeMap::new(),
        })
    }

    /// Writes what changed.
    fn save(&self, tx: &mut impl Write) -> Result<(), StorageError> {
        for id in self.before.keys() {
            match self.rows.get(id) {
                Some(row) => tx.put(self.table, id, row)?,
                None => {
                    tx.remove(self.table, id)?;
                }
            }
        }
        Ok(())
    }

    /// The record `id`.
    pub fn get(&self, id: &str) -> Option<&R> {
        self.rows.get(id)
    }

    /// The record `id`, to change it.
    pub fn get_mut(&mut self, id: &str) -> Option<&mut R> {
        self.note(id);
        self.rows.get_mut(id)
    }

    /// Adds or replaces the record `id`.
    pub fn insert(&mut self, id: &str, row: R) {
        self.note(id);
        self.rows.insert(id.to_owned(), row);
    }

    /// Removes the record `id`.
    pub fn remove(&mut self, id: &str) -> Option<R> {
        self.note(id);
        self.rows.remove(id)
    }

    /// Remembers the record `id` as it is, before its first change.
    fn note(&mut self, id: &str) {
        if !self.before.contains_key(id) {
            let row = self.rows.get(id).cloned();
            self.before.insert(id.to_owned(), row);
        }
    }

    /// What was touched since the last save: the handle, the record before, and as it is now.
    #[cfg(feature = "ssr")]
    pub(crate) fn touched(&self) -> impl Iterator<Item = (&str, Option<&R>, Option<&R>)> {
        let now = |id: &String| self.rows.get(id);
        self.before
            .iter()
            .map(move |(id, before)| (id.as_str(), before.as_ref(), now(id)))
    }

    /// The places of the touched records in the storage.
    fn places(&self) -> impl Iterator<Item = (&'static str, String)> {
        let table = self.table.name();
        self.before.keys().map(move |id| (table, id.clone()))
    }

    /// Every handle and record, in the order of the handles.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &R)> {
        self.rows.iter().map(|(id, row)| (id.as_str(), row))
    }

    /// The number of records.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// True without any record.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// All tasks, tags, views, events and templates. After an error of a change it must be thrown away: the
/// change may be half done.
#[derive(Clone)]
pub struct Book {
    /// The tasks.
    pub tasks: Records<Task>,
    /// The tags.
    pub tags: Records<Tag>,
    /// The custom views.
    pub views: Records<CustomView>,
    /// The events.
    pub events: Records<Event>,
    /// The task templates.
    pub task_templates: Records<TaskTemplate>,
    /// The event templates.
    pub event_templates: Records<EventTemplate>,
    /// Deleted tasks that can still be brought back, by undo token.
    pub deleted_tasks: Records<DeletedTask>,
    /// Notifications of actions that wait to be sent, by the handle of their task.
    pub notifications: Records<Notification>,
    /// The settings: one record, [`SETTINGS_ID`].
    pub(crate) settings: Records<Settings>,
    /// Changes of another device are being added (`design/sync.md`): the limits are doubled,
    /// those per minute don't count, and a name that is taken gets a number.
    pub(crate) is_merging: bool,
    /// While merging: the handles that existing tags would have got as new ones, each with the
    /// handle of the tag.
    pub(crate) tag_aliases: Vec<(String, String)>,
}

/// The names of all tables.
pub const TABLES: [&str; 9] = [
    TASKS.name(),
    TAGS.name(),
    VIEWS.name(),
    EVENTS.name(),
    TASK_TEMPLATES.name(),
    EVENT_TEMPLATES.name(),
    DELETED_TASKS.name(),
    NOTIFICATIONS.name(),
    SETTINGS.name(),
];

/// The tables that every device has a copy of.
pub const SYNCED: [&str; 8] = [
    TASKS.name(),
    TAGS.name(),
    VIEWS.name(),
    EVENTS.name(),
    TASK_TEMPLATES.name(),
    EVENT_TEMPLATES.name(),
    DELETED_TASKS.name(),
    SETTINGS.name(),
];

impl Book {
    /// A book without anything, to fill from a backup.
    pub(crate) fn empty() -> Self {
        Self {
            tasks: Records::empty(&TASKS),
            tags: Records::empty(&TAGS),
            views: Records::empty(&VIEWS),
            events: Records::empty(&EVENTS),
            task_templates: Records::empty(&TASK_TEMPLATES),
            event_templates: Records::empty(&EVENT_TEMPLATES),
            deleted_tasks: Records::empty(&DELETED_TASKS),
            notifications: Records::empty(&NOTIFICATIONS),
            settings: Records::empty(&SETTINGS),
            is_merging: false,
            tag_aliases: Vec::new(),
        }
    }

    /// Loads everything. A record that can't be read is an error: leaving it out would
    /// look like lost data.
    pub fn load(tx: &impl Read) -> Result<Self, StorageError> {
        Ok(Self {
            tasks: Records::load(tx, &TASKS)?,
            tags: Records::load(tx, &TAGS)?,
            views: Records::load(tx, &VIEWS)?,
            events: Records::load(tx, &EVENTS)?,
            task_templates: Records::load(tx, &TASK_TEMPLATES)?,
            event_templates: Records::load(tx, &EVENT_TEMPLATES)?,
            deleted_tasks: Records::load(tx, &DELETED_TASKS)?,
            notifications: Records::load(tx, &NOTIFICATIONS)?,
            settings: Records::load(tx, &SETTINGS)?,
            is_merging: false,
            tag_aliases: Vec::new(),
        })
    }

    /// Writes the records that changed.
    pub fn save(&self, tx: &mut impl Write) -> Result<(), StorageError> {
        self.tasks.save(tx)?;
        self.tags.save(tx)?;
        self.views.save(tx)?;
        self.events.save(tx)?;
        self.task_templates.save(tx)?;
        self.event_templates.save(tx)?;
        self.deleted_tasks.save(tx)?;
        self.notifications.save(tx)?;
        self.settings.save(tx)
    }

    /// The places of all records touched since the last save.
    pub(crate) fn places(&self) -> Vec<(&'static str, String)> {
        self.tasks
            .places()
            .chain(self.tags.places())
            .chain(self.views.places())
            .chain(self.events.places())
            .chain(self.task_templates.places())
            .chain(self.event_templates.places())
            .chain(self.deleted_tasks.places())
            .chain(self.notifications.places())
            .chain(self.settings.places())
            .collect()
    }

    /// Counts what was saved as unchanged again, to go on with the same book.
    pub(crate) fn forget_changes(&mut self) {
        self.tasks.before.clear();
        self.tags.before.clear();
        self.views.before.clear();
        self.events.before.clear();
        self.task_templates.before.clear();
        self.event_templates.before.clear();
        self.deleted_tasks.before.clear();
        self.notifications.before.clear();
        self.settings.before.clear();
    }

    /// How many of `count` records count towards a limit.
    pub(crate) fn counted(&self, count: usize) -> usize {
        if self.is_merging { count / 2 } else { count }
    }

    /// The settings, or their defaults.
    pub fn settings(&self) -> Settings {
        self.settings.get(SETTINGS_ID).cloned().unwrap_or_default()
    }

    /// Changes the settings.
    pub fn set_settings(&mut self, settings: Settings) {
        self.settings.insert(SETTINGS_ID, settings);
    }

    /// The task named by a handle from a request; malformed and unknown handles are
    /// [`TaskError::Gone`] alike. Returns the handle as stored.
    pub fn find_task(&self, handle: &str) -> Result<String, TaskError> {
        parse_handle(handle)
            .filter(|id| self.tasks.get(id).is_some())
            .ok_or_else(|| {
                leptos::logging::warn!("task gone");
                TaskError::Gone
            })
    }

    /// True when the task has one of the event's tags or one of their sub tags.
    pub fn is_in_event(&self, task: &Task, event: &Event) -> bool {
        let tags = self.with_sub_tags(&event.tags);
        task.tags.iter().any(|tag| tags.contains(tag))
    }
}

/// Runs `work` on the data as it is now.
#[cfg(feature = "ssr")]
pub async fn read<T: Send + 'static>(
    storage: &Storage,
    work: impl FnOnce(&Book) -> Result<T, TaskError> + Send + 'static,
) -> Result<T, TaskError> {
    storage.read(|tx| work(&Book::load(tx)?)).await
}

/// Runs `work` and saves everything it changed, or nothing if it returns an error. One at a
/// time, so limits and unique names hold.
#[cfg(feature = "ssr")]
pub async fn change<T: Send + 'static>(
    storage: &Storage,
    work: impl FnOnce(&mut Book) -> Result<T, TaskError> + Send + 'static,
) -> Result<T, TaskError> {
    storage
        .write(|tx| {
            let mut book = Book::load(tx)?;
            let value = work(&mut book)?;
            crate::sync::times::save(&book, tx, crate::clock::now())?;
            Ok(value)
        })
        .await
}

/// Which day a moment falls on where the owner is. The server asks its time zone data
/// ([`zone::Zone`]); a device will ask the browser.
pub trait Calendar {
    /// The day of the moment `at` ([`crate::clock`]).
    fn day(&self, at: i64) -> CalDate;

    /// The moment it is `time` on `day`. A time that the clocks skip is as long after the
    /// skipped hour's start; one that comes twice is the second.
    fn moment(&self, day: CalDate, time: RemindAt) -> i64;
}

/// The moment something happens, and the calendar that says which day it is.
#[derive(Clone, Copy)]
pub struct Moment<'a> {
    /// The time ([`crate::clock`]).
    pub at: i64,
    /// The owner's calendar.
    pub calendar: &'a dyn Calendar,
}

impl Moment<'_> {
    /// The owner's day now.
    pub fn today(&self) -> CalDate {
        self.calendar.day(self.at)
    }

    /// True when the moment `at` is on the owner's day now.
    pub fn is_today(&self, at: i64) -> bool {
        self.calendar.day(at) == self.today()
    }
}

thread_local! {
    /// The handles made while a call runs in [`with_seed`].
    static SEED: RefCell<Option<Seed>> = const { RefCell::new(None) };
}

/// What new handles are made from.
struct Seed {
    /// A random text.
    text: String,
    /// How many were made for each kind and name.
    counts: BTreeMap<String, u32>,
    /// All that were made.
    made: Vec<String>,
}

/// Runs `work`, whose new handles depend only on `seed` and on what they are for. So a change
/// made again on the server gives its records the handles they have on the device
/// (`design/sync.md` "The queue"). Also returns the handles that were made.
pub(crate) fn with_seed<T>(seed: &str, work: impl FnOnce() -> T) -> (T, Vec<String>) {
    /// Ends it, also after a panic.
    struct End;
    impl Drop for End {
        fn drop(&mut self) {
            SEED.set(None);
        }
    }
    SEED.set(Some(Seed {
        text: seed.to_owned(),
        counts: BTreeMap::new(),
        made: Vec::new(),
    }));
    let _end = End;
    let value = work();
    let made = SEED.take().map(|seed| seed.made).unwrap_or_default();
    (value, made)
}

/// The next 16 bytes for the seed, if there is one.
fn seeded_bytes(kind: &str, name: &str) -> Option<[u8; 16]> {
    SEED.with_borrow_mut(|seed| {
        let seed = seed.as_mut()?;
        let purpose = format!("{kind}\0{name}");
        let count = seed.counts.entry(purpose.clone()).or_default();
        *count += 1;
        let hash = Sha256::digest(format!("{}\0{purpose}\0{count}", seed.text));
        hash[..16].try_into().ok()
    })
}

/// A new handle for a record of this `kind` and `name`: a UUID (version 4) with 122 random
/// bits, or those of the seed ([`with_seed`]).
pub(crate) fn new_handle(kind: &str, name: &str) -> Result<String, TaskError> {
    let mut bytes = [0u8; 16];
    match seeded_bytes(kind, name) {
        Some(seeded) => bytes = seeded,
        None => crate::random::fill(&mut bytes)
            .map_err(|e| TaskError::Internal(format!("randomness: {e}")))?,
    }
    bytes[6] = bytes[6] & 0x0f | 0x40;
    bytes[8] = bytes[8] & 0x3f | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    let handle = format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    );
    SEED.with_borrow_mut(|seed| {
        if let Some(seed) = seed {
            seed.made.push(handle.clone());
        }
    });
    Ok(handle)
}

/// `now`, or the next moment that none of `taken` has. Lists are sorted by the time of
/// creation, so records made in one go need times of their own to keep their order.
fn free_moment(now: i64, taken: impl Iterator<Item = i64>) -> i64 {
    let taken: BTreeSet<i64> = taken.filter(|&at| at >= now).collect();
    let mut at = now;
    while taken.contains(&at) {
        at += 1;
    }
    at
}
