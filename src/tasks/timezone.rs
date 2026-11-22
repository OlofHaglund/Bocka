//! The user's time zone for "today" (`design/conventions.md`).
//!
//! The browser sends its IANA zone in the `tz` cookie. The server accepts a
//! name only if it is at most 64 characters and is one of the names Postgres
//! lists in `pg_timezone_names`; anything else is `UTC`. The result is passed to
//! SQL only as a bound parameter.

use std::{collections::HashSet, sync::OnceLock};

use sqlx::PgPool;

/// The zone used when the cookie is missing or not acceptable.
pub const FALLBACK_ZONE: &str = "UTC";
/// Longest accepted zone name.
const ZONE_NAME_MAX: usize = 64;
/// The cookie the browser writes.
pub const COOKIE_NAME: &str = "tz";

/// Zone names known to Postgres, loaded once.
static ZONES: OnceLock<HashSet<String>> = OnceLock::new();

/// Loads the zone names from `pg_timezone_names` if that has not happened yet.
/// Called at server start; [`resolve`] calls it lazily too (for tests).
pub async fn load(pool: &PgPool) -> Result<(), sqlx::Error> {
    if ZONES.get().is_some() {
        return Ok(());
    }
    let names: Vec<String> = sqlx::query_scalar("SELECT name FROM pg_timezone_names")
        .fetch_all(pool)
        .await?;
    let _ = ZONES.set(names.into_iter().collect());
    Ok(())
}

/// The value of the first `tz` cookie in the `Cookie` header values, if any.
/// Later `tz` cookies are ignored.
pub fn candidate_from_cookies<'a>(headers: impl IntoIterator<Item = &'a str>) -> Option<&'a str> {
    headers
        .into_iter()
        .flat_map(|header| header.split(';'))
        .filter_map(|pair| pair.trim().split_once('='))
        .find(|(name, _)| *name == COOKIE_NAME)
        .map(|(_, value)| value)
}

/// Picks `candidate` if it is in `known` and at most 64 characters, else `UTC`.
/// The match is exact (case-sensitive).
pub fn pick<'a>(known: &HashSet<String>, candidate: Option<&'a str>) -> &'a str {
    match candidate {
        Some(name) if name.len() <= ZONE_NAME_MAX && known.contains(name) => name,
        _ => FALLBACK_ZONE,
    }
}

/// Resolves the cookie value to a zone name that is safe to bind in SQL. Never
/// fails: if the zone list cannot be loaded the answer is `UTC`. A fallback is
/// logged at debug level without the value.
pub async fn resolve(pool: &PgPool, candidate: Option<&str>) -> String {
    if let Err(e) = load(pool).await {
        leptos::logging::warn!("cannot load time zone names: {e}");
        return FALLBACK_ZONE.to_owned();
    }
    let known = ZONES.get().expect("loaded above");
    let zone = pick(known, candidate);
    if candidate.is_some() && zone == FALLBACK_ZONE && candidate != Some(FALLBACK_ZONE) {
        leptos::logging::debug_warn!("time zone cookie not accepted, using UTC");
    }
    zone.to_owned()
}

/// The candidate if the browser sent a `tz` cookie that names a zone Postgres knows,
/// otherwise `None`. Unlike [`resolve`] a missing or unknown value is not `UTC`:
/// the caller keeps what it has. Used to remember the owner's zone for the
/// reminder scheduler, so a request without the cookie never resets it.
pub async fn accepted(pool: &PgPool, candidate: Option<&str>) -> Option<String> {
    let name = candidate?;
    load(pool).await.ok()?;
    let known = ZONES.get()?;
    (name.len() <= ZONE_NAME_MAX && known.contains(name)).then(|| name.to_owned())
}
