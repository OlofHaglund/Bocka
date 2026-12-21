//! TK016 and backups (`design/task-model.md` "Old completed tasks"): the setting is not
//! in the file, so a restore keeps the instance's; old completed tasks in a restored
//! file are removed at the next run, recent ones stay.

use serde_json::json;
use sqlx::PgPool;

use super::*;
use crate::tasks::completed::{list, remove_old, set_keep};

/// The setting and whether the removal is held back.
async fn setting(pool: &PgPool) -> (String, Option<String>) {
    sqlx::query_as("SELECT keep_completed, cleanup_after::text FROM instance WHERE id = 1")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The titles of all tasks, sorted.
async fn titles(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT title FROM tasks ORDER BY title")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// A1: a restore keeps "Never" and the hold-back; with "One month" the old completed
/// tasks of the file are removed at the next run (with their subtasks), recent and open
/// ones stay, and the export has no setting.
#[sqlx::test]
async fn a_restore_follows_the_same_rule(pool: PgPool) {
    let (router, token) = owner(&pool).await;
    sqlx::query("UPDATE instance SET cleanup_after = NULL")
        .execute(&pool)
        .await
        .unwrap();
    let recent: String = sqlx::query_scalar(
        "SELECT to_char((now() - interval '2 days') AT TIME ZONE 'UTC',
                        'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let mut old = task(1, "old");
    set(&mut old, "completed_at", json!("2026-01-02T10:00:00Z"));
    let mut sub = task(2, "old sub");
    set(&mut sub, "completed_at", json!("2026-01-02T09:00:00Z"));
    set(&mut sub, "parent", json!(id(101)));
    let mut new = task(3, "recent");
    set(&mut new, "completed_at", json!(recent));
    let f = file(vec![], vec![old, sub, new, task(4, "open")], vec![], vec![]);
    set_keep(&pool, "never", None).await.unwrap();
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(setting(&pool).await, ("never".into(), None));
    assert_eq!(remove_old(&pool, None).await.unwrap(), 0);
    assert_eq!(list(&pool, "UTC", None).await.unwrap().tasks.len(), 3);
    let exported = download(&router, Some(&token)).await.body;
    assert!(!exported.contains("keep_completed") && !exported.contains("never"));
    // One month: the old ones go after the wait, the others stay.
    set_keep(&pool, "month", None).await.unwrap();
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let (keep, after) = setting(&pool).await;
    assert_eq!(keep, "month");
    assert!(after.is_some(), "the wait from switching is kept");
    assert_eq!(remove_old(&pool, None).await.unwrap(), 0);
    sqlx::query("UPDATE instance SET cleanup_after = NULL")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(remove_old(&pool, None).await.unwrap(), 2);
    assert_eq!(titles(&pool).await, ["open", "recent"]);
    let listed = list(&pool, "UTC", None).await.unwrap();
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.tasks[0].title, "recent");
}
