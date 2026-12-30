//! The server's side: makes the waiting changes of a device and collects what changed
//! (`design/sync.md`).

use std::panic::{AssertUnwindSafe, catch_unwind};

use leptos::logging::{log, warn};
use serde::{Deserialize, Serialize};

use super::{
    Answer, Cursor, MAX_OPS, Record, Refused, Request, Waiting,
    op::Op,
    replay::{self, Aliases},
    times,
};
use crate::{
    auth::session,
    clock::{DAY, MINUTE, SECOND},
    storage::{Read, StorageError, Table, Write, file::Writing},
    tasks::{
        book::{Book, Moment, zone::Zone},
        error::TaskError,
        validation::parse_handle,
    },
};

/// The devices that sync, by their random id.
const DEVICES: Table<Device> = Table::new("devices");
/// When the last backup was restored, under [`RESTORED_KEY`].
const RESTORED: Table<i64> = Table::new("restored");
/// The key of the only record of [`RESTORED`].
const RESTORED_KEY: &str = "at";

/// The difference between two clocks that is not corrected.
const CLOCK_TOLERANCE: i64 = 5 * SECOND;
/// The oldest time a change can have: older ones count as this old.
const OLDEST: i64 = 365 * DAY;
/// A device that didn't sync for this long is forgotten. No session lasts that long.
const FORGET_DEVICE: i64 = 2 * 365 * DAY;
/// Most devices that are remembered; the one that was away longest makes room.
const MAX_DEVICES: usize = 100;
/// How long removed records are remembered.
const REMEMBER_REMOVED: i64 = 90 * DAY;
/// The time of the last contact is saved when it is this old, to not write at every contact.
const CONTACT_INTERVAL: i64 = 10 * MINUTE;
/// The code of a change made before a backup was restored.
const BEFORE_RESTORE: &str = "sync_restored";
/// The code of a change that can't be read.
const UNREADABLE: &str = "sync_unreadable";

/// What the server knows of a device.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Device {
    /// The number of the last change that was handled.
    done: u64,
    /// The time of that change, by the server's clock.
    last_at: i64,
    /// The last contact.
    synced_at: i64,
    /// The key of its session. The settings show the device while that lives.
    session: String,
    /// Handles the device gave to tags that exist under another one, with that one and the
    /// number of the change, until the device knows them.
    aliases: Vec<(String, String, u64)>,
}

