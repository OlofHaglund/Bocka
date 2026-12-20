//! Database tests for event phases (EV001 update, `design/events.md` "Phases",
//! abuse case EV001-A7), against `phase_store::set_phase`,
//! `service::create_in_event`, `list::list` with `View::Event`, `edit::get_detail`,
//! `delete` (cascade and undo), `event_store` (delete, templates) and
//! `template_store` (task lines with phases, "Save as template"). HTTP checks
//! (status codes, Origin, session, rendering) are in `http/phases.rs`; backups in
//! `backup/tests/phases.rs`. "Now" is [`NOW`], the zone is UTC.

use sqlx::PgPool;

use super::{LIST_LIMIT, NOW, UNKNOWN, add, complete_at, insert_tag, link};
use crate::tasks::{
    api::{TaskEvent, TaskList, TaskView},
    delete::{delete_task, undo_delete_task},
    edit::get_detail,
    error::TaskError,
    event_store::{create_event, create_event_from, delete_event},
    events::EventForm,
    list::list,
    phase_store::set_phase,
    phases::{Phase, marker},
    service::{InEvent, NewTask, create_in_event},
    tag_store::{add_task_tag, remove_task_tag},
    template_store::{save_event_as_template, save_event_template},
    templates::EventTemplateForm,
    views::View,
};

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// Creates an event (no pauses) with a clock a minute after the previous view or
/// event, so the rate never gets in the way; returns its handle.
async fn event(pool: &PgPool, name: &str, start: &str, end: &str, tags: &str) -> String {
    let existing: i64 =
        sqlx::query_scalar("SELECT (SELECT count(*) FROM views) + (SELECT count(*) FROM events)")
            .fetch_one(pool)
            .await
            .unwrap();
    let form = EventForm {
        name,
        start,
        end,
        tags,
        pauses: "",
    };
    create_event(pool, &form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// Inserts an active task with an optional due date and links it to the tags
/// `tag_ids`; returns (id, handle).
async fn tagged(pool: &PgPool, title: &str, due: Option<&str>, tag_ids: &[i64]) -> (i64, String) {
    let (id, h) = add(pool, title, due, None).await;
    for tag in tag_ids {
        link(pool, id, *tag).await;
    }
    (id, h)
}

/// Every stored phase row as (event handle, task handle, phase), sorted.
async fn rows(pool: &PgPool) -> Vec<(String, String, String)> {
    sqlx::query_as(
        "SELECT e.public_id::text, t.public_id::text, p.phase
           FROM event_task_phases p
           JOIN events e ON e.id = p.event_id
           JOIN tasks t ON t.id = p.task_id
          ORDER BY 1, 2",
    )
    .fetch_all(pool)
    .await
    .unwrap()
}

/// A dump of tasks, tags, links, events and phase rows: proves nothing was written.
async fn dump(pool: &PgPool) -> String {
    let tasks: Vec<(i64, String, Option<String>, f64)> = sqlx::query_as(
        "SELECT id, title, due_date::text, extract(epoch FROM updated_at)::float8
           FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let counts: (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM tags), (SELECT count(*) FROM task_tags),
                (SELECT count(*) FROM events), (SELECT count(*) FROM event_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{tasks:?} {counts:?} {:?}", rows(pool).await)
}

/// The event view at [`NOW`] in UTC.
async fn view(pool: &PgPool, handle: &str) -> TaskList {
    list(pool, View::Event(handle.to_owned()), "UTC", Some(NOW))
        .await
        .unwrap()
}

/// The phase a listed task carries in the event view.
fn phase_of<'a>(tasks: &'a [TaskView], handle: &str) -> Option<&'a str> {
    tasks
        .iter()
        .find(|t| t.id == handle)
        .unwrap_or_else(|| panic!("task {handle} not listed"))
        .phase
        .as_deref()
}

/// The events of a task's detail as (event handle, phase).
async fn detail_events(pool: &PgPool, task: &str) -> Vec<(String, String)> {
    get_detail(pool, task)
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|TaskEvent { id, phase, .. }| (id, phase))
        .collect()
}

/// Creates a task through the create form of an event view: title, due date, tag
/// handles, and the event handle and phase word sent with the form.
async fn create_with(
    pool: &PgPool,
    title: &str,
    due: &str,
    tags: &str,
    event: &str,
    phase: &str,
) -> Result<i64, TaskError> {
    let new = NewTask {
        title,
        due,
        start: "",
        tags,
        recur: Default::default(),
        remind: "",
    };
    create_in_event(pool, &new, &InEvent { event, phase }, None).await
}

/// The handle of the task with internal id `id`.
async fn handle_of(pool: &PgPool, id: i64) -> String {
    super::handle_of(pool, id).await
}

/// EV001-A7 check 1: a new task in an event has phase Before (no row) and is in
/// the Before section; During moves it there (one row); back to Before deletes
/// the row. The detail and the returned task follow.
#[sqlx::test]
async fn a_new_task_is_before_and_moves_between_phases(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let id = create_with(&pool, "Pack", "2026-12-09", &trip, &ev, "before")
        .await
        .unwrap();
    let task = handle_of(&pool, id).await;
    assert!(rows(&pool).await.is_empty(), "before is not stored");
    assert_eq!(
        phase_of(&view(&pool, &ev).await.active, &task),
        Some("before")
    );
    assert_eq!(
        detail_events(&pool, &task).await,
        [(ev.clone(), "before".into())]
    );

    let saved = set_phase(&pool, &task, &ev, "during").await.unwrap();
    assert_eq!(saved.id, task);
    assert_eq!(saved.events.len(), 1);
    assert_eq!(saved.events[0].phase, "during");
    assert_eq!(saved.events[0].name, "Holiday");
    assert_eq!(
        rows(&pool).await,
        [(ev.clone(), task.clone(), "during".into())]
    );
    assert_eq!(
        phase_of(&view(&pool, &ev).await.active, &task),
        Some("during")
    );

    // Setting the same phase again is idempotent: still one row.
    set_phase(&pool, &task, &ev, "during").await.unwrap();
    assert_eq!(rows(&pool).await.len(), 1);
    for phase in ["start_day", "after"] {
        let saved = set_phase(&pool, &task, &ev, phase).await.unwrap();
        assert_eq!(saved.events[0].phase, phase);
        assert_eq!(
            rows(&pool).await,
            [(ev.clone(), task.clone(), phase.into())]
        );
    }

    let saved = set_phase(&pool, &task, &ev, "before").await.unwrap();
    assert_eq!(saved.events[0].phase, "before");
    assert!(
        rows(&pool).await.is_empty(),
        "back to before deletes the row"
    );
    assert_eq!(
        phase_of(&view(&pool, &ev).await.active, &task),
        Some("before")
    );
    // Before again on a task without a row is fine and writes nothing.
    set_phase(&pool, &task, &ev, "before").await.unwrap();
    assert!(rows(&pool).await.is_empty());
}

/// EV001-A7 check 2: the create form with phase After writes the After row; the
/// same call with another event's handle, for a task without the event's tags, an
/// unknown or malformed event, or a bad phase word writes no row and no error
/// (the task itself is created).
#[sqlx::test]
async fn create_writes_the_phase_only_for_a_member(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let (_, work) = insert_tag(&pool, "Work").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let other = event(&pool, "Conference", "2027-01-10", "2027-01-12", &work).await;
    let id = create_with(&pool, "Unpack", "2026-12-15", &trip, &ev, "after")
        .await
        .unwrap();
    let unpack = handle_of(&pool, id).await;
    assert_eq!(
        rows(&pool).await,
        [(ev.clone(), unpack.clone(), "after".into())]
    );
    assert_eq!(
        phase_of(&view(&pool, &ev).await.active, &unpack),
        Some("after")
    );

    let long = "a".repeat(10_000);
    let cases: Vec<(&str, &str, &str)> = vec![
        // In the view of another event: the task has Trip, not Work.
        (&trip, &other, "after"),
        // No tag of the event at all.
        ("", &ev, "during"),
        (&work, &ev, "during"),
        // Unknown, malformed or mixed handles.
        (&trip, UNKNOWN, "during"),
        (&trip, "zzz", "during"),
        (&trip, "1", "during"),
        (&trip, &trip, "during"),
        (&trip, &long, "during"),
        // Bad phase words.
        (&trip, &ev, "DURING"),
        (&trip, &ev, ""),
        (&trip, &ev, "1"),
        (&trip, &ev, &long),
        // Before writes no row.
        (&trip, &ev, "before"),
        // No event.
        (&trip, "", "during"),
    ];
    let before = rows(&pool).await;
    let mut created = 0;
    for (i, (tags, event, phase)) in cases.into_iter().enumerate() {
        let title = format!("case {i}");
        let r = create_with(&pool, &title, "", tags, event, phase).await;
        assert_eq!(code(&r), "ok", "case {i}");
        created += 1;
        assert_eq!(rows(&pool).await, before, "case {i}: no row");
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 1 + created);
    // A member of the other event gets its row there.
    let id = create_with(&pool, "Slides", "", &work, &other, "start_day")
        .await
        .unwrap();
    let slides = handle_of(&pool, id).await;
    assert!(
        rows(&pool)
            .await
            .contains(&(other.clone(), slides, "start_day".into()))
    );
}

/// A create that fails validation writes neither the task nor a phase row.
#[sqlx::test]
async fn a_failed_create_writes_no_phase(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let before = dump(&pool).await;
    for (title, due) in [("", ""), ("ok", "2026-02-30"), ("ok", "1999-12-31")] {
        let r = create_with(&pool, title, due, &trip, &ev, "after").await;
        assert_ne!(code(&r), "ok", "{title:?} {due:?}");
    }
    assert_eq!(dump(&pool).await, before);
}

/// The create form's prefill in an event view: the event handle and the due date
/// per phase (before: the day before the start, start_day and during: the start,
/// after: the day after the end); other views have neither.
#[sqlx::test]
async fn prefill_has_the_event_and_a_date_per_phase(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let shown = view(&pool, &ev).await;
    assert_eq!(shown.prefill.event.as_deref(), Some(ev.as_str()));
    let dates = shown.prefill.phase_dates.expect("phase dates");
    assert_eq!(dates.before.as_deref(), Some("2026-12-09"));
    assert_eq!(dates.start_day.as_deref(), Some("2026-12-10"));
    assert_eq!(dates.during.as_deref(), Some("2026-12-10"));
    assert_eq!(dates.after.as_deref(), Some("2026-12-15"));
    assert_eq!(shown.prefill.due_date.as_deref(), Some("2026-12-09"));
    for other in [View::Today, View::All, View::Tag(trip.clone())] {
        let l = list(&pool, other.clone(), "UTC", Some(NOW)).await.unwrap();
        assert_eq!(l.prefill.event, None, "{other:?}");
        assert_eq!(l.prefill.phase_dates, None, "{other:?}");
    }
    // An unknown event handle is Today: no event prefill.
    let l = list(&pool, View::Event(UNKNOWN.into()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!((l.prefill.event, l.prefill.phase_dates), (None, None));
}

/// Date range edges of the prefill: an event from 2000-01-01 to 2100-12-31 has no
/// Before or After date (outside the dates the task model accepts); one day
/// inside on each side gives exactly the first and last accepted dates.
#[sqlx::test]
async fn prefill_at_the_edges_of_the_date_range(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let whole = event(&pool, "Whole", "2000-01-01", "2100-12-31", &trip).await;
    let dates = view(&pool, &whole).await.prefill.phase_dates.unwrap();
    assert_eq!(dates.before, None);
    assert_eq!(dates.start_day.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.during.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.after, None);
    let inner = event(&pool, "Inner", "2000-01-02", "2100-12-30", &trip).await;
    let dates = view(&pool, &inner).await.prefill.phase_dates.unwrap();
    assert_eq!(dates.before.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.after.as_deref(), Some("2100-12-31"));
    // The prefilled dates are accepted by create (After on the last day).
    let r = create_with(&pool, "Last", "2100-12-31", &trip, &inner, "after").await;
    assert_eq!(code(&r), "ok");
    let r = create_with(&pool, "First", "2000-01-01", &trip, &inner, "before").await;
    assert_eq!(code(&r), "ok");
}

/// EV001-A7 check 5: unknown or malformed task (`task_gone`), event
/// (`event_gone`), a task not in the event (`event_not_member`), and `DURING`,
/// empty, `1` or long values (`event_phase`): nothing written. The phase word is
/// checked first, then the task, then the event, then membership.
#[sqlx::test]
async fn set_phase_refusals_write_nothing(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let (work_id, _) = insert_tag(&pool, "Work").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (_, member) = tagged(&pool, "member", None, &[trip_id]).await;
    let (_, outsider) = tagged(&pool, "outsider", None, &[work_id]).await;
    let (_, bare) = tagged(&pool, "bare", None, &[]).await;
    set_phase(&pool, &member, &ev, "after").await.unwrap();
    let before = dump(&pool).await;
    let long = "x".repeat(10_000);
    let long_handle = format!("{member}{}", "0".repeat(10_000));
    let upper_unknown = UNKNOWN.to_uppercase();
    let cases: Vec<(&str, &str, &str, &str)> = vec![
        // Phase first: a bad word wins over every bad handle.
        (&member, &ev, "DURING", "event_phase"),
        (&member, &ev, "During", "event_phase"),
        (&member, &ev, "", "event_phase"),
        (&member, &ev, "1", "event_phase"),
        (&member, &ev, " during", "event_phase"),
        (&member, &ev, "start day", "event_phase"),
        (&member, &ev, &long, "event_phase"),
        (UNKNOWN, UNKNOWN, "x", "event_phase"),
        // Task next.
        (UNKNOWN, &ev, "during", "task_gone"),
        (&upper_unknown, &ev, "during", "task_gone"),
        ("zzz", &ev, "during", "task_gone"),
        ("", &ev, "during", "task_gone"),
        ("1", &ev, "during", "task_gone"),
        (&long_handle, &ev, "during", "task_gone"),
        (&ev, &ev, "during", "task_gone"),
        (&trip, &ev, "during", "task_gone"),
        (UNKNOWN, "zzz", "during", "task_gone"),
        // Then the event.
        (&member, UNKNOWN, "during", "event_gone"),
        (&member, "zzz", "during", "event_gone"),
        (&member, "", "during", "event_gone"),
        (&member, "1", "during", "event_gone"),
        (&member, &long, "during", "event_gone"),
        (&member, &member, "during", "event_gone"),
        (&member, &trip, "during", "event_gone"),
        (
            &member,
            "'; DELETE FROM event_task_phases; --",
            "during",
            "event_gone",
        ),
        // Then membership.
        (&outsider, &ev, "during", "event_not_member"),
        (&bare, &ev, "during", "event_not_member"),
        (&outsider, &ev, "before", "event_not_member"),
        (&bare, &ev, "before", "event_not_member"),
    ];
    for (task, event, phase, want) in cases {
        let r = set_phase(&pool, task, event, phase).await;
        assert_eq!(
            code(&r),
            want,
            "{} {} {}",
            &task[..task.len().min(40)],
            &event[..event.len().min(40)],
            &phase[..phase.len().min(20)]
        );
        assert_eq!(dump(&pool).await, before);
    }
    // Mixed-case handles name the same records (handles are case-insensitive).
    let saved = set_phase(&pool, &member.to_uppercase(), &ev.to_uppercase(), "during")
        .await
        .unwrap();
    assert_eq!(saved.id, member);
    assert_eq!(rows(&pool).await, [(ev, member, "during".into())]);
}

/// The database refuses a stored `before` and unknown words (second layer), and a
/// second row for the same task and event.
#[sqlx::test]
async fn the_table_accepts_only_three_words_and_one_row_per_pair(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (task_id, _) = tagged(&pool, "t", None, &[trip_id]).await;
    let event_id: i64 = sqlx::query_scalar("SELECT id FROM events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let insert = |phase: &'static str| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO event_task_phases (event_id, task_id, phase) VALUES ($1, $2, $3)",
            )
            .bind(event_id)
            .bind(task_id)
            .bind(phase)
            .execute(&pool)
            .await
        }
    };
    for bad in ["before", "DURING", "", "x"] {
        assert!(insert(bad).await.is_err(), "{bad}");
    }
    assert!(insert("during").await.is_ok());
    assert!(insert("after").await.is_err(), "primary key");
    let _ = ev;
}

/// The task need not be active: a completed task's phase can be set, and it is
/// not in the active list (the completed area carries no phase).
#[sqlx::test]
async fn a_completed_task_can_get_a_phase(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (id, task) = tagged(&pool, "done", Some("2026-12-11"), &[trip_id]).await;
    complete_at(&pool, id, "2026-11-08 11:00+00").await;
    let saved = set_phase(&pool, &task, &ev, "during").await.unwrap();
    assert!(saved.completed);
    assert_eq!(rows(&pool).await.len(), 1);
    let shown = view(&pool, &ev).await;
    assert!(shown.active.iter().all(|t| t.id != task));
    let done = shown
        .completed
        .iter()
        .find(|t| t.id == task)
        .expect("completed today");
    assert_eq!(done.phase, None);
}

/// Other views never carry a phase; in an event view every active task does.
#[sqlx::test]
async fn only_the_event_view_carries_phases(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (_, a) = tagged(&pool, "a", Some("2026-11-08"), &[trip_id]).await;
    let (_, b) = tagged(&pool, "b", None, &[trip_id]).await;
    set_phase(&pool, &a, &ev, "during").await.unwrap();
    for other in [View::Today, View::All, View::Tag(trip.clone())] {
        let l = list(&pool, other.clone(), "UTC", Some(NOW)).await.unwrap();
        assert!(l.active.iter().all(|t| t.phase.is_none()), "{other:?}");
    }
    let shown = view(&pool, &ev).await;
    assert_eq!(phase_of(&shown.active, &a), Some("during"));
    assert_eq!(phase_of(&shown.active, &b), Some("before"));
}

/// EV001-A7 check 4: a task in two events has an independent phase in each; the
/// detail lists one entry per event (oldest first) with its phase.
#[sqlx::test]
async fn two_events_have_independent_phases(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let (work_id, work) = insert_tag(&pool, "Work").await;
    let first = event(&pool, "First", "2026-12-10", "2026-12-14", &trip).await;
    let second = event(&pool, "Second", "2027-01-10", "2027-01-12", &work).await;
    let (_, task) = tagged(&pool, "both", Some("2026-12-12"), &[trip_id, work_id]).await;
    set_phase(&pool, &task, &first, "during").await.unwrap();
    let saved = set_phase(&pool, &task, &second, "after").await.unwrap();
    let names: Vec<(&str, &str)> = saved
        .events
        .iter()
        .map(|e| (e.name.as_str(), e.phase.as_str()))
        .collect();
    assert_eq!(names, [("First", "during"), ("Second", "after")]);
    assert_eq!(
        phase_of(&view(&pool, &first).await.active, &task),
        Some("during")
    );
    assert_eq!(
        phase_of(&view(&pool, &second).await.active, &task),
        Some("after")
    );
    set_phase(&pool, &task, &first, "before").await.unwrap();
    assert_eq!(
        detail_events(&pool, &task).await,
        [
            (first.clone(), "before".into()),
            (second.clone(), "after".into())
        ]
    );
    assert_eq!(rows(&pool).await, [(second, task, "after".into())]);
}

/// A task that is in an event through two of its tags is listed once and has one
/// phase there; the detail lists the event once.
#[sqlx::test]
async fn two_tags_of_one_event_give_one_entry(pool: PgPool) {
    let (a_id, a) = insert_tag(&pool, "A").await;
    let (b_id, b) = insert_tag(&pool, "B").await;
    let ev = event(
        &pool,
        "Both",
        "2026-12-10",
        "2026-12-14",
        &format!("{a} {b}"),
    )
    .await;
    let (_, task) = tagged(&pool, "t", None, &[a_id, b_id]).await;
    let saved = set_phase(&pool, &task, &ev, "after").await.unwrap();
    assert_eq!(saved.events.len(), 1);
    let shown = view(&pool, &ev).await;
    assert_eq!(shown.active.iter().filter(|t| t.id == task).count(), 1);
}

/// TA003: a task with only a sub tag of an event tag is part of the event: its
/// phase can be set and created; a look-alike prefix (`Tripx`, `Trip_`) is not.
#[sqlx::test]
async fn sub_tags_make_a_task_part_of_the_event(pool: PgPool) {
    let (_, sub) = add(&pool, "sub", None, None).await;
    add_task_tag(&pool, &sub, "Trip/Day1", None).await.unwrap();
    let (_, deep) = add(&pool, "deep", None, None).await;
    add_task_tag(&pool, &deep, "Trip/Day1/Morning", None)
        .await
        .unwrap();
    let (_, near) = add(&pool, "near", None, None).await;
    add_task_tag(&pool, &near, "Tripx", None).await.unwrap();
    add_task_tag(&pool, &near, "Trip_", None).await.unwrap();
    let trip: String = sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'Trip'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    set_phase(&pool, &sub, &ev, "during").await.unwrap();
    set_phase(&pool, &deep, &ev, "after").await.unwrap();
    assert_eq!(
        code(&set_phase(&pool, &near, &ev, "during").await),
        "event_not_member"
    );
    assert_eq!(
        detail_events(&pool, &sub).await,
        [(ev.clone(), "during".into())]
    );
    assert!(detail_events(&pool, &near).await.is_empty());
    let shown = view(&pool, &ev).await;
    assert_eq!(phase_of(&shown.active, &sub), Some("during"));
    assert_eq!(phase_of(&shown.active, &deep), Some("after"));
    // The create form: a sub tag in the title makes the new task a member.
    let id = create_with(&pool, "Swim #Trip/Day2", "", "", &ev, "during")
        .await
        .unwrap();
    let swim = handle_of(&pool, id).await;
    assert!(
        rows(&pool)
            .await
            .contains(&(ev.clone(), swim, "during".into()))
    );
    // An event of a sub tag does not include the parent's other tasks.
    let day1: String =
        sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'Trip/Day1'")
            .fetch_one(&pool)
            .await
            .unwrap();
    let narrow = event(&pool, "Day one", "2026-12-10", "2026-12-10", &day1).await;
    let id = create_with(&pool, "Plain trip #Trip", "", "", &narrow, "after")
        .await
        .unwrap();
    let plain = handle_of(&pool, id).await;
    assert!(rows(&pool).await.iter().all(|r| r.1 != plain));
    assert_eq!(
        code(&set_phase(&pool, &plain, &narrow, "after").await),
        "event_not_member"
    );
}

/// events.md: a row whose task lost the event's tag is kept but has no effect
/// (no detail entry, not listed); it comes back into effect with the tag.
#[sqlx::test]
async fn a_removed_tag_keeps_the_row_without_effect(pool: PgPool) {
    let (_, task) = add(&pool, "t", None, None).await;
    add_task_tag(&pool, &task, "Trip", None).await.unwrap();
    add_task_tag(&pool, &task, "Keep", None).await.unwrap();
    let trip: String = sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = 'Trip'")
        .fetch_one(&pool)
        .await
        .unwrap();
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    set_phase(&pool, &task, &ev, "after").await.unwrap();
    remove_task_tag(&pool, &task, &trip).await.unwrap();
    assert!(detail_events(&pool, &task).await.is_empty());
    assert!(view(&pool, &ev).await.active.iter().all(|t| t.id != task));
    assert_eq!(rows(&pool).await.len(), 1, "row kept");
    assert_eq!(
        code(&set_phase(&pool, &task, &ev, "during").await),
        "event_not_member"
    );
    assert_eq!(rows(&pool).await[0].2, "after", "unchanged by the refusal");
    add_task_tag(&pool, &task, "Trip", None).await.unwrap();
    assert_eq!(detail_events(&pool, &task).await, [(ev, "after".into())]);
}

/// EV001-A7 check 6: deleting the event removes its rows (only its rows);
/// deleting a task removes its rows; undoing the deletion restores them, except
/// for events deleted in between.
#[sqlx::test]
async fn deletes_cascade_and_undo_restores(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let (work_id, work) = insert_tag(&pool, "Work").await;
    let first = event(&pool, "First", "2026-12-10", "2026-12-14", &trip).await;
    let second = event(&pool, "Second", "2027-01-10", "2027-01-12", &work).await;
    let (_, a) = tagged(&pool, "a", None, &[trip_id, work_id]).await;
    let (_, b) = tagged(&pool, "b", None, &[trip_id]).await;
    set_phase(&pool, &a, &first, "during").await.unwrap();
    set_phase(&pool, &a, &second, "after").await.unwrap();
    set_phase(&pool, &b, &first, "start_day").await.unwrap();

    // Delete task a: its two rows go, b's stays.
    let token = delete_task(&pool, &a).await.unwrap();
    assert_eq!(
        rows(&pool).await,
        [(first.clone(), b.clone(), "start_day".into())]
    );
    // Undo: both rows come back.
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(
        detail_events(&pool, &a).await,
        [
            (first.clone(), "during".into()),
            (second.clone(), "after".into())
        ]
    );
    assert_eq!(rows(&pool).await.len(), 3);

    // Delete a again, then the second event, then undo: only the first's row.
    let token = delete_task(&pool, &a).await.unwrap();
    delete_event(&pool, &second).await.unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    let mut want = vec![
        (first.clone(), a.clone(), "during".to_owned()),
        (first.clone(), b.clone(), "start_day".to_owned()),
    ];
    want.sort();
    assert_eq!(rows(&pool).await, want);

    // Deleting the first event removes its rows; the tasks stay.
    delete_event(&pool, &first).await.unwrap();
    assert!(rows(&pool).await.is_empty());
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 2);
}

