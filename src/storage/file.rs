//! The server's storage: one `redb` file. Each call of [`Storage::write`] is one
//! transaction, saved completely or not at all.

use std::{path::Path, sync::Arc};

use redb::{
    Builder, ConcurrencyMode, Database, ReadTransaction, ReadableDatabase, ReadableTable,
    TableDefinition, TableError, WriteTransaction,
};

use serde::{Deserialize, Serialize};

use super::{Read, ReadText, StorageError, Table, Write, WriteText};
use crate::{clock, tasks::book::SYNCED};

/// The version of the stored data. A later version of the app converts older data when it
/// opens the file, and refuses newer data.
const FORMAT: u32 = 1;

/// Facts about the file itself; the format version is under [`FORMAT_KEY`].
const META: Table<u32> = Table::new("meta");

/// The key of the format version in [`META`].
const FORMAT_KEY: &str = "format";

/// The random id of the file, under [`FILE_KEY`]. A device compares it with that of the file
/// its copy is from (`design/sync.md`).
const FILE: Table<String> = Table::new("file");

/// The key of the only record of [`FILE`].
const FILE_KEY: &str = "id";

/// The latest change of each synced record, also of a removed one, by [`version_key`].
const VERSIONS: Table<Version> = Table::new("versions");

/// The state of the counting of changes, under [`COUNT_KEY`].
const COUNT: Table<Count> = Table::new("changes");

/// The key of the only record of [`COUNT`].
const COUNT_KEY: &str = "count";

/// The latest change of a record.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Version {
    /// The number of the transaction that changed it.
    number: u64,
    /// When it was removed.
    removed_at: Option<i64>,
}

/// The state of the counting of changes.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Count {
    /// The number of the last transaction that changed a synced record.
    last: u64,
    /// The highest number that was forgotten: a device that has less needs everything.
    forgotten: u64,
}

/// The key of a record in [`VERSIONS`].
fn version_key(table: &str, key: &str) -> String {
    format!("{table}/{key}")
}

/// 16 random bytes as text.
fn random_id() -> Result<String, StorageError> {
    let mut bytes = [0; 16];
    crate::random::fill(&mut bytes).map_err(StorageError::Failed)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Memory for caching the file. The library's default is 1 GiB.
const CACHE_BYTES: usize = 32 * 1024 * 1024;

/// The open file. Cheap to clone; all clones share it.
#[derive(Clone)]
pub struct Storage {
    database: Arc<Database>,
    /// A random id of this opening of the file. The numbers of the changes only mean
    /// something within it: the file may have been replaced by an older copy before.
    run: Arc<str>,
}

impl std::fmt::Debug for Storage {
    /// Shows nothing of what is stored.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Storage")
    }
}

impl Storage {
    /// Opens the file; creates it when there is none, and says so in the log. An empty file is
    /// refused: a new instance has no file yet, so its data was lost (APP010-A5). Another
    /// process may have the file open too. Blocks: for the start only.
    pub fn open(path: &Path) -> Result<Self, StorageError> {
        if !create_private(path).map_err(failed)? {
            return Self::open_existing(path);
        }
        leptos::logging::warn!("no data file found: a new, empty one was created");
        Self::open_file(path)
    }

    /// Opens the file, and fails when there is none: for `bocka reset-password`, which has
    /// nothing to do then. Otherwise like [`Storage::open`].
    pub fn open_existing(path: &Path) -> Result<Self, StorageError> {
        if std::fs::metadata(path).map_err(failed)?.len() == 0 {
            return Err(StorageError::Empty);
        }
        Self::open_file(path)
    }

    /// Opens a file that exists; an empty one becomes a new storage.
    fn open_file(path: &Path) -> Result<Self, StorageError> {
        let database = builder()
            .set_concurrency_mode(ConcurrencyMode::MultiWriter)
            .create(path)
            .map_err(failed)?;
        Self::prepare(database)
    }

    /// An empty storage that lives in memory, for tests.
    #[cfg(test)]
    pub(crate) fn in_memory() -> Self {
        let backend = redb::backends::InMemoryBackend::new();
        let database = builder().create_with_backend(backend).expect("in memory");
        Self::prepare(database).expect("in memory")
    }

    /// Checks the format version, and writes it to a new file.
    fn prepare(database: Database) -> Result<Self, StorageError> {
        let storage = Self {
            database: Arc::new(database),
            run: random_id()?.into(),
        };
        storage.write_now(|tx| {
            match tx.get(&META, FORMAT_KEY)? {
                None => tx.put(&META, FORMAT_KEY, &FORMAT)?,
                Some(FORMAT) => {}
                Some(version) if version > FORMAT => return Err(StorageError::NewerFormat),
                Some(_) => return Err(StorageError::Corrupt(META.name())),
            }
            if tx.get(&FILE, FILE_KEY)?.is_none() {
                tx.put(&FILE, FILE_KEY, &random_id()?)?;
            }
            Ok::<_, StorageError>(())
        })?;
        Ok(storage)
    }

