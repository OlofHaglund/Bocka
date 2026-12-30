//! The settings page (`design/settings.md`), APP003 change password and APP004
//! logout.

use crate::storage::file::Storage;
use leptos::server_fn::ServerFn;

use super::*;
use crate::auth::{
    api::{ChangePassword, Login, Logout},
    session,
    tests::harness::{BAD_ORIGINS, Call, enc, new_session, redirects_to, send},
};

/// Another password for changes.
const OTHER: &str = "another staple horse 42";

/// The opening tag (up to `>`) that contains `needle`.
fn tag_with<'a>(html: &'a str, needle: &str) -> Option<&'a str> {
    let at = html.find(needle)?;
    let start = html[..at].rfind('<')?;
    let end = at + html[at..].find('>')?;
    Some(&html[start..=end])
}

/// The settings page of `token`.
async fn page(
    router: &axum::Router,
    token: &str,
    query: &str,
) -> crate::auth::tests::harness::Reply {
    send(
        router,
        Call::get(&format!("/settings{query}")).session(token),
    )
    .await
}

/// Eight sections in order, the gear link is current, the download link, the restore
/// form with its warning, headers `private, no-store`.
#[tokio::test]
async fn the_page_has_eight_sections_in_order() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let reply = page(&router, &token, "").await;
    assert_eq!(reply.status, 200);
    assert_eq!(
        reply
            .headers
            .get("cache-control")
            .unwrap()
            .to_str()
            .unwrap(),
        "private, no-store"
    );
    let html = &reply.body;
    let at = |needle: &str| {
        html.find(needle)
            .unwrap_or_else(|| panic!("{needle} missing"))
    };
    let order = [
        at(">Backup<"),
        at(">Restore<"),
        at(">Change password<"),
        at(">Notifications on this device<"),
        at(">Appearance<"),
        at(">Old events<"),
        at(">Log out<"),
        at(">About<"),
    ];
    assert!(order.windows(2).all(|w| w[0] < w[1]), "{order:?}");
    assert!(html.contains("Download all tasks, tags, views and events as a JSON file."));
    let download = tag_with(html, "href=\"/settings/backup.json\"").unwrap();
    assert!(download.contains("download"), "{download}");
    assert!(html.contains("Download backup"));
    assert!(
        html.contains("action=\"/settings/restore\""),
        "restore form"
    );
    assert!(html.contains("multipart/form-data"));
    let file = tag_with(html, "name=\"file\"").unwrap();
    assert!(
        file.contains("type=\"file\"") && file.contains(".json"),
        "{file}"
    );
    assert!(
        tag_with(html, "name=\"password\"")
            .unwrap()
            .contains("type=\"password\"")
    );
    assert!(html.contains(
        "Restoring replaces all tasks, tags, views and events with the ones in the file. This cannot be undone."
    ));
    assert!(html.contains("Log out on this device."));
    // The change-password form is on the page.
    for name in ["current", "repeat"] {
        assert!(html.contains(&format!("name=\"{name}\"")), "{name}");
    }
    assert!(html.contains(ChangePassword::PATH));
}

/// The gear link `href="/settings"` carries `aria-current="page"` on the settings
/// page and not on `/`.
#[tokio::test]
async fn the_gear_link_is_current_only_on_settings() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let settings = page(&router, &token, "").await.body;
    let gear = tag_with(&settings, "href=\"/settings\"").expect("gear link");
    assert!(gear.contains("aria-current=\"page\""), "{gear}");
    assert!(gear.contains("aria-label=\"Settings\""), "{gear}");
    assert_eq!(
        settings.matches("aria-current").count(),
        1,
        "only the gear is current"
    );
    let home = send(&router, Call::get("/").session(&token)).await.body;
    let gear = tag_with(&home, "href=\"/settings\"").expect("gear link on /");
    assert!(!gear.contains("aria-current"), "{gear}");
}

/// Logged out, `/settings` and `/password` go to `/login`; before setup to `/setup`;
/// with a session `/password` goes to `/settings`.
#[tokio::test]
async fn access_and_the_password_redirect() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let no = send(&router, Call::get("/settings")).await;
    assert!(redirects_to(&no, "/login"), "{}", no.location());
    let no = send(&router, Call::get("/password")).await;
    assert!(redirects_to(&no, "/login"), "{}", no.location());
    let yes = send(&router, Call::get("/password").session(&token)).await;
    assert!(redirects_to(&yes, "/settings"), "{}", yes.location());
}

