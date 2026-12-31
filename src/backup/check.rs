//! Validation of a parsed backup (`design/backup-format.md`, "Validation on
//! restore"). Pure: no database. Every record is checked with the app's own rule
//! functions, as if it had been typed into the UI: titles, descriptions, dates,
//! the recurrence parser, reminder times, tag names, view and event rules and the
//! limits. Nothing here is a second copy of a rule; this module only feeds the
//! file's values to those functions and checks ids and references.

use std::collections::{HashMap, HashSet};

use super::{format::BackupError, instant, v1};
use crate::tasks::{
    actions::{Action, ActionError, MAX_ACTIONS, Trigger, validate_action},
    book::{
        create::{MAX_ACTIVE_TASKS, MAX_TOTAL_TASKS},
        tags::MAX_TAGS,
        views::{MAX_EVENTS, MAX_VIEWS},
    },
    custom_views::{NewView, ViewError, ViewForm, parse_window, validate_view},
    error::TaskError,
    events::{EventForm, NewEvent, validate_event},
    phases::Phase,
    recurrence::{RecurFields, RecurText, Rule, Weekdays, parse_recurrence},
    subtasks::{LinkFacts, check_link},
    tags::{TAGS_PER_TASK, TagError, ancestor_names, name_key, validate_tag_name},
    templates::{
        EventTemplateForm, MAX_EVENT_TEMPLATES, MAX_TASK_TEMPLATES, MAX_TEMPLATE_SUBTASKS,
        MAX_TEMPLATE_TASKS, NewEventTemplate, NewTaskTemplate, SUBTASK_LINE, TaskTemplateForm,
        TemplateError, check_line_lengths, check_subtask_lines, validate_event_template,
        validate_line, validate_task_template, validate_template_text,
    },
    timers::parse_minutes,
    validation::{
        CalDate, RemindAt, parse_date, parse_handle, validate_dates, validate_description,
        validate_remind, validate_title,
    },
};

/// How far in the future `created_at`, `position`, `completed_at` and `last_completed_at` may
/// be: one day, for clock differences between machines.
const FUTURE_SLACK_SECS: i64 = 86_400;

/// How many times the limits a backup may have: two devices that sync can pass them together
/// (`design/sync.md` "Which change wins").
const MERGED: i64 = 2;

/// A checked tag.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTag {
    /// Public id, lower-case UUID.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Lower-case name (the unique key).
    pub key: String,
    /// Creation instant (RFC 3339), if the file has one.
    pub created_at: Option<String>,
    /// When it was pinned (VL004), `None` when it is not.
    pub pinned_at: Option<String>,
}

/// A checked repeat rule with its stored state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckedRule {
    /// The rule.
    pub rule: Rule,
    /// The date the rule counts from.
    pub anchor: CalDate,
    /// False once the rule has ended.
    pub active: bool,
    /// Due date before the latest check.
    pub prev_due: Option<CalDate>,
    /// Start date before the latest check.
    pub prev_start: Option<CalDate>,
    /// The due date without pauses and the one a pause moved the task to.
    pub moved: Option<(CalDate, CalDate)>,
    /// The last day of the rule; `None` repeats forever.
    pub until: Option<CalDate>,
}

/// A checked task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTask {
    /// Public id, lower-case UUID.
    pub id: String,
    /// Trimmed title.
    pub title: String,
    /// Normalised description.
    pub description: Option<String>,
    /// Due date.
    pub due: Option<CalDate>,
    /// Start date.
    pub start: Option<CalDate>,
    /// Reminder time.
    pub remind: Option<RemindAt>,
    /// Creation instant, if the file has one.
    pub created_at: Option<String>,
    /// Its place in the lists as an instant, when the owner moved it (TK017).
    pub position: Option<String>,
    /// Completion instant.
    pub completed_at: Option<String>,
    /// Instant of the latest check of a recurring task.
    pub last_completed_at: Option<String>,
    /// Ids of the tags (distinct, all in the file).
    pub tags: Vec<String>,
    /// The repeat rule.
    pub recurrence: Option<CheckedRule>,
    /// Id of the parent task (a task of the file) when this is a subtask (TK009).
    pub parent: Option<String>,
    /// The actions that run when the task is checked (TK012), in order.
    pub actions: Vec<Action>,
    /// The actions that run when the time of its timer is up (TK013), in order.
    pub timer_actions: Vec<Action>,
    /// The length of its timer in minutes (TK013).
    pub timer_minutes: Option<i32>,
    /// The title that comes back at the next occurrence (TK014).
    pub title_before: Option<String>,
}

