//! The backup file and its restore: a restored file gives the same data. The random changes of [`super::operations`] end with both too; here are the
//! cases they don't have, and what the book alone must keep to.

use serde_json::{Value, json};

use super::{
    super::{
        Book,
        records::{DELETED_TASKS, NOTIFICATIONS, SETTINGS, TASKS, VIEWS},
        zone::Zone,
    },
    NOW, moment,
    pair::{Change, New, Steps},
};
use crate::{
    backup::{
        book::{export, restore},
        check::{Checked, check},
        format::parse,
        instant::parse_exact,
    },
    clock::{DAY, SECOND},
    storage::{
        Read, ReadText, StorageError, Write, WriteText,
        file::{Reading, Storage, Writing},
        memory::Memory,
    },
    tasks::error::TaskError,
};

/// The handle number `n`.
fn id(n: u32) -> String {
    format!("00000000-0000-4000-8000-{n:012}")
}

/// Reads and checks a file, as before every restore.
fn checked(file: &Value) -> Checked {
    let backup = parse(file.to_string().as_bytes()).unwrap();
    check(&backup, NOW).unwrap_or_else(|e| panic!("{e:?}"))
}

/// A file with `fields`, and nothing that a file can do without.
fn file(fields: Value) -> Value {
    let mut file = json!({"format": "bocka-backup", "version": 1});
    let all = file.as_object_mut().unwrap();
    all.extend(fields.as_object().unwrap().clone());
    file
}

/// The file of `book` for an owner in `zone`.
fn exported(book: &Book, zone: &str) -> Value {
    let zone = Zone::named(zone).unwrap();
    let file = export(book, moment(NOW, &zone)).unwrap();
    serde_json::from_slice(&file.json).unwrap()
}

/// `book` after restoring `file` in an empty storage.
fn restored(file: &Value) -> Book {
    let mut memory = Memory::default();
    let utc = Zone::or_utc(None);
    restore(&mut memory, &checked(file), moment(NOW, &utc)).unwrap();
    Book::load(&memory).unwrap()
}

