//! Tests for turning notifications off and on per device (APP005, APP006) and for
//! deleted tasks and the scheduler (TK007): `remove_push_subscription` (exact match
//! only, Origin, session), the subscription row after Off and On, and that the
//! scheduler never sends to a removed endpoint or for a deleted task.

use crate::storage::file::Storage;
use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{
    AUTH, BAD_ORIGINS, Call, api, app, bad_sessions, change_stored, count, enc, endpoint,
    endpoints, epoch, login, p256dh, run_once, send, store, sub_body, subscribe, subscriptions,
    task, world,
};
use crate::{
    auth::tests::data::{delete_task, undo_delete_task},
    reminders::{
        api::{RemovePushSubscription, SavePushSubscription},
        sender::RecordingPush,
    },
};

fn body(endpoint: &str) -> String {
    format!("endpoint={}", enc(endpoint))
}

/// Removes `endpoint` with the store function; returns whether there was one.
async fn remove(storage: &Storage, endpoint: &str) -> bool {
    let endpoint = endpoint.to_owned();
    change_stored(storage, move |tx| store::remove(tx, &endpoint)).await
}

/// APP005-A1: `remove_push_subscription` over HTTP removes the row with exactly that
/// endpoint and no other; the answer is 200 with `private, no-store`.
#[tokio::test]
async fn remove_deletes_exactly_the_given_endpoint() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    for n in 1..=3 {
        subscribe(&storage, n).await;
    }
    let router = app(&storage);
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(2)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "private, no-store");
    assert_eq!(endpoints(&storage).await, [endpoint(1), endpoint(3)]);
    // Removing it again is not an error and removes nothing more.
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(2)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(endpoints(&storage).await, [endpoint(1), endpoint(3)]);
}

/// APP005-A1: wildcards, an empty value, SQL text, a prefix, another case, padding
/// and a very long value remove nothing and are not errors.
#[tokio::test]
async fn hostile_endpoints_remove_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    for n in 1..=3 {
        subscribe(&storage, n).await;
    }
    let router = app(&storage);
    let before = world(&storage).await;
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
    assert_eq!(world(&storage).await, before);
    assert_eq!(count(&storage).await, 3);
    // The store function itself: whether it removed one.
    for e in &junk {
        assert!(!remove(&storage, e).await, "{:.30}", e);
    }
    assert!(remove(&storage, &endpoint(3)).await);
    assert_eq!(count(&storage).await, 2);
}

/// APP005-A1: a foreign, `null` or missing `Origin` removes nothing (403 `origin`).
#[tokio::test]
async fn remove_with_a_bad_origin_removes_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    subscribe(&storage, 1).await;
    let router = app(&storage);
    let before = world(&storage).await;
    for origin in BAD_ORIGINS {
        let call = api(RemovePushSubscription::PATH, body(&endpoint(1)), &token).origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}: {}", r.body);
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// APP005-A1: without a session `remove_push_subscription` is 401 and removes nothing.
#[tokio::test]
async fn remove_without_a_session_removes_nothing() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let router = app(&storage);
    let before = world(&storage).await;
    for cookie in bad_sessions() {
        let mut call = Call::post(RemovePushSubscription::PATH, body(&endpoint(1))).json();
        if let Some(c) = &cookie {
            call = call.cookie(c.clone());
        }
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated");
    }
    assert_eq!(world(&storage).await, before);
}

/// APP005-A2, APP006: after Off (remove) the scheduler sends nothing to that
/// endpoint but still to the others; after On (save again) the device has exactly
/// one row and gets the reminder.
#[tokio::test]
async fn off_stops_the_sends_and_on_restores_exactly_one_row() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    subscribe(&storage, 1).await;
    subscribe(&storage, 2).await;
    let router = app(&storage);
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&endpoint(1)), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    let fake = RecordingPush::new();
    task(&storage, "first", "2026-11-10", Some("09:00")).await;
    let now = epoch("2026-11-10 09:00:30+00");
    run_once(&storage, &fake, now).await.unwrap();
    let targets: Vec<String> = fake.sent().iter().map(|s| s.endpoint.clone()).collect();
    assert_eq!(targets, [endpoint(2)], "nothing to the removed endpoint");

    // On: the same endpoint is saved again, twice (a page load re-saves it).
    let key = p256dh(&storage).await;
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
    assert_eq!(endpoints(&storage).await, [endpoint(2), endpoint(1)]);
    fake.clear();
    task(&storage, "second", "2026-11-11", Some("09:00")).await;
    let now = epoch("2026-11-11 09:00:30+00");
    run_once(&storage, &fake, now).await.unwrap();
    let mut targets: Vec<String> = fake.sent().iter().map(|s| s.endpoint.clone()).collect();
    targets.sort();
    assert_eq!(targets, [endpoint(1), endpoint(2)]);
}

