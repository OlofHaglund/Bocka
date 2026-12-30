//! HTTP tests for deleting (TK007, VL003): `delete_task`, `undo_delete_task`,
//! `delete_view` and `delete_event` through the real router (session, Origin,
//! status codes) and the markup of the left pane and the task rows (context-menu
//! hooks, escaping). The rules of the data are in `tests/delete.rs`.

use crate::auth::tests::data::{
    NOW, UNKNOWN, add, count, create_event, create_view, date_in, insert_tag, link, task_called,
};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, BODY_LIMIT, Call, MALFORMED, api, enc, invalid_cookies, login,
    pages::{attr, markup, stable_markup, tags},
    send, world,
};
use crate::tasks::{
    custom_views::ViewForm,
    delete_api::{DeleteEvent, DeleteTask, DeleteView, UndoDeleteTask},
    event_api::DeleteOldEvents,
    events::EventForm,
};

/// `delete_task` call body.
fn task_body(handle: &str) -> String {
    format!("task={}", enc(handle))
}

/// A view made directly; returns its handle.
pub(super) async fn direct_view(storage: &Storage, name: &str, k: i64) -> String {
    let form = ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(storage, &form, NOW + k * 100).await
}

/// An event made directly (with a fresh tag named after it); returns its handle. It lies
/// far ahead, so the pane never hides it as an old one (EV004).
pub(super) async fn direct_event(storage: &Storage, name: &str, k: i64) -> String {
    let tag = insert_tag(storage, &format!("tag{k}")).await;
    let form = EventForm {
        name,
        start: "2090-12-01",
        end: "2090-12-05",
        tags: &tag,
        pauses: "",
    };
    create_event(storage, &form, NOW + k * 100).await
}

/// The token inside the JSON string answer of `delete_task`.
fn token_of(body: &str) -> String {
    body.trim().trim_matches('"').to_owned()
}

