//! Database tests for repeating tasks in an event view (EV006, `design/events.md`
//! "Repeating tasks in an event view"): a repeating task checked after the event
//! was created whose next date is after its phase leaves the event's active list
//! (and only that list), against `service::set_completed`, `delay::delay_task`,
//! `edit::update_dates`, `phase_store::set_phase` and `list::list`. Every near miss
//! of abuse case EV006-A1 keeps the task, EV006-A2 (other views and events) and
//! EV006-A3 (uncheck brings it back) are checked here too. HTTP rendering is in
//! `http/repeat_in_event.rs`.
//!
//! "Now" is [`NOW`], Sunday 2026-11-08 12:00 UTC; the zone is UTC. The events are
//! created a day before [`NOW`] unless a test says otherwise, so a check at
//! [`NOW`] is after their creation.

use sqlx::PgPool;

use super::{LIST_LIMIT, NOW, add, handle_of, insert_tag, link};
use crate::tasks::{
    api::{TaskList, TaskView},
    delay::delay_task,
    edit::update_dates,
    event_store::create_event,
    events::EventForm,
    list::list,
    phase_store::set_phase,
    phases::{Phase, marker},
    recurrence::RecurFields,
    service::{Check, NewTask, create, set_completed, set_completed_with},
    views::View,
};

/// A day before [`NOW`]: the default creation time of the events.
const CREATED: i64 = NOW - 86_400;

/// Every `n` days (`interval`): the next date after a check at [`NOW`] of a task
/// due on or after today is the due date + `n`.
fn every(n: &'static str) -> RecurFields<'static> {
    RecurFields {
        recur: "interval",
        n,
        unit: "day",
        weekday: "",
        month: "",
        day: "",
        until: "",
    }
}

/// Weekly on Mondays.
fn weekly_monday() -> RecurFields<'static> {
    RecurFields {
        recur: "weekly",
        n: "",
        unit: "",
        weekday: "1",
        month: "",
        day: "",
        until: "",
    }
}

/// Creates an event with the tag handles `tags` and the creation time `created`
/// (also the rate clock; callers space them a minute apart). Returns its handle.
async fn event_at(
    pool: &PgPool,
    name: &str,
    start: &str,
    end: &str,
    tags: &str,
    created: i64,
) -> String {
    let form = EventForm {
        name,
        start,
        end,
        tags,
        pauses: "",
    };
    create_event(pool, &form, Some(created)).await.unwrap().id
}

/// [`event_at`] at [`CREATED`].
async fn event(pool: &PgPool, name: &str, start: &str, end: &str, tags: &str) -> String {
    event_at(pool, name, start, end, tags, CREATED).await
}

/// Creates a repeating task with the rule `recur`, due on `due`, with the tag
/// handles `tags`. Returns its handle.
async fn repeating(
    pool: &PgPool,
    title: &str,
    due: &str,
    recur: RecurFields<'static>,
    tags: &str,
) -> String {
    let new = NewTask {
        title,
        due,
        start: "",
        tags,
        recur,
        remind: "",
    };
    let id = create(pool, &new, Some(NOW - 7_200)).await.unwrap();
    handle_of(pool, id).await
}

/// Inserts a task without a rule, due on `due`, linked to the tag `tag_id`.
async fn plain(pool: &PgPool, title: &str, due: Option<&str>, tag_id: i64) -> String {
    let (id, handle) = add(pool, title, due, None).await;
    link(pool, id, tag_id).await;
    handle
}

/// Checks the task at `now`, the row showing `shown`.
async fn check_at(pool: &PgPool, task: &str, shown: &str, now: i64) {
    set_completed(pool, task, true, shown, "UTC", Some(now))
        .await
        .unwrap();
}

/// Checks the task at [`NOW`], the row showing `shown`.
async fn check(pool: &PgPool, task: &str, shown: &str) {
    check_at(pool, task, shown, NOW).await;
}

/// Unchecks the task at [`NOW`].
async fn uncheck(pool: &PgPool, task: &str) {
    set_completed(pool, task, false, "", "UTC", Some(NOW))
        .await
        .unwrap();
}

