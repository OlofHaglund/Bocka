//! The records as stored text: it never changes, and what can't be right is an error that
//! doesn't quote it.

use std::collections::BTreeMap;

use serde::{Serialize, de::DeserializeOwned};

use super::{
    super::{
        super::{
            actions::{Action, ActionKind},
            custom_views::{DateRange, MatchMode, WindowBasis},
            phases::Phase,
            recurrence::Rule,
            templates::TemplateLine,
            validation::{CalDate, RemindAt, parse_date},
        },
        Book,
        records::{
            CreatedBy, CustomView, DELETED_TASKS, DeletedTask, EVENT_TEMPLATES, EVENTS, Event,
            EventTemplate, NOTIFICATIONS, Notification, Repeat, SETTINGS, Settings, TAGS,
            TASK_TEMPLATES, TASKS, Tag, Task, TaskTemplate, Timer, TitleChange, VIEWS,
        },
    },
    world::rules,
};
use crate::storage::{Read, StorageError, Table, Write, memory::Memory};

/// A task as it was stored before actions, timers and changed titles.
const OLD_TASK: &str = r#"{"title":"a title","description":"a *text*","due":"2026-11-08","start":"2026-11-07","remind_at":"08:05","reminded_for":"2026-11-08","created_at":1,"completed_at":2,"last_completed_at":3,"parent":"p","tags":["t1","t2"],"repeat":{"rule":{"kind":"weekly","n":null,"unit":null,"weekday":"135","month":null,"day":null},"until":"2027-01-01","anchor":"2026-11-01","active":false,"previous_due":"2026-11-02","previous_start":"2026-11-01","unpaused_due":"2026-11-03","moved_due":"2026-11-04"},"phases":{"e1":"start_day","e2":"during","e3":"after"}}"#;

/// What a task has since then, after the fields of [`OLD_TASK`].
const NEW_FIELDS: &str = r#","actions":[{"kind":"create_task","text":"next #t","days":3},{"kind":"change_title","text":"a title","days":null}],"timer_actions":[{"kind":"notify","text":"","days":null}],"timer":{"minutes":25,"ends_at":null,"ended_at":4,"failed":"task_limit"},"original_title":"first","title_change":{"before":"second","original_before":"first","after":"a title","undone_with":"p"},"created_by":{"undone_with":"p","as_created":{"title":"made","description":null,"due":null,"start":null,"remind_at":null,"reminded_for":null,"created_at":1,"completed_at":null,"last_completed_at":null,"parent":null,"tags":[],"repeat":null,"phases":{},"actions":[],"timer_actions":[],"timer":null,"original_title":null,"title_change":null,"created_by":null}}}"#;

/// A task with every field.
fn task_text() -> String {
    format!("{}{NEW_FIELDS}", OLD_TASK.strip_suffix('}').unwrap())
}

/// A deleted task; the task in it is the one that [`NEW_FIELDS`] has as created.
const DELETED: &str = r#"{"deleted_at":5,"tasks":[["k1",{"title":"made","description":null,"due":null,"start":null,"remind_at":null,"reminded_for":null,"created_at":1,"completed_at":null,"last_completed_at":null,"parent":null,"tags":[],"repeat":null,"phases":{},"actions":[],"timer_actions":[],"timer":null,"original_title":null,"title_change":null,"created_by":null}]],"tags":[["t1",{"name":"home/garden","created_at":1,"pinned_at":2}]],"paused_by":["e1"]}"#;

/// A notification.
const NOTIFICATION: &str = r#"{"title":"a title","body":"Checked","created_at":1}"#;

/// The settings.
const SETTINGS_TEXT: &str =
    r#"{"time_zone":"Europe/Stockholm","keep_completed":true,"cleanup_after":1}"#;

/// The settings as they were stored before they had the time zone.
const OLD_SETTINGS: &str = r#"{"keep_completed":true,"cleanup_after":1}"#;

/// A tag.
const TAG: &str = r#"{"name":"home/garden","created_at":1,"pinned_at":2}"#;

/// A custom view.
const VIEW: &str = r#"{"name":"a view","mode":"any","start":{"from":"2026-11-01","to":null},"due":{"from":null,"to":"2026-11-30"},"window":["start",7],"tags":["t1"],"created_at":1,"pinned_at":null}"#;

/// An event.
const EVENT: &str = r#"{"name":"an event","start":"2026-11-08","end":"2026-11-09","tags":["t1"],"paused":["k1"],"created_at":1,"pinned_at":2}"#;

/// A task template with every field.
const TASK_TEMPLATE: &str = r#"{"text":"a text #t","description":"a *text*","due":3,"start":1,"remind_at":"08:05","rule":{"kind":"weekly","n":null,"unit":null,"weekday":"135","month":null,"day":null},"subtasks":["one #t","two"],"created_at":1}"#;

