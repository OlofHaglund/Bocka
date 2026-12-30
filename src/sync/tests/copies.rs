//! What a device gets: everything or what changed since, records that were removed, and what
//! happens when the server has another data file, an older one, or a restored backup.

use super::*;
use crate::{
    auth::tests::data::DataFile,
    backup::{self, check, format},
    clock::{self, DAY},
};

/// The first answer has everything, the next ones only what changed, removed records too.
#[tokio::test]
async fn only_the_first_answer_has_everything() {
    let (server, mut one, mut two) = two_devices(&[create("Milk #shop"), create("Bread")]).await;
    let (milk, bread) = (task_id(&one.book(), "Milk"), task_id(&one.book(), "Bread"));
    one.done(retitle(&milk, "Oat milk"), at(1));
    one.done(json!({"DeleteTask": {"task": bread}}), at(2));
    one.sync(&server, at(3)).await;
    let request = two.ask(at(4));
    let answer = server.answer(&request, at(4)).await;
    assert!(!answer.full);
    let mut keys: Vec<(&str, bool)> = answer
        .records
        .iter()
        .filter(|record| record.table == "tasks")
        .map(|record| (record.key.as_str(), record.text.is_some()))
        .collect();
    keys.sort_by_key(|(_, exists)| !exists);
    assert_eq!(keys, [(milk.as_str(), true), (bread.as_str(), false)]);
    assert!(answer.records.iter().all(|record| record.table != "tags"));
    two.take(&request, answer, at(4));
    assert_equal(&two.texts(), &server.texts().await, "after both");

    let request = Device::new().ask(at(5));
    let answer = server.answer(&request, at(5)).await;
    assert!(answer.full);
    assert_eq!(answer.records.len(), server.texts().await.len());
}

/// Notifications that wait, sessions, the password and the rest that is only for the server
/// are never sent, whatever the device asks.
#[tokio::test]
async fn only_synced_records_are_sent() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(
        json!({"SaveTaskActions": {"task": milk, "trigger": "completed",
            "actions": "notify\t\t"}}),
        at(1),
    );
    one.done(check(&milk, "", true), at(2));
    one.sync(&server, at(3)).await;
    assert_eq!(server.table("notifications").await.len(), 1);
    // The device doesn't send any either.
    assert_eq!(one.memory().all_texts("notifications").unwrap(), []);
    let put = |tx: &mut _| {
        for table in ["sessions", "owner", "push_subscriptions", "push_keys"] {
            WriteText::put_text(tx, table, "key", "\"secret\"")?;
        }
        Ok::<_, TaskError>(())
    };
    server.storage.write(put).await.unwrap();
    let mut request = Device::new().ask(at(4));
    for cursor in [None, one.ask(at(4)).cursor] {
        request.cursor = cursor;
        let answer = server.answer(&request, at(4)).await;
        assert!(answer.records.iter().all(|r| SYNCED.contains(&&*r.table)));
        let text = serde_json::to_string(&answer).unwrap();
        assert!(!text.contains("secret"));
    }
}

/// After a restart the numbers of the changes start a new run: a device gets everything, and
/// loses what the server doesn't have (the file may be an older copy).
#[tokio::test]
async fn a_restarted_server_sends_everything() {
    let (file, storage) = DataFile::open();
    let (path, server) = (file.path(), Server { storage });
    let (mut one, mut two) = (Device::new(), Device::new());
    one.sync(&server, at(0)).await;
    one.done(create("Milk"), at(1));
    one.sync(&server, at(2)).await;
    two.sync(&server, at(2)).await;
    drop(server);
    let older_copy = std::fs::read(&path).unwrap();

    let server = Server {
        storage: Storage::open(&path).unwrap(),
    };
    let request = one.ask(at(3));
    let answer = server.answer(&request, at(3)).await;
    assert!(answer.full, "another run");
    assert_eq!(one.take(&request, answer, at(3)), Taken::Copied(false));
    assert!(!server.answer(&one.ask(at(4)), at(4)).await.full);
    one.done(create("Bread"), at(5));
    one.done(
        json!({"DeleteTask": {"task": task_id(&one.book(), "Milk")}}),
        at(5),
    );
    one.sync(&server, at(6)).await;
    drop(server);

    // The owner puts an older copy of the file back: it counts, on every device. What is
    // changed from then on is sent as usual, although the server has a lower number.
    std::fs::write(&path, older_copy).unwrap();
    let server = Server {
        storage: Storage::open(&path).unwrap(),
    };
    one.done(create("Eggs"), at(7));
    let book = settle(&server, &mut one, &mut two, at(8)).await;
    assert_eq!(titles(&book), ["Eggs", "Milk"]);
}

