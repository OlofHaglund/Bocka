//! Database access to the recurrence rows (`task_recurrence`, TK001, TK003,
//! TK004; `design/recurrence.md`): load, save, delete and the rules of many tasks
//! for the lists. Every function runs in the caller's transaction. All SQL is
//! fixed text with bound parameters.

use std::collections::HashMap;

use sqlx::PgConnection;

use super::{
    error::TaskError,
    recurrence::{RecurSpec, Rule},
    validation::{CalDate, parse_date},
};

/// A stored rule with its bookkeeping.
#[derive(Debug, Clone, Copy)]
pub struct Stored {
    /// The rule.
    pub rule: Rule,
    /// The due date when the rule was set.
    pub anchor: CalDate,
    /// The last day the task may be due; `None` repeats forever.
    pub until: Option<CalDate>,
    /// False once the rule has ended.
    pub active: bool,
}

impl Stored {
    /// The rule with its last day, as sent to the browser.
    pub fn to_spec(self) -> RecurSpec {
        RecurSpec::new(self.rule, self.until)
    }
}

/// One `task_recurrence` row as selected: kind, n, unit, weekday, month, day,
/// anchor (text), the active flag and the last day (text).
type RuleRow = (
    String,
    Option<i32>,
    Option<String>,
    Option<String>,
    Option<i32>,
    Option<i32>,
    String,
    bool,
    Option<String>,
);

/// The rule of a row, or `None` for a row the code cannot read (the database
/// CHECKs make that impossible; it is logged and treated as no rule).
fn rule_of(row: RuleRow) -> Option<Stored> {
    let (kind, n, unit, weekday, month, day, anchor, active, until) = row;
    let number = |v: Option<i32>| -> Option<Option<u32>> {
        match v {
            Some(v) => u32::try_from(v).ok().map(Some),
            None => Some(None),
        }
    };
    let rule = Rule::build(
        &kind,
        number(n)?,
        unit.as_deref(),
        weekday.as_deref(),
        number(month)?,
        number(day)?,
    );
    let anchor = parse_date(&anchor).ok().flatten();
    let until = parse_date(until.as_deref().unwrap_or_default())
        .ok()
        .flatten();
    match (rule, anchor) {
        (Some(rule), Some(anchor)) => Some(Stored {
            rule,
            anchor,
            until,
            active,
        }),
        _ => {
            leptos::logging::warn!("unreadable recurrence row");
            None
        }
    }
}

/// The rule of the task with internal id `task_id`, if it has one.
pub async fn load(conn: &mut PgConnection, task_id: i64) -> Result<Option<Stored>, TaskError> {
    let row: Option<RuleRow> = sqlx::query_as(
        "SELECT kind, n, unit, weekday, month, day, to_char(anchor, 'YYYY-MM-DD'), active,
                to_char(until, 'YYYY-MM-DD')
           FROM task_recurrence WHERE task_id = $1",
    )
    .bind(task_id)
    .fetch_optional(&mut *conn)
    .await?;
    Ok(row.and_then(rule_of))
}

/// Stores `rule` with its last day `until` for the task as a fresh, active rule anchored at `anchor`,
/// replacing an existing one and forgetting the undo dates.
pub async fn save(
    conn: &mut PgConnection,
    task_id: i64,
    rule: Rule,
    until: Option<CalDate>,
    anchor: CalDate,
) -> Result<(), TaskError> {
    let spec = rule.to_spec();
    let int = |v: Option<u32>| v.map(|v| v as i32);
    sqlx::query(
        "INSERT INTO task_recurrence (task_id, kind, n, unit, weekday, month, day, anchor, until)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8::text::date, $9::text::date)
         ON CONFLICT (task_id) DO UPDATE
            SET kind = $2, n = $3, unit = $4, weekday = $5, month = $6, day = $7,
                anchor = $8::text::date, until = $9::text::date, prev_due_date = NULL, prev_start_date = NULL,
                unpaused_due_date = NULL, moved_due_date = NULL, active = true",
    )
    .bind(task_id)
    .bind(&spec.kind)
    .bind(int(spec.n))
    .bind(&spec.unit)
    .bind(&spec.weekday)
    .bind(int(spec.month))
    .bind(int(spec.day))
    .bind(anchor.to_string())
    .bind(until.map(|day| day.to_string()))
    .execute(&mut *conn)
    .await?;
    Ok(())
}

/// Changes only the last day of the task's rule: the anchor and the undo dates stay.
pub async fn set_until(
    conn: &mut PgConnection,
    task_id: i64,
    until: Option<CalDate>,
) -> Result<(), TaskError> {
    sqlx::query("UPDATE task_recurrence SET until = $2::text::date WHERE task_id = $1")
        .bind(task_id)
        .bind(until.map(|day| day.to_string()))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Removes the task's rule, if it has one.
pub async fn delete(conn: &mut PgConnection, task_id: i64) -> Result<(), TaskError> {
    sqlx::query("DELETE FROM task_recurrence WHERE task_id = $1")
        .bind(task_id)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// The active rules of several tasks (named by their handles) for the lists,
/// keyed by task handle. A task without a rule, or whose rule has ended, is
/// not in the map.
pub async fn specs_of_tasks(
    conn: &mut PgConnection,
    task_handles: &[String],
) -> Result<HashMap<String, RecurSpec>, TaskError> {
    let mut map = HashMap::new();
    if task_handles.is_empty() {
        return Ok(map);
    }
    type HandleRow = (
        String,
        String,
        Option<i32>,
        Option<String>,
        Option<String>,
        Option<i32>,
        Option<i32>,
        String,
        bool,
        Option<String>,
    );
    let rows: Vec<HandleRow> = sqlx::query_as(
        "SELECT t.public_id::text, r.kind, r.n, r.unit, r.weekday, r.month, r.day,
                to_char(r.anchor, 'YYYY-MM-DD'), r.active, to_char(r.until, 'YYYY-MM-DD')
           FROM task_recurrence r JOIN tasks t ON t.id = r.task_id
          WHERE r.active AND t.public_id = ANY($1::uuid[])",
    )
    .bind(task_handles)
    .fetch_all(&mut *conn)
    .await?;
    for (handle, kind, n, unit, weekday, month, day, anchor, active, until) in rows {
        let row = (kind, n, unit, weekday, month, day, anchor, active, until);
        if let Some(stored) = rule_of(row) {
            map.insert(handle, stored.to_spec());
        }
    }
    Ok(map)
}
