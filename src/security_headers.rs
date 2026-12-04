//! Security response headers on every response (`design/conventions.md`,
//! "Security headers").
//!
//! [`layer`] adds the fixed headers and a Content-Security-Policy without script
//! nonce (enough for JSON, static files and redirects). For HTML pages the shell
//! calls [`set_page_csp`], which puts the policy with the page's per-request
//! nonce into the response first; [`layer`] never overwrites a policy that is
//! already set. HSTS is left to the reverse proxy (AS-1).

use axum::{
    extract::Request,
    http::{HeaderName, HeaderValue, header},
    middleware::Next,
    response::Response,
};

/// Fixed headers sent on every response: name and value.
const FIXED_HEADERS: [(HeaderName, &str); 5] = [
    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    (header::REFERRER_POLICY, "same-origin"),
    (header::X_FRAME_OPTIONS, "DENY"),
    (
        HeaderName::from_static("cross-origin-opener-policy"),
        "same-origin",
    ),
    (
        HeaderName::from_static("permissions-policy"),
        "camera=(), microphone=(), geolocation=(), payment=(), usb=()",
    ),
];

/// Address of the `cargo leptos watch` live-reload socket, allowed in debug builds only.
const DEV_RELOAD_SOCKETS: &str = "ws://127.0.0.1:3001 ws://localhost:3001";

/// Builds the Content-Security-Policy. With a `nonce`, inline scripts carrying
/// it may run (hydration bootstrap, live reload); without one no inline script runs.
/// `'wasm-unsafe-eval'` is needed to compile the WebAssembly bundle.
pub fn content_security_policy(nonce: Option<&str>) -> String {
    let nonce_source = nonce.map(|n| format!(" 'nonce-{n}'")).unwrap_or_default();
    let dev_sockets = if cfg!(debug_assertions) {
        format!(" {DEV_RELOAD_SOCKETS}")
    } else {
        String::new()
    };
    format!(
        "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'{nonce_source}; \
         style-src 'self'; img-src 'self' data:; connect-src 'self'{dev_sockets}; \
         worker-src 'self'; manifest-src 'self'; base-uri 'none'; form-action 'self'; \
         frame-ancestors 'none'; object-src 'none'"
    )
}

/// Called while an HTML page renders: sets the policy with this page's nonce.
/// Does nothing without a nonce or a response context.
pub fn set_page_csp() {
    use leptos::prelude::use_context;
    let Some(nonce) = leptos::nonce::use_nonce() else {
        return;
    };
    let Some(options) = use_context::<leptos_axum::ResponseOptions>() else {
        return;
    };
    if let Ok(value) = HeaderValue::from_str(&content_security_policy(Some(&nonce))) {
        options.insert_header(header::CONTENT_SECURITY_POLICY, value);
    }
}

/// Middleware adding the fixed headers and, when absent, the nonce-less policy and
/// `Cache-Control: no-cache`. Without the latter browsers may keep the old script and
/// WebAssembly files for hours after an upgrade; they don't fit the new page, which
/// then only half works. The browser still caches them, but asks first (304).
pub async fn layer(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    for (name, value) in FIXED_HEADERS {
        headers.insert(name, HeaderValue::from_static(value));
    }
    if !headers.contains_key(header::CONTENT_SECURITY_POLICY)
        && let Ok(value) = HeaderValue::from_str(&content_security_policy(None))
    {
        headers.insert(header::CONTENT_SECURITY_POLICY, value);
    }
    headers
        .entry(header::CACHE_CONTROL)
        .or_insert(HeaderValue::from_static("no-cache"));
    response
}
