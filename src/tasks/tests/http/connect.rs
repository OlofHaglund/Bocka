//! HTTP tests for connecting a task as a subtask (TK010): `set_task_parent` and
//! `list_parent_candidates` through the real router (Origin, session, status
//! codes, JSON answers, nothing written on errors, parallel calls), and the
//! server-rendered hooks of dragging (the drag handle on active rows only, no tab
//! stop, no handle in attributes, no drop zone). The rules of the data are in
//! `tests/connect.rs`; dragging itself is tested by `scripts/browser-test.py`.

use crate::auth::tests::data::{
    UNKNOWN, add, add_many, add_subtask, change, complete_at, edit_task, mondays, task, tasks,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, tags},
    send, world,
};
use crate::clock::{self, DAY, MINUTE};
use crate::tasks::{
    book::records::Task,
    subtask_api::{ListParentCandidates, SetTaskParent},
    tests::bounded,
};

/// The handle of the parent of the task with this handle.
async fn parent_of(storage: &Storage, handle: &str) -> Option<String> {
    task(storage, handle).await.parent
}

/// The body of a `set_task_parent` call.
fn move_body(task: &str, parent: &str) -> String {
    format!("task={}&parent={}", enc(task), enc(parent))
}

/// The body of a `list_parent_candidates` call.
fn list_body(task: &str) -> String {
    format!("task={}", enc(task))
}

/// TK010: `set_task_parent` answers 200 with JSON `null` (no previous parent) and
/// links the task; making it independent answers the previous parent's handle
/// as a JSON string; sending it back (Undo) restores the link. The answer holds no
/// internal id.
#[tokio::test]
async fn set_task_parent_returns_the_previous_parent() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let b = add(&storage, "B", None, None).await;
    let a = add(&storage, "A", None, None).await;
    let router = super::app(&storage);
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, &b), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&r.body).unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(parent_of(&storage, &a).await.as_ref(), Some(&b));
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, ""), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v, serde_json::json!(b));
    assert_eq!(parent_of(&storage, &a).await, None);
    // Undo.
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, &b), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(parent_of(&storage, &a).await.as_ref(), Some(&b));
    assert!(!r.body.contains("parent_id"));
}

/// TK010-A2: a foreign, `null` or missing `Origin` is 403 `origin`; without a
/// valid session 401 `unauthenticated`; for linking and for detaching, nothing is
/// written.
#[tokio::test]
async fn set_task_parent_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "P", None, None).await;
    let s = add_subtask(&storage, &p, "S", 1).await;
    let x = add(&storage, "X", None, None).await;
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for body in [move_body(&x, &p), move_body(&s, ""), move_body(&s, &x)] {
        for origin in BAD_ORIGINS {
            let r = send(
                &router,
                api(SetTaskParent::PATH, body.clone(), &token).origin(origin),
            )
            .await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{origin:?}");
        }
        for cookie in &cookies {
            let mut call = Call::post(SetTaskParent::PATH, body.clone()).json();
            if let Some(c) = cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// TK010-A3: malformed, numeric, unknown and deleted handles in either field are
/// 404 `task_gone` with the same body; nothing written.
#[tokio::test]
async fn set_task_parent_bad_handles_are_identical_404() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let x = add(&storage, "X", None, None).await;
    let y = add(&storage, "Y", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    change(&storage, {
        let gone = gone.clone();
        move |book| book.tasks.remove(&gone)
    })
    .await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let cut = &x[1..];
    let mut bodies = Vec::new();
    for h in [UNKNOWN, "1", "abc", cut, gone.as_str(), " "] {
        bodies.push(move_body(h, &y));
        bodies.push(move_body(h, ""));
        bodies.push(move_body(&x, h));
    }
    bodies.push(move_body("", &y));
    for body in bodies {
        let r = send(&router, api(SetTaskParent::PATH, body.clone(), &token)).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{body}");
        assert_eq!(r.body, "ServerError|task_gone", "{body}");
    }
    assert_eq!(world(&storage).await, before);
}

/// TK010-A1, A5: the rules are 400 with their code (`subtask_self`,
/// `subtask_depth`, `subtask_recur`, `subtask_limit`); nothing written; no title
/// is echoed.
#[tokio::test]
async fn set_task_parent_rule_errors_are_400() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "SECRET-P", None, None).await;
    let s = add_subtask(&storage, &p, "SECRET-S", 1).await;
    let x = add(&storage, "SECRET-X", None, None).await;
    let r = add(&storage, "SECRET-R", None, None).await;
    edit_task(&storage, &r, |task| {
        task.repeat = Some(mondays("2026-11-09"))
    })
    .await;
    let q = add(&storage, "SECRET-FULL", None, None).await;
    add_many(&storage, 50, {
        let q = q.clone();
        move |i| Task {
            title: format!("f{i}"),
            parent: Some(q.clone()),
            ..Task::default()
        }
    })
    .await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for (task, parent, want) in [
        (&x, &x, "subtask_self"),
        (&p, &x, "subtask_depth"),
        (&x, &s, "subtask_depth"),
        (&r, &x, "subtask_recur"),
        (&x, &q, "subtask_limit"),
        (&s, &q, "subtask_limit"),
    ] {
        let resp = send(
            &router,
            api(SetTaskParent::PATH, move_body(task, parent), &token),
        )
        .await;
        assert_eq!(resp.status, StatusCode::BAD_REQUEST, "{want}");
        assert_eq!(resp.body, format!("ServerError|{want}"));
        assert!(!resp.body.contains("SECRET"));
    }
    assert_eq!(world(&storage).await, before);
}

