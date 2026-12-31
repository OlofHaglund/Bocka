//! HTTP tests for the order of the tasks (TK017): `move_task` through the real router (Origin,
//! session, status codes, nothing written on errors). The rules of the data are in
//! `tests/order.rs`; dropping and the context menu in `scripts/browser-test.py`.

use super::{BAD_ORIGINS, Call, api, enc, invalid_cookies, login, send, world};
use crate::{
    auth::tests::data::{UNKNOWN, add, delete_task, task},
    storage::file::Storage,
    tasks::order_api::MoveTask,
};
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

/// The body of a `move_task` call.
fn body(task: &str, other: &str, newer: bool) -> String {
    format!("task={}&other={}&newer={newer}", enc(task), enc(other))
}

/// TK017: a move answers 200, and `newer` decides on which side of the other task it goes.
#[tokio::test]
async fn move_task_puts_a_task_on_either_side() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let a = add(&storage, "A", None, None).await;
    let b = add(&storage, "B", None, None).await;
    let router = super::app(&storage);
    for newer in [true, false] {
        let r = send(&router, api(MoveTask::PATH, body(&a, &b, newer), &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let (a, b) = (task(&storage, &a).await, task(&storage, &b).await);
        assert_eq!(a.order() > b.order(), newer);
        assert_ne!(a.order(), b.order());
    }
}

/// TK017-A4: a foreign, `null` or missing `Origin` is 403 `origin`, no valid session 401
/// `unauthenticated`; nothing is written.
#[tokio::test]
async fn move_task_needs_origin_and_session() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let a = add(&storage, "A", None, None).await;
    let b = add(&storage, "B", None, None).await;
    let cookies = invalid_cookies(&storage).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    // Also with a handle that doesn't exist: the answer doesn't tell.
    for body in [body(&a, &b, true), body(&a, UNKNOWN, true)] {
        for origin in BAD_ORIGINS {
            let call = api(MoveTask::PATH, body.clone(), &token).origin(origin);
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{origin:?}");
        }
        for cookie in &cookies {
            let mut call = Call::post(MoveTask::PATH, body.clone()).json();
            if let Some(cookie) = cookie {
                call = call.cookie(cookie.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
}

/// TK017-A4: malformed, unknown and deleted handles in either field, or in both, are 404
/// `task_gone` with the same body; nothing is written.
#[tokio::test]
async fn move_task_bad_handles_are_identical_404() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let a = add(&storage, "A", None, None).await;
    let gone = add(&storage, "gone", None, None).await;
    delete_task(&storage, &gone).await;
    let before = world(&storage).await;
    let router = super::app(&storage);
    for bad in ["", " ", "1", "abc", &a[1..], UNKNOWN, &gone] {
        for (task, other) in [(bad, a.as_str()), (&a, bad), (bad, bad)] {
            for newer in [true, false] {
                let call = api(MoveTask::PATH, body(task, other, newer), &token);
                let r = send(&router, call).await;
                assert_eq!(r.status, StatusCode::NOT_FOUND, "{task:?} {other:?}");
                assert_eq!(r.body, "ServerError|task_gone", "{task:?} {other:?}");
            }
        }
    }
    assert_eq!(world(&storage).await, before);
}
