//! Input rules for templates (TK008, EV002, `design/templates.md`): task templates
//! (text with `#tag` words, description, due and start offsets, repeat rule,
//! reminder) and event templates (name, length, tags, paused tasks, task lines).
//! Pure functions, no database. Every rule that a task or an event already has is
//! checked by its own function (title split, title, tag names, description,
//! recurrence parser, reminder time, event name, tag and pause handles); this
//! module only adds the offset, length and line rules.

use super::{
    custom_views::{ViewError, parse_tag_handles, validate_name},
    error::TaskError,
    events::parse_pause_handles,
    phases::Phase,
    recurrence::{RecurFields, Rule, parse_recurrence},
    tags::{name_key, parse_title},
    validation::{
        DATE_MIN, DateError, RemindAt, validate_description, validate_remind, validate_title,
    },
};

/// Most task templates the instance can have.
pub const MAX_TASK_TEMPLATES: i64 = 100;
/// Most event templates the instance can have.
pub const MAX_EVENT_TEMPLATES: i64 = 20;
/// Most new templates (both kinds together) within [`TEMPLATE_RATE_WINDOW_SECS`].
pub const MAX_NEW_TEMPLATES_PER_WINDOW: i64 = 10;
/// Length of the rolling creation window of templates, in seconds.
pub const TEMPLATE_RATE_WINDOW_SECS: i64 = 60;
/// Largest offset in days (due, start, days before an event).
pub const OFFSET_MAX: i32 = 365;
/// Longest event, in days (start and end included).
pub const LENGTH_MAX: i32 = 366;
/// Most task lines in one event template.
pub const MAX_TEMPLATE_TASKS: usize = 50;
/// The most subtasks of a task template (TK015), as for a task.
pub const MAX_TEMPLATE_SUBTASKS: usize = super::subtasks::MAX_SUBTASKS;
pub use super::template_api::SUBTASK_LINE;

/// Everything that can go wrong with a template that has no code of its own
/// elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TemplateError {
    /// No template has that handle (malformed or unknown).
    Gone,
    /// An offset is not a whole number from 0 to [`OFFSET_MAX`].
    Offset,
    /// The length is not a whole number from 1 to [`LENGTH_MAX`].
    Length,
    /// An event template with this name exists (ignoring case).
    NameTaken,
    /// More than [`MAX_TEMPLATE_TASKS`] task lines.
    Tasks,
    /// "Save as template": the composed text is longer than 200 characters.
    TextLong,
    /// The instance already has the maximum number of templates of this kind.
    Limit,
    /// A subtask line with days or a phase, or one without a task line before it
    /// (TK015).
    Subtask,
    /// More than [`MAX_TEMPLATE_SUBTASKS`] subtasks in a task template (TK015).
    Subtasks,
    /// Too many templates created in the last minute.
    Rate,
}

impl TemplateError {
    /// The error code shown through `tasks::messages`.
    pub fn code(self) -> &'static str {
        match self {
            Self::Gone => "template_gone",
            Self::Offset => "template_offset",
            Self::Length => "template_length",
            Self::NameTaken => "template_name_taken",
            Self::Tasks => "template_tasks",
            Self::TextLong => "template_text_long",
            Self::Limit => "template_limit",
            Self::Subtask => "template_subtask",
            Self::Subtasks => "template_subtasks",
            Self::Rate => "template_rate",
        }
    }
}

/// Parses a whole number field: ASCII whitespace around it is trimmed, empty is
/// `None`; otherwise one to three ASCII digits (no sign) in `min..=max`, else
/// `err`.
fn parse_number(
    raw: &str,
    min: i32,
    max: i32,
    err: TemplateError,
) -> Result<Option<i32>, TemplateError> {
    let text = raw.trim_matches(|c: char| c.is_ascii_whitespace());
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() > 3 || !text.bytes().all(|b| b.is_ascii_digit()) {
        return Err(err);
    }
    let value: i32 = text.parse().map_err(|_| err)?;
    if (min..=max).contains(&value) {
        Ok(Some(value))
    } else {
        Err(err)
    }
}

/// Parses an optional offset in days (`template_offset`): empty is none,
/// otherwise 0 to [`OFFSET_MAX`].
pub fn parse_offset(raw: &str) -> Result<Option<i32>, TemplateError> {
    parse_number(raw, 0, OFFSET_MAX, TemplateError::Offset)
}

/// The request values of a task template, all as typed (text).
#[derive(Debug, Clone, Copy, Default)]
pub struct TaskTemplateForm<'a> {
    /// The text as typed in the create form, with `#tag` words.
    pub text: &'a str,
    /// The description (empty: none).
    pub description: &'a str,
    /// Days after the day of use for the due date (empty: none).
    pub due_offset: &'a str,
    /// Days after the day of use for the start date (empty: none).
    pub start_offset: &'a str,
    /// The repeat rule fields (all empty: no rule).
    pub recur: RecurFields<'a>,
    /// The reminder time `HH:MM` (empty: none).
    pub remind: &'a str,
    /// The subtasks, one text per line (TK015); empty for none.
    pub subtasks: &'a str,
}

