//! The `tz` cookie, in which the browser sends its time zone (`design/conventions.md`). Which
//! names are accepted is decided in `book::zone`.

/// The zone used before a known one was sent.
pub const FALLBACK_ZONE: &str = "UTC";
/// The cookie the browser writes.
const COOKIE_NAME: &str = "tz";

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
