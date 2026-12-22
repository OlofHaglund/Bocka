//! Database use case for listing tasks (TK002, VL001, TA002, VL002, TA003): the active
//! tasks and the tasks completed today of one view, plus the data of the left pane
//! and of the create form's prefill.
//!
//! Every view is a fixed SQL text chosen by the [`View`] variant. A tag or custom
//! view handle is a bound parameter; the custom view's conditions are read by the
//! database from the stored row. Time: `now` is seconds since the Unix epoch
//! (`None`: the database clock); `zone` must already be validated
//! ([`super::timezone::resolve`]).

use sqlx::{PgConnection, PgPool};

use super::{
    api::{EventLink, PhaseDates, Prefill, TagView, TaskList, TaskView, ViewLink},
    error::TaskError,
    old_events, phase_store, pin_store, recur_store,
    subtask_store::{self, Children},
    tag_store,
    views::View,
};

/// Most rows a list shows, subtasks included.
const MAX_ROWS: usize = 500;

/// Builds the SQL of the active-task query for one view predicate. The first
/// column is today's date in the zone; a `LEFT JOIN` keeps one row (with `NULL`
/// task columns) when the list is empty, so today is always returned in the same
/// statement that uses it. `$1` zone, `$2` now, `$3` handle (tag and
/// custom views only). `$with` adds a CTE, `$from` adds a table to the task query.
macro_rules! active_sql {
    ($with:expr, $from:expr, $predicate:expr) => {
        concat!(
            "WITH c AS (SELECT (COALESCE(to_timestamp($2::bigint::float8), now())
                                AT TIME ZONE $1::text)::date AS today)",
            $with,
            " SELECT to_char(c.today, 'YYYY-MM-DD'), t.public_id::text, t.title,
                    to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.start_date, 'YYYY-MM-DD'),
                    to_char(t.remind_at, 'HH24:MI')
               FROM c LEFT JOIN LATERAL (
                    SELECT t.id, t.public_id, t.title, t.due_date, t.start_date, t.remind_at,
                           t.created_at
                      FROM tasks t",
            $from,
            " WHERE t.completed_at IS NULL AND ",
            $predicate,
            "
                     ORDER BY t.created_at DESC, t.id DESC LIMIT 500) t ON true
              ORDER BY t.created_at DESC NULLS LAST, t.id DESC NULLS LAST"
        )
    };
}

/// Builds the SQL of the completed-today query for one predicate. Same
/// parameters and pieces as [`active_sql`]. The task source is a subquery that
/// also lists a recurring task checked today (it is still active) with the dates
/// it had before the check, completed at its latest check; the predicate sees
/// those dates as `t.due_date` and `t.start_date`.
macro_rules! completed_sql {
    ($with:expr, $from:expr, $predicate:expr) => {
        concat!(
            "WITH c AS (SELECT (COALESCE(to_timestamp($2::bigint::float8), now())
                                AT TIME ZONE $1::text)::date AS today)",
            $with,
            " SELECT t.public_id::text, t.title,
                    to_char(t.due_date, 'YYYY-MM-DD'), to_char(t.start_date, 'YYYY-MM-DD'),
                    NULL::text
               FROM (SELECT t.id, t.public_id, t.title,
                            CASE WHEN t.completed_at IS NULL THEN r.prev_due_date
                                 ELSE t.due_date END AS due_date,
                            CASE WHEN t.completed_at IS NULL THEN r.prev_start_date
                                 ELSE t.start_date END AS start_date,
                            COALESCE(t.completed_at, t.last_completed_at) AS completed_at
                       FROM tasks t LEFT JOIN task_recurrence r ON r.task_id = t.id
                      WHERE t.completed_at IS NOT NULL
                         OR (r.task_id IS NOT NULL AND t.last_completed_at IS NOT NULL)) t, c",
            $from,
            " WHERE t.completed_at IS NOT NULL
                AND (t.completed_at AT TIME ZONE $1::text)::date = c.today AND ",
            $predicate,
            "
              ORDER BY t.completed_at DESC, t.id DESC LIMIT 500"
        )
    };
}

/// The CTE that reads the custom view named by `$3`.
macro_rules! custom_with {
    () => {
        ", v AS (SELECT * FROM views WHERE public_id = $3::uuid)"
    };
}

