//! Security headers (`design/conventions.md`, "Security headers"):
//! every kind of response carries the fixed headers and a Content-Security-Policy,
//! pages carry a per-request nonce that every `<script` uses, and no inline style
//! is rendered.

use crate::storage::file::Storage;
use axum::{Router, http::StatusCode, middleware::from_fn, routing::get};
use leptos::{config::LeptosOptions, server_fn::ServerFn};

use super::harness::*;
use crate::{
    auth::api::{Login, Logout},
    security_headers::{content_security_policy, layer},
    tasks::api::{CreateTask, ListTasks},
};

/// The single value of a header (panics if absent or repeated).
fn one<'a>(reply: &'a Reply, name: &str) -> &'a str {
    let all: Vec<_> = reply.headers.get_all(name).iter().collect();
    assert_eq!(all.len(), 1, "{name} must appear exactly once: {all:?}");
    all[0].to_str().unwrap()
}

/// Asserts the fixed headers and a single, well-formed CSP; returns the CSP.
fn check_headers(label: &str, reply: &Reply) -> String {
    check_fixed(label, reply);
    let csp = one(reply, "content-security-policy").to_string();
    assert_policy(label, &csp);
    csp
}

/// Asserts the fixed headers (all but the Content-Security-Policy).
pub(super) fn check_fixed(label: &str, reply: &Reply) {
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
pub(super) fn check_page(label: &str, reply: &Reply) -> String {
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
pub(super) fn check_plain(label: &str, reply: &Reply) {
    let csp = check_headers(label, reply);
    assert!(
        !csp.contains("'nonce-"),
        "{label}: nonce on a non-page: {csp}"
    );
}

/// The setup page (fresh instance) is a page with nonce and headers.
#[tokio::test]
async fn setup_page_has_headers_and_nonce() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let reply = send(&router, Call::get("/setup")).await;
    assert_eq!(reply.status, StatusCode::OK);
    check_page("/setup", &reply);
}

/// Login, home, settings: pages with the nonce; the list view with a task row has no inline style.
#[tokio::test]
async fn pages_have_headers_nonce_and_no_inline_style() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let token = set_up_and_log_in(&storage).await;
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

/// The Content-Security-Policy of the user guide (DOC001-A2), written out: the app's
/// nonce-less policy with inline styles allowed (Just the Docs has a `<style>` in every
/// page), and scripts only from the app's own address.
pub(super) const GUIDE_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; \
     img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; \
     frame-ancestors 'none'; object-src 'none'";

/// The user guide (DOC001-A2): its pages, files, folder redirects and the fixed 404,
/// also without a built guide, have the fixed headers and exactly the guide's policy:
/// no `'unsafe-inline'` or `'unsafe-eval'` for scripts, no nonce, `'unsafe-inline'`
/// only for styles. A logged-out request is redirected with the app's own policy.
#[tokio::test]
async fn the_user_guide_has_its_policy_and_the_headers() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let bare = SiteRoot::new(false);
    let token = set_up_and_log_in(&storage).await;
    for (root, path, status) in [
        (&site, "/doc", StatusCode::TEMPORARY_REDIRECT),
        (&site, "/doc/tasks.html", StatusCode::OK),
        (&site, "/doc/installation", StatusCode::TEMPORARY_REDIRECT),
        (&site, "/doc/installation/", StatusCode::OK),
        (&site, "/doc/assets/js/search-data.json", StatusCode::OK),
        (&site, "/doc/assets/js/just-the-docs.js", StatusCode::OK),
        (&site, "/doc/nope", StatusCode::NOT_FOUND),
        (&site, "/doc/%ff", StatusCode::NOT_FOUND),
        (&bare, "/doc/tasks.html", StatusCode::NOT_FOUND),
    ] {
        let router = app_at(&storage, &root.path);
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, status, "{path}");
        check_fixed(path, &reply);
        let csp = one(&reply, "content-security-policy");
        assert_eq!(csp, GUIDE_POLICY, "{path}");
        let scripts = directive(csp, "script-src");
        assert_eq!(scripts, ["'self'"], "{path}");
        assert_eq!(
            directive(csp, "style-src"),
            ["'self'", "'unsafe-inline'"],
            "{path}"
        );
        assert_eq!(csp.matches("'unsafe-inline'").count(), 1, "{path}");
        assert!(
            !csp.contains("'nonce-") && !csp.contains("unsafe-eval"),
            "{path}"
        );
        assert_eq!(one(&reply, "cache-control"), "private, no-store", "{path}");
    }
    let router = app_at(&storage, &site.path);
    let out = send(&router, Call::get("/doc/")).await;
    assert!(redirects_to(&out, "/login"), "{}", out.status);
    check_plain("/doc/ logged out", &out);
}

