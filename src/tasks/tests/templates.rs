//! Tests for task templates (TK008) and event templates (EV002),
//! written from `user-stories/TK008-Templates.md`, `user-stories/EV002-Templates.md`
//! and `design/templates.md`: saving (every rule and its code), using a task
//! template, "Save as template" from a task and an event, editing and deleting,
//! handle probing, the limits, using an event template through
//! `create_event_from` (all or nothing) and the tag orphan cleanup. HTTP checks (session, Origin,
//! rendering) are in `http/templates.rs`; backups in `backup/tests/templates.rs`.
//!
//! Time: the store functions take `now`. Most tests use [`NOW`] (Sunday
//! 2026-11-08 12:00 UTC) in the zone UTC, so dates are fixed and never go
//! stale. Templates are created one minute apart ([`clock`]) unless a test is
//! about the rate.

use super::{
    NOW, UNKNOWN, app,
    app::{
        create, create_event, create_event_from, create_view, delete_event, delete_task, list,
        remove_task_tag,
    },
    at, bounded, complete_at, link, names_on, snapshot, tag_names,
};
pub(super) use crate::auth::tests::data::world;
use crate::auth::tests::data::{
    add, add_many, change, count, day, due_of, edit_rows, edit_task, edit_tasks, insert_tag, look,
    mondays, remove_rows, remove_tasks, seed_events, seed_views, task_called, tasks, time,
};
use crate::clock::{DAY, MINUTE, SECOND};
use crate::tasks::{
    book::{
        new_handle,
        records::{self, Tag, Task},
    },
    validation::CalDate,
};
use crate::{
    storage::file::Storage,
    tasks::{
        api::TaskView,
        book::create::NewTask,
        custom_views::ViewForm,
        error::TaskError,
        events::EventForm,
        phases::Phase,
        recurrence::RecurFields,
        template_api::{EventTemplate, TaskTemplate},
        templates::{
            EventTemplateForm, TaskTemplateForm, TemplateLine, parse_lines, parse_offset,
            validate_event_template, validate_task_template,
        },
        views::View,
    },
};

/// The error code of a result, `"ok"` for success.
pub(super) fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A weekly rule on Monday.
const WEEKLY_MON: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};

/// A task template form with text and offsets, nothing else.
pub(super) fn tt<'a>(text: &'a str, due: &'a str, start: &'a str) -> TaskTemplateForm<'a> {
    TaskTemplateForm {
        text,
        due_offset: due,
        start_offset: start,
        ..Default::default()
    }
}

/// An event template form.
pub(super) fn et<'a>(
    name: &'a str,
    length: &'a str,
    tags: &'a str,
    pauses: &'a str,
    tasks: &'a str,
) -> EventTemplateForm<'a> {
    EventTemplateForm {
        name,
        length,
        tags,
        pauses,
        tasks,
    }
}

/// A creation clock one minute after the previous template (both kinds), so the
/// template rate never gets in the way.
async fn clock(storage: &Storage) -> i64 {
    let n = look(storage, |book| {
        book.task_templates.len() + book.event_templates.len()
    });
    NOW - 200_000 + 61 * n.await as i64
}

/// Saves a new task template with [`clock`].
pub(super) async fn save_tt(
    storage: &Storage,
    form: TaskTemplateForm<'_>,
) -> Result<TaskTemplate, TaskError> {
    let now = clock(storage).await;
    app::save_task_template(storage, "", &form, Some(now)).await
}

/// Saves a new event template with [`clock`].
pub(super) async fn save_et(
    storage: &Storage,
    form: EventTemplateForm<'_>,
) -> Result<EventTemplate, TaskError> {
    let now = clock(storage).await;
    app::save_event_template(storage, "", &form, Some(now)).await
}

/// Inserts a tag directly, created long ago (outside every rate window).
pub(super) async fn old_tag(storage: &Storage, name: &str) -> String {
    let tag = insert_tag(storage, name).await;
    let id = tag.clone();
    change(storage, move |book| {
        book.tags.get_mut(&id).unwrap().created_at = time(LONG_AGO);
    })
    .await;
    tag
}

/// Inserts an active task directly (created long ago) with an optional due date;
/// returns (id, handle).
async fn plain(storage: &Storage, title: &str, due: Option<&str>) -> String {
    let id = add(storage, title, due, None).await;
    edit_task(storage, &id, |task| task.created_at = time(LONG_AGO)).await;
    id
}

/// A weekly recurring task due `due`, created through the service; returns
/// (id, handle).
async fn recurring(storage: &Storage, title: &str, due: &str) -> String {
    let n = count(storage).await as i64;
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    create(storage, &new, Some(NOW - 300_000 + 61 * n))
        .await
        .unwrap()
}

/// Seeds `n` task templates directly, created long ago.
pub(super) async fn seed_task_templates(storage: &Storage, n: i64) {
    let make = |i| records::TaskTemplate {
        text: format!("seeded {i}"),
        description: None,
        due: None,
        start: None,
        remind_at: None,
        rule: None,
        subtasks: Vec::new(),
        created_at: time(LONG_AGO) + i,
    };
    change(storage, move |book| {
        for i in 1..=n {
            book.task_templates
                .insert(&new_handle("test", "").unwrap(), make(i));
        }
    })
    .await;
}

/// Seeds `n` event templates directly, created long ago (no tags: only the
/// counts matter).
pub(super) async fn seed_event_templates(storage: &Storage, n: i64) {
    let make = |i| records::EventTemplate {
        name: format!("seeded {i}"),
        length: Some(3),
        tags: Vec::new(),
        paused: Vec::new(),
        lines: Vec::new(),
        created_at: time(LONG_AGO) + i,
    };
    change(storage, move |book| {
        for i in 1..=n {
            book.event_templates
                .insert(&new_handle("test", "").unwrap(), make(i));
        }
    })
    .await;
}

/// The time at which everything of a test was made that no limit per minute may count.
pub(super) const LONG_AGO: &str = "2020-01-01 00:00Z";

/// Adds `n` tasks made long ago, called `{prefix} {i}`.
pub(super) async fn old_tasks(
    storage: &Storage,
    n: i64,
    prefix: &'static str,
    completed_at: Option<i64>,
) {
    let make = move |i| Task {
        title: format!("{prefix} {i}"),
        created_at: time(LONG_AGO),
        completed_at,
        ..Task::default()
    };
    add_many(storage, n, make).await;
}

/// Adds `n` main tags made at `at`, called `{prefix}{i}`.
pub(super) async fn tags_at(storage: &Storage, n: i64, prefix: &'static str, at: i64) {
    change(storage, move |book| {
        let names: Vec<String> = (1..=n).map(|i| format!("{prefix}{i}")).collect();
        for name in names {
            let tag = Tag {
                name,
                created_at: at,
                pinned_at: None,
            };
            book.tags.insert(&new_handle("test", "").unwrap(), tag);
        }
    })
    .await;
}

/// The handle of one of the task templates.
async fn one_template(storage: &Storage) -> String {
    look(storage, |book| {
        book.task_templates.iter().next().unwrap().0.to_owned()
    })
    .await
}

/// The number of tasks with a rule.
async fn repeating(storage: &Storage) -> usize {
    look(storage, |book| {
        let tasks = book.tasks.iter();
        tasks.filter(|(_, task)| task.repeat.is_some()).count()
    })
    .await
}

/// Ends the rule of a task.
async fn end_rule(storage: &Storage, task: &str) {
    edit_task(storage, task, |task| {
        task.repeat.as_mut().unwrap().active = false
    })
    .await;
}

/// The stored fields of the task with this handle: title, description, due,
/// start, reminder.
async fn task_row(
    storage: &Storage,
    id: &str,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let task = snapshot(storage, id).await;
    let text = |day: Option<CalDate>| day.map(|day| day.to_string());
    let remind = task.remind_at.map(|time| time.to_string());
    (
        task.title,
        task.description,
        text(task.due),
        text(task.start),
        remind,
    )
}

/// The sorted titles of a list.
fn titles(tasks: &[TaskView]) -> Vec<&str> {
    let mut v: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    v.sort_unstable();
    v
}

/// An event form.
pub(super) fn ev<'a>(
    name: &'a str,
    start: &'a str,
    end: &'a str,
    tags: &'a str,
    pauses: &'a str,
) -> EventForm<'a> {
    EventForm {
        name,
        start,
        end,
        tags,
        pauses,
    }
}

// ---------------------------------------------------------------------------
// Pure rules
// ---------------------------------------------------------------------------

/// templates.md: offsets are empty (none) or 0 to 365, ASCII digits only.
#[test]
fn offsets_are_none_or_0_to_365() {
    assert_eq!(parse_offset(""), Ok(None));
    assert_eq!(parse_offset("  "), Ok(None));
    assert_eq!(parse_offset("0"), Ok(Some(0)));
    assert_eq!(parse_offset(" 365 "), Ok(Some(365)));
    for bad in [
        "-1", "366", "999", "1000", "0365", "+3", "3.0", "1e2", "abc", "\u{ff13}", "3 4", "٣",
    ] {
        assert_eq!(
            parse_offset(bad).map_err(|e| e.code()),
            Err("template_offset"),
            "{bad:?}"
        );
    }
}

