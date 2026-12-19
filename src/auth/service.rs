//! The owner's use cases: first-run setup (AU006), login (AU002), logout, and
//! change password (AU007).
//!
//! These functions take already-extracted inputs (strings and the client IP)
//! so they are independent of HTTP and can be tested against a database alone.
//! Failures are logged with the IP, never with passwords or hashes.

use std::sync::Arc;

use leptos::logging::{log, warn};
use sqlx::PgPool;

use super::{
    error::AuthError,
    instance,
    password::PasswordService,
    session::{self, NewSession},
    throttle,
    validation::{self, PASSWORD_MAX},
};

/// Shared dependencies of the auth services, provided to server functions as context.
#[derive(Clone, Debug)]
pub struct AuthState {
    /// Database pool.
    pub pool: PgPool,
    /// Password hashing with a concurrency cap.
    pub passwords: Arc<PasswordService>,
    /// Whether `X-Forwarded-For` is trusted for the client IP.
    pub trust_proxy: bool,
}

impl AuthState {
    /// Creates the state, preparing the password service.
    pub fn new(pool: PgPool, trust_proxy: bool) -> Result<Self, AuthError> {
        Ok(Self {
            pool,
            passwords: Arc::new(PasswordService::new()?),
            trust_proxy,
        })
    }
}

/// First-run setup (AU006): stores the password and logs this device in.
///
/// Order: throttle (shared with login failures), "already set up" (a refusal
/// counts as a failure and happens before any hashing), password rules and the
/// repeat, hashing, then one transaction in which a single statement stores the
/// hash only if none exists (so of two racing setups exactly one wins) and the
/// session is created. A presented old session token is deleted, never reused.
pub async fn setup(
    state: &AuthState,
    password: &str,
    repeat: &str,
    ip: &str,
    old_token: Option<&str>,
) -> Result<NewSession, AuthError> {
    let result = try_setup(state, password, repeat, ip, old_token).await;
    match &result {
        Ok(_) => log!("setup completed: ip={ip}"),
        Err(e) => warn!("setup refused ({}): ip={ip}", e.code()),
    }
    result
}

/// The steps of [`setup`], separated so the outcome is logged once.
async fn try_setup(
    state: &AuthState,
    password: &str,
    repeat: &str,
    ip: &str,
    old_token: Option<&str>,
) -> Result<NewSession, AuthError> {
    if throttle::login_blocked(&state.pool, ip).await? {
        return Err(AuthError::Throttled);
    }
    if instance::is_set_up(&state.pool).await? {
        throttle::record_login_failure(&state.pool, ip).await?;
        return Err(AuthError::AlreadySetUp);
    }
    validation::validate_new_password(password, repeat)?;
    let hash = state.passwords.hash(password).await?;
    let mut tx = state.pool.begin().await?;
    if !instance::set_initial_hash(&mut tx, &hash).await? {
        drop(tx);
        throttle::record_login_failure(&state.pool, ip).await?;
        return Err(AuthError::AlreadySetUp);
    }
    if let Some(token) = old_token {
        session::delete_on(&mut tx, token).await?;
    }
    let new = session::create_on(&mut tx).await?;
    tx.commit().await?;
    Ok(new)
}

/// Logs the owner in and returns a new session.
///
/// The throttle is checked before hashing. Before setup the login is refused
/// with [`AuthError::NotSetUp`]. A password longer than the maximum fails
/// without hashing. A presented old session token is deleted and never reused,
/// so a planted cookie cannot be fixated.
pub async fn login(
    state: &AuthState,
    password: &str,
    ip: &str,
    old_token: Option<&str>,
) -> Result<NewSession, AuthError> {
    let result = try_login(state, password, ip, old_token).await;
    match &result {
        Ok(_) => log!("login ok: ip={ip}"),
        Err(e) => warn!("login failed ({}): ip={ip}", e.code()),
    }
    result
}

/// The login steps, separated so [`login`] can log the outcome once.
async fn try_login(
    state: &AuthState,
    password: &str,
    ip: &str,
    old_token: Option<&str>,
) -> Result<NewSession, AuthError> {
    if throttle::login_blocked(&state.pool, ip).await? {
        return Err(AuthError::Throttled);
    }
    let Some(hash) = instance::password_hash(&state.pool).await? else {
        return Err(AuthError::NotSetUp);
    };
    if !password_matches(state, password, &hash).await? {
        throttle::record_login_failure(&state.pool, ip).await?;
        return Err(AuthError::InvalidCredentials);
    }
    if let Some(token) = old_token {
        session::delete(&state.pool, token).await?;
    }
    cleanup(&state.pool).await;
    session::create(&state.pool).await
}

/// True when `password` matches `hash`. Oversized input fails without hashing.
async fn password_matches(
    state: &AuthState,
    password: &str,
    hash: &str,
) -> Result<bool, AuthError> {
    if password.chars().count() > PASSWORD_MAX {
        return Ok(false);
    }
    state.passwords.verify(password, hash).await
}

