//! TK008 and EV002 in backups (`design/backup-format.md`, `design/templates.md`):
//! the optional `task_templates` and `event_templates` lists of version 1 are
//! exported and restored with their ids, a file without them restores with no
//! templates, the export leaves empty lists out, stale pauses are left out, and
//! hostile template values are refused with the app's codes at the right
//! position (`task_templates[i]`, `event_templates[i]`) while nothing changes.

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::{
    backup::{check::check, format},
    tasks::{
        template_store as ts,
        templates::{EventTemplateForm, TaskTemplateForm},
    },
};

/// "Now" for direct calls of the checker: 2030-03-17, after every fixture instant.
const CHECK_NOW: i64 = 1_900_000_000;

/// The rich fixture plus two task templates (one with every field, one plain) and
/// one event template with two tags, a pause and two lines.
pub(super) fn with_templates() -> Value {
    let mut f = rich();
    set(
        &mut f,
        "task_templates",
        json!([
            {
                "id": id(500), "text": "Water the flowers #home", "description": "Blue can",
                "due_offset": 2, "start_offset": 1, "remind_at": "07:00",
                "recurrence": { "kind": "weekly", "n": null, "unit": null,
                                "weekdays": [1, 4], "month": null, "day": null },
                "created_at": "2026-04-01T09:00:00Z"
            },
            {
                "id": id(501), "text": "Plain", "description": null, "due_offset": null,
                "start_offset": null, "remind_at": null, "recurrence": null,
                "created_at": "2026-04-02T09:00:00Z"
            }
        ]),
    );
    set(
        &mut f,
        "event_templates",
        json!([
            {
                "id": id(600), "name": "Vacation", "length_days": 14,
                "tags": [id(4), id(1)], "pauses": [id(101)],
                "tasks": [
                    { "text": "Pack #travel", "days_before": 1 },
                    { "text": "Buy tickets", "days_before": null }
                ],
                "created_at": "2026-04-03T09:00:00Z"
            }
        ]),
    );
    f
}

/// Posts `file` and asserts the error `want`, and that nothing changed.
pub(super) async fn refused(
    router: &axum::Router,
    token: &str,
    before: &Value,
    file: Vec<u8>,
    want: &str,
    what: &str,
) {
    let reply = restore(router, Restore::new(token, file)).await;
    assert_eq!(error_code(&reply), want, "{what}");
    assert_eq!(
        &exported(router, token).await,
        before,
        "{what}: data changed"
    );
}

/// The checker's error (code, position) for a file, or `None` when it passes.
pub(super) fn check_error(file: &Value) -> Option<(String, String)> {
    let parsed = match format::parse(&bytes(file)) {
        Ok(parsed) => parsed,
        Err(e) => return Some((e.code.to_owned(), e.at)),
    };
    check(&parsed, CHECK_NOW)
        .err()
        .map(|e| (e.code.to_owned(), e.at))
}

/// Template row counts: task templates, their rules, event templates, their
/// tags, pauses and lines.
async fn template_counts(pool: &PgPool) -> (i64, i64, i64, i64, i64, i64) {
    sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_templates), (SELECT count(*) FROM task_template_recurrence),
                (SELECT count(*) FROM event_templates), (SELECT count(*) FROM event_template_tags),
                (SELECT count(*) FROM event_template_pauses), (SELECT count(*) FROM event_template_tasks)",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// TK008, EV002 "Backup": templates are restored with their ids and every field,
