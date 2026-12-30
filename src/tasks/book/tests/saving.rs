//! What the book saves: only what changed, nothing after an error or when only reading, and
//! limits hold when two changes run at the same time.

use super::{
    super::{
        super::{
            error::TaskError,
            phases::Phase,
            recurrence::add_days,
            templates::{EventTemplateForm, TaskTemplateForm},
            validation::{CalDate, RemindAt, parse_date},
            views::View,
        },
        Book, change,
        create::{MAX_ACTIVE_TASKS, NewTask},
        read,
        records::{Event, TAGS, TASKS, Tag, Task},
        zone::Zone,
    },
    NOW, moment,
};
use crate::{
    clock::SECOND,
    storage::{Read, ReadText, StorageError, Write, file::Storage, memory::Memory},
};

/// [`NOW`] as the book counts.
const AT: i64 = NOW * SECOND;

/// A new task with only a title.
fn titled(title: &str) -> NewTask<'_> {
    NewTask {
        title,
        ..NewTask::default()
    }
}

/// Every stored text of the tables, to see that nothing changed.
async fn texts(storage: &Storage) -> Vec<(String, String)> {
    let all = |tx: &crate::storage::file::Reading| {
        let mut texts = Vec::new();
        let tables = ["tasks", "tags", "views", "events"];
        for table in tables
            .into_iter()
            .chain(["task_templates", "event_templates"])
        {
            texts.extend(tx.all_texts(table)?);
        }
        Ok::<_, StorageError>(texts)
    };
    storage.read(all).await.unwrap()
}

/// A change is saved, and seen by the next one.
#[tokio::test]
async fn a_change_is_saved() {
    let storage = Storage::in_memory();
    let id = change(&storage, |book| book.create_task(&titled("one #a/b"), AT))
        .await
        .unwrap();
    let names = read(&storage, move |book| {
        assert_eq!(book.tasks.get(&id).unwrap().title, "one");
        Ok(book
            .tags_of_task(&id)
            .into_iter()
            .map(|tag| tag.name)
            .collect::<Vec<_>>())
    });
    assert_eq!(names.await.unwrap(), ["a/b"]);
}

/// After an error nothing is saved, not even what was changed before it.
#[tokio::test]
async fn nothing_is_saved_after_an_error() {
    let storage = Storage::in_memory();
    change(&storage, |book| book.create_task(&titled("one #a"), AT))
        .await
        .unwrap();
    let before = texts(&storage).await;
    let result: Result<(), _> = change(&storage, |book| {
        book.create_task(&titled("two #b"), AT)?;
        let ids: Vec<String> = book.tasks.iter().map(|(id, _)| id.to_owned()).collect();
        for id in &ids {
            book.tasks.remove(id);
        }
        Err(TaskError::Gone)
    })
    .await;
    assert!(matches!(result, Err(TaskError::Gone)));
    assert_eq!(texts(&storage).await, before);
    // A refused task leaves neither itself nor its first tags.
    let handle = "00000000-0000-4000-a000-000000000000";
    let result = change(&storage, move |book| {
        let new = NewTask {
            tags: handle,
            ..titled("three #c")
        };
        book.create_task(&new, AT)
    });
    assert_eq!(result.await.unwrap_err().code(), "tag_gone");
    assert_eq!(texts(&storage).await, before);
}

/// Templates are saved too, and a rename that one of them refuses saves nothing, although
/// the tag, its sub tag and the texts before it had their new names already.
#[tokio::test]
async fn a_refused_rename_is_not_saved() {
    let storage = Storage::in_memory();
    let long = format!("{} #a", "x".repeat(197));
    let made = change(&storage, move |book| {
        let task = book.create_task(&titled("one #a/b"), AT)?;
        let tag = book.tags.iter().find(|(_, tag)| tag.name == "a");
        let tag = tag.map(|(id, _)| id.to_owned()).unwrap();
        for (text, subtasks) in [("short #a", ""), ("last", long.as_str())] {
            let form = TaskTemplateForm {
                text,
                subtasks,
                ..TaskTemplateForm::default()
            };
            book.save_task_template("", &form, AT)?;
        }
        let form = EventTemplateForm {
            name: "plan",
            tags: &tag,
            tasks: "go #a",
            ..EventTemplateForm::default()
        };
        book.save_event_template("", &form, AT)?;
        Ok::<_, TaskError>((task, tag))
    });
    let (_, tag) = made.await.unwrap();
    let before = texts(&storage).await;
    assert_eq!(before.len(), 1 + 2 + 2 + 1);
    let id = tag.clone();
    let refused = change(&storage, move |book| book.rename_tag(&id, "ab")).await;
    assert_eq!(refused.unwrap_err().code(), "tag_template");
    assert_eq!(texts(&storage).await, before);
    change(&storage, move |book| book.rename_tag(&tag, "A"))
        .await
        .unwrap();
    let after = texts(&storage).await;
    let words = after.iter().filter(|(_, text)| text.contains("#A\""));
    assert_eq!(words.count(), 3);
}