/// Change password (AU007): needs a valid session (`token`), the current
/// password and the new one twice.
///
/// Order: session, new-password rules (cheap, no oracle for the current one),
/// throttle, current password (a wrong one counts as a login failure), hashing
/// of the new one, then one transaction that stores the hash, deletes every
/// session (all other devices end) and creates the session of this device.
pub async fn change_password(
    state: &AuthState,
    token: Option<&str>,
    current: &str,
    password: &str,
    repeat: &str,
    ip: &str,
) -> Result<NewSession, AuthError> {
    let result = try_change_password(state, token, current, password, repeat, ip).await;
    if let Err(e) = &result {
        warn!("password change refused ({}): ip={ip}", e.code());
    }
    result
}

/// The steps of [`change_password`], separated so a refusal is logged once.
async fn try_change_password(
    state: &AuthState,
    token: Option<&str>,
    current: &str,
    password: &str,
    repeat: &str,
    ip: &str,
) -> Result<NewSession, AuthError> {
    let Some(token) = token else {
        return Err(AuthError::Unauthenticated);
    };
    if session::authenticate(&state.pool, token).await?.is_none() {
        return Err(AuthError::Unauthenticated);
    }
    validation::validate_new_password(password, repeat)?;
    verify_current_password(state, current, ip).await?;
    let hash = state.passwords.hash(password).await?;
    let mut tx = state.pool.begin().await?;
    instance::replace_hash(&mut tx, &hash).await?;
    let ended = session::delete_all(&mut tx).await?;
    // A device that was logged in with the old password must stop receiving task
    // titles through push (TK006-A2).
    let push_ended = crate::reminders::store::delete_all(&mut tx).await?;
    let new = session::create_on(&mut tx).await?;
    tx.commit().await?;
    log!("password changed: ip={ip} sessions_ended={ended} push_subscriptions_ended={push_ended}");
    Ok(new)
}

/// Checks the owner's current password for an action that needs it again (change
/// password, restore a backup): throttle first, then the password. A wrong one
/// counts as a login failure for the IP (the shared throttle of AU002) and is
/// [`AuthError::WrongCurrentPassword`]; a blocked IP is [`AuthError::Throttled`].
pub async fn verify_current_password(
    state: &AuthState,
    current: &str,
    ip: &str,
) -> Result<(), AuthError> {
    if throttle::login_blocked(&state.pool, ip).await? {
        return Err(AuthError::Throttled);
    }
    let Some(stored) = instance::password_hash(&state.pool).await? else {
        return Err(AuthError::NotSetUp);
    };
    if !password_matches(state, current, &stored).await? {
        throttle::record_login_failure(&state.pool, ip).await?;
        return Err(AuthError::WrongCurrentPassword);
    }
    Ok(())
}

/// Housekeeping on login and every hour from the background loop
/// ([`crate::reminders::scheduler::spawn`]): drop expired sessions and old attempts
/// (which hold IP addresses). Failures are only logged; they must not block a login.
pub async fn cleanup(pool: &PgPool) {
    match session::purge_expired(pool).await {
        Ok(n) if n > 0 => log!("purged {n} expired sessions"),
        Ok(_) => {}
        Err(e) => warn!("session cleanup failed: {e}"),
    }
    if let Err(e) = throttle::purge_old(pool).await {
        warn!("attempt cleanup failed: {e}");
    }
}

/// "Log out on all other devices" (APP004): ends every session except the one for
/// `token`, and removes every push subscription except `keep_endpoint` (this
/// browser's, empty when it has none), so a lost device also stops receiving task
/// titles. Without a valid session it is [`AuthError::Unauthenticated`] and
/// nothing changes. One transaction.
pub async fn logout_others(
    state: &AuthState,
    token: Option<&str>,
    keep_endpoint: &str,
    ip: &str,
) -> Result<(), AuthError> {
    let Some(token) = token else {
        return Err(AuthError::Unauthenticated);
    };
    if session::authenticate(&state.pool, token).await?.is_none() {
        return Err(AuthError::Unauthenticated);
    }
    let mut tx = state.pool.begin().await?;
    let ended = session::delete_others(&mut tx, token).await?;
    let push_ended = crate::reminders::store::delete_others(&mut tx, keep_endpoint).await?;
    tx.commit().await?;
    log!(
        "logged out other devices: ip={ip} sessions_ended={ended} push_subscriptions_ended={push_ended}"
    );
    Ok(())
}

/// Ends the session for `token` (if any) by deleting its row. With a valid session
/// it also removes the push subscription with exactly `endpoint` (this browser's),
/// so a logged-out device shows no task titles (APP004-A4). One transaction.
pub async fn logout(pool: &PgPool, token: Option<&str>, endpoint: &str) -> Result<(), AuthError> {
    let Some(token) = token else {
        return Ok(());
    };
    let valid = session::authenticate(pool, token).await?.is_some();
    let mut tx = pool.begin().await?;
    if valid {
        crate::reminders::store::remove(&mut *tx, endpoint).await?;
    }
    let existed = session::delete_on(&mut tx, token).await?;
    tx.commit().await?;
    log!("logout: session existed={existed}");
    Ok(())
}