/// A file with every kind of record and every field, the lists in the order of an export.
fn full() -> Value {
    let rule = json!({"kind": "weekly", "n": null, "unit": null, "weekday": 1,
        "weekdays": [1, 3, 5], "month": null, "day": null, "anchor": "2026-11-09",
        "active": true, "prev_due_date": "2026-11-06", "prev_start_date": "2026-11-05",
        "unpaused_due_date": "2026-11-09", "moved_due_date": "2026-11-20",
        "until": "2027-03-01"});
    let late = json!({"kind": "after_done", "n": 3, "unit": "day", "weekday": null,
        "month": null, "day": null, "anchor": "2026-11-07", "active": false,
        "prev_due_date": null, "prev_start_date": null, "until": "2026-11-08"});
    let task = |n: u32, title: &str| {
        json!({"id": id(n), "title": title, "description": null, "due_date": null,
            "start_date": null, "remind_at": null,
            "created_at": format!("2026-02-{:02}T10:00:00Z", n % 100),
            "completed_at": null, "last_completed_at": null, "tags": [], "recurrence": null})
    };
    let with = |mut record: Value, fields: Value| {
        let all = record.as_object_mut().unwrap();
        all.extend(fields.as_object().unwrap().clone());
        record
    };
    file(json!({
        "tags": [
            {"id": id(1), "name": "Work", "created_at": "2026-01-01T08:00:00.123456Z",
             "pinned_at": "2026-02-01T08:00:00.5Z"},
            {"id": id(2), "name": "Work/Reports", "created_at": "2026-01-02T08:00:00Z"},
            {"id": id(3), "name": "Trip", "created_at": "2026-01-03T08:00:00Z"},
        ],
        "tasks": [
            // Older than its parent.
            with(task(101, "a part"), json!({"parent": id(103)})),
            with(task(102, "repeats"), json!({"description": "Some *text*",
                "due_date": "2026-11-20", "start_date": "2026-11-19", "remind_at": "07:05",
                "last_completed_at": "2026-11-06T12:00:00.000001Z",
                "tags": [id(2), id(3)], "recurrence": rule,
                "actions": [
                    {"trigger": "completed", "type": "create_task", "text": "next #Trip", "days": 3},
                    {"trigger": "completed", "type": "notify"},
                    {"trigger": "timer_ended", "type": "notify"}],
                "timer_minutes": 25})),
            with(task(103, "changed"), json!({"title_before": "first",
                "due_date": "2026-12-22"})),
            with(task(104, "over"), json!({"due_date": "2026-11-07",
                "completed_at": "2026-11-07T12:00:00Z",
                "last_completed_at": "2026-11-07T12:00:00Z", "recurrence": late})),
        ],
        "views": [
            {"id": id(301), "name": "Ranges", "match_mode": "any", "start_from": "2026-11-01",
             "start_to": "2026-11-30", "due_from": "2026-12-01", "due_to": "2026-12-31",
             "window_basis": null, "window_days": null, "tags": [id(1), id(3)],
             "created_at": "2026-03-01T09:00:00Z", "pinned_at": "2026-03-02T09:00:00Z"},
            {"id": id(302), "name": "Soon", "match_mode": "all", "start_from": null,
             "start_to": null, "due_from": null, "due_to": null, "window_basis": "start",
             "window_days": 7, "tags": [], "created_at": "2026-03-02T09:00:00Z"},
        ],
        "events": [
            {"id": id(401), "name": "Away", "start_date": "2026-12-20", "end_date": "2026-12-24",
             "tags": [id(3)], "pauses": [id(102)], "phases": [{"task": id(103), "phase": "during"}],
             "created_at": "2026-04-01T09:00:00Z", "pinned_at": "2026-04-02T09:00:00Z"},
        ],
        "task_templates": [
            {"id": id(501), "text": "clean #Work", "description": "How", "due_offset": 2,
             "start_offset": 1, "remind_at": "18:30",
             "recurrence": {"kind": "weekly", "n": null, "unit": null, "weekdays": [2, 4],
                            "month": null, "day": null},
             "subtasks": ["second", "first"], "created_at": "2026-05-01T09:00:00Z"},
        ],
        "event_templates": [
            {"id": id(601), "name": "A plan", "length_days": 5, "tags": [id(1)],
             "pauses": [id(102)],
             "tasks": [{"text": "pack", "days_before": 2},
                       {"text": "socks", "days_before": null, "subtask": true},
                       {"text": "swim", "days_before": 1, "phase": "during"}],
             "created_at": "2026-06-01T09:00:00Z"},
        ],
    }))
}

/// Every field gets in the data and in the file again, and the counts are those
/// of the file. The second restore finds what the first put there.
#[test]
fn a_file_with_everything_comes_back() {
    let mut owner = Steps::in_zone("Europe/Stockholm");
    let new = New {
        title: "old #gone".into(),
        ..New::default()
    };
    owner.done(Change::Create(Box::new(new)), NOW);
    let checked = checked(&full());
    let counts = owner.restore(&checked, NOW);
    assert_eq!(counts, ([1, 1, 0, 0], [4, 3, 2, 1]));
    owner.check_restore(NOW);
    let mut again: Value = serde_json::from_slice(&owner.export(NOW)).unwrap();
    assert_eq!(again["exported_at"], "2026-11-08T12:00:00Z");
    assert_eq!(again["time_zone"], "Europe/Stockholm");
    let fields = again.as_object_mut().unwrap();
    for field in ["exported_at", "time_zone", "app_version"] {
        fields.remove(field).unwrap();
    }
    let without_empty =
        |file: &Value| serde_json::to_value(parse(file.to_string().as_bytes()).unwrap());
    assert_eq!(
        without_empty(&again).unwrap(),
        without_empty(&full()).unwrap()
    );
}