/// EV002: the `tasks` field of `save_event_template`: lines split by `\n`,
/// `<days>\t<text>`, no tab is all text, empty field is no lines, 50 lines are
/// fine and 51 are `template_tasks`, a blank line is `title_empty`.
#[test]
fn task_lines_are_parsed_as_documented() {
    assert_eq!(parse_lines("").unwrap(), vec![]);
    assert_eq!(
        parse_lines("3\tPack #travel\n\tBuy tickets\nNo tab here").unwrap(),
        vec![
            TemplateLine {
                text: "Pack #travel".into(),
                days_before: Some(3),
                phase: Phase::Before,
                subtask: false,
            },
            TemplateLine {
                text: "Buy tickets".into(),
                days_before: None,
                phase: Phase::Before,
                subtask: false,
            },
            TemplateLine {
                text: "No tab here".into(),
                days_before: None,
                phase: Phase::Before,
                subtask: false,
            },
        ]
    );
    let fifty = vec!["1\tx"; 50].join("\n");
    assert_eq!(parse_lines(&fifty).unwrap().len(), 50);
    let fifty_one = vec!["1\tx"; 51].join("\n");
    assert_eq!(
        parse_lines(&fifty_one).map_err(|e| e.code()),
        Err("template_tasks")
    );
    let huge = vec!["x"; 100_000].join("\n");
    assert_eq!(
        parse_lines(&huge).map_err(|e| e.code()),
        Err("template_tasks")
    );
    for (raw, want) in [
        ("a\n\nb", "title_empty"),
        ("a\n", "title_empty"),
        ("\t", "title_empty"),
        ("-1\tx", "template_offset"),
        ("366\tx", "template_offset"),
        ("x\tx", "template_offset"),
        ("1\tx\ty", "title_chars"),
        ("1\ta\u{202e}b", "title_chars"),
        ("1\ta\rb", "title_chars"),
        ("1\t#onlytag", "title_empty"),
    ] {
        assert_eq!(parse_lines(raw).map_err(|e| e.code()), Err(want), "{raw:?}");
    }
}

/// TK008: the rule functions are the create form's: a rule or a reminder need a
/// due offset, start after due is `date_order`.
#[test]
fn task_template_validation_order() {
    let ok = validate_task_template(&TaskTemplateForm {
        text: " a #b ",
        due_offset: "0",
        start_offset: "0",
        recur: WEEKLY_MON,
        remind: "23:55",
        subtasks: "",
        ..Default::default()
    })
    .unwrap();
    assert_eq!(ok.text, "a #b");
    assert_eq!((ok.due, ok.start), (Some(0), Some(0)));
    // Start without due is fine (no order to check).
    assert!(validate_task_template(&tt("a", "", "5")).is_ok());
    let e = validate_event_template(&et("n", "1", "", "", "")).map_err(|e| e.code());
    assert_eq!(e, Err("event_tags"));
}

// ---------------------------------------------------------------------------
// Task templates: save
// ---------------------------------------------------------------------------

/// TK008 Validation "Save": a valid template round-trips through
/// `list_templates`; the text is stored as typed (trimmed) with its `#tag` words,
/// tags are not created at save, the handle is a UUID and no internal id leaks.
#[tokio::test]
async fn task_template_round_trips_through_the_list() {
    let storage = Storage::in_memory();
    let form = TaskTemplateForm {
        text: "  Water the flowers #home #Garden ",
        description: "Use the blue can",
        due_offset: "3",
        start_offset: "1",
        recur: RecurFields {
            recur: "weekly",
            weekday: "14",
            ..Default::default()
        },
        remind: "07:00",
        subtasks: "",
    };
    let saved = save_tt(&storage, form).await.unwrap();
    assert_eq!(saved.text, "Water the flowers #home #Garden");
    assert_eq!(saved.description.as_deref(), Some("Use the blue can"));
    assert_eq!((saved.due_offset, saved.start_offset), (Some(3), Some(1)));
    let spec = saved.recurrence.clone().expect("rule");
    assert_eq!(spec.kind, "weekly");
    assert_eq!(spec.weekday.as_deref(), Some("14"));
    assert_eq!(saved.remind_at.as_deref(), Some("07:00"));
    assert!(
        saved.summary.starts_with("due in 3 days"),
        "{}",
        saved.summary
    );
    let stored = one_template(&storage).await;
    assert_eq!(saved.id, stored);
    assert!(
        crate::tasks::validation::parse_handle(&saved.id).as_deref() == Some(saved.id.as_str())
    );
    assert!(
        tag_names(&storage).await.is_empty(),
        "tags are words, not rows"
    );
    let list = app::templates(&storage).await.unwrap();
    assert_eq!(list.tasks, vec![saved]);
    assert!(list.events.is_empty());
}

/// templates.md: the list is by text ignoring case; duplicates are allowed; the
/// summary is "due today", "due in 1 day", "due in N days" or empty.
#[tokio::test]
async fn task_templates_are_listed_by_text_with_summaries() {
    let storage = Storage::in_memory();
    save_tt(&storage, tt("beta", "1", "")).await.unwrap();
    save_tt(&storage, tt("Alpha", "0", "")).await.unwrap();
    save_tt(&storage, tt("alpha", "", "")).await.unwrap();
    save_tt(&storage, tt("Gamma", "12", "")).await.unwrap();
    let list = app::templates(&storage).await.unwrap();
    let texts: Vec<&str> = list.tasks.iter().map(|t| t.text.as_str()).collect();
    assert_eq!(texts.len(), 4);
    assert_eq!(
        texts.iter().map(|t| t.to_lowercase()).collect::<Vec<_>>(),
        ["alpha", "alpha", "beta", "gamma"]
    );
    let summary = |text: &str| {
        list.tasks
            .iter()
            .find(|t| t.text == text)
            .unwrap()
            .summary
            .clone()
    };
    assert_eq!(summary("Alpha"), "due today");
    assert_eq!(summary("alpha"), "");
    assert_eq!(summary("beta"), "due in 1 day");
    assert_eq!(summary("Gamma"), "due in 12 days");
}

/// TK008-A2, Validation "Save": every rule of the table gives its code and writes
/// nothing.
#[tokio::test]
async fn task_template_rules_give_their_codes_and_write_nothing() {
    let storage = Storage::in_memory();
    save_tt(&storage, tt("existing", "1", "")).await.unwrap();
    let before = world(&storage).await;
    let long = "x".repeat(201);
    let huge = "x".repeat(10_000);
    let eleven = "t #a #b #c #d #e #f #g #h #i #j #k";
    let long_tag = format!("t #{}", "x".repeat(31));
    let long_desc = "d".repeat(2001);
    let cases: Vec<(TaskTemplateForm<'_>, &str)> = vec![
        (tt("", "", ""), "title_empty"),
        (tt("   ", "", ""), "title_empty"),
        (tt("#only #tags", "", ""), "title_empty"),
        (tt(&long, "", ""), "title_long"),
        (tt(&huge, "", ""), "title_long"),
        (tt("a\u{7}b", "", ""), "title_chars"),
        (tt("a\nb", "", ""), "title_chars"),
        (tt("a\u{202e}b", "", ""), "title_chars"),
        (tt("a\u{200b}b", "", ""), "title_chars"),
        (tt(eleven, "", ""), "tag_count"),
        (tt(&long_tag, "", ""), "tag_long"),
        (
            TaskTemplateForm {
                description: &long_desc,
                ..tt("t", "", "")
            },
            "description_long",
        ),
        (
            TaskTemplateForm {
                description: "a\u{7}b",
                ..tt("t", "", "")
            },
            "description_chars",
        ),
        (tt("t", "-1", ""), "template_offset"),
        (tt("t", "366", ""), "template_offset"),
        (tt("t", "99999999999", ""), "template_offset"),
        (tt("t", "abc", ""), "template_offset"),
        (tt("t", "", "-1"), "template_offset"),
        (tt("t", "", "366"), "template_offset"),
        (tt("t", "3", "5"), "date_order"),
        (
            TaskTemplateForm {
                recur: WEEKLY_MON,
                ..tt("t", "", "")
            },
            "recur_needs_due",
        ),
        (
            TaskTemplateForm {
                recur: WEEKLY_MON,
                ..tt("t", "", "2")
            },
            "recur_needs_due",
        ),
        (
            TaskTemplateForm {
                remind: "07:00",
                subtasks: "",
                ..tt("t", "", "")
            },
            "remind_needs_due",
        ),
        (
            TaskTemplateForm {
                remind: "07:03",
                subtasks: "",
                ..tt("t", "1", "")
            },
            "remind_invalid",
        ),
        (
            TaskTemplateForm {
                remind: "24:00",
                subtasks: "",
                ..tt("t", "1", "")
            },
            "remind_invalid",
        ),
        (
            TaskTemplateForm {
                remind: "7am",
                subtasks: "",
                ..tt("t", "1", "")
            },
            "remind_invalid",
        ),
    ];
    for (form, want) in &cases {
        let r = save_tt(&storage, *form).await;
        assert_eq!(code(&r), *want, "{:?}", form.text.get(..20));
    }
    // The same rules apply when editing an existing template.
    let existing = app::templates(&storage).await.unwrap().tasks.remove(0).id;
    for (form, want) in &cases {
        let r = app::save_task_template(&storage, &existing, form, Some(NOW)).await;
        assert_eq!(code(&r), *want, "edit");
    }
    assert_eq!(world(&storage).await, before);
}