/// A checked custom view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedView {
    /// Public id, lower-case UUID.
    pub id: String,
    /// The validated view.
    pub view: NewView,
    /// Creation instant, if the file has one.
    pub created_at: Option<String>,
    /// When it was pinned (VL004), `None` when it is not.
    pub pinned_at: Option<String>,
}

/// A checked event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedEvent {
    /// Public id, lower-case UUID.
    pub id: String,
    /// The validated event.
    pub event: NewEvent,
    /// The phases of tasks in the event (task id, phase; never `before`), EV001
    /// phases.
    pub phases: Vec<(String, Phase)>,
    /// Creation instant, if the file has one.
    pub created_at: Option<String>,
    /// When it was pinned (VL004), `None` when it is not.
    pub pinned_at: Option<String>,
}

/// A checked task template (TK008).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedTaskTemplate {
    /// Public id, lower-case UUID.
    pub id: String,
    /// The validated template.
    pub template: NewTaskTemplate,
    /// Creation instant, if the file has one.
    pub created_at: Option<String>,
}

/// A checked event template (EV002).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckedEventTemplate {
    /// Public id, lower-case UUID.
    pub id: String,
    /// The validated template (tags and pauses are ids of the file).
    pub template: NewEventTemplate,
    /// Creation instant, if the file has one.
    pub created_at: Option<String>,
}

/// Everything in a backup, validated and ready to insert.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Checked {
    /// Tags.
    pub tags: Vec<CheckedTag>,
    /// Tasks.
    pub tasks: Vec<CheckedTask>,
    /// Custom views.
    pub views: Vec<CheckedView>,
    /// Events.
    pub events: Vec<CheckedEvent>,
    /// Task templates.
    pub task_templates: Vec<CheckedTaskTemplate>,
    /// Event templates.
    pub event_templates: Vec<CheckedEventTemplate>,
}

/// Checks the whole file. `now` is the current time in Unix seconds (for the
/// "not in the future" rule). The first problem found is returned; its position
/// is `list[index]`.
///
/// Order: the list sizes against the limits (so a huge file stops early), then
/// tags, tasks (then their parents, TK009), views, events, task templates and event templates, each record in
/// file order with its id first.
pub fn check(backup: &v1::Backup, now: i64) -> Result<Checked, BackupError> {
    check_sizes(backup)?;
    let mut out = Checked::default();
    let mut tag_ids = HashSet::new();
    let mut tag_keys = HashSet::new();
    for (i, tag) in backup.tags.iter().enumerate() {
        let tag = check_tag(tag, &mut tag_ids, &mut tag_keys, now, i)?;
        out.tags.push(tag);
    }
    check_ancestor_room(&out.tags, &tag_keys)?;
    let mut task_ids = HashSet::new();
    let mut recurring = HashSet::new();
    let mut active = 0i64;
    for (i, task) in backup.tasks.iter().enumerate() {
        let task = check_task(task, &mut task_ids, &tag_ids, now, i)?;
        if task.completed_at.is_none() {
            active += 1;
        }
        if task.recurrence.is_some_and(|r| r.active) {
            recurring.insert(task.id.clone());
        }
        out.tasks.push(task);
    }
    if active > MERGED * MAX_ACTIVE_TASKS {
        return Err(BackupError::file(TaskError::LimitReached.code()));
    }
    check_parents(&backup.tasks, &mut out.tasks, &task_ids)?;
    let mut names = HashSet::new();
    let mut view_ids = HashSet::new();
    for (i, view) in backup.views.iter().enumerate() {
        let view = check_view(view, &mut view_ids, &tag_ids, &mut names, now, i)?;
        out.views.push(view);
    }
    let mut event_ids = HashSet::new();
    for (i, event) in backup.events.iter().enumerate() {
        let known = References {
            tags: &tag_ids,
            tasks: &task_ids,
            recurring: &recurring,
        };
        let event = check_event(event, &mut event_ids, &known, &mut names, now, i)?;
        out.events.push(event);
    }
    let mut template_ids = HashSet::new();
    for (i, template) in backup.task_templates.iter().enumerate() {
        let template = check_task_template(template, &mut template_ids, now, i)?;
        out.task_templates.push(template);
    }
    let mut event_template_ids = HashSet::new();
    let mut template_names = HashSet::new();
    for (i, template) in backup.event_templates.iter().enumerate() {
        let known = References {
            tags: &tag_ids,
            tasks: &task_ids,
            recurring: &recurring,
        };
        let ids = &mut event_template_ids;
        let template = check_event_template(template, ids, &known, &mut template_names, now, i)?;
        out.event_templates.push(template);
    }
    Ok(out)
}

