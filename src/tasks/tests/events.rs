//! Database tests for events (EV001, `design/events.md`), against
//! `event_store::create_event`, `service::set_completed`, `list::list` with
//! `View::Event` and the tag orphan cleanup. HTTP checks (session, Origin, status
//! codes, rendering) are in `http/events.rs`. "Now" is [`NOW`] (Sunday
//! 2026-11-08 12:00 UTC), the zone is UTC.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, at, bounded, complete_at,
    edit_event::stored,
    insert_tag, link, tag_handle, tag_names,
    views::{seed_events, seed_views},
};
use crate::tasks::{
    api::EventLink,
    custom_views::ViewForm,
    error::TaskError,
    event_store::{create_event, delete_event, recurring_tasks},
    events::EventForm,
    list::list,
    recurrence::RecurFields,
    service::{NewTask, create, set_completed},
    tag_store::{add_task_tag, remove_task_tag},
    view_store::create_view,
    views::View,
};

const WEEKLY_MON: RecurFields<'static> = RecurFields {
    recur: "weekly",
    n: "",
    unit: "",
    weekday: "1",
    month: "",
    day: "",
    until: "",
};
const AFTER_3_DAYS: RecurFields<'static> = RecurFields {
    recur: "after_done",
    n: "3",
    unit: "day",
    weekday: "",
    month: "",
    day: "",
    until: "",
};

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// A recurring task with the given due date and rule; returns (id, handle).
async fn recurring(
    pool: &PgPool,
    title: &str,
    due: &str,
    rule: RecurFields<'static>,
) -> (i64, String) {
    recurring_at(pool, title, due, rule, NOW).await
}

/// Like [`recurring`] with the creation clock `now` (to stay under the task rate limit).
async fn recurring_at(
    pool: &PgPool,
    title: &str,
    due: &str,
    rule: RecurFields<'static>,
    now: i64,
) -> (i64, String) {
    let new = NewTask {
        title,
        due,
        start: "",
        tags: "",
        recur: rule,
        remind: "",
    };
    let id = create(pool, &new, Some(now)).await.unwrap();
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap();
    (id, h)
}

/// A form with the given name, dates, tag handles and pause handles.
fn form<'a>(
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

/// Creates an event with a clock a minute after the previous creation (views and
/// events together), so the rate never gets in the way.
async fn mk(
    pool: &PgPool,
    name: &str,
    start: &str,
    end: &str,
    tags: &str,
    pauses: &str,
) -> Result<EventLink, TaskError> {
    let existing: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM views) + (SELECT count(*) FROM events)")
            .fetch_one(pool)
            .await
            .unwrap();
    create_event(
        pool,
        &form(name, start, end, tags, pauses),
        Some(NOW - 100_000 + 61 * existing),
    )
    .await
}

/// One task as dumped: id, due, start, completion time, `updated_at`.
type DumpRow = (i64, Option<String>, Option<String>, Option<String>, f64);