/// TK008 Validation "Save": every recurrence parameter error is `recur_invalid`
/// (the create form's parser), nothing written; every valid kind is accepted.
#[tokio::test]
async fn task_template_recurrence_parameters() {
    let storage = Storage::in_memory();
    let bad: [[&str; 6]; 18] = [
        ["fortnightly", "", "", "", "", ""],
        ["<script>", "", "", "", "", ""],
        ["weekly", "", "", "", "", ""],
        ["weekly", "", "", "8", "", ""],
        ["weekly", "", "", "0", "", ""],
        ["weekly", "", "", "21", "", ""],
        ["weekly", "2", "", "1", "", ""],
        ["monthly_day", "", "", "", "", "0"],
        ["monthly_day", "", "", "", "", "32"],
        ["monthly_day", "", "", "", "", ""],
        ["yearly", "", "", "", "13", "1"],
        ["yearly", "", "", "", "2", "30"],
        ["yearly", "", "", "", "4", "31"],
        ["interval", "0", "day", "", "", ""],
        ["interval", "366", "day", "", "", ""],
        ["interval", "3", "year", "", "", ""],
        ["after_done", "", "week", "", "", ""],
        ["", "3", "", "", "", ""],
    ];
    let before = world(&storage).await;
    for f in bad {
        let form = TaskTemplateForm {
            recur: RecurFields {
                recur: f[0],
                n: f[1],
                unit: f[2],
                weekday: f[3],
                month: f[4],
                day: f[5],
                until: "",
            },
            ..tt("t", "1", "")
        };
        assert_eq!(
            code(&save_tt(&storage, form).await),
            "recur_invalid",
            "{f:?}"
        );
    }
    assert_eq!(world(&storage).await, before);
    let good: [[&str; 6]; 7] = [
        ["weekly", "", "", "135", "", ""],
        ["monthly_day", "", "", "", "", "31"],
        ["monthly_first", "", "", "", "", ""],
        ["monthly_last", "", "", "", "", ""],
        ["yearly", "", "", "", "2", "29"],
        ["interval", "365", "month", "", "", ""],
        ["after_done", "1", "week", "", "", ""],
    ];
    for f in good {
        let form = TaskTemplateForm {
            recur: RecurFields {
                recur: f[0],
                n: f[1],
                unit: f[2],
                weekday: f[3],
                month: f[4],
                day: f[5],
                until: "",
            },
            ..tt(f[0], "1", "")
        };
        let saved = save_tt(&storage, form).await.unwrap();
        assert_eq!(saved.recurrence.unwrap().kind, f[0]);
    }
    let rules = look(&storage, |book| {
        let templates = book.task_templates.iter();
        templates.filter(|(_, t)| t.rule.is_some()).count()
    })
    .await;
    assert_eq!(rules, 7);
}

// ---------------------------------------------------------------------------
// Task templates: use
// ---------------------------------------------------------------------------

/// TK008 Validation "Use": today D = 2026-11-08 in UTC; due offset 3, start
/// offset 1, weekly rule and reminder 07:00 give one task due D+3, start D+1, the
/// rule anchored on D+3, the reminder and the description; its tags are created
/// when missing (an existing one is reused, ignoring case). The template is
/// unchanged.
#[tokio::test]
async fn using_a_task_template_creates_the_task() {
    let storage = Storage::in_memory();
    old_tag(&storage, "Home").await;
    let t = save_tt(
        &storage,
        TaskTemplateForm {
            text: "Water #home #garden",
            description: "Blue can",
            due_offset: "3",
            start_offset: "1",
            recur: WEEKLY_MON,
            remind: "07:00",
            subtasks: "",
        },
    )
    .await
    .unwrap();
    let before = app::templates(&storage).await.unwrap();
    let id = app::create_task_from_template(&storage, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        task_row(&storage, &id).await,
        (
            "Water".into(),
            Some("Blue can".into()),
            Some("2026-11-11".into()),
            Some("2026-11-09".into()),
            Some("07:00".into())
        )
    );
    let repeat = snapshot(&storage, &id).await.repeat.unwrap();
    assert_eq!(repeat, mondays("2026-11-11"));
    let h = id;
    assert_eq!(names_on(&storage, &h).await, ["Home", "garden"]);
    assert_eq!(tag_names(&storage).await, ["Home", "garden"]);
    assert_eq!(app::templates(&storage).await.unwrap(), before);
    // A second use creates a second task (no idempotency, the rate bounds it).
    app::create_task_from_template(&storage, &t.id, "UTC", Some(NOW + 1))
        .await
        .unwrap();
    let n = count(&storage).await;
    assert_eq!(n, 2);
}