    /// Runs `work` on the data as it is now; changes made meanwhile are not seen.
    pub async fn read<T, E>(
        &self,
        work: impl FnOnce(&Reading) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<StorageError> + Send + 'static,
    {
        let storage = self.clone();
        blocking(move || {
            let tx = storage.database.begin_read().map_err(failed)?;
            work(&Reading(tx))
        })
        .await
    }

    /// Runs `work` and saves everything it changed, or nothing if it returns an error or
    /// panics. One at a time: a second call waits, so `work` can check and then change
    /// without anything happening in between. Work that wrote nothing costs no write to the
    /// disk.
    pub async fn write<T, E>(
        &self,
        work: impl FnOnce(&mut Writing) -> Result<T, E> + Send + 'static,
    ) -> Result<T, E>
    where
        T: Send + 'static,
        E: From<StorageError> + Send + 'static,
    {
        let storage = self.clone();
        blocking(move || storage.write_now(work)).await
    }

    /// [`Storage::write`] on the current thread.
    fn write_now<T, E: From<StorageError>>(
        &self,
        work: impl FnOnce(&mut Writing) -> Result<T, E>,
    ) -> Result<T, E> {
        let mut tx = Writing {
            tx: self.database.begin_write().map_err(failed)?,
            has_changes: false,
            number: None,
            run: self.run.clone(),
        };
        // Leaving early drops the transaction, which undoes it.
        let value = work(&mut tx)?;
        if tx.has_changes {
            tx.tx.commit().map_err(failed)?;
        }
        Ok(value)
    }
}

/// The settings shared by the file and the tests' storage.
fn builder() -> Builder {
    let mut builder = Builder::new();
    builder.set_cache_size(CACHE_BYTES);
    // Without this a damaged file opens without a complaint and gives altered data. Reads
    // the whole file, which is small.
    builder.set_check_integrity_on_open(true);
    builder
}

/// Creates the file, readable and writable for its owner only: it holds the tasks and the
/// password hash. False if there is a file already, which is not changed.
fn create_private(path: &Path) -> std::io::Result<bool> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    match options.open(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(error) => Err(error),
    }
}