/// Files without the fields that later versions added: 0.2.0 had no templates, phases, pins,
/// parents, actions or timers, and wrote pauses of tasks that no longer repeat.
#[test]
fn files_of_older_versions_are_restored() {
    let mut owner = Steps::new();
    let mut old = full();
    let all = old.as_object_mut().unwrap();
    all.remove("task_templates");
    all.remove("event_templates");
    let added = [
        "pinned_at",
        "phases",
        "parent",
        "actions",
        "timer_minutes",
        "title_before",
        "weekdays",
        "unpaused_due_date",
        "moved_due_date",
        "until",
    ];
    for list in ["tags", "tasks", "views", "events"] {
        for record in all[list].as_array_mut().unwrap() {
            for field in added {
                record.as_object_mut().unwrap().remove(field);
                if let Some(rule) = record["recurrence"].as_object_mut() {
                    rule.remove(field);
                }
            }
        }
    }
    all["events"][0]["pauses"] = json!([id(102), id(103), id(104)]);
    owner.restore(&checked(&old), NOW);
    owner.check_restore(NOW);
    let file = exported(&owner.book(), "UTC");
    assert_eq!(file["events"][0]["pauses"], json!([id(102)]));

    // The least a file can have: no lists, or records with the required fields only.
    owner.restore(&checked(&file_of_least()), NOW);
    assert_eq!(owner.task("only").title, "only");
    owner.restore(&checked(&self::file(json!({}))), NOW);
    assert!(owner.book().tasks.is_empty());
}

/// A file with one task that has a title and a handle.
fn file_of_least() -> Value {
    file(json!({"tasks": [{"id": id(1), "title": "only"}]}))
}

/// The day in the name of the file is that of the owner.
#[test]
fn the_file_has_the_date_of_the_owner() {
    for (zone, day) in [
        ("UTC", "2026-11-08"),
        ("Pacific/Kiritimati", "2026-11-09"),
        ("Pacific/Pago_Pago", "2026-11-08"),
    ] {
        let zone = Zone::named(zone).unwrap();
        let made = export(&Book::empty(), moment(NOW, &zone)).unwrap();
        assert_eq!((made.file_date.as_str(), made.tasks), (day, 0));
    }
    let zone = Zone::named("Pacific/Pago_Pago").unwrap();
    let made = export(&Book::empty(), moment(NOW - 2 * 3600, &zone)).unwrap();
    assert_eq!(made.file_date, "2026-11-07");
    assert_eq!(exported(&Book::empty(), "UTC")["time_zone"], "UTC");
}

/// What a restore has to leave alone, and what must never be in a file: tables with their key
/// and text. None is read, so none has to be right.
const KEPT: [(&str, &str, &str); 5] = [
    ("owner", "password", "SECRET-hash"),
    ("sessions", "SECRET-token", "SECRET-session"),
    ("login_failures", "SECRET-address", "SECRET-times"),
    (
        "push_subscriptions",
        "SECRET-endpoint",
        "SECRET-subscription",
    ),
    ("push_keys", "vapid", "SECRET-keys"),
];

/// The stored settings.
const SETTINGS_TEXT: &str =
    r#"{"time_zone":"Europe/Stockholm","keep_completed":true,"cleanup_after":77}"#;

/// [`SETTINGS_TEXT`] after a restore at [`NOW`]: only the wait for the removal of old
/// completed tasks is another one, until a day later.
fn settings_after() -> String {
    let after = format!("\"cleanup_after\":{}", NOW * SECOND + DAY);
    SETTINGS_TEXT.replace("\"cleanup_after\":77", &after)
}

/// Adds [`KEPT`] and [`SETTINGS_TEXT`].
fn put_kept(tx: &mut impl Write) {
    for (table, key, text) in KEPT {
        tx.put_text(table, key, text).unwrap();
    }
    tx.put_text(SETTINGS.name(), "settings", SETTINGS_TEXT)
        .unwrap();
}

