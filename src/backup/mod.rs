//! Backup and restore (APP001, APP002): the JSON file of all tasks, tags, views,
//! events and templates, and the routes that make and read it. Server-only.
//!
//! - [`v1`]: the typed records of format version 1 (`design/backup-format.md`).
//! - [`format`]: the envelope check and the reader dispatch per version.
//! - [`instant`]: RFC 3339 instants.
//! - [`mod@book`]: makes the file (APP001) and restores a checked one (APP002).
//! - [`check`]: validates a parsed file with the app's own rules (pure).
//! - [`http`]: the routes `GET /settings/backup.json` and `POST /settings/restore`
//!   (`design/settings.md`).

pub mod book;
pub mod check;
pub mod format;
#[cfg(feature = "ssr")]
pub mod http;
pub mod instant;
pub mod v1;

#[cfg(feature = "ssr")]
pub use http::router;

#[cfg(all(test, feature = "ssr"))]
mod tests;
