//! Tests of the user guide at `/doc` (DOC001), written from
//! `user-stories/DOC001-Offline-Doc.md` and `design/documentation.md`, through the
//! real router. The guide is a small fixture tree in a temporary site root
//! ([`SiteRoot`]), not a Jekyll build: these tests check the serving, not the build.
//! That every page of `docs/` is in a real build, with the version, is checked by
//! `scripts/smoke-deploy.sh` (the image) and `scripts/browser-test.py` (`guide`).
//! The security headers of the guide are in `auth/tests/headers.rs`, its place in
//! the redirect table in `auth/tests/http.rs`, and the link in the left pane in
//! `tasks/tests/http/templates.rs`.

use std::collections::HashSet;

use crate::storage::file::Storage;
use axum::http::{StatusCode, header};

use crate::auth::tests::harness::{
    Call, GUIDE_MARK, Reply, SECRET_MARK, SiteRoot, app, app_at, redirects_to, send,
    set_up_and_log_in as login,
};

/// The fixed answer for a name that is not a file of the guide. Written out here, not
/// taken from the module, so that a change of the text is noticed.
const FIXED_404: &str = "This page is not in the documentation.";

/// True when the reply has nothing of the guide, of the files next to it, and does
/// not tell the version.
fn tells_nothing(reply: &Reply) -> bool {
    ![GUIDE_MARK, SECRET_MARK, "Bocka version", "<html"]
        .iter()
        .any(|part| reply.body.contains(part))
        && !reply.body.contains(env!("CARGO_PKG_VERSION"))
}

/// A call with another method than the harness's `GET` and `POST`.
fn call_with(method: &'static str, path: &str) -> Call<'static> {
    let mut call = Call::get(path);
    call.method = method;
    call
}

/// Asserts the fixed 404 of the guide.
fn is_fixed_404(label: &str, reply: &Reply) {
    assert_eq!(reply.status, StatusCode::NOT_FOUND, "{label:.80}");
    assert_eq!(reply.body, FIXED_404, "{label:.80}");
    assert!(
        reply.headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/plain"),
        "{label:.80}: {:?}",
        reply.headers[header::CONTENT_TYPE]
    );
    assert_eq!(
        reply.headers[header::CACHE_CONTROL],
        "private, no-store",
        "{label:.80}"
    );
}

// ---- pages ---------------------------------------------------------------------

/// `/doc` leads to `/doc/`, the first page, and a folder to its slash, where its
/// `index.html` is shown. Pages, the search data, the script and the stylesheet answer
/// 200 with their type, `private, no-store` (DOC001-A4).
#[tokio::test]
async fn doc_leads_to_the_first_page_and_files_are_served() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for (from, to) in [
        ("/doc", "/doc/"),
        ("/doc/installation", "/doc/installation/"),
    ] {
        let reply = send(&router, Call::get(from).session(&token)).await;
        assert!(
            redirects_to(&reply, to),
            "{from}: {} {:?}",
            reply.status,
            reply.location()
        );
        assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
        assert!(!reply.body.contains(GUIDE_MARK), "{from}");
    }
    for (path, mark, kind) in [
        ("/doc/", "first page", "text/html"),
        ("/doc/index.html", "first page", "text/html"),
        ("/doc/tasks.html", "tasks page", "text/html"),
        ("/doc/installation/", "installation page", "text/html"),
        ("/doc/installation/docker.html", "docker page", "text/html"),
        (
            "/doc/assets/js/search-data.json",
            "search",
            "application/json",
        ),
        (
            "/doc/assets/js/just-the-docs.js",
            "script",
            "text/javascript",
        ),
        (
            "/doc/assets/css/just-the-docs-default.css",
            "style",
            "text/css",
        ),
    ] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path}");
        assert!(
            reply.body.contains(&format!("{GUIDE_MARK} {mark}")),
            "{path}: {}",
            reply.body
        );
        let got = reply.headers[header::CONTENT_TYPE].to_str().unwrap();
        assert!(got.starts_with(kind), "{path}: {got}");
        assert_eq!(
            reply.headers[header::CACHE_CONTROL],
            "private, no-store",
            "{path}"
        );
        assert_eq!(reply.headers["x-content-type-options"], "nosniff", "{path}");
    }
}

