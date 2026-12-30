//! Keeping the devices and the server alike (APP010, `design/sync.md`).
//!
//! A device makes every change on its own copy and puts the call in a queue ([`copy`]). It
//! sends the queue to `POST /sync` ([`http`]), where the same calls are made again
//! ([`replay`], [`server`]), and gets the records that changed. Everything except the way
//! there is plain code on the storage traits, for the server, the browser and the tests.

use serde::{Deserialize, Serialize};

pub mod copy;
#[cfg(feature = "ssr")]
pub mod http;
pub mod op;
pub mod replay;
#[cfg(feature = "ssr")]
pub mod server;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(feature = "ssr")]
pub mod times;

/// Most waiting changes in one request.
pub const MAX_OPS: usize = 100;
/// Largest request, in bytes.
pub const REQUEST_LIMIT_BYTES: usize = 1024 * 1024;
/// How much of a request the waiting changes may fill, before the rest waits for the next
/// one. Their text can become twice as long inside the request.
pub const OPS_BYTES: usize = REQUEST_LIMIT_BYTES / 4;

/// The version of the app. Only equal versions sync: they agree on the records.
pub const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A change that waits on a device. Stored there, also over an update of the app: only add
/// optional fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// Its number on the device; each is higher than the one before.
    pub seq: u64,
    /// When it was made, by the clock of the device ([`crate::clock`]).
    pub at: i64,
    /// The name of the time zone it was made in.
    pub zone: String,
    /// What the handles of its new records are made from.
    pub seed: String,
    /// The handles it made on the device.
    #[serde(default)]
    pub made: Vec<String>,
    /// The call, an [`op::Op`] as JSON. Kept as text: a change that can't be read must not
    /// stop the others.
    pub op: String,
}

/// How far a device has the server's changes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// The run of the server that counted; another run counts anew.
    pub run: String,
    /// The number of the last change.
    pub number: u64,
}

/// What a device sends.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Request {
    /// The version of the app on the device.
    pub version: String,
    /// The device's own random id.
    pub device: String,
    /// The data file the device's copy comes from; none before the first sync.
    pub file: Option<String>,
    /// What the device has; none to get everything.
    pub cursor: Option<Cursor>,
    /// The number of the last change that the device knows was handled.
    pub done: u64,
    /// The time on the device's clock.
    pub now: i64,
    /// The time zone the owner is in, sent when a page opens and with changes.
    pub zone: Option<String>,
    /// The waiting changes, the oldest first.
    pub ops: Vec<Waiting>,
}

/// A record as it is on the server.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    /// Its table.
    pub table: String,
    /// Its key.
    pub key: String,
    /// Its text, or `None` if it was removed.
    pub text: Option<String>,
}

/// A change that the rules did not allow.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Refused {
    /// Its number.
    pub seq: u64,
    /// The code of the error.
    pub code: String,
}

/// What the server answers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Answer {
    /// The id of the server's data file. If it is not the one of the request, nothing was
    /// done and the rest is empty.
    pub file: String,
    /// What the device has with these records.
    pub cursor: Option<Cursor>,
    /// The records are all there are.
    pub full: bool,
    /// The records that changed.
    pub records: Vec<Record>,
    /// The number of the last change that was handled.
    pub done: u64,
    /// Those of them that were refused.
    pub refused: Vec<Refused>,
    /// Handles the device gave to tags that the server had already, each with the server's.
    pub aliases: Vec<(String, String)>,
}

/// What a device is told instead of an [`Answer`] without a valid session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoSession {
    /// The session was ended from elsewhere, so the device must delete its copy.
    pub ended: bool,
}
