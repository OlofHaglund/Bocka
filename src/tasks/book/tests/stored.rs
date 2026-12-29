//! The records as stored text: it never changes, and what can't be right is an error that
//! doesn't quote it.

use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};

use super::{
    super::{
        super::{
            custom_views::{DateRange, MatchMode, WindowBasis},
            phases::Phase,
            recurrence::Rule,
            validation::{CalDate, RemindAt, parse_date},
        },
        Book,
        records::{CustomView, EVENTS, Event, Repeat, TAGS, TASKS, Tag, Task, VIEWS},
    },
    world::rules,
};
use crate::storage::{Read, StorageError, Table, Write, memory::Memory};

/// A task with every field.
const TASK: &str = r#"{"title":"a title","description":"a *text*","due":"2026-11-08","start":"2026-11-07","remind_at":"08:05","reminded_for":"2026-11-08","created_at":1,"completed_at":2,"last_completed_at":3,"parent":"p","tags":["t1","t2"],"repeat":{"rule":{"kind":"weekly","n":null,"unit":null,"weekday":"135","month":null,"day":null},"until":"2027-01-01","anchor":"2026-11-01","active":false,"previous_due":"2026-11-02","previous_start":"2026-11-01","unpaused_due":"2026-11-03","moved_due":"2026-11-04"},"phases":{"e1":"start_day","e2":"during","e3":"after"}}"#;

/// A tag.
const TAG: &str = r#"{"name":"home/garden","created_at":1,"pinned_at":2}"#;

/// A custom view.
const VIEW: &str = r#"{"name":"a view","mode":"any","start":{"from":"2026-11-01","to":null},"due":{"from":null,"to":"2026-11-30"},"window":["start",7],"tags":["t1"],"created_at":1,"pinned_at":null}"#;

/// An event.
const EVENT: &str = r#"{"name":"an event","start":"2026-11-08","end":"2026-11-09","tags":["t1"],"paused":["k1"],"created_at":1,"pinned_at":2}"#;

/// The day written as `text`.
fn day(text: &str) -> CalDate {
    parse_date(text).unwrap().unwrap()
}

/// The task of [`TASK`].
fn task() -> Task {
    let mut repeat = Repeat::new(rules()[0], Some(day("2027-01-01")), day("2026-11-01"));
    repeat.active = false;
    repeat.previous_due = Some(day("2026-11-02"));
    repeat.previous_start = Some(day("2026-11-01"));
    repeat.unpaused_due = Some(day("2026-11-03"));
    repeat.moved_due = Some(day("2026-11-04"));
    let phases = [
        ("e1", Phase::StartDay),
        ("e2", Phase::During),
        ("e3", Phase::After),
    ];
    Task {
        title: "a title".into(),
        description: Some("a *text*".into()),
        due: Some(day("2026-11-08")),
        start: Some(day("2026-11-07")),
        remind_at: Some(RemindAt { hour: 8, minute: 5 }),
        reminded_for: Some(day("2026-11-08")),
        created_at: 1,
        completed_at: Some(2),
        last_completed_at: Some(3),
        parent: Some("p".into()),
        tags: vec!["t1".into(), "t2".into()],
        repeat: Some(repeat),
        phases: phases.map(|(id, phase)| (id.to_owned(), phase)).into(),
    }
}

/// Checks that `record` is stored as exactly `text`, and is read from it.
fn assert_stored_as<R>(table: &Table<R>, record: R, text: &str)
where
    R: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug,
{
    let mut memory = Memory::default();
    memory.put(table, "id", &record).unwrap();
    assert_eq!(memory.get(table, "id").unwrap().as_ref(), Some(&record));
    let changes = memory.into_changes();
    assert_eq!(changes[0].1.as_deref(), Some(text));
}

/// The names of tables, fields and values are part of the data of every instance.
#[test]
fn the_stored_text_never_changes() {
    assert_stored_as(&TASKS, task(), TASK);
    let tag = Tag {
        name: "home/garden".into(),
        created_at: 1,
        pinned_at: Some(2),
    };
    assert_stored_as(&TAGS, tag, TAG);
    let view = CustomView {
        name: "a view".into(),
        mode: MatchMode::Any,
        start: DateRange {
            from: Some(day("2026-11-01")),
            to: None,
        },
        due: DateRange {
            from: None,
            to: Some(day("2026-11-30")),
        },
        window: Some((WindowBasis::Start, 7)),
        tags: vec!["t1".into()],
        created_at: 1,
        pinned_at: None,
    };
    assert_stored_as(&VIEWS, view, VIEW);
    let event = Event {
        name: "an event".into(),
        start: day("2026-11-08"),
        end: day("2026-11-09"),
        tags: vec!["t1".into()],
        paused: vec!["k1".into()],
        created_at: 1,
        pinned_at: Some(2),
    };
    assert_stored_as(&EVENTS, event, EVENT);
    let tables = [TASKS.name(), TAGS.name(), VIEWS.name(), EVENTS.name()];
    assert_eq!(tables, ["tasks", "tags", "views", "events"]);
}

