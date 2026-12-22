//! Tests for the task user stories (TK001 create, TK002 list, TK003 check, TK004
//! edit, TK005 description, TA001 tags, TA002 tag views, VL001 views, VL002 custom
//! views) and their abuse cases, written from the specification in
//! `user-stories/` and `design/`. The instance has one owner, so there is no user
//! id anywhere: limits, handles and tags are per instance.
//!
//! This file holds the shared helpers. The tests are split by subject:
//! [`validation`] (pure rules), [`create`], [`check`] and [`list`] (database use
//! cases; each `#[sqlx::test]` gets its own freshly migrated database) and
//! [`http`] (the real router called in-process).
//!
//! Time: the service functions take `now` (Unix seconds). Tests use [`NOW`] and
//! the other instants from [`at`], or backdate stored columns. Concurrency tests
//! wrap their joins in [`bounded`], so a hang fails instead of waiting forever.

mod actions;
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

use sqlx::PgPool;

use super::api::TaskView;

/// The fixed "current" instant of most tests: 2026-11-08 12:00:00 UTC (a Sunday).
const NOW: i64 = 1_794_139_200;

/// Upper bound for a whole concurrency test; a hang fails the test.
const CONCURRENCY_TIMEOUT: Duration = Duration::from_secs(60);

/// Runs `fut` but fails the test if it takes longer than [`CONCURRENCY_TIMEOUT`].
async fn bounded<T>(fut: impl Future<Output = T>) -> T {
    tokio::time::timeout(CONCURRENCY_TIMEOUT, fut)
        .await
        .expect("test timed out (possible deadlock)")
}

/// Number of tasks, in any state.
async fn count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of active (unchecked) tasks.
async fn active_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks WHERE completed_at IS NULL")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Moves all tasks more than a minute into the past, so they leave the rate
/// window of a call that uses the database clock.
async fn backdate(pool: &PgPool) {
    sqlx::query("UPDATE tasks SET created_at = now() - interval '61 seconds'")
        .execute(pool)
        .await
        .unwrap();
}

