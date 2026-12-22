//! HTTP-level tests for the task user stories: the real router (Leptos routes,
//! server functions, session layer, body limit) is called in-process with
//! `tower::ServiceExt::oneshot`, no socket is opened. Sessions are created with
//! `session::create`, so requests carry real cookies.
//!
//! This file is the harness; the tests are in [`create`], [`check`], [`edit`]
//! (detail view, title, description, dates), [`list`] (the `list_tasks` function and
//! headers), [`pages`] (server-rendered HTML), [`overdue`] (the overdue marker),
//! [`mobile`] (hamburger, "+" button, date popover markup and their
//! stylesheet), [`malformed`] (requests the framework cannot read), [`pwa`] (the installed app), [`tags`] (tags and tag views) and
//! [`views`] (custom views).

mod actions;
mod appearance;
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
mod list;
mod malformed;
mod many_pauses;
mod mobile;
mod more_actions;
mod old_events;
mod overdue;
mod pages;
mod phase_moves;
mod phases;
mod pins;
mod pwa;
mod recurrence;
mod remove_old_events;
mod sub_tags;
mod subtasks;
mod tags;
mod template_lines;
mod template_subtasks;
mod templates;
mod timers;
mod views;

pub(super) use crate::auth::tests::harness::*;
use sqlx::PgPool;

use crate::auth::session;

/// One task as [`world`] selects it: id, title, description, due, start, completion
/// time and `updated_at`.
type TaskDump = (
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    f64,
);

/// A dump of everything the task area stores (all tasks with their fields and the
/// row counts of tags, links, views and view links), to prove that a request wrote
/// nothing: take it before and after and compare.
async fn world(pool: &PgPool) -> String {
    let tasks: Vec<TaskDump> = sqlx::query_as(
        "SELECT id, title, description, due_date::text, start_date::text, completed_at::text,
                    extract(epoch FROM updated_at)::float8
               FROM tasks ORDER BY id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM tags), (SELECT count(*) FROM task_tags),
                (SELECT count(*) FROM views) + (SELECT count(*) FROM view_tags)",
    )
    .fetch_one(pool)
    .await
    .unwrap();
    format!("{tasks:?} {counts:?}")
}

/// Percent-encodes every byte that is not an ASCII letter or digit, so hostile
/// values travel safely inside a form body.
fn enc(raw: &str) -> String {
    raw.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// Sets a (dummy) owner password so the instance counts as set up, and logs in:
/// returns the token of a new session. Calling it twice gives two sessions.
async fn login(pool: &PgPool) -> String {
    sqlx::query("UPDATE instance SET password_hash = 'not-a-real-hash' WHERE id = 1")
        .execute(pool)
        .await
        .unwrap();
    session::create(pool).await.unwrap().token
}

/// Total rows in `tasks`.
async fn all_tasks(pool: &PgPool) -> i64 {
    sqlx::query_scalar("SELECT count(*) FROM tasks")
        .fetch_one(pool)
        .await
        .unwrap()
}

/// True when the reply is a redirect to `target`.
fn redirects_to(reply: &Reply, target: &str) -> bool {
    reply.status.is_redirection() && reply.location() == target
}

/// Cookie header values that must not count as a valid session: none, garbage,
/// empty, oversized, NUL, an unknown token, a token replayed after logout, an
/// expired session and an unrelated cookie. `None` stands for no cookie at all.
async fn invalid_cookies(pool: &PgPool) -> Vec<Option<String>> {
    let logged_out = login(pool).await;
    session::delete(pool, &logged_out).await.unwrap();
    let expired = login(pool).await;
    sqlx::query(
        "UPDATE sessions SET expires_at = now() - interval '1 second' WHERE token_hash = $1",
    )
    .bind(session::hash_token(&expired))
    .execute(pool)
    .await
    .unwrap();
    let unknown = session::new_token().unwrap();
    vec![
        None,
        Some("session=garbage".into()),
        Some("session=".into()),
        Some(format!("session={}", "A".repeat(500))),
        Some("session=%00%00".into()),
        Some(format!("session={unknown}")),
        Some(format!("session={logged_out}")),
        Some(format!("session={expired}")),
        Some("other=1".into()),
    ]
}

/// The SQL date of today in `zone` plus `days`, as `YYYY-MM-DD`.
async fn db_date(pool: &PgPool, zone: &str, days: i32) -> String {
    sqlx::query_scalar("SELECT to_char((now() AT TIME ZONE $1::text)::date + $2, 'YYYY-MM-DD')")
        .bind(zone)
        .bind(days)
        .fetch_one(pool)
        .await
        .unwrap()
}
