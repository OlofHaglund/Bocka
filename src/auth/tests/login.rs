//! AU002 login: credentials, the per-IP and global throttle, session fixation,
//! oversized input and "no hashing when refused".

use std::time::Duration;

use sqlx::PgPool;

use super::*;
use crate::auth::{session, throttle};

/// Before setup a login is refused (`not_set_up`) and creates no session.
#[sqlx::test]
async fn login_before_setup_is_refused(pool: PgPool) {
    let s = state(pool.clone());
    assert_eq!(code(login(&s, PASSWORD).await), "not_set_up");
    assert_eq!(sessions(&pool).await, 0);
}

/// The correct password logs in and creates one more session.
#[sqlx::test]
async fn correct_password_creates_a_session(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    let new = login(&s, PASSWORD).await.unwrap();
    assert_eq!(sessions(&pool).await, 2);
    assert!(
        session::authenticate(&pool, &new.token)
            .await
            .unwrap()
            .is_some()
    );
}

/// A wrong password is `invalid`, creates no session and records one failure.
#[sqlx::test]
async fn wrong_password_is_invalid_and_creates_no_session(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    assert_eq!(code(login(&s, WRONG).await), "invalid");
    assert_eq!(sessions(&pool).await, 1, "only the setup session");
    assert_eq!(failures(&pool, IP).await, 1);
    assert_eq!(
        crate::auth::messages::error_message("invalid"),
        "Invalid password."
    );
}

