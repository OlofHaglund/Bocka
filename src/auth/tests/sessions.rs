//! AU003 long-lived sessions: token storage, lifetime and sliding with an
//! injectable clock (backdated records), logout, the cap of 20 and malformed tokens.

use crate::storage::file::Storage;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

use super::{harness::new_session, *};
use crate::{
    auth::session::{MAX_SESSIONS, Session},
    background,
    reminders::sender::RecordingPush,
};

/// Creates a session directly and returns its token.
async fn token(storage: &Storage) -> String {
    new_session(storage).await.token
}

/// The only stored session.
async fn the_session(storage: &Storage) -> Session {
    let all = storage.read(|tx| tx.all(&SESSIONS)).await.unwrap();
    assert_eq!(all.len(), 1);
    all[0].1.clone()
}

/// Deletes the expired sessions; returns how many.
async fn purge_expired(storage: &Storage) -> usize {
    change_stored(storage, |tx| session::purge_expired(tx, clock::now())).await
}

/// A session is stored under the SHA-256 digest of its token; the raw cookie value is in
/// neither its key nor its record (AU003-A1).
#[tokio::test]
async fn only_the_sha256_of_the_token_is_stored() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    let texts = stored_texts(&storage, &SESSIONS).await;
    assert_eq!(texts.len(), 1);
    let (key, record) = &texts[0];
    let stored = URL_SAFE_NO_PAD.decode(key).unwrap();
    assert_eq!(stored.len(), 32);
    assert_eq!(stored, session::hash_token(&t));
    assert_ne!(stored, t.as_bytes());
    assert!(
        !key.contains(&t) && !record.contains(&t),
        "raw token must not be stored"
    );
}

/// Two logins give two different 32-byte tokens (43 base64url characters).
#[tokio::test]
async fn two_sessions_get_different_tokens() {
    let storage = Storage::in_memory();
    let a = token(&storage).await;
    let b = token(&storage).await;
    assert_ne!(a, b);
    assert!(session::well_formed(&a) && session::well_formed(&b));
    assert_eq!(sessions(&storage).await, 2);
}

/// A new session lives 90 days: the cookie `Max-Age` equals the remaining lifetime.
#[tokio::test]
async fn new_session_lives_ninety_days() {
    let storage = Storage::in_memory();
    let new = new_session(&storage).await;
    let ninety_days = 90 * 24 * 3600;
    assert!((ninety_days - 60..=ninety_days).contains(&new.max_age));
    let cookie = session::session_cookie(&new.token, new.max_age);
    assert!(cookie.contains(&format!("Max-Age={}", new.max_age)));
}

/// Unknown, malformed, empty and hostile tokens are unauthenticated and never an
/// error (no 500, AU003-A3).
#[tokio::test]
async fn unknown_and_malformed_tokens_are_unauthenticated() {
    let storage = Storage::in_memory();
    token(&storage).await;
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
        assert!(authenticate(&storage, bad).await.is_none(), "{bad:?}");
    }
    assert_eq!(sessions(&storage).await, 1, "no row was touched");
}

/// Logout deletes the row; the old cookie is unauthenticated afterwards; other
/// sessions stay (AU003-A5).
#[tokio::test]
async fn logout_deletes_the_row_and_only_that_one() {
    let storage = Storage::in_memory();
    let a = token(&storage).await;
    let b = token(&storage).await;
    service::logout(&storage, Some(&a), "").await.unwrap();
    assert!(authenticate(&storage, &a).await.is_none());
    assert!(authenticate(&storage, &b).await.is_some());
    assert_eq!(sessions(&storage).await, 1);
}

/// Logout without a cookie, or with an unknown one, is harmless.
#[tokio::test]
async fn logout_without_a_valid_session_is_harmless() {
    let storage = Storage::in_memory();
    let a = token(&storage).await;
    service::logout(&storage, None, "").await.unwrap();
    service::logout(&storage, Some(&session::new_token().unwrap()), "")
        .await
        .unwrap();
    assert!(authenticate(&storage, &a).await.is_some());
}

