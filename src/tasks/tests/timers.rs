//! Tests for task timers (TK013, `design/timer.md`): the rules of the length
//! (`timers.rs`), and starting, stopping, ending (`timer_store::run_due`, called
//! directly) and checking with a database. Expected values are the validation checks and
//! abuse cases of `user-stories/TK013-Task-Timer.md`. "Now" is [`NOW`], Sunday
//! 2026-11-08 12:00 UTC. HTTP checks are in `http/timers.rs`, backups in
//! `backup/tests/timers.rs`, the page in `scripts/browser-test.py`.

use std::time::Duration;

use sqlx::PgPool;

use super::{
    NOW, UNKNOWN, active_count, add, bounded, count, names_on, seed, seed_completed,
    subtasks::{code, recurring, sub},
    tag_count, tag_names,
};
use crate::tasks::{
    action_store::save,
    api::TaskDetail,
    delete::{delete_task, undo_delete_task},
    edit::get_detail,
    error::TaskError,
    messages::task_error_message,
    service::{Check, lock_instance, set_completed_with},
    tag_edit::rename_tag,
    timer_store::{run_due, start, status, stop},
    timers::{TimerError, left_text, minutes_field, parse_minutes},
};

/// One minute, hour and day in seconds.
const MIN: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

/// The stored timer: length, end, when it ended (Unix seconds) and the error code.
type Timer = (i32, Option<i64>, Option<i64>, Option<String>);

/// The timer of the task, if it has one.
async fn timer(pool: &PgPool, task: &str) -> Option<Timer> {
    sqlx::query_as(
        "SELECT r.minutes, extract(epoch FROM r.ends_at)::bigint,
                extract(epoch FROM r.ended_at)::bigint, r.failed
           FROM task_timers r JOIN tasks t ON t.id = r.task_id
          WHERE t.public_id = $1::uuid",
    )
    .bind(task)
    .fetch_optional(pool)
    .await
    .unwrap()
}

/// A timer of `minutes` that was never started or was stopped.
fn stopped(minutes: i32) -> Option<Timer> {
    Some((minutes, None, None, None))
}

/// Starts the timer at `now`; it must succeed.
pub(super) async fn begin(pool: &PgPool, task: &str, minutes: i32, now: i64) -> TaskDetail {
    start(pool, task, &minutes.to_string(), Some(now))
        .await
        .unwrap()
}

/// One pass at `now`; returns how many timers ended.
pub(super) async fn pass(pool: &PgPool, now: i64) -> u32 {
    run_due(pool, Some(now)).await.unwrap()
}

/// Gives the task these actions (days, title) for `trigger`.
async fn act(pool: &PgPool, task: &str, trigger: &str, actions: &[(&str, &str)]) {
    let lines: Vec<String> = actions
        .iter()
        .map(|(days, title)| format!("create_task\t{days}\t{title}"))
        .collect();
    save(pool, task, trigger, &lines.join("\n")).await.unwrap();
}

/// A task with one `timer_ended` action for each title; returns its handle.
async fn with_timer_actions(pool: &PgPool, title: &str, made: &[&str]) -> String {
    let (_, task) = add(pool, title, None, None).await;
    let actions: Vec<(&str, &str)> = made.iter().map(|t| ("1", *t)).collect();
    act(pool, &task, "timer_ended", &actions).await;
    task
}

/// Checks or unchecks a task with its open subtasks at `now`.
pub(super) async fn set(
    pool: &PgPool,
    task: &str,
    completed: bool,
    shown_due: &str,
    now: i64,
) -> Result<(), TaskError> {
    let check = Check {
        completed,
        complete_subtasks: true,
        shown_due,
        zone: "UTC",
    };
    set_completed_with(pool, task, &check, Some(now)).await
}

