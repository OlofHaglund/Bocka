//! Tests for event phases (EV001 update, `design/events.md` "Phases",
//! abuse case EV001-A7): setting them, creating a task in one,
//! the event view, the detail view, deleting with undo, and templates. HTTP checks
//! (status codes, Origin, session, rendering) are in `http/phases.rs`; backups in
//! `backup/tests/phases.rs`. "Now" is [`NOW`], the zone is UTC.

use super::{
    LIST_LIMIT, NOW, UNKNOWN, add, app,
    app::{
        add_task_tag, create_event, create_event_from, create_in_event, delete_event, delete_task,
        get_detail, list, remove_task_tag, save_event_as_template, save_event_template, set_phase,
        undo_delete_task,
    },
    complete_at, insert_tag, link,
};
use crate::auth::tests::data::{
    add_task, change, count, day, look, tag_handle, tasks, time, world,
};
use crate::clock::MINUTE;
use crate::tasks::book::records::Task;
use crate::{
    storage::file::Storage,
    tasks::{
        api::{TaskEvent, TaskList, TaskView},
        book::create::{InEvent, NewTask},
        error::TaskError,
        events::EventForm,
        phases::{Phase, marker},
        templates::EventTemplateForm,
        views::View,
    },
};

/// The error code of a result, `"ok"` for success.
fn code<T>(r: &Result<T, TaskError>) -> String {
    r.as_ref()
        .map_or_else(|e| e.code().to_owned(), |_| "ok".to_owned())
}

/// Creates an event (no pauses) with a clock a minute after the previous view or
/// event, so the rate never gets in the way; returns its handle.
async fn event(storage: &Storage, name: &str, start: &str, end: &str, tags: &str) -> String {
    let existing = look(storage, |book| book.views.len() + book.events.len()).await as i64;
    let form = EventForm {
        name,
        start,
        end,
        tags,
        pauses: "",
    };
    create_event(storage, &form, Some(NOW - 100_000 + 61 * existing))
        .await
        .unwrap()
        .id
}

/// Inserts an active task with an optional due date and links it to the tags
/// `tags`; returns its handle.
async fn tagged(storage: &Storage, title: &str, due: Option<&str>, tags: &[&str]) -> String {
    let task = add(storage, title, due, None).await;
    for tag in tags {
        link(storage, &task, tag).await;
    }
    task
}

/// Every stored phase row as (event handle, task handle, phase), sorted.
async fn rows(storage: &Storage) -> Vec<(String, String, String)> {
    crate::auth::tests::data::phases(storage).await
}