/// Deleting a task's rows directly through the database (the cascade) also holds
/// for a deletion that bypasses the app (a second layer).
#[sqlx::test]
async fn the_foreign_keys_cascade(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (id, task) = tagged(&pool, "t", None, &[trip_id]).await;
    set_phase(&pool, &task, &ev, "during").await.unwrap();
    sqlx::query("DELETE FROM tasks WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    assert!(rows(&pool).await.is_empty());
    let (_, task) = tagged(&pool, "u", None, &[trip_id]).await;
    set_phase(&pool, &task, &ev, "during").await.unwrap();
    sqlx::query("DELETE FROM events")
        .execute(&pool)
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM event_task_phases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
}

/// The 500-row cap applies to the whole event view, not per phase: 501 tasks in
/// four phases list 500, newest first, each with its phase.
#[sqlx::test]
async fn the_cap_applies_to_the_whole_event_view(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    super::seed(&pool, LIST_LIMIT as i64 + 1, "seeded").await;
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) SELECT id, $1 FROM tasks")
        .bind(trip_id)
        .execute(&pool)
        .await
        .unwrap();
    // Every phase gets some tasks (by id: 0 before, 1 start_day, 2 during, 3 after).
    sqlx::query(
        "INSERT INTO event_task_phases (event_id, task_id, phase)
         SELECT e.id, t.id, (ARRAY['start_day','during','after'])[t.id % 4]
           FROM events e, tasks t WHERE t.id % 4 <> 0",
    )
    .execute(&pool)
    .await
    .unwrap();
    let shown = view(&pool, &ev).await;
    assert_eq!(shown.active.len(), LIST_LIMIT);
    assert_eq!(shown.active[0].title, "seeded 1", "newest first");
    let mut seen = std::collections::HashMap::new();
    for task in &shown.active {
        *seen.entry(task.phase.clone().unwrap()).or_insert(0) += 1;
    }
    assert_eq!(seen.len(), 4, "{seen:?}");
    assert_eq!(seen.values().sum::<i32>(), LIST_LIMIT as i32);
}

