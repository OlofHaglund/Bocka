//! The records of the login in the storage (APP010, `design/storage.md` "The login"): what
//! belongs together changes together, unreadable records open nothing and are not quoted,
//! the limits hold with a wrong clock, and the check for a database of an older version.

use std::{process::Command, time::Duration};

use axum::http::StatusCode;
use sqlx::PgPool;

use super::{harness::*, *};
use crate::{
    auth::{cli, session::MAX_SESSIONS},
    reminders::{
        keys,
        store::{self, SUBSCRIPTIONS},
    },
    storage::{
        ReadText as _, StorageError, WriteText as _,
        file::{Storage, Writing},
        memory::Memory,
    },
};

/// Stands for something private in a record that can't be read.
const MARK: &str = "walrus-4712";
/// The length of the longest life of a session.
const YEAR: i64 = 365 * DAY;

/// The push address of test device `n`.
fn device(n: usize) -> String {
    format!("https://fcm.googleapis.com/fcm/send/device{n:02}")
}

/// Stores the push subscription of device `n`.
async fn subscribe(pool: &PgPool, n: usize) {
    let key = keys::load_or_create(pool).await.unwrap().public;
    store::save(
        &storage_of(pool),
        &device(n),
        &key,
        "AAAAAAAAAAAAAAAAAAAAAA",
    )
    .await
    .unwrap();
}

/// The push addresses that are stored, in order.
async fn devices(pool: &PgPool) -> Vec<String> {
    let all = stored_texts(pool, &SUBSCRIPTIONS).await;
    all.into_iter().map(|(endpoint, _)| endpoint).collect()
}

/// Everything that belongs to the login: password, sessions and subscriptions.
async fn login_records(pool: &PgPool) -> [Vec<(String, String)>; 3] {
    [
        stored_texts(pool, &instance::OWNER).await,
        stored_texts(pool, &SESSIONS).await,
        stored_texts(pool, &SUBSCRIPTIONS).await,
    ]
}

/// A set-up instance with two sessions and the subscriptions of the devices 1 and 2; returns
/// the token of the first session.
async fn two_devices(pool: &PgPool) -> (AuthState, String) {
    let s = state_of(pool);
    let token = set_up(&s).await.token;
    new_session(pool).await;
    subscribe(pool, 1).await;
    subscribe(pool, 2).await;
    (s, token)
}

// ---- all or nothing ------------------------------------------------------------------

/// Logging out ends the session and removes the subscription of this device.
#[sqlx::test]
async fn logout_removes_the_session_and_the_subscription(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    service::logout(&s.storage, Some(&token), &device(1))
        .await
        .unwrap();
    assert_eq!(sessions(&pool).await, 1);
    assert!(authenticate(&pool, &token).await.is_none());
    assert_eq!(devices(&pool).await, [device(2)]);
}

/// Logging out the others ends their sessions and removes their subscriptions.
#[sqlx::test]
async fn logout_others_removes_the_other_sessions_and_subscriptions(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    service::logout_others(&s, Some(&token), &device(1), IP)
        .await
        .unwrap();
    assert_eq!(sessions(&pool).await, 1);
    assert!(authenticate(&pool, &token).await.is_some());
    assert_eq!(devices(&pool).await, [device(1)]);
}

/// A password change ends every session but its new one and removes every subscription.
#[sqlx::test]
async fn a_password_change_removes_all_sessions_and_subscriptions(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    let new = change(&s, &token).await.unwrap();
    assert_eq!(sessions(&pool).await, 1);
    assert!(authenticate(&pool, &new.token).await.is_some());
    assert!(devices(&pool).await.is_empty());
}

/// The reset removes the password, every session and every subscription, and nothing else:
/// the failed logins stay, so it doesn't free a blocked IP.
#[sqlx::test]
async fn a_reset_removes_the_password_all_sessions_and_subscriptions(pool: PgPool) {
    two_devices(&pool).await;
    seed_failures(&pool, IP, 3).await;
    let outcome = cli::reset_password(&storage_of(&pool)).await.unwrap();
    assert_eq!(outcome.sessions_ended, 2);
    assert_eq!(login_records(&pool).await, [vec![], vec![], vec![]]);
    assert_eq!(failures(&pool, IP).await, 3);
}

/// Changes the password to [`OTHER_PASSWORD`] with the session `token`.
async fn change(s: &AuthState, token: &str) -> Result<NewSession, AuthError> {
    let new = OTHER_PASSWORD;
    service::change_password(s, Some(token), PASSWORD, new, new, IP).await
}

