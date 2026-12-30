//! The two plain axum routes of the settings page (`design/settings.md`). They
//! are not server functions: one downloads a file, the other takes a multipart
//! upload with its own 8 MiB body limit (the rest of the app keeps 128 KB). Both
//! need the session layer, which supplies the `Option<Authenticated>` extension and
//! the `private, no-store` header.

use std::{
    net::SocketAddr,
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, FromRequest, Multipart, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
};
use leptos::logging::{log, warn};

use super::{
    book::{Counts, export},
    check::check,
    format,
};
use crate::{
    auth::{
        error::AuthError,
        request,
        service::{self, AuthState},
        session::Authenticated,
    },
    storage::Read,
    sync,
    tasks::{
        book::{
            self,
            records::{SETTINGS, SETTINGS_ID},
            zone::Zone,
        },
        error::TaskError,
        http::cookie_zone,
    },
};

/// Largest restore upload: the whole request body, file and form fields.
pub const RESTORE_LIMIT_BYTES: usize = 8 * 1024 * 1024;

/// The routes, to be merged into the app router before the session layer is added.
pub fn router(state: AuthState) -> Router {
    Router::new()
        .route("/settings/backup.json", get(download))
        .route(
            "/settings/restore",
            post(restore).layer(DefaultBodyLimit::max(RESTORE_LIMIT_BYTES)),
        )
        .with_state(state)
}

/// `GET /settings/backup.json` (APP001): the backup as a download. Without a session
/// it is 401 with no body. The response is JSON that cannot run as a script
/// (`nosniff`, no CORS headers), is never cached and is named by the date only.
async fn download(
    State(state): State<AuthState>,
    Extension(auth): Extension<Option<Authenticated>>,
    headers: HeaderMap,
) -> Response {
    if auth.is_none() {
        warn!("backup download without a valid session");
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let zone = cookie_zone(&headers);
    let made = book::read(&state.storage, move |book| {
        let zone = book.zone_or_stored(zone);
        export(book, zone.now())
    });
    match made.await {
        Ok(file) => {
            log!(
                "backup downloaded: tasks={} bytes={}",
                file.tasks,
                file.json.len()
            );
            let disposition = format!(
                "attachment; filename=\"bocka-backup-{}.json\"",
                file.file_date
            );
            let mut response = Response::new(Body::from(file.json));
            let out = response.headers_mut();
            out.insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            if let Ok(value) = HeaderValue::from_str(&disposition) {
                out.insert(header::CONTENT_DISPOSITION, value);
            }
            out.insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("private, no-store"),
            );
            out.insert(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            );
            response
        }
        Err(e) => {
            warn!("backup export failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Back to the settings page with an error code.
fn refuse(code: &str) -> Response {
    Redirect::to(&format!("/settings?error={code}")).into_response()
}

/// What the upload form carried.
struct Upload {
    /// The file field's bytes, if present.
    file: Option<Vec<u8>>,
}

/// `POST /settings/restore` (APP002), in this order: the `Origin` check, the
/// session, the current password (throttle shared with login; a wrong one is a
/// login failure), the whole file is parsed and validated, and only then one
/// transaction replaces the data. Every refusal redirects to
/// `/settings?error=<code>` and writes nothing; success to
/// `/settings?notice=restored` with the counts.
async fn restore(
    State(state): State<AuthState>,
    Extension(auth): Extension<Option<Authenticated>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    req: Request,
) -> Response {
    let headers = req.headers().clone();
    if let Err(e) = request::check_origin(&headers) {
        warn!(
            "origin check failed: origin={:?}",
            headers.get(header::ORIGIN)
        );
        return refuse(e.code());
    }
    if auth.is_none() {
        warn!("restore without a valid session");
        return Redirect::to("/login").into_response();
    }
    let ip = request::client_ip(&headers, peer, state.trust_proxy).to_string();
    let multipart = match Multipart::from_request(req, &()).await {
        Ok(multipart) => multipart,
        Err(_) => return refuse("backup_json"),
    };
    let upload = match read_upload(multipart, &state, &ip).await {
        Ok(upload) => upload,
        Err(code) => return refuse(code),
    };
    let Some(bytes) = upload.file else {
        warn!("restore refused: no file");
        return refuse("backup_json");
    };
    match run_restore(&state, &bytes).await {
        Ok(counts) => Redirect::to(&format!(
            "/settings?notice=restored&tasks={}&tags={}&views={}&events={}",
            counts.tasks, counts.tags, counts.views, counts.events
        ))
        .into_response(),
        Err(code) => refuse(code),
    }
}

/// Reads the form fields. The password is verified the moment it arrives, so a
/// wrong one never makes the server read the rest of the file; a form without a
/// password counts as a wrong one. Returns an error code for a refusal.
async fn read_upload(
    mut multipart: Multipart,
    state: &AuthState,
    ip: &str,
) -> Result<Upload, &'static str> {
    let mut file = None;
    let mut verified = false;
    loop {
        let field = match multipart.next_field().await {
            Ok(Some(field)) => field,
            Ok(None) => break,
            Err(e) => return Err(upload_error(&e)),
        };
        match field.name() {
            Some("password") if !verified => {
                let bytes = field.bytes().await.map_err(|e| upload_error(&e))?;
                let password = String::from_utf8_lossy(&bytes).into_owned();
                verify(state, &password, ip).await?;
                verified = true;
            }
            Some("file") if file.is_none() => {
                let bytes = field.bytes().await.map_err(|e| upload_error(&e))?;
                file = Some(bytes.to_vec());
            }
            _ => {}
        }
    }
    if !verified {
        verify(state, "", ip).await?;
    }
    Ok(Upload { file })
}

/// Checks the current password; the error is the code for the redirect.
async fn verify(state: &AuthState, password: &str, ip: &str) -> Result<(), &'static str> {
    service::verify_current_password(state, password, ip)
        .await
        .map_err(|e| {
            if let AuthError::Internal(detail) = &e {
                warn!("restore password check failed: {detail}");
            }
            e.code()
        })
}

/// The code for a failed upload: too large, or not a readable form.
fn upload_error(err: &axum::extract::multipart::MultipartError) -> &'static str {
    if err.status() == StatusCode::PAYLOAD_TOO_LARGE {
        warn!("restore refused: upload too large");
        "backup_large"
    } else {
        warn!("restore refused: unreadable upload");
        "backup_json"
    }
}

/// Parses, validates and restores. The error is the code for the redirect; the
/// position of a validation error is logged, never the content.
async fn run_restore(state: &AuthState, bytes: &[u8]) -> Result<Counts, &'static str> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let checked = format::parse(bytes)
        .and_then(|backup| check(&backup, now))
        .map_err(|e| {
            warn!("restore refused: {}", e.describe());
            e.code
        })?;
    let restored = state.storage.write(move |tx| {
        // The settings stay, and with them the zone, also when a task can't be read.
        let settings = tx.get(&SETTINGS, SETTINGS_ID)?.unwrap_or_default();
        let zone = Zone::or_utc(settings.time_zone.as_deref());
        let now = zone.now();
        let counts = super::book::restore(tx, &checked, now)?;
        sync::server::note_restore(tx, now.at)?;
        Ok::<_, TaskError>(counts)
    });
    match restored.await {
        Ok((before, after)) => {
            log!("restore done: replaced {before:?} with {after:?}");
            Ok(after)
        }
        Err(e) => {
            warn!("restore failed, nothing changed: {e}");
            Err(e.code())
        }
    }
}
