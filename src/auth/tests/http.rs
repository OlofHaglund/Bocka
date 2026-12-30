//! HTTP-level auth tests: the redirect table of `design/login-screen.md` (pure and
//! through the real router), the server functions setup, login, change password
//! and logout with their `Origin` checks, cookie attributes, throttling by peer
//! address and the cache headers of the auth pages.

use crate::storage::file::Storage;
use axum::http::{Method, StatusCode};
use leptos::server_fn::ServerFn;

use super::{harness::*, *};
use crate::{
    auth::{
        api::{ChangePassword, Login, Logout, LogoutOthers, Setup},
        middleware::{is_private, page_redirect},
        session,
    },
    reminders::{keys, store},
};

/// A form body of the setup function.
fn setup_form(password: &str, repeat: &str) -> String {
    format!(
        "username=owner&password={}&repeat={}",
        enc(password),
        enc(repeat)
    )
}

/// A form body of the login function.
fn login_form(password: &str) -> String {
    format!("username=owner&password={}", enc(password))
}

/// A form body of the change function.
fn change_form(current: &str, password: &str, repeat: &str) -> String {
    format!(
        "username=owner&current={}&password={}&repeat={}",
        enc(current),
        enc(password),
        enc(repeat)
    )
}

/// The cookie attributes of a `Set-Cookie` value, without the name/value pair.
fn attributes(cookie: &str) -> Vec<&str> {
    cookie.split("; ").skip(1).collect()
}

/// Asserts that `reply` sets a session cookie with all required attributes and
/// returns its token.
fn assert_session_cookie(reply: &Reply) -> String {
    let cookie = reply
        .set_cookies()
        .into_iter()
        .find(|c| c.starts_with("session=") && !c.starts_with("session=;"))
        .unwrap_or_else(|| panic!("no session cookie in {:?}", reply.headers));
    let attrs = attributes(&cookie);
    for want in ["HttpOnly", "Secure", "SameSite=Lax", "Path=/"] {
        assert!(attrs.contains(&want), "{want} missing in {cookie}");
    }
    let max_age: i64 = attrs
        .iter()
        .find_map(|a| a.strip_prefix("Max-Age="))
        .unwrap_or_else(|| panic!("no Max-Age in {cookie}"))
        .parse()
        .unwrap();
    let ninety_days = 90 * 24 * 3600;
    assert!(
        (ninety_days - 120..=ninety_days).contains(&max_age),
        "{cookie}"
    );
    reply.session_token().unwrap()
}

/// A set-up instance and its router: the password is [`PASSWORD`], one session
/// exists and its token is returned.
async fn owner(storage: &Storage) -> (axum::Router, String) {
    let s = state(storage.clone());
    let token = set_up(&s).await.token;
    (app(storage), token)
}

// ---- redirect table (pure) -------------------------------------------------

/// The route table of `design/login-screen.md`, cell by cell.
#[test]
fn page_redirect_follows_the_route_table() {
    use Method as M;
    // (path, set up, logged in) -> redirect target
    let table: [(&str, bool, bool, Option<&str>); 23] = [
        ("/setup", false, false, None),
        ("/login", false, false, Some("/setup")),
        ("/password", false, false, Some("/setup")),
        ("/", false, false, Some("/setup")),
        ("/setup", true, false, Some("/login")),
        ("/login", true, false, None),
        ("/password", true, false, Some("/login")),
        ("/", true, false, Some("/login")),
        ("/setup", true, true, Some("/")),
        ("/login", true, true, Some("/")),
        ("/password", true, true, Some("/settings")),
        ("/", true, true, None),
        // A session cookie before setup does not matter.
        ("/", false, true, Some("/setup")),
        ("/login", false, true, Some("/setup")),
        ("/setup", false, true, None),
        ("/password", false, true, Some("/setup")),
        // The user guide, with everything under it (DOC001-A3).
        ("/doc", false, false, Some("/setup")),
        ("/doc/tasks.html", false, false, Some("/setup")),
        ("/doc", true, false, Some("/login")),
        ("/doc/tasks.html", true, false, Some("/login")),
        ("/doc/", true, false, Some("/login")),
        ("/doc", true, true, None),
        ("/doc/tasks.html", true, true, None),
    ];
    for (path, set_up, logged_in, want) in table {
        assert_eq!(
            page_redirect(&M::GET, path, set_up, logged_in),
            want,
            "{path} set_up={set_up} logged_in={logged_in}"
        );
    }
}

/// Before setup only `/setup`, `/healthz`, `/pkg/` and `/api/` are reachable; any
/// other page goes to `/setup`. After setup other paths are left alone.
#[test]
fn before_setup_only_the_exempt_paths_are_reachable() {
    let get = &Method::GET;
    for path in ["/healthz", "/pkg/bocka.js", "/api/login123", "/setup"] {
        assert_eq!(page_redirect(get, path, false, false), None, "{path}");
    }
    for path in ["/anything", "/favicon.ico", "/tasks", "/login/", "/setup/x"] {
        assert_eq!(
            page_redirect(get, path, false, false),
            Some("/setup"),
            "{path}"
        );
    }
    for logged_in in [false, true] {
        assert_eq!(page_redirect(get, "/anything", true, logged_in), None);
        assert_eq!(page_redirect(get, "/healthz", true, logged_in), None);
    }
}

