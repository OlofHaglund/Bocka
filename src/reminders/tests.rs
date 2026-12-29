//! Tests for reminders (TK006) and its abuse cases A1 to A7, written from
//! `user-stories/TK006-Reminders.md` and `design/reminders.md`.
//!
//! Pure rules (`remind_at`, endpoint, keys) are plain tests. The scheduler is
//! driven directly with an injected "now" and the [`RecordingPush`] fake (no
//! network). The HTTP tests call the real router in-process through the shared
//! harness. All instants are written as SQL timestamps and turned into Unix
//! seconds by [`epoch`].

mod action_notifications;
mod notifications;
mod real_push;
mod sending;
mod stored_keys;

use axum::http::{StatusCode, header};
use leptos::server_fn::ServerFn;
use sqlx::PgPool;

use super::{
    api::{DueReminder, DueReminders, PushPublicKey, SavePushSubscription},
    endpoint::{ENDPOINT_MAX, validate_endpoint, validate_keys},
    keys,
    scheduler::{MAX_PER_RUN, STALE_HOURS, run_once},
    sender::RecordingPush,
    store,
};
use crate::{
    auth::{
        service,
        tests::harness::{
            BAD_ORIGINS, BODY_LIMIT, Call, api, app, change_stored, enc, redirects_to, send,
            set_up_and_log_in as login, state_of, storage_of, stored_texts,
        },
    },
    storage::Read as _,
    tasks::{
        api::{CreateTask, ListTasks, UpdateTaskDates},
        edit::update_dates,
        error::TaskError,
        recurrence::RecurFields,
        service::{NewTask, create, set_completed},
        validation::{RemindError, parse_remind_at, validate_remind},
    },
};

/// A valid `auth` secret (16 zero bytes, base64url).
const AUTH: &str = "AAAAAAAAAAAAAAAAAAAAAA";

/// A valid password for the owner of the service-level tests.
const PASSWORD: &str = "correct horse battery";

/// Unix seconds of a timestamp in SQL syntax, e.g. `"2026-11-10 09:00+00"`.
async fn epoch(pool: &PgPool, timestamp: &str) -> i64 {
    sqlx::query_scalar("SELECT extract(epoch FROM $1::timestamptz)::bigint")
        .bind(timestamp)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A valid `p256dh` key: the instance's own public key is a valid P-256 point.
async fn p256dh(pool: &PgPool) -> String {
    keys::load_or_create(pool).await.unwrap().public
}

/// The endpoint of the `n`th test subscription.
fn endpoint(n: usize) -> String {
    format!("https://fcm.googleapis.com/fcm/send/sub{n}")
}

/// Stores subscription `n` (valid endpoint and keys).
async fn subscribe(pool: &PgPool, n: usize) {
    let key = p256dh(pool).await;
    store::save(&storage_of(pool), &endpoint(n), &key, AUTH)
        .await
        .unwrap();
}

/// The stored subscriptions by endpoint.
async fn subscriptions(pool: &PgPool) -> Vec<(String, store::Stored)> {
    storage_of(pool)
        .read(|tx| tx.all(&store::SUBSCRIPTIONS))
        .await
        .unwrap()
}

/// The endpoints of the stored subscriptions, oldest first.
async fn endpoints(pool: &PgPool) -> Vec<String> {
    let all = storage_of(pool).read(store::all).await.unwrap();
    all.into_iter().map(|s| s.endpoint).collect()
}

/// Number of stored subscriptions.
async fn count(pool: &PgPool) -> usize {
    subscriptions(pool).await.len()
}

/// Inserts an active task with a due date and a reminder time (`HH:MM`) directly;
/// returns its internal id and its handle.
async fn task(pool: &PgPool, title: &str, due: &str, remind: Option<&str>) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tasks (title, due_date, remind_at) VALUES ($1, $2::date, $3::text::time)
         RETURNING id, public_id::text",
    )
    .bind(title)
    .bind(due)
    .bind(remind)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// `reminded_for` of task `id`.
