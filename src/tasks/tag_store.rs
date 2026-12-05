//! Database use cases for tags (TA001, TA002, `design/tags.md`): resolving and
//! creating tags, linking them to tasks, removing them (with the cleanup of
//! unused ones), autocomplete search and the listings for rows and the pane.
//!
//! Writes run in a transaction holding the instance lock
//! ([`super::service::lock_instance`]), so limits and the unique tag name hold under
//! concurrency. Names and search prefixes are never logged.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::{
    api::TagView,
    error::TaskError,
    service::{find_task, lock_instance},
    tags::{TAG_MAX, TAGS_PER_TASK, TagError, is_tag_char, name_key, validate_tag_name},
    validation::parse_handle,
};

/// Most tags the instance can have.
pub const MAX_TAGS: i64 = 100;
/// Most new tags that can be created within [`TAG_RATE_WINDOW_SECS`].
pub const MAX_NEW_TAGS_PER_WINDOW: i64 = 20;
/// Length of the rolling window for new tags, in seconds.
pub const TAG_RATE_WINDOW_SECS: i64 = 60;
/// Most entries `search` returns.
pub const SEARCH_LIMIT: i64 = 8;

/// One tag row as selected: handle and display name.
type TagRow = (String, String);

/// Turns a selected `(handle, name)` row into the view model.
fn tag_view((id, name): TagRow) -> TagView {
    TagView { id, name }
}

/// Resolves tag handles to internal ids. A handle that is malformed or unknown makes
/// the whole call [`TagError::Gone`], with nothing written.
async fn resolve_handles(
    conn: &mut PgConnection,
    handles: &[String],
) -> Result<Vec<i64>, TaskError> {
    if handles.is_empty() {
        return Ok(Vec::new());
    }
    if handles.iter().any(|h| parse_handle(h).is_none()) {
        leptos::logging::warn!("tag gone");
        return Err(TagError::Gone.into());
    }
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM tags WHERE public_id = ANY($1::uuid[])")
        .bind(handles)
        .fetch_all(&mut *conn)
        .await?;
    if ids.len() != handles.len() {
        leptos::logging::warn!("tag gone");
        return Err(TagError::Gone.into());
    }
    Ok(ids)
}

/// Creates the tags `names` (none of them exists yet) and returns
/// their ids. Checks the limit and the creation rate for all of them
/// first. The insert tolerates a concurrent duplicate (`ON CONFLICT DO NOTHING`
/// and a second select), though the instance lock already serialises writers.
async fn create_tags(
    conn: &mut PgConnection,
    names: &[String],
    now: Option<i64>,
) -> Result<Vec<i64>, TaskError> {
    let (total, recent): (i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE created_at >
                    COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                    - make_interval(secs => $1::float8))
           FROM tags",
    )
    .bind(TAG_RATE_WINDOW_SECS as f64)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let new = names.len() as i64;
    if total + new > MAX_TAGS {
        leptos::logging::warn!("tag limit reached");
        return Err(TagError::Limit.into());
    }
    if recent + new > MAX_NEW_TAGS_PER_WINDOW {
        leptos::logging::warn!("tag rate limit hit");
        return Err(TagError::Rate.into());
    }
    let mut ids = Vec::with_capacity(names.len());
    for name in names {
        let key = name_key(name);
        let inserted: Option<i64> = sqlx::query_scalar(
            "INSERT INTO tags (name, name_key, created_at)
             VALUES ($1, $2, COALESCE(to_timestamp($3::bigint::float8), clock_timestamp()))
             ON CONFLICT (name_key) DO NOTHING
             RETURNING id",
        )
        .bind(name)
        .bind(&key)
        .bind(now)
        .fetch_optional(&mut *conn)
        .await?;
        let id = match inserted {
            Some(id) => id,
            None => {
                sqlx::query_scalar("SELECT id FROM tags WHERE name_key = $1")
                    .bind(&key)
                    .fetch_one(&mut *conn)
                    .await?
            }
        };
        ids.push(id);
    }
    Ok(ids)
}