/// Checks that [`KEPT`] is there as it was, and that the settings are exactly `settings`.
fn assert_kept(tx: &impl Read, settings: &str) {
    for (table, key, text) in KEPT {
        let expected = [(key.to_owned(), text.to_owned())];
        assert_eq!(tx.all_texts(table).unwrap(), expected, "{table}");
    }
    let found = tx.all_texts(SETTINGS.name()).unwrap();
    assert_eq!(found, [("settings".to_owned(), settings.to_owned())]);
}

/// No secret, address, device, running timer, waiting notification or deleted task is in the
/// file.
#[test]
fn the_file_has_no_secrets() {
    let mut memory = Memory::default();
    put_kept(&mut memory);
    let mut book = Book::load(&memory).unwrap();
    let new = crate::tasks::book::create::NewTask {
        title: "a task",
        ..Default::default()
    };
    let task = book.create_task(&new, NOW * SECOND).unwrap();
    let gone = crate::tasks::book::create::NewTask {
        title: "SECRET-deleted",
        ..Default::default()
    };
    let gone = book.create_task(&gone, NOW * SECOND).unwrap();
    book.delete_task(&gone, NOW * SECOND).unwrap();
    book.save(&mut memory).unwrap();
    let note = json!({"title": "SECRET-title", "body": "SECRET-body", "created_at": 1});
    memory
        .put_text(NOTIFICATIONS.name(), &task, &note.to_string())
        .unwrap();
    let mut record: Value =
        serde_json::from_str(&memory.get_text(TASKS.name(), &task).unwrap().unwrap()).unwrap();
    record["timer"] = json!({"minutes": 5, "ends_at": 1_234_567_890_123_456_i64,
        "ended_at": null, "failed": null});
    memory
        .put_text(TASKS.name(), &task, &record.to_string())
        .unwrap();
    let file = exported(&Book::load(&memory).unwrap(), "UTC");
    assert_eq!(file["tasks"][0]["timer_minutes"], 5);
    let text = file.to_string();
    for secret in ["SECRET", "1234567890", "2009-02-13", "vapid", "ends_at"] {
        assert!(!text.contains(secret), "{secret}");
    }
    let mut fields: Vec<_> = file.as_object().unwrap().keys().cloned().collect();
    fields.sort();
    let expected = [
        "app_version",
        "event_templates",
        "events",
        "exported_at",
        "format",
        "tags",
        "task_templates",
        "tasks",
        "time_zone",
        "version",
        "views",
    ];
    assert!(
        fields
            .iter()
            .all(|field| expected.contains(&field.as_str())),
        "{fields:?}"
    );
}

/// The tables that a restore replaces.
const REPLACED: [&str; 8] = [
    "tasks",
    "tags",
    "views",
    "events",
    "task_templates",
    "event_templates",
    "deleted_tasks",
    "notifications",
];

/// A storage with [`put_kept`] and a record that can't be read in each table of [`REPLACED`].
async fn damaged() -> Storage {
    let storage = Storage::in_memory();
    let fill = |tx: &mut Writing| {
        put_kept(tx);
        for table in REPLACED {
            tx.put_text(table, "old", "damaged")?;
        }
        Ok::<_, StorageError>(())
    };
    storage.write(fill).await.unwrap();
    storage
}