/// Inserts `n` active tasks directly, all older than the rate window and one
/// second apart (the newest is an hour old), titled `{prefix} {i}`, `i` from 1.
async fn seed(pool: &PgPool, n: i64, prefix: &str) {
    sqlx::query(
        "INSERT INTO tasks (title, created_at)
         SELECT $1 || ' ' || g, now() - interval '1 hour' - g * interval '1 second'
           FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Like [`seed`] but the tasks are completed (an hour ago, i.e. in the past).
async fn seed_completed(pool: &PgPool, n: i64, prefix: &str) {
    sqlx::query(
        "INSERT INTO tasks (title, created_at, completed_at)
         SELECT $1 || ' ' || g, now() - interval '1 hour' - g * interval '1 second',
                now() - interval '30 minutes'
           FROM generate_series(1, $2::bigint) AS g",
    )
    .bind(prefix)
    .bind(n)
    .execute(pool)
    .await
    .unwrap();
}

/// Unix seconds of a timestamp written in SQL syntax, e.g. `"2026-06-15 12:00+00"`.
async fn at(pool: &PgPool, timestamp: &str) -> i64 {
    sqlx::query_scalar("SELECT extract(epoch FROM $1::timestamptz)::bigint")
        .bind(timestamp)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Inserts one active task directly with optional due and start dates
/// (`YYYY-MM-DD`) and returns its internal id and its handle.
async fn add(pool: &PgPool, title: &str, due: Option<&str>, start: Option<&str>) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tasks (title, due_date, start_date)
         VALUES ($1, $2::date, $3::date) RETURNING id, public_id::text",
    )
    .bind(title)
    .bind(due)
    .bind(start)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Sets `completed_at` of task `id` to the given timestamp (SQL syntax).
async fn complete_at(pool: &PgPool, id: i64, timestamp: &str) {
    sqlx::query("UPDATE tasks SET completed_at = $2::timestamptz WHERE id = $1")
        .bind(id)
        .bind(timestamp)
        .execute(pool)
        .await
        .unwrap();
}

/// The handle (`public_id`) of the task with internal id `id`.
async fn handle_of(pool: &PgPool, id: i64) -> String {
    sqlx::query_scalar("SELECT public_id::text FROM tasks WHERE id = $1")
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Inserts `n` active tasks directly that repeat every Monday and are due on Monday
/// 2026-11-16; returns their handles.
async fn seed_mondays(pool: &PgPool, n: i64) -> Vec<String> {
    sqlx::query_scalar(
        "WITH made AS (
             INSERT INTO tasks (title, due_date, created_at)
             SELECT 'weekly ' || g, '2026-11-16', now() - interval '1 hour'
               FROM generate_series(1, $1::bigint) AS g
             RETURNING id, public_id),
         rules AS (
             INSERT INTO task_recurrence (task_id, kind, weekday, anchor)
             SELECT id, 'weekly', '1', '2026-11-16' FROM made)
         SELECT public_id::text FROM made ORDER BY id",
    )
    .bind(n)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// `completed_at` of the task with this handle as text (`None` when active).
async fn completed_of(pool: &PgPool, handle: &str) -> Option<String> {
    sqlx::query_scalar("SELECT completed_at::text FROM tasks WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_one(pool)
        .await
        .unwrap()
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

/// A snapshot of one task row, for "this edit changed only these columns" checks.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    title: String,
    description: Option<String>,
    due: Option<String>,
    start: Option<String>,
    created: String,
    completed: Option<String>,
    public_id: String,
    /// `updated_at` as Unix seconds with fraction (compared separately).
    updated: f64,
}

/// The columns [`snapshot`] selects.
type RowColumns = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    String,
    f64,
);

/// Reads the whole task row with this handle.
async fn snapshot(pool: &PgPool, handle: &str) -> Row {
    let r: RowColumns = sqlx::query_as(
        "SELECT title, description, due_date::text, start_date::text, created_at::text,
                completed_at::text, public_id::text,
                extract(epoch FROM updated_at)::float8
           FROM tasks WHERE public_id = $1::uuid",
    )
    .bind(handle)
    .fetch_one(pool)
    .await
    .unwrap();
    Row {
        title: r.0,
        description: r.1,
        due: r.2,
        start: r.3,
        created: r.4,
        completed: r.5,
        public_id: r.6,
        updated: r.7,
    }
}

/// Inserts a tag directly (display `name`, key = its lowercase) and returns its
/// internal id and handle.
async fn insert_tag(pool: &PgPool, name: &str) -> (i64, String) {
    sqlx::query_as(
        "INSERT INTO tags (name, name_key) VALUES ($1, lower($1))
         RETURNING id, public_id::text",
    )
    .bind(name)
    .fetch_one(pool)
    .await
    .unwrap()
}

/// Links a task and a tag directly (`task_tags`).
async fn try_link(pool: &PgPool, task_id: i64, tag_id: i64) -> Result<(), sqlx::Error> {
    sqlx::query("INSERT INTO task_tags (task_id, tag_id) VALUES ($1, $2)")
        .bind(task_id)
        .bind(tag_id)
        .execute(pool)
        .await
        .map(|_| ())
}

/// Links a task and a tag directly; panics on failure.
async fn link(pool: &PgPool, task_id: i64, tag_id: i64) {
    try_link(pool, task_id, tag_id).await.unwrap();
}

/// The display names of all tags, sorted.
async fn tag_names(pool: &PgPool) -> Vec<String> {
    sqlx::query_scalar("SELECT name FROM tags ORDER BY name")
        .fetch_all(pool)
        .await
        .unwrap()
}

/// Number of tags.
async fn tag_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tags")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// Number of rows in `task_tags`.
async fn link_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM task_tags")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The handle of the tag with this display name.
async fn tag_handle(pool: &PgPool, name: &str) -> String {
    sqlx::query_scalar("SELECT public_id::text FROM tags WHERE name = $1")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// The display names of the tags on the task with this handle, sorted.
async fn names_on(pool: &PgPool, handle: &str) -> Vec<String> {
    sqlx::query_scalar(
        "SELECT g.name FROM task_tags l
           JOIN tasks t ON t.id = l.task_id
           JOIN tags g ON g.id = l.tag_id
          WHERE t.public_id = $1::uuid ORDER BY g.name",
    )
    .bind(handle)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// Creates a task with a title (tokens allowed) and tag handles, no dates.
async fn create_tagged(
    pool: &PgPool,
    title: &str,
    tags: &str,
    now: Option<i64>,
) -> Result<i64, crate::tasks::error::TaskError> {
    let new = crate::tasks::service::NewTask {
        title,
        due: "",
        start: "",
        tags,
        recur: Default::default(),
        remind: "",
    };
    crate::tasks::service::create(pool, &new, now).await
}

/// A well-formed task, tag or view handle that exists nowhere.
const UNKNOWN: &str = "00000000-0000-4000-8000-000000000000";

/// The documented cap of rows per list (design/views.md: `LIMIT 500`).
const LIST_LIMIT: usize = 500;

/// Creates a task without tags: the common shape of the older tests.
async fn create(
    pool: &PgPool,
    title: &str,
    due: &str,
    start: &str,
    now: Option<i64>,
) -> Result<i64, crate::tasks::error::TaskError> {
    let new = crate::tasks::service::NewTask {
        title,
        due,
        start,
        tags: "",
        recur: Default::default(),
        remind: "",
    };
    crate::tasks::service::create(pool, &new, now).await
}

/// Sanity check of the fixed instant used by the tests.
#[sqlx::test]
async fn now_constant_is_2026_11_08_noon_utc(pool: PgPool) {
    assert_eq!(at(&pool, "2026-11-08 12:00:00+00").await, NOW);
}