/// A validated task template, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTaskTemplate {
    /// The trimmed text with its `#tag` words.
    pub text: String,
    /// The normalised description.
    pub description: Option<String>,
    /// The due offset in days.
    pub due: Option<i32>,
    /// The start offset in days.
    pub start: Option<i32>,
    /// The repeat rule.
    pub rule: Option<Rule>,
    /// The reminder time.
    pub remind: Option<RemindAt>,
    /// The subtask texts in order (TK015).
    pub subtasks: Vec<String>,
}

/// Checks a task template text: the create form's title split (`title_*`, `tag_*`,
/// at most 10 tags), and returns the trimmed text as typed.
pub fn validate_template_text(raw: &str) -> Result<String, TaskError> {
    parse_title(raw)?;
    Ok(validate_title(raw)?)
}

/// Validates a task template in this order: text, description, due offset, start
/// offset, offset order (`date_order`), repeat rule (`recur_invalid`,
/// `recur_needs_due`), reminder (`remind_invalid`, `remind_needs_due`). The rule
/// functions of the create form are used; a due offset stands for a due date.
pub fn validate_task_template(form: &TaskTemplateForm<'_>) -> Result<NewTaskTemplate, TaskError> {
    let text = validate_template_text(form.text)?;
    let description = validate_description(form.description)?;
    let due = parse_offset(form.due_offset)?;
    let start = parse_offset(form.start_offset)?;
    if let (Some(due), Some(start)) = (due, start)
        && start > due
    {
        return Err(DateError::Order.into());
    }
    // The rule and reminder checks need only to know whether there is a due date.
    let due_date = due.map(|_| DATE_MIN);
    let rule = parse_recurrence(&form.recur, due_date)?;
    let remind = validate_remind(form.remind, due_date)?;
    let subtasks = parse_subtasks(form.subtasks)?;
    Ok(NewTaskTemplate {
        subtasks,
        text,
        description,
        due,
        start,
        rule,
        remind,
    })
}

/// Splits the subtasks of a task template (TK015): one text per line feed, each with
/// the task template text rules; an empty field has none. More than
/// [`MAX_TEMPLATE_SUBTASKS`] is `template_subtasks`.
pub fn parse_subtasks(raw: &str) -> Result<Vec<String>, TaskError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let lines: Vec<&str> = raw.split('\n').take(MAX_TEMPLATE_SUBTASKS + 1).collect();
    if lines.len() > MAX_TEMPLATE_SUBTASKS {
        return Err(TemplateError::Subtasks.into());
    }
    lines.into_iter().map(validate_template_text).collect()
}

/// One task line of an event template.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TemplateLine {
    /// The trimmed text with its `#tag` words.
    pub text: String,
    /// The line's number of days for its phase (EV001 phases): days before the
    /// start (`before`), 0 for `start_day`, days after the start (`during`), days
    /// after the end (`after`); `None`: no due date.
    pub days_before: Option<i32>,
    /// The phase of the created task in the event.
    pub phase: Phase,
    /// A subtask of the nearest task line before it (TK015): no days, phase
    /// `before`.
    pub subtask: bool,
}

/// The request values of an event template, all as typed (text).
#[derive(Debug, Clone, Copy, Default)]
pub struct EventTemplateForm<'a> {
    /// The name.
    pub name: &'a str,
    /// The length in days; empty when it differs from time to time.
    pub length: &'a str,
    /// Tag handles separated by whitespace.
    pub tags: &'a str,
    /// Handles of the recurring tasks to pause, separated by whitespace.
    pub pauses: &'a str,
    /// The task lines (see [`parse_lines`]).
    pub tasks: &'a str,
}

/// A validated event template, ready to store.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewEventTemplate {
    /// The trimmed name.
    pub name: String,
    /// The lowercase name, unique among event templates.
    pub name_key: String,
    /// Days from start to end, both included; `None` when it differs from time to time.
    pub length: Option<i32>,
    /// The distinct tag handles (1 to 10).
    pub tags: Vec<String>,
    /// The distinct task handles to pause (0 to 50).
    pub pauses: Vec<String>,
    /// The task lines in order.
    pub tasks: Vec<TemplateLine>,
}

