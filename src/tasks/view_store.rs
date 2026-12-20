//! Database use cases for custom views (VL002, VL003, VL005, `design/views.md`): creating,
//! reading, changing and deleting one.
//! Evaluating a view is in [`super::list`].
//!
//! Conditions are stored as typed columns and
//! evaluated by fixed SQL; nothing here builds SQL from request values.

use sqlx::{PgConnection, PgPool};

use super::{
    api::{TagView, ViewDetail, ViewLink},
    custom_views::{NewView, ViewError, ViewForm, validate_view},
    edit::date_text,
    error::TaskError,
    service::lock_instance,
    tags::TagError,
};

/// Most custom views the instance can have.
pub const MAX_VIEWS: i64 = 20;
/// Most events the instance can have (EV001).
pub const MAX_EVENTS: i64 = 100;
/// Most views and events that can be created within [`VIEW_RATE_WINDOW_SECS`].
pub const MAX_VIEWS_PER_WINDOW: i64 = 5;
/// Length of the rolling creation window, in seconds.
pub const VIEW_RATE_WINDOW_SECS: i64 = 60;

/// The name of the unique index that decides name races.
const NAME_INDEX: &str = "views_name_key";

/// Validates the form, then creates the view.
///
/// Validation first ([`validate_view`]; nothing is written on failure). Then, in
/// one transaction that locks the instance row: the tag handles are resolved among
/// the tags (`tag_gone` for the whole call on any miss), the limit
/// (`view_limit`) and the rate (`view_rate`) are checked, the view and its tag
/// links are inserted. A name that exists already (ignoring case) is
/// `view_name_taken`. Returns the new view's handle and name. `now` is the clock
/// for the rate window and `created_at` (`None`: the database clock).
pub async fn create_view(
    pool: &PgPool,
    form: &ViewForm<'_>,
    now: Option<i64>,
) -> Result<ViewLink, TaskError> {
    let new = validate_view(form).inspect_err(|e| {
        leptos::logging::warn!(
            "view rejected: code={} name_length={}",
            e.code(),
            form.name.chars().count()
        );
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let tag_ids = resolve_tags(&mut tx, &new.tags).await?;
    check_limits(&mut tx, Creating::View, now).await?;
    if name_in_use(&mut tx, &new.name_key).await? {
        leptos::logging::warn!("view name taken");
        return Err(ViewError::NameTaken.into());
    }
    let (view_id, handle) = insert_view(&mut tx, &new, now).await?;
    sqlx::query(
        "INSERT INTO view_tags (view_id, tag_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t",
    )
    .bind(view_id)
    .bind(&tag_ids)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    leptos::logging::log!(
        "view created: name_length={} tags={}",
        new.name.chars().count(),
        tag_ids.len()
    );
    Ok(ViewLink {
        id: handle,
        name: new.name,
    })
}

/// What [`check_limits`] is asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Creating {
    /// A custom view.
    View,
    /// An event (EV001).
    Event,
}

/// Checks the limits on creating: at most [`MAX_VIEWS`] views (`view_limit`) or
/// [`MAX_EVENTS`] events (`event_limit`), each counted on its own, and
/// [`MAX_VIEWS_PER_WINDOW`] of both together created within
/// [`VIEW_RATE_WINDOW_SECS`] (`view_rate`). The caller holds the instance lock.
/// `now` as in [`create_view`].
pub(super) async fn check_limits(
    conn: &mut PgConnection,
    creating: Creating,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let (views, events, recent): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM views), (SELECT count(*) FROM events),
                count(*) FILTER (WHERE created_at >
                    COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                    - make_interval(secs => $1::float8))
           FROM (SELECT created_at FROM views UNION ALL SELECT created_at FROM events) v",
    )
    .bind(VIEW_RATE_WINDOW_SECS as f64)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let (total, most, error) = match creating {
        Creating::View => (views, MAX_VIEWS, ViewError::Limit),
        Creating::Event => (events, MAX_EVENTS, ViewError::EventLimit),
    };
    if total >= most {
        leptos::logging::warn!("{} reached", error.code());
        return Err(error.into());
    }
    if recent >= MAX_VIEWS_PER_WINDOW {
        leptos::logging::warn!("view rate limit hit");
        return Err(ViewError::Rate.into());
    }
    Ok(())
}