/// Only page `GET`s are redirected; a `POST` (a server function call) never is.
#[test]
fn only_get_requests_are_redirected() {
    for method in [Method::POST, Method::PUT, Method::DELETE, Method::HEAD] {
        for (set_up, logged_in) in [(false, false), (true, false), (true, true)] {
            for path in ["/", "/setup", "/login", "/password"] {
                assert_eq!(page_redirect(&method, path, set_up, logged_in), None);
            }
        }
    }
}

/// DOC001-A3: `HEAD` on the user guide is redirected like `GET`, since its answer
/// would tell the length of a page; on other pages it is not.
#[test]
fn head_on_the_user_guide_is_redirected() {
    let head = &Method::HEAD;
    for path in [
        "/doc",
        "/doc/",
        "/doc/tasks.html",
        "/doc/assets/js/search-data.json",
    ] {
        assert_eq!(
            page_redirect(head, path, false, false),
            Some("/setup"),
            "{path}"
        );
        assert_eq!(
            page_redirect(head, path, true, false),
            Some("/login"),
            "{path}"
        );
        assert_eq!(page_redirect(head, path, true, true), None, "{path}");
    }
    for path in ["/docs", "/doc.html"] {
        assert_eq!(page_redirect(head, path, true, false), None, "{path}");
    }
}

/// The pages that carry state or credentials are `private`; static files are not.
#[test]
fn private_paths_are_the_auth_pages_home_and_api() {
    for path in [
        "/",
        "/setup",
        "/login",
        "/password",
        "/api/login",
        "/api/x",
        "/doc",
        "/doc/",
        "/doc/installation/docker.html",
        "/doc/assets/js/search-data.json",
    ] {
        assert!(is_private(path), "{path}");
    }
    for path in ["/pkg/bocka.js", "/healthz", "/favicon.ico", "/docs"] {
        assert!(!is_private(path), "{path}");
    }
}

// ---- redirect table (router) -----------------------------------------------

/// Fresh database: `/`, `/login` and `/password` redirect to `/setup`; `/setup`
/// shows the form with its fields and texts.
#[tokio::test]
async fn fresh_instance_sends_every_page_to_setup() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    for path in ["/", "/login", "/password", "/anything"] {
        let reply = send(&router, Call::get(path)).await;
        assert!(
            redirects_to(&reply, "/setup"),
            "{path}: {}",
            reply.location()
        );
    }
    let reply = send(&router, Call::get("/setup")).await;
    assert_eq!(reply.status, StatusCode::OK);
    for text in [
        "Set up Bocka",
        "Choose the password that protects this instance.",
        "Repeat password",
        "Save password",
    ] {
        assert!(reply.body.contains(text), "{text}");
    }
}

/// Set up, logged out: `/` and `/password` go to `/login`, `/setup` too; `/login`
/// shows the form with a password field only (plus the fixed hidden username).
#[tokio::test]
async fn logged_out_visitors_get_the_login_page() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    for path in ["/", "/password", "/setup"] {
        let reply = send(&router, Call::get(path)).await;
        assert!(
            redirects_to(&reply, "/login"),
            "{path}: {}",
            reply.location()
        );
    }
    let reply = send(&router, Call::get("/login")).await;
    assert_eq!(reply.status, StatusCode::OK);
    assert!(reply.body.contains("Log in"));
    assert!(!reply.body.to_lowercase().contains("email"));
    assert_eq!(reply.body.matches("type=\"password\"").count(), 1);
}

/// Logged in: `/login` and `/setup` go to `/`; `/` and `/settings` are shown and
/// `/password` leads on to `/settings` (APP003).
#[tokio::test]
async fn logged_in_visitors_get_home_and_the_settings_page() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    for path in ["/login", "/setup"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert!(redirects_to(&reply, "/"), "{path}: {}", reply.location());
    }
    let home = send(&router, Call::get("/").session(&token)).await;
    assert_eq!(home.status, StatusCode::OK);
    // The home page has no header, no password link and no log out button.
    assert!(!home.body.contains("Change password") && !home.body.contains("Log out"));
    let old = send(&router, Call::get("/password").session(&token)).await;
    assert!(redirects_to(&old, "/settings"), "{}", old.location());
    let page = send(&router, Call::get("/settings").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    for text in [
        "Current password",
        "New password",
        "Repeat new password",
        "You will be signed out on all other devices.",
    ] {
        assert!(page.body.contains(text), "{text}");
    }
}

