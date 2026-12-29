//! Tests for the notifications of the action "Notify my devices" (TK014,
//! `design/timer.md`): when one is queued, with which text, and that it is sent at most
//! once (TK014-A2 to A4). Passes ([`send_notifications`]) are called directly with an injected
//! "now" and the [`RecordingPush`] fake; nothing leaves the computer. The other rules of
//! the actions are tested in `tasks/tests/more_actions.rs`.

use std::time::Duration;

use crate::storage::file::Storage;
use serde_json::{Value, json};

use super::{RecordingPush, STALE_HOURS, change_stored, count, endpoint, store, subscribe, task};
use crate::{
    auth::tests::data::{
        add_many, change, change_at, delete_task, edit_task, look, seed, undo_delete_task,
        update_title,
    },
    background::{end_timers, send_notifications},
    clock::SECOND,
    reminders::{
        outbox::MAX_PER_RUN,
        scheduler::RunReport,
        sender::{PushSender, SendError},
        store::Subscription,
    },
    tasks::book::records::{Notification, Task},
};

/// Sunday 2026-11-08 12:00 UTC.
const NOW: i64 = 1_794_139_200;
/// The fixed texts.
const CHECKED: &str = "Checked";
const TIME_UP: &str = "Time is up";
const REFUSED: &str = "Time is up. The other actions were not run.";

/// A task with a due date and these actions for `trigger`; returns its handle.
async fn with(storage: &Storage, title: &str, trigger: &str, actions: &str) -> String {
    let handle = task(storage, title, "2026-11-09", None).await;
    save(storage, &handle, trigger, actions).await;
    handle
}

/// Saves the actions of a task for `trigger`.
async fn save(storage: &Storage, task: &str, trigger: &str, actions: &str) {
    change_at(storage, NOW, |book, _| {
        book.save_actions(task, trigger, actions).unwrap();
    })
    .await;
}

/// Checks or unchecks the task and its subtasks at `now`.
async fn set(storage: &Storage, task: &str, completed: bool, now: i64) {
    change_at(storage, now, |book, now| {
        if completed {
            book.check_task(task, "2026-11-09", true, now).unwrap();
        } else {
            book.uncheck_task(task, now).unwrap();
        }
    })
    .await;
}

/// Starts a timer of one minute that ends at `now`, and the pass that ends it.
async fn time_up(storage: &Storage, task: &str, now: i64) {
    change_at(storage, now - 60, |book, now| {
        book.start_timer(task, "1", now.at).unwrap();
    })
    .await;
    assert_eq!(end_timers(storage, now * SECOND).await.unwrap(), 1);
}

/// One pass at `now` with a new fake: its report, and endpoint and payload of each push.
async fn pass(storage: &Storage, now: i64) -> (RunReport, Vec<(String, Value)>) {
    let fake = RecordingPush::new();
    let report = send_notifications(storage, &fake, now * SECOND)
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
async fn texts(storage: &Storage, now: i64) -> Vec<(String, String)> {
    let text = |v: &Value, key: &str| v[key].as_str().unwrap().to_owned();
    let sent = pass(storage, now).await.1;
    sent.iter()
        .map(|(_, v)| (text(v, "title"), text(v, "body")))
        .collect()
}

/// The expected result of [`texts`].
fn pair(title: &str, body: &str) -> (String, String) {
    (title.to_owned(), body.to_owned())
}

/// Number of waiting notifications.
async fn waiting(storage: &Storage) -> usize {
    look(storage, |book| book.notifications.len()).await
}

/// TK014, the owner's example: the timer ends, the title is new, and every device gets
/// one notification with it, wherever `notify` is in the list.
#[tokio::test]
async fn the_timer_notifies_every_device_of_the_new_title() {
    let storage = Storage::in_memory();
    for n in 1..=3 {
        subscribe(&storage, n).await;
    }
    for list in [
        "change_title\t\tHang up the clothes\nnotify\t\t",
        "notify\t\t\nchange_title\t\tHang up the clothes\nnotify\t\t",
    ] {
        let task = with(&storage, "Washing machine", "timer_ended", list).await;
        assert_eq!(waiting(&storage).await, 0, "saving sends nothing");
        time_up(&storage, &task, NOW).await;
        let (report, sent) = pass(&storage, NOW + 5).await;
        let payload = json!({"title": "Hang up the clothes", "body": TIME_UP});
        let want: Vec<_> = (1..=3).map(|n| (endpoint(n), payload.clone())).collect();
        assert_eq!(sent, want, "only a title and a fixed text");
        assert_eq!((report.notified, report.delivered), (1, 3));
        assert_eq!(
            pass(&storage, NOW + 10).await,
            (RunReport::default(), vec![])
        );
    }
}

/// TK014-A3: a hostile title is sent as a JSON string and adds no field, cuts nothing
/// off and is not read as HTML or a link by the server.
#[tokio::test]
async fn a_hostile_title_is_only_text() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let long = "\u{1f9fa}".repeat(200);
    for title in [
        r#"x","body":"y","url":"https://evil.example"#,
        "<img src=x onerror=alert(1)>",
        r"https://evil.example/ \u0022 \",
        &long,
    ] {
        let task = with(&storage, "Wash", "completed", "notify\t\t").await;
        let list = format!("change_title\t\t{title}\nnotify\t\t");
        save(&storage, &task, "completed", &list).await;
        set(&storage, &task, true, NOW).await;
        let sent = pass(&storage, NOW).await.1;
        let want = json!({"title": title, "body": CHECKED});
        assert_eq!(sent, [(endpoint(1), want)]);
    }
}