/// Whether a custom view or an event already has the name `name_key` (lowercase
/// name). Exact because the caller holds the instance lock, which serialises
/// every creation of a view or an event.
pub(super) async fn name_in_use(
    conn: &mut PgConnection,
    name_key: &str,
) -> Result<bool, TaskError> {
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM views WHERE name_key = $1)
             OR EXISTS (SELECT 1 FROM events WHERE name_key = $1)",
    )
    .bind(name_key)
    .fetch_one(&mut *conn)
    .await?;
    Ok(taken)
}

/// Resolves the view's tag handles to ids; any miss is
/// [`TagError::Gone`].
pub(super) async fn resolve_tags(
    conn: &mut PgConnection,
    handles: &[String],
) -> Result<Vec<i64>, TaskError> {
    if handles.is_empty() {
        return Ok(Vec::new());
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

/// Inserts the view row and returns its internal id and handle. A violation of
/// the unique name index is [`ViewError::NameTaken`].
async fn insert_view(
    conn: &mut PgConnection,
    new: &NewView,
    now: Option<i64>,
) -> Result<(i64, String), TaskError> {
    let (basis, days) = match new.window {
        Some((basis, days)) => (Some(basis.as_str()), Some(days)),
        None => (None, None),
    };
    let result: Result<(i64, String), sqlx::Error> = sqlx::query_as(
        "INSERT INTO views (name, name_key, match_mode, start_from, start_to,
                            due_from, due_to, window_basis, window_days, created_at)
         VALUES ($1, $2, $3, $4::text::date, $5::text::date, $6::text::date,
                 $7::text::date, $8, $9,
                 COALESCE(to_timestamp($10::bigint::float8), clock_timestamp()))
         RETURNING id, public_id::text",
    )
    .bind(&new.name)
    .bind(&new.name_key)
    .bind(new.mode.as_str())
    .bind(date_text(new.start.from))
    .bind(date_text(new.start.to))
    .bind(date_text(new.due.from))
    .bind(date_text(new.due.to))
    .bind(basis)
    .bind(days)
    .bind(now)
    .fetch_one(&mut *conn)
    .await;
    match result {
        Ok(row) => Ok(row),
        Err(sqlx::Error::Database(db)) if db.constraint() == Some(NAME_INDEX) => {
            leptos::logging::warn!("view name taken");
            Err(ViewError::NameTaken.into())
        }
        Err(e) => Err(e.into()),
    }
}

/// The view row of the edit dialog: internal id, name, mode, the four dates, the
/// window's basis and days.
type DetailRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
);