/// and the export gives the same lists back (export, restore, export is stable).
#[sqlx::test]
async fn templates_round_trip_through_a_backup(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_templates()))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(template_counts(&pool).await, (2, 1, 1, 2, 1, 2));
    let first = exported(&router, &token).await;
    let want = with_templates();
    assert_eq!(first["task_templates"], want["task_templates"]);
    let mut got_event = first["event_templates"].clone();
    let mut want_event = want["event_templates"].clone();
    // The tag order of a template is not part of the format: compare as sets.
    for v in [&mut got_event, &mut want_event] {
        let tags = v[0]["tags"].as_array_mut().unwrap();
        tags.sort_by_key(|t| t.as_str().unwrap().to_owned());
    }
    assert_eq!(got_event, want_event);
    // The ids are the handles of the app.
    let list = ts::list(&pool).await.unwrap();
    assert!(list.tasks.iter().any(|t| t.id == id(500)));
    assert_eq!(list.events[0].id, id(600));
    assert_eq!(list.events[0].pauses, vec![id(101)]);
    // Restoring the export gives the same export.
    let reply = restore(&router, Restore::new(&token, bytes(&first))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(exported(&router, &token).await, first);
    // A restored template can be used.
    let made = ts::create_task_from_template(&pool, &id(500), "UTC", None).await;
    assert!(made.is_ok(), "{made:?}");
}

/// EV002 "Unknown length": a template without a length, `null` or missing, next to one
/// with a length is restored and exported as it is (with a During line that no length
/// limits), and the export restores the same again.
#[sqlx::test]
async fn templates_without_a_length_round_trip(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let lines = json!([{"text": "Report", "days_before": 200, "phase": "during"}]);
    let mut file = with_templates();
    let list = file["event_templates"].as_array_mut().unwrap();
    list.push(
        json!({"id": id(601), "name": "Work trip", "length_days": null,
        "tags": [id(1)], "pauses": [], "tasks": lines, "created_at": "2026-04-04T09:00:00Z"}),
    );
    list.push(
        json!({"id": id(602), "name": "No field", "tags": [id(1)], "pauses": [],
        "tasks": lines, "created_at": "2026-04-05T09:00:00Z"}),
    );
    let mut previous = None;
    for _ in 0..2 {
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{}",
            reply.location()
        );
        file = exported(&router, &token).await;
        let got = file["event_templates"].as_array().unwrap();
        let lengths: Vec<&Value> = got.iter().map(|t| &t["length_days"]).collect();
        assert_eq!(lengths, [&json!(14), &Value::Null, &Value::Null]);
        assert_eq!(got[1]["tasks"], lines);
        assert!(previous.is_none_or(|before| before == file));
        previous = Some(file.clone());
    }
}