/// Adds tags to a task inside the caller's locked transaction: the tags named by
/// `handles` (else [`TagError::Gone`]) and the tags named by
/// `names` (found by lowercase key, created when
/// missing; the first spelling wins). Tags the task already has are kept and not
/// an error. More than 10 tags on the task afterwards is [`TagError::Count`]; new
/// tags are subject to [`TagError::Limit`] and [`TagError::Rate`]. Nothing is
/// created when an earlier check fails. `now` is the clock for the rate window and
/// the creation time (`None`: the database clock).
pub(super) async fn add_to_task(
    conn: &mut PgConnection,
    task_id: i64,
    handles: &[String],
    names: &[String],
    now: Option<i64>,
) -> Result<(), TaskError> {
    if handles.is_empty() && names.is_empty() {
        return Ok(());
    }
    let mut wanted = resolve_handles(conn, handles).await?;
    let mut keys: Vec<String> = Vec::new();
    let mut spellings: Vec<&String> = Vec::new();
    for name in names {
        let key = name_key(name);
        if !keys.contains(&key) {
            keys.push(key);
            spellings.push(name);
        }
    }
    let existing: Vec<(String, i64)> =
        sqlx::query_as("SELECT name_key, id FROM tags WHERE name_key = ANY($1::text[])")
            .bind(&keys)
            .fetch_all(&mut *conn)
            .await?;
    let missing: Vec<String> = keys
        .iter()
        .zip(&spellings)
        .filter(|(key, _)| !existing.iter().any(|(k, _)| k == *key))
        .map(|(_, name)| (*name).clone())
        .collect();
    wanted.extend(existing.iter().map(|(_, id)| *id));
    let current: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM task_tags WHERE task_id = $1")
        .bind(task_id)
        .fetch_all(&mut *conn)
        .await?;
    let mut all = current;
    all.extend(&wanted);
    all.sort_unstable();
    all.dedup();
    if all.len() + missing.len() > TAGS_PER_TASK {
        return Err(TagError::Count.into());
    }
    if !missing.is_empty() {
        wanted.extend(create_tags(conn, &missing, now).await?);
    }
    sqlx::query(
        "INSERT INTO task_tags (task_id, tag_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t
         ON CONFLICT DO NOTHING",
    )
    .bind(task_id)
    .bind(&wanted)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// The tags of one task, sorted by lowercase name.
pub(super) async fn task_tags(
    conn: &mut PgConnection,
    task_id: i64,
) -> Result<Vec<TagView>, TaskError> {
    let rows: Vec<TagRow> = sqlx::query_as(
        "SELECT g.public_id::text, g.name
           FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE tt.task_id = $1
          ORDER BY g.name_key, g.id",
    )
    .bind(task_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(tag_view).collect())
}

/// The tags of several tasks (named by their handles), each list sorted by
/// lowercase name, keyed by task handle.
pub(super) async fn tags_of_tasks(
    conn: &mut PgConnection,
    task_handles: &[String],
) -> Result<HashMap<String, Vec<TagView>>, TaskError> {
    let mut map: HashMap<String, Vec<TagView>> = HashMap::new();
    if task_handles.is_empty() {
        return Ok(map);
    }
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT t.public_id::text, g.public_id::text, g.name
           FROM tasks t
           JOIN task_tags tt ON tt.task_id = t.id
           JOIN tags g ON g.id = tt.tag_id
          WHERE t.public_id = ANY($1::uuid[])
          ORDER BY g.name_key, g.id",
    )
    .bind(task_handles)
    .fetch_all(&mut *conn)
    .await?;
    for (task, id, name) in rows {
        map.entry(task).or_default().push(TagView { id, name });
    }
    Ok(map)
}

/// All tags (at most 100), sorted by lowercase name: the pane's
/// Tags list.
pub(super) async fn all_tags(conn: &mut PgConnection) -> Result<Vec<TagView>, TaskError> {
    let rows: Vec<TagRow> =
        sqlx::query_as("SELECT public_id::text, name FROM tags ORDER BY name_key, id LIMIT 100")
            .fetch_all(&mut *conn)
            .await?;
    Ok(rows.into_iter().map(tag_view).collect())
}

