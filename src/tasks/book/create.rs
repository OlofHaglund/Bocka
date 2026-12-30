//! Creating a task (TK001, TA001), in an event view with its phase (EV001).

use super::{
    super::{
        custom_views::{ViewError, parse_tag_handles},
        error::TaskError,
        phases::Phase,
        recurrence::{RecurFields, Rule, parse_recurrence, parse_until},
        tags::{TagError, parse_title},
        validation::{CalDate, RemindAt, parse_handle, validate_dates, validate_remind},
    },
    Book, free_moment, new_handle,
    records::{Repeat, Task},
};
use crate::clock::SECOND;

/// Most active (unchecked) tasks the instance can have.
pub const MAX_ACTIVE_TASKS: i64 = 500;

/// Most tasks in total, active and completed.
pub const MAX_TOTAL_TASKS: i64 = 2000;

/// Most tasks that can be created within [`RATE_WINDOW_SECS`].
pub const MAX_CREATES_PER_WINDOW: i64 = 20;

/// Length of the rolling creation window, in seconds.
pub const RATE_WINDOW_SECS: i64 = 60;

/// What to create: the raw request values of the create form.
#[derive(Debug, Clone, Copy, Default)]
pub struct NewTask<'a> {
    /// The title as typed, with `#word` tags.
    pub title: &'a str,
    /// Due date text (empty: none).
    pub due: &'a str,
    /// Start date text (empty: none).
    pub start: &'a str,
    /// Tag handles separated by whitespace (the tags prefilled by the view).
    pub tags: &'a str,
    /// The repeat rule fields (all empty: no rule).
    pub recur: RecurFields<'a>,
    /// The reminder time `HH:MM` (empty: none).
    pub remind: &'a str,
}

/// The event phase sent with the create form of an event view (EV001 phases): the
/// raw event handle and phase word, both empty outside an event view.
#[derive(Debug, Clone, Copy, Default)]
pub struct InEvent<'a> {
    /// The event's handle.
    pub event: &'a str,
    /// The phase word (`before`, `start_day`, `during`, `after`).
    pub phase: &'a str,
}

/// A task that passed [`validate_new`]: what [`insert_valid`] stores.
#[derive(Debug, Clone)]
pub(crate) struct ValidTask {
    /// The title without its tags.
    pub title: String,
    /// The tag names found in the title.
    pub tag_names: Vec<String>,
    /// The tag handles sent with the form.
    pub handles: Vec<String>,
    /// The due date.
    pub due: Option<CalDate>,
    /// The start date.
    pub start: Option<CalDate>,
    /// The repeat rule (only with a due date).
    pub rule: Option<Rule>,
    /// The last day of the repeat rule (`None`: forever).
    pub until: Option<CalDate>,
    /// The reminder time (only with a due date).
    pub remind: Option<RemindAt>,
    /// The normalised description; `None` for none. The create form has no
    /// description; a task template (TK008) may have one.
    pub description: Option<String>,
}

/// The validation of [`create`], without the database: title and its tags, dates,
/// repeat rule, reminder and tag handles, in that order. Rejections are logged with
/// their code and input lengths only.
pub(crate) fn validate_new(new: &NewTask<'_>) -> Result<ValidTask, TaskError> {
    let (raw_title, raw_due, raw_start) = (new.title, new.due, new.start);
    let parsed = parse_title(raw_title)
        .map_err(TaskError::from)
        .inspect_err(|e| {
            leptos::logging::warn!(
                "task rejected: code={} length={}",
                e.code(),
                raw_title.chars().count()
            );
        })?;
    let (due, start) = validate_dates(raw_due, raw_start).inspect_err(|e| {
        leptos::logging::warn!(
            "task rejected: code={} lengths={}/{}",
            TaskError::Date(*e).code(),
            raw_due.len(),
            raw_start.len()
        );
    })?;
    let recur =
        parse_recurrence(&new.recur, due).and_then(|rule| Ok((rule, parse_until(&new.recur)?)));
    let (rule, until) = recur.inspect_err(|e| {
        leptos::logging::warn!("task rejected: code={}", TaskError::Recur(*e).code());
    })?;
    let remind = validate_remind(new.remind, due).inspect_err(|e| {
        leptos::logging::warn!("task rejected: code={}", TaskError::Remind(*e).code());
    })?;
    let handles = parse_tag_handles(new.tags).map_err(|e| match e {
        // The limit is the same as a view's, the message is not.
        TaskError::View(ViewError::Tags) => TagError::Count.into(),
        e => e,
    })?;
    Ok(ValidTask {
        title: parsed.title,
        tag_names: parsed.tags,
        handles,
        due,
        start,
        rule,
        until,
        remind,
        description: None,
    })
}

