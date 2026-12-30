//! Tests for task timers (TK013, `design/timer.md`): the rules of the length
//! (`timers.rs`), and starting, stopping, ending and checking. Expected values are the validation checks and
//! abuse cases of `user-stories/TK013-Task-Timer.md`. "Now" is [`NOW`], Sunday
//! 2026-11-08 12:00 UTC. HTTP checks are in `http/timers.rs`, backups in
//! `backup/tests/timers.rs`, the page in `scripts/browser-test.py`.

use super::{snapshot, tags::seed_tags};
use crate::auth::tests::data::{
    add_many, change, edit_rows, remove_rows, task_called, tasks, time,
};
use crate::clock::{self, SECOND};
use crate::tasks::{
    actions::{Action, ActionKind},
    book::records::{self as record, Task},
};
use std::collections::BTreeSet;

use super::{
    NOW, UNKNOWN, active_count, add,
    app::{
        Check, delete_task, end_timers, get_detail, rename_tag, save_actions, set_completed_with,
        start_timer, stop_timer, timers, undo_delete_task,
    },
    bounded, count, names_on, seed, seed_completed,
    subtasks::{code, recurring, sub},
    tag_count, tag_names,
};
use crate::{
    storage::file::Storage,
    tasks::{
        api::TaskDetail,
        error::TaskError,
        messages::task_error_message,
        timers::{TimerError, left_text, minutes_field, parse_minutes},
    },
};

/// One minute, hour and day in seconds.
const MIN: i64 = 60;
const HOUR: i64 = 3600;
const DAY: i64 = 86_400;

/// The stored timer: length, end, when it ended (Unix seconds) and the error code.
type Timer = (i32, Option<i64>, Option<i64>, Option<String>);

/// The timer of the task, if it has one.
async fn timer(storage: &Storage, task: &str) -> Option<Timer> {
    let timer = snapshot(storage, task).await.timer?;
    let seconds = |at: Option<i64>| at.map(|at| at.div_euclid(SECOND));
    Some((
        timer.minutes,
        seconds(timer.ends_at),
        seconds(timer.ended_at),
        timer.failed,
    ))
}

/// A timer of `minutes` that was never started or was stopped.
fn stopped(minutes: i32) -> Option<Timer> {
    Some((minutes, None, None, None))
}

/// Starts the timer at `now`; it must succeed.
pub(super) async fn begin(storage: &Storage, task: &str, minutes: i32, now: i64) -> TaskDetail {
    start_timer(storage, task, &minutes.to_string(), Some(now))
        .await
        .unwrap()
}

/// One pass at `now`; returns how many timers ended.
pub(super) async fn pass(storage: &Storage, now: i64) -> usize {
    end_timers(storage, Some(now)).await.unwrap()
}

/// Gives the task these actions (days, title) for `trigger`.
async fn act(storage: &Storage, task: &str, trigger: &str, actions: &[(&str, &str)]) {
    let lines: Vec<String> = actions
        .iter()
        .map(|(days, title)| format!("create_task\t{days}\t{title}"))
        .collect();
    save_actions(storage, task, trigger, &lines.join("\n"))
        .await
        .unwrap();
}

/// A task with one `timer_ended` action for each title; returns its handle.
async fn with_timer_actions(storage: &Storage, title: &str, made: &[&str]) -> String {
    let task = add(storage, title, None, None).await;
    let actions: Vec<(&str, &str)> = made.iter().map(|t| ("1", *t)).collect();
    act(storage, &task, "timer_ended", &actions).await;
    task
}

/// Checks or unchecks a task with its open subtasks at `now`.
pub(super) async fn set(
    storage: &Storage,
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
    set_completed_with(storage, task, &check, Some(now)).await
}

