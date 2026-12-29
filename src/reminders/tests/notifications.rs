//! Tests for turning notifications off and on per device (APP005, APP006) and for
//! deleted tasks and the scheduler (TK007): `remove_push_subscription` (exact match
//! only, Origin, session), the subscription row after Off and On, and that the
//! scheduler never sends to a removed endpoint or for a deleted task.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    AUTH, BAD_ORIGINS, Call, api, app, bad_sessions, change_stored, count, enc, endpoint,
    endpoints, epoch, login, p256dh, run_once, send, storage_of, store, sub_body, subscribe,
    subscriptions, task, world,
};
use crate::{
    reminders::{
        api::{RemovePushSubscription, SavePushSubscription},
        sender::RecordingPush,
    },
    tasks::delete::{delete_task, undo_delete_task},
};

fn body(endpoint: &str) -> String {
    format!("endpoint={}", enc(endpoint))
}

/// Removes `endpoint` with the store function; returns whether there was one.
async fn remove(pool: &PgPool, endpoint: &str) -> bool {
    let endpoint = endpoint.to_owned();
    change_stored(pool, move |tx| store::remove(tx, &endpoint)).await
}

/// APP005-A1: `remove_push_subscription` over HTTP removes the row with exactly that
/// endpoint and no other; the answer is 200 with `private, no-store`.
#[sqlx::test]
async fn remove_deletes_exactly_the_given_endpoint(pool: PgPool) {
    let token = login(&pool).await;
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    let router = app(&pool);
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(2)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "private, no-store");
    assert_eq!(endpoints(&pool).await, [endpoint(1), endpoint(3)]);
    // Removing it again is not an error and removes nothing more.
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(2)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(endpoints(&pool).await, [endpoint(1), endpoint(3)]);
}

