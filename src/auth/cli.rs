//! Command-line administration (AU008): reset a forgotten password.
//!
//! Reachable only through the server binary (`bocka reset-password`), never
//! through a route or server function.

use sqlx::PgPool;

use super::{error::AuthError, instance, session};

/// What a reset did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResetOutcome {
    /// Number of sessions that were deleted.
    pub sessions_ended: u64,
}

/// Clears the password hash and deletes every session and push subscription in one
/// transaction.
/// Tasks, tags and views are untouched. Harmless when no password is set.
pub async fn reset_password(pool: &PgPool) -> Result<ResetOutcome, AuthError> {
    let mut tx = pool.begin().await?;
    instance::clear_hash(&mut tx).await?;
    let sessions_ended = session::delete_all(&mut tx).await?;
    // Push subscriptions go too (TK006-A2); their count is logged by the store.
    crate::reminders::store::delete_all(&mut tx).await?;
    tx.commit().await?;
    Ok(ResetOutcome { sessions_ended })
}

/// The text the command prints: the number of sessions ended and the warning
/// that `/setup` is open until the owner completes it (GAP-61). Contains no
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