/// Unknown, malformed, expired and replayed cookies count as logged out: a
/// redirect to `/login`, never a 500.
#[tokio::test]
async fn bad_cookies_are_logged_out() {
    let storage = Storage::in_memory();
    let (router, old) = owner(&storage).await;
    end_session(&storage, &old).await;
    let unknown = session::new_token().unwrap();
    for cookie in [
        "session=garbage".to_owned(),
        "session=".to_owned(),
        "session=%00%00".to_owned(),
        format!("session={}", "A".repeat(500)),
        format!("session={unknown}"),
        format!("session={old}"),
        "other=1".to_owned(),
    ] {
        let reply = send(&router, Call::get("/").cookie(&cookie)).await;
        assert!(
            redirects_to(&reply, "/login"),
            "{cookie}: {:?}",
            reply.status
        );
    }
}

/// The auth pages, home and their redirects are `private, no-store`.
#[tokio::test]
async fn auth_pages_are_not_cacheable() {
    let storage = Storage::in_memory();
    let fresh = app(&storage);
    for path in ["/setup", "/login"] {
        let reply = send(&fresh, Call::get(path)).await;
        let cache = reply
            .headers
            .get("cache-control")
            .map(|v| v.to_str().unwrap().to_owned());
        assert_eq!(
            cache.as_deref(),
            Some("private, no-store"),
            "{path} {:?}",
            reply.status
        );
    }
    let (router, token) = owner(&storage).await;
    for path in ["/", "/settings"] {
        let reply = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(reply.status, StatusCode::OK);
        assert_eq!(
            reply.headers["cache-control"], "private, no-store",
            "{path}"
        );
    }
    let redirect = send(&router, Call::get("/")).await;
    assert_eq!(redirect.headers["cache-control"], "private, no-store");
}

/// The error banner shows fixed texts for known codes and never echoes the value.
#[tokio::test]
async fn error_banner_uses_fixed_texts() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let reply = send(&router, Call::get("/login?error=invalid")).await;
    assert!(reply.body.contains("Invalid password."));
    let hostile = send(
        &router,
        Call::get("/login?error=%3Cscript%3Ealert(1)%3C/script%3E"),
    )
    .await;
    assert!(hostile.body.contains("Something went wrong. Try again."));
    assert!(!hostile.body.contains("<script>alert(1)"));
}

// ---- setup -----------------------------------------------------------------

/// A valid setup post stores the hash, sets the session cookie with all
/// attributes, redirects to `/`, and neither body nor headers contain the password.
#[tokio::test]
async fn setup_post_logs_the_owner_in() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let reply = send(
        &router,
        Call::post(Setup::PATH, setup_form(PASSWORD, PASSWORD)),
    )
    .await;
    assert!(
        redirects_to(&reply, "/"),
        "{:?} {}",
        reply.status,
        reply.location()
    );
    let token = assert_session_cookie(&reply);
    assert!(
        stored_hash(&storage)
            .await
            .unwrap()
            .starts_with("$argon2id$")
    );
    assert_eq!(sessions(&storage).await, 1);
    assert!(!format!("{:?}{}", reply.headers, reply.body).contains(PASSWORD));
    let home = send(&router, Call::get("/").session(&token)).await;
    assert_eq!(home.status, StatusCode::OK);
}

/// A rejected setup (too short, too long, mismatch) redirects back with an error
/// code only: nothing stored, the password nowhere in the response.
#[tokio::test]
async fn rejected_setup_redirects_with_a_code_only() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let long = "l".repeat(129);
    let cases = [
        (setup_form("short pw", "short pw"), "pw_short"),
        (setup_form(&long, &long), "pw_long"),
        (
            setup_form("a long enough password", "not the same at all"),
            "mismatch",
        ),
    ];
    for (body, code) in cases {
        let reply = send(&router, Call::post(Setup::PATH, body)).await;
        assert!(
            redirects_to(&reply, &format!("/setup?error={code}")),
            "{}",
            reply.location()
        );
        assert!(reply.session_token().is_none());
        assert!(!reply.body.contains("long enough password"));
    }
    assert_eq!(stored_hash(&storage).await, None);
    assert_eq!(sessions(&storage).await, 0);
}

/// After setup a setup post changes nothing and redirects to `/login`; the old
/// password still logs in.
#[tokio::test]
async fn setup_post_after_setup_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let reply = send(
        &router,
        Call::post(Setup::PATH, setup_form(OTHER_PASSWORD, OTHER_PASSWORD)),
    )
    .await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.location());
    assert!(reply.session_token().is_none());
    assert_eq!(stored_hash(&storage).await, hash);
    let ok = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    assert!(redirects_to(&ok, "/"));
}