/// The CTE that reads the event named by `$3`.
macro_rules! event_with {
    () => {
        ", e AS (SELECT * FROM events WHERE public_id = $3::uuid)"
    };
}

/// The condition that the task's tag `g` is the tag `k` or one of its sub tags
/// (TA003): the same row, or a key that starts with `k`'s key and `/`. Prefix
/// matching uses `starts_with` (never `LIKE`), so `_` and `%` in names are plain
/// characters and `#ab` is not under `#a`.
macro_rules! includes_sub_tags {
    () => {
        "(g.id = k.id OR starts_with(g.name_key, k.name_key || '/'))"
    };
}

/// The predicate of an event view: the task has at least one of the event's tags
/// or one of their sub tags (TA003).
macro_rules! event_predicate {
    () => {
        concat!(
            "EXISTS (SELECT 1 FROM event_tags et JOIN tags k ON k.id = et.tag_id,
                           task_tags tt JOIN tags g ON g.id = tt.tag_id
                  WHERE et.event_id = e.id AND tt.task_id = t.id AND ",
            includes_sub_tags!(),
            ")"
        )
    };
}

/// The extra condition of an event view's active list (EV006, `design/events.md`
/// "Repeating tasks in an event view"): a task is left out when it has an active
/// repeat rule, was checked after the event was created and its due date is after
/// the end of its phase in the event (Before: start − 1, On the start day: the
/// start, During: the end; After never ends). Computed from the current dates at
/// every read; anything unknown (no due date, no check, After) keeps the task.
macro_rules! event_active_predicate {
    () => {
        concat!(
            event_predicate!(),
            " AND NOT COALESCE(
                EXISTS (SELECT 1 FROM task_recurrence r WHERE r.task_id = t.id AND r.active)
                AND t.last_completed_at > e.created_at
                AND t.due_date > CASE COALESCE((SELECT p.phase FROM event_task_phases p
                                                 WHERE p.event_id = e.id AND p.task_id = t.id),
                                                'before')
                                    WHEN 'before' THEN e.start_date - 1
                                    WHEN 'start_day' THEN e.start_date
                                    WHEN 'during' THEN e.end_date
                                 END,
                false)"
        )
    };
}

/// The predicate of a tag view: the task has the tag named by `$3` or one of its
/// sub tags (TA003).
macro_rules! tag_predicate {
    () => {
        concat!(
            "EXISTS (SELECT 1 FROM task_tags tt JOIN tags g ON g.id = tt.tag_id, tags k
                  WHERE tt.task_id = t.id AND k.public_id = $3::uuid AND ",
            includes_sub_tags!(),
            ")"
        )
    };
}

/// The predicate of a custom view, from the view row `v` and today `c.today`:
/// with `all` every present condition must hold (each tag is one condition), with
/// `any` at least one present condition must hold. A condition is present when
/// the view has tags, a start or due range with at least one end, or a window; a
/// task without the date of a range or window never matches it. A tag condition
/// includes the tag's sub tags (TA003).
macro_rules! custom_predicate {
    () => {
        concat!("(
        (v.match_mode = 'all'
         AND (NOT EXISTS (SELECT 1 FROM view_tags vt WHERE vt.view_id = v.id)
              OR NOT EXISTS (SELECT 1 FROM view_tags vt JOIN tags k ON k.id = vt.tag_id
                              WHERE vt.view_id = v.id
                  AND NOT EXISTS (SELECT 1 FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
                                   WHERE tt.task_id = t.id AND ", includes_sub_tags!(), ")))
         AND ((v.start_from IS NULL AND v.start_to IS NULL)
              OR COALESCE((v.start_from IS NULL OR t.start_date >= v.start_from)
                          AND (v.start_to IS NULL OR t.start_date <= v.start_to), false))
         AND ((v.due_from IS NULL AND v.due_to IS NULL)
              OR COALESCE((v.due_from IS NULL OR t.due_date >= v.due_from)
                          AND (v.due_to IS NULL OR t.due_date <= v.due_to), false))
         AND (v.window_basis IS NULL
              OR COALESCE(CASE v.window_basis
                    WHEN 'due' THEN t.due_date BETWEEN c.today AND c.today + v.window_days
                    ELSE t.start_date BETWEEN c.today AND c.today + v.window_days END, false)))
        OR
        (v.match_mode = 'any'
         AND (EXISTS (SELECT 1 FROM view_tags vt JOIN tags k ON k.id = vt.tag_id,
                             task_tags tt JOIN tags g ON g.id = tt.tag_id
                       WHERE vt.view_id = v.id AND tt.task_id = t.id AND ", includes_sub_tags!(), ")
              OR ((v.start_from IS NOT NULL OR v.start_to IS NOT NULL)
                  AND COALESCE((v.start_from IS NULL OR t.start_date >= v.start_from)
                               AND (v.start_to IS NULL OR t.start_date <= v.start_to), false))
              OR ((v.due_from IS NOT NULL OR v.due_to IS NOT NULL)
                  AND COALESCE((v.due_from IS NULL OR t.due_date >= v.due_from)
                               AND (v.due_to IS NULL OR t.due_date <= v.due_to), false))
              OR (v.window_basis IS NOT NULL
                  AND COALESCE(CASE v.window_basis
                        WHEN 'due' THEN t.due_date BETWEEN c.today AND c.today + v.window_days
                        ELSE t.start_date BETWEEN c.today AND c.today + v.window_days END, false))))
        )")
    };
}

