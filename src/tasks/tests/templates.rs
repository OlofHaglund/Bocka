//! Database tests for task templates (TK008) and event templates (EV002),
//! written from `user-stories/TK008-Templates.md`, `user-stories/EV002-Templates.md`
//! and `design/templates.md`: saving (every rule and its code), using a task
//! template, "Save as template" from a task and an event, editing and deleting,
//! handle probing, the limits, using an event template through
//! `event_store::create_event_from` (all or nothing), the tag orphan cleanup and
//! the migration's `CHECK`s as the second layer. HTTP checks (session, Origin,
//! rendering) are in `http/templates.rs`; backups in `backup/tests/templates.rs`.
//!
//! Time: the store functions take `now`. Most tests use [`NOW`] (Sunday
//! 2026-11-08 12:00 UTC) in the zone UTC, so dates are fixed and never go
//! stale. Templates are created one minute apart ([`clock`]) unless a test is
//! about the rate.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, at, bounded, complete_at, link, names_on, snapshot, tag_names, views::seed_events,
};
use crate::tasks::{
    api::TaskView,
    custom_views::ViewForm,
    delete::delete_task,
    error::TaskError,
    event_store::{create_event, create_event_from, delete_event},
    events::EventForm,
    list::list,
    phases::Phase,
    recurrence::RecurFields,
    service::{NewTask, create},
    tag_store::remove_task_tag,
    template_api::{EventTemplate, TaskTemplate},
    template_store as ts,
    templates::{
        EventTemplateForm, TaskTemplateForm, TemplateLine, parse_lines, parse_offset,
        validate_event_template, validate_task_template,
    },
    view_store::create_view,
    views::View,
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
async fn clock(pool: &PgPool) -> i64 {
    let n: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM task_templates) + (SELECT count(*) FROM event_templates)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    NOW - 200_000 + 61 * n
}

/// Saves a new task template with [`clock`].
pub(super) async fn save_tt(
    pool: &PgPool,
    form: TaskTemplateForm<'_>,
) -> Result<TaskTemplate, TaskError> {
    let now = clock(pool).await;
    ts::save_task_template(pool, "", &form, Some(now)).await
}

/// Saves a new event template with [`clock`].
pub(super) async fn save_et(
    pool: &PgPool,
    form: EventTemplateForm<'_>,
) -> Result<EventTemplate, TaskError> {
    let now = clock(pool).await;
    ts::save_event_template(pool, "", &form, Some(now)).await
}

/// Inserts a tag directly, created long ago (outside every rate window).
pub(super) async fn old_tag(pool: &PgPool, name: &str) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tags (name, name_key, created_at) VALUES ($1, lower($1), '2020-01-01')
         RETURNING id, public_id::text",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Inserts an active task directly (created long ago) with an optional due date;
/// returns (id, handle).
async fn plain(pool: &PgPool, title: &str, due: Option<&str>) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tasks (title, due_date, created_at) VALUES ($1, $2::date, '2020-01-01')
         RETURNING id, public_id::text",
    )
    .bind(title)
    .bind(due)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// A weekly recurring task due `due`, created through the service; returns
/// (id, handle).
async fn recurring(pool: &PgPool, title: &str, due: &str) -> (i64, String) {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(pool)
        .await
        .unwrap();
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: WEEKLY_MON,
        remind: "",
    };
    let id = create(pool, &new, Some(NOW - 300_000 + 61 * n))
        .await
        .unwrap();
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    (id, h)
}