/// Two concurrent setup posts with different passwords: exactly one succeeds
/// (cookie, redirect to `/`), the other redirects to `/login`; no 5xx.
#[tokio::test]
async fn concurrent_setup_posts_have_one_winner() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let (a, b) = tokio::join!(
        send(
            &router,
            Call::post(
                Setup::PATH,
                setup_form("first racing password", "first racing password")
            )
        ),
        send(
            &router,
            Call::post(
                Setup::PATH,
                setup_form("second racing password", "second racing password")
            )
        ),
    );
    for reply in [&a, &b] {
        assert!(!reply.status.is_server_error(), "{:?}", reply.status);
        assert!(reply.status.is_redirection());
    }
    let winners = [&a, &b]
        .iter()
        .filter(|r| r.session_token().is_some())
        .count();
    assert_eq!(winners, 1);
    let loser = if a.session_token().is_some() { &b } else { &a };
    assert_eq!(loser.location(), "/login");
    assert_eq!(sessions(&storage).await, 1);
}

/// A setup post with a foreign, `null` or missing `Origin` stores nothing.
#[tokio::test]
async fn setup_with_a_bad_origin_stores_nothing() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    for origin in BAD_ORIGINS {
        let call = Call::post(Setup::PATH, setup_form(PASSWORD, PASSWORD)).origin(origin);
        let reply = send(&router, call).await;
        assert!(
            redirects_to(&reply, "/setup?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
        assert!(reply.session_token().is_none());
        assert_eq!(stored_hash(&storage).await, None, "{origin:?}");
        assert_eq!(sessions(&storage).await, 0);
    }
}

// ---- login -----------------------------------------------------------------

/// The correct password sets the cookie (all attributes) and redirects to `/`.
#[tokio::test]
async fn login_post_sets_the_cookie_and_redirects_home() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let reply = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    assert!(redirects_to(&reply, "/"), "{}", reply.location());
    let token = assert_session_cookie(&reply);
    assert_eq!(sessions(&storage).await, 2);
    let home = send(&router, Call::get("/").session(&token)).await;
    assert_eq!(home.status, StatusCode::OK);
}

/// A wrong password redirects to `/login?error=invalid` with no cookie and no session.
#[tokio::test]
async fn login_post_with_a_wrong_password_creates_no_session() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let reply = send(&router, Call::post(Login::PATH, login_form(WRONG))).await;
    assert!(
        redirects_to(&reply, "/login?error=invalid"),
        "{}",
        reply.location()
    );
    assert!(reply.set_cookies().is_empty());
    assert_eq!(sessions(&storage).await, 1);
    assert!(!reply.location().contains(WRONG) && !reply.body.contains(WRONG));
}

/// Before setup a login post goes to `/setup` and creates no session.
#[tokio::test]
async fn login_post_before_setup_goes_to_setup() {
    let storage = Storage::in_memory();
    let router = app(&storage);
    let reply = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    assert!(redirects_to(&reply, "/setup"), "{}", reply.location());
    assert_eq!(sessions(&storage).await, 0);
}

/// A planted `session=KNOWN` cookie is replaced: the response sets a different
/// token and `KNOWN` does not authenticate afterwards (AU002-A4). A planted token
/// that is a real session loses its row.
#[tokio::test]
async fn login_replaces_a_planted_cookie() {
    let storage = Storage::in_memory();
    let (router, real) = owner(&storage).await;
    let known = session::new_token().unwrap();
    for planted in [&known, &real] {
        let reply = send(
            &router,
            Call::post(Login::PATH, login_form(PASSWORD)).session(planted),
        )
        .await;
        let new = assert_session_cookie(&reply);
        assert_ne!(&new, planted);
        let probe = send(&router, Call::get("/").session(planted)).await;
        assert!(redirects_to(&probe, "/login"), "planted token still works");
    }
}

/// A login post with a foreign, `null` or missing `Origin` is refused and creates
/// no session, and costs no failure (it is rejected before the password is read).
#[tokio::test]
async fn login_with_a_bad_origin_is_refused() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    for origin in BAD_ORIGINS {
        let reply = send(
            &router,
            Call::post(Login::PATH, login_form(PASSWORD)).origin(origin),
        )
        .await;
        assert!(
            redirects_to(&reply, "/login?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
        assert!(reply.session_token().is_none());
    }
    assert_eq!(sessions(&storage).await, 1);
    assert_eq!(all_failures(&storage).await, 0);
}

/// A password of 129+ characters is refused; the body limit refuses much larger
/// bodies; neither creates a session.
#[tokio::test]
async fn oversized_login_input_is_refused() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let reply = send(
        &router,
        Call::post(Login::PATH, login_form(&"p".repeat(129))),
    )
    .await;
    assert!(
        redirects_to(&reply, "/login?error=invalid"),
        "{}",
        reply.location()
    );
    let huge = login_form(&"p".repeat(BODY_LIMIT));
    let reply = send(&router, Call::post(Login::PATH, huge)).await;
    assert!(reply.session_token().is_none());
    assert!(reply.status.is_client_error() || reply.status.is_redirection());
    assert_eq!(sessions(&storage).await, 1);
}

