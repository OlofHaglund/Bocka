//! What the app's logic may expect of any storage: each check runs on a [`Memory`] (a
//! device) and in a write transaction of a [`Storage`] (the server).

use super::*;

/// Runs `check` on both kinds of storage, each empty at first.
async fn on_both(check: fn(&mut dyn WriteText)) {
    check(&mut Memory::default());
    Storage::in_memory()
        .write(move |tx| {
            check(tx);
            Ok::<_, StorageError>(())
        })
        .await
        .expect("the check should pass in a write transaction (its panic is in the output)");
}

/// The keys of a table, in the order `all` gives them.
fn keys(store: &dyn WriteText, table: &Table<u32>) -> Vec<String> {
    let rows = store.all(table).unwrap();
    rows.into_iter().map(|(key, _)| key).collect()
}

#[tokio::test]
async fn a_saved_record_is_read_back_equal() {
    on_both(|store| {
        store.put(&NOTES, "a", &note("Milk")).unwrap();
        assert_eq!(store.get(&NOTES, "a").unwrap(), Some(note("Milk")));
        assert_eq!(store.all(&NOTES).unwrap(), [("a".to_owned(), note("Milk"))]);
    })
    .await;
}

#[tokio::test]
async fn saving_again_replaces_only_that_record() {
    on_both(|store| {
        store.put(&NOTES, "a", &note("Milk")).unwrap();
        store.put(&NOTES, "b", &note("Bread")).unwrap();
        store.put(&NOTES, "a", &note("Oat milk")).unwrap();
        assert_eq!(
            store.all(&NOTES).unwrap(),
            [
                ("a".to_owned(), note("Oat milk")),
                ("b".to_owned(), note("Bread")),
            ]
        );
    })
    .await;
}

#[tokio::test]
async fn remove_tells_whether_the_record_existed() {
    on_both(|store| {
        assert!(!store.remove(&NOTES, "a").unwrap(), "empty table");
        store.put(&NOTES, "a", &note("Milk")).unwrap();
        store.put(&NOTES, "b", &note("Bread")).unwrap();
        assert!(!store.remove(&NOTES, "c").unwrap(), "unknown key");
        assert!(store.remove(&NOTES, "a").unwrap(), "existing key");
        assert!(!store.remove(&NOTES, "a").unwrap(), "removed before");
        assert_eq!(store.get(&NOTES, "a").unwrap(), None);
        assert_eq!(
            store.all(&NOTES).unwrap(),
            [("b".to_owned(), note("Bread"))]
        );
    })
    .await;
}

/// Clearing needs no readable records, so a reset always works.
#[tokio::test]
async fn clear_removes_and_counts_every_record_of_one_table() {
    on_both(|store| {
        assert_eq!(store.clear(&NOTES).unwrap(), 0, "empty table");
        store.put(&NOTES, "", &note("Milk")).unwrap();
        store.put(&NOTES, "b", &note("Bread")).unwrap();
        store.put_text(NOTES.name(), "c", "not a note").unwrap();
        store.put(&COUNTERS, "b", &7).unwrap();
        assert!(store.all(&NOTES).is_err(), "one can't be read");
        assert_eq!(store.clear(&NOTES).unwrap(), 3);
        assert_eq!(store.all(&NOTES).unwrap(), []);
        assert_eq!(store.get(&COUNTERS, "b").unwrap(), Some(7), "other table");
        assert_eq!(store.clear(&NOTES).unwrap(), 0, "cleared before");
        store.put(&NOTES, "b", &note("Eggs")).unwrap();
        assert_eq!(store.get(&NOTES, "b").unwrap(), Some(note("Eggs")));
    })
    .await;
}

#[tokio::test]
async fn a_removed_record_can_be_saved_again() {
    on_both(|store| {
        store.put(&NOTES, "a", &note("Milk")).unwrap();
        store.remove(&NOTES, "a").unwrap();
        store.put(&NOTES, "a", &note("Bread")).unwrap();
        assert_eq!(store.get(&NOTES, "a").unwrap(), Some(note("Bread")));
    })
    .await;
}