/// After a long time removed records are forgotten; a device that was away since before then
/// gets everything, and what is gone disappears from it.
#[tokio::test]
async fn a_device_that_was_away_for_long_gets_everything() {
    let (server, mut one, mut two) = two_devices(&[create("Milk"), create("Bread")]).await;
    let milk = task_id(&one.book(), "Milk");
    one.done(json!({"DeleteTask": {"task": milk}}), at(1));
    one.sync(&server, at(2)).await;
    // When something was removed is noted by the real clock.
    let after = |days: i64| {
        move |tx: &mut _| {
            let now = clock::now() + days * DAY;
            Ok::<_, TaskError>(server::cleanup(tx, now)?)
        }
    };
    server.storage.write(after(89)).await.unwrap();
    assert!(!server.answer(&two.ask(at(3)), at(3)).await.full);
    server.storage.write(after(91)).await.unwrap();
    two.done(create("Eggs"), at(4));
    let request = two.ask(at(5));
    let answer = server.answer(&request, at(5)).await;
    assert!(answer.full);
    two.take(&request, answer, at(5));
    assert_eq!(titles(&two.book()), ["Bread", "Eggs"]);
    settle(&server, &mut one, &mut two, at(6)).await;
    assert!(!server.answer(&two.ask(at(7)), at(7)).await.full);
}

/// A cursor that the server never gave gets everything rather than nothing.
#[tokio::test]
async fn an_impossible_cursor_gets_everything() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    let mut request = one.ask(at(1));
    request.cursor.as_mut().unwrap().number = u64::MAX;
    assert!(server.answer(&request, at(1)).await.full);
}

/// The server has another data file than the one of the copy: nothing is sent, made or
/// replaced on either side, however often it is tried.
#[tokio::test]
async fn another_data_file_changes_nothing() {
    let (_, mut one, _) = two_devices(&[create("Milk")]).await;
    let (other, _, _) = two_devices(&[create("Bread")]).await;
    one.done(create("Eggs"), at(1));
    let (before, on_server) = (one.saved.clone(), other.texts().await);
    let devices = other.table("devices").await;
    for _ in 0..3 {
        let request = one.ask(at(2));
        let answer = other.answer(&request, at(2)).await;
        assert!(answer.records.is_empty() && answer.cursor.is_none());
        assert_eq!(one.take(&request, answer, at(2)), Taken::OtherData);
    }
    assert_equal(&one.saved, &before, "the device");
    assert_equal(&other.texts().await, &on_server, "the server");
    assert_eq!(other.table("devices").await, devices);
    assert_eq!(one.waiting().len(), 1);
}

/// A device that has tasks from a time without a server: they are neither sent nor replaced,
/// and it still has something to show. Without tasks, the server's come at once.
#[tokio::test]
async fn tasks_from_before_the_server_are_kept() {
    let (server, _, _) = two_devices(&[create("Milk")]).await;
    let on_server = server.texts().await;
    let mut device = Device::new();
    assert!(!device.status().has_copy);
    // Written without a server, so nothing of the sync is there.
    device.done(create("Mine"), at(1));
    device
        .saved
        .retain(|(table, _), _| !copy::DEVICE_TABLES.contains(table));
    assert!(device.status().has_copy);
    let before = device.texts();
    let request = device.ask(at(2));
    assert!(request.file.is_none() && request.ops.is_empty());
    let answer = server.answer(&request, at(2)).await;
    assert_eq!(device.take(&request, answer, at(2)), Taken::OtherData);
    // What is changed meanwhile isn't sent either.
    device.done(create("Mine too"), at(3));
    let request = device.ask(at(4));
    assert_eq!(request.ops, []);
    let answer = server.answer(&request, at(4)).await;
    assert_eq!(device.take(&request, answer, at(4)), Taken::OtherData);
    assert_eq!(titles(&device.book()), ["Mine", "Mine too"]);
    assert!(before.iter().all(|(p, t)| device.texts().get(p) == Some(t)));
    assert_equal(&server.texts().await, &on_server, "the server");
}

/// The settings alone are no data that a device would lose.
#[tokio::test]
async fn settings_alone_don_t_stop_the_first_sync() {
    let (server, _, _) = two_devices(&[create("Milk")]).await;
    let mut device = Device::new();
    device.done(json!({"SetKeepCompleted": {"keep": "never"}}), at(1));
    device
        .saved
        .retain(|(table, _), _| !copy::DEVICE_TABLES.contains(table));
    device.sync(&server, at(2)).await;
    assert_equal(&device.texts(), &server.texts().await, "the copy");
}

/// The backup file of a book.
fn backup_of(book: &Book, now: i64) -> Vec<u8> {
    let zone = Zone::named("UTC").unwrap();
    let now = Moment {
        at: now,
        calendar: &zone,
    };
    backup::book::export(book, now).unwrap().json
}

/// Restores a backup file on the server at `now`, as the route does.
async fn restore(server: &Server, file: Vec<u8>, now: i64) {
    let work = move |tx: &mut _| {
        let zone = Zone::named("UTC").unwrap();
        let moment = Moment {
            at: now,
            calendar: &zone,
        };
        let backup = format::parse(&file).expect("a readable backup");
        let checked = check::check(&backup, now / SECOND).expect("a valid backup");
        backup::book::restore(tx, &checked, moment).unwrap();
        Ok::<_, TaskError>(server::note_restore(tx, now)?)
    };
    server.storage.write(work).await.unwrap();
}

