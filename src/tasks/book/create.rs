//! Creating a task (TK001, TA001), in an event view with its phase (EV001).

use super::{
    super::{
        error::TaskError,
        phases::Phase,
        service::{
            InEvent, MAX_ACTIVE_TASKS, MAX_CREATES_PER_WINDOW, MAX_TOTAL_TASKS, NewTask,
            RATE_WINDOW_SECS, ValidTask, validate_new,
        },
        validation::parse_handle,
    },
    Book, free_moment, new_handle,
    records::{Repeat, Task},
};
use crate::clock::SECOND;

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
        if self.tasks.len() >= MAX_TOTAL_TASKS as usize {
            leptos::logging::warn!("task total limit reached");
            return Err(TaskError::TotalReached);
        }
        if self.active_tasks() >= MAX_ACTIVE_TASKS as usize {
            leptos::logging::warn!("task limit reached");
            return Err(TaskError::LimitReached);
        }
        let since = now - RATE_WINDOW_SECS * SECOND;
        let recent = self
            .tasks
            .iter()
            .filter(|(_, t)| t.created_at > since)
            .count();
        if check_rate && recent >= MAX_CREATES_PER_WINDOW as usize {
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
        let id = new_handle()?;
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