/// Idle for 90 days minus a moment is valid; idle for 91 days is rejected and the
/// row is deleted.
#[tokio::test]
async fn idle_session_expires_after_ninety_days() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    time_travel(&storage, 89 * DAY).await;
    assert!(authenticate(&storage, &t).await.is_some());
    // The use above slid the expiry; 91 more idle days kill it.
    time_travel(&storage, 91 * DAY).await;
    assert!(authenticate(&storage, &t).await.is_none());
    assert_eq!(sessions(&storage).await, 0, "the expired row is deleted");
}

/// A session used within 90 days slides: `last_seen_at` moves and the new
/// `Max-Age` is reported once.
#[tokio::test]
async fn use_within_ninety_days_slides_the_expiry() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    time_travel(&storage, 60 * DAY).await;
    let found = authenticate(&storage, &t).await.unwrap();
    let max_age = found.refreshed_max_age.expect("stale session slides");
    let ninety_days = 90 * 24 * 3600;
    assert!(
        (ninety_days - 60..=ninety_days).contains(&max_age),
        "{max_age}"
    );
    let last_seen_at = the_session(&storage).await.last_seen_at;
    let idle = clock::now() - last_seen_at;
    assert!(idle < MINUTE, "last_seen_at moved to now");
    // Still valid 89 days after that use.
    time_travel(&storage, 89 * DAY).await;
    assert!(authenticate(&storage, &t).await.is_some());
}

/// Sliding happens at most once in a while: a fresh session and one seen half an
/// hour ago report no new `Max-Age`; one seen two days ago does once, not twice.
#[tokio::test]
async fn sliding_is_rate_limited() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    let first = authenticate(&storage, &t).await.unwrap();
    assert_eq!(first.refreshed_max_age, None);
    last_seen(&storage, 30 * MINUTE).await;
    let again = authenticate(&storage, &t).await.unwrap();
    assert_eq!(again.refreshed_max_age, None);
    last_seen(&storage, 2 * DAY).await;
    assert!(
        authenticate(&storage, &t)
            .await
            .unwrap()
            .refreshed_max_age
            .is_some()
    );
    assert_eq!(
        authenticate(&storage, &t).await.unwrap().refreshed_max_age,
        None
    );
}

/// The sliding update runs at most once a day (AU003): a session last seen three
/// hours ago is not refreshed, one last seen 25 hours ago is.
#[tokio::test]
async fn sliding_happens_at_most_once_a_day() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    last_seen(&storage, 3 * HOUR).await;
    let found = authenticate(&storage, &t).await.unwrap();
    assert!(found.refreshed_max_age.is_none(), "slid after 3 hours");
    last_seen(&storage, 25 * HOUR).await;
    let found = authenticate(&storage, &t).await.unwrap();
    assert!(
        found.refreshed_max_age.is_some(),
        "did not slide after 25 hours"
    );
}

/// A session used every 30 days still dies after one year, and its `Max-Age` never
/// reaches beyond the absolute limit (AU003-A2).
#[tokio::test]
async fn session_used_every_thirty_days_dies_after_one_year() {
    let storage = Storage::in_memory();
    let t = token(&storage).await;
    let year = 365 * 24 * 3600;
    for visit in 1..=12 {
        time_travel(&storage, 30 * DAY).await;
        let found = authenticate(&storage, &t).await;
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
    time_travel(&storage, 30 * DAY).await;
    assert!(authenticate(&storage, &t).await.is_none());
    assert_eq!(sessions(&storage).await, 0);
}

/// `purge_expired` deletes only expired sessions.
#[tokio::test]
async fn purge_deletes_only_expired_sessions() {
    let storage = Storage::in_memory();
    let old = token(&storage).await;
    time_travel(&storage, 80 * DAY).await;
    let young = token(&storage).await;
    time_travel(&storage, 20 * DAY).await; // old: 100 days, young: 20 days
    assert_eq!(purge_expired(&storage).await, 1);
    assert!(authenticate(&storage, &old).await.is_none());
    assert!(authenticate(&storage, &young).await.is_some());
}

/// The 21st session evicts the oldest; the newest 20 stay (AU003-A6).
#[tokio::test]
async fn the_21st_session_evicts_the_oldest() {
    let storage = Storage::in_memory();
    let mut tokens = Vec::new();
    for _ in 0..MAX_SESSIONS {
        tokens.push(token(&storage).await);
    }
    assert_eq!(sessions(&storage).await, MAX_SESSIONS);
    let newest = token(&storage).await;
    assert_eq!(sessions(&storage).await, MAX_SESSIONS);
    assert!(authenticate(&storage, &tokens[0]).await.is_none());
    assert!(authenticate(&storage, &tokens[1]).await.is_some());
    assert!(authenticate(&storage, &newest).await.is_some());
}

/// Logins in a loop never keep more than 20 sessions.
#[tokio::test]
async fn repeated_logins_keep_at_most_twenty_sessions() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for _ in 0..25 {
        login(&s, PASSWORD).await.unwrap();
    }
    assert_eq!(sessions(&storage).await, MAX_SESSIONS);
}