/// The stored due date of a task.
async fn due_of(pool: &PgPool, task: &str) -> Option<String> {
    sqlx::query_scalar("SELECT due_date::text FROM tasks WHERE public_id = $1::uuid")
        .bind(task)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// A view at `now` in UTC.
async fn view_at(pool: &PgPool, view: View, now: i64) -> TaskList {
    list(pool, view, "UTC", Some(now)).await.unwrap()
}

/// The event view at [`NOW`].
async fn ev(pool: &PgPool, handle: &str) -> TaskList {
    view_at(pool, View::Event(handle.to_owned()), NOW).await
}

/// Whether the task is among the active tasks (top level or as a subtask).
fn listed(tasks: &[TaskView], handle: &str) -> bool {
    tasks
        .iter()
        .any(|t| t.id == handle || t.subtasks.iter().any(|s| s.id == handle))
}

/// The listed active task with this handle (top level).
fn row<'a>(tasks: &'a [TaskView], handle: &str) -> &'a TaskView {
    tasks
        .iter()
        .find(|t| t.id == handle)
        .unwrap_or_else(|| panic!("task {handle} not listed"))
}

/// The marker the event view shows for an active task of the event `list`.
fn marker_of(list: &TaskList, handle: &str) -> Option<&'static str> {
    let task = row(&list.active, handle);
    let event = list.event.as_ref().expect("an event view");
    let phase = task.phase.as_deref().and_then(Phase::parse).unwrap();
    marker(
        phase,
        task.due_date.as_deref(),
        &event.start_date,
        &event.end_date,
    )
}

/// EV006 check 1: a weekly task in Before, due the day before the start, checked
/// in the event view moves on a week: it is no longer among the active tasks, and
/// it is listed under the tasks completed today with the date it had.
#[sqlx::test]
async fn a_weekly_task_checked_before_the_event_leaves_the_active_list(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    let water = repeating(&pool, "Water", "2026-11-09", weekly_monday(), &trip).await;
    let before = ev(&pool, &ev_h).await;
    assert!(listed(&before.active, &water));
    assert_eq!(row(&before.active, &water).phase.as_deref(), Some("before"));
    assert_eq!(marker_of(&before, &water), None);

    check(&pool, &water, "2026-11-09").await;
    assert_eq!(due_of(&pool, &water).await.as_deref(), Some("2026-11-16"));
    let after = ev(&pool, &ev_h).await;
    assert!(!listed(&after.active, &water), "{:?}", after.active);
    let done: Vec<_> = after.completed.iter().filter(|t| t.id == water).collect();
    assert_eq!(done.len(), 1, "{:?}", after.completed);
    assert_eq!(done[0].due_date.as_deref(), Some("2026-11-09"));
}

/// EV006 check 2: a daily task in During checked on the first day moves to the
/// second day, still in the event: it stays, without the marker.
#[sqlx::test]
async fn a_daily_task_during_the_event_stays(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-08", "2026-11-12", &trip).await;
    let feed = repeating(&pool, "Feed", "2026-11-08", every("1"), &trip).await;
    set_phase(&pool, &feed, &ev_h, "during").await.unwrap();
    check(&pool, &feed, "2026-11-08").await;
    assert_eq!(due_of(&pool, &feed).await.as_deref(), Some("2026-11-09"));
    let list = ev(&pool, &ev_h).await;
    assert_eq!(row(&list.active, &feed).phase.as_deref(), Some("during"));
    assert_eq!(marker_of(&list, &feed), None);
    // Also on the last day of the event.
    for (shown, now_day) in [("2026-11-09", 1), ("2026-11-10", 2), ("2026-11-11", 3)] {
        check_at(&pool, &feed, shown, NOW + now_day * 86_400).await;
    }
    assert_eq!(due_of(&pool, &feed).await.as_deref(), Some("2026-11-12"));
    let list = view_at(&pool, View::Event(ev_h.clone()), NOW + 3 * 86_400).await;
    assert!(listed(&list.active, &feed));
    assert_eq!(marker_of(&list, &feed), None);
    // The check on the last day takes it past the end: then it leaves.
    check_at(&pool, &feed, "2026-11-12", NOW + 4 * 86_400).await;
    let list = view_at(&pool, View::Event(ev_h.clone()), NOW + 4 * 86_400).await;
    assert!(!listed(&list.active, &feed));
}

