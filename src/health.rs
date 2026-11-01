//! Health check endpoint for Kubernetes probes.

use axum::{Router, extract::State, http::StatusCode, routing::get};
use sqlx::PgPool;

/// Routes for `/healthz`.
pub fn router(pool: PgPool) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .with_state(pool)
}

/// Returns 200 when the database answers, 503 otherwise. The body is empty
/// so database errors are never shown to callers.
async fn healthz(State(pool): State<PgPool>) -> StatusCode {
    match sqlx::query("SELECT 1").execute(&pool).await {
        Ok(_) => StatusCode::OK,
        Err(_) => StatusCode::SERVICE_UNAVAILABLE,
    }
}