/// Before setup the page goes to `/setup`.
#[tokio::test]
async fn before_setup_settings_goes_to_setup() {
    let storage = Storage::in_memory();
    let router = crate::auth::tests::harness::app(&storage);
    let reply = send(&router, Call::get("/settings")).await;
    assert!(redirects_to(&reply, "/setup"), "{}", reply.location());
    let reply = send(&router, Call::get("/settings/backup.json")).await;
    assert!(
        reply.status == 401 || redirects_to(&reply, "/setup"),
        "{}",
        reply.status
    );
    assert!(reply.body.is_empty());
}

/// Banners: the restored counts (digits only), an unknown or hostile query is not
/// echoed.
#[tokio::test]
async fn banners_show_counts_and_never_echo_text() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let ok = page(
        &router,
        &token,
        "?notice=restored&tasks=120&tags=14&views=3&events=1",
    )
    .await;
    assert!(
        ok.body
            .contains("Backup restored: 120 tasks, 14 tags, 3 views, 1 event."),
        "{}",
        ok.body
    );
    let one = page(
        &router,
        &token,
        "?notice=restored&tasks=1&tags=1&views=1&events=0",
    )
    .await;
    assert!(
        one.body
            .contains("Backup restored: 1 task, 1 tag, 1 view, 0 events.")
    );
    let hostile = [
        "?notice=restored&tasks=%3Cscript%3Ealert(1)%3C/script%3E&tags=%22%3E%3Cimg%20src=x%3E&views=1e3&events=-5",
        "?notice=restored&tasks=1234567&tags=99999999999999999999&views=%20&events=",
        "?notice=%3Cscript%3Ealert(1)%3C/script%3E",
        "?error=%3Cscript%3Ealert(1)%3C/script%3E",
        "?error=x%22%20onmouseover=%22alert(1)",
    ];
    for query in hostile {
        let reply = page(&router, &token, query).await;
        assert_eq!(reply.status, 200, "{query}");
        for bad in [
            "alert(1)",
            "<img src=x",
            "onmouseover",
            "99999999999999999999",
            "1234567",
        ] {
            assert!(!reply.body.contains(bad), "{query}: echoed {bad}");
        }
    }
    let zero = page(
        &router,
        &token,
        "?notice=restored&tasks=%3Cscript%3E&tags=1234567&views=1e3&events=-5",
    )
    .await;
    assert!(
        zero.body
            .contains("Backup restored: 0 tasks, 0 tags, 0 views, 0 events."),
        "{}",
        zero.body
    );
    // Errors are shown through the known codes.
    for (code, text) in [
        ("backup_large", "8 MiB"),
        ("backup_version", "newer version"),
        ("current_wrong", "Current password is wrong"),
    ] {
        let reply = page(&router, &token, &format!("?error={code}")).await;
        assert!(reply.body.contains(text), "{code}");
    }
    let changed = page(&router, &token, "?notice=password_changed").await;
    assert!(changed.body.contains("Password changed."));
}

/// APP003: a change through the settings page: redirect with the notice, a new
/// session, the old ones dead, the old password gone; restore needs the new one.
#[tokio::test]
async fn change_password_from_settings() {
    let storage = Storage::in_memory();
    let (router, old) = owner(&storage).await;
    let body = format!(
        "username=owner&current={}&password={}&repeat={}",
        enc(PASSWORD),
        enc(OTHER),
        enc(OTHER)
    );
    let reply = send(
        &router,
        Call::post(ChangePassword::PATH, body).session(&old),
    )
    .await;
    assert!(
        redirects_to(&reply, "/settings?notice=password_changed"),
        "{}",
        reply.location()
    );
    let new = reply.session_token().expect("new session");
    assert_eq!(
        page(&router, &new, "?notice=password_changed").await.status,
        200
    );
    assert!(redirects_to(&page(&router, &old, "").await, "/login"));
    let mut r = Restore::new(&new, bytes(&small()));
    assert_eq!(error_code(&restore(&router, r).await), "current_wrong");
    r = Restore::new(&new, bytes(&small()));
    r.password = Some(OTHER);
    assert!(
        restore(&router, r)
            .await
            .location()
            .starts_with("/settings?notice=restored")
    );
    let login = send(
        &router,
        Call::post(
            Login::PATH,
            format!("username=owner&password={}", enc(OTHER)),
        ),
    )
    .await;
    assert!(redirects_to(&login, "/"));
}