/// Splits the `tasks` field of `save_event_template` into lines: lines are
/// separated by a line feed, and each line is the days, a tab and the text
/// (`3\tPack #travel`; empty days: no due date), or the phase, a tab, the days, a
/// tab and the text (`during\t2\tSwim`; EV001 phases). A line without a tab is all
/// text; without a phase the phase is `before`; a first field of digits is always
/// the days. Neither character can be part of a
/// valid text (titles have no control characters). An empty field has no lines.
/// More than [`MAX_TEMPLATE_TASKS`] lines is `template_tasks`; each line is then
/// checked with [`validate_line`]. The `during` limit that depends on the length is
/// checked by [`check_line_lengths`]. A line whose phase is `sub` is a
/// subtask line ([`validate_line`]); one at the start is `template_subtask`.
pub fn parse_lines(raw: &str) -> Result<Vec<TemplateLine>, TaskError> {
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let lines: Vec<&str> = raw.split('\n').take(MAX_TEMPLATE_TASKS + 1).collect();
    if lines.len() > MAX_TEMPLATE_TASKS {
        return Err(TemplateError::Tasks.into());
    }
    lines
        .into_iter()
        .map(|line| {
            let parts: Vec<&str> = line.splitn(3, '\t').collect();
            match parts.as_slice() {
                // A first field of digits (or empty) is the days of a line without
                // a phase whose text has a tab (refused by the title rules).
                [first, ..] if first.bytes().all(|b| b.is_ascii_digit()) => {
                    match line.split_once('\t') {
                        Some((days, text)) => validate_line(text, "", days),
                        None => validate_line(line, "", ""),
                    }
                }
                [phase, days, text] => validate_line(text, phase, days),
                [days, text] => validate_line(text, "", days),
                _ => validate_line(line, "", ""),
            }
        })
        .collect::<Result<Vec<_>, _>>()
        .and_then(|lines| {
            check_subtask_lines(&lines)?;
            Ok(lines)
        })
}

/// A subtask line needs a task line before it (TK015): else `template_subtask`.
pub fn check_subtask_lines(lines: &[TemplateLine]) -> Result<(), TemplateError> {
    match lines.first() {
        Some(first) if first.subtask => Err(TemplateError::Subtask),
        _ => Ok(()),
    }
}

/// Checks one task line: the text with the task template text rules
/// ([`validate_template_text`]), the phase (empty is `before`; another word than
/// the four phases is `event_phase`), then the days (`template_offset`: 0 to
/// [`OFFSET_MAX`]; a `start_day` line has 0 or none). The phase `sub` makes a subtask
/// line, which has no days (`template_subtask`).
pub fn validate_line(text: &str, phase: &str, days: &str) -> Result<TemplateLine, TaskError> {
    let text = validate_template_text(text)?;
    if phase == SUBTASK_LINE {
        if !days.trim().is_empty() {
            return Err(TemplateError::Subtask.into());
        }
        return Ok(TemplateLine {
            text,
            subtask: true,
            ..TemplateLine::default()
        });
    }
    let phase = if phase.is_empty() {
        Phase::Before
    } else {
        Phase::parse(phase).ok_or(TaskError::EventPhase)?
    };
    let days_before = parse_offset(days)?;
    if phase == Phase::StartDay && days_before.is_some_and(|n| n != 0) {
        return Err(TemplateError::Offset.into());
    }
    Ok(TemplateLine {
        text,
        days_before,
        phase,
        subtask: false,
    })
}

/// Checks the lines against the event's length (EV001 phases): a `during` line's
/// days must be less than `length` (0 is the start day, length − 1 the last day),
/// else `template_offset`. Without a length any number of days fits.
pub fn check_line_lengths(
    lines: &[TemplateLine],
    length: Option<i32>,
) -> Result<(), TemplateError> {
    let Some(length) = length else {
        return Ok(());
    };
    let too_long = lines
        .iter()
        .any(|line| line.phase == Phase::During && line.days_before.is_some_and(|n| n >= length));
    if too_long {
        Err(TemplateError::Offset)
    } else {
        Ok(())
    }
}

/// Validates an event template in this order: name (the view and event name
/// rules), length (`template_length`; empty is none), tags (format, at most 10, at least one:
/// `event_tags`), pauses (format), task lines (with their phase and
/// the `during` limit of the length).
pub fn validate_event_template(
    form: &EventTemplateForm<'_>,
) -> Result<NewEventTemplate, TaskError> {
    let name = validate_name(form.name)?;
    let length = parse_number(form.length, 1, LENGTH_MAX, TemplateError::Length)?;
    let tags = parse_tag_handles(form.tags)?;
    if tags.is_empty() {
        return Err(ViewError::EventTags.into());
    }
    let pauses = parse_pause_handles(form.pauses)?;
    let tasks = parse_lines(form.tasks)?;
    check_line_lengths(&tasks, length)?;
    Ok(NewEventTemplate {
        name_key: name_key(&name),
        name,
        length,
        tags,
        pauses,
        tasks,
    })
}
