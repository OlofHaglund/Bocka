//! Tests for what happens while a pass is sending (TK006-A4): the due tasks
//! are marked first, then sent without a lock, and every task and the subscriptions
//! are read again right before their turn.

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use crate::storage::file::Storage;
use tokio::{sync::Notify, time::timeout};

use super::{
    NewTask, PASSWORD, RecordingPush, RecurFields, endpoint, endpoints, epoch, popup, reminded_for,
    run_once, service, set_completed, state_of, subscribe, task, update_dates,
};
use crate::{
    auth::tests::data::{self, delete_task, remove_tasks, update_title},
    reminders::{
        scheduler::RunReport,
        sender::{PushSender, SendError},
        store::Subscription,
    },
};

/// Bound of everything that must not wait for the push service.
const RIGHT_AWAY: Duration = Duration::from_secs(5);
/// Bound of a whole pass, so a bug fails the test instead of hanging it.
const PASS_LIMIT: Duration = Duration::from_secs(30);

/// A [`RecordingPush`] whose very first push stays unanswered until `release`.
#[derive(Default)]
struct PausingPush {
    /// Records and answers.
    inner: RecordingPush,
    /// Whether the first push was already asked for.
    paused: AtomicBool,
    /// Signalled when the first push is waiting.
    waiting: Notify,
    /// Lets the first push go on.
    release: Notify,
}

impl PushSender for PausingPush {
    async fn send(&self, subscription: &Subscription, payload: &str) -> Result<u16, SendError> {
        let answer = self.inner.send(subscription, payload).await;
        if !self.paused.swap(true, Ordering::SeqCst) {
            self.waiting.notify_one();
            self.release.notified().await;
        }
        answer
    }
}

impl PausingPush {
    /// What was sent so far, in order: subscription endpoint and notification title.
    fn sent(&self) -> Vec<(String, String)> {
        sent(&self.inner)
    }
}

/// What `fake` was asked to send, in order: endpoint and notification title.
fn sent(fake: &RecordingPush) -> Vec<(String, String)> {
    let title = |payload: &str| {
        let json: serde_json::Value = serde_json::from_str(payload).unwrap();
        json["title"].as_str().unwrap().to_owned()
    };
    fake.sent()
        .iter()
        .map(|s| (s.endpoint.clone(), title(&s.payload)))
        .collect()
}

/// The entry of [`sent`] for subscription `n` and the task `title`.
fn push(n: usize, title: &str) -> (String, String) {
    (endpoint(n), format!("Due: {title}"))
}

/// Runs a pass and does `action` while its first push is waiting for an answer.
async fn run_during_first_push(
    storage: &Storage,
    fake: &PausingPush,
    now: i64,
    action: impl Future<Output = ()>,
) -> RunReport {
    let meanwhile = async {
        fake.waiting.notified().await;
        action.await;
        fake.release.notify_one();
    };
    let both = async { tokio::join!(run_once(storage, fake, now), meanwhile) };
    timeout(PASS_LIMIT, both)
        .await
        .expect("pass hangs")
        .0
        .unwrap()
}

/// One subscription and two reminders that are due at the returned time, "first" and
/// "second"; also the handle of the second.
async fn two_due(storage: &Storage) -> (i64, String) {
    subscribe(storage, 1).await;
    task(storage, "first", "2026-11-10", Some("09:00")).await;
    let handle = task(storage, "second", "2026-11-10", Some("09:05")).await;
    (epoch("2026-11-10 09:30+00"), handle)
}

/// Asserts that the pass told only of "first" and skipped the second task.
fn assert_second_skipped(report: RunReport, fake: &PausingPush) {
    assert_eq!(
        (report.notified, report.skipped, report.delivered),
        (1, 1, 1),
        "{report:?}"
    );
    assert_eq!(fake.sent(), [push(1, "first")]);
}

/// The task whose push is waiting is marked already, and editing and checking it
/// don't wait for the push service.
#[tokio::test]
async fn a_task_can_be_edited_and_checked_while_its_push_is_sent() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    let handle = task(&storage, "slow", "2026-11-10", Some("09:00")).await;
    let now = epoch("2026-11-10 09:10+00");
    let fake = PausingPush::default();
    let edits = async {
        assert_eq!(
            reminded_for(&storage, &handle).await.as_deref(),
            Some("2026-11-10")
        );
        update_title(&storage, &handle, "renamed").await;
        let none = RecurFields::default();
        update_dates(&storage, &handle, "2026-11-10", "", &none, "09:05").await;
        set_completed(&storage, &handle, true, "2026-11-10", now).await;
    };
    let report = run_during_first_push(&storage, &fake, now, async {
        timeout(RIGHT_AWAY, edits)
            .await
            .expect("an edit waits for the push service");
    })
    .await;
    assert_eq!((report.notified, report.delivered), (1, 1));
    assert_eq!(fake.sent(), [push(1, "slow")]);
    let stored = data::task(&storage, &handle).await;
    assert_eq!(stored.title, "renamed");
    assert!(stored.completed_at.is_some());
}

