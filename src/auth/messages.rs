//! User-facing texts, keyed by the short code carried in `?error=` or `?notice=`.
//!
//! Server functions redirect back to the form with a code instead of text, so
//! the page can show a fixed message and never reflects request data. The
//! codes work without JavaScript, where a plain form post cannot return a value.

/// Returns the message for an error `code`, or the generic one for unknown codes.
pub fn error_message(code: &str) -> &'static str {
    match code {
        "invalid" => "Invalid password.",
        "throttled" => "Too many attempts. Try again in a few minutes.",
        "pw_short" | "pw_long" => "Password must be 12 to 128 characters.",
        "mismatch" => "The passwords do not match.",
        "current_wrong" => "Current password is wrong.",
        "origin" => "The request was rejected. Reload the page and try again.",
        _ => "Something went wrong. Try again.",
    }
}

/// Returns the confirmation text for a `?notice=` code, or `None` for unknown codes.
pub fn notice_message(code: &str) -> Option<&'static str> {
    match code {
        "password_changed" => Some("Password changed."),
        "others_logged_out" => Some("Logged out on all other devices."),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_codes_have_specific_messages() {
        assert_eq!(error_message("invalid"), "Invalid password.");
        assert_eq!(
            error_message("pw_long"),
            "Password must be 12 to 128 characters."
        );
    }

    #[test]
    fn unknown_codes_never_echo_input() {
        let msg = error_message("<script>alert(1)</script>");
        assert_eq!(msg, "Something went wrong. Try again.");
    }
}
