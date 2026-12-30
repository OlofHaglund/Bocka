//! The device's side: its copy of the tasks, the queue of changes that the server doesn't
//! have yet, and taking over the server's answer (`design/sync.md`).

use serde::{Deserialize, Serialize};

use super::{
    APP_VERSION, Answer, Cursor, MAX_OPS, OPS_BYTES, Request, Waiting,
    op::Op,
    replay::{self, Aliases},
};
use crate::{
    storage::{Read, ReadText, StorageError, Table, Write},
    tasks::{
        book::{Book, Calendar, Moment, SYNCED, TABLES, new_handle, with_seed},
        error::TaskError,
    },
};

/// The waiting changes, by [`queue_key`].
const QUEUE: Table<Waiting> = Table::new("sync_queue");
/// The state of the copy, under [`STATE_KEY`].
const STATE: Table<State> = Table::new("sync_state");
/// The key of the only record of [`STATE`].
const STATE_KEY: &str = "state";
/// The records that waiting changes touched, as they are on the server: `None` for one that
/// it doesn't have. By table and key.
const BASE: Table<Option<String>> = Table::new("sync_base");

/// The tables of a device besides those of the book.
pub const DEVICE_TABLES: [&str; 3] = [QUEUE.name(), STATE.name(), BASE.name()];

/// Most refusals that are kept to be shown.
const MAX_REFUSED: usize = 20;

/// The state of a device's copy.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct State {
    /// The random id of the device.
    device: String,
    /// The number of the last change that was put in the queue.
    last_seq: u64,
    /// The number of the last change that the server handled.
    done: u64,
    /// The data file the copy is from; `None` before the first sync.
    file: Option<String>,
    /// How far the copy goes.
    cursor: Option<Cursor>,
    /// The last successful sync.
    synced_at: Option<i64>,
    /// The codes of refused changes, until the owner has seen them.
    refused: Vec<String>,
}

/// What the pages show about the sync.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Status {
    /// The random id of the device, once it has one.
    pub device: Option<String>,
    /// The number of waiting changes.
    pub waiting: usize,
    /// The last successful sync; `None` before the first.
    pub synced_at: Option<i64>,
    /// The codes of refused changes.
    pub refused: Vec<String>,
    /// There is something to show: the copy, or tasks from before there was a server.
    pub has_copy: bool,
}

/// What came of an answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Taken {
    /// The copy is that of the server, with the waiting changes on top. True if it changed.
    Copied(bool),
    /// The copy moved on since the request: ask again.
    Outdated,
    /// The server has other data than the device. Nothing was changed.
    OtherData,
}

/// The key of a change in the queue: digits, so that the order of the keys is that of the
/// numbers.
fn queue_key(seq: u64) -> String {
    format!("{seq:020}")
}

/// The state, or that of a new device.
fn state(tx: &impl Read) -> Result<State, TaskError> {
    if let Some(state) = tx.get(&STATE, STATE_KEY)? {
        return Ok(state);
    }
    Ok(State {
        device: new_handle("device", "")?,
        last_seq: 0,
        done: 0,
        file: None,
        cursor: None,
        synced_at: None,
        refused: Vec::new(),
    })
}

/// What the pages show about the sync.
pub fn status(tx: &impl Read) -> Result<Status, StorageError> {
    let waiting = tx.all_texts(QUEUE.name())?.len();
    Ok(match tx.get(&STATE, STATE_KEY)? {
        None => Status {
            has_copy: has_data(tx)?,
            ..Status::default()
        },
        Some(state) => Status {
            device: Some(state.device),
            waiting,
            synced_at: state.synced_at,
            refused: state.refused,
            has_copy: state.synced_at.is_some() || has_data(tx)?,
        },
    })
}

/// Forgets the refusals: the owner has seen them.
pub fn forget_refused(tx: &mut impl Write) -> Result<(), StorageError> {
    let Some(mut state) = tx.get(&STATE, STATE_KEY)? else {
        return Ok(());
    };
    state.refused.clear();
    tx.put(&STATE, STATE_KEY, &state)
}

