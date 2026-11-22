//! Request inspection helpers: who is calling, and did the request come from this site.

use std::net::{IpAddr, SocketAddr};

use axum::http::{HeaderMap, header};

use super::error::AuthError;

/// Determines the client IP.
///
/// Uses the socket peer address. Only when `trust_proxy` is set (the app runs
/// behind an ingress that appends to `X-Forwarded-For`) the rightmost entry is
/// used instead, since earlier entries are client-controlled. An unparseable
/// header falls back to the peer address.
pub fn client_ip(headers: &HeaderMap, peer: SocketAddr, trust_proxy: bool) -> IpAddr {
    if trust_proxy && let Some(ip) = rightmost_forwarded(headers) {
        return ip;
    }
    peer.ip()
}

/// Rightmost entry of the last `X-Forwarded-For` header, if it is an IP address.
fn rightmost_forwarded(headers: &HeaderMap) -> Option<IpAddr> {
    let value = headers.get_all("x-forwarded-for").iter().next_back()?;
    value.to_str().ok()?.rsplit(',').next()?.trim().parse().ok()
}

/// CSRF defence for state-changing requests: the `Origin` header must be
/// present and its host (and port) must equal the request's `Host`. Modern
/// browsers send `Origin` on every `POST`, so a missing header is rejected
/// (abuse cases AU002-A4, AU003-A4). `SameSite=Lax` on the session cookie is
/// the second layer.
pub fn check_origin(headers: &HeaderMap) -> Result<(), AuthError> {
    let Some(origin) = headers.get(header::ORIGIN) else {
        return Err(AuthError::OriginRejected);
    };
    let origin_authority = origin
        .to_str()
        .ok()
        .and_then(|o| o.split_once("://"))
        .map(|(_, rest)| rest);
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    match (origin_authority, host) {
        (Some(o), Some(h)) if o.eq_ignore_ascii_case(h) => Ok(()),
        _ => Err(AuthError::OriginRejected),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (k, v) in pairs {
            map.append(*k, HeaderValue::from_str(v).unwrap());
        }
        map
    }

    fn peer() -> SocketAddr {
        "203.0.113.9:5555".parse().unwrap()
    }

    #[test]
    fn peer_address_is_used_by_default() {
        let h = headers(&[("x-forwarded-for", "1.2.3.4")]);
        assert_eq!(client_ip(&h, peer(), false), peer().ip());
    }

    #[test]
    fn forwarded_header_is_ignored_unless_trusted() {
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 7.7.7.7")]);
        assert_eq!(client_ip(&h, peer(), false).to_string(), "203.0.113.9");
    }

    #[test]
    fn trusted_proxy_uses_rightmost_entry() {
        let h = headers(&[("x-forwarded-for", "6.6.6.6, 10.0.0.1 ,198.51.100.7")]);
        assert_eq!(client_ip(&h, peer(), true).to_string(), "198.51.100.7");
    }

    #[test]
    fn trusted_proxy_uses_last_header_instance() {
        let h = headers(&[
            ("x-forwarded-for", "6.6.6.6"),
            ("x-forwarded-for", "198.51.100.7"),
        ]);
        assert_eq!(client_ip(&h, peer(), true).to_string(), "198.51.100.7");
    }

    #[test]
    fn trusted_proxy_falls_back_on_garbage_or_missing_header() {
        let garbage = headers(&[("x-forwarded-for", "1.2.3.4, not-an-ip")]);
        assert_eq!(client_ip(&garbage, peer(), true), peer().ip());
        assert_eq!(client_ip(&HeaderMap::new(), peer(), true), peer().ip());
    }

    #[test]
    fn ipv6_forwarded_entry_is_parsed() {
        let h = headers(&[("x-forwarded-for", "2001:db8::1")]);
        assert_eq!(client_ip(&h, peer(), true).to_string(), "2001:db8::1");
    }

    #[test]
    fn missing_origin_is_rejected() {
        assert!(matches!(
            check_origin(&headers(&[("host", "example.com")])),
            Err(AuthError::OriginRejected)
        ));
    }

    #[test]
    fn matching_origin_is_allowed() {
        let h = headers(&[
            ("host", "Example.com:3000"),
            ("origin", "https://example.com:3000"),
        ]);
        assert!(check_origin(&h).is_ok());
    }

    #[test]
    fn foreign_or_malformed_origin_is_rejected() {
        for origin in [
            "https://evil.example",
            "null",
            "example.com",
            "https://example.com.evil.io",
        ] {
            let h = headers(&[("host", "example.com"), ("origin", origin)]);
            assert!(
                matches!(check_origin(&h), Err(AuthError::OriginRejected)),
                "{origin}"
            );
        }
    }

    #[test]
    fn origin_without_host_is_rejected() {
        let h = headers(&[("origin", "https://example.com")]);
        assert!(check_origin(&h).is_err());
    }
}
