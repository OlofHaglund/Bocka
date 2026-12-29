//! Database use cases for templates (TK008, EV002, `design/templates.md`): listing,
//! saving and deleting templates, creating a task from a task template, "Save as
//! template" from a task or an event, and the task lines that `create_event` uses
//! ([`super::event_store`]).
//!
//! Every write runs in one transaction that first takes the instance lock, so the
//! limits, the name rule and the all-or-nothing rule hold under concurrency.
//! Templates are named by their handle (`public_id`) only; malformed and unknown
//! handles are the same `template_gone`. All SQL is fixed text with bound
//! parameters; user text and handles are never logged.

use std::collections::HashMap;

use sqlx::{PgConnection, PgPool};

use super::{
    api::TagView,
    error::TaskError,
    event_store::resolve_recurring,
    phase_store,
    phases::Phase,
    recur_store,
    recurrence::{RecurFields, RecurText, Rule, add_days, days_between},
    service::{NewTask, find_task, insert_valid, lock_instance, validate_new},
    tag_store::{delete_if_unused, task_tags},
    template_api::{EventTemplate, TaskChoice, TaskTemplate, TemplateList, TemplateTask},
    templates::{
        EventTemplateForm, MAX_EVENT_TEMPLATES, MAX_NEW_TEMPLATES_PER_WINDOW, MAX_TASK_TEMPLATES,
        MAX_TEMPLATE_TASKS, NewEventTemplate, NewTaskTemplate, OFFSET_MAX, SUBTASK_LINE,
        TEMPLATE_RATE_WINDOW_SECS, TaskTemplateForm, TemplateError, TemplateLine,
        validate_event_template, validate_task_template,
    },
    validation::{CalDate, parse_date, parse_handle, validate_description},
    view_store::{resolve_tags, view_gone},
};

/// The name of the unique index on `event_templates.name_key` (a race that the
/// instance lock already rules out; kept as a second layer).
const NAME_INDEX: &str = "event_templates_name_key";

/// The two kinds of templates, for the limits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Task templates.
    Task,
    /// Event templates.
    Event,
}

/// Logs a missing template (never the handle) and returns `template_gone`.
fn gone() -> TaskError {
    leptos::logging::warn!("template gone");
    TemplateError::Gone.into()
}

/// The internal id of the template of `kind` named by `handle`; malformed or
/// unknown is `template_gone`.
async fn find(conn: &mut PgConnection, kind: Kind, handle: &str) -> Result<i64, TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Err(gone());
    };
    let sql = match kind {
        Kind::Task => "SELECT id FROM task_templates WHERE public_id = $1::uuid",
        Kind::Event => "SELECT id FROM event_templates WHERE public_id = $1::uuid",
    };
    let id: Option<i64> = sqlx::query_scalar(sql)
        .bind(handle)
        .fetch_optional(&mut *conn)
        .await?;
    id.ok_or_else(gone)
}

/// The template limits for a new template of `kind` (the caller holds the
/// instance lock): at most [`MAX_TASK_TEMPLATES`] or [`MAX_EVENT_TEMPLATES`]
/// (`template_limit`), and [`MAX_NEW_TEMPLATES_PER_WINDOW`] new templates of both
/// kinds within [`TEMPLATE_RATE_WINDOW_SECS`] (`template_rate`).
async fn check_limits(
    conn: &mut PgConnection,
    kind: Kind,
    now: Option<i64>,
) -> Result<(), TaskError> {
    let (tasks, events, recent): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM task_templates), (SELECT count(*) FROM event_templates),
                (SELECT count(*) FROM (SELECT created_at FROM task_templates
                                       UNION ALL SELECT created_at FROM event_templates) t
                  WHERE created_at > COALESCE(to_timestamp($2::bigint::float8), clock_timestamp())
                                     - make_interval(secs => $1::float8))",
    )
    .bind(TEMPLATE_RATE_WINDOW_SECS as f64)
    .bind(now)
    .fetch_one(&mut *conn)
    .await?;
    let full = match kind {
        Kind::Task => tasks >= MAX_TASK_TEMPLATES,
        Kind::Event => events >= MAX_EVENT_TEMPLATES,
    };
    if full {
        leptos::logging::warn!("template limit reached");
        return Err(TemplateError::Limit.into());
    }
    if recent >= MAX_NEW_TEMPLATES_PER_WINDOW {
        leptos::logging::warn!("template rate limit hit");
        return Err(TemplateError::Rate.into());
    }
    Ok(())
}

/// Today in the zone `zone` (validated) at `now` (`None`: the database clock).
pub(super) async fn today_in(
    conn: &mut PgConnection,
    zone: &str,
    now: Option<i64>,
) -> Result<CalDate, TaskError> {
    let text: String = sqlx::query_scalar(
        "SELECT to_char((COALESCE(to_timestamp($1::bigint::float8), clock_timestamp())
                         AT TIME ZONE $2::text)::date, 'YYYY-MM-DD')",
    )
    .bind(now)
    .bind(zone)
    .fetch_one(&mut *conn)
    .await?;
    parse_date(&text)
        .ok()
        .flatten()
        .ok_or_else(|| TaskError::Internal("today is outside the date range".to_owned()))
}