/// The event view at [`NOW`] in UTC.
async fn view(storage: &Storage, handle: &str) -> TaskList {
    list(storage, View::Event(handle.to_owned()), "UTC", Some(NOW))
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
async fn detail_events(storage: &Storage, task: &str) -> Vec<(String, String)> {
    get_detail(storage, task)
        .await
        .unwrap()
        .events
        .into_iter()
        .map(|TaskEvent { id, phase, .. }| (id, phase))
        .collect()
}

/// Title, due date and phase in the event (none: not stored) of every task made after
/// `after`, by title.
async fn dates_and_phases(
    storage: &Storage,
    event: &str,
    after: i64,
) -> Vec<(String, Option<String>, Option<String>)> {
    let mut rows = Vec::new();
    for (_, task) in tasks(storage).await {
        if task.created_at > after {
            let due = task.due.map(|day| day.to_string());
            let phase = task
                .phases
                .get(event)
                .map(|phase| phase.as_str().to_owned());
            rows.push((task.title, due, phase));
        }
    }
    rows.sort();
    rows
}

/// Creates a task through the create form of an event view: title, due date, tag
/// handles, and the event handle and phase word sent with the form.
async fn create_with(
    storage: &Storage,
    title: &str,
    due: &str,
    tags: &str,
    event: &str,
    phase: &str,
) -> Result<String, TaskError> {
    let new = NewTask {
        title,
        due,
        start: "",
        tags,
        recur: Default::default(),
        remind: "",
    };
    create_in_event(storage, &new, &InEvent { event, phase }, None).await
}

/// EV001-A7 check 1: a new task in an event has phase Before (no row) and is in
/// the Before section; During moves it there (one row); back to Before deletes
/// the row. The detail and the returned task follow.
#[tokio::test]
async fn a_new_task_is_before_and_moves_between_phases() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let id = create_with(&storage, "Pack", "2026-12-09", &trip, &ev, "before")
        .await
        .unwrap();
    let task = id;
    assert!(rows(&storage).await.is_empty(), "before is not stored");
    assert_eq!(
        phase_of(&view(&storage, &ev).await.active, &task),
        Some("before")
    );
    assert_eq!(
        detail_events(&storage, &task).await,
        [(ev.clone(), "before".into())]
    );

    let saved = set_phase(&storage, &task, &ev, "during").await.unwrap();
    assert_eq!(saved.id, task);
    assert_eq!(saved.events.len(), 1);
    assert_eq!(saved.events[0].phase, "during");
    assert_eq!(saved.events[0].name, "Holiday");
    assert_eq!(
        rows(&storage).await,
        [(ev.clone(), task.clone(), "during".into())]
    );
    assert_eq!(
        phase_of(&view(&storage, &ev).await.active, &task),
        Some("during")
    );

    // Setting the same phase again is idempotent: still one row.
    set_phase(&storage, &task, &ev, "during").await.unwrap();
    assert_eq!(rows(&storage).await.len(), 1);
    for phase in ["start_day", "after"] {
        let saved = set_phase(&storage, &task, &ev, phase).await.unwrap();
        assert_eq!(saved.events[0].phase, phase);
        assert_eq!(
            rows(&storage).await,
            [(ev.clone(), task.clone(), phase.into())]
        );
    }

    let saved = set_phase(&storage, &task, &ev, "before").await.unwrap();
    assert_eq!(saved.events[0].phase, "before");
    assert!(
        rows(&storage).await.is_empty(),
        "back to before deletes the row"
    );
    assert_eq!(
        phase_of(&view(&storage, &ev).await.active, &task),
        Some("before")
    );
    // Before again on a task without a row is fine and writes nothing.
    set_phase(&storage, &task, &ev, "before").await.unwrap();
    assert!(rows(&storage).await.is_empty());
}

/// EV001-A7 check 2: the create form with phase After writes the After row; the
/// same call with another event's handle, for a task without the event's tags, an
/// unknown or malformed event, or a bad phase word writes no row and no error
/// (the task itself is created).
#[tokio::test]
async fn create_writes_the_phase_only_for_a_member() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let work = insert_tag(&storage, "Work").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let other = event(&storage, "Conference", "2027-01-10", "2027-01-12", &work).await;
    let id = create_with(&storage, "Unpack", "2026-12-15", &trip, &ev, "after")
        .await
        .unwrap();
    let unpack = id;
    assert_eq!(
        rows(&storage).await,
        [(ev.clone(), unpack.clone(), "after".into())]
    );
    assert_eq!(
        phase_of(&view(&storage, &ev).await.active, &unpack),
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
    let before = rows(&storage).await;
    let mut created = 0;
    for (i, (tags, event, phase)) in cases.into_iter().enumerate() {
        let title = format!("case {i}");
        let r = create_with(&storage, &title, "", tags, event, phase).await;
        assert_eq!(code(&r), "ok", "case {i}");
        created += 1;
        assert_eq!(rows(&storage).await, before, "case {i}: no row");
    }
    let n = count(&storage).await;
    assert_eq!(n, 1 + created);
    // A member of the other event gets its row there.
    let id = create_with(&storage, "Slides", "", &work, &other, "start_day")
        .await
        .unwrap();
    let slides = id;
    assert!(
        rows(&storage)
            .await
            .contains(&(other.clone(), slides, "start_day".into()))
    );
}

/// A create that fails validation writes neither the task nor a phase row.
#[tokio::test]
async fn a_failed_create_writes_no_phase() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let before = world(&storage).await;
    for (title, due) in [("", ""), ("ok", "2026-02-30"), ("ok", "1999-12-31")] {
        let r = create_with(&storage, title, due, &trip, &ev, "after").await;
        assert_ne!(code(&r), "ok", "{title:?} {due:?}");
    }
    assert_eq!(world(&storage).await, before);
}

