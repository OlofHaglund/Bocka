//! HTTP tests for subtasks (TK009): `create_subtask`, `set_task_completed` with
//! `complete_subtasks`, `update_task_dates` on a subtask and `get_task_detail`
//! through the real router (Origin, session, status codes, answers), and the
//! server-rendered rows (nested list, "2/5" count, "in: <parent>" note, hostile
//! titles as text). Database rules are in `tests/subtasks.rs`.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    api::{GetTaskDetail, SetTaskCompleted, UpdateTaskDates},
    subtask_api::CreateSubtask,
    tests::{UNKNOWN, add, complete_at, completed_of, insert_tag, link},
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

/// The body of a `create_subtask` call.
fn create_body(parent: &str, title: &str) -> String {
    format!("parent={}&title={}", enc(parent), enc(title))
}

/// The body of a `set_task_completed` form post, with `complete_subtasks` when
/// given.
fn check_body(task: &str, flag: Option<&str>) -> String {
    let mut body = format!("task={}&completed=true&view=all&due_date=", enc(task));
    if let Some(flag) = flag {
        body.push_str(&format!("&complete_subtasks={flag}"));
    }
    body
}

/// TK009: `create_subtask` answers 200 with the new subtask (handle, title
/// without tags, tags, not completed) and links it to the parent.
#[sqlx::test]
async fn create_subtask_returns_the_subtask(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "Parent", None, None).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            CreateSubtask::PATH,
            create_body(&p, "child #Errand"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["title"], "child");
    assert_eq!(v["completed"], false);
    assert_eq!(v["tags"][0]["name"], "Errand");
    let handle = v["id"].as_str().unwrap();
    let parent: Option<i64> =
        sqlx::query_scalar("SELECT parent_id FROM tasks WHERE public_id = $1::uuid")
            .bind(handle)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(parent, Some(pid));
    assert!(!r.body.contains("parent_id"));
}

/// TK009-A7: a foreign, `null` or missing `Origin` is 403 `origin` on
/// `create_subtask`; without a valid session 401 `unauthenticated`; nothing is
/// written.
#[sqlx::test]
async fn create_subtask_needs_origin_and_session(pool: PgPool) {
    let token = login(&pool).await;
    let (_, p) = add(&pool, "P", None, None).await;
    let cookies = invalid_cookies(&pool).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        let r = send(
            &router,
            api(CreateSubtask::PATH, create_body(&p, "x"), &token).origin(origin),
        )
        .await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    for cookie in cookies {
        let mut call = Call::post(CreateSubtask::PATH, create_body(&p, "x")).json();
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
    }
    assert_eq!(state(&pool).await, before);
}

/// TK009-A4: unknown, malformed, numeric and deleted parents are all 404
/// `task_gone` with the same body; nothing written.
#[sqlx::test]
async fn create_subtask_unknown_parents_are_identical_404(pool: PgPool) {
    let token = login(&pool).await;
    let (id, _) = add(&pool, "keep", None, None).await;
    let (gone_id, gone) = add(&pool, "gone", None, None).await;
    sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(gone_id)
        .execute(&pool)
        .await
        .unwrap();
    let before = state(&pool).await;
    let router = super::app(&pool);
    let db_id = id.to_string();
    for parent in [UNKNOWN, "1", "abc", db_id.as_str(), "", gone.as_str()] {
        let r = send(
            &router,
            api(CreateSubtask::PATH, create_body(parent, "x"), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{parent:?}");
        assert_eq!(r.body, "ServerError|task_gone", "{parent:?}");
    }
    assert_eq!(state(&pool).await, before);
}

/// TK009-A1, A3: under a subtask 400 `subtask_depth`; the 51st 400
/// `subtask_limit`; a bad title 400 with its code; nothing written, the title is
/// never echoed.
#[sqlx::test]
async fn create_subtask_rule_errors_are_400(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 0).await;
    let (qid, q) = add(&pool, "Q", None, None).await;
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
    for (parent, title, want) in [
        (&s, "SECRET-DEEP", "subtask_depth"),
        (&q, "SECRET-FULL", "subtask_limit"),
        (&p, "", "title_empty"),
    ] {
        let r = send(
            &router,
            api(CreateSubtask::PATH, create_body(parent, title), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{want}");
        assert_eq!(r.body, format!("ServerError|{want}"));
        assert!(!r.body.contains("SECRET"));
    }
    assert_eq!(state(&pool).await, before);
}

/// TK009-A2: a form check of a parent with an open subtask without
/// `complete_subtasks` redirects with `subtask_open` and writes nothing (also
/// with `false`); with `true` the parent and its subtask are completed.
#[sqlx::test]
async fn checking_a_parent_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 0).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
    for flag in [None, Some("false")] {
        let r = send(
            &router,
            Call::post(SetTaskCompleted::PATH, check_body(&p, flag)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&r, "/?view=all&error=subtask_open"),
            "{flag:?} {}",
            r.location()
        );
    }
    assert_eq!(state(&pool).await, before);
    let r = send(
        &router,
        Call::post(SetTaskCompleted::PATH, check_body(&p, Some("true"))).session(&token),
    )
    .await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let t = completed_of(&pool, &p).await;
    assert!(t.is_some());
    assert_eq!(completed_of(&pool, &s).await, t);
}

/// TK009-A7, A2: a cross-site or session-less check with `complete_subtasks`
/// changes nothing.
#[sqlx::test]
async fn checking_with_the_flag_needs_origin_and_session(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "P", None, None).await;
    sub(&pool, pid, "S", 0).await;
    let cookies = invalid_cookies(&pool).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
    for origin in BAD_ORIGINS {
        let r = send(
            &router,
            Call::post(SetTaskCompleted::PATH, check_body(&p, Some("true")))
                .session(&token)
                .origin(origin),
        )
        .await;
        assert!(
            r.status.is_redirection() || r.status.is_client_error(),
            "{origin:?}"
        );
    }
    for cookie in cookies {
        let mut call = Call::post(SetTaskCompleted::PATH, check_body(&p, Some("true")));
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert!(
            r.status.is_redirection() || r.status.is_client_error(),
            "{cookie:?}"
        );
    }
    assert_eq!(state(&pool).await, before);
}

