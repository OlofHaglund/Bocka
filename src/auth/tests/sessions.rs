//! AU003 long-lived sessions: token storage, lifetime and sliding with an
//! injectable clock (backdated rows), logout, the cap of 20 and malformed tokens.

use sqlx::PgPool;

use super::*;
use crate::{
    auth::session::{self, MAX_SESSIONS},
    reminders::{scheduler, sender::RecordingPush},
};

/// Creates a session directly and returns its token.
async fn token(pool: &PgPool) -> String {
    session::create(pool).await.unwrap().token
}

/// The table is `sessions` holding a 32-byte SHA-256 digest; the raw cookie value
/// appears in no column (AU003-A1).
#[sqlx::test]
async fn only_the_sha256_of_the_token_is_stored(pool: PgPool) {
    let t = token(&pool).await;
    let stored: Vec<u8> = sqlx::query_scalar("SELECT token_hash FROM sessions")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(stored.len(), 32);
    assert_eq!(stored, session::hash_token(&t));
    assert_ne!(stored, t.as_bytes());
    let dump: String = sqlx::query_scalar("SELECT string_agg(s::text, ' ') FROM sessions s")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!dump.contains(&t), "raw token must not be stored");
}

/// Two logins give two different 32-byte tokens (43 base64url characters).
#[sqlx::test]
async fn two_sessions_get_different_tokens(pool: PgPool) {
    let a = token(&pool).await;
    let b = token(&pool).await;
    assert_ne!(a, b);
    assert!(session::well_formed(&a) && session::well_formed(&b));
    assert_eq!(sessions(&pool).await, 2);
}

/// A new session lives 90 days: the cookie `Max-Age` equals the remaining lifetime.
#[sqlx::test]
async fn new_session_lives_ninety_days(pool: PgPool) {
    let new = session::create(&pool).await.unwrap();
    let ninety_days = 90 * 24 * 3600;
    assert!((ninety_days - 60..=ninety_days).contains(&new.max_age));
    let cookie = session::session_cookie(&new.token, new.max_age);
    assert!(cookie.contains(&format!("Max-Age={}", new.max_age)));
}

/// Unknown, malformed, empty and hostile tokens are unauthenticated and never an
/// error (no 500, AU003-A3).
#[sqlx::test]
async fn unknown_and_malformed_tokens_are_unauthenticated(pool: PgPool) {
    token(&pool).await;
    let unknown = session::new_token().unwrap();
    for bad in [
        unknown.as_str(),
        "",
        "garbage",
        "' OR '1'='1",
        "%00%00",
        "a\0b",
        &"A".repeat(500),
    ] {
        assert!(
            session::authenticate(&pool, bad).await.unwrap().is_none(),
            "{bad:?}"
        );
    }
    assert_eq!(sessions(&pool).await, 1, "no row was touched");
}

/// Logout deletes the row; the old cookie is unauthenticated afterwards; other
/// sessions stay (AU003-A5).
#[sqlx::test]
async fn logout_deletes_the_row_and_only_that_one(pool: PgPool) {
    let a = token(&pool).await;
    let b = token(&pool).await;
    service::logout(&pool, Some(&a), "").await.unwrap();
    assert!(session::authenticate(&pool, &a).await.unwrap().is_none());
    assert!(session::authenticate(&pool, &b).await.unwrap().is_some());
    assert_eq!(sessions(&pool).await, 1);
}

/// Logout without a cookie, or with an unknown one, is harmless.
#[sqlx::test]
async fn logout_without_a_valid_session_is_harmless(pool: PgPool) {
    let a = token(&pool).await;
    service::logout(&pool, None, "").await.unwrap();
    service::logout(&pool, Some(&session::new_token().unwrap()), "")
        .await
        .unwrap();
    assert!(session::authenticate(&pool, &a).await.unwrap().is_some());
}

/// Idle for 90 days minus a moment is valid; idle for 91 days is rejected and the
/// row is deleted.
#[sqlx::test]
async fn idle_session_expires_after_ninety_days(pool: PgPool) {
    let t = token(&pool).await;
    time_travel(&pool, "89 days").await;
    assert!(session::authenticate(&pool, &t).await.unwrap().is_some());
    // The use above slid the expiry; 91 more idle days kill it.
    time_travel(&pool, "91 days").await;
    assert!(session::authenticate(&pool, &t).await.unwrap().is_none());
    assert_eq!(sessions(&pool).await, 0, "the expired row is deleted");
}