/// The create form's prefill in an event view: the event handle and the due date
/// per phase (before: the day before the start, start_day and during: the start,
/// after: the day after the end); other views have neither.
#[tokio::test]
async fn prefill_has_the_event_and_a_date_per_phase() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let shown = view(&storage, &ev).await;
    assert_eq!(shown.prefill.event.as_deref(), Some(ev.as_str()));
    let dates = shown.prefill.phase_dates.expect("phase dates");
    assert_eq!(dates.before.as_deref(), Some("2026-12-09"));
    assert_eq!(dates.start_day.as_deref(), Some("2026-12-10"));
    assert_eq!(dates.during.as_deref(), Some("2026-12-10"));
    assert_eq!(dates.after.as_deref(), Some("2026-12-15"));
    assert_eq!(shown.prefill.due_date.as_deref(), Some("2026-12-09"));
    for other in [View::Today, View::All, View::Tag(trip.clone())] {
        let l = list(&storage, other.clone(), "UTC", Some(NOW))
            .await
            .unwrap();
        assert_eq!(l.prefill.event, None, "{other:?}");
        assert_eq!(l.prefill.phase_dates, None, "{other:?}");
    }
    // An unknown event handle is Today: no event prefill.
    let l = list(&storage, View::Event(UNKNOWN.into()), "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!((l.prefill.event, l.prefill.phase_dates), (None, None));
}

/// Date range edges of the prefill: an event from 2000-01-01 to 2100-12-31 has no
/// Before or After date (outside the dates the task model accepts); one day
/// inside on each side gives exactly the first and last accepted dates.
#[tokio::test]
async fn prefill_at_the_edges_of_the_date_range() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let whole = event(&storage, "Whole", "2000-01-01", "2100-12-31", &trip).await;
    let dates = view(&storage, &whole).await.prefill.phase_dates.unwrap();
    assert_eq!(dates.before, None);
    assert_eq!(dates.start_day.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.during.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.after, None);
    let inner = event(&storage, "Inner", "2000-01-02", "2100-12-30", &trip).await;
    let dates = view(&storage, &inner).await.prefill.phase_dates.unwrap();
    assert_eq!(dates.before.as_deref(), Some("2000-01-01"));
    assert_eq!(dates.after.as_deref(), Some("2100-12-31"));
    // The prefilled dates are accepted by create (After on the last day).
    let r = create_with(&storage, "Last", "2100-12-31", &trip, &inner, "after").await;
    assert_eq!(code(&r), "ok");
    let r = create_with(&storage, "First", "2000-01-01", &trip, &inner, "before").await;
    assert_eq!(code(&r), "ok");
}

/// EV001-A7 check 5: unknown or malformed task (`task_gone`), event
/// (`event_gone`), a task not in the event (`event_not_member`), and `DURING`,
/// empty, `1` or long values (`event_phase`): nothing written. The phase word is
/// checked first, then the task, then the event, then membership.
#[tokio::test]
async fn set_phase_refusals_write_nothing() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let work_id = insert_tag(&storage, "Work").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let member = tagged(&storage, "member", None, &[&trip]).await;
    let outsider = tagged(&storage, "outsider", None, &[&work_id]).await;
    let bare = tagged(&storage, "bare", None, &[]).await;
    set_phase(&storage, &member, &ev, "after").await.unwrap();
    let before = world(&storage).await;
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
        let r = set_phase(&storage, task, event, phase).await;
        assert_eq!(
            code(&r),
            want,
            "{} {} {}",
            &task[..task.len().min(40)],
            &event[..event.len().min(40)],
            &phase[..phase.len().min(20)]
        );
        assert_eq!(world(&storage).await, before);
    }
    // Mixed-case handles name the same records (handles are case-insensitive).
    let saved = set_phase(
        &storage,
        &member.to_uppercase(),
        &ev.to_uppercase(),
        "during",
    )
    .await
    .unwrap();
    assert_eq!(saved.id, member);
    assert_eq!(rows(&storage).await, [(ev, member, "during".into())]);
}

/// The task need not be active: a completed task's phase can be set, and it is
/// not in the active list (the completed area carries no phase).
#[tokio::test]
async fn a_completed_task_can_get_a_phase() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let task = tagged(&storage, "done", Some("2026-12-11"), &[&trip]).await;
    complete_at(&storage, &task, "2026-11-08 11:00+00").await;
    let saved = set_phase(&storage, &task, &ev, "during").await.unwrap();
    assert!(saved.completed);
    assert_eq!(rows(&storage).await.len(), 1);
    let shown = view(&storage, &ev).await;
    assert!(shown.active.iter().all(|t| t.id != task));
    let done = shown
        .completed
        .iter()
        .find(|t| t.id == task)
        .expect("completed today");
    assert_eq!(done.phase, None);
}