/// TK007: `delete_task` answers with a token (JSON string, `private, no-store`),
/// removes the task; `undo_delete_task` brings it back with the same handle; a
/// second undo is 404 `undo_gone`; a second delete is 404 `task_gone`.
#[tokio::test]
async fn delete_and_undo_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let handle = add(&storage, "precious", Some("2026-11-09"), None).await;
    let router = super::app(&storage);
    let r = send(&router, api(DeleteTask::PATH, task_body(&handle), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let undo = token_of(&r.body);
    assert_eq!(undo.len(), 36, "{}", r.body);
    assert!(!r.body.contains(&handle));
    assert_eq!(count(&storage).await, 0);
    let again = send(&router, api(DeleteTask::PATH, task_body(&handle), &token)).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
    assert_eq!(again.body, "ServerError|task_gone");

    let r = send(
        &router,
        api(
            UndoDeleteTask::PATH,
            format!("token={}", enc(&undo)),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let (back, _) = task_called(&storage, "precious").await;
    assert_eq!(back, handle);
    let twice = send(
        &router,
        api(
            UndoDeleteTask::PATH,
            format!("token={}", enc(&undo)),
            &token,
        ),
    )
    .await;
    assert_eq!(twice.status, StatusCode::NOT_FOUND);
    assert_eq!(twice.body, "ServerError|undo_gone");
    assert_eq!(count(&storage).await, 1);
}

/// TK007-A5: malformed and unknown handles and tokens are 404 with the same
/// code, never a 500, and nothing is written.
#[tokio::test]
async fn malformed_handles_and_tokens_answer_404() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "keep", None, None).await;
    let router = super::app(&storage);
    let before = world(&storage).await;
    let long = "A".repeat(10_000);
    let junk = [
        "",
        "1",
        "null",
        "' OR 1=1 --",
        "%",
        "*",
        "../../etc/passwd",
        UNKNOWN,
        "00000000000040008000000000000000",
        &long,
    ];
    for h in junk {
        let r = send(&router, api(DeleteTask::PATH, task_body(h), &token)).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|task_gone"),
            "{:.20}",
            h
        );
        let r = send(
            &router,
            api(UndoDeleteTask::PATH, format!("token={}", enc(h)), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|undo_gone"),
            "{:.20}",
            h
        );
    }
    assert_eq!(world(&storage).await, before);
}

/// TK007-A5: a missing field or a body over the limit sent to the delete functions
/// is a 400 with the fixed text, and writes nothing.
#[tokio::test]
async fn malformed_bodies_are_not_a_server_error() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    add(&storage, "keep", None, None).await;
    let router = super::app(&storage);
    let before = world(&storage).await;
    let big = "A".repeat(BODY_LIMIT + 1);
    for body in [String::new(), "other=1".to_owned(), format!("x={big}")] {
        for path in [
            DeleteTask::PATH,
            UndoDeleteTask::PATH,
            DeleteView::PATH,
            DeleteEvent::PATH,
            DeleteOldEvents::PATH,
        ] {
            let r = send(&router, api(path, body.clone(), &token)).await;
            assert_eq!(r.status, StatusCode::BAD_REQUEST, "{path} {body:.10}");
            assert_eq!(r.body, MALFORMED, "{path} {body:.10}");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// TK007-A1, VL003-A1: a foreign, `null` or missing `Origin` on any of the
/// delete functions is 403 `origin`, and nothing is deleted or restored (an undo
/// token stays valid).
#[tokio::test]
async fn a_bad_origin_deletes_and_restores_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let handle = add(&storage, "task", None, None).await;
    let gone = add(&storage, "deleted", None, None).await;
    let view = direct_view(&storage, "V", 1).await;
    let event = direct_event(&storage, "E", 2).await;
    let router = super::app(&storage);
    let undo = token_of(
        &send(&router, api(DeleteTask::PATH, task_body(&gone), &token))
            .await
            .body,
    );
    let before = world(&storage).await;
    let calls = [
        (DeleteTask::PATH, task_body(&handle)),
        (UndoDeleteTask::PATH, format!("token={undo}")),
        (DeleteView::PATH, format!("view={view}")),
        (DeleteEvent::PATH, format!("event={event}")),
        (DeleteOldEvents::PATH, format!("events={event}")),
    ];
    for origin in BAD_ORIGINS {
        for (path, body) in &calls {
            let r = send(&router, api(path, body.clone(), &token).origin(origin)).await;
            assert_eq!(
                r.status,
                StatusCode::FORBIDDEN,
                "{path} {origin:?}: {}",
                r.body
            );
            assert_eq!(r.body, "ServerError|origin", "{path} {origin:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
    // The token was not consumed.
    let ok = send(
        &router,
        api(UndoDeleteTask::PATH, format!("token={undo}"), &token),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK);
}

/// TK007-A1, VL003-A1: without a valid session they all answer 401 and write nothing.
#[tokio::test]
async fn without_a_session_nothing_is_deleted_or_restored() {
    let storage = Storage::in_memory();
    let owner = login(&storage).await;
    let handle = add(&storage, "task", None, None).await;
    let gone = add(&storage, "deleted", None, None).await;
    let view = direct_view(&storage, "V", 1).await;
    let event = direct_event(&storage, "E", 2).await;
    let router = super::app(&storage);
    let undo = token_of(
        &send(&router, api(DeleteTask::PATH, task_body(&gone), &owner))
            .await
            .body,
    );
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    for cookie in cookies {
        for (path, body) in [
            (DeleteTask::PATH, task_body(&handle)),
            (UndoDeleteTask::PATH, format!("token={undo}")),
            (DeleteView::PATH, format!("view={view}")),
            (DeleteEvent::PATH, format!("event={event}")),
            (DeleteOldEvents::PATH, format!("events={event}")),
        ] {
            let mut call = Call::post(path, body).json();
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// VL003-A2: over HTTP every wrong kind of handle is 404 `view_gone` for
/// `delete_view` and `delete_event`, and nothing is deleted.
#[tokio::test]
async fn wrong_handles_over_http_are_view_gone() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "task", None, None).await;
    let tag = insert_tag(&storage, "tagx").await;
    link(&storage, &task, &tag).await;
    let view = direct_view(&storage, "V", 1).await;
    let event = direct_event(&storage, "E", 2).await;
    let router = super::app(&storage);
    let before = world(&storage).await;
    let common = [
        "today".to_owned(),
        "tomorrow".to_owned(),
        "all".to_owned(),
        format!("tag:{tag}"),
        tag.clone(),
        task.clone(),
        UNKNOWN.to_owned(),
        String::new(),
        "' OR 1=1 --".to_owned(),
        "%".to_owned(),
        "*".to_owned(),
        "A".repeat(10_000),
    ];
    for h in common.iter().chain([&event, &format!("event:{event}")]) {
        let r = send(
            &router,
            api(DeleteView::PATH, format!("view={}", enc(h)), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|view_gone"),
            "view {:.20}",
            h
        );
    }
    for h in common.iter().chain([&view, &format!("custom:{view}")]) {
        let r = send(
            &router,
            api(DeleteEvent::PATH, format!("event={}", enc(h)), &token),
        )
        .await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::NOT_FOUND, "ServerError|view_gone"),
            "event {:.20}",
            h
        );
    }
    assert_eq!(world(&storage).await, before);
}

/// VL003: deleting a view and an event over HTTP removes them; their URLs then show
/// Today exactly like an unknown view, and the pane no longer lists them.
#[tokio::test]
async fn deleted_view_and_event_urls_show_today_and_leave_the_pane() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let today = date_in("UTC", 0);
    add(&storage, "TODAY-ROW", Some(&today), None).await;
    let view = direct_view(&storage, "Doomed view", 1).await;
    let event = direct_event(&storage, "Doomed event", 2).await;
    let router = super::app(&storage);
    let get = |path: String| {
        let (router, token) = (router.clone(), token.clone());
        async move { send(&router, Call::get(&path).session(&token)).await }
    };
    let before = get(format!("/?view=custom:{view}")).await;
    assert!(before.body.contains("Doomed view"));
    for (path, body) in [
        (DeleteView::PATH, format!("view={view}")),
        (DeleteEvent::PATH, format!("event={event}")),
    ] {
        let r = send(&router, api(path, body, &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
    }
    let reference = stable_markup(&get("/?view=zzz".into()).await.body);
    assert!(reference.contains("TODAY-ROW"));
    for path in [
        format!("/?view=custom:{view}"),
        format!("/?view=event:{event}"),
    ] {
        let r = get(path.clone()).await;
        assert_eq!(r.status, StatusCode::OK, "{path}");
        let body = stable_markup(&r.body);
        assert!(!body.contains("Doomed"), "{path}");
        assert_eq!(body, reference, "{path}");
    }
}

/// The `<nav>` of a page.
fn nav(html: &str) -> &str {
    html.split("<nav")
        .nth(1)
        .unwrap()
        .split("</nav>")
        .next()
        .unwrap()
}

/// Number of `<li` tags in `html` that carry `data-menu`.
fn menu_items(html: &str) -> usize {
    tags(html)
        .into_iter()
        .filter(|t| t.starts_with("li ") && t.contains("data-menu"))
        .count()
}

/// VL003, VL004, TK007: only custom views, events, tags and task rows carry the
/// context-menu hook (`data-menu`); the default views and the buttons do not. Checked on `/`
/// and `/settings`.
#[tokio::test]
async fn only_views_events_tags_and_task_rows_have_the_menu_hook() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let page = |path: &'static str| {
        let (router, token) = (router.clone(), token.clone());
        async move { markup(&send(&router, Call::get(path).session(&token)).await.body) }
    };
    // Nothing custom: no hook in the pane.
    let html = page("/").await;
    assert_eq!(menu_items(nav(&html)), 0);
    let tid = add(&storage, "row one", None, None).await;
    add(&storage, "row two", None, None).await;
    add(&storage, "row three", None, None).await;
    let tag_id = insert_tag(&storage, "sometag").await;
    link(&storage, tid, tag_id).await;
    direct_view(&storage, "Custom one", 1).await;
    direct_event(&storage, "Event one", 2).await;
    let html = page("/?view=all").await;
    let pane = nav(&html);
    // The view, the event and two tags (the event has its own).
    assert_eq!(menu_items(pane), 4, "{pane}");
    let after_pane = html.split("</nav>").nth(1).unwrap();
    assert_eq!(menu_items(after_pane), 3, "one per task row");
    // Each hooked pane item is a custom view, event or tag link, never a default.
    for chunk in pane.split("<li").skip(1) {
        let hooked = chunk.starts_with(" data-menu");
        let href = attr(tags(chunk).first().copied().unwrap_or(""), "href").unwrap_or("");
        let custom = ["custom:", "event:", "tag:"]
            .iter()
            .any(|kind| href.starts_with(&format!("/?view={kind}")));
        assert_eq!(hooked, custom, "{href}");
    }
    let settings = page("/settings").await;
    assert_eq!(menu_items(nav(&settings)), 4);
}

/// VL003-A3: a hostile view or event name is escaped in the pane markup, in the
/// header and in no attribute.
#[tokio::test]
async fn hostile_names_are_escaped_in_the_menu_markup() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let names = [
        "<img src=x onerror=alert(1)>",
        "\" onmouseover=alert(1) x=\"",
        "<script>alert(2)</script>",
    ];
    let mut paths = vec!["/".to_owned(), "/settings".to_owned()];
    for (i, name) in names.iter().enumerate() {
        let v = direct_view(&storage, &format!("{name}v"), i as i64).await;
        let e = direct_event(&storage, &format!("{name}e"), 10 + i as i64).await;
        paths.push(format!("/?view=custom:{v}"));
        paths.push(format!("/?view=event:{e}"));
    }
    let router = super::app(&storage);
    for path in paths {
        let page = send(&router, Call::get(&path).session(&token)).await;
        assert_eq!(page.status, StatusCode::OK, "{path}");
        let html = markup(&page.body);
        assert!(!html.contains("<img src=x"), "{path}");
        assert!(!html.contains("<script>alert"), "{path}");
        assert!(
            html.contains("&lt;script&gt;alert(2)&lt;/script&gt;"),
            "{path}"
        );
        for t in tags(&html) {
            for needle in ["onerror", "onmouseover", "alert("] {
                assert!(!t.contains(needle), "{path}: {t}");
            }
        }
    }
}
