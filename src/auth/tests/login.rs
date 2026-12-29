//! AU002 login: credentials, the per-IP and global throttle, session fixation,
//! oversized input and "no hashing when refused".

use std::time::Duration;

use crate::storage::file::Storage;

use super::*;

/// Deletes the attempts older than a day; returns how many.
async fn purge_old(storage: &Storage) -> usize {
    change_stored(storage, |tx| throttle::purge_old(tx, clock::now())).await
}

/// Before setup a login is refused (`not_set_up`) and creates no session.
#[tokio::test]
async fn login_before_setup_is_refused() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    assert_eq!(code(login(&s, PASSWORD).await), "not_set_up");
    assert_eq!(sessions(&storage).await, 0);
}

/// The correct password logs in and creates one more session.
#[tokio::test]
async fn correct_password_creates_a_session() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let new = login(&s, PASSWORD).await.unwrap();
    assert_eq!(sessions(&storage).await, 2);
    assert!(authenticate(&storage, &new.token).await.is_some());
}

/// A wrong password is `invalid`, creates no session and records one failure.
#[tokio::test]
async fn wrong_password_is_invalid_and_creates_no_session() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    assert_eq!(code(login(&s, WRONG).await), "invalid");
    assert_eq!(sessions(&storage).await, 1, "only the setup session");
    assert_eq!(failures(&storage, IP).await, 1);
    assert_eq!(
        crate::auth::messages::error_message("invalid"),
        "Invalid password."
    );
}

/// Variants of the right password (case, whitespace, prefix) do not log in.
#[tokio::test]
async fn near_misses_do_not_log_in() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for bad in [
        "CORRECT HORSE BATTERY",
        " correct horse battery",
        "correct horse battery ",
        "correct horse",
        "",
    ] {
        assert_eq!(code(login(&s, bad).await), "invalid", "{bad:?}");
    }
}

/// `' OR '1'='1` and similar payloads do not authenticate and the error carries
/// no detail (AU002-A5).
#[tokio::test]
async fn sql_injection_does_not_log_in() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for payload in ["' OR '1'='1", "' OR 1=1--", "\"; DROP TABLE sessions;--"] {
        let err = login(&s, payload).await.unwrap_err();
        assert_eq!(err.code(), "invalid");
        assert!(!err.to_string().contains(payload));
    }
    assert_eq!(sessions(&storage).await, 1);
}

/// A password of 129 or more characters is refused without hashing (AU002-A6),
/// even if it is huge.
#[tokio::test]
async fn oversized_passwords_are_refused_without_hashing() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let before = s.passwords.verifications();
    for len in [129, 5000, 2 * 1024 * 1024] {
        assert_eq!(code(login(&s, &"p".repeat(len)).await), "invalid");
    }
    assert_eq!(s.passwords.verifications(), before);
}

/// Ten failures from one IP block the eleventh attempt even with the correct
/// password, without hashing; the window passing frees the IP (AU002-A1).
#[tokio::test]
async fn ten_failures_block_the_ip_until_the_window_passes() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for _ in 0..10 {
        assert_eq!(code(login(&s, WRONG).await), "invalid");
    }
    let before = s.passwords.verifications();
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
    assert_eq!(
        s.passwords.verifications(),
        before,
        "throttled before hashing"
    );
    assert_eq!(sessions(&storage).await, 1);
    time_travel(&storage, 16 * MINUTE).await;
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// Nine failures do not block yet (boundary).
#[tokio::test]
async fn nine_failures_do_not_block() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    seed_failures(&storage, IP, 9).await;
    assert!(!blocked(&storage, IP).await);
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// The per-IP window is 15 minutes: 10 failures 14 minutes old still block, 16
/// minutes old do not.
#[tokio::test]
async fn per_ip_window_is_fifteen_minutes() {
    let storage = Storage::in_memory();
    seed_failures(&storage, IP, 10).await;
    time_travel(&storage, 14 * MINUTE).await;
    assert!(blocked(&storage, IP).await);
    time_travel(&storage, 2 * MINUTE).await;
    assert!(!blocked(&storage, IP).await);
}

/// Another IP is unaffected by the per-IP block.
#[tokio::test]
async fn another_ip_is_not_blocked_by_the_per_ip_limit() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    seed_failures(&storage, IP, 10).await;
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
    let other = service::login(&s, PASSWORD, "198.51.100.77", None).await;
    assert!(other.is_ok());
}

