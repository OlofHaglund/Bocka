//! HTTP tests for creating tasks (TK001): form posts to `create_task` through the
//! real router.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{BODY_LIMIT, Call, all_tasks, enc, invalid_cookies, login, redirects_to, send};
use crate::tasks::{
    api::CreateTask,
    tests::{backdate, count, seed, seed_completed},
};

/// A complete create form body.
fn form(title: &str, due: &str, start: &str, view: &str) -> String {
    format!(
        "title={}&due_date={}&start_date={}&view={}",
        enc(title),
        enc(due),
        enc(start),
        enc(view)
    )
}

/// TK001, views.md: a plain form post with the right `Origin` creates the task
/// for the session user (trimmed title) and redirects to `/?view=<view>`.
#[sqlx::test]
async fn form_post_creates_the_task_and_redirects_to_the_view(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for view in ["today", "tomorrow", "all"] {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, form("  buy milk  ", "", "", view)).session(&token),
        )
        .await;
        let want = format!("/?view={view}");
        assert!(
            redirects_to(&reply, &want),
            "{view}: {:?} {}",
            reply.status,
            reply.location()
        );
    }
    let titles: Vec<String> = sqlx::query_scalar("SELECT title FROM tasks")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(titles, ["buy milk"; 3]);
}

/// TK001 validation: dates are stored when posted, null when not, and
/// `completed_at` is null.
#[sqlx::test]
async fn posted_dates_are_stored(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for (title, due, start) in [
        ("both", "2026-11-20", "2026-11-10"),
        ("neither", "", ""),
        ("due only", "2026-11-20", ""),
    ] {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, form(title, due, start, "all")).session(&token),
        )
        .await;
        assert!(redirects_to(&reply, "/?view=all"), "{}", reply.location());
    }
    /// Title, due date, start date, completion time.
    type Row = (String, Option<String>, Option<String>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT title, due_date::text, start_date::text, completed_at::text
           FROM tasks ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let s = |v: &str| Some(v.to_string());
    assert_eq!(
        rows,
        [
            ("both".into(), s("2026-11-20"), s("2026-11-10"), None),
            ("neither".into(), None, None, None),
            ("due only".into(), s("2026-11-20"), None, None),
        ]
    );
}

/// TK001: extra fields `user_id`, `id` and `owner` are ignored: the task is created
/// like any other and nothing in the row comes from them.
#[sqlx::test]
async fn injected_user_id_field_is_ignored(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for extra in ["&user_id=1", "&owner=1&user_id=1&id=1", "&user_id=2"] {
        let body = format!("{}{extra}", form("hello", "", "", "today"));
        let reply = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
        assert!(
            redirects_to(&reply, "/?view=today"),
            "{:?} {}",
            reply.status,
            reply.location()
        );
    }
    assert_eq!(count(&pool).await, 3);
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM tasks ORDER BY id")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(ids.len(), 3);
    assert!(
        ids.windows(2).all(|w| w[0] < w[1]),
        "ids are the table's own"
    );
}

/// TK001-A9: extra `completed_at` and `public_id` fields are ignored: no 500,
/// `completed_at` stays null and `public_id` is server-generated.
#[sqlx::test]
async fn extra_completed_at_and_public_id_fields_are_ignored(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let forged = "11111111-1111-4111-8111-111111111111";
    let body = format!(
        "{}&completed_at=2026-01-01T00:00:00Z&public_id={forged}",
        form("x", "", "", "today")
    );
    let reply = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
    assert!(redirects_to(&reply, "/?view=today"), "{:?}", reply.status);
    let (completed, handle): (Option<String>, String) =
        sqlx::query_as("SELECT completed_at::text, public_id::text FROM tasks")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(completed, None);
    assert_ne!(handle, forged);
}

/// TK001-A3: no cookie, a malformed cookie, an unknown token, a token replayed
/// after logout and an expired session: nothing is written, the reply redirects
/// to `/login`, never a 500.
#[sqlx::test]
async fn create_without_a_valid_session_redirects_to_login(pool: PgPool) {
    let cookies = invalid_cookies(&pool).await;
    let router = super::app(&pool);
    for cookie in cookies {
        let mut call = Call::post(CreateTask::PATH, form("sneaky", "", "", "all"));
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
    assert_eq!(all_tasks(&pool).await, 0);
}

/// TK001-A4: a foreign, `null`, malformed or missing `Origin` is rejected with
/// `?error=origin` (and the canonical view); no row is written even with a valid
/// session.
#[sqlx::test]
async fn foreign_null_or_missing_origin_is_rejected(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let origins = [
        Some("https://evil.example"),
        Some("null"),
        Some("app.test"),
        Some("http://app.test.evil.io"),
        None,
    ];
    for origin in origins {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, form("csrf", "", "", "all"))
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
    }
    assert_eq!(all_tasks(&pool).await, 0);
}