/// EV001-A7 check 7 (EV002): a template line `during\t2` used with start
/// 2027-01-10 gives due 2027-01-12 and the During row; start_day, after (0 = the
/// day after the end) and before lines give their dates and phases (before: no row).
#[sqlx::test]
async fn template_lines_give_dates_and_phases(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let form = EventTemplateForm {
        name: "Vacation",
        length: "7",
        tags: &trip,
        pauses: "",
        tasks: "during\t2\tSwim\nstart_day\t0\tArrive\nafter\t0\tUnpack\nbefore\t3\tPack\nstart_day\t\tSouvenirs\nduring\t6\tLast day",
    };
    let t = save_event_template(&pool, "", &form, Some(NOW - 5000))
        .await
        .unwrap();
    let phases: Vec<(&str, Option<i32>, &str)> = t
        .tasks
        .iter()
        .map(|l| (l.text.as_str(), l.days_before, l.phase.as_str()))
        .collect();
    assert_eq!(
        phases,
        [
            ("Swim", Some(2), "during"),
            ("Arrive", Some(0), "start_day"),
            ("Unpack", Some(0), "after"),
            ("Pack", Some(3), "before"),
            ("Souvenirs", None, "start_day"),
            ("Last day", Some(6), "during"),
        ]
    );
    let form = EventForm {
        name: "Vacation",
        start: "2027-01-10",
        end: "2027-01-16",
        tags: &trip,
        pauses: "",
    };
    let ev = create_event_from(&pool, &form, Some(&t.id), Some(NOW))
        .await
        .unwrap()
        .id;
    let got: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT t.title, t.due_date::text, p.phase FROM tasks t
           LEFT JOIN event_task_phases p ON p.task_id = t.id ORDER BY t.title",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let s = |v: &str| Some(v.to_owned());
    assert_eq!(
        got,
        [
            ("Arrive".into(), s("2027-01-10"), s("start_day")),
            ("Last day".into(), s("2027-01-16"), s("during")),
            ("Pack".into(), s("2027-01-07"), None),
            ("Souvenirs".into(), None, s("start_day")),
            ("Swim".into(), s("2027-01-12"), s("during")),
            ("Unpack".into(), s("2027-01-17"), s("after")),
        ]
    );
    // Every created task fits its phase: no "outside" marker in the view.
    let shown = view(&pool, &ev).await;
    for task in &shown.active {
        let phase = crate::tasks::phases::Phase::parse(task.phase.as_deref().unwrap()).unwrap();
        let m = crate::tasks::phases::marker(
            phase,
            task.due_date.as_deref(),
            "2027-01-10",
            "2027-01-16",
        );
        assert!(
            m.is_none() || task.due_date.is_none(),
            "{}: {m:?}",
            task.title
        );
    }
}