/// Every other word and rule is stored as it always was.
#[test]
fn stored_words_never_change() {
    fn text(value: impl Serialize) -> String {
        serde_json::to_string(&value).unwrap()
    }
    let words = Phase::ALL.map(text);
    assert_eq!(words.join(" "), r#""before" "start_day" "during" "after""#);
    let words = [text(MatchMode::All), text(MatchMode::Any)];
    assert_eq!(words.join(" "), r#""all" "any""#);
    let words = [text(WindowBasis::Due), text(WindowBasis::Start)];
    assert_eq!(words.join(" "), r#""due" "start""#);
    let expected = [
        r#"{"kind":"weekly","n":null,"unit":null,"weekday":"135","month":null,"day":null}"#,
        r#"{"kind":"weekly","n":null,"unit":null,"weekday":"1234567","month":null,"day":null}"#,
        r#"{"kind":"monthly_day","n":null,"unit":null,"weekday":null,"month":null,"day":31}"#,
        r#"{"kind":"monthly_first","n":null,"unit":null,"weekday":null,"month":null,"day":null}"#,
        r#"{"kind":"monthly_last","n":null,"unit":null,"weekday":null,"month":null,"day":null}"#,
        r#"{"kind":"yearly","n":null,"unit":null,"weekday":null,"month":2,"day":29}"#,
        r#"{"kind":"interval","n":365,"unit":"day","weekday":null,"month":null,"day":null}"#,
        r#"{"kind":"interval","n":2,"unit":"week","weekday":null,"month":null,"day":null}"#,
        r#"{"kind":"after_done","n":3,"unit":"month","weekday":null,"month":null,"day":null}"#,
    ];
    for (rule, expected) in rules().into_iter().zip(expected) {
        assert_eq!(text(rule), expected);
        assert_eq!(serde_json::from_str::<Rule>(expected).unwrap(), rule);
    }
}

/// A task without optional fields has none of them, also in a record of an older version.
#[test]
fn missing_fields_of_a_task_are_empty() {
    let mut memory = Memory::default();
    let text = r#"{"title":"old","created_at":5}"#;
    memory.load(TASKS.name(), "id".into(), text.into());
    let expected = Task {
        title: "old".into(),
        created_at: 5,
        ..Task::default()
    };
    assert_eq!(memory.get(&TASKS, "id").unwrap(), Some(expected.clone()));
    assert_eq!(expected.phases, BTreeMap::new());
    assert_eq!(
        (expected.due, expected.repeat, expected.parent),
        (None, None, None)
    );
}

/// A value that can't be right is an error for the whole book, and the error has none of the
/// text.
#[test]
fn wrong_values_are_errors_that_quote_nothing() {
    let tasks = [
        (r#""due":"2026-11-08""#, r#""due":"2026-02-31""#),
        (r#""due":"2026-11-08""#, r#""due":"1999-12-31""#),
        (r#""due":"2026-11-08""#, r#""due":"2101-01-01""#),
        (r#""due":"2026-11-08""#, r#""due":"""#),
        (r#""due":"2026-11-08""#, r#""due":" 2026-11-08""#),
        (r#""due":"2026-11-08""#, r#""due":20261108"#),
        (r#""08:05""#, r#""08:06""#),
        (r#""08:05""#, r#""24:00""#),
        (r#""08:05""#, r#""""#),
        (r#""during""#, r#""During""#),
        (r#""during""#, r#""secret phase""#),
        (r#""135""#, r#""531""#),
        (r#""135""#, r#""8""#),
        (r#""135""#, r#""""#),
        (r#""weekday":"135""#, r#""weekday":null"#),
        (r#""n":null"#, r#""n":3"#),
        (r#""n":null"#, r#""n":-1"#),
        (r#""weekly""#, r#""hourly""#),
        (r#""active":false,"#, ""),
        (r#""anchor":"2026-11-01""#, r#""anchor":null"#),
        (r#""title":"a title""#, r#""title":null"#),
        (r#""created_at":1"#, r#""created_at":"secret""#),
    ];
    for (right, wrong) in tasks {
        assert_refused(&TASKS, TASK, right, wrong);
    }
    let days = r#"{"kind":"interval","n":366,"unit":"day","weekday":null,"month":null,"day":null}"#;
    let rule = &TASK[TASK.find(r#"{"kind""#).unwrap()..TASK.find(r#","until""#).unwrap()];
    assert_refused(&TASKS, TASK, rule, days);
    for (right, wrong) in [
        (r#""any""#, r#""none""#),
        (r#"["start",7]"#, r#"["end",7]"#),
        (r#"["start",7]"#, r#"["start"]"#),
        (r#""2026-11-30""#, r#""2026-11-31""#),
        (r#""name":"a view","#, ""),
    ] {
        assert_refused(&VIEWS, VIEW, right, wrong);
    }
    assert_refused(&TAGS, TAG, r#""name":"home/garden","#, "");
    assert_refused(&EVENTS, EVENT, r#""2026-11-09""#, "null");
    assert_refused(&EVENTS, EVENT, EVENT, "secret");
}

/// Checks that a book with the record `text` can be loaded, and not after `right` in it was
/// replaced by `wrong`.
fn assert_refused<R>(table: &Table<R>, text: &str, right: &str, wrong: &str) {
    let load = |text: String| {
        let mut memory = Memory::default();
        memory.load(table.name(), "secret-id".into(), text);
        Book::load(&memory).map(|_| ())
    };
    load(text.to_owned()).unwrap();
    assert!(text.contains(right), "{right}");
    let error = load(text.replacen(right, wrong, 1)).expect_err(wrong);
    assert!(matches!(error, StorageError::Corrupt(name) if name == table.name()));
    let shown = format!("{error} {error:?}");
    let expected = format!(
        "a record in \"{0}\" can't be read Corrupt(\"{0}\")",
        table.name()
    );
    assert_eq!(shown, expected);
}