/// The fixed active-task SQL of a view (`design/views.md`).
fn active_sql(view: &View) -> &'static str {
    match view {
        View::Today => active_sql!(
            "",
            "",
            "t.due_date <= c.today AND (t.start_date IS NULL OR t.start_date <= c.today)"
        ),
        View::Tomorrow => active_sql!(
            "",
            "",
            "t.due_date = c.today + 1 AND (t.start_date IS NULL OR t.start_date <= c.today + 1)"
        ),
        View::All => active_sql!("", "", "TRUE"),
        View::Tag(_) => active_sql!("", "", tag_predicate!()),
        View::Custom(_) => active_sql!(custom_with!(), ", v", custom_predicate!()),
        View::Event(_) => active_sql!(event_with!(), ", e", event_active_predicate!()),
    }
}

/// The fixed completed-today SQL of a view: the due-date rule for the default
/// views, the tag for a tag view, all conditions for a custom view.
fn completed_sql(view: &View) -> &'static str {
    match view {
        View::Today => completed_sql!("", "", "t.due_date <= c.today"),
        View::Tomorrow => completed_sql!("", "", "t.due_date = c.today + 1"),
        View::All => completed_sql!("", "", "TRUE"),
        View::Tag(_) => completed_sql!("", "", tag_predicate!()),
        View::Custom(_) => completed_sql!(custom_with!(), ", v", custom_predicate!()),
        View::Event(_) => completed_sql!(event_with!(), ", e", event_predicate!()),
    }
}