/// A record with a value that could not be read again is refused, and with it the whole
/// change. The error has nothing of the record.
#[tokio::test]
async fn a_record_that_could_not_be_read_again_is_not_saved() {
    let wrong_day = CalDate {
        year: 1999,
        month: 12,
        day: 31,
    };
    let wrong_time = RemindAt { hour: 8, minute: 3 };
    let wrong: [fn(&mut Task, CalDate, RemindAt); 3] = [
        |task, day, _| task.start = Some(day),
        |task, day, _| task.due = Some(day),
        |task, _, time| task.remind_at = Some(time),
    ];
    let storage = Storage::in_memory();
    change(&storage, |book| book.create_task(&titled("one #a"), AT))
        .await
        .unwrap();
    let before = texts(&storage).await;
    for make_wrong in wrong {
        let spoil = move |book: &mut Book| {
            let id = book.create_task(&titled("secret #b"), AT)?;
            book.create_task(&titled("other #c"), AT)?;
            make_wrong(book.tasks.get_mut(&id).unwrap(), wrong_day, wrong_time);
            Ok::<_, TaskError>(())
        };
        let mut memory = Memory::default();
        let mut book = Book::load(&memory).unwrap();
        spoil(&mut book).unwrap();
        let error = book.save(&mut memory).unwrap_err();
        assert!(matches!(error, StorageError::Corrupt("tasks")), "{error}");
        assert_eq!(error.to_string(), "a record in \"tasks\" can't be read");

        let error = change(&storage, spoil).await.unwrap_err();
        let shown = format!("{error} {error:?}");
        for text in ["secret", "1999", "08:03"] {
            assert!(!shown.contains(text), "{shown}");
        }
        assert_eq!(texts(&storage).await, before);
    }
}

/// Reading saves nothing.
#[tokio::test]
async fn reading_saves_nothing() {
    let storage = Storage::in_memory();
    change(&storage, |book| book.create_task(&titled("one #a"), AT))
        .await
        .unwrap();
    let before = texts(&storage).await;
    let shown = read(&storage, |book| {
        Ok(book
            .list(&View::All, moment(NOW, &Zone::or_utc(None)))
            .active
            .len())
    });
    assert_eq!(shown.await.unwrap(), 1);
    assert_eq!(texts(&storage).await, before);
}