/// A task completed before its turn is not sent.
#[tokio::test]
async fn a_task_completed_before_its_turn_is_not_sent() {
    let storage = Storage::in_memory();
    let (now, handle) = two_due(&storage).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&storage, &fake, now, async {
        set_completed(&storage, &handle, true, "2026-11-10", now).await;
    })
    .await;
    assert_second_skipped(report, &fake);
}

/// A task deleted before its turn is not sent.
#[tokio::test]
async fn a_task_deleted_before_its_turn_is_not_sent() {
    let storage = Storage::in_memory();
    let (now, handle) = two_due(&storage).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&storage, &fake, now, async {
        delete_task(&storage, &handle).await;
    })
    .await;
    assert_second_skipped(report, &fake);
}

/// A task given another due date or reminder time before its turn is not sent in
/// this pass, and is sent once when the new time has come. That also holds when the
/// time is changed and set back.
#[tokio::test]
async fn a_task_moved_before_its_turn_is_sent_at_its_new_time() {
    let storage = Storage::in_memory();
    let none = RecurFields::default();
    // The values saved during the first push, and when the reminder is due then.
    let cases: [(&[(&str, &str)], &str); 3] = [
        (&[("2026-11-12", "09:05")], "2026-11-12 09:05+00"),
        (&[("2026-11-10", "10:00")], "2026-11-10 10:00+00"),
        (
            &[("2026-11-10", "10:00"), ("2026-11-10", "09:05")],
            "2026-11-10 09:30+00",
        ),
    ];
    for (saves, due_at) in cases {
        remove_tasks(&storage).await;
        let (now, handle) = two_due(&storage).await;
        let fake = PausingPush::default();
        let report = run_during_first_push(&storage, &fake, now, async {
            for (due, time) in saves {
                update_dates(&storage, &handle, due, "", &none, time).await;
            }
        })
        .await;
        assert_second_skipped(report, &fake);
        let due_at = epoch(due_at);
        if due_at > now {
            let early = run_once(&storage, &fake, due_at - 1).await.unwrap();
            assert_eq!(early, RunReport::default(), "{saves:?}");
        }
        let report = run_once(&storage, &fake, due_at).await.unwrap();
        assert_eq!((report.notified, report.skipped), (1, 0), "{saves:?}");
        assert_eq!(fake.sent(), [push(1, "first"), push(1, "second")]);
        let again = run_once(&storage, &fake, due_at).await.unwrap();
        assert_eq!(again, RunReport::default(), "{saves:?}");
    }
}

/// A recurring task checked before its turn is not sent for the old date, but for
/// the next one.
#[tokio::test]
async fn a_recurring_task_checked_before_its_turn_is_sent_for_the_next_date() {
    let storage = Storage::in_memory();
    subscribe(&storage, 1).await;
    task(&storage, "first", "2026-11-10", Some("09:00")).await;
    let now = epoch("2026-11-10 09:30+00");
    let new = NewTask {
        title: "second",
        due: "2026-11-10",
        remind: "09:05",
        recur: RecurFields {
            recur: "interval",
            n: "7",
            unit: "day",
            ..Default::default()
        },
        ..Default::default()
    };
    let handle = data::create(&storage, &new, now).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&storage, &fake, now, async {
        set_completed(&storage, &handle, true, "2026-11-10", now).await;
    })
    .await;
    assert_second_skipped(report, &fake);
    let next = epoch("2026-11-17 09:05+00");
    let report = run_once(&storage, &fake, next).await.unwrap();
    assert_eq!(report.notified, 1);
    assert_eq!(fake.sent(), [push(1, "first"), push(1, "second")]);
}

/// A title changed before its turn is sent as it is now.
#[tokio::test]
async fn a_title_changed_before_its_turn_is_sent_as_the_new_one() {
    let storage = Storage::in_memory();
    let (now, handle) = two_due(&storage).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&storage, &fake, now, async {
        update_title(&storage, &handle, "renamed").await;
    })
    .await;
    assert_eq!((report.notified, report.skipped), (2, 0));
    assert_eq!(fake.sent(), [push(1, "first"), push(1, "renamed")]);
}