/// EV006 rule at the phase boundaries: Before leaves after start − 1, On the start
/// day after the start, During after the end; a next date exactly on the last day
/// of the phase stays, without the marker.
#[sqlx::test]
async fn the_rule_at_the_end_of_each_phase(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    // Start 2026-11-20, end 2026-11-25. Every 7 days: next = due + 7.
    let ev_h = event(&pool, "Holiday", "2026-11-20", "2026-11-25", &trip).await;
    let cases = [
        // (title, due, phase, stays)
        ("Before last day", "2026-11-12", "before", true), // → 11-19
        ("Before past", "2026-11-13", "before", false),    // → 11-20
        ("Start day on", "2026-11-13", "start_day", true), // → 11-20
        ("Start day past", "2026-11-14", "start_day", false), // → 11-21
        ("During last day", "2026-11-18", "during", true), // → 11-25
        ("During past", "2026-11-19", "during", false),    // → 11-26
    ];
    let mut handles = Vec::new();
    for (title, due, phase, _) in cases {
        let h = repeating(&pool, title, due, every("7"), &trip).await;
        set_phase(&pool, &h, &ev_h, phase).await.unwrap();
        check(&pool, &h, due).await;
        handles.push(h);
    }
    let list = ev(&pool, &ev_h).await;
    for ((title, _, _, stays), h) in cases.iter().zip(&handles) {
        assert_eq!(listed(&list.active, h), *stays, "{title}");
        if *stays {
            assert_eq!(marker_of(&list, h), None, "{title}");
        }
        assert!(
            list.completed.iter().any(|t| t.id == *h),
            "{title} done today"
        );
    }
}

/// EV006 check 3 (EV006-A1): not hidden, each with its marker: a repeating task
/// never checked whose due date is after its phase; one last checked before the
/// event was created; a task without a repeat, and one whose rule has ended, due
/// after its phase; a checked repeating task whose due date is before its phase;
/// and any task in After, checked or not.
#[sqlx::test]
async fn near_misses_stay_with_their_marker(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    // A check at NOW, then the event is created an hour later.
    let early = repeating(
        &pool,
        "Checked earlier",
        "2026-11-23",
        weekly_monday(),
        &trip,
    )
    .await;
    check(&pool, &early, "2026-11-23").await;
    let ev_h = event_at(
        &pool,
        "Holiday",
        "2026-11-20",
        "2026-11-25",
        &trip,
        NOW + 3_600,
    )
    .await;
    let late = |list: &TaskList, h: &str| {
        assert!(listed(&list.active, h), "{h} must stay");
        marker_of(list, h)
    };
    // `early` is due 11-30 now, after its phase (Before ends 11-19).
    assert_eq!(due_of(&pool, &early).await.as_deref(), Some("2026-11-30"));

    let never = repeating(&pool, "Never checked", "2026-11-30", weekly_monday(), &trip).await;
    let no_rule = plain(&pool, "No rule", Some("2026-11-30"), trip_id).await;
    let ended = repeating(&pool, "Ended rule", "2026-11-30", weekly_monday(), &trip).await;
    sqlx::query(
        "UPDATE task_recurrence SET active = false
          WHERE task_id = (SELECT id FROM tasks WHERE public_id = $1::uuid)",
    )
    .bind(&ended)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tasks SET last_completed_at = to_timestamp($2::float8)
          WHERE public_id = $1::uuid",
    )
    .bind(&ended)
    .bind((NOW + 7_200) as f64)
    .execute(&pool)
    .await
    .unwrap();
    // Checked after the event was created, due before its phase (During from 11-20).
    let too_early = repeating(&pool, "Before its phase", "2026-11-09", every("3"), &trip).await;
    set_phase(&pool, &too_early, &ev_h, "during").await.unwrap();
    check_at(&pool, &too_early, "2026-11-09", NOW + 7_200).await;
    assert_eq!(
        due_of(&pool, &too_early).await.as_deref(),
        Some("2026-11-12")
    );
    // After: never hidden, also when checked far past the end.
    let after = repeating(&pool, "After", "2026-11-27", every("30"), &trip).await;
    set_phase(&pool, &after, &ev_h, "after").await.unwrap();
    check_at(&pool, &after, "2026-11-27", NOW + 7_200).await;
    let after_early = repeating(&pool, "After early", "2026-11-10", every("2"), &trip).await;
    set_phase(&pool, &after_early, &ev_h, "after")
        .await
        .unwrap();
    check_at(&pool, &after_early, "2026-11-10", NOW + 7_200).await;

    let list = ev(&pool, &ev_h).await;
    let outside = Some("Due date outside this phase");
    assert_eq!(late(&list, &early), outside, "checked before the event");
    assert_eq!(late(&list, &never), outside, "never checked");
    assert_eq!(late(&list, &no_rule), outside, "no rule");
    assert_eq!(late(&list, &ended), outside, "ended rule");
    assert_eq!(late(&list, &too_early), outside, "due before its phase");
    assert_eq!(late(&list, &after), None, "after, due 12-27");
    assert_eq!(
        late(&list, &after_early),
        outside,
        "after, due before the end"
    );
    // No due date, checked: a task that is completed is not active; a task that
    // has no due date and no rule just stays.
    let undated = plain(&pool, "No due date", None, trip_id).await;
    let list = ev(&pool, &ev_h).await;
    assert_eq!(late(&list, &undated), Some("No due date"));
}