/// A task template with only a text.
const SHORT_TASK_TEMPLATE: &str = r#"{"text":"a text","description":null,"due":null,"start":null,"remind_at":null,"rule":null,"subtasks":[],"created_at":1}"#;

/// An event template with a line for every phase and a subtask.
const EVENT_TEMPLATE: &str = r#"{"name":"a plan","length":4,"tags":["t1"],"paused":["k1"],"lines":[{"text":"one #t","days_before":3,"phase":"before","subtask":false},{"text":"sub","days_before":null,"phase":"before","subtask":true},{"text":"two","days_before":0,"phase":"start_day","subtask":false},{"text":"three","days_before":1,"phase":"during","subtask":false},{"text":"four","days_before":365,"phase":"after","subtask":false}],"created_at":1}"#;

/// An event template without a length and lines.
const SHORT_EVENT_TEMPLATE: &str =
    r#"{"name":"a plan","length":null,"tags":["t1"],"paused":[],"lines":[],"created_at":1}"#;

/// The day written as `text`.
fn day(text: &str) -> CalDate {
    parse_date(text).unwrap().unwrap()
}

/// A task as an action creates it.
fn made() -> Task {
    Task {
        title: "made".into(),
        created_at: 1,
        ..Task::default()
    }
}

/// The task of [`task_text`].
fn task() -> Task {
    let action = |kind, text: &str, days| Action {
        kind,
        text: text.into(),
        days,
    };
    Task {
        actions: vec![
            action(ActionKind::CreateTask, "next #t", Some(3)),
            action(ActionKind::ChangeTitle, "a title", None),
        ],
        timer_actions: vec![action(ActionKind::Notify, "", None)],
        timer: Some(Timer {
            minutes: 25,
            ends_at: None,
            ended_at: Some(4),
            failed: Some("task_limit".into()),
        }),
        original_title: Some("first".into()),
        title_change: Some(TitleChange {
            before: "second".into(),
            original_before: Some("first".into()),
            after: "a title".into(),
            undone_with: "p".into(),
        }),
        created_by: Some(CreatedBy {
            undone_with: "p".into(),
            as_created: Box::new(made()),
        }),
        ..old_task()
    }
}