/// A restored backup replaces everything on every device. What was changed before it and
/// arrives later is refused, and the owner is told; what is changed after it counts.
#[tokio::test]
async fn changes_from_before_a_restore_are_refused() {
    let (server, mut one, mut two) = two_devices(&[create("Milk"), create("Bread")]).await;
    let milk = task_id(&one.book(), "Milk");
    let file = backup_of(&server.book().await, at(0));
    one.done(retitle(&milk, "changed after the backup"), at(1));
    one.sync(&server, at(2)).await;
    two.done(create("Eggs"), at(5));
    two.done(retitle(&milk, "never sent"), at(10));
    assert!(!server.table("field_times").await.is_empty());
    restore(&server, file, at(10)).await;
    // The times of the fields from before the restore don't count any more.
    assert!(server.table("field_times").await.is_empty());
    two.done(create("Tea"), at(11));
    let book = settle(&server, &mut one, &mut two, at(20)).await;
    assert_eq!(titles(&book), ["Bread", "Milk", "Tea"]);
    assert_eq!(two.status().refused, ["sync_restored"; 2]);
    assert_eq!(one.status().refused, [""; 0]);
    one.done(retitle(&task_id(&book, "Milk"), "Oat milk"), at(21));
    let book = settle(&server, &mut one, &mut two, at(22)).await;
    assert_eq!(titles(&book), ["Bread", "Oat milk", "Tea"]);
}

/// Taking the server's data when asked: the device is emptied first, and becomes a new one.
#[tokio::test]
async fn an_emptied_device_starts_anew() {
    let (server, mut one, _) = two_devices(&[create("Milk")]).await;
    one.done(create("lost"), at(1));
    let old = one.status().device;
    one.saved.clear();
    one.sync(&server, at(2)).await;
    assert_equal(&one.texts(), &server.texts().await, "the copy");
    assert_ne!(one.status().device, old);
}

/// A data file of version 0.5 has none of the tables of the sync. It opens, a device gets
/// everything, and from then on the changes.
#[tokio::test]
async fn a_file_from_before_the_sync_works() {
    const NEW: [&str; 7] = [
        "file",
        "versions",
        "changes",
        "field_times",
        "devices",
        "restored",
        "ended_sessions",
    ];
    let (file, storage) = DataFile::open();
    let (path, server) = (file.path(), Server { storage });
    let mut device = Device::new();
    device.sync(&server, at(0)).await;
    for op in [create("Milk #shop"), create("Bread")] {
        device.done(op, at(1));
    }
    device.sync(&server, at(2)).await;
    let expected = server.texts().await;
    drop(server);
    {
        let database = redb::Database::open(&path).unwrap();
        let tx = database.begin_write().unwrap();
        for table in NEW {
            let table = redb::TableDefinition::<&str, &str>::new(table);
            tx.delete_table(table).unwrap();
        }
        let left: Vec<String> = tx
            .list_tables()
            .unwrap()
            .map(|table| redb::TableHandle::name(&table).to_owned())
            .collect();
        assert!(NEW.iter().all(|table| !left.contains(&table.to_string())));
        assert!(left.contains(&"tasks".to_owned()));
        tx.commit().unwrap();
    }

    let server = Server {
        storage: Storage::open(&path).unwrap(),
    };
    assert_equal(&server.texts().await, &expected, "the data");
    let (mut one, mut two) = (Device::new(), Device::new());
    one.sync(&server, at(3)).await;
    assert_equal(&one.texts(), &expected, "everything");
    two.sync(&server, at(3)).await;
    one.done(retitle(&task_id(&one.book(), "Milk"), "Oat milk"), at(4));
    let book = settle(&server, &mut one, &mut two, at(5)).await;
    assert_eq!(titles(&book), ["Bread", "Oat milk"]);
}

/// Devices that were away for two years are forgotten, and at most 100 are kept: the one that
/// was away longest makes room, never the one that asks.
#[tokio::test]
async fn devices_are_forgotten() {
    let server = Server::new();
    let mut first = Device::new();
    first.sync(&server, at(0)).await;
    for i in 1..=105 {
        Device::new().sync(&server, at(i)).await;
    }
    let devices = server.table("devices").await;
    assert_eq!(devices.len(), 100);
    assert!(!devices.contains_key(&first.status().device.unwrap()));
    // It is only a new device then.
    first.done(create("Milk"), at(200));
    first.sync(&server, at(201)).await;
    let id = first.status().device.unwrap();
    assert!(server.table("devices").await.contains_key(&id));
    assert_eq!(titles(&server.book().await), ["Milk"]);
    let cleanup = |now: i64| move |tx: &mut _| Ok::<_, TaskError>(server::cleanup(tx, now)?);
    let years = at(201) + 2 * 365 * DAY;
    server.storage.write(cleanup(years - DAY)).await.unwrap();
    assert!(server.table("devices").await.contains_key(&id));
    server.storage.write(cleanup(years + DAY)).await.unwrap();
    assert!(server.table("devices").await.is_empty());
}
