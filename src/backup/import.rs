//! The restore (APP002): replaces all tasks, tags, views, events and templates with the
//! content of a checked backup, in one transaction under the instance lock. Any
//! database error rolls everything back, so the old data stays intact.
//!
//! Kept: the password, sessions, login attempts, push subscriptions, VAPID keys
//! and the stored time zone (they are not in the file). Reminders whose fire time
//! has already passed are marked as sent, so a restore never causes a burst of
//! notifications (APP002-A6). All SQL is fixed text with bound parameters.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::check::{Checked, CheckedRule, CheckedTask};
use crate::tasks::{
    action_store,
    actions::Trigger,
    custom_views::NewView,
    error::TaskError,
    service::lock_instance,
    tag_store::ensure_parent,
    tags::ancestor_names,
    template_store::{insert_event_template_links, insert_template_rule, insert_template_subtasks},
    timer_store, title_store,
};

/// How many records of each kind a restore replaced or inserted.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Counts {
    /// Tasks, active and completed.
    pub tasks: usize,
    /// Tags.
    pub tags: usize,
    /// Custom views.
    pub views: usize,
    /// Events.
    pub events: usize,
}

impl Counts {
    /// The counts of what a checked backup holds.
    pub fn of(checked: &Checked) -> Self {
        Self {
            tasks: checked.tasks.len(),
            tags: checked.tags.len(),
            views: checked.views.len(),
            events: checked.events.len(),
        }
    }
}

/// Replaces the data with `checked`. Returns the counts before the restore (the
/// replaced data) and after it (the restored data), for the log.
pub async fn restore(pool: &PgPool, checked: &Checked) -> Result<(Counts, Counts), TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let before = current_counts(&mut tx).await?;
    delete_all(&mut tx).await?;
    let tag_ids = insert_tags(&mut tx, checked).await?;
    let task_ids = insert_tasks(&mut tx, checked, &tag_ids).await?;
    insert_views(&mut tx, checked, &tag_ids).await?;
    insert_events(&mut tx, checked, &tag_ids, &task_ids).await?;
    insert_templates(&mut tx, checked, &tag_ids, &task_ids).await?;
    mark_passed_reminders(&mut tx).await?;
    tx.commit().await?;
    Ok((before, Counts::of(checked)))
}

/// The number of records now in the database.
async fn current_counts(conn: &mut PgConnection) -> Result<Counts, TaskError> {
    let (tasks, tags, views, events): (i64, i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM tasks), (SELECT count(*) FROM tags),
                (SELECT count(*) FROM views), (SELECT count(*) FROM events)",
    )
    .fetch_one(&mut *conn)
    .await?;
    Ok(Counts {
        tasks: tasks as usize,
        tags: tags as usize,
        views: views as usize,
        events: events as usize,
    })
}

/// Deletes templates, events, views, tasks, tags and the undo snapshots of deleted tasks. The links, recurrence rows and pauses go
/// with their owners (`ON DELETE CASCADE`); tags are deleted last because tasks,
/// views, events and event templates refer to them.
async fn delete_all(conn: &mut PgConnection) -> Result<(), TaskError> {
    for sql in [
        "DELETE FROM task_templates",
        "DELETE FROM event_templates",
        "DELETE FROM events",
        "DELETE FROM views",
        "DELETE FROM tasks",
        "DELETE FROM tags",
        // Undo snapshots of the replaced data must not come back over the new data.
        "DELETE FROM deleted_tasks",
    ] {
        sqlx::query(sql).execute(&mut *conn).await?;
    }
    Ok(())
}

