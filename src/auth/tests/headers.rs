//! Security headers (`design/conventions.md`, "Security headers"):
//! every kind of response carries the fixed headers and a Content-Security-Policy,
//! pages carry a per-request nonce that every `<script` uses, and no inline style
//! is rendered.

use axum::{Router, http::StatusCode, middleware::from_fn, routing::get};
use leptos::{config::LeptosOptions, server_fn::ServerFn};
use sqlx::PgPool;

use super::harness::*;
use crate::{
    auth::{
        api::{Login, Logout},
        service::AuthState,
        session,
    },
    security_headers::{content_security_policy, layer},
    tasks::api::{CreateTask, ListTasks},
};

/// Marks the instance as set up (dummy hash) and starts a session.
async fn owner_session(pool: &PgPool) -> String {
    sqlx::query("UPDATE instance SET password_hash = 'not-a-real-hash' WHERE id = 1")
        .execute(pool)
        .await
        .unwrap();
    session::create(pool).await.unwrap().token
}

/// The single value of a header (panics if absent or repeated).
fn one<'a>(reply: &'a Reply, name: &str) -> &'a str {
    let all: Vec<_> = reply.headers.get_all(name).iter().collect();
    assert_eq!(all.len(), 1, "{name} must appear exactly once: {all:?}");
    all[0].to_str().unwrap()
}

/// Asserts the fixed headers and a single, well-formed CSP; returns the CSP.
fn check_headers(label: &str, reply: &Reply) -> String {
    let want = [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "same-origin"),
        ("x-frame-options", "DENY"),
        ("cross-origin-opener-policy", "same-origin"),
    ];
    for (name, value) in want {
        assert_eq!(one(reply, name), value, "{label}: {name}");
    }
    let permissions = one(reply, "permissions-policy");
    for feature in ["camera", "microphone", "geolocation", "payment", "usb"] {
        assert!(
            permissions.contains(&format!("{feature}=()")),
            "{label}: {feature} not disabled in {permissions}"
        );
    }
    for feature in ["notifications", "push"] {
        assert!(
            !permissions.contains(feature),
            "{label}: {feature} must stay allowed: {permissions}"
        );
    }
    assert!(
        reply.headers.get("strict-transport-security").is_none(),
        "{label}: the app must not send HSTS"
    );
    let csp = one(reply, "content-security-policy").to_string();
    assert_policy(label, &csp);
    csp
}

/// The directive `name` of `csp`: its sources.
fn directive<'a>(csp: &'a str, name: &str) -> Vec<&'a str> {
    csp.split(';')
        .map(str::trim)
        .find_map(|d| d.strip_prefix(name).and_then(|r| r.strip_prefix(' ')))
        .unwrap_or_else(|| panic!("no {name} in {csp}"))
        .split_whitespace()
        .collect()
}

/// The fixed parts of the policy.
fn assert_policy(label: &str, csp: &str) {
    assert_eq!(directive(csp, "default-src"), ["'self'"], "{label}");
    assert_eq!(directive(csp, "frame-ancestors"), ["'none'"], "{label}");
    assert_eq!(directive(csp, "object-src"), ["'none'"], "{label}");
    assert_eq!(directive(csp, "base-uri"), ["'none'"], "{label}");
    assert_eq!(directive(csp, "form-action"), ["'self'"], "{label}");
    let scripts = directive(csp, "script-src");
    assert!(scripts.contains(&"'self'"), "{label}: {csp}");
    assert!(!scripts.contains(&"'unsafe-inline'"), "{label}: {csp}");
    assert!(!scripts.contains(&"'unsafe-eval'"), "{label}: {csp}");
    assert!(
        !csp.contains("'unsafe-inline'") && !csp.contains("'unsafe-eval'"),
        "{label}: {csp}"
    );
    assert!(
        !csp.split_whitespace().any(|s| s == "*"
            || s.starts_with("*.")
            || s.ends_with(':') && s.len() < 7 && s != ";"),
        "{label}: wildcard or scheme-only source in {csp}"
    );
}

/// The nonce of a policy, if it has one.
fn nonce_of(csp: &str) -> Option<String> {
    csp.split("'nonce-")
        .nth(1)
        .and_then(|r| r.split('\'').next())
        .map(str::to_owned)
}

