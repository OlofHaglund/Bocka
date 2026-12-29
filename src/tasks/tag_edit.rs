//! Database use cases for changing a tag itself (TA004, `design/tags.md` "Renaming
//! and deleting"): where it is used, renaming it, and deleting it.
//!
//! The writers run in one transaction holding the instance lock, so either
//! everything follows the change or nothing is written. Names are never logged.

use sqlx::{PgConnection, PgPool};

use super::{
    api::TagView,
    error::TaskError,
    event_pause,
    service::lock_instance,
    tag_api::{TagUsage, TagUser, TagUserKind},
    tag_store::{delete_if_unused, descendants, resolve_handles},
    tags::{
        TAG_SEPARATOR, TagError, name_key, parent_name, parse_title, rename_in_text,
        validate_tag_name,
    },
    validation::parse_handle,
};

/// A tag as found for a change: internal id, name, key and parent.
#[derive(sqlx::FromRow)]
struct Found {
    /// The internal id.
    id: i64,
    /// The display name.
    name: String,
    /// The key it is found by.
    name_key: String,
    /// The parent of a sub tag.
    parent_id: Option<i64>,
}

/// The tag named by `handle`, else [`TagError::Gone`].
async fn find_tag(conn: &mut PgConnection, handle: &str) -> Result<Found, TaskError> {
    let id = resolve_handles(conn, &[handle.to_owned()]).await?.remove(0);
    Ok(
        sqlx::query_as("SELECT id, name, name_key, parent_id FROM tags WHERE id = $1")
            .bind(id)
            .fetch_one(&mut *conn)
            .await?,
    )
}

/// The internal ids of a tag and all its sub tags.
async fn family(conn: &mut PgConnection, tag: &Found) -> Result<Vec<i64>, TaskError> {
    Ok(
        sqlx::query_scalar("SELECT id FROM tags WHERE id = $1 OR starts_with(name_key, $2 || '/')")
            .bind(tag.id)
            .bind(&tag.name_key)
            .fetch_all(&mut *conn)
            .await?,
    )
}

/// The custom views, events and event templates that use one of the tags `ids`, with
/// whether each is left with nothing to go by without them: a view with no other
/// tag, date or window, an event or event template with no other tag. Sorted by kind
/// and name.
async fn users(conn: &mut PgConnection, ids: &[i64]) -> Result<Vec<(TagUser, bool)>, TaskError> {
    let rows: Vec<(String, String, String, bool)> = sqlx::query_as(
        "SELECT kind, handle, name, emptied FROM (
            SELECT 1 AS place, 'view' AS kind, v.public_id::text AS handle, v.name,
                   v.start_from IS NULL AND v.start_to IS NULL AND v.due_from IS NULL
                     AND v.due_to IS NULL AND v.window_basis IS NULL
                     AND NOT EXISTS (SELECT 1 FROM view_tags o
                          WHERE o.view_id = v.id AND o.tag_id <> ALL($1::bigint[])) AS emptied
              FROM views v
             WHERE EXISTS (SELECT 1 FROM view_tags u
                    WHERE u.view_id = v.id AND u.tag_id = ANY($1::bigint[]))
            UNION ALL
            SELECT 2, 'event', e.public_id::text, e.name,
                   NOT EXISTS (SELECT 1 FROM event_tags o
                          WHERE o.event_id = e.id AND o.tag_id <> ALL($1::bigint[]))
              FROM events e
             WHERE EXISTS (SELECT 1 FROM event_tags u
                    WHERE u.event_id = e.id AND u.tag_id = ANY($1::bigint[]))
            UNION ALL
            SELECT 3, 'template', t.public_id::text, t.name,
                   NOT EXISTS (SELECT 1 FROM event_template_tags o
                          WHERE o.template_id = t.id AND o.tag_id <> ALL($1::bigint[]))
              FROM event_templates t
             WHERE EXISTS (SELECT 1 FROM event_template_tags u
                    WHERE u.template_id = t.id AND u.tag_id = ANY($1::bigint[]))
         ) used
         ORDER BY place, lower(name), handle",
    )
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(kind, id, name, emptied)| {
            let kind = match kind.as_str() {
                "view" => TagUserKind::View,
                "event" => TagUserKind::Event,
                _ => TagUserKind::EventTemplate,
            };
            (TagUser { kind, id, name }, emptied)
        })
        .collect())
}

/// The sub tags of `tag` at every level, sorted by name.
async fn sub_tags(conn: &mut PgConnection, tag: &Found) -> Result<Vec<TagView>, TaskError> {
    descendants(conn, tag.id).await
}