/// Inserts the tags with their ids; returns public id to internal id. Main tags
/// go first, so a sub tag finds its parent; a parent missing from the file is
/// created with a new id and the sub tag's spelling (TA003; counted by the check).
async fn insert_tags(
    conn: &mut PgConnection,
    checked: &Checked,
) -> Result<HashMap<String, i64>, TaskError> {
    let mut ids = HashMap::new();
    let mut tags: Vec<_> = checked.tags.iter().collect();
    tags.sort_by_key(|tag| ancestor_names(&tag.name).len());
    for tag in tags {
        let parent = ensure_parent(conn, &tag.name, None).await?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO tags (public_id, name, name_key, parent_id, created_at, pinned_at)
             VALUES ($1::text::uuid, $2, $3, $4,
                     COALESCE($5::text::timestamptz, clock_timestamp()), $6::text::timestamptz)
             RETURNING id",
        )
        .bind(&tag.id)
        .bind(&tag.name)
        .bind(&tag.key)
        .bind(parent)
        .bind(&tag.created_at)
        .bind(&tag.pinned_at)
        .fetch_one(&mut *conn)
        .await?;
        ids.insert(tag.id.clone(), id);
    }
    Ok(ids)
}

/// Inserts the tasks with their tags and rules, then their parents (TK009);
/// returns public id to internal id.
async fn insert_tasks(
    conn: &mut PgConnection,
    checked: &Checked,
    tag_ids: &HashMap<String, i64>,
) -> Result<HashMap<String, i64>, TaskError> {
    let mut ids = HashMap::new();
    for task in &checked.tasks {
        let id = insert_task(conn, task).await?;
        if let Some(rule) = &task.recurrence {
            insert_rule(conn, id, rule).await?;
        }
        let tags: Vec<i64> = task.tags.iter().map(|t| tag_ids[t]).collect();
        sqlx::query(
            "INSERT INTO task_tags (task_id, tag_id)
             SELECT $1, t FROM unnest($2::bigint[]) AS t",
        )
        .bind(id)
        .bind(&tags)
        .execute(&mut *conn)
        .await?;
        ids.insert(task.id.clone(), id);
    }
    link_parents(conn, &checked.tasks, &ids).await?;
    Ok(ids)
}

/// Sets the parent of every subtask (TK009) once all tasks are in, so a subtask may
/// come before its parent in the file. The rules were checked on the whole file.
pub(crate) async fn link_parents(
    conn: &mut PgConnection,
    tasks: &[CheckedTask],
    ids: &HashMap<String, i64>,
) -> Result<(), TaskError> {
    let (children, parents): (Vec<i64>, Vec<i64>) = tasks
        .iter()
        .filter_map(|task| Some((ids[&task.id], ids[task.parent.as_ref()?])))
        .unzip();
    sqlx::query(
        "UPDATE tasks t SET parent_id = l.p
           FROM unnest($1::bigint[], $2::bigint[]) AS l(c, p)
          WHERE t.id = l.c",
    )
    .bind(&children)
    .bind(&parents)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Inserts one task row with its actions (TK012) and timer (TK013) and returns its internal id. `reminded_for` stays empty
/// ([`mark_passed_reminders`] sets it afterwards).
pub(crate) async fn insert_task(
    conn: &mut PgConnection,
    task: &CheckedTask,
) -> Result<i64, TaskError> {
    let id = sqlx::query_scalar(
        "INSERT INTO tasks (public_id, title, description, due_date, start_date, remind_at,
                            created_at, completed_at, last_completed_at)
         VALUES ($1::text::uuid, $2, $3, $4::text::date, $5::text::date, $6::text::time,
                 COALESCE($7::text::timestamptz, clock_timestamp()),
                 $8::text::timestamptz, $9::text::timestamptz)
         RETURNING id",
    )
    .bind(&task.id)
    .bind(&task.title)
    .bind(&task.description)
    .bind(task.due.map(|d| d.to_string()))
    .bind(task.start.map(|d| d.to_string()))
    .bind(task.remind.map(|r| r.to_string()))
    .bind(&task.created_at)
    .bind(&task.completed_at)
    .bind(&task.last_completed_at)
    .fetch_one(&mut *conn)
    .await?;
    action_store::insert(conn, id, Trigger::Completed, &task.actions).await?;
    action_store::insert(conn, id, Trigger::TimerEnded, &task.timer_actions).await?;
    if let Some(minutes) = task.timer_minutes {
        timer_store::insert_minutes(conn, id, minutes).await?;
    }
    if let Some(original) = &task.title_before {
        title_store::insert_original(conn, id, original).await?;
    }
    Ok(id)
}

