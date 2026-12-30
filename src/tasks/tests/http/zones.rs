//! The time zone of a request and what it saves (APP010, `design/storage.md`,
//! `design/reminders.md`): the `tz` cookie if it names a known zone, otherwise the zone stored
//! last, otherwise UTC. Only `list_tasks`, which every page calls, stores it, and only when it
//! differs. Also: a change that fails saves nothing.

use axum::http::StatusCode;
use leptos::server_fn::ServerFn;

use super::{Call, api, enc, login, send};
use crate::{
    auth::tests::data::{
        DataFile, add, change, count, date_in, due_of, edit_task, look, seed, world,
    },
    storage::file::Storage,
    tasks::{
        actions::{Action, ActionKind},
        api::{ListTasks, SetTaskCompleted},
        book,
        completed_api::{CompletedList, ListCompleted},
        delay_api::DelayTask,
        error::TaskError,
    },
};

/// Two zones that never have the same date, and neither has always that of UTC.
const EAST: &str = "Pacific/Kiritimati";
/// See [`EAST`].
const WEST: &str = "Pacific/Pago_Pago";

/// `call` with the `tz` cookie, if there is one.
fn with_zone<'a>(call: Call<'a>, zone: Option<&str>) -> Call<'a> {
    match zone {
        Some(zone) => call.tz(zone),
        None => call,
    }
}

/// The stored zone.
async fn stored(storage: &Storage) -> Option<String> {
    look(storage, |book| book.settings().time_zone).await
}

/// Every pair of cookie and stored zone, for a read (`list_completed` says what day it is) and
/// for a change (`delay_task` to tomorrow answers with the date).
#[tokio::test]
async fn the_cookie_comes_before_the_stored_zone_and_utc_is_last() {
    for (cookie, last, want) in [
        (None, None, "UTC"),
        (Some("Nowhere/Land"), None, "UTC"),
        (Some(""), None, "UTC"),
        (Some(EAST), None, EAST),
        (None, Some(EAST), EAST),
        (None, Some(WEST), WEST),
        (Some("Nowhere/Land"), Some(EAST), EAST),
        (Some("%27%3BDROP"), Some(WEST), WEST),
        (Some(WEST), Some(EAST), WEST),
        (Some(EAST), Some(WEST), EAST),
        (Some("UTC"), Some(EAST), "UTC"),
        // A stored name that is no longer known.
        (None, Some("Nowhere/Land"), "UTC"),
        (Some(EAST), Some("Nowhere/Land"), EAST),
    ] {
        let storage = Storage::in_memory();
        let token = login(&storage).await;
        if let Some(zone) = last {
            change(&storage, move |book| book.remember_zone(zone)).await;
        }
        let task = add(&storage, "t", None, None).await;
        let router = super::app(&storage);
        let what = format!("{cookie:?} {last:?}");

        // Midnight may pass during a call, so the day before and after it are both right.
        let before = date_in(want, 0);
        let call = with_zone(api(ListCompleted::PATH, "", &token), cookie);
        let reply = send(&router, call).await;
        let days = [before, date_in(want, 0)];
        let list: CompletedList = serde_json::from_str(&reply.body).unwrap();
        assert!(days.contains(&list.today), "{what}: {}", list.today);

        let before = date_in(want, 1);
        let body = format!("task={}&to=tomorrow", enc(&task));
        let call = with_zone(api(DelayTask::PATH, body, &token), cookie);
        let reply = send(&router, call).await;
        assert_eq!(reply.status, StatusCode::OK, "{what}: {}", reply.body);
        let due = due_of(&storage, &task).await.unwrap();
        assert!([before, date_in(want, 1)].contains(&due), "{what}: {due}");

        assert_eq!(stored(&storage).await.as_deref(), last, "{what}: stored");
    }
}

/// A page stores the zone of its cookie, and later requests without one follow it; the data
/// file is written once, not for every page with the same zone, none or an unknown one.
#[tokio::test]
async fn the_zone_is_stored_only_when_it_differs() {
    let (file, storage) = DataFile::open();
    let token = login(&storage).await;
    let router = super::app(&storage);
    let open = async |path: &str, zone: Option<&str>| {
        let reply = send(&router, with_zone(Call::get(path).session(&token), zone)).await;
        assert_eq!(reply.status, StatusCode::OK, "{path} {zone:?}");
        let call = with_zone(api(ListTasks::PATH, "view=all", &token), zone);
        let reply = send(&router, call).await;
        assert_eq!(reply.status, StatusCode::OK, "{zone:?}: {}", reply.body);
    };
    let mut before = file.bytes();
    for (zone, want) in [(EAST, EAST), (WEST, WEST), ("UTC", "UTC")] {
        open("/", Some(zone)).await;
        assert_eq!(stored(&storage).await.as_deref(), Some(want));
        let after = file.bytes();
        assert!(after != before, "{zone} is written");
        before = after;
        for same in [Some(zone), None, Some("Nowhere/Land"), Some("")] {
            for path in ["/", "/?view=today", "/settings", "/templates"] {
                open(path, same).await;
            }
            assert_eq!(stored(&storage).await.as_deref(), Some(want), "{same:?}");
            assert!(file.bytes() == before, "written for {same:?}");
        }
    }
}

/// A change that fails saves nothing of what it had done until then.
#[tokio::test]
async fn a_change_that_fails_halfway_saves_nothing() {
    let (file, storage) = DataFile::open();
    let handle = add(&storage, "kept", None, None).await;
    let before = (world(&storage).await, file.bytes());
    let failed = book::change(&storage, move |book| {
        book.tasks.get_mut(&handle).unwrap().title = "changed".into();
        book.remember_zone(EAST);
        book.tasks.remove(&handle);
        Err::<(), _>(TaskError::Gone)
    });
    assert!(matches!(failed.await, Err(TaskError::Gone)));
    assert_eq!(world(&storage).await, before.0);
    assert_eq!(stored(&storage).await, None);
    assert!(file.bytes() == before.1);
}

/// The same through the app: a check whose second action meets the limit of 500 tasks is
/// refused, and neither the check nor the first action is saved.
#[tokio::test]
async fn a_check_refused_by_its_actions_saves_nothing() {
    let (file, storage) = DataFile::open();
    let token = login(&storage).await;
    let wash = add(&storage, "Wash", None, None).await;
    edit_task(&storage, &wash, |task| {
        let create = Action {
            kind: ActionKind::CreateTask,
            text: "Dry #new".into(),
            days: None,
        };
        task.actions = vec![create; 3];
    })
    .await;
    // The check makes room for one, so the third action is one too many.
    seed(&storage, 498, "t").await;
    let before = (world(&storage).await, file.bytes());
    let body = format!("task={wash}&completed=true&view=all&due_date=");
    let call = api(SetTaskCompleted::PATH, body, &token);
    let reply = send(&super::app(&storage), call).await;
    assert_eq!(reply.location(), "/?view=all&error=task_limit");
    assert_eq!(count(&storage).await, 499);
    assert_eq!(world(&storage).await, before.0);
    assert!(file.bytes() == before.1, "written although refused");
}