/// Ten wrong logins from one peer block the eleventh, even with the right
/// password; another peer still logs in; rotating `X-Forwarded-For` does not
/// help (it is not trusted here).
#[tokio::test]
async fn login_throttle_is_per_peer_address() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    for i in 0..10 {
        let call = Call::post(Login::PATH, login_form(WRONG))
            .header("x-forwarded-for", format!("198.51.100.{i}"));
        let reply = send(&router, call).await;
        assert!(
            redirects_to(&reply, "/login?error=invalid"),
            "{i}: {}",
            reply.location()
        );
    }
    let blocked = send(
        &router,
        Call::post(Login::PATH, login_form(PASSWORD)).header("x-forwarded-for", "192.0.2.77"),
    )
    .await;
    assert!(
        redirects_to(&blocked, "/login?error=throttled"),
        "{}",
        blocked.location()
    );
    assert!(blocked.session_token().is_none());
    let other = send(
        &router,
        Call::post(Login::PATH, login_form(PASSWORD)).peer("198.51.100.99:5000"),
    )
    .await;
    assert!(redirects_to(&other, "/"));
    assert!(other.session_token().is_some());
}

/// With 100 failures across IPs the next login is throttled for everyone while an
/// existing session still loads the home page (AU002-A2).
#[tokio::test]
async fn global_throttle_does_not_end_existing_sessions() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    seed_failures_from_many_ips(&storage, 100).await;
    let reply = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    assert!(
        redirects_to(&reply, "/login?error=throttled"),
        "{}",
        reply.location()
    );
    let home = send(&router, Call::get("/").session(&token)).await;
    assert_eq!(home.status, StatusCode::OK);
}

// ---- sliding cookie ---------------------------------------------------------

/// A request after a day of idleness re-sends the cookie with a new `Max-Age`
/// (never more than 90 days); a fresh session gets no new cookie.
#[tokio::test]
async fn stale_session_gets_a_refreshed_cookie() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let fresh = send(&router, Call::get("/").session(&token)).await;
    assert!(fresh.set_cookies().is_empty(), "{:?}", fresh.set_cookies());
    last_seen(&storage, 2 * DAY).await;
    let stale = send(&router, Call::get("/").session(&token)).await;
    assert_eq!(assert_session_cookie(&stale), token);
}

// ---- change password -----------------------------------------------------------

/// Without a session `/settings` (and `/password`) redirects to `/login` and the function changes
/// nothing.
#[tokio::test]
async fn change_without_a_session_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let reply = send(
        &router,
        Call::post(
            ChangePassword::PATH,
            change_form(PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD),
        ),
    )
    .await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.location());
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(sessions(&storage).await, 1);
}

/// A valid change redirects to `/settings?notice=password_changed`, sets a new cookie, ends
/// the old session and the response contains no password; the notice is shown.
#[tokio::test]
async fn valid_change_over_http() {
    let storage = Storage::in_memory();
    let (router, old) = owner(&storage).await;
    let other_device = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    let other_token = other_device.session_token().unwrap();
    let call = Call::post(
        ChangePassword::PATH,
        change_form(PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD),
    )
    .session(&old);
    let reply = send(&router, call).await;
    assert!(
        redirects_to(&reply, "/settings?notice=password_changed"),
        "{}",
        reply.location()
    );
    let new = assert_session_cookie(&reply);
    assert_ne!(new, old);
    assert_eq!(sessions(&storage).await, 1);
    for dead in [&old, &other_token] {
        let probe = send(&router, Call::get("/").session(dead)).await;
        assert!(redirects_to(&probe, "/login"));
    }
    let home = send(
        &router,
        Call::get("/settings?notice=password_changed").session(&new),
    )
    .await;
    assert!(home.body.contains("Password changed."));
    assert!(!format!("{:?}{}", reply.headers, reply.body).contains(OTHER_PASSWORD));
    let relogin = send(&router, Call::post(Login::PATH, login_form(OTHER_PASSWORD))).await;
    assert!(redirects_to(&relogin, "/"));
    let old_pw = send(&router, Call::post(Login::PATH, login_form(PASSWORD))).await;
    assert!(redirects_to(&old_pw, "/login?error=invalid"));
}

/// Wrong current password and bad new passwords redirect to `/settings?error=..`;
/// the hash stays and the codes are fixed.
#[tokio::test]
async fn refused_change_redirects_with_a_code() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    let cases = [
        (
            change_form(WRONG, OTHER_PASSWORD, OTHER_PASSWORD),
            "current_wrong",
        ),
        (change_form(PASSWORD, "short", "short"), "pw_short"),
        (
            change_form(PASSWORD, OTHER_PASSWORD, "different repeat 123"),
            "mismatch",
        ),
    ];
    for (body, code) in cases {
        let reply = send(
            &router,
            Call::post(ChangePassword::PATH, body).session(&token),
        )
        .await;
        assert!(
            redirects_to(&reply, &format!("/settings?error={code}")),
            "{}",
            reply.location()
        );
        assert!(reply.session_token().is_none());
    }
    assert_eq!(stored_hash(&storage).await, hash);
    assert_eq!(sessions(&storage).await, 1);
}

