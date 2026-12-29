//! HTTP tests for task actions (TK012): `save_task_actions` through the real router
//! (answers, error codes, Origin, session, hostile titles), and a check over HTTP that
//! runs them. The rules are tested in `tests/actions.rs`, the section in the dialog in
//! `scripts/browser-test.py`.

use crate::auth::tests::data::{UNKNOWN, add, count, date_in, task_called, tasks};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;

use super::{
    BAD_ORIGINS, Call, api, enc, invalid_cookies, login,
    pages::{markup, tags},
    send,
};
use crate::tasks::{
    action_api::SaveTaskActions,
    api::{GetTaskDetail, SetTaskCompleted},
};

/// The body of a `save_task_actions` call.
fn body(task: &str, trigger: &str, actions: &str) -> String {
    format!(
        "task={}&trigger={}&actions={}",
        enc(task),
        enc(trigger),
        enc(actions)
    )
}

/// The titles of the stored actions in order.
async fn stored(storage: &Storage) -> Vec<String> {
    let tasks = tasks(storage).await.into_iter();
    let actions = tasks.flat_map(|(_, task)| task.actions.into_iter().chain(task.timer_actions));
    actions.map(|action| action.text).collect()
}

/// TK012: the answer is the task with its actions in order, not cached, as
/// `get_task_detail` gives it too. A wrong value is 400 and an unknown task 404, both
/// with the code only, and nothing changes.
#[tokio::test]
async fn saving_answers_with_the_task() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let router = super::app(&storage);
    let call = |b: String| send(&router, api(SaveTaskActions::PATH, b, &token));
    let list = "create_task\t1\tDry #home\ncreate_task\t\tFold";
    let r = call(body(&task, "completed", list)).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let saved: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    let want = serde_json::json!([
        {"kind": "create_task", "text": "Dry #home", "days": 1},
        {"kind": "create_task", "text": "Fold", "days": null},
    ]);
    assert_eq!(saved["actions"], want);
    let r = send(
        &router,
        api(GetTaskDetail::PATH, format!("task={task}"), &token),
    )
    .await;
    let read: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(read, saved);

    let eleven = ["create_task\t1\tSECRET"; 11].join("\n");
    for (task, trigger, list, status, code) in [
        (
            &*task,
            "completed",
            "create_task\t-1\tSECRET",
            400,
            "action_days",
        ),
        (
            &task,
            "completed",
            "SECRET\t1\tSECRET",
            400,
            "action_invalid",
        ),
        (&task, "SECRET", "create_task\t1\tx", 400, "action_invalid"),
        (&task, "completed", &eleven, 400, "action_limit"),
        (&task, "completed", "create_task\t1\t", 400, "title_empty"),
        (UNKNOWN, "completed", "create_task\t1\tx", 404, "task_gone"),
        ("SECRET", "completed", "create_task\t1\tx", 404, "task_gone"),
    ] {
        let r = call(body(task, trigger, list)).await;
        assert_eq!(
            (r.status.as_u16(), r.body.as_str()),
            (status, format!("ServerError|{code}").as_str())
        );
    }
    assert_eq!(stored(&storage).await, ["Dry #home", "Fold"]);
    let r = call(body(&task, "completed", "")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert!(stored(&storage).await.is_empty());
}

/// TK012-A2: another site's, a `null` or no `Origin` is 403 and without a valid session
/// it is 401; a link saves nothing either. The actions stay as they are.
#[tokio::test]
async fn origin_and_session_are_needed() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let router = super::app(&storage);
    let call = |list| body(&task, "completed", list);
    let good = api(SaveTaskActions::PATH, call("create_task\t1\tDry"), &token);
    assert_eq!(send(&router, good).await.status, StatusCode::OK);
    let planted = call("create_task\t1\tplanted");
    for origin in BAD_ORIGINS {
        let bad = api(SaveTaskActions::PATH, planted.clone(), &token).origin(origin);
        let r = send(&router, bad).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::FORBIDDEN, "ServerError|origin"),
            "{origin:?}"
        );
    }
    for cookie in invalid_cookies(&storage).await {
        let mut bad = Call::post(SaveTaskActions::PATH, planted.clone()).json();
        if let Some(c) = &cookie {
            bad = bad.cookie(c.clone());
        }
        let r = send(&router, bad).await;
        assert_eq!(
            (r.status, r.body.as_str()),
            (StatusCode::UNAUTHORIZED, "ServerError|unauthenticated"),
            "{cookie:?}"
        );
    }
    let link = format!("{}?{planted}", SaveTaskActions::PATH);
    let r = send(&router, Call::get(&link).session(&token)).await;
    assert!(!r.status.is_success(), "GET: {}", r.status);
    assert_eq!(stored(&storage).await, ["Dry"]);
}

/// TK012: a check over HTTP creates the task, due from today in the browser's zone, and
/// unchecking removes it. Between the two zones used here it is never the same day.
#[tokio::test]
async fn checking_over_http_uses_the_zone() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let router = super::app(&storage);
    let save = body(&task, "completed", "create_task\t1\tDry");
    send(&router, api(SaveTaskActions::PATH, save, &token)).await;
    for zone in ["Pacific/Pago_Pago", "Pacific/Kiritimati"] {
        for (completed, tasks) in [(true, 2), (false, 1)] {
            let b = format!("task={task}&completed={completed}&view=all&due_date=");
            send(&router, api(SetTaskCompleted::PATH, b, &token).tz(zone)).await;
            assert_eq!(count(&storage).await, tasks, "{zone} {completed}");
            if completed {
                let due = task_called(&storage, "Dry")
                    .await
                    .1
                    .due
                    .unwrap()
                    .to_string();
                assert_eq!(due, date_in(zone, 1), "{zone}");
            }
        }
    }
}

/// TK012-A5: a hostile title is plain text: in the answer as typed, and on the page
/// escaped once the action has created the task.
#[tokio::test]
async fn hostile_titles_are_text() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let router = super::app(&storage);
    let hostile = [
        "<img src=x onerror=alert(1)>",
        "\" onmouseover=alert(1) x=\"",
        "</li><script>alert(1)</script>",
    ];
    let list = hostile.map(|t| format!("create_task\t0\t{t}")).join("\n");
    let save = api(
        SaveTaskActions::PATH,
        body(&task, "completed", &list),
        &token,
    );
    assert_eq!(send(&router, save).await.status, StatusCode::OK);
    assert_eq!(stored(&storage).await, hostile);
    let b = format!("task={task}&completed=true&view=all&due_date=");
    send(&router, api(SetTaskCompleted::PATH, b, &token)).await;
    assert_eq!(count(&storage).await, 4);
    let r = send(&router, Call::get("/?view=all").session(&token)).await;
    let html = markup(&r.body);
    assert!(html.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(!html.contains("<img src=x") && !r.body.contains("<script>alert"));
    for t in tags(&html) {
        // The title may only be in an attribute's value, with its quotes escaped.
        assert!(!t.contains("\" onmouseover=alert(1)"), "{t}");
    }
}
