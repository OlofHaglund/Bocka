//! Tests for the notifications of the action "Notify my devices" (TK014,
//! `design/timer.md`): when one is queued, with which text, and that it is sent at most
//! once (TK014-A2 to A4). Passes ([`send_waiting`]) are called directly with an injected
//! "now" and the [`RecordingPush`] fake; nothing leaves the computer. The other rules of
//! the actions are tested in `tasks/tests/more_actions.rs`.

use std::time::Duration;

use serde_json::{Value, json};
use sqlx::PgPool;

use super::{
    RecordingPush, STALE_HOURS, change_stored, count, endpoint, storage_of, store, subscribe, task,
};
use crate::{
    reminders::{
        outbox::{MAX_PER_RUN, send_waiting},
        scheduler::RunReport,
        sender::{PushSender, SendError},
        store::Subscription,
    },
    tasks::{
        action_store::save,
        delete::{delete_task, undo_delete_task},
        edit::update_title,
        service::{Check, set_completed_with},
        timer_store::{run_due, start, status},
    },
};

/// Sunday 2026-11-08 12:00 UTC.
const NOW: i64 = 1_794_139_200;
/// The fixed texts.
const CHECKED: &str = "Checked";
const TIME_UP: &str = "Time is up";
const REFUSED: &str = "Time is up. The other actions were not run.";

/// A task with a due date and these actions for `trigger`; returns its handle.
async fn with(pool: &PgPool, title: &str, trigger: &str, actions: &str) -> String {
    let (_, handle) = task(pool, title, "2026-11-09", None).await;
    save(pool, &handle, trigger, actions).await.unwrap();
    handle
}

/// Checks or unchecks the task and its subtasks at `now`.
async fn set(pool: &PgPool, task: &str, completed: bool, now: i64) {
    let check = Check {
        completed,
        complete_subtasks: true,
        shown_due: "2026-11-09",
        zone: "UTC",
    };
    set_completed_with(pool, task, &check, Some(now))
        .await
        .unwrap();
}

/// Starts a timer of one minute that ends at `now`, and the pass that ends it.
async fn time_up(pool: &PgPool, task: &str, now: i64) {
    start(pool, task, "1", Some(now - 60)).await.unwrap();
    assert_eq!(run_due(pool, Some(now)).await.unwrap(), 1);
}

/// One pass at `now` with a new fake: its report, and endpoint and payload of each push.
async fn pass(pool: &PgPool, now: i64) -> (RunReport, Vec<(String, Value)>) {
    let fake = RecordingPush::new();
    let report = send_waiting(pool, &storage_of(pool), &fake, Some(now))
        .await
        .unwrap();
    let sent = fake.sent();
    let sent = sent.iter().map(|s| {
        (
            s.endpoint.clone(),
            serde_json::from_str(&s.payload).unwrap(),
        )
    });
    (report, sent.collect())
}

/// The payloads of one pass at `now` as (title, body).
async fn texts(pool: &PgPool, now: i64) -> Vec<(String, String)> {
    let text = |v: &Value, key: &str| v[key].as_str().unwrap().to_owned();
    let sent = pass(pool, now).await.1;
    sent.iter()
        .map(|(_, v)| (text(v, "title"), text(v, "body")))
        .collect()
}

/// The expected result of [`texts`].
fn pair(title: &str, body: &str) -> (String, String) {
    (title.to_owned(), body.to_owned())
}