/// TK010-A1: parallel `(A, B)` and `(B, A)` over HTTP: one 200, the other 400
/// `subtask_depth`, never a 500; one level remains. Repeated rounds.
#[tokio::test]
async fn parallel_cross_moves_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = super::app(&storage);
    for round in 0..5 {
        let a = add(&storage, &format!("A{round}"), None, None).await;
        let b = add(&storage, &format!("B{round}"), None, None).await;
        let (one, two) = bounded(async {
            tokio::join!(
                send(&router, api(SetTaskParent::PATH, move_body(&a, &b), &token)),
                send(&router, api(SetTaskParent::PATH, move_body(&b, &a), &token)),
            )
        })
        .await;
        let mut results: Vec<String> = [one, two]
            .iter()
            .map(|r| format!("{} {}", r.status.as_u16(), r.body))
            .collect();
        results.sort();
        assert!(results[0].starts_with("200 "), "{results:?}");
        assert_eq!(results[1], "400 ServerError|subtask_depth", "{results:?}");
        let linked = [parent_of(&storage, &a).await, parent_of(&storage, &b).await];
        assert_eq!(linked.iter().filter(|p| p.is_some()).count(), 1);
        let all = tasks(&storage).await;
        let parents: Vec<_> = all
            .iter()
            .filter_map(|(_, task)| task.parent.clone())
            .collect();
        let is_deep = |(id, task): &&(String, Task)| task.parent.is_some() && parents.contains(id);
        let deep = all.iter().filter(is_deep).count();
        assert_eq!(deep, 0);
    }
}

/// TK010: `list_parent_candidates` answers 200 with `[{id, title}]`, newest
/// first, without the task, its subtasks or completed tasks; a title with markup
/// comes back as plain JSON string data; nothing written.
#[tokio::test]
async fn candidates_over_http_are_json_data() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let hostile = "<script>alert(1)</script><img src=x onerror=alert(2)>";
    let h = add(&storage, hostile, None, None).await;
    let cid = add(&storage, "DONE", None, None).await;
    complete_at(&storage, cid, "2026-11-01 10:00+00").await;
    let p = add(&storage, "PLAIN", None, None).await;
    add_subtask(&storage, &p, "CHILD", 1).await;
    let t = add(&storage, "T", None, None).await;
    let start = clock::now() - DAY;
    for (n, (id, record)) in (0..).zip(tasks(&storage).await) {
        if record.parent.is_none() {
            edit_task(&storage, id, move |task| {
                task.created_at = start + n * MINUTE
            })
            .await;
        }
    }
    let before = world(&storage).await;
    let router = super::app(&storage);
    let r = send(
        &router,
        api(ListParentCandidates::PATH, list_body(&t), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(
        v,
        serde_json::json!([
            {"id": p, "title": "PLAIN"},
            {"id": h, "title": hostile},
        ])
    );
    assert!(!r.body.contains("parent_id"));
    assert_eq!(world(&storage).await, before);
}

/// TK010: refusals of `list_parent_candidates`: a task with subtasks 400
/// `subtask_depth`, a recurring task 400 `subtask_recur`, bad handles 404
/// `task_gone` alike; without a valid session 401 `unauthenticated`.
#[tokio::test]
async fn candidates_over_http_refusals_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "SECRET-P", None, None).await;
    add_subtask(&storage, &p, "S", 1).await;
    let r = add(&storage, "SECRET-R", None, None).await;
    edit_task(&storage, &r, |task| {
        task.repeat = Some(mondays("2026-11-09"))
    })
    .await;
    let x = add(&storage, "SECRET-X", None, None).await;
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for (task, status, want) in [
        (p.as_str(), StatusCode::BAD_REQUEST, "subtask_depth"),
        (r.as_str(), StatusCode::BAD_REQUEST, "subtask_recur"),
    ] {
        let resp = send(
            &router,
            api(ListParentCandidates::PATH, list_body(task), &token),
        )
        .await;
        assert_eq!(resp.status, status, "{want}");
        assert_eq!(resp.body, format!("ServerError|{want}"));
    }
    let cut = &x[1..];
    for h in [UNKNOWN, "1", "abc", "", cut] {
        let resp = send(
            &router,
            api(ListParentCandidates::PATH, list_body(h), &token),
        )
        .await;
        assert_eq!(resp.status, StatusCode::NOT_FOUND, "{h:?}");
        assert_eq!(resp.body, "ServerError|task_gone", "{h:?}");
    }
    for cookie in cookies {
        let mut call = Call::post(ListParentCandidates::PATH, list_body(&x)).json();
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let resp = send(&router, call).await;
        assert_eq!(resp.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(resp.body, "ServerError|unauthenticated", "{cookie:?}");
        assert!(!resp.body.contains("SECRET"));
    }
    assert_eq!(world(&storage).await, before);
}

