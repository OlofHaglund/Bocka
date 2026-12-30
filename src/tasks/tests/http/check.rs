//! HTTP tests for checking tasks (TK003): form posts to `set_task_completed`
//! through the real router.

use crate::auth::tests::data::{UNKNOWN, add, complete_at, completed_of};
use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{Call, enc, invalid_cookies, login, redirects_to, send};
use crate::tasks::api::SetTaskCompleted;

/// A complete check form body.
fn form(task: &str, completed: &str, view: &str) -> String {
    format!(
        "task={}&completed={}&view={}",
        enc(task),
        enc(completed),
        enc(view)
    )
}

/// TK003: a form post checks, then unchecks, the task and redirects to the view.
#[tokio::test]
async fn form_post_checks_and_unchecks() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    for (view, completed) in [("all", "true"), ("tomorrow", "false")] {
        let reply = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(&h, completed, view)).session(&token),
        )
        .await;
        let want = format!("/?view={view}");
        assert!(
            redirects_to(&reply, &want),
            "{:?} {}",
            reply.status,
            reply.location()
        );
        assert_eq!(
            completed_of(&storage, &h).await.is_some(),
            completed == "true"
        );
    }
    assert!(
        !send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(&h, "true", "all")).session(&token)
        )
        .await
        .location()
        .contains(&h)
    );
}

/// TK003 unknown handle: a valid UUID that no task has is `task_gone` (the same
/// redirect as for a malformed handle), also with an extra `user_id` field, for
/// check and for uncheck; existing tasks are unchanged.
#[tokio::test]
async fn unknown_handle_is_task_gone_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let active = add(&storage, "active", None, None).await;
    let done = add(&storage, "done", None, None).await;
    complete_at(&storage, &done, "2026-11-08 08:00+00").await;
    let done_before = completed_of(&storage, &done).await;
    let router = super::app(&storage);
    let expected = "/?view=today&error=task_gone";
    for target in ["true", "false"] {
        for extra in ["", "&user_id=1", "&user_id=2"] {
            let body = format!("{}{extra}", form(UNKNOWN, target, "today"));
            let reply = send(
                &router,
                Call::post(SetTaskCompleted::PATH, body).session(&token),
            )
            .await;
            assert!(redirects_to(&reply, expected), "{}", reply.location());
        }
        let malformed = send(
            &router,
            Call::post(
                SetTaskCompleted::PATH,
                form("not-a-handle", target, "today"),
            )
            .session(&token),
        )
        .await;
        assert!(redirects_to(&malformed, expected));
    }
    assert_eq!(completed_of(&storage, &active).await, None);
    assert_eq!(completed_of(&storage, &done).await, done_before);
}

/// TK003-A1: a cut handle or small number is not a handle.
#[tokio::test]
async fn cut_handles_and_numbers_are_task_gone_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    for raw in ["1", "2", &h[1..]] {
        let reply = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(raw, "true", "today")).session(&token),
        )
        .await;
        assert!(
            redirects_to(&reply, "/?view=today&error=task_gone"),
            "{raw}: {}",
            reply.location()
        );
    }
    assert_eq!(completed_of(&storage, &h).await, None);
}

/// TK003-A6: malformed handles redirect with `task_gone`, no 500, no write, the
/// table survives, nothing of the handle is in the URL; an uppercase own handle
/// works.
#[tokio::test]
async fn malformed_handles_are_task_gone_over_http() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    for raw in [
        "".to_string(),
        "x".to_string(),
        "'; DROP TABLE tasks;--".to_string(),
        format!("{{{h}}}"),
        format!("{h}\0"),
        "9".repeat(5000),
    ] {
        let reply = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(&raw, "true", "all")).session(&token),
        )
        .await;
        assert!(
            redirects_to(&reply, "/?view=all&error=task_gone"),
            "{:?}: {:?} {}",
            raw.len(),
            reply.status,
            reply.location()
        );
    }
    assert_eq!(completed_of(&storage, &h).await, None);
    let reply = send(
        &router,
        Call::post(
            SetTaskCompleted::PATH,
            form(&h.to_uppercase(), "true", "all"),
        )
        .session(&token),
    )
    .await;
    assert!(redirects_to(&reply, "/?view=all"), "{}", reply.location());
    assert!(completed_of(&storage, &h).await.is_some());
}