/// The ids that records may refer to.
struct References<'a> {
    /// Ids of all tags in the file.
    tags: &'a HashSet<String>,
    /// Ids of all tasks in the file.
    tasks: &'a HashSet<String>,
    /// Ids of the tasks with an active repeat rule.
    recurring: &'a HashSet<String>,
}

/// The tag limit with the ancestors the restore creates (TA003): a sub tag whose
/// parent is not in the file gets it created, and the file's tags plus those
/// ancestors must stay within [`MAX_TAGS`] (else `tag_limit`, for the file).
fn check_ancestor_room(tags: &[CheckedTag], keys: &HashSet<String>) -> Result<(), BackupError> {
    let mut missing: HashSet<String> = HashSet::new();
    for tag in tags {
        for ancestor in ancestor_names(&tag.name) {
            let key = name_key(ancestor);
            if !keys.contains(&key) {
                missing.insert(key);
            }
        }
    }
    if (keys.len() + missing.len()) as i64 > MERGED * MAX_TAGS {
        return Err(BackupError::file(TaskError::from(TagError::Limit).code()));
    }
    Ok(())
}

/// The limits that depend only on the number of records.
fn check_sizes(backup: &v1::Backup) -> Result<(), BackupError> {
    if backup.tasks.len() as i64 > MERGED * MAX_TOTAL_TASKS {
        return Err(BackupError::file(TaskError::TotalReached.code()));
    }
    if backup.tags.len() as i64 > MERGED * MAX_TAGS {
        return Err(BackupError::file(TaskError::from(TagError::Limit).code()));
    }
    if backup.views.len() as i64 > MERGED * MAX_VIEWS {
        return Err(BackupError::file(TaskError::from(ViewError::Limit).code()));
    }
    if backup.events.len() as i64 > MERGED * MAX_EVENTS {
        return Err(BackupError::file(
            TaskError::from(ViewError::EventLimit).code(),
        ));
    }
    if backup.task_templates.len() as i64 > MERGED * MAX_TASK_TEMPLATES
        || backup.event_templates.len() as i64 > MERGED * MAX_EVENT_TEMPLATES
    {
        return Err(BackupError::file(TemplateError::Limit.code()));
    }
    Ok(())
}

/// A record's `id`: present, a UUID and not seen before in its list.
fn check_id(
    raw: Option<&str>,
    seen: &mut HashSet<String>,
    list: &str,
    index: usize,
) -> Result<String, BackupError> {
    let id = raw
        .and_then(parse_handle)
        .ok_or_else(|| BackupError::record("backup_ids", list, index))?;
    if !seen.insert(id.clone()) {
        return Err(BackupError::record("backup_ids", list, index));
    }
    Ok(id)
}

