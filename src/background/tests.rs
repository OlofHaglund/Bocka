//! Tests of the work the server does while no page is open (`design/reminders.md`,
//! `design/timer.md`, `design/task-model.md`): each pass at its exact limits, in the stored
//! time zone, twice at once, with nothing to do and with data that can't be read. What a
//! device gets is tested in `reminders/tests`.

use std::{sync::Arc, time::Duration};

use super::*;
use crate::{
    auth::tests::{
        data::{
            DataFile, NOW, add, add_task, change, change_at as change_in_utc, count, day, look,
            task, task_called, tasks, time, world,
        },
        harness::change_stored,
    },
    clock::{DAY, MINUTE, SECOND},
    reminders::{keys, sender::RecordingPush},
    storage::WriteText as _,
    tasks::{
        actions::{Action, ActionKind},
        book::records::{Notification, TASKS, Task},
        validation::parse_remind_at,
    },
};

/// The moment of the tests, in microseconds.
const AT: i64 = NOW * SECOND;

/// Stores one device that gets notifications.
async fn subscribe(storage: &Storage) {
    let key = keys::load_or_create_stored(storage).await.unwrap().public;
    let endpoint = "https://fcm.googleapis.com/fcm/send/sub1";
    store::save(storage, endpoint, &key, "AAAAAAAAAAAAAAAAAAAAAA")
        .await
        .unwrap();
}

/// Stores the owner's zone.
async fn set_zone(storage: &Storage, zone: &'static str) {
    change(storage, move |book| book.remember_zone(zone)).await;
}

/// A task whose timer of one minute was started at [`AT`] and creates "Dry", due the same day.
async fn with_timer(storage: &Storage, title: &str) -> String {
    let dry = Action {
        kind: ActionKind::CreateTask,
        text: "Dry".into(),
        days: Some(0),
    };
    let record = Task {
        title: title.into(),
        timer_actions: vec![dry],
        ..Task::default()
    };
    let handle = add_task(storage, record).await;
    change_in_utc(storage, NOW, |book, now| {
        book.start_timer(&handle, "1", now.at).unwrap();
    })
    .await;
    handle
}

/// A task that reminds at 12:00 on 2026-11-08, which is [`AT`] in UTC.
fn reminding(title: &str) -> Task {
    Task {
        title: title.into(),
        due: Some(day("2026-11-08")),
        remind_at: parse_remind_at("12:00").unwrap(),
        ..Task::default()
    }
}

/// A waiting notification made at `created_at`.
async fn notify(storage: &Storage, task: &str, created_at: i64) {
    let task = task.to_owned();
    let waiting = Notification {
        title: "Wash".into(),
        body: "Checked".into(),
        created_at,
    };
    change(storage, move |book| {
        book.notifications.insert(&task, waiting)
    })
    .await;
}

/// TK013: a timer ends when its time is up, not a moment earlier, and only once.
#[tokio::test]
async fn a_timer_ends_at_its_time_and_once() {
    let storage = Storage::in_memory();
    let wash = with_timer(&storage, "Wash").await;
    let end = AT + MINUTE;
    assert_eq!(end_timers(&storage, end - 1).await.unwrap(), 0);
    assert_eq!(count(&storage).await, 1);
    assert_eq!(end_timers(&storage, end).await.unwrap(), 1);
    let timer = task(&storage, &wash).await.timer.unwrap();
    assert_eq!((timer.ends_at, timer.ended_at), (None, Some(end)));
    assert_eq!(count(&storage).await, 2, "its action ran");
    assert_eq!(end_timers(&storage, end + DAY).await.unwrap(), 0);
    assert_eq!(count(&storage).await, 2);
}

/// TK013: "today" of an action that a timer runs is the day where the owner is: at noon in
/// UTC it is already tomorrow in Kiritimati. Without a stored zone it is the day in UTC.
#[tokio::test]
async fn timer_actions_use_the_stored_zone() {
    for (zone, want) in [
        (None, "2026-11-08"),
        (Some("Pacific/Kiritimati"), "2026-11-09"),
        (Some("Pacific/Pago_Pago"), "2026-11-08"),
    ] {
        let storage = Storage::in_memory();
        if let Some(zone) = zone {
            set_zone(&storage, zone).await;
        }
        with_timer(&storage, "Wash").await;
        end_timers(&storage, AT + MINUTE).await.unwrap();
        let (_, dry) = task_called(&storage, "Dry").await;
        assert_eq!(dry.due, Some(day(want)), "{zone:?}");
    }
}