/// A foreign, `null` or missing `Origin` changes nothing.
#[tokio::test]
async fn change_with_a_bad_origin_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let hash = stored_hash(&storage).await;
    for origin in BAD_ORIGINS {
        let call = Call::post(
            ChangePassword::PATH,
            change_form(PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD),
        )
        .session(&token)
        .origin(origin);
        let reply = send(&router, call).await;
        assert!(
            redirects_to(&reply, "/settings?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
        assert_eq!(stored_hash(&storage).await, hash);
        assert!(authenticate(&storage, &token).await.is_some());
    }
    assert_eq!(all_failures(&storage).await, 0);
}

/// Wrong current passwords count toward the throttle over HTTP too: after ten,
/// the correct current password is refused.
#[tokio::test]
async fn change_failures_trip_the_throttle() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    for _ in 0..10 {
        let call = Call::post(
            ChangePassword::PATH,
            change_form(WRONG, OTHER_PASSWORD, OTHER_PASSWORD),
        )
        .session(&token);
        send(&router, call).await;
    }
    let call = Call::post(
        ChangePassword::PATH,
        change_form(PASSWORD, OTHER_PASSWORD, OTHER_PASSWORD),
    )
    .session(&token);
    let reply = send(&router, call).await;
    assert!(
        redirects_to(&reply, "/settings?error=throttled"),
        "{}",
        reply.location()
    );
}

// ---- logout --------------------------------------------------------------------

/// Logout deletes the row, clears the cookie and redirects to `/login`; replaying
/// the old cookie is logged out.
#[tokio::test]
async fn logout_ends_the_session_and_clears_the_cookie() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = send(&router, Call::post(Logout::PATH, "").session(&token)).await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.location());
    let cleared = reply
        .set_cookies()
        .into_iter()
        .find(|c| c.starts_with("session=;"))
        .expect("cookie cleared");
    assert!(cleared.contains("Max-Age=0"));
    assert_eq!(sessions(&storage).await, 0);
    let replay = send(&router, Call::get("/").session(&token)).await;
    assert!(redirects_to(&replay, "/login"));
}

/// Logout with a foreign, `null` or missing `Origin` is refused: the session stays.
#[tokio::test]
async fn logout_with_a_bad_origin_is_refused() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    for origin in BAD_ORIGINS {
        let reply = send(
            &router,
            Call::post(Logout::PATH, "").session(&token).origin(origin),
        )
        .await;
        assert!(
            redirects_to(&reply, "/?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
        assert!(authenticate(&storage, &token).await.is_some(), "{origin:?}");
    }
}

/// Logout without a session is harmless and still ends at the login page.
#[tokio::test]
async fn logout_without_a_session_goes_to_login() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = send(&router, Call::post(Logout::PATH, "")).await;
    assert!(redirects_to(&reply, "/login"));
    assert_eq!(sessions(&storage).await, 1);
    assert!(authenticate(&storage, &token).await.is_some());
}

// ---- log out on all other devices (APP004) ---------------------------------------

/// The push endpoint of test device `n`.
fn push_endpoint(n: usize) -> String {
    format!("https://fcm.googleapis.com/fcm/send/device{n}")
}

/// Stores the push subscriptions of the devices 1, 2 and 3.
async fn subscribe_three(storage: &Storage) {
    let key = keys::load_or_create(storage).await.unwrap().public;
    for n in 1..=3 {
        store::save(storage, &push_endpoint(n), &key, "AAAAAAAAAAAAAAAAAAAAAA")
            .await
            .unwrap();
    }
}

/// The endpoints of all stored push subscriptions, oldest first.
async fn push_endpoints(storage: &Storage) -> Vec<String> {
    let all = storage.read(store::all).await.unwrap();
    all.into_iter().map(|s| s.endpoint).collect()
}

/// True when `token` is a valid session.
async fn is_logged_in(storage: &Storage, token: &str) -> bool {
    authenticate(storage, token).await.is_some()
}

/// APP004-A3: the other sessions end (a replayed cookie goes to `/login`), this one
/// keeps working with the same cookie, and only this browser's push subscription stays.
#[tokio::test]
async fn logout_others_keeps_only_this_session_and_subscription() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let others = [
        new_session(&storage).await.token,
        new_session(&storage).await.token,
    ];
    subscribe_three(&storage).await;
    let body = format!("endpoint={}", enc(&push_endpoint(2)));
    let reply = send(
        &router,
        Call::post(LogoutOthers::PATH, body).session(&token),
    )
    .await;
    assert!(
        redirects_to(&reply, "/settings?notice=others_logged_out"),
        "{}",
        reply.location()
    );
    assert!(
        !reply
            .set_cookies()
            .iter()
            .any(|c| c.starts_with("session=")),
        "the cookie is not replaced or cleared"
    );
    assert_eq!(sessions(&storage).await, 1);
    for other in &others {
        let replay = send(&router, Call::get("/").session(other)).await;
        assert!(redirects_to(&replay, "/login"), "{}", replay.location());
    }
    let page = send(&router, Call::get("/settings").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    assert_eq!(push_endpoints(&storage).await, [push_endpoint(2)]);
}

