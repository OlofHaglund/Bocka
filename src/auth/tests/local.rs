//! The router of a server without data (`LOCAL_ONLY`, APP010, `design/local-first.md`
//! "Local only, as built"): one empty page for every address of the app, the app's files,
//! the guide and `/healthz`, and nothing else (APP010-A3, A7).

use axum::{Router, http::StatusCode};
use leptos::config::LeptosOptions;

use super::{
    harness::*,
    headers::{GUIDE_POLICY, check_fixed, check_page, check_plain},
};
use crate::storage::file::Storage;

/// The addresses of the app's pages.
const PAGES: [&str; 6] = [
    "/",
    "/?view=all",
    "/?view=tag:0b8e2f0a-5d0c-4a53-9d0f-6a1f7e1c2b3d&error=task_limit",
    "/settings",
    "/settings?notice=restored&tasks=1&tags=2&views=3&events=4",
    "/templates",
];

/// The router of a server without data.
fn local() -> Router {
    let options = LeptosOptions::builder()
        .output_name("bocka")
        .site_root("target/site")
        .build();
    crate::router::build_local(options)
}

/// A request with any method. Like a form of the page itself, with the right `Origin`.
fn call(method: &'static str, path: &str) -> Call<'static> {
    let mut call = Call::post(path, "");
    call.method = method;
    call
}

/// The page without what differs in every answer: the nonce.
fn without_nonce(body: &str, nonce: &str) -> String {
    body.replace(nonce, "NONCE")
}

/// The `<html ...>` tag.
fn html_tag(body: &str) -> &str {
    let (_, rest) = body.split_once("<html").expect("a page");
    rest.split('>').next().unwrap()
}

/// Every page is the same document, marked with `data-local`, with nothing in it but a note
/// for browsers without JavaScript, and with the headers and policy of every other page. What
/// is in the address is not in it.
#[tokio::test]
async fn every_page_is_the_same_empty_document() {
    let router = local();
    let mut first = None;
    for path in PAGES {
        let reply = send(&router, Call::get(path)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        let nonce = check_page(path, &reply);
        assert!(html_tag(&reply.body).contains(" data-local"), "{path}");
        let (_, body) = reply.body.split_once("<body>").unwrap();
        let (body, _) = body.split_once("</body>").unwrap();
        assert_eq!(
            body, "<noscript>Bocka needs JavaScript.</noscript>",
            "{path}"
        );
        let page = without_nonce(&reply.body, &nonce);
        assert_eq!(first.get_or_insert(page.clone()), &page, "{path}");
        assert!(reply.headers.get("set-cookie").is_none(), "{path}");
    }
    // A cookie of a server on the same address changes nothing either.
    let with_session = Call::get("/").session("A".repeat(43).as_str());
    let reply = send(&router, with_session).await;
    let nonce = check_page("with a session", &reply);
    assert_eq!(Some(without_nonce(&reply.body, &nonce)), first);
}

/// The document asks for the stylesheet itself, as the pages of an ordinary server do.
/// Otherwise the page is first shown without any style, until the code runs and adds it.
#[tokio::test]
async fn the_document_has_the_stylesheet() {
    let storage = Storage::in_memory();
    for (router, path) in [(app(&storage), "/setup"), (local(), "/")] {
        let reply = send(&router, Call::get(path)).await;
        let (head, _) = reply.body.split_once("</head>").unwrap();
        let mut links = head
            .split("<link")
            .filter(|link| link.contains("/pkg/bocka.css"));
        let link = links.next().expect(path);
        assert!(link.contains("rel=\"stylesheet\""), "{path}: {link}");
    }
}

/// Only the theme of the cookie is in the page, and only the known words.
#[tokio::test]
async fn the_page_has_the_theme_of_the_cookie() {
    let router = local();
    for (cookie, theme) in [
        ("theme=dark", "dark"),
        ("theme=light", "light"),
        ("theme=\"><script>alert(1)</script>", "system"),
    ] {
        let reply = send(&router, Call::get("/").cookie(cookie)).await;
        let expected = format!("data-theme=\"{theme}\"");
        assert!(html_tag(&reply.body).contains(&expected), "{cookie}");
        assert!(!reply.body.contains("alert(1)"), "{cookie}");
    }
}

/// The pages of an ordinary server are not marked: there the browser would answer the calls
/// itself and show an empty list.
#[tokio::test]
async fn an_ordinary_server_does_not_mark_its_pages() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let setup = send(&router, Call::get("/setup")).await;
    let token = set_up_and_log_in(&storage).await;
    let mut pages = vec![("/setup", setup)];
    pages.push(("/login", send(&router, Call::get("/login")).await));
    for path in ["/", "/settings", "/templates"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        pages.push((path, reply));
    }
    pages.push((
        "/nowhere",
        send(&router, Call::get("/nowhere").session(&token)).await,
    ));
    for (path, reply) in pages {
        assert!(reply.body.contains("<html"), "{path}: {}", reply.status);
        assert!(!reply.body.contains("data-local"), "{path}");
    }
}

/// The pages about the password lead home, and there is nothing to send them.
#[tokio::test]
async fn the_password_pages_lead_home() {
    let router = local();
    for path in ["/login", "/setup", "/password", "/login?error=credentials"] {
        let reply = send(&router, Call::get(path)).await;
        assert_eq!(reply.status, StatusCode::SEE_OTHER, "{path}");
        assert_eq!(reply.location(), "/", "{path}");
        check_plain(path, &reply);
        for method in ["POST", "PUT", "DELETE"] {
            let reply = send(&router, call(method, path)).await;
            assert_eq!(
                reply.status,
                StatusCode::METHOD_NOT_ALLOWED,
                "{method} {path}"
            );
        }
    }
}

/// Asserts that `path` is nothing for any method: no success, no redirect, no cookie, and at
/// most the empty document as text.
async fn check_nothing_there(router: &Router, path: &str) {
    for method in ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"] {
        let mut call = call(method, path);
        call.body = "view=all&title=x".into();
        let reply = send(router, call.json()).await;
        let label = format!("{method} {path}: {}", reply.status);
        check_fixed(&label, &reply);
        assert!(reply.headers.get("set-cookie").is_none(), "{label}");
        let is_shell = reply
            .body
            .contains("<noscript>Bocka needs JavaScript.</noscript>");
        assert!(reply.body.is_empty() || is_shell, "{label}: {}", reply.body);
        let none = [StatusCode::NOT_FOUND, StatusCode::METHOD_NOT_ALLOWED];
        assert!(none.contains(&reply.status), "{label}");
    }
}