/// The titles and due dates of all tasks but `known`, in the order they were made.
async fn made(storage: &Storage, known: &[&str]) -> Vec<(String, Option<String>)> {
    let new = tasks(storage).await.into_iter().map(|(_, task)| task);
    new.filter(|task| !known.contains(&task.title.as_str()))
        .map(|task| (task.title, task.due.map(|day| day.to_string())))
        .collect()
}

/// The titles in the popup with their error codes, and the number of running timers.
async fn shown(storage: &Storage, now: i64) -> (Vec<(String, Option<String>)>, usize) {
    let status = timers(storage, Some(now)).await.unwrap();
    assert_eq!(status.now, now);
    let ended = status.ended.into_iter().map(|t| (t.title, t.failed));
    (ended.collect(), status.running.len())
}

/// Sets the stored zone of the owner.
async fn set_zone(storage: &Storage, zone: &str) {
    let zone = zone.to_owned();
    change(storage, move |book| book.remember_zone(&zone)).await;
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
#[tokio::test]
async fn start_stop_and_start_over() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let detail = stop_timer(&storage, &task).await.unwrap();
    assert_eq!(
        (detail.timer_minutes, timer(&storage, &task).await),
        (None, None)
    );
    assert_eq!(begin(&storage, &task, 5, NOW).await.timer_minutes, Some(5));
    let running = |minutes: i32, from: i64| {
        Some((minutes, Some(from + i64::from(minutes) * MIN), None, None))
    };
    assert_eq!(timer(&storage, &task).await, running(5, NOW));
    begin(&storage, &task, 1440, NOW + 10).await;
    assert_eq!(timer(&storage, &task).await, running(1440, NOW + 10));
    let listed = timers(&storage, Some(NOW)).await.unwrap();
    assert_eq!(listed.running.len(), 1);
    assert_eq!(
        (listed.running[0].task.as_str(), listed.running[0].ends_at),
        (task.as_str(), NOW + 10 + DAY)
    );
    for _ in 0..2 {
        assert_eq!(
            stop_timer(&storage, &task).await.unwrap().timer_minutes,
            Some(1440)
        );
        assert_eq!(timer(&storage, &task).await, stopped(1440));
    }
    assert_eq!(shown(&storage, NOW).await, (vec![], 0));
    // Without a given time it is the real one.
    let before = clock::now() / SECOND;
    start_timer(&storage, &task, "1", None).await.unwrap();
    let after = clock::now() / SECOND;
    let ends = timer(&storage, &task).await.unwrap().1.unwrap();
    assert!((before + MIN..=after + MIN + 1).contains(&ends));
    assert_eq!(end_timers(&storage, None).await.unwrap(), 0);
    assert!((before..=after + 5).contains(&timers(&storage, None).await.unwrap().now));
}

/// TK013: right after the start the page shows the length, not more ("1:01" for a minute).
/// Five starts, as it depends on the fraction of the second.
#[tokio::test]
async fn the_time_left_is_at_most_the_length() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    for _ in 0..5 {
        start_timer(&storage, &task, "1", None).await.unwrap();
        let status = timers(&storage, None).await.unwrap();
        let left = left_text(status.running[0].ends_at - status.now);
        assert!(left == "1:00" || left == "0:59", "{left}");
    }
}

/// TK013-A3: a wrong length, a checked task and an unknown one are refused and the
/// running timer goes on as it was.
#[tokio::test]
async fn wrong_starts_change_nothing() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    begin(&storage, &task, 5, NOW).await;
    let before = timer(&storage, &task).await;
    for raw in ["", "0", "-1", "1441", "99999999999999999999", "five", "1.5"] {
        let r = start_timer(&storage, &task, raw, Some(NOW + 60)).await;
        assert_eq!(code(&r), "timer_invalid", "{raw:?}");
    }
    for handle in [UNKNOWN, "", "1", "x' OR 1=1 --"] {
        assert_eq!(
            code(&start_timer(&storage, handle, "5", Some(NOW)).await),
            "task_gone"
        );
        assert_eq!(
            code(&stop_timer(&storage, handle).await),
            "task_gone",
            "{handle:?}"
        );
    }
    assert_eq!(timer(&storage, &task).await, before);
    let done = add(&storage, "Done", None, None).await;
    set(&storage, &done, true, "", NOW).await.unwrap();
    assert_eq!(
        code(&start_timer(&storage, &done, "5", Some(NOW)).await),
        "timer_checked"
    );
    assert_eq!(timer(&storage, &done).await, None);
}

