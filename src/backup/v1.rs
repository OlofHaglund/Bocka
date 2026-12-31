//! Version 1 of the backup file (`design/backup-format.md`): the typed records
//! that are written by the export and read by the restore.
//!
//! Every field except the lists is optional when reading (rule 2: a missing field
//! is its default) and unknown fields are ignored (rule 3). Values stay plain
//! text and numbers here; the restore checks them with the app's own rules
//! ([`super::check`]). A future version gets its own module and a converter to the
//! current one (rule 4).

use serde::{Deserialize, Deserializer, Serialize};

/// Reads a list where `null` counts as empty (rule 2: a missing or `null` list is
/// empty).
fn list<'de, D, T>(deserializer: D) -> Result<Vec<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default())
}

/// The whole file.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Backup {
    /// Always `bocka-backup`.
    pub format: String,
    /// The format version (1).
    pub version: u32,
    /// When the file was made (RFC 3339, UTC); informational.
    pub exported_at: Option<String>,
    /// The app version that made the file; informational.
    pub app_version: Option<String>,
    /// The instance's time zone when the file was made; informational.
    pub time_zone: Option<String>,
    /// All tags.
    #[serde(deserialize_with = "list")]
    pub tags: Vec<Tag>,
    /// All tasks, active and completed.
    #[serde(deserialize_with = "list")]
    pub tasks: Vec<Task>,
    /// All custom views.
    #[serde(deserialize_with = "list")]
    pub views: Vec<View>,
    /// All events.
    #[serde(deserialize_with = "list")]
    pub events: Vec<Event>,
    /// All task templates (TK008); optional, left out of the file when empty.
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub task_templates: Vec<TaskTemplate>,
    /// All event templates (EV002); optional, left out of the file when empty.
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub event_templates: Vec<EventTemplate>,
}

/// A tag.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Tag {
    /// Public id (UUID).
    pub id: Option<String>,
    /// Display name.
    pub name: Option<String>,
    /// Creation instant.
    pub created_at: Option<String>,
    /// When it was pinned (VL004); optional, left out when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
}

/// A task with its tags and its recurrence rule.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    /// Public id (UUID).
    pub id: Option<String>,
    /// Title.
    pub title: Option<String>,
    /// Description, `null` for none.
    pub description: Option<String>,
    /// Due date `YYYY-MM-DD`.
    pub due_date: Option<String>,
    /// Start date `YYYY-MM-DD`.
    pub start_date: Option<String>,
    /// Reminder time `HH:MM`.
    pub remind_at: Option<String>,
    /// Creation instant.
    pub created_at: Option<String>,
    /// Its place in the lists as an instant, when the owner moved it (TK017); optional.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    /// Completion instant, `null` while the task is active.
    pub completed_at: Option<String>,
    /// Instant of the latest check of a recurring task.
    pub last_completed_at: Option<String>,
    /// Ids of the task's tags.
    #[serde(deserialize_with = "list")]
    pub tags: Vec<String>,
    /// The repeat rule, `null` for none.
    pub recurrence: Option<Recurrence>,
    /// Id of the parent task when this task is a subtask (TK009); optional, left
    /// out of the file for a task without a parent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    /// The task's actions (TK012), in order; optional, left out when there are none.
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<TaskAction>,
    /// The length of the task's timer in minutes (TK013); optional. Whether it runs is
    /// not in the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timer_minutes: Option<i64>,
    /// The title that comes back at the next occurrence (TK014); optional.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title_before: Option<String>,
}

/// An action of a task (TK012, `design/actions.md`).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskAction {
    /// When it runs (`completed`, `timer_ended`).
    pub trigger: Option<String>,
    /// What it does (`create_task`, `change_title`, `notify`).
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// The title of the new task with its `#tag` words, or the new title; `null` for
    /// `notify`.
    pub text: Option<String>,
    /// The due date in days from the day it runs; `null` for none.
    pub days: Option<i64>,
}

/// A repeat rule with its stored state.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Recurrence {
    /// Kind name (`weekly`, `monthly_day`, ...).
    pub kind: Option<String>,
    /// Interval length.
    pub n: Option<i64>,
    /// Interval unit (`day`, `week`, `month`).
    pub unit: Option<String>,
    /// Weekday 1 (Monday) to 7; the first one of a rule on several weekdays.
    pub weekday: Option<i64>,
    /// All weekdays of a rule on several, ascending; left out otherwise.
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub weekdays: Vec<i64>,
    /// Month 1 to 12.
    pub month: Option<i64>,
    /// Day of the month.
    pub day: Option<i64>,
    /// The date the rule counts from.
    pub anchor: Option<String>,
    /// False once the rule has ended; a missing value means active.
    pub active: Option<bool>,
    /// Due date before the latest check (for undo).
    pub prev_due_date: Option<String>,
    /// Start date before the latest check (for undo).
    pub prev_start_date: Option<String>,
    /// The due date without the events that pause the task, when one moved it;
    /// optional, with `moved_due_date`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unpaused_due_date: Option<String>,
    /// The due date such an event moved the task to.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moved_due_date: Option<String>,
    /// The last day of the rule; left out for one that repeats forever.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
}

