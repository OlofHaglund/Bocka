//! Shared in-process HTTP harness for the auth and task tests: the real router
//! (Leptos routes, server functions, session layer, body limit) is called with
//! `tower::ServiceExt::oneshot`, no socket is opened.
//!
//! Server functions are reached under their `PATH` (a hashed URL), e.g.
//! `Login::PATH`.

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit},
    http::{HeaderMap, Request, StatusCode, header},
    middleware::from_fn_with_state,
};
use leptos::prelude::*;
use leptos_axum::{LeptosRoutes, generate_route_list};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{
    app::{App, shell},
    auth::{
        middleware::{BODY_LIMIT_BYTES, session_layer},
        service::AuthState,
    },
};

/// The host the requests claim to be sent to; a matching `Origin` passes the check.
pub(crate) const HOST: &str = "app.test";

/// Process-wide lock for server-side page renders; see [`serialize_page_renders`].
pub(crate) static SSR_LOCK: std::sync::LazyLock<std::sync::Arc<tokio::sync::Mutex<()>>> =
    std::sync::LazyLock::new(Default::default);

thread_local! {
    /// The render lock held by this test's thread until the thread ends.
    static SSR_HELD: std::cell::RefCell<Option<tokio::sync::OwnedMutexGuard<()>>> =
        const { std::cell::RefCell::new(None) };
}

/// Makes the calling test the only one rendering pages, until its thread ends.
///
/// Leptos keeps process-global state while it renders a page (`AsyncTransition`
/// in `reactive_graph::transition`, used by `leptos_router`'s route matching), and
/// concurrent renders on several threads can leave a response body that never
/// completes. Production serves requests concurrently on one runtime, but the
/// test harness runs many tests (each with its own runtime and thread) at once,
/// so page renders are serialised here. Held until the thread exits so that
/// background render tasks of this test are over before the next test renders.
/// A hang is still possible, rarely (`design/conventions.md`, "Page renders that
/// hang in tests").
pub(crate) async fn serialize_page_renders() {
    if SSR_HELD.with(|held| held.borrow().is_some()) {
        return;
    }
    let guard = SSR_LOCK.clone().lock_owned().await;
    SSR_HELD.with(|held| *held.borrow_mut() = Some(guard));
}

/// Upper bound for one request including its streamed body.
pub(crate) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The largest body the router accepts: the limit `main.rs` sets.
pub(crate) const BODY_LIMIT: usize = BODY_LIMIT_BYTES;

/// The fixed body of the 400 that answers a server function request the framework
/// cannot read (`design/conventions.md`, "Malformed and oversized requests").
pub(crate) const MALFORMED: &str = "Args|malformed request";

/// The response of one in-process request.
pub(crate) struct Reply {
    /// Status code.
    pub(crate) status: StatusCode,
    /// Response headers.
    pub(crate) headers: HeaderMap,
    /// Body as text.
    pub(crate) body: String,
}

impl Reply {
    /// The `Location` header, or an empty string.
    pub(crate) fn location(&self) -> &str {
        self.headers
            .get(header::LOCATION)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
}

/// Builds the same router as `main.rs`, on the given pool.
pub(crate) fn app(pool: &PgPool) -> Router {
    let state = AuthState::new(pool.clone(), false).unwrap();
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root("target/site")
        .build();
    let routes = generate_route_list(App);
    let context_state = state.clone();
    Router::new()
        .leptos_routes_with_context(
            &options,
            routes,
            move || provide_context(context_state.clone()),
            {
                let options = options.clone();
                move || shell(options.clone())
            },
        )
        .fallback(leptos_axum::file_and_error_handler(shell))
        .with_state(options)
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .merge(crate::backup::router(state.clone()))
        .layer(from_fn_with_state(state, session_layer))
}

/// How a test request is built.
pub(crate) struct Call<'a> {
    /// `GET` or `POST`.
    pub(crate) method: &'a str,
    /// Path and query.
    pub(crate) path: String,
    /// Values for separate `Cookie` headers.
    pub(crate) cookies: Vec<String>,
    /// The `Origin` header, if any.
    pub(crate) origin: Option<&'a str>,
    /// The `Accept` header.
    pub(crate) accept: &'a str,
    /// The request body.
    pub(crate) body: String,
    /// The peer address of the connection (the client IP unless a proxy is trusted).
    pub(crate) peer: &'a str,
    /// Extra raw headers (name, value).
    pub(crate) extra: Vec<(&'static str, String)>,
}

impl<'a> Call<'a> {
    /// A `GET` of `path`.
    pub(crate) fn get(path: &str) -> Self {
        Call {
            method: "GET",
            path: path.to_string(),
            cookies: Vec::new(),
            origin: None,
            accept: "text/html",
            body: String::new(),
            peer: "203.0.113.7:4000",
            extra: Vec::new(),
        }
    }

