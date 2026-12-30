//! The push subscriptions of the devices (TK006-A1, A2, A5).

use serde::{Deserialize, Serialize};

use super::endpoint::{validate_endpoint, validate_keys};
use crate::{
    clock,
    storage::{Read, StorageError, Table, Write, file::Storage},
    tasks::error::TaskError,
};

/// Most push subscriptions kept; a new one removes the oldest.
pub const MAX_SUBSCRIPTIONS: usize = 10;
/// Longest endpoint that can be stored, in characters.
const MAX_ENDPOINT_CHARS: usize = 1024;
/// How long a fired reminder stays in the popup, in hours.
pub const POPUP_HOURS: i32 = 12;
/// Most reminders the popup asks for.
pub const POPUP_MAX: i64 = 50;

/// The push subscriptions, by endpoint.
pub(crate) const SUBSCRIPTIONS: Table<Stored> = Table::new("push_subscriptions");

/// A subscription as stored. The times are those of [`crate::clock`]. No `Debug`: the keys
/// are secrets.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Stored {
    /// The browser's public key, base64url.
    pub(crate) p256dh: String,
    /// The browser's authentication secret, base64url.
    pub(crate) auth: String,
    /// When the browser last sent it.
    pub(crate) saved_at: i64,
    /// When a push was last delivered.
    pub(crate) last_success_at: Option<i64>,
}

/// One push subscription, to send to.
#[derive(Clone, PartialEq, Eq)]
pub struct Subscription {
    /// The push-service address; no two subscriptions have the same.
    pub endpoint: String,
    /// The browser's public key, base64url.
    pub p256dh: String,
    /// The browser's authentication secret, base64url.
    pub auth: String,
}

impl std::fmt::Debug for Subscription {
    /// Shows nothing: the endpoint path and the keys are secrets.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Subscription(<redacted>)")
    }
}

/// Whether a stored endpoint can have this text at all: not empty, not too long and
/// without control characters.
fn can_be_stored(endpoint: &str) -> bool {
    !endpoint.is_empty()
        && endpoint.chars().count() <= MAX_ENDPOINT_CHARS
        && !endpoint.chars().any(char::is_control)
}

/// Deletes the subscription whose endpoint equals `endpoint` exactly (APP005), also when
/// the push service said it is gone. An unknown or malformed endpoint is not an error.
/// Returns whether there was one; only that is logged.
pub fn remove(tx: &mut impl Write, endpoint: &str) -> Result<bool, StorageError> {
    let removed = can_be_stored(endpoint) && tx.remove(&SUBSCRIPTIONS, endpoint)?;
    leptos::logging::log!("push subscription removed: {removed}");
    Ok(removed)
}

/// Validates and stores a subscription. An endpoint that exists already gets its
/// keys refreshed and counts as the newest; afterwards at most
/// [`MAX_SUBSCRIPTIONS`] remain (the oldest are deleted). Validation comes first
/// and writes nothing on failure ([`TaskError::PushEndpoint`], [`TaskError::PushKeys`]).
/// Only the host and the counts are logged.
pub async fn save(
    storage: &Storage,
    endpoint: &str,
    p256dh: &str,
    auth: &str,
) -> Result<(), TaskError> {
    validate_endpoint(endpoint).inspect_err(|_| {
        leptos::logging::warn!("push endpoint refused: host={:?}", host_for_log(endpoint));
    })?;
    validate_keys(p256dh, auth).inspect_err(|_| leptos::logging::warn!("push keys refused"))?;
    let endpoint = endpoint.to_owned();
    let (p256dh, auth) = (p256dh.to_owned(), auth.to_owned());
    let removed = storage
        .write(move |tx| Ok::<_, TaskError>(put(tx, &endpoint, p256dh, auth, clock::now())?))
        .await?;
    leptos::logging::log!("push subscription saved: removed_oldest={removed}");
    Ok(())
}

/// Stores a valid subscription and deletes the oldest beyond [`MAX_SUBSCRIPTIONS`]; returns
/// how many were deleted.
fn put(
    tx: &mut impl Write,
    endpoint: &str,
    p256dh: String,
    auth: String,
    now: i64,
) -> Result<usize, StorageError> {
    let mut others = tx.all(&SUBSCRIPTIONS)?;
    others.retain(|(key, _)| key != endpoint);
    others.sort_by_key(|(_, stored)| std::cmp::Reverse(stored.saved_at));
    let oldest = others.get(MAX_SUBSCRIPTIONS - 1..).unwrap_or_default();
    for (key, _) in oldest {
        tx.remove(&SUBSCRIPTIONS, key)?;
    }
    let last_success_at = tx
        .get(&SUBSCRIPTIONS, endpoint)?
        .and_then(|stored| stored.last_success_at);
    let stored = Stored {
        p256dh,
        auth,
        saved_at: now,
        last_success_at,
    };
    tx.put(&SUBSCRIPTIONS, endpoint, &stored)?;
    Ok(oldest.len())
}

/// The host part of an endpoint for a log line (at most 100 printable characters),
/// never the path, which identifies the browser.
fn host_for_log(endpoint: &str) -> String {
    endpoint
        .split("://")
        .nth(1)
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or_default()
        .chars()
        .filter(char::is_ascii_graphic)
        .take(100)
        .collect()
}

/// All subscriptions, oldest first.
pub fn all(tx: &impl Read) -> Result<Vec<Subscription>, StorageError> {
    let mut rows = tx.all(&SUBSCRIPTIONS)?;
    rows.sort_by_key(|(_, stored)| stored.saved_at);
    Ok(rows
        .into_iter()
        .map(|(endpoint, stored)| Subscription {
            endpoint,
            p256dh: stored.p256dh,
            auth: stored.auth,
        })
        .collect())
}

/// Records a delivered push. Does nothing when the subscription was removed meanwhile.
pub fn mark_success(tx: &mut impl Write, endpoint: &str, now: i64) -> Result<(), StorageError> {
    let Some(mut stored) = tx.get(&SUBSCRIPTIONS, endpoint)? else {
        return Ok(());
    };
    stored.last_success_at = Some(now);
    tx.put(&SUBSCRIPTIONS, endpoint, &stored)
}

/// Deletes every subscription (password change, CLI reset: a device that was
/// logged in with the old password must stop receiving titles, TK006-A2); returns
/// how many were removed. Also deletes unreadable ones, so that the reset always works.
pub fn delete_all(tx: &mut impl Write) -> Result<usize, StorageError> {
    tx.clear(&SUBSCRIPTIONS)
}

/// Deletes every subscription except the one with exactly `endpoint` (an unknown or
/// empty one keeps none); returns how many. Used when the owner logs out all other
/// devices (APP004).
pub fn delete_others(tx: &mut impl Write, endpoint: &str) -> Result<usize, StorageError> {
    let mut removed = 0;
    for (key, _) in tx.all(&SUBSCRIPTIONS)? {
        if key != endpoint {
            tx.remove(&SUBSCRIPTIONS, &key)?;
            removed += 1;
        }
    }
    Ok(removed)
}
