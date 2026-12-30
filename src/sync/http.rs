//! The route `POST /sync` (`design/sync.md`). A plain axum route: it has a larger body limit
//! than the server functions, and answers of its own without a session.

use std::net::SocketAddr;

use axum::{
    Extension, Json, Router,
    body::{Body, to_bytes},
    extract::{ConnectInfo, DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::post,
};
use leptos::logging::warn;

use super::{APP_VERSION, MAX_OPS, NoSession, REQUEST_LIMIT_BYTES, Request, server};
use crate::{
    auth::{
        request,
        service::AuthState,
        session::{self, Authenticated},
    },
    clock,
    tasks::validation::parse_handle,
};

/// The route, to be merged into the app router before the session layer is added.
pub fn router(state: AuthState) -> Router {
    Router::new()
        .route(
            "/sync",
            post(sync).layer(DefaultBodyLimit::max(REQUEST_LIMIT_BYTES)),
        )
        .with_state(state)
}

/// Takes the waiting changes of a device and answers with what changed. The Origin check
/// comes first, then the session; only then the body is read.
async fn sync(
    State(state): State<AuthState>,
    Extension(auth): Extension<Option<Authenticated>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    if let Err(e) = request::check_origin(&headers) {
        warn!(
            "origin check failed: origin={:?}",
            headers.get(header::ORIGIN)
        );
        return (StatusCode::FORBIDDEN, e.code()).into_response();
    }
    if auth.is_none() {
        let ip = request::client_ip(&headers, peer, state.trust_proxy);
        return no_session(&state, &headers, &ip.to_string()).await;
    }
    let Ok(bytes) = to_bytes(body, REQUEST_LIMIT_BYTES).await else {
        warn!("sync refused: the request is too large or was cut off");
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    };
    // The version first: another one may write the rest differently.
    if version(&bytes).as_deref() != Some(APP_VERSION) {
        warn!("sync refused: the app on the device is another version");
        return StatusCode::CONFLICT.into_response();
    }
    let request = match serde_json::from_slice::<Request>(&bytes) {
        Ok(request) if is_valid(&request) => request,
        _ => {
            warn!("sync refused: malformed request");
            return StatusCode::BAD_REQUEST.into_response();
        }
    };
    let session = session::token_from_headers(&headers).map(|token| session::key(&token));
    let session = session.unwrap_or_default();
    let work = move |tx: &mut _| server::receive(tx, request, &session, clock::now());
    match state.storage.write(work).await {
        Ok(answer) => Json(answer).into_response(),
        Err(e) => {
            warn!("sync failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// The version of the app that wrote a request.
fn version(bytes: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Start {
        version: String,
    }
    let start: Start = serde_json::from_slice(bytes).ok()?;
    Some(start.version)
}

/// Checks what the types don't: the id, and that the changes are few and in order.
fn is_valid(request: &Request) -> bool {
    let numbers = request.ops.iter().map(|waiting| waiting.seq);
    parse_handle(&request.device).as_ref() == Some(&request.device)
        && request.ops.len() <= MAX_OPS
        && numbers.is_sorted_by(|a, b| a < b)
}

/// The answer without a valid session: whether the device must delete its copy.
async fn no_session(state: &AuthState, headers: &HeaderMap, ip: &str) -> Response {
    let ended = match session::token_from_headers(headers) {
        None => Ok(false),
        Some(token) => {
            let find = move |tx: &_| session::was_ended(tx, &token);
            state.storage.read(find).await
        }
    };
    match ended {
        Ok(ended) => {
            warn!("sync without a valid session: ip={ip} ended_elsewhere={ended}");
            (StatusCode::UNAUTHORIZED, Json(NoSession { ended })).into_response()
        }
        Err(e) => {
            warn!("session lookup failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}