/// Asserts a page's nonce rules; returns the nonce.
fn check_page(label: &str, reply: &Reply) -> String {
    let csp = check_headers(label, reply);
    let nonce = nonce_of(&csp).unwrap_or_else(|| panic!("{label}: no nonce in {csp}"));
    assert_eq!(csp.matches("'nonce-").count(), 1, "{label}");
    assert!(nonce.len() >= 22, "{label}: nonce too short: {nonce}");
    assert!(
        nonce
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+/=-_".contains(&b)),
        "{label}: nonce is not base64: {nonce}"
    );
    let mut count = 0;
    let mut rest = reply.body.as_str();
    while let Some(at) = rest.find("<script") {
        rest = &rest[at..];
        let tag = &rest[..rest.find('>').expect("unterminated script tag")];
        assert!(
            tag.contains(&format!("nonce=\"{nonce}\"")),
            "{label}: script without the page nonce: {tag}"
        );
        count += 1;
        rest = &rest["<script".len()..];
    }
    assert!(count > 0, "{label}: expected at least one script");
    assert!(!reply.body.contains("style=\""), "{label}: style attribute");
    assert!(
        !reply.body.contains("style=&quot;"),
        "{label}: style attribute"
    );
    assert!(!reply.body.contains("<style"), "{label}: <style element");
    nonce
}

/// A non-page response: policy without a nonce.
fn check_plain(label: &str, reply: &Reply) {
    let csp = check_headers(label, reply);
    assert!(
        !csp.contains("'nonce-"),
        "{label}: nonce on a non-page: {csp}"
    );
}

/// The setup page (fresh instance) is a page with nonce and headers.
#[sqlx::test]
async fn setup_page_has_headers_and_nonce(pool: PgPool) {
    let router = app(&pool);
    let reply = send(&router, Call::get("/setup")).await;
    assert_eq!(reply.status, StatusCode::OK);
    check_page("/setup", &reply);
}

/// Login, home, settings: pages with the nonce; the list view with a task row has no inline style.
#[sqlx::test]
async fn pages_have_headers_nonce_and_no_inline_style(pool: PgPool) {
    let router = app(&pool);
    let token = owner_session(&pool).await;
    let login = send(&router, Call::get("/login")).await;
    assert_eq!(login.status, StatusCode::OK);
    check_page("/login", &login);

    let created = send(
        &router,
        Call::post(
            CreateTask::PATH,
            "title=buy%20milk%20%23home&due_date=&start_date=&view=all",
        )
        .session(&token),
    )
    .await;
    assert!(created.status.is_redirection(), "{}", created.status);
    check_plain("create_task redirect", &created);

    for path in ["/?view=all", "/settings"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        check_page(path, &reply);
        if path != "/settings" {
            assert!(reply.body.contains("buy milk"), "{path}: task row missing");
        }
    }
}

/// The user guide (DOC001-A2): its pages, the "not found" page and the redirect have
/// the headers with a policy without a nonce, so no inline script can run, and the
/// pages have no script and no inline style.
#[sqlx::test]
async fn the_user_guide_has_headers_and_no_script(pool: PgPool) {
    let router = app(&pool);
    let token = owner_session(&pool).await;
    for (path, status) in [
        ("/doc", StatusCode::OK),
        ("/doc/tasks", StatusCode::OK),
        ("/doc/installation/docker", StatusCode::OK),
        ("/doc/nope", StatusCode::NOT_FOUND),
        ("/doc/../settings", StatusCode::NOT_FOUND),
    ] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, status, "{path}");
        check_plain(path, &reply);
        for part in ["<script", "<style", "style=\""] {
            assert!(!reply.body.contains(part), "{path}: {part}");
        }
    }
    let out = send(&router, Call::get("/doc")).await;
    assert!(out.status.is_redirection(), "{}", out.status);
    check_plain("/doc logged out", &out);
}

/// Two page requests get different nonces, and each page uses its own.
#[sqlx::test]
async fn nonce_differs_per_request(pool: PgPool) {
    let router = app(&pool);
    let token = owner_session(&pool).await;
    let mut seen = std::collections::HashSet::new();
    for _ in 0..5 {
        let reply = send(&router, Call::get("/settings").session(&token)).await;
        let nonce = check_page("/settings", &reply);
        assert!(seen.insert(nonce), "a nonce was reused");
    }
    let login = send(&router, Call::get("/login")).await;
    assert!(seen.insert(check_page("/login", &login)));
}

/// A logged-out `/` redirect carries the headers and no nonce.
#[sqlx::test]
async fn redirects_have_headers(pool: PgPool) {
    let router = app(&pool);
    let fresh = send(&router, Call::get("/")).await;
    assert!(fresh.status.is_redirection());
    check_plain("/ on fresh instance", &fresh);
    owner_session(&pool).await;
    let out = send(&router, Call::get("/")).await;
    assert!(redirects_to(&out, "/login"), "{:?}", out.location());
    check_plain("/ logged out", &out);
}