impl Book {
    /// Checks the request values, then the limits, and creates the task. Returns its handle.
    /// The order of the checks and their errors are those of `design/task-model.md`.
    pub fn create_task(&mut self, new: &NewTask<'_>, now: i64) -> Result<String, TaskError> {
        self.create_task_in_event(new, &InEvent::default(), now)
    }

    /// [`Book::create_task`], with a phase when the new task is part of the event. An unknown
    /// event or phase, or a task that is not part of the event, is no error.
    pub fn create_task_in_event(
        &mut self,
        new: &NewTask<'_>,
        in_event: &InEvent<'_>,
        now: i64,
    ) -> Result<String, TaskError> {
        let id = self.insert_task(&validate_new(new)?, true, now)?;
        if let (Some(phase), Some(event)) =
            (Phase::parse(in_event.phase), parse_handle(in_event.event))
        {
            self.set_phase_if_member(&id, &event, phase);
        }
        Ok(id)
    }

    /// Stores the phase of the task `id` in `event`, if the task is part of it; true if so.
    pub fn set_phase_if_member(&mut self, id: &str, event: &str, phase: Phase) -> bool {
        let is_member = match (self.tasks.get(id), self.events.get(event)) {
            (Some(task), Some(event)) => self.is_in_event(task, event),
            _ => false,
        };
        if is_member && let Some(task) = self.tasks.get_mut(id) {
            if phase == Phase::Before {
                task.phases.remove(event);
            } else {
                task.phases.insert(event.to_owned(), phase);
            }
        }
        is_member
    }

    /// Stores a checked task and returns its handle. Without `check_rate` it doesn't count
    /// against the tasks per minute (the tasks of an event template, EV002).
    pub(in crate::tasks) fn insert_task(
        &mut self,
        valid: &ValidTask,
        check_rate: bool,
        now: i64,
    ) -> Result<String, TaskError> {
        if self.counted(self.tasks.len()) >= MAX_TOTAL_TASKS as usize {
            leptos::logging::warn!("task total limit reached");
            return Err(TaskError::TotalReached);
        }
        if self.counted(self.active_tasks()) >= MAX_ACTIVE_TASKS as usize {
            leptos::logging::warn!("task limit reached");
            return Err(TaskError::LimitReached);
        }
        let since = now - RATE_WINDOW_SECS * SECOND;
        let recent = self
            .tasks
            .iter()
            .filter(|(_, t)| t.created_at > since)
            .count();
        if check_rate && !self.is_merging && recent >= MAX_CREATES_PER_WINDOW as usize {
            leptos::logging::warn!("task rate limit hit");
            return Err(TaskError::RateLimited);
        }
        let repeat = valid.rule.zip(valid.due);
        let task = Task {
            title: valid.title.clone(),
            description: valid.description.clone(),
            due: valid.due,
            start: valid.start,
            remind_at: valid.remind,
            created_at: free_moment(now, self.tasks.iter().map(|(_, t)| t.created_at)),
            repeat: repeat.map(|(rule, due)| Repeat::new(rule, valid.until, due)),
            ..Task::default()
        };
        let id = new_handle("task", &valid.title)?;
        self.tasks.insert(&id, task);
        self.add_tags(&id, &valid.handles, &valid.tag_names, now)?;
        leptos::logging::log!(
            "task created: title_length={} tags={} recurring={}",
            valid.title.chars().count(),
            valid.tag_names.len() + valid.handles.len(),
            valid.rule.is_some()
        );
        Ok(id)
    }

    /// The number of unchecked tasks, subtasks included.
    pub fn active_tasks(&self) -> usize {
        let active = |(_, task): &(_, &Task)| task.completed_at.is_none();
        self.tasks.iter().filter(active).count()
    }
}
