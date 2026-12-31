//! Tests for the task user stories (TK001 create, TK002 list, TK003 check, TK004
//! edit, TK005 description, TA001 tags, TA002 tag views, VL001 views, VL002 custom
//! views) and their abuse cases, written from the specification in
//! `user-stories/` and `design/`. The instance has one owner, so there is no user
//! id anywhere: limits, handles and tags are per instance.
//!
//! This file holds the shared helpers, next to those of `auth/tests/data.rs`. The tests are
//! split by subject; those named `_unit` and [`validation`] are of the pure rules, [`app`] has
//! the app's functions at a chosen time, and [`http`] is the real router called in-process.
//! Each test has a storage of its own in memory.
//!
//! Time: the functions take `now` (Unix seconds). Tests use [`NOW`] and the other instants
//! from [`at`], or make stored records older. Concurrency tests wrap their joins in
//! [`bounded`], so a hang fails instead of waiting forever.

mod actions;
mod app;
mod check;
mod completed;
mod connect;
mod create;
mod delay;
mod delete;
mod edit;
mod edit_event;
mod edit_tags;
mod edit_view;
mod events;
mod http;
mod list;
mod many_pauses;
mod more_actions;
mod old_events;
mod order;
mod phases;
mod phases_unit;
mod recurrence;
mod recurrence_unit;
mod remove_old_events;
mod repeat_in_event;
mod sub_tags;
mod sub_tags_unit;
mod subtasks;
mod subtasks_unit;
mod tag_view;
mod tags;
mod tags_unit;
mod template_lines;
mod template_subtasks;
mod templates;
mod timers;
mod validation;
mod views;
mod views_unit;

use std::{future::Future, time::Duration};

use super::{api::TaskView, book::create::NewTask, error::TaskError};
use crate::{
    auth::tests::data::{
        NOW, UNKNOWN, add, backdate, complete_at, completed_of, count, insert_tag, link, look,
        names_on, seed, seed_completed, seed_mondays, tag_handle, tag_names, task as snapshot,
        time,
    },
    clock::SECOND,
    storage::file::Storage,
};

/// Upper bound for a whole concurrency test; a hang fails the test.
const CONCURRENCY_TIMEOUT: Duration = Duration::from_secs(60);

/// The documented cap of rows per list (design/views.md).
const LIST_LIMIT: usize = 500;

/// Runs `fut` but fails the test if it takes longer than [`CONCURRENCY_TIMEOUT`].
async fn bounded<T>(fut: impl Future<Output = T>) -> T {
    tokio::time::timeout(CONCURRENCY_TIMEOUT, fut)
        .await
        .expect("test timed out (possible deadlock)")
}

/// Unix seconds of a [`time`], e.g. `"2026-06-15 12:00+00"`.
fn at(timestamp: &str) -> i64 {
    time(timestamp).div_euclid(SECOND)
}

/// Number of active (unchecked) tasks.
async fn active_count(storage: &Storage) -> usize {
    look(storage, |book| book.active_tasks()).await
}

/// Number of tags.
async fn tag_count(storage: &Storage) -> usize {
    look(storage, |book| book.tags.len()).await
}

/// Number of tags on tasks.
async fn link_count(storage: &Storage) -> usize {
    look(storage, |book| {
        book.tasks.iter().map(|(_, task)| task.tags.len()).sum()
    })
    .await
}

/// The titles of a task list, sorted, for set comparisons.
fn sorted_titles(tasks: &[TaskView]) -> Vec<&str> {
    let mut titles: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    titles.sort_unstable();
    titles
}

/// The titles of a task list in the order returned.
fn titles_in_order(tasks: &[TaskView]) -> Vec<&str> {
    tasks.iter().map(|t| t.title.as_str()).collect()
}

/// Creates a task with a title (tokens allowed) and tag handles, no dates.
async fn create_tagged(
    storage: &Storage,
    title: &str,
    tags: &str,
    now: Option<i64>,
) -> Result<String, TaskError> {
    let new = NewTask {
        title,
        due: "",
        start: "",
        tags,
        recur: Default::default(),
        remind: "",
    };
    app::create(storage, &new, now).await
}

/// Creates a task without tags: the common shape of the older tests.
async fn create(
    storage: &Storage,
    title: &str,
    due: &str,
    start: &str,
    now: Option<i64>,
) -> Result<String, TaskError> {
    let new = NewTask {
        title,
        due,
        start,
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    app::create(storage, &new, now).await
}

/// Sanity check of the fixed instant used by the tests.
#[test]
fn now_constant_is_2026_11_08_noon_utc() {
    assert_eq!(at("2026-11-08 12:00:00+00"), NOW);
}
