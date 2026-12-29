//! The owner's password hash in the storage. No record means that the instance is not set
//! up yet (AU006).

use serde::{Deserialize, Serialize};
use sqlx::PgPool;

use super::error::AuthError;
use crate::storage::{Read, StorageError, Table, Write, file::Storage};

/// Facts about the owner; the password is under [`PASSWORD_KEY`].
pub(crate) const OWNER: Table<Password> = Table::new("owner");
/// The key of the password in [`OWNER`].
pub(crate) const PASSWORD_KEY: &str = "password";

/// The stored password. No `Debug`, so the hash can't end up in a log.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Password {
    /// PHC string, e.g. `$argon2id$v=19$m=19456,t=2,p=1$...`; never the password.
    pub(crate) hash: String,
    /// When it was set ([`crate::clock`]).
    pub(crate) changed_at: i64,
}

/// The stored password hash, or `None` when the instance is not set up.
pub fn password_hash(tx: &impl Read) -> Result<Option<String>, StorageError> {
    Ok(tx.get(&OWNER, PASSWORD_KEY)?.map(|password| password.hash))
}

/// True once a password has been set.
pub async fn is_set_up(storage: &Storage) -> Result<bool, AuthError> {
    storage.read(|tx| Ok(password_hash(tx)?.is_some())).await
}

/// Stores or replaces the password hash.
pub fn set_hash(tx: &mut impl Write, hash: &str, now: i64) -> Result<(), StorageError> {
    let password = Password {
        hash: hash.to_owned(),
        changed_at: now,
    };
    tx.put(&OWNER, PASSWORD_KEY, &password)
}

/// Removes the password (command-line reset); the instance is then "not set up" again.
/// Harmless when none is set.
pub fn clear_hash(tx: &mut impl Write) -> Result<(), StorageError> {
    tx.remove(&OWNER, PASSWORD_KEY).map(drop)
}

/// True when the storage has no password but the Postgres database has one: the database is
/// from a version that kept the login there. Starting would leave `/setup` open with the
/// owner's tasks behind it (APP010-A5). Goes away together with Postgres.
pub async fn is_from_older_version(pool: &PgPool, storage: &Storage) -> Result<bool, AuthError> {
    if is_set_up(storage).await? {
        return Ok(false);
    }
    let old: Option<bool> =
        sqlx::query_scalar("SELECT password_hash IS NOT NULL FROM instance WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(old == Some(true))
}