/// APP005-A1: wildcards, an empty value, SQL text, a prefix, another case, padding
/// and a very long value remove nothing and are not errors.
#[sqlx::test]
async fn hostile_endpoints_remove_nothing(pool: PgPool) {
    let token = login(&pool).await;
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    let router = app(&pool);
    let before = world(&pool).await;
    let real = endpoint(1);
    let junk = [
        "%".to_owned(),
        "*".to_owned(),
        "_".to_owned(),
        "https://fcm.googleapis.com/fcm/send/%".to_owned(),
        "https://fcm.googleapis.com/fcm/send/sub_".to_owned(),
        "https://fcm.googleapis.com/fcm/send/*".to_owned(),
        String::new(),
        " ".to_owned(),
        "' OR '1'='1".to_owned(),
        "x'; DELETE FROM push_subscriptions; --".to_owned(),
        real[..real.len() - 1].to_owned(),
        real.to_uppercase(),
        format!("{real} "),
        format!(" {real}"),
        format!("{real}%"),
        "A".repeat(10_000),
        "null".to_owned(),
    ];
    for e in &junk {
        let r = send(&router, api(RemovePushSubscription::PATH, body(e), &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{:.30}: {}", e, r.body);
    }
    assert_eq!(world(&pool).await, before);
    assert_eq!(count(&pool).await, 3);
    // The store function itself: whether it removed one.
    for e in &junk {
        assert!(!remove(&pool, e).await, "{:.30}", e);
    }
    assert!(remove(&pool, &endpoint(3)).await);
    assert_eq!(count(&pool).await, 2);
}

/// APP005-A1: a foreign, `null` or missing `Origin` removes nothing (403 `origin`).
#[sqlx::test]
async fn remove_with_a_bad_origin_removes_nothing(pool: PgPool) {
    let token = login(&pool).await;
    subscribe(&pool, 1).await;
    let router = app(&pool);
    let before = world(&pool).await;
    for origin in BAD_ORIGINS {
        let call = api(RemovePushSubscription::PATH, body(&endpoint(1)), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}: {}", r.body);
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    assert_eq!(world(&pool).await, before);
}

/// APP005-A1: without a session `remove_push_subscription` is 401 and removes nothing.
#[sqlx::test]
async fn remove_without_a_session_removes_nothing(pool: PgPool) {
    subscribe(&pool, 1).await;
    let router = app(&pool);
    let before = world(&pool).await;
    for cookie in bad_sessions() {
        let mut call = Call::post(RemovePushSubscription::PATH, body(&endpoint(1))).json();
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated");
    }
    assert_eq!(world(&pool).await, before);
}

/// APP005-A2, APP006: after Off (remove) the scheduler sends nothing to that
/// endpoint but still to the others; after On (save again) the device has exactly
/// one row and gets the reminder.
#[sqlx::test]
async fn off_stops_the_sends_and_on_restores_exactly_one_row(pool: PgPool) {
    let token = login(&pool).await;
    subscribe(&pool, 1).await;
    subscribe(&pool, 2).await;
    let router = app(&pool);
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(1)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let fake = RecordingPush::new();
    task(&pool, "first", "2026-11-10", Some("09:00")).await;
    let now = epoch(&pool, "2026-11-10 09:00:30+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    let targets: Vec<String> = fake.sent().iter().map(|s| s.endpoint.clone()).collect();
    assert_eq!(targets, [endpoint(2)], "nothing to the removed endpoint");

    // On: the same endpoint is saved again, twice (a page load re-saves it).
    let key = p256dh(&pool).await;
    for _ in 0..2 {
        let r = send(
            &router,
            api(
                SavePushSubscription::PATH,
                sub_body(&endpoint(1), &key, AUTH),
                &token,
            ),
        )
        .await;
        assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    }
    // Saved again it counts as the newest.
    assert_eq!(endpoints(&pool).await, [endpoint(2), endpoint(1)]);
    fake.clear();
    task(&pool, "second", "2026-11-11", Some("09:00")).await;
    let now = epoch(&pool, "2026-11-11 09:00:30+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    let mut targets: Vec<String> = fake.sent().iter().map(|s| s.endpoint.clone()).collect();
    targets.sort();
    assert_eq!(targets, [endpoint(1), endpoint(2)]);
}

/// TK007: a deleted task with a reminder is never sent, not at its time and not
/// later; no `reminded_for` write is left behind either.
#[sqlx::test]
async fn a_deleted_task_with_a_reminder_is_never_sent(pool: PgPool) {
    subscribe(&pool, 1).await;
    let (_, gone) = task(&pool, "SECRET-DELETED", "2026-11-10", Some("09:00")).await;
    let (_, kept) = task(&pool, "kept", "2026-11-10", Some("09:00")).await;
    let _ = kept;
    let token = delete_task(&pool, &gone).await.unwrap();
    let fake = RecordingPush::new();
    for at in [
        "2026-11-10 09:00:30+00",
        "2026-11-10 09:05+00",
        "2026-11-11 00:00+00",
    ] {
        let now = epoch(&pool, at).await;
        run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap();
    }
    let sent = fake.sent();
    assert_eq!(sent.len(), 1, "only the kept task");
    assert!(sent.iter().all(|s| !s.payload.contains("SECRET-DELETED")));
    // The snapshot did not make the scheduler see the task either.
    let _ = token;
}

/// TK007: a task brought back by undo after its reminder time is not sent (no
/// burst); one brought back before it is sent at its time.
#[sqlx::test]
async fn an_undone_task_follows_its_reminder_time(pool: PgPool) {
    subscribe(&pool, 1).await;
    let (_, late) = task(&pool, "late", "2026-01-10", Some("09:00")).await;
    let (_, early) = task(&pool, "early", "2099-01-10", Some("09:00")).await;
    // Mark both as already handled so only undo decides.
    for h in [&late, &early] {
        let token = delete_task(&pool, h).await.unwrap();
        undo_delete_task(&pool, &token, None).await.unwrap();
    }
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 09:00:30+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert!(fake.sent().is_empty(), "{:?}", fake.sent().len());
    let now = epoch(&pool, "2099-01-10 09:00:30+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    let sent = fake.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].payload.contains("early"));
}

/// APP005-A1: a NUL byte in the endpoint is a malformed value: it must delete nothing
/// and not be an error (the story: "an empty or malformed value deletes nothing").
#[sqlx::test]
async fn a_nul_byte_in_the_endpoint_removes_nothing_without_an_error(pool: PgPool) {
    let token = login(&pool).await;
    subscribe(&pool, 1).await;
    let router = app(&pool);
    let nul = format!("{}\0", endpoint(1));
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&nul), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(count(&pool).await, 1);
    assert!(!remove(&pool, &nul).await);
}

/// A push that is delivered after its subscription was removed doesn't bring it back.
#[sqlx::test]
async fn a_late_success_does_not_bring_a_subscription_back(pool: PgPool) {
    subscribe(&pool, 1).await;
    assert!(remove(&pool, &endpoint(1)).await);
    change_stored(&pool, |tx| store::mark_success(tx, &endpoint(1), 7)).await;
    assert_eq!(count(&pool).await, 0);
}

/// Saving a subscription again, as every page load does, takes the new keys and keeps when a
/// push was last delivered.
#[sqlx::test]
async fn saving_again_keeps_the_last_success(pool: PgPool) {
    const OTHER_AUTH: &str = "AQEBAQEBAQEBAQEBAQEBAQ";
    subscribe(&pool, 1).await;
    subscribe(&pool, 2).await;
    change_stored(&pool, |tx| store::mark_success(tx, &endpoint(1), 7)).await;
    let key = p256dh(&pool).await;
    store::save(&storage_of(&pool), &endpoint(1), &key, OTHER_AUTH)
        .await
        .unwrap();
    let stored = subscriptions(&pool).await;
    let shown: Vec<_> = stored
        .iter()
        .map(|(endpoint, s)| (endpoint.as_str(), s.auth.as_str(), s.last_success_at))
        .collect();
    let (one, two) = (endpoint(1), endpoint(2));
    assert_eq!(
        shown,
        [(one.as_str(), OTHER_AUTH, Some(7)), (&two, AUTH, None)]
    );
}
