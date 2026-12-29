//! Backup and restore (APP001, APP002): the JSON file of all tasks, tags, views,
//! events and templates, and the routes that make and read it. Server-only.
//!
//! - [`v1`]: the typed records of format version 1 (`design/backup-format.md`).
//! - [`format`]: the envelope check and the reader dispatch per version.
//! - [`instant`]: RFC 3339 instants.
//! - [`export`]: reads the data into a file (APP001).
//! - [`check`]: validates a parsed file with the app's own rules (pure).
//! - [`import`]: replaces the data with a checked file in one transaction (APP002).
//! - [`http`]: the routes `GET /settings/backup.json` and `POST /settings/restore`
//!   (`design/settings.md`).

pub mod book;
pub mod check;
pub mod export;
pub mod format;
pub mod http;
pub mod import;
pub mod instant;
pub mod v1;

pub use http::router;

#[cfg(test)]
mod tests;