/// Logged in, `HEAD` answers as `GET` without the body.
#[tokio::test]
async fn head_with_a_login_answers_like_get() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    let get = send(&router, Call::get("/doc/tasks.html").session(&token)).await;
    let head = send(
        &router,
        call_with("HEAD", "/doc/tasks.html").session(&token),
    )
    .await;
    assert_eq!(head.status, StatusCode::OK);
    assert_eq!(head.body, "");
    assert_eq!(
        head.headers[header::CONTENT_LENGTH],
        get.body.len().to_string()
    );
}

// ---- without a login (A3) ------------------------------------------------------

/// DOC001-A3: logged out, `/doc`, the pages, the search data and unknown names lead
/// to `/login` for `GET` and `HEAD`, also with a bad cookie, and before setup to
/// `/setup`; the answer has no documentation and no version, and is not stored.
#[tokio::test]
async fn without_a_login_there_is_no_documentation() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let router = app_at(&storage, &site.path);
    let paths = [
        "/doc",
        "/doc/",
        "/doc/index.html",
        "/doc/tasks.html",
        "/doc/installation",
        "/doc/installation/",
        "/doc/assets/js/search-data.json",
        "/doc/nope",
        "/doc/tasks.md",
    ];
    let mut asked = 0;
    for target in ["/setup", "/login"] {
        if target == "/login" {
            login(&storage).await;
        }
        for path in paths {
            for method in ["GET", "HEAD"] {
                for cookie in ["", "session=garbage", "theme=dark"] {
                    let reply = send(&router, call_with(method, path).cookie(cookie)).await;
                    let label = format!("{method} {path} {cookie:?} -> {target}");
                    assert!(redirects_to(&reply, target), "{label}: {}", reply.status);
                    assert!(tells_nothing(&reply), "{label}: {}", reply.body);
                    assert_eq!(reply.headers[header::CACHE_CONTROL], "private, no-store");
                    asked += 1;
                }
            }
        }
    }
    assert_eq!(asked, 2 * 2 * 3 * paths.len());
}

/// DOC001-A3: the answers to `HEAD` without a login are all the same, so they tell
/// neither the length of a page (and so the version) nor which pages there are.
#[tokio::test]
async fn head_requests_without_a_login_tell_nothing() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    login(&storage).await;
    let router = app_at(&storage, &site.path);
    let mut answers = HashSet::new();
    for path in [
        "/doc",
        "/doc/",
        "/doc/tasks.html",
        "/doc/installation/docker.html",
        "/doc/assets/js/search-data.json",
        "/doc/nope",
    ] {
        let reply = send(&router, call_with("HEAD", path)).await;
        assert!(tells_nothing(&reply), "{path}: {}", reply.body);
        // No length, or 0 (the redirect has no body): nothing of a page.
        let length = reply.headers.get(header::CONTENT_LENGTH);
        assert!(length.is_none_or(|v| v == "0"), "{path}: {length:?}");
        answers.insert(format!("{} {}", reply.status, reply.location()));
    }
    assert_eq!(answers.len(), 1, "the pages can be told apart: {answers:?}");
}

/// DOC001-A3: other methods are not redirected by the session layer; without a login
/// they must still get nothing of the guide.
#[tokio::test]
async fn other_methods_without_a_login_get_no_documentation() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    login(&storage).await;
    let router = app_at(&storage, &site.path);
    for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        for path in ["/doc", "/doc/tasks.html", "/doc/assets/js/search-data.json"] {
            let reply = send(&router, call_with(method, path)).await;
            let label = format!("{method} {path}");
            assert!(!reply.status.is_success(), "{label}: {}", reply.status);
            assert!(tells_nothing(&reply), "{label}: {}", reply.body);
        }
    }
}