/// There is no backup and no restore, and nothing under `/api` but the names below.
#[tokio::test]
async fn there_are_no_backup_routes() {
    let router = local();
    for path in [
        "/settings/backup.json",
        "/settings/restore",
        "/api",
        "/api/",
        "/api/login",
        "/api/list_tasks",
    ] {
        check_nothing_there(&router, path).await;
    }
}

/// The addresses of all server functions.
fn functions() -> Vec<&'static str> {
    let paths: Vec<&str> = leptos::server_fn::axum::server_fn_paths()
        .map(|(path, _)| path)
        .collect();
    assert!(paths.len() > 40, "{}", paths.len());
    paths
}

/// There are no server functions.
#[tokio::test]
async fn there_are_no_server_functions() {
    let router = local();
    for path in functions() {
        check_nothing_there(&router, path).await;
    }
}

/// While they are there (the test above), a call of one never succeeds, sets no cookie and
/// leads nowhere but to the pages that lead home.
#[tokio::test]
async fn a_called_server_function_does_nothing() {
    use crate::{
        auth::api::{Login, Logout, Setup},
        tasks::{
            api::{CreateTask, ListTasks},
            delete_api::DeleteTask,
        },
    };
    use leptos::server_fn::ServerFn;
    let router = local();
    let secret = "password=long%20enough%20Xq9&repeat=long%20enough%20Xq9";
    for (path, body) in [
        (Setup::PATH, secret),
        (Login::PATH, secret),
        (Logout::PATH, ""),
        (CreateTask::PATH, "title=Xq9&due_date=&start_date=&view=all"),
        (ListTasks::PATH, "view=all"),
        (DeleteTask::PATH, "task=Xq9"),
    ] {
        for json in [false, true] {
            let call = Call::post(path, body);
            let call = if json { call.json() } else { call };
            let reply = send(&router, call).await;
            let label = format!("{path} {json}: {} {}", reply.status, reply.body);
            // The answer to a form is always a redirect; here to an error.
            let is_error = !reply.status.is_success() || reply.location().contains("error=");
            assert!(is_error && !reply.location().contains("Xq9"), "{label}");
            assert!(!reply.body.contains("Xq9"), "{label}");
            assert!(reply.headers.get("set-cookie").is_none(), "{label}");
            check_fixed(&label, &reply);
        }
    }
}

/// An unknown address is 404 with the same empty document, and the address is not in it.
#[tokio::test]
async fn an_unknown_address_is_the_empty_document() {
    let router = local();
    let reply = send(&router, Call::get("/nowhere-Xq9")).await;
    assert_eq!(reply.status, StatusCode::NOT_FOUND);
    assert!(html_tag(&reply.body).contains(" data-local"));
    assert!(!reply.body.contains("Xq9"));
    for path in [
        "/../Cargo.toml",
        "/pkg/../../Cargo.toml",
        "/%2e%2e/Cargo.toml",
    ] {
        let reply = send(&router, Call::get(path)).await;
        assert_ne!(reply.status, StatusCode::OK, "{path}");
        assert!(!reply.body.contains("[dependencies]"), "{path}");
    }
}

/// `/healthz` answers, and the guide is open without a login, with its own policy.
#[tokio::test]
async fn health_and_the_guide_are_open() {
    let router = local();
    let reply = send(&router, Call::get("/healthz")).await;
    assert_eq!((reply.status, reply.body.as_str()), (StatusCode::OK, "ok"));
    check_plain("/healthz", &reply);
    // Also when the guide isn't built: then it is the guide's own 404.
    for path in ["/doc/", "/doc/tasks.html", "/doc/no-such-page.html"] {
        let reply = send(&router, Call::get(path)).await;
        assert!(!reply.status.is_redirection(), "{path}: {}", reply.status);
        assert_eq!(
            reply.headers["content-security-policy"], GUIDE_POLICY,
            "{path}"
        );
        check_fixed(path, &reply);
        assert!(!reply.body.contains("data-local"), "{path}");
    }
}

/// The app's files are served, and the browser asks for a new version on every use.
#[tokio::test]
async fn the_files_of_the_app_are_served() {
    let router = local();
    for path in [
        "/sw-local.js",
        "/offline.html",
        "/offline.css",
        "/manifest.webmanifest",
        "/icons/icon.svg",
        "/pkg/bocka.css",
        "/pkg/bocka.js",
    ] {
        let reply = send(&router, Call::get(path)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path} (target/site built?)");
        assert_eq!(reply.headers["cache-control"], "no-cache", "{path}");
        check_plain(path, &reply);
    }
}