/// Where the tag `handle` and its sub tags are used, for the rename and delete
/// dialogs. Read-only. A malformed or unknown handle is [`TagError::Gone`].
pub async fn tag_usage(pool: &PgPool, handle: &str) -> Result<TagUsage, TaskError> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let tag = find_tag(&mut tx, handle).await?;
    let ids = family(&mut tx, &tag).await?;
    let tasks: i64 = sqlx::query_scalar(
        "SELECT count(DISTINCT task_id) FROM task_tags WHERE tag_id = ANY($1::bigint[])",
    )
    .bind(&ids)
    .fetch_one(&mut *tx)
    .await?;
    let sub_tags = sub_tags(&mut tx, &tag).await?;
    let (emptied, kept): (Vec<_>, Vec<_>) = users(&mut tx, &ids)
        .await?
        .into_iter()
        .partition(|(_, emptied)| *emptied);
    tx.commit().await?;
    Ok(TagUsage {
        name: tag.name,
        sub_tags,
        tasks,
        deleted: emptied.into_iter().map(|(user, _)| user).collect(),
        changed: kept.into_iter().map(|(user, _)| user).collect(),
    })
}

/// Gives the tag `handle` the new name `raw` (TA004).
///
/// `raw` is the tag's own part of the name: for a sub tag the part after the last
/// `/`. It is trimmed and must be one valid segment ([`TagError::Name`],
/// [`TagError::Long`]). The names of the sub tags follow; one that gets longer than
/// a tag name may be is [`TagError::Long`]. Another tag with the new name is
/// [`TagError::Taken`]; the same name in another case is fine. Templates keep tags
/// as words, so those words are changed too; a template text that the new name
/// makes too long is [`TagError::Template`]. The handle, links and pin stay. On any
/// error nothing is written.
pub async fn rename_tag(pool: &PgPool, handle: &str, raw: &str) -> Result<(), TaskError> {
    let segment = validate_tag_name(raw)?;
    if segment.contains(TAG_SEPARATOR) {
        return Err(TagError::Name.into());
    }
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let tag = find_tag(&mut tx, handle).await?;
    let name = match parent_name(&tag.name) {
        Some(parent) => format!("{parent}{TAG_SEPARATOR}{segment}"),
        None => segment,
    };
    validate_tag_name(&name)?;
    let key = name_key(&name);
    if key != tag.name_key {
        let taken: bool =
            sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM tags WHERE name_key = $1)")
                .bind(&key)
                .fetch_one(&mut *tx)
                .await?;
        if taken {
            leptos::logging::warn!("tag name taken");
            return Err(TagError::Taken.into());
        }
    }
    // The new name is free, so no sub tag of it exists either and the keys written
    // below cannot collide.
    let depth = tag.name.split(TAG_SEPARATOR).count();
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT id, name FROM tags WHERE id = ANY($1::bigint[])")
            .bind(family(&mut tx, &tag).await?)
            .fetch_all(&mut *tx)
            .await?;
    for (id, old) in &rows {
        let new = std::iter::once(name.as_str())
            .chain(old.split(TAG_SEPARATOR).skip(depth))
            .collect::<Vec<_>>()
            .join("/");
        let new = validate_tag_name(&new)?;
        sqlx::query("UPDATE tags SET name = $2, name_key = $3 WHERE id = $1")
            .bind(id)
            .bind(&new)
            .bind(name_key(&new))
            .execute(&mut *tx)
            .await?;
    }
    rename_in_templates(&mut tx, &tag.name_key, &name).await?;
    tx.commit().await?;
    leptos::logging::log!("tag renamed: sub_tags={}", rows.len().saturating_sub(1));
    Ok(())
}

/// Changes the words of the tag `old_key` and its sub tags in the texts of task
/// templates and their subtasks (TK015), event template tasks and actions (TK012) to
/// `new_name`. A text that breaks the template
/// text rules afterwards is [`TagError::Template`].
async fn rename_in_templates(
    conn: &mut PgConnection,
    old_key: &str,
    new_name: &str,
) -> Result<(), TaskError> {
    // A text is found by the id of its template or task and a key within it: none for a
    // task template, the position for a subtask or an event template's task, trigger and
    // position for an action.
    for (select, update) in [
        (
            "SELECT id, '', text FROM task_templates WHERE strpos(text, '#') > 0",
            "UPDATE task_templates SET text = $3 WHERE id = $1 AND $2::text = ''",
        ),
        (
            "SELECT template_id, position::text, text FROM task_template_subtasks
              WHERE strpos(text, '#') > 0",
            "UPDATE task_template_subtasks SET text = $3
              WHERE template_id = $1 AND position::text = $2::text",
        ),
        (
            "SELECT template_id, position::text, text FROM event_template_tasks
              WHERE strpos(text, '#') > 0",
            "UPDATE event_template_tasks SET text = $3
              WHERE template_id = $1 AND position::text = $2::text",
        ),
        (
            "SELECT task_id, trigger || ' ' || position, text FROM task_actions
              WHERE strpos(text, '#') > 0",
            "UPDATE task_actions SET text = $3
              WHERE task_id = $1 AND trigger || ' ' || position = $2::text",
        ),
    ] {
        let texts: Vec<(i64, String, String)> =
            sqlx::query_as(select).fetch_all(&mut *conn).await?;
        for (id, key, text) in texts {
            let Some(new) = rename_in_text(&text, old_key, new_name) else {
                continue;
            };
            if parse_title(&new).is_err() {
                leptos::logging::warn!("tag not renamed: code=tag_template");
                return Err(TagError::Template.into());
            }
            sqlx::query(update)
                .bind(id)
                .bind(key)
                .bind(&new)
                .execute(&mut *conn)
                .await?;
        }
    }
    Ok(())
}