/// Number of waiting notifications.
async fn waiting(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM action_notifications")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// TK014, the owner's example: the timer ends, the title is new, and every device gets
/// one notification with it, wherever `notify` is in the list.
#[sqlx::test]
async fn the_timer_notifies_every_device_of_the_new_title(pool: PgPool) {
    for n in 1..=3 {
        subscribe(&pool, n).await;
    }
    for list in [
        "change_title\t\tHang up the clothes\nnotify\t\t",
        "notify\t\t\nchange_title\t\tHang up the clothes\nnotify\t\t",
    ] {
        let task = with(&pool, "Washing machine", "timer_ended", list).await;
        assert_eq!(waiting(&pool).await, 0, "saving sends nothing");
        time_up(&pool, &task, NOW).await;
        let (report, sent) = pass(&pool, NOW + 5).await;
        let payload = json!({"title": "Hang up the clothes", "body": TIME_UP});
        let want: Vec<_> = (1..=3).map(|n| (endpoint(n), payload.clone())).collect();
        assert_eq!(sent, want, "only a title and a fixed text");
        assert_eq!((report.notified, report.delivered), (1, 3));
        assert_eq!(pass(&pool, NOW + 10).await, (RunReport::default(), vec![]));
    }
}

/// TK014-A3: a hostile title is sent as a JSON string and adds no field, cuts nothing
/// off and is not read as HTML or a link by the server.
#[sqlx::test]
async fn a_hostile_title_is_only_text(pool: PgPool) {
    subscribe(&pool, 1).await;
    let long = "\u{1f9fa}".repeat(200);
    for title in [
        r#"x","body":"y","url":"https://evil.example"#,
        "<img src=x onerror=alert(1)>",
        r"https://evil.example/ \u0022 \",
        &long,
    ] {
        let task = with(&pool, "Wash", "completed", "notify\t\t").await;
        let list = format!("change_title\t\t{title}\nnotify\t\t");
        save(&pool, &task, "completed", &list).await.unwrap();
        set(&pool, &task, true, NOW).await;
        let sent = pass(&pool, NOW).await.1;
        let want = json!({"title": title, "body": CHECKED});
        assert_eq!(sent, [(endpoint(1), want)]);
    }
}

/// TK014-A2: ten `notify`, and checking again and again before a pass, give one
/// notification, with the newest title. A check of a checked task adds none.
#[sqlx::test]
async fn many_in_a_row_are_one(pool: PgPool) {
    subscribe(&pool, 1).await;
    let ten = ["notify\t\t"; 10].join("\n");
    let task = with(&pool, "Wash", "completed", &ten).await;
    for n in 0..5 {
        set(&pool, &task, true, NOW + n).await;
        set(&pool, &task, false, NOW + n).await;
    }
    update_title(&pool, &task, "Newest", Some(NOW))
        .await
        .unwrap();
    set(&pool, &task, true, NOW + 9).await;
    assert_eq!(
        texts(&pool, NOW + 10).await,
        [pair("Newest", CHECKED)],
        "one"
    );
    set(&pool, &task, true, NOW + 11).await;
    assert!(texts(&pool, NOW + 12).await.is_empty());
    set(&pool, &task, false, NOW + 13).await;
    set(&pool, &task, true, NOW + 14).await;
    assert_eq!(texts(&pool, NOW + 15).await.len(), 1);
    // The timer's replaces one that waits for the check.
    save(&pool, &task, "timer_ended", "notify\t\t")
        .await
        .unwrap();
    set(&pool, &task, false, NOW).await;
    set(&pool, &task, true, NOW).await;
    set(&pool, &task, false, NOW).await;
    time_up(&pool, &task, NOW + 60).await;
    assert_eq!(texts(&pool, NOW + 60).await, [pair("Newest", TIME_UP)]);
}

/// TK014: subtasks checked together with their parent send their own; the oldest first.
#[sqlx::test]
async fn a_parent_and_its_subtasks_each_notify(pool: PgPool) {
    subscribe(&pool, 1).await;
    let parent = with(&pool, "P", "completed", "notify\t\t").await;
    let child = with(&pool, "s", "completed", "notify\t\t").await;
    sqlx::query(
        "UPDATE tasks SET parent_id = (SELECT id FROM tasks WHERE title = 'P') WHERE title = 's'",
    )
    .execute(&pool)
    .await
    .unwrap();
    let other = with(&pool, "Other", "completed", "notify\t\t").await;
    set(&pool, &other, true, NOW - 1).await;
    set(&pool, &parent, true, NOW).await;
    let want = [
        pair("Other", CHECKED),
        pair("P", CHECKED),
        pair("s", CHECKED),
    ];
    assert_eq!(texts(&pool, NOW).await, want);
    set(&pool, &child, false, NOW).await;
    assert!(
        texts(&pool, NOW).await.is_empty(),
        "unchecking sends nothing"
    );
}

/// TK014-A4: one that waited 24 hours is sent, a second later it is dropped, and neither
/// is tried again.
#[sqlx::test]
async fn an_old_one_is_dropped(pool: PgPool) {
    subscribe(&pool, 1).await;
    let task = with(&pool, "Wash", "completed", "notify\t\t").await;
    let day = i64::from(STALE_HOURS) * 3600;
    for (later, notified, stale) in [(day, 1, 0), (day + 1, 0, 1)] {
        set(&pool, &task, true, NOW).await;
        let (report, sent) = pass(&pool, NOW + later).await;
        assert_eq!((report.notified, report.stale), (notified, stale));
        assert_eq!(sent.len(), notified as usize);
        assert_eq!(waiting(&pool).await, 0);
        // Unchecked only after the pass: unchecking drops one that still waits.
        set(&pool, &task, false, NOW).await;
    }
}

/// TK014-A4: nothing is sent for a deleted task, also not after Undo.
#[sqlx::test]
async fn a_deleted_task_sends_nothing(pool: PgPool) {
    subscribe(&pool, 1).await;
    let task = with(&pool, "Wash", "completed", "notify\t\t").await;
    set(&pool, &task, true, NOW).await;
    assert_eq!(waiting(&pool).await, 1);
    let token = delete_task(&pool, &task).await.unwrap();
    assert!(texts(&pool, NOW).await.is_empty());
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert!(texts(&pool, NOW).await.is_empty());
}

/// TK014-A4: a timer whose actions are refused sends the title the task still has, with
/// the fixed text, once; without `notify` it sends nothing.
#[sqlx::test]
async fn a_refused_timer_still_notifies(pool: PgPool) {
    subscribe(&pool, 1).await;
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT 'x', now() - interval '1 hour' FROM generate_series(1, 499)",
    )
    .execute(&pool)
    .await
    .unwrap();
    let list = "change_title\t\tNew\ncreate_task\t1\tDry";
    let task = with(&pool, "Wash", "timer_ended", list).await;
    time_up(&pool, &task, NOW).await;
    assert!(texts(&pool, NOW).await.is_empty());
    save(&pool, &task, "timer_ended", &format!("notify\t\t\n{list}"))
        .await
        .unwrap();
    time_up(&pool, &task, NOW).await;
    let popup = &status(&pool, Some(NOW)).await.unwrap().ended[0];
    assert_eq!(
        (popup.title.as_str(), popup.failed.as_deref()),
        ("Wash", Some("task_limit"))
    );
    assert_eq!(texts(&pool, NOW).await, [pair("Wash", REFUSED)]);
    assert!(texts(&pool, NOW + 5).await.is_empty());
}