/// Seeds `n` task templates directly, created long ago.
async fn seed_task_templates(pool: &PgPool, n: i64) {
    sqlx::query(
        "INSERT INTO task_templates (text, created_at)
         SELECT 'seeded ' || g, '2020-01-01' FROM generate_series(1, $1::bigint) g",
    )
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Seeds `n` event templates directly, created long ago (no tags: only the
/// counts matter).
async fn seed_event_templates(pool: &PgPool, n: i64) {
    sqlx::query(
        "INSERT INTO event_templates (name, name_key, length_days, created_at)
         SELECT 'seeded ' || g, 'seeded ' || g, 3, '2020-01-01' FROM generate_series(1, $1::bigint) g",
    )
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// One task as dumped: id, title, description, due, start.
type TaskDump = (i64, String, Option<String>, Option<String>, Option<String>);

/// One created task: title, due, start, reminder, handle.
type LineTask = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
);

/// One task template as dumped: text, description, offsets, reminder, update time.
type TemplateDump = (
    String,
    Option<String>,
    Option<i32>,
    Option<i32>,
    Option<String>,
    f64,
);

/// Everything templates, tasks, tags and events store: a dump to prove that a
/// call wrote nothing.
pub(super) async fn world(pool: &PgPool) -> String {
    let templates: Vec<TemplateDump> = sqlx::query_as(
        "SELECT text, description, due_offset, start_offset, remind_at::text,
                extract(epoch FROM updated_at)::float8 FROM task_templates ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let events: Vec<(String, Option<i32>, f64)> = sqlx::query_as(
        "SELECT name, length_days, extract(epoch FROM updated_at)::float8
           FROM event_templates ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let lines: Vec<(i64, i32, String, Option<i32>)> = sqlx::query_as(
        "SELECT template_id, position, text, days_before FROM event_template_tasks
          ORDER BY template_id, position",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let tasks: Vec<TaskDump> = sqlx::query_as(
        "SELECT id, title, description, due_date::text, start_date::text FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let counts: (i64, i64, i64, i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_template_recurrence),
                (SELECT count(*) FROM event_template_tags),
                (SELECT count(*) FROM event_template_pauses),
                (SELECT count(*) FROM tags), (SELECT count(*) FROM task_tags),
                (SELECT count(*) FROM task_recurrence), (SELECT count(*) FROM events),
                (SELECT count(*) FROM event_tags), (SELECT count(*) FROM event_pauses)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{templates:?} {events:?} {lines:?} {tasks:?} {counts:?}")
}

/// The stored fields of the task with internal id `id`: title, description, due,
/// start, reminder.
async fn task_row(
    pool: &PgPool,
    id: i64,
) -> (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    sqlx::query_as(
        "SELECT title, description, due_date::text, start_date::text,
                to_char(remind_at, 'HH24:MI') FROM tasks WHERE id = $1",
    )
    .bind(id)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The handle of the task with internal id `id`.
pub(super) async fn handle_of(pool: &PgPool, id: i64) -> String {
    sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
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
#[sqlx::test]
async fn task_template_round_trips_through_the_list(pool: PgPool) {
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
    let saved = save_tt(&pool, form).await.unwrap();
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
    let stored: String = sqlx::query_scalar("SELECT public_id::text FROM task_templates")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(saved.id, stored);
    assert!(
        crate::tasks::validation::parse_handle(&saved.id).as_deref() == Some(saved.id.as_str())
    );
    assert!(
        tag_names(&pool).await.is_empty(),
        "tags are words, not rows"
    );
    let list = ts::list(&pool).await.unwrap();
    assert_eq!(list.tasks, vec![saved]);
    assert!(list.events.is_empty());
}

/// templates.md: the list is by text ignoring case; duplicates are allowed; the
/// summary is "due today", "due in 1 day", "due in N days" or empty.
#[sqlx::test]
async fn task_templates_are_listed_by_text_with_summaries(pool: PgPool) {
    save_tt(&pool, tt("beta", "1", "")).await.unwrap();
    save_tt(&pool, tt("Alpha", "0", "")).await.unwrap();
    save_tt(&pool, tt("alpha", "", "")).await.unwrap();
    save_tt(&pool, tt("Gamma", "12", "")).await.unwrap();
    let list = ts::list(&pool).await.unwrap();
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
#[sqlx::test]
async fn task_template_rules_give_their_codes_and_write_nothing(pool: PgPool) {
    save_tt(&pool, tt("existing", "1", "")).await.unwrap();
    let before = world(&pool).await;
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
        let r = save_tt(&pool, *form).await;
        assert_eq!(code(&r), *want, "{:?}", form.text.get(..20));
    }
    // The same rules apply when editing an existing template.
    let existing = ts::list(&pool).await.unwrap().tasks.remove(0).id;
    for (form, want) in &cases {
        let r = ts::save_task_template(&pool, &existing, form, Some(NOW)).await;
        assert_eq!(code(&r), *want, "edit");
    }
    assert_eq!(world(&pool).await, before);
}

/// TK008 Validation "Save": every recurrence parameter error is `recur_invalid`
/// (the create form's parser), nothing written; every valid kind is accepted.
#[sqlx::test]
async fn task_template_recurrence_parameters(pool: PgPool) {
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
    let before = world(&pool).await;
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
        assert_eq!(code(&save_tt(&pool, form).await), "recur_invalid", "{f:?}");
    }
    assert_eq!(world(&pool).await, before);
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
        let saved = save_tt(&pool, form).await.unwrap();
        assert_eq!(saved.recurrence.unwrap().kind, f[0]);
    }
    let rules: i64 = sqlx::query_scalar("SELECT count(*) FROM task_template_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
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
#[sqlx::test]
async fn using_a_task_template_creates_the_task(pool: PgPool) {
    old_tag(&pool, "Home").await;
    let t = save_tt(
        &pool,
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
    let before = ts::list(&pool).await.unwrap();
    let id = ts::create_task_from_template(&pool, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        task_row(&pool, id).await,
        (
            "Water".into(),
            Some("Blue can".into()),
            Some("2026-11-11".into()),
            Some("2026-11-09".into()),
            Some("07:00".into())
        )
    );
    let rule: (String, Option<String>, String, bool) = sqlx::query_as(
        "SELECT kind, weekday, anchor::text, active FROM task_recurrence WHERE task_id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        rule,
        ("weekly".into(), Some("1".into()), "2026-11-11".into(), true)
    );
    let h = handle_of(&pool, id).await;
    assert_eq!(names_on(&pool, &h).await, ["Home", "garden"]);
    assert_eq!(tag_names(&pool).await, ["Home", "garden"]);
    assert_eq!(ts::list(&pool).await.unwrap(), before);
    // A second use creates a second task (no idempotency, the rate bounds it).
    ts::create_task_from_template(&pool, &t.id, "UTC", Some(NOW + 1))
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

/// TK008 Validation "Use": no due offset gives no dates (and a start offset alone
/// gives only a start date).
#[sqlx::test]
async fn no_due_offset_gives_no_due_date(pool: PgPool) {
    let a = save_tt(&pool, tt("No dates", "", "")).await.unwrap();
    let b = save_tt(&pool, tt("Start only", "", "2")).await.unwrap();
    let c = save_tt(&pool, tt("Due today", "0", "0")).await.unwrap();
    let ia = ts::create_task_from_template(&pool, &a.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let ib = ts::create_task_from_template(&pool, &b.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let ic = ts::create_task_from_template(&pool, &c.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let r = task_row(&pool, ia).await;
    assert_eq!((r.2, r.3, r.4), (None, None, None));
    let r = task_row(&pool, ib).await;
    assert_eq!((r.2, r.3), (None, Some("2026-11-10".into())));
    let r = task_row(&pool, ic).await;
    assert_eq!(
        (r.2, r.3),
        (Some("2026-11-08".into()), Some("2026-11-08".into()))
    );
    let rules: i64 = sqlx::query_scalar("SELECT count(*) FROM task_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rules, 0);
}

/// TK008 Validation "Use": two zones around midnight give different dates (the
/// day of use is today in the owner's zone).
#[sqlx::test]
async fn the_day_of_use_is_today_in_the_zone(pool: PgPool) {
    let t = save_tt(&pool, tt("Zoned", "1", "")).await.unwrap();
    // 2026-11-08 23:30 UTC is already 2026-11-09 in Stockholm and still the 8th
    // in Los Angeles.
    let now = at(&pool, "2026-11-08 23:30:00+00").await;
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
        let id = ts::create_task_from_template(&pool, &t.id, zone, Some(now + k as i64))
            .await
            .unwrap();
        dues.push(task_row(&pool, id).await.2.unwrap());
    }
    assert_eq!(
        dues,
        ["2026-11-09", "2026-11-10", "2026-11-09", "2026-11-10"]
    );
}

/// TK008-A3 Validation "Use": `task_total`, `task_limit`, `task_rate`,
/// `tag_limit` and `tag_rate` apply to every use and nothing is written when one
/// fails.
#[sqlx::test]
async fn using_applies_the_task_and_tag_limits(pool: PgPool) {
    let plain_t = save_tt(&pool, tt("Plain", "1", "")).await.unwrap();
    let tagged = save_tt(&pool, tt("Tagged #brandnew", "", ""))
        .await
        .unwrap();
    // task_rate: 20 tasks created in the last minute of NOW.
    for i in 0..20 {
        ts::create_task_from_template(&pool, &plain_t.id, "UTC", Some(NOW - 30 + i))
            .await
            .unwrap();
    }
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &plain_t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "task_rate");
    assert_eq!(world(&pool).await, before);
    // task_limit: 500 active tasks.
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT 'seed ' || g, '2020-01-01' FROM generate_series(1, 480) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let later = NOW + 3600;
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &plain_t.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(world(&pool).await, before);
    // task_total: 2000 tasks in all (complete the active ones, add completed ones).
    sqlx::query("UPDATE tasks SET completed_at = '2020-01-02'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT 'done ' || g, '2020-01-01', '2020-01-02' FROM generate_series(1, 1500) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &plain_t.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "task_total");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    // tag_limit: 100 tags exist, the template names a new one.
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'g' || g, 'g' || g, '2020-01-01' FROM generate_series(1, 100) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &tagged.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(world(&pool).await, before);
    // tag_rate: 20 tags created in the last minute.
    sqlx::query("DELETE FROM tags")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'r' || g, 'r' || g, to_timestamp($1::bigint) FROM generate_series(1, 20) g",
    )
    .bind(later - 10)
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &tagged.id, "UTC", Some(later)).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(world(&pool).await, before);
}

/// TK008-A2 Validation "Use": an offset that gives a date after 2100-12-31 is
/// `date_range` and writes nothing.
#[sqlx::test]
async fn an_offset_past_2100_is_date_range(pool: PgPool) {
    let t = save_tt(&pool, tt("Far", "365", "")).await.unwrap();
    let s = save_tt(&pool, tt("Far start", "", "40")).await.unwrap();
    let near_end = at(&pool, "2100-12-01 12:00:00+00").await;
    let before = world(&pool).await;
    for h in [&t.id, &s.id] {
        let r = ts::create_task_from_template(&pool, h, "UTC", Some(near_end)).await;
        assert_eq!(code(&r), "date_range");
    }
    assert_eq!(world(&pool).await, before);
    // The last day itself is fine.
    let last = save_tt(&pool, tt("Last", "30", "")).await.unwrap();
    let id = ts::create_task_from_template(&pool, &last.id, "UTC", Some(near_end))
        .await
        .unwrap();
    assert_eq!(task_row(&pool, id).await.2.as_deref(), Some("2100-12-31"));
}

/// TK008-A2: a template row that bypassed the dialog (a reminder or a rule without
/// a due offset cannot be stored, but a text with 11 tags can) is refused again at
/// use by `create_task`'s rules.
#[sqlx::test]
async fn use_checks_the_task_rules_again(pool: PgPool) {
    let h: String = sqlx::query_scalar(
        "INSERT INTO task_templates (text) VALUES ('t #a #b #c #d #e #f #g #h #i #j #k')
         RETURNING public_id::text",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = ts::create_task_from_template(&pool, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "tag_count");
    assert_eq!(world(&pool).await, before);
}

/// TK008-A4 Validation "Handles": malformed, unknown, a task handle, an event
/// template handle and a deleted template's handle all give `template_gone` for
/// use, edit and delete, and nothing is written.
#[sqlx::test]
async fn unknown_task_template_handles_are_template_gone(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let (_, task) = plain(&pool, "a task", None).await;
    let event_t = save_et(&pool, et("Trip", "3", &tag, "", "")).await.unwrap();
    let deleted = save_tt(&pool, tt("Deleted", "", "")).await.unwrap();
    ts::delete_template(&pool, &deleted.id).await.unwrap();
    let keep = save_tt(&pool, tt("Keep", "", "")).await.unwrap();
    let internal: i64 = sqlx::query_scalar("SELECT id FROM task_templates")
        .fetch_one(&pool)
        .await
        .unwrap();
    let before = world(&pool).await;
    let handles = vec![
        "".to_owned(),
        "1".to_owned(),
        internal.to_string(),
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
        let r = ts::create_task_from_template(&pool, h, "UTC", Some(NOW)).await;
        assert_eq!(code(&r), "template_gone", "use {h:?}");
        if !h.is_empty() {
            let r = ts::save_task_template(&pool, h, &tt("x", "", ""), Some(NOW)).await;
            assert_eq!(code(&r), "template_gone", "edit {h:?}");
        }
        let r = ts::delete_template(&pool, h).await;
        assert_eq!(code(&r), "template_gone", "delete {h:?}");
    }
    // A task template handle is not an event template handle and the other way.
    let r = ts::save_task_template(&pool, &event_t.id, &tt("x", "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    let r = ts::create_task_from_template(&pool, &event_t.id, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    let r = ts::save_event_template(&pool, &keep.id, &et("x", "1", &tag, "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_gone");
    assert_eq!(world(&pool).await, before);
}

// ---------------------------------------------------------------------------
// Task templates: save as template, edit, delete
// ---------------------------------------------------------------------------

/// TK008 Validation "Save as template": the text is the title plus ` #tag` per
/// tag, the due date becomes days after today, the start keeps its distance, the
/// rule (without history) and reminder are copied, the description too; the task
/// is unchanged.
#[sqlx::test]
async fn save_task_as_template_copies_the_current_state(pool: PgPool) {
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
    let id = create(&pool, &new, Some(NOW - 1000)).await.unwrap();
    sqlx::query("UPDATE tasks SET description = 'Quarterly numbers' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let h = handle_of(&pool, id).await;
    let task_before = snapshot(&pool, &h).await;
    let saved = ts::save_task_as_template(&pool, &h, "UTC", Some(NOW))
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
    assert_eq!(snapshot(&pool, &h).await, task_before);
    assert_eq!(ts::list(&pool).await.unwrap().tasks, vec![saved.clone()]);
    // Using it again gives the same task shape.
    let copy = ts::create_task_from_template(&pool, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let r = task_row(&pool, copy).await;
    assert_eq!(
        (r.0.as_str(), r.2.as_deref(), r.3.as_deref()),
        ("Report", Some("2026-11-13"), Some("2026-11-10"))
    );
    assert_eq!(
        names_on(&pool, &handle_of(&pool, copy).await).await,
        ["Urgent", "work"]
    );
}

/// TK008 Validation "Save as template": a past due date gives offset 0 and the
/// start keeps its distance but not below 0; no due date gives no offset; an ended
/// rule is not copied.
#[sqlx::test]
async fn save_as_template_with_past_and_missing_dates(pool: PgPool) {
    let (past, _) = plain(&pool, "Past", Some("2026-11-01")).await;
    sqlx::query("UPDATE tasks SET start_date = '2026-10-30' WHERE id = $1")
        .bind(past)
        .execute(&pool)
        .await
        .unwrap();
    let saved = ts::save_task_as_template(&pool, &handle_of(&pool, past).await, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!((saved.due_offset, saved.start_offset), (Some(0), Some(0)));
    let (none, _) = plain(&pool, "Nothing", None).await;
    let saved =
        ts::save_task_as_template(&pool, &handle_of(&pool, none).await, "UTC", Some(NOW + 61))
            .await
            .unwrap();
    assert_eq!((saved.due_offset, saved.start_offset), (None, None));
    assert_eq!(saved.text, "Nothing");
    let (rec, rec_h) = recurring(&pool, "Ended", "2026-11-09").await;
    sqlx::query("UPDATE task_recurrence SET active = false WHERE task_id = $1")
        .bind(rec)
        .execute(&pool)
        .await
        .unwrap();
    let saved = ts::save_task_as_template(&pool, &rec_h, "UTC", Some(NOW + 122))
        .await
        .unwrap();
    assert_eq!(saved.recurrence, None);
    assert_eq!(saved.due_offset, Some(1));
}

/// TK008 Validation "Save as template": a composed text over 200 characters is
/// `template_text_long` and nothing is saved; exactly 200 is fine.
#[sqlx::test]
async fn composed_text_over_200_is_template_text_long(pool: PgPool) {
    let (id, h) = plain(&pool, &"t".repeat(190), None).await;
    let (tag, _) = old_tag(&pool, "abcdefghij").await; // " #abcdefghij" = 12
    link(&pool, id, tag).await;
    let before = world(&pool).await;
    let r = ts::save_task_as_template(&pool, &h, "UTC", Some(NOW)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(world(&pool).await, before);
    let (id2, h2) = plain(&pool, &"u".repeat(189), None).await;
    let (tag2, _) = old_tag(&pool, "abcdefghi").await; // 11 → 200
    link(&pool, id2, tag2).await;
    let saved = ts::save_task_as_template(&pool, &h2, "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(saved.text.chars().count(), 200);
}

/// TK008-A4: "Save as template" with a malformed, unknown or non-task handle is
/// `task_gone` and writes nothing.
#[sqlx::test]
async fn save_as_template_with_bad_task_handles(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let t = save_tt(&pool, tt("A template", "", "")).await.unwrap();
    let before = world(&pool).await;
    for h in ["", "1", "zzz", UNKNOWN, tag.as_str(), t.id.as_str()] {
        let r = ts::save_task_as_template(&pool, h, "UTC", Some(NOW)).await;
        assert_eq!(code(&r), "task_gone", "{h:?}");
    }
    assert_eq!(world(&pool).await, before);
}

/// TK008 Validation "Edit": edit replaces all fields (rule removed or replaced,
/// reminder and description cleared), keeps the handle and does not count toward
/// the limits; delete removes the template and its rule.
#[sqlx::test]
async fn edit_replaces_all_fields_and_delete_removes_the_rule(pool: PgPool) {
    let t = save_tt(
        &pool,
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
    let edited = ts::save_task_template(&pool, &t.id, &tt("New", "", ""), Some(NOW))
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
    let rules: i64 = sqlx::query_scalar("SELECT count(*) FROM task_template_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rules, 0);
    let edited = ts::save_task_template(
        &pool,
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
    assert_eq!(ts::list(&pool).await.unwrap().tasks.len(), 1);
    ts::delete_template(&pool, &t.id).await.unwrap();
    let counts: (i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_templates), (SELECT count(*) FROM task_template_recurrence)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counts, (0, 0));
    assert_eq!(
        code(&ts::delete_template(&pool, &t.id).await),
        "template_gone"
    );
}

/// TK008: tasks created from a template are not linked to it; deleting the
/// template leaves them.
#[sqlx::test]
async fn deleting_a_template_keeps_its_tasks(pool: PgPool) {
    let t = save_tt(&pool, tt("Keep me #k", "1", "")).await.unwrap();
    let id = ts::create_task_from_template(&pool, &t.id, "UTC", Some(NOW))
        .await
        .unwrap();
    ts::delete_template(&pool, &t.id).await.unwrap();
    assert_eq!(task_row(&pool, id).await.0, "Keep me");
    assert_eq!(tag_names(&pool).await, ["k"]);
}

// ---------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------

/// TK008-A5 Validation "Limits": the 101st task template is `template_limit`
/// (also through "Save as template"); editing still works at the limit.
#[sqlx::test]
async fn the_101st_task_template_is_template_limit(pool: PgPool) {
    seed_task_templates(&pool, 99).await;
    let last = save_tt(&pool, tt("hundredth", "", "")).await.unwrap();
    let (_, task) = plain(&pool, "task", None).await;
    let before = world(&pool).await;
    assert_eq!(
        code(&save_tt(&pool, tt("one more", "", "")).await),
        "template_limit"
    );
    let r = ts::save_task_as_template(&pool, &task, "UTC", Some(NOW + 100_000)).await;
    assert_eq!(code(&r), "template_limit");
    assert_eq!(world(&pool).await, before);
    let r = ts::save_task_template(&pool, &last.id, &tt("renamed", "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "ok");
    // Event templates have their own limit.
    let (_, tag) = old_tag(&pool, "T").await;
    assert_eq!(
        code(&save_et(&pool, et("E", "1", &tag, "", "")).await),
        "ok"
    );
}

/// EV002 Validation "Limits": the 21st event template is `template_limit` (also
/// through "Save as template"); editing still works.
#[sqlx::test]
async fn the_21st_event_template_is_template_limit(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    seed_event_templates(&pool, 19).await;
    let last = save_et(&pool, et("Twentieth", "2", &tag, "", ""))
        .await
        .unwrap();
    let event = create_event(
        &pool,
        &ev("Real", "2026-12-01", "2026-12-03", &tag, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = save_et(&pool, et("21st", "2", &tag, "", "")).await;
    assert_eq!(code(&r), "template_limit");
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 100_000)).await;
    assert_eq!(code(&r), "template_limit");
    assert_eq!(world(&pool).await, before);
    let r = ts::save_event_template(
        &pool,
        &last.id,
        &et("Renamed", "3", &tag, "", ""),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
    assert_eq!(code(&save_tt(&pool, tt("task kind", "", "")).await), "ok");
}

/// TK008-A5, EV002 Validation "Limits": the 11th new template within a minute is
/// `template_rate`, shared by both kinds; a minute later it works again.
#[sqlx::test]
async fn the_11th_template_within_a_minute_is_template_rate(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    for i in 0..5 {
        ts::save_task_template(&pool, "", &tt(&format!("t{i}"), "", ""), Some(NOW + i))
            .await
            .unwrap();
        ts::save_event_template(
            &pool,
            "",
            &et(&format!("e{i}"), "1", &tag, "", ""),
            Some(NOW + i),
        )
        .await
        .unwrap();
    }
    let (_, task) = plain(&pool, "task", None).await;
    let before = world(&pool).await;
    let r = ts::save_task_template(&pool, "", &tt("t5", "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    let r = ts::save_event_template(&pool, "", &et("e5", "1", &tag, "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    let r = ts::save_task_as_template(&pool, &task, "UTC", Some(NOW + 10)).await;
    assert_eq!(code(&r), "template_rate");
    assert_eq!(world(&pool).await, before);
    // Editing does not count.
    let first = ts::list(&pool).await.unwrap().tasks.remove(0).id;
    let r = ts::save_task_template(&pool, &first, &tt("edited", "", ""), Some(NOW + 10)).await;
    assert_eq!(code(&r), "ok");
    let r = ts::save_task_template(&pool, "", &tt("t5", "", ""), Some(NOW + 61)).await;
    assert_eq!(code(&r), "ok");
}

/// TK008-A5: concurrent creates cannot pass the rate together (instance lock).
#[sqlx::test]
async fn concurrent_saves_respect_the_rate(pool: PgPool) {
    let results = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for i in 0..16 {
            let pool = pool.clone();
            set.spawn(async move {
                let text = format!("c{i}");
                ts::save_task_template(&pool, "", &tt(&text, "", ""), Some(NOW))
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
#[sqlx::test]
async fn event_template_round_trips_through_the_list(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let (_, pack) = old_tag(&pool, "pack").await;
    let (_, p1) = recurring(&pool, "trash", "2026-11-09").await;
    create_event(
        &pool,
        &ev("Vacation", "2026-12-01", "2026-12-02", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let lines = "1\tPack #travel\n\tBuy tickets\n0\tLeave";
    let saved = save_et(
        &pool,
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
    let list = ts::list(&pool).await.unwrap();
    assert_eq!(list.events, vec![saved]);
    // Tag words of a line are not tags yet.
    assert_eq!(tag_names(&pool).await, ["Trip", "pack"]);
}

/// EV002-A3, A4 Validation "Save": each rule gives its code and writes nothing.
#[sqlx::test]
async fn event_template_rules_give_their_codes_and_write_nothing(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let (_, rec) = recurring(&pool, "rec", "2026-11-09").await;
    let (_, nonrec) = plain(&pool, "plain", None).await;
    let (done_id, done) = recurring(&pool, "done", "2026-11-10").await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(done_id)
        .execute(&pool)
        .await
        .unwrap();
    save_et(&pool, et("Taken", "3", &tag, "", ""))
        .await
        .unwrap();
    let tags11: String = (0..11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let lines51 = vec!["x"; 51].join("\n");
    let long = "n".repeat(51);
    let before = world(&pool).await;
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
        let r = save_et(&pool, *form).await;
        assert_eq!(
            code(&r),
            *want,
            "{:?} {:?}",
            form.name.get(..10),
            form.length
        );
    }
    assert_eq!(world(&pool).await, before);
    // A name that equals a view or event is fine; 366 days and 50 lines are fine.
    let lines50 = vec!["x"; 50].join("\n");
    create_view(
        &pool,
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
    let saved = save_et(&pool, et("work", "366", &tag, &rec, &lines50))
        .await
        .unwrap();
    assert_eq!((saved.length_days, saved.tasks.len()), (Some(366), 50));
}

/// EV002 "Unknown length": an empty (or blank) length is stored as none and listed
/// so. An edit takes it away and gives it back; without it a During line may have 0
/// to 365 days, with it the limit of the length is back and a refused edit writes
/// nothing.
#[sqlx::test]
async fn an_event_template_may_have_no_length(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "Trip").await;
    let long = "during\t200\tReport\nduring\t365\tLast\nduring\t0\tArrive";
    let refused = save_et(&pool, et("Work trip", "7", &tag, "", long)).await;
    assert_eq!(code(&refused), "template_offset");
    let blank = save_et(&pool, et("Blank", "  ", &tag, "", ""))
        .await
        .unwrap();
    assert_eq!(blank.length_days, None);
    let t = save_et(&pool, et("Work trip", "7", &tag, "", "during\t6\tReport"))
        .await
        .unwrap();
    assert_eq!(t.length_days, Some(7));
    let edit = async |length: &str, lines: &str| {
        let form = et("Work trip", length, &tag, "", lines);
        ts::save_event_template(&pool, &t.id, &form, Some(NOW)).await
    };
    let edited = edit("", long).await.unwrap();
    assert_eq!((&edited.id, edited.length_days), (&t.id, None));
    let days: Vec<_> = edited.tasks.iter().map(|l| l.days_before).collect();
    assert_eq!(days, [Some(200), Some(365), Some(0)]);
    let list = ts::list(&pool).await.unwrap();
    assert!(list.events.contains(&edited));
    let before = world(&pool).await;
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
    assert_eq!(world(&pool).await, before);
    let back = edit("201", "during\t200\tReport").await.unwrap();
    assert_eq!(back.length_days, Some(201));
}

/// EV002 "Using such a template": the end date has to be chosen (`date_invalid`
/// without one, nothing written); During tasks after the end are due on the last
/// day, for an event of one day and of several. "Save as template" from such an event
/// stores the length of the event.
#[sqlx::test]
async fn using_a_template_without_a_length(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "Trip").await;
    let lines =
        "1\tPack\nstart_day\t0\tArrive\nduring\t2\tMeet\nduring\t200\tReport\nafter\t0\tUnpack";
    let t = save_et(&pool, et("Work trip", "", &tag, "", lines))
        .await
        .unwrap();
    let before = world(&pool).await;
    let no_end = ev("Open", "2027-01-10", "", &tag, "");
    let r = create_event_from(&pool, &no_end, Some(&t.id), Some(NOW)).await;
    assert_eq!(code(&r), "date_invalid");
    assert_eq!(world(&pool).await, before);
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
        let event = create_event_from(&pool, &form, Some(&t.id), Some(NOW + 100 * n))
            .await
            .unwrap();
        let due: Vec<(String, String)> = sqlx::query_as(
            "SELECT title, to_char(due_date, 'YYYY-MM-DD') FROM tasks ORDER BY id DESC LIMIT 5",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        for (title, day) in ["Pack", "Arrive", "Meet", "Report", "Unpack"]
            .iter()
            .zip(want)
        {
            let made = due.iter().find(|d| d.0 == *title).unwrap();
            assert_eq!(made.1, format!("2027-{day}"), "{title}, end {end}");
        }
        let saved = ts::save_event_as_template(&pool, &event.id, Some(NOW + 1000 + 100 * n))
            .await
            .unwrap();
        assert_eq!(saved.length_days, Some([1, 4][n as usize]));
    }
}

/// EV002: editing an event template replaces all fields (tags, pauses, lines) and
/// keeps the handle; renaming to its own name in another case is fine, to another
/// template's name is `template_name_taken`.
#[sqlx::test]
async fn edit_replaces_the_event_template(pool: PgPool) {
    let (_, a) = old_tag(&pool, "A").await;
    let (_, b) = old_tag(&pool, "B").await;
    let (_, p) = recurring(&pool, "trash", "2026-11-09").await;
    let t = save_et(&pool, et("Trip", "3", &a, &p, "1\tone\n2\ttwo"))
        .await
        .unwrap();
    save_et(&pool, et("Other", "3", &a, "", "")).await.unwrap();
    let edited =
        ts::save_event_template(&pool, &t.id, &et("TRIP", "5", &b, "", "\tthree"), Some(NOW))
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
    let before = world(&pool).await;
    let r = ts::save_event_template(&pool, &t.id, &et("other", "5", &b, "", ""), Some(NOW)).await;
    assert_eq!(code(&r), "template_name_taken");
    assert_eq!(world(&pool).await, before);
}

/// EV002-A4 Validation "Handles": malformed, unknown, task, view, event and task
/// template handles give `template_gone` for edit, delete and use in
/// `create_event`; nothing is written.
#[sqlx::test]
async fn unknown_event_template_handles_are_template_gone(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let (_, task) = plain(&pool, "task", None).await;
    let view = create_view(
        &pool,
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
        &pool,
        &ev("E", "2026-12-01", "2026-12-02", &tag, ""),
        Some(NOW - 500),
    )
    .await
    .unwrap();
    let task_t = save_tt(&pool, tt("tt", "", "")).await.unwrap();
    let gone = save_et(&pool, et("Gone", "1", &tag, "", "x"))
        .await
        .unwrap();
    ts::delete_template(&pool, &gone.id).await.unwrap();
    let before = world(&pool).await;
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
        let r = ts::save_event_template(&pool, h, &et("x", "1", &tag, "", ""), Some(NOW)).await;
        assert_eq!(code(&r), "template_gone", "edit {h:?}");
        let r = create_event_from(
            &pool,
            &ev("New", "2026-12-10", "2026-12-11", &tag, ""),
            Some(h),
            Some(NOW),
        )
        .await;
        assert_eq!(code(&r), "template_gone", "use {h:?}");
        if *h != task_t.id {
            let r = ts::delete_template(&pool, h).await;
            assert_eq!(code(&r), "template_gone", "delete {h:?}");
        }
    }
    assert_eq!(world(&pool).await, before);
    // An empty template handle means "none".
    let r = create_event_from(
        &pool,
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
#[sqlx::test]
async fn using_an_event_template_creates_the_event_and_its_tasks(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let t = save_et(
        &pool,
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
        &pool,
        &ev("Vacation", "2026-12-20", "2026-12-26", &trip, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let rows: Vec<LineTask> = sqlx::query_as(
        "SELECT title, due_date::text, start_date::text, to_char(remind_at, 'HH24:MI'),
                    public_id::text FROM tasks ORDER BY title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(rows.len(), 3);
    let by = |title: &str| rows.iter().find(|r| r.0 == title).unwrap().clone();
    let pack = by("Pack");
    assert_eq!(
        (pack.1.as_deref(), pack.2.as_deref(), pack.3.as_deref()),
        (Some("2026-12-17"), None, None)
    );
    assert_eq!(names_on(&pool, &pack.4).await, ["Trip", "travel"]);
    let buy = by("Buy sunscreen");
    assert_eq!(buy.1, None);
    assert_eq!(names_on(&pool, &buy.4).await, ["Trip"]);
    let leave = by("Leave home");
    assert_eq!(leave.1.as_deref(), Some("2026-12-20"));
    let rules: i64 = sqlx::query_scalar("SELECT count(*) FROM task_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rules, 0);
    let listed = list(&pool, View::Event(event.id.clone()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        titles(&listed.active),
        ["Buy sunscreen", "Leave home", "Pack"]
    );
    // The template is unchanged and can be used again (another name).
    let again = create_event_from(
        &pool,
        &ev("Vacation 2", "2027-01-10", "2027-01-16", &trip, ""),
        Some(&t.id),
        Some(NOW + 61),
    )
    .await;
    assert_eq!(code(&again), "ok");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 6);
}

/// EV002 Validation "Use": a line whose tags and the event's tags are more than 10
/// gives `tag_count`; a due date before 2000-01-01 gives `date_range`; nothing is
/// written in either case.
#[sqlx::test]
async fn line_rules_are_checked_at_use(pool: PgPool) {
    let mut handles = Vec::new();
    for i in 0..5 {
        handles.push(old_tag(&pool, &format!("ev{i}")).await.1);
    }
    let event_tags = handles.join(" ");
    let t = save_et(
        &pool,
        et("Many", "2", &event_tags, "", "t #a #b #c #d #e #f"),
    )
    .await
    .unwrap();
    let early = save_et(&pool, et("Early", "2", &handles[0], "", "5\tbefore"))
        .await
        .unwrap();
    let before = world(&pool).await;
    let r = create_event_from(
        &pool,
        &ev("E", "2026-12-01", "2026-12-02", &event_tags, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "tag_count");
    let r = create_event_from(
        &pool,
        &ev("E", "2000-01-02", "2000-01-03", &handles[0], ""),
        Some(&early.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "date_range");
    assert_eq!(world(&pool).await, before);
    // A line tag equal to an event tag counts once: 5 + 6 with one overlap is 10.
    let ok = save_et(
        &pool,
        et("Ok", "2", &event_tags, "", "t #EV0 #a #b #c #d #e"),
    )
    .await
    .unwrap();
    let r = create_event_from(
        &pool,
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
#[sqlx::test]
async fn using_an_event_template_is_all_or_nothing(pool: PgPool) {
    let (_, trip) = old_tag(&pool, "Trip").await;
    let (_, p) = recurring(&pool, "trash", "2026-12-02").await;
    let t = save_et(&pool, et("Trip", "3", &trip, &p, "1\tone #newtag\n\ttwo"))
        .await
        .unwrap();
    let form = ev("Trip", "2026-12-01", "2026-12-03", &trip, &p);
    let later = NOW + 10_000;
    let attempt = |now: i64| create_event_from(&pool, &form, Some(t.id.as_str()), Some(now));
    // task_limit: 499 active, two lines.
    sqlx::query(
        "INSERT INTO tasks (title, created_at) SELECT 'a' || g, '2020-01-01' FROM generate_series(1, 498) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(
        world(&pool).await,
        before,
        "task_limit: the paused task did not move"
    );
    // task_total: 1999 tasks in all.
    sqlx::query("UPDATE tasks SET completed_at = '2020-01-02' WHERE title LIKE 'a%'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT 'c' || g, '2020-01-01', '2020-01-02' FROM generate_series(1, 1500) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "task_total");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM tasks WHERE title LIKE 'a%' OR title LIKE 'c%'")
        .execute(&pool)
        .await
        .unwrap();
    // tag_limit: 100 tags.
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'g' || g, 'g' || g, '2020-01-01' FROM generate_series(1, 99) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "tag_limit");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM tags WHERE name LIKE 'g%'")
        .execute(&pool)
        .await
        .unwrap();
    // tag_rate: 20 tags created within the minute.
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'r' || g, 'r' || g, to_timestamp($1::bigint) FROM generate_series(1, 20) g",
    )
    .bind(later - 5)
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "tag_rate");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM tags WHERE name LIKE 'r%'")
        .execute(&pool)
        .await
        .unwrap();
    // view_rate: 5 views or events in the last minute.
    sqlx::query(
        "INSERT INTO views (name, name_key, match_mode, due_from, created_at)
         SELECT 'v' || g, 'v' || g, 'all', DATE '2026-01-01', to_timestamp($1::bigint)
           FROM generate_series(1, 5) g",
    )
    .bind(later - 5)
    .execute(&pool)
    .await
    .unwrap();
    let before = world(&pool).await;
    let r = attempt(later).await;
    assert_eq!(code(&r), "view_rate");
    assert_eq!(world(&pool).await, before);
    // event_limit: 100 events; the 20 views beside them do not count.
    sqlx::query(
        "INSERT INTO views (name, name_key, match_mode, due_from, created_at)
         SELECT 'w' || g, 'w' || g, 'all', DATE '2026-01-01', '2020-01-01'
           FROM generate_series(1, 15) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    seed_events(&pool, 100).await;
    let before = world(&pool).await;
    let r = attempt(later + 3600).await;
    assert_eq!(code(&r), "event_limit");
    assert_eq!(world(&pool).await, before);
    // With room again (and still 20 views), it works and creates everything at once.
    sqlx::query("DELETE FROM events")
        .execute(&pool)
        .await
        .unwrap();
    let r = attempt(later + 3600).await;
    assert_eq!(code(&r), "ok");
    let counts: (i64, i64) =
        sqlx::query_as("SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM tasks)")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(counts, (1, 3));
}

/// templates.md: the per-minute task rate is not applied to the tasks of an event
/// template (the event rate bounds them).
#[sqlx::test]
async fn event_template_tasks_skip_the_task_rate(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let lines = vec!["x"; 30].join("\n");
    let t = save_et(&pool, et("Big", "2", &tag, "", &lines))
        .await
        .unwrap();
    let r = create_event_from(
        &pool,
        &ev("Big", "2026-12-01", "2026-12-02", &tag, ""),
        Some(&t.id),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 30);
}

/// EV002-A5 Validation: the tags and pauses sent with the form are used, not the
/// template's; the event's pauses equal what was sent.
#[sqlx::test]
async fn the_forms_tags_and_pauses_win_over_the_template(pool: PgPool) {
    let (_, a) = old_tag(&pool, "A").await;
    let (_, b) = old_tag(&pool, "B").await;
    let (p_id, p) = recurring(&pool, "trash", "2026-12-02").await;
    let (_, q) = recurring(&pool, "plants", "2026-12-02").await;
    let t = save_et(&pool, et("Trip", "3", &a, &p, "line"))
        .await
        .unwrap();
    let event = create_event_from(
        &pool,
        &ev("Trip", "2026-12-01", "2026-12-03", &b, &q),
        Some(&t.id),
        Some(NOW),
    )
    .await
    .unwrap();
    let event_tags: Vec<String> = sqlx::query_scalar(
        "SELECT g.name FROM event_tags et JOIN tags g ON g.id = et.tag_id
           JOIN events e ON e.id = et.event_id WHERE e.public_id = $1::uuid",
    )
    .bind(&event.id)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(event_tags, ["B"]);
    let paused: Vec<String> = sqlx::query_scalar(
        "SELECT t.public_id::text FROM event_pauses ep JOIN tasks t ON t.id = ep.task_id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(paused, vec![q]);
    let due: String = sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE id = $1")
        .bind(p_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(due, "2026-12-02", "the template's pause was not applied");
    let line: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'line'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(names_on(&pool, &line).await, ["B"]);
}

/// EV002-A5 Validation: the dialog prefill (the template's `pauses`) lists only
/// active recurring tasks: a deleted task drops out (cascade), a task whose rule
/// ended or that is completed is left out.
#[sqlx::test]
async fn the_prefill_lists_only_active_recurring_tasks(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let (_, keep) = recurring(&pool, "keep", "2026-11-09").await;
    let (ended, ended_h) = recurring(&pool, "ended", "2026-11-09").await;
    let (done, done_h) = recurring(&pool, "done", "2026-11-09").await;
    let (_, deleted_h) = recurring(&pool, "deleted", "2026-11-09").await;
    let pauses = format!("{keep} {ended_h} {done_h} {deleted_h}");
    let t = save_et(&pool, et("Trip", "3", &tag, &pauses, ""))
        .await
        .unwrap();
    assert_eq!(t.pauses.len(), 4);
    sqlx::query("UPDATE task_recurrence SET active = false WHERE task_id = $1")
        .bind(ended)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(done)
        .execute(&pool)
        .await
        .unwrap();
    delete_task(&pool, &deleted_h).await.unwrap();
    let listed = ts::list(&pool).await.unwrap().events.remove(0);
    assert_eq!(listed.pauses, vec![keep]);
    let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM event_template_pauses")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows, 3, "the deleted task's pause went with it (cascade)");
    // Removing the rule entirely (no task_recurrence row) also leaves it out.
    sqlx::query("DELETE FROM task_recurrence")
        .execute(&pool)
        .await
        .unwrap();
    assert!(ts::list(&pool).await.unwrap().events[0].pauses.is_empty());
}

// ---------------------------------------------------------------------------
// Event templates: save as template
// ---------------------------------------------------------------------------

/// EV002 Validation "Save as template": name, length, tags, pauses and one line
/// per active task of the event (newest first; tags without the event's tags;
/// days = start − due, none for no due date or a due date on or after the start);
/// completed and unrelated tasks are left out.
#[sqlx::test]
async fn save_event_as_template_takes_the_events_state(pool: PgPool) {
    let (trip_id, trip) = old_tag(&pool, "Trip").await;
    let (x_id, _) = old_tag(&pool, "Extra").await;
    let (_, p) = recurring(&pool, "trash", "2026-11-09").await;
    let event = create_event(
        &pool,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, &p),
        Some(NOW),
    )
    .await
    .unwrap();
    let mk = |title: &'static str, due: Option<&'static str>, k: i64| {
        let pool = pool.clone();
        async move {
            let id: i64 = sqlx::query_scalar(
                "INSERT INTO tasks (title, due_date, created_at)
                 VALUES ($1, $2::date, '2026-01-01'::timestamptz + $3 * interval '1 minute')
                 RETURNING id",
            )
            .bind(title)
            .bind(due)
            .bind(k as i32)
            .fetch_one(&pool)
            .await
            .unwrap();
            id
        }
    };
    let before3 = mk("Before three", Some("2026-12-17"), 1).await;
    let no_due = mk("No due", None, 2).await;
    let on_start = mk("On start", Some("2026-12-20"), 3).await;
    let after = mk("After start", Some("2026-12-22"), 4).await;
    let done = mk("Done", Some("2026-12-18"), 5).await;
    let other = mk("Unrelated", Some("2026-12-18"), 6).await;
    for id in [before3, no_due, on_start, after, done] {
        link(&pool, id, trip_id).await;
    }
    link(&pool, before3, x_id).await;
    link(&pool, other, x_id).await;
    sqlx::query("UPDATE tasks SET completed_at = now() WHERE id = $1")
        .bind(done)
        .execute(&pool)
        .await
        .unwrap();
    let saved = ts::save_event_as_template(&pool, &event.id, Some(NOW + 1))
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
#[sqlx::test]
async fn save_event_as_template_refusals(pool: PgPool) {
    let (trip_id, trip) = old_tag(&pool, "Trip").await;
    let event = create_event(
        &pool,
        &ev("Holiday", "2026-12-20", "2026-12-26", &trip, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    // Taken name (another case).
    save_et(&pool, et("HOLIDAY", "2", &trip, "", ""))
        .await
        .unwrap();
    let before = world(&pool).await;
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 1000)).await;
    assert_eq!(code(&r), "template_name_taken");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM event_templates")
        .execute(&pool)
        .await
        .unwrap();
    // Text too long.
    let (long_id, _) = plain(&pool, &"l".repeat(195), None).await;
    let (x_id, _) = old_tag(&pool, "Extra").await;
    link(&pool, long_id, trip_id).await;
    link(&pool, long_id, x_id).await;
    let before = world(&pool).await;
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 2000)).await;
    assert_eq!(code(&r), "template_text_long");
    assert_eq!(world(&pool).await, before);
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    // 51 tasks.
    sqlx::query(
        "INSERT INTO tasks (title, created_at) SELECT 'e' || g, '2020-01-01' FROM generate_series(1, 51) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) SELECT id, $1 FROM tasks")
        .bind(trip_id)
        .execute(&pool)
        .await
        .unwrap();
    let before = world(&pool).await;
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 3000)).await;
    assert_eq!(code(&r), "template_tasks");
    assert_eq!(world(&pool).await, before);
    // 50 is fine.
    sqlx::query("DELETE FROM tasks WHERE title = 'e1'")
        .execute(&pool)
        .await
        .unwrap();
    let saved = ts::save_event_as_template(&pool, &event.id, Some(NOW + 4000))
        .await
        .unwrap();
    assert_eq!(saved.tasks.len(), 50);
}

/// EV002-A4: "Save as template" with a malformed, unknown, task, view, tag or
/// template handle is `view_gone`, nothing written.
#[sqlx::test]
async fn save_event_as_template_with_bad_handles(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let (_, task) = plain(&pool, "task", None).await;
    let view = create_view(
        &pool,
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
    let t = save_et(&pool, et("Tpl", "1", &tag, "", "")).await.unwrap();
    let before = world(&pool).await;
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
        let r = ts::save_event_as_template(&pool, h, Some(NOW + 100)).await;
        assert_eq!(code(&r), "view_gone", "{h:?}");
    }
    assert_eq!(world(&pool).await, before);
}

/// EV002: an event longer than 366 days cannot become a template
/// (`template_length`), nothing written.
#[sqlx::test]
async fn save_event_as_template_of_a_long_event(pool: PgPool) {
    let (_, tag) = old_tag(&pool, "T").await;
    let event = create_event(
        &pool,
        &ev("Year", "2026-01-01", "2027-06-30", &tag, ""),
        Some(NOW),
    )
    .await;
    let Ok(event) = event else {
        // The event rules already refuse such a period: nothing to check.
        return;
    };
    let before = world(&pool).await;
    let r = ts::save_event_as_template(&pool, &event.id, Some(NOW + 100)).await;
    assert_eq!(code(&r), "template_length");
    assert_eq!(world(&pool).await, before);
}

// ---------------------------------------------------------------------------
// Tags and cascades
// ---------------------------------------------------------------------------

/// EV002 Validation: a tag used by an event template is kept by the orphan
/// cleanup (removing it from its last task, deleting the last event that used
/// it); editing the template to drop it, or deleting the template, cleans it up.
#[sqlx::test]
async fn template_tags_are_kept_by_the_orphan_cleanup(pool: PgPool) {
    let (_, keep) = old_tag(&pool, "Keep").await;
    let (_, other) = old_tag(&pool, "Other").await;
    let (task_id, task) = plain(&pool, "task", None).await;
    let keep_id: i64 = sqlx::query_scalar("SELECT id FROM tags WHERE name = 'Keep'")
        .fetch_one(&pool)
        .await
        .unwrap();
    link(&pool, task_id, keep_id).await;
    let event = create_event(
        &pool,
        &ev("Ev", "2026-12-01", "2026-12-02", &keep, ""),
        Some(NOW),
    )
    .await
    .unwrap();
    let t = save_et(&pool, et("Tpl", "2", &keep, "", "")).await.unwrap();
    remove_task_tag(&pool, &task, &keep).await.unwrap();
    delete_event(&pool, &event.id).await.unwrap();
    assert!(
        tag_names(&pool).await.contains(&"Keep".to_owned()),
        "kept by the template"
    );
    // The template still lists it and can be used.
    let r = create_event_from(
        &pool,
        &ev("Ev2", "2026-12-01", "2026-12-02", &keep, ""),
        Some(&t.id),
        Some(NOW + 100),
    )
    .await;
    assert_eq!(code(&r), "ok");
    let e2 = r.unwrap();
    delete_event(&pool, &e2.id).await.unwrap();
    // Editing to another tag removes the now unused one.
    ts::save_event_template(&pool, &t.id, &et("Tpl", "2", &other, "", ""), Some(NOW))
        .await
        .unwrap();
    assert!(!tag_names(&pool).await.contains(&"Keep".to_owned()));
    // Deleting the template removes "Other" (used by nothing else).
    ts::delete_template(&pool, &t.id).await.unwrap();
    assert!(tag_names(&pool).await.is_empty());
}

/// EV002: a tag still used elsewhere stays after the template is deleted or
/// edited away.
#[sqlx::test]
async fn template_cleanup_keeps_tags_used_elsewhere(pool: PgPool) {
    let (tag_id, tag) = old_tag(&pool, "Shared").await;
    let (_, other) = old_tag(&pool, "Other").await;
    let (task_id, _) = plain(&pool, "task", None).await;
    link(&pool, task_id, tag_id).await;
    let t1 = save_et(&pool, et("One", "2", &tag, "", "")).await.unwrap();
    let t2 = save_et(&pool, et("Two", "2", &tag, "", "")).await.unwrap();
    ts::delete_template(&pool, &t1.id).await.unwrap();
    ts::save_event_template(&pool, &t2.id, &et("Two", "2", &other, "", ""), Some(NOW))
        .await
        .unwrap();
    assert_eq!(tag_names(&pool).await, ["Other", "Shared"]);
}

// ---------------------------------------------------------------------------
// Migration CHECKs (second layer)
// ---------------------------------------------------------------------------

/// TK008-A2, EV002-A3: rows that bypass the application are refused by the
/// database `CHECK`s and keys.
#[sqlx::test]
async fn the_database_refuses_bad_template_rows(pool: PgPool) {
    let (tag_id, _) = old_tag(&pool, "T").await;
    let (task_id, _) = plain(&pool, "task", None).await;
    let tt_id: i64 =
        sqlx::query_scalar("INSERT INTO task_templates (text) VALUES ('ok') RETURNING id")
            .fetch_one(&pool)
            .await
            .unwrap();
    let et_id: i64 = sqlx::query_scalar(
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('Ok', 'ok', 3) RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let long = "x".repeat(201);
    let bad: Vec<String> = vec![
        "INSERT INTO task_templates (text) VALUES ('')".into(),
        format!("INSERT INTO task_templates (text) VALUES ('{long}')"),
        "INSERT INTO task_templates (text, description) VALUES ('t', '')".into(),
        format!(
            "INSERT INTO task_templates (text, description) VALUES ('t', '{}')",
            "d".repeat(2001)
        ),
        "INSERT INTO task_templates (text, due_offset) VALUES ('t', -1)".into(),
        "INSERT INTO task_templates (text, due_offset) VALUES ('t', 366)".into(),
        "INSERT INTO task_templates (text, start_offset) VALUES ('t', -1)".into(),
        "INSERT INTO task_templates (text, start_offset) VALUES ('t', 366)".into(),
        "INSERT INTO task_templates (text, due_offset, start_offset) VALUES ('t', 3, 5)".into(),
        "INSERT INTO task_templates (text, due_offset, remind_at) VALUES ('t', 1, '07:03')".into(),
        "INSERT INTO task_templates (text, due_offset, remind_at) VALUES ('t', 1, '07:05:30')"
            .into(),
        "INSERT INTO task_templates (text, remind_at) VALUES ('t', '07:00')".into(),
        format!(
            "INSERT INTO task_templates (public_id, text) SELECT public_id, 'dup' FROM task_templates WHERE id = {tt_id}"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind) VALUES ({tt_id}, 'daily')"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, weekday) VALUES ({tt_id}, 'weekly', '8')"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, weekday) VALUES ({tt_id}, 'weekly', '')"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, weekday) VALUES ({tt_id}, 'weekly', '21')"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, day) VALUES ({tt_id}, 'monthly_day', 32)"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, month, day) VALUES ({tt_id}, 'yearly', 2, 30)"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, n, unit) VALUES ({tt_id}, 'interval', 0, 'day')"
        ),
        format!(
            "INSERT INTO task_template_recurrence (template_id, kind, n, unit) VALUES ({tt_id}, 'after_done', 3, 'year')"
        ),
        "INSERT INTO task_template_recurrence (template_id, kind) VALUES (999999, 'monthly_first')"
            .into(),
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('', 'x', 3)".into(),
        format!(
            "INSERT INTO event_templates (name, name_key, length_days) VALUES ('{}', 'y', 3)",
            "n".repeat(51)
        ),
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('a', 'a', 0)".into(),
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('a', 'a', 367)".into(),
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('OK', 'ok', 3)".into(),
        format!("INSERT INTO event_template_tags (template_id, tag_id) VALUES ({et_id}, 999999)"),
        format!(
            "INSERT INTO event_template_pauses (template_id, task_id) VALUES ({et_id}, 999999)"
        ),
        format!(
            "INSERT INTO event_template_pauses (template_id, task_id) VALUES (999999, {task_id})"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text) VALUES ({et_id}, 50, 'x')"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text) VALUES ({et_id}, -1, 'x')"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text) VALUES ({et_id}, 0, '')"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text) VALUES ({et_id}, 0, '{long}')"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text, days_before) VALUES ({et_id}, 0, 'x', -1)"
        ),
        format!(
            "INSERT INTO event_template_tasks (template_id, position, text, days_before) VALUES ({et_id}, 0, 'x', 366)"
        ),
    ];
    for sql in &bad {
        // Each statement in its own transaction (the deferred tag key is checked at
        // commit).
        let mut tx = pool.begin().await.unwrap();
        let r = sqlx::query(sqlx::AssertSqlSafe(sql.clone()))
            .execute(&mut *tx)
            .await;
        let r = match r {
            Ok(_) => tx.commit().await.map(|_| ()),
            Err(e) => Err(e),
        };
        assert!(r.is_err(), "accepted: {sql}");
    }
    // Duplicate lines at one position, and a tag that is used by a template
    // cannot be deleted.
    sqlx::query(
        "INSERT INTO event_template_tasks (template_id, position, text) VALUES ($1, 0, 'a')",
    )
    .bind(et_id)
    .execute(&pool)
    .await
    .unwrap();
    let dup = sqlx::query(
        "INSERT INTO event_template_tasks (template_id, position, text) VALUES ($1, 0, 'b')",
    )
    .bind(et_id)
    .execute(&pool)
    .await;
    assert!(dup.is_err());
    sqlx::query("INSERT INTO event_template_tags (template_id, tag_id) VALUES ($1, $2)")
        .bind(et_id)
        .bind(tag_id)
        .execute(&pool)
        .await
        .unwrap();
    let del = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(tag_id)
        .execute(&pool)
        .await;
    assert!(del.is_err(), "a template's tag cannot be deleted");
    // Deleting the templates cascades to their rules, tags, pauses and lines.
    sqlx::query(
        "INSERT INTO task_template_recurrence (template_id, kind) VALUES ($1, 'monthly_first')",
    )
    .bind(tt_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("INSERT INTO event_template_pauses (template_id, task_id) VALUES ($1, $2)")
        .bind(et_id)
        .bind(task_id)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM task_templates")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM event_templates")
        .execute(&pool)
        .await
        .unwrap();
    let left: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_template_recurrence), (SELECT count(*) FROM event_template_tags),
                (SELECT count(*) FROM event_template_pauses), (SELECT count(*) FROM event_template_tasks)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, (0, 0, 0, 0));
    // Valid edge rows are accepted.
    for sql in [
        "INSERT INTO task_templates (text, due_offset, start_offset, remind_at) VALUES ('t', 365, 365, '23:55')",
        "INSERT INTO task_templates (text, start_offset) VALUES ('t', 365)",
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('L', 'l', 366)",
    ] {
        sqlx::query(sql).execute(&pool).await.unwrap();
    }
}

// ---------------------------------------------------------------------------
// Choose tasks
// ---------------------------------------------------------------------------

/// EV002 "Choose tasks": the active tasks newest first, subtasks included and
/// completed ones not, each with its handle and the title plus ` #tag` per tag
/// by name (case-insensitive); the bare title without tags; empty with no tasks.
#[sqlx::test]
async fn task_choices_are_the_active_tasks_newest_first(pool: PgPool) {
    assert_eq!(ts::task_choices(&pool).await.unwrap(), vec![]);
    // Inserted in another order than their creation times.
    let (parent, parent_h) = plain(&pool, "Pack bags", Some("2026-12-01")).await;
    let (newest, newest_h) = plain(&pool, "Book hotel", None).await;
    let (sub, sub_h) = plain(&pool, "Find passport", None).await;
    let (done, _) = plain(&pool, "Already done", None).await;
    for (id, day) in [(parent, 1), (sub, 2), (done, 3), (newest, 4)] {
        sqlx::query("UPDATE tasks SET created_at = make_date(2026, 10, $2) WHERE id = $1")
            .bind(id)
            .bind(day)
            .execute(&pool)
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tasks SET parent_id = $2 WHERE id = $1")
        .bind(sub)
        .bind(parent)
        .execute(&pool)
        .await
        .unwrap();
    complete_at(&pool, done, "2026-10-05 12:00+00").await;
    // Linked out of name order; "Zoo" sorts before "apple" by bytes only.
    for name in ["Zoo", "apple", "Home"] {
        let (tag, _) = old_tag(&pool, name).await;
        link(&pool, parent, tag).await;
        if name == "apple" {
            link(&pool, done, tag).await;
        }
    }
    let got: Vec<(String, String)> = ts::task_choices(&pool)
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
#[sqlx::test]
async fn a_chosen_text_is_saved_as_a_line_unchanged(pool: PgPool) {
    let new = NewTask {
        title: "Pack <b>bags</b> & \"ät\" #Travel #Home/Attic",
        due: "",
        start: "",
        tags: "",
        recur: RecurFields::default(),
        remind: "",
    };
    create(&pool, &new, Some(NOW)).await.unwrap();
    let (_, tag) = old_tag(&pool, "Trip").await;
    let text = ts::task_choices(&pool).await.unwrap().remove(0).text;
    let line = format!("before\t\t{text}");
    let saved = save_et(&pool, et("Trip", "3", &tag, "", &line))
        .await
        .unwrap();
    assert_eq!(saved.tasks.len(), 1);
    let stored: Vec<(String, Option<i32>, String)> =
        sqlx::query_as("SELECT text, days_before, phase FROM event_template_tasks")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        stored,
        [(
            "Pack <b>bags</b> & \"ät\" #Home/Attic #Travel".to_owned(),
            None,
            "before".to_owned()
        )]
    );
    assert_eq!(saved.tasks[0].text, text);
}

/// TK001 "Forever or until": a template has no last day. "Save as template" leaves it
/// out and keeps the task's own, and a task made from the template repeats forever.
#[sqlx::test]
async fn save_as_template_leaves_out_the_last_day(pool: PgPool) {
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
    let id = create(&pool, &new, Some(NOW - 1000)).await.unwrap();
    let h = handle_of(&pool, id).await;
    let saved = ts::save_task_as_template(&pool, &h, "UTC", Some(NOW))
        .await
        .unwrap();
    let spec = saved.recurrence.clone().unwrap();
    assert_eq!((spec.kind.as_str(), spec.until), ("interval", None));
    let copy = ts::create_task_from_template(&pool, &saved.id, "UTC", Some(NOW))
        .await
        .unwrap();
    let stored: Vec<(i64, Option<String>)> =
        sqlx::query_as("SELECT task_id, until::text FROM task_recurrence ORDER BY task_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(stored, [(id, Some("2026-12-31".into())), (copy, None)]);
}
