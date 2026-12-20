//! The export (APP001): reads the tags, tasks, views, events and templates with an explicit
//! list of columns and builds the version 1 file. No secret table (password hash,
//! sessions, login attempts, push subscriptions, VAPID keys) and no internal
//! database id is read: records are named by their public UUIDs.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::{
    format::{FORMAT, VERSION},
    instant::with_zone,
    v1,
};
use crate::tasks::recurrence::Weekdays;

/// A made backup and what the response needs to name it.
pub struct Exported {
    /// The file content (JSON).
    pub json: Vec<u8>,
    /// Today's date in the owner's zone, `YYYY-MM-DD`, for the file name.
    pub file_date: String,
    /// Number of tasks, for the log.
    pub tasks: usize,
}

/// Reads everything in one repeatable-read, read-only transaction (so the file is
/// consistent) and builds the JSON. `zone` is a validated time zone name; it only
/// decides the date in the file name.
pub async fn export(pool: &PgPool, zone: &str) -> Result<Exported, sqlx::Error> {
    let mut tx = pool.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let (exported_at, file_date, time_zone): (String, String, String) = sqlx::query_as(concat!(
        "SELECT ",
        "to_json(now() AT TIME ZONE 'UTC') #>> '{}'",
        ", to_char((now() AT TIME ZONE $1)::date, 'YYYY-MM-DD'),
                (SELECT time_zone FROM instance WHERE id = 1)"
    ))
    .bind(zone)
    .fetch_one(&mut *tx)
    .await?;
    let backup = v1::Backup {
        format: FORMAT.to_owned(),
        version: VERSION,
        exported_at: Some(with_zone(&exported_at)),
        app_version: Some(env!("CARGO_PKG_VERSION").to_owned()),
        time_zone: Some(time_zone),
        tags: read_tags(&mut tx).await?,
        tasks: read_tasks(&mut tx, None).await?,
        views: read_views(&mut tx).await?,
        events: read_events(&mut tx).await?,
        task_templates: read_task_templates(&mut tx).await?,
        event_templates: read_event_templates(&mut tx).await?,
    };
    tx.commit().await?;
    let tasks = backup.tasks.len();
    let json = serde_json::to_vec_pretty(&backup)
        .map_err(|e| sqlx::Error::Protocol(format!("backup serialisation: {e}")))?;
    Ok(Exported {
        json,
        file_date,
        tasks,
    })
}

/// Groups `(owner, item)` rows by owner and sorts each group's items.
fn group<K: std::hash::Hash + Eq>(rows: Vec<(K, String)>) -> HashMap<K, Vec<String>> {
    let mut map: HashMap<K, Vec<String>> = HashMap::new();
    for (owner, item) in rows {
        map.entry(owner).or_default().push(item);
    }
    for items in map.values_mut() {
        items.sort();
    }
    map
}

/// All tags, oldest first.
async fn read_tags(conn: &mut PgConnection) -> Result<Vec<v1::Tag>, sqlx::Error> {
    let rows: Vec<(String, String, String, Option<String>)> = sqlx::query_as(concat!(
        "SELECT public_id::text, name, ",
        "to_json(created_at AT TIME ZONE 'UTC') #>> '{}', ",
        "to_json(pinned_at AT TIME ZONE 'UTC') #>> '{}'",
        " FROM tags ORDER BY created_at, public_id"
    ))
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, created, pinned)| v1::Tag {
            id: Some(id),
            name: Some(name),
            created_at: Some(with_zone(&created)),
            pinned_at: pinned.as_deref().map(with_zone),
        })
        .collect())
}