/// One task row as selected: handle, title, due date, start date, reminder time
/// (completed rows have none).
type TaskRow = (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// One active-task row as selected: today's date, then a [`TaskRow`].
type ActiveRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// A custom view row as selected for the prefill: internal id, mode and the four
/// range dates.
type CustomRow = (
    i64,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// An event row as selected: internal id, handle, name, start, end, number of
/// paused tasks.
type EventRow = (i64, String, String, String, String, i64);

/// The SQL that selects events (all, or one by handle in `$1`; `NULL` handle
/// means all), oldest first.
const EVENTS_SQL: &str = "SELECT e.id, e.public_id::text, e.name,
            to_char(e.start_date, 'YYYY-MM-DD'), to_char(e.end_date, 'YYYY-MM-DD'),
            (SELECT count(*) FROM event_pauses p WHERE p.event_id = e.id)
       FROM events e
      WHERE $1::uuid IS NULL OR e.public_id = $1::uuid
      ORDER BY e.created_at, e.id";

/// Turns an event row into the DTO.
fn event_link((_, id, name, start_date, end_date, paused): EventRow) -> EventLink {
    EventLink {
        id,
        name,
        start_date,
        end_date,
        paused,
    }
}

/// Turns a selected row into the view model (without tags); a row without a
/// handle (the empty-list placeholder) gives `None`.
fn to_view(row: TaskRow) -> Option<TaskView> {
    let (id, title, due_date, start_date, remind_at) = row;
    Some(TaskView {
        id: id?,
        title: title?,
        due_date,
        start_date,
        remind_at,
        tags: Vec::new(),
        recurrence: None,
        phase: None,
        parent: None,
        subtasks: Vec::new(),
        subtasks_done: 0,
        subtasks_total: 0,
    })
}

/// A single exact day of a range: the date when `from` equals `to`.
fn exact_day(from: Option<String>, to: Option<String>) -> Option<String> {
    match (from, to) {
        (Some(from), Some(to)) if from == to => Some(from),
        _ => None,
    }
}

/// Checks that the tag or custom view named by `view` exists and returns the
/// view to show with the form prefill for it. An unknown handle gives Today and
/// no prefill.
/// Tag views prefill their tag; custom views with `all` prefill their tags and a
/// start or due date that is a single exact day.
async fn resolve(conn: &mut PgConnection, view: View) -> Result<(View, Prefill), TaskError> {
    match &view {
        View::Tag(handle) => {
            let tag: Option<(String, String)> =
                sqlx::query_as("SELECT public_id::text, name FROM tags WHERE public_id = $1::uuid")
                    .bind(handle)
                    .fetch_optional(&mut *conn)
                    .await?;
            Ok(match tag {
                Some((id, name)) => (
                    view,
                    Prefill {
                        tags: vec![TagView { id, name }],
                        ..Prefill::default()
                    },
                ),
                None => unknown_view(),
            })
        }
        View::Custom(handle) => {
            let row: Option<CustomRow> = sqlx::query_as(
                "SELECT id, match_mode, to_char(start_from, 'YYYY-MM-DD'),
                        to_char(start_to, 'YYYY-MM-DD'), to_char(due_from, 'YYYY-MM-DD'),
                        to_char(due_to, 'YYYY-MM-DD')
                   FROM views WHERE public_id = $1::uuid",
            )
            .bind(handle)
            .fetch_optional(&mut *conn)
            .await?;
            let Some((id, mode, start_from, start_to, due_from, due_to)) = row else {
                return Ok(unknown_view());
            };
            if mode != "all" {
                return Ok((view, Prefill::default()));
            }
            let tags: Vec<(String, String)> = sqlx::query_as(
                "SELECT g.public_id::text, g.name
                   FROM view_tags vt JOIN tags g ON g.id = vt.tag_id
                  WHERE vt.view_id = $1
                  ORDER BY g.name_key, g.id",
            )
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
            let prefill = Prefill {
                tags: tags
                    .into_iter()
                    .map(|(id, name)| TagView { id, name })
                    .collect(),
                due_date: exact_day(due_from, due_to),
                start_date: exact_day(start_from, start_to),
                ..Prefill::default()
            };
            Ok((view, prefill))
        }
        View::Event(handle) => {
            let rows: Vec<EventRow> = sqlx::query_as(EVENTS_SQL)
                .bind(handle)
                .fetch_all(&mut *conn)
                .await?;
            let Some(row) = rows.into_iter().next() else {
                return Ok(unknown_view());
            };
            let id = row.0;
            let tags: Vec<(String, String)> = sqlx::query_as(
                "SELECT g.public_id::text, g.name
                   FROM event_tags et JOIN tags g ON g.id = et.tag_id
                  WHERE et.event_id = $1
                  ORDER BY g.name_key, g.id",
            )
            .bind(id)
            .fetch_all(&mut *conn)
            .await?;
            // The due date of each phase (EV001 phases): the day before the start,
            // the start, the start, the day after the end; a day outside the dates
            // the task model accepts is none.
            let (before, start, after): (Option<String>, String, Option<String>) = sqlx::query_as(
                "SELECT CASE WHEN start_date - 1 >= DATE '2000-01-01'
                                 THEN to_char(start_date - 1, 'YYYY-MM-DD') END,
                            to_char(start_date, 'YYYY-MM-DD'),
                            CASE WHEN end_date + 1 <= DATE '2100-12-31'
                                 THEN to_char(end_date + 1, 'YYYY-MM-DD') END
                       FROM events WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&mut *conn)
            .await?;
            let phase_dates = PhaseDates {
                before: before.clone(),
                start_day: Some(start.clone()),
                during: Some(start),
                after,
            };
            let prefill = Prefill {
                tags: tags
                    .into_iter()
                    .map(|(id, name)| TagView { id, name })
                    .collect(),
                due_date: before,
                start_date: None,
                event: Some(handle.clone()),
                phase_dates: Some(phase_dates),
            };
            Ok((view, prefill))
        }
        _ => Ok((view, Prefill::default())),
    }
}

/// The sub tags (every level, sorted by key) and the parent of the tag named by
/// `handle` (TA003): the "Sub tags" line and the "in #parent" link of a tag view.
/// An unknown handle has neither.
async fn tag_family(
    conn: &mut PgConnection,
    handle: &str,
) -> Result<(Vec<TagView>, Option<TagView>), TaskError> {
    let id: Option<i64> = sqlx::query_scalar("SELECT id FROM tags WHERE public_id = $1::uuid")
        .bind(handle)
        .fetch_optional(&mut *conn)
        .await?;
    let Some(id) = id else {
        return Ok((Vec::new(), None));
    };
    Ok((
        tag_store::descendants(conn, id).await?,
        tag_store::parent(conn, id).await?,
    ))
}

/// The answer for a tag or custom view handle that does not exist: Today.
fn unknown_view() -> (View, Prefill) {
    leptos::logging::warn!("unknown view handle");
    (View::Today, Prefill::default())
}

/// The custom views for the pane, oldest first.
async fn custom_views(conn: &mut PgConnection) -> Result<Vec<ViewLink>, TaskError> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT public_id::text, name FROM views ORDER BY created_at, id")
            .fetch_all(&mut *conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| ViewLink { id, name })
        .collect())
}

