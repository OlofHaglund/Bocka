//! Response helpers for the task server functions: the shared start of a
//! state-changing call (Origin guard and session), the redirects back to the view
//! (form actions), and the status and error code of the functions the dialogs
//! call (auto-save, tags, views), which do not redirect.

use leptos::{logging::warn, prelude::*};

use axum::http::{HeaderMap, header};

use super::{
    book::{self, Book, Moment, zone::Zone},
    calls::{Ask, Change, Submit, target},
    error::TaskError,
    timezone,
    views::View,
};
use crate::auth::{http as auth_http, middleware::Authenticated, service::AuthState, session};

/// The signed-in caller of a server function. Being logged in is the only
/// permission, so the caller carries only the shared dependencies and the time zone.
pub struct Caller {
    /// Shared dependencies (storage, password service).
    pub state: AuthState,
    /// The time zone of the request, if it names a known one.
    zone: Option<Zone>,
}

impl Caller {
    /// Runs `work` on the data as it is now, at this moment where the owner is
    /// ([`Book::zone_or_stored`]).
    pub async fn read<T: Send + 'static>(
        &self,
        work: impl FnOnce(&Book, Moment<'_>) -> Result<T, TaskError> + Send + 'static,
    ) -> Result<T, TaskError> {
        let zone = self.zone.clone();
        book::read(&self.state.storage, move |book| {
            let zone = book.zone_or_stored(zone);
            work(book, zone.now())
        })
        .await
    }

    /// Like [`Caller::read`], and saves what `work` changed, or nothing if it fails.
    pub async fn change<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Book, Moment<'_>) -> Result<T, TaskError> + Send + 'static,
    ) -> Result<T, TaskError> {
        let zone = self.zone.clone();
        book::change(&self.state.storage, move |book| {
            let zone = book.zone_or_stored(zone);
            work(book, zone.now())
        })
        .await
    }

    /// Stores the owner's zone for what happens while no page is open
    /// (`design/reminders.md`), when the request names one that differs from the stored one.
    /// A failure is only logged.
    pub async fn remember_zone(&self) {
        let Some(name) = self.zone.as_ref().map(|zone| zone.name().to_owned()) else {
            return;
        };
        let known = name.clone();
        let is_known = move |book: &Book| Ok(book.settings().time_zone == Some(known));
        let storage = &self.state.storage;
        let stored = match book::read(storage, is_known).await {
            Ok(true) => Ok(()),
            Ok(false) => {
                book::change(storage, move |book| {
                    book.remember_zone(&name);
                    Ok(())
                })
                .await
            }
            Err(e) => Err(e),
        };
        if let Err(e) = stored {
            warn!("cannot store the time zone: {e}");
        }
    }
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
    Ok(Caller {
        state: g.state,
        zone: request_zone().await,
    })
}

/// Starts a state-changing form action (see [`caller`]). On failure the redirect
/// is already set (`?error=origin`, or `/login` without a valid session) and
/// nothing may be written, so the function just returns.
async fn begin<C: Submit>(view: &View) -> Option<Caller> {
    match caller().await {
        Ok(caller) => Some(caller),
        Err(TaskError::Unauthenticated) => {
            leptos_axum::redirect("/login");
            None
        }
        Err(e) => {
            finish::<C>(view, Some(e));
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
    Ok(Caller {
        state,
        zone: request_zone().await,
    })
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

/// The time zone that the browser names in the `tz` cookie, if it is a known one.
pub fn cookie_zone(headers: &HeaderMap) -> Option<Zone> {
    let cookies = headers.get_all(header::COOKIE).iter();
    timezone::candidate_from_cookies(cookies.filter_map(|v| v.to_str().ok())).and_then(Zone::named)
}

/// [`cookie_zone`] of the request a server function answers.
async fn request_zone() -> Option<Zone> {
    let headers: HeaderMap = leptos_axum::extract().await.unwrap_or_default();
    cookie_zone(&headers)
}

/// Answers a call that only reads.
pub async fn ask<C, O>(call: C) -> Result<O, ServerFnError>
where
    C: Ask<O> + Send + 'static,
    O: Send + 'static,
{
    let caller = read_caller().await?;
    let answer = caller.read(move |book, now| call.ask(book, now)).await;
    answer.map_err(reject)
}

/// [`ask`], and remembers the time zone of the page ([`Caller::remember_zone`]).
pub async fn ask_from_page<C, O>(call: C) -> Result<O, ServerFnError>
where
    C: Ask<O> + Send + 'static,
    O: Send + 'static,
{
    let caller = read_caller().await?;
    caller.remember_zone().await;
    let answer = caller.read(move |book, now| call.ask(book, now)).await;
    answer.map_err(reject)
}

/// Runs a call that changes something, after the checks of [`caller`].
pub async fn change<C, O>(call: C) -> Result<O, ServerFnError>
where
    C: Change<O> + Send + 'static,
    O: Send + 'static,
{
    let caller = begin_api().await?;
    let answer = caller.change(move |book, now| call.change(book, now)).await;
    answer.map_err(reject)
}

/// Runs a call of a form on the home page and redirects to its view, also after an error.
/// Returns whether it worked, so the form can keep what was typed.
pub async fn submit<C: Submit + Send + 'static>(call: C) -> Result<bool, ServerFnError> {
    let view = View::parse(call.view());
    let Some(caller) = begin::<C>(&view).await else {
        return Ok(false);
    };
    let result = caller.change(move |book, now| call.change(book, now)).await;
    let is_done = result.is_ok();
    finish::<C>(&view, result.err());
    Ok(is_done)
}

/// Redirects after a form; internal details of an error are logged only.
fn finish<C: Submit>(view: &View, error: Option<TaskError>) {
    if let Some(TaskError::Internal(detail)) = &error {
        warn!("task internal error: {detail}");
    }
    leptos_axum::redirect(&target::<C>(view, error.as_ref()));
}