/// The rule of stored rule columns, or `None` for no rule (or a row the code
/// cannot read, which the database CHECK rules out).
fn rule_of(
    kind: Option<String>,
    n: Option<i32>,
    unit: Option<String>,
    weekday: Option<String>,
    month: Option<i32>,
    day: Option<i32>,
) -> Option<Rule> {
    let number = |v: Option<i32>| v.and_then(|v| u32::try_from(v).ok());
    Rule::build(
        &kind?,
        number(n),
        unit.as_deref(),
        weekday.as_deref(),
        number(month),
        number(day),
    )
}

/// The summary of a task template: the due offset ("due today", "due in 3 days")
/// and the rule's description, joined by " · ". Built from numbers and the rule
/// only.
pub(super) fn summary(due: Option<i32>, rule: Option<Rule>) -> String {
    let due = due.map(|n| match n {
        0 => "due today".to_owned(),
        1 => "due in 1 day".to_owned(),
        n => format!("due in {n} days"),
    });
    [due, rule.map(Rule::describe)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// One task template row: id, handle, text, description, due and start offset,
/// reminder, and the rule columns.
type TaskTemplateRow = (
    i64,
    String,
    String,
    Option<String>,
    Option<i32>,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
);

/// The internal id and the stored values of the task templates, by text ignoring
/// case; with `only`, just that template.
async fn read_task_templates(
    conn: &mut PgConnection,
    only: Option<i64>,
) -> Result<Vec<(i64, TaskTemplate, Option<Rule>)>, TaskError> {
    let rows: Vec<TaskTemplateRow> = sqlx::query_as(
        "SELECT t.id, t.public_id::text, t.text, t.description, t.due_offset, t.start_offset,
                to_char(t.remind_at, 'HH24:MI'), r.kind, r.n, r.unit, r.weekday, r.month, r.day
           FROM task_templates t LEFT JOIN task_template_recurrence r ON r.template_id = t.id
          WHERE $1::bigint IS NULL OR t.id = $1
          ORDER BY lower(t.text), t.id",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut subtasks = template_subtasks(conn, only).await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                handle,
                text,
                description,
                due,
                start,
                remind,
                kind,
                n,
                unit,
                weekday,
                month,
                day,
            )| {
                let rule = rule_of(kind, n, unit, weekday, month, day);
                let template = TaskTemplate {
                    id: handle,
                    text,
                    description,
                    due_offset: due,
                    start_offset: start,
                    recurrence: rule.map(Rule::to_spec),
                    remind_at: remind,
                    subtasks: subtasks.remove(&id).unwrap_or_default(),
                    summary: summary(due, rule),
                };
                (id, template, rule)
            },
        )
        .collect())
}

/// The subtask texts of the task templates in order, by internal id (TK015); with
/// `only`, just that template's.
async fn template_subtasks(
    conn: &mut PgConnection,
    only: Option<i64>,
) -> Result<HashMap<i64, Vec<String>>, TaskError> {
    let rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT template_id, text FROM task_template_subtasks
          WHERE $1::bigint IS NULL OR template_id = $1
          ORDER BY template_id, position",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut map: HashMap<i64, Vec<String>> = HashMap::new();
    for (owner, text) in rows {
        map.entry(owner).or_default().push(text);
    }
    Ok(map)
}

/// The event templates with their tags, active pauses and task lines, by name
/// ignoring case; with `only`, just that template.
async fn read_event_templates(
    conn: &mut PgConnection,
    only: Option<i64>,
) -> Result<Vec<EventTemplate>, TaskError> {
    let rows: Vec<(i64, String, String, Option<i32>)> = sqlx::query_as(
        "SELECT id, public_id::text, name, length_days FROM event_templates
          WHERE $1::bigint IS NULL OR id = $1
          ORDER BY name_key, id",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let tag_rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT tt.template_id, g.public_id::text, g.name
           FROM event_template_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE $1::bigint IS NULL OR tt.template_id = $1
          ORDER BY g.name_key, g.id",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let pause_rows: Vec<(i64, String)> = sqlx::query_as(
        "SELECT p.template_id, t.public_id::text
           FROM event_template_pauses p
           JOIN tasks t ON t.id = p.task_id
           JOIN task_recurrence r ON r.task_id = t.id
          WHERE ($1::bigint IS NULL OR p.template_id = $1)
            AND t.completed_at IS NULL AND r.active
          ORDER BY t.created_at DESC, t.id DESC",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let line_rows: Vec<(i64, String, Option<i32>, String, bool)> = sqlx::query_as(
        "SELECT template_id, text, days_before, phase, subtask FROM event_template_tasks
          WHERE $1::bigint IS NULL OR template_id = $1
          ORDER BY template_id, position",
    )
    .bind(only)
    .fetch_all(&mut *conn)
    .await?;
    let mut tags: HashMap<i64, Vec<TagView>> = HashMap::new();
    for (owner, id, name) in tag_rows {
        tags.entry(owner).or_default().push(TagView { id, name });
    }
    let mut pauses: HashMap<i64, Vec<String>> = HashMap::new();
    for (owner, id) in pause_rows {
        pauses.entry(owner).or_default().push(id);
    }
    let mut lines: HashMap<i64, Vec<TemplateTask>> = HashMap::new();
    for (owner, text, days_before, phase, subtask) in line_rows {
        lines.entry(owner).or_default().push(TemplateTask {
            text,
            days_before,
            phase,
            subtask,
        });
    }
    Ok(rows
        .into_iter()
        .map(|(id, handle, name, length_days)| EventTemplate {
            id: handle,
            name,
            length_days,
            tags: tags.remove(&id).unwrap_or_default(),
            pauses: pauses.remove(&id).unwrap_or_default(),
            tasks: lines.remove(&id).unwrap_or_default(),
        })
        .collect())
}

