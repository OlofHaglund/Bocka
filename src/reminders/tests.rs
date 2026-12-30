//! Tests for reminders (TK006) and its abuse cases A1 to A7, written from
//! `user-stories/TK006-Reminders.md` and `design/reminders.md`.
//!
//! Pure rules (`remind_at`, endpoint, keys) are plain tests. The scheduler is
//! driven directly with an injected "now" and the [`RecordingPush`] fake (no
//! network). The HTTP tests call the real router in-process through the shared
//! harness. All instants are written as text and turned into Unix seconds by [`epoch`].

mod action_notifications;
mod notifications;
mod real_push;
mod sending;
mod stored_keys;

use crate::storage::file::Storage;
use axum::http::{StatusCode, header};
use jiff::{SignedDuration, Timestamp, tz::TimeZone};
use leptos::server_fn::ServerFn;

use super::{
    api::{DueReminder, DueReminders, PushPublicKey, SavePushSubscription},
    delivery::{MAX_PER_RUN, RunReport, STALE_HOURS},
    endpoint::{ENDPOINT_MAX, validate_endpoint, validate_keys},
    keys,
    sender::{PushSender, RecordingPush},
    store,
};
use crate::{
    auth::{
        service,
        tests::{
            data::{self, set_completed, update_dates},
            harness::{
                BAD_ORIGINS, BODY_LIMIT, Call, api, app, change_stored, enc, redirects_to, send,
                set_up_and_log_in as login, state_of, stored_texts,
            },
        },
    },
    background::send_reminders,
    clock::SECOND,
    storage::{Read as _, WriteText as _},
    tasks::{
        api::{CreateTask, ListTasks, UpdateTaskDates},
        book::{
            Moment,
            create::NewTask,
            records::{TASKS, Task},
        },
        error::TaskError,
        recurrence::RecurFields,
        validation::{RemindError, parse_remind_at, validate_remind},
    },
};

/// A valid `auth` secret (16 zero bytes, base64url).
const AUTH: &str = "AAAAAAAAAAAAAAAAAAAAAA";

/// A valid password for the owner of the service-level tests.
const PASSWORD: &str = "correct horse battery";

/// Unix seconds of a time, e.g. `"2026-11-10 09:00+00"`.
fn epoch(text: &str) -> i64 {
    data::time(text) / SECOND
}

/// A valid `p256dh` key: the instance's own public key is a valid P-256 point.
async fn p256dh(storage: &Storage) -> String {
    keys::load_or_create(storage).await.unwrap().public
}

/// The endpoint of the `n`th test subscription.
fn endpoint(n: usize) -> String {
    format!("https://fcm.googleapis.com/fcm/send/sub{n}")
}

/// Stores subscription `n` (valid endpoint and keys).
async fn subscribe(storage: &Storage, n: usize) {
    let key = p256dh(storage).await;
    store::save(storage, &endpoint(n), &key, AUTH)
        .await
        .unwrap();
}

/// The stored subscriptions by endpoint.
async fn subscriptions(storage: &Storage) -> Vec<(String, store::Stored)> {
    storage
        .read(|tx| tx.all(&store::SUBSCRIPTIONS))
        .await
        .unwrap()
}

/// The endpoints of the stored subscriptions, oldest first.
async fn endpoints(storage: &Storage) -> Vec<String> {
    let all = storage.read(store::all).await.unwrap();
    all.into_iter().map(|s| s.endpoint).collect()
}

/// Number of stored subscriptions.
async fn count(storage: &Storage) -> usize {
    subscriptions(storage).await.len()
}

/// One pass of the reminders at `now` (seconds).
async fn run_once(
    storage: &Storage,
    sender: &impl PushSender,
    now: i64,
) -> Result<RunReport, TaskError> {
    send_reminders(storage, sender, now * SECOND).await
}

/// The popup list at `now` (seconds), in the stored time zone.
async fn popup(storage: &Storage, now: i64) -> Vec<DueReminder> {
    data::look(storage, move |book| {
        let zone = book.zone_or_stored(None);
        book.due_reminders(Moment {
            at: now * SECOND,
            calendar: &zone,
        })
    })
    .await
}

