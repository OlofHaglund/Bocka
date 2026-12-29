//! Running the actions of a task when it is checked or its time is up, and undoing what a
//! check created (TK012, TK013, TK014, `design/actions.md`). Titles are never logged.

use std::collections::BTreeSet;

use super::{
    super::{
        actions::{Action, ActionKind},
        error::TaskError,
        recurrence::add_days,
        service::{NewTask, validate_new},
        tags::{TAGS_PER_TASK, name_key},
    },
    Book, Moment,
    records::{CreatedBy, Notification},
};

impl Book {
    /// Runs the actions of the tasks `sources`, which were just checked, in order. An uncheck
    /// of the task itself removes what they create, or of `undone_with` when that is set: the
    /// repeating parent whose uncheck undoes the whole check. A limit on tasks or tags refuses
    /// the check.
    pub(super) fn run_completed_actions(
        &mut self,
        sources: &[String],
        undone_with: Option<&str>,
        now: Moment<'_>,
    ) -> Result<(), TaskError> {
        if let Some(checked) = undone_with {
            self.forget_created(checked);
        }
        let mut created = 0;
        for source in sources {
            if undone_with.is_none() {
                self.forget_created(source);
            }
            let Some(task) = self.tasks.get(source) else {
                continue;
            };
            let actions = task.actions.clone();
            for action in &actions {
                let Some(id) = self.run_action(source, action, now)? else {
                    continue;
                };
                if let Some(task) = self.tasks.get_mut(&id) {
                    task.created_by = Some(CreatedBy {
                        undone_with: undone_with.unwrap_or(source).to_owned(),
                        as_created: Box::new(task.at_rest()),
                    });
                }
                created += 1;
            }
            self.notify(source, &actions, "Checked", now.at);
        }
        if created > 0 {
            leptos::logging::log!("actions run: tasks_created={created}");
        }
        Ok(())
    }

    /// Runs the actions of the task `source`, whose time is up. An uncheck doesn't undo them.
    pub(super) fn run_timer_actions(
        &mut self,
        source: &str,
        actions: &[Action],
        now: Moment<'_>,
    ) -> Result<(), TaskError> {
        for action in actions {
            self.run_action(source, action, now)?;
        }
        self.notify(source, actions, "Time is up", now.at);
        if !actions.is_empty() {
            leptos::logging::log!("timer actions run: count={}", actions.len());
        }
        Ok(())
    }

    /// Queues one notification for the task `source` when `actions` ask for it, with the title
    /// it has now. One that still waits for the same task is replaced.
    pub(super) fn notify(&mut self, source: &str, actions: &[Action], body: &str, now: i64) {
        let is_wanted = actions.iter().any(|a| a.kind == ActionKind::Notify);
        if let Some(task) = self.tasks.get(source).filter(|_| is_wanted) {
            let notification = Notification {
                title: task.title.clone(),
                body: body.to_owned(),
                created_at: now,
            };
            self.notifications.insert(source, notification);
        }
    }

    /// Runs one action of the task `source`; returns the handle of the task it created, if
    /// any. Notifications wait for the others ([`Book::notify`]).
    fn run_action(
        &mut self,
        source: &str,
        action: &Action,
        now: Moment<'_>,
    ) -> Result<Option<String>, TaskError> {
        match action.kind {
            ActionKind::CreateTask => self.create_from_action(source, action, now).map(Some),
            ActionKind::ChangeTitle => {
                self.change_title(source, &action.text);
                Ok(None)
            }
            ActionKind::Notify => Ok(None),
        }
    }

    /// Creates the task of an action: its text and tags, then the tags of the task `source`
    /// as far as there is room, its phases in its events, and a due date counted from today.
    /// It doesn't count against the tasks per minute.
    fn create_from_action(
        &mut self,
        source: &str,
        action: &Action,
        now: Moment<'_>,
    ) -> Result<String, TaskError> {
        let due = action
            .days
            .and_then(|days| add_days(now.today(), days.into()))
            .map(|day| day.to_string())
            .unwrap_or_default();
        let mut valid = validate_new(&NewTask {
            title: &action.text,
            due: &due,
            ..NewTask::default()
        })?;
        let own: BTreeSet<String> = valid.tag_names.iter().map(|name| name_key(name)).collect();
        valid.handles = self
            .tags_of_task(source)
            .into_iter()
            .filter(|tag| !own.contains(&name_key(&tag.name)))
            .take(TAGS_PER_TASK.saturating_sub(own.len()))
            .map(|tag| tag.id)
            .collect();
        let id = self.insert_task(&valid, false, now.at)?;
        let phases = self.tasks.get(source).map(|task| task.phases.clone());
        if let Some(task) = self.tasks.get_mut(&id) {
            task.phases = phases.unwrap_or_default();
        }
        Ok(id)
    }

    /// The tasks that an uncheck of the task `checked` removes, oldest first.
    fn created_by(&self, checked: &str) -> Vec<String> {
        let mut created: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, task)| {
                let by = task.created_by.as_ref();
                by.is_some_and(|by| by.undone_with == checked)
            })
            .map(|(id, task)| (task.created_at, id.to_owned()))
            .collect();
        created.sort();
        created.into_iter().map(|(_, id)| id).collect()
    }

    /// Forgets what the latest check of the task `checked` created: those tasks stay.
    pub(super) fn forget_created(&mut self, checked: &str) {
        for id in self.created_by(checked) {
            if let Some(task) = self.tasks.get_mut(&id) {
                task.created_by = None;
            }
        }
    }

    /// Removes the tasks that the latest check of the task `checked` created, when nobody has
    /// changed them and they have no subtasks; the others stay. Then forgets them all, so a
    /// repeated uncheck does nothing.
    pub(super) fn undo_created(&mut self, checked: &str) {
        let created = self.created_by(checked);
        if created.is_empty() {
            return;
        }
        let (mut removed, mut kept) = (0, 0);
        for id in created {
            let is_unchanged = self.tasks.get(&id).is_some_and(|task| {
                let by = task.created_by.as_ref();
                by.is_some_and(|by| *by.as_created == task.at_rest())
            });
            if is_unchanged && self.subtasks_of(&id).is_empty() {
                self.remove_with_subtasks(&id);
                removed += 1;
            } else {
                kept += 1;
            }
        }
        self.forget_created(checked);
        leptos::logging::log!("actions undone: removed={removed} kept={kept}");
    }
}
