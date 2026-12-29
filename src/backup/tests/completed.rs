//! TK016 and backups (`design/task-model.md` "Old completed tasks"): the setting is not
//! in the file, so a restore keeps the instance's; old completed tasks in a restored
//! file are removed at the next run, recent ones stay.

use crate::storage::file::Storage;
use serde_json::json;

use super::*;
use crate::{
    background::remove_old_completed,
    tasks::{
        book::{Book, zone::Zone},
        completed_api::CompletedList,
    },
};

/// The setting and whether the removal is held back.
async fn setting(storage: &Storage) -> (&'static str, bool) {
    let settings = data::look(storage, |book| book.settings()).await;
    let keep = if settings.keep_completed {
        "never"
    } else {
        "month"
    };
    (keep, settings.cleanup_after.is_some())
}

/// Sets how long completed tasks are kept.
async fn set_keep(storage: &Storage, keep: &'static str) {
    let set = move |book: &mut Book| book.set_keep_completed(keep, clock::now()).unwrap();
    data::change(storage, set).await;
}

/// Ends the wait after switching to "One month".
async fn end_wait(storage: &Storage) {
    data::change(storage, |book| {
        let mut settings = book.settings();
        settings.cleanup_after = None;
        book.set_settings(settings);
    })
    .await;
}

/// The completed tasks as the settings show them.
async fn list(storage: &Storage) -> CompletedList {
    data::look(storage, |book| {
        book.completed_list(Zone::or_utc(None).now())
    })
    .await
}

/// One run of the removal; returns how many went.
async fn remove_old(storage: &Storage) -> usize {
    let removed = remove_old_completed(storage, clock::now()).await;
    removed.unwrap()
}

/// The titles of all tasks, sorted.
async fn titles(storage: &Storage) -> Vec<String> {
    let tasks = data::tasks(storage).await.into_iter();
    let mut titles: Vec<String> = tasks.map(|(_, task)| task.title).collect();
    titles.sort();
    titles
}

/// A1: a restore keeps "Never" and the hold-back; with "One month" the old completed
/// tasks of the file are removed at the next run (with their subtasks), recent and open
/// ones stay, and the export has no setting.
#[tokio::test]
async fn a_restore_follows_the_same_rule() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    end_wait(&storage).await;
    let recent = jiff::Timestamp::now() - jiff::SignedDuration::from_hours(48);
    let recent = recent.strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
    let mut old = task(1, "old");
    set(&mut old, "completed_at", json!("2026-01-02T10:00:00Z"));
    let mut sub = task(2, "old sub");
    set(&mut sub, "completed_at", json!("2026-01-02T09:00:00Z"));
    set(&mut sub, "parent", json!(id(101)));
    let mut new = task(3, "recent");
    set(&mut new, "completed_at", json!(recent));
    let f = file(vec![], vec![old, sub, new, task(4, "open")], vec![], vec![]);
    set_keep(&storage, "never").await;
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(
        reply.location().starts_with("/settings?notice=restored"),
        "{}",
        reply.location()
    );
    assert_eq!(setting(&storage).await, ("never", false));
    assert_eq!(remove_old(&storage).await, 0);
    assert_eq!(list(&storage).await.tasks.len(), 3);
    let exported = download(&router, Some(&token)).await.body;
    assert!(!exported.contains("keep_completed") && !exported.contains("never"));
    // One month: the old ones go after the wait, the others stay.
    set_keep(&storage, "month").await;
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    let (keep, after) = setting(&storage).await;
    assert_eq!(keep, "month");
    assert!(after, "the wait from switching is kept");
    assert_eq!(remove_old(&storage).await, 0);
    end_wait(&storage).await;
    assert_eq!(remove_old(&storage).await, 2);
    assert_eq!(titles(&storage).await, ["open", "recent"]);
    let listed = list(&storage).await;
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.tasks[0].title, "recent");
}