/// True when the tag is a markup comment or hydration marker, not an element.
fn is_marker(tag: &str) -> bool {
    tag.starts_with('!')
}

/// True when the tag opens a task row (the rows carry `data-menu`; the pane's
/// `<li>`s do not).
fn is_row(tag: &str) -> bool {
    tag.starts_with("li ") && attr(tag, "data-menu").is_some()
}

/// TK010 (TK002-A6): the All page gives each active row, nested subtasks
/// included, a drag handle as the `<li>`'s first child: `span.drag-handle`
/// with exactly `class`, `draggable="true"` and `aria-hidden="true"`, no
/// `tabindex` and no handle; the completed-today area has none; no
/// `data-task` attribute and no drop zone in the server HTML.
#[tokio::test]
async fn page_has_drag_handles_on_active_rows_only() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "PARENT-ROW", None, None).await;
    let s = add_subtask(&storage, &p, "SUB-ROW", 1).await;
    let a = add(&storage, "ALONE-ROW", None, None).await;
    let d = add(&storage, "DONE-ROW", None, None).await;
    complete_at(&storage, &d, "now").await;
    let router = super::app(&storage);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    assert!(html.contains("SUB-ROW") && html.contains("DONE-ROW"));
    let area_at = html
        .find("class=\"completed-area\"")
        .expect("completed area");
    let (active, done) = html.split_at(area_at);
    assert_eq!(
        active.matches("class=\"drag-handle\"").count(),
        3,
        "{active}"
    );
    assert!(
        !done.contains("drag-handle"),
        "handle in the completed area"
    );

    let all = tags(active);
    let elements: Vec<&str> = all.into_iter().filter(|t| !is_marker(t)).collect();
    let mut rows = 0;
    for (i, t) in elements.iter().enumerate() {
        if is_row(t) {
            rows += 1;
            let next = elements[i + 1];
            assert!(
                next.starts_with("span ") && attr(next, "class") == Some("drag-handle"),
                "first child of {t}: {next}"
            );
        }
        if attr(t, "class") == Some("drag-handle") {
            assert_eq!(attr(t, "draggable"), Some("true"), "{t}");
            assert_eq!(attr(t, "aria-hidden"), Some("true"), "{t}");
            assert!(!t.contains("tabindex"), "{t}");
            assert_eq!(t.matches('=').count(), 3, "extra attribute: {t}");
        }
    }
    assert_eq!(rows, 3, "task rows in the active list");
    assert!(!html.contains("data-task"));
    assert!(!html.contains("drop-zone"));
    assert!(!html.contains("drop-target"));
    // No handle in any attribute of the handle or of the row tags.
    for t in tags(&html) {
        if is_row(t) || attr(t, "class") == Some("drag-handle") {
            for h in [&p, &s, &a, &d] {
                assert!(!t.contains(h.as_str()), "handle in {t}");
            }
        }
    }
}

/// TK010: after `set_task_parent` over HTTP, the All page shows the moved task
/// once, inside the parent's nested list.
#[tokio::test]
async fn moved_task_is_nested_on_the_page() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "PARENT-ROW", None, None).await;
    let a = add(&storage, "MOVED-ROW", None, None).await;
    let router = super::app(&storage);
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, &p), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    let html = markup(&page.body);
    assert_eq!(html.matches("MOVED-ROW").count(), 1);
    let parent_at = html.find("PARENT-ROW").unwrap();
    let list_at = html
        .find("<ul class=\"subtask-list\"")
        .expect("nested list");
    let moved_at = html.find("MOVED-ROW").unwrap();
    assert!(parent_at < list_at && list_at < moved_at);
    assert!(!html[parent_at..list_at].contains("</li>"));
}

/// TK010-A4: only the drag handle has `touch-action: none` in the stylesheet, so
/// the list still scrolls on touch and a drag starts only from the handle.
#[test]
fn only_the_handle_blocks_touch_scrolling() {
    let css = super::appearance::strip_comments(&super::appearance::css());
    let mut found = 0;
    let mut from = 0;
    while let Some(at) = css[from..].find("touch-action").map(|p| p + from) {
        let open = css[..at].rfind('{').unwrap();
        let start = css[..open].rfind(['}', '{']).map_or(0, |p| p + 1);
        let selector = css[start..open].trim();
        let value = css[at..].split(';').next().unwrap();
        if value.contains("none") {
            found += 1;
            assert!(
                selector.split(',').all(|s| s.contains(".drag-handle")),
                "touch-action: none on {selector}"
            );
        }
        from = at + "touch-action".len();
    }
    assert!(found >= 1, "the handle has touch-action: none");
}