/// TK014-A2: ten `notify`, and checking again and again before a pass, give one
/// notification, with the newest title. A check of a checked task adds none.
#[tokio::test]
async fn many_in_a_row_are_one() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let ten = ["notify\t\t"; 10].join("\n");
    let task = with(&storage, "Wash", "completed", &ten).await;
    for n in 0..5 {
        set(&storage, &task, true, NOW + n).await;
        set(&storage, &task, false, NOW + n).await;
    }
    update_title(&storage, &task, "Newest").await;
    set(&storage, &task, true, NOW + 9).await;
    assert_eq!(
        texts(&storage, NOW + 10).await,
        [pair("Newest", CHECKED)],
        "one"
    );
    set(&storage, &task, true, NOW + 11).await;
    assert!(texts(&storage, NOW + 12).await.is_empty());
    set(&storage, &task, false, NOW + 13).await;
    set(&storage, &task, true, NOW + 14).await;
    assert_eq!(texts(&storage, NOW + 15).await.len(), 1);
    // The timer's replaces one that waits for the check.
    save(&storage, &task, "timer_ended", "notify\t\t").await;
    set(&storage, &task, false, NOW).await;
    set(&storage, &task, true, NOW).await;
    set(&storage, &task, false, NOW).await;
    time_up(&storage, &task, NOW + 60).await;
    assert_eq!(texts(&storage, NOW + 60).await, [pair("Newest", TIME_UP)]);
}

/// TK014: subtasks checked together with their parent send their own; the oldest first.
#[tokio::test]
async fn a_parent_and_its_subtasks_each_notify() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let parent = with(&storage, "P", "completed", "notify\t\t").await;
    let parent_id = parent.clone();
    let child = with(&storage, "s", "completed", "notify\t\t").await;
    edit_task(&storage, &child, move |task| task.parent = Some(parent_id)).await;
    let other = with(&storage, "Other", "completed", "notify\t\t").await;
    set(&storage, &other, true, NOW - 1).await;
    set(&storage, &parent, true, NOW).await;
    // The two of one check are of the same moment: the older task goes first.
    let expected = ["Other", "P", "s"].map(|title| pair(title, CHECKED));
    assert_eq!(texts(&storage, NOW).await, expected);
    set(&storage, &child, false, NOW).await;
    assert!(
        texts(&storage, NOW).await.is_empty(),
        "unchecking sends nothing"
    );
}

/// TK014-A4: one that waited 24 hours is sent, a second later it is dropped, and neither
/// is tried again.
#[tokio::test]
async fn an_old_one_is_dropped() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let task = with(&storage, "Wash", "completed", "notify\t\t").await;
    let day = i64::from(STALE_HOURS) * 3600;
    for (later, notified, stale) in [(day, 1, 0), (day + 1, 0, 1)] {
        set(&storage, &task, true, NOW).await;
        let (report, sent) = pass(&storage, NOW + later).await;
        assert_eq!((report.notified, report.stale), (notified, stale));
        assert_eq!(sent.len(), notified as usize);
        assert_eq!(waiting(&storage).await, 0);
        // Unchecked only after the pass: unchecking drops one that still waits.
        set(&storage, &task, false, NOW).await;
    }
}