/// Everything events and tasks store: a dump to prove nothing was written.
async fn dump(pool: &PgPool) -> String {
    let tasks: Vec<DumpRow> = sqlx::query_as(
        "SELECT id, due_date::text, start_date::text, completed_at::text,
                extract(epoch FROM updated_at)::float8 FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let counts: (i64, i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM events), (SELECT count(*) FROM event_tags),
                (SELECT count(*) FROM event_pauses), (SELECT count(*) FROM views),
                (SELECT count(*) FROM tags), (SELECT count(*) FROM task_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{tasks:?} {counts:?}")
}

/// Due and start date of a task.
async fn dates(pool: &PgPool, handle: &str) -> (Option<String>, Option<String>) {
    sqlx::query_as("SELECT due_date::text, start_date::text FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap()
}

fn titles(tasks: &[crate::tasks::api::TaskView]) -> Vec<&str> {
    let mut v: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    v.sort_unstable();
    v
}

/// EV001: a valid event is stored with its tags and pauses, returned with its
/// dates and number of pauses, trimmed name.
#[sqlx::test]
async fn valid_event_is_stored_with_tags_and_pauses(pool: PgPool) {
    let (_, t1) = insert_tag(&pool, "Trip").await;
    let (_, t2) = insert_tag(&pool, "Pack").await;
    let (_, p1) = recurring(&pool, "trash", "2026-11-09", WEEKLY_MON).await;
    let (_, p2) = recurring(&pool, "plants", "2026-11-10", AFTER_3_DAYS).await;
    let ev = mk(
        &pool,
        "  Holiday ",
        "2026-12-01",
        "2026-12-10",
        &format!("{t1} {t2} {t1}"),
        &format!("{p1} {p2} {p1}"),
    )
    .await
    .unwrap();
    assert_eq!(ev.name, "Holiday");
    assert_eq!(
        (ev.start_date.as_str(), ev.end_date.as_str(), ev.paused),
        ("2026-12-01", "2026-12-10", 2)
    );
    let row: (String, String, String, i64, i64) = sqlx::query_as(
        "SELECT name, start_date::text, end_date::text,
                (SELECT count(*) FROM event_tags), (SELECT count(*) FROM event_pauses)
           FROM events WHERE public_id = $1::uuid",
    )
    .bind(&ev.id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        row,
        (
            "Holiday".into(),
            "2026-12-01".into(),
            "2026-12-10".into(),
            2,
            2
        )
    );
    // One-day events and the date range edges are fine.
    mk(&pool, "One day", "2026-12-01", "2026-12-01", &t1, "")
        .await
        .unwrap();
    mk(&pool, "Edges", "2000-01-01", "2100-12-31", &t1, "")
        .await
        .unwrap();
}

/// EV001: events are listed in the pane after the custom views (creation order,
/// custom views kept in their own list), the event view header and the pane data
/// carry name, dates and paused count.
#[sqlx::test]
async fn pane_data_lists_events_in_creation_order(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "Trip").await;
    let (_, p) = recurring(&pool, "trash", "2026-11-20", WEEKLY_MON).await;
    let a = mk(&pool, "First", "2026-12-01", "2026-12-02", &tag, &p)
        .await
        .unwrap();
    create_view(
        &pool,
        &ViewForm {
            name: "View",
            match_mode: "all",
            tags: "",
            start_from: "",
            start_to: "",
            due_from: "2026-01-01",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(NOW),
    )
    .await
    .unwrap();
    let b = mk(&pool, "Second", "2027-01-01", "2027-01-02", &tag, "")
        .await
        .unwrap();
    let l = list(&pool, View::Today, "UTC", Some(NOW)).await.unwrap();
    assert_eq!(l.views.len(), 1);
    assert_eq!(l.events, vec![a.clone(), b.clone()]);
    assert_eq!(l.events[0].paused, 1);
    assert_eq!(l.event, None);
    let l = list(&pool, View::Event(b.id.clone()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(l.view, format!("event:{}", b.id));
    assert_eq!(l.event, Some(b));
}

/// EV001: the event view shows active tasks with any of the tags and no others
/// (no date filter), completed-today tasks with the same condition in the
/// completed area, nothing of other tags.
#[sqlx::test]
async fn event_view_membership_is_any_tag(pool: PgPool) {
    let (ta, ha) = insert_tag(&pool, "A").await;
    let (tb, hb) = insert_tag(&pool, "B").await;
    let (tc, _) = insert_tag(&pool, "C").await;
    for (title, tags, due) in [
        ("only-a", vec![ta], Some("2026-11-01")),
        ("only-b", vec![tb], Some("2030-01-01")),
        ("both", vec![ta, tb], None),
        ("only-c", vec![tc], Some("2026-11-08")),
        ("none", vec![], Some("2026-11-08")),
    ] {
        let (id, _) = add(&pool, title, due, None).await;
        for t in tags {
            link(&pool, id, t).await;
        }
    }
    let (id, _) = add(&pool, "done-a", None, None).await;
    link(&pool, id, ta).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let (id, _) = add(&pool, "done-c", None, None).await;
    link(&pool, id, tc).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let (id, _) = add(&pool, "done-a-yesterday", None, None).await;
    link(&pool, id, ta).await;
    complete_at(&pool, id, "2026-11-07 08:00+00").await;
    let ev = mk(
        &pool,
        "E",
        "2026-12-01",
        "2026-12-05",
        &format!("{ha} {hb}"),
        "",
    )
    .await
    .unwrap();
    let l = list(&pool, View::Event(ev.id.clone()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(titles(&l.active), ["both", "only-a", "only-b"]);
    assert_eq!(titles(&l.completed), ["done-a"]);
    // A single-tag event only has that tag's tasks.
    let ev = mk(&pool, "E2", "2026-12-01", "2026-12-05", &hb, "")
        .await
        .unwrap();
    let l = list(&pool, View::Event(ev.id), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(titles(&l.active), ["both", "only-b"]);
}

/// EV001: the prefill is all of the event's tags and the day before the start.
#[sqlx::test]
async fn event_view_prefills_tags_and_the_day_before(pool: PgPool) {
    let (_, h1) = insert_tag(&pool, "Zed").await;
    let (_, h2) = insert_tag(&pool, "alpha").await;
    let ev = mk(
        &pool,
        "E",
        "2026-12-01",
        "2026-12-05",
        &format!("{h1} {h2}"),
        "",
    )
    .await
    .unwrap();
    let l = list(&pool, View::Event(ev.id), "UTC", Some(NOW))
        .await
        .unwrap();
    let names: Vec<&str> = l.prefill.tags.iter().map(|t| t.name.as_str()).collect();
    assert_eq!(names.len(), 2);
    assert!(names.contains(&"Zed") && names.contains(&"alpha"));
    assert_eq!(l.prefill.due_date.as_deref(), Some("2026-11-30"));
    assert_eq!(l.prefill.start_date, None);
    // Start on 2000-01-01: the day before is out of range, no due date (AS-51).
    let ev = mk(&pool, "Early", "2000-01-01", "2000-01-05", &h1, "")
        .await
        .unwrap();
    let l = list(&pool, View::Event(ev.id), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(l.prefill.due_date, None);
    // An unknown event has no prefill (it shows Today).
    let l = list(&pool, View::Event(UNKNOWN.into()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(l.prefill, Default::default());
}

/// EV001: `event:<unknown>` and `event:zzz` show Today, identical to each other
/// and to Today itself.
#[sqlx::test]
async fn unknown_and_malformed_event_handles_show_today(pool: PgPool) {
    let (t, tag) = insert_tag(&pool, "A").await;
    let (id, _) = add(&pool, "a", Some("2026-11-08"), None).await;
    link(&pool, id, t).await;
    mk(&pool, "E", "2026-12-01", "2026-12-05", &tag, "")
        .await
        .unwrap();
    let today = list(&pool, View::Today, "UTC", Some(NOW)).await.unwrap();
    for raw in [
        format!("event:{UNKNOWN}"),
        "event:zzz".to_owned(),
        "event:".to_owned(),
        "event:1".to_owned(),
        "event:'; DROP TABLE events;--".to_owned(),
    ] {
        let l = list(&pool, View::parse(&raw), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(l, today, "{raw}");
        assert_eq!(l.view, "today");
    }
}

/// EV001: a weekly task due inside the period is moved to the first occurrence
/// after the end at creation, the start date keeps its distance; tasks not
/// selected (recurring or not) are unchanged; a task due outside is unchanged.
#[sqlx::test]
async fn pausing_moves_selected_tasks_due_inside_the_period(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    // Mondays: 2026-11-09, 16, 23.
    let (_, inside) = recurring(&pool, "inside", "2026-11-09", WEEKLY_MON).await;
    sqlx::query("UPDATE tasks SET start_date = '2026-11-07' WHERE public_id = $1::uuid")
        .bind(&inside)
        .execute(&pool)
        .await
        .unwrap();
    let (_, outside) = recurring(&pool, "outside", "2026-11-30", WEEKLY_MON).await;
    let (_, unselected) = recurring(&pool, "unselected", "2026-11-09", WEEKLY_MON).await;
    let (_, plain) = add(&pool, "plain", Some("2026-11-10"), None).await;
    let before_unselected = dates(&pool, &unselected).await;
    let ev = mk(
        &pool,
        "Trip",
        "2026-11-09",
        "2026-11-15",
        &tag,
        &format!("{inside} {outside}"),
    )
    .await
    .unwrap();
    assert_eq!(ev.paused, 2);
    assert_eq!(
        dates(&pool, &inside).await,
        (Some("2026-11-16".into()), Some("2026-11-14".into()))
    );
    assert_eq!(
        dates(&pool, &outside).await.0.as_deref(),
        Some("2026-11-30")
    );
    assert_eq!(dates(&pool, &unselected).await, before_unselected);
    assert_eq!(dates(&pool, &plain).await.0.as_deref(), Some("2026-11-10"));
    // The period includes its first and last day: a task due on the end moves.
    let (_, on_end) = recurring(&pool, "end", "2026-11-23", WEEKLY_MON).await;
    mk(&pool, "Edge", "2026-11-17", "2026-11-23", &tag, &on_end)
        .await
        .unwrap();
    assert_eq!(dates(&pool, &on_end).await.0.as_deref(), Some("2026-11-30"));
    // Paused tasks are still in All.
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert!(titles(&l.active).contains(&"inside"));
}

/// EV001: an `after_done` task due inside the period gets the day after the end at
/// creation.
#[sqlx::test]
async fn after_done_task_due_inside_moves_to_the_day_after_the_end(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, h) = recurring(&pool, "ad", "2026-11-12", AFTER_3_DAYS).await;
    mk(&pool, "Trip", "2026-11-10", "2026-11-14", &tag, &h)
        .await
        .unwrap();
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-15"));
}

/// EV001: checking a paused task before the event skips occurrences inside the
/// period (weekly and `after_done`).
#[sqlx::test]
async fn checking_a_paused_task_skips_the_period(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, weekly) = recurring(&pool, "weekly", "2026-11-09", WEEKLY_MON).await;
    let (_, weekly2) = recurring(&pool, "weekly-unpaused", "2026-11-09", WEEKLY_MON).await;
    let (_, after) = recurring(&pool, "after", "2026-11-09", AFTER_3_DAYS).await;
    // Not due inside the period now, so nothing moves at creation.
    mk(
        &pool,
        "Trip",
        "2026-11-16",
        "2026-11-22",
        &tag,
        &format!("{weekly} {after}"),
    )
    .await
    .unwrap();
    assert_eq!(dates(&pool, &weekly).await.0.as_deref(), Some("2026-11-09"));
    set_completed(&pool, &weekly, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    // Next Monday is 11-16, inside: the first one after the end, 11-23.
    assert_eq!(dates(&pool, &weekly).await.0.as_deref(), Some("2026-11-23"));
    set_completed(&pool, &weekly2, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        dates(&pool, &weekly2).await.0.as_deref(),
        Some("2026-11-16")
    );
    // after_done: today + 3 days = 11-11, outside: unchanged.
    set_completed(&pool, &after, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(dates(&pool, &after).await.0.as_deref(), Some("2026-11-11"));
    // after_done whose next date falls inside: day after the end.
    let (_, after2) = recurring(&pool, "after2", "2026-11-09", AFTER_3_DAYS).await;
    mk(&pool, "Trip2", "2026-11-10", "2026-11-13", &tag, &after2)
        .await
        .unwrap();
    let inside = dates(&pool, &after2).await.0.unwrap();
    assert_eq!(inside, "2026-11-09", "due outside, unchanged at creation");
    set_completed(&pool, &after2, true, "2026-11-09", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(dates(&pool, &after2).await.0.as_deref(), Some("2026-11-14"));
}

/// EV001: overlapping events: all their periods are skipped, whichever was
/// created first.
#[sqlx::test]
async fn overlapping_events_are_all_skipped(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, h) = recurring(&pool, "w", "2026-11-09", WEEKLY_MON).await;
    mk(&pool, "B", "2026-11-16", "2026-11-24", &tag, &h)
        .await
        .unwrap();
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-09"));
    mk(&pool, "A", "2026-11-09", "2026-11-17", &tag, &h)
        .await
        .unwrap();
    // 11-09 is inside A; after A the next Monday is 11-23, inside B; then 11-30.
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-30"));
    // Adjacent events chain too.
    let (_, g) = recurring(&pool, "g", "2027-01-04", WEEKLY_MON).await;
    mk(&pool, "C", "2027-01-11", "2027-01-17", &tag, &g)
        .await
        .unwrap();
    mk(&pool, "D", "2027-01-04", "2027-01-10", &tag, &g)
        .await
        .unwrap();
    assert_eq!(dates(&pool, &g).await.0.as_deref(), Some("2027-01-18"));
}

/// EV001: pause row counts once for duplicates; the recurring checklist lists
/// only active recurring tasks.
#[sqlx::test]
async fn checklist_lists_active_recurring_tasks_only(pool: PgPool) {
    let (_, a) = recurring(&pool, "a", "2026-11-09", WEEKLY_MON).await;
    let (id_b, _) = recurring(&pool, "b", "2026-11-09", WEEKLY_MON).await;
    add(&pool, "plain", None, None).await;
    complete_at(&pool, id_b, "2026-11-08 08:00+00").await;
    let rows = recurring_tasks(&pool).await.unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(
        (rows[0].id.as_str(), rows[0].title.as_str()),
        (a.as_str(), "a")
    );
    assert!(!rows[0].rule.is_empty());
}

/// EV001-A1, A2 (validation checks): every invalid input is an error with its code
/// and nothing is written.
#[sqlx::test]
async fn invalid_events_are_rejected_and_write_nothing(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, rec) = recurring(&pool, "rec", "2026-11-20", WEEKLY_MON).await;
    let (_, plain) = add(&pool, "plain", None, None).await;
    let (done, done_h) = recurring(&pool, "done", "2026-11-20", WEEKLY_MON).await;
    complete_at(&pool, done, "2026-11-08 08:00+00").await;
    let ended = {
        let (_, h) = recurring(&pool, "ended", "2100-12-30", WEEKLY_MON).await;
        sqlx::query("UPDATE task_recurrence SET active = false WHERE task_id = (SELECT id FROM tasks WHERE public_id = $1::uuid)")
            .bind(&h)
            .execute(&pool)
            .await
            .unwrap();
        h
    };
    let before = dump(&pool).await;
    let long = "n".repeat(51);
    let eleven: String = (1..=11)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let fifty_one: String = (1..=51)
        .map(|i| format!("00000000-0000-4000-8000-{i:012x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let huge = "x".repeat(10_000);
    let tag_unknown = format!("{tag} {UNKNOWN}");
    let rec_unknown = format!("{rec} {UNKNOWN}");
    let rec_plain = format!("{rec} {plain}");
    let ok = ("E", "2026-12-01", "2026-12-05");
    let cases: Vec<(EventForm<'_>, &str)> = vec![
        (form("", ok.1, ok.2, &tag, ""), "view_name_empty"),
        (form("   ", ok.1, ok.2, &tag, ""), "view_name_empty"),
        (form(&long, ok.1, ok.2, &tag, ""), "view_name_long"),
        (form(&huge, ok.1, ok.2, &tag, ""), "view_name_long"),
        (form("a\nb", ok.1, ok.2, &tag, ""), "view_name_chars"),
        (form("a\u{202E}b", ok.1, ok.2, &tag, ""), "view_name_chars"),
        (form("a\u{0}b", ok.1, ok.2, &tag, ""), "view_name_chars"),
        (
            form(ok.0, "2026-12-06", "2026-12-05", &tag, ""),
            "date_order",
        ),
        (form(ok.0, "1999-12-31", ok.2, &tag, ""), "date_range"),
        (form(ok.0, ok.1, "2101-01-01", &tag, ""), "date_range"),
        (form(ok.0, "2026-02-30", ok.2, &tag, ""), "date_invalid"),
        (
            form(ok.0, ok.1, "2026-12-05'; --", &tag, ""),
            "date_invalid",
        ),
        (form(ok.0, "", ok.2, &tag, ""), "date_invalid"),
        (form(ok.0, ok.1, "", &tag, ""), "date_invalid"),
        (form(ok.0, "12/01/2026", ok.2, &tag, ""), "date_invalid"),
        (form(ok.0, ok.1, ok.2, "", ""), "event_tags"),
        (form(ok.0, ok.1, ok.2, "   ", ""), "event_tags"),
        (form(ok.0, ok.1, ok.2, &eleven, ""), "view_tags"),
        (form(ok.0, ok.1, ok.2, &tag_unknown, ""), "tag_gone"),
        (form(ok.0, ok.1, ok.2, UNKNOWN, ""), "tag_gone"),
        (form(ok.0, ok.1, ok.2, "1", ""), "tag_gone"),
        (form(ok.0, ok.1, ok.2, "zzz", ""), "tag_gone"),
        (form(ok.0, ok.1, ok.2, &tag, &fifty_one), "event_pauses"),
        (form(ok.0, ok.1, ok.2, &tag, UNKNOWN), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, "zzz"), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, "1"), "task_gone"),
        (
            form(ok.0, ok.1, ok.2, &tag, "'; DROP TABLE tasks;--"),
            "task_gone",
        ),
        (form(ok.0, ok.1, ok.2, &tag, &plain), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, &done_h), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, &ended), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, &rec_unknown), "task_gone"),
        (form(ok.0, ok.1, ok.2, &tag, &rec_plain), "task_gone"),
    ];
    for (f, expected) in &cases {
        let r = create_event(&pool, f, Some(NOW)).await;
        assert_eq!(code(&r), *expected, "{f:?}");
    }
    assert_eq!(dump(&pool).await, before);
    // Exactly 50 pauses and 10 tags are fine.
    let mut many = Vec::new();
    for i in 0..50 {
        many.push(
            recurring_at(
                &pool,
                &format!("r{i}"),
                "2027-02-01",
                WEEKLY_MON,
                NOW - 1_000_000 + 61 * i,
            )
            .await
            .1,
        );
    }
    let mut tags = Vec::new();
    for i in 0..10 {
        tags.push(insert_tag(&pool, &format!("t{i}")).await.1);
    }
    let r = create_event(
        &pool,
        &form("Max", ok.1, ok.2, &tags.join(" "), &many.join(" ")),
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(r.paused, 50);
}

/// EV001-A2: names are unique among views and events ignoring case, in both
/// directions; a failing duplicate writes nothing.
#[sqlx::test]
async fn names_are_shared_with_custom_views_in_both_directions(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let view = |name| ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    create_view(&pool, &view("Work"), Some(NOW - 1000))
        .await
        .unwrap();
    for name in ["work", "WORK", "Work"] {
        let r = mk(&pool, name, "2026-12-01", "2026-12-02", &tag, "").await;
        assert_eq!(code(&r), "view_name_taken", "{name}");
    }
    mk(&pool, "Holiday", "2026-12-01", "2026-12-02", &tag, "")
        .await
        .unwrap();
    let before = dump(&pool).await;
    for name in ["holiday", "HOLIDAY", "Holiday"] {
        let r = create_view(&pool, &view(name), Some(NOW)).await;
        assert_eq!(r.unwrap_err().code(), "view_name_taken", "{name}");
        let r = mk(&pool, name, "2026-12-01", "2026-12-02", &tag, "").await;
        assert_eq!(code(&r), "view_name_taken", "{name}");
    }
    assert_eq!(dump(&pool).await, before);
}

/// EV001-A5: views and events share the creation rate: the 6th of either kind within a
/// minute is `view_rate`.
#[sqlx::test]
async fn views_and_events_share_the_creation_rate(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    // Rate: 3 views and 2 events, then the 6th event and the 6th view.
    for i in 0..3 {
        create_view(
            &pool,
            &ViewForm {
                name: &format!("v{i}"),
                match_mode: "all",
                tags: "",
                start_from: "",
                start_to: "",
                due_from: "2026-01-01",
                due_to: "",
                window_basis: "",
                window_days: "",
            },
            Some(NOW),
        )
        .await
        .unwrap();
    }
    for i in 0..2 {
        create_event(
            &pool,
            &form(&format!("e{i}"), "2026-12-01", "2026-12-02", &tag, ""),
            Some(NOW),
        )
        .await
        .unwrap();
    }
    let r = create_event(
        &pool,
        &form("e6", "2026-12-01", "2026-12-02", &tag, ""),
        Some(NOW + 30),
    )
    .await;
    assert_eq!(code(&r), "view_rate");
    let r = create_view(
        &pool,
        &ViewForm {
            name: "v6",
            match_mode: "all",
            tags: "",
            start_from: "",
            start_to: "",
            due_from: "2026-01-01",
            due_to: "",
            window_basis: "",
            window_days: "",
        },
        Some(NOW + 30),
    )
    .await;
    assert_eq!(r.unwrap_err().code(), "view_rate");
    let r = create_event(
        &pool,
        &form("e6", "2026-12-01", "2026-12-02", &tag, ""),
        Some(NOW + 61),
    )
    .await;
    assert!(r.is_ok());
}

/// EV001-A5: at most 100 events and 20 views, each counted alone: neither number
/// changes the other limit, a refused creation writes nothing, and deleting an event
/// makes room for one.
#[sqlx::test]
async fn views_and_events_have_limits_of_their_own(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let new_event = |name| form(name, "2026-12-01", "2026-12-02", &tag, "");
    let new_view = |name| ViewForm {
        name,
        match_mode: "all",
        tags: "",
        start_from: "",
        start_to: "",
        due_from: "2026-01-01",
        due_to: "",
        window_basis: "",
        window_days: "",
    };
    // 20 views and no event: no more views.
    seed_views(&pool, 20).await;
    let before = stored(&pool).await;
    let r = create_view(&pool, &new_view("21st"), None).await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(stored(&pool).await, before);

    // The 100th event works beside 20 views, the 101st does not.
    seed_events(&pool, 99).await;
    let last = create_event(&pool, &new_event("100th"), None)
        .await
        .unwrap();
    let before = stored(&pool).await;
    let r = create_event(&pool, &new_event("101st"), None).await;
    assert_eq!(code(&r), "event_limit");
    let r = create_view(&pool, &new_view("21st"), None).await;
    assert_eq!(code(&r), "view_limit");
    assert_eq!(stored(&pool).await, before);

    // 100 events leave room for the 20th view, and only for that one.
    sqlx::query("DELETE FROM views WHERE name = 'old1'")
        .execute(&pool)
        .await
        .unwrap();
    let r = create_view(&pool, &new_view("20th"), None).await;
    assert_eq!(code(&r), "ok");
    let r = create_view(&pool, &new_view("21st"), None).await;
    assert_eq!(code(&r), "view_limit");

    // Deleting an event makes room for one, and only for one.
    let r = create_event(&pool, &new_event("101st"), None).await;
    assert_eq!(code(&r), "event_limit");
    delete_event(&pool, &last.id).await.unwrap();
    let (_, tag) = insert_tag(&pool, "U").await;
    let again = form("again", "2026-12-01", "2026-12-02", &tag, "");
    assert_eq!(code(&create_event(&pool, &again, None).await), "ok");
    let more = EventForm {
        name: "more",
        ..again
    };
    let r = create_event(&pool, &more, None).await;
    assert_eq!(code(&r), "event_limit");
}

/// EV001-A5: 30 concurrent creates at 99 events end with exactly 100.
#[sqlx::test]
async fn concurrent_creates_at_99_events_end_with_exactly_100(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    seed_events(&pool, 99).await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..30 {
            let pool = pool.clone();
            let tag = tag.clone();
            joins.push(tokio::spawn(async move {
                let name = format!("new {i}");
                create_event(
                    &pool,
                    &form(&name, "2026-12-01", "2026-12-02", &tag, ""),
                    None,
                )
                .await
                .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    let count = |want: &str| results.iter().filter(|r| code(r) == want).count();
    assert_eq!((count("ok"), count("event_limit")), (1, 29), "{results:?}");
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 100);
}

/// EV001-A2: concurrent `create_event` with the same name (and cases) make exactly
/// one event; the rest are `view_name_taken`.
#[sqlx::test]
async fn concurrent_creates_of_one_name_make_one_event(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let results = bounded(async {
        let mut joins = Vec::new();
        for i in 0..20 {
            let pool = pool.clone();
            let tag = tag.clone();
            joins.push(tokio::spawn(async move {
                let name = ["Trip", "trip"][i % 2];
                create_event(
                    &pool,
                    &form(name, "2026-12-01", "2026-12-02", &tag, ""),
                    Some(NOW),
                )
                .await
                .map(|_| ())
            }));
        }
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    // The shared rate limit may also refuse some (5 per minute); never more than one
    // event is stored and no other error occurs.
    for r in results.iter().filter(|r| r.is_err()) {
        assert!(
            matches!(code(r).as_str(), "view_name_taken" | "view_rate"),
            "{}",
            code(r)
        );
    }
    assert_eq!(ok, 1);
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(total, 1);
    // A concurrent view and event of one name: exactly one wins.
    let pool2 = pool.clone();
    let tag2 = tag.clone();
    let (a, b) = bounded(async {
        let e = tokio::spawn(async move {
            create_event(
                &pool2,
                &form("Same", "2026-12-01", "2026-12-02", &tag2, ""),
                Some(NOW + 1000),
            )
            .await
            .map(|_| ())
        });
        let pool3 = pool.clone();
        let v = tokio::spawn(async move {
            create_view(
                &pool3,
                &ViewForm {
                    name: "same",
                    match_mode: "all",
                    tags: "",
                    start_from: "",
                    start_to: "",
                    due_from: "2026-01-01",
                    due_to: "",
                    window_basis: "",
                    window_days: "",
                },
                Some(NOW + 1000),
            )
            .await
            .map(|_| ())
        });
        (e.await.unwrap(), v.await.unwrap())
    })
    .await;
    assert_eq!(a.is_ok() as u8 + b.is_ok() as u8, 1, "{a:?} {b:?}");
}

/// EV001: the orphan cleanup does not delete a tag that only an event uses, and
/// deletes it after nothing uses it... (events cannot be deleted yet, so it stays).
#[sqlx::test]
async fn orphan_cleanup_keeps_tags_used_by_events(pool: PgPool) {
    let (_, h) = add(&pool, "one", None, None).await;
    for name in ["solo", "evented"] {
        add_task_tag(&pool, &h, name, None).await.unwrap();
    }
    let (solo, evented) = (
        tag_handle(&pool, "solo").await,
        tag_handle(&pool, "evented").await,
    );
    mk(&pool, "E", "2026-12-01", "2026-12-02", &evented, "")
        .await
        .unwrap();
    for tag in [&solo, &evented] {
        remove_task_tag(&pool, &h, tag).await.unwrap();
    }
    assert_eq!(tag_names(&pool).await, ["evented"]);
    let l = list(
        &pool,
        View::Today,
        "UTC",
        Some(at(&pool, "2026-11-08 12:00+00").await),
    )
    .await
    .unwrap();
    assert_eq!(l.events.len(), 1);
}

/// EV001-A1: a failed creation (unknown task after valid tags, rate/limit) leaves
/// the tasks of the pauses untouched, including due dates inside the period.
#[sqlx::test]
async fn failed_creation_moves_nothing(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let (_, h) = recurring(&pool, "w", "2026-11-09", WEEKLY_MON).await;
    let before = dump(&pool).await;
    let r = create_event(
        &pool,
        &form(
            "E",
            "2026-11-09",
            "2026-11-15",
            &tag,
            &format!("{h} {UNKNOWN}"),
        ),
        Some(NOW),
    )
    .await;
    assert_eq!(code(&r), "task_gone");
    assert_eq!(dump(&pool).await, before);
    for i in 0..5 {
        let name = format!("f{i}");
        let f = form(&name, "2027-01-01", "2027-01-02", &tag, "");
        create_event(&pool, &f, Some(NOW)).await.unwrap();
    }
    let before = dump(&pool).await;
    let r = create_event(
        &pool,
        &form("rate", "2026-11-09", "2026-11-15", &tag, &h),
        Some(NOW + 5),
    )
    .await;
    assert_eq!(code(&r), "view_rate");
    assert_eq!(dump(&pool).await, before);
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-09"));
}

/// TK001 "Forever or until" with a pause: the date after the pause counts. On the last
/// day the task moves on, one day later the check completes it.
#[sqlx::test]
async fn a_pause_past_the_last_day_ends_the_rule(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    // Next dates: Monday 11-16 -> 11-23 (weekly), 11-11 -> 11-23 (after 3 days).
    for (i, (rule, until, next)) in [
        (WEEKLY_MON, "2026-11-22", None),
        (WEEKLY_MON, "2026-11-23", Some("2026-11-23")),
        (AFTER_3_DAYS, "2026-11-22", None),
        (AFTER_3_DAYS, "2026-11-23", Some("2026-11-23")),
    ]
    .into_iter()
    .enumerate()
    {
        let rule = RecurFields { until, ..rule };
        let (_, h) = recurring(&pool, "paused", "2026-11-09", rule).await;
        let name = format!("Trip {i}");
        mk(&pool, &name, "2026-11-10", "2026-11-22", &tag, &h)
            .await
            .unwrap();
        set_completed(&pool, &h, true, "2026-11-09", "UTC", Some(NOW))
            .await
            .unwrap();
        let due = dates(&pool, &h).await.0.unwrap();
        assert_eq!(due, next.unwrap_or("2026-11-09"), "{until}");
        let done = super::completed_of(&pool, &h).await.is_some();
        assert_eq!(done, next.is_none(), "{until}");
    }
}

/// An event that moves a task past its rule's last day does not complete it: the task
/// stays active with its rule, and the next check completes it.
#[sqlx::test]
async fn an_event_can_move_a_task_past_its_last_day(pool: PgPool) {
    let (_, tag) = insert_tag(&pool, "T").await;
    let rule = RecurFields {
        until: "2026-11-10",
        ..WEEKLY_MON
    };
    let (_, h) = recurring(&pool, "moved", "2026-11-09", rule).await;
    mk(&pool, "Trip", "2026-11-09", "2026-11-15", &tag, &h)
        .await
        .unwrap();
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-16"));
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    let spec = l.active[0].recurrence.as_ref().expect("still repeating");
    assert_eq!(spec.until.as_deref(), Some("2026-11-10"));
    set_completed(&pool, &h, true, "2026-11-16", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(dates(&pool, &h).await.0.as_deref(), Some("2026-11-16"));
    assert!(super::completed_of(&pool, &h).await.is_some());
}