/// APP004-A3: a missing, empty, unknown or hostile `endpoint` keeps no subscription,
/// is never stored and is not echoed; the other sessions still end.
#[tokio::test]
async fn logout_others_with_an_unknown_endpoint_keeps_no_subscription() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let hostile = [
        "https://fcm.googleapis.com/fcm/send/EVIL".to_owned(),
        "https://evil.test/EVIL".to_owned(),
        "' OR '1'='1' -- EVIL".to_owned(),
        "%EVIL%".to_owned(),
        "<script>EVIL</script>".to_owned(),
        "EVIL\r\nSet-Cookie: session=EVIL".to_owned(),
        // A known address with something added is not that address.
        format!("{} EVIL", push_endpoint(2)),
    ];
    let mut bodies = vec![String::new(), "endpoint=".to_owned()];
    bodies.extend(hostile.iter().map(|e| format!("endpoint={}", enc(e))));
    for body in bodies {
        let other = new_session(&storage).await.token;
        subscribe_three(&storage).await;
        let reply = send(
            &router,
            Call::post(LogoutOthers::PATH, body.clone()).session(&token),
        )
        .await;
        assert!(
            redirects_to(&reply, "/settings?notice=others_logged_out"),
            "{body}: {}",
            reply.location()
        );
        assert!(!reply.body.contains("EVIL"), "{body}: {}", reply.body);
        assert!(!format!("{:?}", reply.headers).contains("EVIL"), "{body}");
        assert!(push_endpoints(&storage).await.is_empty(), "{body}");
        assert!(!is_logged_in(&storage, &other).await, "{body}");
        assert!(is_logged_in(&storage, &token).await, "{body}");
    }
}

/// APP004-A3: an `endpoint` with a NUL byte (which Postgres refuses as text) counts
/// as none: the other devices are logged out all the same.
#[tokio::test]
async fn logout_others_with_a_nul_in_the_endpoint_still_logs_out() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let other = new_session(&storage).await.token;
    subscribe_three(&storage).await;
    let reply = send(
        &router,
        Call::post(LogoutOthers::PATH, "endpoint=a%00b").session(&token),
    )
    .await;
    assert!(
        redirects_to(&reply, "/settings?notice=others_logged_out"),
        "{}",
        reply.location()
    );
    assert!(!is_logged_in(&storage, &other).await);
    assert!(push_endpoints(&storage).await.is_empty());
}

/// APP004-A2: with a foreign, `null` or missing `Origin` nothing changes.
#[tokio::test]
async fn logout_others_with_a_bad_origin_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let other = new_session(&storage).await.token;
    subscribe_three(&storage).await;
    for origin in BAD_ORIGINS {
        let call = Call::post(LogoutOthers::PATH, "endpoint=")
            .session(&token)
            .origin(origin);
        let reply = send(&router, call).await;
        assert!(
            redirects_to(&reply, "/settings?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
        assert!(is_logged_in(&storage, &token).await, "{origin:?}");
        assert!(is_logged_in(&storage, &other).await, "{origin:?}");
        assert_eq!(push_endpoints(&storage).await.len(), 3, "{origin:?}");
    }
}

/// APP004-A3: without a session (no, malformed, unknown, logged-out or expired
/// cookie) the reply goes to `/login` and nothing changes.
#[tokio::test]
async fn logout_others_without_a_valid_session_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let ended = new_session(&storage).await.token;
    end_session(&storage, &ended).await;
    let expired = new_session(&storage).await.token;
    expire_session(&storage, &expired).await;
    subscribe_three(&storage).await;
    for cookie in [
        None,
        Some(String::new()),
        Some("garbage".to_owned()),
        Some(session::new_token().unwrap()),
        Some(ended),
        Some(expired),
    ] {
        let mut call = Call::post(LogoutOthers::PATH, "endpoint=");
        if let Some(value) = &cookie {
            call = call.session(value);
        }
        let reply = send(&router, call).await;
        assert!(
            redirects_to(&reply, "/login"),
            "{cookie:?}: {}",
            reply.location()
        );
        assert!(is_logged_in(&storage, &token).await, "{cookie:?}");
        assert_eq!(push_endpoints(&storage).await.len(), 3, "{cookie:?}");
    }
}

