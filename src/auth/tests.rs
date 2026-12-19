//! Database-backed tests for the single-owner auth stories (AU002 login, AU003
//! sessions, AU006 first-run setup, AU007 change password, AU008 command-line
//! reset) and their abuse cases, written from `user-stories/` and
//! `design/login-screen.md`. Each `#[sqlx::test]` gets its own freshly migrated
//! database (`instance` row with no password, nothing else).
//!
//! This file holds the shared helpers. Tests by subject: [`setup`], [`login`],
//! [`sessions`], [`change_password`], [`cli`] and [`http`] (the real router
//! called in-process; its harness is [`harness`], also used by the task tests).
//! [`origin_guard`] checks that every state-changing endpoint has the `Origin` check.
//!
//! Time travel: stored timestamps of sessions and attempts are moved back in SQL
//! ([`time_travel`]). "Not hashed" checks use the verification counter of the
//! password service or a service with no permits (any hashing would hang).

pub(crate) mod harness;

mod change_password;
mod cli;
mod headers;
mod http;
mod login;
mod origin_guard;
mod sessions;
mod setup;

use std::sync::Arc;

use sqlx::PgPool;

use super::{
    error::AuthError,
    password::PasswordService,
    service::{self, AuthState},
    session::NewSession,
};

/// A valid password (12 to 128 characters).
const PASSWORD: &str = "correct horse battery";
/// A second valid password, for changes.
const OTHER_PASSWORD: &str = "another staple horse 42";
/// A wrong, but well-formed, password.
const WRONG: &str = "wrong horse battery!!";
/// The client IP of most tests.
const IP: &str = "203.0.113.5";

/// A fresh state on `pool` (proxy headers not trusted).
fn state(pool: PgPool) -> AuthState {
    AuthState::new(pool, false).unwrap()
}

/// A state whose password service has no permits: any argon2 work would wait
/// forever, so a call that returns proves it did not hash.
fn state_that_cannot_hash(pool: PgPool) -> AuthState {
    AuthState {
        pool,
        passwords: Arc::new(PasswordService::with_permits(0).unwrap()),
        trust_proxy: false,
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

/// Number of rows in `sessions`.
async fn sessions(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM sessions")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The stored password hash (`None`: not set up).
async fn stored_hash(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT password_hash FROM instance WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of recorded login failures of `ip`.
async fn failures(pool: &PgPool, ip: &str) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auth_attempts WHERE ip = $1")
        .bind(ip)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of recorded login failures from any IP.
async fn all_failures(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM auth_attempts")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Inserts `n` failures from `ip` directly (cheaper than `n` argon2 verifications).
async fn seed_failures(pool: &PgPool, ip: &str, n: i64) {
    sqlx::query(
        "INSERT INTO auth_attempts (kind, ip)
         SELECT 'login_failure', $1 FROM generate_series(1, $2::bigint)",
    )
    .bind(ip)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Inserts `n` failures from `n` different IPs (`10.0.x.y`).
async fn seed_failures_from_many_ips(pool: &PgPool, n: i64) {
    sqlx::query(
        "INSERT INTO auth_attempts (kind, ip)
         SELECT 'login_failure', '10.0.' || (g / 250) || '.' || (g % 250)
           FROM generate_series(1, $1::bigint) AS g",
    )
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Moves every stored timestamp of every session and attempt back in time.
async fn time_travel(pool: &PgPool, interval: &str) {
    sqlx::query(
        "UPDATE sessions SET created_at = created_at - $1::text::interval,
            last_seen_at = last_seen_at - $1::text::interval,
            expires_at = expires_at - $1::text::interval",
    )
    .bind(interval)
    .execute(pool)
    .await
    .unwrap();
    sqlx::query("UPDATE auth_attempts SET created_at = created_at - $1::text::interval")
        .bind(interval)
        .execute(pool)
        .await
        .unwrap();
}
