//! Health check endpoint for Kubernetes probes.

use axum::{Router, extract::State, http::StatusCode, routing::get};
use sqlx::PgPool;

use crate::{auth::instance, storage::file::Storage};

/// Routes for `/healthz`.
pub fn router(pool: PgPool, storage: Storage) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state((pool, storage))
}

/// Returns 200 when the database and the storage answer, 503 otherwise. The body is empty
/// so database errors are never shown to callers.
async fn healthz(State((pool, storage)): State<(PgPool, Storage)>) -> StatusCode {
    let database = sqlx::query("SELECT 1").execute(&pool).await;
    if database.is_err() || instance::is_set_up(&storage).await.is_err() {
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    StatusCode::OK
}