/// Deletes the tag `handle` with its sub tags (TA004).
///
/// `confirmed` holds the handles the owner was shown and agreed to delete, separated
/// by whitespace: the sub tags, and the views, events and event templates that have
/// nothing else to go by. When something would be deleted that is not in it,
/// nothing is written and the result is [`TagError::Confirm`]. Other views, events
/// and event templates lose the tag; tasks lose it and are otherwise unchanged. A
/// parent tag nothing uses any more goes too, as in every cleanup. Template texts
/// are left alone. Returns the handles of the deleted tags.
pub async fn delete_tag(
    pool: &PgPool,
    handle: &str,
    confirmed: &str,
) -> Result<Vec<String>, TaskError> {
    let confirmed: Vec<String> = confirmed
        .split_whitespace()
        .filter_map(parse_handle)
        .collect();
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let tag = find_tag(&mut tx, handle).await?;
    let ids = family(&mut tx, &tag).await?;
    let sub_tags = sub_tags(&mut tx, &tag).await?;
    let emptied: Vec<TagUser> = users(&mut tx, &ids)
        .await?
        .into_iter()
        .filter_map(|(user, emptied)| emptied.then_some(user))
        .collect();
    if sub_tags
        .iter()
        .map(|sub| &sub.id)
        .chain(emptied.iter().map(|user| &user.id))
        .any(|id| !confirmed.contains(id))
    {
        leptos::logging::warn!("tag not deleted: code=tag_confirm");
        return Err(TagError::Confirm.into());
    }
    let handles = |kind: TagUserKind| -> Vec<&str> {
        emptied
            .iter()
            .filter(|user| user.kind == kind)
            .map(|user| user.id.as_str())
            .collect()
    };
    let paused: Vec<i64> = sqlx::query_scalar(
        "SELECT DISTINCT p.task_id FROM event_pauses p JOIN events e ON e.id = p.event_id
          WHERE e.public_id = ANY($1::uuid[])",
    )
    .bind(handles(TagUserKind::Event))
    .fetch_all(&mut *tx)
    .await?;
    for (statement, kind) in [
        (
            "DELETE FROM views WHERE public_id = ANY($1::uuid[])",
            TagUserKind::View,
        ),
        (
            "DELETE FROM events WHERE public_id = ANY($1::uuid[])",
            TagUserKind::Event,
        ),
        (
            "DELETE FROM event_templates WHERE public_id = ANY($1::uuid[])",
            TagUserKind::EventTemplate,
        ),
    ] {
        sqlx::query(statement)
            .bind(handles(kind))
            .execute(&mut *tx)
            .await?;
    }
    // Tasks that a deleted event had moved go back, as in `delete_event`.
    event_pause::settle(&mut tx, &paused, None, None).await?;
    for statement in [
        "DELETE FROM task_tags WHERE tag_id = ANY($1::bigint[])",
        "DELETE FROM view_tags WHERE tag_id = ANY($1::bigint[])",
        "DELETE FROM event_tags WHERE tag_id = ANY($1::bigint[])",
        "DELETE FROM event_template_tags WHERE tag_id = ANY($1::bigint[])",
    ] {
        sqlx::query(statement).bind(&ids).execute(&mut *tx).await?;
    }
    let gone: Vec<String> = sqlx::query_scalar(
        "DELETE FROM tags WHERE id = ANY($1::bigint[]) RETURNING public_id::text",
    )
    .bind(&ids)
    .fetch_all(&mut *tx)
    .await?;
    if let Some(parent) = tag.parent_id {
        delete_if_unused(&mut tx, parent).await?;
    }
    tx.commit().await?;
    leptos::logging::log!(
        "tag deleted: sub_tags={} views_events_templates={}",
        sub_tags.len(),
        emptied.len()
    );
    Ok(gone)
}
