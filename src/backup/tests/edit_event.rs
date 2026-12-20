//! The dates of a task that an event moved, in backups (EV003, `design/backup-format.md`
//! `unpaused_due_date` and `moved_due_date`): a round trip keeps them and they still
//! work, a file without them restores, one without the other or a bad date is refused
//! (EV003-A4). Also: whatever an event pauses, its backup can be restored.

use serde_json::{Value, json};
use sqlx::PgPool;

use super::*;
use crate::tasks::{
    edit::update_dates,
    event_store::{delete_event_at, get_event, update_event},
    events::EventForm,
    recurrence::RecurFields,
    service::set_completed,
};

/// The rich file, its first task moved by the event "Vacation" (2026-12-20 to
/// 2027-01-02) from 2026-12-21 to 2027-01-04, with `unpaused` and `moved` as its
/// remembered dates (`None` leaves a field out).
fn moved_file(unpaused: Option<Value>, moved: Option<Value>) -> Value {
    let mut file = rich();
    let task = &mut file["tasks"][0];
    set(task, "due_date", json!("2027-01-04"));
    let rule = &mut task["recurrence"];
    for (key, value) in [("unpaused_due_date", unpaused), ("moved_due_date", moved)] {
        if let Some(value) = value {
            set(rule, key, value);
        }
    }
    file
}

/// [`moved_file`] with the right dates.
fn good_file() -> Value {
    moved_file(Some(json!("2026-12-21")), Some(json!("2027-01-04")))
}

/// Restores `file`, which must succeed.
async fn restore_ok(router: &axum::Router, token: &str, file: &Value) {
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    let location = reply.location();
    assert!(
        location.starts_with("/settings?notice=restored"),
        "{location}"
    );
}