/// Runs blocking work on a thread where waiting for the disk stops nobody else.
async fn blocking<T, E>(work: impl FnOnce() -> Result<T, E> + Send + 'static) -> Result<T, E>
where
    T: Send + 'static,
    E: From<StorageError> + Send + 'static,
{
    match tokio::task::spawn_blocking(work).await {
        Ok(result) => result,
        // A bug in `work`; the panic itself is in the log.
        Err(_) => Err(StorageError::Failed("the work stopped unexpectedly".into()).into()),
    }
}

/// An error of the library or the file system.
fn failed(error: impl std::fmt::Display) -> StorageError {
    StorageError::Failed(error.to_string())
}

/// The library's name for a table.
fn definition(name: &'static str) -> TableDefinition<'static, &'static str, &'static str> {
    TableDefinition::new(name)
}

/// The text under `key` in an open table.
fn get(
    table: &impl ReadableTable<&'static str, &'static str>,
    key: &str,
) -> Result<Option<String>, StorageError> {
    let found = table.get(key).map_err(failed)?;
    Ok(found.map(|text| text.value().to_owned()))
}

/// Every key and text in an open table.
fn all(
    table: &impl ReadableTable<&'static str, &'static str>,
) -> Result<Vec<(String, String)>, StorageError> {
    let rows = table.iter().map_err(failed)?;
    rows.map(|row| {
        let (key, text) = row.map_err(failed)?;
        Ok((key.value().to_owned(), text.value().to_owned()))
    })
    .collect()
}

/// An open transaction that only reads.
pub struct Reading(ReadTransaction);

impl Reading {
    /// Opens a table; `None` if nothing was ever written to it.
    fn table(
        &self,
        name: &'static str,
    ) -> Result<Option<redb::ReadOnlyTable<&'static str, &'static str>>, StorageError> {
        match self.0.open_table(definition(name)) {
            Ok(table) => Ok(Some(table)),
            Err(TableError::TableDoesNotExist(_)) => Ok(None),
            Err(error) => Err(failed(error)),
        }
    }
}

impl ReadText for Reading {
    fn get_text(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError> {
        self.table(table)?.map_or(Ok(None), |t| get(&t, key))
    }

    fn all_texts(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError> {
        self.table(table)?.map_or(Ok(Vec::new()), |t| all(&t))
    }
}

/// An open transaction that reads and writes, and sees its own changes.
pub struct Writing {
    /// The transaction of the library.
    tx: WriteTransaction,
    /// Something was written, so there is something to save.
    has_changes: bool,
    /// The number of this transaction, once it changed a synced record.
    number: Option<u64>,
    /// [`Storage::run`].
    run: Arc<str>,
}

/// What changed in the synced records.
pub struct Changes {
    /// The number of the last change.
    pub number: u64,
    /// These are all records, because it is not known what the device lacks.
    pub is_full: bool,
    /// The table, the key and the text of each record; `None` if it was removed.
    pub records: Vec<(&'static str, String, Option<String>)>,
}

impl Writing {
    /// The id of this opening of the file.
    pub fn run(&self) -> &str {
        &self.run
    }

    /// The id of the file.
    pub fn file(&self) -> Result<String, StorageError> {
        self.get(&FILE, FILE_KEY)?
            .ok_or(StorageError::Corrupt(FILE.name()))
    }

    /// The synced records that changed after the change `after`, those of this transaction
    /// included; all of them without `after`, or when too much was forgotten.
    pub fn changes(&self, after: Option<u64>) -> Result<Changes, StorageError> {
        let count = self.get(&COUNT, COUNT_KEY)?.unwrap_or_default();
        let known = after.filter(|after| (count.forgotten..=count.last).contains(after));
        let mut records = Vec::new();
        let versions = match known {
            Some(after) if after == count.last => Vec::new(),
            Some(_) => self.all(&VERSIONS)?,
            None => Vec::new(),
        };
        for table in SYNCED {
            let Some(after) = known else {
                let all = self.all_texts(table)?.into_iter();
                records.extend(all.map(|(key, text)| (table, key, Some(text))));
                continue;
            };
            let changed = versions
                .iter()
                .filter(|(_, version)| version.number > after);
            let keys =
                changed.filter_map(|(place, _)| place.strip_prefix(table)?.strip_prefix('/'));
            for key in keys {
                records.push((table, key.to_owned(), self.get_text(table, key)?));
            }
        }
        Ok(Changes {
            number: count.last,
            is_full: known.is_none(),
            records,
        })
    }

    /// Forgets the records that were removed before the time `before`.
    pub fn forget_removed(&mut self, before: i64) -> Result<(), StorageError> {
        let mut count = self.get(&COUNT, COUNT_KEY)?.unwrap_or_default();
        let mut has_forgotten = false;
        for (place, version) in self.all(&VERSIONS)? {
            if version.removed_at.is_some_and(|at| at < before) {
                self.remove(&VERSIONS, &place)?;
                count.forgotten = count.forgotten.max(version.number);
                has_forgotten = true;
            }
        }
        if has_forgotten {
            self.put(&COUNT, COUNT_KEY, &count)?;
        }
        Ok(())
    }

    /// Notes that a record changed, if the devices have a copy of it.
    fn note(
        &mut self,
        table: &'static str,
        key: &str,
        is_removed: bool,
    ) -> Result<(), StorageError> {
        if !SYNCED.contains(&table) {
            return Ok(());
        }
        let number = match self.number {
            Some(number) => number,
            None => {
                let mut count = self.get(&COUNT, COUNT_KEY)?.unwrap_or_default();
                count.last += 1;
                self.put(&COUNT, COUNT_KEY, &count)?;
                *self.number.insert(count.last)
            }
        };
        let version = Version {
            number,
            removed_at: is_removed.then(clock::now),
        };
        self.put(&VERSIONS, &version_key(table, key), &version)
    }
}

impl ReadText for Writing {
    fn get_text(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError> {
        get(&self.tx.open_table(definition(table)).map_err(failed)?, key)
    }

    fn all_texts(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError> {
        all(&self.tx.open_table(definition(table)).map_err(failed)?)
    }
}

impl WriteText for Writing {
    fn put_text(&mut self, table: &'static str, key: &str, text: &str) -> Result<(), StorageError> {
        let is_changed = {
            let mut table = self.tx.open_table(definition(table)).map_err(failed)?;
            let old = table.insert(key, text).map_err(failed)?;
            old.is_none_or(|old| old.value() != text)
        };
        self.has_changes = true;
        if is_changed {
            self.note(table, key, false)?;
        }
        Ok(())
    }

    fn remove_key(&mut self, table: &'static str, key: &str) -> Result<bool, StorageError> {
        let removed = {
            let mut table = self.tx.open_table(definition(table)).map_err(failed)?;
            table.remove(key).map_err(failed)?.is_some()
        };
        self.has_changes |= removed;
        if removed {
            self.note(table, key, true)?;
        }
        Ok(removed)
    }
}