/// DOC001-A3, bug: `/doc/` (the first page) is not matched by the guide's route
/// `/doc/{*path}` and falls to the app's static files, which answer every method; so
/// a `POST` without a login gets the first page with the version.
#[tokio::test]
async fn other_methods_on_the_first_page_without_a_login_get_nothing() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    login(&storage).await;
    let router = app_at(&storage, &site.path);
    for method in ["POST", "PUT", "DELETE", "PATCH", "OPTIONS"] {
        let reply = send(&router, call_with(method, "/doc/")).await;
        assert!(
            !reply.status.is_success(),
            "{method} /doc/: {}",
            reply.status
        );
        assert!(tells_nothing(&reply), "{method} /doc/: {}", reply.body);
    }
}

// ---- hostile names (A1, A2) ----------------------------------------------------

/// DOC001-A1, A2: unknown names, the Markdown file name, files next to the guide's
/// folder, absolute paths, encoded slashes and dot segments that only the file service
/// sees, markup, NUL and bytes that are not text are the fixed 404, which never
/// repeats the name and never has the text of another file.
#[tokio::test]
async fn hostile_names_are_the_fixed_404() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for path in [
        "/doc/nope",
        "/doc/nope.html",
        "/doc/tasks.md",
        "/doc/tasks",
        "/doc/Tasks.html",
        "/doc/tasks.html/x",
        "/doc/installation/index",
        "/doc/installation/docker",
        "/doc/assets/",
        "/doc/_config.yml",
        "/doc/CNAME",
        // The files next to the guide's folder.
        "/doc/secret.txt",
        "/doc/Cargo.toml",
        "/doc/.env",
        "/doc/doc/secret.txt",
        // Absolute paths and encoded slashes.
        "/doc//etc/passwd",
        "/doc//secret.txt",
        "/doc/%2Fetc%2Fpasswd",
        "/doc/%2F..%2Fsecret.txt",
        "/doc/file:%2F%2F%2Fetc%2Fpasswd",
        // Dot segments only after decoding, which the session layer can't see.
        "/doc/..%2fsecret.txt",
        "/doc/..%2F..%2Fetc%2Fpasswd",
        "/doc/installation/..%2f..%2fsecret.txt",
        "/doc/.%2e%2fsecret.txt",
        "/doc/..%5csecret.txt",
        "/doc/..%5c..%5cetc%5cpasswd",
        "/doc/%252e%252e/secret.txt",
        "/doc/%252e%252e%252fsecret.txt",
        // Markup in the name.
        "/doc/%3Cscript%3Ealert(1)%3C%2Fscript%3E",
        "/doc/%22%3E%3Cimg%20src=x%20onerror=alert(1)%3E",
        "/doc/javascript:alert(1)",
        "/doc/nope?x=%3Cscript%3E",
        // NUL and bytes that are not text.
        "/doc/%00",
        "/doc/tasks.html%00",
        "/doc/tasks.html%00.md",
        "/doc/%ff",
        "/doc/tasks%ff%3Cscript%3E",
        "/doc/%c0%ae%c0%ae/secret.txt",
        "/doc/tasks.html%20",
    ] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        is_fixed_404(path, &reply);
    }
}

/// The names too long for the file system: one segment longer than 255 bytes, and a
/// path of many segments longer than 4096. They tell nothing of the guide.
fn too_long_names() -> Vec<String> {
    vec![
        format!("/doc/{}", "a".repeat(256)),
        format!("/doc/{}", "a".repeat(5000)),
        format!("/doc/{}", "abcdefgh/".repeat(600)),
    ]
}

/// DOC001-A1, A2: a name too long for the file system is refused without anything
/// of the guide or of the name.
#[tokio::test]
async fn too_long_names_tell_nothing() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for path in too_long_names() {
        let reply = send(&router, Call::get(&path).session(&token)).await;
        assert!(!reply.status.is_success(), "{path:.40}: {}", reply.status);
        assert!(tells_nothing(&reply), "{path:.40}: {}", reply.body);
        assert!(!reply.body.contains("aaaa") && !reply.body.contains("abcdefgh"));
    }
}

