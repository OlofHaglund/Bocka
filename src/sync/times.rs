//! When each field was last changed, so the latest change wins (`design/sync.md` "Which
//! change wins"). Only the server needs it.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::op::field;
use crate::{
    storage::{Read, StorageError, Table, Write},
    tasks::book::{
        Book,
        records::{CustomView, Event, Tag, Task},
    },
};

/// The times of the fields of each record, by handle. A field without one was not changed
/// since the record was created, or since the version of the app that began to count.
const FIELD_TIMES: Table<BTreeMap<String, i64>> = Table::new("field_times");

/// When the field of a record was last changed.
pub fn changed_at(tx: &impl Read, id: &str, field: &str) -> Result<Option<i64>, StorageError> {
    let times = tx.get(&FIELD_TIMES, id)?;
    Ok(times.and_then(|times| times.get(field).copied()))
}

/// Forgets all times: every record was replaced.
pub fn clear(tx: &mut impl Write) -> Result<(), StorageError> {
    tx.clear(&FIELD_TIMES).map(drop)
}

/// Saves the book, and `at` as the time of every field that changed.
pub fn save(book: &Book, tx: &mut impl Write, at: i64) -> Result<(), StorageError> {
    for (id, before, now) in book.tasks.touched() {
        note(tx, id, before, now, at, task_fields)?;
    }
    for (id, before, now) in book.tags.touched() {
        let fields = |a: &_, b: &_| pinned_fields(a, b, |tag: &mut Tag| tag.pinned_at.take());
        note(tx, id, before, now, at, fields)?;
    }
    for (id, before, now) in book.views.touched() {
        let fields =
            |a: &_, b: &_| pinned_fields(a, b, |view: &mut CustomView| view.pinned_at.take());
        note(tx, id, before, now, at, fields)?;
    }
    for (id, before, now) in book.events.touched() {
        let fields = |a: &_, b: &_| pinned_fields(a, b, |event: &mut Event| event.pinned_at.take());
        note(tx, id, before, now, at, fields)?;
    }
    for (id, before, now) in book.task_templates.touched() {
        note(tx, id, before, now, at, all_fields)?;
    }
    for (id, before, now) in book.event_templates.touched() {
        note(tx, id, before, now, at, all_fields)?;
    }
    for (id, before, now) in book.settings.touched() {
        // The first change is one of the defaults.
        let before = Some(before.cloned().unwrap_or_default());
        note(tx, id, before.as_ref(), now, at, |a, b| {
            let is_changed = a.keep_completed != b.keep_completed;
            is_changed.then(|| field::KEEP.into()).into_iter().collect()
        })?;
    }
    book.save(tx)
}

/// Stores `at` for the `fields` in which `before` and `now` differ.
fn note<R>(
    tx: &mut impl Write,
    id: &str,
    before: Option<&R>,
    now: Option<&R>,
    at: i64,
    fields: impl Fn(&R, &R) -> Vec<String>,
) -> Result<(), StorageError> {
    let (before, now) = match (before, now) {
        (Some(before), Some(now)) => (before, now),
        (Some(_), None) => return tx.remove(&FIELD_TIMES, id).map(drop),
        (None, _) => return Ok(()),
    };
    let changed = fields(before, now);
    if changed.is_empty() {
        return Ok(());
    }
    let mut times = tx.get(&FIELD_TIMES, id)?.unwrap_or_default();
    times.extend(changed.into_iter().map(|field| (field, at)));
    tx.put(&FIELD_TIMES, id, &times)
}

/// The fields in which two states of a task differ.
fn task_fields(a: &Task, b: &Task) -> Vec<String> {
    let dates = |task: &Task| (task.due, task.start, task.remind_at, task.repeat.clone());
    let done = |task: &Task| (task.completed_at, task.last_completed_at);
    let single = [
        (field::TITLE, a.title != b.title),
        (field::DESCRIPTION, a.description != b.description),
        (field::DATES, dates(a) != dates(b)),
        (field::DONE, done(a) != done(b)),
        (field::PLACE, a.position != b.position),
        (field::PARENT, a.parent != b.parent),
        (field::ACTIONS, a.actions != b.actions),
        (field::TIMER_ACTIONS, a.timer_actions != b.timer_actions),
        (field::TIMER, a.timer != b.timer),
    ];
    let single = single.into_iter().filter(|(_, differs)| *differs);
    let tags = |task: &Task| task.tags.iter().cloned().collect::<BTreeSet<_>>();
    let events: BTreeSet<&String> = a.phases.keys().chain(b.phases.keys()).collect();
    let phases = events
        .into_iter()
        .filter(|event| a.phases.get(*event) != b.phases.get(*event));
    single
        .map(|(field, _)| field.to_owned())
        .chain(
            tags(a)
                .symmetric_difference(&tags(b))
                .map(|t| field::tag(t)),
        )
        .chain(phases.map(|event| field::phase(event)))
        .collect()
}

/// One field for the whole record.
fn all_fields<R: Serialize>(a: &R, b: &R) -> Vec<String> {
    // Equal records have equal text; a failure counts as a difference.
    let text = |record: &R| serde_json::to_string(record).ok();
    let is_equal = text(a).is_some() && text(a) == text(b);
    (!is_equal).then(|| field::ALL.into()).into_iter().collect()
}

/// The pin, which `take` removes from a record, and everything else.
fn pinned_fields<R: Clone + Serialize>(
    a: &R,
    b: &R,
    take: impl Fn(&mut R) -> Option<i64>,
) -> Vec<String> {
    let (mut a, mut b) = (a.clone(), b.clone());
    let is_moved = take(&mut a) != take(&mut b);
    let pin = is_moved.then(|| field::PIN.to_owned());
    pin.into_iter().chain(all_fields(&a, &b)).collect()
}