/// Other views never carry a phase; in an event view every active task does.
#[tokio::test]
async fn only_the_event_view_carries_phases() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let a = tagged(&storage, "a", Some("2026-11-08"), &[&trip]).await;
    let b = tagged(&storage, "b", None, &[&trip]).await;
    set_phase(&storage, &a, &ev, "during").await.unwrap();
    for other in [View::Today, View::All, View::Tag(trip.clone())] {
        let l = list(&storage, other.clone(), "UTC", Some(NOW))
            .await
            .unwrap();
        assert!(l.active.iter().all(|t| t.phase.is_none()), "{other:?}");
    }
    let shown = view(&storage, &ev).await;
    assert_eq!(phase_of(&shown.active, &a), Some("during"));
    assert_eq!(phase_of(&shown.active, &b), Some("before"));
}

/// EV001-A7 check 4: a task in two events has an independent phase in each; the
/// detail lists one entry per event (oldest first) with its phase.
#[tokio::test]
async fn two_events_have_independent_phases() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let work = insert_tag(&storage, "Work").await;
    let first = event(&storage, "First", "2026-12-10", "2026-12-14", &trip).await;
    let second = event(&storage, "Second", "2027-01-10", "2027-01-12", &work).await;
    let task = tagged(&storage, "both", Some("2026-12-12"), &[&trip, &work]).await;
    set_phase(&storage, &task, &first, "during").await.unwrap();
    let saved = set_phase(&storage, &task, &second, "after").await.unwrap();
    let names: Vec<(&str, &str)> = saved
        .events
        .iter()
        .map(|e| (e.name.as_str(), e.phase.as_str()))
        .collect();
    assert_eq!(names, [("First", "during"), ("Second", "after")]);
    assert_eq!(
        phase_of(&view(&storage, &first).await.active, &task),
        Some("during")
    );
    assert_eq!(
        phase_of(&view(&storage, &second).await.active, &task),
        Some("after")
    );
    set_phase(&storage, &task, &first, "before").await.unwrap();
    assert_eq!(
        detail_events(&storage, &task).await,
        [
            (first.clone(), "before".into()),
            (second.clone(), "after".into())
        ]
    );
    assert_eq!(rows(&storage).await, [(second, task, "after".into())]);
}

/// A task that is in an event through two of its tags is listed once and has one
/// phase there; the detail lists the event once.
#[tokio::test]
async fn two_tags_of_one_event_give_one_entry() {
    let storage = Storage::in_memory();
    let a = insert_tag(&storage, "A").await;
    let b = insert_tag(&storage, "B").await;
    let ev = event(
        &storage,
        "Both",
        "2026-12-10",
        "2026-12-14",
        &format!("{a} {b}"),
    )
    .await;
    let task = tagged(&storage, "t", None, &[&a, &b]).await;
    let saved = set_phase(&storage, &task, &ev, "after").await.unwrap();
    assert_eq!(saved.events.len(), 1);
    let shown = view(&storage, &ev).await;
    assert_eq!(shown.active.iter().filter(|t| t.id == task).count(), 1);
}