/// A2: devices logged out from another device or by a password change during the
/// first push are not told of the second task; a device that stays is.
#[tokio::test]
async fn a_device_logged_out_during_a_pass_gets_no_further_task() {
    let storage = Storage::in_memory();
    let state = state_of(&storage);
    let ip = "203.0.113.5";
    let token = service::setup(&state, PASSWORD, PASSWORD, ip, None)
        .await
        .unwrap()
        .token;
    for change_password in [false, true] {
        remove_tasks(&storage).await;
        let (now, ..) = two_due(&storage).await;
        subscribe(&storage, 2).await;
        let fake = PausingPush::default();
        let report = run_during_first_push(&storage, &fake, now, async {
            if change_password {
                let new = "another staple horse 42";
                service::change_password(&state, Some(&token), PASSWORD, new, new, ip)
                    .await
                    .unwrap();
            } else {
                service::logout_others(&state, Some(&token), &endpoint(1), ip)
                    .await
                    .unwrap();
            }
        })
        .await;
        assert_eq!(report.notified, 2);
        let second: Vec<_> = fake
            .sent()
            .into_iter()
            .filter(|(_, title)| title == "Due: second")
            .collect();
        let expected = if change_password {
            vec![]
        } else {
            vec![push(1, "second")]
        };
        assert_eq!(second, expected, "password change: {change_password}");
        // The late answer to the first push didn't bring a removed one back.
        let left = if change_password {
            vec![]
        } else {
            vec![endpoint(1)]
        };
        assert_eq!(endpoints(&storage).await, left);
    }
}

/// A pass cut off during a push (the server stops) is not repeated; the popup still
/// shows its reminders.
#[tokio::test]
async fn a_pass_that_is_cut_off_is_not_repeated_and_the_popup_shows_it() {
    let storage = Storage::in_memory();
    let (now, ..) = two_due(&storage).await;
    let fake = PausingPush::default();
    let cut_off = async {
        tokio::select! {
            _ = run_once(&storage, &fake, now) => panic!("the pass did not wait"),
            () = fake.waiting.notified() => {}
        }
    };
    timeout(PASS_LIMIT, cut_off).await.expect("nothing sent");
    let report = run_once(&storage, &fake, now + 30).await.unwrap();
    assert_eq!(report, RunReport::default());
    assert_eq!(fake.sent(), [push(1, "first")]);
    let popup = popup(&storage, now + 30).await;
    let titles: Vec<&str> = popup.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["first", "second"]);
}

/// Passes at the same time send each reminder once, whether they start together or
/// one starts while the other is sending.
#[tokio::test]
async fn passes_at_the_same_time_send_each_reminder_once() {
    let storage = Storage::in_memory();
    let (now, ..) = two_due(&storage).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&storage, &fake, now, async {
        let other = timeout(RIGHT_AWAY, run_once(&storage, &fake, now))
            .await
            .expect("the second pass waits for the first");
        assert_eq!(other.unwrap(), RunReport::default());
    })
    .await;
    assert_eq!(report.notified, 2);
    assert_eq!(fake.sent(), [push(1, "first"), push(1, "second")]);

    let mut expected = Vec::new();
    for n in 10..30 {
        let title = format!("task {n}");
        task(&storage, &title, "2026-11-10", Some("09:10")).await;
        expected.push(push(1, &title));
    }
    let fake = RecordingPush::new();
    let (a, b) = tokio::join!(
        run_once(&storage, &fake, now),
        run_once(&storage, &fake, now)
    );
    // One pass has them all; none is sent twice.
    let c = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!(a.unwrap().notified + b.unwrap().notified + c.notified, 20);
    let mut all = sent(&fake);
    all.sort();
    assert_eq!(all, expected);
}

/// A2: a device whose push service answers 410 is dropped at once: the other device
/// gets both tasks, the dropped one is not asked again for the second.
#[tokio::test]
async fn a_gone_device_is_not_asked_again_for_the_next_task() {
    let storage = Storage::in_memory();
    let (now, ..) = two_due(&storage).await;
    subscribe(&storage, 2).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    let report = run_once(&storage, &fake, now).await.unwrap();
    assert_eq!(
        (report.notified, report.removed, report.delivered),
        (2, 1, 2)
    );
    assert_eq!(
        sent(&fake),
        [push(1, "first"), push(2, "first"), push(2, "second")]
    );
}