/// TK013: not a second before the end; then once and in order, with the task's tags. A
/// second pass, or one a day later, does nothing. Starting again runs them again.
#[tokio::test]
async fn the_actions_run_once_when_the_time_is_up() {
    let storage = Storage::in_memory();
    let id = super::create_tagged(&storage, "Wash #home", "", Some(NOW))
        .await
        .unwrap();
    let task = id;
    act(
        &storage,
        &task,
        "timer_ended",
        &[("1", "Dry"), ("", "Fold #linen"), ("0", "Dry")],
    )
    .await;
    begin(&storage, &task, 5, NOW).await;
    let end = NOW + 5 * MIN;
    assert_eq!(pass(&storage, end - 1).await, 0);
    assert_eq!(
        (count(&storage).await, shown(&storage, end - 1).await.1),
        (1, 1)
    );
    assert_eq!(pass(&storage, end).await, 1);
    let want = [
        ("Dry".to_owned(), Some("2026-11-09".to_owned())),
        ("Fold".to_owned(), None),
        ("Dry".to_owned(), Some("2026-11-08".to_owned())),
    ];
    assert_eq!(made(&storage, &["Wash"]).await, want);
    let (fold, _) = task_called(&storage, "Fold").await;
    assert_eq!(names_on(&storage, &fold).await, ["home", "linen"]);
    assert_eq!(
        timer(&storage, &task).await,
        Some((5, None, Some(end), None))
    );
    for later in [0, 5, DAY] {
        assert_eq!(pass(&storage, end + later).await, 0);
    }
    assert_eq!(count(&storage).await, 4);
    assert_eq!(shown(&storage, end).await, (vec![("Wash".into(), None)], 0));
    // Starting again takes it out of the popup.
    begin(&storage, &task, 5, end + 10).await;
    assert_eq!(shown(&storage, end + 10).await, (vec![], 1));
    assert_eq!(pass(&storage, end + 10 + 5 * MIN).await, 1);
    assert_eq!(count(&storage).await, 7);
}

/// TK013-A1: a timer that ended while the server was off for days ends at the next pass,
/// once; the days count from the day it is noticed.
#[tokio::test]
async fn a_late_pass_still_runs_them() {
    let storage = Storage::in_memory();
    let task = with_timer_actions(&storage, "Wash", &["Dry"]).await;
    begin(&storage, &task, 5, NOW).await;
    assert_eq!(pass(&storage, NOW + 3 * DAY).await, 1);
    let want = [("Dry".to_owned(), Some("2026-11-12".to_owned()))];
    assert_eq!(made(&storage, &["Wash"]).await, want);
    assert_eq!(
        shown(&storage, NOW + 3 * DAY).await.0,
        [("Wash".into(), None)]
    );
    assert_eq!(pass(&storage, NOW + 3 * DAY).await, 0);
}

/// TK013: "today" is the owner's, also where it is another day than in UTC.
#[tokio::test]
async fn the_days_count_from_the_owners_today() {
    let storage = Storage::in_memory();
    // At 11:30 UTC on the 8th it is the 9th in Kiritimati; at 10:30 the 7th in Pago Pago.
    for (zone, end, want) in [
        ("Pacific/Kiritimati", NOW - 30 * MIN, "2026-11-10"),
        ("Pacific/Pago_Pago", NOW - 90 * MIN, "2026-11-08"),
    ] {
        set_zone(&storage, zone).await;
        let task = with_timer_actions(&storage, "Wash", &[zone]).await;
        begin(&storage, &task, 1, end - MIN).await;
        assert_eq!(pass(&storage, end).await, 1);
        let made = made(&storage, &["Wash"]).await;
        assert!(
            made.contains(&(zone.to_owned(), Some(want.to_owned()))),
            "{zone}: {made:?}"
        );
    }
}