/// TK007: a deleted task with a reminder is never sent, not at its time and not
/// later; no `reminded_for` write is left behind either.
#[tokio::test]
async fn a_deleted_task_with_a_reminder_is_never_sent() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let gone = task(&storage, "SECRET-DELETED", "2026-11-10", Some("09:00")).await;
    task(&storage, "kept", "2026-11-10", Some("09:00")).await;
    delete_task(&storage, &gone).await;
    let fake = RecordingPush::new();
    for at in [
        "2026-11-10 09:00:30+00",
        "2026-11-10 09:05+00",
        "2026-11-11 00:00+00",
    ] {
        let now = epoch(at);
        run_once(&storage, &fake, now).await.unwrap();
    }
    let sent = fake.sent();
    assert_eq!(sent.len(), 1, "only the kept task");
    assert!(sent.iter().all(|s| !s.payload.contains("SECRET-DELETED")));
}

/// TK007: a task brought back by undo after its reminder time is not sent (no
/// burst); one brought back before it is sent at its time.
#[tokio::test]
async fn an_undone_task_follows_its_reminder_time() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let late = task(&storage, "late", "2026-01-10", Some("09:00")).await;
    let early = task(&storage, "early", "2099-01-10", Some("09:00")).await;
    // Mark both as already handled so only undo decides.
    for h in [&late, &early] {
        let token = delete_task(&storage, h).await;
        undo_delete_task(&storage, &token).await;
    }
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 09:00:30+00");
    run_once(&storage, &fake, now).await.unwrap();
    assert!(fake.sent().is_empty(), "{:?}", fake.sent().len());
    let now = epoch("2099-01-10 09:00:30+00");
    run_once(&storage, &fake, now).await.unwrap();
    let sent = fake.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].payload.contains("early"));
}

/// APP005-A1: a NUL byte in the endpoint is a malformed value: it must delete nothing
/// and not be an error (the story: "an empty or malformed value deletes nothing").
#[tokio::test]
async fn a_nul_byte_in_the_endpoint_removes_nothing_without_an_error() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    subscribe(&storage, 1).await;
    let router = app(&storage);
    let nul = format!("{}\0", endpoint(1));
    let r = send(
        &router,
        api(RemovePushSubscription::PATH, body(&nul), &token),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(count(&storage).await, 1);
    assert!(!remove(&storage, &nul).await);
}

/// A push that is delivered after its subscription was removed doesn't bring it back.
#[tokio::test]
async fn a_late_success_does_not_bring_a_subscription_back() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    assert!(remove(&storage, &endpoint(1)).await);
    change_stored(&storage, |tx| store::mark_success(tx, &endpoint(1), 7)).await;
    assert_eq!(count(&storage).await, 0);
}

/// Saving a subscription again, as every page load does, takes the new keys and keeps when a
/// push was last delivered.
#[tokio::test]
async fn saving_again_keeps_the_last_success() {
    let storage = Storage::in_memory();
    const OTHER_AUTH: &str = "AQEBAQEBAQEBAQEBAQEBAQ";
    subscribe(&storage, 1).await;
    subscribe(&storage, 2).await;
    change_stored(&storage, |tx| store::mark_success(tx, &endpoint(1), 7)).await;
    let key = p256dh(&storage).await;
    store::save(&storage, &endpoint(1), &key, OTHER_AUTH)
        .await
        .unwrap();
    let stored = subscriptions(&storage).await;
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