/// TK009: `update_task_dates` with a rule on a subtask is 400 `subtask_recur`
/// and changes nothing.
#[sqlx::test]
async fn a_rule_on_a_subtask_is_400(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, _) = add(&pool, "P", None, None).await;
    let (_, s) = sub(&pool, pid, "S", 0).await;
    let before = state(&pool).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!("task={s}&due_date=2026-11-09&start_date=&recur=weekly&recur_weekday=1"),
            &token,
        ),
    )
    .await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(r.body, "ServerError|subtask_recur");
    assert_eq!(state(&pool).await, before);
}

/// TK009: `get_task_detail` of a parent lists its subtasks oldest first; of a
/// subtask names its parent (handle and title only).
#[sqlx::test]
async fn detail_has_the_parent_or_the_subtasks(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, p) = add(&pool, "Parent", None, None).await;
    let (_, b) = sub(&pool, pid, "B-second", 2).await;
    let (_, a) = sub(&pool, pid, "A-first", 1).await;
    let router = super::app(&pool);
    let r = send(
        &router,
        api(GetTaskDetail::PATH, format!("task={p}"), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert!(v["parent"].is_null());
    let subs: Vec<&str> = v["subtasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(subs, [a.as_str(), b.as_str()]);
    let r = send(
        &router,
        api(GetTaskDetail::PATH, format!("task={a}"), &token),
    )
    .await;
    let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(v["parent"], serde_json::json!({"id": p, "title": "Parent"}));
    assert_eq!(v["subtasks"], serde_json::json!([]));
}

/// The number of times `needle` occurs in `hay`.
fn occurrences(hay: &str, needle: &str) -> usize {
    hay.matches(needle).count()
}

/// TK009: the All page shows the parent's `<li>` with a nested
/// `<ul class="subtask-list">` holding its active subtasks in order, the count
/// "1/3" (hidden from screen readers) with the text "1 of 3 subtasks done"; each
/// subtask title appears once.
#[sqlx::test]
async fn page_nests_subtasks_with_a_count(pool: PgPool) {
    let token = login(&pool).await;
    let (pid, _) = add(&pool, "PARENT-ROW", None, None).await;
    sub(&pool, pid, "SUB-ONE", 1).await;
    sub(&pool, pid, "SUB-TWO", 2).await;
    let (done, _) = sub(&pool, pid, "SUB-DONE", 3).await;
    complete_at(&pool, done, "2026-11-01 10:00+00").await;
    let router = super::app(&pool);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    for t in ["PARENT-ROW", "SUB-ONE", "SUB-TWO"] {
        assert_eq!(occurrences(&html, t), 1, "{t}");
    }
    assert!(!html.contains("SUB-DONE"));
    let parent_at = html.find("PARENT-ROW").unwrap();
    let list_at = html
        .find("<ul class=\"subtask-list\"")
        .expect("nested list");
    let one = html.find("SUB-ONE").unwrap();
    let two = html.find("SUB-TWO").unwrap();
    assert!(parent_at < list_at && list_at < one && one < two);
    // The nested list is inside the parent's <li>: no </li> between the parent's
    // title and the nested list.
    assert!(!html[parent_at..list_at].contains("</li>"));
    assert!(html.contains("<span class=\"subtask-count\"><span aria-hidden=\"true\">1/3</span>"));
    assert!(html.contains("1 of 3 subtasks done"));
}

/// TK009, TK009-A5: a subtask shown without its parent has the
/// `task-parent` button "in: <parent>"; a hostile parent title is escaped text,
/// never in an attribute; no row gets a count when it has no subtasks.
#[sqlx::test]
async fn in_note_shows_the_parent_title_as_text(pool: PgPool) {
    let token = login(&pool).await;
    let hostile = "<script>alert(1)</script><img src=x onerror=alert(2)>";
    let (pid, _) = add(&pool, hostile, None, None).await;
    let (sid, _) = sub(&pool, pid, "LONE-SUB", 1).await;
    let (tag_id, tag) = insert_tag(&pool, "solo").await;
    link(&pool, sid, tag_id).await;
    let router = super::app(&pool);
    let page = send(
        &router,
        Call::get(&format!("/?view=tag:{tag}")).session(&token),
    )
    .await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    assert!(html.contains("LONE-SUB"));
    assert!(!html.contains("<script>alert(1)"));
    assert!(!html.contains("<img src=x"));
    let at = html
        .find("class=\"task-parent secondary\"")
        .expect("in: note");
    let start = html[..at].rfind('<').unwrap();
    assert!(html[start..].starts_with("<button"), "{}", &html[start..at]);
    let end = html[at..].find("</button>").unwrap() + at;
    let inner = &html[start..end];
    let text = inner[inner.find('>').unwrap() + 1..]
        .replace("<!-- -->", "")
        .replace("<!>", "");
    assert_eq!(
        text,
        "in: &lt;script&gt;alert(1)&lt;/script&gt;&lt;img src=x onerror=alert(2)&gt;"
    );
    for t in tags(&html) {
        if attr(t, "class").is_some() || t.starts_with("button") {
            assert!(!t.contains("onerror"), "{t}");
            assert!(!t.contains("alert("), "{t}");
        }
    }
    assert!(!html.contains("subtask-count"));
}