/// APP003-A2: a failed change redirects with a code only; the typed passwords are
/// in neither the URL nor the page, the password inputs have no value.
#[tokio::test]
async fn failed_change_leaks_no_password() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let hash = password_hash(&storage).await;
    let cases = [
        (WRONG, OTHER, OTHER, "current_wrong"),
        (PASSWORD, "tinypw1", "tinypw1", "pw_short"),
        (PASSWORD, OTHER, "different repeat 123", "mismatch"),
    ];
    for (current, new, repeat, code) in cases {
        let body = format!(
            "username=owner&current={}&password={}&repeat={}",
            enc(current),
            enc(new),
            enc(repeat)
        );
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
        let shown = page(&router, &token, &format!("?error={code}")).await;
        for secret in [current, new, repeat] {
            assert!(!reply.location().contains(secret));
            assert!(!shown.body.contains(secret), "{secret} on the page");
        }
        let mut rest = shown.body.as_str();
        while let Some(tag) = tag_with(rest, "type=\"password\"") {
            assert!(!tag.contains("value="), "{tag}");
            let end = rest.find(tag).unwrap() + tag.len();
            rest = &rest[end..];
        }
    }
    assert_eq!(hash, password_hash(&storage).await);
}

/// APP003 (AU007 still holds): without a session nothing changes; bad Origins are
/// refused; wrong current passwords are counted and throttle.
#[tokio::test]
async fn change_password_checks_still_hold() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let body = format!(
        "username=owner&current={}&password={}&repeat={}",
        enc(PASSWORD),
        enc(OTHER),
        enc(OTHER)
    );
    let anon = send(&router, Call::post(ChangePassword::PATH, body.clone())).await;
    assert!(redirects_to(&anon, "/login"));
    for origin in BAD_ORIGINS {
        let reply = send(
            &router,
            Call::post(ChangePassword::PATH, body.clone())
                .session(&token)
                .origin(origin),
        )
        .await;
        assert!(
            redirects_to(&reply, "/settings?error=origin"),
            "{origin:?}: {}",
            reply.location()
        );
    }
    assert_eq!(failures(&storage).await, 0);
    let wrong = format!(
        "username=owner&current={}&password={}&repeat={}",
        enc(WRONG),
        enc(OTHER),
        enc(OTHER)
    );
    for _ in 0..10 {
        send(
            &router,
            Call::post(ChangePassword::PATH, wrong.clone()).session(&token),
        )
        .await;
    }
    let reply = send(
        &router,
        Call::post(ChangePassword::PATH, body).session(&token),
    )
    .await;
    assert!(
        redirects_to(&reply, "/settings?error=throttled"),
        "{}",
        reply.location()
    );
    assert!(
        session::authenticate(&storage, &token)
            .await
            .unwrap()
            .is_some()
    );
}

/// APP004: the page has a "Log out" button posting to `logout`; pressing it ends only
/// this session, the old cookie is unauthenticated everywhere and `/` goes to
/// `/login`; other sessions keep working.
#[tokio::test]
async fn logout_ends_only_this_session() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let other = new_session(&storage).await.token;
    let html = page(&router, &token, "").await.body;
    let form = html.find(Logout::PATH).expect("logout form action");
    let button = html[form..]
        .find("Log out")
        .expect("Log out button after the action");
    assert!(button < 600, "button belongs to the form");
    let reply = send(&router, Call::post(Logout::PATH, "").session(&token)).await;
    assert!(redirects_to(&reply, "/login"), "{}", reply.location());
    let cleared = reply
        .set_cookies()
        .into_iter()
        .find(|c| c.starts_with("session=;"))
        .expect("cleared");
    assert!(cleared.contains("Max-Age=0"), "{cleared}");
    for path in ["/", "/settings"] {
        let replay = send(&router, Call::get(path).session(&token)).await;
        assert!(redirects_to(&replay, "/login"), "{path}");
    }
    assert_eq!(download(&router, Some(&token)).await.status, 401);
    let mut r = Restore::new(&token, bytes(&small()));
    r.password = Some(PASSWORD);
    assert_eq!(restore(&router, r).await.location(), "/login");
    assert_eq!(page(&router, &other, "").await.status, 200);
    assert_eq!(download(&router, Some(&other)).await.status, 200);
}

/// APP004-A2: a logout with a foreign, `null` or missing Origin ends nothing.
#[tokio::test]
async fn logout_with_a_bad_origin_ends_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    for origin in BAD_ORIGINS {
        send(
            &router,
            Call::post(Logout::PATH, "").session(&token).origin(origin),
        )
        .await;
        assert!(
            session::authenticate(&storage, &token)
                .await
                .unwrap()
                .is_some(),
            "{origin:?}"
        );
        assert_eq!(page(&router, &token, "").await.status, 200, "{origin:?}");
    }
}