/// The task of [`OLD_TASK`].
fn old_task() -> Task {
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
        ..Task::default()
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

/// A task has its place only when it was moved (TK017); [`task_text`] is one without.
#[test]
fn the_place_of_a_moved_task_is_stored() {
    let moved = Task {
        position: Some(9),
        ..made()
    };
    let text = r#"{"title":"made","description":null,"due":null,"start":null,"remind_at":null,"reminded_for":null,"created_at":1,"position":9,"completed_at":null,"last_completed_at":null,"parent":null,"tags":[],"repeat":null,"phases":{},"actions":[],"timer_actions":[],"timer":null,"original_title":null,"title_change":null,"created_by":null}"#;
    assert_stored_as(&TASKS, moved, text);
}

/// The names of tables, fields and values are part of the data of every instance.
#[test]
fn the_stored_text_never_changes() {
    assert_stored_as(&TASKS, task(), &task_text());
    let tag = Tag {
        name: "home/garden".into(),
        created_at: 1,
        pinned_at: Some(2),
    };
    assert_stored_as(&TAGS, tag.clone(), TAG);
    let deleted = DeletedTask {
        deleted_at: 5,
        tasks: vec![("k1".into(), made())],
        tags: vec![("t1".into(), tag)],
        paused_by: vec!["e1".into()],
        paused_by_templates: Vec::new(),
    };
    assert_stored_as(&DELETED_TASKS, deleted, DELETED);
    let notification = Notification {
        title: "a title".into(),
        body: "Checked".into(),
        created_at: 1,
    };
    assert_stored_as(&NOTIFICATIONS, notification, NOTIFICATION);
    let settings = Settings {
        time_zone: Some("Europe/Stockholm".into()),
        keep_completed: true,
        cleanup_after: Some(1),
    };
    assert_stored_as(&SETTINGS, settings, SETTINGS_TEXT);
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
    let tables = [DELETED_TASKS.name(), NOTIFICATIONS.name(), SETTINGS.name()];
    assert_eq!(tables, ["deleted_tasks", "notifications", "settings"]);
}

/// The templates too: every field, phase and optional value.
#[test]
fn the_stored_text_of_templates_never_changes() {
    let short = TaskTemplate {
        text: "a text".into(),
        description: None,
        due: None,
        start: None,
        remind_at: None,
        rule: None,
        subtasks: Vec::new(),
        created_at: 1,
    };
    assert_stored_as(&TASK_TEMPLATES, short.clone(), SHORT_TASK_TEMPLATE);
    let full = TaskTemplate {
        text: "a text #t".into(),
        description: Some("a *text*".into()),
        due: Some(3),
        start: Some(1),
        remind_at: Some(RemindAt { hour: 8, minute: 5 }),
        rule: Some(rules()[0]),
        subtasks: vec!["one #t".into(), "two".into()],
        ..short
    };
    assert_stored_as(&TASK_TEMPLATES, full, TASK_TEMPLATE);
    let short = EventTemplate {
        name: "a plan".into(),
        length: None,
        tags: vec!["t1".into()],
        paused: Vec::new(),
        lines: Vec::new(),
        created_at: 1,
    };
    assert_stored_as(&EVENT_TEMPLATES, short.clone(), SHORT_EVENT_TEMPLATE);
    let line = |text: &str, days_before, phase, subtask| TemplateLine {
        text: text.into(),
        days_before,
        phase,
        subtask,
    };
    let full = EventTemplate {
        length: Some(4),
        paused: vec!["k1".into()],
        lines: vec![
            line("one #t", Some(3), Phase::Before, false),
            line("sub", None, Phase::Before, true),
            line("two", Some(0), Phase::StartDay, false),
            line("three", Some(1), Phase::During, false),
            line("four", Some(365), Phase::After, false),
        ],
        ..short
    };
    assert_stored_as(&EVENT_TEMPLATES, full, EVENT_TEMPLATE);
    let tables = [TASK_TEMPLATES.name(), EVENT_TEMPLATES.name()];
    assert_eq!(tables, ["task_templates", "event_templates"]);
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
    let words = ActionKind::ALL.map(text);
    let expected = r#""create_task" "change_title" "notify""#;
    assert_eq!(words.join(" "), expected);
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

/// A task that was stored before there were actions is read with none, and settings without
/// fields are the defaults: old completed tasks are removed.
#[test]
fn records_of_older_versions_can_be_read() {
    let mut memory = Memory::default();
    memory.load(TASKS.name(), "id".into(), OLD_TASK.into());
    memory.load(SETTINGS.name(), "settings".into(), "{}".into());
    assert_eq!(memory.get(&TASKS, "id").unwrap(), Some(old_task()));
    let settings = Book::load(&memory).unwrap().settings();
    assert_eq!(
        (settings.keep_completed, settings.cleanup_after),
        (false, None)
    );
    assert_eq!(settings, Book::load(&Memory::default()).unwrap().settings());
    assert_eq!(settings.time_zone, None);
    memory.load(SETTINGS.name(), "settings".into(), OLD_SETTINGS.into());
    let expected = Settings {
        time_zone: None,
        keep_completed: true,
        cleanup_after: Some(1),
    };
    assert_eq!(Book::load(&memory).unwrap().settings(), expected);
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
        assert_refused(&TASKS, OLD_TASK, right, wrong);
    }
    let text = task_text();
    for (right, wrong) in [
        (r#""create_task""#, r#""secret action""#),
        (r#""change_title""#, r#""Change_title""#),
        (r#""notify""#, r#""""#),
        (r#""notify""#, "null"),
        (r#""days":3"#, r#""days":"3""#),
        (r#""minutes":25,"#, ""),
        (r#""minutes":25"#, r#""minutes":99999999999"#),
        (r#""before":"second","#, ""),
        (r#""undone_with":"p","as_created""#, r#""as_created""#),
    ] {
        assert_refused(&TASKS, &text, right, wrong);
    }
    assert_refused(&DELETED_TASKS, DELETED, r#""deleted_at":5,"#, "");
    assert_refused(&DELETED_TASKS, DELETED, r#""title":"made""#, r#""title":7"#);
    assert_refused(&NOTIFICATIONS, NOTIFICATION, r#""Checked""#, "null");
    assert_refused(&SETTINGS, SETTINGS_TEXT, "true", r#""secret""#);
    let days = r#"{"kind":"interval","n":366,"unit":"day","weekday":null,"month":null,"day":null}"#;
    let rule = OLD_TASK.find(r#"{"kind""#).unwrap()..OLD_TASK.find(r#","until""#).unwrap();
    assert_refused(&TASKS, OLD_TASK, &OLD_TASK[rule], days);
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
    for (right, wrong) in [
        (r#""08:05""#, r#""08:06""#),
        (r#""weekly""#, r#""secret rule""#),
        (r#""due":3"#, r#""due":"3""#),
        (r#""text":"a text #t","#, ""),
        (r#"["one #t","two"]"#, r#"[1]"#),
    ] {
        assert_refused(&TASK_TEMPLATES, TASK_TEMPLATE, right, wrong);
    }
    for (right, wrong) in [
        (r#""during""#, r#""secret phase""#),
        (r#""days_before":365"#, r#""days_before":"x""#),
        (r#""name":"a plan","#, ""),
        (r#""paused":["k1"]"#, r#""paused":null"#),
    ] {
        assert_refused(&EVENT_TEMPLATES, EVENT_TEMPLATE, right, wrong);
    }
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