/// TK013: both triggers keep their own list of up to 10 actions, and each runs only its
/// own; a renamed tag is renamed in the timer's actions too.
#[tokio::test]
async fn the_two_triggers_do_not_mix() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    act(&storage, &task, "timer_ended", &[("1", "T #old"); 10]).await;
    act(&storage, &task, "completed", &[("2", "C"); 10]).await;
    let eleven = ["create_task\t1\tx"; 11].join("\n");
    for trigger in ["completed", "timer_ended"] {
        assert_eq!(
            code(&save_actions(&storage, &task, trigger, &eleven).await),
            "action_limit"
        );
    }
    let detail = get_detail(&storage, &task).await.unwrap();
    assert_eq!((detail.actions.len(), detail.timer_actions.len()), (10, 10));
    assert!(detail.actions.iter().all(|a| a.text == "C"));
    assert!(detail.timer_actions.iter().all(|a| a.text == "T #old"));
    begin(&storage, &task, 5, NOW).await;
    assert_eq!(pass(&storage, NOW + 5 * MIN).await, 1);
    let first = made(&storage, &["Wash"]).await;
    assert!(first.len() == 10 && first.iter().all(|(title, _)| title == "T"));
    let tag = super::tag_handle(&storage, "old").await;
    rename_tag(&storage, &tag, "new").await.unwrap();
    begin(&storage, &task, 5, NOW + HOUR).await;
    set(&storage, &task, true, "", NOW + HOUR).await.unwrap();
    let all = made(&storage, &["Wash"]).await;
    assert!(all.len() == 20 && all[10..].iter().all(|(title, _)| title == "C"));
    // Unchecked: what checking made is gone, what the timer made stays.
    set(&storage, &task, false, "", NOW + HOUR).await.unwrap();
    assert_eq!(made(&storage, &["Wash"]).await, first);
    begin(&storage, &task, 5, NOW + HOUR).await;
    assert_eq!(pass(&storage, NOW + 2 * HOUR).await, 1);
    assert_eq!(tag_names(&storage).await, ["new"]);
}

/// TK013: after stopping, starting over, checking or deleting, a pass at the old end
/// runs nothing.
#[tokio::test]
async fn a_stopped_timer_does_not_end() {
    let storage = Storage::in_memory();
    let mut tasks = Vec::new();
    for title in ["Stop", "Over", "Check", "Delete"] {
        let task = with_timer_actions(&storage, title, &["never"]).await;
        begin(&storage, &task, 5, NOW).await;
        tasks.push(task);
    }
    stop_timer(&storage, &tasks[0]).await.unwrap();
    begin(&storage, &tasks[1], 5, NOW + 1).await;
    set(&storage, &tasks[2], true, "", NOW).await.unwrap();
    delete_task(&storage, &tasks[3]).await.unwrap();
    assert_eq!(pass(&storage, NOW + 5 * MIN).await, 0);
    assert_eq!(count(&storage).await, 3);
    // The one that was started over ends at its new time.
    assert_eq!(shown(&storage, NOW + 5 * MIN).await, (vec![], 1));
    assert_eq!(pass(&storage, NOW + 5 * MIN + 1).await, 1);
    assert_eq!(count(&storage).await, 4);
}

/// What runs at the same moment as a pass.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Rival {
    Pass,
    Stop,
    Over,
    Check,
}