/// TA003: a task with only a sub tag of an event tag is part of the event: its
/// phase can be set and created; a look-alike prefix (`Tripx`, `Trip_`) is not.
#[tokio::test]
async fn sub_tags_make_a_task_part_of_the_event() {
    let storage = Storage::in_memory();
    let sub = add(&storage, "sub", None, None).await;
    add_task_tag(&storage, &sub, "Trip/Day1", None)
        .await
        .unwrap();
    let deep = add(&storage, "deep", None, None).await;
    add_task_tag(&storage, &deep, "Trip/Day1/Morning", None)
        .await
        .unwrap();
    let near = add(&storage, "near", None, None).await;
    add_task_tag(&storage, &near, "Tripx", None).await.unwrap();
    add_task_tag(&storage, &near, "Trip_", None).await.unwrap();
    let trip = tag_handle(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    set_phase(&storage, &sub, &ev, "during").await.unwrap();
    set_phase(&storage, &deep, &ev, "after").await.unwrap();
    assert_eq!(
        code(&set_phase(&storage, &near, &ev, "during").await),
        "event_not_member"
    );
    assert_eq!(
        detail_events(&storage, &sub).await,
        [(ev.clone(), "during".into())]
    );
    assert!(detail_events(&storage, &near).await.is_empty());
    let shown = view(&storage, &ev).await;
    assert_eq!(phase_of(&shown.active, &sub), Some("during"));
    assert_eq!(phase_of(&shown.active, &deep), Some("after"));
    // The create form: a sub tag in the title makes the new task a member.
    let id = create_with(&storage, "Swim #Trip/Day2", "", "", &ev, "during")
        .await
        .unwrap();
    let swim = id;
    assert!(
        rows(&storage)
            .await
            .contains(&(ev.clone(), swim, "during".into()))
    );
    // An event of a sub tag does not include the parent's other tasks.
    let day1 = tag_handle(&storage, "Trip/Day1").await;
    let narrow = event(&storage, "Day one", "2026-12-10", "2026-12-10", &day1).await;
    let id = create_with(&storage, "Plain trip #Trip", "", "", &narrow, "after")
        .await
        .unwrap();
    let plain = id;
    assert!(rows(&storage).await.iter().all(|r| r.1 != plain));
    assert_eq!(
        code(&set_phase(&storage, &plain, &narrow, "after").await),
        "event_not_member"
    );
}

/// events.md: a row whose task lost the event's tag is kept but has no effect
/// (no detail entry, not listed); it comes back into effect with the tag.
#[tokio::test]
async fn a_removed_tag_keeps_the_row_without_effect() {
    let storage = Storage::in_memory();
    let task = add(&storage, "t", None, None).await;
    add_task_tag(&storage, &task, "Trip", None).await.unwrap();
    add_task_tag(&storage, &task, "Keep", None).await.unwrap();
    let trip = tag_handle(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    set_phase(&storage, &task, &ev, "after").await.unwrap();
    remove_task_tag(&storage, &task, &trip).await.unwrap();
    assert!(detail_events(&storage, &task).await.is_empty());
    assert!(
        view(&storage, &ev)
            .await
            .active
            .iter()
            .all(|t| t.id != task)
    );
    assert_eq!(rows(&storage).await.len(), 1, "row kept");
    assert_eq!(
        code(&set_phase(&storage, &task, &ev, "during").await),
        "event_not_member"
    );
    assert_eq!(
        rows(&storage).await[0].2,
        "after",
        "unchanged by the refusal"
    );
    add_task_tag(&storage, &task, "Trip", None).await.unwrap();
    assert_eq!(detail_events(&storage, &task).await, [(ev, "after".into())]);
}

/// EV001-A7 check 6: deleting the event removes its rows (only its rows);
/// deleting a task removes its rows; undoing the deletion restores them, except
/// for events deleted in between.
#[tokio::test]
async fn deletes_cascade_and_undo_restores() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let work = insert_tag(&storage, "Work").await;
    let first = event(&storage, "First", "2026-12-10", "2026-12-14", &trip).await;
    let second = event(&storage, "Second", "2027-01-10", "2027-01-12", &work).await;
    let a = tagged(&storage, "a", None, &[&trip, &work]).await;
    let b = tagged(&storage, "b", None, &[&trip]).await;
    set_phase(&storage, &a, &first, "during").await.unwrap();
    set_phase(&storage, &a, &second, "after").await.unwrap();
    set_phase(&storage, &b, &first, "start_day").await.unwrap();

    // Delete task a: its two rows go, b's stays.
    let token = delete_task(&storage, &a).await.unwrap();
    assert_eq!(
        rows(&storage).await,
        [(first.clone(), b.clone(), "start_day".into())]
    );
    // Undo: both rows come back.
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(
        detail_events(&storage, &a).await,
        [
            (first.clone(), "during".into()),
            (second.clone(), "after".into())
        ]
    );
    assert_eq!(rows(&storage).await.len(), 3);

    // Delete a again, then the second event, then undo: only the first's row.
    let token = delete_task(&storage, &a).await.unwrap();
    delete_event(&storage, &second).await.unwrap();
    undo_delete_task(&storage, &token, None).await.unwrap();
    let mut want = vec![
        (first.clone(), a.clone(), "during".to_owned()),
        (first.clone(), b.clone(), "start_day".to_owned()),
    ];
    want.sort();
    assert_eq!(rows(&storage).await, want);

    // Deleting the first event removes its rows; the tasks stay.
    delete_event(&storage, &first).await.unwrap();
    assert!(rows(&storage).await.is_empty());
    let n = count(&storage).await;
    assert_eq!(n, 2);
}

/// The 500-row cap applies to the whole event view, not per phase: 501 tasks in
/// four phases list 500, newest first, each with its phase.
#[tokio::test]
async fn the_cap_applies_to_the_whole_event_view() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    super::seed(&storage, LIST_LIMIT as i64 + 1, "seeded").await;
    // Every phase gets some tasks.
    let event = ev.clone();
    change(&storage, move |book| {
        let ids: Vec<String> = book.tasks.iter().map(|(id, _)| id.to_owned()).collect();
        for (i, id) in ids.iter().enumerate() {
            let task = book.tasks.get_mut(id).unwrap();
            task.tags = vec![trip.clone()];
            // Before is the phase of a task without one.
            let phase = [
                None,
                Some(Phase::StartDay),
                Some(Phase::During),
                Some(Phase::After),
            ];
            if let Some(phase) = phase[i % 4] {
                task.phases = [(event.clone(), phase)].into();
            }
        }
    })
    .await;
    let shown = view(&storage, &ev).await;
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
#[tokio::test]
async fn template_lines_give_dates_and_phases() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let form = EventTemplateForm {
        name: "Vacation",
        length: "7",
        tags: &trip,
        pauses: "",
        tasks: "during\t2\tSwim\nstart_day\t0\tArrive\nafter\t0\tUnpack\nbefore\t3\tPack\nstart_day\t\tSouvenirs\nduring\t6\tLast day",
    };
    let t = save_event_template(&storage, "", &form, Some(NOW - 5000))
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
    let ev = create_event_from(&storage, &form, Some(&t.id), Some(NOW))
        .await
        .unwrap()
        .id;
    let got = dates_and_phases(&storage, &ev, 0).await;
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
    let shown = view(&storage, &ev).await;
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
#[tokio::test]
async fn during_beyond_the_length_is_template_offset() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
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
        let r = save_event_template(&storage, "", &form, Some(NOW)).await;
        assert_eq!(code(&r), "template_offset", "{tasks:?}");
    }
    let n = look(&storage, |book| book.event_templates.len()).await;
    assert_eq!(n, 0);
    let mut form = mk("during\t2\tLast", "3");
    form.tags = &trip;
    assert_eq!(
        code(&save_event_template(&storage, "", &form, Some(NOW)).await),
        "ok"
    );
    // Unknown phase words are `event_phase`, nothing saved.
    let mut form = mk("DURING\t1\tSwim", "3");
    form.name = "Other";
    form.tags = &trip;
    assert_eq!(
        code(&save_event_template(&storage, "", &form, Some(NOW + 61)).await),
        "event_phase"
    );
}