/// Many sessions created at the same time still end at the cap: transactions run one at a
/// time.
#[tokio::test]
async fn concurrent_session_creation_respects_the_cap() {
    let storage = Storage::in_memory();
    let mut tasks = Vec::new();
    for _ in 0..40 {
        let storage = storage.clone();
        tasks.push(tokio::spawn(async move { new_session(&storage).await }));
    }
    for task in tasks {
        task.await.unwrap();
    }
    assert_eq!(sessions(&storage).await, MAX_SESSIONS);
}

// ---- cleanup without a login (AU003-A6) ------------------------------------------

/// The IP of the login attempt that is older than a day.
const OLD_IP: &str = "198.51.100.1";
/// The IP of the login attempt that is younger than a day.
const NEW_IP: &str = "198.51.100.2";

/// Rows for the cleanup: an expired session, an 11 days old and a new one (both
/// valid, their tokens are returned), and login attempts 25 and 23 hours old.
async fn cleanup_rows(storage: &Storage) -> [String; 2] {
    token(storage).await;
    time_travel(storage, 80 * DAY).await;
    let used = token(storage).await;
    time_travel(storage, 10 * DAY).await;
    seed_failures(storage, OLD_IP, 1).await;
    time_travel(storage, 2 * HOUR).await;
    seed_failures(storage, NEW_IP, 1).await;
    time_travel(storage, 23 * HOUR).await;
    let new = token(storage).await;
    assert_eq!(
        (sessions(storage).await, all_failures(storage).await),
        (3, 2)
    );
    [used, new]
}

/// Asserts that exactly the expired rows of [`cleanup_rows`] are gone.
async fn assert_cleaned(storage: &Storage, valid: &[String; 2]) {
    assert_eq!(sessions(storage).await, 2);
    for t in valid {
        assert!(authenticate(storage, t).await.is_some());
    }
    assert_eq!(failures(storage, OLD_IP).await, 0);
    assert_eq!(failures(storage, NEW_IP).await, 1);
}

/// `cleanup` deletes expired sessions and attempts older than a day, and keeps valid
/// sessions and newer attempts; a second run changes nothing.
#[tokio::test]
async fn cleanup_deletes_only_expired_sessions_and_old_attempts() {
    let storage = Storage::in_memory();
    let valid = cleanup_rows(&storage).await;
    service::cleanup(&storage).await;
    assert_cleaned(&storage, &valid).await;
    service::cleanup(&storage).await;
    assert_cleaned(&storage, &valid).await;
}

/// The background loop does the same right after it starts, without any login. (That
/// it repeats every `CLEANUP_INTERVAL` is not tested: it needs a paused clock.)
#[tokio::test]
async fn background_loop_cleans_up_expired_sessions_without_a_login() {
    let storage = Storage::in_memory();
    let valid = cleanup_rows(&storage).await;
    background::spawn(storage.clone(), std::sync::Arc::new(RecordingPush::new()));
    let cleaned = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while sessions(&storage).await != 2 || all_failures(&storage).await != 1 {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(cleaned.is_ok(), "the loop did not clean up in 10 seconds");
    assert_cleaned(&storage, &valid).await;
}
