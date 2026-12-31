//! HTTP-level tests for the task user stories: the real router (Leptos routes,
//! server functions, session layer, body limit) is called in-process with
//! `tower::ServiceExt::oneshot`, no socket is opened. Sessions are created with
//! [`login`], so requests carry real cookies.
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
mod order;
mod overdue;
mod pages;
mod phase_moves;
mod phases;
mod pins;
mod pwa;
mod pwa_local;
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
mod zones;

use crate::auth::tests::{data::world, harness::*};
use crate::storage::file::Storage;

use crate::auth::{session, tests::harness::set_up_and_log_in as login};

/// Cookie header values that must not count as a valid session: none, garbage,
/// empty, oversized, NUL, an unknown token, a token replayed after logout, an
/// expired session and an unrelated cookie. `None` stands for no cookie at all.
async fn invalid_cookies(storage: &Storage) -> Vec<Option<String>> {
    let logged_out = login(storage).await;
    end_session(storage, &logged_out).await;
    let expired = login(storage).await;
    expire_session(storage, &expired).await;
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
