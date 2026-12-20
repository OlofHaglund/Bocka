//! HTTP tests for connecting a task as a subtask (TK010): `set_task_parent` and
//! `list_parent_candidates` through the real router (Origin, session, status
//! codes, JSON answers, nothing written on errors, parallel calls), and the
//! server-rendered hooks of dragging (the drag handle on active rows only, no tab
//! stop, no handle in attributes, no drop zone). Database rules are in
//! `tests/connect.rs`; dragging itself is tested by `scripts/browser-test.py`.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, tags},
    send, world,
};
use crate::tasks::{
    subtask_api::{ListParentCandidates, SetTaskParent},
    tests::{UNKNOWN, add, bounded, complete_at},
};

/// Inserts a subtask of `parent` directly, `n` seconds after an hour ago;
/// returns (id, handle).
async fn sub(pool: &PgPool, parent: i64, title: &str, n: i64) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tasks (title, parent_id, created_at)
         VALUES ($1, $2, now() - interval '1 hour' + $3 * interval '1 second')
         RETURNING id, public_id::text",
    )
    .bind(title)
    .bind(parent)
    .bind(n as f64)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// [`world`] plus every task's parent, so a link change is seen too.
async fn state(pool: &PgPool) -> String {
    let parents: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT id, parent_id FROM tasks ORDER BY id")
            .fetch_all(pool)
            .await
            .unwrap();
    format!("{} {parents:?}", world(pool).await)
}

/// The internal parent id of the task with this handle.
async fn parent_of(pool: &PgPool, handle: &str) -> Option<i64> {
    sqlx::query_scalar("SELECT parent_id FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap()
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
#[sqlx::test]
async fn set_task_parent_returns_the_previous_parent(pool: PgPool) {
    let token = login(&pool).await;
    let (bid, b) = add(&pool, "B", None, None).await;
    let (_, a) = add(&pool, "A", None, None).await;
    let router = super::app(&pool);
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, &b), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&r.body).unwrap(),
        serde_json::Value::Null
    );
    assert_eq!(parent_of(&pool, &a).await, Some(bid));
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, ""), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v, serde_json::json!(b));
    assert_eq!(parent_of(&pool, &a).await, None);
    // Undo.
    let r = send(&router, api(SetTaskParent::PATH, move_body(&a, &b), &token)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(parent_of(&pool, &a).await, Some(bid));
    assert!(!r.body.contains("parent_id"));
}

/// TK010-A2: a foreign, `null` or missing `Origin` is 403 `origin`; without a
/// valid session 401 `unauthenticated`; for linking and for detaching, nothing is
/// written.
#[sqlx::test]
async fn set_task_parent_needs_origin_and_session(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 1).await;
    let (_, x) = add(&pool, "X", None, None).await;
    let cookies = invalid_cookies(&pool).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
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
    assert_eq!(state(&pool).await, before);
}

/// TK010-A3: malformed, numeric, unknown and deleted handles in either field are
/// 404 `task_gone` with the same body; nothing written.
#[sqlx::test]
async fn set_task_parent_bad_handles_are_identical_404(pool: PgPool) {
    let token = login(&pool).await;
    let (xid, x) = add(&pool, "X", None, None).await;
    let (_, y) = add(&pool, "Y", None, None).await;
    let (gone_id, gone) = add(&pool, "gone", None, None).await;
    sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(gone_id)
        .execute(&pool)
        .await
        .unwrap();
    let before = state(&pool).await;
    let router = super::app(&pool);
    let db_id = xid.to_string();
    let mut bodies = Vec::new();
    for h in [UNKNOWN, "1", "abc", db_id.as_str(), gone.as_str(), " "] {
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
    assert_eq!(state(&pool).await, before);
}

/// TK010-A1, A5: the rules are 400 with their code (`subtask_self`,
/// `subtask_depth`, `subtask_recur`, `subtask_limit`); nothing written; no title
/// is echoed.
#[sqlx::test]
async fn set_task_parent_rule_errors_are_400(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "SECRET-P", None, None).await;
    let (_, s) = sub(&pool, pid, "SECRET-S", 1).await;
    let (_, x) = add(&pool, "SECRET-X", None, None).await;
    let (rid, r) = add(&pool, "SECRET-R", None, None).await;
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
         VALUES ($1, 'weekly', 1, DATE '2026-11-09')",
    )
    .bind(rid)
    .execute(&pool)
    .await
    .unwrap();
    let (qid, q) = add(&pool, "SECRET-FULL", None, None).await;
    sqlx::query(
        "INSERT INTO tasks (title, parent_id, created_at)
         SELECT 'f' || g, $1, now() - interval '1 hour' FROM generate_series(1, 50) g",
    )
    .bind(qid)
    .execute(&pool)
    .await
    .unwrap();
    let before = state(&pool).await;
    let router = super::app(&pool);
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
    assert_eq!(state(&pool).await, before);
}

