//! Database access for the singleton `instance` row: the owner's password hash.
//!
//! `password_hash IS NULL` means the instance is not set up yet (AU006). The row
//! `id = 1` is created by the migration.

use sqlx::{PgConnection, PgPool};

use super::error::AuthError;

/// The stored password hash, or `None` when the instance is not set up.
pub async fn password_hash(pool: &PgPool) -> Result<Option<String>, AuthError> {
    let hash: Option<Option<String>> =
        sqlx::query_scalar("SELECT password_hash FROM instance WHERE id = 1")
            .fetch_optional(pool)
            .await?;
    Ok(hash.flatten())
}

/// True once a password has been set.
pub async fn is_set_up(pool: &PgPool) -> Result<bool, AuthError> {
    Ok(password_hash(pool).await?.is_some())
}

/// Stores the first password hash. One statement checks that none exists and
/// stores the hash, so of two racing setups exactly one wins. Returns `false`
/// (and writes nothing) when a password was already set.
pub async fn set_initial_hash(executor: &mut PgConnection, hash: &str) -> Result<bool, AuthError> {
    let result = sqlx::query(
        "UPDATE instance SET password_hash = $1, password_changed_at = now()
          WHERE id = 1 AND password_hash IS NULL",
    )
    .bind(hash)
    .execute(executor)
    .await?;
    Ok(result.rows_affected() == 1)
}

/// Replaces the password hash (change password, inside its transaction).
pub async fn replace_hash(executor: &mut PgConnection, hash: &str) -> Result<(), AuthError> {
    sqlx::query("UPDATE instance SET password_hash = $1, password_changed_at = now() WHERE id = 1")
        .bind(hash)
        .execute(executor)
        .await?;
    Ok(())
}

/// Clears the password hash (CLI reset, inside its transaction); the instance is
/// then "not set up" again. Harmless when none is set.
pub async fn clear_hash(executor: &mut PgConnection) -> Result<(), AuthError> {
    sqlx::query(
        "UPDATE instance SET password_hash = NULL, password_changed_at = now() WHERE id = 1",
    )
    .execute(executor)
    .await?;
    Ok(())
}