/// DOC001-A2, bug: the first page `/doc/` is not matched by the guide's route
/// `/doc/{*path}` and is served by the app's static files, with the app's policy, so
/// the inline `<style>` of Just the Docs is blocked there and the answers differ from
/// the other pages of the guide.
#[tokio::test]
async fn the_first_page_of_the_guide_has_the_guide_policy() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let bare = SiteRoot::new(false);
    let token = set_up_and_log_in(&storage).await;
    for root in [&site, &bare] {
        let router = app_at(&storage, &root.path);
        let reply = send(&router, Call::get("/doc/").session(&token)).await;
        check_fixed("/doc/", &reply);
        assert_eq!(one(&reply, "content-security-policy"), GUIDE_POLICY);
    }
}

/// DOC001-A2: the guide's policy is only on the guide. With a guide in the site root
/// the app's pages keep their own policy with the page's nonce and no
/// `'unsafe-inline'`, and other answers the nonce-less one.
#[tokio::test]
async fn the_policy_of_the_pages_is_unchanged_next_to_the_guide() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let router = app_at(&storage, &site.path);
    let token = set_up_and_log_in(&storage).await;
    for path in ["/", "/?view=all", "/settings", "/templates"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let nonce = check_page(path, &reply);
        assert_eq!(
            one(&reply, "content-security-policy"),
            content_security_policy(Some(&nonce)),
            "{path}"
        );
    }
    let login = send(&router, Call::get("/healthz")).await;
    check_plain("/healthz", &login);
    assert_eq!(
        one(&login, "content-security-policy"),
        content_security_policy(None)
    );
    // Only exactly `/doc` and below are the guide.
    for path in ["/docs", "/doc.html", "/documentation"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_ne!(
            reply.headers.get("content-security-policy").unwrap(),
            GUIDE_POLICY,
            "{path}"
        );
    }
}

/// Two page requests get different nonces, and each page uses its own.
#[tokio::test]
async fn nonce_differs_per_request() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let token = set_up_and_log_in(&storage).await;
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
#[tokio::test]
async fn redirects_have_headers() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let fresh = send(&router, Call::get("/")).await;
    assert!(fresh.status.is_redirection());
    check_plain("/ on fresh instance", &fresh);
    set_up_and_log_in(&storage).await;
    let out = send(&router, Call::get("/")).await;
    assert!(redirects_to(&out, "/login"), "{:?}", out.location());
    check_plain("/ logged out", &out);
}

/// Server function answers, success and error, carry the headers without a nonce.
#[tokio::test]
async fn server_functions_have_headers() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let token = set_up_and_log_in(&storage).await;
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
#[tokio::test]
async fn backup_and_restore_have_headers() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let token = set_up_and_log_in(&storage).await;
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
#[tokio::test]
async fn health_404_and_static_files_have_headers() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let health = send(&router, Call::get("/healthz")).await;
    assert_eq!(health.status, StatusCode::OK);
    check_plain("/healthz", &health);
    let token = set_up_and_log_in(&storage).await;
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
#[tokio::test]
async fn site_package_answers_304_to_a_current_copy() {
    let storage = Storage::in_memory();
    // A directory of its own: `target/site` may be missing or being rebuilt.
    let root = std::env::temp_dir().join(format!("bocka-site-{}", std::process::id()));
    std::fs::create_dir_all(root.join("pkg")).unwrap();
    std::fs::write(root.join("pkg/bocka.js"), "script").unwrap();
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root(root.to_str().unwrap())
        .build();
    let state = state_of(&storage);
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