/// Inserts an active task with a due date and a reminder time (`HH:MM`) directly;
/// returns its handle.
async fn task(storage: &Storage, title: &str, due: &str, remind: Option<&str>) -> String {
    data::add_task(storage, reminding(title, due, remind)).await
}

/// The record of an active task with a due date and a reminder time.
fn reminding(title: &str, due: &str, remind: Option<&str>) -> Task {
    Task {
        title: title.into(),
        due: Some(data::day(due)),
        remind_at: remind.and_then(|time| parse_remind_at(time).unwrap()),
        ..Task::default()
    }
}

/// `reminded_for` of the task `handle`.
async fn reminded_for(storage: &Storage, handle: &str) -> Option<String> {
    let day = data::task(storage, handle).await.reminded_for;
    day.map(|day| day.to_string())
}

/// Sets the stored owner zone.
async fn set_zone(storage: &Storage, zone: &str) {
    let zone = zone.to_owned();
    data::change(storage, move |book| book.remember_zone(&zone)).await;
}

/// The name of the time zone that counts while no page is open.
async fn zone(storage: &Storage) -> String {
    data::look(storage, |book| book.zone_or_stored(None).name().to_owned()).await
}

/// Everything the reminder area stores: the tasks, all subscriptions and the zone. A request that must write nothing leaves this unchanged.
async fn world(storage: &Storage) -> String {
    let tasks = data::world(storage).await;
    let subs = stored_texts(storage, &store::SUBSCRIPTIONS).await;
    let zone = zone(storage).await;
    format!("{tasks} {subs:?} {zone}")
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
#[tokio::test]
async fn malformed_keys_are_refused() {
    let storage = Storage::in_memory();
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let good = p256dh(&storage).await;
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
#[tokio::test]
async fn store_validates_before_writing() {
    let storage = Storage::in_memory();
    let key = p256dh(&storage).await;
    for bad in [
        "http://fcm.googleapis.com/x",
        "https://127.0.0.1/",
        "https://evil.example/",
    ] {
        let r = store::save(&storage, bad, &key, AUTH).await;
        assert!(matches!(r, Err(TaskError::PushEndpoint)), "{bad}");
    }
    let r = store::save(&storage, &endpoint(1), "bad", AUTH).await;
    assert!(matches!(r, Err(TaskError::PushKeys)));
    let r = store::save(&storage, &endpoint(1), &key, "bad").await;
    assert!(matches!(r, Err(TaskError::PushKeys)));
    assert_eq!(count(&storage).await, 0);
    store::save(&storage, &endpoint(1), &key, AUTH)
        .await
        .unwrap();
    assert_eq!(count(&storage).await, 1);
}

/// A5: saving the same endpoint again refreshes it and does not add a row.
#[tokio::test]
async fn the_same_endpoint_is_stored_once() {
    let storage = Storage::in_memory();
    for _ in 0..3 {
        subscribe(&storage, 1).await;
    }
    assert_eq!(count(&storage).await, 1);
}

/// A2, A5: the 11th subscription removes the oldest; a flood stays at 10 and keeps
/// the newest ones.
#[tokio::test]
async fn the_eleventh_subscription_removes_the_oldest() {
    let storage = Storage::in_memory();
    for n in 1..=10 {
        subscribe(&storage, n).await;
    }
    assert_eq!(count(&storage).await, 10);
    subscribe(&storage, 11).await;
    let all = endpoints(&storage).await;
    assert_eq!(all.len(), 10);
    assert!(!all.contains(&endpoint(1)), "oldest kept: {all:?}");
    assert!(all.contains(&endpoint(11)));
    for n in 12..=40 {
        subscribe(&storage, n).await;
    }
    assert_eq!(count(&storage).await, 10);
    let all = endpoints(&storage).await;
    assert!(all.contains(&endpoint(40)));
    assert!(!all.contains(&endpoint(30)));
}

/// A2: a password change deletes every push subscription (and a refused change
/// keeps them).
#[tokio::test]
async fn a_password_change_deletes_all_subscriptions() {
    let storage = Storage::in_memory();
    let s = state_of(&storage);
    let token = service::setup(&s, PASSWORD, PASSWORD, "203.0.113.5", None)
        .await
        .unwrap()
        .token;
    for n in 1..=3 {
        subscribe(&storage, n).await;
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
    assert_eq!(count(&storage).await, 3);
    service::change_password(&s, Some(&token), PASSWORD, other, other, "203.0.113.5")
        .await
        .unwrap();
    assert_eq!(count(&storage).await, 0);
}

/// A2: the CLI password reset deletes every push subscription.
#[tokio::test]
async fn the_cli_reset_deletes_all_subscriptions() {
    let storage = Storage::in_memory();
    for n in 1..=3 {
        subscribe(&storage, n).await;
    }
    crate::auth::cli::reset_password(&storage).await.unwrap();
    assert_eq!(count(&storage).await, 0);
}

// ---------------------------------------------------------------------------
// Scheduler (A4)
// ---------------------------------------------------------------------------

/// A4: a due reminder is sent once to every subscription with the title payload,
/// gets `reminded_for`, and a second run sends nothing.
#[tokio::test]
async fn a_due_reminder_is_sent_once_to_every_subscription() {
    let storage = Storage::in_memory();
    for n in 1..=3 {
        subscribe(&storage, n).await;
    }
    let id = task(&storage, "buy milk", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 09:00:30+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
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
    assert_eq!(
        reminded_for(&storage, &id).await.as_deref(),
        Some("2026-11-10")
    );
    let stored = subscriptions(&storage).await;
    let ok = stored.iter().filter(|(_, s)| s.last_success_at.is_some());
    assert_eq!(ok.count(), 3);
    fake.clear();
    for later in [
        "2026-11-10 09:01+00",
        "2026-11-10 12:00+00",
        "2026-11-11 00:00+00",
    ] {
        let now = epoch(later);
        let again = run_once(&storage, &fake, now).await.unwrap();
        assert_eq!(again, Default::default(), "{later}");
    }
    assert!(fake.sent().is_empty());
}

/// A4: a completed task, a task without a reminder and a future time send nothing;
/// the instant itself fires.
#[tokio::test]
async fn only_active_due_tasks_with_a_reminder_fire() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let done = task(&storage, "done", "2026-11-10", Some("09:00")).await;
    data::complete_days_ago(&storage, &done, 0).await;
    task(&storage, "no reminder", "2026-11-10", None).await;
    data::add(&storage, "no due", None, None).await;
    let future = task(&storage, "future", "2026-11-10", Some("09:05")).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 09:04:59+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!(report, Default::default());
    assert!(fake.sent().is_empty());
    assert_eq!(reminded_for(&storage, &done).await, None);
    assert_eq!(reminded_for(&storage, &future).await, None);
    let now = epoch("2026-11-10 09:05:00+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!(report.notified, 1);
    assert_eq!(fake.sent().len(), 1);
    assert!(fake.sent()[0].payload.contains("future"));
}

/// A4: a reminder whose fire time is over 24 hours old is marked and not sent; at
/// exactly 24 hours it is still sent.
#[tokio::test]
async fn stale_reminders_are_marked_not_sent() {
    let storage = Storage::in_memory();
    assert_eq!(STALE_HOURS, 24);
    subscribe(&storage, 1).await;
    let stale = task(&storage, "old", "2026-11-10", Some("09:00")).await;
    let edge = task(&storage, "edge", "2026-11-10", Some("09:30")).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-11 09:30+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!((report.stale, report.notified), (1, 1), "{report:?}");
    let sent = fake.sent();
    assert_eq!(sent.len(), 1);
    assert!(sent[0].payload.contains("edge"), "{}", sent[0].payload);
    assert_eq!(
        reminded_for(&storage, &stale).await.as_deref(),
        Some("2026-11-10")
    );
    assert_eq!(
        reminded_for(&storage, &edge).await.as_deref(),
        Some("2026-11-10")
    );
    fake.clear();
    let report = run_once(&storage, &fake, now + 60).await.unwrap();
    assert_eq!(report, Default::default());
    assert!(fake.sent().is_empty());
}

/// A4: a server that was down for days sends nothing for reminders of the past.
#[tokio::test]
async fn a_long_outage_sends_no_burst() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    for day in 1..=9 {
        task(
            &storage,
            &format!("t{day}"),
            &format!("2026-11-0{day}"),
            Some("08:00"),
        )
        .await;
    }
    let fake = RecordingPush::new();
    let now = epoch("2026-11-20 12:00+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!((report.stale, report.notified), (9, 0));
    assert!(fake.sent().is_empty());
}

/// A4: a recurring task that moves on fires again for the new due date.
#[tokio::test]
async fn a_recurring_task_fires_again_for_the_new_due_date() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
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
    let now = epoch("2026-11-10 08:00+00");
    let handle = data::create(&storage, &new, now).await;
    let fake = RecordingPush::new();
    let first = epoch("2026-11-10 09:30+00");
    assert_eq!(run_once(&storage, &fake, first).await.unwrap().notified, 1);
    set_completed(&storage, &handle, true, "2026-11-10", first).await;
    let due = data::due_of(&storage, &handle).await.unwrap();
    assert_eq!(due, "2026-11-17");
    // Moved on, but the new time has not come.
    assert_eq!(
        run_once(&storage, &fake, first + 60).await.unwrap(),
        Default::default()
    );
    fake.clear();
    let second = epoch("2026-11-17 09:00+00");
    assert_eq!(run_once(&storage, &fake, second).await.unwrap().notified, 1);
    assert_eq!(fake.sent().len(), 1);
    assert_eq!(
        reminded_for(&storage, &handle).await.as_deref(),
        Some("2026-11-17")
    );
    assert_eq!(
        run_once(&storage, &fake, second + 30).await.unwrap(),
        Default::default()
    );
}

/// A4: more than 50 due reminders are spread over runs, none sent twice.
#[tokio::test]
async fn more_than_fifty_reminders_are_spread_over_runs() {
    let storage = Storage::in_memory();
    assert_eq!(MAX_PER_RUN, 50);
    subscribe(&storage, 1).await;
    let make = |i| reminding(&format!("t{i}"), "2026-11-10", Some("09:00"));
    data::add_many(&storage, 120, make).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 09:10+00");
    let mut notified = Vec::new();
    for _ in 0..4 {
        notified.push(run_once(&storage, &fake, now).await.unwrap().notified);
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
#[tokio::test]
async fn a_changed_time_or_due_date_fires_again() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let handle = task(&storage, "report", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let none = RecurFields::default();
    let now = epoch("2026-11-10 09:10+00");
    assert_eq!(run_once(&storage, &fake, now).await.unwrap().notified, 1);
    // Same values: nothing new.
    update_dates(&storage, &handle, "2026-11-10", "", &none, "09:00").await;
    assert_eq!(run_once(&storage, &fake, now).await.unwrap().notified, 0);
    // A new time that has passed fires again.
    update_dates(&storage, &handle, "2026-11-10", "", &none, "09:05").await;
    assert_eq!(reminded_for(&storage, &handle).await, None);
    assert_eq!(run_once(&storage, &fake, now).await.unwrap().notified, 1);
    // A new due date fires once its time has come.
    update_dates(&storage, &handle, "2026-11-12", "", &none, "09:05").await;
    assert_eq!(run_once(&storage, &fake, now).await.unwrap().notified, 0);
    let later = epoch("2026-11-12 09:05+00");
    assert_eq!(run_once(&storage, &fake, later).await.unwrap().notified, 1);
    // Removing the reminder stops it.
    update_dates(&storage, &handle, "2026-11-13", "", &none, "").await;
    let much_later = epoch("2026-11-13 23:00+00");
    assert_eq!(
        run_once(&storage, &fake, much_later)
            .await
            .unwrap()
            .notified,
        0
    );
    assert_eq!(fake.sent().len(), 3);
}

/// With no subscription the reminder is still marked (no burst when one is added).
#[tokio::test]
async fn without_subscriptions_the_reminder_is_still_marked() {
    let storage = Storage::in_memory();
    let id = task(&storage, "lonely", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 10:00+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!((report.notified, report.delivered), (1, 0));
    assert!(fake.sent().is_empty());
    assert_eq!(
        reminded_for(&storage, &id).await.as_deref(),
        Some("2026-11-10")
    );
    subscribe(&storage, 1).await;
    assert_eq!(
        run_once(&storage, &fake, now + 60).await.unwrap(),
        Default::default()
    );
    assert!(fake.sent().is_empty());
}

/// Owner's zone: Stockholm 09:00 is 08:00 UTC in winter and 07:00 UTC in summer;
/// UTC is the default.
#[tokio::test]
async fn the_reminder_fires_in_the_owners_zone() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    set_zone(&storage, "Europe/Stockholm").await;
    let winter = task(&storage, "winter", "2026-01-15", Some("09:00")).await;
    let summer = task(&storage, "summer", "2026-07-15", Some("09:00")).await;
    let fake = RecordingPush::new();
    let before = epoch("2026-01-15 07:59:59+00");
    assert_eq!(run_once(&storage, &fake, before).await.unwrap().notified, 0);
    let at = epoch("2026-01-15 08:00:00+00");
    assert_eq!(run_once(&storage, &fake, at).await.unwrap().notified, 1);
    assert_eq!(
        reminded_for(&storage, &winter).await.as_deref(),
        Some("2026-01-15")
    );
    assert_eq!(reminded_for(&storage, &summer).await, None);
    // The summer task has not fired yet at 06:59:59 UTC (within 24 h of its time).
    let before = epoch("2026-07-15 06:59:59+00");
    assert_eq!(run_once(&storage, &fake, before).await.unwrap().notified, 0);
    let at = epoch("2026-07-15 07:00:00+00");
    assert_eq!(run_once(&storage, &fake, at).await.unwrap().notified, 1);
    assert_eq!(
        reminded_for(&storage, &summer).await.as_deref(),
        Some("2026-07-15")
    );
}

/// The default zone is UTC.
#[tokio::test]
async fn the_default_zone_is_utc() {
    let storage = Storage::in_memory();
    assert_eq!(zone(&storage).await, "UTC");
}

/// A2: 404 and 410 answers delete that subscription, the others stay.
#[tokio::test]
async fn gone_subscriptions_are_deleted() {
    let storage = Storage::in_memory();
    for n in 1..=4 {
        subscribe(&storage, n).await;
    }
    task(&storage, "t", "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    fake.set_status(&endpoint(2), 404);
    let now = epoch("2026-11-10 09:10+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!((report.removed, report.delivered, report.failed), (2, 2, 0));
    assert_eq!(endpoints(&storage).await, [endpoint(3), endpoint(4)]);
}

/// 500 and an unreachable push service keep the subscription; the reminder is
/// still marked, and an unreachable subscription is skipped for the rest of the run.
#[tokio::test]
async fn server_errors_and_unreachable_services_keep_the_subscription() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    subscribe(&storage, 2).await;
    subscribe(&storage, 3).await;
    let a = task(&storage, "a", "2026-11-10", Some("09:00")).await;
    let b = task(&storage, "b", "2026-11-10", Some("09:05")).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 500);
    fake.set_unreachable(&endpoint(2));
    let now = epoch("2026-11-10 09:10+00");
    let report = run_once(&storage, &fake, now).await.unwrap();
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
    assert_eq!(count(&storage).await, 3);
    assert_eq!(
        reminded_for(&storage, &a).await.as_deref(),
        Some("2026-11-10")
    );
    assert_eq!(
        reminded_for(&storage, &b).await.as_deref(),
        Some("2026-11-10")
    );
}

/// A6: the payload is JSON, so a hostile title is a string, never markup the
/// scheduler builds; only `title` and `time` are in it.
#[tokio::test]
async fn a_hostile_title_is_only_a_json_string_in_the_payload() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let hostile = "<img src=x onerror=alert(1)>\"\\ \u{2028}";
    task(&storage, hostile, "2026-11-10", Some("09:00")).await;
    let fake = RecordingPush::new();
    let now = epoch("2026-11-10 09:10+00");
    run_once(&storage, &fake, now).await.unwrap();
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
#[tokio::test]
async fn list_tasks_stores_only_a_valid_zone() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = app(&storage);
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
        assert_eq!(zone(&storage).await, "UTC", "{bad}");
    }
    send(&router, call(None)).await;
    assert_eq!(zone(&storage).await, "UTC");
    let r = send(&router, call(Some("Europe/Stockholm"))).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(zone(&storage).await, "Europe/Stockholm");
    // An invalid cookie later does not overwrite it.
    send(&router, call(Some("Nowhere/Land"))).await;
    assert_eq!(zone(&storage).await, "Europe/Stockholm");
}

/// The popup list holds active tasks fired within the last 12 hours, earliest
/// first, and nothing else.
#[tokio::test]
async fn due_reminders_returns_only_active_recently_fired_tasks() {
    let storage = Storage::in_memory();
    task(&storage, "fresh", "2026-11-10", Some("09:00")).await;
    task(&storage, "older", "2026-11-10", Some("00:05")).await;
    task(&storage, "too old", "2026-11-09", Some("23:55")).await;
    task(&storage, "future", "2026-11-10", Some("18:00")).await;
    let done = task(&storage, "completed", "2026-11-10", Some("09:00")).await;
    data::complete_days_ago(&storage, &done, 0).await;
    task(&storage, "no reminder", "2026-11-10", None).await;
    let now = epoch("2026-11-10 12:00+00");
    let list = popup(&storage, now).await;
    let titles: Vec<&str> = list.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["older", "fresh"], "{list:?}");
    assert_eq!(list[1].due_date, "2026-11-10");
    assert_eq!(list[1].time, "09:00");
    assert_eq!(list[1].id.len(), 36, "handle: {}", list[1].id);
    // 12 hours exactly is out, just inside is in.
    let now = epoch("2026-11-10 12:04:59+00");
    let list = popup(&storage, now).await;
    assert!(list.iter().any(|d| d.title == "older"), "{list:?}");
    let now = epoch("2026-11-10 12:05:00+00");
    let list = popup(&storage, now).await;
    assert!(!list.iter().any(|d| d.title == "older"), "{list:?}");
    // The list is capped.
    let make = |i| reminding(&format!("m{i}"), "2026-11-10", Some("09:00"));
    data::add_many(&storage, 80, make).await;
    let now = epoch("2026-11-10 10:00+00");
    let list = popup(&storage, now).await;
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
#[tokio::test]
async fn save_push_subscription_stores_and_reports_codes() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let key = p256dh(&storage).await;
    let router = app(&storage);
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
    assert_eq!(count(&storage).await, 1);
    let before = world(&storage).await;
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
    assert_eq!(world(&storage).await, before);
}

/// A5: an oversized body is refused by the body limit and writes nothing.
#[tokio::test]
async fn oversized_bodies_write_nothing() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let key = p256dh(&storage).await;
    let handle = task(&storage, "t", "2026-11-10", Some("09:00")).await;
    let router = app(&storage);
    let before = world(&storage).await;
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
    assert_eq!(world(&storage).await, before);
}

/// A7: a foreign, `null` or missing `Origin` on `save_push_subscription` is 403
/// `origin` and writes nothing.
#[tokio::test]
async fn save_push_subscription_rejects_a_bad_origin() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let key = p256dh(&storage).await;
    let router = app(&storage);
    let before = world(&storage).await;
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
    assert_eq!(count(&storage).await, 0);
    assert_eq!(world(&storage).await, before);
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
#[tokio::test]
async fn without_a_session_all_functions_answer_401() {
    let storage = Storage::in_memory();
    let key = p256dh(&storage).await;
    task(&storage, "TOPSECRET-TITLE", "2026-11-10", Some("00:00")).await;
    let router = app(&storage);
    let before = world(&storage).await;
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
    assert_eq!(world(&storage).await, before);
}

/// A3, A7: with a session `push_public_key` returns the public key (a 65-byte
/// point) only, never the private key, with `private, no-store`.
#[tokio::test]
async fn push_public_key_returns_only_the_public_key() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let router = app(&storage);
    let mut call = api(PushPublicKey::PATH, "", &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers[header::CACHE_CONTROL], "private, no-store");
    let public: String = serde_json::from_str(&r.body).unwrap();
    let text = stored_texts(&storage, &keys::KEYS).await.remove(0).1;
    let stored: serde_json::Value = serde_json::from_str(&text).unwrap();
    let half = |name: &str| stored[name].as_str().unwrap().to_owned();
    let stored = (half("private"), half("public"));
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
#[tokio::test]
async fn the_private_key_never_leaves_the_server() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let key = p256dh(&storage).await;
    let loaded = keys::load_or_create(&storage).await.unwrap();
    let text = stored_texts(&storage, &keys::KEYS).await.remove(0).1;
    let stored: serde_json::Value = serde_json::from_str(&text).unwrap();
    let private = stored["private"].as_str().unwrap().to_owned();
    assert!(!private.is_empty());
    let debug = format!("{loaded:?} {loaded:#?}");
    assert!(!debug.contains(&private), "{debug}");
    assert!(debug.contains("redacted"));
    assert!(debug.contains(&loaded.public));
    assert!(loaded.signing_key().is_some());
    subscribe(&storage, 1).await;
    let subs = storage.read(store::all).await.unwrap();
    let debug = format!("{subs:?}");
    assert!(!debug.contains(&key) && !debug.contains("sub1"), "{debug}");
    task(&storage, "t", "2026-11-10", Some("09:00")).await;
    let router = app(&storage);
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
#[tokio::test]
async fn due_reminders_over_http_returns_the_recent_active_tasks() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let hostile = "<img src=x onerror=alert(1)>";
    // Fired two hours ago in UTC, whatever the time of day is now.
    let hours_ago = |hours: i64, title: &str| {
        let at = Timestamp::now() - SignedDuration::from_hours(hours);
        let at = TimeZone::UTC.to_datetime(at);
        let (due, time) = (at.date().to_string(), at.strftime("%H:00").to_string());
        data::add_task(&storage, reminding(title, &due, Some(&time)))
    };
    let handle = hours_ago(2, hostile).await;
    hours_ago(20, "long ago").await;
    let router = app(&storage);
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
    data::complete_days_ago(&storage, &handle, 0).await;
    let mut call = api(DueReminders::PATH, "", &token);
    call.origin = None;
    let r = send(&router, call).await;
    assert_eq!(r.body, "[]");
}