/// All events, oldest first.
pub(super) async fn events(conn: &mut PgConnection) -> Result<Vec<EventLink>, TaskError> {
    let rows: Vec<EventRow> = sqlx::query_as(EVENTS_SQL)
        .bind(None::<String>)
        .fetch_all(&mut *conn)
        .await?;
    Ok(rows.into_iter().map(event_link).collect())
}

/// Arranges both lists with their subtasks (TK009, [`subtask_store::nest`]): the
/// active subtasks of every parent in the active list, the subtasks completed today
/// of every parent in the completed area, the parent of a subtask shown on its own,
/// and the counts. Each list keeps at most [`MAX_ROWS`] rows, subtasks included.
async fn with_subtasks(
    conn: &mut PgConnection,
    active: Vec<TaskView>,
    completed: Vec<TaskView>,
    zone: &str,
    now: Option<i64>,
) -> Result<(Vec<TaskView>, Vec<TaskView>), TaskError> {
    let ids = |rows: &[TaskView]| rows.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
    let (active_ids, completed_ids) = (ids(&active), ids(&completed));
    let all: Vec<String> = active_ids.iter().chain(&completed_ids).cloned().collect();
    let parents = subtask_store::parents_of(conn, &all).await?;
    let counts = subtask_store::counts(conn, &all).await?;
    let with_children = |rows: &[String]| {
        rows.iter()
            .filter(|id| counts.contains_key(*id))
            .cloned()
            .collect::<Vec<_>>()
    };
    let active_children = subtask_store::children(
        conn,
        &with_children(&active_ids),
        Children::Active,
        zone,
        now,
    )
    .await?;
    let completed_children = subtask_store::children(
        conn,
        &with_children(&completed_ids),
        Children::CompletedToday,
        zone,
        now,
    )
    .await?;
    Ok((
        subtask_store::nest(active, active_children, &parents, &counts, MAX_ROWS),
        subtask_store::nest(completed, completed_children, &parents, &counts, MAX_ROWS),
    ))
}

