//! The envelope of the backup file and the dispatch to a reader per version
//! (`design/backup-format.md`, stability rules 1 to 4).
//!
//! [`parse`] turns the bytes of an uploaded file into the current version's typed
//! records. To add version 2, add a `v2` module, a branch in [`parse`] and a
//! converter from [`v1::Backup`] to the newer type; older files then still restore.

use serde_json::Value;

use super::v1;
use crate::tasks::error::TaskError;

/// The value of the `format` field.
pub const FORMAT: &str = "bocka-backup";
/// The version this app writes.
pub const VERSION: u32 = 1;

/// Why a file was refused. Carries a code for `?error=` and a position for the log
/// (a list and index such as `tasks[17]`, never content).
#[derive(Debug)]
pub struct BackupError {
    /// The code shown through `tasks::messages`.
    pub code: &'static str,
    /// Where it happened, for the log; empty when it is the file as a whole.
    pub at: String,
}

impl BackupError {
    /// An error of the file as a whole.
    pub fn file(code: &'static str) -> Self {
        Self {
            code,
            at: String::new(),
        }
    }

    /// An error in record `index` of `list`.
    pub fn record(code: &'static str, list: &str, index: usize) -> Self {
        Self {
            code,
            at: format!("{list}[{index}]"),
        }
    }

    /// An error of an app rule (`title_long`, `date_range`, ...) in a record.
    pub fn rule(err: impl Into<TaskError>, list: &str, index: usize) -> Self {
        Self::record(err.into().code(), list, index)
    }

    /// A message for the server log: the position and the code, nothing else.
    pub fn describe(&self) -> String {
        if self.at.is_empty() {
            self.code.to_owned()
        } else {
            format!("{} {}", self.at, self.code)
        }
    }
}

/// Reads and checks the envelope, then the records of the file's version.
///
/// Order: the bytes must be UTF-8 JSON with an object at the top (`backup_json`;
/// serde's recursion limit of 128 levels applies), `format` must be
/// [`FORMAT`] (`backup_format`), `version` an integer from 1 to [`VERSION`]
/// (`backup_version`), and the records must have the right JSON types
/// (`backup_values`). Unknown fields are ignored.
pub fn parse(bytes: &[u8]) -> Result<v1::Backup, BackupError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|_| BackupError::file("backup_json"))?;
    let Some(top) = value.as_object() else {
        return Err(BackupError::file("backup_json"));
    };
    if top.get("format").and_then(Value::as_str) != Some(FORMAT) {
        return Err(BackupError::file("backup_format"));
    }
    match top.get("version").and_then(Value::as_u64) {
        Some(1) => parse_v1(value),
        _ => Err(BackupError::file("backup_version")),
    }
}

/// Reads the records of a version 1 file.
fn parse_v1(value: Value) -> Result<v1::Backup, BackupError> {
    serde_json::from_value(value).map_err(|_| BackupError::file("backup_values"))
}