/// TK013-A1: a pass together with another pass, stop, start over or check: before it, after
/// it and at the same moment. The actions run at most once: exactly when the pass came first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pass_at_the_same_moment() {
    let end = NOW + 5 * MIN;
    for rival in [Rival::Pass, Rival::Stop, Rival::Over, Rival::Check] {
        for (round, pass_first) in [Some(true), Some(false)]
            .into_iter()
            .chain([None; 10])
            .enumerate()
        {
            let storage = Storage::in_memory();
            let task = with_timer_actions(&storage, "Wash", &["Dry", "Fold"]).await;
            begin(&storage, &task, 5, NOW).await;
            let the_pass = {
                let storage = storage.clone();
                async move { pass(&storage, end).await }
            };
            let the_rival = {
                let (storage, task) = (storage.clone(), task.clone());
                async move {
                    match rival {
                        Rival::Pass => return pass(&storage, end).await,
                        Rival::Stop => drop(stop_timer(&storage, &task).await.unwrap()),
                        Rival::Over => drop(begin(&storage, &task, 5, end).await),
                        Rival::Check => set(&storage, &task, true, "", end).await.unwrap(),
                    }
                    0
                }
            };
            let ran = match pass_first {
                Some(true) => the_pass.await + the_rival.await,
                Some(false) => the_rival.await + the_pass.await,
                None => {
                    let both = async {
                        let (a, b) = (tokio::spawn(the_pass), tokio::spawn(the_rival));
                        a.await.unwrap() + b.await.unwrap()
                    };
                    bounded(both).await
                }
            };
            let case = format!("{rival:?} {round}, pass first: {pass_first:?}");
            match (rival, pass_first) {
                (Rival::Pass, _) => assert_eq!(ran, 1, "{case}"),
                (_, Some(first)) => assert_eq!(ran, usize::from(first), "{case}"),
                (_, None) => assert!(ran <= 1, "{case}"),
            }
            assert_eq!(count(&storage).await, 1 + 2 * ran, "{case}");
            let want = match rival {
                Rival::Pass => Some((5, None, Some(end), None)),
                Rival::Over => Some((5, Some(end + 5 * MIN), None, None)),
                Rival::Stop | Rival::Check => stopped(5),
            };
            assert_eq!(timer(&storage, &task).await, want, "{case}");
        }
    }
}

/// TK013-A1: when a later action is refused, nothing of the earlier ones stays (no task,
/// no tag), the timer ends with the code and isn't tried again; the other timers go on.
#[tokio::test]
async fn refused_actions_leave_nothing() {
    let storage = Storage::in_memory();
    seed_tags(&storage, 99, "n").await;
    let long_ago = time("2026-01-01 00:00:00Z");
    edit_rows(
        &storage,
        |book| &mut book.tags,
        move |tag| tag.created_at = long_ago,
    )
    .await;
    let full = with_timer_actions(&storage, "Full", &["Dry #new1", "Fold #new2"]).await;
    let next = with_timer_actions(&storage, "Next", &["Iron"]).await;
    begin(&storage, &full, 5, NOW).await;
    begin(&storage, &next, 5, NOW + 1).await;
    let end = NOW + 6 * MIN;
    assert_eq!(pass(&storage, end).await, 2);
    assert_eq!(made(&storage, &["Full", "Next"]).await.len(), 1);
    assert_eq!(tag_count(&storage).await, 99);
    let failed = Some("tag_limit".to_owned());
    assert_eq!(
        timer(&storage, &full).await,
        Some((5, None, Some(end), failed.clone()))
    );
    let popup = shown(&storage, end).await;
    assert_eq!(
        popup,
        (vec![("Next".into(), None), ("Full".into(), failed)], 0)
    );
    remove_rows(&storage, |book| &mut book.tags, |_| true).await;
    assert_eq!(pass(&storage, end + 5).await, 0);
    // With room again, starting it again runs them and the reason is gone.
    begin(&storage, &full, 5, end).await;
    assert_eq!(pass(&storage, end + 5 * MIN).await, 1);
    assert_eq!(timer(&storage, &full).await.unwrap().3, None);
    assert_eq!(made(&storage, &["Full", "Next"]).await.len(), 3);
}