/// All templates of both kinds (Templates page, create form menu, create-event
/// dialog).
pub async fn list(pool: &PgPool) -> Result<TemplateList, TaskError> {
    let mut conn = pool.acquire().await?;
    let tasks = read_task_templates(&mut conn, None)
        .await?
        .into_iter()
        .map(|(_, template, _)| template)
        .collect();
    let events = read_event_templates(&mut conn, None).await?;
    Ok(TemplateList { tasks, events })
}

/// Reads back one saved task template.
async fn task_template(conn: &mut PgConnection, id: i64) -> Result<TaskTemplate, TaskError> {
    read_task_templates(conn, Some(id))
        .await?
        .pop()
        .map(|(_, template, _)| template)
        .ok_or_else(gone)
}

/// Reads back one saved event template.
async fn event_template(conn: &mut PgConnection, id: i64) -> Result<EventTemplate, TaskError> {
    read_event_templates(conn, Some(id))
        .await?
        .pop()
        .ok_or_else(gone)
}

/// Stores a validated task template inside the caller's locked transaction: a new
/// one (after the limits) when `existing` is `None`, otherwise all fields of that
/// template replaced, its rule included. Returns the internal id.
async fn store_task_template(
    conn: &mut PgConnection,
    existing: Option<i64>,
    new: &NewTaskTemplate,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let remind = new.remind.map(|r| r.to_string());
    let id: i64 = match existing {
        None => {
            check_limits(conn, Kind::Task, now).await?;
            sqlx::query_scalar(
                "INSERT INTO task_templates (text, description, due_offset, start_offset,
                                             remind_at, created_at, updated_at)
                 VALUES ($1, $2, $3, $4, $5::text::time,
                         COALESCE(to_timestamp($6::bigint::float8), clock_timestamp()),
                         COALESCE(to_timestamp($6::bigint::float8), clock_timestamp()))
                 RETURNING id",
            )
            .bind(&new.text)
            .bind(&new.description)
            .bind(new.due)
            .bind(new.start)
            .bind(&remind)
            .bind(now)
            .fetch_one(&mut *conn)
            .await?
        }
        Some(id) => {
            sqlx::query(
                "UPDATE task_templates
                    SET text = $2, description = $3, due_offset = $4, start_offset = $5,
                        remind_at = $6::text::time, updated_at = clock_timestamp()
                  WHERE id = $1",
            )
            .bind(id)
            .bind(&new.text)
            .bind(&new.description)
            .bind(new.due)
            .bind(new.start)
            .bind(&remind)
            .execute(&mut *conn)
            .await?;
            for sql in [
                "DELETE FROM task_template_recurrence WHERE template_id = $1",
                "DELETE FROM task_template_subtasks WHERE template_id = $1",
            ] {
                sqlx::query(sql).bind(id).execute(&mut *conn).await?;
            }
            id
        }
    };
    if let Some(rule) = new.rule {
        insert_template_rule(conn, id, rule).await?;
    }
    insert_template_subtasks(conn, id, &new.subtasks).await?;
    Ok(id)
}

