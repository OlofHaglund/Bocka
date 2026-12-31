//! Subtasks (TK009) and connecting a task to another (TK010, `design/subtasks.md`).

use std::cmp::Reverse;

use super::{
    super::{
        api::{SubtaskItem, TaskRef},
        error::TaskError,
        subtasks::{LinkFacts, MAX_SUBTASKS, SubtaskError, check_link},
    },
    Book,
    create::{NewTask, validate_new},
    records::Task,
};

impl Book {
    /// The subtasks of the task `parent`, oldest first, or as the owner ordered them (TK017).
    pub fn subtasks_of(&self, parent: &str) -> Vec<(&str, &Task)> {
        let mut found: Vec<_> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.parent.as_deref() == Some(parent))
            .collect();
        found.sort_by_key(|(id, task)| (task.order(), Reverse(*id)));
        found
    }

    /// The task `id` by handle and title.
    pub fn task_ref(&self, id: &str) -> Option<TaskRef> {
        self.tasks.get(id).map(|task| TaskRef {
            id: id.to_owned(),
            title: task.title.clone(),
        })
    }

    /// The facts [`check_link`] needs to make `child` (`None`: a new task) a subtask of
    /// `parent`.
    pub fn link_facts(&self, child: Option<&str>, parent: &str) -> LinkFacts {
        let siblings = self.subtasks_of(parent);
        let task = child.and_then(|id| self.tasks.get(id));
        LinkFacts {
            same_task: child == Some(parent),
            parent_is_subtask: self
                .tasks
                .get(parent)
                .is_some_and(|task| task.parent.is_some()),
            child_has_subtasks: child.is_some_and(|id| !self.subtasks_of(id).is_empty()),
            child_recurring: task.is_some_and(|task| task.repeat.is_some()),
            parent_subtasks: self
                .counted(siblings.iter().filter(|(id, _)| Some(*id) != child).count()),
        }
    }

    /// Creates a subtask of the task `parent`. The title may have tags; every limit of a new
    /// task holds.
    pub fn create_subtask(
        &mut self,
        parent: &str,
        title: &str,
        now: i64,
    ) -> Result<SubtaskItem, TaskError> {
        let valid = validate_new(&NewTask {
            title,
            ..NewTask::default()
        })?;
        let parent = self.find_task(parent)?;
        check_link(&self.link_facts(None, &parent)).inspect_err(|e| {
            leptos::logging::warn!("subtask rejected: code={}", e.code());
        })?;
        let id = self.insert_task(&valid, true, now)?;
        if let Some(task) = self.tasks.get_mut(&id) {
            task.parent = Some(parent);
        }
        leptos::logging::log!("subtask created");
        Ok(SubtaskItem {
            title: valid.title,
            completed: false,
            tags: self.tags_of_task(&id),
            id,
        })
    }

    /// Makes `task` a subtask of `parent`, or independent when `parent` is empty. Returns the
    /// handle of its previous parent, for Undo.
    pub fn set_parent(&mut self, task: &str, parent: &str) -> Result<Option<String>, TaskError> {
        let id = self.find_task(task)?;
        let parent = match parent {
            "" => None,
            parent => Some(self.find_task(parent)?),
        };
        if let Some(parent) = &parent {
            check_link(&self.link_facts(Some(&id), parent)).inspect_err(|e| {
                leptos::logging::warn!("task parent rejected: code={}", e.code());
            })?;
        }
        let task = self.tasks.get_mut(&id).ok_or(TaskError::Gone)?;
        leptos::logging::log!("task parent changed: subtask={}", parent.is_some());
        Ok(std::mem::replace(&mut task.parent, parent))
    }

    /// The tasks that `task` could become a subtask of, newest first. An error when it can't
    /// become one at all.
    pub fn parent_candidates(&self, task: &str) -> Result<Vec<TaskRef>, TaskError> {
        let id = self.find_task(task)?;
        let task = self.tasks.get(&id).ok_or(TaskError::Gone)?;
        if !self.subtasks_of(&id).is_empty() {
            return Err(SubtaskError::Depth.into());
        }
        if task.repeat.is_some() {
            return Err(SubtaskError::Recur.into());
        }
        let mut found: Vec<(&str, &Task)> = self
            .tasks
            .iter()
            .filter(|(other, parent)| {
                parent.completed_at.is_none()
                    && parent.parent.is_none()
                    && *other != id
                    && task.parent.as_deref() != Some(*other)
                    && self.subtasks_of(other).len() < MAX_SUBTASKS
            })
            .collect();
        found.sort_by_key(|(_, task)| Reverse(task.created_at));
        Ok(found
            .into_iter()
            .filter_map(|(id, _)| self.task_ref(id))
            .collect())
    }
}