/// One task row: internal id, then the columns in file order, the parent's id last.
type TaskRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// One recurrence row: task id, kind, n, unit, weekday, month, day, anchor, active,
/// previous due and start date, last day, due date without pauses and moved due date.
type RuleRow = (
    i64,
    String,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
    String,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// The task with internal id `id` as a backup record (tags as ids, with its
/// rule), or `None` when there is none. Used for the undo snapshot of a deleted
/// task (TK007).
pub async fn read_task(conn: &mut PgConnection, id: i64) -> Result<Option<v1::Task>, sqlx::Error> {
    Ok(read_tasks(conn, Some(id)).await?.pop())
}

/// All tasks (active and completed) with their tags and rules, oldest first; with
/// `only` set, just that task.
async fn read_tasks(
    conn: &mut PgConnection,
    only: Option<i64>,
) -> Result<Vec<v1::Task>, sqlx::Error> {
    let rows: Vec<TaskRow> = sqlx::query_as(concat!(
        "SELECT id, public_id::text, title, description,
                to_char(due_date, 'YYYY-MM-DD'), to_char(start_date, 'YYYY-MM-DD'),
                to_char(remind_at, 'HH24:MI'), ",
        "to_json(created_at AT TIME ZONE 'UTC') #>> '{}'",
        ", ",
        "to_json(completed_at AT TIME ZONE 'UTC') #>> '{}'",
        ", ",
        "to_json(last_completed_at AT TIME ZONE 'UTC') #>> '{}'",
        ", (SELECT p.public_id::text FROM tasks p WHERE p.id = tasks.parent_id)",
        " FROM tasks WHERE $1::bigint IS NULL OR id = $1 ORDER BY tasks.created_at, tasks.public_id"
    ))
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT tt.task_id, g.public_id::text
           FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE $1::bigint IS NULL OR tt.task_id = $1",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut tags = group(links);
    let action_rows: Vec<(i64, String, String, String, Option<i32>)> = sqlx::query_as(
        "SELECT task_id, trigger, kind, text, days FROM task_actions
          WHERE $1::bigint IS NULL OR task_id = $1
          ORDER BY task_id, trigger, position",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut actions: HashMap<i64, Vec<v1::TaskAction>> = HashMap::new();
    for (task, trigger, kind, text, days) in action_rows {
        actions.entry(task).or_default().push(v1::TaskAction {
            trigger: Some(trigger),
            kind: Some(kind),
            text: Some(text).filter(|text| !text.is_empty()),
            days: days.map(i64::from),
        });
    }
    let mut originals: HashMap<i64, String> = sqlx::query_as::<_, (i64, String)>(
        "SELECT task_id, original FROM task_titles
          WHERE original IS NOT NULL AND ($1::bigint IS NULL OR task_id = $1)",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let mut timers: HashMap<i64, i64> = sqlx::query_as::<_, (i64, i64)>(
        "SELECT task_id, minutes::bigint FROM task_timers
          WHERE $1::bigint IS NULL OR task_id = $1",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?
    .into_iter()
    .collect();
    let rules: Vec<RuleRow> = sqlx::query_as(
        "SELECT task_id, kind, n, unit, weekday, month, day, to_char(anchor, 'YYYY-MM-DD'),
                active, to_char(prev_due_date, 'YYYY-MM-DD'), to_char(prev_start_date, 'YYYY-MM-DD'),
                to_char(until, 'YYYY-MM-DD'), to_char(unpaused_due_date, 'YYYY-MM-DD'),
                to_char(moved_due_date, 'YYYY-MM-DD')
           FROM task_recurrence WHERE $1::bigint IS NULL OR task_id = $1",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut rules: HashMap<i64, v1::Recurrence> = rules
        .into_iter()
        .map(
            |(
                id,
                kind,
                n,
                unit,
                weekday,
                month,
                day,
                anchor,
                active,
                prev_due,
                prev_start,
                until,
                unpaused,
                moved,
            )| {
                let number = |v: Option<i32>| v.map(i64::from);
                // The first weekday, and the whole list only when there are more.
                let mut weekdays: Vec<i64> = weekday
                    .and_then(|text| Weekdays::parse(&text))
                    .map(|set| set.days().map(i64::from).collect())
                    .unwrap_or_default();
                let weekday = weekdays.first().copied();
                if weekdays.len() == 1 {
                    weekdays.clear();
                }
                let rule = v1::Recurrence {
                    kind: Some(kind),
                    n: number(n),
                    unit,
                    weekday,
                    weekdays,
                    month: number(month),
                    day: number(day),
                    anchor: Some(anchor),
                    active: Some(active),
                    prev_due_date: prev_due,
                    prev_start_date: prev_start,
                    unpaused_due_date: unpaused,
                    moved_due_date: moved,
                    until,
                };
                (id, rule)
            },
        )
        .collect();
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                public_id,
                title,
                description,
                due,
                start,
                remind,
                created,
                done,
                last,
                parent,
            )| {
                v1::Task {
                    id: Some(public_id),
                    title: Some(title),
                    description,
                    due_date: due,
                    start_date: start,
                    remind_at: remind,
                    created_at: Some(with_zone(&created)),
                    completed_at: done.map(|d| with_zone(&d)),
                    last_completed_at: last.map(|d| with_zone(&d)),
                    tags: tags.remove(&id).unwrap_or_default(),
                    recurrence: rules.remove(&id),
                    parent,
                    actions: actions.remove(&id).unwrap_or_default(),
                    timer_minutes: timers.remove(&id),
                    title_before: originals.remove(&id),
                }
            },
        )
        .collect())
}

/// One view row: internal id, then the columns in file order.
type ViewRow = (
    i64,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i32>,
    String,
    Option<String>,
);

/// All custom views with their tags, oldest first.
async fn read_views(conn: &mut PgConnection) -> Result<Vec<v1::View>, sqlx::Error> {
    let rows: Vec<ViewRow> = sqlx::query_as(concat!(
        "SELECT id, public_id::text, name, match_mode,
                to_char(start_from, 'YYYY-MM-DD'), to_char(start_to, 'YYYY-MM-DD'),
                to_char(due_from, 'YYYY-MM-DD'), to_char(due_to, 'YYYY-MM-DD'),
                window_basis, window_days, ",
        "to_json(created_at AT TIME ZONE 'UTC') #>> '{}', ",
        "to_json(pinned_at AT TIME ZONE 'UTC') #>> '{}'",
        " FROM views ORDER BY created_at, public_id"
    ))
    .fetch_all(&mut *conn)
    .await?;
    let links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT vt.view_id, g.public_id::text
           FROM view_tags vt JOIN tags g ON g.id = vt.tag_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut tags = group(links);
    Ok(rows
        .into_iter()
        .map(
            |(id, public_id, name, mode, sf, st, df, dt, basis, days, created, pinned)| v1::View {
                id: Some(public_id),
                name: Some(name),
                match_mode: Some(mode),
                start_from: sf,
                start_to: st,
                due_from: df,
                due_to: dt,
                window_basis: basis,
                window_days: days.map(i64::from),
                tags: tags.remove(&id).unwrap_or_default(),
                created_at: Some(with_zone(&created)),
                pinned_at: pinned.as_deref().map(with_zone),
            },
        )
        .collect())
}

/// One event row: internal id, public id, name, first and last day, creation and
/// pin instant.
type EventRow = (i64, String, String, String, String, String, Option<String>);

/// All events with their tags, the active recurring tasks they pause and the stored task phases,
/// oldest first.
async fn read_events(conn: &mut PgConnection) -> Result<Vec<v1::Event>, sqlx::Error> {
    let rows: Vec<EventRow> = sqlx::query_as(concat!(
        "SELECT id, public_id::text, name, to_char(start_date, 'YYYY-MM-DD'),
                to_char(end_date, 'YYYY-MM-DD'), ",
        "to_json(created_at AT TIME ZONE 'UTC') #>> '{}', ",
        "to_json(pinned_at AT TIME ZONE 'UTC') #>> '{}'",
        " FROM events ORDER BY created_at, public_id"
    ))
    .fetch_all(&mut *conn)
    .await?;
    let tag_links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT et.event_id, g.public_id::text
           FROM event_tags et JOIN tags g ON g.id = et.tag_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let pause_links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT p.event_id, t.public_id::text
           FROM event_pauses p
           JOIN tasks t ON t.id = p.task_id AND t.completed_at IS NULL
           JOIN task_recurrence r ON r.task_id = t.id AND r.active",
    )
    .fetch_all(&mut *conn)
    .await?;
    // The stored phases (EV001 phases; no row is `before`), task by creation.
    let phase_rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT p.event_id, t.public_id::text, p.phase
           FROM event_task_phases p JOIN tasks t ON t.id = p.task_id
          ORDER BY t.created_at, t.public_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut tags = group(tag_links);
    let mut pauses = group(pause_links);
    let mut phases: HashMap<i64, Vec<v1::EventPhase>> = HashMap::new();
    for (event, task, phase) in phase_rows {
        phases.entry(event).or_default().push(v1::EventPhase {
            task: Some(task),
            // `before` is the default and left out, like a file without phases.
            phase: (phase != "before").then_some(phase),
        });
    }
    Ok(rows
        .into_iter()
        .map(
            |(id, public_id, name, start, end, created, pinned)| v1::Event {
                id: Some(public_id),
                name: Some(name),
                start_date: Some(start),
                end_date: Some(end),
                tags: tags.remove(&id).unwrap_or_default(),
                pauses: pauses.remove(&id).unwrap_or_default(),
                phases: phases.remove(&id).unwrap_or_default(),
                created_at: Some(with_zone(&created)),
                pinned_at: pinned.as_deref().map(with_zone),
            },
        )
        .collect())
}

