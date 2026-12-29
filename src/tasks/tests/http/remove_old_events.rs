//! HTTP tests for the "Old events" section of the settings (EV005): the page, escaping,
//! and `list_old_events` and `delete_old_events` through the real router (session,
//! Origin, wrong input). The rules are tested in `tests/remove_old_events.rs`, the
//! dialog in `scripts/browser-test.py`. The old events lie in 2020, so the real clock
//! does not matter.

use crate::auth::tests::data::{date_in, event_names, insert_tag};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    old_events::event,
    pages::{markup, tags},
    send,
    sub_tags::links,
};
use crate::tasks::event_api::{DeleteOldEvents, ListOldEvents};

/// The content of the "Old events" section.
async fn section(router: &axum::Router, token: &str) -> String {
    let r = send(router, Call::get("/settings").session(token)).await;
    assert_eq!(r.status, StatusCode::OK);
    let html = markup(&r.body);
    let (_, section) = html
        .split_once("<section aria-labelledby=\"old-events-heading\"")
        .expect("the section");
    section.split("</section>").next().unwrap().to_owned()
}

/// EV005: the section links each hidden event with its dates and has the button; without
/// hidden events it says so and has none.
#[tokio::test]
async fn the_section_lists_the_hidden_events() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "trip").await;
    let router = super::app(&storage);
    event(&router, &token, "Next", ("2090-01-01", "2090-01-05"), &tag).await;
    let empty = section(&router, &token).await;
    assert!(empty.contains("No old events are hidden."), "{empty}");
    assert!(!empty.contains("<button") && !empty.contains("<a "));
    let b = event(&router, &token, "B", ("2020-03-01", "2020-03-05"), &tag).await;
    let a = event(&router, &token, "A", ("2020-01-01", "2020-01-05"), &tag).await;
    let full = section(&router, &token).await;
    let want = [(&b, "B"), (&a, "A")].map(|(id, n)| (format!("/?view=event:{id}"), n.to_owned()));
    assert_eq!(links(&full), want, "oldest first");
    assert!(full.contains("2020-03-01 – 2020-03-05"), "{full}");
    assert!(full.contains(">Remove hidden events</button>"));
    assert!(!full.contains("No old events"));
}

/// EV005: the functions give and remove what the page shows; nothing is cached.
#[tokio::test]
async fn listing_and_removing_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "trip").await;
    let router = super::app(&storage);
    let past = event(&router, &token, "Past", ("2020-01-01", "2020-01-05"), &tag).await;
    let next = event(&router, &token, "Next", ("2090-01-01", "2090-01-05"), &tag).await;
    // Reading needs no `Origin`.
    let r = send(&router, api(ListOldEvents::PATH, "", &token).origin(None)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert!(
        r.body.contains(&past) && !r.body.contains(&next),
        "{}",
        r.body
    );
    for bad in [format!("{past} x"), format!("{past} event:{past}")] {
        let body = format!("events={}", enc(&bad));
        let r = send(&router, api(DeleteOldEvents::PATH, body, &token)).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|view_gone")
        );
    }
    let body = format!("events={}", enc(&format!("{past} {next}")));
    let r = send(&router, api(DeleteOldEvents::PATH, body, &token)).await;
    assert_eq!((r.status, r.body.as_str()), (StatusCode::OK, "1"));
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(event_names(&storage).await, ["Next"]);
}

/// EV005: the day is that of the browser's `tz` cookie, in the list and when removing.
/// Between the two zones used here it is never the same day.
#[tokio::test]
async fn the_zone_of_the_browser_decides() {
    let storage = Storage::in_memory();
    let (west, east) = ("Pacific/Pago_Pago", "Pacific/Kiritimati");
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "trip").await;
    let router = super::app(&storage);
    let day = date_in(west, 0);
    let handle = event(&router, &token, "Today", (&day, &day), &tag).await;
    for (zone, count) in [(west, "0"), (east, "1")] {
        let list = send(&router, api(ListOldEvents::PATH, "", &token).tz(zone)).await;
        assert_eq!(list.body.contains(&handle), count == "1", "{zone}");
        let body = format!("events={handle}");
        let r = send(&router, api(DeleteOldEvents::PATH, body, &token).tz(zone)).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::OK, count),
            "{zone}"
        );
    }
}

/// EV005-A2: another site's, a `null` or no `Origin` is 403 for removing; without a valid
/// session both functions are 401 and give no name. The event stays.
#[tokio::test]
async fn origin_and_session_are_needed() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "trip").await;
    let router = super::app(&storage);
    let past = event(
        &router,
        &token,
        "SECRET",
        ("2020-01-01", "2020-01-05"),
        &tag,
    )
    .await;
    let body = format!("events={past}");
    for origin in BAD_ORIGINS {
        let call = api(DeleteOldEvents::PATH, body.clone(), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::FORBIDDEN, "ServerError|origin"),
            "{origin:?}"
        );
    }
    for cookie in invalid_cookies(&storage).await {
        for (path, body) in [
            (DeleteOldEvents::PATH, body.as_str()),
            (ListOldEvents::PATH, ""),
        ] {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (StatusCode::UNAUTHORIZED, "ServerError|unauthenticated"),
                "{path} {cookie:?}"
            );
        }
    }
    // A link cannot remove anything either.
    let get = format!("{}?{body}", DeleteOldEvents::PATH);
    let r = send(&router, Call::get(&get).session(&token)).await;
    assert!(!r.status.is_success(), "GET: {}", r.status);
    assert_eq!(event_names(&storage).await, ["SECRET"]);
}

/// EV005-A4: hostile names are escaped text on the settings page.
#[tokio::test]
async fn hostile_names_are_escaped_in_the_section() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let tag = insert_tag(&storage, "trip").await;
    let router = super::app(&storage);
    for name in [
        "<img src=x onerror=alert(1)>",
        "\" onmouseover=alert(1) x=\"",
        "</ul></section><script>alert(1)</script>",
    ] {
        event(&router, &token, name, ("2020-01-01", "2020-01-05"), &tag).await;
    }
    let part = section(&router, &token).await;
    assert_eq!(links(&part).len(), 3);
    assert!(
        part.contains("&lt;img src=x onerror=alert(1)&gt;"),
        "{part}"
    );
    let r = send(&router, Call::get("/settings").session(&token)).await;
    let html = markup(&r.body);
    assert!(!html.contains("<img src=x") && !r.body.contains("<script>alert"));
    for t in tags(&html) {
        assert!(!t.contains("alert(1)"), "{t}");
    }
}
