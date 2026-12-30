//! Health check endpoint for Kubernetes probes.

use axum::{Router, extract::State, http::StatusCode, routing::get};

use crate::{auth::instance, storage::file::Storage};

/// Routes for `/healthz`.
pub fn router(storage: Storage) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(storage)
}

/// Returns 200 when the storage answers, 503 otherwise. The body is empty, so errors are never
/// shown to callers.
async fn healthz(State(storage): State<Storage>) -> StatusCode {
    match instance::is_set_up(&storage).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}

/// The router of a server without data (APP010): it is ready as soon as it answers.
pub fn router_without_data() -> Router {
    Router::new().route("/healthz", get(alive))
}

/// Answers `ok`.
async fn alive() -> &'static str {
    "ok"
}