/// TK014-A2: at most 50 in one pass, the oldest first; the next takes the rest. Two
/// passes at once send each one once.
#[sqlx::test]
async fn passes_have_a_limit_and_share_the_work(pool: PgPool) {
    subscribe(&pool, 1).await;
    let queue = "WITH made AS (
             INSERT INTO tasks (title) SELECT 't' || g FROM generate_series(1, 60) g
             RETURNING id, title)
         INSERT INTO action_notifications (task_id, title, body, created_at)
         SELECT id, title, 'Checked',
                to_timestamp($1::bigint::float8) - substr(title, 2)::int * interval '1 second'
           FROM made";
    sqlx::query(queue).bind(NOW).execute(&pool).await.unwrap();
    let mut sent = texts(&pool, NOW).await;
    assert_eq!(sent.len(), MAX_PER_RUN as usize);
    sent.extend(texts(&pool, NOW).await);
    let want: Vec<_> = (1..=60)
        .rev()
        .map(|n| pair(&format!("t{n}"), CHECKED))
        .collect();
    assert_eq!(sent, want);

    sqlx::query(queue).bind(NOW).execute(&pool).await.unwrap();
    let (a, b) = tokio::join!(texts(&pool, NOW), texts(&pool, NOW));
    let mut both = [a, b, texts(&pool, NOW).await].concat();
    let mut all = want.clone();
    both.sort();
    all.sort();
    assert_eq!(both, all);
}

/// A push service that never answers.
struct Silent;

impl PushSender for Silent {
    async fn send(&self, _: &Subscription, _: &str) -> Result<u16, SendError> {
        std::future::pending().await
    }
}

/// TK014-A4: the server stops while it sends (the pass is dropped halfway): the
/// notification is out of the queue already and isn't sent a second time. Checking the
/// task doesn't wait for the push service.
#[sqlx::test]
async fn a_stop_while_sending_sends_nothing_twice(pool: PgPool) {
    subscribe(&pool, 1).await;
    let task = with(&pool, "Wash", "completed", "notify\t\t").await;
    set(&pool, &task, true, NOW).await;
    let sending = async {
        let storage = storage_of(&pool);
        let pass = send_waiting(&pool, &storage, &Silent, Some(NOW));
        assert!(
            tokio::time::timeout(Duration::from_secs(2), pass)
                .await
                .is_err()
        );
    };
    let checking = async {
        while waiting(&pool).await > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        set(&pool, &task, false, NOW).await;
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(sending, checking)
    })
    .await
    .expect("a check waits for the push service");
    assert!(texts(&pool, NOW).await.is_empty());
}

/// TK014: failures are handled as for reminders: a device that is gone is removed, one
/// that can't be reached is left out for the rest of the pass, and the others get all.
#[sqlx::test]
async fn failing_devices_do_not_stop_the_others(pool: PgPool) {
    for n in 1..=4 {
        subscribe(&pool, n).await;
    }
    for title in ["first", "second"] {
        let task = with(&pool, title, "completed", "notify\t\t").await;
        set(&pool, &task, true, NOW).await;
    }
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    fake.set_unreachable(&endpoint(2));
    fake.set_status(&endpoint(3), 500);
    let report = send_waiting(&pool, &storage_of(&pool), &fake, Some(NOW))
        .await
        .unwrap();
    let want = RunReport {
        notified: 2,
        delivered: 2,
        failed: 3,
        removed: 1,
        ..RunReport::default()
    };
    assert_eq!(report, want);
    let devices: Vec<String> = fake.sent().into_iter().map(|s| s.endpoint).collect();
    let order = [1, 2, 3, 4, 3, 4].map(endpoint);
    assert_eq!(devices, order);
    assert_eq!((count(&pool).await, waiting(&pool).await), (3, 0));
    // Without any device nothing is sent, and it is not kept for later.
    assert_eq!(change_stored(&pool, store::delete_all).await, 3);
    let task = with(&pool, "third", "completed", "notify\t\t").await;
    set(&pool, &task, true, NOW).await;
    assert!(texts(&pool, NOW).await.is_empty());
    assert_eq!(waiting(&pool).await, 0);
}
