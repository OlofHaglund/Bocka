//! The order of the tasks in backups (TK017, `design/backup-format.md` `position`): a round
//! trip keeps it, a file without the field has the order of creation, and an impossible place
//! is refused and changes nothing (TK017-A1).

use super::*;
use crate::clock::{DAY, MINUTE};
use crate::tasks::{
    book::{Moment, zone::Zone},
    views::View,
};

/// The handle of a task of [`task`].
fn handle(n: u32) -> String {
    id(100 + n)
}

/// Four tasks made an hour apart, of which `positions` has the places.
fn file_with(positions: [Value; 4]) -> Value {
    let mut file = small();
    let tasks = (1..).zip(positions).map(|(n, position)| {
        let mut task = task(n, &format!("task {n}"));
        set(
            &mut task,
            "created_at",
            json!(format!("2026-03-01T1{n}:00:00Z")),
        );
        if position != json!("none") {
            set(&mut task, "position", position);
        }
        task
    });
    let tasks = tasks.collect();
    set(&mut file, "tasks", tasks);
    file
}

/// The numbers of the tasks in All, from the top.
async fn shown(storage: &Storage) -> String {
    data::look(storage, |book| {
        let zone = Zone::or_utc(None);
        let now = Moment {
            at: clock::now(),
            calendar: &zone,
        };
        let rows = book.list(&View::All, now).active.into_iter();
        rows.map(|row| row.title.replace("task ", "")).collect()
    })
    .await
}

/// Restores `file`; returns the error code, or `None` when it was restored.
async fn try_restore(router: &Router, token: &str, file: &Value) -> Option<String> {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    let is_done = reply.location().starts_with("/settings?notice=restored");
    (!is_done).then(|| error_code(&reply))
}

/// TK017: restoring and exporting keep the order to the microsecond, also after moves in the
/// app; only moved tasks have the field.
#[tokio::test]
async fn the_order_survives_a_round_trip() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let file = file_with([
        json!("2026-03-01T13:00:00.000002Z"),
        json!("none"),
        json!("none"),
        json!("2026-03-01T13:00:00.000001Z"),
    ]);
    assert_eq!(try_restore(&router, &token, &file).await, None);
    assert_eq!(shown(&storage).await, "1432");
    data::change(&storage, |book| {
        book.move_task(&handle(2), &handle(4), true, clock::now())
            .unwrap();
    })
    .await;
    assert_eq!(shown(&storage).await, "1243");
    let export = exported(&router, &token).await;
    let tasks = export["tasks"].as_array().unwrap();
    let moved = tasks.iter().filter(|task| task.get("position").is_some());
    assert!(moved.count() >= 3 && tasks.iter().any(|task| task.get("position").is_none()));
    assert_eq!(try_restore(&router, &token, &export).await, None);
    assert_eq!(shown(&storage).await, "1243");
    assert_eq!(exported(&router, &token).await["tasks"], export["tasks"]);
}

/// TK017: a file without places (an older one), or with `null`, has the order of creation,
/// also when it replaces tasks that had places.
#[tokio::test]
async fn a_file_without_places_has_the_order_of_creation() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let moved = file_with([1, 2, 3, 4].map(|n| json!(format!("2026-03-02T1{}:00:00Z", 5 - n))));
    for value in [json!("none"), Value::Null] {
        assert_eq!(try_restore(&router, &token, &moved).await, None);
        assert_eq!(shown(&storage).await, "1234");
        let file = file_with([1, 2, 3, 4].map(|_| value.clone()));
        assert_eq!(try_restore(&router, &token, &file).await, None);
        assert_eq!(shown(&storage).await, "4321");
    }
}

/// TK017-A1: a place that is no instant, before 1970 or more than a day ahead is
/// `backup_values`, and the stored data stays as it was. The first and last ones that are
/// accepted can be exported and restored again, also after moves next to them.
#[tokio::test]
async fn an_impossible_place_is_refused_and_changes_nothing() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let ahead = |by: i64| json!(crate::backup::instant::text(clock::now() + by));
    let none = || json!("none");
    let ends = file_with([
        json!("1970-01-01T00:00:01Z"),
        none(),
        none(),
        ahead(DAY - 60 * MINUTE),
    ]);
    assert_eq!(try_restore(&router, &token, &ends).await, None);
    assert_eq!(shown(&storage).await, "4321");
    data::change(&storage, |book| {
        book.move_task(&handle(3), &handle(4), true, clock::now())
            .unwrap();
        book.move_task(&handle(2), &handle(1), false, clock::now())
            .unwrap();
    })
    .await;
    assert_eq!(shown(&storage).await, "3412");
    let export = exported(&router, &token).await;
    assert_eq!(try_restore(&router, &token, &export).await, None);
    assert_eq!(shown(&storage).await, "3412");

    let before = (exported(&router, &token).await, kept(&storage).await);
    for bad in [
        ahead(DAY + 60 * MINUTE),
        json!("9999-12-31T23:59:59Z"),
        json!("1969-12-31T23:59:59Z"),
        json!("-0001-01-01T00:00:00Z"),
        json!(""),
        json!("top"),
        json!("infinity"),
        json!("2026-03-01"),
        json!("2026-02-30T10:00:00Z"),
        json!("2026-03-01T10:00:00Z\0"),
        json!(5),
        json!(["2026-03-01T10:00:00Z"]),
    ] {
        let file = file_with([none(), none(), bad.clone(), none()]);
        let code = try_restore(&router, &token, &file).await;
        let code = code.unwrap_or_else(|| panic!("{bad} was restored"));
        assert!(code.starts_with("backup_values"), "{bad}: {code}");
    }
    let after = (exported(&router, &token).await, kept(&storage).await);
    assert_eq!(after, before);
}
