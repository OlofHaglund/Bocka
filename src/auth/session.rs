//! Long-lived sessions: tokens, cookies and the stored sessions.
//!
//! The cookie holds a random 256-bit token; the storage has only its SHA-256, so a leaked
//! file cannot be replayed. There is one owner, so a session has no user. A session is
//! idle-limited to 90 days (sliding, extended at most once a day) and absolute-limited to
//! 365 days after creation.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::error::AuthError;
use crate::{
    clock::{self, DAY, SECOND},
    storage::{Read, StorageError, Table, Write, file::Storage},
};

/// Name of the session cookie.
pub const COOKIE_NAME: &str = "session";
/// Token size in bytes (256 bits).
pub const TOKEN_BYTES: usize = 32;
/// Most sessions kept in total (there is one owner); the oldest are evicted beyond this.
pub const MAX_SESSIONS: usize = 20;
/// Length of a base64url token without padding.
const TOKEN_CHARS: usize = 43;
/// How long a session lives without being used.
const IDLE_LIMIT: i64 = 90 * DAY;
/// How long a session lives at most, however much it is used.
const ABSOLUTE_LIMIT: i64 = 365 * DAY;
/// How old the last extension is before a session is extended again.
const EXTEND_AFTER: i64 = DAY;

/// The sessions, by [`key`].
pub(crate) const SESSIONS: Table<Session> = Table::new("sessions");

/// The sessions that were ended from elsewhere, by [`key`], with the time. A device with one
/// deletes its copy of the tasks (`design/sync.md` "Logging out").
const ENDED: Table<i64> = Table::new("ended_sessions");

/// How long an ended session is remembered. A device that comes back later only has to log in
/// again; its cookie is gone long before.
const REMEMBER_ENDED: i64 = 2 * ABSOLUTE_LIMIT;

/// A stored session. The times are those of [`crate::clock`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Session {
    /// When it was created.
    pub(crate) created_at: i64,
    /// When its expiry was last extended.
    pub(crate) last_seen_at: i64,
    /// It is valid before this time.
    pub(crate) expires_at: i64,
}

impl Session {
    /// Whether it has not expired.
    fn is_live(&self, now: i64) -> bool {
        self.expires_at > now
    }

    /// Whether its expiry should be extended.
    fn is_stale(&self, now: i64) -> bool {
        self.last_seen_at < now - EXTEND_AFTER
    }

    /// Remaining lifetime in seconds.
    fn max_age(&self, now: i64) -> i64 {
        (self.expires_at - now) / SECOND
    }
}

/// A freshly created session, to be sent to the browser.
#[derive(Debug, Clone)]
pub struct NewSession {
    /// Raw token for the cookie. Never stored or logged.
    pub token: String,
    /// Remaining lifetime in seconds, for the cookie `Max-Age`.
    pub max_age: i64,
}

/// A valid session found for a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authenticated {
    /// Set when the expiry slid forward: the cookie should be re-sent with this `Max-Age`.
    pub refreshed_max_age: Option<i64>,
}

/// Generates a token from the operating system's CSPRNG, base64url encoded.
pub fn new_token() -> Result<String, AuthError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|e| AuthError::Internal(format!("randomness: {e}")))?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// SHA-256 of the token text; this is what is stored and looked up.
pub fn hash_token(token: &str) -> Vec<u8> {
    Sha256::digest(token.as_bytes()).to_vec()
}

/// Builds the `Set-Cookie` value for a session token.
pub fn session_cookie(token: &str, max_age: i64) -> String {
    format!("{COOKIE_NAME}={token}; HttpOnly; Secure; SameSite=Lax; Path=/; Max-Age={max_age}")
}

/// Builds the `Set-Cookie` value that removes the session cookie.
pub fn clear_cookie() -> String {
    session_cookie("", 0)
}

/// Extracts a well-formed session token from the request's `Cookie` headers.
/// Anything malformed (wrong length or alphabet) counts as no token.
pub fn token_from_headers(headers: &axum::http::HeaderMap) -> Option<String> {
    headers
        .get_all(axum::http::header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value)
        .filter(|v| well_formed(v))
        .map(str::to_owned)
}

