//! Task and event templates (TK008, EV002, TK015, `design/templates.md`): the list, saving,
//! deleting and using them, and "Save as template". Text is never logged.

use std::cmp::Reverse;

use super::{
    super::{
        error::TaskError,
        phases::Phase,
        recurrence::{RecurText, Rule, add_days, days_between},
        tags::name_key,
        template_api as page,
        templates::{
            EventTemplateForm, MAX_EVENT_TEMPLATES, MAX_NEW_TEMPLATES_PER_WINDOW,
            MAX_TASK_TEMPLATES, MAX_TEMPLATE_TASKS, NewEventTemplate, NewTaskTemplate, OFFSET_MAX,
            SUBTASK_LINE, TEMPLATE_RATE_WINDOW_SECS, TaskTemplateForm, TemplateError, TemplateLine,
            validate_event_template, validate_task_template,
        },
        validation::{CalDate, TITLE_MAX, parse_handle, validate_description},
    },
    Book, Moment,
    create::{NewTask, validate_new},
    free_moment, new_handle,
    records::{EventTemplate, Task, TaskTemplate},
    views::{numbered, sorted},
};
use crate::clock::SECOND;

/// The summary of a task template: the due offset ("due today", "due in 3 days")
/// and the rule's description, joined by " · ". Built from numbers and the rule
/// only.
pub(crate) fn summary(due: Option<i32>, rule: Option<Rule>) -> String {
    let due = due.map(|n| match n {
        0 => "due today".to_owned(),
        1 => "due in 1 day".to_owned(),
        n => format!("due in {n} days"),
    });
    [due, rule.map(Rule::describe)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// `today` plus `offset` days as date text (empty for no offset). A result that
/// does not fit becomes a date the date parser refuses (`date_range`).
pub(crate) fn offset_text(today: CalDate, offset: Option<i32>) -> String {
    match offset {
        None => String::new(),
        Some(n) => {
            add_days(today, i64::from(n)).map_or_else(|| "0001-01-01".to_owned(), |d| d.to_string())
        }
    }
}

/// The text of "Save as template": `title` followed by ` #name` for each tag name.
/// More than 200 characters is `template_text_long`.
pub(crate) fn composed_text<'a>(
    title: &str,
    tags: impl IntoIterator<Item = &'a str>,
) -> Result<String, TaskError> {
    let mut text = title.to_owned();
    for tag in tags {
        text.push_str(" #");
        text.push_str(tag);
    }
    if text.chars().count() > TITLE_MAX {
        leptos::logging::warn!("template rejected: code=template_text_long");
        return Err(TemplateError::TextLong.into());
    }
    Ok(text)
}

/// The number of days of a template line for a task due on `due` in `phase` of an
/// event from `start` to `end` ("Save as template", EV001 phases): `before` days
/// before the start (more than [`OFFSET_MAX`] is saved as [`OFFSET_MAX`]),
/// `start_day` 0, `during` days after the start, `after` days after the end minus
/// one (more than [`OFFSET_MAX`] is saved as [`OFFSET_MAX`]). A due date that does
/// not fit the phase gives `None` (a line with no date).
pub(crate) fn line_days(phase: Phase, due: CalDate, start: CalDate, end: CalDate) -> Option<i32> {
    let (due_text, start_text, end_text) = (due.to_string(), start.to_string(), end.to_string());
    if !phase.fits(&due_text, &start_text, &end_text) {
        return None;
    }
    let days = match phase {
        Phase::Before => days_between(due, start),
        Phase::StartDay => 0,
        Phase::During => days_between(start, due),
        Phase::After => days_between(end, due) - 1,
    };
    i32::try_from(days.min(i64::from(OFFSET_MAX))).ok()
}

/// Logs a missing template and returns its error.
fn gone() -> TaskError {
    leptos::logging::warn!("template gone");
    TemplateError::Gone.into()
}

impl Book {
    /// All templates, sorted by text and name, ignoring case.
    pub fn templates(&self) -> page::TemplateList {
        let mut tasks: Vec<_> = self.task_templates.iter().collect();
        tasks.sort_by_key(|(_, template)| (template.text.to_lowercase(), template.created_at));
        let mut events: Vec<_> = self.event_templates.iter().collect();
        events.sort_by_key(|(_, template)| name_key(&template.name));
        page::TemplateList {
            tasks: tasks.into_iter().map(|(id, t)| task_page(id, t)).collect(),
            events: events
                .into_iter()
                .map(|(id, template)| self.event_page(id, template))
                .collect(),
        }
    }

    /// An event template for the browser, without paused tasks that don't repeat any more.
    fn event_page(&self, id: &str, template: &EventTemplate) -> page::EventTemplate {
        let line = |line: &TemplateLine| page::TemplateTask {
            text: line.text.clone(),
            days_before: line.days_before,
            phase: line.phase.as_str().to_owned(),
            subtask: line.subtask,
        };
        page::EventTemplate {
            id: id.to_owned(),
            name: template.name.clone(),
            length_days: template.length,
            tags: self.tag_views(template.tags.iter().map(String::as_str)),
            pauses: self.repeating(&template.paused),
            tasks: template.lines.iter().map(line).collect(),
        }
    }

    /// Checks that one more template may be created now, when there are `total` of its kind
    /// and `most` are allowed. The number per minute counts both kinds.
    fn check_new_template(&self, total: usize, most: i64, now: i64) -> Result<(), TaskError> {
        if self.counted(total) >= most as usize {
            leptos::logging::warn!("template limit reached");
            return Err(TemplateError::Limit.into());
        }
        let since = now - TEMPLATE_RATE_WINDOW_SECS * SECOND;
        let tasks = self.task_templates.iter().map(|(_, t)| t.created_at);
        let events = self.event_templates.iter().map(|(_, t)| t.created_at);
        let recent = tasks.chain(events).filter(|at| *at > since).count();
        if !self.is_merging && recent >= MAX_NEW_TEMPLATES_PER_WINDOW as usize {
            leptos::logging::warn!("template rate limit hit");
            return Err(TemplateError::Rate.into());
        }
        Ok(())
    }

    /// Saves a task template: the one named by `handle`, or a new one when it is empty.
    pub fn save_task_template(
        &mut self,
        handle: &str,
        form: &TaskTemplateForm<'_>,
        now: i64,
    ) -> Result<page::TaskTemplate, TaskError> {
        let new = validate_task_template(form).inspect_err(|e| {
            let length = form.text.chars().count();
            leptos::logging::warn!("task template rejected: code={} length={length}", e.code());
        })?;
        let existing = match handle {
            "" => None,
            handle => Some(
                parse_handle(handle)
                    .filter(|id| self.task_templates.get(id).is_some())
                    .ok_or_else(gone)?,
            ),
        };
        self.store_task_template(existing, new, now)
    }

    /// Stores a checked task template, over `existing` or as a new one.
    fn store_task_template(
        &mut self,
        existing: Option<String>,
        new: NewTaskTemplate,
        now: i64,
    ) -> Result<page::TaskTemplate, TaskError> {
        let old = existing.and_then(|id| {
            let created_at = self.task_templates.get(&id)?.created_at;
            Some((id, created_at))
        });
        let (id, created_at) = match old {
            Some(old) => old,
            None => {
                self.check_new_template(self.task_templates.len(), MAX_TASK_TEMPLATES, now)?;
                let taken = self.task_templates.iter().map(|(_, t)| t.created_at);
                (
                    new_handle("task_template", &new.text)?,
                    free_moment(now, taken),
                )
            }
        };
        let template = TaskTemplate {
            text: new.text,
            description: new.description,
            due: new.due,
            start: new.start,
            remind_at: new.remind,
            rule: new.rule,
            subtasks: new.subtasks,
            created_at,
        };
        let saved = task_page(&id, &template);
        self.task_templates.insert(&id, template);
        leptos::logging::log!("task template saved");
        Ok(saved)
    }

    /// Saves an event template: the one named by `handle`, or a new one when it is empty.
    pub fn save_event_template(
        &mut self,
        handle: &str,
        form: &EventTemplateForm<'_>,
        now: i64,
    ) -> Result<page::EventTemplate, TaskError> {
        let new = validate_event_template(form).inspect_err(|e| {
            let length = form.name.chars().count();
            leptos::logging::warn!(
                "event template rejected: code={} name_length={length}",
                e.code()
            );
        })?;
        let existing = match handle {
            "" => None,
            handle => Some(self.find_event_template(handle)?),
        };
        self.store_event_template(existing, new, now)
    }

    /// The handle of an event template from a request, as stored.
    fn find_event_template(&self, handle: &str) -> Result<String, TaskError> {
        parse_handle(handle)
            .filter(|id| self.event_templates.get(id).is_some())
            .ok_or_else(gone)
    }

    /// Stores a checked event template, over `existing` or as a new one. Its name must differ
    /// from those of the other event templates, ignoring case.
    fn store_event_template(
        &mut self,
        existing: Option<String>,
        mut new: NewEventTemplate,
        now: i64,
    ) -> Result<page::EventTemplate, TaskError> {
        self.find_tags(&new.tags)?;
        self.check_repeating(&new.pauses)?;
        let old = existing.and_then(|id| {
            let template = self.event_templates.get(&id)?.clone();
            Some((id, template))
        });
        if old.is_none() {
            self.check_new_template(self.event_templates.len(), MAX_EVENT_TEMPLATES, now)?;
        }
        let own = old.as_ref().map(|(id, _)| id.as_str());
        let is_taken = |key: &str| {
            let mut others = self.event_templates.iter();
            others.any(|(id, other)| Some(id) != own && name_key(&other.name) == key)
        };
        let mut name = new.name.clone();
        let mut number = 2;
        while is_taken(&name_key(&name)) {
            if !self.is_merging || number == 100 {
                leptos::logging::warn!("event template name taken");
                return Err(TemplateError::NameTaken.into());
            }
            name = numbered(&new.name, number);
            number += 1;
        }
        let (id, created_at, old_tags) = match old {
            Some((id, template)) => (id, template.created_at, template.tags),
            None => {
                let taken = self.event_templates.iter().map(|(_, t)| t.created_at);
                (
                    new_handle("event_template", &new.name)?,
                    free_moment(now, taken),
                    Vec::new(),
                )
            }
        };
        new.name = name;
        let template = EventTemplate {
            name: new.name,
            length: new.length,
            tags: sorted(new.tags),
            paused: sorted(new.pauses),
            lines: new.tasks,
            created_at,
        };
        let saved = self.event_page(&id, &template);
        leptos::logging::log!(
            "event template saved: tags={} pauses={} tasks={}",
            template.tags.len(),
            template.paused.len(),
            template.lines.len()
        );
        self.event_templates.insert(&id, template);
        self.delete_unused_tags(&old_tags);
        Ok(saved)
    }

    /// Deletes a template of either kind; there is no undo.
    pub fn delete_template(&mut self, handle: &str) -> Result<(), TaskError> {
        let id = parse_handle(handle).ok_or_else(gone)?;
        if self.task_templates.remove(&id).is_none() {
            let template = self.event_templates.remove(&id).ok_or_else(gone)?;
            self.delete_unused_tags(&template.tags);
        }
        leptos::logging::log!("template deleted");
        Ok(())
    }

    /// The task lines of an event template.
    pub(super) fn event_template_lines(
        &self,
        handle: &str,
    ) -> Result<Vec<TemplateLine>, TaskError> {
        let id = self.find_event_template(handle)?;
        let template = self.event_templates.get(&id).ok_or_else(gone)?;
        Ok(template.lines.clone())
    }

    /// Creates a task from a task template, with its subtasks, by the rules and limits of a
    /// new task. It counts once towards the tasks per minute. Returns its handle.
    pub fn create_task_from_template(
        &mut self,
        handle: &str,
        now: Moment<'_>,
    ) -> Result<String, TaskError> {
        let template = parse_handle(handle).and_then(|id| self.task_templates.get(&id).cloned());
        let template = template.ok_or_else(gone)?;
        let today = now.today();
        let recur = RecurText::of_rule(template.rule);
        let remind = template.remind_at.map(|time| time.to_string());
        let mut valid = validate_new(&NewTask {
            title: &template.text,
            due: &offset_text(today, template.due),
            start: &offset_text(today, template.start),
            tags: "",
            recur: recur.as_fields(),
            remind: remind.as_deref().unwrap_or_default(),
        })?;
        valid.description = validate_description(&template.description.unwrap_or_default())?;
        let id = self.insert_task(&valid, true, now.at)?;
        for text in &template.subtasks {
            let valid = validate_new(&NewTask {
                title: text,
                ..NewTask::default()
            })?;
            let subtask = self.insert_task(&valid, false, now.at)?;
            if let Some(task) = self.tasks.get_mut(&subtask) {
                task.parent = Some(id.clone());
            }
        }
        leptos::logging::log!("task created from template");
        Ok(id)
    }

    /// The names of the task's tags, without those in `skip`.
    fn tag_names(&self, task: &Task, skip: &[String]) -> Vec<String> {
        let tags = task.tags.iter().filter(|tag| !skip.contains(tag));
        let tags = self.tag_views(tags.map(String::as_str));
        tags.into_iter().map(|tag| tag.name).collect()
    }

    /// The title of the task with ` #name` for each tag that is not in `skip`; an error when
    /// that is too long for a template.
    fn template_text(&self, task: &Task, skip: &[String]) -> Result<String, TaskError> {
        let names = self.tag_names(task, skip);
        composed_text(&task.title, names.iter().map(String::as_str))
    }

    /// The open tasks with their subtasks as template texts, the newest first, for the dialog
    /// "Choose tasks". Texts may be too long for a template; the owner shortens them there.
    pub fn task_choices(&self) -> Vec<page::TaskChoice> {
        let text = |task: &Task| {
            let names = self.tag_names(task, &[]);
            let tags = names.iter().flat_map(|name| [" #", name.as_str()]);
            std::iter::once(task.title.as_str()).chain(tags).collect()
        };
        let mut open: Vec<(&str, &Task)> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.completed_at.is_none())
            .collect();
        open.sort_by_key(|(_, task)| Reverse(task.created_at));
        open.into_iter()
            .map(|(id, task)| page::TaskChoice {
                id: id.to_owned(),
                text: text(task),
                subtasks: self.subtasks_of(id).iter().map(|(_, t)| text(t)).collect(),
            })
            .collect()
    }

    /// Saves a task with its subtasks as a new template. Its dates become days after today,
    /// one that has passed today.
    pub fn save_task_as_template(
        &mut self,
        handle: &str,
        now: Moment<'_>,
    ) -> Result<page::TaskTemplate, TaskError> {
        let id = self.find_task(handle)?;
        let task = self.tasks.get(&id).ok_or(TaskError::Gone)?;
        let today = now.today();
        let text = self.template_text(task, &[])?;
        let due_offset = task.due.map(|due| days_between(today, due).max(0));
        let start_offset = match (task.due, due_offset, task.start) {
            (Some(due), Some(offset), Some(start)) => {
                Some((offset - days_between(start, due)).max(0))
            }
            (None, _, Some(start)) => Some(days_between(today, start).max(0)),
            _ => None,
        };
        let number = |days: Option<i64>| days.map(|days| days.to_string()).unwrap_or_default();
        let rule: Option<Rule> = task.active_repeat().map(|repeat| repeat.rule);
        let recur = RecurText::of_rule(rule);
        let remind = task.remind_at.map(|time| time.to_string());
        let subtasks: Vec<String> = self
            .subtasks_of(&id)
            .into_iter()
            .map(|(_, task)| self.template_text(task, &[]))
            .collect::<Result<_, _>>()?;
        let new = validate_task_template(&TaskTemplateForm {
            text: &text,
            description: task.description.as_deref().unwrap_or_default(),
            due_offset: &number(due_offset),
            start_offset: &number(start_offset),
            recur: recur.as_fields(),
            remind: remind.as_deref().unwrap_or_default(),
            subtasks: &subtasks.join("\n"),
        })
        .inspect_err(|e| {
            leptos::logging::warn!("task template rejected: code={}", e.code());
        })?;
        self.store_task_template(None, new, now.at)
    }

    /// Saves an event as a new template: its name, length, tags and paused tasks, and a line
    /// for each of its open tasks with their phase, in the order of the view and each followed by all
    /// its subtasks.
    pub fn save_event_as_template(
        &mut self,
        handle: &str,
        now: i64,
    ) -> Result<page::EventTemplate, TaskError> {
        let id = self.find_event(handle)?;
        let event = self.events.get(&id).cloned().ok_or_else(gone)?;
        let mut tasks: Vec<(&str, &Task)> = self
            .tasks
            .iter()
            .filter(|(_, task)| task.completed_at.is_none() && self.is_in_event(task, &event))
            .collect();
        tasks.sort_by_key(|(_, task)| Reverse(task.order()));
        let mut lines: Vec<String> = Vec::new();
        for (task_id, task) in &tasks {
            // A subtask whose parent is part of the event comes under its parent.
            let parent = task.parent.as_deref();
            if tasks.iter().any(|(other, _)| parent == Some(*other)) {
                continue;
            }
            let text = self.template_text(task, &event.tags)?;
            let phase = task.phases.get(&id).copied().unwrap_or_default();
            let days = task
                .due
                .and_then(|due| line_days(phase, due, event.start, event.end))
                .map(|days| days.to_string())
                .unwrap_or_default();
            lines.push(format!("{}\t{days}\t{text}", phase.as_str()));
            for (_, subtask) in self.subtasks_of(task_id) {
                let text = self.template_text(subtask, &event.tags)?;
                lines.push(format!("{SUBTASK_LINE}\t\t{text}"));
            }
        }
        if lines.len() > MAX_TEMPLATE_TASKS {
            leptos::logging::warn!("template rejected: code=template_tasks");
            return Err(TemplateError::Tasks.into());
        }
        let new = validate_event_template(&EventTemplateForm {
            name: &event.name,
            length: &(days_between(event.start, event.end) + 1).to_string(),
            tags: &event.tags.join(" "),
            pauses: &self.repeating(&event.paused).join(" "),
            tasks: &lines.join("\n"),
        })
        .inspect_err(|e| {
            leptos::logging::warn!("event template rejected: code={}", e.code());
        })?;
        self.store_event_template(None, new, now)
    }
}

/// A task template for the browser.
fn task_page(id: &str, template: &TaskTemplate) -> page::TaskTemplate {
    page::TaskTemplate {
        id: id.to_owned(),
        text: template.text.clone(),
        description: template.description.clone(),
        due_offset: template.due,
        start_offset: template.start,
        recurrence: template.rule.map(Rule::to_spec),
        remind_at: template.remind_at.map(|time| time.to_string()),
        subtasks: template.subtasks.clone(),
        summary: summary(template.due, template.rule),
    }
}
