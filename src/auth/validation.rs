//! Input rules for passwords.
//!
//! All checks count characters, not bytes, and run before any hashing so
//! hostile input is rejected cheaply.

/// Shortest accepted password, in characters.
pub const PASSWORD_MIN: usize = 12;
/// Longest accepted password, in characters.
pub const PASSWORD_MAX: usize = 128;

/// Why an input was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationError {
    /// Fewer than [`PASSWORD_MIN`] characters.
    PasswordTooShort,
    /// More than [`PASSWORD_MAX`] characters.
    PasswordTooLong,
    /// The repeated password differs from the first one.
    Mismatch,
}

/// Checks the password length; no composition rules by design.
pub fn validate_password(password: &str) -> Result<(), ValidationError> {
    match password.chars().count() {
        n if n < PASSWORD_MIN => Err(ValidationError::PasswordTooShort),
        n if n > PASSWORD_MAX => Err(ValidationError::PasswordTooLong),
        _ => Ok(()),
    }
}

/// Checks a new password and its repeat (setup and change password): the
/// length rules first, then that both entries are equal.
pub fn validate_new_password(password: &str, repeat: &str) -> Result<(), ValidationError> {
    validate_password(password)?;
    if password != repeat {
        return Err(ValidationError::Mismatch);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_boundaries_count_characters() {
        assert_eq!(
            validate_password(&"a".repeat(11)),
            Err(ValidationError::PasswordTooShort)
        );
        assert!(validate_password(&"a".repeat(12)).is_ok());
        assert!(validate_password(&"a".repeat(128)).is_ok());
        assert_eq!(
            validate_password(&"a".repeat(129)),
            Err(ValidationError::PasswordTooLong)
        );
        // 12 multi-byte characters are 12 characters, not 36 bytes.
        assert!(validate_password(&"€".repeat(12)).is_ok());
    }
}