/// TK008, EV002: templates made in the app (a weekly rule on several days, an
/// interval rule, an event template with pauses and lines) survive an export
/// and a restore into an emptied instance unchanged.
#[sqlx::test]
async fn app_made_templates_survive_export_and_restore(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&rich()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let multi = crate::tasks::recurrence::RecurFields {
        recur: "weekly",
        weekday: "135",
        ..Default::default()
    };
    let interval = crate::tasks::recurrence::RecurFields {
        recur: "interval",
        n: "2",
        unit: "month",
        ..Default::default()
    };
    for (i, (text, recur)) in [("Multi #a", multi), ("Every other month", interval)]
        .into_iter()
        .enumerate()
    {
        ts::save_task_template(
            &pool,
            "",
            &TaskTemplateForm {
                text,
                description: "Line one\nline two",
                due_offset: "3",
                start_offset: "0",
                recur,
                remind: "18:30",
                subtasks: "",
            },
            Some(1_700_000_000 + 61 * i as i64),
        )
        .await
        .unwrap();
    }
    ts::save_event_template(
        &pool,
        "",
        &EventTemplateForm {
            name: "Trip",
            length: "366",
            tags: &id(4),
            pauses: &format!("{} {}", id(101), id(106)),
            tasks: "0\tLeave\n365\tPlan #early\n\tWhenever",
        },
        Some(1_700_001_000),
    )
    .await
    .unwrap();
    let before_list = ts::list(&pool).await.unwrap();
    let file = exported(&router, &token).await;
    assert_eq!(
        file["task_templates"][0]["recurrence"]["weekdays"],
        json!([1, 3, 5]),
        "{}",
        file["task_templates"]
    );
    let reply = restore(&router, Restore::new(&token, bytes(&small()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(template_counts(&pool).await, (0, 0, 0, 0, 0, 0));
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(ts::list(&pool).await.unwrap(), before_list);
    assert_eq!(exported(&router, &token).await, file);
}

/// backup-format.md: the export leaves out the template lists when they are
/// empty.
#[sqlx::test]
async fn the_export_leaves_out_empty_template_lists(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let file = exported(&router, &token).await;
    assert!(file.get("task_templates").is_none(), "{file}");
    assert!(file.get("event_templates").is_none(), "{file}");
}

/// TK008, EV002 "Backup": a file without the template lists (or with `null`)
/// restores with no templates; the templates that were there are gone and the
/// tags they kept are cleaned up with the rest.
#[sqlx::test]
async fn a_backup_without_templates_restores_with_none(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for file in [small(), {
        let mut f = small();
        set(&mut f, "task_templates", Value::Null);
        set(&mut f, "event_templates", Value::Null);
        f
    }] {
        let reply = restore(&router, Restore::new(&token, bytes(&with_templates()))).await;
        assert!(reply.location().starts_with("/settings?notice=restored"));
        assert_eq!(template_counts(&pool).await, (2, 1, 1, 2, 1, 2));
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{}",
            reply.location()
        );
        assert_eq!(template_counts(&pool).await, (0, 0, 0, 0, 0, 0));
        let tags: Vec<String> = sqlx::query_scalar("SELECT name FROM tags")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert_eq!(tags, ["Small"]);
    }
}

/// EV002: a pause whose task lost its rule is left out of
/// the export, so the file still restores.
#[sqlx::test]
async fn stale_pauses_are_left_out_of_the_export(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut fixture = with_templates();
    fixture["event_templates"][0]["pauses"] = json!([id(101), id(106)]);
    let reply = restore(&router, Restore::new(&token, bytes(&fixture))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    // "Repeat: none" on task 106: its rule row goes away.
    sqlx::query(
        "DELETE FROM task_recurrence
          WHERE task_id = (SELECT id FROM tasks WHERE public_id = $1::uuid)",
    )
    .bind(id(106))
    .execute(&pool)
    .await
    .unwrap();
    let file = exported(&router, &token).await;
    assert_eq!(file["event_templates"][0]["pauses"], json!([id(101)]));
    let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
}

/// TK008-A2, EV002-A3 "Backup": hostile template values are refused with the
/// template dialogs' codes at the right position, and nothing changes.
#[sqlx::test]
async fn hostile_template_values_are_refused(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let reply = restore(&router, Restore::new(&token, bytes(&with_templates()))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let before = exported(&router, &token).await;
    let tt = |f: &mut Value, key: &str, v: Value| {
        f["task_templates"][1][key] = v;
    };
    let et = |f: &mut Value, key: &str, v: Value| {
        f["event_templates"][0][key] = v;
    };
    let long = "x".repeat(201);
    let eleven = "t #a #b #c #d #e #f #g #h #i #j #k";
    type Mutation = Box<dyn Fn(&mut Value)>;
    let cases: Vec<(&str, Mutation, &str, &str)> = vec![
        (
            "empty text",
            Box::new(move |f| tt(f, "text", json!(""))),
            "title_empty",
            "task_templates[1]",
        ),
        (
            "null text",
            Box::new(move |f| tt(f, "text", Value::Null)),
            "title_empty",
            "task_templates[1]",
        ),
        (
            "long text",
            Box::new(move |f| tt(f, "text", json!(long))),
            "title_long",
            "task_templates[1]",
        ),
        (
            "bidi text",
            Box::new(move |f| tt(f, "text", json!("a\u{202e}b"))),
            "title_chars",
            "task_templates[1]",
        ),
        (
            "newline text",
            Box::new(move |f| tt(f, "text", json!("a\nb"))),
            "title_chars",
            "task_templates[1]",
        ),
        (
            "11 tags",
            Box::new(move |f| tt(f, "text", json!(eleven))),
            "tag_count",
            "task_templates[1]",
        ),
        (
            "long tag",
            Box::new(move |f| tt(f, "text", json!(format!("t #{}", "x".repeat(31))))),
            "tag_long",
            "task_templates[1]",
        ),
        (
            "long description",
            Box::new(move |f| tt(f, "description", json!("d".repeat(2001)))),
            "description_long",
            "task_templates[1]",
        ),
        (
            "bell description",
            Box::new(move |f| tt(f, "description", json!("a\u{7}"))),
            "description_chars",
            "task_templates[1]",
        ),
        (
            "due -1",
            Box::new(move |f| tt(f, "due_offset", json!(-1))),
            "template_offset",
            "task_templates[1]",
        ),
        (
            "due 366",
            Box::new(move |f| tt(f, "due_offset", json!(366))),
            "template_offset",
            "task_templates[1]",
        ),
        (
            "due huge",
            Box::new(move |f| tt(f, "due_offset", json!(1_000_000_000_000_i64))),
            "template_offset",
            "task_templates[1]",
        ),
        (
            "start 366",
            Box::new(move |f| tt(f, "start_offset", json!(366))),
            "template_offset",
            "task_templates[1]",
        ),
        (
            "due as text",
            Box::new(move |f| tt(f, "due_offset", json!("3"))),
            "backup_values",
            "",
        ),
        (
            "due fraction",
            Box::new(move |f| tt(f, "due_offset", json!(1.5))),
            "backup_values",
            "",
        ),
        (
            "start after due",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["start_offset"] = json!(5);
            }),
            "date_order",
            "task_templates[0]",
        ),
        (
            "remind 07:03",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["remind_at"] = json!("07:03");
            }),
            "remind_invalid",
            "task_templates[0]",
        ),
        (
            "remind without due",
            Box::new(move |f| tt(f, "remind_at", json!("07:00"))),
            "remind_needs_due",
            "task_templates[1]",
        ),
        (
            "unknown kind",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["kind"] = json!("daily");
            }),
            "backup_values",
            "task_templates[0]",
        ),
        (
            "null kind",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["kind"] = Value::Null;
            }),
            "backup_values",
            "task_templates[0]",
        ),
        (
            "no weekdays",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["weekdays"] = json!([]);
            }),
            "recur_invalid",
            "task_templates[0]",
        ),
        (
            "weekday 8",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["weekdays"] = json!([1, 8]);
            }),
            "recur_invalid",
            "task_templates[0]",
        ),
        (
            "weekdays descending",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["weekdays"] = json!([4, 1]);
            }),
            "recur_invalid",
            "task_templates[0]",
        ),
        (
            "weekday -1",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["weekdays"] = json!([-1]);
            }),
            "recur_invalid",
            "task_templates[0]",
        ),
        (
            "weekly with n",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["recurrence"]["n"] = json!(2);
            }),
            "recur_invalid",
            "task_templates[0]",
        ),
        (
            "rule without due",
            Box::new(|f: &mut Value| {
                f["task_templates"][0]["due_offset"] = Value::Null;
                f["task_templates"][0]["remind_at"] = Value::Null;
                f["task_templates"][0]["start_offset"] = Value::Null;
            }),
            "recur_needs_due",
            "task_templates[0]",
        ),
        (
            "bad id",
            Box::new(move |f| tt(f, "id", json!("x"))),
            "backup_ids",
            "task_templates[1]",
        ),
        (
            "duplicate id",
            Box::new(move |f| tt(f, "id", json!(id(500)))),
            "backup_ids",
            "task_templates[1]",
        ),
        (
            "future created_at",
            Box::new(move |f| tt(f, "created_at", json!("2999-01-01T00:00:00Z"))),
            "backup_values",
            "task_templates[1]",
        ),
        (
            "bad created_at",
            Box::new(move |f| tt(f, "created_at", json!("yesterday"))),
            "backup_values",
            "task_templates[1]",
        ),
        (
            "task templates not a list",
            Box::new(|f: &mut Value| {
                f["task_templates"] = json!({"a": 1});
            }),
            "backup_values",
            "",
        ),
        (
            "event name empty",
            Box::new(move |f| et(f, "name", json!(""))),
            "view_name_empty",
            "event_templates[0]",
        ),
        (
            "event name long",
            Box::new(move |f| et(f, "name", json!("n".repeat(51)))),
            "view_name_long",
            "event_templates[0]",
        ),
        (
            "event name bidi",
            Box::new(move |f| et(f, "name", json!("a\u{202e}b"))),
            "view_name_chars",
            "event_templates[0]",
        ),
        (
            "length 0",
            Box::new(move |f| et(f, "length_days", json!(0))),
            "template_length",
            "event_templates[0]",
        ),
        (
            "length 367",
            Box::new(move |f| et(f, "length_days", json!(367))),
            "template_length",
            "event_templates[0]",
        ),
        (
            "length 10000",
            Box::new(move |f| et(f, "length_days", json!(10_000))),
            "template_length",
            "event_templates[0]",
        ),
        (
            "length -1",
            Box::new(move |f| et(f, "length_days", json!(-1))),
            "template_length",
            "event_templates[0]",
        ),
        (
            "length as text",
            Box::new(move |f| et(f, "length_days", json!("14"))),
            "backup_values",
            "",
        ),
        (
            "during beyond the length",
            Box::new(move |f| {
                et(
                    f,
                    "tasks",
                    json!([{"text": "Swim", "days_before": 14, "phase": "during"}]),
                )
            }),
            "template_offset",
            "event_templates[0]",
        ),
        (
            "no tags",
            Box::new(move |f| et(f, "tags", json!([]))),
            "event_tags",
            "event_templates[0]",
        ),
        (
            "unknown tag",
            Box::new(move |f| et(f, "tags", json!([id(99)]))),
            "backup_refs",
            "event_templates[0]",
        ),
        (
            "task as tag",
            Box::new(move |f| et(f, "tags", json!([id(101)]))),
            "backup_refs",
            "event_templates[0]",
        ),
        (
            "unknown pause",
            Box::new(move |f| et(f, "pauses", json!([id(199)]))),
            "backup_refs",
            "event_templates[0]",
        ),
        (
            "non-recurring pause",
            Box::new(move |f| et(f, "pauses", json!([id(109)]))),
            "backup_refs",
            "event_templates[0]",
        ),
        (
            "ended pause",
            Box::new(move |f| et(f, "pauses", json!([id(108)]))),
            "backup_refs",
            "event_templates[0]",
        ),
        (
            "51 lines",
            Box::new(move |f| {
                et(
                    f,
                    "tasks",
                    json!(vec![json!({"text": "x", "days_before": null}); 51]),
                )
            }),
            "template_tasks",
            "event_templates[0]",
        ),
        (
            "empty line",
            Box::new(move |f| et(f, "tasks", json!([{"text": "", "days_before": 1}]))),
            "title_empty",
            "event_templates[0]",
        ),
        (
            "null line text",
            Box::new(move |f| et(f, "tasks", json!([{"text": null}]))),
            "title_empty",
            "event_templates[0]",
        ),
        (
            "tab in line",
            Box::new(move |f| et(f, "tasks", json!([{"text": "a\tb"}]))),
            "title_chars",
            "event_templates[0]",
        ),
        (
            "days 366",
            Box::new(move |f| et(f, "tasks", json!([{"text": "x", "days_before": 366}]))),
            "template_offset",
            "event_templates[0]",
        ),
        (
            "days -1",
            Box::new(move |f| et(f, "tasks", json!([{"text": "x", "days_before": -1}]))),
            "template_offset",
            "event_templates[0]",
        ),
        (
            "lines not a list",
            Box::new(move |f| et(f, "tasks", json!("x"))),
            "backup_values",
            "",
        ),
        (
            "event bad id",
            Box::new(move |f| et(f, "id", json!(1))),
            "backup_values",
            "",
        ),
        (
            "event id not uuid",
            Box::new(move |f| et(f, "id", json!("zzz"))),
            "backup_ids",
            "event_templates[0]",
        ),
        (
            "event future created_at",
            Box::new(move |f| et(f, "created_at", json!("2999-01-01T00:00:00Z"))),
            "backup_values",
            "event_templates[0]",
        ),
        (
            "duplicate name",
            Box::new(|f: &mut Value| {
                let mut copy = f["event_templates"][0].clone();
                copy["id"] = json!(id(601));
                copy["name"] = json!("VACATION");
                f["event_templates"].as_array_mut().unwrap().push(copy);
            }),
            "template_name_taken",
            "event_templates[1]",
        ),
        (
            "101 task templates",
            Box::new(|f: &mut Value| {
                let list: Vec<Value> = (0..101)
                    .map(|i| json!({"id": id(700 + i), "text": format!("t{i}")}))
                    .collect();
                f["task_templates"] = json!(list);
            }),
            "template_limit",
            "",
        ),
        (
            "21 event templates",
            Box::new(|f: &mut Value| {
                let list: Vec<Value> = (0..21).map(|i| json!({"id": id(900 + i), "name": format!("e{i}"), "length_days": 1, "tags": [id(1)]})).collect();
                f["event_templates"] = json!(list);
            }),
            "template_limit",
            "",
        ),
    ];
    for (what, mutate, want, at) in &cases {
        let mut file = with_templates();
        mutate(&mut file);
        let got = check_error(&file);
        assert_eq!(
            got.as_ref().map(|(c, _)| c.as_str()),
            Some(*want),
            "{what}: {got:?}"
        );
        if !at.is_empty() {
            assert_eq!(got.unwrap().1, *at, "{what}");
        }
        refused(&router, &token, &before, bytes(&file), want, what).await;
    }
}