/// TK013-A1: the limits on tasks to the last place: the 500th active and the 2000th task
/// are made, the next is refused. The task stays active, so it frees no place.
#[tokio::test]
async fn the_task_limits() {
    let storage = Storage::in_memory();
    let task = with_timer_actions(&storage, "Wash", &["Dry", "Fold"]).await;
    seed(&storage, 498, "x").await;
    let run = async |now: i64| {
        begin(&storage, &task, 5, now).await;
        assert_eq!(pass(&storage, now + 5 * MIN).await, 1);
        timer(&storage, &task).await.unwrap().3
    };
    assert_eq!(run(NOW).await.as_deref(), Some("task_limit"));
    assert_eq!(active_count(&storage).await, 499);
    act(&storage, &task, "timer_ended", &[("1", "Dry")]).await;
    assert_eq!(run(NOW + HOUR).await, None);
    assert_eq!(active_count(&storage).await, 500);
    assert_eq!(run(NOW + 2 * HOUR).await.as_deref(), Some("task_limit"));
    assert_eq!(active_count(&storage).await, 500);
    // Without actions the limit doesn't matter.
    act(&storage, &task, "timer_ended", &[]).await;
    assert_eq!(run(NOW + 3 * HOUR).await, None);

    remove_rows(
        &storage,
        |book| &mut book.tasks,
        |task| task.title != "Wash",
    )
    .await;
    seed_completed(&storage, 1998, "y").await;
    act(
        &storage,
        &task,
        "timer_ended",
        &[("1", "Dry"), ("1", "Fold")],
    )
    .await;
    assert_eq!(run(NOW + 4 * HOUR).await.as_deref(), Some("task_total"));
    assert_eq!(count(&storage).await, 1999);
    act(&storage, &task, "timer_ended", &[("1", "Dry")]).await;
    assert_eq!(run(NOW + 5 * HOUR).await, None);
    assert_eq!(count(&storage).await, 2000);
}

/// 60 tasks whose timers have ended: `t60` first, `t1` last. Each creates a task.
async fn sixty_ended_timers(storage: &Storage) {
    let make = |i| Task {
        title: format!("t{i}"),
        timer_actions: vec![Action {
            kind: ActionKind::CreateTask,
            text: format!("from t{i}"),
            days: None,
        }],
        timer: Some(record::Timer {
            ends_at: Some((NOW - i) * SECOND),
            ..record::Timer::stopped(5)
        }),
        ..Task::default()
    };
    add_many(storage, 60, make).await;
}

/// TK013-A4: when many timers end together, the rate of new tasks per minute doesn't
/// apply: every action runs once. The popup has at most 50 lines.
#[tokio::test]
async fn many_timers_end_together() {
    let storage = Storage::in_memory();
    sixty_ended_timers(&storage).await;
    let mut ended = 0;
    for later in 0..3 {
        ended += pass(&storage, NOW + 5 * later).await;
    }
    assert_eq!((ended, count(&storage).await), (60, 120));
    let made = tasks(&storage)
        .await
        .into_iter()
        .map(|(_, task)| task.title);
    let made: BTreeSet<String> = made.filter(|title| title.starts_with("from")).collect();
    assert_eq!(made.len(), 60);
    let (popup, running) = shown(&storage, NOW + 10).await;
    assert_eq!((popup.len(), running), (50, 0));
}