/// TK006: a reminder is sent from its time on, and up to exactly a day later; a moment later
/// it is only marked. The time is that of the stored zone, also when the zone is changed
/// before the reminder was sent.
#[tokio::test]
async fn a_reminder_has_exact_limits_in_the_stored_zone() {
    // Noon on 2026-11-08 in each zone.
    for (zone, noon) in [
        ("UTC", "2026-11-08 12:00Z"),
        ("Europe/Stockholm", "2026-11-08 11:00Z"),
        ("Pacific/Kiritimati", "2026-11-07 22:00Z"),
    ] {
        let noon = time(noon);
        for (at, notified, stale) in [
            (noon - 1, 0, 0),
            (noon, 1, 0),
            (noon + DAY, 1, 0),
            (noon + DAY + 1, 0, 1),
        ] {
            let storage = Storage::in_memory();
            subscribe(&storage).await;
            add_task(&storage, reminding("Call")).await;
            set_zone(&storage, "America/New_York").await;
            set_zone(&storage, zone).await;
            let fake = RecordingPush::new();
            let report = send_reminders(&storage, &fake, at).await.unwrap();
            assert_eq!(
                (report.notified, report.stale),
                (notified, stale),
                "{zone} {at}"
            );
            assert_eq!(fake.sent().len(), notified as usize, "{zone} {at}");
            let again = send_reminders(&storage, &fake, at).await.unwrap();
            assert_eq!(again, RunReport::default(), "{zone} {at}");
        }
    }
}

/// TK014-A4: a notification that waited exactly a day is sent, one that waited longer isn't.
#[tokio::test]
async fn a_notification_is_sent_for_a_day() {
    for (age, notified, stale) in [(0, 1, 0), (DAY, 1, 0), (DAY + 1, 0, 1)] {
        let storage = Storage::in_memory();
        subscribe(&storage).await;
        let wash = add(&storage, "Wash", None, None).await;
        notify(&storage, &wash, AT - age).await;
        let fake = RecordingPush::new();
        let report = send_notifications(&storage, &fake, AT).await.unwrap();
        assert_eq!((report.notified, report.stale), (notified, stale), "{age}");
        assert_eq!(fake.sent().len(), notified as usize, "{age}");
        let again = send_notifications(&storage, &fake, AT).await.unwrap();
        assert_eq!(again, RunReport::default(), "{age}");
    }
}

/// TK007: a deleted task is forgotten a minute after it was deleted, when Undo stops working.
#[tokio::test]
async fn a_deleted_task_is_forgotten_after_a_minute() {
    let storage = Storage::in_memory();
    let handle = add(&storage, "gone", None, None).await;
    let token = change(&storage, move |book| book.delete_task(&handle, AT).unwrap()).await;
    let left = async || look(&storage, |book| book.deleted_tasks.len()).await;
    assert_eq!(purge_deleted(&storage, AT + MINUTE - 1).await.unwrap(), 0);
    assert_eq!(left().await, 1);
    assert_eq!(purge_deleted(&storage, AT + MINUTE).await.unwrap(), 1);
    assert_eq!(left().await, 0);
    change_in_utc(&storage, NOW, |book, now| {
        assert!(book.undo_delete_task(&token, now).is_err());
    })
    .await;
}

/// TK016: a task checked a calendar month ago is removed, one checked a moment later is not,
/// and "Never" keeps both.
#[tokio::test]
async fn completed_tasks_are_removed_after_a_month() {
    let storage = Storage::in_memory();
    let month_ago = time("2026-10-08 12:00Z");
    for (title, at) in [("old", month_ago), ("recent", month_ago + 1)] {
        let done = Task {
            title: title.into(),
            completed_at: Some(at),
            ..Task::default()
        };
        add_task(&storage, done).await;
    }
    add(&storage, "open", None, None).await;
    let keep = |keep| move |book: &mut Book| book.set_keep_completed(keep, AT - 2 * DAY).unwrap();
    change(&storage, keep("never")).await;
    assert_eq!(remove_old_completed(&storage, AT).await.unwrap(), 0);
    change(&storage, keep("month")).await;
    assert_eq!(remove_old_completed(&storage, AT).await.unwrap(), 1);
    let left = tasks(&storage).await.into_iter();
    let left: Vec<String> = left.map(|(_, task)| task.title).collect();
    assert_eq!(left, ["recent", "open"]);
}

/// Every pass once at [`AT`]; how much each did.
async fn all_passes(storage: &Storage) -> Result<[usize; 5], TaskError> {
    let fake = RecordingPush::new();
    let reminders = send_reminders(storage, &fake, AT).await?;
    let notifications = send_notifications(storage, &fake, AT).await?;
    Ok([
        end_timers(storage, AT).await?,
        (reminders.notified + reminders.stale) as usize,
        (notifications.notified + notifications.stale) as usize,
        purge_deleted(storage, AT).await?,
        remove_old_completed(storage, AT).await?,
    ])
}

/// The passes run every few seconds for the life of the server: with nothing to do they don't
/// write to the data file. The data is one of each kind, just not due yet.
#[tokio::test]
async fn passes_with_nothing_to_do_write_nothing() {
    let (file, storage) = DataFile::open();
    let empty = file.bytes();
    assert_eq!(all_passes(&storage).await.unwrap(), [0; 5]);
    assert!(file.bytes() == empty, "written with no data");

    subscribe(&storage).await;
    with_timer(&storage, "Wash").await;
    let mut later = reminding("Call");
    later.due = Some(day("2026-11-09"));
    add_task(&storage, later).await;
    let done = Task {
        title: "Done".into(),
        completed_at: Some(AT - DAY),
        ..Task::default()
    };
    add_task(&storage, done).await;
    let gone = add(&storage, "Gone", None, None).await;
    change(&storage, move |book| book.delete_task(&gone, AT).unwrap()).await;
    let before = file.bytes();
    assert!(before != empty, "a change is seen in the file");
    assert_eq!(all_passes(&storage).await.unwrap(), [0; 5]);
    assert!(file.bytes() == before, "written with nothing due");
}