/// TK008-A2: markup in a template is accepted as text (it is rendered as text
/// only, see the HTTP tests) and the boundaries are fine: 200 characters, offsets
/// 0 and 365, length 1 and 366, 50 lines, 100 task and 20 event templates.
#[sqlx::test]
async fn template_boundaries_are_accepted(pool: PgPool) {
    let mut file = with_templates();
    file["task_templates"][1]["text"] = json!(format!("<script>{}", "x".repeat(192)));
    file["task_templates"][1]["due_offset"] = json!(365);
    file["task_templates"][1]["start_offset"] = json!(0);
    file["event_templates"][0]["length_days"] = json!(366);
    file["event_templates"][0]["tasks"] =
        json!(vec![json!({"text": "<b>x</b>", "days_before": 365}); 50]);
    assert_eq!(check_error(&file), None);
    let mut many = with_templates();
    many["task_templates"] = json!(
        (0..100)
            .map(|i| json!({"id": id(700 + i), "text": format!("t{i}")}))
            .collect::<Vec<_>>()
    );
    many["event_templates"] = json!(
        (0..20)
            .map(|i| json!({"id": id(900 + i), "name": format!("e{i}"), "length_days": 1, "tags": [id(1)]}))
            .collect::<Vec<_>>()
    );
    assert_eq!(check_error(&many), None);
    let (router, token) = owner(&pool).await;
    for f in [file, many] {
        let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
        assert!(
            reply.location().starts_with("/settings?notice=restored"),
            "{}",
            reply.location()
        );
    }
    assert_eq!(template_counts(&pool).await.0, 100);
    assert_eq!(template_counts(&pool).await.2, 20);
}
