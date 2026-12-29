//! Creating, changing and deleting events, also old ones, and moving the repeating tasks they
//! pause (EV001, EV002, EV003, EV005, `design/events.md`). Names are never logged.

use std::{cmp::Reverse, collections::BTreeSet};

use super::{
    super::{
        api::{EventDetail, EventLink, RecurringTask},
        error::TaskError,
        events::{EventForm, validate_event},
        phases::Phase,
        recurrence::{RecurSpec, settled_due, shifted_start},
        service::{NewTask, validate_new},
        templates::TemplateLine,
        validation::{CalDate, parse_handle},
        view_store::{Creating, MAX_EVENTS, view_gone},
    },
    Book, Moment, free_moment, new_handle,
    pins::event_link,
    records::{Event, Task},
    views::sorted,
};

/// True for an open task whose repeat rule is active: only those can be paused.
fn is_repeating(task: &Task) -> bool {
    task.completed_at.is_none() && task.active_repeat().is_some()
}

impl Book {
    /// The handle of an event from a request, as stored.
    pub(super) fn find_event(&self, handle: &str) -> Result<String, TaskError> {
        parse_handle(handle)
            .filter(|id| self.events.get(id).is_some())
            .ok_or_else(view_gone)
    }

    /// Checks that `ids` (well formed) are open repeating tasks.
    pub(super) fn check_repeating(&self, ids: &[String]) -> Result<(), TaskError> {
        if ids
            .iter()
            .all(|id| self.tasks.get(id).is_some_and(is_repeating))
        {
            return Ok(());
        }
        leptos::logging::warn!("task gone");
        Err(TaskError::Gone)
    }

    /// Those of the tasks `ids` that are open repeating tasks, the newest first.
    pub(crate) fn repeating(&self, ids: &[String]) -> Vec<String> {
        let mut tasks: Vec<(i64, &String)> = ids
            .iter()
            .filter_map(|id| Some((self.tasks.get(id)?, id)))
            .filter(|(task, _)| is_repeating(task))
            .map(|(task, id)| (task.created_at, id))
            .collect();
        tasks.sort_by_key(|(at, _)| Reverse(*at));
        tasks.into_iter().map(|(_, id)| id.clone()).collect()
    }

    /// The open repeating tasks with their rules, the newest first, for the event dialog.
    pub fn recurring_tasks(&self) -> Vec<RecurringTask> {
        let all: Vec<String> = self.tasks.iter().map(|(id, _)| id.to_owned()).collect();
        let line = |id: String| {
            let task = self.tasks.get(&id)?;
            let repeat = task.active_repeat()?;
            Some(RecurringTask {
                title: task.title.clone(),
                rule: RecurSpec::new(repeat.rule, repeat.until).describe()?,
                id,
            })
        };
        self.repeating(&all).into_iter().filter_map(line).collect()
    }

    /// Creates an event, and with a `template` (a handle; empty is none) its tasks. The
    /// repeating tasks it pauses that are due in its period move to their first date after it.
    pub fn create_event(
        &mut self,
        form: &EventForm<'_>,
        template: &str,
        now: Moment<'_>,
    ) -> Result<EventLink, TaskError> {
        let new = validate_event(form).inspect_err(|e| {
            let length = form.name.chars().count();
            leptos::logging::warn!("event rejected: code={} name_length={length}", e.code());
        })?;
        let lines = match template {
            "" => Vec::new(),
            handle => self.event_template_lines(handle)?,
        };
        self.find_tags(&new.tags)?;
        self.check_repeating(&new.pauses)?;
        self.check_new_view(Creating::Event, now.at)?;
        self.check_name_is_free(&new.name, None)?;
        let event = Event {
            name: new.name,
            start: new.start,
            end: new.end,
            tags: sorted(new.tags),
            paused: sorted(new.pauses),
            created_at: free_moment(now.at, self.events.iter().map(|(_, e)| e.created_at)),
            pinned_at: None,
        };
        let id = new_handle()?;
        self.events.insert(&id, event.clone());
        // A date the owner put inside the period of another event is left alone.
        let is_inside = |id: &&String| {
            let due = self.tasks.get(id).and_then(|task| task.due);
            due.is_some_and(|due| event.start <= due && due <= event.end)
        };
        let inside: Vec<String> = event.paused.iter().filter(is_inside).cloned().collect();
        let moved = self.settle(&inside, Some((event.start, event.end)), now);
        self.create_lines(&id, &event, &lines, now.at)?;
        leptos::logging::log!(
            "event created: name_length={} tags={} pauses={} moved={moved} tasks={}",
            event.name.chars().count(),
            event.tags.len(),
            event.paused.len(),
            lines.len()
        );
        Ok(event_link(&id, &event))
    }

