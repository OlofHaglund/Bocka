//! Tests for what happens while a pass is sending (TK006-A4): the due tasks
//! are marked first, then sent without a lock, and every task and the subscriptions
//! are read again right before their turn.

use std::{
    future::Future,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

use sqlx::PgPool;
use tokio::{sync::Notify, time::timeout};

use super::{
    NewTask, PASSWORD, RecordingPush, RecurFields, create, endpoint, endpoints, epoch,
    reminded_for, run_once, service, set_completed, state_of, storage_of, store, subscribe, task,
    update_dates,
};
use crate::{
    reminders::{
        scheduler::RunReport,
        sender::{PushSender, SendError},
        store::Subscription,
    },
    tasks::{delete::delete_task, edit::update_title},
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
    pool: &PgPool,
    fake: &PausingPush,
    now: i64,
    action: impl Future<Output = ()>,
) -> RunReport {
    let meanwhile = async {
        fake.waiting.notified().await;
        action.await;
        fake.release.notify_one();
    };
    let storage = storage_of(pool);
    let both = async { tokio::join!(run_once(pool, &storage, fake, Some(now)), meanwhile) };
    timeout(PASS_LIMIT, both)
        .await
        .expect("pass hangs")
        .0
        .unwrap()
}

/// One subscription and two reminders that are due at the returned time, "first" and
/// "second"; also the id and handle of the second.
async fn two_due(pool: &PgPool) -> (i64, i64, String) {
    subscribe(pool, 1).await;
    task(pool, "first", "2026-11-10", Some("09:00")).await;
    let (id, handle) = task(pool, "second", "2026-11-10", Some("09:05")).await;
    (epoch(pool, "2026-11-10 09:30+00").await, id, handle)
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
#[sqlx::test]
async fn a_task_can_be_edited_and_checked_while_its_push_is_sent(pool: PgPool) {
    subscribe(&pool, 1).await;
    let (id, handle) = task(&pool, "slow", "2026-11-10", Some("09:00")).await;
    let now = epoch(&pool, "2026-11-10 09:10+00").await;
    let fake = PausingPush::default();
    let edits = async {
        assert_eq!(reminded_for(&pool, id).await.as_deref(), Some("2026-11-10"));
        update_title(&pool, &handle, "renamed", Some(now))
            .await
            .unwrap();
        let none = RecurFields::default();
        update_dates(&pool, &handle, "2026-11-10", "", &none, "09:05")
            .await
            .unwrap();
        set_completed(&pool, &handle, true, "2026-11-10", "UTC", Some(now))
            .await
            .unwrap();
    };
    let report = run_during_first_push(&pool, &fake, now, async {
        timeout(RIGHT_AWAY, edits)
            .await
            .expect("an edit waits for the push service");
    })
    .await;
    assert_eq!((report.notified, report.delivered), (1, 1));
    assert_eq!(fake.sent(), [push(1, "slow")]);
    let (title, done): (String, bool) =
        sqlx::query_as("SELECT title, completed_at IS NOT NULL FROM tasks WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((title.as_str(), done), ("renamed", true));
}

/// A task completed before its turn is not sent.
#[sqlx::test]
async fn a_task_completed_before_its_turn_is_not_sent(pool: PgPool) {
    let (now, _, handle) = two_due(&pool).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&pool, &fake, now, async {
        set_completed(&pool, &handle, true, "2026-11-10", "UTC", Some(now))
            .await
            .unwrap();
    })
    .await;
    assert_second_skipped(report, &fake);
}

/// A task deleted before its turn is not sent.
#[sqlx::test]
async fn a_task_deleted_before_its_turn_is_not_sent(pool: PgPool) {
    let (now, _, handle) = two_due(&pool).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&pool, &fake, now, async {
        delete_task(&pool, &handle).await.unwrap();
    })
    .await;
    assert_second_skipped(report, &fake);
}

/// A task given another due date or reminder time before its turn is not sent in
/// this pass, and is sent once when the new time has come. That also holds when the
/// time is changed and set back.
#[sqlx::test]
async fn a_task_moved_before_its_turn_is_sent_at_its_new_time(pool: PgPool) {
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
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
        let (now, _, handle) = two_due(&pool).await;
        let fake = PausingPush::default();
        let report = run_during_first_push(&pool, &fake, now, async {
            for (due, time) in saves {
                update_dates(&pool, &handle, due, "", &none, time)
                    .await
                    .unwrap();
            }
        })
        .await;
        assert_second_skipped(report, &fake);
        let due_at = epoch(&pool, due_at).await;
        if due_at > now {
            let early = run_once(&pool, &storage_of(&pool), &fake, Some(due_at - 1))
                .await
                .unwrap();
            assert_eq!(early, RunReport::default(), "{saves:?}");
        }
        let report = run_once(&pool, &storage_of(&pool), &fake, Some(due_at))
            .await
            .unwrap();
        assert_eq!((report.notified, report.skipped), (1, 0), "{saves:?}");
        assert_eq!(fake.sent(), [push(1, "first"), push(1, "second")]);
        let again = run_once(&pool, &storage_of(&pool), &fake, Some(due_at))
            .await
            .unwrap();
        assert_eq!(again, RunReport::default(), "{saves:?}");
    }
}