/// TK001-A4: the Origin check also runs without a session (no 500, no row).
#[sqlx::test]
async fn origin_is_checked_before_the_session(pool: PgPool) {
    let router = super::app(&pool);
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, form("x", "", "", "today"))
            .origin(Some("https://evil.example")),
    )
    .await;
    assert!(
        redirects_to(&reply, "/?view=today&error=origin"),
        "{}",
        reply.location()
    );
    assert_eq!(all_tasks(&pool).await, 0);
}

/// TK001-A6: failures redirect to `/?view=<view>&error=<code>`, write nothing,
/// and the title text never appears in the redirect URL.
#[sqlx::test]
async fn failed_create_redirects_with_only_the_code(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let secret = format!("SECRETMARK{}", "z".repeat(150));
    let long = format!("{secret}{}", "z".repeat(60));
    let cases = [
        ("", "title_empty"),
        ("   ", "title_empty"),
        (long.as_str(), "title_long"),
        ("a\nb", "title_chars"),
        ("a\0b", "title_chars"),
        ("\u{202E}evil", "title_chars"),
    ];
    for (title, code) in cases {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, form(title, "", "", "tomorrow")).session(&token),
        )
        .await;
        let want = format!("/?view=tomorrow&error={code}");
        assert!(
            redirects_to(&reply, &want),
            "{code}: {:?} {}",
            reply.status,
            reply.location()
        );
        assert!(!reply.location().contains("SECRETMARK"));
    }
    assert_eq!(all_tasks(&pool).await, 0);
}

/// TK001-A9: hostile `due_date` or `start_date` values give `date_invalid`, write
/// nothing, return no 500, and the value is not in the URL.
#[sqlx::test]
async fn hostile_dates_redirect_with_date_invalid(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let hostile = [
        "2026-02-30",
        "2026-13-01",
        "2026-1-5",
        "٢٠٢٦-٠١-٠١",
        "99999-01-01",
        "+2026-01-01",
        "2026-01-01 25:00",
        "2026-01-01\0",
        "'; DROP TABLE tasks;--",
        "<script>",
    ];
    for raw in hostile {
        for (due, start) in [(raw, ""), ("", raw)] {
            let reply = send(
                &router,
                Call::post(CreateTask::PATH, form("t", due, start, "today")).session(&token),
            )
            .await;
            assert!(
                redirects_to(&reply, "/?view=today&error=date_invalid"),
                "{raw:?}: {:?} {}",
                reply.status,
                reply.location()
            );
        }
    }
    for raw in ["0000-01-01", "1999-12-31", "2101-01-01"] {
        let reply = send(
            &router,
            Call::post(CreateTask::PATH, form("t", raw, "", "today")).session(&token),
        )
        .await;
        assert!(
            redirects_to(&reply, "/?view=today&error=date_range"),
            "{raw}: {}",
            reply.location()
        );
    }
    let reply = send(
        &router,
        Call::post(
            CreateTask::PATH,
            form("t", "2026-11-08", "2026-11-09", "today"),
        )
        .session(&token),
    )
    .await;
    assert!(
        redirects_to(&reply, "/?view=today&error=date_order"),
        "{}",
        reply.location()
    );
    assert_eq!(all_tasks(&pool).await, 0);
    // The table is intact and still accepts a good task.
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, form("fine", "2026-11-08", "", "today")).session(&token),
    )
    .await;
    assert!(redirects_to(&reply, "/?view=today"));
    assert_eq!(all_tasks(&pool).await, 1);
}

/// TK001-A6, A9: bodies over the limit (1 MB title or 1 MB date) are stopped
/// before anything is stored, with no server error.
#[sqlx::test]
async fn oversized_bodies_are_rejected_and_nothing_is_stored(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let bodies = [
        format!(
            "title={}&due_date=&start_date=&view=today",
            "x".repeat(1_000_000)
        ),
        format!(
            "title=t&due_date={}&start_date=&view=today",
            "1".repeat(1_000_000)
        ),
        format!(
            "title=t&due_date=&start_date=&view={}",
            "a".repeat(BODY_LIMIT + 1)
        ),
    ];
    for body in bodies {
        let reply = send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
        assert!(
            reply.status.is_client_error() || reply.status.is_redirection(),
            "{:?}",
            reply.status
        );
        assert!(!reply.status.is_server_error());
    }
    assert_eq!(all_tasks(&pool).await, 0);
}