/// Inserts the subtask texts of a task template in order (TK015).
pub(crate) async fn insert_template_subtasks(
    conn: &mut PgConnection,
    template_id: i64,
    texts: &[String],
) -> Result<(), TaskError> {
    let positions: Vec<i32> = (0..texts.len() as i32).collect();
    sqlx::query(
        "INSERT INTO task_template_subtasks (template_id, position, text)
         SELECT $1, p, t FROM unnest($2::int[], $3::text[]) AS l(p, t)",
    )
    .bind(template_id)
    .bind(&positions)
    .bind(texts)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Inserts the rule row of a task template.
pub(crate) async fn insert_template_rule(
    conn: &mut PgConnection,
    template_id: i64,
    rule: Rule,
) -> Result<(), TaskError> {
    let spec = rule.to_spec();
    let int = |v: Option<u32>| v.map(|v| v as i32);
    sqlx::query(
        "INSERT INTO task_template_recurrence (template_id, kind, n, unit, weekday, month, day)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(template_id)
    .bind(&spec.kind)
    .bind(int(spec.n))
    .bind(&spec.unit)
    .bind(&spec.weekday)
    .bind(int(spec.month))
    .bind(int(spec.day))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Saves a task template (TK008): validation first ([`validate_task_template`],
/// nothing written on failure), then in one locked transaction: the template
/// named by `handle` (`template_gone`) or, for an empty handle, the limits and a
/// new template. Returns the saved template.
pub async fn save_task_template(
    pool: &PgPool,
    handle: &str,
    form: &TaskTemplateForm<'_>,
    now: Option<i64>,
) -> Result<TaskTemplate, TaskError> {
    let new = validate_task_template(form).inspect_err(|e| {
        leptos::logging::warn!(
            "task template rejected: code={} length={}",
            e.code(),
            form.text.chars().count()
        );
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let existing = if handle.is_empty() {
        None
    } else {
        Some(find(&mut tx, Kind::Task, handle).await?)
    };
    let id = store_task_template(&mut tx, existing, &new, now).await?;
    let saved = task_template(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!(
        "task template saved: new={} text_length={}",
        existing.is_none(),
        new.text.chars().count()
    );
    Ok(saved)
}

/// Stores a validated event template inside the caller's locked transaction: the
/// tag handles are resolved (`tag_gone`), the paused tasks must be active recurring
/// tasks (`task_gone`), a new template is checked against the limits, the name
/// must be free among the other event templates (`template_name_taken`); then the
/// row, its tags, pauses and task lines are written (replacing the old ones of
/// `existing`), and tags the template no longer uses are cleaned up. Returns the
/// internal id.
async fn store_event_template(
    conn: &mut PgConnection,
    existing: Option<i64>,
    new: &NewEventTemplate,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let tag_ids = resolve_tags(conn, &new.tags).await?;
    let pause_ids = resolve_recurring(conn, &new.pauses).await?;
    if existing.is_none() {
        check_limits(conn, Kind::Event, now).await?;
    }
    let taken: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM event_templates
                         WHERE name_key = $1 AND id IS DISTINCT FROM $2)",
    )
    .bind(&new.name_key)
    .bind(existing)
    .fetch_one(&mut *conn)
    .await?;
    if taken {
        leptos::logging::warn!("event template name taken");
        return Err(TemplateError::NameTaken.into());
    }
    let mut old_tags: Vec<i64> = Vec::new();
    let result: Result<i64, sqlx::Error> = match existing {
        None => {
            sqlx::query_scalar(
                "INSERT INTO event_templates (name, name_key, length_days, created_at, updated_at)
                 VALUES ($1, $2, $3,
                         COALESCE(to_timestamp($4::bigint::float8), clock_timestamp()),
                         COALESCE(to_timestamp($4::bigint::float8), clock_timestamp()))
                 RETURNING id",
            )
            .bind(&new.name)
            .bind(&new.name_key)
            .bind(new.length)
            .bind(now)
            .fetch_one(&mut *conn)
            .await
        }
        Some(id) => {
            old_tags =
                sqlx::query_scalar("SELECT tag_id FROM event_template_tags WHERE template_id = $1")
                    .bind(id)
                    .fetch_all(&mut *conn)
                    .await?;
            for sql in [
                "DELETE FROM event_template_tags WHERE template_id = $1",
                "DELETE FROM event_template_pauses WHERE template_id = $1",
                "DELETE FROM event_template_tasks WHERE template_id = $1",
            ] {
                sqlx::query(sql).bind(id).execute(&mut *conn).await?;
            }
            sqlx::query_scalar(
                "UPDATE event_templates
                    SET name = $2, name_key = $3, length_days = $4, updated_at = clock_timestamp()
                  WHERE id = $1
              RETURNING id",
            )
            .bind(id)
            .bind(&new.name)
            .bind(&new.name_key)
            .bind(new.length)
            .fetch_one(&mut *conn)
            .await
        }
    };
    let id = match result {
        Ok(id) => id,
        Err(sqlx::Error::Database(db)) if db.constraint() == Some(NAME_INDEX) => {
            leptos::logging::warn!("event template name taken");
            return Err(TemplateError::NameTaken.into());
        }
        Err(e) => return Err(e.into()),
    };
    insert_event_template_links(conn, id, &tag_ids, &pause_ids, &new.tasks).await?;
    for tag in old_tags {
        delete_if_unused(conn, tag).await?;
    }
    Ok(id)
}

/// Inserts the tags, pauses and task lines (in order) of an event template.
pub(crate) async fn insert_event_template_links(
    conn: &mut PgConnection,
    id: i64,
    tag_ids: &[i64],
    pause_ids: &[i64],
    lines: &[TemplateLine],
) -> Result<(), TaskError> {
    sqlx::query(
        "INSERT INTO event_template_tags (template_id, tag_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t",
    )
    .bind(id)
    .bind(tag_ids)
    .execute(&mut *conn)
    .await?;
    sqlx::query(
        "INSERT INTO event_template_pauses (template_id, task_id)
         SELECT $1, t FROM unnest($2::bigint[]) AS t",
    )
    .bind(id)
    .bind(pause_ids)
    .execute(&mut *conn)
    .await?;
    let positions: Vec<i32> = (0..lines.len() as i32).collect();
    let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
    let days: Vec<Option<i32>> = lines.iter().map(|l| l.days_before).collect();
    let phases: Vec<&str> = lines.iter().map(|l| l.phase.as_str()).collect();
    let subtasks: Vec<bool> = lines.iter().map(|l| l.subtask).collect();
    sqlx::query(
        "INSERT INTO event_template_tasks (template_id, position, text, days_before, phase,
                                           subtask)
         SELECT $1, p, t, d, f, s
           FROM unnest($2::int[], $3::text[], $4::int[], $5::text[], $6::bool[])
                AS l(p, t, d, f, s)",
    )
    .bind(id)
    .bind(&positions)
    .bind(&texts)
    .bind(&days)
    .bind(&phases)
    .bind(&subtasks)
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Saves an event template (EV002): validation first
/// ([`validate_event_template`]), then in one locked transaction the template
/// named by `handle` (`template_gone`) or a new one, through
/// [`store_event_template`]. Returns the saved template.
pub async fn save_event_template(
    pool: &PgPool,
    handle: &str,
    form: &EventTemplateForm<'_>,
    now: Option<i64>,
) -> Result<EventTemplate, TaskError> {
    let new = validate_event_template(form).inspect_err(|e| {
        leptos::logging::warn!(
            "event template rejected: code={} name_length={}",
            e.code(),
            form.name.chars().count()
        );
    })?;
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let existing = if handle.is_empty() {
        None
    } else {
        Some(find(&mut tx, Kind::Event, handle).await?)
    };
    let id = store_event_template(&mut tx, existing, &new, now).await?;
    let saved = event_template(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!(
        "event template saved: new={} tags={} pauses={} tasks={}",
        existing.is_none(),
        new.tags.len(),
        new.pauses.len(),
        new.tasks.len()
    );
    Ok(saved)
}

/// Deletes the template named by `handle`, of either kind, for good (no undo). Its
/// rule, tags, pauses and lines go with it (cascade); tags left unused are cleaned
/// up. Malformed or unknown is `template_gone` with nothing written.
pub async fn delete_template(pool: &PgPool, handle: &str) -> Result<(), TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Err(gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let task: Option<i64> =
        sqlx::query_scalar("DELETE FROM task_templates WHERE public_id = $1::uuid RETURNING id")
            .bind(&handle)
            .fetch_optional(&mut *tx)
            .await?;
    if task.is_none() {
        let event: Option<i64> =
            sqlx::query_scalar("SELECT id FROM event_templates WHERE public_id = $1::uuid")
                .bind(&handle)
                .fetch_optional(&mut *tx)
                .await?;
        let Some(event) = event else {
            return Err(gone());
        };
        let tags: Vec<i64> =
            sqlx::query_scalar("SELECT tag_id FROM event_template_tags WHERE template_id = $1")
                .bind(event)
                .fetch_all(&mut *tx)
                .await?;
        sqlx::query("DELETE FROM event_templates WHERE id = $1")
            .bind(event)
            .execute(&mut *tx)
            .await?;
        for tag in tags {
            delete_if_unused(&mut tx, tag).await?;
        }
    }
    tx.commit().await?;
    leptos::logging::log!("template deleted");
    Ok(())
}

/// One stored task template as read for its use: internal id, text, description, due and
/// start offset, reminder, and the rule columns.
type UseRow = (
    i64,
    String,
    Option<String>,
    Option<i32>,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
);

/// `today` plus `offset` days as date text (empty for no offset). A result that
/// does not fit becomes a date the date parser refuses (`date_range`).
pub(super) fn offset_text(today: CalDate, offset: Option<i32>) -> String {
    match offset {
        None => String::new(),
        Some(n) => {
            add_days(today, i64::from(n)).map_or_else(|| "0001-01-01".to_owned(), |d| d.to_string())
        }
    }
}

/// Creates a task from the task template named by `handle` (TK008), in one
/// locked transaction: the template is read (`template_gone`), the dates are
/// today in `zone` plus the offsets, and the task goes through the same
/// validation and insert as `create_task` ([`validate_new`], [`insert_valid`]
/// with the rate limit), with the template's description added. Every task and
/// tag rule and limit applies; a date after 2100-12-31 is `date_range`. Returns
/// the task's internal id.
pub async fn create_task_from_template(
    pool: &PgPool,
    handle: &str,
    zone: &str,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let Some(handle) = parse_handle(handle) else {
        return Err(gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let row: Option<UseRow> = sqlx::query_as(
        "SELECT t.id, t.text, t.description, t.due_offset, t.start_offset,
                to_char(t.remind_at, 'HH24:MI'), r.kind, r.n, r.unit, r.weekday, r.month, r.day
           FROM task_templates t LEFT JOIN task_template_recurrence r ON r.template_id = t.id
          WHERE t.public_id = $1::uuid",
    )
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((template, text, description, due, start, remind, kind, n, unit, weekday, month, day)) =
        row
    else {
        return Err(gone());
    };
    let today = today_in(&mut tx, zone, now).await?;
    let (due_text, start_text) = (offset_text(today, due), offset_text(today, start));
    let recur = RecurText::of_rule(rule_of(kind, n, unit, weekday, month, day));
    let new = NewTask {
        title: &text,
        due: &due_text,
        start: &start_text,
        tags: "",
        recur: recur.as_fields(),
        remind: remind.as_deref().unwrap_or_default(),
    };
    let mut valid = validate_new(&new)?;
    valid.description = validate_description(description.as_deref().unwrap_or_default())?;
    let id = insert_valid(&mut tx, &valid, true, now).await?;
    let subtasks = template_subtasks(&mut tx, Some(template)).await?;
    for text in subtasks.get(&template).into_iter().flatten() {
        let valid = validate_new(&NewTask {
            title: text,
            ..NewTask::default()
        })?;
        // The use counts once towards the per-minute rate, with the task itself.
        let subtask = insert_valid(&mut tx, &valid, false, now).await?;
        link_subtask(&mut tx, subtask, id).await?;
    }
    tx.commit().await?;
    leptos::logging::log!("task created from template");
    Ok(id)
}

/// Makes the new task `id` a subtask of `parent` (TK015). The callers create at most
/// [`super::subtasks::MAX_SUBTASKS`] under one new task.
pub(super) async fn link_subtask(
    conn: &mut PgConnection,
    id: i64,
    parent: i64,
) -> Result<(), TaskError> {
    sqlx::query("UPDATE tasks SET parent_id = $2 WHERE id = $1")
        .bind(id)
        .bind(parent)
        .execute(conn)
        .await?;
    Ok(())
}

/// The text of "Save as template": `title` followed by ` #name` for each tag name.
/// More than 200 characters is `template_text_long`.
pub(super) fn composed_text<'a>(
    title: &str,
    tags: impl IntoIterator<Item = &'a str>,
) -> Result<String, TaskError> {
    let mut text = title.to_owned();
    for tag in tags {
        text.push_str(" #");
        text.push_str(tag);
    }
    if text.chars().count() > super::validation::TITLE_MAX {
        leptos::logging::warn!("template rejected: code=template_text_long");
        return Err(TemplateError::TextLong.into());
    }
    Ok(text)
}

/// The active tasks (subtasks included), newest first, each with its title and
/// ` #tag` per tag by name, for the "Choose tasks" dialog. The text is not
/// shortened: one over the line limit is refused when the template is saved, and
/// the owner shortens it there. Read-only.
pub async fn task_choices(pool: &PgPool) -> Result<Vec<TaskChoice>, TaskError> {
    let rows: Vec<(String, String, Vec<String>)> = sqlx::query_as(
        "WITH texts AS (
            SELECT t.id, t.parent_id, t.completed_at, t.created_at, t.public_id,
                   t.title || COALESCE(
                       (SELECT string_agg(' #' || g.name, '' ORDER BY g.name_key, g.id)
                          FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
                         WHERE tt.task_id = t.id), '') AS text
              FROM tasks t)
         SELECT p.public_id::text, p.text,
                COALESCE(ARRAY(SELECT s.text FROM texts s WHERE s.parent_id = p.id
                                ORDER BY s.created_at, s.id), '{}')
           FROM texts p
          WHERE p.completed_at IS NULL
          ORDER BY p.created_at DESC, p.id DESC",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, text, subtasks)| TaskChoice { id, text, subtasks })
        .collect())
}

/// One task as read by [`save_task_as_template`]: title, description, due, start
/// (text) and reminder.
type TaskRow = (
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

/// Saves the current state of the task named by `task` as a new task template
/// (TK008, "Save as template"), in one locked transaction: the task
/// (`task_gone`), its title with ` #tag` per tag in the order of its tag list
/// (`template_text_long` over 200 characters), its description, the due date as
/// days after today in `zone` (an earlier date is 0), the start date at the same
/// distance before it (at least 0; days after today when there is no due date),
/// its active rule and its reminder. Then the task template rules and the limits
/// apply. The task is not changed. Returns the new template.
pub async fn save_task_as_template(
    pool: &PgPool,
    task: &str,
    zone: &str,
    now: Option<i64>,
) -> Result<TaskTemplate, TaskError> {
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let task_id = find_task(&mut tx, task).await?;
    let (title, description, due, start, remind): TaskRow = sqlx::query_as(
        "SELECT title, description, to_char(due_date, 'YYYY-MM-DD'),
                to_char(start_date, 'YYYY-MM-DD'), to_char(remind_at, 'HH24:MI')
           FROM tasks WHERE id = $1",
    )
    .bind(task_id)
    .fetch_one(&mut *tx)
    .await?;
    let tags = task_tags(&mut tx, task_id).await?;
    let rule = recur_store::load(&mut tx, task_id)
        .await?
        .filter(|stored| stored.active)
        .map(|stored| stored.rule);
    let today = today_in(&mut tx, zone, now).await?;
    let text = composed_text(&title, tags.iter().map(|t| t.name.as_str()))?;
    let date = |text: Option<String>| text.and_then(|d| parse_date(&d).ok().flatten());
    let (due, start) = (date(due), date(start));
    let due_offset = due.map(|d| days_between(today, d).max(0));
    let start_offset = match (due, due_offset, start) {
        (Some(due), Some(offset), Some(start)) => Some((offset - days_between(start, due)).max(0)),
        (None, _, Some(start)) => Some(days_between(today, start).max(0)),
        _ => None,
    };
    let number = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let (due_text, start_text) = (number(due_offset), number(start_offset));
    let recur = RecurText::of_rule(rule);
    let subtasks = subtask_texts(&mut tx, task_id).await?.join("\n");
    let form = TaskTemplateForm {
        subtasks: &subtasks,
        text: &text,
        description: description.as_deref().unwrap_or_default(),
        due_offset: &due_text,
        start_offset: &start_text,
        recur: recur.as_fields(),
        remind: remind.as_deref().unwrap_or_default(),
    };
    let new = validate_task_template(&form).inspect_err(|e| {
        leptos::logging::warn!("task template rejected: code={}", e.code());
    })?;
    let id = store_task_template(&mut tx, None, &new, now).await?;
    let saved = task_template(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!("task saved as template");
    Ok(saved)
}

/// The texts of all subtasks of the task `parent`, checked ones too, in their order:
/// the title with ` #tag` per tag (`template_text_long` over 200 characters), leaving
/// out the tags in `skip` (TK015).
async fn subtask_texts_without(
    conn: &mut PgConnection,
    parent: i64,
    skip: &[i64],
) -> Result<Vec<String>, TaskError> {
    let rows: Vec<(String, Vec<String>)> = sqlx::query_as(
        "SELECT t.title,
                COALESCE(ARRAY(SELECT g.name FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
                                WHERE tt.task_id = t.id AND NOT g.id = ANY($2::bigint[])
                                ORDER BY g.name_key, g.id), '{}')
           FROM tasks t WHERE t.parent_id = $1 ORDER BY t.created_at, t.id",
    )
    .bind(parent)
    .bind(skip)
    .fetch_all(&mut *conn)
    .await?;
    rows.iter()
        .map(|(title, tags)| composed_text(title, tags.iter().map(String::as_str)))
        .collect()
}

/// The texts of all subtasks of the task `parent` with all their tags (TK015).
async fn subtask_texts(conn: &mut PgConnection, parent: i64) -> Result<Vec<String>, TaskError> {
    subtask_texts_without(conn, parent, &[]).await
}

/// Saves the event named by `event` as a new event template (EV002, "Save as
/// template"), in one locked transaction: the event (`view_gone` when malformed,
/// unknown or not an event), its name, its length, its tags, the paused tasks that
/// are still active recurring tasks, and one line per active task that is part of
/// the event, newest first, each followed by all its subtasks as subtask lines (TK015;
/// a subtask that is part of the event is saved there only; more than 50 lines in all
/// is `template_tasks`): the title with
/// ` #tag` for each of its tags that is not an event tag (`template_text_long`),
/// the task's phase in the event and the days for that phase ([`line_days`]: none
/// for no due date or a due date that does not fit the phase; more than 365 is
/// saved as 365). Then the event template rules, the limits and the name rule
/// apply.
/// Returns the new template.
pub async fn save_event_as_template(
    pool: &PgPool,
    event: &str,
    now: Option<i64>,
) -> Result<EventTemplate, TaskError> {
    let Some(handle) = parse_handle(event) else {
        return Err(view_gone());
    };
    let mut tx = pool.begin().await?;
    lock_instance(&mut tx).await?;
    let row: Option<(i64, String, i32, String, String)> = sqlx::query_as(
        "SELECT id, name, end_date - start_date + 1,
                to_char(start_date, 'YYYY-MM-DD'), to_char(end_date, 'YYYY-MM-DD')
           FROM events WHERE public_id = $1::uuid",
    )
    .bind(&handle)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((event_id, name, length, start, end)) = row else {
        return Err(view_gone());
    };
    let (Some(start), Some(end)) = (date_of(&start), date_of(&end)) else {
        return Err(TaskError::Internal("event dates unreadable".into()));
    };
    let tags: Vec<String> = sqlx::query_scalar(
        "SELECT g.public_id::text FROM event_tags et JOIN tags g ON g.id = et.tag_id
          WHERE et.event_id = $1 ORDER BY g.name_key, g.id",
    )
    .bind(event_id)
    .fetch_all(&mut *tx)
    .await?;
    let pauses: Vec<String> = sqlx::query_scalar(
        "SELECT t.public_id::text
           FROM event_pauses p
           JOIN tasks t ON t.id = p.task_id
           JOIN task_recurrence r ON r.task_id = t.id
          WHERE p.event_id = $1 AND t.completed_at IS NULL AND r.active
          ORDER BY t.created_at DESC, t.id DESC",
    )
    .bind(event_id)
    .fetch_all(&mut *tx)
    .await?;
    let tasks: Vec<EventTaskRow> = sqlx::query_as(
        "SELECT t.id, t.title, to_char(t.due_date, 'YYYY-MM-DD'), p.phase, t.parent_id
           FROM tasks t CROSS JOIN events e
           LEFT JOIN event_task_phases p ON p.event_id = e.id AND p.task_id = t.id
          WHERE e.id = $1 AND t.completed_at IS NULL
            AND EXISTS (SELECT 1 FROM event_tags et JOIN tags k ON k.id = et.tag_id,
                                task_tags tt JOIN tags g ON g.id = tt.tag_id
                         WHERE et.event_id = e.id AND tt.task_id = t.id
                           AND (g.id = k.id OR starts_with(g.name_key, k.name_key || '/')))
          ORDER BY t.created_at DESC, t.id DESC",
    )
    .bind(event_id)
    .fetch_all(&mut *tx)
    .await?;
    let event_tag_ids: Vec<i64> =
        sqlx::query_scalar("SELECT tag_id FROM event_tags WHERE event_id = $1")
            .bind(event_id)
            .fetch_all(&mut *tx)
            .await?;
    let task_ids: Vec<i64> = tasks.iter().map(|(id, ..)| *id).collect();
    let other_tags: Vec<(i64, String)> = sqlx::query_as(
        "SELECT tt.task_id, g.name
           FROM task_tags tt JOIN tags g ON g.id = tt.tag_id
          WHERE tt.task_id = ANY($1::bigint[])
            AND NOT EXISTS (SELECT 1 FROM event_tags et
                             WHERE et.event_id = $2 AND et.tag_id = tt.tag_id)
          ORDER BY g.name_key, g.id",
    )
    .bind(&task_ids)
    .bind(event_id)
    .fetch_all(&mut *tx)
    .await?;
    let mut lines = Vec::with_capacity(tasks.len());
    for (task_id, title, due, phase, parent) in tasks {
        // A subtask whose parent is part of the event comes under its parent.
        if parent.is_some_and(|parent| task_ids.contains(&parent)) {
            continue;
        }
        let names = other_tags
            .iter()
            .filter(|(owner, _)| *owner == task_id)
            .map(|(_, name)| name.as_str());
        let text = composed_text(&title, names)?;
        let phase = phase.as_deref().and_then(Phase::parse).unwrap_or_default();
        let days = due
            .as_deref()
            .and_then(date_of)
            .and_then(|due| line_days(phase, due, start, end))
            .map(|days| days.to_string())
            .unwrap_or_default();
        lines.push(format!("{}\t{days}\t{text}", phase.as_str()));
        if parent.is_none() {
            for text in subtask_texts_without(&mut tx, task_id, &event_tag_ids).await? {
                lines.push(format!("{SUBTASK_LINE}\t\t{text}"));
            }
        }
    }
    if lines.len() > MAX_TEMPLATE_TASKS {
        leptos::logging::warn!("template rejected: code=template_tasks");
        return Err(TemplateError::Tasks.into());
    }
    let (length_text, tag_text, pause_text, line_text) = (
        length.to_string(),
        tags.join(" "),
        pauses.join(" "),
        lines.join("\n"),
    );
    let form = EventTemplateForm {
        name: &name,
        length: &length_text,
        tags: &tag_text,
        pauses: &pause_text,
        tasks: &line_text,
    };
    let new = validate_event_template(&form).inspect_err(|e| {
        leptos::logging::warn!("event template rejected: code={}", e.code());
    })?;
    let id = store_event_template(&mut tx, None, &new, now).await?;
    let saved = event_template(&mut tx, id).await?;
    tx.commit().await?;
    leptos::logging::log!("event saved as template: tasks={}", new.tasks.len());
    Ok(saved)
}

/// One task of an event for "Save as template": internal id, title, due date (text),
/// phase in the event and parent.
type EventTaskRow = (i64, String, Option<String>, Option<String>, Option<i64>);

/// A stored date text as a date.
fn date_of(text: &str) -> Option<CalDate> {
    parse_date(text).ok().flatten()
}

/// The number of days of a template line for a task due on `due` in `phase` of an
/// event from `start` to `end` ("Save as template", EV001 phases): `before` days
/// before the start (more than [`OFFSET_MAX`] is saved as [`OFFSET_MAX`]),
/// `start_day` 0, `during` days after the start, `after` days after the end minus
/// one (more than [`OFFSET_MAX`] is saved as [`OFFSET_MAX`]). A due date that does
/// not fit the phase gives `None` (a line with no date).
pub(super) fn line_days(phase: Phase, due: CalDate, start: CalDate, end: CalDate) -> Option<i32> {
    let (due_text, start_text, end_text) = (due.to_string(), start.to_string(), end.to_string());
    if !phase.fits(&due_text, &start_text, &end_text) {
        return None;
    }
    let days = match phase {
        Phase::Before => days_between(due, start),
        Phase::StartDay => 0,
        Phase::During => days_between(start, due),
        Phase::After => days_between(end, due) - 1,
    };
    i32::try_from(days.min(i64::from(OFFSET_MAX))).ok()
}

/// The task lines of the event template named by `handle`, in order, for
/// `create_event` (EV002); malformed or unknown is `template_gone`.
pub(super) async fn event_template_lines(
    conn: &mut PgConnection,
    handle: &str,
) -> Result<Vec<TemplateLine>, TaskError> {
    let id = find(conn, Kind::Event, handle).await?;
    let rows: Vec<(String, Option<i32>, String, bool)> = sqlx::query_as(
        "SELECT text, days_before, phase, subtask FROM event_template_tasks
          WHERE template_id = $1 ORDER BY position",
    )
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(|(text, days_before, phase, subtask)| TemplateLine {
            text,
            days_before,
            phase: Phase::parse(&phase).unwrap_or_default(),
            subtask,
        })
        .collect())
}

/// The task that one line of an event template creates in the event `event_id`
/// from `start` to `end` with the tag handles `tags` (EV002, EV001 phases): the
/// line's text and tags plus the event's tags, due by the line's phase and days
/// ([`Phase::line_due`]: none without days), nothing else, and the line's phase
/// stored for the event (the task is part of it through the event's tags).
/// Validated and inserted with [`validate_new`] and [`insert_valid`] without the
/// per-minute task rate, in the caller's locked transaction; a due date outside
/// 2000-01-01 to 2100-12-31 is `date_range`, more than 10 tags `tag_count`.
pub(super) async fn create_line_task(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    line: &TemplateLine,
    event: (i64, CalDate, CalDate),
    tags: &str,
    now: Option<i64>,
) -> Result<i64, TaskError> {
    let (event_id, start, end) = event;
    let due = match line.days_before {
        None => String::new(),
        Some(_) => line
            .phase
            .line_due(line.days_before, start, end)
            .map_or_else(|| "0001-01-01".to_owned(), |d| d.to_string()),
    };
    let new = NewTask {
        title: &line.text,
        due: &due,
        start: "",
        tags,
        recur: RecurFields::default(),
        remind: "",
    };
    let valid = validate_new(&new)?;
    let id = insert_valid(tx, &valid, false, now).await?;
    phase_store::write(tx, event_id, id, line.phase).await?;
    Ok(id)
}
