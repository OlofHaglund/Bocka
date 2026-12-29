//! Shared in-process HTTP harness for the auth and task tests: the real router
//! ([`crate::router::build`]) is called with `tower::ServiceExt::oneshot`, no socket
//! is opened.
//!
//! Server functions are reached under their `PATH` (a hashed URL), e.g.
//! `Login::PATH`.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex, PoisonError},
};

use axum::{
    Router,
    body::Body,
    extract::ConnectInfo,
    http::{HeaderMap, Request, StatusCode, header},
};
use leptos::prelude::*;
use sqlx::PgPool;
use tower::ServiceExt;

use crate::{
    auth::{
        instance,
        middleware::BODY_LIMIT_BYTES,
        service::AuthState,
        session::{self, NewSession, SESSIONS, Session},
    },
    clock::{self, SECOND},
    storage::{
        Read as _, ReadText as _, StorageError, Table, Write as _,
        file::{Storage, Writing},
    },
};

/// The host the requests claim to be sent to; a matching `Origin` passes the check.
pub(crate) const HOST: &str = "app.test";

/// Upper bound for one request including its streamed body.
pub(crate) const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);

/// The largest body the router accepts: the server's own limit.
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

/// The server's own router ([`crate::router::build`]) on the given pool.
pub(crate) fn app(pool: &PgPool) -> Router {
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root("target/site")
        .build();
    crate::router::build(state_of(pool), options)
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

/// The server's own router with `root` as the site root, so that the user guide
/// (DOC001) is served from `<root>/doc` of a test's own fixture, never from a real
/// Jekyll build in `target/site`.
pub(crate) fn app_at(pool: &PgPool, root: &std::path::Path) -> Router {
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root(root.to_str().unwrap())
        .build();
    crate::router::build(state_of(pool), options)
}

/// A text that is in every file of the fixture guide, to tell that an answer has
/// documentation in it.
pub(crate) const GUIDE_MARK: &str = "FIXTURE-GUIDE";
/// The text of the files next to the guide's folder, which must never be served
/// under `/doc`.
pub(crate) const SECRET_MARK: &str = "FIXTURE-SECRET";

/// A site root in a temporary folder of its own, removed on drop. With a guide it has
/// a small `doc/` tree as Jekyll builds it (first page, a sub folder with its
/// `index.html`, pages, the search data, a script and a stylesheet) and, next to that
/// folder, files with [`SECRET_MARK`].
pub(crate) struct SiteRoot {
    /// The site root.
    pub(crate) path: std::path::PathBuf,
}

impl SiteRoot {
    /// A site root with the fixture guide (`with_guide`) or without a `doc/` folder.
    pub(crate) fn new(with_guide: bool) -> Self {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let path = std::env::temp_dir().join(format!(
            "bocka-guide-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        for name in ["secret.txt", "Cargo.toml", ".env"] {
            std::fs::write(path.join(name), format!("{SECRET_MARK} {name}")).unwrap();
        }
        if with_guide {
            let page = |name: &str| {
                format!(
                    "<!DOCTYPE html><html><head><title>{name}</title></head><body>\
                     <a href=\"/\">Back to Bocka</a><h1>{name}</h1><p>{GUIDE_MARK} {name}</p>\
                     <p>Documentation for Bocka version {}</p></body></html>",
                    env!("CARGO_PKG_VERSION")
                )
            };
            for (file, text) in [
                ("doc/index.html", page("first page")),
                ("doc/tasks.html", page("tasks page")),
                ("doc/installation/index.html", page("installation page")),
                ("doc/installation/docker.html", page("docker page")),
                (
                    "doc/assets/js/search-data.json",
                    format!("{{\"0\": {{\"title\": \"{GUIDE_MARK} search\"}}}}"),
                ),
                (
                    "doc/assets/js/just-the-docs.js",
                    format!("// {GUIDE_MARK} script"),
                ),
                (
                    "doc/assets/css/just-the-docs-default.css",
                    format!("/* {GUIDE_MARK} style */"),
                ),
            ] {
                let file = path.join(file);
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
        }
        SiteRoot { path }
    }
}

impl Drop for SiteRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

// ---- the storage of a test (APP010) ----------------------------------------------

/// The storage that belongs to the test database of `pool`: empty at first, and the same one
/// for every call in a test. `#[sqlx::test]` gives each test a database with a name of its
/// own, which is the key here.
///
/// Temporary: it lets a test carry only its `pool` while the app needs both. When Postgres
/// is gone, tests make a [`Storage::in_memory`] themselves.
pub(crate) fn storage_of(pool: &PgPool) -> Storage {
    /// The storages by database name, each with its pool to see when the test is over.
    static STORAGES: LazyLock<Mutex<HashMap<String, (PgPool, Storage)>>> =
        LazyLock::new(Mutex::default);
    let options = pool.connect_options();
    let name = options.get_database().expect("a test database has a name");
    let mut storages = STORAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, storage)) = storages.get(name) {
        return storage.clone();
    }
    // `#[sqlx::test]` closes the pool after the test; its storage is of no use then.
    storages.retain(|_, (pool, _)| !pool.is_closed());
    let storage = Storage::in_memory();
    storages.insert(name.to_owned(), (pool.clone(), storage.clone()));
    storage
}

/// The state of the auth services for a test (proxy headers not trusted).
pub(crate) fn state_of(pool: &PgPool) -> AuthState {
    AuthState::new(pool.clone(), storage_of(pool), false).unwrap()
}

/// Changes the stored records directly, in one transaction.
pub(crate) async fn change_stored<T: Send + 'static>(
    pool: &PgPool,
    work: impl FnOnce(&mut Writing) -> Result<T, StorageError> + Send + 'static,
) -> T {
    storage_of(pool).write(work).await.unwrap()
}