/// TK001-A9: repeated or missing fields write nothing wrong: whatever the status,
/// any stored row has the first value of the repeated field and `completed_at`
/// null.
#[sqlx::test]
async fn repeated_and_missing_fields_never_store_wrong_data(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for body in [
        "title=t&due_date=2026-01-01&due_date=2026-12-31&start_date=&view=today",
        "title=t&due_date=a&due_date=b&start_date=&view=today",
        "title=t&title=u&due_date=&start_date=&view=today",
        "title=t&due_date=&start_date=&view=today&view=all",
        "title=t&due_date=&start_date=",
        "title=t",
        "",
        "due_date=2026-01-01",
    ] {
        send(&router, Call::post(CreateTask::PATH, body).session(&token)).await;
    }
    let rows: Vec<(String, Option<String>, Option<String>)> =
        sqlx::query_as("SELECT title, due_date::text, completed_at::text FROM tasks")
            .fetch_all(&pool)
            .await
            .unwrap();
    for (title, due, completed) in rows {
        assert_eq!(title, "t");
        assert!(
            due.is_none() || due.as_deref() == Some("2026-01-01"),
            "{due:?}"
        );
        assert_eq!(completed, None);
    }
}

/// TK001-A9: repeated fields (`due_date=a&due_date=b`) give no 500 (spec: "no 500";
/// GAP-49 records that the framework answers 500 before the function runs).
#[sqlx::test]
async fn repeated_fields_do_not_give_a_server_error(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let reply = send(
        &router,
        Call::post(
            CreateTask::PATH,
            "title=t&due_date=2026-01-01&due_date=2026-12-31&start_date=&view=today",
        )
        .session(&token),
    )
    .await;
    assert_ne!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// TK001-A9: a missing field gives no 500 (spec: "an extra or missing field gives no
/// write or a normal error code").
#[sqlx::test]
async fn missing_fields_do_not_give_a_server_error(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, "title=t").session(&token),
    )
    .await;
    assert_ne!(reply.status, StatusCode::INTERNAL_SERVER_ERROR);
}

/// VL001-A2: an unknown, hostile or padded `view` redirects to `view=today` and is
/// never echoed, on success and on failure.
#[sqlx::test]
async fn hostile_view_values_redirect_to_today(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    let long = "a".repeat(8000);
    for view in [
        "zzz",
        "Today",
        "ALL",
        " all",
        "all OR 1=1",
        "user:5",
        "../..",
        "\0",
        "<script>alert(1)</script>",
        "https://evil.example/",
        "//evil.example",
        "",
        long.as_str(),
    ] {
        let ok = send(
            &router,
            Call::post(CreateTask::PATH, form("t", "", "", view)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&ok, "/?view=today"),
            "{:?}: {}",
            view.len(),
            ok.location()
        );
        let bad = send(
            &router,
            Call::post(CreateTask::PATH, form("", "", "", view)).session(&token),
        )
        .await;
        assert!(
            redirects_to(&bad, "/?view=today&error=title_empty"),
            "{:?}: {}",
            view.len(),
            bad.location()
        );
    }
    // Also the origin failure and the missing session use the canonical view.
    let reply = send(
        &router,
        Call::post(CreateTask::PATH, form("t", "", "", "<script>"))
            .session(&token)
            .origin(Some("https://evil.example")),
    )
    .await;
    assert!(redirects_to(&reply, "/?view=today&error=origin"));
}

/// TK001-A7, A8 over HTTP: the 21st post in a minute redirects with `task_rate`;
/// at 500 active tasks the redirect is `task_limit`; at 2000 tasks `task_total`.
#[sqlx::test]
async fn rate_cap_and_total_errors_surface_as_redirect_codes(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for i in 0..20 {
        let r = send(
            &router,
            Call::post(CreateTask::PATH, form(&format!("t{i}"), "", "", "all")).session(&token),
        )
        .await;
        assert!(redirects_to(&r, "/?view=all"), "{i}: {}", r.location());
    }
    let r = send(
        &router,
        Call::post(CreateTask::PATH, form("over", "", "", "all")).session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=all&error=task_rate"),
        "{}",
        r.location()
    );
    backdate(&pool).await;
    seed(&pool, 480, "old").await;
    let r = send(
        &router,
        Call::post(CreateTask::PATH, form("full", "", "", "today")).session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=today&error=task_limit"),
        "{}",
        r.location()
    );
    assert_eq!(count(&pool).await, 500);

    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    seed_completed(&pool, 2000, "done").await;
    let r = send(
        &router,
        Call::post(CreateTask::PATH, form("more", "", "", "today")).session(&token),
    )
    .await;
    assert!(
        redirects_to(&r, "/?view=today&error=task_total"),
        "{}",
        r.location()
    );
    assert_eq!(count(&pool).await, 2000);
}