/// TK013-A4: one pass ends at most 50 timers, the earliest first; the next takes the
/// rest. The rate of new tasks per minute doesn't apply. The popup has at most 50 lines.
#[tokio::test]
async fn many_timers_end_in_several_passes() {
    let storage = Storage::in_memory();
    sixty_ended_timers(&storage).await;
    assert_eq!(pass(&storage, NOW).await, 50);
    // t60 ended first, so t1 to t10 are left.
    let mut left = tasks(&storage).await;
    left.retain(|(_, task)| task.timer.as_ref().is_some_and(|t| t.ends_at.is_some()));
    left.sort_by_key(|(_, task)| -task.timer.as_ref().unwrap().ends_at.unwrap());
    let left: Vec<String> = left.into_iter().map(|(_, task)| task.title).collect();
    let want: Vec<String> = (1..=10).map(|n| format!("t{n}")).collect();
    assert_eq!(left, want);
    assert_eq!(pass(&storage, NOW + 5).await, 10);
    assert_eq!(pass(&storage, NOW + 10).await, 0);
    let made = tasks(&storage)
        .await
        .into_iter()
        .map(|(_, task)| task.title);
    let made: BTreeSet<String> = made.filter(|title| title.starts_with("from")).collect();
    let made = made.len();
    assert_eq!((made, count(&storage).await), (60, 120));
    let (popup, running) = shown(&storage, NOW + 10).await;
    assert_eq!((popup.len(), running), (50, 0));
    assert!(popup[..10].iter().all(|(title, _)| want.contains(title)));
}

/// TK013: a timer that ended is shown for 12 hours, the latest first; checking takes it
/// out, and unchecking doesn't bring it back or undo what it made.
#[tokio::test]
async fn the_popup_lasts_twelve_hours() {
    let storage = Storage::in_memory();
    let first = with_timer_actions(&storage, "First", &["Dry"]).await;
    let second = add(&storage, "Second", None, None).await;
    begin(&storage, &first, 1, NOW - MIN).await;
    begin(&storage, &second, 2, NOW - MIN).await;
    assert_eq!(pass(&storage, NOW).await, 1);
    assert_eq!(pass(&storage, NOW + MIN).await, 1);
    let titles = async |now: i64| -> Vec<String> {
        let popup = shown(&storage, now).await.0;
        popup.into_iter().map(|(title, _)| title).collect()
    };
    assert_eq!(titles(NOW + 12 * HOUR - 1).await, ["Second", "First"]);
    assert_eq!(titles(NOW + 12 * HOUR).await, ["Second"]);
    assert_eq!(titles(NOW + 12 * HOUR + MIN).await, [""; 0]);
    for completed in [true, false] {
        set(&storage, &first, completed, "", NOW + HOUR)
            .await
            .unwrap();
        assert_eq!(titles(NOW + HOUR).await, ["Second"], "{completed}");
        assert_eq!(timer(&storage, &first).await, stopped(1));
    }
    assert_eq!(made(&storage, &["First", "Second"]).await.len(), 1);
}

