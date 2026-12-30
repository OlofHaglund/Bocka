//! The complete HTTP router. The server (`main.rs`) and the HTTP tests both build it
//! here, so the tests see the same routes, layers and headers as a browser does.

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware::{from_fn, from_fn_with_state},
    response::Redirect,
    routing::get,
};
use leptos::prelude::*;
use leptos_axum::{AxumRouteListing, LeptosRoutes, generate_route_list};
use std::sync::LazyLock;

use crate::{
    app::{App, local_shell, sync_shell},
    auth::{
        middleware::{BODY_LIMIT_BYTES, session_layer},
        service::AuthState,
    },
    backup, docs, health, security_headers, sync,
};

/// The app's pages. Generated once per process: while Leptos generates the list, it
/// stops data loading in the whole process, and a page rendered at that moment never
/// completes (`design/conventions.md`, "Generating the route list").
static ROUTES: LazyLock<Vec<AxumRouteListing>> = LazyLock::new(|| generate_route_list(App));

/// The pages about the password, which lead home when there is none.
const NOT_LOCAL: [&str; 3] = ["/login", "/setup", "/password"];

/// Leads to the home page.
async fn lead_home() -> Redirect {
    Redirect::to("/")
}

/// Builds the router of a server without data (APP010): the same page for every path of the
/// app, the static files, the user guide and `/healthz`. There are no server functions, no
/// login and nothing is stored.
pub fn build_local(leptos_options: LeptosOptions) -> Router {
    let site_root = leptos_options.site_root.clone();
    let shell = {
        let leptos_options = leptos_options.clone();
        leptos_axum::render_app_to_stream(move || local_shell(leptos_options.clone()))
    };
    // Not `leptos_routes`: that also adds the address of every server function.
    let mut pages = Router::new();
    let paths = ROUTES.iter().map(AxumRouteListing::path);
    for path in paths.filter(|path| !NOT_LOCAL.contains(path)) {
        let page = shell.clone();
        pages = pages.route(path, get(page));
    }
    for path in NOT_LOCAL {
        pages = pages.route(path, get(lead_home));
    }
    pages
        .route_service(
            &leptos_axum::site_pkg_dir_service_route_path(&leptos_options),
            leptos_axum::site_pkg_dir_service(&leptos_options),
        )
        .fallback(leptos_axum::file_and_error_handler(local_shell))
        .with_state(leptos_options)
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        .merge(docs::router(&site_root))
        .merge(health::router_without_data())
        .layer(from_fn(security_headers::layer))
}

/// Builds the router: pages, server functions, static files, backup and restore, the
/// user guide and `/healthz`, with the session layer, the body limit and the security headers.
pub fn build(auth_state: AuthState, leptos_options: LeptosOptions) -> Router {
    build_with(auth_state, leptos_options, |options| {
        sync_shell(options).into_any()
    })
}

/// [`build`], but with every page made by the server, as the browser makes it: for the tests
/// of the markup.
#[cfg(test)]
pub(crate) fn build_rendered(auth_state: AuthState, leptos_options: LeptosOptions) -> Router {
    build_with(auth_state, leptos_options, |options| {
        crate::app::shell(options).into_any()
    })
}

/// The router with the documents of `shell`.
fn build_with(
    auth_state: AuthState,
    leptos_options: LeptosOptions,
    shell: fn(LeptosOptions) -> AnyView,
) -> Router {
    let health = health::router(auth_state.storage.clone());
    let site_root = leptos_options.site_root.clone();
    // Server functions get the storage, hashing service and proxy setting as context.
    let context_state = auth_state.clone();
    Router::new()
        .leptos_routes_with_context(
            &leptos_options,
            ROUTES.clone(),
            move || provide_context(context_state.clone()),
            {
                let leptos_options = leptos_options.clone();
                move || shell(leptos_options.clone())
            },
        )
        // The scripts and WebAssembly: unlike the fallback, this service answers 304
        // when the browser's copy is current (`security_headers::layer`).
        .route_service(
            &leptos_axum::site_pkg_dir_service_route_path(&leptos_options),
            leptos_axum::site_pkg_dir_service(&leptos_options),
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(leptos_options)
        .layer(DefaultBodyLimit::max(BODY_LIMIT_BYTES))
        // Backup download and restore upload (APP001, APP002): merged after the
        // 128 KB limit so only the restore route has its own, larger one.
        .merge(backup::router(auth_state.clone()))
        .merge(sync::http::router(auth_state.clone()))
        // The user guide of this version (DOC001).
        .merge(docs::router(&site_root))
        .layer(from_fn_with_state(auth_state, session_layer))
        .merge(health)
        // Outermost: every response, including static files and `/healthz`.
        .layer(from_fn(security_headers::layer))
}
