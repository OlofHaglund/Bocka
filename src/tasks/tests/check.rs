//! Database tests for checking and unchecking tasks (TK003) and its abuse cases
//! A1, A4, A5 and A6, against `service::set_completed`. HTTP-level checks are in
//! `http/check.rs`.

use sqlx::PgPool;

use super::{
    NOW, active_count, add, at, bounded, complete_at, completed_of, count, create, seed,
    seed_completed,
};
use crate::tasks::{error::TaskError, list::list, service::set_completed, views::View};

/// A well-formed handle that belongs to no task.
const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

/// TK003: checking sets `completed_at`, unchecking clears it, and the task's
/// other fields do not change.
#[sqlx::test]
async fn check_and_uncheck_change_only_completed_at(pool: PgPool) {
    let (id, h) = add(&pool, "write", Some("2026-11-20"), Some("2026-11-10")).await;
    let before: (String, String, Option<String>, Option<String>, String) = sqlx::query_as(
        "SELECT title, created_at::text, due_date::text, start_date::text, public_id::text
           FROM tasks WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    set_completed(&pool, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert!(completed_of(&pool, &h).await.is_some());
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&pool, &h).await, None);
    let after: (String, String, Option<String>, Option<String>, String) = sqlx::query_as(
        "SELECT title, created_at::text, due_date::text, start_date::text, public_id::text
           FROM tasks WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(before, after);
}

/// TK003: the completion time is the database clock (or the injected `now`).
#[sqlx::test]
async fn completion_time_uses_now_or_the_database_clock(pool: PgPool) {
    let (_, h) = add(&pool, "x", None, None).await;
    set_completed(&pool, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        completed_of(&pool, &h).await.as_deref(),
        Some("2026-11-08 12:00:00+00")
    );
    let (_, h2) = add(&pool, "y", None, None).await;
    set_completed(&pool, &h2, true, "", "UTC", None)
        .await
        .unwrap();
    let recent: bool = sqlx::query_scalar(
        "SELECT completed_at > now() - interval '1 minute' FROM tasks WHERE public_id = $1::uuid",
    )
    .bind(&h2)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(recent);
}

/// TK003 unknown handle: a valid UUID that no task has is `task_gone` for check
/// and for uncheck, nothing changes, and the result is the same as for a
/// malformed handle (same error, same text).
#[sqlx::test]
async fn unknown_handle_is_task_gone_and_changes_nothing(pool: PgPool) {
    let (_, active) = add(&pool, "active", None, None).await;
    let (id, done) = add(&pool, "done", None, None).await;
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let done_before = completed_of(&pool, &done).await;

    for target in [true, false] {
        let unknown = set_completed(&pool, UNKNOWN, target, "", "UTC", None)
            .await
            .unwrap_err();
        let malformed = set_completed(&pool, "not-a-handle", target, "", "UTC", None)
            .await
            .unwrap_err();
        assert_eq!(unknown.code(), "task_gone");
        assert_eq!(
            format!("{unknown:?} {unknown}"),
            format!("{malformed:?} {malformed}"),
            "unknown and malformed must be indistinguishable"
        );
    }
    assert_eq!(completed_of(&pool, &active).await, None);
    assert_eq!(completed_of(&pool, &done).await, done_before);
}

/// TK003-A1: a task is not accepted by its database id, nor by small numbers.
#[sqlx::test]
async fn database_ids_are_not_handles(pool: PgPool) {
    let (id, h) = add(&pool, "mine", None, None).await;
    for raw in ["1", "2", &id.to_string(), &format!("{id:036}")] {
        let err = set_completed(&pool, raw, true, "", "UTC", None)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "task_gone", "{raw}");
    }
    assert_eq!(completed_of(&pool, &h).await, None);
}

