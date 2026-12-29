//! Response helpers for the task server functions: the shared start of a
//! state-changing call (Origin guard and session), the redirects back to the view
//! (form actions), and the status and error code of the functions the dialogs
//! call (auto-save, tags, views), which do not redirect.

use leptos::{logging::warn, prelude::*};

use super::{error::TaskError, views::View};
use crate::auth::{http as auth_http, middleware::Authenticated, service::AuthState, session};

/// The signed-in caller of a server function. Being logged in is the only
/// permission, so the caller carries only the shared dependencies.
pub struct Caller {
    /// Shared dependencies (storage, database pool).
    pub state: AuthState,
}

/// Runs the `Origin` guard first, then resolves the session with
/// `session::authenticate`. Errors are [`TaskError::OriginRejected`], and
/// [`TaskError::Unauthenticated`] for a missing, unknown or expired session (a
/// lookup failure counts as logged out). Nothing may be written on error.
pub async fn caller() -> Result<Caller, TaskError> {
    let g = auth_http::guard().await?;
    let session = match g.token.as_deref() {
        Some(token) => match session::authenticate(&g.state.storage, token).await {
            Ok(found) => found,
            Err(e) => {
                warn!("session lookup failed: {e}");
                None
            }
        },
        None => None,
    };
    if session.is_none() {
        warn!("task change without a valid session: ip={}", g.ip);
        return Err(TaskError::Unauthenticated);
    }
    Ok(Caller { state: g.state })
}

/// Starts a state-changing form action (see [`caller`]). On failure the redirect
/// is already set (`?error=origin`, or `/login` without a valid session) and
/// nothing may be written, so the function just returns.
pub async fn begin(view: &View) -> Option<Caller> {
    match caller().await {
        Ok(caller) => Some(caller),
        Err(TaskError::Unauthenticated) => {
            leptos_axum::redirect("/login");
            None
        }
        Err(e) => {
            fail(&e, view);
            None
        }
    }
}

/// Starts a state-changing function that does not redirect (see [`caller`]); the
/// error is turned into the response by [`reject`].
pub async fn begin_api() -> Result<Caller, ServerFnError> {
    caller().await.map_err(reject)
}

/// The caller of a read-only server function: the request's
/// `Option<Authenticated>` extension must hold a session, plus the shared state.
/// No session is status 401 and the error code `unauthenticated`; nothing is read.
pub async fn read_caller() -> Result<Caller, ServerFnError> {
    use axum::Extension;
    let Extension(session): Extension<Option<Authenticated>> = leptos_axum::extract().await?;
    if session.is_none() {
        match auth_http::request_info().await {
            Ok((_, ip)) => warn!("read without a session: ip={ip}"),
            Err(e) => warn!("read without a session: {e}"),
        }
        return Err(reject(TaskError::Unauthenticated));
    }
    let state = use_context::<AuthState>()
        .ok_or_else(|| ServerFnError::new("AuthState missing from context"))?;
    Ok(Caller { state })
}

/// Turns a service error into the answer of a dialog function: sets the HTTP
/// status (401 unauthenticated, 403 origin, 404 gone, 500 server, 400 for every
/// rule or limit) and returns an error that carries only the code. Internal
/// details are logged, never sent.
pub fn reject(err: TaskError) -> ServerFnError {
    let status = match &err {
        TaskError::Unauthenticated => axum::http::StatusCode::UNAUTHORIZED,
        TaskError::OriginRejected => axum::http::StatusCode::FORBIDDEN,
        TaskError::Gone
        | TaskError::ViewGone
        | TaskError::UndoGone
        | TaskError::EventGone
        | TaskError::Template(super::templates::TemplateError::Gone)
        | TaskError::Tag(super::tags::TagError::Gone) => axum::http::StatusCode::NOT_FOUND,
        TaskError::Internal(detail) => {
            warn!("task internal error: {detail}");
            axum::http::StatusCode::INTERNAL_SERVER_ERROR
        }
        _ => axum::http::StatusCode::BAD_REQUEST,
    };
    if let Some(options) = use_context::<leptos_axum::ResponseOptions>() {
        options.set_status(status);
    }
    ServerFnError::new(err.code())
}

/// The time zone of the request: the `tz` cookie if it names a zone the database
/// knows, otherwise the fallback ([`super::timezone::resolve`]). A request whose
/// headers cannot be read gets the fallback.
pub async fn request_zone(pool: &sqlx::PgPool) -> String {
    use super::timezone;
    use axum::http::{HeaderMap, header};
    let headers: HeaderMap = leptos_axum::extract().await.unwrap_or_default();
    let candidate = timezone::candidate_from_cookies(
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    timezone::resolve(pool, candidate).await
}

/// Stores the owner's zone for the reminder scheduler when the request's `tz` cookie
/// names a known zone that differs from the stored one (`design/reminders.md`).
/// A missing or unknown cookie changes nothing. Failures are only logged.
pub async fn remember_zone(pool: &sqlx::PgPool) {
    use super::timezone;
    use axum::http::{HeaderMap, header};
    let headers: HeaderMap = leptos_axum::extract().await.unwrap_or_default();
    let candidate = timezone::candidate_from_cookies(
        headers
            .get_all(header::COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok()),
    );
    if let Some(zone) = timezone::accepted(pool, candidate).await
        && let Err(e) = crate::reminders::store::remember_zone(pool, &zone).await
    {
        warn!("cannot store the time zone: {e}");
    }
}

/// Redirects back to the view: `/?view=<canonical>`.
pub fn done(view: &View) {
    leptos_axum::redirect(&format!("/?view={}", view.to_value()));
}

/// Redirects to `/?view=<canonical>&error=<code>`; internal details are logged
/// only. Request values (title, dates, handle, the raw view) are never part of
/// the URL.
pub fn fail(err: &TaskError, view: &View) {
    if let TaskError::Internal(detail) = err {
        warn!("task internal error: {detail}");
    }
    leptos_axum::redirect(&format!("/?view={}&error={}", view.to_value(), err.code()));
}