#[tokio::test]
async fn an_unknown_key_and_an_unused_table_are_empty_not_errors() {
    on_both(|store| {
        assert_eq!(store.get(&NOTES, "a").unwrap(), None);
        assert_eq!(store.all(&NOTES).unwrap(), []);
        store.put(&NOTES, "a", &note("Milk")).unwrap();
        assert_eq!(store.get(&NOTES, "b").unwrap(), None);
        assert_eq!(store.get(&COUNTERS, "a").unwrap(), None);
        assert_eq!(store.all(&COUNTERS).unwrap(), []);
    })
    .await;
}

/// The order is that of the UTF-8 bytes, the same on the server and the devices. (Compared
/// as UTF-16, as JavaScript does, the last two would change places.)
#[tokio::test]
async fn all_gives_the_records_in_the_order_of_the_keys() {
    on_both(|store| {
        let sorted = [
            "", "10", "9", "B", "a", "a\0", "aa", "b", "å", "\u{ffff}", "🦀",
        ];
        for key in [
            "b", "🦀", "9", "å", "a", "\u{ffff}", "", "aa", "B", "a\0", "10",
        ] {
            store.put(&COUNTERS, key, &1).unwrap();
        }
        assert_eq!(keys(store, &COUNTERS), sorted);
    })
    .await;
}

/// One table's name is the start of another's, and the keys include the empty one, so a
/// storage that joins table and key into one text would mix them.
#[tokio::test]
async fn tables_do_not_mix() {
    const TASK: Table<u32> = Table::new("task");
    const TASK_TAGS: Table<u32> = Table::new("task_tags");
    const TASKS: Table<u32> = Table::new("tasks");
    on_both(|store| {
        store.put(&TASK, "", &1).unwrap();
        store.put(&TASK, "s", &2).unwrap();
        store.put(&TASK, "_tags", &3).unwrap();
        store.put(&TASK_TAGS, "", &4).unwrap();
        store.put(&TASKS, "", &5).unwrap();
        store.put(&TASKS, "s", &6).unwrap();

        assert_eq!(keys(store, &TASK), ["", "_tags", "s"]);
        assert_eq!(keys(store, &TASK_TAGS), [""]);
        assert_eq!(keys(store, &TASKS), ["", "s"]);
        assert_eq!(store.get(&TASK, "s").unwrap(), Some(2));
        assert_eq!(store.get(&TASKS, "").unwrap(), Some(5));

        assert!(store.remove(&TASK, "s").unwrap());
        assert_eq!(store.get(&TASKS, "s").unwrap(), Some(6));
        assert!(!store.remove(&TASK_TAGS, "s").unwrap());
    })
    .await;
}

#[tokio::test]
async fn odd_keys_and_values_are_kept_exactly() {
    on_both(|store| {
        let long = "lång ".repeat(100_000);
        let texts = [
            "",
            " ",
            "a\0b",
            "line\r\nline",
            "\"quoted\" \\ {}",
            "Köp mjölk 🥛",
            "e\u{301}",
            "é",
            "\u{202e}right to left",
            &long,
        ];
        for text in texts {
            store.put(&NOTES, text, &note(text)).unwrap();
        }
        assert_eq!(store.all(&NOTES).unwrap().len(), texts.len());
        for text in texts {
            assert_eq!(store.get(&NOTES, text).unwrap(), Some(note(text)));
        }
        for text in texts {
            assert!(store.remove(&NOTES, text).unwrap());
        }
        assert_eq!(store.all(&NOTES).unwrap(), []);
    })
    .await;
}

/// The same for a transaction that only reads, which can't be part of the checks above.
#[tokio::test]
async fn a_read_transaction_gives_the_same_as_the_writer_saw() {
    let storage = Storage::in_memory();
    let seen = storage
        .write(|tx| {
            for key in ["b", "", "å", "a"] {
                tx.put(&NOTES, key, &note(key))?;
            }
            tx.remove(&NOTES, "a")?;
            tx.all(&NOTES)
        })
        .await
        .unwrap();
    storage
        .read(move |tx| {
            assert_eq!(tx.all(&NOTES)?, seen);
            assert_eq!(tx.get(&NOTES, "å")?, Some(note("å")));
            assert_eq!(tx.get(&NOTES, "a")?, None);
            assert_eq!(tx.get(&COUNTERS, "a")?, None, "never written table");
            assert_eq!(tx.all(&COUNTERS)?, [], "never written table");
            Ok::<_, StorageError>(())
        })
        .await
        .unwrap();
}
