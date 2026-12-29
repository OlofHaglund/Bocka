//! The owner's use cases: first-run setup (AU006), login (AU002), logout, and
//! change password (AU007).
//!
//! These functions take already-extracted inputs (strings and the client IP)
//! so they are independent of HTTP and can be tested against a storage alone.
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
use crate::{clock, reminders, storage::file::Storage};

/// Shared dependencies of the auth services, provided to server functions as context.
#[derive(Clone, Debug)]
pub struct AuthState {
    /// Database pool: everything but the login and the push subscriptions.
    pub pool: PgPool,
    /// The storage that replaces Postgres (APP010): the login and the push subscriptions.
    pub storage: Storage,
    /// Password hashing with a concurrency cap.
    pub passwords: Arc<PasswordService>,
    /// Whether `X-Forwarded-For` is trusted for the client IP.
    pub trust_proxy: bool,
}

impl AuthState {
    /// Creates the state, preparing the password service.
    pub fn new(pool: PgPool, storage: Storage, trust_proxy: bool) -> Result<Self, AuthError> {
        Ok(Self {
            pool,
            storage,
            passwords: Arc::new(PasswordService::new()?),
            trust_proxy,
        })
    }
}

/// First-run setup (AU006): stores the password and logs this device in.
///
/// Order: throttle (shared with login failures), "already set up" (a refusal
/// counts as a failure and happens before any hashing), password rules and the
/// repeat, hashing, then one transaction that stores the hash only if none exists (so of
/// two racing setups exactly one wins) and creates the session. A presented old session
/// token is deleted, never reused.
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
    refuse_blocked(state, ip).await?;
    if instance::is_set_up(&state.storage).await? {
        record_failure(state, ip).await?;
        return Err(AuthError::AlreadySetUp);
    }
    validation::validate_new_password(password, repeat)?;
    let hash = state.passwords.hash(password).await?;
    let old_token = old_token.map(str::to_owned);
    let created = state
        .storage
        .write(move |tx| {
            // Another setup may have finished during the hashing.
            if instance::password_hash(tx)?.is_some() {
                return Ok::<_, AuthError>(None);
            }
            let now = clock::now();
            instance::set_hash(tx, &hash, now)?;
            if let Some(token) = old_token {
                session::delete(tx, &token)?;
            }
            session::create(tx, now).map(Some)
        })
        .await?;
    let Some(new) = created else {
        record_failure(state, ip).await?;
        return Err(AuthError::AlreadySetUp);
    };
    Ok(new)
}

/// [`AuthError::Throttled`] when `ip`, or everyone together, has failed too often.
async fn refuse_blocked(state: &AuthState, ip: &str) -> Result<(), AuthError> {
    let ip = ip.to_owned();
    let blocked = state
        .storage
        .read(move |tx| throttle::login_blocked(tx, &ip, clock::now()).map_err(AuthError::from))
        .await?;
    if blocked {
        return Err(AuthError::Throttled);
    }
    Ok(())
}

/// Stores one failed attempt from `ip`.
async fn record_failure(state: &AuthState, ip: &str) -> Result<(), AuthError> {
    let ip = ip.to_owned();
    state
        .storage
        .write(move |tx| Ok(throttle::record_login_failure(tx, &ip, clock::now())?))
        .await
}

/// The stored password hash; [`AuthError::NotSetUp`] when there is none.
async fn stored_hash(state: &AuthState) -> Result<String, AuthError> {
    state
        .storage
        .read(|tx| instance::password_hash(tx)?.ok_or(AuthError::NotSetUp))
        .await
}