/// An instant: absent, or RFC 3339 and not more than a day in the future.
fn check_instant(
    raw: Option<&str>,
    now: i64,
    list: &str,
    index: usize,
) -> Result<Option<String>, BackupError> {
    let Some(text) = raw else {
        return Ok(None);
    };
    match instant::parse(text) {
        Some(seconds) if seconds <= now + FUTURE_SLACK_SECS => Ok(Some(text.to_owned())),
        _ => Err(BackupError::record("backup_values", list, index)),
    }
}

/// References to records of the file: every id must be a UUID naming a record in
/// `known` (`backup_refs`). Duplicates count once, like in the UI.
fn check_refs(
    raw: &[String],
    known: &HashSet<String>,
    list: &str,
    index: usize,
) -> Result<Vec<String>, BackupError> {
    let mut out: Vec<String> = Vec::new();
    for item in raw {
        let id = parse_handle(item)
            .filter(|id| known.contains(id))
            .ok_or_else(|| BackupError::record("backup_refs", list, index))?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

/// Checks one tag: id, name (the tag-name rule, sub tags included: TA003) and
/// case-insensitive uniqueness.
fn check_tag(
    tag: &v1::Tag,
    ids: &mut HashSet<String>,
    keys: &mut HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedTag, BackupError> {
    let id = check_id(tag.id.as_deref(), ids, "tags", index)?;
    let name = validate_tag_name(tag.name.as_deref().unwrap_or(""))
        .map_err(|e| BackupError::rule(e, "tags", index))?;
    let key = name_key(&name);
    if !keys.insert(key.clone()) {
        return Err(BackupError::record("backup_values", "tags", index));
    }
    let created_at = check_instant(tag.created_at.as_deref(), now, "tags", index)?;
    Ok(CheckedTag {
        id,
        name,
        key,
        created_at,
        pinned_at: check_instant(tag.pinned_at.as_deref(), now, "tags", index)?,
    })
}

/// Checks one task: id, title, description, dates, repeat rule, reminder, instants
/// and tag references, each with the app's rule.
fn check_task(
    task: &v1::Task,
    ids: &mut HashSet<String>,
    tag_ids: &HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedTask, BackupError> {
    let id = check_id(task.id.as_deref(), ids, "tasks", index)?;
    let title = validate_title(task.title.as_deref().unwrap_or(""))
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let description = validate_description(task.description.as_deref().unwrap_or(""))
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let (due, start) = validate_dates(
        task.due_date.as_deref().unwrap_or(""),
        task.start_date.as_deref().unwrap_or(""),
    )
    .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let remind = validate_remind(task.remind_at.as_deref().unwrap_or(""), due)
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let created_at = check_instant(task.created_at.as_deref(), now, "tasks", index)?;
    let position = check_instant(task.position.as_deref(), now, "tasks", index)?;
    let completed_at = check_instant(task.completed_at.as_deref(), now, "tasks", index)?;
    let last_completed_at = check_instant(task.last_completed_at.as_deref(), now, "tasks", index)?;
    let recurrence = task
        .recurrence
        .as_ref()
        .map(|rule| check_recurrence(rule, due, completed_at.is_some(), index))
        .transpose()?;
    let tags = check_refs(&task.tags, tag_ids, "tasks", index)?;
    if tags.len() > MERGED as usize * TAGS_PER_TASK {
        return Err(BackupError::rule(TagError::Count, "tasks", index));
    }
    let title_before = task
        .title_before
        .as_deref()
        .map(validate_title)
        .transpose()
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let timer_minutes = task
        .timer_minutes
        .map(|minutes| parse_minutes(&minutes.to_string()))
        .transpose()
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
    let (actions, timer_actions) = check_actions(&task.actions, index)?;
    Ok(CheckedTask {
        id,
        title,
        description,
        due,
        start,
        remind,
        created_at,
        position,
        completed_at,
        last_completed_at,
        tags,
        recurrence,
        parent: None,
        actions,
        timer_actions,
        timer_minutes,
        title_before,
    })
}

/// Checks the actions of a task (TK012) with the rules of the dialog: the trigger and
/// type (`action_invalid`), title and days, and at most [`MAX_ACTIONS`] per trigger
/// (`action_limit`). Returns those for `completed` and for `timer_ended`.
fn check_actions(
    actions: &[v1::TaskAction],
    index: usize,
) -> Result<(Vec<Action>, Vec<Action>), BackupError> {
    let (mut completed, mut timer_ended) = (Vec::new(), Vec::new());
    for action in actions {
        let list = match action.trigger.as_deref().and_then(Trigger::parse) {
            Some(Trigger::Completed) => &mut completed,
            Some(Trigger::TimerEnded) => &mut timer_ended,
            None => return Err(BackupError::rule(ActionError::Invalid, "tasks", index)),
        };
        if list.len() == MAX_ACTIONS {
            return Err(BackupError::rule(ActionError::Limit, "tasks", index));
        }
        let days = action.days.map(|n| n.to_string()).unwrap_or_default();
        let action = validate_action(
            action.kind.as_deref().unwrap_or(""),
            &days,
            action.text.as_deref().unwrap_or(""),
        )
        .map_err(|e| BackupError::rule(e, "tasks", index))?;
        list.push(action);
    }
    Ok((completed, timer_ended))
}

/// Checks the parents of the tasks (TK009) once every task is known, with the
/// rules of the app ([`check_link`]) in file order: the parent must be a task of
/// the file (`backup_refs`, also for a malformed id), not the task itself
/// (`subtask_self`), not a subtask (`subtask_depth`; this also refuses every
/// cycle), the task must have no subtasks of its own (`subtask_depth`) and no
/// repeat rule (`subtask_recur`), and a parent gets at most 50 subtasks (the 51st
/// is `subtask_limit`). Sets `parent` of the checked tasks.
fn check_parents(
    raw: &[v1::Task],
    tasks: &mut [CheckedTask],
    known: &HashSet<String>,
) -> Result<(), BackupError> {
    let mut parent_of: HashMap<String, String> = HashMap::new();
    for (i, task) in raw.iter().enumerate() {
        let Some(text) = task.parent.as_deref() else {
            continue;
        };
        let parent = parse_handle(text)
            .filter(|id| known.contains(id))
            .ok_or_else(|| BackupError::record("backup_refs", "tasks", i))?;
        parent_of.insert(tasks[i].id.clone(), parent);
    }
    let has_children: HashSet<&String> = parent_of.values().collect();
    let mut taken: HashMap<&String, usize> = HashMap::new();
    for (i, task) in tasks.iter().enumerate() {
        let Some(parent) = parent_of.get(&task.id) else {
            continue;
        };
        let count = taken.entry(parent).or_insert(0);
        check_link(&LinkFacts {
            same_task: *parent == task.id,
            parent_is_subtask: parent_of.contains_key(parent),
            child_has_subtasks: has_children.contains(&task.id),
            child_recurring: task.recurrence.is_some(),
            parent_subtasks: *count / MERGED as usize,
        })
        .map_err(|e| BackupError::rule(e, "tasks", i))?;
        *count += 1;
    }
    for task in tasks.iter_mut() {
        task.parent = parent_of.get(&task.id).cloned();
    }
    Ok(())
}

/// Checks a repeat rule. The kind and its parameters go through the app's strict
/// parser ([`parse_recurrence`], which also requires a due date); a kind the app
/// does not know is an unknown enum word (`backup_values`). The anchor and the
/// undo dates are dates in the app's range; a rule that has ended (`active` false)
/// belongs to a completed task.
fn check_recurrence(
    rule: &v1::Recurrence,
    due: Option<CalDate>,
    completed: bool,
    index: usize,
) -> Result<CheckedRule, BackupError> {
    let values = || BackupError::record("backup_values", "tasks", index);
    let kind = rule.kind.as_deref().unwrap_or("");
    // `defaults` yields an empty kind for a name the app does not know.
    if RecurText::defaults(kind, "2000-01-01").recur.is_empty() {
        return Err(values());
    }
    let text = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let (n, month, day) = (text(rule.n), text(rule.month), text(rule.day));
    // `weekdays` (optional) is the whole list, and `weekday` its first day.
    let weekdays = if rule.weekdays.is_empty() {
        rule.weekday.as_slice()
    } else {
        &rule.weekdays
    };
    if weekdays.first().copied() != rule.weekday {
        return Err(values());
    }
    let weekday = if weekdays.is_empty() {
        String::new()
    } else {
        let days = weekdays.iter().map(|d| u32::try_from(*d).unwrap_or(0));
        // "0" is no weekday: the parser below refuses the rule.
        Weekdays::from_days(days).map_or_else(|| "0".to_owned(), |set| set.to_string())
    };
    let fields = RecurFields {
        recur: kind,
        n: &n,
        unit: rule.unit.as_deref().unwrap_or(""),
        weekday: &weekday,
        month: &month,
        day: &day,
        until: "",
    };
    let parsed = parse_recurrence(&fields, due)
        .map_err(|e| BackupError::rule(e, "tasks", index))?
        .ok_or_else(values)?;
    let date = |raw: Option<&str>| {
        parse_date(raw.unwrap_or("")).map_err(|e| BackupError::rule(e, "tasks", index))
    };
    let anchor = date(rule.anchor.as_deref())?.ok_or_else(values)?;
    let active = rule.active.unwrap_or(true);
    if !active && !completed {
        return Err(values());
    }
    let moved = match (
        date(rule.unpaused_due_date.as_deref())?,
        date(rule.moved_due_date.as_deref())?,
    ) {
        (Some(unpaused), Some(moved)) => Some((unpaused, moved)),
        (None, None) => None,
        _ => return Err(values()),
    };
    Ok(CheckedRule {
        moved,
        rule: parsed,
        anchor,
        active,
        prev_due: date(rule.prev_due_date.as_deref())?,
        prev_start: date(rule.prev_start_date.as_deref())?,
        until: date(rule.until.as_deref())?,
    })
}

/// Checks one view: id, tag references, name uniqueness across views and events,
/// and every other rule through [`validate_view`].
fn check_view(
    view: &v1::View,
    ids: &mut HashSet<String>,
    tag_ids: &HashSet<String>,
    names: &mut HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedView, BackupError> {
    let id = check_id(view.id.as_deref(), ids, "views", index)?;
    let tags = check_refs(&view.tags, tag_ids, "views", index)?.join(" ");
    let basis = view.window_basis.as_deref().unwrap_or("");
    // An unknown basis word is a bad enum value of the file; a window that is
    // wrong in other ways (days) keeps the app's code.
    if !basis.is_empty() && parse_window(basis, "1").is_err() {
        return Err(BackupError::record("backup_values", "views", index));
    }
    let days = view.window_days.map(|d| d.to_string()).unwrap_or_default();
    let date = |raw: &'_ Option<String>| raw.clone().unwrap_or_default();
    let checked = validate_view(&ViewForm {
        name: view.name.as_deref().unwrap_or(""),
        match_mode: view.match_mode.as_deref().unwrap_or(""),
        tags: &tags,
        start_from: &date(&view.start_from),
        start_to: &date(&view.start_to),
        due_from: &date(&view.due_from),
        due_to: &date(&view.due_to),
        window_basis: basis,
        window_days: &days,
    })
    .map_err(|e| match e {
        TaskError::View(ViewError::Mode) => BackupError::record("backup_values", "views", index),
        other => BackupError::rule(other, "views", index),
    })?;
    claim_name(names, &checked.name_key, "views", index)?;
    Ok(CheckedView {
        id,
        view: checked,
        created_at: check_instant(view.created_at.as_deref(), now, "views", index)?,
        pinned_at: check_instant(view.pinned_at.as_deref(), now, "views", index)?,
    })
}

/// Checks one event: id, tag and pause references, name uniqueness across views
/// and events, every other rule through [`validate_event`], and the task phases
/// ([`check_phases`]).
fn check_event(
    event: &v1::Event,
    ids: &mut HashSet<String>,
    known: &References<'_>,
    names: &mut HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedEvent, BackupError> {
    let id = check_id(event.id.as_deref(), ids, "events", index)?;
    let tags = check_refs(&event.tags, known.tags, "events", index)?.join(" ");
    // Version 0.2.0 also exported pauses of tasks that were finished or no longer
    // repeated; they have no effect and are dropped, so such a file still restores.
    let pauses: Vec<String> = check_refs(&event.pauses, known.tasks, "events", index)?
        .into_iter()
        .filter(|task| known.recurring.contains(task))
        .collect();
    let pauses = pauses.join(" ");
    let checked = validate_event(&EventForm {
        name: event.name.as_deref().unwrap_or(""),
        start: event.start_date.as_deref().unwrap_or(""),
        end: event.end_date.as_deref().unwrap_or(""),
        tags: &tags,
        pauses: &pauses,
    })
    .map_err(|e| BackupError::rule(e, "events", index))?;
    claim_name(names, &checked.name_key, "events", index)?;
    let phases = check_phases(&event.phases, known.tasks, index)?;
    Ok(CheckedEvent {
        id,
        event: checked,
        phases,
        created_at: check_instant(event.created_at.as_deref(), now, "events", index)?,
        pinned_at: check_instant(event.pinned_at.as_deref(), now, "events", index)?,
    })
}

/// Checks the task phases of an event (EV001 phases): each task must be a task of
/// the file (`backup_refs`), listed once, with one of the four phase words
/// (`backup_values` otherwise). `before` is the default and is dropped. Whether the
/// task is part of the event is not checked: such a row has no effect, as in the
/// app.
fn check_phases(
    phases: &[v1::EventPhase],
    tasks: &HashSet<String>,
    index: usize,
) -> Result<Vec<(String, Phase)>, BackupError> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for item in phases {
        let task = item
            .task
            .as_deref()
            .and_then(parse_handle)
            .filter(|id| tasks.contains(id))
            .ok_or_else(|| BackupError::record("backup_refs", "events", index))?;
        let phase = Phase::parse(item.phase.as_deref().unwrap_or(""))
            .ok_or_else(|| BackupError::record("backup_values", "events", index))?;
        if !seen.insert(task.clone()) {
            return Err(BackupError::record("backup_values", "events", index));
        }
        if phase != Phase::Before {
            out.push((task, phase));
        }
    }
    Ok(out)
}

/// Views and events share one name space (ignoring case): a name used twice is
/// `view_name_taken`, as in the UI.
fn claim_name(
    names: &mut HashSet<String>,
    key: &str,
    list: &str,
    index: usize,
) -> Result<(), BackupError> {
    if names.insert(key.to_owned()) {
        Ok(())
    } else {
        Err(BackupError::rule(ViewError::NameTaken, list, index))
    }
}

/// The weekday text ([`Weekdays`]) of a list of weekdays: empty for none, `0` (which
/// the recurrence parser refuses) for a list that is not strictly ascending days 1
/// to 7.
fn weekday_text(days: &[i64]) -> String {
    if days.is_empty() {
        return String::new();
    }
    let days = days.iter().map(|d| u32::try_from(*d).unwrap_or(0));
    Weekdays::from_days(days).map_or_else(|| "0".to_owned(), |set| set.to_string())
}

/// Checks one task template (TK008): id, then every field through
/// [`validate_task_template`] (the rules of the template dialog); a rule kind the
/// app does not know is `backup_values`.
fn check_task_template(
    template: &v1::TaskTemplate,
    ids: &mut HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedTaskTemplate, BackupError> {
    const LIST: &str = "task_templates";
    let id = check_id(template.id.as_deref(), ids, LIST, index)?;
    let rule = template.recurrence.clone().unwrap_or_default();
    let kind = rule.kind.as_deref().unwrap_or("");
    if template.recurrence.is_some() && RecurText::defaults(kind, "2000-01-01").recur.is_empty() {
        return Err(BackupError::record("backup_values", LIST, index));
    }
    let text = |n: Option<i64>| n.map(|n| n.to_string()).unwrap_or_default();
    let (n, month, day) = (text(rule.n), text(rule.month), text(rule.day));
    let weekday = weekday_text(&rule.weekdays);
    let (due, start) = (text(template.due_offset), text(template.start_offset));
    let form = TaskTemplateForm {
        text: template.text.as_deref().unwrap_or(""),
        description: template.description.as_deref().unwrap_or(""),
        due_offset: &due,
        start_offset: &start,
        recur: RecurFields {
            recur: kind,
            n: &n,
            unit: rule.unit.as_deref().unwrap_or(""),
            weekday: &weekday,
            month: &month,
            day: &day,
            until: "",
        },
        remind: template.remind_at.as_deref().unwrap_or(""),
        subtasks: "",
    };
    let mut checked =
        validate_task_template(&form).map_err(|e| BackupError::rule(e, LIST, index))?;
    // Each text on its own, so a line feed inside one can't make two (TK015).
    if template.subtasks.len() > MAX_TEMPLATE_SUBTASKS {
        return Err(BackupError::rule(TemplateError::Subtasks, LIST, index));
    }
    for text in &template.subtasks {
        let text = validate_template_text(text).map_err(|e| BackupError::rule(e, LIST, index))?;
        checked.subtasks.push(text);
    }
    Ok(CheckedTaskTemplate {
        id,
        template: checked,
        created_at: check_instant(template.created_at.as_deref(), now, LIST, index)?,
    })
}

/// Checks one event template (EV002): id, tag and pause references (pauses name
/// tasks with an active rule), name, length, tags and pauses through
/// [`validate_event_template`], every task line through [`validate_line`] (at most
/// 50: `template_tasks`; an unknown phase word is `backup_values`, the `during`
/// days are checked against the length; a subtask line with a phase or days, or
/// first, is `template_subtask`), and the name unique among event templates
/// (`template_name_taken`).
fn check_event_template(
    template: &v1::EventTemplate,
    ids: &mut HashSet<String>,
    known: &References<'_>,
    names: &mut HashSet<String>,
    now: i64,
    index: usize,
) -> Result<CheckedEventTemplate, BackupError> {
    const LIST: &str = "event_templates";
    let id = check_id(template.id.as_deref(), ids, LIST, index)?;
    let tags = check_refs(&template.tags, known.tags, LIST, index)?.join(" ");
    let pauses = check_refs(&template.pauses, known.recurring, LIST, index)?.join(" ");
    let length = template
        .length_days
        .map(|n| n.to_string())
        .unwrap_or_default();
    let mut checked = validate_event_template(&EventTemplateForm {
        name: template.name.as_deref().unwrap_or(""),
        length: &length,
        tags: &tags,
        pauses: &pauses,
        tasks: "",
    })
    .map_err(|e| BackupError::rule(e, LIST, index))?;
    if template.tasks.len() > MAX_TEMPLATE_TASKS {
        return Err(BackupError::rule(TemplateError::Tasks, LIST, index));
    }
    for line in &template.tasks {
        let days = line.days_before.map(|n| n.to_string()).unwrap_or_default();
        // A phase word the app does not know is a bad enum value of the file.
        let phase = line.phase.as_deref().unwrap_or("before");
        if Phase::parse(phase).is_none() {
            return Err(BackupError::record("backup_values", LIST, index));
        }
        // A subtask line has no phase of its own (TK015).
        let phase = match line.subtask {
            Some(true) if phase != "before" => {
                return Err(BackupError::rule(TemplateError::Subtask, LIST, index));
            }
            Some(true) => SUBTASK_LINE,
            _ => phase,
        };
        let line = validate_line(line.text.as_deref().unwrap_or(""), phase, &days)
            .map_err(|e| BackupError::rule(e, LIST, index))?;
        checked.tasks.push(line);
    }
    check_line_lengths(&checked.tasks, checked.length)
        .map_err(|e| BackupError::rule(e, LIST, index))?;
    check_subtask_lines(&checked.tasks).map_err(|e| BackupError::rule(e, LIST, index))?;
    if !names.insert(checked.name_key.clone()) {
        return Err(BackupError::rule(TemplateError::NameTaken, LIST, index));
    }
    Ok(CheckedEventTemplate {
        id,
        template: checked,
        created_at: check_instant(template.created_at.as_deref(), now, LIST, index)?,
    })
}