/// Only records that changed are written; the others are not even written again.
#[test]
fn only_changed_records_are_written() {
    let mut memory = Memory::default();
    for id in ["kept", "changed", "removed", "added and removed"] {
        let text = format!(r#"{{"title":"{id}","created_at":1}}"#);
        if id != "added and removed" {
            memory.load(TASKS.name(), id.into(), text);
        }
    }
    memory.load(
        "tags",
        "t".into(),
        r#"{"name":"t","created_at":1,"pinned_at":null}"#.into(),
    );
    let mut book = Book::load(&memory).unwrap();
    book.tasks.get_mut("changed").unwrap().title = "new".into();
    book.tasks.remove("removed").unwrap();
    book.tasks.insert("added", Task::default());
    book.tasks.insert("added and removed", Task::default());
    book.tasks.remove("added and removed").unwrap();
    assert!(book.tasks.get_mut("unknown").is_none());
    assert!(book.tasks.remove("unknown").is_none());
    book.save(&mut memory).unwrap();
    let texts = memory.all_texts("tasks").unwrap();
    let ids: Vec<&str> = texts.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(ids, ["added", "changed", "kept"]);
    let changes = memory.into_changes();
    let written: Vec<(&str, &str, bool)> = changes
        .iter()
        .map(|((table, id), text)| (*table, id.as_str(), text.is_some()))
        .collect();
    let expected = [
        ("tasks", "added", true),
        ("tasks", "changed", true),
        ("tasks", "removed", false),
    ];
    assert_eq!(written, expected);
}

/// Several creations at the same time: only as many as the limit allows succeed.
#[tokio::test(flavor = "multi_thread")]
async fn limits_hold_at_the_same_time() {
    let storage = Storage::in_memory();
    storage
        .write(|tx| {
            (1..MAX_ACTIVE_TASKS)
                .try_for_each(|i| tx.put(&TASKS, &format!("t{i}"), &Task::default()))
        })
        .await
        .unwrap();
    let create = || change(&storage, |book| book.create_task(&titled("last"), AT));
    let results = tokio::join!(create(), create(), create(), create());
    let results = [results.0, results.1, results.2, results.3];
    let refused = results.iter().filter_map(|r| r.as_ref().err());
    let codes: Vec<&str> = refused.map(TaskError::code).collect();
    assert_eq!(codes, ["task_limit"; 3]);
    let count = storage
        .read(|tx| tx.all(&TASKS).map(|all| all.len()))
        .await
        .unwrap();
    assert_eq!(count, MAX_ACTIVE_TASKS as usize);
}

/// The same new tag twice at the same time is one tag.
#[tokio::test(flavor = "multi_thread")]
async fn a_tag_is_created_once_at_the_same_time() {
    let storage = Storage::in_memory();
    let create =
        |title: &'static str| change(&storage, move |book| book.create_task(&titled(title), AT));
    let results = tokio::join!(
        create("one #New/Tag"),
        create("two #new/tag"),
        create("three #NEW")
    );
    results.0.unwrap();
    results.1.unwrap();
    results.2.unwrap();
    let tags: Vec<(String, Tag)> = storage.read(|tx| tx.all(&TAGS)).await.unwrap();
    assert_eq!(tags.len(), 2);
}

/// Tasks created at the same moment keep their order: the last one first in a list, the
/// first subtask first under its parent. Later ones come after all of them.
#[tokio::test]
async fn records_of_the_same_moment_keep_their_order() {
    let storage = Storage::in_memory();
    let titles = change(&storage, |book| {
        let parent = book.create_task(&titled("parent"), AT - SECOND)?;
        for title in ["1", "2", "3", "4", "5"] {
            book.create_task(&titled(title), AT)?;
            book.create_subtask(&parent, title, AT)?;
        }
        book.create_task(&titled("6"), AT + SECOND)?;
        let list = book.list(&View::All, moment(NOW, &Zone::or_utc(None)));
        let subtasks = &list.active.last().unwrap().subtasks;
        assert!(
            subtasks
                .iter()
                .map(|task| &task.title)
                .eq(["1", "2", "3", "4", "5"])
        );
        Ok(list
            .active
            .into_iter()
            .map(|task| task.title)
            .collect::<Vec<_>>())
    });
    assert_eq!(
        titles.await.unwrap(),
        ["6", "5", "4", "3", "2", "1", "parent"]
    );
    let mut times: Vec<i64> = storage
        .read(|tx| tx.all(&TASKS))
        .await
        .unwrap()
        .into_iter()
        .map(|(_, task)| task.created_at)
        .collect();
    times.sort_unstable();
    let made: Vec<i64> = (AT..AT + 10).collect();
    assert_eq!(times[1..11], made);
}

/// New handles are random UUIDs that a request can name.
#[test]
fn new_handles_are_uuids() {
    let mut book = Book::load(&Memory::default()).unwrap();
    let mut handles = std::collections::BTreeSet::new();
    for i in 0..20 {
        let id = book
            .create_task(&titled(&format!("{i} #tag{i}")), AT)
            .unwrap();
        assert_eq!(book.find_task(&id.to_uppercase()).unwrap(), id);
        assert_eq!(&id[14..15], "4", "version");
        assert!("89ab".contains(&id[19..20]), "variant");
        handles.insert(id);
    }
    handles.extend(book.tags.iter().map(|(id, _)| id.to_owned()));
    assert_eq!(handles.len(), 40);
}

/// A phase is stored only for a task that is part of the event, and "before" is none.
#[test]
fn a_phase_needs_an_event_of_the_task() {
    let mut book = Book::load(&Memory::default()).unwrap();
    let inside = book.create_task(&titled("inside #a/b"), AT).unwrap();
    let outside = book.create_task(&titled("outside #ab"), AT).unwrap();
    let tag = book.tag_by_key("a").unwrap().to_owned();
    let start = parse_date("2026-11-08").unwrap().unwrap();
    let event = Event {
        name: "an event".into(),
        start,
        end: add_days(start, 1).unwrap(),
        tags: vec![tag],
        paused: Vec::new(),
        created_at: AT,
        pinned_at: None,
    };
    book.events.insert("e", event);
    assert!(book.set_phase_if_member(&inside, "e", Phase::During));
    assert_eq!(book.tasks.get(&inside).unwrap().phases["e"], Phase::During);
    assert!(book.set_phase_if_member(&inside, "e", Phase::Before));
    assert!(book.tasks.get(&inside).unwrap().phases.is_empty());
    assert!(!book.set_phase_if_member(&outside, "e", Phase::During));
    assert!(book.tasks.get(&outside).unwrap().phases.is_empty());
    assert!(!book.set_phase_if_member(&inside, "nothing", Phase::During));
}
