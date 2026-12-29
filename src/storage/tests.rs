//! Tests of the storage (APP010, `design/storage.md`), written from the design. They need
//! no database server.
//!
//! This file holds the shared helpers. Tests by subject: [`contract`] (what every kind of
//! storage does the same), [`memory`] (the list of changes), [`transactions`] (all or
//! nothing, one at a time), [`files`] (reopening, two openers, files that are refused) and
//! [`errors`] (errors don't quote what is stored).
//!
//! Tests that need a certain order between threads use channels with a time limit
//! ([`wait`]), so that a bug fails the test instead of stopping the whole run.

mod contract;
mod errors;
mod files;
mod memory;
mod transactions;

use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicU32, Ordering},
        mpsc::Receiver,
    },
    time::Duration,
};

use serde::{Deserialize, Serialize};

use super::{Read, ReadText, StorageError, Table, Write, WriteText, file::Storage, memory::Memory};

/// A record with a text and a number, like the app's records.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Note {
    title: String,
    count: u32,
}

/// The table most tests use.
const NOTES: Table<Note> = Table::new("notes");
/// A table of counters.
const COUNTERS: Table<u32> = Table::new("counters");

/// A note with a title and the count 1.
fn note(title: &str) -> Note {
    Note {
        title: title.to_owned(),
        count: 1,
    }
}

/// Saves one note in a transaction of its own.
async fn save(storage: &Storage, key: &'static str, title: &'static str) {
    storage
        .write(move |tx| tx.put(&NOTES, key, &note(title)))
        .await
        .unwrap();
}

/// The keys and titles of all saved notes.
async fn titles(storage: &Storage) -> Vec<(String, String)> {
    let notes = storage.read(|tx| tx.all(&NOTES)).await.unwrap();
    notes.into_iter().map(|(key, n)| (key, n.title)).collect()
}

/// What [`titles`] gives for these keys and titles.
fn expected(notes: &[(&str, &str)]) -> Vec<(String, String)> {
    let owned = |(key, title): &(&str, &str)| ((*key).to_owned(), (*title).to_owned());
    notes.iter().map(owned).collect()
}

/// Adds 1 to the counter `key` by reading and then writing it, in one transaction.
async fn add_one(storage: &Storage, key: &'static str) {
    storage
        .write(move |tx| {
            let count = tx.get(&COUNTERS, key)?.unwrap_or(0);
            tx.put(&COUNTERS, key, &(count + 1))
        })
        .await
        .unwrap();
}

/// The value of the counter `key`.
async fn count(storage: &Storage, key: &'static str) -> Option<u32> {
    storage
        .read(move |tx| tx.get(&COUNTERS, key))
        .await
        .unwrap()
}

/// Waits for a signal from another thread, at most ten seconds.
fn wait(signal: &Receiver<()>) {
    signal
        .recv_timeout(Duration::from_secs(10))
        .expect("the other side should have given its signal");
}

/// A folder of its own for a test, removed at the end of the test.
struct TempFolder(PathBuf);

impl TempFolder {
    /// Creates the folder.
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let folder = std::env::temp_dir().join(format!(
            "bocka-storage-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&folder).unwrap();
        Self(folder)
    }

    /// The path of the storage file, which doesn't exist at first.
    fn file(&self) -> PathBuf {
        self.0.join("bocka.redb")
    }
}

impl Drop for TempFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