/// TK010-A1: parallel `(A, B)` and `(B, A)` over HTTP: one 200, the other 400
/// `subtask_depth`, never a 500; one level remains. Repeated rounds.
#[sqlx::test]
async fn parallel_cross_moves_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for round in 0..5 {
        let (_, a) = add(&pool, &format!("A{round}"), None, None).await;
        let (_, b) = add(&pool, &format!("B{round}"), None, None).await;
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
        let linked = [parent_of(&pool, &a).await, parent_of(&pool, &b).await];
        assert_eq!(linked.iter().filter(|p| p.is_some()).count(), 1);
        let deep: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM tasks t JOIN tasks p ON p.id = t.parent_id
              WHERE p.parent_id IS NOT NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(deep, 0);
    }
}

/// TK010: `list_parent_candidates` answers 200 with `[{id, title}]`, newest
/// first, without the task, its subtasks or completed tasks; a title with markup
/// comes back as plain JSON string data; nothing written.
#[sqlx::test]
async fn candidates_over_http_are_json_data(pool: PgPool) {
    let token = login(&pool).await;
    let hostile = "<script>alert(1)</script><img src=x onerror=alert(2)>";
    let (_, h) = add(&pool, hostile, None, None).await;
    let (cid, _) = add(&pool, "DONE", None, None).await;
    complete_at(&pool, cid, "2026-11-01 10:00+00").await;
    let (pid, p) = add(&pool, "PLAIN", None, None).await;
    sub(&pool, pid, "CHILD", 1).await;
    let (_, t) = add(&pool, "T", None, None).await;
    sqlx::query(
        "UPDATE tasks SET created_at = TIMESTAMPTZ '2026-01-01 00:00+00' + id * interval '1 minute'
          WHERE parent_id IS NULL",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = state(&pool).await;
    let router = super::app(&pool);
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
    assert_eq!(state(&pool).await, before);
}

/// TK010: refusals of `list_parent_candidates`: a task with subtasks 400
/// `subtask_depth`, a recurring task 400 `subtask_recur`, bad handles 404
/// `task_gone` alike; without a valid session 401 `unauthenticated`.
#[sqlx::test]
async fn candidates_over_http_refusals_and_session(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "SECRET-P", None, None).await;
    sub(&pool, pid, "S", 1).await;
    let (rid, r) = add(&pool, "SECRET-R", None, None).await;
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
         VALUES ($1, 'weekly', 1, DATE '2026-11-09')",
    )
    .bind(rid)
    .execute(&pool)
    .await
    .unwrap();
    let (xid, x) = add(&pool, "SECRET-X", None, None).await;
    let cookies = invalid_cookies(&pool).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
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
    let db_id = xid.to_string();
    for h in [UNKNOWN, "1", "abc", "", db_id.as_str()] {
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
    assert_eq!(state(&pool).await, before);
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

/// TK010 (AS-70, TK002-A6): the All page gives each active row, nested subtasks
/// included, a drag handle as the `<li>`'s first child: `span.drag-handle`
/// with exactly `class`, `draggable="true"` and `aria-hidden="true"`, no
/// `tabindex` and no handle; the completed-today area has none; no
/// `data-task` attribute and no drop zone in the server HTML.
#[sqlx::test]
async fn page_has_drag_handles_on_active_rows_only(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "PARENT-ROW", None, None).await;
    let (_, s) = sub(&pool, pid, "SUB-ROW", 1).await;
    let (_, a) = add(&pool, "ALONE-ROW", None, None).await;
    let (did, d) = add(&pool, "DONE-ROW", None, None).await;
    complete_at(&pool, did, "now").await;
    let router = super::app(&pool);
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
#[sqlx::test]
async fn moved_task_is_nested_on_the_page(pool: PgPool) {
    let token = login(&pool).await;
    let (_, p) = add(&pool, "PARENT-ROW", None, None).await;
    let (_, a) = add(&pool, "MOVED-ROW", None, None).await;
    let router = super::app(&pool);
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