/// A restore replaces everything, also what can't be read, and keeps the password, logins,
/// devices, keys and settings, except for the wait before old completed tasks are removed.
#[tokio::test]
async fn a_restore_replaces_the_data_and_nothing_else() {
    let storage = damaged().await;
    let work = |tx: &mut Writing| {
        let zone = Zone::or_utc(None);
        restore(tx, &checked(&full()), moment(NOW, &zone))
    };
    let (before, after) = storage.write(work).await.unwrap();
    let before = [before.tasks, before.tags, before.views, before.events];
    assert_eq!(before, [1; 4]);
    assert_eq!((after.tasks, after.tags, after.views), (4, 3, 2));
    let look = |tx: &Reading| {
        assert_kept(tx, &settings_after());
        for table in REPLACED {
            let left = tx.get_text(table, "old").unwrap();
            assert_eq!(left, None, "{table}");
        }
        assert!(tx.all(&DELETED_TASKS).unwrap().is_empty());
        assert!(tx.all(&NOTIFICATIONS).unwrap().is_empty());
        assert_eq!(tx.all(&VIEWS).unwrap().len(), 2);
        let book = Book::load(tx).unwrap();
        assert_eq!(book.tasks.iter().count(), 4);
        Ok::<_, StorageError>(())
    };
    storage.read(look).await.unwrap();
}

/// A storage where writing fails after some records.
struct Failing<'a> {
    /// The real one.
    inner: &'a mut Writing,
    /// How many more records can be written.
    left: usize,
}

impl ReadText for Failing<'_> {
    fn get_text(&self, table: &'static str, key: &str) -> Result<Option<String>, StorageError> {
        self.inner.get_text(table, key)
    }

    fn all_texts(&self, table: &'static str) -> Result<Vec<(String, String)>, StorageError> {
        self.inner.all_texts(table)
    }
}

impl WriteText for Failing<'_> {
    fn put_text(&mut self, table: &'static str, key: &str, text: &str) -> Result<(), StorageError> {
        if self.left == 0 {
            return Err(StorageError::Failed("disk full".into()));
        }
        self.left -= 1;
        self.inner.put_text(table, key, text)
    }

    fn remove_key(&mut self, table: &'static str, key: &str) -> Result<bool, StorageError> {
        self.inner.remove_key(table, key)
    }
}

/// When writing fails at any record, the restore says so and the old data stays, with the
/// settings.
#[tokio::test]
async fn a_failed_restore_changes_nothing() {
    // Those of the file, and the settings.
    let records = 4 + 3 + 2 + 1 + 1 + 1 + 1;
    for left in 0..=records {
        let storage = damaged().await;
        let work = move |tx: &mut Writing| {
            let zone = Zone::or_utc(None);
            let mut failing = Failing { inner: tx, left };
            restore(&mut failing, &checked(&full()), moment(NOW, &zone))
        };
        let result = storage.write(work).await;
        let is_saved = left == records;
        assert_eq!(result.is_ok(), is_saved, "{left} records");
        if let Err(error) = result {
            assert!(matches!(error, TaskError::Internal(_)));
        }
        let look = move |tx: &Reading| {
            let after = settings_after();
            assert_kept(tx, if is_saved { &after } else { SETTINGS_TEXT });
            for table in REPLACED {
                let old = tx.get_text(table, "old").unwrap();
                assert_eq!(old.is_none(), is_saved, "{table} after {left} records");
            }
            Ok::<_, StorageError>(())
        };
        storage.read(look).await.unwrap();
    }
}

/// A file with a task and its subtask that were completed long ago, and an open task.
fn file_with_old() -> Value {
    let task = |n: u32, title: &str, fields: Value| {
        let mut task = json!({"id": id(n), "title": title});
        let all = task.as_object_mut().unwrap();
        all.extend(fields.as_object().unwrap().clone());
        task
    };
    let old = "2026-01-02T10:00:00Z";
    file(json!({"tasks": [
        task(1, "old", json!({"completed_at": old})),
        task(2, "old part", json!({"completed_at": old, "parent": id(1)})),
        task(3, "open", json!({})),
    ]}))
}

/// Seconds in a day, as the times of [`Steps`] are in seconds.
const DAY_SECONDS: i64 = DAY / SECOND;

