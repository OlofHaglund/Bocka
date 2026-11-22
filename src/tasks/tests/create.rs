//! Database tests for creating tasks (TK001) and its abuse cases A1, A2, A5 to A10,
//! against `service::create`. HTTP-level checks (Origin, cookies, redirects) are
//! in `http/create.rs`.

use sqlx::PgPool;

use super::{
    LIST_LIMIT, NOW, active_count, add, at, backdate, bounded, complete_at, count, create, seed,
    seed_completed,
};
use crate::tasks::{
    error::TaskError,
    service::{MAX_ACTIVE_TASKS, MAX_CREATES_PER_WINDOW, MAX_TOTAL_TASKS, RATE_WINDOW_SECS},
};

/// TK001 user story: the task has the trimmed title, a `created_at`, no
/// completion and a server-generated handle.
#[sqlx::test]
async fn created_task_has_trimmed_title_time_and_handle(pool: PgPool) {
    let id = create(&pool, "  buy milk  ", "", "", None).await.unwrap();
    let (title, recent, completed, handle): (String, bool, Option<String>, String) =
        sqlx::query_as(
            "SELECT title, created_at > now() - interval '1 minute',
                    completed_at::text, public_id::text
               FROM tasks WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((title.as_str(), recent), ("buy milk", true));
    assert_eq!(completed, None);
    assert_eq!(handle.len(), 36);
    // Two tasks never share a handle.
    let id2 = create(&pool, "two", "", "", None).await.unwrap();
    assert_ne!(super::handle_of(&pool, id2).await, handle);
}

/// TK001: the `now` argument sets `created_at`.
#[sqlx::test]
async fn created_at_follows_the_now_argument(pool: PgPool) {
    let id = create(&pool, "x", "", "", Some(NOW)).await.unwrap();
    let ts: String = sqlx::query_scalar("SELECT created_at::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(ts, "2026-11-08 12:00:00+00");
}

/// TK001 validation: dates are stored (both, either, none) and `completed_at`
/// stays null.
#[sqlx::test]
async fn dates_are_stored_when_given_and_null_otherwise(pool: PgPool) {
    let cases = [
        (
            "both",
            "2026-11-20",
            "2026-11-10",
            Some("2026-11-20"),
            Some("2026-11-10"),
        ),
        ("due", " 2026-11-20 ", "", Some("2026-11-20"), None),
        ("start", "", "2026-11-10", None, Some("2026-11-10")),
        ("none", "", "  ", None, None),
        (
            "equal",
            "2026-11-20",
            "2026-11-20",
            Some("2026-11-20"),
            Some("2026-11-20"),
        ),
        (
            "min",
            "2000-01-01",
            "2000-01-01",
            Some("2000-01-01"),
            Some("2000-01-01"),
        ),
        (
            "max",
            "2100-12-31",
            "2100-12-31",
            Some("2100-12-31"),
            Some("2100-12-31"),
        ),
    ];
    for (title, due, start, want_due, want_start) in cases {
        let id = create(&pool, title, due, start, None).await.unwrap();
        let (got_due, got_start, completed): (Option<String>, Option<String>, Option<String>) =
            sqlx::query_as(
                "SELECT due_date::text, start_date::text, completed_at::text
                   FROM tasks WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(got_due.as_deref(), want_due, "{title}");
        assert_eq!(got_start.as_deref(), want_start, "{title}");
        assert_eq!(completed, None, "{title}");
    }
}

/// TK001-A1, A5: hostile titles are stored byte for byte, and the tables survive.
#[sqlx::test]
async fn hostile_titles_are_stored_verbatim(pool: PgPool) {
    let titles = [
        "<script>alert(1)</script>",
        "'); DROP TABLE tasks; --",
        "\"><img src=x onerror=1>",
        "Robert'); DROP TABLE instance;--",
    ];
    for t in titles {
        let id = create(&pool, t, "", "", None).await.unwrap();
        let stored: String = sqlx::query_scalar("SELECT title FROM tasks WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(stored, t);
    }
    assert_eq!(count(&pool).await, titles.len() as i64);
    // The tables survived the injection attempts.
    let tables: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.tables
          WHERE table_schema = 'public' AND table_name IN ('tasks', 'instance', 'sessions')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(tables, 3);
}

/// TK001-A6: invalid titles return their code and write nothing.
#[sqlx::test]
async fn invalid_titles_are_rejected_without_a_write(pool: PgPool) {
    let cases = [
        ("", "title_empty"),
        ("   ", "title_empty"),
        (&"a".repeat(201), "title_long"),
        ("a\0b", "title_chars"),
        ("a\nb", "title_chars"),
        ("\u{202E}evil", "title_chars"),
        ("\u{200B}", "title_chars"),
    ];
    for (raw, code) in cases {
        let err = create(&pool, raw, "", "", None).await.unwrap_err();
        assert_eq!(err.code(), code, "{raw:?}");
    }
    assert_eq!(count(&pool).await, 0);
}

/// TK001-A9: hostile dates in either field are refused with their code and
/// nothing is written, also for a 1 MB string.
#[sqlx::test]
async fn hostile_dates_are_rejected_without_a_write(pool: PgPool) {
    let huge = "1".repeat(1_000_000);
    let invalid = [
        "2026-02-30",
        "2026-13-01",
        "2026-1-5",
        "٢٠٢٦-٠١-٠١",
        "99999-01-01",
        "+2026-01-01",
        "2026-01-01 25:00",
        "2026-01-01\0",
        "'; DROP TABLE tasks;--",
        "<script>",
        huge.as_str(),
    ];
    for raw in invalid {
        let err = create(&pool, "t", raw, "", None).await.unwrap_err();
        assert_eq!(err.code(), "date_invalid");
        let err = create(&pool, "t", "", raw, None).await.unwrap_err();
        assert_eq!(err.code(), "date_invalid");
    }
    for raw in ["0000-01-01", "1999-12-31", "2101-01-01"] {
        let err = create(&pool, "t", raw, "", None).await.unwrap_err();
        assert_eq!(err.code(), "date_range", "{raw}");
        let err = create(&pool, "t", "", raw, None).await.unwrap_err();
        assert_eq!(err.code(), "date_range", "{raw}");
    }
    assert_eq!(count(&pool).await, 0);
}

/// TK001-A10: start after due is `date_order`, nothing written; the due date
/// error is reported before the start date error; title errors come first.
#[sqlx::test]
async fn date_order_and_error_precedence(pool: PgPool) {
    let err = create(&pool, "t", "2026-11-08", "2026-11-09", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "date_order");
    let err = create(&pool, "t", "nope", "also nope", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "date_invalid");
    let err = create(&pool, "t", "1999-01-01", "nope", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "date_range");
    let err = create(&pool, "", "nope", "", None).await.unwrap_err();
    assert_eq!(err.code(), "title_empty");
    assert_eq!(count(&pool).await, 0);
}

/// TK001-A6, A10: the database CHECKs are a second layer: 201 characters, an
/// empty title, NUL, dates outside the range and start after due are refused by
/// the table itself; none of it panics. 200 two-byte characters are fine.
#[sqlx::test]
async fn database_checks_reject_bad_rows_directly(pool: PgPool) {
    for bad in ["a".repeat(201), String::new(), "a\0b".to_string()] {
        let result = sqlx::query("INSERT INTO tasks (title) VALUES ($1)")
            .bind(&bad)
            .execute(&pool)
            .await;
        assert!(result.is_err(), "{:?}", bad.len());
    }
    for (due, start) in [
        (Some("1999-12-31"), None),
        (Some("2101-01-01"), None),
        (None, Some("1999-12-31")),
        (None, Some("2101-01-01")),
        (Some("2026-11-08"), Some("2026-11-09")),
    ] {
        let result = sqlx::query(
            "INSERT INTO tasks (title, due_date, start_date)
             VALUES ('t', $1::date, $2::date)",
        )
        .bind(due)
        .bind(start)
        .execute(&pool)
        .await;
        assert!(result.is_err(), "{due:?} {start:?}");
    }
    sqlx::query("INSERT INTO tasks (title) VALUES ($1)")
        .bind("å".repeat(200))
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 1);
}

/// The documented limits.
#[test]
fn limits_match_the_specification() {
    assert_eq!(MAX_ACTIVE_TASKS, 500);
    assert_eq!(MAX_TOTAL_TASKS, 2000);
    assert_eq!(MAX_CREATES_PER_WINDOW, 20);
    assert_eq!(RATE_WINDOW_SECS, 60);
    assert_eq!(LIST_LIMIT, 500);
}

/// All error codes of the task use cases map to the documented `?error=` values.
#[test]
fn error_codes_match_the_specification() {
    use crate::tasks::validation::TitleError;
    assert_eq!(TaskError::Title(TitleError::Empty).code(), "title_empty");
    assert_eq!(TaskError::Title(TitleError::TooLong).code(), "title_long");
    assert_eq!(TaskError::Title(TitleError::BadChars).code(), "title_chars");
    assert_eq!(TaskError::LimitReached.code(), "task_limit");
    assert_eq!(TaskError::TotalReached.code(), "task_total");
    assert_eq!(TaskError::Gone.code(), "task_gone");
    assert_eq!(TaskError::RateLimited.code(), "task_rate");
    assert_eq!(TaskError::OriginRejected.code(), "origin");
    assert_eq!(TaskError::Unauthenticated.code(), "unauthenticated");
    assert_eq!(TaskError::Internal("x".into()).code(), "server");
}

/// TK001-A7: the 500th active task is created, the 501st is `task_limit`, the
/// count stays 500.
#[sqlx::test]
async fn active_cap_allows_500_and_refuses_the_501st(pool: PgPool) {
    seed(&pool, 499, "old").await;
    create(&pool, "the 500th", "", "", None).await.unwrap();
    assert_eq!(count(&pool).await, 500);
    backdate(&pool).await;
    let err = create(&pool, "the 501st", "", "", None).await.unwrap_err();
    assert_eq!(err.code(), "task_limit");
    assert_eq!(count(&pool).await, 500);
    let none: i64 = sqlx::query_scalar("SELECT count(*) FROM tasks WHERE title = 'the 501st'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(none, 0);
}

/// TK001-A7: completed tasks do not count against the 500 active limit.
#[sqlx::test]
async fn completed_tasks_do_not_count_against_the_active_cap(pool: PgPool) {
    seed_completed(&pool, 500, "done").await;
    assert_eq!(active_count(&pool).await, 0);
    create(&pool, "new", "", "", None).await.unwrap();
    assert_eq!(count(&pool).await, 501);
    assert_eq!(active_count(&pool).await, 1);
}

/// TK001-A7: with 2000 rows in any state, creating gives `task_total`, also when
/// they are all completed, and nothing is written.
#[sqlx::test]
async fn total_limit_of_2000_counts_all_states(pool: PgPool) {
    seed_completed(&pool, 1999, "done").await;
    create(&pool, "the 2000th", "", "", None).await.unwrap();
    assert_eq!(count(&pool).await, 2000);
    backdate(&pool).await;
    let err = create(&pool, "the 2001st", "", "", None).await.unwrap_err();
    assert_eq!(err.code(), "task_total");
    assert_eq!(count(&pool).await, 2000);
}

/// task-model.md: checks run in the order total, then active limit, then rate.
#[sqlx::test]
async fn limit_check_order_is_total_then_active_then_rate(pool: PgPool) {
    // Total beats active: 2000 active tasks.
    seed(&pool, 2000, "old").await;
    let err = create(&pool, "x", "", "", None).await.unwrap_err();
    assert_eq!(err.code(), "task_total");
    // Active beats rate: 480 old plus 20 fresh ones.
    sqlx::query("DELETE FROM tasks")
        .execute(&pool)
        .await
        .unwrap();
    seed(&pool, 480, "old").await;
    for i in 0..20 {
        create(&pool, &format!("t{i}"), "", "", None).await.unwrap();
    }
    let err = create(&pool, "x", "", "", None).await.unwrap_err();
    assert_eq!(err.code(), "task_limit");
}

/// TK001-A8: the 21st creation within 60 s is `task_rate`; with the injected
/// clock creation works again after the window.
#[sqlx::test]
async fn rate_limit_is_20_per_minute(pool: PgPool) {
    for i in 0..20 {
        create(&pool, &format!("t{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
    for later in [NOW, NOW + 30, NOW + 59] {
        let err = create(&pool, "t21", "", "", Some(later)).await.unwrap_err();
        assert_eq!(err.code(), "task_rate", "now+{}", later - NOW);
    }
    assert_eq!(count(&pool).await, 20);
    create(&pool, "again", "", "", Some(NOW + 61))
        .await
        .unwrap();
    assert_eq!(count(&pool).await, 21);
}

/// TK001-A8: the window rolls: tasks created 61 s ago do not count, newer ones do.
#[sqlx::test]
async fn rate_window_is_rolling(pool: PgPool) {
    for i in 0..10 {
        create(&pool, &format!("old{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
    for i in 0..10 {
        create(&pool, &format!("new{i}"), "", "", Some(NOW + 40))
            .await
            .unwrap();
    }
    // At NOW+70 the first ten are 70 s old (outside), the second ten 30 s (inside).
    for i in 0..10 {
        create(&pool, &format!("n{i}"), "", "", Some(NOW + 70))
            .await
            .unwrap();
    }
    let err = create(&pool, "over", "", "", Some(NOW + 70))
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_rate");
}

/// TK003 (rate): checking tasks neither counts against nor frees the creation
/// rate limit: 20 created and all completed still means `task_rate`.
#[sqlx::test]
async fn completing_does_not_free_the_rate_limit(pool: PgPool) {
    for i in 0..20 {
        create(&pool, &format!("t{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
    sqlx::query("UPDATE tasks SET completed_at = to_timestamp($1)")
        .bind(NOW as f64)
        .execute(&pool)
        .await
        .unwrap();
    let err = create(&pool, "x", "", "", Some(NOW + 1)).await.unwrap_err();
    assert_eq!(err.code(), "task_rate");
}

/// TK001-A8: failed creations (validation, limits) are not counted as creations.
#[sqlx::test]
async fn rejected_creations_do_not_use_up_the_rate_window(pool: PgPool) {
    for _ in 0..30 {
        assert!(create(&pool, "", "", "", Some(NOW)).await.is_err());
        assert!(create(&pool, "t", "bad", "", Some(NOW)).await.is_err());
    }
    for i in 0..20 {
        create(&pool, &format!("t{i}"), "", "", Some(NOW))
            .await
            .unwrap();
    }
}

/// TK001-A8: 30 concurrent creations on an empty instance end with exactly 20 rows.
#[sqlx::test]
async fn concurrent_creates_respect_the_rate_limit_exactly(pool: PgPool) {
    let results = bounded(async {
        let handles: Vec<_> = (0..30)
            .map(|i| {
                let pool = pool.clone();
                tokio::spawn(async move { create(&pool, &format!("c{i}"), "", "", None).await })
            })
            .collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap());
        }
        out
    })
    .await;
    let ok = results.iter().filter(|r| r.is_ok()).count();
    let limited = results
        .iter()
        .filter(|r| matches!(r, Err(TaskError::RateLimited)))
        .count();
    assert_eq!((ok, limited), (20, 10));
    assert_eq!(count(&pool).await, 20);
}

/// TK001-A7, A8: 30 concurrent creations at 490 active tasks end with exactly
/// 500 active rows (the lock works).
#[sqlx::test]
async fn concurrent_creates_respect_the_active_cap_exactly(pool: PgPool) {
    seed(&pool, 490, "old").await;
    let results = bounded(async {
        let handles: Vec<_> = (0..30)
            .map(|i| {
                let pool = pool.clone();
                tokio::spawn(async move { create(&pool, &format!("c{i}"), "", "", None).await })
            })
            .collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap());
        }
        out
    })
    .await;
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 10);
    for r in results.iter().filter(|r| r.is_err()) {
        assert!(matches!(r, Err(TaskError::LimitReached)), "{r:?}");
    }
    assert_eq!(active_count(&pool).await, 500);
}

/// TK001-A7: concurrency also holds the total limit exactly (1990 completed,
/// 30 concurrent creations end with 2000 rows).
#[sqlx::test]
async fn concurrent_creates_respect_the_total_limit_exactly(pool: PgPool) {
    seed_completed(&pool, 1990, "done").await;
    let results = bounded(async {
        let handles: Vec<_> = (0..30)
            .map(|i| {
                let pool = pool.clone();
                tokio::spawn(async move { create(&pool, &format!("c{i}"), "", "", None).await })
            })
            .collect();
        let mut out = Vec::new();
        for h in handles {
            out.push(h.await.unwrap());
        }
        out
    })
    .await;
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 10);
    assert_eq!(count(&pool).await, 2000);
}

/// TK001-A10: tasks at both ends of the date range exist and the list query
/// succeeds for them (see also `list.rs`); also `add` helper rows pass the CHECKs.
#[sqlx::test]
async fn tasks_at_the_range_ends_can_be_stored(pool: PgPool) {
    add(&pool, "min", Some("2000-01-01"), Some("2000-01-01")).await;
    add(&pool, "max", Some("2100-12-31"), Some("2100-12-31")).await;
    let (id, _) = add(&pool, "done", Some("2100-12-31"), None).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    assert_eq!(count(&pool).await, 3);
    assert_eq!(at(&pool, "2026-11-08 12:00:00+00").await, NOW);
}