async fn reminded_for(pool: &PgPool, id: i64) -> Option<String> {
    sqlx::query_scalar("SELECT reminded_for::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Sets the stored owner zone.
async fn set_zone(pool: &PgPool, zone: &str) {
    sqlx::query("UPDATE instance SET time_zone = $1 WHERE id = 1")
        .bind(zone)
        .execute(pool)
        .await
        .unwrap();
}

/// Everything the reminder area stores: reminder columns of all tasks and all
/// subscriptions. A request that must write nothing leaves this unchanged.
async fn world(pool: &PgPool) -> String {
    type Row = (i64, String, Option<String>, Option<String>, Option<String>);
    let tasks: Vec<Row> = sqlx::query_as(
        "SELECT id, title, due_date::text, remind_at::text, reminded_for::text
           FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let subs = stored_texts(pool, &store::SUBSCRIPTIONS).await;
    let zone: String = sqlx::query_scalar("SELECT time_zone FROM instance WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap();
    format!("{tasks:?} {subs:?} {zone}")
}

// ---------------------------------------------------------------------------
// remind_at parsing (A5)
// ---------------------------------------------------------------------------

/// A5: the strict `HH:MM` parser accepts the valid times and the empty text.
#[test]
fn remind_at_accepts_valid_times() {
    for ok in ["00:00", "07:05", "23:55", "12:30", "00:05", "09:00"] {
        let parsed = parse_remind_at(ok).unwrap().unwrap();
        assert_eq!(parsed.to_string(), ok);
    }
    assert_eq!(parse_remind_at(""), Ok(None));
}

/// A5: every hostile value is `remind_invalid`, nothing is trimmed or normalised.
#[test]
fn remind_at_rejects_every_hostile_value() {
    let huge = "1".repeat(1024 * 1024);
    let bad = [
        "24:00",
        "25:61",
        "9:5",
        "7:05",
        "12:03",
        "12:00:00",
        "\u{661}\u{662}:\u{660}\u{660}",
        "\u{ff11}\u{ff12}:\u{ff10}\u{ff10}",
        " 12:00",
        "12:00 ",
        "12:00\n",
        "12:0",
        "12:5",
        "12:01",
        "-1:00",
        "+1:00",
        "12.00",
        "1200",
        "ab:cd",
        "\0",
        "12:00\0",
        "noon",
        "<script>",
        "12:00:00:00",
        &huge,
    ];
    for raw in bad {
        let short: String = raw.chars().take(20).collect();
        assert_eq!(
            parse_remind_at(raw),
            Err(RemindError::Invalid),
            "{short:?} accepted"
        );
        assert_eq!(
            TaskError::Remind(RemindError::Invalid).code(),
            "remind_invalid"
        );
    }
}

/// A5: a reminder without a due date is `remind_needs_due`; the text is checked
/// first, and "no reminder" needs no due date.
#[test]
fn remind_needs_a_due_date() {
    use crate::tasks::validation::parse_date;
    let due = parse_date("2026-11-20").unwrap();
    assert!(due.is_some());
    assert!(validate_remind("09:00", due).unwrap().is_some());
    assert_eq!(validate_remind("09:00", None), Err(RemindError::NeedsDue));
    assert_eq!(validate_remind("9:00", None), Err(RemindError::Invalid));
    assert_eq!(validate_remind("", None), Ok(None));
    assert_eq!(
        TaskError::Remind(RemindError::NeedsDue).code(),
        "remind_needs_due"
    );
}

// ---------------------------------------------------------------------------
// Endpoint and key validation (A1, A5)
// ---------------------------------------------------------------------------

/// A1: allow-listed `https` endpoints are accepted, host case does not matter, and
/// exactly 1024 characters is still fine.
#[test]
fn allow_listed_endpoints_are_accepted() {
    let pad = "a".repeat(ENDPOINT_MAX - "https://fcm.googleapis.com/".len());
    let longest = format!("https://fcm.googleapis.com/{pad}");
    assert_eq!(longest.len(), ENDPOINT_MAX);
    for ok in [
        "https://fcm.googleapis.com/fcm/send/abc",
        "https://fcm.googleapis.com:443/fcm/send/abc",
        "https://FCM.GoogleAPIs.com/fcm/send/abc",
        "https://updates.push.services.mozilla.com/wpush/v2/abc",
        "https://web.push.apple.com/abc",
        "https://api.sandbox.push.apple.com/abc",
        "https://wns2-par02p.notify.windows.com/w/?token=x",
        "https://db5.notify.windows.com/w/",
        &longest,
    ] {
        assert!(validate_endpoint(ok).is_ok(), "{ok} refused");
    }
}

/// A1: every hostile endpoint is `push_endpoint`: plain http, IP literals (v4, v6,
/// decimal, hex), localhost, userinfo, other ports, hosts off the list, look-alike
/// hosts, odd characters and over-long values.
#[test]
fn hostile_endpoints_are_refused() {
    let too_long = format!(
        "https://fcm.googleapis.com/{}",
        "a".repeat(ENDPOINT_MAX - "https://fcm.googleapis.com/".len() + 1)
    );
    let huge = format!("https://fcm.googleapis.com/{}", "a".repeat(1024 * 1024));
    let bad = [
        "",
        "https://",
        "https:///x",
        "http://fcm.googleapis.com/x",
        "ftp://fcm.googleapis.com/x",
        "//fcm.googleapis.com/x",
        "javascript:alert(1)",
        "fcm.googleapis.com/x",
        "http://169.254.169.254/latest/meta-data/",
        "https://169.254.169.254/latest/meta-data/",
        "https://127.0.0.1/",
        "https://127.0.0.1:443/",
        "https://127.0.0.1:5432/",
        "https://10.0.0.1/",
        "https://2130706433/",
        "https://0x7f.0.0.1/",
        "https://0177.0.0.1/",
        "https://[::1]/",
        "https://[::1]:443/x",
        "https://[::ffff:127.0.0.1]/",
        "https://[2001:db8::1]/",
        "https://localhost/",
        "https://localhost:443/",
        "https://internal.svc/",
        "https://example.com/",
        "https://user@fcm.googleapis.com/x",
        "https://user:pw@fcm.googleapis.com/x",
        "https://fcm.googleapis.com@evil.com/x",
        "https://evil.com@fcm.googleapis.com/x",
        "https://fcm.googleapis.com:8443/x",
        "https://fcm.googleapis.com:80/x",
        "https://fcm.googleapis.com:0443/x",
        "https://fcm.googleapis.com:/x",
        "https://fcm.googleapis.com:443:443/x",
        "https://fcm.googleapis.com.evil.com/x",
        "https://fcm.googleapis.com.evil.com/https://fcm.googleapis.com/",
        "https://evilfcm.googleapis.com/x",
        "https://xfcm.googleapis.com/x",
        "https://sub.fcm.googleapis.com/x",
        "https://googleapis.com/x",
        "https://updates.push.services.mozilla.com.evil.com/x",
        "https://push.services.mozilla.com/x",
        "https://push.apple.com/x",
        "https://evilpush.apple.com/x",
        "https://.push.apple.com/x",
        "https://a..push.apple.com/x",
        "https://push.apple.com.evil.com/x",
        "https://apple.com/x",
        "https://notify.windows.com/x",
        "https://evilnotify.windows.com/x",
        "https://x.notify.windows.com.evil.com/x",
        "https://evil.com#@fcm.googleapis.com/x",
        "https://evil.com\\@fcm.googleapis.com/x",
        "https://fcm.googleapis.com\\@evil.com/x",
        "https://fcm.googleapis.com./x",
        "https://fcm%2Egoogleapis.com/x",
        "https://fcm.googleapis.com/x y",
        "https://fcm.googleapis.com/x\r\nHost: evil.com",
        "https://fcm.googleapis.com/x\0",
        "https://fcm.googleapis.com/\u{e9}",
        "https://fcm.googleapis.com/ ",
        " https://fcm.googleapis.com/x",
        "https://f\u{441}m.googleapis.com/x",
        &too_long,
        &huge,
    ];
    for raw in bad {
        let short: String = raw.chars().take(60).collect();
        assert!(
            matches!(validate_endpoint(raw), Err(TaskError::PushEndpoint)),
            "{short:?} accepted"
        );
    }
    assert_eq!(TaskError::PushEndpoint.code(), "push_endpoint");
}

/// A5: keys must be base64url (no padding) of a valid 65-byte point and 16 bytes.
#[sqlx::test]
async fn malformed_keys_are_refused(pool: PgPool) {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let good = p256dh(&pool).await;
    assert!(validate_keys(&good, AUTH).is_ok());
    let b64 = |n: usize| URL_SAFE_NO_PAD.encode(vec![0u8; n]);
    let not_a_point = URL_SAFE_NO_PAD.encode([4u8; 65]);
    let padded_auth = format!("{AUTH}==");
    let standard = good.replace('-', "+").replace('_', "/");
    let mixed = format!("{good}{good}");
    let cases: Vec<(String, String)> = vec![
        (String::new(), AUTH.into()),
        (good.clone(), String::new()),
        (good.clone(), b64(15)),
        (good.clone(), b64(17)),
        (good.clone(), padded_auth),
        (good.clone(), "!!!!".into()),
        (b64(64), AUTH.into()),
        (b64(66), AUTH.into()),
        (b64(65), AUTH.into()),
        (not_a_point, AUTH.into()),
        ("not base64 !!".into(), AUTH.into()),
        (mixed, AUTH.into()),
        (good.clone(), "A".repeat(101)),
        ("A".repeat(101), AUTH.into()),
        (good.clone(), "A".repeat(1024 * 1024)),
        (AUTH.into(), good.clone()),
    ];
    for (p, a) in cases {
        let (p_short, a_short): (String, String) =
            (p.chars().take(20).collect(), a.chars().take(20).collect());
        assert!(
            matches!(validate_keys(&p, &a), Err(TaskError::PushKeys)),
            "accepted {p_short:?} {a_short:?}"
        );
    }
    // The standard alphabet is only wrong when the key actually uses `+` or `/`.
    if standard != good {
        assert!(validate_keys(&standard, AUTH).is_err());
    }
    assert_eq!(TaskError::PushKeys.code(), "push_keys");
}

// ---------------------------------------------------------------------------
// Subscriptions (A1, A2, A5)
// ---------------------------------------------------------------------------

/// A1: a refused endpoint or keys write nothing; an allow-listed one is stored.
#[sqlx::test]
async fn store_validates_before_writing(pool: PgPool) {
    let key = p256dh(&pool).await;
    for bad in [
        "http://fcm.googleapis.com/x",
        "https://127.0.0.1/",
        "https://evil.example/",
    ] {
        let r = store::save(&storage_of(&pool), bad, &key, AUTH).await;
        assert!(matches!(r, Err(TaskError::PushEndpoint)), "{bad}");
    }
    let r = store::save(&storage_of(&pool), &endpoint(1), "bad", AUTH).await;
    assert!(matches!(r, Err(TaskError::PushKeys)));
    let r = store::save(&storage_of(&pool), &endpoint(1), &key, "bad").await;
    assert!(matches!(r, Err(TaskError::PushKeys)));
    assert_eq!(count(&pool).await, 0);
    store::save(&storage_of(&pool), &endpoint(1), &key, AUTH)
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 1);
}

/// A5: saving the same endpoint again refreshes it and does not add a row.
#[sqlx::test]
async fn the_same_endpoint_is_stored_once(pool: PgPool) {
    for _ in 0..3 {
        subscribe(&pool, 1).await;
    }
    assert_eq!(count(&pool).await, 1);
}

/// A2, A5: the 11th subscription removes the oldest; a flood stays at 10 and keeps
/// the newest ones.
#[sqlx::test]
async fn the_eleventh_subscription_removes_the_oldest(pool: PgPool) {
    for n in 1..=10 {
        subscribe(&pool, n).await;
    }
    assert_eq!(count(&pool).await, 10);
    subscribe(&pool, 11).await;
    let all = endpoints(&pool).await;
    assert_eq!(all.len(), 10);
    assert!(!all.contains(&endpoint(1)), "oldest kept: {all:?}");
    assert!(all.contains(&endpoint(11)));
    for n in 12..=40 {
        subscribe(&pool, n).await;
    }
    assert_eq!(count(&pool).await, 10);
    let all = endpoints(&pool).await;
    assert!(all.contains(&endpoint(40)));
    assert!(!all.contains(&endpoint(30)));
}

/// A2: a password change deletes every push subscription (and a refused change
/// keeps them).
#[sqlx::test]
async fn a_password_change_deletes_all_subscriptions(pool: PgPool) {
    let s = state_of(&pool);
    let token = service::setup(&s, PASSWORD, PASSWORD, "203.0.113.5", None)
        .await
        .unwrap()
        .token;
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    let other = "another staple horse 42";
    let refused = service::change_password(
        &s,
        Some(&token),
        "wrong horse battery!!",
        other,
        other,
        "203.0.113.5",
    )
    .await;
    assert!(refused.is_err());
    assert_eq!(count(&pool).await, 3);
    service::change_password(&s, Some(&token), PASSWORD, other, other, "203.0.113.5")
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 0);
}

/// A2: the CLI password reset deletes every push subscription.
#[sqlx::test]
async fn the_cli_reset_deletes_all_subscriptions(pool: PgPool) {
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    crate::auth::cli::reset_password(&storage_of(&pool))
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 0);
}

// ---------------------------------------------------------------------------
// Scheduler (A4)
// ---------------------------------------------------------------------------

/// A4: a due reminder is sent once to every subscription with the title payload,
/// gets `reminded_for`, and a second run sends nothing.
#[sqlx::test]
async fn a_due_reminder_is_sent_once_to_every_subscription(pool: PgPool) {
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    let (id, _) = task(&pool, "buy milk", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 09:00:30+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!(
        (
            report.notified,
            report.stale,
            report.delivered,
            report.failed,
            report.removed
        ),
        (1, 0, 3, 0, 0)
    );
    let sent = fake.sent();
    assert_eq!(sent.len(), 3);
    let mut targets: Vec<&str> = sent.iter().map(|s| s.endpoint.as_str()).collect();
    targets.sort_unstable();
    assert_eq!(targets, [endpoint(1), endpoint(2), endpoint(3)]);
    let payload: serde_json::Value = serde_json::from_str(&sent[0].payload).unwrap();
    assert_eq!(payload["title"], "Due: buy milk");
    assert_eq!(payload["time"], "09:00");
    assert_eq!(payload.as_object().unwrap().len(), 2, "{payload}");
    assert_eq!(reminded_for(&pool, id).await.as_deref(), Some("2026-11-10"));
    let stored = subscriptions(&pool).await;
    let ok = stored.iter().filter(|(_, s)| s.last_success_at.is_some());
    assert_eq!(ok.count(), 3);
    fake.clear();
    for later in [
        "2026-11-10 09:01+00",
        "2026-11-10 12:00+00",
        "2026-11-11 00:00+00",
    ] {
        let now = epoch(&pool, later).await;
        let again = run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap();
        assert_eq!(again, Default::default(), "{later}");
    }
    assert!(fake.sent().is_empty());
}

/// A4: a completed task, a task without a reminder and a future time send nothing;
/// the instant itself fires.
#[sqlx::test]
async fn only_active_due_tasks_with_a_reminder_fire(pool: PgPool) {
    subscribe(&pool, 1).await;
    let (done, _) = task(&pool, "done", "2026-11-10", Some("09:00")).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(done)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tasks (title, due_date) VALUES ('no reminder', '2026-11-10')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tasks (title) VALUES ('no due')")
        .execute(&pool)
        .await
        .unwrap();
    let (future, _) = task(&pool, "future", "2026-11-10", Some("09:05")).await;
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 09:04:59+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!(report, Default::default());
    assert!(fake.sent().is_empty());
    assert_eq!(reminded_for(&pool, done).await, None);
    assert_eq!(reminded_for(&pool, future).await, None);
    let now = epoch(&pool, "2026-11-10 09:05:00+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!(report.notified, 1);
    assert_eq!(fake.sent().len(), 1);
    assert!(fake.sent()[0].payload.contains("future"));
}

/// A4: a reminder whose fire time is over 24 hours old is marked and not sent; at
/// exactly 24 hours it is still sent.
#[sqlx::test]
async fn stale_reminders_are_marked_not_sent(pool: PgPool) {
    assert_eq!(STALE_HOURS, 24);
    subscribe(&pool, 1).await;
    let (stale, _) = task(&pool, "old", "2026-11-10", Some("09:00")).await;
    let (edge, _) = task(&pool, "edge", "2026-11-10", Some("09:30")).await;
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-11 09:30+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!((report.stale, report.notified), (1, 1), "{report:?}");
    let sent = fake.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].payload.contains("edge"), "{}", sent[0].payload);
    assert_eq!(
        reminded_for(&pool, stale).await.as_deref(),
        Some("2026-11-10")
    );
    assert_eq!(
        reminded_for(&pool, edge).await.as_deref(),
        Some("2026-11-10")
    );
    fake.clear();
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now + 60))
        .await
        .unwrap();
    assert_eq!(report, Default::default());
    assert!(fake.sent().is_empty());
}

