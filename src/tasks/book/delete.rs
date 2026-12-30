//! Deleting a task and bringing it back (TK007, `design/deleting.md`). Handles, tokens and
//! titles are never logged.

use std::collections::{BTreeMap, BTreeSet};

use super::{
    super::{
        error::TaskError,
        subtasks::check_link,
        tags::{TagError, ancestor_names, name_key},
        validation::parse_handle,
    },
    Book, Moment,
    create::{MAX_ACTIVE_TASKS, MAX_TOTAL_TASKS},
    new_handle,
    records::{DeletedTask, Tag, Task},
    tags::MAX_TAGS,
};
use crate::clock::SECOND;

/// How long an undo token works, in seconds. The banner shows for 10 seconds; the
/// margin covers slow networks.
pub const UNDO_SECS: i64 = 60;

/// Logs an undo that failed and returns its error.
fn undo_failed(error: TaskError) -> TaskError {
    leptos::logging::warn!("undo failed: code={}", error.code());
    error
}

impl Book {
    /// Removes the task `id` with its subtasks and everything that names them, and the tags
    /// that nothing uses any more. Returns how many tasks went.
    pub(super) fn remove_with_subtasks(&mut self, id: &str) -> usize {
        let family = self.family(id);
        let mut tags = BTreeSet::new();
        for id in &family {
            if let Some(task) = self.tasks.remove(id) {
                tags.extend(task.tags);
            }
            self.notifications.remove(id);
            self.forget_created(id);
        }
        let is_gone = |id: &String| family.contains(id);
        let changed: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, task)| {
                let change = task.title_change.as_ref();
                change.is_some_and(|change| is_gone(&change.undone_with))
            })
            .map(|(id, _)| id.to_owned())
            .collect();
        for id in changed {
            if let Some(task) = self.tasks.get_mut(&id) {
                task.title_change = None;
            }
        }
        let pausing: Vec<String> = self
            .events
            .iter()
            .filter(|(_, event)| event.paused.iter().any(is_gone))
            .map(|(id, _)| id.to_owned())
            .collect();
        for id in pausing {
            if let Some(event) = self.events.get_mut(&id) {
                event.paused.retain(|task| !is_gone(task));
            }
        }
        let pausing: Vec<String> = self
            .event_templates
            .iter()
            .filter(|(_, template)| template.paused.iter().any(is_gone))
            .map(|(id, _)| id.to_owned())
            .collect();
        for id in pausing {
            if let Some(template) = self.event_templates.get_mut(&id) {
                template.paused.retain(|task| !is_gone(task));
            }
        }
        self.delete_unused_tags(&tags);
        family.len()
    }

    /// Deletes a task with its subtasks and returns the token that brings it back.
    pub fn delete_task(&mut self, handle: &str, now: i64) -> Result<String, TaskError> {
        let id = self.find_task(handle)?;
        let tasks: Vec<(String, Task)> = self
            .family(&id)
            .into_iter()
            .filter_map(|id| Some((id.clone(), self.tasks.get(&id)?.at_rest())))
            .collect();
        // With their parents, which may go with the last sub tag.
        let mut tags: BTreeMap<String, Tag> = BTreeMap::new();
        for tag in tasks.iter().flat_map(|(_, task)| &task.tags) {
            let Some(name) = self.tags.get(tag).map(|tag| tag.name.as_str()) else {
                continue;
            };
            for name in ancestor_names(name).into_iter().chain([name]) {
                let id = self.tag_by_key(&name_key(name));
                if let Some((id, tag)) = id.and_then(|id| Some((id, self.tags.get(id)?))) {
                    tags.insert(id.to_owned(), tag.clone());
                }
            }
        }
        let pauses = |(event, record): (&str, &super::records::Event)| {
            record.paused.contains(&id).then(|| event.to_owned())
        };
        let deleted = DeletedTask {
            deleted_at: now,
            tasks,
            tags: tags.into_iter().collect(),
            paused_by: self.events.iter().filter_map(pauses).collect(),
            paused_by_templates: self
                .event_templates
                .iter()
                .filter(|(_, template)| template.paused.contains(&id))
                .map(|(template, _)| template.to_owned())
                .collect(),
        };
        let token = new_handle("undo", &id)?;
        leptos::logging::log!(
            "task deleted: tags={} subtasks={}",
            deleted.tags.len(),
            deleted.tasks.len() - 1
        );
        self.deleted_tasks.insert(&token, deleted);
        self.remove_with_subtasks(&id);
        Ok(token)
    }

    /// Brings back the task of an undo token, once and within [`UNDO_SECS`]: with its handle,
    /// subtasks and tags, and its pauses and phases in the events and
    /// event templates that still exist. A subtask
    /// deleted alone goes back to its parent if the rules still allow it. The limits on tasks
    /// and tags hold; after such an error the token still works.
    pub fn undo_delete_task(&mut self, token: &str, now: Moment<'_>) -> Result<(), TaskError> {
        let since = now.at - UNDO_SECS * SECOND;
        let deleted = parse_handle(token)
            .and_then(|token| self.deleted_tasks.remove(&token))
            .filter(|deleted| deleted.deleted_at > since)
            .filter(|deleted| {
                deleted
                    .tasks
                    .iter()
                    .all(|(id, _)| self.tasks.get(id).is_none())
            })
            .ok_or_else(|| undo_failed(TaskError::UndoGone))?;
        self.check_room(&deleted.tasks)?;
        let tags = self.restore_tags(deleted.tags, now.at)?;
        let subtasks = deleted.tasks.len().saturating_sub(1);
        let mut first = None;
        for (id, mut task) in deleted.tasks {
            let ids: BTreeSet<&String> = task.tags.iter().filter_map(|id| tags.get(id)).collect();
            task.tags = ids.into_iter().cloned().collect();
            task.phases
                .retain(|event, _| self.events.get(event).is_some());
            task.skip_passed_reminder(now);
            if first.is_none() {
                let parent = task.parent.take();
                first = Some((id.clone(), parent, task.active_repeat().is_some()));
            }
            self.tasks.insert(&id, task);
        }
        let Some((id, parent, repeats)) = first else {
            return Err(undo_failed(TaskError::UndoGone));
        };
        if let Some(parent) = parent.filter(|parent| self.tasks.get(parent).is_some()) {
            match check_link(&self.link_facts(Some(&id), &parent)) {
                Ok(()) => {
                    if let Some(task) = self.tasks.get_mut(&id) {
                        task.parent = Some(parent);
                    }
                }
                Err(e) => {
                    leptos::logging::warn!("restored subtask not linked again: code={}", e.code());
                }
            }
        }
        for event in deleted.paused_by.iter().filter(|_| repeats) {
            if let Some(event) = self.events.get_mut(event) {
                event.paused.push(id.clone());
                event.paused.sort();
            }
        }
        for template in deleted.paused_by_templates.iter().filter(|_| repeats) {
            if let Some(template) = self.event_templates.get_mut(template) {
                template.paused.push(id.clone());
                template.paused.sort();
            }
        }
        leptos::logging::log!("task restored: subtasks={subtasks}");
        Ok(())
    }

    /// Checks the limits for tasks that come back.
    fn check_room(&self, tasks: &[(String, Task)]) -> Result<(), TaskError> {
        if self.counted(self.tasks.len() + tasks.len()) > MAX_TOTAL_TASKS as usize {
            return Err(undo_failed(TaskError::TotalReached));
        }
        let open = tasks.iter().filter(|(_, task)| task.completed_at.is_none());
        let open = open.count();
        if open > 0 && self.counted(self.active_tasks() + open) > MAX_ACTIVE_TASKS as usize {
            return Err(undo_failed(TaskError::LimitReached));
        }
        Ok(())
    }

    /// Finds the tags of a deleted task, by handle or else by name, and creates the missing
    /// ones with their old handles. Returns the handle each has now.
    fn restore_tags(
        &mut self,
        tags: Vec<(String, Tag)>,
        now: i64,
    ) -> Result<BTreeMap<String, String>, TaskError> {
        let find = |book: &Self, id: &str, tag: &Tag| match book.tags.get(id) {
            Some(_) => Some(id.to_owned()),
            None => book.tag_by_key(&tag.key()).map(str::to_owned),
        };
        let missing: Vec<&(String, Tag)> = tags
            .iter()
            .filter(|(id, tag)| find(self, id, tag).is_none())
            .collect();
        let names: Vec<&str> = missing.iter().map(|(_, tag)| tag.name.as_str()).collect();
        let new: Vec<String> = self
            .missing_tags(&names)
            .into_iter()
            .map(str::to_owned)
            .collect();
        if !new.is_empty() && self.counted(self.tags.len() + new.len()) > MAX_TAGS as usize {
            return Err(undo_failed(TagError::Limit.into()));
        }
        for name in new {
            let old = missing.iter().find(|(_, tag)| tag.key() == name_key(&name));
            // A parent that was renamed since is not among them.
            let (id, tag) = match old {
                Some((id, tag)) => (id.clone(), tag.clone()),
                None => (
                    new_handle("tag", &name_key(&name))?,
                    Tag {
                        name,
                        created_at: now,
                        pinned_at: None,
                    },
                ),
            };
            self.tags.insert(&id, tag);
        }
        Ok(tags
            .iter()
            .filter_map(|(id, tag)| Some((id.clone(), find(self, id, tag)?)))
            .collect())
    }

    /// Forgets the deleted tasks that can't be brought back any more; returns how many.
    pub fn purge_deleted(&mut self, now: i64) -> usize {
        let since = now - UNDO_SECS * SECOND;
        let old: Vec<String> = self
            .deleted_tasks
            .iter()
            .filter(|(_, deleted)| deleted.deleted_at <= since)
            .map(|(token, _)| token.to_owned())
            .collect();
        for token in &old {
            self.deleted_tasks.remove(token);
        }
        old.len()
    }
}
