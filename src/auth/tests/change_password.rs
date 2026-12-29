//! AU007 change password: session required, rule and throttle order, session
//! replacement and the failure counting of wrong current passwords.

use crate::storage::file::Storage;

use super::*;

/// Runs a change from [`IP`] with the session `token`.
async fn change(
    s: &AuthState,
    token: Option<&str>,
    current: &str,
    new: &str,
    repeat: &str,
) -> Result<NewSession, AuthError> {
    service::change_password(s, token, current, new, repeat, IP).await
}

/// A set-up instance with one session; returns its state and token.
async fn owner(storage: &Storage) -> (AuthState, String) {
    let s = state(storage.clone());
    let token = set_up(&s).await.token;
    (s, token)
}

/// Without a session, or with an unknown token, nothing changes and no failure is
/// recorded (no oracle for the current password).
#[tokio::test]
async fn without_a_session_nothing_changes() {
    let storage = Storage::in_memory();
    let (s, _) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let unknown = session::new_token().unwrap();
    for token in [None, Some(unknown.as_str())] {
        let result = change(&s, token, PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD).await;
        assert_eq!(code(result), "unauthenticated");
        // Also with a wrong current password: still unauthenticated, not "current_wrong".
        let result = change(&s, token, WRONG, OTHER_PASSWORD, OTHER_PASSWORD).await;
        assert_eq!(code(result), "unauthenticated");
    }
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(all_failures(&storage).await, 0);
    assert_eq!(sessions(&storage).await, 1);
}

/// A wrong current password is refused, the hash and sessions stay, and one failure
/// is recorded for the IP.
#[tokio::test]
async fn wrong_current_password_is_a_recorded_failure() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let result = change(&s, Some(&token), WRONG, OTHER_PASSWORD, OTHER_PASSWORD).await;
    assert_eq!(code(result), "current_wrong");
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(failures(&storage, IP).await, 1);
    assert!(authenticate(&storage, &token).await.is_some());
}

/// New passwords that are too short, too long or whose repeat differs are refused
/// and change nothing; a rule violation is not a failure.
#[tokio::test]
async fn rule_violations_change_nothing_and_are_no_failures() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let short = "a".repeat(11);
    let long = "a".repeat(129);
    let cases: [(&str, &str, &str); 3] = [
        (&short, &short, "pw_short"),
        (&long, &long, "pw_long"),
        (OTHER_PASSWORD, "something else entirely", "mismatch"),
    ];
    for (new, repeat, want) in cases {
        let result = change(&s, Some(&token), PASSWORD, new, repeat).await;
        assert_eq!(code(result), want);
    }
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(all_failures(&storage).await, 0);
    assert_eq!(sessions(&storage).await, 1);
}

/// The new-password rules are checked before the current password: a bad
/// new password with a wrong current one is a rule error, and counts nothing.
#[tokio::test]
async fn rules_are_checked_before_the_current_password() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let before = s.passwords.verifications();
    let result = change(&s, Some(&token), WRONG, "short", "short").await;
    assert_eq!(code(result), "pw_short");
    assert_eq!(s.passwords.verifications(), before);
    assert_eq!(all_failures(&storage).await, 0);
}

/// A valid change: the old password no longer logs in, the new one does, every
/// earlier session is invalid, exactly one new session exists and its token works.
#[tokio::test]
async fn valid_change_replaces_the_password_and_all_sessions() {
    let storage = Storage::in_memory();
    let (s, this_device) = owner(&storage).await;
    let phone = login(&s, PASSWORD).await.unwrap().token;
    let laptop = login(&s, PASSWORD).await.unwrap().token;
    let old_hash = stored_hash(&storage).await.unwrap();
    let new = change(
        &s,
        Some(&this_device),
        PASSWORD,
        OTHER_PASSWORD,
        OTHER_PASSWORD,
    )
    .await
    .unwrap();
    let new_hash = stored_hash(&storage).await.unwrap();
    assert_ne!(new_hash, old_hash);
    assert!(new_hash.starts_with("$argon2id$"));
    for old in [&this_device, &phone, &laptop] {
        assert!(authenticate(&storage, old).await.is_none());
    }
    assert_eq!(sessions(&storage).await, 1);
    assert_ne!(new.token, this_device);
    assert!(authenticate(&storage, &new.token).await.is_some());
    assert_eq!(code(login(&s, PASSWORD).await), "invalid");
    assert!(login(&s, OTHER_PASSWORD).await.is_ok());
    assert!(instance::is_set_up(&storage).await.unwrap());
}

/// Wrong current passwords count toward the login throttle: after ten, even the
/// correct current password is refused, without hashing; the stored hash stays.
#[tokio::test]
async fn wrong_current_passwords_count_toward_the_throttle() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    for _ in 0..10 {
        let result = change(&s, Some(&token), WRONG, OTHER_PASSWORD, OTHER_PASSWORD).await;
        assert_eq!(code(result), "current_wrong");
    }
    let before = s.passwords.verifications();
    let result = change(&s, Some(&token), PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD).await;
    assert_eq!(code(result), "throttled");
    assert_eq!(s.passwords.verifications(), before);
    assert_eq!(stored_hash(&storage).await, hash);
    // The same counter blocks logins from this IP.
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
}

/// Login failures and change failures share one counter.
#[tokio::test]
async fn login_and_change_failures_share_the_counter() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    for _ in 0..5 {
        assert_eq!(code(login(&s, WRONG).await), "invalid");
    }
    for _ in 0..5 {
        let result = change(&s, Some(&token), WRONG, OTHER_PASSWORD, OTHER_PASSWORD).await;
        assert_eq!(code(result), "current_wrong");
    }
    let result = change(&s, Some(&token), PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD).await;
    assert_eq!(code(result), "throttled");
}

/// After the window passes the change works again.
#[tokio::test]
async fn change_works_again_after_the_window() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    seed_failures(&storage, IP, 10).await;
    let result = change(&s, Some(&token), PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD).await;
    assert_eq!(code(result), "throttled");
    time_travel(&storage, 16 * MINUTE).await;
    // The session moved back in time too; it is still valid (90 days).
    assert!(
        change(&s, Some(&token), PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD)
            .await
            .is_ok()
    );
}

/// An oversized current password is refused without hashing.
#[tokio::test]
async fn oversized_current_password_is_not_hashed() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let before = s.passwords.verifications();
    let huge = "x".repeat(1024 * 1024);
    let result = change(&s, Some(&token), &huge, OTHER_PASSWORD, OTHER_PASSWORD).await;
    assert_eq!(code(result), "current_wrong");
    assert_eq!(s.passwords.verifications(), before);
}

/// Error values never contain the old or the new password (AU007-A5).
#[tokio::test]
async fn change_errors_do_not_contain_passwords() {
    let storage = Storage::in_memory();
    let (s, token) = owner(&storage).await;
    let current = "current-that-is-wrong";
    let new = "brand-new-password-1";
    let err = change(&s, Some(&token), current, new, new)
        .await
        .unwrap_err();
    let text = format!("{err} {err:?}");
    assert!(!text.contains(current) && !text.contains(new) && !text.contains(PASSWORD));
}
