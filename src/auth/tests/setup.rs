//! AU006 first-run setup: password rules, one winner among racing requests,
//! refusal after setup, throttling and "no hashing before the checks".

use std::time::Duration;

use crate::storage::file::Storage;

use super::{harness::new_session, *};

/// Setup attempt with the same password twice.
async fn setup_with(s: &AuthState, password: &str) -> Result<NewSession, AuthError> {
    service::setup(s, password, password, IP, None).await
}

/// A fresh database is not set up: no hash, no session.
#[tokio::test]
async fn fresh_instance_is_not_set_up() {
    let storage = Storage::in_memory();
    assert!(!instance::is_set_up(&storage).await.unwrap());
    assert_eq!(stored_hash(&storage).await, None);
    assert_eq!(sessions(&storage).await, 0);
}

/// 11 characters are refused (`pw_short`) and nothing is stored.
#[tokio::test]
async fn eleven_characters_are_refused_and_nothing_is_stored() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    assert_eq!(code(setup_with(&s, &"a".repeat(11)).await), "pw_short");
    assert_eq!(stored_hash(&storage).await, None);
    assert_eq!(sessions(&storage).await, 0);
}

/// The lower bound, 12 characters, is accepted.
#[tokio::test]
async fn twelve_characters_are_accepted() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    assert!(setup_with(&s, &"a".repeat(12)).await.is_ok());
    assert!(stored_hash(&storage).await.is_some());
}

/// The upper bound, 128 characters, is accepted (and can log in).
#[tokio::test]
async fn one_hundred_twenty_eight_characters_are_accepted() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let long = "b".repeat(128);
    assert!(setup_with(&s, &long).await.is_ok());
    assert!(login(&s, &long).await.is_ok());
}

/// 129 characters are refused (`pw_long`) without hashing; nothing is stored.
#[tokio::test]
async fn one_hundred_twenty_nine_characters_are_refused_without_hashing() {
    let storage = Storage::in_memory();
    let s = state_that_cannot_hash(storage.clone());
    let result = tokio::time::timeout(Duration::from_secs(5), setup_with(&s, &"a".repeat(129)))
        .await
        .expect("must be refused before hashing");
    assert_eq!(code(result), "pw_long");
    // A multi-megabyte password is refused the same way.
    let huge = "a".repeat(5 * 1024 * 1024);
    assert_eq!(code(setup_with(&s, &huge).await), "pw_long");
    assert_eq!(stored_hash(&storage).await, None);
    assert_eq!(sessions(&storage).await, 0);
}

/// Length counts characters, not bytes: 12 euro signs are fine.
#[tokio::test]
async fn length_counts_characters_not_bytes() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    assert!(setup_with(&s, &"€".repeat(12)).await.is_ok());
}

/// A repeat that differs is refused (`mismatch`), also when it differs only in case
/// or by a trailing space; nothing is stored.
#[tokio::test]
async fn a_repeat_that_differs_is_refused() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    for repeat in [
        OTHER_PASSWORD,
        "Correct horse battery",
        "correct horse battery ",
        "",
    ] {
        let result = service::setup(&s, PASSWORD, repeat, IP, None).await;
        assert_eq!(code(result), "mismatch", "{repeat:?}");
    }
    assert_eq!(stored_hash(&storage).await, None);
    assert_eq!(sessions(&storage).await, 0);
}

/// A valid setup stores an argon2id hash (never the password), creates exactly
/// one session with a 90-day lifetime, and the password logs in afterwards.
#[tokio::test]
async fn valid_setup_stores_an_argon2id_hash_and_one_session() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let new = set_up(&s).await;
    let hash = stored_hash(&storage).await.unwrap();
    assert!(hash.starts_with("$argon2id$"), "{hash}");
    assert!(!hash.contains(PASSWORD));
    assert_eq!(sessions(&storage).await, 1);
    assert!(authenticate(&storage, &new.token).await.is_some());
    let ninety_days = 90 * 24 * 3600;
    assert!(
        (ninety_days - 60..=ninety_days).contains(&new.max_age),
        "{}",
        new.max_age
    );
    assert!(login(&s, PASSWORD).await.is_ok());
}