/// A4: a server that was down for days sends nothing for reminders of the past.
#[sqlx::test]
async fn a_long_outage_sends_no_burst(pool: PgPool) {
    subscribe(&pool, 1).await;
    for day in 1..=9 {
        task(
            &pool,
            &format!("t{day}"),
            &format!("2026-11-0{day}"),
            Some("08:00"),
        )
        .await;
    }
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-20 12:00+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!((report.stale, report.notified), (9, 0));
    assert!(fake.sent().is_empty());
}

/// A4: a recurring task that moves on fires again for the new due date.
#[sqlx::test]
async fn a_recurring_task_fires_again_for_the_new_due_date(pool: PgPool) {
    subscribe(&pool, 1).await;
    let new = NewTask {
        title: "water plants",
        due: "2026-11-10",
        remind: "09:00",
        recur: RecurFields {
            recur: "interval",
            n: "7",
            unit: "day",
            ..Default::default()
        },
        ..Default::default()
    };
    let now = epoch(&pool, "2026-11-10 08:00+00").await;
    let id = create(&pool, &new, Some(now)).await.unwrap();
    let handle: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let fake = RecordingPush::new();
    let first = epoch(&pool, "2026-11-10 09:30+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(first))
            .await
            .unwrap()
            .notified,
        1
    );
    set_completed(&pool, &handle, true, "2026-11-10", "UTC", Some(first))
        .await
        .unwrap();
    let due: String = sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(due, "2026-11-17");
    // Moved on, but the new time has not come.
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(first + 60))
            .await
            .unwrap(),
        Default::default()
    );
    fake.clear();
    let second = epoch(&pool, "2026-11-17 09:00+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(second))
            .await
            .unwrap()
            .notified,
        1
    );
    assert_eq!(fake.sent().len(), 1);
    assert_eq!(reminded_for(&pool, id).await.as_deref(), Some("2026-11-17"));
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(second + 30))
            .await
            .unwrap(),
        Default::default()
    );
}

