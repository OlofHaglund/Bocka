//! Tests for the single-owner auth stories (AU002 login, AU003
//! sessions, AU006 first-run setup, AU007 change password, AU008 command-line
//! reset) and their abuse cases, written from `user-stories/` and
//! `design/login-screen.md`. Each test has its own empty
//! storage in memory.
//!
//! This file holds the shared helpers. Tests by subject: [`setup`], [`login`],
//! [`sessions`], [`change_password`], [`cli`] and [`http`] (the real router
//! called in-process; its harness is [`harness`], also used by the task tests, as are
//! the tasks of [`data`]).
//! [`while_checking`] has what changes during a password check, and [`stored_records`] the
//! records in the storage: together or not at all, unreadable ones, limits.
//! [`origin_guard`] checks that every state-changing endpoint has the `Origin` check.
//! [`sync`] has `POST /sync` and the pages for a browser that works on a copy (APP010).
//!
//! Time travel: stored timestamps of sessions and attempts are moved back
//! ([`time_travel`]). "Not hashed" checks use the verification counter of the
//! password service or a service with no permits (any hashing would hang).

pub(crate) mod data;
pub(crate) mod harness;

mod change_password;
mod cli;
mod headers;
mod http;
mod local;
mod login;
mod origin_guard;
mod sessions;
mod setup;
mod stored_records;
mod sync;
mod while_checking;

use std::sync::Arc;

use crate::storage::file::Storage;

use self::harness::{change_sessions, change_stored, state_of, stored_texts};
use super::{
    error::AuthError,
    instance,
    password::PasswordService,
    service::{self, AuthState},
    session::{self, Authenticated, NewSession, SESSIONS},
    throttle::{self, FAILURES},
};
use crate::{
    clock::{self, DAY, MINUTE},
    storage::{Read as _, Write as _},
};

/// One hour, for [`time_travel`].
const HOUR: i64 = 60 * MINUTE;

/// A valid password (12 to 128 characters).
const PASSWORD: &str = "correct horse battery";
/// A second valid password, for changes.
const OTHER_PASSWORD: &str = "another staple horse 42";
/// A wrong, but well-formed, password.
const WRONG: &str = "wrong horse battery!!";
/// The client IP of most tests.
const IP: &str = "203.0.113.5";

/// A fresh state on `storage` (proxy headers not trusted).
fn state(storage: Storage) -> AuthState {
    state_of(&storage)
}

/// A state whose password service has no permits: any argon2 work would wait
/// forever, so a call that returns proves it did not hash.
fn state_that_cannot_hash(storage: Storage) -> AuthState {
    AuthState {
        passwords: Arc::new(PasswordService::with_permits(0).unwrap()),
        ..state_of(&storage)
    }
}

/// Runs first-run setup with [`PASSWORD`] and returns the new session.
async fn set_up(s: &AuthState) -> NewSession {
    service::setup(s, PASSWORD, PASSWORD, IP, None)
        .await
        .unwrap()
}

/// Logs in with `password` from [`IP`], without a presented session cookie.
async fn login(s: &AuthState, password: &str) -> Result<NewSession, AuthError> {
    service::login(s, password, IP, None).await
}

/// The error code of a failed result (panics on success).
fn code<T: std::fmt::Debug>(result: Result<T, AuthError>) -> &'static str {
    result.expect_err("expected an error").code()
}

/// Number of stored sessions.
async fn sessions(storage: &Storage) -> usize {
    stored_texts(storage, &SESSIONS).await.len()
}

/// The stored password hash (`None`: not set up).
async fn stored_hash(storage: &Storage) -> Option<String> {
    storage.read(instance::password_hash).await.unwrap()
}

/// The session of `token` as a request would find it.
async fn authenticate(storage: &Storage, token: &str) -> Option<Authenticated> {
    session::authenticate(storage, token).await.unwrap()
}

/// The recorded login failures: every IP with its times.
async fn failure_times(storage: &Storage) -> Vec<(String, Vec<i64>)> {
    storage.read(|tx| tx.all(&FAILURES)).await.unwrap()
}

/// Number of recorded login failures of `ip`.
async fn failures(storage: &Storage, ip: &str) -> usize {
    let all = failure_times(storage).await;
    all.iter()
        .find(|(key, _)| key == ip)
        .map_or(0, |(_, times)| times.len())
}

/// Number of recorded login failures from any IP.
async fn all_failures(storage: &Storage) -> usize {
    let all = failure_times(storage).await;
    all.iter().map(|(_, times)| times.len()).sum()
}

/// Whether an attempt from `ip` is refused now.
async fn blocked(storage: &Storage, ip: &'static str) -> bool {
    storage
        .read(move |tx| throttle::login_blocked(tx, ip, clock::now()))
        .await
        .unwrap()
}

/// Records `n` failures from `ip` directly (cheaper than `n` argon2 verifications).
async fn seed_failures(storage: &Storage, ip: &'static str, n: usize) {
    change_stored(storage, move |tx| {
        (0..n).try_for_each(|_| throttle::record_login_failure(tx, ip, clock::now()))
    })
    .await;
}

/// Records `n` failures from `n` different IPs (`10.0.x.y`).
async fn seed_failures_from_many_ips(storage: &Storage, n: usize) {
    change_stored(storage, move |tx| {
        (1..=n).try_for_each(|g| {
            let ip = format!("10.0.{}.{}", g / 250, g % 250);
            throttle::record_login_failure(tx, &ip, clock::now())
        })
    })
    .await;
}

/// Moves every stored time of every session and attempt back by `time`.
async fn time_travel(storage: &Storage, time: i64) {
    change_sessions(storage, move |session| {
        session.created_at -= time;
        session.last_seen_at -= time;
        session.expires_at -= time;
    })
    .await;
    change_stored(storage, move |tx| {
        for (ip, times) in tx.all(&FAILURES)? {
            let earlier: Vec<i64> = times.iter().map(|at| at - time).collect();
            tx.put(&FAILURES, &ip, &earlier)?;
        }
        Ok(())
    })
    .await;
}

/// Moves the last use of every session to `ago` before now.
async fn last_seen(storage: &Storage, ago: i64) {
    let at = clock::now() - ago;
    change_sessions(storage, move |session| session.last_seen_at = at).await;
}