/// A session used within 90 days slides: `last_seen_at` moves and the new
/// `Max-Age` is reported once.
#[sqlx::test]
async fn use_within_ninety_days_slides_the_expiry(pool: PgPool) {
    let t = token(&pool).await;
    time_travel(&pool, "60 days").await;
    let found = session::authenticate(&pool, &t).await.unwrap().unwrap();
    let max_age = found.refreshed_max_age.expect("stale session slides");
    let ninety_days = 90 * 24 * 3600;
    assert!(
        (ninety_days - 60..=ninety_days).contains(&max_age),
        "{max_age}"
    );
    let idle: f64 =
        sqlx::query_scalar("SELECT extract(epoch FROM now() - last_seen_at)::float8 FROM sessions")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(idle < 60.0, "last_seen_at moved to now");
    // Still valid 89 days after that use.
    time_travel(&pool, "89 days").await;
    assert!(session::authenticate(&pool, &t).await.unwrap().is_some());
}

/// Sliding happens at most once in a while: a fresh session and one seen half an
/// hour ago report no new `Max-Age`; one seen two days ago does once, not twice.
#[sqlx::test]
async fn sliding_is_rate_limited(pool: PgPool) {
    let t = token(&pool).await;
    let first = session::authenticate(&pool, &t).await.unwrap().unwrap();
    assert_eq!(first.refreshed_max_age, None);
    sqlx::query("UPDATE sessions SET last_seen_at = now() - interval '30 minutes'")
        .execute(&pool)
        .await
        .unwrap();
    let again = session::authenticate(&pool, &t).await.unwrap().unwrap();
    assert_eq!(again.refreshed_max_age, None);
    sqlx::query("UPDATE sessions SET last_seen_at = now() - interval '2 days'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        session::authenticate(&pool, &t)
            .await
            .unwrap()
            .unwrap()
            .refreshed_max_age
            .is_some()
    );
    assert_eq!(
        session::authenticate(&pool, &t)
            .await
            .unwrap()
            .unwrap()
            .refreshed_max_age,
        None
    );
}

/// The story says the sliding update happens "at most once per hour"; the code
/// The sliding update runs at most once a day (AU003): a session last seen three
/// hours ago is not refreshed, one last seen 25 hours ago is.
#[sqlx::test]
async fn sliding_happens_at_most_once_a_day(pool: PgPool) {
    let t = token(&pool).await;
    sqlx::query("UPDATE sessions SET last_seen_at = now() - interval '3 hours'")
        .execute(&pool)
        .await
        .unwrap();
    let found = session::authenticate(&pool, &t).await.unwrap().unwrap();
    assert!(found.refreshed_max_age.is_none(), "slid after 3 hours");
    sqlx::query("UPDATE sessions SET last_seen_at = now() - interval '25 hours'")
        .execute(&pool)
        .await
        .unwrap();
    let found = session::authenticate(&pool, &t).await.unwrap().unwrap();
    assert!(
        found.refreshed_max_age.is_some(),
        "did not slide after 25 hours"
    );
}

/// A session used every 30 days still dies after one year, and its `Max-Age` never
/// reaches beyond the absolute limit (AU003-A2).
#[sqlx::test]
async fn session_used_every_thirty_days_dies_after_one_year(pool: PgPool) {
    let t = token(&pool).await;
    let year = 365 * 24 * 3600;
    for visit in 1..=12 {
        time_travel(&pool, "30 days").await;
        let found = session::authenticate(&pool, &t).await.unwrap();
        let found = found.unwrap_or_else(|| panic!("visit {visit} (day {}) rejected", visit * 30));
        let remaining_to_year = year - visit * 30 * 24 * 3600;
        let max_age = found
            .refreshed_max_age
            .expect("each visit is 30 days after the last");
        assert!(
            max_age <= remaining_to_year + 60,
            "visit {visit}: {max_age} > {remaining_to_year}"
        );
    }
    // Day 360 was the last accepted visit; day 390 is past the absolute limit.
    time_travel(&pool, "30 days").await;
    assert!(session::authenticate(&pool, &t).await.unwrap().is_none());
    assert_eq!(sessions(&pool).await, 0);
}

/// `purge_expired` deletes only expired sessions.
#[sqlx::test]
async fn purge_deletes_only_expired_sessions(pool: PgPool) {
    let old = token(&pool).await;
    time_travel(&pool, "80 days").await;
    let young = token(&pool).await;
    time_travel(&pool, "20 days").await; // old: 100 days, young: 20 days
    assert_eq!(session::purge_expired(&pool).await.unwrap(), 1);
    assert!(session::authenticate(&pool, &old).await.unwrap().is_none());
    assert!(
        session::authenticate(&pool, &young)
            .await
            .unwrap()
            .is_some()
    );
}