/// TK003-A6: malformed handles are `task_gone`, nothing is written and the table
/// still exists; the uppercase form of an own valid handle is accepted.
#[sqlx::test]
async fn malformed_handles_are_task_gone_without_a_write(pool: PgPool) {
    let (_, h) = add(&pool, "mine", None, None).await;
    let huge = "a".repeat(1_000_000);
    let bad = [
        "".to_string(),
        "x".to_string(),
        huge,
        "'; DROP TABLE tasks;--".to_string(),
        format!("{{{h}}}"),
        format!("{h}\0"),
        format!(" {h}"),
        h.replace('-', ""),
        "00000000-0000-0000-0000-00000000000g".to_string(),
    ];
    for raw in &bad {
        let err = set_completed(&pool, raw, true, "", "UTC", None)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::Gone), "{:?}", raw.len());
        let err = set_completed(&pool, raw, false, "", "UTC", None)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::Gone));
    }
    assert_eq!(completed_of(&pool, &h).await, None);
    assert_eq!(count(&pool).await, 1);
    set_completed(&pool, &h.to_uppercase(), true, "", "UTC", None)
        .await
        .unwrap();
    assert!(completed_of(&pool, &h).await.is_some());
}

/// TK003-A4: checking twice keeps the first completion time; a replay of a check
/// for a task completed yesterday does not move it to today; check, uncheck,
/// check sets the new time.
#[sqlx::test]
async fn repeated_check_keeps_the_first_time(pool: PgPool) {
    let (_, h) = add(&pool, "x", None, None).await;
    set_completed(&pool, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let first = completed_of(&pool, &h).await;
    set_completed(&pool, &h, true, "", "UTC", Some(NOW + 600))
        .await
        .unwrap();
    set_completed(&pool, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&pool, &h).await, first);

    // Replay of an old completion.
    let (id, old) = add(&pool, "old", None, None).await;
    complete_at(&pool, id, "2026-11-07 12:00+00").await;
    set_completed(&pool, &old, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        completed_of(&pool, &old).await.as_deref(),
        Some("2026-11-07 12:00:00+00")
    );

    // Check, uncheck, check moves it to the new time.
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&pool, &h).await, None);
    set_completed(&pool, &h, true, "", "UTC", Some(NOW + 3600))
        .await
        .unwrap();
    assert_eq!(
        completed_of(&pool, &h).await.as_deref(),
        Some("2026-11-08 13:00:00+00")
    );
}

/// TK003-A4: unchecking an active task, twice, is harmless (target state).
#[sqlx::test]
async fn uncheck_of_an_active_task_is_a_no_op(pool: PgPool) {
    let (_, h) = add(&pool, "x", None, None).await;
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&pool, &h).await, None);
}

/// TK003-A4: 20 concurrent check and uncheck calls on one task all succeed and
/// end in a consistent state.
#[sqlx::test]
async fn concurrent_check_and_uncheck_end_consistently(pool: PgPool) {
    let (_, h) = add(&pool, "x", None, None).await;
    let results = bounded(async {
        let handles: Vec<_> = (0..20)
            .map(|i| {
                let pool = pool.clone();
                let h = h.clone();
                tokio::spawn(
                    async move { set_completed(&pool, &h, i % 2 == 0, "", "UTC", None).await },
                )
            })
            .collect();
        let mut out = Vec::new();
        for j in handles {
            out.push(j.await.unwrap());
        }
        out
    })
    .await;
    for r in &results {
        assert!(r.is_ok(), "{r:?}");
    }
    let state: Vec<(Option<String>,)> = sqlx::query_as("SELECT completed_at::text FROM tasks")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(state.len(), 1);
}

