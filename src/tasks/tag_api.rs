//! Server functions for tags (TA001): adding and removing a tag on a task from the
//! detail view, and autocomplete. They do not redirect: the writers return the
//! task's tags or an error that carries only an error code (see
//! [`super::api`]); `search_tags` is read-only. `create_task` and
//! `update_task_title` convert `#word` tokens themselves.

use leptos::prelude::*;

use super::api::TagView;

/// Adds the tag `name` (as typed, without `#`: 1 to 3 segments of letters,
/// digits, `_` and `-` joined by `/`, at most 30 characters per segment and 60
/// in all) to the task `task`, creating the tag when none exists of that name
/// (case insensitive), and its missing parents for a sub tag (TA003). A tag the task has already changes nothing.
/// Returns the task's tags. Runs the `Origin` guard first.
#[server]
pub async fn add_task_tag(task: String, name: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::{http, tag_store};
    let caller = http::begin_api().await?;
    tag_store::add_task_tag(&caller.state.pool, &task, &name, None)
        .await
        .map_err(http::reject)
}

/// Removes the tag with handle `tag` from the task with handle `task`. A tag the
/// task does not have changes nothing. A tag left with no task and no custom view
/// is deleted. Returns the task's tags. Runs the `Origin` guard first.
#[server]
pub async fn remove_task_tag(task: String, tag: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::{http, tag_store};
    let caller = http::begin_api().await?;
    tag_store::remove_task_tag(&caller.state.pool, &task, &tag)
        .await
        .map_err(http::reject)
}

/// Autocomplete: at most 8 tags whose name starts with `prefix`
/// (case insensitive, no wildcards). Read-only; no user is status 401.
#[server]
pub async fn search_tags(prefix: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::{http, tag_store};
    let caller = http::read_caller().await?;
    tag_store::search_tags(&caller.state.pool, &prefix)
        .await
        .map_err(http::reject)
}
