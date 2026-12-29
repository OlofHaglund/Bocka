//! HTTP tests for editing an event (EV003): `get_event` and `update_event` through the
//! real router (session, Origin, status codes, headers), and the pane and the event's
//! page after an edit. The rules, dates and races are in `../edit_event.rs`. That "Edit"
//! is in the menu of custom views and events only, and what the dialog does with the
//! values, exists only in the browser (`scripts/browser-test.py`).

use crate::auth::tests::data::{NOW, UNKNOWN, add, create, due_of, tag_handle, world};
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
    api::EventDetail,
    book::create::NewTask,
    event_api::{GetEvent, UpdateEvent},
    recurrence::RecurFields,
};

/// The body of `update_event`.
fn body(event: &str, name: &str, dates: (&str, &str), tags: &str, pauses: &str) -> String {
    format!(
        "event={}&name={}&start_date={}&end_date={}&tags={}&pauses={}",
        enc(event),
        enc(name),
        enc(dates.0),
        enc(dates.1),
        enc(tags),
        enc(pauses)
    )
}

/// A valid period.
const DATES: (&str, &str) = ("2090-11-09", "2090-11-15");

/// A task due inside [`DATES`] that repeats three days after its check; returns its
/// handle. (Far ahead: the server functions use the real clock.)
async fn repeating(storage: &Storage, title: &str) -> String {
    let new = NewTask {
        title,
        due: "2090-11-10",
        recur: RecurFields {
            recur: "after_done",
            n: "3",
            unit: "day",
            ..Default::default()
        },
        ..Default::default()
    };
    create(storage, &new, NOW).await
}

/// The due date of a task.
async fn due(storage: &Storage, handle: &str) -> String {
    due_of(storage, handle).await.unwrap()
}