/// Every key and JSON text of a table, in the order of the keys: to compare, or to search
/// for something that must not be stored.
pub(crate) async fn stored_texts<R>(pool: &PgPool, table: &Table<R>) -> Vec<(String, String)> {
    let name = table.name();
    storage_of(pool)
        .read(move |tx| tx.all_texts(name))
        .await
        .unwrap()
}

/// Makes the instance count as set up, with a text that is no hash: no password logs in.
pub(crate) async fn mark_set_up(pool: &PgPool) {
    change_stored(pool, |tx| {
        instance::set_hash(tx, "not-a-real-hash", clock::now())
    })
    .await;
}

/// Creates a session directly, without a login.
pub(crate) async fn new_session(pool: &PgPool) -> NewSession {
    storage_of(pool)
        .write(|tx| session::create(tx, clock::now()))
        .await
        .unwrap()
}

/// Makes the instance count as set up and returns the token of a new session. Calling it
/// twice gives two sessions.
pub(crate) async fn set_up_and_log_in(pool: &PgPool) -> String {
    mark_set_up(pool).await;
    new_session(pool).await.token
}

/// Deletes the session of `token`, as a logout does.
pub(crate) async fn end_session(pool: &PgPool, token: &str) {
    let token = token.to_owned();
    let existed = change_stored(pool, move |tx| session::delete(tx, &token)).await;
    assert!(existed, "there was no session to end");
}

/// Changes every stored session with `change`.
pub(crate) async fn change_sessions(pool: &PgPool, change: impl Fn(&mut Session) + Send + 'static) {
    change_stored(pool, move |tx| {
        for (key, mut session) in tx.all(&SESSIONS)? {
            change(&mut session);
            tx.put(&SESSIONS, &key, &session)?;
        }
        Ok(())
    })
    .await;
}

/// Makes the session of `token` expire a second ago; it stays stored.
pub(crate) async fn expire_session(pool: &PgPool, token: &str) {
    let key = session::key(token);
    change_stored(pool, move |tx| {
        let mut session = tx.get(&SESSIONS, &key)?.expect("a session to expire");
        session.expires_at = clock::now() - SECOND;
        tx.put(&SESSIONS, &key, &session)
    })
    .await;
}
