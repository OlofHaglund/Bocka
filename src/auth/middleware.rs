//! Request middleware: resolves the session cookie, keeps the cookie fresh, and
//! redirects page requests according to the setup and login state
//! (`design/login-screen.md`).

use axum::{
    body::{Body, to_bytes},
    extract::{Request, State},
    http::{Method, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Redirect, Response},
};
use leptos::logging::warn;

use super::{instance, service::AuthState, session};

pub use super::session::Authenticated;

/// Largest request body of every route except the restore upload. Percent-encoding
/// makes one character up to 12 bytes, so this has room for the longest
/// description (2000 characters) and an event template with 50 long task lines,
/// also in emoji.
pub const BODY_LIMIT_BYTES: usize = 128 * 1024;
/// Most bytes read of an error response when looking for a malformed request.
const ERROR_BODY_BYTES: usize = 64 * 1024;

/// Resolves the session and inserts `Option<Authenticated>` into the request
/// extensions. Redirects page `GET`s by setup and login state (see
/// [`page_redirect`]) and re-sends the cookie when the expiry slid. Static files
/// under `/pkg/` skip all of it. A path with dot segments is 404 at once: the
/// page renderer resolves them, so `/icons/../settings` would pass the rules below
/// as one path and be rendered as another (APP008-A4). Browsers never send them.
pub async fn session_layer(
    State(state): State<AuthState>,
    mut req: Request,
    next: Next,
) -> Response {
    if has_dot_segments(req.uri().path()) {
        return StatusCode::NOT_FOUND.into_response();
    }
    if req.uri().path().starts_with("/pkg/") {
        return next.run(req).await;
    }
    let token = session::token_from_headers(req.headers());
    let auth = lookup(&state, token.as_deref()).await;
    let path = req.uri().path().to_owned();
    // HEAD on the user guide would tell the length of a page, and so the version.
    if req.method() == Method::GET || (req.method() == Method::HEAD && is_documentation(&path)) {
        let set_up = is_set_up(&state).await;
        if let Some(target) = page_redirect(req.method(), &path, set_up, auth.is_some()) {
            let mut response = Redirect::temporary(target).into_response();
            if is_private(&path) {
                harden_private_response(&mut response);
            }
            return response;
        }
    }
    req.extensions_mut().insert(auth.clone());
    let private = is_private(&path);
    let mut response = next.run(req).await;
    if path.starts_with("/api/") && response.status() == StatusCode::INTERNAL_SERVER_ERROR {
        response = malformed_as_bad_request(response).await;
    }
    if private {
        harden_private_response(&mut response);
    }
    refresh_cookie(&mut response, token.as_deref(), auth.as_ref());
    response
}

/// Turns the 500 with which the server-function framework answers a request it
/// cannot read (a missing or repeated field, a body over [`BODY_LIMIT_BYTES`]) into
/// a 400 with a fixed text, since the framework's text may repeat request data.
/// The function itself did not run. Any other error is returned unchanged.
async fn malformed_as_bad_request(response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = to_bytes(body, ERROR_BODY_BYTES).await else {
        warn!("server function error response could not be read");
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let malformed = [&b"Args|"[..], b"MissingArg|", b"Deserialization|"]
        .iter()
        .any(|kind| bytes.starts_with(kind));
    if !malformed {
        return Response::from_parts(parts, Body::from(bytes));
    }
    warn!("malformed server function request refused");
    parts.status = StatusCode::BAD_REQUEST;
    parts.headers.remove(header::CONTENT_LENGTH);
    Response::from_parts(parts, Body::from("Args|malformed request"))
}

/// True when a segment of `path` is `.` or `..`, also percent-encoded.
fn has_dot_segments(path: &str) -> bool {
    path.to_ascii_lowercase()
        .replace("%2e", ".")
        .split('/')
        .any(|segment| matches!(segment, "." | ".."))
}

/// Marks a response as owner-only: no shared cache or proxy may store it and the
/// browser must not reuse it, so a task list or a password form never shows up
/// after logout (TK002-A5, AU007-A5).
fn harden_private_response(response: &mut Response) {
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "private, no-store".parse().unwrap());
    // A tag or custom view handle in the URL must not reach other sites (TA002-A3).
    headers.insert(header::REFERRER_POLICY, "same-origin".parse().unwrap());
}

