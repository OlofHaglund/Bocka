//! Checking and unchecking tasks (TK003, TK009, `design/recurrence.md` "Checking a recurring
//! task", `design/subtasks.md` "Checking").

use super::{
    super::{
        error::TaskError,
        recurrence::{Pause, next_due, next_due_until, shifted_start},
        subtasks::check_completion,
        validation::{CalDate, parse_date},
    },
    Book, Moment,
    create::MAX_ACTIVE_TASKS,
    records::Repeat,
};

impl Book {
    /// Checks a task; checking it again changes nothing but its open subtasks.
    ///
    /// Open subtasks are refused without `complete_subtasks` and otherwise completed with it.
    /// A repeating task moves on to its next date instead, if `shown_due` is still its due
    /// date (otherwise nothing changes: a repeated click or an old page), and its subtasks
    /// are open again; when the rule has no next date, it ends and the task is completed.
    /// Then the timers stop and the actions run. A limit they reach refuses the check.
    pub fn check_task(
        &mut self,
        handle: &str,
        shown_due: &str,
        complete_subtasks: bool,
        now: Moment<'_>,
    ) -> Result<(), TaskError> {
        let id = self.find_task(handle)?;
        let open: Vec<String> = self
            .subtasks_of(&id)
            .into_iter()
            .filter(|(_, task)| task.completed_at.is_none())
            .map(|(id, _)| id.to_owned())
            .collect();
        check_completion(open.len() as i64, complete_subtasks).inspect_err(|e| {
            leptos::logging::warn!("check refused: code={}", e.code());
        })?;
        let task = self.tasks.get(&id).ok_or(TaskError::Gone)?;
        let is_open = task.completed_at.is_none();
        let repeat = task.active_repeat().filter(|_| is_open).cloned();
        let due = task.due;
        // What this check completes: the task itself if it was open, and its open subtasks.
        let mut checked = open.clone();
        if is_open {
            checked.insert(0, id.clone());
        }
        let titles = self.titles_of(&id);
        let mut moved_on = false;
        if let Some(repeat) = repeat {
            let shown = parse_date(shown_due).ok().flatten();
            let Some(due) = due.filter(|due| shown == Some(*due)) else {
                leptos::logging::warn!(
                    "recurring check ignored: shown due date is not the stored one"
                );
                return Ok(());
            };
            moved_on = self.move_on(&id, &repeat, due, now);
        }
        if moved_on {
            self.reopen_subtasks(&id)?;
            self.restore_original_titles(&id);
        } else {
            self.complete(&id, &open, now.at);
        }
        // What only an uncheck of this task undoes: its subtasks are open again.
        let undone_with = moved_on.then_some(id.as_str());
        self.stop_timers(&checked);
        self.run_completed_actions(&checked, undone_with, now)?;
        self.remember_titles(titles, &checked, undone_with);
        Ok(())
    }

    /// Moves a repeating task that is due on `due` to its next date, its start date with it;
    /// false when the rule has none.
    fn move_on(&mut self, id: &str, repeat: &Repeat, due: CalDate, now: Moment<'_>) -> bool {
        let (rule, anchor, today) = (repeat.rule, repeat.anchor, now.today());
        let pauses = self.pauses_of(id);
        let next = next_due_until(rule, repeat.until, anchor, due, today, &pauses);
        let (Some(next), Some(task)) = (next, self.tasks.get_mut(id)) else {
            return false;
        };
        let start = task.start;
        task.due = Some(next);
        task.start = shifted_start(due, start, next);
        task.last_completed_at = Some(now.at);
        if let Some(repeat) = &mut task.repeat {
            repeat.previous_due = Some(due);
            repeat.previous_start = start;
            // Without the pauses the next date may have been an earlier one.
            let unpaused = next_due(rule, anchor, due, today, &[]).unwrap_or(next);
            repeat.remember_move(unpaused, next);
        }
        true
    }

    /// The periods of the events that pause the task, the first to start first.
    pub(super) fn pauses_of(&self, id: &str) -> Vec<Pause> {
        let mut events: Vec<_> = self
            .events
            .iter()
            .map(|(_, event)| event)
            .filter(|event| event.paused.iter().any(|task| task == id))
            .collect();
        events.sort_by_key(|event| (event.start, event.created_at));
        let pause = |event: &super::records::Event| Pause {
            from: event.start,
            to: event.end,
        };
        events.into_iter().map(pause).collect()
    }

    /// Completes the task `id`, unless it is already, and its `open` subtasks with the same
    /// time. When a repeating task is completed, its rule ends.
    fn complete(&mut self, id: &str, open: &[String], now: i64) {
        let Some(task) = self.tasks.get_mut(id) else {
            return;
        };
        if task.completed_at.is_none()
            && let Some(repeat) = &mut task.repeat
        {
            repeat.active = false;
        }
        let at = *task.completed_at.get_or_insert(now);
        for subtask in open {
            if let Some(task) = self.tasks.get_mut(subtask) {
                task.completed_at = Some(at);
            }
        }
    }

    /// Makes every subtask of a repeating task open again, within the limit.
    fn reopen_subtasks(&mut self, parent: &str) -> Result<(), TaskError> {
        let done: Vec<String> = self
            .subtasks_of(parent)
            .into_iter()
            .filter(|(_, task)| task.completed_at.is_some())
            .map(|(id, _)| id.to_owned())
            .collect();
        if !done.is_empty()
            && self.counted(self.active_tasks() + done.len()) > MAX_ACTIVE_TASKS as usize
        {
            leptos::logging::warn!("task limit reached on reopening subtasks");
            return Err(TaskError::LimitReached);
        }
        for id in done {
            if let Some(task) = self.tasks.get_mut(&id) {
                task.completed_at = None;
            }
        }
        Ok(())
    }

    /// Unchecks a completed task, or takes back today's check of a repeating one: its dates
    /// before it. Removes what the actions of the check created and puts back the titles they
    /// changed. Anything else changes nothing, and subtasks never change.
    pub fn uncheck_task(&mut self, handle: &str, now: Moment<'_>) -> Result<(), TaskError> {
        let id = self.find_task(handle)?;
        let task = self.tasks.get(&id).ok_or(TaskError::Gone)?;
        let is_completed = task.completed_at.is_some();
        let previous = task.repeat.as_ref().and_then(|repeat| repeat.previous_due);
        let is_done_today = task.last_completed_at.is_some_and(|at| now.is_today(at));
        if !is_completed && !(previous.is_some() && is_done_today) {
            return Ok(());
        }
        // First, so the tasks it removes make room under the limit.
        self.undo_created(&id);
        self.undo_titles(&id);
        if is_completed && self.counted(self.active_tasks()) >= MAX_ACTIVE_TASKS as usize {
            leptos::logging::warn!("task limit reached on uncheck");
            return Err(TaskError::LimitReached);
        }
        let Some(task) = self.tasks.get_mut(&id) else {
            return Ok(());
        };
        if is_completed {
            task.completed_at = None;
            if let Some(repeat) = &mut task.repeat {
                repeat.active = true;
            }
        } else if let Some(repeat) = &mut task.repeat {
            task.due = repeat.previous_due.take();
            task.start = repeat.previous_start.take();
            task.last_completed_at = None;
        }
        Ok(())
    }
}
