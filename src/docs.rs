//! The user guide of the running version at `/doc` (DOC001,
//! `design/documentation.md`).
//!
//! `scripts/docs.sh` (and the image build) turns `docs/` into a static site with
//! Jekyll and Just the Docs, in the folder `doc` of the site root. This module only
//! serves those files. The name in a request is looked up as a path under that folder
//! by `tower_http`'s `ServeDir`, which refuses `..`; the session layer has already
//! answered 404 for dot segments, requires a login and adds `private, no-store`.
//! An unknown name gets one fixed 404 text, which never repeats the name.

use axum::{
    Router,
    extract::Request,
    handler::HandlerWithoutStateExt,
    http::{HeaderValue, StatusCode, header},
    middleware::{Next, from_fn},
    response::{IntoResponse, Response},
};
use tower_http::services::ServeDir;

/// The answer for a name that is not a file of the guide, also when the guide has not
/// been built.
const NOT_FOUND: &str = "This page is not in the documentation.";

/// The Content-Security-Policy of the guide's files. As the app's
/// (`security_headers::content_security_policy`) without a nonce, except that inline
/// styles are allowed: Just the Docs marks the current page in the menu with a
/// `<style>` in every page. Scripts stay limited to the guide's own files.
const POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; \
     frame-ancestors 'none'; object-src 'none'";

/// The routes for the guide in `<site_root>/doc`, to be merged into the app router
/// before the session layer is added. `/doc` leads to `/doc/`, which is the guide's
/// first page.
pub fn router(site_root: &str) -> Router {
    // The site root, not its `doc` folder: the request path keeps its `/doc` prefix,
    // so the redirect from a folder to its `index.html` has the right address.
    let files = ServeDir::new(site_root)
        .append_index_html_on_directories(true)
        .not_found_service(not_found.into_service());
    Router::new()
        .route_service("/doc", files.clone())
        // `{*path}` does not match an empty rest, so the first page needs its own route.
        .route_service("/doc/", files.clone())
        .route_service("/doc/{*path}", files)
        .layer(from_fn(headers))
}

/// The fixed 404 answer.
async fn not_found() -> Response {
    (StatusCode::NOT_FOUND, NOT_FOUND).into_response()
}

/// Sets the guide's policy, which the outer `security_headers::layer` then keeps,
/// and answers every other error of the file service with the fixed 404 too: a name
/// that is not valid text, another method than GET or HEAD, or a name too long for
/// the file system (a 500 from the file service).
async fn headers(req: Request, next: Next) -> Response {
    let mut response = next.run(req).await;
    let status = response.status();
    if (status.is_client_error() || status.is_server_error()) && status != StatusCode::NOT_FOUND {
        response = not_found().await;
    }
    response.headers_mut().insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(POLICY),
    );
    response
}

#[cfg(test)]
mod tests;