/// templates.md: a `during` line with N ≥ the length is `template_offset` and
/// nothing is saved; N = length − 1 is accepted.
#[sqlx::test]
async fn during_beyond_the_length_is_template_offset(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let mk = |tasks: &'static str, length: &'static str| EventTemplateForm {
        name: "Trip",
        length,
        tags: "",
        pauses: "",
        tasks,
    };
    for (tasks, length) in [("during\t3\tToo late", "3"), ("during\t365\tWay late", "1")] {
        let mut form = mk(tasks, length);
        form.tags = &trip;
        let r = save_event_template(&pool, "", &form, Some(NOW)).await;
        assert_eq!(code(&r), "template_offset", "{tasks:?}");
    }
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM event_templates")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(n, 0);
    let mut form = mk("during\t2\tLast", "3");
    form.tags = &trip;
    assert_eq!(
        code(&save_event_template(&pool, "", &form, Some(NOW)).await),
        "ok"
    );
    // Unknown phase words are `event_phase`, nothing saved.
    let mut form = mk("DURING\t1\tSwim", "3");
    form.name = "Other";
    form.tags = &trip;
    assert_eq!(
        code(&save_event_template(&pool, "", &form, Some(NOW + 61)).await),
        "event_phase"
    );
}

/// The database refuses a template line with an unknown phase, or a start_day
/// line with N other than none or 0 (second layer).
#[sqlx::test]
async fn the_database_refuses_bad_template_line_phases(pool: PgPool) {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO event_templates (name, name_key, length_days) VALUES ('t', 't', 3)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let insert = |phase: &'static str, days: Option<i32>, pos: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                "INSERT INTO event_template_tasks (template_id, position, text, days_before, phase)
                 VALUES ($1, $2, 'x', $3, $4)",
            )
            .bind(id)
            .bind(pos)
            .bind(days)
            .bind(phase)
            .execute(&pool)
            .await
        }
    };
    assert!(insert("DURING", Some(1), 0).await.is_err());
    assert!(insert("", Some(1), 0).await.is_err());
    assert!(insert("start_day", Some(1), 0).await.is_err());
    assert!(insert("start_day", Some(0), 0).await.is_ok());
    assert!(insert("start_day", None, 1).await.is_ok());
    assert!(insert("before", Some(3), 2).await.is_ok());
    // A line without a phase is `before` (column default).
    sqlx::query(
        "INSERT INTO event_template_tasks (template_id, position, text, days_before)
         VALUES ($1, 3, 'old', 2)",
    )
    .bind(id)
    .execute(&pool)
    .await
    .unwrap();
    let phase: String =
        sqlx::query_scalar("SELECT phase FROM event_template_tasks WHERE position = 3")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(phase, "before");
}