/// EV001-A7 check 7: "Save as template" keeps each task's phase and computes the
/// days for it; a due date that does not fit the phase (or none) gives a line
/// with no date but keeps the phase. Using the saved template again reproduces
/// the dates and phases.
#[tokio::test]
async fn save_as_template_keeps_phases_and_offsets() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-20", "2026-12-26", &trip).await;
    let mk = |title: &'static str, due: Option<&'static str>, k: i64| {
        let (storage, trip) = (storage.clone(), trip.clone());
        async move {
            let task = Task {
                title: title.into(),
                due: due.map(day),
                tags: vec![trip],
                created_at: time("2026-01-01 00:00Z") + k * MINUTE,
                ..Task::default()
            };
            add_task(&storage, task).await
        }
    };
    let pack = mk("Pack", Some("2026-12-17"), 1).await;
    let arrive = mk("Arrive", Some("2026-12-20"), 2).await;
    let swim = mk("Swim", Some("2026-12-22"), 3).await;
    let unpack = mk("Unpack", Some("2026-12-27"), 4).await;
    let review = mk("Review", Some("2027-01-06"), 5).await;
    let misfit = mk("Misfit", Some("2026-12-01"), 6).await;
    let undated = mk("Undated", None, 7).await;
    set_phase(&storage, &arrive, &ev, "start_day")
        .await
        .unwrap();
    set_phase(&storage, &swim, &ev, "during").await.unwrap();
    set_phase(&storage, &unpack, &ev, "after").await.unwrap();
    set_phase(&storage, &review, &ev, "after").await.unwrap();
    set_phase(&storage, &misfit, &ev, "during").await.unwrap();
    set_phase(&storage, &undated, &ev, "after").await.unwrap();
    let _ = pack;
    let saved = save_event_as_template(&storage, &ev, Some(NOW + 1))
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
    let again = create_event_from(&storage, &form, Some(&saved.id), Some(NOW + 200))
        .await
        .unwrap()
        .id;
    let got = dates_and_phases(&storage, &again, time("2026-06-01 00:00Z")).await;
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
#[tokio::test]
async fn save_as_template_caps_after_days() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Year", "2026-12-01", "2027-11-30", &trip).await;
    let late = tagged(&storage, "late", Some("2029-01-01"), &[&trip]).await;
    let mid = tagged(&storage, "mid", Some("2027-06-01"), &[&trip]).await;
    let early = tagged(&storage, "early", Some("2020-01-01"), &[&trip]).await;
    set_phase(&storage, &late, &ev, "after").await.unwrap();
    set_phase(&storage, &mid, &ev, "during").await.unwrap();
    let _ = early;
    let saved = save_event_as_template(&storage, &ev, Some(NOW + 1)).await;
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
#[tokio::test]
async fn a_template_used_for_shorter_and_longer_events() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let form = EventTemplateForm {
        name: "Trip",
        length: "7",
        tags: &trip,
        pauses: "",
        tasks: "during\t1\tA one\nduring\t2\tB two\nduring\t6\tC six\nduring\t\tD none\nafter\t0\tE after",
    };
    let t = save_event_template(&storage, "", &form, Some(NOW - 5000))
        .await
        .unwrap();
    let templates = || async {
        let all = app::templates(&storage).await.unwrap();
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
        let tag = insert_tag(&storage, name).await;
        let form = EventForm {
            name,
            start: "2027-01-10",
            end,
            tags: &tag,
            pauses: "",
        };
        let ev = create_event_from(&storage, &form, Some(&t.id), Some(NOW + 61 * i))
            .await
            .unwrap()
            .id;
        let mut shown = view(&storage, &ev).await.active;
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
#[tokio::test]
async fn an_after_line_past_2100_is_date_range() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let form = EventTemplateForm {
        name: "Late",
        length: "1",
        tags: &trip,
        pauses: "",
        tasks: "after\t1\tToo late",
    };
    let t = save_event_template(&storage, "", &form, Some(NOW - 5000))
        .await
        .unwrap();
    let before = world(&storage).await;
    let form = EventForm {
        name: "Late",
        start: "2100-12-30",
        end: "2100-12-30",
        tags: &trip,
        pauses: "",
    };
    let r = create_event_from(&storage, &form, Some(&t.id), Some(NOW)).await;
    assert_eq!(code(&r), "date_range");
    assert_eq!(world(&storage).await, before);
}