/// A custom view.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct View {
    /// Public id (UUID).
    pub id: Option<String>,
    /// Name.
    pub name: Option<String>,
    /// `all` or `any`.
    pub match_mode: Option<String>,
    /// Start date range, first day.
    pub start_from: Option<String>,
    /// Start date range, last day.
    pub start_to: Option<String>,
    /// Due date range, first day.
    pub due_from: Option<String>,
    /// Due date range, last day.
    pub due_to: Option<String>,
    /// `due` or `start`.
    pub window_basis: Option<String>,
    /// Days of the rolling window.
    pub window_days: Option<i64>,
    /// Ids of the view's tags.
    #[serde(deserialize_with = "list")]
    pub tags: Vec<String>,
    /// Creation instant.
    pub created_at: Option<String>,
    /// When it was pinned (VL004); optional, left out when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
}

/// An event.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Event {
    /// Public id (UUID).
    pub id: Option<String>,
    /// Name.
    pub name: Option<String>,
    /// First day.
    pub start_date: Option<String>,
    /// Last day.
    pub end_date: Option<String>,
    /// Ids of the event's tags.
    #[serde(deserialize_with = "list")]
    pub tags: Vec<String>,
    /// Ids of the recurring tasks the event pauses.
    #[serde(deserialize_with = "list")]
    pub pauses: Vec<String>,
    /// The phases of tasks in the event other than `before` (EV001 phases);
    /// optional, left out of the file when empty (a task not listed is `before`).
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub phases: Vec<EventPhase>,
    /// Creation instant.
    pub created_at: Option<String>,
    /// When it was pinned (VL004); optional, left out when it is not.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<String>,
}

/// The phase of one task in an event (EV001 phases).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventPhase {
    /// Id of the task (a task of the file).
    pub task: Option<String>,
    /// `before`, `start_day`, `during` or `after`.
    pub phase: Option<String>,
}

/// A task template (TK008).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TaskTemplate {
    /// Public id (UUID).
    pub id: Option<String>,
    /// The text with its `#tag` words.
    pub text: Option<String>,
    /// Description, `null` for none.
    pub description: Option<String>,
    /// Due date in days after the day of use.
    pub due_offset: Option<i64>,
    /// Start date in days after the day of use.
    pub start_offset: Option<i64>,
    /// Reminder time `HH:MM`.
    pub remind_at: Option<String>,
    /// The repeat rule, `null` for none.
    pub recurrence: Option<TemplateRecurrence>,
    /// The subtask texts in order (TK015); optional, left out when empty.
    #[serde(deserialize_with = "list", skip_serializing_if = "Vec::is_empty")]
    pub subtasks: Vec<String>,
    /// Creation instant.
    pub created_at: Option<String>,
}

/// The repeat rule of a task template: a rule without anchor and history.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateRecurrence {
    /// Kind name (`weekly`, `monthly_day`, ...).
    pub kind: Option<String>,
    /// Interval length.
    pub n: Option<i64>,
    /// Interval unit (`day`, `week`, `month`).
    pub unit: Option<String>,
    /// The weekdays of a weekly rule, ascending, 1 (Monday) to 7.
    #[serde(deserialize_with = "list")]
    pub weekdays: Vec<i64>,
    /// Month 1 to 12.
    pub month: Option<i64>,
    /// Day of the month.
    pub day: Option<i64>,
}

/// An event template (EV002).
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EventTemplate {
    /// Public id (UUID).
    pub id: Option<String>,
    /// Name.
    pub name: Option<String>,
    /// Days from start to end, both included; `None` when it differs from time to time.
    pub length_days: Option<i64>,
    /// Ids of the template's tags.
    #[serde(deserialize_with = "list")]
    pub tags: Vec<String>,
    /// Ids of the recurring tasks the template pauses.
    #[serde(deserialize_with = "list")]
    pub pauses: Vec<String>,
    /// The task lines, in order.
    #[serde(deserialize_with = "list")]
    pub tasks: Vec<TemplateTask>,
    /// Creation instant.
    pub created_at: Option<String>,
}

/// One task line of an event template.
#[derive(Debug, Default, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateTask {
    /// The text with its `#tag` words.
    pub text: Option<String>,
    /// The line's number of days for its phase (days before the start, 0 on the
    /// start day, days after the start, days after the end), `null` for none.
    pub days_before: Option<i64>,
    /// The phase of the created task (EV001 phases); optional, missing means
    /// `before`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// A subtask of the line before it (TK015): no days and no phase. Optional,
    /// missing means `false`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subtask: Option<bool>,
}