/// Runs a call on the copy and puts it in the queue, or neither if it fails or changes
/// nothing. `zone` is the name of the time zone of the device.
pub fn change<O>(
    tx: &mut impl Write,
    op: Op,
    zone: &str,
    now: Moment<'_>,
    call: impl FnOnce(&mut Book, Moment<'_>) -> Result<O, TaskError>,
) -> Result<O, TaskError> {
    let mut state = state(tx)?;
    let mut book = Book::load(tx)?;
    let seed = new_handle("seed", "")?;
    let (answer, made) = with_seed(&seed, || call(&mut book, now));
    let answer = answer?;
    if book.places().is_empty() {
        return Ok(answer);
    }
    save(tx, &mut book, now.at)?;
    state.last_seq += 1;
    let op = serde_json::to_string(&op).map_err(|_| StorageError::Corrupt(QUEUE.name()))?;
    let waiting = Waiting {
        seq: state.last_seq,
        at: now.at,
        zone: zone.to_owned(),
        seed,
        made,
        op,
    };
    tx.put(&QUEUE, &queue_key(waiting.seq), &waiting)?;
    tx.put(&STATE, STATE_KEY, &state)?;
    Ok(answer)
}

/// Saves the book over the copy, and keeps the original of each record that is touched for
/// the first time.
fn save(tx: &mut impl Write, book: &mut Book, at: i64) -> Result<(), StorageError> {
    // The server sends them.
    book.take_notifications(at);
    for (table, key) in book.places() {
        let place = format!("{table}/{key}");
        if SYNCED.contains(&table) && tx.get(&BASE, &place)?.is_none() {
            let original = tx.get_text(table, &key)?;
            tx.put(&BASE, &place, &original)?;
        }
    }
    book.save(tx)?;
    book.forget_changes();
    Ok(())
}

/// The next request to the server. `zone` is sent when the page has just opened, and with
/// changes.
pub fn request(
    tx: &mut impl Write,
    now: i64,
    zone: &str,
    is_opening: bool,
) -> Result<Request, TaskError> {
    let state = state(tx)?;
    if tx.get(&STATE, STATE_KEY)?.is_none() {
        tx.put(&STATE, STATE_KEY, &state)?;
    }
    let mut ops = Vec::new();
    let mut bytes = 0;
    // Before the first sync nothing is sent: these may be the tasks of another place.
    if state.file.is_some() {
        for (_, waiting) in tx.all(&QUEUE)? {
            bytes += waiting.op.len();
            if ops.len() == MAX_OPS || (bytes > OPS_BYTES && !ops.is_empty()) {
                break;
            }
            ops.push(waiting);
        }
    }
    Ok(Request {
        version: APP_VERSION.to_owned(),
        device: state.device,
        file: state.file,
        cursor: state.cursor,
        done: state.done,
        now,
        zone: (is_opening || !ops.is_empty()).then(|| zone.to_owned()),
        ops,
    })
}

/// True when the device holds anything that the owner made.
fn has_data(tx: &impl ReadText) -> Result<bool, StorageError> {
    for table in TABLES {
        // The settings alone are not worth a question.
        if table != "settings" && !tx.all_texts(table)?.is_empty() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Takes over the answer to a request with the cursor `asked`: the copy becomes that of the
/// server, with the changes on top that still wait.
pub fn receive(
    tx: &mut impl Write,
    asked: Option<&Cursor>,
    answer: Answer,
    now: i64,
    calendar: &dyn Calendar,
) -> Result<Taken, TaskError> {
    let mut state = state(tx)?;
    let is_other = match &state.file {
        Some(file) => *file != answer.file,
        None => has_data(tx)?,
    };
    if is_other {
        return Ok(Taken::OtherData);
    }
    // A server with an older copy of its file has a lower number, and sends everything.
    if state.cursor.as_ref() != asked || (!answer.full && answer.done < state.done) {
        return Ok(Taken::Outdated);
    }
    let mut is_changed = false;
    // Nothing new leaves the copy as it is, with the waiting changes in it.
    if answer.full || !answer.records.is_empty() || answer.done > state.done {
        let before = texts(tx)?;
        put_back_originals(tx)?;
        if answer.full {
            for table in TABLES {
                for (key, _) in tx.all_texts(table)? {
                    tx.remove_key(table, &key)?;
                }
            }
        }
        for record in answer.records {
            // A table this version doesn't know is left out.
            let Some(table) = SYNCED.into_iter().find(|table| *table == record.table) else {
                continue;
            };
            match record.text {
                Some(text) => tx.put_text(table, &record.key, &text)?,
                None => drop(tx.remove_key(table, &record.key)?),
            }
        }
        make_again(tx, answer.done, answer.aliases, calendar)?;
        // Mostly these are the changes of this device, which it shows already. Drawing the
        // lists again would only take the focus away.
        is_changed = before != texts(tx)?;
    }
    let codes = answer.refused.into_iter().map(|refused| refused.code);
    state.refused.extend(codes);
    state.refused.truncate(MAX_REFUSED);
    state.file = Some(answer.file);
    state.cursor = answer.cursor;
    state.done = answer.done;
    state.last_seq = state.last_seq.max(answer.done);
    state.synced_at = Some(now);
    tx.put(&STATE, STATE_KEY, &state)?;
    Ok(Taken::Copied(is_changed))
}

/// Everything the pages show, to compare.
fn texts(tx: &impl ReadText) -> Result<Vec<Vec<(String, String)>>, StorageError> {
    SYNCED
        .into_iter()
        .map(|table| tx.all_texts(table))
        .collect()
}

/// Undoes the waiting changes: the records are again as the server had them.
fn put_back_originals(tx: &mut impl Write) -> Result<(), StorageError> {
    for (place, original) in tx.all(&BASE)? {
        let known = SYNCED
            .into_iter()
            .find_map(|table| Some((table, place.strip_prefix(table)?.strip_prefix('/')?)));
        if let Some((table, key)) = known {
            match original {
                Some(text) => tx.put_text(table, key, &text)?,
                None => drop(tx.remove_key(table, key)?),
            }
        }
    }
    tx.clear(&BASE).map(drop)
}

/// Removes the changes up to the number `done` from the queue and makes the others again.
/// One that fails now stays in the queue: the server decides.
fn make_again(
    tx: &mut impl Write,
    done: u64,
    mut aliases: Aliases,
    calendar: &dyn Calendar,
) -> Result<(), TaskError> {
    let mut book = Book::load(tx)?;
    let from_server = aliases.clone();
    for (key, mut waiting) in tx.all(&QUEUE)? {
        if waiting.seq <= done {
            tx.remove(&QUEUE, &key)?;
            continue;
        }
        // The server forgets these handles once it knows that this was saved.
        let op = replay::with_aliases(&waiting.op, &from_server);
        if op != waiting.op {
            waiting.op = op;
            tx.put(&QUEUE, &key, &waiting)?;
        }
        let Some(op) = replay::read(&waiting, &aliases) else {
            continue;
        };
        let at = waiting.at;
        let now = Moment { at, calendar };
        let known = aliases.len();
        match replay::run(&mut book, &waiting, op, &mut aliases, now) {
            Ok(()) => save(tx, &mut book, at)?,
            Err(_) => {
                aliases.truncate(known);
                book = Book::load(tx)?;
            }
        }
    }
    Ok(())
}