/// Variants of the right password (case, whitespace, prefix) do not log in.
#[sqlx::test]
async fn near_misses_do_not_log_in(pool: PgPool) {
    let s = state(pool.clone());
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
#[sqlx::test]
async fn sql_injection_does_not_log_in(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    for payload in ["' OR '1'='1", "' OR 1=1--", "\"; DROP TABLE sessions;--"] {
        let err = login(&s, payload).await.unwrap_err();
        assert_eq!(err.code(), "invalid");
        assert!(!err.to_string().contains(payload));
    }
    assert_eq!(sessions(&pool).await, 1);
}

/// A password of 129 or more characters is refused without hashing (AU002-A6),
/// even if it is huge.
#[sqlx::test]
async fn oversized_passwords_are_refused_without_hashing(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    let before = s.passwords.verifications();
    for len in [129, 5000, 2 * 1024 * 1024] {
        assert_eq!(code(login(&s, &"p".repeat(len)).await), "invalid");
    }
    assert_eq!(s.passwords.verifications(), before);
}

/// Ten failures from one IP block the eleventh attempt even with the correct
/// password, without hashing; the window passing frees the IP (AU002-A1).
#[sqlx::test]
async fn ten_failures_block_the_ip_until_the_window_passes(pool: PgPool) {
    let s = state(pool.clone());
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
    assert_eq!(sessions(&pool).await, 1);
    time_travel(&pool, "16 minutes").await;
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// Nine failures do not block yet (boundary).
#[sqlx::test]
async fn nine_failures_do_not_block(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    seed_failures(&pool, IP, 9).await;
    assert!(!throttle::login_blocked(&pool, IP).await.unwrap());
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// The per-IP window is 15 minutes: 10 failures 14 minutes old still block, 16
/// minutes old do not.
#[sqlx::test]
async fn per_ip_window_is_fifteen_minutes(pool: PgPool) {
    seed_failures(&pool, IP, 10).await;
    time_travel(&pool, "14 minutes").await;
    assert!(throttle::login_blocked(&pool, IP).await.unwrap());
    time_travel(&pool, "2 minutes").await;
    assert!(!throttle::login_blocked(&pool, IP).await.unwrap());
}

/// Another IP is unaffected by the per-IP block.
#[sqlx::test]
async fn another_ip_is_not_blocked_by_the_per_ip_limit(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    seed_failures(&pool, IP, 10).await;
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
    let other = service::login(&s, PASSWORD, "198.51.100.77", None).await;
    assert!(other.is_ok());
}

/// 100 failures within an hour from many IPs block a new IP, even with the correct
/// password; an existing session keeps working; the window passing frees it
/// (AU002-A1, A2).
#[sqlx::test]
async fn hundred_failures_across_ips_block_everyone_but_not_sessions(pool: PgPool) {
    let s = state(pool.clone());
    let existing = set_up(&s).await;
    seed_failures_from_many_ips(&pool, 100).await;
    let fresh_ip = "192.0.2.200";
    assert!(throttle::login_blocked(&pool, fresh_ip).await.unwrap());
    let result = service::login(&s, PASSWORD, fresh_ip, None).await;
    assert_eq!(code(result), "throttled");
    let alive = session::authenticate(&pool, &existing.token).await.unwrap();
    assert!(alive.is_some(), "existing sessions are unaffected");
    time_travel(&pool, "61 minutes").await;
    assert!(service::login(&s, PASSWORD, fresh_ip, None).await.is_ok());
}

/// 99 failures in total do not block (boundary); the 100th does.
#[sqlx::test]
async fn global_limit_is_exactly_one_hundred(pool: PgPool) {
    seed_failures_from_many_ips(&pool, 99).await;
    assert!(!throttle::login_blocked(&pool, "192.0.2.1").await.unwrap());
    throttle::record_login_failure(&pool, "192.0.2.2")
        .await
        .unwrap();
    assert!(throttle::login_blocked(&pool, "192.0.2.1").await.unwrap());
}

/// The throttle does not escalate: right after the window the full allowance is
/// back (AU002-A2, no permanent lock).
#[sqlx::test]
async fn throttle_does_not_escalate(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    for _ in 0..3 {
        seed_failures(&pool, IP, 10).await;
        assert_eq!(code(login(&s, PASSWORD).await), "throttled");
        time_travel(&pool, "61 minutes").await;
        assert!(login(&s, PASSWORD).await.is_ok());
    }
}

/// Attempts older than a day are purged; younger ones stay.
#[sqlx::test]
async fn throttle_records_are_purged_after_a_day(pool: PgPool) {
    throttle::record_login_failure(&pool, IP).await.unwrap();
    time_travel(&pool, "2 days").await;
    throttle::record_login_failure(&pool, IP).await.unwrap();
    assert_eq!(throttle::purge_old(&pool).await.unwrap(), 1);
    assert_eq!(all_failures(&pool).await, 1);
}

/// A flood of parallel wrong logins from one IP never produces a server error:
/// every attempt is `invalid` or `throttled`, and the throttle trips (AU002-A6).
#[sqlx::test]
async fn parallel_wrong_logins_never_error_out(pool: PgPool) {
    let s = state(pool.clone());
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
    assert!(throttle::login_blocked(&pool, IP).await.unwrap());
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
}

/// A presented session cookie is never reused (AU002-A4): login deletes its row
/// and issues a different token; the planted value does not authenticate.
#[sqlx::test]
async fn login_replaces_a_presented_session_token(pool: PgPool) {
    let s = state(pool.clone());
    let old = set_up(&s).await;
    let new = service::login(&s, PASSWORD, IP, Some(&old.token))
        .await
        .unwrap();
    assert_ne!(new.token, old.token);
    assert!(
        session::authenticate(&pool, &old.token)
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        session::authenticate(&pool, &new.token)
            .await
            .unwrap()
            .is_some()
    );
    assert_eq!(sessions(&pool).await, 1);
}

/// A well-formed but unknown planted token is simply ignored.
#[sqlx::test]
async fn planted_unknown_token_does_not_authenticate_after_login(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    let known = session::new_token().unwrap();
    let new = service::login(&s, PASSWORD, IP, Some(&known))
        .await
        .unwrap();
    assert_ne!(new.token, known);
    assert!(
        session::authenticate(&pool, &known)
            .await
            .unwrap()
            .is_none()
    );
}

/// A failed login with a presented token keeps that session (login failure does
/// not end anyone's session).
#[sqlx::test]
async fn failed_login_does_not_end_the_presented_session(pool: PgPool) {
    let s = state(pool.clone());
    let old = set_up(&s).await;
    let result = service::login(&s, WRONG, IP, Some(&old.token)).await;
    assert_eq!(code(result), "invalid");
    assert!(
        session::authenticate(&pool, &old.token)
            .await
            .unwrap()
            .is_some()
    );
}

/// Login housekeeping drops expired sessions.
#[sqlx::test]
async fn login_purges_expired_sessions(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    time_travel(&pool, "100 days").await;
    login(&s, PASSWORD).await.unwrap();
    assert_eq!(sessions(&pool).await, 1, "only the new session is left");
}

/// Failure texts and logs carry no password or hash: the error never contains them.
#[sqlx::test]
async fn login_errors_do_not_leak_secrets(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    let hash = stored_hash(&pool).await.unwrap();
    let attempt = "guess-that-is-wrong-1";
    let err = login(&s, attempt).await.unwrap_err();
    let text = format!("{err} {err:?}");
    assert!(!text.contains(attempt) && !text.contains(&hash) && !text.contains(PASSWORD));
}