/// EV006 check 4 (EV006-A1): a repeating task whose due date is after its phase
/// because the owner moved it (dates edit) or delayed it, and that was not checked
/// since the event was created, is shown with the marker.
#[sqlx::test]
async fn moved_or_delayed_tasks_stay_with_the_marker(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    let moved = repeating(&pool, "Moved", "2026-11-09", weekly_monday(), &trip).await;
    let delayed = repeating(&pool, "Delayed", "2026-11-09", weekly_monday(), &trip).await;
    let tomorrow = repeating(
        &pool,
        "Delayed two days",
        "2026-11-09",
        weekly_monday(),
        &trip,
    )
    .await;
    // A check long before the event existed does not count either.
    sqlx::query(
        "UPDATE tasks SET last_completed_at = to_timestamp($1::float8) - interval '2 days'",
    )
    .bind(CREATED as f64)
    .execute(&pool)
    .await
    .unwrap();
    update_dates(&pool, &moved, "2026-11-23", "", &weekly_monday(), "")
        .await
        .unwrap();
    delay_task(&pool, &delayed, "2026-11-30", "UTC", Some(NOW))
        .await
        .unwrap();
    // Delayed to a date just after the phase (Before ends 11-09).
    delay_task(&pool, &tomorrow, "2026-11-11", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(due_of(&pool, &moved).await.as_deref(), Some("2026-11-23"));
    assert_eq!(due_of(&pool, &delayed).await.as_deref(), Some("2026-11-30"));
    assert_eq!(
        due_of(&pool, &tomorrow).await.as_deref(),
        Some("2026-11-11")
    );
    let list = ev(&pool, &ev_h).await;
    for h in [&moved, &delayed, &tomorrow] {
        assert!(listed(&list.active, h), "{h}");
        assert_eq!(marker_of(&list, h), Some("Due date outside this phase"));
    }
}

/// EV006 check 5 (EV006-A3): unchecking (the row in the completed area, or Undo,
/// which unchecks) brings the task back in its phase with its old date; a second
/// check hides it again.
#[sqlx::test]
async fn unchecking_brings_the_task_back(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    let water = repeating(&pool, "Water", "2026-11-09", weekly_monday(), &trip).await;
    let feed = repeating(&pool, "Feed", "2026-11-10", every("7"), &trip).await;
    set_phase(&pool, &feed, &ev_h, "start_day").await.unwrap();
    check(&pool, &water, "2026-11-09").await;
    check(&pool, &feed, "2026-11-10").await;
    let list = ev(&pool, &ev_h).await;
    assert!(!listed(&list.active, &water) && !listed(&list.active, &feed));

    uncheck(&pool, &water).await;
    uncheck(&pool, &feed).await;
    let list = ev(&pool, &ev_h).await;
    assert_eq!(row(&list.active, &water).phase.as_deref(), Some("before"));
    assert_eq!(
        row(&list.active, &water).due_date.as_deref(),
        Some("2026-11-09")
    );
    assert_eq!(row(&list.active, &feed).phase.as_deref(), Some("start_day"));
    assert_eq!(marker_of(&list, &water), None);
    assert_eq!(marker_of(&list, &feed), None);
    assert!(list.completed.is_empty(), "{:?}", list.completed);

    check(&pool, &water, "2026-11-09").await;
    assert!(!listed(&ev(&pool, &ev_h).await.active, &water));
}

/// EV006 check 6 (EV006-A2): the hidden task is still in All, in Today when it is
/// due, in its tags' views (also a sub tag's parent), and in another event where
/// its date fits; nothing is written for the rule.
#[sqlx::test]
async fn the_hidden_task_is_everywhere_else(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let (_, home) = insert_tag(&pool, "home").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    let other = event_at(
        &pool,
        "Week",
        "2026-11-14",
        "2026-11-20",
        &home,
        CREATED + 61,
    )
    .await;
    let both = format!("{trip} {home}");
    let water = repeating(&pool, "Water", "2026-11-09", weekly_monday(), &both).await;
    set_phase(&pool, &water, &other, "during").await.unwrap();
    let rows_before: i64 = sqlx::query_scalar("SELECT count(*) FROM event_task_phases")
        .fetch_one(&pool)
        .await
        .unwrap();
    check(&pool, &water, "2026-11-09").await;
    assert!(!listed(&ev(&pool, &ev_h).await.active, &water));

    let all = view_at(&pool, View::All, NOW).await;
    assert!(listed(&all.active, &water), "All");
    let trip_view = view_at(&pool, View::Tag(trip.clone()), NOW).await;
    assert!(listed(&trip_view.active, &water), "tag view");
    let home_view = view_at(&pool, View::Tag(home.clone()), NOW).await;
    assert!(listed(&home_view.active, &water), "other tag view");
    // In the other event the new date (11-16) is During: shown, no marker.
    let other_list = ev(&pool, &other).await;
    assert!(listed(&other_list.active, &water), "other event");
    assert_eq!(marker_of(&other_list, &water), None);
    // Today on the day it is due; the first event still leaves it out then.
    let monday = NOW + 8 * 86_400; // 2026-11-16
    let today = view_at(&pool, View::Today, monday).await;
    assert!(listed(&today.active, &water), "Today when due");
    let later = view_at(&pool, View::Event(ev_h.clone()), monday).await;
    assert!(!listed(&later.active, &water));
    let rows_after: i64 = sqlx::query_scalar("SELECT count(*) FROM event_task_phases")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(rows_before, rows_after, "the rule writes no phase row");
}

/// EV006 check 7: the rule holds for each event separately: a task in two events
/// is hidden only in the one where its new date has left the phase, also when its
/// phase differs per event.
#[sqlx::test]
async fn the_rule_is_per_event(pool: PgPool) {
    let (_, trip) = insert_tag(&pool, "Trip").await;
    let first = event(&pool, "First", "2026-11-10", "2026-11-12", &trip).await;
    let second = event_at(
        &pool,
        "Second",
        "2026-11-17",
        "2026-11-19",
        &trip,
        CREATED + 61,
    )
    .await;
    let third = event_at(
        &pool,
        "Third",
        "2026-11-10",
        "2026-11-20",
        &trip,
        CREATED + 122,
    )
    .await;
    let water = repeating(&pool, "Water", "2026-11-09", weekly_monday(), &trip).await;
    set_phase(&pool, &water, &third, "during").await.unwrap();
    check(&pool, &water, "2026-11-09").await; // → 11-16
    // First: Before ends 11-09 → hidden. Second: Before ends 11-16 → fits.
    // Third: During 11-10..11-20, 11-16 fits.
    assert!(!listed(&ev(&pool, &first).await.active, &water), "first");
    let second_list = ev(&pool, &second).await;
    assert!(listed(&second_list.active, &water), "second");
    assert_eq!(marker_of(&second_list, &water), None);
    let third_list = ev(&pool, &third).await;
    assert!(listed(&third_list.active, &water), "third");
    assert_eq!(marker_of(&third_list, &water), None);
    // Moving it to During in the first event brings it back there (11-16 > end
    // 11-12 is still after the phase, so it stays hidden), and to After shows it.
    set_phase(&pool, &water, &first, "during").await.unwrap();
    assert!(!listed(&ev(&pool, &first).await.active, &water));
    set_phase(&pool, &water, &first, "after").await.unwrap();
    let first_list = ev(&pool, &first).await;
    assert!(listed(&first_list.active, &water));
    assert_eq!(marker_of(&first_list, &water), None);
}

/// Developer decision: a hidden repeating parent's subtasks are not hidden; they
/// are listed with their parent named.
#[sqlx::test]
async fn subtasks_of_a_hidden_parent_stay(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    let water = repeating(&pool, "Water", "2026-11-09", weekly_monday(), &trip).await;
    let parent: i64 = sqlx::query_scalar("SELECT id FROM tasks WHERE public_id = $1::uuid")
        .bind(&water)
        .fetch_one(&pool)
        .await
        .unwrap();
    let (sub_id, sub) = super::subtasks::sub(&pool, parent, "Fill can", 1).await;
    link(&pool, sub_id, trip_id).await;
    let check = Check {
        completed: true,
        complete_subtasks: true,
        shown_due: "2026-11-09",
        zone: "UTC",
    };
    set_completed_with(&pool, &water, &check, Some(NOW))
        .await
        .unwrap();
    let list = ev(&pool, &ev_h).await;
    assert!(!list.active.iter().any(|t| t.id == water), "parent hidden");
    let shown = list
        .active
        .iter()
        .find(|t| t.id == sub)
        .expect("the subtask is listed");
    assert_eq!(
        shown.parent.as_ref().map(|p| p.id.as_str()),
        Some(water.as_str())
    );
}

/// Developer decision: the 500-row cap of the event view applies after the rule,
/// so hidden repeating tasks (newest) don't take places of shown ones.
#[sqlx::test]
async fn the_cap_counts_after_the_rule(pool: PgPool) {
    let (trip_id, trip) = insert_tag(&pool, "Trip").await;
    let ev_h = event(&pool, "Holiday", "2026-11-10", "2026-11-12", &trip).await;
    // Three repeating tasks (made newest below), repeating tasks, checked: hidden.
    let mut hidden = Vec::new();
    for i in 0..3 {
        let h = repeating(
            &pool,
            &format!("rep {i}"),
            "2026-11-09",
            weekly_monday(),
            &trip,
        )
        .await;
        check(&pool, &h, "2026-11-09").await;
        hidden.push(h);
    }
    // 500 plain tasks, an hour old (inserted directly, after the creates: the rate).
    sqlx::query(
        "WITH made AS (
             INSERT INTO tasks (title, due_date, created_at)
             SELECT 'plain ' || g, '2026-11-09', now() - interval '1 hour' - g * interval '1 second'
               FROM generate_series(1, 500) AS g RETURNING id)
         INSERT INTO task_tags (task_id, tag_id) SELECT id, $1 FROM made",
    )
    .bind(trip_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query("UPDATE tasks SET created_at = now() WHERE title LIKE 'rep %'")
        .execute(&pool)
        .await
        .unwrap();
    let list = ev(&pool, &ev_h).await;
    assert_eq!(list.active.len(), LIST_LIMIT);
    for h in &hidden {
        assert!(!listed(&list.active, h));
    }
    assert!(list.active.iter().all(|t| t.title.starts_with("plain ")));
}
