//! HTTP tests for editing a custom view (VL005): `get_view` and `update_view` through
//! the real router (session, Origin, status codes, headers), and the pane and the
//! view's page after an edit. The rules and races are in `../edit_view.rs`.
//! That "Edit" is in the menu of custom views only, and what the dialog does with the
//! values, exists only in the browser (`scripts/browser-test.py`).

use crate::auth::tests::data::{UNKNOWN, add, tag_handle, world};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api,
    delete::{direct_event, direct_view},
    enc, invalid_cookies, login,
    pages::{markup, tags},
    send,
    sub_tags::{pane, tagged},
};
use crate::tasks::{
    api::ViewDetail,
    view_api::{GetView, UpdateView},
};

/// The body of `update_view` for the view `view`: match any, the tags, a due-from date.
fn body(view: &str, name: &str, tags: &str, due_from: &str) -> String {
    format!(
        "view={}&name={}&match_mode=any&tags={}&start_from=&start_to=&due_from={}&due_to=&window_basis=&window_days=",
        enc(view),
        enc(name),
        enc(tags),
        enc(due_from)
    )
}

/// VL005: both functions answer with JSON that is `private, no-store`; `get_view`
/// needs no `Origin`; after the save the view's link shows the new name and tasks.
#[tokio::test]
async fn a_view_is_read_and_changed() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "TAGGED-ROW", &["work"]).await;
    add(&storage, "DATED-ROW", Some("2026-03-01"), None).await;
    let tag = tag_handle(&storage, "work").await;
    let view = direct_view(&storage, "Old name", 1).await;
    let router = super::app(&storage);
    let path = format!("/?view=custom:{view}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert!(page.body.contains("DATED-ROW") && !page.body.contains("TAGGED-ROW"));

    let mut read = api(GetView::PATH, format!("view={view}"), &token);
    read.origin = None;
    let r = send(&router, read).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let got: ViewDetail = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        (got.id.as_str(), got.name.as_str(), got.due_from.as_str()),
        (view.as_str(), "Old name", "2026-01-01")
    );

    let change = body(&view, " New name ", &tag, "");
    let r = send(&router, api(UpdateView::PATH, change, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        r.body,
        format!("{{\"id\":\"{view}\",\"name\":\"New name\"}}")
    );
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert!(page.body.contains("TAGGED-ROW") && !page.body.contains("DATED-ROW"));
    let html = markup(&page.body);
    // `<!>` is Leptos' placeholder for the dates that only an event has.
    let pane = pane(&html).replace("<!>", "");
    assert!(pane.contains(">New name</span></a>"), "{pane}");
    assert!(!html.contains("Old name"));
}

/// VL005-A1: `update_view` with a foreign, `null` or missing `Origin` is 403, and a GET
/// is no call; nothing is changed.
#[tokio::test]
async fn a_bad_origin_changes_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let view = direct_view(&storage, "Mine", 1).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let change = body(&view, "Changed", "", "2026-05-05");
    for origin in BAD_ORIGINS {
        let call = api(UpdateView::PATH, change.clone(), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    let path = format!("{}?{change}", UpdateView::PATH);
    let r = send(&router, Call::get(&path).session(&token)).await;
    assert!(!r.status.is_success(), "GET: {}", r.status);
    assert_eq!(world(&storage).await, before);
}

/// VL005-A1: without a valid session both functions answer 401 with only the code:
/// nothing is returned or changed.
#[tokio::test]
async fn without_a_session_nothing_is_read_or_changed() {
    let storage = Storage::in_memory();
    let view = direct_view(&storage, "TOPSECRET", 1).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for cookie in invalid_cookies(&storage).await {
        for (path, body) in [
            (GetView::PATH, format!("view={view}")),
            (UpdateView::PATH, body(&view, "Changed", "", "2026-05-05")),
        ] {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{path} {cookie:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// VL005-A2: a hostile name is returned by `get_view` as JSON data, and after a rename
/// it is escaped text on every page with the pane.
#[tokio::test]
async fn a_hostile_name_is_data_and_escaped() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let view = direct_view(&storage, "Harmless", 1).await;
    let name = "\"><img src=x onerror=alert(1)>";
    let router = super::app(&storage);
    let change = body(&view, name, "", "2026-05-05");
    let r = send(&router, api(UpdateView::PATH, change, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let r = send(&router, api(GetView::PATH, format!("view={view}"), &token)).await;
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let got: ViewDetail = serde_json::from_str(&r.body).unwrap();
    assert_eq!(got.name, name);
    for path in ["/", "/settings", "/templates"] {
        let page = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(html.contains("&lt;img src=x"), "{path}");
        for t in tags(&html) {
            assert!(!t.contains("onerror"), "{path}: {t}");
        }
    }
}

/// VL005-A3: refusals are 400 or 404 with only the code, never the name, and change
/// nothing; what is not a custom view is 404 `view_gone` for both functions.
#[tokio::test]
async fn refusals_carry_only_a_code() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = tagged(&storage, "row", &["sometag"]).await;
    let tag = tag_handle(&storage, "sometag").await;
    let view = direct_view(&storage, "Mine", 1).await;
    direct_view(&storage, "Other", 2).await;
    let event = direct_event(&storage, "Trip", 3).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let date = "2026-05-05";
    let (bad, gone) = (StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND);
    for (change, status, code) in [
        (body(&view, "x", "", ""), bad, "view_empty"),
        (body(&view, "", "", date), bad, "view_name_empty"),
        (body(&view, "a\nb", "", date), bad, "view_name_chars"),
        (body(&view, "other", "", date), bad, "view_name_taken"),
        (body(&view, "TRIP", "", date), bad, "view_name_taken"),
        (body(&view, "x", "", "2026-02-30"), bad, "date_invalid"),
        (body(&view, "x", UNKNOWN, date), gone, "tag_gone"),
    ] {
        let r = send(&router, api(UpdateView::PATH, change, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    for handle in [&event, &tag, &task, UNKNOWN, "today", "", "x' OR 1=1 --"] {
        for (path, body) in [
            (GetView::PATH, format!("view={}", enc(handle))),
            (UpdateView::PATH, body(handle, "x", "", date)),
        ] {
            let r = send(&router, api(path, body, &token)).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (gone, "ServerError|view_gone"),
                "{path} {handle}"
            );
        }
    }
    assert_eq!(world(&storage).await, before);
}