/// One task template row: internal id, then the columns in file order and the
/// rule columns (kind, n, unit, weekday, month, day).
type TaskTemplateRow = (
    String,
    String,
    Option<String>,
    Option<i32>,
    Option<i32>,
    Option<String>,
    String,
    Option<String>,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
);

/// All task templates with their rules, oldest first (TK008).
async fn read_task_templates(
    conn: &mut PgConnection,
) -> Result<Vec<v1::TaskTemplate>, sqlx::Error> {
    let rows: Vec<TaskTemplateRow> = sqlx::query_as(concat!(
        "SELECT t.public_id::text, t.text, t.description, t.due_offset, t.start_offset,
                to_char(t.remind_at, 'HH24:MI'), ",
        "to_json(t.created_at AT TIME ZONE 'UTC') #>> '{}'",
        ", r.kind, r.n, r.unit, r.weekday, r.month, r.day
           FROM task_templates t LEFT JOIN task_template_recurrence r ON r.template_id = t.id
          ORDER BY t.created_at, t.public_id"
    ))
    .fetch_all(&mut *conn)
    .await?;
    let subtask_rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT t.public_id::text, s.text
           FROM task_template_subtasks s JOIN task_templates t ON t.id = s.template_id
          ORDER BY s.template_id, s.position",
    )
    .fetch_all(&mut *conn)
    .await?;
    // Not `group`, which sorts: the order of the subtasks is kept.
    let mut subtasks: HashMap<String, Vec<String>> = HashMap::new();
    for (owner, text) in subtask_rows {
        subtasks.entry(owner).or_default().push(text);
    }
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                text,
                description,
                due,
                start,
                remind,
                created,
                kind,
                n,
                unit,
                weekday,
                month,
                day,
            )| {
                let number = |v: Option<i32>| v.map(i64::from);
                let recurrence = kind.map(|kind| v1::TemplateRecurrence {
                    kind: Some(kind),
                    n: number(n),
                    unit,
                    weekdays: weekday
                        .and_then(|text| Weekdays::parse(&text))
                        .map(|set| set.days().map(i64::from).collect())
                        .unwrap_or_default(),
                    month: number(month),
                    day: number(day),
                });
                v1::TaskTemplate {
                    subtasks: subtasks.remove(&id).unwrap_or_default(),
                    id: Some(id),
                    text: Some(text),
                    description,
                    due_offset: number(due),
                    start_offset: number(start),
                    remind_at: remind,
                    recurrence,
                    created_at: Some(with_zone(&created)),
                }
            },
        )
        .collect())
}