/// How a waiting change ended.
enum Outcome {
    /// It was made.
    Done,
    /// Its field has a later change.
    Older,
    /// The rules refused it, with this code.
    Refused(&'static str),
}

/// Handles one request of the session with the key `session`. An error undoes all of it, and the device sends it again.
pub fn receive(
    tx: &mut Writing,
    request: Request,
    session: &str,
    now: i64,
) -> Result<Answer, TaskError> {
    let file = tx.file()?;
    let known: Option<Device> = tx.get(&DEVICES, &request.device)?;
    let is_new = known.is_none();
    let mut device = known.unwrap_or_default();
    if request.file.as_ref().is_some_and(|theirs| *theirs != file) {
        warn!("sync stopped: the device's copy is of another data file");
        return Ok(Answer {
            file,
            ..Answer::default()
        });
    }
    let count = device.aliases.len();
    device.aliases.retain(|(_, _, seq)| *seq > request.done);
    let mut has_news = is_new
        || device.session != session
        || device.aliases.len() != count
        || device.synced_at < now - CONTACT_INTERVAL
        || device.synced_at > now;
    let mut refused = Vec::new();
    let news = request.ops.iter().filter(|w| w.seq > device.done).count();
    if news > 0 || request.zone.is_some() {
        has_news |= news > 0;
        refused = make_changes(tx, &request, &mut device, now)?;
    }
    if is_new {
        make_room(tx)?;
    }
    if has_news {
        device.synced_at = now;
        device.session = session.to_owned();
        tx.put(&DEVICES, &request.device, &device)?;
    }
    let run = tx.run().to_owned();
    let after = request.cursor.filter(|cursor| cursor.run == run);
    let changes = tx.changes(after.map(|cursor| cursor.number))?;
    let record = |(table, key, text): (&str, String, Option<String>)| Record {
        table: table.to_owned(),
        key,
        text,
    };
    let aliases = device.aliases.into_iter();
    Ok(Answer {
        file,
        cursor: Some(Cursor {
            run,
            number: changes.number,
        }),
        full: changes.is_full,
        records: changes.records.into_iter().map(record).collect(),
        done: device.done,
        refused,
        aliases: aliases.map(|(theirs, ours, _)| (theirs, ours)).collect(),
    })
}

/// Forgets the devices that were away longest, so that there is room for a new one.
fn make_room(tx: &mut Writing) -> Result<(), StorageError> {
    let mut devices = tx.all(&DEVICES)?;
    devices.sort_by_key(|(_, device)| std::cmp::Reverse(device.synced_at));
    for (id, _) in devices.iter().skip(MAX_DEVICES - 1) {
        tx.remove(&DEVICES, id)?;
    }
    Ok(())
}

/// Makes the changes of the request that were not made before, each saved by itself, and
/// remembers the time zone. Returns the refused ones.
fn make_changes(
    tx: &mut Writing,
    request: &Request,
    device: &mut Device,
    now: i64,
) -> Result<Vec<Refused>, TaskError> {
    let restored_at = tx.get(&RESTORED, RESTORED_KEY)?;
    // Compared at the moment the request arrives, so its way here counts as difference too.
    // A small one is left alone: then the device already has the records as they are here.
    let clock_error = Some(now.saturating_sub(request.now));
    let clock_error = clock_error.filter(|error| error.saturating_abs() > CLOCK_TOLERANCE);
    let clock_error = clock_error.unwrap_or(0);
    if clock_error.saturating_abs() > MINUTE && !request.ops.is_empty() {
        warn!(
            "sync: the clock of the device differs by {} minutes",
            clock_error / MINUTE
        );
    }
    let mut book = Book::load(tx)?;
    let mut aliases: Aliases = device
        .aliases
        .iter()
        .map(|(theirs, ours, _)| (theirs.clone(), ours.clone()))
        .collect();
    let (mut made, mut older, mut refused) = (0, 0, Vec::new());
    for waiting in request.ops.iter().take(MAX_OPS) {
        if waiting.seq <= device.done {
            continue;
        }
        let at = waiting.at.saturating_add(clock_error);
        let at = at.max(now - OLDEST).max(device.last_at).min(now);
        let known = aliases.len();
        let outcome = if restored_at.is_some_and(|restored| at <= restored) {
            Outcome::Refused(BEFORE_RESTORE)
        } else {
            make(tx, &mut book, waiting, &mut aliases, at)?
        };
        let new = aliases[known..].iter().cloned();
        let new = new.map(|(theirs, ours)| (theirs, ours, waiting.seq));
        device.aliases.extend(new);
        device.done = waiting.seq;
        device.last_at = at;
        match outcome {
            Outcome::Done => made += 1,
            Outcome::Older => older += 1,
            Outcome::Refused(code) => {
                warn!("sync: change refused: code={code}");
                refused.push(Refused {
                    seq: waiting.seq,
                    code: code.to_owned(),
                });
            }
        }
    }
    if let Some(zone) = request.zone.as_deref().and_then(Zone::named)
        && book.settings().time_zone.as_deref() != Some(zone.name())
    {
        book.remember_zone(zone.name());
        times::save(&book, tx, now)?;
    }
    if !request.ops.is_empty() {
        log!("sync: made={made} older={older} refused={}", refused.len());
    }
    Ok(refused)
}

/// Makes one change and saves it. Without success the book is as it was. An error is one of
/// the storage.
fn make(
    tx: &mut Writing,
    book: &mut Book,
    waiting: &Waiting,
    aliases: &mut Aliases,
    at: i64,
) -> Result<Outcome, TaskError> {
    let Some(op) = replay::read(waiting, aliases) else {
        return Ok(Outcome::Refused(UNREADABLE));
    };
    if let Some((id, field)) = op.field(book)
        && times::changed_at(tx, &id, &field)?.is_some_and(|changed| changed > at)
    {
        return Ok(Outcome::Older);
    }
    let zone = Zone::named(&waiting.zone);
    let zone = book.zone_or_stored(zone);
    let now = Moment {
        at,
        calendar: &zone,
    };
    if let Some(later) = later_opposite(tx, book, &op, at)?
        && let Some(task) = book.tasks.get_mut(&later)
    {
        task.parent = None;
    }
    let known = aliases.len();
    // A bug in a rule must not make the device send the same change for ever.
    let run = AssertUnwindSafe(|| replay::run(book, waiting, op, aliases, now));
    let code = match catch_unwind(run) {
        Ok(Ok(())) => {
            times::save(book, tx, at)?;
            book.forget_changes();
            return Ok(Outcome::Done);
        }
        Ok(Err(e)) => {
            if let TaskError::Internal(detail) = &e {
                warn!("sync: internal error: {detail}");
            }
            e.code()
        }
        Err(_) => "server",
    };
    aliases.truncate(known);
    *book = Book::load(tx)?;
    Ok(Outcome::Refused(code))
}

/// When `op` makes A a subtask of B while B became one of A later than `at`: the handle of B,
/// whose change is undone (owner decision).
fn later_opposite(
    tx: &Writing,
    book: &Book,
    op: &Op,
    at: i64,
) -> Result<Option<String>, StorageError> {
    let Op::SetTaskParent(call) = op else {
        return Ok(None);
    };
    let (Some(child), Some(parent)) = (parse_handle(&call.task), parse_handle(&call.parent)) else {
        return Ok(None);
    };
    let has_opposite = book
        .tasks
        .get(&parent)
        .is_some_and(|task| task.parent.as_ref() == Some(&child));
    let is_later = has_opposite
        && times::changed_at(tx, &parent, super::op::field::PARENT)?.is_some_and(|t| t > at);
    Ok(is_later.then_some(parent))
}

/// To be called when a backup was restored: the waiting changes from before it are refused.
pub fn note_restore(tx: &mut Writing, now: i64) -> Result<(), StorageError> {
    times::clear(tx)?;
    tx.put(&RESTORED, RESTORED_KEY, &now)
}

/// Forgets removed records and devices after a long time.
pub fn cleanup(tx: &mut Writing, now: i64) -> Result<(), StorageError> {
    tx.forget_removed(now - REMEMBER_REMOVED)?;
    for (id, device) in tx.all(&DEVICES)? {
        if device.synced_at < now - FORGET_DEVICE {
            tx.remove(&DEVICES, &id)?;
        }
    }
    Ok(())
}

/// When each device that is logged in synced last, the latest first, with its id.
pub fn devices(tx: &impl Read, now: i64) -> Result<Vec<(String, i64)>, StorageError> {
    let mut devices = Vec::new();
    for (id, device) in tx.all(&DEVICES)? {
        if session::is_live_key(tx, &device.session, now)? {
            devices.push((id, device.synced_at));
        }
    }
    devices.sort_by_key(|(_, synced_at)| std::cmp::Reverse(*synced_at));
    Ok(devices)
}