/// EV001-A7 check 7: "Save as template" keeps each task's phase and computes the
/// days for it; a due date that does not fit the phase (or none) gives a line
/// with no date but keeps the phase. Using the saved template again reproduces
/// the dates and phases.
#[sqlx::test]
async fn save_as_template_keeps_phases_and_offsets(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-20", "2026-12-26", &trip).await;
    let mk = |title: &'static str, due: Option<&'static str>, k: i32| {
        let pool = pool.clone();
        async move {
            let (id, h): (i64, String) = sqlx::query_as(
                "INSERT INTO tasks (title, due_date, created_at)
                 VALUES ($1, $2::date, '2026-01-01'::timestamptz + $3 * interval '1 minute')
                 RETURNING id, public_id::text",
            )
            .bind(title)
            .bind(due)
            .bind(k)
            .fetch_one(&pool)
            .await
            .unwrap();
            link(&pool, id, trip_id).await;
            h
        }
    };
    let pack = mk("Pack", Some("2026-12-17"), 1).await;
    let arrive = mk("Arrive", Some("2026-12-20"), 2).await;
    let swim = mk("Swim", Some("2026-12-22"), 3).await;
    let unpack = mk("Unpack", Some("2026-12-27"), 4).await;
    let review = mk("Review", Some("2027-01-06"), 5).await;
    let misfit = mk("Misfit", Some("2026-12-01"), 6).await;
    let undated = mk("Undated", None, 7).await;
    set_phase(&pool, &arrive, &ev, "start_day").await.unwrap();
    set_phase(&pool, &swim, &ev, "during").await.unwrap();
    set_phase(&pool, &unpack, &ev, "after").await.unwrap();
    set_phase(&pool, &review, &ev, "after").await.unwrap();
    set_phase(&pool, &misfit, &ev, "during").await.unwrap();
    set_phase(&pool, &undated, &ev, "after").await.unwrap();
    let _ = pack;
    let saved = save_event_as_template(&pool, &ev, Some(NOW + 1))
        .await
        .unwrap();
    let lines: Vec<(&str, Option<i32>, &str)> = saved
        .tasks
        .iter()
        .map(|l| (l.text.as_str(), l.days_before, l.phase.as_str()))
        .collect();
    assert_eq!(
        lines,
        [
            ("Undated", None, "after"),
            ("Misfit", None, "during"),
            ("Review", Some(10), "after"),
            ("Unpack", Some(0), "after"),
            ("Swim", Some(2), "during"),
            ("Arrive", Some(0), "start_day"),
            ("Pack", Some(3), "before"),
        ]
    );
    // Used again for a new period, the dates move with it.
    let form = EventForm {
        name: "Holiday again",
        start: "2027-06-01",
        end: "2027-06-07",
        tags: &trip,
        pauses: "",
    };
    let again = create_event_from(&pool, &form, Some(&saved.id), Some(NOW + 200))
        .await
        .unwrap()
        .id;
    let got: Vec<(String, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT t.title, t.due_date::text, p.phase FROM tasks t
           JOIN events e ON e.public_id = $1::uuid
           LEFT JOIN event_task_phases p ON p.task_id = t.id AND p.event_id = e.id
          WHERE t.created_at > '2026-06-01' ORDER BY t.title",
    )
    .bind(&again)
    .fetch_all(&pool)
    .await
    .unwrap();
    let s = |v: &str| Some(v.to_owned());
    assert_eq!(
        got,
        [
            ("Arrive".into(), s("2027-06-01"), s("start_day")),
            ("Misfit".into(), None, s("during")),
            ("Pack".into(), s("2027-05-29"), None),
            ("Review".into(), s("2027-06-18"), s("after")),
            ("Swim".into(), s("2027-06-03"), s("during")),
            ("Undated".into(), None, s("after")),
            ("Unpack".into(), s("2027-06-08"), s("after")),
        ]
    );
}