/// All event templates with their tags, the pauses of active recurring tasks and
/// the task lines, oldest first (EV002).
async fn read_event_templates(
    conn: &mut PgConnection,
) -> Result<Vec<v1::EventTemplate>, sqlx::Error> {
    let rows: Vec<(i64, String, String, Option<i32>, String)> = sqlx::query_as(concat!(
        "SELECT id, public_id::text, name, length_days, ",
        "to_json(created_at AT TIME ZONE 'UTC') #>> '{}'",
        " FROM event_templates ORDER BY created_at, public_id"
    ))
    .fetch_all(&mut *conn)
    .await?;
    let tag_links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT tt.template_id, g.public_id::text
           FROM event_template_tags tt JOIN tags g ON g.id = tt.tag_id",
    )
    .fetch_all(&mut *conn)
    .await?;
    // Only pauses that still apply (an active recurring task), so the file passes
    // the restore check; a stale pause has no effect when the template is used.
    let pause_links: Vec<(i64, String)> = sqlx::query_as(
        "SELECT p.template_id, t.public_id::text
           FROM event_template_pauses p
           JOIN tasks t ON t.id = p.task_id
           JOIN task_recurrence r ON r.task_id = t.id
          WHERE r.active AND t.completed_at IS NULL",
    )
    .fetch_all(&mut *conn)
    .await?;
    let line_rows: Vec<(i64, String, Option<i32>, String, bool)> = sqlx::query_as(
        "SELECT template_id, text, days_before, phase, subtask FROM event_template_tasks
          ORDER BY template_id, position",
    )
    .fetch_all(&mut *conn)
    .await?;
    let mut tags = group(tag_links);
    let mut pauses = group(pause_links);
    let mut lines: HashMap<i64, Vec<v1::TemplateTask>> = HashMap::new();
    for (owner, text, days, phase, subtask) in line_rows {
        lines.entry(owner).or_default().push(v1::TemplateTask {
            text: Some(text),
            days_before: days.map(i64::from),
            // `before` is the default and left out, like a file without phases.
            phase: (phase != "before").then_some(phase),
            subtask: subtask.then_some(true),
        });
    }
    Ok(rows
        .into_iter()
        .map(|(id, public_id, name, length, created)| v1::EventTemplate {
            id: Some(public_id),
            name: Some(name),
            length_days: length.map(i64::from),
            tags: tags.remove(&id).unwrap_or_default(),
            pauses: pauses.remove(&id).unwrap_or_default(),
            tasks: lines.remove(&id).unwrap_or_default(),
            created_at: Some(with_zone(&created)),
        })
        .collect())
}