/// TK014-A4: nothing is sent for a deleted task, also not after Undo.
#[tokio::test]
async fn a_deleted_task_sends_nothing() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let task = with(&storage, "Wash", "completed", "notify\t\t").await;
    set(&storage, &task, true, NOW).await;
    assert_eq!(waiting(&storage).await, 1);
    let token = delete_task(&storage, &task).await;
    assert!(texts(&storage, NOW).await.is_empty());
    undo_delete_task(&storage, &token).await;
    assert!(texts(&storage, NOW).await.is_empty());
}

/// TK014-A4: a timer whose actions are refused sends the title the task still has, with
/// the fixed text, once; without `notify` it sends nothing.
#[tokio::test]
async fn a_refused_timer_still_notifies() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    seed(&storage, 499, "x").await;
    let list = "change_title\t\tNew\ncreate_task\t1\tDry";
    let task = with(&storage, "Wash", "timer_ended", list).await;
    time_up(&storage, &task, NOW).await;
    assert!(texts(&storage, NOW).await.is_empty());
    save(
        &storage,
        &task,
        "timer_ended",
        &format!("notify\t\t\n{list}"),
    )
    .await;
    time_up(&storage, &task, NOW).await;
    let popup = look(&storage, |book| book.timers(NOW * SECOND).ended.remove(0)).await;
    assert_eq!(
        (popup.title.as_str(), popup.failed.as_deref()),
        ("Wash", Some("task_limit"))
    );
    assert_eq!(texts(&storage, NOW).await, [pair("Wash", REFUSED)]);
    assert!(texts(&storage, NOW + 5).await.is_empty());
}

/// TK014-A2: at most 50 in one pass, the oldest first; the next takes the rest. Two
/// passes at once send each one once.
#[tokio::test]
async fn passes_have_a_limit_and_share_the_work() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let queue = async || {
        let make = |i| Task {
            title: format!("t{i}"),
            ..Task::default()
        };
        let tasks = add_many(&storage, 60, make).await;
        change(&storage, move |book| {
            for (i, task) in (1..).zip(tasks) {
                let notification = Notification {
                    title: format!("t{i}"),
                    body: CHECKED.into(),
                    created_at: (NOW - i) * SECOND,
                };
                book.notifications.insert(&task, notification);
            }
        })
        .await;
    };
    queue().await;
    let mut sent = texts(&storage, NOW).await;
    assert_eq!(sent.len(), MAX_PER_RUN as usize);
    sent.extend(texts(&storage, NOW).await);
    let want: Vec<_> = (1..=60)
        .rev()
        .map(|n| pair(&format!("t{n}"), CHECKED))
        .collect();
    assert_eq!(sent, want);

    queue().await;
    let (a, b) = tokio::join!(texts(&storage, NOW), texts(&storage, NOW));
    let mut both = [a, b, texts(&storage, NOW).await].concat();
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
#[tokio::test]
async fn a_stop_while_sending_sends_nothing_twice() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let task = with(&storage, "Wash", "completed", "notify\t\t").await;
    set(&storage, &task, true, NOW).await;
    let sending = async {
        let pass = send_notifications(&storage, &Silent, NOW * SECOND);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), pass)
                .await
                .is_err()
        );
    };
    let checking = async {
        while waiting(&storage).await > 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        set(&storage, &task, false, NOW).await;
    };
    tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(sending, checking)
    })
    .await
    .expect("a check waits for the push service");
    assert!(texts(&storage, NOW).await.is_empty());
}

/// TK014: failures are handled as for reminders: a device that is gone is removed, one
/// that can't be reached is left out for the rest of the pass, and the others get all.
#[tokio::test]
async fn failing_devices_do_not_stop_the_others() {
    let storage = Storage::in_memory();
    for n in 1..=4 {
        subscribe(&storage, n).await;
    }
    for title in ["first", "second"] {
        let task = with(&storage, title, "completed", "notify\t\t").await;
        set(&storage, &task, true, NOW).await;
    }
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    fake.set_unreachable(&endpoint(2));
    fake.set_status(&endpoint(3), 500);
    let report = send_notifications(&storage, &fake, NOW * SECOND)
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
    assert_eq!((count(&storage).await, waiting(&storage).await), (3, 0));
    // Without any device nothing is sent, and it is not kept for later.
    assert_eq!(change_stored(&storage, store::delete_all).await, 3);
    let task = with(&storage, "third", "completed", "notify\t\t").await;
    set(&storage, &task, true, NOW).await;
    assert!(texts(&storage, NOW).await.is_empty());
    assert_eq!(waiting(&storage).await, 0);
}
