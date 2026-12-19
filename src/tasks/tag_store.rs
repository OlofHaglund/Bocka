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
    tags::{TAGS_PER_TASK, TagError, ancestor_names, is_tag_prefix, name_key, validate_tag_name},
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
pub(super) async fn resolve_handles(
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

/// The number of tags that creating `names` would add: the names and their
/// ancestors (TA003) whose keys do not exist yet, each key counted once.
pub(crate) async fn count_new(conn: &mut PgConnection, names: &[&str]) -> Result<i64, TaskError> {
    let mut keys: Vec<String> = Vec::new();
    for name in names {
        for part in ancestor_names(name).into_iter().chain([*name]) {
            let key = name_key(part);
            if !keys.contains(&key) {
                keys.push(key);
            }
        }
    }
    let existing: i64 =
        sqlx::query_scalar("SELECT count(*) FROM tags WHERE name_key = ANY($1::text[])")
            .bind(&keys)
            .fetch_one(&mut *conn)
            .await?;
    Ok(keys.len() as i64 - existing)
}

/// The id of the parent of the tag `name`, creating each missing ancestor first
/// (TA003): `a/b/c` resolves or creates `a`, then `a/b`, found by `name_key` (so
/// an existing `A` is reused and keeps its display name). `None` for a main tag.
/// Checks no limit: the caller counts the new tags first ([`count_new`]). Runs in
/// the caller's locked transaction. `now` is the creation time of new ancestors
/// (`None`: the database clock).
pub(crate) async fn ensure_parent(
    conn: &mut PgConnection,
    name: &str,
    now: Option<i64>,
) -> Result<Option<i64>, TaskError> {
    let mut parent: Option<i64> = None;
    for ancestor in ancestor_names(name) {
        let key = name_key(ancestor);
        let found: Option<i64> = sqlx::query_scalar("SELECT id FROM tags WHERE name_key = $1")
            .bind(&key)
            .fetch_optional(&mut *conn)
            .await?;
        let id = match found {
            Some(id) => id,
            None => {
                sqlx::query_scalar(
                    "INSERT INTO tags (name, name_key, parent_id, created_at)
                     VALUES ($1, $2, $3,
                             COALESCE(to_timestamp($4::bigint::float8), clock_timestamp()))
                     RETURNING id",
                )
                .bind(ancestor)
                .bind(&key)
                .bind(parent)
                .bind(now)
                .fetch_one(&mut *conn)
                .await?
            }
        };
        parent = Some(id);
    }
    Ok(parent)
}

/// Creates the tags `names` (none of them exists yet) with their missing
/// ancestors (TA003), and returns the ids of `names` in order. Checks the limit
/// and the creation rate for all new tags, ancestors included, first. Names are
/// created main tags first, so a name that is also an ancestor of another keeps
/// its own spelling. The insert tolerates a concurrent duplicate (`ON CONFLICT DO
/// NOTHING` and a second select), though the instance lock already serialises
/// writers.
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
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    let new = count_new(conn, &refs).await?;
    if total + new > MAX_TAGS {
        leptos::logging::warn!("tag limit reached");
        return Err(TagError::Limit.into());
    }
    if recent + new > MAX_NEW_TAGS_PER_WINDOW {
        leptos::logging::warn!("tag rate limit hit");
        return Err(TagError::Rate.into());
    }
    let mut order: Vec<usize> = (0..names.len()).collect();
    order.sort_by_key(|&i| ancestor_names(&names[i]).len());
    let mut ids = vec![0; names.len()];
    for i in order {
        let name = &names[i];
        let key = name_key(name);
        let parent = ensure_parent(conn, name, now).await?;
        let inserted: Option<i64> = sqlx::query_scalar(
            "INSERT INTO tags (name, name_key, parent_id, created_at)
             VALUES ($1, $2, $3, COALESCE(to_timestamp($4::bigint::float8), clock_timestamp()))
             ON CONFLICT (name_key) DO NOTHING
             RETURNING id",
        )
        .bind(name)
        .bind(&key)
        .bind(parent)
        .bind(now)
        .fetch_optional(&mut *conn)
        .await?;
        ids[i] = match inserted {
            Some(id) => id,
            None => {
                sqlx::query_scalar("SELECT id FROM tags WHERE name_key = $1")
                    .bind(&key)
                    .fetch_one(&mut *conn)
                    .await?
            }
        };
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

/// The main tags (no parent, TA003; at most 100), sorted by lowercase name: the
/// pane's Tags list. Sub tags are reached from their main tag's view.
pub(super) async fn main_tags(conn: &mut PgConnection) -> Result<Vec<TagView>, TaskError> {
    let rows: Vec<TagRow> = sqlx::query_as(
        "SELECT public_id::text, name FROM tags WHERE parent_id IS NULL
          ORDER BY name_key, id LIMIT 100",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(tag_view).collect())
}

/// The sub tags of the tag `tag_id` at every level (TA003), sorted by
/// lowercase name: the "Sub tags" line of a tag view. Matched by the key prefix
/// `name_key || '/'` with `starts_with` (never `LIKE`).
pub(super) async fn descendants(
    conn: &mut PgConnection,
    tag_id: i64,
) -> Result<Vec<TagView>, TaskError> {
    let rows: Vec<TagRow> = sqlx::query_as(
        "SELECT s.public_id::text, s.name
           FROM tags g JOIN tags s ON starts_with(s.name_key, g.name_key || '/')
          WHERE g.id = $1
          ORDER BY s.name_key, s.id LIMIT 100",
    )
    .bind(tag_id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows.into_iter().map(tag_view).collect())
}

/// The parent of the tag `tag_id` (TA003), `None` for a main tag.
pub(super) async fn parent(
    conn: &mut PgConnection,
    tag_id: i64,
) -> Result<Option<TagView>, TaskError> {
    let row: Option<TagRow> = sqlx::query_as(
        "SELECT p.public_id::text, p.name
           FROM tags g JOIN tags p ON p.id = g.parent_id
          WHERE g.id = $1",
    )
    .bind(tag_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.map(tag_view))
}

/// Deletes the tag when no task, custom view, event or event template uses it any
/// more and it has no sub tag (TA003), so unused tags do not count toward the
/// 100. When a sub tag is deleted, its parent is checked the same way, up to the
/// main tag. Runs in the caller's transaction.
pub(super) async fn delete_if_unused(
    conn: &mut PgConnection,
    tag_id: i64,
) -> Result<(), TaskError> {
    let mut next = Some(tag_id);
    while let Some(id) = next {
        let deleted: Option<Option<i64>> = sqlx::query_scalar(
            "DELETE FROM tags g
              WHERE g.id = $1
                AND NOT EXISTS (SELECT 1 FROM task_tags tt WHERE tt.tag_id = g.id)
                AND NOT EXISTS (SELECT 1 FROM view_tags vt WHERE vt.tag_id = g.id)
                AND NOT EXISTS (SELECT 1 FROM event_tags et WHERE et.tag_id = g.id)
                AND NOT EXISTS (SELECT 1 FROM event_template_tags tt WHERE tt.tag_id = g.id)
                AND NOT EXISTS (SELECT 1 FROM tags s WHERE s.parent_id = g.id)
          RETURNING g.parent_id",
        )
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?;
        next = deleted.flatten();
    }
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

/// Autocomplete: at most [`SEARCH_LIMIT`] tags, sub tags included (TA003), whose
/// lowercase key starts with the lowercased `prefix`, ordered by key. The match
/// is `starts_with(name_key, $1)`, never `LIKE`, because `_` is a legal name
/// character. A prefix of more than 60 characters, or with a character that
/// cannot be in a tag name (other than `/`), returns an empty list without a
/// query. An empty prefix returns the first tags. The prefix is not logged.
pub async fn search_tags(pool: &PgPool, prefix: &str) -> Result<Vec<TagView>, TaskError> {
    if !is_tag_prefix(prefix) {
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