/// Inserts the recurrence row of a task with its stored state.
pub(crate) async fn insert_rule(
    conn: &mut PgConnection,
    task_id: i64,
    rule: &CheckedRule,
) -> Result<(), TaskError> {
    let spec = rule.rule.to_spec();
    let int = |v: Option<u32>| v.map(|v| v as i32);
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, n, unit, weekday, month, day, anchor,
                                      prev_due_date, prev_start_date, active, until,
                                      unpaused_due_date, moved_due_date)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::date, $9::text::date, $10::text::date, $11,
                 $12::text::date, $13::text::date, $14::text::date)",
    )
    .bind(task_id)
    .bind(&spec.kind)
    .bind(int(spec.n))
    .bind(&spec.unit)
    .bind(&spec.weekday)
    .bind(int(spec.month))
    .bind(int(spec.day))
    .bind(rule.anchor.to_string())
    .bind(rule.prev_due.map(|d| d.to_string()))
    .bind(rule.prev_start.map(|d| d.to_string()))
    .bind(rule.active)
    .bind(rule.until.map(|d| d.to_string()))
    .bind(rule.moved.map(|(unpaused, _)| unpaused.to_string()))
    .bind(rule.moved.map(|(_, moved)| moved.to_string()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Inserts the custom views with their tags.
async fn insert_views(
    conn: &mut PgConnection,
    checked: &Checked,
    tag_ids: &HashMap<String, i64>,
) -> Result<(), TaskError> {
    for item in &checked.views {
        let view: &NewView = &item.view;
        let (basis, days) = match view.window {
            Some((basis, days)) => (Some(basis.as_str()), Some(days)),
            None => (None, None),
        };
        let date = |d: Option<crate::tasks::validation::CalDate>| d.map(|d| d.to_string());
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO views (public_id, name, name_key, match_mode, start_from, start_to,
                                due_from, due_to, window_basis, window_days, created_at, pinned_at)
             VALUES ($1::text::uuid, $2, $3, $4, $5::text::date, $6::text::date,
                     $7::text::date, $8::text::date, $9, $10,
                     COALESCE($11::text::timestamptz, clock_timestamp()), $12::text::timestamptz)
             RETURNING id",
        )
        .bind(&item.id)
        .bind(&view.name)
        .bind(&view.name_key)
        .bind(view.mode.as_str())
        .bind(date(view.start.from))
        .bind(date(view.start.to))
        .bind(date(view.due.from))
        .bind(date(view.due.to))
        .bind(basis)
        .bind(days)
        .bind(&item.created_at)
        .bind(&item.pinned_at)
        .fetch_one(&mut *conn)
        .await?;
        let tags: Vec<i64> = view.tags.iter().map(|t| tag_ids[t]).collect();
        sqlx::query(
            "INSERT INTO view_tags (view_id, tag_id) SELECT $1, t FROM unnest($2::bigint[]) AS t",
        )
        .bind(id)
        .bind(&tags)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Inserts the events with their tags, pauses and task phases (EV001 phases).
async fn insert_events(
    conn: &mut PgConnection,
    checked: &Checked,
    tag_ids: &HashMap<String, i64>,
    task_ids: &HashMap<String, i64>,
) -> Result<(), TaskError> {
    for item in &checked.events {
        let event = &item.event;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO events (public_id, name, name_key, start_date, end_date, created_at,
                                 pinned_at)
             VALUES ($1::text::uuid, $2, $3, $4::text::date, $5::text::date,
                     COALESCE($6::text::timestamptz, clock_timestamp()), $7::text::timestamptz)
             RETURNING id",
        )
        .bind(&item.id)
        .bind(&event.name)
        .bind(&event.name_key)
        .bind(event.start.to_string())
        .bind(event.end.to_string())
        .bind(&item.created_at)
        .bind(&item.pinned_at)
        .fetch_one(&mut *conn)
        .await?;
        let tags: Vec<i64> = event.tags.iter().map(|t| tag_ids[t]).collect();
        sqlx::query(
            "INSERT INTO event_tags (event_id, tag_id) SELECT $1, t FROM unnest($2::bigint[]) AS t",
        )
        .bind(id)
        .bind(&tags)
        .execute(&mut *conn)
        .await?;
        let tasks: Vec<i64> = event.pauses.iter().map(|t| task_ids[t]).collect();
        sqlx::query(
            "INSERT INTO event_pauses (event_id, task_id)
             SELECT $1, t FROM unnest($2::bigint[]) AS t",
        )
        .bind(id)
        .bind(&tasks)
        .execute(&mut *conn)
        .await?;
        let phase_tasks: Vec<i64> = item.phases.iter().map(|(t, _)| task_ids[t]).collect();
        let phases: Vec<&str> = item.phases.iter().map(|(_, p)| p.as_str()).collect();
        sqlx::query(
            "INSERT INTO event_task_phases (event_id, task_id, phase)
             SELECT $1, t, p FROM unnest($2::bigint[], $3::text[]) AS l(t, p)",
        )
        .bind(id)
        .bind(&phase_tasks)
        .bind(&phases)
        .execute(&mut *conn)
        .await?;
    }
    Ok(())
}

/// Inserts the task templates with their rules and the event templates with their
/// tags, pauses and task lines (TK008, EV002), keeping their ids.
async fn insert_templates(
    conn: &mut PgConnection,
    checked: &Checked,
    tag_ids: &HashMap<String, i64>,
    task_ids: &HashMap<String, i64>,
) -> Result<(), TaskError> {
    for item in &checked.task_templates {
        let template = &item.template;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO task_templates (public_id, text, description, due_offset, start_offset,
                                         remind_at, created_at, updated_at)
             VALUES ($1::text::uuid, $2, $3, $4, $5, $6::text::time,
                     COALESCE($7::text::timestamptz, clock_timestamp()),
                     COALESCE($7::text::timestamptz, clock_timestamp()))
             RETURNING id",
        )
        .bind(&item.id)
        .bind(&template.text)
        .bind(&template.description)
        .bind(template.due)
        .bind(template.start)
        .bind(template.remind.map(|r| r.to_string()))
        .bind(&item.created_at)
        .fetch_one(&mut *conn)
        .await?;
        if let Some(rule) = template.rule {
            insert_template_rule(conn, id, rule).await?;
        }
        insert_template_subtasks(conn, id, &template.subtasks).await?;
    }
    for item in &checked.event_templates {
        let template = &item.template;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO event_templates (public_id, name, name_key, length_days, created_at,
                                          updated_at)
             VALUES ($1::text::uuid, $2, $3, $4,
                     COALESCE($5::text::timestamptz, clock_timestamp()),
                     COALESCE($5::text::timestamptz, clock_timestamp()))
             RETURNING id",
        )
        .bind(&item.id)
        .bind(&template.name)
        .bind(&template.name_key)
        .bind(template.length)
        .bind(&item.created_at)
        .fetch_one(&mut *conn)
        .await?;
        let tags: Vec<i64> = template.tags.iter().map(|t| tag_ids[t]).collect();
        let pauses: Vec<i64> = template.pauses.iter().map(|t| task_ids[t]).collect();
        insert_event_template_links(conn, id, &tags, &pauses, &template.tasks).await?;
    }
    Ok(())
}

/// Marks every reminder whose fire time (due date plus reminder time in the stored
/// owner zone) has passed as sent (`reminded_for = due_date`), as the scheduler
/// does for a stale one. Reminders still in the future stay due.
async fn mark_passed_reminders(conn: &mut PgConnection) -> Result<(), TaskError> {
    sqlx::query(
        "UPDATE tasks SET reminded_for = due_date
          WHERE remind_at IS NOT NULL AND due_date IS NOT NULL
            AND ((due_date + remind_at) AT TIME ZONE
                    (SELECT time_zone FROM instance WHERE id = 1)) <= now()",
    )
    .execute(&mut *conn)
    .await?;
    Ok(())
}