/// Logging out the others removes the subscriptions last. When one can't be read, the call
/// fails and the sessions, ended before, are as they were.
#[sqlx::test]
async fn a_failure_halfway_ends_no_session(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    make_unreadable(&pool, SUBSCRIPTIONS.name(), device(3)).await;
    let before = login_records(&pool).await;
    let error = service::logout_others(&s, Some(&token), "", IP)
        .await
        .unwrap_err();
    assert_eq!(error.code(), "server");
    assert_names_only(&error, SUBSCRIPTIONS.name());
    assert_eq!(login_records(&pool).await, before);
    assert!(authenticate(&pool, &token).await.is_some());
    assert!(login(&s, PASSWORD).await.is_ok());
}

// ---- records that can't be read ------------------------------------------------------

/// Checks that an error names the table and quotes neither a key nor a value.
fn assert_names_only(error: &AuthError, table: &str) {
    for text in [error.to_string(), format!("{error:?}")] {
        assert!(text.contains(table), "{table} is not in {text}");
        for private in [MARK, "https://", "$argon2"] {
            assert!(!text.contains(private), "{private} is in {text}");
        }
    }
}

/// Stores a record that can't be read under `key`, in place of the one there.
async fn make_unreadable(pool: &PgPool, table: &'static str, key: String) {
    change_stored(pool, move |tx| tx.put_text(table, &key, MARK)).await;
}

/// A password change removes every other session and every subscription, also those that
/// can't be read.
#[sqlx::test]
async fn a_password_change_removes_unreadable_records(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    let other = new_session(&pool).await.token;
    make_unreadable(&pool, SESSIONS.name(), session::key(&other)).await;
    make_unreadable(&pool, SUBSCRIPTIONS.name(), device(3)).await;
    let new = change(&s, &token).await.unwrap();
    assert_eq!(sessions(&pool).await, 1);
    assert!(authenticate(&pool, &new.token).await.is_some());
    assert!(devices(&pool).await.is_empty());
    assert!(login(&s, OTHER_PASSWORD).await.is_ok());
}

/// An unreadable session stops the login, and no new session is created. Unreadable passwords,
/// sessions and subscriptions together don't stop the reset, the way out of this: it counts
/// all sessions, and setup and login work afterwards.
#[sqlx::test]
async fn a_reset_helps_when_no_record_can_be_read(pool: PgPool) {
    let (s, token) = two_devices(&pool).await;
    make_unreadable(&pool, SESSIONS.name(), session::key(&token)).await;
    let before = login_records(&pool).await;
    let error = login(&s, PASSWORD).await.unwrap_err();
    assert_eq!(error.code(), "server");
    assert_names_only(&error, SESSIONS.name());
    assert_eq!(login_records(&pool).await, before);

    let owner = instance::OWNER.name();
    make_unreadable(&pool, owner, instance::PASSWORD_KEY.to_owned()).await;
    make_unreadable(&pool, SUBSCRIPTIONS.name(), device(1)).await;
    let outcome = cli::reset_password(&s.storage).await.unwrap();
    assert_eq!(outcome.sessions_ended, 2, "the unreadable one counts too");
    assert_eq!(login_records(&pool).await, [vec![], vec![], vec![]]);
    let new = service::setup(&s, OTHER_PASSWORD, OTHER_PASSWORD, IP, None)
        .await
        .unwrap();
    assert!(authenticate(&pool, &new.token).await.is_some());
    assert!(login(&s, OTHER_PASSWORD).await.is_ok());
}

/// A pool that is never connected: for tests that need no database.
fn no_database() -> PgPool {
    PgPool::connect_lazy("postgres://nobody@127.0.0.1:1/none").unwrap()
}