/// "Save as template" of a long event: After and Before days over 365 are saved
/// as 365, a During line keeps its days (less than the length).
#[sqlx::test]
async fn save_as_template_caps_after_days(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Year", "2026-12-01", "2027-11-30", &trip).await;
    let (_, late) = tagged(&pool, "late", Some("2029-01-01"), &[trip_id]).await;
    let (_, mid) = tagged(&pool, "mid", Some("2027-06-01"), &[trip_id]).await;
    let (_, early) = tagged(&pool, "early", Some("2020-01-01"), &[trip_id]).await;
    set_phase(&pool, &late, &ev, "after").await.unwrap();
    set_phase(&pool, &mid, &ev, "during").await.unwrap();
    let _ = early;
    let saved = save_event_as_template(&pool, &ev, Some(NOW + 1)).await;
    let saved = saved.unwrap();
    let by = |text: &str| {
        saved
            .tasks
            .iter()
            .find(|l| l.text == text)
            .map(|l| (l.days_before, l.phase.clone()))
            .unwrap()
    };
    assert_eq!(by("late"), (Some(365), "after".into()));
    assert_eq!(by("mid"), (Some(182), "during".into()));
    assert_eq!(by("early"), (Some(365), "before".into()));
}

/// templates.md "Using an event template": a 7-day template used for a 3-day event
/// (the dialog lets the owner change the end) gives During lines the date start + N
/// but at most the last day, so no task is marked as outside its phase. At full
/// length and for a longer event the dates are the plain start + N. The After line
/// follows the real end, and the template keeps its length and numbers.
#[sqlx::test]
async fn a_template_used_for_shorter_and_longer_events(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let form = EventTemplateForm {
        name: "Trip",
        length: "7",
        tags: &trip,
        pauses: "",
        tasks: "during\t1\tA one\nduring\t2\tB two\nduring\t6\tC six\nduring\t\tD none\nafter\t0\tE after",
    };
    let t = save_event_template(&pool, "", &form, Some(NOW - 5000))
        .await
        .unwrap();
    let templates = || async {
        let all = crate::tasks::template_store::list(&pool).await.unwrap();
        format!("{all:?}")
    };
    let before = templates().await;
    // Name, end, and the due dates of the lines; the start is 2027-01-10.
    let cases = [
        ("Short", "2027-01-12", ["11", "12", "12", "", "13"]),
        ("Full", "2027-01-16", ["11", "12", "16", "", "17"]),
        ("Long", "2027-01-20", ["11", "12", "16", "", "21"]),
    ];
    for (i, (name, end, days)) in (0..).zip(cases) {
        // A tag per event, so each event view lists only its own tasks.
        let (_, tag) = insert_tag(&pool, name).await;
        let form = EventForm {
            name,
            start: "2027-01-10",
            end,
            tags: &tag,
            pauses: "",
        };
        let ev = create_event_from(&pool, &form, Some(&t.id), Some(NOW + 61 * i))
            .await
            .unwrap()
            .id;
        let mut shown = view(&pool, &ev).await.active;
        shown.sort_by(|a, b| a.title.cmp(&b.title));
        let got: Vec<(&str, Option<&str>, Option<&str>)> = shown
            .iter()
            .map(|t| (t.title.as_str(), t.due_date.as_deref(), t.phase.as_deref()))
            .collect();
        let due = days.map(|d| (!d.is_empty()).then(|| format!("2027-01-{d}")));
        let want = [
            ("A one", due[0].as_deref(), Some("during")),
            ("B two", due[1].as_deref(), Some("during")),
            ("C six", due[2].as_deref(), Some("during")),
            ("D none", None, Some("during")),
            ("E after", due[4].as_deref(), Some("after")),
        ];
        assert_eq!(got, want, "{name}");
        for (title, due, phase) in got {
            let phase = Phase::parse(phase.unwrap()).unwrap();
            let want = due.is_none().then_some("No due date");
            assert_eq!(
                marker(phase, due, "2027-01-10", end),
                want,
                "{name} {title}"
            );
        }
    }
    assert_eq!(templates().await, before);
}