/// DOC001-A1, A2, bug: a name too long for the file system is a 500 from the file
/// service (an error of the operating system), not the fixed 404.
#[tokio::test]
async fn too_long_names_are_the_fixed_404() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for path in too_long_names() {
        let reply = send(&router, Call::get(&path).session(&token)).await;
        is_fixed_404(&path, &reply);
    }
}

/// DOC001-A1: dot segments, plain or encoded, are refused by the session layer before
/// the guide is looked at, with a 404 that has nothing of a file.
/// Note: the story's "Validation checks" line lists them with the fixed text; the
/// mitigation (and `src/auth/middleware.rs`) answers them with an empty 404 earlier,
/// which is what is tested here.
#[tokio::test]
async fn dot_segments_are_404_before_the_guide() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(true);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for path in [
        "/doc/../Cargo.toml",
        "/doc/../secret.txt",
        "/doc/../../etc/passwd",
        "/doc/./tasks.html",
        "/doc/%2e%2e/secret.txt",
        "/doc/%2E%2e/%2e%2E/etc/passwd",
        "/doc/.%2e/Cargo.toml",
        "/doc/installation/../../secret.txt",
        "/doc/tasks.html/..",
    ] {
        for token in [Some(token.as_str()), None] {
            let mut call = Call::get(path);
            if let Some(token) = token {
                call = call.session(token);
            }
            let reply = send(&router, call).await;
            assert_eq!(reply.status, StatusCode::NOT_FOUND, "{path}");
            assert!(
                reply.body.is_empty() || reply.body == FIXED_404,
                "{path}: {}",
                reply.body
            );
            assert!(tells_nothing(&reply), "{path}: {}", reply.body);
        }
    }
}

/// DOC001-A4: without a built guide (no `doc/` in the site root) every name is the
/// fixed 404, also `/doc` and `/doc/`, and the files of the site root are not served
/// under `/doc`.
#[tokio::test]
async fn without_a_built_guide_every_name_is_the_fixed_404() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(false);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    for path in [
        "/doc",
        "/doc/index.html",
        "/doc/tasks.html",
        "/doc/installation/",
        "/doc/assets/js/search-data.json",
        "/doc/secret.txt",
        "/doc/%2e%2e%2fsecret.txt",
    ] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        is_fixed_404(path, &reply);
    }
}

/// DOC001-A4, bug: without a built guide `/doc/` is the app's own "Page not found."
/// page, not the guide's fixed 404 (the same cause as above).
#[tokio::test]
async fn without_a_built_guide_the_first_page_is_the_fixed_404() {
    let storage = Storage::in_memory();
    let site = SiteRoot::new(false);
    let token = login(&storage).await;
    let router = app_at(&storage, &site.path);
    let reply = send(&router, Call::get("/doc/").session(&token)).await;
    is_fixed_404("/doc/", &reply);
}

// ---- the ways there ------------------------------------------------------------

/// About in the settings links to `/doc` once, as an address outside the client-side
/// router (`rel="external"`). The link in the left pane is tested in
/// `tasks/tests/http/templates.rs`.
#[tokio::test]
async fn the_settings_link_to_the_documentation() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let reply = send(&app(&storage), Call::get("/settings").session(&token)).await;
    assert_eq!(reply.status, StatusCode::OK);
    let about = reply
        .body
        .split("<section aria-labelledby=\"about-heading\"")
        .nth(1)
        .expect("the About section");
    let about = about.split("</section>").next().unwrap();
    let link = about.split("<a").nth(1).expect("a link");
    let attribute = |name: &str| -> Vec<&str> {
        link.split(&format!(" {name}=\""))
            .skip(1)
            .map(|rest| rest.split('"').next().unwrap())
            .collect()
    };
    assert_eq!(attribute("href"), ["/doc"], "{link}");
    assert_eq!(attribute("rel"), ["external"], "{link}");
    assert!(
        link.contains(">Documentation for this version</a>"),
        "{link}"
    );
    assert_eq!(about.matches("href=\"/doc\"").count(), 1);
}