/// A4: more than 50 due reminders are spread over runs, none sent twice.
#[sqlx::test]
async fn more_than_fifty_reminders_are_spread_over_runs(pool: PgPool) {
    assert_eq!(MAX_PER_RUN, 50);
    subscribe(&pool, 1).await;
    sqlx::query(
        "INSERT INTO tasks (title, due_date, remind_at)
         SELECT 't' || g, '2026-11-10', '09:00' FROM generate_series(1, 120) AS g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    let mut notified = Vec::new();
    for _ in 0..4 {
        notified.push(
            run_once(&pool, &storage_of(&pool), &fake, Some(now))
                .await
                .unwrap()
                .notified,
        );
    }
    assert_eq!(notified, [50, 50, 20, 0]);
    let sent = fake.sent();
    assert_eq!(sent.len(), 120);
    let mut payloads: Vec<&str> = sent.iter().map(|s| s.payload.as_str()).collect();
    payloads.sort_unstable();
    payloads.dedup();
    assert_eq!(payloads.len(), 120, "a reminder was sent twice");
}

/// A4: changing the reminder time or the due date makes the reminder fire again;
/// saving the same values does not.
#[sqlx::test]
async fn a_changed_time_or_due_date_fires_again(pool: PgPool) {
    subscribe(&pool, 1).await;
    let (id, handle) = task(&pool, "report", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let none = RecurFields::default();
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap()
            .notified,
        1
    );
    // Same values: nothing new.
    update_dates(&pool, &handle, "2026-11-10", "", &none, "09:00")
        .await
        .unwrap();
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap()
            .notified,
        0
    );
    // A new time that has passed fires again.
    update_dates(&pool, &handle, "2026-11-10", "", &none, "09:05")
        .await
        .unwrap();
    assert_eq!(reminded_for(&pool, id).await, None);
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap()
            .notified,
        1
    );
    // A new due date fires once its time has come.
    update_dates(&pool, &handle, "2026-11-12", "", &none, "09:05")
        .await
        .unwrap();
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(now))
            .await
            .unwrap()
            .notified,
        0
    );
    let later = epoch(&pool, "2026-11-12 09:05+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(later))
            .await
            .unwrap()
            .notified,
        1
    );
    // Removing the reminder stops it.
    update_dates(&pool, &handle, "2026-11-13", "", &none, "")
        .await
        .unwrap();
    let much_later = epoch(&pool, "2026-11-13 23:00+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(much_later))
            .await
            .unwrap()
            .notified,
        0
    );
    assert_eq!(fake.sent().len(), 3);
}

/// With no subscription the reminder is still marked (no burst when one is added).
#[sqlx::test]
async fn without_subscriptions_the_reminder_is_still_marked(pool: PgPool) {
    let (id, _) = task(&pool, "lonely", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 10:00+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!((report.notified, report.delivered), (1, 0));
    assert!(fake.sent().is_empty());
    assert_eq!(reminded_for(&pool, id).await.as_deref(), Some("2026-11-10"));
    subscribe(&pool, 1).await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(now + 60))
            .await
            .unwrap(),
        Default::default()
    );
    assert!(fake.sent().is_empty());
}