/// The old completed tasks of a file are not removed during the first 24 hours (TK016): the
/// file doesn't say whether the owner wanted to keep them. Then they go. This is also so where
/// nothing was ever set, and each restore starts the wait again.
#[test]
fn old_completed_tasks_of_a_file_stay_for_a_day() {
    let mut owner = Steps::new();
    assert_eq!(owner.book().settings().cleanup_after, None);
    for restored_at in [NOW, NOW + 10 * DAY_SECONDS] {
        owner.restore(&checked(&file_with_old()), restored_at);
        let end = restored_at + DAY_SECONDS;
        assert_eq!(owner.book().settings().cleanup_after, Some(end * SECOND));
        assert!(!owner.book().settings().keep_completed);
        for at in [restored_at, restored_at + 3600, end - 1] {
            assert_eq!(owner.done(Change::RemoveOld, at), "0", "{}", end - at);
        }
        assert_eq!(owner.book().tasks.len(), 3);
        assert_eq!(owner.done(Change::RemoveOld, end), "2");
        assert_eq!(owner.task("open").title, "open");
        assert_eq!(owner.book().tasks.len(), 1);
    }
}

/// "Never remove", chosen within that day, keeps them for good.
#[test]
fn never_remove_within_the_day_keeps_the_tasks_of_a_file() {
    let mut owner = Steps::new();
    owner.restore(&checked(&file_with_old()), NOW);
    let end = NOW + DAY_SECONDS;
    owner.done(Change::Keep("never"), end - 1);
    for at in [end - 1, end, end + 400 * DAY_SECONDS] {
        assert_eq!(owner.done(Change::RemoveOld, at), "0");
    }
    assert_eq!(owner.book().tasks.len(), 3);
}

/// A wait that ends later than a day after the restore is not made shorter.
#[test]
fn a_restore_does_not_shorten_a_longer_wait() {
    let mut owner = Steps::new();
    // The clock of the server was an hour ahead when "One month" was chosen again.
    owner.done(Change::Keep("never"), NOW + 3600);
    owner.done(Change::Keep("month"), NOW + 3600);
    owner.restore(&checked(&file_with_old()), NOW);
    let end = NOW + 3600 + DAY_SECONDS;
    assert_eq!(owner.book().settings().cleanup_after, Some(end * SECOND));
    assert_eq!(owner.done(Change::RemoveOld, end - 1), "0");
    assert_eq!(owner.done(Change::RemoveOld, end), "2");
}

/// Parents of tags that the file doesn't have are made once, spelled as in the first tag that
/// needs them. Those in the file are used in any order.
#[test]
fn missing_parent_tags_are_made() {
    let mut owner = Steps::new();
    let names = [
        "a/B/c",
        "A/b/x",
        "Home/Garden",
        "home",
        "One/two",
        "ONE/three",
        "q/r/s",
        "Q/R",
    ];
    let tags: Vec<Value> = (1..)
        .zip(names)
        .map(|(n, name)| {
            json!({"id": id(n), "name": name, "created_at": format!("2026-01-{n:02}T08:00:00Z")})
        })
        .collect();
    let counts = owner.restore(&checked(&file(json!({"tags": tags}))), NOW);
    assert_eq!(counts.1[1], names.len());
    let book = owner.book();
    let mut found: Vec<String> = book.tags.iter().map(|(_, tag)| tag.name.clone()).collect();
    found.sort();
    let mut lower: Vec<String> = found.iter().map(|name| name.to_lowercase()).collect();
    lower.sort();
    let expected = [
        "a",
        "a/b",
        "a/b/c",
        "a/b/x",
        "home",
        "home/garden",
        "one",
        "one/three",
        "one/two",
        "q",
        "q/r",
        "q/r/s",
    ];
    assert_eq!(lower, expected, "{found:?}");
}

