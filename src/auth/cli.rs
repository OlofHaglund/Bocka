//! Command-line administration (AU008): reset a forgotten password.
//!
//! Reachable only through the server binary (`bocka reset-password`), never
//! through a route or server function.

use super::{error::AuthError, instance, session};
use crate::{clock, reminders, storage::file::Storage};

/// What a reset did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetOutcome {
    /// Number of sessions that were deleted.
    pub sessions_ended: usize,
}

/// Clears the password hash and deletes every session and push subscription (TK006-A2) in
/// one transaction. Tasks, tags and views are untouched. Harmless when no password is set.
pub async fn reset_password(storage: &Storage) -> Result<ResetOutcome, AuthError> {
    storage
        .write(|tx| {
            instance::clear_hash(tx)?;
            let sessions_ended = session::delete_all(tx, None, clock::now())?;
            reminders::store::delete_all(tx)?;
            Ok(ResetOutcome { sessions_ended })
        })
        .await
}

/// The text the command prints: the number of sessions ended and the warning
/// that `/setup` is open until the owner completes it. Contains no
/// configuration values.
pub fn report(outcome: &ResetOutcome) -> String {
    format!(
        "Password cleared. Sessions ended: {}.\n\
         WARNING: /setup is now open to anyone who can reach this instance, and\n\
         whoever completes it sees all existing data. Open /setup now and choose a\n\
         new password (or remove the public route until you have).",
        outcome.sessions_ended
    )
}