/// Returns the tasks for `view`: active ones newest first (ties by id,
/// descending), the ones completed today most recently completed first, and
/// today's date, all at most 500 rows each; also the canonical view that was
/// shown (an unknown handle is Today), the custom
/// views, events (not the old ones with nothing left to do, EV004) and main tags
/// for the pane, each task's tags, the prefill for the create
/// form, and in a tag view the tag's sub tags and parent (TA003). In an event view
/// each active task carries its phase in the event (EV001 phases), and a repeating
/// task checked into a date after its phase is left out of the active list
/// (EV006); the 500-row cap applies to the whole view, not to each phase. A parent's subtasks are listed
/// under it and a subtask without its parent in the list carries the parent
/// (TK009); the cap counts subtasks too.
///
/// Everything runs in one transaction, so all parts use the same instant. An
/// instance without tasks gets empty lists, not an error.
pub async fn list(
    pool: &PgPool,
    view: View,
    zone: &str,
    now: Option<i64>,
) -> Result<TaskList, TaskError> {
    let started = std::time::Instant::now();
    let mut tx = pool.begin().await?;
    let (view, prefill) = resolve(&mut tx, view).await?;
    let handle = match &view {
        View::Tag(handle) | View::Custom(handle) | View::Event(handle) => Some(handle.clone()),
        _ => None,
    };
    let mut active_query = sqlx::query_as::<_, ActiveRow>(active_sql(&view))
        .bind(zone)
        .bind(now);
    let mut completed_query = sqlx::query_as::<_, TaskRow>(completed_sql(&view))
        .bind(zone)
        .bind(now);
    if let Some(handle) = &handle {
        active_query = active_query.bind(handle.clone());
        completed_query = completed_query.bind(handle.clone());
    }
    let active_rows: Vec<ActiveRow> = active_query.fetch_all(&mut *tx).await?;
    let completed_rows: Vec<TaskRow> = completed_query.fetch_all(&mut *tx).await?;
    let today = active_rows
        .first()
        .map(|row| row.0.clone())
        .ok_or_else(|| TaskError::Internal("list query returned no date row".into()))?;
    let active: Vec<TaskView> = active_rows
        .into_iter()
        .filter_map(|(_, id, title, due, start, remind)| to_view((id, title, due, start, remind)))
        .collect();
    let completed: Vec<TaskView> = completed_rows.into_iter().filter_map(to_view).collect();
    let (mut active, mut completed) = with_subtasks(&mut tx, active, completed, zone, now).await?;
    let handles: Vec<String> = active
        .iter()
        .chain(&completed)
        .flat_map(|task| std::iter::once(task).chain(&task.subtasks))
        .map(|task| task.id.clone())
        .collect();
    let tags = tag_store::tags_of_tasks(&mut tx, &handles).await?;
    let rules = recur_store::specs_of_tasks(&mut tx, &handles).await?;
    // A recurring task checked today is in both lists, so look up by clone.
    for task in active.iter_mut().chain(completed.iter_mut()) {
        task.tags = tags.get(&task.id).cloned().unwrap_or_default();
        task.recurrence = rules.get(&task.id).cloned();
        for sub in &mut task.subtasks {
            sub.tags = tags.get(&sub.id).cloned().unwrap_or_default();
        }
    }
    // In an event view every active task gets its phase in the event (EV001
    // phases); the page groups the list (newest first) into the four sections.
    // Subtasks shown under their parent go with the parent's section.
    if let View::Event(event) = &view {
        let ids: Vec<String> = active.iter().map(|task| task.id.clone()).collect();
        let phases = phase_store::phases_in_event(&mut tx, event, &ids).await?;
        for task in &mut active {
            let phase = phases.get(&task.id).copied().unwrap_or_default();
            task.phase = Some(phase.as_str().to_owned());
        }
    }
    let views = custom_views(&mut tx).await?;
    let mut events = events(&mut tx).await?;
    let event = match &view {
        View::Event(handle) => events.iter().find(|e| e.id == *handle).cloned(),
        _ => None,
    };
    let pinned = pin_store::pinned(&mut tx, &events).await?;
    // Old events with nothing left to do are left out of the pane (EV004), except
    // the one being shown.
    let hidden = old_events::hidden(&mut tx, &today).await?;
    events.retain(|e| handle.as_ref() == Some(&e.id) || !hidden.contains(&e.id));
    let pane_tags = tag_store::main_tags(&mut tx).await?;
    let (sub_tags, parent_tag) = match &view {
        View::Tag(handle) => tag_family(&mut tx, handle).await?,
        _ => (Vec::new(), None),
    };
    tx.commit().await?;
    if started.elapsed() > std::time::Duration::from_millis(200) {
        leptos::logging::warn!(
            "slow task list: rows={} took={:?}",
            active.len() + completed.len(),
            started.elapsed()
        );
    }
    Ok(TaskList {
        today,
        view: view.to_value(),
        active,
        completed,
        pinned,
        views,
        events,
        event,
        tags: pane_tags,
        prefill,
        sub_tags,
        parent_tag,
    })
}
