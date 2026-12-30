//! Tests for checking and unchecking tasks (TK003) and its abuse cases
//! A1, A4, A5 and A6. HTTP-level checks are in
//! `http/check.rs`.

use super::snapshot;
use super::{
    NOW, active_count, add,
    app::{list, set_completed},
    at, bounded, complete_at, completed_of, create, seed, seed_completed,
};
use crate::auth::tests::data::{count, tasks, time};
use crate::clock::{self, MINUTE, SECOND};
use crate::{
    storage::file::Storage,
    tasks::{error::TaskError, views::View},
};

/// A well-formed handle that belongs to no task.
const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

/// TK003: checking sets `completed_at`, unchecking clears it, and the task's
/// other fields do not change.
#[tokio::test]
async fn check_and_uncheck_change_only_completed_at() {
    let storage = Storage::in_memory();
    let h = add(&storage, "write", Some("2026-11-20"), Some("2026-11-10")).await;
    let before = snapshot(&storage, &h).await;
    set_completed(&storage, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert!(completed_of(&storage, &h).await.is_some());
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&storage, &h).await, None);
    let after = snapshot(&storage, &h).await;
    assert_eq!(before, after);
}

/// TK003: the completion time is the clock (or the injected `now`).
#[tokio::test]
async fn completion_time_uses_now_or_the_clock() {
    let storage = Storage::in_memory();
    let h = add(&storage, "x", None, None).await;
    set_completed(&storage, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(completed_of(&storage, &h).await, Some(NOW * SECOND));
    let h2 = add(&storage, "y", None, None).await;
    set_completed(&storage, &h2, true, "", "UTC", None)
        .await
        .unwrap();
    let completed = completed_of(&storage, &h2).await.unwrap();
    let recent = clock::now() - completed < MINUTE;
    assert!(recent);
}

/// TK003 unknown handle: a valid UUID that no task has is `task_gone` for check
/// and for uncheck, nothing changes, and the result is the same as for a
/// malformed handle (same error, same text).
#[tokio::test]
async fn unknown_handle_is_task_gone_and_changes_nothing() {
    let storage = Storage::in_memory();
    let active = add(&storage, "active", None, None).await;
    let done = add(&storage, "done", None, None).await;
    complete_at(&storage, &done, "2026-11-08 08:00+00").await;
    let done_before = completed_of(&storage, &done).await;

    for target in [true, false] {
        let unknown = set_completed(&storage, UNKNOWN, target, "", "UTC", None)
            .await
            .unwrap_err();
        let malformed = set_completed(&storage, "not-a-handle", target, "", "UTC", None)
            .await
            .unwrap_err();
        assert_eq!(unknown.code(), "task_gone");
        assert_eq!(
            format!("{unknown:?} {unknown}"),
            format!("{malformed:?} {malformed}"),
            "unknown and malformed must be indistinguishable"
        );
    }
    assert_eq!(completed_of(&storage, &active).await, None);
    assert_eq!(completed_of(&storage, &done).await, done_before);
}

/// TK003-A1: a task is not accepted by its place in the file or another small number.
#[tokio::test]
async fn small_numbers_are_not_handles() {
    let storage = Storage::in_memory();
    let h = add(&storage, "mine", None, None).await;
    for raw in ["1", "2", "00000000-0000-0000-0000-000000000001"] {
        let err = set_completed(&storage, raw, true, "", "UTC", None)
            .await
            .unwrap_err();
        assert_eq!(err.code(), "task_gone", "{raw}");
    }
    assert_eq!(completed_of(&storage, &h).await, None);
}

/// TK003-A6: malformed handles are `task_gone`, nothing is written and the table
/// still exists; the uppercase form of an own valid handle is accepted.
#[tokio::test]
async fn malformed_handles_are_task_gone_without_a_write() {
    let storage = Storage::in_memory();
    let h = add(&storage, "mine", None, None).await;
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
        let err = set_completed(&storage, raw, true, "", "UTC", None)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::Gone), "{:?}", raw.len());
        let err = set_completed(&storage, raw, false, "", "UTC", None)
            .await
            .unwrap_err();
        assert!(matches!(err, TaskError::Gone));
    }
    assert_eq!(completed_of(&storage, &h).await, None);
    assert_eq!(count(&storage).await, 1);
    set_completed(&storage, &h.to_uppercase(), true, "", "UTC", None)
        .await
        .unwrap();
    assert!(completed_of(&storage, &h).await.is_some());
}