/// Owner's zone: Stockholm 09:00 is 08:00 UTC in winter and 07:00 UTC in summer;
/// UTC is the default.
#[sqlx::test]
async fn the_reminder_fires_in_the_owners_zone(pool: PgPool) {
    subscribe(&pool, 1).await;
    set_zone(&pool, "Europe/Stockholm").await;
    let (winter, _) = task(&pool, "winter", "2026-01-15", Some("09:00")).await;
    let (summer, _) = task(&pool, "summer", "2026-07-15", Some("09:00")).await;
    let fake = RecordingPush::new();
    let before = epoch(&pool, "2026-01-15 07:59:59+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(before))
            .await
            .unwrap()
            .notified,
        0
    );
    let at = epoch(&pool, "2026-01-15 08:00:00+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(at))
            .await
            .unwrap()
            .notified,
        1
    );
    assert_eq!(
        reminded_for(&pool, winter).await.as_deref(),
        Some("2026-01-15")
    );
    assert_eq!(reminded_for(&pool, summer).await, None);
    // The summer task has not fired yet at 06:59:59 UTC (within 24 h of its time).
    let before = epoch(&pool, "2026-07-15 06:59:59+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(before))
            .await
            .unwrap()
            .notified,
        0
    );
    let at = epoch(&pool, "2026-07-15 07:00:00+00").await;
    assert_eq!(
        run_once(&pool, &storage_of(&pool), &fake, Some(at))
            .await
            .unwrap()
            .notified,
        1
    );
    assert_eq!(
        reminded_for(&pool, summer).await.as_deref(),
        Some("2026-07-15")
    );
}