/// The titles and due dates of all tasks but `known`, in the order they were made.
async fn made(pool: &PgPool, known: &[&str]) -> Vec<(String, Option<String>)> {
    let known: Vec<String> = known.iter().map(|t| (*t).to_owned()).collect();
    sqlx::query_as("SELECT title, due_date::text FROM tasks WHERE NOT title = ANY($1) ORDER BY id")
        .bind(&known)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The titles in the popup with their error codes, and the number of running timers.
async fn shown(pool: &PgPool, now: i64) -> (Vec<(String, Option<String>)>, usize) {
    let status = status(pool, Some(now)).await.unwrap();
    assert_eq!(status.now, now);
    let ended = status.ended.into_iter().map(|t| (t.title, t.failed));
    (ended.collect(), status.running.len())
}

/// Sets the stored zone of the owner.
async fn set_zone(pool: &PgPool, zone: &str) {
    sqlx::query("UPDATE instance SET time_zone = $1")
        .bind(zone)
        .execute(pool)
        .await
        .unwrap();
}

/// TK013-A3: a length is 1 to 4 ASCII digits from 1 to 1440; nothing else.
#[test]
fn lengths_are_parsed_strictly() {
    for (raw, want) in [("1", 1), ("90", 90), ("1440", 1440), ("0007", 7)] {
        assert_eq!(parse_minutes(raw), Ok(want), "{raw:?}");
    }
    for raw in [
        "",
        " ",
        "0",
        "0000",
        "1441",
        "9999",
        "00001",
        "-1",
        "+1",
        "1.5",
        "1e2",
        " 5",
        "5 ",
        "5\n",
        "x",
        "٣",
        "0x5",
        "99999999999999999999",
    ] {
        assert_eq!(parse_minutes(raw), Err(TimerError::Invalid), "{raw:?}");
    }
}

/// TK013: the two fields of the dialog become minutes; what is not a length is refused.
#[test]
fn the_fields_become_minutes() {
    let parse = |hours, minutes| parse_minutes(&minutes_field(hours, minutes)).ok();
    for (hours, minutes, want) in [
        ("", "5", Some(5)),
        ("1", "", Some(60)),
        (" 1 ", " 30 ", Some(90)),
        ("0", "90", Some(90)),
        ("24", "0", Some(1440)),
        ("23", "60", Some(1440)),
        ("24", "1", None),
        ("", "", None),
        ("0", "0", None),
        ("x", "5", None),
        ("1", "x", None),
        ("-1", "90", None),
        ("1.5", "", None),
        ("9999", "9999", None),
        ("99999999999", "1", None),
    ] {
        assert_eq!(parse(hours, minutes), want, "{hours:?} {minutes:?}");
    }
}

/// TK013: the time left as text; never negative.
#[test]
fn the_time_left_as_text() {
    for (seconds, want) in [
        (i64::MIN, "0:00"),
        (-1, "0:00"),
        (0, "0:00"),
        (9, "0:09"),
        (245, "4:05"),
        (3599, "59:59"),
        (3600, "1:00:00"),
        (3845, "1:04:05"),
        (86_400, "24:00:00"),
    ] {
        assert_eq!(left_text(seconds), want, "{seconds}");
    }
}

/// TK013: both error codes have a text of their own.
#[test]
fn the_codes_have_texts() {
    let unknown = task_error_message("no such code");
    for e in [TimerError::Invalid, TimerError::Checked] {
        assert_ne!(task_error_message(e.code()), unknown, "{e:?}");
    }
}

/// TK013: start, stop, start over with another length; the length is kept and the end is
/// the clock plus the length. Stopping twice, or without a timer, is harmless.
#[sqlx::test]
async fn start_stop_and_start_over(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    let detail = stop(&pool, &task).await.unwrap();
    assert_eq!(
        (detail.timer_minutes, timer(&pool, &task).await),
        (None, None)
    );
    assert_eq!(begin(&pool, &task, 5, NOW).await.timer_minutes, Some(5));
    let running = |minutes: i32, from: i64| {
        Some((minutes, Some(from + i64::from(minutes) * MIN), None, None))
    };
    assert_eq!(timer(&pool, &task).await, running(5, NOW));
    begin(&pool, &task, 1440, NOW + 10).await;
    assert_eq!(timer(&pool, &task).await, running(1440, NOW + 10));
    let listed = status(&pool, Some(NOW)).await.unwrap();
    assert_eq!(listed.running.len(), 1);
    assert_eq!(
        (listed.running[0].task.as_str(), listed.running[0].ends_at),
        (task.as_str(), NOW + 10 + DAY)
    );
    for _ in 0..2 {
        assert_eq!(stop(&pool, &task).await.unwrap().timer_minutes, Some(1440));
        assert_eq!(timer(&pool, &task).await, stopped(1440));
    }
    assert_eq!(shown(&pool, NOW).await, (vec![], 0));
    // Without a given clock it is the database's.
    let clock = "SELECT floor(extract(epoch FROM clock_timestamp()))::bigint";
    let before: i64 = sqlx::query_scalar(clock).fetch_one(&pool).await.unwrap();
    start(&pool, &task, "1", None).await.unwrap();
    let after: i64 = sqlx::query_scalar(clock).fetch_one(&pool).await.unwrap();
    let ends = timer(&pool, &task).await.unwrap().1.unwrap();
    assert!((before + MIN..=after + MIN + 1).contains(&ends));
    assert_eq!(run_due(&pool, None).await.unwrap(), 0);
    assert!((before..=after + 5).contains(&status(&pool, None).await.unwrap().now));
}

/// TK013: right after the start the page shows the length, not more ("1:01" for a minute).
/// Five starts, as it depends on the fraction of the second.
#[sqlx::test]
async fn the_time_left_is_at_most_the_length(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    for _ in 0..5 {
        start(&pool, &task, "1", None).await.unwrap();
        let status = status(&pool, None).await.unwrap();
        let left = left_text(status.running[0].ends_at - status.now);
        assert!(left == "1:00" || left == "0:59", "{left}");
    }
}

/// TK013-A3: a wrong length, a checked task and an unknown one are refused and the
/// running timer goes on as it was. The database refuses wrong lengths, too.
#[sqlx::test]
async fn wrong_starts_change_nothing(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    begin(&pool, &task, 5, NOW).await;
    let before = timer(&pool, &task).await;
    for raw in ["", "0", "-1", "1441", "99999999999999999999", "five", "1.5"] {
        let r = start(&pool, &task, raw, Some(NOW + 60)).await;
        assert_eq!(code(&r), "timer_invalid", "{raw:?}");
    }
    for handle in [UNKNOWN, "", "1", "x' OR 1=1 --"] {
        assert_eq!(
            code(&start(&pool, handle, "5", Some(NOW)).await),
            "task_gone"
        );
        assert_eq!(code(&stop(&pool, handle).await), "task_gone", "{handle:?}");
    }
    for change in ["minutes = 0", "minutes = 1441", "ended_at = now()"] {
        let sql = format!("UPDATE task_timers SET {change} WHERE task_id = {id}");
        let r = sqlx::query(sqlx::AssertSqlSafe(sql)).execute(&pool).await;
        assert!(r.is_err(), "{change}");
    }
    assert_eq!(timer(&pool, &task).await, before);
    let (_, done) = add(&pool, "Done", None, None).await;
    set(&pool, &done, true, "", NOW).await.unwrap();
    assert_eq!(
        code(&start(&pool, &done, "5", Some(NOW)).await),
        "timer_checked"
    );
    assert_eq!(timer(&pool, &done).await, None);
}

/// TK013: not a second before the end; then once and in order, with the task's tags. A
/// second pass, or one a day later, does nothing. Starting again runs them again.
#[sqlx::test]
async fn the_actions_run_once_when_the_time_is_up(pool: PgPool) {
    let id = super::create_tagged(&pool, "Wash #home", "", Some(NOW))
        .await
        .unwrap();
    let task = super::handle_of(&pool, id).await;
    act(
        &pool,
        &task,
        "timer_ended",
        &[("1", "Dry"), ("", "Fold #linen"), ("0", "Dry")],
    )
    .await;
    begin(&pool, &task, 5, NOW).await;
    let end = NOW + 5 * MIN;
    assert_eq!(pass(&pool, end - 1).await, 0);
    assert_eq!((count(&pool).await, shown(&pool, end - 1).await.1), (1, 1));
    assert_eq!(pass(&pool, end).await, 1);
    let want = [
        ("Dry".to_owned(), Some("2026-11-09".to_owned())),
        ("Fold".to_owned(), None),
        ("Dry".to_owned(), Some("2026-11-08".to_owned())),
    ];
    assert_eq!(made(&pool, &["Wash"]).await, want);
    let fold: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'Fold'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(names_on(&pool, &fold).await, ["home", "linen"]);
    assert_eq!(timer(&pool, &task).await, Some((5, None, Some(end), None)));
    for later in [0, 5, DAY] {
        assert_eq!(pass(&pool, end + later).await, 0);
    }
    assert_eq!(count(&pool).await, 4);
    assert_eq!(shown(&pool, end).await, (vec![("Wash".into(), None)], 0));
    // Starting again takes it out of the popup.
    begin(&pool, &task, 5, end + 10).await;
    assert_eq!(shown(&pool, end + 10).await, (vec![], 1));
    assert_eq!(pass(&pool, end + 10 + 5 * MIN).await, 1);
    assert_eq!(count(&pool).await, 7);
}

/// TK013-A1: a timer that ended while the server was off for days ends at the next pass,
/// once; the days count from the day it is noticed.
#[sqlx::test]
async fn a_late_pass_still_runs_them(pool: PgPool) {
    let task = with_timer_actions(&pool, "Wash", &["Dry"]).await;
    begin(&pool, &task, 5, NOW).await;
    assert_eq!(pass(&pool, NOW + 3 * DAY).await, 1);
    let want = [("Dry".to_owned(), Some("2026-11-12".to_owned()))];
    assert_eq!(made(&pool, &["Wash"]).await, want);
    assert_eq!(shown(&pool, NOW + 3 * DAY).await.0, [("Wash".into(), None)]);
    assert_eq!(pass(&pool, NOW + 3 * DAY).await, 0);
}

/// TK013: "today" is the owner's, also where it is another day than in UTC.
#[sqlx::test]
async fn the_days_count_from_the_owners_today(pool: PgPool) {
    // At 11:30 UTC on the 8th it is the 9th in Kiritimati; at 10:30 the 7th in Pago Pago.
    for (zone, end, want) in [
        ("Pacific/Kiritimati", NOW - 30 * MIN, "2026-11-10"),
        ("Pacific/Pago_Pago", NOW - 90 * MIN, "2026-11-08"),
    ] {
        set_zone(&pool, zone).await;
        let task = with_timer_actions(&pool, "Wash", &[zone]).await;
        begin(&pool, &task, 1, end - MIN).await;
        assert_eq!(pass(&pool, end).await, 1);
        let got = made(&pool, &["Wash"]).await.pop().unwrap();
        assert_eq!(got, (zone.to_owned(), Some(want.to_owned())));
    }
}

/// TK013: both triggers keep their own list of up to 10 actions, and each runs only its
/// own; a renamed tag is renamed in the timer's actions too.
#[sqlx::test]
async fn the_two_triggers_do_not_mix(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    act(&pool, &task, "timer_ended", &[("1", "T #old"); 10]).await;
    act(&pool, &task, "completed", &[("2", "C"); 10]).await;
    let eleven = ["create_task\t1\tx"; 11].join("\n");
    for trigger in ["completed", "timer_ended"] {
        assert_eq!(
            code(&save(&pool, &task, trigger, &eleven).await),
            "action_limit"
        );
    }
    let detail = get_detail(&pool, &task).await.unwrap();
    assert_eq!((detail.actions.len(), detail.timer_actions.len()), (10, 10));
    assert!(detail.actions.iter().all(|a| a.text == "C"));
    assert!(detail.timer_actions.iter().all(|a| a.text == "T #old"));
    begin(&pool, &task, 5, NOW).await;
    assert_eq!(pass(&pool, NOW + 5 * MIN).await, 1);
    let first = made(&pool, &["Wash"]).await;
    assert!(first.len() == 10 && first.iter().all(|(title, _)| title == "T"));
    let tag = super::tag_handle(&pool, "old").await;
    rename_tag(&pool, &tag, "new").await.unwrap();
    begin(&pool, &task, 5, NOW + HOUR).await;
    set(&pool, &task, true, "", NOW + HOUR).await.unwrap();
    let all = made(&pool, &["Wash"]).await;
    assert!(all.len() == 20 && all[10..].iter().all(|(title, _)| title == "C"));
    // Unchecked: what checking made is gone, what the timer made stays.
    set(&pool, &task, false, "", NOW + HOUR).await.unwrap();
    assert_eq!(made(&pool, &["Wash"]).await, first);
    begin(&pool, &task, 5, NOW + HOUR).await;
    assert_eq!(pass(&pool, NOW + 2 * HOUR).await, 1);
    assert_eq!(tag_names(&pool).await, ["new"]);
}

/// TK013: after stopping, starting over, checking or deleting, a pass at the old end
/// runs nothing.
#[sqlx::test]
async fn a_stopped_timer_does_not_end(pool: PgPool) {
    let mut tasks = Vec::new();
    for title in ["Stop", "Over", "Check", "Delete"] {
        let task = with_timer_actions(&pool, title, &["never"]).await;
        begin(&pool, &task, 5, NOW).await;
        tasks.push(task);
    }
    stop(&pool, &tasks[0]).await.unwrap();
    begin(&pool, &tasks[1], 5, NOW + 1).await;
    set(&pool, &tasks[2], true, "", NOW).await.unwrap();
    delete_task(&pool, &tasks[3]).await.unwrap();
    assert_eq!(pass(&pool, NOW + 5 * MIN).await, 0);
    assert_eq!(count(&pool).await, 3);
    // The one that was started over ends at its new time.
    assert_eq!(shown(&pool, NOW + 5 * MIN).await, (vec![], 1));
    assert_eq!(pass(&pool, NOW + 5 * MIN + 1).await, 1);
    assert_eq!(count(&pool).await, 4);
}

/// Waits until `n` statements wait for the instance lock.
pub(super) async fn waiting(pool: &PgPool, n: i64) {
    loop {
        let found: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM pg_stat_activity
              WHERE datname = current_database() AND wait_event_type = 'Lock'",
        )
        .fetch_one(pool)
        .await
        .unwrap();
        if found == n {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

/// What runs at the same moment as a pass.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rival {
    Pass,
    Stop,
    Over,
    Check,
}

/// TK013-A1: a pass together with another pass, stop, start over or check, in both
/// orders. Each waits for the instance lock after the pass has found the timer due, so
/// the pass must look again. The actions run at most once: exactly when the pass came
/// first.
#[sqlx::test]
async fn a_pass_at_the_same_moment(pool: PgPool) {
    let end = NOW + 5 * MIN;
    for rival in [Rival::Pass, Rival::Stop, Rival::Over, Rival::Check] {
        for pass_first in [true, false] {
            let task = with_timer_actions(&pool, "Wash", &["Dry", "Fold"]).await;
            begin(&pool, &task, 5, NOW).await;
            let mut gate = pool.begin().await.unwrap();
            lock_instance(&mut gate).await.unwrap();
            let spawn_pass = || {
                let pool = pool.clone();
                tokio::spawn(async move { pass(&pool, end).await })
            };
            let spawn_rival = || {
                let (pool, task) = (pool.clone(), task.clone());
                tokio::spawn(async move {
                    match rival {
                        Rival::Pass => return pass(&pool, end).await,
                        Rival::Stop => drop(stop(&pool, &task).await.unwrap()),
                        Rival::Over => drop(begin(&pool, &task, 5, end).await),
                        Rival::Check => set(&pool, &task, true, "", end).await.unwrap(),
                    }
                    0
                })
            };
            let (a, b) = bounded(async {
                let first = if pass_first {
                    spawn_pass()
                } else {
                    spawn_rival()
                };
                waiting(&pool, 1).await;
                let second = if pass_first {
                    spawn_rival()
                } else {
                    spawn_pass()
                };
                waiting(&pool, 2).await;
                gate.commit().await.unwrap();
                (first.await.unwrap(), second.await.unwrap())
            })
            .await;
            let case = format!("{rival:?} pass first: {pass_first}");
            let ran = i64::from(rival == Rival::Pass || pass_first);
            assert_eq!(i64::from(a + b), ran, "{case}");
            assert_eq!(count(&pool).await, 1 + 2 * ran, "{case}");
            let want = match rival {
                Rival::Pass => Some((5, None, Some(end), None)),
                Rival::Over => Some((5, Some(end + 5 * MIN), None, None)),
                Rival::Stop | Rival::Check => stopped(5),
            };
            assert_eq!(timer(&pool, &task).await, want, "{case}");
            sqlx::query("DELETE FROM tasks")
                .execute(&pool)
                .await
                .unwrap();
        }
    }
}

/// TK013-A1: when a later action is refused, nothing of the earlier ones stays (no task,
/// no tag), the timer ends with the code and isn't tried again; the other timers go on.
#[sqlx::test]
async fn refused_actions_leave_nothing(pool: PgPool) {
    sqlx::query(
        "INSERT INTO tags (name, name_key, created_at)
         SELECT 'n' || g, 'n' || g, '2026-01-01' FROM generate_series(1, 99) g",
    )
    .execute(&pool)
    .await
    .unwrap();
    let full = with_timer_actions(&pool, "Full", &["Dry #new1", "Fold #new2"]).await;
    let next = with_timer_actions(&pool, "Next", &["Iron"]).await;
    begin(&pool, &full, 5, NOW).await;
    begin(&pool, &next, 5, NOW + 1).await;
    let end = NOW + 6 * MIN;
    assert_eq!(pass(&pool, end).await, 2);
    assert_eq!(made(&pool, &["Full", "Next"]).await.len(), 1);
    assert_eq!(tag_count(&pool).await, 99);
    let failed = Some("tag_limit".to_owned());
    assert_eq!(
        timer(&pool, &full).await,
        Some((5, None, Some(end), failed.clone()))
    );
    let popup = shown(&pool, end).await;
    assert_eq!(
        popup,
        (vec![("Next".into(), None), ("Full".into(), failed)], 0)
    );
    sqlx::query("DELETE FROM tags")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(pass(&pool, end + 5).await, 0);
    // With room again, starting it again runs them and the reason is gone.
    begin(&pool, &full, 5, end).await;
    assert_eq!(pass(&pool, end + 5 * MIN).await, 1);
    assert_eq!(timer(&pool, &full).await.unwrap().3, None);
    assert_eq!(made(&pool, &["Full", "Next"]).await.len(), 3);
}

/// TK013-A1: the limits on tasks to the last place: the 500th active and the 2000th task
/// are made, the next is refused. The task stays active, so it frees no place.
#[sqlx::test]
async fn the_task_limits(pool: PgPool) {
    let task = with_timer_actions(&pool, "Wash", &["Dry", "Fold"]).await;
    seed(&pool, 498, "x").await;
    let run = async |now: i64| {
        begin(&pool, &task, 5, now).await;
        assert_eq!(pass(&pool, now + 5 * MIN).await, 1);
        timer(&pool, &task).await.unwrap().3
    };
    assert_eq!(run(NOW).await.as_deref(), Some("task_limit"));
    assert_eq!(active_count(&pool).await, 499);
    act(&pool, &task, "timer_ended", &[("1", "Dry")]).await;
    assert_eq!(run(NOW + HOUR).await, None);
    assert_eq!(active_count(&pool).await, 500);
    assert_eq!(run(NOW + 2 * HOUR).await.as_deref(), Some("task_limit"));
    assert_eq!(active_count(&pool).await, 500);
    // Without actions the limit doesn't matter.
    act(&pool, &task, "timer_ended", &[]).await;
    assert_eq!(run(NOW + 3 * HOUR).await, None);

    sqlx::query("DELETE FROM tasks WHERE title <> 'Wash'")
        .execute(&pool)
        .await
        .unwrap();
    seed_completed(&pool, 1998, "y").await;
    act(&pool, &task, "timer_ended", &[("1", "Dry"), ("1", "Fold")]).await;
    assert_eq!(run(NOW + 4 * HOUR).await.as_deref(), Some("task_total"));
    assert_eq!(count(&pool).await, 1999);
    act(&pool, &task, "timer_ended", &[("1", "Dry")]).await;
    assert_eq!(run(NOW + 5 * HOUR).await, None);
    assert_eq!(count(&pool).await, 2000);
}

/// TK013-A4: one pass ends at most 50 timers, the earliest first; the next takes the
/// rest. The rate of new tasks per minute doesn't apply. The popup has at most 50 lines.
#[sqlx::test]
async fn many_timers_end_in_several_passes(pool: PgPool) {
    sqlx::query(
        "WITH made AS (
             INSERT INTO tasks (title, created_at)
             SELECT 't' || g, now() - interval '1 hour' FROM generate_series(1, 60) g
             RETURNING id, title),
         actions AS (
             INSERT INTO task_actions (task_id, trigger, position, kind, text)
             SELECT id, 'timer_ended', 0, 'create_task', 'from ' || title FROM made)
         INSERT INTO task_timers (task_id, minutes, ends_at)
         SELECT id, 5, to_timestamp($1::bigint::float8) - substr(title, 2)::int * interval '1 second'
           FROM made",
    )
    .bind(NOW)
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(pass(&pool, NOW).await, 50);
    // t60 ended first, so t1 to t10 are left.
    let left: Vec<String> = sqlx::query_scalar(
        "SELECT t.title FROM task_timers r JOIN tasks t ON t.id = r.task_id
          WHERE r.ends_at IS NOT NULL ORDER BY r.ends_at DESC",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    let want: Vec<String> = (1..=10).map(|n| format!("t{n}")).collect();
    assert_eq!(left, want);
    assert_eq!(pass(&pool, NOW + 5).await, 10);
    assert_eq!(pass(&pool, NOW + 10).await, 0);
    let made: i64 =
        sqlx::query_scalar("SELECT count(DISTINCT title) FROM tasks WHERE title LIKE 'from%'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!((made, count(&pool).await), (60, 120));
    let (popup, running) = shown(&pool, NOW + 10).await;
    assert_eq!((popup.len(), running), (50, 0));
    assert!(popup[..10].iter().all(|(title, _)| want.contains(title)));
}

/// TK013: a timer that ended is shown for 12 hours, the latest first; checking takes it
/// out, and unchecking doesn't bring it back or undo what it made.
#[sqlx::test]
async fn the_popup_lasts_twelve_hours(pool: PgPool) {
    let first = with_timer_actions(&pool, "First", &["Dry"]).await;
    let (_, second) = add(&pool, "Second", None, None).await;
    begin(&pool, &first, 1, NOW - MIN).await;
    begin(&pool, &second, 2, NOW - MIN).await;
    assert_eq!(pass(&pool, NOW).await, 1);
    assert_eq!(pass(&pool, NOW + MIN).await, 1);
    let titles = async |now: i64| -> Vec<String> {
        let popup = shown(&pool, now).await.0;
        popup.into_iter().map(|(title, _)| title).collect()
    };
    assert_eq!(titles(NOW + 12 * HOUR - 1).await, ["Second", "First"]);
    assert_eq!(titles(NOW + 12 * HOUR).await, ["Second"]);
    assert_eq!(titles(NOW + 12 * HOUR + MIN).await, [""; 0]);
    for completed in [true, false] {
        set(&pool, &first, completed, "", NOW + HOUR).await.unwrap();
        assert_eq!(titles(NOW + HOUR).await, ["Second"], "{completed}");
        assert_eq!(timer(&pool, &first).await, stopped(1));
    }
    assert_eq!(made(&pool, &["First", "Second"]).await.len(), 1);
}

/// TK013: checking a parent, plain or repeating, stops its timer and those of the
/// subtasks completed with it; unchecking starts none. A replayed check of a repeating
/// task, and one that is refused, leave the timers running.
#[sqlx::test]
async fn checking_a_parent_stops_all_timers(pool: PgPool) {
    let (plain_id, plain) = add(&pool, "Plain", None, None).await;
    let (repeating_id, repeating) = recurring(&pool, "Repeating", "2026-11-09").await;
    for (id, parent, due) in [
        (plain_id, &plain, ""),
        (repeating_id, &repeating, "2026-11-09"),
    ] {
        let (_, a) = sub(&pool, id, "A", 1).await;
        let (_, b) = sub(&pool, id, "B", 2).await;
        let all = [parent, &a, &b];
        for task in all {
            act(&pool, task, "timer_ended", &[("1", "never")]).await;
            begin(&pool, task, 5, NOW).await;
        }
        // Refused: the subtasks are open and not confirmed.
        let unconfirmed = Check {
            completed: true,
            complete_subtasks: false,
            shown_due: due,
            zone: "UTC",
        };
        let r = set_completed_with(&pool, parent, &unconfirmed, Some(NOW)).await;
        assert_eq!(code(&r), "subtask_open");
        assert_eq!(shown(&pool, NOW).await.1, 3);
        // A subtask alone stops only its own.
        set(&pool, &b, true, "", NOW).await.unwrap();
        assert_eq!(shown(&pool, NOW).await.1, 2);
        set(&pool, &b, false, "", NOW).await.unwrap();
        begin(&pool, &b, 5, NOW).await;
        set(&pool, parent, true, due, NOW).await.unwrap();
        for task in all {
            assert_eq!(timer(&pool, task).await, stopped(5), "{due:?}");
        }
        set(&pool, parent, false, due, NOW + 10).await.unwrap();
        assert_eq!(shown(&pool, NOW).await, (vec![], 0));
        assert_eq!(pass(&pool, NOW + HOUR).await, 0);
    }
    assert!(
        made(&pool, &["Plain", "Repeating", "A", "B"])
            .await
            .is_empty()
    );
    // Moved on to the 16th; then the timers run when the old check comes again.
    set(&pool, &repeating, true, "2026-11-09", NOW)
        .await
        .unwrap();
    begin(&pool, &repeating, 5, NOW).await;
    set(&pool, &repeating, true, "2026-11-09", NOW)
        .await
        .unwrap();
    assert_eq!(shown(&pool, NOW).await.1, 1);
    // No room for what checking makes: the check is refused and the timer goes on.
    act(&pool, &repeating, "completed", &[("", "x #a/b/c"); 1]).await;
    seed(&pool, 500 - active_count(&pool).await, "x").await;
    let r = set(&pool, &repeating, true, "2026-11-16", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(shown(&pool, NOW).await.1, 1);
}

/// TK013 with TK012: starting the timer of a task that a check made is a change, so
/// unchecking keeps that task and its timer; an untouched one is removed.
#[sqlx::test]
async fn a_started_timer_keeps_a_created_task(pool: PgPool) {
    let (_, task) = add(&pool, "Wash", None, None).await;
    act(&pool, &task, "completed", &[("1", "Dry"), ("1", "Fold")]).await;
    set(&pool, &task, true, "", NOW).await.unwrap();
    let dry: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'Dry'")
        .fetch_one(&pool)
        .await
        .unwrap();
    begin(&pool, &dry, 5, NOW).await;
    set(&pool, &task, false, "", NOW).await.unwrap();
    let left = made(&pool, &["Wash"]).await;
    assert_eq!(left, [("Dry".to_owned(), Some("2026-11-09".to_owned()))]);
    assert_eq!(pass(&pool, NOW + 5 * MIN).await, 1);
}

/// TK013: deleting a task with running timers (its own and a subtask's) and Undo: the
/// lengths and actions are back, the timers stopped.
#[sqlx::test]
async fn undo_of_a_deletion_brings_back_the_length(pool: PgPool) {
    let (id, task) = add(&pool, "Wash", None, None).await;
    let (_, child) = sub(&pool, id, "Sort", 1).await;
    for (task, minutes, title) in [(&task, 90, "Dry #a"), (&child, 7, "Count")] {
        act(&pool, task, "timer_ended", &[("1", title)]).await;
        begin(&pool, task, minutes, NOW).await;
    }
    let token = delete_task(&pool, &task).await.unwrap();
    assert_eq!(pass(&pool, NOW + 2 * HOUR).await, 0);
    undo_delete_task(&pool, &token, None).await.unwrap();
    for (task, minutes, title) in [(&task, 90, "Dry #a"), (&child, 7, "Count")] {
        assert_eq!(timer(&pool, task).await, stopped(minutes));
        let detail = get_detail(&pool, task).await.unwrap();
        assert_eq!(detail.timer_minutes, Some(minutes));
        assert_eq!(detail.timer_actions[0].text, title);
        assert!(detail.actions.is_empty());
    }
    assert_eq!(pass(&pool, NOW + 2 * HOUR).await, 0);
    assert_eq!(count(&pool).await, 2);
}