/// Setup removes a session cookie the browser presented (AU002-A4 applies to setup
/// too): the old token stops working and a different one is issued.
#[tokio::test]
async fn setup_replaces_a_presented_session_token() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let planted = new_session(&storage).await.token;
    let new = service::setup(&s, PASSWORD, PASSWORD, IP, Some(&planted))
        .await
        .unwrap();
    assert_ne!(new.token, planted);
    assert!(authenticate(&storage, &planted).await.is_none());
    assert!(authenticate(&storage, &new.token).await.is_some());
    assert_eq!(sessions(&storage).await, 1);
}

/// After setup a second setup (with a different, valid password) changes nothing:
/// the hash and the sessions stay, the old password still works, the new does not.
#[tokio::test]
async fn setup_after_setup_changes_nothing() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    let hash = stored_hash(&storage).await;
    let result = setup_with(&s, OTHER_PASSWORD).await;
    assert_eq!(code(result), "already_set_up");
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(sessions(&storage).await, 1);
    assert!(login(&s, PASSWORD).await.is_ok());
    assert_eq!(code(login(&s, OTHER_PASSWORD).await), "invalid");
}

/// A setup refused because a password exists happens before any hashing and counts
/// as a failure of the IP (AU006-A2, A4).
#[tokio::test]
async fn refused_setup_is_not_hashed_and_counts_as_a_failure() {
    let storage = Storage::in_memory();
    set_up(&state(storage.clone())).await;
    let s = state_that_cannot_hash(storage.clone());
    let result = tokio::time::timeout(Duration::from_secs(5), setup_with(&s, OTHER_PASSWORD))
        .await
        .expect("must be refused before hashing");
    assert_eq!(code(result), "already_set_up");
    assert_eq!(failures(&storage, IP).await, 1);
}

/// Refused setups are throttled with the login failures: after 10 from one IP the
/// next is `throttled`; another IP still gets `already_set_up`.
#[tokio::test]
async fn refused_setups_are_throttled_per_ip() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    set_up(&s).await;
    for _ in 0..10 {
        assert_eq!(code(setup_with(&s, OTHER_PASSWORD).await), "already_set_up");
    }
    assert_eq!(code(setup_with(&s, OTHER_PASSWORD).await), "throttled");
    let elsewhere = service::setup(&s, OTHER_PASSWORD, OTHER_PASSWORD, "198.51.100.9", None).await;
    assert_eq!(code(elsewhere), "already_set_up");
    // The shared counter also blocks the login of that IP.
    assert_eq!(code(login(&s, PASSWORD).await), "throttled");
}

/// Racing setups with different passwords: exactly one wins and is stored, all
/// others are refused with `already_set_up`, none fails with a server error, and
/// exactly one session exists (AU006-A2).
#[tokio::test]
async fn concurrent_setups_have_exactly_one_winner() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let mut tasks = Vec::new();
    for i in 0..8 {
        let s = s.clone();
        tasks.push(tokio::spawn(async move {
            let password = format!("racing password number {i}");
            let ip = format!("203.0.113.{}", 100 + i);
            let result = service::setup(&s, &password, &password, &ip, None).await;
            (password, result)
        }));
    }
    let mut winners = Vec::new();
    for task in tasks {
        let (password, result) = tokio::time::timeout(Duration::from_secs(60), task)
            .await
            .expect("deadlock")
            .unwrap();
        match result {
            Ok(_) => winners.push(password),
            Err(e) => assert_eq!(e.code(), "already_set_up", "no 500 for the losers: {e}"),
        }
    }
    assert_eq!(winners.len(), 1, "{winners:?}");
    assert_eq!(sessions(&storage).await, 1);
    assert!(login(&s, &winners[0]).await.is_ok());
}

/// The error texts of a refused setup never contain the submitted password
/// (AU006-A6); the page shows fixed texts only.
#[tokio::test]
async fn setup_errors_do_not_contain_the_password() {
    let storage = Storage::in_memory();
    let s = state(storage.clone());
    let secret = "s3cret-but-mismatching";
    let result = service::setup(&s, secret, "different repeat value", IP, None).await;
    let err = result.unwrap_err();
    assert!(!err.to_string().contains(secret));
    assert!(!format!("{err:?}").contains(secret));
    assert!(!crate::auth::messages::error_message(err.code()).contains(secret));
}
