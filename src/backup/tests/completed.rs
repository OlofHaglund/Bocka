//! TK016 and backups (`design/task-model.md` "Old completed tasks"): the setting is not
//! in the file, so a restore keeps the instance's; old completed tasks in a restored
//! file are removed at the first run a day after the restore, recent ones stay.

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

/// The setting and until when the removal is held back.
async fn setting(storage: &Storage) -> (&'static str, Option<i64>) {
    let settings = data::look(storage, |book| book.settings()).await;
    let keep = if settings.keep_completed {
        "never"
    } else {
        "month"
    };
    (keep, settings.cleanup_after)
}

/// Sets how long completed tasks are kept.
async fn set_keep(storage: &Storage, keep: &'static str) {
    let set = move |book: &mut Book| book.set_keep_completed(keep, clock::now()).unwrap();
    data::change(storage, set).await;
}

/// Holds the removal back until `until`, or no longer.
async fn set_wait(storage: &Storage, until: Option<i64>) {
    data::change(storage, move |book| {
        let mut settings = book.settings();
        settings.cleanup_after = until;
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

/// One run of the removal at `now`; returns how many went.
async fn remove_old(storage: &Storage, now: i64) -> usize {
    remove_old_completed(storage, now).await.unwrap()
}

/// Restores the file through its route; returns the setting and until when the removal is
/// held back, which must be exactly a day from the restore.
async fn restore_and_wait(
    storage: &Storage,
    router: &Router,
    token: &str,
    file: &Value,
) -> (&'static str, i64) {
    let start = clock::now();
    let reply = restore(router, Restore::new(token, bytes(file))).await;
    let end = clock::now();
    let location = reply.location();
    assert!(
        location.starts_with("/settings?notice=restored"),
        "{location}"
    );
    let (keep, until) = setting(storage).await;
    let until = until.expect("a wait");
    let day_after = start + clock::DAY..=end + clock::DAY;
    assert!(
        day_after.contains(&until),
        "{until} is not in {day_after:?}"
    );
    (keep, until)
}

/// The titles of all tasks, sorted.
async fn titles(storage: &Storage) -> Vec<String> {
    let tasks = data::tasks(storage).await.into_iter();
    let mut titles: Vec<String> = tasks.map(|(_, task)| task.title).collect();
    titles.sort();
    titles
}

/// A1: a restore keeps "Never"; with "One month" the old completed tasks of the file (with
/// their subtasks) stay for a day and are removed at the next run, recent and open ones stay.
/// The export has no setting.
#[tokio::test]
async fn a_restore_follows_the_same_rule() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    set_wait(&storage, None).await;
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
    let (keep, until) = restore_and_wait(&storage, &router, &token, &f).await;
    assert_eq!(keep, "never");
    assert_eq!(remove_old(&storage, until).await, 0);
    assert_eq!(list(&storage).await.tasks.len(), 3);
    let exported = download(&router, Some(&token)).await.body;
    assert!(!exported.contains("keep_completed") && !exported.contains("never"));
    assert!(!exported.contains("cleanup"));

    // One month: the old ones go after the wait, the others stay.
    set_keep(&storage, "month").await;
    set_wait(&storage, None).await;
    let (keep, until) = restore_and_wait(&storage, &router, &token, &f).await;
    assert_eq!(keep, "month");
    for now in [clock::now(), until - 1] {
        assert_eq!(remove_old(&storage, now).await, 0);
    }
    assert_eq!(titles(&storage).await, ["old", "old sub", "open", "recent"]);
    assert_eq!(remove_old(&storage, until).await, 2);
    assert_eq!(titles(&storage).await, ["open", "recent"]);
    let listed = list(&storage).await;
    assert_eq!(listed.tasks.len(), 1);
    assert_eq!(listed.tasks[0].title, "recent");
}

/// A longer wait stays as it is, and a refused file doesn't start one.
#[tokio::test]
async fn a_restore_changes_no_longer_wait_and_a_refused_one_none() {
    let storage = Storage::in_memory();
    let (router, token) = owner(&storage).await;
    let f = file(vec![], vec![task(1, "a task")], vec![], vec![]);
    let later = clock::now() + 3 * clock::DAY;
    set_wait(&storage, Some(later)).await;
    let reply = restore(&router, Restore::new(&token, bytes(&f))).await;
    assert!(reply.location().starts_with("/settings?notice=restored"));
    assert_eq!(setting(&storage).await, ("month", Some(later)));

    set_wait(&storage, None).await;
    let reply = restore(&router, Restore::new(&token, b"no backup".to_vec())).await;
    assert_eq!(reply.location(), "/settings?error=backup_json");
    assert_eq!(setting(&storage).await, ("month", None));
}