/// Server function answers, success and error, carry the headers without a nonce.
#[sqlx::test]
async fn server_functions_have_headers(pool: PgPool) {
    let router = app(&pool);
    let token = owner_session(&pool).await;
    let list = send(
        &router,
        Call::post(ListTasks::PATH, "view=all")
            .json()
            .session(&token),
    )
    .await;
    check_plain("list_tasks ok", &list);
    // No session: error answer.
    let denied = send(&router, Call::post(ListTasks::PATH, "view=all").json()).await;
    assert_ne!(denied.status, StatusCode::OK);
    check_plain("list_tasks without session", &denied);
    // Foreign Origin: refusal.
    let foreign = send(
        &router,
        Call::post(CreateTask::PATH, "title=x&due_date=&start_date=&view=all")
            .json()
            .session(&token)
            .origin(Some("http://evil.test")),
    )
    .await;
    // A form post is refused with a redirect to the error code.
    let form = send(
        &router,
        Call::post(CreateTask::PATH, "title=x&due_date=&start_date=&view=all")
            .session(&token)
            .origin(Some("http://evil.test")),
    )
    .await;
    assert!(
        form.location().contains("error=origin"),
        "{:?}",
        form.location()
    );
    check_plain("create_task form foreign origin", &form);
    check_plain("create_task foreign origin", &foreign);
    // Wrong password: error; then logout.
    let bad = send(
        &router,
        Call::post(
            Login::PATH,
            "username=owner&password=wrong%20horse%20battery",
        )
        .json(),
    )
    .await;
    check_plain("login failure", &bad);
    let out = send(&router, Call::post(Logout::PATH, "").json().session(&token)).await;
    check_plain("logout", &out);
}

/// The backup download and the restore refusals carry the headers.
#[sqlx::test]
async fn backup_and_restore_have_headers(pool: PgPool) {
    let router = app(&pool);
    let token = owner_session(&pool).await;
    let ok = send(&router, Call::get("/settings/backup.json").session(&token)).await;
    assert_eq!(ok.status, StatusCode::OK);
    check_plain("backup.json", &ok);
    let anon = send(&router, Call::get("/settings/backup.json")).await;
    assert!(!anon.status.is_success());
    check_plain("backup.json without session", &anon);
    // Restore refused: no Origin, then foreign Origin, then no session.
    for (label, call) in [
        (
            "restore without origin",
            Call::post("/settings/restore", "")
                .session(&token)
                .origin(None),
        ),
        (
            "restore foreign origin",
            Call::post("/settings/restore", "")
                .session(&token)
                .origin(Some("http://evil.test")),
        ),
        (
            "restore without session",
            Call::post("/settings/restore", ""),
        ),
    ] {
        let reply = send(&router, call).await;
        assert!(!reply.status.is_success(), "{label}: {}", reply.status);
        check_plain(label, &reply);
    }
}

/// `/healthz`, a 404 (logged in and out), and the static `/sw.js`.
#[sqlx::test]
async fn health_404_and_static_files_have_headers(pool: PgPool) {
    let router = app(&pool);
    let health = send(&router, Call::get("/healthz")).await;
    assert_eq!(health.status, StatusCode::OK);
    check_plain("/healthz", &health);
    let token = owner_session(&pool).await;
    for (label, call) in [
        ("404 logged out", Call::get("/no/such/page")),
        ("404 logged in", Call::get("/no/such/page").session(&token)),
        ("/pkg missing", Call::get("/pkg/nothing.js")),
    ] {
        let reply = send(&router, call).await;
        assert!(
            reply.status == StatusCode::NOT_FOUND || reply.status.is_redirection(),
            "{label}: {}",
            reply.status
        );
        // A 404 may be a rendered page (with nonce) or plain.
        let csp = check_headers(label, &reply);
        if let Some(nonce) = nonce_of(&csp) {
            assert!(nonce.len() >= 22);
        }
    }
    // `/sw.js` is served from the site root, which the harness points at
    // `target/site` (may be missing in a test run: then it is a 404 and still has headers).
    let sw = send(&router, Call::get("/sw.js")).await;
    check_headers("/sw.js", &sw);
}

/// The policy function: fixed directives, nonce only when given.
#[test]
fn policy_function_directives() {
    let plain = content_security_policy(None);
    assert!(!plain.contains("'nonce-"));
    assert_policy("plain", &plain);
    let with = content_security_policy(Some("abcdefghijklmnopqrstuv"));
    assert_policy("with", &with);
    assert_eq!(nonce_of(&with).as_deref(), Some("abcdefghijklmnopqrstuv"));
    for csp in [&plain, &with] {
        assert!(directive(csp, "script-src").contains(&"'wasm-unsafe-eval'"));
        assert_eq!(directive(csp, "style-src"), ["'self'"]);
        assert!(
            !directive(csp, "script-src")
                .iter()
                .any(|s| s.starts_with("ws:"))
        );
    }
}