/// The default zone is UTC.
#[sqlx::test]
async fn the_default_zone_is_utc(pool: PgPool) {
    let zone: String = sqlx::query_scalar("SELECT time_zone FROM instance WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(zone, "UTC");
}

/// A2: 404 and 410 answers delete that subscription, the others stay.
#[sqlx::test]
async fn gone_subscriptions_are_deleted(pool: PgPool) {
    for n in 1..=4 {
        subscribe(&pool, n).await;
    }
    task(&pool, "t", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    fake.set_status(&endpoint(2), 404);
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!((report.removed, report.delivered, report.failed), (2, 2, 0));
    assert_eq!(endpoints(&pool).await, [endpoint(3), endpoint(4)]);
}

/// 500 and an unreachable push service keep the subscription; the reminder is
/// still marked, and an unreachable subscription is skipped for the rest of the run.
#[sqlx::test]
async fn server_errors_and_unreachable_services_keep_the_subscription(pool: PgPool) {
    subscribe(&pool, 1).await;
    subscribe(&pool, 2).await;
    subscribe(&pool, 3).await;
    let (a, _) = task(&pool, "a", "2026-11-10", Some("09:00")).await;
    let (b, _) = task(&pool, "b", "2026-11-10", Some("09:05")).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 500);
    fake.set_unreachable(&endpoint(2));
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    // Task a: 500 (failed), unreachable (failed), 201. Task b: 500, skip, 201.
    assert_eq!(report.notified, 2);
    assert_eq!(report.removed, 0);
    assert_eq!(report.delivered, 2);
    assert_eq!(report.failed, 3);
    let to_unreachable = fake
        .sent()
        .iter()
        .filter(|s| s.endpoint == endpoint(2))
        .count();
    assert_eq!(
        to_unreachable, 1,
        "unreachable subscription retried in one run"
    );
    assert_eq!(count(&pool).await, 3);
    assert_eq!(reminded_for(&pool, a).await.as_deref(), Some("2026-11-10"));
    assert_eq!(reminded_for(&pool, b).await.as_deref(), Some("2026-11-10"));
}

/// A6: the payload is JSON, so a hostile title is a string, never markup the
/// scheduler builds; only `title` and `time` are in it.
#[sqlx::test]
async fn a_hostile_title_is_only_a_json_string_in_the_payload(pool: PgPool) {
    subscribe(&pool, 1).await;
    let hostile = "<img src=x onerror=alert(1)>\"\\ \u{2028}";
    task(&pool, hostile, "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(&fake.sent()[0].payload).unwrap();
    assert_eq!(payload["title"], format!("Due: {hostile}"));
    let keys: Vec<&String> = payload.as_object().unwrap().keys().collect();
    assert_eq!(keys.len(), 2);
}

// ---------------------------------------------------------------------------
// Zone storage and the popup list
// ---------------------------------------------------------------------------

/// `list_tasks` stores a valid `tz` cookie; unknown or hostile values and a missing
/// cookie change nothing.
#[sqlx::test]
async fn list_tasks_stores_only_a_valid_zone(pool: PgPool) {
    let token = login(&pool).await;
    let router = app(&pool);
    let zone = |pool: PgPool| async move {
        sqlx::query_scalar::<_, String>("SELECT time_zone FROM instance WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap()
    };
    let call = |tz: Option<&str>| {
        let mut c = Call::post(ListTasks::PATH, "view=all")
            .json()
            .session(&token);
        c.origin = None;
        match tz {
            Some(tz) => c.tz(tz),
            None => c,
        }
    };
    for bad in [
        "Nowhere/Land",
        "%27%3BDROP",
        "UTC%00",
        "Europe/Stockholm%20x",
        "",
    ] {
        let r = send(&router, call(Some(bad))).await;
        assert_eq!(r.status, StatusCode::OK, "{bad}");
        assert_eq!(zone(pool.clone()).await, "UTC", "{bad}");
    }
    send(&router, call(None)).await;
    assert_eq!(zone(pool.clone()).await, "UTC");
    let r = send(&router, call(Some("Europe/Stockholm"))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(zone(pool.clone()).await, "Europe/Stockholm");
    // An invalid cookie later does not overwrite it.
    send(&router, call(Some("Nowhere/Land"))).await;
    assert_eq!(zone(pool.clone()).await, "Europe/Stockholm");
}

/// The popup list holds active tasks fired within the last 12 hours, earliest
/// first, and nothing else.
#[sqlx::test]
async fn due_reminders_returns_only_active_recently_fired_tasks(pool: PgPool) {
    task(&pool, "fresh", "2026-11-10", Some("09:00")).await;
    task(&pool, "older", "2026-11-10", Some("00:05")).await;
    task(&pool, "too old", "2026-11-09", Some("23:55")).await;
    task(&pool, "future", "2026-11-10", Some("18:00")).await;
    let (done, _) = task(&pool, "completed", "2026-11-10", Some("09:00")).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(done)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO tasks (title, due_date) VALUES ('no reminder', '2026-11-10')")
        .execute(&pool)
        .await
        .unwrap();
    let now = epoch(&pool, "2026-11-10 12:00+00").await;
    let list = store::due_reminders(&pool, Some(now)).await.unwrap();
    let titles: Vec<&str> = list.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["older", "fresh"], "{list:?}");
    assert_eq!(list[1].due_date, "2026-11-10");
    assert_eq!(list[1].time, "09:00");
    assert_eq!(list[1].id.len(), 36, "handle: {}", list[1].id);
    // 12 hours exactly is out, just inside is in.
    let now = epoch(&pool, "2026-11-10 12:04:59+00").await;
    let list = store::due_reminders(&pool, Some(now)).await.unwrap();
    assert!(list.iter().any(|d| d.title == "older"), "{list:?}");
    let now = epoch(&pool, "2026-11-10 12:05:00+00").await;
    let list = store::due_reminders(&pool, Some(now)).await.unwrap();
    assert!(!list.iter().any(|d| d.title == "older"), "{list:?}");
    // The list is capped.
    sqlx::query(
        "INSERT INTO tasks (title, due_date, remind_at)
         SELECT 'm' || g, '2026-11-10', '09:00' FROM generate_series(1, 80) AS g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let now = epoch(&pool, "2026-11-10 10:00+00").await;
    let list = store::due_reminders(&pool, Some(now)).await.unwrap();
    assert_eq!(list.len(), 50);
}

// ---------------------------------------------------------------------------
// HTTP: sessions, Origin, hostile input (A5, A6, A7)
// ---------------------------------------------------------------------------

/// A body for `save_push_subscription`.
fn sub_body(endpoint: &str, key: &str, auth: &str) -> String {
    format!(
        "endpoint={}&p256dh={}&auth={}",
        enc(endpoint),
        enc(key),
        enc(auth)
    )
}

/// A7: a valid, same-origin, logged-in call stores the subscription as JSON with
/// `private, no-store`; an error answers 400 with the code only.
#[sqlx::test]
async fn save_push_subscription_stores_and_reports_codes(pool: PgPool) {
    let token = login(&pool).await;
    let key = p256dh(&pool).await;
    let router = app(&pool);
    let ok = send(
        &router,
        api(
            SavePushSubscription::PATH,
            sub_body(&endpoint(1), &key, AUTH),
            &token,
        ),
    )
    .await;
    assert_eq!(ok.status, StatusCode::OK, "{}", ok.body);
    assert_eq!(ok.headers[header::CACHE_CONTROL], "private, no-store");
    assert_eq!(count(&pool).await, 1);
    let before = world(&pool).await;
    for (body, code) in [
        (sub_body("https://127.0.0.1/", &key, AUTH), "push_endpoint"),
        (
            sub_body("http://fcm.googleapis.com/x", &key, AUTH),
            "push_endpoint",
        ),
        (
            sub_body("https://fcm.googleapis.com.evil.com/x", &key, AUTH),
            "push_endpoint",
        ),
        (sub_body(&endpoint(2), "bad", AUTH), "push_keys"),
        (sub_body(&endpoint(2), &key, "bad"), "push_keys"),
        (sub_body(&endpoint(2), &key, &"A".repeat(500)), "push_keys"),
        ("endpoint=&p256dh=&auth=".to_owned(), "push_endpoint"),
    ] {
        let r = send(
            &router,
            api(SavePushSubscription::PATH, body.clone(), &token),
        )
        .await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{body}: {}", r.body);
        assert_eq!(r.body, format!("ServerError|{code}"), "{body}");
        assert!(!r.body.contains("127.0.0.1"));
    }
    assert_eq!(world(&pool).await, before);
}

/// A5: an oversized body is refused by the body limit and writes nothing.
#[sqlx::test]
async fn oversized_bodies_write_nothing(pool: PgPool) {
    let token = login(&pool).await;
    let key = p256dh(&pool).await;
    let (_, handle) = task(&pool, "t", "2026-11-10", Some("09:00")).await;
    let router = app(&pool);
    let before = world(&pool).await;
    let big = "a".repeat(BODY_LIMIT + 1);
    let r = send(
        &router,
        api(
            SavePushSubscription::PATH,
            sub_body(&format!("https://fcm.googleapis.com/{big}"), &key, AUTH),
            &token,
        ),
    )
    .await;
    assert!(!r.status.is_success(), "{:?}", r.status);
    let r = send(
        &router,
        api(
            UpdateTaskDates::PATH,
            format!(
                "task={handle}&due_date=2026-11-10&start_date=&remind_at={}",
                "1".repeat(1024 * 1024)
            ),
            &token,
        ),
    )
    .await;
    assert!(!r.status.is_success(), "{:?}", r.status);
    assert_eq!(world(&pool).await, before);
}

/// A7: a foreign, `null` or missing `Origin` on `save_push_subscription` is 403
/// `origin` and writes nothing.
#[sqlx::test]
async fn save_push_subscription_rejects_a_bad_origin(pool: PgPool) {
    let token = login(&pool).await;
    let key = p256dh(&pool).await;
    let router = app(&pool);
    let before = world(&pool).await;
    for origin in BAD_ORIGINS {
        let call = api(
            SavePushSubscription::PATH,
            sub_body(&endpoint(1), &key, AUTH),
            &token,
        )
        .origin(origin);
        let r = send(&router, call).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{origin:?}: {}", r.body);
        assert_eq!(r.body, "ServerError|origin", "{origin:?}");
    }
    assert_eq!(count(&pool).await, 0);
    assert_eq!(world(&pool).await, before);
}

/// The cookie values that are no session (none, garbage, empty, unknown token).
fn bad_sessions() -> Vec<Option<String>> {
    vec![
        None,
        Some("session=garbage".into()),
        Some("session=".into()),
        Some(format!("session={}", "A".repeat(500))),
        Some("other=1".into()),
    ]
}

/// A7: without a session all three functions answer 401 and write nothing; the
/// public key and the due list leak nothing.
#[sqlx::test]
async fn without_a_session_all_functions_answer_401(pool: PgPool) {
    let key = p256dh(&pool).await;
    task(&pool, "TOPSECRET-TITLE", "2026-11-10", Some("00:00")).await;
    let router = app(&pool);
    let before = world(&pool).await;
    for cookie in bad_sessions() {
        let with = |mut call: Call<'static>| {
            if let Some(c) = &cookie {
                call = call.cookie(c.clone());
            }
            call
        };
        let save = with(
            Call::post(
                SavePushSubscription::PATH,
                sub_body(&endpoint(1), &key, AUTH),
            )
            .json(),
        );
        let r = send(&router, save).await;
        assert_eq!(r.status, StatusCode::UNAUTHORIZED, "save {cookie:?}");
        assert_eq!(r.body, "ServerError|unauthenticated");
        for path in [PushPublicKey::PATH, DueReminders::PATH] {
            let mut call = with(Call::post(path, "").json());
            call.origin = None;
            let r = send(&router, call).await;
            assert_eq!(r.status, StatusCode::UNAUTHORIZED, "{path} {cookie:?}");
            assert_eq!(r.body, "ServerError|unauthenticated");
            assert!(!r.body.contains(&key) && !r.body.contains("TOPSECRET"));
        }
    }
    assert_eq!(world(&pool).await, before);
}

/// A3, A7: with a session `push_public_key` returns the public key (a 65-byte
/// point) only, never the private key, with `private, no-store`.
#[sqlx::test]
async fn push_public_key_returns_only_the_public_key(pool: PgPool) {
    let token = login(&pool).await;
    let router = app(&pool);
    let mut call = api(PushPublicKey::PATH, "", &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let public: String = serde_json::from_str(&r.body).unwrap();
    let stored: (String, String) =
        sqlx::query_as("SELECT vapid_private, vapid_public FROM instance WHERE id = 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(public, stored.1);
    assert_ne!(stored.0, stored.1);
    assert!(!r.body.contains(&stored.0));
    assert!(validate_keys(&public, AUTH).is_ok(), "not a P-256 point");
    // The key is stable across calls.
    let mut call = api(PushPublicKey::PATH, "", &token);
    call.origin = None;
    assert_eq!(send(&router, call).await.body, r.body);
}

/// A3: the private key is in no response, no page, no `Debug` output and no
/// subscription or log-shaped text of the types that hold it.
#[sqlx::test]
async fn the_private_key_never_leaves_the_server(pool: PgPool) {
    let token = login(&pool).await;
    let key = p256dh(&pool).await;
    let loaded = keys::load_or_create(&pool).await.unwrap();
    let private: String = sqlx::query_scalar("SELECT vapid_private FROM instance WHERE id = 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(!private.is_empty());
    let debug = format!("{loaded:?} {loaded:#?}");
    assert!(!debug.contains(&private), "{debug}");
    assert!(debug.contains("redacted"));
    assert!(debug.contains(&loaded.public));
    assert!(loaded.signing_key().is_some());
    subscribe(&pool, 1).await;
    let subs = storage_of(&pool).read(store::all).await.unwrap();
    let debug = format!("{subs:?}");
    assert!(!debug.contains(&key) && !debug.contains("sub1"), "{debug}");
    task(&pool, "t", "2026-11-10", Some("09:00")).await;
    let router = app(&pool);
    let mut replies = vec![
        send(&router, Call::get("/").session(&token)).await,
        send(&router, Call::get("/?view=all").session(&token)).await,
        send(&router, Call::get("/sw.js")).await,
    ];
    for path in [PushPublicKey::PATH, DueReminders::PATH] {
        let mut call = api(path, "", &token);
        call.origin = None;
        replies.push(send(&router, call).await);
    }
    let mut call = api(ListTasks::PATH, "view=all", &token);
    call.origin = None;
    replies.push(send(&router, call).await);
    replies.push(
        send(
            &router,
            api(
                SavePushSubscription::PATH,
                sub_body(&endpoint(2), "bad", AUTH),
                &token,
            ),
        )
        .await,
    );
    for r in replies {
        assert!(!r.body.contains(&private));
        let headers = format!("{:?}", r.headers);
        assert!(!headers.contains(&private));
    }
}

/// A7: `due_reminders` over HTTP returns the active tasks fired in the last 12
/// hours as JSON (a hostile title as a plain JSON string), `private, no-store`.
#[sqlx::test]
async fn due_reminders_over_http_returns_the_recent_active_tasks(pool: PgPool) {
    let token = login(&pool).await;
    let hostile = "<img src=x onerror=alert(1)>";
    // Fired two hours ago in UTC, whatever the time of day is now.
    let (id, handle): (i64, String) = sqlx::query_as(
        "INSERT INTO tasks (title, due_date, remind_at)
         SELECT $1, ((now() - interval '2 hours') AT TIME ZONE 'UTC')::date,
                date_trunc('hour', (now() - interval '2 hours') AT TIME ZONE 'UTC')::time
         RETURNING id, public_id::text",
    )
    .bind(hostile)
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tasks (title, due_date, remind_at)
         SELECT 'long ago', ((now() - interval '20 hours') AT TIME ZONE 'UTC')::date,
                date_trunc('hour', (now() - interval '20 hours') AT TIME ZONE 'UTC')::time",
    )
    .execute(&pool)
    .await
    .unwrap();
    let router = app(&pool);
    let mut call = api(DueReminders::PATH, "", &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CONTENT_TYPE], "application/json");
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let list: Vec<DueReminder> = serde_json::from_str(&r.body).unwrap();
    assert_eq!(list.len(), 1, "{list:?}");
    assert_eq!(list[0].title, hostile);
    assert_eq!(list[0].id, handle);
    // Completing the task removes it.
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let mut call = api(DueReminders::PATH, "", &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.body, "[]");
}

/// A6: a hostile title with a reminder is escaped in the server-rendered row, which
/// shows the bell and the time; the popup itself is filled in the browser from the
/// JSON above, so only the row markup is checked here.
#[sqlx::test]
async fn a_hostile_title_is_escaped_in_the_row_with_a_reminder(pool: PgPool) {
    let token = login(&pool).await;
    let hostile = "<img src=x onerror=alert(1)><script>alert(2)</script>";
    task(&pool, hostile, "2026-11-10", Some("09:05")).await;
    let r = send(&app(&pool), Call::get("/?view=all").session(&token)).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(!r.body.contains("<img src=x"), "{}", r.body);
    assert!(!r.body.contains("<script>alert(2)"));
    assert!(r.body.contains("&lt;img src=x onerror=alert(1)&gt;"));
    assert!(r.body.contains("task-remind-time"), "no reminder marker");
    assert!(r.body.contains("09:05"));
    assert!(r.body.contains("Reminder at"));
}

/// A5: hostile `remind_at` values through `create_task` and `update_task_dates`
/// are `remind_invalid` / `remind_needs_due`, 400, and write nothing; valid ones are
/// stored; clearing works.
#[sqlx::test]
async fn hostile_remind_at_is_refused_through_the_functions(pool: PgPool) {
    let token = login(&pool).await;
    let (_, handle) = task(&pool, "t", "2026-11-10", None).await;
    let router = app(&pool);
    let before = world(&pool).await;
    for raw in [
        "24:00",
        "25:61",
        "9:5",
        "%D9%A1%D9%A2:%D9%A0%D9%A0",
        "12:03",
        "12:00:00",
        "x",
        "12:00%0A",
    ] {
        let raw = if raw.contains('%') {
            raw.to_owned()
        } else {
            enc(raw)
        };
        let upd = format!("task={handle}&due_date=2026-11-10&start_date=&remind_at={raw}");
        let r = send(&router, api(UpdateTaskDates::PATH, upd, &token)).await;
        assert_eq!(r.status, StatusCode::BAD_REQUEST, "{raw}: {}", r.body);
        assert_eq!(r.body, "ServerError|remind_invalid", "{raw}");
        let new = format!("title=t&due_date=2026-11-10&start_date=&view=all&remind_at={raw}");
        let r = send(&router, Call::post(CreateTask::PATH, new).session(&token)).await;
        assert!(
            redirects_to(&r, "/?view=all&error=remind_invalid"),
            "create {raw}: {:?} {}",
            r.status,
            r.location()
        );
    }
    // A reminder without a due date.
    let upd = format!("task={handle}&due_date=&start_date=&remind_at=09:00");
    let r = send(&router, api(UpdateTaskDates::PATH, upd, &token)).await;
    assert_eq!(
        (r.status, r.body.as_str()),
        (StatusCode::BAD_REQUEST, "ServerError|remind_needs_due")
    );
    let new = "title=t&due_date=&start_date=&view=all&remind_at=09%3A00";
    let r = send(&router, Call::post(CreateTask::PATH, new).session(&token)).await;
    assert!(
        redirects_to(&r, "/?view=all&error=remind_needs_due"),
        "{:?} {}",
        r.status,
        r.location()
    );
    assert_eq!(world(&pool).await, before);
    // Valid values are stored and come back; an empty one removes the reminder.
    for ok in ["00:00", "07:05", "23:55"] {
        let upd = format!(
            "task={handle}&due_date=2026-11-10&start_date=&remind_at={}",
            enc(ok)
        );
        let r = send(&router, api(UpdateTaskDates::PATH, upd, &token)).await;
        assert_eq!(r.status, StatusCode::OK, "{ok}: {}", r.body);
        assert!(
            r.body.contains(&format!("\"remind_at\":\"{ok}\"")),
            "{}",
            r.body
        );
    }
    let upd = format!("task={handle}&due_date=2026-11-10&start_date=&remind_at=");
    let r = send(&router, api(UpdateTaskDates::PATH, upd, &token)).await;
    assert!(r.body.contains("\"remind_at\":null"), "{}", r.body);
    // Created with a reminder through the form.
    let new = "title=with+reminder&due_date=2026-11-12&start_date=&view=all&remind_at=08%3A30";
    let r = send(&router, Call::post(CreateTask::PATH, new).session(&token)).await;
    assert!(r.status.is_redirection(), "{:?} {}", r.status, r.body);
    let stored: Option<String> =
        sqlx::query_scalar("SELECT remind_at::text FROM tasks WHERE title = 'with reminder'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(stored.as_deref(), Some("08:30:00"));
}

/// A5: the database refuses a reminder off the 5-minute grid and a reminder without
/// a due date even when the application is bypassed.
#[sqlx::test]
async fn the_database_checks_back_up_the_rules(pool: PgPool) {
    for sql in [
        "INSERT INTO tasks (title, due_date, remind_at) VALUES ('a', '2026-11-10', '09:03')",
        "INSERT INTO tasks (title, due_date, remind_at) VALUES ('a', '2026-11-10', '09:00:30')",
        "INSERT INTO tasks (title, remind_at) VALUES ('a', '09:00')",
    ] {
        assert!(sqlx::query(sql).execute(&pool).await.is_err(), "{sql}");
    }
}

// ---------------------------------------------------------------------------
// Service worker (A6) and the setup redirect
// ---------------------------------------------------------------------------

/// A6: the service worker source builds no HTML, evaluates nothing, makes no
/// requests, and opens only `/`.
#[test]
fn the_service_worker_has_no_injection_sinks_and_opens_only_the_root() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/public/sw.js");
    let source = std::fs::read_to_string(path).unwrap();
    let code: String = source
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for sink in [
        "innerHTML",
        "outerHTML",
        "insertAdjacentHTML",
        "document.write",
        "eval(",
        "new Function",
        "Function(",
        "importScripts",
        "XMLHttpRequest",
        "setTimeout(\"",
        "location.href",
        ".navigate(",
        "icon:",
        "image:",
        "actions:",
    ] {
        assert!(!code.contains(sink), "sw.js contains {sink}");
    }
    let opens: Vec<&str> = code
        .match_indices("openWindow(")
        .map(|(i, _)| &code[i..])
        .collect();
    assert_eq!(opens.len(), 1);
    assert!(
        opens[0].starts_with("openWindow('/')"),
        "{}",
        &opens[0][..30]
    );
    assert!(code.contains("showNotification(shown, { body: time || body })"));
}

/// `/sw.js` is served as JavaScript, also before first-run setup (no redirect to
/// `/setup`), without a session.
#[sqlx::test]
async fn sw_js_is_served_as_javascript_and_is_exempt_from_the_setup_redirect(pool: PgPool) {
    let router = app(&pool);
    // Not set up: pages redirect to /setup, /sw.js does not.
    let page = send(&router, Call::get("/")).await;
    assert!(page.status.is_redirection(), "{:?}", page.status);
    let r = send(&router, Call::get("/sw.js")).await;
    assert_eq!(
        r.status,
        StatusCode::OK,
        "{} (needs target/site/sw.js)",
        r.body
    );
    let content_type = r.headers[header::CONTENT_TYPE].to_str().unwrap().to_owned();
    assert!(
        content_type.starts_with("text/javascript"),
        "{content_type}"
    );
    assert!(r.body.contains("showNotification"));
    // Set up and logged out: still served.
    login(&pool).await;
    let r = send(&router, Call::get("/sw.js")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(
        r.headers[header::CONTENT_TYPE]
            .to_str()
            .unwrap()
            .starts_with("text/javascript")
    );
    // The pure route table agrees.
    use crate::auth::middleware::page_redirect;
    use axum::http::Method;
    assert_eq!(page_redirect(&Method::GET, "/sw.js", false, false), None);
    assert_eq!(page_redirect(&Method::GET, "/sw.js", true, false), None);
    assert_eq!(
        page_redirect(&Method::GET, "/", false, false),
        Some("/setup")
    );
}

// ---------------------------------------------------------------------------
// Bugs found
// ---------------------------------------------------------------------------

/// A5: minute 60 is not a time. `parse_remind_at` only checks `minute % 5 == 0`, so
/// `12:60` (and every `HH:60`) is accepted as a valid reminder.
#[test]
fn remind_at_rejects_minute_sixty() {
    for raw in ["00:60", "12:60", "23:60"] {
        assert_eq!(parse_remind_at(raw), Err(RemindError::Invalid), "{raw}");
    }
}

/// A5: `12:60` through `update_task_dates` must be a 400 `remind_invalid` and write
/// nothing (today the value passes the parser and reaches the database).
#[sqlx::test]
async fn minute_sixty_through_the_function_is_remind_invalid(pool: PgPool) {
    let token = login(&pool).await;
    let (_, handle) = task(&pool, "t", "2026-11-10", None).await;
    let before = world(&pool).await;
    let upd = format!("task={handle}&due_date=2026-11-10&start_date=&remind_at=12%3A60");
    let r = send(&app(&pool), api(UpdateTaskDates::PATH, upd, &token)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(r.body, "ServerError|remind_invalid");
    assert_eq!(world(&pool).await, before);
}