    /// Creates the tasks of an event template for the new event `id`: with its tags, a due
    /// date by their phase and days, and their phase. A subtask line belongs to the task line
    /// before it. They don't count against the tasks per minute.
    fn create_lines(
        &mut self,
        id: &str,
        event: &Event,
        lines: &[TemplateLine],
        now: i64,
    ) -> Result<(), TaskError> {
        let tags = event.tags.join(" ");
        let mut parent: Option<String> = None;
        for line in lines {
            let due = match line.days_before {
                None => String::new(),
                // A day outside the calendar becomes one that is refused.
                days => line
                    .phase
                    .line_due(days, event.start, event.end)
                    .map_or_else(|| "0001-01-01".to_owned(), |day| day.to_string()),
            };
            let valid = validate_new(&NewTask {
                title: &line.text,
                due: &due,
                tags: &tags,
                ..NewTask::default()
            })?;
            let task_id = self.insert_task(&valid, false, now)?;
            if let Some(task) = self.tasks.get_mut(&task_id) {
                if line.phase != Phase::Before {
                    task.phases.insert(id.to_owned(), line.phase);
                }
                if line.subtask {
                    task.parent = parent.clone();
                }
            }
            if !line.subtask || parent.is_none() {
                parent = Some(task_id);
            }
        }
        Ok(())
    }

    /// Gives each of the repeating tasks the due date that fits the events as they are now
    /// ([`settled_due`]): out of a period that pauses it, or back when that changed or is
    /// gone. The start date keeps its distance. A task that no event moved only moves if it is
    /// due inside `period`, that of the event that is saved. Returns how many moved.
    fn settle(
        &mut self,
        ids: &[String],
        period: Option<(CalDate, CalDate)>,
        now: Moment<'_>,
    ) -> usize {
        let mut moved = 0;
        for id in ids {
            let Some(task) = self.tasks.get(id).filter(|task| is_repeating(task)) else {
                continue;
            };
            let (Some(repeat), Some(due), start) = (&task.repeat, task.due, task.start) else {
                continue;
            };
            let unpaused = repeat
                .unpaused_due
                .filter(|_| repeat.moved_due == Some(due));
            let is_inside = period.is_some_and(|(from, to)| from <= due && due <= to);
            if unpaused.is_none() && !is_inside {
                continue;
            }
            let (rule, anchor, pauses) = (repeat.rule, repeat.anchor, self.pauses_of(id));
            let next = settled_due(rule, anchor, due, unpaused, now.today(), &pauses);
            let Some(next) = next else {
                leptos::logging::warn!("task not moved: no date after the event");
                continue;
            };
            if next == due {
                continue;
            }
            if let Some(task) = self.tasks.get_mut(id) {
                task.due = Some(next);
                task.start = shifted_start(due, start, next);
                if let Some(repeat) = &mut task.repeat {
                    repeat.remember_move(unpaused.unwrap_or(due), next);
                }
                moved += 1;
            }
        }
        moved
    }

    /// An event with its tags and the repeating tasks it pauses, for its dialog.
    pub fn get_event(&self, handle: &str) -> Result<EventDetail, TaskError> {
        let id = self.find_event(handle)?;
        let event = self.events.get(&id).ok_or_else(view_gone)?;
        let mut pauses = self.repeating(&event.paused);
        pauses.reverse();
        Ok(EventDetail {
            name: event.name.clone(),
            start_date: event.start.to_string(),
            end_date: event.end.to_string(),
            tags: self.tag_views(event.tags.iter().map(String::as_str)),
            pauses,
            id,
        })
    }