/// The live-reload socket source exists in debug builds only. Tests run in debug,
/// so the present case is asserted; the release omission is the `cfg!` branch and
/// is not verified by a test run (needs `cargo test --release`).
#[test]
fn live_reload_socket_only_in_debug_builds() {
    let policy = content_security_policy(None);
    let connect = directive(&policy, "connect-src");
    let has_ws = connect.iter().any(|s| s.starts_with("ws://"));
    assert_eq!(has_ws, cfg!(debug_assertions), "{connect:?}");
    if cfg!(debug_assertions) {
        assert!(connect.contains(&"ws://127.0.0.1:3001"));
        assert!(connect.contains(&"ws://localhost:3001"));
    }
    // Never in script-src or default-src.
    for name in ["script-src", "default-src", "style-src"] {
        assert!(
            !directive(&content_security_policy(None), name)
                .iter()
                .any(|s| s.starts_with("ws"))
        );
    }
}

/// No source file builds an inline style: `style=` attributes, `<style` elements or
/// `style:` bindings (the context menu is browser-only, so its markup cannot be
/// rendered here; this scans the sources of the UI instead).
#[test]
fn ui_sources_have_no_inline_style() {
    fn scan(dir: &std::path::Path, hits: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                scan(&path, hits);
            } else if path.extension().is_some_and(|e| e == "rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                for (n, line) in text.lines().enumerate() {
                    let code = line.trim_start();
                    if code.starts_with("//") {
                        continue;
                    }
                    if code.contains("style=")
                        || code.contains("<style")
                        || code.contains("style:")
                        || code.contains("\"style\"")
                    {
                        hits.push(format!("{}:{}: {code}", path.display(), n + 1));
                    }
                }
            }
        }
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut hits = Vec::new();
    scan(&root.join("pages"), &mut hits);
    scan(
        &root.join("app.rs").parent().unwrap().join("pages"),
        &mut hits,
    );
    let app = std::fs::read_to_string(root.join("app.rs")).unwrap();
    for (n, line) in app.lines().enumerate() {
        let code = line.trim_start();
        if !code.starts_with("//") && (code.contains("style=") || code.contains("<style")) {
            hits.push(format!("app.rs:{}: {code}", n + 1));
        }
    }
    assert!(
        hits.is_empty(),
        "inline style in sources:\n{}",
        hits.join("\n")
    );
}

/// Regression: without `Cache-Control` browsers kept the old WebAssembly after an
/// upgrade. A response without the header gets `no-cache`, an existing one is kept.
#[tokio::test]
async fn cache_control_defaults_to_no_cache() {
    let router = Router::new()
        .route("/plain", get(|| async { "x" }))
        .route(
            "/private",
            get(|| async { ([("cache-control", "private, no-store")], "x") }),
        )
        .layer(from_fn(layer));
    for (path, want) in [("/plain", "no-cache"), ("/private", "private, no-store")] {
        let reply = send(&router, Call::get(path)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert_eq!(one(&reply, "cache-control"), want, "{path}");
    }
}

/// The scripts and WebAssembly are revalidated: 304 while the
/// browser's copy is current, the new file once it is older.
#[sqlx::test]
async fn site_package_answers_304_to_a_current_copy(pool: PgPool) {
    // A directory of its own: `target/site` may be missing or being rebuilt.
    let root = std::env::temp_dir().join(format!("bocka-site-{}", std::process::id()));
    std::fs::create_dir_all(root.join("pkg")).unwrap();
    std::fs::write(root.join("pkg/bocka.js"), "script").unwrap();
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root(root.to_str().unwrap())
        .build();
    let state = AuthState::new(pool, false).unwrap();
    let router = crate::router::build(state, options);
    let since = |date: &str| {
        let mut call = Call::get("/pkg/bocka.js");
        call.extra.push(("if-modified-since", date.to_owned()));
        call
    };
    let first = send(&router, Call::get("/pkg/bocka.js")).await;
    let modified = first.headers.get("last-modified").cloned();
    let modified = modified.as_ref().map_or("", |v| v.to_str().unwrap());
    let current = send(&router, since(modified)).await;
    let outdated = send(&router, since("Sat, 01 Jan 2000 00:00:00 GMT")).await;
    std::fs::remove_dir_all(&root).unwrap();

    assert_ne!(modified, "", "no Last-Modified");
    for (label, reply, status, body) in [
        ("first", &first, StatusCode::OK, "script"),
        ("current", &current, StatusCode::NOT_MODIFIED, ""),
        ("outdated", &outdated, StatusCode::OK, "script"),
    ] {
        assert_eq!(reply.status, status, "{label}");
        assert_eq!(reply.body, body, "{label}");
        assert_eq!(one(reply, "cache-control"), "no-cache", "{label}");
    }
}
