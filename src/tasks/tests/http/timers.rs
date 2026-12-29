//! HTTP tests for task timers (TK013): `start_timer`, `stop_timer` and `list_timers`
//! through the real router (answers, error codes, Origin, session, hostile titles). The
//! rules are tested in `tests/timers.rs`, the page in `scripts/browser-test.py`.

use crate::auth::tests::data::{UNKNOWN, add, complete_at, finish_timers, tasks};
use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use serde_json::Value;

use super::{BAD_ORIGINS, Call, api, enc, invalid_cookies, login, send};
use crate::tasks::{
    book::records::Timer,
    timer_api::{ListTimers, StartTimer, StopTimer},
};
use crate::{background::end_timers, clock};

/// The stored timers, to prove that a request changed nothing.
async fn timers(storage: &Storage) -> Vec<Timer> {
    let tasks = tasks(storage).await.into_iter();
    tasks.filter_map(|(_, task)| task.timer).collect()
}

/// TK013: start and stop answer with the task, `list_timers` with the running and the
/// ended timers and the server's clock, none of it cached. A hostile title is plain JSON
/// text (TK013-A5).
#[tokio::test]
async fn start_list_and_stop() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let title = "<img src=x onerror=alert(1)>";
    let task = add(&storage, title, None, None).await;
    let router = super::app(&storage);
    let json = async |path: &'static str, body: String| -> Value {
        let r = send(&router, api(path, body, &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{path}: {}", r.body);
        assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
        assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
        serde_json::from_str(&r.body).unwrap()
    };
    let detail = json(StartTimer::PATH, format!("task={task}&minutes=90")).await;
    assert_eq!(detail["timer_minutes"], 90);
    let list = json(ListTimers::PATH, String::new()).await;
    assert_eq!(list["ended"], serde_json::json!([]));
    assert_eq!(list["running"][0]["task"], task.as_str());
    let left = list["running"][0]["ends_at"].as_i64().unwrap() - list["now"].as_i64().unwrap();
    assert!((5390..=5401).contains(&left), "{left}");

    finish_timers(&storage).await;
    assert_eq!(end_timers(&storage, clock::now()).await.unwrap(), 1);
    let list = json(ListTimers::PATH, String::new()).await;
    assert_eq!(list["running"], serde_json::json!([]));
    let ended = &list["ended"][0];
    assert_eq!(
        (&ended["title"], &ended["failed"]),
        (&title.into(), &Value::Null)
    );

    let detail = json(StopTimer::PATH, format!("task={task}")).await;
    assert_eq!(detail["timer_minutes"], 90);
    let list = json(ListTimers::PATH, String::new()).await;
    assert_eq!(list["ended"], serde_json::json!([]));
}

/// TK013-A3: a wrong length is 400 and an unknown task 404, both with the code only (not
/// what was sent), and nothing changes.
#[tokio::test]
async fn wrong_values_are_refused() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Wash", None, None).await;
    let done = add(&storage, "Done", None, None).await;
    complete_at(&storage, &done, "2026-01-01 10:00+00").await;
    let router = super::app(&storage);
    let good = format!("task={task}&minutes=5");
    send(&router, api(StartTimer::PATH, good, &token)).await;
    let before = timers(&storage).await;
    assert_eq!(before.len(), 1);
    for (task, minutes, status, code) in [
        (&*task, "0", 400, "timer_invalid"),
        (&task, "1441", 400, "timer_invalid"),
        (&task, "-1", 400, "timer_invalid"),
        (&task, "SECRET", 400, "timer_invalid"),
        (&task, "", 400, "timer_invalid"),
        (&done, "5", 400, "timer_checked"),
        (UNKNOWN, "5", 404, "task_gone"),
        ("SECRET", "5", 404, "task_gone"),
    ] {
        let body = format!("task={}&minutes={}", enc(task), enc(minutes));
        let r = send(&router, api(StartTimer::PATH, body, &token)).await;
        assert_eq!(
            (r.status.as_u16(), r.body.as_str()),
            (status, format!("ServerError|{code}").as_str()),
            "{minutes:?}"
        );
    }
    let r = send(&router, api(StopTimer::PATH, "task=SECRET", &token)).await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::NOT_FOUND, "ServerError|task_gone")
    );
    assert_eq!(timers(&storage).await, before);
}

/// TK013-A2: start and stop from another site are 403, all three without a valid session
/// 401, and a link starts or stops nothing. The titles are in no refusal.
#[tokio::test]
async fn origin_and_session_are_needed() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let task = add(&storage, "Secret title", None, None).await;
    let router = super::app(&storage);
    let start = format!("task={task}&minutes=5");
    send(&router, api(StartTimer::PATH, start, &token)).await;
    let before = timers(&storage).await;
    assert_eq!(before.len(), 1);
    let calls = [
        (StartTimer::PATH, format!("task={task}&minutes=1")),
        (StopTimer::PATH, format!("task={task}")),
        (ListTimers::PATH, String::new()),
    ];
    for (path, body) in &calls[..2] {
        for origin in BAD_ORIGINS {
            let r = send(&router, api(path, body.clone(), &token).origin(origin)).await;
            assert_eq!(
                (r.status, r.body.as_str()),
                (StatusCode::FORBIDDEN, "ServerError|origin"),
                "{path} {origin:?}"
            );
        }
        let link = format!("{path}?{body}");
        let r = send(&router, Call::get(&link).session(&token)).await;
        assert!(!r.status.is_success(), "GET {path}: {}", r.status);
    }
    for cookie in invalid_cookies(&storage).await {
        for (path, body) in &calls {
            let mut call = Call::post(path, body.clone()).json();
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
    assert_eq!(timers(&storage).await, before);
}
