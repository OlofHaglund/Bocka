//! Server functions for tags (TA001): adding and removing a tag on a task from the
//! detail view, and autocomplete. They do not redirect: the writers return the
//! task's tags or an error that carries only an error code (see
//! [`super::api`]); `search_tags` is read-only. Also renaming and deleting a tag
//! itself (TA004). `create_task` and
//! `update_task_title` convert `#word` tokens themselves.

use leptos::prelude::*;
use serde::{Deserialize, Serialize};

use super::api::TagView;

/// The kinds of things besides tasks that use tags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TagUserKind {
    /// A custom view.
    View,
    /// An event.
    Event,
    /// An event template.
    EventTemplate,
}

/// Something that uses a tag.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagUser {
    /// What it is.
    pub kind: TagUserKind,
    /// Its handle.
    pub id: String,
    /// Its name; render as text only.
    pub name: String,
}

/// Where a tag and its sub tags are used (TA004).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TagUsage {
    /// The tag's whole name; render as text only.
    pub name: String,
    /// Its sub tags at every level, sorted by name.
    pub sub_tags: Vec<TagView>,
    /// The number of tasks, completed ones included.
    pub tasks: i64,
    /// What is deleted with the tag, because it has no other tag or condition.
    pub deleted: Vec<TagUser>,
    /// What only loses the tag.
    pub changed: Vec<TagUser>,
}

/// Adds the tag `name` (as typed, without `#`: 1 to 3 segments of letters,
/// digits, `_` and `-` joined by `/`, at most 30 characters per segment and 60
/// in all) to the task `task`, creating the tag when none exists of that name
/// (case insensitive), and its missing parents for a sub tag (TA003). A tag the task has already changes nothing.
/// Returns the task's tags. Runs the `Origin` guard first.
#[server]
pub async fn add_task_tag(task: String, name: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.add_task_tag(&task, &name, now.at))
        .await
        .map_err(http::reject)
}

/// Removes the tag with handle `tag` from the task with handle `task`. A tag the
/// task does not have changes nothing. A tag left with no task and no custom view
/// is deleted. Returns the task's tags. Runs the `Origin` guard first.
#[server]
pub async fn remove_task_tag(task: String, tag: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, _| book.remove_task_tag(&task, &tag))
        .await
        .map_err(http::reject)
}

/// Autocomplete: at most 8 tags whose name starts with `prefix`
/// (case insensitive, no wildcards). Read-only; no user is status 401.
#[server]
pub async fn search_tags(prefix: String) -> Result<Vec<TagView>, ServerFnError> {
    use crate::tasks::http;
    let caller = http::read_caller().await?;
    caller
        .read(move |book, _| Ok(book.search_tags(&prefix)))
        .await
        .map_err(http::reject)
}

/// Where the tag `tag` (a handle) and its sub tags are used. An unknown tag is
/// `tag_gone`. Read-only; needs a session.
#[server]
pub async fn get_tag_usage(tag: String) -> Result<TagUsage, ServerFnError> {
    use crate::tasks::http;
    let caller = http::read_caller().await?;
    caller
        .read(move |book, _| book.tag_usage(&tag))
        .await
        .map_err(http::reject)
}

/// Renames the tag `tag` (a handle). `name` is its own part of the name (for a sub
/// tag, the part after the last `/`). The sub tags and the words in templates
/// follow. Codes: `tag_name`, `tag_long`, `tag_gone`, `tag_taken`, `tag_template`.
/// Runs the `Origin` guard first.
#[server]
pub async fn rename_tag(tag: String, name: String) -> Result<(), ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, _| book.rename_tag(&tag, &name))
        .await
        .map_err(http::reject)
}

/// Deletes the tag `tag` (a handle), its sub tags, and the views, events and event
/// templates that have nothing else to go by. All of these but the tag itself must
/// be in `confirmed` (handles separated by spaces), else `tag_confirm` and nothing
/// is deleted. Returns the handles of the deleted tags. Runs the `Origin` guard
/// first.
#[server]
pub async fn delete_tag(tag: String, confirmed: String) -> Result<Vec<String>, ServerFnError> {
    use crate::tasks::http;
    let caller = http::begin_api().await?;
    caller
        .change(move |book, now| book.delete_tag(&tag, &confirmed, now))
        .await
        .map_err(http::reject)
}