/// A reminder of the past, also one of this very second, isn't sent after a restore; one
/// that is still to come is, at its time.
#[test]
fn only_reminders_to_come_are_sent_after_a_restore() {
    let mut owner = Steps::in_zone("Europe/Stockholm");
    let task = |n: u32, title: &str, due: &str, remind: &str| {
        json!({"id": id(n), "title": title, "due_date": due, "remind_at": remind,
            "created_at": format!("2026-01-{n:02}T08:00:00Z")})
    };
    // NOW is 13:00 in Stockholm.
    let tasks = [
        task(1, "yesterday", "2026-11-07", "13:00"),
        task(2, "just now", "2026-11-08", "13:00"),
        task(3, "in five minutes", "2026-11-08", "13:05"),
        task(4, "tomorrow", "2026-11-09", "08:00"),
    ];
    owner.restore(&checked(&file(json!({"tasks": tasks}))), NOW);
    let nothing = "[], too old: 0";
    assert_eq!(owner.done(Change::Remind, NOW), nothing);
    assert_eq!(owner.done(Change::Remind, NOW + 299), nothing);
    for (later, title) in [(300, "in five minutes"), (19 * 3600, "tomorrow")] {
        let sent = owner.done(Change::Remind, NOW + later);
        assert!(sent.contains(&format!("Due: {title}")), "{sent}");
        assert_eq!(sent.matches("Due: ").count(), 1, "{sent}");
    }
}

/// Records without a time of creation, or with the same one, keep the order of the file: each
/// gets its own microsecond.
#[test]
fn records_keep_the_order_of_the_file() {
    // Handles in the opposite order.
    let tasks: Vec<Value> = (0..30)
        .map(|n| {
            let mut task = json!({"id": id(90 - n), "title": format!("task {n:02}")});
            if n >= 10 {
                task["created_at"] = "2026-01-01T08:00:00.000005Z".into();
            }
            task
        })
        .collect();
    let mut views: Vec<Value> = Vec::new();
    for n in 0..5 {
        views.push(
            json!({"id": id(300 - n), "name": format!("view {n}"), "match_mode": "all",
            "window_basis": "due", "window_days": 1}),
        );
    }
    let file = file(json!({"tasks": tasks, "views": views}));
    let book = restored(&file);
    let created = |title: &str| {
        let mut tasks = book.tasks.iter();
        let (_, task) = tasks.find(|(_, task)| task.title == title).unwrap();
        task.created_at
    };
    let same = parse_exact("2026-01-01T08:00:00.000005Z").unwrap();
    for n in 0..30 {
        let expected = match n {
            0..10 => NOW * SECOND + n,
            _ => same + n - 10,
        };
        assert_eq!(created(&format!("task {n:02}")), expected, "{n}");
    }
    let again = exported(&book, "UTC");
    let titles = |file: &Value, list: &str, field: &str| -> Vec<String> {
        let records = file[list].as_array().unwrap().iter();
        let name = |record: &Value| record[field].as_str().unwrap().to_owned();
        records.map(name).collect()
    };
    assert_eq!(
        titles(&again, "views", "name"),
        titles(&file, "views", "name")
    );
    let mut expected = titles(&file, "tasks", "title");
    // Those without a time are the newest.
    expected.rotate_left(10);
    assert_eq!(titles(&again, "tasks", "title"), expected);
    // From now on the file stays the same.
    assert_eq!(exported(&restored(&again), "UTC"), again);
}

/// A file that was restored can be exported and restored again, also with the earliest instant
/// that is accepted.
#[test]
fn the_file_of_an_accepted_file_is_accepted() {
    let mut owner = Steps::new();
    let mut file = file_of_least();
    // One second earlier is 1969 in UTC. It was accepted once, and then written as 1969.
    file["tasks"][0]["created_at"] = "1970-01-01T00:59:59+01:00".into();
    let error = check(&parse(file.to_string().as_bytes()).unwrap(), NOW).unwrap_err();
    assert_eq!(error.code, "backup_values");
    file["tasks"][0]["created_at"] = "1970-01-01T01:00:00+01:00".into();
    owner.restore(&checked(&file), NOW);
    let error = check(&parse(&owner.export(NOW)).unwrap(), NOW).err();
    assert!(error.is_none(), "{error:?}");
}