/// True for a 43-character base64url string.
pub fn well_formed(value: &str) -> bool {
    value.len() == TOKEN_CHARS
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The key of the session for `token` in [`SESSIONS`].
pub(crate) fn key(token: &str) -> String {
    URL_SAFE_NO_PAD.encode(hash_token(token))
}

/// Creates a session with a new token, then deletes the oldest beyond [`MAX_SESSIONS`].
pub fn create(tx: &mut impl Write, now: i64) -> Result<NewSession, AuthError> {
    let token = new_token()?;
    let new = Session {
        created_at: now,
        last_seen_at: now,
        expires_at: now + IDLE_LIMIT,
    };
    // The older ones first, so the new one stays even if the clock was moved back.
    let mut others = tx.all(&SESSIONS)?;
    others.sort_by_key(|(_, session)| std::cmp::Reverse(session.created_at));
    let evicted = others.get(MAX_SESSIONS - 1..).unwrap_or_default();
    for (key, _) in evicted {
        tx.remove(&SESSIONS, key)?;
    }
    if !evicted.is_empty() {
        leptos::logging::log!("evicted {} old sessions", evicted.len());
    }
    tx.put(&SESSIONS, &key(&token), &new)?;
    Ok(NewSession {
        token,
        max_age: new.max_age(now),
    })
}

/// Finds the live session for `token`, sliding its expiry when it was last
/// extended more than a day ago. An expired match is deleted and reported as
/// absent. Writes only in those two cases.
pub async fn authenticate(
    storage: &Storage,
    token: &str,
) -> Result<Option<Authenticated>, AuthError> {
    let (key, now) = (key(token), clock::now());
    let lookup = key.clone();
    let found = storage
        .read(move |tx| tx.get(&SESSIONS, &lookup).map_err(AuthError::from))
        .await?;
    match found {
        None => Ok(None),
        Some(session) if session.is_live(now) && !session.is_stale(now) => {
            Ok(Some(Authenticated {
                refreshed_max_age: None,
            }))
        }
        Some(_) => storage.write(move |tx| refresh(tx, &key, now)).await,
    }
}

/// Slides or deletes a session, as it is now: it may have changed since it was read.
fn refresh(tx: &mut impl Write, key: &str, now: i64) -> Result<Option<Authenticated>, AuthError> {
    let Some(mut session) = tx.get(&SESSIONS, key)? else {
        return Ok(None);
    };
    if !session.is_live(now) {
        tx.remove(&SESSIONS, key)?;
        return Ok(None);
    }
    if !session.is_stale(now) {
        return Ok(Some(Authenticated {
            refreshed_max_age: None,
        }));
    }
    session.last_seen_at = now;
    session.expires_at = (now + IDLE_LIMIT).min(session.created_at + ABSOLUTE_LIMIT);
    tx.put(&SESSIONS, key, &session)?;
    Ok(Some(Authenticated {
        refreshed_max_age: Some(session.max_age(now)),
    }))
}

/// True when `token` has a session that has not expired. Changes nothing.
pub fn is_live(tx: &impl Read, token: &str, now: i64) -> Result<bool, StorageError> {
    is_live_key(tx, &key(token), now)
}

/// [`is_live`] for the [`key`] of a token.
pub fn is_live_key(tx: &impl Read, key: &str, now: i64) -> Result<bool, StorageError> {
    let session = tx.get(&SESSIONS, key)?;
    Ok(session.is_some_and(|session| session.is_live(now)))
}

/// Deletes the session for `token`; returns whether there was one.
pub fn delete(tx: &mut impl Write, token: &str) -> Result<bool, StorageError> {
    tx.remove(&SESSIONS, &key(token))
}

/// Ends every session, also unreadable ones, so that the reset always works; returns how
/// many. `own` is the token of the device that asked: it goes on with a new session, so its
/// old one is not remembered as ended.
pub fn delete_all(tx: &mut impl Write, own: Option<&str>, now: i64) -> Result<usize, StorageError> {
    let own = own.map(key);
    for (key, _) in tx.all_texts(SESSIONS.name())? {
        if Some(&key) != own.as_ref() {
            tx.put(&ENDED, &key, &now)?;
        }
    }
    tx.clear(&SESSIONS)
}

/// True when the session of `token` was ended from elsewhere.
pub fn was_ended(tx: &impl Read, token: &str) -> Result<bool, StorageError> {
    Ok(tx.get(&ENDED, &key(token))?.is_some())
}

/// Deletes every session except the one for `token`; returns how many.
pub fn delete_others(tx: &mut impl Write, token: &str, now: i64) -> Result<usize, StorageError> {
    let keep = key(token);
    for (key, session) in tx.all(&SESSIONS)? {
        if key != keep && session.is_live(now) {
            tx.put(&ENDED, &key, &now)?;
        }
    }
    delete_where(tx, |key, _| key != keep)
}

/// Deletes every expired session, and forgets those that were ended long ago; returns how
/// many expired.
pub fn purge_expired(tx: &mut impl Write, now: i64) -> Result<usize, StorageError> {
    for (key, ended_at) in tx.all(&ENDED)? {
        if ended_at < now - REMEMBER_ENDED {
            tx.remove(&ENDED, &key)?;
        }
    }
    delete_where(tx, |_, session| !session.is_live(now))
}

/// Deletes the sessions that `chosen` picks by key and record; returns how many.
fn delete_where(
    tx: &mut impl Write,
    chosen: impl Fn(&str, &Session) -> bool,
) -> Result<usize, StorageError> {
    let mut deleted = 0;
    for (key, session) in tx.all(&SESSIONS)? {
        if chosen(&key, &session) {
            tx.remove(&SESSIONS, &key)?;
            deleted += 1;
        }
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::{HeaderMap, HeaderValue, header::COOKIE};

    fn cookie_headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert(COOKIE, HeaderValue::from_str(value).unwrap());
        h
    }

    #[test]
    fn token_is_32_random_bytes_in_base64url() {
        let a = new_token().unwrap();
        let b = new_token().unwrap();
        assert_ne!(a, b);
        assert_eq!(a.len(), TOKEN_CHARS);
        assert_eq!(URL_SAFE_NO_PAD.decode(&a).unwrap().len(), 32);
    }

    #[test]
    fn token_hash_is_sha256_and_differs_from_token() {
        let token = new_token().unwrap();
        let hash = hash_token(&token);
        assert_eq!(hash.len(), 32);
        assert_ne!(hash, token.as_bytes());
        assert_eq!(hash, hash_token(&token));
    }

    #[test]
    fn cookie_has_all_required_attributes() {
        let c = session_cookie("abc", 1234);
        for part in [
            "session=abc",
            "HttpOnly",
            "Secure",
            "SameSite=Lax",
            "Path=/",
            "Max-Age=1234",
        ] {
            assert!(c.split("; ").any(|p| p == part), "missing {part} in {c}");
        }
    }

    #[test]
    fn clear_cookie_expires_immediately() {
        let c = clear_cookie();
        assert!(c.starts_with("session=;"));
        assert!(c.contains("Max-Age=0"));
        assert!(c.contains("HttpOnly") && c.contains("Secure"));
    }

    #[test]
    fn token_is_read_from_cookie_header() {
        let token = new_token().unwrap();
        let h = cookie_headers(&format!("theme=dark; session={token}; other=1"));
        assert_eq!(token_from_headers(&h), Some(token));
    }

    #[test]
    fn malformed_empty_or_missing_cookies_yield_no_token() {
        assert_eq!(token_from_headers(&HeaderMap::new()), None);
        for bad in [
            "session=",
            "session=short",
            "session=%00%00",
            "other=1",
            "session",
        ] {
            assert_eq!(token_from_headers(&cookie_headers(bad)), None, "{bad}");
        }
        let long = format!("session={}", "a".repeat(500));
        assert_eq!(token_from_headers(&cookie_headers(&long)), None);
    }
}