/// Deletes the tag when no task, custom view, event or event template uses it any
/// more, so unused tags do not count toward the 100. Runs in the caller's
/// transaction.
pub(super) async fn delete_if_unused(
    conn: &mut PgConnection,
    tag_id: i64,
) -> Result<(), TaskError> {
    sqlx::query(
        "DELETE FROM tags g
          WHERE g.id = $1
            AND NOT EXISTS (SELECT 1 FROM task_tags tt WHERE tt.tag_id = g.id)
            AND NOT EXISTS (SELECT 1 FROM view_tags vt WHERE vt.tag_id = g.id)
            AND NOT EXISTS (SELECT 1 FROM event_tags et WHERE et.tag_id = g.id)
            AND NOT EXISTS (SELECT 1 FROM event_template_tags tt WHERE tt.tag_id = g.id)",
    )
    .bind(tag_id)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Adds the tag named `raw_name` (without `#`) to the task `task`. Validates the
/// name first ([`validate_tag_name`]), then in a transaction holding the instance lock finds
/// the task (`task_gone`), does nothing when the task has the tag already, and
/// otherwise resolves or creates the tag (`tag_count`, `tag_limit`, `tag_rate`)
/// and links it. Returns the task's tags. Never touches the task row.
pub async fn add_task_tag(
    pool: &PgPool,
    task: &str,
    raw_name: &str,
    now: Option<i64>,
) -> Result<Vec<TagView>, TaskError> {
    let name = validate_tag_name(raw_name)?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let task_id = find_task(&mut tx, task).await?;
    add_to_task(&mut tx, task_id, &[], &[name], now).await?;
    let tags = task_tags(&mut tx, task_id).await?;
    tx.commit().await?;
    Ok(tags)
}

/// Removes the tag `tag` (a handle) from the task `task` (a handle). The task is
/// looked up first (`task_gone`), then the tag (`tag_gone`); a tag the task does not have changes nothing. A tag left with no
/// task and no custom view is deleted in the same transaction. Returns the task's
/// tags.
pub async fn remove_task_tag(
    pool: &PgPool,
    task: &str,
    tag: &str,
) -> Result<Vec<TagView>, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let task_id = find_task(&mut tx, task).await?;
    let tag_id = resolve_handles(&mut tx, &[tag.to_owned()]).await?.remove(0);
    sqlx::query("DELETE FROM task_tags WHERE task_id = $1 AND tag_id = $2")
        .bind(task_id)
        .bind(tag_id)
        .execute(&mut *tx)
        .await?;
    delete_if_unused(&mut tx, tag_id).await?;
    let tags = task_tags(&mut tx, task_id).await?;
    tx.commit().await?;
    Ok(tags)
}

/// Autocomplete: at most [`SEARCH_LIMIT`] tags whose lowercase key
/// starts with the lowercased `prefix`, ordered by key. The match is
/// `starts_with(name_key, $1)`, never `LIKE`, because `_` is a legal name
/// character. A prefix of more than 30 characters, or with a character that
/// cannot be in a tag name, returns an empty list without a query. An empty
/// prefix returns the first tags. The prefix is not logged.
pub async fn search_tags(pool: &PgPool, prefix: &str) -> Result<Vec<TagView>, TaskError> {
    if prefix.chars().take(TAG_MAX + 1).count() > TAG_MAX || !prefix.chars().all(is_tag_char) {
        return Ok(Vec::new());
    }
    let rows: Vec<TagRow> = sqlx::query_as(
        "SELECT public_id::text, name FROM tags
          WHERE starts_with(name_key, $1)
          ORDER BY name_key, id LIMIT $2",
    )
    .bind(name_key(prefix))
    .bind(SEARCH_LIMIT)
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().map(tag_view).collect())
}