/// A6: a hostile title with a reminder is escaped in the server-rendered row, which
/// shows the bell and the time; the popup itself is filled in the browser from the
/// JSON above, so only the row markup is checked here.
#[tokio::test]
async fn a_hostile_title_is_escaped_in_the_row_with_a_reminder() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let hostile = "<img src=x onerror=alert(1)><script>alert(2)</script>";
    task(&storage, hostile, "2026-11-10", Some("09:05")).await;
    let r = send(&app(&storage), Call::get("/?view=all").session(&token)).await;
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
#[tokio::test]
async fn hostile_remind_at_is_refused_through_the_functions() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let handle = task(&storage, "t", "2026-11-10", None).await;
    let router = app(&storage);
    let before = world(&storage).await;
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
    assert_eq!(world(&storage).await, before);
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
    let (_, made) = data::task_called(&storage, "with reminder").await;
    assert_eq!(made.remind_at.unwrap().to_string(), "08:30");
}

/// A5: a stored reminder off the 5-minute grid is an error when it is read, also when the
/// application was bypassed.
#[tokio::test]
async fn a_stored_time_off_the_grid_is_refused() {
    let storage = Storage::in_memory();
    let handle = task(&storage, "a", "2026-11-10", Some("09:00")).await;
    let good = stored_texts(&storage, &TASKS).await.remove(0).1;
    for bad in ["09:03", "09:00:30", "9:00", "24:00", ""] {
        let text = good.replace("\"09:00\"", &format!("{bad:?}"));
        assert_ne!(text, good);
        let id = handle.clone();
        change_stored(&storage, move |tx| tx.put_text(TASKS.name(), &id, &text)).await;
        let read = crate::tasks::book::read(&storage, |_| Ok(())).await;
        assert!(read.is_err(), "{bad:?}");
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
    // Only the other half of the worker is loaded.
    assert_eq!(code.matches("importScripts").count(), 1);
    assert!(code.contains("importScripts('/sw-local.js');"));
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
#[tokio::test]
async fn sw_js_is_served_as_javascript_and_is_exempt_from_the_setup_redirect() {
    let storage = Storage::in_memory();
    let router = app(&storage);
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
    login(&storage).await;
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
#[tokio::test]
async fn minute_sixty_through_the_function_is_remind_invalid() {
    let storage = Storage::in_memory();
    let token = login(&storage).await;
    let handle = task(&storage, "t", "2026-11-10", None).await;
    let before = world(&storage).await;
    let upd = format!("task={handle}&due_date=2026-11-10&start_date=&remind_at=12%3A60");
    let r = send(&app(&storage), api(UpdateTaskDates::PATH, upd, &token)).await;
    assert_eq!(r.status, StatusCode::BAD_REQUEST, "{}", r.body);
    assert_eq!(r.body, "ServerError|remind_invalid");
    assert_eq!(world(&storage).await, before);
}