    /// A form post of `body` to `path`, with the matching `Origin`.
    pub(crate) fn post(path: &str, body: impl Into<String>) -> Self {
        Call {
            method: "POST",
            path: path.to_string(),
            cookies: Vec::new(),
            origin: Some("http://app.test"),
            accept: "text/html",
            body: body.into(),
            peer: "203.0.113.7:4000",
            extra: Vec::new(),
        }
    }

    /// Adds a `Cookie` header with this raw value.
    pub(crate) fn cookie(mut self, value: impl Into<String>) -> Self {
        self.cookies.push(value.into());
        self
    }

    /// Adds the session cookie for `token`.
    pub(crate) fn session(self, token: &str) -> Self {
        self.cookie(format!("session={token}"))
    }

    /// Adds a `tz` cookie (in its own header).
    pub(crate) fn tz(self, zone: &str) -> Self {
        self.cookie(format!("tz={zone}"))
    }

    /// Asks for a JSON answer, as the hydrated page does (no redirect on success).
    pub(crate) fn json(mut self) -> Self {
        self.accept = "application/json";
        self
    }

    /// Sets the connection's peer address (`ip:port`), to test per-IP limits.
    pub(crate) fn peer(mut self, peer: &'a str) -> Self {
        self.peer = peer;
        self
    }

    /// Adds a raw request header.
    pub(crate) fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.extra.push((name, value.into()));
        self
    }

    /// Replaces the `Origin` header (`None` removes it).
    pub(crate) fn origin(mut self, origin: Option<&'a str>) -> Self {
        self.origin = origin;
        self
    }
}

/// Sends the call through the router and reads the whole response.
pub(crate) async fn send(router: &Router, call: Call<'_>) -> Reply {
    let mut req = Request::builder()
        .method(call.method)
        .uri(&call.path)
        .header(header::HOST, HOST)
        .header(header::ACCEPT, call.accept);
    if call.method == "POST" {
        req = req.header(header::CONTENT_TYPE, "application/x-www-form-urlencoded");
    }
    for c in &call.cookies {
        req = req.header(header::COOKIE, c);
    }
    if let Some(o) = call.origin {
        req = req.header(header::ORIGIN, o);
    }
    for (name, value) in &call.extra {
        req = req.header(*name, value);
    }
    let mut req = req.body(Body::from(call.body)).unwrap();
    req.extensions_mut().insert(ConnectInfo(
        call.peer.parse::<std::net::SocketAddr>().unwrap(),
    ));
    if call.method == "GET" {
        serialize_page_renders().await;
    }
    let label = format!("{} {}", call.method, call.path);
    // The whole exchange, including reading the (streamed) body, is bounded, so a
    // response that never completes fails the test instead of blocking the suite.
    let stage = std::cell::Cell::new("waiting for the response head");
    let exchange = async {
        let response = router.clone().oneshot(req).await.unwrap();
        let (parts, body) = response.into_parts();
        stage.set("reading the response body");
        let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
        Reply {
            status: parts.status,
            headers: parts.headers,
            body: String::from_utf8_lossy(&bytes).into_owned(),
        }
    };
    tokio::time::timeout(REQUEST_TIMEOUT, exchange)
        .await
        .unwrap_or_else(|_| {
            panic!(
                "HANG: {label} stuck {} for {REQUEST_TIMEOUT:?}",
                stage.get()
            )
        })
}

/// A call to a dialog function (`get_task_detail`, `update_task_*`, the tag and view
/// functions): form-encoded body, `Accept: application/json`, a matching `Origin`
/// and the session cookie of `token`.
pub(crate) fn api<'a>(path: &str, body: impl Into<String>, token: &str) -> Call<'a> {
    Call::post(path, body).json().session(token)
}

/// The `Origin` values that must be refused (foreign, `null`, look-alikes);
/// `None` stands for no `Origin` header at all.
pub(crate) const BAD_ORIGINS: [Option<&str>; 6] = [
    None,
    Some("null"),
    Some("http://evil.test"),
    Some("https://evil.test"),
    Some("http://app.test.evil.test"),
    Some("http://evil.test/app.test"),
];

/// Percent-encodes every byte that is not an ASCII letter or digit, so hostile
/// values travel safely inside a form body.
pub(crate) fn enc(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// True when the reply is a redirect to `target`.
pub(crate) fn redirects_to(reply: &Reply, target: &str) -> bool {
    reply.status.is_redirection() && reply.location() == target
}

impl Reply {
    /// All `Set-Cookie` header values.
    pub(crate) fn set_cookies(&self) -> Vec<String> {
        self.headers
            .get_all(header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok().map(str::to_owned))
            .collect()
    }

    /// The raw token of the `session` cookie set by this reply, if it sets one
    /// (an empty value, as in a cleared cookie, counts as none).
    pub(crate) fn session_token(&self) -> Option<String> {
        self.set_cookies()
            .iter()
            .find_map(|c| c.strip_prefix("session="))
            .and_then(|rest| rest.split(';').next())
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
    }
}