/// An After line that would fall past 2100-12-31 fails the whole create with
/// `date_range` and writes nothing (no event, no task, no phase row).
#[sqlx::test]
async fn an_after_line_past_2100_is_date_range(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let form = EventTemplateForm {
        name: "Late",
        length: "1",
        tags: &trip,
        pauses: "",
        tasks: "after\t1\tToo late",
    };
    let t = save_event_template(&pool, "", &form, Some(NOW - 5000))
        .await
        .unwrap();
    let before = dump(&pool).await;
    let form = EventForm {
        name: "Late",
        start: "2100-12-30",
        end: "2100-12-30",
        tags: &trip,
        pauses: "",
    };
    let r = create_event_from(&pool, &form, Some(&t.id), Some(NOW)).await;
    assert_eq!(code(&r), "date_range");
    assert_eq!(dump(&pool).await, before);
}

/// TK007 with phases: an undo snapshot made before phases existed (no `phases`
/// field) still restores the task; malformed entries in a snapshot's phases
/// (bad event id, unknown or `before` word, an unknown event) are skipped, the
/// valid one is restored. (A snapshot is written by the server with one entry
/// per event, so duplicates are not tested.)
#[sqlx::test]
async fn undo_handles_old_and_odd_snapshots(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev = event(&pool, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let (_, old) = tagged(&pool, "old", None, &[trip_id]).await;
    set_phase(&pool, &old, &ev, "during").await.unwrap();
    let token = delete_task(&pool, &old).await.unwrap();
    sqlx::query("UPDATE deleted_tasks SET data = data - 'phases' WHERE token = $1::uuid")
        .bind(&token)
        .execute(&pool)
        .await
        .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert!(rows(&pool).await.is_empty(), "nothing to restore");
    assert_eq!(
        detail_events(&pool, &old).await,
        [(ev.clone(), "before".into())]
    );

    let (_, odd) = tagged(&pool, "odd", None, &[trip_id]).await;
    set_phase(&pool, &odd, &ev, "after").await.unwrap();
    let token = delete_task(&pool, &odd).await.unwrap();
    let phases = serde_json::json!([
        ["zzz", "during"],
        [ev, "DURING"],
        [ev, "before"],
        [UNKNOWN, "during"],
        [ev, "after"]
    ]);
    sqlx::query(
        "UPDATE deleted_tasks SET data = jsonb_set(data, '{phases}', $2) WHERE token = $1::uuid",
    )
    .bind(&token)
    .bind(&phases)
    .execute(&pool)
    .await
    .unwrap();
    undo_delete_task(&pool, &token, None).await.unwrap();
    assert_eq!(rows(&pool).await, [(ev, odd, "after".into())]);
}