/// TK013: checking a parent, plain or repeating, stops its timer and those of the
/// subtasks completed with it; unchecking starts none. A replayed check of a repeating
/// task, and one that is refused, leave the timers running.
#[tokio::test]
async fn checking_a_parent_stops_all_timers() {
    let storage = Storage::in_memory();
    let plain = add(&storage, "Plain", None, None).await;
    let repeating = recurring(&storage, "Repeating", "2026-11-09").await;
    for (id, parent, due) in [(&plain, &plain, ""), (&repeating, &repeating, "2026-11-09")] {
        let a = sub(&storage, id, "A", 1).await;
        let b = sub(&storage, id, "B", 2).await;
        let all = [parent, &a, &b];
        for task in all {
            act(&storage, task, "timer_ended", &[("1", "never")]).await;
            begin(&storage, task, 5, NOW).await;
        }
        // Refused: the subtasks are open and not confirmed.
        let unconfirmed = Check {
            completed: true,
            complete_subtasks: false,
            shown_due: due,
            zone: "UTC",
        };
        let r = set_completed_with(&storage, parent, &unconfirmed, Some(NOW)).await;
        assert_eq!(code(&r), "subtask_open");
        assert_eq!(shown(&storage, NOW).await.1, 3);
        // A subtask alone stops only its own.
        set(&storage, &b, true, "", NOW).await.unwrap();
        assert_eq!(shown(&storage, NOW).await.1, 2);
        set(&storage, &b, false, "", NOW).await.unwrap();
        begin(&storage, &b, 5, NOW).await;
        set(&storage, parent, true, due, NOW).await.unwrap();
        for task in all {
            assert_eq!(timer(&storage, task).await, stopped(5), "{due:?}");
        }
        set(&storage, parent, false, due, NOW + 10).await.unwrap();
        assert_eq!(shown(&storage, NOW).await, (vec![], 0));
        assert_eq!(pass(&storage, NOW + HOUR).await, 0);
    }
    assert!(
        made(&storage, &["Plain", "Repeating", "A", "B"])
            .await
            .is_empty()
    );
    // Moved on to the 16th; then the timers run when the old check comes again.
    set(&storage, &repeating, true, "2026-11-09", NOW)
        .await
        .unwrap();
    begin(&storage, &repeating, 5, NOW).await;
    set(&storage, &repeating, true, "2026-11-09", NOW)
        .await
        .unwrap();
    assert_eq!(shown(&storage, NOW).await.1, 1);
    // No room for what checking makes: the check is refused and the timer goes on.
    act(&storage, &repeating, "completed", &[("", "x #a/b/c"); 1]).await;
    seed(&storage, 500 - active_count(&storage).await as i64, "x").await;
    let r = set(&storage, &repeating, true, "2026-11-16", NOW).await;
    assert_eq!(code(&r), "task_limit");
    assert_eq!(shown(&storage, NOW).await.1, 1);
}

/// TK013 with TK012: starting the timer of a task that a check made is a change, so
/// unchecking keeps that task and its timer; an untouched one is removed.
#[tokio::test]
async fn a_started_timer_keeps_a_created_task() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    act(&storage, &task, "completed", &[("1", "Dry"), ("1", "Fold")]).await;
    set(&storage, &task, true, "", NOW).await.unwrap();
    let (dry, _) = task_called(&storage, "Dry").await;
    begin(&storage, &dry, 5, NOW).await;
    set(&storage, &task, false, "", NOW).await.unwrap();
    let left = made(&storage, &["Wash"]).await;
    assert_eq!(left, [("Dry".to_owned(), Some("2026-11-09".to_owned()))]);
    assert_eq!(pass(&storage, NOW + 5 * MIN).await, 1);
}

/// TK013: deleting a task with running timers (its own and a subtask's) and Undo: the
/// lengths and actions are back, the timers stopped.
#[tokio::test]
async fn undo_of_a_deletion_brings_back_the_length() {
    let storage = Storage::in_memory();
    let task = add(&storage, "Wash", None, None).await;
    let child = sub(&storage, &task, "Sort", 1).await;
    for (task, minutes, title) in [(&task, 90, "Dry #a"), (&child, 7, "Count")] {
        act(&storage, task, "timer_ended", &[("1", title)]).await;
        begin(&storage, task, minutes, NOW).await;
    }
    let token = delete_task(&storage, &task).await.unwrap();
    assert_eq!(pass(&storage, NOW + 2 * HOUR).await, 0);
    undo_delete_task(&storage, &token, None).await.unwrap();
    for (task, minutes, title) in [(&task, 90, "Dry #a"), (&child, 7, "Count")] {
        assert_eq!(timer(&storage, task).await, stopped(minutes));
        let detail = get_detail(&storage, task).await.unwrap();
        assert_eq!(detail.timer_minutes, Some(minutes));
        assert_eq!(detail.timer_actions[0].text, title);
        assert!(detail.actions.is_empty());
    }
    assert_eq!(pass(&storage, NOW + 2 * HOUR).await, 0);
    assert_eq!(count(&storage).await, 2);
}
