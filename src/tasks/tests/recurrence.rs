//! Database tests for recurring tasks (TK001-A11/A12, TK003, TK004;
//! `design/recurrence.md`) against `service::create`, `service::set_completed`,
//! `edit::update_dates` and `list::list`. Pure arithmetic is in
//! `recurrence_unit.rs`, HTTP checks in `http/recurrence.rs`.
//!
//! "Now" is [`NOW`], Sunday 2026-11-08 12:00 UTC, and the zone is UTC.

use sqlx::PgPool;

use super::{NOW, at, bounded, count, handle_of};
use crate::tasks::{
    edit::{get_detail, update_dates},
    error::TaskError,
    list::list,
    recurrence::RecurFields,
    service::{NewTask, create, set_completed},
    views::View,
};

/// The six rule fields: recur, n, unit, weekday, month, day.
fn rf(f: [&'static str; 6]) -> RecurFields<'static> {
    RecurFields {
        recur: f[0],
        n: f[1],
        unit: f[2],
        weekday: f[3],
        month: f[4],
        day: f[5],
        until: "",
    }
}

const WEEKLY_MON: [&str; 6] = ["weekly", "", "", "1", "", ""];
const EVERY_7_DAYS: [&str; 6] = ["interval", "7", "day", "", "", ""];

/// Creates a task with a rule and returns its handle.
async fn make(
    pool: &PgPool,
    due: &str,
    start: &str,
    fields: [&'static str; 6],
) -> Result<String, TaskError> {
    let new = NewTask {
        title: "recurring",
        due,
        start,
        tags: "",
        recur: rf(fields),
        remind: "",
    };
    let id = create(pool, &new, Some(NOW)).await?;
    Ok(handle_of(pool, id).await)
}

/// What the tests look at: due, start, completed_at, last_completed_at, previous
/// due, previous start, anchor, active.
type State = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<bool>,
);

/// One `task_recurrence` row: kind, n, unit, weekday, month, day, anchor, active.
type RuleRow = (
    String,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
    String,
    bool,
);

async fn state(pool: &PgPool, handle: &str) -> State {
    sqlx::query_as(
        "SELECT t.due_date::text, t.start_date::text, t.completed_at::text,
                t.last_completed_at::text, r.prev_due_date::text, r.prev_start_date::text,
                r.anchor::text, r.active
           FROM tasks t LEFT JOIN task_recurrence r ON r.task_id = t.id
          WHERE t.public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn rule_rows(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM task_recurrence")
        .fetch_one(pool)
        .await
        .unwrap()
}

fn s(text: &str) -> Option<String> {
    Some(text.to_owned())
}

async fn check(pool: &PgPool, handle: &str, shown: &str, now: i64) {
    set_completed(pool, handle, true, shown, "UTC", Some(now))
        .await
        .unwrap();
}

async fn uncheck(pool: &PgPool, handle: &str, now: i64) {
    set_completed(pool, handle, false, "", "UTC", Some(now))
        .await
        .unwrap();
}

fn code<T: std::fmt::Debug>(r: Result<T, TaskError>) -> &'static str {
    r.unwrap_err().code()
}

/// TK001: each kind is stored with its parameters and the due date as anchor.
#[sqlx::test]
async fn every_kind_is_stored_with_its_anchor(pool: PgPool) {
    let cases: [([&str; 6], &str); 7] = [
        (WEEKLY_MON, "weekly"),
        (["monthly_day", "", "", "", "", "31"], "monthly_day"),
        (["monthly_first", "", "", "", "", ""], "monthly_first"),
        (["monthly_last", "", "", "", "", ""], "monthly_last"),
        (["yearly", "", "", "", "2", "29"], "yearly"),
        (EVERY_7_DAYS, "interval"),
        (["after_done", "3", "month", "", "", ""], "after_done"),
    ];
    for (i, (fields, kind)) in cases.into_iter().enumerate() {
        let due = format!("2026-12-{:02}", i + 1);
        let h = make(&pool, &due, "", fields).await.unwrap();
        let row: RuleRow = sqlx::query_as(
            "SELECT r.kind, r.n, r.unit, r.weekday, r.month, r.day, r.anchor::text, r.active
                   FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
                  WHERE t.public_id = $1::uuid",
        )
        .bind(&h)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(row.0, kind);
        assert_eq!(row.6, due, "{kind}");
        assert!(row.7);
        let want = match kind {
            "weekly" => (None, None, s("1"), None, None),
            "monthly_day" => (None, None, None, None, Some(31)),
            "yearly" => (None, None, None, Some(2), Some(29)),
            "interval" => (Some(7), s("day"), None, None, None),
            "after_done" => (Some(3), s("month"), None, None, None),
            _ => (None, None, None, None, None),
        };
        assert_eq!((row.1, row.2, row.3, row.4, row.5), want, "{kind}");
        let st = state(&pool, &h).await;
        assert_eq!((st.2, st.3), (None, None), "{kind}");
    }
    // A task without a rule has no row.
    let id = create(
        &pool,
        &NewTask {
            title: "plain",
            due: "2026-12-20",
            start: "",
            tags: "",
            recur: Default::default(),
            remind: "",
        },
        Some(NOW),
    )
    .await
    .unwrap();
    assert_eq!(rule_rows(&pool).await, 7, "{id}");
}

/// TK001-A11: invalid input or a rule without a due date writes nothing, not
/// even a task.
#[sqlx::test]
async fn invalid_rules_write_nothing(pool: PgPool) {
    let bad: [(&str, [&'static str; 6], &str); 14] = [
        (
            "2026-12-01",
            ["interval", "0", "day", "", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["interval", "-1", "day", "", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["interval", "99999999999", "day", "", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["interval", "\u{663}", "day", "", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["interval", "3", "year", "", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["weekly", "", "", "8", "", ""],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["monthly_day", "", "", "", "", "32"],
            "recur_invalid",
        ),
        (
            "2026-12-01",
            ["yearly", "", "", "", "2", "30"],
            "recur_invalid",
        ),
        ("2026-12-01", ["bogus", "", "", "", "", ""], "recur_invalid"),
        (
            "2026-12-01",
            ["weekly", "3", "day", "1", "", ""],
            "recur_invalid",
        ),
        ("2026-12-01", ["", "3", "", "", "", ""], "recur_invalid"),
        ("", WEEKLY_MON, "recur_needs_due"),
        ("", EVERY_7_DAYS, "recur_needs_due"),
        ("", ["", "3", "", "", "", ""], "recur_invalid"),
    ];
    for (due, fields, want) in bad {
        assert_eq!(code(make(&pool, due, "", fields).await), want, "{fields:?}");
    }
    assert_eq!(count(&pool).await, 0);
    assert_eq!(rule_rows(&pool).await, 0);
}

/// TK003: checking moves the task on, keeps it active and stores the undo data.
#[sqlx::test]
async fn check_moves_the_task_to_the_next_occurrence(pool: PgPool) {
    // Weekly on Monday, due Monday 2026-11-02 (overdue on Sunday 11-08).
    let h = make(&pool, "2026-11-02", "", WEEKLY_MON).await.unwrap();
    check(&pool, &h, "2026-11-02", NOW).await;
    let st = state(&pool, &h).await;
    assert_eq!(st.0, s("2026-11-09"));
    assert_eq!(st.2, None, "completed_at stays null");
    assert!(st.3.is_some(), "last_completed_at set");
    assert_eq!(st.4, s("2026-11-02"));
    assert_eq!(st.6, s("2026-11-02"), "anchor unchanged");
    assert_eq!(st.7, Some(true));
}

/// TK003: a start date keeps its distance to the due date.
#[sqlx::test]
async fn the_start_date_keeps_its_distance(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "2026-11-07", EVERY_7_DAYS)
        .await
        .unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    let st = state(&pool, &h).await;
    assert_eq!((st.0, st.1), (s("2026-11-17"), s("2026-11-14")));
    assert_eq!((st.4, st.5), (s("2026-11-10"), s("2026-11-07")));
    // No start date stays none.
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    let st = state(&pool, &h).await;
    assert_eq!((st.0, st.1, st.5), (s("2026-11-17"), None, None));
}

/// TK003 replay: a second identical check (same shown due date) moves it once.
#[sqlx::test]
async fn a_replayed_check_moves_the_task_once(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    let first = state(&pool, &h).await;
    check(&pool, &h, "2026-11-10", NOW + 5).await;
    check(&pool, &h, "2026-11-10", NOW + 90_000).await;
    assert_eq!(state(&pool, &h).await, first);
}

/// TK003: a shown due date that is not the stored one, or none, changes nothing
/// and is not an error.
#[sqlx::test]
async fn a_mismatching_shown_due_date_changes_nothing(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "2026-11-09", EVERY_7_DAYS)
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    for shown in [
        "",
        "2026-11-09",
        "2026-11-11",
        "2026-11-17",
        "garbage",
        "2026-11-10x",
        "2026-02-30",
        "\u{0}",
        " ",
    ] {
        check(&pool, &h, shown, NOW).await;
        assert_eq!(state(&pool, &h).await, before, "{shown:?}");
    }
}

/// TK003: after a check the task shows in the completed-today area with the due
/// date it had, and in the active list with the new one.
#[sqlx::test]
async fn completed_today_includes_the_task_with_its_old_due_date(pool: PgPool) {
    let h = make(&pool, "2026-11-08", "", EVERY_7_DAYS).await.unwrap();
    let other = make(&pool, "2026-11-30", "", WEEKLY_MON).await.unwrap();
    check(&pool, &h, "2026-11-08", NOW).await;
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    let done: Vec<_> = l.completed.iter().filter(|t| t.id == h).collect();
    assert_eq!(done.len(), 1, "{:?}", l.completed);
    assert_eq!(done[0].due_date.as_deref(), Some("2026-11-08"));
    let active: Vec<_> = l.active.iter().filter(|t| t.id == h).collect();
    assert_eq!(active.len(), 1);
    assert_eq!(active[0].due_date.as_deref(), Some("2026-11-15"));
    assert!(active[0].recurrence.is_some());
    // The unchecked recurring task is only active.
    assert!(l.completed.iter().all(|t| t.id != other));
    // Another day: no longer completed today.
    let l = list(&pool, View::All, "UTC", Some(NOW + 86_400))
        .await
        .unwrap();
    assert!(l.completed.iter().all(|t| t.id != h));
    assert!(l.active.iter().any(|t| t.id == h));
}

/// TK003: unchecking on the same day restores the previous dates and clears the
/// undo data; a repeat does nothing.
#[sqlx::test]
async fn uncheck_restores_the_previous_dates_on_the_same_day(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "2026-11-07", EVERY_7_DAYS)
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    check(&pool, &h, "2026-11-10", NOW).await;
    uncheck(&pool, &h, NOW + 60).await;
    let st = state(&pool, &h).await;
    assert_eq!(
        (st.0.clone(), st.1.clone()),
        (s("2026-11-10"), s("2026-11-07"))
    );
    assert_eq!(
        (st.2.clone(), st.3.clone(), st.4.clone(), st.5.clone()),
        (None, None, None, None)
    );
    assert_eq!(st, before);
    uncheck(&pool, &h, NOW + 120).await;
    assert_eq!(state(&pool, &h).await, before);
    let l = list(&pool, View::All, "UTC", Some(NOW + 60)).await.unwrap();
    assert!(l.completed.iter().all(|t| t.id != h));
}

/// TK003: unchecking on a later day changes nothing (only the latest completion
/// of today can be undone).
#[sqlx::test]
async fn uncheck_on_another_day_changes_nothing(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    let moved = state(&pool, &h).await;
    uncheck(&pool, &h, NOW + 86_400).await;
    assert_eq!(state(&pool, &h).await, moved);
}

/// TK003: unchecking a recurring task that was never checked changes nothing.
#[sqlx::test]
async fn uncheck_of_an_unchecked_recurring_task_changes_nothing(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    let before = state(&pool, &h).await;
    uncheck(&pool, &h, NOW).await;
    assert_eq!(state(&pool, &h).await, before);
}

/// TK003 / A12: a rule whose next date passes 2100-12-31 ends: the task is
/// completed like a normal one, the rule is kept but inactive; unchecking makes
/// it active and revives the rule.
#[sqlx::test]
async fn an_ended_rule_completes_the_task_and_uncheck_revives_it(pool: PgPool) {
    let h = make(&pool, "2100-06-01", "", ["yearly", "", "", "", "6", "1"])
        .await
        .unwrap();
    check(&pool, &h, "2100-06-01", NOW).await;
    let st = state(&pool, &h).await;
    assert!(st.2.is_some(), "completed");
    assert_eq!(st.0, s("2100-06-01"), "due date unchanged");
    assert_eq!(st.7, Some(false), "rule inactive");
    // A repeated check changes nothing (plain check keeps completed_at).
    check(&pool, &h, "2100-06-01", NOW + 10).await;
    assert_eq!(state(&pool, &h).await, st);
    // Inactive rules are not shown in lists.
    let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
    assert!(
        l.completed
            .iter()
            .any(|t| t.id == h && t.recurrence.is_none())
    );
    uncheck(&pool, &h, NOW + 60).await;
    let st = state(&pool, &h).await;
    assert_eq!((st.2, st.7), (None, Some(true)));
    assert_eq!(st.0, s("2100-06-01"));
}

/// A12: a daily rule anchored in 2000 and due in 2100 ends after one check.
#[sqlx::test]
async fn a_rule_at_the_end_of_the_range_ends_quickly(pool: PgPool) {
    let h = make(
        &pool,
        "2100-12-31",
        "",
        ["interval", "1", "day", "", "", ""],
    )
    .await
    .unwrap();
    let started = std::time::Instant::now();
    check(&pool, &h, "2100-12-31", NOW).await;
    assert!(started.elapsed().as_secs() < 5);
    assert!(state(&pool, &h).await.2.is_some());
}

/// TK004: changing the rule or the due date re-anchors and clears the undo data
/// and `last_completed_at`; saving identical values keeps them.
#[sqlx::test]
async fn editing_the_rule_or_dates_re_anchors_and_clears_undo(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    let moved = state(&pool, &h).await;
    assert_eq!(moved.4, s("2026-11-10"));
    // Same values: nothing changes.
    update_dates(&pool, &h, "2026-11-17", "", &rf(EVERY_7_DAYS), "")
        .await
        .unwrap();
    assert_eq!(state(&pool, &h).await, moved);
    // A new due date re-anchors.
    let d = update_dates(&pool, &h, "2026-11-20", "", &rf(EVERY_7_DAYS), "")
        .await
        .unwrap();
    assert_eq!(d.due_date.as_deref(), Some("2026-11-20"));
    assert!(d.recurrence.is_some());
    let st = state(&pool, &h).await;
    assert_eq!(
        (st.0, st.3, st.4, st.5, st.6),
        (s("2026-11-20"), None, None, None, s("2026-11-20"))
    );
    // The undo is gone: unchecking changes nothing.
    uncheck(&pool, &h, NOW + 10).await;
    assert_eq!(state(&pool, &h).await.0, s("2026-11-20"));
    // A changed rule re-anchors too.
    check(&pool, &h, "2026-11-20", NOW).await;
    update_dates(&pool, &h, "2026-11-27", "", &rf(WEEKLY_MON), "")
        .await
        .unwrap();
    let st = state(&pool, &h).await;
    assert_eq!(
        (st.3, st.4, st.6, st.7),
        (None, None, s("2026-11-27"), Some(true))
    );
    let kind: String = sqlx::query_scalar("SELECT kind FROM task_recurrence")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(kind, "weekly");
}

/// TK004: adding a rule to a plain task and removing it again.
#[sqlx::test]
async fn a_rule_can_be_added_and_removed(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", ["", "", "", "", "", ""])
        .await
        .unwrap();
    assert_eq!(rule_rows(&pool).await, 0);
    let d = update_dates(&pool, &h, "2026-11-10", "", &rf(WEEKLY_MON), "")
        .await
        .unwrap();
    assert_eq!(d.recurrence.unwrap().kind, "weekly");
    assert_eq!(rule_rows(&pool).await, 1);
    let d = update_dates(
        &pool,
        &h,
        "2026-11-10",
        "",
        &rf(["", "", "", "", "", ""]),
        "",
    )
    .await
    .unwrap();
    assert!(d.recurrence.is_none());
    assert_eq!(rule_rows(&pool).await, 0);
    // Without a rule, a check completes the task.
    check(&pool, &h, "2026-11-10", NOW).await;
    assert!(state(&pool, &h).await.2.is_some());
    // Clearing the due date together with removing the rule is allowed.
    let h2 = make(&pool, "2026-11-10", "", WEEKLY_MON).await.unwrap();
    let d = update_dates(&pool, &h2, "", "", &rf(["", "", "", "", "", ""]), "")
        .await
        .unwrap();
    assert_eq!((d.due_date, d.recurrence), (None, None));
}

/// TK004 / A11: clearing the due date of a task with a rule, and invalid rules,
/// are refused and write nothing.
#[sqlx::test]
async fn refused_edits_change_nothing(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "2026-11-05", WEEKLY_MON)
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    assert_eq!(
        code(update_dates(&pool, &h, "", "", &rf(WEEKLY_MON), "").await),
        "recur_needs_due"
    );
    for fields in [
        ["interval", "0", "day", "", "", ""],
        ["weekly", "", "", "9", "", ""],
        ["yearly", "", "", "", "2", "30"],
        ["nope", "", "", "", "", ""],
        ["weekly", "1", "", "1", "", ""],
    ] {
        assert_eq!(
            code(update_dates(&pool, &h, "2026-12-01", "", &rf(fields), "").await),
            "recur_invalid",
            "{fields:?}"
        );
    }
    assert_eq!(state(&pool, &h).await, before);
}

/// TK003: ten parallel identical checks move the task once.
#[sqlx::test]
async fn parallel_identical_checks_move_the_task_once(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "", EVERY_7_DAYS).await.unwrap();
    let results = bounded(async {
        let mut set = tokio::task::JoinSet::new();
        for _ in 0..10 {
            let pool = pool.clone();
            let h = h.clone();
            set.spawn(async move {
                set_completed(&pool, &h, true, "2026-11-10", "UTC", Some(NOW)).await
            });
        }
        let mut out = Vec::new();
        while let Some(r) = set.join_next().await {
            out.push(r.unwrap());
        }
        out
    })
    .await;
    assert!(results.iter().all(|r| r.is_ok()), "{results:?}");
    let st = state(&pool, &h).await;
    assert_eq!((st.0, st.2, st.4), (s("2026-11-17"), None, s("2026-11-10")));
}

/// The stored weekdays of the only rule.
async fn stored_weekdays(pool: &PgPool) -> Option<String> {
    sqlx::query_scalar("SELECT weekday FROM task_recurrence")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// TK001/TK003: a rule on several weekdays is stored as its digits and moves to the
/// nearest of its days; `12345` skips the weekend and `1234567` is every day.
#[sqlx::test]
async fn several_weekdays_are_stored_and_followed(pool: PgPool) {
    // 2026-11-09 is a Monday.
    let h = make(&pool, "2026-11-09", "", ["weekly", "", "", "135", "", ""])
        .await
        .unwrap();
    assert_eq!(stored_weekdays(&pool).await, s("135"));
    for (shown, want) in [
        ("2026-11-09", "2026-11-11"),
        ("2026-11-11", "2026-11-13"),
        ("2026-11-13", "2026-11-16"),
    ] {
        check(&pool, &h, shown, NOW).await;
        assert_eq!(state(&pool, &h).await.0, s(want));
    }
    for (days, want) in [("12345", "2026-11-16"), ("1234567", "2026-11-14")] {
        let fields = rf(["weekly", "", "", days, "", ""]);
        let d = update_dates(&pool, &h, "2026-11-13", "", &fields, "")
            .await
            .unwrap();
        assert_eq!(d.recurrence.unwrap().weekday.as_deref(), Some(days));
        assert_eq!(stored_weekdays(&pool).await, s(days));
        check(&pool, &h, "2026-11-13", NOW).await;
        assert_eq!(state(&pool, &h).await.0, s(want), "{days}");
    }
}

/// TK001-A11: hostile weekday lists are refused on create and on update and write
/// nothing.
#[sqlx::test]
async fn hostile_weekdays_write_nothing(pool: PgPool) {
    let huge: &'static str = "1".repeat(1_000_000).leak();
    let hostile = [
        "",
        "0",
        "8",
        "31",
        "11",
        "1,3",
        "1 3",
        "-1",
        "01",
        "12345678",
        "\u{661}",
        "1\u{663}",
        "1\x003",
        "1' OR '1'='1",
        huge,
    ];
    for days in hostile {
        let fields = ["weekly", "", "", days, "", ""];
        assert_eq!(
            code(make(&pool, "2026-12-01", "", fields).await),
            "recur_invalid",
            "{days:.20}"
        );
    }
    assert_eq!((count(&pool).await, rule_rows(&pool).await), (0, 0));

    let h = make(&pool, "2026-11-11", "", ["weekly", "", "", "135", "", ""])
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    for days in hostile {
        let fields = rf(["weekly", "", "", days, "", ""]);
        assert_eq!(
            code(update_dates(&pool, &h, "2026-12-01", "", &fields, "").await),
            "recur_invalid",
            "{days:.20}"
        );
    }
    assert_eq!(state(&pool, &h).await, before);
    assert_eq!(stored_weekdays(&pool).await, s("135"));
}

/// TK001-A11: the database refuses weekdays that the code cannot read.
#[sqlx::test]
async fn the_database_checks_weekdays(pool: PgPool) {
    make(&pool, "2026-11-09", "", WEEKLY_MON).await.unwrap();
    let write = async |days: Option<&str>| {
        sqlx::query("UPDATE task_recurrence SET weekday = $1")
            .bind(days)
            .execute(&pool)
            .await
    };
    for good in ["7", "17", "135", "1234567"] {
        write(Some(good)).await.unwrap();
    }
    for bad in [
        None,
        Some(""),
        Some("0"),
        Some("8"),
        Some("31"),
        Some("11"),
        Some("1,3"),
        Some("1 3"),
        Some(" 1"),
        Some("1\n"),
        Some("1\n2"),
    ] {
        let error = write(bad).await.expect_err(&format!("{bad:?} stored"));
        let error = error.into_database_error().expect("database error");
        assert_eq!(
            error.constraint(),
            Some("task_recurrence_kind_parameters"),
            "{bad:?}"
        );
    }
    assert_eq!(stored_weekdays(&pool).await, s("1234567"));
    // Another kind has no weekdays.
    let other = sqlx::query("UPDATE task_recurrence SET kind = 'monthly_first'")
        .execute(&pool)
        .await;
    assert!(other.is_err());
}

/// TK001: the weekdays migration keeps existing rules: a single weekday 3 becomes
/// `3`, and a rule without a weekday stays without one.
#[sqlx::test(migrations = false)]
async fn the_weekdays_migration_keeps_existing_rules(pool: PgPool) {
    let migrator = sqlx::migrate!("./migrations");
    migrator.run_to(20261101000900, &pool).await.unwrap();
    for (title, kind, weekday) in [
        ("w", "weekly", Some(3)),
        ("m", "monthly_first", None::<i32>),
    ] {
        sqlx::query(
            "WITH t AS (INSERT INTO tasks (title, due_date) VALUES ($1, '2026-11-11') RETURNING id)
             INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
             SELECT id, $2, $3, '2026-11-11' FROM t",
        )
        .bind(title)
        .bind(kind)
        .bind(weekday)
        .execute(&pool)
        .await
        .unwrap();
    }
    migrator.run(&pool).await.unwrap();
    let rows: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT kind, weekday FROM task_recurrence ORDER BY task_id")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(
        rows,
        [("weekly".into(), s("3")), ("monthly_first".into(), None)]
    );
    // The app reads the migrated rule: the next Wednesday.
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE title = 'w'")
        .fetch_one(&pool)
        .await
        .unwrap();
    check(&pool, &h, "2026-11-11", NOW).await;
    assert_eq!(state(&pool, &h).await.0, s("2026-11-18"));
}

// ---------------------------------------------------------------------------
// The last day of a rule ("Forever or until")
// ---------------------------------------------------------------------------

/// The rule fields with the last day `until`.
fn rfu(f: [&'static str; 6], until: &'static str) -> RecurFields<'static> {
    RecurFields { until, ..rf(f) }
}

/// Creates a task with a rule that has a last day and returns its handle.
async fn make_until(
    pool: &PgPool,
    due: &str,
    fields: [&'static str; 6],
    until: &'static str,
) -> Result<String, TaskError> {
    let new = NewTask {
        title: "until",
        due,
        recur: rfu(fields, until),
        ..Default::default()
    };
    let id = create(pool, &new, Some(NOW)).await?;
    Ok(handle_of(pool, id).await)
}

/// The stored last day of the task's rule.
async fn until_of(pool: &PgPool, handle: &str) -> Option<String> {
    sqlx::query_scalar(
        "SELECT r.until::text FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          WHERE t.public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// The last day in the detail view; the task must have an active rule.
async fn detail_until(pool: &PgPool, handle: &str) -> Option<String> {
    let detail = get_detail(pool, handle).await.unwrap();
    detail.recurrence.expect("a rule").until
}

/// TK001/TK003, every kind: with the last day on the next date the check moves the
/// task on (and the check after that completes it); one day earlier the check
/// completes it at once.
#[sqlx::test]
async fn the_last_day_is_included_for_every_kind(pool: PgPool) {
    for (fields, due, next, day_before) in [
        (WEEKLY_MON, "2026-11-09", "2026-11-16", "2026-11-15"),
        (
            ["monthly_day", "", "", "", "", "31"],
            "2026-11-30",
            "2026-12-31",
            "2026-12-30",
        ),
        (
            ["monthly_first", "", "", "", "", ""],
            "2026-12-01",
            "2027-01-01",
            "2026-12-31",
        ),
        (
            ["monthly_last", "", "", "", "", ""],
            "2026-11-30",
            "2026-12-31",
            "2026-12-30",
        ),
        (
            ["yearly", "", "", "", "11", "9"],
            "2026-11-09",
            "2027-11-09",
            "2027-11-08",
        ),
        (
            ["interval", "2", "week", "", "", ""],
            "2026-11-09",
            "2026-11-23",
            "2026-11-22",
        ),
        // Counted from the day of the check, 2026-11-08.
        (
            ["after_done", "3", "day", "", "", ""],
            "2026-11-09",
            "2026-11-11",
            "2026-11-10",
        ),
    ] {
        let h = make_until(&pool, due, fields, next).await.unwrap();
        assert_eq!(until_of(&pool, &h).await, s(next), "{fields:?}");
        assert_eq!(detail_until(&pool, &h).await, s(next), "{fields:?}");
        check(&pool, &h, due, NOW).await;
        let st = state(&pool, &h).await;
        assert_eq!(
            (st.0, st.2, st.7),
            (s(next), None, Some(true)),
            "{fields:?}"
        );
        assert_eq!(until_of(&pool, &h).await, s(next), "{fields:?}");
        // Checked again on that last day: completed for good, on that date.
        let last = at(&pool, &format!("{next} 12:00+00")).await;
        check(&pool, &h, next, last).await;
        let st = state(&pool, &h).await;
        assert_eq!((st.0, st.7), (s(next), Some(false)), "{fields:?}");
        assert!(st.2.is_some(), "{fields:?}");

        let h = make_until(&pool, due, fields, day_before).await.unwrap();
        check(&pool, &h, due, NOW).await;
        let st = state(&pool, &h).await;
        assert_eq!((st.0, st.7), (s(due), Some(false)), "{fields:?}");
        assert!(st.2.is_some(), "{fields:?}");
        assert_eq!(st.3, None, "{fields:?}: not a moved-on completion");
    }
}

/// A last day on or before the due date is allowed, and the next check completes the
/// task. A last day that has passed does nothing by itself: the task is still listed
/// as active and repeating, with the last day in its row.
#[sqlx::test]
async fn a_last_day_before_the_due_date_ends_at_the_check(pool: PgPool) {
    for until in ["2026-11-09", "2026-11-08", "2026-10-01", "2000-01-01"] {
        let h = make_until(&pool, "2026-11-09", WEEKLY_MON, until)
            .await
            .unwrap();
        let l = list(&pool, View::All, "UTC", Some(NOW + 30 * 86_400))
            .await
            .unwrap();
        let row = l.active.iter().find(|t| t.id == h).expect("active");
        assert_eq!(
            row.recurrence.as_ref().unwrap().describe(),
            Some(format!("Every Monday until {until}"))
        );
        check(&pool, &h, "2026-11-09", NOW).await;
        let st = state(&pool, &h).await;
        assert!(st.2.is_some(), "{until}");
        assert_eq!(st.0, s("2026-11-09"), "{until}");
    }
}

/// TK001-A11: a bad last day, or one without a kind, writes nothing, on create and
/// on update.
#[sqlx::test]
async fn a_bad_last_day_writes_nothing(pool: PgPool) {
    const NONE: [&str; 6] = ["", "", "", "", "", ""];
    let h = make_until(&pool, "2026-11-09", WEEKLY_MON, "2026-12-31")
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    for (fields, until) in [
        (WEEKLY_MON, "x"),
        (WEEKLY_MON, "2026-11-31"),
        (WEEKLY_MON, "2026-12-1"),
        (WEEKLY_MON, "1999-12-31"),
        (WEEKLY_MON, "2101-01-01"),
        (WEEKLY_MON, "2026-12-01'; --"),
        (WEEKLY_MON, "\u{0}"),
        (NONE, "2026-12-31"),
        (NONE, "x"),
    ] {
        let made = make_until(&pool, "2026-11-09", fields, until).await;
        assert_eq!(code(made), "recur_invalid", "{until:?}");
        let saved = update_dates(&pool, &h, "2026-11-10", "", &rfu(fields, until), "").await;
        assert_eq!(code(saved), "recur_invalid", "{until:?}");
    }
    // A good last day does not replace the due date.
    let made = make_until(&pool, "", WEEKLY_MON, "2026-12-31").await;
    assert_eq!(code(made), "recur_needs_due");
    assert_eq!(count(&pool).await, 1);
    assert_eq!(state(&pool, &h).await, before);
    assert_eq!(until_of(&pool, &h).await, s("2026-12-31"));
}

/// TK004: setting, changing and removing only the last day keeps the anchor, the undo
/// dates and the completed-today state, so the latest check can still be undone.
#[sqlx::test]
async fn changing_only_the_last_day_keeps_the_rest(pool: PgPool) {
    let h = make(&pool, "2026-11-10", "2026-11-07", EVERY_7_DAYS)
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    check(&pool, &h, "2026-11-10", NOW).await;
    let moved = state(&pool, &h).await;
    assert_eq!(moved.4, s("2026-11-10"));
    assert!(moved.3.is_some());
    // Set, change, put before the due date, the same again, remove, set again.
    for until in [
        "2027-06-30",
        "2026-12-31",
        "2026-11-01",
        "2026-11-01",
        "",
        "2026-11-24",
    ] {
        let fields = rfu(EVERY_7_DAYS, until);
        let d = update_dates(&pool, &h, "2026-11-17", "2026-11-14", &fields, "")
            .await
            .unwrap();
        let want = (!until.is_empty()).then(|| until.to_owned());
        assert_eq!(d.recurrence.unwrap().until, want);
        assert_eq!(until_of(&pool, &h).await, want);
        assert_eq!(state(&pool, &h).await, moved, "{until:?}");
        let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
        assert!(l.completed.iter().any(|t| t.id == h), "{until:?}");
    }
    // Also when the reminder changes in the same save.
    let fields = rfu(EVERY_7_DAYS, "2026-11-25");
    update_dates(&pool, &h, "2026-11-17", "2026-11-14", &fields, "08:00")
        .await
        .unwrap();
    assert_eq!(state(&pool, &h).await, moved);
    uncheck(&pool, &h, NOW + 60).await;
    assert_eq!(state(&pool, &h).await, before);
    assert_eq!(until_of(&pool, &h).await, s("2026-11-25"));
}

/// TK004: a changed rule or due date together with the last day starts afresh: new
/// anchor, no undo, and the last day that was sent (none when none was sent).
#[sqlx::test]
async fn changing_the_rule_or_due_date_with_the_last_day_re_anchors(pool: PgPool) {
    let h = make_until(&pool, "2026-11-10", EVERY_7_DAYS, "2026-12-31")
        .await
        .unwrap();
    check(&pool, &h, "2026-11-10", NOW).await;
    update_dates(
        &pool,
        &h,
        "2026-11-17",
        "",
        &rfu(WEEKLY_MON, "2027-01-31"),
        "",
    )
    .await
    .unwrap();
    let st = state(&pool, &h).await;
    assert_eq!(
        (st.3, st.4, st.6, st.7),
        (None, None, s("2026-11-17"), Some(true))
    );
    assert_eq!(until_of(&pool, &h).await, s("2027-01-31"));
    // The due date alone: the same last day is sent again and stays.
    update_dates(
        &pool,
        &h,
        "2026-11-18",
        "",
        &rfu(WEEKLY_MON, "2027-01-31"),
        "",
    )
    .await
    .unwrap();
    assert_eq!(state(&pool, &h).await.6, s("2026-11-18"));
    assert_eq!(until_of(&pool, &h).await, s("2027-01-31"));
    // Another rule without a last day repeats forever.
    update_dates(&pool, &h, "2026-11-18", "", &rf(EVERY_7_DAYS), "")
        .await
        .unwrap();
    assert_eq!(until_of(&pool, &h).await, None);
    // Removing the rule removes its last day too.
    let none = rf(["", "", "", "", "", ""]);
    update_dates(&pool, &h, "2026-11-18", "", &none, "")
        .await
        .unwrap();
    assert_eq!(rule_rows(&pool).await, 0);
}

/// TK003: a rule that ended on its last day is inactive; unchecking brings the task
/// back with its rule and last day, and the next check completes it again. After
/// "Forever" is chosen the check moves it on.
#[sqlx::test]
async fn an_ended_last_day_can_be_unchecked_and_checked_again(pool: PgPool) {
    let h = make_until(&pool, "2026-11-09", WEEKLY_MON, "2026-11-15")
        .await
        .unwrap();
    let before = state(&pool, &h).await;
    for round in 0..2 {
        check(&pool, &h, "2026-11-09", NOW + round * 120).await;
        let st = state(&pool, &h).await;
        assert!(st.2.is_some());
        assert_eq!((st.0, st.7), (s("2026-11-09"), Some(false)));
        let detail = get_detail(&pool, &h).await.unwrap();
        assert!(detail.completed && detail.recurrence.is_none());
        let l = list(&pool, View::All, "UTC", Some(NOW)).await.unwrap();
        assert!(l.active.iter().all(|t| t.id != h));
        let done = l.completed.iter().filter(|t| t.id == h);
        assert_eq!(done.count(), 1);
        uncheck(&pool, &h, NOW + round * 120 + 60).await;
        assert_eq!(state(&pool, &h).await, before);
        assert_eq!(detail_until(&pool, &h).await, s("2026-11-15"));
    }
    update_dates(&pool, &h, "2026-11-09", "", &rf(WEEKLY_MON), "")
        .await
        .unwrap();
    check(&pool, &h, "2026-11-09", NOW + 600).await;
    let st = state(&pool, &h).await;
    assert_eq!((st.0, st.2), (s("2026-11-16"), None));
}

/// TK001-A11: the database refuses a last day outside the range of the date rules.
#[sqlx::test]
async fn the_database_checks_the_last_day(pool: PgPool) {
    make(&pool, "2026-11-09", "", WEEKLY_MON).await.unwrap();
    let write = async |day: Option<&str>| {
        sqlx::query("UPDATE task_recurrence SET until = $1::text::date")
            .bind(day)
            .execute(&pool)
            .await
    };
    for good in [None, Some("2000-01-01"), Some("2100-12-31")] {
        write(good).await.unwrap();
    }
    for bad in ["1999-12-31", "2101-01-01", "infinity", "-infinity"] {
        let error = write(Some(bad)).await.expect_err(bad);
        let error = error.into_database_error().expect("database error");
        assert_eq!(error.constraint(), Some("task_recurrence_until_range"));
    }
}
