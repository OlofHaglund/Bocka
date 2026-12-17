//! HTTP tests for delaying a task (TK011): `delay_task` through the real router
//! (Origin, session, the `tz` cookie, status codes, nothing written on errors) and
//! the delay dialog in the home page. The rules are in `tests/delay.rs`. The menu
//! items and the calendar are drawn in the browser only.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    BAD_ORIGINS, Call, api, db_date, enc, invalid_cookies, login, pages::markup, send, world,
};
use crate::tasks::{
    delay_api::DelayTask,
    tests::{UNKNOWN, add, complete_at, snapshot},
};

/// The body of a `delay_task` call.
fn body(task: &str, to: &str) -> String {
    format!("task={}&to={}", enc(task), enc(to))
}

/// TK011, A4: `tomorrow` is counted in the zone of the `tz` cookie (two zones that
/// are never on the same day); the answer is the new due date as a JSON string.
#[sqlx::test]
async fn tomorrow_uses_the_owners_zone(pool: PgPool) {
    let token = login(&pool).await;
    let router = super::app(&pool);
    for zone in ["Pacific/Kiritimati", "Pacific/Pago_Pago"] {
        let (_, h) = add(&pool, "t", None, None).await;
        let earliest = db_date(&pool, zone, 1).await;
        let r = send(
            &router,
            api(DelayTask::PATH, body(&h, "tomorrow"), &token).tz(zone),
        )
        .await;
        // Midnight may pass during the call.
        let latest = db_date(&pool, zone, 1).await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
        let due: String = serde_json::from_str(&r.body).unwrap();
        assert!(due == earliest || due == latest, "{zone}: {due}");
        assert_eq!(snapshot(&pool, &h).await.due, Some(due));
    }
}

/// TK011-A2: a foreign, `null` or missing `Origin` is 403 `origin`; without a valid
/// session 401 `unauthenticated`; nothing is written.
#[sqlx::test]
async fn delay_needs_origin_and_session(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "t", None, None).await;
    let cookies = invalid_cookies(&pool).await;
    let before = world(&pool).await;
    let router = super::app(&pool);
    for body in [body(&h, "tomorrow"), body(&h, "2100-01-01")] {
        for origin in BAD_ORIGINS {
            let call = api(DelayTask::PATH, body.clone(), &token).origin(origin);
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}");
            assert_eq!(r.body, "ServerError|origin", "{origin:?}");
        }
        for cookie in &cookies {
            let mut call = Call::post(DelayTask::PATH, body.clone()).json();
            if let Some(c) = cookie {
                call = call.cookie(c.clone());
            }
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated", "{cookie:?}");
        }
    }
    assert_eq!(world(&pool).await, before);
}

/// TK011-A3: refusals carry only their code, 404 for handles and 400 for the rest;
/// nothing is written.
#[sqlx::test]
async fn delay_errors_have_their_status_and_code(pool: PgPool) {
    let token = login(&pool).await;
    let (_, h) = add(&pool, "SECRET", Some("2099-01-01"), None).await;
    let (_, starts) = add(&pool, "SECRET", None, Some("2099-01-01")).await;
    let (id, done) = add(&pool, "SECRET", None, None).await;
    complete_at(&pool, id, "now").await;
    let id = id.to_string();
    let before = world(&pool).await;
    let router = super::app(&pool);
    let bad = StatusCode::BAD_REQUEST;
    for (task, to, status, want) in [
        (h.as_str(), "tomorrow", bad, "delay_date"),
        (&h, "2000-01-01", bad, "delay_date"),
        (&h, "2026-02-30", bad, "date_invalid"),
        (&h, "<b>", bad, "date_invalid"),
        (&h, "", bad, "date_invalid"),
        (&h, "9999-01-01", bad, "date_range"),
        (&starts, "tomorrow", bad, "date_order"),
        (&done, "tomorrow", bad, "delay_done"),
        (UNKNOWN, "tomorrow", StatusCode::NOT_FOUND, "task_gone"),
        ("abc", "tomorrow", StatusCode::NOT_FOUND, "task_gone"),
        (&id, "tomorrow", StatusCode::NOT_FOUND, "task_gone"),
    ] {
        let r = send(&router, api(DelayTask::PATH, body(task, to), &token)).await;
        assert_eq!(r.status, status, "{want} {to:?}");
        assert_eq!(r.body, format!("ServerError|{want}"), "{to:?}");
    }
    assert_eq!(world(&pool).await, before);
}

/// TK011: the home page has the (closed) delay dialog, named for screen readers.
#[sqlx::test]
async fn home_page_has_the_delay_dialog(pool: PgPool) {
    let token = login(&pool).await;
    add(&pool, "t", None, None).await;
    let router = super::app(&pool);
    let page = send(&router, Call::get("/?view=all").session(&token)).await;
    assert_eq!(page.status, StatusCode::OK);
    let html = markup(&page.body);
    let at = html
        .find("<dialog aria-label=\"Delay task\"")
        .expect("delay dialog");
    let dialog = &html[at..at + html[at..].find("</dialog>").unwrap()];
    assert!(dialog.contains("Delay to…"), "{dialog}");
    assert!(!dialog[..dialog.find('>').unwrap()].contains(" open"));
}