/// TK003-A4: checking twice keeps the first completion time; a replay of a check
/// for a task completed yesterday does not move it to today; check, uncheck,
/// check sets the new time.
#[tokio::test]
async fn repeated_check_keeps_the_first_time() {
    let storage = Storage::in_memory();
    let h = add(&storage, "x", None, None).await;
    set_completed(&storage, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let first = completed_of(&storage, &h).await;
    set_completed(&storage, &h, true, "", "UTC", Some(NOW + 600))
        .await
        .unwrap();
    set_completed(&storage, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&storage, &h).await, first);

    // Replay of an old completion.
    let old = add(&storage, "old", None, None).await;
    complete_at(&storage, &old, "2026-11-07 12:00+00").await;
    set_completed(&storage, &old, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    assert_eq!(
        completed_of(&storage, &old).await,
        Some(time("2026-11-07 12:00:00Z"))
    );

    // Check, uncheck, check moves it to the new time.
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&storage, &h).await, None);
    set_completed(&storage, &h, true, "", "UTC", Some(NOW + 3600))
        .await
        .unwrap();
    assert_eq!(
        completed_of(&storage, &h).await,
        Some(time("2026-11-08 13:00:00Z"))
    );
}

/// TK003-A4: unchecking an active task, twice, is harmless (target state).
#[tokio::test]
async fn uncheck_of_an_active_task_is_a_no_op() {
    let storage = Storage::in_memory();
    let h = add(&storage, "x", None, None).await;
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(completed_of(&storage, &h).await, None);
}