/// TK007 with phases: a deleted task without phases comes back without; the phase in an
/// event that does not exist is left out, the valid one is restored.
#[tokio::test]
async fn undo_handles_old_and_odd_snapshots() {
    let storage = Storage::in_memory();
    let trip = insert_tag(&storage, "Trip").await;
    let ev = event(&storage, "Holiday", "2026-12-10", "2026-12-14", &trip).await;
    let old = tagged(&storage, "old", None, &[&trip]).await;
    set_phase(&storage, &old, &ev, "during").await.unwrap();
    let token = delete_task(&storage, &old).await.unwrap();
    let id = token.clone();
    let given = change(&storage, move |book| {
        std::mem::take(&mut book.deleted_tasks.get_mut(&id).unwrap().tasks[0].1.phases)
    });
    assert_eq!(given.await.len(), 1);
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert!(rows(&storage).await.is_empty(), "nothing to restore");
    assert_eq!(
        detail_events(&storage, &old).await,
        [(ev.clone(), "before".into())]
    );

    let odd = tagged(&storage, "odd", None, &[&trip]).await;
    set_phase(&storage, &odd, &ev, "after").await.unwrap();
    let token = delete_task(&storage, &odd).await.unwrap();
    let given = [
        (UNKNOWN.to_owned(), Phase::During),
        (ev.clone(), Phase::After),
    ];
    let id = token.clone();
    change(&storage, move |book| {
        book.deleted_tasks.get_mut(&id).unwrap().tasks[0].1.phases = given.into();
    })
    .await;
    undo_delete_task(&storage, &token, None).await.unwrap();
    assert_eq!(rows(&storage).await, [(ev, odd, "after".into())]);
}