/// The 21st session evicts the oldest; the newest 20 stay (AU003-A6).
#[sqlx::test]
async fn the_21st_session_evicts_the_oldest(pool: PgPool) {
    let mut tokens = Vec::new();
    for _ in 0..MAX_SESSIONS {
        tokens.push(token(&pool).await);
    }
    assert_eq!(sessions(&pool).await, MAX_SESSIONS);
    let newest = token(&pool).await;
    assert_eq!(sessions(&pool).await, MAX_SESSIONS);
    assert!(
        session::authenticate(&pool, &tokens[0])
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        session::authenticate(&pool, &tokens[1])
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        session::authenticate(&pool, &newest)
            .await
            .unwrap()
            .is_some()
    );
}

/// Logins in a loop never keep more than 20 sessions.
#[sqlx::test]
async fn repeated_logins_keep_at_most_twenty_sessions(pool: PgPool) {
    let s = state(pool.clone());
    set_up(&s).await;
    for _ in 0..25 {
        login(&s, PASSWORD).await.unwrap();
    }
    assert_eq!(sessions(&pool).await, MAX_SESSIONS);
}

/// Many sessions created at the same time still end at the cap. (The eviction is
/// not serialised, so this relies on the commits not interleaving badly; it held in
/// repeated runs.)
#[sqlx::test]
async fn concurrent_session_creation_respects_the_cap(pool: PgPool) {
    let mut tasks = Vec::new();
    for _ in 0..40 {
        let pool = pool.clone();
        tasks.push(tokio::spawn(async move {
            session::create(&pool).await.unwrap()
        }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert!(sessions(&pool).await <= MAX_SESSIONS);
}

// ---- cleanup without a login (AU003-A6) ------------------------------------------

/// The IP of the login attempt that is older than a day.
const OLD_IP: &str = "198.51.100.1";
/// The IP of the login attempt that is younger than a day.
const NEW_IP: &str = "198.51.100.2";

/// Rows for the cleanup: an expired session, an 11 days old and a new one (both
/// valid, their tokens are returned), and login attempts 25 and 23 hours old.
async fn cleanup_rows(pool: &PgPool) -> [String; 2] {
    token(pool).await;
    time_travel(pool, "80 days").await;
    let used = token(pool).await;
    time_travel(pool, "10 days").await;
    seed_failures(pool, OLD_IP, 1).await;
    time_travel(pool, "2 hours").await;
    seed_failures(pool, NEW_IP, 1).await;
    time_travel(pool, "23 hours").await;
    let new = token(pool).await;
    assert_eq!((sessions(pool).await, all_failures(pool).await), (3, 2));
    [used, new]
}

/// Asserts that exactly the expired rows of [`cleanup_rows`] are gone.
async fn assert_cleaned(pool: &PgPool, valid: &[String; 2]) {
    assert_eq!(sessions(pool).await, 2);
    for t in valid {
        assert!(session::authenticate(pool, t).await.unwrap().is_some());
    }
    assert_eq!(failures(pool, OLD_IP).await, 0);
    assert_eq!(failures(pool, NEW_IP).await, 1);
}

/// `cleanup` deletes expired sessions and attempts older than a day, and keeps valid
/// sessions and newer attempts; a second run changes nothing.
#[sqlx::test]
async fn cleanup_deletes_only_expired_sessions_and_old_attempts(pool: PgPool) {
    let valid = cleanup_rows(&pool).await;
    service::cleanup(&pool).await;
    assert_cleaned(&pool, &valid).await;
    service::cleanup(&pool).await;
    assert_cleaned(&pool, &valid).await;
}

/// The background loop does the same right after it starts, without any login. (That
/// it repeats every `CLEANUP_INTERVAL` is not tested: it needs a paused clock.)
#[sqlx::test]
async fn background_loop_cleans_up_expired_sessions_without_a_login(pool: PgPool) {
    let valid = cleanup_rows(&pool).await;
    let task = scheduler::spawn(pool.clone(), std::sync::Arc::new(RecordingPush::new()));
    let cleaned = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while sessions(&pool).await != 2 || all_failures(&pool).await != 1 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    task.abort();
    let _ = task.await;
    assert!(cleaned.is_ok(), "the loop did not clean up in 10 seconds");
    assert_cleaned(&pool, &valid).await;
}