/// TK003-A5: at 500 active tasks, unchecking a completed task gives `task_limit`
/// and it stays completed; after completing one active task the uncheck works.
#[sqlx::test]
async fn uncheck_is_refused_at_the_active_cap(pool: PgPool) {
    seed(&pool, 500, "active").await;
    let (id, done) = add(&pool, "done", None, None).await;
    // `add` made it active (501 rows active); complete it directly.
    complete_at(&pool, id, "2026-11-08 08:00+00").await;
    let before = completed_of(&pool, &done).await;
    assert_eq!(active_count(&pool).await, 500);
    let err = set_completed(&pool, &done, false, "", "UTC", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_limit");
    assert_eq!(completed_of(&pool, &done).await, before);
    assert_eq!(active_count(&pool).await, 500);

    // Completing one active task frees a slot.
    let one: String =
        sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE completed_at IS NULL LIMIT 1")
            .fetch_one(&pool)
            .await
            .unwrap();
    set_completed(&pool, &one, true, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&pool, &done, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(active_count(&pool).await, 500);
}

/// TK003-A5: checking is never limited by the active cap, and unchecking an
/// already active task at the cap is still fine (nothing changes).
#[sqlx::test]
async fn check_works_at_the_cap_and_uncheck_of_active_is_harmless(pool: PgPool) {
    seed(&pool, 500, "active").await;
    let h: String = sqlx::query_scalar("SELECT public_id::text FROM tasks LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&pool, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(active_count(&pool).await, 499);
}

/// TK003-A5: 30 concurrent unchecks at 490 active tasks end with exactly 500
/// active.
#[sqlx::test]
async fn concurrent_unchecks_respect_the_cap_exactly(pool: PgPool) {
    seed(&pool, 490, "active").await;
    seed_completed(&pool, 30, "done").await;
    let handles: Vec<String> =
        sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE completed_at IS NOT NULL")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(handles.len(), 30);
    let results = bounded(async {
        let joins: Vec<_> = handles
            .iter()
            .map(|h| {
                let pool = pool.clone();
                let h = h.clone();
                tokio::spawn(async move { set_completed(&pool, &h, false, "", "UTC", None).await })
            })
            .collect();
        let mut out = Vec::new();
        for j in joins {
            out.push(j.await.unwrap());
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

/// TK003-A5: uncheck racing with create at the cap: together they never exceed
/// 500 active tasks.
#[sqlx::test]
async fn concurrent_create_and_uncheck_never_exceed_the_cap(pool: PgPool) {
    seed(&pool, 495, "active").await;
    seed_completed(&pool, 10, "done").await;
    let handles: Vec<String> =
        sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE completed_at IS NOT NULL")
            .fetch_all(&pool)
            .await
            .unwrap();
    bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let p1 = pool.clone();
            let h = h.clone();
            joins.push(tokio::spawn(async move {
                let _ = set_completed(&p1, &h, false, "", "UTC", None).await;
            }));
            let p2 = pool.clone();
            joins.push(tokio::spawn(async move {
                let _ = create(&p2, &format!("c{i}"), "", "", None).await;
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    assert_eq!(active_count(&pool).await, 500);
}

/// TK003: a task completed today is in `completed`, not in `active`; one
/// completed yesterday is in neither (see `list.rs` for all views).
#[sqlx::test]
async fn completed_task_moves_from_active_to_completed(pool: PgPool) {
    let (_, h) = add(&pool, "x", Some("2026-11-08"), None).await;
    let zone = "UTC";
    let l = list(&pool, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (1, 0));
    set_completed(&pool, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let l = list(&pool, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (0, 1));
    assert_eq!(l.completed[0].id, h);
    // The same completion seen the next day is gone.
    let l = list(&pool, View::All, zone, Some(NOW + 86_400))
        .await
        .unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (0, 0));
    set_completed(&pool, &h, false, "", "UTC", None)
        .await
        .unwrap();
    let l = list(&pool, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (1, 0));
}

/// TK003-A1: the error text of a failed check never contains the handle.
#[sqlx::test]
async fn error_text_does_not_contain_the_handle(pool: PgPool) {
    add(&pool, "x", None, None).await;
    let err = set_completed(&pool, UNKNOWN, true, "", "UTC", None)
        .await
        .unwrap_err();
    assert!(!format!("{err:?} {err}").contains(UNKNOWN));
    assert_eq!(at(&pool, "2026-11-08 12:00+00").await, NOW);
}
