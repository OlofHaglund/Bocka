//! Titles changed by actions (TK014, `design/timer.md`): the title that comes back at the
//! next occurrence, and undoing the changes of a check. Titles are never logged.

use super::{Book, records::TitleChange};

/// The titles of some tasks before a check: handle, title, original title.
pub(super) type Titles = Vec<(String, String, Option<String>)>;

impl Book {
    /// The handles of the task `id` and its subtasks.
    pub(super) fn family(&self, id: &str) -> Vec<String> {
        let subtasks = self.subtasks_of(id);
        std::iter::once(id.to_owned())
            .chain(subtasks.into_iter().map(|(id, _)| id.to_owned()))
            .collect()
    }

    /// Changes the title of the task `id` for an action. For a repeating task, or a subtask
    /// of one, the first title it replaces is kept as the original.
    pub(super) fn change_title(&mut self, id: &str, title: &str) {
        let Some(task) = self.tasks.get(id) else {
            return;
        };
        let parent = task.parent.as_deref().and_then(|id| self.tasks.get(id));
        let repeats =
            task.active_repeat().is_some() || parent.is_some_and(|p| p.active_repeat().is_some());
        if task.title == title {
            return;
        }
        if let Some(task) = self.tasks.get_mut(id) {
            let before = std::mem::replace(&mut task.title, title.to_owned());
            if repeats {
                task.original_title.get_or_insert(before);
            }
        }
    }

    /// Forgets the original titles of the task `id` and its subtasks: its repeat rule was
    /// removed, so the titles of now are the ones to keep.
    pub(super) fn forget_original_titles(&mut self, id: &str) {
        for id in self.family(id) {
            if let Some(task) = self.tasks.get_mut(&id) {
                task.original_title = None;
            }
        }
    }

    /// Brings back the original titles of the repeating task `id` and its subtasks, when it
    /// moves on to its next occurrence.
    pub(super) fn restore_original_titles(&mut self, id: &str) {
        for id in self.family(id) {
            if let Some(task) = self.tasks.get_mut(&id)
                && let Some(original) = task.original_title.take()
            {
                task.title = original;
            }
        }
    }

    /// The titles of the task `id` and its subtasks, read before a check.
    pub(super) fn titles_of(&self, id: &str) -> Titles {
        let title = |id: String| {
            let task = self.tasks.get(&id)?;
            Some((id, task.title.clone(), task.original_title.clone()))
        };
        self.family(id).into_iter().filter_map(title).collect()
    }

    /// Remembers what a check changed, from the titles `before` it. `undone_with` is the
    /// repeating parent whose uncheck undoes the whole check; otherwise only the `checked`
    /// tasks are looked at, and each undoes its own.
    pub(super) fn remember_titles(
        &mut self,
        before: Titles,
        checked: &[String],
        undone_with: Option<&str>,
    ) {
        for (id, title, original_before) in before {
            if undone_with.is_none() && !checked.contains(&id) {
                continue;
            }
            if let Some(task) = self.tasks.get_mut(&id) {
                // A check that left the title alone has nothing to undo.
                task.title_change = (task.title != title).then(|| TitleChange {
                    before: title,
                    original_before,
                    after: task.title.clone(),
                    undone_with: undone_with.unwrap_or(&id).to_owned(),
                });
            }
        }
    }

    /// Puts back the titles that the latest check of the task `checked` changed, unless the
    /// title was changed again since, and forgets the check. Its notifications that still
    /// wait are not sent.
    pub(super) fn undo_titles(&mut self, checked: &str) {
        for id in self.family(checked) {
            self.notifications.remove(&id);
        }
        let is_undone = |change: &TitleChange| change.undone_with == checked;
        let changed: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.title_change.as_ref().is_some_and(is_undone))
            .map(|(id, _)| id.to_owned())
            .collect();
        for id in changed {
            if let Some(task) = self.tasks.get_mut(&id)
                && let Some(change) = task.title_change.take()
                && task.title == change.after
            {
                task.title = change.before;
                task.original_title = change.original_before;
            }
        }
    }
}
