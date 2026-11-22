//! Rules for a browser's push subscription (TK006-A1, TK006-A5): the endpoint is
//! an address the server will POST to, so only the push services of the major
//! browsers are accepted; the keys must have the exact shape Web Push needs.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use web_push_native::p256::PublicKey;

use crate::tasks::error::TaskError;

/// Longest accepted endpoint, in bytes.
pub const ENDPOINT_MAX: usize = 1024;
/// Decoded length of the `p256dh` key (an uncompressed P-256 point).
const P256DH_LEN: usize = 65;
/// Decoded length of the `auth` secret.
const AUTH_LEN: usize = 16;
/// Longest accepted key text (a 65-byte key is 87 base64url characters).
const KEY_TEXT_MAX: usize = 100;

/// Hosts that are accepted exactly.
const EXACT_HOSTS: [&str; 2] = ["fcm.googleapis.com", "updates.push.services.mozilla.com"];
/// Domains whose subdomains are accepted (`*.push.apple.com`, `*.notify.windows.com`).
const DOMAIN_SUFFIXES: [&str; 2] = [".push.apple.com", ".notify.windows.com"];

/// Checks a push endpoint: `https://` only, at most [`ENDPOINT_MAX`] bytes, only
/// printable ASCII, no userinfo, no port other than 443, no IP-literal host, and a
/// host on the push-service allow-list. Anything else is [`TaskError::PushEndpoint`].
pub fn validate_endpoint(raw: &str) -> Result<(), TaskError> {
    host_of(raw)
        .filter(|host| host_allowed(host))
        .map(|_| ())
        .ok_or(TaskError::PushEndpoint)
}

/// The lowercased host of an acceptable-looking `https` URL, or `None`.
fn host_of(raw: &str) -> Option<String> {
    if raw.len() > ENDPOINT_MAX || !raw.bytes().all(|b| b.is_ascii_graphic()) || raw.contains('\\')
    {
        return None;
    }
    let rest = raw.strip_prefix("https://")?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.contains('@') {
        return None;
    }
    let host = match authority.split_once(':') {
        Some((host, "443")) => host,
        Some(_) => return None,
        None => authority,
    };
    let host = host.to_ascii_lowercase();
    let plain = !host.is_empty()
        && host
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
        && !host.starts_with(['.', '-'])
        && !host.ends_with(['.', '-'])
        && !host.contains("..");
    // An IP literal in dotted form (`127.0.0.1`, `2130706433`) is never a push service.
    let numeric = host.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    (plain && !numeric).then_some(host)
}

/// True when `host` is on the allow-list.
fn host_allowed(host: &str) -> bool {
    EXACT_HOSTS.contains(&host)
        || DOMAIN_SUFFIXES
            .iter()
            .any(|suffix| host.len() > suffix.len() && host.ends_with(suffix))
}

/// Checks the subscription keys: `p256dh` is base64url (no padding) of a valid
/// 65-byte uncompressed P-256 point, `auth` is base64url of 16 bytes. Anything else
/// is [`TaskError::PushKeys`].
pub fn validate_keys(p256dh: &str, auth: &str) -> Result<(), TaskError> {
    if p256dh.len() > KEY_TEXT_MAX || auth.len() > KEY_TEXT_MAX {
        return Err(TaskError::PushKeys);
    }
    let point = URL_SAFE_NO_PAD
        .decode(p256dh)
        .map_err(|_| TaskError::PushKeys)?;
    let secret = URL_SAFE_NO_PAD
        .decode(auth)
        .map_err(|_| TaskError::PushKeys)?;
    if point.len() != P256DH_LEN
        || secret.len() != AUTH_LEN
        || PublicKey::from_sec1_bytes(&point).is_err()
    {
        return Err(TaskError::PushKeys);
    }
    Ok(())
}
