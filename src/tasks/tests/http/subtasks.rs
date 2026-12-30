//! HTTP tests for subtasks (TK009): `create_subtask`, `set_task_completed` with
//! `complete_subtasks`, `update_task_dates` on a subtask and `get_task_detail`
//! through the real router (Origin, session, status codes, answers), and the
//! server-rendered rows (nested list, "2/5" count, "in: <parent>" note, hostile
//! titles as text). The rules of the data are in `tests/subtasks.rs`.

use crate::auth::tests::data::{
    UNKNOWN, add, add_many, add_subtask, change, complete_at, completed_of, insert_tag, link, task,
};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{attr, markup, tags},
    redirects_to, send, world,
};
use crate::tasks::{
    api::{GetTaskDetail, SetTaskCompleted, UpdateTaskDates},
    book::records::Task,
    subtask_api::CreateSubtask,
};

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
#[tokio::test]
async fn create_subtask_returns_the_subtask() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "Parent", None, None).await;
    let router = super::app(&storage);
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
    let parent = task(&storage, handle).await.parent;
    assert_eq!(parent, Some(p));
    assert!(!r.body.contains("parent_id"));
}

/// TK009-A7: a foreign, `null` or missing `Origin` is 403 `origin` on
/// `create_subtask`; without a valid session 401 `unauthenticated`; nothing is
/// written.
#[tokio::test]
async fn create_subtask_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "P", None, None).await;
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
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
    assert_eq!(world(&storage).await, before);
}

/// TK009-A4: unknown, malformed, numeric and deleted parents are all 404
/// `task_gone` with the same body; nothing written.
#[tokio::test]
async fn create_subtask_unknown_parents_are_identical_404() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let id = add(&storage, "keep", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    change(&storage, {
        let gone = gone.clone();
        move |book| book.tasks.remove(&gone)
    })
    .await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    let cut = &id[1..];
    for parent in [UNKNOWN, "1", "abc", cut, "", gone.as_str()] {
        let r = send(
            &router,
            api(CreateSubtask::PATH, create_body(parent, "x"), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{parent:?}");
        assert_eq!(r.body, "ServerError|task_gone", "{parent:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// TK009-A1, A3: under a subtask 400 `subtask_depth`; the 51st 400
/// `subtask_limit`; a bad title 400 with its code; nothing written, the title is
/// never echoed.
#[tokio::test]
async fn create_subtask_rule_errors_are_400() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "P", None, None).await;
    let s = add_subtask(&storage, &p, "S", 0).await;
    let q = add(&storage, "Q", None, None).await;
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
    assert_eq!(world(&storage).await, before);
}

/// TK009-A2: a form check of a parent with an open subtask without
/// `complete_subtasks` redirects with `subtask_open` and writes nothing (also
/// with `false`); with `true` the parent and its subtask are completed.
#[tokio::test]
async fn checking_a_parent_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "P", None, None).await;
    let s = add_subtask(&storage, &p, "S", 0).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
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
    assert_eq!(world(&storage).await, before);
    let r = send(
        &router,
        Call::post(SetTaskCompleted::PATH, check_body(&p, Some("true"))).session(&token),
    )
    .await;
    assert!(redirects_to(&r, "/?view=all"), "{}", r.location());
    let t = completed_of(&storage, &p).await;
    assert!(t.is_some());
    assert_eq!(completed_of(&storage, &s).await, t);
}

/// TK009-A7, A2: a cross-site or session-less check with `complete_subtasks`
/// changes nothing.
#[tokio::test]
async fn checking_with_the_flag_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "P", None, None).await;
    add_subtask(&storage, &p, "S", 0).await;
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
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
    assert_eq!(world(&storage).await, before);
}

/// TK009: `update_task_dates` with a rule on a subtask is 400 `subtask_recur`
/// and changes nothing.
#[tokio::test]
async fn a_rule_on_a_subtask_is_400() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let pid = add(&storage, "P", None, None).await;
    let s = add_subtask(&storage, &pid, "S", 0).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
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
    assert_eq!(world(&storage).await, before);
}

/// TK009: `get_task_detail` of a parent lists its subtasks oldest first; of a
/// subtask names its parent (handle and title only).
#[tokio::test]
async fn detail_has_the_parent_or_the_subtasks() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let p = add(&storage, "Parent", None, None).await;
    let b = add_subtask(&storage, &p, "B-second", 2).await;
    let a = add_subtask(&storage, &p, "A-first", 1).await;
    let router = super::app(&storage);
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
#[tokio::test]
async fn page_nests_subtasks_with_a_count() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let pid = add(&storage, "PARENT-ROW", None, None).await;
    add_subtask(&storage, &pid, "SUB-ONE", 1).await;
    add_subtask(&storage, &pid, "SUB-TWO", 2).await;
    let done = add_subtask(&storage, &pid, "SUB-DONE", 3).await;
    complete_at(&storage, done, "2026-11-01 10:00+00").await;
    let router = super::app(&storage);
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
#[tokio::test]
async fn in_note_shows_the_parent_title_as_text() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let hostile = "<script>alert(1)</script><img src=x onerror=alert(2)>";
    let pid = add(&storage, hostile, None, None).await;
    let sid = add_subtask(&storage, &pid, "LONE-SUB", 1).await;
    let tag = insert_tag(&storage, "solo").await;
    link(&storage, sid, &tag).await;
    let router = super::app(&storage);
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
