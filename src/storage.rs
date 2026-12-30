//! The storage (APP010, `design/storage.md`): records as JSON under text keys.
//!
//! The app's logic is written once, on [`Read`] and [`Write`], as plain code that never
//! waits. The server runs it in a transaction of [`file::Storage`] (`redb`); a device
//! will run it on a [`memory::Memory`] filled from IndexedDB, and save the
//! [`memory::Change`]s only after it succeeded.

use std::{fmt, marker::PhantomData};

use serde::{Serialize, de::DeserializeOwned};

#[cfg(feature = "ssr")]
pub mod file;
pub mod memory;
#[cfg(all(test, feature = "ssr"))]
mod tests;

/// A failure of the storage. Never contains a key or a value: they can hold task text
/// or the hash of a session token.
#[derive(Debug)]
pub enum StorageError {
    /// A stored record of this table can't be read as what it should be.
    Corrupt(&'static str),
    /// The file exists but is empty.
    Empty,
    /// The file was written by a newer version of the app.
    NewerFormat,
    /// The database or the file system failed.
    Failed(String),
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Corrupt(table) => write!(f, "a record in \"{table}\" can't be read"),
            Self::Empty => write!(
                f,
                "the data file is empty, so its data was lost; restore a copy of the file, or \
                 delete it if this is a new instance"
            ),
            Self::NewerFormat => write!(f, "the data was saved by a newer version of Bocka"),
            Self::Failed(detail) => write!(f, "storage: {detail}"),
        }
    }
}

impl std::error::Error for StorageError {}

/// A table: its name and the type of its records.
pub struct Table<R> {
    name: &'static str,
    record: PhantomData<fn() -> R>,
}

impl<R> Table<R> {
    /// A table called `name`. The name is part of the stored data: never change it.
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            record: PhantomData,
        }
    }

    /// The name of the table.
    pub const fn name(&self) -> &'static str {
        self.name
    }
}

/// Reading JSON text, the part each kind of storage implements. A table nothing was
/// written to is empty, not an error.
pub trait ReadText {
    /// The text under `key`.
    fn get_text(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError>;
    /// Every key with its text, in the order of the keys.
    fn all_texts(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError>;
}

/// Writing JSON text, the part each kind of storage implements.
pub trait WriteText: ReadText {
    /// Adds or replaces the text under `key`.
    fn put_text(&mut self, table: &'static str, key: &str, text: &str) -> Result<(), StorageError>;
    /// Removes `key`; true if it existed.
    fn remove_key(&mut self, table: &'static str, key: &str) -> Result<bool, StorageError>;
}

/// Reading records.
pub trait Read: ReadText {
    /// The record under `key`.
    fn get<R: DeserializeOwned>(
        &self,
        table: &Table<R>,
        key: &str,
    ) -> Result<Option<R>, StorageError> {
        self.get_text(table.name, key)?
            .map(|text| decode(table, &text))
            .transpose()
    }

    /// Every key with its record, in the order of the keys.
    fn all<R: DeserializeOwned>(&self, table: &Table<R>) -> Result<Vec<(String, R)>, StorageError> {
        self.all_texts(table.name)?
            .into_iter()
            .map(|(key, text)| Ok((key, decode(table, &text)?)))
            .collect()
    }
}

impl<T: ReadText + ?Sized> Read for T {}

/// Changing records.
pub trait Write: Read + WriteText {
    /// Adds or replaces the record under `key`.
    fn put<R: Serialize>(
        &mut self,
        table: &Table<R>,
        key: &str,
        record: &R,
    ) -> Result<(), StorageError> {
        // The detail is left out: it could quote the record.
        let text = serde_json::to_string(record).map_err(|_| StorageError::Corrupt(table.name))?;
        self.put_text(table.name, key, &text)
    }

    /// Removes the record under `key`; true if it existed.
    fn remove<R>(&mut self, table: &Table<R>, key: &str) -> Result<bool, StorageError> {
        self.remove_key(table.name, key)
    }

    /// Removes every record, also those that can't be read; returns how many.
    fn clear<R>(&mut self, table: &Table<R>) -> Result<usize, StorageError> {
        let keys = self.all_texts(table.name)?;
        for (key, _) in &keys {
            self.remove_key(table.name, key)?;
        }
        Ok(keys.len())
    }
}

impl<T: WriteText + ?Sized> Write for T {}

/// Reads a record from its text.
fn decode<R: DeserializeOwned>(table: &Table<R>, text: &str) -> Result<R, StorageError> {
    serde_json::from_str(text).map_err(|_| StorageError::Corrupt(table.name))
}