/// TK003-A6: a 1 MB handle is stopped by the body limit: no server error, no write.
#[tokio::test]
async fn oversized_handle_is_rejected() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    let reply = send(
        &router,
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={}&completed=true&view=all", "a".repeat(1_000_000)),
        )
        .session(&token),
    )
    .await;
    assert!(!reply.status.is_server_error(), "{:?}", reply.status);
    assert_eq!(completed_of(&storage, &h).await, None);
}

/// TK003-A6 (framework rule): `completed=maybe` and a missing `completed` do not
/// change any row.
#[tokio::test]
async fn bad_completed_values_change_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let done = add(&storage, "done", None, None).await;
    complete_at(&storage, &done, "2026-11-08 08:00+00").await;
    let active = add(&storage, "active", None, None).await;
    let before = completed_of(&storage, &done).await;
    let router = super::app(&storage);
    for h in [&active, &done] {
        for body in [
            format!("task={h}&completed=maybe&view=all"),
            format!("task={h}&completed=&view=all"),
            format!("task={h}&completed=1&view=all"),
            format!("task={h}&view=all"),
        ] {
            send(
                &router,
                Call::post(SetTaskCompleted::PATH, body).session(&token),
            )
            .await;
        }
    }
    assert_eq!(completed_of(&storage, &done).await, before);
    assert_eq!(completed_of(&storage, &active).await, None);
}

/// TK003-A6: `completed=maybe` gives no 500 as a plain form post: the
/// framework rejects it before the function runs.
#[tokio::test]
async fn completed_maybe_does_not_give_a_server_error() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let reply = send(
        &super::app(&storage),
        Call::post(
            SetTaskCompleted::PATH,
            format!("task={h}&completed=maybe&view=all"),
        )
        .session(&token),
    )
    .await;
    assert_ne!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// TK003-A3: no cookie, malformed cookie, unknown token, replay after logout and
/// an expired session: redirect to `/login`, no row changed.
#[tokio::test]
async fn check_without_a_valid_session_redirects_to_login() {
    let storage = Storage::in_memory();
    let cookies = invalid_cookies(&storage).await;
    let done = add(&storage, "done", None, None).await;
    complete_at(&storage, &done, "2026-11-08 08:00+00").await;
    let active = add(&storage, "active", None, None).await;
    let before = completed_of(&storage, &done).await;
    let router = super::app(&storage);
    for cookie in cookies {
        for (h, target) in [(&active, "true"), (&done, "false")] {
            let mut call = Call::post(SetTaskCompleted::PATH, form(h, target, "all"));
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            let reply = send(&router, call).await;
            assert!(
                redirects_to(&reply, "/login"),
                "{cookie:?}: {:?} {}",
                reply.status,
                reply.location()
            );
        }
    }
    assert_eq!(completed_of(&storage, &active).await, None);
    assert_eq!(completed_of(&storage, &done).await, before);
}

/// TK003-A2: a foreign, `null`, malformed or missing `Origin` gives `?error=origin`
/// and no row changes, even with a valid session and a valid handle.
#[tokio::test]
async fn foreign_null_or_missing_origin_is_rejected() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    for origin in [
        Some("https://evil.example"),
        Some("null"),
        Some("app.test"),
        Some("http://app.test.evil.io"),
        None,
    ] {
        let reply = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(&h, "true", "all"))
                .session(&token)
                .origin(origin),
        )
        .await;
        assert!(
            redirects_to(&reply, "/?view=all&error=origin"),
            "{origin:?}: {:?} {}",
            reply.status,
            reply.location()
        );
        assert!(!reply.location().contains(&h));
    }
    assert_eq!(completed_of(&storage, &h).await, None);
}

/// VL001-A2: a hostile `view` redirects to `view=today` on success and failure.
#[tokio::test]
async fn hostile_view_redirects_to_today() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let h = add(&storage, "x", None, None).await;
    let router = super::app(&storage);
    for view in ["zzz", "ALL", "<script>", "//evil.example", "", "all OR 1=1"] {
        let ok = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(&h, "true", view)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&ok, "/?view=today"),
            "{view}: {}",
            ok.location()
        );
        let gone = send(
            &router,
            Call::post(SetTaskCompleted::PATH, form(UNKNOWN, "true", view)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&gone, "/?view=today&error=task_gone"),
            "{view}"
        );
    }
}