/// True for responses that depend on the login state or carry credentials: the
/// home page `/`, the setup, login, settings, templates and change-password pages, the backup
/// and restore routes, the user guide (DOC001) and the server functions under `/api/`.
pub fn is_private(path: &str) -> bool {
    matches!(
        path,
        "/" | "/setup"
            | "/login"
            | "/password"
            | "/settings"
            | "/templates"
            | "/settings/backup.json"
            | "/settings/restore"
            | "/sync"
    ) || path.starts_with("/api/")
        || is_documentation(path)
}

/// True for the user guide: `/doc` and everything under it (DOC001).
fn is_documentation(path: &str) -> bool {
    path == "/doc" || path.starts_with("/doc/")
}

/// Looks the token up; storage trouble is logged and treated as logged out.
async fn lookup(state: &AuthState, token: Option<&str>) -> Option<Authenticated> {
    match session::authenticate(&state.storage, token?).await {
        Ok(found) => found,
        Err(e) => {
            warn!("session lookup failed: {e}");
            None
        }
    }
}

/// Whether a password is set. Storage trouble is logged and counts as set up, so
/// an outage never opens `/setup`.
async fn is_set_up(state: &AuthState) -> bool {
    match instance::is_set_up(&state.storage).await {
        Ok(set_up) => set_up,
        Err(e) => {
            warn!("setup state lookup failed: {e}");
            true
        }
    }
}

/// Where a page `GET` must be redirected, if anywhere (the route table in
/// `design/login-screen.md`). Before setup every page goes to `/setup`, except
/// `/setup` itself, `/healthz`, the static files of the installed app (`/sw.js`, the
/// manifest, the offline page, `/icons/`, `/fonts/`; APP008), `/pkg/` and `/api/`. After setup `/setup` and
/// `/login` lead away when they are not needed, `/`, `/settings`, `/templates`, `/password` and the user guide under `/doc` need a login,
/// and `/password` leads on to `/settings` (AU007, APP003).
pub fn page_redirect(
    method: &Method,
    path: &str,
    set_up: bool,
    logged_in: bool,
) -> Option<&'static str> {
    if method != Method::GET && !(method == Method::HEAD && is_documentation(path)) {
        return None;
    }
    if !set_up {
        let exempt = matches!(
            path,
            "/setup"
                | "/healthz"
                | "/sw.js"
                | "/sw-local.js"
                | "/manifest.webmanifest"
                | "/offline.html"
                | "/offline.css"
        ) || path.starts_with("/icons/")
            || path.starts_with("/fonts/")
            || path.starts_with("/pkg/")
            || path.starts_with("/api/");
        return (!exempt).then_some("/setup");
    }
    match (path, logged_in) {
        ("/setup", false) => Some("/login"),
        ("/setup" | "/login", true) => Some("/"),
        ("/" | "/password" | "/settings" | "/templates", false) => Some("/login"),
        (path, false) if is_documentation(path) => Some("/login"),
        ("/password", true) => Some("/settings"),
        _ => None,
    }
}

/// Re-sends the cookie with the new `Max-Age` after the expiry slid, unless the
/// handler already set a cookie itself (login, logout).
fn refresh_cookie(response: &mut Response, token: Option<&str>, auth: Option<&Authenticated>) {
    let (Some(token), Some(max_age)) = (token, auth.and_then(|a| a.refreshed_max_age)) else {
        return;
    };
    if response.headers().contains_key(header::SET_COOKIE) {
        return;
    }
    if let Ok(value) = session::session_cookie(token, max_age).parse() {
        response.headers_mut().append(header::SET_COOKIE, value);
    }
}
