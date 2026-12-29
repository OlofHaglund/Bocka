//! The error type shared by the auth services.

use std::fmt;

use super::validation::ValidationError;
use crate::storage::StorageError;

/// Everything that can make setup, login, logout or a password change fail.
#[derive(Debug)]
pub enum AuthError {
    /// The submitted password broke a rule.
    Validation(ValidationError),
    /// Wrong password at login; deliberately generic.
    InvalidCredentials,
    /// Change password: the current password is wrong.
    WrongCurrentPassword,
    /// Too many recent failed attempts from this IP or in total.
    Throttled,
    /// The `Origin` header did not match this site (CSRF defence).
    OriginRejected,
    /// Setup was attempted, but a password is already set.
    AlreadySetUp,
    /// Login or password change was attempted before setup.
    NotSetUp,
    /// The call needs a valid session and has none.
    Unauthenticated,
    /// Storage, database, hashing or randomness failure; details stay in the log.
    Internal(String),
}

impl AuthError {
    /// Short code for the `?error=` query parameter (see [`super::messages`]).
    pub fn code(&self) -> &'static str {
        match self {
            Self::Validation(ValidationError::PasswordTooShort) => "pw_short",
            Self::Validation(ValidationError::PasswordTooLong) => "pw_long",
            Self::Validation(ValidationError::Mismatch) => "mismatch",
            Self::InvalidCredentials => "invalid",
            Self::WrongCurrentPassword => "current_wrong",
            Self::Throttled => "throttled",
            Self::OriginRejected => "origin",
            Self::AlreadySetUp => "already_set_up",
            Self::NotSetUp => "not_set_up",
            Self::Unauthenticated => "unauthenticated",
            Self::Internal(_) => "server",
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Internal(detail) => write!(f, "internal error: {detail}"),
            other => write!(f, "{}", other.code()),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<ValidationError> for AuthError {
    fn from(err: ValidationError) -> Self {
        Self::Validation(err)
    }
}

impl From<sqlx::Error> for AuthError {
    fn from(err: sqlx::Error) -> Self {
        Self::Internal(format!("database: {err}"))
    }
}

impl From<StorageError> for AuthError {
    fn from(err: StorageError) -> Self {
        Self::Internal(err.to_string())
    }
}