/// 100 failures within an hour from many IPs block a new IP, even with the correct
/// password; an existing session keeps working; the window passing frees it
/// (AU002-A1, A2).
#[tokio::test]
async fn hundred_failures_across_ips_block_everyone_but_not_sessions() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let existing = set_up(&s).await;
    seed_failures_from_many_ips(&storage, 100).await;
    let fresh_ip = "192.0.2.200";
    assert!(blocked(&storage, fresh_ip).await);
    let result = service::login(&s, PASSWORD, fresh_ip, None).await;
    assert_eq!(code(result), "throttled");
    let alive = authenticate(&storage, &existing.token).await;
    assert!(alive.is_some(), "existing sessions are unaffected");
    time_travel(&storage, 61 * MINUTE).await;
    assert!(service::login(&s, PASSWORD, fresh_ip, None).await.is_ok());
}

/// 99 failures in total do not block (boundary); the 100th does.
#[tokio::test]
async fn global_limit_is_exactly_one_hundred() {
    let storage = Storage::in_memory();
    seed_failures_from_many_ips(&storage, 99).await;
    assert!(!blocked(&storage, "192.0.2.1").await);
    seed_failures(&storage, "192.0.2.2", 1).await;
    assert!(blocked(&storage, "192.0.2.1").await);
}

/// The throttle does not escalate: right after the window the full allowance is
/// back (AU002-A2, no permanent lock).
#[tokio::test]
async fn throttle_does_not_escalate() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for _ in 0..3 {
        seed_failures(&storage, IP, 10).await;
        assert_eq!(code(login(&s, PASSWORD).await), "throttled");
        time_travel(&storage, 61 * MINUTE).await;
        assert!(login(&s, PASSWORD).await.is_ok());
    }
}

/// Attempts older than a day are purged; younger ones stay.
#[tokio::test]
async fn throttle_records_are_purged_after_a_day() {
    let storage = Storage::in_memory();
    seed_failures(&storage, IP, 1).await;
    time_travel(&storage, 2 * DAY).await;
    seed_failures(&storage, IP, 1).await;
    assert_eq!(purge_old(&storage).await, 1);
    assert_eq!(all_failures(&storage).await, 1);
}

/// A flood of parallel wrong logins from one IP never produces a server error:
/// every attempt is `invalid` or `throttled`, and the throttle trips (AU002-A6).
#[tokio::test]
async fn parallel_wrong_logins_never_error_out() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let mut tasks = Vec::new();
    for _ in 0..40 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move { login(&s, WRONG).await }));
    }
    for task in tasks {
        let result = tokio::time::timeout(Duration::from_secs(120), task)
            .await
            .expect("hang")
            .unwrap();
        assert!(["invalid", "throttled"].contains(&code(result)));
    }
    assert!(blocked(&storage, IP).await);
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
}

/// A presented session cookie is never reused (AU002-A4): login deletes its row
/// and issues a different token; the planted value does not authenticate.
#[tokio::test]
async fn login_replaces_a_presented_session_token() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let old = set_up(&s).await;
    let new = service::login(&s, PASSWORD, IP, Some(&old.token))
        .await
        .unwrap();
    assert_ne!(new.token, old.token);
    assert!(authenticate(&storage, &old.token).await.is_none());
    assert!(authenticate(&storage, &new.token).await.is_some());
    assert_eq!(sessions(&storage).await, 1);
}

/// A well-formed but unknown planted token is simply ignored.
#[tokio::test]
async fn planted_unknown_token_does_not_authenticate_after_login() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let known = session::new_token().unwrap();
    let new = service::login(&s, PASSWORD, IP, Some(&known))
        .await
        .unwrap();
    assert_ne!(new.token, known);
    assert!(authenticate(&storage, &known).await.is_none());
}

/// A failed login with a presented token keeps that session (login failure does
/// not end anyone's session).
#[tokio::test]
async fn failed_login_does_not_end_the_presented_session() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let old = set_up(&s).await;
    let result = service::login(&s, WRONG, IP, Some(&old.token)).await;
    assert_eq!(code(result), "invalid");
    assert!(authenticate(&storage, &old.token).await.is_some());
}

/// Login housekeeping drops expired sessions.
#[tokio::test]
async fn login_purges_expired_sessions() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    time_travel(&storage, 100 * DAY).await;
    login(&s, PASSWORD).await.unwrap();
    assert_eq!(sessions(&storage).await, 1, "only the new session is left");
}

/// Failure texts and logs carry no password or hash: the error never contains them.
#[tokio::test]
async fn login_errors_do_not_leak_secrets() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let hash = stored_hash(&storage).await.unwrap();
    let attempt = "guess-that-is-wrong-1";
    let err = login(&s, attempt).await.unwrap_err();
    let text = format!("{err} {err:?}");
    assert!(!text.contains(attempt) && !text.contains(&hash) && !text.contains(PASSWORD));
}
