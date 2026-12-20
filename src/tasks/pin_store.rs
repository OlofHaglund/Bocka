//! Pinned views, events and tags (VL004, `design/views.md` "Pinning"): the column
//! `pinned_at` of `views`, `events` and `tags`. Server-only.

use sqlx::{PgConnection, PgPool};

use super::{
    api::{EventLink, PinnedItem, TagView, ViewLink},
    error::TaskError,
    tags::TagError,
    view_store::view_gone,
    views::View,
};

/// Pins or unpins what `view` names. A pinned one that is pinned again keeps its
/// place. The default views cannot be pinned ([`TaskError::ViewGone`]), nor can a
/// handle that does not exist ([`TaskError::ViewGone`], for a tag
/// [`TagError::Gone`]).
pub async fn set_pinned(pool: &PgPool, view: &View, pinned: bool) -> Result<(), TaskError> {
    let (sql, handle) = match view {
        View::Custom(handle) => (
            "UPDATE views SET pinned_at =
                    CASE WHEN $2 THEN COALESCE(pinned_at, clock_timestamp()) END
              WHERE public_id = $1::uuid",
            handle,
        ),
        View::Event(handle) => (
            "UPDATE events SET pinned_at =
                    CASE WHEN $2 THEN COALESCE(pinned_at, clock_timestamp()) END
              WHERE public_id = $1::uuid",
            handle,
        ),
        View::Tag(handle) => (
            "UPDATE tags SET pinned_at =
                    CASE WHEN $2 THEN COALESCE(pinned_at, clock_timestamp()) END
              WHERE public_id = $1::uuid",
            handle,
        ),
        View::Today | View::Tomorrow | View::All => return Err(view_gone()),
    };
    let changed = sqlx::query(sql)
        .bind(handle)
        .bind(pinned)
        .execute(pool)
        .await?
        .rows_affected();
    if changed == 0 {
        if matches!(view, View::Tag(_)) {
            leptos::logging::warn!("tag gone");
            return Err(TagError::Gone.into());
        }
        return Err(view_gone());
    }
    leptos::logging::log!("view pin saved: pinned={pinned}");
    Ok(())
}

/// The pinned views, events and tags for the pane, first pinned first. `events` are
/// the events of the same transaction, which carry the dates to show.
pub(super) async fn pinned(
    conn: &mut PgConnection,
    events: &[EventLink],
) -> Result<Vec<PinnedItem>, TaskError> {
    let rows: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT kind, id, name
           FROM (SELECT 'view' AS kind, public_id::text AS id, name, pinned_at FROM views
                 UNION ALL
                 SELECT 'event', public_id::text, name, pinned_at FROM events
                 UNION ALL
                 SELECT 'tag', public_id::text, name, pinned_at FROM tags) p
          WHERE pinned_at IS NOT NULL
          ORDER BY pinned_at, kind, id",
    )
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(|(kind, id, name)| match kind.as_str() {
            "view" => Some(PinnedItem::View(ViewLink { id, name })),
            "tag" => Some(PinnedItem::Tag(TagView { id, name })),
            _ => events
                .iter()
                .find(|event| event.id == id)
                .cloned()
                .map(PinnedItem::Event),
        })
        .collect())
}