/// The remembered dates of all tasks that have some, with the due date.
async fn pairs(pool: &PgPool) -> Vec<(Option<String>, Option<String>, String)> {
    sqlx::query_as(
        "SELECT unpaused_due_date::text, moved_due_date::text, due_date::text
           FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          WHERE unpaused_due_date IS NOT NULL OR moved_due_date IS NOT NULL",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Deletes the event "Vacation" on 2026-12-01 and returns the first task's due date.
async fn due_without_the_event(pool: &PgPool) -> String {
    let now: i64 =
        sqlx::query_scalar("SELECT extract(epoch FROM '2026-12-01Z'::timestamptz)::int8")
            .fetch_one(pool)
            .await
            .unwrap();
    delete_event_at(pool, &id(401), Some(now)).await.unwrap();
    sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE public_id = $1::uuid")
        .bind(id(101))
        .fetch_one(pool)
        .await
        .unwrap()
}

/// EV003: export and restore keep the remembered dates, only on the task that has them,
/// and the task goes back when the event is deleted after the restore.
#[sqlx::test]
async fn remembered_dates_survive_a_round_trip(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    restore_ok(&router, &token, &good_file()).await;
    let first = exported(&router, &token).await;
    let text = first.to_string();
    assert_eq!(text.matches("unpaused_due_date").count(), 1);
    assert_eq!(text.matches("moved_due_date").count(), 1);
    restore_ok(&router, &token, &rich()).await;
    assert!(pairs(&pool).await.is_empty());
    restore_ok(&router, &token, &first).await;
    assert_eq!(exported(&router, &token).await, first);
    let day = |text: &str| Some(text.to_owned());
    assert_eq!(
        pairs(&pool).await,
        [(day("2026-12-21"), day("2027-01-04"), "2027-01-04".into())]
    );
    assert_eq!(due_without_the_event(&pool).await, "2026-12-21");
}

/// EV003: a file without the fields (an older one), or with `null`, restores; the task
/// then stays where it is when the event is deleted.
#[sqlx::test]
async fn a_file_without_remembered_dates_restores(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for file in [
        moved_file(None, None),
        moved_file(Some(Value::Null), Some(Value::Null)),
    ] {
        restore_ok(&router, &token, &good_file()).await;
        restore_ok(&router, &token, &file).await;
        assert!(pairs(&pool).await.is_empty());
        assert_eq!(due_without_the_event(&pool).await, "2027-01-04");
    }
}

/// EV003-A4: one date without the other, and impossible dates, are refused and change
/// nothing; the database refuses them too.
#[sqlx::test]
async fn bad_remembered_dates_are_refused(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    restore_ok(&router, &token, &good_file()).await;
    let before = exported(&router, &token).await;
    let good = || Some(json!("2026-12-21"));
    let mut cases = vec![
        (good(), None, "backup_values"),
        (None, good(), "backup_values"),
        (good(), Some(Value::Null), "backup_values"),
        (Some(Value::Null), good(), "backup_values"),
    ];
    for (bad, code) in [
        (json!("x"), "date_invalid"),
        (json!("2026-02-30"), "date_invalid"),
        (json!("2026-12-21T00:00:00Z"), "date_invalid"),
        (json!("infinity"), "date_invalid"),
        (json!("1999-12-31"), "date_range"),
        (json!("2101-01-01"), "date_range"),
        (json!(20261221), "backup_values"),
        (json!(["2026-12-21"]), "backup_values"),
    ] {
        cases.push((Some(bad.clone()), good(), code));
        cases.push((good(), Some(bad), code));
    }
    for (unpaused, moved, want) in cases {
        let what = format!("{unpaused:?} {moved:?}");
        let file = moved_file(unpaused, moved);
        let reply = restore(&router, Restore::new(&token, bytes(&file))).await;
        let code = error_code(&reply);
        assert!(code.starts_with(want), "{what}: {code}");
        assert_eq!(exported(&router, &token).await, before, "{what}");
    }
    for change in [
        "unpaused_due_date = NULL",
        "moved_due_date = NULL",
        "unpaused_due_date = '1999-12-31'",
        "moved_due_date = '2101-01-01'",
        "moved_due_date = 'infinity'",
    ] {
        let sql =
            format!("UPDATE task_recurrence SET {change} WHERE unpaused_due_date IS NOT NULL");
        let r = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await;
        assert!(r.is_err(), "{change}");
    }
}

/// Dates that cannot come from the app but pass the check do no harm: the task never
/// gets a later date, and one that does not match its due date has no effect.
#[sqlx::test]
async fn odd_remembered_dates_do_no_harm(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    for (unpaused, moved, want) in [
        ("2099-01-05", "2027-01-04", "2027-01-04"),
        ("2000-01-01", "2027-01-04", "2026-12-07"),
        ("2027-01-04", "2027-01-04", "2027-01-04"),
        ("2026-12-21", "2027-01-11", "2027-01-04"),
    ] {
        let file = moved_file(Some(json!(unpaused)), Some(json!(moved)));
        restore_ok(&router, &token, &file).await;
        assert_eq!(due_without_the_event(&pool).await, want, "{unpaused}");
    }
}

/// EV003 keeps the pause of a task that is completed or no longer repeats; the backup
/// of such an event must still restore (APP002).
#[sqlx::test]
async fn a_pause_of_a_finished_task_does_not_spoil_the_backup(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut file = good_file();
    set(
        &mut file["tasks"][0]["recurrence"],
        "until",
        json!("2027-01-04"),
    );
    restore_ok(&router, &token, &file).await;
    set_completed(&pool, &id(101), true, "2027-01-04", "UTC", None)
        .await
        .unwrap();
    let event = get_event(&pool, &id(401)).await.unwrap();
    assert_eq!(event.pauses, [id(102)], "the completed one is not shown");
    let form = EventForm {
        name: "Edited",
        start: &event.start_date,
        end: &event.end_date,
        tags: &id(4),
        pauses: &id(102),
    };
    update_event(&pool, &id(401), &form, None).await.unwrap();
    let backup = exported(&router, &token).await;
    restore_ok(&router, &token, &backup).await;
}

/// The handles of all stored event pauses, in order.
async fn stored_pauses(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT t.public_id::text FROM event_pauses p JOIN tasks t ON t.id = p.task_id
          ORDER BY t.public_id",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// A weekly task, its rule active or ended by its last check.
fn weekly(n: u32, active: bool) -> Value {
    let mut t = task(n, "weekly");
    set(&mut t, "due_date", json!("2026-11-16"));
    let mut r = rule("weekly", None, None, Some(1), None, None, "2026-11-16");
    if !active {
        set(&mut t, "completed_at", json!("2026-11-16T10:00:00Z"));
        set(&mut r, "active", json!(false));
    }
    set(&mut t, "recurrence", r);
    t
}

/// A file with one event that pauses all of `tasks`, as version 0.2.0 wrote it.
fn pausing(tasks: Vec<Value>) -> Value {
    let pauses: Vec<Value> = tasks.iter().map(|t| t["id"].clone()).collect();
    let event = json!({
        "id": id(401), "name": "Trip", "start_date": "2026-12-20", "end_date": "2026-12-27",
        "tags": [id(1)], "pauses": pauses, "created_at": "2026-03-01T09:00:00Z"
    });
    file(vec![tag(1, "T")], tasks, vec![], vec![event])
}

/// A file of version 0.2.0 with pauses of a completed task, of one whose rule was
/// removed and of an active one restores with the active one only.
#[sqlx::test]
async fn an_old_file_with_stale_pauses_restores_without_them(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let tasks = vec![weekly(1, false), task(2, "no rule"), weekly(3, true)];
    restore_ok(&router, &token, &pausing(tasks)).await;
    assert_eq!(stored_pauses(&pool).await, [id(103)]);
    let after = exported(&router, &token).await;
    assert_eq!(after["events"][0]["pauses"], json!([id(103)]));
    assert_eq!(after["tasks"].as_array().unwrap().len(), 3);
}

/// EV001, EV002: an event and an event template that pause all 500 active tasks survive a
/// round trip; stale pauses of the event are still left out.
#[sqlx::test]
async fn five_hundred_pauses_survive_a_round_trip(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let want: Vec<String> = (101..=600).map(id).collect();
    let tasks = (1..=500)
        .map(|n| weekly(n, true))
        .chain((501..=560).map(|n| weekly(n, false)))
        .collect();
    let mut file = pausing(tasks);
    set(
        &mut file,
        "event_templates",
        json!([{
            "id": id(9001), "name": "Trip", "length_days": 7, "tags": [id(1)],
            "pauses": want, "tasks": [], "created_at": "2026-04-03T09:00:00Z"
        }]),
    );
    restore_ok(&router, &token, &file).await;
    assert_eq!(stored_pauses(&pool).await, want);
    let first = exported(&router, &token).await;
    for list in ["events", "event_templates"] {
        let mut pauses: Vec<String> =
            serde_json::from_value(first[list][0]["pauses"].clone()).unwrap();
        pauses.sort();
        assert_eq!(pauses, want, "{list}");
    }
    restore_ok(&router, &token, &first).await;
    assert_eq!(exported(&router, &token).await, first);
}

/// The export leaves out the pauses of a completed task and of one whose rule was
/// removed, and keeps the active one; the database keeps them all.
#[sqlx::test]
async fn stale_event_pauses_are_left_out_of_the_export(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    let mut once = weekly(1, true);
    set(&mut once["recurrence"], "until", json!("2026-11-16"));
    let file = pausing(vec![once, weekly(2, true), weekly(3, true)]);
    restore_ok(&router, &token, &file).await;
    set_completed(&pool, &id(101), true, "2026-11-16", "UTC", None)
        .await
        .unwrap();
    let no_rule = RecurFields::default();
    update_dates(&pool, &id(102), "2026-11-16", "", &no_rule, "")
        .await
        .unwrap();
    assert_eq!(stored_pauses(&pool).await, [id(101), id(102), id(103)]);
    let backup = exported(&router, &token).await;
    assert_eq!(backup["events"][0]["pauses"], json!([id(103)]));
    restore_ok(&router, &token, &backup).await;
    assert_eq!(exported(&router, &token).await, backup);
}
