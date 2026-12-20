//! HTTP tests for hiding old events (EV004): the pane of every page, opening and creating
//! an event that is over, the task detail's phase selects and the backup. The rules
//! are tested in `tests/old_events.rs`. The old events lie in 2020, so the real clock
//! does not matter.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    Call, api, enc, login,
    pages::markup,
    send,
    sub_tags::{links, pane},
};
use crate::tasks::{
    api::GetTaskDetail,
    event_api::CreateEvent,
    tests::{add, insert_tag, link},
};

/// Creates an event over HTTP, as the dialog does; returns its handle.
pub(super) async fn event(
    router: &axum::Router,
    token: &str,
    name: &str,
    (start, end): (&str, &str),
    tag: &str,
) -> String {
    let body = format!(
        "name={}&start_date={start}&end_date={end}&tags={tag}&pauses=",
        enc(name)
    );
    let r = send(router, api(CreateEvent::PATH, body, token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let made: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    made["id"].as_str().unwrap().to_owned()
}

/// The addresses of the event links in the pane of the page at `path`.
async fn pane_events(router: &axum::Router, token: &str, path: &str) -> Vec<String> {
    let r = send(router, Call::get(path).session(token)).await;
    assert_eq!(r.status, StatusCode::OK, "{path}");
    // `/settings` and `/templates` stream the filled pane after a fallback `<nav>`.
    let html = markup(&r.body);
    let last = html.rfind("class=\"left-pane\"").expect("pane");
    links(pane(&html[last..]))
        .into_iter()
        .map(|(href, _)| href)
        .filter(|href| href.starts_with("/?view=event:"))
        .collect()
}

/// EV004: an event made in the past opens and is in the pane while it is open; no other
/// page lists it. An event ahead is listed everywhere.
#[sqlx::test]
async fn a_past_event_is_only_in_the_pane_of_its_own_page(pool: PgPool) {
    let token = login(&pool).await;
    let (_, tag) = insert_tag(&pool, "trip").await;
    let router = super::app(&pool);
    let past = event(&router, &token, "Past", ("2020-01-01", "2020-01-05"), &tag).await;
    let next = event(&router, &token, "Next", ("2090-01-01", "2090-01-05"), &tag).await;
    let link_to = |handle: &str| format!("/?view=event:{handle}");
    for path in ["/", "/?view=all", "/settings", "/templates"] {
        let shown = pane_events(&router, &token, path).await;
        assert_eq!(shown, [link_to(&next)], "{path}");
    }
    let shown = pane_events(&router, &token, &link_to(&past)).await;
    assert_eq!(shown, [link_to(&past), link_to(&next)]);
    let r = send(&router, Call::get(&link_to(&past)).session(&token)).await;
    assert!(markup(&r.body).contains("<h2>Past</h2>"));
    // An open task of its own brings it back on every page.
    let (other, other_tag) = insert_tag(&pool, "other").await;
    let left = event(
        &router,
        &token,
        "Left",
        ("2020-01-01", "2020-01-05"),
        &other_tag,
    )
    .await;
    let (task, _) = add(&pool, "Pay", None, None).await;
    link(&pool, task, other).await;
    for path in ["/", "/settings", "/templates"] {
        let shown = pane_events(&router, &token, path).await;
        assert_eq!(shown, [link_to(&next), link_to(&left)], "{path}");
    }
}

/// EV004: the detail of a task still has the phase of every event it is part of, hidden
/// ones included, and the backup has the hidden event.
#[sqlx::test]
async fn hidden_events_are_in_the_detail_and_the_backup(pool: PgPool) {
    let token = login(&pool).await;
    let (id, tag) = insert_tag(&pool, "trip").await;
    let (task, handle) = add(&pool, "Pack", None, None).await;
    link(&pool, task, id).await;
    let router = super::app(&pool);
    let past = event(&router, &token, "Past", ("2020-01-01", "2020-01-05"), &tag).await;
    let next = event(&router, &token, "Next", ("2090-01-01", "2090-01-05"), &tag).await;
    assert_eq!(
        pane_events(&router, &token, "/").await,
        [format!("/?view=event:{next}")]
    );
    let mut call = api(GetTaskDetail::PATH, format!("task={handle}"), &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(
        r.body.contains(&past) && r.body.contains(&next),
        "{}",
        r.body
    );
    let backup = send(&router, Call::get("/settings/backup.json").session(&token)).await;
    assert!(backup.body.contains(&past), "{}", backup.body);
}
