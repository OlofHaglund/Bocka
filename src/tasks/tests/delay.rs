//! Tests for delaying a task (TK011, `design/task-model.md` "Delaying"): the pure
//! rule `delay::delayed_start` and the use case `delay::delay_task` against the
//! database. HTTP checks (Origin, session, status codes, the dialog in the page)
//! are in `http/delay.rs`. Expected values are the validation checks and abuse
//! cases of `user-stories/TK011-Delay.md`.
//!
//! "Now" is [`NOW`], Sunday 2026-11-08 12:00 UTC, unless a test says otherwise.

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, add, at, complete_at, handle_of, insert_tag, link, snapshot,
    subtasks::{code, sub},
};
use crate::{
    reminders::{scheduler::run_once, sender::RecordingPush},
    storage::file::Storage,
    tasks::{
        delay::{TOMORROW, delay_task, delayed_start},
        error::TaskError,
        event_store::create_event,
        events::EventForm,
        phase_store::set_phase,
        recurrence::RecurFields,
        service::{NewTask, create, set_completed},
        validation::{CalDate, parse_date},
    },
};

/// One day in seconds.
const DAY: i64 = 86_400;

/// A due and a start date, as stored.
type Dates = (Option<String>, Option<String>);

/// `delay_task` at [`NOW`] in UTC.
async fn delay(pool: &PgPool, handle: &str, to: &str) -> Result<String, TaskError> {
    delay_task(pool, handle, to, "UTC", Some(NOW)).await
}

/// Checks the task that was shown with the due date `shown`.
async fn check(pool: &PgPool, handle: &str, shown: &str, now: i64) {
    set_completed(pool, handle, true, shown, "UTC", Some(now))
        .await
        .unwrap();
}

/// The due and start date of the task with this handle.
async fn dates(pool: &PgPool, handle: &str) -> Dates {
    let row = snapshot(pool, handle).await;
    (row.due, row.start)
}

/// [`Dates`] from literals; an empty start is none.
fn pair(due: &str, start: &str) -> Dates {
    let some = |d: &str| (!d.is_empty()).then(|| d.to_owned());
    (some(due), some(start))
}

/// Every task row and rule row, all columns, to prove that nothing was written.
async fn all_rows(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT (SELECT jsonb_agg(to_jsonb(t) ORDER BY t.id) FROM tasks t)::text
             || COALESCE((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.task_id)
                            FROM task_recurrence r)::text, '')",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The rule row of a task without the undo dates of a check: kind, parameters,