/// TK003-A4: 20 concurrent check and uncheck calls on one task all succeed and
/// end in a consistent state.
#[tokio::test]
async fn concurrent_check_and_uncheck_end_consistently() {
    let storage = Storage::in_memory();
    let h = add(&storage, "x", None, None).await;
    let results = bounded(async {
        let handles: Vec<_> = (0..20)
            .map(|i| {
                let storage = storage.clone();
                let h = h.clone();
                tokio::spawn(async move {
                    set_completed(&storage, &h, i % 2 == 0, "", "UTC", None).await
                })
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

    assert_eq!(count(&storage).await, 1);
}

/// TK003-A5: at 500 active tasks, unchecking a completed task gives `task_limit`
/// and it stays completed; after completing one active task the uncheck works.
#[tokio::test]
async fn uncheck_is_refused_at_the_active_cap() {
    let storage = Storage::in_memory();
    seed(&storage, 500, "active").await;
    let done = add(&storage, "done", None, None).await;
    // `add` made it active (501 rows active); complete it directly.
    complete_at(&storage, &done, "2026-11-08 08:00+00").await;
    let before = completed_of(&storage, &done).await;
    assert_eq!(active_count(&storage).await, 500);
    let err = set_completed(&storage, &done, false, "", "UTC", None)
        .await
        .unwrap_err();
    assert_eq!(err.code(), "task_limit");
    assert_eq!(completed_of(&storage, &done).await, before);
    assert_eq!(active_count(&storage).await, 500);

    // Completing one active task frees a slot.
    let one = open_or_done(&storage, false).await.remove(0);
    set_completed(&storage, &one, true, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&storage, &done, false, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(active_count(&storage).await, 500);
}

/// TK003-A5: checking is never limited by the active cap, and unchecking an
/// already active task at the cap is still fine (nothing changes).
#[tokio::test]
async fn check_works_at_the_cap_and_uncheck_of_active_is_harmless() {
    let storage = Storage::in_memory();
    seed(&storage, 500, "active").await;
    let h = open_or_done(&storage, false).await.remove(0);
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    set_completed(&storage, &h, true, "", "UTC", None)
        .await
        .unwrap();
    assert_eq!(active_count(&storage).await, 499);
}

/// TK003-A5: 30 concurrent unchecks at 490 active tasks end with exactly 500
/// active.
#[tokio::test]
async fn concurrent_unchecks_respect_the_cap_exactly() {
    let storage = Storage::in_memory();
    seed(&storage, 490, "active").await;
    seed_completed(&storage, 30, "done").await;
    let handles = open_or_done(&storage, true).await;
    assert_eq!(handles.len(), 30);
    let results = bounded(async {
        let joins: Vec<_> = handles
            .iter()
            .map(|h| {
                let storage = storage.clone();
                let h = h.clone();
                tokio::spawn(
                    async move { set_completed(&storage, &h, false, "", "UTC", None).await },
                )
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
    assert_eq!(active_count(&storage).await, 500);
}

/// TK003-A5: uncheck racing with create at the cap: together they never exceed
/// 500 active tasks.
#[tokio::test]
async fn concurrent_create_and_uncheck_never_exceed_the_cap() {
    let storage = Storage::in_memory();
    seed(&storage, 495, "active").await;
    seed_completed(&storage, 10, "done").await;
    let handles = open_or_done(&storage, true).await;
    bounded(async {
        let mut joins = Vec::new();
        for (i, h) in handles.iter().enumerate() {
            let p1 = storage.clone();
            let h = h.clone();
            joins.push(tokio::spawn(async move {
                let _ = set_completed(&p1, &h, false, "", "UTC", None).await;
            }));
            let p2 = storage.clone();
            joins.push(tokio::spawn(async move {
                let _ = create(&p2, &format!("c{i}"), "", "", None).await;
            }));
        }
        for j in joins {
            j.await.unwrap();
        }
    })
    .await;
    assert_eq!(active_count(&storage).await, 500);
}

/// TK003: a task completed today is in `completed`, not in `active`; one
/// completed yesterday is in neither (see `list.rs` for all views).
#[tokio::test]
async fn completed_task_moves_from_active_to_completed() {
    let storage = Storage::in_memory();
    let h = add(&storage, "x", Some("2026-11-08"), None).await;
    let zone = "UTC";
    let l = list(&storage, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (1, 0));
    set_completed(&storage, &h, true, "", "UTC", Some(NOW))
        .await
        .unwrap();
    let l = list(&storage, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (0, 1));
    assert_eq!(l.completed[0].id, h);
    // The same completion seen the next day is gone.
    let l = list(&storage, View::All, zone, Some(NOW + 86_400))
        .await
        .unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (0, 0));
    set_completed(&storage, &h, false, "", "UTC", None)
        .await
        .unwrap();
    let l = list(&storage, View::Today, zone, Some(NOW)).await.unwrap();
    assert_eq!((l.active.len(), l.completed.len()), (1, 0));
}

/// TK003-A1: the error text of a failed check never contains the handle.
#[tokio::test]
async fn error_text_does_not_contain_the_handle() {
    let storage = Storage::in_memory();
    add(&storage, "x", None, None).await;
    let err = set_completed(&storage, UNKNOWN, true, "", "UTC", None)
        .await
        .unwrap_err();
    assert!(!format!("{err:?} {err}").contains(UNKNOWN));
    assert_eq!(at("2026-11-08 12:00+00"), NOW);
}

/// The handles of the completed tasks, or of the open ones.
async fn open_or_done(storage: &Storage, done: bool) -> Vec<String> {
    let mut all = tasks(storage).await;
    all.retain(|(_, task)| task.completed_at.is_some() == done);
    all.into_iter().map(|(id, _)| id).collect()
}
