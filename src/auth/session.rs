//! Long-lived sessions: tokens, cookies and the `sessions` table.
//!
//! The cookie holds a random 256-bit token; the database stores only its
//! SHA-256, so a leaked table cannot be replayed. There is one owner, so a session
//! has no user. A session is idle-limited to 90 days (sliding, extended at most once a day) and absolute-limited to one
//! year after creation. All time arithmetic happens in SQL.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use super::error::AuthError;

/// Name of the session cookie.
pub const COOKIE_NAME: &str = "session";
/// Token size in bytes (256 bits).
pub const TOKEN_BYTES: usize = 32;
/// Most sessions kept in total (there is one owner); the oldest are evicted beyond this.
pub const MAX_SESSIONS: i64 = 20;
/// Length of a base64url token without padding.
const TOKEN_CHARS: usize = 43;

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

/// SHA-256 of the token text; this is what the database stores and looks up.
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

/// Creates a session with a new token, then trims the sessions to [`MAX_SESSIONS`].
pub async fn create(pool: &PgPool) -> Result<NewSession, AuthError> {
    let mut conn = pool.acquire().await?;
    create_on(&mut conn).await
}

/// Like [`create`], on a given connection, so a caller can make the new session
/// part of its transaction (change password).
pub async fn create_on(conn: &mut PgConnection) -> Result<NewSession, AuthError> {
    let token = new_token()?;
    let max_age: i64 = sqlx::query_scalar(
        "INSERT INTO sessions (token_hash, expires_at)
         VALUES ($1, now() + interval '90 days')
         RETURNING EXTRACT(EPOCH FROM expires_at - now())::bigint",
    )
    .bind(hash_token(&token))
    .fetch_one(&mut *conn)
    .await?;
    evict_over_cap(conn).await?;
    Ok(NewSession { token, max_age })
}

/// Deletes the oldest sessions beyond the cap.
async fn evict_over_cap(conn: &mut PgConnection) -> Result<(), AuthError> {
    let result = sqlx::query(
        "DELETE FROM sessions WHERE id NOT IN (
             SELECT id FROM sessions ORDER BY created_at DESC, id DESC LIMIT $1)",
    )
    .bind(MAX_SESSIONS)
    .execute(conn)
    .await?;
    if result.rows_affected() > 0 {
        leptos::logging::log!("evicted {} old sessions", result.rows_affected());
    }
    Ok(())
}

/// Finds the live session for `token`, sliding its expiry when it was last
/// extended more than a day ago. An expired match is deleted and reported as
/// absent.
pub async fn authenticate(pool: &PgPool, token: &str) -> Result<Option<Authenticated>, AuthError> {
    let hash = hash_token(token);
    let found: Option<(i64, bool)> = sqlx::query_as(
        "SELECT id, last_seen_at < now() - interval '1 day'
           FROM sessions
          WHERE token_hash = $1 AND expires_at > now()",
    )
    .bind(&hash)
    .fetch_optional(pool)
    .await?;
    let Some((id, stale)) = found else {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1 AND expires_at <= now()")
            .bind(&hash)
            .execute(pool)
            .await?;
        return Ok(None);
    };
    let refreshed_max_age = if stale {
        Some(slide(pool, id).await?)
    } else {
        None
    };
    Ok(Some(Authenticated { refreshed_max_age }))
}

/// Moves the idle expiry forward (never beyond one year after creation) and
/// returns the new remaining lifetime in seconds.
async fn slide(pool: &PgPool, session_id: i64) -> Result<i64, AuthError> {
    let secs = sqlx::query_scalar(
        "UPDATE sessions
            SET last_seen_at = now(),
                expires_at = LEAST(now() + interval '90 days', created_at + interval '1 year')
          WHERE id = $1
      RETURNING EXTRACT(EPOCH FROM expires_at - now())::bigint",
    )
    .bind(session_id)
    .fetch_one(pool)
    .await?;
    Ok(secs)
}

/// Deletes the session for `token`; returns whether a row existed.
pub async fn delete(pool: &PgPool, token: &str) -> Result<bool, AuthError> {
    let result = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(hash_token(token))
        .execute(pool)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Deletes the session for `token` on a connection (for a transaction).
pub async fn delete_on(conn: &mut PgConnection, token: &str) -> Result<bool, AuthError> {
    let result = sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
        .bind(hash_token(token))
        .execute(conn)
        .await?;
    Ok(result.rows_affected() > 0)
}

/// Deletes every session (on a connection, for a transaction); returns how many were removed.
pub async fn delete_all(conn: &mut PgConnection) -> Result<u64, AuthError> {
    let result = sqlx::query("DELETE FROM sessions").execute(conn).await?;
    Ok(result.rows_affected())
}

/// Deletes every session except the one for `token`; returns how many were removed.
pub async fn delete_others(conn: &mut PgConnection, token: &str) -> Result<u64, AuthError> {
    let result = sqlx::query("DELETE FROM sessions WHERE token_hash <> $1")
        .bind(hash_token(token))
        .execute(conn)
        .await?;
    Ok(result.rows_affected())
}

/// Deletes every expired session and returns how many were removed.
pub async fn purge_expired(pool: &PgPool) -> Result<u64, AuthError> {
    let result = sqlx::query("DELETE FROM sessions WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(result.rows_affected())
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