/// EV003: both functions answer with JSON that is `private, no-store`; `get_event`
/// needs no `Origin`; a save moves the paused task and shows the new name, dates and
/// tasks on the event's page; without the pause the task is back.
#[tokio::test]
async fn an_event_is_read_and_changed() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    tagged(&storage, "NEW-TAG-ROW", &["work"]).await;
    let tag = tag_handle(&storage, "work").await;
    let task = repeating(&storage, "trash").await;
    let event = direct_event(&storage, "Old name", 1).await;
    let router = super::app(&storage);
    let path = format!("/?view=event:{event}");
    let page = send(&router, Call::get(&path).session(&token)).await;
    assert!(!page.body.contains("NEW-TAG-ROW"));

    let change = body(&event, " New name ", DATES, &tag, &task);
    let r = send(&router, api(UpdateEvent::PATH, change, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(
        r.body,
        format!(
            "{{\"id\":\"{event}\",\"name\":\"New name\",\"start_date\":\"2090-11-09\",\
             \"end_date\":\"2090-11-15\",\"paused\":1}}"
        )
    );
    assert_eq!(due(&storage, &task).await, "2090-11-16");

    let mut read = api(GetEvent::PATH, format!("event={event}"), &token);
    read.origin = None;
    let r = send(&router, read).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let got: EventDetail = serde_json::from_str(&r.body).unwrap();
    assert_eq!((&got.id, got.name.as_str()), (&event, "New name"));
    assert_eq!((&*got.start_date, &*got.end_date), DATES);
    assert_eq!(got.tags[0].id, tag);
    assert_eq!((got.tags.len(), &got.pauses), (1, &vec![task.clone()]));

    let page = send(&router, Call::get(&path).session(&token)).await;
    let html = markup(&page.body);
    assert!(html.contains("NEW-TAG-ROW") && !html.contains("Old name"));
    assert!(pane(&html).contains("New name"), "{html}");
    assert!(html.contains("1 task paused"), "the event's header");

    let change = body(&event, "New name", DATES, &tag, "");
    let r = send(&router, api(UpdateEvent::PATH, change, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(due(&storage, &task).await, "2090-11-10");
}

/// EV003-A1: `update_event` with a foreign, `null` or missing `Origin` is 403, and a
/// GET is no call; nothing is changed.
#[tokio::test]
async fn a_bad_origin_changes_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = repeating(&storage, "trash").await;
    let event = direct_event(&storage, "Mine", 1).await;
    let tag = tag_handle(&storage, "tag1").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let change = body(&event, "Changed", DATES, &tag, &task);
    for origin in BAD_ORIGINS {
        let call = api(UpdateEvent::PATH, change.clone(), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    let path = format!("{}?{change}", UpdateEvent::PATH);
    let r = send(&router, Call::get(&path).session(&token)).await;
    assert!(!r.status.is_success(), "GET: {}", r.status);
    assert_eq!(world(&storage).await, before);
}

/// EV003-A1: without a valid session both functions answer 401 with only the code:
/// nothing is returned or changed.
#[tokio::test]
async fn without_a_session_nothing_is_read_or_changed() {
    let storage = Storage::in_memory();
    let event = direct_event(&storage, "TOPSECRET", 1).await;
    let tag = tag_handle(&storage, "tag1").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for cookie in invalid_cookies(&storage).await {
        for (path, body) in [
            (GetEvent::PATH, format!("event={event}")),
            (UpdateEvent::PATH, body(&event, "Changed", DATES, &tag, "")),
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

/// EV003-A3: a hostile name is returned by `get_event` as JSON data, and after a rename
/// it is escaped text on every page with the pane and in the event's header.
#[tokio::test]
async fn a_hostile_name_is_data_and_escaped() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let event = direct_event(&storage, "Harmless", 1).await;
    let tag = tag_handle(&storage, "tag1").await;
    let name = "\"><img src=x onerror=alert(1)>";
    let router = super::app(&storage);
    let change = body(&event, name, DATES, &tag, "");
    let r = send(&router, api(UpdateEvent::PATH, change, &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let read = api(GetEvent::PATH, format!("event={event}"), &token);
    let r = send(&router, read).await;
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    let got: EventDetail = serde_json::from_str(&r.body).unwrap();
    assert_eq!(got.name, name);
    let own = format!("/?view=event:{event}");
    for path in ["/", "/settings", "/templates", &own] {
        let page = send(&router, Call::get(path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(html.contains("&lt;img src=x"), "{path}");
        for t in tags(&html) {
            assert!(!t.contains("onerror"), "{path}: {t}");
        }
    }
}

/// EV003-A4: refusals are 400 or 404 with only the code, never the name, and change
/// nothing; what is not an event is 404 `view_gone` for both functions.
#[tokio::test]
async fn refusals_carry_only_a_code() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = repeating(&storage, "trash").await;
    let plain = add(&storage, "plain", None, None).await;
    let event = direct_event(&storage, "Mine", 1).await;
    direct_event(&storage, "Other", 2).await;
    let view = direct_view(&storage, "A view", 3).await;
    let tag = tag_handle(&storage, "tag1").await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let reversed = (DATES.1, DATES.0);
    let (bad, gone) = (StatusCode::BAD_REQUEST, StatusCode::NOT_FOUND);
    for (name, dates, tags, pauses, status, code) in [
        ("", DATES, &*tag, &*task, bad, "view_name_empty"),
        ("a\nb", DATES, &tag, &task, bad, "view_name_chars"),
        ("other", DATES, &tag, &task, bad, "view_name_taken"),
        ("A VIEW", DATES, &tag, &task, bad, "view_name_taken"),
        ("x", reversed, &tag, &task, bad, "date_order"),
        ("x", ("", DATES.1), &tag, &task, bad, "date_invalid"),
        ("x", DATES, "", &task, bad, "event_tags"),
        ("x", DATES, UNKNOWN, &task, gone, "tag_gone"),
        ("x", DATES, &tag, &plain, gone, "task_gone"),
    ] {
        let change = body(&event, name, dates, tags, pauses);
        let r = send(&router, api(UpdateEvent::PATH, change, &token)).await;
        assert_eq!(r.status, status, "{code}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"));
    }
    for handle in [&view, &tag, &task, UNKNOWN, "today", "", "x' OR 1=1 --"] {
        for (path, body) in [
            (GetEvent::PATH, format!("event={}", enc(handle))),
            (UpdateEvent::PATH, body(handle, "x", DATES, &tag, "")),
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