/// The settings page has both buttons, and shows the confirmation only for its notice code.
/// "Log out on all other devices" posts to its function with the hidden `endpoint` field.
/// "Log out" is sent by the script after what waits (APP010), so it has no address of its own,
/// and says that the tasks are deleted from the device.
#[tokio::test]
async fn settings_page_shows_logout_others_and_its_notice() {
    let storage = Storage::in_memory();
    const NOTICE: &str = "Logged out on all other devices.";
    let (router, token) = owner(&storage).await;
    let html = send(&router, Call::get("/settings").session(&token))
        .await
        .body;
    let section = html.split("id=\"logout-heading\"").nth(1).unwrap();
    let section = section.split("</section>").next().unwrap();
    let forms: Vec<&str> = section.split("<form").skip(1).collect();
    let [own, others] = forms[..] else {
        panic!("two forms: {section}");
    };
    assert!(own.contains(">Log out<"), "{own}");
    assert!(own.contains("Your tasks are deleted from it"), "{own}");
    assert!(
        !own.contains("action=") && !html.contains(Logout::PATH),
        "{own}"
    );
    assert!(others.contains(LogoutOthers::PATH), "{others}");
    assert!(others.contains("Log out on all other devices"), "{others}");
    assert!(others.contains("type=\"hidden\""), "{others}");
    assert!(others.contains("name=\"endpoint\""), "{others}");
    assert!(!html.contains(NOTICE));
    let after = send(
        &router,
        Call::get("/settings?notice=others_logged_out").session(&token),
    )
    .await;
    assert_eq!(after.status, StatusCode::OK);
    assert!(after.body.contains(NOTICE));
}

// ---- log out and this browser's push subscription (APP004-A4) ----------------------

/// APP004-A4: logging out removes the subscription with exactly the sent address and
/// no other, and ends only this session.
#[tokio::test]
async fn logout_removes_only_the_sent_push_subscription() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let other = new_session(&storage).await.token;
    subscribe_three(&storage).await;
    let body = format!("endpoint={}", enc(&push_endpoint(2)));
    let reply = send(&router, Call::post(Logout::PATH, body).session(&token)).await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.location());
    assert!(!is_logged_in(&storage, &token).await);
    assert!(is_logged_in(&storage, &other).await);
    assert_eq!(
        push_endpoints(&storage).await,
        [push_endpoint(1), push_endpoint(3)]
    );
}

/// APP004-A4: a missing, empty, unknown or malformed address (patterns, a prefix,
/// control characters, NUL, too long) removes no subscription, is not echoed, and
/// logging out still works.
#[tokio::test]
async fn logout_with_an_unknown_endpoint_removes_no_subscription() {
    let storage = Storage::in_memory();
    let (router, _) = owner(&storage).await;
    subscribe_three(&storage).await;
    let mut bodies = vec![String::new(), "endpoint=".to_owned()];
    bodies.extend(
        [
            "https://fcm.googleapis.com/fcm/send/EVIL".to_owned(),
            "https://fcm.googleapis.com/fcm/send/device".to_owned(),
            "https://fcm.googleapis.com/%".to_owned(),
            "' OR '1'='1' -- EVIL".to_owned(),
            format!("{}\r\nX-Evil: EVIL", push_endpoint(2)),
            format!("{}\0", push_endpoint(2)),
            format!("https://fcm.googleapis.com/{}", "x".repeat(8000)),
        ]
        .iter()
        .map(|e| format!("endpoint={}", enc(e))),
    );
    for body in bodies {
        let label: String = body.chars().take(80).collect();
        let token = new_session(&storage).await.token;
        let reply = send(&router, Call::post(Logout::PATH, body).session(&token)).await;
        assert!(
            redirects_to(&reply, "/login"),
            "{label}: {}",
            reply.location()
        );
        assert!(!reply.body.contains("EVIL"), "{label}");
        assert!(!format!("{:?}", reply.headers).contains("EVIL"), "{label}");
        assert!(!is_logged_in(&storage, &token).await, "{label}");
        assert_eq!(push_endpoints(&storage).await.len(), 3, "{label}");
    }
}

/// APP004-A4: without a valid session (no, unknown or expired cookie) a known address
/// removes nothing; the reply still goes to `/login`.
#[tokio::test]
async fn logout_without_a_valid_session_removes_no_subscription() {
    let storage = Storage::in_memory();
    let (router, expired) = owner(&storage).await;
    time_travel(&storage, 400 * DAY).await;
    subscribe_three(&storage).await;
    for cookie in [None, Some(session::new_token().unwrap()), Some(expired)] {
        let mut call = Call::post(Logout::PATH, format!("endpoint={}", enc(&push_endpoint(2))));
        if let Some(value) = &cookie {
            call = call.session(value);
        }
        let reply = send(&router, call).await;
        assert!(redirects_to(&reply, "/login"), "{}", reply.location());
        assert_eq!(push_endpoints(&storage).await.len(), 3);
    }
}

/// APP004-A2, A4: a logout with a foreign, `null` or missing `Origin` and a known
/// address removes neither the session nor the subscription.
#[tokio::test]
async fn logout_with_a_bad_origin_removes_no_subscription() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    subscribe_three(&storage).await;
    for origin in BAD_ORIGINS {
        let body = format!("endpoint={}", enc(&push_endpoint(2)));
        let call = Call::post(Logout::PATH, body)
            .session(&token)
            .origin(origin);
        let reply = send(&router, call).await;
        assert!(redirects_to(&reply, "/?error=origin"), "{origin:?}");
        assert!(is_logged_in(&storage, &token).await, "{origin:?}");
        assert_eq!(push_endpoints(&storage).await.len(), 3, "{origin:?}");
    }
}