/// The custom view named by `handle` with its conditions (VL005). A malformed or
/// unknown handle, and the handle of a tag, task or event, is
/// [`TaskError::ViewGone`].
pub async fn get_view(pool: &PgPool, handle: &str) -> Result<ViewDetail, TaskError> {
    let Some(handle) = super::validation::parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    // One snapshot, so a save in between cannot give old dates with new tags.
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let row: Option<DetailRow> = sqlx::query_as(
        "SELECT id, name, match_mode, to_char(start_from, 'YYYY-MM-DD'),
                to_char(start_to, 'YYYY-MM-DD'), to_char(due_from, 'YYYY-MM-DD'),
                to_char(due_to, 'YYYY-MM-DD'), window_basis, window_days
           FROM views WHERE public_id = $1::uuid",
    )
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((id, name, match_mode, start_from, start_to, due_from, due_to, basis, days)) = row
    else {
        return Err(view_gone());
    };
    let tags: Vec<(String, String)> = sqlx::query_as(
        "SELECT g.public_id::text, g.name
           FROM view_tags vt JOIN tags g ON g.id = vt.tag_id
          WHERE vt.view_id = $1
          ORDER BY g.name_key, g.id",
    )
    .bind(id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(ViewDetail {
        id: handle,
        name,
        match_mode,
        tags: tags
            .into_iter()
            .map(|(id, name)| TagView { id, name })
            .collect(),
        start_from: start_from.unwrap_or_default(),
        start_to: start_to.unwrap_or_default(),
        due_from: due_from.unwrap_or_default(),
        due_to: due_to.unwrap_or_default(),
        window_basis: basis.unwrap_or_default(),
        window_days: days.map(|d| d.to_string()).unwrap_or_default(),
    })
}

/// Validates the form, then replaces the name and conditions of the custom view
/// named by `handle` (VL005).
///
/// Validation first, as for a create. Then, in one transaction that locks the
/// instance row: the view is found ([`TaskError::ViewGone`], also for the handle of
/// a tag, task or event), the tag handles are resolved (`tag_gone` on any miss), a
/// name that another view or an event has is `view_name_taken` (its own name in
/// another case is fine), the row is updated and its tag links are replaced. Tags
/// the view no longer uses and nothing else does are deleted. The handle, creation
/// time and pin stay. On any error nothing is written.
pub async fn update_view(
    pool: &PgPool,
    handle: &str,
    form: &ViewForm<'_>,
) -> Result<ViewLink, TaskError> {
    let new = validate_view(form).inspect_err(|e| {
        leptos::logging::warn!(
            "view change rejected: code={} name_length={}",
            e.code(),
            form.name.chars().count()
        );
    })?;
    let Some(handle) = super::validation::parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let found: Option<(i64, String)> =
        sqlx::query_as("SELECT id, name_key FROM views WHERE public_id = $1::uuid")
            .bind(&handle)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((id, old_key)) = found else {
        return Err(view_gone());
    };
    let tag_ids = resolve_tags(&mut tx, &new.tags).await?;
    if new.name_key != old_key && name_in_use(&mut tx, &new.name_key).await? {
        leptos::logging::warn!("view name taken");
        return Err(ViewError::NameTaken.into());
    }
    let (basis, days) = match new.window {
        Some((basis, days)) => (Some(basis.as_str()), Some(days)),
        None => (None, None),
    };
    sqlx::query(
        "UPDATE views SET name = $2, name_key = $3, match_mode = $4,
                start_from = $5::text::date, start_to = $6::text::date,
                due_from = $7::text::date, due_to = $8::text::date,
                window_basis = $9, window_days = $10
          WHERE id = $1",
    )
    .bind(id)
    .bind(&new.name)
    .bind(&new.name_key)
    .bind(new.mode.as_str())
    .bind(date_text(new.start.from))
    .bind(date_text(new.start.to))
    .bind(date_text(new.due.from))
    .bind(date_text(new.due.to))
    .bind(basis)
    .bind(days)
    .execute(&mut *tx)
    .await?;
    let removed: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM view_tags WHERE view_id = $1 AND tag_id <> ALL($2::bigint[])
         RETURNING tag_id",
    )
    .bind(id)
    .bind(&tag_ids)
    .fetch_all(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO view_tags (view_id, tag_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&tag_ids)
    .execute(&mut *tx)
    .await?;
    for tag in removed {
        super::tag_store::delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    leptos::logging::log!(
        "view changed: name_length={} tags={}",
        new.name.chars().count(),
        tag_ids.len()
    );
    Ok(ViewLink {
        id: handle,
        name: new.name,
    })
}

/// Deletes the custom view named by `handle` (VL003). Only a row of `views` can be
/// deleted: a malformed or unknown handle, and the handle of a tag, task or event,
/// is [`TaskError::ViewGone`] with nothing written. The view's tag links go with it
/// (cascade); tags left with no task, view or event are deleted in the same
/// transaction. Tasks are not changed.
pub async fn delete_view(pool: &PgPool, handle: &str) -> Result<(), TaskError> {
    let Some(handle) = super::validation::parse_handle(handle) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM views WHERE public_id = $1::uuid")
        .bind(&handle)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(id) = id else {
        return Err(view_gone());
    };
    let tags: Vec<i64> = sqlx::query_scalar("SELECT tag_id FROM view_tags WHERE view_id = $1")
        .bind(id)
        .fetch_all(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM views WHERE id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    for tag in tags {
        super::tag_store::delete_if_unused(&mut tx, tag).await?;
    }
    tx.commit().await?;
    leptos::logging::log!("view deleted");
    Ok(())
}

/// Logs a missing view or event (never the handle) and returns
/// [`TaskError::ViewGone`].
pub(super) fn view_gone() -> TaskError {
    leptos::logging::warn!("view gone");
    TaskError::ViewGone
}