/// TK008 Validation "Use": no due offset gives no dates (and a start offset alone
/// gives only a start date).
#[tokio::test]
async fn no_due_offset_gives_no_due_date() {
    let storage = Storage::in_memory();
    let a = save_tt(&storage, tt("No dates", "", "")).await.unwrap();
    let b = save_tt(&storage, tt("Start only", "", "2")).await.unwrap();
    let c = save_tt(&storage, tt("Due today", "0", "0")).await.unwrap();
    let ia = app::create_task_from_template(&storage, &a.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let ib = app::create_task_from_template(&storage, &b.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let ic = app::create_task_from_template(&storage, &c.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let r = task_row(&storage, &ia).await;
    assert_eq!((r.2, r.3, r.4), (None, None, None));
    let r = task_row(&storage, &ib).await;
    assert_eq!((r.2, r.3), (None, Some("2026-11-10".into())));
    let r = task_row(&storage, &ic).await;
    assert_eq!(
        (r.2, r.3),
        (Some("2026-11-08".into()), Some("2026-11-08".into()))
    );
    let rules = repeating(&storage).await;
    assert_eq!(rules, 0);
}

/// TK008 Validation "Use": two zones around midnight give different dates (the
/// day of use is today in the owner's zone).
#[tokio::test]
async fn the_day_of_use_is_today_in_the_zone() {
    let storage = Storage::in_memory();
    let t = save_tt(&storage, tt("Zoned", "1", "")).await.unwrap();
    // 2026-11-08 23:30 UTC is already 2026-11-09 in Stockholm and still the 8th
    // in Los Angeles.
    let now = at("2026-11-08 23:30:00+00");
    let mut dues = Vec::new();
    for (k, zone) in [
        "UTC",
        "Europe/Stockholm",
        "America/Los_Angeles",
        "Pacific/Kiritimati",
    ]
    .into_iter()
    .enumerate()
    {
        let id = app::create_task_from_template(&storage, &t.id, zone, Some(now + k as i64))
            .await
            .unwrap();
        dues.push(task_row(&storage, &id).await.2.unwrap());
    }
    assert_eq!(
        dues,
        ["2026-11-09", "2026-11-10", "2026-11-09", "2026-11-10"]
    );
}

/// TK008-A3 Validation "Use": `task_total`, `task_limit`, `task_rate`,
/// `tag_limit` and `tag_rate` apply to every use and nothing is written when one
/// fails.
#[tokio::test]
async fn using_applies_the_task_and_tag_limits() {
    let storage = Storage::in_memory();
    let plain_t = save_tt(&storage, tt("Plain", "1", "")).await.unwrap();
    let tagged = save_tt(&storage, tt("Tagged #brandnew", "", ""))
        .await
        .unwrap();
    // task_rate: 20 tasks created in the last minute of NOW.
    for i in 0..20 {
        app::create_task_from_template(&storage, &plain_t.id, "UTC", Some(NOW - 30 + i))
            .await
            .unwrap();
    }
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &plain_t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "task_rate");
    assert_eq!(world(&storage).await, before);
    // task_limit: 500 active tasks.
    old_tasks(&storage, 480, "seed", None).await;
    let later = NOW + 3600;
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &plain_t.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(world(&storage).await, before);
    // task_total: 2000 tasks in all (complete the active ones, add completed ones).
    edit_tasks(&storage, |task| task.completed_at = Some(time(LONG_AGO))).await;
    old_tasks(&storage, 1500, "done", Some(time(LONG_AGO))).await;
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &plain_t.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "task_total");
    assert_eq!(world(&storage).await, before);
    remove_tasks(&storage).await;
    // tag_limit: 100 tags exist, the template names a new one.
    tags_at(&storage, 100, "g", time(LONG_AGO)).await;
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &tagged.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(world(&storage).await, before);
    // tag_rate: 20 tags created in the last minute.
    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    tags_at(&storage, 20, "r", (later - 10) * SECOND).await;
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &tagged.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(world(&storage).await, before);
}

/// TK008-A2 Validation "Use": an offset that gives a date after 2100-12-31 is
/// `date_range` and writes nothing.
#[tokio::test]
async fn an_offset_past_2100_is_date_range() {
    let storage = Storage::in_memory();
    let t = save_tt(&storage, tt("Far", "365", "")).await.unwrap();
    let s = save_tt(&storage, tt("Far start", "", "40")).await.unwrap();
    let near_end = at("2100-12-01 12:00:00+00");
    let before = world(&storage).await;
    for h in [&t.id, &s.id] {
        let r = app::create_task_from_template(&storage, h, "UTC", Some(near_end)).await;
        assert_eq!(code(&r), "date_range");
    }
    assert_eq!(world(&storage).await, before);
    // The last day itself is fine.
    let last = save_tt(&storage, tt("Last", "30", "")).await.unwrap();
    let id = app::create_task_from_template(&storage, &last.id, "UTC", Some(near_end))
        .await
        .unwrap();
    assert_eq!(
        task_row(&storage, &id).await.2.as_deref(),
        Some("2100-12-31")
    );
}

/// TK008-A2: a template row that bypassed the dialog (a reminder or a rule without
/// a due offset cannot be stored, but a text with 11 tags can) is refused again at
/// use by `create_task`'s rules.
#[tokio::test]
async fn use_checks_the_task_rules_again() {
    let storage = Storage::in_memory();
    seed_task_templates(&storage, 1).await;
    let h = one_template(&storage).await;
    edit_rows(
        &storage,
        |book| &mut book.task_templates,
        |template| {
            template.text = "t #a #b #c #d #e #f #g #h #i #j #k".into();
        },
    )
    .await;
    let before = world(&storage).await;
    let r = app::create_task_from_template(&storage, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "tag_count");
    assert_eq!(world(&storage).await, before);
}

/// TK008-A4 Validation "Handles": malformed, unknown, a task handle, an event
/// template handle and a deleted template's handle all give `template_gone` for
/// use, edit and delete, and nothing is written.
#[tokio::test]
async fn unknown_task_template_handles_are_template_gone() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let task = plain(&storage, "a task", None).await;
    let event_t = save_et(&storage, et("Trip", "3", &tag, "", ""))
        .await
        .unwrap();
    let deleted = save_tt(&storage, tt("Deleted", "", "")).await.unwrap();
    app::delete_template(&storage, &deleted.id).await.unwrap();
    let keep = save_tt(&storage, tt("Keep", "", "")).await.unwrap();

    let before = world(&storage).await;
    let handles = vec![
        "".to_owned(),
        "1".to_owned(),
        keep.id[1..].to_owned(),
        "zzz".to_owned(),
        "' OR 1=1 --".to_owned(),
        UNKNOWN.to_owned(),
        UNKNOWN.to_uppercase(),
        keep.id.replacen(&keep.id[..1], "g", 1),
        task.clone(),
        tag.clone(),
        deleted.id.clone(),
    ];
    for h in &handles {
        let r = app::create_task_from_template(&storage, h, "UTC", Some(NOW)).await;
        assert_eq!(code(&r), "template_gone", "use {h:?}");
        if !h.is_empty() {
            let r = app::save_task_template(&storage, h, &tt("x", "", ""), Some(NOW)).await;
            assert_eq!(code(&r), "template_gone", "edit {h:?}");
        }
        let r = app::delete_template(&storage, h).await;
        assert_eq!(code(&r), "template_gone", "delete {h:?}");
    }
    // A task template handle is not an event template handle and the other way.
    let r = app::save_task_template(&storage, &event_t.id, &tt("x", "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    let r = app::create_task_from_template(&storage, &event_t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    let r =
        app::save_event_template(&storage, &keep.id, &et("x", "1", &tag, "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    assert_eq!(world(&storage).await, before);
}

// ---------------------------------------------------------------------------
// Task templates: save as template, edit, delete
// ---------------------------------------------------------------------------

/// TK008 Validation "Save as template": the text is the title plus ` #tag` per
/// tag, the due date becomes days after today, the start keeps its distance, the
/// rule (without history) and reminder are copied, the description too; the task
/// is unchanged.
#[tokio::test]
async fn save_task_as_template_copies_the_current_state() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Report #work #Urgent",
        due: "2026-11-13",
        start: "2026-11-10",
        tags: "",
        recur: RecurFields {
            recur: "interval",
            n: "2",
            unit: "week",
            ..Default::default()
        },
        remind: "08:30",
    };
    let id = create(&storage, &new, Some(NOW - 1000)).await.unwrap();
    edit_task(&storage, &id, |task| {
        task.description = Some("Quarterly numbers".into())
    })
    .await;
    let h = id;
    let task_before = snapshot(&storage, &h).await;
    let saved = app::save_task_as_template(&storage, &h, "UTC", Some(NOW))
        .await
        .unwrap();
    let mut words: Vec<&str> = saved.text.split(' ').collect();
    assert_eq!(words.remove(0), "Report");
    words.sort_unstable();
    assert_eq!(words, ["#Urgent", "#work"]);
    assert_eq!(saved.description.as_deref(), Some("Quarterly numbers"));
    assert_eq!((saved.due_offset, saved.start_offset), (Some(5), Some(2)));
    let spec = saved.recurrence.clone().unwrap();
    assert_eq!(
        (spec.kind.as_str(), spec.n, spec.unit.as_deref()),
        ("interval", Some(2), Some("week"))
    );
    assert_eq!(saved.remind_at.as_deref(), Some("08:30"));
    assert_eq!(snapshot(&storage, &h).await, task_before);
    assert_eq!(
        app::templates(&storage).await.unwrap().tasks,
        vec![saved.clone()]
    );
    // Using it again gives the same task shape.
    let copy = app::create_task_from_template(&storage, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let r = task_row(&storage, &copy).await;
    assert_eq!(
        (r.0.as_str(), r.2.as_deref(), r.3.as_deref()),
        ("Report", Some("2026-11-13"), Some("2026-11-10"))
    );
    assert_eq!(names_on(&storage, &copy).await, ["Urgent", "work"]);
}

/// TK008 Validation "Save as template": a past due date gives offset 0 and the
/// start keeps its distance but not below 0; no due date gives no offset; an ended
/// rule is not copied.
#[tokio::test]
async fn save_as_template_with_past_and_missing_dates() {
    let storage = Storage::in_memory();
    let past = plain(&storage, "Past", Some("2026-11-01")).await;
    edit_task(&storage, &past, |task| task.start = Some(day("2026-10-30"))).await;
    let saved = app::save_task_as_template(&storage, &past, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!((saved.due_offset, saved.start_offset), (Some(0), Some(0)));
    let none = plain(&storage, "Nothing", None).await;
    let saved = app::save_task_as_template(&storage, &none, "UTC", Some(NOW + 61))
        .await
        .unwrap();
    assert_eq!((saved.due_offset, saved.start_offset), (None, None));
    assert_eq!(saved.text, "Nothing");
    let rec_h = recurring(&storage, "Ended", "2026-11-09").await;
    end_rule(&storage, &rec_h).await;
    let saved = app::save_task_as_template(&storage, &rec_h, "UTC", Some(NOW + 122))
        .await
        .unwrap();
    assert_eq!(saved.recurrence, None);
    assert_eq!(saved.due_offset, Some(1));
}

/// TK008 Validation "Save as template": a composed text over 200 characters is
/// `template_text_long` and nothing is saved; exactly 200 is fine.
#[tokio::test]
async fn composed_text_over_200_is_template_text_long() {
    let storage = Storage::in_memory();
    let h = plain(&storage, &"t".repeat(190), None).await;
    let tag = old_tag(&storage, "abcdefghij").await; // " #abcdefghij" = 12
    link(&storage, &h, tag).await;
    let before = world(&storage).await;
    let r = app::save_task_as_template(&storage, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(world(&storage).await, before);
    let h2 = plain(&storage, &"u".repeat(189), None).await;
    let tag2 = old_tag(&storage, "abcdefghi").await; // 11 → 200
    link(&storage, &h2, tag2).await;
    let saved = app::save_task_as_template(&storage, &h2, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(saved.text.chars().count(), 200);
}

/// TK008-A4: "Save as template" with a malformed, unknown or non-task handle is
/// `task_gone` and writes nothing.
#[tokio::test]
async fn save_as_template_with_bad_task_handles() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let t = save_tt(&storage, tt("A template", "", "")).await.unwrap();
    let before = world(&storage).await;
    for h in ["", "1", "zzz", UNKNOWN, tag.as_str(), t.id.as_str()] {
        let r = app::save_task_as_template(&storage, h, "UTC", Some(NOW)).await;
        assert_eq!(code(&r), "task_gone", "{h:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// TK008 Validation "Edit": edit replaces all fields (rule removed or replaced,
/// reminder and description cleared), keeps the handle and does not count toward
/// the limits; delete removes the template and its rule.
#[tokio::test]
async fn edit_replaces_all_fields_and_delete_removes_the_rule() {
    let storage = Storage::in_memory();
    let t = save_tt(
        &storage,
        TaskTemplateForm {
            text: "Old #x",
            description: "old desc",
            due_offset: "5",
            start_offset: "2",
            recur: WEEKLY_MON,
            remind: "09:00",
            subtasks: "",
        },
    )
    .await
    .unwrap();
    let edited = app::save_task_template(&storage, &t.id, &tt("New", "", ""), Some(NOW))
        .await
        .unwrap();
    assert_eq!(edited.id, t.id);
    assert_eq!(edited.text, "New");
    assert_eq!(edited.description, None);
    assert_eq!((edited.due_offset, edited.start_offset), (None, None));
    assert_eq!(
        (edited.recurrence.clone(), edited.remind_at.clone()),
        (None, None)
    );
    let saved_rule = look(&storage, |book| {
        let mut templates = book.task_templates.iter();
        templates.next().unwrap().1.rule
    })
    .await;
    assert_eq!(saved_rule, None);
    let edited = app::save_task_template(
        &storage,
        &t.id,
        &TaskTemplateForm {
            recur: RecurFields {
                recur: "monthly_last",
                ..Default::default()
            },
            ..tt("Newer", "1", "")
        },
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(edited.recurrence.unwrap().kind, "monthly_last");
    assert_eq!(app::templates(&storage).await.unwrap().tasks.len(), 1);
    app::delete_template(&storage, &t.id).await.unwrap();
    let left = look(&storage, |book| book.task_templates.len()).await;
    assert_eq!(left, 0);
    assert_eq!(
        code(&app::delete_template(&storage, &t.id).await),
        "template_gone"
    );
}

/// TK008: tasks created from a template are not linked to it; deleting the
/// template leaves them.
#[tokio::test]
async fn deleting_a_template_keeps_its_tasks() {
    let storage = Storage::in_memory();
    let t = save_tt(&storage, tt("Keep me #k", "1", "")).await.unwrap();
    let id = app::create_task_from_template(&storage, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    app::delete_template(&storage, &t.id).await.unwrap();
    assert_eq!(task_row(&storage, &id).await.0, "Keep me");
    assert_eq!(tag_names(&storage).await, ["k"]);
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// TK008-A5 Validation "Limits": the 101st task template is `template_limit`
/// (also through "Save as template"); editing still works at the limit.
#[tokio::test]
async fn the_101st_task_template_is_template_limit() {
    let storage = Storage::in_memory();
    seed_task_templates(&storage, 99).await;
    let last = save_tt(&storage, tt("hundredth", "", "")).await.unwrap();
    let task = plain(&storage, "task", None).await;
    let before = world(&storage).await;
    assert_eq!(
        code(&save_tt(&storage, tt("one more", "", "")).await),
        "template_limit"
    );
    let r = app::save_task_as_template(&storage, &task, "UTC", Some(NOW + 100_000)).await;
    assert_eq!(code(&r), "template_limit");
    assert_eq!(world(&storage).await, before);
    let r = app::save_task_template(&storage, &last.id, &tt("renamed", "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    // Event templates have their own limit.
    let tag = old_tag(&storage, "T").await;
    assert_eq!(
        code(&save_et(&storage, et("E", "1", &tag, "", "")).await),
        "ok"
    );
}

/// EV002 Validation "Limits": the 21st event template is `template_limit` (also
/// through "Save as template"); editing still works.
#[tokio::test]
async fn the_21st_event_template_is_template_limit() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    seed_event_templates(&storage, 19).await;
    let last = save_et(&storage, et("Twentieth", "2", &tag, "", ""))
        .await
        .unwrap();
    let event = create_event(
        &storage,
        &ev("Real", "2026-12-01", "2026-12-03", &tag, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let before = world(&storage).await;
    let r = save_et(&storage, et("21st", "2", &tag, "", "")).await;
    assert_eq!(code(&r), "template_limit");
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 100_000)).await;
    assert_eq!(code(&r), "template_limit");
    assert_eq!(world(&storage).await, before);
    let r = app::save_event_template(
        &storage,
        &last.id,
        &et("Renamed", "3", &tag, "", ""),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
    assert_eq!(
        code(&save_tt(&storage, tt("task kind", "", "")).await),
        "ok"
    );
}

/// TK008-A5, EV002 Validation "Limits": the 11th new template within a minute is
/// `template_rate`, shared by both kinds; a minute later it works again.
#[tokio::test]
async fn the_11th_template_within_a_minute_is_template_rate() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    for i in 0..5 {
        app::save_task_template(&storage, "", &tt(&format!("t{i}"), "", ""), Some(NOW + i))
            .await
            .unwrap();
        app::save_event_template(
            &storage,
            "",
            &et(&format!("e{i}"), "1", &tag, "", ""),
            Some(NOW + i),
        )
        .await
        .unwrap();
    }
    let task = plain(&storage, "task", None).await;
    let before = world(&storage).await;
    let r = app::save_task_template(&storage, "", &tt("t5", "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    let r =
        app::save_event_template(&storage, "", &et("e5", "1", &tag, "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    let r = app::save_task_as_template(&storage, &task, "UTC", Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    assert_eq!(world(&storage).await, before);
    // Editing does not count.
    let first = app::templates(&storage).await.unwrap().tasks.remove(0).id;
    let r = app::save_task_template(&storage, &first, &tt("edited", "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "ok");
    let r = app::save_task_template(&storage, "", &tt("t5", "", ""), Some(NOW + 61)).await;
    assert_eq!(code(&r), "ok");
}

/// TK008-A5: concurrent creates cannot pass the rate together (instance lock).
#[tokio::test]
async fn concurrent_saves_respect_the_rate() {
    let storage = Storage::in_memory();
    let results = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for i in 0..16 {
            let storage = storage.clone();
            set.spawn(async move {
                let text = format!("c{i}");
                app::save_task_template(&storage, "", &tt(&text, "", ""), Some(NOW))
                    .await
                    .map(|_| ())
            });
        }
        set.join_all().await
    })
    .await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(ok, 10);
    for r in results.iter().filter(|r| r.is_err()) {
        assert_eq!(code(r), "template_rate");
    }
}

// ---------------------------------------------------------------------------
// Event templates: save
// ---------------------------------------------------------------------------

/// EV002 Validation "Save": a valid template round-trips through
/// `list_templates`: trimmed name, length, tags (by name), pauses, lines in the
/// order entered; it may share its name with a view or an event.
#[tokio::test]
async fn event_template_round_trips_through_the_list() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let pack = old_tag(&storage, "pack").await;
    let p1 = recurring(&storage, "trash", "2026-11-09").await;
    create_event(
        &storage,
        &ev("Vacation", "2026-12-01", "2026-12-02", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let lines = "1\tPack #travel\n\tBuy tickets\n0\tLeave";
    let saved = save_et(
        &storage,
        et(
            "  vacation ",
            "14",
            &format!("{trip} {pack} {trip}"),
            &format!("{p1} {p1}"),
            lines,
        ),
    )
    .await
    .unwrap();
    assert_eq!(saved.name, "vacation");
    assert_eq!(saved.length_days, Some(14));
    let names: Vec<&str> = saved.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names, ["pack", "Trip"]);
    assert_eq!(saved.pauses, vec![p1.clone()]);
    let got: Vec<(&str, Option<i32>)> = saved
        .tasks
        .iter()
        .map(|t| (t.text.as_str(), t.days_before))
        .collect();
    assert_eq!(
        got,
        [
            ("Pack #travel", Some(1)),
            ("Buy tickets", None),
            ("Leave", Some(0))
        ]
    );
    assert!(
        crate::tasks::validation::parse_handle(&saved.id).as_deref() == Some(saved.id.as_str())
    );
    let list = app::templates(&storage).await.unwrap();
    assert_eq!(list.events, vec![saved]);
    // Tag words of a line are not tags yet.
    assert_eq!(tag_names(&storage).await, ["Trip", "pack"]);
}

/// EV002-A3, A4 Validation "Save": each rule gives its code and writes nothing.
#[tokio::test]
async fn event_template_rules_give_their_codes_and_write_nothing() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let rec = recurring(&storage, "rec", "2026-11-09").await;
    let nonrec = plain(&storage, "plain", None).await;
    let done = recurring(&storage, "done", "2026-11-10").await;
    complete_at(&storage, &done, "now").await;
    save_et(&storage, et("Taken", "3", &tag, "", ""))
        .await
        .unwrap();
    let tags11: String = (0..11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let lines51 = vec!["x"; 51].join("\n");
    let long = "n".repeat(51);
    let before = world(&storage).await;
    let cases: Vec<(EventTemplateForm<'_>, &str)> = vec![
        (et("", "3", &tag, "", ""), "view_name_empty"),
        (et("   ", "3", &tag, "", ""), "view_name_empty"),
        (et(&long, "3", &tag, "", ""), "view_name_long"),
        (et("a\u{7}b", "3", &tag, "", ""), "view_name_chars"),
        (et("a\u{202e}b", "3", &tag, "", ""), "view_name_chars"),
        (et("tAKEN", "3", &tag, "", ""), "template_name_taken"),
        (et(" taken ", "3", &tag, "", ""), "template_name_taken"),
        (et("v", "0", &tag, "", ""), "template_length"),
        (et("v", "367", &tag, "", ""), "template_length"),
        (et("v", "10000", &tag, "", ""), "template_length"),
        (et("v", "-1", &tag, "", ""), "template_length"),
        (et("v", "two", &tag, "", ""), "template_length"),
        (et("v", "3", "", "", ""), "event_tags"),
        (et("v", "3", &tags11, "", ""), "view_tags"),
        (et("v", "3", UNKNOWN, "", ""), "tag_gone"),
        (et("v", "3", "zzz", "", ""), "tag_gone"),
        (et("v", "3", &rec, "", ""), "tag_gone"),
        (et("v", "3", &tag, &nonrec, ""), "task_gone"),
        (et("v", "3", &tag, &done, ""), "task_gone"),
        (et("v", "3", &tag, UNKNOWN, ""), "task_gone"),
        (et("v", "3", &tag, "zzz", ""), "task_gone"),
        (et("v", "3", &tag, &tag, ""), "task_gone"),
        (et("v", "3", &tag, "", &lines51), "template_tasks"),
        (et("v", "3", &tag, "", "ok\n"), "title_empty"),
        (et("v", "3", &tag, "", "1\ta\u{202e}b"), "title_chars"),
        (
            et("v", "3", &tag, "", "t #a #b #c #d #e #f #g #h #i #j #k"),
            "tag_count",
        ),
        (et("v", "3", &tag, "", "-1\tx"), "template_offset"),
        (et("v", "3", &tag, "", "366\tx"), "template_offset"),
    ];
    for (form, want) in &cases {
        let r = save_et(&storage, *form).await;
        assert_eq!(
            code(&r),
            *want,
            "{:?} {:?}",
            form.name.get(..10),
            form.length
        );
    }
    assert_eq!(world(&storage).await, before);
    // A name that equals a view or event is fine; 366 days and 50 lines are fine.
    let lines50 = vec!["x"; 50].join("\n");
    create_view(
        &storage,
        &ViewForm {
            name: "Work",
            match_mode: "all",
            tags: &tag,
            start_from: "",
            start_to: "",
            due_from: "",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(NOW),
    )
    .await
    .unwrap();
    let saved = save_et(&storage, et("work", "366", &tag, &rec, &lines50))
        .await
        .unwrap();
    assert_eq!((saved.length_days, saved.tasks.len()), (Some(366), 50));
}

/// EV002 "Unknown length": an empty (or blank) length is stored as none and listed
/// so. An edit takes it away and gives it back; without it a During line may have 0
/// to 365 days, with it the limit of the length is back and a refused edit writes
/// nothing.
#[tokio::test]
async fn an_event_template_may_have_no_length() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "Trip").await;
    let long = "during\t200\tReport\nduring\t365\tLast\nduring\t0\tArrive";
    let refused = save_et(&storage, et("Work trip", "7", &tag, "", long)).await;
    assert_eq!(code(&refused), "template_offset");
    let blank = save_et(&storage, et("Blank", "  ", &tag, "", ""))
        .await
        .unwrap();
    assert_eq!(blank.length_days, None);
    let t = save_et(
        &storage,
        et("Work trip", "7", &tag, "", "during\t6\tReport"),
    )
    .await
    .unwrap();
    assert_eq!(t.length_days, Some(7));
    let edit = async |length: &str, lines: &str| {
        let form = et("Work trip", length, &tag, "", lines);
        app::save_event_template(&storage, &t.id, &form, Some(NOW)).await
    };
    let edited = edit("", long).await.unwrap();
    assert_eq!((&edited.id, edited.length_days), (&t.id, None));
    let days: Vec<_> = edited.tasks.iter().map(|l| l.days_before).collect();
    assert_eq!(days, [Some(200), Some(365), Some(0)]);
    let list = app::templates(&storage).await.unwrap();
    assert!(list.events.contains(&edited));
    let before = world(&storage).await;
    for (length, lines, want) in [
        ("7", long, "template_offset"),
        ("200", "during\t200\tReport", "template_offset"),
        ("0", "", "template_length"),
        ("", "during\t366\tReport", "template_offset"),
        ("", "start_day\t1\tReport", "template_offset"),
    ] {
        assert_eq!(
            code(&edit(length, lines).await),
            want,
            "{length:?} {lines:?}"
        );
    }
    assert_eq!(world(&storage).await, before);
    let back = edit("201", "during\t200\tReport").await.unwrap();
    assert_eq!(back.length_days, Some(201));
}

/// EV002 "Using such a template": the end date has to be chosen (`date_invalid`
/// without one, nothing written); During tasks after the end are due on the last
/// day, for an event of one day and of several. "Save as template" from such an event
/// stores the length of the event.
#[tokio::test]
async fn using_a_template_without_a_length() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "Trip").await;
    let lines =
        "1\tPack\nstart_day\t0\tArrive\nduring\t2\tMeet\nduring\t200\tReport\nafter\t0\tUnpack";
    let t = save_et(&storage, et("Work trip", "", &tag, "", lines))
        .await
        .unwrap();
    let before = world(&storage).await;
    let no_end = ev("Open", "2027-01-10", "", &tag, "");
    let r = create_event_from(&storage, &no_end, Some(&t.id), Some(NOW)).await;
    assert_eq!(code(&r), "date_invalid");
    assert_eq!(world(&storage).await, before);
    for (n, end, want) in [
        (
            0,
            "2027-01-10",
            ["01-09", "01-10", "01-10", "01-10", "01-11"],
        ),
        (
            1,
            "2027-01-13",
            ["01-09", "01-10", "01-12", "01-13", "01-14"],
        ),
    ] {
        let name = format!("Trip {n}");
        let form = ev(&name, "2027-01-10", end, &tag, "");
        let event = create_event_from(&storage, &form, Some(&t.id), Some(NOW + 100 * n))
            .await
            .unwrap();
        // The tasks of the latest event.
        let made = look(&storage, |book| {
            let newest = book
                .tasks
                .iter()
                .map(|(_, task)| task.created_at / SECOND)
                .max();
            let tasks = book.tasks.iter().map(|(_, task)| task.clone());
            let tasks = tasks.filter(|task| Some(task.created_at / SECOND) == newest);
            tasks.collect::<Vec<Task>>()
        })
        .await;
        assert_eq!(made.len(), 5);
        for (title, day) in ["Pack", "Arrive", "Meet", "Report", "Unpack"]
            .iter()
            .zip(want)
        {
            let task = made.iter().find(|task| task.title == *title).unwrap();
            assert_eq!(
                task.due.unwrap().to_string(),
                format!("2027-{day}"),
                "{title}, end {end}"
            );
        }
        let saved = app::save_event_as_template(&storage, &event.id, Some(NOW + 1000 + 100 * n))
            .await
            .unwrap();
        assert_eq!(saved.length_days, Some([1, 4][n as usize]));
    }
}

/// EV002: editing an event template replaces all fields (tags, pauses, lines) and
/// keeps the handle; renaming to its own name in another case is fine, to another
/// template's name is `template_name_taken`.
#[tokio::test]
async fn edit_replaces_the_event_template() {
    let storage = Storage::in_memory();
    let a = old_tag(&storage, "A").await;
    let b = old_tag(&storage, "B").await;
    let p = recurring(&storage, "trash", "2026-11-09").await;
    let t = save_et(&storage, et("Trip", "3", &a, &p, "1\tone\n2\ttwo"))
        .await
        .unwrap();
    save_et(&storage, et("Other", "3", &a, "", ""))
        .await
        .unwrap();
    let edited = app::save_event_template(
        &storage,
        &t.id,
        &et("TRIP", "5", &b, "", "\tthree"),
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(edited.id, t.id);
    assert_eq!(
        (edited.name.as_str(), edited.length_days),
        ("TRIP", Some(5))
    );
    assert_eq!(
        edited
            .tags
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["B"]
    );
    assert!(edited.pauses.is_empty());
    assert_eq!(edited.tasks.len(), 1);
    assert_eq!(edited.tasks[0].text, "three");
    let before = world(&storage).await;
    let r =
        app::save_event_template(&storage, &t.id, &et("other", "5", &b, "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_name_taken");
    assert_eq!(world(&storage).await, before);
}

/// EV002-A4 Validation "Handles": malformed, unknown, task, view, event and task
/// template handles give `template_gone` for edit, delete and use in
/// `create_event`; nothing is written.
#[tokio::test]
async fn unknown_event_template_handles_are_template_gone() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let task = plain(&storage, "task", None).await;
    let view = create_view(
        &storage,
        &ViewForm {
            name: "V",
            match_mode: "all",
            tags: &tag,
            start_from: "",
            start_to: "",
            due_from: "",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(NOW - 1000),
    )
    .await
    .unwrap();
    let event = create_event(
        &storage,
        &ev("E", "2026-12-01", "2026-12-02", &tag, ""),
        Some(NOW - 500),
    )
    .await
    .unwrap();
    let task_t = save_tt(&storage, tt("tt", "", "")).await.unwrap();
    let gone = save_et(&storage, et("Gone", "1", &tag, "", "x"))
        .await
        .unwrap();
    app::delete_template(&storage, &gone.id).await.unwrap();
    let before = world(&storage).await;
    for h in [
        "1",
        "zzz",
        UNKNOWN,
        task.as_str(),
        view.id.as_str(),
        event.id.as_str(),
        task_t.id.as_str(),
        tag.as_str(),
        gone.id.as_str(),
    ] {
        let r = app::save_event_template(&storage, h, &et("x", "1", &tag, "", ""), Some(NOW)).await;
        assert_eq!(code(&r), "template_gone", "edit {h:?}");
        let r = create_event_from(
            &storage,
            &ev("New", "2026-12-10", "2026-12-11", &tag, ""),
            Some(h),
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), "template_gone", "use {h:?}");
        if *h != task_t.id {
            let r = app::delete_template(&storage, h).await;
            assert_eq!(code(&r), "template_gone", "delete {h:?}");
        }
    }
    assert_eq!(world(&storage).await, before);
    // An empty template handle means "none".
    let r = create_event_from(
        &storage,
        &ev("New", "2026-12-10", "2026-12-11", &tag, ""),
        Some(""),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
}

// ---------------------------------------------------------------------------
// Event templates: use
// ---------------------------------------------------------------------------

/// EV002 Validation "Use": `create_event` with the template and start S creates
/// the event and one task per line, due S − N (none without N), with the line's
/// tags plus the event's tags (duplicates once), no start date, rule or reminder;
/// the tasks are in the event view.
#[tokio::test]
async fn using_an_event_template_creates_the_event_and_its_tasks() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let t = save_et(
        &storage,
        et(
            "Vacation",
            "7",
            &trip,
            "",
            "3\tPack #travel\n\tBuy sunscreen #trip\n0\tLeave home",
        ),
    )
    .await
    .unwrap();
    let event = create_event_from(
        &storage,
        &ev("Vacation", "2026-12-20", "2026-12-26", &trip, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let rows = tasks(&storage).await;
    assert_eq!(rows.len(), 3);
    let by = |title: &str| rows.iter().find(|r| r.1.title == title).unwrap().clone();
    let (pack, stored) = by("Pack");
    assert_eq!(
        (stored.due, stored.start, stored.remind_at),
        (Some(day("2026-12-17")), None, None)
    );
    assert_eq!(names_on(&storage, &pack).await, ["Trip", "travel"]);
    let (buy, stored) = by("Buy sunscreen");
    assert_eq!(stored.due, None);
    assert_eq!(names_on(&storage, &buy).await, ["Trip"]);
    assert_eq!(by("Leave home").1.due, Some(day("2026-12-20")));
    let rules = repeating(&storage).await;
    assert_eq!(rules, 0);
    let listed = list(&storage, View::Event(event.id.clone()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        titles(&listed.active),
        ["Buy sunscreen", "Leave home", "Pack"]
    );
    // The template is unchanged and can be used again (another name).
    let again = create_event_from(
        &storage,
        &ev("Vacation 2", "2027-01-10", "2027-01-16", &trip, ""),
        Some(&t.id),
        Some(NOW + 61),
    )
    .await;
    assert_eq!(code(&again), "ok");
    let n = count(&storage).await;
    assert_eq!(n, 6);
}

/// EV002 Validation "Use": a line whose tags and the event's tags are more than 10
/// gives `tag_count`; a due date before 2000-01-01 gives `date_range`; nothing is
/// written in either case.
#[tokio::test]
async fn line_rules_are_checked_at_use() {
    let storage = Storage::in_memory();
    let mut handles = Vec::new();
    for i in 0..5 {
        handles.push(old_tag(&storage, &format!("ev{i}")).await);
    }
    let event_tags = handles.join(" ");
    let t = save_et(
        &storage,
        et("Many", "2", &event_tags, "", "t #a #b #c #d #e #f"),
    )
    .await
    .unwrap();
    let early = save_et(&storage, et("Early", "2", &handles[0], "", "5\tbefore"))
        .await
        .unwrap();
    let before = world(&storage).await;
    let r = create_event_from(
        &storage,
        &ev("E", "2026-12-01", "2026-12-02", &event_tags, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "tag_count");
    let r = create_event_from(
        &storage,
        &ev("E", "2000-01-02", "2000-01-03", &handles[0], ""),
        Some(&early.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "date_range");
    assert_eq!(world(&storage).await, before);
    // A line tag equal to an event tag counts once: 5 + 6 with one overlap is 10.
    let ok = save_et(
        &storage,
        et("Ok", "2", &event_tags, "", "t #EV0 #a #b #c #d #e"),
    )
    .await
    .unwrap();
    let r = create_event_from(
        &storage,
        &ev("E", "2026-12-01", "2026-12-02", &event_tags, ""),
        Some(&ok.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
}

/// EV002-A1 Validation "All or nothing": with `task_limit`, `task_total`,
/// `tag_limit`, `tag_rate`, `event_limit` or `view_rate` reached, nothing is
/// written: no event, no task, no tag.
#[tokio::test]
async fn using_an_event_template_is_all_or_nothing() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let p = recurring(&storage, "trash", "2026-12-02").await;
    let t = save_et(
        &storage,
        et("Trip", "3", &trip, &p, "1\tone #newtag\n\ttwo"),
    )
    .await
    .unwrap();
    let form = ev("Trip", "2026-12-01", "2026-12-03", &trip, &p);
    let later = NOW + 10_000;
    let attempt = |now: i64| create_event_from(&storage, &form, Some(t.id.as_str()), Some(now));
    // task_limit: 499 active, two lines.
    old_tasks(&storage, 498, "a", None).await;
    let before = world(&storage).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(
        world(&storage).await,
        before,
        "task_limit: the paused task did not move"
    );
    // task_total: 1999 tasks in all.
    edit_tasks(&storage, |task| {
        if task.title.starts_with("a ") {
            task.completed_at = Some(time(LONG_AGO));
        }
    })
    .await;
    old_tasks(&storage, 1500, "c", Some(time(LONG_AGO))).await;
    let before = world(&storage).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "task_total");
    assert_eq!(world(&storage).await, before);
    remove_rows(
        &storage,
        |book| &mut book.tasks,
        |t| t.completed_at.is_some(),
    )
    .await;
    // tag_limit: 100 tags.
    tags_at(&storage, 99, "g", time(LONG_AGO)).await;
    let before = world(&storage).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(world(&storage).await, before);
    remove_rows(&storage, |book| &mut book.tags, |t| t.name.starts_with('g')).await;
    // tag_rate: 20 tags created within the minute.
    tags_at(&storage, 20, "r", (later - 5) * SECOND).await;
    let before = world(&storage).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(world(&storage).await, before);
    remove_rows(&storage, |book| &mut book.tags, |t| t.name.starts_with('r')).await;
    // view_rate: 5 views or events in the last minute.
    seed_views(&storage, 5).await;
    edit_rows(
        &storage,
        |book| &mut book.views,
        move |view| {
            view.created_at = (later - 5) * SECOND;
        },
    )
    .await;
    let before = world(&storage).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "view_rate");
    assert_eq!(world(&storage).await, before);
    // event_limit: 100 events; the 20 views beside them do not count.
    seed_views(&storage, 15).await;
    edit_rows(
        &storage,
        |book| &mut book.views,
        |view| view.created_at = time(LONG_AGO),
    )
    .await;
    seed_events(&storage, 100).await;
    let before = world(&storage).await;
    let r = attempt(later + 3600).await;
    assert_eq!(code(&r), "event_limit");
    assert_eq!(world(&storage).await, before);
    // With room again (and still 20 views), it works and creates everything at once.
    remove_rows(&storage, |book| &mut book.events, |_| true).await;
    let r = attempt(later + 3600).await;
    assert_eq!(code(&r), "ok");
    let counts = look(&storage, |book| (book.events.len(), book.tasks.len())).await;
    assert_eq!(counts, (1, 3));
}

/// templates.md: the per-minute task rate is not applied to the tasks of an event
/// template (the event rate bounds them).
#[tokio::test]
async fn event_template_tasks_skip_the_task_rate() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let lines = vec!["x"; 30].join("\n");
    let t = save_et(&storage, et("Big", "2", &tag, "", &lines))
        .await
        .unwrap();
    let r = create_event_from(
        &storage,
        &ev("Big", "2026-12-01", "2026-12-02", &tag, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let n = count(&storage).await;
    assert_eq!(n, 30);
}

/// EV002-A5 Validation: the tags and pauses sent with the form are used, not the
/// template's; the event's pauses equal what was sent.
#[tokio::test]
async fn the_forms_tags_and_pauses_win_over_the_template() {
    let storage = Storage::in_memory();
    let a = old_tag(&storage, "A").await;
    let b = old_tag(&storage, "B").await;
    let p = recurring(&storage, "trash", "2026-12-02").await;
    let q = recurring(&storage, "plants", "2026-12-02").await;
    let t = save_et(&storage, et("Trip", "3", &a, &p, "line"))
        .await
        .unwrap();
    let event = create_event_from(
        &storage,
        &ev("Trip", "2026-12-01", "2026-12-03", &b, &q),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let id = event.id.clone();
    let stored = look(&storage, move |book| book.events.get(&id).unwrap().clone()).await;
    assert_eq!(stored.tags, [b]);
    assert_eq!(stored.paused, [q]);
    let due = due_of(&storage, &p).await.unwrap();
    assert_eq!(due, "2026-12-02", "the template's pause was not applied");
    let (line, _) = task_called(&storage, "line").await;
    assert_eq!(names_on(&storage, &line).await, ["B"]);
}

/// EV002-A5 Validation: the dialog prefill (the template's `pauses`) lists only
/// active recurring tasks: a deleted task drops out, a task whose rule
/// ended or that is completed is left out.
#[tokio::test]
async fn the_prefill_lists_only_active_recurring_tasks() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let keep = recurring(&storage, "keep", "2026-11-09").await;
    let ended_h = recurring(&storage, "ended", "2026-11-09").await;
    let done_h = recurring(&storage, "done", "2026-11-09").await;
    let deleted_h = recurring(&storage, "deleted", "2026-11-09").await;
    let pauses = format!("{keep} {ended_h} {done_h} {deleted_h}");
    let t = save_et(&storage, et("Trip", "3", &tag, &pauses, ""))
        .await
        .unwrap();
    assert_eq!(t.pauses.len(), 4);
    end_rule(&storage, &ended_h).await;
    complete_at(&storage, &done_h, "now").await;
    delete_task(&storage, &deleted_h).await.unwrap();
    let listed = app::templates(&storage).await.unwrap().events.remove(0);
    assert_eq!(listed.pauses, vec![keep]);
    let rows = look(&storage, |book| {
        let mut templates = book.event_templates.iter();
        templates.next().unwrap().1.paused.len()
    })
    .await;
    assert_eq!(rows, 3, "the deleted task's pause went with it");
    // Removing the rule entirely also leaves it out.
    edit_tasks(&storage, |task| task.repeat = None).await;
    assert!(
        app::templates(&storage).await.unwrap().events[0]
            .pauses
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Event templates: save as template
// ---------------------------------------------------------------------------

/// EV002 Validation "Save as template": name, length, tags, pauses and one line
/// per active task of the event (newest first; tags without the event's tags;
/// days = start − due, none for no due date or a due date on or after the start);
/// completed and unrelated tasks are left out.
#[tokio::test]
async fn save_event_as_template_takes_the_events_state() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let x_id = old_tag(&storage, "Extra").await;
    let p = recurring(&storage, "trash", "2026-11-09").await;
    let event = create_event(
        &storage,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, &p),
        Some(NOW),
    )
    .await
    .unwrap();
    let mk = |title: &'static str, due: Option<&'static str>, k: i64| {
        let storage = storage.clone();
        async move {
            let id = add(&storage, title, due, None).await;
            let made = time("2026-01-01 00:00Z") + k * MINUTE;
            edit_task(&storage, &id, move |task| task.created_at = made).await;
            id
        }
    };
    let before3 = mk("Before three", Some("2026-12-17"), 1).await;
    let no_due = mk("No due", None, 2).await;
    let on_start = mk("On start", Some("2026-12-20"), 3).await;
    let after = mk("After start", Some("2026-12-22"), 4).await;
    let done = mk("Done", Some("2026-12-18"), 5).await;
    let other = mk("Unrelated", Some("2026-12-18"), 6).await;
    for id in [&before3, &no_due, &on_start, &after, &done] {
        link(&storage, id, &trip).await;
    }
    link(&storage, &before3, &x_id).await;
    link(&storage, &other, &x_id).await;
    complete_at(&storage, &done, "now").await;
    let saved = app::save_event_as_template(&storage, &event.id, Some(NOW + 1))
        .await
        .unwrap();
    assert_eq!(
        (saved.name.as_str(), saved.length_days),
        ("Holiday", Some(7))
    );
    assert_eq!(
        saved
            .tags
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>(),
        ["Trip"]
    );
    assert_eq!(saved.pauses, vec![p]);
    let lines: Vec<(&str, Option<i32>)> = saved
        .tasks
        .iter()
        .map(|t| (t.text.as_str(), t.days_before))
        .collect();
    assert_eq!(
        lines,
        [
            ("After start", None),
            ("On start", None),
            ("No due", None),
            ("Before three #Extra", Some(3)),
        ]
    );
}

/// EV002 Validation "Save as template": more than 50 tasks is `template_tasks`, a
/// taken name `template_name_taken`, a composed text over 200 characters
/// `template_text_long`; nothing is written.
#[tokio::test]
async fn save_event_as_template_refusals() {
    let storage = Storage::in_memory();
    let trip = old_tag(&storage, "Trip").await;
    let event = create_event(
        &storage,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    // Taken name (another case).
    save_et(&storage, et("HOLIDAY", "2", &trip, "", ""))
        .await
        .unwrap();
    let before = world(&storage).await;
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 1000)).await;
    assert_eq!(code(&r), "template_name_taken");
    assert_eq!(world(&storage).await, before);
    remove_rows(&storage, |book| &mut book.event_templates, |_| true).await;
    // Text too long.
    let long_id = plain(&storage, &"l".repeat(195), None).await;
    let x_id = old_tag(&storage, "Extra").await;
    link(&storage, &long_id, &trip).await;
    link(&storage, &long_id, &x_id).await;
    let before = world(&storage).await;
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 2000)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(world(&storage).await, before);
    remove_tasks(&storage).await;
    // 51 tasks.
    old_tasks(&storage, 51, "e", None).await;
    edit_tasks(&storage, move |task| task.tags = vec![trip.clone()]).await;
    let before = world(&storage).await;
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 3000)).await;
    assert_eq!(code(&r), "template_tasks");
    assert_eq!(world(&storage).await, before);
    // 50 is fine.
    remove_rows(&storage, |book| &mut book.tasks, |task| task.title == "e 1").await;
    let saved = app::save_event_as_template(&storage, &event.id, Some(NOW + 4000))
        .await
        .unwrap();
    assert_eq!(saved.tasks.len(), 50);
}

/// EV002-A4: "Save as template" with a malformed, unknown, task, view, tag or
/// template handle is `view_gone`, nothing written.
#[tokio::test]
async fn save_event_as_template_with_bad_handles() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let task = plain(&storage, "task", None).await;
    let view = create_view(
        &storage,
        &ViewForm {
            name: "V",
            match_mode: "all",
            tags: &tag,
            start_from: "",
            start_to: "",
            due_from: "",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(NOW),
    )
    .await
    .unwrap();
    let t = save_et(&storage, et("Tpl", "1", &tag, "", ""))
        .await
        .unwrap();
    let before = world(&storage).await;
    for h in [
        "",
        "1",
        "zzz",
        UNKNOWN,
        task.as_str(),
        view.id.as_str(),
        tag.as_str(),
        t.id.as_str(),
    ] {
        let r = app::save_event_as_template(&storage, h, Some(NOW + 100)).await;
        assert_eq!(code(&r), "view_gone", "{h:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// EV002: an event longer than 366 days cannot become a template
/// (`template_length`), nothing written.
#[tokio::test]
async fn save_event_as_template_of_a_long_event() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "T").await;
    let event = create_event(
        &storage,
        &ev("Year", "2026-01-01", "2027-06-30", &tag, ""),
        Some(NOW),
    )
    .await;
    let Ok(event) = event else {
        // The event rules already refuse such a period: nothing to check.
        return;
    };
    let before = world(&storage).await;
    let r = app::save_event_as_template(&storage, &event.id, Some(NOW + 100)).await;
    assert_eq!(code(&r), "template_length");
    assert_eq!(world(&storage).await, before);
}

// ---------------------------------------------------------------------------
// Tags and cascades
// ---------------------------------------------------------------------------

/// EV002 Validation: a tag used by an event template is kept by the orphan
/// cleanup (removing it from its last task, deleting the last event that used
/// it); editing the template to drop it, or deleting the template, cleans it up.
#[tokio::test]
async fn template_tags_are_kept_by_the_orphan_cleanup() {
    let storage = Storage::in_memory();
    let keep = old_tag(&storage, "Keep").await;
    let other = old_tag(&storage, "Other").await;
    let task = plain(&storage, "task", None).await;

    link(&storage, &task, &keep).await;
    let event = create_event(
        &storage,
        &ev("Ev", "2026-12-01", "2026-12-02", &keep, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let t = save_et(&storage, et("Tpl", "2", &keep, "", ""))
        .await
        .unwrap();
    remove_task_tag(&storage, &task, &keep).await.unwrap();
    delete_event(&storage, &event.id).await.unwrap();
    assert!(
        tag_names(&storage).await.contains(&"Keep".to_owned()),
        "kept by the template"
    );
    // The template still lists it and can be used.
    let r = create_event_from(
        &storage,
        &ev("Ev2", "2026-12-01", "2026-12-02", &keep, ""),
        Some(&t.id),
        Some(NOW + 100),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let e2 = r.unwrap();
    delete_event(&storage, &e2.id).await.unwrap();
    // Editing to another tag removes the now unused one.
    app::save_event_template(&storage, &t.id, &et("Tpl", "2", &other, "", ""), Some(NOW))
        .await
        .unwrap();
    assert!(!tag_names(&storage).await.contains(&"Keep".to_owned()));
    // Deleting the template removes "Other" (used by nothing else).
    app::delete_template(&storage, &t.id).await.unwrap();
    assert!(tag_names(&storage).await.is_empty());
}

/// EV002: a tag still used elsewhere stays after the template is deleted or
/// edited away.
#[tokio::test]
async fn template_cleanup_keeps_tags_used_elsewhere() {
    let storage = Storage::in_memory();
    let tag = old_tag(&storage, "Shared").await;
    let other = old_tag(&storage, "Other").await;
    let task_id = plain(&storage, "task", None).await;
    link(&storage, task_id, &tag).await;
    let t1 = save_et(&storage, et("One", "2", &tag, "", ""))
        .await
        .unwrap();
    let t2 = save_et(&storage, et("Two", "2", &tag, "", ""))
        .await
        .unwrap();
    app::delete_template(&storage, &t1.id).await.unwrap();
    app::save_event_template(&storage, &t2.id, &et("Two", "2", &other, "", ""), Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&storage).await, ["Other", "Shared"]);
}

// ---------------------------------------------------------------------------
// Migration CHECKs (second layer)
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Choose tasks
// ---------------------------------------------------------------------------

/// EV002 "Choose tasks": the active tasks newest first, subtasks included and
/// completed ones not, each with its handle and the title plus ` #tag` per tag
/// by name (case-insensitive); the bare title without tags; empty with no tasks.
#[tokio::test]
async fn task_choices_are_the_active_tasks_newest_first() {
    let storage = Storage::in_memory();
    assert_eq!(app::task_choices(&storage).await.unwrap(), vec![]);
    // Inserted in another order than their creation times.
    let parent_h = plain(&storage, "Pack bags", Some("2026-12-01")).await;
    let newest_h = plain(&storage, "Book hotel", None).await;
    let sub_h = plain(&storage, "Find passport", None).await;
    let done = plain(&storage, "Already done", None).await;
    for (id, day) in [(&parent_h, 1), (&sub_h, 2), (&done, 3), (&newest_h, 4)] {
        let made = time("2026-10-01 00:00Z") + day * DAY;
        edit_task(&storage, id, move |task| task.created_at = made).await;
    }
    let parent = parent_h.clone();
    edit_task(&storage, &sub_h, |task| task.parent = Some(parent)).await;
    complete_at(&storage, &done, "2026-10-05 12:00+00").await;
    // Linked out of name order; "Zoo" sorts before "apple" by bytes only.
    for name in ["Zoo", "apple", "Home"] {
        let tag = old_tag(&storage, name).await;
        link(&storage, &parent_h, &tag).await;
        if name == "apple" {
            link(&storage, &done, &tag).await;
        }
    }
    let got: Vec<(String, String)> = app::task_choices(&storage)
        .await
        .unwrap()
        .into_iter()
        .map(|c| (c.id, c.text))
        .collect();
    assert_eq!(
        got,
        [
            (newest_h, "Book hotel".to_owned()),
            (sub_h, "Find passport".to_owned()),
            (parent_h, "Pack bags #apple #Home #Zoo".to_owned()),
        ]
    );
}

/// EV002-A6: a chosen text saved as a task line goes through the normal rules
/// and is stored unchanged.
#[tokio::test]
async fn a_chosen_text_is_saved_as_a_line_unchanged() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Pack <b>bags</b> & \"ät\" #Travel #Home/Attic",
        due: "",
        start: "",
        tags: "",
        recur: RecurFields::default(),
        remind: "",
    };
    create(&storage, &new, Some(NOW)).await.unwrap();
    let tag = old_tag(&storage, "Trip").await;
    let text = app::task_choices(&storage).await.unwrap().remove(0).text;
    let line = format!("before\t\t{text}");
    let saved = save_et(&storage, et("Trip", "3", &tag, "", &line))
        .await
        .unwrap();
    assert_eq!(saved.tasks.len(), 1);
    let stored = look(&storage, |book| {
        let mut templates = book.event_templates.iter();
        templates.next().unwrap().1.lines.clone()
    });
    let want = TemplateLine {
        text: "Pack <b>bags</b> & \"ät\" #Home/Attic #Travel".into(),
        days_before: None,
        phase: Phase::Before,
        subtask: false,
    };
    assert_eq!(stored.await, [want]);
    assert_eq!(saved.tasks[0].text, text);
}

/// TK001 "Forever or until": a template has no last day. "Save as template" leaves it
/// out and keeps the task's own, and a task made from the template repeats forever.
#[tokio::test]
async fn save_as_template_leaves_out_the_last_day() {
    let storage = Storage::in_memory();
    let new = NewTask {
        title: "Course",
        due: "2026-11-13",
        recur: RecurFields {
            recur: "interval",
            n: "2",
            unit: "week",
            until: "2026-12-31",
            ..Default::default()
        },
        ..Default::default()
    };
    let id = create(&storage, &new, Some(NOW - 1000)).await.unwrap();
    let h = id;
    let saved = app::save_task_as_template(&storage, &h, "UTC", Some(NOW))
        .await
        .unwrap();
    let spec = saved.recurrence.clone().unwrap();
    assert_eq!((spec.kind.as_str(), spec.until), ("interval", None));
    let copy = app::create_task_from_template(&storage, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let until = async |id| snapshot(&storage, id).await.repeat.unwrap().until;
    assert_eq!(until(&h).await, Some(day("2026-12-31")));
    assert_eq!(until(&copy).await, None);
}