/// anchor and whether it is active.
async fn rule(pool: &PgPool, handle: &str) -> String {
    sqlx::query_scalar(
        "SELECT (to_jsonb(r) - 'prev_due_date' - 'prev_start_date')::text
           FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          WHERE t.public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Creates a task with a rule (recur, n, unit, weekday, month, day).
async fn make(pool: &PgPool, due: &str, start: &str, f: [&'static str; 6]) -> String {
    let new = NewTask {
        title: "recurring",
        due,
        start,
        tags: "",
        recur: RecurFields {
            recur: f[0],
            n: f[1],
            unit: f[2],
            weekday: f[3],
            month: f[4],
            day: f[5],
            until: "",
        },
        remind: "",
    };
    let id = create(pool, &new, Some(NOW)).await.unwrap();
    handle_of(pool, id).await
}

/// The pure rule: the start moves with the due date (also over a month and a leap
/// day), stays without one; the bounds of "later than today and the due date".
#[test]
fn delayed_start_rule() {
    let d = |text: &str| -> Option<CalDate> { parse_date(text).unwrap() };
    let today = d("2028-02-27").unwrap();
    for (due, start, to, want) in [
        ("2028-02-27", "2028-02-25", "2028-02-28", Ok("2028-02-26")),
        ("2028-02-28", "2028-02-28", "2028-03-01", Ok("2028-03-01")),
        ("2027-12-31", "2027-12-01", "2028-02-28", Ok("2028-01-29")),
        ("2028-02-27", "", "2028-02-28", Ok("")),
        ("", "", "2028-02-28", Ok("")),
        ("", "2028-02-28", "2028-02-28", Ok("2028-02-28")),
        ("", "2028-02-29", "2028-02-28", Err("date_order")),
        ("2028-02-01", "", "2028-02-27", Err("delay_date")),
        ("", "", "2028-02-26", Err("delay_date")),
        ("2028-02-28", "", "2028-02-28", Err("delay_date")),
        ("2028-03-05", "", "2028-03-04", Err("delay_date")),
    ] {
        let got = delayed_start(d(due), d(start), d(to).unwrap(), today);
        assert_eq!(
            got.map_err(|e| e.code()),
            want.map(d),
            "{due:?} {start:?} -> {to}"
        );
    }
}

/// `tomorrow` and a chosen day, for a task that is overdue, due today, due later
/// or without a due date: the new due date is stored and returned, and the start
/// date moves by the same number of days (stays without a due date).
#[sqlx::test]
async fn delay_sets_the_due_date_and_moves_the_start(pool: PgPool) {
    for (due, start, to, want_due, want_start) in [
        (
            "2026-11-01",
            "2026-10-30",
            TOMORROW,
            "2026-11-09",
            "2026-11-07",
        ),
        (
            "2026-11-08",
            "2026-11-08",
            TOMORROW,
            "2026-11-09",
            "2026-11-09",
        ),
        ("2026-11-08", "", TOMORROW, "2026-11-09", ""),
        ("", "", TOMORROW, "2026-11-09", ""),
        ("", "2026-11-09", TOMORROW, "2026-11-09", "2026-11-09"),
        (
            "2026-11-01",
            "2026-10-30",
            "2026-12-01",
            "2026-12-01",
            "2026-11-29",
        ),
        (
            "2026-11-20",
            "2026-11-10",
            "2026-11-21",
            "2026-11-21",
            "2026-11-11",
        ),
        ("", "2026-11-01", "2100-12-31", "2100-12-31", "2026-11-01"),
    ] {
        let (old_due, old_start) = pair(due, start);
        let (_, h) = add(&pool, "t", old_due.as_deref(), old_start.as_deref()).await;
        assert_eq!(delay(&pool, &h, to).await.unwrap(), want_due, "{due} {to}");
        assert_eq!(
            dates(&pool, &h).await,
            pair(want_due, want_start),
            "{due} {to}"
        );
    }
}

/// TK011-A3: days that are not later, bad text, days out of range, a start after
/// the new day, checked tasks and bad handles are refused with their code, and no
/// column of any task changes.
#[sqlx::test]
async fn refused_delays_write_nothing(pool: PgPool) {
    let (_, overdue) = add(&pool, "overdue", Some("2026-11-01"), None).await;
    let (_, next) = add(&pool, "tomorrow", Some("2026-11-09"), Some("2026-11-02")).await;
    let (_, later) = add(&pool, "later", Some("2026-11-20"), None).await;
    let (_, starts) = add(&pool, "starts", None, Some("2026-11-10")).await;
    let (done_id, done) = add(&pool, "done", Some("2026-11-01"), None).await;
    complete_at(&pool, done_id, "2026-11-08 10:00+00").await;
    let id = done_id.to_string();
    let before = all_rows(&pool).await;
    for (task, to, want) in [
        (overdue.as_str(), "2026-11-08", "delay_date"),
        (&overdue, "2026-11-02", "delay_date"),
        (&overdue, "2000-01-01", "delay_date"),
        (&next, TOMORROW, "delay_date"),
        (&next, "2026-11-09", "delay_date"),
        (&later, TOMORROW, "delay_date"),
        (&later, "2026-11-19", "delay_date"),
        (&later, "2026-11-20", "delay_date"),
        (&overdue, "", "date_invalid"),
        (&overdue, " ", "date_invalid"),
        (&overdue, "2026-02-30", "date_invalid"),
        (&overdue, "2026-13-01", "date_invalid"),
        (&overdue, "2026-12-1", "date_invalid"),
        (&overdue, "Tomorrow", "date_invalid"),
        (&overdue, "today", "date_invalid"),
        (&overdue, "2026-12-01'; --", "date_invalid"),
        (&overdue, "\u{0}", "date_invalid"),
        (&overdue, "9999-01-01", "date_range"),
        (&overdue, "2101-01-01", "date_range"),
        (&overdue, "1999-12-31", "date_range"),
        (&starts, TOMORROW, "date_order"),
        (&done, TOMORROW, "delay_done"),
        (&done, "2026-12-01", "delay_done"),
        (UNKNOWN, TOMORROW, "task_gone"),
        ("abc", TOMORROW, "task_gone"),
        ("", TOMORROW, "task_gone"),
        (&id, TOMORROW, "task_gone"),
    ] {
        assert_eq!(code(&delay(&pool, task, to).await), want, "{to:?}");
        assert_eq!(all_rows(&pool).await, before, "{want} {to:?}");
    }
}

/// TK011-A1: for each kind of rule, a delay keeps the rule and its anchor, and the
/// check afterwards gives the date (and the start date, two days before it) that a
/// twin without the delay gets on the same day; the undo of that check brings
/// the delayed dates back.
#[sqlx::test]
async fn a_delay_does_not_shift_the_series(pool: PgPool) {
    // Rule, due, start, delayed to (and checked on), next due, next start.
    for (f, due, start, to, next, next_start) in [
        (
            ["weekly", "", "", "1", "", ""],
            "2026-11-09",
            "2026-11-07",
            "2026-11-11",
            "2026-11-16",
            "2026-11-14",
        ),
        // Delayed past the following occurrence.
        (
            ["weekly", "", "", "1", "", ""],
            "2026-11-09",
            "2026-11-07",
            "2026-11-18",
            "2026-11-23",
            "2026-11-21",
        ),
        // The example of the abuse case.
        (
            ["interval", "2", "week", "", "", ""],
            "2026-11-09",
            "2026-11-07",
            "2026-11-10",
            "2026-11-23",
            "2026-11-21",
        ),
        (
            ["interval", "3", "day", "", "", ""],
            "2026-11-09",
            "2026-11-07",
            "2026-11-13",
            "2026-11-15",
            "2026-11-13",
        ),
        (
            ["monthly_day", "", "", "", "", "31"],
            "2026-11-30",
            "2026-11-28",
            "2026-12-01",
            "2026-12-31",
            "2026-12-29",
        ),
        (
            ["yearly", "", "", "", "11", "9"],
            "2026-11-09",
            "2026-11-07",
            "2026-11-20",
            "2027-11-09",
            "2027-11-07",
        ),
        // Counted from the day of the check.
        (
            ["after_done", "3", "day", "", "", ""],
            "2026-11-09",
            "2026-11-07",
            "2026-11-12",
            "2026-11-15",
            "2026-11-13",
        ),
    ] {
        let delayed = make(&pool, due, start, f).await;
        let twin = make(&pool, due, start, f).await;
        let stored = rule(&pool, &delayed).await;
        assert!(
            stored.contains(&format!("\"anchor\": \"{due}\"")),
            "{stored}"
        );

        delay(&pool, &delayed, to).await.unwrap();
        let moved = dates(&pool, &delayed).await;
        assert_eq!(moved.0.as_deref(), Some(to), "{f:?}");
        assert_eq!(rule(&pool, &delayed).await, stored, "{f:?}");

        let day = at(&pool, &format!("{to} 12:00+00")).await;
        check(&pool, &delayed, to, day).await;
        check(&pool, &twin, due, day).await;
        assert_eq!(
            dates(&pool, &delayed).await,
            pair(next, next_start),
            "{f:?}"
        );
        assert_eq!(dates(&pool, &twin).await, pair(next, next_start), "{f:?}");
        assert_eq!(rule(&pool, &delayed).await, stored, "{f:?}");

        set_completed(&pool, &delayed, false, "", "UTC", Some(day))
            .await
            .unwrap();
        assert_eq!(dates(&pool, &delayed).await, moved, "undo {f:?}");
    }
}

/// TK011-A1: a task delayed past the following occurrence and checked early goes to
/// the first date of the rule after the delayed day, not back before it.
#[sqlx::test]
async fn an_early_check_goes_past_the_delayed_day(pool: PgPool) {
    let h = make(&pool, "2026-11-09", "", ["weekly", "", "", "1", "", ""]).await;
    delay(&pool, &h, "2026-11-18").await.unwrap();
    check(&pool, &h, "2026-11-18", NOW).await;
    assert_eq!(dates(&pool, &h).await, pair("2026-11-23", ""));
}

/// TK011-A1: delaying several times, and occurrence after occurrence, does not let
/// the series or the distance to the start date drift.
#[sqlx::test]
async fn repeated_delays_do_not_drift(pool: PgPool) {
    let f = ["interval", "2", "week", "", "", ""];
    let h = make(&pool, "2026-11-09", "2026-11-06", f).await;
    let stored = rule(&pool, &h).await;
    for (first, second, next, next_start) in [
        ("2026-11-10", "2026-11-12", "2026-11-23", "2026-11-20"),
        ("2026-11-24", "2026-11-30", "2026-12-07", "2026-12-04"),
        ("2026-12-08", "2026-12-09", "2026-12-21", "2026-12-18"),
    ] {
        delay(&pool, &h, first).await.unwrap();
        delay(&pool, &h, second).await.unwrap();
        let day = at(&pool, &format!("{second} 12:00+00")).await;
        check(&pool, &h, second, day).await;
        assert_eq!(dates(&pool, &h).await, pair(next, next_start));
        assert_eq!(rule(&pool, &h).await, stored);
    }
}

/// TK011-A1: a check from a page that still shows the due date before the delay
/// changes nothing.
#[sqlx::test]
async fn a_check_with_the_old_due_date_does_nothing(pool: PgPool) {
    let f = ["weekly", "", "", "1", "", ""];
    let h = make(&pool, "2026-11-09", "2026-11-07", f).await;
    delay(&pool, &h, "2026-11-11").await.unwrap();
    let before = all_rows(&pool).await;
    check(&pool, &h, "2026-11-09", NOW).await;
    assert_eq!(all_rows(&pool).await, before);
}

/// TK011-A1: a reminder that was sent is sent once more on the new day, at the
/// same time, and not before.
#[sqlx::test]
async fn the_reminder_is_due_again_on_the_new_day(pool: PgPool) {
    let (id, h) = add(&pool, "t", Some("2026-11-08"), None).await;
    sqlx::query("UPDATE tasks SET remind_at = '09:00' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let (push, storage) = (RecordingPush::new(), Storage::in_memory());
    let notified = async |now| {
        run_once(&pool, &storage, &push, Some(now))
            .await
            .unwrap()
            .notified
    };
    assert_eq!(notified(NOW).await, 1);
    delay(&pool, &h, TOMORROW).await.unwrap();
    assert_eq!(notified(NOW).await, 0, "still the old day");
    let nine = NOW + DAY - 3 * 3600;
    assert_eq!(notified(nine - 1).await, 0, "before 09:00");
    assert_eq!(notified(nine).await, 1);
    assert_eq!(notified(nine + 60).await, 0, "only once");
}

/// Everything about the tasks except what a delay writes: the other columns, tag
/// links and event phases.
async fn the_rest(pool: &PgPool) -> String {
    sqlx::query_scalar(
        "SELECT (SELECT jsonb_agg(to_jsonb(t) - 'due_date' - 'updated_at' ORDER BY t.id)
                   FROM tasks t)::text
             || (SELECT jsonb_agg(to_jsonb(l)) FROM task_tags l)::text
             || (SELECT jsonb_agg(to_jsonb(p)) FROM event_task_phases p)::text",
    )
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Delaying a parent and then its subtask changes only their own due dates: not
/// the title, description, tags, parent, completion, event phase or another task.
#[sqlx::test]
async fn nothing_else_changes(pool: PgPool) {
    let (tag, tag_handle) = insert_tag(&pool, "fair").await;
    let form = EventForm {
        name: "Fair",
        start: "2026-11-01",
        end: "2026-11-30",
        tags: &tag_handle,
        pauses: "",
    };
    let event = create_event(&pool, &form, Some(NOW)).await.unwrap().id;
    let (pid, parent) = add(&pool, "parent", Some("2026-11-08"), None).await;
    link(&pool, pid, tag).await;
    set_phase(&pool, &parent, &event, "during").await.unwrap();
    sqlx::query("UPDATE tasks SET description = 'text' WHERE id = $1")
        .bind(pid)
        .execute(&pool)
        .await
        .unwrap();
    let (_, child) = sub(&pool, pid, "open", 1).await;
    let (done, done_handle) = sub(&pool, pid, "done", 2).await;
    complete_at(&pool, done, "2026-11-08 10:00+00").await;

    let before = the_rest(&pool).await;
    assert!(before.contains("during"), "the phase is stored: {before}");
    delay(&pool, &parent, "2026-11-12").await.unwrap();
    assert_eq!(dates(&pool, &child).await, pair("", ""));
    delay(&pool, &child, TOMORROW).await.unwrap();
    assert_eq!(the_rest(&pool).await, before);
    assert_eq!(dates(&pool, &parent).await, pair("2026-11-12", ""));
    assert_eq!(dates(&pool, &child).await, pair("2026-11-09", ""));
    assert_eq!(dates(&pool, &done_handle).await, pair("", ""));
}

/// TK011-A4: `tomorrow` is the day after today in the owner's zone, just before and
/// just after midnight there, whatever the day is in UTC.
#[sqlx::test]
async fn tomorrow_around_midnight_in_two_zones(pool: PgPool) {
    for (zone, now, want) in [
        ("Europe/Stockholm", "2026-11-08 23:50+01", "2026-11-09"),
        ("Europe/Stockholm", "2026-11-09 00:10+01", "2026-11-10"),
        ("America/Los_Angeles", "2026-11-08 23:50-08", "2026-11-09"),
        ("America/Los_Angeles", "2026-11-09 00:10-08", "2026-11-10"),
    ] {
        let now = Some(at(&pool, now).await);
        let (_, h) = add(&pool, "t", Some("2026-11-08"), None).await;
        let got = delay_task(&pool, &h, TOMORROW, zone, now).await.unwrap();
        assert_eq!(got, want, "{zone}");
        assert_eq!(dates(&pool, &h).await, pair(want, ""), "{zone}");
    }
}

/// TK011-A4: a day picked before midnight that has become today is refused, again
/// in the owner's zone.
#[sqlx::test]
async fn a_picked_day_that_became_today_is_refused(pool: PgPool) {
    for (zone, offset) in [("Europe/Stockholm", "+01"), ("America/Los_Angeles", "-08")] {
        let (_, h) = add(&pool, "t", Some("2026-11-08"), None).await;
        let pick = async |now: String| {
            let now = Some(at(&pool, &now).await);
            code(&delay_task(&pool, &h, "2026-11-09", zone, now).await)
        };
        let late = pick(format!("2026-11-09 00:10{offset}")).await;
        assert_eq!(late, "delay_date", "{zone}");
        let in_time = pick(format!("2026-11-08 23:50{offset}")).await;
        assert_eq!(in_time, "ok", "{zone}");
    }
}

/// TK001 "Forever or until": a delay may put the task after the last day; it stays
/// active with its rule unchanged, and the next check completes it. A delay up to the
/// last day leaves the series as it was.
#[sqlx::test]
async fn a_delay_past_the_last_day_ends_at_the_check(pool: PgPool) {
    let weekly = ["weekly", "", "", "1", "", ""];
    for (until, to, ends) in [
        ("2026-11-16", "2026-11-18", true),
        ("2026-11-16", "2026-11-11", false),
        ("2026-11-15", "2026-11-11", true),
    ] {
        let h = make(&pool, "2026-11-09", "", weekly).await;
        sqlx::query(
            "UPDATE task_recurrence SET until = $2::text::date
              WHERE task_id = (SELECT id FROM tasks WHERE public_id = $1::uuid)",
        )
        .bind(&h)
        .bind(until)
        .execute(&pool)
        .await
        .unwrap();
        let stored = rule(&pool, &h).await;
        assert!(
            stored.contains(&format!("\"until\": \"{until}\"")),
            "{stored}"
        );
        delay(&pool, &h, to).await.unwrap();
        assert_eq!(rule(&pool, &h).await, stored, "{until} {to}");
        assert_eq!(dates(&pool, &h).await, pair(to, ""));
        assert_eq!(snapshot(&pool, &h).await.completed, None);
        let day = at(&pool, &format!("{to} 12:00+00")).await;
        check(&pool, &h, to, day).await;
        let want = if ends { to } else { "2026-11-16" };
        assert_eq!(dates(&pool, &h).await, pair(want, ""), "{until} {to}");
        let done = snapshot(&pool, &h).await.completed.is_some();
        assert_eq!(done, ends, "{until} {to}");
    }
}