/// Password records that can't be read: no JSON, cut off, and other JSON.
fn unreadable_passwords() -> [String; 3] {
    [
        MARK.to_owned(),
        format!(r#"{{"hash":"{MARK}"#),
        format!(r#"{{"hash":{{"{MARK}":1}},"changed_at":"{MARK}"}}"#),
    ]
}

/// A password that can't be read is not "no password": `/setup` stays closed, over HTTP and in
/// the service, nobody logs in, and the record stays. The log lines of this test are read by
/// [`the_log_does_not_quote_an_unreadable_password`].
#[tokio::test]
async fn an_unreadable_password_opens_nothing() {
    use crate::auth::api::{Login, Setup};
    use leptos::server_fn::ServerFn;
    for text in unreadable_passwords() {
        let storage = Storage::in_memory();
        let stored = text.clone();
        storage
            .write(move |tx| tx.put_text(instance::OWNER.name(), instance::PASSWORD_KEY, &stored))
            .await
            .unwrap();
        let s = AuthState::new(no_database(), storage.clone(), false).unwrap();
        let options = leptos::prelude::LeptosOptions::builder()
            .output_name("bocka")
            .site_root("target/site")
            .build();
        let router = crate::router::build(s.clone(), options);
        for path in ["/setup", "/"] {
            let reply = send(&router, Call::get(path)).await;
            assert!(redirects_to(&reply, "/login"), "{path}: {}", reply.status);
        }
        let form = format!("username=owner&password={0}&repeat={0}", enc(PASSWORD));
        for path in [Setup::PATH, Login::PATH] {
            let reply = send(&router, Call::post(path, form.clone())).await;
            assert!(reply.location().ends_with("error=server"), "{path}");
            assert_eq!(reply.session_token(), None, "{path}");
            assert!(!reply.body.contains(MARK), "{path}: {}", reply.body);
        }
        let setup = service::setup(&s, PASSWORD, PASSWORD, IP, None).await;
        for result in [setup, login(&s, PASSWORD).await] {
            assert_names_only(&result.unwrap_err(), "owner");
        }
        let (password, sessions) = storage
            .read(|tx| {
                let password = tx.get_text(instance::OWNER.name(), instance::PASSWORD_KEY)?;
                Ok::<_, StorageError>((password, tx.all_texts(SESSIONS.name())?))
            })
            .await
            .unwrap();
        assert_eq!(password, Some(text));
        assert_eq!(sessions, []);
    }
}

/// Runs [`an_unreadable_password_opens_nothing`] in a process of its own to read what it logs:
/// the name of the table, and nothing of the record or the typed password.
#[test]
fn the_log_does_not_quote_an_unreadable_password() {
    // The path of this module without the name of the crate, which the test names don't have.
    let (_, module) = module_path!().split_once("::").unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--nocapture"])
        .arg(format!("{module}::an_unreadable_password_opens_nothing"))
        .output()
        .unwrap();
    let log = [output.stdout, output.stderr].concat();
    let log = String::from_utf8_lossy(&log);
    assert!(output.status.success() && log.contains("1 passed"), "{log}");
    for line in ["setup state lookup failed", "login failed (server)"] {
        assert!(log.contains(line), "{line:?} is not in the log: {log}");
    }
    assert!(
        log.contains(r#"a record in "owner" can't be read"#),
        "{log}"
    );
    assert!(!log.contains(MARK) && !log.contains(PASSWORD), "{log}");
}

/// A session that can't be read is no session. The error doesn't quote it.
#[sqlx::test]
async fn an_unreadable_session_is_not_logged_in(pool: PgPool) {
    let token = set_up_and_log_in(&pool).await;
    make_unreadable(&pool, SESSIONS.name(), session::key(&token)).await;
    let error = session::authenticate(&storage_of(&pool), &token)
        .await
        .unwrap_err();
    assert_names_only(&error, "sessions");
    let reply = send(&app(&pool), Call::get("/").session(&token)).await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.status);
}

/// `/healthz` is 200 when both the database and the storage answer, and 503 with an empty body
/// when either fails.
#[sqlx::test]
async fn healthz_fails_when_the_database_or_the_storage_fails(pool: PgPool) {
    let router = app(&pool);
    let health = async || {
        let reply = send(&router, Call::get("/healthz")).await;
        assert_eq!(reply.body, "");
        reply.status
    };
    assert_eq!(health().await, StatusCode::OK);
    let unreadable =
        |tx: &mut Writing| tx.put_text(instance::OWNER.name(), instance::PASSWORD_KEY, MARK);
    change_stored(&pool, unreadable).await;
    assert_eq!(health().await, StatusCode::SERVICE_UNAVAILABLE);
    mark_set_up(&pool).await;
    assert_eq!(health().await, StatusCode::OK);
    pool.close().await;
    assert_eq!(health().await, StatusCode::SERVICE_UNAVAILABLE);
}

// ---- limits and times ----------------------------------------------------------------

/// The clock was moved back: every session is from the future and looks newer than the new
/// one. The new one is kept all the same, and the oldest of the others goes.
#[sqlx::test]
async fn a_new_session_is_kept_when_the_others_are_from_the_future(pool: PgPool) {
    let mut tokens = Vec::new();
    for _ in 0..MAX_SESSIONS {
        tokens.push(new_session(&pool).await.token);
    }
    change_sessions(&pool, |session| session.created_at += 30 * DAY).await;
    let new = new_session(&pool).await.token;
    assert_eq!(sessions(&pool).await, MAX_SESSIONS);
    assert!(authenticate(&pool, &new).await.is_some());
    assert!(authenticate(&pool, &tokens[0]).await.is_none());
    for token in &tokens[1..] {
        assert!(authenticate(&pool, token).await.is_some());
    }
}

/// The same for push subscriptions, also when the saved one is one of the ten.
#[sqlx::test]
async fn a_new_subscription_is_kept_when_the_others_are_from_the_future(pool: PgPool) {
    for n in 1..=store::MAX_SUBSCRIPTIONS {
        subscribe(&pool, n).await;
    }
    change_stored(&pool, |tx| {
        for (endpoint, mut stored) in tx.all(&SUBSCRIPTIONS)? {
            stored.saved_at += 30 * DAY;
            tx.put(&SUBSCRIPTIONS, &endpoint, &stored)?;
        }
        Ok(())
    })
    .await;
    let kept = |numbers: std::ops::RangeInclusive<usize>| numbers.map(device).collect::<Vec<_>>();
    subscribe(&pool, 1).await;
    assert_eq!(devices(&pool).await, kept(1..=10), "saved again");
    // Now device 1 has the only time that is not in the future, so it is the oldest.
    subscribe(&pool, 11).await;
    assert_eq!(devices(&pool).await, kept(2..=11));
}

/// A session that is used is extended to 90 days from now, but never beyond 365 days after it
/// was created.
#[sqlx::test]
async fn a_session_is_never_extended_beyond_a_year(pool: PgPool) {
    let token = new_session(&pool).await.token;
    for (age, left) in [(200, 90), (274, 90), (276, 89), (300, 65), (364, 1)] {
        let created_at = clock::now() - age * DAY;
        change_sessions(&pool, move |session| {
            session.created_at = created_at;
            session.last_seen_at = clock::now() - 2 * DAY;
            session.expires_at = clock::now() + MINUTE;
        })
        .await;
        let found = authenticate(&pool, &token).await.unwrap();
        let max_age = found.refreshed_max_age.unwrap();
        let days = left * DAY / clock::SECOND;
        assert!(
            (days - 60..=days).contains(&max_age),
            "day {age}: {max_age}"
        );
        let all = storage_of(&pool).read(|tx| tx.all(&SESSIONS)).await;
        let expires_at = all.unwrap()[0].1.expires_at;
        assert!(expires_at <= created_at + YEAR, "day {age}");
        assert_eq!(expires_at == created_at + YEAR, left < 90, "day {age}");
    }
}

/// Opening pages with a fresh session writes nothing: the requests are answered while another
/// transaction is open, which any write would have to wait for.
#[sqlx::test]
async fn opening_a_page_with_a_fresh_session_writes_nothing(pool: PgPool) {
    let token = set_up_and_log_in(&pool).await;
    let before = login_records(&pool).await;
    let router = app(&pool);
    let (opened, is_opened) = std::sync::mpsc::channel();
    let (finish, may_finish) = std::sync::mpsc::channel::<()>();
    let storage = storage_of(&pool);
    let writing = tokio::spawn(async move {
        storage
            .write(move |_| {
                opened.send(()).unwrap();
                // An error when the test failed and dropped the other end.
                let _ = may_finish.recv_timeout(Duration::from_secs(100));
                Ok::<_, StorageError>(())
            })
            .await
    });
    tokio::task::spawn_blocking(move || is_opened.recv().unwrap())
        .await
        .unwrap();
    for path in ["/", "/settings", "/?view=all"] {
        // Fails after `REQUEST_TIMEOUT` when it waits.
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
    }
    finish.send(()).unwrap();
    writing.await.unwrap().unwrap();
    assert_eq!(login_records(&pool).await, before);
}

/// Some time, for the tests that pass it to the logic.
const NOW: i64 = 1_800_000_000 * clock::SECOND;

/// Failures from `ip` that happened at `times`.
fn fail_at(tx: &mut Memory, ip: &str, times: impl IntoIterator<Item = i64>) {
    for at in times {
        throttle::record_login_failure(tx, ip, at).unwrap();
    }
}

/// Ten failures within 15 minutes block their IP and no other; those that are 15 minutes old
/// don't count.
#[test]
fn failures_count_per_ip() {
    let mut tx = Memory::default();
    let edge = NOW - throttle::IP_WINDOW_MINUTES * MINUTE;
    fail_at(&mut tx, "192.0.2.1", [edge; 50]);
    fail_at(&mut tx, "192.0.2.1", [edge + 1; 9]);
    assert!(!throttle::login_blocked(&tx, "192.0.2.1", NOW).unwrap());
    fail_at(&mut tx, "192.0.2.1", [NOW]);
    assert!(throttle::login_blocked(&tx, "192.0.2.1", NOW).unwrap());
    assert!(!throttle::login_blocked(&tx, "192.0.2.10", NOW).unwrap());
    let later = NOW + 1;
    assert!(!throttle::login_blocked(&tx, "192.0.2.1", later).unwrap());
}

/// A hundred failures within an hour block every IP, however they are spread; those that are an
/// hour old don't count.
#[test]
fn failures_count_in_total() {
    let mut tx = Memory::default();
    let edge = NOW - throttle::TOTAL_WINDOW_MINUTES * MINUTE;
    fail_at(&mut tx, "192.0.2.1", [edge; 100]);
    // Too old for the limit of their own IP, so only the total can block.
    fail_at(&mut tx, "192.0.2.1", [edge + 1; 90]);
    fail_at(&mut tx, "192.0.2.2", [edge + 1; 9]);
    for ip in ["192.0.2.1", "192.0.2.2", "192.0.2.3"] {
        assert!(!throttle::login_blocked(&tx, ip, NOW).unwrap(), "{ip}");
    }
    fail_at(&mut tx, "192.0.2.4", [NOW]);
    for ip in ["192.0.2.1", "192.0.2.2", "192.0.2.3"] {
        assert!(throttle::login_blocked(&tx, ip, NOW).unwrap(), "{ip}");
        assert!(!throttle::login_blocked(&tx, ip, NOW + 1).unwrap(), "{ip}");
    }
}

/// The purge removes the times that are more than a day old, one by one, and an IP without
/// any left, since an IP address is personal data.
#[test]
fn the_purge_removes_only_failures_older_than_a_day() {
    let mut tx = Memory::default();
    let (old, young) = (NOW - DAY - 1, NOW - DAY);
    fail_at(&mut tx, "192.0.2.1", [old, old, young, NOW]);
    fail_at(&mut tx, "192.0.2.2", [old]);
    fail_at(&mut tx, "192.0.2.3", [young]);
    assert_eq!(throttle::purge_old(&mut tx, NOW).unwrap(), 3);
    let left = tx.all(&FAILURES).unwrap();
    let want = [
        ("192.0.2.1".to_owned(), vec![young, NOW]),
        ("192.0.2.3".to_owned(), vec![young]),
    ];
    assert_eq!(left, want);
    assert_eq!(throttle::purge_old(&mut tx, NOW).unwrap(), 0);
}

// ---- a database of an older version (APP010-A5) --------------------------------------

/// Only a password in Postgres and none in the storage means an older version, whose tasks
/// would be behind an open `/setup`.
#[sqlx::test]
async fn a_password_in_postgres_alone_means_an_older_version(pool: PgPool) {
    let storage = storage_of(&pool);
    let is_older = async || {
        let older = instance::is_from_older_version(&pool, &storage).await;
        older.unwrap()
    };
    assert!(!is_older().await, "a new instance");
    mark_set_up(&pool).await;
    assert!(!is_older().await, "a set-up instance");
    // What the older version stored; the app itself no longer writes this column.
    sqlx::query("UPDATE instance SET password_hash = 'old-hash' WHERE id = 1")
        .execute(&pool)
        .await
        .unwrap();
    assert!(!is_older().await, "the storage has a password too");
    cli::reset_password(&storage).await.unwrap();
    assert!(is_older().await, "only the old password is left");
}

/// When the password in the storage can't be read, the check fails, so the server doesn't
/// start as if there were none.
#[sqlx::test]
async fn the_check_for_an_older_version_fails_on_an_unreadable_password(pool: PgPool) {
    change_stored(&pool, |tx| {
        tx.put_text(instance::OWNER.name(), instance::PASSWORD_KEY, MARK)
    })
    .await;
    let result = instance::is_from_older_version(&pool, &storage_of(&pool)).await;
    assert_names_only(&result.unwrap_err(), "owner");
}