/// Two passes at the same moment, as when two servers share the file, do the work once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_passes_at_once_do_the_work_once() {
    for _ in 0..20 {
        let storage = Storage::in_memory();
        subscribe(&storage).await;
        with_timer(&storage, "Wash").await;
        for title in ["one", "two", "three"] {
            let handle = add_task(&storage, reminding(title)).await;
            notify(&storage, &handle, AT).await;
        }
        let at = AT + MINUTE;
        let fake = Arc::new(RecordingPush::new());
        let pass = || {
            let (storage, fake) = (storage.clone(), fake.clone());
            tokio::spawn(async move {
                let ended = end_timers(&storage, at).await.unwrap();
                let reminders = send_reminders(&storage, fake.as_ref(), at).await.unwrap();
                let others = send_notifications(&storage, fake.as_ref(), at).await;
                (ended, reminders.notified, others.unwrap().notified)
            })
        };
        let (a, b) = (pass(), pass());
        let (a, b) = (a.await.unwrap(), b.await.unwrap());
        assert_eq!((a.0 + b.0, a.1 + b.1, a.2 + b.2), (1, 3, 3));
        assert_eq!(fake.sent().len(), 6);
        assert_eq!(count(&storage).await, 5, "the timer's action ran once");
    }
}

/// A task that can't be read stops every pass that needs the tasks with an error. Nothing is
/// changed, so nothing is lost when the data is repaired, and the error doesn't quote it.
#[tokio::test]
async fn a_damaged_task_stops_the_passes_and_changes_nothing() {
    let storage = Storage::in_memory();
    subscribe(&storage).await;
    with_timer(&storage, "Wash").await;
    let handle = add_task(&storage, reminding("Call")).await;
    notify(&storage, &handle, AT).await;
    change_stored(&storage, |tx| tx.put_text(TASKS.name(), "x", "TOPSECRET")).await;
    let before = world(&storage).await;
    let (fake, at) = (RecordingPush::new(), AT + DAY);
    for error in [
        end_timers(&storage, at).await.unwrap_err(),
        send_reminders(&storage, &fake, at).await.unwrap_err(),
        send_notifications(&storage, &fake, at).await.unwrap_err(),
        purge_deleted(&storage, at).await.unwrap_err(),
        remove_old_completed(&storage, at).await.unwrap_err(),
    ] {
        let text = format!("{error} {error:?}");
        assert!(
            text.contains("tasks") && !text.contains("TOPSECRET"),
            "{text}"
        );
    }
    assert!(fake.sent().is_empty());
    assert_eq!(world(&storage).await, before);
}

/// The server starts every kind of work right away. (That it is repeated is not tested: it
/// would take the length of the intervals. The cleanup of sessions is in `auth/tests`.)
#[tokio::test]
async fn everything_starts_with_the_server() {
    let storage = Storage::in_memory();
    subscribe(&storage).await;
    // Everything here was due at `AT` or in the past, and now is later.
    let now = clock::now();
    with_timer(&storage, "Wash").await;
    let call = add(&storage, "Call", None, None).await;
    let at = jiff::Timestamp::from_microsecond(now - 60 * MINUTE).unwrap();
    let hour = at.strftime("%H:00").to_string();
    let due = at.strftime("%Y-%m-%d").to_string();
    change_in_utc(&storage, NOW, |book, _| {
        let none = Default::default();
        book.update_dates(&call, &due, "", &none, &hour).unwrap();
    })
    .await;
    notify(&storage, &call, now).await;
    let gone = add(&storage, "Gone", None, None).await;
    change(&storage, move |book| {
        book.delete_task(&gone, now - DAY).unwrap();
    })
    .await;
    let done = Task {
        title: "Done".into(),
        completed_at: Some(now - 40 * DAY),
        ..Task::default()
    };
    add_task(&storage, done).await;

    let fake = Arc::new(RecordingPush::new());
    spawn(storage.clone(), fake.clone());
    let is_done = async || {
        let left = look(&storage, |book| {
            let titles = book.tasks.iter().map(|(_, task)| task.title.clone());
            let mut titles: Vec<String> = titles.collect();
            titles.sort();
            (titles, book.deleted_tasks.len(), book.notifications.len())
        });
        let titles = ["Call", "Dry", "Wash"].map(String::from).to_vec();
        left.await == (titles, 0, 0) && fake.sent().len() == 2
    };
    let all = async {
        while !is_done().await {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    let finished = tokio::time::timeout(Duration::from_secs(10), all).await;
    assert!(finished.is_ok(), "not everything ran in 10 seconds");
}