    /// Replaces the name, period, tags and paused tasks of an event. Paused tasks that are
    /// completed or don't repeat now are not in its dialog and stay. When the period or the
    /// pauses changed, the tasks concerned get the date that fits.
    pub fn update_event(
        &mut self,
        handle: &str,
        form: &EventForm<'_>,
        now: Moment<'_>,
    ) -> Result<EventLink, TaskError> {
        let new = validate_event(form).inspect_err(|e| {
            let length = form.name.chars().count();
            leptos::logging::warn!(
                "event change rejected: code={} name_length={length}",
                e.code()
            );
        })?;
        let id = self.find_event(handle)?;
        self.find_tags(&new.tags)?;
        self.check_repeating(&new.pauses)?;
        let old = self.events.get(&id).cloned().ok_or_else(view_gone)?;
        self.check_name_is_free(&new.name, Some(&old.name))?;
        let before = self.repeating(&old.paused);
        let is_same_period = (old.start, old.end) == (new.start, new.end);
        let (released, kept): (Vec<String>, Vec<String>) = before
            .iter()
            .cloned()
            .partition(|task| !new.pauses.contains(task));
        let hidden = old.paused.iter().filter(|task| !before.contains(task));
        let paused: BTreeSet<String> = hidden.chain(&new.pauses).cloned().collect();
        let count = new.pauses.len();
        let changed = new.pauses.into_iter();
        let changed = changed.filter(|task| !is_same_period || !kept.contains(task));
        let concerned: Vec<String> = released.into_iter().chain(changed).collect();
        let event = Event {
            name: new.name,
            start: new.start,
            end: new.end,
            tags: sorted(new.tags),
            paused: paused.into_iter().collect(),
            created_at: old.created_at,
            pinned_at: old.pinned_at,
        };
        self.events.insert(&id, event.clone());
        let moved = self.settle(&concerned, Some((event.start, event.end)), now);
        self.delete_unused_tags(&old.tags);
        leptos::logging::log!(
            "event changed: name_length={} tags={} pauses={count} moved={moved}",
            event.name.chars().count(),
            event.tags.len()
        );
        Ok(EventLink {
            paused: count as i64,
            ..event_link(&id, &event)
        })
    }

    /// Removes the event `id` and the phases of tasks in it, and returns it.
    pub(super) fn remove_event(&mut self, id: &str) -> Option<Event> {
        let event = self.events.remove(id)?;
        let with_phase: Vec<String> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.phases.contains_key(id))
            .map(|(task, _)| task.to_owned())
            .collect();
        for task in with_phase {
            if let Some(task) = self.tasks.get_mut(&task) {
                task.phases.remove(id);
            }
        }
        Some(event)
    }

    /// Moves the tasks back that removed events had moved; returns how many.
    pub(super) fn settle_released(&mut self, tasks: &[String], now: Moment<'_>) -> usize {
        self.settle(tasks, None, now)
    }

    /// Deletes an event. The tasks it moved go back; its other tasks don't change.
    pub fn delete_event(&mut self, handle: &str, now: Moment<'_>) -> Result<(), TaskError> {
        let id = self.find_event(handle)?;
        let moved = self.delete_event_by_id(&id, now);
        leptos::logging::log!("event deleted: moved={moved}");
        Ok(())
    }

    /// Deletes the event `id`; returns how many tasks went back.
    fn delete_event_by_id(&mut self, id: &str, now: Moment<'_>) -> usize {
        let Some(event) = self.remove_event(id) else {
            return 0;
        };
        let moved = self.settle_released(&event.paused, now);
        self.delete_unused_tags(&event.tags);
        moved
    }

    /// The old events, oldest first, for the settings.
    pub fn old_event_links(&self, today: CalDate) -> Vec<EventLink> {
        let mut events: Vec<(i64, EventLink)> = self
            .old_events(today)
            .iter()
            .filter_map(|id| Some((id, self.events.get(id)?)))
            .map(|(id, event)| (event.created_at, event_link(id, event)))
            .collect();
        events.sort_by_key(|(at, _)| *at);
        events.into_iter().map(|(_, link)| link).collect()
    }

    /// Deletes those of the events `handles` (separated by spaces) that are old now; one that
    /// is in use again stays. Returns how many were deleted.
    pub fn delete_old_events(&mut self, handles: &str, now: Moment<'_>) -> Result<u32, TaskError> {
        let handles: Vec<&str> = handles.split_ascii_whitespace().collect();
        if handles.len() > MAX_EVENTS as usize {
            return Err(view_gone());
        }
        let wanted: BTreeSet<String> = handles
            .into_iter()
            .map(|raw| parse_handle(raw).ok_or_else(view_gone))
            .collect::<Result<_, _>>()?;
        let links = self.old_event_links(now.today());
        let old = links.iter().filter(|link| wanted.contains(&link.id));
        let (mut deleted, mut moved) = (0, 0);
        for event in old {
            moved += self.delete_event_by_id(&event.id, now);
            deleted += 1;
        }
        leptos::logging::log!(
            "old events deleted: deleted={deleted} skipped={} moved={moved}",
            wanted.len() - deleted as usize
        );
        Ok(deleted)
    }
}
