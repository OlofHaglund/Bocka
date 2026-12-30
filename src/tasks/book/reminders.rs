//! Reminders and the notifications of actions (TK006, TK014, `design/reminders.md`): what is
//! due, and what the popup shows. Sending is up to the caller. Titles are never logged.

use super::{
    super::validation::{CalDate, RemindAt},
    Book, Moment,
    records::{Notification, Task},
};
use crate::{clock::MINUTE, reminders::api::DueReminder};

/// Most reminders, and most notifications of actions, handled in one pass; more are left
/// for the next pass.
pub const MAX_PER_RUN: usize = 50;
/// A reminder whose fire time is older than this many hours is only marked, not sent.
pub const STALE_HOURS: i32 = 24;

/// How long a fired reminder stays in the popup, in hours.
pub const POPUP_HOURS: i32 = 12;
/// Most reminders the popup asks for.
pub const POPUP_MAX: i64 = 50;

/// One hour.
const HOUR: i64 = 60 * MINUTE;

/// A reminder whose time has come.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fired {
    /// The handle of the task.
    pub task: String,
    /// The due date it is for.
    pub due: CalDate,
    /// The time of the reminder.
    pub time: RemindAt,
    /// It is too old to be sent.
    pub is_stale: bool,
}

impl Task {
    /// When its reminder is due.
    fn reminder_at(&self, now: Moment<'_>) -> Option<i64> {
        let (due, time) = self.due.zip(self.remind_at)?;
        Some(now.calendar.moment(due, time))
    }

    /// Marks the reminder as handled if its time has passed, and otherwise as not: a task that
    /// comes back must not be reminded of the past.
    pub(crate) fn skip_passed_reminder(&mut self, now: Moment<'_>) {
        let has_passed = self.reminder_at(now).is_some_and(|at| at <= now.at);
        self.reminded_for = self.due.filter(|_| has_passed);
    }
}

impl Book {
    /// The open tasks whose reminder was due by now, with that time, the earliest first.
    fn passed_reminders(&self, now: Moment<'_>) -> Vec<(i64, &str, &Task)> {
        let mut passed: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.completed_at.is_none())
            .filter_map(|(id, task)| Some((task.reminder_at(now)?, id, task)))
            .filter(|(at, ..)| *at <= now.at)
            .collect();
        passed.sort_by_key(|(at, _, task)| (*at, task.created_at));
        passed
    }

    /// Marks the reminders that are due as handled and returns them, at most
    /// [`MAX_PER_RUN`]; the rest waits for the next pass. Marked before they are sent, so each
    /// is sent at most once.
    pub fn take_due_reminders(&mut self, now: Moment<'_>) -> Vec<Fired> {
        let fired: Vec<Fired> = self
            .passed_reminders(now)
            .into_iter()
            .filter(|(_, _, task)| task.reminded_for != task.due)
            .filter_map(|(at, id, task)| {
                Some(Fired {
                    task: id.to_owned(),
                    due: task.due?,
                    time: task.remind_at?,
                    is_stale: now.at - at > i64::from(STALE_HOURS) * HOUR,
                })
            })
            .take(MAX_PER_RUN)
            .collect();
        for reminder in &fired {
            if let Some(task) = self.tasks.get_mut(&reminder.task) {
                task.reminded_for = Some(reminder.due);
            }
        }
        fired
    }

    /// The title to send for a reminder that was taken, unless the task was completed, moved
    /// or deleted since.
    pub fn title_if_still_due(&self, reminder: &Fired) -> Option<&str> {
        let is_same = |task: &&Task| {
            task.completed_at.is_none()
                && task.due == Some(reminder.due)
                && task.reminded_for == task.due
                && task.remind_at == Some(reminder.time)
        };
        let task = self.tasks.get(&reminder.task).filter(is_same)?;
        Some(&task.title)
    }

    /// The reminders of the last [`POPUP_HOURS`] hours for the popup, the earliest first and
    /// at most [`POPUP_MAX`].
    pub fn due_reminders(&self, now: Moment<'_>) -> Vec<DueReminder> {
        let since = now.at - i64::from(POPUP_HOURS) * HOUR;
        self.passed_reminders(now)
            .into_iter()
            .filter(|(at, ..)| *at > since)
            .filter_map(|(_, id, task)| {
                Some(DueReminder {
                    id: id.to_owned(),
                    title: task.title.clone(),
                    due_date: task.due?.to_string(),
                    time: task.remind_at?.to_string(),
                })
            })
            .take(POPUP_MAX as usize)
            .collect()
    }

    /// Takes the waiting notifications of actions out of the queue, the oldest first and at
    /// most [`MAX_PER_RUN`], each with whether it is too old to be sent.
    pub fn take_notifications(&mut self, now: i64) -> Vec<(Notification, bool)> {
        // Of a task and its subtask, checked together, the older task goes first.
        let age = |task: &str| self.tasks.get(task).map(|task| task.created_at);
        let mut waiting: Vec<(i64, Option<i64>, String)> = self
            .notifications
            .iter()
            .map(|(task, waiting)| (waiting.created_at, age(task), task.to_owned()))
            .collect();
        waiting.sort();
        waiting.truncate(MAX_PER_RUN);
        waiting
            .into_iter()
            .filter_map(|(at, _, task)| {
                let is_stale = now - at > i64::from(STALE_HOURS) * HOUR;
                Some((self.notifications.remove(&task)?, is_stale))
            })
            .collect()
    }

    /// Remembers the time zone the owner is in, for what happens while no page is open.
    /// `zone` must be a known name.
    pub fn remember_zone(&mut self, zone: &str) {
        let mut settings = self.settings();
        if settings.time_zone.as_deref() != Some(zone) {
            settings.time_zone = Some(zone.to_owned());
            self.set_settings(settings);
            leptos::logging::log!("owner time zone updated");
        }
    }
}
