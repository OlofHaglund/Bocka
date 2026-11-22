//! Glue between server functions and HTTP: request guard and response helpers.

use std::net::SocketAddr;

use axum::{
    extract::ConnectInfo,
    http::{HeaderMap, HeaderValue, header},
};
use leptos::{logging::warn, prelude::*};
use leptos_axum::ResponseOptions;

use super::{
    error::AuthError,
    request,
    service::AuthState,
    session::{self, NewSession},
};

/// What a state-changing server function learns about its request.
#[derive(Debug)]
pub struct Guarded {
    /// Shared auth dependencies.
    pub state: AuthState,
    /// Client IP as text, per the `TRUST_PROXY` setting.
    pub ip: String,
    /// The well-formed session token the browser presented, if any.
    pub token: Option<String>,
}

/// Extracts the request details and enforces the `Origin` check.
/// Must be the first thing every state-changing server function does.
pub async fn guard() -> Result<Guarded, AuthError> {
    let state = use_context::<AuthState>()
        .ok_or_else(|| AuthError::Internal("AuthState missing from context".into()))?;
    let headers: HeaderMap = leptos_axum::extract().await.map_err(internal)?;
    let ConnectInfo(peer): ConnectInfo<SocketAddr> =
        leptos_axum::extract().await.map_err(internal)?;
    request::check_origin(&headers).inspect_err(|_| {
        warn!(
            "origin check failed: origin={:?}",
            headers.get(header::ORIGIN)
        );
    })?;
    Ok(Guarded {
        ip: request::client_ip(&headers, peer, state.trust_proxy).to_string(),
        token: session::token_from_headers(&headers),
        state,
    })
}

/// The shared state and client IP for read-only server functions that need no
/// `Origin` check (they change nothing the caller controls).
pub async fn request_info() -> Result<(AuthState, String), AuthError> {
    let state = use_context::<AuthState>()
        .ok_or_else(|| AuthError::Internal("AuthState missing from context".into()))?;
    let headers: HeaderMap = leptos_axum::extract().await.map_err(internal)?;
    let ConnectInfo(peer): ConnectInfo<SocketAddr> =
        leptos_axum::extract().await.map_err(internal)?;
    let ip = request::client_ip(&headers, peer, state.trust_proxy).to_string();
    Ok((state, ip))
}

/// Maps any displayable extraction failure to an internal error.
fn internal(err: impl std::fmt::Display) -> AuthError {
    AuthError::Internal(format!("request extraction: {err}"))
}

/// Completes a setup or login: on success set the session cookie and go to `/`;
/// on failure go back to `failure_path` with an `?error=` code. Works for plain
/// form posts (no JavaScript) and for hydrated forms alike.
pub fn finish_session(result: Result<NewSession, AuthError>, failure_path: &str) {
    finish_session_to(result, "/", failure_path);
}

/// Like [`finish_session`] with a chosen success path (change password). Two
/// failures are not errors of the form but a wrong page: setup when a password
/// exists goes to `/login`, login or change before setup goes to `/setup`, and a
/// change without a session goes to `/login`; none of them shows a message.
pub fn finish_session_to(
    result: Result<NewSession, AuthError>,
    success_path: &str,
    failure_path: &str,
) {
    match result {
        Ok(new) => {
            set_cookie(&session::session_cookie(&new.token, new.max_age));
            leptos_axum::redirect(success_path);
        }
        Err(AuthError::AlreadySetUp | AuthError::Unauthenticated) => {
            leptos_axum::redirect("/login")
        }
        Err(AuthError::NotSetUp) => leptos_axum::redirect("/setup"),
        Err(e) => fail(&e, failure_path),
    }
}

/// Redirects to `path` with the error code; internal details are logged only.
pub fn fail(err: &AuthError, path: &str) {
    if let AuthError::Internal(detail) = err {
        warn!("auth internal error: {detail}");
    }
    let separator = if path.contains('?') { '&' } else { '?' };
    leptos_axum::redirect(&format!("{path}{separator}error={}", err.code()));
}

/// Adds a `Set-Cookie` header to the server function's response.
pub fn set_cookie(value: &str) {
    if let (Some(opts), Ok(value)) = (
        use_context::<ResponseOptions>(),
        HeaderValue::from_str(value),
    ) {
        opts.append_header(header::SET_COOKIE, value);
    }
}
