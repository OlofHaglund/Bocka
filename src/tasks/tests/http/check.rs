//! HTTP tests for checking tasks (TK003): form posts to `set_task_completed`
//! through the real router.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{Call, enc, invalid_cookies, login, redirects_to, send};
use crate::tasks::{
    api::SetTaskCompleted,
    tests::{add, complete_at, completed_of},
};

/// A complete check form body.
fn form(task: &str, completed: &str, view: &str) -> String {
    format!(
        "task={}&completed={}&view={}",
        enc(task),
        enc(completed),
        enc(view)
    )
}

/// A well-formed handle that belongs to no task.
const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

/// TK003: a form post checks, then unchecks, the task and redirects to the view.
#[sqlx::test]
async fn form_post_checks_and_unchecks(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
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
        assert_eq!(completed_of(&pool, &h).await.is_some(), completed == "true");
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
#[sqlx::test]
async fn unknown_handle_is_task_gone_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, active) = add(&pool, "active", None, None).await;
    let (id, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let done_before = completed_of(&pool, &done).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &active).await, None);
    assert_eq!(completed_of(&pool, &done).await, done_before);
}

/// TK003-A1: a database id or small number is not a handle.
#[sqlx::test]
async fn database_ids_are_task_gone_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (id, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
    for raw in ["1", "2", id.to_string().as_str()] {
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
    assert_eq!(completed_of(&pool, &h).await, None);
}

/// TK003-A6: malformed handles redirect with `task_gone`, no 500, no write, the
/// table survives, nothing of the handle is in the URL; an uppercase own handle
/// works.
#[sqlx::test]
async fn malformed_handles_are_task_gone_over_http(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &h).await, None);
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
    assert!(completed_of(&pool, &h).await.is_some());
}

/// TK003-A6: a 1 MB handle is stopped by the body limit: no server error, no write.
#[sqlx::test]
async fn oversized_handle_is_rejected(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &h).await, None);
}

/// TK003-A6 (framework rule): `completed=maybe` and a missing `completed` do not
/// change any row.
#[sqlx::test]
async fn bad_completed_values_change_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let (id, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let (_, active) = add(&pool, "active", None, None).await;
    let before = completed_of(&pool, &done).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &done).await, before);
    assert_eq!(completed_of(&pool, &active).await, None);
}

/// TK003-A6: `completed=maybe` gives no 500 (spec says the framework rejects it
/// before the function runs: "no write"; GAP-49 records HTTP 500 for it, which
/// the spec for TK001 forbids for malformed forms).
#[sqlx::test]
async fn completed_maybe_does_not_give_a_server_error(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let reply = send(
        &super::app(&pool),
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
#[sqlx::test]
async fn check_without_a_valid_session_redirects_to_login(pool: PgPool) {
    let cookies = invalid_cookies(&pool).await;
    let (id, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let (_, active) = add(&pool, "active", None, None).await;
    let before = completed_of(&pool, &done).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &active).await, None);
    assert_eq!(completed_of(&pool, &done).await, before);
}

/// TK003-A2: a foreign, `null`, malformed or missing `Origin` gives `?error=origin`
/// and no row changes, even with a valid session and a valid handle.
#[sqlx::test]
async fn foreign_null_or_missing_origin_is_rejected(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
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
    assert_eq!(completed_of(&pool, &h).await, None);
}

/// VL001-A2: a hostile `view` redirects to `view=today` on success and failure.
#[sqlx::test]
async fn hostile_view_redirects_to_today(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "x", None, None).await;
    let router = super::app(&pool);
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
