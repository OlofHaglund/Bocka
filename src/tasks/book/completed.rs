//! Old completed tasks (TK016, `design/task-model.md` "Old completed tasks"): the list of
//! the settings, the setting, and removing those checked more than a month ago.

use std::cmp::Reverse;

use super::{
    super::{
        completed_api::{CompletedList, CompletedTask, LIST_MAX},
        error::TaskError,
        recurrence::{add_days, add_months, days_between},
        validation::CalDate,
    },
    Book, Moment,
    records::Task,
};
use crate::clock::DAY;

/// The first day of [`crate::clock`].
const EPOCH: CalDate = CalDate {
    year: 1970,
    month: 1,
    day: 1,
};

/// The same time one calendar month earlier (UTC), or on the last day of a shorter month.
fn month_before(at: i64) -> i64 {
    add_days(EPOCH, at.div_euclid(DAY))
        .and_then(|day| add_months(day, -1))
        .map_or(at, |day| {
            days_between(EPOCH, day) * DAY + at.rem_euclid(DAY)
        })
}

impl Book {
    /// The completed tasks that are not removed yet, subtasks too, the latest first and at
    /// most [`LIST_MAX`].
    pub fn completed_list(&self, now: Moment<'_>) -> CompletedList {
        let keeps_all = self.settings().keep_completed;
        let since = month_before(now.at);
        let mut rows: Vec<(i64, &str, &Task)> = self
            .tasks
            .iter()
            .filter_map(|(id, task)| Some((task.completed_at?, id, task)))
            .filter(|(at, ..)| keeps_all || *at > since)
            .collect();
        rows.sort_by_key(|(at, _, task)| Reverse((*at, task.created_at)));
        let more = rows.len() > LIST_MAX;
        rows.truncate(LIST_MAX);
        let parent = |task: &Task| Some(self.task_ref(task.parent.as_deref()?)?.title);
        CompletedList {
            keep: if keeps_all { "never" } else { "month" }.to_owned(),
            tasks: rows
                .into_iter()
                .map(|(at, id, task)| CompletedTask {
                    id: id.to_owned(),
                    title: task.title.clone(),
                    tags: self.tags_of_task(id),
                    completed_on: now.calendar.day(at).to_string(),
                    parent: parent(task),
                })
                .collect(),
            more,
            today: now.today().to_string(),
        }
    }

    /// Sets how long completed tasks are kept: `month` or `never`. After a change to `month`
    /// nothing is removed for a day, so a slip can be taken back.
    pub fn set_keep_completed(&mut self, raw: &str, now: i64) -> Result<(), TaskError> {
        let keep_completed = match raw {
            "month" => false,
            "never" => true,
            _ => {
                leptos::logging::warn!("keep setting rejected: code=keep_invalid");
                return Err(TaskError::KeepInvalid);
            }
        };
        let mut settings = self.settings();
        if settings.keep_completed && !keep_completed {
            settings.cleanup_after = Some(now + DAY);
        }
        settings.keep_completed = keep_completed;
        self.set_settings(settings);
        leptos::logging::log!("keep completed tasks: {raw}");
        Ok(())
    }

    /// Removes the tasks checked more than a month ago, unless the setting keeps them. A task
    /// goes with its subtasks; it stays while one of them is open or was checked within the
    /// month, or while its repeat rule is active. There is no undo. Returns how many went.
    pub fn remove_old_completed(&mut self, now: i64) -> usize {
        let settings = self.settings();
        if settings.keep_completed || settings.cleanup_after.is_some_and(|after| after > now) {
            return 0;
        }
        let since = month_before(now);
        let is_old = |task: &Task| task.completed_at.is_some_and(|at| at <= since);
        let old: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, task)| {
                task.parent.is_none() && is_old(task) && task.active_repeat().is_none()
            })
            .filter(|(id, _)| self.subtasks_of(id).iter().all(|(_, task)| is_old(task)))
            .map(|(id, _)| id.to_owned())
            .collect();
        let removed = old.iter().map(|id| self.remove_with_subtasks(id)).sum();
        if removed > 0 {
            leptos::logging::log!("old completed tasks removed: {removed}");
        }
        removed
    }
}
