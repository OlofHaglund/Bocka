//! Timers of tasks (TK013, `design/timer.md`): start, stop, the data for the page, and
//! ending those whose time is up.

use super::{
    super::{
        api::TaskDetail,
        error::TaskError,
        timers::{EndedTimer, RunningTimer, TimerError, TimerStatus, parse_minutes},
    },
    Book, Moment,
    records::{Task, Timer},
};
use crate::clock::{MINUTE, SECOND};

/// How long the popup shows a timer that ended.
pub const POPUP_HOURS: i32 = 12;

/// Most ended timers in the popup.
pub const POPUP_MAX: i64 = 50;

/// Most timers that one pass ends.
const MAX_PER_PASS: usize = 50;

impl Book {
    /// Starts the timer of a task, or starts it over.
    pub fn start_timer(
        &mut self,
        handle: &str,
        minutes: &str,
        now: i64,
    ) -> Result<TaskDetail, TaskError> {
        let minutes = parse_minutes(minutes)
            .inspect_err(|e| leptos::logging::warn!("timer rejected: code={}", e.code()))?;
        let id = self.find_task(handle)?;
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        if task.completed_at.is_some() {
            return Err(TimerError::Checked.into());
        }
        task.timer = Some(Timer {
            ends_at: Some(now + i64::from(minutes) * MINUTE),
            ..Timer::stopped(minutes)
        });
        leptos::logging::log!("timer started: minutes={minutes}");
        self.detail(&id)
    }

    /// Stops the timer of a task; its actions don't run.
    pub fn stop_timer(&mut self, handle: &str) -> Result<TaskDetail, TaskError> {
        let id = self.find_task(handle)?;
        self.stop_timers(std::slice::from_ref(&id));
        self.detail(&id)
    }

    /// Stops the timers of the tasks and takes ended ones out of the popup.
    pub(super) fn stop_timers(&mut self, ids: &[String]) {
        for id in ids {
            let is_shown = |timer: &Timer| timer.ends_at.is_some() || timer.ended_at.is_some();
            let timer = self.tasks.get(id).and_then(|task| task.timer.as_ref());
            if timer.is_some_and(is_shown)
                && let Some(task) = self.tasks.get_mut(id)
                && let Some(timer) = &mut task.timer
            {
                *timer = Timer::stopped(timer.minutes);
                leptos::logging::log!("timer stopped");
            }
        }
    }

    /// The running timers and the recently ended ones of open tasks.
    pub fn timers(&self, now: i64) -> TimerStatus {
        let seconds = |at: i64| at.div_euclid(SECOND);
        let mut running = Vec::new();
        let mut ended = Vec::new();
        for (id, task) in self.tasks.iter() {
            let Some(timer) = task.timer.as_ref().filter(|_| task.completed_at.is_none()) else {
                continue;
            };
            if let Some(at) = timer.ends_at {
                let ends_at = seconds(at);
                let task_id = id.to_owned();
                let line = RunningTimer {
                    task: task_id,
                    ends_at,
                };
                running.push(((at, task.created_at), line));
            }
            let since = now - i64::from(POPUP_HOURS) * 60 * MINUTE;
            if let Some(at) = timer.ended_at.filter(|at| *at > since) {
                let line = EndedTimer {
                    task: id.to_owned(),
                    title: task.title.clone(),
                    ended_at: seconds(at),
                    failed: timer.failed.clone(),
                };
                ended.push(((at, task.created_at), line));
            }
        }
        running.sort_by_key(|(order, _)| *order);
        ended.sort_by_key(|(order, _)| std::cmp::Reverse(*order));
        ended.truncate(POPUP_MAX as usize);
        TimerStatus {
            now: seconds(now),
            running: running.into_iter().map(|(_, line)| line).collect(),
            ended: ended.into_iter().map(|(_, line)| line).collect(),
        }
    }

    /// The tasks whose time is up, the first to end first.
    pub fn due_timers(&self, now: i64) -> Vec<String> {
        let ends_at = |task: &Task| task.timer.as_ref()?.ends_at.filter(|at| *at <= now);
        let mut due: Vec<_> = self
            .tasks
            .iter()
            .filter_map(|(id, task)| Some(((ends_at(task)?, task.created_at), id.to_owned())))
            .collect();
        due.sort();
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// True when the time of a timer is up that was not ended yet.
    pub fn has_overdue_timer(&self, now: i64) -> bool {
        !self.due_timers(now).is_empty()
    }

    /// Ends the timers whose time is up, the earliest first and at most [`MAX_PER_PASS`] (the
    /// rest waits for the next pass, TK013-A4), and runs their actions, all of one timer or none:
    /// when a limit or rule refuses them, the timer ends anyway, with the error code for the
    /// popup and the notification it was to send. Returns how many ended.
    pub fn end_timers(&mut self, now: Moment<'_>) -> Result<usize, TaskError> {
        let mut due = self.due_timers(now.at);
        due.truncate(MAX_PER_PASS);
        for id in &due {
            let Some(task) = self.tasks.get_mut(id) else {
                continue;
            };
            let actions = task.timer_actions.clone();
            if let Some(timer) = &mut task.timer {
                timer.ends_at = None;
                timer.ended_at = Some(now.at);
            }
            let before = (!actions.is_empty()).then(|| self.clone());
            match (self.run_timer_actions(id, &actions, now), before) {
                (Err(e), Some(before)) if !matches!(e, TaskError::Internal(_)) => {
                    leptos::logging::warn!("timer actions refused: code={}", e.code());
                    *self = before;
                    if let Some(task) = self.tasks.get_mut(id)
                        && let Some(timer) = &mut task.timer
                    {
                        timer.failed = Some(e.code().to_owned());
                    }
                    let body = "Time is up. The other actions were not run.";
                    self.notify(id, &actions, body, now.at);
                }
                (result, _) => result?,
            }
            leptos::logging::log!("timer ended");
        }
        Ok(due.len())
    }
}