/// Logs the owner in and returns a new session.
///
/// The throttle is checked before hashing. Before setup the login is refused
/// with [`AuthError::NotSetUp`]. A password longer than the maximum fails
/// without hashing. A presented old session token is deleted and never reused,
/// so a planted cookie cannot be fixated. If the password was changed or reset while this
/// one was being checked, the login fails: it would outlive "all sessions end".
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
    refuse_blocked(state, ip).await?;
    let hash = stored_hash(state).await?;
    if !password_matches(state, password, &hash).await? {
        record_failure(state, ip).await?;
        return Err(AuthError::InvalidCredentials);
    }
    cleanup(&state.storage).await;
    let old_token = old_token.map(str::to_owned);
    state
        .storage
        .write(move |tx| {
            if instance::password_hash(tx)?.as_ref() != Some(&hash) {
                return Err(AuthError::InvalidCredentials);
            }
            if let Some(token) = old_token {
                session::delete(tx, &token)?;
            }
            session::create(tx, clock::now())
        })
        .await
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
/// of the new one, then one transaction that checks the session again (it may have been
/// ended meanwhile), stores the hash, deletes every session (all other devices end) and
/// creates the session of this device.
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
    if session::authenticate(&state.storage, token)
        .await?
        .is_none()
    {
        return Err(AuthError::Unauthenticated);
    }
    validation::validate_new_password(password, repeat)?;
    verify_current_password(state, current, ip).await?;
    let hash = state.passwords.hash(password).await?;
    let token = token.to_owned();
    let (new, ended, push_ended) = state
        .storage
        .write(move |tx| {
            let now = clock::now();
            if !session::is_live(tx, &token, now)? {
                return Err(AuthError::Unauthenticated);
            }
            instance::set_hash(tx, &hash, now)?;
            let ended = session::delete_all(tx)?;
            // A device that was logged in with the old password must stop receiving task
            // titles through push (TK006-A2).
            let push_ended = reminders::store::delete_all(tx)?;
            Ok((session::create(tx, now)?, ended, push_ended))
        })
        .await?;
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
    refuse_blocked(state, ip).await?;
    let stored = stored_hash(state).await?;
    if !password_matches(state, current, &stored).await? {
        record_failure(state, ip).await?;
        return Err(AuthError::WrongCurrentPassword);
    }
    Ok(())
}

/// Housekeeping on login and every hour from the background loop
/// ([`crate::reminders::scheduler::spawn`]): drop expired sessions and old attempts
/// (which hold IP addresses). Failures are only logged; they must not block a login.
pub async fn cleanup(storage: &Storage) {
    let purged = storage
        .write(|tx| {
            let now = clock::now();
            throttle::purge_old(tx, now)?;
            Ok::<_, AuthError>(session::purge_expired(tx, now)?)
        })
        .await;
    match purged {
        Ok(0) => {}
        Ok(n) => log!("purged {n} expired sessions"),
        Err(e) => warn!("login cleanup failed: {e}"),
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
    if session::authenticate(&state.storage, token)
        .await?
        .is_none()
    {
        return Err(AuthError::Unauthenticated);
    }
    let (token, keep_endpoint) = (token.to_owned(), keep_endpoint.to_owned());
    let (ended, push_ended) = state
        .storage
        .write(move |tx| {
            // It may have been ended by another device meanwhile.
            if !session::is_live(tx, &token, clock::now())? {
                return Err(AuthError::Unauthenticated);
            }
            let ended = session::delete_others(tx, &token)?;
            let push_ended = reminders::store::delete_others(tx, &keep_endpoint)?;
            Ok((ended, push_ended))
        })
        .await?;
    log!(
        "logged out other devices: ip={ip} sessions_ended={ended} push_subscriptions_ended={push_ended}"
    );
    Ok(())
}

/// Ends the session for `token` (if any). With a valid session it also removes the push
/// subscription with exactly `endpoint` (this browser's), so a logged-out device shows no
/// task titles (APP004-A4). One transaction.
pub async fn logout(
    storage: &Storage,
    token: Option<&str>,
    endpoint: &str,
) -> Result<(), AuthError> {
    let Some(token) = token else {
        return Ok(());
    };
    let (token, endpoint) = (token.to_owned(), endpoint.to_owned());
    let existed = storage
        .write(move |tx| {
            if session::is_live(tx, &token, clock::now())? {
                reminders::store::remove(tx, &endpoint)?;
            }
            Ok::<_, AuthError>(session::delete(tx, &token)?)
        })
        .await?;
    log!("logout: session existed={existed}");
    Ok(())
}