/// A recurring task checked before its turn is not sent for the old date, but for
/// the next one.
#[sqlx::test]
async fn a_recurring_task_checked_before_its_turn_is_sent_for_the_next_date(pool: PgPool) {
    subscribe(&pool, 1).await;
    task(&pool, "first", "2026-11-10", Some("09:00")).await;
    let now = epoch(&pool, "2026-11-10 09:30+00").await;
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
    let id = create(&pool, &new, Some(now)).await.unwrap();
    let handle: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    let fake = PausingPush::default();
    let report = run_during_first_push(&pool, &fake, now, async {
        set_completed(&pool, &handle, true, "2026-11-10", "UTC", Some(now))
            .await
            .unwrap();
    })
    .await;
    assert_second_skipped(report, &fake);
    let next = epoch(&pool, "2026-11-17 09:05+00").await;
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(next))
        .await
        .unwrap();
    assert_eq!(report.notified, 1);
    assert_eq!(fake.sent(), [push(1, "first"), push(1, "second")]);
}

/// A title changed before its turn is sent as it is now.
#[sqlx::test]
async fn a_title_changed_before_its_turn_is_sent_as_the_new_one(pool: PgPool) {
    let (now, _, handle) = two_due(&pool).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&pool, &fake, now, async {
        update_title(&pool, &handle, "renamed", Some(now))
            .await
            .unwrap();
    })
    .await;
    assert_eq!((report.notified, report.skipped), (2, 0));
    assert_eq!(fake.sent(), [push(1, "first"), push(1, "renamed")]);
}

/// A2: devices logged out from another device or by a password change during the
/// first push are not told of the second task; a device that stays is.
#[sqlx::test]
async fn a_device_logged_out_during_a_pass_gets_no_further_task(pool: PgPool) {
    let state = state_of(&pool);
    let ip = "203.0.113.5";
    let token = service::setup(&state, PASSWORD, PASSWORD, ip, None)
        .await
        .unwrap()
        .token;
    for change_password in [false, true] {
        sqlx::query("DELETE FROM tasks")
            .execute(&pool)
            .await
            .unwrap();
        let (now, ..) = two_due(&pool).await;
        subscribe(&pool, 2).await;
        let fake = PausingPush::default();
        let report = run_during_first_push(&pool, &fake, now, async {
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
        assert_eq!(endpoints(&pool).await, left);
    }
}

/// A pass cut off during a push (the server stops) is not repeated; the popup still
/// shows its reminders.
#[sqlx::test]
async fn a_pass_that_is_cut_off_is_not_repeated_and_the_popup_shows_it(pool: PgPool) {
    let (now, ..) = two_due(&pool).await;
    let fake = PausingPush::default();
    let storage = storage_of(&pool);
    let cut_off = async {
        tokio::select! {
            _ = run_once(&pool, &storage, &fake, Some(now)) => panic!("the pass did not wait"),
            () = fake.waiting.notified() => {}
        }
    };
    timeout(PASS_LIMIT, cut_off).await.expect("nothing sent");
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now + 30))
        .await
        .unwrap();
    assert_eq!(report, RunReport::default());
    assert_eq!(fake.sent(), [push(1, "first")]);
    let popup = store::due_reminders(&pool, Some(now + 30)).await.unwrap();
    let titles: Vec<&str> = popup.iter().map(|d| d.title.as_str()).collect();
    assert_eq!(titles, ["first", "second"]);
}

/// Passes at the same time send each reminder once, whether they start together or
/// one starts while the other is sending.
#[sqlx::test]
async fn passes_at_the_same_time_send_each_reminder_once(pool: PgPool) {
    let (now, ..) = two_due(&pool).await;
    let fake = PausingPush::default();
    let report = run_during_first_push(&pool, &fake, now, async {
        let other = timeout(
            RIGHT_AWAY,
            run_once(&pool, &storage_of(&pool), &fake, Some(now)),
        )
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
        task(&pool, &title, "2026-11-10", Some("09:10")).await;
        expected.push(push(1, &title));
    }
    let fake = RecordingPush::new();
    let storage = storage_of(&pool);
    let (a, b) = tokio::join!(
        run_once(&pool, &storage, &fake, Some(now)),
        run_once(&pool, &storage, &fake, Some(now))
    );
    // `SKIP LOCKED` may leave tasks for the next pass, never send them twice.
    let c = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!(a.unwrap().notified + b.unwrap().notified + c.notified, 20);
    let mut all = sent(&fake);
    all.sort();
    assert_eq!(all, expected);
}

/// A2: a device whose push service answers 410 is dropped at once: the other device
/// gets both tasks, the dropped one is not asked again for the second.
#[sqlx::test]
async fn a_gone_device_is_not_asked_again_for_the_next_task(pool: PgPool) {
    let (now, ..) = two_due(&pool).await;
    subscribe(&pool, 2).await;
    let fake = RecordingPush::new();
    fake.set_status(&endpoint(1), 410);
    let report = run_once(&pool, &storage_of(&pool), &fake, Some(now))
        .await
        .unwrap();
    assert_eq!(
        (report.notified, report.removed, report.delivered),
        (2, 1, 2)
    );
    assert_eq!(
        sent(&fake),
        [push(1, "first"), push(2, "first"), push(2, "second")]
    );
}
